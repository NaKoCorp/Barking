//! Wake subscriptions of this device: which nodes hold a subscription for
//! which of my mailboxes, planned over a seven-day horizon (spec §5), and
//! for which mailboxes where a message I sent awaits its ack (`Acks`).
//!
//! Everything here is pure: [`plan_push`] compares the persisted
//! [`PushState`] with the mailboxes wanted and the nodes responsible for each
//! (given by the caller), and says what to subscribe, unsubscribe and forget.
//! Sending the requests and recording their outcome is the caller's job.
//! The state lives in the core's encrypted database
//! (`Core::transport_state("push")`), never in the clear.

use std::collections::{BTreeMap, HashSet};

use barking_core::mailbox::day_of;
use barking_core::{Core, CoreError};
use barking_packet::{DEFAULT_TTL_SECS, MailboxId};
use barking_proto::NodeId;
use barking_proto::push::{
    ApnsEnv, RelayRef, SEAL_PUBLIC_LEN, SubKind, Subscription, WakeReason, WakeToken, cancel_hash,
    relay_public_ok, seal,
};
use rand_core::{CryptoRng, Rng};
use serde::{Deserialize, Serialize};

/// Days ahead of today whose mailboxes are subscribed.
pub const HORIZON_DAYS: u32 = 7;
/// Nodes subscribed per mailbox: with `CLIENT_COPIES` (3) first copies on the
/// five responsibles, 3 + 3 > 5 guarantees that a sender and a recipient who
/// agree on the responsibles share a node, so the first wake-up does not wait
/// for replication between nodes (spec §1, §5.2).
pub const WAKE_NODES: usize = 3;
/// Key of the state in the core's database.
pub const PUSH_STATE_KEY: &str = "push";
/// How long a node that did not wake is left out of the plan.
pub const NO_WAKE_SECS: u64 = 86_400;

/// Version of the encoding. This format reads, and `FORMAT_3`; any other
/// value (the formats 1 and 2 of earlier versions included) reads as no
/// state. Frozen: any change to `Stored` or to what follows it must bump
/// `FORMAT` (`push_state_golden_bytes` holds its bytes).
///
/// Downgrade, accepted: an app from before format 4 reads it as no state. It
/// subscribes again, but the cancel secrets are lost: what the nodes hold
/// stays there until it expires (`expires_day`), beside the new
/// subscriptions, and may wake the device twice until then.
const FORMAT: u8 = 4;
/// The previous format: `Stored` alone, without `PushState::leaving`.
const FORMAT_3: u8 = 3;
/// Domain of the APNs collapse label (see `PushState::collapse_for`).
const COLLAPSE_DOMAIN: &[u8] = b"barking/v1/apns-collapse";

/// What the relay and the sealing key are, and the device token to wake.
///
/// `seal_public` is the relay's hybrid sealing key (`x25519_pub || mlkem_ek`,
/// `SEAL_PUBLIC_LEN` bytes). Build one from outside input only after
/// `relay_public_ok`: `build_subscription` seals to it and `seal` panics on
/// a key that fails it. `seal_key_id` names that key at the relay; v3 key ids
/// must not reuse v2 ids.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushConfig {
    pub relay: RelayRef,
    #[serde(with = "seal_public_bytes")]
    pub seal_public: Box<[u8; SEAL_PUBLIC_LEN]>,
    pub seal_key_id: u8,
    pub apns_token: Vec<u8>,
    pub env: ApnsEnv,
}

/// Serde has no `[u8; 1216]` impl: a tuple of `SEAL_PUBLIC_LEN` bytes, which
/// postcard writes without a length prefix.
mod seal_public_bytes {
    use std::fmt;

    use barking_proto::push::SEAL_PUBLIC_LEN;
    use serde::de::{Error, SeqAccess, Visitor};
    use serde::ser::SerializeTuple;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        bytes: &[u8; SEAL_PUBLIC_LEN],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let mut t = s.serialize_tuple(SEAL_PUBLIC_LEN)?;
        for b in bytes {
            t.serialize_element(b)?;
        }
        t.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Box<[u8; SEAL_PUBLIC_LEN]>, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Box<[u8; SEAL_PUBLIC_LEN]>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "{SEAL_PUBLIC_LEN} bytes")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Box::new([0u8; SEAL_PUBLIC_LEN]);
                for (i, slot) in out.iter_mut().enumerate() {
                    *slot = seq
                        .next_element()?
                        .ok_or_else(|| A::Error::invalid_length(i, &self))?;
                }
                Ok(out)
            }
        }
        d.deserialize_tuple(SEAL_PUBLIC_LEN, V)
    }
}

/// Key of the configuration in the core's database.
pub const PUSH_CONFIG_KEY: &str = "push-config";
/// Version of the stored configuration. Frozen: any change to `PushConfig`
/// must bump it (`push_config_golden_bytes` holds its bytes). Only this
/// format reads: any other reads as push off
/// (`push_config_unknown_format_is_absent`), and the app sets the
/// configuration again at its next launch.
const CONFIG_FORMAT: u8 = 2;

impl PushConfig {
    /// Reads the configuration the app set (`None`: push off). An unreadable
    /// one, of another format, or whose sealing key fails `relay_public_ok`
    /// reads as push off: the next sync cancels what it held, the app sets it
    /// again at its next launch.
    pub fn load(core: &Core) -> Result<Option<PushConfig>, CoreError> {
        let bytes = core.transport_state(PUSH_CONFIG_KEY)?.unwrap_or_default();
        if bytes.is_empty() {
            return Ok(None);
        }
        let cfg = match bytes.split_first() {
            Some((&CONFIG_FORMAT, rest)) => postcard::from_bytes::<PushConfig>(rest)
                .ok()
                .filter(|cfg| relay_public_ok(&cfg.seal_public)),
            _ => None,
        };
        if cfg.is_none() {
            tracing::warn!("unreadable push config: push off");
        }
        Ok(cfg)
    }

    /// Writes `cfg` to the core's encrypted database (`None`: push off).
    pub fn store(core: &mut Core, cfg: Option<&PushConfig>) -> Result<(), CoreError> {
        let mut bytes = Vec::new();
        if let Some(cfg) = cfg {
            bytes.push(CONFIG_FORMAT);
            bytes.extend(postcard::to_allocvec(cfg).expect("a push config always encodes"));
        }
        core.set_transport_state(PUSH_CONFIG_KEY, &bytes)
    }

    /// The configuration a sync subscribes with: `None` when the user turned
    /// instant notifications off, else what the app set (`load`).
    pub fn effective(core: &Core) -> Result<Option<PushConfig>, CoreError> {
        if !PushPrefs::load(core)?.instant {
            return Ok(None);
        }
        PushConfig::load(core)
    }
}

/// How much of a message a notification shows.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Preview {
    #[default]
    NameAndText = 0,
    NameOnly = 1,
    Generic = 2,
}

/// The user's notification preferences on this device.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PushPrefs {
    /// Instant notifications on: the sync subscribes to push.
    pub instant: bool,
    pub preview: Preview,
    /// When a push last woke the app (Unix seconds), if ever.
    pub last_wake: Option<u64>,
    /// Notify a new contact request (on by default).
    pub invites: bool,
}

impl Default for PushPrefs {
    fn default() -> Self {
        PushPrefs {
            instant: true,
            preview: Preview::default(),
            last_wake: None,
            invites: true,
        }
    }
}

/// Key of the preferences in the core's database.
pub const PUSH_PREFS_KEY: &str = "push-prefs";
/// Version of the stored preferences. Frozen: any change to `PushPrefs` must
/// bump it (`push_prefs_golden_bytes` holds its bytes). Only this format
/// reads: any other reads as the defaults.
const PREFS_FORMAT: u8 = 2;

impl PushPrefs {
    /// Reads the preferences; absent, unreadable or of another format, they
    /// read as the defaults.
    pub fn load(core: &Core) -> Result<PushPrefs, CoreError> {
        let bytes = core.transport_state(PUSH_PREFS_KEY)?.unwrap_or_default();
        if bytes.is_empty() {
            return Ok(PushPrefs::default());
        }
        let prefs = match bytes.split_first() {
            Some((&PREFS_FORMAT, rest)) => postcard::from_bytes(rest).ok(),
            _ => None,
        };
        Ok(prefs.unwrap_or_else(|| {
            tracing::warn!("unreadable push prefs: defaults");
            PushPrefs::default()
        }))
    }

    /// Writes the preferences to the core's encrypted database.
    pub fn store(&self, core: &mut Core) -> Result<(), CoreError> {
        let mut bytes = vec![PREFS_FORMAT];
        bytes.extend(postcard::to_allocvec(self).expect("push prefs always encode"));
        core.set_transport_state(PUSH_PREFS_KEY, &bytes)
    }
}

/// Subscriptions held for one mailbox and one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxSubs {
    /// Day of the mailbox.
    pub day: u32,
    /// Nodes holding a subscription, with the secret that cancels it.
    pub nodes: Vec<(NodeId, [u8; 32])>,
}

/// Subscriptions kept between runs. `Debug` leaves out the secrets: the
/// label key, and the subscriptions' cancel secrets (counted only).
#[derive(Clone, PartialEq, Eq)]
pub struct PushState {
    /// BLAKE3 of the encoded `PushConfig` the subscriptions were made with;
    /// `None` when push is off.
    pub config_hash: Option<[u8; 32]>,
    /// 32 random bytes, made once per device and kept: the key of the APNs
    /// collapse labels (`collapse_for`). Never leaves the device.
    pub label_key: [u8; 32],
    /// By mailbox and kind: the two kinds of a mailbox are distinct
    /// subscriptions on the node, with their own secrets.
    pub subs: BTreeMap<(MailboxId, SubKind), BoxSubs>,
    /// Subscriptions to cancel, until their node acknowledges it: of a
    /// mailbox no longer wanted or a node no longer chosen, or made with an
    /// earlier configuration. The node may still hold them, so they are
    /// kept, and their cancel sent again by each sync, until it is
    /// acknowledged or they expire (`expires_day`). A node may be here and
    /// in `subs` for one mailbox and kind, and here more than once (one
    /// configuration after the other): each subscription has its own secret.
    /// Bounded: a node that does not take its cancels gets no subscription.
    pub leaving: BTreeMap<(MailboxId, SubKind), BoxSubs>,
    /// End of the time a node is left out, by node.
    pub no_wake: BTreeMap<NodeId, u64>,
}

impl std::fmt::Debug for PushState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushState")
            .field("config_hash", &self.config_hash)
            .field("label_key", &"<redacted>")
            .field("subs", &self.subs.len())
            .field("leaving", &self.leaving.len())
            .field("no_wake", &self.no_wake)
            .finish()
    }
}

impl Default for PushState {
    /// An empty state with a fresh random label key.
    fn default() -> Self {
        let mut label_key = [0u8; 32];
        rand::rng().fill_bytes(&mut label_key);
        PushState {
            config_hash: None,
            label_key,
            subs: BTreeMap::new(),
            leaving: BTreeMap::new(),
            no_wake: BTreeMap::new(),
        }
    }
}

/// Mailbox, kind, day, nodes with their cancel secret.
type StoredBox = (MailboxId, SubKind, u32, Vec<(NodeId, [u8; 32])>);

/// The start of the stored state, all of it in `FORMAT_3`; `FORMAT` adds
/// `leaving` after it, as a `Vec<StoredBox>`.
#[derive(Serialize, Deserialize)]
struct Stored {
    format: u8,
    config_hash: Option<[u8; 32]>,
    label_key: [u8; 32],
    subs: Vec<StoredBox>,
    no_wake: Vec<(NodeId, u64)>,
}

/// What a run has to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PushPlan {
    pub subscribe: Vec<(MailboxId, SubKind, NodeId)>,
    pub unsubscribe: Vec<(MailboxId, SubKind, NodeId, [u8; 32])>,
    /// Entries to take out of `subs` (`PushState::set_aside`): no longer
    /// wanted, or expired.
    pub forget: Vec<(MailboxId, SubKind)>,
}

impl PushState {
    /// Nodes holding at least one of this device's current subscriptions:
    /// the only ones `Info` names the push relay to (the others learn
    /// nothing of it, nor does a node that only has some `leaving`: they may
    /// name an earlier relay).
    pub fn subscribed_nodes(&self) -> HashSet<NodeId> {
        self.subs
            .values()
            .flat_map(|b| b.nodes.iter().map(|(n, _)| *n))
            .collect()
    }

    /// Every subscription a node may still hold for this device.
    pub fn held(&self) -> impl Iterator<Item = (&(MailboxId, SubKind), &BoxSubs)> {
        self.subs.iter().chain(&self.leaving)
    }

    /// Nodes that still owe the cancel of a subscription.
    pub fn owing_nodes(&self) -> HashSet<NodeId> {
        self.leaving
            .values()
            .flat_map(|b| b.nodes.iter().map(|(n, _)| *n))
            .collect()
    }

    /// Carries out what `plan` says to cancel and forget, and the switch to
    /// `cfg` when it changed: every subscription to cancel goes from `subs`
    /// to `leaving`, whose cancels the caller then sends. Expired ones go.
    pub fn apply_plan(&mut self, plan: &PushPlan, cfg: Option<&PushConfig>, today: u32) {
        self.leaving
            .retain(|(_, kind), b| expires_day(b.day, *kind) >= today);
        if cfg.is_none() || self.config_hash != cfg.map(PushState::config_hash_of) {
            self.apply_config(cfg, today);
            return;
        }
        for key in &plan.forget {
            self.set_aside(key, today);
        }
        // Those of an entry still wanted, node by node.
        for &(mailbox, kind, node, secret) in &plan.unsubscribe {
            let key = (mailbox, kind);
            let Some(b) = self.subs.get_mut(&key) else {
                continue;
            };
            b.nodes.retain(|(n, _)| *n != node);
            let day = b.day;
            if b.nodes.is_empty() {
                self.subs.remove(&key);
            }
            self.leave(key, day, vec![(node, secret)]);
        }
    }

    fn leave(&mut self, key: (MailboxId, SubKind), day: u32, nodes: Vec<(NodeId, [u8; 32])>) {
        self.leaving
            .entry(key)
            .or_insert_with(|| BoxSubs {
                day,
                nodes: Vec::new(),
            })
            .nodes
            .extend(nodes);
    }

    /// Takes the entry `key` out of `subs`: what a node may still hold of it
    /// on day `today` goes to `leaving`.
    pub fn set_aside(&mut self, key: &(MailboxId, SubKind), today: u32) {
        let Some(b) = self.subs.remove(key) else {
            return;
        };
        if b.nodes.is_empty() || expires_day(b.day, key.1) < today {
            return;
        }
        self.leave(*key, b.day, b.nodes);
    }

    /// Reads the state. A missing or undecodable one gives an empty state; a
    /// storage read error is returned, so that the caller never plans from an
    /// empty state over real subscriptions (it would lose their cancel
    /// secrets).
    pub fn load(core: &Core) -> Result<PushState, CoreError> {
        Ok(match core.transport_state(PUSH_STATE_KEY)? {
            Some(bytes) => PushState::decode(&bytes).unwrap_or_else(|| {
                tracing::warn!("unreadable push state: starting from an empty one");
                PushState::default()
            }),
            None => PushState::default(),
        })
    }

    /// Writes the state to the core's encrypted database.
    pub fn save(&self, core: &mut Core) -> Result<(), CoreError> {
        core.set_transport_state(PUSH_STATE_KEY, &self.encode())
    }

    /// Postcard encoding of the state.
    pub fn encode(&self) -> Vec<u8> {
        let boxes = |subs: &BTreeMap<(MailboxId, SubKind), BoxSubs>| -> Vec<StoredBox> {
            subs.iter()
                .map(|((m, k), b)| (*m, *k, b.day, b.nodes.clone()))
                .collect()
        };
        let stored = Stored {
            format: FORMAT,
            config_hash: self.config_hash,
            label_key: self.label_key,
            subs: boxes(&self.subs),
            no_wake: self.no_wake.iter().map(|(n, t)| (*n, *t)).collect(),
        };
        // A tuple is written as its fields one after the other.
        postcard::to_allocvec(&(stored, boxes(&self.leaving))).expect("a push state always encodes")
    }

    /// Rebuilds a state from `encode` output; `None` if unreadable or of
    /// another format.
    pub fn decode(bytes: &[u8]) -> Option<PushState> {
        // `format` comes first, and postcard writes a `u8` as one byte.
        let format = *bytes.first()?;
        if format != FORMAT && format != FORMAT_3 {
            return None;
        }
        let (s, rest) = postcard::take_from_bytes::<Stored>(bytes).ok()?;
        let leaving: Vec<StoredBox> = if format == FORMAT_3 {
            Vec::new()
        } else {
            postcard::from_bytes(rest).ok()?
        };
        let boxes = |stored: Vec<StoredBox>| {
            stored
                .into_iter()
                .map(|(m, kind, day, nodes)| ((m, kind), BoxSubs { day, nodes }))
                .collect()
        };
        Some(PushState {
            config_hash: s.config_hash,
            label_key: s.label_key,
            subs: boxes(s.subs),
            leaving: boxes(leaving),
            no_wake: s.no_wake.into_iter().collect(),
        })
    }

    /// Hash identifying a configuration (see `config_hash`).
    pub fn config_hash_of(cfg: &PushConfig) -> [u8; 32] {
        let bytes = postcard::to_allocvec(cfg).expect("a push config always encodes");
        *blake3::hash(&bytes).as_bytes()
    }

    /// Switches to `cfg` (`None`: push off) on day `today`: stores its hash
    /// and empties `subs`, what a node may still hold going to `leaving`
    /// (`set_aside`). Call it before recording the new subscriptions.
    pub fn apply_config(&mut self, cfg: Option<&PushConfig>, today: u32) {
        self.config_hash = cfg.map(PushState::config_hash_of);
        let keys: Vec<_> = self.subs.keys().copied().collect();
        for key in &keys {
            self.set_aside(key, today);
        }
    }

    /// APNs collapse label for a wake of `reason` on `day`:
    /// `BLAKE3-keyed(label_key, "barking/v1/apns-collapse" || reason || day LE)`
    /// truncated to 16 bytes. The mailbox does not enter it, so Apple sees at
    /// most one label per reason and per day on this device, never one per
    /// conversation; the key differs per device, so labels do not link
    /// devices either.
    pub fn collapse_for(&self, reason: WakeReason, day: u32) -> [u8; 16] {
        let mut hasher = blake3::Hasher::new_keyed(&self.label_key);
        hasher.update(COLLAPSE_DOMAIN);
        hasher.update(&[reason as u8]);
        hasher.update(&day.to_le_bytes());
        let mut label = [0u8; 16];
        label.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
        label
    }

    /// `node` accepted the subscription of `mailbox` for `kind`; `secret`
    /// cancels it.
    pub fn note_subscribed(
        &mut self,
        mailbox: MailboxId,
        kind: SubKind,
        day: u32,
        node: NodeId,
        secret: [u8; 32],
    ) {
        let b = self.subs.entry((mailbox, kind)).or_insert_with(|| BoxSubs {
            day,
            nodes: Vec::new(),
        });
        match b.nodes.iter_mut().find(|(n, _)| *n == node) {
            Some(entry) => entry.1 = secret,
            None => b.nodes.push((node, secret)),
        }
    }

    /// The subscription of `mailbox` for `kind` on `node` that `secret`
    /// cancels is cancelled (or gone).
    pub fn note_unsubscribed(
        &mut self,
        mailbox: &MailboxId,
        kind: SubKind,
        node: &NodeId,
        secret: &[u8; 32],
    ) {
        let key = (*mailbox, kind);
        for subs in [&mut self.subs, &mut self.leaving] {
            if let Some(b) = subs.get_mut(&key) {
                b.nodes.retain(|(n, s)| n != node || s != secret);
                if b.nodes.is_empty() {
                    subs.remove(&key);
                }
            }
        }
    }

    /// Forgets every subscription held on `node` (it was blocked), without
    /// unsubscribing: they expire by themselves. Entries left without a
    /// node go; the next plan subscribes elsewhere.
    pub fn forget_node(&mut self, node: &NodeId) {
        for subs in [&mut self.subs, &mut self.leaving] {
            subs.retain(|_, b| {
                b.nodes.retain(|(n, _)| n != node);
                !b.nodes.is_empty()
            });
        }
        self.no_wake.remove(node);
    }

    /// `node` refused or did not take a subscription: left out for
    /// `NO_WAKE_SECS`. Ended exclusions are pruned.
    pub fn note_no_wake(&mut self, node: NodeId, now: u64) {
        self.no_wake.retain(|_, until| *until > now);
        self.no_wake.insert(node, now.saturating_add(NO_WAKE_SECS));
    }

    fn left_out(&self, node: &NodeId, now: u64) -> bool {
        self.no_wake.get(node).is_some_and(|until| *until > now)
    }
}

/// `ranked` (best first) with the nodes known to speak a protocol older
/// than 4 (`short`) moved last, and kept only as far as needed to reach
/// `WAKE_NODES`. Such a node never holds a 7-day packet (deposits skip
/// it), so it would never wake for one; it only fills in when too few
/// newer responsibles are known. A node not met yet counts as newer.
///
/// The nodes that owe a cancel (`owing`) go last of all and do not count: one
/// that never acknowledges it is replaced at each run, by an older node if
/// need be, which must then stay in the list at the next.
pub fn prefer_long_lived(
    ranked: Vec<NodeId>,
    short: &HashSet<NodeId>,
    owing: &HashSet<NodeId>,
) -> Vec<NodeId> {
    let (mut last, ranked): (Vec<NodeId>, Vec<NodeId>) =
        ranked.into_iter().partition(|n| owing.contains(n));
    let (old, mut out): (Vec<NodeId>, Vec<NodeId>) =
        ranked.into_iter().partition(|n| short.contains(n));
    let room = WAKE_NODES.saturating_sub(out.len());
    out.extend(old.into_iter().take(room));
    last.sort_by_key(|n| short.contains(n));
    out.extend(last);
    out
}

/// Whole days of a message's lifetime (`DEFAULT_TTL_SECS`).
pub fn lifetime_days() -> u32 {
    (DEFAULT_TTL_SECS / 86_400) as u32
}

/// First day whose mailboxes a subscription of `kind` is planned for: today
/// for messages; for acks, every day back over a message's lifetime, since a
/// message sealed that many days ago (in that day's mailbox) may still be
/// acked or expire today.
fn first_day(kind: SubKind, today: u32) -> u32 {
    match kind {
        SubKind::Messages => today,
        SubKind::Acks => today.saturating_sub(lifetime_days()),
    }
}

/// What to subscribe and unsubscribe so that each wanted mailbox of the
/// horizon has `WAKE_NODES` subscriptions of its kind on its best-ranked
/// nodes.
///
/// `wanted` (mailbox, day, kind) is walked in order; the two kinds of a
/// mailbox are planned apart, as distinct subscriptions. `ranked(mailbox)`
/// lists the nodes responsible for it, best first. Within an entry the
/// nodes already subscribed stay, in their stored order, and the
/// best-ranked missing ones complete them. Without `cfg`, everything is
/// cancelled and forgotten. When the configuration changed, every stored
/// subscription is cancelled and every wanted entry subscribed afresh (the
/// caller then calls `apply_plan`). An entry of a past day (before
/// `first_day` of its kind) is not cancelled, and is forgotten once its
/// subscriptions expired. What is already in `leaving` is not in the plan:
/// its cancels are the caller's to send, and a node that owes one is ranked
/// last here, so that a node that never acknowledges it is not chosen again
/// at each run while others will do. A wanted entry whose `ranked` list is
/// empty keeps its stored nodes untouched (no cancel, no new subscription).
pub fn plan_push(
    state: &PushState,
    cfg: Option<&PushConfig>,
    wanted: &[(MailboxId, u32, SubKind)],
    ranked: impl Fn(&MailboxId) -> Vec<NodeId>,
    now: u64,
) -> PushPlan {
    type Key = (MailboxId, SubKind);
    let mut plan = PushPlan::default();
    let unsubscribe_all = |plan: &mut PushPlan, only: Option<&Key>| {
        for ((m, k), b) in &state.subs {
            if only.is_some_and(|o| *o != (*m, *k)) {
                continue;
            }
            for (n, secret) in &b.nodes {
                plan.unsubscribe.push((*m, *k, *n, *secret));
            }
        }
    };
    let today = day_of(now);
    let Some(cfg) = cfg else {
        unsubscribe_all(&mut plan, None);
        plan.forget = state.subs.keys().copied().collect();
        return plan;
    };
    let changed = state.config_hash != Some(PushState::config_hash_of(cfg));
    if changed {
        unsubscribe_all(&mut plan, None);
    }
    let last = today.saturating_add(HORIZON_DAYS);
    let owing = state.owing_nodes();
    let mut seen: Vec<Key> = Vec::new();
    for &(mailbox, day, kind) in wanted {
        let key = (mailbox, kind);
        if day < first_day(kind, today) || day > last || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let stored: &[(NodeId, [u8; 32])] = match state.subs.get(&key) {
            Some(b) if !changed => &b.nodes,
            _ => &[],
        };
        let mut ranked = ranked(&mailbox);
        ranked.sort_by_key(|n| owing.contains(n));
        // No responsible known (a view without records): the ranking says
        // nothing, the stored nodes stay as they are.
        if ranked.is_empty() {
            continue;
        }
        let mut kept: Vec<NodeId> = Vec::new();
        for (node, secret) in stored {
            if kept.len() < WAKE_NODES && ranked.contains(node) && !state.left_out(node, now) {
                kept.push(*node);
            } else {
                plan.unsubscribe.push((mailbox, kind, *node, *secret));
            }
        }
        for node in &ranked {
            if kept.len() >= WAKE_NODES {
                break;
            }
            if !kept.contains(node) && !state.left_out(node, now) {
                kept.push(*node);
                plan.subscribe.push((mailbox, kind, *node));
            }
        }
    }
    if !changed {
        for (key, b) in &state.subs {
            if seen.contains(key) {
                continue;
            }
            // Past days expire by themselves, and stay until they did: the
            // node still holds them. An entry that is no longer wanted is
            // cancelled.
            if b.day >= first_day(key.1, today) {
                unsubscribe_all(&mut plan, Some(key));
            } else if expires_day(b.day, key.1) >= today {
                continue;
            }
            plan.forget.push(*key);
        }
    }
    plan
}

/// Last day of a subscription of `kind` for a mailbox of `day` (see
/// `build_subscription`).
pub fn expires_day(day: u32, kind: SubKind) -> u32 {
    match kind {
        SubKind::Messages => day.saturating_add(1),
        SubKind::Acks => day.saturating_add(lifetime_days()).saturating_add(1),
    }
}

/// Wake reason a subscription of `kind` carries in its sealed token.
pub fn wake_reason(kind: SubKind) -> WakeReason {
    match kind {
        SubKind::Messages => WakeReason::Message,
        SubKind::Acks => WakeReason::Receipt,
    }
}

/// Builds the subscription of `mailbox` (of `day`) for `kind` to send to a
/// node, and the secret that cancels it. The sealed token carries the wake
/// reason of the kind (`Messages` → `Message`, `Acks` → `Receipt`), so that
/// the relay sends a receipt wake as a background push. `collapse` comes
/// from `PushState::collapse_for` (see `wake_reason`). A `Messages` subscription
/// expires the day after the mailbox's day, so that a node a day ahead still
/// takes it. An `Acks` one expires `lifetime_days() + 1` days after: a
/// message sealed just before midnight expires a lifetime later, just
/// before a midnight, and the node's purge that notices it may run just
/// after; the subscriber must still be there to be woken.
///
/// Panics if `cfg.seal_public` fails `relay_public_ok` (see `PushConfig`).
pub fn build_subscription(
    cfg: &PushConfig,
    mailbox: MailboxId,
    day: u32,
    kind: SubKind,
    collapse: [u8; 16],
    rng: &mut impl CryptoRng,
) -> (Subscription, [u8; 32]) {
    let expires_day = expires_day(day, kind);
    let token = WakeToken {
        apns_token: cfg.apns_token.clone(),
        env: cfg.env,
        collapse,
        expires_day,
        reason: wake_reason(kind),
    };
    let sealed = seal(&cfg.seal_public, cfg.seal_key_id, &token, rng);
    let mut secret = [0u8; 32];
    rng.fill_bytes(&mut secret);
    let sub = Subscription {
        mailbox,
        relay: cfg.relay.clone(),
        sealed,
        cancel_hash: cancel_hash(&secret),
        expires_day,
        kind,
    };
    (sub, secret)
}

#[cfg(test)]
mod tests;
