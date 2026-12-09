use super::*;
use crate::CoreError;
use crate::identity::root::Fingerprint;
use crate::packet::PacketId;
use tempfile::tempdir;

const KEY: [u8; 32] = [7u8; 32];

fn open_tmp() -> (tempfile::TempDir, std::path::PathBuf, Store) {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let store = Store::open(&path, &KEY).unwrap();
    (dir, path, store)
}

#[test]
fn reopen_persists() {
    let (_d, path, store) = open_tmp();
    store.put_meta("hello", &vec![1u8, 2, 3]).unwrap();
    drop(store);
    let store = Store::open(&path, &KEY).unwrap();
    assert_eq!(
        store.get_meta::<Vec<u8>>("hello").unwrap(),
        Some(vec![1, 2, 3])
    );
    assert_eq!(
        store.get_meta::<u32>("schema_version").unwrap(),
        Some(schema::SCHEMA_VERSION)
    );
    assert_eq!(store.get_meta::<u32>("absent").unwrap(), None);
}

#[test]
fn wrong_key_is_store_locked() {
    let (_d, path, store) = open_tmp();
    drop(store);
    let err = Store::open(&path, &[8u8; 32]).err().unwrap();
    assert_eq!(err, CoreError::StoreLocked);
}

#[test]
fn file_is_not_plaintext() {
    let (_d, path, store) = open_tmp();
    store.put_meta("k", &1u8).unwrap();
    drop(store);
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.len() >= 16);
    assert!(!bytes[..16].starts_with(b"SQLite format 3"));
}

#[test]
fn mark_seen_once() {
    let (_d, _p, store) = open_tmp();
    let id = PacketId([9; 16]);
    assert!(store.mark_seen(id, 10).unwrap());
    assert!(!store.mark_seen(id, 11).unwrap());
    assert!(store.mark_seen(PacketId([1; 16]), 12).unwrap());
}

#[test]
fn transaction_rollback_on_error() {
    let (_d, _p, mut store) = open_tmp();
    let id = PacketId([3; 16]);
    let r: crate::Result<()> = store.transaction(|tx| {
        tx.put_meta("x", &5u8)?;
        tx.mark_seen(id, 1)?;
        Err(CoreError::Store("boom".into()))
    });
    assert!(r.is_err());
    assert_eq!(store.get_meta::<u8>("x").unwrap(), None);
    assert!(store.mark_seen(id, 2).unwrap());
    store.transaction(|tx| tx.put_meta("y", &6u8)).unwrap();
    assert_eq!(store.get_meta::<u8>("y").unwrap(), Some(6));
}

#[test]
fn contacts_sessions_messages_events() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([4; 32]);
    store
        .upsert_contact(fp, b"card1", "alice", false, 1_000)
        .unwrap();
    store
        .upsert_contact(fp, b"card2", "alice", true, 1_000)
        .unwrap();
    let c = store.get_contact(fp).unwrap().unwrap();
    assert_eq!(c.card, b"card2");
    assert!(c.verified);
    assert_eq!(store.list_contacts().unwrap().len(), 1);
    assert_eq!(
        store.find_contact_by_alias("alice").unwrap().unwrap().fp,
        fp
    );
    assert!(store.find_contact_by_alias("bob").unwrap().is_none());

    let dev = crate::identity::device::DeviceId([5; 16]);
    let mut row = SessionRow {
        contact_device: dev,
        contact_fp: fp,
        session_id: [6; 16],
        state: vec![1, 2],
        mailbox_secret: [8; 32],
        ad: vec![3],
        pending_initial: Some(vec![9]),
        last_rx: 0,
        created_at: 1,
    };
    store.put_session(&row).unwrap();
    row.last_rx = 77;
    row.pending_initial = None;
    store.put_session(&row).unwrap();
    assert_eq!(store.sessions_for(fp, dev).unwrap(), vec![row.clone()]);
    assert_eq!(store.all_sessions().unwrap().len(), 1);

    let pid = PacketId([2; 16]);
    let mid = MessageId([6; 16]);
    assert!(
        store
            .insert_message(fp, Direction::Out, "hi", MessageStatus::Pending, 5, mid)
            .unwrap()
    );
    store.add_delivery(mid, pid, dev, false, 5, 1024).unwrap();
    assert_eq!(store.mark_delivered_by_packet(pid, 9).unwrap(), Some(mid));
    crate::core::delivery::recompute_message_status(&store, mid).unwrap();
    let m = store.messages_with(fp, 0).unwrap();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].status, MessageStatus::Received);
    assert_eq!(m[0].direction, Direction::Out);

    store
        .append_event(10, Some(pid), LogClass::Routine, b"ev1")
        .unwrap();
    store
        .append_event(11, None, LogClass::Routine, b"ev2")
        .unwrap();
    assert_eq!(
        store.events(10).unwrap(),
        vec![(10, b"ev1".to_vec()), (11, b"ev2".to_vec())]
    );
    assert_eq!(store.events(1).unwrap().len(), 1);
}

#[test]
fn debug_hides_key() {
    let (_d, _p, store) = open_tmp();
    let s = format!("{store:?}");
    assert!(!s.contains("0707"));
}

#[test]
fn seen_check_and_purge() {
    let (_d, _p, store) = open_tmp();
    let old = PacketId([1; 16]);
    let new = PacketId([2; 16]);
    assert!(!store.is_seen(old).unwrap());
    store.mark_seen(old, 10).unwrap();
    store.mark_seen(new, 100).unwrap();
    assert!(store.is_seen(old).unwrap());
    assert_eq!(store.purge_seen(50).unwrap(), 1);
    assert!(!store.is_seen(old).unwrap());
    assert!(store.is_seen(new).unwrap());
}

#[test]
fn message_lookup_and_deletions() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([4; 32]);
    let pid = PacketId([2; 16]);
    assert!(store.message_by_packet(pid).unwrap().is_none());
    store
        .insert_message(
            fp,
            Direction::Out,
            "x",
            MessageStatus::OnNetwork,
            5,
            MessageId([6; 16]),
        )
        .unwrap();
    store
        .add_delivery(
            MessageId([6; 16]),
            pid,
            crate::identity::device::DeviceId([5; 16]),
            false,
            5,
            1024,
        )
        .unwrap();
    let m = store.message_by_packet(pid).unwrap().unwrap();
    assert_eq!(m.message_id, MessageId([6; 16]));
    assert_eq!(m.direction, Direction::Out);
    assert_eq!(m.status, MessageStatus::OnNetwork);

    store.upsert_contact(fp, b"c", "a", false, 1_000).unwrap();
    let dev = crate::identity::device::DeviceId([5; 16]);
    let row = |sid: u8| SessionRow {
        contact_device: dev,
        contact_fp: fp,
        session_id: [sid; 16],
        state: vec![],
        mailbox_secret: [0; 32],
        ad: vec![],
        pending_initial: None,
        last_rx: 0,
        created_at: u64::from(sid),
    };
    store.put_session(&row(1)).unwrap();
    store.put_session(&row(2)).unwrap();
    store.delete_session(fp, dev, &[1; 16]).unwrap();
    assert_eq!(store.sessions_for(fp, dev).unwrap().len(), 1);
    store.put_session(&row(3)).unwrap();
    store.delete_sessions_for_device(fp, dev).unwrap();
    assert!(store.sessions_for(fp, dev).unwrap().is_empty());
    store.put_session(&row(4)).unwrap();
    // Same device, other contact: distinct sessions, never overwritten.
    let other = Fingerprint([9; 32]);
    let mut foreign = row(4);
    foreign.contact_fp = other;
    store.put_session(&foreign).unwrap();
    assert_eq!(store.sessions_for(fp, dev).unwrap().len(), 1);
    assert_eq!(store.sessions_for(other, dev).unwrap().len(), 1);
    store.delete_sessions_for_device(other, dev).unwrap();
    assert_eq!(store.sessions_for(fp, dev).unwrap().len(), 1);
    store.put_session(&foreign).unwrap();
    store.delete_contact(fp).unwrap();
    assert_eq!(store.all_sessions().unwrap().len(), 1);
    store.delete_contact(other).unwrap();
    assert!(store.get_contact(fp).unwrap().is_none());
    assert!(store.all_sessions().unwrap().is_empty());
    // The history remains.
    assert_eq!(store.messages_with(fp, 0).unwrap().len(), 1);
}

#[test]
fn transparency_page_filters_and_pages() {
    let (_d, _p, store) = open_tmp();
    for i in 0..250u32 {
        let class = if i % 25 == 0 {
            LogClass::Security
        } else {
            LogClass::Routine
        };
        store
            .append_event(u64::from(i), None, class, &i.to_be_bytes())
            .unwrap();
    }
    let p1 = store.transparency_page(100, None, false).unwrap();
    assert_eq!(p1.len(), 100);
    let p2 = store.transparency_page(100, Some(p1[99].0), false).unwrap();
    assert_eq!(p2.len(), 100);
    let p3 = store.transparency_page(100, Some(p2[99].0), false).unwrap();
    assert_eq!(p3.len(), 50);
    assert!(
        store
            .transparency_page(100, Some(p3[49].0), false)
            .unwrap()
            .is_empty()
    );
    let sec = store.transparency_page(100, None, true).unwrap();
    assert_eq!(sec.len(), 10);
    // Newest first, security only.
    assert_eq!(sec[0].1, 225);
    assert_eq!(sec[9].1, 0);
    assert_eq!(p1[0].1, 249);
    assert_eq!(p1[99].1, 150);
    assert_eq!(p2[0].1, 149);
}

/// Events appended (or purged) between two pages neither repeat nor skip a
/// row: the next page starts from the id of the last row seen.
#[test]
fn transparency_paging_is_stable_while_the_log_moves() {
    let (_d, _p, store) = open_tmp();
    for i in 0..30u32 {
        store
            .append_event(u64::from(i), None, LogClass::Routine, &i.to_be_bytes())
            .unwrap();
    }
    let p1 = store.transparency_page(10, None, false).unwrap();
    // 5 new events arrive while the user scrolls.
    for i in 30..35u32 {
        store
            .append_event(u64::from(i), None, LogClass::Routine, &i.to_be_bytes())
            .unwrap();
    }
    let p2 = store.transparency_page(10, Some(p1[9].0), false).unwrap();
    let ats: Vec<u64> = p1.iter().chain(p2.iter()).map(|r| r.1).collect();
    assert_eq!(
        ats,
        (10..30).rev().collect::<Vec<u64>>(),
        "no overlap, no gap"
    );
    // The oldest rows go away (purge): the next page has no gap either.
    store
        .conn()
        .execute("DELETE FROM transparency WHERE at < 5", [])
        .unwrap();
    let p3 = store.transparency_page(10, Some(p2[9].0), false).unwrap();
    assert_eq!(
        p3.iter().map(|r| r.1).collect::<Vec<_>>(),
        (5..10).rev().collect::<Vec<u64>>()
    );
}

#[test]
fn recent_events_newest_window_in_order() {
    let (_d, _p, store) = open_tmp();
    for i in 0..5u8 {
        store
            .append_event(u64::from(i), None, LogClass::Routine, &[i])
            .unwrap();
    }
    assert_eq!(
        store.recent_events(2).unwrap(),
        vec![(3, vec![3]), (4, vec![4])]
    );
    assert_eq!(store.recent_events(10).unwrap().len(), 5);
}

#[test]
fn outbox_put_pending_remove_purge() {
    use crate::packet::Kind;
    let (_d, _p, store) = open_tmp();
    let (a, b, c) = (PacketId([1; 16]), PacketId([2; 16]), PacketId([3; 16]));
    store
        .outbox_put(b, b"bb", Kind::Message, 500, 20, None)
        .unwrap();
    store
        .outbox_put(a, b"aa", Kind::Message, 500, 10, None)
        .unwrap();
    store
        .outbox_put(c, b"cc", Kind::Ack, 100, 30, None)
        .unwrap();
    // From oldest to newest.
    assert_eq!(
        store.outbox_pending(50).unwrap(),
        vec![
            (a, b"aa".to_vec()),
            (b, b"bb".to_vec()),
            (c, b"cc".to_vec())
        ]
    );
    // An expired entry is no longer returned.
    assert_eq!(store.outbox_pending(101).unwrap().len(), 2);
    assert_eq!(store.outbox_purge_expired(101).unwrap(), 1);
    assert_eq!(store.outbox_purge_expired(101).unwrap(), 0);
    assert!(store.outbox_remove(a).unwrap());
    assert!(!store.outbox_remove(a).unwrap());
    assert_eq!(
        store.outbox_pending(101).unwrap(),
        vec![(b, b"bb".to_vec())]
    );
    // Reinserting the same identifier does not duplicate the row.
    store
        .outbox_put(b, b"bb", Kind::Message, 500, 20, None)
        .unwrap();
    assert_eq!(store.outbox_pending(101).unwrap().len(), 1);
}

#[test]
fn outbox_put_rolls_back_with_transaction() {
    use crate::packet::Kind;
    let (_d, _p, mut store) = open_tmp();
    let r: crate::Result<()> = store.transaction(|tx| {
        tx.outbox_put(PacketId([1; 16]), b"x", Kind::Message, 500, 1, None)?;
        Err(CoreError::Store("boom".into()))
    });
    assert!(r.is_err());
    assert!(store.outbox_pending(2).unwrap().is_empty());
}

#[test]
fn secure_delete_enabled() {
    let (_d, _p, store) = open_tmp();
    let on: i64 = store
        .conn()
        .query_row("PRAGMA secure_delete", [], |r| r.get(0))
        .unwrap();
    assert_eq!(on, 1);
}

#[test]
fn message_row_debug_hides_body() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([4; 32]);
    store
        .insert_message(
            fp,
            Direction::In,
            "the body secret",
            MessageStatus::Received,
            5,
            MessageId([1; 16]),
        )
        .unwrap();
    let row = store.messages_with(fp, 0).unwrap().remove(0);
    let dbg = format!("{row:?}");
    assert!(!dbg.contains("the body secret"), "{dbg}");
    assert!(dbg.contains("15 bytes"), "{dbg}");
}

/// Number of rows of the given class.
fn count_class(store: &Store, class: LogClass) -> i64 {
    store
        .conn()
        .query_row(
            "SELECT count(*) FROM transparency WHERE class = ?1",
            params![class as i64],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn log_keeps_at_most_max_rows() {
    let (_d, _p, mut store) = open_tmp();
    let t = 1_000_000_000u64;
    store
        .transaction(|tx| {
            for i in 0..10_050u32 {
                tx.append_event(t, None, LogClass::Routine, &i.to_be_bytes())?;
            }
            Ok(())
        })
        .unwrap();
    let rows = store.events(20_000).unwrap();
    assert_eq!(rows.len(), LOG_MAX_ROWS as usize);
    assert_eq!(rows[0].1, 50u32.to_be_bytes().to_vec());
    assert_eq!(rows.last().unwrap().1, 10_049u32.to_be_bytes().to_vec());
}

#[test]
fn log_row_cap_boundary() {
    for (class, cap) in [
        (LogClass::Routine, LOG_MAX_ROWS),
        (LogClass::Security, LOG_MAX_SECURITY_ROWS),
    ] {
        let (_d, _p, mut store) = open_tmp();
        let t = 1_000_000_000u64;
        let cap = u32::try_from(cap).unwrap();
        store
            .transaction(|tx| {
                for i in 0..cap {
                    tx.append_event(t, None, class, &i.to_be_bytes())?;
                }
                Ok(())
            })
            .unwrap();
        // Exactly the cap: nothing is deleted.
        let rows = store.events(20_000).unwrap();
        assert_eq!(rows.len(), cap as usize);
        assert_eq!(rows[0].1, 0u32.to_be_bytes().to_vec());
        // One more: only the oldest goes.
        store
            .append_event(t, None, class, &cap.to_be_bytes())
            .unwrap();
        let rows = store.events(20_000).unwrap();
        assert_eq!(rows.len(), cap as usize);
        assert_eq!(rows[0].1, 1u32.to_be_bytes().to_vec());
    }
}

#[test]
fn log_proof_class_has_no_row_cap() {
    let (_d, _p, mut store) = open_tmp();
    let t = 1_000_000_000u64;
    let n = u32::try_from(LOG_MAX_SECURITY_ROWS).unwrap() + 50;
    store
        .transaction(|tx| {
            for i in 0..n {
                tx.append_event(t, None, LogClass::Proof, &i.to_be_bytes())?;
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(count_class(&store, LogClass::Proof), i64::from(n));
}

#[test]
fn log_cap_spares_security_events() {
    let (_d, _p, mut store) = open_tmp();
    let t = 1_000_000_000u64;
    store
        .append_event(t, None, LogClass::Security, b"cle changee")
        .unwrap();
    store
        .transaction(|tx| {
            for i in 0..10_050u32 {
                tx.append_event(t + 1, None, LogClass::Routine, &i.to_be_bytes())?;
            }
            Ok(())
        })
        .unwrap();
    let rows = store.events(20_000).unwrap();
    assert_eq!(rows[0], (t, b"cle changee".to_vec()));
    assert_eq!(count_class(&store, LogClass::Routine), LOG_MAX_ROWS as i64);
    assert_eq!(count_class(&store, LogClass::Security), 1);
}

#[test]
fn log_age_boundary_30_days() {
    let (_d, _p, store) = open_tmp();
    let t = 1_000_000_000u64;
    let day = 86_400u64;
    for class in [LogClass::Routine, LogClass::Security, LogClass::Proof] {
        store.append_event(t, None, class, b"old").unwrap();
    }
    // Clock advancing by at most one day per event: no clamping.
    for d in 1..30 {
        store
            .append_event(t + d * day, None, LogClass::Routine, b"day")
            .unwrap();
    }
    // Exactly 30 days: kept.
    store
        .append_event(t + 30 * day, None, LogClass::Routine, b"j30")
        .unwrap();
    let rows = store.events(100).unwrap();
    assert_eq!(rows.iter().filter(|r| r.1 == b"old").count(), 3);
    // 30 days and 1 s: deleted, security and proofs included.
    store
        .append_event(t + 30 * day + 1, None, LogClass::Routine, b"j30+1")
        .unwrap();
    let rows = store.events(100).unwrap();
    assert!(rows.iter().all(|r| r.1 != b"old"), "{rows:?}");
    assert_eq!(rows.len(), 31);
}

#[test]
fn log_far_future_event_does_not_wipe() {
    let (_d, _p, store) = open_tmp();
    let t = 1_000_000_000u64;
    store
        .append_event(t, None, LogClass::Security, b"a")
        .unwrap();
    store
        .append_event(t + 10, None, LogClass::Routine, b"b")
        .unwrap();
    // Misadjusted local clock: 10 years ahead.
    store
        .append_event(t + 3_650 * 86_400, None, LogClass::Routine, b"future")
        .unwrap();
    assert_eq!(store.events(10).unwrap().len(), 3);
}

#[test]
fn log_survives_repeated_far_future_events() {
    let (_d, _p, mut store) = open_tmp();
    let t = 1_000_000_000u64;
    store
        .transaction(|tx| {
            for i in 0..100u32 {
                let class = if i % 10 == 0 {
                    LogClass::Security
                } else {
                    LogClass::Routine
                };
                tx.append_event(t, None, class, &i.to_be_bytes())?;
            }
            Ok(())
        })
        .unwrap();
    // Local clock stuck 10 years ahead, several events in a row.
    let future = t + 3_650 * 86_400;
    for _ in 0..5 {
        store
            .append_event(future, None, LogClass::Routine, b"future")
            .unwrap();
    }
    assert_eq!(store.events(1_000).unwrap().len(), 105);
    assert_eq!(count_class(&store, LogClass::Security), 10);
}

#[test]
fn log_still_purges_with_normal_clock() {
    let (_d, _p, store) = open_tmp();
    let t = 1_000_000_000u64;
    for d in 0..=40u64 {
        store
            .append_event(t + d * 86_400, None, LogClass::Routine, &d.to_be_bytes())
            .unwrap();
    }
    let rows = store.events(100).unwrap();
    // Day 40: everything older than 30 days (days 0 to 9) is gone.
    assert_eq!(rows.len(), 31);
    assert_eq!(rows[0].0, t + 10 * 86_400);
}

#[test]
fn log_sparse_retention_lags_then_catches_up() {
    let (_d, _p, store) = open_tmp();
    let t = 1_000_000_000u64;
    let day = 86_400u64;
    store
        .append_event(t, None, LogClass::Routine, b"old")
        .unwrap();
    // One event every 10 days: the purge clock only advances by
    // 2 days per event, the entry older than 30 days is still there.
    for k in 1..=4u64 {
        store
            .append_event(t + 10 * k * day, None, LogClass::Routine, b"rare")
            .unwrap();
    }
    let rows = store.events(100).unwrap();
    assert!(rows.iter().any(|r| r.1 == b"old"), "{rows:?}");
    // Daily activity: the clock gains a day per day and catches up.
    let mut purged_on = None;
    for d in 41..=80u64 {
        store
            .append_event(t + d * day, None, LogClass::Routine, b"day")
            .unwrap();
        if purged_on.is_none() && !store.events(100).unwrap().iter().any(|r| r.1 == b"old") {
            purged_on = Some(d);
        }
    }
    // Purge clock at t + 8 d after the 4th rare event, then +2 d per
    // day of activity: it exceeds t + 30 d on day 52 (purge), catches up with
    // real time on day 72 and follows it afterwards.
    assert_eq!(purged_on, Some(52));
    let rows = store.events(100).unwrap();
    assert!(rows.iter().all(|r| r.0 >= t + 50 * day), "{rows:?}");
}

#[test]
fn log_clock_set_back_after_future_still_records() {
    let (_d, _p, store) = open_tmp();
    let t = 1_000_000_000u64;
    store
        .append_event(t, None, LogClass::Security, b"a")
        .unwrap();
    for _ in 0..3 {
        store
            .append_event(t + 3_650 * 86_400, None, LogClass::Routine, b"future")
            .unwrap();
    }
    // Clock corrected: new entries are not purged right away.
    store
        .append_event(t + 60, None, LogClass::Routine, b"now")
        .unwrap();
    let rows = store.events(10).unwrap();
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().any(|r| r.1 == b"now"));
}

#[test]
fn log_purge_tolerates_clock_behind() {
    let (_d, _p, store) = open_tmp();
    let t = 1_000_000_000u64;
    store
        .append_event(t, None, LogClass::Routine, b"a")
        .unwrap();
    store
        .append_event(t - 86_400, None, LogClass::Routine, b"b")
        .unwrap();
    store
        .append_event(0, None, LogClass::Routine, b"c")
        .unwrap();
    assert_eq!(store.events(10).unwrap().len(), 3);
}

#[test]
fn insert_message_duplicate_id_returns_false() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([4; 32]);
    let mid = MessageId([3; 16]);
    let ins = |body: &str| {
        store
            .insert_message(fp, Direction::In, body, MessageStatus::Received, 5, mid)
            .unwrap()
    };
    assert!(ins("a"));
    assert!(!ins("b"));
    assert_eq!(store.messages_with(fp, 0).unwrap().len(), 1);
}

#[test]
fn newer_schema_refused() {
    let (_d, path, store) = open_tmp();
    store
        .put_meta("schema_version", &(schema::SCHEMA_VERSION + 1))
        .unwrap();
    drop(store);
    assert!(matches!(
        Store::open(&path, &KEY),
        Err(CoreError::Store(m)) if m.contains("newer")
    ));
    // Nothing was modified.
    let raw = raw_conn(&path);
    let n: i64 = raw
        .query_row("SELECT count(*) FROM meta", [], |r| r.get(0))
        .unwrap();
    assert!(n >= 1);
}

/// Blank slate (spec "Contraintes"): a database written before v12 is
/// refused, not migrated, and left as it was; the app erases it and starts
/// onboarding again. A database holding tables but no version (older still)
/// is refused the same way.
#[test]
fn old_schema_store_refused() {
    let (_d, path, store) = open_tmp();
    store.put_meta("schema_version", &11u32).unwrap();
    store.put_meta("hello", &vec![1u8]).unwrap();
    drop(store);
    assert_eq!(
        Store::open(&path, &KEY).err(),
        Some(CoreError::IncompatibleStore)
    );
    assert_eq!(
        Store::open_read(&path, &KEY).err(),
        Some(CoreError::IncompatibleStore)
    );
    // Nothing was written: the version is the old one still.
    let raw = raw_conn(&path);
    let v: Vec<u8> = raw
        .query_row("SELECT v FROM meta WHERE k = 'schema_version'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(postcard::from_bytes::<u32>(&v).unwrap(), 11);

    // v13 (main since partie B, without `played_at`): refused, erased by
    // the app.
    let (_d13, path, store) = open_tmp();
    store.put_meta("schema_version", &13u32).unwrap();
    drop(store);
    assert_eq!(
        Store::open(&path, &KEY).err(),
        Some(CoreError::IncompatibleStore)
    );
    assert_eq!(
        Store::open_read(&path, &KEY).err(),
        Some(CoreError::IncompatibleStore)
    );

    let dir = tempdir().unwrap();
    let path = dir.path().join("unversioned.sqlite");
    raw_conn(&path)
        .execute_batch("CREATE TABLE contacts (fp BLOB PRIMARY KEY NOT NULL);")
        .unwrap();
    assert_eq!(
        Store::open(&path, &KEY).err(),
        Some(CoreError::IncompatibleStore)
    );
    let tables: i64 = raw_conn(&path)
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
    assert_eq!(
        Store::open_read(&path, &KEY).err(),
        Some(CoreError::IncompatibleStore)
    );
}

/// A `meta` table without the version row: an earlier version, refused.
#[test]
fn missing_version_row_is_incompatible() {
    let (_d, path, store) = open_tmp();
    drop(store);
    raw_conn(&path)
        .execute_batch("DELETE FROM meta WHERE k = 'schema_version';")
        .unwrap();
    assert_eq!(
        Store::open(&path, &KEY).err(),
        Some(CoreError::IncompatibleStore)
    );
}

/// A version that cannot be read is an error, never taken for an old
/// database: the app erases an incompatible one, so only a version shown
/// to be older may say so.
#[test]
fn undecodable_version_is_a_store_error() {
    let (_d, path, store) = open_tmp();
    drop(store);
    raw_conn(&path)
        .execute_batch("UPDATE meta SET v = x'ffffffffffff' WHERE k = 'schema_version';")
        .unwrap();
    for err in [
        Store::open(&path, &KEY).err(),
        Store::open_read(&path, &KEY).err(),
    ] {
        assert!(matches!(err, Some(CoreError::Store(_))), "{err:?}");
    }
}

/// A busy database (another opening holds the write lock past the busy
/// timeout) is an error, never an incompatible store.
#[test]
fn busy_database_is_not_incompatible() {
    let (_d, path, store) = open_tmp();
    drop(store);
    let holder = raw_conn(&path);
    holder.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let conn = Connection::open(&path).unwrap();
    let hex = data_encoding::HEXLOWER.encode(&KEY);
    conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
        .unwrap();
    conn.busy_timeout(std::time::Duration::from_millis(50))
        .unwrap();
    let err = Store::keyed(conn).err();
    assert!(
        matches!(err, Some(CoreError::Store(_) | CoreError::StoreLocked)),
        "{err:?}"
    );
    holder.execute_batch("ROLLBACK;").unwrap();
}

/// Two first openings at once (the app and its extension) create the
/// schema once; both open it.
#[test]
fn first_openings_at_once_create_the_schema_once() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || Store::open(&path, &KEY).map(|_| ()))
        })
        .collect();
    for h in handles {
        h.join().unwrap().unwrap();
    }
    let store = Store::open(&path, &KEY).unwrap();
    assert_eq!(
        store.get_meta::<u32>("schema_version").unwrap(),
        Some(schema::SCHEMA_VERSION)
    );
}

/// A v14 database (before the share queue) is migrated, not refused, its
/// rows kept; several openings at once migrate it once.
#[test]
fn v14_is_migrated_once() {
    let (_d, path, store) = open_tmp();
    store.put_meta("hello", &vec![1u8]).unwrap();
    store
        .conn()
        .execute_batch(
            "DROP INDEX attachments_batch; \
             ALTER TABLE attachments DROP COLUMN batch; \
             DROP TABLE share_batches;",
        )
        .unwrap();
    store.put_meta("schema_version", &14u32).unwrap();
    drop(store);
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || Store::open(&path, &KEY).map(|_| ()))
        })
        .collect();
    for h in handles {
        h.join().unwrap().unwrap();
    }
    let store = Store::open(&path, &KEY).unwrap();
    assert_eq!(
        store.get_meta::<u32>("schema_version").unwrap(),
        Some(schema::SCHEMA_VERSION)
    );
    assert_eq!(store.get_meta::<Vec<u8>>("hello").unwrap(), Some(vec![1u8]));
    assert!(table_exists(store.conn(), "share_batches"));
}

fn raw_conn(path: &std::path::Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    let hex = data_encoding::HEXLOWER.encode(&KEY);
    conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
        .unwrap();
    conn
}

#[test]
fn inbound_packets_map_to_their_message() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([4; 32]);
    let mid = MessageId::incoming(&fp, &[1; 16]);
    // Bound to the sender: another sender, same envelope identifier, another message.
    assert_ne!(mid, MessageId::incoming(&Fingerprint([5; 32]), &[1; 16]));
    store
        .insert_message(fp, Direction::In, "x", MessageStatus::Received, 5, mid)
        .unwrap();
    // The message and its resend (two packets) lead to the same message.
    for pid in [PacketId([1; 16]), PacketId([2; 16])] {
        store
            .record_inbound(pid, mid, Fingerprint([0; 32]))
            .unwrap();
        let m = store.message_by_packet(pid).unwrap().unwrap();
        assert_eq!((m.message_id, m.direction), (mid, Direction::In));
    }
    // A received packet is never one of my deliveries.
    assert!(!store.is_my_packet(PacketId([1; 16])).unwrap());
    assert!(
        store
            .mark_delivered_by_packet(PacketId([1; 16]), 5)
            .unwrap()
            .is_none()
    );
}

#[test]
fn own_delivery_never_aggregates_and_survives_contact_removal() {
    let (_d, _path, store) = open_tmp();
    let fp = Fingerprint([4; 32]);
    let mid = MessageId([6; 16]);
    let dev = crate::identity::device::DeviceId([5; 16]);
    let mine = crate::identity::device::DeviceId([8; 16]);
    let (to_bob, to_me) = (PacketId([1; 16]), PacketId([2; 16]));
    store
        .insert_message(fp, Direction::Out, "x", MessageStatus::Pending, 5, mid)
        .unwrap();
    store
        .add_delivery(mid, to_bob, dev, false, 5, 1024)
        .unwrap();
    store.add_delivery(mid, to_me, mine, true, 5, 1024).unwrap();
    for id in [to_bob, to_me] {
        store
            .outbox_put(id, b"p", Kind::Message, 999, 5, None)
            .unwrap();
    }
    // My device's acknowledgement: delivery recorded, message still `Pending`.
    assert_eq!(store.mark_delivered_by_packet(to_me, 6).unwrap(), Some(mid));
    crate::core::delivery::recompute_message_status(&store, mid).unwrap();
    assert!(store.delivery_acked(to_me).unwrap());
    assert_eq!(
        store.messages_with(fp, 0).unwrap()[0].status,
        MessageStatus::Pending
    );
    // Contact deletion: the copy for my device stays in the queue.
    store.upsert_contact(fp, b"c", "", false, 1_000).unwrap();
    store.delete_contact(fp).unwrap();
    let left: Vec<PacketId> = store
        .outbox_pending(0)
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(left, vec![to_me]);
    let clock = ContactClock {
        at: 7,
        removed: true,
        writer: mine,
    };
    store.set_contact_clock(fp, &clock).unwrap();
    assert_eq!(store.contact_clock(fp).unwrap(), Some(clock));
}

#[test]
fn contact_clock_order_breaks_ties() {
    let d = |b| crate::identity::device::DeviceId([b; 16]);
    let c = |at, removed, w| ContactClock {
        at,
        removed,
        writer: d(w),
    };
    assert!(c(1, false, 0).newer_than(None));
    assert!(c(2, false, 0).newer_than(Some(&c(1, true, 9))));
    assert!(c(2, true, 0).newer_than(Some(&c(2, false, 9))));
    assert!(c(2, false, 5).newer_than(Some(&c(2, false, 4))));
    assert!(!c(2, false, 4).newer_than(Some(&c(2, false, 5))));
    // The same operation is not more recent than itself.
    assert!(!c(2, false, 4).newer_than(Some(&c(2, false, 4))));
}

#[test]
fn arr_refuses_wrong_length() {
    assert_eq!(arr::<4>(vec![1, 2, 3, 4]).unwrap(), [1, 2, 3, 4]);
    assert_eq!(
        arr::<32>(vec![7; 31]),
        Err(CoreError::Store("invalid field length".into()))
    );
}

#[test]
fn gif_column_round_trips() {
    let (_d, _path, store) = open_tmp();
    let fp = Fingerprint([4; 32]);
    let gif = crate::media::MediaRef {
        kind: 1,
        source: crate::media::MediaSource::Provider {
            provider: 1,
            id: "hello-hi-662".into(),
        },
        width: 480,
        height: 270,
    };
    assert!(
        store
            .insert_message_row(&MessageInsert {
                contact_fp: fp,
                direction: Direction::In,
                body: String::new(),
                status: MessageStatus::Received,
                at: 100,
                message_id: MessageId([2; 16]),
                wire_id: None,
                reply_to: None,
                reply_ref: None,
                placeholder: false,
                ttl_secs: None,
                seen_at: None,
                expire_at: None,
                media: Some(gif.clone()),
            })
            .unwrap()
    );
    let row = store.messages_with(fp, 100).unwrap().remove(0);
    assert_eq!(row.media, Some(gif.clone()));
    assert_eq!(
        store.message_by_row(row.id).unwrap().unwrap().media,
        Some(gif)
    );
    // `Debug` never shows the identifier.
    assert!(!format!("{row:?}").contains("hello-hi-662"));
}

#[test]
fn ephemeral_columns_round_trip() {
    let (_d, _path, store) = open_tmp();
    let fp = Fingerprint([4; 32]);
    let insert = |id: u8, ttl: Option<u32>, seen: Option<u64>, expire: Option<u64>| {
        assert!(
            store
                .insert_message_row(&MessageInsert {
                    contact_fp: fp,
                    direction: Direction::In,
                    body: format!("m{id}"),
                    status: MessageStatus::Received,
                    at: 100 + u64::from(id),
                    message_id: MessageId([id; 16]),
                    wire_id: None,
                    reply_to: None,
                    reply_ref: None,
                    placeholder: false,
                    ttl_secs: ttl,
                    seen_at: seen,
                    expire_at: expire,
                    media: None,
                })
                .unwrap()
        );
    };
    insert(1, None, None, None);
    insert(2, Some(300), None, Some(604_900));
    insert(3, Some(60), Some(150), Some(210));
    let got: Vec<_> = store
        .messages_with(fp, 0)
        .unwrap()
        .into_iter()
        .map(|m| (m.ttl_secs, m.seen_at, m.expire_at))
        .collect();
    assert_eq!(
        got,
        [
            (None, None, None),
            (Some(300), None, Some(604_900)),
            (Some(60), Some(150), Some(210)),
        ]
    );
    let row = store.messages_with(fp, 0).unwrap()[2].clone();
    assert_eq!(store.message_by_row(row.id).unwrap(), Some(row.clone()));
    assert_eq!(store.message_in(fp, row.message_id, 0).unwrap(), Some(row));
}

/// A message row to insert carries plaintext: dropped, it is wiped
/// (history import, `record_message`, sends).
#[test]
fn message_insert_wipes_its_body() {
    fn assert_zod<T: zeroize::ZeroizeOnDrop>() {}
    assert_zod::<MessageInsert>();
}

#[test]
fn journal_is_not_wal() {
    let (_d, _p, store) = open_tmp();
    let mode: String = store
        .conn()
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_ne!(mode.to_lowercase(), "wal");
    assert_eq!(mode.to_lowercase(), "delete");
}

/// Marker text of `expired_text_absent_from_decrypted_pages`.
const MARKER: &str = "ZQX-ephemeral-marker-7d1f0c-QXZ";

/// An unencrypted store at `path` (`secure_delete` as given) holding two
/// ephemerals carrying `MARKER` (one short, one long enough to spill onto
/// overflow pages) among plain messages, seen once (their cells rewritten),
/// then erased by the production sweep. Returns the raw file bytes after
/// the insert and after the store is closed.
fn erase_marked(path: &std::path::Path, secure_delete: bool) -> (Vec<u8>, Vec<u8>) {
    let mut store = Store::open_unencrypted(path).unwrap();
    if !secure_delete {
        store
            .conn()
            .execute_batch("PRAGMA secure_delete = OFF;")
            .unwrap();
    }
    let fp = Fingerprint([4; 32]);
    let long = format!("{MARKER} {}", "x".repeat(3_000)) + MARKER;
    let bodies = [
        (1u8, "plain before".to_owned(), None),
        (2, format!("short {MARKER}"), Some(60)),
        (3, long, Some(60)),
        (4, "plain after".to_owned(), None),
    ];
    store
        .transaction(|tx| {
            for (id, body, ttl) in &bodies {
                tx.insert_message_row(&MessageInsert {
                    contact_fp: fp,
                    direction: Direction::In,
                    body: body.clone(),
                    status: MessageStatus::Received,
                    at: 100,
                    message_id: MessageId([*id; 16]),
                    wire_id: Some([*id; 16]),
                    reply_to: None,
                    reply_ref: None,
                    placeholder: false,
                    ttl_secs: *ttl,
                    seen_at: None,
                    expire_at: ttl.map(|_| 100 + 604_800),
                    media: None,
                })?;
            }
            Ok(())
        })
        .unwrap();
    // Seen (as `Core::mark_seen` writes it): the cells are rewritten.
    store
        .conn()
        .execute(
            "UPDATE messages SET seen_at = 200, expire_at = 260 WHERE ttl_secs IS NOT NULL",
            [],
        )
        .unwrap();
    let before = std::fs::read(path).unwrap();
    let erased = store
        .transaction(|tx| crate::core::ephemeral::sweep(tx, 260))
        .unwrap();
    assert_eq!(erased.len(), 2);
    assert_eq!(store.messages_with(fp, 0).unwrap().len(), 2);
    drop(store);
    let mut journal = path.as_os_str().to_owned();
    journal.push("-journal");
    assert!(
        !std::path::Path::new(&journal).exists(),
        "no rollback journal left"
    );
    (before, std::fs::read(path).unwrap())
}

fn holds(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// An expired ephemeral's text is in no page of the database, free pages
/// included.
///
/// Method: the bundled SQLCipher is built without
/// `SQLITE_ENABLE_DBPAGE_VTAB` (`sqlite_dbpage` is absent, checked first),
/// so the pages are read through the fallback the plan allows: an
/// unencrypted test store (`Store::open_unencrypted`: the production
/// opening, schema and `secure_delete = ON`, only the key step left out),
/// whose raw file is every page in clear. The positive control finds the
/// marker in the file before the erasure; a control store with
/// `secure_delete = OFF` still holds it after the same erasure, which
/// shows the scan sees freed pages.
#[test]
fn expired_text_absent_from_decrypted_pages() {
    let (_d, _p, encrypted) = open_tmp();
    assert!(
        encrypted
            .conn()
            .query_row("SELECT count(*) FROM sqlite_dbpage", [], |r| r
                .get::<_, i64>(0))
            .is_err(),
        "sqlite_dbpage exists: read the encrypted pages through it instead"
    );
    drop(encrypted);
    let dir = tempdir().unwrap();
    let (before, after) = erase_marked(&dir.path().join("plain.sqlite"), true);
    assert!(holds(&before, MARKER), "positive control");
    assert!(!holds(&after, MARKER), "text left in the pages");
    assert!(!holds(&after, "short "), "text left in the pages");
    let (_, control) = erase_marked(&dir.path().join("control.sqlite"), false);
    assert!(
        holds(&control, MARKER),
        "without secure_delete the freed cells keep the text"
    );
}

#[test]
fn contact_avatar_rows_replace_list_and_delete() {
    let (_d, _path, store) = open_tmp();
    let (a, b, c) = (
        Fingerprint([1; 32]),
        Fingerprint([2; 32]),
        Fingerprint([3; 32]),
    );
    for fp in [a, b] {
        store.upsert_contact(fp, b"card", "", false, 1_000).unwrap();
    }
    store
        .put_contact_avatar(b, Some((AvatarKind::Photo, &[0xFF, 0xD8])), 1)
        .unwrap();
    store
        .put_contact_avatar(a, Some((AvatarKind::Emoji, "x".as_bytes())), 1)
        .unwrap();
    store
        .put_contact_avatar(a, Some((AvatarKind::Emoji, "y".as_bytes())), 2)
        .unwrap();
    // Not a contact (yet): kept, not listed.
    store
        .put_contact_avatar(c, Some((AvatarKind::Emoji, "z".as_bytes())), 3)
        .unwrap();
    assert_eq!(
        store.contact_avatars().unwrap(),
        vec![
            (a, AvatarKind::Emoji, b"y".to_vec()),
            (b, AvatarKind::Photo, vec![0xFF, 0xD8]),
        ]
    );
    assert_eq!(store.contact_avatar(c).unwrap().map(|r| r.at), Some(3));
    // A tombstone is not listed.
    store.put_contact_avatar(a, None, 4).unwrap();
    assert_eq!(
        store.contact_avatars().unwrap(),
        vec![(b, AvatarKind::Photo, vec![0xFF, 0xD8])]
    );
    store.delete_contact_avatar(a).unwrap();
    store.delete_contact_avatar(a).unwrap();
    assert_eq!(store.contact_avatar(a).unwrap(), None);
    store.delete_contact(b).unwrap();
    assert!(store.contact_avatars().unwrap().is_empty());
    assert_eq!(store.contact_avatar(b).unwrap(), None);
}

const V10_TABLES: [&str; 6] = [
    "contact_rescue",
    "rescue_sends",
    "rescue_packets",
    "rescue_packet_messages",
    "rescue_held",
    "restore_invites",
];

#[test]
fn contact_added_at_is_set_once() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([9; 32]);
    store.upsert_contact(fp, b"c", "a", false, 1_000).unwrap();
    store.upsert_contact(fp, b"c2", "a", true, 2_000).unwrap();
    let at: i64 = store
        .conn()
        .query_row("SELECT added_at FROM contacts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(at, 1_000);
}

#[test]
fn v13_columns_have_defaults() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([8; 32]);
    store.upsert_contact(fp, b"c", "a", false, 1_000).unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO messages(message_id, contact_fp, direction, body, status, at) \
             VALUES (x'01', ?1, 0, 'hi', 0, 5)",
            [fp.0.as_slice()],
        )
        .unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO invites(fp, at) VALUES (?1, 5)",
            [fp.0.as_slice()],
        )
        .unwrap();
    for table in ["messages", "invites"] {
        let (n, at): (i64, Option<i64>) = store
            .conn()
            .query_row(
                &format!("SELECT auto_resends, auto_resent_at FROM {table}"),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((n, at), (0, None), "{table}");
    }
    let mid: Option<Vec<u8>> = store
        .conn()
        .query_row("SELECT message_id FROM invites", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mid, None);
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn fresh_database_is_v15() {
    let (_d, path, store) = open_tmp();
    assert_eq!(store.get_meta::<u32>("schema_version").unwrap(), Some(15));
    assert_eq!(schema::SCHEMA_VERSION, 15);
    for t in V10_TABLES {
        assert!(table_exists(store.conn(), t), "{t}");
    }
    for t in [
        "contact_bundles",
        "deferred_bundles",
        "bundle_sends",
        "rescue_copies",
        "share_batches",
    ] {
        assert!(table_exists(store.conn(), t), "{t}");
    }
    // Created whole: the columns once added at every open are there.
    for (table, column) in [
        ("transparency", "contact"),
        ("transparency", "kind"),
        ("transparency", "count"),
        ("contact_requests", "opened"),
        ("contact_requests", "via_rescue"),
        ("pending_initials", "sealer"),
        ("pending_initials", "card_hash"),
        ("rescue_held", "sealer"),
        ("outbox", "deposit_tried_at"),
        ("messages", "media"),
        ("attachments", "batch"),
    ] {
        let present: bool = store
            .conn()
            .query_row(
                "SELECT count(*) > 0 FROM pragma_table_info(?1) WHERE name = ?2",
                [table, column],
                |r| r.get(0),
            )
            .unwrap();
        assert!(present, "{table}.{column}");
    }
    // Reopened: nothing to do, still v15.
    drop(store);
    let store = Store::open(&path, &KEY).unwrap();
    assert_eq!(store.get_meta::<u32>("schema_version").unwrap(), Some(15));
}

/// Partie B's tables (v13), partie E's `played_at` (v14) and the share
/// queue (v15): each takes a row.
#[test]
fn attachment_tables_exist_in_v15() {
    let (_d, _p, store) = open_tmp();
    assert_eq!(schema::SCHEMA_VERSION, 15);
    let conn = store.conn();
    conn.execute(
        "INSERT INTO attachments(wire_id, direction, sender_fp, ref, delete_key, \
         state, file, plain_hash, done, original_bytes, stripped, played_at, created_at) \
         VALUES (?1, 0, NULL, ?2, ?3, ?4, 'ab/file', ?5, NULL, 9000, 3, NULL, 10)",
        params![
            [1u8; 16].as_slice(),
            b"ref".as_slice(),
            [2u8; 32].as_slice(),
            AttachmentState::Uploading as i64,
            [4u8; 32].as_slice()
        ],
    )
    .unwrap();
    let attachment = conn.last_insert_rowid();
    // Defaults of the counters.
    let (requested, asks, state): (i64, i64, i64) = conn
        .query_row(
            "SELECT requested, asks, state FROM attachments WHERE id = ?1",
            [attachment],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((requested, asks), (0, 0));
    assert_eq!(
        AttachmentState::from_i64(state).unwrap(),
        AttachmentState::Uploading
    );
    // The same wire id from another direction or sender is another row;
    // twice from the same sender is refused.
    let received = "INSERT INTO attachments(wire_id, direction, sender_fp, ref, state, \
                    created_at) VALUES (?1, 1, ?2, x'00', ?3, 11)";
    let announced = AttachmentState::Announced as i64;
    conn.execute(
        received,
        params![[1u8; 16].as_slice(), [5u8; 32].as_slice(), announced],
    )
    .unwrap();
    assert!(
        conn.execute(
            received,
            params![[1u8; 16].as_slice(), [5u8; 32].as_slice(), announced],
        )
        .is_err()
    );
    conn.execute(
        "INSERT INTO message_attachments(message_row, idx, attachment) VALUES (1, 0, ?1)",
        [attachment],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attachment_holders(attachment, node, addr, done, expires_at) \
         VALUES (?1, ?2, x'01', x'00', NULL)",
        params![attachment, [3u8; 32].as_slice()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attachment_expected(attachment, account, device, confirmed_at) \
         VALUES (?1, ?2, ?3, NULL)",
        params![attachment, [5u8; 32].as_slice(), [6u8; 16].as_slice()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attachment_asks(attachment, contact, count, last_at) \
         VALUES (?1, ?2, 1, 20)",
        params![attachment, [5u8; 32].as_slice()],
    )
    .unwrap();
    conn.execute("INSERT INTO share_batches(created_at) VALUES (30)", [])
        .unwrap();
    conn.execute(
        "UPDATE attachments SET batch = ?2 WHERE id = ?1",
        params![attachment, conn.last_insert_rowid()],
    )
    .unwrap();
    for (table, rows) in [
        ("attachments", 2),
        ("message_attachments", 1),
        ("attachment_holders", 1),
        ("attachment_expected", 1),
        ("attachment_asks", 1),
        ("share_batches", 1),
    ] {
        let n: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, rows, "{table}");
    }
    for v in [0, 1, 2, 3, 4, 10, 11, 12, 13, 14, 15] {
        assert_eq!(AttachmentState::from_i64(v).unwrap() as i64, v);
    }
    assert!(AttachmentState::from_i64(5).is_err());
}

/// A message waiting for its attachments to upload keeps that state.
#[test]
fn uploading_status_round_trips() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([5; 32]);
    let mid = MessageId([6; 16]);
    assert!(
        store
            .insert_message(fp, Direction::Out, "", MessageStatus::Uploading, 5, mid)
            .unwrap()
    );
    let m = store.messages_with(fp, 0).unwrap();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].status, MessageStatus::Uploading);
    assert_eq!(MessageStatus::Uploading as i64, 6);
}

#[test]
fn held_messages_round_trip() {
    let (_d, _p, store) = open_tmp();
    let fp = Fingerprint([5; 32]);
    let other = Fingerprint([6; 32]);
    let row = |id: u8, sent_at: u64, body: &[u8], sealer: u8| HeldRow {
        id: MessageId([id; 16]),
        sent_at,
        body: body.to_vec(),
        sealer: DeviceId([sealer; 16]),
    };
    store
        .hold_rescued(fp, &row(2, 200, b"second", 7), 300)
        .unwrap();
    store
        .hold_rescued(fp, &row(1, 100, b"first", 8), 300)
        .unwrap();
    store
        .hold_rescued(other, &row(3, 50, b"other", 7), 300)
        .unwrap();
    let held = store.held_for(fp).unwrap();
    assert_eq!(
        held,
        vec![row(1, 100, b"first", 8), row(2, 200, b"second", 7)]
    );
    store.drop_held(fp).unwrap();
    assert!(store.held_for(fp).unwrap().is_empty());
    assert_eq!(store.held_for(other).unwrap().len(), 1);
}

/// Another opening holds the write lock for `hold`, past `store`'s busy
/// timeout (shortened to 1 ms).
fn locked_for(
    path: &std::path::Path,
    store: &Store,
    hold: std::time::Duration,
) -> std::thread::JoinHandle<()> {
    store
        .conn
        .busy_timeout(std::time::Duration::from_millis(1))
        .unwrap();
    let other = Store::open(path, &KEY).unwrap();
    let (locked, wait) = std::sync::mpsc::channel();
    let h = std::thread::spawn(move || {
        let mut other = other;
        other
            .immediate_transaction(|tx| {
                tx.put_meta("holder", &1u8)?;
                locked.send(()).unwrap();
                std::thread::sleep(hold);
                Ok(())
            })
            .unwrap();
    });
    wait.recv().unwrap();
    h
}

#[test]
fn immediate_transaction_retries_on_busy() {
    let (_d, path, mut store) = open_tmp();
    let h = locked_for(&path, &store, std::time::Duration::from_millis(60));
    // Begun while the other holds the lock: retried until it is released.
    store
        .immediate_transaction(|tx| tx.put_meta("writer", &2u8))
        .unwrap();
    h.join().unwrap();
    assert_eq!(store.get_meta::<u8>("writer").unwrap(), Some(2));
    assert_eq!(store.get_meta::<u8>("holder").unwrap(), Some(1));
}

#[test]
fn immediate_transaction_gives_up_after_bounded_retries() {
    let (_d, path, mut store) = open_tmp();
    let h = locked_for(&path, &store, std::time::Duration::from_secs(3));
    let mut ran = false;
    let err = store.immediate_transaction(|_| {
        ran = true;
        Ok(())
    });
    assert!(matches!(err, Err(CoreError::Store(_))), "{err:?}");
    assert!(!ran);
    h.join().unwrap();
}

/// The foreground key maintenance waits a few seconds at most for a write
/// lock held by another opening, not the connection's busy timeout (5 s)
/// at each attempt; the connection keeps that timeout afterwards.
#[test]
fn immediate_transaction_gives_up_within_seconds() {
    let (_d, path, mut store) = open_tmp();
    let other = Store::open(&path, &KEY).unwrap();
    let (locked, wait) = std::sync::mpsc::channel();
    let h = std::thread::spawn(move || {
        let mut other = other;
        other
            .immediate_transaction(|tx| {
                tx.put_meta("holder", &1u8)?;
                locked.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_secs(3));
                Ok(())
            })
            .unwrap();
    });
    wait.recv().unwrap();
    let started = std::time::Instant::now();
    let err = store.immediate_transaction(|tx| tx.put_meta("writer", &2u8));
    let took = started.elapsed();
    assert!(matches!(err, Err(CoreError::Store(_))), "{err:?}");
    assert!(took < std::time::Duration::from_millis(2_500), "{took:?}");
    h.join().unwrap();
    let timeout: i64 = store
        .conn()
        .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
        .unwrap();
    assert_eq!(timeout, 5_000);
}
