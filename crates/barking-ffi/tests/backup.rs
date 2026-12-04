//! Contacts backup without a network: its state, and what a device without
//! the root may do with it.

mod common;

use barking_ffi::{BackupStatus, BarkingError, begin_link};
use common::{config, device};

/// A linked device shows the backup as the administrator last told it and
/// manages nothing (spec §11.5): turning it on, erasing it, restoring it
/// or giving up a restore are the administrator's, and are refused here
/// with `NotAdmin`, before any network call.
#[test]
fn backup_status_on_linked_device_is_read_only() {
    let (da, dt) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let alice = device(&da, 1, "Alice");
    let offer = alice.link_offer().unwrap();
    let pending = begin_link(config(&dt, 3), offer, "tablet".into()).unwrap();
    let package = alice.link_device(pending.request, false).unwrap();
    pending.device.finish_link(package).unwrap();
    let tablet = pending.device;

    let admin = alice.backup_status().unwrap();
    assert!(admin.is_admin);
    assert!(!admin.enabled);
    let status = tablet.backup_status().unwrap();
    assert_eq!(
        status,
        BackupStatus {
            enabled: false,
            is_admin: false,
            restore_pending: false,
            last_written: None,
            nodes: Vec::new(),
            size_bucket: 0,
            last_error: None,
            erase: None,
        }
    );
    assert!(matches!(
        tablet.enable_backup(1_000),
        Err(BarkingError::NotAdmin)
    ));
    assert!(matches!(
        tablet.erase_backup(1_000),
        Err(BarkingError::NotAdmin)
    ));
    assert!(matches!(
        tablet.restore_contacts(1_000),
        Err(BarkingError::NotAdmin)
    ));
    assert!(matches!(
        tablet.abandon_restore(),
        Err(BarkingError::NotAdmin)
    ));
    // Nothing changed.
    assert_eq!(tablet.backup_status().unwrap(), status);
}

/// An identity created on this device has no restore to make: replaying
/// the restore reads nothing (`NotFound`), and there is nothing to give up.
#[test]
fn restore_without_a_pending_restore_reads_nothing() {
    let da = tempfile::tempdir().unwrap();
    let alice = device(&da, 1, "Alice");
    assert!(!alice.backup_status().unwrap().restore_pending);
    assert!(matches!(
        alice.restore_contacts(1_000),
        Err(BarkingError::NotFound)
    ));
}

/// Security review M4: once protected, the root opens only with the
/// protection key the app reads after Face ID. Another opening of the
/// identity (the notification extension) finds it locked; what needs it
/// answers `RootLocked`; the key unlocks it until `lock_root`.
#[test]
fn protected_root_needs_the_protection_key() {
    use barking_ffi::{Device, RootState, UnlockOutcome};
    let da = tempfile::tempdir().unwrap();
    let alice = device(&da, 1, "Alice");
    assert_eq!(alice.root_state().unwrap(), RootState::Unprotected);
    assert!(!alice.root_protected().unwrap());
    assert_eq!(
        alice.protect_root(vec![7; 32]).unwrap(),
        RootState::Unlocked
    );
    assert!(alice.root_protected().unwrap());
    // A key of the wrong size is refused.
    assert!(alice.unlock_root(vec![7; 31], None).is_err());
    // A new key of the wrong size too.
    assert!(alice.unlock_root(vec![7; 32], Some(vec![8; 31])).is_err());

    // Another opening, as the extension: locked.
    let other = Device::open(config(&da, 1)).unwrap();
    assert_eq!(other.root_state().unwrap(), RootState::Locked);
    assert!(other.backup_status().unwrap().is_admin);
    assert!(matches!(
        other.enable_backup(1_000),
        Err(BarkingError::RootLocked)
    ));
    assert!(matches!(other.link_offer(), Err(BarkingError::RootLocked)));
    // A wrong key does not open it.
    assert!(other.unlock_root(vec![8; 32], None).is_err());
    assert_eq!(other.root_state().unwrap(), RootState::Locked);
    assert_eq!(
        other.unlock_root(vec![7; 32], None).unwrap(),
        UnlockOutcome::Unlocked
    );
    assert_eq!(other.root_state().unwrap(), RootState::Unlocked);
    other.lock_root();
    assert_eq!(other.root_state().unwrap(), RootState::Locked);
}
