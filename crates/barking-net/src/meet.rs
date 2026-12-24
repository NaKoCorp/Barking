//! What a relay just proven alive teaches: its own record, without which no
//! mailbox is ever fetched from it, and the relays it names.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::Duration;

use barking_proto::NodeId;
use tokio::time::{Instant, timeout_at};

use crate::CandidateBudget;
use crate::discover::{Dialer, confirm_reached, random_lookups, timed_ping};
use crate::state::NetState;
use crate::view::View;

/// Longest `meet`: the user waits for its outcome.
pub const MEET_TIME: Duration = Duration::from_secs(3);

/// What `meet` learned. It holds addresses: it cannot be printed.
pub struct Met {
    learned: View,
}

/// Asks the relay `id`, added by hand and which just answered at `addrs`,
/// for its record, then runs one lookup from it, within `MEET_TIME` in all.
/// The user's own view is not used: its relays may be silent. `skip`: relays
/// never dialled here (blocked, or defaults the user removed).
pub async fn meet<D: Dialer>(
    dialer: &D,
    id: NodeId,
    addrs: Vec<SocketAddr>,
    skip: &HashSet<NodeId>,
    now: u64,
    allow_private: bool,
) -> Met {
    let end = Instant::now() + MEET_TIME;
    let mut learned = View::new(allow_private);
    let (_, answer) = timed_ping(dialer, id, addrs, end).await;
    if let Ok(record) = answer
        && confirm_reached(&mut learned, id, record, now).is_some()
    {
        let mut skip = skip.clone();
        skip.remove(&id);
        let mut budget = CandidateBudget::default();
        let rng = &mut rand::rng();
        // Cut at the end, it keeps the records it brought so far.
        let lookup = random_lookups(&mut learned, dialer, &skip, 1, rng, &mut budget, now);
        let _ = timeout_at(end, lookup).await;
    }
    Met { learned }
}

impl Met {
    /// Merges what was learned into `state`. The relays that answered: the
    /// next sync's `SyncOptions::after_silence`.
    pub fn keep(&self, state: &mut NetState, now: u64) -> HashSet<NodeId> {
        merge(state, &self.learned, now);
        answered(&self.learned)
    }
}

/// The relays of `learned` that answered.
pub(crate) fn answered(learned: &View) -> HashSet<NodeId> {
    let confirmed = learned.entries().filter(|(_, e)| e.confirmed);
    confirmed.map(|(id, _)| *id).collect()
}

/// Adds the relays of `learned` to `state` as discovered ones, confirmed if
/// they answered. Those blocked or dismissed since stay out.
pub(crate) fn merge(state: &mut NetState, learned: &View, now: u64) {
    // Those that answered first: in a full view a candidate gives way to
    // confirmed nodes.
    let (answered, named): (Vec<_>, Vec<_>) = learned.entries().partition(|(_, e)| e.confirmed);
    for (id, e) in answered.into_iter().chain(named) {
        let Some(record) = &e.record else { continue };
        if state.blocked.contains_key(id) {
            continue;
        }
        // Dismissed, then added by hand: the user wants it after all.
        let by_hand = state.view.get(id).is_some_and(|e| e.manual);
        if state.dismissed_defaults.contains(id) && !by_hand {
            continue;
        }
        state.view.insert(record.clone(), now);
        if e.confirmed {
            state.view.confirm(id, now);
            // As after any success: no longer ranked last.
            state.down_failed.remove(id);
        }
    }
}

#[cfg(test)]
mod tests;
