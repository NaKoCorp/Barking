//! QUIC server of the relay: `Hello`, then `Wake`, taken only from a
//! connection with a node certificate; everything else is `Unsupported`.
//! Stateless apart from the in-memory connection counters and limiters
//! (`crate::limit`). No address, node, token or mailbox is logged.

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use barking_proto::client::MIN_PROTOCOL_VERSION;
use barking_proto::frame::{self, FrameError, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
use barking_proto::push::{ApnsEnv, SealKey, WakeToken, open};
use barking_proto::{
    ErrorReason, Limits, MAX_WAKE_ITEMS, NodeId, PROTOCOL_VERSION, Request, Response, tls,
    versions_overlap,
};
use ed25519_dalek::SigningKey;
use quinn::{Endpoint, Incoming, RecvStream, SendStream};
use tokio::sync::watch;
use tokio::time::timeout;

use crate::groups::{Group, groups};
use crate::health::{ApnsHealth, PROBE_EVERY};
pub use crate::limit::MAX_INFLIGHT_PUSHES;
use crate::limit::{IntakeBudget, Permits, PushGate, Verdict};
use crate::stats::RelayStats;

/// Idle connections are closed after this long.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Concurrent bidirectional streams per connection.
pub const MAX_STREAMS: u32 = 4;
/// QUIC and TLS handshake budget.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A push that takes longer is abandoned and counted as failed.
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(30);
/// Time to read a request, then to deliver the response.
const STREAM_TIMEOUT: Duration = Duration::from_secs(10);
/// On stop, how long in-flight pushes may still run before the endpoints
/// close.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);
/// Application close code of a stopped endpoint.
const CLOSE_STOP: u32 = 0;
const STREAM_REFUSED: u32 = 1;
/// Application close code of a connection refused while APNs fails.
const CLOSE_UNAVAILABLE: u32 = 2;
/// Application close code of a connection over its lifetime, or over a cap
/// found after the handshake.
pub const CLOSE_LIFETIME: u32 = 3;
pub const CLOSE_CAPS: u32 = 4;

/// Result of one push to APNs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Sent,
    /// APNs says the device token is no longer valid (HTTP 410).
    Unregistered,
    /// Any other failure: the HTTP status, or 0 if there was none.
    Failed(u16),
}

/// Delivers one wake-up to a device.
pub trait Pusher: Send + Sync + 'static {
    fn push(&self, token: WakeToken) -> impl Future<Output = PushOutcome> + Send;
    /// Checks that APNs accepts this relay's requests in `env`, without
    /// reaching any device: answered like `push`.
    fn probe(&self, env: ApnsEnv) -> impl Future<Output = PushOutcome> + Send;
}

/// Connection caps. `max_connections_per_ip` is the cap of a peer's
/// innermost address group (IPv4 address or IPv6 /64); the wider groups and
/// the node have the fixed caps of spec B1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnLimits {
    pub max_connections: u32,
    pub max_connections_per_ip: u32,
}

impl Default for ConnLimits {
    fn default() -> Self {
        ConnLimits {
            max_connections: 10_000,
            max_connections_per_ip: 16,
        }
    }
}

/// Connections per IPv4 /24 and per IPv6 /56.
pub const CONNS_PER_MEDIUM_GROUP: u32 = 64;
/// Connections per IPv6 /48.
pub const CONNS_PER_WIDE_GROUP: u32 = 256;
/// Connections per node.
pub const CONNS_PER_NODE: u32 = 16;
/// Share of `max_connections` kept for connections with a node
/// certificate, in percent.
const RESERVED_PERCENT: u64 = 20;
/// A connection is closed after this long (the node reconnects).
pub const MAX_CONN_LIFETIME: Duration = Duration::from_secs(600);

/// The transport limits: no datagrams, and bounded flow-control windows so
/// that a connection holds a bounded amount of memory (spec B1).
fn transport_config() -> quinn::TransportConfig {
    let request = u64::try_from(MAX_REQUEST_BYTES).expect("fits u64");
    let response = u64::try_from(MAX_RESPONSE_BYTES).expect("fits u64");
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(MAX_STREAMS.into())
        .max_concurrent_uni_streams(0u32.into())
        // No datagram is ever used: not advertising the frame also leaves
        // no receive buffer to fill.
        .datagram_receive_buffer_size(None)
        .stream_receive_window(quinn::VarInt::try_from(2 * request).expect("window fits a VarInt"))
        .receive_window(
            quinn::VarInt::try_from(u64::from(MAX_STREAMS) * 2 * request)
                .expect("window fits a VarInt"),
        )
        .send_window(4 * response)
        .max_idle_timeout(Some(
            IDLE_TIMEOUT.try_into().expect("60 s fits an idle timeout"),
        ));
    transport
}

/// Binds one QUIC endpoint per listen address (`host:port`, no name
/// resolution), with the relay identity and transport limits.
pub fn bind(listen: &[String], key: &SigningKey) -> std::io::Result<Vec<Endpoint>> {
    let transport = Arc::new(transport_config());
    let mut endpoints = Vec::with_capacity(listen.len());
    for addr in listen {
        let addr: SocketAddr = addr.parse().map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid listen address")
        })?;
        let mut cfg = tls::quinn_server_config(key);
        cfg.transport_config(transport.clone());
        cfg.migration(false);
        endpoints.push(Endpoint::server(cfg, addr)?);
    }
    Ok(endpoints)
}

/// Connection counters, global and per group.
struct Conns {
    limits: ConnLimits,
    lifetime: Duration,
    state: Mutex<ConnState>,
}

/// What a slot's connection is, as far as the relay knows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Handshaking: the node is not known yet.
    Pending,
    /// Settled, no node certificate.
    Anonymous,
    /// Settled, with a node certificate.
    Node,
}

#[derive(Default)]
struct ConnState {
    pending: u32,
    anonymous: u32,
    nodes: u32,
    per_group: HashMap<Group, u32>,
    pending_per_group: HashMap<Group, u32>,
}

impl ConnState {
    fn total(&self) -> u32 {
        self.pending + self.anonymous + self.nodes
    }

    fn count(&mut self, kind: Kind) -> &mut u32 {
        match kind {
            Kind::Pending => &mut self.pending,
            Kind::Anonymous => &mut self.anonymous,
            Kind::Node => &mut self.nodes,
        }
    }
}

/// A connection slot, released on drop.
struct ConnSlot {
    conns: Arc<Conns>,
    groups: Vec<Group>,
    kind: Kind,
}

impl Conns {
    fn new(limits: ConnLimits, lifetime: Duration) -> Arc<Conns> {
        Arc::new(Conns {
            limits,
            lifetime,
            state: Mutex::default(),
        })
    }

    /// The most connections of one group.
    fn group_cap(&self, g: &Group) -> u32 {
        match g {
            Group::V4(_) | Group::V6Net64(_) => self.limits.max_connections_per_ip,
            Group::V4Net24(_) | Group::V6Net56(_) => CONNS_PER_MEDIUM_GROUP,
            Group::V6Net48(_) => CONNS_PER_WIDE_GROUP,
            Group::Node(_) => CONNS_PER_NODE,
        }
    }

    /// Connections without a node certificate stop at this count: the rest
    /// of `max_connections` is reserved for the ones that have one.
    fn anonymous_ceiling(&self) -> u32 {
        let kept = u64::from(self.limits.max_connections) * (100 - RESERVED_PERCENT) / 100;
        u32::try_from(kept).expect("under max_connections")
    }

    /// Handshakes in progress stop at this count (a tenth of
    /// `max_connections`, half the reserve): a flood of stalled handshakes
    /// cannot take the room the node connections settle into.
    fn pending_ceiling(&self) -> u32 {
        (self.limits.max_connections / 10).max(1)
    }

    /// The most handshakes in progress of one group, lower than the settled
    /// caps: a handshake costs the relay before it shows who the peer is.
    fn pending_group_cap(g: &Group) -> u32 {
        match g {
            Group::V4(_) | Group::V6Net64(_) => 4,
            Group::V4Net24(_) | Group::V6Net56(_) => 16,
            Group::V6Net48(_) => 32,
            // Not known before the handshake.
            Group::Node(_) => 0,
        }
    }

    fn acquire(self: &Arc<Self>, groups: &[Group], kind: Kind) -> Option<ConnSlot> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let ceiling = match kind {
            Kind::Pending => self.pending_ceiling(),
            Kind::Anonymous => self.anonymous_ceiling(),
            Kind::Node => self.limits.max_connections,
        };
        if st.total() >= self.limits.max_connections || *st.count(kind) >= ceiling {
            return None;
        }
        // A handshake is counted in its own per-group map, with lower caps;
        // it takes its place among the settled ones in `settle`.
        let pending = kind == Kind::Pending;
        let map = if pending {
            &st.pending_per_group
        } else {
            &st.per_group
        };
        let full = |g: &Group| {
            let n = map.get(g).copied().unwrap_or(0);
            if pending {
                // Its own lower cap, and the settled cap counting the
                // connections already settled (refused at accept, as before).
                n >= Self::pending_group_cap(g)
                    || n + st.per_group.get(g).copied().unwrap_or(0) >= self.group_cap(g)
            } else {
                n >= self.group_cap(g)
            }
        };
        if groups.iter().any(full) {
            return None;
        }
        let map = if pending {
            &mut st.pending_per_group
        } else {
            &mut st.per_group
        };
        for g in groups {
            *map.entry(*g).or_insert(0) += 1;
        }
        *st.count(kind) += 1;
        Some(ConnSlot {
            conns: self.clone(),
            groups: groups.to_vec(),
            kind,
        })
    }

    /// A slot for a peer whose kind is known (the relay itself only knows
    /// it after the handshake: see `try_acquire_pending` and `settle`): an anonymous one stops at 80 %
    /// of `max_connections`, a node's at the cap. Refused too when the
    /// global cap or any group's cap is reached.
    #[cfg(test)]
    fn try_acquire(self: &Arc<Self>, groups: &[Group], authenticated: bool) -> Option<ConnSlot> {
        let kind = if authenticated {
            Kind::Node
        } else {
            Kind::Anonymous
        };
        self.acquire(groups, kind)
    }

    /// A slot for a handshake: counted apart, settled by `ConnSlot::settle`.
    fn try_acquire_pending(self: &Arc<Self>, groups: &[Group]) -> Option<ConnSlot> {
        self.acquire(groups, Kind::Pending)
    }
}

impl ConnSlot {
    /// Settles a handshake slot once the handshake shows who the peer is.
    /// With a node certificate: the node's own group is added, `false` if it
    /// is full. Without: `false` if the anonymous ceiling is reached. The
    /// caller closes the connection on `false`.
    fn settle(&mut self, node: Option<NodeId>) -> bool {
        debug_assert!(self.kind == Kind::Pending);
        let conns = self.conns.clone();
        let mut st = conns.state.lock().unwrap_or_else(PoisonError::into_inner);
        // The settled caps of the address groups apply from here on.
        if self
            .groups
            .iter()
            .any(|g| st.per_group.get(g).copied().unwrap_or(0) >= conns.group_cap(g))
        {
            return false;
        }
        let (kind, group) = match node {
            Some(id) => {
                let g = Group::Node(id);
                if st.per_group.get(&g).copied().unwrap_or(0) >= conns.group_cap(&g) {
                    return false;
                }
                (Kind::Node, Some(g))
            }
            None => {
                if st.anonymous >= conns.anonymous_ceiling() {
                    return false;
                }
                (Kind::Anonymous, None)
            }
        };
        release(&mut st.pending_per_group, &self.groups);
        for g in &self.groups {
            *st.per_group.entry(*g).or_insert(0) += 1;
        }
        st.pending -= 1;
        *st.count(kind) += 1;
        if let Some(g) = group {
            *st.per_group.entry(g).or_insert(0) += 1;
            self.groups.push(g);
        }
        self.kind = kind;
        true
    }
}

/// Takes one count off each of `groups`.
fn release(map: &mut HashMap<Group, u32>, groups: &[Group]) {
    for g in groups {
        if let Some(n) = map.get_mut(g) {
            *n -= 1;
            if *n == 0 {
                map.remove(g);
            }
        }
    }
}

impl Drop for ConnSlot {
    fn drop(&mut self) {
        let mut st = self
            .conns
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let n = st.count(self.kind);
        *n = n.saturating_sub(1);
        if self.kind == Kind::Pending {
            release(&mut st.pending_per_group, &self.groups);
        } else {
            release(&mut st.per_group, &self.groups);
        }
    }
}

struct Shared<P> {
    node_id: NodeId,
    keys: Vec<(u8, SealKey)>,
    pusher: Arc<P>,
    stats: Arc<RelayStats>,
    /// APNs environments this relay pushes to; a token for another one is
    /// invalid.
    served: Vec<ApnsEnv>,
    /// Per-device and per-sealed-token limits.
    gate: Mutex<PushGate>,
    intake: Mutex<IntakeBudget>,
    permits: Arc<Permits>,
    /// APNs health; `stats.unavailable` mirrors its last announced state and
    /// is only changed under this lock, so each transition is logged once.
    health: Mutex<ApnsHealth>,
    /// Set on stop: no new connection, and `Wake` is answered `NodeFull`
    /// while in-flight pushes finish.
    draining: AtomicBool,
}

impl<P> Shared<P> {
    fn new(
        node_id: NodeId,
        keys: Vec<(u8, SealKey)>,
        pusher: Arc<P>,
        stats: Arc<RelayStats>,
        served: Vec<ApnsEnv>,
    ) -> Arc<Shared<P>> {
        Arc::new(Shared {
            node_id,
            keys,
            pusher,
            stats,
            gate: Mutex::new(PushGate::new()),
            intake: Mutex::new(IntakeBudget::new()),
            permits: Permits::new(MAX_INFLIGHT_PUSHES),
            health: Mutex::new(ApnsHealth::new(&served)),
            served,
            draining: AtomicBool::new(false),
        })
    }

    /// Records one APNs outcome (push or probe) for `env`.
    fn record(&self, o: PushOutcome, env: ApnsEnv) {
        let now = Instant::now();
        let mut h = self.health.lock().unwrap_or_else(PoisonError::into_inner);
        h.record(o, env, now);
        self.announce(h.available(now));
    }

    /// Whether the relay serves, as left by the last recorded outcome.
    fn available(&self) -> bool {
        let h = self.health.lock().unwrap_or_else(PoisonError::into_inner);
        let available = h.available(Instant::now());
        self.announce(available);
        available
    }

    /// Logs a change of state. Called with `health` locked.
    fn announce(&self, available: bool) {
        let was_unavailable = self.stats.unavailable.swap(!available, Relaxed);
        if was_unavailable == available {
            if available {
                tracing::info!("relay available again");
            } else {
                tracing::warn!("relay unavailable: APNs failing");
            }
        }
    }
}

/// Day number since the Unix epoch.
fn day_of(unix_secs: u64) -> u64 {
    unix_secs / 86_400
}

fn today() -> u64 {
    day_of(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    )
}

/// Serves `endpoints` until `stop` turns true (or its sender is dropped), then
/// drains: new connections are refused, `Wake` on open ones is answered
/// `NodeFull`, and in-flight pushes get up to `DRAIN_TIMEOUT` to finish
/// before the endpoints close. `node_id` is the identity of the key the
/// endpoints were bound with; only tokens of the `served` APNs environments
/// are pushed.
#[allow(clippy::too_many_arguments)]
pub async fn serve<P: Pusher>(
    endpoints: Vec<Endpoint>,
    node_id: NodeId,
    keys: Vec<(u8, SealKey)>,
    pusher: Arc<P>,
    stats: Arc<RelayStats>,
    served: Vec<ApnsEnv>,
    limits: ConnLimits,
    stop: watch::Receiver<bool>,
) {
    serve_inner(
        endpoints,
        node_id,
        keys,
        pusher,
        stats,
        served,
        limits,
        stop,
        PROBE_EVERY,
        DRAIN_TIMEOUT,
        MAX_CONN_LIFETIME,
    )
    .await;
}

/// `serve` with the probe interval and the drain bound as parameters
/// (shorter in tests).
#[allow(clippy::too_many_arguments)]
async fn serve_inner<P: Pusher>(
    endpoints: Vec<Endpoint>,
    node_id: NodeId,
    keys: Vec<(u8, SealKey)>,
    pusher: Arc<P>,
    stats: Arc<RelayStats>,
    served: Vec<ApnsEnv>,
    limits: ConnLimits,
    mut stop: watch::Receiver<bool>,
    probe_every: Duration,
    drain: Duration,
    lifetime: Duration,
) {
    stats.unavailable.store(false, Relaxed);
    let shared = Shared::new(node_id, keys, pusher, stats, served);
    let prober = tokio::spawn(probe_loop(shared.clone(), probe_every, stop.clone()));
    let conns = Conns::new(limits, lifetime);
    let mut loops = Vec::new();
    for ep in &endpoints {
        loops.push(tokio::spawn(accept_loop(
            ep.clone(),
            shared.clone(),
            conns.clone(),
        )));
    }
    // A dropped sender stops too.
    let _ = stop.wait_for(|s| *s).await;
    // New connections are refused from now on (`accept_loop`); open ones
    // stay until the endpoints close.
    shared.draining.store(true, Relaxed);
    tracing::info!("stopping: draining in-flight pushes");
    // Every permit back means no push is in flight.
    let all = u32::try_from(MAX_INFLIGHT_PUSHES).expect("permit count fits u32");
    match timeout(drain, shared.permits.all().acquire_many(all)).await {
        Ok(Ok(_)) => {}
        _ => tracing::warn!("drain timed out: in-flight pushes abandoned"),
    }
    for ep in &endpoints {
        ep.close(CLOSE_STOP.into(), b"stop");
    }
    for l in loops {
        let _ = l.await;
    }
    let _ = prober.await;
}

/// Probes APNs every `every` in each served environment in fault (the relay
/// may still serve through another one); a probe that is not a relay fault
/// puts that environment back in service.
async fn probe_loop<P: Pusher>(
    shared: Arc<Shared<P>>,
    every: Duration,
    mut stop: watch::Receiver<bool>,
) {
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await; // first tick is immediate
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            r = stop.changed() => {
                if r.is_err() || *stop.borrow() {
                    return;
                }
                continue;
            }
        }
        let envs = shared
            .health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .probe_envs();
        for env in envs {
            // Abandoned on stop, so that `serve` does not wait for APNs.
            let outcome = tokio::select! {
                o = timeout(PUSH_TIMEOUT, shared.pusher.probe(env)) => {
                    o.unwrap_or(PushOutcome::Failed(0))
                }
                _ = stop.wait_for(|s| *s) => return,
            };
            // A probe answered 429 or 410 counts as healthy: APNs accepted
            // the relay's credentials and connection, only not the (dummy)
            // push.
            shared.record(outcome, env);
        }
    }
}

/// Accepts until `serve` closes the endpoint.
async fn accept_loop<P: Pusher>(ep: Endpoint, shared: Arc<Shared<P>>, conns: Arc<Conns>) {
    while let Some(incoming) = ep.accept().await {
        // The source address of an Initial can be spoofed: before counting
        // anything against it, the client must prove it (stateless Retry
        // token), as barking-node does.
        if !incoming.remote_address_validated() {
            if incoming.may_retry() {
                let _ = incoming.retry();
            } else {
                incoming.ignore();
            }
            continue;
        }
        // A stopping relay, or one whose APNs sends fail, steps aside: nodes
        // move on to another replica when the connection is refused.
        if shared.draining.load(Relaxed) || !shared.available() {
            incoming.refuse();
            continue;
        }
        // Refused before any handshake work if an address cap is reached.
        // The node is unknown until the handshake: the slot is a pending
        // one, counted apart, and `connection` settles it.
        let addr_groups = groups(incoming.remote_address().ip(), None);
        let Some(slot) = conns.try_acquire_pending(&addr_groups) else {
            incoming.refuse();
            continue;
        };
        tokio::spawn(connection(incoming, shared.clone(), slot, conns.lifetime));
    }
}

async fn connection<P: Pusher>(
    incoming: Incoming,
    shared: Arc<Shared<P>>,
    mut slot: ConnSlot,
    lifetime: Duration,
) {
    let Ok(Ok(conn)) = timeout(HANDSHAKE_TIMEOUT, async { incoming.accept()?.await }).await else {
        return;
    };
    let peer = Arc::new(Peer::of(&conn));
    // Caps that need the node: its own, and the reserve for node
    // certificates.
    if !slot.settle(peer.node) {
        conn.close(CLOSE_CAPS.into(), b"busy");
        return;
    }
    // The transport limits the open streams to MAX_STREAMS; the idle timeout
    // ends a silent connection, the lifetime a busy one.
    let serving = async {
        while let Ok((send, recv)) = conn.accept_bi().await {
            tokio::spawn(stream(
                send,
                recv,
                peer.clone(),
                conn.clone(),
                shared.clone(),
            ));
        }
    };
    tokio::select! {
        () = serving => {}
        () = tokio::time::sleep(lifetime) => conn.close(CLOSE_LIFETIME.into(), b"lifetime"),
    }
}

/// Who is at the other end of a connection.
struct Peer {
    /// The node of its client certificate, if it presented one.
    node: Option<NodeId>,
    /// Its groups (`crate::groups`), the node included.
    groups: Vec<Group>,
}

impl Peer {
    fn of(conn: &quinn::Connection) -> Peer {
        let node = tls::peer_node_id(conn);
        Peer {
            node,
            groups: groups(conn.remote_address().ip(), node),
        }
    }
}

async fn stream<P: Pusher>(
    mut send: SendStream,
    mut recv: RecvStream,
    peer: Arc<Peer>,
    conn: quinn::Connection,
    shared: Arc<Shared<P>>,
) {
    let req = timeout(
        STREAM_TIMEOUT,
        frame::read::<Request>(&mut recv, MAX_REQUEST_BYTES),
    )
    .await;
    let (resp, close) = match req {
        Ok(Ok(req)) => handle(req, &peer, &shared).await,
        Ok(Err(FrameError::Malformed)) => (Response::Error(ErrorReason::Malformed), false),
        Ok(Err(_)) | Err(_) => {
            let _ = recv.stop(STREAM_REFUSED.into());
            let _ = send.reset(STREAM_REFUSED.into());
            return;
        }
    };
    let bytes = frame::encode(&resp, MAX_RESPONSE_BYTES).unwrap_or_default();
    // Waits for the acknowledgement so that the response precedes any close.
    let sent = timeout(STREAM_TIMEOUT, async {
        send.write_all(&bytes).await.ok()?;
        send.finish().ok()?;
        send.stopped().await.ok()
    })
    .await;
    if !matches!(sent, Ok(Some(None))) {
        let _ = send.reset(STREAM_REFUSED.into());
    }
    if close {
        // Also drops any other stream still open on this connection. A node
        // sends one batch at a time per relay, so there is at most one.
        conn.close(CLOSE_UNAVAILABLE.into(), b"unavailable");
    }
}

/// The response, and whether to close the connection once it is delivered.
async fn handle<P: Pusher>(req: Request, peer: &Peer, shared: &Arc<Shared<P>>) -> (Response, bool) {
    let resp = match req {
        Request::Hello {
            version,
            min_version,
        } => {
            if min_version > version
                || !versions_overlap(min_version, version, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION)
            {
                return (Response::Error(ErrorReason::VersionTooOld), false);
            }
            Response::Hello {
                version: PROTOCOL_VERSION,
                min_version: MIN_PROTOCOL_VERSION,
                node_id: shared.node_id,
                pow_bits: 0,
                limits: Limits {
                    max_mailboxes_per_fetch: 1,
                    max_request_bytes: MAX_REQUEST_BYTES as u32,
                    max_response_bytes: MAX_RESPONSE_BYTES as u32,
                    wake: false,
                    max_chunk_bytes: 0,
                },
            }
        }
        Request::Wake { items } => {
            if items.len() > MAX_WAKE_ITEMS {
                return (Response::Error(ErrorReason::Malformed), false);
            }
            if peer.node.is_none() {
                // Only nodes wake devices (no certificate: not counted,
                // nothing opened).
                return (Response::Error(ErrorReason::Unsupported), false);
            }
            if shared.draining.load(Relaxed) {
                // Stopping: refused unopened (not counted), and the node
                // reroutes to another replica.
                return (Response::Error(ErrorReason::NodeFull), true);
            }
            if !shared.available() {
                // Refused unopened; an updated node reroutes on an error,
                // an older one when its next connection is refused.
                shared
                    .stats
                    .refused_unavailable
                    .fetch_add(items.len() as u64, Relaxed);
                return (Response::Error(ErrorReason::NodeFull), true);
            }
            if wake(items, &peer.groups, Instant::now(), shared).await {
                // An item was lost on the relay's side (budget, permits):
                // the node sends the batch to another replica. A device
                // refusal (expired, limited, replayed) is never told: nothing
                // about a device is revealed to the node.
                Response::Error(ErrorReason::NodeFull)
            } else {
                Response::Ok
            }
        }
        _ => Response::Error(ErrorReason::Unsupported),
    };
    (resp, false)
}

/// Takes the intake budget of the peer's groups, and the global one, before
/// any decryption, opens the granted items off the async workers, then
/// checks and limits each one. True if an item was lost on the relay's side
/// (over budget, no permit).
async fn wake<P: Pusher>(
    mut items: Vec<Vec<u8>>,
    peer: &[Group],
    now: Instant,
    shared: &Arc<Shared<P>>,
) -> bool {
    let stats = &shared.stats;
    let n = items.len();
    stats.wakes_in.fetch_add(n as u64, Relaxed);
    let granted = shared
        .intake
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take(peer, u32::try_from(n).unwrap_or(u32::MAX), now);
    let granted = usize::try_from(granted).map_or(n, |g| g.min(n));
    let mut lost = granted < n;
    stats.over_budget.fetch_add((n - granted) as u64, Relaxed);
    items.truncate(granted);
    if items.is_empty() {
        return lost;
    }
    let opener = shared.clone();
    let Ok(opened) = tokio::task::spawn_blocking(move || {
        items
            .into_iter()
            .map(|item| {
                let token = open(&opener.keys, &item);
                (item, token)
            })
            .collect::<Vec<_>>()
    })
    .await
    else {
        stats.invalid.fetch_add(granted as u64, Relaxed);
        return true;
    };
    let day = today();
    for (sealed, token) in opened {
        lost |= !wake_item(&sealed, token, day, peer, shared);
    }
    lost
}

/// Checks and limits one opened item, then spawns its push (not awaited: the
/// response to `Wake` does not wait for APNs). False if it was shed for lack
/// of a permit.
fn wake_item<P: Pusher>(
    sealed: &[u8],
    token: Option<WakeToken>,
    day: u64,
    peer: &[Group],
    shared: &Arc<Shared<P>>,
) -> bool {
    let stats = &shared.stats;
    let Some(token) = token else {
        stats.invalid.fetch_add(1, Relaxed);
        return true;
    };
    if u64::from(token.expires_day) < day {
        stats.expired.fetch_add(1, Relaxed);
        return true;
    }
    // Not served here: nothing is sent to Apple, and it spends neither a
    // permit nor device quota.
    if !shared.served.contains(&token.env) {
        stats.invalid.fetch_add(1, Relaxed);
        return true;
    }
    // Permit first: an item shed for lack of one spends no quota.
    let Some(permit) = shared.permits.acquire(peer) else {
        stats.shed.fetch_add(1, Relaxed);
        return false;
    };
    let verdict = shared
        .gate
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .admit(sealed, &token.apns_token, Instant::now());
    match verdict {
        Verdict::Push => {}
        Verdict::Replayed => {
            stats.replayed.fetch_add(1, Relaxed);
            return true;
        }
        Verdict::Limited => {
            stats.limited.fetch_add(1, Relaxed);
            return true;
        }
    }
    let shared = shared.clone();
    tokio::spawn(async move {
        let env = token.env;
        let outcome = timeout(PUSH_TIMEOUT, shared.pusher.push(token))
            .await
            .unwrap_or(PushOutcome::Failed(0));
        shared.record(outcome, env);
        match outcome {
            PushOutcome::Sent => shared.stats.sent.fetch_add(1, Relaxed),
            PushOutcome::Unregistered => shared.stats.unregistered.fetch_add(1, Relaxed),
            PushOutcome::Failed(code) => {
                shared.stats.record_failure(code);
                0
            }
        };
        // Released last: a drain that gets every permit back sees the
        // outcome counted.
        drop(permit);
    });
    true
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;
    use std::sync::atomic::{AtomicU16, AtomicUsize};

    use barking_proto::client::{Client, ClientError, Session};
    use barking_proto::push::{WakeReason, seal};

    use super::*;
    use crate::groups::groups;
    use crate::limit::INTAKE_PER_SEC_GLOBAL;

    /// A key that solves the node puzzle (as in `tests/relay.rs`).
    const SEED: [u8; 32] = [
        66, 125, 129, 83, 32, 106, 225, 91, 180, 232, 72, 26, 247, 131, 101, 82, 217, 244, 181, 75,
        156, 236, 14, 63, 198, 19, 50, 80, 99, 40, 172, 214,
    ];
    const PROBE_TEST_EVERY: Duration = Duration::from_millis(50);
    const WAIT: Duration = Duration::from_secs(10);

    /// Every push fails with 403 (bad credentials on the relay side); the
    /// probe answers `probe_code`, switchable during the test.
    struct Failing {
        pushes: AtomicUsize,
        probes: Mutex<Vec<ApnsEnv>>,
        probe_code: AtomicU16,
    }

    impl Failing {
        fn new(probe_code: u16) -> Arc<Self> {
            Arc::new(Failing {
                pushes: AtomicUsize::new(0),
                probes: Mutex::default(),
                probe_code: AtomicU16::new(probe_code),
            })
        }
    }

    impl Pusher for Failing {
        async fn push(&self, _token: WakeToken) -> PushOutcome {
            self.pushes.fetch_add(1, Relaxed);
            PushOutcome::Failed(403)
        }
        async fn probe(&self, env: ApnsEnv) -> PushOutcome {
            self.probes.lock().unwrap().push(env);
            PushOutcome::Failed(self.probe_code.load(Relaxed))
        }
    }

    /// Every push succeeds after `delay`.
    struct Slow {
        delay: Duration,
        started: AtomicUsize,
    }

    impl Slow {
        fn new(delay: Duration) -> Arc<Self> {
            Arc::new(Slow {
                delay,
                started: AtomicUsize::new(0),
            })
        }

        /// Waits until `n` pushes have started.
        async fn started(&self, n: usize) {
            let deadline = tokio::time::Instant::now() + WAIT;
            while self.started.load(Relaxed) < n {
                assert!(tokio::time::Instant::now() < deadline, "push never started");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    impl Pusher for Slow {
        async fn push(&self, _token: WakeToken) -> PushOutcome {
            self.started.fetch_add(1, Relaxed);
            tokio::time::sleep(self.delay).await;
            PushOutcome::Sent
        }
        async fn probe(&self, _env: ApnsEnv) -> PushOutcome {
            PushOutcome::Sent
        }
    }

    struct Relay {
        addr: SocketAddr,
        id: NodeId,
        stats: Arc<RelayStats>,
        key: SealKey,
        stop: watch::Sender<bool>,
        done: tokio::task::JoinHandle<()>,
    }

    fn start(pusher: Arc<Failing>) -> Relay {
        start_with(pusher, DRAIN_TIMEOUT)
    }

    fn start_with<P: Pusher>(pusher: Arc<P>, drain: Duration) -> Relay {
        start_envs(pusher, drain, vec![ApnsEnv::Sandbox])
    }

    fn start_envs<P: Pusher>(pusher: Arc<P>, drain: Duration, served: Vec<ApnsEnv>) -> Relay {
        let key = SigningKey::from_bytes(&SEED);
        let id = NodeId::from_public_key(&key.verifying_key());
        let endpoints = bind(&["127.0.0.1:0".to_string()], &key).unwrap();
        let addr = endpoints[0].local_addr().unwrap();
        let key = SealKey::from_secret(&[7u8; 32]);
        let stats = Arc::new(RelayStats::default());
        let (stop, rx) = watch::channel(false);
        let done = tokio::spawn(serve_inner(
            endpoints,
            id,
            vec![(3, key.clone())],
            pusher,
            stats.clone(),
            served,
            ConnLimits::default(),
            rx,
            PROBE_TEST_EVERY,
            drain,
            MAX_CONN_LIFETIME,
        ));
        Relay {
            addr,
            id,
            stats,
            key,
            stop,
            done,
        }
    }

    fn token(byte: u8, expires_day: u64) -> WakeToken {
        WakeToken {
            apns_token: vec![byte; 32],
            env: ApnsEnv::Sandbox,
            collapse: [byte; 16],
            expires_day: u32::try_from(expires_day).unwrap(),
            reason: WakeReason::Message,
        }
    }

    /// Connects as a node (client certificate), as `Wake` requires.
    async fn node_connect(relay: &Relay) -> Result<Session, ClientError> {
        let identity = tls::NodeIdentity::new(&SigningKey::from_bytes(&SEED));
        Client::connect_as(relay.addr, relay.id, &identity).await
    }

    impl Relay {
        fn sealed(&self, t: &WakeToken) -> Vec<u8> {
            seal(self.key.public(), 3, t, &mut rand::rng())
        }

        /// Five pushes failing on the relay side, one `Wake` each, then waits
        /// for the relay to step aside.
        async fn fail_five(&self, session: &barking_proto::client::Session) {
            for b in 1..=5u8 {
                session
                    .wake(vec![self.sealed(&token(b, today() + 1))])
                    .await
                    .unwrap();
            }
            let deadline = tokio::time::Instant::now() + WAIT;
            while !self.stats.unavailable.load(Relaxed) {
                assert!(tokio::time::Instant::now() < deadline, "never unavailable");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    fn prod_token(byte: u8, expires_day: u64) -> WakeToken {
        WakeToken {
            env: ApnsEnv::Production,
            ..token(byte, expires_day)
        }
    }

    #[tokio::test]
    async fn unserved_env_token_never_pushed() {
        // Production only: a sandbox token is invalid, no Apple call, no
        // quota (the same token still passes as production would).
        let pusher = Slow::new(Duration::ZERO);
        let relay = start_envs(pusher.clone(), DRAIN_TIMEOUT, vec![ApnsEnv::Production]);
        let session = node_connect(&relay).await.unwrap();
        let day = today() + 1;
        for _ in 0..40 {
            session
                .wake(vec![relay.sealed(&token(1, day))])
                .await
                .unwrap();
        }
        let s = relay.stats.snapshot();
        assert_eq!((s.invalid, s.limited, s.replayed, s.shed), (40, 0, 0, 0));
        assert_eq!(pusher.started.load(Relaxed), 0);
        // Same device token, served environment: not limited by the above.
        session
            .wake(vec![relay.sealed(&prod_token(1, day))])
            .await
            .unwrap();
        pusher.started(1).await;
        let _ = relay.stop.send(true);
    }

    #[tokio::test]
    async fn sandbox_faults_do_not_take_down_production() {
        // Both served; sandbox pushes fail on the relay side, production
        // keeps serving and sandbox is probed to recover.
        let pusher = Failing::new(403);
        let relay = start_envs(
            pusher.clone(),
            DRAIN_TIMEOUT,
            vec![ApnsEnv::Production, ApnsEnv::Sandbox],
        );
        let session = node_connect(&relay).await.unwrap();
        for b in 1..=8u8 {
            session
                .wake(vec![relay.sealed(&token(b, today() + 1))])
                .await
                .unwrap();
        }
        let deadline = tokio::time::Instant::now() + WAIT;
        while pusher.probes.lock().unwrap().is_empty() {
            assert!(tokio::time::Instant::now() < deadline, "never probed");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!relay.stats.unavailable.load(Relaxed));
        assert!(node_connect(&relay).await.is_ok());
        let _ = relay.stop.send(true);
    }

    #[tokio::test]
    async fn probe_checks_every_served_env() {
        // Both served and both failing: both are probed.
        struct FailingBoth(Arc<Failing>);
        impl Pusher for FailingBoth {
            async fn push(&self, _token: WakeToken) -> PushOutcome {
                PushOutcome::Failed(403)
            }
            async fn probe(&self, env: ApnsEnv) -> PushOutcome {
                self.0.probe(env).await
            }
        }
        let inner = Failing::new(403);
        let relay = start_envs(
            Arc::new(FailingBoth(inner.clone())),
            DRAIN_TIMEOUT,
            vec![ApnsEnv::Production, ApnsEnv::Sandbox],
        );
        let session = node_connect(&relay).await.unwrap();
        for b in 1..=5u8 {
            session
                .wake(vec![
                    relay.sealed(&token(b, today() + 1)),
                    relay.sealed(&prod_token(b, today() + 1)),
                ])
                .await
                .unwrap();
        }
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let p = inner.probes.lock().unwrap().clone();
            if p.contains(&ApnsEnv::Production) && p.contains(&ApnsEnv::Sandbox) {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "not both probed");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(relay.stats.unavailable.load(Relaxed));
        let _ = relay.stop.send(true);
    }

    #[tokio::test]
    async fn unavailable_relay_answers_node_full_unopened() {
        let pusher = Failing::new(403);
        let relay = start(pusher.clone());
        let session = node_connect(&relay).await.unwrap();
        relay.fail_five(&session).await;
        assert_eq!(relay.stats.snapshot().wakes_in, 5);

        let err = session
            .wake(vec![relay.sealed(&token(6, today() + 1))])
            .await
            .unwrap_err();
        assert!(
            matches!(err, ClientError::Refused(ErrorReason::NodeFull)),
            "{err:?}"
        );
        let s = relay.stats.snapshot();
        assert_eq!((s.wakes_in, s.refused_unavailable), (5, 1));
        assert_eq!(pusher.pushes.load(Relaxed), 5);
        // The connection is closed after the response.
        timeout(WAIT, session.connection().closed())
            .await
            .expect("connection closed after NodeFull");
        let _ = relay.stop.send(true);
    }

    #[tokio::test]
    async fn unavailable_relay_refuses_new_connections() {
        let relay = start(Failing::new(403));
        let session = node_connect(&relay).await.unwrap();
        relay.fail_five(&session).await;
        let r = timeout(WAIT, node_connect(&relay))
            .await
            .expect("refused promptly");
        assert!(
            matches!(r, Err(ClientError::ConnectionRefused)),
            "not an explicit refusal while unavailable: {:?}",
            r.err()
        );
        let _ = relay.stop.send(true);
    }

    #[tokio::test]
    async fn successful_probe_restores_service() {
        let pusher = Failing::new(403);
        let relay = start(pusher.clone());
        let session = node_connect(&relay).await.unwrap();
        relay.fail_five(&session).await;
        // Failing probes keep it aside.
        tokio::time::sleep(PROBE_TEST_EVERY * 4).await;
        assert!(relay.stats.unavailable.load(Relaxed));
        assert!(!pusher.probes.lock().unwrap().is_empty());
        assert!(
            pusher
                .probes
                .lock()
                .unwrap()
                .iter()
                .all(|e| *e == ApnsEnv::Sandbox)
        );
        // APNs now answers BadDeviceToken: credentials are fine again.
        pusher.probe_code.store(400, Relaxed);
        let deadline = tokio::time::Instant::now() + WAIT;
        let session = loop {
            if let Ok(s) = node_connect(&relay).await {
                break s;
            }
            assert!(tokio::time::Instant::now() < deadline, "never restored");
            tokio::time::sleep(PROBE_TEST_EVERY).await;
        };
        assert!(!relay.stats.unavailable.load(Relaxed));
        session
            .wake(vec![relay.sealed(&token(7, today() + 1))])
            .await
            .unwrap();
        let _ = relay.stop.send(true);
    }

    #[tokio::test]
    async fn wake_after_switch_is_refused_unopened() {
        let pusher = Failing::new(403);
        let relay = start(pusher.clone());
        let session = node_connect(&relay).await.unwrap();
        relay.fail_five(&session).await;
        let before = relay.stats.snapshot();
        // Would count as invalid and expired if opened.
        let garbage = vec![0xAB; 50];
        let expired = relay.sealed(&token(8, today() - 1));
        let err = session.wake(vec![garbage, expired]).await.unwrap_err();
        assert!(
            matches!(err, ClientError::Refused(ErrorReason::NodeFull)),
            "{err:?}"
        );
        let after = relay.stats.snapshot();
        assert_eq!(
            (after.wakes_in, after.invalid, after.expired),
            (before.wakes_in, before.invalid, before.expired)
        );
        assert_eq!(after.refused_unavailable, 2);
        assert_eq!(pusher.pushes.load(Relaxed), 5);
        let _ = relay.stop.send(true);
    }

    #[tokio::test]
    async fn shutdown_lets_inflight_push_finish() {
        let pusher = Slow::new(Duration::from_secs(2));
        let relay = start_with(pusher.clone(), DRAIN_TIMEOUT);
        let session = node_connect(&relay).await.unwrap();
        session
            .wake(vec![relay.sealed(&token(1, today() + 1))])
            .await
            .unwrap();
        pusher.started(1).await;
        let _ = relay.stop.send(true);
        timeout(WAIT, relay.done)
            .await
            .expect("serve ends once the push is done")
            .unwrap();
        assert_eq!(relay.stats.snapshot().sent, 1);
    }

    #[tokio::test]
    async fn wake_during_shutdown_gets_node_full() {
        let pusher = Slow::new(Duration::from_secs(2));
        let relay = start_with(pusher.clone(), DRAIN_TIMEOUT);
        let session = node_connect(&relay).await.unwrap();
        // One push in flight keeps the relay draining.
        session
            .wake(vec![relay.sealed(&token(1, today() + 1))])
            .await
            .unwrap();
        pusher.started(1).await;
        let _ = relay.stop.send(true);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let err = session
            .wake(vec![relay.sealed(&token(2, today() + 1))])
            .await
            .unwrap_err();
        assert!(
            matches!(err, ClientError::Refused(ErrorReason::NodeFull)),
            "{err:?}"
        );
        // Refused unopened.
        assert_eq!(relay.stats.snapshot().wakes_in, 1);
        assert_eq!(pusher.started.load(Relaxed), 1);
        timeout(WAIT, relay.done)
            .await
            .expect("serve ends")
            .unwrap();
        assert_eq!(relay.stats.snapshot().sent, 1);
    }

    #[tokio::test]
    async fn shutdown_does_not_wait_past_drain() {
        // A short bound keeps the test fast; `serve` uses DRAIN_TIMEOUT.
        let drain = Duration::from_secs(1);
        let pusher = Slow::new(Duration::from_secs(60));
        let relay = start_with(pusher.clone(), drain);
        let session = node_connect(&relay).await.unwrap();
        session
            .wake(vec![relay.sealed(&token(1, today() + 1))])
            .await
            .unwrap();
        pusher.started(1).await;
        let t0 = tokio::time::Instant::now();
        let _ = relay.stop.send(true);
        timeout(drain + Duration::from_secs(2), relay.done)
            .await
            .expect("serve ends within the drain bound")
            .unwrap();
        // It did wait for the blocked push, up to the bound.
        assert!(t0.elapsed() >= drain, "{:?}", t0.elapsed());
        assert_eq!(relay.stats.snapshot().sent, 0);
    }

    #[tokio::test]
    async fn new_connection_during_shutdown_is_refused_promptly() {
        let pusher = Slow::new(Duration::from_secs(2));
        let relay = start_with(pusher.clone(), DRAIN_TIMEOUT);
        let session = node_connect(&relay).await.unwrap();
        // One push in flight keeps the relay draining.
        session
            .wake(vec![relay.sealed(&token(1, today() + 1))])
            .await
            .unwrap();
        pusher.started(1).await;
        let _ = relay.stop.send(true);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let r = timeout(Duration::from_secs(1), node_connect(&relay))
            .await
            .expect("refused promptly, not left to time out");
        assert!(
            matches!(r, Err(ClientError::ConnectionRefused)),
            "not an explicit refusal while draining: {:?}",
            r.err()
        );
        assert!(!relay.done.is_finished(), "still draining");
    }

    /// F35: once the global intake budget is spent by other groups, nothing
    /// more is opened, and the node is told `NodeFull`.
    #[tokio::test]
    async fn global_intake_checked_before_open() {
        let stats = Arc::new(RelayStats::default());
        let key = SealKey::from_secret(&[7u8; 32]);
        let shared = Shared::new(
            NodeId([1; 32]),
            vec![(3, key)],
            Slow::new(Duration::ZERO),
            stats.clone(),
            vec![ApnsEnv::Sandbox],
        );
        let now = Instant::now();
        {
            let mut intake = shared.intake.lock().unwrap();
            let mut taken = 0;
            for i in 0..=255u8 {
                let g = groups(IpAddr::from([10, i, 0, 1]), Some(NodeId([i; 32])));
                taken += intake.take(&g, 400, now);
            }
            assert_eq!(taken, 2 * INTAKE_PER_SEC_GLOBAL);
        }
        let g = groups(IpAddr::from([192, 0, 2, 1]), Some(NodeId([0xEE; 32])));
        // Garbage: each one opened would count as invalid.
        let lost = wake(vec![vec![0xAB; 50]; 10], &g, now, &shared).await;
        assert!(lost, "items dropped over budget are a loss");
        let s = stats.snapshot();
        assert_eq!((s.wakes_in, s.over_budget, s.invalid), (10, 10, 0));
    }

    fn v6(a: u16, b: u16, c: u16, d: u16) -> IpAddr {
        IpAddr::V6(std::net::Ipv6Addr::new(0x2001, 0xdb8, a, b, c, d, 0, 1))
    }

    /// F7: one /48 cannot take more than its 256 slots whatever its /64s
    /// and /56s, and other peers keep theirs.
    #[test]
    fn one_48_cannot_hold_all_slots() {
        let conns = Conns::new(ConnLimits::default(), MAX_CONN_LIFETIME);
        // Six /56 of 64 slots each would be 384: the /48 stops at 256.
        let mut held = Vec::new();
        for i in 0..500u16 {
            let b = (i % 6) << 8 | (i / 6);
            if let Some(s) = conns.try_acquire(&groups(v6(1, b, 0, 0), None), true) {
                held.push(s);
            }
        }
        assert_eq!(held.len(), CONNS_PER_WIDE_GROUP as usize);
        assert!(
            conns
                .try_acquire(&groups(v6(2, 0, 0, 0), None), true)
                .is_some(),
            "another /48 is unaffected"
        );
        // One /64 stops at 16, one /56 at 64.
        let conns = Conns::new(ConnLimits::default(), MAX_CONN_LIFETIME);
        let same_64: Vec<_> = (0..20)
            .filter_map(|_| conns.try_acquire(&groups(v6(1, 0, 0, 0), None), true))
            .collect();
        assert_eq!(same_64.len(), 16);
        let conns = Conns::new(ConnLimits::default(), MAX_CONN_LIFETIME);
        let same_56: Vec<_> = (0..100u16)
            .filter_map(|i| conns.try_acquire(&groups(v6(1, i, 0, 0), None), true))
            .collect();
        assert_eq!(same_56.len(), 64);
    }

    #[test]
    fn node_cap_applies_after_the_handshake() {
        let conns = Conns::new(ConnLimits::default(), MAX_CONN_LIFETIME);
        let node = NodeId([9; 32]);
        let mut held = Vec::new();
        for i in 0..20u8 {
            let g = groups(IpAddr::from([10, i, 0, 1]), None);
            let mut slot = conns.try_acquire_pending(&g).unwrap();
            if slot.settle(Some(node)) {
                held.push(slot);
            }
        }
        assert_eq!(held.len(), CONNS_PER_NODE as usize);
        drop(held);
        let g = groups(IpAddr::from([10, 99, 0, 1]), None);
        let mut slot = conns.try_acquire_pending(&g).unwrap();
        assert!(slot.settle(Some(node)), "released slots are counted back");
    }

    #[test]
    fn authenticated_reserve_kept() {
        let limits = ConnLimits {
            max_connections: 10,
            max_connections_per_ip: 16,
        };
        let conns = Conns::new(limits, MAX_CONN_LIFETIME);
        let at = |i: u8| groups(IpAddr::from([10, i, 0, 1]), None);
        // 20 % of 10: two slots are kept for node certificates.
        let anon: Vec<_> = (0..8)
            .map(|i| conns.try_acquire(&at(i), false).unwrap())
            .collect();
        assert!(conns.try_acquire(&at(8), false).is_none());
        let n1 = conns.try_acquire(&at(8), true);
        let n2 = conns.try_acquire(&at(9), true);
        assert!(n1.is_some() && n2.is_some());
        assert!(conns.try_acquire(&at(10), true).is_none(), "global cap");
        drop((n1, n2));
        // Through a handshake: an anonymous peer is turned away at the
        // ceiling, a node settles in the reserve.
        let mut anon_hs = conns.try_acquire_pending(&at(11)).unwrap();
        assert!(!anon_hs.settle(None));
        drop(anon_hs);
        let mut node_hs = conns.try_acquire_pending(&at(12)).unwrap();
        assert!(node_hs.settle(Some(NodeId([1; 32]))));
        drop(anon);
        let mut free = conns.try_acquire_pending(&at(13)).unwrap();
        assert!(free.settle(None));
    }

    /// Stalled handshakes are counted apart: with the anonymous ceiling
    /// reached, they take at most a tenth of the slots, so the rest stays
    /// for node connections.
    #[test]
    fn pending_handshakes_cannot_crowd_out_nodes() {
        let limits = ConnLimits {
            max_connections: 100,
            max_connections_per_ip: 16,
        };
        let conns = Conns::new(limits, MAX_CONN_LIFETIME);
        let at = |i: u8| groups(IpAddr::from([10, i, 0, 1]), None);
        let anon: Vec<_> = (0..80)
            .map(|i| {
                let mut s = conns.try_acquire_pending(&at(i)).unwrap();
                assert!(s.settle(None));
                s
            })
            .collect();
        let mut pending: Vec<_> = (80..200)
            .filter_map(|i| conns.try_acquire_pending(&at(i)))
            .collect();
        assert_eq!(pending.len(), 10, "stalled handshakes are capped");
        // One of them times out: a node handshakes in the room it left and
        // settles into the reserve.
        pending.pop();
        let mut node = conns.try_acquire_pending(&at(250)).unwrap();
        assert!(node.settle(Some(NodeId([5; 32]))));
        // The node-only part really is there: ten nodes beyond the
        // anonymous ones are admitted while handshakes still stall.
        drop(pending);
        let nodes: Vec<_> = (0..9u8)
            .map(|i| {
                let mut s = conns.try_acquire_pending(&at(100 + i)).unwrap();
                assert!(s.settle(Some(NodeId([i; 32]))));
                s
            })
            .collect();
        drop((anon, nodes, node));
    }

    /// A few /48s cannot fill the pending ceiling: handshakes in progress
    /// have their own, lower, group caps.
    #[test]
    fn few_48s_cannot_fill_pending() {
        let conns = Conns::new(ConnLimits::default(), MAX_CONN_LIFETIME);
        assert_eq!(conns.pending_ceiling(), 1_000);
        let mut pending = Vec::new();
        for net in 0..4u16 {
            for i in 0..1_000u16 {
                let b = (i % 8) << 8 | (i / 8);
                if let Some(s) = conns.try_acquire_pending(&groups(v6(net, b, 0, 0), None)) {
                    pending.push(s);
                }
            }
        }
        assert!(pending.len() <= 4 * 32, "{}", pending.len());
        // Each /64 holds 4 at once.
        let one_64: Vec<_> = (0..10)
            .filter_map(|_| conns.try_acquire_pending(&groups(v6(9, 0, 0, 0), None)))
            .collect();
        assert_eq!(one_64.len(), 4);
        // A node from a fresh address still gets in.
        let mut node = conns
            .try_acquire_pending(&groups(v6(77, 0, 0, 0), None))
            .unwrap();
        assert!(node.settle(Some(NodeId([4; 32]))));
        // Pending slots released on settle and drop free their groups again.
        drop(pending);
        drop(one_64);
        assert!(conns.state.lock().unwrap().pending_per_group.is_empty());
    }

    #[test]
    fn relay_stream_window_bounded() {
        let dbg = format!("{:?}", transport_config());
        let req = MAX_REQUEST_BYTES;
        assert!(
            dbg.contains(&format!("stream_receive_window: {},", 2 * req)),
            "{dbg}"
        );
        assert!(
            dbg.contains(&format!(
                " receive_window: {},",
                MAX_STREAMS as usize * 2 * req
            )),
            "{dbg}"
        );
        assert!(
            dbg.contains(&format!(" send_window: {},", 4 * MAX_RESPONSE_BYTES)),
            "{dbg}"
        );
        assert!(dbg.contains("datagram_receive_buffer_size: None,"), "{dbg}");
    }

    /// F25: the relay advertises no datagram frame.
    #[tokio::test]
    async fn relay_refuses_datagrams() {
        let relay = start(Failing::new(200));
        let session = Client::connect(relay.addr, relay.id).await.unwrap();
        assert_eq!(session.connection().max_datagram_size(), None);
        let _ = relay.stop.send(true);
    }

    /// F10: a connection is closed after its lifetime.
    #[tokio::test]
    async fn connection_closed_after_lifetime() {
        let key = SigningKey::from_bytes(&SEED);
        let id = NodeId::from_public_key(&key.verifying_key());
        let endpoints = bind(&["127.0.0.1:0".to_string()], &key).unwrap();
        let addr = endpoints[0].local_addr().unwrap();
        let (stop, rx) = watch::channel(false);
        let done = tokio::spawn(serve_inner(
            endpoints,
            id,
            vec![(3, SealKey::from_secret(&[7u8; 32]))],
            Failing::new(200),
            Arc::new(RelayStats::default()),
            vec![ApnsEnv::Sandbox],
            ConnLimits::default(),
            rx,
            PROBE_TEST_EVERY,
            DRAIN_TIMEOUT,
            Duration::from_millis(300),
        ));
        let session = Client::connect(addr, id).await.unwrap();
        let reason = timeout(WAIT, session.connection().closed()).await.unwrap();
        assert!(
            matches!(reason, quinn::ConnectionError::ApplicationClosed(ref c) if c.error_code == CLOSE_LIFETIME.into()),
            "{reason:?}"
        );
        let _ = stop.send(true);
        let _ = done.await;
    }
}
