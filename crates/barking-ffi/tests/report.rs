//! Reports through the FFI (anti-abuse plan, lot 2.3): the messages a
//! report can carry, and the report file of a contact or of a contact
//! request, opened here with the moderation key as NakoCorp would.

mod common;

use std::path::Path;
use std::sync::Arc;

use barking_core::Core;
use barking_core::moderation::ModerationKey;
use barking_core::report::{self, Category};
use barking_ffi::{BarkingError, Device, ReportCategory};
use common::{config, device};

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn open(dir: &tempfile::TempDir, key_byte: u8) -> Core {
    let cfg = config(dir, key_byte);
    Core::open(Path::new(&cfg.db_path), &[key_byte; 32], now()).unwrap()
}

/// Hands every packet of `from`'s send queue to `to` (no network).
fn deliver(from: (&tempfile::TempDir, u8), to: (&tempfile::TempDir, u8)) {
    let packets = open(from.0, from.1).pending_outbox(now()).unwrap();
    let mut core = open(to.0, to.1);
    for p in packets {
        let _ = core.receive(&p, "t", now(), &mut rand::rng());
    }
}

struct Pair {
    da: tempfile::TempDir,
    db: tempfile::TempDir,
    alice: Arc<Device>,
    bob: Arc<Device>,
    /// Bob, as Alice knows him.
    fb: String,
    /// Alice, as Bob knows her.
    fa: String,
}

/// Alice and Bob hold each other's card.
fn paired() -> Pair {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let alice = device(&da, 1, "Alice");
    let bob = device(&db, 2, "Bob");
    let fb = alice
        .add_contact_bytes(bob.contact_card_bytes().unwrap(), None)
        .unwrap();
    let fa = bob
        .add_contact_bytes(alice.contact_card_bytes().unwrap(), None)
        .unwrap();
    Pair {
        da,
        db,
        alice,
        bob,
        fb,
        fa,
    }
}

fn moderation() -> ModerationKey {
    ModerationKey::generate(&mut rand::rng()).0
}

#[test]
fn reportable_messages_then_a_verified_report() {
    let p = paired();
    for text in ["un", "deux", "trois"] {
        p.alice
            .send_text(p.fb.clone(), text.into(), None, None)
            .unwrap();
    }
    deliver((&p.da, 1), (&p.db, 2));
    // Bob's own message is not reportable.
    p.bob
        .send_text(p.fa.clone(), "de Bob".into(), None, None)
        .unwrap();

    let list = p.bob.reportable_messages(p.fa.clone()).unwrap();
    let texts: Vec<_> = list.iter().map(|m| m.text.clone().unwrap()).collect();
    assert_eq!(texts, ["un", "deux", "trois"]);
    assert!(
        list.iter()
            .all(|m| m.attachments.is_empty() && m.sent_at > 0)
    );
    // Their ids are the conversation's.
    let rows = p.bob.messages_with(p.fa.clone()).unwrap();
    for m in &list {
        assert!(rows.iter().any(|r| r.id == m.id && !r.outgoing));
    }

    let key = moderation();
    let chosen = vec![list[0].id, list[2].id];
    let file = p
        .bob
        .build_report(
            p.fa.clone(),
            chosen,
            ReportCategory::Harassment,
            key.public().to_vec(),
        )
        .unwrap();
    assert_eq!(file.name, "signalement.barkingreport");
    let opened = report::open(&file.bytes, &key).unwrap();
    assert_eq!(opened.category, Category::Harassment);
    assert_eq!(opened.reporter.to_string(), p.bob.fingerprint().unwrap());
    assert_eq!(opened.reported_fingerprint().to_string(), p.fa);
    let shown: Vec<_> = opened
        .items
        .iter()
        .map(|i| {
            assert_eq!(i.verdict, Ok(()));
            i.shown.as_ref().unwrap().text.clone().unwrap()
        })
        .collect();
    assert_eq!(shown, ["un", "trois"]);

    // No message at all is a report too.
    let empty = p
        .bob
        .build_report(
            p.fa.clone(),
            vec![],
            ReportCategory::Other,
            key.public().to_vec(),
        )
        .unwrap();
    assert!(report::open(&empty.bytes, &key).unwrap().items.is_empty());
}

#[test]
fn a_report_refuses_what_it_cannot_carry() {
    let p = paired();
    p.bob
        .send_text(p.fa.clone(), "de Bob".into(), None, None)
        .unwrap();
    let mine = p.bob.messages_with(p.fa.clone()).unwrap()[0].id;
    let key = moderation();
    assert!(matches!(
        p.bob.build_report(
            p.fa.clone(),
            vec![mine],
            ReportCategory::Spam,
            key.public().to_vec()
        ),
        Err(BarkingError::InvalidInput { .. })
    ));
    for bad in [vec![], vec![0u8; 1216], key.public()[..100].to_vec()] {
        assert!(matches!(
            p.bob
                .build_report(p.fa.clone(), vec![], ReportCategory::Spam, bad),
            Err(BarkingError::InvalidInput { .. })
        ));
    }
}

#[test]
fn a_request_report_carries_the_invitation() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let alice = device(&da, 1, "Alice");
    let bob = device(&db, 2, "Bob");
    let fb = alice
        .add_contact_bytes(bob.contact_card_bytes().unwrap(), None)
        .unwrap();
    alice.invite(fb).unwrap();
    deliver((&da, 1), (&db, 2));
    let fa = alice.fingerprint().unwrap();
    assert_eq!(bob.requests().unwrap().len(), 1);

    let key = moderation();
    let file = bob
        .build_request_report(fa.clone(), ReportCategory::Spam, key.public().to_vec())
        .unwrap();
    let opened = report::open(&file.bytes, &key).unwrap();
    assert_eq!(opened.reported_fingerprint().to_string(), fa);
    assert!(opened.items.is_empty());
    let invitation = opened.invitation.unwrap();
    assert_eq!(invitation.verdict, Ok(()));
    assert!(invitation.shown.unwrap().request);
    assert!(matches!(
        bob.build_request_report("nope".into(), ReportCategory::Spam, key.public().to_vec()),
        Err(BarkingError::InvalidInput { .. })
    ));
}
