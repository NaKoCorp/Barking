//! Silent relays (see the module documentation of the sync): dials at once
//! the relays a sync would use, and leaves out those that do not answer.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use barking_packet::MailboxId;
use barking_proto::NodeId;
use tokio::time::{Instant, timeout_at};

use super::Run;
use super::io::{Depositor, Fetcher};
use crate::discover::{DIAL_TIMEOUT, DialError, Dialer, next_ready};
use crate::score::ScoreEvent;

/// Relays dialled at once at most, in each round (as many again among
/// those silent at the last sync).
pub const AT_ONCE: usize = 32;
/// Time the relays dialled at once get to answer, another one having done
/// so; twice the time the first took, if longer: on a slow link, all are
/// slow. Also the least time a dial the end of the sync cuts must have
/// lasted to be held against its relay.
pub const SILENT_AFTER: Duration = Duration::from_secs(2);
/// Syncs that look out for silent relays after a network that did not
/// answer, the first one included. A relay silent in all of them has failed
/// often enough to be avoided, whatever its score was: the ordinary syncs
/// that follow do without it.
pub const AFTER_SILENCE_SYNCS: u8 = 10;

/// The relays just proven alive after a network that did not answer, and
/// how many syncs still start with them (`AFTER_SILENCE_SYNCS` at most).
/// In memory only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AfterSilence {
    proven: HashSet<NodeId>,
    /// Left out of the last of these syncs.
    silent: HashSet<NodeId>,
    syncs: u8,
}

impl From<HashSet<NodeId>> for AfterSilence {
    fn from(proven: HashSet<NodeId>) -> AfterSilence {
        let syncs = if proven.is_empty() {
            0
        } else {
            AFTER_SILENCE_SYNCS
        };
        AfterSilence {
            proven,
            silent: HashSet::new(),
            syncs,
        }
    }
}

impl AfterSilence {
    /// More relays just `proven` alive: the count starts again.
    pub fn add(&mut self, proven: HashSet<NodeId>) {
        let all = self.proven.drain().chain(proven).collect::<HashSet<_>>();
        *self = all.into();
    }

    /// The relays proven alive, none for an ordinary sync.
    pub fn proven(&self) -> &HashSet<NodeId> {
        &self.proven
    }

    /// The next sync is an ordinary one.
    pub fn is_over(&self) -> bool {
        self.syncs == 0
    }

    /// The next sync is the first since the relays were proven alive.
    pub fn is_first(&self) -> bool {
        self.syncs == AFTER_SILENCE_SYNCS
    }

    /// What is left after one more sync, which left the `silent` relays
    /// out. The relays proven alive stay the same.
    #[must_use]
    pub fn next(self, silent: HashSet<NodeId>) -> AfterSilence {
        if self.syncs <= 1 {
            return AfterSilence::default();
        }
        AfterSilence {
            proven: self.proven,
            silent,
            syncs: self.syncs - 1,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests only: `AT_ONCE`, for a view larger than it with few identities.
    pub(super) static AT_ONCE_IN_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(AT_ONCE) };
}

fn at_once() -> usize {
    #[cfg(test)]
    return AT_ONCE_IN_TESTS.get();
    #[cfg(not(test))]
    AT_ONCE
}

/// How many times each relay is in `ids`.
fn count(ids: impl Iterator<Item = NodeId>) -> HashMap<NodeId, usize> {
    let mut out = HashMap::new();
    for id in ids {
        *out.entry(id).or_default() += 1;
    }
    out
}

impl<D> Run<'_, D>
where
    D: Dialer + Depositor + Fetcher + Sync,
{
    /// Dials at once the relays just proven alive, then those `boxes` need
    /// most, up to `AT_ONCE`, and with them as many of those silent the last
    /// time: they cost no wait of their own. While some are silent, dials in
    /// the same way, round after round and as time allows, the responsibles
    /// of `boxes` not dialled yet, those standing in for the silent ones
    /// included. The sessions opened are kept. If no relay answers by the
    /// deadline, nothing is held against anybody.
    pub(super) async fn dial_at_once(&mut self, after: &AfterSilence, boxes: &[MailboxId]) {
        let view = &self.state.view;
        let needed = count(boxes.iter().flat_map(|m| view.responsibles(m, self.now)));
        let (silent, others) = view
            .entries()
            .filter(|(id, e)| after.proven.contains(id) || e.record.is_some())
            .map(|(id, _)| *id)
            .partition(|id| after.silent.contains(id));
        let mut ids = self.most_needed(others, &needed, &after.proven);
        ids.extend(self.most_needed(silent, &needed, &after.proven));
        let Some(wait) = self.dial_round(ids, None).await else {
            return;
        };
        while !self.left_out.is_empty() && Instant::now() + wait < self.deadline {
            let needed = count(boxes.iter().flat_map(|m| self.ranked(m)));
            let ids = needed.keys().filter(|id| !self.dialed.contains(id));
            let ids = self.most_needed(ids.copied().collect(), &needed, &after.proven);
            if ids.is_empty() {
                return;
            }
            self.dial_round(ids, Some(wait)).await;
        }
    }

    /// The first `AT_ONCE` of `ids`: those `proven` alive, then the most
    /// `needed`. Without the avoided ones not proven alive since.
    fn most_needed(
        &self,
        mut ids: Vec<NodeId>,
        needed: &HashMap<NodeId, usize>,
        proven: &HashSet<NodeId>,
    ) -> Vec<NodeId> {
        let avoided = |id: &NodeId| {
            let entry = self.state.view.get(id);
            entry.is_some_and(|e| e.avoided(self.now))
        };
        ids.retain(|id| proven.contains(id) || !avoided(id));
        ids.sort_unstable_by_key(|id| {
            let needed = needed.get(id).copied().unwrap_or(0);
            (!proven.contains(id), Reverse(needed), id.0)
        });
        ids.truncate(at_once());
        ids
    }

    /// Dials `ids` at once and waits `wait` for them; if `None`, until one
    /// answers, then `SILENT_AFTER` from the start, or twice the time that
    /// one took. Those that did not answer by then are left out of this
    /// sync, and ranked last in the next ones. Returns the wait; `None` if
    /// no relay answered this sync.
    async fn dial_round(&mut self, ids: Vec<NodeId>, wait: Option<Duration>) -> Option<Duration> {
        let now = self.now;
        self.tried |= !ids.is_empty();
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
        let mut wait = wait;
        while !pending.is_empty() {
            let until = wait.map_or(self.deadline, |w| self.deadline.min(launch + w));
            let Ok((id, dial)) = timeout_at(until, next_ready(&mut pending)).await else {
                break;
            };
            waiting.remove(&id);
            let answered = matches!(dial, Ok(_) | Err(DialError::Refused(_)));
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
                wait = wait.or(Some(SILENT_AFTER.max(launch.elapsed() * 2)));
                self.answered(id);
            }
        }
        drop(pending);
        let full = wait.is_some_and(|w| launch.elapsed() >= w);
        if self.network_up() {
            for id in waiting {
                // Silent lately already: that is a failure. A single
                // silence, shorter than a full dial, proves too little.
                if full && self.state.down_failed.contains_key(&id) {
                    self.score(id, ScoreEvent::Failure);
                }
                self.state.note_down_failures([id], now);
                self.left_out.insert(id);
            }
        }
        self.save();
        wait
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
