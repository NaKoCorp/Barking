//! QUIC server of the node (spec §3.2, §4, §5): network shell around the
//! rules of `rules`.
//!
//! Documented choices:
//! - **Database**: a single writer thread owns the write connection
//!   (`writer`): operations are serialized, so there is no race between the
//!   quota check and the insertion, and the operations waiting together are
//!   committed in one transaction (one fsync, at most `MAX_BATCH`); a result
//!   is handed back only after its commit. The queue is bounded: at most
//!   `max_db_jobs` (64) operations in progress or pending,
//!   `max(1, max_db_jobs / 16)` per address group (/64, /32) and
//!   `max(1, max_db_jobs / 8)` per /48 or /24; beyond that `RateLimited`. A
//!   deposit first goes through `rules::precheck` (shape, expiry, minimal
//!   proof) without taking a slot. The token is held until the result is
//!   handed back: abandoning the request only frees the slot once the work
//!   is committed.
//! - **Response memory**: each request reserves in advance the maximum size
//!   of its response (for `Fetch`: the page requested by the client,
//!   between 16 KiB and ~1 MiB, plus the encoding margin), then brought down
//!   to the encoded size. Three caps: one page per connection (1 MiB), 1/16
//!   of the global budget per address group (`max_response_bytes_per_ip`,
//!   4 MiB) and the global budget (`max_response_bytes_in_flight`, 64 MiB).
//!   Cap reached: `RateLimited`. The reservation is returned when the peer
//!   has acknowledged the whole response, or at the write deadline (stream
//!   then reset): `request_timeout + size / min_send_rate` (32 KiB/s), at
//!   most 60 s. Real memory: about twice the budget (items read from the
//!   database, encoded body, then copy held by quinn until acknowledgement).
//! - **Tasks**: the streams of a connection live in a `JoinSet` of the
//!   connection; the limiter slot is only returned after they end
//!   (abandoned on close).
//! - **Addresses**: a connection is only accepted after address validation
//!   (QUIC `Retry` token), so that a spoofed address does not reserve a slot
//!   in the limiter. The limiter groups by IP (/64 in IPv6) with caps per
//!   /56, /48 and /24, in memory only; no address is logged. An evicted
//!   connection (full table) is closed with the `CLOSE_EVICTED` code.
//! - **Timeouts**: handshake and `Hello` under `hello_timeout` (5 s);
//!   connection closed without a new request for `idle_timeout` (60 s, also
//!   the QUIC idle timeout); reading a request under `request_timeout`
//!   (10 s).
//! - **Streams**: at most `max_streams` (4) simultaneous bidirectional
//!   streams per connection, no unidirectional stream; reduced receive
//!   (256 KiB) and send (2 MiB) windows: bounded memory per connection.
//! - **Frames**: a frame that is too large, truncated or too slow closes the
//!   stream without a response; an unreadable body receives
//!   `Error(Malformed)`.
//! - **Throughput**: each request after `Hello` goes through the token
//!   bucket of its address group (`RateLimited` otherwise; a fetch costs
//!   `fetch_cost`); the bytes of each response are debited from it whether
//!   the response is acknowledged, cut, stopped by the peer or expired.
//!   After `MAX_CONSECUTIVE_REFUSALS` (20) consecutive throughput refusals,
//!   the connection is closed.
//! - **Purge** of expired items at startup then every 60 s.
//! - **Slots** (protocol 6): `PutSlot` and `DeleteSlot` carry a proof of
//!   work over the signed bytes (`slot::check_pow`) and the owner's
//!   signature. The proof at the base difficulty and the signature are
//!   checked before the database queue, and a `PutSlot` whose `seq` is
//!   older than `SLOT_SEQ_MAX_AGE_SECS` is `StaleSeq`. In the queue, a
//!   write to a slot held needs a newer `seq` (`StaleSeq`) and room for
//!   its growth (`NodeStore::slot_has_room`). Creating a slot needs the
//!   node within the slot's responsibility window when it runs a hash table
//!   (`NotResponsible`), room under `ServerConfig::slot_limits`
//!   (`NodeFull`), a proof at `SlotLimits::create_pow_bits` (the fill
//!   surcharge of a deposit plus `SLOT_CREATE_SURCHARGE`), and a creation
//!   token of the caller's address group (`SlotCreations`, `RateLimited`).
//!   A deletion pays the fill surcharge (`SlotLimits::pow_bits`). Slots are
//!   not replicated between nodes: the client writes to each responsible
//!   node.
//! - **Hash table** (`[dht]`, spec §3.3, §4): the identifier of a caller
//!   presenting a node certificate is read once per connection and passed to
//!   the table requests (`dht`). Without `[dht]`, they receive `Unsupported`
//!   and no table task starts. With it, two background tasks: table
//!   maintenance (`dht::maintain`) and replication between responsible
//!   nodes (`dht::replicate`).

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use barking_dht::DiversityLimits;
use barking_packet::Tier;
use barking_proto::client::MIN_PROTOCOL_VERSION;
use barking_proto::frame::{self, FrameError, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
use barking_proto::push::RelayRef;
use barking_proto::{
    ErrorReason, Limits, MAX_HOLDINGS_PER_PAGE, MAX_SLOT_PART, NodeId, PROTOCOL_VERSION, PutSlot,
    Request, Response, pow, slot, tls,
};
use ed25519_dalek::SigningKey;
use quinn::{Connection, Endpoint, Incoming, RecvStream, SendStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::config::DhtConfig;
use crate::dht::replicate::{self, PassReport};
use crate::dht::{Dht, maintain};
use crate::info::{InfoState, info_loop};
use crate::limits::{ConnectionSlot, GroupDbJob, LimitConfig, Limiter, SlotCreations, SlotLimits};
use crate::origin::{HickoryLookup, origin_loop};
use crate::rules::{self, MAX_MAILBOXES_PER_FETCH, Policy};
use crate::store::{
    MAX_SLOT_SEQ, NodeStore, PURGE_BATCH, PutOutcome, READERS, SLOT_SEQ_MAX_AGE_SECS, SlotReadRow,
};
use crate::wake::sender::{QuicWakeTransport, WakeSender};
use crate::wake::{self, WakeConfig};
use crate::writer::{MAX_BATCH, Writer};
use crate::{Error, Result};

/// Interval between purges of expired items.
pub const PURGE_INTERVAL: Duration = Duration::from_secs(60);
/// Packet bytes per fetch page: the margin leaves room for the encoding of
/// the response (lengths, cursor) under `MAX_RESPONSE_BYTES`.
pub const FETCH_PAGE_BYTES: usize = MAX_RESPONSE_BYTES - 32 * 1024;
/// Receive window per stream: a request is at most 64 KiB.
const STREAM_WINDOW: u32 = 2 * MAX_REQUEST_BYTES as u32;
/// Unacknowledged response bytes per connection.
const SEND_WINDOW: u64 = 2 * MAX_RESPONSE_BYTES as u64;

/// Encoding margin of a page (item lengths, cursor, header).
const PAGE_OVERHEAD: usize = 8 * 1024;
/// Maximum write deadline of a response.
pub const MAX_WRITE_DEADLINE: Duration = Duration::from_secs(60);
/// Response reservation of a request other than `Fetch`, `FindNode`,
/// `FindValue` and `GetSlot`.
const SMALL_RESPONSE_BYTES: usize = 4 * 1024;
/// Reservation of a `Slot` response: one part and the encoding margin.
const SLOT_RESPONSE_BYTES: usize = MAX_SLOT_PART + 1024;
/// Reservation of a `Nodes` response (20 records of under 200 bytes).
const NODES_RESPONSE_BYTES: usize = 8 * 1024;
/// Reservation of a `Holdings` page: 1,024 fingerprints and the encoding
/// margin.
const HOLDINGS_RESPONSE_BYTES: usize = MAX_HOLDINGS_PER_PAGE * 32 + 1024;
/// Consecutive throughput refusals before the connection is closed.
pub const MAX_CONSECUTIVE_REFUSALS: u32 = 20;

/// Default values from the spec (reused by the configuration).
pub const DEFAULT_MAX_RESPONSE_BYTES_IN_FLIGHT: usize = 64 << 20;
pub const DEFAULT_MAX_RESPONSE_BYTES_PER_IP: usize = 4 << 20;
pub const DEFAULT_MIN_SEND_RATE: u64 = 32 * 1024;
pub const DEFAULT_MAX_DB_JOBS: usize = 64;

/// Close codes (application).
const CLOSE_NORMAL: u32 = 0;
const CLOSE_PROTOCOL: u32 = 1;
const CLOSE_IDLE: u32 = 2;
const CLOSE_ABUSE: u32 = 3;
const CLOSE_EVICTED: u32 = 4;
const STREAM_REFUSED: u32 = 1;

pub struct ServerConfig {
    /// Already-bound UDP sockets (one per listen address).
    pub sockets: Vec<UdpSocket>,
    /// Identity key of the node.
    pub key: SigningKey,
    pub limits: LimitConfig,
    /// Caps on the durable slots held (protocol 6).
    pub slot_limits: SlotLimits,
    pub hello_timeout: Duration,
    pub idle_timeout: Duration,
    pub request_timeout: Duration,
    pub max_streams: u32,
    /// Response bytes in flight (reserved, unacknowledged), all peers combined.
    pub max_response_bytes_in_flight: usize,
    /// Response bytes in flight per address group (/64 in IPv6).
    pub max_response_bytes_per_ip: usize,
    /// Minimum expected rate of a reader: extends the write deadline of a
    /// response by `size / min_send_rate`.
    pub min_send_rate: u64,
    /// Database operations in progress or pending, all peers combined.
    pub max_db_jobs: usize,
    /// Share of a /48 or /24; `None`: `max_db_jobs / 8` (at least 1). That of
    /// a /64 or /32 is `max_db_jobs / 16` (at least 1).
    pub max_db_jobs_per_prefix: Option<usize>,
    /// Protocol versions served: `min_version..=version`.
    pub version: u16,
    pub min_version: u16,
    /// Observable gauges (tests, aggregated logs).
    pub stats: Arc<ServerStats>,
    /// Hash table between nodes; `None`: disabled.
    pub dht: Option<DhtConfig>,
    /// Tests: brings all the table maintenance and replication cadences down
    /// to this period. `None`: spec values.
    pub dht_tick: Option<Duration>,
    /// Tests only, never read from the configuration: diversity limits on the
    /// table's addresses. Default: those of the spec. The network tests lift
    /// them, all their nodes sharing the /24 of 127.0.0.1.
    pub dht_diversity: DiversityLimits,
    /// Wake subscriptions and wake-ups (`[wake]`).
    pub wake: WakeConfig,
    /// Allow wake-ups to relays on private addresses. Follows
    /// `dht.allow_private_addrs` (tests, local networks); default: false.
    pub wake_allow_private: bool,
    /// `[info] origin_lookup`; default: false (tests never query DNS).
    pub origin_lookup: bool,
    /// `[info] probe_relays`: the push relays whose link the node probes
    /// and reports; default: none.
    pub probe_relays: Vec<RelayRef>,
    /// Tests only (feature `test-harness`, never in a production build),
    /// never read from the configuration: answers `Ok` to `Deposit` and
    /// `Store` without keeping anything, as a node that loses messages
    /// would. Default: false.
    #[cfg(feature = "test-harness")]
    pub test_swallow_deposits: bool,
    /// Tests only (feature `test-harness`): delays every response (`Hello`
    /// included) by this much, as a slow link would. Default: `None`.
    #[cfg(feature = "test-harness")]
    pub test_response_delay: Option<Duration>,
    /// Tests only (feature `test-harness`): sends every response after
    /// `Hello` at this many bytes per second at most, as a slow link would
    /// (the write deadline still applies). Default: `None`.
    #[cfg(feature = "test-harness")]
    pub test_send_rate: Option<u64>,
    /// Tests only (feature `test-harness`): period of the purge loop, instead
    /// of `PURGE_INTERVAL`. Default: `None`.
    #[cfg(feature = "test-harness")]
    pub test_purge_interval: Option<Duration>,
    /// Tests only (feature `test-harness`): closes a connection once it has
    /// answered this many `Fetch` requests, as a lost link would.
    /// Default: `None`.
    #[cfg(feature = "test-harness")]
    pub test_close_after_fetches: Option<u32>,
}

/// Gauge: current value and maximum reached.
#[derive(Debug, Default)]
pub struct Gauge {
    now: AtomicUsize,
    peak: AtomicUsize,
}

impl Gauge {
    pub fn now(&self) -> usize {
        self.now.load(Ordering::Relaxed)
    }

    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    /// Maximum reached since the last call, then the peak is reset to the
    /// current value (periodic reports).
    pub fn take_peak(&self) -> usize {
        self.peak
            .swap(self.now.load(Ordering::Relaxed), Ordering::Relaxed)
    }

    fn add(&self, n: usize) {
        let v = self.now.fetch_add(n, Ordering::Relaxed) + n;
        self.peak.fetch_max(v, Ordering::Relaxed);
    }

    fn sub(&self, n: usize) {
        self.now.fetch_sub(n, Ordering::Relaxed);
    }
}

/// Server gauges (no per-peer data).
#[derive(Debug, Default)]
pub struct ServerStats {
    /// Database operations in progress or pending.
    pub db_jobs: Gauge,
    /// Reserved response bytes.
    pub response_bytes: Gauge,
    /// Open connections.
    pub connections: Gauge,
    /// Accepted deposits (cumulative since the last `drain`).
    deposits_ok: AtomicU64,
    /// Fetches served.
    fetches: AtomicU64,
    /// Expired rows purged.
    purged: AtomicU64,
    /// Wake-up orders handed to a relay (one per order, not per batch).
    wake_sent: AtomicU64,
    /// Wake-up orders abandoned after the single retry failed.
    wake_failed: AtomicU64,
    /// Wake-up orders lost because the sender queue was full.
    wake_dropped: AtomicU64,
    /// Wake-up orders sent through another replica after a refusal (also
    /// counted in `wake_sent`).
    wake_rerouted: AtomicU64,
    /// Refusals per reason (index: `reason_index`).
    refusals: [AtomicU64; REASONS.len()],
    /// Replication: since startup, and since the last `drain`.
    replication: Mutex<ReplicationStats>,
    replication_period: Mutex<ReplicationStats>,
}

/// Numbers of the last passes that replicated something, kept.
const SENDING_PASSES_KEPT: usize = 64;

/// Replication passes: count, sum of the tallies and last tally.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplicationStats {
    pub passes: u64,
    pub total: PassReport,
    pub last: Option<PassReport>,
    /// Numbers (1, 2…) of the last `SENDING_PASSES_KEPT` passes of which at
    /// least one send was accepted.
    pub sending_passes: VecDeque<u64>,
}

impl ReplicationStats {
    fn record(&mut self, r: &PassReport) {
        self.passes += 1;
        self.total.add(r);
        self.last = Some(r.clone());
        if r.sent > 0 {
            if self.sending_passes.len() >= SENDING_PASSES_KEPT {
                self.sending_passes.pop_front();
            }
            self.sending_passes.push_back(self.passes);
        }
    }
}

/// Error reasons, in the order of `reason_index`.
const REASONS: [ErrorReason; 17] = [
    ErrorReason::VersionTooOld,
    ErrorReason::Malformed,
    ErrorReason::Expired,
    ErrorReason::TooFarInFuture,
    ErrorReason::WrongTier,
    ErrorReason::PowTooWeak,
    ErrorReason::UnknownAckTarget,
    ErrorReason::MailboxFull,
    ErrorReason::NodeFull,
    ErrorReason::RateLimited,
    ErrorReason::TooManyMailboxes,
    ErrorReason::Unsupported,
    ErrorReason::NotResponsible,
    ErrorReason::StaleSeq,
    ErrorReason::NotFound,
    ErrorReason::SlotProofRequired,
    ErrorReason::SlotTooLarge,
];

fn reason_index(r: ErrorReason) -> usize {
    // No wildcard: a new reason makes compilation fail here.
    match r {
        ErrorReason::VersionTooOld => 0,
        ErrorReason::Malformed => 1,
        ErrorReason::Expired => 2,
        ErrorReason::TooFarInFuture => 3,
        ErrorReason::WrongTier => 4,
        ErrorReason::PowTooWeak => 5,
        ErrorReason::UnknownAckTarget => 6,
        ErrorReason::MailboxFull => 7,
        ErrorReason::NodeFull => 8,
        ErrorReason::RateLimited => 9,
        ErrorReason::TooManyMailboxes => 10,
        ErrorReason::Unsupported => 11,
        ErrorReason::NotResponsible => 12,
        ErrorReason::StaleSeq => 13,
        ErrorReason::NotFound => 14,
        ErrorReason::SlotProofRequired => 15,
        ErrorReason::SlotTooLarge => 16,
    }
}

impl ServerStats {
    /// Counts a refusal (never an address, mailbox or packet identifier).
    pub fn refuse(&self, reason: ErrorReason) {
        self.refusals[reason_index(reason)].fetch_add(1, Ordering::Relaxed);
    }

    pub fn deposit_ok(&self) {
        self.deposits_ok.fetch_add(1, Ordering::Relaxed);
    }

    pub fn fetch_served(&self) {
        self.fetches.fetch_add(1, Ordering::Relaxed);
    }

    pub fn purged(&self, n: usize) {
        self.purged.fetch_add(n as u64, Ordering::Relaxed);
    }

    pub fn add_wake_sent(&self, n: u64) {
        self.wake_sent.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_wake_failed(&self, n: u64) {
        self.wake_failed.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_wake_dropped(&self, n: u64) {
        self.wake_dropped.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_wake_rerouted(&self, n: u64) {
        self.wake_rerouted.fetch_add(n, Ordering::Relaxed);
    }

    /// Wake-up orders sent since the last `drain`.
    pub fn wake_sent(&self) -> u64 {
        self.wake_sent.load(Ordering::Relaxed)
    }

    /// Wake-up orders abandoned since the last `drain`.
    pub fn wake_failed(&self) -> u64 {
        self.wake_failed.load(Ordering::Relaxed)
    }

    /// Wake-up orders dropped (full queue) since the last `drain`.
    pub fn wake_dropped(&self) -> u64 {
        self.wake_dropped.load(Ordering::Relaxed)
    }

    /// Wake-up orders rerouted after a refusal since the last `drain`.
    pub fn wake_rerouted(&self) -> u64 {
        self.wake_rerouted.load(Ordering::Relaxed)
    }

    /// Counts a replication pass.
    pub fn replicated(&self, r: &PassReport) {
        for m in [&self.replication, &self.replication_period] {
            m.lock().unwrap_or_else(PoisonError::into_inner).record(r);
        }
    }

    /// Replication passes since startup.
    pub fn replication(&self) -> ReplicationStats {
        self.replication
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Collects the counters since the last call (reset to zero, peaks
    /// brought down to the current value): one report per period.
    pub fn drain(&self) -> Report {
        let take = |c: &AtomicU64| c.swap(0, Ordering::Relaxed);
        Report {
            deposits_ok: take(&self.deposits_ok),
            fetches: take(&self.fetches),
            purged: take(&self.purged),
            wake_sent: take(&self.wake_sent),
            wake_failed: take(&self.wake_failed),
            wake_dropped: take(&self.wake_dropped),
            wake_rerouted: take(&self.wake_rerouted),
            refusals: REASONS
                .iter()
                .map(|r| (*r, take(&self.refusals[reason_index(*r)])))
                .filter(|(_, n)| *n > 0)
                .collect(),
            connections: self.connections.now(),
            connections_peak: self.connections.take_peak(),
            db_jobs_peak: self.db_jobs.take_peak(),
            response_bytes_peak: self.response_bytes.take_peak(),
            replication: std::mem::take(
                &mut *self
                    .replication_period
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
            ),
        }
    }
}

/// Aggregated counters of a period (no per-peer data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub deposits_ok: u64,
    pub fetches: u64,
    pub purged: u64,
    /// Wake-up orders sent, abandoned after the retry, dropped (full queue).
    pub wake_sent: u64,
    pub wake_failed: u64,
    pub wake_dropped: u64,
    /// Of `wake_sent`, those that reached another replica after a refusal.
    pub wake_rerouted: u64,
    /// Refusals per reason (zero reasons omitted).
    pub refusals: Vec<(ErrorReason, u64)>,
    pub connections: usize,
    pub connections_peak: usize,
    pub db_jobs_peak: usize,
    pub response_bytes_peak: usize,
    /// Replication passes of the period (`last`: the latest).
    pub replication: ReplicationStats,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "deposits accepted: {}, fetches: {}, expired purged: {}, refusals: ",
            self.deposits_ok, self.fetches, self.purged
        )?;
        if self.refusals.is_empty() {
            f.write_str("none")?;
        }
        for (i, (r, n)) in self.refusals.iter().enumerate() {
            write!(f, "{}{r:?}={n}", if i == 0 { "" } else { ", " })?;
        }
        write!(
            f,
            ", open connections: {} (peak {}), database operations peak: {}, response bytes peak: {}",
            self.connections, self.connections_peak, self.db_jobs_peak, self.response_bytes_peak
        )?;
        if self.wake_sent + self.wake_failed + self.wake_dropped > 0 {
            write!(
                f,
                ", wake-ups: {} sent, {} failed, {} dropped, rerouted: {}",
                self.wake_sent, self.wake_failed, self.wake_dropped, self.wake_rerouted
            )?;
        }
        if self.replication.passes > 0 {
            write!(
                f,
                ", replication: {} passes, {}",
                self.replication.passes, self.replication.total
            )?;
        }
        Ok(())
    }
}

/// Logs an aggregated report every period (no address).
pub async fn report_loop(stats: Arc<ServerStats>, every: Duration) {
    let mut tick = tokio::time::interval(every);
    tick.tick().await;
    loop {
        tick.tick().await;
        tracing::info!("{}", stats.drain());
    }
}

/// Global token budget, mirrored in a gauge.
struct Budget {
    sem: Arc<Semaphore>,
    stats: Arc<ServerStats>,
    gauge: fn(&ServerStats) -> &Gauge,
}

impl Budget {
    fn new(cap: usize, stats: Arc<ServerStats>, gauge: fn(&ServerStats) -> &Gauge) -> Arc<Budget> {
        Arc::new(Budget {
            sem: Arc::new(Semaphore::new(cap)),
            stats,
            gauge,
        })
    }

    fn gauge(&self) -> &Gauge {
        (self.gauge)(&self.stats)
    }

    fn held(self: &Arc<Self>, permit: OwnedSemaphorePermit) -> Held {
        self.gauge().add(permit.num_permits());
        Held {
            budget: Arc::clone(self),
            permit: Some(permit),
        }
    }

    /// Reserves `n` tokens without waiting.
    fn try_take(self: &Arc<Self>, n: usize) -> Option<Held> {
        let n = u32::try_from(n).ok()?;
        let permit = Arc::clone(&self.sem).try_acquire_many_owned(n).ok()?;
        Some(self.held(permit))
    }

    /// Reserves `n` tokens, waiting if needed (internal tasks).
    async fn take(self: &Arc<Self>, n: u32) -> Option<Held> {
        let permit = Arc::clone(&self.sem).acquire_many_owned(n).await.ok()?;
        Some(self.held(permit))
    }
}

/// Reserved tokens, returned on drop.
struct Held {
    budget: Arc<Budget>,
    permit: Option<OwnedSemaphorePermit>,
}

impl Held {
    /// Brings the reservation down to `keep` tokens.
    fn shrink(&mut self, keep: usize) {
        if let Some(p) = self.permit.as_mut() {
            let extra = p.num_permits().saturating_sub(keep);
            if let Some(e) = p.split(extra) {
                // Gauge decremented before the tokens become free again.
                self.budget.gauge().sub(e.num_permits());
                drop(e);
            }
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(p) = self.permit.take() {
            self.budget.gauge().sub(p.num_permits());
            drop(p);
        }
    }
}

impl ServerConfig {
    /// Spec values.
    pub fn new(sockets: Vec<UdpSocket>, key: SigningKey) -> ServerConfig {
        ServerConfig {
            sockets,
            key,
            limits: LimitConfig::default(),
            slot_limits: SlotLimits::default(),
            hello_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(60),
            request_timeout: Duration::from_secs(10),
            max_streams: 4,
            max_response_bytes_in_flight: DEFAULT_MAX_RESPONSE_BYTES_IN_FLIGHT,
            max_response_bytes_per_ip: DEFAULT_MAX_RESPONSE_BYTES_PER_IP,
            min_send_rate: DEFAULT_MIN_SEND_RATE,
            max_db_jobs: DEFAULT_MAX_DB_JOBS,
            max_db_jobs_per_prefix: None,
            version: PROTOCOL_VERSION,
            min_version: MIN_PROTOCOL_VERSION,
            stats: Arc::new(ServerStats::default()),
            dht: None,
            dht_tick: None,
            dht_diversity: DiversityLimits::SPEC,
            wake: WakeConfig::default(),
            wake_allow_private: false,
            origin_lookup: false,
            probe_relays: Vec::new(),
            #[cfg(feature = "test-harness")]
            test_swallow_deposits: false,
            #[cfg(feature = "test-harness")]
            test_response_delay: None,
            #[cfg(feature = "test-harness")]
            test_send_rate: None,
            #[cfg(feature = "test-harness")]
            test_purge_interval: None,
            #[cfg(feature = "test-harness")]
            test_close_after_fetches: None,
        }
    }
}

/// State shared by all connections.
pub(crate) struct Shared {
    /// Single writer of the database (group commit).
    writer: Writer,
    /// Read connections (`READERS`); empty for a database in memory.
    readers: Vec<Mutex<NodeStore>>,
    /// Reader tried first by the next read.
    next_reader: AtomicUsize,
    pub(crate) policy: Policy,
    slot_limits: SlotLimits,
    /// Slot creations left per address group (`SlotLimits::creations_per_day`).
    slot_creations: Arc<SlotCreations>,
    node_id: NodeId,
    version: u16,
    min_version: u16,
    hello_timeout: Duration,
    idle_timeout: Duration,
    request_timeout: Duration,
    limiter: Arc<Limiter>,
    db: Arc<Budget>,
    /// Database operations in progress or pending per address group.
    db_jobs_per_group: u32,
    /// Same per /48 (IPv6) or /24 (IPv4).
    db_jobs_per_prefix: u32,
    responses: Arc<Budget>,
    response_bytes_per_ip: usize,
    min_send_rate: u64,
    stats: Arc<ServerStats>,
    /// Hash table, if `[dht]` is configured.
    dht: Option<Arc<Dht>>,
    wake: WakeConfig,
    /// Signals the wake loop that a message arrived.
    pub(crate) wake_signal: wake::WakeSignal,
    /// `None` when wake-ups are disabled.
    wake_sender: Option<WakeSender>,
    /// Precomputed `Info` report.
    info: Arc<InfoState>,
    /// Tests only: see `ServerConfig::test_swallow_deposits`.
    #[cfg(feature = "test-harness")]
    swallow_deposits: bool,
    /// Tests only: see `ServerConfig::test_response_delay`.
    #[cfg(feature = "test-harness")]
    response_delay: Option<Duration>,
    /// Tests only: see `ServerConfig::test_send_rate`.
    #[cfg(feature = "test-harness")]
    send_rate: Option<u64>,
    /// Tests only: see `ServerConfig::test_purge_interval`.
    #[cfg(feature = "test-harness")]
    purge_interval: Option<Duration>,
    /// Tests only: see `ServerConfig::test_close_after_fetches`.
    #[cfg(feature = "test-harness")]
    close_after_fetches: Option<u32>,
}

impl Shared {
    pub(crate) fn stats(&self) -> &ServerStats {
        &self.stats
    }

    /// Tests only: the artificial delay before a response, if configured.
    async fn test_delay(&self) {
        #[cfg(feature = "test-harness")]
        if let Some(d) = self.response_delay {
            tokio::time::sleep(d).await;
        }
    }

    /// Tests only: this node loses what it accepts.
    fn swallows_deposits(&self) -> bool {
        #[cfg(feature = "test-harness")]
        return self.swallow_deposits;
        #[cfg(not(feature = "test-harness"))]
        false
    }

    /// Tests only: closes the connection of `state` once it has answered
    /// the configured number of `Fetch` requests.
    fn test_count_fetch(&self, state: &ConnState) {
        #[cfg(feature = "test-harness")]
        if let Some(n) = self.close_after_fetches
            && state.fetches.fetch_add(1, Ordering::Relaxed) + 1 >= n
        {
            state.conn.close(CLOSE_NORMAL.into(), b"test");
        }
        #[cfg(not(feature = "test-harness"))]
        let _ = state;
    }

    /// Sends a response (see `respond`), paced in tests if configured.
    async fn send_response(&self, send: &mut SendStream, bytes: &[u8]) -> bool {
        let limit = self.write_deadline(bytes.len());
        #[cfg(feature = "test-harness")]
        if let Some(rate) = self.send_rate {
            return respond_paced(send, bytes, limit, rate).await;
        }
        respond(send, bytes, limit).await
    }

    /// Write deadline of a response of `len` bytes.
    fn write_deadline(&self, len: usize) -> Duration {
        write_deadline(self.request_timeout, len, self.min_send_rate)
    }
}

/// `request_timeout + len / rate`, at most `MAX_WRITE_DEADLINE`.
pub fn write_deadline(request_timeout: Duration, len: usize, rate: u64) -> Duration {
    let extra = Duration::from_secs_f64(len as f64 / rate.max(1) as f64);
    request_timeout
        .saturating_add(extra)
        .min(MAX_WRITE_DEADLINE)
}

/// Page size served for a request of `max_bytes`.
pub fn fetch_page_bytes(max_bytes: u32) -> usize {
    (max_bytes as usize).clamp(barking_proto::MIN_PAGE_BYTES as usize, FETCH_PAGE_BYTES)
}

/// Response reservation of a page: the page, or a single larger item
/// (tier L), plus the encoding margin.
fn fetch_reserve(max_bytes: u32) -> usize {
    (fetch_page_bytes(max_bytes).max(Tier::L.size()) + PAGE_OVERHEAD).min(MAX_RESPONSE_BYTES)
}

/// Outcome of a database operation.
pub(crate) enum Stored<T> {
    Done(T),
    /// Database queue full.
    Busy,
    /// Internal error (logged).
    Failed,
}

/// Tests only: seconds added to the clock of every node of the process
/// (`testing::set_clock_offset`).
#[cfg(feature = "test-harness")]
pub(crate) static TEST_CLOCK_OFFSET: AtomicU64 = AtomicU64::new(0);

pub(crate) fn unix_now() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    #[cfg(feature = "test-harness")]
    let now = now.saturating_add(TEST_CLOCK_OFFSET.load(Ordering::Relaxed));
    now
}

impl Shared {
    /// Runs `f` on the database, outside the async loop. `wait`: waits for a
    /// slot in the queue (internal tasks) instead of answering `Busy`.
    /// `group`: the request comes from this address group, which is only
    /// entitled to `db_jobs_per_group` slots at a time (`Busy` beyond).
    pub(crate) async fn with_store<T: Send + 'static>(
        self: &Arc<Self>,
        wait: bool,
        group: Option<&ConnectionSlot>,
        f: impl FnOnce(&mut NodeStore, &Policy) -> Result<T> + Send + 'static,
    ) -> Stored<T> {
        let Some(slots) = self.db_slots(wait, group).await else {
            return Stored::Busy;
        };
        // The slots are returned when the result is handed back, after the
        // commit, even if the request was abandoned in the meantime.
        match self.writer.run(f, slots).await {
            Some(Ok(v)) => Stored::Done(v),
            Some(Err(e)) => {
                tracing::error!("internal storage error: {e}");
                Stored::Failed
            }
            None => {
                tracing::error!("storage operation not completed");
                Stored::Failed
            }
        }
    }

    /// Runs the read `f` on a read connection, outside the async loop and
    /// beside the writer, with the same queue as `with_store` (without
    /// waiting). It sees committed data only, so the effect of any `Ok`
    /// already sent. Database in memory: through the writer.
    pub(crate) async fn with_reader<T: Send + 'static>(
        self: &Arc<Self>,
        group: Option<&ConnectionSlot>,
        f: impl FnOnce(&NodeStore) -> Result<T> + Send + 'static,
    ) -> Stored<T> {
        if self.readers.is_empty() {
            return self.with_store(false, group, move |s, _| f(s)).await;
        }
        let Some(slots) = self.db_slots(false, group).await else {
            return Stored::Busy;
        };
        let me = Arc::clone(self);
        let r = tokio::task::spawn_blocking(move || {
            let _slots = slots;
            f(&me.reader())
        })
        .await;
        match r {
            Ok(Ok(v)) => Stored::Done(v),
            Ok(Err(e)) => {
                tracing::error!("internal storage error: {e}");
                Stored::Failed
            }
            Err(_) => {
                tracing::error!("storage task interrupted");
                Stored::Failed
            }
        }
    }

    /// A slot of the database queue and, for a request of `group`, one of its
    /// share; `None`: queue or share full.
    async fn db_slots(
        &self,
        wait: bool,
        group: Option<&ConnectionSlot>,
    ) -> Option<(Held, Option<GroupDbJob>)> {
        let group_job = match group {
            Some(g) => Some(g.try_db_job(self.db_jobs_per_group, self.db_jobs_per_prefix)?),
            None => None,
        };
        let slot = if wait {
            self.db.take(1).await
        } else {
            self.db.try_take(1)
        }?;
        Some((slot, group_job))
    }

    /// A free read connection, else the next one in turn (waiting for it).
    fn reader(&self) -> std::sync::MutexGuard<'_, NodeStore> {
        let n = self.readers.len();
        let first = self.next_reader.fetch_add(1, Ordering::Relaxed) % n;
        (0..n)
            .find_map(|i| self.readers[(first + i) % n].try_lock().ok())
            .unwrap_or_else(|| {
                self.readers[first]
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
            })
    }
}

/// Runs the node until `shutdown`.
pub async fn run(
    config: ServerConfig,
    store: NodeStore,
    policy: Policy,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<()> {
    policy.validate()?;
    if config.min_version > config.version {
        return Err(Error::Config("min_version > version".into()));
    }
    if config.sockets.is_empty() {
        return Err(Error::Config("no listen address".into()));
    }
    if config.max_db_jobs == 0
        || config.max_response_bytes_in_flight < MAX_RESPONSE_BYTES
        || config.max_response_bytes_per_ip < MAX_RESPONSE_BYTES
        || config.min_send_rate == 0
    {
        return Err(Error::Config(
            "max_db_jobs or min_send_rate is zero, or response budget under 1 MiB".into(),
        ));
    }

    let mut qcfg = tls::quinn_server_config(&config.key);
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(config.max_streams.into())
        .max_concurrent_uni_streams(0u32.into())
        .stream_receive_window(STREAM_WINDOW.into())
        // Memory held per connection is bounded: 256 KiB on receive, 2 MiB of
        // responses awaiting acknowledgement.
        .receive_window((2 * STREAM_WINDOW).into())
        .send_window(SEND_WINDOW)
        .max_idle_timeout(Some(
            config
                .idle_timeout
                .try_into()
                .map_err(|_| Error::Config("idle_timeout too large".into()))?,
        ));
    qcfg.transport_config(Arc::new(transport));
    qcfg.migration(false);

    let runtime =
        quinn::default_runtime().ok_or_else(|| Error::Config("no tokio runtime".into()))?;
    let mut endpoints = Vec::new();
    for socket in config.sockets {
        endpoints.push(Endpoint::new(
            quinn::EndpointConfig::default(),
            Some(qcfg.clone()),
            socket,
            runtime.clone(),
        )?);
    }
    // Outbound calls to peers leave from the same endpoints, hence from the
    // same UDP port (spec §3.3).
    // Without a public address, the table is disabled (spec §8).
    let dht_cfg = config.dht.filter(|d| {
        let has_addr = d.public_v4.is_some() || d.public_v6.is_some();
        if !has_addr {
            tracing::warn!("[dht] without public_addr: table disabled, plain relay");
        }
        has_addr
    });
    // Own public address, as published in its record (IPv4 preferred).
    let own_addr = dht_cfg.as_ref().and_then(|d| {
        d.public_v4
            .map(|a| IpAddr::V4(*a.ip()))
            .or_else(|| d.public_v6.map(|a| IpAddr::V6(*a.ip())))
    });
    let dht = dht_cfg.map(|d| {
        Arc::new(Dht::new(
            config.key.clone(),
            d,
            endpoints.clone(),
            db_jobs_per_group(config.max_db_jobs),
            config.dht_tick,
            config.dht_diversity,
        ))
    });

    // A database read failure arms the signal: at worst, needless rounds.
    let subscriptions_held = wake::has_subscriptions(&store).unwrap_or(true);
    let readers = match store.file_path() {
        Some(path) => (0..READERS)
            .map(|_| NodeStore::open_reader(&path).map(Mutex::new))
            .collect::<Result<Vec<_>>>()?,
        None => Vec::new(),
    };
    // Read connection of the `Info` measurements (none for a database in
    // memory: the report then stays at its initial values).
    let info_store = store.file_path().map(NodeStore::open_reader).transpose()?;
    let writer = Writer::spawn(store, policy, MAX_BATCH)?;
    let wake_sender = config.wake.enabled.then(|| {
        WakeSender::spawn(
            QuicWakeTransport::new(config.wake_allow_private),
            Arc::clone(&config.stats),
        )
    });
    let info = Arc::new(InfoState::new(
        policy.storage_max_bytes,
        &config.wake,
        config.version,
    ));
    let shared = Arc::new(Shared {
        writer,
        readers,
        next_reader: AtomicUsize::new(0),
        policy,
        slot_limits: config.slot_limits,
        slot_creations: Arc::new(SlotCreations::new(config.slot_limits.creations_per_day)),
        node_id: NodeId::from_public_key(&config.key.verifying_key()),
        version: config.version,
        min_version: config.min_version,
        hello_timeout: config.hello_timeout,
        idle_timeout: config.idle_timeout,
        request_timeout: config.request_timeout,
        limiter: Limiter::new(config.limits),
        db: Budget::new(config.max_db_jobs, Arc::clone(&config.stats), |s| {
            &s.db_jobs
        }),
        db_jobs_per_group: db_jobs_per_group(config.max_db_jobs),
        db_jobs_per_prefix: config.max_db_jobs_per_prefix.map_or_else(
            || db_jobs_per_prefix(config.max_db_jobs),
            |n| u32::try_from(n.max(1)).unwrap_or(u32::MAX),
        ),
        responses: Budget::new(
            config.max_response_bytes_in_flight,
            Arc::clone(&config.stats),
            |s| &s.response_bytes,
        ),
        response_bytes_per_ip: config.max_response_bytes_per_ip,
        min_send_rate: config.min_send_rate,
        stats: Arc::clone(&config.stats),
        dht: dht.clone(),
        wake: config.wake.clone(),
        wake_signal: wake::WakeSignal::new(subscriptions_held),
        wake_sender,
        info: Arc::clone(&info),
        #[cfg(feature = "test-harness")]
        swallow_deposits: config.test_swallow_deposits,
        #[cfg(feature = "test-harness")]
        response_delay: config.test_response_delay,
        #[cfg(feature = "test-harness")]
        send_rate: config.test_send_rate,
        #[cfg(feature = "test-harness")]
        purge_interval: config.test_purge_interval,
        #[cfg(feature = "test-harness")]
        close_after_fetches: config.test_close_after_fetches,
    });

    purge_all(&shared).await;

    let (stop_tx, stop_rx) = watch::channel(false);
    let mut tasks = JoinSet::new();
    for ep in &endpoints {
        tasks.spawn(accept_loop(
            ep.clone(),
            Arc::clone(&shared),
            stop_rx.clone(),
        ));
    }
    tasks.spawn(purge_loop(Arc::clone(&shared), stop_rx.clone()));
    if let Some(store) = info_store {
        // The push link probes (`wake::probe`) cover the relays of
        // `[info] probe_relays` only, never those subscriptions name; their
        // results are published by `info_loop`. None without it, nor when
        // the node takes no subscriptions or lists no relay. Their own
        // transport: no session or address set aside is shared with the
        // wake sender.
        if config.wake.enabled && !config.probe_relays.is_empty() {
            tasks.spawn(wake::probe::probe_loop(
                Arc::clone(&info),
                QuicWakeTransport::new(config.wake_allow_private),
                config.probe_relays.clone(),
                stop_rx.clone(),
            ));
        }
        tasks.spawn(info_loop(info, store, stop_rx.clone()));
    }
    if config.origin_lookup && own_addr.is_some() {
        match HickoryLookup::from_system() {
            Ok(lookup) => {
                tasks.spawn(origin_loop(
                    lookup,
                    own_addr,
                    true,
                    Arc::clone(&shared.info),
                    stop_rx.clone(),
                ));
            }
            Err(_) => tracing::warn!("origin: system DNS configuration unreadable, no lookup"),
        }
    }
    if shared.wake_sender.is_some() {
        tasks.spawn(wake_loop(Arc::clone(&shared), stop_rx.clone()));
    }
    if let Some(d) = &dht {
        tasks.spawn(replicate::run(
            Arc::clone(d),
            Arc::clone(&shared),
            stop_rx.clone(),
        ));
    }
    // Table maintenance, awaited on shutdown: it saves `peers`.
    let maintenance =
        dht.map(|d| tokio::spawn(maintain::run(d, Arc::clone(&shared), stop_rx.clone())));

    shutdown.await;
    let _ = stop_tx.send(true);
    if let Some(mut m) = maintenance
        && timeout(Duration::from_secs(10), &mut m).await.is_err()
    {
        m.abort();
    }
    for ep in &endpoints {
        ep.close(CLOSE_NORMAL.into(), b"arret");
    }
    for ep in &endpoints {
        let _ = timeout(Duration::from_secs(2), ep.wait_idle()).await;
    }
    tasks.shutdown().await;
    Ok(())
}

/// Purges all expired rows, one database operation per batch of
/// `PURGE_BATCH`: deposits run between two batches.
async fn purge_all(shared: &Arc<Shared>) {
    loop {
        let now = unix_now();
        match shared
            .with_store(true, None, move |s, _| {
                s.purge_expired_batch(now, PURGE_BATCH)
            })
            .await
        {
            Stored::Done((n, more, marked)) => {
                shared.stats.purged(n);
                if marked {
                    // An unacked message expired: same signal as a deposit.
                    shared.wake_signal.message_arrived();
                }
                if !more {
                    return;
                }
            }
            Stored::Busy | Stored::Failed => return,
        }
    }
}

async fn purge_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    #[cfg(feature = "test-harness")]
    let period = shared.purge_interval.unwrap_or(PURGE_INTERVAL);
    #[cfg(not(feature = "test-harness"))]
    let period = PURGE_INTERVAL;
    let mut tick = tokio::time::interval(period);
    tick.tick().await; // first tick is immediate: the startup purge is done.
    loop {
        tokio::select! {
            _ = tick.tick() => purge_all(&shared).await,
            _ = stop.changed() => return,
        }
    }
}

/// Longest wait of the wake loop with nothing due.
const WAKE_IDLE_POLL: Duration = Duration::from_secs(30);
/// Wait after a failed database read or write, whatever is due: no hot loop
/// on a full or read-only database.
const WAKE_ERROR_BACKOFF: Duration = Duration::from_secs(5);
/// Wait after the database queue was full: the queue empties quickly.
const WAKE_BUSY_RETRY: Duration = Duration::from_millis(200);
/// Wake-ups taken from the database per round.
const WAKE_TAKE_BATCH: usize = 1000;

/// Wait before the wake loop reads the database again after `take_due` did
/// not complete: a full queue is retried soon, a failure after a backoff.
fn wake_retry_after<T>(stored: &Stored<T>) -> Duration {
    match stored {
        Stored::Busy => WAKE_BUSY_RETRY,
        Stored::Done(_) | Stored::Failed => WAKE_ERROR_BACKOFF,
    }
}

/// Sends the wake-ups of subscriptions marked by new messages: wakes on a
/// notification, at the next due time, or every 30 s; after a full database
/// queue, retries after `WAKE_BUSY_RETRY`, after a database failure only
/// after `WAKE_ERROR_BACKOFF`.
async fn wake_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    let Some(sender) = shared.wake_sender.as_ref() else {
        return;
    };
    let mut retry: Option<Duration> = None;
    loop {
        if let Some(wait) = retry.take() {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                _ = stop.changed() => return,
            }
        } else {
            // Rows already due have a due time in the past: clamp to now.
            let sleep_for = match shared
                .with_store(true, None, |s, _| wake::next_due(s))
                .await
            {
                Stored::Done(Some(t)) => Duration::from_secs(t.saturating_sub(unix_now())),
                _ => WAKE_IDLE_POLL,
            };
            tokio::select! {
                () = shared.wake_signal.notified() => {}
                () = tokio::time::sleep(sleep_for.min(WAKE_IDLE_POLL)) => {}
                _ = stop.changed() => return,
            }
        }
        loop {
            let orders = match shared
                .with_store(true, None, |s, _| {
                    wake::take_due(s, unix_now(), WAKE_TAKE_BATCH)
                })
                .await
            {
                Stored::Done(o) => o,
                other => {
                    retry = Some(wake_retry_after(&other));
                    break;
                }
            };
            if orders.is_empty() {
                break;
            }
            sender.enqueue(orders);
        }
    }
}

async fn accept_loop(ep: Endpoint, shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    let mut conns = JoinSet::new();
    loop {
        let incoming = tokio::select! {
            i = ep.accept() => i,
            _ = stop.changed() => None,
        };
        let Some(incoming) = incoming else { break };
        // Reaps finished tasks.
        while conns.try_join_next().is_some() {}
        admit(incoming, &shared, &mut conns, &stop);
    }
    conns.shutdown().await;
}

fn admit(
    incoming: Incoming,
    shared: &Arc<Shared>,
    conns: &mut JoinSet<()>,
    stop: &watch::Receiver<bool>,
) {
    if !incoming.remote_address_validated() {
        if incoming.may_retry() {
            // Stateless token: the client comes back to prove its address.
            let _ = incoming.retry();
        } else {
            incoming.ignore();
        }
        return;
    }
    let Some(slot) = shared
        .limiter
        .try_acquire(incoming.remote_address().ip(), Instant::now())
    else {
        incoming.refuse();
        return;
    };
    let shared = Arc::clone(shared);
    let stop = stop.clone();
    conns.spawn(async move {
        shared.stats.connections.add(1);
        let _open = OpenConnection(Arc::clone(&shared.stats));
        serve_connection(incoming, slot, shared, stop).await;
    });
}

/// Count of an open connection (even if its task is abandoned).
struct OpenConnection(Arc<ServerStats>);

impl Drop for OpenConnection {
    fn drop(&mut self) {
        self.0.connections.sub(1);
    }
}

async fn serve_connection(
    incoming: Incoming,
    slot: ConnectionSlot,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<bool>,
) {
    let deadline = tokio::time::Instant::now() + shared.hello_timeout;
    let Ok(Ok(conn)) = tokio::time::timeout_at(deadline, async { incoming.accept()?.await }).await
    else {
        return;
    };
    match tokio::time::timeout_at(deadline, hello(&conn, &shared)).await {
        Ok(true) => {}
        _ => {
            conn.close(CLOSE_PROTOCOL.into(), b"hello");
            return;
        }
    }

    // Identifier of the caller if it presented a node certificate.
    let peer = tls::peer_node_id(&conn);
    let conn_state = Arc::new(ConnState {
        peer,
        remote: conn.remote_address(),
        refusals: AtomicU32::new(0),
        conn: conn.clone(),
        reserved: AtomicUsize::new(0),
        slot,
        #[cfg(feature = "test-harness")]
        fetches: AtomicU32::new(0),
    });
    // Streams of this connection: bounded by QUIC (`max_streams`), awaited or
    // abandoned before returning the limiter slot.
    let mut streams = JoinSet::new();
    loop {
        while streams.try_join_next().is_some() {}
        let next = tokio::select! {
            r = timeout(shared.idle_timeout, conn.accept_bi()) => r,
            _ = stop.changed() => {
                conn.close(CLOSE_NORMAL.into(), b"arret");
                break;
            }
            // Connection table full: slot ceded to another group.
            _ = conn_state.slot.evicted().notified() => {
                conn.close(CLOSE_EVICTED.into(), b"evince");
                break;
            }
        };
        match next {
            Err(_) => {
                conn.close(CLOSE_IDLE.into(), b"inactif");
                break;
            }
            Ok(Err(_)) => break,
            Ok(Ok((send, recv))) => {
                streams.spawn(serve_stream(
                    send,
                    recv,
                    Arc::clone(&shared),
                    Arc::clone(&conn_state),
                ));
            }
        }
    }
    streams.shutdown().await;
}

/// State of a connection shared by its streams.
struct ConnState {
    /// Calling node authenticated by its certificate (spec §3.3).
    peer: Option<NodeId>,
    /// Source address (in memory only, never logged): the callback for a
    /// `from` record is only made if it announces it (spec §6.2).
    remote: SocketAddr,
    /// Consecutive throughput refusals.
    refusals: AtomicU32,
    conn: Connection,
    /// Response bytes reserved by this connection (at most one page).
    reserved: AtomicUsize,
    /// Limiter slot (and address-group state: rate bucket, reservations):
    /// returned when the connection and its streams are finished.
    slot: ConnectionSlot,
    /// Tests only: `Fetch` requests answered.
    #[cfg(feature = "test-harness")]
    fetches: AtomicU32,
}

/// Response reservation counted at three levels: connection, address
/// group, global budget.
struct Reservation {
    held: Held,
    state: Arc<ConnState>,
    n: usize,
}

impl Reservation {
    fn try_new(shared: &Shared, state: &Arc<ConnState>, n: usize) -> Option<Reservation> {
        state
            .reserved
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                v.checked_add(n).filter(|t| *t <= MAX_RESPONSE_BYTES)
            })
            .ok()?;
        if !state
            .slot
            .try_reserve_bytes(n, shared.response_bytes_per_ip)
        {
            state.reserved.fetch_sub(n, Ordering::Relaxed);
            return None;
        }
        let Some(held) = shared.responses.try_take(n) else {
            state.slot.release_bytes(n);
            state.reserved.fetch_sub(n, Ordering::Relaxed);
            return None;
        };
        Some(Reservation {
            held,
            state: Arc::clone(state),
            n,
        })
    }

    /// Brings the reservation down to `keep` bytes (never above the
    /// reservation).
    fn shrink(&mut self, keep: usize) {
        let extra = self.n.saturating_sub(keep);
        self.held.shrink(keep);
        self.state.slot.release_bytes(extra);
        self.state.reserved.fetch_sub(extra, Ordering::Relaxed);
        self.n -= extra;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.state.slot.release_bytes(self.n);
        self.state.reserved.fetch_sub(self.n, Ordering::Relaxed);
    }
}

/// Reads a request; `None` if the stream was closed (frame too large,
/// truncated, too slow). Also returns the size read.
async fn read_request(
    send: &mut SendStream,
    recv: &mut RecvStream,
    limit: Duration,
) -> Option<(core::result::Result<Request, ()>, usize)> {
    match timeout(
        limit,
        frame::read_counted::<Request>(recv, MAX_REQUEST_BYTES),
    )
    .await
    {
        Ok(Ok((req, size))) => Some((Ok(req), size)),
        Ok(Err(FrameError::Malformed)) => Some((Err(()), MAX_REQUEST_BYTES)),
        Ok(Err(_)) | Err(_) => {
            let _ = recv.stop(STREAM_REFUSED.into());
            let _ = send.reset(STREAM_REFUSED.into());
            None
        }
    }
}

/// Writes the response and waits for its complete acknowledgement, within
/// `limit`; otherwise (timeout, stopped by the peer) the stream is reset.
/// True if acknowledged.
async fn respond(send: &mut SendStream, bytes: &[u8], limit: Duration) -> bool {
    let sent = timeout(limit, async {
        send.write_all(bytes).await.ok()?;
        send.finish().ok()?;
        send.stopped().await.ok()
    })
    .await;
    match sent {
        Ok(Some(None)) => true,
        _ => {
            let _ = send.reset(STREAM_REFUSED.into());
            false
        }
    }
}

/// Tests only: `respond`, writing at `rate` bytes per second at most.
#[cfg(feature = "test-harness")]
async fn respond_paced(send: &mut SendStream, bytes: &[u8], limit: Duration, rate: u64) -> bool {
    const CHUNK: usize = 4096;
    let sent = timeout(limit, async {
        for chunk in bytes.chunks(CHUNK) {
            send.write_all(chunk).await.ok()?;
            let pause = chunk.len() as f64 / rate.max(1) as f64;
            tokio::time::sleep(Duration::from_secs_f64(pause)).await;
        }
        send.finish().ok()?;
        send.stopped().await.ok()
    })
    .await;
    match sent {
        Ok(Some(None)) => true,
        _ => {
            let _ = send.reset(STREAM_REFUSED.into());
            false
        }
    }
}

fn encode(resp: &Response) -> Vec<u8> {
    frame::encode(resp, MAX_RESPONSE_BYTES).unwrap_or_else(|_| {
        // A page is bounded under `MAX_RESPONSE_BYTES`: does not happen.
        frame::encode(&Response::Error(ErrorReason::NodeFull), MAX_RESPONSE_BYTES)
            .unwrap_or_default()
    })
}

/// First stream: `Hello` is mandatory. True if the connection can continue.
async fn hello(conn: &Connection, shared: &Arc<Shared>) -> bool {
    let Ok((mut send, mut recv)) = conn.accept_bi().await else {
        return false;
    };
    let Some((req, _)) = read_request(&mut send, &mut recv, shared.hello_timeout).await else {
        return false;
    };
    let (resp, ok) = match req {
        Ok(Request::Hello {
            version,
            min_version,
        }) if min_version <= version => {
            if !barking_proto::versions_overlap(
                min_version,
                version,
                shared.min_version,
                shared.version,
            ) {
                (Response::Error(ErrorReason::VersionTooOld), false)
            } else {
                (
                    Response::Hello {
                        version: shared.version,
                        min_version: shared.min_version,
                        node_id: shared.node_id,
                        pow_bits: shared.policy.pow_bits,
                        limits: Limits {
                            max_mailboxes_per_fetch: MAX_MAILBOXES_PER_FETCH as u16,
                            max_request_bytes: MAX_REQUEST_BYTES as u32,
                            max_response_bytes: MAX_RESPONSE_BYTES as u32,
                            wake: shared.wake.enabled,
                        },
                    },
                    true,
                )
            }
        }
        _ => (Response::Error(ErrorReason::Malformed), false),
    };
    if let Response::Error(r) = &resp {
        shared.stats.refuse(*r);
    }
    shared.test_delay().await;
    // Waits for the acknowledgement: the response arrives before any close.
    respond(&mut send, &encode(&resp), shared.hello_timeout).await;
    ok
}

async fn serve_stream(
    mut send: SendStream,
    mut recv: RecvStream,
    shared: Arc<Shared>,
    state: Arc<ConnState>,
) {
    let Some((req, size)) = read_request(&mut send, &mut recv, shared.request_timeout).await else {
        return;
    };
    let now = Instant::now();
    state.slot.touch(now);
    let is_fetch = matches!(req, Ok(Request::Fetch { .. }));
    let cost = match &req {
        Ok(Request::Fetch { mailboxes, .. }) => fetch_cost(mailboxes.len()),
        _ => 1,
    };
    let admitted = state.slot.admit(cost, size, now);
    if !admitted {
        shared.stats.refuse(ErrorReason::RateLimited);
        let n = state.refusals.fetch_add(1, Ordering::Relaxed) + 1;
        if n >= MAX_CONSECUTIVE_REFUSALS {
            state.conn.close(CLOSE_ABUSE.into(), b"debit");
            return;
        }
        let bytes = encode(&Response::Error(ErrorReason::RateLimited));
        shared.test_delay().await;
        respond(&mut send, &bytes, shared.write_deadline(bytes.len())).await;
        state.charge(bytes.len());
        return;
    }
    state.refusals.store(0, Ordering::Relaxed);

    // Response reservation taken before any work; cap reached: refusal.
    let reserve = match &req {
        Ok(Request::Fetch { max_bytes, .. }) => fetch_reserve(*max_bytes),
        // Without a table, these requests receive `Unsupported`: small reservation.
        Ok(Request::FindNode { .. }) if shared.dht.is_some() => NODES_RESPONSE_BYTES,
        Ok(Request::FindValue { .. }) if shared.dht.is_some() => HOLDINGS_RESPONSE_BYTES,
        Ok(Request::GetSlot { .. }) => SLOT_RESPONSE_BYTES,
        _ => SMALL_RESPONSE_BYTES,
    };
    let (bytes, held) = match Reservation::try_new(&shared, &state, reserve) {
        None => {
            shared.stats.refuse(ErrorReason::RateLimited);
            (encode(&Response::Error(ErrorReason::RateLimited)), None)
        }
        Some(mut held) => {
            let resp = match req {
                Err(()) => Response::Error(ErrorReason::Malformed),
                Ok(req) => match handle(req, &shared, &state).await {
                    Stored::Done(r) => r,
                    Stored::Busy => Response::Error(ErrorReason::RateLimited),
                    Stored::Failed => {
                        // Internal error (already logged): stream closed.
                        let _ = send.reset(STREAM_REFUSED.into());
                        return;
                    }
                },
            };
            if let Response::Error(r) = &resp {
                shared.stats.refuse(*r);
            }
            // The reservation covers the response: page bounded by `fetch_reserve`.
            let bytes = encode(&resp);
            held.shrink(bytes.len());
            (bytes, Some(held))
        }
    };
    shared.test_delay().await;
    // Throughput counted on the size sent, whether the response is
    // acknowledged, cut, stopped by the peer or expired.
    shared.send_response(&mut send, &bytes).await;
    drop(held);
    state.charge(bytes.len());
    if is_fetch {
        shared.test_count_fetch(&state);
    }
}

impl ConnState {
    fn charge(&self, bytes: usize) {
        self.slot.charge_bytes(bytes, Instant::now());
    }
}

/// Cost of a fetch in request tokens: 1, plus 1 per block of 8 mailboxes
/// (each mailbox is an index read).
pub fn fetch_cost(mailboxes: usize) -> u32 {
    u32::try_from(1 + mailboxes.div_ceil(8)).unwrap_or(u32::MAX)
}

/// Share of the database queue of an address group: 1/16, at least 1.
pub fn db_jobs_per_group(max_db_jobs: usize) -> u32 {
    u32::try_from((max_db_jobs / 16).max(1)).unwrap_or(u32::MAX)
}

/// Share of the database queue of a /48 or /24: 1/8, at least 1.
pub fn db_jobs_per_prefix(max_db_jobs: usize) -> u32 {
    u32::try_from((max_db_jobs / 8).max(1)).unwrap_or(u32::MAX)
}

/// Handles a request after `Hello`; `peer`: authenticated calling node.
async fn handle(req: Request, shared: &Arc<Shared>, state: &ConnState) -> Stored<Response> {
    let group = &state.slot;
    let to_resp = |r: core::result::Result<Response, ErrorReason>| match r {
        Ok(resp) => resp,
        Err(e) => Response::Error(e),
    };
    match req {
        Request::Hello { .. } => Stored::Done(Response::Error(ErrorReason::Malformed)),
        // Tests only: a node that loses what it accepts.
        Request::Deposit { .. } | Request::Store { .. } if shared.swallows_deposits() => {
            Stored::Done(Response::Ok)
        }
        Request::Deposit { packet, pow } => {
            // Shape, expiry and proof at the base difficulty are checked before
            // taking a slot in the database queue.
            if let Err(r) = rules::precheck(&shared.policy, &packet, pow, unix_now()) {
                return Stored::Done(Response::Error(r));
            }
            match shared
                .with_store(false, Some(group), move |s, p| {
                    rules::deposit(s, p, &packet, pow, unix_now())
                })
                .await
            {
                Stored::Done(r) => Stored::Done(to_resp(r.map(|()| {
                    shared.stats.deposit_ok();
                    shared.wake_signal.message_arrived();
                    Response::Ok
                }))),
                Stored::Busy => Stored::Busy,
                Stored::Failed => Stored::Failed,
            }
        }
        Request::Fetch {
            mailboxes,
            cursor,
            max_bytes,
        } => {
            let page = fetch_page_bytes(max_bytes);
            match shared
                .with_reader(Some(group), move |s| {
                    rules::fetch(s, &mailboxes, cursor, page)
                })
                .await
            {
                Stored::Done(r) => Stored::Done(to_resp(r.map(|(items, next)| {
                    shared.stats.fetch_served();
                    Response::Items { items, next }
                }))),
                Stored::Busy => Stored::Busy,
                Stored::Failed => Stored::Failed,
            }
        }
        Request::Subscribe { sub, pow } => {
            let cfg = shared.wake.clone();
            let bits = shared.policy.pow_bits;
            // Refused before taking a slot in the database queue;
            // `wake::subscribe` stays the authoritative check.
            if let Err(r) = wake::precheck(&cfg, bits, &sub, pow, None, unix_now()) {
                return Stored::Done(Response::Error(r));
            }
            // Before the write: a message marking this row will notify.
            shared.wake_signal.arm();
            match shared
                .with_store(false, Some(group), move |s, _| {
                    wake::subscribe(s, &cfg, bits, &sub, pow, None, unix_now())
                })
                .await
            {
                Stored::Done(r) => Stored::Done(to_resp(r.map(|()| Response::Ok))),
                Stored::Busy => Stored::Busy,
                Stored::Failed => Stored::Failed,
            }
        }
        Request::SubscribeOwned { sub, pow, owner } => {
            let cfg = shared.wake.clone();
            let bits = shared.policy.pow_bits;
            // Same path as `Subscribe`, owner proof included: checked before
            // taking a slot in the database queue, then authoritatively.
            if let Err(r) = wake::precheck(&cfg, bits, &sub, pow, Some(&owner), unix_now()) {
                return Stored::Done(Response::Error(r));
            }
            shared.wake_signal.arm();
            match shared
                .with_store(false, Some(group), move |s, _| {
                    wake::subscribe(s, &cfg, bits, &sub, pow, Some(&owner), unix_now())
                })
                .await
            {
                Stored::Done(r) => Stored::Done(to_resp(r.map(|()| Response::Ok))),
                Stored::Busy => Stored::Busy,
                Stored::Failed => Stored::Failed,
            }
        }
        Request::Unsubscribe {
            mailbox,
            cancel_secret,
        } => match shared
            .with_store(false, Some(group), move |s, _| {
                wake::unsubscribe(s, &mailbox, &cancel_secret)
            })
            .await
        {
            Stored::Done(()) => Stored::Done(Response::Ok),
            Stored::Busy => Stored::Busy,
            Stored::Failed => Stored::Failed,
        },
        Request::PutSlot {
            slot,
            owner,
            seq,
            part,
            parts,
            data,
            sig,
            pow,
            slot_proof,
        } => {
            let req = PutSlot {
                slot,
                owner,
                seq,
                part,
                parts,
                data,
                sig,
                pow,
                slot_proof,
            };
            // Age, shape, proof at the base difficulty and signature are
            // checked before taking a slot in the database queue; whether
            // it is a creation, and what a creation requires, in it.
            let base = shared.policy.pow_bits;
            let content = match check_slot_put(&req, base, unix_now()) {
                Ok(c) => c,
                Err(r) => return Stored::Done(Response::Error(r)),
            };
            let ctx = SlotPutContext {
                base,
                limits: shared.slot_limits,
                in_range: shared
                    .dht
                    .as_ref()
                    .is_none_or(|d| d.slot_in_range(&req.slot)),
                creations: Arc::clone(&shared.slot_creations),
                ip: state.remote.ip(),
            };
            match shared
                .with_store(false, Some(group), move |s, _| {
                    put_slot(s, &ctx, &req, &content, unix_now())
                })
                .await
            {
                Stored::Done(r) => Stored::Done(to_resp(r.map(|()| Response::Ok))),
                Stored::Busy => Stored::Busy,
                Stored::Failed => Stored::Failed,
            }
        }
        Request::GetSlot { slot, part } => match shared
            .with_reader(Some(group), move |s| s.slot_read(&slot, part))
            .await
        {
            Stored::Done(Some(SlotReadRow::Part((seq, parts, data, stored_at), sig))) => {
                Stored::Done(Response::Slot {
                    seq,
                    part,
                    parts,
                    data,
                    stored_at,
                    sig,
                })
            }
            // The tombstone: the reader learns the slot was erased (R57).
            Stored::Done(Some(SlotReadRow::Deleted(seq, sig))) => {
                Stored::Done(Response::SlotDeleted { seq, sig })
            }
            Stored::Done(None) => Stored::Done(Response::Error(ErrorReason::NotFound)),
            Stored::Busy => Stored::Busy,
            Stored::Failed => Stored::Failed,
        },
        Request::DeleteSlot {
            slot,
            owner,
            seq,
            sig,
            pow,
        } => {
            let base = shared.policy.pow_bits;
            let content = match check_slot_delete(&slot, &owner, seq, &sig, pow, base) {
                Ok(c) => c,
                Err(r) => return Stored::Done(Response::Error(r)),
            };
            let limits = shared.slot_limits;
            match shared
                .with_store(false, Some(group), move |s, _| {
                    let proof = (base, &content, pow);
                    delete_slot(s, &limits, proof, (&slot, &owner, seq, &sig), unix_now())
                })
                .await
            {
                Stored::Done(r) => Stored::Done(to_resp(r.map(|()| Response::Ok))),
                Stored::Busy => Stored::Busy,
                Stored::Failed => Stored::Failed,
            }
        }
        // A node is not a relay.
        Request::Wake { .. } => Stored::Done(Response::Error(ErrorReason::Unsupported)),
        // From memory, through the same limiters as any request; not logged.
        Request::Info { relay } => Stored::Done(Response::Info(shared.info.snapshot(relay))),
        Request::Ping { .. }
        | Request::FindNode { .. }
        | Request::Store { .. }
        | Request::FindValue { .. } => match &shared.dht {
            None => Stored::Done(Response::Error(ErrorReason::Unsupported)),
            Some(dht) => {
                dht.handle(req, state.peer, state.remote, shared, group)
                    .await
            }
        },
    }
}

/// Checks a slot write without the database: `seq` within `MAX_SLOT_SEQ`
/// and no older than `SLOT_SEQ_MAX_AGE_SECS` before `now` (`StaleSeq`:
/// a write kept past its deletion's tombstone cannot come back), the proof
/// of work at the node's base difficulty over the signed bytes, then shape
/// and owner signature (`slot::check_put`). Returns the proof's content,
/// for the check at the full difficulty (`slot_proof_ok`).
fn check_slot_put(
    req: &PutSlot,
    bits: u8,
    now: u64,
) -> core::result::Result<[u8; 32], ErrorReason> {
    if req.seq > MAX_SLOT_SEQ {
        return Err(ErrorReason::Malformed);
    }
    if req.seq < now.saturating_sub(SLOT_SEQ_MAX_AGE_SECS) {
        return Err(ErrorReason::StaleSeq);
    }
    let content = slot::pow_content(&slot::put_signed_bytes(
        &req.slot, req.seq, req.part, req.parts, &req.data,
    ));
    if !pow::check(&content, &slot::pow_mailbox(&req.slot), req.pow, bits) {
        return Err(ErrorReason::PowTooWeak);
    }
    slot::check_put(req)?;
    Ok(content)
}

/// Checks a slot deletion without the database, like `check_slot_put`.
fn check_slot_delete(
    slot: &[u8; 32],
    owner: &[u8; 32],
    seq: u64,
    sig: &[u8; 64],
    pow: u64,
    bits: u8,
) -> core::result::Result<[u8; 32], ErrorReason> {
    if seq > MAX_SLOT_SEQ {
        return Err(ErrorReason::Malformed);
    }
    let content = slot::pow_content(&slot::delete_signed_bytes(slot, seq));
    if !pow::check(&content, &slot::pow_mailbox(slot), pow, bits) {
        return Err(ErrorReason::PowTooWeak);
    }
    slot::check_delete(slot, owner, seq, sig)?;
    Ok(content)
}

/// True if `nonce` meets the difficulty `bits` over the slot's proof.
fn slot_proof_ok(slot_id: &[u8; 32], content: &[u8; 32], nonce: u64, bits: u8) -> bool {
    pow::check(content, &slot::pow_mailbox(slot_id), nonce, bits)
}

/// What a slot write requires beyond the write itself.
struct SlotPutContext {
    /// The node's base difficulty.
    base: u8,
    limits: SlotLimits,
    /// The node is within the slot's responsibility window
    /// (`Dht::slot_in_range`; always without `[dht]`).
    in_range: bool,
    /// Creation tokens per address group.
    creations: Arc<SlotCreations>,
    /// The caller's address (in memory only, never logged).
    ip: IpAddr,
}

/// Stores a checked slot write, in this order: `StaleSeq` if `seq` is not
/// newer than the stored one. A write to a slot held (a row or a part)
/// is an update: the base difficulty, room counted on its net growth.
/// Otherwise it creates the slot: `NotResponsible` outside the slot's
/// window, `NodeFull` beyond `limits`, `PowTooWeak` below
/// `SlotLimits::create_pow_bits`, `RateLimited` once the caller's address
/// group spent its creations, a token being taken only by a creation that
/// passed every other check.
fn put_slot(
    s: &mut NodeStore,
    ctx: &SlotPutContext,
    req: &PutSlot,
    content: &[u8; 32],
    now: u64,
) -> Result<core::result::Result<(), ErrorReason>> {
    if s.slot_seq(&req.slot)?.is_some_and(|q| req.seq <= q) {
        return Ok(Err(ErrorReason::StaleSeq));
    }
    let held = s.slot_held(&req.slot)?;
    if !held && !ctx.in_range {
        return Ok(Err(ErrorReason::NotResponsible));
    }
    let limits = &ctx.limits;
    if !s.slot_has_room(&req.slot, req.seq, req.part, req.data.len(), limits)? {
        return Ok(Err(ErrorReason::NodeFull));
    }
    let bits = if held {
        ctx.base
    } else {
        limits.create_pow_bits(ctx.base, s.slot_count()?, s.slot_bytes()?)
    };
    if !slot_proof_ok(&req.slot, content, req.pow, bits) {
        return Ok(Err(ErrorReason::PowTooWeak));
    }
    if !held && !ctx.creations.try_take(ctx.ip, Instant::now()) {
        return Ok(Err(ErrorReason::RateLimited));
    }
    let outcome = s.put_slot_part(
        &req.slot, &req.owner, req.seq, req.part, req.parts, &req.data, &req.sig, now,
    )?;
    Ok(match outcome {
        PutOutcome::Stale => Err(ErrorReason::StaleSeq),
        PutOutcome::Pending | PutOutcome::Complete => Ok(()),
    })
}

/// Applies a checked slot deletion: `StaleSeq` if `seq` is older than the
/// stored one, `PowTooWeak` below the fill surcharge (`proof` = base bits,
/// content, nonce), `NotFound` if the slot has no row, complete or
/// tombstone (its pending parts at or below `seq` are dropped, and no
/// tombstone is planted: `NodeStore::delete_slot`).
fn delete_slot(
    s: &mut NodeStore,
    limits: &SlotLimits,
    proof: (u8, &[u8; 32], u64),
    deletion: (&[u8; 32], &[u8; 32], u64, &[u8; 64]),
    now: u64,
) -> Result<core::result::Result<(), ErrorReason>> {
    let (slot, owner, seq, sig) = deletion;
    if s.slot_seq(slot)?.is_some_and(|q| seq < q) {
        return Ok(Err(ErrorReason::StaleSeq));
    }
    let (base, content, nonce) = proof;
    let bits = limits.pow_bits(base, s.slot_count()?, s.slot_bytes()?);
    if !slot_proof_ok(slot, content, nonce, bits) {
        return Ok(Err(ErrorReason::PowTooWeak));
    }
    Ok(if s.delete_slot(slot, owner, seq, sig, now)? {
        Ok(())
    } else {
        Err(ErrorReason::NotFound)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write of part 0 of 1 of `seq` to `slot`, its proof's content and
    /// a nonce meeting `bits` (the signature is checked before `put_slot`).
    fn slot_write(slot: [u8; 32], seq: u64, bits: u8) -> (PutSlot, [u8; 32]) {
        let signed = slot::put_signed_bytes(&slot, seq, 0, 1, b"x");
        let req = PutSlot {
            slot,
            owner: [1; 32],
            seq,
            part: 0,
            parts: 1,
            data: b"x".to_vec(),
            sig: [2; 64],
            pow: slot::solve_pow(&slot, &signed, bits).unwrap(),
            slot_proof: None,
        };
        (req, slot::pow_content(&signed))
    }

    /// E1 (a): with a hash table, a node out of the slot's window refuses
    /// to create it, but a slot it holds still takes its owner's updates
    /// and deletion.
    #[test]
    fn slot_creation_needs_the_slot_in_range() {
        let base = 4;
        let mut ctx = SlotPutContext {
            base,
            limits: SlotLimits::default(),
            in_range: false,
            creations: Arc::new(SlotCreations::new(8)),
            ip: "192.0.2.1".parse().unwrap(),
        };
        let create = base + crate::limits::SLOT_CREATE_SURCHARGE;
        let now = 1_900_000_000;
        let mut s = NodeStore::open_in_memory().unwrap();
        let (req, content) = slot_write([7; 32], now, create);
        assert_eq!(
            put_slot(&mut s, &ctx, &req, &content, now).unwrap(),
            Err(ErrorReason::NotResponsible)
        );
        assert!(!s.slot_held(&[7; 32]).unwrap());
        // Created while in range; updated at the base once out of it.
        ctx.in_range = true;
        assert_eq!(put_slot(&mut s, &ctx, &req, &content, now).unwrap(), Ok(()));
        ctx.in_range = false;
        let (req, content) = slot_write([7; 32], now + 1, base);
        assert_eq!(put_slot(&mut s, &ctx, &req, &content, now).unwrap(), Ok(()));
        assert_eq!(s.slot_seq(&[7; 32]).unwrap(), Some(now + 1));
        // Its deletion too: `DeleteSlot` has no range check, so an erase
        // reaches every node of the last write.
        let del = slot::pow_content(&slot::delete_signed_bytes(&[7; 32], now + 1));
        let nonce = slot::solve_pow(
            &[7; 32],
            &slot::delete_signed_bytes(&[7; 32], now + 1),
            base,
        )
        .unwrap();
        assert_eq!(
            delete_slot(
                &mut s,
                &ctx.limits,
                (base, &del, nonce),
                (&[7; 32], &[1; 32], now + 1, &[2; 64]),
                now
            )
            .unwrap(),
            Ok(())
        );
        assert!(matches!(
            s.slot_read(&[7; 32], 0).unwrap(),
            Some(SlotReadRow::Deleted(q, _)) if q == now + 1
        ));
    }

    /// F4: a write whose seq is older than the retention plus its margin is
    /// stale before anything else is checked.
    #[test]
    fn ancient_slot_seq_is_stale() {
        let now = 1_900_000_000;
        let (req, _) = slot_write([7; 32], now - SLOT_SEQ_MAX_AGE_SECS - 1, 0);
        assert_eq!(check_slot_put(&req, 0, now), Err(ErrorReason::StaleSeq));
        let (req, _) = slot_write([7; 32], now - SLOT_SEQ_MAX_AGE_SECS, 0);
        // Not stale: the next check (the signature) refuses it.
        assert_eq!(check_slot_put(&req, 0, now), Err(ErrorReason::Malformed));
    }

    #[test]
    fn wake_loop_retries_busy_quickly_and_backs_off_on_failure() {
        assert_eq!(wake_retry_after(&Stored::<()>::Busy), WAKE_BUSY_RETRY);
        assert_eq!(WAKE_BUSY_RETRY, Duration::from_millis(200));
        assert_eq!(wake_retry_after(&Stored::<()>::Failed), WAKE_ERROR_BACKOFF);
    }

    #[test]
    fn report_drains_counters_and_peaks() {
        let st = ServerStats::default();
        st.deposit_ok();
        st.deposit_ok();
        st.fetch_served();
        st.purged(3);
        st.refuse(ErrorReason::PowTooWeak);
        st.refuse(ErrorReason::PowTooWeak);
        st.refuse(ErrorReason::RateLimited);
        st.connections.add(5);
        st.connections.sub(3);
        let r = st.drain();
        assert_eq!((r.deposits_ok, r.fetches, r.purged), (2, 1, 3));
        assert_eq!(
            r.refusals,
            vec![(ErrorReason::PowTooWeak, 2), (ErrorReason::RateLimited, 1)]
        );
        assert_eq!((r.connections, r.connections_peak), (2, 5));
        let line = r.to_string();
        assert!(
            line.contains("PowTooWeak=2") && line.contains("peak 5"),
            "{line}"
        );
        // Next period: counters at zero, peak brought down to the current value.
        let r = st.drain();
        assert_eq!((r.deposits_ok, r.fetches, r.purged), (0, 0, 0));
        assert!(r.refusals.is_empty());
        assert_eq!((r.connections, r.connections_peak), (2, 2));
    }

    #[test]
    fn report_counts_rerouted_wake_ups() {
        let st = ServerStats::default();
        st.add_wake_sent(5);
        st.add_wake_rerouted(2);
        let r = st.drain();
        assert_eq!(r.wake_rerouted, 2);
        let line = r.to_string();
        assert!(
            line.contains("5 sent") && line.contains("rerouted: 2"),
            "{line}"
        );
        assert_eq!(st.drain().wake_rerouted, 0);
    }

    #[test]
    fn write_deadline_scales_with_size() {
        let t = Duration::from_secs(10);
        let r = 32 * 1024;
        assert_eq!(write_deadline(t, 0, r), t);
        assert_eq!(write_deadline(t, 32 * 1024, r), Duration::from_secs(11));
        assert_eq!(write_deadline(t, 1 << 20, r), Duration::from_secs(42));
        assert_eq!(write_deadline(t, 100 << 20, r), MAX_WRITE_DEADLINE);
    }

    #[test]
    fn fetch_page_and_reserve_bounds() {
        assert_eq!(fetch_page_bytes(0), 16 * 1024);
        assert_eq!(fetch_page_bytes(64 * 1024), 64 * 1024);
        assert_eq!(fetch_page_bytes(u32::MAX), FETCH_PAGE_BYTES);
        // A single L item always fits in the reservation.
        assert!(fetch_reserve(0) >= Tier::L.size() + PAGE_OVERHEAD);
        assert!(fetch_reserve(u32::MAX) <= MAX_RESPONSE_BYTES);
        assert!(fetch_reserve(u32::MAX) >= FETCH_PAGE_BYTES + PAGE_OVERHEAD);
    }
}
