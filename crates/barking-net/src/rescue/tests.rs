use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;

use barking_packet::MailboxId;
use barking_proto::NodeRecord;
use barking_proto::bulletin::key_id;
use barking_proto::relay_list;
use ed25519_dalek::SigningKey;
use rand::SeedableRng;
use rand::rngs::StdRng;
use url::Url;

use super::*;
use crate::discover::DialError;
use crate::list_fetch::ListFetchError;
use crate::nodes;
use crate::relay_lists::ListStore;
use crate::state::NetState;
use crate::test_support::{id_of, record};

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400;

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(future)
}

/// Relays `record(n)`: those of `delays` answer after that time (never:
/// `None`), in steps of a second that each start when polled after the last
/// one, as those of a connection do; the others refuse the connection. Each knows those of `knows`.
#[derive(Default)]
struct Net {
    delays: HashMap<NodeId, Option<Duration>>,
    knows: Vec<usize>,
    stall_finds: bool,
    pings: Mutex<Vec<NodeId>>,
    finds: Mutex<Vec<NodeId>>,
}

impl Net {
    fn live(ns: &[usize]) -> Net {
        let mut net = Net::default();
        for n in ns {
            net.delays.insert(id_of(*n), Some(Duration::ZERO));
        }
        net
    }

    fn slow(mut self, n: usize, secs: u64) -> Net {
        let delay = Some(Duration::from_secs(secs));
        self.delays.insert(id_of(n), delay);
        self
    }

    fn stalled(mut self, ns: &[usize]) -> Net {
        self.delays.extend(ns.iter().map(|n| (id_of(*n), None)));
        self
    }

    fn pinged(&self, n: usize) -> usize {
        let pings = self.pings.lock().unwrap();
        pings.iter().filter(|id| **id == id_of(n)).count()
    }

    async fn wait(&self, id: NodeId) -> Result<(), DialError> {
        match self.delays.get(&id) {
            None => Err(DialError::Unreachable),
            Some(None) => std::future::pending().await,
            Some(Some(d)) => {
                for _ in 0..d.as_secs() {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Ok(())
            }
        }
    }
}

impl Dialer for Net {
    async fn ping(&self, id: NodeId, _: &[SocketAddr]) -> Result<NodeRecord, DialError> {
        self.pings.lock().unwrap().push(id);
        self.wait(id).await?;
        Ok(record((0..11).find(|n| id_of(*n) == id).unwrap(), NOW))
    }

    async fn find_node(
        &self,
        id: NodeId,
        _: &[SocketAddr],
        _: [u8; 32],
    ) -> Result<Vec<NodeRecord>, DialError> {
        self.finds.lock().unwrap().push(id);
        self.wait(id).await?;
        if self.stall_finds {
            std::future::pending::<()>().await;
        }
        Ok(self.knows.iter().map(|n| record(*n, NOW)).collect())
    }
}

/// What a site gives; `None`: it never answers.
type Reply = Option<Result<Vec<u8>, ListFetchError>>;

/// The sites, by URL.
#[derive(Default)]
struct Sites {
    replies: HashMap<Url, Reply>,
    gets: Mutex<usize>,
}

impl Sites {
    fn of(replies: &[(&SignerUrls, Reply)]) -> Sites {
        let replies = replies.iter().map(|(s, r)| (s.urls[0].clone(), r.clone()));
        Sites {
            replies: replies.collect(),
            gets: Mutex::new(0),
        }
    }

    fn gets(&self) -> usize {
        *self.gets.lock().unwrap()
    }
}

impl ListTransport for Sites {
    async fn get(&self, url: &Url) -> Result<Vec<u8>, ListFetchError> {
        *self.gets.lock().unwrap() += 1;
        match self.replies.get(url) {
            Some(Some(r)) => r.clone(),
            Some(None) => std::future::pending().await,
            None => panic!("unexpected fetch"),
        }
    }
}

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn keys(ns: &[u8]) -> Vec<VerifyingKey> {
    ns.iter().map(|n| key(*n).verifying_key()).collect()
}

fn signer(n: u8) -> SignerUrls {
    SignerUrls {
        id: key_id(&key(n).verifying_key()),
        urls: vec![Url::parse(&format!("https://site{n}.test/list.json")).unwrap()],
    }
}

fn entry(n: usize) -> RelayEntry {
    RelayEntry {
        id: id_of(n),
        addr: record(n, NOW).addrs()[0],
    }
}

/// The list of signer `n`, naming the relays `ns`.
fn list(n: u8, seq: u64, ns: &[usize]) -> Vec<u8> {
    let entries: Vec<RelayEntry> = ns.iter().map(|n| entry(*n)).collect();
    relay_list::sign(&key(n), seq, NOW - 100, NOW + 30 * DAY, &entries)
}

/// A client that holds `lists`.
fn client(lists: &[Vec<u8>]) -> (tempfile::TempDir, Core) {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(1);
    let path = dir.path().join("core.db");
    let (mut core, _) = Core::create(&path, &[1; 32], "alice", NOW, &mut rng).unwrap();
    edit_store(&mut core, |s| {
        for bytes in lists {
            s.accept(bytes, &keys(&[1, 2]), NOW, true).unwrap();
        }
    });
    (dir, core)
}

fn edit_store(core: &mut Core, f: impl FnOnce(&mut ListStore)) {
    let mut store = ListStore::load(core).unwrap();
    f(&mut store);
    store.save(core).unwrap();
}

fn state(core: &mut Core) -> NetState {
    NetState::load(core, NOW, true).unwrap()
}

fn edit_state(core: &mut Core, f: impl FnOnce(&mut NetState)) {
    let mut s = state(core);
    f(&mut s);
    s.save(core).unwrap();
}

/// A whole rescue with signers `ns`, and the time `run` took.
fn rescue(core: &mut Core, net: &Net, sites: &Sites, ns: &[u8]) -> (RescueOutcome, Duration) {
    let input = prepare(core, NOW, true, true).unwrap().unwrap();
    let (out, took) = run_with(input, net, sites, ns);
    (apply(core, out, NOW).unwrap(), took)
}

fn run_with(input: RescueInput, net: &Net, sites: &Sites, ns: &[u8]) -> (RescueOutput, Duration) {
    run_until(input, net, sites, ns, None)
}

/// As `run_with`, cancelled after `cancel`.
fn run_until(
    input: RescueInput,
    net: &Net,
    sites: &Sites,
    ns: &[u8],
    cancel: Option<Duration>,
) -> (RescueOutput, Duration) {
    let signers: Vec<SignerUrls> = ns.iter().map(|n| signer(*n)).collect();
    block_on(async {
        let start = tokio::time::Instant::now();
        let cancelled = async {
            match cancel {
                Some(after) => tokio::time::sleep(after).await,
                None => std::future::pending().await,
            }
        };
        let (keys, deadline) = (keys(ns), RESCUE_DEADLINE);
        let out = run(input, net, sites, &signers, &keys, deadline, cancelled).await;
        (out, start.elapsed())
    })
}

fn reached(relays: usize) -> RescueOutcome {
    RescueOutcome::Reached { relays }
}

#[test]
fn stored_lists_are_tried_before_any_fetch() {
    let (_dir, mut core) = client(&[list(1, 1, &[0, 1])]);
    let (net, sites) = (Net::live(&[0]), Sites::default());
    assert_eq!(rescue(&mut core, &net, &sites, &[1]).0, reached(1));
    assert_eq!(sites.gets(), 0);
    let store = ListStore::load(&core).unwrap();
    // Nothing was fetched: the site stays due.
    assert!(store.web_due(NOW) && store.web_days().is_empty());
}

#[test]
fn a_fetch_follows_when_stored_relays_are_silent() {
    let (_dir, mut core) = client(&[list(1, 1, &[0])]);
    let net = Net::live(&[1]);
    let sites = Sites::of(&[(&signer(1), Some(Ok(list(1, 2, &[0, 1]))))]);
    assert_eq!(rescue(&mut core, &net, &sites, &[1]).0, reached(1));
    assert_eq!(sites.gets(), 1);
    // In both lists: tried once.
    assert_eq!((net.pinged(0), net.pinged(1)), (1, 1));
    let store = ListStore::load(&core).unwrap();
    assert_eq!(store.last_seq(&signer(1).id), 2);
    // One contact, after which a valid list waits 6 h.
    assert_eq!(store.web_days().len(), 1);
    assert_eq!(store.web_days()[0].1, 1);
    assert!(!store.web_due(NOW + 6 * 3600 - 1) && store.web_due(NOW + 6 * 3600));
}

#[test]
fn three_confirmed_but_silent_relays_do_not_prevent_a_rescue() {
    let (_dir, mut core) = client(&[]);
    edit_state(&mut core, |s| {
        for n in 5..8 {
            s.view.insert(record(n, NOW), NOW);
            s.view.confirm(&id_of(n), NOW);
        }
        // Known, and silent in the sync that just failed.
        s.view.insert(record(0, NOW), NOW);
        s.note_down_failures([id_of(0), id_of(5)], NOW);
    });
    let mut net = Net::live(&[0]);
    net.knows = vec![0, 3];
    let sites = Sites::of(&[(&signer(1), Some(Ok(list(1, 1, &[0]))))]);
    let input = prepare(&mut core, NOW, false, true).unwrap();
    let (out, _) = run_with(input.expect("a rescue starts"), &net, &sites, &[1]);
    assert_eq!(apply(&mut core, out, NOW).unwrap(), reached(1));

    let s = state(&mut core);
    let e = s.view.get(&id_of(0)).unwrap();
    assert!(e.confirmed && !e.manual && e.manual_addr.is_none());
    // It answered: no longer ranked last.
    assert!(!s.down_failed.contains_key(&id_of(0)));
    assert!(s.down_failed.contains_key(&id_of(5)));
    // Named by the relay reached: a candidate, not proven.
    assert!(!s.view.get(&id_of(3)).unwrap().confirmed);
    assert_eq!(s.view.len(), 5);
}

/// The outcome of a rescue where no relay answers and the site says `reply`.
fn silent(reply: Result<Vec<u8>, ListFetchError>) -> (RescueOutcome, ListStore) {
    let (_dir, mut core) = client(&[list(1, 5, &[0])]);
    let sites = Sites::of(&[(&signer(1), Some(reply))]);
    let outcome = rescue(&mut core, &Net::default(), &sites, &[1]).0;
    (outcome, ListStore::load(&core).unwrap())
}

#[test]
fn a_site_that_answers_blames_the_relays() {
    // A valid list, none of whose relays answers.
    let (outcome, store) = silent(Ok(list(1, 6, &[1])));
    assert_eq!(outcome, RescueOutcome::RelaysSilent);
    assert_eq!(store.last_seq(&signer(1).id), 6);
    assert!(!store.web_due(NOW + 15 * 60));
    // No list, but the site spoke. An older list is no list either.
    for reply in [Err(ListFetchError::Status(404)), Ok(list(1, 4, &[1]))] {
        let (outcome, store) = silent(reply);
        assert_eq!(outcome, RescueOutcome::RelaysSilent);
        assert_eq!(store.last_seq(&signer(1).id), 5);
        assert!(!store.web_due(NOW + 15 * 60 - 1) && store.web_due(NOW + 15 * 60));
    }
}

#[test]
fn an_unreachable_site_is_told_from_the_relays() {
    let (outcome, store) = silent(Err(ListFetchError::Unreachable));
    assert_eq!(outcome, RescueOutcome::SiteUnreachable);
    assert_eq!(store.web_days().len(), 1);
    let (outcome, store) = silent(Err(ListFetchError::NotConnected));
    assert_eq!(outcome, RescueOutcome::SiteUnreachable);
    assert!(store.web_days().is_empty());
}

#[test]
fn offline_only_when_every_fetch_is() {
    let offline = || Some(Err(ListFetchError::Offline));
    assert_eq!(silent(offline().unwrap()).0, RescueOutcome::Offline);
    let (_dir, mut core) = client(&[]);
    let sites = Sites::of(&[
        (&signer(1), offline()),
        (&signer(2), Some(Err(ListFetchError::Unreachable))),
    ]);
    let outcome = rescue(&mut core, &Net::default(), &sites, &[1, 2]).0;
    assert_eq!(outcome, RescueOutcome::SiteUnreachable);
    // One rescue, one contact.
    assert_eq!(ListStore::load(&core).unwrap().web_days()[0].1, 1);
}

#[test]
fn nothing_is_tested_without_a_fetch() {
    let sites = Sites::default();
    // Fetched a moment ago, even for a manual call; then the switch.
    for edit in [
        (|s: &mut ListStore| s.note_web(NOW - 60, false, true)) as fn(&mut ListStore),
        |s| s.set_web_enabled(false),
    ] {
        let (_dir, mut core) = client(&[list(1, 1, &[0])]);
        edit_store(&mut core, edit);
        let net = Net::default();
        let outcome = rescue(&mut core, &net, &sites, &[1]).0;
        assert_eq!(outcome, RescueOutcome::NotTested);
        assert_eq!(net.pinged(0), 1);
    }
    // No signer trusted: nothing at all, even with a list still stored.
    let (_dir, mut core) = client(&[list(1, 1, &[0])]);
    let net = Net::live(&[0]);
    let outcome = rescue(&mut core, &net, &sites, &[]).0;
    assert_eq!(outcome, RescueOutcome::NotTested);
    assert_eq!((net.pinged(0), sites.gets()), (0, 0));
}

#[test]
fn a_signer_no_longer_trusted_loses_its_list() {
    let (_dir, mut core) = client(&[list(1, 1, &[0]), list(2, 1, &[1])]);
    let net = Net::live(&[0, 1]);
    assert_eq!(
        rescue(&mut core, &net, &Sites::default(), &[1]).0,
        reached(1)
    );
    assert_eq!((net.pinged(0), net.pinged(1)), (1, 0));
}

#[test]
fn blocked_and_dismissed_relays_are_never_dialled() {
    let (_dir, mut core) = client(&[list(1, 1, &[0, 1])]);
    let addr = |n| entry(n).addr;
    let defaults = [(id_of(1), addr(1)), (id_of(3), addr(3))];
    nodes::add_default_nodes_in_core(&mut core, &defaults, NOW, true).unwrap();
    for n in [1, 3] {
        assert!(nodes::remove_node_in_core(&mut core, &id_of(n), NOW, true).unwrap());
    }
    for n in [0, 2] {
        nodes::block_node_in_core(&mut core, id_of(n), NOW, true).unwrap();
    }
    let mut net = Net::live(&[0, 1, 2, 3, 4, 5]);
    // Named again by the site's list, then by the relay reached.
    net.knows = vec![0, 1, 2, 3, 5];
    let sites = Sites::of(&[(&signer(1), Some(Ok(list(1, 2, &[0, 1, 4]))))]);
    assert_eq!(rescue(&mut core, &net, &sites, &[1]).0, reached(1));
    assert_eq!(*net.pings.lock().unwrap(), [id_of(4)]);
    let finds = net.finds.lock().unwrap();
    assert!(finds.contains(&id_of(5)));
    let s = state(&mut core);
    for n in 0..4 {
        assert!(!finds.contains(&id_of(n)), "{n}");
        assert!(s.view.get(&id_of(n)).is_none(), "{n}");
    }
}

fn plain_list(signer: u8, ids: std::ops::Range<u8>) -> RelayList {
    let relays = ids.map(|i| RelayEntry {
        id: NodeId([i; 32]),
        addr: SocketAddr::from(([93, 184, 216, i], 4433)),
    });
    RelayList {
        signer: [signer; 8],
        seq: 1,
        issued_at: NOW,
        expires_at: NOW + DAY,
        relays: relays.collect(),
        bytes: Vec::new(),
    }
}

#[test]
fn pick_caps_and_alternates() {
    let lists = [plain_list(1, 0..20), plain_list(2, 20..40)];
    let mut orders = HashSet::new();
    for seed in 0..20 {
        let mut rng = StdRng::seed_from_u64(seed);
        let picked = pick(&lists, &HashSet::new(), &mut rng);
        assert_eq!(picked.len(), 16);
        for (i, (signer, relay)) in picked.iter().enumerate() {
            assert_eq!(*signer, lists[i % 2].signer);
            assert!(lists[i % 2].relays.contains(relay));
        }
        let ids: Vec<NodeId> = picked.iter().map(|(_, r)| r.id).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 16);
        orders.insert(ids);
    }
    assert!(orders.len() > 1, "always the same draw");

    // A short list leaves the other one its 8; a skipped relay, or one of
    // both lists, takes no place twice.
    let lists = [plain_list(1, 0..20), plain_list(2, 0..3)];
    let skip = HashSet::from([NodeId([0; 32])]);
    for seed in 0..20 {
        let picked = pick(&lists, &skip, &mut StdRng::seed_from_u64(seed));
        let ids: HashSet<NodeId> = picked.iter().map(|(_, r)| r.id).collect();
        assert_eq!(ids.len(), picked.len());
        assert!(!ids.contains(&NodeId([0; 32])));
        let of_first = picked.iter().filter(|(s, _)| *s == [1; 8]).count();
        assert_eq!(of_first, 8);
    }
}

#[test]
fn one_signer_of_two_counts_for_two_answers() {
    let (_dir, mut core) = client(&[list(1, 1, &[0, 1, 2]), list(2, 1, &[3, 4])]);
    // Three answers of the first signer do not end the search; one of the
    // second does.
    let net = Net::live(&[0, 1, 2]).slow(3, 1).slow(4, 2);
    let (outcome, _) = rescue(&mut core, &net, &Sites::default(), &[1, 2]);
    assert_eq!(outcome, reached(4));
}

#[test]
fn a_single_signer_can_give_all_three() {
    let (_dir, mut core) = client(&[list(1, 1, &[0, 1, 2, 3])]);
    let net = Net::live(&[0, 1, 2]).slow(3, 1);
    let (outcome, took) = rescue(&mut core, &net, &Sites::default(), &[1]);
    assert_eq!(outcome, reached(3));
    assert_eq!(took, Duration::ZERO);
}

#[test]
fn a_relay_blocked_meanwhile_stays_out() {
    let (_dir, mut core) = client(&[list(1, 1, &[0, 1, 2])]);
    let mailbox = MailboxId([9; 16]);
    nodes::add_default_nodes_in_core(&mut core, &[(id_of(1), entry(1).addr)], NOW, true).unwrap();
    let input = prepare(&mut core, NOW, true, true).unwrap().unwrap();
    let (out, _) = run_with(input, &Net::live(&[0, 1, 2]), &Sites::default(), &[1]);
    assert_eq!(out.outcome, reached(3));
    nodes::block_node_in_core(&mut core, id_of(0), NOW, true).unwrap();
    nodes::remove_node_in_core(&mut core, &id_of(1), NOW, true).unwrap();
    edit_state(&mut core, |s| {
        s.positions.insert((id_of(7), mailbox), 12);
    });
    // Only the relay that can be used counts.
    assert_eq!(apply(&mut core, out, NOW).unwrap(), reached(1));
    let s = state(&mut core);
    assert!(s.view.get(&id_of(0)).is_none() && s.blocked.contains_key(&id_of(0)));
    assert!(s.view.get(&id_of(1)).is_none());
    assert!(s.view.get(&id_of(2)).unwrap().confirmed);
    assert_eq!(s.positions.get(&(id_of(7), mailbox)), Some(&12));
}

#[test]
fn the_switch_turned_off_meanwhile_stays_off() {
    let (_dir, mut core) = client(&[]);
    let input = prepare(&mut core, NOW, true, true).unwrap().unwrap();
    let sites = Sites::of(&[
        (&signer(1), Some(Ok(list(1, 5, &[0])))),
        (&signer(2), Some(Ok(list(2, 5, &[1])))),
    ]);
    let (out, _) = run_with(input, &Net::default(), &sites, &[1, 2]);
    // Meanwhile a sync brought a newer list of the first signer.
    edit_store(&mut core, |s| {
        s.set_web_enabled(false);
        s.accept(&list(1, 6, &[2]), &keys(&[1]), NOW, true).unwrap();
        s.note_relays_asked(NOW);
        s.note_web(NOW - DAY, true, true);
    });
    apply(&mut core, out, NOW).unwrap();
    let store = ListStore::load(&core).unwrap();
    assert!(!store.web_enabled());
    assert!(!store.relays_due(NOW));
    let mut seqs: Vec<_> = store.valid(NOW).iter().map(|l| l.seq).collect();
    seqs.sort_unstable();
    assert_eq!(seqs, [5, 6]);
    assert_eq!(store.last_seq(&signer(1).id), 6);
    assert_eq!(store.web_days().len(), 2);
}

#[test]
fn ends_within_the_deadline() {
    // Nothing ever answers.
    let (_dir, mut core) = client(&[list(1, 1, &[0])]);
    let net = Net::default().stalled(&[0, 1]);
    let stalled = Sites::of(&[(&signer(1), None)]);
    let (outcome, took) = rescue(&mut core, &net, &stalled, &[1]);
    assert_eq!(outcome, RescueOutcome::SiteUnreachable);
    assert!(took <= RESCUE_DEADLINE, "{took:?}");
    assert!(!ListStore::load(&core).unwrap().web_due(NOW));

    // The stored relays hang: time is left for the fetch, its dials and the
    // lookup, which hangs in turn and loses nothing.
    let (_dir, mut core) = client(&[list(1, 1, &[0])]);
    let mut net = Net::default().stalled(&[0, 1]).slow(2, 1);
    net.stall_finds = true;
    let sites = Sites::of(&[(&signer(1), Some(Ok(list(1, 2, &[1, 2]))))]);
    let (outcome, took) = rescue(&mut core, &net, &sites, &[1]);
    assert_eq!(outcome, reached(1));
    assert!(took <= RESCUE_DEADLINE, "{took:?}");
    assert!(!net.finds.lock().unwrap().is_empty());
    assert!(state(&mut core).view.get(&id_of(2)).unwrap().confirmed);
}

#[test]
fn a_lookup_cut_at_the_deadline_keeps_what_it_brought() {
    // Every phase takes all its time: 13 s for the site that hangs, 17 s for
    // the relay that does, then a lookup of two steps of 2 s.
    let (_dir, mut core) = client(&[]);
    let mut net = Net::default().stalled(&[0]).slow(1, 2).slow(2, 2);
    net.knows = vec![2];
    let sites = Sites::of(&[
        (&signer(1), None),
        (&signer(2), Some(Ok(list(2, 1, &[0, 1])))),
    ]);
    let (outcome, took) = rescue(&mut core, &net, &sites, &[1, 2]);
    assert_eq!(outcome, reached(1));
    assert_eq!(took, RESCUE_DEADLINE);
    let s = state(&mut core);
    assert!(s.view.get(&id_of(1)).unwrap().confirmed);
    assert!(s.view.get(&id_of(2)).is_some());
}

#[test]
fn a_site_that_hangs_does_not_hide_the_other() {
    let (_dir, mut core) = client(&[]);
    let sites = Sites::of(&[(&signer(1), None), (&signer(2), Some(Ok(list(2, 1, &[0]))))]);
    let (outcome, took) = rescue(&mut core, &Net::live(&[0]), &sites, &[1, 2]);
    assert_eq!(outcome, reached(1));
    assert!(took <= RESCUE_DEADLINE, "{took:?}");
}

#[test]
fn a_slow_stored_relay_still_counts() {
    // Too slow for its own phase, whether a fetch follows or not.
    let sites = Sites::of(&[(&signer(1), Some(Ok(list(1, 2, &[0, 1]))))]);
    for web in [true, false] {
        let (_dir, mut core) = client(&[list(1, 1, &[0])]);
        edit_store(&mut core, |s| s.set_web_enabled(web));
        let net = Net::default().slow(0, 8);
        assert_eq!(rescue(&mut core, &net, &sites, &[1]).0, reached(1));
        assert_eq!(net.pinged(0), 1);
    }
    assert_eq!(sites.gets(), 1);
}

#[test]
fn a_stored_relay_that_answers_ends_the_wait_for_the_site() {
    // The relay answers at 8 s, in the middle of the fetch.
    let (_dir, mut core) = client(&[list(1, 1, &[0])]);
    let net = Net::default().slow(0, 8);
    let hangs = Sites::of(&[(&signer(1), None)]);
    let (outcome, took) = rescue(&mut core, &net, &hangs, &[1]);
    assert_eq!(outcome, reached(1));
    // 8 s, then the 3 s of a lookup that asks this slow relay.
    assert_eq!(took, Duration::from_secs(11));
    // The request may have left the device: a contact, and a failure.
    let store = ListStore::load(&core).unwrap();
    assert_eq!(store.web_days()[0].1, 1);
    assert!(!store.web_due(NOW + 15 * 60 - 1) && store.web_due(NOW + 15 * 60));

    // The list another site gave before that is kept, its relays not tried.
    let (_dir, mut core) = client(&[list(1, 1, &[0])]);
    let net = Net::default().slow(0, 8);
    let sites = Sites::of(&[(&signer(1), None), (&signer(2), Some(Ok(list(2, 7, &[1]))))]);
    assert_eq!(rescue(&mut core, &net, &sites, &[1, 2]).0, reached(1));
    assert_eq!(net.pinged(1), 0);
    let store = ListStore::load(&core).unwrap();
    assert_eq!(store.last_seq(&signer(2).id), 7);
    assert!(!store.web_due(NOW + 15 * 60));
}

#[test]
fn an_offline_fetch_does_not_count() {
    let (_dir, mut core) = client(&[]);
    let offline = Sites::of(&[(&signer(1), Some(Err(ListFetchError::Offline)))]);
    let outcome = rescue(&mut core, &Net::default(), &offline, &[1]).0;
    assert_eq!(outcome, RescueOutcome::Offline);
    let store = ListStore::load(&core).unwrap();
    assert!(store.web_due(NOW) && store.web_days().is_empty());

    // Back online a minute later: the site is asked at once.
    let sites = Sites::of(&[(&signer(1), Some(Ok(list(1, 1, &[0]))))]);
    let input = prepare(&mut core, NOW + 60, true, true).unwrap().unwrap();
    let (out, _) = run_with(input, &Net::live(&[0]), &sites, &[1]);
    assert_eq!(apply(&mut core, out, NOW + 60).unwrap(), reached(1));
    assert_eq!(sites.gets(), 1);
}

/// What the next sync is told, and what is stored: the relays that answered,
/// and nothing against the others, which the rescue never dialled.
#[test]
fn a_rescue_names_the_relays_that_answered_and_blames_no_other() {
    let (_dir, mut core) = client(&[list(1, 1, &[0])]);
    edit_state(&mut core, |s| {
        for n in [0, 3, 5, 6] {
            s.view.insert(record(n, NOW), NOW);
            s.view.confirm(&id_of(n), NOW);
        }
        s.note_down_failures([id_of(0), id_of(6)], NOW);
    });
    let mut net = Net::live(&[0, 3]);
    net.knows = vec![3, 4];
    let input = prepare(&mut core, NOW, true, true).unwrap().unwrap();
    let (out, _) = run_with(input, &net, &Sites::default(), &[1]);
    // The relay of the list, and the one it named that answered the lookup.
    assert_eq!(out.proven(), HashSet::from([id_of(0), id_of(3)]));
    assert_eq!(apply(&mut core, out, NOW).unwrap(), reached(1));
    let noted: Vec<NodeId> = state(&mut core).down_failed.into_keys().collect();
    assert_eq!(noted, [id_of(6)]);
}

#[test]
fn one_answer_does_not_wait_long_for_the_silent_ones() {
    let (_dir, mut core) = client(&[list(1, 1, &[0, 1])]);
    edit_store(&mut core, |s| s.set_web_enabled(false));
    let net = Net::live(&[0]).stalled(&[1]);
    let (outcome, took) = rescue(&mut core, &net, &Sites::default(), &[1]);
    assert_eq!(outcome, reached(1));
    assert!(took <= Duration::from_secs(3), "{took:?}");
}

#[test]
fn automatic_rescues_keep_their_distance() {
    let (_dir, mut core) = client(&[]);
    let mut at = |now, manual| prepare(&mut core, now, manual, true).unwrap().is_some();
    // Noted before any network work: a run that dies still counts.
    assert!(at(NOW, false));
    assert!(!at(NOW + RESCUE_EVERY_SECS - 1, false));
    assert!(at(NOW + RESCUE_EVERY_SECS, false));
    // A manual call does not wait, and counts.
    let later = NOW + RESCUE_EVERY_SECS + 10;
    assert!(at(later, true));
    assert!(!at(later + RESCUE_EVERY_SECS - 1, false));
    // A clock moved back does not hold the rescues.
    assert!(at(NOW - 30 * DAY, false));
    assert!(!at(NOW - 30 * DAY + 1, false));
}

/// A rescue with the signer 1, cancelled after `cancel`.
fn cancelled(
    core: &mut Core,
    net: &Net,
    sites: &Sites,
    cancel: Duration,
) -> (RescueOutcome, Duration) {
    let input = prepare(core, NOW, true, true).unwrap().unwrap();
    let (out, took) = run_until(input, net, sites, &[1], Some(cancel));
    (apply(core, out, NOW).unwrap(), took)
}

#[test]
fn cancelled_among_the_stored_relays_it_asks_no_site() {
    let (_dir, mut core) = client(&[list(1, 1, &[0])]);
    let (net, sites) = (Net::default().stalled(&[0]), Sites::default());
    let after = Duration::from_secs(1);
    let end = cancelled(&mut core, &net, &sites, after);
    assert_eq!(end, (RescueOutcome::NotTested, after));
    assert_eq!(sites.gets(), 0);
    // Nothing was fetched: the site stays due.
    assert!(ListStore::load(&core).unwrap().web_due(NOW));
}

#[test]
fn cancelled_during_a_fetch_it_is_counted_and_asks_no_other_url() {
    let (_dir, mut core) = client(&[]);
    let mut two = signer(1);
    two.urls
        .push(Url::parse("https://other.test/list.json").unwrap());
    let mut sites = Sites::of(&[(&two, None)]);
    sites.replies.insert(two.urls[1].clone(), None);
    let after = Duration::from_secs(1);
    let input = prepare(&mut core, NOW, true, true).unwrap().unwrap();
    let net = Net::default();
    let (out, took) = block_on(async {
        let start = tokio::time::Instant::now();
        let (signers, keys) = ([two], keys(&[1]));
        let stop = tokio::time::sleep(after);
        let out = run(input, &net, &sites, &signers, &keys, RESCUE_DEADLINE, stop).await;
        (out, start.elapsed())
    });
    assert_eq!(
        apply(&mut core, out, NOW).unwrap(),
        RescueOutcome::NotTested
    );
    assert_eq!((took, sites.gets()), (after, 1));
    assert_eq!(ListStore::load(&core).unwrap().web_days()[0].1, 1);
}

#[test]
fn cancelled_among_the_new_relays_it_keeps_the_list_and_blames_none() {
    let (_dir, mut core) = client(&[]);
    let net = Net::default().stalled(&[0]);
    let sites = Sites::of(&[(&signer(1), Some(Ok(list(1, 3, &[0]))))]);
    let after = Duration::from_secs(1);
    let end = cancelled(&mut core, &net, &sites, after);
    // The site answered, but the relays had no time to.
    assert_eq!(end, (RescueOutcome::NotTested, after));
    let store = ListStore::load(&core).unwrap();
    assert_eq!(store.last_seq(&signer(1).id), 3);
    assert_eq!(store.web_days()[0].1, 1);
}

#[test]
fn cancelled_after_an_answer_it_keeps_the_relay() {
    let (_dir, mut core) = client(&[list(1, 1, &[0, 1])]);
    let net = Net::live(&[0]).stalled(&[1]);
    let after = Duration::from_secs(1);
    let end = cancelled(&mut core, &net, &Sites::default(), after);
    assert_eq!(end, (reached(1), after));
    assert!(state(&mut core).view.get(&id_of(0)).unwrap().confirmed);
}
