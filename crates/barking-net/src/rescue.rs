//! Rescue entry: a sync ended without any relay answering, so the client
//! tries the relays of its signed lists, and only when those are silent too
//! fetches the lists from the signers' sites.
//!
//! In three steps, so that the caller holds the database only for the first
//! and the last: [`prepare`] reads, [`run`] does the network work, [`apply`]
//! merges what was learned into the state as it is by then. The caller then
//! syncs once more if a relay was reached, with [`RescueOutput::proven`]:
//! that sync starts from the relays that answered.
//!
//! Nothing is logged here, and neither [`RescueInput`] nor [`RescueOutput`]
//! can be printed: both hold addresses.

use std::collections::{HashMap, HashSet};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use barking_core::Core;
use barking_proto::bulletin::key_id;
use barking_proto::relay_list::{self, RelayEntry, RelayList, SignerId};
use barking_proto::{NodeId, NodeRecord};
use ed25519_dalek::VerifyingKey;
use rand::seq::SliceRandom;
use tokio::time::{Instant, timeout_at};
use url::Url;

use crate::CandidateBudget;
use crate::discover::{
    BOOTSTRAP_REACHABLE, DIAL_TIMEOUT, DialError, Dialer, confirm_reached, next_ready,
    random_lookups, timed_ping,
};
use crate::list_fetch::{
    ListFetchError, ListTransport, SignerUrls, contacted, fetch_lists, site_reached,
};
use crate::meet::{answered, merge};
use crate::relay_lists::{ListStore, due};
use crate::state::{NetState, StateError};
use crate::view::View;

/// Longest rescue, the sync that follows excepted: `run`'s `deadline`.
pub const RESCUE_DEADLINE: Duration = Duration::from_secs(20);
/// Shortest delay between two rescues the user did not ask for.
pub const RESCUE_EVERY_SECS: u64 = 300;
/// Relays tried at most per list.
const TRIES_PER_SIGNER: usize = 8;
/// Answers of one signer's relays that count toward the
/// `BOOTSTRAP_REACHABLE` that end the search, when several lists are valid:
/// one signer alone does not choose every relay.
const COUNTED_PER_SIGNER: usize = 2;
/// Once a relay answered, how long the others may still take.
const AFTER_FIRST: Duration = Duration::from_secs(3);
/// When each phase of `run` ends at the latest, in twentieths of its
/// deadline (so in seconds for [`RESCUE_DEADLINE`]). A phase that has
/// nothing left to do ends earlier, and leaves its time to the next ones.
const STORED_END: u32 = 5;
const FETCH_END: u32 = 13;
const DIALS_END: u32 = 17;

/// What [`run`] needs, read by [`prepare`].
pub struct RescueInput {
    store: ListStore,
    blocked: HashSet<NodeId>,
    dismissed: HashSet<NodeId>,
    now: u64,
    allow_private: bool,
}

/// What a rescue observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RescueOutcome {
    /// `relays` relays of the lists answered: sync again. From [`apply`],
    /// those the user did not block or dismiss meanwhile; with 0, another
    /// sync is of no use.
    Reached { relays: usize },
    /// The site answered, so the internet connection works, but no relay
    /// did.
    RelaysSilent,
    /// No site answered.
    SiteUnreachable,
    /// The device has no network at all.
    Offline,
    /// No relay answered and no site was asked (too soon after the last
    /// time, turned off, or no signer), or the rescue was cancelled.
    NotTested,
}

/// What [`run`] learned, for [`apply`].
pub struct RescueOutput {
    pub outcome: RescueOutcome,
    /// Relays of the lists that answered, all in `learned`.
    reached: Vec<NodeId>,
    /// The relays reached and those they named.
    learned: View,
    /// The valid lists fetched, as received.
    lists: Vec<Vec<u8>>,
    /// The arguments of `ListStore::note_web`, if a fetch was made. One made
    /// offline does not count: nothing left the device.
    web: Option<(bool, bool)>,
    keys: Vec<VerifyingKey>,
    allow_private: bool,
}

impl RescueOutput {
    /// The relays that answered: the next sync's `SyncOptions::after_silence`.
    pub fn proven(&self) -> HashSet<NodeId> {
        answered(&self.learned)
    }
}

/// Reads what a rescue needs. `None`: an automatic call (not `manual`) less
/// than [`RESCUE_EVERY_SECS`] after the last rescue. The site keeps its own
/// delays either way (`ListStore::web_due`).
///
/// The date is saved here, not by [`apply`]: a rescue during which the app
/// dies counts, and does not start again at every launch.
pub fn prepare(
    core: &mut Core,
    now: u64,
    manual: bool,
    allow_private: bool,
) -> Result<Option<RescueInput>, StateError> {
    let mut store = ListStore::load(core)?;
    if !manual && !due(store.last_rescue_at(), now, RESCUE_EVERY_SECS) {
        return Ok(None);
    }
    let state = NetState::load(core, now, allow_private)?;
    store.set_last_rescue_at(now);
    store.save(core)?;
    Ok(Some(RescueInput {
        store,
        blocked: state.blocked.into_keys().collect(),
        dismissed: state.dismissed_defaults,
        now,
        allow_private,
    }))
}

/// The network work of a rescue, within `deadline`: the relays of the lists
/// held, else the lists of `signers` then their relays, else nothing; then
/// one random lookup from the relays reached. Lists are checked against
/// `keys`; without keys nothing is dialled or fetched.
///
/// Once `cancel` completes, it ends at once and contacts nobody any more:
/// what it learned and contacted so far is in the output.
///
/// The user's own view is not used: its relays are silent, and a lookup
/// started from them would be spent waiting for them.
pub async fn run<D: Dialer, T: ListTransport>(
    input: RescueInput,
    dialer: &D,
    transport: &T,
    signers: &[SignerUrls],
    keys: &[VerifyingKey],
    deadline: Duration,
    cancel: impl Future<Output = ()>,
) -> RescueOutput {
    let RescueInput {
        mut store,
        blocked,
        dismissed,
        now,
        allow_private,
    } = input;
    let mut cancel = Cancel {
        future: pin!(cancel),
        done: false,
    };
    let start = Instant::now();
    let at = |twentieths: u32| start + deadline * twentieths / 20;
    let mut rng = rand::rng();
    let mut search = Search {
        dialer,
        view: View::new(allow_private),
        now,
        tried: blocked.union(&dismissed).copied().collect(),
        pending: Vec::new(),
        signer_of: HashMap::new(),
        reached: Vec::new(),
        first_at: None,
    };

    let held = trusted(&store, keys, now);
    search.dial(pick(&held, &search.tried, &mut rng));
    cancel.or(search.collect(held.len(), at(STORED_END))).await;

    let mut lists = Vec::new();
    let mut fetched = Vec::new();
    if search.reached.is_empty() && !cancel.done {
        if !keys.is_empty() && !signers.is_empty() && store.web_due(now) {
            let transport = Until {
                inner: transport,
                end: at(FETCH_END),
                stopped: AtomicBool::new(false),
            };
            // What `accept` would refuse is no answer: the signer's next URL
            // may hold a newer list.
            let valid = |bytes: &[u8]| {
                let mut store = store.clone();
                store.accept(bytes, keys, now, allow_private).is_ok()
            };
            let fetch = fetch_lists(&transport, signers, valid, &mut rng);
            fetched = search.beside(fetch, &transport, &mut cancel).await;
        }
        let mut from = HashSet::new();
        for bytes in fetched.iter().flatten() {
            if store.accept(bytes, keys, now, allow_private).is_ok()
                && let Ok((signer, _)) = relay_list::signed_seq(bytes, keys)
            {
                from.insert(signer);
                lists.push(bytes.clone());
            }
        }
        let all = trusted(&store, keys, now);
        let valid = all.len();
        let new: Vec<RelayList> = all
            .into_iter()
            .filter(|l| from.contains(&l.signer))
            .collect();
        // The stored relays still pending go on beside the new ones: a slow
        // link is not a silent relay.
        if search.reached.is_empty() {
            search.dial(pick(&new, &search.tried, &mut rng));
        }
        // Nothing is dialled once cancelled.
        cancel.or(search.collect(valid, at(DIALS_END))).await;
    }

    let Search {
        mut view,
        mut tried,
        reached,
        ..
    } = search;
    if !reached.is_empty() {
        for id in &reached {
            tried.remove(id);
        }
        // Cut at the deadline, it keeps the records it brought so far.
        let mut budget = CandidateBudget::default();
        let lookup = random_lookups(&mut view, dialer, &tried, 1, &mut rng, &mut budget, now);
        cancel.or(timeout_at(start + deadline, lookup)).await;
    }

    let offline = fetched.iter().all(|r| *r == Err(ListFetchError::Offline));
    let outcome = if !reached.is_empty() {
        RescueOutcome::Reached {
            relays: reached.len(),
        }
    } else if cancel.done || fetched.is_empty() {
        // Cancelled, the relays had no time to answer: says nothing of them.
        RescueOutcome::NotTested
    } else if fetched.iter().any(site_reached) {
        RescueOutcome::RelaysSilent
    } else if offline {
        RescueOutcome::Offline
    } else {
        RescueOutcome::SiteUnreachable
    };
    RescueOutput {
        outcome,
        reached,
        learned: view,
        web: (!offline).then(|| (!lists.is_empty(), fetched.iter().any(contacted))),
        lists,
        keys: keys.to_vec(),
        allow_private,
    }
}

/// Merges what `run` learned into the state as it is now: only what the
/// rescue brought is written, and what the user or a sync changed meanwhile
/// stays. The relays enter the view as discovered ones, unless blocked or
/// dismissed since.
pub fn apply(core: &mut Core, out: RescueOutput, now: u64) -> Result<RescueOutcome, StateError> {
    if let Some((ok, contacted)) = out.web {
        let mut store = ListStore::load(core)?;
        for bytes in &out.lists {
            // Refused when a newer one came meanwhile: that one stays.
            let _ = store.accept(bytes, &out.keys, now, out.allow_private);
        }
        store.note_web(now, ok, contacted);
        store.save(core)?;
    }
    if out.reached.is_empty() {
        return Ok(out.outcome);
    }
    let mut state = NetState::load(core, now, out.allow_private)?;
    merge(&mut state, &out.learned, now);
    let usable = |id: &&NodeId| state.view.get(id).is_some_and(|e| e.confirmed);
    let relays = out.reached.iter().filter(usable).count();
    state.save(core)?;
    Ok(RescueOutcome::Reached { relays })
}

/// The valid lists of the signers in `keys`: one dropped by a later version
/// of the app loses its effect at once.
fn trusted(store: &ListStore, keys: &[VerifyingKey], now: u64) -> Vec<RelayList> {
    let mut lists = store.valid(now);
    lists.retain(|l| keys.iter().any(|k| key_id(k) == l.signer));
    lists
}

/// At most [`TRIES_PER_SIGNER`] relays per list, drawn at random, none in
/// `skip` and none twice, alternating between signers.
fn pick(
    lists: &[RelayList],
    skip: &HashSet<NodeId>,
    rng: &mut impl rand_core::Rng,
) -> Vec<(SignerId, RelayEntry)> {
    let mut drawn: Vec<(SignerId, Vec<RelayEntry>)> = lists
        .iter()
        .map(|l| {
            let mut relays = l.relays.clone();
            relays.shuffle(rng);
            (l.signer, relays)
        })
        .collect();
    let mut seen = skip.clone();
    let mut out = Vec::new();
    for _ in 0..TRIES_PER_SIGNER {
        for (signer, relays) in &mut drawn {
            while let Some(relay) = relays.pop() {
                if seen.insert(relay.id) {
                    out.push((*signer, relay));
                    break;
                }
            }
        }
    }
    out
}

/// Whether these answers end the search, `lists` lists being valid.
fn enough(answers: impl Iterator<Item = SignerId>, lists: usize) -> bool {
    let most = if lists > 1 {
        COUNTED_PER_SIGNER
    } else {
        BOOTSTRAP_REACHABLE
    };
    let mut by_signer: HashMap<SignerId, usize> = HashMap::new();
    for signer in answers {
        *by_signer.entry(signer).or_default() += 1;
    }
    by_signer.values().map(|n| (*n).min(most)).sum::<usize>() >= BOOTSTRAP_REACHABLE
}

type Ping<'a> = Pin<Box<dyn Future<Output = (NodeId, Result<NodeRecord, DialError>)> + 'a>>;

/// The search for relays that answer.
struct Search<'a, D> {
    dialer: &'a D,
    /// What was learned.
    view: View,
    now: u64,
    /// Never dialled from now on: tried already, blocked or dismissed.
    tried: HashSet<NodeId>,
    pending: Vec<Ping<'a>>,
    /// The signer each relay was drawn from.
    signer_of: HashMap<NodeId, SignerId>,
    reached: Vec<NodeId>,
    /// When the first of them answered.
    first_at: Option<Instant>,
}

impl<'a, D: Dialer> Search<'a, D> {
    /// Pings `relays` all at once, as bootstrap does.
    fn dial(&mut self, relays: Vec<(SignerId, RelayEntry)>) {
        let until = Instant::now() + DIAL_TIMEOUT;
        for (signer, relay) in relays {
            self.tried.insert(relay.id);
            self.signer_of.insert(relay.id, signer);
            let ping = timed_ping(self.dialer, relay.id, vec![relay.addr], until);
            self.pending.push(Box::pin(ping));
        }
    }

    /// Keeps the answers as they come, until there are [`enough`], no ping
    /// is left, `until`, or [`AFTER_FIRST`] past the first answer. The pings
    /// left stay pending.
    async fn collect(&mut self, lists: usize, until: Instant) {
        loop {
            let end = self.first_at.map_or(until, |t| until.min(t + AFTER_FIRST));
            let done = enough(self.reached.iter().map(|id| self.signer_of[id]), lists);
            if done || !self.next_reached(end).await {
                return;
            }
        }
    }

    /// Waits for one more relay to answer; false if none did by `until` or
    /// no ping is left. Dropped before its end, it loses nothing.
    async fn next_reached(&mut self, until: Instant) -> bool {
        while !self.pending.is_empty() {
            let next = timeout_at(until, next_ready(&mut self.pending)).await;
            let Ok((id, answer)) = next else { return false };
            let Ok(record) = answer else { continue };
            // A record that is not its own, or not valid: no use as a relay.
            if confirm_reached(&mut self.view, id, record, self.now).is_none() {
                continue;
            }
            self.first_at.get_or_insert_with(Instant::now);
            self.reached.push(id);
            return true;
        }
        false
    }

    /// Runs `fetch`, made through `transport`, while the pings go on: a
    /// connection only advances when it is polled. The first relay to answer,
    /// or `cancel`, stops the requests, whose results so far are returned.
    async fn beside<T, R>(
        &mut self,
        fetch: impl Future<Output = R>,
        transport: &Until<'_, T>,
        cancel: &mut Cancel<'_, impl Future<Output = ()>>,
    ) -> R {
        let mut fetch = pin!(fetch);
        let mut reached = pin!(self.next_reached(transport.end));
        let mut waiting = true;
        std::future::poll_fn(|cx| {
            if cancel.poll(cx) {
                transport.stopped.store(true, Ordering::Relaxed);
            } else if waiting && let Poll::Ready(answered) = reached.as_mut().poll(cx) {
                waiting = false;
                transport.stopped.store(answered, Ordering::Relaxed);
            }
            // After the pings: a stop is seen at once.
            fetch.as_mut().poll(cx)
        })
        .await
    }
}

/// The end of a rescue asked for from outside.
struct Cancel<'a, F> {
    future: Pin<&'a mut F>,
    done: bool,
}

impl<F: Future<Output = ()>> Cancel<'_, F> {
    /// Whether it was cancelled.
    fn poll(&mut self, cx: &mut Context<'_>) -> bool {
        self.done = self.done || self.future.as_mut().poll(cx).is_ready();
        self.done
    }

    /// Runs `step`, dropped once cancelled: not even started if it was.
    async fn or<S: Future>(&mut self, step: S) {
        let mut step = pin!(step);
        std::future::poll_fn(|cx| {
            if self.poll(cx) {
                return Poll::Ready(());
            }
            step.as_mut().poll(cx).map(drop)
        })
        .await;
    }
}

/// A transport whose requests all end by `end`, or once `stopped`:
/// `fetch_lists` then returns what the other sites gave rather than be cut
/// with it.
struct Until<'a, T> {
    inner: &'a T,
    end: Instant,
    /// Read when a request is polled: whoever sets it polls the fetch next.
    stopped: AtomicBool,
}

impl<T: ListTransport> ListTransport for Until<'_, T> {
    async fn get(&self, url: &Url) -> Result<Vec<u8>, ListFetchError> {
        let stopped = || self.stopped.load(Ordering::Relaxed);
        if stopped() || Instant::now() >= self.end {
            return Err(ListFetchError::NotConnected);
        }
        let mut request = pin!(timeout_at(self.end, self.inner.get(url)));
        std::future::poll_fn(|cx| match request.as_mut().poll(cx) {
            Poll::Ready(Ok(reply)) => Poll::Ready(reply),
            // Cut: it may have left the device.
            Poll::Ready(Err(_)) => Poll::Ready(Err(ListFetchError::Unreachable)),
            Poll::Pending if stopped() => Poll::Ready(Err(ListFetchError::Unreachable)),
            Poll::Pending => Poll::Pending,
        })
        .await
    }
}

#[cfg(test)]
mod tests;
