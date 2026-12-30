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
//!   connection closed after `idle_timeout` (60 s, also the QUIC idle
//!   timeout) without a new request nor a stream running (a chunk transfer
//!   runs within its own deadline, `chunk::chunk_deadline`); reading a
//!   request under `request_timeout` (10 s).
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
//!   checked before the database queue; a `PutSlot` whose `seq` is older
//!   than `SLOT_SEQ_MAX_AGE_SECS` is `StaleSeq`, and one more than
//!   `SLOT_SEQ_MAX_LEAD_SECS` ahead `TooFarInFuture`. In the queue
//!   (`put_slot`), cheapest first: a write to a slot held needs a newer
//!   `seq` (`StaleSeq`). Creating a slot needs the node within the slot's
//!   responsibility window when it runs a hash table (`NotResponsible`).
//!   A slot holds the smallest of `SLOT_BUCKETS` when created, and grows
//!   one bucket per `SLOT_GROWTH_SECS` (`SlotTooLarge`; shrinking is free).
//!   Room under `ServerConfig::slot_limits` evicts young slots, or is
//!   `NodeFull` (see `store`). A creation's proof of work is at
//!   `SlotLimits::create_pow_bits` (the fill surcharge of a deposit plus
//!   `SLOT_CREATE_SURCHARGE`), and it needs a creation token of the
//!   caller's address group (`GroupTokens`, `RateLimited`; checked here,
//!   taken once the write is accepted). Last, a creation and the first
//!   write of a slot held in a newer epoch need the slot proof
//!   (`slot::check_proof`, `ServerConfig::slot_proof`): `SlotProofRequired`
//!   without one; one sent takes a check token of the caller's group
//!   (`SlotLimits::proof_checks_per_hour`, `RateLimited`) and is checked
//!   outside the queue and the async loop, at most `PROOF_CHECKS` at a time
//!   (`SlotProofRequired` if wrong), and the write goes through the queue
//!   again. A creation that passed all of it but is too large holds the
//!   slot without data (a reservation, `SlotTooLarge`), so that it can grow
//!   from there. A deletion pays the fill surcharge (`SlotLimits::pow_bits`).
//!   Slots are not replicated between nodes: the client writes to each
//!   responsible node.
//! - **Hash table** (`[dht]`, spec §3.3, §4): the identifier of a caller
//!   presenting a node certificate is read once per connection and passed to
//!   the table requests (`dht`). Without `[dht]`, they receive `Unsupported`
//!   and no table task starts. With it, two background tasks: table
//!   maintenance (`dht::maintain`) and replication between responsible
//!   nodes (`dht::replicate`).
//! - **Attachment chunks** (protocol 7): `PutChunk` and `GetChunk` stream
//!   their bytes past the frame limits and are served by `chunks` before
//!   the response reservation (after the throughput check of their frame);
//!   `DeleteChunks` goes through `handle`. The chunk directory is opened,
//!   and swept, before the node listens. See `chunks`.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use barking_dht::DiversityLimits;
use barking_packet::Tier;
use barking_proto::client::Client;
use barking_proto::client::MIN_PROTOCOL_VERSION;
use barking_proto::frame::{self, FrameError, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
use barking_proto::push::RelayRef;
use barking_proto::slot::ProofParams;
use barking_proto::{
    ErrorReason, Limits, MAX_HOLDINGS_PER_PAGE, MAX_SLOT_PART, NodeId, PROTOCOL_VERSION, PutSlot,
    Request, Response, pow, slot, tls,
};
use ed25519_dalek::SigningKey;
use quinn::{Connection, Endpoint, Incoming, RecvStream, SendStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::chunk_store::ChunkDir;
use crate::chunks::{self, Chunks};
use crate::config::DhtConfig;
use crate::dht::replicate::{self, PassReport};
use crate::dht::{Dht, maintain};
use crate::info::{InfoState, info_loop};
use crate::limits::{
    ChunkLimits, ConnectionSlot, GroupDbJob, GroupTokens, LimitConfig, Limiter, SlotLimits,
};
use crate::moderation::{self, Moderation};
use crate::origin::{HickoryLookup, ipdb_answer, origin_loop};
use crate::relay_lists::{self, RelayLists};
use crate::rules::{self, MAX_MAILBOXES_PER_FETCH, Policy};
use crate::store::{
    MAX_SLOT_SEQ, NodeStore, PURGE_BATCH, PutOutcome, READERS, SLOT_SEQ_MAX_AGE_SECS,
    SLOT_SEQ_MAX_LEAD_SECS, SlotReadRow, SlotUpkeep,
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
/// A bulletin part and its frame.
const BULLETIN_RESPONSE_BYTES: usize = barking_proto::BULLETIN_PART_BYTES + 1024;
/// A relay list file and its frame.
const RELAY_LIST_RESPONSE_BYTES: usize = barking_proto::relay_list::MAX_LIST_BYTES + 1024;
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
pub(crate) const STREAM_REFUSED: u32 = 1;

pub struct ServerConfig {
    /// Already-bound UDP sockets (one per listen address).
    pub sockets: Vec<UdpSocket>,
    /// Identity key of the node.
    pub key: SigningKey,
    pub limits: LimitConfig,
    /// Caps on the durable slots held (protocol 6).
    pub slot_limits: SlotLimits,
    /// Quota and per-group budget of attachment chunks (protocol 7).
    pub chunk_limits: ChunkLimits,
    /// Cost of the slot proof the node requires (`ProofParams::SLOT`;
    /// test networks `LIGHT`, with clients that agree).
    pub slot_proof: ProofParams,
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
    /// The moderation bulletin served to clients (spec §6.5); default: an
    /// empty one trusting the pinned keys. Tests keep a handle to fill it.
    pub moderation: Arc<Moderation>,
    /// `[moderation] bulletin_url`: fetched every 15 minutes; default: none
    /// (tests never fetch).
    pub bulletin_url: Option<String>,
    /// The signed relay lists served to clients; default: none, no signer
    /// trusted. Tests keep a handle to fill it.
    pub relay_lists: Arc<RelayLists>,
    /// `[relay_lists] urls`: each fetched every hour; default: none (tests
    /// never fetch).
    pub relay_list_urls: Vec<String>,
    /// Tests only (feature `test-harness`, never in a production build),
    /// never read from the configuration: answers `Ok` to `Deposit` and
    /// `Store` without keeping anything, as a node that loses messages
    /// would. Default: false.
    #[cfg(feature = "test-harness")]
    pub test_swallow_deposits: bool,
    /// Tests only (feature `test-harness`): where every gate is reached,
    /// in place of its listed host. Default: `None`.
    #[cfg(feature = "test-harness")]
    pub test_gate_addr: Option<SocketAddr>,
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
    /// Tests only (feature `test-harness`): moves the bytes of each chunk
    /// stream at this many bytes per second at most, both ways, on top of
    /// the chunk bucket (the write deadline still applies). Default: `None`.
    #[cfg(feature = "test-harness")]
    pub test_chunk_rate: Option<u64>,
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
    /// Chunk deposits accepted since startup (never drained).
    chunk_puts: AtomicU64,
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
const REASONS: [ErrorReason; 20] = [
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
    ErrorReason::NotAdmitted,
    ErrorReason::UnknownGate,
    ErrorReason::GateUnreachable,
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
        ErrorReason::NotAdmitted => 17,
        ErrorReason::UnknownGate => 18,
        ErrorReason::GateUnreachable => 19,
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

    /// Counts an accepted chunk deposit.
    pub fn chunk_stored(&self) {
        self.chunk_puts.fetch_add(1, Ordering::Relaxed);
    }

    /// Chunk deposits accepted since startup.
    pub fn chunk_puts(&self) -> u64 {
        self.chunk_puts.load(Ordering::Relaxed)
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
            chunk_limits: ChunkLimits::default(),
            slot_proof: ProofParams::SLOT,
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
            moderation: Arc::new(Moderation::new(barking_proto::bulletin::pinned_keys())),
            bulletin_url: None,
            relay_lists: Arc::new(RelayLists::new(Vec::new())),
            relay_list_urls: Vec::new(),
            #[cfg(feature = "test-harness")]
            test_swallow_deposits: false,
            #[cfg(feature = "test-harness")]
            test_gate_addr: None,
            #[cfg(feature = "test-harness")]
            test_response_delay: None,
            #[cfg(feature = "test-harness")]
            test_send_rate: None,
            #[cfg(feature = "test-harness")]
            test_purge_interval: None,
            #[cfg(feature = "test-harness")]
            test_close_after_fetches: None,
            #[cfg(feature = "test-harness")]
            test_chunk_rate: None,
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
    slot_creations: Arc<GroupTokens>,
    /// Slot proof checks left per address group
    /// (`SlotLimits::proof_checks_per_hour`).
    proof_checks: GroupTokens,
    /// Slot proofs checked at a time (`PROOF_CHECKS`): each holds
    /// `ProofParams::mem_kib` of memory.
    proof_gate: Semaphore,
    slot_proof: ProofParams,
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
    /// Attachment chunks (protocol 7).
    pub(crate) chunks: Chunks,
    /// The moderation bulletin (protocol 8).
    pub(crate) moderation: Arc<Moderation>,
    /// The signed relay lists (protocol 10).
    relay_lists: Arc<RelayLists>,
    /// This node's certificate, presented to a gate (`Request::Issue`).
    gate_identity: tls::NodeIdentity,
    /// Tests only: see `ServerConfig::test_gate_addr`.
    #[cfg(feature = "test-harness")]
    test_gate_addr: Option<SocketAddr>,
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
    pub(crate) fn write_deadline(&self, len: usize) -> Duration {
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
        self.with_store_then(wait, group, f, |_| {}).await
    }

    /// `with_store`, then `after` on the result once committed, on the
    /// writer thread and in commit order (`Writer::run_then`): the file
    /// operations of the chunks.
    pub(crate) async fn with_store_then<T: Send + 'static>(
        self: &Arc<Self>,
        wait: bool,
        group: Option<&ConnectionSlot>,
        f: impl FnOnce(&mut NodeStore, &Policy) -> Result<T> + Send + 'static,
        after: impl FnOnce(&T) + Send + 'static,
    ) -> Stored<T> {
        let Some(slots) = self.db_slots(wait, group).await else {
            return Stored::Busy;
        };
        // The slots are returned when the result is handed back, after the
        // commit, even if the request was abandoned in the meantime.
        match self.writer.run_then(f, after, slots).await {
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

    // The chunk files beside the database, swept of what a crash left
    // before the node listens; none for a database in memory.
    let chunk_dir = match store.file_path() {
        Some(db) => Some(ChunkDir::open(&chunks::data_dir_of(&db), &store)?),
        None => None,
    };
    // The last bulletin and relay lists saved beside the database, loaded
    // before the first fetch (issue #165); none for a database in memory.
    if let Some(db) = store.file_path() {
        let dir = chunks::data_dir_of(&db);
        config.moderation.keep_in(&dir, moderation::unix_now());
        config.relay_lists.keep_in(&dir, moderation::unix_now());
    }
    if chunk_dir.is_none() && config.chunk_limits.max_bytes > 0 {
        tracing::warn!("database in memory: attachment chunks disabled");
    }
    #[cfg(feature = "test-harness")]
    let chunk_rate = config.test_chunk_rate;
    #[cfg(not(feature = "test-harness"))]
    let chunk_rate = None;
    let chunks = Chunks::new(
        chunk_dir,
        config.chunk_limits,
        NodeId::from_public_key(&config.key.verifying_key()),
        &config.key.to_bytes(),
        chunk_rate,
    );

    let mut qcfg = tls::quinn_server_config(&config.key);
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(config.max_streams.into())
        .max_concurrent_uni_streams(0u32.into())
        // No datagram is ever used: none is advertised, none is buffered.
        .datagram_receive_buffer_size(None)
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
            chunks.enabled(),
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
            QuicWakeTransport::new(
                config.wake_allow_private,
                tls::NodeIdentity::new(&config.key),
            ),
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
        slot_creations: Arc::new(GroupTokens::per_day(config.slot_limits.creations_per_day)),
        proof_checks: GroupTokens::per_hour(config.slot_limits.proof_checks_per_hour),
        proof_gate: Semaphore::new(PROOF_CHECKS),
        slot_proof: config.slot_proof,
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
        chunks,
        moderation: Arc::clone(&config.moderation),
        relay_lists: Arc::clone(&config.relay_lists),
        gate_identity: tls::NodeIdentity::new(&config.key),
        #[cfg(feature = "test-harness")]
        test_gate_addr: config.test_gate_addr,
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
    if let Some(url) = config.bulletin_url.clone() {
        tasks.spawn(moderation::refresh_loop(
            Arc::clone(&config.moderation),
            url,
            stop_rx.clone(),
        ));
    }
    for url in config.relay_list_urls.clone() {
        tasks.spawn(relay_lists::refresh_loop(
            Arc::clone(&config.relay_lists),
            url,
            stop_rx.clone(),
        ));
    }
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
                QuicWakeTransport::new(
                    config.wake_allow_private,
                    tls::NodeIdentity::new(&config.key),
                ),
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
                    ipdb_answer,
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
/// `PURGE_BATCH`: deposits run between two batches. Then the expired
/// attachment chunks and their files (`chunks::purge`).
async fn purge_all(shared: &Arc<Shared>) {
    purge_rows(shared).await;
    chunks::purge(shared).await;
}

async fn purge_rows(shared: &Arc<Shared>) {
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
        // Idle only without a stream running: a slow chunk transfer, within
        // its own deadline, keeps the connection; the timer starts again
        // once the last stream ends.
        let busy = !streams.is_empty();
        let next = tokio::select! {
            r = conn.accept_bi() => Ok(r),
            () = tokio::time::sleep(shared.idle_timeout), if !busy => Err(()),
            Some(_) = streams.join_next(), if busy => continue,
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
pub(crate) async fn respond(send: &mut SendStream, bytes: &[u8], limit: Duration) -> bool {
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

pub(crate) fn encode(resp: &Response) -> Vec<u8> {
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
                            max_chunk_bytes: shared.chunks.max_chunk_bytes(),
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

    // Chunk transfers carry their bytes on this stream: served apart,
    // without a response reservation.
    let req = match req {
        Ok(req @ (Request::PutChunk { .. } | Request::GetChunk { .. })) => {
            chunks::serve(req, send, recv, &shared, &state.slot, state.remote.ip()).await;
            return;
        }
        other => other,
    };

    // Response reservation taken before any work; cap reached: refusal.
    let reserve = match &req {
        Ok(Request::Fetch { max_bytes, .. }) => fetch_reserve(*max_bytes),
        // Without a table, these requests receive `Unsupported`: small reservation.
        Ok(Request::FindNode { .. }) if shared.dht.is_some() => NODES_RESPONSE_BYTES,
        Ok(Request::FindValue { .. }) if shared.dht.is_some() => HOLDINGS_RESPONSE_BYTES,
        Ok(Request::GetSlot { .. }) => SLOT_RESPONSE_BYTES,
        Ok(Request::Bulletin { .. }) => BULLETIN_RESPONSE_BYTES,
        Ok(Request::RelayList { .. }) => RELAY_LIST_RESPONSE_BYTES,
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
        Request::Deposit {
            packet,
            pow,
            admission,
        } => {
            // Shape, expiry, proof at the base difficulty, then admission
            // (spec §8.4), are checked before taking a slot in the database
            // queue.
            let now = unix_now();
            if let Err(r) = rules::precheck(&shared.policy, &packet, pow, now) {
                return Stored::Done(Response::Error(r));
            }
            let rule = shared.moderation.rule(now);
            if let Err(r) = rules::admit(&rule, &packet, admission.as_ref(), now, false) {
                return Stored::Done(Response::Error(r));
            }
            // Under an open rule a proof is not checked, so not kept: a copy
            // carries only proofs that were verified.
            let admission = match rule {
                moderation::Rule::Closed(_) => admission,
                moderation::Rule::Open => None,
            };
            match shared
                .with_store(false, Some(group), move |s, p| {
                    rules::deposit(s, p, &packet, pow, admission.as_ref(), unix_now())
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
                proved: None,
            };
            put_slot_checked(shared, group, ctx, req, content).await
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
        Request::DeleteChunks {
            delete_key,
            at,
            sig,
            pow,
        } => chunks::delete(shared, group, delete_key, at, sig, pow).await,
        // Served by `chunks::serve` before `handle` (`serve_stream`).
        Request::PutChunk { .. } | Request::GetChunk { .. } => {
            Stored::Done(Response::Error(ErrorReason::Malformed))
        }
        // From memory, through the same limiters as any request; not logged.
        Request::Info { relay } => Stored::Done(Response::Info(shared.info.snapshot(relay))),
        Request::Bulletin { have, part } => {
            Stored::Done(Response::Bulletin(shared.moderation.answer(have, part)))
        }
        Request::RelayList { signer, have } => Stored::Done(Response::RelayList(
            shared.relay_lists.answer(signer, have, unix_now()),
        )),
        // Relayed to a listed gate, behind the base work; nothing logged
        // (spec §8.3, §8.7).
        Request::Issue { gate, sealed, pow } => {
            Stored::Done(match issue(shared, gate, sealed, pow).await {
                Ok(sealed) => Response::Issued { sealed },
                Err(r) => Response::Error(r),
            })
        }
        // Asked of a gate, not of a node.
        Request::GateKeys => Stored::Done(Response::Error(ErrorReason::Unsupported)),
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

/// Time to reach a gate and get its answer.
pub const GATE_TIMEOUT: Duration = Duration::from_secs(15);

/// Relays a sealed issuance request to `gate` if the held bulletin lists
/// it (spec §8.3): the base work over the request first, then one
/// connection with this node's certificate. The answer stays sealed.
async fn issue(
    shared: &Arc<Shared>,
    gate: NodeId,
    sealed: Vec<u8>,
    pow: u64,
) -> core::result::Result<Vec<u8>, ErrorReason> {
    if sealed.is_empty() || sealed.len() > barking_proto::MAX_ISSUE_SEALED {
        return Err(ErrorReason::Malformed);
    }
    let (content, mailbox) = barking_proto::admission::issue_pow_target(&gate, &sealed);
    if !barking_proto::pow::check(&content, &mailbox, pow, shared.policy.pow_bits) {
        return Err(ErrorReason::PowTooWeak);
    }
    let section = shared.moderation.admission();
    let Some(listed) = section.gate(&gate) else {
        return Err(ErrorReason::UnknownGate);
    };
    let addrs = gate_addresses(shared, &listed.host, listed.port).await;
    let ask = async {
        for addr in addrs {
            let Ok(session) = Client::connect_as(addr, gate, &shared.gate_identity).await else {
                continue;
            };
            let req = Request::Issue {
                gate,
                sealed: sealed.clone(),
                pow: 0,
            };
            return match session.request(&req).await {
                Ok(Response::Issued { sealed }) => Ok(sealed),
                _ => Err(ErrorReason::GateUnreachable),
            };
        }
        Err(ErrorReason::GateUnreachable)
    };
    timeout(GATE_TIMEOUT, ask)
        .await
        .unwrap_or(Err(ErrorReason::GateUnreachable))
}

/// The addresses of a gate: its listed host resolved, or the test override.
async fn gate_addresses(shared: &Shared, host: &str, port: u16) -> Vec<SocketAddr> {
    #[cfg(feature = "test-harness")]
    if let Some(addr) = shared.test_gate_addr {
        return vec![addr];
    }
    let _ = shared;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    match tokio::net::lookup_host((host, port)).await {
        Ok(found) => found.collect(),
        Err(_) => Vec::new(),
    }
}

/// Slot proofs checked at once at most (`Shared::proof_gate`).
const PROOF_CHECKS: usize = 2;

/// Runs a checked slot write through the database queue (`put_slot`). When
/// it asks for the slot proof the write carries, takes a check token of the
/// caller's group (`RateLimited` without one), checks the proof outside the
/// queue (`slot_proof_valid`; `SlotProofRequired` if wrong), and runs the
/// write again with the epoch proved.
async fn put_slot_checked(
    shared: &Arc<Shared>,
    group: &ConnectionSlot,
    mut ctx: SlotPutContext,
    req: PutSlot,
    content: [u8; 32],
) -> Stored<Response> {
    let req = Arc::new(req);
    loop {
        let (ctx_job, req_job) = (ctx.clone(), Arc::clone(&req));
        let step = shared
            .with_store(false, Some(group), move |s, _| {
                put_slot(s, &ctx_job, &req_job, &content, unix_now())
            })
            .await;
        let epoch = match step {
            Stored::Done(SlotStep::Done(r)) => {
                return Stored::Done(match r {
                    Ok(()) => Response::Ok,
                    Err(e) => Response::Error(e),
                });
            }
            Stored::Done(SlotStep::Prove(epoch)) if ctx.proved.is_none() => epoch,
            // Proved for another epoch meanwhile: the request is odd.
            Stored::Done(SlotStep::Prove(_)) => {
                return Stored::Done(Response::Error(ErrorReason::SlotProofRequired));
            }
            Stored::Busy => return Stored::Busy,
            Stored::Failed => return Stored::Failed,
        };
        if !shared.proof_checks.try_take(ctx.ip, Instant::now()) {
            return Stored::Done(Response::Error(ErrorReason::RateLimited));
        }
        if !slot_proof_valid(shared, &req, epoch).await {
            return Stored::Done(Response::Error(ErrorReason::SlotProofRequired));
        }
        ctx.proved = Some(epoch);
    }
}

/// True if `req` carries the slot proof of `epoch` at the node's cost: one
/// Argon2id evaluation, outside the async loop, at most `PROOF_CHECKS` at a
/// time.
async fn slot_proof_valid(shared: &Arc<Shared>, req: &PutSlot, epoch: u64) -> bool {
    let Some(nonce) = req.slot_proof else {
        return false;
    };
    let Ok(_permit) = shared.proof_gate.acquire().await else {
        return false;
    };
    let (params, slot_id, owner) = (shared.slot_proof, req.slot, req.owner);
    tokio::task::spawn_blocking(move || slot::check_proof(params, &slot_id, &owner, epoch, nonce))
        .await
        .unwrap_or(false)
}

/// Checks a slot write without the database: `seq` within `MAX_SLOT_SEQ`,
/// no older than `SLOT_SEQ_MAX_AGE_SECS` before `now` (`StaleSeq`: a write
/// kept past its deletion's tombstone cannot come back) and no more than
/// `SLOT_SEQ_MAX_LEAD_SECS` after it (`TooFarInFuture`: the epoch of its
/// slot proof follows the node's clock), the proof of work at the node's
/// base difficulty over the signed bytes, then shape and owner signature
/// (`slot::check_put`). Returns the proof's content, for the check at the
/// full difficulty (`slot_proof_ok`).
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
    if req.seq > now.saturating_add(SLOT_SEQ_MAX_LEAD_SECS) {
        return Err(ErrorReason::TooFarInFuture);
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
#[derive(Clone)]
struct SlotPutContext {
    /// The node's base difficulty.
    base: u8,
    limits: SlotLimits,
    /// The node is within the slot's responsibility window
    /// (`Dht::slot_in_range`; always without `[dht]`).
    in_range: bool,
    /// Creation tokens per address group.
    creations: Arc<GroupTokens>,
    /// The caller's address (in memory only, never logged).
    ip: IpAddr,
    /// The epoch whose slot proof the write carries, checked
    /// (`put_slot_checked`).
    proved: Option<u64>,
}

/// Where `put_slot` left a slot write.
#[derive(Debug, PartialEq, Eq)]
enum SlotStep {
    /// Answered.
    Done(core::result::Result<(), ErrorReason>),
    /// Everything else passed: the slot proof the write carries for this
    /// epoch is to be checked, then the write run again.
    Prove(u64),
}

/// Bytes the seq of a slot write holds with this part: the other parts
/// held of it plus this one.
fn seq_size(held: u64, req: &PutSlot) -> u64 {
    held.saturating_add(req.data.len() as u64)
}

/// Stores a checked slot write, in this order: `StaleSeq` if `seq` is not
/// newer than the stored one. A write to a slot held is an update; any
/// other, or one over a tombstone, a creation, `NotResponsible` outside
/// the slot's window. Then the
/// size: an update beyond the bucket the slot may hold
/// (`SlotState::allowed_bucket`) is `SlotTooLarge`, a creation beyond the
/// smallest bucket goes on as a reservation. Then room, evicting young
/// slots (`NodeStore::slot_room`; `NodeFull`), the proof of work (the base
/// for an update, `SlotLimits::create_pow_bits` for a creation;
/// `PowTooWeak`), a creation token left in the caller's group
/// (`RateLimited`), and the slot proof for a creation or the first write of
/// a newer epoch than the slot's (`SlotProofRequired` without one, `Prove`
/// to check the one sent). Only then is a creation token taken, and the
/// write stored with its evictions and its proved epoch (its seq, once
/// complete, grows the slot); a reservation is stored without data and
/// answered `SlotTooLarge`.
fn put_slot(
    s: &mut NodeStore,
    ctx: &SlotPutContext,
    req: &PutSlot,
    content: &[u8; 32],
    now: u64,
) -> Result<SlotStep> {
    let refuse = |r| Ok(SlotStep::Done(Err(r)));
    if s.slot_seq(&req.slot)?.is_some_and(|q| req.seq <= q) {
        return refuse(ErrorReason::StaleSeq);
    }
    let state = s.slot_state(&req.slot)?;
    // A write over a tombstone pays as a creation: otherwise a slot created
    // then deleted would come back a week later established, past every
    // draw, at the base difficulty and without a token.
    let creation = state.is_none_or(|st| st.tombstone);
    if creation && !ctx.in_range {
        return refuse(ErrorReason::NotResponsible);
    }
    let held = s.slot_seq_bytes(&req.slot, req.seq, req.part)?;
    let needed = slot::bucket_index(seq_size(held, req));
    // A tombstone's bucket restarted at its deletion (`delete_slot`).
    let allowed = state.map_or(0, |st| st.allowed_bucket(now));
    let fits = needed <= allowed;
    if !fits && !creation {
        return refuse(ErrorReason::SlotTooLarge);
    }
    let len = if fits { req.data.len() } else { 0 };
    let limits = &ctx.limits;
    let Some(evict) = s.slot_room(
        &req.slot,
        req.seq,
        req.part,
        len,
        state.as_ref(),
        limits,
        now,
    )?
    else {
        return refuse(ErrorReason::NodeFull);
    };
    let bits = if creation {
        limits.create_pow_bits(ctx.base, s.slot_count()?, s.slot_bytes()?)
    } else {
        ctx.base
    };
    if !slot_proof_ok(&req.slot, content, req.pow, bits) {
        return refuse(ErrorReason::PowTooWeak);
    }
    if creation && !ctx.creations.available(ctx.ip, Instant::now()) {
        return refuse(ErrorReason::RateLimited);
    }
    let epoch = slot::proof_epoch(req.seq);
    let needs_proof = creation || state.is_some_and(|st| st.proven_epoch < epoch);
    if needs_proof && ctx.proved != Some(epoch) {
        return Ok(match req.slot_proof {
            Some(_) => SlotStep::Prove(epoch),
            None => SlotStep::Done(Err(ErrorReason::SlotProofRequired)),
        });
    }
    if creation && !ctx.creations.try_take(ctx.ip, Instant::now()) {
        return refuse(ErrorReason::RateLimited);
    }
    let upkeep = SlotUpkeep {
        evict,
        proven_epoch: needs_proof.then_some(epoch),
    };
    if !fits {
        s.reserve_slot(&req.slot, &upkeep, now)?;
        return refuse(ErrorReason::SlotTooLarge);
    }
    let outcome = s.put_slot_part(
        &req.slot, &req.owner, req.seq, req.part, req.parts, &req.data, &req.sig, now, &upkeep,
    )?;
    Ok(SlotStep::Done(match outcome {
        PutOutcome::Stale => Err(ErrorReason::StaleSeq),
        PutOutcome::Pending | PutOutcome::Complete => Ok(()),
    }))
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

    use crate::store::{SLOT_GROWTH_SECS, SLOT_YOUNG_SECS};

    const NOW: u64 = 1_900_000_000;
    const BASE: u8 = 4;
    /// A creation's difficulty on a node far from its caps.
    const CREATE: u8 = BASE + crate::limits::SLOT_CREATE_SURCHARGE;

    /// A write of part `part` of `parts` of `seq` to `slot`, `len` bytes,
    /// its proof's content and a nonce meeting `bits`, carrying a slot
    /// proof (`put_slot` only asks for it to be checked).
    fn slot_write_of(
        slot: [u8; 32],
        seq: u64,
        (part, parts, len): (u16, u16, usize),
        bits: u8,
    ) -> (PutSlot, [u8; 32]) {
        let data = vec![b'x'; len];
        let signed = slot::put_signed_bytes(&slot, seq, part, parts, &data);
        let req = PutSlot {
            slot,
            owner: [1; 32],
            seq,
            part,
            parts,
            data,
            sig: [2; 64],
            pow: slot::solve_pow(&slot, &signed, bits).unwrap(),
            slot_proof: Some(0),
        };
        (req, slot::pow_content(&signed))
    }

    /// A one-byte write of part 0 of 1 (the signature is checked before
    /// `put_slot`).
    fn slot_write(slot: [u8; 32], seq: u64, bits: u8) -> (PutSlot, [u8; 32]) {
        slot_write_of(slot, seq, (0, 1, 1), bits)
    }

    fn context(limits: SlotLimits, creations: u32) -> SlotPutContext {
        SlotPutContext {
            base: BASE,
            limits,
            in_range: true,
            creations: Arc::new(GroupTokens::per_day(creations)),
            ip: "192.0.2.1".parse().unwrap(),
            proved: None,
        }
    }

    /// `put_slot` as `put_slot_checked` runs it, the slot proof taken as
    /// valid: once more with the epoch proved when it asks.
    fn put_proved(
        s: &mut NodeStore,
        ctx: &SlotPutContext,
        (req, content): &(PutSlot, [u8; 32]),
        now: u64,
    ) -> core::result::Result<(), ErrorReason> {
        match put_slot(s, ctx, req, content, now).unwrap() {
            SlotStep::Done(r) => r,
            SlotStep::Prove(epoch) => {
                let proved = SlotPutContext {
                    proved: Some(epoch),
                    ..ctx.clone()
                };
                match put_slot(s, &proved, req, content, now).unwrap() {
                    SlotStep::Done(r) => r,
                    SlotStep::Prove(_) => panic!("asked twice"),
                }
            }
        }
    }

    /// E1 (a): with a hash table, a node out of the slot's window refuses
    /// to create it, but a slot it holds still takes its owner's updates
    /// and deletion.
    #[test]
    fn slot_creation_needs_the_slot_in_range() {
        let mut ctx = context(SlotLimits::default(), 8);
        ctx.in_range = false;
        let now = NOW;
        let mut s = NodeStore::open_in_memory().unwrap();
        let w = slot_write([7; 32], now, CREATE);
        assert_eq!(
            put_proved(&mut s, &ctx, &w, now),
            Err(ErrorReason::NotResponsible)
        );
        assert!(!s.slot_held(&[7; 32]).unwrap());
        // Created while in range; updated at the base once out of it.
        ctx.in_range = true;
        assert_eq!(put_proved(&mut s, &ctx, &w, now), Ok(()));
        ctx.in_range = false;
        let w = slot_write([7; 32], now + 1, BASE);
        assert_eq!(put_proved(&mut s, &ctx, &w, now), Ok(()));
        assert_eq!(s.slot_seq(&[7; 32]).unwrap(), Some(now + 1));
        // Its deletion too: `DeleteSlot` has no range check, so an erase
        // reaches every node of the last write.
        let del = slot::pow_content(&slot::delete_signed_bytes(&[7; 32], now + 1));
        let nonce = slot::solve_pow(
            &[7; 32],
            &slot::delete_signed_bytes(&[7; 32], now + 1),
            BASE,
        )
        .unwrap();
        assert_eq!(
            delete_slot(
                &mut s,
                &ctx.limits,
                (BASE, &del, nonce),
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

    /// E1, measure 1: the slot proof is asked of a creation and of the
    /// first write of a newer epoch, not of the other writes of an epoch
    /// proved; a refusal for a missing proof takes no creation token, and
    /// the cheaper refusals come first.
    #[test]
    fn slot_proof_is_asked_of_creations_and_new_epochs() {
        let ctx = context(SlotLimits::default(), 1);
        let mut s = NodeStore::open_in_memory().unwrap();
        let epoch = slot::proof_epoch(NOW);
        let (mut bare, content) = slot_write([7; 32], NOW, CREATE);
        bare.slot_proof = None;
        assert_eq!(
            put_slot(&mut s, &ctx, &bare, &content, NOW).unwrap(),
            SlotStep::Done(Err(ErrorReason::SlotProofRequired))
        );
        assert!(!s.slot_held(&[7; 32]).unwrap());
        // With a proof: checked last, then stored with its epoch, and the
        // only creation token is still there for it.
        let w = slot_write([7; 32], NOW, CREATE);
        assert_eq!(
            put_slot(&mut s, &ctx, &w.0, &w.1, NOW).unwrap(),
            SlotStep::Prove(epoch)
        );
        assert!(!s.slot_held(&[7; 32]).unwrap());
        assert_eq!(put_proved(&mut s, &ctx, &w, NOW), Ok(()));
        assert_eq!(s.slot_state(&[7; 32]).unwrap().unwrap().proven_epoch, epoch);
        // The same epoch: no proof.
        let (mut same, content) = slot_write([7; 32], NOW + 1, BASE);
        same.slot_proof = None;
        assert_eq!(
            put_slot(&mut s, &ctx, &same, &content, NOW).unwrap(),
            SlotStep::Done(Ok(()))
        );
        // The next epoch: the proof again, once.
        let next = (epoch + 1) << slot::SLOT_EPOCH_SHIFT;
        let (mut bare, content) = slot_write([7; 32], next, BASE);
        bare.slot_proof = None;
        assert_eq!(
            put_slot(&mut s, &ctx, &bare, &content, next).unwrap(),
            SlotStep::Done(Err(ErrorReason::SlotProofRequired))
        );
        let w = slot_write([7; 32], next, BASE);
        assert_eq!(
            put_slot(&mut s, &ctx, &w.0, &w.1, next).unwrap(),
            SlotStep::Prove(epoch + 1)
        );
        // A proof of another epoch does not do.
        let other = SlotPutContext {
            proved: Some(epoch),
            ..ctx.clone()
        };
        assert_eq!(
            put_slot(&mut s, &other, &w.0, &w.1, next).unwrap(),
            SlotStep::Prove(epoch + 1)
        );
        assert_eq!(put_proved(&mut s, &ctx, &w, next), Ok(()));
        let (mut after, content) = slot_write([7; 32], next + 1, BASE);
        after.slot_proof = None;
        assert_eq!(
            put_slot(&mut s, &ctx, &after, &content, next).unwrap(),
            SlotStep::Done(Ok(()))
        );
        // The group spent its creation: refused before any proof is asked.
        let (mut bare, content) = slot_write([8; 32], next, CREATE);
        bare.slot_proof = None;
        assert_eq!(
            put_slot(&mut s, &ctx, &bare, &content, next).unwrap(),
            SlotStep::Done(Err(ErrorReason::RateLimited))
        );
        // A creation's proof of work too short: refused before as well.
        let (mut weak, content) = slot_write([8; 32], next, BASE);
        weak.pow = (0..)
            .find(|n| {
                slot::check_pow(
                    &weak.slot,
                    &slot::put_signed_bytes(&weak.slot, next, 0, 1, &weak.data),
                    *n,
                    BASE,
                ) && !slot_proof_ok(&weak.slot, &content, *n, CREATE)
            })
            .unwrap();
        assert_eq!(
            put_slot(&mut s, &ctx, &weak, &content, next).unwrap(),
            SlotStep::Done(Err(ErrorReason::PowTooWeak))
        );
    }

    /// E1: a write over a tombstone pays as a creation (creation proof of
    /// work, token, slot proof) and starts the slot anew, young: deleting
    /// a slot cannot park it out of the draws until it is established.
    #[test]
    fn a_write_over_a_tombstone_is_a_creation() {
        let ctx = context(SlotLimits::default(), 1);
        let mut s = NodeStore::open_in_memory().unwrap();
        let slot = [7u8; 32];
        assert_eq!(
            put_proved(&mut s, &ctx, &slot_write(slot, NOW, CREATE), NOW),
            Ok(())
        );
        let del = slot::delete_signed_bytes(&slot, NOW);
        let nonce = slot::solve_pow(&slot, &del, BASE).unwrap();
        let limits = SlotLimits::default();
        let content = slot::pow_content(&del);
        let deletion = (&slot, &[1; 32], NOW, &[2; 64]);
        assert_eq!(
            delete_slot(&mut s, &limits, (BASE, &content, nonce), deletion, NOW).unwrap(),
            Ok(())
        );
        assert_eq!(s.slot_count().unwrap(), 0);
        // A week on, in the same epoch: the base difficulty is not enough.
        let t = NOW + SLOT_YOUNG_SECS;
        let cheap = slot_write(slot, NOW + 1, BASE);
        let weak = !slot_proof_ok(&slot, &cheap.1, cheap.0.pow, CREATE);
        if weak {
            assert_eq!(
                put_proved(&mut s, &ctx, &cheap, t),
                Err(ErrorReason::PowTooWeak)
            );
        }
        // The group's only token went to the first creation.
        let w = slot_write(slot, NOW + 1, CREATE);
        assert_eq!(
            put_proved(&mut s, &ctx, &w, t),
            Err(ErrorReason::RateLimited)
        );
        // With a token: the slot proof is asked again, though proved.
        let ctx = context(SlotLimits::default(), 1);
        assert_eq!(
            put_slot(&mut s, &ctx, &w.0, &w.1, t).unwrap(),
            SlotStep::Prove(slot::proof_epoch(NOW + 1))
        );
        assert_eq!(put_proved(&mut s, &ctx, &w, t), Ok(()));
        let st = s.slot_state(&slot).unwrap().unwrap();
        assert!(st.young(t) && !st.tombstone);
        assert_eq!((st.created_at, st.bucket), (t, 0));
        assert_eq!(s.young_slots(t).unwrap(), (1, 1));
        assert_eq!(s.slot_count().unwrap(), 1);
    }

    /// E1, measure 3: a new slot holds the smallest bucket; a creation
    /// beyond it holds the slot without data; a slot grows one bucket per
    /// day (days unused add up), and shrinks freely. A part of the core's
    /// writes is 48 KiB, beyond the smallest bucket: a larger first write
    /// is refused at its first part.
    #[test]
    fn slots_grow_one_bucket_a_day() {
        const PART: usize = MAX_SLOT_PART;
        let ctx = context(SlotLimits::default(), 8);
        let mut s = NodeStore::open_in_memory().unwrap();
        let slot = [7u8; 32];
        let day = SLOT_GROWTH_SECS;
        // A 64 KiB first write (two parts): refused from its first part,
        // the slot held without data.
        let w = slot_write_of(slot, NOW, (0, 2, PART), CREATE);
        assert_eq!(
            put_proved(&mut s, &ctx, &w, NOW),
            Err(ErrorReason::SlotTooLarge)
        );
        assert!(s.slot_held(&slot).unwrap());
        assert_eq!(s.slot_read(&slot, 0).unwrap(), None);
        assert_eq!((s.slot_count().unwrap(), s.slot_bytes().unwrap()), (1, 0));
        // The same day: refused again, without asking the proof again (the
        // epoch is proved) nor a creation token; 16 KiB fits.
        let (mut again, content) = slot_write_of(slot, NOW + 1, (0, 2, PART), BASE);
        again.slot_proof = None;
        assert_eq!(
            put_slot(&mut s, &ctx, &again, &content, NOW + 60).unwrap(),
            SlotStep::Done(Err(ErrorReason::SlotTooLarge))
        );
        let small = slot_write_of(slot, NOW + 2, (0, 1, 16 << 10), BASE);
        assert_eq!(put_proved(&mut s, &ctx, &small, NOW + 60), Ok(()));
        // A day on: 64 KiB, part by part.
        let t = NOW + day;
        for part in 0..2 {
            let len = if part == 0 { PART } else { (64 << 10) - PART };
            let w = slot_write_of(slot, NOW + 3, (part, 2, len), BASE);
            assert_eq!(put_proved(&mut s, &ctx, &w, t), Ok(()), "part {part}");
        }
        assert_eq!(s.slot_state(&slot).unwrap().unwrap().bucket, 1);
        // 256 KiB the same day: refused at the part that passes 64 KiB;
        // a shrink back to 16 KiB is free.
        let big = slot_write_of(slot, NOW + 4, (0, 6, PART), BASE);
        assert_eq!(put_proved(&mut s, &ctx, &big, t), Ok(()));
        let big = slot_write_of(slot, NOW + 4, (1, 6, PART), BASE);
        assert_eq!(
            put_proved(&mut s, &ctx, &big, t),
            Err(ErrorReason::SlotTooLarge)
        );
        let small = slot_write_of(slot, NOW + 5, (0, 1, 100), BASE);
        assert_eq!(put_proved(&mut s, &ctx, &small, t + 1), Ok(()));
        assert_eq!(s.slot_state(&slot).unwrap().unwrap().bucket, 1);
        // Two days on, two steps: 1 MiB at once.
        let t = t + 2 * day;
        for part in 0..22u16 {
            let len = if part < 21 {
                PART
            } else {
                (1 << 20) - 21 * PART
            };
            let huge = slot_write_of(slot, NOW + 6, (part, 22, len), BASE);
            assert_eq!(put_proved(&mut s, &ctx, &huge, t), Ok(()), "part {part}");
        }
        assert_eq!(s.slot_seq(&slot).unwrap(), Some(NOW + 6));
        assert_eq!(s.slot_state(&slot).unwrap().unwrap().bucket, 3);
    }

    /// E1, measure 2: a creation evicts a young slot rather than being
    /// refused, never an established one; with only established slots
    /// held at the caps, a creation is `NodeFull`.
    #[test]
    fn creations_evict_young_slots_until_the_established_fill_the_caps() {
        let limits = SlotLimits {
            max_slots: 3,
            young_percent: 34,
            ..SlotLimits::default()
        };
        assert_eq!(limits.young_max_slots(), 1);
        let ctx = context(limits, 100);
        let mut s = NodeStore::open_in_memory().unwrap();
        let create = |s: &mut NodeStore, n: u8, now: u64| {
            put_proved(s, &ctx, &slot_write([n; 32], now, CREATE + 1), now)
        };
        let week = SLOT_YOUNG_SECS;
        assert_eq!(create(&mut s, 1, NOW), Ok(()));
        // A week on, 1 is established; 2 is young, 3 evicts it.
        assert_eq!(create(&mut s, 2, NOW + week), Ok(()));
        assert_eq!(create(&mut s, 3, NOW + week), Ok(()));
        assert!(!s.slot_held(&[2; 32]).unwrap());
        assert!(s.slot_held(&[1; 32]).unwrap());
        // Another week: 1 and 3 established, 4 fits, 5 evicts 4.
        let t = NOW + 2 * week;
        assert_eq!(create(&mut s, 4, t), Ok(()));
        assert_eq!(create(&mut s, 5, t), Ok(()));
        assert!(!s.slot_held(&[4; 32]).unwrap());
        assert_eq!(s.slot_count().unwrap(), 3);
        // A week later, all three established: a creation is refused, and
        // they are still refreshed.
        let t = NOW + 3 * week;
        assert_eq!(create(&mut s, 6, t), Err(ErrorReason::NodeFull));
        for n in [1, 3, 5] {
            let w = slot_write([n; 32], t, BASE);
            assert_eq!(put_proved(&mut s, &ctx, &w, t), Ok(()), "slot {n}");
        }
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
