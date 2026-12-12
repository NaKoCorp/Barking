//! The frank (anti-abuse plan, lot 1): one per recipient device, checked
//! before any effect of a received envelope, and the proofs a recipient
//! keeps of what it shows (spec §4.2).

use super::*;
use crate::content::MIN_TTL_SECS;
use crate::core::proofs;
use crate::core::receive::R_FRANK;
use crate::envelope::{Frank, Proof, Recipient, is_franked};

/// The session states of `c`: what a refused envelope must leave alone.
fn states(c: &Core) -> Vec<([u8; 16], Vec<u8>, u64)> {
    let mut rows: Vec<_> = c
        .store
        .all_sessions()
        .unwrap()
        .into_iter()
        .map(|s| (s.session_id, s.state.clone(), s.last_rx))
        .collect();
    rows.sort();
    rows
}

/// The `(salt, sig)` of every proof `c` keeps.
fn franks(c: &Core) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut st = c
        .store
        .conn()
        .prepare("SELECT salt, sig FROM message_proofs")
        .unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// The proof `c` keeps of the last message of its conversation with `fp`.
fn last_proof(c: &Core, fp: Fingerprint) -> Proof {
    let row = c.messages_with(&fp, NOW).unwrap().pop().unwrap();
    proofs::get(&c.store, row.message_id).unwrap().unwrap()
}

/// `body` with `frank`, sealed in Alice's best session (with Bob, or with
/// her other device).
fn franked(p: &mut Pair, id: [u8; 16], body: Body, frank: Option<Frank>) -> Packet {
    let pt = postcard::to_allocvec(&Envelope {
        sent_at: NOW,
        ack_secret: id,
        message_id: id,
        body,
        frank,
    })
    .unwrap();
    forge(&mut p.a, &pt, ack::packet_id_for(&id), &mut p.rng)
}

/// Lot 1.3: a frank that is not the sealing device's, for me, over this
/// very body, is refused before any effect: quarantined, no ack, no session
/// written, nothing shown or kept. A valid one is accepted and kept.
#[test]
fn frank_is_checked_before_any_effect() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let stranger = DeviceKeys::generate(&mut p.rng);
    let shown = p.b.messages_with(&alice, NOW).unwrap().len();
    let kept = count_table(&p.b, "message_proofs");
    let cases = [
        "signature",
        "recipient",
        "recipient device",
        "device",
        "body",
        "missing",
        "where none belongs",
    ];
    for (i, what) in cases.into_iter().enumerate() {
        let id = [0x60 + u8::try_from(i).unwrap(); 16];
        let text = Body::Text("x".into());
        let good = frank_by(&p.a, &p.b, id, NOW, &text);
        let b_dev = p.b.device.public().id();
        let (body, frank) = match what {
            "signature" => {
                let mut bad = good;
                bad.sig[0] ^= 1;
                (text, Some(bad))
            }
            "recipient" => {
                let wrong = frank_for(&p.a, &alice, b_dev, id, NOW, &text);
                (text, Some(wrong))
            }
            // Another salt: the frank of a copy for another of Bob's devices.
            "recipient device" => {
                let other = DeviceId([9; 16]);
                let wrong = frank_for(&p.a, &bob, other, id, NOW, &text);
                (text, Some(wrong))
            }
            "device" => {
                let wrong = Frank::sign(&stranger, &bob, &b_dev, &id, NOW, &text).unwrap();
                (text, Some(wrong))
            }
            "body" => (Body::Text("y".into()), Some(good)),
            "missing" => (text, None),
            // A padding is never franked: one encoding per content.
            _ => {
                let padding = ExtContent::Padding.to_body();
                let frank = frank_by(&p.a, &p.b, id, NOW, &padding);
                (padding, Some(frank))
            }
        };
        let pk = franked(&mut p, id, body, frank);
        let before = states(&p.b);
        let got = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
        assert_eq!(reason(got), R_FRANK, "{what}");
        assert_eq!(states(&p.b), before, "{what}");
        assert_eq!(acks_for(&mut p.b, &pk), 0, "{what}");
        assert_eq!(
            p.b.messages_with(&alice, NOW).unwrap().len(),
            shown,
            "{what}"
        );
        assert_eq!(count_table(&p.b, "message_proofs"), kept, "{what}");
    }
    // The session still works, and a valid frank is accepted and kept.
    let id = [0x6f; 16];
    let text = Body::Text("ok".into());
    let good = frank_by(&p.a, &p.b, id, NOW, &text);
    let pk = franked(&mut p, id, text, Some(good));
    let got = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Message { .. }), "{got:?}");
    assert_eq!(acks_for(&mut p.b, &pk), 1);
    let proof = last_proof(&p.b, alice);
    assert_eq!(proof.frank, good);
    assert!(proof.verifies(&p.a.device.public(), &bob));
    assert!(!proof.verifies(&p.a.device.public(), &alice));
    assert!(!proof.verifies(&stranger.public(), &bob));
}

/// Alice's first message to Bob, who does not know her, carrying `env`.
fn initial_with(a: &Core, b: &Core, env: &Envelope, rng: &mut StdRng) -> Packet {
    let row = best_session(a);
    let init = de_init(row.pending_initial.as_deref().unwrap()).unwrap();
    let mut ratchet = de_state(&row.state).unwrap();
    let peer = b.device.public();
    let pq_ek = own_bundle(&b.store, &b.device).unwrap().bundle.pq_ek;
    crate::envelope::seal(
        env,
        &mut ratchet,
        &row.ad,
        Some((&init, &peer.dh, &pq_ek)),
        intro_mailbox(&peer, day_of(NOW), &b.intro().unwrap()).unwrap(),
        NOW,
        rng,
    )
    .unwrap()
}

/// Lot 1.3, unknown sender: the frank of a first message is checked
/// against the device its `InitialMessage` names before the packet is held.
#[test]
fn unknown_sender_frank_is_checked_before_holding() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    let genuine = a.send_text(&bob, "un", NOW, &mut rng).unwrap().remove(0);
    let id = [0x71; 16];
    let body = Body::Text("deux".into());
    let mut frank = frank_by(&a, &b, id, NOW, &body);
    frank.sig[5] ^= 1;
    let env = Envelope {
        sent_at: NOW,
        ack_secret: id,
        message_id: id,
        body,
        frank: Some(frank),
    };
    let forged = initial_with(&a, &b, &env, &mut rng);
    let got = b.receive(&forged.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), R_FRANK);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    assert_eq!(count_table(&b, "pending_initials"), 0);
    // The genuine one is held.
    let got = b.receive(&genuine.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), R_UNKNOWN_SENDER);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
}

/// Lot 1.3 and 1.4: a contact request keeps the frank of its invitation;
/// its held messages, replayed at acceptance, verify again and are kept
/// with their proofs.
#[test]
fn held_request_keeps_its_invitation_and_replays_verified() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let invitation = proofs::invitation(&b.store, alice).unwrap().unwrap();
    assert_eq!(invitation.device, a.device.public().id());
    assert!(invitation.verifies(&a.device.public(), &bob));
    assert!(matches!(
        invitation.decode_body().unwrap(),
        Body::Ext { kind, .. } if kind == crate::content::KIND_CONTACT_REQUEST
    ));
    let accepted = b.accept_request(&alice, None, NOW, &mut rng).unwrap();
    assert_eq!(replayed_texts(&accepted.replayed), ["un", "deux"]);
    let rows = b.messages_with(&alice, NOW).unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        let proof = proofs::get(&b.store, row.message_id).unwrap().unwrap();
        assert!(proof.verifies(&a.device.public(), &bob), "{}", row.body);
        assert_eq!(proof.decode_body().unwrap(), Body::Text(row.body.clone()));
    }
    assert!(
        proofs::device_certificate(&b.store, a.device.public().id())
            .unwrap()
            .is_some()
    );
}

/// Lot 1.2: a message to a contact with two devices carries one frank per
/// device, each with its own (derived) salt and signature, each verifying for the
/// contact's identity.
#[test]
fn one_frank_per_recipient_device() {
    let (_dir, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let packets = b.send_text(&alice, "à vous deux", NOW, &mut rng).unwrap();
    for pk in &packets {
        let _ = a.receive(&pk.encode(), "t", NOW, &mut rng);
        let _ = t.receive(&pk.encode(), "t", NOW, &mut rng);
    }
    let (on_a, on_t) = (franks(&a), franks(&t));
    assert_eq!((on_a.len(), on_t.len()), (1, 1));
    assert_ne!(on_a[0].0, on_t[0].0, "salt");
    assert_ne!(on_a[0].1, on_t[0].1, "signature");
    for c in [&a, &t] {
        assert!(last_proof(c, bob).verifies(&b.device.public(), &alice));
    }
}

/// Lot 1.4: a proof is kept for each message shown, placeholders
/// included, and leaves with it: deleted, expired, or its whole
/// conversation erased. The device certificate leaves with its last proof.
#[test]
fn proofs_leave_with_their_messages() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let a_dev = p.a.device.public().id();
    // The pair exchanged one message already.
    assert_eq!(count_table(&p.b, "message_proofs"), 1);
    assert_eq!(count_table(&p.b, "proof_devices"), 1);
    let cert = proofs::device_certificate(&p.b.store, a_dev)
        .unwrap()
        .unwrap();
    assert_eq!(cert.device, p.a.device.public());

    // Deleted.
    for pk in p.a.send_text(&bob, "à effacer", NOW, &mut p.rng).unwrap() {
        p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    }
    assert_eq!(count_table(&p.b, "message_proofs"), 2);
    let row = p.b.messages_with(&alice, NOW).unwrap().pop().unwrap();
    p.b.delete_message(row.id, NOW, &mut p.rng).unwrap();
    assert!(proofs::get(&p.b.store, row.message_id).unwrap().is_none());
    assert_eq!(count_table(&p.b, "message_proofs"), 1);

    // An ephemeral message, expired.
    let ttl = MIN_TTL_SECS;
    for pk in
        p.a.send_message(&bob, "éphémère", None, Some(ttl), NOW, &mut p.rng)
            .unwrap()
    {
        p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    }
    let row = p.b.messages_with(&alice, NOW).unwrap().pop().unwrap();
    assert!(proofs::get(&p.b.store, row.message_id).unwrap().is_some());
    p.b.mark_seen(&[row.id], NOW, &mut p.rng).unwrap();
    assert_eq!(
        p.b.expire_ephemeral(NOW + u64::from(ttl)).unwrap(),
        [row.id]
    );
    assert!(proofs::get(&p.b.store, row.message_id).unwrap().is_none());

    // A placeholder for content this version cannot show.
    let pk = seal_to_b(&mut p, &ext(999, UnknownPolicy::ShowUpdate), 0x33);
    let got = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::NeedsUpdate { .. }), "{got:?}");
    assert!(last_proof(&p.b, alice).verifies(&p.a.device.public(), &bob));
    assert_eq!(count_table(&p.b, "message_proofs"), 2);

    // The whole conversation erased: every proof goes, and the device's
    // certificate with the last one.
    let rows: Vec<i64> =
        p.b.messages_with(&alice, NOW)
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect();
    p.b.delete_messages(&rows, NOW, &mut p.rng).unwrap();
    assert_eq!(count_table(&p.b, "message_proofs"), 0);
    assert_eq!(count_table(&p.b, "proof_devices"), 0);
    // Nothing is kept of what one sends.
    assert_eq!(count_table(&p.a, "message_proofs"), 1);
}

/// Lot 1.4: the certificate of a device stays while a proof names it, so
/// that its message remains provable after its owner removed it.
#[test]
fn device_certificate_outlives_its_removal() {
    let (_dir, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let tablet = t.device.public();
    for pk in t
        .send_text(&bob, "depuis la tablette", NOW, &mut rng)
        .unwrap()
    {
        let _ = b.receive(&pk.encode(), "t", NOW, &mut rng);
    }
    let row = b.messages_with(&alice, NOW).unwrap().pop().unwrap();
    assert_eq!(row.body, "depuis la tablette");
    let removal = a.remove_device(tablet.id(), NOW + 5, &mut rng).unwrap();
    for pk in &removal {
        let _ = b.receive(&pk.encode(), "t", NOW + 5, &mut rng);
    }
    // Bob's card of Alice no longer lists the tablet ...
    assert!(
        !stored_card(&b, alice)
            .devices
            .certs
            .iter()
            .any(|c| c.device == tablet)
    );
    // ... but its message still proves through the kept certificate.
    let cert = proofs::device_certificate(&b.store, tablet.id())
        .unwrap()
        .unwrap();
    assert_eq!(cert.device, tablet);
    assert_eq!(cert.root.fingerprint(), alice);
    cert.verify().unwrap();
    let proof = proofs::get(&b.store, row.message_id).unwrap().unwrap();
    assert_eq!(proof.device, tablet.id());
    assert!(proof.verifies(&cert.device, &bob));
}

/// Which envelopes carry a frank: toward a contact, all but the contents
/// never shown; between my own devices, none.
#[test]
fn franked_only_toward_a_contact_and_for_what_can_be_shown() {
    let shown = [
        Body::Text("x".into()),
        ext(999, UnknownPolicy::Ignore),
        ExtContent::ContactRequest { card_hash: [1; 32] }.to_body(),
    ];
    let never_shown = [
        ExtContent::Padding.to_body(),
        ExtContent::RequestAccepted {
            replayed: Vec::new(),
        }
        .to_body(),
        ExtContent::AttachmentAsk { id: [1; 16] }.to_body(),
        ExtContent::AttachmentReceived { ids: vec![[1; 16]] }.to_body(),
    ];
    for body in &shown {
        assert!(is_franked(body, false), "{body:?}");
        assert!(!is_franked(body, true), "{body:?}");
    }
    for body in &never_shown {
        assert!(!is_franked(body, false), "{body:?}");
    }
    // As sealed: 65 bytes toward a contact, 1 between my devices.
    let mut rng = StdRng::seed_from_u64(4);
    let me = DeviceKeys::generate(&mut rng);
    let fp = Fingerprint([5; 32]);
    let to = |own| Recipient {
        to: &fp,
        device: DeviceId([6; 16]),
        own,
    };
    let text = Body::Text("x".into());
    let contact = Envelope::new(&me, to(false), NOW, [7; 16], text.clone(), &mut rng).unwrap();
    let mine = Envelope::new(&me, to(true), NOW, [7; 16], text, &mut rng).unwrap();
    assert!(contact.frank.is_some() && mine.frank.is_none());
    let len = |e: &Envelope| postcard::to_allocvec(e).unwrap().len();
    assert_eq!(len(&contact) - len(&mine), 64);
    assert!(contact.frank_verifies(&me.public(), to(false)));
    assert!(mine.frank_verifies(&me.public(), to(true)));
    assert!(!mine.frank_verifies(&me.public(), to(false)));
    assert!(!contact.frank_verifies(&me.public(), to(true)));
    // Deterministic: a resend carries the same frank; another recipient
    // device, another salt and another signature.
    let again = Envelope::new(
        &me,
        to(false),
        NOW,
        [7; 16],
        Body::Text("x".into()),
        &mut rng,
    )
    .unwrap();
    assert_eq!(again.frank, contact.frank);
    let tablet = Recipient {
        to: &fp,
        device: DeviceId([8; 16]),
        own: false,
    };
    let other = Envelope::new(&me, tablet, NOW, [7; 16], Body::Text("x".into()), &mut rng).unwrap();
    assert_ne!(other.frank, contact.frank);
    assert_ne!(
        crate::envelope::salt(&[7; 16], &DeviceId([6; 16])),
        crate::envelope::salt(&[7; 16], &DeviceId([8; 16]))
    );
}

/// On receive: a padding from a contact without a frank is taken in; an
/// envelope from my own device is refused with a frank and taken in
/// without one.
#[test]
fn unfranked_envelopes_are_taken_in_where_they_belong() {
    let mut p = pair();
    let padding = ExtContent::Padding.to_body();
    let pk = franked(&mut p, [0x41; 16], padding, None);
    let got = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(
        !matches!(got, ReceiveOutcome::Quarantined { .. }),
        "{got:?}"
    );
    assert_eq!(acks_for(&mut p.b, &pk), 1);

    let (_d, mut a, mut t, mut rng) = linked();
    // A session both ways between Alice's devices: syncs of a new contact.
    let (_db, b) = party("b", 2);
    let bob = a
        .add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    deliver_all_at(&mut a, &mut t, NOW, &mut rng);
    t.mark_verified(&bob, NOW, &mut rng).unwrap();
    deliver_all_at(&mut t, &mut a, NOW, &mut rng);
    let body = ext(999, UnknownPolicy::Ignore);
    let frank = frank_by(&a, &t, [0x42; 16], NOW, &body);
    for (id, frank, refused) in [([0x42; 16], Some(frank), true), ([0x43; 16], None, false)] {
        let pt = postcard::to_allocvec(&Envelope {
            sent_at: NOW,
            ack_secret: id,
            message_id: id,
            body: body.clone(),
            frank,
        })
        .unwrap();
        let pk = forge(&mut a, &pt, ack::packet_id_for(&id), &mut rng);
        let got = t.receive(&pk.encode(), "t", NOW, &mut rng).unwrap();
        if refused {
            assert_eq!(reason(got), R_FRANK);
        } else {
            assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
        }
    }
}
