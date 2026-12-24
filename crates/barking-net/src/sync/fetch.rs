//! Fetch stage of the sync: grouping by best responsible, the move to the
//! next responsible, positions, and the loss audit of session fetches.

use std::collections::{BTreeMap, HashMap, HashSet};

use barking_packet::{Kind, MailboxId, Packet};
use barking_proto::client::{FetchResume, MAX_FETCH_BYTES};
use barking_proto::pow::content_hash;
use barking_proto::{ErrorReason, NodeId};
use tokio::time::Instant;

use super::FetchStop;
use super::io::{Depositor, FetchReply, Fetcher, LinkPage};
use super::{
    AUDIT_EVERY_SECS, CLOSE_TIMEOUT, CROSSCHECK_EVERY_SECS, INTRO_FETCH_BYTES, Mode,
    QUICK_INTRO_BYTES, REREAD_BYTES, REREAD_TIME, Run, SESSION_FETCH_SLICE, UNAUDITED_SYNCS,
    dead_session, intro_slice, receive_all,
};
use crate::discover::{DialError, Dialer};
use crate::plan::{detect_losses, found_messages};
use crate::score::ScoreEvent;

/// A fetch that stopped this way is a successful request: run to the end,
/// or cut by the client's own caps or time. A rate limit is neutral; a cut
/// connection or paced pages are the node's doing.
fn served_well(stop: FetchStop) -> bool {
    matches!(
        stop,
        FetchStop::Complete | FetchStop::ClientLimit | FetchStop::Deadline
    )
}

/// What a fetch stage reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FetchKind {
    /// Session mailboxes: audits, cross-checks, the session slice.
    Sessions,
    /// Introduction mailboxes: their own byte budget and slice.
    Intro,
    /// My rescue device's introduction mailboxes (M5): as `Intro`, sharing
    /// its byte budget, but each request names them alone, on a session
    /// dialled for it and closed after it (`fetch_group_apart`). They are
    /// the same before and after a phrase restore: batched with this
    /// device's own mailboxes, or sent on a session that carries them, they
    /// would show a node that the old and the restored device are one.
    Rescue,
    /// Mailboxes of packets awaiting a verdict (spec §15.5), read only
    /// for it: the introduction budget and slice, every node that accepted
    /// the packet first, then every responsible of the mailbox (the
    /// verdict rule needs them all).
    Verdict,
}

/// How one group fetch ended.
pub(super) enum GroupEnd {
    /// Fetched in full.
    Complete,
    /// Failed, refused, rate limited or truncated: try the next responsible,
    /// except after a truncated fetch of an introduction mailbox, or of any
    /// mailbox in a quick sync unless the node rate-limited (given up).
    /// `counts`: the node answered and did not complete for a reason of its
    /// own (not a rate limit, not the client's slice or deadline running out).
    Incomplete { truncated: bool, counts: bool },
    /// Deadline or slice over: stop the stage.
    Stop,
}

impl<D> Run<'_, D>
where
    D: Dialer + Depositor + Fetcher + Sync,
{
    /// Fetches `mailboxes`, grouped by best responsible, moving the
    /// mailboxes of a failed or truncated group to their next responsible
    /// (introductions and quick syncs: on failure only, a rate limit
    /// included for a quick sync). In a full sync, a mailbox served in full
    /// by a protocol 3 node is read from the next responsible too (see
    /// `settled_by_old`). Returns true if every mailbox was fetched in full
    /// and processed, none on a stand-in while a responsible of it was not
    /// even dialled.
    pub(super) async fn fetch_stage(&mut self, mailboxes: &[MailboxId], kind: FetchKind) -> bool {
        // Introductions and verdicts: bounded, no audit.
        let intro = kind != FetchKind::Sessions;
        let slice = if intro {
            intro_slice()
        } else {
            SESSION_FETCH_SLICE
        };
        let slice_end = (Instant::now() + slice).min(self.deadline);
        let ranked: HashMap<MailboxId, Vec<NodeId>> = mailboxes
            .iter()
            .map(|m| {
                let mut ids = self.ranked(m);
                if kind == FetchKind::Verdict {
                    // Every node that accepted a packet of it must answer,
                    // responsible or not any more (as long as the view can
                    // reach it); stable: those nodes first.
                    for n in self.holders_of(m) {
                        if !ids.contains(&n)
                            && !self.left_out.contains(&n)
                            && self.state.view.get(&n).is_some()
                        {
                            ids.push(n);
                        }
                    }
                    ids.sort_by_key(|n| !self.held_one_of(m, n));
                }
                (*m, ids)
            })
            .collect();
        // Next responsible to try, by mailbox; `None`: given up.
        let mut next: HashMap<MailboxId, Option<usize>> =
            mailboxes.iter().map(|m| (*m, Some(0))).collect();
        let mut done: HashSet<MailboxId> = HashSet::new();
        let mut all_processed = true;
        // Byte budget of the stage: introductions always have one; in a
        // quick sync every stage draws on `quick_bytes`, introductions on
        // `QUICK_INTRO_BYTES` at most. My own and my rescue device's
        // introductions, fetched in stages of their own, share theirs.
        let capped = intro || self.mode == Mode::Quick;
        let shared = matches!(kind, FetchKind::Intro | FetchKind::Rescue);
        let intro_left = |cap: usize| {
            if shared {
                cap.saturating_sub(self.intro_spent)
            } else {
                cap
            }
        };
        let budget = match (self.mode, intro) {
            (Mode::Full, true) => intro_left(INTRO_FETCH_BYTES),
            (Mode::Full, false) => MAX_FETCH_BYTES,
            (Mode::Quick, true) => intro_left(QUICK_INTRO_BYTES).min(self.quick_bytes),
            (Mode::Quick, false) => self.quick_bytes,
        };
        let mut bytes_left = budget;
        // Per node: did any of its session fetches complete this sync?
        // Only raised; a node enters only once it completed, or answered
        // without completing for a reason of its own.
        let mut complete_by_node: HashMap<NodeId, bool> = HashMap::new();
        // Node that served each mailbox in full.
        let mut served: HashMap<MailboxId, NodeId> = HashMap::new();
        // Full sync: a complete fetch from a node older than protocol 4
        // does not settle a mailbox. Such a node never holds a 7-day
        // packet (deposits skip it), so the next responsible is read too;
        // the mailbox settles on the protocol 3 answer only once no other
        // responsible is left. Quick syncs and verdicts keep their rules.
        let read_past_old = self.mode == Mode::Full && kind != FetchKind::Verdict;
        // If the time or the bytes run out first, such a mailbox stays
        // unsettled (not polled): the next sync reads it again.
        let mut settled_by_old: HashSet<MailboxId> = HashSet::new();
        'rounds: loop {
            let mut groups: BTreeMap<[u8; 32], (NodeId, Vec<MailboxId>)> = BTreeMap::new();
            for m in mailboxes {
                if done.contains(m) {
                    continue;
                }
                let pick = match next.get(m).copied() {
                    Some(Some(from)) => {
                        let list = &ranked[m];
                        (from..list.len()).find(|&i| {
                            !self.failed.contains(&list[i]) && !self.limited.contains(&list[i])
                        })
                    }
                    _ => None,
                };
                next.insert(*m, pick);
                match pick {
                    Some(i) => {
                        let list = &ranked[m];
                        groups
                            .entry(list[i].0)
                            .or_insert_with(|| (list[i], Vec::new()))
                            .1
                            .push(*m);
                    }
                    // No newer responsible left: the protocol 3 answer is
                    // all there is.
                    None if settled_by_old.remove(m) => {
                        done.insert(*m);
                        self.report.mailboxes_polled += 1;
                    }
                    None => {}
                }
            }
            if groups.is_empty() {
                break;
            }
            for (_, (node, group)) in groups {
                if Instant::now() >= slice_end || (capped && bytes_left == 0) {
                    break 'rounds;
                }
                let max_bytes = if capped { bytes_left } else { MAX_FETCH_BYTES };
                let (end, bytes, processed) = if kind == FetchKind::Rescue {
                    self.fetch_group_apart(node, &group, max_bytes, slice_end)
                        .await
                } else {
                    self.fetch_group(node, &group, kind, max_bytes, slice_end)
                        .await
                };
                bytes_left = bytes_left.saturating_sub(bytes);
                all_processed &= processed;
                match end {
                    GroupEnd::Complete if kind == FetchKind::Verdict => {
                        // Done once the verdict rule is met (every holder
                        // and responsible answered); otherwise the next
                        // node answers too.
                        for m in &group {
                            if self.verdict_settled(m) {
                                done.insert(*m);
                            } else {
                                next.insert(*m, next[m].map(|i| i + 1));
                            }
                        }
                    }
                    GroupEnd::Complete if read_past_old && self.short_lived.contains(&node) => {
                        complete_by_node.insert(node, true);
                        for m in &group {
                            served.insert(*m, node);
                            settled_by_old.insert(*m);
                            next.insert(*m, next[m].map(|i| i + 1));
                        }
                    }
                    GroupEnd::Complete => {
                        complete_by_node.insert(node, true);
                        for m in &group {
                            served.insert(*m, node);
                            settled_by_old.remove(m);
                        }
                        done.extend(group.iter().copied());
                        self.report.mailboxes_polled += group.len();
                    }
                    GroupEnd::Incomplete { truncated, counts } => {
                        // A dead node already failed; a rate limit or the
                        // client's own slow link is not the node's doing.
                        if counts {
                            complete_by_node.entry(node).or_insert(false);
                        }
                        // Quick sync: what the best responsible served is
                        // enough; the next one only if it served nothing.
                        let give_up = truncated
                            && (intro
                                || (self.mode == Mode::Quick && !self.limited.contains(&node)));
                        for m in &group {
                            let step = if give_up {
                                // A flooded introduction mailbox is not
                                // worth fetching twice.
                                None
                            } else {
                                next[m].map(|i| i + 1)
                            };
                            next.insert(*m, step);
                        }
                    }
                    GroupEnd::Stop => {
                        break 'rounds;
                    }
                }
            }
        }
        let spent = budget.saturating_sub(bytes_left);
        if self.mode == Mode::Quick {
            self.quick_bytes = self.quick_bytes.saturating_sub(spent);
        }
        if shared {
            self.intro_spent = self.intro_spent.saturating_add(spent);
        }
        if !intro && self.mode == Mode::Full {
            self.crosschecks(&ranked, &served, slice_end).await;
            self.note_audits(complete_by_node);
            let queue = std::mem::take(&mut self.reread_queue);
            self.rereads(queue, slice_end).await;
        }
        all_processed
            && mailboxes.iter().all(|m| done.contains(m))
            && !served.iter().any(|(m, by)| self.stood_in(m, by))
    }

    /// `by` stands in for a responsible of `mailbox` left out, and one of
    /// those responsibles was not dialled this sync.
    fn stood_in(&self, mailbox: &MailboxId, by: &NodeId) -> bool {
        if self.left_out.is_empty() {
            return false;
        }
        let own = self.state.view.responsibles(mailbox, self.now);
        !own.contains(by) && own.iter().any(|id| !self.dialed.contains(id))
    }

    /// Cross-checks, once every primary round is over: each session mailbox
    /// served in full is read again from the best other responsible, at
    /// most every `CROSSCHECK_EVERY_SECS` per (node, mailbox), within the
    /// session slice. Items go through the normal processing (positions,
    /// loss audit). A best responsible that answers but keeps nothing would
    /// otherwise never be left, its fetches succeeding empty.
    async fn crosschecks(
        &mut self,
        ranked: &HashMap<MailboxId, Vec<NodeId>>,
        served: &HashMap<MailboxId, NodeId>,
        slice_end: Instant,
    ) {
        let now = self.now;
        let mut by_mailbox: Vec<(&MailboxId, &NodeId)> = served.iter().collect();
        by_mailbox.sort_unstable_by_key(|(m, _)| m.0);
        let mut groups: BTreeMap<[u8; 32], (NodeId, Vec<MailboxId>)> = BTreeMap::new();
        for (m, by) in by_mailbox {
            let Some(other) = ranked.get(m).and_then(|list| {
                list.iter()
                    .find(|n| *n != by && !self.failed.contains(n) && !self.limited.contains(n))
            }) else {
                continue;
            };
            if self
                .state
                .crosscheck_due(other, m, now, CROSSCHECK_EVERY_SECS)
            {
                groups
                    .entry(other.0)
                    .or_insert_with(|| (*other, Vec::new()))
                    .1
                    .push(*m);
            }
        }
        for (_, (node, group)) in groups {
            if Instant::now() >= slice_end || self.over() {
                break;
            }
            for m in &group {
                self.state.note_crosscheck(&node, m, now);
            }
            let (end, _, _) = self
                .fetch_group(
                    node,
                    &group,
                    FetchKind::Sessions,
                    MAX_FETCH_BYTES,
                    slice_end,
                )
                .await;
            if matches!(end, GroupEnd::Stop) {
                break;
            }
        }
        self.save();
    }

    /// Counts the syncs in which none of a node's session fetches completed;
    /// from `UNAUDITED_SYNCS` on, one failure per sync.
    fn note_audits(&mut self, complete_by_node: HashMap<NodeId, bool>) {
        for (node, complete) in complete_by_node {
            if complete {
                self.state.unaudited.remove(&node);
                continue;
            }
            let count = self.state.unaudited.entry(node).or_insert(0);
            *count = count.saturating_add(1);
            if *count >= UNAUDITED_SYNCS {
                self.score(node, ScoreEvent::Failure);
            }
        }
        self.save();
    }

    /// Nodes that accepted one of the packets awaiting a verdict in
    /// `mailbox`, by id.
    fn holders_of(&self, mailbox: &MailboxId) -> Vec<NodeId> {
        let mut out: Vec<NodeId> = self
            .verdict_packets
            .values()
            .filter(|(m, _)| m == mailbox)
            .flat_map(|(_, holders)| holders.iter().copied())
            .collect();
        out.sort_unstable_by_key(|n| n.0);
        out.dedup();
        out
    }

    /// `node` accepted one of the packets awaiting a verdict in `mailbox`.
    fn held_one_of(&self, mailbox: &MailboxId, node: &NodeId) -> bool {
        self.verdict_packets
            .iter()
            .any(|(p, (m, _))| m == mailbox && self.accepted_by(p, node))
    }

    /// Saved positions of `group` on `node`. A verdict fetch reads its
    /// mailboxes from their start: a node that still holds the packet
    /// cannot hide it behind a saved position. Other stages resume.
    fn resume(&self, node: NodeId, group: &[MailboxId], kind: FetchKind) -> FetchResume {
        let mut resume = self.state.resume(&node, group);
        if kind == FetchKind::Verdict {
            resume.seen.clear();
        }
        resume
    }

    /// Page size a fetch from `node` starts from.
    fn link_page(&self, node: NodeId) -> LinkPage {
        LinkPage {
            bytes: self.state.page_bytes(&node),
            confirmed: false,
        }
    }

    /// Records the page size a fetch from `node` reached, and whether a
    /// timeout confirmed it in this sync (see `NetState::recover_page_bytes`).
    fn note_link_page(&mut self, node: NodeId, page: LinkPage) {
        self.state.set_page_bytes(&node, page.bytes);
        if page.confirmed {
            self.page_confirmed.insert(node);
        }
    }

    /// One fetch of my rescue device's mailboxes `group` from `node` (M5),
    /// on a session of its own: the session kept with `node`, if any, is
    /// set aside, a new one dialled for this fetch, then closed, never
    /// kept for another request, and the kept one given back. As
    /// `fetch_group` otherwise.
    async fn fetch_group_apart(
        &mut self,
        node: NodeId,
        group: &[MailboxId],
        max_bytes: usize,
        slice_end: Instant,
    ) -> (GroupEnd, usize, bool) {
        let was_failed = self.failed.contains(&node);
        let kept = self
            .conns
            .remove(&node)
            .map(|c| (c, self.unused.remove(&node)));
        let out = self
            .fetch_group(node, group, FetchKind::Rescue, max_bytes, slice_end)
            .await;
        if let Some(conn) = self.conns.remove(&node) {
            self.unused.remove(&node);
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, self.dialer.close(conn)).await;
        }
        // The kept session is given back even if this one failed: a node
        // may refuse a second session from one address, or this dial time
        // out, while the kept one still works (a dead one is dialled again
        // by its next request). The node is then not left out of the sync.
        if let Some((conn, unused)) = kept {
            if !was_failed {
                self.failed.remove(&node);
            }
            self.conns.insert(node, conn);
            if unused {
                self.unused.insert(node);
            }
        }
        out
    }

    /// One fetch of `group` from `node`. Returns how it ended, the bytes
    /// received and whether every item was processed.
    async fn fetch_group(
        &mut self,
        node: NodeId,
        group: &[MailboxId],
        kind: FetchKind,
        max_bytes: usize,
        slice_end: Instant,
    ) -> (GroupEnd, usize, bool) {
        // Introductions and verdicts: no audit, no re-read.
        let intro = kind != FetchKind::Sessions;
        let mut resume = self.resume(node, group, kind);
        // Mailboxes read from their very start: the only ones a loss audit
        // may rely on (a resumed fetch skips the items already seen).
        let from_start: Vec<MailboxId> = group
            .iter()
            .filter(|m| resume.seen.get(&m.0).copied().unwrap_or(0) == 0)
            .copied()
            .collect();
        // A kept session may have died since its last request: one new dial
        // before the node is failed.
        let mut redialled = false;
        let (conn, reply) = loop {
            let Some((mut conn, fresh)) = self.take_conn(node).await else {
                let end = if self.over() {
                    GroupEnd::Stop
                } else {
                    GroupEnd::Incomplete {
                        truncated: false,
                        counts: false,
                    }
                };
                return (end, 0, true);
            };
            let slice = slice_end.saturating_duration_since(Instant::now());
            let mut page = self.link_page(node);
            let fetch =
                self.dialer
                    .fetch(&mut conn, group, &mut resume, max_bytes, slice, &mut page);
            let reply = match tokio::time::timeout_at(self.deadline, fetch).await {
                Err(_) => return (GroupEnd::Stop, 0, true),
                Ok(r) => r,
            };
            self.note_link_page(node, page);
            match &reply {
                Err(e) if !fresh && !redialled && dead_session(e) => {
                    redialled = true;
                    resume = self.resume(node, group, kind);
                }
                _ => break (conn, reply),
            }
        };
        self.note_protocol(node, &conn);
        let not_served = |truncated| GroupEnd::Incomplete {
            truncated,
            counts: false,
        };
        let (items, stop) = match reply {
            Ok(FetchReply::Items { items, stop }) => (items, stop),
            Ok(FetchReply::RateLimited) | Err(DialError::Refused(ErrorReason::RateLimited)) => {
                self.answered(node);
                self.limited.insert(node);
                self.keep_conn(node, conn);
                return (not_served(true), 0, true);
            }
            Err(DialError::Refused(_)) => {
                self.answered(node);
                self.keep_conn(node, conn);
                return (not_served(false), 0, true);
            }
            Err(_) => {
                self.fail(node);
                return (not_served(false), 0, true);
            }
        };
        let complete = stop == FetchStop::Complete;
        // Only a cut connection or paced pages may be the node's doing: a
        // rate limit, a client cap, the call's deadline or the client's
        // slice running out (a slow link) never count against it.
        let counts = (stop == FetchStop::Connection && Instant::now() < slice_end)
            || stop == FetchStop::Paced;
        self.answered(node);
        if served_well(stop) {
            self.score(node, ScoreEvent::Success);
        }
        if stop == FetchStop::Connection {
            // A cut connection leaves a dead session: the next request on
            // this node dials again.
            drop(conn);
        } else {
            self.keep_conn(node, conn);
        }
        if stop == FetchStop::RateLimited {
            self.limited.insert(node);
        }
        let bytes = items
            .iter()
            .map(Vec::len)
            .fold(0usize, usize::saturating_add);
        let processed = self.take_items(&items);
        self.note_seen(&items);
        if processed {
            self.state.set_positions(&node, group, &resume);
            if complete {
                for m in from_start.iter().filter(|m| self.verdict_boxes.contains(m)) {
                    self.answered.entry(*m).or_default().insert(node);
                }
            }
        }
        if !intro && self.mode == Mode::Full {
            // A truncated fetch audits nothing.
            let audited: &[MailboxId] = if complete { &from_start } else { &[] };
            self.audit(node, &items, audited);
            for m in audited {
                self.state.note_audit(&node, m, self.now);
            }
        }
        let s = self.stats(node);
        s.fetched = true;
        s.mailboxes = s
            .mailboxes
            .saturating_add(u32::try_from(group.len()).unwrap_or(u32::MAX));
        s.received = s
            .received
            .saturating_add(u32::try_from(items.len()).unwrap_or(u32::MAX));
        s.fetched_ids.extend(
            items
                .iter()
                .filter_map(|i| Packet::decode(i).ok())
                .map(|p| p.id),
        );
        self.save();
        // A cut connection leaves no session worth re-reading on.
        if !intro && self.mode == Mode::Full && stop != FetchStop::Connection {
            self.reread_queue.push((node, group.to_vec()));
        }
        let end = if complete {
            GroupEnd::Complete
        } else {
            GroupEnd::Incomplete {
                truncated: true,
                counts,
            }
        };
        (end, bytes, processed)
    }

    /// Passes fetched items to the core. False if one could not be processed.
    fn take_items(&mut self, items: &[Vec<u8>]) -> bool {
        let mut received = Vec::new();
        let mut errors = 0;
        let processed = receive_all(self.core, items, self.now, |r| match r {
            Ok(o) => received.push(o),
            Err(_) => errors += 1,
        });
        self.report.received.append(&mut received);
        self.report.receive_errors += errors;
        self.report.items_received += items.len();
        processed
    }

    /// Audit re-reads, once every regular round of the session fetch is
    /// over, so that they never take time from a regular fetch: each mailbox
    /// fetched from a node, holding a message the node accepted and neither
    /// audited nor re-read there for `AUDIT_EVERY_SECS`, is read again from
    /// its start in a call of its own, on the session already open. All
    /// re-reads together get at most `REREAD_BYTES` and `REREAD_TIME`, never
    /// past `slice_end`. Every try is dated (a cut one backs off like an
    /// audit); a mailbox is audited only if its re-read reached its end and
    /// its items were processed. Positions are left as they are, and nothing
    /// here counts against a node's completion record.
    async fn rereads(&mut self, queue: Vec<(NodeId, Vec<MailboxId>)>, slice_end: Instant) {
        let end = (Instant::now() + REREAD_TIME).min(slice_end);
        let mut bytes_left = REREAD_BYTES;
        'nodes: for (node, group) in queue {
            for m in self.audit_targets(node, &group) {
                if Instant::now() >= end || bytes_left == 0 {
                    return;
                }
                if self.limited.contains(&node) {
                    break;
                }
                let Some(kept) = self.conns.remove(&node) else {
                    break;
                };
                self.unused.remove(&node);
                self.state.note_reread(&node, &m, self.now);
                let one = [m];
                // The kept session may have died since its last request:
                // one new dial before the node is failed.
                let mut conn = Some(kept);
                let (conn, reply) = loop {
                    let fresh = conn.is_none();
                    let mut c = match conn.take() {
                        Some(c) => c,
                        // The new dial failed: on to the next node.
                        None => match self.take_conn(node).await {
                            Some((c, _)) => c,
                            None => {
                                self.save();
                                continue 'nodes;
                            }
                        },
                    };
                    let mut resume = FetchResume::default();
                    let slice = end.saturating_duration_since(Instant::now());
                    let mut page = self.link_page(node);
                    let fetch =
                        self.dialer
                            .fetch(&mut c, &one, &mut resume, bytes_left, slice, &mut page);
                    // Out of time: the session is dropped mid-request.
                    let Ok(reply) = tokio::time::timeout_at(end, fetch).await else {
                        self.save();
                        return;
                    };
                    self.note_link_page(node, page);
                    match &reply {
                        Err(e) if !fresh && dead_session(e) => {}
                        _ => break (c, reply),
                    }
                };
                match reply {
                    Ok(FetchReply::Items { items, stop }) => {
                        self.answered(node);
                        if served_well(stop) {
                            self.score(node, ScoreEvent::Success);
                        }
                        // A cut connection leaves a dead session.
                        if stop != FetchStop::Connection {
                            self.keep_conn(node, conn);
                        }
                        bytes_left = bytes_left.saturating_sub(
                            items.iter().map(Vec::len).fold(0, usize::saturating_add),
                        );
                        let processed = self.take_items(&items);
                        self.note_seen(&items);
                        self.stats(node).fetched_ids.extend(
                            items
                                .iter()
                                .filter_map(|i| Packet::decode(i).ok())
                                .map(|p| p.id),
                        );
                        let finished = stop == FetchStop::Complete && processed;
                        self.audit(node, &items, if finished { &one } else { &[] });
                        if finished {
                            self.state.note_audit(&node, &m, self.now);
                        }
                        if stop == FetchStop::RateLimited {
                            self.limited.insert(node);
                        }
                    }
                    Ok(FetchReply::RateLimited)
                    | Err(DialError::Refused(ErrorReason::RateLimited)) => {
                        self.answered(node);
                        self.limited.insert(node);
                        self.keep_conn(node, conn);
                    }
                    Err(DialError::Refused(_)) => {
                        self.answered(node);
                        self.keep_conn(node, conn);
                    }
                    Err(_) => self.fail(node),
                }
                self.save();
            }
        }
    }

    /// Mailboxes of `group` holding one of my pending messages that `node`
    /// accepted, whose last audit on `node` is `AUDIT_EVERY_SECS` old.
    fn audit_targets(&mut self, node: NodeId, group: &[MailboxId]) -> Vec<MailboxId> {
        let Ok(outbox) = self.core.pending_outbox(self.now) else {
            return Vec::new();
        };
        let mut out: Vec<MailboxId> = outbox
            .iter()
            .filter_map(|b| {
                let p = Packet::decode(b).ok()?;
                (p.kind == Kind::Message
                    && group.contains(&p.mailbox)
                    && self.state.ledger.holders(&content_hash(b)).contains(&node)
                    && self
                        .state
                        .audit_due(&node, &p.mailbox, self.now, AUDIT_EVERY_SECS))
                .then_some(p.mailbox)
            })
            .collect();
        out.sort_unstable_by_key(|m| m.0);
        out.dedup();
        out
    }

    /// Loss audit of a session fetch from `node`: `audited` are the
    /// mailboxes read in full from their start. The send queue is read after
    /// the items were processed, so that receipts just fetched took their
    /// messages out of it.
    fn audit(&mut self, node: NodeId, items: &[Vec<u8>], audited: &[MailboxId]) {
        if !audited.is_empty()
            && let Ok(outbox) = self.core.pending_outbox(self.now)
        {
            let lost = detect_losses(
                &mut self.state.ledger,
                &node,
                audited,
                items,
                &outbox,
                self.now,
            );
            for _ in lost {
                self.score(node, ScoreEvent::Lost);
            }
        }
        if !self.found.contains(&node)
            && !found_messages(&self.state.ledger, &node, items).is_empty()
        {
            self.found.insert(node);
            self.score(node, ScoreEvent::Found);
        }
    }
}
