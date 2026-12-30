//! Full synchronization (spec §6), in this order, the state being saved
//! after each response so that a cut connection redoes nothing:
//!
//! 1. **View.** Expiry and score recovery; bootstrap when fewer than 3 nodes
//!    are reachable.
//! 2. **Session fetch.** Session mailboxes grouped by best responsible (the
//!    session splits each group into `Fetch` requests of 64 mailboxes at
//!    most), resumed from the positions per (node, mailbox). On a failure
//!    or a truncated fetch, the mailboxes concerned go to their next
//!    responsible. Loss audit (spec §5.1) on the way. Then cross-checks:
//!    each session mailbox served in full is read from the best other
//!    responsible every `CROSSCHECK_EVERY_SECS` per (node, mailbox).
//! 3. **Deposits**, following `plan_deposits`: receipts (no proof of work),
//!    first copies, resends, extra copies. Proof budget exhausted: messages
//!    wait, receipts go. `NotResponsible` from 2 responsibles of a mailbox:
//!    fallback lookup, then the plan is redone. Each request is noted in
//!    the core before it is sent (`Core::record_deposit_tried`: its answer
//!    may be lost while the node stores the packet), and each accepted
//!    deposit is recorded at once (`Core::record_deposit`). A message
//!    deposit neither starts nor goes on past `INTRO_RESERVE` before the
//!    deadline (at most a quarter of the sync): the rest is the
//!    introduction fetch's, where an invite's receipt waits. Its proof of
//!    work goes on in the next sync. Receipts (no proof) keep the deadline.
//! 4. **Introduction fetch**, within `INTRO_FETCH_BYTES` and
//!    `INTRO_FETCH_SLICE`; a partial one blocks nothing. My rescue device's
//!    introduction mailboxes (on the device that holds the root) are
//!    fetched apart (M5), at random before or after my own, sharing their
//!    byte budget: never in a request with another mailbox, each on a
//!    session dialled for it and closed after it (`FetchKind::Rescue`).
//!    They are the same before and after a phrase restore, so a node
//!    seeing them beside this device's own mailboxes, or on a session that
//!    carries them, would link the old and the restored device. Then a second
//!    deposit pass for receipts only (no proof of work), so that the
//!    receipts of first contacts leave in the same sync. Then the mailboxes
//!    of my deposited packets past their expiry, in a stage of their own,
//!    and the failure **verdict** (see below).
//! 5. **Maintenance**, with the time left: random lookups, candidate
//!    confirmation, fallback lookups while the view is small (my rescue
//!    device's mailboxes in turns, `RESCUE_FALLBACKS_PER_SYNC` at most),
//!    then the node hints of my contact card. Skipped when nodes were tried and none
//!    answered (the client's own connection is down). Lookups never ask a
//!    node that failed, rate-limited or was cut short during this sync.
//! 6. **Wake subscriptions** (spec §5.2), with the time left: my mailboxes
//!    from today to `HORIZON_DAYS` ahead (`SubKind::Messages`), and the
//!    mailboxes where a message I sent awaits its ack
//!    (`Core::awaited_ack_mailboxes`, `SubKind::Acks`: the node wakes me
//!    when the ack arrives or the message expires unacked), planned by
//!    `plan_push` on the responsibles by score, those met this sync that
//!    speak protocol 3 last (`prefer_long_lived`); an acks subscription no
//!    longer awaited is cancelled. First cancels, for the nodes with an
//!    open session and those about to take a subscription, `CANCEL_NODES`
//!    at a time, for `CANCEL_FIRST_ROUND`, `CANCEL_FIRST_MOST` each; then the subscriptions, nearest
//!    day first, on the connections of the sync; the other cancels wait for
//!    the end (stage 10). A node that fails or leaves a cancel
//!    without an answer (`CANCEL_SILENCE`) takes no subscription: the next
//!    responsible takes its place, and nothing else depends on it; when
//!    none is left, it is asked again at the very end (stage 10). One that
//!    answers takes its subscriptions even with cancels left: the node
//!    tells them apart by their secrets. A slow one (`WAKE_SLOW`) takes
//!    them after the others, while time is left for the bulletin. A node that does not take
//!    wake-ups is left out (`PushState::note_no_wake`) and not replaced
//!    before the next sync. `Full` (spec §7) hands the place to the next
//!    responsible in the same run: `NodeFull` leaves the node out as a
//!    whole, `MailboxFull` only that mailbox on that node, for the run. A
//!    rate limit (but of a node that still owes a cancel: it is replaced)
//!    or the end of the proof budget ends the stage. With push
//!    on, skipped while no view entry has a record (a cold start: no
//!    ranking to go by); with push off, the subscriptions are
//!    cancelled all the same. Whatever the reason of a cancel (push off, a
//!    new configuration, a mailbox no longer wanted), a subscription whose
//!    node did not acknowledge it is kept, to be cancelled by a later sync,
//!    until it expires. Skipped, like maintenance, when
//!    nodes were tried and none answered. The push state is saved after
//!    the cancels and after each response to a subscription. Neither scores
//!    nor the transparency log are touched, and nothing about it is logged
//!    but local errors.
//! 7. **Node reports**, with the time left: `Info` on the sessions still
//!    open (never a dial of its own), for the nodes whose cached report is
//!    missing or `INFO_REFRESH_SECS` old; about the push relay when push is
//!    on and the node holds one of this device's subscriptions (any other
//!    node is asked about itself). Neither scores nor the log are touched.
//! 8. **Moderation bulletin** (anti-abuse spec §6.5), with the time left,
//!    when mine is more than an hour old (`Core::bulletin_due`): asked of
//!    `BULLETIN_NODES` nodes at most, at random among the sessions still
//!    open (never a dial of its own). Each answer is checked
//!    (`Core::check_bulletin`); the newest valid one is applied
//!    (`Core::accept_bulletin`). A node serving a bulletin that does not
//!    verify takes a failure; one serving a valid but older bulletin is
//!    only behind. When it brings an admission section that this sync did
//!    not have (the first sync, a gate newly listed), the token request of
//!    the deposit stage runs again right after it.
//! 9. **Signed relay lists**, with the time left, when no relay answered
//!    about them for a day (`ListStore::relays_due`) and a signer is
//!    trusted: each signer's list is asked of `RELAY_LIST_NODES` nodes at
//!    most, at random among the sessions still open (never a dial of its
//!    own) that speak protocol 10, all at once and within
//!    `RELAY_LIST_STAGE`. The newest valid list of each
//!    signer is kept (`ListStore::accept`). A node serving a list that does
//!    not verify takes a failure (`relay_lists::blames_relay`); one that is
//!    silent or behind does not. The switch of the web channel changes
//!    nothing here.
//! 10. **Remaining wake cancels**, with the time left and for
//!     `CANCEL_LAST_ROUND`: every node that owes one and did not fail at
//!     stage 6, `CANCEL_NODES` at a time. Then, for `WAKE_LAST_ROUND`, the
//!     places nobody could take at stage 6 go to the nodes whose cancels
//!     failed: too slow for `CANCEL_SILENCE`, they may still take a
//!     subscription. If no session was left for stage 8, the bulletin is
//!     asked on the first one that takes one.
//! 11. `mark_polled` only if every session mailbox was fetched in full.
//! 12. **Cover read** of my contacts backup's slot (`slots::cover_read`),
//!     once the state is saved, when due (at most daily, on the device that
//!     holds the root with the backup on), a node having answered and
//!     `COVER_READ_MIN_TIME` left, within `COVER_READ_TIME`: a restore's
//!     read of the slot is then no longer a signal. Its own dials, as a
//!     restore's.
//! 13. **Retry of an erase** of that backup (`slots::retry_erase`), when some
//!     of its nodes did not take the deletion yet (on the device that holds
//!     the root, unlocked; its back-off is the core's), a node having
//!     answered and `ERASE_RETRY_MIN_TIME` left, within `ERASE_RETRY_TIME`:
//!     everything else is done and saved, so a silent node delays nothing
//!     but the end of this sync. Never in a quick sync.
//!
//! **Latency.** The round trip times each session measured
//! (`Connector::rtt_samples`) are recorded once per session at the end of
//! the sync (`NetState::note_latency`), for the nodes still in the view, in
//! both modes. **Blocked nodes** (`nodes::block_node`) are never dialled:
//! not in the view, skipped among the built-in seeds, never pinged by the
//! bootstrap nor asked by a lookup.
//!
//! **Score.** Successful requests +0.02, a failure −0.1 only once a node
//! other than the failed one answered during this sync (until then failures
//! wait; if none answers, the client's own connection is at fault). Only
//! full dial timeouts count, and repeated silences ("Silent relays" below): a
//! lookup request or a candidate ping cut by the client's shorter caps is
//! neither a failure nor a success. A request that fails on a session kept
//! from an earlier one dials again once before the node fails (the session
//! may have died: idle timeout, cut connection); a fetch ended by a cut
//! connection leaves no session behind. `Found` at most once per node per
//! sync, at most one failure per node per sync. A fetch the node ended
//! badly (cut connection, paced pages: see `FetchStop::Paced`) or with a
//! rate limit is no successful request, and a page beyond `MAX_PAGE_ITEMS`
//! items fails the node. A node whose session fetches are all ended badly
//! for `UNAUDITED_SYNCS` syncs in a row cannot be audited: one failure per
//! sync from then on. Loss audits of
//! positioned mailboxes re-read them from their start every
//! `AUDIT_EVERY_SECS`, each in a call of its own once all regular session
//! fetches are over, within `REREAD_BYTES` and `REREAD_TIME`.
//!
//! **Verdict** (spec §15.5). The mailboxes of my deposited packets whose
//! expiry passed by the start of the sync (`Core::awaiting_verdict`) are
//! read from their start, after every other fetch, never grouped with
//! other mailboxes, within the introductions' budget (`INTRO_FETCH_BYTES`,
//! `QUICK_INTRO_BYTES`): every node that accepted the packet first (the
//! full ids of the deposit ledger, responsible or not any more, as long as
//! the view has it), then every responsible of the mailbox. A
//! receipt is deposited on one node only and reaches the others in their
//! hourly replication pass, so one holder answering empty proves nothing.
//! The receipt may also land on a responsible that never held the packet,
//! and a holder that left the responsible set never gets it by
//! replication. Such a packet fails (`Core::confirm_expired`) only when
//! its expiry is `REPLICATION_SLACK_SECS` past by the start of the sync,
//! **every** node the ledger says accepted it **and every** current
//! responsible of its mailbox (the view at the start of the sync) served
//! the mailbox in full from its start, every item processed, and nothing
//! fetched in the sync was the packet or a receipt for it. Any of them
//! unreachable, rate-limited, truncated, cut by the budget or the
//! deadline, or not processed means no verdict in this sync: the packet
//! stays `OnNetwork` (no node to ask at all, a node still returning the
//! packet with its clock behind: likewise). Any sighting of the packet or
//! its receipt settles it at once. Nodes keep a
//! receipt a day past its expiry (`ACK_GRACE_SECS`), so a sync a day late
//! still finds it. Past that, nothing can confirm it any more: the core
//! lets it go from its queue (`Core::expire_due`), its mailbox is no longer
//! fetched, its ledger entry is pruned, and its delivery stays `OnNetwork`,
//! unconfirmed, never `NotDelivered`.
//! The messages that failed during the sync are returned in
//! `SyncReport::failed`.
//!
//! **Network down.** While no node has answered, `DOWN_AFTER_FAILURES`
//! failed dials in a row, then one node added by hand or built-in not tried
//! yet failing too (or none left), end the sync: nothing lost, no score
//! lowered, no `mark_polled`. The nodes that failed then rank last for
//! `DOWN_FAILED_SECS`, so the next sync dials other nodes first. So does a
//! node whose dial the deadline of the sync cut after `SILENT_AFTER` or
//! more: a short sync does not spend itself on the same one every time.
//!
//! **Silent relays.** Nodes are dialled one after the other, for up to
//! `DIAL_TIMEOUT` each: a few silent ones take the whole of a short sync. A
//! full sync told of relays just proven alive after a network that did not
//! answer (`SyncOptions::after_silence`: reached by a rescue, or added by
//! hand and answering) therefore dials up to `AT_ONCE` of them at once,
//! those first, right after the view and before the bootstrap. As soon as
//! one answered, those that have not by `SILENT_AFTER` are left out of this
//! sync: the next closest take their places among the responsibles of a
//! mailbox, for the fetches, the deposits and the wake subscriptions, after
//! the responsibles that remain (a wake subscription it already holds stays).
//! While some are silent and time remains,
//! another round dials the responsibles there was no room for. Only a
//! relay dialled and silent is left out, never one merely not dialled; a
//! mailbox read on a stand-in while a responsible was not dialled does not
//! count as polled.
//!
//! This lasts while relays are silent, for `AFTER_SILENCE_SYNCS` syncs at
//! most (`SyncReport::after_silence` tells the next one), each dialling the
//! silent ones again, with the others, and using those that answer. The
//! relays proven alive are the same throughout: what a sync sees does not
//! prolong it. One silence that short is no failure; one more within `DOWN_FAILED_SECS`,
//! while others answer, is: a relay silent all along ends up avoided. Any
//! other sync is an ordinary one, whatever is noted as silent. Verdicts need
//! every responsible, those left out included.
//!
//! **Quick sync** (`quick_sync`, spec §6.2): the short fetch of the iOS
//! notification extension, on the same executor in `Mode::Quick`, within
//! `QUICK_DEADLINE` closing included (the work stops `CLOSE_TIMEOUT`
//! earlier). Stage 1 runs, bootstrapping only when the view is empty; then
//! my own session mailboxes of yesterday and today (`Core::own_mailboxes`)
//! with the mailboxes where a message I sent awaits its ack
//! (`Core::awaited_ack_mailboxes`, so that a receipt wake-up finds the ack)
//! then my introduction mailboxes of those days (my rescue device's apart,
//! as in a full sync), are fetched from their best responsible, the next one only when the best failed, refused or
//! rate-limited (a truncated fetch is kept as it is), resumed from the
//! positions of the network state; then the mailboxes of my deposited
//! packets past their expiry, so that an expiry wake-up finds a late
//! receipt, and gets its verdict once `REPLICATION_SLACK_SECS` passed (as
//! in a full sync). Every fetch draws on
//! `QUICK_FETCH_BYTES` in all, the introductions on `QUICK_INTRO_BYTES` at
//! most: a fetch cut by that cap is processed and its positions saved, so
//! each wake-up makes bounded, lasting progress. Then, with time left,
//! receipts only are deposited (no proof of work, no fallback lookup). No
//! loss audit, cross-check or re-read, no maintenance, no wake
//! subscriptions, no `Info`, no `mark_polled`, and the positions of mailboxes not
//! fetched are kept. Scores take the same events as in a full sync
//! (requests that succeed or fail), but no `Found` nor `Lost`. Page sizes
//! grow back in full syncs only. The state is saved as usual.
//!
//! Nothing here logs an address or a mailbox: the transparency log gets the
//! short node id only.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_core::RouteStep;
use barking_core::identity::Fingerprint;
use barking_core::mailbox::day_of;
use barking_core::transparency::{AvoidReason, TransparencyEvent};
use barking_core::{Core, CoreError, ReceiveOutcome};
use barking_dht::{BootstrapEntry, builtin_bootstrap};
use barking_packet::{Kind, MailboxId, Packet, PacketId};
use barking_proto::bulletin::key_id;
use barking_proto::pow::content_hash;
use barking_proto::push::{OwnerProof, SubKind, Subscription, subscription_hash};
use barking_proto::relay_list::signer_keys;
use barking_proto::{ErrorReason, NodeId, NodeRecord};
use ed25519_dalek::VerifyingKey;
use tokio::time::Instant;

use crate::admission::{AdmissionCost, AdmissionStatus, Batch, Reserve};
use crate::discover::{self, DIAL_TIMEOUT, DialError, Dialer};
use crate::plan::{self, plan_packet_deposits, record_outcome};
use crate::push::{
    HORIZON_DAYS, PushConfig, PushState, build_subscription, plan_push, prefer_long_lived,
};
use crate::relay_lists::{ListStore, blames_relay};
use crate::score::ScoreEvent;
use crate::slots::{
    self, COVER_READ_MIN_TIME, COVER_READ_TIME, ERASE_RETRY_MIN_TIME, ERASE_RETRY_TIME,
    SlotOptions, Slotter,
};
use crate::state::{CachedInfo, NetState};
use crate::{BOOTSTRAP_VIEW, CandidateBudget};

mod fetch;
use fetch::FetchKind;
mod io;
mod silent;

pub use barking_proto::client::FetchStop;
pub use io::{
    Connector, DepositOutcome, DepositReply, Depositor, FetchReply, Fetcher, IssueOutcome,
    IssueReply, LinkPage, SubscribeReply, Subscriber,
};
use io::{Observation, Observed};
pub use silent::{AFTER_SILENCE_SYNCS, AT_ONCE, AfterSilence, SILENT_AFTER};

/// A subscription to send: mailbox, kind, node.
type SubTask = (MailboxId, SubKind, NodeId);

/// No failure verdict before a packet's expiry plus this: a receipt lands
/// on one node only, and nodes copy receipts to each other in their hourly
/// replication pass (nodes keep receipts `ACK_GRACE_SECS` past expiry).
pub const REPLICATION_SLACK_SECS: u64 = 7_200;
/// A node's cached report (`Info`) older than this is asked again, on a
/// session the sync opened for another reason.
pub const INFO_REFRESH_SECS: u64 = 86_400;
/// Nodes asked for the moderation bulletin in one sync (spec §6.5).
pub const BULLETIN_NODES: usize = 3;
/// Nodes asked for the signed relay lists in one sync.
pub const RELAY_LIST_NODES: usize = 3;
/// Longest relay list stage, all nodes together: the late token request
/// comes after it, and a sync in the foreground may last a few seconds.
pub const RELAY_LIST_STAGE: Duration = Duration::from_secs(3);
/// Longest synchronization.
pub const SYNC_DEADLINE: Duration = Duration::from_secs(180);
/// Longest quick sync (the notification extension's), closing included.
pub const QUICK_DEADLINE: Duration = Duration::from_secs(25);
/// Bytes a quick sync may fetch in all: the extension's memory is small,
/// and a fetch is held whole before it is processed.
pub const QUICK_FETCH_BYTES: usize = 2 << 20;
/// Bytes a quick sync may fetch from my introduction mailboxes (within
/// `QUICK_FETCH_BYTES`): anyone can fill them, and fill them to wake me.
pub const QUICK_INTRO_BYTES: usize = 512 << 10;
/// Proof-of-work allowed per sync (expected attempts): about 1,000
/// deposits at 18 bits, 16 at 24 bits.
pub const SYNC_POW_BUDGET: u64 = 1 << 28;
/// Longest session fetch (all responsibles together).
pub const SESSION_FETCH_SLICE: Duration = Duration::from_secs(90);
/// Longest introduction fetch: beyond it, the fetch is partial, without
/// failing any node.
pub const INTRO_FETCH_SLICE: Duration = Duration::from_secs(45);
/// Time a full sync keeps for its introduction fetch, after the deposits:
/// a message deposit (its proof of work) stops this long before the
/// deadline, at most a quarter of the sync. An invite's receipt waits in
/// the invited device's introduction mailbox; a proof longer than the sync
/// would otherwise leave no time to read it. The proof goes on in the next
/// sync (`barking_proto::pow::search`), nothing is lost.
pub const INTRO_RESERVE: Duration = Duration::from_secs(2);
/// Maximum bytes fetched per sync from the introduction mailboxes: they are
/// computed from a public key, so anyone can fill them with junk.
pub const INTRO_FETCH_BYTES: usize = 8 << 20;
/// Random lookups per sync, with time left.
pub const LOOKUPS_PER_SYNC: usize = 2;
/// Random lookups per sync while the view has fewer than `BOOTSTRAP_VIEW` nodes.
pub const BOOTSTRAP_LOOKUPS_PER_SYNC: usize = 8;
/// Candidates pinged per sync to confirm them.
pub const CONFIRMS_PER_SYNC: usize = 8;
/// Longest ping of a candidate: running out of it is neither a failure nor
/// a success for the node.
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(3);
/// Silence (a dial or one request without an answer) after which a node that
/// owes the cancel of a wake subscription is given up for this sync. The
/// whole dial timeout is longer than the app's sync.
pub const CANCEL_SILENCE: Duration = Duration::from_secs(2);
/// Time during which the first round of cancels starts new requests, at
/// most a quarter of what is left of the sync: the new subscriptions and the
/// bulletin come after it.
pub const CANCEL_FIRST_ROUND: Duration = Duration::from_secs(2);
/// Cancels sent to one node in the first round at most: a node limits the
/// requests (50 at once, then 20 per second by default), and the new
/// subscriptions come under the same limit.
pub const CANCEL_FIRST_MOST: usize = 20;
/// A node that takes this long to answer (the proof of work apart: it is
/// this device's time) is subscribed after the others, and only while twice `CANCEL_SILENCE` is left for the rest of the sync.
pub const WAKE_SLOW: Duration = Duration::from_secs(1);
/// The same as `CANCEL_FIRST_ROUND` for the last round, at the end of the
/// sync.
pub const CANCEL_LAST_ROUND: Duration = Duration::from_secs(5);
/// Time during which the last subscriptions are made, on the nodes given up
/// for their cancels and that nobody could replace.
pub const WAKE_LAST_ROUND: Duration = Duration::from_secs(10);
/// Silence after which a node is given up in that round.
pub const WAKE_LAST_SILENCE: Duration = Duration::from_secs(5);
/// Nodes sent cancels at the same time.
pub const CANCEL_NODES: usize = 12;
/// Reachable nodes below which the sync bootstraps first.
pub const MIN_REACHABLE: usize = 3;
/// Syncs in a row in which a node answered but none of its session fetches
/// completed, the connection being cut or the pages paced (never a rate
/// limit, a client cap or the client's own deadline or slice), after which
/// it gets one failure per
/// sync: it cannot be audited for losses.
pub const UNAUDITED_SYNCS: u32 = 3;
/// A positioned mailbox holding a message the node accepted is read again
/// from its start, for a loss audit, at most this often: in a call of its
/// own, once all regular session fetches are over.
pub const AUDIT_EVERY_SECS: u64 = 6 * 3600;
/// A session mailbox fetched in full from one responsible is also read, at
/// most this often per (node, mailbox), from the best other responsible:
/// a responsible that answers but keeps nothing is never left otherwise.
pub const CROSSCHECK_EVERY_SECS: u64 = 6 * 3600;
/// Dials failed or timed out in a row, no node having answered yet in the
/// sync, after which the network is taken as down and the sync ends.
pub const DOWN_AFTER_FAILURES: u32 = 3;
/// Bytes all audit re-reads of a sync may fetch together.
pub const REREAD_BYTES: usize = 8 << 20;
/// Time all audit re-reads of a sync may take together (within the
/// session fetch slice).
pub const REREAD_TIME: Duration = Duration::from_secs(20);
/// True if `packet` expires beyond `max_expiry` seconds from `now` (what a
/// node of an older protocol accepts) but within what a node of our
/// protocol accepts: it must go to a newer node. Beyond any node's limit it
/// is not "too old" for that node: it is deposited and refused
/// (`TooFarInFuture`), then dropped.
fn too_old(packet: &Packet, max_expiry: u64, now: u64) -> bool {
    let expires = u64::from(packet.expires_at);
    let ours = barking_proto::max_expiry_secs(barking_proto::PROTOCOL_VERSION);
    expires > now.saturating_add(max_expiry) && expires <= now.saturating_add(ours)
}

/// `NotResponsible` answers from distinct responsibles of one mailbox that
/// trigger a fallback lookup.
pub const NOT_RESPONSIBLE_FALLBACK: usize = 2;
/// Time given to closing the connections at the end of a sync.
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Fallback lookups a full sync runs at most for my rescue device's
/// introduction mailboxes while the view is small: the root device watches
/// one per day of the poll window, and a lookup for each in every sync
/// would double the lookups of a device with few sessions.
pub const RESCUE_FALLBACKS_PER_SYNC: usize = 2;
/// Turns of the rotation over the rescue mailboxes: in turn `t`, the
/// mailboxes of the days `d` with `d % RESCUE_FALLBACK_TURNS == t`, two of
/// the ten days of the window, so that every one is looked up within this
/// many syncs that run fallback lookups.
pub const RESCUE_FALLBACK_TURNS: u32 = 5;
/// Key of the rotation's next turn (`u32`, little endian) in the core's
/// database, beside the network state.
pub const RESCUE_FALLBACK_KEY: &str = "net_rescue_fallback";
/// Transport name given to `Core::receive` (noted in the core's log).
pub const TRANSPORT: &str = "node";

/// Introduction fetch slice; adjustable in test builds only.
pub fn intro_slice() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("BARKING_TEST_INTRO_SLICE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    INTRO_FETCH_SLICE
}

/// Proof-of-work budget per sync; adjustable in test builds only.
pub fn pow_budget() -> u64 {
    #[cfg(debug_assertions)]
    if let Some(b) = std::env::var("BARKING_TEST_POW_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return b;
    }
    SYNC_POW_BUDGET
}

/// Passes each fetched item to `Core::receive` and hands every result to
/// `on`. False if an item could not be processed (local error): it must
/// not leave the fetch window. A receipt may arrive in a mailbox other than
/// the one fetched for it: everything goes through `receive`, which decides.
pub fn receive_all(
    core: &mut Core,
    items: &[Vec<u8>],
    now: u64,
    mut on: impl FnMut(Result<ReceiveOutcome, CoreError>),
) -> bool {
    let mut rng = rand::rng();
    let mut all = true;
    for item in items {
        let r = core.receive(item, TRANSPORT, now, &mut rng);
        all &= r.is_ok();
        on(r);
    }
    all
}

/// Settings of a sync.
#[derive(Clone, Debug)]
pub struct SyncOptions {
    /// Longest sync (`SYNC_DEADLINE`).
    pub deadline: Duration,
    /// Proof-of-work budget (`pow_budget()`).
    pub pow_budget: u64,
    /// Nodes added by hand, with their address: they enter the view as such.
    pub manual_nodes: Vec<(NodeId, SocketAddr)>,
    /// Built-in bootstrap list (`builtin_bootstrap()`).
    pub builtin: Vec<BootstrapEntry>,
    /// Accept non-routable addresses (tests, private networks).
    pub allow_private: bool,
    /// Date of the sync (tests); `None`: the system clock.
    pub now: Option<u64>,
    /// Wake-up settings; `None`: push off (subscriptions held are cancelled).
    pub push: Option<PushConfig>,
    /// Keys a signed relay list is checked against
    /// (`relay_list::signer_keys()`); none: no relay is asked for a list.
    pub signer_keys: Vec<VerifyingKey>,
    /// The relays just proven alive after a network that did not answer, and
    /// for how many syncs that counts: see the module documentation, "Silent
    /// relays". The default: an ordinary sync.
    pub after_silence: AfterSilence,
}

impl Default for SyncOptions {
    fn default() -> Self {
        SyncOptions {
            deadline: SYNC_DEADLINE,
            pow_budget: pow_budget(),
            manual_nodes: Vec::new(),
            builtin: builtin_bootstrap(),
            allow_private: false,
            now: None,
            push: None,
            signer_keys: signer_keys(),
            after_silence: AfterSilence::default(),
        }
    }
}

/// Settings of a quick sync.
#[derive(Clone, Debug)]
pub struct QuickOptions {
    /// Longest quick sync (`QUICK_DEADLINE`).
    pub deadline: Duration,
    /// Built-in bootstrap list (`builtin_bootstrap()`), used only when the
    /// view is empty.
    pub builtin: Vec<BootstrapEntry>,
    /// Accept non-routable addresses (tests, private networks).
    pub allow_private: bool,
    /// Date of the sync (tests); `None`: the system clock.
    pub now: Option<u64>,
}

impl Default for QuickOptions {
    fn default() -> Self {
        QuickOptions {
            deadline: QUICK_DEADLINE,
            builtin: builtin_bootstrap(),
            allow_private: false,
            now: None,
        }
    }
}

/// Which sync the executor runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// `sync`: every stage.
    Full,
    /// `quick_sync`: see the module documentation.
    Quick,
}

/// What a sync did.
#[derive(Debug, Default)]
pub struct SyncReport {
    /// Mailboxes fetched in full (sessions and introductions).
    pub mailboxes_polled: usize,
    /// Items fetched.
    pub items_received: usize,
    /// What `Core::receive` made of them, in order (errors excepted).
    pub received: Vec<ReceiveOutcome>,
    /// Items that could not be processed (fetched again next time).
    pub receive_errors: usize,
    /// Every mailbox the sync meant to read (sessions, awaited acks,
    /// introductions) was fetched in full before the deadline, and no item
    /// failed to process: what it brought is all there was to bring, so an
    /// item that shows nothing (a reaction removed, content set aside) is
    /// not a wake-up that hid a message.
    pub fetched_all: bool,
    /// Receipts accepted by a node.
    pub acks_deposited: usize,
    /// First copies of messages accepted.
    pub first_copies: usize,
    /// Extra copies and resends accepted.
    pub extra_copies: usize,
    /// Deposits refused by a node.
    pub refused: usize,
    /// Short ids of the nodes set aside during this sync.
    pub avoided: Vec<String>,
    /// Entries in the view at the end.
    pub view_size: usize,
    /// Some node answered during this sync.
    pub network_up: bool,
    /// Every session mailbox was fetched in full and processed.
    pub polled_all_sessions: bool,
    /// The introductions were not fetched in full (no effect on polling).
    pub intro_partial: bool,
    /// Proof-of-work budget exhausted: messages wait for the next sync.
    pub pow_exhausted: bool,
    /// Maintenance of the view ran.
    pub maintenance_done: bool,
    /// Local error that stopped the sync (the network state or the watch
    /// list could not be read).
    pub error: Option<String>,
    /// The stored network state was unreadable and replaced by an empty one
    /// (nodes added by hand included): worth telling the user.
    pub state_reset: bool,
    /// The network state could not be saved at least once during the sync.
    pub state_unsaved: bool,
    /// What the last request for admission tokens came to, if one was made
    /// (anti-abuse spec §8.3): a refusal tells the app why sends may soon
    /// be refused.
    pub admission: Option<AdmissionStatus>,
    /// What that request cost, when it went out and its relay answered.
    pub admission_cost: Option<AdmissionCost>,
    /// Wake subscriptions accepted by a node.
    pub subscribed: usize,
    /// Wake subscriptions cancelled.
    pub unsubscribed: usize,
    /// Sent messages that became `NotDelivered` during this sync (expired
    /// before any deposit, verdict, undeliverable packet) and that the
    /// automatic resends will not send again, as `(contact, row id)`:
    /// `Core::take_failed_notices`, taken from the same core before the
    /// sync returns (the automatic pass, run after it, notes its own).
    pub failed: Vec<(Fingerprint, i64)>,
    /// The next sync's `SyncOptions::after_silence`, as long as this
    /// process lives ("Silent relays" in the module documentation).
    pub after_silence: AfterSilence,
}

/// Synchronizes with the network (see the module documentation).
pub async fn sync<D>(core: &mut Core, dialer: &D, opts: SyncOptions) -> SyncReport
where
    D: Dialer + Depositor + Fetcher + Subscriber + Slotter + Sync,
{
    let now = clock(opts.now);
    let deadline = Instant::now() + opts.deadline;
    let (state, state_reset) = match NetState::load_checked(core, now, opts.allow_private) {
        Ok(s) => s,
        Err(e) => {
            return SyncReport {
                error: Some(e.to_string()),
                after_silence: opts.after_silence,
                ..SyncReport::default()
            };
        }
    };
    let mut run = Run::new(core, dialer, state, now, deadline, opts.pow_budget);
    run.report.state_reset = state_reset;
    run.message_cutoff = deadline - INTRO_RESERVE.min(opts.deadline / 4);
    run.run(&opts).await;
    let silent = run.left_out.clone();
    let mut report = run.finish().await;
    report.after_silence = match opts.after_silence {
        // Nobody answered: they may still, once the connection is back.
        after if !report.network_up => after,
        after if !silent.is_empty() => after.next(silent),
        _ => AfterSilence::default(),
    };
    if !report.network_up {
        return report;
    }
    // Once the sync's state is saved: the slot calls keep their own.
    let left = || deadline.saturating_duration_since(Instant::now());
    let slot_opts = |time: Duration| SlotOptions {
        deadline: time,
        allow_private: opts.allow_private,
        builtin: opts.builtin.clone(),
        now: opts.now,
        // Reads and deletions: no slot proof.
        proof: barking_proto::slot::ProofParams::SLOT,
    };
    if left() >= COVER_READ_MIN_TIME {
        let time = left().min(COVER_READ_TIME);
        let _ = slots::cover_read(core, dialer, slot_opts(time)).await;
    }
    if left() >= ERASE_RETRY_MIN_TIME {
        let time = left().min(ERASE_RETRY_TIME);
        let _ = slots::retry_erase(core, dialer, slot_opts(time)).await;
    }
    report
}

/// Quick sync for the notification extension (see the module
/// documentation). `polled_all_sessions` stays false: nothing is recorded
/// as polled.
pub async fn quick_sync<D>(core: &mut Core, dialer: &D, opts: QuickOptions) -> SyncReport
where
    D: Dialer + Depositor + Fetcher + Sync,
{
    let now = clock(opts.now);
    // The closing comes out of the quick sync's own time.
    let deadline = Instant::now() + opts.deadline.saturating_sub(CLOSE_TIMEOUT);
    let (state, state_reset) = match NetState::load_checked(core, now, opts.allow_private) {
        Ok(s) => s,
        Err(e) => {
            return SyncReport {
                error: Some(e.to_string()),
                ..SyncReport::default()
            };
        }
    };
    // No proof of work: receipts only.
    let mut run = Run::new(core, dialer, state, now, deadline, 0);
    run.mode = Mode::Quick;
    run.report.state_reset = state_reset;
    run.run_quick(&opts.builtin).await;
    run.finish().await
}

#[cfg(test)]
thread_local! {
    /// Where a full sync fetches my rescue device's mailboxes (see
    /// `rescue_position`) in this thread's tests: `None`, at random; by
    /// default after my own introductions, so that the order of every
    /// other call stays the same from one run to the next.
    pub(crate) static RESCUE_AT: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(Some(1)) };
}

/// Where a full sync fetches my rescue device's introduction mailboxes
/// (M5), at random: 0 before my own introductions, 1 after them.
fn rescue_position() -> u64 {
    #[cfg(test)]
    if let Some(at) = RESCUE_AT.with(std::cell::Cell::get) {
        return at;
    }
    rand_core::Rng::next_u64(&mut rand::rng()) % 2
}

/// `now`, or the system clock.
fn clock(now: Option<u64>) -> u64 {
    now.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    })
}

impl<'a, D: Connector> Run<'a, D> {
    fn new(
        core: &'a mut Core,
        dialer: &'a D,
        state: NetState,
        now: u64,
        deadline: Instant,
        pow_budget: u64,
    ) -> Self {
        Run {
            message_cutoff: deadline,
            mode: Mode::Full,
            quick_bytes: QUICK_FETCH_BYTES,
            intro_spent: 0,
            core,
            dialer,
            state,
            conns: HashMap::new(),
            failed: HashSet::new(),
            limited: HashSet::new(),
            cut: HashSet::new(),
            left_out: HashSet::new(),
            unused: HashSet::new(),
            cancel_failed: HashSet::new(),
            wake_slow: HashSet::new(),
            wake_unplaced: HashSet::new(),
            bulletin_asked: false,
            answerers: HashSet::new(),
            dial_failed: HashSet::new(),
            pending_failures: Vec::new(),
            penalized: HashSet::new(),
            found: HashSet::new(),
            tried: false,
            dial_failures: 0,
            down: false,
            seeds: Vec::new(),
            dialed: HashSet::new(),
            probed: false,
            reread_queue: Vec::new(),
            page_confirmed: HashSet::new(),
            short_lived: HashSet::new(),
            budget: CandidateBudget::default(),
            now,
            deadline,
            pow_left: pow_budget,
            reserve: None,
            admission_retried: HashSet::new(),
            stats: BTreeMap::new(),
            verdict_boxes: HashSet::new(),
            verdict_packets: HashMap::new(),
            verdict_responsibles: HashMap::new(),
            answered: HashMap::new(),
            seen_ids: HashSet::new(),
            rtt: HashMap::new(),
            report: SyncReport::default(),
        }
    }
}

/// What the nodes asked for the relay lists at the same time gave so far.
struct ListProgress {
    store: ListStore,
    /// A node answered, with or without a list.
    answered: bool,
    /// Nodes that served a list no honest one serves.
    liars: Vec<NodeId>,
    /// Nodes whose session failed.
    lost: Vec<NodeId>,
}

/// Asks `id` for the list of each of `keys`, one after the other, keeping
/// each answer in `progress` as it comes. Stops at the first failure or
/// refusal, and at the first lie.
async fn ask_lists<D: Connector>(
    dialer: &D,
    id: NodeId,
    conn: &mut D::Conn,
    keys: &[VerifyingKey],
    progress: &Mutex<ListProgress>,
    now: u64,
    allow_private: bool,
) {
    let lock = || progress.lock().expect("relay lists lock");
    for key in keys {
        let signer = key_id(key);
        let have = lock().store.last_seq(&signer);
        let reply = dialer.relay_list(conn, signer, have).await;
        let mut p = lock();
        let served = match reply {
            Ok(served) => served,
            // Refused (rate limit): it said nothing about the lists.
            Err(DialError::Refused(_)) => return,
            Err(_) => {
                p.lost.push(id);
                return;
            }
        };
        p.answered = true;
        let Some(bytes) = served else {
            continue;
        };
        // Against the key asked for only: another signer's list is no
        // answer.
        let accepted = p
            .store
            .accept(&bytes, std::slice::from_ref(key), now, allow_private);
        if accepted.is_err_and(blames_relay) {
            p.liars.push(id);
            return;
        }
    }
}

/// Per-node counts for the transparency log, and the fetched packets for
/// the route of each message (deposits are recorded as they are accepted).
#[derive(Default)]
struct NodeStats {
    mailboxes: u32,
    received: u32,
    deposited: u32,
    refused: u32,
    fetched: bool,
    /// Items fetched from the node.
    fetched_ids: Vec<PacketId>,
}

struct Run<'a, D: Connector> {
    mode: Mode,
    /// Quick sync: bytes left to fetch (`QUICK_FETCH_BYTES` at first).
    quick_bytes: usize,
    /// Bytes the introduction and rescue stages fetched so far: they share
    /// one budget (`INTRO_FETCH_BYTES`, `QUICK_INTRO_BYTES`).
    intro_spent: usize,
    core: &'a mut Core,
    dialer: &'a D,
    state: NetState,
    conns: HashMap<NodeId, D::Conn>,
    /// Kept connections on which no request was made yet (the seed probe's).
    unused: HashSet<NodeId>,
    /// Nodes that owe a wake cancel and failed or stayed silent during this
    /// sync: no more wake request to them, but in the last round
    /// (`wake_unplaced`).
    cancel_failed: HashSet<NodeId>,
    /// Nodes that took `WAKE_SLOW` to answer a wake request during this sync.
    wake_slow: HashSet<NodeId>,
    /// Mailboxes (and kinds) with a place that no responsible was left to
    /// take, once the nodes of `cancel_failed` were given up.
    wake_unplaced: HashSet<(MailboxId, SubKind)>,
    /// A node had an open session to be asked for the bulletin.
    bulletin_asked: bool,
    /// Nodes that answered during this sync (refusals included).
    answerers: HashSet<NodeId>,
    /// Nodes whose dial failed or timed out this sync: those a network-down
    /// sync remembers (`NetState::down_failed`).
    dial_failed: HashSet<NodeId>,
    /// Nodes that failed (connection, timeout, protocol) during this sync.
    failed: HashSet<NodeId>,
    /// Nodes that answered `RateLimited`: nothing more asked this sync.
    limited: HashSet<NodeId>,
    /// Nodes whose lookup request or candidate ping was cut by a client cap
    /// shorter than the dial timeout: not asked again by lookups this sync,
    /// but neither failed nor scored (a slow link is not a dead node).
    cut: HashSet<NodeId>,
    /// Silent relays (`dial_at_once`): not used at all this sync, others
    /// stand in for them.
    left_out: HashSet<NodeId>,
    /// Failures waiting for a node other than theirs to answer.
    pending_failures: Vec<NodeId>,
    /// Nodes that already took (or wait for) their failure this sync.
    penalized: HashSet<NodeId>,
    /// Nodes that already got `Found` this sync.
    found: HashSet<NodeId>,
    /// Some node was dialled during this sync.
    tried: bool,
    /// Failures in a row while no node has answered yet.
    dial_failures: u32,
    /// `DOWN_AFTER_FAILURES` reached and the seed probe failed: the network
    /// is down, the sync ends.
    down: bool,
    /// Nodes added by hand and built-in entries: one not tried yet is dialled
    /// before the network is taken as down.
    seeds: Vec<(NodeId, Vec<SocketAddr>)>,
    /// Nodes dialled during this sync.
    dialed: HashSet<NodeId>,
    /// The seed probe ran.
    probed: bool,
    /// Groups served by a node this sync, for the audit re-reads.
    reread_queue: Vec<(NodeId, Vec<MailboxId>)>,
    /// Nodes whose carried page size a page timeout confirmed this sync:
    /// the others' grows back (`NetState::recover_page_bytes`).
    page_confirmed: HashSet<NodeId>,
    budget: CandidateBudget,
    now: u64,
    deadline: Instant,
    /// Past it, no message deposit (proof of work) starts or goes on:
    /// what is left of the sync is the introduction fetch's
    /// (`INTRO_RESERVE`). The deadline itself in a quick sync.
    message_cutoff: Instant,
    pow_left: u64,
    /// The admission tokens, read on first use (`crate::admission`).
    reserve: Option<Reserve>,
    /// Packets whose proof a node refused this sync: one new proof each.
    admission_retried: HashSet<[u8; 32]>,
    stats: BTreeMap<[u8; 32], (NodeId, NodeStats)>,
    /// Mailboxes of my deposited packets past their expiry
    /// (`Core::awaiting_verdict`): read from their start, so that a packet
    /// a node still holds cannot hide behind a saved position.
    verdict_boxes: HashSet<MailboxId>,
    /// Each packet awaiting a verdict: its mailbox and the nodes the
    /// deposit ledger says accepted it (full ids; the ledger keeps the
    /// packets awaiting a verdict, see `deposit_stage`).
    verdict_packets: HashMap<PacketId, (MailboxId, HashSet<NodeId>)>,
    /// Per verdict mailbox, its responsibles in the view at the start of
    /// the sync: each must answer too (a receipt may have landed on any of
    /// them, and a holder outside them never gets it by replication).
    verdict_responsibles: HashMap<MailboxId, HashSet<NodeId>>,
    /// Per verdict mailbox, the responsibles that served it in full from
    /// its start, every item processed.
    answered: HashMap<MailboxId, HashSet<NodeId>>,
    /// Packets fetched (mine included) and packets acknowledged by a
    /// fetched receipt.
    seen_ids: HashSet<PacketId>,
    /// Nodes met this sync whose protocol accepts less than the protocol 4
    /// lifetime (protocol 3 and older): they never hold a 7-day packet.
    short_lived: HashSet<NodeId>,
    /// Round trip times of the last session to each node this sync, as the
    /// session measured them (`Connector::rtt_samples`): taken again each
    /// time the session goes back to `conns`, recorded once in `finish`.
    rtt: HashMap<NodeId, Vec<Duration>>,
    report: SyncReport,
}

impl<D> Run<'_, D>
where
    D: Dialer + Depositor + Fetcher + Sync,
{
    /// Notes whether `node`, on `conn`, speaks a protocol older than 4
    /// (`short_lived`); returns the furthest expiry it accepts.
    fn note_protocol(&mut self, node: NodeId, conn: &D::Conn) -> u64 {
        let max = self.dialer.max_expiry_secs(conn);
        if max < barking_proto::P4_MAX_EXPIRY_SECS {
            self.short_lived.insert(node);
        }
        max
    }

    /// Keeps the session to `id` for later requests, noting what it
    /// measured.
    fn keep_conn(&mut self, id: NodeId, conn: D::Conn) {
        self.note_rtt(id, &conn);
        self.conns.insert(id, conn);
    }

    /// Notes the round trip times the session to `id` measured so far. A
    /// session's window holds all of its own samples, so the last note of
    /// a session replaces the earlier ones: nothing counts twice.
    fn note_rtt(&mut self, id: NodeId, conn: &D::Conn) {
        let samples = self.dialer.rtt_samples(conn);
        if !samples.is_empty() {
            self.rtt.insert(id, samples);
        }
    }

    /// The user blocked `id`: never dialled.
    fn blocked(&self, id: &NodeId) -> bool {
        self.state.blocked.contains_key(id)
    }

    /// The report of `id` is missing or older than `INFO_REFRESH_SECS`, and
    /// the node is in the view.
    fn info_due(&self, id: &NodeId) -> bool {
        self.state.view.get(id).is_some()
            && self
                .state
                .info
                .get(id)
                .is_none_or(|c| self.now.saturating_sub(c.fetched_at) >= INFO_REFRESH_SECS)
    }

    /// Node reports (stage 7 of the module documentation): `Info` on the
    /// sessions still open, never on a new one, for the nodes whose report
    /// is due. `relay`: the push relay asked about, of the nodes holding one
    /// of this device's subscriptions only. Neither scores nor the
    /// log are touched; a session that fails is dropped.
    async fn info_stage(&mut self, relay: Option<NodeId>) {
        // The relay is named only to nodes holding one of my subscriptions:
        // to any other node it would tell which relay rings this device.
        let subscribed = match relay {
            Some(_) => PushState::load(self.core)
                .map(|p| p.subscribed_nodes())
                .unwrap_or_default(),
            None => HashSet::new(),
        };
        let mut ids: Vec<NodeId> = self
            .conns
            .keys()
            .filter(|id| self.info_due(id))
            .copied()
            .collect();
        if ids.is_empty() {
            return;
        }
        ids.sort_unstable_by_key(|id| id.0);
        for id in ids {
            if self.over() {
                break;
            }
            let Some(mut conn) = self.conns.remove(&id) else {
                continue;
            };
            if !self.dialer.info_supported(&conn) {
                self.conns.insert(id, conn);
                continue;
            }
            self.unused.remove(&id);
            let relay = relay.filter(|_| subscribed.contains(&id));
            // The address this pinned connection reached: the origin the
            // report declares is checked against it, never against the
            // addresses the node states itself.
            let observed = self.dialer.remote_addr(&conn).map(|a| a.ip());
            let request = self.dialer.info(&mut conn, relay);
            if let Ok(Ok(report)) = tokio::time::timeout_at(self.deadline, request).await {
                if let Some(report) = report {
                    self.state.info.insert(
                        id,
                        CachedInfo {
                            report,
                            fetched_at: self.now,
                            observed,
                        },
                    );
                }
                self.keep_conn(id, conn);
            }
        }
        self.save();
    }

    /// The moderation bulletin (stage 8 of the module documentation).
    async fn bulletin_stage(&mut self) {
        let now = self.now;
        if let Err(e) = self.core.note_stale_bulletin(now) {
            tracing::warn!("stale bulletin not logged: {e}");
        }
        if !self.core.bulletin_due(now).unwrap_or(false) {
            return;
        }
        let have = self.core.bulletin_have().ok().flatten().unwrap_or(0);
        let mut ids: Vec<NodeId> = self.conns.keys().copied().collect();
        ids.sort_unstable_by_key(|id| id.0);
        rand::seq::SliceRandom::shuffle(&mut ids[..], &mut rand::rng());
        ids.truncate(BULLETIN_NODES);
        self.bulletin_asked |= !ids.is_empty();
        let mut best: Option<barking_proto::bulletin::Bulletin> = None;
        for id in ids {
            if self.over() {
                break;
            }
            let Some(mut conn) = self.conns.remove(&id) else {
                continue;
            };
            self.unused.remove(&id);
            let request = self.dialer.bulletin(&mut conn, have);
            let Ok(Ok(served)) = tokio::time::timeout_at(self.deadline, request).await else {
                continue;
            };
            self.keep_conn(id, conn);
            let Some(bytes) = served else {
                continue;
            };
            match self.core.check_bulletin(&bytes, now) {
                Ok(b) => {
                    if best.as_ref().is_none_or(|x| b.issued_at > x.issued_at) {
                        best = Some(b);
                    }
                }
                Err(_) => self.score(id, ScoreEvent::Failure),
            }
        }
        if let Some(b) = best
            && let Err(e) = self.core.accept_bulletin(&b, now)
        {
            tracing::warn!("moderation bulletin not applied: {e}");
        }
    }

    /// The signed relay lists (stage 9 of the module documentation). No
    /// error here fails the sync.
    async fn relay_list_stage(&mut self, keys: &[VerifyingKey], allow_private: bool) {
        if keys.is_empty() {
            return;
        }
        let now = self.now;
        let store = match ListStore::load(self.core) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("relay lists not read: {e}");
                return;
            }
        };
        if !store.relays_due(now) {
            return;
        }
        let mut ids: Vec<NodeId> = self
            .conns
            .iter()
            .filter(|(_, conn)| self.dialer.relay_list_supported(conn))
            .map(|(id, _)| *id)
            .collect();
        rand::seq::SliceRandom::shuffle(&mut ids[..], &mut rand::rng());
        ids.truncate(RELAY_LIST_NODES);
        let end = (Instant::now() + RELAY_LIST_STAGE).min(self.deadline);
        let mut conns: Vec<(NodeId, D::Conn)> = Vec::new();
        for id in ids {
            if let Some(conn) = self.conns.remove(&id) {
                self.unused.remove(&id);
                conns.push((id, conn));
            }
        }
        // Filled as the answers come: those of the other nodes stay when one
        // hangs until the end.
        let progress = Mutex::new(ListProgress {
            store,
            answered: false,
            liars: Vec::new(),
            lost: Vec::new(),
        });
        let dialer = self.dialer;
        let asks =
            slots::join_all(conns.iter_mut().map(|(id, conn)| {
                ask_lists(dialer, *id, conn, keys, &progress, now, allow_private)
            }));
        let _ = tokio::time::timeout_at(end, asks).await;
        let ListProgress {
            mut store,
            answered,
            liars,
            lost,
        } = progress.into_inner().expect("relay lists lock");
        // A session whose request was cut is kept, and the node not scored:
        // each request has its own stream, the next ones do not wait for it.
        for (id, conn) in conns {
            if !lost.contains(&id) {
                self.keep_conn(id, conn);
            }
        }
        for id in liars {
            self.score(id, ScoreEvent::Failure);
        }
        // No answer: nothing changed, and the next sync asks again.
        if answered {
            store.note_relays_asked(now);
            if let Err(e) = store.save(self.core) {
                tracing::warn!("relay lists not saved: {e}");
            }
        }
    }

    /// Stage 1 (view), shared by both modes, before the bootstrap.
    fn prepare(&mut self, manual_nodes: &[(NodeId, SocketAddr)], builtin: &[BootstrapEntry]) {
        let now = self.now;
        for &(id, addr) in manual_nodes {
            self.state.view.add_manual(id, addr, now);
        }
        self.state.view.expire(now);
        self.state.view.decay_scores(now);
        self.state.fallbacks.prune(now);
        self.state.prune_down_failed(now);
        self.save();
        let mut seeds: Vec<(NodeId, Vec<SocketAddr>)> = self
            .state
            .view
            .entries()
            .filter(|(_, e)| e.manual)
            .map(|(id, e)| (*id, e.addrs()))
            .collect();
        seeds.sort_unstable_by_key(|(id, _)| id.0);
        for b in builtin {
            if !self.blocked(&b.id) && !seeds.iter().any(|(id, _)| *id == b.id) {
                seeds.push((b.id, vec![b.addr]));
            }
        }
        self.seeds = seeds;
    }

    /// The bootstrap of stage 1, when too few nodes are reachable; a quick
    /// sync bootstraps only from an empty view.
    async fn bootstrap(&mut self, builtin: &[BootstrapEntry]) {
        let now = self.now;
        let bootstrap = match self.mode {
            Mode::Full => self.reachable() < MIN_REACHABLE,
            Mode::Quick => self.state.view.is_empty(),
        };
        if bootstrap && !self.over() {
            let hints = self.core.contact_node_hints().unwrap_or_default();
            let observed = Observed::new(self.dialer);
            let mut rng = rand::rng();
            let boot = discover::bootstrap(
                &mut self.state.view,
                hints,
                builtin,
                &observed,
                &mut rng,
                &mut self.budget,
                now,
            );
            let _ = tokio::time::timeout_at(self.deadline, boot).await;
            self.apply_observed(observed);
            self.save();
        }
    }

    /// Quick sync: my mailboxes of yesterday and today, those where a
    /// message I sent awaits its ack (a receipt wake-up finds it there) and
    /// those of my deposited packets past their expiry (an expiry wake-up
    /// gets its verdict), then receipts.
    async fn run_quick(&mut self, builtin: &[BootstrapEntry]) {
        self.prepare(&[], builtin);
        self.bootstrap(builtin).await;
        let today = day_of(self.now);
        let days = [today.saturating_sub(1), today];
        let read = self.core.own_mailboxes(&days).and_then(|mut own| {
            own.extend(self.core.awaited_ack_mailboxes(self.now)?);
            Ok(own)
        });
        let own = match read {
            Ok(m) => m,
            Err(e) => {
                self.report.error = Some(e.to_string());
                return;
            }
        };
        self.load_verdicts();
        // Introductions apart, with their own small budget, after the
        // sessions: a flood there cannot take the sessions' bytes. My rescue
        // device's in a stage of their own, on sessions of their own (M5).
        let intro_set: HashSet<MailboxId> =
            self.core.own_intro_mailboxes(&days).into_iter().collect();
        let (intro, mut sessions): (Vec<MailboxId>, Vec<MailboxId>) = own
            .into_iter()
            .map(|(m, _)| m)
            .partition(|m| intro_set.contains(m));
        let (mut intro, mut rescue) = self.split_rescue(intro);
        for list in [&mut sessions, &mut intro, &mut rescue] {
            list.sort_unstable_by_key(|m| m.0);
            list.dedup();
        }
        let polled_sessions = self.fetch_stage(&sessions, FetchKind::Sessions).await;
        // Introductions the deadline left no time for are not fetched.
        // `intro_partial` only for a stage that ran, as before M5.
        let mut polled_intro = intro.is_empty();
        if !intro.is_empty() && !self.over() {
            polled_intro = self.fetch_stage(&intro, FetchKind::Intro).await;
            self.report.intro_partial = !polled_intro;
        }
        let mut polled_rescue = rescue.is_empty();
        if !rescue.is_empty() && !self.over() {
            polled_rescue = self.rescue_stage(&rescue).await;
            self.report.intro_partial |= !polled_rescue;
        }
        polled_intro &= polled_rescue;
        self.verdict_stage().await;
        self.report.fetched_all =
            polled_sessions && polled_intro && self.report.receive_errors == 0;
        self.give_verdicts();
        if !self.over() {
            self.deposit_stage(true).await;
        }
    }

    /// `intro` split into my own introduction mailboxes and my rescue
    /// device's (`Core::watched_rescue_mailboxes`, on the device that holds
    /// the root; none elsewhere), in their order.
    fn split_rescue(&self, intro: Vec<MailboxId>) -> (Vec<MailboxId>, Vec<MailboxId>) {
        let rescue: HashSet<MailboxId> = self
            .core
            .watched_rescue_mailboxes(self.now)
            .into_iter()
            .map(|(m, _)| m)
            .collect();
        intro.into_iter().partition(|m| !rescue.contains(m))
    }

    /// Fetches my rescue device's introduction mailboxes `rescue` in a
    /// stage of their own (M5, `FetchKind::Rescue`): never in a request
    /// with another mailbox, each on a session dialled for it. True if
    /// every one was fetched in full (none: true); the deadline over: false.
    async fn rescue_stage(&mut self, rescue: &[MailboxId]) -> bool {
        if rescue.is_empty() {
            return true;
        }
        if self.over() {
            return false;
        }
        self.fetch_stage(rescue, FetchKind::Rescue).await
    }

    /// Reads the packets awaiting a verdict at the start of the sync
    /// (`Core::awaiting_verdict_packets`), with the nodes the ledger says
    /// accepted each one. A read error leaves the verdicts to a later sync.
    fn load_verdicts(&mut self) {
        let awaiting = match self.core.awaiting_verdict_packets(self.now) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("packets awaiting a verdict not read: {e}");
                return;
            }
        };
        for a in awaiting {
            let holders: HashSet<NodeId> = self
                .state
                .ledger
                .holders(&content_hash(&a.bytes))
                .into_iter()
                .collect();
            self.verdict_boxes.insert(a.mailbox);
            let responsibles = self.state.view.responsibles(&a.mailbox, self.now);
            self.verdict_responsibles
                .entry(a.mailbox)
                .or_default()
                .extend(responsibles);
            self.verdict_packets.insert(a.packet, (a.mailbox, holders));
        }
    }

    /// `node` accepted `packet`, by its full id in the deposit ledger (a
    /// short id could be shared by another node).
    pub(super) fn accepted_by(&self, packet: &PacketId, node: &NodeId) -> bool {
        self.verdict_packets
            .get(packet)
            .is_some_and(|(_, holders)| holders.contains(node))
    }

    /// The network answered for `packet` (spec §15.5): every node that
    /// accepted it (full ids in the deposit ledger) and every current
    /// responsible of its mailbox (the view at the start of the sync)
    /// served the mailbox in full from the start. A receipt lands on one
    /// responsible only and reaches the others by replication, which never
    /// reaches a holder that left the responsible set: any of them may be
    /// the only one holding it. With none to ask, no answer.
    fn answered_for(&self, packet: &PacketId) -> bool {
        let Some((mailbox, holders)) = self.verdict_packets.get(packet) else {
            return false;
        };
        let Some(nodes) = self.answered.get(mailbox) else {
            return false;
        };
        let responsibles = self.verdict_responsibles.get(mailbox);
        let required = holders
            .iter()
            .chain(responsibles.into_iter().flatten())
            .collect::<HashSet<_>>();
        !required.is_empty() && required.into_iter().all(|n| nodes.contains(n))
    }

    /// Every packet awaiting a verdict in `mailbox` has its answer.
    pub(super) fn verdict_settled(&self, mailbox: &MailboxId) -> bool {
        self.verdict_packets
            .iter()
            .filter(|(_, (m, _))| m == mailbox)
            .all(|(p, _)| self.answered_for(p))
    }

    /// Fetches, after every other fetch, the verdict mailboxes still
    /// without their answer, in a stage of their own with the introduction
    /// budget (they may be a contact's introduction mailbox, which anyone
    /// can fill): the nodes that accepted the packet first.
    async fn verdict_stage(&mut self) {
        let mut boxes: Vec<MailboxId> = self
            .verdict_boxes
            .iter()
            .filter(|m| !self.verdict_settled(m))
            .copied()
            .collect();
        if boxes.is_empty() || self.over() {
            return;
        }
        boxes.sort_unstable_by_key(|m| m.0);
        self.fetch_stage(&boxes, FetchKind::Verdict).await;
    }

    /// The failure verdict (spec §15.5), once the fetches are over and
    /// their items processed (an ack found has made its message
    /// `Received`): each deposited packet that expired
    /// `REPLICATION_SLACK_SECS` before this sync started fails when the
    /// network answered for its mailbox (`answered_for`) and nothing
    /// fetched was the packet or an ack for it. Otherwise it waits for a
    /// later sync.
    fn give_verdicts(&mut self) {
        let due = self.now.saturating_sub(REPLICATION_SLACK_SECS);
        let Ok(awaiting) = self.core.awaiting_verdict(due) else {
            return;
        };
        for (packet, _) in awaiting {
            if self.answered_for(&packet) && !self.seen_ids.contains(&packet) {
                let _ = self.core.confirm_expired(packet, self.now);
            }
        }
    }

    /// Notes the packets among fetched `items` and those their receipts
    /// acknowledge (`seen_ids`).
    fn note_seen(&mut self, items: &[Vec<u8>]) {
        for item in items {
            let Ok(p) = Packet::decode(item) else {
                continue;
            };
            if p.kind == Kind::Ack
                && let Some(target) = p.payload.get(..16)
                && let Ok(target) = <[u8; 16]>::try_from(target)
            {
                self.seen_ids.insert(PacketId(target));
            }
            self.seen_ids.insert(p.id);
        }
    }

    /// Closes the connections, saves, logs, and returns the report.
    async fn finish(mut self) -> SyncReport {
        // Two seconds for all the closings together; a connection still
        // open then is dropped.
        let close_end = Instant::now() + CLOSE_TIMEOUT;
        for (_, conn) in std::mem::take(&mut self.conns) {
            let close = self.dialer.close(conn);
            let _ = tokio::time::timeout_at(close_end, close).await;
        }
        if self.down {
            let failed: Vec<NodeId> = self.dial_failed.iter().copied().collect();
            self.state.note_down_failures(failed, self.now);
        }
        // Page sizes grow back once per full sync: quick syncs, one per
        // wake-up, would undo a slow link's back-off within the hour.
        if self.mode == Mode::Full {
            self.state.recover_page_bytes(&self.page_confirmed);
        }
        // Latency of the nodes still in the view (one note per session).
        for (id, samples) in std::mem::take(&mut self.rtt) {
            if self.state.view.get(&id).is_some() {
                self.state.note_latency(id, &samples);
            }
        }
        self.save();
        for (_, (id, s)) in std::mem::take(&mut self.stats) {
            let node = short_id(&id);
            // The core keeps only the packets that carry a message.
            for packet in &s.fetched_ids {
                let _ = self
                    .core
                    .record_route(*packet, RouteStep::Fetched, &node, self.now);
            }
            if s.fetched {
                let _ = self.core.log_transport_event(
                    TransparencyEvent::NodeFetch {
                        node: node.clone(),
                        mailboxes: s.mailboxes,
                        received: s.received,
                    },
                    self.now,
                );
            }
            if s.deposited + s.refused > 0 {
                let _ = self.core.log_transport_event(
                    TransparencyEvent::NodeDeposit {
                        node,
                        count: s.deposited,
                        refused: s.refused,
                    },
                    self.now,
                );
            }
        }
        self.report.network_up = self.network_up();
        self.report.view_size = self.state.view.len();
        // The FFI reopens the core on every call: the notices are taken
        // from this core, now.
        self.report.failed = self.core.take_failed_notices();
        self.report
    }

    /// The deadline passed, or the network is down.
    fn over(&self) -> bool {
        self.down || Instant::now() >= self.deadline
    }

    fn network_up(&self) -> bool {
        self.report.network_up
    }

    /// Confirmed nodes, not avoided, with an address.
    fn reachable(&self) -> usize {
        self.state
            .view
            .entries()
            .filter(|(_, e)| e.confirmed && !e.avoided(self.now) && !e.addrs().is_empty())
            .count()
    }

    fn save(&mut self) {
        if let Err(e) = self.state.save(self.core) {
            tracing::warn!("network state not saved: {e}");
            self.report.state_unsaved = true;
        }
    }

    fn stats(&mut self, id: NodeId) -> &mut NodeStats {
        &mut self
            .stats
            .entry(id.0)
            .or_insert_with(|| (id, NodeStats::default()))
            .1
    }

    /// `id` answered (a refusal included): the network is up, and the
    /// failures waiting for a node other than theirs to answer count now.
    fn answered(&mut self, id: NodeId) {
        self.report.network_up = true;
        if !self.answerers.insert(id) || self.pending_failures.is_empty() {
            return;
        }
        for f in std::mem::take(&mut self.pending_failures) {
            if self.other_answered(f) {
                self.apply(f, ScoreEvent::Failure);
            } else {
                self.pending_failures.push(f);
            }
        }
    }

    /// A node other than `id` answered during this sync (spec §5.1: a
    /// failure counts only then; the only node that answers is not blamed
    /// for its own later timeout).
    fn other_answered(&self, id: NodeId) -> bool {
        self.answerers.iter().any(|a| *a != id)
    }

    /// Applies a score event. A node takes at most one failure per sync,
    /// whatever failed (fetch, deposit, lookup, ping, audit); a failure
    /// waits until another node answered.
    fn score(&mut self, id: NodeId, event: ScoreEvent) {
        if matches!(event, ScoreEvent::Success | ScoreEvent::Found) {
            self.state.down_failed.remove(&id);
        }
        if event == ScoreEvent::Failure {
            if !self.penalized.insert(id) {
                return;
            }
            if !self.other_answered(id) {
                self.pending_failures.push(id);
                return;
            }
        }
        self.apply(id, event);
    }

    fn apply(&mut self, id: NodeId, event: ScoreEvent) {
        if let Some(reason) =
            self.state
                .view
                .apply_score(&id, event, self.now, self.report.network_up)
        {
            self.log_avoided(id, reason);
        }
    }

    fn log_avoided(&mut self, id: NodeId, reason: AvoidReason) {
        let node = short_id(&id);
        let _ = self.core.log_transport_event(
            TransparencyEvent::NodeAvoided {
                node: node.clone(),
                reason,
            },
            self.now,
        );
        self.report.avoided.push(node);
    }

    /// A dial to `id` failed or timed out: `fail`, and remembered for
    /// `note_down_failures` should the network turn out to be down.
    fn fail_dial(&mut self, id: NodeId) {
        self.dial_failed.insert(id);
        self.fail(id);
    }

    /// A node failed (connection, timeout, invalid answer); while no node
    /// has answered, failures are counted for `confirm_down`.
    fn fail(&mut self, id: NodeId) {
        self.failed.insert(id);
        self.conns.remove(&id);
        self.unused.remove(&id);
        self.score(id, ScoreEvent::Failure);
        if !self.report.network_up {
            self.dial_failures = self.dial_failures.saturating_add(1);
        }
    }

    /// While no node has answered and `DOWN_AFTER_FAILURES` dials failed:
    /// one node added by hand or built-in, not tried yet, is dialled. If it
    /// answers the sync goes on; otherwise (or with none left) the network
    /// is down and the sync ends.
    async fn confirm_down(&mut self) {
        if self.down || self.report.network_up || self.dial_failures < DOWN_AFTER_FAILURES {
            return;
        }
        if self.probed {
            self.down = true;
            return;
        }
        self.probed = true;
        let candidate = self
            .seeds
            .iter()
            .find(|(id, _)| {
                !self.dialed.contains(id) && !self.failed.contains(id) && !self.blocked(id)
            })
            .cloned();
        let Some((id, addrs)) = candidate else {
            self.down = true;
            return;
        };
        self.dialed.insert(id);
        self.tried = true;
        match tokio::time::timeout_at(self.deadline, self.dialer.connect(id, &addrs)).await {
            Ok(Ok(conn)) => {
                self.answered(id);
                self.state.view.confirm(&id, self.now);
                self.keep_conn(id, conn);
                self.unused.insert(id);
            }
            Ok(Err(DialError::Refused(_))) => {
                self.answered(id);
                self.failed.insert(id);
            }
            Ok(Err(DialError::NoAddress)) => {
                self.failed.insert(id);
                self.down = true;
            }
            Ok(Err(_)) => {
                self.failed.insert(id);
                self.dial_failed.insert(id);
                self.down = true;
            }
            // The sync's own deadline cut the probe: nothing proven, the
            // sync ends without taking the network as down.
            Err(_) => {}
        }
    }

    /// Outcomes of the lookups and pings made through `observed`. A node
    /// that failed (timeouts included) is not dialled again this sync.
    fn apply_observed(&mut self, observed: Observed<'_, D>) {
        let outcomes = observed.outcomes.into_inner().unwrap_or_default();
        if !outcomes.is_empty() {
            self.tried = true;
        }
        for (id, o) in &outcomes {
            if matches!(o, Observation::Answered | Observation::Refused) {
                self.answered(*id);
            }
        }
        for (id, o) in outcomes {
            match o {
                Observation::Answered => self.score(id, ScoreEvent::Success),
                Observation::Refused => {}
                Observation::Failed => self.fail_dial(id),
                Observation::Cut => {
                    self.cut.insert(id);
                }
            }
        }
    }

    /// Nodes not to ask again this sync: failed, rate-limited or left out.
    fn excluded(&self) -> HashSet<NodeId> {
        let mut out: HashSet<NodeId> = self.failed.union(&self.limited).copied().collect();
        out.extend(&self.left_out);
        out
    }

    /// Nodes lookups and candidate pings leave out: `excluded`, plus those
    /// cut short by a lookup or ping cap this sync.
    fn lookup_excluded(&self) -> HashSet<NodeId> {
        let mut out = self.excluded();
        out.extend(self.cut.iter().copied());
        out
    }

    /// The kept connection to `id`, or a new one, and whether it was just
    /// opened (no request made on it yet). `None` if the node cannot be
    /// reached (it is then marked failed) or the deadline is over.
    async fn take_conn(&mut self, id: NodeId) -> Option<(D::Conn, bool)> {
        if let Some(c) = self.conns.remove(&id) {
            return Some((c, self.unused.remove(&id)));
        }
        self.confirm_down().await;
        if self.down
            || self.failed.contains(&id)
            || self.limited.contains(&id)
            || self.left_out.contains(&id)
            || self.blocked(&id)
        {
            return None;
        }
        // The seed probe may have opened it.
        if let Some(c) = self.conns.remove(&id) {
            return Some((c, self.unused.remove(&id)));
        }
        let addrs = self
            .state
            .view
            .get(&id)
            .map(|e| e.addrs())
            .unwrap_or_default();
        // Nothing to dial: not a try, and nothing the node can be blamed for.
        if addrs.is_empty() {
            self.failed.insert(id);
            return None;
        }
        self.dialed.insert(id);
        let start = Instant::now();
        let dial = tokio::time::timeout_at(self.deadline, self.dialer.connect(id, &addrs)).await;
        if !matches!(dial, Ok(Err(DialError::NoAddress))) {
            self.tried = true;
        }
        match dial {
            // The sync's own deadline: no failure, but the next sync must
            // not spend itself on the same relay.
            Err(_) => {
                if start.elapsed() >= SILENT_AFTER && !self.answerers.contains(&id) {
                    self.state.note_down_failures([id], self.now);
                }
                None
            }
            Ok(Ok(conn)) => {
                self.answered(id);
                // A pinned handshake proves the node.
                self.state.view.confirm(&id, self.now);
                self.note_rtt(id, &conn);
                Some((conn, true))
            }
            // A refusal proves the network is up; the node is neutral.
            Ok(Err(DialError::Refused(_))) => {
                self.answered(id);
                self.failed.insert(id);
                None
            }
            Ok(Err(DialError::NoAddress)) => {
                self.failed.insert(id);
                None
            }
            Ok(Err(_)) => {
                self.fail_dial(id);
                self.confirm_down().await;
                None
            }
        }
    }

    /// Deposits the send queue following `plan_deposits`, redoing the plan
    /// when a node drops out (failure, rate limit) or a fallback lookup
    /// enriched the view. `acks_only`: receipts only (the pass after the
    /// introduction fetch).
    async fn deposit_stage(&mut self, acks_only: bool) {
        let now = self.now;
        let Ok(mut outbox) = self.core.pending_outbox(now) else {
            return;
        };
        // The ledger also keeps the packets awaiting a verdict: who
        // accepted them decides whose answer counts (`answered_for`).
        let mut live = outbox.clone();
        if let Ok(awaiting) = self.core.awaiting_verdict_packets(now) {
            live.extend(awaiting.into_iter().map(|a| a.bytes));
        }
        plan::prune(&mut self.state.ledger, &live, now);
        if self.reserve.is_some() || !acks_only {
            let hashes: HashSet<[u8; 32]> = live.iter().map(|b| content_hash(b)).collect();
            self.reserve().prune(&hashes);
        }
        let mut pow_exhausted = false;
        let mut not_responsible: HashMap<MailboxId, HashSet<NodeId>> = HashMap::new();
        let mut fallback_tried: HashSet<MailboxId> = HashSet::new();
        // Furthest expiry each node dialled in this stage accepts, when its
        // protocol is older than ours: for a packet beyond it, the node is
        // unavailable and the next responsibles stand in.
        let mut old_nodes: HashMap<NodeId, u64> = HashMap::new();
        'plan: loop {
            let excluded = self.excluded();
            let run = &*self;
            let deposits = plan_packet_deposits(
                &outbox,
                &self.state.ledger,
                |p| {
                    run.ranked(&p.mailbox)
                        .into_iter()
                        .filter(|n| !excluded.contains(n))
                        .filter(|n| !old_nodes.get(n).is_some_and(|max| too_old(p, *max, now)))
                        .collect()
                },
                now,
            );
            for d in deposits {
                if self.over() {
                    break 'plan;
                }
                if !d.is_ack
                    && (pow_exhausted || acks_only || Instant::now() >= self.message_cutoff)
                {
                    continue;
                }
                // A kept session may have died since its last request (cut
                // connection, idle timeout): one new dial before the node
                // is failed.
                let mut redialled = false;
                let (conn, reply) = loop {
                    let Some((mut conn, fresh)) = self.take_conn(d.node).await else {
                        if self.over() {
                            break 'plan;
                        }
                        continue 'plan;
                    };
                    // An expiry this node's protocol refuses but a newer
                    // node accepts: the node is unavailable for the packet
                    // and the plan is redone without it (the next
                    // responsible stands in). Not tried, not scored, never
                    // dropped. Each node is learned once: the replans end.
                    let max = self.note_protocol(d.node, &conn);
                    if Packet::decode(&d.bytes).is_ok_and(|p| too_old(&p, max, now)) {
                        self.keep_conn(d.node, conn);
                        old_nodes.insert(d.node, max);
                        continue 'plan;
                    }
                    // Noted before the request: the node may store the
                    // packet and its answer be lost (spec §14.1).
                    if let Ok(p) = Packet::decode(&d.bytes)
                        && let Err(e) = self.core.record_deposit_tried(p.id, now)
                    {
                        tracing::warn!("deposit try not recorded: {e}");
                    }
                    // The packet's admission proof, the same on every node
                    // (receipts need none).
                    let proof = if d.is_ack {
                        None
                    } else {
                        self.reserve().proof(content_hash(&d.bytes), now)
                    };
                    let deposit =
                        self.dialer
                            .deposit(&mut conn, &d.bytes, proof.as_ref(), self.pow_left);
                    let until = if d.is_ack {
                        self.deadline
                    } else {
                        self.message_cutoff
                    };
                    let Ok(reply) = tokio::time::timeout_at(until, deposit).await else {
                        break 'plan;
                    };
                    self.pow_left = self.pow_left.saturating_sub(reply.pow_spent);
                    match &reply.outcome {
                        Err(e) if !fresh && !redialled && dead_session(e) => redialled = true,
                        _ => break (conn, reply),
                    }
                };
                // A refused proof (a lapsed token, a node that learned a
                // newer bulletin): one fresh token, one more try.
                let refused_proof =
                    reply.outcome == Ok(DepositOutcome::Answered(Err(ErrorReason::NotAdmitted)));
                let (conn, reply) = if !d.is_ack
                    && refused_proof
                    && self.admission_retried.insert(content_hash(&d.bytes))
                {
                    match self.redeposit_admitted(d.node, conn, &d.bytes, reply).await {
                        Some(again) => again,
                        None => break 'plan,
                    }
                } else {
                    (conn, reply)
                };
                let node_max = self.dialer.max_expiry_secs(&conn);
                let result = match reply.outcome {
                    Ok(DepositOutcome::Answered(result)) => result,
                    Ok(DepositOutcome::PowBudget) => {
                        self.keep_conn(d.node, conn);
                        pow_exhausted = true;
                        self.report.pow_exhausted = true;
                        continue;
                    }
                    Err(_) => {
                        self.fail(d.node);
                        self.save();
                        continue 'plan;
                    }
                };
                self.answered(d.node);
                self.keep_conn(d.node, conn);
                let event = record_outcome(
                    &mut self.state.ledger,
                    content_hash(&d.bytes),
                    d.node,
                    &result,
                    now,
                );
                self.score(d.node, event);
                self.tally(&d, &result);
                self.save();
                match result {
                    // An expiry beyond what any node accepts by our own
                    // clock is never accepted: out of the queue. Otherwise
                    // the node's clock is the likely culprit: that node
                    // failed, the packet stays queued for the others.
                    Err(ErrorReason::TooFarInFuture) => {
                        let too_far = Packet::decode(&d.bytes)
                            .is_ok_and(|p| u64::from(p.expires_at) > now.saturating_add(node_max));
                        if too_far {
                            let _ = self.core.drop_outbox_packet(&d.bytes, now);
                            outbox.retain(|b| *b != d.bytes);
                        } else {
                            self.fail(d.node);
                            self.save();
                        }
                        continue 'plan;
                    }
                    Err(ErrorReason::RateLimited) => {
                        self.limited.insert(d.node);
                        continue 'plan;
                    }
                    Err(ErrorReason::NotResponsible) => {
                        let Ok(p) = Packet::decode(&d.bytes) else {
                            continue;
                        };
                        let nodes = not_responsible.entry(p.mailbox).or_default();
                        nodes.insert(d.node);
                        if self.mode == Mode::Full
                            && nodes.len() >= NOT_RESPONSIBLE_FALLBACK
                            && fallback_tried.insert(p.mailbox)
                            && self.fallback(&p.mailbox).await
                        {
                            continue 'plan;
                        }
                    }
                    _ => {}
                }
            }
            break;
        }
        if self.reserve.is_some() {
            self.save_reserve();
        }
    }

    /// The bulletin's admission section, when it lists a gate.
    fn admission_section(&self) -> Option<barking_proto::admission::Section> {
        let json = self.core.bulletin_admission().ok().flatten()?;
        let value: serde_json::Value = serde_json::from_str(&json).ok()?;
        barking_proto::admission::Section::parse(Some(&value)).filter(|s| !s.gates.is_empty())
    }

    /// The admission reserve, read on first use, past days dropped.
    fn reserve(&mut self) -> &mut Reserve {
        let now = self.now;
        let core = &*self.core;
        self.reserve.get_or_insert_with(|| {
            let bytes = core
                .transport_state(crate::admission::STATE_KEY)
                .ok()
                .flatten();
            let mut r = Reserve::decode(bytes.as_deref());
            r.discard_past(day_of(now));
            r
        })
    }

    fn save_reserve(&mut self) {
        let Some(r) = &self.reserve else {
            return;
        };
        if let Err(e) = self
            .core
            .set_transport_state(crate::admission::STATE_KEY, &r.encode())
        {
            tracing::warn!("admission reserve not saved: {e}");
        }
    }

    /// Asks for the batch of tokens the reserve is due, if any (anti-abuse
    /// spec §8.3).
    async fn admission_stage(&mut self) {
        let Some(section) = self.admission_section() else {
            return;
        };
        let now = self.now;
        if let Some(day) = self.reserve().due(now, &section, &mut rand::rng()) {
            self.request_tokens(&section, day, None).await;
        }
        self.save_reserve();
    }

    /// Asks a batch of `day` of one of the bulletin's gates, through a node
    /// picked at random among those that answered during this sync, gates
    /// and `skip` aside (spec §8.7: the gate's operator should not also
    /// see the address). Nothing about the request is logged. True if
    /// tokens came.
    async fn request_tokens(
        &mut self,
        section: &barking_proto::admission::Section,
        day: u32,
        skip: Option<NodeId>,
    ) -> bool {
        let now = self.now;
        let Some(key) = section.key(day).cloned() else {
            return false;
        };
        if section.gates.is_empty() || self.reserve().refused_today(now) {
            return false;
        }
        let gates: HashSet<NodeId> = section.gates.iter().map(|g| g.id).collect();
        let mut relays: Vec<NodeId> = self
            .answerers
            .iter()
            .filter(|n| !gates.contains(n) && Some(**n) != skip)
            .filter(|n| !self.failed.contains(n) && !self.limited.contains(n))
            .copied()
            .collect();
        relays.sort_unstable_by_key(|n| n.0);
        let mut rng = rand::rng();
        let pick = |len: usize, rng: &mut rand::rngs::ThreadRng| {
            (rand_core::Rng::next_u64(rng) % len as u64) as usize
        };
        if relays.is_empty() {
            self.report.admission = Some(AdmissionStatus::NoRelay);
            return false;
        }
        let relay = relays[pick(relays.len(), &mut rng)];
        let gate = section.gates[pick(section.gates.len(), &mut rng)].clone();
        let started = std::time::Instant::now();
        let Some(batch) = Batch::new(&key, &mut rng) else {
            return false;
        };
        let request = match self
            .core
            .issue_request(day, batch.blinded.clone(), &mut rng)
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("token request not made: {e}");
                return false;
            }
        };
        let Ok(sealed) = request.seal(&gate.seal, &mut rng) else {
            return false;
        };
        let mut compute = started.elapsed();
        let Some((mut conn, _)) = self.take_conn(relay).await else {
            self.report.admission = Some(AdmissionStatus::NoRelay);
            return false;
        };
        let call = self
            .dialer
            .issue(&mut conn, gate.id, &sealed, self.pow_left);
        let Ok(reply) = tokio::time::timeout_at(self.deadline, call).await else {
            return false;
        };
        self.pow_left = self.pow_left.saturating_sub(reply.pow_spent);
        let mut down_bytes = 0;
        let status = match reply.outcome {
            Ok(IssueOutcome::Answered(result)) => {
                self.answered(relay);
                self.keep_conn(relay, conn);
                match result {
                    Ok(answer) => {
                        down_bytes = answer.len() as u64;
                        let opened_at = std::time::Instant::now();
                        let status = match barking_core::admission::IssueAnswer::open(
                            &request.reply_key,
                            &answer,
                        ) {
                            Ok(answer) => match batch.finish(&key, answer) {
                                Ok(tokens) => {
                                    self.reserve().add(day, tokens);
                                    AdmissionStatus::Issued { day }
                                }
                                Err(status) => status,
                            },
                            Err(_) => AdmissionStatus::BadAnswer,
                        };
                        compute += opened_at.elapsed();
                        status
                    }
                    Err(_) => AdmissionStatus::GateUnreachable,
                }
            }
            Ok(IssueOutcome::PowBudget) => {
                self.keep_conn(relay, conn);
                self.report.pow_exhausted = true;
                return false;
            }
            Err(_) => {
                self.fail(relay);
                return false;
            }
        };
        if matches!(status, AdmissionStatus::Refused(_)) {
            self.reserve().refused(now);
        }
        self.report.admission = Some(status);
        self.report.admission_cost = Some(AdmissionCost {
            wall_ms: started.elapsed().as_millis() as u64,
            compute_ms: compute.as_millis() as u64,
            up_bytes: sealed.len() as u64,
            down_bytes,
        });
        self.save_reserve();
        matches!(status, AdmissionStatus::Issued { .. })
    }

    /// Deposits again on `conn` a packet whose proof `node` refused, with a
    /// fresh token, after asking for a batch of today when none is left.
    /// No token to be had: the first answer stands. `None`: the deadline
    /// passed.
    async fn redeposit_admitted(
        &mut self,
        node: NodeId,
        mut conn: D::Conn,
        bytes: &[u8],
        first: DepositReply,
    ) -> Option<(D::Conn, DepositReply)> {
        let now = self.now;
        let hash = content_hash(bytes);
        self.reserve().forget(&hash);
        let today = day_of(now);
        let r = self.reserve();
        if r.count(today) + r.count(today + 1) == 0
            && let Some(section) = self.admission_section()
        {
            self.request_tokens(&section, today, Some(node)).await;
        }
        let Some(proof) = self.reserve().proof(hash, now) else {
            return Some((conn, first));
        };
        let call = self
            .dialer
            .deposit(&mut conn, bytes, Some(&proof), self.pow_left);
        let reply = tokio::time::timeout_at(self.deadline, call).await.ok()?;
        self.pow_left = self.pow_left.saturating_sub(reply.pow_spent);
        Some((conn, reply))
    }

    /// Counts a deposit's outcome. An accepted one is recorded in the core
    /// at once (message or receipt): an app killed later in the sync keeps
    /// it.
    fn tally(&mut self, d: &plan::PlannedDeposit, result: &Result<(), ErrorReason>) {
        if result.is_ok()
            && let Ok(p) = Packet::decode(&d.bytes)
            && let Err(e) = self.core.record_deposit(p.id, &short_id(&d.node), self.now)
        {
            tracing::warn!("deposit not recorded: {e}");
        }
        let s = self.stats(d.node);
        match result {
            Ok(()) => {
                s.deposited = s.deposited.saturating_add(1);
                if d.is_ack {
                    self.report.acks_deposited += 1;
                } else if d.first_copy {
                    self.report.first_copies += 1;
                } else {
                    self.report.extra_copies += 1;
                }
            }
            // A receipt ahead of its packet is neither: it is redeposited.
            Err(ErrorReason::UnknownAckTarget) if d.is_ack => {}
            Err(ErrorReason::RateLimited) => {}
            Err(_) => {
                s.refused = s.refused.saturating_add(1);
                self.report.refused += 1;
            }
        }
    }

    /// Fallback lookup on `mailbox` if due and time is left. True if it ran.
    async fn fallback(&mut self, mailbox: &MailboxId) -> bool {
        if self.over() || !self.state.fallbacks.due(mailbox, self.now) {
            return false;
        }
        let exclude = self.lookup_excluded();
        let observed = Observed::new(self.dialer);
        let lookup = discover::fallback_lookup(
            &mut self.state.view,
            &observed,
            &exclude,
            mailbox,
            &mut self.state.fallbacks,
            &mut self.budget,
            self.now,
        );
        let _ = tokio::time::timeout_at(self.deadline, lookup).await;
        self.apply_observed(observed);
        self.save();
        true
    }

    /// The turn of the rotation over my rescue mailboxes' fallback lookups
    /// (`RESCUE_FALLBACK_TURNS`); 0 when none is stored or it is unreadable.
    fn rescue_fallback_turn(&self) -> u32 {
        self.core
            .transport_state(RESCUE_FALLBACK_KEY)
            .ok()
            .flatten()
            .and_then(|b| <[u8; 4]>::try_from(b.as_slice()).ok())
            .map_or(0, |b| u32::from_le_bytes(b) % RESCUE_FALLBACK_TURNS)
    }

    /// Random lookups, candidate confirmation, fallback lookups while the
    /// view is small (my rescue mailboxes in turns), then the node hints of
    /// my contact card.
    async fn maintenance(&mut self, sessions: &[MailboxId], intro: &[MailboxId]) {
        let now = self.now;
        self.report.maintenance_done = true;
        let count = if self.state.view.len() < BOOTSTRAP_VIEW {
            BOOTSTRAP_LOOKUPS_PER_SYNC
        } else {
            LOOKUPS_PER_SYNC
        };
        let mut rng = rand::rng();
        // One lookup at a time: a node that failed in one is not asked by
        // the next.
        for _ in 0..count {
            if self.over() {
                break;
            }
            let exclude = self.lookup_excluded();
            let observed = Observed::new(self.dialer);
            let lookups = discover::random_lookups(
                &mut self.state.view,
                &observed,
                &exclude,
                1,
                &mut rng,
                &mut self.budget,
                now,
            );
            let _ = tokio::time::timeout_at(self.deadline, lookups).await;
            self.apply_observed(observed);
        }
        self.save();

        self.confirm_candidates().await;

        if self.state.view.needs_fallback() {
            // My rescue device's mailboxes take turns (`RESCUE_FALLBACK_TURNS`),
            // at most `RESCUE_FALLBACKS_PER_SYNC` per sync; every other
            // mailbox of mine gets its lookup.
            let rescue = self.core.watched_rescue_mailboxes(now);
            let mut mine: Vec<MailboxId> = sessions
                .iter()
                .chain(intro)
                .filter(|m| !rescue.iter().any(|(r, _)| r == *m))
                .copied()
                .collect();
            let turn = self.rescue_fallback_turn();
            let in_turn: Vec<MailboxId> = rescue
                .iter()
                .filter(|(_, d)| d % RESCUE_FALLBACK_TURNS == turn)
                .map(|(m, _)| *m)
                .take(RESCUE_FALLBACKS_PER_SYNC)
                .collect();
            mine.extend(&in_turn);
            if let Ok(outbox) = self.core.pending_outbox(now) {
                mine.extend(
                    outbox
                        .iter()
                        .filter_map(|b| Some(Packet::decode(b).ok()?.mailbox)),
                );
            }
            mine.sort_unstable_by_key(|m| m.0);
            mine.dedup();
            for m in &mine {
                if self.over() {
                    break;
                }
                self.fallback(m).await;
            }
            // The next turn once this one's mailboxes were looked up (or
            // still in their cooldown); a sync cut short tries them again.
            if !in_turn.is_empty() && in_turn.iter().all(|m| !self.state.fallbacks.due(m, now)) {
                let next = (turn + 1) % RESCUE_FALLBACK_TURNS;
                if let Err(e) = self
                    .core
                    .set_transport_state(RESCUE_FALLBACK_KEY, &next.to_le_bytes())
                {
                    tracing::warn!("rescue fallback turn not saved: {e}");
                }
            }
        }

        let all: Vec<MailboxId> = sessions.iter().chain(intro).copied().collect();
        let hints = discover::choose_card_nodes(&self.state.view, &all, &mut rng, now);
        if !hints.is_empty()
            && let Err(e) = self.core.set_card_nodes(hints)
        {
            tracing::warn!("contact card node hints not updated: {e}");
        }
    }

    /// Pings up to `CONFIRMS_PER_SYNC` candidates, most recently seen first:
    /// those that answer as themselves become confirmed.
    async fn confirm_candidates(&mut self) {
        let now = self.now;
        let exclude = self.lookup_excluded();
        let mut candidates: Vec<(NodeId, u64, Vec<SocketAddr>)> = self
            .state
            .view
            .entries()
            .filter(|(id, e)| {
                !e.confirmed && e.record.is_some() && !e.avoided(now) && !exclude.contains(id)
            })
            .map(|(id, e)| (*id, e.last_seen, e.addrs()))
            .collect();
        candidates.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.0.cmp(&b.0.0)));
        candidates.truncate(CONFIRMS_PER_SYNC);
        let observed = Observed::new(self.dialer);
        for (id, _, addrs) in candidates {
            if self.over() {
                break;
            }
            let end = (Instant::now() + CONFIRM_TIMEOUT).min(self.deadline);
            match tokio::time::timeout_at(end, observed.ping(id, &addrs)).await {
                Ok(Ok(record)) => {
                    // A record that is not its own (or not valid): no
                    // successful request.
                    if !confirm(&mut self.state.view, id, record, now) {
                        observed.retract(id);
                    }
                }
                Ok(Err(_)) => {}
                // A cap of the client's, shorter than the dial timeout.
                Err(_) => observed.cut_short(id),
            }
        }
        self.apply_observed(observed);
        self.save();
    }
}

impl<D> Run<'_, D>
where
    D: Dialer + Depositor + Fetcher + Subscriber + Sync,
{
    /// Full sync: stages 2 to 11 after the view (see the module documentation).
    async fn run(&mut self, opts: &SyncOptions) {
        let now = self.now;
        self.prepare(&opts.manual_nodes, &opts.builtin);

        // A store read error aborts the sync: polling a partial list, then
        // `mark_polled`, would skip unread session mailboxes for good.
        let groups = match self.core.watched_mailbox_groups(now) {
            Ok(g) => g,
            Err(e) => {
                self.report.error = Some(e.to_string());
                return;
            }
        };
        let mut sessions = groups.sessions;
        sessions.sort_unstable_by_key(|m| m.0);
        sessions.dedup();
        let mut intro = groups.intro;
        intro.sort_unstable_by_key(|m| m.0);
        intro.dedup();
        let watched: HashSet<MailboxId> = sessions.iter().chain(&intro).copied().collect();
        self.reach_relays(opts, &watched).await;
        self.state.retain_positions(&watched);
        self.load_verdicts();
        // My rescue device's introductions apart, at a random point of the
        // introductions (M5): before or after my own, after the sessions and
        // the deposits they must never delay, before the receipts.
        let (own_intro, rescue) = self.split_rescue(intro.clone());
        let rescue_first = !rescue.is_empty() && rescue_position() == 0;

        let polled_sessions = self.fetch_stage(&sessions, FetchKind::Sessions).await;
        self.report.polled_all_sessions = polled_sessions;

        // Copies for my other devices of reaction packets that expired
        // undeposited go out again, with the current set, in this sync's
        // first deposit (a send to the contact waits for a manual resend).
        // A failure here never stops the sync: what is left stays flagged
        // for the next one. Logged without any content or identifier.
        match self.core.resend_reactions(now, &mut rand::rng()) {
            Ok(r) if r.failed > 0 => {
                tracing::warn!(failed = r.failed, "reaction resend: groups failed");
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "reaction resend failed"),
        }
        // The batch goes through a node that answered this sync. A client
        // with no contact has read no mailbox yet: it asks once the
        // introductions or the bulletin have reached a node, below.
        let had_admission = self.admission_section().is_some();
        let asked_early = !self.over() && !self.answerers.is_empty();
        if asked_early {
            self.admission_stage().await;
        }
        self.deposit_stage(false).await;

        let mut polled_rescue = true;
        if rescue_first {
            polled_rescue = self.rescue_stage(&rescue).await;
        }
        let mut polled_intro = true;
        if !own_intro.is_empty() {
            polled_intro = self.fetch_stage(&own_intro, FetchKind::Intro).await;
        }
        if !rescue_first {
            polled_rescue = self.rescue_stage(&rescue).await;
        }
        if !intro.is_empty() {
            self.report.intro_partial = !(polled_intro && polled_rescue);
            // Receipts of what the introductions brought.
            if !self.over() {
                self.deposit_stage(true).await;
            }
        }
        self.verdict_stage().await;
        self.give_verdicts();

        // Nodes tried and none answered: lookups would only dial dead ends.
        if !self.over() && (self.network_up() || !self.tried) {
            self.maintenance(&sessions, &intro).await;
        }

        if !self.over() && (self.network_up() || !self.tried) {
            self.push_stage(opts.push.as_ref(), false).await;
        }

        if !self.over() {
            self.info_stage(opts.push.as_ref().map(|c| c.relay.id))
                .await;
        }

        if !self.over() {
            self.bulletin_stage().await;
        }
        if !self.over() {
            self.relay_list_stage(&opts.signer_keys, opts.allow_private)
                .await;
        }
        // The bulletin just brought an admission section (the first sync,
        // or a gate newly listed), or no node had answered yet when the
        // batch was due: ask the gate now rather than at the next sync,
        // through the nodes that answered this one.
        let no_relay_yet = !asked_early || self.report.admission == Some(AdmissionStatus::NoRelay);
        if (!had_admission || no_relay_yet) && !self.over() && self.admission_section().is_some() {
            self.admission_stage().await;
        }

        if !self.over() && (self.network_up() || !self.tried) {
            self.cancel_stage().await;
            if !self.wake_unplaced.is_empty() && !self.over() {
                self.push_stage(opts.push.as_ref(), true).await;
            }
        }

        // With no session mailbox, "all polled" also needs a node that
        // answered: otherwise the window would move past unread days.
        self.report.polled_all_sessions &= self.network_up();
        if self.report.polled_all_sessions
            && let Err(e) = self.core.mark_polled(now)
        {
            tracing::warn!("poll date not recorded: {e}");
            self.report.polled_all_sessions = false;
        }
        self.report.fetched_all = self.report.polled_all_sessions
            && !self.report.intro_partial
            && self.report.receive_errors == 0;
    }

    /// The end of stage 1: the bootstrap, and the relays dialled at once
    /// after a silence (see "Silent relays" in the module documentation).
    async fn reach_relays(&mut self, opts: &SyncOptions, watched: &HashSet<MailboxId>) {
        let mut boxes: Vec<MailboxId> = watched.iter().copied().collect();
        if let Ok(outbox) = self.core.pending_outbox(self.now) {
            let packets = outbox.iter().filter_map(|b| Packet::decode(b).ok());
            boxes.extend(packets.map(|p| p.mailbox));
        }
        if !opts.after_silence.is_over() {
            self.dial_at_once(&opts.after_silence, &boxes).await;
        }
        if self.network_up() || self.over() {
            return;
        }
        self.bootstrap(&opts.builtin).await;
    }

    /// Wake subscriptions (stage 6 of the module documentation). `last`: the
    /// round at the end of the sync, only for the places of `wake_unplaced`
    /// on the nodes of `cancel_failed`.
    async fn push_stage(&mut self, cfg: Option<&PushConfig>, last: bool) {
        let now = self.now;
        // Cold start: without a single record there is no responsible to
        // rank, and a new configuration would cancel everything for nothing.
        if cfg.is_some() && !self.state.view.entries().any(|(_, e)| e.record.is_some()) {
            return;
        }
        let mut push = match PushState::load(self.core) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("push state not read, wake subscriptions left as they are: {e}");
                return;
            }
        };
        let loaded = push.clone();
        // My mailboxes for messages (my rescue device's apart: only polled,
        // R52), then those where a message I sent awaits its ack, for acks.
        let wanted: Vec<(MailboxId, u32, SubKind)> = match cfg {
            Some(_) => {
                let today = day_of(now);
                let days: Vec<u32> = (today..=today.saturating_add(HORIZON_DAYS)).collect();
                let read = self.core.own_wake_mailboxes(&days).and_then(|own| {
                    let awaited = self.core.awaited_ack_mailboxes(now)?;
                    Ok(own
                        .into_iter()
                        .map(|(m, d)| (m, d, SubKind::Messages))
                        .chain(awaited.into_iter().map(|(m, d)| (m, d, SubKind::Acks)))
                        .collect())
                });
                match read {
                    Ok(w) => w,
                    Err(e) => {
                        tracing::warn!("mailboxes not read, wake subscriptions skipped: {e}");
                        return;
                    }
                }
            }
            None => Vec::new(),
        };
        let view = &self.state.view;
        let (short, left_out) = (&self.short_lived, &self.left_out);
        let owing = push.owing_nodes();
        // Last round: those given up earlier, the ones that answered
        // something during this sync first, beside those that hold it.
        let given_up = &self.cancel_failed;
        let answered = &self.answerers;
        let ranked = |m: &MailboxId| {
            let mut nodes = view.responsibles_by_score_without(m, left_out, now);
            if last {
                let holds = |n: &NodeId| {
                    let mut boxes = push.subs.iter().filter(|((b, _), _)| b == m);
                    boxes.any(|(_, b)| b.nodes.iter().any(|(h, _)| h == n))
                };
                nodes.retain(|n| given_up.contains(n) || holds(n));
                nodes.sort_by_key(|n| !answered.contains(n));
            }
            nodes
        };
        // Nodes met this sync that speak protocol 3 hold no 7-day packet:
        // newer ones first (`prefer_long_lived`), for both kinds.
        let mut plan = plan_push(
            &push,
            cfg,
            &wanted,
            |m| prefer_long_lived(ranked(m), short, &owing),
            now,
        );
        // A relay left out is silent in this sync only: it keeps what it
        // holds, and others stand in for it until a later plan trims them.
        let left_out = &self.left_out;
        plan.unsubscribe
            .retain(|(_, _, node, _)| !left_out.contains(node));
        // Everything to cancel is set aside first: whatever its node does,
        // the new subscriptions are made without waiting for it.
        push.apply_plan(&plan, cfg, day_of(now));
        if push != loaded && !self.save_push(&push) {
            return;
        }
        // Then cancelled at once where a session is open, and where a new
        // subscription is about to go; elsewhere at the end of the sync.
        let planned: HashSet<SubTask> = plan.subscribe.iter().copied().collect();
        if !last && !self.cancel_round(&mut push, Some(&planned)).await {
            return;
        }
        let Some(cfg) = cfg else {
            return;
        };
        // A node whose cancels failed takes no subscription: another
        // responsible takes its place. One that answers takes it, whatever
        // it still owes: a missing wake-up is worse than a double one, and
        // no rule of the node forbids both (each has its own secret).
        let mut given_up = if last {
            HashSet::new()
        } else {
            self.cancel_failed.clone()
        };
        let mut skipped = given_up.clone();
        let (silence, until) = if last {
            let until = self.deadline.min(Instant::now() + WAKE_LAST_ROUND);
            (WAKE_LAST_SILENCE, until)
        } else {
            (DIAL_TIMEOUT, self.deadline)
        };
        let mut days: HashMap<(MailboxId, SubKind), u32> = HashMap::new();
        for &(m, d, k) in &wanted {
            days.entry((m, k)).or_insert(d);
        }
        let mut queue: VecDeque<SubTask> = plan.subscribe.into_iter().collect();
        if last {
            let unplaced = &self.wake_unplaced;
            queue
                .retain(|(m, k, n)| unplaced.contains(&(*m, *k)) && self.cancel_failed.contains(n));
        }
        // (mailbox, kind, node) refused with `MailboxFull` (the node's cap
        // is per mailbox and kind), and nodes that answered `NodeFull`,
        // during this run.
        let mut full_boxes: HashSet<SubTask> = HashSet::new();
        let mut full_nodes: HashSet<NodeId> = HashSet::new();
        // (mailbox, node) where an ownership proof was sent during this run:
        // at most once each. The proof shows only the day's blinded key
        // (spec B3), never this device's long-term keys.
        let mut owned_tried: HashSet<(MailboxId, NodeId)> = HashSet::new();
        'stage: while let Some((mailbox, kind, node)) = queue.pop_front() {
            if self.over() || Instant::now() >= until {
                break;
            }
            let left_out = push.no_wake.get(&node).is_some_and(|until| *until > now);
            let Some(&day) = days.get(&(mailbox, kind)) else {
                continue;
            };
            if full_nodes.contains(&node) || given_up.contains(&node) {
                // Found full on an earlier mailbox, or its cancels failed:
                // its place goes on.
                let replaced = self.queue_next_responsible(
                    &push,
                    &mut queue,
                    &full_boxes,
                    &skipped,
                    (mailbox, kind),
                    now,
                );
                if !replaced {
                    self.wake_unplaced.insert((mailbox, kind));
                }
                continue;
            }
            if left_out || skipped.contains(&node) {
                continue;
            }
            if !last && self.wake_slow.contains(&node) {
                if queue.iter().any(|(_, _, n)| !self.wake_slow.contains(n)) {
                    queue.push_back((mailbox, kind, node));
                    continue;
                }
                let left = self.deadline.saturating_duration_since(Instant::now());
                if left < 2 * CANCEL_SILENCE {
                    break;
                }
            }
            let mut redialled = false;
            let outcome = loop {
                let dial = if !last && push.owing_nodes().contains(&node) {
                    CANCEL_SILENCE
                } else {
                    silence
                };
                let Some((mut conn, fresh)) = self.push_conn(node, &skipped, dial).await else {
                    if !self.over() {
                        skipped.insert(node);
                        if !last && push.owing_nodes().contains(&node) {
                            self.cancel_failed.insert(node);
                            given_up.insert(node);
                            queue.push_front((mailbox, kind, node));
                        }
                    }
                    continue 'stage;
                };
                if !self.dialer.wake_supported(&conn) {
                    self.keep_conn(node, conn);
                    break None;
                }
                let collapse = push.collapse_for(crate::push::wake_reason(kind), day);
                let (sub, secret) =
                    build_subscription(cfg, mailbox, day, kind, collapse, &mut rand::rng());
                let request = self.dialer.subscribe(&mut conn, &sub, self.pow_left);
                let cut = if last {
                    until.min(Instant::now() + silence)
                } else {
                    self.deadline
                };
                let Ok(reply) = tokio::time::timeout_at(cut, request).await else {
                    if last {
                        skipped.insert(node);
                        continue 'stage;
                    }
                    break 'stage;
                };
                // The request's own round trip: the proof of work is this
                // device's time, not the node's.
                let rtt = self.dialer.rtt_samples(&conn).last().copied();
                if reply.outcome.is_ok() && rtt.is_some_and(|t| t >= WAKE_SLOW) {
                    self.wake_slow.insert(node);
                }
                self.pow_left = self.pow_left.saturating_sub(reply.pow_spent);
                match reply.outcome {
                    Err(e) if !fresh && !redialled && dead_session(&e) => redialled = true,
                    Err(_) => {
                        skipped.insert(node);
                        continue 'stage;
                    }
                    Ok(mut outcome) => {
                        // My intro mailbox found full (third parties may hold
                        // its places): claimed once with a proof, on the same
                        // connection and with the same subscription.
                        if outcome == DepositOutcome::Answered(Err(ErrorReason::MailboxFull))
                            && self.dialer.owner_proof_supported(&conn)
                            && !owned_tried.contains(&(mailbox, node))
                            && let Some(owner) = self.owner_proof(&sub, day)
                        {
                            owned_tried.insert((mailbox, node));
                            let request =
                                self.dialer
                                    .subscribe_owned(&mut conn, &sub, &owner, self.pow_left);
                            let Ok(reply) = tokio::time::timeout_at(self.deadline, request).await
                            else {
                                break 'stage;
                            };
                            self.pow_left = self.pow_left.saturating_sub(reply.pow_spent);
                            // A failure here skips the node without
                            // redialling, on purpose: the node just answered
                            // on this connection, and the proof is not sent
                            // a second time.
                            let Ok(owned) = reply.outcome else {
                                skipped.insert(node);
                                continue 'stage;
                            };
                            outcome = owned;
                        }
                        self.keep_conn(node, conn);
                        break Some((outcome, secret));
                    }
                }
            };
            let mut stop = false;
            match outcome {
                // No wake support announced.
                None => push.note_no_wake(node, now),
                Some((DepositOutcome::Answered(Ok(())), secret)) => {
                    push.note_subscribed(mailbox, kind, day, node, secret);
                    self.report.subscribed += 1;
                }
                Some((DepositOutcome::Answered(Err(ErrorReason::Unsupported)), _)) => {
                    push.note_no_wake(node, now);
                }
                // Full (spec §7): the next responsible takes the place, in
                // this run. A full node is left out as a whole; a full
                // mailbox only for that mailbox.
                Some((DepositOutcome::Answered(Err(ErrorReason::NodeFull)), _)) => {
                    push.note_no_wake(node, now);
                    full_nodes.insert(node);
                    self.queue_next_responsible(
                        &push,
                        &mut queue,
                        &full_boxes,
                        &skipped,
                        (mailbox, kind),
                        now,
                    );
                }
                Some((DepositOutcome::Answered(Err(ErrorReason::MailboxFull)), _)) => {
                    full_boxes.insert((mailbox, kind, node));
                    self.queue_next_responsible(
                        &push,
                        &mut queue,
                        &full_boxes,
                        &skipped,
                        (mailbox, kind),
                        now,
                    );
                }
                // Its cancels may have used up its limit: the others go on.
                Some((DepositOutcome::Answered(Err(ErrorReason::RateLimited)), _))
                    if push.owing_nodes().contains(&node) =>
                {
                    skipped.insert(node);
                    given_up.insert(node);
                    queue.push_front((mailbox, kind, node));
                }
                Some((DepositOutcome::Answered(Err(ErrorReason::RateLimited)), _))
                | Some((DepositOutcome::PowBudget, _)) => stop = true,
                // Any other refusal: this mailbox on this node waits for the
                // next sync.
                Some((DepositOutcome::Answered(Err(_)), _)) => {}
            }
            if !self.save_push(&push) || stop {
                break;
            }
            // The cancels that failed took every session: the bulletin goes
            // on the first one open again.
            if last && !self.bulletin_asked {
                self.bulletin_stage().await;
            }
        }
    }

    /// Proof that this device owns `sub`'s mailbox, its intro mailbox for
    /// `day`; `None` for any other mailbox (sessions included) or kind.
    fn owner_proof(&self, sub: &Subscription, day: u32) -> Option<OwnerProof> {
        if sub.kind != SubKind::Messages {
            return None;
        }
        let signed = self
            .core
            .sign_intro_ownership(&sub.mailbox, day, &subscription_hash(sub))?;
        Some(OwnerProof {
            day,
            blinded: signed.blinded,
            day_key: signed.day_key,
            sig: signed.signature,
        })
    }

    /// Puts first in `queue` the best-ranked responsible of `mailbox` that
    /// neither holds nor is about to receive its subscription of `kind`, is
    /// not left out, was not skipped and did not refuse it as full during
    /// this run. False if there is none.
    fn queue_next_responsible(
        &self,
        push: &PushState,
        queue: &mut VecDeque<SubTask>,
        full_boxes: &HashSet<SubTask>,
        skipped: &HashSet<NodeId>,
        (mailbox, kind): (MailboxId, SubKind),
        now: u64,
    ) -> bool {
        let holds = |n: &NodeId| {
            push.subs
                .get(&(mailbox, kind))
                .is_some_and(|b| b.nodes.iter().any(|(h, _)| h == n))
        };
        // Newer nodes first; a protocol 3 one still takes the place when
        // no newer one is left.
        let view = &self.state.view;
        let mut ranked = view.responsibles_by_score_without(&mailbox, &self.left_out, now);
        ranked.sort_by_key(|n| self.short_lived.contains(n));
        let next = ranked.into_iter().find(|n| {
            !holds(n)
                && !queue.contains(&(mailbox, kind, *n))
                && !full_boxes.contains(&(mailbox, kind, *n))
                && !skipped.contains(n)
                && !push.no_wake.get(n).is_some_and(|until| *until > now)
        });
        if let Some(n) = next {
            queue.push_front((mailbox, kind, n));
        }
        next.is_some()
    }

    /// The cancels still owed (`PushState::leaving`), but by the nodes that
    /// failed one during this sync: last, since nothing else waits for them.
    async fn cancel_stage(&mut self) {
        match PushState::load(self.core) {
            Ok(mut push) => {
                self.cancel_round(&mut push, None).await;
            }
            Err(e) => tracing::warn!("push state not read, cancels left for later: {e}"),
        }
    }

    /// Sends their `leaving` cancels to the nodes that owe some,
    /// `CANCEL_NODES` at a time. `planned`, in the first round: only to
    /// those with an open session or about to take one of these
    /// subscriptions, the cancels on the same mailbox first. No request
    /// starts once the round's time is over, but one already sent may still
    /// be answered; what is left then goes in a later round, and the node
    /// is as good as before; so is one that answers `RateLimited`, sent
    /// nothing more in this round. One that fails or stays silent goes to
    /// `cancel_failed`, and is not asked again during this sync.
    /// Nodes that failed, were rate-limited, left out as silent or are
    /// blocked are not asked.
    /// False if the state could not be saved.
    async fn cancel_round(
        &mut self,
        push: &mut PushState,
        planned: Option<&HashSet<SubTask>>,
    ) -> bool {
        let mut owed: BTreeMap<NodeId, Vec<Cancel>> = BTreeMap::new();
        for ((mailbox, kind), b) in &push.leaving {
            for (node, secret) in &b.nodes {
                owed.entry(*node)
                    .or_default()
                    .push((*mailbox, *kind, *secret));
            }
        }
        let needed: Option<HashSet<NodeId>> = planned.map(|p| p.iter().map(|t| t.2).collect());
        let mut tasks: Vec<CancelTask<D::Conn>> = Vec::new();
        for (node, mut list) in owed {
            let open = self.conns.contains_key(&node);
            if needed.as_ref().is_some_and(|n| !open && !n.contains(&node))
                || self.cancel_failed.contains(&node)
                || self.failed.contains(&node)
                || self.limited.contains(&node)
                || self.left_out.contains(&node)
                || self.blocked(&node)
            {
                continue;
            }
            let addrs = self
                .state
                .view
                .get(&node)
                .map(|e| e.addrs())
                .unwrap_or_default();
            if !open && addrs.is_empty() {
                continue;
            }
            if let Some(p) = planned {
                list.sort_by_key(|(m, k, _)| !p.contains(&(*m, *k, node)));
            }
            let fresh = self.unused.remove(&node);
            tasks.push(CancelTask {
                node,
                addrs,
                session: self.conns.remove(&node),
                fresh,
                list,
            });
        }
        if tasks.is_empty() {
            return true;
        }
        // Sessions already open first.
        tasks.sort_by_key(|t| t.session.is_none());
        let now = Instant::now();
        let time = match planned {
            Some(_) => {
                for t in &mut tasks {
                    t.list.truncate(CANCEL_FIRST_MOST);
                }
                CANCEL_FIRST_ROUND.min(self.deadline.saturating_duration_since(now) / 4)
            }
            None => CANCEL_LAST_ROUND,
        };
        let (stop, deadline) = (now + time, self.deadline);
        let dialer = self.dialer;
        let lanes = tasks.len().min(CANCEL_NODES);
        let queue = Mutex::new(VecDeque::from(tasks));
        let done = slots::join_all((0..lanes).map(|_| async {
            let mut done = Vec::new();
            loop {
                let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                let Some(task) = next else {
                    return done;
                };
                done.push(cancel_on(dialer, task, stop, deadline).await);
            }
        }))
        .await;
        let mut changed = false;
        for c in done.into_iter().flatten() {
            if let Some(conn) = c.session {
                self.keep_conn(c.node, conn);
            }
            if c.failed {
                self.cancel_failed.insert(c.node);
            }
            if c.slow {
                self.wake_slow.insert(c.node);
            }
            for ((mailbox, kind, secret), acknowledged) in c.gone {
                push.note_unsubscribed(&mailbox, kind, &c.node, &secret);
                self.report.unsubscribed += usize::from(acknowledged);
                changed = true;
            }
        }
        !changed || self.save_push(push)
    }

    /// The kept connection to `id`, or a new one, and whether it was just
    /// opened. Unlike `take_conn`, nothing here touches the scores: `None`
    /// when the node failed or was rate-limited this sync, is in `skipped`,
    /// cannot be dialled within `dial`, or the deadline is over.
    async fn push_conn(
        &mut self,
        id: NodeId,
        skipped: &HashSet<NodeId>,
        dial: Duration,
    ) -> Option<(D::Conn, bool)> {
        if self.over()
            || skipped.contains(&id)
            || self.failed.contains(&id)
            || self.limited.contains(&id)
            || self.left_out.contains(&id)
            || self.blocked(&id)
        {
            return None;
        }
        if let Some(c) = self.conns.remove(&id) {
            return Some((c, self.unused.remove(&id)));
        }
        let addrs = self
            .state
            .view
            .get(&id)
            .map(|e| e.addrs())
            .unwrap_or_default();
        if addrs.is_empty() {
            return None;
        }
        let until = self.deadline.min(Instant::now() + dial);
        match tokio::time::timeout_at(until, self.dialer.connect(id, &addrs)).await {
            Ok(Ok(conn)) => {
                self.note_rtt(id, &conn);
                Some((conn, true))
            }
            _ => None,
        }
    }

    /// Saves the push state; false (and a warning) on failure: the stage
    /// must then stop, a subscription whose secret is not kept could never
    /// be cancelled.
    fn save_push(&mut self, push: &PushState) -> bool {
        match push.save(self.core) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("push state not saved, wake subscriptions stopped: {e}");
                false
            }
        }
    }
}

/// A subscription to cancel: mailbox, kind, secret.
type Cancel = (MailboxId, SubKind, [u8; 32]);

/// The cancels `node` owes, with the session open to it, if any (`fresh`: it
/// has served no request yet).
struct CancelTask<C> {
    node: NodeId,
    addrs: Vec<SocketAddr>,
    session: Option<C>,
    fresh: bool,
    list: Vec<Cancel>,
}

/// What became of a `CancelTask`.
struct Cancelled<C> {
    node: NodeId,
    /// The session, if it still works.
    session: Option<C>,
    /// What the node no longer holds: acknowledged (true), or refused
    /// because it held nothing.
    gone: Vec<(Cancel, bool)>,
    /// The node failed or left a request without an answer.
    failed: bool,
    /// It took `WAKE_SLOW` to answer one.
    slow: bool,
}

/// Sends the cancels of `task`, on its session, dialled anew once if it
/// proves dead, or on a new one. Nothing starts after `stop`; each dial and
/// each request gets `CANCEL_SILENCE`, until `deadline` at most.
async fn cancel_on<D: Subscriber>(
    dialer: &D,
    task: CancelTask<D::Conn>,
    stop: Instant,
    deadline: Instant,
) -> Cancelled<D::Conn> {
    // A session that served an earlier request may be dead by now.
    let mut may_redial = task.session.is_some() && !task.fresh;
    let mut out = Cancelled {
        node: task.node,
        session: task.session,
        gone: Vec::new(),
        failed: false,
        slow: false,
    };
    let silence = || deadline.min(Instant::now() + CANCEL_SILENCE);
    let mut list = task.list.into_iter().peekable();
    while let Some(&cancel) = list.peek() {
        if Instant::now() >= stop {
            return out;
        }
        let (mailbox, _, secret) = cancel;
        let Some(mut conn) = out.session.take() else {
            let dial = dialer.connect(task.node, &task.addrs);
            match tokio::time::timeout_at(silence(), dial).await {
                Ok(Ok(c)) => out.session = Some(c),
                _ => {
                    out.failed = true;
                    return out;
                }
            }
            // The dial took time: `stop` again.
            continue;
        };
        let asked = Instant::now();
        let request = dialer.unsubscribe(&mut conn, mailbox, secret);
        let result = tokio::time::timeout_at(silence(), request).await;
        out.slow |= asked.elapsed() >= WAKE_SLOW;
        match result {
            // Not now: nothing says the node is not well.
            Ok(Err(DialError::Refused(ErrorReason::RateLimited))) => {
                out.session = Some(conn);
                return out;
            }
            Ok(result @ (Ok(()) | Err(DialError::Refused(_)))) => {
                out.session = Some(conn);
                out.gone.push((cancel, result.is_ok()));
                list.next();
            }
            Ok(Err(e)) if may_redial && dead_session(&e) => may_redial = false,
            _ => {
                out.failed = true;
                return out;
            }
        }
    }
    out
}

/// A failure that a session kept from an earlier request may owe to its own
/// death rather than to the node: worth one new dial.
fn dead_session(e: &DialError) -> bool {
    matches!(e, DialError::Unreachable | DialError::Timeout)
}

/// `id` answered a ping pinned on it with `record`: the record is kept if
/// it is valid and belongs to `id`, and the node is confirmed. False if
/// the record was refused.
fn confirm(view: &mut crate::View, id: NodeId, record: NodeRecord, now: u64) -> bool {
    if record.verify(now, &view.policy()).ok() != Some(id) {
        return false;
    }
    view.set_record(&id, record, now);
    view.confirm(&id, now);
    true
}

/// The first 8 characters of the base32 identifier: what the log shows.
pub fn short_id(id: &NodeId) -> String {
    id.to_string().chars().take(8).collect()
}

#[cfg(test)]
mod tests;
