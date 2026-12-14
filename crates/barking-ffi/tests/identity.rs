//! Identity: recovery, display name, my devices, the BIP-39 list.

mod common;

use barking_ffi::{BarkingError, Device, LeaveState, bip39_words, recover_device};
use common::{config, device};

/// Renewing my card (anti-abuse plan, lot 3.2) draws a new introduction
/// secret into the card I give out, and queues it for my contact.
#[test]
fn renew_card_changes_the_secret_and_queues_the_update() {
    use barking_core::contact::ContactCard;
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let alice = device(&da, 1, "Alice");
    let bob = device(&db, 2, "Bob");
    alice
        .add_contact_bytes(bob.contact_card_bytes().unwrap(), None)
        .unwrap();
    bob.add_contact_bytes(alice.contact_card_bytes().unwrap(), None)
        .unwrap();
    let card = || ContactCard::decode(&bob.contact_card_bytes().unwrap()).unwrap();
    let old = card();
    let queued = bob.pending_count().unwrap();
    bob.renew_card().unwrap();
    let new = card();
    assert!(new.intro.newer_than(&old.intro));
    assert_eq!(new.devices, old.devices);
    assert!(bob.pending_count().unwrap() > queued);
}

/// In tests the stamp is light and computed with the identity: ready at
/// once, carried by the card; a further search does nothing.
#[test]
fn a_new_identity_has_its_stamp() {
    use barking_core::contact::ContactCard;
    let d = tempfile::tempdir().unwrap();
    let alice = device(&d, 1, "Alice");
    assert!(alice.stamp_progress().unwrap().ready);
    assert!(alice.compute_stamp(10).unwrap().ready);
    let card = ContactCard::decode(&alice.contact_card_bytes().unwrap()).unwrap();
    assert!(barking_core::stamp::check(
        &card.devices.root,
        card.stamp.unwrap()
    ));
}

#[test]
fn recover_restores_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let created = Device::create(config(&dir, 3), "first".into()).unwrap();
    let fp = created.device.fingerprint().unwrap();
    let phrase = created.recovery_phrase.clone();
    drop(created);
    std::fs::remove_file(dir.path().join("barking.db")).unwrap();
    let again = recover_device(config(&dir, 3), phrase, "second".into()).unwrap();
    assert_eq!(again.fingerprint().unwrap(), fp);
}

#[test]
fn recover_rejects_bad_phrase() {
    let dir = tempfile::tempdir().unwrap();
    let words = bip39_words();
    let phrase = words[..23].join(" ");
    assert!(matches!(
        recover_device(config(&dir, 3), phrase, "x".into()),
        Err(BarkingError::InvalidInput { .. })
    ));
    assert!(!barking_ffi::device_exists(config(&dir, 3)));
}

#[test]
fn bip39_words_has_2048() {
    let w = bip39_words();
    assert_eq!(w.len(), 2048);
    assert_eq!(w[0], "abandon");
    assert_eq!(w[2047], "zoo");
}

#[test]
fn display_name_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let d = device(&dir, 1, "Alice");
    assert_eq!(d.display_name().unwrap(), "Alice");
    assert!(matches!(
        d.set_display_name("x".repeat(65)),
        Err(BarkingError::InvalidInput { .. })
    ));
}

#[test]
fn my_devices_has_this_device() {
    let dir = tempfile::tempdir().unwrap();
    let d = device(&dir, 1, "Alice");
    let devs = d.my_devices().unwrap();
    assert_eq!(devs.len(), 1);
    assert!(devs[0].this_device && devs[0].admin);
    assert_eq!(devs[0].name, "Alice-phone");
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_transfer_over_the_network() {
    use barking_node::testing::{network, stop_all};
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, dt) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let a = device(&da, 1, "a");
        let pending =
            barking_ffi::begin_link(config(&dt, 2), a.link_offer().unwrap(), "t".into()).unwrap();
        pending
            .device
            .finish_link(a.link_device(pending.request, false).unwrap())
            .unwrap();
        let t = pending.device;
        for d in [&a, &t] {
            d.add_node(id.clone(), addr.clone()).unwrap();
        }
        let t_id = a
            .my_devices()
            .unwrap()
            .into_iter()
            .find(|d| d.name == "t")
            .unwrap()
            .id;
        assert_eq!(t_id.len(), 32);
        assert!(matches!(
            a.transfer_admin("zz".into()),
            Err(BarkingError::InvalidInput { .. })
        ));
        assert_eq!(a.admin_transfer_pending().unwrap(), None);
        a.transfer_admin(t_id.clone()).unwrap();
        assert_eq!(a.admin_transfer_pending().unwrap(), Some(t_id.clone()));
        assert!(matches!(
            a.link_offer(),
            Err(BarkingError::AdminTransferPending)
        ));
        // The ack may take more than one round over the test network.
        for _ in 0..5 {
            a.sync(30_000).unwrap();
            t.sync(30_000).unwrap();
            a.sync(30_000).unwrap();
            if a.admin_transfer_pending().unwrap().is_none() {
                break;
            }
        }
        assert_eq!(a.admin_transfer_pending().unwrap(), None);
        let admin = |d: &Device| -> Vec<String> {
            d.my_devices()
                .unwrap()
                .into_iter()
                .filter(|x| x.admin)
                .map(|x| x.name)
                .collect()
        };
        assert_eq!(admin(&a), vec!["t".to_owned()]);
        assert_eq!(admin(&t), vec!["t".to_owned()]);
        assert!(t.link_offer().is_ok());
        assert_eq!(a.removed().unwrap(), None);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

#[test]
fn leave_on_admin_is_is_admin_error() {
    let dir = tempfile::tempdir().unwrap();
    let a = device(&dir, 1, "a");
    assert!(matches!(a.leave(), Err(BarkingError::IsAdmin)));
    assert!(!a.leave_ready().unwrap());
    // Removing itself goes through `transfer_and_leave`, never `remove_device`.
    let me = a.my_devices().unwrap()[0].id.clone();
    assert!(matches!(
        a.remove_device(me),
        Err(BarkingError::InvalidInput { .. })
    ));
    assert!(matches!(
        a.remove_device("zz".into()),
        Err(BarkingError::InvalidInput { .. })
    ));
}

/// The administrator `a` and a linked device `t`, both on the test network.
fn linked_pair(
    da: &tempfile::TempDir,
    dt: &tempfile::TempDir,
    id: &str,
    addr: &str,
) -> (std::sync::Arc<Device>, std::sync::Arc<Device>, String) {
    let a = device(da, 1, "a");
    let pending =
        barking_ffi::begin_link(config(dt, 2), a.link_offer().unwrap(), "t".into()).unwrap();
    pending
        .device
        .finish_link(a.link_device(pending.request, false).unwrap())
        .unwrap();
    let t = pending.device;
    for d in [&a, &t] {
        d.add_node(id.to_owned(), addr.to_owned()).unwrap();
    }
    let t_id = a
        .my_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.name == "t")
        .unwrap()
        .id;
    (a, t, t_id)
}

/// Syncs `a` then `t` until `done`, a few rounds at most.
fn sync_until(a: &Device, t: &Device, done: impl Fn() -> bool) {
    for _ in 0..6 {
        a.sync(30_000).unwrap();
        t.sync(30_000).unwrap();
        if done() {
            return;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_device_via_ffi() {
    use barking_node::testing::{network, stop_all};
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, dt) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (a, t, t_id) = linked_pair(&da, &dt, &id, &addr);
        // Only the administrator removes.
        let a_id = a.my_devices().unwrap()[0].id.clone();
        assert!(t.remove_device(a_id).is_err());
        assert_eq!(t.removed().unwrap(), None);
        a.remove_device(t_id).unwrap();
        assert_eq!(a.my_devices().unwrap().len(), 1);
        sync_until(&a, &t, || t.removed().unwrap().is_some());
        assert!(t.removed().unwrap().is_some());
        assert!(matches!(
            t.send_text("x".into(), "y".into(), None, None),
            Err(BarkingError::DeviceRemoved | BarkingError::NotFound)
        ));
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn linked_device_leaves_via_ffi() {
    use barking_node::testing::{network, stop_all};
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, dt) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (a, t, _) = linked_pair(&da, &dt, &id, &addr);
        assert!(!t.leave_ready().unwrap());
        assert_eq!(t.leave_state().unwrap(), LeaveState::NotQueued);
        t.leave().unwrap();
        assert!(t.leave_ready().unwrap());
        // Queued, not yet deposited: no wipe yet.
        assert_eq!(t.leave_state().unwrap(), LeaveState::Waiting);
        t.sync(30_000).unwrap();
        // The sync recorded the deposit: left, even once acked and gone.
        assert_eq!(t.leave_state().unwrap(), LeaveState::Left);
        sync_until(&t, &a, || a.my_devices().unwrap().len() == 1);
        assert_eq!(a.my_devices().unwrap().len(), 1);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_transfers_and_leaves_via_ffi() {
    use barking_node::testing::{network, stop_all};
    let nodes = network(0..3, |_| u64::MAX).await;
    let (id, addr) = (nodes[0].id.to_string(), nodes[0].addr.to_string());
    let (da, dt) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (a, t, t_id) = linked_pair(&da, &dt, &id, &addr);
        assert!(matches!(
            a.transfer_and_leave("zz".into()),
            Err(BarkingError::InvalidInput { .. })
        ));
        a.transfer_and_leave(t_id.clone()).unwrap();
        assert_eq!(a.admin_transfer_pending().unwrap(), Some(t_id));
        assert!(!a.leave_ready().unwrap());
        assert_eq!(a.leave_state().unwrap(), LeaveState::NotQueued);
        sync_until(&a, &t, || a.leave_state().unwrap() == LeaveState::Left);
        assert!(a.leave_ready().unwrap());
        assert_eq!(a.leave_state().unwrap(), LeaveState::Left);
        // The `RemoveMe` queued at the ack reaches the new administrator.
        sync_until(&a, &t, || t.my_devices().unwrap().len() == 1);
        let left = t.my_devices().unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].this_device && left[0].admin);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Blank slate: a database written by an earlier version (here, its
/// version set back to 11) does not open, with its own error, for the app
/// to erase it and start onboarding again. Nothing in it is touched.
#[test]
fn old_database_is_incompatible() {
    use barking_core::store::{Queries, Store};
    let d = tempfile::tempdir().unwrap();
    drop(device(&d, 1, "Alice"));
    let path = d.path().join("barking.db");
    Store::open(&path, &[1; 32])
        .unwrap()
        .put_meta("schema_version", &11u32)
        .unwrap();
    assert!(matches!(
        Device::open(config(&d, 1)),
        Err(BarkingError::IncompatibleStore)
    ));
    let at = Device::at(config(&d, 1)).unwrap();
    assert!(matches!(
        at.fingerprint(),
        Err(BarkingError::IncompatibleStore)
    ));
    assert!(matches!(
        Device::open(config(&d, 1)),
        Err(BarkingError::IncompatibleStore)
    ));
}
