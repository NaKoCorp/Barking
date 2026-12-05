//! Relay limiters, in memory only (spec B1).
//!
//! `TokenLimiter`: per-device push limiter, a token bucket for the burst (6
//! pushes, refilled at 1 per 10 s, hence 1 push / 10 s on average) and a
//! sliding window for the hourly cap (60 pushes in any rolling hour). Keys are
//! the BLAKE3 hash of the APNs token, so the table never holds a token
//! itself. At `MAX_ENTRIES` the least recently allowed token is evicted: a
//! table full of junk never refuses a new device (an evicted token starts
//! again with a fresh quota: at worst, failing open).
//!
//! `ReplayGuard`: per sealed token (BLAKE3 of its sealed bytes), at most one
//! push a minute, 2 in a burst and 20 an hour, so that one stored token
//! replayed by a node cannot use up the device's quota.
//!
//! `IntakeBudget`: items a peer may hand in, per group (`crate::groups`) and
//! for the whole relay, taken before any decryption work. A quarter of the
//! global budget is kept for light senders: a few heavy prefixes cannot take
//! it all.
//!
//! `Permits`: pushes in flight, at most `PERMITS_PER_GROUP` per group and
//! `MAX_INFLIGHT_PUSHES` in all.
//!
//! Memory: an entry of `TokenLimiter` or `ReplayGuard` takes about 250 bytes
//! (hash map slot, order index, a small window), so the two tables full at
//! 1 000 000 entries each hold roughly 0.5 GB. Window instants add 16 bytes
//! per push of the last hour, bounded by the global intake.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::groups::Group;

/// Pushes allowed in a row to one device.
const BURST: u32 = 6;
/// Time to earn one more push.
const REFILL: Duration = Duration::from_secs(10);
/// Pushes allowed in any rolling `WINDOW`.
const PER_WINDOW: usize = 60;
const WINDOW: Duration = Duration::from_secs(3600);
/// Entries idle for `WINDOW` are dropped, at most once per `PURGE_EVERY`.
const PURGE_EVERY: Duration = Duration::from_secs(60);
/// Most device tokens tracked at once.
pub const MAX_ENTRIES: usize = 1_000_000;

/// Most sealed tokens remembered at once (least recently pushed evicted).
pub const REPLAY_ENTRIES: usize = 1_000_000;
/// One sealed token is pushed at most once in this interval.
pub const REPLAY_INTERVAL: Duration = Duration::from_secs(60);
/// Pushes of one sealed token in a row, out of the device's `BURST`.
pub const SEALED_BURST: u32 = 2;
/// Pushes of one sealed token in any rolling `WINDOW`, out of the
/// device's `PER_WINDOW`.
pub const SEALED_PER_WINDOW: usize = 20;
/// Time for one sealed token to earn one more push: its share of the hour.
const SEALED_REFILL: Duration = Duration::from_secs(3600 / SEALED_PER_WINDOW as u64);

/// Items per second taken in, per group and for the whole relay; each
/// bucket holds `INTAKE_BURST_FACTOR` seconds.
pub const INTAKE_PER_SEC_64: u32 = 200;
pub const INTAKE_PER_SEC_56: u32 = 400;
pub const INTAKE_PER_SEC_48: u32 = 800;
pub const INTAKE_PER_SEC_NODE: u32 = 200;
pub const INTAKE_PER_SEC_GLOBAL: u32 = 4_000;
pub const INTAKE_BURST_FACTOR: u32 = 2;
/// Part of `INTAKE_PER_SEC_GLOBAL` kept for light senders; the rest is
/// first come, first served.
pub const INTAKE_RESERVE_PER_SEC: u32 = 1_000;
/// A request draws on the reserve only if its /48 (IPv6) or /24 (IPv4)
/// took in less than this many items per second over the last
/// `INTAKE_LIGHT_WINDOW`.
pub const INTAKE_LIGHT_PER_SEC: u32 = 100;
pub const INTAKE_LIGHT_WINDOW: Duration = Duration::from_secs(10);
/// One-second slots of the usage window.
const LIGHT_SLOTS: usize = INTAKE_LIGHT_WINDOW.as_secs() as usize;

/// Pushes in flight at once, all peers.
pub const MAX_INFLIGHT_PUSHES: usize = 256;
/// Pushes in flight at once per group.
pub const PERMITS_PER_GROUP: u32 = 32;

/// A burst bucket refilled in whole steps, and a sliding window.
struct Quota {
    /// Whole pushes available, and the instant of the last refill step
    /// (kept on a step boundary so that fractions are not lost).
    tokens: u32,
    refilled: Instant,
    /// Instants of the pushes in the last `WINDOW`: at most the window cap,
    /// so memory per entry is bounded.
    window: VecDeque<Instant>,
}

impl Quota {
    fn new(burst: u32, now: Instant) -> Quota {
        Quota {
            tokens: burst,
            refilled: now,
            window: VecDeque::new(),
        }
    }

    /// Whether one more push fits now (refills first, spends nothing).
    fn ready(&mut self, burst: u32, refill: Duration, per_window: usize, now: Instant) -> bool {
        let steps = now.saturating_duration_since(self.refilled).as_secs() / refill.as_secs();
        if steps > 0 {
            let steps = u32::try_from(steps).unwrap_or(u32::MAX);
            self.tokens = self.tokens.saturating_add(steps).min(burst);
            self.refilled += refill * steps;
        }
        if self.tokens == burst {
            // Full bucket: no fraction to carry.
            self.refilled = now;
        }
        while self
            .window
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= WINDOW)
        {
            self.window.pop_front();
        }
        self.tokens > 0 && self.window.len() < per_window
    }

    /// Counts one push (after `ready`).
    fn spend(&mut self, now: Instant) {
        self.tokens -= 1;
        self.window.push_back(now);
    }
}

/// Map of 32-byte keys, ordered by their last use; the least recently used
/// entry is evicted at the cap.
struct Lru<V> {
    map: HashMap<[u8; 32], (V, (Instant, u64))>,
    order: BTreeMap<(Instant, u64), [u8; 32]>,
    /// Breaks ties between uses at the same instant.
    seq: u64,
    max: usize,
}

impl<V> Lru<V> {
    fn new(max: usize) -> Lru<V> {
        Lru {
            map: HashMap::new(),
            order: BTreeMap::new(),
            seq: 0,
            max,
        }
    }

    fn stamp(&mut self, now: Instant) -> (Instant, u64) {
        self.seq += 1;
        (now, self.seq)
    }

    fn get_mut(&mut self, key: &[u8; 32]) -> Option<&mut V> {
        self.map.get_mut(key).map(|(v, _)| v)
    }

    /// Inserts `key` as used `now`, evicting the least recently used entry
    /// if the map is full.
    fn insert(&mut self, key: [u8; 32], v: V, now: Instant) {
        if !self.map.contains_key(&key)
            && self.map.len() >= self.max
            && let Some((_, old)) = self.order.pop_first()
        {
            self.map.remove(&old);
        }
        let stamp = self.stamp(now);
        if let Some((_, was)) = self.map.insert(key, (v, stamp)) {
            self.order.remove(&was);
        }
        self.order.insert(stamp, key);
    }

    /// Marks `key` used `now`.
    fn touch(&mut self, key: &[u8; 32], now: Instant) {
        let stamp = self.stamp(now);
        if let Some((_, at)) = self.map.get_mut(key) {
            self.order.remove(at);
            *at = stamp;
            self.order.insert(stamp, *key);
        }
    }

    /// Drops the entries last used at least `idle` before `now`.
    fn expire(&mut self, idle: Duration, now: Instant) {
        while let Some(entry) = self.order.first_entry() {
            if now.saturating_duration_since(entry.key().0) < idle {
                break;
            }
            let key = entry.remove();
            self.map.remove(&key);
        }
    }

    fn len(&self) -> usize {
        self.map.len()
    }
}

pub struct TokenLimiter {
    /// Ordered by the last allowed push (a refused call does not count).
    entries: Lru<Quota>,
    last_purge: Option<Instant>,
}

impl Default for TokenLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenLimiter {
    pub fn new() -> Self {
        Self::with_max_entries(MAX_ENTRIES)
    }

    /// A limiter tracking at most `max_entries` tokens.
    pub fn with_max_entries(max_entries: usize) -> Self {
        TokenLimiter {
            entries: Lru::new(max_entries),
            last_purge: None,
        }
    }

    /// Number of tracked tokens.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True if a push to `token` is allowed now (and counts it). A new
    /// token is always allowed: at the cap it evicts the least recently
    /// allowed one. A refusal changes nothing. `now` must not go backwards
    /// between calls.
    pub fn allow(&mut self, token: &[u8], now: Instant) -> bool {
        self.purge(now);
        let key = *blake3::hash(token).as_bytes();
        let Some(q) = self.entries.get_mut(&key) else {
            let mut q = Quota::new(BURST, now);
            q.spend(now);
            self.entries.insert(key, q, now);
            return true;
        };
        if !q.ready(BURST, REFILL, PER_WINDOW, now) {
            return false;
        }
        q.spend(now);
        self.entries.touch(&key, now);
        true
    }

    /// Drops tokens not allowed for a `WINDOW`: their bucket is full and
    /// their window empty, so nothing is lost.
    fn purge(&mut self, now: Instant) {
        if self
            .last_purge
            .is_some_and(|p| now.saturating_duration_since(p) < PURGE_EVERY)
        {
            return;
        }
        self.last_purge = Some(now);
        self.entries.expire(WINDOW, now);
    }
}

/// Pushes of each sealed token, keyed by the BLAKE3 hash of its bytes.
pub struct ReplayGuard {
    /// Quota and last push of each sealed token, ordered by last push.
    entries: Lru<(Quota, Instant)>,
    last_purge: Option<Instant>,
}

impl Default for ReplayGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayGuard {
    pub fn new() -> Self {
        Self::with_max_entries(REPLAY_ENTRIES)
    }

    pub fn with_max_entries(max: usize) -> Self {
        ReplayGuard {
            entries: Lru::new(max),
            last_purge: None,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the sealed token hashed `hash` may be pushed now; counts
    /// nothing (`record` does, once the push is decided).
    pub fn allows(&mut self, hash: &[u8; 32], now: Instant) -> bool {
        self.purge(now);
        match self.entries.get_mut(hash) {
            None => true,
            Some((q, last)) => {
                now.saturating_duration_since(*last) >= REPLAY_INTERVAL
                    && q.ready(SEALED_BURST, SEALED_REFILL, SEALED_PER_WINDOW, now)
            }
        }
    }

    /// Counts one push of the sealed token hashed `hash`.
    pub fn record(&mut self, hash: &[u8; 32], now: Instant) {
        match self.entries.get_mut(hash) {
            Some((q, last)) => {
                q.spend(now);
                *last = now;
                self.entries.touch(hash, now);
            }
            None => {
                let mut q = Quota::new(SEALED_BURST, now);
                q.spend(now);
                self.entries.insert(*hash, (q, now), now);
            }
        }
    }

    /// Drops sealed tokens not pushed for a `WINDOW`.
    fn purge(&mut self, now: Instant) {
        if self
            .last_purge
            .is_some_and(|p| now.saturating_duration_since(p) < PURGE_EVERY)
        {
            return;
        }
        self.last_purge = Some(now);
        self.entries.expire(WINDOW, now);
    }
}

/// What becomes of one opened item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Push,
    /// The same sealed token was pushed too recently or too often.
    Replayed,
    /// The device's quota is used up.
    Limited,
}

/// The two per-push limits together: a replay refused spends nothing of the
/// device's quota, a device refusal nothing of the sealed token's.
#[derive(Default)]
pub struct PushGate {
    replay: ReplayGuard,
    tokens: TokenLimiter,
}

impl PushGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decides (and counts) a push of `sealed`, which opened to a token
    /// for the device `apns_token`.
    pub fn admit(&mut self, sealed: &[u8], apns_token: &[u8], now: Instant) -> Verdict {
        let hash = *blake3::hash(sealed).as_bytes();
        if !self.replay.allows(&hash, now) {
            return Verdict::Replayed;
        }
        if !self.tokens.allow(apns_token, now) {
            return Verdict::Limited;
        }
        self.replay.record(&hash, now);
        Verdict::Push
    }
}

/// Per-group token bucket of items, refilled continuously.
struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    /// Items available now, at `per_sec` up to `INTAKE_BURST_FACTOR`
    /// seconds' worth.
    fn refill(&mut self, per_sec: u32, now: Instant) -> f64 {
        let burst = f64::from(per_sec * INTAKE_BURST_FACTOR);
        let earned = now.saturating_duration_since(self.at).as_secs_f64() * f64::from(per_sec);
        self.tokens = (self.tokens + earned).min(burst);
        // A caller whose `now` was read before another's never moves the
        // bucket back (that would earn the same time twice).
        self.at = self.at.max(now);
        self.tokens
    }
}

/// Items taken in by one coarse group, per second, over the last
/// `INTAKE_LIGHT_WINDOW`.
struct Usage {
    slots: [u32; LIGHT_SLOTS],
    /// Second (since `IntakeBudget::epoch`) of the newest slot.
    sec: u64,
}

impl Usage {
    /// Clears the slots of the seconds passed since the newest one.
    fn advance(&mut self, sec: u64) {
        if sec <= self.sec {
            return;
        }
        if sec - self.sec >= LIGHT_SLOTS as u64 {
            self.slots = [0; LIGHT_SLOTS];
        } else {
            for s in self.sec + 1..=sec {
                self.slots[(s % LIGHT_SLOTS as u64) as usize] = 0;
            }
        }
        self.sec = sec;
    }

    fn total(&self) -> u32 {
        self.slots.iter().sum()
    }

    fn add(&mut self, n: u32) {
        let slot = &mut self.slots[(self.sec % LIGHT_SLOTS as u64) as usize];
        *slot = slot.saturating_add(n);
    }
}

/// Items per second of `group`.
fn intake_per_sec(group: &Group) -> u32 {
    match group {
        Group::V4(_) | Group::V6Net64(_) => INTAKE_PER_SEC_64,
        Group::V4Net24(_) | Group::V6Net56(_) => INTAKE_PER_SEC_56,
        Group::V6Net48(_) => INTAKE_PER_SEC_48,
        Group::Node(_) => INTAKE_PER_SEC_NODE,
    }
}

fn full_bucket(per_sec: u32, now: Instant) -> Bucket {
    Bucket {
        tokens: f64::from(per_sec * INTAKE_BURST_FACTOR),
        at: now,
    }
}

pub struct IntakeBudget {
    groups: HashMap<Group, Bucket>,
    /// First-come part of the global budget.
    shared: Bucket,
    /// Part of the global budget for light coarse groups.
    reserve: Bucket,
    /// Recent intake of each coarse group (/48, IPv4 /24).
    usage: HashMap<Group, Usage>,
    epoch: Instant,
    last_purge: Option<Instant>,
}

impl Default for IntakeBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl IntakeBudget {
    pub fn new() -> Self {
        let now = Instant::now();
        IntakeBudget {
            groups: HashMap::new(),
            shared: full_bucket(INTAKE_PER_SEC_GLOBAL - INTAKE_RESERVE_PER_SEC, now),
            reserve: full_bucket(INTAKE_RESERVE_PER_SEC, now),
            usage: HashMap::new(),
            epoch: now,
            last_purge: None,
        }
    }

    /// Number of tracked groups.
    pub fn len(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Takes up to `n` items from the budgets of every group of `groups`
    /// and from the global one: as many as the tightest allows. The global
    /// budget is first come, first served, except its reserve, open only to
    /// a request whose /48 (IPv4: /24) has been light lately. Returns how
    /// many were granted. `now` should not go backwards between calls (a
    /// late `now` is treated as the latest one).
    pub fn take(&mut self, groups: &[Group], n: u32, now: Instant) -> u32 {
        self.purge(now);
        let sec = now.saturating_duration_since(self.epoch).as_secs();
        let coarse = groups
            .iter()
            .find(|g| matches!(g, Group::V6Net48(_) | Group::V4Net24(_)))
            .copied();
        let light = coarse.is_none_or(|c| {
            self.usage.get_mut(&c).is_none_or(|u| {
                u.advance(sec);
                u.total() < INTAKE_LIGHT_PER_SEC * LIGHT_SLOTS as u32
            })
        });
        let shared = self
            .shared
            .refill(INTAKE_PER_SEC_GLOBAL - INTAKE_RESERVE_PER_SEC, now);
        let reserve = self.reserve.refill(INTAKE_RESERVE_PER_SEC, now);
        let mut room = shared + if light { reserve } else { 0.0 };
        for g in groups {
            let per_sec = intake_per_sec(g);
            let b = self
                .groups
                .entry(*g)
                .or_insert_with(|| full_bucket(per_sec, now));
            room = room.min(b.refill(per_sec, now));
        }
        // Whole items only; `room` is within 0..=the largest burst.
        let granted = (room.floor() as u32).min(n);
        let spent = f64::from(granted);
        // The shared part first, the reserve for the rest.
        let from_shared = spent.min(shared.floor());
        self.shared.tokens -= from_shared;
        self.reserve.tokens -= spent - from_shared;
        for g in groups {
            if let Some(b) = self.groups.get_mut(g) {
                b.tokens -= spent;
            }
        }
        if let Some(c) = coarse
            && granted > 0
        {
            let u = self.usage.entry(c).or_insert(Usage {
                slots: [0; LIGHT_SLOTS],
                sec,
            });
            u.advance(sec);
            u.add(granted);
        }
        granted
    }

    /// Drops groups idle long enough for their bucket to be full again.
    fn purge(&mut self, now: Instant) {
        if self
            .last_purge
            .is_some_and(|p| now.saturating_duration_since(p) < PURGE_EVERY)
        {
            return;
        }
        self.last_purge = Some(now);
        self.groups
            .retain(|_, b| now.saturating_duration_since(b.at) < PURGE_EVERY);
        // Usage older than the window counts for nothing.
        let sec = now.saturating_duration_since(self.epoch).as_secs();
        self.usage
            .retain(|_, u| sec.saturating_sub(u.sec) < LIGHT_SLOTS as u64);
    }
}

/// Push permits: a share per group, and a global semaphore (`all`) that a
/// stopping relay drains.
pub struct Permits {
    all: Arc<Semaphore>,
    held: Mutex<HashMap<Group, u32>>,
}

/// One push in flight; its permits come back on drop.
pub struct Permit {
    permits: Arc<Permits>,
    groups: Vec<Group>,
    _all: OwnedSemaphorePermit,
}

impl Permits {
    pub fn new(total: usize) -> Arc<Permits> {
        Arc::new(Permits {
            all: Arc::new(Semaphore::new(total)),
            held: Mutex::default(),
        })
    }

    /// The global semaphore: every permit back means no push in flight.
    pub fn all(&self) -> &Arc<Semaphore> {
        &self.all
    }

    /// A permit for a push from a peer in `groups`, if none of them holds
    /// `PERMITS_PER_GROUP` already and a global one is free.
    pub fn acquire(self: &Arc<Self>, groups: &[Group]) -> Option<Permit> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if groups
            .iter()
            .any(|g| held.get(g).is_some_and(|n| *n >= PERMITS_PER_GROUP))
        {
            return None;
        }
        let all = self.all.clone().try_acquire_owned().ok()?;
        for g in groups {
            *held.entry(*g).or_insert(0) += 1;
        }
        Some(Permit {
            permits: self.clone(),
            groups: groups.to_vec(),
            _all: all,
        })
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut held = self
            .permits
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for g in &self.groups {
            if let Some(n) = held.get_mut(g) {
                *n -= 1;
                if *n == 0 {
                    held.remove(g);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv6Addr};

    use barking_proto::NodeId;

    use super::*;
    use crate::groups::groups;

    #[test]
    fn six_in_a_row_then_one_per_ten_seconds() {
        let mut l = TokenLimiter::new();
        let t0 = Instant::now();
        for i in 0..6 {
            assert!(l.allow(b"tok", t0), "burst {i}");
        }
        assert!(!l.allow(b"tok", t0));
        assert!(!l.allow(b"tok", t0 + Duration::from_secs(9)));
        assert!(l.allow(b"tok", t0 + Duration::from_secs(10)));
        assert!(!l.allow(b"tok", t0 + Duration::from_secs(10)));
        assert!(!l.allow(b"tok", t0 + Duration::from_secs(19)));
        assert!(l.allow(b"tok", t0 + Duration::from_secs(20)));
    }

    #[test]
    fn sixty_per_hour_cap() {
        let mut l = TokenLimiter::new();
        let t0 = Instant::now();
        // One push every 10 s is within the bucket rate: 60 pass in 590 s.
        for i in 0..60u64 {
            assert!(
                l.allow(b"tok", t0 + Duration::from_secs(10 * i)),
                "push {i}"
            );
        }
        // The bucket has refilled but the hour window is full.
        assert!(!l.allow(b"tok", t0 + Duration::from_secs(600)));
        assert!(!l.allow(b"tok", t0 + Duration::from_secs(3599)));
        // The first push leaves the window after an hour.
        assert!(l.allow(b"tok", t0 + Duration::from_secs(3600)));
        assert!(!l.allow(b"tok", t0 + Duration::from_secs(3600)));
    }

    #[test]
    fn tokens_are_independent() {
        let mut l = TokenLimiter::new();
        let t0 = Instant::now();
        for _ in 0..6 {
            assert!(l.allow(b"a", t0));
        }
        assert!(!l.allow(b"a", t0));
        assert!(l.allow(b"b", t0));
    }

    /// F1, F33: junk tokens filling the table never lock a real device out.
    #[test]
    fn full_table_admits_new_token_by_evicting_lru() {
        assert_eq!(MAX_ENTRIES, 1_000_000);
        let mut l = TokenLimiter::new();
        let t0 = Instant::now();
        for i in 0..MAX_ENTRIES as u32 {
            assert!(l.allow(&i.to_le_bytes(), t0), "junk {i}");
        }
        assert_eq!(l.len(), MAX_ENTRIES);
        let t1 = t0 + Duration::from_secs(1);
        assert!(l.allow(b"a real device token", t1));
        assert_eq!(l.len(), MAX_ENTRIES);
        // The first junk token, least recently allowed, was evicted: it
        // starts again with a fresh quota (and evicts the next one).
        for _ in 0..6 {
            assert!(l.allow(&0u32.to_le_bytes(), t1));
        }
        assert_eq!(l.len(), MAX_ENTRIES);
    }

    #[test]
    fn refused_call_does_not_refresh() {
        let mut l = TokenLimiter::with_max_entries(2);
        let t0 = Instant::now();
        for _ in 0..6 {
            assert!(l.allow(b"a", t0));
        }
        assert!(l.allow(b"b", t0 + Duration::from_secs(1)));
        // Refused: "a" is not made recent by asking.
        assert!(!l.allow(b"a", t0 + Duration::from_secs(2)));
        // Full table: "a" (last allowed at t0) goes, not "b".
        assert!(l.allow(b"c", t0 + Duration::from_secs(3)));
        assert_eq!(l.len(), 2);
        // "b" kept its count: 5 more, then refused.
        for _ in 0..5 {
            assert!(l.allow(b"b", t0 + Duration::from_secs(3)));
        }
        assert!(!l.allow(b"b", t0 + Duration::from_secs(3)));
    }

    #[test]
    fn default_entry_cap() {
        assert_eq!(TokenLimiter::new().entries.max, MAX_ENTRIES);
    }

    #[test]
    fn idle_entries_are_purged() {
        let mut l = TokenLimiter::new();
        let t0 = Instant::now();
        l.allow(b"a", t0);
        l.allow(b"b", t0);
        assert_eq!(l.len(), 2);
        l.allow(b"c", t0 + Duration::from_secs(3601));
        assert_eq!(l.len(), 1);
    }

    fn v4(last: u8) -> IpAddr {
        IpAddr::from([192, 0, 2, last])
    }

    /// An address of the /64 number `n` of the /48 `2001:db8::/48`: its
    /// /56 is `n / 256`.
    fn net64(n: u16) -> IpAddr {
        IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, n, 0, 0, 0, 1))
    }

    /// `per_56` /64 in each of the /56 `0..n56` of `2001:db8::/48`.
    fn spread(n56: u16, per_56: u16) -> Vec<u16> {
        (0..n56)
            .flat_map(|a| (0..per_56).map(move |b| a * 256 + b))
            .collect()
    }

    #[test]
    fn intake_values_follow_the_spec() {
        assert_eq!(
            (
                INTAKE_PER_SEC_64,
                INTAKE_PER_SEC_56,
                INTAKE_PER_SEC_48,
                INTAKE_PER_SEC_NODE,
                INTAKE_PER_SEC_GLOBAL,
                INTAKE_BURST_FACTOR,
            ),
            (200, 400, 800, 200, 4_000, 2)
        );
        assert_eq!(
            (
                INTAKE_RESERVE_PER_SEC,
                INTAKE_LIGHT_PER_SEC,
                INTAKE_LIGHT_WINDOW
            ),
            (1_000, 100, Duration::from_secs(10))
        );
    }

    #[test]
    fn intake_burst_then_rate() {
        let mut b = IntakeBudget::new();
        let t0 = Instant::now();
        let g = groups(v4(1), None);
        assert_eq!(b.take(&g, 300, t0), 300);
        assert_eq!(b.take(&g, 300, t0), 100);
        assert_eq!(b.take(&g, 10, t0), 0);
        // 200 items per second come back, never more than the burst.
        assert_eq!(b.take(&g, 300, t0 + Duration::from_millis(500)), 100);
        assert_eq!(b.take(&g, 1000, t0 + Duration::from_secs(60)), 400);
    }

    #[test]
    fn intake_budgets_are_per_peer_and_per_24() {
        let mut b = IntakeBudget::new();
        let t0 = Instant::now();
        assert_eq!(b.take(&groups(v4(1), None), 400, t0), 400);
        assert_eq!(b.take(&groups(v4(1), None), 1, t0), 0);
        assert_eq!(b.take(&groups(v4(2), None), 400, t0), 400);
        // The /24 (800 in a burst) is used up.
        assert_eq!(b.take(&groups(v4(3), None), 400, t0), 0);
        let other = IpAddr::from([198, 51, 100, 1]);
        assert_eq!(b.take(&groups(other, None), 400, t0), 400);
    }

    #[test]
    fn intake_per_node_whatever_the_address() {
        let mut b = IntakeBudget::new();
        let t0 = Instant::now();
        let node = Some(NodeId([1; 32]));
        assert_eq!(b.take(&groups(v4(1), node), 400, t0), 400);
        let other = IpAddr::from([198, 51, 100, 1]);
        assert_eq!(b.take(&groups(other, node), 400, t0), 0);
    }

    /// F4: many /64 of one prefix share the budgets of their /56 and /48.
    #[test]
    fn intake_capped_per_56_and_48() {
        let secs = 10u32;
        let steps = secs * 10;
        let run = |nets: Vec<u16>| {
            let mut b = IntakeBudget::new();
            let t0 = Instant::now();
            let mut total = 0u32;
            for step in 0..=steps {
                let now = t0 + Duration::from_millis(100) * step;
                for n in &nets {
                    total += b.take(&groups(net64(*n), None), 200, now);
                }
            }
            total
        };
        // 4 /56 of one /48, 64 /64 each: 4 × 400/s through the /56 caps, so
        // only the /48 holds them to its burst, then 800 items/s.
        let total = run(spread(4, 64));
        assert!(total <= 2 * 800 + 800 * secs, "{total}");
        assert!(total >= 800 * secs, "{total}");
        // 256 /64 of one /56: at most its burst, then 400 items/s.
        let total = run(spread(1, 256));
        assert!(total <= 2 * 400 + 400 * secs, "{total}");
        assert!(total >= 400 * secs, "{total}");
    }

    /// F35: all groups together never get past the global budget.
    #[test]
    fn intake_capped_globally() {
        let mut b = IntakeBudget::new();
        let t0 = Instant::now();
        let mut total = 0u32;
        for step in 0..=100u32 {
            let now = t0 + Duration::from_millis(100) * step;
            for i in 0..=255u8 {
                let g = groups(IpAddr::from([10, i, 0, 1]), Some(NodeId([i; 32])));
                total += b.take(&g, 400, now);
            }
        }
        assert!(total <= 2 * 4_000 + 4_000 * 10, "{total}");
        assert!(total >= 4_000 * 10, "{total}");
    }

    /// One actor with a few /48 and many nodes cannot take the whole
    /// global budget: a light /48 still gets its wakes through.
    #[test]
    fn light_group_gets_through_heavy_prefixes() {
        let mut b = IntakeBudget::new();
        let t0 = Instant::now();
        let heavy = |p: u16, i: u16| {
            let ip = IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, p, i * 256, 0, 0, 0, 1));
            groups(ip, Some(NodeId([(p * 8 + i) as u8; 32])))
        };
        let light = groups(
            IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb9, 0, 0, 0, 0, 0, 1)),
            Some(NodeId([0xEE; 32])),
        );
        let (mut asked, mut got) = (0, 0);
        for step in 0..=100u32 {
            let now = t0 + Duration::from_millis(100) * step;
            // 5 heavy /48, 4 /56 and 4 nodes each: 5 × 800/s wanted, more
            // than the shared 3 000/s.
            for p in 1..=5 {
                for i in 0..4 {
                    b.take(&heavy(p, i), 200, now);
                }
            }
            // After the first second, the shared part is gone at each step.
            if step >= 10 {
                asked += 5;
                got += b.take(&light, 5, now);
            }
        }
        assert_eq!(got, asked);
    }

    #[test]
    fn idle_intake_entries_are_purged() {
        let mut b = IntakeBudget::new();
        let t0 = Instant::now();
        b.take(&groups(v4(1), None), 1, t0);
        b.take(&groups(v4(2), None), 1, t0);
        // Two addresses and their /24.
        assert_eq!(b.len(), 3);
        b.take(&groups(v4(3), None), 1, t0 + Duration::from_secs(61));
        assert_eq!(b.len(), 2);
    }

    /// F34: one address group, or one node, holds at most 32 permits.
    #[test]
    fn one_group_holds_at_most_32_permits() {
        assert_eq!((PERMITS_PER_GROUP, MAX_INFLIGHT_PUSHES), (32, 256));
        let p = Permits::new(MAX_INFLIGHT_PUSHES);
        let node = |b: u8| Some(NodeId([b; 32]));
        let g = groups(v4(1), node(1));
        let mut held: Vec<Permit> = (0..32).map(|_| p.acquire(&g).unwrap()).collect();
        assert!(p.acquire(&g).is_none());
        // Same /24, other node: the /24 is full too.
        assert!(p.acquire(&groups(v4(2), node(2))).is_none());
        // Same node, other address: the node is full.
        assert!(
            p.acquire(&groups(IpAddr::from([198, 51, 100, 1]), node(1)))
                .is_none()
        );
        // One /48 for /64 of four /56 (16 each), each its own node: 32 in
        // all, not 32 per /56.
        let in_48: Vec<Permit> = spread(4, 16)
            .into_iter()
            .enumerate()
            .filter_map(|(i, n)| p.acquire(&groups(net64(n), Some(NodeId([10 + i as u8; 32])))))
            .collect();
        assert_eq!(in_48.len(), 32);
        held.pop();
        assert!(p.acquire(&g).is_some());
        // Released on drop.
        drop(held);
        assert!(p.acquire(&g).is_some());
    }

    #[test]
    fn permits_are_capped_globally() {
        let p = Permits::new(MAX_INFLIGHT_PUSHES);
        let mut held = Vec::new();
        for i in 0..=255u8 {
            let g = groups(IpAddr::from([10, i, 0, 1]), Some(NodeId([i; 32])));
            while let Some(x) = p.acquire(&g) {
                held.push(x);
            }
        }
        assert_eq!(held.len(), MAX_INFLIGHT_PUSHES);
    }

    #[test]
    fn replay_values_follow_the_spec() {
        assert_eq!(REPLAY_ENTRIES, 1_000_000);
        assert_eq!(REPLAY_INTERVAL, Duration::from_secs(60));
        assert_eq!((SEALED_BURST, SEALED_PER_WINDOW), (2, 20));
    }

    /// F16: the same sealed token is pushed at most once a minute.
    #[test]
    fn same_sealed_token_replayed_within_60s_pushed_once() {
        let mut g = PushGate::new();
        let t0 = Instant::now();
        assert_eq!(g.admit(b"sealed A", b"device", t0), Verdict::Push);
        let t = t0 + Duration::from_secs(59);
        assert_eq!(g.admit(b"sealed A", b"device", t), Verdict::Replayed);
        // Another sealed token of the device is not a replay.
        assert_eq!(g.admit(b"sealed B", b"device", t), Verdict::Push);
        let t = t0 + Duration::from_secs(60);
        assert_eq!(g.admit(b"sealed A", b"device", t), Verdict::Push);
    }

    /// F16: one sealed token takes at most 2 of the device's 6 burst wakes,
    /// and 20 of its 60 an hour.
    #[test]
    fn one_token_cannot_drain_device_quota() {
        let mut g = PushGate::new();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert_eq!(g.admit(b"A", b"device", at(0)), Verdict::Push);
        assert_eq!(g.admit(b"A", b"device", at(60)), Verdict::Push);
        // Third wake of the same token in a burst: refused...
        assert_eq!(g.admit(b"A", b"device", at(120)), Verdict::Replayed);
        // ...while another token of the same device goes through.
        assert_eq!(g.admit(b"B", b"device", at(120)), Verdict::Push);
        // Over an hour, at most 20 for one token.
        let mut g = PushGate::new();
        let pushed = (0..60u64)
            .filter(|i| g.admit(b"A", b"device", at(60 * i)) == Verdict::Push)
            .count();
        assert!(pushed <= 20, "{pushed}");
        // A replay refused costs the device nothing; a device refusal costs
        // the token nothing.
        let mut g = PushGate::new();
        for i in 0..6u8 {
            assert_eq!(g.admit(&[i], b"device", t0), Verdict::Push);
        }
        assert_eq!(g.admit(b"A", b"device", t0), Verdict::Limited);
        assert_eq!(g.admit(b"A", b"device", at(10)), Verdict::Push);
    }

    #[test]
    fn replay_table_evicts_least_recent() {
        let mut r = ReplayGuard::with_max_entries(2);
        let t0 = Instant::now();
        let h = |b: u8| [b; 32];
        r.record(&h(1), t0);
        r.record(&h(2), t0 + Duration::from_secs(1));
        r.record(&h(3), t0 + Duration::from_secs(2));
        assert_eq!(r.len(), 2);
        // 1 was evicted: not a replay any more.
        assert!(r.allows(&h(1), t0 + Duration::from_secs(3)));
        assert!(!r.allows(&h(2), t0 + Duration::from_secs(3)));
    }
}
