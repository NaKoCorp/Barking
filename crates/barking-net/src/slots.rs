//! Durable slots on the nodes (protocol 6): the write, deletion and read of
//! the contacts backup (spec §8.3 to §8.5), outside the sync's executor.
//! Writes happen at most hourly and reads after a recovery only, so each
//! call dials the nodes it needs, one after the other, and closes them.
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
//! (`NotFound`). A restore keeps, per node, the parts `0..parts` of one seq;
//! it finds no backup only when at least `MIN_NOT_FOUND` nodes answered
//! `NotFound` and none served anything, and is otherwise unreachable.
//!
//! Neither scores nor the transparency log are touched here (the core logs
//! the write and the deletion); the view enriched by a bootstrap or a
//! lookup is saved. Nothing logs an address or a slot.

use std::collections::HashSet;
use std::future::Future;
use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_core::Core;
use barking_core::core::{SlotCandidate, SlotDelete, SlotWrite};
use barking_dht::{BootstrapEntry, builtin_bootstrap};
use barking_packet::MailboxId;
use barking_proto::client::{ClientError, Session};
use barking_proto::slot::{PutSlot, SlotPart, pow_mailbox};
use barking_proto::{ErrorReason, NodeId};
use tokio::time::Instant;

use crate::discover::{self, DialError, Dialer, FallbackLog, QuicDialer, dial_error};
use crate::state::NetState;
use crate::sync::{Connector, MIN_REACHABLE, short_id};
use crate::{CandidateBudget, RESPONSIBLES};

/// Nodes a restore reads: the closest to the slot, the responsibles first.
pub const RESTORE_NODES: usize = 10;
/// `NotFound` answers a restore needs, with no node serving anything, to
/// conclude there is no backup.
pub const MIN_NOT_FOUND: usize = 3;
/// Longest wait for a connection to close once its work is over.
const CLOSE_WAIT: Duration = Duration::from_secs(1);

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

    /// Reads one part; `None` if the node holds no such slot.
    fn get_slot(
        &self,
        conn: &mut Self::Conn,
        slot: [u8; 32],
        part: u16,
    ) -> impl Future<Output = Result<Option<SlotPart>, DialError>> + Send;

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
    ) -> Result<Option<SlotPart>, DialError> {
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
}

impl Default for SlotOptions {
    fn default() -> Self {
        SlotOptions {
            deadline: Duration::from_secs(60),
            allow_private: false,
            builtin: builtin_bootstrap(),
            now: None,
        }
    }
}

/// What the nodes hold of a slot, for a restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotLookup {
    /// Whole slots served, one candidate per node.
    Found(Vec<SlotCandidate>),
    /// At least `MIN_NOT_FOUND` nodes hold no such slot, and none served
    /// any part of it.
    NoBackup,
    /// Neither: too few nodes answered.
    Unreachable,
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
    let mut held = Vec::new();
    for (id, addrs) in nodes {
        let Some(mut conn) = connect(dialer, id, &addrs, deadline).await else {
            continue;
        };
        let work = tokio::time::timeout_at(deadline, write_node(dialer, &mut conn, write));
        let ok = matches!(work.await, Ok(true));
        close(dialer, conn).await;
        if ok {
            held.push(short_id(&id));
        }
    }
    held
}

/// Sends the deletion `del` to the slot's responsibles; returns the short
/// ids of the nodes that took it or hold nothing.
pub async fn delete_slot<D>(
    core: &mut Core,
    dialer: &D,
    del: &SlotDelete,
    opts: SlotOptions,
) -> Vec<String>
where
    D: Dialer + Slotter + Sync,
{
    let deadline = Instant::now() + opts.deadline;
    let nodes = targets(
        core,
        dialer,
        &del.slot,
        RESPONSIBLES,
        false,
        &opts,
        deadline,
    )
    .await;
    let mut taken = Vec::new();
    for (id, addrs) in nodes {
        let Some(mut conn) = connect(dialer, id, &addrs, deadline).await else {
            continue;
        };
        let work = tokio::time::timeout_at(deadline, dialer.delete_slot(&mut conn, del));
        let ok = matches!(work.await, Ok(Ok(r)) if delete_taken(&r));
        close(dialer, conn).await;
        if ok {
            taken.push(short_id(&id));
        }
    }
    taken
}

/// Reads `slot` from its `RESTORE_NODES` closest nodes, after a lookup of
/// its key, and says what they hold (see the module documentation).
pub async fn read_slot<D>(
    core: &mut Core,
    dialer: &D,
    slot: [u8; 32],
    opts: SlotOptions,
) -> SlotLookup
where
    D: Dialer + Slotter + Sync,
{
    let deadline = Instant::now() + opts.deadline;
    let nodes = targets(core, dialer, &slot, RESTORE_NODES, true, &opts, deadline).await;
    let mut answers = Vec::new();
    for (id, addrs) in nodes {
        let Some(mut conn) = connect(dialer, id, &addrs, deadline).await else {
            answers.push(NodeAnswer::Failed);
            continue;
        };
        let mut read = Vec::new();
        let work = tokio::time::timeout_at(deadline, read_node(dialer, &mut conn, slot, &mut read));
        let answer = match work.await {
            Ok(Ok(())) => node_answer(Ok(&read)),
            // A failed exchange or the deadline: what was read still tells
            // whether the node served something.
            Ok(Err(_)) | Err(_) => node_answer(Err(&read)),
        };
        close(dialer, conn).await;
        answers.push(answer);
    }
    verdict(answers)
}

/// `now`, or the system clock.
fn clock(now: Option<u64>) -> u64 {
    now.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    })
}

/// The `count` nodes closest to `slot` that are not blocked, with their
/// addresses (see the module documentation for the bootstrap and the
/// lookup). The view is saved when either ran.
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
        .filter(|id| !state.blocked.contains_key(id))
        .filter_map(|id| {
            let addrs = state.view.get(&id)?.addrs();
            (!addrs.is_empty()).then_some((id, addrs))
        })
        .collect()
}

/// A connection to `id` within `deadline`, or `None`.
async fn connect<D: Connector>(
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
async fn close<D: Connector>(dialer: &D, conn: D::Conn) {
    let _ = tokio::time::timeout(CLOSE_WAIT, dialer.close(conn)).await;
}

/// Puts every part of `write` on the node, then reads them back: true if
/// the node holds my seq (`holds_write`).
async fn write_node<D: Slotter>(dialer: &D, conn: &mut D::Conn, write: &SlotWrite) -> bool {
    for (part, parts, data, sig) in &write.parts {
        let req = PutSlot {
            slot: write.slot,
            owner: write.owner,
            seq: write.seq,
            part: *part,
            parts: *parts,
            data: data.clone(),
            sig: *sig,
            pow: 0,
        };
        match dialer.put_slot(conn, req).await {
            Ok(answer) if put_answer_goes_on(&answer) => {}
            _ => return false,
        }
    }
    let mut read = Vec::with_capacity(write.parts.len());
    for (part, ..) in &write.parts {
        match dialer.get_slot(conn, write.slot, *part).await {
            Ok(Some(p)) => read.push(p),
            _ => return false,
        }
    }
    holds_write(write, &read)
}

/// Reads the parts of `slot` the node holds into `read`: part 0, then the
/// others it announces. Stops at the first part missing (`Ok`, `read`
/// short) or failed exchange (`Err`).
async fn read_node<D: Slotter>(
    dialer: &D,
    conn: &mut D::Conn,
    slot: [u8; 32],
    read: &mut Vec<SlotPart>,
) -> Result<(), DialError> {
    let Some(first) = dialer.get_slot(conn, slot, 0).await? else {
        return Ok(());
    };
    let parts = first.parts;
    read.push(first);
    for part in 1..parts {
        match dialer.get_slot(conn, slot, part).await? {
            Some(p) => read.push(p),
            None => return Ok(()),
        }
    }
    Ok(())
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
    /// seqs or chunkings, or the node failed after part 0).
    Served,
    /// The node holds no such slot.
    NotFound,
    /// Not reached, or failed before any part.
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
        NodeAnswer::Served
    }
}

/// The restore's verdict from every node's answer.
fn verdict(answers: Vec<NodeAnswer>) -> SlotLookup {
    let mut candidates = Vec::new();
    let (mut not_found, mut served) = (0usize, 0usize);
    for answer in answers {
        match answer {
            NodeAnswer::Candidate(c) => candidates.push(c),
            NodeAnswer::Served => served += 1,
            NodeAnswer::NotFound => not_found += 1,
            NodeAnswer::Failed => {}
        }
    }
    if !candidates.is_empty() {
        SlotLookup::Found(candidates)
    } else if not_found >= MIN_NOT_FOUND && served == 0 {
        SlotLookup::NoBackup
    } else {
        SlotLookup::Unreachable
    }
}

#[cfg(test)]
mod tests;
