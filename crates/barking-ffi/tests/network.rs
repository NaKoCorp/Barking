//! `Device` against a local test network: sync, quick sync, nodes added by hand.

mod common;

use std::sync::Arc;

use barking_core::store::{Queries, Store};
use barking_ffi::{
    BackupError, BarkingError, DefaultNode, DeliveryChange, DeliveryState, Device, Message,
    NodeOriginKind, PushSettings, Reliability, RestoreSummary, recover_device,
};
use barking_node::testing::{
    FakeRelay, TICK, id_of, key, network, network_with, set_clock_offset, stop_all,
};
use common::config;

/// The switch of the web list is on at first; the user's choice outlives the
/// app, and nothing was fetched for it.
#[test]
fn the_switch_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "phone".into())
        .unwrap()
        .device;
    assert!(d.relay_list_web().unwrap());
    d.set_relay_list_web(false).unwrap();
    drop(d);
    let d = Device::open(config(&dir, 1)).unwrap();
    assert!(!d.relay_list_web().unwrap());
    d.set_relay_list_web(true).unwrap();
    assert!(d.relay_list_web().unwrap());
    assert!(d.relay_list_usage().unwrap().is_empty());
}

/// The nodes' clock offset (`set_clock_offset`) is process-wide, and
/// `cargo test` runs the tests of this file in parallel in one process: a
/// test that moves it holds `NODE_CLOCK` for writing, every other test that
/// runs nodes holds it for reading. Without it, a deposit of another test
/// made while the clock is days ahead is refused `Expired` and never retried
/// (`sync_reports_delivery_changes` left its ack undeposited this way).
static NODE_CLOCK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

/// Alice and Bob, each holding the other's card under an alias.
fn paired_devices(da: &tempfile::TempDir, db: &tempfile::TempDir) -> (Arc<Device>, Arc<Device>) {
    let alice = Device::create(config(da, 1), "alice-phone".into())
        .unwrap()
        .device;
    let bob = Device::create(config(db, 2), "bob-phone".into())
        .unwrap()
        .device;
    alice
        .add_contact(bob.contact_card("Bob".into()).unwrap(), Some("bob".into()))
        .unwrap();
    bob.add_contact(
        alice.contact_card("Alice".into()).unwrap(),
        Some("alice".into()),
    )
    .unwrap();
    (alice, bob)
}

#[tokio::test(flavor = "multi_thread")]
async fn quick_sync_receives_message() {
    let _clock = NODE_CLOCK.read().await;
    // 3 nodes: each one is a responsible of every mailbox, so the quick sync
    // (best responsible only) finds the message without waiting for copies.
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob) = paired_devices(&da, &db);
        for d in [&alice, &bob] {
            d.add_node(id.clone(), addr.clone()).unwrap();
        }
        assert!(bob.sync(30_000).unwrap().network_up);
        alice
            .send_text("bob".into(), "salut".into(), None, None)
            .unwrap();
        assert!(alice.sync(30_000).unwrap().network_up);
        let s = bob.quick_sync(20_000).unwrap();
        assert_eq!(s.error, None);
        assert_eq!(s.new_messages.len(), 1);
        assert_eq!(s.new_messages[0].name, "alice");
        assert_eq!(s.new_messages[0].text, "salut");
        assert_eq!(s.new_messages[0].contact, alice.fingerprint().unwrap());
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// The notification extension's path (anti-abuse plan lot 3.4, spec F3
/// §7.3): a contact request whose card carries a valid stamp, checked in
/// the quick sync, is notified once; later syncs do not notify it again.
#[tokio::test(flavor = "multi_thread")]
async fn quick_sync_notifies_a_stamped_request_once() {
    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let alice = Device::create(config(&da, 1), "alice-phone".into())
            .unwrap()
            .device;
        let bob = Device::create(config(&db, 2), "bob-phone".into())
            .unwrap()
            .device;
        for d in [&alice, &bob] {
            d.add_node(id.clone(), addr.clone()).unwrap();
            assert!(d.stamp_progress().unwrap().ready);
        }
        assert!(bob.sync(30_000).unwrap().network_up);
        alice.contact_card("Alice".into()).unwrap();
        let fb = alice
            .add_contact(bob.contact_card("Bob".into()).unwrap(), Some("bob".into()))
            .unwrap();
        alice.invite(fb).unwrap();
        assert!(alice.sync(30_000).unwrap().network_up);
        let fa = alice.fingerprint().unwrap();
        let first = bob.quick_sync(20_000).unwrap();
        assert_eq!(first.error, None);
        assert_eq!(first.new_requests.len(), 1, "{first:?}");
        assert_eq!(first.new_requests[0].contact, fa);
        let again = bob.quick_sync(20_000).unwrap();
        assert!(again.new_requests.is_empty(), "{again:?}");
        let full = bob.sync(30_000).unwrap();
        assert!(full.new_requests.is_empty(), "{full:?}");
        assert_eq!(bob.requests().unwrap().len(), 1);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Anti-abuse lot 2.5 (#164), through a local node instead of the
/// simulator: Bob receives Alice's messages by sync, reports two of them
/// sealed to a moderation key made for the test, and the file opens with
/// its private half, as `barking report open` does at NakoCorp. Each frank
/// verifies against Alice's identity.
#[tokio::test(flavor = "multi_thread")]
async fn report_of_messages_received_through_a_node() {
    use barking_core::moderation::ModerationKey;
    use barking_core::report::{self, Category};
    use barking_ffi::ReportCategory;

    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob) = paired_devices(&da, &db);
        for d in [&alice, &bob] {
            d.add_node(id.clone(), addr.clone()).unwrap();
        }
        assert!(bob.sync(30_000).unwrap().network_up);
        for text in ["one", "two", "three"] {
            alice
                .send_text("bob".into(), text.into(), None, None)
                .unwrap();
        }
        assert!(alice.sync(30_000).unwrap().network_up);
        let fa = alice.fingerprint().unwrap();
        let mut list = Vec::new();
        for _ in 0..3 {
            assert_eq!(bob.sync(30_000).unwrap().error, None);
            list = bob.reportable_messages(fa.clone()).unwrap();
            if list.len() == 3 {
                break;
            }
        }
        let texts: Vec<_> = list.iter().map(|m| m.text.clone().unwrap()).collect();
        assert_eq!(texts, ["one", "two", "three"]);

        let (key, _) = ModerationKey::generate(&mut rand::rng());
        let file = bob
            .build_report(
                fa.clone(),
                vec![list[0].id, list[2].id],
                ReportCategory::Harassment,
                key.public().to_vec(),
            )
            .unwrap();
        let opened = report::open(&file.bytes, &key).unwrap();
        assert_eq!(opened.category, Category::Harassment);
        assert_eq!(opened.reporter.to_string(), bob.fingerprint().unwrap());
        assert_eq!(opened.reported_fingerprint().to_string(), fa);
        let shown: Vec<_> = opened
            .items
            .iter()
            .map(|i| {
                assert_eq!(i.verdict, Ok(()));
                i.shown.as_ref().unwrap().text.clone().unwrap()
            })
            .collect();
        assert_eq!(shown, ["one", "three"]);
        // Another key cannot open it.
        let (other, _) = ModerationKey::generate(&mut rand::rng());
        assert!(report::open(&file.bytes, &other).is_err());
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

#[test]
fn bad_node_input_is_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    assert!(matches!(
        d.add_node("XYZ".into(), "127.0.0.1:4433".into()),
        Err(BarkingError::InvalidInput { .. })
    ));
    let valid = id_of(&key(0)).to_string();
    assert!(matches!(
        d.add_node(valid, "nowhere".into()),
        Err(BarkingError::InvalidInput { .. })
    ));
}

fn push_settings(relay_id: String, port: u16) -> PushSettings {
    PushSettings {
        relay_host: "localhost".into(),
        relay_port: port,
        relay_id,
        seal_key_id: 1,
        seal_public: barking_proto::push::SealKey::from_secret(&[0x5E; 32])
            .public()
            .to_vec(),
        apns_token: vec![0xB0; 32],
        sandbox: true,
    }
}

#[test]
fn bad_push_settings_are_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    let good = push_settings(id_of(&key(0)).to_string(), 4433);
    let bad = [
        PushSettings {
            relay_id: "XYZ".into(),
            ..good.clone()
        },
        PushSettings {
            relay_port: 0,
            ..good.clone()
        },
        // A private IP literal: nodes refuse it, a name must be given.
        PushSettings {
            relay_host: "192.168.1.10".into(),
            ..good.clone()
        },
        PushSettings {
            seal_public: vec![1; 31],
            ..good.clone()
        },
        PushSettings {
            apns_token: Vec::new(),
            ..good.clone()
        },
        PushSettings {
            apns_token: vec![1; 129],
            ..good.clone()
        },
    ];
    for s in bad {
        assert!(
            matches!(
                d.set_push(Some(s.clone())),
                Err(BarkingError::InvalidInput { .. })
            ),
            "{s:?}"
        );
    }
    // The iOS 26 simulator gives 80-byte tokens.
    d.set_push(Some(PushSettings {
        apns_token: vec![0xB1; 80],
        ..good.clone()
    }))
    .unwrap();
    d.set_push(Some(PushSettings {
        apns_token: vec![0xB2; 128],
        ..good.clone()
    }))
    .unwrap();
    d.set_push(Some(good)).unwrap();
    d.set_push(None).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_settings_subscribe_wake_and_cancel() {
    let _clock = NODE_CLOCK.read().await;
    let relay = FakeRelay::start().await;
    // The fake relay listens on 127.0.0.1: the nodes are allowed to reach it.
    let nodes = network_with(0..3, |spec| spec.wake_allow_private = true).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let settings = push_settings(relay.relay_ref().id.to_string(), relay.relay_ref().port);
    let received = {
        let relay = &relay;
        move || relay.received().len()
    };
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (alice, bob) = paired_devices(&da, &db);
    for d in [&alice, &bob] {
        d.add_node(id.clone(), addr.clone()).unwrap();
    }
    let (alice2, bob2) = (alice.clone(), bob.clone());
    let s = tokio::task::spawn_blocking(move || {
        bob2.set_push(Some(settings)).unwrap();
        bob2.sync(30_000).unwrap()
    })
    .await
    .unwrap();
    assert_eq!(s.error, None);
    assert!(s.subscribed > 0, "{s:?}");
    assert_eq!(received(), 0);

    tokio::task::spawn_blocking(move || {
        alice2
            .send_text("bob".into(), "wake up".into(), None, None)
            .unwrap();
        assert!(alice2.sync(30_000).unwrap().sent >= 1);
    })
    .await
    .unwrap();
    let t0 = tokio::time::Instant::now();
    while received() == 0 {
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(10),
            "no wake-up"
        );
        tokio::time::sleep(TICK).await;
    }

    // Push off: the next sync cancels every subscription held.
    let bob2 = bob.clone();
    let s = tokio::task::spawn_blocking(move || {
        bob2.set_push(None).unwrap();
        bob2.sync(30_000).unwrap()
    })
    .await
    .unwrap();
    assert!(s.unsubscribed > 0, "{s:?}");
    drop((alice, bob));
    relay.stop();
    stop_all(nodes).await;
}

#[test]
fn quick_sync_without_nodes_reports_network_down() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    let s = d.quick_sync(2_000).unwrap();
    assert!(!s.network_up);
    assert!(s.new_messages.is_empty());
}

#[test]
fn nodes_lists_manual_node() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    let id = id_of(&key(0)).to_string();
    d.add_node(id.clone(), "127.0.0.1:4433".into()).unwrap();
    let nodes = d.nodes().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].id, id);
    assert!(nodes[0].manual && !nodes[0].from_card);
    assert_eq!(nodes[0].addr, "127.0.0.1:4433");
}

#[test]
fn key_changes_is_empty_without_change() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (alice, _bob) = paired_devices(&da, &db);
    assert!(alice.key_changes(0).unwrap().is_empty());
}

#[test]
fn key_change_is_reported() {
    let (da, db, dc) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (alice, _bob) = paired_devices(&da, &db);
    // A new key under the alias "bob": the core logs a key change.
    let other = Device::create(config(&dc, 3), "c".into()).unwrap().device;
    let new_fp = alice
        .add_contact(
            other.contact_card("Bob".into()).unwrap(),
            Some("bob".into()),
        )
        .unwrap();
    let changes = alice.key_changes(0).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].contact, new_fp);
}

// --- Delivery states over the network (spec Lot M §5.9, §15.6) ---

/// Moves every packet of the send queue in `dir` past its expiry, as if a
/// day went by on this device.
fn expire_queue(dir: &tempfile::TempDir, key_byte: u8) {
    let store = Store::open(&dir.path().join("barking.db"), &[key_byte; 32]).unwrap();
    store
        .conn()
        .execute("UPDATE outbox SET expires_at = 1", ())
        .unwrap();
}

/// Puts every message of the device in `dir` at the automatic resend cap,
/// so a sync that fails it leaves it `NotDelivered` instead of resending it.
fn cap_auto_resends(dir: &tempfile::TempDir, key_byte: u8) {
    let store = Store::open(&dir.path().join("barking.db"), &[key_byte; 32]).unwrap();
    store
        .conn()
        .execute("UPDATE messages SET auto_resends = 3", ())
        .unwrap();
}

fn message(d: &Device, contact: &str, body: &str) -> Message {
    d.messages_with(contact.to_owned())
        .unwrap()
        .into_iter()
        .find(|m| m.body == body)
        .unwrap()
}

fn state(d: &Device, contact: &str, body: &str) -> DeliveryState {
    message(d, contact, body).delivery.unwrap().state
}

/// Runs `round` (syncs) until `done`, for 60 s at most: copies and receipts
/// travel between the nodes in the background, and on a loaded CI runner
/// one round is not always enough. False on timeout.
fn sync_until(mut round: impl FnMut(), done: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        round();
        if done() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(TICK);
    }
}

fn has_message(d: &Device, contact: &str, body: &str) -> bool {
    d.messages_with(contact.to_owned())
        .unwrap()
        .iter()
        .any(|m| m.body == body)
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_reports_delivery_changes() {
    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob) = paired_devices(&da, &db);
        for d in [&alice, &bob] {
            d.add_node(id.clone(), addr.clone()).unwrap();
        }
        bob.sync(30_000).unwrap();
        alice
            .send_text("bob".into(), "hello".into(), None, None)
            .unwrap();
        let sent = message(&alice, "bob", "hello").id;
        let change = DeliveryChange {
            contact: bob.fingerprint().unwrap(),
            message_id: sent,
        };

        // The deposit: the summary names the message.
        let s = alice.sync(30_000).unwrap();
        assert!(s.delivery_changes.contains(&change), "{s:?}");
        assert!(s.failed.is_empty(), "{s:?}");
        let d = message(&alice, "bob", "hello").delivery.unwrap();
        assert_eq!(d.state, DeliveryState::OnNetwork);
        assert!(d.deposited_at.is_some());
        let detail = alice.message_delivery(sent).unwrap().unwrap();
        assert!(!detail.relays.is_empty());
        assert!(detail.devices[0].node.is_some());

        // A received message has no delivery of its own.
        assert!(
            sync_until(
                || {
                    bob.sync(30_000).unwrap();
                },
                || has_message(&bob, "alice", "hello"),
            ),
            "bob never received the message"
        );
        let received = message(&bob, "alice", "hello");
        assert!(!received.outgoing);
        assert!(received.delivery.is_none());

        // Bob's receipt makes it `Received`, noted by the sync that
        // fetched it.
        let mut noted = false;
        sync_until(
            || {
                bob.sync(30_000).unwrap();
                let s = alice.sync(30_000).unwrap();
                noted |= s.delivery_changes.contains(&change);
            },
            || state(&alice, "bob", "hello") == DeliveryState::Received,
        );
        assert_eq!(state(&alice, "bob", "hello"), DeliveryState::Received);
        assert!(noted);
        let d = message(&alice, "bob", "hello").delivery.unwrap();
        assert!(d.received_at.is_some());
        assert_eq!(d.devices_received, 1);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_and_quick_sync_report_expired_messages() {
    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob) = paired_devices(&da, &db);
        alice.add_node(id, addr).unwrap();
        let fb = bob.fingerprint().unwrap();

        alice
            .send_text("bob".into(), "lost".into(), None, None)
            .unwrap();
        expire_queue(&da, 1);
        cap_auto_resends(&da, 1);
        let s = alice.sync(30_000).unwrap();
        let lost = DeliveryChange {
            contact: fb.clone(),
            message_id: message(&alice, "bob", "lost").id,
        };
        assert_eq!(s.failed, vec![lost.clone()], "{s:?}");
        assert!(s.delivery_changes.contains(&lost), "{s:?}");

        alice
            .send_text("bob".into(), "lost too".into(), None, None)
            .unwrap();
        expire_queue(&da, 1);
        cap_auto_resends(&da, 1);
        let s = alice.quick_sync(20_000).unwrap();
        let lost_too = DeliveryChange {
            contact: fb,
            message_id: message(&alice, "bob", "lost too").id,
        };
        assert_eq!(s.failed, vec![lost_too.clone()], "{s:?}");
        assert!(s.delivery_changes.contains(&lost_too), "{s:?}");
        let d = message(&alice, "bob", "lost too").delivery.unwrap();
        assert_eq!(d.state, DeliveryState::NotDelivered);
        assert_eq!(d.deposited_at, None);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Puts the nodes' clock back on the system clock when dropped.
struct ClockReset;

impl Drop for ClockReset {
    fn drop(&mut self) {
        set_clock_offset(0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_reports_failed_after_verdict() {
    // Declared first, dropped last: the clock is reset before others run.
    let _clock = NODE_CLOCK.write().await;
    let _reset = ClockReset;
    let nodes = network_with(0..3, |spec| spec.purge_interval = Some(TICK)).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (da, alice, fb) = tokio::task::spawn_blocking(move || {
        let (alice, bob) = paired_devices(&da, &db);
        alice.add_node(id, addr).unwrap();
        alice
            .send_text("bob".into(), "lost".into(), None, None)
            .unwrap();
        alice.sync(30_000).unwrap();
        assert_eq!(state(&alice, "bob", "lost"), DeliveryState::OnNetwork);
        (da, alice, bob.fingerprint().unwrap())
    })
    .await
    .unwrap();

    // Bob stays offline; a day past its lifetime the relays purged the
    // message. Alice's packet expired three hours ago: past the
    // replication slack, within the nodes' ack grace.
    set_clock_offset(barking_core::packet::DEFAULT_TTL_SECS + 86_400);
    tokio::time::sleep(TICK * 5).await;
    tokio::task::spawn_blocking(move || {
        let store = Store::open(&da.path().join("barking.db"), &[1; 32]).unwrap();
        store
            .conn()
            .execute(
                "UPDATE outbox SET expires_at = CAST(strftime('%s', 'now') AS INTEGER) - 10800",
                (),
            )
            .unwrap();
        store
            .conn()
            .execute("UPDATE messages SET auto_resends = 3", ())
            .unwrap();
        drop(store);
        let s = alice.sync(30_000).unwrap();
        let lost = DeliveryChange {
            contact: fb,
            message_id: message(&alice, "bob", "lost").id,
        };
        assert_eq!(s.failed, vec![lost], "{s:?}");
        let d = message(&alice, "bob", "lost").delivery.unwrap();
        assert_eq!(d.state, DeliveryState::NotDelivered);
        // Deposited, then failed: `expired_at` set too.
        assert!(d.deposited_at.is_some());
        assert!(d.expired_at.is_some());
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

// --- Node transparency (spec node transparency §6.4, §6.5) ---

/// Opens the core of the device in `dir` (key byte 1), outside the device:
/// the test edits the stored network state between two calls.
fn edit_net_state(dir: &tempfile::TempDir, f: impl FnOnce(&mut barking_net::NetState, u64)) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut core = barking_core::Core::open(&dir.path().join("barking.db"), &[1; 32], now).unwrap();
    let mut state = barking_net::NetState::load(&mut core, now, true).unwrap();
    f(&mut state, now);
    state.save(&mut core).unwrap();
}

/// A signed record of test key `n`, at `127.0.0.<n>:4433`, issued at `at`.
fn record_of(n: usize, at: u64) -> barking_proto::NodeRecord {
    let addr = std::net::SocketAddrV4::new(std::net::Ipv4Addr::new(127, 0, 0, n as u8), 4433);
    barking_proto::NodeRecord::sign(&key(n), Some(addr), None, at)
}

#[test]
fn nodes_sorted_in_use_first() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    let id = |n: usize| id_of(&key(n)).to_string();
    // Added by hand, never answered: in use, `New`.
    d.add_node(id(1), "127.0.0.1:4001".into()).unwrap();
    edit_net_state(&dir, |state, now| {
        let old = now - 8 * 86_400;
        // Discovered, seen eight days ago, never answered: not in use, `New`.
        assert!(state.view.insert(record_of(2, old), old));
        // Discovered, answered now: in use, `Good`.
        assert!(state.view.insert(record_of(3, now), now));
        state.view.confirm(&id_of(&key(3)), now);
        // Discovered, answered eight days ago: not in use, `Good`.
        assert!(state.view.insert(record_of(4, old), old));
        state.view.confirm(&id_of(&key(4)), old);
        state.latency.insert(id_of(&key(4)), vec![40]);
        // Discovered, answered eight days ago, slower: after node 4.
        assert!(state.view.insert(record_of(5, old), old));
        state.view.confirm(&id_of(&key(5)), old);
        state.latency.insert(id_of(&key(5)), vec![90]);
    });
    let nodes = d.nodes().unwrap();
    let order: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(order, [id(3), id(1), id(4), id(5), id(2)]);
    let by_id = |n: usize| nodes.iter().find(|x| x.id == id(n)).unwrap();
    assert!(by_id(1).in_use && by_id(3).in_use);
    assert!(!by_id(2).in_use && !by_id(4).in_use);
    assert_eq!(by_id(1).reliability, Reliability::New);
    assert_eq!(by_id(3).reliability, Reliability::Good);
    assert_eq!(by_id(1).kind, NodeOriginKind::Manual);
    assert_eq!(by_id(2).kind, NodeOriginKind::Discovered);
    assert_eq!(by_id(4).latency_ms, Some(40));
    assert_eq!(by_id(2).latency_ms, None);
    assert_eq!(by_id(1).my_subscriptions, 0);
    // No report cached: no origin.
    assert!(nodes.iter().all(|n| n.origin.is_none()));
    // Confirmed and not avoided, without node 3: 4 and 5.
    assert_eq!(d.usable_nodes_if_blocked(id(3)).unwrap(), 2);
    assert_eq!(d.usable_nodes_if_blocked(id(1)).unwrap(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_node_info_against_test_node() {
    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..1, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (node_id, node_ip) = (nodes[0].id, nodes[0].addr.ip());
    let dir = tempfile::tempdir().unwrap();
    tokio::task::spawn_blocking(move || {
        let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
        assert!(matches!(
            d.node_detail(id.clone()),
            Err(BarkingError::NotFound)
        ));
        d.add_node(id.clone(), addr).unwrap();
        let detail = d.refresh_node_info(id.clone()).unwrap();
        let report = detail.report.clone().expect("a node reports");
        assert_eq!(report.protocol, barking_proto::PROTOCOL_VERSION);
        assert!(!report.software.is_empty());
        assert_eq!(detail.peer_version, Some(barking_proto::PROTOCOL_VERSION));
        assert!(detail.fetched_at.is_some());
        assert!(detail.node.latency_ms.is_some());
        assert_eq!(detail.node.id, id);
        // Cached: the detail reads it back without a dial.
        let cached = d.node_detail(id.clone()).unwrap();
        assert_eq!(cached.report, Some(report));
        assert_eq!(cached.peer_version, Some(barking_proto::PROTOCOL_VERSION));
        // The node answered as itself.
        assert_ne!(cached.node.reliability, Reliability::New);
        // The address it answered on is kept beside its report: its
        // declared origin is checked against that one.
        edit_net_state(&dir, |state, _| {
            assert_eq!(state.info[&node_id].observed, Some(node_ip));
        });

        // A blocked node is never dialled.
        d.block_node(id.clone()).unwrap();
        assert!(matches!(
            d.refresh_node_info(id.clone()),
            Err(BarkingError::InvalidInput { detail }) if detail.contains("node is blocked")
        ));
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

#[test]
fn refresh_of_unreachable_node_is_network_error() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    let id = id_of(&key(1)).to_string();
    // Nothing listens there.
    d.add_node(id.clone(), "127.0.0.1:9".into()).unwrap();
    assert!(matches!(
        d.refresh_node_info(id.clone()),
        Err(BarkingError::Network { .. })
    ));
    // The node stays, its detail unchanged.
    assert_eq!(d.node_detail(id).unwrap().report, None);
}

#[test]
fn block_then_add_node_fails() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    let id = id_of(&key(1)).to_string();
    d.add_node(id.clone(), "127.0.0.1:4001".into()).unwrap();
    d.block_node(id.clone()).unwrap();
    assert!(d.nodes().unwrap().is_empty());
    let blocked = d.blocked_nodes().unwrap();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].id, id);
    assert!(blocked[0].at > 0);
    assert!(blocked[0].origin.is_none());
    assert!(matches!(
        d.node_detail(id.clone()),
        Err(BarkingError::NotFound)
    ));
    assert!(matches!(
        d.add_node(id.clone(), "127.0.0.1:4001".into()),
        Err(BarkingError::InvalidInput { detail }) if detail.contains("node is blocked")
    ));
    // The block is in the transparency log.
    assert!(
        d.transparency_log(10, None, false)
            .unwrap()
            .iter()
            .any(|e| e.key.contains("block"))
    );
    d.unblock_node(id.clone()).unwrap();
    assert!(d.blocked_nodes().unwrap().is_empty());
    d.add_node(id, "127.0.0.1:4001".into()).unwrap();
    assert_eq!(d.nodes().unwrap().len(), 1);
}

#[test]
fn default_nodes_flow() {
    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    let id = |n: usize| id_of(&key(n)).to_string();
    let defaults: Vec<DefaultNode> = (1..=3)
        .map(|n| DefaultNode {
            id: id(n),
            addr: format!("127.0.0.1:400{n}"),
        })
        .collect();
    d.add_default_nodes(defaults.clone()).unwrap();
    let nodes = d.nodes().unwrap();
    assert_eq!(nodes.len(), 3);
    assert!(
        nodes
            .iter()
            .all(|n| n.kind == NodeOriginKind::Bootstrap && n.in_use && n.manual)
    );
    assert_eq!(d.dismissed_defaults_count().unwrap(), 0);

    // Removed: dismissed, not added again at the next launch.
    d.remove_node(id(1)).unwrap();
    assert_eq!(d.dismissed_defaults_count().unwrap(), 1);
    d.add_default_nodes(defaults.clone()).unwrap();
    assert!(d.nodes().unwrap().iter().all(|n| n.id != id(1)));

    // Blocked: stays blocked through a reset.
    d.block_node(id(2)).unwrap();
    d.add_default_nodes(defaults.clone()).unwrap();
    assert_eq!(d.nodes().unwrap().len(), 1);
    assert_eq!(d.reset_default_nodes(defaults.clone()).unwrap(), 1);
    assert_eq!(d.dismissed_defaults_count().unwrap(), 0);
    let ids: Vec<String> = d.nodes().unwrap().into_iter().map(|n| n.id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&id(1)) && ids.contains(&id(3)) && !ids.contains(&id(2)));

    // An invalid entry is refused.
    assert!(matches!(
        d.add_default_nodes(vec![DefaultNode {
            id: "XYZ".into(),
            addr: "127.0.0.1:4001".into(),
        }]),
        Err(BarkingError::InvalidInput { .. })
    ));
}

/// The origin a cached report declares, checked against the IP base given
/// by `set_ipdb_path` (spec node transparency §6.3).
#[test]
fn origin_checked_against_ipdb() {
    use barking_ffi::{BlockedNode, OriginVerdictView, OriginView};
    use barking_net::geo::{Range, encode};
    use barking_proto::{FillTier, NodeInfoReport, NodeOrigin};

    let dir = tempfile::tempdir().unwrap();
    let d = Device::create(config(&dir, 1), "a".into()).unwrap().device;
    let id = |n: usize| id_of(&key(n)).to_string();
    let report = |asn: u32, country: [u8; 2]| NodeInfoReport {
        software: "barking-node 0.5.0".into(),
        protocol: 5,
        uptime_secs: 60,
        storage: FillTier::Low,
        wake: None,
        push_link: None,
        origin: Some(NodeOrigin {
            asn,
            as_name: "Example".into(),
            country,
            for_v6: false,
        }),
    };
    // Each node's record is at 127.0.0.<n>. Nodes 2 to 4 answered there;
    // node 5 answered elsewhere (198.51.100.5, not in the base) yet declares
    // the origin of the address its record names; node 6 was never seen
    // answering; node 7 answered on the IPv4-mapped form of its address.
    let at = |s: &str| Some(s.parse::<std::net::IpAddr>().unwrap());
    edit_net_state(&dir, |state, now| {
        for (n, asn, country, observed) in [
            (2, 64500, *b"FR", at("127.0.0.2")),
            (3, 64501, *b"DE", at("127.0.0.3")),
            (4, 64502, *b"fr", at("127.0.0.4")),
            (5, 64500, *b"FR", at("198.51.100.5")),
            (6, 64500, *b"FR", None),
            (7, 64500, *b"FR", at("::ffff:127.0.0.7")),
        ] {
            assert!(state.view.insert(record_of(n, now), now));
            state.info.insert(
                id_of(&key(n)),
                barking_net::state::CachedInfo {
                    report: report(asn, country),
                    fetched_at: now,
                    observed,
                },
            );
        }
    });
    let origin_of = |n: usize| {
        d.nodes()
            .unwrap()
            .into_iter()
            .find(|x| x.id == id(n))
            .unwrap()
            .origin
            .unwrap()
    };
    // A lowercase country is not what a node sends: the origin is dropped
    // on load (`NodeInfoReport::sanitized`).
    assert_eq!(
        d.nodes()
            .unwrap()
            .into_iter()
            .find(|x| x.id == id(4))
            .unwrap()
            .origin,
        None
    );
    // No base given: nothing to check against.
    assert_eq!(
        origin_of(2),
        OriginView {
            asn: 64500,
            as_name: "Example".into(),
            country: "FR".into(),
            verdict: OriginVerdictView::NotInBase,
        }
    );
    // A base that does not open: the same, no error.
    d.set_ipdb_path(dir.path().join("missing.bin").display().to_string());
    assert_eq!(origin_of(2).verdict, OriginVerdictView::NotInBase);

    // 127.0.0.0/8 is AS64500 in France.
    let v4 = |a: [u8; 4]| u128::from(u32::from(std::net::Ipv4Addr::from(a)));
    let base = dir.path().join("ipdb.bin");
    std::fs::write(
        &base,
        encode(
            "test",
            &[Range {
                start: v4([127, 0, 0, 0]),
                end: v4([127, 255, 255, 255]),
                asn: 64500,
                country: *b"FR",
            }],
            &[],
        ),
    )
    .unwrap();
    d.set_ipdb_path(base.display().to_string());
    assert_eq!(origin_of(2).verdict, OriginVerdictView::Matches);
    // A record naming an address of the right network proves nothing: the
    // check is on the address the node answered on.
    assert_eq!(origin_of(5).verdict, OriginVerdictView::NotInBase);
    assert_eq!(origin_of(6).verdict, OriginVerdictView::NoRecord);
    assert_eq!(origin_of(7).verdict, OriginVerdictView::Matches);
    assert_eq!(
        origin_of(3).verdict,
        OriginVerdictView::Mismatch {
            declared_country: "DE".into(),
            observed_country: "FR".into(),
            declared_asn: 64501,
            observed_asn: 64500,
        }
    );
    let detail = d.node_detail(id(3)).unwrap();
    assert_eq!(detail.peer_version, Some(5));
    assert_eq!(detail.v4.as_deref(), Some("127.0.0.3:4433"));
    assert_eq!(detail.report.unwrap().software, "barking-node 0.5.0");

    // A blocked node keeps the origin it declared; its address left with it.
    d.block_node(id(3)).unwrap();
    let blocked: Vec<BlockedNode> = d.blocked_nodes().unwrap();
    let origin = blocked[0].origin.clone().unwrap();
    assert_eq!((origin.asn, origin.country.as_str()), (64501, "DE"));
    assert_eq!(origin.verdict, OriginVerdictView::NoRecord);
}

/// `count` nodes of a test network, as `(id, address)` for `add_node`.
fn seeds_of(nodes: &[barking_node::testing::TestNode]) -> Vec<(String, String)> {
    nodes
        .iter()
        .map(|n| (n.id.to_string(), n.addr.to_string()))
        .collect()
}

fn add_seeds(d: &Device, seeds: &[(String, String)]) {
    for (id, addr) in seeds {
        d.add_node(id.clone(), addr.clone()).unwrap();
    }
}

/// Every test node listens on 127.0.0.1, one /24: the responsibles of a
/// slot are capped at 2 per address block (`MAX_PER_PREFIX`), so a write
/// reaches 2 nodes here (`Partial`), and a restore reads 2 (too few
/// `NotFound` answers for `NoBackup`). A restore concludes only from a
/// complete view or 3 nodes agreeing (security review M2, M3), so here it
/// stays `Unreachable` and pending: the 5 nodes, the 10 read, `Found` and
/// `NoBackup` are covered with nodes in distinct blocks in
/// `barking_net::slots`.
const LOCAL_RESPONSIBLES: usize = 2;

/// The contacts backup is written to the slot's responsibles as soon as
/// it is turned on (spec §8.4), then read by a device recovered from the
/// phrase (spec §8.5). On this one-block network the read is never
/// conclusive (`LOCAL_RESPONSIBLES`): the restore waits and writes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn backup_is_written_and_a_partial_view_does_not_restore() {
    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..5, |_| u64::MAX).await;
    let seeds = seeds_of(&nodes);
    let (da, db, dr) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    tokio::task::spawn_blocking(move || {
        let created = Device::create(config(&da, 1), "alice-phone".into()).unwrap();
        let alice = created.device;
        let bob = Device::create(config(&db, 2), "bob-phone".into())
            .unwrap()
            .device;
        alice
            .add_contact(bob.contact_card("Bob".into()).unwrap(), Some("bob".into()))
            .unwrap();
        add_seeds(&alice, &seeds);
        assert!(alice.sync(30_000).unwrap().network_up);
        assert!(!alice.backup_status().unwrap().enabled);

        let status = alice.enable_backup(60_000).unwrap();
        assert!(status.enabled && status.is_admin, "{status:?}");
        assert_eq!(status.last_error, Some(BackupError::Partial), "{status:?}");
        assert_eq!(status.nodes.len(), LOCAL_RESPONSIBLES, "{status:?}");
        assert!(status.last_written.is_some());
        assert_eq!(status.size_bucket, 16 * 1024);
        // Written: not due again at the next sync.
        alice.sync(30_000).unwrap();
        assert_eq!(
            alice.backup_status().unwrap().last_written,
            status.last_written
        );

        let restored =
            recover_device(config(&dr, 3), created.recovery_phrase, "new-phone".into()).unwrap();
        assert!(restored.backup_status().unwrap().restore_pending);
        add_seeds(&restored, &seeds);
        // Two holders, a view of one address block: never enough to rule
        // out a newer copy elsewhere (M2), so the restore waits, writes
        // nothing and stays pending for a later try.
        assert_eq!(
            restored.restore_contacts(60_000).unwrap(),
            RestoreSummary::Unreachable { answered: true }
        );
        assert!(restored.contacts().unwrap().is_empty());
        let after = restored.backup_status().unwrap();
        assert!(after.restore_pending && !after.enabled, "{after:?}");
        // Pending: its own sync never writes over the backup it could not read.
        assert!(restored.sync(60_000).unwrap().network_up);
        assert_eq!(restored.backup_status().unwrap().last_written, None);
        let _ = bob;
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Erasing the backup turns it off and reaches its nodes, every one of the
/// last write's: done. A device recovered afterwards reads the signed
/// deletion they keep, so it knows the backup was erased (ruling R57):
/// no backup, the restore is over, nothing written.
#[tokio::test(flavor = "multi_thread")]
async fn erased_backup_is_gone_from_its_nodes() {
    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..5, |_| u64::MAX).await;
    let seeds = seeds_of(&nodes);
    let (de, dr) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let created = Device::create(config(&de, 4), "e-phone".into()).unwrap();
        let erased = created.device;
        add_seeds(&erased, &seeds);
        assert!(erased.sync(30_000).unwrap().network_up);
        let on = erased.enable_backup(60_000).unwrap();
        assert_eq!(on.nodes.len(), LOCAL_RESPONSIBLES, "{on:?}");
        assert_eq!(erased.erase_backup(60_000).unwrap(), None);
        let off = erased.backup_status().unwrap();
        assert!(!off.enabled && off.nodes.is_empty() && off.last_written.is_none());
        assert_eq!(off.erase, None);
        // Off: the next sync writes nothing.
        erased.sync(30_000).unwrap();
        assert_eq!(erased.backup_status().unwrap(), off);
        let restored =
            recover_device(config(&dr, 5), created.recovery_phrase, "e2".into()).unwrap();
        add_seeds(&restored, &seeds);
        // Two tombstones on a view of one address block: an erase is
        // concluded only from a complete view (M3), so the restore waits.
        assert_eq!(
            restored.restore_contacts(60_000).unwrap(),
            RestoreSummary::Unreachable { answered: true }
        );
        let after = restored.backup_status().unwrap();
        assert!(after.restore_pending && !after.enabled, "{after:?}");
        assert!(restored.contacts().unwrap().is_empty());
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// An erase that no node could take stays pending, and goes on where it was.
/// Turned on again afterwards, the backup is written above the deletion the
/// nodes keep.
#[tokio::test(flavor = "multi_thread")]
async fn an_erase_goes_on_and_the_next_backup_is_above_it() {
    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..5, |_| u64::MAX).await;
    let seeds = seeds_of(&nodes);
    let dir = tempfile::tempdir().unwrap();
    tokio::task::spawn_blocking(move || {
        let phone = Device::create(config(&dir, 4), "e-phone".into())
            .unwrap()
            .device;
        add_seeds(&phone, &seeds);
        assert!(phone.sync(30_000).unwrap().network_up);
        let on = phone.enable_backup(60_000).unwrap();
        assert_eq!(on.nodes.len(), LOCAL_RESPONSIBLES, "{on:?}");
        // No time to reach anyone.
        assert!(matches!(
            phone.erase_backup(0),
            Err(BarkingError::Network { .. })
        ));
        let off = phone.backup_status().unwrap();
        assert!(!off.enabled);
        assert_eq!(off.nodes.len(), LOCAL_RESPONSIBLES);
        let left = off.erase.expect("pending").left;
        assert_eq!(left as usize, LOCAL_RESPONSIBLES);
        // By hand: no wait.
        assert_eq!(phone.erase_backup(60_000).unwrap(), None);
        let again = phone.enable_backup(60_000).unwrap();
        assert_eq!(again.nodes.len(), LOCAL_RESPONSIBLES, "{again:?}");
        assert!(again.enabled && again.erase.is_none());
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// No node answers: the restore says so and writes nothing, the guard
/// stays for a later try, and the user may go on without the backup
/// (`abandon_restore`).
#[test]
fn restore_with_no_node_reachable_is_unreachable() {
    let (da, dr) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let created = Device::create(config(&da, 1), "a-phone".into()).unwrap();
    let restored = recover_device(config(&dr, 3), created.recovery_phrase, "a2".into()).unwrap();
    // A node nobody listens on.
    restored
        .add_node(id_of(&key(9)).to_string(), "127.0.0.1:9".into())
        .unwrap();
    assert_eq!(
        restored.restore_contacts(5_000).unwrap(),
        RestoreSummary::Unreachable { answered: false }
    );
    assert!(restored.backup_status().unwrap().restore_pending);
    restored.abandon_restore().unwrap();
    let status = restored.backup_status().unwrap();
    assert!(!status.restore_pending && !status.enabled, "{status:?}");
}

/// Alice knows seven relays, once reached and all silent, and adds by hand
/// one that answers: her next sync in the app's time goes through it.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_added_by_hand_and_answering_carries_the_next_sync() {
    let _clock = NODE_CLOCK.read().await;
    let nodes = network(0..1, |_| 0).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob) = paired_devices(&da, &db);
        bob.add_node(id.clone(), addr.clone()).unwrap();
        assert!(bob.sync(30_000).unwrap().network_up);
        bob.send_text(alice.fingerprint().unwrap(), "hello".into(), None, None)
            .unwrap();
        assert!(bob.sync(30_000).unwrap().sent > 0);
        edit_net_state(&da, |state, now| {
            for n in 1..8 {
                let at = std::net::SocketAddrV4::new([127, n as u8, 0, 1].into(), 4433);
                let record = barking_proto::NodeRecord::sign(&key(n), Some(at), None, now);
                state.view.insert(record, now);
                state.view.confirm(&id_of(&key(n)), now);
            }
        });
        assert!(!alice.sync(8_000).unwrap().network_up);

        alice.add_node(id.clone(), addr).unwrap();
        let detail = alice.check_added_node(id).unwrap();
        assert!(detail.v4.is_some(), "its record is kept");
        for text in ["hello", "again"] {
            let s = alice.sync(8_000).unwrap();
            assert!(s.network_up, "{s:?}");
            assert_eq!(s.new_messages.len(), 1, "{s:?}");
            assert_eq!(s.new_messages[0].text, text);
            bob.send_text(alice.fingerprint().unwrap(), "again".into(), None, None)
                .unwrap();
            bob.sync(30_000).unwrap();
        }
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}
