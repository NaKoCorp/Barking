//! QUIC client (spec §7.1): pinned connection, `Hello`, deposit and pickup,
//! and attachment chunks (protocol 7).
//!
//! The client distrusts the node as much as the node distrusts it:
//! - a difficulty announced beyond `MAX_POW_BITS` is a protocol
//!   error (a hostile node cannot make the client spin forever);
//! - a pickup stops at `MAX_FETCH_ITEMS` items, the byte budget
//!   of the call (`MAX_FETCH_BYTES` by default), `MAX_FETCH_PAGES` pages or
//!   `FETCH_DEADLINE` per call; the rest waits for the next pickup (nothing
//!   is deleted on read) and `Session::last_fetch_truncated` reports it,
//!   `Session::last_fetch_stop` saying why. A page is taken whole or not at all; `FetchResume`
//!   keeps the position reached so that the next pickup resumes there
//!   instead of rereading the beginning (a flooded mailbox does not block the rest);
//! - the proof of work of a deposit starts from the base difficulty plus the
//!   tier supplement, rises by 2 bits on `PowTooWeak`, and may be
//!   bounded by a work budget (`Session::set_pow_budget`);
//! - the pagination cursor must strictly increase, an empty page cannot
//!   announce a continuation, and a page holding more than `MAX_PAGE_ITEMS`
//!   items is a protocol error;
//! - a node that paces its pages (continued pages far below the page size,
//!   or a continued page the next page's first item would have fitted in:
//!   an honest node fills its pages) until a cap or the call's deadline is
//!   reported as `FetchStop::Paced`;
//! - an expired packet (a lagging purge, or a client clock far ahead) is
//!   skipped, never returned, and does not stop the pickup; a page mostly
//!   of them counts like a paced one when the pickup stops at a cap;
//! - a chunk deposit retries its proof of work once only, and sends its
//!   bytes twice at most; a chunk read refuses a length other than the one
//!   expected before reading it; either way, a node that drips or stops is
//!   left at the pace of `chunk::ChunkPace`, not at the end of the chunk's
//!   deadline;
//! - each request has a timeout;
//! - a page cut off in transit (slow link) is requested again smaller:
//!   1 MiB, 256 KiB, 64 KiB then 16 KiB, before giving up. The size reached
//!   is kept by the session for the next calls and grows again when full
//!   pages arrive fast. The size a caller may carry to a later session
//!   (`Session::page_bytes`) is never below `MIN_CARRIED_PAGE_BYTES` after
//!   a stream reset or garbage, which a node causes for free: only a page
//!   timeout at a measured low throughput carries a smaller size
//!   (`Session::page_confirmed`). A page is never asked bigger than what twice its
//!   timeout (or, once pages were measured, twice their expected time) lets
//!   fit in the time left: a short call on a slow link still makes progress.
//!
//! Picked-up items are returned as is: an acknowledgement whose mailbox field
//! differs from the mailbox picked up is not discarded (the acknowledgement is stored in
//! each mailbox that held the packet).

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use barking_packet::{Kind, MailboxId, Packet};
use ed25519_dalek::SigningKey;
use quinn::{Connection, Endpoint};
use tokio::time::timeout;

use crate::chunk::{self, ChunkRead, MAX_CHUNK_BYTES, PutChunk};
use crate::frame::{self, FrameError, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
use crate::msg::{
    ACK_CURSOR_BASE, BULLETIN_PART_BYTES, ErrorReason, Limits, MAX_PAGE_ITEMS, NodeInfoReport,
    Request, Response,
};
use crate::push::{OwnerProof, Subscription, subscription_hash};
use crate::relay_list::{MAX_LIST_BYTES, SignerId};
use crate::slot::{self, PutSlot, SlotPart, SlotRead, part_fits};
use crate::{NodeId, PROTOCOL_VERSION, max_expiry_secs, pow, tls};

/// Oldest protocol version this client can speak.
pub const MIN_PROTOCOL_VERSION: u16 = 9;
/// Round trip samples a session keeps (the most recent).
pub const MAX_RTT_SAMPLES: usize = 8;
/// Maximum number of items accepted per `fetch` call.
pub const MAX_FETCH_ITEMS: usize = 10_000;
/// Maximum number of bytes accepted per `fetch` call.
pub const MAX_FETCH_BYTES: usize = 64 << 20;
/// Page sizes requested, from largest to smallest: after a
/// stream cut off or a timeout on a page (link too slow for the page
/// within the node's write timeout), the same page is requested again smaller.
pub const FETCH_PAGE_SIZES: [u32; 4] = [1 << 20, 256 << 10, 64 << 10, crate::MIN_PAGE_BYTES];
/// Longest timeout of a pickup page: beyond the maximum write timeout of
/// the node (60 s), so that the node is the one to cut off a link that is
/// too slow. Smaller pages get less (`page_timeout`).
pub const FETCH_PAGE_TIMEOUT: Duration = Duration::from_secs(70);
/// Smallest page size `Session::page_bytes` carries after a stream reset,
/// truncated or garbage bytes: a node causes those instantly, so they
/// prove nothing about the link. Only a page timeout at a measured
/// throughput too low for the page carries a smaller size.
pub const MIN_CARRIED_PAGE_BYTES: u32 = 64 << 10;
/// Index of `MIN_CARRIED_PAGE_BYTES` in `FETCH_PAGE_SIZES`.
const CARRIED_FLOOR: usize = 2;
const _: () = assert!(FETCH_PAGE_SIZES[CARRIED_FLOOR] == MIN_CARRIED_PAGE_BYTES);
/// A failed page counts as slow (like a timeout) from this fraction of its
/// timeout on (64 KiB: 8 s): well below a node's write deadline for it
/// (10 s + 2 s by default, less if its operator tightens it), well above
/// an instant reset. The measured throughput (`fits_timeout`) remains the
/// guard before a size below `MIN_CARRIED_PAGE_BYTES` is carried.
const SLOW_FAILURE_DIVISOR: u32 = 3;
/// Lowest throughput a page's timeout allows for (`page_timeout`).
pub const PAGE_TIMEOUT_RATE: u64 = 16 * 1024;
/// Part of a page's timeout that does not depend on its size.
pub const PAGE_TIMEOUT_BASE: Duration = Duration::from_secs(20);

/// Timeout of a pickup page of `bytes`: `PAGE_TIMEOUT_BASE` plus the time
/// it takes at `PAGE_TIMEOUT_RATE`, at most `FETCH_PAGE_TIMEOUT` (16 KiB:
/// 21 s, 64 KiB: 24 s, 256 KiB: 36 s, 1 MiB: 70 s).
pub fn page_timeout(bytes: u32) -> Duration {
    let transfer = Duration::from_secs_f64(f64::from(bytes) / PAGE_TIMEOUT_RATE as f64);
    PAGE_TIMEOUT_BASE
        .saturating_add(transfer)
        .min(FETCH_PAGE_TIMEOUT)
}

/// Timeout of a chunk transfer of `len` bytes, either way (`put_chunk`,
/// `get_chunk`): `chunk::chunk_deadline`, the rule the node applies too
/// (4 MiB: about 138 s).
pub fn chunk_timeout(len: u32) -> Duration {
    chunk::chunk_deadline(len)
}

/// Pieces a chunk body is written and read in (`put_chunk_with`,
/// `get_chunk_with`): the progress hook is called after each one, so a
/// stop takes effect within one piece (plan, "live byte progress").
pub const CHUNK_PIECE_BYTES: usize = 64 << 10;

/// Progress of one chunk transfer: called with the bytes of the chunk
/// moved so far (0 at the start of each attempt); `false` stops it, the
/// stream reset, the call `Err(ClientError::Cancelled)`.
pub type ChunkProgress<'a> = &'a (dyn Fn(u64) -> bool + Send + Sync);

/// Smallest item a node can serve: a packet of the smallest tier (`Tier::S`,
/// also the size of an ack). Every fetched item is an encoded packet whose
/// size is its tier's, so nothing shorter is genuine.
pub const MIN_PACKET_BYTES: usize = 245;

/// A fetched item, as `packet_id` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    /// A genuine packet of this pickup, still live.
    Live(barking_packet::PacketId),
    /// A genuine packet of this pickup, past its expiry: a node whose purge
    /// lags, or a client clock far ahead. Skipped, never taken, and the page
    /// with it still is (a stale packet must not stall the mailbox).
    Expired(barking_packet::PacketId),
}

/// Reads `item` as a genuine packet of this pickup: at least
/// `MIN_PACKET_BYTES`, decoding as one, addressed to one of the requested
/// `mailboxes`; `Expired` past its expiry (an ack is kept `ACK_GRACE_SECS`
/// past it). `None` otherwise: junk. (The `Wire` payload inside is sealed:
/// a client cannot read it here, the packet envelope is what it can check.)
fn packet_id(item: &[u8], mailboxes: &[MailboxId], now: u64) -> Option<Item> {
    if item.len() < MIN_PACKET_BYTES {
        return None;
    }
    let p = barking_packet::Packet::decode(item).ok()?;
    if !mailboxes.contains(&p.mailbox) {
        return None;
    }
    let live = u64::from(p.expires_at).saturating_add(barking_packet::ACK_GRACE_SECS) >= now;
    Some(if live {
        Item::Live(p.id)
    } else {
        Item::Expired(p.id)
    })
}

/// True if a page asked at `asked` bytes, holding `items` items of `bytes`
/// bytes in all, announced a continuation while far below what an honest
/// node puts in it: it fills a page until the next item would not fit
/// (`MAX_PACKET_LEN` at most) or `MAX_PAGE_ITEMS` items. The page size is
/// taken at half a response at most, so that a node with a smaller own limit
/// is not blamed.
fn underfilled(asked: u32, items: usize, bytes: usize) -> bool {
    let full = (asked as usize).min(MAX_RESPONSE_BYTES / 2);
    items < MAX_PAGE_ITEMS && bytes.saturating_add(barking_packet::fragment::MAX_PACKET_LEN) < full
}

/// True if a continued page asked at `asked` bytes, holding `items` items of
/// `bytes` bytes in all, was cut before the next page's first item, of
/// `next_len` bytes, although that item fitted in it: an honest node only
/// ends a page at `MAX_PAGE_ITEMS` items or when the next item does not fit.
/// The page size is taken at half a response at most (see `underfilled`).
/// At the smallest page size, where `underfilled` cannot tell, this still
/// catches a node pacing small items.
fn cut_early(asked: u32, items: usize, bytes: usize, next_len: usize) -> bool {
    let full = (asked as usize).min(MAX_RESPONSE_BYTES / 2);
    items < MAX_PAGE_ITEMS && bytes.saturating_add(next_len) <= full
}

/// Index in `FETCH_PAGE_SIZES` of the largest size not above `bytes` (the
/// smallest size below it).
fn size_index(bytes: u32) -> usize {
    FETCH_PAGE_SIZES
        .iter()
        .position(|&s| s <= bytes)
        .unwrap_or(FETCH_PAGE_SIZES.len() - 1)
}

/// True if a page of size `FETCH_PAGE_SIZES[i]` fits twice in `left`: twice
/// its expected time at the throughput `rate` measured in this call, or,
/// before any measure, twice its timeout.
fn page_fits(i: usize, left: Duration, rate: Option<f64>) -> bool {
    let bytes = FETCH_PAGE_SIZES[i];
    let need = match rate {
        Some(r) if r > 0.0 => Duration::from_secs_f64(f64::from(bytes) / r),
        _ => page_timeout(bytes),
    };
    need.saturating_mul(2) <= left
}

/// Size index a page is asked at: the session's `learned` one, smaller
/// while it does not fit in `left` (see `page_fits`), never below the
/// smallest.
fn page_for(learned: usize, left: Duration, rate: Option<f64>) -> usize {
    let mut i = learned.min(FETCH_PAGE_SIZES.len() - 1);
    while i + 1 < FETCH_PAGE_SIZES.len() && !page_fits(i, left, rate) {
        i += 1;
    }
    i
}

/// True if twice the expected time of a page of size `FETCH_PAGE_SIZES[i]`
/// at the throughput `rate` fits within its own timeout.
fn fits_timeout(i: usize, rate: f64) -> bool {
    let bytes = FETCH_PAGE_SIZES[i];
    rate > 0.0
        && Duration::from_secs_f64(f64::from(bytes) / rate).saturating_mul(2) <= page_timeout(bytes)
}

/// After a full page (one with a continuation) asked at size index `asked`,
/// with the session at `learned` and `rate` measured: the next size up if
/// twice its expected time fits within its own timeout, else `learned`.
fn grown(learned: usize, asked: usize, rate: Option<f64>) -> usize {
    match (asked.checked_sub(1), rate) {
        (Some(up), Some(r)) if asked <= learned && fits_timeout(up, r) => up,
        _ => learned,
    }
}

/// Page size learned on a link: the one the session asks (`page`), and
/// what of it a caller may carry to a later session (`carried`).
#[derive(Clone, Copy, Debug, Default)]
struct PageLearn {
    /// Index in `FETCH_PAGE_SIZES` of the size the next page starts from.
    page: usize,
    /// Smallest size (largest index) carried whatever the cause: the size
    /// set by the caller, or a shrink, at most down to `CARRIED_FLOOR`.
    kept: usize,
    /// Largest index of a page that failed slowly: a timeout, or a reset
    /// or garbage after a third of the page's timeout or more
    /// (`SLOW_FAILURE_DIVISOR`).
    timed_out: Option<usize>,
    /// Last throughput measured (bytes per second).
    rate: Option<f64>,
}

impl PageLearn {
    /// The caller's size index `page` to carry from: the session's pages
    /// start from it, or from the smaller size already reached on this
    /// link (only ever smaller: nothing a node could use). The evidence of
    /// this session (slow failures, throughput) is kept.
    fn start_from(&mut self, page: usize) {
        self.page = self.page.max(page);
        self.kept = page;
    }

    /// The page at size index `size` failed (`slow`: a timeout, or a late
    /// reset): the session goes on smaller, but only a slow failure may
    /// carry a size below `CARRIED_FLOOR`.
    fn shrink(&mut self, size: usize, slow: bool) {
        let next = (size + 1).min(FETCH_PAGE_SIZES.len() - 1);
        self.page = self.page.max(next);
        self.kept = self.kept.max(next.min(CARRIED_FLOOR));
        if slow {
            self.timed_out = self.timed_out.max(Some(size));
        }
    }

    /// Size index a timeout carries: the one below the page that timed
    /// out, if that is not below `CARRIED_FLOOR` or if the throughput
    /// measured makes the page too large for its timeout.
    fn timeout_floor(&self) -> Option<usize> {
        let t = self.timed_out?;
        let next = (t + 1).min(FETCH_PAGE_SIZES.len() - 1);
        (next <= CARRIED_FLOOR || self.rate.is_some_and(|r| !fits_timeout(t, r))).then_some(next)
    }

    /// Size index a caller may carry: the session's, not below what the
    /// failures justify.
    fn carried(&self) -> usize {
        self.page
            .min(self.kept.max(self.timeout_floor().unwrap_or(0)))
    }

    /// True if a slow failure (a timeout or a late reset, at a measured
    /// low throughput below `MIN_CARRIED_PAGE_BYTES`) justifies the carried
    /// size.
    fn confirmed(&self) -> bool {
        self.timeout_floor().is_some_and(|t| t >= self.carried())
    }
}
/// Maximum number of pages followed per `fetch` call.
pub const MAX_FETCH_PAGES: usize = 1_000;
/// Maximum duration of a `fetch` call.
pub const FETCH_DEADLINE: Duration = Duration::from_secs(120);
/// Timeout for establishing the connection (handshake included).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Timeout for a request (send and response).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// At most this many mailboxes per `Fetch` request, whatever the node announces.
const MAX_MAILBOXES: usize = 64;
/// Difficulty increase after `PowTooWeak`.
const POW_RETRY_STEP: u8 = 2;
/// Bits a chunk deposit's single retry adds to the base difficulty after
/// `PowTooWeak`: the most a node's fill surcharge asks of a chunk (+1 per
/// doubling beyond an eighth of its quota, never exceeded: 3).
pub const CHUNK_POW_RETRY_BITS: u8 = 3;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("cannot connect to the node: {0}")]
    Connect(String),
    /// The server answered the handshake with a QUIC CONNECTION_REFUSED:
    /// it is up but turns new connections away on purpose (stopping, out of
    /// service, connection caps reached).
    #[error("the node refuses new connections")]
    ConnectionRefused,
    #[error("connection to the node lost: {0}")]
    Connection(#[from] quinn::ConnectionError),
    #[error("protocol version incompatible with this node")]
    Version,
    #[error("the node refuses: {}", .0.describe())]
    Refused(ErrorReason),
    #[error("invalid response from the node: {0}")]
    Protocol(&'static str),
    #[error("frame: {0}")]
    Frame(#[from] FrameError),
    #[error("the node does not respond in time")]
    Timeout,
    #[error("proof-of-work budget exhausted for this synchronization")]
    PowBudget,
    /// The caller's progress hook stopped the transfer.
    #[error("the transfer was stopped")]
    Cancelled,
}

/// Resume position of a pickup, per mailbox: `seen[mailbox] = n` says that
/// all packets of this mailbox with cursor `<= n` have been received (`n` is
/// always a packet cursor, below `ACK_CURSOR_BASE`: an acknowledgement
/// cursor would skip packets that arrived since). A slice resumes at the
/// minimum of the mailboxes it contains (0 for an unknown mailbox): the
/// list of mailboxes may change from one pickup to the next without rereading everything.
/// Mailboxes are grouped into slices by position: mailboxes
/// without a position together, the others by decreasing position, so that a
/// new mailbox does not bring an advanced mailbox back to the start.
/// Valid only for a single node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FetchResume {
    pub seen: HashMap<[u8; 16], u64>,
}

impl FetchResume {
    /// Starting cursor of a slice.
    fn start(&self, chunk: &[MailboxId]) -> Option<u64> {
        let min = chunk
            .iter()
            .map(|m| self.seen.get(&m.0).copied().unwrap_or(0))
            .min()
            .unwrap_or(0);
        (min > 0).then_some(min)
    }

    /// A page with continuation `n` was taken for `chunk`.
    fn advance(&mut self, chunk: &[MailboxId], n: u64) {
        if n >= ACK_CURSOR_BASE {
            return;
        }
        for m in chunk {
            let e = self.seen.entry(m.0).or_insert(0);
            *e = (*e).max(n);
        }
    }

    /// Slices of at most `per` mailboxes: mailboxes without a position first, then
    /// the others by decreasing position.
    fn chunks(&self, mailboxes: &[MailboxId], per: usize) -> Vec<Vec<MailboxId>> {
        let at = |m: &MailboxId| self.seen.get(&m.0).copied().unwrap_or(0);
        let mut zero: Vec<MailboxId> = mailboxes.iter().filter(|m| at(m) == 0).copied().collect();
        zero.dedup();
        let mut known: Vec<MailboxId> = mailboxes.iter().filter(|m| at(m) > 0).copied().collect();
        known.sort_by_key(|m| core::cmp::Reverse(at(m)));
        known.dedup();
        zero.chunks(per)
            .chain(known.chunks(per))
            .map(<[MailboxId]>::to_vec)
            .collect()
    }

    /// Keeps only these mailboxes.
    pub fn retain(&mut self, mailboxes: &[MailboxId]) {
        self.seen.retain(|k, _| mailboxes.iter().any(|m| m.0 == *k));
    }
}

/// Why a pickup returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchStop {
    /// Every mailbox read to its end.
    Complete,
    /// The node's rate limit, after pages already taken.
    RateLimited,
    /// A client cap: items, bytes or pages.
    ClientLimit,
    /// The call's deadline (`set_fetch_deadline`).
    Deadline,
    /// Connection lost, or a page given up at the smallest size, after pages
    /// already taken.
    Connection,
    /// The item or page cap, or the call's deadline, after the node sent a
    /// continued page far below the size asked, or one the next page's
    /// first item would have fitted in (an honest node fills its pages):
    /// the node's doing, not the link's.
    Paced,
}

pub type Result<T> = core::result::Result<T, ClientError>;

/// Opens a QUIC connection pinned on `expected`, without `Hello`. The endpoint
/// must live as long as the connection.
pub async fn open_connection(addr: SocketAddr, expected: NodeId) -> Result<(Endpoint, Connection)> {
    open_connection_with(addr, tls::client_config(expected)).await
}

/// `open_connection` with the given TLS client configuration.
async fn open_connection_with(
    addr: SocketAddr,
    tls_config: rustls::ClientConfig,
) -> Result<(Endpoint, Connection)> {
    let bind: SocketAddr = if addr.is_ipv6() {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    } else {
        (std::net::Ipv4Addr::UNSPECIFIED, 0).into()
    };
    let mut endpoint = Endpoint::client(bind).map_err(|e| ClientError::Connect(e.to_string()))?;
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls_config)
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(crypto));
    cfg.transport_config(Arc::new(no_incoming_streams()));
    endpoint.set_default_client_config(cfg);
    let connecting = endpoint
        .connect(addr, tls::CERT_NAME)
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    let conn = timeout(CONNECT_TIMEOUT, connecting)
        .await
        .map_err(|_| ClientError::Timeout)?
        .map_err(handshake_error)?;
    Ok((endpoint, conn))
}

/// A handshake failure; an explicit CONNECTION_REFUSED from the server is
/// kept apart from the others (unreachable, bad identity, ...).
fn handshake_error(e: quinn::ConnectionError) -> ClientError {
    match e {
        quinn::ConnectionError::ConnectionClosed(c)
            if c.error_code == quinn::TransportErrorCode::CONNECTION_REFUSED =>
        {
            ClientError::ConnectionRefused
        }
        e => ClientError::Connect(e.to_string()),
    }
}

/// Sends a request on a new stream and reads the single response.
pub async fn request(conn: &Connection, req: &Request) -> Result<Response> {
    request_within(conn, req, REQUEST_TIMEOUT).await
}

async fn request_within(conn: &Connection, req: &Request, limit: Duration) -> Result<Response> {
    timeout(limit, async {
        let (mut send, mut recv) = conn.open_bi().await?;
        frame::write(&mut send, req, MAX_REQUEST_BYTES).await?;
        // The stream may already be closed by the node: the read will tell.
        let _ = send.finish();
        Ok(frame::read::<Response>(&mut recv, MAX_RESPONSE_BYTES).await?)
    })
    .await
    .map_err(|_| ClientError::Timeout)?
}

/// Client entry point.
pub struct Client;

impl Client {
    /// Connects to node `expected` (identity verified by TLS), sends
    /// `Hello` and checks the announced version and parameters.
    pub async fn connect(addr: SocketAddr, expected: NodeId) -> Result<Session> {
        let (endpoint, conn) = open_connection(addr, expected).await?;
        Self::session(endpoint, conn, expected).await
    }

    /// Like `connect`, presenting the client certificate of a node
    /// (`identity`): what the push relay requires for `Wake`.
    pub async fn connect_as(
        addr: SocketAddr,
        expected: NodeId,
        identity: &tls::NodeIdentity,
    ) -> Result<Session> {
        let cfg = tls::node_client_config_for(expected, identity);
        let (endpoint, conn) = open_connection_with(addr, cfg).await?;
        Self::session(endpoint, conn, expected).await
    }

    /// `Hello` on a fresh connection, then the session.
    async fn session(endpoint: Endpoint, conn: Connection, expected: NodeId) -> Result<Session> {
        let (pow_bits, limits, peer_version, rtt) = hello(&conn, expected).await?;
        Ok(Session {
            endpoint,
            conn,
            node_id: expected,
            pow_bits,
            limits,
            peer_version,
            stop: FetchStop::Complete,
            pow_budget: None,
            pow_spent: 0,
            slot_pow: None,
            fetch_deadline: FETCH_DEADLINE,
            learn: PageLearn::default(),
            rtt: Mutex::new(VecDeque::from([rtt])),
        })
    }
}

/// Connects from a node's endpoint: server identity pinned on
/// `expected`, client certificate of `key`, then `Hello` and version
/// check like `Client::connect`. Requests then go through
/// `request(&conn, &req)`.
pub async fn connect_peer(
    endpoint: &Endpoint,
    addr: SocketAddr,
    expected: NodeId,
    key: &SigningKey,
) -> Result<Connection> {
    let identity = tls::NodeIdentity::new(key);
    Ok(connect_node(endpoint, addr, expected, &identity).await?.0)
}

/// Like `connect_peer`, with the node identity already built (once
/// for all its connections); also returns the base difficulty announced
/// by the called node in `Hello`.
pub async fn connect_node(
    endpoint: &Endpoint,
    addr: SocketAddr,
    expected: NodeId,
    identity: &tls::NodeIdentity,
) -> Result<(Connection, u8)> {
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls::node_client_config_for(
        expected, identity,
    ))
    .map_err(|e| ClientError::Connect(e.to_string()))?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(crypto));
    cfg.transport_config(Arc::new(no_incoming_streams()));
    let connecting = endpoint
        .connect_with(cfg, addr, tls::CERT_NAME)
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    let conn = timeout(CONNECT_TIMEOUT, connecting)
        .await
        .map_err(|_| ClientError::Timeout)?
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    // TLS 1.3: the server judges the client certificate after the end of the
    // client handshake; its rejection only appears on the first stream,
    // as a closed connection (stream or connection error depending on
    // timing). A connection closed during `Hello` is therefore a connection
    // failure.
    match hello(&conn, expected).await {
        Ok((pow_bits, ..)) => Ok((conn, pow_bits)),
        // Only transport errors are remapped: `Version`,
        // `Refused` and `Protocol` are responses from the node, returned as
        // they are even if the connection closes right after.
        Err(e @ (ClientError::Frame(_) | ClientError::Connection(_))) => {
            match conn.close_reason() {
                Some(reason) => Err(ClientError::Connect(reason.to_string())),
                None => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// Transport of a caller: the server opens no stream towards it.
fn no_incoming_streams() -> quinn::TransportConfig {
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams(0u32.into());
    transport
}

/// Sends `Hello` and checks the announced version and parameters; returns the
/// base difficulty, the node's limits and the protocol version to speak with
/// it (the lower of its highest and ours), and the round trip time of the
/// exchange.
async fn hello(conn: &Connection, expected: NodeId) -> Result<(u8, Limits, u16, Duration)> {
    let hello = Request::Hello {
        version: PROTOCOL_VERSION,
        min_version: MIN_PROTOCOL_VERSION,
    };
    let sent = Instant::now();
    let response = request(conn, &hello).await?;
    let rtt = sent.elapsed();
    match response {
        Response::Hello {
            version,
            min_version,
            node_id,
            pow_bits,
            limits,
        } => {
            if node_id != expected {
                return Err(ClientError::Protocol("announced identifier differs"));
            }
            if min_version > version {
                return Err(ClientError::Protocol("inconsistent announced versions"));
            }
            if !crate::versions_overlap(
                min_version,
                version,
                MIN_PROTOCOL_VERSION,
                PROTOCOL_VERSION,
            ) {
                return Err(ClientError::Version);
            }
            if pow_bits > pow::MAX_POW_BITS {
                return Err(ClientError::Protocol("required proof of work too strong"));
            }
            if limits.max_mailboxes_per_fetch == 0 {
                return Err(ClientError::Protocol("pickup limit is zero"));
            }
            Ok((pow_bits, limits, version.min(PROTOCOL_VERSION), rtt))
        }
        Response::Error(ErrorReason::VersionTooOld) => Err(ClientError::Version),
        Response::Error(r) => Err(ClientError::Refused(r)),
        _ => Err(ClientError::Protocol("unexpected response to Hello")),
    }
}

/// Connection established with a node, after `Hello`.
pub struct Session {
    endpoint: Endpoint,
    conn: Connection,
    node_id: NodeId,
    pow_bits: u8,
    limits: Limits,
    /// Highest protocol version both sides speak.
    peer_version: u16,
    /// Why the last pickup stopped.
    stop: FetchStop,
    /// Permitted proof work (expected attempts), `None`: unbounded.
    pow_budget: Option<u64>,
    /// Proof work spent (expected attempts, `2^bits` per proof).
    pow_spent: u64,
    /// Maximum duration of a `fetch` / `fetch_resumable` call.
    fetch_deadline: Duration,
    /// Page size reached on this link, kept from one call to the next.
    learn: PageLearn,
    /// Round trip times of the last `MAX_RTT_SAMPLES` timed requests, oldest first.
    rtt: Mutex<VecDeque<Duration>>,
    /// The last slot write's proof of work: its content, bits and nonce
    /// (`put_slot_proved`), so that sending it again with a slot proof
    /// does not climb the difficulty a second time.
    slot_pow: Option<([u8; 32], u8, u64)>,
}

/// True for the requests whose round trip time says something about the
/// link: small, one response. Not `Fetch` / `FindValue` (paginated), not
/// `Store` / `Wake` (node to node).
fn timed(req: &Request) -> bool {
    matches!(
        req,
        Request::Hello { .. }
            | Request::Ping { .. }
            | Request::Info { .. }
            | Request::FindNode { .. }
            | Request::Subscribe { .. }
            | Request::SubscribeOwned { .. }
            | Request::Unsubscribe { .. }
            | Request::Deposit { .. }
            | Request::GateKeys
    )
}

impl Session {
    /// Bounds the proof work of subsequent deposits (in expected attempts,
    /// `2^bits` per proof, counted before searching): beyond that, `deposit`
    /// returns `ClientError::PowBudget` without computing.
    pub fn set_pow_budget(&mut self, budget: Option<u64>) {
        self.pow_budget = budget;
    }

    /// Maximum duration of subsequent pickup calls (default `FETCH_DEADLINE`):
    /// beyond that, partial pickup with what was taken.
    pub fn set_fetch_deadline(&mut self, d: Duration) {
        self.fetch_deadline = d;
    }

    /// Page size the next pickup starts from (one of `FETCH_PAGE_SIZES`,
    /// the largest not above `bytes`): typically the `page_bytes` of an
    /// earlier session with the same node. On a session that already
    /// reached a smaller size, the pages start from that one; what this
    /// session learned about the link (`page_confirmed`) is kept.
    pub fn set_page_bytes(&mut self, bytes: u32) {
        self.learn.start_from(size_index(bytes));
    }

    /// Page size to carry to a later session with this node (one of
    /// `FETCH_PAGE_SIZES`): the size reached on this link (smaller after
    /// pages cut off in transit, larger after full pages that came fast),
    /// but never below `MIN_CARRIED_PAGE_BYTES` (or the size set) unless a
    /// page failed slowly (timeout, or reset after a third of its timeout) at a
    /// measured throughput too low for it. A fast reset or garbage costs a
    /// node nothing: it may shrink this session's pages, not the ones of
    /// the sessions to come.
    pub fn page_bytes(&self) -> u32 {
        FETCH_PAGE_SIZES[self.learn.carried()]
    }

    /// True if, since the session started, a slow page failure (at a
    /// measured low throughput below `MIN_CARRIED_PAGE_BYTES`) justified
    /// `page_bytes`: a caller lets a carried size grow back when no such
    /// failure confirms it.
    pub fn page_confirmed(&self) -> bool {
        self.learn.confirmed()
    }

    /// Proof work spent by this session.
    pub fn pow_spent(&self) -> u64 {
        self.pow_spent
    }

    pub fn node_id(&self) -> NodeId {
        self.node_id
    }

    /// Base difficulty announced by the node (at most `MAX_POW_BITS`).
    pub fn pow_bits(&self) -> u8 {
        self.pow_bits
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// True if the node understands `SubscribeOwned` (protocol 3).
    pub fn owner_proof_supported(&self) -> bool {
        self.peer_version >= 3
    }

    /// Highest protocol version both sides speak.
    pub fn peer_version(&self) -> u16 {
        self.peer_version
    }

    /// True if the node understands `Info` (protocol 5).
    pub fn info_supported(&self) -> bool {
        self.peer_version >= 5
    }

    /// Round trip times of the last timed requests (at most
    /// `MAX_RTT_SAMPLES`), the most recent last. `Hello`, `Ping`, `Info`,
    /// `FindNode`, `Subscribe*`, `Unsubscribe` and `Deposit` are timed.
    pub fn rtt_samples(&self) -> Vec<Duration> {
        let rtt = self.rtt.lock().unwrap_or_else(|e| e.into_inner());
        rtt.iter().copied().collect()
    }

    fn record_rtt(&self, rtt: Duration) {
        let mut samples = self.rtt.lock().unwrap_or_else(|e| e.into_inner());
        if samples.len() == MAX_RTT_SAMPLES {
            samples.pop_front();
        }
        samples.push_back(rtt);
    }

    /// Furthest expiry from now the node accepts (`max_expiry_secs` of the
    /// negotiated version).
    pub fn max_expiry_secs(&self) -> u64 {
        max_expiry_secs(self.peer_version)
    }

    /// Underlying QUIC connection (tests, diagnostics).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Raw request on this connection.
    pub async fn request(&self, req: &Request) -> Result<Response> {
        if !timed(req) {
            return request(&self.conn, req).await;
        }
        let sent = Instant::now();
        let response = request(&self.conn, req).await?;
        self.record_rtt(sent.elapsed());
        Ok(response)
    }

    /// The node's own public report, plus its link state to the push relay
    /// `relay` names. `None`
    /// if the node speaks a protocol older than 5 (nothing is sent), answers
    /// with an error, or sends a report `NodeInfoReport::sanitized` refuses
    /// (an ill-formed origin alone is dropped from it).
    pub async fn info(&self, relay: Option<NodeId>) -> Result<Option<NodeInfoReport>> {
        if !self.info_supported() {
            return Ok(None);
        }
        match self.request(&Request::Info { relay }).await? {
            Response::Info(report) => Ok(report.sanitized()),
            Response::Error(_) => Ok(None),
            _ => Err(ClientError::Protocol("unexpected response to Info")),
        }
    }

    /// The bulletin file the node holds, if issued after `have` (spec §6.5),
    /// read part by part; unchecked: the caller verifies it. A node whose
    /// bulletin changes between two parts, or whose parts do not add up,
    /// is a protocol error.
    pub async fn bulletin(&self, have: u64) -> Result<Option<Vec<u8>>> {
        let max_parts = crate::bulletin::MAX_BYTES.div_ceil(BULLETIN_PART_BYTES);
        let mut bytes = Vec::new();
        let mut first: Option<(u64, u16)> = None;
        let mut part = 0u16;
        loop {
            let got = match self.request(&Request::Bulletin { have, part }).await? {
                Response::Bulletin(None) if part == 0 => return Ok(None),
                Response::Bulletin(Some(p)) => p,
                Response::Error(r) => return Err(ClientError::Refused(r)),
                _ => return Err(ClientError::Protocol("unexpected response to Bulletin")),
            };
            let (issued_at, parts) = *first.get_or_insert((got.issued_at, got.parts));
            if got.issued_at != issued_at
                || got.parts != parts
                || parts == 0
                || got.part != part
                || usize::from(parts) > max_parts
                || got.data.len() > BULLETIN_PART_BYTES
                || bytes.len() + got.data.len() > crate::bulletin::MAX_BYTES
            {
                return Err(ClientError::Protocol("bulletin parts do not add up"));
            }
            bytes.extend_from_slice(&got.data);
            part += 1;
            if part >= parts {
                return Ok(Some(bytes));
            }
        }
    }

    /// True if the node understands `RelayList` (protocol 10).
    pub fn relay_list_supported(&self) -> bool {
        self.peer_version >= 10
    }

    /// The relay list file of `signer` the node holds, if its `seq` is above
    /// `have`; unchecked: the caller verifies it. `None` too if the node
    /// speaks a protocol older than 10 (nothing is sent). A file over
    /// `MAX_LIST_BYTES` is a protocol error.
    pub async fn relay_list(&self, signer: SignerId, have: u64) -> Result<Option<Vec<u8>>> {
        if !self.relay_list_supported() {
            return Ok(None);
        }
        match self.request(&Request::RelayList { signer, have }).await? {
            Response::RelayList(Some(bytes)) if bytes.len() > MAX_LIST_BYTES => {
                Err(ClientError::Protocol("relay list too large"))
            }
            Response::RelayList(list) => Ok(list),
            Response::Error(r) => Err(ClientError::Refused(r)),
            _ => Err(ClientError::Protocol("unexpected response to RelayList")),
        }
    }

    /// Deposits an encoded packet. Computes the proof of work of a message
    /// (not of an acknowledgement), first at the base difficulty plus the
    /// tier supplement; on `PowTooWeak`, retries with 2 more bits up to
    /// `MAX_POW_BITS`. `Ok(Err(reason))`: refusal by the node.
    pub async fn deposit(
        &mut self,
        packet: &[u8],
    ) -> Result<core::result::Result<(), ErrorReason>> {
        self.deposit_admitted(packet, None).await
    }

    /// `deposit` with the packet's admission proof (protocol 9, spec §8.4),
    /// the same on every node that receives the packet.
    pub async fn deposit_admitted(
        &mut self,
        packet: &[u8],
        admission: Option<&crate::admission::AdmissionProof>,
    ) -> Result<core::result::Result<(), ErrorReason>> {
        // An unreadable packet goes out without proof: the node will answer `Malformed`.
        let target = match Packet::decode(packet) {
            Ok(p) if p.kind == Kind::Message => Some((p.mailbox, p.tier)),
            _ => None,
        };
        let Some((mailbox, tier)) = target else {
            return self.deposit_once(packet, 0, admission).await;
        };
        let content = pow::content_hash(packet);
        let mut bits = self
            .pow_bits
            .saturating_add(pow::tier_surcharge(tier))
            .min(pow::MAX_POW_BITS);
        loop {
            let nonce = self.prove(content, mailbox, bits).await?;
            match self.deposit_once(packet, nonce, admission).await? {
                Err(ErrorReason::PowTooWeak) if bits < pow::MAX_POW_BITS => {
                    bits = retry_bits(bits);
                }
                other => return Ok(other),
            }
        }
    }

    /// Checks the work budget, then solves a proof over `content`/`mailbox`
    /// at `bits` (shared by `deposit` and `subscribe`).
    async fn prove(&mut self, content: [u8; 32], mailbox: MailboxId, bits: u8) -> Result<u64> {
        let work = pow::expected_work(bits);
        if self
            .pow_budget
            .is_some_and(|b| self.pow_spent.saturating_add(work) > b)
        {
            return Err(ClientError::PowBudget);
        }
        self.pow_spent = self.pow_spent.saturating_add(work);
        solve(content, mailbox, bits).await
    }

    /// Sends a sealed issuance request to `gate` through this node (protocol
    /// 9, spec §8.3), with work at the base difficulty. `Ok(Ok(sealed))`:
    /// the gate's sealed answer; `Ok(Err(reason))`: the node's refusal
    /// (`UnknownGate`, `GateUnreachable`, ...).
    pub async fn issue(
        &mut self,
        gate: NodeId,
        sealed: &[u8],
    ) -> Result<core::result::Result<Vec<u8>, ErrorReason>> {
        let (content, mailbox) = crate::admission::issue_pow_target(&gate, sealed);
        let mut bits = self.pow_bits;
        loop {
            let pow = self.prove(content, mailbox, bits).await?;
            let req = Request::Issue {
                gate,
                sealed: sealed.to_vec(),
                pow,
            };
            match self.request(&req).await? {
                Response::Issued { sealed } => return Ok(Ok(sealed)),
                Response::Error(ErrorReason::PowTooWeak) if bits < pow::MAX_POW_BITS => {
                    bits = retry_bits(bits);
                }
                Response::Error(r) => return Ok(Err(r)),
                _ => return Err(ClientError::Protocol("unexpected response to Issue")),
            }
        }
    }

    /// The public day keys of the gate at the other end (protocol 9).
    pub async fn gate_keys(&self) -> Result<Vec<crate::msg::GateDayKey>> {
        match self.request(&Request::GateKeys).await? {
            Response::GateKeys(keys) => Ok(keys),
            Response::Error(r) => Err(ClientError::Refused(r)),
            _ => Err(ClientError::Protocol("unexpected response to GateKeys")),
        }
    }

    /// Registers a wake subscription with this node. The proof of work is
    /// computed at the session's base difficulty (no tier supplement); on
    /// `PowTooWeak`, retries with 2 more bits up to `MAX_POW_BITS`.
    /// `Ok(Err(reason))`: refusal by the node.
    pub async fn subscribe(
        &mut self,
        sub: &Subscription,
    ) -> Result<core::result::Result<(), ErrorReason>> {
        self.subscribe_with(sub, |pow| Request::Subscribe {
            sub: sub.clone(),
            pow,
        })
        .await
    }

    /// `subscribe` for an intro mailbox, with proof of ownership. Requires a
    /// node that speaks protocol 3 (`owner_proof_supported`).
    pub async fn subscribe_owned(
        &mut self,
        sub: &Subscription,
        owner: &OwnerProof,
    ) -> Result<core::result::Result<(), ErrorReason>> {
        self.subscribe_with(sub, |pow| Request::SubscribeOwned {
            sub: sub.clone(),
            pow,
            owner: owner.clone(),
        })
        .await
    }

    /// Proof-of-work loop shared by `subscribe` and `subscribe_owned`.
    async fn subscribe_with(
        &mut self,
        sub: &Subscription,
        build: impl Fn(u64) -> Request,
    ) -> Result<core::result::Result<(), ErrorReason>> {
        let content = subscription_hash(sub);
        let mut bits = self.pow_bits;
        loop {
            let nonce = self.prove(content, sub.mailbox, bits).await?;
            match self.request(&build(nonce)).await? {
                Response::Ok => return Ok(Ok(())),
                Response::Error(ErrorReason::PowTooWeak) if bits < pow::MAX_POW_BITS => {
                    bits = retry_bits(bits);
                }
                Response::Error(r) => return Ok(Err(r)),
                _ => return Err(ClientError::Protocol("unexpected response to Subscribe")),
            }
        }
    }

    /// Cancels the wake subscriptions of `mailbox` made with the secret whose
    /// hash they carry.
    pub async fn unsubscribe(&self, mailbox: MailboxId, cancel_secret: [u8; 32]) -> Result<()> {
        let req = Request::Unsubscribe {
            mailbox,
            cancel_secret,
        };
        match self.request(&req).await? {
            Response::Ok => Ok(()),
            Response::Error(r) => Err(ClientError::Refused(r)),
            _ => Err(ClientError::Protocol("unexpected response to Unsubscribe")),
        }
    }

    /// Asks a relay to push the sealed wake tokens `items`.
    pub async fn wake(&self, items: Vec<Vec<u8>>) -> Result<()> {
        match self.request(&Request::Wake { items }).await? {
            Response::Ok => Ok(()),
            Response::Error(r) => Err(ClientError::Refused(r)),
            _ => Err(ClientError::Protocol("unexpected response to Wake")),
        }
    }

    /// Writes one part of a slot with the proof the caller computed in
    /// `req.pow` (`slot::solve_pow`). The node requires its base difficulty
    /// plus a surcharge as its slots fill up, answering `PowTooWeak` below
    /// it: `put_slot_proved` computes the proof and learns that difficulty.
    pub async fn put_slot(&self, req: PutSlot) -> Result<()> {
        match self.request(&req.into()).await? {
            Response::Ok => Ok(()),
            Response::Error(r) => Err(ClientError::Refused(r)),
            _ => Err(ClientError::Protocol("unexpected response to PutSlot")),
        }
    }

    /// Reads one part of a slot: the part, the deletion the node keeps
    /// (its tombstone), or `NotFound`. Signatures are not checked here: the
    /// caller knows the owner (`slot::part_signed`, `slot::deletion_signed`).
    pub async fn get_slot(&self, slot: [u8; 32], part: u16) -> Result<SlotRead> {
        match self.request(&Request::GetSlot { slot, part }).await? {
            Response::Slot {
                seq,
                part: got,
                parts,
                data,
                stored_at,
                sig,
            } => {
                if got != part || !part_fits(got, parts, data.len()) {
                    return Err(ClientError::Protocol("slot part out of range"));
                }
                Ok(SlotRead::Part(SlotPart {
                    seq,
                    part: got,
                    parts,
                    data,
                    stored_at,
                    sig,
                }))
            }
            Response::SlotDeleted { seq, sig } => Ok(SlotRead::Deleted { seq, sig }),
            Response::Error(ErrorReason::NotFound) => Ok(SlotRead::NotFound),
            Response::Error(r) => Err(ClientError::Refused(r)),
            _ => Err(ClientError::Protocol("unexpected response to GetSlot")),
        }
    }

    /// Deletes a slot. `sig` signs `slot::delete_signed_bytes(&slot, seq)`
    /// and `pow` is `slot::solve_pow` over those same bytes, at the
    /// difficulty the node requires (see `put_slot`; `delete_slot_proved`
    /// computes it).
    pub async fn delete_slot(
        &self,
        slot: [u8; 32],
        owner: [u8; 32],
        seq: u64,
        sig: [u8; 64],
        pow: u64,
    ) -> Result<()> {
        let req = Request::DeleteSlot {
            slot,
            owner,
            seq,
            sig,
            pow,
        };
        match self.request(&req).await? {
            Response::Ok => Ok(()),
            Response::Error(r) => Err(ClientError::Refused(r)),
            _ => Err(ClientError::Protocol("unexpected response to DeleteSlot")),
        }
    }

    /// `put_slot`, proof of work included: computes `req.pow` over
    /// `slot::put_signed_bytes` at the session's base difficulty and, on
    /// `PowTooWeak` (the node adds a surcharge as its slots fill up),
    /// retries with 2 more bits up to `MAX_POW_BITS`, as `deposit` does.
    /// Counts against the work budget. The same bytes sent again on this
    /// session (with the slot proof the node asked for, `SlotProofRequired`)
    /// reuse the last nonce and its difficulty. `req.slot_proof` is sent
    /// as given.
    pub async fn put_slot_proved(&mut self, mut req: PutSlot) -> Result<()> {
        let signed = slot::put_signed_bytes(&req.slot, req.seq, req.part, req.parts, &req.data);
        let content = slot::pow_content(&signed);
        let mailbox = slot::pow_mailbox(&req.slot);
        let mut cached = self.slot_pow.filter(|(c, ..)| *c == content);
        let mut bits = cached.map_or(self.pow_bits, |(_, b, _)| b);
        loop {
            req.pow = match cached.take() {
                Some((_, _, nonce)) => nonce,
                None => self.prove(content, mailbox, bits).await?,
            };
            self.slot_pow = Some((content, bits, req.pow));
            match self.put_slot(req.clone()).await {
                Err(ClientError::Refused(ErrorReason::PowTooWeak)) if bits < pow::MAX_POW_BITS => {
                    bits = retry_bits(bits);
                }
                other => return other,
            }
        }
    }

    /// `delete_slot`, proof of work included, like `put_slot_proved`.
    pub async fn delete_slot_proved(
        &mut self,
        slot_id: [u8; 32],
        owner: [u8; 32],
        seq: u64,
        sig: [u8; 64],
    ) -> Result<()> {
        let signed = slot::delete_signed_bytes(&slot_id, seq);
        let content = slot::pow_content(&signed);
        let mailbox = slot::pow_mailbox(&slot_id);
        let mut bits = self.pow_bits;
        loop {
            let nonce = self.prove(content, mailbox, bits).await?;
            match self.delete_slot(slot_id, owner, seq, sig, nonce).await {
                Err(ClientError::Refused(ErrorReason::PowTooWeak)) if bits < pow::MAX_POW_BITS => {
                    bits = retry_bits(bits);
                }
                other => return other,
            }
        }
    }

    /// True if the node announced that it accepts wake subscriptions.
    pub fn wake_supported(&self) -> bool {
        self.limits.wake
    }

    /// True if the node announced that it stores attachment chunks
    /// (`Limits::max_chunk_bytes` above 0, protocol 7).
    pub fn attachments_supported(&self) -> bool {
        self.limits.max_chunk_bytes > 0
    }

    /// Stores an attachment chunk of `data` under `delete_key` (the
    /// attachment's deletion public key) until `expires_at`, without a
    /// progress hook (`put_chunk_with`).
    pub async fn put_chunk(
        &mut self,
        chunk: [u8; 32],
        delete_key: [u8; 32],
        expires_at: u64,
        data: &[u8],
    ) -> Result<core::result::Result<u64, ErrorReason>> {
        self.put_chunk_with(chunk, delete_key, expires_at, data, &|_| true)
            .await
    }

    /// Stores an attachment chunk of `data` under `delete_key` (the
    /// attachment's deletion public key) until `expires_at`. Computes the
    /// proof of work for this node (`chunk::solve_put_pow`) at the
    /// session's base difficulty and, on `PowTooWeak` (the node adds a
    /// surcharge as its chunks fill up), retries once at
    /// `CHUNK_POW_RETRY_BITS` more: a node asking more again is answered
    /// `Ok(Err(PowTooWeak))`, so that a hostile holder cannot make the
    /// client solve and send the bytes again and again (the caller moves on
    /// to another node). Each attempt sends the bytes, within
    /// `chunk_timeout` and at the pace of `chunk::ChunkPace`, in pieces of
    /// `CHUNK_PIECE_BYTES`: `progress` hears 0 before each attempt (its
    /// proof included) and the bytes sent after each piece; its `false`
    /// resets the stream and ends the call as `Cancelled`.
    /// `Ok(Ok(expires_at))`: the expiry the node stored (at most 7 days
    /// out); `Ok(Err(reason))`: refusal by the node.
    pub async fn put_chunk_with(
        &mut self,
        chunk: [u8; 32],
        delete_key: [u8; 32],
        expires_at: u64,
        data: &[u8],
        progress: ChunkProgress<'_>,
    ) -> Result<core::result::Result<u64, ErrorReason>> {
        let len = u32::try_from(data.len())
            .ok()
            .filter(|l| *l <= MAX_CHUNK_BYTES)
            .ok_or(ClientError::Protocol("chunk too large"))?;
        let mut put = PutChunk {
            chunk,
            len,
            data_hash: *blake3::hash(data).as_bytes(),
            delete_key,
            expires_at,
            pow: 0,
        };
        let content = chunk::put_pow_content(&put, &self.node_id);
        let mailbox = chunk::put_pow_mailbox(&chunk);
        let retry = self
            .pow_bits
            .saturating_add(CHUNK_POW_RETRY_BITS)
            .min(pow::MAX_POW_BITS);
        let mut bits = self.pow_bits;
        loop {
            if !progress(0) {
                return Err(ClientError::Cancelled);
            }
            put.pow = self.prove(content, mailbox, bits).await?;
            match self.put_chunk_once(&put, data, progress).await? {
                Err(ErrorReason::PowTooWeak) if bits < retry => bits = retry,
                other => return Ok(other),
            }
        }
    }

    /// One `PutChunk`: the request frame, then the bytes piece by piece,
    /// then the answer. A node that refuses before reading the bytes stops
    /// the stream: the write fails and its answer is read all the same. A
    /// node that stops reading is left at the pace's limit (`Timeout`).
    async fn put_chunk_once(
        &self,
        put: &PutChunk,
        data: &[u8],
        progress: ChunkProgress<'_>,
    ) -> Result<core::result::Result<u64, ErrorReason>> {
        let req = Request::from(put.clone());
        let resp = timeout(chunk_timeout(put.len), async {
            let (mut send, mut recv) = self.conn.open_bi().await?;
            frame::write(&mut send, &req, MAX_REQUEST_BYTES).await?;
            let mut pace = chunk::ChunkPace::new(chunk::CHUNK_DEADLINE_BASE);
            let mut sent: u64 = 0;
            let mut whole = true;
            for piece in data.chunks(CHUNK_PIECE_BYTES) {
                match pace.step(piece.len(), send.write_all(piece)).await {
                    Some(Ok(())) => {}
                    Some(Err(_)) => {
                        whole = false;
                        break;
                    }
                    None => {
                        let _ = send.reset(0u32.into());
                        let _ = recv.stop(0u32.into());
                        return Err(ClientError::Timeout);
                    }
                }
                sent += piece.len() as u64;
                if !progress(sent) {
                    let _ = send.reset(0u32.into());
                    let _ = recv.stop(0u32.into());
                    return Err(ClientError::Cancelled);
                }
            }
            if whole {
                let _ = send.finish();
            }
            Ok::<_, ClientError>(frame::read::<Response>(&mut recv, MAX_RESPONSE_BYTES).await?)
        })
        .await
        .map_err(|_| ClientError::Timeout)??;
        match resp {
            Response::ChunkStored { expires_at } => Ok(Ok(expires_at)),
            Response::Error(r) => Ok(Err(r)),
            _ => Err(ClientError::Protocol("unexpected response to PutChunk")),
        }
    }

    /// Reads a chunk of any length without a progress hook
    /// (`get_chunk_with`).
    pub async fn get_chunk(&self, chunk: [u8; 32]) -> Result<ChunkRead> {
        self.get_chunk_with(chunk, None, &|_| true).await
    }

    /// Reads a chunk, no signature needed: its bytes and the expiry the node
    /// stored, or `NotFound`. With `expected`, the length the caller knows
    /// the chunk has, another length announced by the node is
    /// `WrongLength`, its bytes neither allocated nor read: a hostile holder
    /// cannot make the client download more than the chunk. The answer
    /// comes within `REQUEST_TIMEOUT`, the bytes within `chunk_timeout` of
    /// their length and at the pace of `chunk::ChunkPace` (a holder that
    /// drips is left within seconds, `Timeout`), read in pieces of
    /// `CHUNK_PIECE_BYTES`: `progress` hears 0 before the request and the
    /// bytes read after each piece; its `false` stops the stream and ends
    /// the call as `Cancelled`. A length above `MAX_CHUNK_BYTES`, or bytes
    /// beyond it, is a protocol error. The bytes are not checked here: the
    /// caller authenticates them.
    pub async fn get_chunk_with(
        &self,
        chunk: [u8; 32],
        expected: Option<u32>,
        progress: ChunkProgress<'_>,
    ) -> Result<ChunkRead> {
        if !progress(0) {
            return Err(ClientError::Cancelled);
        }
        let (mut recv, resp) = timeout(REQUEST_TIMEOUT, async {
            let (mut send, mut recv) = self.conn.open_bi().await?;
            frame::write(&mut send, &Request::GetChunk { chunk }, MAX_REQUEST_BYTES).await?;
            let _ = send.finish();
            let resp = frame::read::<Response>(&mut recv, MAX_RESPONSE_BYTES).await?;
            Ok::<_, ClientError>((recv, resp))
        })
        .await
        .map_err(|_| ClientError::Timeout)??;
        let (len, expires_at) = match resp {
            Response::Chunk { len, expires_at } => (len, expires_at),
            Response::Error(ErrorReason::NotFound) => return Ok(ChunkRead::NotFound),
            Response::Error(r) => return Err(ClientError::Refused(r)),
            _ => return Err(ClientError::Protocol("unexpected response to GetChunk")),
        };
        if len > MAX_CHUNK_BYTES {
            let _ = recv.stop(0u32.into());
            return Err(ClientError::Protocol("chunk too large"));
        }
        if expected.is_some_and(|e| e != len) {
            let _ = recv.stop(0u32.into());
            return Ok(ChunkRead::WrongLength);
        }
        let bytes = timeout(chunk_timeout(len), async {
            let mut bytes = vec![0; len as usize];
            let mut pace = chunk::ChunkPace::new(chunk::CHUNK_DEADLINE_BASE);
            let mut got: u64 = 0;
            for piece in bytes.chunks_mut(CHUNK_PIECE_BYTES) {
                let n = piece.len();
                match pace.step(n, recv.read_exact(piece)).await {
                    Some(Ok(())) => {}
                    Some(Err(_)) => return Err(ClientError::Protocol("chunk cut short")),
                    None => {
                        let _ = recv.stop(0u32.into());
                        return Err(ClientError::Timeout);
                    }
                }
                got += n as u64;
                if !progress(got) {
                    let _ = recv.stop(0u32.into());
                    return Err(ClientError::Cancelled);
                }
            }
            // Exactly `len` bytes: the stream ends there.
            recv.read_to_end(0)
                .await
                .map_err(|_| ClientError::Protocol("bytes beyond the chunk"))?;
            Ok::<_, ClientError>(bytes)
        })
        .await
        .map_err(|_| ClientError::Timeout)??;
        Ok(ChunkRead::Data { bytes, expires_at })
    }

    /// Erases the chunks held under `delete_key` stored at or before `at`.
    /// `sig` signs `chunk::delete_signed_bytes(node, &delete_key, at)` for
    /// this session's node; the proof of work over those bytes is computed
    /// at the session's base difficulty, 2 bits more on `PowTooWeak`.
    /// `Ok(Ok(()))` whether or not the node held any; `Ok(Err(reason))`:
    /// refusal by the node.
    pub async fn delete_chunks_proved(
        &mut self,
        delete_key: [u8; 32],
        at: u64,
        sig: [u8; 64],
    ) -> Result<core::result::Result<(), ErrorReason>> {
        let content = chunk::delete_pow_content(&self.node_id, &delete_key, at);
        let mailbox = chunk::delete_pow_mailbox(&delete_key);
        let mut bits = self.pow_bits;
        loop {
            let pow = self.prove(content, mailbox, bits).await?;
            let req = Request::DeleteChunks {
                delete_key,
                at,
                sig,
                pow,
            };
            match self.request(&req).await? {
                Response::Ok => return Ok(Ok(())),
                Response::Error(ErrorReason::PowTooWeak) if bits < pow::MAX_POW_BITS => {
                    bits = retry_bits(bits);
                }
                Response::Error(r) => return Ok(Err(r)),
                _ => return Err(ClientError::Protocol("unexpected response to DeleteChunks")),
            }
        }
    }

    async fn deposit_once(
        &self,
        packet: &[u8],
        pow: u64,
        admission: Option<&crate::admission::AdmissionProof>,
    ) -> Result<core::result::Result<(), ErrorReason>> {
        let req = Request::Deposit {
            packet: packet.to_vec(),
            pow,
            admission: admission.cloned(),
        };
        match self.request(&req).await? {
            Response::Ok => Ok(Ok(())),
            Response::Error(r) => Ok(Err(r)),
            _ => Err(ClientError::Protocol("unexpected response to Deposit")),
        }
    }

    /// Picks up packets and acknowledgements pending for `mailboxes` (split into
    /// 64 mailboxes, pages followed), from the beginning. Stops at
    /// `MAX_FETCH_ITEMS` items, `MAX_FETCH_BYTES` bytes, `MAX_FETCH_PAGES`
    /// pages or after `FETCH_DEADLINE`: see `last_fetch_truncated`.
    pub async fn fetch(&mut self, mailboxes: &[MailboxId]) -> Result<Vec<Vec<u8>>> {
        let mut resume = FetchResume::default();
        self.fetch_resumable(mailboxes, &mut resume, MAX_FETCH_BYTES)
            .await
    }

    /// Like `fetch`, but resumes each slice of mailboxes from `resume`
    /// (see `FetchResume`) and stops at `max_bytes` bytes (at least one
    /// page is taken). On output, `resume` gives where to resume; an error
    /// leaves it at the last page taken.
    pub async fn fetch_resumable(
        &mut self,
        mailboxes: &[MailboxId],
        resume: &mut FetchResume,
        max_bytes: usize,
    ) -> Result<Vec<Vec<u8>>> {
        self.stop = FetchStop::Complete;
        let per = usize::from(self.limits.max_mailboxes_per_fetch).min(MAX_MAILBOXES);
        let chunks = resume.chunks(mailboxes, per.max(1));
        let mut out = Vec::new();
        let mut bytes = 0usize;
        // Items served in the pages taken (expired ones included) and
        // whether one page was: the first is always taken.
        let mut served = 0usize;
        let mut taken = false;
        let mut pages = 0usize;
        // Throughput of the last page that measured it (bytes per second).
        let mut rate: Option<f64> = None;
        // A continued page came far below the size asked, or without an
        // item that fitted in it.
        let mut paced = false;
        // Continued pages cut before an item that fitted (`cut_early`): one
        // may come from an honest node (the item that ended the page deleted
        // in between, by an ack), two make the call paced.
        let mut cut_early_pages = 0u32;
        // Ids taken in this call: the node serves each packet once.
        let mut seen_ids: std::collections::HashSet<barking_packet::PacketId> =
            std::collections::HashSet::new();
        let node_cap = |paced: bool, client: FetchStop| {
            if paced { FetchStop::Paced } else { client }
        };
        let deadline = tokio::time::Instant::now() + self.fetch_deadline;
        for chunk in &chunks {
            let mut cursor: Option<u64> = resume.start(chunk);
            // Last continued page taken in this chunk: (size asked, items,
            // bytes).
            let mut continued: Option<(u32, usize, usize)> = None;
            loop {
                if pages >= MAX_FETCH_PAGES {
                    // Reached through the node's continuations: its doing.
                    self.stop = FetchStop::Paced;
                    return Ok(out);
                }
                if tokio::time::Instant::now() >= deadline {
                    self.stop = node_cap(paced, FetchStop::Deadline);
                    return Ok(out);
                }
                pages += 1;
                let sent = tokio::time::Instant::now();
                let size = page_for(
                    self.learn.page,
                    deadline.saturating_duration_since(sent),
                    rate,
                );
                let req = Request::Fetch {
                    mailboxes: chunk.to_vec(),
                    cursor,
                    max_bytes: FETCH_PAGE_SIZES[size],
                };
                let page = request_within(&self.conn, &req, page_timeout(FETCH_PAGE_SIZES[size]));
                let resp = match tokio::time::timeout_at(deadline, page).await {
                    Err(_) => {
                        self.stop = node_cap(paced, FetchStop::Deadline);
                        return Ok(out);
                    }
                    // Stream cut off or too slow: same cursor, smaller page,
                    // kept for the next pages and calls (carried to later
                    // sessions only as `PageLearn::shrink` allows).
                    Ok(Err(e @ (ClientError::Frame(_) | ClientError::Timeout)))
                        if size + 1 < FETCH_PAGE_SIZES.len() =>
                    {
                        // A failure after a third of the page's timeout or
                        // more says as much of the link as a timeout (the
                        // node's write deadline cuts a slow page first); a
                        // fast one, nothing.
                        let slow = matches!(e, ClientError::Timeout)
                            || sent.elapsed()
                                >= page_timeout(FETCH_PAGE_SIZES[size]) / SLOW_FAILURE_DIVISOR;
                        self.learn.shrink(size, slow);
                        rate = None;
                        continue;
                    }
                    // Connection lost or page given up after pages already
                    // taken: partial pickup, the rest on the next call.
                    Ok(Err(
                        ClientError::Frame(_) | ClientError::Timeout | ClientError::Connection(_),
                    )) if !out.is_empty() => {
                        self.stop = FetchStop::Connection;
                        return Ok(out);
                    }
                    Ok(r) => r?,
                };
                let (mut items, next) = match resp {
                    Response::Items { items, next } => (items, next),
                    // Throughput exhausted after pages already taken: partial
                    // pickup, the rest on the next call.
                    Response::Error(ErrorReason::RateLimited) if !out.is_empty() => {
                        self.stop = FetchStop::RateLimited;
                        return Ok(out);
                    }
                    Response::Error(r) => return Err(ClientError::Refused(r)),
                    _ => return Err(ClientError::Protocol("unexpected response to Fetch")),
                };
                if next.is_some() && items.is_empty() {
                    return Err(ClientError::Protocol("empty page with continuation"));
                }
                if items.len() > MAX_PAGE_ITEMS {
                    return Err(ClientError::Protocol("page beyond the item cap"));
                }
                if let (Some(n), Some(c)) = (next, cursor)
                    && n <= c
                {
                    return Err(ClientError::Protocol("non-increasing pickup cursor"));
                }
                // An item no packet can be, or that is none, is the node's
                // doing: stop here, graded `Paced`, without taking the page
                // (junk would otherwise fill the client caps and hide the
                // loss from the audit).
                // Also a violation: an id seen twice in this call.
                // An expired packet is skipped, not taken, and the page with
                // it is: the pickup goes past it. A page mostly of them
                // counts like junk (`paced`) once the pickup stops at a cap.
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let mut page_ids = Vec::with_capacity(items.len());
                let mut live = Vec::with_capacity(items.len());
                for i in &items {
                    let (id, is_live) = match packet_id(i, chunk, now) {
                        Some(Item::Live(id)) => (id, true),
                        Some(Item::Expired(id)) => (id, false),
                        None => break,
                    };
                    if seen_ids.contains(&id) || page_ids.contains(&id) {
                        break;
                    }
                    page_ids.push(id);
                    live.push(is_live);
                }
                if page_ids.len() != items.len() {
                    self.stop = FetchStop::Paced;
                    return Ok(out);
                }
                seen_ids.extend(page_ids);
                // Every item served counts against the caps, expired or not.
                let page_bytes = items
                    .iter()
                    .map(Vec::len)
                    .fold(0usize, usize::saturating_add);
                let expired = live.iter().filter(|l| !**l).count();
                if expired.saturating_mul(2) > items.len() {
                    paced = true;
                }
                if next.is_some() && underfilled(FETCH_PAGE_SIZES[size], items.len(), page_bytes) {
                    paced = true;
                }
                if let (Some((asked, n, b)), Some(first)) = (continued, items.first())
                    && cut_early(asked, n, b, first.len())
                {
                    cut_early_pages += 1;
                    paced |= cut_early_pages >= 2;
                }
                // A first page is never beyond the item cap (`MAX_PAGE_ITEMS`
                // is far below it).
                let over_items = served.saturating_add(items.len()) > MAX_FETCH_ITEMS;
                let over_bytes = bytes.saturating_add(page_bytes) > max_bytes;
                if taken && (over_items || over_bytes) {
                    // Page left: resume at `cursor` next time.
                    // The item cap is reached through the node's own
                    // continuations, never graded as a client choice; only
                    // the caller's byte budget is.
                    self.stop = if over_items {
                        FetchStop::Paced
                    } else {
                        node_cap(paced, FetchStop::ClientLimit)
                    };
                    return Ok(out);
                }
                // Pages too small to measure more than the round trip
                // leave the estimate as it was.
                if page_bytes >= crate::MIN_PAGE_BYTES as usize / 2 {
                    let took = sent.elapsed().as_secs_f64().max(1e-3);
                    rate = Some(page_bytes as f64 / took);
                    self.learn.rate = rate;
                }
                if next.is_some() {
                    self.learn.page = grown(self.learn.page, size, rate);
                }
                continued = next.map(|_| (FETCH_PAGE_SIZES[size], items.len(), page_bytes));
                bytes += page_bytes;
                served = served.saturating_add(items.len());
                taken = true;
                let mut keep = live.into_iter();
                items.retain(|_| keep.next().unwrap_or(false));
                out.append(&mut items);
                if let Some(n) = next {
                    resume.advance(chunk, n);
                }
                match next {
                    Some(n) => cursor = Some(n),
                    None => break,
                }
            }
        }
        Ok(out)
    }

    /// True if the last pickup stopped at a client cap:
    /// more items are waiting on the node.
    pub fn last_fetch_truncated(&self) -> bool {
        self.stop != FetchStop::Complete
    }

    /// Why the last successful pickup stopped (meaningless after an error).
    pub fn last_fetch_stop(&self) -> FetchStop {
        self.stop
    }

    /// Closes the connection cleanly.
    pub async fn close(self) {
        self.conn.close(0u32.into(), b"fin");
        let _ = timeout(Duration::from_secs(2), self.endpoint.wait_idle()).await;
    }
}

/// Difficulty of the next attempt after a `PowTooWeak`.
fn retry_bits(bits: u8) -> u8 {
    bits.saturating_add(POW_RETRY_STEP).min(pow::MAX_POW_BITS)
}

/// Nonces a proof search tries per step (`solve`): a few milliseconds.
const POW_STEP_TRIES: u64 = 1 << 16;

/// Proof nonce search outside the async loop (pure computation), in steps
/// of `POW_STEP_TRIES` (`pow::search`): dropped by its caller (a sync's
/// deadline), it stops after the step under way, and a later search of the
/// same proof goes on from there.
async fn solve(content: [u8; 32], mailbox: MailboxId, bits: u8) -> Result<u64> {
    loop {
        let step = tokio::task::spawn_blocking(move || {
            pow::search(&content, &mailbox, bits, POW_STEP_TRIES)
        })
        .await
        .map_err(|_| ClientError::Protocol("proof computation interrupted"))?;
        match step {
            pow::Search::Found(nonce) => return Ok(nonce),
            pow::Search::Unfinished => {}
            pow::Search::Impossible => {
                return Err(ClientError::Protocol("required proof of work too strong"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: f64 = 1_048_576.0;

    /// A proof search cut by its caller's deadline keeps what it tried,
    /// and stops computing: the next search goes on from there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn interrupted_solve_keeps_its_progress_and_stops() {
        // Its first valid nonce is past 37 million: far beyond 30 ms.
        let content = [73; 32];
        let mailbox = MailboxId([78; 16]);
        let bits = pow::MAX_POW_BITS;
        let cut =
            tokio::time::timeout(Duration::from_millis(30), solve(content, mailbox, bits)).await;
        assert!(
            cut.is_err(),
            "solved in 30 ms at the highest difficulty: {cut:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        let reached = pow::progress(&content, &mailbox, bits);
        assert!(reached > 0, "nothing kept");
        // Dropped: no work goes on behind the caller's back.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(pow::progress(&content, &mailbox, bits), reached);
    }

    #[test]
    fn min_packet_is_the_smallest_tier() {
        assert_eq!(MIN_PACKET_BYTES, barking_packet::Tier::S.size());
    }

    #[test]
    fn max_expiry_by_version() {
        assert_eq!(max_expiry_secs(2), 90_000);
        assert_eq!(max_expiry_secs(3), 90_000);
        assert_eq!(max_expiry_secs(4), 608_400);
        assert_eq!(max_expiry_secs(5), 608_400);
        assert_eq!(crate::P4_MAX_EXPIRY_SECS, 608_400);
        assert_eq!(crate::P4_LIFETIME_SECS, 604_800);
    }

    #[test]
    fn page_timeouts_grow_with_the_page() {
        let t: Vec<u64> = FETCH_PAGE_SIZES
            .iter()
            .map(|&b| page_timeout(b).as_secs())
            .collect();
        assert_eq!(t, [FETCH_PAGE_TIMEOUT.as_secs(), 36, 24, 21]);
    }

    #[test]
    fn first_page_fits_twice_in_the_time_left() {
        // No measure yet: twice the timeout.
        assert_eq!(page_for(0, Duration::from_secs(140), None), 0);
        assert_eq!(page_for(0, Duration::from_secs(90), None), 1);
        assert_eq!(page_for(0, Duration::from_secs(45), None), 3);
        // Never below the smallest, never above the learned size.
        assert_eq!(page_for(0, Duration::from_secs(1), None), 3);
        assert_eq!(page_for(2, Duration::from_secs(1_000), None), 2);
        // Once measured: twice the expected time.
        assert_eq!(page_for(0, Duration::from_secs(5), Some(MIB)), 0);
        assert_eq!(page_for(0, Duration::from_secs(5), Some(32.0 * 1024.0)), 2);
    }

    #[test]
    fn full_fast_pages_grow_the_size_one_step() {
        // 64 KiB pages at 32 KiB/s: 256 KiB would take 8 s, within half
        // its 36 s timeout.
        assert_eq!(grown(2, 2, Some(32.0 * 1024.0)), 1);
        // 256 KiB pages at 16 KiB/s: 1 MiB would take 64 s.
        assert_eq!(grown(1, 1, Some(16.0 * 1024.0)), 1);
        // A page asked smaller than learned (short time left) proves nothing.
        assert_eq!(grown(1, 3, Some(MIB)), 1);
        assert_eq!(grown(0, 0, Some(MIB)), 0);
        assert_eq!(grown(2, 2, None), 2);
    }

    #[test]
    fn continued_pages_far_below_the_size_are_underfilled() {
        use barking_packet::fragment::MAX_PACKET_LEN;
        let mib = FETCH_PAGE_SIZES[0];
        // An honest node stops when the next item would not fit.
        assert!(!underfilled(mib, 40, (512 << 10) - MAX_PACKET_LEN));
        assert!(underfilled(mib, 40, (512 << 10) - MAX_PACKET_LEN - 1));
        assert!(underfilled(64 << 10, 1, 8));
        // Or at `MAX_PAGE_ITEMS` items, however small.
        assert!(!underfilled(mib, MAX_PAGE_ITEMS, 8 * MAX_PAGE_ITEMS));
        // A 16 KiB page may hold a single item of any size.
        assert!(!underfilled(crate::MIN_PAGE_BYTES, 1, 8));
    }

    #[test]
    fn resets_carry_no_page_below_64_kib() {
        // Resets at every size: the session goes down to 16 KiB, what it
        // carries stops at 64 KiB.
        let mut l = PageLearn::default();
        for size in 0..3 {
            l.shrink(size, false);
        }
        assert_eq!(FETCH_PAGE_SIZES[l.page], crate::MIN_PAGE_BYTES);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], MIN_CARRIED_PAGE_BYTES);
        assert!(!l.confirmed());
        // Even with a low throughput measured afterwards.
        l.rate = Some(1024.0);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], MIN_CARRIED_PAGE_BYTES);
        // Above 64 KiB, a reset is carried as is.
        let mut l = PageLearn::default();
        l.shrink(0, false);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], 256 << 10);
        // A size set by the caller stays carried.
        let mut l = PageLearn::default();
        l.start_from(3);
        l.shrink(3, false);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], crate::MIN_PAGE_BYTES);
    }

    #[test]
    fn only_a_timeout_at_a_measured_low_throughput_carries_16_kib() {
        // A 64 KiB timeout before any measure: 64 KiB carried.
        let mut l = PageLearn::default();
        l.start_from(2);
        l.shrink(2, true);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], MIN_CARRIED_PAGE_BYTES);
        assert!(!l.confirmed());
        // A throughput at which 64 KiB fits twice in its timeout (24 s):
        // the timeout proves nothing about the link.
        l.rate = Some(8.0 * 1024.0);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], MIN_CARRIED_PAGE_BYTES);
        // 4 KiB/s: 64 KiB takes 16 s, twice that is beyond 24 s.
        l.rate = Some(4.0 * 1024.0);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], crate::MIN_PAGE_BYTES);
        assert!(l.confirmed());
        // Timeouts above 64 KiB carry their size and confirm it.
        let mut l = PageLearn::default();
        l.shrink(0, true);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], 256 << 10);
        assert!(l.confirmed());
        // A later reset below it is not confirmed by that timeout.
        l.shrink(1, false);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], MIN_CARRIED_PAGE_BYTES);
        assert!(!l.confirmed());
        // Pages growing back: the larger size is carried.
        l.page = 1;
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], 256 << 10);
        assert!(l.confirmed());
    }

    #[test]
    fn a_kept_session_starts_from_the_smaller_size_and_keeps_its_evidence() {
        // A slow failure at 64 KiB, 4 KiB/s measured: 16 KiB, confirmed.
        let mut l = PageLearn::default();
        l.start_from(2);
        l.shrink(2, true);
        l.rate = Some(4.0 * 1024.0);
        // The caller sets 64 KiB again (its stored size) on the same session.
        l.start_from(2);
        assert_eq!(FETCH_PAGE_SIZES[l.page], crate::MIN_PAGE_BYTES);
        assert_eq!(FETCH_PAGE_SIZES[l.carried()], crate::MIN_PAGE_BYTES);
        assert!(l.confirmed());
        // A larger stored size never makes a fresh session start smaller.
        let mut l = PageLearn::default();
        l.start_from(1);
        assert_eq!(FETCH_PAGE_SIZES[l.page], 256 << 10);
    }

    #[test]
    fn page_cut_before_an_item_that_fitted_is_cut_early() {
        let min = crate::MIN_PAGE_BYTES;
        // One 245-byte item per 16 KiB page: the next one fitted.
        assert!(cut_early(min, 1, 245, 245));
        assert!(cut_early(min, 10, 16_000, 384));
        // The honest node's two reasons to end a page (`rules::fetch`):
        // the next item does not fit, or the item cap.
        assert!(!cut_early(min, 16, 16 * 1024, 1024));
        assert!(!cut_early(min, 15, 15 * 1024 + 245, 1024));
        assert!(!cut_early(min, 1, 245, 16_384));
        assert!(!cut_early(
            1 << 20,
            MAX_PAGE_ITEMS,
            245 * MAX_PAGE_ITEMS,
            245
        ));
        // A single item larger than the page.
        assert!(!cut_early(min, 1, 16_384 + 245, 245));
        // Pages beyond half a response are taken at half a response: a
        // node whose own limit is that low is not blamed.
        assert!(!cut_early(1 << 20, 500, 512 << 10, 1));
    }

    #[test]
    fn set_page_bytes_takes_the_largest_size_not_above() {
        assert_eq!(size_index(u32::MAX), 0);
        assert_eq!(size_index(300 << 10), 1);
        assert_eq!(size_index(64 << 10), 2);
        assert_eq!(size_index(1), 3);
    }
}
