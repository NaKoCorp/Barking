//! The report file (anti-abuse plan, lot 2.1): built from the proofs a
//! recipient kept, opened and checked with the moderation key (spec §5).

use super::*;
use crate::attachment::crypto::{FileKey, chunk_count, padded_size};
use crate::core::proofs;
use crate::media::{AttachmentRef, HolderNode, MediaKind, MediaRef, MediaSource};
use crate::moderation::{ModerationKey, exclusion_entry};
use crate::report::{self, Category, MAX_FILE_LEN, MAX_ITEMS, Selection, ShownMedia, Unverified};

fn moderation(rng: &mut StdRng) -> ModerationKey {
    ModerationKey::generate(rng).0
}

/// Alice sends `texts` to Bob, who receives them all.
fn alice_sends(p: &mut Pair, texts: &[&str]) {
    let bob = p.b.fingerprint();
    for t in texts {
        for pk in p.a.send_text(&bob, t, NOW, &mut p.rng).unwrap() {
            p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
        }
    }
}

/// The selection of every proven message Bob holds from Alice.
fn selection_of_all(p: &Pair) -> Selection {
    let alice = p.a.fingerprint();
    let proofs: Vec<_> =
        p.b.reportable_messages(&alice)
            .unwrap()
            .into_iter()
            .map(|r| proofs::get(&p.b.store, r.message_id).unwrap().unwrap())
            .collect();
    Selection {
        created_at: NOW,
        category: Category::Harassment,
        reporter: p.b.fingerprint(),
        reported: stored_card(&p.b, alice),
        devices: Vec::new(),
        proofs,
        invitation: None,
    }
}

/// Lot 2.1: a report built from the store opens with the moderation key,
/// every item verified, with what it showed, its device's name, the
/// reporter and the reported identity's exclusion entry.
#[test]
fn build_then_open_verifies_every_item() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    alice_sends(&mut p, &["un", "deux", "trois"]);
    let key = moderation(&mut p.rng);
    let all = p.b.reportable_messages(&alice).unwrap();
    // The pair's first message, then the three.
    assert_eq!(all.len(), 4);
    let texts: Vec<_> = all.iter().map(|r| r.shown.text.clone().unwrap()).collect();
    assert_eq!(&texts[1..], ["un", "deux", "trois"]);
    let chosen: Vec<_> = all[1..].iter().map(|r| r.message_id).collect();
    let file =
        p.b.build_report(
            &alice,
            &chosen,
            Category::Spam,
            key.public(),
            NOW + 9,
            &mut p.rng,
        )
        .unwrap();
    assert!(file.len() <= MAX_FILE_LEN);

    let opened = report::open(&file, &key).unwrap();
    assert_eq!(opened.created_at, NOW + 9);
    assert_eq!(opened.category, Category::Spam);
    assert_eq!(opened.reporter, bob);
    assert_eq!(opened.reported_fingerprint(), alice);
    assert_eq!(opened.exclusion_entry, exclusion_entry(&alice));
    assert!(opened.invitation.is_none());
    assert_eq!(opened.items.len(), 3);
    let a_cert = stored_card(&p.b, alice).devices.certs[0].clone();
    for (item, text) in opened.items.iter().zip(["un", "deux", "trois"]) {
        assert_eq!(item.verdict, Ok(()), "{text}");
        assert_eq!(item.shown.as_ref().unwrap().text.as_deref(), Some(text));
        assert_eq!(item.device_id, a_cert.device.id());
        assert_eq!(item.device_name.as_deref(), Some(a_cert.name.as_str()));
        assert_eq!(item.sent_at, NOW);
    }
}

/// Lot 2.1: a report with no message is allowed (today's report, plus my
/// code and the contact's card).
#[test]
fn a_report_may_carry_no_message() {
    let mut p = pair();
    let alice = p.a.fingerprint();
    let key = moderation(&mut p.rng);
    let file =
        p.b.build_report(&alice, &[], Category::Other, key.public(), NOW, &mut p.rng)
            .unwrap();
    let opened = report::open(&file, &key).unwrap();
    assert!(opened.items.is_empty());
    assert_eq!(opened.reported_fingerprint(), alice);
}

/// Lot 2.1: an item whose text, date, device or recipient was changed
/// after it was received is reported unverified, with its reason; the
/// others still verify.
#[test]
fn an_altered_item_is_unverified_with_its_reason() {
    let mut p = pair();
    alice_sends(&mut p, &["vrai"]);
    let key = moderation(&mut p.rng);
    let stranger = DeviceKeys::generate(&mut p.rng);
    let base = selection_of_all(&p);
    let last = base.proofs.len() - 1;
    let open_with = |p: &mut Pair, edit: &dyn Fn(&mut Selection)| {
        let mut s = selection_of_all(p);
        edit(&mut s);
        let file = report::build(s, key.public(), &mut p.rng).unwrap();
        report::open(&file, &key).unwrap()
    };

    let text = open_with(&mut p, &|s| {
        s.proofs[last].body = postcard::to_allocvec(&Body::Text("faux".into())).unwrap();
    });
    assert_eq!(text.items[last].verdict, Err(Unverified::Signature));
    assert_eq!(
        text.items[last].shown.as_ref().unwrap().text.as_deref(),
        Some("faux")
    );
    assert_eq!(text.items[0].verdict, Ok(()));

    let date = open_with(&mut p, &|s| s.proofs[last].sent_at += 1);
    assert_eq!(date.items[last].verdict, Err(Unverified::Signature));

    let device = open_with(&mut p, &|s| s.proofs[last].device = stranger.public().id());
    assert_eq!(device.items[last].verdict, Err(Unverified::UnknownDevice));

    let recipient = open_with(&mut p, &|s| s.reporter = Fingerprint([9; 32]));
    assert!(
        recipient
            .items
            .iter()
            .all(|i| i.verdict == Err(Unverified::Signature))
    );
}

/// Lot 2.1: a device of another identity, with a valid certificate, does
/// not vouch for the reported identity.
#[test]
fn a_device_of_another_identity_is_refused() {
    let mut p = pair();
    alice_sends(&mut p, &["à moi"]);
    let key = moderation(&mut p.rng);
    let mut s = selection_of_all(&p);
    // Bob's own device certificate, named in place of Alice's device.
    let bob_cert = stored_card(&p.a, p.b.fingerprint()).devices.certs[0].clone();
    let last = s.proofs.len() - 1;
    s.proofs[last].device = bob_cert.device.id();
    s.devices = vec![bob_cert];
    let file = report::build(s, key.public(), &mut p.rng).unwrap();
    let opened = report::open(&file, &key).unwrap();
    assert_eq!(opened.items[last].verdict, Err(Unverified::OtherIdentity));
}

/// Lot 2.1: a message of a device the contact removed since still
/// verifies, through the certificate the store kept (`proof_devices`).
#[test]
fn a_removed_device_still_verifies() {
    let (_dir, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let tablet = t.device.public();
    for pk in t
        .send_text(&bob, "depuis la tablette", NOW, &mut rng)
        .unwrap()
    {
        let _ = b.receive(&pk.encode(), "t", NOW, &mut rng);
    }
    for pk in &a.remove_device(tablet.id(), NOW + 5, &mut rng).unwrap() {
        let _ = b.receive(&pk.encode(), "t", NOW + 5, &mut rng);
    }
    assert!(
        !stored_card(&b, alice)
            .devices
            .certs
            .iter()
            .any(|c| c.device == tablet)
    );
    let row = b
        .reportable_messages(&alice)
        .unwrap()
        .into_iter()
        .find(|r| r.shown.text.as_deref() == Some("depuis la tablette"))
        .unwrap();
    let key = ModerationKey::generate(&mut rng).0;
    let file = b
        .build_report(
            &alice,
            &[row.message_id],
            Category::Spam,
            key.public(),
            NOW + 6,
            &mut rng,
        )
        .unwrap();
    let opened = report::open(&file, &key).unwrap();
    assert_eq!(opened.items.len(), 1);
    assert_eq!(opened.items[0].verdict, Ok(()));
    assert_eq!(opened.items[0].device_id, tablet.id());
    assert!(opened.items[0].device_name.is_some());
}

/// A photo with a known key, waveform-free, with a BlurHash.
fn photo(size: u64) -> MediaRef {
    let padded = padded_size(size);
    MediaRef {
        kind: MediaKind::Photo as u8,
        source: MediaSource::Attachment(Box::new(AttachmentRef {
            key: FileKey::from_bytes(&[0xA7; 32]),
            plain_hash: [0x5C; 32],
            chunks: chunk_count(padded),
            padded_size: padded,
            size,
            mime: "image/jpeg".into(),
            duration_ms: None,
            waveform: None,
            file_name: None,
            blurhash: Some("LEHV6nWB2yk8pyo0adR*.7kCMdnj".into()),
            holders: vec![HolderNode {
                id: [8; 32],
                addr: "192.0.2.1:4433".parse().unwrap(),
            }],
            expires_at: NOW + 86_400,
        })),
        width: 1200,
        height: 800,
    }
}

/// Lot 2.1: an attachment is reported by its description (kind, type,
/// size), verified, and its key never enters the file.
#[test]
fn an_attachment_is_described_without_its_key() {
    let mut p = pair();
    let alice = p.a.fingerprint();
    let body = ExtContent::Attachments {
        items: vec![photo(2_300_000)],
        caption: "regarde".into(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let pk = seal_to_b(&mut p, &body, 0x41);
    p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    let row = p.b.reportable_messages(&alice).unwrap().pop().unwrap();
    let described = ShownMedia::Attachment {
        kind: MediaKind::Photo as u8,
        mime: "image/jpeg".into(),
        size: 2_300_000,
        duration_ms: None,
        file_name: None,
    };
    assert_eq!(row.shown.text.as_deref(), Some("regarde"));
    assert_eq!(row.shown.media, std::slice::from_ref(&described));

    let key = moderation(&mut p.rng);
    let file =
        p.b.build_report(
            &alice,
            &[row.message_id],
            Category::Illegal,
            key.public(),
            NOW,
            &mut p.rng,
        )
        .unwrap();
    let plain = key.open(&file).unwrap();
    assert!(
        !plain.windows(32).any(|w| w == [0xA7; 32]),
        "the file key left the phone"
    );
    assert!(
        !plain.windows(32).any(|w| w == [0x5C; 32]),
        "the plaintext hash left: it would confirm a guessed file"
    );
    assert!(
        !plain.windows(8).any(|w| w == b"LEHV6nWB"),
        "the preview left"
    );
    let opened = report::open(&file, &key).unwrap();
    assert_eq!(opened.items[0].verdict, Ok(()));
    let shown = opened.items[0].shown.as_ref().unwrap();
    assert_eq!(shown.media, [described]);
    assert_eq!(shown.text.as_deref(), Some("regarde"));
}

/// Lot 2.1: over the caps, nothing is built or opened.
#[test]
fn a_report_over_its_caps_is_refused() {
    let mut p = pair();
    let alice = p.a.fingerprint();
    let key = moderation(&mut p.rng);
    let mut s = selection_of_all(&p);
    let one = s.proofs[0].clone();
    s.proofs = vec![one; MAX_ITEMS + 1];
    assert!(matches!(
        report::build(s, key.public(), &mut p.rng),
        Err(CoreError::TooLarge)
    ));
    let ids = vec![MessageId([1; 16]); MAX_ITEMS + 1];
    assert!(matches!(
        p.b.build_report(&alice, &ids, Category::Spam, key.public(), NOW, &mut p.rng),
        Err(CoreError::TooLarge)
    ));
    // A hundred texts of the longest length fit.
    let mut s = selection_of_all(&p);
    let mut long = s.proofs[0].clone();
    long.body =
        postcard::to_allocvec(&Body::Text("x".repeat(crate::envelope::MAX_TEXT_LEN))).unwrap();
    s.proofs = vec![long; MAX_ITEMS];
    let file = report::build(s, key.public(), &mut p.rng).unwrap();
    assert!(file.len() <= MAX_FILE_LEN);
    // A file over the cap is not even unsealed.
    assert!(matches!(
        report::open(&vec![1u8; MAX_FILE_LEN + 1], &key),
        Err(CoreError::TooLarge)
    ));
}

/// Lot 2.1: another key, or an altered or truncated file, opens nothing.
#[test]
fn opening_fails_closed() {
    let mut p = pair();
    let alice = p.a.fingerprint();
    alice_sends(&mut p, &["secret"]);
    let key = moderation(&mut p.rng);
    let other = moderation(&mut p.rng);
    let ids: Vec<_> =
        p.b.reportable_messages(&alice)
            .unwrap()
            .iter()
            .map(|r| r.message_id)
            .collect();
    let file =
        p.b.build_report(&alice, &ids, Category::Spam, key.public(), NOW, &mut p.rng)
            .unwrap();
    assert!(matches!(
        report::open(&file, &other),
        Err(CoreError::Crypto)
    ));
    let mut altered = file.clone();
    *altered.last_mut().unwrap() ^= 1;
    assert!(matches!(
        report::open(&altered, &key),
        Err(CoreError::Crypto)
    ));
    assert!(matches!(
        report::open(&file[..file.len() - 1], &key),
        Err(CoreError::Crypto)
    ));
    assert!(matches!(report::open(&[], &key), Err(CoreError::Crypto)));
}

/// Lot 2.1: only proven messages received from this contact can be
/// joined; a message I sent, or one of another conversation, cannot.
#[test]
fn only_received_messages_of_the_contact_are_reportable() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    for pk in p.b.send_text(&alice, "de Bob", NOW, &mut p.rng).unwrap() {
        p.a.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    }
    let mine = p.b.messages_with(&alice, NOW).unwrap().pop().unwrap();
    assert_eq!(mine.body, "de Bob");
    assert!(
        p.b.reportable_messages(&alice)
            .unwrap()
            .iter()
            .all(|r| r.message_id != mine.message_id)
    );
    let key = moderation(&mut p.rng);
    assert!(matches!(
        p.b.build_report(
            &alice,
            &[mine.message_id],
            Category::Spam,
            key.public(),
            NOW,
            &mut p.rng
        ),
        Err(CoreError::Malformed("message not reportable"))
    ));
    assert!(matches!(
        p.b.reportable_messages(&Fingerprint([3; 32])),
        Err(CoreError::UnknownContact)
    ));
    // Alice's report on Bob carries Bob's message, verified for her.
    let theirs = p.a.reportable_messages(&bob).unwrap();
    let file =
        p.a.build_report(
            &bob,
            &[theirs.last().unwrap().message_id],
            Category::Spam,
            key.public(),
            NOW,
            &mut p.rng,
        )
        .unwrap();
    let opened = report::open(&file, &key).unwrap();
    assert_eq!(opened.items[0].verdict, Ok(()));
    assert_eq!(opened.reporter, alice);
}

/// Lot 2.1: from a contact request, the report carries the requester's
/// card and its invitation, verified; the held messages are not joined.
#[test]
fn a_request_report_carries_the_verified_invitation() {
    let (_da, a, _db, b, mut rng) = bob_with_request(NOW);
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let key = ModerationKey::generate(&mut rng).0;
    let file = b
        .build_request_report(&alice, Category::Spam, key.public(), NOW, &mut rng)
        .unwrap();
    let opened = report::open(&file, &key).unwrap();
    assert_eq!(opened.reported_fingerprint(), alice);
    assert_eq!(opened.reporter, bob);
    assert!(opened.items.is_empty());
    let invitation = opened.invitation.unwrap();
    assert_eq!(invitation.verdict, Ok(()));
    assert!(invitation.shown.unwrap().request);
    assert!(matches!(
        b.build_request_report(
            &Fingerprint([3; 32]),
            Category::Spam,
            key.public(),
            NOW,
            &mut rng
        ),
        Err(CoreError::UnknownContact)
    ));
}
