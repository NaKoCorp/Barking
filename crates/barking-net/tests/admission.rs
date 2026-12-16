//! Admission end to end (anti-abuse plan 9.3): an in-process gate, three
//! `barking-node`s trusting a test bulletin key, and two clients driving
//! real cores through `barking_net::sync`.
//!
//! The nodes and the gate run on the system clock. "The next day" of the
//! plan is played by emptying the excluded client's reserve: its tokens
//! lapse, and the next request meets the exclusion.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_core::Core;
use barking_core::admission::{GateKey, IssueRefusal};
use barking_core::identity::Fingerprint;
use barking_core::moderation::exclusion_entry;
use barking_net::admission::{AdmissionStatus, Reserve, STATE_KEY};
use barking_net::{QuicDialer, SyncOptions, SyncReport, sync};
use barking_node::testing::{TestNode, anon, id_of, key, network_with, stop_all};
use barking_packet::bulletin as format;
use barking_proto::admission::day_of;
use barking_proto::{ErrorReason, NodeId};
use ed25519_dalek::SigningKey;
use tokio::sync::watch;

const SYNC_DEADLINE: Duration = Duration::from_secs(60);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

struct Gate {
    id: NodeId,
    addr: SocketAddr,
    issuer: Arc<barking_gate::Issuer>,
    stop: watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<()>>,
    _data: tempfile::TempDir,
}

/// A gate on 127.0.0.1 holding keys for today and tomorrow.
fn start_gate() -> Gate {
    let data = tempfile::tempdir().unwrap();
    let (seal, _) = GateKey::generate(&mut rand::rng());
    barking_gate::seeds::Seeds::create(
        &data.path().join("seeds"),
        barking_proto::admission::day_of(now()),
        &mut rand::rng(),
    )
    .unwrap();
    let issuer = Arc::new(barking_gate::Issuer::new(seal, data.path(), now(), 2).unwrap());
    let node_key = key(7);
    let endpoints = barking_gate::server::bind(&["127.0.0.1:0".into()], &node_key).unwrap();
    let addr = endpoints[0].local_addr().unwrap();
    let id = id_of(&node_key);
    let (stop, rx) = watch::channel(false);
    let task = Some(tokio::spawn(barking_gate::server::serve(
        endpoints,
        id,
        Arc::clone(&issuer),
        rx,
    )));
    Gate {
        id,
        addr,
        issuer,
        stop,
        task,
        _data: data,
    }
}

/// A bulletin signed by `by`, issued at `issued_at`, excluding `excluded`,
/// with the gate's section (`open` as given).
fn bulletin(
    by: &SigningKey,
    issued_at: u64,
    excluded: &[Fingerprint],
    gate: &Gate,
    open: bool,
) -> Vec<u8> {
    let b64 = data_encoding::BASE64URL_NOPAD;
    let mut ids: Vec<[u8; 32]> = excluded.iter().map(exclusion_entry).collect();
    ids.sort_unstable();
    let exclusions: Vec<_> = ids
        .iter()
        .map(|id| serde_json::json!({"id": data_encoding::HEXLOWER.encode(id), "since": "2026-12-13"}))
        .collect();
    let keys: Vec<_> = gate
        .issuer
        .public_keys()
        .into_iter()
        .map(|k| serde_json::json!({"day": k.day, "n": b64.encode(&k.n)}))
        .collect();
    let admission = serde_json::json!({
        "open": open,
        "gates": [{
            "id": gate.id.to_string(), "host": "gate.test", "port": gate.addr.port(),
            "seal": b64.encode(gate.issuer.seal_public()),
        }],
        "keys": keys,
    });
    let payload = serde_json::json!({
        "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 24 * 3600,
        "exclusions": exclusions, "stats": {}, "retired_keys": [], "admission": admission
    });
    format::sign_file(&serde_json::to_vec(&payload).unwrap(), &[by])
}

fn publish(nodes: &[TestNode], bytes: &[u8]) {
    for n in nodes {
        assert!(n.moderation.accept(bytes, now()).unwrap(), "bulletin kept");
    }
}

struct Client {
    _home: tempfile::TempDir,
    core: Core,
}

fn client(name: &str, seed: u8, bulletin_key: &SigningKey) -> Client {
    let home = tempfile::tempdir().unwrap();
    let (mut core, _) = Core::create(
        &home.path().join("core.db"),
        &[seed; 32],
        name,
        now(),
        &mut rand::rng(),
    )
    .unwrap();
    core.set_bulletin_keys(vec![bulletin_key.verifying_key()]);
    Client { _home: home, core }
}

async fn sync_on(c: &mut Client, boot: &TestNode) -> SyncReport {
    sync_at(c, boot, None).await
}

/// A sync of `c` whose clock reads `at` (the nodes keep theirs).
async fn sync_at(c: &mut Client, boot: &TestNode, at: Option<u64>) -> SyncReport {
    let opts = SyncOptions {
        now: at,
        deadline: SYNC_DEADLINE,
        manual_nodes: vec![(boot.id, boot.addr)],
        builtin: Vec::new(),
        allow_private: true,
        ..SyncOptions::default()
    };
    let report = sync(&mut c.core, &QuicDialer, opts).await;
    assert_eq!(report.error, None);
    report
}

fn reserve(c: &Client) -> Reserve {
    Reserve::decode(c.core.transport_state(STATE_KEY).unwrap().as_deref())
}

fn received(c: &Client, from: &Fingerprint) -> Vec<String> {
    c.core
        .messages_with(from, now())
        .unwrap()
        .into_iter()
        .filter(|m| m.direction == barking_core::store::Direction::In)
        .map(|m| m.body)
        .collect()
}

/// Syncs `c` until `text` from `from` arrives.
async fn wait_for(c: &mut Client, boot: &TestNode, from: &Fingerprint, text: &str) {
    for _ in 0..6 {
        if received(c, from).iter().any(|t| t == text) {
            return;
        }
        sync_on(c, boot).await;
    }
    panic!("{text:?} not received: {:?}", received(c, from));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn admitted_delivers_excluded_is_refused_open_lets_everyone_through() {
    let signer = format::generate(&mut rand::rng());
    let mut gate = start_gate();
    let vk = signer.verifying_key();
    let gate_addr = gate.addr;
    let nodes = network_with(0..3, |spec| {
        spec.bulletin_keys = Some(vec![vk]);
        spec.gate_addr = Some(gate_addr);
    })
    .await;
    let t0 = now();
    publish(&nodes, &bulletin(&signer, t0, &[], &gate, false));

    let mut alice = client("alice", 1, &signer);
    let mut bob = client("bob", 2, &signer);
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

    // First syncs: the view, then the bulletin (last stage), from the nodes,
    // and the first batch right after it, in the same sync.
    let today = day_of(now());
    let r = sync_on(&mut alice, &nodes[0]).await;
    assert!(alice.core.bulletin_admission().unwrap().is_some());
    assert_eq!(
        r.admission,
        Some(AdmissionStatus::Issued { day: today }),
        "the first sync asks once the bulletin lists the gate: {r:?}"
    );
    // Its cost, as the phone's bench records it: 128 blinded messages up,
    // 128 signatures down, the local work within the whole.
    let cost = r.admission_cost.expect("the request went out");
    let batch = (barking_proto::admission::BATCH * 256) as u64;
    assert!(cost.up_bytes > batch && cost.down_bytes > batch, "{cost:?}");
    assert!(cost.compute_ms <= cost.wall_ms, "{cost:?}");
    sync_on(&mut bob, &nodes[1]).await;

    // 8.3: a gate the bulletin does not list is refused by the node.
    let mut s = anon(&nodes[0]).await;
    assert_eq!(
        s.issue(NodeId([9; 32]), b"sealed").await.unwrap(),
        Err(ErrorReason::UnknownGate)
    );

    // An admitted client delivers: a batch through a node, one token per
    // packet, the same proof on every node that takes it.
    alice.core.send_text(&fb, "admitted", now(), rng).unwrap();
    let r = sync_on(&mut alice, &nodes[0]).await;
    // Today's batch is in hand; tomorrow's may come, after its random delay.
    assert!(
        r.admission.is_none() || r.admission == Some(AdmissionStatus::Issued { day: today + 1 }),
        "{r:?}"
    );
    assert_eq!(r.refused, 0, "{r:?}");
    let spent = barking_proto::admission::BATCH - reserve(&alice).count(today);
    let deposits = r.first_copies + r.extra_copies;
    assert!(spent >= 1, "a token per packet");
    assert!(deposits > spent, "copies share their packet's token: {r:?}");
    wait_for(&mut bob, &nodes[1], &fa, "admitted").await;

    // Alice excluded: the gate refuses her next batch, and once her tokens
    // lapse the nodes refuse her deposits. She has not learned the bulletin
    // (hers is less than an hour old), so her own app does not stop her.
    gate.issuer
        .set_exclusions([exclusion_entry(&alice.core.fingerprint())]);
    publish(
        &nodes,
        &bulletin(&signer, t0 + 1, &[alice.core.fingerprint()], &gate, false),
    );
    alice
        .core
        .set_transport_state(STATE_KEY, &Reserve::default().encode())
        .unwrap();
    alice
        .core
        .send_text(&fb, "after exclusion", now(), rng)
        .unwrap();
    let r = sync_on(&mut alice, &nodes[0]).await;
    assert_eq!(
        r.admission,
        Some(AdmissionStatus::Refused(IssueRefusal::Excluded)),
        "{r:?}"
    );
    assert!(r.refused > 0, "deposits without a token refused: {r:?}");
    assert_eq!(r.first_copies, 0, "{r:?}");

    // The gate stopped: the node reports it unreachable.
    gate.stop.send(true).unwrap();
    gate.task.take().unwrap().await.unwrap();
    let mut s = anon(&nodes[0]).await;
    assert_eq!(
        s.issue(gate.id, b"sealed").await.unwrap(),
        Err(ErrorReason::GateUnreachable)
    );

    // The signed opening: every deposit goes through, without a proof, at
    // the retry after the refusals (`NOT_ADMITTED_RETRY_SECS`).
    publish(&nodes, &bulletin(&signer, t0 + 2, &[], &gate, true));
    let later = now() + barking_net::plan::NOT_ADMITTED_RETRY_SECS + 1;
    let r = sync_at(&mut alice, &nodes[0], Some(later)).await;
    assert!(r.first_copies > 0, "{r:?}");
    wait_for(&mut bob, &nodes[1], &fa, "after exclusion").await;

    stop_all(nodes).await;
}

/// Open mode with a gate whose answers never come back (#164: the OVH
/// firewall dropped them): every token request ends `GateUnreachable`
/// after the node's `GATE_TIMEOUT`, and messages still go out without a
/// proof and are delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn open_mode_delivers_while_the_gate_is_unreachable() {
    let signer = format::generate(&mut rand::rng());
    let gate = start_gate();
    // The nodes reach a socket that never answers.
    let hole = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let hole_addr = hole.local_addr().unwrap();
    let vk = signer.verifying_key();
    let nodes = network_with(0..3, |spec| {
        spec.bulletin_keys = Some(vec![vk]);
        spec.gate_addr = Some(hole_addr);
    })
    .await;
    publish(&nodes, &bulletin(&signer, now(), &[], &gate, true));

    let mut alice = client("alice", 1, &signer);
    let mut bob = client("bob", 2, &signer);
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
    let r = sync_on(&mut alice, &nodes[0]).await;
    assert_eq!(r.admission, Some(AdmissionStatus::GateUnreachable), "{r:?}");
    sync_on(&mut bob, &nodes[1]).await;

    alice.core.send_text(&fb, "gate down", now(), rng).unwrap();
    let r = sync_on(&mut alice, &nodes[0]).await;
    assert_eq!(r.refused, 0, "{r:?}");
    assert!(r.first_copies > 0, "{r:?}");
    wait_for(&mut bob, &nodes[1], &fa, "gate down").await;
    drop(hole);
    stop_all(nodes).await;
}

/// A new user, no contact yet (the phone of plan 10.3): no session mailbox
/// to read, so a sync may reach its token request before any node has
/// answered. The batch still comes within the first two syncs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_without_contacts_gets_its_tokens() {
    let signer = format::generate(&mut rand::rng());
    let gate = start_gate();
    let vk = signer.verifying_key();
    let gate_addr = gate.addr;
    let nodes = network_with(0..3, |spec| {
        spec.bulletin_keys = Some(vec![vk]);
        spec.gate_addr = Some(gate_addr);
    })
    .await;
    publish(&nodes, &bulletin(&signer, now(), &[], &gate, true));

    let mut carol = client("carol", 3, &signer);
    let today = day_of(now());
    let mut seen = Vec::new();
    for _ in 0..2 {
        let r = sync_on(&mut carol, &nodes[0]).await;
        seen.push(r.admission);
        if r.admission == Some(AdmissionStatus::Issued { day: today }) {
            break;
        }
    }
    assert_eq!(
        seen.last().copied().flatten(),
        Some(AdmissionStatus::Issued { day: today }),
        "{seen:?}"
    );
    assert!(reserve(&carol).count(today) > 0);

    // The next batch is asked at the start of a sync, before any node has
    // answered (no mailbox of a contact to read): it waits for the nodes of
    // that sync rather than finding no relay. Emptied, the reserve is due
    // again; whatever the gate answers, the request reached it.
    carol
        .core
        .set_transport_state(STATE_KEY, &Reserve::default().encode())
        .unwrap();
    let r = sync_on(&mut carol, &nodes[0]).await;
    assert!(
        matches!(
            r.admission,
            Some(AdmissionStatus::Issued { .. } | AdmissionStatus::Refused(_))
        ),
        "{r:?}"
    );
    stop_all(nodes).await;
}
