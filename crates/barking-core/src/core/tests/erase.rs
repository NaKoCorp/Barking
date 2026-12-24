//! An erase of the contacts backup that some nodes did not take yet: it is
//! known on every device of the account, goes with the root, is tried again
//! by itself and ends.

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
    let off = from_old(&a, false, NOW + 20, None, Vec::new(), seq + 1);
    assert!(backup::apply_sync(&t.store, &off, NOW + 20).unwrap());
    assert_eq!(left(&t), None);
    assert!(!t.backup_status().unwrap().enabled);
    let on = from_old(&a, true, NOW + 30, Some(NOW), names(&[3]), seq + 1);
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
    assert!(del.seq >= w.seq);
    assert_eq!(a.erase_due(NOW + 4).unwrap(), Some(del));
    exchange(&mut a, &mut t, NOW + 4, &mut rng);
    assert_eq!(left(&t), Some(names(&[0, 1])));
}
