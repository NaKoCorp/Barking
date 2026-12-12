//! Transparency log a contact cannot flush (spec B5, B6): the proof class,
//! per-contact throttling, local timestamps.

use super::*;
use crate::store::LogClass;
use crate::transparency::{KIND_CONTACT_CARD_UPDATED, KIND_CONTACT_KEY_CHANGED};

/// `(rows, sum of counts)` of the entries of type `kind` about `contact`.
fn logged(c: &Core, kind: u32, contact: Fingerprint) -> (i64, i64) {
    let events = c.events_of_kind(kind, 0).unwrap();
    let rows = events
        .iter()
        .filter(|(_, e)| match e {
            TransparencyEvent::ContactCardUpdated { contact: f, .. }
            | TransparencyEvent::SessionEstablished { contact: f, .. } => *f == contact,
            _ => false,
        })
        .count();
    let total: i64 = c
        .store
        .conn()
        .query_row(
            "SELECT coalesce(sum(count), 0) FROM transparency WHERE contact = ?1 AND kind = ?2",
            rusqlite::params![contact.0.as_slice(), kind],
            |r| r.get(0),
        )
        .unwrap();
    (i64::try_from(rows).unwrap(), total)
}

/// Alice's card signed anew by her root at list `version`, same devices.
fn alice_card(a: &Core, version: u64) -> ContactCard {
    let root = a.root.as_ref().unwrap();
    let list = DeviceList::sign(root, version, a.devices.certs.clone()).unwrap();
    let bundles = vec![a.own_bundle(&a.store).unwrap()];
    ContactCard::sign(
        root,
        "Alice",
        list,
        bundles,
        Vec::new(),
        crate::contact::TEST_INTRO,
    )
    .unwrap()
}

/// Alice sends `n` card updates to Bob at `NOW`, each applied.
fn flood_card_updates(p: &mut Pair, n: u64) {
    let b_fp = p.b.fingerprint();
    let first = p.a.devices.version + 1;
    for v in first..first + n {
        let card = alice_card(&p.a, v);
        let pk = card_update(&mut p.a, b_fp, card, &mut p.rng);
        p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    }
    let a_fp = p.a.fingerprint();
    assert_eq!(stored_card(&p.b, a_fp).devices.version, first + n - 1);
}

fn key_changes(c: &Core) -> usize {
    c.events_of_kind(KIND_CONTACT_KEY_CHANGED, 0).unwrap().len()
}

#[test]
// End to end: a card flood keeps the key change and logs one counted line.
// The row caps themselves (10 000 per class, none for proofs) are the store's
// `log_cap_spares_security_events` and `log_proof_class_has_no_row_cap`; an
// update costs ~7 ms in debug (two ML-DSA signatures and their checks), so
// 10 000 here outran the CI's 240 s.
fn a_thousand_card_updates_keep_proofs() {
    let mut p = bob_with_security_events();
    let a_fp = p.a.fingerprint();
    flood_card_updates(&mut p, 1_000);
    assert_eq!(key_changes(&p.b), 1);
    assert_eq!(
        count_events(&p.b, |e| matches!(
            e,
            TransparencyEvent::ContactKeyChanged { .. }
        )),
        1
    );
    // One line per hour, the others counted on it.
    assert_eq!(logged(&p.b, KIND_CONTACT_CARD_UPDATED, a_fp), (1, 1_000));
}

#[test]
// Throttling only: proof survival under a full log is the store's
// `log_cap_spares_security_events` (a session costs ~15 ms in debug).
fn a_thousand_sessions_log_one_line() {
    let mut p = bob_with_security_events();
    let (a_fp, b_fp) = (p.a.fingerprint(), p.b.fingerprint());
    let b_dev = p.b.device.public().id();
    let before = logged(&p.b, crate::transparency::KIND_SESSION_ESTABLISHED, a_fp);
    for i in 0..1_000u32 {
        // Alice forgets her sessions: each packet opens a new one.
        p.a.store.delete_sessions_for_device(b_fp, b_dev).unwrap();
        let mut id = [0u8; 16];
        id[..4].copy_from_slice(&i.to_be_bytes());
        let target = send::Target::Contact(b_fp);
        let body = Body::Text("x".into());
        let pk = seal_body(&mut p.a, &target, &body, MessageId(id), &mut p.rng)
            .remove(0)
            .0;
        let r = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
        assert!(matches!(r, ReceiveOutcome::Message { .. }), "{r:?}");
    }
    assert_eq!(key_changes(&p.b), 1);
    let (rows, total) = logged(&p.b, crate::transparency::KIND_SESSION_ESTABLISHED, a_fp);
    assert_eq!(rows, 1, "{before:?}");
    assert_eq!(total, before.1 + 1_000);
}

#[test]
fn blocked_contact_card_flood_throttled() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    p.b.block_contact(&a_fp, NOW, &mut p.rng).unwrap();
    // Applied, not logged once each.
    flood_card_updates(&mut p, 100);
    assert_eq!(logged(&p.b, KIND_CONTACT_CARD_UPDATED, a_fp), (1, 100));
    // An hour later: a new line.
    let card = alice_card(&p.a, p.a.devices.version + 101);
    let pk = card_update(&mut p.a, p.b.fingerprint(), card, &mut p.rng);
    p.b.receive(&pk.encode(), "t", NOW + 3_600, &mut p.rng)
        .unwrap();
    assert_eq!(logged(&p.b, KIND_CONTACT_CARD_UPDATED, a_fp), (2, 101));
}

#[test]
fn key_change_dated_now_not_card_date() {
    let mut p = pair();
    // Mallory's device certificate is dated 1 (1970).
    let dir = tempfile::tempdir().unwrap();
    let (mallory, _) = Core::create(&dir.path().join("m"), &[7; 32], "m", 1, &mut p.rng).unwrap();
    let card = mallory.contact_card("Alice").unwrap();
    assert!(card.devices.certs.iter().all(|c| c.issued_at == 1));
    p.b.add_contact(&card, Some("alice"), NOW, &mut p.rng)
        .unwrap();
    // The next write purges what is older than 30 days.
    p.b.receive(&junk_to_intro(&p.b, 1, NOW), "t", NOW, &mut p.rng)
        .unwrap();
    let changes = p.b.events_of_kind(KIND_CONTACT_KEY_CHANGED, 0).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].0, NOW);
}

#[test]
fn append_event_clamps_old_dates() {
    let (_d, c) = party("a", 1);
    c.store
        .append_event(NOW, None, LogClass::Routine, b"now")
        .unwrap();
    c.store
        .append_event(1, None, LogClass::Proof, b"old")
        .unwrap();
    c.store
        .append_event(NOW + 1, None, LogClass::Routine, b"next")
        .unwrap();
    let rows = c.store.events(1_000).unwrap();
    let old: Vec<_> = rows.iter().filter(|r| r.1 == b"old").collect();
    assert_eq!(old.len(), 1, "{rows:?}");
    assert_eq!(old[0].0, NOW);
}

#[test]
fn key_changes_survive_routine_flood() {
    let mut p = bob_with_security_events();
    let target = send::Target::Contact(p.b.fingerprint());
    for i in 0..5_000u32 {
        let mut id = [0u8; 16];
        id[..4].copy_from_slice(&i.to_be_bytes());
        let body = Body::Ext {
            kind: 999,
            unknown: UnknownPolicy::Ignore,
            data: i.to_be_bytes().to_vec(),
        };
        let pk = seal_body(&mut p.a, &target, &body, MessageId(id), &mut p.rng)
            .remove(0)
            .0;
        let r = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
        assert!(matches!(r, ReceiveOutcome::Ignored), "{r:?}");
    }
    assert_eq!(key_changes(&p.b), 1);
}
