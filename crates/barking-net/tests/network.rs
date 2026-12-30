//! The network client against real nodes: 8 `barking-node`s on 127.0.0.1
//! (`barking_node::testing`), and clients driving real `barking-core` cores
//! through `barking_net::sync` (spec §1, success criteria; §9).
//!
//! On a single address the client keeps at most `MAX_PER_PREFIX` (2)
//! responsibles per mailbox: the two closest nodes.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_core::identity::Fingerprint;
use barking_core::store::MessageStatus;
use barking_core::transparency::{AvoidReason, TransparencyEvent};
use barking_core::{Core, ReceiveOutcome, RouteStep};
use barking_dht::{distance, mailbox_key};
use barking_net::push::PushConfig;
use barking_net::score::{START_SCORE, ScoreEvent};
use barking_net::sync::{REPLICATION_SLACK_SECS, short_id};
use barking_net::{NetState, QuicDialer, SyncOptions, SyncReport, sync};
use barking_node::testing::{
    FakeRelay, StoppedNode, TICK, TestNode, id_of, key, network, network_with, set_clock_offset,
};
use barking_packet::{Kind, MailboxId, Packet};
use barking_proto::NodeId;
use barking_proto::pow::content_hash;
use barking_proto::push::{ApnsEnv, SealKey, open};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Nodes of the test network.
const NODES: usize = 8;
/// Longest sync of these tests (nodes are local).
const SYNC_DEADLINE: Duration = Duration::from_secs(60);
/// A sync with every node down ends after 3 failed dials and the probe of
/// the node added by hand, 10 s each (spec §6), far within the production
/// deadline (180 s) it is given.
const DOWN_ENDS_WITHIN: Duration = Duration::from_secs(55);

/// The timing-sensitive tests run one at a time.
static TIMING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The nodes' clock offset is process-wide (`set_clock_offset`): a test
/// that moves it holds this for writing (`ClockMove`), every other test
/// holds it for reading, so none runs its nodes on a moved clock (deposits
/// refused as expired). Taken after `TIMING` by the tests that take both.
static CLOCK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

/// The nodes' clock left alone while this test runs.
async fn clock_kept() -> tokio::sync::RwLockReadGuard<'static, ()> {
    CLOCK.read().await
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

// --- Client log capture ---

/// Everything the client crates logged in this test binary.
static LOGS: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();

struct LogSink(Arc<Mutex<Vec<u8>>>);

impl Write for LogSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Installs (once) a subscriber keeping every event of the client crates,
/// at every level. The nodes run in the same process: their own crate
/// (`barking_node`) and the transport libraries they share with the client
/// (`quinn`, `rustls`) are left out.
fn capture_logs() -> Arc<Mutex<Vec<u8>>> {
    Arc::clone(LOGS.get_or_init(|| {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&buf);
        let targets = Targets::new()
            .with_target("barking_net", tracing::Level::TRACE)
            .with_target("barking_core", tracing::Level::TRACE)
            .with_target("barking_proto", tracing::Level::TRACE)
            .with_target("barking_dht", tracing::Level::TRACE);
        let layer = tracing_subscriber::fmt::layer()
            .with_writer(move || LogSink(Arc::clone(&sink)))
            .with_filter(targets);
        tracing_subscriber::registry().with(layer).init();
        buf
    }))
}

// --- Clients ---

/// A client: its home directory (the core's database) and its core.
struct Client {
    home: tempfile::TempDir,
    core: Core,
}

fn client(name: &str, seed: u8) -> Client {
    let home = tempfile::tempdir().unwrap();
    let (core, _) = Core::create(
        &home.path().join("core.db"),
        &[seed; 32],
        name,
        now(),
        &mut rand::rng(),
    )
    .unwrap();
    Client { home, core }
}

/// Alice and Bob, each holding the other's contact card (handed over out of
/// band, before any sync: the cards carry no node hint). Returns their
/// contact entries for each other: (Bob in Alice's, Alice in Bob's).
fn strangers() -> (Client, Client, Fingerprint, Fingerprint) {
    let mut alice = client("alice", 1);
    let mut bob = client("bob", 2);
    let card_a = alice.core.contact_card("Alice").unwrap();
    let card_b = bob.core.contact_card("Bob").unwrap();
    let rng = &mut rand::rng();
    let fa = bob
        .core
        .add_contact(&card_a, Some("alice"), now(), rng)
        .unwrap();
    let fb = alice
        .core
        .add_contact(&card_b, Some("bob"), now(), rng)
        .unwrap();
    (alice, bob, fb, fa)
}

/// `strangers` who already exchanged a first message and its reply
/// directly (receipts included): both hold a session, nothing waits.
fn acquainted() -> (Client, Client, Fingerprint, Fingerprint) {
    let (mut alice, mut bob, fb, fa) = strangers();
    let rng = &mut rand::rng();
    let t = now();
    for p in alice.core.send_text(&fb, "hello", t, rng).unwrap() {
        let ReceiveOutcome::Message { ack, .. } =
            bob.core.receive(&p.encode(), "test", t, rng).unwrap()
        else {
            panic!("message expected");
        };
        alice.core.receive(&ack.encode(), "test", t, rng).unwrap();
    }
    for p in bob.core.send_text(&fa, "hi", t, rng).unwrap() {
        let ReceiveOutcome::Message { ack, .. } =
            alice.core.receive(&p.encode(), "test", t, rng).unwrap()
        else {
            panic!("message expected");
        };
        bob.core.receive(&ack.encode(), "test", t, rng).unwrap();
    }
    // Each one's first packet got the other's rescue certificate (spec
    // §7.2): handed over too, with its receipt.
    hand_over_certificate(&mut bob.core, &mut alice.core, t, rng);
    hand_over_certificate(&mut alice.core, &mut bob.core, t, rng);
    (alice, bob, fb, fa)
}

/// Hands `from`'s queued rescue certificate (its only queued message) to
/// `to`, and `to`'s receipt for it back to `from`: afterwards `from` has no
/// message left in its send queue.
fn hand_over_certificate(from: &mut Core, to: &mut Core, t: u64, rng: &mut impl rand::CryptoRng) {
    let queued = |c: &mut Core, kind: Kind| -> Vec<Vec<u8>> {
        c.pending_outbox(t)
            .unwrap()
            .into_iter()
            .filter(|b| Packet::decode(b).is_ok_and(|p| p.kind == kind))
            .collect()
    };
    let certs = queued(from, Kind::Message);
    assert_eq!(certs.len(), 1, "one rescue certificate queued");
    let acks_before: HashSet<Vec<u8>> = queued(to, Kind::Ack).into_iter().collect();
    to.receive(&certs[0], "test", t, rng).unwrap();
    let receipts: Vec<Vec<u8>> = queued(to, Kind::Ack)
        .into_iter()
        .filter(|b| !acks_before.contains(b))
        .collect();
    assert_eq!(receipts.len(), 1, "one receipt for the certificate");
    from.receive(&receipts[0], "test", t, rng).unwrap();
    assert!(queued(from, Kind::Message).is_empty());
}

/// What a client is bootstrapped on: one node, added by hand.
fn seed(node: &TestNode) -> (NodeId, SocketAddr) {
    (node.id, node.addr)
}

fn options(seed: (NodeId, SocketAddr)) -> SyncOptions {
    SyncOptions {
        deadline: SYNC_DEADLINE,
        manual_nodes: vec![seed],
        builtin: Vec::new(),
        allow_private: true,
        ..SyncOptions::default()
    }
}

/// A sync of `c` with every node down: it ends early, as network down,
/// although it is given the production deadline.
async fn down_sync(c: &mut Client, boot: (NodeId, SocketAddr)) -> SyncReport {
    let opts = SyncOptions {
        deadline: barking_net::sync::SYNC_DEADLINE,
        ..options(boot)
    };
    let start = tokio::time::Instant::now();
    let r = sync(&mut c.core, &QuicDialer, opts).await;
    let took = start.elapsed();
    assert!(took < DOWN_ENDS_WITHIN, "took {took:?}");
    assert!(!r.network_up && !r.maintenance_done, "{r:?}");
    assert!(!r.polled_all_sessions, "{r:?}");
    r
}

/// One sync of `c`, bootstrapped (if needed) on `seed` only.
async fn sync_on(c: &mut Client, boot: (NodeId, SocketAddr)) -> SyncReport {
    let report = sync(&mut c.core, &QuicDialer, options(boot)).await;
    assert_eq!(report.error, None);
    report
}

/// Syncs `c` until its view holds every node of the network with its
/// record: deposits and fetches then go to the true responsibles.
async fn warm_up(c: &mut Client, boot: (NodeId, SocketAddr)) {
    for _ in 0..3 {
        sync_on(c, boot).await;
        let st = state(c);
        if st
            .view
            .entries()
            .filter(|(_, e)| e.record.is_some())
            .count()
            == NODES
        {
            return;
        }
    }
    panic!("the view did not fill up");
}

/// Texts of the messages a sync received.
fn texts(report: &SyncReport) -> Vec<String> {
    report
        .received
        .iter()
        .filter_map(|o| match o {
            ReceiveOutcome::Message { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn state(c: &mut Client) -> NetState {
    NetState::load(&mut c.core, now(), true).unwrap()
}

/// Mailboxes of the messages waiting in the send queue.
fn outbox_mailboxes(c: &mut Client) -> Vec<MailboxId> {
    c.core
        .pending_outbox(now())
        .unwrap()
        .iter()
        .filter_map(|b| Packet::decode(b).ok())
        .filter(|p| p.kind == Kind::Message)
        .map(|p| p.mailbox)
        .collect()
}

/// Node indices sorted by distance to `mailbox`'s key: the first two are
/// its responsibles for a client on 127.0.0.1.
fn closest(mailbox: &MailboxId) -> Vec<usize> {
    let target = mailbox_key(mailbox);
    let mut order: Vec<usize> = (0..NODES).collect();
    order.sort_by_key(|&n| distance(&id_of(&key(n)).0, &target));
    order
}

/// Raises `id`'s score in `c`'s view with `Found` events (as loss audits
/// would) until it ranks first among `others` for deposits and fetches
/// (`id` is the closer node: it ranks first on a tie).
fn pin_best(c: &mut Client, id: NodeId, others: &[NodeId]) {
    let mut st = state(c);
    let score = |st: &NetState, id: &NodeId| st.view.get(id).map_or(0.0, |e| e.score.value());
    let best_other = others.iter().map(|o| score(&st, o)).fold(0.0f32, f32::max);
    while score(&st, &id) < best_other {
        st.view.apply_score(&id, ScoreEvent::Found, now(), true);
    }
    st.save(&mut c.core).unwrap();
}

/// Raises `id`'s score in `c`'s view (or, at the top, lowers `other`'s)
/// until it is strictly above `other`'s, so that `id` ranks first
/// whatever their distance order.
fn pin_above(c: &mut Client, id: NodeId, other: NodeId) {
    let mut st = state(c);
    let score = |st: &NetState, id: &NodeId| st.view.get(id).map_or(0.0, |e| e.score.value());
    for _ in 0..1_000 {
        if score(&st, &id) > score(&st, &other) {
            st.save(&mut c.core).unwrap();
            return;
        }
        if score(&st, &id) < 1.0 {
            st.view.apply_score(&id, ScoreEvent::Found, now(), true);
        } else {
            st.view
                .apply_score(&other, ScoreEvent::Failure, now(), true);
        }
    }
    panic!("the score of {id:?} could not be raised above {other:?}'s");
}

/// Every node, stopped together (databases kept).
async fn halt_all(nodes: Vec<TestNode>) -> Vec<StoppedNode> {
    let tasks: Vec<_> = nodes.into_iter().map(|n| tokio::spawn(n.halt())).collect();
    let mut out = Vec::new();
    for t in tasks {
        out.push(t.await.unwrap());
    }
    out
}

/// Every node started again, with `delay` before each response.
async fn restart_all(stopped: Vec<StoppedNode>, delay: Option<Duration>) -> Vec<TestNode> {
    let mut out = Vec::new();
    for mut s in stopped {
        s.spec.response_delay = delay;
        out.push(s.restart().await);
    }
    out
}

/// Every node started again, its responses sent at `rate` bytes per second.
async fn restart_paced(stopped: Vec<StoppedNode>, rate: u64) -> Vec<TestNode> {
    let mut out = Vec::new();
    for mut s in stopped {
        s.spec.send_rate = Some(rate);
        out.push(s.restart().await);
    }
    out
}

async fn stop_all(nodes: Vec<TestNode>) {
    barking_node::testing::stop_all(nodes).await;
}

/// Alice bootstrapped on node `a` only, Bob on node `b` only; Alice's first
/// message goes through Bob's introduction mailbox, his reply through
/// their session. Returns both clients once each received the other's
/// message.
async fn exchange_from_single_seeds(nodes: &[TestNode], a: usize, b: usize) -> (Client, Client) {
    let (mut alice, mut bob, fb, fa) = strangers();
    let rng = &mut rand::rng();
    alice
        .core
        .send_text(&fb, "hello from alice", now(), rng)
        .unwrap();
    let mut bob_got = Vec::new();
    for _ in 0..4 {
        let r = sync_on(&mut alice, seed(&nodes[a])).await;
        assert!(r.network_up);
        bob_got.extend(texts(&sync_on(&mut bob, seed(&nodes[b])).await));
        if !bob_got.is_empty() {
            break;
        }
    }
    assert_eq!(bob_got, ["hello from alice"]);

    bob.core
        .send_text(&fa, "hello from bob", now(), rng)
        .unwrap();
    let mut alice_got = Vec::new();
    for _ in 0..4 {
        sync_on(&mut bob, seed(&nodes[b])).await;
        alice_got.extend(texts(&sync_on(&mut alice, seed(&nodes[a])).await));
        if !alice_got.is_empty() {
            break;
        }
    }
    assert_eq!(alice_got, ["hello from bob"]);
    (alice, bob)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_clients_discover_from_different_single_seeds() {
    let _clock = clock_kept().await;
    capture_logs();
    let nodes = network(0..NODES, |_| {
        barking_node::config::DEFAULT_REPLICATION_BYTES_PER_HOUR
    })
    .await;
    let (mut alice, mut bob) = exchange_from_single_seeds(&nodes, 0, 5).await;
    for (name, c) in [("alice", &mut alice), ("bob", &mut bob)] {
        let st = state(c);
        let known: HashSet<NodeId> = st.view.entries().map(|(id, _)| *id).collect();
        assert!(known.len() >= 6, "{name} knows only {} nodes", known.len());
    }
    stop_all(nodes).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn swallowing_node_is_avoided_and_message_still_arrives() {
    let _clock = clock_kept().await;
    capture_logs();
    let (mut alice, mut bob, fb, _) = acquainted();
    let rng = &mut rand::rng();
    let sent = ["one", "two", "three"];
    for text in sent {
        alice.core.send_text(&fb, text, now(), rng).unwrap();
    }
    // All three in one session mailbox: its closest node swallows deposits.
    let mailboxes = outbox_mailboxes(&mut alice);
    assert_eq!(mailboxes.len(), 3);
    let mailbox = mailboxes[0];
    assert!(mailboxes.iter().all(|m| *m == mailbox));
    let order = closest(&mailbox);
    let (swallower, honest) = (order[0], order[1]);
    let swallower_id = id_of(&key(swallower));
    let honest_id = id_of(&key(honest));
    let mut nodes = network_with(0..NODES, |spec| {
        spec.swallow_deposits = spec.n == swallower;
    })
    .await;
    // Both clients start on a node that is neither responsible.
    let boot = seed(&nodes[order[2]]);

    // Bootstrap with no proof-of-work budget: the messages wait.
    let mut opts = options(boot);
    opts.pow_budget = 0;
    let r = sync(&mut alice.core, &QuicDialer, opts).await;
    assert!(r.network_up && r.first_copies == 0, "{r:?}");
    let st = state(&mut alice);
    for id in [swallower_id, honest_id] {
        assert!(st.view.get(&id).is_some_and(|e| e.record.is_some()));
    }

    // The swallowing node is the best responsible and the other one is
    // unreachable: the first copies all go to the swallowing node, and no
    // copy lands anywhere else.
    let stopped = nodes.remove(honest).halt().await;
    pin_best(&mut alice, swallower_id, &[honest_id]);
    let r = sync_on(&mut alice, boot).await;
    assert_eq!((r.first_copies, r.extra_copies), (3, 0), "{r:?}");
    assert!(r.avoided.is_empty());
    let st = state(&mut alice);
    for bytes in message_packets(&mut alice) {
        assert_eq!(st.ledger.holders(&content_hash(&bytes)), [swallower_id]);
    }
    nodes.insert(honest, stopped.restart().await);

    // The next fetch from it audits the mailbox: three losses, the node is
    // avoided, and the messages are deposited again elsewhere right away:
    // on the other responsible and, the avoided node leaving room among
    // the closest, on the next one (three client copies at most).
    pin_best(&mut alice, swallower_id, &[honest_id]);
    let r = sync_on(&mut alice, boot).await;
    assert_eq!(r.avoided, [short_id(&swallower_id)], "{r:?}");
    assert_eq!((r.first_copies, r.extra_copies), (0, 6), "{r:?}");
    let st = state(&mut alice);
    let entry = st.view.get(&swallower_id).unwrap();
    // An avoidance only starts when a loss leaves the score under
    // `AVOID_BELOW` (0.2); requests answered later in the same sync may
    // raise it a little since.
    assert!(entry.avoided(now()), "{entry:?}");
    assert!(entry.score.value() < START_SCORE, "{entry:?}");
    let log = alice.core.transparency_log(1000).unwrap();
    assert!(log.iter().any(|(_, e)| matches!(
        e,
        TransparencyEvent::NodeAvoided { node, reason: AvoidReason::MessageLost }
            if *node == short_id(&swallower_id)
    )));
    let next_id = id_of(&key(order[2]));
    for bytes in message_packets(&mut alice) {
        let mut holders = st.ledger.holders(&content_hash(&bytes));
        holders.sort_unstable_by_key(|n| n.0);
        let mut want = vec![honest_id, next_id];
        want.sort_unstable_by_key(|n| n.0);
        assert_eq!(holders, want);
    }

    // Bob, with no help: whichever responsible he prefers, the cross-check
    // reads the other one.
    let mut got = Vec::new();
    for _ in 0..4 {
        got.extend(texts(&sync_on(&mut bob, boot).await));
        if got.len() >= sent.len() {
            break;
        }
    }
    got.sort();
    let mut want: Vec<String> = sent.iter().map(|s| s.to_string()).collect();
    want.sort();
    assert_eq!(got, want);
    stop_all(nodes).await;
}

/// Messages (not receipts) waiting in `c`'s send queue.
fn message_packets(c: &mut Client) -> Vec<Vec<u8>> {
    c.core
        .pending_outbox(now())
        .unwrap()
        .into_iter()
        .filter(|b| Packet::decode(b).is_ok_and(|p| p.kind == Kind::Message))
        .collect()
}

/// Fetch positions of `c`.
fn positions(c: &mut Client) -> HashMap<(NodeId, MailboxId), u64> {
    state(c).positions
}

fn scores(c: &mut Client) -> HashMap<NodeId, f32> {
    state(c)
        .view
        .entries()
        .map(|(id, e)| (*id, e.score.value()))
        .collect()
}

/// No position of `before` went missing or back.
fn assert_positions_kept(
    before: &HashMap<(NodeId, MailboxId), u64>,
    after: &HashMap<(NodeId, MailboxId), u64>,
    when: &str,
) {
    for (k, v) in before {
        let now = after.get(k).copied();
        assert!(now.is_some_and(|n| n >= *v), "{when}: {v} -> {now:?}");
    }
}

/// Incoming messages of `c` from `from`, in order.
fn inbox(c: &Client, from: &Fingerprint) -> Vec<String> {
    c.core
        .messages_with(from, now())
        .unwrap()
        .into_iter()
        .filter(|m| m.direction == barking_core::store::Direction::In)
        .map(|m| m.body)
        .collect()
}

/// Messages per batch of `cut_mid_sync_resumes`: 70 large (tier L, 16 KiB)
/// packets fill more than a 1 MiB fetch page.
const BATCH: usize = 70;

/// `BATCH` large messages tagged `tag`.
fn batch(tag: &str) -> Vec<String> {
    (0..BATCH)
        .map(|i| format!("{tag} {i:03} {}", "x".repeat(3_000)))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cut_mid_sync_resumes() {
    let _timing = TIMING.lock().await;
    let _clock = clock_kept().await;
    capture_logs();
    let (mut alice, mut bob, fb, fa) = acquainted();
    let rng = &mut rand::rng();
    let nodes = network(0..NODES, |_| {
        barking_node::config::DEFAULT_REPLICATION_BYTES_PER_HOUR
    })
    .await;
    let (sa, sb) = (seed(&nodes[1]), seed(&nodes[6]));

    warm_up(&mut alice, sa).await;
    warm_up(&mut bob, sb).await;

    // A first batch, fetched by Bob: more than one page (1 MiB) of large
    // messages in one mailbox, so that a position is recorded.
    let first = batch("first");
    for t in &first {
        alice.core.send_text(&fb, t, now(), rng).unwrap();
    }
    let r = sync_on(&mut alice, sa).await;
    assert_eq!(r.first_copies, BATCH, "{r:?}");
    let mut got = Vec::new();
    for _ in 0..3 {
        let r = sync_on(&mut bob, sb).await;
        got.extend(texts(&r));
        if got.len() == first.len() {
            break;
        }
    }
    assert_eq!(got.len(), first.len());
    let before = positions(&mut bob);
    assert!(before.values().any(|&p| p > 0), "{before:?}");

    // A second batch waits on the nodes.
    let second = batch("second");
    for t in &second {
        alice.core.send_text(&fb, t, now(), rng).unwrap();
    }
    let r = sync_on(&mut alice, sa).await;
    assert_eq!(r.first_copies, BATCH, "{r:?}");
    let bob_seed = sb;

    // Every response now waits `DELAY`, and every node stops while Bob's
    // fetch of the second batch is under way: a full page (1 MiB) waiting
    // on a node is the first one; it reaches Bob `DELAY` later, the next
    // one `DELAY` after that. The nodes stop in between. A fetch reserves
    // about 1 MiB before it reads anything, even an empty one, but only
    // briefly: the full page is the reservation still held 50 ms later.
    const DELAY: Duration = Duration::from_millis(400);
    let nodes = restart_all(halt_all(nodes).await, Some(DELAY)).await;
    let stats: Vec<_> = nodes.iter().map(|n| Arc::clone(&n.stats)).collect();
    let opts = options(bob_seed);
    let cut = async {
        let give_up = tokio::time::Instant::now() + SYNC_DEADLINE;
        let full = |s: &Arc<barking_node::server::ServerStats>| s.response_bytes.now() > 512 << 10;
        loop {
            if tokio::time::Instant::now() >= give_up {
                break;
            }
            let before: Vec<bool> = stats.iter().map(full).collect();
            tokio::time::sleep(Duration::from_millis(50)).await;
            if stats.iter().zip(&before).any(|(s, b)| *b && full(s)) {
                break;
            }
        }
        // Seen 50 to 100 ms into the first page's wait: stop halfway between
        // its delivery and the next page's.
        tokio::time::sleep(DELAY * 5 / 4).await;
        halt_all(nodes).await
    };
    let (r, stopped) = tokio::join!(sync(&mut bob.core, &QuicDialer, opts), cut);
    let after_cut = positions(&mut bob);
    assert_positions_kept(&before, &after_cut, "cut sync");
    // The page taken before the cut was kept: the fetch resumes past it.
    assert!(r.items_received > 0 && !r.polled_all_sessions, "{r:?}");
    assert!(
        after_cut
            .iter()
            .any(|(k, v)| before.get(k).is_some_and(|b| v > b)),
        "{before:?} -> {after_cut:?}"
    );

    // Network down: no node answers, no score goes down, nothing moves back.
    let scores_before = scores(&mut bob);
    down_sync(&mut bob, bob_seed).await;
    for (id, s) in scores(&mut bob) {
        let was = scores_before.get(&id).copied().unwrap_or(s);
        assert!(s >= was, "score lowered while the network was down");
    }
    let after_down = positions(&mut bob);
    assert_positions_kept(&after_cut, &after_down, "down sync");

    // Back up: the rest arrives, nothing lost, nothing twice.
    let nodes = restart_all(stopped, None).await;
    for _ in 0..3 {
        sync_on(&mut bob, sb).await;
        if inbox(&bob, &fa).len() > first.len() + second.len() {
            break;
        }
    }
    assert_positions_kept(&after_down, &positions(&mut bob), "resumed sync");
    let mut want = vec!["hello".to_string()];
    want.extend(first.iter().chain(&second).cloned());
    let mut got = inbox(&bob, &fa);
    got.sort();
    want.sort();
    assert_eq!(got, want);
    stop_all(nodes).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_network_puts_first_copy_before_maintenance() {
    let _timing = TIMING.lock().await;
    let _clock = clock_kept().await;
    capture_logs();
    let (mut alice, _bob, fb, _) = acquainted();
    let rng = &mut rand::rng();
    let nodes = network(0..NODES, |_| {
        barking_node::config::DEFAULT_REPLICATION_BYTES_PER_HOUR
    })
    .await;
    // Bootstrap and view maintenance at full speed.
    let r = sync_on(&mut alice, seed(&nodes[3])).await;
    assert!(r.network_up && r.maintenance_done);

    // Every response now waits `DELAY`; the message deposits get
    // `BUDGET * DELAY`, the sync `INTRO_RESERVE` more for its introductions
    // (`barking_net::sync::INTRO_RESERVE`).
    // Worst case before the last first copy: a connection to each of the 8
    // nodes (8 delays), a session group on each (8), a cross-check on each
    // (8), the first copies (60): 84. The 30 delays left (12 s) pay for the
    // real work of a slow machine, about 140 ms per exchange.
    // Best case before maintenance: one group (2), its cross-check (1), the
    // first copies (60), the extra copies (60), one introduction fetch (1):
    // 124, when the sync stops at 119 (114 and `INTRO_RESERVE`).
    const DELAY: Duration = Duration::from_millis(400);
    const MESSAGES: usize = 60;
    const BUDGET: u32 = 114;
    let nodes = restart_all(halt_all(nodes).await, Some(DELAY)).await;
    for i in 0..MESSAGES {
        alice
            .core
            .send_text(&fb, &format!("slow {i}"), now(), rng)
            .unwrap();
    }
    let mut opts = options(seed(&nodes[3]));
    opts.deadline = DELAY * BUDGET + barking_net::sync::INTRO_RESERVE;
    let r = sync(&mut alice.core, &QuicDialer, opts).await;
    assert!(r.network_up, "{r:?}");
    assert!(r.polled_all_sessions, "{r:?}");
    assert_eq!(r.first_copies, MESSAGES, "{r:?}");
    assert!(!r.maintenance_done, "{r:?}");
    stop_all(nodes).await;
}

/// Lowercase hex and base32 forms of `id`.
fn forms(id: &[u8]) -> [String; 2] {
    [
        data_encoding::HEXLOWER.encode(id),
        data_encoding::BASE32_NOPAD.encode(id).to_ascii_lowercase(),
    ]
}

/// Neither an address nor a mailbox (raw, hex or base32) in `text`/`bytes`.
fn assert_clean(what: &str, bytes: &[u8], mailboxes: &[MailboxId], addrs: &[String]) {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    for a in addrs {
        assert!(!text.contains(a.as_str()), "{what} contains an address");
    }
    for m in mailboxes {
        for f in forms(&m.0) {
            assert!(!text.contains(f.as_str()), "{what} contains a mailbox");
        }
        assert!(
            !bytes.windows(16).any(|w| w == m.0),
            "{what} contains a raw mailbox"
        );
    }
}

fn files_under(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_ip_or_mailbox_in_logs_or_plaintext_state() {
    let _clock = clock_kept().await;
    let logs = capture_logs();
    tracing::info!(target: "barking_net", "log capture probe");
    let nodes = network(0..NODES, |_| {
        barking_node::config::DEFAULT_REPLICATION_BYTES_PER_HOUR
    })
    .await;
    let (mut alice, mut bob) = exchange_from_single_seeds(&nodes, 2, 7).await;
    let (sa, sb) = (seed(&nodes[2]), seed(&nodes[7]));
    warm_up(&mut alice, sa).await;
    let t = now();
    let mut mailboxes = Vec::new();
    for c in [&mut alice, &mut bob] {
        mailboxes.extend(c.core.watched_mailboxes(t).unwrap());
        mailboxes.extend(outbox_mailboxes(c));
    }
    let mut addrs: Vec<String> = vec!["127.0.0.1".into(), "7f000001".into()];
    addrs.extend(nodes.iter().map(|n| n.addr.to_string()));

    // Failures while other nodes answer: both responsibles of one of
    // Alice's session mailboxes are down.
    let m = alice.core.watched_mailbox_groups(t).unwrap().sessions[0];
    let dead: Vec<NodeId> = closest(&m)[..2].iter().map(|&n| id_of(&key(n))).collect();
    let (gone, alive): (Vec<TestNode>, Vec<TestNode>) =
        nodes.into_iter().partition(|n| dead.contains(&n.id));
    let _gone = halt_all(gone).await;
    let before = scores(&mut alice);
    let r = sync_on(&mut alice, sa).await;
    assert!(r.network_up, "{r:?}");
    let after = scores(&mut alice);
    assert!(
        dead.iter().any(|id| after.get(id) < before.get(id)),
        "no failure counted: {before:?} -> {after:?}"
    );

    // Then every node down: both clients end early, as network down.
    let _stopped = halt_all(alive).await;
    let (ra, rb) = tokio::join!(down_sync(&mut alice, sa), down_sync(&mut bob, sb));
    assert!(ra.avoided.is_empty() && rb.avoided.is_empty());

    let logs = logs.lock().unwrap().clone();
    assert!(
        String::from_utf8_lossy(&logs).contains("log capture probe"),
        "logs not captured"
    );
    assert_clean("client logs", &logs, &mailboxes, &addrs);
    for c in [&alice, &bob] {
        for f in files_under(c.home.path()) {
            let bytes = std::fs::read(&f).unwrap();
            assert_clean(&f.display().to_string(), &bytes, &mailboxes, &addrs);
        }
    }
}

/// Messages per mailbox of `slow_link_backlog_and_intro_progress`: large
/// (16 KiB) packets, about 200 KiB in all.
const SLOW_BATCH: usize = 12;
/// Throughput of the nodes' responses in that test.
const SLOW_RATE: u64 = 32 * 1024;
/// Deadline of each of Bob's syncs there: a single page holding the whole
/// backlog of a mailbox (about 6 s at `SLOW_RATE`) would never fit.
const SLOW_SYNC: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_link_backlog_and_intro_progress() {
    let _timing = TIMING.lock().await;
    let _clock = clock_kept().await;
    capture_logs();
    let (mut alice, mut bob, fb, fa) = acquainted();
    // Carol writes to Bob for the first time: his introduction mailbox.
    let mut carol = client("carol", 3);
    let rng = &mut rand::rng();
    let card_b = bob.core.contact_card("Bob").unwrap();
    let card_c = carol.core.contact_card("Carol").unwrap();
    let fc = bob
        .core
        .add_contact(&card_c, Some("carol"), now(), rng)
        .unwrap();
    let fbc = carol
        .core
        .add_contact(&card_b, Some("bob"), now(), rng)
        .unwrap();
    let nodes = network(0..NODES, |_| {
        barking_node::config::DEFAULT_REPLICATION_BYTES_PER_HOUR
    })
    .await;
    let boot = seed(&nodes[4]);
    for c in [&mut alice, &mut bob, &mut carol] {
        warm_up(c, boot).await;
    }
    let from_alice = batch("session");
    let from_carol = batch("intro");
    for t in &from_alice[..SLOW_BATCH] {
        alice.core.send_text(&fb, t, now(), rng).unwrap();
    }
    for t in &from_carol[..SLOW_BATCH] {
        carol.core.send_text(&fbc, t, now(), rng).unwrap();
    }
    for c in [&mut alice, &mut carol] {
        let r = sync_on(c, boot).await;
        assert_eq!(r.first_copies, SLOW_BATCH, "{r:?}");
    }

    // A slow link from now on: every response at `SLOW_RATE`.
    let nodes = restart_paced(halt_all(nodes).await, SLOW_RATE).await;
    let mut syncs = 0;
    let mut empty = 0;
    while inbox(&bob, &fa).len() < 1 + SLOW_BATCH || inbox(&bob, &fc).len() < SLOW_BATCH {
        syncs += 1;
        assert!(syncs <= 8, "backlog stuck: {} syncs", syncs - 1);
        let opts = SyncOptions {
            deadline: SLOW_SYNC,
            ..options(boot)
        };
        let r = sync(&mut bob.core, &QuicDialer, opts).await;
        // Every sync takes its share of the backlog. On a loaded machine the
        // first one after the restart can spend its whole deadline
        // reconnecting at `SLOW_RATE`: one empty sync is tolerated, not two.
        if r.items_received == 0 {
            empty += 1;
            assert!(empty <= 1, "sync {syncs}, second empty sync: {r:?}");
        }
    }
    assert!(
        syncs > 1,
        "the backlog fitted in one sync: the link is not slow"
    );
    // The page size each link reached is kept for the next syncs.
    assert!(!state(&mut bob).page_bytes.is_empty());
    eprintln!("slow link: backlog fetched in {syncs} syncs");
    let mut got = inbox(&bob, &fa);
    got.extend(inbox(&bob, &fc));
    got.sort();
    let mut want = vec!["hello".to_string()];
    want.extend(from_alice[..SLOW_BATCH].iter().cloned());
    want.extend(from_carol[..SLOW_BATCH].iter().cloned());
    want.sort();
    assert_eq!(got, want);
    stop_all(nodes).await;
}

// --- Wake-ups ---

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subscribed_device_gets_a_wake_for_a_new_message() {
    let _timing = TIMING.lock().await;
    let _clock = clock_kept().await;
    capture_logs();
    const SEAL_KEY_ID: u8 = 1;
    const APNS_TOKEN: [u8; 32] = [0xB0; 32];
    let relay = FakeRelay::start().await;
    // The fake relay listens on 127.0.0.1: the nodes are allowed to reach it.
    let nodes = network_with(0..NODES, |spec| spec.wake_allow_private = true).await;
    let boot = seed(&nodes[0]);
    let (mut alice, mut bob, fb, _) = acquainted();
    warm_up(&mut alice, boot).await;
    warm_up(&mut bob, boot).await;

    // Bob's device subscribes for wake-ups. Nodes refuse a literal private
    // address for the relay: it is named, and resolves to 127.0.0.1.
    let seal_secret = [0x5E; 32];
    let mut relay_ref = relay.relay_ref();
    relay_ref.host = "localhost".to_string();
    let cfg = PushConfig {
        relay: relay_ref,
        seal_public: Box::new(*SealKey::from_secret(&seal_secret).public()),
        seal_key_id: SEAL_KEY_ID,
        apns_token: APNS_TOKEN.to_vec(),
        env: ApnsEnv::Sandbox,
    };
    let r = sync(
        &mut bob.core,
        &QuicDialer,
        SyncOptions {
            push: Some(cfg),
            ..options(boot)
        },
    )
    .await;
    assert_eq!(r.error, None);
    assert!(r.subscribed > 0, "{r:?}");
    assert!(relay.received().is_empty());

    // Alice writes, and her sync deposits the message (short deadline: the
    // deposits come early, maintenance is cut).
    alice
        .core
        .send_text(&fb, "wake up", now(), &mut rand::rng())
        .unwrap();
    let t0 = tokio::time::Instant::now();
    let r = sync(
        &mut alice.core,
        &QuicDialer,
        SyncOptions {
            deadline: Duration::from_secs(4),
            ..options(boot)
        },
    )
    .await;
    assert!(r.first_copies >= 1, "{r:?}");
    // The deposit happened after `t0`: the wake reached the relay less
    // than 5 s after it.
    while relay.received().is_empty() {
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "no wake-up 5 s after the deposit"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    eprintln!(
        "wake-up {:?} after the start of the sender's sync",
        t0.elapsed()
    );
    let token = open(
        &[(SEAL_KEY_ID, SealKey::from_secret(&seal_secret))],
        &relay.received()[0],
    )
    .expect("a token sealed for the device's key");
    assert_eq!(token.apns_token, APNS_TOKEN.to_vec());
    assert_eq!(token.env, ApnsEnv::Sandbox);
    relay.stop();
    stop_all(nodes).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deposit_and_fetch_record_route() {
    let _clock = clock_kept().await;
    capture_logs();
    let nodes = network(0..1, |_| {
        barking_node::config::DEFAULT_REPLICATION_BYTES_PER_HOUR
    })
    .await;
    let node = short_id(&nodes[0].id);
    let (mut alice, mut bob, fb, fa) = strangers();
    alice
        .core
        .send_text(&fb, "route", now(), &mut rand::rng())
        .unwrap();
    let mut got = Vec::new();
    for _ in 0..4 {
        sync_on(&mut alice, seed(&nodes[0])).await;
        got.extend(texts(&sync_on(&mut bob, seed(&nodes[0])).await));
        if !got.is_empty() {
            break;
        }
    }
    assert_eq!(got, ["route"]);

    let sent = alice.core.messages_with(&fb, now()).unwrap()[0].id;
    let route = alice.core.message_route(sent).unwrap();
    assert!(
        route
            .iter()
            .any(|e| e.step == RouteStep::Deposited && e.node.as_deref() == Some(node.as_str())),
        "{route:?}"
    );
    let received = bob.core.messages_with(&fa, now()).unwrap()[0].id;
    let route = bob.core.message_route(received).unwrap();
    assert!(
        route
            .iter()
            .any(|e| e.step == RouteStep::Fetched && e.node.as_deref() == Some(node.as_str())),
        "{route:?}"
    );
    // Fetched (recorded at the end of the sync) comes before Opened.
    let fetched = route.iter().position(|e| e.step == RouteStep::Fetched);
    let opened = route.iter().position(|e| e.step == RouteStep::Opened);
    assert!(opened.is_some() && fetched < opened, "{route:?}");
    stop_all(nodes).await;
}

// --- Delivery verdict (spec §15.5) ---

/// The right to move the nodes' clock, no other test running nodes
/// meanwhile (`CLOCK`); puts it back on the system clock when dropped.
struct ClockMove(#[allow(dead_code)] tokio::sync::RwLockWriteGuard<'static, ()>);

impl ClockMove {
    async fn take() -> ClockMove {
        ClockMove(CLOCK.write().await)
    }
}

impl Drop for ClockMove {
    fn drop(&mut self) {
        set_clock_offset(0);
    }
}

/// Moves the nodes' clock to `at` (Unix seconds, ahead of now), lets
/// their purge run, and returns the offset for the clients' syncs.
async fn nodes_at(at: u64) -> u64 {
    let offset = at.saturating_sub(now());
    set_clock_offset(offset);
    // The purge runs every `TICK` (test nodes).
    tokio::time::sleep(TICK * 5).await;
    offset
}

/// One sync of `c` with its clock `offset` seconds ahead.
async fn sync_later(c: &mut Client, boot: (NodeId, SocketAddr), offset: u64) -> SyncReport {
    let opts = SyncOptions {
        now: Some(now() + offset),
        ..options(boot)
    };
    let report = sync(&mut c.core, &QuicDialer, opts).await;
    assert_eq!(report.error, None);
    report
}

fn status_of(c: &Client, contact: &Fingerprint, body: &str) -> MessageStatus {
    c.core
        .messages_with(contact, now())
        .unwrap()
        .into_iter()
        .find(|m| m.body == body)
        .unwrap()
        .status
}

/// Alice writes `body` to Bob and her sync deposits it; returns the
/// message's expiry.
async fn deposit_one(
    alice: &mut Client,
    fb: &Fingerprint,
    body: &str,
    boot: (NodeId, SocketAddr),
) -> u64 {
    let sent = alice
        .core
        .send_text(fb, body, now(), &mut rand::rng())
        .unwrap();
    let r = sync_on(alice, boot).await;
    assert!(r.first_copies >= 1, "{r:?}");
    assert_eq!(status_of(alice, fb, body), MessageStatus::OnNetwork);
    u64::from(sent[0].expires_at)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sender_sees_not_delivered_after_relay_purge() {
    let _timing = TIMING.lock().await;
    capture_logs();
    let _clock = ClockMove::take().await;
    let nodes = network_with(0..NODES, |spec| spec.purge_interval = Some(TICK)).await;
    let boot = seed(&nodes[0]);
    let (mut alice, _bob, fb, _) = acquainted();
    warm_up(&mut alice, boot).await;
    let expiry = deposit_one(&mut alice, &fb, "lost", boot).await;

    // Bob stays offline; the relays purge the message at its expiry, and
    // the verdict comes once the replication slack passed.
    let offset = nodes_at(expiry + REPLICATION_SLACK_SECS + 60).await;
    let r = sync_later(&mut alice, boot, offset).await;
    assert_eq!(status_of(&alice, &fb, "lost"), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet (it
    // comes when they give up, spec pièces jointes partie A).
    assert!(r.failed.is_empty(), "{r:?}");
    stop_all(nodes).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ack_just_before_expiry_is_received() {
    let _timing = TIMING.lock().await;
    capture_logs();
    let _clock = ClockMove::take().await;
    let nodes = network_with(0..NODES, |spec| spec.purge_interval = Some(TICK)).await;
    let boot = seed(&nodes[0]);
    let (mut alice, mut bob, fb, fa) = acquainted();
    warm_up(&mut alice, boot).await;
    warm_up(&mut bob, boot).await;
    let expiry = deposit_one(&mut alice, &fb, "just in time", boot).await;

    // Bob comes back a minute before the expiry, and acknowledges.
    let offset = nodes_at(expiry - 60).await;
    let r = sync_later(&mut bob, boot, offset).await;
    assert_eq!(texts(&r), ["just in time"], "{r:?}");
    assert!(r.acks_deposited >= 1, "{r:?}");
    assert!(inbox(&bob, &fa).contains(&"just in time".to_string()));

    // Alice syncs only after the expiry: the ack is still there.
    let offset = nodes_at(expiry + 60).await;
    let r = sync_later(&mut alice, boot, offset).await;
    assert_eq!(
        status_of(&alice, &fb, "just in time"),
        MessageStatus::Received
    );
    assert!(r.failed.is_empty(), "{r:?}");
    stop_all(nodes).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ack_on_a_holder_other_than_the_senders_best_is_never_not_delivered() {
    let _timing = TIMING.lock().await;
    capture_logs();
    let _clock = ClockMove::take().await;
    // No replication: a receipt stays on the one node it was deposited on,
    // as in production until the hourly pass copies it.
    let nodes = network_with(0..NODES, |spec| {
        spec.purge_interval = Some(TICK);
        if let Some(d) = &mut spec.dht {
            d.replication_bytes_per_hour = 0;
        }
    })
    .await;
    let boot = seed(&nodes[0]);
    let (mut alice, mut bob, fb, fa) = acquainted();
    warm_up(&mut alice, boot).await;
    warm_up(&mut bob, boot).await;
    let expiry = deposit_one(&mut alice, &fb, "late ack", boot).await;
    let bytes = message_packets(&mut alice)
        .into_iter()
        .find(|b| u64::from(Packet::decode(b).unwrap().expires_at) == expiry)
        .unwrap();
    let mut holders = state(&mut alice).ledger.holders(&content_hash(&bytes));
    assert_eq!(holders.len(), 2, "{holders:?}");
    holders.sort_unstable_by_key(|n| n.0);
    let (bobs, alices) = (holders[0], holders[1]);
    // Bob deposits his receipt on one holder; Alice ranks the other first.
    pin_above(&mut bob, bobs, alices);
    pin_above(&mut alice, alices, bobs);
    let stored = |id: NodeId| nodes.iter().find(|n| n.id == id).unwrap().stored_packets();
    let before = (stored(bobs), stored(alices));

    // Bob comes back a minute before the expiry, and acknowledges.
    let offset = nodes_at(expiry - 60).await;
    let r = sync_later(&mut bob, boot, offset).await;
    assert_eq!(texts(&r), ["late ack"], "{r:?}");
    assert!(r.acks_deposited >= 1, "{r:?}");
    assert!(inbox(&bob, &fa).contains(&"late ack".to_string()));
    // A node drops a message once it takes its receipt: the receipt is on
    // Bob's node, and not on Alice's best, which still has the message.
    assert!(stored(bobs) < before.0, "the receipt is on Bob's node");
    assert_eq!(stored(alices), before.1, "and not on Alice's best");

    // Alice syncs past the expiry and the replication slack: her best
    // holder answers empty, the other one still has the receipt.
    let offset = nodes_at(expiry + REPLICATION_SLACK_SECS + 60).await;
    let r = sync_later(&mut alice, boot, offset).await;
    assert_eq!(status_of(&alice, &fb, "late ack"), MessageStatus::Received);
    assert!(r.failed.is_empty(), "{r:?}");
    stop_all(nodes).await;
}

// --- Key rotation (spec PQ §5.6) ---

/// Alice rotates her keys; her `BundleUpdate` reaches Bob's phone after its
/// random delay and is passed on to his tablet, which holds no session with
/// her; once her old generation is destroyed (and its bundle too old to
/// write to), the tablet still opens a session with her, to the new bundle.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn end_to_end_rotation() {
    use barking_core::core::MAX_BUNDLE_UPDATE_DELAY_SECS;
    use barking_core::handshake::ring::{KEEP_RETIRED_SECS, ROTATE_AFTER_SECS};

    let _timing = TIMING.lock().await;
    capture_logs();
    let _clock = ClockMove::take().await;
    let nodes = network_with(0..NODES, |spec| spec.purge_interval = Some(TICK)).await;
    let boot = seed(&nodes[0]);
    let (mut alice, mut bob, _fb, fa) = acquainted();
    let rng = &mut rand::rng();
    let t0 = now();
    // Bob links a tablet: it learns Alice's card from the link, no session.
    let offer = bob.core.link_offer(t0, rng).unwrap();
    let home = tempfile::tempdir().unwrap();
    let (mut core, req) = Core::begin_link(
        &home.path().join("core.db"),
        &[3; 32],
        &offer,
        "bob-tablet",
        t0,
        rng,
    )
    .unwrap();
    let linked = bob.core.link_device(&req, false, t0, rng).unwrap();
    core.finish_link(&linked.bundle, None, t0).unwrap();
    let mut tablet = Client { home, core };
    warm_up(&mut alice, boot).await;
    warm_up(&mut bob, boot).await;
    warm_up(&mut tablet, boot).await;
    // Alice gets Bob's card with the tablet.
    sync_on(&mut bob, boot).await;
    sync_on(&mut alice, boot).await;

    // A week later, Alice comes to the front: a rotation.
    let t1 = t0 + ROTATE_AFTER_SECS + 60;
    nodes_at(t1).await;
    let out = alice.core.maintain_prekeys(t1, rng).unwrap();
    assert!(out.rotated, "{out:?}");

    // Past the longest delay, her update leaves; Bob's phone takes it in
    // and passes it on to the tablet.
    let t2 = t1 + MAX_BUNDLE_UPDATE_DELAY_SECS + 60;
    let offset = nodes_at(t2).await;
    let out = alice.core.maintain_prekeys(now() + offset, rng).unwrap();
    assert!(!out.rotated, "{out:?}");
    sync_later(&mut alice, boot, offset).await;
    let r = sync_later(&mut bob, boot, offset).await;
    assert!(
        r.received
            .iter()
            .any(|o| matches!(o, ReceiveOutcome::Ignored)),
        "{:?}",
        r.received
    );
    sync_later(&mut bob, boot, offset).await;
    let r = sync_later(&mut tablet, boot, offset).await;
    assert!(!r.received.is_empty(), "{r:?}");

    // Thirty days after the rotation Alice destroys generation 0; the
    // tablet's first message goes to generation 1.
    let t3 = t1 + KEEP_RETIRED_SECS;
    let offset = nodes_at(t3).await;
    let out = alice.core.maintain_prekeys(now() + offset, rng).unwrap();
    assert!(out.destroyed >= 1, "{out:?}");
    tablet
        .core
        .send_text(&fa, "from the tablet", now() + offset, rng)
        .unwrap();
    sync_later(&mut tablet, boot, offset).await;
    let mut got = Vec::new();
    for _ in 0..3 {
        got.extend(texts(&sync_later(&mut alice, boot, offset).await));
        if !got.is_empty() {
            break;
        }
    }
    assert_eq!(got, ["from the tablet"]);
    stop_all(nodes).await;
}

// --- Attachments (spec partie B; plan, Task 14) ---
//
// Every node sits on 127.0.0.1, one address block: a client keeps at most
// `MAX_PER_PREFIX` (2) of them per placement, so each attachment goes to
// two holders here (enough to seal: `MIN_HOLDERS`).

use barking_core::CoreError;
use barking_core::attachment::NetKind;
use barking_core::core::{AttachmentInput, AttachmentPhase, AttachmentView};
use barking_core::media::{HolderNode, MediaKind};
use barking_net::discover::Dialer;
use barking_net::{TransferOptions, TransferReport, TransferSink, View, run_transfers};

/// Nodes of the attachment tests.
const ATTACHMENT_NODES: usize = 5;
/// Longest transfer run of these tests.
const TRANSFER_DEADLINE: Duration = Duration::from_secs(600);

/// Records what a run reports in a core behind a lock, as the app does.
/// A chunk the core refuses for a row gone (`Malformed`) cancels its job.
struct CoreSink<'a> {
    core: Mutex<&'a mut Core>,
    cancelled: Mutex<HashSet<i64>>,
    /// Chunks recorded as stored.
    stored: std::sync::atomic::AtomicUsize,
}

impl<'a> CoreSink<'a> {
    fn new(core: &'a mut Core) -> CoreSink<'a> {
        CoreSink {
            core: Mutex::new(core),
            cancelled: Mutex::new(HashSet::new()),
            stored: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl TransferSink for CoreSink<'_> {
    fn chunk_stored(&self, attachment: i64, node: HolderNode, index: u16, expires_at: u64) {
        let r = self.core.lock().unwrap().record_chunk_stored(
            attachment,
            node,
            index,
            expires_at,
            now(),
        );
        match r {
            Err(CoreError::Malformed(_)) => {
                self.cancelled.lock().unwrap().insert(attachment);
            }
            r => r.unwrap(),
        }
        self.stored
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn holder_failed(&self, attachment: i64, node: [u8; 32]) {
        self.core
            .lock()
            .unwrap()
            .drop_holder(attachment, node)
            .unwrap();
    }

    fn chunk_downloaded(&self, attachment: i64, index: u16) {
        self.core
            .lock()
            .unwrap()
            .record_chunk_downloaded(attachment, index, now(), &mut rand::rng())
            .unwrap();
    }

    fn download_failed(&self, attachment: i64, expired: bool) {
        self.core
            .lock()
            .unwrap()
            .record_download_failed(attachment, expired, now())
            .unwrap();
    }

    fn erased(&self, attachment: i64, nodes: Vec<[u8; 32]>) {
        self.core
            .lock()
            .unwrap()
            .record_erased(attachment, &nodes, now())
            .unwrap();
    }

    /// The progress within a chunk is the app's to show: nothing to record.
    fn partial(&self, _attachment: i64, _index: u16, _node: [u8; 32], _bytes: u64) {}

    fn cancelled(&self, attachment: i64) -> bool {
        self.cancelled.lock().unwrap().contains(&attachment)
    }
}

/// A view holding the signed record of each of `nodes`.
async fn view_of(nodes: &[TestNode]) -> View {
    let mut view = View::new(true);
    for n in nodes {
        let record = QuicDialer.ping(n.id, &[n.addr]).await.unwrap();
        assert!(record.attachments, "the test nodes store chunks");
        view.insert(record, now());
    }
    view
}

/// The transfers `c` has to run on Wi-Fi, run within `deadline`.
async fn transfer(c: &mut Client, view: &View, deadline: Duration) -> TransferReport {
    let jobs = c.core.next_transfers(now(), NetKind::Wifi).unwrap();
    let sink = CoreSink::new(&mut c.core);
    let opts = TransferOptions {
        deadline,
        allow_private: true,
        now: None,
    };
    run_transfers(view, jobs, &QuicDialer, &sink, opts).await
}

/// Hands every message packet of `from`'s send queue not handed yet
/// (`handed`) to `to`, as the nodes would.
fn hand(from: &mut Client, to: &mut Client, handed: &mut HashSet<Vec<u8>>) {
    let rng = &mut rand::rng();
    for p in message_packets(from) {
        if handed.insert(p.clone()) {
            to.core.receive(&p, "test", now(), rng).unwrap();
        }
    }
}

/// A prepared file of `len` bytes, its content drawn from `seed`.
fn prepared(dir: &Path, name: &str, len: usize, seed: u8) -> (std::path::PathBuf, Vec<u8>) {
    let bytes: Vec<u8> = (0..len)
        .map(|i| (i as u64 * 31 + u64::from(seed)) as u8 ^ (i >> 12) as u8)
        .collect();
    let path = dir.join(name);
    std::fs::write(&path, &bytes).unwrap();
    (path, bytes)
}

fn item(path: std::path::PathBuf, kind: MediaKind, len: usize) -> AttachmentInput {
    let (mime, duration_ms, waveform, file_name, blurhash) = match kind {
        MediaKind::Photo => ("image/jpeg", None, None, None, Some("LEHV6nWB2yk8".into())),
        MediaKind::Video => (
            "video/mp4",
            Some(12_500),
            None,
            None,
            Some("LKO2?U%2Tw=w".into()),
        ),
        MediaKind::Voice => ("audio/mp4", Some(4_200), Some([0x3C; 32]), None, None),
        _ => (
            "application/pdf",
            None,
            None,
            Some("relevé.pdf".into()),
            None,
        ),
    };
    AttachmentInput {
        path,
        kind,
        mime: mime.into(),
        width: if matches!(kind, MediaKind::Photo | MediaKind::Video) {
            640
        } else {
            0
        },
        height: if matches!(kind, MediaKind::Photo | MediaKind::Video) {
            480
        } else {
            0
        },
        duration_ms,
        waveform,
        file_name,
        blurhash,
        original_bytes: len as u64,
        stripped: 0,
    }
}

/// Alice and Bob acquainted, each with an attachment directory, the test
/// nodes, and Alice's view of them.
async fn attachment_parties() -> (
    Client,
    Client,
    Fingerprint,
    Fingerprint,
    Vec<TestNode>,
    View,
) {
    capture_logs();
    let nodes = network(0..ATTACHMENT_NODES, |_| {
        barking_node::config::DEFAULT_REPLICATION_BYTES_PER_HOUR
    })
    .await;
    let view = view_of(&nodes).await;
    let (mut alice, mut bob, fb, fa) = acquainted();
    let dir = alice.home.path().join("attachments");
    alice.core.set_attachments_dir(dir);
    let dir = bob.home.path().join("attachments");
    bob.core.set_attachments_dir(dir);
    (alice, bob, fb, fa, nodes, view)
}

/// Alice sends `items` to Bob, uploads them and seals the message; Bob
/// receives it and downloads what he may on Wi-Fi. Returns Bob's message
/// row and the packets handed so far.
async fn send_and_fetch(
    alice: &mut Client,
    bob: &mut Client,
    (fb, fa): (&Fingerprint, &Fingerprint),
    view: &View,
    items: Vec<AttachmentInput>,
) -> (i64, HashSet<Vec<u8>>) {
    let rng = &mut rand::rng();
    let count = items.len() as u32;
    alice
        .core
        .send_attachments(&[*fb], items, "caption", None, None, now(), rng)
        .unwrap();
    let up = transfer(alice, view, TRANSFER_DEADLINE).await;
    assert_eq!(up.uploaded, count, "{up:?}");
    assert_eq!(up.failed, 0, "{up:?}");
    assert_eq!(alice.core.seal_ready_attachments(now(), rng).unwrap(), 1);
    let mut handed = HashSet::new();
    hand(alice, bob, &mut handed);
    let down = transfer(bob, &View::new(true), TRANSFER_DEADLINE).await;
    assert_eq!(down.downloaded, count, "{down:?}");
    let row = bob
        .core
        .messages_with(fa, now())
        .unwrap()
        .into_iter()
        .rfind(|m| m.direction == barking_core::store::Direction::In)
        .unwrap()
        .id;
    (row, handed)
}

fn views(c: &Client, row: i64) -> Vec<AttachmentView> {
    c.core.attachment_views(row, now(), NetKind::Wifi).unwrap()
}

/// Nodes that hold chunks of these tests, by `chunk_puts`.
fn holders(nodes: &[TestNode]) -> Vec<&TestNode> {
    nodes.iter().filter(|n| n.chunk_puts() > 0).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attachment_photo_round_trip() {
    let _clock = clock_kept().await;
    let (mut alice, mut bob, fb, fa, nodes, view) = attachment_parties().await;
    let src = tempfile::tempdir().unwrap();
    let (path, bytes) = prepared(src.path(), "photo.jpg", 300_000, 1);
    let (row, _) = send_and_fetch(
        &mut alice,
        &mut bob,
        (&fb, &fa),
        &view,
        vec![item(path, MediaKind::Photo, bytes.len())],
    )
    .await;
    let got = views(&bob, row);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].phase, AttachmentPhase::Ready);
    assert_eq!(got[0].kind, Some(MediaKind::Photo));
    assert_eq!(got[0].blurhash.as_deref(), Some("LEHV6nWB2yk8"));
    assert!(std::fs::read(got[0].path.as_ref().unwrap()).unwrap() == bytes);
    // One chunk, on two holders (one address block).
    let held = holders(&nodes);
    assert_eq!(held.len(), 2);
    for n in &held {
        assert_eq!((n.chunk_puts(), n.stored_chunks()), (1, 1));
    }
    // Nothing logged where the chunks sit.
    let logs = String::from_utf8_lossy(&capture_logs().lock().unwrap()).into_owned();
    for n in &nodes {
        assert!(
            !logs.contains(&n.addr.to_string()),
            "an address in the logs"
        );
    }
    stop_all(nodes).await;
}

/// Spec: "photo, album, vidéo, vocal". Ten items of every kind; each one's
/// bytes and metadata come through.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attachment_album_of_ten() {
    let _clock = clock_kept().await;
    let (mut alice, mut bob, fb, fa, nodes, view) = attachment_parties().await;
    let src = tempfile::tempdir().unwrap();
    let kinds = [
        MediaKind::Photo,
        MediaKind::Photo,
        MediaKind::Video,
        MediaKind::Photo,
        MediaKind::Voice,
        MediaKind::Photo,
        MediaKind::File,
        MediaKind::Photo,
        MediaKind::Photo,
        MediaKind::Photo,
    ];
    let mut sent = Vec::new();
    let mut items = Vec::new();
    for (i, kind) in kinds.iter().enumerate() {
        let len = 20_000 + i * 7_000;
        let (path, bytes) = prepared(src.path(), &format!("item{i}"), len, i as u8);
        items.push(item(path, *kind, len));
        sent.push(bytes);
    }
    let expected: Vec<AttachmentInput> = kinds
        .iter()
        .enumerate()
        .map(|(i, k)| item(Default::default(), *k, 20_000 + i * 7_000))
        .collect();
    let (row, _) = send_and_fetch(&mut alice, &mut bob, (&fb, &fa), &view, items).await;
    let got = views(&bob, row);
    assert_eq!(got.len(), 10);
    for (i, (v, want)) in got.iter().zip(&expected).enumerate() {
        assert_eq!(usize::from(v.index), i);
        assert_eq!(v.phase, AttachmentPhase::Ready, "{i}");
        assert_eq!(v.kind, Some(want.kind), "{i}");
        assert_eq!(v.mime, want.mime, "{i}");
        assert_eq!((v.width, v.height), (want.width, want.height), "{i}");
        assert_eq!(v.duration_ms, want.duration_ms, "{i}");
        assert_eq!(v.waveform, want.waveform, "{i}");
        assert_eq!(v.file_name, want.file_name, "{i}");
        assert_eq!(v.blurhash, want.blurhash, "{i}");
        assert_eq!(v.size, sent[i].len() as u64, "{i}");
        assert!(
            std::fs::read(v.path.as_ref().unwrap()).unwrap() == sent[i],
            "{i}"
        );
    }
    assert!(
        got.iter()
            .any(|v| v.kind == Some(MediaKind::Video) && v.duration_ms.is_some())
    );
    assert!(
        got.iter()
            .any(|v| v.kind == Some(MediaKind::Voice) && v.waveform.is_some())
    );
    stop_all(nodes).await;
}

/// Review Focus 1 on the network: a run cut after the first chunk, then a
/// second run, sends each chunk once to each holder.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attachment_resume_after_cut() {
    let _timing = TIMING.lock().await;
    let _clock = clock_kept().await;
    capture_logs();
    // 1 MiB/s per node: a full chunk takes about four seconds.
    let nodes = network_with(0..ATTACHMENT_NODES, |spec| spec.chunk_rate = Some(1 << 20)).await;
    let view = view_of(&nodes).await;
    let (mut alice, _bob, fb, _fa) = acquainted();
    alice
        .core
        .set_attachments_dir(alice.home.path().join("attachments"));
    let src = tempfile::tempdir().unwrap();
    let (path, bytes) = prepared(src.path(), "photo.jpg", 9 << 20, 3);
    let rng = &mut rand::rng();
    alice
        .core
        .send_attachments(
            &[fb],
            vec![item(path, MediaKind::Photo, bytes.len())],
            "",
            None,
            None,
            now(),
            rng,
        )
        .unwrap();
    // The run is cut (dropped, as at its deadline) once chunk 0 is
    // recorded on both holders: seconds before either takes chunk 1.
    let jobs = alice.core.next_transfers(now(), NetKind::Wifi).unwrap();
    {
        let sink = CoreSink::new(&mut alice.core);
        let opts = TransferOptions {
            deadline: TRANSFER_DEADLINE,
            allow_private: true,
            now: None,
        };
        let first_chunk = async {
            while sink.stored.load(std::sync::atomic::Ordering::SeqCst) < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            r = run_transfers(&view, jobs, &QuicDialer, &sink, opts) => panic!("not cut: {r:?}"),
            () = first_chunk => {}
        }
    }
    let held = holders(&nodes);
    assert_eq!(held.len(), 2);
    for n in &held {
        assert_eq!(n.chunk_puts(), 1, "chunk 0 only, before the cut");
    }
    let second = transfer(&mut alice, &view, TRANSFER_DEADLINE).await;
    assert_eq!(second.uploaded, 1, "{second:?}");
    for n in holders(&nodes) {
        assert_eq!(n.chunk_puts(), 3, "each chunk once");
        assert_eq!(n.stored_chunks(), 3);
    }
    assert_eq!(alice.core.seal_ready_attachments(now(), rng).unwrap(), 1);
    stop_all(nodes).await;
}

/// Bob downloads and confirms; Alice's erasure then empties every holder.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attachment_erased_after_confirmations() {
    let _clock = clock_kept().await;
    let (mut alice, mut bob, fb, fa, nodes, view) = attachment_parties().await;
    let src = tempfile::tempdir().unwrap();
    let (path, bytes) = prepared(src.path(), "voice.m4a", 50_000, 4);
    let (_, mut handed) = send_and_fetch(
        &mut alice,
        &mut bob,
        (&fb, &fa),
        &view,
        vec![item(path, MediaKind::Voice, bytes.len())],
    )
    .await;
    assert_eq!(holders(&nodes).len(), 2);
    assert!(nodes.iter().map(TestNode::stored_chunks).sum::<u64>() > 0);
    // Bob's confirmation reaches Alice.
    hand(&mut bob, &mut alice, &mut handed);
    let erase = transfer(&mut alice, &view, TRANSFER_DEADLINE).await;
    assert_eq!(erase.erased, 1, "{erase:?}");
    for n in &nodes {
        assert_eq!(n.stored_chunks(), 0);
    }
    // Erased once: nothing left to run.
    assert!(
        alice
            .core
            .next_transfers(now(), NetKind::Wifi)
            .unwrap()
            .is_empty()
    );
    stop_all(nodes).await;
}

/// The largest file (200 MiB, 50 chunks) comes through whole (slow
/// profile, as the whole binary).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attachment_200_mib() {
    let _timing = TIMING.lock().await;
    let _clock = clock_kept().await;
    let (mut alice, mut bob, fb, fa, nodes, view) = attachment_parties().await;
    let src = tempfile::tempdir().unwrap();
    let size = barking_core::attachment::MAX_ATTACHMENT_BYTES as usize;
    let (path, bytes) = prepared(src.path(), "film.mp4", size, 5);
    let hash = blake3::hash(&bytes);
    drop(bytes);
    let (row, _) = send_and_fetch(
        &mut alice,
        &mut bob,
        (&fb, &fa),
        &view,
        vec![item(path, MediaKind::Video, size)],
    )
    .await;
    for n in holders(&nodes) {
        assert_eq!(n.chunk_puts(), 50);
    }
    let got = views(&bob, row);
    let file = std::fs::read(got[0].path.as_ref().unwrap()).unwrap();
    assert_eq!(file.len(), size);
    assert_eq!(blake3::hash(&file), hash);
    stop_all(nodes).await;
}

// --- Signed relay lists ---

/// Over real connections: the relays of protocol 10 give their list, those
/// of protocol 9 are passed over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_list_comes_from_the_relays_that_have_one() {
    let _clock = clock_kept().await;
    capture_logs();
    let signer = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let nodes = network_with(0..NODES, |spec| {
        spec.relay_list_keys = vec![signer.verifying_key()];
        if spec.n % 2 == 1 {
            spec.version = 9;
        }
    })
    .await;
    let relay = barking_proto::relay_list::RelayEntry {
        id: nodes[0].id,
        addr: SocketAddr::from(([93, 184, 216, 34], 4433)),
    };
    let t = now();
    let bytes = barking_proto::relay_list::sign(&signer, 7, t - 60, t + 86_400, &[relay]);
    for n in &nodes {
        assert_eq!(n.relay_lists.accept(&bytes, t), Ok(true));
    }
    let mut alice = client("alice", 1);
    let opts = SyncOptions {
        signer_keys: vec![signer.verifying_key()],
        ..options(seed(&nodes[0]))
    };
    let r = sync(&mut alice.core, &QuicDialer, opts).await;
    assert_eq!(r.error, None);
    let store = barking_net::relay_lists::ListStore::load(&alice.core).unwrap();
    let lists = store.valid(t);
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].bytes, bytes);
    assert!(!store.relays_due(now()));
    stop_all(nodes).await;
}

/// The site of the rescue tests: gives its list to every request.
struct Site(Vec<u8>);

impl barking_net::list_fetch::ListTransport for Site {
    async fn get(&self, _: &url::Url) -> Result<Vec<u8>, barking_net::list_fetch::ListFetchError> {
        Ok(self.0.clone())
    }
}

/// A rescue of `c`, which gets the list of `nodes` from the site. The relays
/// that answered.
async fn rescue_through(c: &mut Client, nodes: &[TestNode]) -> HashSet<NodeId> {
    use barking_net::rescue::{self, RescueOutcome};
    use barking_proto::relay_list::{RelayEntry, sign};

    let t = now();
    let signer = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let relays: Vec<RelayEntry> = nodes
        .iter()
        .map(|n| RelayEntry {
            id: n.id,
            addr: n.addr,
        })
        .collect();
    let site = Site(sign(&signer, 1, t - 60, t + 86_400, &relays));
    let keys = [signer.verifying_key()];
    let signers = [barking_net::list_fetch::SignerUrls {
        id: barking_proto::bulletin::key_id(&keys[0]),
        urls: vec![url::Url::parse("https://site.test/list.json").unwrap()],
    }];
    let input = rescue::prepare(&mut c.core, t, false, true).unwrap();
    let out = rescue::run(
        input.expect("a rescue is due"),
        &QuicDialer,
        &site,
        &signers,
        &keys,
        rescue::RESCUE_DEADLINE,
        std::future::pending(),
    )
    .await;
    let proven = out.proven();
    let outcome = rescue::apply(&mut c.core, out, now()).unwrap();
    assert!(
        matches!(outcome, RescueOutcome::Reached { relays } if relays >= 3),
        "{outcome:?}"
    );
    proven
}

/// Every relay Bob knows is silent: his sync reaches nobody. The rescue gets
/// the relays' list from the site, and his next sync brings the message
/// Alice left for him.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_with_dead_builtins_receives_a_message() {
    let _clock = clock_kept().await;
    capture_logs();
    let nodes = network(0..NODES, |_| 0).await;
    let (mut alice, mut bob, fb, _) = acquainted();
    sync_on(&mut alice, seed(&nodes[0])).await;
    alice
        .core
        .send_text(&fb, "still there?", now(), &mut rand::rng())
        .unwrap();
    sync_on(&mut alice, seed(&nodes[0])).await;

    // Two sockets that never answer.
    let sockets = [(); 2].map(|()| std::net::UdpSocket::bind("127.0.0.1:0").unwrap());
    let builtin = sockets
        .iter()
        .enumerate()
        .map(|(i, s)| barking_dht::BootstrapEntry {
            id: id_of(&key(NODES + i)),
            addr: s.local_addr().unwrap(),
        });
    let opts = SyncOptions {
        manual_nodes: Vec::new(),
        builtin: builtin.collect(),
        ..options(seed(&nodes[0]))
    };
    let before = sync(&mut bob.core, &QuicDialer, opts.clone()).await;
    assert!(!before.network_up, "{before:?}");

    let proven = rescue_through(&mut bob, &nodes).await;
    let opts = SyncOptions {
        after_silence: proven.into(),
        ..opts
    };
    let after = sync(&mut bob.core, &QuicDialer, opts).await;
    assert_eq!(texts(&after), ["still there?"], "{after:?}");
    stop_all(nodes).await;
}

/// Bob comes back with 6 relays he once reached, scored best and all silent.
/// His sync gives up after a few of them; the one after the rescue must turn
/// to the relays just found.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_returning_client_with_silent_relays_receives_a_message() {
    const LIVE: usize = 4;
    let _clock = clock_kept().await;
    capture_logs();
    let nodes = network(0..LIVE, |_| 0).await;
    let (mut alice, mut bob, fb, _) = acquainted();
    sync_on(&mut alice, seed(&nodes[0])).await;
    alice
        .core
        .send_text(&fb, "still there?", now(), &mut rand::rng())
        .unwrap();
    sync_on(&mut alice, seed(&nodes[0])).await;

    let mut st = state(&mut bob);
    let t = now();
    for n in LIVE..LIVE + 6 {
        // Each in its own /24, where nothing listens.
        let addr = format!("127.{n}.0.1:4433").parse().unwrap();
        let record = barking_proto::NodeRecord::sign(&key(n), Some(addr), None, t);
        let id = id_of(&key(n));
        st.view.insert(record, t);
        st.view.confirm(&id, t);
        for _ in 0..30 {
            st.view.apply_score(&id, ScoreEvent::Success, t, true);
        }
    }
    st.save(&mut bob.core).unwrap();
    let opts = SyncOptions {
        manual_nodes: Vec::new(),
        ..options(seed(&nodes[0]))
    };
    let before = sync(&mut bob.core, &QuicDialer, opts.clone()).await;
    assert!(!before.network_up, "{before:?}");
    let proven = rescue_through(&mut bob, &nodes).await;
    let opts = SyncOptions {
        after_silence: proven.into(),
        ..opts
    };
    let after = sync(&mut bob.core, &QuicDialer, opts).await;
    assert_eq!(texts(&after), ["still there?"], "{after:?}");
    stop_all(nodes).await;
}

// --- After a silent network: the app's own syncs ---

/// The app's foreground sync (`Budget.appSyncMs`).
const APP_SYNC: Duration = Duration::from_secs(8);

/// Node keys past those of `barking_node::testing`: inputs of a hash whose
/// output solves the identifier puzzle.
const MORE_KEYS: [(u8, u64); 24] = [
    (0, 310609),
    (0, 1118012),
    (0, 1859009),
    (1, 1712397),
    (1, 1745790),
    (1, 1827085),
    (2, 1861609),
    (2, 2244246),
    (2, 2351532),
    (3, 224440),
    (3, 258168),
    (3, 1285711),
    (4, 3302737),
    (4, 4041744),
    (4, 5179676),
    (5, 1308876),
    (5, 3279503),
    (5, 3943728),
    (6, 146534),
    (6, 1198382),
    (6, 2417307),
    (7, 943492),
    (7, 1397184),
    (7, 2443398),
];

fn silent_key(n: usize) -> ed25519_dalek::SigningKey {
    let own = barking_node::testing::SEEDS.len();
    if n < own {
        return key(n);
    }
    let (a, b) = MORE_KEYS[n - own];
    let input = [&[a][..], &b.to_le_bytes()].concat();
    ed25519_dalek::SigningKey::from_bytes(&blake3::derive_key("barking silent test relay", &input))
}

/// `live` relays and Alice, whose message waits for Bob there; Bob's view
/// holds `silent` relays only, all once reached and scored best.
async fn silent_network(
    live: usize,
    silent: usize,
) -> (Vec<TestNode>, Client, Client, SyncOptions) {
    let nodes = network(0..live, |_| 0).await;
    let (mut alice, mut bob, fb, _) = acquainted();
    sync_on(&mut alice, seed(&nodes[0])).await;
    alice
        .core
        .send_text(&fb, "still there?", now(), &mut rand::rng())
        .unwrap();
    sync_on(&mut alice, seed(&nodes[0])).await;
    let mut st = state(&mut bob);
    let t = now();
    for n in live..live + silent {
        let k = silent_key(n);
        // Each in its own /24, where nothing listens.
        let addr = format!("127.{n}.0.1:4433").parse().unwrap();
        let record = barking_proto::NodeRecord::sign(&k, Some(addr), None, t);
        let id = id_of(&k);
        st.view.insert(record, t);
        st.view.confirm(&id, t);
        for _ in 0..30 {
            st.view.apply_score(&id, ScoreEvent::Success, t, true);
        }
    }
    st.save(&mut bob.core).unwrap();
    let opts = SyncOptions {
        deadline: APP_SYNC,
        manual_nodes: Vec::new(),
        ..options(seed(&nodes[0]))
    };
    (nodes, alice, bob, opts)
}

/// Bob's next app sync, `proven` having just answered, brings Alice's
/// message and takes his; so do the five that follow it.
async fn back_in_touch(live: usize, silent: usize, by_hand: bool) {
    let _timing = TIMING.lock().await;
    let _clock = clock_kept().await;
    capture_logs();
    let (nodes, mut alice, mut bob, opts) = silent_network(live, silent).await;
    let (fa, fb) = (alice.core.fingerprint(), bob.core.fingerprint());
    let before = sync(&mut bob.core, &QuicDialer, opts.clone()).await;
    assert!(!before.network_up, "{before:?}");
    let proven = if by_hand {
        hand_added(&mut bob, &nodes[0]).await
    } else {
        rescue_through(&mut bob, &nodes).await
    };
    let rng = &mut rand::rng();
    bob.core.send_text(&fa, "here again", now(), rng).unwrap();
    let start = tokio::time::Instant::now();
    let opts_proven = SyncOptions {
        after_silence: proven.into(),
        ..opts.clone()
    };
    let after = sync(&mut bob.core, &QuicDialer, opts_proven).await;
    println!(
        "live {live} silent {silent} by_hand {by_hand}: first {:?}",
        start.elapsed()
    );
    assert_eq!(texts(&after), ["still there?"], "{after:?}");
    assert!(after.first_copies > 0, "{after:?}");
    let got = sync_on(&mut alice, seed(&nodes[0])).await;
    assert_eq!(texts(&got), ["here again"], "{got:?}");

    let mut after = after.after_silence;
    for round in ["one", "two", "three", "four", "five"] {
        alice.core.send_text(&fb, round, now(), rng).unwrap();
        sync_on(&mut alice, seed(&nodes[0])).await;
        bob.core.send_text(&fa, round, now(), rng).unwrap();
        let start = tokio::time::Instant::now();
        let opts = SyncOptions {
            after_silence: after,
            ..opts.clone()
        };
        let later = sync(&mut bob.core, &QuicDialer, opts).await;
        println!("{round}: {:?} up {}", start.elapsed(), later.network_up);
        assert_eq!(texts(&later), [round], "{later:?}");
        assert!(later.first_copies > 0, "{later:?}");
        let got = sync_on(&mut alice, seed(&nodes[0])).await;
        assert_eq!(texts(&got), [round], "{got:?}");
        after = later.after_silence;
    }
    stop_all(nodes).await;
}

/// `node`, added by hand by `c`, answers: what the app's check does.
async fn hand_added(c: &mut Client, node: &TestNode) -> HashSet<NodeId> {
    let mut st = state(c);
    st.view.add_manual(node.id, node.addr, now());
    let skip = HashSet::new();
    let met = barking_net::meet::meet(&QuicDialer, node.id, vec![node.addr], &skip, now(), true);
    let proven = met.await.keep(&mut st, now());
    st.save(&mut c.core).unwrap();
    proven
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seven_silent_relays_and_a_live_one_added_by_hand() {
    back_in_touch(1, 7, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn six_silent_relays_and_four_live_after_a_rescue() {
    back_in_touch(4, 6, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thirty_silent_relays_and_four_live_after_a_rescue() {
    back_in_touch(4, 30, false).await;
}
