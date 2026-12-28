//! An erase of the contacts backup that some nodes did not take yet: it is
//! known on every device of the account, goes with the root, is tried again
//! by itself and ends.

use std::collections::HashMap;

use super::*;
use crate::content::BackupSync;
use crate::core::backup::{
    BACKUP_RETRY_FIRST_SECS, BACKUP_RETRY_MAX_SECS, EraseProgress, SLOT_RETENTION_SECS,
};

fn names(which: &[usize]) -> Vec<String> {
    which.iter().map(|i| format!("node{i}")).collect()
}

/// The nodes `c` says are left (`None`: no erase pending).
fn left(c: &Core) -> Option<Vec<String>> {
    let s = c.backup_status().unwrap();
    s.erase.map(|e| {
        assert_eq!(e.left as usize, s.nodes.len());
        s.nodes
    })
}

/// `taken` took the deletion, of the five nodes asked.
fn record(c: &mut Core, taken: &[usize], now: u64, rng: &mut StdRng) -> Option<EraseProgress> {
    c.record_erase(five_nodes(), names(taken), now, rng)
        .unwrap()
}

/// Every packet between `a` and `t`, both ways, until none is left.
fn exchange(a: &mut Core, t: &mut Core, now: u64, rng: &mut StdRng) {
    for _ in 0..4 {
        pump(a, t, now, rng);
        pump(t, a, now, rng);
    }
}

/// A (admin) and T, the backup written at NOW on five nodes, both knowing.
fn written() -> (TempDir, Core, Core, StdRng) {
    let (dir, mut a, mut t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    write_backup(&mut a, NOW, &mut rng);
    exchange(&mut a, &mut t, NOW, &mut rng);
    (dir, a, t, rng)
}

/// `written`, then T holds the root and A, not acked yet, still does.
fn both_admins() -> (TempDir, Core, Core, StdRng) {
    let (dir, mut a, mut t, mut rng) = written();
    a.transfer_admin(this_device(&t), NOW + 1, &mut rng)
        .unwrap();
    pump(&mut a, &mut t, NOW + 1, &mut rng);
    assert!(a.holds_root() && t.holds_root());
    (dir, a, t, rng)
}

/// The state `c` shares, signed by the root of `root`.
fn signed(root: &Core, mut s: BackupSync) -> BackupSync {
    let root = root.root.as_ref().unwrap();
    s.sig = root.sign(crate::crypto::labels::BACKUP_SYNC, &s.signed_bytes());
    s
}

fn outbox_len(c: &mut Core, now: u64) -> usize {
    c.pending_outbox(now).unwrap().len()
}

#[test]
fn every_device_knows_the_nodes_left() {
    let (_dir, mut a, mut t, mut rng) = written();
    assert_eq!((left(&a), left(&t)), (None, None));
    a.erase_backup(NOW + 10, &mut rng).unwrap();
    pump(&mut a, &mut t, NOW + 10, &mut rng);
    for c in [&a, &t] {
        assert_eq!(left(c), Some(five_nodes()));
        let s = c.backup_status().unwrap();
        assert!(!s.enabled);
        assert_eq!(s.last_written, Some(NOW));
        assert_eq!(s.erase.unwrap().until, NOW + SLOT_RETENTION_SECS);
    }
    // Two took it, and a node that did not hold it.
    let got = a
        .record_erase(
            five_nodes(),
            vec!["node0".into(), "node1".into(), "elsewhere".into()],
            NOW + 11,
            &mut rng,
        )
        .unwrap();
    assert_eq!(got.unwrap().left, 3);
    pump(&mut a, &mut t, NOW + 11, &mut rng);
    for c in [&a, &t] {
        assert_eq!(left(c), Some(names(&[2, 3, 4])));
        assert_eq!(c.backup_status().unwrap().last_written, Some(NOW));
    }
    // The others: over, on both, with nothing left behind.
    assert_eq!(record(&mut a, &[2, 3, 4], NOW + 12, &mut rng), None);
    pump(&mut a, &mut t, NOW + 12, &mut rng);
    for c in [&a, &t] {
        let s = c.backup_status().unwrap();
        assert_eq!((s.erase, s.last_written), (None, None));
        assert!(!s.enabled && s.nodes.is_empty());
    }
}

/// The erase goes with the root: the new admin signs the deletion, and what
/// it records is what the old one shows, which has no power left.
#[test]
fn the_new_admin_finishes_the_erase() {
    let (_dir, mut a, mut t, mut rng) = written();
    let del = a.erase_backup(NOW + 10, &mut rng).unwrap();
    record(&mut a, &[0, 1], NOW + 11, &mut rng);
    a.transfer_admin(this_device(&t), NOW + 20, &mut rng)
        .unwrap();
    exchange(&mut a, &mut t, NOW + 20, &mut rng);
    assert!(t.holds_root() && !a.holds_root());
    assert_eq!(left(&a), Some(names(&[2, 3, 4])));
    assert_eq!(left(&t), Some(names(&[2, 3, 4])));
    let later = NOW + 10_000;
    assert_eq!(a.erase_due(later).unwrap(), None);
    assert!(matches!(
        a.erase_backup(later, &mut rng),
        Err(CoreError::NotAdmin)
    ));
    assert!(matches!(
        a.record_erase(five_nodes(), names(&[2]), later, &mut rng),
        Err(CoreError::NotAdmin)
    ));
    // The same deletion: signed by the same key, at the same seq.
    assert_eq!(t.erase_due(later).unwrap(), Some(del));
    record(&mut t, &[3], later, &mut rng);
    pump(&mut t, &mut a, later, &mut rng);
    assert_eq!(left(&a), Some(names(&[2, 4])));
    assert_eq!(record(&mut t, &[2, 4], later + 1, &mut rng), None);
    pump(&mut t, &mut a, later + 1, &mut rng);
    assert_eq!((left(&a), left(&t)), (None, None));
    assert_eq!(t.erase_due(later + 100_000).unwrap(), None);
}

/// The transfer and the erase cross in any order: the ack before the
/// `SyncBackup` reaches the new admin, or after.
#[test]
fn the_ack_of_the_transfer_and_the_erase_come_in_any_order() {
    for ack_first in [true, false] {
        let (_dir, mut a, mut t, mut rng) = both_admins();
        a.erase_backup(NOW + 10, &mut rng).unwrap();
        record(&mut a, &[0], NOW + 11, &mut rng);
        let mut sync = a.pending_outbox(NOW + 11).unwrap();
        sync.reverse();
        let hand_over = |t: &mut Core, rng: &mut StdRng| {
            for p in &sync {
                t.receive(p, "t", NOW + 12, rng).unwrap();
            }
        };
        if !ack_first {
            hand_over(&mut t, &mut rng);
        }
        pump(&mut t, &mut a, NOW + 12, &mut rng);
        assert!(!a.holds_root());
        if ack_first {
            assert!(t.backup_status().unwrap().enabled, "not told yet");
            hand_over(&mut t, &mut rng);
        }
        exchange(&mut a, &mut t, NOW + 13, &mut rng);
        for c in [&a, &t] {
            assert_eq!(left(c), Some(names(&[1, 2, 3, 4])), "ack first {ack_first}");
        }
        assert!(t.erase_due(NOW + 13).unwrap().is_some());
    }
}

/// Both hold the root for a moment and record answers of their own: no
/// answer is lost, whichever message comes first.
#[test]
fn answers_recorded_on_both_admins_add_up() {
    let (_dir, mut a, mut t, mut rng) = both_admins();
    a.erase_backup(NOW + 10, &mut rng).unwrap();
    let sync = a.pending_outbox(NOW + 10).unwrap();
    for p in &sync {
        t.receive(p, "t", NOW + 10, &mut rng).unwrap();
    }
    record(&mut a, &[0, 1], NOW + 11, &mut rng);
    record(&mut t, &[1, 2], NOW + 500, &mut rng);
    let from_a = a.pending_outbox(NOW + 501).unwrap();
    let from_t = t.pending_outbox(NOW + 501).unwrap();
    for p in &from_a {
        t.receive(p, "t", NOW + 501, &mut rng).unwrap();
    }
    for p in &from_t {
        a.receive(p, "t", NOW + 501, &mut rng).unwrap();
    }
    assert_eq!(left(&a), Some(names(&[3, 4])));
    assert_eq!(left(&t), Some(names(&[3, 4])));
    // The end one of them saw is the end for the other.
    record(&mut t, &[3, 4], NOW + 600, &mut rng);
    exchange(&mut a, &mut t, NOW + 600, &mut rng);
    assert_eq!((left(&a), left(&t)), (None, None));
}

/// A linked device signs nothing, and what it forges changes nothing.
#[test]
fn a_linked_device_ends_no_erase() {
    let (_dir, mut a, mut t, mut rng) = written();
    a.erase_backup(NOW + 10, &mut rng).unwrap();
    pump(&mut a, &mut t, NOW + 10, &mut rng);
    assert_eq!(t.erase_due(NOW + 10_000).unwrap(), None);
    assert!(matches!(
        t.record_erase(five_nodes(), five_nodes(), NOW + 11, &mut rng),
        Err(CoreError::NotAdmin)
    ));
    let mut forged = BackupSync {
        enabled: false,
        at: NOW + 20,
        last_written: None,
        nodes: Vec::new(),
        size_bucket: 0,
        last_error: None,
        seq: a.erase_due(NOW + 10).unwrap().map_or(0, |d| d.seq),
        sig: [0; 64],
    };
    forged.sig = t
        .device
        .sign(crate::crypto::labels::BACKUP_SYNC, &forged.signed_bytes());
    assert!(!backup::apply_sync(&a.store, &forged, NOW + 21).unwrap());
    assert_eq!(left(&a), Some(five_nodes()));
}

/// Nothing is signed while the restore has not read the backup, nor while
/// the root is locked, and nothing is asked of the person.
#[test]
fn no_retry_while_a_restore_is_pending_or_the_root_locked() {
    let (_dir, mut a, _t, mut rng) = written();
    a.erase_backup(NOW + 10, &mut rng).unwrap();
    assert!(a.erase_due(NOW + 11).unwrap().is_some());
    a.store
        .put_meta(backup::META_RESTORE_PENDING, &true)
        .unwrap();
    assert_eq!(a.erase_due(NOW + 11).unwrap(), None);
    a.store.delete_meta(backup::META_RESTORE_PENDING).unwrap();
    a.protect_root(&PROTECT).unwrap();
    a.lock_root().unwrap();
    assert_eq!(a.erase_due(NOW + 11).unwrap(), None);
    // Locked, it still says where the erase stands.
    assert_eq!(left(&a), Some(five_nodes()));
    a.unlock_root(&PROTECT, NOW + 12, &mut rng).unwrap();
    assert!(a.erase_due(NOW + 12).unwrap().is_some());
}

/// A retry that reaches nobody: the next waits, longer each time, and
/// nothing is logged nor sent. A changed contact does not end the wait; an
/// answer does.
#[test]
fn a_retry_that_changes_nothing_backs_off_in_silence() {
    let (_dir, mut a, mut t, mut rng) = written();
    a.erase_backup(NOW + 10, &mut rng).unwrap();
    exchange(&mut a, &mut t, NOW + 10, &mut rng);
    let logged = a.transparency_log(1_000).unwrap().len();
    let queued = outbox_len(&mut a, NOW + 11);
    let mut now = NOW + 11;
    let mut wait = BACKUP_RETRY_FIRST_SECS;
    for _ in 0..12 {
        assert!(a.erase_due(now).unwrap().is_some());
        assert_eq!(record(&mut a, &[], now, &mut rng).unwrap().left, 5);
        a.store
            .transaction(|tx| backup::mark_dirty(tx, now))
            .unwrap();
        assert_eq!(a.erase_due(now + wait - 1).unwrap(), None);
        now += wait;
        wait = (wait * 2).min(BACKUP_RETRY_MAX_SECS);
    }
    assert_eq!(a.transparency_log(1_000).unwrap().len(), logged);
    assert_eq!(outbox_len(&mut a, now), queued);
    // One answers: the others are asked again soon.
    assert_eq!(record(&mut a, &[4], now, &mut rng).unwrap().left, 4);
    assert_eq!(a.erase_due(now + 59).unwrap(), None);
    assert!(a.erase_due(now + 60).unwrap().is_some());
}

/// "Retry erasing" sends the same deletion: nothing new to log or to tell.
#[test]
fn a_retry_by_hand_is_the_same_deletion() {
    let (_dir, mut a, mut t, mut rng) = written();
    let del = a.erase_backup(NOW + 10, &mut rng).unwrap();
    exchange(&mut a, &mut t, NOW + 10, &mut rng);
    let logged = a.transparency_log(1_000).unwrap().len();
    record(&mut a, &[], NOW + 11, &mut rng);
    // Not held back by the back-off.
    assert_eq!(a.erase_backup(NOW + 100_000, &mut rng).unwrap(), del);
    assert_eq!(a.transparency_log(1_000).unwrap().len(), logged);
    assert_eq!(outbox_len(&mut a, NOW + 11), 0);
}

/// 90 days after the last write the nodes dropped the copy: the erase is
/// over on each device by itself, a linked one whose admin was wiped too.
#[test]
fn the_erase_ends_when_the_nodes_dropped_the_copy() {
    let (_dir, mut a, mut t, mut rng) = written();
    a.erase_backup(NOW + 86_400, &mut rng).unwrap();
    pump(&mut a, &mut t, NOW + 86_400, &mut rng);
    let end = NOW + SLOT_RETENTION_SECS;
    for c in [&mut a, &mut t] {
        c.expire_due(end - 1).unwrap();
        assert_eq!(left(c), Some(five_nodes()));
    }
    assert!(a.erase_due(end - 1).unwrap().is_some());
    assert_eq!(a.erase_due(end).unwrap(), None);
    // The admin wiped: the tablet ends it all the same.
    drop(a);
    t.expire_due(end).unwrap();
    let s = t.backup_status().unwrap();
    assert_eq!((s.erase, s.last_written, s.nodes.len()), (None, None, 0));
}

/// No date of the last write, or a later one that failed and may have
/// reached a node: 90 days from the erase, the latest it can be.
#[test]
fn without_a_sure_date_the_erase_lasts_from_its_own() {
    let (_dir, mut a, _t, mut rng) = written();
    a.record_backup_failed(BackupError::Unreachable, NOW + 50)
        .unwrap();
    a.erase_backup(NOW + 100, &mut rng).unwrap();
    let until = |c: &Core| c.backup_status().unwrap().erase.unwrap().until;
    assert_eq!(until(&a), NOW + 100 + SLOT_RETENTION_SECS);
    let (_dir, mut a, _t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    a.erase_backup(NOW + 100, &mut rng).unwrap();
    assert_eq!(until(&a), NOW + 100 + SLOT_RETENTION_SECS);
    // Partial: the write and its date are known.
    let (_dir, mut a, _t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    let w = a.backup_due(NOW).unwrap().unwrap();
    a.record_backup_written(
        w.seq,
        w.generation,
        names(&[0]),
        w.size_bucket,
        NOW,
        &mut rng,
    )
    .unwrap();
    a.erase_backup(NOW + 100, &mut rng).unwrap();
    assert_eq!(until(&a), NOW + SLOT_RETENTION_SECS);
}

/// The nodes of a backup restored or never confirmed are not known: those
/// asked for the deletion are the ones to wait for.
#[test]
fn an_erase_without_known_nodes_waits_for_those_asked() {
    let (_dir, mut a, mut t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    a.erase_backup(NOW + 1, &mut rng).unwrap();
    // No network: nobody asked, still pending, on both.
    let got = a
        .record_erase(Vec::new(), Vec::new(), NOW + 2, &mut rng)
        .unwrap();
    assert_eq!(got.unwrap().left, 0);
    pump(&mut a, &mut t, NOW + 2, &mut rng);
    assert_eq!(t.backup_status().unwrap().erase.unwrap().left, 0);
    assert_eq!(
        record(&mut a, &[0, 1, 2], NOW + 100, &mut rng)
            .unwrap()
            .left,
        2
    );
    pump(&mut a, &mut t, NOW + 100, &mut rng);
    assert_eq!(left(&t), Some(names(&[3, 4])));
    assert_eq!(record(&mut a, &[3, 4], NOW + 200, &mut rng), None);
    pump(&mut a, &mut t, NOW + 200, &mut rng);
    assert_eq!((left(&a), left(&t)), (None, None));
}

/// Turned on again: the pending erase is over on both devices, and an answer
/// that comes late, or a deletion under way, changes nothing.
#[test]
fn turning_the_backup_on_again_ends_the_erase_everywhere() {
    let (_dir, mut a, mut t, mut rng) = written();
    a.erase_backup(NOW + 10, &mut rng).unwrap();
    record(&mut a, &[0], NOW + 11, &mut rng);
    pump(&mut a, &mut t, NOW + 11, &mut rng);
    let under_way = a.erase_due(NOW + 100).unwrap().unwrap();
    a.enable_backup(NOW + 101, &mut rng).unwrap();
    assert_eq!(record(&mut a, &[1], NOW + 102, &mut rng), None);
    assert_eq!(a.erase_due(NOW + 10_000).unwrap(), None);
    // Due at once, above the deletion, whatever was written before.
    let again = write_backup(&mut a, NOW + 103, &mut rng);
    assert!(again.seq > under_way.seq);
    pump(&mut a, &mut t, NOW + 103, &mut rng);
    for c in [&a, &t] {
        let s = c.backup_status().unwrap();
        assert!(s.enabled && s.erase.is_none());
        assert_eq!((s.nodes, s.last_written), (five_nodes(), Some(NOW + 103)));
    }
}

/// The same with two admins: the new one turns the backup on, the old one,
/// not told yet, goes on erasing. Its deletions are all below the new write,
/// and what it records does not turn the backup off.
#[test]
fn a_late_retry_on_the_other_admin_never_removes_the_new_backup() {
    let (_dir, mut a, mut t, mut rng) = both_admins();
    a.erase_backup(NOW + 10, &mut rng).unwrap();
    for p in a.pending_outbox(NOW + 10).unwrap() {
        t.receive(&p, "t", NOW + 10, &mut rng).unwrap();
    }
    // In the same second as the erase: the worst for the dates.
    t.enable_backup(NOW + 10, &mut rng).unwrap();
    let again = write_backup(&mut t, NOW + 11, &mut rng);
    let mut late = Vec::new();
    for (i, at) in [(0, NOW + 12), (1, NOW + 80), (2, NOW + 90_000)] {
        late.push(a.erase_due(at).unwrap().unwrap());
        late.push(a.erase_backup(at, &mut rng).unwrap());
        record(&mut a, &[i], at, &mut rng);
    }
    assert!(late.iter().all(|d| d.seq < again.seq));
    // The messages cross, the old admin's last.
    let from_t = t.pending_outbox(NOW + 90_001).unwrap();
    for p in a.pending_outbox(NOW + 90_001).unwrap() {
        t.receive(&p, "t", NOW + 90_001, &mut rng).unwrap();
    }
    assert!(t.backup_status().unwrap().enabled);
    for p in from_t {
        let _ = a.receive(&p, "t", NOW + 90_001, &mut rng);
    }
    let s = a.backup_status().unwrap();
    assert!(s.enabled && s.erase.is_none(), "{s:?}");
    assert_eq!(a.erase_due(NOW + 200_000).unwrap(), None);
}

/// A device linked while an erase is pending is told, and so is one that
/// takes the root.
#[test]
fn a_device_linked_meanwhile_knows() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(78);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    a.enable_backup(NOW, &mut rng).unwrap();
    write_backup(&mut a, NOW, &mut rng);
    a.erase_backup(NOW + 1, &mut rng).unwrap();
    let offer = a.link_offer(NOW + 2, &mut rng).unwrap();
    let path = dir.path().join("t");
    let (mut t, req) = Core::begin_link(&path, &[2; 32], &offer, "t", NOW + 2, &mut rng).unwrap();
    let out = a.link_device(&req, false, NOW + 2, &mut rng).unwrap();
    t.finish_link(&out.bundle, None, NOW + 2).unwrap();
    pump(&mut a, &mut t, NOW + 3, &mut rng);
    assert_eq!(left(&t), Some(five_nodes()));
}

/// An erase left pending by an earlier version, known on one device only.
#[test]
fn an_erase_of_an_earlier_version_goes_on() {
    let (dir, mut a, mut t, mut rng) = written();
    // As it left the state: off and empty, the nodes under its own key.
    a.store
        .transaction(|tx| {
            tx.put_meta("backup_enabled", &false)?;
            tx.put_meta("backup_state_at", &(NOW + 10))?;
            tx.delete_meta("backup_last_written")?;
            tx.put_meta("backup_nodes", &Vec::<String>::new())?;
            tx.put_meta("backup_erase", &(five_nodes(), names(&[0, 1])))
        })
        .unwrap();
    drop(a);
    let open = || Core::open(&dir.path().join("a"), &[1; 32], NOW + 20).unwrap();
    let a = open();
    assert_eq!(left(&a), Some(names(&[2, 3, 4])));
    let until = a.backup_status().unwrap().erase.unwrap().until;
    assert_eq!(until, NOW + 10 + SLOT_RETENTION_SECS, "from the erase");
    // Once only.
    drop(a);
    let mut a = open();
    assert_eq!(left(&a), Some(names(&[2, 3, 4])));
    // It goes with the root, though nothing was recorded meanwhile.
    a.transfer_admin(this_device(&t), NOW + 30, &mut rng)
        .unwrap();
    exchange(&mut a, &mut t, NOW + 30, &mut rng);
    assert_eq!(left(&t), Some(names(&[2, 3, 4])));
    record(&mut t, &[2, 3, 4], NOW + 40, &mut rng);
    pump(&mut t, &mut a, NOW + 40, &mut rng);
    assert_eq!((left(&a), left(&t)), (None, None));
}

/// What an earlier version sends: an erase with no nodes (over, as it was
/// told until now), and a backup turned on with the date and nodes it was
/// given while off.
#[test]
fn an_earlier_version_never_turns_the_backup_on_by_mistake() {
    let (_dir, mut a, mut t, mut rng) = written();
    let from_old = |a: &Core, enabled, at, last_written, nodes, seq| {
        signed(
            a,
            BackupSync {
                enabled,
                at,
                last_written,
                nodes,
                size_bucket: 0,
                last_error: None,
                seq,
                sig: [0; 64],
            },
        )
    };
    let seq = a.erase_backup(NOW + 10, &mut rng).unwrap().seq;
    pump(&mut a, &mut t, NOW + 10, &mut rng);
    // It dates each state after the one it was told.
    let told = t.store.get_meta::<u64>("backup_state_at").unwrap().unwrap();
    let off = from_old(&a, false, told + 1, None, Vec::new(), seq + 1);
    assert!(backup::apply_sync(&t.store, &off, NOW + 20).unwrap());
    assert_eq!(left(&t), None);
    assert!(!t.backup_status().unwrap().enabled);
    let on = from_old(&a, true, told + 2, Some(NOW), names(&[3]), seq + 1);
    assert!(backup::apply_sync(&t.store, &on, NOW + 30).unwrap());
    let s = t.backup_status().unwrap();
    assert!(s.enabled && s.erase.is_none());
}

/// The administrator leaves once the root is handed over: the device that
/// stays ends the erase.
#[test]
fn the_erase_outlives_the_admin_that_left() {
    let (_dir, mut a, mut t, mut rng) = written();
    a.erase_backup(NOW + 10, &mut rng).unwrap();
    record(&mut a, &[0], NOW + 11, &mut rng);
    a.transfer_and_leave(this_device(&t), NOW + 20, &mut rng)
        .unwrap();
    exchange(&mut a, &mut t, NOW + 20, &mut rng);
    assert_eq!(t.my_devices().len(), 1);
    assert!(a.removed().unwrap().is_some());
    assert_eq!(left(&t), Some(names(&[1, 2, 3, 4])));
    assert!(t.erase_due(NOW + 30).unwrap().is_some());
    assert_eq!(record(&mut t, &[1, 2, 3, 4], NOW + 30, &mut rng), None);
    assert_eq!(left(&t), None);
}

/// Turned off while a write is under way: the nodes that took it are asked
/// for the deletion too, which covers it. One that failed changes nothing.
#[test]
fn a_write_under_way_is_erased_too() {
    let (_dir, mut a, mut t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    let w = a.backup_due(NOW).unwrap().unwrap();
    let del = a.erase_backup(NOW + 1, &mut rng).unwrap();
    a.record_backup_written(
        w.seq,
        w.generation,
        names(&[0, 1]),
        w.size_bucket,
        NOW + 2,
        &mut rng,
    )
    .unwrap();
    assert_eq!(left(&a), Some(names(&[0, 1])));
    a.record_backup_failed(BackupError::Unreachable, NOW + 3)
        .unwrap();
    // At the seq of the deletion sent before the write was known, or above.
    let again = a.erase_due(NOW + 4).unwrap().unwrap();
    assert!(again.seq > w.seq && again.seq >= del.seq);
    exchange(&mut a, &mut t, NOW + 4, &mut rng);
    assert_eq!(left(&t), Some(names(&[0, 1])));
}

/// The nodes, as they treat a slot (`barking-node`): a write must be above
/// what they hold, a deletion at it or above.
#[derive(Default)]
struct Nodes(HashMap<String, (u64, bool)>);

impl Nodes {
    fn put(&mut self, on: &[String], seq: u64) -> Vec<String> {
        let took = |n: &&String| self.0.get(*n).is_none_or(|(held, _)| seq > *held);
        let taken: Vec<String> = on.iter().filter(took).cloned().collect();
        for n in &taken {
            self.0.insert(n.clone(), (seq, true));
        }
        taken
    }

    /// Those that took the deletion or hold nothing.
    fn delete(&mut self, on: &[String], seq: u64) -> Vec<String> {
        let mut taken = Vec::new();
        for n in on {
            match self.0.get(n) {
                Some((held, _)) if seq < *held => continue,
                Some(_) => drop(self.0.insert(n.clone(), (seq, false))),
                None => {}
            }
            taken.push(n.clone());
        }
        taken
    }

    /// The nodes that hold a copy, and its seq.
    fn holding(&self) -> Vec<(String, u64)> {
        let mut held: Vec<_> = self
            .0
            .iter()
            .filter(|(_, (_, live))| *live)
            .map(|(n, (seq, _))| (n.clone(), *seq))
            .collect();
        held.sort();
        held
    }
}

/// Where the new admin writes: some of the nodes of the old one, and others.
fn far() -> Vec<String> {
    names(&[3, 4, 5, 6, 7])
}

/// A handover not acked yet: A and T both hold the root, U is linked. The
/// clock of A is `skew` seconds off.
struct Handover {
    _dir: TempDir,
    a: Core,
    t: Core,
    u: Core,
    rng: StdRng,
    nodes: Nodes,
    skew: i64,
}

/// The databases of a handover, made once and copied for each case.
struct Ready {
    dir: TempDir,
    seq: u64,
}

const DEVICES: [(&str, [u8; 32]); 3] = [("a", [1; 32]), ("t", [2; 32]), ("u", [3; 32])];

impl Ready {
    fn new() -> Ready {
        let (dir, mut a, mut t, mut rng) = linked();
        let offer = a.link_offer(NOW, &mut rng).unwrap();
        let path = dir.path().join("u");
        let (mut u, req) = Core::begin_link(&path, &[3; 32], &offer, "u", NOW, &mut rng).unwrap();
        let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
        u.finish_link(&out.bundle, None, NOW).unwrap();
        a.enable_backup(NOW, &mut rng).unwrap();
        let seq = write_backup(&mut a, NOW, &mut rng).seq;
        for _ in 0..4 {
            let sent = [&mut a, &mut t, &mut u].map(|c| c.pending_outbox(NOW).unwrap());
            for c in [&mut a, &mut t, &mut u] {
                hear(c, &sent.concat(), NOW, &mut rng);
            }
        }
        a.transfer_admin(this_device(&t), NOW + 1, &mut rng)
            .unwrap();
        let sent = a.pending_outbox(NOW + 1).unwrap();
        hear(&mut t, &sent, NOW + 1, &mut rng);
        hear(&mut u, &sent, NOW + 1, &mut rng);
        assert!(a.holds_root() && t.holds_root() && !u.holds_root());
        assert_eq!(u.backup_status().unwrap().nodes, five_nodes());
        Ready { dir, seq }
    }

    fn start(&self, skew: i64) -> Handover {
        let dir = tempfile::tempdir().unwrap();
        for f in std::fs::read_dir(self.dir.path()).unwrap() {
            let f = f.unwrap();
            std::fs::copy(f.path(), dir.path().join(f.file_name())).unwrap();
        }
        let [a, t, u] =
            DEVICES.map(|(name, key)| Core::open(&dir.path().join(name), &key, NOW + 1).unwrap());
        let mut nodes = Nodes::default();
        assert_eq!(nodes.put(&five_nodes(), self.seq), five_nodes());
        Handover {
            _dir: dir,
            a,
            t,
            u,
            rng: StdRng::seed_from_u64(79),
            nodes,
            skew,
        }
    }
}

impl Handover {
    /// `at` on the clock of A.
    fn a_at(&self, at: u64) -> u64 {
        at.saturating_add_signed(self.skew)
    }

    /// A (or T) erases; of the nodes it asks, those in `reached` answer.
    fn erases(&mut self, by_a: bool, at: u64, reached: &[usize]) {
        let at = if by_a { self.a_at(at) } else { at };
        let c = if by_a { &mut self.a } else { &mut self.t };
        let asked = c.backup_status().unwrap().nodes;
        let del = c.erase_backup(at, &mut self.rng).unwrap();
        let reached: Vec<String> = names(reached);
        let on: Vec<String> = asked
            .iter()
            .filter(|n| reached.contains(n))
            .cloned()
            .collect();
        let taken = self.nodes.delete(&on, del.seq);
        c.record_erase(asked, taken, at, &mut self.rng).unwrap();
    }

    /// The automatic write of T (of A: `by_a`), due, sent to `on`.
    fn writes(&mut self, by_a: bool, at: u64, on: &[String]) {
        let at = if by_a { self.a_at(at) } else { at };
        let c = if by_a { &mut self.a } else { &mut self.t };
        c.store
            .transaction(|tx| backup::mark_dirty(tx, NOW))
            .unwrap();
        // Not due by a clock that is behind.
        let Some(w) = c.backup_due(at).unwrap() else {
            assert!(self.skew < 0, "no automatic write");
            return;
        };
        let on = self.nodes.put(on, w.seq);
        c.record_backup_written(w.seq, w.generation, on, w.size_bucket, at, &mut self.rng)
            .unwrap();
    }

    /// A device that holds the root sends the pending deletion again, and
    /// every node asked answers.
    fn retries(&mut self, by_a: bool, at: u64) {
        let at = if by_a { self.a_at(at) } else { at };
        let c = if by_a { &mut self.a } else { &mut self.t };
        let Some(del) = c.erase_due(at).unwrap() else {
            return;
        };
        let mut asked = c.backup_status().unwrap().nodes;
        if asked.is_empty() {
            asked = far();
        }
        let taken = self.nodes.delete(&asked, del.seq);
        c.record_erase(asked, taken, at, &mut self.rng).unwrap();
    }

    /// Every message still to deliver, heard by all, `reverse`: the last
    /// first.
    fn exchange(&mut self, at: u64, reverse: bool) {
        let a_at = self.a_at(at);
        for _ in 0..4 {
            let mut sent = self.a.pending_outbox(a_at).unwrap();
            sent.extend(self.t.pending_outbox(at).unwrap());
            sent.extend(self.u.pending_outbox(at).unwrap());
            if sent.is_empty() {
                return;
            }
            if reverse {
                sent.reverse();
            }
            hear(&mut self.a, &sent, a_at, &mut self.rng);
            hear(&mut self.t, &sent, at, &mut self.rng);
            hear(&mut self.u, &sent, at, &mut self.rng);
        }
    }

    fn all(&self) -> [(&str, &Core); 3] {
        [("a", &self.a), ("t", &self.t), ("u", &self.u)]
    }
}

/// `c` receives those of `sent` that are for it.
fn hear(c: &mut Core, sent: &[Vec<u8>], now: u64, rng: &mut StdRng) {
    for p in sent {
        let _ = c.receive(p, "t", now, rng);
    }
}

/// Clocks of the old admin: right, and off both ways, up to what a message
/// may be (a day).
const SKEWS: [i64; 3] = [0, -20 * 3_600, 20 * 3_600];

/// The old admin erases while the new one, not told yet, writes by itself,
/// once or several times, before the erase or after, or fails to: the erase
/// stands on every device, in any order of the messages, and it is over only
/// once no node holds a copy.
#[test]
fn an_automatic_write_never_beats_an_erase() {
    // `w`: T writes, `v`: on other nodes, `f`: its write fails, `e`: A erases, `g`: its write fails, `h`: it hears of the last write, `r`:
    // it asks the nodes it knows of again. `W`, `E`: A writes, T erases.
    let stories = [
        "ew", "we", "ewr", "ewww", "wew", "wwe", "ef", "wef", "fwe", "wwwwwwe", "gew", "ewhrv",
        "WE", "EW", "WWE", "EWW", "gE",
    ];
    // The messages the last first or not, who asks the nodes first, the time
    // between two steps (within a step of the seq clock, or beyond), and the
    // nodes that take the first deletion.
    let orders = [
        (false, true, 3_601, &[0, 1][..]),
        (true, false, 3_601, &[0, 1, 2, 3, 4]),
        (false, false, 3_601, &[0, 1, 2, 3, 4]),
        (false, false, 7 * 3_600, &[0, 1, 2, 3, 4]),
        (true, true, 7 * 3_600, &[0, 1]),
    ];
    let ready = Ready::new();
    for skew in SKEWS {
        for story in stories {
            for (reverse, a_first, gap, reached) in orders {
                let case = format!("{story} {skew} {reached:?} {reverse} {a_first} {gap}");
                let mut h = ready.start(skew);
                let mut at = NOW + 30_000;
                for step in story.chars() {
                    match step {
                        'e' => h.erases(true, at, reached),
                        'w' => h.writes(false, at, &far()),
                        'v' => h.writes(false, at, &names(&[8, 9])),
                        'W' => h.writes(true, at, &far()),
                        'E' => h.erases(false, at, reached),
                        'g' => {
                            let at = h.a_at(at);
                            h.a.record_backup_failed(BackupError::Unreachable, at)
                                .unwrap();
                        }
                        'h' => {
                            let (sent, at) = (h.t.pending_outbox(at).unwrap(), h.a_at(at));
                            // The last message, one packet for each device: without
                            // the ack of the transfer, sent before.
                            hear(&mut h.a, &sent[sent.len() - 2..], at, &mut h.rng);
                            assert!(h.a.holds_root());
                            let known = h.a.backup_status().unwrap().nodes;
                            assert!(known.contains(&"node5".into()), "not heard, {case}");
                        }
                        'f' => {
                            h.t.record_backup_failed(BackupError::Unreachable, at)
                                .unwrap()
                        }
                        _ => h.retries(true, at),
                    }
                    at += gap;
                }
                h.exchange(at, reverse);
                for (who, c) in h.all() {
                    assert!(!c.backup_status().unwrap().enabled, "{who} on, {case}");
                }
                // Whoever may ask the nodes knows all that hold a copy.
                for c in [&h.a, &h.t].into_iter().filter(|c| c.holds_root()) {
                    let left = c.backup_status().unwrap().nodes;
                    for (n, _) in h.nodes.holding() {
                        assert!(left.contains(&n), "{n} forgotten, {case}");
                    }
                }
                for i in 0..3 {
                    at += 7 * 3_600;
                    h.retries(a_first == (i % 2 == 0), at);
                    h.exchange(at, reverse);
                }
                assert_eq!(h.nodes.holding(), [], "{case}");
                for (who, c) in h.all() {
                    let s = c.backup_status().unwrap();
                    assert!(!s.enabled, "{who} on, {case}");
                    assert_eq!((s.erase, s.last_written), (None, None), "{who}, {case}");
                }
            }
        }
    }
}

/// The reverse: the new admin hears of the erase and the person turns the
/// backup on there. Whatever the old admin has heard of and sends since, the
/// new backup stays on its nodes, and on every device.
#[test]
fn no_late_deletion_removes_a_backup_turned_on_by_hand() {
    let ready = Ready::new();
    for skew in SKEWS {
        for story in ["e", "ew", "we", "eww", "wwe", "wwew", "ef", "wef"] {
            for heard in 0..4 {
                let case = format!("{story} {skew} {heard}");
                let mut h = ready.start(skew);
                let mut at = NOW + 30_000;
                for step in story.chars() {
                    match step {
                        'e' => h.erases(true, at, &[0]),
                        'w' => h.writes(false, at, &far()),
                        _ => {
                            h.t.record_backup_failed(BackupError::Unreachable, at)
                                .unwrap()
                        }
                    }
                    at += 7 * 3_600;
                }
                let from_a = h.a.pending_outbox(h.a_at(at)).unwrap();
                let before = h.t.pending_outbox(at).unwrap();
                hear(&mut h.t, &from_a, at, &mut h.rng);
                assert!(!h.t.backup_status().unwrap().enabled, "{case}");
                h.t.enable_backup(at, &mut h.rng).unwrap();
                // All that the old admin may hear of the writes before.
                let a_at = h.a_at(at);
                match heard {
                    0 => {}
                    1 => hear(&mut h.a, &before, a_at, &mut h.rng),
                    2 => hear(&mut h.a, &before[..before.len() / 2], a_at, &mut h.rng),
                    _ => {
                        let mut last_first = before.clone();
                        last_first.reverse();
                        hear(&mut h.a, &last_first, a_at, &mut h.rng);
                    }
                }
                let w = h.t.backup_due(at).unwrap().expect("at once");
                let on = h.nodes.put(&far(), w.seq);
                assert_eq!(on, far(), "refused by a node, {case}");
                h.t.record_backup_written(w.seq, w.generation, on, w.size_bucket, at, &mut h.rng)
                    .unwrap();
                // The old admin goes on, asking the nodes of the new write too.
                for wait in [0, 60, 7 * 3_600] {
                    let a_at = h.a_at(at + wait);
                    if let Some(del) = h.a.erase_due(a_at).unwrap() {
                        assert!(del.seq < w.seq, "{case}");
                        let taken = h.nodes.delete(&far(), del.seq);
                        h.a.record_erase(far(), taken, a_at, &mut h.rng).unwrap();
                    }
                }
                h.exchange(at + 8 * 3_600, heard % 2 == 0);
                for n in far() {
                    assert!(h.nodes.holding().contains(&(n, w.seq)), "{case}");
                }
                for (who, c) in h.all() {
                    let s = c.backup_status().unwrap();
                    assert!(s.enabled && s.erase.is_none(), "{who}, {case}: {s:?}");
                    assert_eq!(s.nodes, far(), "{who}, {case}");
                }
            }
        }
    }
}

/// The new admin has begun to erase its own write when it hears, late, that
/// the erase is over for the old one, which never knew of that write: it is
/// not over.
#[test]
fn an_end_told_without_my_write_does_not_end_the_erase() {
    let (_dir, mut a, mut t, mut rng) = both_admins();
    let at = NOW + 30_000;
    t.store
        .transaction(|tx| backup::mark_dirty(tx, NOW))
        .unwrap();
    let w = t.backup_due(at).unwrap().unwrap();
    t.record_backup_written(w.seq, w.generation, far(), w.size_bucket, at, &mut rng)
        .unwrap();
    a.erase_backup(at, &mut rng).unwrap();
    pump(&mut a, &mut t, at, &mut rng);
    t.record_erase(five_nodes(), five_nodes(), at + 1, &mut rng)
        .unwrap();
    assert_eq!(left(&t), Some(names(&[5, 6, 7])));
    assert_eq!(record(&mut a, &[0, 1, 2, 3, 4], at + 2, &mut rng), None);
    pump(&mut a, &mut t, at + 2, &mut rng);
    assert_eq!(left(&t), Some(names(&[5, 6, 7])));
    exchange(&mut a, &mut t, at + 3, &mut rng);
    assert_eq!(left(&a), Some(names(&[5, 6, 7])));
}

/// What `c` has queued since `before`.
fn queued_since(c: &mut Core, before: &[Vec<u8>], now: u64) -> Vec<Vec<u8>> {
    let mut sent = c.pending_outbox(now).unwrap();
    sent.retain(|p| !before.contains(p));
    sent
}

/// The new admin writes, then erases; the old one misses the write and hears
/// the erase, an answer to it, then the ack of the transfer: it follows the
/// erase and gives the root up.
#[test]
fn an_answer_heard_before_the_ack_does_not_hold_the_root() {
    // Pending, then over.
    for taken in [&[3, 4][..], &[3, 4, 5, 6, 7]] {
        let (_dir, mut a, mut t, mut rng) = both_admins();
        let at = NOW + 30_000;
        let ack = t.pending_outbox(at).unwrap();
        t.store
            .transaction(|tx| backup::mark_dirty(tx, NOW))
            .unwrap();
        let w = t.backup_due(at).unwrap().unwrap();
        t.record_backup_written(w.seq, w.generation, far(), w.size_bucket, at, &mut rng)
            .unwrap();
        let before = t.pending_outbox(at).unwrap();
        t.erase_backup(at + 1, &mut rng).unwrap();
        t.record_erase(far(), names(taken), at + 2, &mut rng)
            .unwrap();
        let told = queued_since(&mut t, &before, at + 2);
        assert_eq!(told.len(), 2, "the erase, the answer");
        for p in told.iter().chain(&ack) {
            a.receive(p, "t", at + 3, &mut rng).unwrap();
        }
        assert!(!a.holds_root(), "{taken:?}");
        assert_eq!(left(&a), left(&t), "{taken:?}");
    }
}

/// The old admin used several seqs the new one never heard of, writes and
/// failed ones, when the person erases and turns the backup on again there.
/// It hears of the erase only: its deletion stays below the new write.
#[test]
fn a_deletion_above_unheard_seqs_stays_below_the_new_backup() {
    let (_dir, mut a, mut t, mut rng) = both_admins();
    let mut at = NOW + 30_000;
    for _ in 0..3 {
        a.store
            .transaction(|tx| backup::mark_dirty(tx, NOW))
            .unwrap();
        write_backup(&mut a, at, &mut rng);
        for _ in 0..8 {
            a.record_backup_failed(BackupError::Unreachable, at)
                .unwrap();
        }
        at += 3_601;
    }
    let before = t.pending_outbox(at).unwrap();
    t.erase_backup(at, &mut rng).unwrap();
    let told = queued_since(&mut t, &before, at);
    t.enable_backup(at, &mut rng).unwrap();
    let again = write_backup(&mut t, at, &mut rng);
    for p in &told {
        a.receive(p, "t", at, &mut rng).unwrap();
    }
    let first = a.erase_due(at).unwrap().unwrap();
    record(&mut a, &[0], at, &mut rng);
    let later = a.erase_due(at + 60).unwrap().unwrap();
    for late in [first, later] {
        assert!(late.seq < again.seq, "{} {}", late.seq, again.seq);
    }
    exchange(&mut a, &mut t, at + 61, &mut rng);
    for c in [&a, &t] {
        assert!(c.backup_status().unwrap().enabled);
    }
}

/// From the highest seq another device can tell (`MAX_SEQ_LEAD_SECS`, 30
/// days ahead), a hundred times off and on moves the writes by less than a
/// day: far from what the nodes refuse (`SLOT_SEQ_MAX_LEAD_SECS`).
#[test]
fn turning_on_and_off_keeps_the_seq_near_the_cap() {
    let (_dir, mut a, _t, mut rng) = written();
    let far_ahead = BackupSync {
        enabled: true,
        at: NOW + 1,
        last_written: Some(NOW),
        nodes: five_nodes(),
        size_bucket: 0,
        last_error: None,
        seq: u64::MAX,
        sig: [0; 64],
    };
    backup::apply_sync(&a.store, &signed(&a, far_ahead), NOW + 1).unwrap();
    for _ in 0..100 {
        a.erase_backup(NOW + 1, &mut rng).unwrap();
        a.enable_backup(NOW + 1, &mut rng).unwrap();
    }
    let w = a.backup_due(NOW + 1).unwrap().unwrap();
    let ahead = w.seq - (NOW + 1);
    assert!((30 * 86_400..31 * 86_400).contains(&ahead), "{ahead}");
}

/// The same while a write of the old admin was under way when it erased: it
/// learns of the nodes of that write, and raises its deletion above it, once
/// the new admin has turned the backup on.
#[test]
fn a_deletion_raised_for_a_write_under_way_stays_below_the_new_backup() {
    let (_dir, mut a, mut t, mut rng) = both_admins();
    let at = NOW + 30_000;
    a.store
        .transaction(|tx| backup::mark_dirty(tx, NOW))
        .unwrap();
    let w = a.backup_due(at).unwrap().unwrap();
    let del = a.erase_backup(at, &mut rng).unwrap();
    pump(&mut a, &mut t, at, &mut rng);
    t.enable_backup(at, &mut rng).unwrap();
    let again = write_backup(&mut t, at, &mut rng);
    a.record_backup_written(
        w.seq,
        w.generation,
        names(&[7]),
        w.size_bucket,
        at,
        &mut rng,
    )
    .unwrap();
    let raised = a.erase_due(at).unwrap().unwrap();
    assert!(del.seq < raised.seq, "{} {}", del.seq, raised.seq);
    assert!(raised.seq < again.seq, "{} {}", raised.seq, again.seq);
    exchange(&mut a, &mut t, at, &mut rng);
    for c in [&a, &t] {
        let s = c.backup_status().unwrap();
        assert!(s.enabled && s.erase.is_none());
    }
}

/// Both erase, one after a write the other had not heard of: off on every
/// device, the nodes of that write are all asked, and it ends everywhere.
#[test]
fn an_erase_on_each_admin_ends_everywhere() {
    let ready = Ready::new();
    for gap in [3_601, 7 * 3_600] {
        for reverse in [false, true] {
            let mut h = ready.start(0);
            let mut at = NOW + 30_000;
            h.writes(false, at, &far());
            at += gap;
            h.t.erase_backup(at, &mut h.rng).unwrap();
            at += gap;
            h.erases(true, at, &[0, 1, 2]);
            h.exchange(at, reverse);
            let left = h.t.backup_status().unwrap().nodes;
            for (n, _) in h.nodes.holding() {
                assert!(left.contains(&n), "{n} forgotten, {gap} {reverse}");
            }
            for _ in 0..3 {
                at += 7 * 3_600;
                h.retries(false, at);
                h.exchange(at, reverse);
            }
            assert_eq!(h.nodes.holding(), []);
            for (who, c) in h.all() {
                let s = c.backup_status().unwrap();
                assert!(!s.enabled && s.erase.is_none(), "{who}, {gap} {reverse}");
            }
        }
    }
}

/// Two states of the same date: the erase stands, on both.
#[test]
fn at_the_same_date_the_erase_stands() {
    let (_dir, a, t, _rng) = written();
    let state = |enabled, last_written, nodes, seq| {
        let s = BackupSync {
            enabled,
            at: NOW + 50,
            last_written,
            nodes,
            size_bucket: 0,
            last_error: None,
            seq,
            sig: [0; 64],
        };
        signed(&a, s)
    };
    // The seq after that of the write both know of.
    let seq = a.backup_due(NOW + 40 * 86_400).unwrap().unwrap().seq;
    let seq = seq + seq % 2;
    let off = state(false, Some(NOW), names(&[0]), seq);
    let on = state(true, Some(NOW + 40), names(&[7]), seq);
    for (c, order) in [(&a, [&off, &on]), (&t, [&on, &off])] {
        for s in order {
            backup::apply_sync(&c.store, s, NOW + 60).unwrap();
        }
        assert_eq!(left(c), Some(names(&[0, 7])));
    }
}

/// An earlier version kept its erase on the admin. Handed over since, the
/// former admin has no say in it: what the new one told stands.
#[test]
fn a_former_admin_does_not_bring_an_old_erase_back() {
    let (dir, mut a, mut t, mut rng) = both_admins();
    exchange(&mut a, &mut t, NOW + 2, &mut rng);
    assert!(!a.holds_root());
    t.erase_backup(NOW + 10, &mut rng).unwrap();
    record(&mut t, &[0, 1, 2, 3, 4], NOW + 11, &mut rng);
    exchange(&mut a, &mut t, NOW + 12, &mut rng);
    let old = (five_nodes(), names(&[0, 1]));
    a.store.put_meta("backup_erase", &old).unwrap();
    drop(a);
    let a = Core::open(&dir.path().join("a"), &[1; 32], NOW + 20).unwrap();
    assert_eq!((left(&a), left(&t)), (None, None));
    assert_eq!(
        a.store
            .get_meta::<(Vec<String>, Vec<String>)>("backup_erase")
            .unwrap(),
        None
    );
}

/// The date of the last write is capped as the others: a clock a year ahead
/// does not keep the erase pending for a year.
#[test]
fn a_last_write_far_ahead_is_capped() {
    let (_dir, a, t, _rng) = written();
    let s = BackupSync {
        enabled: false,
        at: NOW + 10,
        last_written: Some(NOW + 365 * 86_400),
        nodes: names(&[0]),
        size_bucket: 0,
        last_error: None,
        seq: u64::MAX,
        sig: [0; 64],
    };
    assert!(backup::apply_sync(&t.store, &signed(&a, s), NOW + 10).unwrap());
    let until = t.backup_status().unwrap().erase.unwrap().until;
    assert_eq!(until, NOW + 10 + 30 * 86_400 + SLOT_RETENTION_SECS);
}
