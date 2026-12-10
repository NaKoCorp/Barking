//! Anti-abuse limits (spec §5), kept in memory only.
//!
//! - Concurrent connections, by tier: per address (IPv4 /32, IPv6 /64),
//!   per IPv6 /56 and /48, per IPv4 /24, and in total. IPv4 encapsulated in
//!   IPv6 is mapped back to IPv4. Full table: the longest-idle connection
//!   of the most represented /48 (or /24) is evicted, if that group weighs
//!   more than the newcomer's; otherwise refusal.
//! - Per address group (/32 or /64), shared by its connections: token
//!   bucket (requests and bytes, burst ×`burst`, half full at the start),
//!   reserved response bytes, database operations in progress. A group's
//!   state outlives its connections as long as its bucket has not returned
//!   to its starting level: reconnecting does not refill it.
//!
//! - Per authenticated node identifier (`PeerLimiter`, spec §5.2): bucket
//!   of 50 requests/s and 1 MiB/s, burst ×5, full at the start, and a share
//!   of the database queue. Adds to that of the address group.
//! - Per address group (/32 or /64), slot creations and slot proof checks
//!   (`GroupTokens`): `SlotLimits::creations_per_day` and
//!   `SlotLimits::proof_checks_per_hour`, full at the start. A group is kept
//!   there, under a hash of its key salted per process, until its bucket
//!   is full again (a day at most).
//! - Per address group (/32 or /64), attachment chunks (`ChunkLimits`):
//!   chunk bytes deposited per day (`GroupTokens::bytes_per_day`, with
//!   budgets of 4 groups' for each IPv4 /24 and IPv6 /56, 8 for each IPv6
//!   /48), chunk streams open at once (`ConnectionSlot::try_chunk_stream`)
//!   and a chunk byte rate both ways, in a bucket of its own apart from the
//!   message one (`ConnectionSlot::chunk_pace`). The chunk bytes a group
//!   holds at once are capped too (`held_groups`), in the node's database.
//!
//! Addresses live only in these tables, for the duration of the connections
//! (and of the bucket's return to its starting level, a few seconds; a day
//! at most, hashed, after a slot creation); they are neither written, nor
//! logged, nor displayable (the keys do not implement `Debug`). The one
//! exception, the groups the chunks held were deposited from, is written
//! as a keyed hash of the group or prefix only (`held_groups`), never an
//! address, and goes with its chunk.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use barking_proto::NodeId;
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitConfig {
    pub max_connections: u32,
    /// Per IPv4 address (/32) or IPv6 /64 prefix.
    pub max_connections_per_ip: u32,
    pub max_connections_per_ipv6_56: u32,
    pub max_connections_per_ipv6_48: u32,
    pub max_connections_per_ipv4_24: u32,
    pub requests_per_sec: u32,
    pub bytes_per_sec: u64,
    /// Bucket capacity, in seconds of throughput.
    pub burst: u32,
}

impl Default for LimitConfig {
    fn default() -> Self {
        LimitConfig {
            max_connections: 1_000,
            max_connections_per_ip: 8,
            max_connections_per_ipv6_56: 32,
            max_connections_per_ipv6_48: 64,
            max_connections_per_ipv4_24: 32,
            requests_per_sec: 20,
            bytes_per_sec: 1 << 20,
            burst: 5,
        }
    }
}

/// Bits a slot creation (a write to a slot not held yet) pays on top of
/// `SlotLimits::pow_bits`: filling the caps with new slots costs far more
/// than refreshing a slot held.
pub const SLOT_CREATE_SURCHARGE: u8 = 6;

/// Caps on the durable slots a node holds (protocol 6). A write beyond
/// them evicts young slots, and is refused with `NodeFull` when none is
/// left to evict (`NodeStore::slot_room`). Pending parts and reservations
/// count toward them, tombstones do not. `max_slots` limits creations
/// only, and a write to a slot held counts the bytes of the older seqs it
/// replaces as freed: a slot held can always be refreshed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotLimits {
    /// Most slots held, complete, pending or deleted.
    pub max_slots: u64,
    /// Most bytes of slot data held, pending parts included.
    pub max_slot_bytes_total: u64,
    /// Slot creations allowed per address group (IPv4 /32, IPv6 /64) and
    /// per day, as a burst (`GroupTokens`); beyond, `RateLimited`.
    pub creations_per_day: u32,
    /// Share of `max_slots` and of `max_slot_bytes_total` young slots may
    /// take, in percent (`NodeStore::slot_room`).
    pub young_percent: u8,
    /// Slot proofs checked per address group and per hour, as a burst
    /// (`GroupTokens`); beyond, `RateLimited`. Each check is one Argon2id
    /// evaluation (`slot::check_proof`).
    pub proof_checks_per_hour: u32,
}

impl SlotLimits {
    /// Proof-of-work difficulty required of a slot deletion, and the base
    /// of a creation's (`create_pow_bits`):
    /// `min(MAX_POW_BITS, base + fill)`, where `fill` is the fill surcharge
    /// of deposits (`rules::fill_surcharge`: +1 per doubling beyond an
    /// eighth of a cap) taken on the fuller of the two caps, `count` slots
    /// and `bytes` bytes held. A write to a slot held pays `base` only.
    pub fn pow_bits(&self, base: u8, count: u64, bytes: u64) -> u8 {
        let fill = crate::rules::fill_surcharge(count, self.max_slots).max(
            crate::rules::fill_surcharge(bytes, self.max_slot_bytes_total),
        );
        capped_bits(u32::from(base).saturating_add(fill))
    }

    /// Most young slots: `young_percent` of `max_slots`, at least one.
    pub fn young_max_slots(&self) -> u64 {
        share(self.max_slots, self.young_percent).max(1)
    }

    /// Most bytes of young slots: `young_percent` of
    /// `max_slot_bytes_total`.
    pub fn young_max_bytes(&self) -> u64 {
        share(self.max_slot_bytes_total, self.young_percent)
    }

    /// Proof-of-work difficulty required of a slot creation:
    /// `min(MAX_POW_BITS, pow_bits + SLOT_CREATE_SURCHARGE)`.
    pub fn create_pow_bits(&self, base: u8, count: u64, bytes: u64) -> u8 {
        capped_bits(
            u32::from(self.pow_bits(base, count, bytes))
                .saturating_add(u32::from(SLOT_CREATE_SURCHARGE)),
        )
    }
}

/// `percent` of `n`, rounded down.
fn share(n: u64, percent: u8) -> u64 {
    u64::try_from(u128::from(n) * u128::from(percent) / 100).unwrap_or(u64::MAX)
}

/// `bits`, at most `MAX_POW_BITS`.
fn capped_bits(bits: u32) -> u8 {
    let max = barking_proto::pow::MAX_POW_BITS;
    u8::try_from(bits.min(u32::from(max))).unwrap_or(max)
}

impl Default for SlotLimits {
    fn default() -> Self {
        SlotLimits {
            max_slots: 10_000,
            max_slot_bytes_total: 2 << 30,
            creations_per_day: 8,
            young_percent: 20,
            proof_checks_per_hour: 16,
        }
    }
}

/// Limits on the attachment chunks a node holds and serves (protocol 7).
/// Chunks have their own quota, apart from `storage_max_bytes` and the
/// slots, and their own per-group budget, apart from the message bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkLimits {
    /// Most bytes of chunks held (`attachments_max_bytes`); 0 disables
    /// attachments.
    pub max_bytes: u64,
    /// Chunk bytes an address group (IPv4 /32, IPv6 /64) may deposit per
    /// day (`attachments_bytes_per_ip_per_day`); an IPv6 /56 may deposit
    /// `PREFIX_56_SHARES` times that, a /48 `PREFIX_48_SHARES` times.
    pub bytes_per_ip_per_day: u64,
    /// Share of `max_bytes` the chunks deposited from one address group
    /// (IPv4 /32, IPv6 /64) may hold at once, in percent
    /// (`attachments_held_percent_per_ip`).
    pub held_percent_per_ip: u8,
    /// The same for an IPv4 /24 or an IPv6 /56
    /// (`attachments_held_percent_per_prefix`).
    pub held_percent_per_prefix: u8,
    /// The same for an IPv6 /48 (`attachments_held_percent_per_ipv6_48`).
    pub held_percent_per_ipv6_48: u8,
    /// Chunk streams open at once, all peers combined. Deposits and reads
    /// each take at most `STREAMS_ONE_WAY_PERCENT` of them: the other way
    /// always has the rest.
    pub streams: usize,
    /// Chunk streams open at once per address group.
    pub streams_per_group: u32,
    /// Chunk bytes per second per address group, both directions, in a
    /// bucket of its own.
    pub bytes_per_sec_per_group: u64,
}

impl Default for ChunkLimits {
    fn default() -> Self {
        ChunkLimits {
            max_bytes: 20 << 30,
            bytes_per_ip_per_day: 2 << 30,
            held_percent_per_ip: 5,
            held_percent_per_prefix: 10,
            held_percent_per_ipv6_48: 20,
            streams: 64,
            streams_per_group: 4,
            bytes_per_sec_per_group: 8 << 20,
        }
    }
}

impl ChunkLimits {
    /// Chunk streams one way (deposits, or reads) may hold at once: at most
    /// `STREAMS_ONE_WAY_PERCENT` of `streams`, at least one.
    pub fn streams_one_way(&self) -> usize {
        (self.streams * STREAMS_ONE_WAY_PERCENT / 100).max(1)
    }

    /// Most chunk bytes held for a group of `percent`: that share of
    /// `max_bytes`, never below one chunk (a small node still takes a
    /// chunk from everyone).
    fn held_cap(&self, percent: u8) -> u64 {
        share(self.max_bytes, percent).max(u64::from(barking_proto::MAX_CHUNK_BYTES))
    }
}

/// Share of the chunk streams deposits, or reads, may hold: slow deposits
/// never take the streams of the reads, nor the reverse.
pub const STREAMS_ONE_WAY_PERCENT: usize = 75;

/// An address group a chunk is held for (`held_groups`): a keyed hash of
/// the group or prefix, and the most chunk bytes it may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldGroup {
    pub key: [u8; 16],
    pub cap: u64,
}

/// The groups a chunk deposited from `ip` counts for, each with its cap
/// (`ChunkLimits::held_percent_*`): the address (IPv4 /32, IPv6 /64), its
/// IPv4 /24 or IPv6 /56, and its IPv6 /48. The keys are BLAKE3 keyed
/// hashes under `salt` (the node's own, derived from its secret key), cut
/// to 16 bytes: the database holds no address or prefix in clear, and its
/// keys mean nothing on another node. Someone holding the database and the
/// node's key could still test the IPv4 space, which is small.
pub fn held_groups(ip: IpAddr, salt: &[u8; 32], limits: &ChunkLimits) -> Vec<HeldGroup> {
    let hash = |tag: u8, bytes: &[u8]| {
        let mut h = blake3::Hasher::new_keyed(salt);
        h.update(&[tag]);
        h.update(bytes);
        let mut key = [0; 16];
        key.copy_from_slice(&h.finalize().as_bytes()[..16]);
        key
    };
    let (group, prefixes) = keys(ip);
    let mut out = vec![HeldGroup {
        key: match group {
            IpKey::V4(o) => hash(0, &o),
            IpKey::V6(p) => hash(1, &p),
        },
        cap: limits.held_cap(limits.held_percent_per_ip),
    }];
    for p in prefixes {
        let (key, percent) = match p {
            PrefixKey::V4_24(o) => (hash(2, &o), limits.held_percent_per_prefix),
            PrefixKey::V6_56(o) => (hash(3, &o), limits.held_percent_per_prefix),
            PrefixKey::V6_48(o) => (hash(4, &o), limits.held_percent_per_ipv6_48),
        };
        out.push(HeldGroup {
            key,
            cap: limits.held_cap(percent),
        });
    }
    out
}

/// Tracked groups beyond which the full creation buckets are forgotten.
const CREATIONS_SWEEP_AT: usize = 1024;

/// Tokens per address group (IPv4 /32, IPv6 /64): a bucket of `per_period`
/// tokens, full at the start, refilled over `period`. Groups are keyed by a
/// hash salted per process and forgotten once their bucket is full again.
/// Slot creations (`per_day`): only a creation the node accepts takes a
/// token, so each tracked group cost a creation's proof of work. Slot
/// proof checks (`per_hour`): each check of a proof sent takes one. Chunk
/// bytes (`bytes_per_day`): a chunk deposit takes its length once its
/// proof of work passed, and gives it back (`give_back_n`) unless the chunk
/// is stored.
pub struct GroupTokens {
    per_period: f64,
    period_secs: f64,
    /// IPv4 /24 and IPv6 /56 and /48 prefixes have buckets too, of
    /// `per_period` times `PREFIX_24_SHARES`, `PREFIX_56_SHARES` and
    /// `PREFIX_48_SHARES` (chunk bytes).
    prefixes: bool,
    salt: RandomState,
    buckets: Mutex<HashMap<u64, TokenBucket>>,
}

/// Per-address budgets an IPv4 /24 has for chunk bytes per day.
pub const PREFIX_24_SHARES: u32 = 4;
/// Per-address budgets an IPv6 /56 has for chunk bytes per day.
pub const PREFIX_56_SHARES: u32 = 4;
/// Per-address budgets an IPv6 /48 has for chunk bytes per day.
pub const PREFIX_48_SHARES: u32 = 8;

/// What a `GroupTokens` bucket counts for: an address group or a prefix.
#[derive(Hash)]
enum BucketKey {
    Group(IpKey),
    Prefix(PrefixKey),
}

impl GroupTokens {
    /// `per_day` tokens a day.
    pub fn per_day(per_day: u32) -> GroupTokens {
        GroupTokens::new(f64::from(per_day), 86_400.0)
    }

    /// `per_hour` tokens an hour.
    pub fn per_hour(per_hour: u32) -> GroupTokens {
        GroupTokens::new(f64::from(per_hour), 3_600.0)
    }

    /// `per_day` bytes a day per address group, taken `n` at a time
    /// (`try_take_n`); an IPv4 /24 has `PREFIX_24_SHARES` times that, an
    /// IPv6 /56 `PREFIX_56_SHARES` times and a /48 `PREFIX_48_SHARES`
    /// times, so that spreading over the addresses of a prefix does not
    /// multiply the budget. A take must fit every bucket.
    pub fn bytes_per_day(per_day: u64) -> GroupTokens {
        GroupTokens {
            prefixes: true,
            ..GroupTokens::new(per_day as f64, 86_400.0)
        }
    }

    fn new(per_period: f64, period_secs: f64) -> GroupTokens {
        GroupTokens {
            per_period,
            period_secs,
            prefixes: false,
            salt: RandomState::new(),
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// True if the group of `ip` has a token left; takes none.
    pub fn available(&self, ip: IpAddr, now: Instant) -> bool {
        self.with_bucket(ip, now, |b| b.available(1.0, now))
    }

    /// Takes a token from the group of `ip`; false if it has none left.
    pub fn try_take(&self, ip: IpAddr, now: Instant) -> bool {
        self.try_take_n(ip, 1, now)
    }

    /// Takes `n` tokens from the group of `ip`; false, none taken, if it
    /// has fewer left.
    pub fn try_take_n(&self, ip: IpAddr, n: u64, now: Instant) -> bool {
        let n = n as f64;
        self.with_buckets(ip, now, |buckets| {
            if !buckets.iter_mut().all(|b| b.available(n, now)) {
                return false;
            }
            for b in buckets {
                b.charge(n, now);
            }
            true
        })
    }

    /// Gives back `n` tokens taken by `try_take_n` from the group of `ip`
    /// (a chunk deposit that did not end stored), each bucket at most full.
    pub fn give_back_n(&self, ip: IpAddr, n: u64, now: Instant) {
        let n = n as f64;
        self.with_buckets(ip, now, |buckets| {
            for b in buckets {
                b.credit(n, now);
            }
            true
        });
    }

    fn with_bucket(
        &self,
        ip: IpAddr,
        now: Instant,
        f: impl FnOnce(&mut TokenBucket) -> bool,
    ) -> bool {
        self.with_buckets(ip, now, |buckets| f(&mut *buckets[0]))
    }

    /// Runs `f` on the buckets of `ip`: its group's first, then those of
    /// its prefixes when they count (`prefixes`).
    fn with_buckets(
        &self,
        ip: IpAddr,
        now: Instant,
        f: impl FnOnce(&mut [&mut TokenBucket]) -> bool,
    ) -> bool {
        let (group, prefixes) = keys(ip);
        let mut wanted = vec![(BucketKey::Group(group), self.per_period)];
        if self.prefixes {
            for p in prefixes {
                let shares = match p {
                    PrefixKey::V6_56(_) => PREFIX_56_SHARES,
                    PrefixKey::V6_48(_) => PREFIX_48_SHARES,
                    PrefixKey::V4_24(_) => PREFIX_24_SHARES,
                };
                wanted.push((BucketKey::Prefix(p), self.per_period * f64::from(shares)));
            }
        }
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        if buckets.len() >= CREATIONS_SWEEP_AT {
            buckets.retain(|_, b| b.level(now) < b.capacity);
        }
        // Taken out of the table for `f`, in `wanted` order, then put back.
        let mut taken: Vec<(u64, TokenBucket)> = wanted
            .iter()
            .map(|(key, cap)| {
                let key = self.salt.hash_one(key);
                let bucket = buckets
                    .remove(&key)
                    .unwrap_or_else(|| TokenBucket::new(cap / self.period_secs, *cap, *cap, now));
                (key, bucket)
            })
            .collect();
        let mut refs: Vec<&mut TokenBucket> = taken.iter_mut().map(|(_, b)| b).collect();
        let result = f(&mut refs);
        buckets.extend(taken);
        result
    }

    /// Groups tracked.
    pub fn tracked(&self) -> usize {
        self.buckets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// Group of an address: whole IPv4, or IPv6 /64 prefix.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum IpKey {
    V4([u8; 4]),
    V6([u8; 8]),
}

/// Enclosing prefixes, counted for the per-tier caps.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PrefixKey {
    V6_56([u8; 7]),
    V6_48([u8; 6]),
    V4_24([u8; 3]),
}

/// Group and prefixes (from narrowest to widest; the last one is the
/// eviction group: /48 or /24).
fn keys(ip: IpAddr) -> (IpKey, Vec<PrefixKey>) {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    };
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            (IpKey::V4(o), vec![PrefixKey::V4_24([o[0], o[1], o[2]])])
        }
        IpAddr::V6(v6) => {
            let o = v6.octets();
            let mut p64 = [0u8; 8];
            p64.copy_from_slice(&o[..8]);
            let mut p56 = [0u8; 7];
            p56.copy_from_slice(&o[..7]);
            let mut p48 = [0u8; 6];
            p48.copy_from_slice(&o[..6]);
            (
                IpKey::V6(p64),
                vec![PrefixKey::V6_56(p56), PrefixKey::V6_48(p48)],
            )
        }
    }
}

/// An address group: open connections, throughput, reserved response
/// bytes, database operations in progress.
struct Group {
    conns: u32,
    bytes: usize,
    db_jobs: u32,
    budget: ConnBudget,
    /// Chunk streams open (`ChunkStream`).
    chunk_streams: u32,
    /// Chunk bytes, both directions (`ConnectionSlot::chunk_pace`); made
    /// at the group's first chunk byte.
    chunk_bytes: Option<TokenBucket>,
}

impl Group {
    /// No connection nor work in progress, and buckets back at their
    /// starting level: equivalent to a fresh group, can be forgotten.
    fn forgettable(&mut self, now: Instant) -> bool {
        self.conns == 0
            && self.bytes == 0
            && self.db_jobs == 0
            && self.chunk_streams == 0
            && self
                .chunk_bytes
                .as_mut()
                .is_none_or(|b| b.level(now) >= b.capacity)
            && self.budget.settled(now)
    }
}

/// An open connection (for eviction).
struct ConnEntry {
    group: IpKey,
    prefixes: Vec<PrefixKey>,
    last_active: Instant,
    evict: Arc<Notify>,
}

#[derive(Default)]
struct Table {
    groups: HashMap<IpKey, Group>,
    prefixes: HashMap<PrefixKey, u32>,
    conns: HashMap<u64, ConnEntry>,
    /// Database operations in progress per /48 or /24.
    prefix_db: HashMap<PrefixKey, u32>,
    next_id: u64,
    total: u32,
}

impl Table {
    /// Removes a connection from the counters (closing or eviction).
    fn remove_conn(&mut self, id: u64, now: Instant) -> Option<ConnEntry> {
        let e = self.conns.remove(&id)?;
        self.total = self.total.saturating_sub(1);
        for p in &e.prefixes {
            if let Some(n) = self.prefixes.get_mut(p) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    self.prefixes.remove(p);
                }
            }
        }
        if let Some(g) = self.groups.get_mut(&e.group) {
            g.conns = g.conns.saturating_sub(1);
        }
        self.forget_if_idle(e.group, now);
        Some(e)
    }

    fn forget_if_idle(&mut self, key: IpKey, now: Instant) {
        if self
            .groups
            .get_mut(&key)
            .is_some_and(|g| g.forgettable(now))
        {
            self.groups.remove(&key);
        }
    }

    /// Forgets idle groups that returned to their starting level, when
    /// there are many of them (amortized cost).
    fn sweep(&mut self, now: Instant) {
        let live = self.total as usize;
        if self.groups.len() > 2 * live + 256 {
            self.groups.retain(|_, g| !g.forgettable(now));
        }
    }
}

/// Counter of open connections and state per address group.
pub struct Limiter {
    cfg: LimitConfig,
    table: Mutex<Table>,
}

impl Limiter {
    pub fn new(cfg: LimitConfig) -> Arc<Limiter> {
        Arc::new(Limiter {
            cfg,
            table: Mutex::new(Table::default()),
        })
    }

    pub fn config(&self) -> &LimitConfig {
        &self.cfg
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn prefix_cap(&self, p: &PrefixKey) -> u32 {
        match p {
            PrefixKey::V6_56(_) => self.cfg.max_connections_per_ipv6_56,
            PrefixKey::V6_48(_) => self.cfg.max_connections_per_ipv6_48,
            PrefixKey::V4_24(_) => self.cfg.max_connections_per_ipv4_24,
        }
    }

    /// Reserves a slot for a connection from `ip`, or `None` if a limit is
    /// reached. Full table: evicts the longest-idle connection of the most
    /// represented eviction group (/48 or /24), if it has at least two more
    /// connections than the newcomer's. The slot is returned when the guard
    /// is dropped.
    pub fn try_acquire(self: &Arc<Self>, ip: IpAddr, now: Instant) -> Option<ConnectionSlot> {
        let (key, prefixes) = keys(ip);
        let mut t = self.table();
        t.sweep(now);
        if t.groups.get(&key).map_or(0, |g| g.conns) >= self.cfg.max_connections_per_ip {
            return None;
        }
        for p in &prefixes {
            if t.prefixes.get(p).copied().unwrap_or(0) >= self.prefix_cap(p) {
                return None;
            }
        }
        if t.total >= self.cfg.max_connections {
            let top = *prefixes.last()?;
            let mine = t.prefixes.get(&top).copied().unwrap_or(0);
            // Most represented eviction group (same tier: /48 or /24).
            let (victim_group, count) = t
                .prefixes
                .iter()
                .filter(|(p, _)| matches!(p, PrefixKey::V6_48(_) | PrefixKey::V4_24(_)))
                .max_by_key(|(_, n)| **n)
                .map(|(p, n)| (*p, *n))?;
            if count < mine.saturating_add(2) {
                return None;
            }
            let victim = t
                .conns
                .iter()
                .filter(|(_, e)| e.prefixes.last() == Some(&victim_group))
                .min_by_key(|(_, e)| e.last_active)
                .map(|(id, _)| *id)?;
            if let Some(e) = t.remove_conn(victim, now) {
                e.evict.notify_one();
            }
        }
        let cfg = self.cfg;
        let g = t.groups.entry(key).or_insert_with(|| Group {
            conns: 0,
            bytes: 0,
            db_jobs: 0,
            budget: ConnBudget::new(&cfg, now),
            chunk_streams: 0,
            chunk_bytes: None,
        });
        g.conns += 1;
        for p in &prefixes {
            *t.prefixes.entry(*p).or_insert(0) += 1;
        }
        t.total += 1;
        let id = t.next_id;
        t.next_id += 1;
        let top = *prefixes.last()?;
        let evict = Arc::new(Notify::new());
        t.conns.insert(
            id,
            ConnEntry {
                group: key,
                prefixes,
                last_active: now,
                evict: Arc::clone(&evict),
            },
        );
        Some(ConnectionSlot {
            limiter: Arc::clone(self),
            id,
            key,
            top,
            evict,
        })
    }

    /// Total number of open connections.
    pub fn connections(&self) -> u32 {
        self.table().total
    }
}

/// Slot reserved for a connection.
pub struct ConnectionSlot {
    limiter: Arc<Limiter>,
    id: u64,
    key: IpKey,
    /// Enclosing /48 or /24.
    top: PrefixKey,
    evict: Arc<Notify>,
}

impl ConnectionSlot {
    /// Notified when the connection is evicted (full table): it must be
    /// closed. Its slot is already returned.
    pub fn evicted(&self) -> &Notify {
        &self.evict
    }

    /// Records activity on the connection (request received).
    pub fn touch(&self, now: Instant) {
        if let Some(e) = self.limiter.table().conns.get_mut(&self.id) {
            e.last_active = now;
        }
    }

    /// Admits a request of cost `cost` (in requests) and `bytes` bytes if the
    /// group's bucket allows it, and debits it. False if the group is no
    /// longer tracked (evicted connection).
    pub fn admit(&self, cost: u32, bytes: usize, now: Instant) -> bool {
        let mut t = self.limiter.table();
        t.groups
            .get_mut(&self.key)
            .is_some_and(|g| g.budget.admit(cost, bytes, now))
    }

    /// Debits the bytes of a response from the group's bucket.
    pub fn charge_bytes(&self, bytes: usize, now: Instant) {
        if let Some(g) = self.limiter.table().groups.get_mut(&self.key) {
            g.budget.charge_bytes(bytes, now);
        }
    }

    /// Reserves `n` response bytes for this connection's address group,
    /// without exceeding `cap`.
    pub fn try_reserve_bytes(&self, n: usize, cap: usize) -> bool {
        let mut t = self.limiter.table();
        let Some(g) = t.groups.get_mut(&self.key) else {
            return false;
        };
        match g.bytes.checked_add(n) {
            Some(v) if v <= cap => {
                g.bytes = v;
                true
            }
            _ => false,
        }
    }

    /// Returns `n` bytes reserved by `try_reserve_bytes`.
    pub fn release_bytes(&self, n: usize) {
        let mut t = self.limiter.table();
        if let Some(g) = t.groups.get_mut(&self.key) {
            g.bytes = g.bytes.saturating_sub(n);
        }
        t.forget_if_idle(self.key, Instant::now());
    }

    /// Bytes reserved by this connection's address group.
    pub fn group_bytes(&self) -> usize {
        self.limiter
            .table()
            .groups
            .get(&self.key)
            .map_or(0, |g| g.bytes)
    }

    /// Reserves a database operation: at most `group_cap` in progress for the
    /// group (/64 or /32) and `prefix_cap` for the enclosing /48 or /24;
    /// returned when the guard is dropped.
    pub fn try_db_job(&self, group_cap: u32, prefix_cap: u32) -> Option<GroupDbJob> {
        let mut t = self.limiter.table();
        if t.prefix_db.get(&self.top).copied().unwrap_or(0) >= prefix_cap {
            return None;
        }
        let g = t.groups.get_mut(&self.key)?;
        if g.db_jobs >= group_cap {
            return None;
        }
        g.db_jobs += 1;
        *t.prefix_db.entry(self.top).or_insert(0) += 1;
        Some(GroupDbJob {
            limiter: Arc::clone(&self.limiter),
            key: self.key,
            top: self.top,
        })
    }
}

impl ConnectionSlot {
    /// Reserves a chunk stream for the group: at most `cap` open at once;
    /// returned when the guard is dropped. `None` past the cap, or for a
    /// group no longer tracked (evicted connection).
    pub fn try_chunk_stream(&self, cap: u32) -> Option<ChunkStream> {
        let mut t = self.limiter.table();
        let g = t.groups.get_mut(&self.key)?;
        if g.chunk_streams >= cap {
            return None;
        }
        g.chunk_streams += 1;
        Some(ChunkStream {
            limiter: Arc::clone(&self.limiter),
            key: self.key,
        })
    }

    /// Takes `bytes` chunk bytes from the group's chunk bucket (`rate`
    /// bytes per second, one second of burst, full at the start) and
    /// returns how long to wait before moving more: zero while the bucket
    /// is not in debt.
    pub fn chunk_pace(&self, bytes: usize, rate: u64, now: Instant) -> Duration {
        let rate = rate.max(1) as f64;
        let mut t = self.limiter.table();
        let Some(g) = t.groups.get_mut(&self.key) else {
            return Duration::ZERO;
        };
        let bucket = g
            .chunk_bytes
            .get_or_insert_with(|| TokenBucket::new(rate, rate, rate, now));
        bucket.charge(bytes as f64, now);
        let level = bucket.level(now);
        if level >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-level / rate)
        }
    }
}

/// A chunk stream counted for an address group.
pub struct ChunkStream {
    limiter: Arc<Limiter>,
    key: IpKey,
}

impl Drop for ChunkStream {
    fn drop(&mut self) {
        let mut t = self.limiter.table();
        if let Some(g) = t.groups.get_mut(&self.key) {
            g.chunk_streams = g.chunk_streams.saturating_sub(1);
        }
        t.forget_if_idle(self.key, Instant::now());
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        // Already removed if it was evicted.
        self.limiter.table().remove_conn(self.id, Instant::now());
    }
}

/// Database operation counted for an address group.
pub struct GroupDbJob {
    limiter: Arc<Limiter>,
    key: IpKey,
    top: PrefixKey,
}

impl Drop for GroupDbJob {
    fn drop(&mut self) {
        let mut t = self.limiter.table();
        if let Some(g) = t.groups.get_mut(&self.key) {
            g.db_jobs = g.db_jobs.saturating_sub(1);
        }
        if let Some(n) = t.prefix_db.get_mut(&self.top) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                t.prefix_db.remove(&self.top);
            }
        }
        t.forget_if_idle(self.key, Instant::now());
    }
}

/// Requests per second of a node identifier.
pub const PEER_REQUESTS_PER_SEC: f64 = 50.0;
/// Bytes per second of a node identifier.
pub const PEER_BYTES_PER_SEC: f64 = (1 << 20) as f64;
/// Burst of the per-identifier buckets, in seconds of throughput.
pub const PEER_BURST: f64 = 5.0;
/// Number of tracked identifiers beyond which buckets that returned to
/// full are forgotten (amortized cost).
const PEER_SWEEP_AT: usize = 4096;

/// State of a calling node identifier.
struct PeerState {
    requests: TokenBucket,
    bytes: TokenBucket,
    db_jobs: u32,
}

impl PeerState {
    fn new(now: Instant) -> PeerState {
        let r = PEER_REQUESTS_PER_SEC * PEER_BURST;
        let b = PEER_BYTES_PER_SEC * PEER_BURST;
        PeerState {
            requests: TokenBucket::new(PEER_REQUESTS_PER_SEC, r, r, now),
            bytes: TokenBucket::new(PEER_BYTES_PER_SEC, b, b, now),
            db_jobs: 0,
        }
    }

    /// No work in progress, buckets full: equivalent to a fresh state.
    fn forgettable(&mut self, now: Instant) -> bool {
        self.db_jobs == 0
            && self.requests.level(now) >= self.requests.capacity
            && self.bytes.level(now) >= self.bytes.capacity
    }
}

/// Throughput and database queue per authenticated node identifier (spec
/// §5.2, points 2 and 7). In memory only; identifiers that returned to the
/// fresh state are forgotten when they become numerous.
#[derive(Clone, Default)]
pub struct PeerLimiter {
    peers: Arc<Mutex<HashMap<NodeId, PeerState>>>,
}

impl PeerLimiter {
    pub fn new() -> PeerLimiter {
        PeerLimiter::default()
    }

    fn peers(&self) -> std::sync::MutexGuard<'_, HashMap<NodeId, PeerState>> {
        self.peers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Admits a request of `bytes` bytes from `id` if its buckets allow it,
    /// and debits it. Otherwise nothing is debited.
    pub fn admit(&self, id: &NodeId, bytes: usize, now: Instant) -> bool {
        let mut peers = self.peers();
        if peers.len() >= PEER_SWEEP_AT {
            peers.retain(|_, p| !p.forgettable(now));
        }
        let p = peers.entry(*id).or_insert_with(|| PeerState::new(now));
        let b = bytes as f64;
        if p.requests.available(1.0, now) && p.bytes.available(b, now) {
            p.requests.charge(1.0, now);
            p.bytes.charge(b, now);
            true
        } else {
            false
        }
    }

    /// Reserves a database operation for `id`: at most `cap` in progress;
    /// returned when the guard is dropped.
    pub fn try_db_job(&self, id: &NodeId, cap: u32) -> Option<PeerDbJob> {
        let mut peers = self.peers();
        let p = peers
            .entry(*id)
            .or_insert_with(|| PeerState::new(Instant::now()));
        if p.db_jobs >= cap {
            return None;
        }
        p.db_jobs += 1;
        Some(PeerDbJob {
            limiter: self.clone(),
            id: *id,
        })
    }
}

/// Database operation counted for a node identifier.
pub struct PeerDbJob {
    limiter: PeerLimiter,
    id: NodeId,
}

impl Drop for PeerDbJob {
    fn drop(&mut self) {
        if let Some(p) = self.limiter.peers().get_mut(&self.id) {
            p.db_jobs = p.db_jobs.saturating_sub(1);
        }
    }
}

/// Token bucket: `rate` tokens per second, `capacity` at most.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    rate: f64,
    capacity: f64,
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    /// Bucket holding `tokens` tokens at the start.
    pub fn new(rate: f64, capacity: f64, tokens: f64, now: Instant) -> TokenBucket {
        TokenBucket {
            rate,
            capacity,
            tokens: tokens.min(capacity),
            last: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + dt * self.rate).min(self.capacity);
        self.last = now;
    }

    fn available(&mut self, n: f64, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= n
    }

    /// Takes `n` tokens unconditionally; the bucket can go into debt down to
    /// `-capacity` (a large response slows down the following requests).
    fn charge(&mut self, n: f64, now: Instant) {
        self.refill(now);
        self.tokens = (self.tokens - n).max(-self.capacity);
    }

    fn level(&mut self, now: Instant) -> f64 {
        self.refill(now);
        self.tokens
    }

    /// Gives `n` tokens back, up to `capacity`.
    fn credit(&mut self, n: f64, now: Instant) {
        self.refill(now);
        self.tokens = (self.tokens + n).min(self.capacity);
    }
}

/// Throughput budget of an address group: requests and bytes. The buckets
/// are half full at the start.
#[derive(Debug, Clone)]
pub struct ConnBudget {
    requests: TokenBucket,
    bytes: TokenBucket,
}

impl ConnBudget {
    pub fn new(cfg: &LimitConfig, now: Instant) -> ConnBudget {
        let burst = f64::from(cfg.burst.max(1));
        let rps = f64::from(cfg.requests_per_sec);
        let bps = cfg.bytes_per_sec as f64;
        ConnBudget {
            requests: TokenBucket::new(rps, rps * burst, rps * burst / 2.0, now),
            bytes: TokenBucket::new(bps, bps * burst, bps * burst / 2.0, now),
        }
    }

    /// Admits a request of cost `cost` and `bytes` bytes if both buckets
    /// allow it, and debits it. Otherwise nothing is debited.
    pub fn admit(&mut self, cost: u32, bytes: usize, now: Instant) -> bool {
        let c = f64::from(cost.max(1));
        let b = bytes as f64;
        if self.requests.available(c, now) && self.bytes.available(b, now) {
            self.requests.charge(c, now);
            self.bytes.charge(b, now);
            true
        } else {
            false
        }
    }

    /// Debits the bytes of a response.
    pub fn charge_bytes(&mut self, bytes: usize, now: Instant) {
        self.bytes.charge(bytes as f64, now);
    }

    /// Buckets back at (at least) their starting level.
    fn settled(&mut self, now: Instant) -> bool {
        let r = self.requests.capacity / 2.0;
        let b = self.bytes.capacity / 2.0;
        self.requests.level(now) >= r && self.bytes.level(now) >= b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn slot_pow_rises_with_slot_fill() {
        let caps = SlotLimits {
            max_slots: 80,
            max_slot_bytes_total: 800,
            creations_per_day: 1,
            ..SlotLimits::default()
        };
        // Up to an eighth of either cap: the base difficulty.
        assert_eq!(caps.pow_bits(10, 10, 100), 10);
        // Then one bit per doubling, of the fuller of the two.
        assert_eq!(caps.pow_bits(10, 11, 0), 11);
        assert_eq!(caps.pow_bits(10, 0, 101), 11);
        assert_eq!(caps.pow_bits(10, 21, 101), 12);
        assert_eq!(caps.pow_bits(10, 80, 800), 13);
        // Never beyond the maximum a client accepts to solve.
        assert_eq!(caps.pow_bits(23, 80, 800), barking_proto::pow::MAX_POW_BITS);
    }

    #[test]
    fn slot_creation_pays_six_more_bits() {
        let caps = SlotLimits {
            max_slots: 80,
            max_slot_bytes_total: 800,
            creations_per_day: 1,
            ..SlotLimits::default()
        };
        assert_eq!(caps.create_pow_bits(10, 0, 0), 16);
        // On top of the fill surcharge.
        assert_eq!(caps.create_pow_bits(10, 80, 800), 19);
        // Never beyond the maximum a client accepts to solve.
        assert_eq!(
            caps.create_pow_bits(20, 0, 0),
            barking_proto::pow::MAX_POW_BITS
        );
    }

    #[test]
    fn slot_creations_are_limited_per_group() {
        let c = GroupTokens::per_day(3);
        let t0 = Instant::now();
        for _ in 0..3 {
            assert!(c.try_take(ip("10.0.0.1"), t0));
        }
        assert!(!c.try_take(ip("10.0.0.1"), t0));
        // IPv4 mapped in IPv6 is the same group as the IPv4.
        assert!(!c.try_take(ip("::ffff:10.0.0.1"), t0));
        // Another /32 has its own bucket; an IPv6 /64 is one group.
        assert!(c.try_take(ip("10.0.0.2"), t0));
        assert!(c.try_take(ip("2001:db8::1"), t0));
        assert!(c.try_take(ip("2001:db8::2"), t0));
        assert!(c.try_take(ip("2001:db8::3"), t0));
        assert!(!c.try_take(ip("2001:db8::4"), t0));
        assert!(c.try_take(ip("2001:db8:0:1::1"), t0));
        // One token back after a third of a day.
        let later = t0 + Duration::from_secs(86_400 / 3 + 1);
        assert!(c.try_take(ip("10.0.0.1"), later));
        assert!(!c.try_take(ip("10.0.0.1"), later));
        // No creation at all at a zero rate.
        assert!(!GroupTokens::per_day(0).try_take(ip("10.0.0.9"), t0));
    }

    /// A peek takes nothing; slot proof checks refill by the hour.
    #[test]
    fn proof_checks_are_limited_per_group_and_hour() {
        let c = GroupTokens::per_hour(2);
        let t0 = Instant::now();
        assert!(c.available(ip("10.0.0.1"), t0));
        assert!(c.available(ip("10.0.0.1"), t0));
        assert!(c.try_take(ip("10.0.0.1"), t0));
        assert!(c.try_take(ip("10.0.0.1"), t0));
        assert!(!c.available(ip("10.0.0.1"), t0));
        assert!(!c.try_take(ip("10.0.0.1"), t0));
        assert!(c.try_take(ip("10.0.0.2"), t0));
        // One back after half an hour.
        let later = t0 + Duration::from_secs(1_801);
        assert!(c.try_take(ip("10.0.0.1"), later));
        assert!(!c.try_take(ip("10.0.0.1"), later));
    }

    /// Chunk bytes per day: a chunk takes its length, refused whole when
    /// the group has less left.
    #[test]
    fn chunk_bytes_are_limited_per_group_and_day() {
        let c = GroupTokens::bytes_per_day(10_000);
        let t0 = Instant::now();
        assert!(c.try_take_n(ip("10.0.0.1"), 6_000, t0));
        assert!(!c.try_take_n(ip("10.0.0.1"), 6_000, t0));
        assert!(c.try_take_n(ip("10.0.0.1"), 4_000, t0));
        assert!(c.try_take_n(ip("10.0.0.2"), 10_000, t0));
        // 6,000 bytes back after 0.6 day.
        let later = t0 + Duration::from_secs(51_841);
        assert!(c.try_take_n(ip("10.0.0.1"), 6_000, later));
    }

    /// Chunk bytes per day, IPv6: each /64 has the per-address budget, a
    /// /56 four times it and a /48 eight times it, so that a /48 cannot
    /// deposit 65,536 budgets by spreading over its /64s.
    #[test]
    fn chunk_bytes_are_limited_per_ipv6_prefix() {
        let c = GroupTokens::bytes_per_day(1_000);
        let t0 = Instant::now();
        // Four /64s of one /56 take its four budgets; a fifth /64 of it
        // finds the /56 spent.
        for i in 0..4 {
            assert!(c.try_take_n(ip(&format!("2001:db8:0:{i}::1")), 1_000, t0));
        }
        assert!(!c.try_take_n(ip("2001:db8:0:4::1"), 1, t0));
        // Another /56 of the same /48 has its own, until the /48's eight.
        for i in 0..4 {
            assert!(c.try_take_n(ip(&format!("2001:db8:0:1{i:02x}::1")), 1_000, t0));
        }
        assert!(!c.try_take_n(ip("2001:db8:0:200::1"), 1, t0));
        // A refusal takes nothing: another /48 is untouched, and an
        // address over its /64 budget leaves the prefixes as they were.
        assert!(c.try_take_n(ip("2001:db8:1::1"), 1_000, t0));
        assert!(!c.try_take_n(ip("2001:db8:2::1"), 1_001, t0));
        assert!(c.try_take_n(ip("2001:db8:2::1"), 1_000, t0));
        // IPv4: four addresses of one /24 take its four budgets; a fifth
        // finds the /24 spent, another /24 has its own.
        for i in 1..=4 {
            assert!(c.try_take_n(ip(&format!("10.0.0.{i}")), 1_000, t0));
        }
        assert!(!c.try_take_n(ip("10.0.0.5"), 1, t0));
        assert!(c.try_take_n(ip("10.0.1.1"), 1_000, t0));
    }

    /// Bytes given back (a deposit cut, refused or not stored) are free
    /// again, in every bucket they were taken from, never beyond full.
    #[test]
    fn chunk_bytes_given_back() {
        let c = GroupTokens::bytes_per_day(1_000);
        let t0 = Instant::now();
        assert!(c.try_take_n(ip("10.0.0.1"), 1_000, t0));
        assert!(!c.try_take_n(ip("10.0.0.1"), 1, t0));
        c.give_back_n(ip("10.0.0.1"), 1_000, t0);
        assert!(c.try_take_n(ip("10.0.0.1"), 1_000, t0));
        // The /24's budget came back too: four addresses still fill it.
        for i in 2..=4 {
            assert!(c.try_take_n(ip(&format!("10.0.0.{i}")), 1_000, t0));
        }
        assert!(!c.try_take_n(ip("10.0.0.5"), 1, t0));
        // A bucket is never filled beyond its capacity.
        c.give_back_n(ip("10.0.9.1"), 5_000, t0);
        assert!(!c.try_take_n(ip("10.0.9.1"), 1_001, t0));
    }

    /// The groups a chunk counts for: the address, its /24 (IPv4) or its
    /// /56 and /48 (IPv6), keyed per node, with their caps.
    #[test]
    fn held_groups_by_prefix() {
        let limits = ChunkLimits::default();
        let salt = [7; 32];
        let v4 = held_groups(ip("10.0.0.1"), &salt, &limits);
        assert_eq!(v4.len(), 2);
        assert_eq!(v4[0].cap, (20 << 30) / 20);
        assert_eq!(v4[1].cap, (20 << 30) / 10);
        // Same /24, another address: the /24 is shared, not the address.
        let next = held_groups(ip("10.0.0.2"), &salt, &limits);
        assert_ne!(v4[0].key, next[0].key);
        assert_eq!(v4[1].key, next[1].key);
        // IPv4 written in IPv6 is the same group.
        assert_eq!(held_groups(ip("::ffff:10.0.0.1"), &salt, &limits), v4);
        // Another node's keys differ.
        assert_ne!(
            held_groups(ip("10.0.0.1"), &[8; 32], &limits)[0].key,
            v4[0].key
        );
        let v6 = held_groups(ip("2001:db8:0:1::1"), &salt, &limits);
        assert_eq!(v6.len(), 3);
        assert_eq!(v6[2].cap, (20 << 30) / 5);
        let other64 = held_groups(ip("2001:db8:0:2::1"), &salt, &limits);
        assert_ne!(v6[0].key, other64[0].key);
        assert_eq!(v6[1].key, other64[1].key);
        assert_eq!(v6[2].key, other64[2].key);
        // A small node still takes a chunk per group.
        let small = ChunkLimits {
            max_bytes: 1 << 20,
            ..ChunkLimits::default()
        };
        assert_eq!(
            held_groups(ip("10.0.0.1"), &salt, &small)[0].cap,
            u64::from(barking_proto::MAX_CHUNK_BYTES)
        );
    }

    #[test]
    fn chunk_streams_are_capped_per_group() {
        let l = wide();
        let a = acq(&l, "10.0.0.1").unwrap();
        let b = acq(&l, "10.0.0.1").unwrap();
        let other = acq(&l, "10.0.0.2").unwrap();
        let s1 = a.try_chunk_stream(2).unwrap();
        // The cap is the group's, whatever the connection.
        let _s2 = b.try_chunk_stream(2).unwrap();
        assert!(a.try_chunk_stream(2).is_none());
        assert!(other.try_chunk_stream(2).is_some());
        drop(s1);
        assert!(b.try_chunk_stream(2).is_some());
    }

    #[test]
    fn chunk_pace_waits_once_the_bucket_is_in_debt() {
        let l = wide();
        let a = acq(&l, "10.0.0.1").unwrap();
        let t0 = Instant::now();
        // A second of burst, then the rate.
        assert_eq!(a.chunk_pace(1_000, 1_000, t0), Duration::ZERO);
        let wait = a.chunk_pace(500, 1_000, t0);
        assert!(wait >= Duration::from_millis(499) && wait <= Duration::from_millis(501));
        // The message bucket is not touched.
        assert!(a.admit(1, 0, t0));
        // Another group has its own.
        let b = acq(&l, "10.0.0.2").unwrap();
        assert_eq!(b.chunk_pace(1_000, 1_000, t0), Duration::ZERO);
    }

    #[test]
    fn young_share_of_the_caps() {
        let caps = SlotLimits::default();
        assert_eq!(caps.young_percent, 20);
        assert_eq!(caps.young_max_slots(), 2_000);
        assert_eq!(caps.young_max_bytes(), (2u64 << 30) / 5);
        // At least one young slot, so that a small node still takes some.
        let tiny = SlotLimits {
            max_slots: 2,
            ..caps
        };
        assert_eq!(tiny.young_max_slots(), 1);
    }

    #[test]
    fn full_creation_buckets_are_forgotten() {
        let c = GroupTokens::per_day(2);
        let t0 = Instant::now();
        for n in 0..CREATIONS_SWEEP_AT {
            let a = u32::try_from(n).unwrap();
            let addr = IpAddr::V4(std::net::Ipv4Addr::from(0x0a00_0000 + a));
            assert!(c.try_take(addr, t0));
        }
        assert_eq!(c.tracked(), CREATIONS_SWEEP_AT);
        // A day later every bucket is full again: swept by the next take.
        let day = t0 + Duration::from_secs(86_400);
        assert!(c.try_take(ip("10.200.0.1"), day));
        assert_eq!(c.tracked(), 1);
    }

    fn cfg() -> LimitConfig {
        LimitConfig {
            max_connections: 5,
            max_connections_per_ip: 2,
            ..LimitConfig::default()
        }
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn acq(l: &Arc<Limiter>, s: &str) -> Option<ConnectionSlot> {
        l.try_acquire(ip(s), Instant::now())
    }

    fn wide() -> Arc<Limiter> {
        Limiter::new(LimitConfig {
            max_connections: 10_000,
            ..LimitConfig::default()
        })
    }

    #[test]
    fn peer_limiter_caps_rate() {
        let l = PeerLimiter::new();
        let (a, b) = (NodeId([1; 32]), NodeId([2; 32]));
        let now = Instant::now();
        // Burst ×5 of 50 req/s, full at the start: 250 requests.
        for i in 0..250 {
            assert!(l.admit(&a, 100, now), "request {i}");
        }
        assert!(!l.admit(&a, 100, now), "251st request of the same second");
        // Another identifier is not affected.
        assert!(l.admit(&b, 100, now));
        // One second later: 50 more requests.
        let later = now + Duration::from_secs(1);
        for _ in 0..50 {
            assert!(l.admit(&a, 100, later));
        }
        assert!(!l.admit(&a, 100, later));
        // Bytes: 1 MiB/s, burst of 5 MiB.
        let c = NodeId([3; 32]);
        assert!(l.admit(&c, 5 << 20, now));
        assert!(!l.admit(&c, 1, now));
    }

    #[test]
    fn peer_db_jobs_are_capped_per_id() {
        let l = PeerLimiter::new();
        let (a, b) = (NodeId([1; 32]), NodeId([2; 32]));
        let j1 = l.try_db_job(&a, 2).unwrap();
        let _j2 = l.try_db_job(&a, 2).unwrap();
        assert!(l.try_db_job(&a, 2).is_none());
        assert!(l.try_db_job(&b, 2).is_some());
        drop(j1);
        assert!(l.try_db_job(&a, 2).is_some());
    }

    #[test]
    fn per_ip_limit_and_release() {
        let l = Limiter::new(cfg());
        let a = acq(&l, "192.0.2.1").unwrap();
        let _b = acq(&l, "192.0.2.1").unwrap();
        assert!(acq(&l, "192.0.2.1").is_none());
        // Another address: accepted.
        let _c = acq(&l, "192.0.2.2").unwrap();
        drop(a);
        assert!(acq(&l, "192.0.2.1").is_some());
    }

    #[test]
    fn ipv6_grouped_by_64_and_mapped_v4() {
        let l = Limiter::new(cfg());
        let _a = acq(&l, "2001:db8:1:2::1").unwrap();
        let _b = acq(&l, "2001:db8:1:2:ffff:ffff:ffff:ffff").unwrap();
        // Same /64: refused.
        assert!(acq(&l, "2001:db8:1:2::99").is_none());
        // Another /64: accepted.
        let _c = acq(&l, "2001:db8:1:3::1").unwrap();
        // Encapsulated IPv4 = same key as the IPv4.
        let _d = acq(&l, "198.51.100.7").unwrap();
        let _e = acq(&l, "::ffff:198.51.100.7").unwrap();
        assert!(acq(&l, "198.51.100.7").is_none());
    }

    #[test]
    fn ipv6_hierarchical_caps() {
        let l = wide();
        let mut held = Vec::new();
        // One /56: at most 32 connections, spread over 32 /64s.
        for i in 0..32u32 {
            held.push(acq(&l, &format!("2001:db8:1:{i:x}::1")).unwrap());
        }
        assert!(acq(&l, "2001:db8:1:ff::1").is_none());
        // Another /56 of the same /48: 32 more, then the /48 is full (64).
        for i in 0..32u32 {
            held.push(acq(&l, &format!("2001:db8:1:1{i:02x}::1")).unwrap());
        }
        assert!(acq(&l, "2001:db8:1:200::1").is_none());
        // Another /48: accepted.
        held.push(acq(&l, "2001:db8:2::1").unwrap());
        // A slot returned in the first /56: accepted there again.
        held.remove(0);
        assert!(acq(&l, "2001:db8:1:ff::1").is_some());
    }

    #[test]
    fn ipv4_hierarchical_caps() {
        let l = wide();
        let mut held = Vec::new();
        for i in 1..=32u8 {
            held.push(
                l.try_acquire(IpAddr::from([10, 0, 0, i]), Instant::now())
                    .unwrap(),
            );
        }
        // The /24 is full (32).
        assert!(acq(&l, "10.0.0.200").is_none());
        held.push(acq(&l, "10.0.1.1").unwrap());
    }

    #[test]
    fn caps_are_configurable() {
        let l = Limiter::new(LimitConfig {
            max_connections: 10_000,
            max_connections_per_ipv6_56: 2,
            max_connections_per_ipv6_48: 3,
            max_connections_per_ipv4_24: 1,
            ..LimitConfig::default()
        });
        let _a = acq(&l, "2001:db8:0:1::1").unwrap();
        let _b = acq(&l, "2001:db8:0:2::1").unwrap();
        assert!(acq(&l, "2001:db8:0:3::1").is_none());
        let _c = acq(&l, "2001:db8:0:100::1").unwrap();
        assert!(acq(&l, "2001:db8:0:200::1").is_none());
        let _d = acq(&l, "10.0.0.1").unwrap();
        assert!(acq(&l, "10.0.0.2").is_none());
    }

    #[test]
    fn full_table_evicts_longest_idle_of_largest_group() {
        let l = Limiter::new(LimitConfig {
            max_connections: 6,
            ..LimitConfig::default()
        });
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        // Group A (10.0.0.0/24): 4 connections; B and C: one each.
        let a: Vec<_> = (1..=4u8)
            .map(|i| l.try_acquire(IpAddr::from([10, 0, 0, i]), at(0)).unwrap())
            .collect();
        let _b = l.try_acquire(ip("10.1.0.1"), at(0)).unwrap();
        let _c = l.try_acquire(ip("2001:db8::1"), at(0)).unwrap();
        // A[2] is the longest-idle of A.
        for (i, s) in a.iter().enumerate() {
            if i != 2 {
                s.touch(at(10));
            }
        }
        assert_eq!(l.connections(), 6);
        let d = l.try_acquire(ip("10.2.0.1"), at(20)).unwrap();
        assert_eq!(l.connections(), 6);
        // A[2] is evicted: notified, its slot already returned.
        let evicted: Vec<bool> = a
            .iter()
            .map(|s| {
                let n = s.evicted().notified();
                tokio::pin!(n);
                n.as_mut().enable()
            })
            .collect();
        assert_eq!(evicted, [false, false, true, false]);
        // Dropping the evicted guard does not return its slot a second time.
        drop(a);
        assert_eq!(l.connections(), 3);
        drop(d);
        assert_eq!(l.connections(), 2);
    }

    #[test]
    fn full_table_refuses_when_no_group_dominates() {
        let l = Limiter::new(LimitConfig {
            max_connections: 3,
            ..LimitConfig::default()
        });
        let _a = acq(&l, "10.0.0.1").unwrap();
        let _b = acq(&l, "10.0.0.2").unwrap();
        let _c = acq(&l, "10.1.0.1").unwrap();
        // Newcomer of the most represented group: refusal, no eviction.
        assert!(acq(&l, "10.0.0.3").is_none());
        // Group A (2) against a new group (0): eviction.
        let _d = acq(&l, "10.2.0.1").unwrap();
        // Then A (1), B (1), D (1): nobody dominates, refusal.
        assert!(acq(&l, "10.3.0.1").is_none());
    }

    #[test]
    fn group_byte_reservation() {
        let l = Limiter::new(cfg());
        let a = acq(&l, "2001:db8::1").unwrap();
        let b = acq(&l, "2001:db8::2").unwrap();
        let c = acq(&l, "2001:db9::1").unwrap();
        assert!(a.try_reserve_bytes(600, 1000));
        // Same /64: shared allowance.
        assert!(!b.try_reserve_bytes(500, 1000));
        assert!(b.try_reserve_bytes(400, 1000));
        assert_eq!(a.group_bytes(), 1000);
        // Another group: independent.
        assert!(c.try_reserve_bytes(1000, 1000));
        a.release_bytes(600);
        assert!(b.try_reserve_bytes(600, 1000));
        assert!(!a.try_reserve_bytes(usize::MAX, usize::MAX));
    }

    #[test]
    fn global_limit() {
        let l = Limiter::new(cfg());
        let slots: Vec<_> = (1..=5u8)
            .map(|i| {
                l.try_acquire(IpAddr::from([10, i, 0, 1]), Instant::now())
                    .unwrap()
            })
            .collect();
        assert_eq!(l.connections(), 5);
        // No group dominates: refusal.
        assert!(
            l.try_acquire(IpAddr::from([10, 9, 0, 1]), Instant::now())
                .is_none()
        );
        drop(slots);
        assert_eq!(l.connections(), 0);
        let t = l.table();
        assert!(t.conns.is_empty() && t.prefixes.is_empty());
    }

    #[test]
    fn reconnect_does_not_refill_group_bucket() {
        let l = Limiter::new(LimitConfig::default());
        let t0 = Instant::now();
        let a = l.try_acquire(ip("192.0.2.1"), t0).unwrap();
        // Half full at the start: 50 requests.
        let mut n = 0;
        while a.admit(1, 10, t0) {
            n += 1;
        }
        assert_eq!(n, 50);
        drop(a);
        // Immediate reconnection, or by another connection of the group: empty.
        let b = l.try_acquire(ip("192.0.2.1"), t0).unwrap();
        let c = l.try_acquire(ip("192.0.2.1"), t0).unwrap();
        assert!(!b.admit(1, 10, t0));
        assert!(!c.admit(1, 10, t0));
        drop((b, c));
        // Another address has its own bucket.
        let d = l.try_acquire(ip("192.0.2.2"), t0).unwrap();
        assert!(d.admit(1, 10, t0));
        drop(d);
        // Once the bucket is back at its starting level, the group is forgotten.
        let later = t0 + Duration::from_secs(10);
        let e = l.try_acquire(ip("192.0.2.9"), later).unwrap();
        drop(e);
        let mut t = l.table();
        t.groups.retain(|_, g| !g.forgettable(later));
        assert!(t.groups.is_empty());
    }

    #[test]
    fn group_db_jobs_capped() {
        let l = Limiter::new(LimitConfig::default());
        let a = acq(&l, "192.0.2.1").unwrap();
        let b = acq(&l, "192.0.2.1").unwrap();
        let other = acq(&l, "192.0.2.2").unwrap();
        let j1 = a.try_db_job(2, 100).unwrap();
        let _j2 = b.try_db_job(2, 100).unwrap();
        // The group has its two slots, whichever the connection.
        assert!(a.try_db_job(2, 100).is_none());
        assert!(b.try_db_job(2, 100).is_none());
        // Another group is not affected.
        assert!(other.try_db_job(2, 100).is_some());
        drop(j1);
        assert!(a.try_db_job(2, 100).is_some());
    }

    #[test]
    fn prefix_db_jobs_capped_across_its_groups() {
        let l = wide();
        // Four /64s of the same /56 (hence of the same /48), allowance of 4 each,
        // allowance of 8 for the /48.
        let slots: Vec<_> = (0..4u32)
            .map(|i| acq(&l, &format!("2001:db8:1:{i:x}::1")).unwrap())
            .collect();
        let mut jobs = Vec::new();
        for s in &slots {
            while let Some(j) = s.try_db_job(4, 8) {
                jobs.push(j);
            }
        }
        assert_eq!(jobs.len(), 8);
        // Another /48 is not affected; IPv4: allowance per /24.
        let other = acq(&l, "2001:db8:2::1").unwrap();
        assert!(other.try_db_job(4, 8).is_some());
        let v4: Vec<_> = (1..=3u8)
            .map(|i| {
                l.try_acquire(IpAddr::from([10, 0, 0, i]), Instant::now())
                    .unwrap()
            })
            .collect();
        let mut v4jobs = Vec::new();
        for s in &v4 {
            while let Some(j) = s.try_db_job(4, 5) {
                v4jobs.push(j);
            }
        }
        assert_eq!(v4jobs.len(), 5);
        // A slot returned in the /48: can be taken again.
        jobs.pop();
        assert!(slots[0].try_db_job(4, 8).is_none());
        assert!(slots[1].try_db_job(4, 8).is_some());
        drop(jobs);
        assert!(l.table().prefix_db.len() <= 3);
    }

    #[test]
    fn request_cost_and_refill() {
        let t0 = Instant::now();
        let c = LimitConfig::default();
        let mut b = ConnBudget::new(&c, t0);
        // Half full at the start (burst ×5): 50 requests, then refusal.
        for _ in 0..50 {
            assert!(b.admit(1, 10, t0));
        }
        assert!(!b.admit(1, 10, t0));
        // 1 s later: 20 more, or two requests of cost 9.
        let t1 = t0 + Duration::from_secs(1);
        assert!(b.admit(9, 10, t1));
        assert!(b.admit(9, 10, t1));
        assert!(!b.admit(9, 10, t1));
        assert!(b.admit(1, 10, t1));
        assert!(b.admit(1, 10, t1));
        assert!(!b.admit(1, 10, t1));
        // Full after 10 s: 100 requests.
        let t2 = t1 + Duration::from_secs(10);
        for _ in 0..100 {
            assert!(b.admit(1, 10, t2));
        }
        assert!(!b.admit(1, 10, t2));
    }

    #[test]
    fn byte_bucket_and_response_debt() {
        let t0 = Instant::now();
        let c = LimitConfig::default();
        let mut b = ConnBudget::new(&c, t0);
        assert!(!b.admit(1, 5 << 19 | 1, t0));
        assert!(b.admit(1, 5 << 19, t0));
        assert!(!b.admit(1, 1, t0));
        // A response puts the bucket into debt: one has to wait longer.
        b.charge_bytes(1 << 20, t0);
        assert!(!b.admit(1, 1, t0 + Duration::from_millis(900)));
        assert!(b.admit(1, 1, t0 + Duration::from_millis(1100)));
    }
}
