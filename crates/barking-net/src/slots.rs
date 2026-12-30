//! Durable slots on the nodes (protocol 6): the write, deletion and read of
//! the contacts backup (spec §8.3 to §8.5), outside the sync's executor.
//! Writes happen at most hourly, and reads after a recovery or, on the
//! admin, as a daily cover read (`cover_read`), so each call dials the
//! nodes it needs, all at once, and closes them. A deletion some nodes did
//! not take is sent to them again by later syncs (`retry_erase`).
//!
//! **Which nodes.** A slot's place among the nodes is `slot_mailbox`: the
//! first 16 bytes of the slot, read as a mailbox (the bytes its proof of
//! work is bound to). Nodes do not replicate slots and do not check that
//! they are responsible: the client writes to the `RESPONSIBLES` closest
//! nodes of its view, and a restore reads the `RESTORE_NODES` closest,
//! ranked the same way (`View::closest`, of which the responsibles are the
//! first ones). A view with fewer than `MIN_REACHABLE` records is
//! bootstrapped first. A view too small to trust or short of nodes, and
//! every restore, also look the slot's key up (a fallback lookup outside
//! its daily cooldown): a recovered device starts from an empty view and
//! must find the nodes the former one wrote to.
//!
//! **What counts** (rulings R20, R21). A write counts on a node once every
//! part of its seq reads back (`GetSlot`) with the bytes sent: a part
//! accepted (`Pending` or `Complete`) or refused as `StaleSeq` (the node may
//! already hold my seq) only leads to that check, which tells my seq from a
//! newer one. A deletion counts on a node that took it or holds nothing
//! (`NotFound`). A restore keeps, per node, the parts `0..parts` of one seq,
//! each checked against the owner's signature (a node serving anything
//! else counts as failed, Minor 6); a seq older than the nodes' retention
//! counts as nothing held (F4). It finds the highest seq served whole only
//! when all of the `RESPONSIBLES` closest answered or `MIN_FOUND_AGREE`
//! nodes served it, never a higher one served in part (M2: no rollback to
//! an older seq one node kept). A signed deletion above every seq
//! served, with all of the `RESPONSIBLES` closest answering, none failing,
//! and `MIN_NOT_FOUND` of them holding nothing or the tombstone, means the
//! backup was erased (rulings R57, R59, M3). Otherwise it finds no
//! backup only when all of the `RESPONSIBLES` closest answered, at least
//! `MIN_NOT_FOUND` of them `NotFound` (the farther ones never held it:
//! nodes do not copy slots, ruling R32), and none of the nodes read served
//! anything (ruling R56); it is otherwise unreachable.
//!
//! **Slot proof** (security review E1). A node asks for the slot proof of
//! the write's epoch (`slot::solve_proof`, `SlotOptions::proof`) on a
//! creation and on the first write of a newer epoch
//! (`SlotProofRequired`). A write solves it once, off the async runtime,
//! when the first node asks (`ProofCache`), and every node of the write
//! shares it: retried at once to the nodes that asked, sent with the first
//! part to those reached afterwards. The solve stops at the write's
//! deadline; the nodes still waiting for it then do not count. A proof
//! solved is kept (`PROOF_KEY`) and sent with every part of the next
//! writes of its epoch, so that a write cut short does not solve it again.
//!
//! **Growth.** A node lets a new slot hold the smallest bucket (16 KiB)
//! and a slot grow one bucket a day (`SlotTooLarge`). A larger first write
//! is refused at its first part, but leaves the slot held there, without
//! data, so that it can grow: the core's retries (`record_backup_failed`,
//! backing off to 6 hours at most) reach it again, and a first backup of
//! 64 KiB, 256 KiB or 1 MiB is on that node after one, two or three days.
//! A write that some nodes take counts as `Partial`, and the others take
//! it with a later write (a change, or the monthly refresh).
//!
//! Neither scores nor the transparency log are touched here (the core logs
//! the write and the deletion); the view enriched by a bootstrap or a
//! lookup is saved. Nothing logs an address or a slot.

use std::collections::HashSet;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_core::Core;
use barking_core::core::{SlotCandidate, SlotDelete, SlotWrite};
use barking_dht::{BootstrapEntry, builtin_bootstrap};
use barking_packet::MailboxId;
use barking_proto::client::{ClientError, Session};
use barking_proto::slot::{
    self, ProofParams, PutSlot, SlotPart, SlotRead, deletion_signed, part_signed, pow_mailbox,
    slot_of,
};
use barking_proto::{ErrorReason, NodeId, NodeRecord};
use tokio::sync::OnceCell;
use tokio::time::Instant;

use crate::discover::{self, DialError, Dialer, FallbackLog, QuicDialer, dial_error};
use crate::state::NetState;
use crate::sync::{Connector, MIN_REACHABLE, short_id};
use crate::{CandidateBudget, RESPONSIBLES};

/// Nodes a restore reads: the closest to the slot, the responsibles first.
pub const RESTORE_NODES: usize = 10;
/// `NotFound` answers a restore needs from the slot's `RESPONSIBLES`
/// closest nodes, all of which answered, with no node serving anything,
/// to conclude there is no backup.
pub const MIN_NOT_FOUND: usize = 3;
/// Nodes that must serve the highest seq whole for a restore to take it
/// while some of the `RESPONSIBLES` closest did not answer (M2): one node
/// alone may be keeping an older signed seq.
pub const MIN_FOUND_AGREE: usize = 3;
/// How long a node keeps a slot after its last write or its deletion
/// (`barking_node::store::SLOT_RETENTION_SECS`, pinned by a test).
pub use barking_core::core::SLOT_RETENTION_SECS;
/// Margin past `SLOT_RETENTION_SECS` before a seq counts as too old to be
/// served (F4): seqs are dates, possibly rounded down by the core, and
/// clocks drift.
pub const SEQ_MARGIN_SECS: u64 = 2 * 86_400;
/// Longest wait for a connection to close once its work is over.
const CLOSE_WAIT: Duration = Duration::from_secs(1);
/// Key of the cover reads' state (`cover_read`) in the core's database,
/// beside the network state: the seq of my last write (0: unknown), the
/// date of the last cover read and the date the next one is due, each a
/// `u64`, little endian.
pub const COVER_READ_KEY: &str = "net_slot_cover";
/// Least time between two cover reads.
pub const COVER_EVERY_SECS: u64 = 86_400;
/// Random delay added to `COVER_EVERY_SECS` after a cover read.
pub const COVER_JITTER_SECS: u64 = 6 * 3_600;
/// Least delay between a write and its cover read: never on the heels of
/// the write, whose own read back is on the writing session.
pub const COVER_AFTER_WRITE_SECS: u64 = 3_600;
/// Key of the last slot proof solved (`ProofCache`) in the core's
/// database, beside the network state: the slot, then the epoch and the
/// nonce, each a `u64`, little endian.
pub const PROOF_KEY: &str = "net_slot_proof";
/// Longest cover read within a sync.
pub const COVER_READ_TIME: Duration = Duration::from_secs(20);
/// Least time a sync must have left for a cover read.
pub const COVER_READ_MIN_TIME: Duration = Duration::from_secs(10);
/// Longest retry of an erase at the end of a sync (`retry_erase`), its
/// lookup and the closing included.
pub const ERASE_RETRY_TIME: Duration = Duration::from_secs(5);
/// A sync with less time left does not retry an erase.
pub const ERASE_RETRY_MIN_TIME: Duration = Duration::from_secs(2);

/// Where a slot sits among the nodes: the first 16 bytes of the slot, as
/// a mailbox (`barking_proto::slot::pow_mailbox`). Pinned by a test: any
/// other key would leave the backups already written where no device
/// looks.
pub fn slot_mailbox(slot: &[u8; 32]) -> MailboxId {
    pow_mailbox(slot)
}

/// Slot requests on a kept connection (see `Session::put_slot_proved`).
/// A refusal is the inner `Err`; a failed exchange is the outer one.
pub trait Slotter: Connector {
    /// Writes one part, proof of work included.
    fn put_slot(
        &self,
        conn: &mut Self::Conn,
        req: PutSlot,
    ) -> impl Future<Output = Result<Result<(), ErrorReason>, DialError>> + Send;

    /// Reads one part: the part, the slot's signed deletion, or nothing.
    fn get_slot(
        &self,
        conn: &mut Self::Conn,
        slot: [u8; 32],
        part: u16,
    ) -> impl Future<Output = Result<SlotRead, DialError>> + Send;

    /// Deletes the slot, proof of work included.
    fn delete_slot(
        &self,
        conn: &mut Self::Conn,
        del: &SlotDelete,
    ) -> impl Future<Output = Result<Result<(), ErrorReason>, DialError>> + Send;
}

/// A node's refusal apart from a failed exchange.
fn refusal(r: Result<(), ClientError>) -> Result<Result<(), ErrorReason>, DialError> {
    match r {
        Ok(()) => Ok(Ok(())),
        Err(ClientError::Refused(reason)) => Ok(Err(reason)),
        Err(e) => Err(dial_error(e)),
    }
}

impl Slotter for QuicDialer {
    async fn put_slot(
        &self,
        conn: &mut Session,
        req: PutSlot,
    ) -> Result<Result<(), ErrorReason>, DialError> {
        refusal(conn.put_slot_proved(req).await)
    }

    async fn get_slot(
        &self,
        conn: &mut Session,
        slot: [u8; 32],
        part: u16,
    ) -> Result<SlotRead, DialError> {
        conn.get_slot(slot, part).await.map_err(dial_error)
    }

    async fn delete_slot(
        &self,
        conn: &mut Session,
        del: &SlotDelete,
    ) -> Result<Result<(), ErrorReason>, DialError> {
        refusal(
            conn.delete_slot_proved(del.slot, del.owner, del.seq, del.sig)
                .await,
        )
    }
}

/// Settings of a slot call.
#[derive(Clone, Debug)]
pub struct SlotOptions {
    /// Longest call, closing included.
    pub deadline: Duration,
    /// Accept non-routable addresses (tests, private networks).
    pub allow_private: bool,
    /// Built-in bootstrap list (`builtin_bootstrap()`), for a view without
    /// records.
    pub builtin: Vec<BootstrapEntry>,
    /// Date of the call (tests); `None`: the system clock.
    pub now: Option<u64>,
    /// Cost of the slot proof the nodes ask for: the network's
    /// (`ProofParams::SLOT`); test networks agree on another.
    pub proof: ProofParams,
}

impl Default for SlotOptions {
    fn default() -> Self {
        SlotOptions {
            deadline: Duration::from_secs(60),
            allow_private: false,
            builtin: builtin_bootstrap(),
            now: None,
            proof: ProofParams::SLOT,
        }
    }
}

/// What the nodes hold of a slot, for a restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotLookup {
    /// Whole slots served, one candidate per node, all of the highest seq
    /// served whole; trusted because every one of the `RESPONSIBLES`
    /// closest answered, or `MIN_FOUND_AGREE` nodes served it (M2).
    Found(Vec<SlotCandidate>),
    /// Every one of the `RESPONSIBLES` closest answered, at least
    /// `MIN_NOT_FOUND` of them hold no such slot, and none served any part
    /// of it; or the owner's deletion is above everything served (erased),
    /// with every one of them answering and `MIN_NOT_FOUND` of them
    /// holding nothing or that deletion (M3).
    NoBackup,
    /// Neither: too few nodes answered, or what they served cannot be
    /// trusted to be the newest (the user retries). `answered`: some node
    /// did answer, were it a refusal or during the bootstrap: the network
    /// works, only this slot could not be concluded on.
    Unreachable { answered: bool },
}

/// Writes `write` to the slot's responsibles; returns the short ids of the
/// nodes that hold it (see the module documentation), in the order tried.
/// Empty if none does, the deadline included.
pub async fn write_slot<D>(
    core: &mut Core,
    dialer: &D,
    write: &SlotWrite,
    opts: SlotOptions,
) -> Vec<String>
where
    D: Dialer + Slotter + Sync,
{
    let deadline = Instant::now() + opts.deadline;
    let nodes = targets(
        core,
        dialer,
        &write.slot,
        RESPONSIBLES,
        false,
        &opts,
        deadline,
    )
    .await;
    let saved = load_proof(core, opts.proof, write).await;
    let proof = ProofCache::new(opts.proof, write, deadline, saved);
    let proof = &proof;
    let done = join_all(nodes.iter().map(|(id, addrs)| async move {
        let Some(mut conn) = connect(dialer, *id, addrs, deadline).await else {
            return false;
        };
        let work = tokio::time::timeout_at(deadline, write_node(dialer, &mut conn, write, proof));
        let ok = matches!(work.await, Ok(true));
        close(dialer, conn).await;
        ok
    }))
    .await;
    if let Some(nonce) = proof.known().filter(|n| saved != Some(*n)) {
        save_proof(core, write, nonce);
    }
    let held: Vec<String> = nodes
        .iter()
        .zip(done)
        .filter(|(_, ok)| *ok)
        .map(|((id, _), _)| short_id(id))
        .collect();
    if !held.is_empty() {
        cover_after_write(core, write.seq, clock(opts.now));
    }
    held
}

/// What a deletion came to (`delete_slot`), as short ids.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Deletion {
    /// The nodes it was sent to, reached or not.
    pub asked: Vec<String>,
    /// Those that took it or hold nothing.
    pub taken: Vec<String>,
}

/// Sends the deletion `del` to the slot's responsibles, and to every other
/// node the pending erase still waits for (`BackupStatus::nodes`): the view
/// may have changed since they took the write.
pub async fn delete_slot<D>(
    core: &mut Core,
    dialer: &D,
    del: &SlotDelete,
    opts: SlotOptions,
) -> Deletion
where
    D: Dialer + Slotter + Sync,
{
    let deadline = Instant::now() + opts.deadline;
    let left = nodes_left(core);
    // Some not in the view: the lookup of the slot's key may find them.
    let lookup = known(core, &left, &opts).len() < left.len();
    let mut nodes = targets(
        core,
        dialer,
        &del.slot,
        RESPONSIBLES,
        lookup,
        &opts,
        deadline,
    )
    .await;
    for (id, addrs) in known(core, &left, &opts) {
        if !nodes.iter().any(|(n, _)| *n == id) {
            nodes.push((id, addrs));
        }
    }
    // Erased: nothing left to cover-read.
    save_cover(core, None);
    send_deletion(dialer, del, &nodes, deadline).await
}

/// Sends the deletion of a pending erase again, at the end of a sync, and
/// records what came of it: `None` when there is none to send now
/// (`Core::erase_due`: no erase pending, a root not at hand, a back-off).
/// Asks only the nodes left, all at once, within `opts.deadline`; those the
/// view does not know (a device that has just taken the root) are first
/// looked for, for half of it. When the core does not know the nodes, the
/// slot's responsibles are asked.
pub async fn retry_erase<D>(core: &mut Core, dialer: &D, opts: SlotOptions) -> Option<Deletion>
where
    D: Dialer + Slotter + Sync,
{
    let now = clock(opts.now);
    let del = core.erase_due(now).ok()??;
    // The closing comes out of the call's own time.
    let time = opts.deadline.saturating_sub(CLOSE_WAIT);
    let deadline = Instant::now() + time;
    let left = nodes_left(core);
    let mut nodes = known(core, &left, &opts);
    if left.is_empty() || nodes.len() < left.len() {
        let found = targets(
            core,
            dialer,
            &del.slot,
            RESPONSIBLES,
            !left.is_empty(),
            &opts,
            Instant::now() + time / 2,
        )
        .await;
        nodes = if left.is_empty() {
            found
        } else {
            known(core, &left, &opts)
        };
    }
    let done = send_deletion(dialer, &del, &nodes, deadline).await;
    let (asked, taken) = (done.asked.clone(), done.taken.clone());
    if let Err(e) = core.record_erase(asked, taken, now, &mut rand::rng()) {
        tracing::warn!("contacts backup: erase not recorded: {e}");
    }
    Some(done)
}

/// Short ids of the nodes the pending erase still waits for.
fn nodes_left(core: &Core) -> Vec<String> {
    core.backup_status()
        .ok()
        .filter(|s| s.erase.is_some())
        .map(|s| s.nodes)
        .unwrap_or_default()
}

/// The nodes of the view named in `names` (short ids), with their addresses.
fn known(core: &mut Core, names: &[String], opts: &SlotOptions) -> Vec<(NodeId, Vec<SocketAddr>)> {
    if names.is_empty() {
        return Vec::new();
    }
    match NetState::load_checked(core, clock(opts.now), opts.allow_private) {
        Ok((state, _)) => state
            .view
            .entries()
            .filter(|(id, _)| names.contains(&short_id(id)))
            .map(|(id, e)| (*id, e.addrs()))
            .collect(),
        Err(e) => {
            tracing::warn!("network state not read for a slot call: {e}");
            Vec::new()
        }
    }
}

/// Sends `del` to `nodes`, all at once, until `deadline`.
async fn send_deletion<D: Slotter + Sync>(
    dialer: &D,
    del: &SlotDelete,
    nodes: &[(NodeId, Vec<SocketAddr>)],
    deadline: Instant,
) -> Deletion {
    let done = join_all(nodes.iter().map(|(id, addrs)| async move {
        let Some(mut conn) = connect(dialer, *id, addrs, deadline).await else {
            return false;
        };
        let work = tokio::time::timeout_at(deadline, dialer.delete_slot(&mut conn, del));
        let ok = matches!(work.await, Ok(Ok(r)) if delete_taken(&r));
        close(dialer, conn).await;
        ok
    }))
    .await;
    let asked: Vec<String> = nodes.iter().map(|(id, _)| short_id(id)).collect();
    let taken = asked
        .iter()
        .zip(done)
        .filter(|(_, ok)| *ok)
        .map(|(name, _)| name.clone())
        .collect();
    Deletion { asked, taken }
}

/// Reads the slot of `owner` (`slot_of(owner)`) from its `RESTORE_NODES`
/// closest nodes, after a lookup of its key, and says what they hold (see
/// the module documentation). Every part and deletion served is checked
/// against `owner`'s signature: a node serving one that fails it counts as
/// failed (Minor 6).
pub async fn read_slot<D>(
    core: &mut Core,
    dialer: &D,
    owner: [u8; 32],
    opts: SlotOptions,
) -> SlotLookup
where
    D: Dialer + Slotter + Sync,
{
    let (answers, answered) = read_answers(core, dialer, owner, &opts).await;
    verdict(answers, answered, clock(opts.now))
}

/// Every node's answer to a read of the slot of `owner`, in ranking order,
/// and whether any node answered at all, those of the bootstrap and of the
/// lookup included (`read_slot`; `cover_read` reads the same way, so that
/// the two look alike to the nodes).
async fn read_answers<D>(
    core: &mut Core,
    dialer: &D,
    owner: [u8; 32],
    opts: &SlotOptions,
) -> (Vec<NodeAnswer>, bool)
where
    D: Dialer + Slotter + Sync,
{
    let slot = slot_of(&owner);
    let deadline = Instant::now() + opts.deadline;
    let heard = Heard {
        inner: dialer,
        any: AtomicBool::new(false),
    };
    let nodes = targets(core, &heard, &slot, RESTORE_NODES, true, opts, deadline).await;
    let heard = &heard;
    // In ranking order: the verdict reads the first `RESPONSIBLES` apart.
    let answers = join_all(nodes.iter().map(|(id, addrs)| async move {
        let dial = tokio::time::timeout_at(deadline, dialer.connect(*id, addrs));
        let Ok(Ok(mut conn)) = dial.await.map(|r| heard.note(r)) else {
            return NodeAnswer::Failed;
        };
        let mut read = Vec::new();
        let work = tokio::time::timeout_at(
            deadline,
            read_node(dialer, &mut conn, (slot, owner), &mut read),
        );
        let answer = match work.await {
            Ok(Ok(NodeEnd::Read)) => node_answer(Ok(&read)),
            Ok(Ok(NodeEnd::Deleted(seq))) => NodeAnswer::Deleted(seq),
            Ok(Ok(NodeEnd::Forged)) => NodeAnswer::Failed,
            // A failed exchange or the deadline: what was read still tells
            // whether the node served something.
            Ok(Err(_)) | Err(_) => node_answer(Err(&read)),
        };
        close(dialer, conn).await;
        answer
    }))
    .await;
    let answered = heard.any.load(Ordering::Relaxed);
    (answers, answered)
}

/// A dialer that notes whether any node answered, were it a refusal.
struct Heard<'a, D> {
    inner: &'a D,
    any: AtomicBool,
}

impl<D> Heard<'_, D> {
    fn note<T>(&self, r: Result<T, DialError>) -> Result<T, DialError> {
        if matches!(r, Ok(_) | Err(DialError::Refused(_))) {
            self.any.store(true, Ordering::Relaxed);
        }
        r
    }
}

impl<D: Dialer + Sync> Dialer for Heard<'_, D> {
    async fn ping(&self, id: NodeId, addrs: &[SocketAddr]) -> Result<NodeRecord, DialError> {
        self.note(self.inner.ping(id, addrs).await)
    }

    async fn find_node(
        &self,
        id: NodeId,
        addrs: &[SocketAddr],
        target: [u8; 32],
    ) -> Result<Vec<NodeRecord>, DialError> {
        self.note(self.inner.find_node(id, addrs, target).await)
    }
}

/// What a cover read found (`cover_read`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverCheck {
    /// This many nodes served my last write whole, and none a newer seq.
    Verified(usize),
    /// No node served my last write whole, or one served a newer seq: the
    /// nodes may have lost or rolled back the backup. Logged.
    Mismatch,
    /// No node answered.
    Unreachable,
    /// The seq of my last write is not known here (written before this
    /// check existed): nothing to compare.
    Unchecked,
}

/// The cover reads' state (`COVER_READ_KEY`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Cover {
    /// Seq of my last write; 0: unknown.
    seq: u64,
    /// Date of the last cover read; 0: none.
    last: u64,
    /// Date the next one is due.
    next: u64,
}

/// The cover reads' state, if any (an unreadable one counts as none).
fn load_cover(core: &Core) -> Option<Cover> {
    let bytes = core.transport_state(COVER_READ_KEY).ok().flatten()?;
    let word = |i: usize| -> Option<u64> {
        let b: [u8; 8] = bytes.get(i * 8..i * 8 + 8)?.try_into().ok()?;
        Some(u64::from_le_bytes(b))
    };
    Some(Cover {
        seq: word(0)?,
        last: word(1)?,
        next: word(2)?,
    })
}

/// Saves the cover reads' state; `None` clears it.
fn save_cover(core: &mut Core, cover: Option<Cover>) {
    let bytes: Vec<u8> = cover
        .map(|c| {
            [c.seq, c.last, c.next]
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect()
        })
        .unwrap_or_default();
    if let Err(e) = core.set_transport_state(COVER_READ_KEY, &bytes) {
        tracing::warn!("cover read state not saved: {e}");
    }
}

/// A random delay below `span` seconds.
fn jitter(span: u64) -> u64 {
    if span == 0 {
        return 0;
    }
    rand_core::Rng::next_u64(&mut rand::rng()) % span
}

/// My write of `seq` is on the nodes at `now`: its cover read is due at a
/// random date between `COVER_AFTER_WRITE_SECS` and `COVER_EVERY_SECS`
/// from now, never within `COVER_EVERY_SECS` of the last one. A cover read
/// already planned is put off no later than `COVER_AFTER_WRITE_SECS` from
/// now: frequent writes never keep pushing it back.
fn cover_after_write(core: &mut Core, seq: u64, now: u64) {
    let prev = load_cover(core);
    let last = prev.map_or(0, |c| c.last);
    let after = COVER_AFTER_WRITE_SECS + jitter(COVER_EVERY_SECS - COVER_AFTER_WRITE_SECS);
    let mut next = now.saturating_add(after);
    if let Some(p) = prev {
        next = next.min(p.next.max(now.saturating_add(COVER_AFTER_WRITE_SECS)));
    }
    let next = next.max(last.saturating_add(COVER_EVERY_SECS));
    save_cover(core, Some(Cover { seq, last, next }));
}

/// A cover read of my backup's slot, on the device that holds the root
/// with the backup on and no restore pending; `None` when not due (or not
/// such a device). A restore reads the slot from its `RESTORE_NODES`
/// closest nodes: alone, that read tells a node holding the slot that its
/// owner is restoring now. The admin reads it the same way
/// (`read_answers`: a lookup of the slot's key, then each node on a
/// session of its own, every part checked against the owner's signature),
/// once between `COVER_AFTER_WRITE_SECS` and a day after each write, and
/// at most once every `COVER_EVERY_SECS` (plus up to `COVER_JITTER_SECS`),
/// so that such a read is no longer a signal. The next date is saved
/// before the read: a read that fails waits for it too. The read also
/// checks that the nodes serve my last write (`CoverCheck`): when fewer
/// nodes hold it than took it, the backup is due again
/// (`Core::backup_copies_missing`); a mismatch is also logged (no
/// address, no slot).
pub async fn cover_read<D>(core: &mut Core, dialer: &D, opts: SlotOptions) -> Option<CoverCheck>
where
    D: Dialer + Slotter + Sync,
{
    let now = clock(opts.now);
    let owner = core.backup_owner()?;
    let status = core.backup_status().ok()?;
    if !status.enabled || !status.is_admin || status.restore_pending {
        return None;
    }
    let Some(cover) = load_cover(core) else {
        // On, but not written since this check exists: a first cover read
        // within a day.
        let next = now.saturating_add(jitter(COVER_EVERY_SECS));
        save_cover(
            core,
            Some(Cover {
                seq: 0,
                last: 0,
                next,
            }),
        );
        return None;
    };
    if now < cover.next {
        return None;
    }
    let next = now
        .saturating_add(COVER_EVERY_SECS)
        .saturating_add(jitter(COVER_JITTER_SECS));
    save_cover(
        core,
        Some(Cover {
            last: now,
            next,
            ..cover
        }),
    );
    let (answers, _) = read_answers(core, dialer, owner, &opts).await;
    let check = cover_check(&answers, cover.seq);
    // Fewer holders than nodes took the write (a copy evicted, a node that
    // lost it), or none: the backup is written again, so that the nodes
    // hold it before the next refresh.
    let missing = match check {
        CoverCheck::Mismatch => true,
        CoverCheck::Verified(holders) => holders < status.nodes.len(),
        CoverCheck::Unreachable | CoverCheck::Unchecked => false,
    };
    if check == CoverCheck::Mismatch {
        tracing::warn!("contacts backup: the nodes do not serve its last write");
    }
    if missing && let Err(e) = core.backup_copies_missing(now) {
        tracing::warn!("contacts backup: rewrite not scheduled: {e}");
    }
    Some(check)
}

/// What `answers` say of my last write, of seq `written` (0: unknown).
fn cover_check(answers: &[NodeAnswer], written: u64) -> CoverCheck {
    if answers.iter().all(|a| *a == NodeAnswer::Failed) {
        return CoverCheck::Unreachable;
    }
    if written == 0 {
        return CoverCheck::Unchecked;
    }
    let newer = answers.iter().any(|a| match a {
        NodeAnswer::Candidate(c) => c.seq > written,
        NodeAnswer::Served(seq) | NodeAnswer::Deleted(seq) => *seq > written,
        NodeAnswer::NotFound | NodeAnswer::Failed => false,
    });
    let holders = answers
        .iter()
        .filter(|a| matches!(a, NodeAnswer::Candidate(c) if c.seq == written))
        .count();
    if newer || holders == 0 {
        CoverCheck::Mismatch
    } else {
        CoverCheck::Verified(holders)
    }
}

/// Runs `futures` together and returns their outputs in their order: the
/// nodes of a slot call are asked at once, so that the slowest one (a dial
/// timing out) bounds the call, not their sum. Each future is polled only
/// until it is ready.
pub(crate) async fn join_all<F: Future>(futures: impl IntoIterator<Item = F>) -> Vec<F::Output> {
    let mut futures: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut out: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (future, slot) in futures.iter_mut().zip(out.iter_mut()) {
            if slot.is_none() {
                match future.as_mut().poll(cx) {
                    Poll::Ready(v) => *slot = Some(v),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    out.into_iter().flatten().collect()
}

/// `now`, or the system clock.
pub(crate) fn clock(now: Option<u64>) -> u64 {
    now.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    })
}

/// The `count` nodes closest to `slot`, in ranking order, with their
/// addresses (see the module documentation for the bootstrap and the
/// lookup). Blocked nodes are not in the view, so never among them; a node
/// without an address keeps its rank (it then fails to connect). The view
/// is saved when either ran.
async fn targets<D: Dialer + Sync>(
    core: &mut Core,
    dialer: &D,
    slot: &[u8; 32],
    count: usize,
    lookup: bool,
    opts: &SlotOptions,
    deadline: Instant,
) -> Vec<(NodeId, Vec<SocketAddr>)> {
    let now = clock(opts.now);
    let mut state = match NetState::load_checked(core, now, opts.allow_private) {
        Ok((state, _)) => state,
        Err(e) => {
            tracing::warn!("network state not read for a slot call: {e}");
            return Vec::new();
        }
    };
    let mailbox = slot_mailbox(slot);
    let mut budget = CandidateBudget::default();
    let mut changed = false;
    let records = state
        .view
        .entries()
        .filter(|(_, e)| e.record.is_some())
        .count();
    if records < MIN_REACHABLE {
        let hints = core.contact_node_hints().unwrap_or_default();
        let mut rng = rand::rng();
        let boot = discover::bootstrap(
            &mut state.view,
            hints,
            &opts.builtin,
            dialer,
            &mut rng,
            &mut budget,
            now,
        );
        let _ = tokio::time::timeout_at(deadline, boot).await;
        changed = true;
    }
    if lookup
        || state.view.needs_fallback()
        || state.view.closest(&mailbox, count, now).len() < count
    {
        // A log of its own: a restore replayed within a day still looks.
        let (exclude, mut log) = (HashSet::new(), FallbackLog::default());
        let search = discover::fallback_lookup(
            &mut state.view,
            dialer,
            &exclude,
            &mailbox,
            &mut log,
            &mut budget,
            now,
        );
        let _ = tokio::time::timeout_at(deadline, search).await;
        changed = true;
    }
    if changed && let Err(e) = state.save(core) {
        tracing::warn!("network state not saved after a slot call: {e}");
    }
    state
        .view
        .closest(&mailbox, count, now)
        .into_iter()
        .map(|id| {
            let addrs = state.view.get(&id).map(|e| e.addrs()).unwrap_or_default();
            (id, addrs)
        })
        .collect()
}

/// A connection to `id` within `deadline`, or `None`.
pub(crate) async fn connect<D: Connector>(
    dialer: &D,
    id: NodeId,
    addrs: &[SocketAddr],
    deadline: Instant,
) -> Option<D::Conn> {
    if Instant::now() >= deadline {
        return None;
    }
    tokio::time::timeout_at(deadline, dialer.connect(id, addrs))
        .await
        .ok()?
        .ok()
}

/// Closes `conn`, waiting at most `CLOSE_WAIT`.
pub(crate) async fn close<D: Connector>(dialer: &D, conn: D::Conn) {
    let _ = tokio::time::timeout(CLOSE_WAIT, dialer.close(conn)).await;
}

/// The slot proof of one write, shared by its nodes: solved once, when a
/// node first asks for it, off the async runtime, from a random nonce and
/// until the write's deadline; `None` if it could not be.
struct ProofCache {
    params: ProofParams,
    slot: [u8; 32],
    owner: [u8; 32],
    epoch: u64,
    deadline: Instant,
    nonce: OnceCell<Option<u64>>,
}

impl ProofCache {
    /// `saved`: a proof of this write's epoch kept from an earlier write.
    fn new(
        params: ProofParams,
        write: &SlotWrite,
        deadline: Instant,
        saved: Option<u64>,
    ) -> ProofCache {
        ProofCache {
            params,
            slot: write.slot,
            owner: write.owner,
            epoch: slot::proof_epoch(write.seq),
            deadline,
            nonce: saved.map_or_else(OnceCell::new, |n| OnceCell::new_with(Some(Some(n)))),
        }
    }

    /// The proof, if solved already: sent with every part.
    fn known(&self) -> Option<u64> {
        self.nonce.get().copied().flatten()
    }

    /// The proof, solved by the first caller while the others wait.
    async fn solve(&self) -> Option<u64> {
        *self
            .nonce
            .get_or_init(|| async {
                let (params, slot, owner, epoch) = (self.params, self.slot, self.owner, self.epoch);
                let stop = std::time::Instant::now()
                    + self.deadline.saturating_duration_since(Instant::now());
                let start = rand_core::Rng::next_u64(&mut rand::rng());
                tokio::task::spawn_blocking(move || {
                    slot::solve_proof(params, &slot, &owner, epoch, start, Some(stop))
                })
                .await
                .ok()
                .flatten()
            })
            .await
    }
}

/// The slot proof kept for the epoch of `write` (`PROOF_KEY`), checked
/// again (one evaluation, off the async runtime): `None` if none is kept
/// for it, or if it does not check.
async fn load_proof(core: &Core, params: ProofParams, write: &SlotWrite) -> Option<u64> {
    let bytes = core.transport_state(PROOF_KEY).ok().flatten()?;
    let word = |i: usize| -> Option<u64> {
        let b: [u8; 8] = bytes.get(32 + i * 8..40 + i * 8)?.try_into().ok()?;
        Some(u64::from_le_bytes(b))
    };
    let epoch = slot::proof_epoch(write.seq);
    if bytes.get(..32)? != write.slot || word(0)? != epoch {
        return None;
    }
    let nonce = word(1)?;
    let (slot_id, owner) = (write.slot, write.owner);
    tokio::task::spawn_blocking(move || slot::check_proof(params, &slot_id, &owner, epoch, nonce))
        .await
        .ok()?
        .then_some(nonce)
}

/// Keeps `nonce`, the slot proof of the epoch of `write`.
fn save_proof(core: &mut Core, write: &SlotWrite, nonce: u64) {
    let mut bytes = write.slot.to_vec();
    bytes.extend_from_slice(&slot::proof_epoch(write.seq).to_le_bytes());
    bytes.extend_from_slice(&nonce.to_le_bytes());
    if let Err(e) = core.set_transport_state(PROOF_KEY, &bytes) {
        tracing::warn!("slot proof not saved: {e}");
    }
}

/// Writes every part of `write` on `conn`, then reads them back: true if
/// the node holds my seq (`holds_write`). A part refused for want of the
/// slot proof goes again once with it (`ProofCache`).
async fn write_node<D: Slotter>(
    dialer: &D,
    conn: &mut D::Conn,
    write: &SlotWrite,
    proof: &ProofCache,
) -> bool {
    for (part, parts, data, sig) in &write.parts {
        let mut req = PutSlot {
            slot: write.slot,
            owner: write.owner,
            seq: write.seq,
            part: *part,
            parts: *parts,
            data: data.clone(),
            sig: *sig,
            pow: 0,
            slot_proof: proof.known(),
        };
        let mut answer = dialer.put_slot(conn, req.clone()).await;
        if matches!(answer, Ok(Err(ErrorReason::SlotProofRequired))) && req.slot_proof.is_none() {
            let Some(nonce) = proof.solve().await else {
                return false;
            };
            req.slot_proof = Some(nonce);
            answer = dialer.put_slot(conn, req).await;
        }
        match answer {
            Ok(answer) if put_answer_goes_on(&answer) => {}
            _ => return false,
        }
    }
    let mut read = Vec::with_capacity(write.parts.len());
    for (part, ..) in &write.parts {
        match dialer.get_slot(conn, write.slot, *part).await {
            Ok(SlotRead::Part(p)) => read.push(p),
            _ => return false,
        }
    }
    holds_write(write, &read)
}

/// How a node's read of my slot ended (`read_node`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NodeEnd {
    /// The parts it holds are in the read (none: it holds nothing).
    Read,
    /// It holds the slot's deletion at this seq, signed by the owner.
    Deleted(u64),
    /// It served a part or a deletion the owner did not sign.
    Forged,
}

/// Reads the parts of `slot` (of `owner`) the node holds into `read`: part
/// 0, then the others it announces, each checked against the owner's
/// signature. Stops at the first part missing (`Read`, `read` short), at a
/// signed deletion (`Deleted`), at anything the owner did not sign
/// (`Forged`), or at a failed exchange (`Err`).
async fn read_node<D: Slotter>(
    dialer: &D,
    conn: &mut D::Conn,
    (slot, owner): ([u8; 32], [u8; 32]),
    read: &mut Vec<SlotPart>,
) -> Result<NodeEnd, DialError> {
    let mut parts = 1;
    let mut part = 0;
    while part < parts {
        match dialer.get_slot(conn, slot, part).await? {
            SlotRead::Part(p) if part_signed(&slot, &owner, &p) => {
                if part == 0 {
                    parts = p.parts;
                }
                read.push(p);
            }
            SlotRead::Part(_) => return Ok(NodeEnd::Forged),
            SlotRead::Deleted { seq, sig } if deletion_signed(&slot, &owner, seq, &sig) => {
                return Ok(NodeEnd::Deleted(seq));
            }
            SlotRead::Deleted { .. } => return Ok(NodeEnd::Forged),
            SlotRead::NotFound => return Ok(NodeEnd::Read),
        }
        part += 1;
    }
    Ok(NodeEnd::Read)
}

/// After this answer to a part of my write, the write goes on: accepted,
/// or `StaleSeq` (the node may already hold my seq; the read back tells).
fn put_answer_goes_on(answer: &Result<(), ErrorReason>) -> bool {
    matches!(answer, Ok(()) | Err(ErrorReason::StaleSeq))
}

/// The node holds my write: `read` is every part of `write`, in order, of
/// its seq and chunking, with its bytes.
fn holds_write(write: &SlotWrite, read: &[SlotPart]) -> bool {
    read.len() == write.parts.len()
        && read
            .iter()
            .zip(&write.parts)
            .all(|(got, (part, parts, data, _))| {
                got.seq == write.seq
                    && got.part == *part
                    && got.parts == *parts
                    && got.data == *data
            })
}

/// The deletion counts on the node: taken, or nothing held.
fn delete_taken(answer: &Result<(), ErrorReason>) -> bool {
    matches!(answer, Ok(()) | Err(ErrorReason::NotFound))
}

/// What one node said about my slot on a restore.
#[derive(Clone, Debug, PartialEq, Eq)]
enum NodeAnswer {
    /// Every part `0..parts` of one seq.
    Candidate(SlotCandidate),
    /// Some part of the slot, but not a whole seq (a part missing, mixed
    /// seqs or chunkings, or the node failed after part 0): the highest
    /// seq among them.
    Served(u64),
    /// The node holds no such slot.
    NotFound,
    /// The node holds the slot's deletion at this seq, signed by the
    /// owner (its tombstone, ruling R57).
    Deleted(u64),
    /// Not reached, failed before any part, or served something the owner
    /// did not sign.
    Failed,
}

/// A node's answer from the parts it served: `Ok` when it answered every
/// request it got (a missing part ends the read), `Err` when an exchange
/// failed or the deadline cut it.
fn node_answer(read: Result<&[SlotPart], &[SlotPart]>) -> NodeAnswer {
    let (parts, whole) = match read {
        Ok(parts) => (parts, true),
        Err(parts) => (parts, false),
    };
    let Some(first) = parts.first() else {
        return if whole {
            NodeAnswer::NotFound
        } else {
            NodeAnswer::Failed
        };
    };
    let complete = whole
        && parts.len() == usize::from(first.parts)
        && parts
            .iter()
            .enumerate()
            .all(|(i, p)| p.seq == first.seq && p.parts == first.parts && usize::from(p.part) == i);
    if complete {
        NodeAnswer::Candidate(SlotCandidate {
            seq: first.seq,
            parts: parts.iter().map(|p| p.data.clone()).collect(),
        })
    } else {
        NodeAnswer::Served(parts.iter().map(|p| p.seq).max().unwrap_or(0))
    }
}

/// A node's answer, with a seq older than `oldest` taken as nothing held
/// (F4): nodes keep a slot `SLOT_RETENTION_SECS` past its last write, and
/// a backup turned on is written again every `BACKUP_REFRESH_SECS`, so such
/// a seq is only ever served by a node that kept, or was handed again, a
/// backup since erased or replaced.
fn recent(answer: NodeAnswer, oldest: u64) -> NodeAnswer {
    match answer {
        NodeAnswer::Candidate(c) if c.seq < oldest => NodeAnswer::NotFound,
        NodeAnswer::Served(seq) | NodeAnswer::Deleted(seq) if seq < oldest => NodeAnswer::NotFound,
        other => other,
    }
}

/// The restore's verdict from every node's answer, in ranking order, at
/// `now`.
///
/// A seq older than `now - SLOT_RETENTION_SECS - SEQ_MARGIN_SECS` counts as
/// nothing held (`recent`, F4).
///
/// **Found** (M2). Only the candidates of the highest seq served whole are
/// kept, and they count only if every one of the `RESPONSIBLES` closest
/// answered (none failed, timed out or forged, and at least that many
/// read) or at least `MIN_FOUND_AGREE` nodes served that seq whole: one
/// node keeping an older signed seq, while the holders of the newer one
/// are cut off, would otherwise get it restored, and the next write would
/// overwrite the newer one everywhere. A higher seq served in part only (a
/// holder cut mid-read) is unreachable too. Anything short of that is
/// unreachable: the user retries.
///
/// **Erased.** A deletion signed by the owner (a tombstone) at or above
/// every seq any node served is an erase: no backup (ruling R57), even
/// with nodes that still hold the older backup, as long as every one of
/// the `RESPONSIBLES` closest answered, none failed, and at least
/// `MIN_NOT_FOUND` of them hold nothing or that tombstone. A close node
/// that failed, or one never read (a view of fewer nodes), may hold a
/// newer write the deletion does not cover, so that is unreachable (ruling
/// R59; M3 reverses its "fewer nodes read is no failure": one stale or
/// replayed tombstone on a small or eclipsed view would otherwise erase the
/// whole contact list at the next enable). The tombstones count with the
/// `NotFound` answers rather than on their own: an erase that reached the
/// holders while newer nodes joined the closest still concludes. A
/// candidate above it (the backup turned on again since) is found under the
/// rule above; a newer seq served only in part is unreachable.
///
/// **No backup.** Otherwise nodes do not copy slots to each other, so only
/// the `RESPONSIBLES` closest ever held it: no backup takes every one of
/// them answering, at least `MIN_NOT_FOUND` of them `NotFound`, and no
/// node serving anything (rulings R32, R56); anything else is unreachable.
///
/// `answered`: some node answered, whatever it served (`Unreachable`).
fn verdict(answers: Vec<NodeAnswer>, answered: bool, now: u64) -> SlotLookup {
    let unreachable = SlotLookup::Unreachable { answered };
    let oldest = now.saturating_sub(SLOT_RETENTION_SECS.saturating_add(SEQ_MARGIN_SECS));
    let mut candidates = Vec::new();
    let (mut not_found, mut close_failed, mut served) = (0usize, 0usize, None::<u64>);
    let (mut deleted, mut close_deleted) = (None::<u64>, 0usize);
    let close = answers.len().min(RESPONSIBLES);
    for (rank, answer) in answers.into_iter().enumerate() {
        match recent(answer, oldest) {
            NodeAnswer::Candidate(c) => candidates.push(c),
            NodeAnswer::Served(seq) => served = served.max(Some(seq)),
            NodeAnswer::Deleted(seq) => {
                deleted = deleted.max(Some(seq));
                if rank < RESPONSIBLES {
                    close_deleted += 1;
                }
            }
            NodeAnswer::NotFound if rank < RESPONSIBLES => not_found += 1,
            NodeAnswer::Failed if rank < RESPONSIBLES => close_failed += 1,
            NodeAnswer::NotFound | NodeAnswer::Failed => {}
        }
    }
    let all_close_answered = close == RESPONSIBLES && close_failed == 0;
    if let Some(erased) = deleted {
        candidates.retain(|c| c.seq > erased);
        return if !candidates.is_empty() {
            found(candidates, served, all_close_answered).unwrap_or(unreachable)
        } else if all_close_answered
            && !served.is_some_and(|seq| seq > erased)
            && not_found + close_deleted >= MIN_NOT_FOUND
        {
            SlotLookup::NoBackup
        } else {
            // A close node that failed, or one never read (a small or
            // eclipsed view), may hold a newer write than the deletion (a
            // stale or replayed tombstone, ruling R59, M3).
            unreachable
        };
    }
    if !candidates.is_empty() {
        found(candidates, served, all_close_answered).unwrap_or(unreachable)
    } else if all_close_answered && not_found >= MIN_NOT_FOUND && served.is_none() {
        SlotLookup::NoBackup
    } else {
        unreachable
    }
}

/// `Found` with the candidates of the highest seq among `candidates` (not
/// empty), if the restore may trust it (M2, see `verdict`): no higher seq
/// `served` in part, and every close node answered (`all_close_answered`)
/// or at least `MIN_FOUND_AGREE` nodes served that seq whole. Otherwise
/// `None`: unreachable. Lower seqs are left out: the core would open one should
/// the highest fail to, which is the rollback this rule prevents.
fn found(
    mut candidates: Vec<SlotCandidate>,
    served: Option<u64>,
    all_close_answered: bool,
) -> Option<SlotLookup> {
    let top = candidates.iter().map(|c| c.seq).max().unwrap_or(0);
    if served.is_some_and(|seq| seq > top) {
        return None;
    }
    candidates.retain(|c| c.seq == top);
    (all_close_answered || candidates.len() >= MIN_FOUND_AGREE)
        .then_some(SlotLookup::Found(candidates))
}

#[cfg(test)]
mod tests;
