//! Silent relays (see the module documentation of the sync): dials at once
//! the relays a sync would use, and leaves out those that do not answer.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use barking_packet::MailboxId;
use barking_proto::NodeId;
use tokio::time::{Instant, timeout_at};

use super::Run;
use super::io::{Depositor, Fetcher};
use crate::discover::{DIAL_TIMEOUT, DialError, Dialer, next_ready};
use crate::score::ScoreEvent;
use crate::view::hour;

/// Relays dialled at once at most.
pub const AT_ONCE: usize = 32;
/// Time the relays dialled at once get to answer, another one having done
/// so; twice the time the first took, if longer: on a slow link, all are
/// slow. Also the least time a dial the end of the sync cuts must have
/// lasted to be held against its relay.
pub const SILENT_AFTER: Duration = Duration::from_secs(2);

impl<D> Run<'_, D>
where
    D: Dialer + Depositor + Fetcher + Sync,
{
    /// One of `boxes` has at most one responsible that was not silent lately
    /// (`NetState::down_failed`): one after the other, their dials would
    /// take the whole sync.
    pub(super) fn mostly_silent(&self, boxes: &[MailboxId]) -> bool {
        let noted = &self.state.down_failed;
        !noted.is_empty()
            && boxes.iter().any(|m| {
                let ids = self.state.view.responsibles(m, self.now);
                let silent = ids.iter().filter(|id| noted.contains_key(id)).count();
                silent > 0 && ids.len() - silent <= 1
            })
    }

    /// Dials at once the relays just `proven` alive, then those `boxes`
    /// need most, `AT_ONCE` in all. The sessions opened are kept. As soon
    /// as one relay answered, those that do not by `SILENT_AFTER` are left
    /// out of this sync and ranked last in the next ones; when most are
    /// silent, so are the relays there was no room to dial. If none
    /// answers by the deadline, nothing is held against anybody.
    pub(super) async fn dial_at_once(&mut self, proven: &HashSet<NodeId>, boxes: &[MailboxId]) {
        let now = self.now;
        let view = &self.state.view;
        let mut needed: HashMap<NodeId, usize> = HashMap::new();
        for id in boxes.iter().flat_map(|m| view.responsibles(m, now)) {
            *needed.entry(id).or_default() += 1;
        }
        let mut ids: Vec<NodeId> = view
            .entries()
            .filter(|(id, e)| proven.contains(id) || (e.record.is_some() && !e.avoided(now)))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable_by_key(|id| {
            let needed = needed.get(id).copied().unwrap_or(0);
            (!proven.contains(id), std::cmp::Reverse(needed), id.0)
        });
        let ids: Vec<NodeId> = ids.into_iter().take(AT_ONCE).collect();
        if ids.is_empty() {
            return;
        }
        self.tried = true;
        let launch = Instant::now();
        let dialer = self.dialer;
        let mut waiting: HashSet<NodeId> = ids.iter().copied().collect();
        let mut pending = Vec::with_capacity(ids.len());
        for id in ids {
            self.dialed.insert(id);
            let addrs = self.state.view.get(&id).map(|e| e.addrs());
            let addrs = addrs.unwrap_or_default();
            pending.push(Box::pin(async move {
                let dial = timeout_at(launch + DIAL_TIMEOUT, dialer.connect(id, &addrs)).await;
                (id, dial.unwrap_or(Err(DialError::Timeout)))
            }));
        }
        let mut until = self.deadline;
        // Among the relays not proven before.
        let (mut alive, mut silent) = (0usize, 0usize);
        while !pending.is_empty() {
            let Ok((id, dial)) = timeout_at(until, next_ready(&mut pending)).await else {
                break;
            };
            waiting.remove(&id);
            let answered = matches!(dial, Ok(_) | Err(DialError::Refused(_)));
            if !proven.contains(&id) {
                *(if answered { &mut alive } else { &mut silent }) += 1;
            }
            match dial {
                Ok(conn) => {
                    self.state.view.confirm(&id, now);
                    self.state.down_failed.remove(&id);
                    self.keep_conn(id, conn);
                    self.unused.insert(id);
                }
                Err(DialError::Refused(_) | DialError::NoAddress) => {
                    self.failed.insert(id);
                }
                Err(_) => self.fail_dial(id),
            }
            if answered {
                if !self.report.network_up {
                    let wait = SILENT_AFTER.max(launch.elapsed() * 2);
                    until = until.min(launch + wait);
                }
                self.answered(id);
            }
        }
        drop(pending);
        if !self.network_up() {
            self.save();
            return;
        }
        for id in waiting {
            silent += usize::from(!proven.contains(&id));
            // Silent at another hour already: that is a failure. A single
            // silence, shorter than a full dial, proves too little.
            let noted = self.state.down_failed.get(&id);
            if noted.is_some_and(|at| *at < hour(now)) {
                self.score(id, ScoreEvent::Failure);
            }
            self.state.note_down_failures([id], now);
            self.left_out.insert(id);
        }
        if silent > alive {
            let entries = self.state.view.entries();
            let not_dialled = entries.filter(|(id, _)| !self.dialed.contains(id));
            self.left_out.extend(not_dialled.map(|(id, _)| *id));
        }
        self.save();
    }

    /// The responsibles of `mailbox` for this sync, best first: the next
    /// closest relays stand in for those left out, and those silent lately
    /// rank last.
    pub(super) fn ranked(&self, mailbox: &MailboxId) -> Vec<NodeId> {
        let view = &self.state.view;
        let ids = view.responsibles_by_score_without(mailbox, &self.left_out, self.now);
        self.state.order_responsibles(ids)
    }
}
