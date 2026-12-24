//! Internal tests of the facade: authenticated but refused packets, forged
//! with the real state of a session (impossible from the public API).

use super::*;
use crate::attachment::NetKind;
use crate::contact::ContactCard;
use crate::content::{ExtContent, MessageRef, UnknownPolicy};
use crate::envelope::{Body, Envelope, SyncOp, Wire, parse_wire};
use crate::handshake::{PrekeyBundle, PrekeySecrets, VersionedBundle};
use crate::identity::{
    DeviceCertificate, DeviceId, DeviceKeys, DeviceList, DevicePublic, RootIdentity,
};
use crate::mailbox::{day_of, rescue_mailbox};
use crate::packet::{ACK_GRACE_SECS, DEFAULT_HOPS, DEFAULT_TTL_SECS, Kind, Tier, ack};
use crate::store::{Direction, MessageId, MessageStatus, ReactionRow, SessionRow};

/// The introduction mailbox of `core`'s device for `day`, under its
/// identity's current introduction secret.
fn own_intro_mailbox(core: &Core, day: u32) -> Option<MailboxId> {
    intro_mailbox(&core.device.public(), day, &core.intro().unwrap())
}
use crate::transparency::{SyncKind, TransparencyEvent};
use rand::SeedableRng;
use rand::rngs::StdRng;
use rusqlite::OptionalExtension;
use tempfile::TempDir;

const NOW: u64 = 1_800_000_000;

fn party(name: &str, seed: u8) -> (TempDir, Core) {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(u64::from(seed));
    let (core, _) = Core::create(&dir.path().join("db"), &[seed; 32], name, NOW, &mut rng).unwrap();
    (dir, core)
}

struct Pair {
    _d: (TempDir, TempDir),
    a: Core,
    b: Core,
    rng: StdRng,
}

/// Alice and Bob with a session established in both directions (no more Initial).
fn pair() -> Pair {
    let (da, mut a) = party("a", 1);
    let (db, mut b) = party("b", 2);
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    let mut rng = StdRng::seed_from_u64(42);
    let p = a.send_text(&b.fingerprint(), "x", NOW, &mut rng).unwrap();
    assert!(matches!(
        b.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    let q = b.send_text(&a.fingerprint(), "y", NOW, &mut rng).unwrap();
    assert!(matches!(
        a.receive(&q[0].encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    Pair {
        _d: (da, db),
        a,
        b,
        rng,
    }
}

fn best_session(c: &Core) -> SessionRow {
    c.store
        .all_sessions()
        .unwrap()
        .into_iter()
        .max_by_key(|s| (s.last_rx, s.created_at))
        .unwrap()
}

/// Encrypts raw `pt` in the best session of `from` (saved state),
/// wrapped in `Wire::Normal` toward the peer's session mailbox.
fn forge(from: &mut Core, pt: &[u8], id: PacketId, rng: &mut StdRng) -> Packet {
    let mut row = best_session(from);
    assert!(row.pending_initial.is_none());
    let mut ratchet = de_state(&row.state).unwrap();
    let msg = ratchet.encrypt(pt, &row.ad, rng).unwrap();
    row.state = ser_state(&ratchet).unwrap();
    from.store.put_session(&row).unwrap();
    let payload = postcard::to_allocvec(&Wire::Normal { msg }).unwrap();
    Packet {
        kind: Kind::Message,
        hops: DEFAULT_HOPS,
        tier: Tier::fit(payload.len()).unwrap(),
        id,
        expires_at: u32::MAX,
        mailbox: session_mailbox(&row.mailbox_secret, &row.contact_device, day_of(NOW)),
        payload,
    }
}

/// A frank by the device of `from` for the device `device` of the identity
/// `to`, over these envelope fields.
fn frank_for(
    from: &Core,
    to: &Fingerprint,
    device: DeviceId,
    id: [u8; 16],
    sent_at: u64,
    body: &Body,
) -> crate::envelope::Frank {
    crate::envelope::Frank::sign(&from.device, to, &device, &id, sent_at, body).unwrap()
}

/// The frank `seal_split` computes for a message from `from` to `to`.
fn frank_by(
    from: &Core,
    to: &Core,
    id: [u8; 16],
    sent_at: u64,
    body: &Body,
) -> crate::envelope::Frank {
    frank_for(
        from,
        &to.fingerprint(),
        to.device.public().id(),
        id,
        sent_at,
        body,
    )
}

/// The plaintext of an envelope `from` sends to `to`: a text, franked.
fn envelope_bytes(from: &Core, to: &Core, secret: [u8; 16], sent_at: u64, text: &str) -> Vec<u8> {
    let body = Body::Text(text.into());
    postcard::to_allocvec(&Envelope {
        sent_at,
        ack_secret: secret,
        message_id: secret,
        frank: Some(frank_by(from, to, secret, sent_at, &body)),
        body,
    })
    .unwrap()
}

fn reason(o: ReceiveOutcome) -> String {
    match o {
        ReceiveOutcome::Quarantined { reason } => reason,
        other => panic!("Quarantined expected, got {other:?}"),
    }
}

#[test]
fn intro_mailboxes_computed_once_per_key_and_day() {
    // Final review I5: the introduction mailboxes (a scalar multiplication
    // each) are computed once per (key, day), not for every packet.
    let mut p = pair();
    let bob = p.b.fingerprint();
    let alice = p.a.fingerprint();
    let days = u32::try_from(receive::accepted_days(NOW).len()).unwrap();
    for i in 0..5 {
        for pkt in
            p.a.send_text(&bob, &format!("m{i}"), NOW, &mut p.rng)
                .unwrap()
        {
            p.b.receive(&pkt.encode(), "t", NOW, &mut p.rng).unwrap();
        }
        // A packet in none of Bob's mailboxes is checked against both.
        let mut stray =
            p.b.send_text(&alice, "x", NOW, &mut p.rng)
                .unwrap()
                .remove(0);
        stray.mailbox = crate::packet::MailboxId([0xab; 16]);
        p.b.receive(&stray.encode(), "t", NOW, &mut p.rng).unwrap();
    }
    assert!(
        p.b.intro_memo.computed() <= 2 * days,
        "{}",
        p.b.intro_memo.computed()
    );
}

#[test]
fn card_too_large_for_a_packet_is_logged() {
    // Final review M3: a card update that does not fit a packet is not
    // sent, and the log says so instead of skipping it silently.
    let mut p = pair();
    let bob = p.b.fingerprint();
    let mut card = p.a.contact_card("Alice").unwrap();
    let bundle = card.bundles[0].clone();
    card.bundles = vec![bundle; 64];
    assert!(!crate::envelope::fits_normal(&Body::CardUpdate(Box::new(
        card.clone()
    ))));
    let before = p.a.pending_outbox(NOW).unwrap().len();
    let Core { store, device, .. } = &mut p.a;
    store
        .transaction(|tx| rotation::send_current_to(tx, device, bob, Some(&card), NOW, &mut p.rng))
        .unwrap();
    // Only the bundle update left.
    assert_eq!(p.a.pending_outbox(NOW).unwrap().len(), before + 1);
    let log = p.a.transparency_log(50).unwrap();
    assert!(
        log.iter()
            .any(|(_, e)| *e == TransparencyEvent::CardSkipped { contact: bob }),
        "{log:?}"
    );
}

#[test]
fn authenticated_malformed_envelope_keeps_ratchet_and_quarantines() {
    let mut p = pair();
    let before = best_session(&p.b).state.clone();
    let id = PacketId([7; 16]);
    let bad = forge(&mut p.a, &[0xff, 0xff, 0xff], id, &mut p.rng);
    let r = reason(p.b.receive(&bad.encode(), "t", NOW, &mut p.rng).unwrap());
    assert_eq!(r, "authenticated but malformed content");
    // The advanced ratchet state is saved: a replay no longer decrypts.
    // (Without an authenticated ack secret, nothing is marked seen.)
    assert_ne!(best_session(&p.b).state, before);
    assert_eq!(
        reason(p.b.receive(&bad.encode(), "t", NOW, &mut p.rng).unwrap()),
        "decryption impossible"
    );
    // Nothing appears in the history, and the conversation continues.
    assert_eq!(p.b.messages_with(&p.a.fingerprint(), NOW).unwrap().len(), 2);
    let next =
        p.a.send_text(&p.b.fingerprint(), "suite", NOW, &mut p.rng)
            .unwrap();
    match p
        .b
        .receive(&next[0].encode(), "t", NOW, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { text, .. } => assert_eq!(text, "suite"),
        other => panic!("{other:?}"),
    }
    // The log contains only fixed reasons.
    for (_, e) in p.b.transparency_log(100).unwrap() {
        if let TransparencyEvent::DecryptFailed { reason, .. } = e {
            assert!(!reason.contains('\u{fffd}'));
        }
    }
}

#[test]
fn packet_id_not_bound_to_ack_secret_quarantined() {
    let mut p = pair();
    let secret = ack::new_secret(&mut p.rng);
    let env = envelope_bytes(&p.a, &p.b, secret, NOW, "x");
    let bad = forge(&mut p.a, &env, PacketId([9; 16]), &mut p.rng);
    let r = reason(p.b.receive(&bad.encode(), "t", NOW, &mut p.rng).unwrap());
    assert_eq!(r, "inconsistent packet identifier");
}

#[test]
fn contact_reusing_my_packet_id_is_quarantined_not_err() {
    // Bob knows the ack secret of my message: he could forge a
    // message carrying the same identifier (UNIQUE column in the database).
    let mut p = pair();
    let mine =
        p.a.send_text(&p.b.fingerprint(), "to Bob", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    let ReceiveOutcome::Message { ack: ack_pkt, .. } =
        p.b.receive(&mine.encode(), "t", NOW, &mut p.rng).unwrap()
    else {
        panic!("Message expected");
    };
    let mut secret = [0u8; 16];
    secret.copy_from_slice(&ack_pkt.payload[16..32]);
    let env = envelope_bytes(&p.b, &p.a, secret, NOW, "trap");
    let evil = forge(&mut p.b, &env, mine.id, &mut p.rng);
    let out = p.a.receive(&evil.encode(), "t", NOW, &mut p.rng);
    assert_eq!(reason(out.unwrap()), "packet identifier already used");
}

#[test]
fn stale_or_future_sent_at_quarantined() {
    let mut p = pair();
    for sent_at in [NOW - MAX_AGE_SECS - 1, NOW + MAX_FUTURE_SECS + 1] {
        let secret = ack::new_secret(&mut p.rng);
        let env = envelope_bytes(&p.a, &p.b, secret, sent_at, "x");
        let pkt = forge(&mut p.a, &env, ack::packet_id_for(&secret), &mut p.rng);
        let r = reason(p.b.receive(&pkt.encode(), "t", NOW, &mut p.rng).unwrap());
        assert_eq!(r, "message too old or dated in the future");
    }
    // At the exact limits, the message passes.
    for sent_at in [NOW - MAX_AGE_SECS, NOW + MAX_FUTURE_SECS] {
        let secret = ack::new_secret(&mut p.rng);
        let env = envelope_bytes(&p.a, &p.b, secret, sent_at, "ok");
        let pkt = forge(&mut p.a, &env, ack::packet_id_for(&secret), &mut p.rng);
        assert!(matches!(
            p.b.receive(&pkt.encode(), "t", NOW, &mut p.rng).unwrap(),
            ReceiveOutcome::Message { .. }
        ));
    }
}

#[test]
fn at_most_two_sessions_per_device() {
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        None,
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        None,
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    let a_dev = a.device.public().id();
    let b_dev = b.device.public().id();
    let mut rng = StdRng::seed_from_u64(3);
    let mut ids = Vec::new();
    for i in 0..3u64 {
        // Alice forgets her sessions: she opens a new one.
        a.store
            .delete_sessions_for_device(b.fingerprint(), b_dev)
            .unwrap();
        let t = NOW + i * 10;
        let p = a.send_text(&b.fingerprint(), "x", t, &mut rng).unwrap();
        ids.push(a.store.sessions_for(b.fingerprint(), b_dev).unwrap()[0].session_id);
        assert!(matches!(
            b.receive(&p[0].encode(), "t", t, &mut rng).unwrap(),
            ReceiveOutcome::Message { .. }
        ));
    }
    let kept: Vec<[u8; 16]> = b
        .store
        .sessions_for(a.fingerprint(), a_dev)
        .unwrap()
        .iter()
        .map(|s| s.session_id)
        .collect();
    assert_eq!(kept.len(), 2);
    assert!(!kept.contains(&ids[0]), "the oldest is deleted");
    assert!(kept.contains(&ids[1]) && kept.contains(&ids[2]));
}

#[test]
fn seen_rows_are_purged_after_retention() {
    let mut p = pair();
    let old = PacketId([1; 16]);
    p.b.store.mark_seen(old, NOW).unwrap();
    let later = NOW + SEEN_RETENTION_SECS + 1;
    // Any packet for a watched mailbox triggers the purge.
    let me = p.b.device.public();
    let junk = Packet {
        kind: Kind::Message,
        hops: 1,
        tier: Tier::S,
        id: PacketId([2; 16]),
        expires_at: u32::MAX,
        mailbox: intro_mailbox(&me, day_of(later), &p.b.intro().unwrap()).unwrap(),
        payload: vec![1, 2, 3],
    };
    reason(p.b.receive(&junk.encode(), "t", later, &mut p.rng).unwrap());
    assert!(!p.b.store.is_seen(old).unwrap());
}

#[test]
fn session_id_uses_inner_pqxdh_ek() {
    let (_da, mut a) = party("a", 1);
    let (_db, b) = party("b", 2);
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        None,
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    let mut rng = StdRng::seed_from_u64(5);
    let p = a.send_text(&b.fingerprint(), "x", NOW, &mut rng).unwrap();
    let row = best_session(&a);
    let init = de_init(row.pending_initial.as_deref().unwrap()).unwrap();
    assert_eq!(row.session_id, session_id(&init.ek));
    let Wire::Initial { ek: seal_ek, .. } = crate::envelope::parse_wire(&p[0].payload).unwrap()
    else {
        panic!("Initial expected");
    };
    assert_ne!(seal_ek, init.ek, "the sealing ephemeral is distinct");
}

/// Alice has added Bob (not the reverse yet: Bob adds her in the tests) and
/// sent him a first text: her session row still carries `pending_initial`.
fn alice_opened_to_bob() -> (TempDir, Core, TempDir, Core, StdRng) {
    let (da, mut a) = party("a", 1);
    let (db, mut b) = party("b", 2);
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        None,
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        None,
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    let mut rng = StdRng::seed_from_u64(6);
    a.send_text(&b.fingerprint(), "x", NOW, &mut rng).unwrap();
    (da, a, db, b, rng)
}

#[test]
fn known_sender_with_wrong_sig_refused() {
    let (_da, mut a, _db, mut b, mut rng) = alice_opened_to_bob();
    // Alice's Initial now names another signing key than the one of her
    // device in Bob's copy of her card: another device (spec B4), which no
    // contact lists, and whose opening fails (the session binds both keys).
    let mut row = best_session(&a);
    let mut init = de_init(row.pending_initial.as_deref().unwrap()).unwrap();
    let other = DeviceKeys::generate(&mut rng).public().sig;
    init.sig = other;
    row.pending_initial = Some(ser_init(&init).unwrap());
    a.store.put_session(&row).unwrap();
    let p = a.send_text(&b.fingerprint(), "y", NOW, &mut rng).unwrap();
    assert!(matches!(
        parse_wire(&p[0].payload).unwrap(),
        Wire::Initial { .. }
    ));
    assert_eq!(
        reason(b.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap()),
        R_UNDECRYPTABLE
    );
    assert!(b.store.all_sessions().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert!(b.requests().unwrap().is_empty());
}

#[test]
fn relay_rewritten_id_does_not_suppress_genuine_packet() {
    // A relay copies P2's identifier into P1's header.
    let mut p = pair();
    let p1 =
        p.a.send_text(&p.b.fingerprint(), "one", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    let p2 =
        p.a.send_text(&p.b.fingerprint(), "two", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    let mut evil = p1.clone();
    evil.id = p2.id;
    assert_eq!(
        reason(p.b.receive(&evil.encode(), "t", NOW, &mut p.rng).unwrap()),
        "inconsistent packet identifier"
    );
    // The authenticated identifier (P1's) is marked seen, not P2's.
    assert!(p.b.store.is_seen(p1.id).unwrap());
    assert!(!p.b.store.is_seen(p2.id).unwrap());
    match p.b.receive(&p2.encode(), "t", NOW, &mut p.rng).unwrap() {
        ReceiveOutcome::Message { text, .. } => assert_eq!(text, "two"),
        other => panic!("Message expected, got {other:?}"),
    }
}

/// Mallory's card whose only device pairs HER signing key with a third
/// party's X25519 key `dh`. Certificate and card are valid: the proof
/// of possession covers only the signing key.
fn mixed_card(
    dh_of: &DevicePublic,
    bundle_of: Option<&PrekeyBundle>,
    rng: &mut StdRng,
) -> ContactCard {
    let (mroot, _) = RootIdentity::generate(rng);
    let mkeys = DeviceKeys::generate(rng);
    let device = DevicePublic {
        sig: mkeys.public().sig,
        dh: dh_of.dh,
    };
    let bytes = postcard::to_allocvec(&(mroot.public(), device, "tel", NOW)).unwrap();
    let cert = DeviceCertificate {
        root: mroot.public(),
        device,
        name: "tel".into(),
        issued_at: NOW,
        sig: mroot.sign(crate::crypto::labels::DEVICE_CERT, &bytes),
        device_sig: mkeys.sign(crate::crypto::labels::DEVICE_POSSESSION, &bytes),
    };
    cert.verify().unwrap();
    let list = DeviceList::sign(&mroot, 1, vec![cert]).unwrap();
    // Her own key packet unless `bundle_of` lends one: a card carries one
    // per device.
    let mut b = match bundle_of {
        Some(b) => b.clone(),
        None => PrekeySecrets::generate(rng, 0).bundle(&mkeys, false),
    };
    b.device = device;
    b.sig = mkeys.sign(crate::crypto::labels::PREKEYS, &b.signed_bytes());
    b.verify().unwrap();
    let bundles = vec![VersionedBundle::sign(&mkeys, b, 0, NOW)];
    let card = ContactCard::sign(
        &mroot,
        "Alice",
        list,
        bundles,
        Vec::new(),
        crate::contact::TEST_INTRO,
    )
    .unwrap();
    card.verify().unwrap();
    stamped(card)
}

/// `card` with its identity's stamp, at the test parameters: a card
/// signed by hand for a new identity needs one to be added.
pub(super) fn stamped(mut card: ContactCard) -> ContactCard {
    card.stamp = crate::stamp::search(&card.devices.root, 0, None).found;
    card
}

#[test]
fn mixed_card_never_takes_a_senders_initial() {
    // Mallory's card lists Alice's X25519 key with her own signing key
    // (spec B4: a stored card, whatever its alias): Alice's Initial names
    // Alice's full device, and goes to Alice.
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("zz-alice"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    let mut rng = StdRng::seed_from_u64(31);
    let card = mixed_card(&a.device.public(), None, &mut rng);
    // Alias sorted first: the old code would have chosen it.
    b.store
        .upsert_contact(card.fingerprint(), &card.encode(), "aa-mallory", false, 0)
        .unwrap();
    let p = a
        .send_text(&b.fingerprint(), "from Alice", NOW, &mut rng)
        .unwrap();
    match b.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap() {
        ReceiveOutcome::Message { from, .. } => assert_eq!(from, a.fingerprint()),
        other => panic!("Message expected, got {other:?}"),
    }
    assert!(
        b.messages_with(&card.fingerprint(), NOW)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn session_to_mixed_device_fails_at_its_real_owner() {
    // Carol does not know Alice: she accepts Mallory's "mixed" card
    // (Alice's dh key). Her Initial targets Mallory's intro mailbox, which
    // Alice does not watch. Even if it reached her, the device identifiers
    // bound to the associated data make decryption fail: Alice does not take
    // for herself a message meant for Mallory.
    let (_da, mut alice) = party("a", 1);
    let (_dc, mut carol) = party("c", 3);
    alice
        .add_contact(
            &carol.contact_card("Carol").unwrap(),
            Some("carol"),
            NOW,
            &mut StdRng::seed_from_u64(0),
        )
        .unwrap();
    let mut rng = StdRng::seed_from_u64(32);
    let alice_card = alice.contact_card("Alice").unwrap();
    let card = mixed_card(
        &alice.device.public(),
        Some(&alice_card.bundles[0].bundle),
        &mut rng,
    );
    let mallory = carol
        .add_contact(&card, Some("mallory"), NOW, &mut rng)
        .unwrap();
    let p = carol
        .send_text(&mallory, "for Mallory", NOW, &mut rng)
        .unwrap();
    // The intro mailbox binds the signing key: Mallory's key puts the Initial
    // in a mailbox Alice does not watch, so she does not even try to open it.
    assert!(
        !alice
            .watched_mailboxes(NOW)
            .unwrap()
            .contains(&p[0].mailbox)
    );
    assert!(matches!(
        alice.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::NotForUs
    ));
    // Relabelled into Alice's own intro mailbox, the Initial reaches the
    // decryption step: the device identifiers bound to the associated data
    // (Mallory's, not Alice's) make it fail there.
    let mut q = p[0].clone();
    q.mailbox = own_intro_mailbox(&alice, day_of(NOW)).unwrap();
    assert!(alice.watched_mailboxes(NOW).unwrap().contains(&q.mailbox));
    assert_eq!(
        reason(alice.receive(&q.encode(), "t", NOW, &mut rng).unwrap()),
        "decryption impossible"
    );
    assert!(
        alice
            .messages_with(&carol.fingerprint(), NOW)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn remove_contact_deletes_contact_card_and_sessions_but_keeps_history() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    assert!(!p.a.store.all_sessions().unwrap().is_empty());
    assert!(!p.a.messages_with(&bob, NOW).unwrap().is_empty());
    p.a.remove_contact(&bob, NOW, &mut p.rng).unwrap();
    assert!(p.a.contacts().unwrap().is_empty());
    assert_eq!(p.a.resolve("bob"), Err(CoreError::UnknownContact));
    assert!(p.a.store.get_contact(bob).unwrap().is_none());
    assert!(p.a.store.all_sessions().unwrap().is_empty());
    assert!(!p.a.messages_with(&bob, NOW).unwrap().is_empty());
    // Unknown: error, nothing is broken.
    assert_eq!(
        p.a.remove_contact(&bob, NOW, &mut p.rng),
        Err(CoreError::UnknownContact)
    );
    // It can be added back, then written to (new session).
    p.a.add_contact(
        &p.b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    let out = p.a.send_text(&bob, "retour", NOW, &mut p.rng).unwrap();
    assert!(matches!(
        p.b.receive(&out[0].encode(), "t", NOW, &mut p.rng).unwrap(),
        ReceiveOutcome::Message { .. }
    ));
}

/// Ratchet state copies made by `decrypt` on this thread (per-thread counter,
/// hence insensitive to parallel tests).
fn clones() -> usize {
    crate::ratchet::STATE_CLONES.with(|c| c.get())
}

/// Same packet with the `Wire::Normal` payload modified by `f`.
fn tamper(p: &Packet, f: impl FnOnce(&mut crate::ratchet::RatchetMessage)) -> Packet {
    let Wire::Normal { mut msg } = postcard::from_bytes(&p.payload).unwrap() else {
        panic!("Wire::Normal expected");
    };
    f(&mut msg);
    let payload = postcard::to_allocvec(&Wire::Normal { msg }).unwrap();
    Packet {
        tier: Tier::fit(payload.len()).unwrap(),
        payload,
        ..p.clone()
    }
}

#[test]
fn junk_packet_never_clones_state() {
    use rand_core::Rng;
    let mut p = pair();
    let good = forge(&mut p.a, b"x", PacketId([9; 16]), &mut p.rng);
    for _ in 0..20 {
        let junk = tamper(&good, |m| {
            p.rng.fill_bytes(&mut m.enc_header);
            p.rng.fill_bytes(&mut m.ct);
        });
        let before = clones();
        let out = p.b.receive(&junk.encode(), "t", NOW, &mut p.rng).unwrap();
        assert!(matches!(
            out,
            ReceiveOutcome::Quarantined { .. } | ReceiveOutcome::NotForUs
        ));
        assert_eq!(
            clones(),
            before,
            "a booby-trapped packet does not copy the state"
        );
    }
    let before = clones();
    let next =
        p.a.send_text(&p.b.fingerprint(), "vrai", NOW, &mut p.rng)
            .unwrap();
    assert!(matches!(
        p.b.receive(&next[0].encode(), "t", NOW, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    assert_eq!(clones(), before + 1);
}

#[test]
fn valid_header_bad_body_keeps_session() {
    let mut p = pair();
    let good =
        p.a.send_text(&p.b.fingerprint(), "vrai", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    let bad = tamper(&good, |m| m.ct[0] ^= 1);
    let r = reason(p.b.receive(&bad.encode(), "t", NOW, &mut p.rng).unwrap());
    assert_eq!(r, "decryption impossible");
    match p.b.receive(&good.encode(), "t", NOW, &mut p.rng).unwrap() {
        ReceiveOutcome::Message { text, .. } => assert_eq!(text, "vrai"),
        other => panic!("{other:?}"),
    }
}

/// Bob receives only Alice's 3rd message: 2 skipped keys, dated NOW.
fn bob_with_two_skipped() -> Pair {
    let mut p = pair();
    // Alice's rescue certificate is the next message of her chain: delivered,
    // it leaves no gap before her three texts.
    pump(&mut p.a, &mut p.b, NOW, &mut p.rng);
    let mut pkts = Vec::new();
    for t in ["1", "2", "3"] {
        let v =
            p.a.send_text(&p.b.fingerprint(), t, NOW, &mut p.rng)
                .unwrap();
        pkts.push(v.into_iter().next().unwrap());
    }
    let out =
        p.b.receive(&pkts[2].encode(), "t", NOW, &mut p.rng)
            .unwrap();
    assert!(matches!(out, ReceiveOutcome::Message { .. }));
    assert_eq!(skipped_total(&p.b), 2);
    p
}

fn skipped_total(c: &Core) -> usize {
    c.store
        .all_sessions()
        .unwrap()
        .iter()
        .filter_map(|s| de_state(&s.state).ok())
        .map(|st| st.skipped_len())
        .sum()
}

#[test]
fn idle_session_purges_skipped_keys() {
    let mut p = bob_with_two_skipped();
    // Negative control: at 8 days (the retention), the keys are still there.
    p.b.pending_outbox(NOW + 8 * 86_400).unwrap();
    assert_eq!(skipped_total(&p.b), 2);
    p.b.pending_outbox(NOW + 9 * 86_400).unwrap();
    assert_eq!(skipped_total(&p.b), 0);
}

#[test]
fn open_purges_skipped_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let key = [2u8; 32];
    let mut rng = StdRng::seed_from_u64(2);
    let (mut b, _) = Core::create(&path, &key, "b", NOW, &mut rng).unwrap();
    let (_da, mut a) = party("a", 1);
    a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let mut pkts = Vec::new();
    for t in ["1", "2", "3"] {
        let v = a.send_text(&b.fingerprint(), t, NOW, &mut rng).unwrap();
        pkts.push(v.into_iter().next().unwrap());
    }
    // Alice's Initial (1st message) establishes the session, then the 2nd is skipped.
    b.receive(&pkts[0].encode(), "t", NOW, &mut rng).unwrap();
    b.receive(&pkts[2].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(skipped_total(&b), 1);
    drop(b);
    let b = Core::open(&path, &key, NOW + 8 * 86_400).unwrap();
    assert_eq!(skipped_total(&b), 1);
    drop(b);
    let b = Core::open(&path, &key, NOW + 9 * 86_400).unwrap();
    assert_eq!(skipped_total(&b), 0);
}

#[test]
fn corrupt_session_row_does_not_block_pending_outbox() {
    let mut p = bob_with_two_skipped();
    // Second session row, unreadable.
    let mut bad = best_session(&p.b);
    bad.session_id = [0xee; 16];
    bad.state = vec![0xff; 7];
    p.b.store.put_session(&bad).unwrap();
    let later = NOW + 9 * 86_400;
    p.b.pending_outbox(later).unwrap();
    assert_eq!(skipped_total(&p.b), 0);
    // The unreadable row is intact and does not prevent reopening.
    assert!(
        p.b.store
            .all_sessions()
            .unwrap()
            .iter()
            .any(|s| s.state == vec![0xff; 7])
    );
}

#[test]
fn corrupt_session_row_does_not_block_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let key = [2u8; 32];
    let mut rng = StdRng::seed_from_u64(2);
    let (mut b, _) = Core::create(&path, &key, "b", NOW, &mut rng).unwrap();
    let (_da, mut a) = party("a", 1);
    a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let mut pkts = Vec::new();
    for t in ["1", "2", "3"] {
        let v = a.send_text(&b.fingerprint(), t, NOW, &mut rng).unwrap();
        pkts.push(v.into_iter().next().unwrap());
    }
    b.receive(&pkts[0].encode(), "t", NOW, &mut rng).unwrap();
    b.receive(&pkts[2].encode(), "t", NOW, &mut rng).unwrap();
    let mut bad = best_session(&b);
    bad.session_id = [0xee; 16];
    bad.state = vec![0xff; 7];
    b.store.put_session(&bad).unwrap();
    drop(b);
    let b = Core::open(&path, &key, NOW + 9 * 86_400).unwrap();
    assert_eq!(skipped_total(&b), 0);
}

/// Noise packet in the introduction mailbox of `to` on the day of `now`.
fn junk_to_intro(to: &Core, n: u32, now: u64) -> Vec<u8> {
    let mut id = [0u8; 16];
    id[..4].copy_from_slice(&n.to_be_bytes());
    Packet {
        kind: Kind::Message,
        hops: DEFAULT_HOPS,
        tier: Tier::S,
        id: PacketId(id),
        expires_at: u32::MAX,
        mailbox: own_intro_mailbox(to, day_of(now)).unwrap(),
        payload: vec![0xa5; 40],
    }
    .encode()
}

fn count_events(c: &Core, f: impl Fn(&TransparencyEvent) -> bool) -> usize {
    c.transparency_log(100_000)
        .unwrap()
        .iter()
        .filter(|(_, e)| f(e))
        .count()
}

/// Bob with an established session and a changed contact key in the log.
fn bob_with_security_events() -> Pair {
    let mut p = pair();
    let (_dc, c) = party("c", 3);
    let (_dd, d) = party("d", 4);
    p.b.add_contact(
        &c.contact_card("Carol").unwrap(),
        Some("carol"),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    p.b.add_contact(
        &d.contact_card("Dave").unwrap(),
        Some("carol"),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    assert_eq!(
        count_events(&p.b, |e| matches!(
            e,
            TransparencyEvent::SessionEstablished { .. }
                | TransparencyEvent::ContactKeyChanged { .. }
        )),
        2
    );
    p
}

#[test]
fn junk_to_intro_mailbox_is_coalesced_and_keeps_security_events() {
    let mut p = bob_with_security_events();
    for i in 0..10_050u32 {
        let now = NOW + u64::from(i) / 100;
        let o =
            p.b.receive(&junk_to_intro(&p.b, i, now), "t", now, &mut p.rng)
                .unwrap();
        assert!(matches!(o, ReceiveOutcome::Quarantined { .. }), "{o:?}");
    }
    assert_eq!(
        count_events(&p.b, |e| matches!(
            e,
            TransparencyEvent::SessionEstablished { .. }
        )),
        1
    );
    assert_eq!(
        count_events(&p.b, |e| matches!(
            e,
            TransparencyEvent::ContactKeyChanged { .. }
        )),
        1
    );
    // 100 s of noise: at most one entry per minute.
    let failed = count_events(&p.b, |e| {
        matches!(e, TransparencyEvent::DecryptFailed { .. })
    });
    assert!((1..=2).contains(&failed), "{failed}");
}

#[test]
fn spaced_junk_fills_log_but_never_evicts_security_events() {
    let mut p = bob_with_security_events();
    // One minute between two packets: nothing is grouped, the cap applies.
    for i in 0..10_050u32 {
        let now = NOW + 60 * u64::from(i + 1);
        p.b.receive(&junk_to_intro(&p.b, i, now), "t", now, &mut p.rng)
            .unwrap();
    }
    let failed = count_events(&p.b, |e| {
        matches!(e, TransparencyEvent::DecryptFailed { .. })
    });
    assert_eq!(failed, crate::store::LOG_MAX_ROWS as usize);
    assert_eq!(
        count_events(&p.b, |e| matches!(
            e,
            TransparencyEvent::SessionEstablished { .. }
                | TransparencyEvent::ContactKeyChanged { .. }
        )),
        2
    );
}

#[test]
fn replayed_packets_and_acks_are_coalesced() {
    let mut p = pair();
    let m =
        p.a.send_text(&p.b.fingerprint(), "z", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    let ack = match p.b.receive(&m.encode(), "t", NOW, &mut p.rng).unwrap() {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    assert!(matches!(
        p.a.receive(&ack.encode(), "t", NOW, &mut p.rng).unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    let dup = |c: &Core| {
        count_events(c, |e| {
            matches!(e, TransparencyEvent::DuplicateIgnored { .. })
        })
    };
    for i in 0..500u64 {
        let now = NOW + i / 10;
        assert!(matches!(
            p.b.receive(&m.encode(), "t", now, &mut p.rng).unwrap(),
            ReceiveOutcome::DuplicateMessage
        ));
        assert!(matches!(
            p.a.receive(&ack.encode(), "t", now, &mut p.rng).unwrap(),
            ReceiveOutcome::Duplicate
        ));
    }
    assert_eq!(dup(&p.b), 1);
    assert_eq!(dup(&p.a), 1);
    // After the interval, a new entry.
    let later = NOW + FRAME_REJECT_LOG_INTERVAL_SECS + 60;
    p.b.receive(&m.encode(), "t", later, &mut p.rng).unwrap();
    assert_eq!(dup(&p.b), 2);
}

#[test]
fn corrupt_session_row_does_not_abort_receive() {
    let mut p = pair();
    // Unreadable session row, same mailbox, tried first.
    let mut bad = best_session(&p.b);
    bad.session_id = [0xee; 16];
    bad.state = vec![0xff; 7];
    bad.last_rx = NOW + 1_000;
    p.b.store.put_session(&bad).unwrap();
    let m =
        p.a.send_text(&p.b.fingerprint(), "still here", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    assert!(matches!(
        p.b.receive(&m.encode(), "t", NOW, &mut p.rng).unwrap(),
        ReceiveOutcome::Message { .. }
    ));
}

#[test]
fn corrupt_session_row_quarantines_resent_initial() {
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    let mut rng = StdRng::seed_from_u64(9);
    let p1 = a.send_text(&b.fingerprint(), "1", NOW, &mut rng).unwrap();
    let p2 = a.send_text(&b.fingerprint(), "2", NOW, &mut rng).unwrap();
    b.receive(&p1[0].encode(), "t", NOW, &mut rng).unwrap();
    // The session opened by the first Initial becomes unreadable.
    let mut row = best_session(&b);
    row.state = vec![0xff; 7];
    b.store.put_session(&row).unwrap();
    assert!(matches!(
        b.receive(&p2[0].encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Quarantined { .. }
    ));
}

// --- Batch 1B, task 3: message identifier, sessions between my devices.

/// A (admin) and T, linked to A.
fn linked() -> (TempDir, Core, Core, StdRng) {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(77);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t, req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
    t.finish_link(&out.bundle, None, NOW).unwrap();
    (dir, a, t, rng)
}

/// Makes `card` the card `c` sends as its own: stored, and the root locked
/// so that `current_card` does not sign a fresh one in its place.
fn use_stored_card(c: &mut Core, card: &ContactCard) {
    c.store.put_meta(link::META_OWN_CARD, card).unwrap();
    c.store.put_meta(META_INTRO, &card.intro).unwrap();
    c.protect_root(&[9; 32]).unwrap();
    c.lock_root().unwrap();
}

/// Seals `body` for `target` from `from`, in one transaction.
fn seal_body(
    from: &mut Core,
    target: &send::Target,
    body: &Body,
    message_id: MessageId,
    rng: &mut StdRng,
) -> Vec<(Packet, DeviceId)> {
    let Core { store, device, .. } = from;
    store
        .transaction(|tx| {
            send::seal_for(
                tx,
                device,
                target,
                body,
                message_id,
                send::SealTime::at(NOW),
                rng,
            )
        })
        .unwrap()
}

#[test]
fn own_devices_open_sessions() {
    let (_d, mut a, mut t, mut rng) = linked();
    let me = a.fingerprint();
    let body = Body::Text("interne".into());
    // A → T: a session opened with my other device, filed under my fingerprint.
    let out = seal_body(
        &mut a,
        &send::Target::OwnDevices,
        &body,
        MessageId([1; 16]),
        &mut rng,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].1, t.device.public().id());
    let sessions = a.store.all_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].contact_fp, me);
    // T opens it and recognizes the sender (me): a text coming from me is
    // unexpected, but it was indeed authenticated and attributed.
    assert!(
        t.watched_mailboxes(NOW)
            .unwrap()
            .contains(&out[0].0.mailbox)
    );
    let r = t.receive(&out[0].0.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(r), "unexpected content for this mailbox");
    // T → A, in the other direction.
    let back = seal_body(
        &mut t,
        &send::Target::OwnDevices,
        &body,
        MessageId([2; 16]),
        &mut rng,
    );
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].1, a.device.public().id());
    let r = a.receive(&back[0].0.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(r), "unexpected content for this mailbox");
    assert!(t.messages_with(&me, NOW).unwrap().is_empty());
    assert!(a.messages_with(&me, NOW).unwrap().is_empty());
}

#[test]
fn contact_claiming_own_device_refused() {
    let (d, mut a, mut t, mut rng) = linked();
    let t_dev = t.device.public();
    let a_dev = a.device.public();
    // Read from the database: true on A as on T.
    assert!(contacts::claimed_by_other(&a.store, None, &[t_dev]).unwrap());
    assert!(contacts::claimed_by_other(&t.store, None, &[a_dev]).unwrap());
    // My very device, its possession proven for another identity.
    let (mut m, _) = Core::create(&d.path().join("m"), &[5; 32], "m", NOW, &mut rng).unwrap();
    let t_bundle = t.own_bundle(&t.store).unwrap();
    let card = device_identity::card_listing(&mut m, t_dev, &t.device, t_bundle);
    assert_eq!(
        a.add_contact(&card, Some("faux"), NOW, &mut rng),
        Err(CoreError::Malformed("card claiming one of my devices"))
    );
    assert_eq!(
        t.add_contact(&card, Some("faux"), NOW, &mut rng),
        Err(CoreError::Malformed("card claiming one of my devices"))
    );
    assert!(a.contacts().unwrap().is_empty());
    assert!(t.contacts().unwrap().is_empty());
    // Only my X25519 key, with another signing key: another device
    // (spec B4), which does not lock anyone out.
    let mixed = mixed_card(&t_dev, None, &mut rng);
    assert!(
        !contacts::claimed_by_other(
            &a.store,
            None,
            &mixed
                .devices
                .certs
                .iter()
                .map(|c| c.device)
                .collect::<Vec<_>>()
        )
        .unwrap()
    );
    a.add_contact(&mixed, Some("faux"), NOW, &mut rng).unwrap();
}

#[test]
fn message_id_dedups_resend() {
    let mut p = pair();
    let b_fp = p.b.fingerprint();
    let a_fp = p.a.fingerprint();
    p.a.send_text(&b_fp, "once", NOW, &mut p.rng).unwrap();
    // A's last message to B: resent, same identifier, new packet.
    let first =
        p.a.send_text(&b_fp, "unique", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    assert!(matches!(
        p.b.receive(&first.encode(), "t", NOW, &mut p.rng).unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    let mid =
        p.a.messages_with(&b_fp, NOW)
            .unwrap()
            .last()
            .unwrap()
            .message_id;
    let before = p.b.messages_with(&a_fp, NOW).unwrap().len();
    let again = seal_body(
        &mut p.a,
        &send::Target::Contact(b_fp),
        &Body::Text("unique".into()),
        mid,
        &mut p.rng,
    )
    .remove(0)
    .0;
    assert_ne!(again.id, first.id);
    assert!(matches!(
        p.b.receive(&again.encode(), "t", NOW, &mut p.rng).unwrap(),
        ReceiveOutcome::DuplicateMessage
    ));
    assert_eq!(p.b.messages_with(&a_fp, NOW).unwrap().len(), before);
    // The duplicate is still acked: the sender stops resending it.
    let acks: Vec<Packet> =
        p.b.pending_outbox(NOW)
            .unwrap()
            .iter()
            .map(|b| Packet::decode(b).unwrap())
            .filter(|q| q.kind == Kind::Ack && q.payload[..16] == again.id.0)
            .collect();
    assert_eq!(acks.len(), 1);
}

#[test]
fn message_ids_scoped_to_sender() {
    // A contact freely chooses the identifier of its messages: it can
    // neither erase nor overwrite a message of another contact, nor one of mine.
    let mut p = pair();
    let (_dc, mut c) = party("c", 3);
    let b_fp = p.b.fingerprint();
    let a_fp = p.a.fingerprint();
    p.b.add_contact(
        &c.contact_card("Carol").unwrap(),
        Some("carol"),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    c.add_contact(
        &p.b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    // Identifier of a message received by Bob (from Alice), and of a message from Bob.
    let from_a = p.b.messages_with(&a_fp, NOW).unwrap();
    let in_id = from_a
        .iter()
        .find(|m| m.direction == Direction::In)
        .unwrap();
    let out_id = from_a
        .iter()
        .find(|m| m.direction == Direction::Out)
        .unwrap();
    let a_mid = p.a.messages_with(&b_fp, NOW).unwrap()[0].message_id;
    for (i, mid) in [a_mid, in_id.message_id, out_id.message_id]
        .into_iter()
        .enumerate()
    {
        let pk = seal_body(
            &mut c,
            &send::Target::Contact(b_fp),
            &Body::Text(format!("carol {i}")),
            mid,
            &mut p.rng,
        )
        .remove(0)
        .0;
        assert!(matches!(
            p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap(),
            ReceiveOutcome::Message { .. }
        ));
    }
    assert_eq!(p.b.messages_with(&a_fp, NOW).unwrap(), from_a);
    assert_eq!(p.b.messages_with(&c.fingerprint(), NOW).unwrap().len(), 3);
}

/// Quarantine reason of a synchronization coming from somewhere other than my devices.
const NOT_MINE: &str = "synchronization from a device that is not mine";

#[test]
fn sync_from_contact_quarantined() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let b_fp = p.b.fingerprint();
    let card = p.b.contact_card("Bob").unwrap();
    let bodies = [
        Body::SyncSent {
            to: b_fp,
            text: "faux".into(),
        },
        Body::SyncContact(SyncOp::Remove(b_fp)),
        Body::SyncContact(SyncOp::Avatar {
            contact: b_fp,
            avatar: None,
            at: NOW,
        }),
        Body::SyncContact(SyncOp::Upsert {
            card: Box::new(card.clone()),
            alias: "x".into(),
            verified: true,
        }),
        Body::SyncDevices {
            card: Box::new(card),
        },
    ];
    let before = p.a.messages_with(&b_fp, NOW).unwrap().len();
    for (i, body) in bodies.iter().enumerate() {
        let id = MessageId([i as u8 + 1; 16]);
        let out = seal_body(&mut p.b, &send::Target::Contact(a_fp), body, id, &mut p.rng);
        let r =
            p.a.receive(&out[0].0.encode(), "t", NOW, &mut p.rng)
                .unwrap();
        assert_eq!(reason(r), NOT_MINE, "case {i}");
    }
    assert_eq!(p.a.messages_with(&b_fp, NOW).unwrap().len(), before);
    let c = p.a.contacts().unwrap();
    assert_eq!(c.len(), 1);
    assert_eq!(
        (c[0].fingerprint, c[0].alias.as_deref(), c[0].verified),
        (b_fp, Some("bob"), false)
    );
}

/// A linked to T1 then to T2; T1 only knows the list from its link.
fn linked_twice() -> (TempDir, Core, Core, Core, StdRng) {
    let (dir, mut a, t1, mut rng) = linked();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t2, req) = Core::begin_link(
        &dir.path().join("t2"),
        &[3; 32],
        &offer,
        "t2",
        NOW,
        &mut rng,
    )
    .unwrap();
    let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
    t2.finish_link(&out.bundle, None, NOW).unwrap();
    (dir, a, t1, t2, rng)
}

/// `SyncDevices` sealed by A for `to` (one of its other devices).
fn devices_packet(a: &mut Core, to: &Core, card: ContactCard, id: u8, rng: &mut StdRng) -> Packet {
    let body = Body::SyncDevices {
        card: Box::new(card),
    };
    let to_id = to.device.public().id();
    seal_body(
        a,
        &send::Target::OwnDevices,
        &body,
        MessageId([id; 16]),
        rng,
    )
    .into_iter()
    .find(|(_, d)| *d == to_id)
    .unwrap()
    .0
}

/// Card of `root` for `list`, with the key packets (among `all`) of the
/// devices in the list, except `skip`: a card with a `skip` never verifies
/// (one key packet per listed device), it stands for a forged one.
fn card_for(
    root: &RootIdentity,
    list: DeviceList,
    all: &[VersionedBundle],
    skip: Option<&DevicePublic>,
) -> ContactCard {
    let bundles = all
        .iter()
        .filter(|b| list.certs.iter().any(|c| c.device == b.bundle.device))
        .filter(|b| Some(&b.bundle.device) != skip)
        .cloned()
        .collect();
    ContactCard::sign(
        root,
        "",
        list,
        bundles,
        Vec::new(),
        crate::contact::TEST_INTRO,
    )
    .map(stamped)
    .unwrap()
}

/// Key packets of all of A's devices.
fn all_bundles(a: &Core) -> Vec<VersionedBundle> {
    let mut all = vec![a.own_bundle(&a.store).unwrap()];
    all.extend(a.linked_bundles.iter().cloned());
    all
}

#[test]
fn sync_devices_requires_newer_signed_list() {
    let (_d, mut a, mut t1, mut t2, mut rng) = linked_twice();
    let me = a.fingerprint();
    let t1_before = t1.devices.clone();
    let stored = |c: &Core| {
        c.store
            .get_meta::<DeviceList>(META_DEVICE_LIST)
            .unwrap()
            .unwrap()
    };
    assert_eq!(stored(&t1), t1_before);
    assert_eq!(t1_before.certs.len(), 2);
    let all = all_bundles(&a);
    let root = a.root.take().unwrap();
    let t1_dev = t1.device.public();
    let certs = a.devices.certs.clone();
    let v = a.devices.version;
    let mut cases = Vec::new();
    // Version equal to T1's, signed by my root.
    let same = DeviceList::sign(&root, t1_before.version, certs.clone()).unwrap();
    cases.push(card_for(&root, same, &all, None));
    // (A higher version that does not contain T1 removes it: see
    // `sync_devices_without_me_removes_me`.)
    // Invalid list signature (rewritten version).
    let mut forged = a.devices.clone();
    forged.version += 10;
    cases.push(card_for(&root, forged, &all, None));
    // Card of another root.
    let (other, _) = RootIdentity::generate(&mut rng);
    let oc = DeviceCertificate::issue(&other, &t1.device, "t1", NOW).unwrap();
    let ol = DeviceList::sign(&other, v + 5, vec![oc]).unwrap();
    cases.push(card_for(&other, ol, &all, None));
    // Valid and newer list, but no key packet for T1.
    let list = DeviceList::sign(&root, v + 1, certs.clone()).unwrap();
    cases.push(card_for(&root, list, &all, Some(&t1_dev)));
    a.root = Some(root);
    for (i, card) in cases.into_iter().enumerate() {
        let pkt = devices_packet(&mut a, &t1, card, 10 + i as u8, &mut rng);
        let r = t1.receive(&pkt.encode(), "t", NOW, &mut rng).unwrap();
        assert_eq!(reason(r), "device list refused", "case {i}");
        assert_eq!(t1.devices, t1_before, "case {i}");
        assert_eq!(stored(&t1), t1_before, "case {i}");
    }

    // The real card, newer: applied, T1 can reach T2.
    let card = a.contact_card("").unwrap();
    let pkt = devices_packet(&mut a, &t1, card, 30, &mut rng);
    match t1.receive(&pkt.encode(), "t", NOW, &mut rng).unwrap() {
        ReceiveOutcome::Synced { kind, .. } => assert_eq!(kind, SyncKind::Devices),
        other => panic!("Synced expected, got {other:?}"),
    }
    assert_eq!(t1.devices, a.devices);
    assert_eq!(stored(&t1), a.devices);
    // The key packets of my other devices come from the card, without mine.
    assert_eq!(t1.linked_bundles.len(), 2);
    assert!(t1.linked_bundles.iter().all(|b| b.bundle.device != t1_dev));
    let out = seal_body(
        &mut t1,
        &send::Target::OwnDevices,
        &Body::Text("x".into()),
        MessageId([40; 16]),
        &mut rng,
    );
    assert_eq!(out.len(), 2);
    let t2_id = t2.device.public().id();
    assert!(out.iter().any(|(_, d)| *d == t2_id));
    assert!(!t1.store.sessions_for(me, t2_id).unwrap().is_empty());

    // A newer card that removes T2: T1's sessions with T2 disappear.
    let shrunk = {
        let root = a.root.as_ref().unwrap();
        let certs = a
            .devices
            .certs
            .iter()
            .filter(|c| c.device != t2.device.public())
            .cloned()
            .collect();
        let list = DeviceList::sign(root, a.devices.version + 1, certs).unwrap();
        card_for(root, list, &all, None)
    };
    let pkt = devices_packet(&mut a, &t1, shrunk.clone(), 50, &mut rng);
    assert!(matches!(
        t1.receive(&pkt.encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Synced { .. }
    ));
    assert_eq!(t1.devices, shrunk.devices);
    assert!(t1.store.sessions_for(me, t2_id).unwrap().is_empty());
    assert!(
        !t1.store
            .sessions_for(me, a.device.public().id())
            .unwrap()
            .is_empty()
    );

    // T2, removed, still sends a synchronization to T1: refused.
    let op = Body::SyncContact(SyncOp::Remove(Fingerprint([9; 32])));
    let out = seal_body(
        &mut t2,
        &send::Target::OwnDevices,
        &op,
        MessageId([60; 16]),
        &mut rng,
    );
    let t1_id = t1.device.public().id();
    let to_t1 = &out.iter().find(|(_, d)| *d == t1_id).unwrap().0;
    let r = t1.receive(&to_t1.encode(), "t", NOW, &mut rng).unwrap();
    assert!(
        matches!(
            r,
            ReceiveOutcome::NotForUs | ReceiveOutcome::Quarantined { .. }
        ),
        "{r:?}"
    );
    assert!(
        t1.store
            .contact_clock(Fingerprint([9; 32]))
            .unwrap()
            .is_none()
    );
}

#[test]
fn older_valid_sync_devices_is_acked_duplicate() {
    // T1 applied list v3 (T2 linked); v2 (the one from its link),
    // authentic and containing it, arrives late: duplicate acked,
    // no quarantine, nothing changed.
    let (dir, mut a, mut t1, mut rng) = linked();
    let v2 = a
        .store
        .get_meta::<ContactCard>(link::META_OWN_CARD)
        .unwrap()
        .unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (_t2, req) = Core::begin_link(
        &dir.path().join("t2"),
        &[3; 32],
        &offer,
        "t2",
        NOW,
        &mut rng,
    )
    .unwrap();
    a.link_device(&req, false, NOW, &mut rng).unwrap();
    let v3 = a.contact_card("").unwrap();
    let pkt = devices_packet(&mut a, &t1, v3, 1, &mut rng);
    assert!(matches!(
        t1.receive(&pkt.encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Synced {
            kind: SyncKind::Devices,
            ..
        }
    ));
    let current = t1.devices.clone();
    let acks_before = t1.pending_outbox(NOW).unwrap().len();
    let late = devices_packet(&mut a, &t1, v2, 2, &mut rng);
    let r = t1.receive(&late.encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::Duplicate), "{r:?}");
    assert_eq!(t1.devices, current);
    // Ack emitted for this packet: A stops resending the old list.
    let acks = t1.pending_outbox(NOW).unwrap();
    assert_eq!(acks.len(), acks_before + 1);
    assert!(acks.iter().any(|b| {
        let p = Packet::decode(b).unwrap();
        p.kind == Kind::Ack && p.payload[..16] == late.id.0
    }));
}

#[test]
fn sync_from_removed_device_with_session_refused() {
    // Session T1 ↔ T2 established, then T2 removed from T1's list without
    // the session being purged (state from before the purge): the synchronization
    // is still refused, because T2 is no longer in my list.
    let (_d, mut a, mut t1, mut t2, mut rng) = linked_twice();
    let card = a.contact_card("").unwrap();
    let pkt = devices_packet(&mut a, &t1, card, 1, &mut rng);
    t1.receive(&pkt.encode(), "t", NOW, &mut rng).unwrap();
    let t1_id = t1.device.public().id();
    let op = |fp: u8| Body::SyncContact(SyncOp::Remove(Fingerprint([fp; 32])));
    let out = seal_body(
        &mut t2,
        &send::Target::OwnDevices,
        &op(1),
        MessageId([2; 16]),
        &mut rng,
    );
    let p = &out.iter().find(|(_, d)| *d == t1_id).unwrap().0;
    assert!(matches!(
        t1.receive(&p.encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Synced { .. }
    ));
    // T1's reply: T2's session no longer awaits an Initial.
    let t2_id = t2.device.public().id();
    let back = seal_body(
        &mut t1,
        &send::Target::OwnDevices,
        &op(5),
        MessageId([6; 16]),
        &mut rng,
    );
    let p = &back.iter().find(|(_, d)| *d == t2_id).unwrap().0;
    assert!(matches!(
        t2.receive(&p.encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Synced { .. }
    ));
    // List rewritten in the database without T2 (sessions kept).
    let root = a.root.as_ref().unwrap();
    let certs = a
        .devices
        .certs
        .iter()
        .filter(|c| c.device != t2.device.public())
        .cloned()
        .collect();
    let list = DeviceList::sign(root, a.devices.version + 1, certs).unwrap();
    t1.store.put_meta(META_DEVICE_LIST, &list).unwrap();
    let out = seal_body(
        &mut t2,
        &send::Target::OwnDevices,
        &op(3),
        MessageId([4; 16]),
        &mut rng,
    );
    let p = &out.iter().find(|(_, d)| *d == t1_id).unwrap().0;
    assert_eq!(
        reason(t1.receive(&p.encode(), "t", NOW, &mut rng).unwrap()),
        NOT_MINE
    );
    assert!(
        t1.store
            .contact_clock(Fingerprint([3; 32]))
            .unwrap()
            .is_none()
    );
}

/// Card of `n` devices with maximum-size names and maximum node hints.
fn max_card(n: usize, rng: &mut StdRng) -> ContactCard {
    let (root, _) = RootIdentity::generate(rng);
    let mut certs = Vec::new();
    let mut bundles = Vec::new();
    for i in 0..n {
        let d = DeviceKeys::generate(rng);
        let name = format!("{i:0>64}");
        certs.push(DeviceCertificate::issue(&root, &d, &name, u64::MAX).unwrap());
        let b = crate::handshake::PrekeySecrets::generate(rng, 0).bundle(&d, false);
        bundles.push(VersionedBundle::sign(&d, b, u64::MAX, u64::MAX));
    }
    let list = DeviceList::sign(&root, u64::MAX, certs).unwrap();
    let nodes =
        vec![vec![0xab; crate::contact::MAX_NODE_HINT_BYTES]; crate::contact::MAX_CARD_NODES];
    ContactCard::sign(
        &root,
        &"x".repeat(64),
        list,
        bundles,
        nodes,
        crate::contact::TEST_INTRO,
    )
    .map(stamped)
    .unwrap()
}

/// Heaviest contents that carry a card. A contact's card
/// update (`CardUpdate`) has the size of `SyncDevices`: a
/// label and the card.
fn card_bodies(card: &ContactCard) -> [Body; 3] {
    [
        Body::SyncContact(SyncOp::Upsert {
            card: Box::new(card.clone()),
            alias: "a".repeat(crate::core::contacts::MAX_ALIAS_LEN),
            verified: true,
        }),
        Body::SyncDevices {
            card: Box::new(card.clone()),
        },
        Body::CardUpdate(Box::new(card.clone())),
    ]
}

#[test]
fn device_cap_fits_normal() {
    use crate::identity::device_list::MAX_DEVICES;
    let mut rng = StdRng::seed_from_u64(5);
    let card = max_card(MAX_DEVICES, &mut rng);
    // `CardUpdate`, `SyncDevices` and `Upsert` travel as `Normal` (spec,
    // "Tailles"): the largest card fits there.
    for body in card_bodies(&card) {
        assert!(crate::envelope::fits_normal(&body), "{body:?}");
        // Too large for an Initial: such a body follows a small one
        // (`seal_split`).
        assert!(!crate::envelope::fits_initial(&body), "{body:?}");
    }
    // One more device would not fit a `Normal` either: the list is
    // refused at signing.
    let mut bigger = card.clone();
    let extra = max_card(1, &mut rng);
    bigger.devices.certs.push(extra.devices.certs[0].clone());
    bigger.bundles.push(extra.bundles[0].clone());
    for body in card_bodies(&bigger) {
        assert!(!crate::envelope::fits_normal(&body), "{body:?}");
    }
    let (root, _) = RootIdentity::generate(&mut rng);
    let certs = (0..=MAX_DEVICES)
        .map(|_| {
            DeviceCertificate::issue(&root, &DeviceKeys::generate(&mut rng), "d", NOW).unwrap()
        })
        .collect();
    assert_eq!(
        DeviceList::sign(&root, 1, certs).err(),
        Some(CoreError::TooLarge)
    );
}

#[test]
fn max_card_invitation_fits() {
    use crate::identity::device_list::MAX_DEVICES;
    let mut rng = StdRng::seed_from_u64(5);
    let card = max_card(MAX_DEVICES, &mut rng);
    let first = ExtContent::ContactRequest {
        card_hash: crate::content::card_hash(&card),
    }
    .to_body();
    assert!(crate::envelope::fits_initial(&first));
    let follow = ExtContent::ContactRequestCard {
        card: Box::new(card.clone()),
    }
    .to_body();
    assert!(crate::envelope::fits_normal(&follow));
    assert!(requests::invitation_fits(&card));
    // Sealed for real: an Initial then the card, both in Bob's
    // introduction mailbox.
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    use_stored_card(&mut a, &card);
    let out = a.invite(&b.fingerprint(), NOW, &mut rng).unwrap();
    assert_eq!(out.len(), 3);
    assert!(matches!(
        parse_wire(&out[0].payload).unwrap(),
        Wire::Initial { .. }
    ));
    assert!(matches!(
        parse_wire(&out[1].payload).unwrap(),
        Wire::Normal { .. }
    ));
    assert_eq!(out[0].mailbox, out[1].mailbox);
    assert_eq!(out[1].tier, Tier::L);
}

#[test]
fn max_wire_overhead_matches_real_packets() {
    // Session opening (Wire::Initial, the heaviest) with a large card
    // body that fits one: the largest card itself travels as a `Normal`
    // (`max_normal_overhead_matches_real_packets`).
    let (_d, mut a, _t, mut rng) = linked();
    let card = max_card(crate::identity::device_list::MAX_DEVICES - 1, &mut rng);
    for body in card_bodies(&card) {
        assert!(crate::envelope::fits_initial(&body));
    }
    for body in card_bodies(&card) {
        let out = seal_body(
            &mut a,
            &send::Target::OwnDevices,
            &body,
            MessageId([1; 16]),
            &mut rng,
        );
        let env = Envelope {
            sent_at: NOW,
            ack_secret: [0; 16],
            message_id: [1; 16],
            body,
            frank: Some(crate::envelope::Frank::ZERO),
        };
        let env_len = postcard::to_allocvec(&env).unwrap().len();
        let packet = &out[0].0;
        let Wire::Initial { msg, .. } = parse_wire(&packet.payload).unwrap() else {
            panic!("Initial expected");
        };
        // The payload fills its tier (issue #82): the overhead is what the
        // wire adds to the padded plaintext, `ct` minus its tag.
        let padded_pt = msg.ct.len() - crate::ratchet::BODY_TAG_LEN;
        assert!(padded_pt >= env_len);
        let overhead = packet.payload.len() - padded_pt;
        assert!(
            overhead <= crate::envelope::MAX_WIRE_OVERHEAD,
            "{overhead} > {}",
            crate::envelope::MAX_WIRE_OVERHEAD
        );
        // And not loose: a real opening comes within a few identifier and
        // length bytes of it.
        assert!(
            overhead + 64 > crate::envelope::MAX_WIRE_OVERHEAD,
            "{overhead} far below {}",
            crate::envelope::MAX_WIRE_OVERHEAD
        );
        // Session opened: a new one is made for the next content.
        for s in a.store.all_sessions().unwrap() {
            a.store
                .delete_session(s.contact_fp, s.contact_device, &s.session_id)
                .unwrap();
        }
    }
}

#[test]
fn max_normal_overhead_matches_real_packets() {
    // The next message of an open session (Wire::Normal), with the largest
    // card: at `MAX_DEVICES`, names and node hints at their maximum.
    let (_d, mut a, mut t, mut rng) = linked();
    // A session both ways: T answers A's first sync.
    let sync = ExtContent::SyncDelete {
        ids: vec![MessageId([7; 16])],
    }
    .to_body();
    let open = seal_body(
        &mut a,
        &send::Target::OwnDevices,
        &sync,
        MessageId([9; 16]),
        &mut rng,
    );
    deliver(&mut t, &open[0].0, &mut rng);
    let back = seal_body(
        &mut t,
        &send::Target::OwnDevices,
        &sync,
        MessageId([8; 16]),
        &mut rng,
    );
    deliver(&mut a, &back[0].0, &mut rng);
    let card = max_card(crate::identity::device_list::MAX_DEVICES, &mut rng);
    for (n, body) in card_bodies(&card).into_iter().enumerate() {
        let out = seal_body(
            &mut a,
            &send::Target::OwnDevices,
            &body,
            MessageId([u8::try_from(n).unwrap() + 1; 16]),
            &mut rng,
        );
        let env = Envelope {
            sent_at: NOW,
            ack_secret: [0; 16],
            message_id: [1; 16],
            body,
            frank: Some(crate::envelope::Frank::ZERO),
        };
        let env_len = postcard::to_allocvec(&env).unwrap().len();
        let packet = &out[0].0;
        let Wire::Normal { msg } = parse_wire(&packet.payload).unwrap() else {
            panic!("Normal expected");
        };
        let padded_pt = msg.ct.len() - crate::ratchet::BODY_TAG_LEN;
        assert!(padded_pt >= env_len);
        let overhead = packet.payload.len() - padded_pt;
        assert!(
            overhead <= crate::envelope::MAX_NORMAL_OVERHEAD,
            "{overhead}"
        );
        assert!(
            overhead + 8 > crate::envelope::MAX_NORMAL_OVERHEAD,
            "{overhead} far below {}",
            crate::envelope::MAX_NORMAL_OVERHEAD
        );
    }
}

#[test]
fn oversized_sync_is_skipped_not_fatal() {
    let (_d, mut a, _t, mut rng) = linked();
    let before = a.pending_outbox(NOW).unwrap().len();
    // Card that does not fit in a packet (not signable as is:
    // forged for the size computation only).
    let mut big = max_card(crate::identity::device_list::MAX_DEVICES, &mut rng);
    let extra = max_card(1, &mut rng);
    big.devices.certs.push(extra.devices.certs[0].clone());
    big.bundles.push(extra.bundles[0].clone());
    let op = SyncOp::Upsert {
        card: Box::new(big),
        alias: String::new(),
        verified: false,
    };
    let sessions = a.store.all_sessions().unwrap().len();
    let Core { store, device, .. } = &mut a;
    store
        .transaction(|tx| sync::send_op(tx, device, op, send::SealTime::at(NOW), &mut rng))
        .unwrap();
    // Nothing sealed, no session opened, the event is logged.
    assert_eq!(a.pending_outbox(NOW).unwrap().len(), before);
    assert_eq!(a.store.all_sessions().unwrap().len(), sessions);
    let events: Vec<_> = a
        .transparency_log(100)
        .unwrap()
        .into_iter()
        .map(|(_, e)| e)
        .collect();
    assert!(events.contains(&TransparencyEvent::SyncSkipped {
        kind: SyncKind::Contact
    }));
    assert!(!events.iter().any(|e| matches!(
        e,
        TransparencyEvent::SessionEstablished { .. } | TransparencyEvent::PacketSealed { .. }
    )));
}

// --- Batch 1B, task 5: new card sent to contacts.

/// Alice (A, admin, linked to T) and Bob, contacts of each other. Bob
/// applied Alice's card update (A and T). Also returns Alice's card
/// from before the link.
fn alice_tablet_bob() -> (TempDir, Core, Core, Core, ContactCard, StdRng) {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(78);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let (mut b, _) = Core::create(&dir.path().join("b"), &[4; 32], "b", NOW, &mut rng).unwrap();
    let v1 = a.contact_card("Alice").unwrap();
    b.add_contact(&v1, Some("alice"), NOW, &mut rng).unwrap();
    a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t, req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
    t.finish_link(&out.bundle, None, NOW).unwrap();
    assert_eq!(out.packets.len(), 1);
    assert!(matches!(
        b.receive(&out.packets[0].encode(), "t", NOW, &mut rng)
            .unwrap(),
        ReceiveOutcome::CardUpdated { .. }
    ));
    (dir, a, t, b, v1, rng)
}

fn stored_card(c: &Core, fp: Fingerprint) -> ContactCard {
    load_card(&c.store.get_contact(fp).unwrap().unwrap().card).unwrap()
}

fn card_update(from: &mut Core, to: Fingerprint, card: ContactCard, rng: &mut StdRng) -> Packet {
    let body = Body::CardUpdate(Box::new(card));
    let mut id = [0u8; 16];
    rand::Rng::fill_bytes(rng, &mut id);
    seal_body(from, &send::Target::Contact(to), &body, MessageId(id), rng)
        .remove(0)
        .0
}

/// Unusable keys of a booby-trapped device in a contact's card.
#[derive(Clone, Copy, Debug)]
enum Trap {
    /// Low-order signed prekey ([0; 32]).
    LowOrderSpk,
    /// Low-order device identity key ([0; 32]), certified by the root.
    LowOrderIdentity,
    /// ML-KEM key of the right size that does not decode.
    BadPqKey,
}

/// Bob's new card: his device plus a device with `trap` keys, every
/// signature valid. Returns the card and the trapped device's id.
fn trapped_card(b: &mut Core, trap: Trap, rng: &mut StdRng) -> (ContactCard, DeviceId) {
    use crate::crypto::labels;
    let bob_root = b.root.take().unwrap();
    let keys = DeviceKeys::generate(rng);
    let mut bundle = PrekeySecrets::generate(rng, 0).bundle(&keys, false);
    let cert = match trap {
        Trap::LowOrderSpk => {
            bundle.spk = [0; 32];
            DeviceCertificate::issue(&bob_root, &keys, "trap", NOW).unwrap()
        }
        Trap::LowOrderIdentity => {
            let mut device = keys.public();
            device.dh = [0; 32];
            bundle.device = device;
            let bytes = postcard::to_allocvec(&(bob_root.public(), device, "trap", NOW)).unwrap();
            let proof = keys.sign(labels::DEVICE_POSSESSION, &bytes);
            DeviceCertificate::issue_with_proof(&bob_root, device, "trap", NOW, proof).unwrap()
        }
        Trap::BadPqKey => {
            bundle.pq_ek = vec![0xff; bundle.pq_ek.len()];
            DeviceCertificate::issue(&bob_root, &keys, "trap", NOW).unwrap()
        }
    };
    let trap_id = cert.device.id();
    bundle.sig = keys.sign(labels::PREKEYS, &bundle.signed_bytes());
    let mut certs = b.devices.certs.clone();
    certs.push(cert);
    let list = DeviceList::sign(&bob_root, b.devices.version + 1, certs).unwrap();
    let bundles = vec![
        b.own_bundle(&b.store).unwrap(),
        VersionedBundle::sign(&keys, bundle, 0, NOW),
    ];
    let card = ContactCard::sign(
        &bob_root,
        "Bob",
        list,
        bundles,
        Vec::new(),
        crate::contact::TEST_INTRO,
    )
    .unwrap();
    b.root = Some(bob_root);
    (card, trap_id)
}

/// Bob sends `card` to Alice, who applies it.
fn apply_card(a: &mut Core, b: &mut Core, card: ContactCard, rng: &mut StdRng) {
    let a_id = a.device.public().id();
    let body = Body::CardUpdate(Box::new(card));
    let p = seal_body(
        b,
        &send::Target::Contact(a.fingerprint()),
        &body,
        MessageId([91; 16]),
        rng,
    )
    .into_iter()
    .find(|(_, d)| *d == a_id)
    .unwrap()
    .0;
    let r = a.receive(&p.encode(), "t", NOW, rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::CardUpdated { .. }), "{r:?}");
}

/// `SealSkipped` entries of `c`'s log for `device`.
fn seal_skipped(c: &Core, contact: Fingerprint, device: DeviceId) -> usize {
    c.transparency_log(1000)
        .unwrap()
        .into_iter()
        .filter(|(_, e)| *e == TransparencyEvent::SealSkipped { contact, device })
        .count()
}

/// Packets among `pkts` that Bob opens as `text`.
fn opened_text(b: &mut Core, pkts: &[Packet], text: &str, rng: &mut StdRng) -> usize {
    pkts.iter()
        .filter(|p| {
            matches!(
                b.receive(&p.encode(), "t", NOW, rng).unwrap(),
                ReceiveOutcome::Message { text: ref t, .. } if t == text
            )
        })
        .count()
}

#[test]
fn trapped_card_does_not_block_receive() {
    // Bob signs a card that adds a device whose signed prekey is
    // low-order ([0; 32]). Alice, linked (stored card), would send him her
    // card: sealing fails for this device, which is skipped.
    let (_dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let (card, trap_id) = trapped_card(&mut b, Trap::LowOrderSpk, &mut rng);
    let a_id = a.device.public().id();
    let body = Body::CardUpdate(Box::new(card));
    let p = seal_body(
        &mut b,
        &send::Target::Contact(alice),
        &body,
        MessageId([90; 16]),
        &mut rng,
    )
    .into_iter()
    .find(|(_, d)| *d == a_id)
    .unwrap()
    .0;
    let r = a.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::CardUpdated { .. }), "{r:?}");
    assert_eq!(stored_card(&a, bob).devices.certs.len(), 2);
    assert!(a.store.is_seen(p.id).unwrap());
    let again = a.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(again, ReceiveOutcome::Duplicate), "{again:?}");
    // Alice writes to Bob again: his valid device receives (the
    // booby-trapped device is skipped), plus the copy for T.
    let pkts = a.send_text(&bob, "still here", NOW, &mut rng).unwrap();
    assert_eq!(pkts.len(), 2);
    assert_eq!(opened_text(&mut b, &pkts, "still here", &mut rng), 1);
    // The skipped device is in the transparency log, described.
    assert!(seal_skipped(&a, bob, trap_id) >= 1);
    let skipped = TransparencyEvent::SealSkipped {
        contact: bob,
        device: trap_id,
    };
    assert!(!skipped.is_security());
    assert!(skipped.describe().contains(&bob.to_string()));
}

#[test]
fn bad_device_keys_are_skipped_when_sealing() {
    for trap in [Trap::LowOrderIdentity, Trap::BadPqKey] {
        let (_dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
        let bob = b.fingerprint();
        let (card, trap_id) = trapped_card(&mut b, trap, &mut rng);
        apply_card(&mut a, &mut b, card, &mut rng);
        assert_eq!(stored_card(&a, bob).devices.certs.len(), 2, "{trap:?}");
        // Bob's valid device and the copy for T; nothing for the trap.
        let before = seal_skipped(&a, bob, trap_id);
        let pkts = a.send_text(&bob, "hi", NOW, &mut rng).unwrap();
        assert_eq!(pkts.len(), 2, "{trap:?}");
        assert_eq!(opened_text(&mut b, &pkts, "hi", &mut rng), 1, "{trap:?}");
        assert_eq!(seal_skipped(&a, bob, trap_id), before + 1, "{trap:?}");
    }
}

#[test]
fn link_skips_trapped_contact_device() {
    let (dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let (card, trap_id) = trapped_card(&mut b, Trap::BadPqKey, &mut rng);
    apply_card(&mut a, &mut b, card, &mut rng);
    // Linking a second tablet sends the new card to Bob's devices: the
    // link succeeds and only his valid device gets it.
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t2, req) = Core::begin_link(
        &dir.path().join("t2"),
        &[3; 32],
        &offer,
        "t2",
        NOW,
        &mut rng,
    )
    .unwrap();
    let before = seal_skipped(&a, bob, trap_id);
    let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
    t2.finish_link(&out.bundle, None, NOW).unwrap();
    let updated = out
        .packets
        .iter()
        .filter(|p| {
            matches!(
                b.receive(&p.encode(), "t", NOW, &mut rng).unwrap(),
                ReceiveOutcome::CardUpdated { .. }
            )
        })
        .count();
    assert_eq!(updated, 1);
    assert_eq!(seal_skipped(&a, bob, trap_id), before + 1);
}

#[test]
fn card_update_wrong_root_or_older_ignored() {
    let (dir, mut a, _t, mut b, v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let current = stored_card(&b, alice);
    assert_eq!(current.devices.certs.len(), 2);
    // Other root: quarantine, card unchanged.
    let (c, _) = Core::create(&dir.path().join("c"), &[5; 32], "c", NOW, &mut rng).unwrap();
    let p = card_update(&mut a, bob, c.contact_card("Carol").unwrap(), &mut rng);
    assert_eq!(
        reason(b.receive(&p.encode(), "t", NOW, &mut rng).unwrap()),
        "card update refused"
    );
    assert_eq!(stored_card(&b, alice), current);
    // Lower version, or the same card: superseded, duplicate acked
    // (the sender stops resending it), card unchanged.
    for (card, why) in [(v1, "lower version"), (current.clone(), "same card")] {
        let acks = b.pending_outbox(NOW).unwrap().len();
        let p = card_update(&mut a, bob, card, &mut rng);
        assert!(
            matches!(
                b.receive(&p.encode(), "t", NOW, &mut rng).unwrap(),
                ReceiveOutcome::Duplicate
            ),
            "{why}"
        );
        assert_eq!(b.pending_outbox(NOW).unwrap().len(), acks + 1, "{why}");
        assert_eq!(stored_card(&b, alice), current, "{why}");
    }
}

#[test]
fn card_update_refusals() {
    let (dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    // Carol, another contact of Bob.
    let (carol, _) = Core::create(&dir.path().join("c"), &[5; 32], "c", NOW, &mut rng).unwrap();
    let carol_card = carol.contact_card("Carol").unwrap();
    b.add_contact(&carol_card, Some("carol"), NOW, &mut rng)
        .unwrap();
    let current = stored_card(&b, alice);
    let root = RootIdentity::from_seed(&Zeroizing::new(
        a.store.get_meta::<[u8; 32]>(META_ROOT).unwrap().unwrap(),
    ));
    // Alice's newer list, with the extra device `extra`.
    let claiming = |extra: &DeviceKeys| {
        let mut certs = current.devices.certs.clone();
        certs.push(DeviceCertificate::issue(&root, extra, "vol", NOW).unwrap());
        let list = DeviceList::sign(&root, current.devices.version + 1, certs).unwrap();
        ContactCard::sign(
            &root,
            "Alice",
            list,
            current.bundles.clone(),
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap()
    };
    let cases = [
        (carol_card.clone(), "card of another contact"),
        (claiming(&b.device), "one of my devices"),
        (claiming(&carol.device), "a device of another contact"),
    ];
    for (card, why) in cases {
        let p = card_update(&mut a, bob, card, &mut rng);
        assert_eq!(
            reason(b.receive(&p.encode(), "t", NOW, &mut rng).unwrap()),
            "card update refused",
            "{why}"
        );
        assert_eq!(stored_card(&b, alice), current, "{why}");
        assert_eq!(stored_card(&b, carol.fingerprint()), carol_card, "{why}");
    }
}

#[test]
fn card_update_removing_sender_device() {
    let (_d, a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let t_id = t.device.public().id();
    // Alice's new list without T, sent by T itself.
    let root = a.root.as_ref().unwrap();
    let certs: Vec<_> = a
        .devices
        .certs
        .iter()
        .filter(|c| c.device.id() != t_id)
        .cloned()
        .collect();
    let list = DeviceList::sign(root, a.devices.version + 1, certs).unwrap();
    let card = ContactCard::sign(
        root,
        "Alice",
        list,
        vec![a.own_bundle(&a.store).unwrap()],
        Vec::new(),
        a.intro().unwrap(),
    )
    .map(stamped)
    .unwrap();
    let p = card_update(&mut t, bob, card.clone(), &mut rng);
    assert!(matches!(
        b.receive(&p.encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::CardUpdated { .. }
    ));
    assert_eq!(stored_card(&b, alice), card);
    assert!(b.store.sessions_for(alice, t_id).unwrap().is_empty());
    // Same hour as T's addition: counted on its line, devices summed.
    assert!(
        count_events(&b, |e| *e
            == TransparencyEvent::ContactCardUpdated {
                contact: alice,
                alias: "alice".into(),
                added: 1,
                removed: 1
            })
            == 1
    );
    // Bob now writes only to A.
    assert_eq!(b.send_text(&alice, "x", NOW, &mut rng).unwrap().len(), 1);
}

#[test]
fn card_update_from_own_device_quarantined() {
    let (_d, mut a, mut t, _b, _v1, mut rng) = alice_tablet_bob();
    let card = a.contact_card("Alice").unwrap();
    let body = Body::CardUpdate(Box::new(card));
    let out = seal_body(
        &mut a,
        &send::Target::OwnDevices,
        &body,
        MessageId([7; 16]),
        &mut rng,
    );
    let r = t.receive(&out[0].0.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(r), "unexpected content for this mailbox");
}

#[test]
fn display_name_stored_and_used_for_link() {
    let (_d, mut a, _t, _b, _v1, _rng) = alice_tablet_bob();
    // `contact_card` recorded it; the link's card carries it.
    assert_eq!(
        a.store.get_meta::<String>(META_DISPLAY_NAME).unwrap(),
        Some("Alice".to_owned())
    );
    assert_eq!(
        a.store
            .get_meta::<ContactCard>(link::META_OWN_CARD)
            .unwrap()
            .unwrap()
            .display_name,
        "Alice"
    );
    a.set_display_name("Alicia").unwrap();
    assert_eq!(
        a.store.get_meta::<String>(META_DISPLAY_NAME).unwrap(),
        Some("Alicia".to_owned())
    );
    assert_eq!(
        a.set_display_name(&"x".repeat(65)),
        Err(CoreError::TooLarge)
    );
}

#[test]
fn card_update_same_version_divergent_list_refused() {
    let (_d, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let current = stored_card(&b, alice);
    // Another list signed by Alice's root, at the same version.
    let root = a.root.as_ref().unwrap();
    let a_id = a.device.public().id();
    let certs: Vec<_> = current
        .devices
        .certs
        .iter()
        .filter(|c| c.device.id() == a_id)
        .cloned()
        .collect();
    let list = DeviceList::sign(root, current.devices.version, certs).unwrap();
    let bundles = vec![a.own_bundle(&a.store).unwrap()];
    let divergent = ContactCard::sign(
        root,
        "Alice",
        list,
        bundles,
        Vec::new(),
        crate::contact::TEST_INTRO,
    )
    .unwrap();
    // Superseded but invalid card (altered signature): refused too.
    let mut forged = current.clone();
    forged.sig[0] ^= 1;
    for (card, why) in [(divergent, "divergent list"), (forged, "signature")] {
        let p = card_update(&mut a, bob, card, &mut rng);
        assert_eq!(
            reason(b.receive(&p.encode(), "t", NOW, &mut rng).unwrap()),
            "card update refused",
            "{why}"
        );
        assert_eq!(stored_card(&b, alice), current, "{why}");
    }
}

#[test]
fn sync_sent_matching_imported_history_message_not_duplicated() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let bob_fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    let packets = a.send_text(&bob_fp, "hello", NOW + 1, &mut rng).unwrap();
    let sent = a.messages_with(&bob_fp, NOW).unwrap();
    assert_eq!(sent.len(), 1);
    // T already has this message (imported with the history), same identifier.
    let inserted = t
        .store
        .insert_message(
            bob_fp,
            Direction::Out,
            "hello",
            MessageStatus::OnNetwork,
            NOW + 1,
            sent[0].message_id,
        )
        .unwrap();
    assert!(inserted);
    let mut synced = 0;
    for p in &packets {
        if let ReceiveOutcome::Synced { .. } =
            t.receive(&p.encode(), "t", NOW + 2, &mut rng).unwrap()
        {
            synced += 1;
        }
    }
    assert_eq!(synced, 1);
    assert_eq!(t.messages_with(&bob_fp, NOW).unwrap().len(), 1);
}

#[test]
fn log_transport_event_accepts_only_node_events() {
    let mut p = pair();
    let dep = TransparencyEvent::NodeDeposit {
        node: "ABCDEFGH".into(),
        count: 1,
        refused: 0,
    };
    let fetch = TransparencyEvent::NodeFetch {
        node: "ABCDEFGH".into(),
        mailboxes: 2,
        received: 1,
    };
    p.a.log_transport_event(dep.clone(), NOW).unwrap();
    p.a.log_transport_event(fetch.clone(), NOW).unwrap();
    let log = p.a.transparency_log(10).unwrap();
    assert!(log.iter().any(|(_, e)| *e == dep));
    assert!(log.iter().any(|(_, e)| *e == fetch));
    assert_eq!(
        p.a.log_transport_event(
            TransparencyEvent::AckEmitted {
                for_packet: PacketId([0; 16])
            },
            NOW
        ),
        Err(CoreError::Malformed("transport event"))
    );
}

#[test]
fn watched_mailboxes_split_by_class() {
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    let mut rng = StdRng::seed_from_u64(9);
    a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    // First contact: toward Bob's introduction mailbox, ack expected there.
    let p = a.send_text(&b.fingerprint(), "x", NOW, &mut rng).unwrap();
    let g = a.watched_mailbox_groups(NOW).unwrap();
    let my_intro = own_intro_mailbox(&a, day_of(NOW)).unwrap();
    assert!(g.intro.contains(&my_intro));
    assert!(g.intro.contains(&p[0].mailbox));
    assert!(!g.sessions.contains(&p[0].mailbox));
    assert!(!g.sessions.contains(&my_intro));
    // Session established: the session mailbox and that of the expected ack
    // are in the sessions group.
    b.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap();
    let q = b.send_text(&a.fingerprint(), "y", NOW, &mut rng).unwrap();
    a.receive(&q[0].encode(), "t", NOW, &mut rng).unwrap();
    let r = a.send_text(&b.fingerprint(), "z", NOW, &mut rng).unwrap();
    let g = a.watched_mailbox_groups(NOW).unwrap();
    assert!(g.sessions.contains(&q[0].mailbox));
    assert!(g.sessions.contains(&r[0].mailbox));
    assert!(!g.intro.contains(&r[0].mailbox));
    // Union, without duplicates.
    let all = a.watched_mailboxes(NOW).unwrap();
    assert_eq!(all.len(), g.intro.len() + g.sessions.len());
    assert!(g.intro.iter().chain(&g.sessions).all(|m| all.contains(m)));
}

#[test]
fn watched_mailboxes_surface_store_errors() {
    let (_d, a) = party("a", 1);
    a.store
        .conn()
        .execute_batch("ALTER TABLE sessions RENAME TO sessions_gone;")
        .unwrap();
    // A partial list would let a poll move the window past unread days.
    assert!(a.watched_mailbox_groups(NOW).is_err());
    assert!(a.watched_mailboxes(NOW).is_err());
}

#[test]
fn transport_state_roundtrip_and_key_rules() {
    let (d, mut a) = party("a", 1);
    assert_eq!(a.transport_state("netsync").unwrap(), None);
    a.set_transport_state("netsync", b"state").unwrap();
    assert_eq!(
        a.transport_state("netsync").unwrap().as_deref(),
        Some(&b"state"[..])
    );
    a.set_transport_state("netsync", b"").unwrap();
    assert_eq!(
        a.transport_state("netsync").unwrap().as_deref(),
        Some(&b""[..])
    );
    for bad in ["", "a/b", "é", &"x".repeat(65)] {
        assert!(a.transport_state(bad).is_err());
        assert!(a.set_transport_state(bad, b"x").is_err());
    }
    assert!(matches!(
        a.set_transport_state("big", &vec![0; MAX_TRANSPORT_STATE + 1]),
        Err(CoreError::TooLarge)
    ));
    // Kept in the (encrypted) database: reread after reopening.
    a.set_transport_state("netsync", b"persists").unwrap();
    drop(a);
    let a = Core::open(&d.path().join("db"), &[1; 32], NOW).unwrap();
    assert_eq!(
        a.transport_state("netsync").unwrap().as_deref(),
        Some(&b"persists"[..])
    );
}

#[test]
fn contact_card_carries_card_nodes() {
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    let mut rng = StdRng::seed_from_u64(5);
    assert!(a.contact_card("Alice").unwrap().nodes.is_empty());
    let hints = vec![vec![1u8, 2, 3], vec![4u8; 192]];
    a.set_card_nodes(hints.clone()).unwrap();
    let card = a.contact_card("Alice").unwrap();
    assert_eq!(card.nodes, hints);
    card.verify().unwrap();
    assert!(b.contact_node_hints().unwrap().is_empty());
    b.add_contact(&card, Some("alice"), NOW, &mut rng).unwrap();
    assert_eq!(b.contact_node_hints().unwrap(), hints);
    // Another contact sharing a hint: no duplicate.
    let (_dc, mut c) = party("c", 3);
    c.set_card_nodes(vec![vec![4u8; 192], vec![7]]).unwrap();
    b.add_contact(
        &c.contact_card("Carol").unwrap(),
        Some("carol"),
        NOW,
        &mut rng,
    )
    .unwrap();
    assert_eq!(
        b.contact_node_hints().unwrap(),
        vec![vec![1u8, 2, 3], vec![4u8; 192], vec![7]]
    );
}

#[test]
fn set_card_nodes_enforces_limits() {
    let (_da, mut a) = party("a", 1);
    assert_eq!(a.set_card_nodes(vec![vec![0]; 4]), Err(CoreError::TooLarge));
    assert_eq!(
        a.set_card_nodes(vec![vec![0; 193]]),
        Err(CoreError::TooLarge)
    );
    a.set_card_nodes(vec![vec![0; 192]; 3]).unwrap();
    a.set_card_nodes(Vec::new()).unwrap();
    assert!(a.contact_card("Alice").unwrap().nodes.is_empty());
}

#[test]
fn invalid_node_hint_is_ignored() {
    // The core never decodes hints: arbitrary bytes do not prevent a card
    // from being accepted.
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    a.set_card_nodes(vec![
        vec![0xff; 40],
        Vec::new(),
        b"not a node card".to_vec(),
    ])
    .unwrap();
    let card = a.contact_card("Alice").unwrap();
    b.add_contact(&card, Some("alice"), NOW, &mut StdRng::seed_from_u64(0))
        .unwrap();
    assert_eq!(b.contact_node_hints().unwrap(), card.nodes);
}

#[test]
fn log_transport_event_accepts_node_avoided() {
    let mut p = pair();
    let e = TransparencyEvent::NodeAvoided {
        node: "ABCDEFGH".into(),
        reason: crate::transparency::AvoidReason::Unreachable,
    };
    p.a.log_transport_event(e.clone(), NOW).unwrap();
    assert!(
        p.a.transparency_log(10)
            .unwrap()
            .iter()
            .any(|(_, x)| *x == e)
    );
}

#[test]
fn card_nodes_survive_card_update_and_reload() {
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    a.set_card_nodes(vec![vec![5; 10]]).unwrap();
    let card = a.contact_card("Alice").unwrap();
    b.add_contact(&card, Some("alice"), NOW, &mut StdRng::seed_from_u64(0))
        .unwrap();
    assert_eq!(stored_card(&b, card.fingerprint()), card);
    // Serde form (message bodies, own-card meta) round-trips too.
    let bytes = postcard::to_allocvec(&Body::CardUpdate(Box::new(card.clone()))).unwrap();
    let Body::CardUpdate(back) = postcard::from_bytes(&bytes).unwrap() else {
        panic!("variant");
    };
    assert_eq!(*back, card);
}

/// An `own_card` entry this version cannot read (the bare encoding of a
/// card, or garbage) counts as none, never as an error: no older form is
/// read (blank slate).
#[test]
fn own_card_meta_unreadable_is_absent() {
    let (_d, a, _t, _b, _v1, _rng) = alice_tablet_bob();
    let card = a
        .store
        .get_meta::<ContactCard>(link::META_OWN_CARD)
        .unwrap()
        .unwrap();
    assert_eq!(sync::own_card(&a.store).unwrap(), Some(card.clone()));
    let write = |bytes: &[u8]| {
        a.store
            .conn()
            .execute(
                "UPDATE meta SET v = ?1 WHERE k = ?2",
                rusqlite::params![bytes, link::META_OWN_CARD],
            )
            .unwrap();
    };
    for bytes in [card.encode(), vec![0xff; 9]] {
        write(&bytes);
        assert_eq!(sync::own_card(&a.store).unwrap(), None);
    }
}

// --- Push: own mailboxes.

#[test]
fn sign_intro_ownership_for_own_mailbox() {
    use ed25519_dalek::{Signature, VerifyingKey};
    let p = pair();
    let me = p.a.device.public();
    let day = day_of(NOW);
    let hash = [0x5Au8; 32];
    let mailbox = intro_mailbox(&me, day, &p.a.intro().unwrap()).unwrap();
    let s =
        p.a.sign_intro_ownership(&mailbox, day, &hash)
            .expect("own intro mailbox");
    // The day's blinded key, never the long-term ones.
    assert_eq!(Some(s.blinded), barking_packet::blind_public(&me.sig, day));
    assert_ne!(s.blinded, me.sig);
    assert_ne!(s.blinded, me.dh);
    assert_eq!(
        barking_packet::intro_mailbox_blinded(&s.blinded, day, &s.day_key),
        mailbox
    );
    // Core signs the derived owner message, never the hash itself.
    let msg = barking_packet::owner_message(&hash, day, &s.blinded);
    let signature = Signature::from_bytes(&s.signature);
    let blinded = VerifyingKey::from_bytes(&s.blinded).unwrap();
    blinded.verify_strict(&msg, &signature).unwrap();
    assert!(blinded.verify_strict(&hash, &signature).is_err());
    // Not a signature of the long-term key.
    assert!(
        VerifyingKey::from_bytes(&me.sig)
            .unwrap()
            .verify_strict(&msg, &signature)
            .is_err()
    );
}

/// A sender computes the intro mailbox from the card alone; the owner
/// finds it among its own and proves it with its keys.
#[test]
fn sender_and_owner_agree_on_mailbox() {
    use ed25519_dalek::{Signature, VerifyingKey};
    let p = pair();
    let card = stored_card(&p.b, p.a.fingerprint());
    let hash = [0x33u8; 32];
    for day in [day_of(NOW), day_of(NOW) + 1] {
        for cert in &card.devices.certs {
            let sent_to = intro_mailbox(&cert.device, day, &card.intro).unwrap();
            if cert.device != p.a.device.public() {
                continue;
            }
            assert!(p.a.own_intro_mailboxes(&[day]).contains(&sent_to));
            let s = p.a.sign_intro_ownership(&sent_to, day, &hash).unwrap();
            assert_eq!(
                barking_packet::intro_mailbox_blinded(&s.blinded, day, &s.day_key),
                sent_to
            );
            VerifyingKey::from_bytes(&s.blinded)
                .unwrap()
                .verify_strict(
                    &barking_packet::owner_message(&hash, day, &s.blinded),
                    &Signature::from_bytes(&s.signature),
                )
                .unwrap();
        }
    }
    assert!(
        card.devices
            .certs
            .iter()
            .any(|c| c.device == p.a.device.public())
    );
}

#[test]
fn sign_intro_ownership_refuses_other_mailbox() {
    let p = pair();
    let me = p.a.device.public();
    let day = day_of(NOW);
    let hash = [0x5Au8; 32];
    // The mailbox of another day.
    assert!(
        p.a.sign_intro_ownership(&own_intro_mailbox(&p.a, day + 1).unwrap(), day, &hash)
            .is_none()
    );
    // Another device's introduction mailbox.
    assert!(
        p.a.sign_intro_ownership(&own_intro_mailbox(&p.b, day).unwrap(), day, &hash)
            .is_none()
    );
    // A session mailbox.
    let sess =
        p.a.store
            .all_sessions()
            .unwrap()
            .into_iter()
            .next()
            .expect("pair() establishes a session");
    let m = session_mailbox(&sess.mailbox_secret, &me.id(), day);
    assert!(p.a.sign_intro_ownership(&m, day, &hash).is_none());
}

#[test]
fn sign_intro_ownership_refused_while_awaiting_link() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(6);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (t, _req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    let day = day_of(NOW);
    // Its identity's secret, which it learns with the link only.
    let mine = intro_mailbox(&t.device.public(), day, &a.intro().unwrap()).unwrap();
    assert!(t.sign_intro_ownership(&mine, day, &[0x5A; 32]).is_none());
}

#[test]
fn own_mailboxes_cover_sessions_and_intro_per_day() {
    let mut p = pair();
    let (_dc, mut c) = party("c", 3);
    p.a.add_contact(
        &c.contact_card("Carol").unwrap(),
        Some("carol"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    c.add_contact(
        &p.a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    // A message to Carol queues a packet awaiting its ack.
    p.a.send_text(&c.fingerprint(), "hi", NOW, &mut p.rng)
        .unwrap();
    let d = day_of(NOW);
    let own = p.a.own_mailboxes(&[d, d + 1]).unwrap();
    // Per day: my intro mailbox, my rescue device's (Alice holds her
    // root), and one per session.
    assert_eq!(own.len(), 8);
    assert_eq!(own.iter().filter(|(_, x)| *x == d).count(), 4);
    assert_eq!(own.iter().filter(|(_, x)| *x == d + 1).count(), 4);
    // The ack mailboxes (send mailboxes of my sessions) are not mine.
    let me = p.a.device.public();
    let rescue = *own_cert(&p.a).unwrap().device();
    let my_id = me.id();
    let expected: Vec<MailboxId> = [d, d + 1]
        .iter()
        .flat_map(|&day| {
            let mut v = vec![
                own_intro_mailbox(&p.a, day).unwrap(),
                rescue_mailbox(&rescue, day).unwrap(),
            ];
            for s in p.a.store.all_sessions().unwrap() {
                v.push(session_mailbox(&s.mailbox_secret, &my_id, day));
            }
            v
        })
        .collect();
    assert_eq!(own.iter().map(|(m, _)| *m).collect::<Vec<_>>(), expected);
    for s in p.a.store.all_sessions().unwrap() {
        for day in [d, d + 1] {
            let sent = session_mailbox(&s.mailbox_secret, &s.contact_device, day);
            assert!(!own.iter().any(|(m, _)| *m == sent));
        }
    }
    // The introduction part, in the order of the days.
    assert_eq!(
        p.a.own_intro_mailboxes(&[d, d + 1, d]),
        vec![
            own_intro_mailbox(&p.a, d).unwrap(),
            rescue_mailbox(&rescue, d).unwrap(),
            own_intro_mailbox(&p.a, d + 1).unwrap(),
            rescue_mailbox(&rescue, d + 1).unwrap()
        ]
    );
}

#[test]
fn own_mailboxes_empty_while_awaiting_link() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(5);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (t, _req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    assert!(t.own_mailboxes(&[day_of(NOW)]).unwrap().is_empty());
    // The admin: its intro mailbox and its rescue device's.
    assert_eq!(a.own_mailboxes(&[day_of(NOW)]).unwrap().len(), 2);
}

/// A card of `c`'s identity, version `version`, with only a new device.
fn card_without(c: &Core, version: u64, rng: &mut StdRng) -> ContactCard {
    let root = c.root.as_ref().unwrap();
    let other = DeviceKeys::generate(rng);
    let cert = DeviceCertificate::issue(root, &other, "n", NOW).unwrap();
    let list = DeviceList::sign(root, version, vec![cert]).unwrap();
    let b = PrekeySecrets::generate(rng, 0).bundle(&other, false);
    let bundles = vec![VersionedBundle::sign(&other, b, 0, NOW)];
    ContactCard::sign(
        root,
        "",
        list,
        bundles,
        Vec::new(),
        crate::contact::TEST_INTRO,
    )
    .unwrap()
}

/// `from` seals `body` for every device of contact `to` (as a relay would).
fn seal_to_contact(from: &mut Core, to: Fingerprint, body: &Body, rng: &mut StdRng) -> Vec<u8> {
    let Core { store, device, .. } = from;
    store
        .transaction(|tx| {
            let id = MessageId([5; 16]);
            let target = send::Target::Contact(to);
            let time = send::SealTime::at(NOW);
            send::seal_for(tx, device, &target, body, id, time, rng)
        })
        .unwrap()
        .remove(0)
        .0
        .encode()
}

#[test]
fn removed_device_blocks_outgoing() {
    let Pair {
        _d,
        mut a,
        mut b,
        mut rng,
    } = pair();
    let card = card_without(&a, NOW + 10, &mut rng);
    let body = Body::CardUpdate(Box::new(card));
    let relayed = seal_to_contact(&mut b, a.fingerprint(), &body, &mut rng);
    assert!(matches!(
        a.receive(&relayed, "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Removed
    ));
    let gone = Some(removed::Removed {
        version: NOW + 10,
        at: NOW,
    });
    assert_eq!(a.removed().unwrap(), gone);
    assert!(a.root.is_none());
    let bob = b.fingerprint();
    let removed = |r: Result<()>| assert_eq!(r, Err(CoreError::DeviceRemoved));
    removed(a.send_text(&bob, "x", NOW, &mut rng).map(|_| ()));
    removed(
        a.add_contact(&b.contact_card("B").unwrap(), None, NOW, &mut rng)
            .map(|_| ()),
    );
    removed(a.mark_verified(&bob, NOW, &mut rng));
    removed(a.unmark_verified(&bob, NOW, &mut rng));
    removed(a.set_alias(&bob, "x", NOW, &mut rng).map(|_| ()));
    removed(a.remove_contact(&bob, NOW, &mut rng));
    removed(a.contact_card("A").map(|_| ()));
    removed(a.link_offer(NOW, &mut rng).map(|_| ()));
    let me = a.device.public().id();
    removed(a.transfer_admin(me, NOW, &mut rng));
    // Still receives.
    let p = b
        .send_text(&a.fingerprint(), "still here", NOW, &mut rng)
        .unwrap();
    assert!(matches!(
        a.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    // A second relay of the same removal: duplicate.
    let again = seal_to_contact(&mut b, a.fingerprint(), &body, &mut rng);
    assert!(matches!(
        a.receive(&again, "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Duplicate
    ));
}

#[test]
fn removed_state_survives_reopen() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("db");
    let mut rng = StdRng::seed_from_u64(9);
    let (mut a, _) = Core::create(&path, &[9; 32], "a", NOW, &mut rng).unwrap();
    let card = card_without(&a, NOW + 10, &mut rng);
    let Core { store, device, .. } = &mut a;
    store
        .transaction(|tx| removed::enter(tx, device, &card, NOW, &mut rng))
        .unwrap();
    drop(a);
    let mut a = Core::open(&path, &[9; 32], NOW).unwrap();
    assert!(a.root.is_none());
    assert_eq!(a.removed().unwrap().map(|r| r.version), Some(NOW + 10));
    assert_eq!(
        a.link_offer(NOW, &mut rng).map(|_| ()),
        Err(CoreError::DeviceRemoved)
    );
}

#[test]
fn stale_or_including_own_card_is_ignored() {
    let Pair {
        _d,
        mut a,
        mut b,
        mut rng,
    } = pair();
    // Older than my list: replayed, no effect.
    let old = card_without(&a, 1, &mut rng);
    // Newer but still containing me: not a removal.
    let root = a.root.as_ref().unwrap();
    let mine = a.devices.certs.clone();
    let list = DeviceList::sign(root, NOW + 20, mine).unwrap();
    let with_me = card_for(root, list, &all_bundles(&a), None);
    for card in [old, with_me] {
        let body = Body::CardUpdate(Box::new(card));
        let relayed = seal_to_contact(&mut b, a.fingerprint(), &body, &mut rng);
        assert!(matches!(
            a.receive(&relayed, "t", NOW, &mut rng).unwrap(),
            ReceiveOutcome::Duplicate
        ));
    }
    // Forged (version changed after signing): quarantine.
    let mut forged = card_without(&a, NOW + 30, &mut rng);
    forged.devices.version += 1;
    let body = Body::CardUpdate(Box::new(forged));
    let relayed = seal_to_contact(&mut b, a.fingerprint(), &body, &mut rng);
    assert!(matches!(
        a.receive(&relayed, "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Quarantined { .. }
    ));
    assert_eq!(a.removed().unwrap(), None);
    assert!(a.root.is_some());
}

#[test]
fn sync_devices_without_me_removes_me() {
    let (_d, mut a, mut t1, t2, mut rng) = linked_twice();
    let t1_dev = t1.device.public();
    let root = a.root.take().unwrap();
    let without: Vec<_> = a
        .devices
        .certs
        .iter()
        .filter(|c| c.device != t1_dev)
        .cloned()
        .collect();
    let list = DeviceList::sign(&root, a.devices.version + 1, without).unwrap();
    let card = card_for(&root, list, &all_bundles(&a), None);
    a.root = Some(root);
    let pkt = devices_packet(&mut a, &t1, card, 50, &mut rng);
    assert!(matches!(
        t1.receive(&pkt.encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Synced {
            kind: SyncKind::Devices,
            ..
        }
    ));
    let version = a.devices.version + 1;
    assert_eq!(t1.removed().unwrap().map(|r| r.version), Some(version));
    assert_eq!(
        t1.send_text(&t2.fingerprint(), "x", NOW, &mut rng)
            .map(|_| ()),
        Err(CoreError::DeviceRemoved)
    );
    // T1 forwards the card to the siblings it knows (here A, which signed
    // it but never stored it): A, still listed, adopts it.
    let forwarded = t1.pending_outbox(NOW).unwrap();
    assert!(!forwarded.is_empty());
    for bytes in forwarded {
        a.receive(&bytes, "t", NOW, &mut rng).unwrap();
    }
    assert_eq!(a.devices.version, version);
    assert_eq!(a.removed().unwrap(), None);
    assert_eq!(t2.removed().unwrap(), None);
}

#[test]
fn card_update_relays_to_revoked() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, mut b) = party("b", 5);
    let a_fp = a.fingerprint();
    b.add_contact(&a.contact_card("A").unwrap(), None, NOW, &mut rng)
        .unwrap();
    a.add_contact(&b.contact_card("B").unwrap(), None, NOW, &mut rng)
        .unwrap();
    // T learns B through A's contact sync.
    for p in a.pending_outbox(NOW).unwrap() {
        t.receive(&p, "t", NOW, &mut rng).unwrap();
    }
    // B opens sessions with A and T.
    b.send_text(&a_fp, "hi", NOW, &mut rng).unwrap();
    let t_id = t.device.public().id();
    assert!(!b.store.sessions_for(a_fp, t_id).unwrap().is_empty());
    let before = b.pending_outbox(NOW).unwrap();

    // A's newer card without T, sent to B as a card update.
    let root = a.root.take().unwrap();
    let mine = a.device.public();
    let kept: Vec<_> = a
        .devices
        .certs
        .iter()
        .filter(|c| c.device == mine)
        .cloned()
        .collect();
    let list = DeviceList::sign(&root, a.devices.version + 1, kept).unwrap();
    let card = card_for(&root, list, &all_bundles(&a), None);
    a.root = Some(root);
    let update = seal_body(
        &mut a,
        &send::Target::Contact(b.fingerprint()),
        &Body::CardUpdate(Box::new(card)),
        MessageId([60; 16]),
        &mut rng,
    );
    assert!(matches!(
        b.receive(&update[0].0.encode(), "t", NOW, &mut rng)
            .unwrap(),
        ReceiveOutcome::CardUpdated { .. }
    ));
    // B told T before deleting its sessions with it.
    assert!(b.store.sessions_for(a_fp, t_id).unwrap().is_empty());
    let relayed: Vec<_> = b
        .pending_outbox(NOW)
        .unwrap()
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect();
    let outcomes: Vec<_> = relayed
        .iter()
        .map(|p| t.receive(p, "t", NOW, &mut rng).unwrap())
        .collect();
    assert!(
        outcomes
            .iter()
            .any(|o| matches!(o, ReceiveOutcome::Removed)),
        "{outcomes:?}"
    );
    assert!(t.removed().unwrap().is_some());
}

/// A failure in the write step of a removal requested by `RemoveMe` is never
/// swallowed: the receive fails and its transaction rolls back whole.
#[test]
fn remove_me_write_failure_aborts_receive() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    // A session A -> T first (the `SyncSent` copy): T's `RemoveMe` then
    // needs no sender lookup among the contacts.
    for p in a.send_text(&b.fingerprint(), "hi", NOW, &mut rng).unwrap() {
        t.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
    }
    let packets = t.leave(NOW, &mut rng).unwrap();
    assert_eq!(packets.len(), 1);
    // B's stored card unreadable: `CardUpdate`, sealed last, fails.
    a.store
        .conn()
        .execute(
            "UPDATE contacts SET card = ?1 WHERE fp = ?2",
            rusqlite::params![&[0xff_u8; 9][..], &b.fingerprint().0[..]],
        )
        .unwrap();
    let before = a.store.get_meta::<DeviceList>(META_DEVICE_LIST).unwrap();
    assert!(a.receive(&packets[0].encode(), "t", NOW, &mut rng).is_err());
    assert_eq!(
        a.store.get_meta::<DeviceList>(META_DEVICE_LIST).unwrap(),
        before
    );
    assert_eq!(a.my_devices().len(), 2);
    let removed = a
        .transparency_log(10_000)
        .unwrap()
        .into_iter()
        .any(|(_, e)| {
            matches!(
                e,
                crate::transparency::TransparencyEvent::DeviceRemoved { .. }
                    | crate::transparency::TransparencyEvent::RemoveRequested { .. }
            )
        });
    assert!(!removed);
}

// --- Block 2b, task 5: route of a message.

const ROUTE_NODE: &str = "K7QX2M4A";

fn this_device(c: &Core) -> DeviceId {
    c.my_devices()
        .into_iter()
        .find(|d| d.this_device)
        .unwrap()
        .id
}

#[test]
fn route_of_sent_and_received_message() {
    // B (admin) with B2 linked; A knows B's card listing both devices.
    let (_dir, mut b, b2, mut rng) = linked();
    let (_da, mut a) = party("a", 9);
    a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let (b_id, b2_id, a_id) = (this_device(&b), this_device(&b2), this_device(&a));

    let packets = a.send_text(&b.fingerprint(), "hi", NOW, &mut rng).unwrap();
    assert_eq!(packets.len(), 2);
    for p in &packets {
        a.record_route(p.id, RouteStep::Deposited, ROUTE_NODE, NOW + 1)
            .unwrap();
    }
    let mut acks = Vec::new();
    for p in &packets {
        if let ReceiveOutcome::Message { ack, .. } =
            b.receive(&p.encode(), "t", NOW + 2, &mut rng).unwrap()
        {
            acks.push(ack);
        }
    }
    assert_eq!(acks.len(), 1);
    assert!(matches!(
        a.receive(&acks[0].encode(), "t", NOW + 3, &mut rng)
            .unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));

    // Sender: Sealed towards B and B2, Deposited on the node, AckVerified.
    let row = a.messages_with(&b.fingerprint(), NOW).unwrap()[0].id;
    let route = a.message_route(row).unwrap();
    let steps: Vec<RouteStep> = route.iter().map(|e| e.step).collect();
    assert_eq!(
        steps,
        [
            RouteStep::Sealed,
            RouteStep::Sealed,
            RouteStep::Deposited,
            RouteStep::Deposited,
            RouteStep::AckVerified
        ]
    );
    let sealed_to: std::collections::HashSet<DeviceId> =
        route[..2].iter().map(|e| e.device.unwrap()).collect();
    assert_eq!(sealed_to, std::collections::HashSet::from([b_id, b2_id]));
    for e in &route[..2] {
        assert!(e.size.unwrap() > 0);
        assert_eq!(e.node, None);
        assert!(!e.own);
        assert_eq!(e.at, NOW);
    }
    for e in &route[2..4] {
        assert_eq!(e.node.as_deref(), Some(ROUTE_NODE));
        assert_eq!(e.at, NOW + 1);
    }
    assert_eq!(route[4].device, Some(b_id));
    assert_eq!(route[4].at, NOW + 3);

    // Recipient: Opened.
    let row = b.messages_with(&a.fingerprint(), NOW).unwrap()[0].id;
    let route = b.message_route(row).unwrap();
    assert_eq!(route.len(), 1);
    assert_eq!(route[0].step, RouteStep::Opened);
    assert_eq!(route[0].at, NOW + 2);
    assert_eq!(route[0].device, None);

    // B's reply: Sealed towards A, and its OwnCopy towards B2.
    b.send_text(&a.fingerprint(), "re", NOW + 4, &mut rng)
        .unwrap();
    let reply = b
        .messages_with(&a.fingerprint(), NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.direction == Direction::Out)
        .unwrap();
    let route = b.message_route(reply.id).unwrap();
    assert_eq!(route.len(), 2);
    assert_eq!(route[0].step, RouteStep::Sealed);
    assert_eq!(route[0].device, Some(a_id));
    assert!(!route[0].own);
    assert_eq!(route[1].step, RouteStep::OwnCopy);
    assert_eq!(route[1].device, Some(b2_id));
    assert!(route[1].own);

    // An unknown message has no route.
    assert!(a.message_route(i64::MAX).unwrap().is_empty());
}

#[test]
fn record_route_rejects_internal_steps() {
    let mut p = pair();
    let sent =
        p.a.send_text(&p.b.fingerprint(), "z", NOW, &mut p.rng)
            .unwrap();
    let id = sent[0].id;
    for step in [
        RouteStep::Sealed,
        RouteStep::Opened,
        RouteStep::AckVerified,
        RouteStep::OwnCopy,
    ] {
        assert!(matches!(
            p.a.record_route(id, step, ROUTE_NODE, NOW),
            Err(CoreError::Malformed(_))
        ));
    }
    // A node is its short identifier, never an address.
    for node in ["", "127.0.0.1:4433", "K7QX2M4AK7QX2M4A"] {
        assert!(matches!(
            p.a.record_route(id, RouteStep::Deposited, node, NOW),
            Err(CoreError::Malformed(_))
        ));
    }
    p.a.record_route(id, RouteStep::Fetched, ROUTE_NODE, NOW)
        .unwrap();
}

#[test]
fn route_steps_purged_after_30_days() {
    let mut p = pair();
    let sent =
        p.a.send_text(&p.b.fingerprint(), "z", NOW, &mut p.rng)
            .unwrap();
    let row =
        p.a.messages_with(&p.b.fingerprint(), NOW)
            .unwrap()
            .into_iter()
            .rfind(|m| m.direction == Direction::Out)
            .unwrap()
            .id;
    let id = sent[0].id;
    p.a.record_route(id, RouteStep::Deposited, ROUTE_NODE, NOW)
        .unwrap();
    assert_eq!(p.a.message_route(row).unwrap().len(), 2);
    let fetch = |t: u64| TransparencyEvent::NodeFetch {
        node: format!("{t}"),
        mailboxes: 1,
        received: 0,
    };
    // The log's purge clock advances by at most two days per write.
    for day in 1..=30 {
        p.a.log_transport_event(fetch(day), NOW + day * 86_400)
            .unwrap();
    }
    assert_eq!(p.a.message_route(row).unwrap().len(), 2);
    p.a.log_transport_event(fetch(31), NOW + 30 * 86_400 + 1)
        .unwrap();
    assert!(p.a.message_route(row).unwrap().is_empty());
}

#[test]
fn repeated_transport_steps_are_recorded_once_per_node() {
    let mut p = pair();
    let sent =
        p.a.send_text(&p.b.fingerprint(), "z", NOW, &mut p.rng)
            .unwrap();
    let id = sent[0].id;
    for pk in &sent {
        p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    }
    let transport =
        |c: &Core, contact: &crate::identity::root::Fingerprint| -> Vec<(RouteStep, String, u64)> {
            // The last message of the conversation: "z".
            let row = c.messages_with(contact, NOW).unwrap().last().unwrap().id;
            c.message_route(row)
                .unwrap()
                .into_iter()
                .filter_map(|e| Some((e.step, e.node?, e.at)))
                .collect()
        };
    // A redeposit, a refetch and a cross-check of the same packet on the
    // same node add nothing; another node keeps its own step.
    for t in [NOW, NOW + 60, NOW + 120] {
        p.a.record_route(id, RouteStep::Deposited, ROUTE_NODE, t)
            .unwrap();
        p.b.record_route(id, RouteStep::Fetched, ROUTE_NODE, t)
            .unwrap();
    }
    p.a.record_route(id, RouteStep::Deposited, "ZZZZ9999", NOW + 5)
        .unwrap();
    p.b.record_route(id, RouteStep::Fetched, "ZZZZ9999", NOW + 5)
        .unwrap();
    // The sender fetching back its own packet (an audit) and the recipient
    // depositing a received one are not steps of the route.
    p.a.record_route(id, RouteStep::Fetched, ROUTE_NODE, NOW + 9)
        .unwrap();
    p.b.record_route(id, RouteStep::Deposited, ROUTE_NODE, NOW + 9)
        .unwrap();
    let (fa, fb) = (p.a.fingerprint(), p.b.fingerprint());
    assert_eq!(
        transport(&p.a, &fb),
        [
            (RouteStep::Deposited, ROUTE_NODE.to_owned(), NOW),
            (RouteStep::Deposited, "ZZZZ9999".to_owned(), NOW + 5),
        ]
    );
    assert_eq!(
        transport(&p.b, &fa),
        [
            (RouteStep::Fetched, ROUTE_NODE.to_owned(), NOW),
            (RouteStep::Fetched, "ZZZZ9999".to_owned(), NOW + 5),
        ]
    );
}

#[test]
fn awaited_ack_mailboxes_lists_contact_messages_only() {
    let (_d, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    // The card update queued for Bob by the link is no message: not listed.
    assert!(a.awaited_ack_mailboxes(NOW).unwrap().is_empty());
    let at = NOW + 86_400;
    let packets = a
        .send_text(&b.fingerprint(), "hello", at, &mut rng)
        .unwrap();
    // Bob's device first, then the `SyncSent` copy for my tablet.
    assert_eq!(packets.len(), 2);
    assert_ne!(packets[1].mailbox, packets[0].mailbox);
    assert_eq!(
        a.awaited_ack_mailboxes(at).unwrap(),
        vec![(packets[0].mailbox, day_of(at))]
    );
    // A second message to the same mailbox: still listed once.
    let more = a
        .send_text(&b.fingerprint(), "again", at, &mut rng)
        .unwrap();
    assert_eq!(more[0].mailbox, packets[0].mailbox);
    assert_eq!(
        a.awaited_ack_mailboxes(at).unwrap(),
        vec![(packets[0].mailbox, day_of(at))]
    );
    // Bob's queue holds only his receipts: nothing awaited there.
    let mut acks = Vec::new();
    for p in [&packets[0], &more[0]] {
        match b.receive(&p.encode(), "t", at, &mut rng).unwrap() {
            ReceiveOutcome::Message { ack, .. } => acks.push(ack),
            o => panic!("{o:?}"),
        }
    }
    assert!(
        b.pending_outbox(at)
            .unwrap()
            .iter()
            .any(|p| Packet::decode(p).unwrap().kind == Kind::Ack)
    );
    assert!(b.awaited_ack_mailboxes(at).unwrap().is_empty());
    // One receipt: the other message still awaits its own.
    assert!(matches!(
        a.receive(&acks[0].encode(), "t", at, &mut rng).unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    assert_eq!(a.awaited_ack_mailboxes(at).unwrap().len(), 1);
    assert!(matches!(
        a.receive(&acks[1].encode(), "t", at, &mut rng).unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    assert!(a.awaited_ack_mailboxes(at).unwrap().is_empty());
    // An expired message is no longer awaited.
    let late = a.send_text(&b.fingerprint(), "late", at, &mut rng).unwrap();
    assert_eq!(a.awaited_ack_mailboxes(at).unwrap().len(), 1);
    let expiry = u64::from(late[0].expires_at);
    assert_eq!(a.awaited_ack_mailboxes(expiry).unwrap().len(), 1);
    assert!(a.awaited_ack_mailboxes(expiry + 1).unwrap().is_empty());
}

// --- Lot M, task 1: delivery states and times.

/// `(status, sealed_at, size, acked_at)` of the delivery carrying `packet`.
fn delivery_of(c: &Core, packet: PacketId) -> (i64, i64, Option<i64>, Option<i64>) {
    c.store
        .conn()
        .query_row(
            "SELECT status, sealed_at, size, acked_at FROM deliveries WHERE packet_id = ?1",
            rusqlite::params![packet.0.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

#[test]
fn send_is_pending_until_deposit() {
    let mut p = pair();
    let sent =
        p.a.send_text(&p.b.fingerprint(), "pending", NOW + 10, &mut p.rng)
            .unwrap();
    let rows = p.a.messages_with(&p.b.fingerprint(), NOW).unwrap();
    let row = rows.iter().find(|m| m.body == "pending").unwrap();
    assert_eq!(row.status, MessageStatus::Pending);
    let size = i64::try_from(sent[0].tier.size()).unwrap();
    assert!(size > 0);
    let now = i64::try_from(NOW + 10).unwrap();
    assert_eq!(delivery_of(&p.a, sent[0].id), (0, now, Some(size), None));
}

#[test]
fn ack_sets_received_and_acked_at() {
    let mut p = pair();
    let sent =
        p.a.send_text(&p.b.fingerprint(), "ack-me", NOW, &mut p.rng)
            .unwrap();
    let ack = match p
        .b
        .receive(&sent[0].encode(), "t", NOW, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    assert!(matches!(
        p.a.receive(&ack.encode(), "t", NOW + 7, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    let rows = p.a.messages_with(&p.b.fingerprint(), NOW).unwrap();
    let row = rows.iter().find(|m| m.body == "ack-me").unwrap();
    assert_eq!(row.status, MessageStatus::Received);
    let (status, _, _, acked_at) = delivery_of(&p.a, sent[0].id);
    assert_eq!(
        (status, acked_at),
        (3, Some(i64::try_from(NOW + 7).unwrap()))
    );
}

#[test]
fn own_copy_ack_does_not_make_received() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    let sent = a
        .send_text(&b.fingerprint(), "copy", NOW, &mut rng)
        .unwrap();
    // Bob's device first, then the `SyncSent` copy for my tablet.
    assert_eq!(sent.len(), 2);
    let copy = &sent[1];
    assert_eq!(delivery_of(&a, copy.id).1, i64::try_from(NOW).unwrap());
    assert!(matches!(
        t.receive(&copy.encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Synced { .. }
    ));
    let ack = t
        .pending_outbox(NOW)
        .unwrap()
        .iter()
        .map(|bytes| Packet::decode(bytes).unwrap())
        .find(|p| p.kind == Kind::Ack)
        .unwrap();
    assert!(matches!(
        a.receive(&ack.encode(), "t", NOW + 3, &mut rng).unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    assert_eq!(delivery_of(&a, copy.id).0, 3);
    let rows = a.messages_with(&b.fingerprint(), NOW).unwrap();
    assert_eq!(rows[0].status, MessageStatus::Pending);
}

#[test]
fn emitted_ack_keeps_its_reference() {
    let mut p = pair();
    let sent =
        p.a.send_text(&p.b.fingerprint(), "ref", NOW, &mut p.rng)
            .unwrap();
    let ack = match p
        .b
        .receive(&sent[0].encode(), "t", NOW, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    let reference: Option<Vec<u8>> =
        p.b.store
            .conn()
            .query_row(
                "SELECT ref FROM outbox WHERE packet_id = ?1",
                rusqlite::params![ack.id.0.as_slice()],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(reference, Some(sent[0].id.0.to_vec()));
}

// --- Lot M, task 2: deposits, expiry and the failure verdict.

/// Short id of a test node.
const NODE: &str = "K7QX2M4A";

/// Deposits what `c` still holds in its send queue for a contact without a
/// message row: the rescue certificate it sent on a first contact (shown as
/// a card update on the Pending screen). Tests about what else is pending
/// call it first.
fn deposit_rescue_keys(c: &mut Core, now: u64) {
    let ids: Vec<Vec<u8>> = c
        .store
        .conn()
        .prepare(
            "SELECT o.packet_id FROM outbox o JOIN deliveries d ON d.packet_id = o.packet_id \
             WHERE o.kind = ?1 AND o.deposited_at IS NULL AND d.own = 0 \
             AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.message_id = d.message_id)",
        )
        .unwrap()
        .query_map([Kind::Message as i64], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    for id in ids {
        let id = PacketId(id.try_into().unwrap());
        c.record_deposit(id, NODE, now).unwrap();
    }
}

/// `(status, deposited_at, node, expired_at)` of the delivery carrying `packet`.
fn delivery_state(c: &Core, packet: PacketId) -> (i64, Option<i64>, Option<String>, Option<i64>) {
    c.store
        .conn()
        .query_row(
            "SELECT status, deposited_at, node, expired_at FROM deliveries WHERE packet_id = ?1",
            rusqlite::params![packet.0.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

/// `Some(deposited_at)` of `packet` in the send queue; `None` if it left it.
fn outbox_row(c: &Core, packet: PacketId) -> Option<Option<i64>> {
    c.store
        .conn()
        .query_row(
            "SELECT deposited_at FROM outbox WHERE packet_id = ?1",
            rusqlite::params![packet.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
}

/// `Deposited` steps of `packet`.
fn deposited_steps(c: &Core, packet: PacketId) -> Vec<(i64, Option<String>)> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT at, node FROM route_steps WHERE packet_id = ?1 AND step = 1")
        .unwrap();
    stmt.query_map(rusqlite::params![packet.0.as_slice()], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
    .unwrap()
    .collect::<rusqlite::Result<Vec<_>>>()
    .unwrap()
}

fn status_of(c: &Core, contact: &Fingerprint, body: &str) -> MessageStatus {
    c.messages_with(contact, NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.body == body)
        .unwrap()
        .status
}

fn row_of(c: &Core, contact: &Fingerprint, body: &str) -> i64 {
    c.messages_with(contact, NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.body == body)
        .unwrap()
        .id
}

fn i(v: u64) -> i64 {
    i64::try_from(v).unwrap()
}

/// Puts every message of `c` at its cap of automatic resends: once it
/// fails, the pass will not send it again, so the failure notice is given
/// at once (`delivery::recompute_failed`).
fn cap_auto_resends(c: &Core) {
    c.store
        .conn()
        .execute(
            "UPDATE messages SET auto_resends = ?1",
            [i64::from(auto_resend::AUTO_RESEND_MAX)],
        )
        .unwrap();
}

/// `pair`, with Alice's first message acknowledged: nothing of hers awaits.
fn settled_pair() -> Pair {
    let mut p = pair();
    for bytes in p.b.pending_outbox(NOW).unwrap() {
        let packet = Packet::decode(&bytes).unwrap();
        if packet.kind == Kind::Ack {
            p.a.receive(&bytes, "t", NOW, &mut p.rng).unwrap();
        }
    }
    assert!(p.a.awaited_ack_mailboxes(NOW).unwrap().is_empty());
    p
}

#[test]
fn record_deposit_is_idempotent_and_sets_on_network() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "dep", NOW, &mut p.rng).unwrap();
    let id = sent[0].id;
    p.a.record_deposit(id, NODE, NOW + 5).unwrap();
    p.a.record_deposit(id, NODE, NOW + 9).unwrap();
    assert_eq!(
        delivery_state(&p.a, id),
        (1, Some(i(NOW + 5)), Some(NODE.to_string()), None)
    );
    assert_eq!(outbox_row(&p.a, id), Some(Some(i(NOW + 5))));
    assert_eq!(
        deposited_steps(&p.a, id),
        vec![(i(NOW + 5), Some(NODE.to_string()))]
    );
    assert_eq!(status_of(&p.a, &bob, "dep"), MessageStatus::OnNetwork);
    // A second node: one more step, the first deposit stays.
    p.a.record_deposit(id, "ZZZZZZZZ", NOW + 12).unwrap();
    assert_eq!(deposited_steps(&p.a, id).len(), 2);
    assert_eq!(delivery_state(&p.a, id).1, Some(i(NOW + 5)));
    // A malformed node id is refused; an unknown packet is ignored.
    assert!(p.a.record_deposit(id, "short", NOW).is_err());
    p.a.record_deposit(PacketId([9; 16]), NODE, NOW).unwrap();
}

#[test]
fn record_route_deposited_delegates_to_record_deposit() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "route-dep", NOW, &mut p.rng).unwrap();
    p.a.record_route(sent[0].id, RouteStep::Deposited, NODE, NOW + 3)
        .unwrap();
    assert_eq!(delivery_state(&p.a, sent[0].id).0, 1);
    assert_eq!(outbox_row(&p.a, sent[0].id), Some(Some(i(NOW + 3))));
    assert_eq!(status_of(&p.a, &bob, "route-dep"), MessageStatus::OnNetwork);
}

#[test]
fn deposited_ack_sets_outbox_deposited_at() {
    let mut p = settled_pair();
    let sent =
        p.a.send_text(&p.b.fingerprint(), "acked", NOW, &mut p.rng)
            .unwrap();
    let ack = match p
        .b
        .receive(&sent[0].encode(), "t", NOW, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    assert_eq!(outbox_row(&p.b, ack.id), Some(None));
    p.b.record_deposit(ack.id, NODE, NOW + 2).unwrap();
    assert_eq!(outbox_row(&p.b, ack.id), Some(Some(i(NOW + 2))));
    // A receipt has no delivery and no route.
    assert!(deposited_steps(&p.b, ack.id).is_empty());
}

#[test]
fn expiry_without_deposit_is_not_delivered() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "lost", NOW, &mut p.rng).unwrap();
    cap_auto_resends(&p.a);
    let id = sent[0].id;
    let expiry = u64::from(sent[0].expires_at);
    p.a.expire_due(expiry).unwrap();
    assert_eq!(delivery_state(&p.a, id).0, 0, "not expired at its expiry");
    p.a.expire_due(expiry + 1).unwrap();
    assert_eq!(delivery_state(&p.a, id), (5, None, None, Some(i(expiry))));
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::NotDelivered);
    assert_eq!(outbox_row(&p.a, id), None, "purged");
    let row = row_of(&p.a, &bob, "lost");
    assert_eq!(p.a.take_failed_notices(), vec![(bob, row)]);
    assert!(p.a.take_failed_notices().is_empty());
    // Idempotent.
    p.a.expire_due(expiry + 2).unwrap();
    assert!(p.a.take_failed_notices().is_empty());
}

#[test]
fn pending_outbox_expires_before_purging() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "late", NOW, &mut p.rng).unwrap();
    let expiry = u64::from(sent[0].expires_at);
    p.a.pending_outbox(expiry + 1).unwrap();
    assert_eq!(delivery_state(&p.a, sent[0].id).0, 5);
    assert_eq!(status_of(&p.a, &bob, "late"), MessageStatus::NotDelivered);
}

#[test]
fn expiry_after_deposit_waits_for_the_verdict() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "wait", NOW, &mut p.rng).unwrap();
    let id = sent[0].id;
    let expiry = u64::from(sent[0].expires_at);
    p.a.record_deposit(id, NODE, NOW + 1).unwrap();
    p.a.expire_due(expiry + 1).unwrap();
    assert_eq!(delivery_state(&p.a, id).0, 1);
    assert_eq!(status_of(&p.a, &bob, "wait"), MessageStatus::OnNetwork);
    assert!(outbox_row(&p.a, id).is_some(), "still queued");
    assert!(p.a.take_failed_notices().is_empty());
    // Awaiting the verdict from its expiry on, with its mailbox.
    assert!(p.a.awaiting_verdict(expiry - 1).unwrap().is_empty());
    assert_eq!(
        p.a.awaiting_verdict(expiry).unwrap(),
        vec![(id, sent[0].mailbox)]
    );
    assert_eq!(
        p.a.awaiting_verdict(expiry + 1).unwrap(),
        vec![(id, sent[0].mailbox)]
    );
    // Never redeposited once expired.
    assert!(p.a.pending_outbox(expiry + 1).unwrap().is_empty());
}

#[test]
fn verdict_never_given_ends_past_the_ack_grace_on_the_network() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "unconfirmed", NOW, &mut p.rng).unwrap();
    let id = sent[0].id;
    let expiry = u64::from(sent[0].expires_at);
    p.a.record_deposit(id, NODE, NOW + 1).unwrap();
    let row = row_of(&p.a, &bob, "unconfirmed");
    let summary = |a: &mut Core, at: u64| a.deliveries_of(&[row], at).unwrap()[0].1.unwrap();
    assert!(summary(&mut p.a, NOW + 2).awaiting_verdict);
    // Up to the end of the nodes' ack grace, it still awaits its verdict.
    let last = expiry + ACK_GRACE_SECS;
    assert!(summary(&mut p.a, last).awaiting_verdict);
    assert_eq!(
        p.a.awaiting_verdict(last).unwrap(),
        vec![(id, sent[0].mailbox)]
    );
    assert!(outbox_row(&p.a, id).is_some());
    // Past it, no node can hold its ack any more: it leaves the queue and
    // the awaited set, unconfirmed, and stays on the network.
    assert!(p.a.awaiting_verdict(last + 1).unwrap().is_empty());
    let s = summary(&mut p.a, last + 1);
    assert!(!s.awaiting_verdict);
    assert_eq!(s.state, MessageStatus::OnNetwork);
    assert_eq!(delivery_state(&p.a, id).0, 1);
    assert_eq!(
        status_of(&p.a, &bob, "unconfirmed"),
        MessageStatus::OnNetwork
    );
    assert_eq!(outbox_row(&p.a, id), None, "dropped from the queue");
    assert!(p.a.pending_outbox(last + 1).unwrap().is_empty());
    assert!(p.a.take_failed_notices().is_empty(), "no failure notice");
    // A late verdict call can no longer fail it.
    assert!(!p.a.confirm_expired(id, last + 2).unwrap());
    assert_eq!(
        status_of(&p.a, &bob, "unconfirmed"),
        MessageStatus::OnNetwork
    );
}

#[test]
fn awaiting_verdict_skips_pending_and_received() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let queued = p.a.send_text(&bob, "queued", NOW, &mut p.rng).unwrap();
    let acked = p.a.send_text(&bob, "acked", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(acked[0].id, NODE, NOW).unwrap();
    let ack = match p
        .b
        .receive(&acked[0].encode(), "t", NOW, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    p.a.receive(&ack.encode(), "t", NOW, &mut p.rng).unwrap();
    let expiry = u64::from(queued[0].expires_at);
    assert!(p.a.awaiting_verdict(expiry + 1).unwrap().is_empty());
}

#[test]
fn confirm_expired_marks_not_delivered_and_keeps_deposited_at() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "gone", NOW, &mut p.rng).unwrap();
    cap_auto_resends(&p.a);
    let id = sent[0].id;
    let expiry = u64::from(sent[0].expires_at);
    p.a.record_deposit(id, NODE, NOW + 1).unwrap();
    // Not before its expiry.
    assert!(!p.a.confirm_expired(id, expiry - 1).unwrap());
    assert_eq!(delivery_state(&p.a, id).0, 1);
    assert!(p.a.confirm_expired(id, expiry + 30).unwrap());
    assert_eq!(
        delivery_state(&p.a, id),
        (5, Some(i(NOW + 1)), Some(NODE.to_string()), Some(i(expiry)))
    );
    assert_eq!(status_of(&p.a, &bob, "gone"), MessageStatus::NotDelivered);
    assert_eq!(outbox_row(&p.a, id), None);
    assert!(p.a.awaiting_verdict(expiry + 30).unwrap().is_empty());
    assert!(p.a.awaited_ack_mailboxes(NOW).unwrap().is_empty());
    let row = row_of(&p.a, &bob, "gone");
    assert_eq!(p.a.take_failed_notices(), vec![(bob, row)]);
    // Idempotent.
    assert!(!p.a.confirm_expired(id, expiry + 40).unwrap());
    assert!(p.a.take_failed_notices().is_empty());
}

#[test]
fn confirm_expired_leaves_received_alone() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "got", NOW, &mut p.rng).unwrap();
    let id = sent[0].id;
    let expiry = u64::from(sent[0].expires_at);
    p.a.record_deposit(id, NODE, NOW).unwrap();
    let ack = match p
        .b
        .receive(&sent[0].encode(), "t", NOW, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    p.a.receive(&ack.encode(), "t", NOW + 1, &mut p.rng)
        .unwrap();
    assert!(!p.a.confirm_expired(id, expiry + 1).unwrap());
    assert_eq!(delivery_state(&p.a, id).0, 3);
    assert_eq!(status_of(&p.a, &bob, "got"), MessageStatus::Received);
    assert!(p.a.take_failed_notices().is_empty());
}

#[test]
fn not_delivered_on_one_device_keeps_the_message_on_the_network() {
    let (_d, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "split", NOW, &mut rng).unwrap();
    cap_auto_resends(&a);
    // Bob's device first, then the copy for my tablet.
    let expiry = u64::from(sent[0].expires_at);
    a.record_deposit(sent[1].id, NODE, NOW).unwrap();
    // The contact's only delivery expires undeposited: the message failed,
    // whatever became of my own copy.
    a.expire_due(expiry + 1).unwrap();
    assert_eq!(status_of(&a, &bob, "split"), MessageStatus::NotDelivered);
    // The deposited copy for my tablet awaits its own verdict.
    assert_eq!(delivery_state(&a, sent[1].id).0, 1);
    assert_eq!(
        a.awaiting_verdict(expiry + 1).unwrap(),
        vec![(sent[1].id, sent[1].mailbox)]
    );
    assert!(a.confirm_expired(sent[1].id, expiry + 1).unwrap());
    assert_eq!(delivery_state(&a, sent[1].id).0, 5);
    // One notice for the message: the copy's verdict changes nothing.
    assert_eq!(a.take_failed_notices().len(), 1);
}

#[test]
fn local_purge_spares_deposited_packets_without_verdict() {
    let mut p = settled_pair();
    let sent =
        p.a.send_text(&p.b.fingerprint(), "spared", NOW, &mut p.rng)
            .unwrap();
    let id = sent[0].id;
    let expiry = u64::from(sent[0].expires_at);
    p.a.record_deposit(id, NODE, NOW).unwrap();
    // A deposited receipt has no verdict to wait for: purged at its expiry.
    let msg =
        p.b.send_text(&p.a.fingerprint(), "to-ack", NOW, &mut p.rng)
            .unwrap();
    let ack = match p.a.receive(&msg[0].encode(), "t", NOW, &mut p.rng).unwrap() {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    p.a.record_deposit(ack.id, NODE, NOW).unwrap();
    let later = expiry.max(u64::from(ack.expires_at)) + 1;
    p.a.pending_outbox(later).unwrap();
    assert!(outbox_row(&p.a, id).is_some(), "awaits its verdict");
    assert_eq!(outbox_row(&p.a, ack.id), None);
    // After the verdict, nothing is left.
    assert!(p.a.confirm_expired(id, later).unwrap());
    p.a.pending_outbox(later).unwrap();
    assert_eq!(outbox_row(&p.a, id), None);
}

#[test]
fn dropped_packet_is_not_delivered() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "refused", NOW, &mut p.rng).unwrap();
    cap_auto_resends(&p.a);
    let id = sent[0].id;
    assert!(p.a.drop_outbox_packet(&sent[0].encode(), NOW + 4).unwrap());
    assert_eq!(delivery_state(&p.a, id), (5, None, None, Some(i(NOW + 4))));
    assert_eq!(
        status_of(&p.a, &bob, "refused"),
        MessageStatus::NotDelivered
    );
    assert_eq!(outbox_row(&p.a, id), None);
    let row = row_of(&p.a, &bob, "refused");
    assert_eq!(p.a.take_failed_notices(), vec![(bob, row)]);
}

#[test]
fn dropped_packet_already_on_the_network_awaits_its_verdict() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "legacy", NOW, &mut p.rng).unwrap();
    let id = sent[0].id;
    p.a.record_deposit(id, NODE, NOW).unwrap();
    // A node accepted it earlier: only `confirm_expired` may fail it.
    assert!(!p.a.drop_outbox_packet(&sent[0].encode(), NOW + 4).unwrap());
    assert_eq!(delivery_state(&p.a, id).0, 1);
    assert!(outbox_row(&p.a, id).is_some());
    assert!(p.a.take_failed_notices().is_empty());
}

/// Rewrites the deliveries of the message `body` with hand-written
/// `(own, status)` rows and recomputes its status.
fn recompute_with(p: &mut Pair, body: &str, rows: &[(i64, i64)]) -> MessageStatus {
    let bob = p.b.fingerprint();
    let mid =
        p.a.messages_with(&bob, NOW)
            .unwrap()
            .into_iter()
            .find(|m| m.body == body)
            .unwrap()
            .message_id;
    let conn = p.a.store.conn();
    conn.execute(
        "DELETE FROM deliveries WHERE message_id = ?1",
        rusqlite::params![mid.0.as_slice()],
    )
    .unwrap();
    for (n, (own, status)) in rows.iter().enumerate() {
        conn.execute(
            "INSERT INTO deliveries(message_id, packet_id, device, status, own) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                mid.0.as_slice(),
                [u8::try_from(n).unwrap(); 16].as_slice(),
                [7u8; 32].as_slice(),
                status,
                own
            ],
        )
        .unwrap();
    }
    delivery::recompute_message_status(&p.a.store, mid).unwrap();
    status_of(&p.a, &bob, body)
}

#[test]
fn recompute_precedence_of_contact_deliveries() {
    let mut p = settled_pair();
    p.a.send_text(&p.b.fingerprint(), "mix", NOW, &mut p.rng)
        .unwrap();
    let cases: [(&[(i64, i64)], MessageStatus); 6] = [
        (&[(0, 3), (0, 1)], MessageStatus::Received),
        (&[(0, 1), (0, 0)], MessageStatus::OnNetwork),
        (&[(0, 1), (0, 5)], MessageStatus::OnNetwork),
        (&[(0, 0), (0, 5)], MessageStatus::Pending),
        (&[(0, 5), (0, 5)], MessageStatus::NotDelivered),
        // My own copy received never makes the message received.
        (&[(1, 3), (0, 5)], MessageStatus::NotDelivered),
    ];
    for (rows, want) in cases {
        assert_eq!(recompute_with(&mut p, "mix", rows), want, "{rows:?}");
    }
}

#[test]
fn ack_is_taken_a_day_past_its_expiry() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "late-ack", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(sent[0].id, NODE, NOW).unwrap();
    let ack = match p
        .b
        .receive(&sent[0].encode(), "t", NOW, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    let ack_expiry = u64::from(ack.expires_at);
    // Beyond the grace: expired.
    let mut q = settled_pair();
    let other =
        q.a.send_text(&q.b.fingerprint(), "too-late", NOW, &mut q.rng)
            .unwrap();
    let late = match q
        .b
        .receive(&other[0].encode(), "t", NOW, &mut q.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    let late_expiry = u64::from(late.expires_at);
    assert!(matches!(
        q.a.receive(
            &late.encode(),
            "t",
            late_expiry + ACK_GRACE_SECS + 1,
            &mut q.rng
        )
        .unwrap(),
        ReceiveOutcome::Expired
    ));
    // Within the grace: the delivery is proven.
    assert!(matches!(
        p.a.receive(
            &ack.encode(),
            "t",
            ack_expiry + ACK_GRACE_SECS - 3_600,
            &mut p.rng
        )
        .unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    assert_eq!(status_of(&p.a, &bob, "late-ack"), MessageStatus::Received);
}

#[test]
fn ack_with_an_early_expiry_is_bounded_by_the_message() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "early-ack", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(sent[0].id, NODE, NOW).unwrap();
    let message_expiry = u64::from(sent[0].expires_at);
    // Bob's clock is 10 hours behind: his receipt expires well before the
    // message.
    let ack = match p
        .b
        .receive(&sent[0].encode(), "t", NOW - 10 * 3_600, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    assert!(u64::from(ack.expires_at) + 9 * 3_600 < message_expiry);
    // Past the receipt's own expiry plus the grace, within the message's:
    // the nodes still serve it, and it still proves the delivery.
    let at = message_expiry + ACK_GRACE_SECS - 3_600;
    assert!(u64::from(ack.expires_at) + ACK_GRACE_SECS < at);
    let mut q_rng = StdRng::seed_from_u64(5);
    // Beyond the message's expiry plus the grace: expired.
    assert!(matches!(
        p.a.receive(
            &ack.encode(),
            "t",
            message_expiry + ACK_GRACE_SECS + 1,
            &mut q_rng
        )
        .unwrap(),
        ReceiveOutcome::Expired
    ));
    assert!(matches!(
        p.a.receive(&ack.encode(), "t", at, &mut q_rng).unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    assert_eq!(status_of(&p.a, &bob, "early-ack"), MessageStatus::Received);
}

// --- Lot M, task 3: deletion, tombstones.

/// Deliveries of the message `message_id`, as `(own, status)`, own last.
fn deliveries_of(c: &Core, message_id: MessageId) -> Vec<(i64, i64)> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT own, status FROM deliveries WHERE message_id = ?1 ORDER BY own, status")
        .unwrap();
    stmt.query_map(rusqlite::params![message_id.0.as_slice()], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
    .unwrap()
    .collect::<rusqlite::Result<Vec<_>>>()
    .unwrap()
}

fn message_id_of(c: &Core, contact: &Fingerprint, body: &str) -> MessageId {
    c.messages_with(contact, NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.body == body)
        .unwrap()
        .message_id
}

fn has_message(c: &Core, contact: &Fingerprint, body: &str) -> bool {
    c.messages_with(contact, NOW)
        .unwrap()
        .iter()
        .any(|m| m.body == body)
}

fn tombstones(c: &Core) -> i64 {
    c.store
        .conn()
        .query_row("SELECT count(*) FROM deleted_messages", [], |r| r.get(0))
        .unwrap()
}

fn route_steps_of(c: &Core, packet: PacketId) -> i64 {
    c.store
        .conn()
        .query_row(
            "SELECT count(*) FROM route_steps WHERE packet_id = ?1",
            rusqlite::params![packet.0.as_slice()],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn delete_pending_cancels_and_drops_own_copies() {
    let (_d, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "never", NOW, &mut rng).unwrap();
    // Bob's device first, then the copy for my tablet.
    assert_eq!(sent.len(), 2);
    let mid = message_id_of(&a, &bob, "never");
    let row = row_of(&a, &bob, "never");
    assert_eq!(route_steps_of(&a, sent[0].id), 1);
    let outcome = a.delete_message(row, NOW + 5, &mut rng).unwrap().0;
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: 1,
            cancelled: 1,
            // Bob's one device; the copy for my tablet is not counted.
            devices_left: 0,
            devices_total: 1,
            ..DeleteOutcome::default()
        }
    );
    assert!(!has_message(&a, &bob, "never"));
    // Nobody receives it: neither Bob nor my tablet.
    assert!(deliveries_of(&a, mid).is_empty());
    for p in &sent {
        assert_eq!(outbox_row(&a, p.id), None);
        assert_eq!(route_steps_of(&a, p.id), 0);
    }
    assert!(a.awaited_ack_mailboxes(NOW + 5).unwrap().is_empty());
    assert_eq!(tombstones(&a), 1);
}

#[test]
fn delete_after_deposit_reports_already_left() {
    let (_d, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "gone", NOW, &mut rng).unwrap();
    let mid = message_id_of(&a, &bob, "gone");
    a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    let outcome = a
        .delete_message(row_of(&a, &bob, "gone"), NOW + 5, &mut rng)
        .unwrap()
        .0;
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: 1,
            already_left: 1,
            still_receiving: vec![bob],
            own_copies_kept: true,
            devices_left: 1,
            devices_total: 1,
            ..DeleteOutcome::default()
        }
    );
    assert!(!has_message(&a, &bob, "gone"));
    // Bob receives it all the same: its packet stays queued (redeposited
    // if lost) and the copy for my tablet keeps going.
    assert_eq!(outbox_row(&a, sent[0].id), Some(Some(i(NOW + 1))));
    assert_eq!(outbox_row(&a, sent[1].id), Some(None));
    assert_eq!(deliveries_of(&a, mid), vec![(0, 1), (1, 0)]);
    // No ack subscription is left for a message that is gone.
    assert!(a.awaited_ack_mailboxes(NOW + 5).unwrap().is_empty());
}

#[test]
fn kept_delivery_of_a_deleted_message_settles() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let acked = p.a.send_text(&bob, "acked", NOW, &mut p.rng).unwrap();
    let lost = p.a.send_text(&bob, "lost", NOW, &mut p.rng).unwrap();
    for s in [&acked, &lost] {
        p.a.record_deposit(s[0].id, NODE, NOW).unwrap();
    }
    let rows = [row_of(&p.a, &bob, "acked"), row_of(&p.a, &bob, "lost")];
    assert_eq!(
        p.a.delete_messages(&rows, NOW + 1, &mut p.rng)
            .unwrap()
            .0
            .already_left,
        2
    );
    // The ack still clears its packet from the queue.
    let ack = match p
        .b
        .receive(&acked[0].encode(), "t", NOW, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    assert!(matches!(
        p.a.receive(&ack.encode(), "t", NOW + 2, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    assert_eq!(outbox_row(&p.a, acked[0].id), None);
    assert_eq!(delivery_state(&p.a, acked[0].id).0, 3);
    // The other still gets its verdict, without a failure notice for a
    // message that no longer exists.
    let expiry = u64::from(lost[0].expires_at);
    assert_eq!(
        p.a.awaiting_verdict(expiry).unwrap(),
        vec![(lost[0].id, lost[0].mailbox)]
    );
    assert!(p.a.confirm_expired(lost[0].id, expiry + 1).unwrap());
    assert_eq!(outbox_row(&p.a, lost[0].id), None);
    assert!(p.a.awaiting_verdict(expiry + 1).unwrap().is_empty());
    assert!(p.a.take_failed_notices().is_empty());
}

#[test]
fn delete_mixed_devices_is_partly_cancelled() {
    let (_d, a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    // Alice has two devices: one packet each.
    let sent = b.send_text(&alice, "half", NOW, &mut rng).unwrap();
    assert_eq!(sent.len(), 2);
    let mid = message_id_of(&b, &alice, "half");
    b.record_deposit(sent[0].id, NODE, NOW).unwrap();
    let outcome = b
        .delete_message(row_of(&b, &alice, "half"), NOW + 5, &mut rng)
        .unwrap()
        .0;
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: 1,
            partly_cancelled: 1,
            still_receiving: vec![alice],
            devices_left: 1,
            devices_total: 2,
            ..DeleteOutcome::default()
        }
    );
    assert_eq!(deliveries_of(&b, mid), vec![(0, 1)]);
    assert!(outbox_row(&b, sent[0].id).is_some());
    assert_eq!(outbox_row(&b, sent[1].id), None);
}

#[test]
fn delete_not_delivered_drops_its_deliveries() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "late", NOW, &mut p.rng).unwrap();
    let mid = message_id_of(&p.a, &bob, "late");
    p.a.expire_due(u64::from(sent[0].expires_at) + 1).unwrap();
    assert_eq!(status_of(&p.a, &bob, "late"), MessageStatus::NotDelivered);
    let row = row_of(&p.a, &bob, "late");
    let outcome =
        p.a.delete_message(row, NOW + DAY_SECS, &mut p.rng)
            .unwrap()
            .0;
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: 1,
            ..DeleteOutcome::default()
        }
    );
    assert!(deliveries_of(&p.a, mid).is_empty());
    // Gone already: nothing more.
    assert_eq!(
        p.a.delete_message(row, NOW + DAY_SECS, &mut p.rng)
            .unwrap()
            .0,
        DeleteOutcome::default()
    );
}

const DAY_SECS: u64 = 86_400;

#[test]
fn delete_received_message_keeps_inbound() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let b_fp = p.b.fingerprint();
    let first =
        p.a.send_text(&b_fp, "read-me", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    let ack = match p.b.receive(&first.encode(), "t", NOW, &mut p.rng).unwrap() {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    let row = row_of(&p.b, &a_fp, "read-me");
    let outcome = p.b.delete_message(row, NOW + 1, &mut p.rng).unwrap().0;
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: 1,
            ..DeleteOutcome::default()
        }
    );
    assert!(!has_message(&p.b, &a_fp, "read-me"));
    // The pending ack still leaves; the packet stays known.
    assert!(outbox_row(&p.b, ack.id).is_some());
    let inbound: i64 =
        p.b.store
            .conn()
            .query_row(
                "SELECT count(*) FROM inbound WHERE packet_id = ?1",
                rusqlite::params![first.id.0.as_slice()],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(inbound, 1);
    // The contact resends it (same identifier, new packet): it stays gone,
    // and is acked.
    let mid = message_id_of(&p.a, &b_fp, "read-me");
    let again = seal_body(
        &mut p.a,
        &send::Target::Contact(b_fp),
        &Body::Text("read-me".into()),
        mid,
        &mut p.rng,
    )
    .remove(0)
    .0;
    assert!(matches!(
        p.b.receive(&again.encode(), "t", NOW + 2, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Duplicate
    ));
    assert!(!has_message(&p.b, &a_fp, "read-me"));
}

#[test]
fn cancel_all_pending_touches_only_pending_messages() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    p.a.send_text(&bob, "p1", NOW, &mut p.rng).unwrap();
    p.a.send_text(&bob, "p2", NOW, &mut p.rng).unwrap();
    let dep = p.a.send_text(&bob, "dep", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(dep[0].id, NODE, NOW).unwrap();
    let got = p.a.send_text(&bob, "got", NOW, &mut p.rng).unwrap();
    let ack = match p.b.receive(&got[0].encode(), "t", NOW, &mut p.rng).unwrap() {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    p.a.receive(&ack.encode(), "t", NOW, &mut p.rng).unwrap();
    let before = p.a.messages_with(&bob, NOW).unwrap().len();
    let outcome = p.a.cancel_all_pending(NOW + 10, &mut p.rng).unwrap().0;
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: 2,
            cancelled: 2,
            ..DeleteOutcome::default()
        }
    );
    let left: Vec<String> =
        p.a.messages_with(&bob, NOW)
            .unwrap()
            .into_iter()
            .map(|m| m.body)
            .collect();
    assert_eq!(left.len(), before - 2);
    assert!(!left.contains(&"p1".to_string()) && !left.contains(&"p2".to_string()));
    for body in ["x", "y", "dep", "got"] {
        assert!(left.contains(&body.to_string()), "{body}");
    }
    // Nothing more to cancel.
    assert_eq!(
        p.a.cancel_all_pending(NOW + 10, &mut p.rng).unwrap().0,
        DeleteOutcome::default()
    );
}

#[test]
fn tombstones_kept_for_good() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let b_fp = p.b.fingerprint();
    let first =
        p.a.send_text(&b_fp, "brief", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    p.b.receive(&first.encode(), "t", NOW, &mut p.rng).unwrap();
    p.b.delete_message(row_of(&p.b, &a_fp, "brief"), NOW, &mut p.rng)
        .unwrap();
    assert_eq!(tombstones(&p.b), 1);
    // Weeks of log activity (the log's purge clock advances by two days
    // at most per entry): the tombstone stays, a retry may come any time.
    for k in 0..30 {
        p.b.send_text(&a_fp, "later", NOW + k * DAY_SECS, &mut p.rng)
            .unwrap();
    }
    assert_eq!(tombstones(&p.b), 1);
}

#[test]
fn delete_after_unconfirmed_deposit_reports_already_left() {
    let (_d, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "maybe", NOW, &mut rng).unwrap();
    let mid = message_id_of(&a, &bob, "maybe");
    // A deposit request left for Bob's packet; its answer never came: a
    // node may hold it.
    a.record_deposit_tried(sent[0].id, NOW + 1).unwrap();
    a.record_deposit_tried(sent[0].id, NOW + 2).unwrap();
    let tried: Option<i64> = a
        .store
        .conn()
        .query_row(
            "SELECT deposit_tried_at FROM outbox WHERE packet_id = ?1",
            rusqlite::params![sent[0].id.0.as_slice()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tried, Some(i(NOW + 1)));
    assert_eq!(delivery_state(&a, sent[0].id).0, 0);
    let outcome = a
        .delete_message(row_of(&a, &bob, "maybe"), NOW + 5, &mut rng)
        .unwrap()
        .0;
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: 1,
            already_left: 1,
            still_receiving: vec![bob],
            own_copies_kept: true,
            // A tried deposit may have reached a node: it counts as left.
            devices_left: 1,
            devices_total: 1,
            ..DeleteOutcome::default()
        }
    );
    // Its packet keeps going, and so does the copy for my tablet.
    assert!(outbox_row(&a, sent[0].id).is_some());
    assert!(outbox_row(&a, sent[1].id).is_some());
    assert_eq!(deliveries_of(&a, mid), vec![(0, 0), (1, 0)]);
    // An unknown packet is ignored.
    a.record_deposit_tried(PacketId([9; 16]), NOW).unwrap();
}

#[test]
fn tried_own_copy_is_kept_when_nobody_receives() {
    let (_d, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "copy tried", NOW, &mut rng).unwrap();
    a.record_deposit_tried(sent[1].id, NOW + 1).unwrap();
    let outcome = a
        .delete_message(row_of(&a, &bob, "copy tried"), NOW + 5, &mut rng)
        .unwrap()
        .0;
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: 1,
            cancelled: 1,
            own_copies_kept: true,
            devices_left: 0,
            devices_total: 1,
            ..DeleteOutcome::default()
        }
    );
    assert_eq!(outbox_row(&a, sent[0].id), None);
    assert!(outbox_row(&a, sent[1].id).is_some());
}

#[test]
fn a_tried_deposit_counts_in_devices_tried() {
    let (_d, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "tried", NOW, &mut rng).unwrap();
    let row = row_of(&a, &bob, "tried");
    let summary = |a: &mut Core| a.deliveries_of(&[row], NOW + 3).unwrap()[0].1.unwrap();
    assert_eq!(summary(&mut a).devices_tried, 0);
    // The request was sent, its answer lost: the packet may be on a node.
    a.record_deposit_tried(sent[0].id, NOW + 1).unwrap();
    let s = summary(&mut a);
    assert_eq!(
        (s.devices_tried, s.devices_left, s.devices_pending),
        (1, 0, 1)
    );
    assert_eq!(s.state, MessageStatus::Pending, "the state stays Pending");
    let detail = a.message_delivery(row, NOW + 3).unwrap().unwrap();
    assert_eq!(detail.summary.devices_tried, 1);
    let rows = a.messages_with_delivery(&bob, NOW + 3).unwrap();
    assert_eq!(rows[0].1.unwrap().devices_tried, 1);
    let pending = a.pending_packets(NOW + 3).unwrap();
    assert_eq!(pending.messages[0].devices_tried, 1);
    assert_eq!(pending.messages[0].devices_left, 0);
}

#[test]
fn delete_event_has_no_content() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    p.a.send_text(&bob, "secret words", NOW, &mut p.rng)
        .unwrap();
    let dep = p.a.send_text(&bob, "other words", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(dep[0].id, NODE, NOW).unwrap();
    let rows = [
        row_of(&p.a, &bob, "secret words"),
        row_of(&p.a, &bob, "other words"),
    ];
    p.a.delete_messages(&rows, NOW + 1, &mut p.rng).unwrap();
    let (_, last) = p.a.transparency_log(1).unwrap().remove(0);
    assert_eq!(
        last,
        TransparencyEvent::MessagesDeleted {
            count: 2,
            cancelled: 1,
            already_left: 1,
            from_other_device: false,
        }
    );
    assert!(!last.is_security());
    let text = last.describe();
    assert!(!text.contains("words") && !text.contains("bob"), "{text}");
    let bytes: Vec<u8> =
        p.a.store
            .conn()
            .query_row(
                "SELECT event FROM transparency ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
    assert!(!bytes.windows(5).any(|w| w == b"words"));
    assert!(!bytes.windows(32).any(|w| w == bob.0.as_slice()));
    // Nothing deleted, nothing logged.
    let n = p.a.transparency_log(10_000).unwrap().len();
    p.a.delete_messages(&rows, NOW + 2, &mut p.rng).unwrap();
    assert_eq!(p.a.transparency_log(10_000).unwrap().len(), n);
}

#[test]
fn tombstone_blocks_history_import() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(31);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let (c, _) = Core::create(&dir.path().join("c"), &[3; 32], "c", NOW, &mut rng).unwrap();
    let c_fp = a
        .add_contact(&c.contact_card("C").unwrap(), Some("c"), NOW, &mut rng)
        .unwrap();
    a.send_text(&c_fp, "kept", NOW, &mut rng).unwrap();
    a.send_text(&c_fp, "deleted", NOW, &mut rng).unwrap();
    let deleted = message_id_of(&a, &c_fp, "deleted");
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t, req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    let out = a.link_device(&req, true, NOW, &mut rng).unwrap();
    // T already deleted that message (its tombstone is there): the
    // archive does not bring it back.
    t.store
        .conn()
        .execute(
            "INSERT INTO deleted_messages(message_id, at) VALUES (?1, ?2)",
            rusqlite::params![deleted.0.as_slice(), i(NOW)],
        )
        .unwrap();
    t.finish_link(&out.bundle, out.history.as_ref(), NOW + 1)
        .unwrap();
    assert!(has_message(&t, &c_fp, "kept"));
    assert!(!has_message(&t, &c_fp, "deleted"));
    assert!(
        t.transparency_log(10)
            .unwrap()
            .iter()
            .any(|(_, e)| *e == TransparencyEvent::HistoryImported { count: 1 })
    );
}

// --- Lot M, task 4: delivery queries, pending packets, noted changes.

use crate::store::{
    DeliverySummary, DeviceDeliveryRow, OwnCopies, PendingKind, PendingMessage, PendingPackets,
    PendingSync, RelayHop,
};

/// The receipt `to` emits on receiving `packet`, if it opens it.
fn ack_from(to: &mut Core, packet: &Packet, rng: &mut StdRng) -> Option<Packet> {
    ack_at(to, packet, NOW, rng)
}

/// `ack_from`, received at `now`.
fn ack_at(to: &mut Core, packet: &Packet, now: u64, rng: &mut StdRng) -> Option<Packet> {
    match to.receive(&packet.encode(), "t", now, rng).unwrap() {
        ReceiveOutcome::Message { ack, .. } => Some(ack),
        _ => None,
    }
}

/// The packet a receipt acknowledges.
fn acked_by(ack: &Packet) -> PacketId {
    PacketId(ack.payload[..16].try_into().unwrap())
}

fn tier_size(p: &Packet) -> u32 {
    u32::try_from(p.tier.size()).unwrap()
}

#[test]
fn summary_counts_devices_per_state() {
    let (_d, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    // Alice has two devices: one packet each.
    let sent = b.send_text(&alice, "two", NOW, &mut rng).unwrap();
    assert_eq!(sent.len(), 2);
    let ack = sent
        .iter()
        .find_map(|p| ack_from(&mut a, p, &mut rng))
        .unwrap();
    let other = sent.iter().find(|p| p.id != acked_by(&ack)).unwrap();
    assert!(matches!(
        b.receive(&ack.encode(), "t", NOW + 4, &mut rng).unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    let row = row_of(&b, &alice, "two");
    let received = DeliverySummary {
        state: MessageStatus::Received,
        sealed_at: NOW,
        deposited_at: None,
        received_at: Some(NOW + 4),
        expired_at: None,
        devices: 2,
        devices_received: 1,
        devices_left: 1,
        devices_tried: 0,
        devices_pending: 1,
        awaiting_verdict: false,
        rescue_sent_at: None,
    };
    let rows = b.messages_with_delivery(&alice, NOW + 5).unwrap();
    let (m, summary) = rows.iter().find(|(m, _)| m.id == row).unwrap();
    assert_eq!(m.body, "two");
    assert_eq!(*summary, Some(received));
    assert_eq!(
        b.deliveries_of(&[row, 9_999], NOW + 5).unwrap(),
        vec![(row, Some(received))],
        "an unknown or deleted row is left out"
    );
    // The other device's packet reaches a node.
    b.record_deposit(other.id, NODE, NOW + 6).unwrap();
    let detail = b.message_delivery(row, NOW + 7).unwrap().unwrap();
    assert_eq!(detail.row_id, row);
    assert_eq!(detail.contact, alice);
    assert_eq!(
        detail.summary,
        DeliverySummary {
            deposited_at: Some(NOW + 6),
            devices_left: 2,
            devices_pending: 0,
            awaiting_verdict: true,
            ..received
        }
    );
    assert_eq!(detail.deliveries.len(), 2);
    assert!(detail.deliveries.iter().all(|d| !d.own));
    let deposited: Vec<&DeviceDeliveryRow> = detail
        .deliveries
        .iter()
        .filter(|d| d.state == MessageStatus::OnNetwork)
        .collect();
    assert_eq!(deposited.len(), 1);
    assert_eq!(deposited[0].node.as_deref(), Some(NODE));
    assert_eq!(deposited[0].deposited_at, Some(NOW + 6));
    assert_eq!(deposited[0].size, Some(tier_size(other)));
    assert_eq!(
        detail.relays,
        vec![RelayHop {
            node: NODE.into(),
            at: NOW + 6,
            size: tier_size(other),
        }]
    );
    // Bob has no other device: no copy.
    assert_eq!(detail.own_copies, OwnCopies::default());
}

#[test]
fn detail_counts_own_copies_and_falls_back_to_delivery_nodes() {
    let (_d, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "copied", NOW, &mut rng).unwrap();
    // Bob's device first, then the copy for my tablet.
    a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    a.record_deposit(sent[0].id, "B2C4D6F8", NOW + 2).unwrap();
    let row = row_of(&a, &bob, "copied");
    let detail = a.message_delivery(row, NOW + 3).unwrap().unwrap();
    assert_eq!(
        detail.own_copies,
        OwnCopies {
            total: 1,
            left: 0,
            waiting: 1
        }
    );
    assert_eq!(
        detail.deliveries.iter().map(|d| d.own).collect::<Vec<_>>(),
        vec![false, true]
    );
    // Two relays from the route, in order.
    let nodes: Vec<String> = detail.relays.iter().map(|r| r.node.clone()).collect();
    assert_eq!(nodes, vec![NODE.to_string(), "B2C4D6F8".to_string()]);
    // Route steps purged (30 days): the delivery's first node remains.
    a.store
        .conn()
        .execute("DELETE FROM route_steps", [])
        .unwrap();
    let detail = a.message_delivery(row, NOW + 3).unwrap().unwrap();
    assert_eq!(
        detail.relays,
        vec![RelayHop {
            node: NODE.into(),
            at: NOW + 1,
            size: tier_size(&sent[0]),
        }]
    );
}

#[test]
fn message_from_another_device_has_no_summary() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "elsewhere", NOW, &mut rng).unwrap();
    // The sender knows its delivery.
    let a_row = row_of(&a, &bob, "elsewhere");
    assert!(a.deliveries_of(&[a_row], NOW).unwrap()[0].1.is_some());
    // My tablet gets the copy: sent from another device, no delivery known.
    assert!(matches!(
        t.receive(&sent[1].encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Synced { .. }
    ));
    let row = row_of(&t, &bob, "elsewhere");
    let rows = t.messages_with_delivery(&bob, NOW).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0.id, row);
    assert_eq!(rows[0].1, None);
    assert_eq!(t.deliveries_of(&[row], NOW).unwrap(), vec![(row, None)]);
    assert_eq!(t.message_delivery(row, NOW).unwrap(), None);
    assert_eq!(t.delivery_counts(&bob, NOW).unwrap(), [0; 5]);
    // A received message has none either.
    assert!(ack_from(&mut b, &sent[0], &mut rng).is_some());
    let b_row = row_of(&b, &alice, "elsewhere");
    let rows = b.messages_with_delivery(&alice, NOW).unwrap();
    assert_eq!(rows.iter().find(|(m, _)| m.id == b_row).unwrap().1, None);
    assert_eq!(b.message_delivery(b_row, NOW).unwrap(), None);
}

fn bodies(page: &[(MessageRow, DeliverySummary)]) -> Vec<&str> {
    page.iter().map(|(m, _)| m.body.as_str()).collect()
}

#[test]
fn counts_and_pages_ignore_messages_without_contact_delivery() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    // "x" (received by Bob) and "y" (from Bob) come from `pair`. A sent
    // message without any delivery to Bob (imported, or sent from another
    // of my devices) is stored `OnNetwork`.
    p.a.store
        .insert_message(
            bob,
            Direction::Out,
            "imported",
            MessageStatus::OnNetwork,
            NOW + 1,
            MessageId([9; 16]),
        )
        .unwrap();
    for (n, body) in ["p1", "p2", "p3"].into_iter().enumerate() {
        let at = NOW + 10 + u64::try_from(n).unwrap();
        p.a.send_text(&bob, body, at, &mut p.rng).unwrap();
    }
    let dep = p.a.send_text(&bob, "dep", NOW + 20, &mut p.rng).unwrap();
    p.a.record_deposit(dep[0].id, NODE, NOW + 21).unwrap();
    assert_eq!(
        p.a.delivery_counts(&bob, NOW + 30).unwrap(),
        [3, 1, 1, 0, 0]
    );
    let page =
        p.a.delivery_page(&bob, MessageStatus::OnNetwork, 50, 0, NOW + 30)
            .unwrap();
    assert_eq!(bodies(&page), vec!["dep"]);
    assert_eq!(page[0].1.deposited_at, Some(NOW + 21));
    let page =
        p.a.delivery_page(&bob, MessageStatus::Received, 50, 0, NOW + 30)
            .unwrap();
    assert_eq!(bodies(&page), vec!["x"]);
    // Newest first, by pages.
    let first =
        p.a.delivery_page(&bob, MessageStatus::Pending, 2, 0, NOW + 30)
            .unwrap();
    assert_eq!(bodies(&first), vec!["p3", "p2"]);
    assert!(first.iter().all(|(_, s)| s.devices == 1));
    let second =
        p.a.delivery_page(&bob, MessageStatus::Pending, 2, 2, NOW + 30)
            .unwrap();
    assert_eq!(bodies(&second), vec!["p1"]);
    assert!(
        p.a.delivery_page(&bob, MessageStatus::NotDelivered, 50, 0, NOW + 30)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reads_expire_due_packets_first() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "slept", NOW, &mut p.rng).unwrap();
    let later = u64::from(sent[0].expires_at) + 1;
    // The app slept past the expiry: no sync ran, the read is right.
    let rows = p.a.messages_with_delivery(&bob, later).unwrap();
    let (m, summary) = rows.iter().find(|(m, _)| m.body == "slept").unwrap();
    assert_eq!(m.status, MessageStatus::NotDelivered);
    let summary = summary.unwrap();
    assert_eq!(summary.state, MessageStatus::NotDelivered);
    assert_eq!(summary.expired_at, Some(u64::from(sent[0].expires_at)));
    assert_eq!(summary.devices_pending, 0);
    assert_eq!(p.a.delivery_counts(&bob, later).unwrap(), [0, 0, 1, 1, 0]);
}

/// Alice (with a tablet) and Bob, with one pending packet of each sort on
/// Alice's side, plus packets that are not pending. Returns the Bob
/// message's packets.
fn pending_scene() -> (TempDir, Core, Fingerprint, Vec<Packet>, StdRng) {
    let (d, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    // An ack for a message from Bob (its reference leads to Bob).
    let from_bob = b.send_text(&alice, "hi", NOW, &mut rng).unwrap();
    assert!(
        from_bob
            .iter()
            .filter_map(|p| ack_from(&mut a, p, &mut rng))
            .count()
            == 1
    );
    // An ack queued before the migration: no reference.
    let old_ack = Packet {
        kind: Kind::Ack,
        hops: DEFAULT_HOPS,
        tier: Tier::fit(32).unwrap(),
        id: PacketId([0xAB; 16]),
        expires_at: u32::try_from(NOW + DAY_SECS).unwrap(),
        mailbox: from_bob[0].mailbox,
        payload: vec![0; 32],
    };
    a.store
        .outbox_put(
            old_ack.id,
            &old_ack.encode(),
            Kind::Ack,
            NOW + DAY_SECS,
            NOW,
            None,
        )
        .unwrap();
    // A message: Bob's packet and the copy for my tablet.
    let sent = a.send_text(&bob, "m", NOW, &mut rng).unwrap();
    assert_eq!(sent.len(), 2);
    // Synchronisation for my tablet without a message.
    a.mark_verified(&bob, NOW, &mut rng).unwrap();
    // Not pending: a message already deposited.
    let dep = a.send_text(&bob, "dep", NOW, &mut rng).unwrap();
    a.record_deposit(dep[0].id, NODE, NOW).unwrap();
    a.record_deposit(dep[1].id, NODE, NOW).unwrap();
    // A message deleted after its packet to Bob left: its copy for my
    // tablet keeps going, without a row.
    let kept = a.send_text(&bob, "kept", NOW, &mut rng).unwrap();
    a.record_deposit(kept[0].id, NODE, NOW).unwrap();
    let row = row_of(&a, &bob, "kept");
    assert!(
        a.delete_message(row, NOW, &mut rng)
            .unwrap()
            .0
            .own_copies_kept
    );
    (d, a, bob, sent, rng)
}

#[test]
fn pending_kinds_are_classified() {
    let (_d, mut a, bob, sent, _rng) = pending_scene();
    let pending = a.pending_packets(NOW + 1).unwrap();
    assert_eq!(
        pending.messages,
        vec![PendingMessage {
            row_id: row_of(&a, &bob, "m"),
            contact: bob,
            body: "m".into(),
            media: None,
            sealed_at: NOW,
            expires_at: u64::from(sent[0].expires_at),
            packets: 1,
            devices: 1,
            devices_left: 0,
            devices_tried: 0,
        }]
    );
    assert_eq!(
        pending.sync,
        vec![
            // With and without a reference.
            PendingSync {
                kind: PendingKind::Ack,
                packets: 2,
                contacts: vec![bob],
            },
            // The copy of "m" and that of the deleted "kept".
            PendingSync {
                kind: PendingKind::OwnCopy,
                packets: 2,
                contacts: vec![bob],
            },
            // The verification, and the deletion of "kept" for my tablet.
            PendingSync {
                kind: PendingKind::DeviceSync,
                packets: 2,
                contacts: vec![],
            },
            // The card update sent to Bob when the tablet was linked, and
            // Alice's rescue certificate, sent when Bob first wrote.
            PendingSync {
                kind: PendingKind::CardUpdate,
                packets: 2,
                contacts: vec![bob],
            },
        ]
    );
    assert_eq!(pending.packets, 9);
}

#[test]
fn pending_count_equals_screen_total() {
    let (_d, mut a, _bob, sent, _rng) = pending_scene();
    let total = |p: &PendingPackets| -> u32 {
        p.messages.iter().map(|m| m.packets).sum::<u32>()
            + p.sync.iter().map(|s| s.packets).sum::<u32>()
    };
    let pending = a.pending_packets(NOW + 1).unwrap();
    assert!(pending.packets > 0);
    assert_eq!(total(&pending), pending.packets);
    assert_eq!(a.pending_count(NOW + 1).unwrap(), pending.packets);
    // Past every expiry, the deposited packets still await their verdict
    // in the queue, yet nothing is pending.
    let later = u64::from(sent[0].expires_at) + DAY_SECS;
    let pending = a.pending_packets(later).unwrap();
    assert_eq!(pending, PendingPackets::default());
    assert_eq!(a.pending_count(later).unwrap(), 0);
    assert!(!a.awaiting_verdict(later).unwrap().is_empty());
}

#[test]
fn deposited_packets_and_deposited_acks_are_not_pending() {
    let mut p = pair();
    let alice = p.a.fingerprint();
    let bob = p.b.fingerprint();
    // Everything Bob queued while setting up reaches a node.
    for bytes in p.b.pending_outbox(NOW).unwrap() {
        let id = Packet::decode(&bytes).unwrap().id;
        p.b.record_deposit(id, NODE, NOW).unwrap();
    }
    assert_eq!(p.b.pending_count(NOW).unwrap(), 0);
    let sent = p.b.send_text(&alice, "out", NOW, &mut p.rng).unwrap();
    let from_alice = p.a.send_text(&bob, "in", NOW, &mut p.rng).unwrap();
    let ack = ack_from(&mut p.b, &from_alice[0], &mut p.rng).unwrap();
    let before = p.b.pending_packets(NOW).unwrap();
    assert_eq!(before.messages.len(), 1);
    assert_eq!(before.sync.len(), 1);
    assert_eq!(before.sync[0].kind, PendingKind::Ack);
    assert_eq!(p.b.pending_count(NOW).unwrap(), 2);
    p.b.record_deposit(ack.id, NODE, NOW).unwrap();
    let after = p.b.pending_packets(NOW).unwrap();
    assert!(after.sync.is_empty());
    assert_eq!(after.messages.len(), 1);
    p.b.record_deposit(sent[0].id, NODE, NOW).unwrap();
    assert_eq!(p.b.pending_packets(NOW).unwrap(), PendingPackets::default());
    assert_eq!(p.b.pending_count(NOW).unwrap(), 0);
}

#[test]
fn every_state_change_is_noted_once() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    p.a.take_delivery_changes();
    // A new message is not a state change.
    let s1 = p.a.send_text(&bob, "s1", NOW, &mut p.rng).unwrap();
    let r1 = row_of(&p.a, &bob, "s1");
    assert!(p.a.take_delivery_changes().is_empty());
    // Deposit, once.
    p.a.record_deposit(s1[0].id, NODE, NOW + 1).unwrap();
    p.a.record_deposit(s1[0].id, NODE, NOW + 2).unwrap();
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r1)]);
    assert!(p.a.take_delivery_changes().is_empty());
    // Ack.
    let ack = ack_from(&mut p.b, &s1[0], &mut p.rng).unwrap();
    p.a.receive(&ack.encode(), "t", NOW + 3, &mut p.rng)
        .unwrap();
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r1)]);
    // A replayed ack changes nothing.
    p.a.receive(&ack.encode(), "t", NOW + 4, &mut p.rng)
        .unwrap();
    assert!(p.a.take_delivery_changes().is_empty());
    // Expiry before deposit, then the retry.
    let s2 = p.a.send_text(&bob, "s2", NOW, &mut p.rng).unwrap();
    let r2 = row_of(&p.a, &bob, "s2");
    let e2 = u64::from(s2[0].expires_at) + 1;
    p.a.expire_due(e2).unwrap();
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r2)]);
    p.a.retry_message(r2, e2, NetKind::Wifi, &mut p.rng)
        .unwrap();
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r2)]);
    // Confirmed failure after a deposit.
    let s3 = p.a.send_text(&bob, "s3", e2, &mut p.rng).unwrap();
    let r3 = row_of(&p.a, &bob, "s3");
    p.a.record_deposit(s3[0].id, NODE, e2).unwrap();
    p.a.take_delivery_changes();
    let e3 = u64::from(s3[0].expires_at) + 1;
    assert!(p.a.confirm_expired(s3[0].id, e3).unwrap());
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r3)]);
    // Undeliverable packet.
    let s4 = p.a.send_text(&bob, "s4", e2, &mut p.rng).unwrap();
    let r4 = row_of(&p.a, &bob, "s4");
    assert!(p.a.drop_outbox_packet(&s4[0].encode(), e2).unwrap());
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r4)]);
    // Deletions: one change per deleted message.
    p.a.delete_messages(&[r1, r2, r4], e2, &mut p.rng).unwrap();
    assert_eq!(
        p.a.take_delivery_changes(),
        vec![(bob, r1), (bob, r2), (bob, r4)]
    );
    // Several changes of one message between two takes: noted once.
    let s5 = p.a.send_text(&bob, "s5", e2, &mut p.rng).unwrap();
    let r5 = row_of(&p.a, &bob, "s5");
    p.a.record_deposit(s5[0].id, NODE, e2).unwrap();
    let ack = ack_at(&mut p.b, &s5[0], e2, &mut p.rng).unwrap();
    p.a.receive(&ack.encode(), "t", e2, &mut p.rng).unwrap();
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r5)]);
    // An expiry found by a read, outside any sync.
    let s6 = p.a.send_text(&bob, "s6", e2, &mut p.rng).unwrap();
    let r6 = row_of(&p.a, &bob, "s6");
    let e6 = u64::from(s6[0].expires_at) + 1;
    p.a.delivery_counts(&bob, e6).unwrap();
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r6)]);
    assert!(p.a.take_delivery_changes().is_empty());
    // Kept packets of deleted messages settle without a change: no row.
    let s7 = p.a.send_text(&bob, "s7", e6, &mut p.rng).unwrap();
    let s8 = p.a.send_text(&bob, "s8", e6, &mut p.rng).unwrap();
    for s in [&s7, &s8] {
        p.a.record_deposit(s[0].id, NODE, e6).unwrap();
    }
    let rows = [row_of(&p.a, &bob, "s7"), row_of(&p.a, &bob, "s8")];
    p.a.delete_messages(&rows, e6, &mut p.rng).unwrap();
    assert_eq!(
        p.a.take_delivery_changes(),
        vec![(bob, rows[0]), (bob, rows[1])]
    );
    let ack = ack_at(&mut p.b, &s7[0], e6, &mut p.rng).unwrap();
    assert!(matches!(
        p.a.receive(&ack.encode(), "t", e6, &mut p.rng).unwrap(),
        ReceiveOutcome::AckReceived { .. }
    ));
    let e8 = u64::from(s8[0].expires_at) + 1;
    assert!(p.a.confirm_expired(s8[0].id, e8).unwrap());
    assert!(p.a.take_delivery_changes().is_empty());
}

#[test]
fn own_copy_of_a_deleted_message_notes_nothing() {
    let (_d, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "kept", NOW, &mut rng).unwrap();
    a.record_deposit(sent[0].id, NODE, NOW).unwrap();
    let row = row_of(&a, &bob, "kept");
    assert!(
        a.delete_message(row, NOW, &mut rng)
            .unwrap()
            .0
            .own_copies_kept
    );
    assert_eq!(a.take_delivery_changes(), vec![(bob, row)]);
    // The copy for my tablet expires undeposited: no row, no change.
    a.expire_due(u64::from(sent[1].expires_at) + 1).unwrap();
    assert_eq!(delivery_state(&a, sent[1].id).0, 5);
    assert!(a.take_delivery_changes().is_empty());
}

#[test]
fn change_lists_are_bounded() {
    let fp = Fingerprint([3; 32]);
    let mut list = delivery::ChangeList::default();
    let extra = 5;
    let last = i64::try_from(MAX_NOTED_CHANGES + extra).unwrap();
    for row in 1..=last {
        list.push((fp, row));
    }
    // Already listed: neither added again nor moved.
    list.push((fp, last - 1));
    let taken = list.take();
    // The oldest are dropped, each kept once.
    assert_eq!(taken.len(), MAX_NOTED_CHANGES);
    assert_eq!(taken[0], (fp, i64::try_from(extra).unwrap() + 1));
    assert_eq!(taken[MAX_NOTED_CHANGES - 1], (fp, last));
    assert!(list.take().is_empty());
    // Taken entries may be noted again.
    list.push((fp, 1));
    list.retain(|(_, row)| *row != 1);
    list.push((fp, 2));
    assert_eq!(list.take(), vec![(fp, 2)]);
}

#[test]
fn removed_contact_leaves_true_states() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let pend = p.a.send_text(&bob, "pend", NOW, &mut p.rng).unwrap();
    let dep = p.a.send_text(&bob, "dep", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(dep[0].id, NODE, NOW).unwrap();
    // A deposit was tried, its answer lost: a node may hold it.
    let tried = p.a.send_text(&bob, "tried", NOW, &mut p.rng).unwrap();
    p.a.record_deposit_tried(tried[0].id, NOW).unwrap();
    let r_pend = row_of(&p.a, &bob, "pend");
    let r_dep = row_of(&p.a, &bob, "dep");
    p.a.take_delivery_changes();
    p.a.remove_contact(&bob, NOW + 1, &mut p.rng).unwrap();
    // "x" (from `pair`) was received.
    assert_eq!(p.a.delivery_counts(&bob, NOW + 1).unwrap(), [1, 1, 1, 1, 0]);
    assert_eq!(status_of(&p.a, &bob, "pend"), MessageStatus::NotDelivered);
    assert_eq!(delivery_state(&p.a, pend[0].id).3, Some(i(NOW + 1)));
    assert_eq!(p.a.take_delivery_changes(), vec![(bob, r_pend)]);
    assert!(p.a.take_failed_notices().is_empty());
    assert_eq!(outbox_row(&p.a, pend[0].id), None);
    assert_eq!(outbox_row(&p.a, dep[0].id), Some(Some(i(NOW))));
    assert!(outbox_row(&p.a, tried[0].id).is_some());
    let pending = p.a.pending_packets(NOW + 1).unwrap();
    assert_eq!(p.a.pending_count(NOW + 1).unwrap(), pending.packets);
    // The deposited one still gets its verdict.
    let expiry = u64::from(dep[0].expires_at);
    assert!(
        p.a.awaiting_verdict(expiry)
            .unwrap()
            .contains(&(dep[0].id, dep[0].mailbox))
    );
    assert!(p.a.confirm_expired(dep[0].id, expiry + 1).unwrap());
    assert_eq!(status_of(&p.a, &bob, "dep"), MessageStatus::NotDelivered);
    assert!(p.a.take_delivery_changes().contains(&(bob, r_dep)));
    // No notification for a removed contact.
    assert!(p.a.take_failed_notices().is_empty());
}

/// Spec §13: under 50 ms on 10 000 messages, as the app is built
/// (optimized). Meant for a release run:
/// `cargo nextest run -p barking-core --cargo-profile release --run-ignored only
/// -E 'test(summary_query_under_50ms_on_10k_messages)'`. A debug build runs
/// SQLCipher unoptimized (about 3 times slower): the bound is scaled there.
#[test]
#[ignore = "performance check (spec §13), run by hand with --cargo-profile release"]
fn summary_query_under_50ms_on_10k_messages() {
    use std::time::{Duration, Instant};
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    // 10 000 sent messages with two contact deliveries each, written
    // directly (sealing them would take minutes).
    p.a.store
        .transaction(|tx| {
            for n in 0..10_000u32 {
                let mut mid = [0xEE; 16];
                mid[..4].copy_from_slice(&n.to_le_bytes());
                let mid = MessageId(mid);
                tx.insert_message(
                    bob,
                    Direction::Out,
                    "perf",
                    MessageStatus::Pending,
                    NOW + u64::from(n),
                    mid,
                )?;
                for dev in 0..2u8 {
                    let mut pid = [0xEF; 16];
                    pid[..4].copy_from_slice(&n.to_le_bytes());
                    pid[4] = dev;
                    tx.add_delivery(mid, PacketId(pid), DeviceId([dev; 16]), false, NOW, 1024)?;
                }
            }
            Ok(())
        })
        .unwrap();
    let mut times = Vec::new();
    for _ in 0..3 {
        let start = Instant::now();
        let rows = p.a.messages_with_delivery(&bob, NOW).unwrap();
        times.push(start.elapsed());
        assert!(rows.len() > 10_000);
    }
    eprintln!("messages_with_delivery on 10 000 messages: {times:?}");
    let best = *times.iter().min().unwrap();
    let bound = if cfg!(debug_assertions) { 150 } else { 50 };
    assert!(best < Duration::from_millis(bound), "{best:?}");
}

#[test]
fn draft_roundtrip_and_clear() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    assert_eq!(p.a.draft(&bob).unwrap(), None);
    p.a.set_draft(&bob, "hello", NOW).unwrap();
    assert_eq!(p.a.draft(&bob).unwrap().as_deref(), Some("hello"));
    p.a.set_draft(&bob, "hello again", NOW + 1).unwrap();
    assert_eq!(p.a.draft(&bob).unwrap().as_deref(), Some("hello again"));
    p.a.set_draft(&bob, "  \n", NOW + 2).unwrap();
    assert_eq!(p.a.draft(&bob).unwrap(), None);
}

#[test]
fn draft_survives_reopen() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("db");
    let mut rng = StdRng::seed_from_u64(9);
    let (mut a, _) = Core::create(&path, &[9; 32], "a", NOW, &mut rng).unwrap();
    let (_db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    a.set_draft(&fp, "later", NOW).unwrap();
    drop(a);
    let a = Core::open(&path, &[9; 32], NOW).unwrap();
    assert_eq!(a.draft(&fp).unwrap().as_deref(), Some("later"));
}

#[test]
fn draft_refuses_oversize_and_unknown() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    p.a.set_draft(&bob, "keep", NOW).unwrap();
    // The same error `send_text` gives for an oversize text.
    assert_eq!(
        p.a.set_draft(&bob, &"a".repeat(4001), NOW),
        p.a.send_text(&bob, &"a".repeat(4001), NOW, &mut p.rng)
            .map(|_| ())
    );
    assert_eq!(
        p.a.set_draft(&bob, &"a".repeat(4001), NOW),
        Err(CoreError::TooLarge)
    );
    assert_eq!(p.a.draft(&bob).unwrap().as_deref(), Some("keep"));
    p.a.set_draft(&bob, &"a".repeat(4000), NOW).unwrap();
    assert_eq!(
        p.a.set_draft(&Fingerprint([7; 32]), "x", NOW),
        Err(CoreError::UnknownContact)
    );
}

#[test]
fn draft_erased_with_contact() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    p.a.set_draft(&bob, "hello", NOW).unwrap();
    p.a.remove_contact(&bob, NOW, &mut p.rng).unwrap();
    assert_eq!(p.a.draft(&bob).unwrap(), None);
    p.a.add_contact(
        &p.b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    assert_eq!(p.a.draft(&bob).unwrap(), None);
}

#[test]
fn draft_erased_when_blocked() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    p.a.set_draft(&bob, "hello", NOW).unwrap();
    p.a.block_contact(&bob, NOW, &mut p.rng).unwrap();
    assert_eq!(p.a.draft(&bob).unwrap(), None);
}

/// Delivers every packet queued by `from` to `to`, ignoring what is not for it.
fn deliver_all(from: &mut Core, to: &mut Core, rng: &mut StdRng) {
    for b in from.pending_outbox(NOW + 9).unwrap() {
        let _ = to.receive(&b, "t", NOW + 9, rng);
    }
}

#[test]
fn draft_erased_when_contact_removed_by_sync() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert!(t.resolve("bob").is_ok());
    t.set_draft(&fp, "typing", NOW).unwrap();
    a.remove_contact(&fp, NOW + 5, &mut rng).unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(t.resolve("bob"), Err(CoreError::UnknownContact));
    assert_eq!(t.draft(&fp).unwrap(), None);
}

#[test]
fn draft_erased_when_blocked_by_sync() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    t.set_draft(&fp, "typing", NOW).unwrap();
    a.block_contact(&fp, NOW + 5, &mut rng).unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert!(t.store.block_state(fp).unwrap().blocked);
    assert_eq!(t.draft(&fp).unwrap(), None);
    // The conversation still open on `t` saves again: nothing is kept.
    t.set_draft(&fp, "typing more", NOW + 10).unwrap();
    assert_eq!(t.draft(&fp).unwrap(), None);
}

#[test]
fn watched_days_cover_the_whole_lifetime() {
    let mut p = pair();
    let day = 86_400;
    let later = NOW + day;
    // Polled yesterday: the full window still starts 8 days back.
    p.b.mark_polled(NOW).unwrap();
    let watched = p.b.watched_mailboxes(later).unwrap();
    let b_id = p.b.device.public().id();
    let s = best_session(&p.b);
    let oldest = session_mailbox(&s.mailbox_secret, &b_id, day_of(later) - 8);
    assert!(watched.contains(&oldest));
    // A packet Alice sealed 5 days ago (offline, deposited late) sits in the
    // mailbox of its seal day: still polled.
    let target = send::Target::Contact(p.b.fingerprint());
    let body = Body::Text("late".into());
    let Core { store, device, .. } = &mut p.a;
    let sealed = store
        .transaction(|tx| {
            send::seal_for(
                tx,
                device,
                &target,
                &body,
                MessageId([6; 16]),
                send::SealTime::at(NOW - 5 * day),
                &mut p.rng,
            )
        })
        .unwrap();
    let (late, _) = &sealed[0];
    assert!(watched.contains(&late.mailbox));
}

// --- Lot 2, task 2: Ext envelope, unknown kinds, sender x kind matrix.

fn ext(kind: u16, unknown: UnknownPolicy) -> Body {
    Body::Ext {
        kind,
        unknown,
        data: vec![1, 2, 3],
    }
}

fn some_ref() -> MessageRef {
    MessageRef {
        id: [9; 16],
        by_sender: true,
    }
}

fn acks_for(c: &mut Core, packet: &Packet) -> usize {
    c.pending_outbox(NOW)
        .unwrap()
        .iter()
        .map(|b| Packet::decode(b).unwrap())
        .filter(|q| q.kind == Kind::Ack && q.payload[..16] == packet.id.0)
        .count()
}

fn seal_to_b(p: &mut Pair, body: &Body, mid: u8) -> Packet {
    let target = send::Target::Contact(p.b.fingerprint());
    seal_body(&mut p.a, &target, body, MessageId([mid; 16]), &mut p.rng)
        .remove(0)
        .0
}

#[test]
fn unknown_ignore_kind_is_acked_and_invisible() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let before = p.b.messages_with(&a_fp, NOW).unwrap().len();
    let pk = seal_to_b(&mut p, &ext(999, UnknownPolicy::Ignore), 0x31);
    let r = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::Ignored), "{r:?}");
    assert_eq!(acks_for(&mut p.b, &pk), 1);
    assert_eq!(p.b.messages_with(&a_fp, NOW).unwrap().len(), before);
    let logged =
        p.b.transparency_log(100)
            .unwrap()
            .into_iter()
            .filter(|(_, e)| matches!(e, TransparencyEvent::UnknownContent { kind: 999, .. }))
            .count();
    assert_eq!(logged, 1);
    // The same content again, in a new packet: a duplicate (still acked).
    let again = seal_to_b(&mut p, &ext(999, UnknownPolicy::Ignore), 0x31);
    let r = p.b.receive(&again.encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::Duplicate), "{r:?}");
    assert_eq!(acks_for(&mut p.b, &again), 1);
}

#[test]
fn unknown_show_update_kind_adds_placeholder_row() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let before = p.b.messages_with(&a_fp, NOW).unwrap().len();
    let pk = seal_to_b(&mut p, &ext(999, UnknownPolicy::ShowUpdate), 0x32);
    let r = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    match r {
        ReceiveOutcome::NeedsUpdate { from, .. } => assert_eq!(from, a_fp),
        other => panic!("NeedsUpdate expected, got {other:?}"),
    }
    let rows = p.b.messages_with(&a_fp, NOW).unwrap();
    assert_eq!(rows.len(), before + 1);
    let row = rows.last().unwrap();
    assert!(row.placeholder);
    assert_eq!(row.body, "");
    assert_eq!(row.direction, Direction::In);
    assert_eq!(row.wire_id, Some([0x32; 16]));
    assert_eq!(acks_for(&mut p.b, &pk), 1);
    // A resend of it is a duplicate, not a second placeholder.
    let again = seal_to_b(&mut p, &ext(999, UnknownPolicy::ShowUpdate), 0x32);
    let r = p.b.receive(&again.encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::DuplicateMessage), "{r:?}");
    assert_eq!(p.b.messages_with(&a_fp, NOW).unwrap().len(), before + 1);
}

#[test]
fn unknown_kind_from_blocked_contact_refused() {
    let mut p = pair();
    let a = p.b.resolve("alice").unwrap();
    p.b.block_contact(&a, NOW, &mut p.rng).unwrap();
    let pk = seal_to_b(&mut p, &ext(999, UnknownPolicy::ShowUpdate), 0x33);
    let r = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    assert_eq!(reason(r), "blocked contact");
    assert_eq!(acks_for(&mut p.b, &pk), 0);
}

#[test]
fn known_kind_malformed_is_quarantined() {
    let mut p = pair();
    // Sealing refuses a malformed known kind: forged with the session state.
    let secret = [0x34; 16];
    let pt = postcard::to_allocvec(&Envelope {
        sent_at: NOW,
        ack_secret: secret,
        message_id: secret,
        body: Body::Ext {
            kind: 3,
            unknown: UnknownPolicy::Ignore,
            data: vec![0xff],
        },
        frank: Some(crate::envelope::Frank::ZERO),
    })
    .unwrap();
    let pk = forge(&mut p.a, &pt, ack::packet_id_for(&secret), &mut p.rng);
    let r = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    assert_eq!(reason(r), "authenticated but malformed content");
}

#[test]
fn received_text_keeps_wire_id() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let b_fp = p.b.fingerprint();
    let pk =
        p.a.send_text(&b_fp, "hello", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    let sent = p.a.messages_with(&b_fp, NOW).unwrap().pop().unwrap();
    let got = p.b.messages_with(&a_fp, NOW).unwrap().pop().unwrap();
    assert_eq!(got.body, "hello");
    assert_eq!(got.wire_id, Some(sent.message_id.0));
    // Sent rows keep no wire id.
    assert_eq!(sent.wire_id, None);
}

#[test]
fn sync_ext_from_contact_quarantined() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let b_fp = p.b.fingerprint();
    let bodies = [
        ExtContent::SyncReply {
            to: a_fp,
            text: "faux".into(),
            reply_to: some_ref(),
        }
        .to_body(),
        ExtContent::SyncReaction {
            to: a_fp,
            target: some_ref(),
            emojis: vec!["👍".into()],
        }
        .to_body(),
    ];
    let before = p.a.messages_with(&b_fp, NOW).unwrap().len();
    for (i, body) in bodies.iter().enumerate() {
        let id = MessageId([0x40 + i as u8; 16]);
        let out = seal_body(&mut p.b, &send::Target::Contact(a_fp), body, id, &mut p.rng);
        let r =
            p.a.receive(&out[0].0.encode(), "t", NOW, &mut p.rng)
                .unwrap();
        assert_eq!(reason(r), NOT_MINE, "case {i}");
    }
    assert_eq!(p.a.messages_with(&b_fp, NOW).unwrap().len(), before);
    let reactions: i64 =
        p.a.store
            .conn()
            .query_row("SELECT count(*) FROM reactions", [], |r| r.get(0))
            .unwrap();
    assert_eq!(reactions, 0);
}

#[test]
fn contact_ext_from_my_device_refused() {
    let (_d, mut a, mut t, mut rng) = linked();
    let bodies = [
        ExtContent::Reply {
            text: "x".into(),
            reply_to: some_ref(),
        }
        .to_body(),
        ExtContent::Reaction {
            target: some_ref(),
            emojis: vec!["👍".into()],
        }
        .to_body(),
    ];
    for (i, body) in bodies.iter().enumerate() {
        let out = seal_body(
            &mut a,
            &send::Target::OwnDevices,
            body,
            MessageId([0x50 + i as u8; 16]),
            &mut rng,
        );
        let r = t.receive(&out[0].0.encode(), "t", NOW, &mut rng).unwrap();
        assert_eq!(reason(r), "unexpected content for this mailbox", "case {i}");
    }
}

#[test]
fn unknown_kind_from_unlisted_own_device_refused() {
    let (_d, mut a, mut t1, mut t2, mut rng) = linked_twice();
    let card = a.contact_card("").unwrap();
    let pkt = devices_packet(&mut a, &t1, card, 1, &mut rng);
    t1.receive(&pkt.encode(), "t", NOW, &mut rng).unwrap();
    let t1_id = t1.device.public().id();
    let body = ext(999, UnknownPolicy::Ignore);
    // Listed: accepted and set aside (this also opens the session).
    let out = seal_body(
        &mut t2,
        &send::Target::OwnDevices,
        &body,
        MessageId([0x61; 16]),
        &mut rng,
    );
    let p = &out.iter().find(|(_, d)| *d == t1_id).unwrap().0;
    let r = t1.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::Ignored), "{r:?}");
    // T1's reply: T2's session no longer awaits an Initial.
    let t2_id = t2.device.public().id();
    let back = seal_body(
        &mut t1,
        &send::Target::OwnDevices,
        &body,
        MessageId([0x63; 16]),
        &mut rng,
    );
    let p = &back.iter().find(|(_, d)| *d == t2_id).unwrap().0;
    let r = t2.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::Ignored), "{r:?}");
    // T2 leaves the list (session kept): refused.
    let root = a.root.as_ref().unwrap();
    let certs = a
        .devices
        .certs
        .iter()
        .filter(|c| c.device != t2.device.public())
        .cloned()
        .collect();
    let list = DeviceList::sign(root, a.devices.version + 1, certs).unwrap();
    t1.store.put_meta(META_DEVICE_LIST, &list).unwrap();
    let out = seal_body(
        &mut t2,
        &send::Target::OwnDevices,
        &body,
        MessageId([0x62; 16]),
        &mut rng,
    );
    let p = &out.iter().find(|(_, d)| *d == t1_id).unwrap().0;
    assert_eq!(
        reason(t1.receive(&p.encode(), "t", NOW, &mut rng).unwrap()),
        NOT_MINE
    );
}

// --- Lot 2, task 3: replies.

/// The whole row of the message with this body.
fn full_row(c: &Core, contact: &Fingerprint, body: &str) -> crate::store::MessageRow {
    c.messages_with(contact, NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.body == body)
        .unwrap()
}

/// The envelope of `p` as `to` would read it, without touching `to`.
fn peek_envelope(to: &Core, p: &Packet) -> Envelope {
    let row = best_session(to);
    let mut ratchet = de_state(&row.state).unwrap();
    let Wire::Normal { msg } = parse_wire(&p.payload).unwrap() else {
        panic!("Wire::Normal expected");
    };
    let pt = ratchet.decrypt(&msg, &row.ad, NOW).unwrap();
    crate::envelope::decode(&pt).unwrap()
}

fn deliver(to: &mut Core, p: &Packet, rng: &mut StdRng) -> ReceiveOutcome {
    to.receive(&p.encode(), "t", NOW, rng).unwrap()
}

/// `pair` plus Carol, a contact of Alice (and Alice of hers).
fn with_carol() -> (Pair, TempDir, Core) {
    let mut p = pair();
    let (dc, mut c) = party("c", 3);
    let mut rng = StdRng::seed_from_u64(0);
    p.a.add_contact(
        &c.contact_card("Carol").unwrap(),
        Some("carol"),
        NOW,
        &mut rng,
    )
    .unwrap();
    c.add_contact(
        &p.a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    (p, dc, c)
}

#[test]
fn reply_to_received_message() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let pk = p.a.send_text(&b, "18 h ?", NOW, &mut p.rng).unwrap();
    deliver(&mut p.b, &pk[0], &mut p.rng);
    let quoted = full_row(&p.b, &a, "18 h ?");
    let out =
        p.b.send_message(&a, "oui", Some(quoted.id), None, NOW, &mut p.rng)
            .unwrap();
    // The sender's row keeps the local id and the reference.
    let mine = full_row(&p.b, &a, "oui");
    let wire = quoted.wire_id.unwrap();
    assert_eq!(mine.reply_to, Some(quoted.message_id));
    assert_eq!(
        mine.reply_ref,
        Some(MessageRef {
            id: wire,
            by_sender: false
        })
    );
    assert!(matches!(
        deliver(&mut p.a, &out[0], &mut p.rng),
        ReceiveOutcome::Message { .. }
    ));
    let original = full_row(&p.a, &b, "18 h ?");
    let got = full_row(&p.a, &b, "oui");
    assert_eq!(got.reply_to, Some(original.message_id));
    assert_eq!(got.reply_ref, mine.reply_ref);
    assert!(got.wire_id.is_some());
    let quote =
        p.a.message_in(&b, got.reply_to.unwrap(), NOW)
            .unwrap()
            .unwrap();
    assert_eq!(quote.body, "18 h ?");
    // The rows survive a reopening.
    assert_eq!(
        p.a.messages_with(&b, NOW)
            .unwrap()
            .last()
            .unwrap()
            .reply_ref,
        got.reply_ref
    );
}

#[test]
fn reply_to_sent_message() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let pk = p.b.send_text(&a, "mine", NOW, &mut p.rng).unwrap();
    deliver(&mut p.a, &pk[0], &mut p.rng);
    let own = full_row(&p.b, &a, "mine");
    let out =
        p.b.send_message(&a, "re", Some(own.id), None, NOW, &mut p.rng)
            .unwrap();
    assert_eq!(
        full_row(&p.b, &a, "re").reply_ref,
        Some(MessageRef {
            id: own.message_id.0,
            by_sender: true
        })
    );
    deliver(&mut p.a, &out[0], &mut p.rng);
    let received = full_row(&p.a, &b, "mine");
    let got = full_row(&p.a, &b, "re");
    assert_eq!(got.reply_to, Some(received.message_id));
    assert_eq!(
        p.a.message_in(&b, got.reply_to.unwrap(), NOW)
            .unwrap()
            .unwrap()
            .body,
        "mine"
    );
}

#[test]
fn reply_without_original_resolves_later() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let original = p.b.send_text(&a, "orig", NOW, &mut p.rng).unwrap();
    let row = full_row(&p.b, &a, "orig");
    let reply =
        p.b.send_message(&a, "re", Some(row.id), None, NOW, &mut p.rng)
            .unwrap();
    // The reply first.
    deliver(&mut p.a, &reply[0], &mut p.rng);
    let id = full_row(&p.a, &b, "re").reply_to.unwrap();
    assert!(p.a.message_in(&b, id, NOW).unwrap().is_none());
    deliver(&mut p.a, &original[0], &mut p.rng);
    let found = p.a.message_in(&b, id, NOW).unwrap().unwrap();
    assert_eq!((found.body.as_str(), found.message_id), ("orig", id));
}

#[test]
fn deleted_original_reads_unavailable() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let original = p.b.send_text(&a, "orig", NOW, &mut p.rng).unwrap();
    deliver(&mut p.a, &original[0], &mut p.rng);
    let id = full_row(&p.a, &b, "orig");
    p.a.delete_message(id.id, NOW, &mut p.rng).unwrap();
    let row = full_row(&p.b, &a, "orig");
    let reply =
        p.b.send_message(&a, "re", Some(row.id), None, NOW, &mut p.rng)
            .unwrap();
    deliver(&mut p.a, &reply[0], &mut p.rng);
    let got = full_row(&p.a, &b, "re");
    assert_eq!(got.reply_to, Some(id.message_id));
    assert!(p.a.message_in(&b, id.message_id, NOW).unwrap().is_none());
    // A resend of the original does not bring it back.
    deliver(&mut p.a, &original[0], &mut p.rng);
    assert!(p.a.message_in(&b, id.message_id, NOW).unwrap().is_none());
    assert!(
        p.a.messages_with(&b, NOW)
            .unwrap()
            .iter()
            .all(|m| m.body != "orig")
    );
}

#[test]
fn reply_to_other_conversation_is_unavailable() {
    let (mut p, _dc, mut c) = with_carol();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let c_fp = c.fingerprint();
    let to_bob = full_row(&p.a, &b, "x");
    // Carol forges a quote of Alice's message to Bob.
    let forged = ExtContent::Reply {
        text: "snoop".into(),
        reply_to: MessageRef {
            id: to_bob.message_id.0,
            by_sender: false,
        },
    }
    .to_body();
    let out = seal_body(
        &mut c,
        &send::Target::Contact(a),
        &forged,
        MessageId([0x70; 16]),
        &mut p.rng,
    );
    assert!(matches!(
        deliver(&mut p.a, &out[0].0, &mut p.rng),
        ReceiveOutcome::Message { .. }
    ));
    let got = full_row(&p.a, &c_fp, "snoop");
    let resolved = got.reply_to.unwrap();
    assert_eq!(resolved, to_bob.message_id);
    assert!(p.a.message_in(&c_fp, resolved, NOW).unwrap().is_none());
    assert!(p.a.message_in(&b, resolved, NOW).unwrap().is_some());
}

#[test]
fn reply_refuses_bad_target() {
    let (mut p, _dc, c) = with_carol();
    let b = p.b.fingerprint();
    let c_fp = c.fingerprint();
    let b_row = full_row(&p.a, &b, "x").id;
    // A received row of this device without a wire identifier.
    p.a.store
        .insert_message(
            b,
            Direction::In,
            "bare",
            MessageStatus::Received,
            NOW,
            MessageId([0x71; 16]),
        )
        .unwrap();
    let bare = full_row(&p.a, &b, "bare").id;
    let outbox = p.a.pending_outbox(NOW).unwrap().len();
    let rows = p.a.messages_with(&b, NOW).unwrap().len();
    for (to, id) in [(b, -1), (b, 9_999), (c_fp, b_row), (b, bare)] {
        assert_eq!(
            p.a.send_message(&to, "nope", Some(id), None, NOW, &mut p.rng),
            Err(CoreError::MessageNotFound),
            "{id}"
        );
    }
    assert_eq!(p.a.messages_with(&b, NOW).unwrap().len(), rows);
    assert!(p.a.messages_with(&c_fp, NOW).unwrap().is_empty());
    assert_eq!(p.a.pending_outbox(NOW).unwrap().len(), outbox);
}

#[test]
fn retried_reply_keeps_its_ref() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let original = p.b.send_text(&a, "orig", NOW, &mut p.rng).unwrap();
    deliver(&mut p.a, &original[0], &mut p.rng);
    let orig = full_row(&p.a, &b, "orig");
    let sent =
        p.a.send_message(&b, "re", Some(orig.id), None, NOW, &mut p.rng)
            .unwrap();
    let before = full_row(&p.a, &b, "re");
    // The delivery fails, the original goes away, the reply is retried.
    let late = u64::from(sent[0].expires_at) + 1;
    p.a.expire_due(late).unwrap();
    assert_eq!(before.status, MessageStatus::Pending);
    assert_eq!(full_row(&p.a, &b, "re").status, MessageStatus::NotDelivered);
    p.a.delete_message(orig.id, late, &mut p.rng).unwrap();
    let again =
        p.a.retry_message(before.id, late, NetKind::Wifi, &mut p.rng)
            .unwrap();
    let after = full_row(&p.a, &b, "re");
    assert_eq!(
        (after.reply_to, after.reply_ref),
        (before.reply_to, before.reply_ref)
    );
    assert!(after.reply_ref.is_some());
    let r =
        p.b.receive(&again[0].encode(), "t", late, &mut p.rng)
            .unwrap();
    assert!(matches!(r, ReceiveOutcome::Message { .. }), "{r:?}");
    let got = full_row(&p.b, &a, "re");
    let theirs = full_row(&p.b, &a, "orig");
    assert_eq!(got.reply_to, Some(theirs.message_id));
    assert!(got.reply_ref.is_some());
}

#[test]
fn reply_body_never_contains_quoted_text() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let secret = "quoted-text-that-must-not-travel";
    let original = p.b.send_text(&a, secret, NOW, &mut p.rng).unwrap();
    deliver(&mut p.a, &original[0], &mut p.rng);
    let row = full_row(&p.a, &b, secret);
    let out =
        p.a.send_message(&b, "short", Some(row.id), None, NOW, &mut p.rng)
            .unwrap();
    let env = peek_envelope(&p.b, &out[0]);
    let Body::Ext { kind, data, .. } = &env.body else {
        panic!("Ext expected, got {:?}", env.body);
    };
    assert_eq!(*kind, crate::content::KIND_REPLY);
    let bytes = postcard::to_allocvec(&env).unwrap();
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    assert!(!find(&bytes, secret.as_bytes()));
    assert!(find(data, b"short"));
    // Without a quote the body is still a plain text.
    let plain =
        p.a.send_message(&b, "plain", None, None, NOW, &mut p.rng)
            .unwrap();
    assert!(matches!(peek_envelope(&p.b, &plain[0]).body, Body::Text(_)));
}

// --- Lot 2, task 4: reactions.

fn emo(list: &[&str]) -> Vec<String> {
    list.iter().map(|e| (*e).to_owned()).collect()
}

/// Chips as `(emoji, count)`: `mine` differs between the two sides.
fn counts(c: &Core, contact: &Fingerprint, message: MessageId) -> Vec<(String, u32)> {
    c.reaction_chips(contact, message)
        .unwrap()
        .into_iter()
        .map(|chip| (chip.emoji, chip.count))
        .collect()
}

fn reaction_rows(c: &Core) -> i64 {
    c.store
        .conn()
        .query_row("SELECT count(*) FROM reactions", [], |r| r.get(0))
        .unwrap()
}

fn added_of(o: ReceiveOutcome) -> Vec<String> {
    match o {
        ReceiveOutcome::Reaction { added, .. } => added,
        other => panic!("Reaction expected, got {other:?}"),
    }
}

/// Alice reacts on her message "x" to Bob; returns the packet for Bob.
fn react_x(p: &mut Pair, set: &[&str], now: u64) -> Packet {
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "x");
    let mut out = p.a.set_reactions(row, &emo(set), now, &mut p.rng).unwrap();
    assert_eq!(out.len(), 1, "one packet for Bob's only device");
    out.remove(0)
}

#[test]
fn reaction_add_remove_replace() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let on_a = message_id_of(&p.a, &b, "x");
    let on_b = message_id_of(&p.b, &a, "x");
    for (i, set) in [&["👍"][..], &["👍", "😂"], &[]].iter().enumerate() {
        let pk = react_x(&mut p, set, NOW + i as u64);
        deliver(&mut p.b, &pk, &mut p.rng);
        let mine = p.a.reaction_chips(&b, on_a).unwrap();
        assert!(mine.iter().all(|c| c.mine && c.count == 1));
        assert_eq!(counts(&p.b, &a, on_b), counts(&p.a, &b, on_a), "step {i}");
        assert_eq!(counts(&p.b, &a, on_b).len(), set.len());
    }
    assert!(counts(&p.a, &b, on_a).is_empty());
    assert!(counts(&p.b, &a, on_b).is_empty());
}

#[test]
fn reaction_out_of_order_and_duplicate_converge() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let on_b = message_id_of(&p.b, &a, "x");
    let p1 = react_x(&mut p, &["👍"], NOW);
    let p2 = react_x(&mut p, &["👍", "❤️"], NOW + 1);
    let p3 = react_x(&mut p, &["🎉"], NOW + 2);
    assert_eq!(added_of(deliver(&mut p.b, &p3, &mut p.rng)), emo(&["🎉"]));
    assert!(added_of(deliver(&mut p.b, &p2, &mut p.rng)).is_empty());
    assert!(added_of(deliver(&mut p.b, &p1, &mut p.rng)).is_empty());
    assert!(matches!(
        deliver(&mut p.b, &p1, &mut p.rng),
        ReceiveOutcome::Duplicate
    ));
    assert_eq!(counts(&p.b, &a, on_b), vec![("🎉".to_owned(), 1)]);
}

#[test]
fn reaction_clock_tie_breaks_on_message_id() {
    let body = |set: &[&str], p: &Pair| {
        ExtContent::Reaction {
            target: MessageRef {
                id: message_id_of(&p.a, &p.b.fingerprint(), "x").0,
                by_sender: true,
            },
            emojis: emo(set),
        }
        .to_body()
    };
    for reverse in [false, true] {
        // `pair` is seeded: each run gives the same fresh Bob.
        let mut p = pair();
        let a = p.a.fingerprint();
        let low = body(&["👍"], &p);
        let high = body(&["❤️"], &p);
        let low = seal_to_b(&mut p, &low, 0x10);
        let high = seal_to_b(&mut p, &high, 0x20);
        let order = if reverse {
            [&high, &low]
        } else {
            [&low, &high]
        };
        for pk in order {
            assert!(matches!(
                deliver(&mut p.b, pk, &mut p.rng),
                ReceiveOutcome::Reaction { .. }
            ));
        }
        let on_b = message_id_of(&p.b, &a, "x");
        assert_eq!(
            counts(&p.b, &a, on_b),
            vec![("❤️".to_owned(), 1)],
            "reverse: {reverse}"
        );
    }
}

#[test]
fn same_second_toggles_keep_their_order() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let on = react_x(&mut p, &["👍"], NOW);
    let off = react_x(&mut p, &[], NOW);
    let mine =
        p.a.store
            .reaction(message_id_of(&p.a, &b, "x"), ME_REACTOR)
            .unwrap()
            .unwrap();
    assert_eq!(mine.clock, NOW + 1);
    assert!(mine.emojis.is_empty());
    assert_eq!(peek_envelope(&p.b, &off).sent_at, NOW + 1);
    deliver(&mut p.b, &off, &mut p.rng);
    deliver(&mut p.b, &on, &mut p.rng);
    assert!(counts(&p.b, &a, message_id_of(&p.b, &a, "x")).is_empty());
}

#[test]
fn reaction_limits() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "x");
    let many: Vec<String> = "😀😁😂🤣😃😄😅😆😉😊😋😎😍😘🥰😗😙😚🙂🤗🤩"
        .chars()
        .map(String::from)
        .collect();
    assert_eq!(many.len(), 21);
    let outbox = p.a.pending_outbox(NOW).unwrap().len();
    let cases: [(i64, Vec<String>, CoreError); 3] = [
        (row, many, CoreError::TooManyEmoji),
        (row, emo(&["a"]), CoreError::InvalidEmoji),
        (-1, emo(&["👍"]), CoreError::MessageNotFound),
    ];
    for (id, set, err) in cases {
        assert_eq!(p.a.set_reactions(id, &set, NOW, &mut p.rng), Err(err));
    }
    p.a.block_contact(&b, NOW, &mut p.rng).unwrap();
    let outbox_blocked = p.a.pending_outbox(NOW).unwrap().len();
    assert_eq!(
        p.a.set_reactions(row, &emo(&["👍"]), NOW, &mut p.rng),
        Err(CoreError::ContactBlocked)
    );
    assert_eq!(reaction_rows(&p.a), 0);
    assert_eq!(outbox_blocked, outbox);
    assert_eq!(p.a.pending_outbox(NOW).unwrap().len(), outbox);
}

#[test]
fn reaction_from_blocked_contact_refused() {
    let mut p = pair();
    let a = p.a.fingerprint();
    p.b.block_contact(&a, NOW, &mut p.rng).unwrap();
    let pk = react_x(&mut p, &["👍"], NOW + 1);
    assert_eq!(
        reason(deliver(&mut p.b, &pk, &mut p.rng)),
        "blocked contact"
    );
    assert_eq!(reaction_rows(&p.b), 0);
    assert_eq!(acks_for(&mut p.b, &pk), 0);
}

#[test]
fn reaction_on_deleted_message_ignored() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let row = row_of(&p.b, &a, "x");
    p.b.delete_message(row, NOW, &mut p.rng).unwrap();
    let pk = react_x(&mut p, &["👍"], NOW);
    assert!(matches!(
        deliver(&mut p.b, &pk, &mut p.rng),
        ReceiveOutcome::Ignored
    ));
    assert_eq!(reaction_rows(&p.b), 0);
    assert_eq!(acks_for(&mut p.b, &pk), 1);
}

#[test]
fn reaction_before_its_message_shows_on_arrival() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let late = p.a.send_text(&b, "late", NOW, &mut p.rng).unwrap();
    let row = row_of(&p.a, &b, "late");
    let r =
        p.a.set_reactions(row, &emo(&["👀"]), NOW, &mut p.rng)
            .unwrap();
    assert_eq!(added_of(deliver(&mut p.b, &r[0], &mut p.rng)), emo(&["👀"]));
    assert!(!has_message(&p.b, &a, "late"));
    deliver(&mut p.b, &late[0], &mut p.rng);
    let on_b = message_id_of(&p.b, &a, "late");
    assert_eq!(counts(&p.b, &a, on_b), vec![("👀".to_owned(), 1)]);
}

#[test]
fn reaction_cannot_reach_another_conversation() {
    let (mut p, _dc, mut c) = with_carol();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let to_bob = full_row(&p.a, &b, "x");
    let forged = ExtContent::Reaction {
        target: MessageRef {
            id: to_bob.message_id.0,
            by_sender: false,
        },
        emojis: emo(&["💩"]),
    }
    .to_body();
    let out = seal_body(
        &mut c,
        &send::Target::Contact(a),
        &forged,
        MessageId([0x72; 16]),
        &mut p.rng,
    );
    assert!(matches!(
        deliver(&mut p.a, &out[0].0, &mut p.rng),
        ReceiveOutcome::Ignored
    ));
    assert!(
        p.a.reaction_chips(&b, to_bob.message_id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(reaction_rows(&p.a), 0);
}

/// Alice holds her reaction on "x" and Bob's on "y".
fn both_react(p: &mut Pair) {
    let a = p.a.fingerprint();
    react_x(p, &["👍"], NOW);
    let y = row_of(&p.b, &a, "y");
    let pk =
        p.b.set_reactions(y, &emo(&["❤️"]), NOW, &mut p.rng)
            .unwrap();
    deliver(&mut p.a, &pk[0], &mut p.rng);
    assert_eq!(reaction_rows(&p.a), 2);
}

#[test]
fn reactions_erased_with_message_contact_and_block() {
    // Deleting a message erases its reactions only.
    let mut p = pair();
    let b = p.b.fingerprint();
    both_react(&mut p);
    let x = message_id_of(&p.a, &b, "x");
    p.a.delete_message(row_of(&p.a, &b, "x"), NOW, &mut p.rng)
        .unwrap();
    assert!(p.a.store.reaction(x, ME_REACTOR).unwrap().is_none());
    assert_eq!(reaction_rows(&p.a), 1);
    // Removing the contact erases every row of the conversation.
    p.a.remove_contact(&b, NOW, &mut p.rng).unwrap();
    assert_eq!(reaction_rows(&p.a), 0);
    // Blocking does too, mine included.
    let mut p = pair();
    let b = p.b.fingerprint();
    both_react(&mut p);
    p.a.block_contact(&b, NOW, &mut p.rng).unwrap();
    assert_eq!(reaction_rows(&p.a), 0);

    // The same, received from my other device.
    for block in [false, true] {
        let (_d, mut a, mut t, mut rng) = linked();
        let (_db, bob) = party("bob", 5);
        let fp = a
            .add_contact(
                &bob.contact_card("Bob").unwrap(),
                Some("bob"),
                NOW,
                &mut rng,
            )
            .unwrap();
        deliver_all(&mut a, &mut t, &mut rng);
        t.store
            .insert_message(
                fp,
                Direction::Out,
                "m",
                MessageStatus::OnNetwork,
                NOW,
                MessageId([0x61; 16]),
            )
            .unwrap();
        let row = row_of(&t, &fp, "m");
        t.set_reactions(row, &emo(&["👍"]), NOW, &mut rng).unwrap();
        assert_eq!(reaction_rows(&t), 1);
        if block {
            a.block_contact(&fp, NOW + 5, &mut rng).unwrap();
        } else {
            a.remove_contact(&fp, NOW + 5, &mut rng).unwrap();
        }
        deliver_all(&mut a, &mut t, &mut rng);
        assert_eq!(reaction_rows(&t), 0, "block: {block}");
    }
}

/// What the chat list reads of a conversation: its rows, its last message
/// (with delivery) and the received rows (the unread count's input).
type ConversationView = (
    Vec<MessageRow>,
    Option<(MessageRow, Option<crate::store::DeliverySummary>)>,
    usize,
);

fn conversation_view(c: &mut Core, contact: &Fingerprint) -> ConversationView {
    let rows = c.messages_with(contact, NOW).unwrap();
    let last = c
        .messages_with_delivery(contact, NOW)
        .unwrap()
        .into_iter()
        .last();
    let received = rows.iter().filter(|m| m.direction == Direction::In).count();
    (rows, last, received)
}

#[test]
fn reaction_is_never_a_message() {
    let mut p = settled_pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    // Every receipt of the two messages back home first.
    deliver_all(&mut p.b, &mut p.a, &mut p.rng);
    deliver_all(&mut p.a, &mut p.b, &mut p.rng);
    let before_a = conversation_view(&mut p.a, &b);
    let before_b = conversation_view(&mut p.b, &a);
    let pk = react_x(&mut p, &["👍"], NOW);
    deliver(&mut p.b, &pk, &mut p.rng);
    let y = row_of(&p.b, &a, "y");
    let back =
        p.b.set_reactions(y, &emo(&["🎉"]), NOW, &mut p.rng)
            .unwrap();
    deliver(&mut p.a, &back[0], &mut p.rng);
    // The receipts go back too.
    deliver_all(&mut p.b, &mut p.a, &mut p.rng);
    deliver_all(&mut p.a, &mut p.b, &mut p.rng);
    assert_eq!(reaction_rows(&p.a), 2);
    assert_eq!(reaction_rows(&p.b), 2);
    assert_eq!(conversation_view(&mut p.a, &b), before_a);
    assert_eq!(conversation_view(&mut p.b, &a), before_b);
    assert_eq!(before_a.0.len(), 2);
    assert_eq!(before_a.2, 1);
}

#[test]
fn reaction_outcome_lists_added_only() {
    let mut p = pair();
    let steps: [(&[&str], &[&str]); 3] =
        [(&["👍"], &["👍"]), (&["👍", "❤️"], &["❤️"]), (&["❤️"], &[])];
    for (i, (set, added)) in steps.into_iter().enumerate() {
        let pk = react_x(&mut p, set, NOW + i as u64);
        assert_eq!(added_of(deliver(&mut p.b, &pk, &mut p.rng)), emo(added));
    }
}

#[test]
fn reaction_leaves_target_delivery_alone() {
    let mut p = settled_pair();
    let b = p.b.fingerprint();
    let x = message_id_of(&p.a, &b, "x");
    let row = row_of(&p.a, &b, "x");
    let status = status_of(&p.a, &b, "x");
    assert_eq!(status, MessageStatus::Received);
    let deliveries = deliveries_of(&p.a, x);
    let pk = react_x(&mut p, &["👍"], NOW);
    // The reaction packet has its own delivery, keyed on its own id.
    let tie = p.a.store.reaction(x, ME_REACTOR).unwrap().unwrap().tie;
    assert_eq!(deliveries_of(&p.a, MessageId(tie)), vec![(0, 0)]);
    assert_eq!(deliveries_of(&p.a, x), deliveries);
    // It expires undeposited: the target is not touched.
    let late = u64::from(pk.expires_at) + 1;
    p.a.expire_due(late).unwrap();
    assert_eq!(deliveries_of(&p.a, MessageId(tie)), vec![(0, 5)]);
    assert_eq!(status_of(&p.a, &b, "x"), status);
    assert_eq!(deliveries_of(&p.a, x), deliveries);
    assert!(p.a.take_failed_notices().is_empty());
    assert_eq!(
        p.a.retry_message(row, late, NetKind::Wifi, &mut p.rng),
        Err(CoreError::NothingToRetry)
    );
    assert_eq!(
        p.a.retry_all(&b, late, NetKind::Wifi, &mut p.rng),
        Ok(crate::core::RetryAllReport::default())
    );
    assert!(
        p.a.store
            .messages_with(b, NOW)
            .unwrap()
            .iter()
            .all(|m| m.message_id.0 != tie)
    );
}

#[test]
fn reaction_chips_keep_first_seen_order() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let pk = react_x(&mut p, &["👍"], NOW);
    deliver(&mut p.b, &pk, &mut p.rng);
    let x_on_b = row_of(&p.b, &a, "x");
    let back =
        p.b.set_reactions(x_on_b, &emo(&["❤️"]), NOW + 1, &mut p.rng)
            .unwrap();
    deliver(&mut p.a, &back[0], &mut p.rng);
    // Alice updates hers last: her chips stay first.
    let pk = react_x(&mut p, &["👍", "😂"], NOW + 2);
    deliver(&mut p.b, &pk, &mut p.rng);
    let order = |c: &Core, contact: &Fingerprint, body: &str| -> Vec<String> {
        c.reaction_chips(contact, message_id_of(c, contact, body))
            .unwrap()
            .into_iter()
            .map(|chip| chip.emoji)
            .collect()
    };
    assert_eq!(order(&p.a, &b, "x"), emo(&["👍", "😂", "❤️"]));
    assert_eq!(order(&p.b, &a, "x"), emo(&["👍", "😂", "❤️"]));
    // Alice drops 👍 and adds it back: it goes to the end of her list.
    let pk = react_x(&mut p, &["😂"], NOW + 3);
    deliver(&mut p.b, &pk, &mut p.rng);
    let pk = react_x(&mut p, &["😂", "👍"], NOW + 4);
    deliver(&mut p.b, &pk, &mut p.rng);
    assert_eq!(order(&p.b, &a, "x"), emo(&["😂", "👍", "❤️"]));
    let mine =
        p.a.reaction_chips(&b, message_id_of(&p.a, &b, "x"))
            .unwrap();
    assert_eq!(
        mine.iter().map(|c| c.mine).collect::<Vec<_>>(),
        [true, true, false]
    );
}

#[test]
fn reaction_sync_crossing_a_block_is_dropped() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    t.store
        .insert_message(
            fp,
            Direction::Out,
            "m",
            MessageStatus::OnNetwork,
            NOW,
            MessageId([0x62; 16]),
        )
        .unwrap();
    a.store
        .insert_message(
            fp,
            Direction::Out,
            "m",
            MessageStatus::OnNetwork,
            NOW,
            MessageId([0x62; 16]),
        )
        .unwrap();
    // T reacts; its copy is held back while A blocks Bob.
    let row = row_of(&t, &fp, "m");
    let pkts = t.set_reactions(row, &emo(&["👍"]), NOW, &mut rng).unwrap();
    a.block_contact(&fp, NOW + 1, &mut rng).unwrap();
    let mut seen = 0;
    for p in &pkts {
        match a.receive(&p.encode(), "t", NOW, &mut rng).unwrap() {
            ReceiveOutcome::NotForUs => {}
            o => {
                assert!(matches!(o, ReceiveOutcome::Duplicate), "{o:?}");
                assert_eq!(acks_for(&mut a, p), 1);
                seen += 1;
            }
        }
    }
    assert_eq!(seen, 1);
    assert_eq!(reaction_rows(&a), 0);
}

#[test]
fn reaction_sync_after_a_removal_does_not_resurrect() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    t.store
        .insert_message(
            fp,
            Direction::Out,
            "m",
            MessageStatus::OnNetwork,
            NOW,
            MessageId([0x63; 16]),
        )
        .unwrap();
    let row = row_of(&t, &fp, "m");
    // Sealed at NOW, held back while A removes Bob at NOW + 5.
    let early = t.set_reactions(row, &emo(&["👍"]), NOW, &mut rng).unwrap();
    a.remove_contact(&fp, NOW + 5, &mut rng).unwrap();
    for p in &early {
        let _ = a.receive(&p.encode(), "t", NOW + 9, &mut rng).unwrap();
    }
    assert_eq!(reaction_rows(&a), 0);
    // A copy sealed after the removal still applies (last writer wins).
    let late = t
        .set_reactions(row, &emo(&["🎉"]), NOW + 6, &mut rng)
        .unwrap();
    for p in &late {
        let _ = a.receive(&p.encode(), "t", NOW + 9, &mut rng).unwrap();
    }
    assert_eq!(reaction_rows(&a), 1);
}

#[test]
fn reaction_chips_same_order_on_both_phones() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    // Both react in the same second, each before seeing the other's.
    let from_a = react_x(&mut p, &["👍"], NOW);
    let x_on_b = row_of(&p.b, &a, "x");
    let from_b =
        p.b.set_reactions(x_on_b, &emo(&["❤️"]), NOW, &mut p.rng)
            .unwrap();
    deliver(&mut p.b, &from_a, &mut p.rng);
    deliver(&mut p.a, &from_b[0], &mut p.rng);
    let order = |c: &Core, contact: &Fingerprint| -> Vec<String> {
        c.reaction_chips(contact, message_id_of(c, contact, "x"))
            .unwrap()
            .into_iter()
            .map(|chip| chip.emoji)
            .collect()
    };
    assert_eq!(order(&p.a, &b).len(), 2);
    assert_eq!(order(&p.a, &b), order(&p.b, &a));
}

// --- Lot 2, task 5: reaction packets tracked and resent after expiry.

#[test]
fn expired_reaction_waits_for_a_manual_resend() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let target = message_id_of(&p.a, &b, "x");
    let first = react_x(&mut p, &["👍"], NOW);
    let last = react_x(&mut p, &["👍", "❤️"], NOW + 1);
    // Both packets expire undeposited: the full sync resends neither.
    let late = u64::from(last.expires_at) + 1;
    for now in [late, late + 1] {
        assert_eq!(
            p.a.resend_reactions(now, &mut p.rng).map(|r| r.resent),
            Ok(0)
        );
        assert!(p.a.pending_outbox(now).unwrap().is_empty());
    }
    // Only the last send is tracked, and it failed.
    assert!(gone(&p.a, first.id));
    assert_eq!(contact_tie(&p.a, b, target), Some(tie_of(&p.a, last.id)));
    assert_eq!(
        tie_states(&p.a, tie_of(&p.a, last.id), false),
        vec![MessageStatus::NotDelivered as i64]
    );
}

#[test]
fn expired_reaction_resent_to_my_other_devices_only() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, _fp, target, to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
    let late = u64::from(to_bob.expires_at.max(to_t.expires_at)) + 1;
    assert_eq!(a.resend_reactions(late, &mut rng).map(|r| r.resent), Ok(1));
    let queued = a.pending_outbox(late).unwrap();
    assert_eq!(queued.len(), 1, "for T only");
    // My row carries the new clock.
    let mine = a.store.reaction(target, ME_REACTOR).unwrap().unwrap();
    assert_eq!(mine.clock, late);
    for bytes in &queued {
        let _ = t.receive(bytes, "t", late, &mut rng).unwrap();
    }
    let on_t = t.store.reaction(target, ME_REACTOR).unwrap().unwrap();
    assert_eq!((on_t.clock, on_t.emojis), (late, emo(&["👍"])));
}

#[test]
fn deposited_reaction_not_resent() {
    let mut p = pair();
    let pk = react_x(&mut p, &["👍"], NOW);
    p.a.record_deposit(pk.id, NODE, NOW + 1).unwrap();
    let late = u64::from(pk.expires_at) + 1;
    assert_eq!(
        p.a.resend_reactions(late, &mut p.rng).map(|r| r.resent),
        Ok(0)
    );
}

#[test]
fn expired_reaction_without_my_row_is_dropped_not_resent() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let pk = react_x(&mut p, &["👍"], NOW);
    // The message goes (its reactions with it) before the packet expires.
    p.a.delete_message(row_of(&p.a, &b, "x"), NOW + 1, &mut p.rng)
        .unwrap();
    let late = u64::from(pk.expires_at) + 1;
    assert_eq!(
        p.a.resend_reactions(late, &mut p.rng).map(|r| r.resent),
        Ok(0)
    );
    assert!(p.a.pending_outbox(late).unwrap().is_empty());
    let left: i64 =
        p.a.store
            .conn()
            .query_row("SELECT count(*) FROM reaction_sends", [], |r| r.get(0))
            .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn removed_set_is_resent_as_empty() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, target, _, _) = react_linked(&mut a, &mut t, &mut rng);
    let row = row_of(&a, &fp, "m");
    let last = a.set_reactions(row, &[], NOW + 1, &mut rng).unwrap();
    let late = last.iter().map(|p| u64::from(p.expires_at)).max().unwrap() + 1;
    assert_eq!(a.resend_reactions(late, &mut rng).map(|r| r.resent), Ok(1));
    let queued = a.pending_outbox(late).unwrap();
    assert_eq!(queued.len(), 1);
    let _ = t.receive(&queued[0], "t", late, &mut rng).unwrap();
    assert!(t.reaction_chips(&fp, target).unwrap().is_empty());
    assert!(a.reaction_chips(&fp, target).unwrap().is_empty());
}

#[test]
fn pending_reaction_listed_as_reaction() {
    let mut p = pair();
    let b = p.b.fingerprint();
    deposit_rescue_keys(&mut p.a, NOW);
    react_x(&mut p, &["👍"], NOW);
    let pending = p.a.pending_packets(NOW + 1).unwrap();
    let reactions: Vec<_> = pending
        .sync
        .iter()
        .filter(|s| s.kind == PendingKind::Reaction)
        .collect();
    assert_eq!(reactions.len(), 1);
    assert_eq!(reactions[0].packets, 1);
    assert_eq!(reactions[0].contacts, vec![b]);
    assert!(
        pending
            .sync
            .iter()
            .all(|s| s.kind != PendingKind::CardUpdate)
    );
}

fn sends_where(c: &Core, clause: &str) -> i64 {
    c.store
        .conn()
        .query_row(
            &format!("SELECT count(*) FROM reaction_sends WHERE {clause}"),
            [],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn deleting_the_message_drops_its_reaction_sends() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let pk = react_x(&mut p, &["👍"], NOW);
    p.a.record_deposit(pk.id, NODE, NOW + 1).unwrap();
    assert_eq!(sends_where(&p.a, "1"), 1);
    p.a.delete_message(row_of(&p.a, &b, "x"), NOW + 2, &mut p.rng)
        .unwrap();
    assert_eq!(sends_where(&p.a, "1"), 0, "no link to the deleted message");
}

#[test]
fn rows_of_packets_that_left_the_queue_are_kept() {
    let mut p = pair();
    let pk = react_x(&mut p, &["👍"], NOW);
    p.a.store.outbox_remove(pk.id).unwrap();
    assert_eq!(
        p.a.resend_reactions(NOW + 1, &mut p.rng).map(|r| r.resent),
        Ok(0)
    );
    assert_eq!(packet_rows(&p.a, "reaction_sends", pk.id), 1);
    assert_eq!(packet_rows(&p.a, "deliveries", pk.id), 1);
}

#[test]
fn a_failing_group_does_not_block_the_others() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let (_dc, carol) = party("carol", 6);
    let mut fps = Vec::new();
    for (card, alias) in [
        (bob.contact_card("Bob").unwrap(), "bob"),
        (carol.contact_card("Carol").unwrap(), "carol"),
    ] {
        fps.push(a.add_contact(&card, Some(alias), NOW, &mut rng).unwrap());
    }
    deliver_all(&mut a, &mut t, &mut rng);
    // Bob's group is first, then Carol's.
    let mut sent = Vec::new();
    for (i, fp) in fps.iter().enumerate() {
        let id = MessageId([0x75 + i as u8; 16]);
        for c in [&mut a, &mut t] {
            c.store
                .insert_message(*fp, Direction::Out, "m", MessageStatus::OnNetwork, NOW, id)
                .unwrap();
        }
        let row = row_of(&a, fp, "m");
        sent.extend(a.set_reactions(row, &emo(&["👍"]), NOW, &mut rng).unwrap());
    }
    let late = sent.iter().map(|p| u64::from(p.expires_at)).max().unwrap() + 1;
    // Bob's stored contact row became unreadable: his group fails.
    a.store
        .conn()
        .execute(
            "UPDATE contacts SET verified = 'x' WHERE fp = ?1",
            [fps[0].0.as_slice()],
        )
        .unwrap();
    assert_eq!(
        a.resend_reactions(late, &mut rng),
        Ok(ReactionResend {
            resent: 1,
            failed: 1
        })
    );
    assert_eq!(
        sends_where(&a, "expired = 1 AND own = 1"),
        1,
        "Bob's stays flagged"
    );
    assert_eq!(a.pending_outbox(late).unwrap().len(), 1, "Carol's went");
}

#[test]
fn blocked_or_unknown_contact_audience_is_skipped() {
    for block in [true, false] {
        let (_d, mut a, mut t, mut rng) = linked();
        let (_db, fp, _, to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
        if block {
            a.block_contact(&fp, NOW + 1, &mut rng).unwrap();
        } else {
            a.store
                .conn()
                .execute("DELETE FROM contacts WHERE fp = ?1", [fp.0.as_slice()])
                .unwrap();
        }
        let late = u64::from(to_bob.expires_at.max(to_t.expires_at)) + 1;
        assert_eq!(
            a.resend_reactions(late, &mut rng).map(|r| r.resent),
            Ok(0),
            "block {block}"
        );
        // My copies are dropped, nothing new is sealed.
        assert_eq!(sends_where(&a, "own = 1"), 0, "block {block}");
        assert_eq!(sends_where(&a, "expired = 0"), 0, "block {block}");
    }
}

#[test]
fn reaction_lost_after_deposit_stays_not_delivered() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let target = message_id_of(&p.a, &b, "x");
    let pk = react_x(&mut p, &["👍"], NOW);
    p.a.record_deposit(pk.id, NODE, NOW + 1).unwrap();
    let expiry = u64::from(pk.expires_at);
    // The network confirms it gone: the full sync does not resend it.
    assert_eq!(p.a.confirm_expired(pk.id, expiry + 1), Ok(true));
    assert_eq!(
        p.a.resend_reactions(expiry + 2, &mut p.rng)
            .map(|r| r.resent),
        Ok(0)
    );
    assert!(p.a.pending_outbox(expiry + 2).unwrap().is_empty());
    let tie = contact_tie(&p.a, b, target).expect("still tracked");
    assert_eq!(
        tie_states(&p.a, tie, false),
        vec![MessageStatus::NotDelivered as i64]
    );
}

#[test]
fn removing_a_contact_drops_its_reaction_sends() {
    let mut p = pair();
    let b = p.b.fingerprint();
    react_x(&mut p, &["👍"], NOW);
    p.a.remove_contact(&b, NOW + 1, &mut p.rng).unwrap();
    let left: i64 =
        p.a.store
            .conn()
            .query_row("SELECT count(*) FROM reaction_sends", [], |r| r.get(0))
            .unwrap();
    assert_eq!(left, 0);
}

// --- Final review: a repeat of a visible message is told apart.

#[test]
fn repeat_of_a_stored_message_is_a_visible_duplicate() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let b = p.b.fingerprint();
    let m =
        p.a.send_text(&b, "seen", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    assert!(matches!(
        deliver(&mut p.b, &m, &mut p.rng),
        ReceiveOutcome::Message { .. }
    ));
    // The same packet again (another node serves it): already seen.
    let r = deliver(&mut p.b, &m, &mut p.rng);
    assert!(matches!(r, ReceiveOutcome::DuplicateMessage), "{r:?}");
    // The same message in a new packet (a resend).
    let mid =
        p.a.messages_with(&b, NOW)
            .unwrap()
            .last()
            .unwrap()
            .message_id;
    let again = seal_body(
        &mut p.a,
        &send::Target::Contact(b),
        &Body::Text("seen".into()),
        mid,
        &mut p.rng,
    )
    .remove(0)
    .0;
    let r = deliver(&mut p.b, &again, &mut p.rng);
    assert!(matches!(r, ReceiveOutcome::DuplicateMessage), "{r:?}");
    // An update placeholder received again is visible too.
    let pk = seal_to_b(&mut p, &ext(999, UnknownPolicy::ShowUpdate), 0x41);
    assert!(matches!(
        deliver(&mut p.b, &pk, &mut p.rng),
        ReceiveOutcome::NeedsUpdate { .. }
    ));
    let r = deliver(&mut p.b, &pk, &mut p.rng);
    assert!(matches!(r, ReceiveOutcome::DuplicateMessage), "{r:?}");
    let pk2 = seal_to_b(&mut p, &ext(999, UnknownPolicy::ShowUpdate), 0x41);
    let r = deliver(&mut p.b, &pk2, &mut p.rng);
    assert!(matches!(r, ReceiveOutcome::DuplicateMessage), "{r:?}");

    // Deleted here since: nothing of it shows, a plain duplicate.
    let row = row_of(&p.b, &a, "seen");
    p.b.delete_message(row, NOW, &mut p.rng).unwrap();
    for pk in [&m, &again] {
        let r = deliver(&mut p.b, pk, &mut p.rng);
        assert!(matches!(r, ReceiveOutcome::Duplicate), "{r:?}");
    }
    // A reaction received twice, an ignored kind, an ack: plain duplicates.
    let rx = react_x(&mut p, &["👍"], NOW);
    deliver(&mut p.b, &rx, &mut p.rng);
    let r = deliver(&mut p.b, &rx, &mut p.rng);
    assert!(matches!(r, ReceiveOutcome::Duplicate), "{r:?}");
    let ig = seal_to_b(&mut p, &ext(999, UnknownPolicy::Ignore), 0x42);
    deliver(&mut p.b, &ig, &mut p.rng);
    let r = deliver(&mut p.b, &ig, &mut p.rng);
    assert!(matches!(r, ReceiveOutcome::Duplicate), "{r:?}");
    let n =
        p.a.send_text(&b, "acked", NOW, &mut p.rng)
            .unwrap()
            .remove(0);
    let ReceiveOutcome::Message { ack, .. } = deliver(&mut p.b, &n, &mut p.rng) else {
        panic!("message expected");
    };
    deliver(&mut p.a, &ack, &mut p.rng);
    let r = deliver(&mut p.a, &ack, &mut p.rng);
    assert!(matches!(r, ReceiveOutcome::Duplicate), "{r:?}");
}

// --- Final review: a policy this version does not know.

/// The plaintext of an `Ext` of unknown kind whose policy byte is `policy`,
/// found as the one byte that differs between the two known policies.
/// The byte under a later policy is kept as received (`Later`), so the frank
/// `from` made over it verifies.
fn ext_with_policy_byte(from: &Core, to: &Core, secret: [u8; 16], policy: u8) -> Vec<u8> {
    let pt = |unknown| {
        let body = ext(999, unknown);
        postcard::to_allocvec(&Envelope {
            sent_at: NOW,
            ack_secret: secret,
            message_id: secret,
            frank: Some(frank_by(from, to, secret, NOW, &body)),
            body,
        })
        .unwrap()
    };
    let (ignore, show) = (pt(UnknownPolicy::Ignore), pt(UnknownPolicy::ShowUpdate));
    let later = pt(UnknownPolicy::Later(policy));
    let diff: Vec<usize> = (0..ignore.len())
        .filter(|&i| ignore[i] != show[i])
        .collect();
    // The policy byte, then the frank's signature.
    assert_eq!(
        (ignore[diff[0]], show[diff[0]], later[diff[0]]),
        (0, 1, policy)
    );
    let decoded = crate::envelope::decode(&later).unwrap();
    assert_eq!(postcard::to_allocvec(&decoded).unwrap(), later);
    later
}

#[test]
fn future_policy_shows_an_update_placeholder() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let secret = [0x51; 16];
    let pt = ext_with_policy_byte(&p.a, &p.b, secret, 7);
    let pk = forge(&mut p.a, &pt, ack::packet_id_for(&secret), &mut p.rng);
    let before = p.b.messages_with(&a_fp, NOW).unwrap().len();
    let r = p.b.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(matches!(r, ReceiveOutcome::NeedsUpdate { .. }), "{r:?}");
    assert_eq!(acks_for(&mut p.b, &pk), 1);
    let rows = p.b.messages_with(&a_fp, NOW).unwrap();
    assert_eq!(rows.len(), before + 1);
    assert!(rows.last().unwrap().placeholder);
}

// --- Final review: one emoji, one spelling (U+FE0F).

#[test]
fn heart_with_or_without_fe0f_is_one_emoji_on_send() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "x");
    let on_a = message_id_of(&p.a, &b, "x");
    // Both spellings in one set: a duplicate.
    assert_eq!(
        p.a.set_reactions(row, &emo(&["❤", "❤\u{FE0F}"]), NOW, &mut p.rng),
        Err(CoreError::InvalidEmoji)
    );
    // The bare heart is stored and sent fully qualified.
    let sent =
        p.a.set_reactions(row, &emo(&["❤"]), NOW, &mut p.rng)
            .unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(counts(&p.a, &b, on_a), vec![("❤\u{FE0F}".to_owned(), 1)]);
    let Body::Ext { kind, data, .. } = peek_envelope(&p.b, &sent[0]).body else {
        panic!("Ext expected");
    };
    let Some(ExtContent::Reaction { emojis, .. }) = ExtContent::decode(kind, &data).unwrap() else {
        panic!("Reaction expected");
    };
    assert_eq!(emojis, emo(&["❤\u{FE0F}"]));
    // The other spelling is the same set: nothing to send.
    assert!(
        p.a.set_reactions(row, &emo(&["❤\u{FE0F}"]), NOW + 1, &mut p.rng)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn heart_with_or_without_fe0f_is_one_emoji_on_receive() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let on_a = message_id_of(&p.a, &b, "x");
    let on_b = message_id_of(&p.b, &a, "x");
    let target = MessageRef {
        id: on_a.0,
        by_sender: true,
    };
    // A peer that sends the bare heart: stored in the canonical spelling.
    let bare = ExtContent::Reaction {
        target,
        emojis: emo(&["❤"]),
    }
    .to_body();
    let pk = seal_to_b(&mut p, &bare, 0x61);
    let added = added_of(deliver(&mut p.b, &pk, &mut p.rng));
    assert_eq!(added, emo(&["❤\u{FE0F}"]));
    assert_eq!(counts(&p.b, &a, on_b), vec![("❤\u{FE0F}".to_owned(), 1)]);
    // Bob's own fully-qualified heart counts with it, as one chip.
    let row = row_of(&p.b, &a, "x");
    p.b.set_reactions(row, &emo(&["❤\u{FE0F}"]), NOW, &mut p.rng)
        .unwrap();
    assert_eq!(counts(&p.b, &a, on_b), vec![("❤\u{FE0F}".to_owned(), 2)]);
    // Both spellings in one received set: a duplicate, refused (sealing
    // refuses it too: forged with the session state).
    let secret = [0x62; 16];
    let body = Body::Ext {
        kind: crate::content::KIND_REACTION,
        unknown: UnknownPolicy::Ignore,
        data: postcard::to_allocvec(&(target, emo(&["❤", "❤\u{FE0F}"]))).unwrap(),
    };
    let pt = postcard::to_allocvec(&Envelope {
        sent_at: NOW,
        ack_secret: secret,
        message_id: secret,
        frank: Some(frank_by(&p.a, &p.b, secret, NOW, &body)),
        body,
    })
    .unwrap();
    let pk = forge(&mut p.a, &pt, ack::packet_id_for(&secret), &mut p.rng);
    let r = deliver(&mut p.b, &pk, &mut p.rng);
    assert!(matches!(r, ReceiveOutcome::Quarantined { .. }), "{r:?}");
}

// --- Final review: no reaction leftovers.

/// Rows of `table` about the packet `id` (`deliveries`, `outbox`).
fn packet_rows(c: &Core, table: &str, id: PacketId) -> i64 {
    c.store
        .conn()
        .query_row(
            &format!("SELECT count(*) FROM {table} WHERE packet_id = ?1"),
            [id.0.as_slice()],
            |r| r.get(0),
        )
        .unwrap()
}

/// Neither queued, nor tracked, nor kept as a delivery.
fn gone(c: &Core, id: PacketId) -> bool {
    packet_rows(c, "outbox", id) == 0
        && packet_rows(c, "deliveries", id) == 0
        && packet_rows(c, "reaction_sends", id) == 0
}

#[test]
fn blocking_drops_queued_reaction_packets() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let pk = react_x(&mut p, &["👍"], NOW);
    assert!(!gone(&p.a, pk.id));
    p.a.block_contact(&b, NOW + 1, &mut p.rng).unwrap();
    assert!(gone(&p.a, pk.id));
}

#[test]
fn block_from_my_other_device_drops_queued_reaction_packets() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    t.store
        .insert_message(
            fp,
            Direction::Out,
            "m",
            MessageStatus::OnNetwork,
            NOW,
            MessageId([0x81; 16]),
        )
        .unwrap();
    let row = row_of(&t, &fp, "m");
    let sent = t.set_reactions(row, &emo(&["👍"]), NOW, &mut rng).unwrap();
    // Only what T sends to Bob, kept apart from the sync for A.
    let to_bob: Vec<PacketId> = sent
        .iter()
        .map(|p| p.id)
        .filter(|id| {
            t.store
                .conn()
                .query_row(
                    "SELECT own = 0 FROM reaction_sends WHERE packet_id = ?1",
                    [id.0.as_slice()],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
        })
        .collect();
    assert_eq!(to_bob.len(), 1);
    a.block_contact(&fp, NOW + 5, &mut rng).unwrap();
    // A's block reaches T: only the block sync, not T's packets back to A.
    let block: Vec<Vec<u8>> = a.pending_outbox(NOW + 5).unwrap();
    for bytes in &block {
        let _ = t.receive(bytes, "t", NOW + 5, &mut rng);
    }
    assert!(t.store.block_state(fp).unwrap().blocked);
    assert!(gone(&t, to_bob[0]));
}

#[test]
fn deleting_the_message_drops_its_queued_reaction_packets() {
    let mut p = pair();
    let b = p.b.fingerprint();
    deposit_rescue_keys(&mut p.a, NOW);
    let pk = react_x(&mut p, &["👍"], NOW);
    p.a.delete_message(row_of(&p.a, &b, "x"), NOW + 1, &mut p.rng)
        .unwrap();
    assert!(gone(&p.a, pk.id));
    assert!(
        p.a.pending_packets(NOW + 1)
            .unwrap()
            .sync
            .iter()
            .all(|s| s.kind != PendingKind::CardUpdate && s.kind != PendingKind::Reaction)
    );
}

#[test]
fn pruned_reaction_rows_take_their_deliveries() {
    // A copy for my device that expired undeposited and was resent: the old
    // packet's delivery goes with its row.
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, _, _, to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
    let late = u64::from(to_bob.expires_at.max(to_t.expires_at)) + 1;
    assert_eq!(a.resend_reactions(late, &mut rng).unwrap().resent, 1);
    assert!(gone(&a, to_t.id));
    // The send to Bob is kept: it waits for the manual resend.
    assert_eq!(packet_rows(&a, "deliveries", to_bob.id), 1);
    assert_eq!(packet_rows(&a, "reaction_sends", to_bob.id), 1);
}

#[test]
fn removing_a_contact_drops_acks_of_its_reactions_and_ignored_content() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let rx = react_x(&mut p, &["👍"], NOW);
    deliver(&mut p.b, &rx, &mut p.rng);
    let ig = seal_to_b(&mut p, &ext(999, UnknownPolicy::Ignore), 0x71);
    assert!(matches!(
        deliver(&mut p.b, &ig, &mut p.rng),
        ReceiveOutcome::Ignored
    ));
    assert_eq!(acks_for(&mut p.b, &rx), 1);
    assert_eq!(acks_for(&mut p.b, &ig), 1);
    p.b.remove_contact(&a, NOW + 1, &mut p.rng).unwrap();
    assert_eq!(acks_for(&mut p.b, &rx), 0);
    assert_eq!(acks_for(&mut p.b, &ig), 0);
}

/// A reaction row on `target`, first seen at `first_seen`.
fn put_reaction(c: &Core, contact: Fingerprint, target: MessageId, first_seen: u64) {
    c.store
        .put_reaction_if_newer(&ReactionRow {
            message_id: target,
            reactor: contact.0,
            contact_fp: contact,
            emojis: emo(&["👍"]),
            clock: first_seen,
            tie: [1; 16],
            first_seen,
            first_tie: [1; 16],
        })
        .unwrap();
}

#[test]
fn orphan_reactions_are_purged_once_their_target_cannot_come() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let stored = message_id_of(&p.a, &b, "x");
    let late = NOW + MAX_AGE_SECS + 10;
    put_reaction(&p.a, b, MessageId([0x91; 16]), NOW); // orphan, too old
    put_reaction(&p.a, b, MessageId([0x92; 16]), late - 5); // orphan, young
    put_reaction(&p.a, b, stored, NOW); // old, on a stored message
    p.a.resend_reactions(late, &mut p.rng).unwrap();
    let left = |id: MessageId| p.a.store.reaction(id, b.0).unwrap().is_some();
    assert!(!left(MessageId([0x91; 16])));
    assert!(left(MessageId([0x92; 16])));
    assert!(left(stored));
}

// --- Lot 2 bis, task 1: the tracking of the current reaction send.

/// Alice reacts on Bob's message "y"; returns the packet for Bob.
fn react_y(p: &mut Pair, set: &[&str], now: u64) -> Packet {
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "y");
    let mut out = p.a.set_reactions(row, &emo(set), now, &mut p.rng).unwrap();
    assert_eq!(out.len(), 1, "one packet for Bob's only device");
    out.remove(0)
}

fn contact_tie(c: &Core, contact: Fingerprint, target: MessageId) -> Option<MessageId> {
    reactions::current_contact_tie(&c.store, contact, target).unwrap()
}

/// The states of the `own` deliveries keyed on `tie`.
fn tie_states(c: &Core, tie: MessageId, own: bool) -> Vec<i64> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT status FROM deliveries WHERE message_id = ?1 AND own = ?2")
        .unwrap();
    stmt.query_map(rusqlite::params![tie.0.as_slice(), own], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// The delivery tie of `packet`.
fn tie_of(c: &Core, packet: PacketId) -> MessageId {
    let tie: Vec<u8> = c
        .store
        .conn()
        .query_row(
            "SELECT message_id FROM deliveries WHERE packet_id = ?1",
            [packet.0.as_slice()],
            |r| r.get(0),
        )
        .unwrap();
    MessageId(tie.try_into().unwrap())
}

/// The ack `c` queued for `packet`.
fn ack_bytes(c: &mut Core, packet: &Packet, now: u64) -> Vec<u8> {
    c.pending_outbox(now)
        .unwrap()
        .into_iter()
        .find(|b| {
            let q = Packet::decode(b).unwrap();
            q.kind == Kind::Ack && q.payload[..16] == packet.id.0
        })
        .expect("an ack")
}

/// Leaves `c` with no session with `contact`'s devices and no key packet
/// to open one: a send to the contact seals nothing.
fn no_session_with(c: &Core, contact: Fingerprint) {
    let stored = c.store.get_contact(contact).unwrap().unwrap();
    let mut card = ContactCard::decode(&stored.card).unwrap();
    card.bundles.clear();
    let conn = c.store.conn();
    conn.execute(
        "UPDATE contacts SET card = ?2 WHERE fp = ?1",
        rusqlite::params![contact.0.as_slice(), card.encode()],
    )
    .unwrap();
    conn.execute(
        "DELETE FROM sessions WHERE contact_fp = ?1",
        [contact.0.as_slice()],
    )
    .unwrap();
    conn.execute(
        "DELETE FROM contact_bundles WHERE contact_fp = ?1",
        [contact.0.as_slice()],
    )
    .unwrap();
}

/// A linked to T, with Bob as a contact and an outgoing message "m" to
/// him on both; A reacts on it: `(Bob, target, Bob's packet, T's packet)`.
fn react_linked(
    a: &mut Core,
    t: &mut Core,
    rng: &mut StdRng,
) -> (TempDir, Fingerprint, MessageId, Packet, Packet) {
    let (db, bob) = party("bob", 5);
    let fp = a
        .add_contact(&bob.contact_card("Bob").unwrap(), Some("bob"), NOW, rng)
        .unwrap();
    deliver_all(a, t, rng);
    let target = MessageId([0x73; 16]);
    for c in [&mut *a, &mut *t] {
        c.store
            .insert_message(
                fp,
                Direction::Out,
                "m",
                MessageStatus::OnNetwork,
                NOW,
                target,
            )
            .unwrap();
    }
    let row = row_of(a, &fp, "m");
    let sent = a.set_reactions(row, &emo(&["👍"]), NOW, rng).unwrap();
    assert_eq!(sent.len(), 2, "one for Bob, one for T");
    let own = |p: &Packet| {
        a.store
            .conn()
            .query_row(
                "SELECT own FROM reaction_sends WHERE packet_id = ?1",
                [p.id.0.as_slice()],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
    };
    let (mine, theirs): (Vec<Packet>, Vec<Packet>) = sent.into_iter().partition(own);
    drop(bob);
    (db, fp, target, theirs[0].clone(), mine[0].clone())
}

#[test]
fn reaction_send_tracking_survives_leaving_the_queue() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let target = message_id_of(&p.a, &b, "y");
    let pk = react_y(&mut p, &["👍"], NOW);
    p.a.record_deposit(pk.id, NODE, NOW + 1).unwrap();
    // It leaves the send queue (purged past the ack grace, say).
    p.a.store.outbox_remove(pk.id).unwrap();
    p.a.resend_reactions(NOW + 2, &mut p.rng).unwrap();
    deliver(&mut p.b, &pk, &mut p.rng);
    let ack = ack_bytes(&mut p.b, &pk, NOW);
    p.a.receive(&ack, "t", NOW + 3, &mut p.rng).unwrap();
    let tie = contact_tie(&p.a, b, target).expect("tracked");
    assert_eq!(
        tie_states(&p.a, tie, false),
        vec![MessageStatus::Received as i64]
    );
    assert_eq!(packet_rows(&p.a, "reaction_sends", pk.id), 1);
}

#[test]
fn own_copy_ack_does_not_make_the_reaction_received() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, target, _to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
    let _ = t.receive(&to_t.encode(), "t", NOW, &mut rng).unwrap();
    let ack = ack_bytes(&mut t, &to_t, NOW);
    a.receive(&ack, "t", NOW + 1, &mut rng).unwrap();
    let tie = contact_tie(&a, fp, target).expect("tracked");
    assert_eq!(
        tie_states(&a, tie, true),
        vec![MessageStatus::Received as i64]
    );
    assert_eq!(
        tie_states(&a, tie, false),
        vec![MessageStatus::Pending as i64]
    );
}

#[test]
fn new_reaction_send_replaces_the_previous_tracking() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let target = message_id_of(&p.a, &b, "x");
    let first = react_x(&mut p, &["👍"], NOW);
    let second = react_x(&mut p, &["👍", "❤️"], NOW + 1);
    assert_eq!(packet_rows(&p.a, "deliveries", first.id), 0);
    assert_eq!(superseded(&p.a, first.id), Some(true), "kept, untracked");
    assert_eq!(packet_rows(&p.a, "outbox", first.id), 1, "it still leaves");
    assert_eq!(superseded(&p.a, second.id), Some(false));
    assert_eq!(packet_rows(&p.a, "deliveries", second.id), 1);
    assert_eq!(packet_rows(&p.a, "reaction_sends", second.id), 1);
    assert_eq!(contact_tie(&p.a, b, target), Some(tie_of(&p.a, second.id)));
}

#[test]
fn reaction_set_without_contact_session_forgets_the_older_send() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let target = message_id_of(&p.a, &b, "x");
    react_x(&mut p, &["👍"], NOW);
    assert!(contact_tie(&p.a, b, target).is_some());
    no_session_with(&p.a, b);
    let row = row_of(&p.a, &b, "x");
    let sent =
        p.a.set_reactions(row, &emo(&["❤️"]), NOW + 1, &mut p.rng)
            .unwrap();
    assert!(sent.is_empty(), "no device of Bob to seal for");
    assert_eq!(contact_tie(&p.a, b, target), None);
}

#[test]
fn expired_contact_reaction_stays_not_delivered_after_full_sync() {
    let mut p = pair();
    let b = p.b.fingerprint();
    // On Bob's message: no message packet of its own to change with it.
    let target = message_id_of(&p.a, &b, "y");
    let row = row_of(&p.a, &b, "y");
    let pk = react_y(&mut p, &["👍"], NOW);
    let late = u64::from(pk.expires_at) + 1;
    p.a.take_delivery_changes();
    p.a.expire_due(late).unwrap();
    assert!(
        p.a.take_delivery_changes().contains(&(b, row)),
        "the expiry refreshes the target"
    );
    assert_eq!(
        p.a.resend_reactions(late, &mut p.rng).map(|r| r.resent),
        Ok(0)
    );
    assert!(p.a.pending_outbox(late).unwrap().is_empty());
    let tie = contact_tie(&p.a, b, target).expect("still tracked");
    assert_eq!(tie, tie_of(&p.a, pk.id));
    assert_eq!(
        tie_states(&p.a, tie, false),
        vec![MessageStatus::NotDelivered as i64]
    );
    assert_eq!(packet_rows(&p.a, "reaction_sends", pk.id), 1);
}

#[test]
fn expired_own_copy_is_still_resent() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, target, to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
    let before = contact_tie(&a, fp, target).expect("tracked");
    let late = u64::from(to_bob.expires_at.max(to_t.expires_at)) + 1;
    a.expire_due(late).unwrap();
    assert_eq!(a.resend_reactions(late, &mut rng).map(|r| r.resent), Ok(1));
    // Only the copy for T is resealed.
    let queued = a.pending_outbox(late).unwrap();
    assert_eq!(queued.len(), 1);
    let resent = Packet::decode(&queued[0]).unwrap();
    let own: bool = a
        .store
        .conn()
        .query_row(
            "SELECT own FROM reaction_sends WHERE packet_id = ?1",
            [resent.id.0.as_slice()],
            |r| r.get(0),
        )
        .unwrap();
    assert!(own);
    assert_eq!(contact_tie(&a, fp, target), Some(before));
    assert_eq!(
        tie_states(&a, before, false),
        vec![MessageStatus::NotDelivered as i64]
    );
    assert_eq!(packet_rows(&a, "reaction_sends", to_t.id), 0, "resent");
}

#[test]
fn reaction_delivery_change_names_the_target_row() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let pk = react_y(&mut p, &["👍"], NOW);
    p.a.take_delivery_changes();
    p.a.record_deposit(pk.id, NODE, NOW + 1).unwrap();
    assert!(
        p.a.take_delivery_changes()
            .contains(&(b, row_of(&p.a, &b, "y")))
    );
}

/// `reaction_sends.superseded` of `packet`, `None` without a row.
fn superseded(c: &Core, packet: PacketId) -> Option<bool> {
    c.store
        .conn()
        .query_row(
            "SELECT superseded FROM reaction_sends WHERE packet_id = ?1",
            [packet.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
}

#[test]
fn superseded_queued_reaction_still_counts_as_reaction() {
    let mut p = pair();
    let b = p.b.fingerprint();
    // Offline: both sets stay queued.
    react_x(&mut p, &["👍"], NOW);
    react_x(&mut p, &["👍", "❤️"], NOW + 1);
    let pending = p.a.pending_packets(NOW + 2).unwrap();
    let reaction: Vec<_> = pending
        .sync
        .iter()
        .filter(|s| s.kind == PendingKind::Reaction)
        .collect();
    assert_eq!(reaction.len(), 1);
    assert_eq!(
        (reaction[0].packets, reaction[0].contacts.clone()),
        (2, vec![b])
    );
    assert!(
        pending
            .sync
            .iter()
            .all(|s| s.kind != PendingKind::DeviceSync),
        "{pending:?}"
    );
}

#[test]
fn superseded_rows_go_once_the_packet_leaves() {
    let mut p = pair();
    let first = react_x(&mut p, &["👍"], NOW);
    // Sent just before the first expires (expiries are coarse).
    let later = u64::from(first.expires_at) - 10;
    let second = react_x(&mut p, &["👍", "❤️"], later);
    assert_eq!(superseded(&p.a, first.id), Some(true));
    // The first packet expires and leaves the queue; the second is still
    // queued.
    let late = u64::from(first.expires_at) + 1;
    assert!(u64::from(second.expires_at) >= late);
    p.a.resend_reactions(late, &mut p.rng).unwrap();
    assert!(gone(&p.a, first.id));
    assert_eq!(sends_where(&p.a, "superseded = 1"), 0);
    assert_eq!(superseded(&p.a, second.id), Some(false));
}

#[test]
fn acked_superseded_reaction_leaves_the_queue() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let target = message_id_of(&p.a, &b, "x");
    let first = react_x(&mut p, &["👍"], NOW);
    let second = react_x(&mut p, &["👍", "❤️"], NOW + 1);
    p.a.record_deposit(first.id, NODE, NOW + 2).unwrap();
    deliver(&mut p.b, &first, &mut p.rng);
    let ack = ack_bytes(&mut p.b, &first, NOW);
    p.a.receive(&ack, "t", NOW + 3, &mut p.rng).unwrap();
    assert_eq!(packet_rows(&p.a, "outbox", first.id), 0, "left the queue");
    assert_eq!(superseded(&p.a, first.id), None);
    let pending = p.a.pending_packets(NOW + 3).unwrap();
    let reaction: Vec<_> = pending
        .sync
        .iter()
        .filter(|s| s.kind == PendingKind::Reaction)
        .collect();
    assert_eq!(reaction.len(), 1);
    assert_eq!(reaction[0].packets, 1, "only the current send");
    // The current send is untouched.
    let tie = tie_of(&p.a, second.id);
    assert_eq!(contact_tie(&p.a, b, target), Some(tie));
    assert_eq!(
        tie_states(&p.a, tie, false),
        vec![MessageStatus::Pending as i64]
    );
}

// --- Lot 2 bis, task 2: reaction state, sheet read and manual retry.

#[test]
fn my_reaction_state_follows_the_contact_send() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "y");
    let pk = react_y(&mut p, &["👍"], NOW);
    assert_eq!(p.a.my_reaction_state(row), Ok(Some(MessageStatus::Pending)));
    p.a.record_deposit(pk.id, NODE, NOW + 1).unwrap();
    assert_eq!(
        p.a.my_reaction_state(row),
        Ok(Some(MessageStatus::OnNetwork))
    );
    deliver(&mut p.b, &pk, &mut p.rng);
    let ack = ack_bytes(&mut p.b, &pk, NOW);
    p.a.receive(&ack, "t", NOW + 2, &mut p.rng).unwrap();
    assert_eq!(
        p.a.my_reaction_state(row),
        Ok(Some(MessageStatus::Received))
    );
    assert_eq!(p.a.my_reaction_state(row_of(&p.a, &b, "x")), Ok(None));
}

#[test]
fn my_reaction_state_is_none_for_a_synced_reaction() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, _target, _to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
    let _ = t.receive(&to_t.encode(), "t", NOW, &mut rng).unwrap();
    let row = row_of(&t, &fp, "m");
    assert!(
        !t.reaction_chips(&fp, MessageId([0x73; 16]))
            .unwrap()
            .is_empty()
    );
    assert_eq!(t.my_reaction_state(row), Ok(None));
}

#[test]
fn reaction_delivery_reports_a_removal() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "y");
    react_y(&mut p, &["❤️"], NOW);
    let sent = p.a.set_reactions(row, &[], NOW + 1, &mut p.rng).unwrap();
    assert_eq!(sent.len(), 1);
    let detail =
        p.a.reaction_delivery(row, NOW + 2)
            .unwrap()
            .expect("tracked");
    assert!(detail.emojis.is_empty());
    assert_eq!(detail.summary.state, MessageStatus::Pending);
    assert_eq!((detail.row_id, detail.contact), (row, b));
}

#[test]
fn reaction_delivery_lists_devices_and_relays() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, _target, to_bob, _to_t) = react_linked(&mut a, &mut t, &mut rng);
    a.record_deposit(to_bob.id, "K7QX2M4A", NOW + 1).unwrap();
    let row = row_of(&a, &fp, "m");
    let detail = a.reaction_delivery(row, NOW + 2).unwrap().expect("tracked");
    assert_eq!(detail.emojis, emo(&["👍"]));
    assert_eq!(detail.summary.state, MessageStatus::OnNetwork);
    assert_eq!(detail.relays[0].node, "K7QX2M4A");
    let own: Vec<bool> = detail.deliveries.iter().map(|d| d.own).collect();
    assert_eq!(own, vec![false, true], "contact devices first");
    assert_eq!(detail.own_copies.total, 1);
    assert_eq!(detail.summary.devices, 1);
}

/// Alice reacts 👍 on "y"; the packet expires undeposited: `(row, late,
/// old tie)`.
fn failed_reaction_on_y(p: &mut Pair) -> (i64, u64, MessageId) {
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "y");
    let pk = react_y(p, &["👍"], NOW);
    let late = u64::from(pk.expires_at) + 1;
    p.a.expire_due(late).unwrap();
    assert_eq!(
        p.a.my_reaction_state(row),
        Ok(Some(MessageStatus::NotDelivered))
    );
    (row, late, tie_of(&p.a, pk.id))
}

#[test]
fn retry_reactions_reseals_the_current_set() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let target = message_id_of(&p.a, &b, "y");
    let (row, late, old_tie) = failed_reaction_on_y(&mut p);
    let before = p.a.store.reaction(target, ME_REACTOR).unwrap().unwrap();
    p.a.take_delivery_changes();
    let sent = p.a.retry_reactions(row, late, &mut p.rng).unwrap();
    assert_eq!(sent.len(), 1, "one packet for Bob's only device");
    assert_eq!(p.a.my_reaction_state(row), Ok(Some(MessageStatus::Pending)));
    let tie = contact_tie(&p.a, b, target).expect("tracked");
    assert_ne!(tie, old_tie);
    assert_eq!(tie, tie_of(&p.a, sent[0].id));
    let after = p.a.store.reaction(target, ME_REACTOR).unwrap().unwrap();
    assert!(after.clock > before.clock);
    assert_eq!(after.emojis, before.emojis);
    assert!(p.a.take_delivery_changes().contains(&(b, row)));
    // Bob gets the set, on his own row of "y".
    let a = p.a.fingerprint();
    let on_b = message_id_of(&p.b, &a, "y");
    let got = p.b.receive(&sent[0].encode(), "t", late, &mut p.rng);
    assert!(
        matches!(got, Ok(ReceiveOutcome::Reaction { .. })),
        "{got:?}"
    );
    assert_eq!(counts(&p.b, &a, on_b), vec![("👍".to_owned(), 1)]);
}

#[test]
fn retry_reactions_refuses_when_not_failed() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "y");
    react_y(&mut p, &["👍"], NOW);
    assert_eq!(
        p.a.retry_reactions(row, NOW + 1, &mut p.rng),
        Err(CoreError::NothingToRetry)
    );
    // No reaction of mine at all.
    assert_eq!(
        p.a.retry_reactions(row_of(&p.a, &b, "x"), NOW + 1, &mut p.rng),
        Err(CoreError::NothingToRetry)
    );
    assert_eq!(
        p.a.retry_reactions(i64::MAX, NOW + 1, &mut p.rng),
        Err(CoreError::MessageNotFound)
    );
}

#[test]
fn retry_reactions_without_session_changes_nothing() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let target = message_id_of(&p.a, &b, "y");
    let (row, late, old_tie) = failed_reaction_on_y(&mut p);
    let before = p.a.store.reaction(target, ME_REACTOR).unwrap().unwrap();
    no_session_with(&p.a, b);
    assert_eq!(
        p.a.retry_reactions(row, late, &mut p.rng),
        Err(CoreError::NoSession)
    );
    assert_eq!(
        p.a.my_reaction_state(row),
        Ok(Some(MessageStatus::NotDelivered))
    );
    assert_eq!(contact_tie(&p.a, b, target), Some(old_tie));
    assert_eq!(
        tie_states(&p.a, old_tie, false),
        vec![MessageStatus::NotDelivered as i64]
    );
    assert_eq!(
        p.a.store.reaction(target, ME_REACTOR).unwrap(),
        Some(before)
    );
}

#[test]
fn retry_reactions_refuses_a_blocked_contact() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let (row, late, _) = failed_reaction_on_y(&mut p);
    p.a.block_contact(&b, late, &mut p.rng).unwrap();
    assert_eq!(
        p.a.retry_reactions(row, late, &mut p.rng),
        Err(CoreError::ContactBlocked)
    );
}

#[test]
fn retry_reactions_reseals_an_own_copy_that_never_left() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, target, to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
    let late = u64::from(to_bob.expires_at.max(to_t.expires_at)) + 1;
    a.expire_due(late).unwrap();
    let row = row_of(&a, &fp, "m");
    let sent = a.retry_reactions(row, late, &mut rng).unwrap();
    assert_eq!(sent.len(), 2, "one for Bob, one for T");
    let mine = a.store.reaction(target, ME_REACTOR).unwrap().unwrap();
    for p in &sent {
        let _ = t.receive(&p.encode(), "t", late, &mut rng);
    }
    let on_t = t.store.reaction(target, ME_REACTOR).unwrap().unwrap();
    assert_eq!((on_t.clock, on_t.emojis), (mine.clock, emo(&["👍"])));
}

#[test]
fn retry_reactions_leaves_an_own_copy_that_left() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, _target, to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
    a.record_deposit(to_t.id, NODE, NOW + 1).unwrap();
    let late = u64::from(to_bob.expires_at) + 1;
    a.expire_due(late).unwrap();
    let row = row_of(&a, &fp, "m");
    let sent = a.retry_reactions(row, late, &mut rng).unwrap();
    assert_eq!(sent.len(), 1, "Bob only");
}

#[test]
fn retry_reactions_resends_a_failed_removal() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "y");
    let first = react_y(&mut p, &["❤️"], NOW);
    deliver(&mut p.b, &first, &mut p.rng);
    let removal = p.a.set_reactions(row, &[], NOW + 1, &mut p.rng).unwrap();
    let late = u64::from(removal[0].expires_at) + 1;
    p.a.expire_due(late).unwrap();
    assert_eq!(
        p.a.my_reaction_state(row),
        Ok(Some(MessageStatus::NotDelivered))
    );
    let sent = p.a.retry_reactions(row, late, &mut p.rng).unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(p.a.my_reaction_state(row), Ok(Some(MessageStatus::Pending)));
    let detail = p.a.reaction_delivery(row, late).unwrap().expect("tracked");
    assert!(detail.emojis.is_empty());
    let a = p.a.fingerprint();
    let on_b = message_id_of(&p.b, &a, "y");
    assert!(!p.b.reaction_chips(&a, on_b).unwrap().is_empty());
    let _ =
        p.b.receive(&sent[0].encode(), "t", late, &mut p.rng)
            .unwrap();
    assert!(p.b.reaction_chips(&a, on_b).unwrap().is_empty());
}

#[test]
fn synced_newer_set_forgets_the_local_contact_send() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, target, to_bob, _to_t) = react_linked(&mut a, &mut t, &mut rng);
    a.record_deposit(to_bob.id, NODE, NOW + 1).unwrap();
    let row = row_of(&a, &fp, "m");
    assert_eq!(a.my_reaction_state(row), Ok(Some(MessageStatus::OnNetwork)));
    let t_row = row_of(&t, &fp, "m");
    // T reacts before it saw A's copy, with an older clock: ignored here.
    let older = t
        .set_reactions(t_row, &emo(&["❤️"]), NOW - 10, &mut rng)
        .unwrap();
    for p in &older {
        let _ = a.receive(&p.encode(), "t", NOW + 2, &mut rng).unwrap();
    }
    assert_eq!(
        a.store
            .reaction(target, ME_REACTOR)
            .unwrap()
            .unwrap()
            .emojis,
        emo(&["👍"])
    );
    assert_eq!(a.my_reaction_state(row), Ok(Some(MessageStatus::OnNetwork)));
    assert!(a.reaction_delivery(row, NOW + 2).unwrap().is_some());
    // A newer set from T, the same emoji as A's (it adds nothing here):
    // A's contact send no longer describes my current set.
    let newer = t
        .set_reactions(t_row, &emo(&["👍"]), NOW + 5, &mut rng)
        .unwrap();
    for p in &newer {
        let _ = a.receive(&p.encode(), "t", NOW + 6, &mut rng).unwrap();
    }
    let mine = a.store.reaction(target, ME_REACTOR).unwrap().unwrap();
    assert_eq!(mine.clock, NOW + 5, "T's set applied");
    assert_eq!(a.my_reaction_state(row), Ok(None));
    assert_eq!(a.reaction_delivery(row, NOW + 6), Ok(None));
    assert_eq!(contact_tie(&a, fp, target), None);
}

#[test]
fn retry_reactions_without_contact_session_seals_no_own_copy() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, fp, target, to_bob, to_t) = react_linked(&mut a, &mut t, &mut rng);
    let late = u64::from(to_bob.expires_at.max(to_t.expires_at)) + 1;
    a.expire_due(late).unwrap();
    let row = row_of(&a, &fp, "m");
    let before = a.store.reaction(target, ME_REACTOR).unwrap();
    let rows = |c: &Core| -> i64 {
        c.store
            .conn()
            .query_row("SELECT count(*) FROM reaction_sends", [], |r| r.get(0))
            .unwrap()
    };
    let sends = rows(&a);
    no_session_with(&a, fp);
    // My copy for T never left, but no device of Bob can be sealed for.
    assert_eq!(
        a.retry_reactions(row, late, &mut rng),
        Err(CoreError::NoSession)
    );
    assert_eq!(rows(&a), sends);
    assert_eq!(a.store.reaction(target, ME_REACTOR).unwrap(), before);
    assert_eq!(
        a.my_reaction_state(row),
        Ok(Some(MessageStatus::NotDelivered))
    );
}

// --- Deletion and ephemeral, task 1: `SyncDelete` to my other devices.

/// Gives each packet to each of `cores`, ignoring those not for it.
fn deliver_each(pkts: &[Packet], cores: &mut [&mut Core], rng: &mut StdRng) {
    for p in pkts {
        for c in cores.iter_mut() {
            c.receive(&p.encode(), "t", NOW, rng).unwrap();
        }
    }
}

fn not_acks(c: &mut Core) -> usize {
    c.pending_outbox(NOW)
        .unwrap()
        .iter()
        .filter(|b| Packet::decode(b).unwrap().kind != Kind::Ack)
        .count()
}

fn is_tombstoned(c: &Core, id: MessageId) -> bool {
    c.store
        .conn()
        .query_row(
            "SELECT count(*) FROM deleted_messages WHERE message_id = ?1",
            rusqlite::params![id.0.as_slice()],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        == 1
}

fn synced_delete(o: ReceiveOutcome) {
    assert!(
        matches!(
            o,
            ReceiveOutcome::Synced {
                kind: SyncKind::Delete,
                contact: None
            }
        ),
        "{o:?}"
    );
}

/// `ids` deleted identifiers, as a `SyncDelete` from `from` to its other
/// device (one packet).
fn seal_delete(from: &mut Core, ids: usize, mid: u8, rng: &mut StdRng) -> Packet {
    let ids = (0..ids)
        .map(|i| MessageId([0x80 | u8::try_from(i).unwrap(); 16]))
        .collect();
    let body = ExtContent::SyncDelete { ids }.to_body();
    assert!(crate::envelope::fits_initial(&body));
    let mut sealed = seal_body(
        from,
        &send::Target::OwnDevices,
        &body,
        MessageId([mid; 16]),
        rng,
    );
    assert_eq!(sealed.len(), 1);
    sealed.remove(0).0
}

#[test]
fn sync_delete_of_32_ids_fits_tier_m() {
    let (_d, mut a, mut t, _b, _v1, mut rng) = alice_tablet_bob();
    // The session between the phone and the tablet is opened and answered
    // first: an opening packet carries the session keys (tier L whatever
    // it holds).
    let first = seal_delete(&mut a, 1, 0x40, &mut rng);
    synced_delete(deliver(&mut t, &first, &mut rng));
    let answer = seal_delete(&mut t, 1, 0x41, &mut rng);
    synced_delete(deliver(&mut a, &answer, &mut rng));
    let full = seal_delete(&mut a, crate::content::MAX_SYNC_DELETE_IDS, 0x42, &mut rng);
    assert_eq!(full.tier, Tier::M);
}

#[test]
fn delete_on_phone_removes_message_on_tablet() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let sent = b.send_text(&alice, "hi", NOW, &mut rng).unwrap();
    deliver_each(&sent, &mut [&mut a, &mut t], &mut rng);
    let react = b
        .set_reactions(row_of(&b, &alice, "hi"), &emo(&["👍"]), NOW, &mut rng)
        .unwrap();
    deliver_each(&react, &mut [&mut a, &mut t], &mut rng);
    assert_eq!(reaction_rows(&t), 1);
    let id = message_id_of(&t, &bob, "hi");
    let (outcome, pkts) = a
        .delete_message(row_of(&a, &bob, "hi"), NOW + 5, &mut rng)
        .unwrap();
    assert_eq!(outcome.deleted, 1);
    assert_eq!(pkts.len(), 1, "one copy for the tablet");
    synced_delete(deliver(&mut t, &pkts[0], &mut rng));
    assert_eq!(acks_for(&mut t, &pkts[0]), 1);
    assert!(t.messages_with(&bob, NOW).unwrap().is_empty());
    assert!(is_tombstoned(&t, id));
    assert_eq!(reaction_rows(&t), 0);
    // Logged as coming from another of my devices; the phone's own entry
    // is not.
    let deleted = |c: &Core| {
        c.transparency_log(100)
            .unwrap()
            .into_iter()
            .filter_map(|(_, e)| match e {
                TransparencyEvent::MessagesDeleted {
                    count,
                    from_other_device,
                    ..
                } => Some((count, from_other_device)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(deleted(&t), [(1, true)]);
    assert_eq!(deleted(&a), [(1, false)]);
    // The same copy again: a duplicate, nothing more.
    let again = t.receive(&pkts[0].encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(again, ReceiveOutcome::Duplicate), "{again:?}");
}

#[test]
fn sync_delete_before_message_blocks_it_forever() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let sent = b.send_text(&alice, "hi", NOW, &mut rng).unwrap();
    deliver_each(&sent, &mut [&mut a], &mut rng);
    let (_, pkts) = a
        .delete_message(row_of(&a, &bob, "hi"), NOW + 5, &mut rng)
        .unwrap();
    // The tablet gets the deletion first, then Bob's packet.
    synced_delete(deliver(&mut t, &pkts[0], &mut rng));
    deliver_each(&sent, &mut [&mut t], &mut rng);
    assert!(t.messages_with(&bob, NOW).unwrap().is_empty());
    let react = b
        .set_reactions(row_of(&b, &alice, "hi"), &emo(&["👍"]), NOW, &mut rng)
        .unwrap();
    deliver_each(&react, &mut [&mut t], &mut rng);
    assert!(t.messages_with(&bob, NOW).unwrap().is_empty());
    assert_eq!(reaction_rows(&t), 0);
}

/// The phone sends "x" to Bob, the tablet gets its copy and deletes it;
/// `tried`: a deposit of Bob's packet was tried first. Returns the phone,
/// Bob's packet and the message.
fn delete_on_tablet(tried: bool) -> (TempDir, Core, Packet, MessageId) {
    let (d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "x", NOW, &mut rng).unwrap();
    assert_eq!(sent.len(), 2, "Bob's device, then my tablet");
    let mid = message_id_of(&a, &bob, "x");
    deliver(&mut t, &sent[1], &mut rng);
    if tried {
        a.record_deposit_tried(sent[0].id, NOW + 1).unwrap();
    }
    let (_, pkts) = t
        .delete_message(row_of(&t, &bob, "x"), NOW + 5, &mut rng)
        .unwrap();
    assert_eq!(pkts.len(), 1, "one copy for the phone");
    synced_delete(deliver(&mut a, &pkts[0], &mut rng));
    assert!(!has_message(&a, &bob, "x"));
    (d, a, sent[0].clone(), mid)
}

#[test]
fn sync_delete_cancels_untried_pending_packet_on_sealer() {
    let (_d, a, to_bob, mid) = delete_on_tablet(false);
    assert_eq!(outbox_row(&a, to_bob.id), None);
    assert!(deliveries_of(&a, mid).is_empty());
    // Tried: a node may hold it, it is kept.
    let (_d, a, to_bob, mid) = delete_on_tablet(true);
    assert_eq!(outbox_row(&a, to_bob.id), Some(None));
    assert!(
        deliveries_of(&a, mid).contains(&(0, MessageStatus::Pending as i64)),
        "{:?}",
        deliveries_of(&a, mid)
    );
}

#[test]
fn seventy_ids_make_three_sync_packets() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let mut rows = Vec::new();
    for i in 0..70u8 {
        let body = format!("m{i}");
        a.store
            .insert_message(
                bob,
                Direction::Out,
                &body,
                MessageStatus::OnNetwork,
                NOW,
                MessageId([i; 16]),
            )
            .unwrap();
        rows.push(row_of(&a, &bob, &body));
    }
    let (outcome, pkts) = a.delete_messages(&rows, NOW + 5, &mut rng).unwrap();
    assert_eq!(outcome.deleted, 70);
    assert_eq!(pkts.len(), 3, "32 + 32 + 6 ids");
    let before = tombstones(&t);
    for p in &pkts {
        synced_delete(deliver(&mut t, p, &mut rng));
    }
    assert_eq!(tombstones(&t) - before, 70);
}

#[test]
fn received_sync_delete_sends_nothing() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let sent = b.send_text(&alice, "hi", NOW, &mut rng).unwrap();
    deliver_each(&sent, &mut [&mut a, &mut t], &mut rng);
    let (_, pkts) = a
        .delete_message(row_of(&a, &bob, "hi"), NOW + 5, &mut rng)
        .unwrap();
    let before = not_acks(&mut t);
    synced_delete(deliver(&mut t, &pkts[0], &mut rng));
    assert_eq!(not_acks(&mut t), before);
    assert_eq!(acks_for(&mut t, &pkts[0]), 1);
}

#[test]
fn sync_delete_from_contact_is_refused() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let b_fp = p.b.fingerprint();
    let before = p.a.messages_with(&b_fp, NOW).unwrap();
    let ids = before.iter().map(|m| m.message_id).collect();
    let body = ExtContent::SyncDelete { ids }.to_body();
    let out = seal_body(
        &mut p.b,
        &send::Target::Contact(a_fp),
        &body,
        MessageId([0x44; 16]),
        &mut p.rng,
    );
    let r =
        p.a.receive(&out[0].0.encode(), "t", NOW, &mut p.rng)
            .unwrap();
    assert_eq!(reason(r), NOT_MINE);
    assert_eq!(p.a.messages_with(&b_fp, NOW).unwrap(), before);
    assert_eq!(tombstones(&p.a), 0);
}

#[test]
fn sync_delete_for_unknown_contact_only_tombstones() {
    let (_d, mut a, mut t, mut rng) = linked();
    let id = MessageId::incoming(&Fingerprint([7; 32]), &[1; 16]);
    let body = ExtContent::SyncDelete { ids: vec![id] }.to_body();
    let sealed = seal_body(
        &mut a,
        &send::Target::OwnDevices,
        &body,
        MessageId([0x45; 16]),
        &mut rng,
    );
    let pkt = &sealed[0].0;
    synced_delete(deliver(&mut t, pkt, &mut rng));
    assert_eq!(acks_for(&mut t, pkt), 1);
    assert!(is_tombstoned(&t, id));
}

#[test]
fn cancel_all_pending_syncs_its_deletions() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    for text in ["one", "two"] {
        let sent = a.send_text(&bob, text, NOW, &mut rng).unwrap();
        deliver(&mut t, &sent[1], &mut rng);
    }
    assert_eq!(t.messages_with(&bob, NOW).unwrap().len(), 2);
    let (outcome, pkts) = a.cancel_all_pending(NOW + 5, &mut rng).unwrap();
    assert_eq!(outcome.deleted, 2);
    assert_eq!(pkts.len(), 1);
    synced_delete(deliver(&mut t, &pkts[0], &mut rng));
    assert!(t.messages_with(&bob, NOW).unwrap().is_empty());
}

#[test]
fn delete_without_another_device_seals_nothing() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let row = row_of(&p.a, &b, "x");
    let (outcome, pkts) = p.a.delete_message(row, NOW + 5, &mut p.rng).unwrap();
    assert_eq!(outcome.deleted, 1);
    assert!(pkts.is_empty());
}

#[test]
fn delete_on_a_removed_device_stays_local() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "x", NOW, &mut rng).unwrap();
    deliver(&mut t, &sent[1], &mut rng);
    let t_id = t.device.public().id();
    let removal = a.remove_device(t_id, NOW, &mut rng).unwrap();
    deliver_each(&removal, &mut [&mut t], &mut rng);
    assert!(t.removed().unwrap().is_some());
    let before = not_acks(&mut t);
    let (outcome, pkts) = t
        .delete_message(row_of(&t, &bob, "x"), NOW + 5, &mut rng)
        .unwrap();
    assert_eq!(outcome.deleted, 1);
    assert!(pkts.is_empty());
    assert_eq!(not_acks(&mut t), before);
}

// --- Deletion and ephemeral, task 3: sending and receiving an ephemeral.

use crate::content::{KIND_MESSAGE, UNSEEN_CEILING_SECS};

/// `ttl_secs`, `seen_at` and `expire_at` of the row with this body.
fn ephemeral_cols(
    c: &Core,
    contact: &Fingerprint,
    body: &str,
) -> (Option<u32>, Option<u64>, Option<u64>) {
    let row = full_row(c, contact, body);
    (row.ttl_secs, row.seen_at, row.expire_at)
}

#[test]
fn send_rejects_ttl_out_of_bounds() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let outbox = p.a.pending_outbox(NOW).unwrap().len();
    let rows = p.a.messages_with(&b, NOW).unwrap().len();
    for ttl in [0, 59, 604_801, u32::MAX] {
        assert_eq!(
            p.a.send_message(&b, "nope", None, Some(ttl), NOW, &mut p.rng),
            Err(CoreError::InvalidTtl),
            "{ttl}"
        );
    }
    assert_eq!(p.a.messages_with(&b, NOW).unwrap().len(), rows);
    assert_eq!(p.a.pending_outbox(NOW).unwrap().len(), outbox);
}

#[test]
fn ephemeral_text_uses_message_kind_and_plain_uses_text() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let out =
        p.a.send_message(&b, "secret", None, Some(300), NOW, &mut p.rng)
            .unwrap();
    let Body::Ext { kind, data, .. } = peek_envelope(&p.b, &out[0]).body else {
        panic!("Ext expected");
    };
    assert_eq!(kind, KIND_MESSAGE);
    assert_eq!(
        ExtContent::decode(kind, &data).unwrap(),
        Some(ExtContent::Message {
            text: "secret".into(),
            reply_to: None,
            ttl_secs: Some(300),
        })
    );
    let plain =
        p.a.send_message(&b, "plain", None, None, NOW, &mut p.rng)
            .unwrap();
    assert!(matches!(peek_envelope(&p.b, &plain[0]).body, Body::Text(_)));
    assert_eq!(ephemeral_cols(&p.a, &b, "plain"), (None, None, None));
}

#[test]
fn received_ephemeral_has_ceiling() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let out =
        p.b.send_message(&a, "poof", None, Some(300), NOW, &mut p.rng)
            .unwrap();
    // Received later than sent: the ceiling counts from the insertion.
    let r = NOW + 7;
    let got = p.a.receive(&out[0].encode(), "t", r, &mut p.rng).unwrap();
    assert!(
        matches!(got, ReceiveOutcome::Message { ref text, ephemeral: true, .. } if text == "poof"),
        "{got:?}"
    );
    assert_eq!(
        ephemeral_cols(&p.a, &b, "poof"),
        (Some(300), None, Some(r + UNSEEN_CEILING_SECS))
    );
    // A plain text is not ephemeral.
    let plain = p.b.send_text(&a, "stays", NOW, &mut p.rng).unwrap();
    let got = p.a.receive(&plain[0].encode(), "t", r, &mut p.rng).unwrap();
    assert!(
        matches!(
            got,
            ReceiveOutcome::Message {
                ephemeral: false,
                ..
            }
        ),
        "{got:?}"
    );
    assert_eq!(ephemeral_cols(&p.a, &b, "stays"), (None, None, None));
}

#[test]
fn received_message_without_ttl_is_a_plain_text() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let body = ExtContent::Message {
        text: "v2".into(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let out = seal_body(
        &mut p.b,
        &send::Target::Contact(a),
        &body,
        MessageId([0x61; 16]),
        &mut p.rng,
    );
    let got = deliver(&mut p.a, &out[0].0, &mut p.rng);
    assert!(
        matches!(
            got,
            ReceiveOutcome::Message {
                ephemeral: false,
                ..
            }
        ),
        "{got:?}"
    );
    assert_eq!(ephemeral_cols(&p.a, &b, "v2"), (None, None, None));
}

#[test]
fn sent_ephemeral_is_seen_at_send() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let now = NOW + 3;
    p.a.send_message(&b, "mine", None, Some(300), now, &mut p.rng)
        .unwrap();
    assert_eq!(
        ephemeral_cols(&p.a, &b, "mine"),
        (Some(300), Some(now), Some(now + 300))
    );
}

#[test]
fn ephemeral_reply_carries_reference() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let pk = p.a.send_text(&b, "18 h ?", NOW, &mut p.rng).unwrap();
    deliver(&mut p.b, &pk[0], &mut p.rng);
    let quoted = full_row(&p.b, &a, "18 h ?");
    let out =
        p.b.send_message(&a, "oui", Some(quoted.id), Some(60), NOW, &mut p.rng)
            .unwrap();
    let mine = full_row(&p.b, &a, "oui");
    assert_eq!(mine.reply_to, Some(quoted.message_id));
    assert_eq!(
        mine.reply_ref,
        Some(MessageRef {
            id: quoted.wire_id.unwrap(),
            by_sender: false
        })
    );
    assert_eq!(mine.ttl_secs, Some(60));
    let got = deliver(&mut p.a, &out[0], &mut p.rng);
    assert!(
        matches!(
            got,
            ReceiveOutcome::Message {
                ephemeral: true,
                ..
            }
        ),
        "{got:?}"
    );
    let original = full_row(&p.a, &b, "18 h ?");
    let reply = full_row(&p.a, &b, "oui");
    assert_eq!(reply.reply_to, Some(original.message_id));
    assert_eq!(reply.reply_ref, mine.reply_ref);
    assert_eq!(reply.ttl_secs, Some(60));
    assert_eq!(
        p.a.message_in(&b, reply.reply_to.unwrap(), NOW)
            .unwrap()
            .unwrap()
            .body,
        "18 h ?"
    );
}

#[test]
fn tablet_gets_sync_message_with_ttl() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let first = b.send_text(&alice, "q", NOW, &mut rng).unwrap();
    deliver_each(&first, &mut [&mut a, &mut t], &mut rng);
    let quoted = full_row(&a, &bob, "q");
    let sent = a
        .send_message(&bob, "e", Some(quoted.id), Some(300), NOW, &mut rng)
        .unwrap();
    assert_eq!(
        sent.len(),
        3,
        "one for Bob, one copy and its \"seen\" for the tablet"
    );
    let r = NOW + 9;
    let got = t.receive(&sent[1].encode(), "t", r, &mut rng).unwrap();
    assert!(
        matches!(
            got,
            ReceiveOutcome::Synced {
                kind: SyncKind::Sent,
                contact: Some(c)
            } if c == bob
        ),
        "{got:?}"
    );
    let row = full_row(&t, &bob, "e");
    assert_eq!(row.direction, Direction::Out);
    assert_eq!(row.at, NOW);
    assert_eq!(
        (row.ttl_secs, row.seen_at, row.expire_at),
        (Some(300), None, Some(r + UNSEEN_CEILING_SECS))
    );
    assert_eq!(row.reply_to, Some(full_row(&t, &bob, "q").message_id));
    assert_eq!(row.reply_ref, full_row(&a, &bob, "e").reply_ref);
    // Bob's side: an ephemeral from Alice.
    let at_bob = deliver(&mut b, &sent[0], &mut rng);
    assert!(
        matches!(
            at_bob,
            ReceiveOutcome::Message {
                ephemeral: true,
                ..
            }
        ),
        "{at_bob:?}"
    );
}

#[test]
fn sync_message_from_contact_and_message_from_my_device_refused() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let body = ExtContent::SyncMessage {
        to: a,
        text: "faux".into(),
        reply_to: None,
        ttl_secs: Some(300),
    }
    .to_body();
    let out = seal_body(
        &mut p.b,
        &send::Target::Contact(a),
        &body,
        MessageId([0x62; 16]),
        &mut p.rng,
    );
    assert_eq!(reason(deliver(&mut p.a, &out[0].0, &mut p.rng)), NOT_MINE);

    let (_d, mut a, mut t, mut rng) = linked();
    let body = ExtContent::Message {
        text: "x".into(),
        reply_to: None,
        ttl_secs: Some(300),
    }
    .to_body();
    let out = seal_body(
        &mut a,
        &send::Target::OwnDevices,
        &body,
        MessageId([0x63; 16]),
        &mut rng,
    );
    let r = t.receive(&out[0].0.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(r), "unexpected content for this mailbox");
}

#[test]
fn ephemeral_from_blocked_contact_dropped() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let bob = p.a.resolve("bob").unwrap();
    let out =
        p.b.send_message(&a, "blocked", None, Some(300), NOW, &mut p.rng)
            .unwrap();
    p.a.block_contact(&bob, NOW, &mut p.rng).unwrap();
    let r = p.a.receive(&out[0].encode(), "t", NOW, &mut p.rng).unwrap();
    assert_eq!(reason(r), "blocked contact");
    assert_eq!(acks_for(&mut p.a, &out[0]), 0);
    assert!(
        p.a.messages_with(&bob, NOW)
            .unwrap()
            .iter()
            .all(|m| m.body != "blocked")
    );
}

#[test]
fn resend_of_not_delivered_ephemeral_keeps_ttl() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let sent =
        p.a.send_message(&b, "again", None, Some(300), NOW, &mut p.rng)
            .unwrap();
    let before = full_row(&p.a, &b, "again");
    // Refused by a node: not delivered while the message is still shown
    // here (a resend needs its text, erased at `NOW + 300`).
    let late = NOW + 4;
    assert!(p.a.drop_outbox_packet(&sent[0].encode(), late).unwrap());
    assert_eq!(
        full_row(&p.a, &b, "again").status,
        MessageStatus::NotDelivered
    );
    let again =
        p.a.retry_message(before.id, late, NetKind::Wifi, &mut p.rng)
            .unwrap();
    let after = full_row(&p.a, &b, "again");
    assert_eq!(
        (after.ttl_secs, after.seen_at, after.expire_at),
        (before.ttl_secs, before.seen_at, before.expire_at)
    );
    let r =
        p.b.receive(&again[0].encode(), "t", late, &mut p.rng)
            .unwrap();
    assert!(
        matches!(
            r,
            ReceiveOutcome::Message {
                ephemeral: true,
                ..
            }
        ),
        "{r:?}"
    );
    assert_eq!(
        ephemeral_cols(&p.b, &a, "again"),
        (Some(300), None, Some(late + UNSEEN_CEILING_SECS))
    );
}

// --- Deletion and ephemeral, task 4: seen, `SyncSeen`, expiry, erasure.

use crate::content::{KIND_SYNC_SEEN, MAX_SYNC_SEEN, SeenEntry};

/// `entries` as a `SyncSeen` from `from` to its other device (one packet).
fn seal_seen_pkt(from: &mut Core, entries: Vec<SeenEntry>, mid: u8, rng: &mut StdRng) -> Packet {
    let body = ExtContent::SyncSeen { seen: entries }.to_body();
    let mut sealed = seal_body(
        from,
        &send::Target::OwnDevices,
        &body,
        MessageId([mid; 16]),
        rng,
    );
    assert_eq!(sealed.len(), 1);
    sealed.remove(0).0
}

fn synced_seen(o: &ReceiveOutcome) {
    assert!(
        matches!(
            o,
            ReceiveOutcome::Synced {
                kind: SyncKind::Seen,
                contact: None
            }
        ),
        "{o:?}"
    );
}

/// The phone–tablet session opened and answered: their packets are no
/// longer openings (tier L whatever they hold).
fn answer_own_session(a: &mut Core, t: &mut Core, rng: &mut StdRng) {
    let first = seal_delete(a, 1, 0x40, rng);
    synced_delete(deliver(t, &first, rng));
    let answer = seal_delete(t, 1, 0x41, rng);
    synced_delete(deliver(a, &answer, rng));
}

/// `(seen_at, expire_at)` of the row with this body, read at `now`.
fn seen_cols(c: &Core, contact: &Fingerprint, body: &str) -> (Option<u64>, Option<u64>) {
    let row = full_row(c, contact, body);
    (row.seen_at, row.expire_at)
}

/// Rows stored with this body, shown or not.
fn stored_rows(c: &Core, body: &str) -> i64 {
    c.store
        .conn()
        .query_row(
            "SELECT count(*) FROM messages WHERE body = ?1",
            rusqlite::params![body],
            |r| r.get(0),
        )
        .unwrap()
}

fn pending_seen_rows(c: &Core) -> i64 {
    c.store
        .conn()
        .query_row("SELECT count(*) FROM pending_seen", [], |r| r.get(0))
        .unwrap()
}

/// Alice's phone and tablet, and Bob; Bob's ephemeral "e" (`ttl`)
/// received by both of Alice's devices at `NOW`.
fn ephemeral_on_both(ttl: u32) -> (TempDir, Core, Core, Core, StdRng) {
    let (d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let sent = b
        .send_message(&alice, "e", None, Some(ttl), NOW, &mut rng)
        .unwrap();
    deliver_each(&sent, &mut [&mut a, &mut t], &mut rng);
    (d, a, t, b, rng)
}

#[test]
fn sync_seen_cap_fits_tier_m() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    answer_own_session(&mut a, &mut t, &mut rng);
    let entries = |n: usize, at: u64| -> Vec<SeenEntry> {
        (0..n)
            .map(|i| SeenEntry {
                id: MessageId([0x90 | u8::try_from(i).unwrap(); 16]),
                contact: b.fingerprint(),
                at,
            })
            .collect()
    };
    // A realistic date and the longest one (`u64::MAX`, ten bytes).
    for (mid, at) in [(0x50, NOW), (0x51, u64::MAX)] {
        let full = seal_seen_pkt(&mut a, entries(MAX_SYNC_SEEN, at), mid, &mut rng);
        assert_eq!(full.tier, Tier::M, "{MAX_SYNC_SEEN} entries dated {at}");
    }
    // One more is refused on decode.
    let raw: Vec<([u8; 16], Fingerprint, u64)> = entries(MAX_SYNC_SEEN + 1, NOW)
        .iter()
        .map(|e| (e.id.0, e.contact, e.at))
        .collect();
    let data = postcard::to_allocvec(&raw).unwrap();
    assert!(matches!(
        ExtContent::decode(KIND_SYNC_SEEN, &data),
        Err(CoreError::Malformed(_))
    ));
    let empty = postcard::to_allocvec(&Vec::<([u8; 16], Fingerprint, u64)>::new()).unwrap();
    assert!(matches!(
        ExtContent::decode(KIND_SYNC_SEEN, &empty),
        Err(CoreError::Malformed(_))
    ));
}

#[test]
fn media_with_reply_and_ttl_fits_tier_m() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    answer_own_session(&mut a, &mut t, &mut rng);
    let content = ExtContent::SyncMedia {
        to: b.fingerprint(),
        media: crate::media::MediaRef {
            kind: 1,
            source: crate::media::MediaSource::Provider {
                provider: u8::MAX,
                id: "-".repeat(crate::media::MAX_MEDIA_ID_LEN),
            },
            width: u16::MAX,
            height: u16::MAX,
        },
        reply_to: Some(MessageRef {
            id: [0xff; 16],
            by_sender: true,
        }),
        // The longest delay `seal` accepts (`u32::MAX` is refused as out of
        // bounds).
        ttl_secs: Some(crate::content::MAX_TTL_SECS),
    };
    let mut sealed = seal_body(
        &mut a,
        &send::Target::OwnDevices,
        &content.to_body(),
        MessageId([0x52; 16]),
        &mut rng,
    );
    assert_eq!(sealed.len(), 1);
    assert_eq!(sealed.remove(0).0.tier, Tier::M);
}

#[test]
fn sync_seen_round_trips() {
    let seen = vec![SeenEntry {
        id: MessageId([1; 16]),
        contact: Fingerprint([2; 32]),
        at: NOW,
    }];
    let content = ExtContent::SyncSeen { seen };
    let Body::Ext {
        kind,
        unknown,
        data,
    } = content.to_body()
    else {
        panic!("Ext expected");
    };
    assert_eq!((kind, unknown), (KIND_SYNC_SEEN, UnknownPolicy::Ignore));
    assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(content));
    let mut trailing = data;
    trailing.push(0);
    assert!(ExtContent::decode(kind, &trailing).is_err());
}

#[test]
fn seen_on_phone_expires_on_tablet_at_same_time() {
    let (_d, mut a, mut t, b, mut rng) = ephemeral_on_both(300);
    let bob = b.fingerprint();
    let seen_at = NOW + 10;
    let row = row_of(&a, &bob, "e");
    let pkts = a.mark_seen(&[row], seen_at, &mut rng).unwrap();
    assert_eq!(pkts.len(), 1, "one SyncSeen for the tablet");
    for p in &pkts {
        let got = t.receive(&p.encode(), "t", seen_at, &mut rng).unwrap();
        synced_seen(&got);
    }
    for c in [&a, &t] {
        assert_eq!(
            seen_cols(c, &bob, "e"),
            (Some(seen_at), Some(seen_at + 300))
        );
        assert_eq!(c.next_expiry().unwrap(), Some(seen_at + 300));
    }
    for c in [&mut a, &mut t] {
        assert!(c.expire_ephemeral(seen_at + 299).unwrap().is_empty());
        assert_eq!(stored_rows(c, "e"), 1);
    }
    let on_t = row_of(&t, &bob, "e");
    assert_eq!(a.expire_ephemeral(seen_at + 300).unwrap(), [row]);
    assert_eq!(t.expire_ephemeral(seen_at + 300).unwrap(), [on_t]);
    for c in [&a, &t] {
        assert_eq!(stored_rows(c, "e"), 0);
        assert_eq!(c.next_expiry().unwrap(), None);
    }
}

#[test]
fn earliest_seen_wins() {
    let (_d, mut a, mut t, b, mut rng) = ephemeral_on_both(300);
    let bob = b.fingerprint();
    let id = message_id_of(&t, &bob, "e");
    let entry = |at| {
        vec![SeenEntry {
            id,
            contact: bob,
            at,
        }]
    };
    let late = seal_seen_pkt(&mut a, entry(NOW + 100), 0x52, &mut rng);
    let early = seal_seen_pkt(&mut a, entry(NOW + 50), 0x53, &mut rng);
    let later_again = seal_seen_pkt(&mut a, entry(NOW + 70), 0x54, &mut rng);
    for p in [&late, &early, &later_again] {
        synced_seen(&t.receive(&p.encode(), "t", NOW + 200, &mut rng).unwrap());
    }
    assert_eq!(seen_cols(&t, &bob, "e"), (Some(NOW + 50), Some(NOW + 350)));
}

#[test]
fn future_seen_is_clamped_to_now() {
    let (_d, mut a, mut t, b, mut rng) = ephemeral_on_both(300);
    let bob = b.fingerprint();
    let id = message_id_of(&t, &bob, "e");
    let ahead = seal_seen_pkt(
        &mut a,
        vec![SeenEntry {
            id,
            contact: bob,
            at: NOW + 3600,
        }],
        0x55,
        &mut rng,
    );
    synced_seen(&deliver(&mut t, &ahead, &mut rng));
    assert_eq!(seen_cols(&t, &bob, "e"), (Some(NOW), Some(NOW + 300)));
}

/// A "seen" dated in the past is honoured: an ephemeral whose delay is
/// already over is hidden at once and erased by the next sweep.
#[test]
fn past_seen_expires_at_once() {
    let (_d, mut a, mut t, b, mut rng) = ephemeral_on_both(300);
    let bob = b.fingerprint();
    let id = message_id_of(&t, &bob, "e");
    let past = seal_seen_pkt(
        &mut a,
        vec![SeenEntry {
            id,
            contact: bob,
            at: NOW - 1000,
        }],
        0x56,
        &mut rng,
    );
    synced_seen(&deliver(&mut t, &past, &mut rng));
    assert!(!has_message(&t, &bob, "e"));
    assert_eq!(stored_rows(&t, "e"), 1, "hidden, not erased yet");
    assert_eq!(t.expire_ephemeral(NOW).unwrap().len(), 1);
    assert_eq!(stored_rows(&t, "e"), 0);
}

#[test]
fn seen_before_message_is_applied_on_arrival() {
    // A received ephemeral: the phone shows it, the tablet gets the "seen"
    // before Bob's packet.
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let sent = b
        .send_message(&alice, "e", None, Some(300), NOW, &mut rng)
        .unwrap();
    deliver_each(&sent, &mut [&mut a], &mut rng);
    let seen_at = NOW + 20;
    let pkts = a
        .mark_seen(&[row_of(&a, &bob, "e")], seen_at, &mut rng)
        .unwrap();
    for p in &pkts {
        synced_seen(&t.receive(&p.encode(), "t", seen_at, &mut rng).unwrap());
    }
    assert_eq!(pending_seen_rows(&t), 1);
    for p in &sent {
        t.receive(&p.encode(), "t", seen_at + 5, &mut rng).unwrap();
    }
    assert_eq!(
        seen_cols(&t, &bob, "e"),
        (Some(seen_at), Some(seen_at + 300))
    );
    assert_eq!(pending_seen_rows(&t), 0);

    // One I send: its "seen" leaves with it, and reaches the tablet first.
    let mine = a
        .send_message(&bob, "m", None, Some(120), NOW + 30, &mut rng)
        .unwrap();
    assert_eq!(mine.len(), 3, "Bob, the copy, its \"seen\"");
    synced_seen(
        &t.receive(&mine[2].encode(), "t", NOW + 31, &mut rng)
            .unwrap(),
    );
    assert_eq!(pending_seen_rows(&t), 1);
    t.receive(&mine[1].encode(), "t", NOW + 32, &mut rng)
        .unwrap();
    assert_eq!(seen_cols(&t, &bob, "m"), (Some(NOW + 30), Some(NOW + 150)));
    assert_eq!(seen_cols(&a, &bob, "m"), (Some(NOW + 30), Some(NOW + 150)));
    assert_eq!(pending_seen_rows(&t), 0);
}

/// A "seen" for an unknown message of Bob's, given to the tablet at `NOW`.
fn pending_for_bob(a: &mut Core, t: &mut Core, bob: Fingerprint, mid: u8, rng: &mut StdRng) {
    let p = seal_seen_pkt(
        a,
        vec![SeenEntry {
            id: MessageId([mid; 16]),
            contact: bob,
            at: NOW,
        }],
        mid,
        rng,
    );
    synced_seen(&deliver(t, &p, rng));
}

#[test]
fn pending_seen_purged_after_8_days() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    pending_for_bob(&mut a, &mut t, b.fingerprint(), 0x57, &mut rng);
    assert_eq!(pending_seen_rows(&t), 1);
    let days8 = crate::core::ephemeral::PENDING_SEEN_RETENTION_SECS;
    assert_eq!(days8, 8 * 86_400);
    t.expire_ephemeral(NOW + days8).unwrap();
    assert_eq!(pending_seen_rows(&t), 1);
    t.expire_ephemeral(NOW + days8 + 1).unwrap();
    assert_eq!(pending_seen_rows(&t), 0);
}

#[test]
fn pending_seen_dropped_on_block_and_delete() {
    // On the tablet itself: a block, then a removal.
    for remove in [false, true] {
        let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
        let bob = b.fingerprint();
        pending_for_bob(&mut a, &mut t, bob, 0x58, &mut rng);
        assert_eq!(pending_seen_rows(&t), 1);
        if remove {
            t.remove_contact(&bob, NOW + 1, &mut rng).unwrap();
        } else {
            t.block_contact(&bob, NOW + 1, &mut rng).unwrap();
        }
        assert_eq!(pending_seen_rows(&t), 0, "local, remove: {remove}");
        // A late "seen" for that contact is not kept either.
        pending_for_bob(&mut a, &mut t, bob, 0x59, &mut rng);
        assert_eq!(pending_seen_rows(&t), 0, "late, remove: {remove}");
    }
    // From the phone, through `SyncContact`.
    for remove in [false, true] {
        let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
        let bob = b.fingerprint();
        pending_for_bob(&mut a, &mut t, bob, 0x5a, &mut rng);
        assert_eq!(pending_seen_rows(&t), 1);
        if remove {
            a.remove_contact(&bob, NOW + 5, &mut rng).unwrap();
        } else {
            a.block_contact(&bob, NOW + 5, &mut rng).unwrap();
        }
        deliver_all(&mut a, &mut t, &mut rng);
        assert_eq!(pending_seen_rows(&t), 0, "synced, remove: {remove}");
    }
}

#[test]
fn never_seen_ephemeral_expires_after_7_days() {
    let (_d, mut a, mut t, b, _rng) = ephemeral_on_both(300);
    let bob = b.fingerprint();
    for c in [&mut a, &mut t] {
        assert_eq!(seen_cols(c, &bob, "e"), (None, Some(NOW + 604_800)));
        assert!(c.expire_ephemeral(NOW + 604_800 - 1).unwrap().is_empty());
        assert_eq!(c.expire_ephemeral(NOW + 604_800).unwrap().len(), 1);
        assert_eq!(stored_rows(c, "e"), 0);
    }
}

#[test]
fn expired_row_is_hidden_before_sweep() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let kept = p.b.send_text(&a, "kept", NOW, &mut p.rng).unwrap();
    deliver(&mut p.a, &kept[0], &mut p.rng);
    let gone =
        p.b.send_message(&a, "gone", None, Some(60), NOW, &mut p.rng)
            .unwrap();
    deliver(&mut p.a, &gone[0], &mut p.rng);
    let row = row_of(&p.a, &b, "gone");
    let id = message_id_of(&p.a, &b, "gone");
    p.a.mark_seen(&[row], NOW, &mut p.rng).unwrap();
    // Bob quotes it while it is still shown on his side.
    let bob_row = full_row(&p.b, &a, "gone").id;
    let reply =
        p.b.send_message(&a, "re", Some(bob_row), None, NOW, &mut p.rng)
            .unwrap();
    let due = NOW + 60;
    // Still shown one second before.
    assert!(
        p.a.messages_with(&b, due - 1)
            .unwrap()
            .iter()
            .any(|m| m.id == row)
    );
    assert!(p.a.message_in(&b, id, due - 1).unwrap().is_some());
    // Due, never swept: the row is stored but no read returns it.
    assert!(
        p.a.messages_with(&b, due)
            .unwrap()
            .iter()
            .all(|m| m.id != row)
    );
    let with_delivery = p.a.messages_with_delivery(&b, due).unwrap();
    assert!(with_delivery.iter().all(|(m, _)| m.id != row));
    // The chat list's last message is the one before.
    assert_eq!(with_delivery.last().unwrap().0.body, "kept");
    assert!(p.a.deliveries_of(&[row], due).unwrap().is_empty());
    assert!(p.a.message_in(&b, id, due).unwrap().is_none());
    // A reply quoting it shows the original as unavailable.
    p.a.receive(&reply[0].encode(), "t", due, &mut p.rng)
        .unwrap();
    let re =
        p.a.messages_with(&b, due)
            .unwrap()
            .into_iter()
            .find(|m| m.body == "re")
            .unwrap();
    assert_eq!(re.reply_to, Some(id));
    assert!(p.a.message_in(&b, id, due).unwrap().is_none());
    // Nor can it be quoted or reacted to any more.
    assert_eq!(
        p.a.send_message(&b, "late", Some(row), None, due, &mut p.rng),
        Err(CoreError::MessageNotFound)
    );
    assert_eq!(
        p.a.set_reactions(row, &emo(&["👍"]), due, &mut p.rng),
        Err(CoreError::MessageNotFound)
    );
    assert_eq!(stored_rows(&p.a, "gone"), 1);
}

/// A due ephemeral of mine is left out of the delivery screens too.
#[test]
fn expired_send_is_hidden_from_delivery_screens() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent =
        p.a.send_message(&bob, "brief", None, Some(60), NOW, &mut p.rng)
            .unwrap();
    let row = row_of(&p.a, &bob, "brief");
    let due = NOW + 60;
    let listed = |c: &mut Core, now: u64| {
        c.pending_packets(now)
            .unwrap()
            .messages
            .iter()
            .any(|m| m.row_id == row)
    };
    assert!(listed(&mut p.a, due - 1));
    assert!(!listed(&mut p.a, due));
    // "x", Alice's first message, stays counted as received.
    assert_eq!(p.a.delivery_counts(&bob, due - 1).unwrap(), [1, 0, 1, 0, 0]);
    assert_eq!(p.a.delivery_counts(&bob, due).unwrap(), [0, 0, 1, 0, 0]);
    assert!(p.a.message_delivery(row, due - 1).unwrap().is_some());
    assert!(p.a.message_delivery(row, due).unwrap().is_none());
    assert!(
        p.a.delivery_page(&bob, MessageStatus::Pending, 10, 0, due)
            .unwrap()
            .is_empty()
    );
    // The packet itself still waits to leave.
    assert!(outbox_row(&p.a, sent[0].id).is_some());
}

#[test]
fn expiry_keeps_the_send_going() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent =
        p.a.send_message(&bob, "brief", None, Some(60), NOW, &mut p.rng)
            .unwrap();
    let packet = sent[0].clone();
    let row = row_of(&p.a, &bob, "brief");
    let mid = message_id_of(&p.a, &bob, "brief");
    let later = NOW + 61;
    assert_eq!(p.a.expire_ephemeral(later).unwrap(), [row]);
    assert_eq!(stored_rows(&p.a, "brief"), 0);
    assert!(is_tombstoned(&p.a, mid));
    // The packet is still queued, its delivery `Pending`.
    assert_eq!(outbox_row(&p.a, packet.id), Some(None));
    assert_eq!(
        delivery_state(&p.a, packet.id).0,
        MessageStatus::Pending as i64
    );
    // The Pending screen and its count read it without the row.
    let pending = p.a.pending_packets(later).unwrap();
    assert!(pending.messages.iter().all(|m| m.row_id != row));
    assert_eq!(pending.packets, p.a.pending_count(later).unwrap());
    assert!(pending.packets >= 1);
    assert!(
        p.a.pending_outbox(later)
            .unwrap()
            .iter()
            .any(|b| Packet::decode(b).unwrap().id == packet.id)
    );
    // It leaves, Bob gets the whole delay, and the ack settles it.
    p.a.record_deposit(packet.id, NODE, later + 1).unwrap();
    assert_eq!(
        delivery_state(&p.a, packet.id).0,
        MessageStatus::OnNetwork as i64
    );
    let ack = match p.b.receive(&packet.encode(), "t", later + 2, &mut p.rng) {
        Ok(ReceiveOutcome::Message {
            ack,
            ephemeral: true,
            ..
        }) => ack,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        ephemeral_cols(&p.b, &p.a.fingerprint(), "brief"),
        (Some(60), None, Some(later + 2 + UNSEEN_CEILING_SECS))
    );
    let r =
        p.a.receive(&ack.encode(), "t", later + 3, &mut p.rng)
            .unwrap();
    assert!(matches!(r, ReceiveOutcome::AckReceived { .. }), "{r:?}");
    assert_eq!(
        delivery_state(&p.a, packet.id).0,
        MessageStatus::Received as i64
    );
    assert_eq!(outbox_row(&p.a, packet.id), None);
    assert!(p.a.deliveries_of(&[row], later + 3).unwrap().is_empty());
    assert!(p.a.message_delivery(row, later + 3).unwrap().is_none());
    p.a.take_delivery_changes();
    assert!(p.a.take_failed_notices().is_empty());
    assert_eq!(stored_rows(&p.a, "brief"), 0);
}

#[test]
fn expiry_erases_reactions_and_tombstones() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let sent = a
        .send_message(&bob, "e", None, Some(60), NOW, &mut rng)
        .unwrap();
    // The tablet gets the copy, not the "seen": shown there, it is seen.
    t.receive(&sent[1].encode(), "t", NOW, &mut rng).unwrap();
    let on_t = row_of(&t, &bob, "e");
    t.mark_seen(&[on_t], NOW, &mut rng).unwrap();
    deliver(&mut b, &sent[0], &mut rng);
    let react = b
        .set_reactions(row_of(&b, &alice, "e"), &emo(&["👍"]), NOW, &mut rng)
        .unwrap();
    deliver_each(&react, &mut [&mut a, &mut t], &mut rng);
    assert_eq!(reaction_rows(&a), 1);
    assert_eq!(reaction_rows(&t), 1);
    let id = message_id_of(&t, &bob, "e");
    for c in [&mut a, &mut t] {
        assert_eq!(c.expire_ephemeral(NOW + 60).unwrap().len(), 1);
        assert_eq!(reaction_rows(c), 0);
        assert!(is_tombstoned(c, id));
    }
    // A late copy of it (a new packet, same message, from the tablet: the
    // phone never received it, only the tombstone can refuse it).
    let copy = ExtContent::SyncMessage {
        to: bob,
        text: "e".into(),
        reply_to: None,
        ttl_secs: Some(60),
    }
    .to_body();
    let late = seal_body(&mut t, &send::Target::OwnDevices, &copy, id, &mut rng);
    let got = a
        .receive(&late[0].0.encode(), "t", NOW + 61, &mut rng)
        .unwrap();
    assert!(
        matches!(
            got,
            ReceiveOutcome::Synced {
                kind: SyncKind::Sent,
                ..
            }
        ),
        "{got:?}"
    );
    assert_eq!(stored_rows(&a, "e"), 0);
    // So is a late "seen" for it: nothing waits for it.
    let seen = seal_seen_pkt(
        &mut a,
        vec![SeenEntry {
            id,
            contact: bob,
            at: NOW,
        }],
        0x5b,
        &mut rng,
    );
    synced_seen(&t.receive(&seen.encode(), "t", NOW + 61, &mut rng).unwrap());
    assert_eq!(pending_seen_rows(&t), 0);
}

#[test]
fn expiry_sends_nothing() {
    let (_d, mut a, mut t, b, mut rng) = ephemeral_on_both(300);
    let bob = b.fingerprint();
    a.mark_seen(&[row_of(&a, &bob, "e")], NOW, &mut rng)
        .unwrap();
    let queued = |c: &mut Core| c.pending_outbox(NOW).unwrap().len();
    let (before_a, before_t) = (queued(&mut a), queued(&mut t));
    assert_eq!(a.expire_ephemeral(NOW + 300).unwrap().len(), 1);
    assert_eq!(t.expire_ephemeral(NOW + 604_800).unwrap().len(), 1);
    assert_eq!(queued(&mut a), before_a);
    assert_eq!(queued(&mut t), before_t);
    let deleted = |c: &Core| {
        count_events(c, |e| {
            matches!(
                e,
                TransparencyEvent::MessagesDeleted { .. } | TransparencyEvent::SyncSkipped { .. }
            )
        })
    };
    assert_eq!(deleted(&a), 0);
    assert_eq!(deleted(&t), 0);
}

#[test]
fn mark_seen_ignores_plain_and_already_seen() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let plain = b.send_text(&alice, "plain", NOW, &mut rng).unwrap();
    let eph = b
        .send_message(&alice, "e", None, Some(300), NOW, &mut rng)
        .unwrap();
    deliver_each(&plain, &mut [&mut a], &mut rng);
    deliver_each(&eph, &mut [&mut a], &mut rng);
    let (p_row, e_row) = (row_of(&a, &bob, "plain"), row_of(&a, &bob, "e"));
    assert!(
        a.mark_seen(&[p_row, 9_999], NOW, &mut rng)
            .unwrap()
            .is_empty()
    );
    assert_eq!(seen_cols(&a, &bob, "plain"), (None, None));
    let first = a.mark_seen(&[e_row, e_row], NOW + 1, &mut rng).unwrap();
    assert_eq!(first.len(), 1, "one entry, one packet");
    synced_seen(
        &t.receive(&first[0].encode(), "t", NOW + 1, &mut rng)
            .unwrap(),
    );
    // The tablet stores it for the message to come.
    assert_eq!(pending_seen_rows(&t), 1);
    // Already seen: nothing changes, nothing is sent.
    assert!(
        a.mark_seen(&[e_row], NOW + 50, &mut rng)
            .unwrap()
            .is_empty()
    );
    assert_eq!(seen_cols(&a, &bob, "e"), (Some(NOW + 1), Some(NOW + 301)));
    // Never shown and due (its ceiling passed): not marked.
    let unseen = b
        .send_message(&alice, "unseen", None, Some(300), NOW, &mut rng)
        .unwrap();
    deliver_each(&unseen, &mut [&mut a], &mut rng);
    let u_row = row_of(&a, &bob, "unseen");
    let ceiling = NOW + UNSEEN_CEILING_SECS;
    assert!(a.mark_seen(&[u_row], ceiling, &mut rng).unwrap().is_empty());
    assert_eq!(seen_cols(&a, &bob, "unseen"), (None, Some(ceiling)));
}

#[test]
fn mark_seen_without_another_device_stays_local() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let a = p.a.fingerprint();
    let out =
        p.b.send_message(&a, "e", None, Some(300), NOW, &mut p.rng)
            .unwrap();
    deliver(&mut p.a, &out[0], &mut p.rng);
    let row = row_of(&p.a, &b, "e");
    assert!(
        p.a.mark_seen(&[row], NOW + 3, &mut p.rng)
            .unwrap()
            .is_empty()
    );
    assert_eq!(seen_cols(&p.a, &b, "e"), (Some(NOW + 3), Some(NOW + 303)));
}

#[test]
fn next_expiry_is_the_earliest() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    assert_eq!(p.a.next_expiry().unwrap(), None);
    for (body, ttl) in [("e1", 300), ("e2", 60)] {
        let out =
            p.b.send_message(&a, body, None, Some(ttl), NOW, &mut p.rng)
                .unwrap();
        deliver(&mut p.a, &out[0], &mut p.rng);
    }
    assert_eq!(p.a.next_expiry().unwrap(), Some(NOW + 604_800));
    p.a.mark_seen(&[row_of(&p.a, &b, "e1")], NOW + 5, &mut p.rng)
        .unwrap();
    assert_eq!(p.a.next_expiry().unwrap(), Some(NOW + 305));
    p.a.mark_seen(&[row_of(&p.a, &b, "e2")], NOW + 10, &mut p.rng)
        .unwrap();
    assert_eq!(p.a.next_expiry().unwrap(), Some(NOW + 70));
    p.a.send_message(&b, "mine", None, Some(120), NOW, &mut p.rng)
        .unwrap();
    assert_eq!(p.a.next_expiry().unwrap(), Some(NOW + 70));
    p.a.expire_ephemeral(NOW + 70).unwrap();
    assert_eq!(p.a.next_expiry().unwrap(), Some(NOW + 120));
}

#[test]
fn expired_ephemeral_is_not_resent() {
    let mut p = settled_pair();
    let b = p.b.fingerprint();
    let sent =
        p.a.send_message(&b, "short", None, Some(60), NOW, &mut p.rng)
            .unwrap();
    assert!(p.a.drop_outbox_packet(&sent[0].encode(), NOW + 1).unwrap());
    let row = row_of(&p.a, &b, "short");
    assert_eq!(status_of(&p.a, &b, "short"), MessageStatus::NotDelivered);
    let outbox = p.a.pending_outbox(NOW + 60).unwrap().len();
    // Due, not swept yet: nothing is sealed again.
    assert_eq!(
        p.a.retry_message(row, NOW + 60, NetKind::Wifi, &mut p.rng),
        Err(CoreError::NothingToRetry)
    );
    assert_eq!(
        p.a.retry_all(&b, NOW + 60, NetKind::Wifi, &mut p.rng),
        Ok(crate::core::RetryAllReport::default())
    );
    assert_eq!(p.a.pending_outbox(NOW + 60).unwrap().len(), outbox);
    // Swept: the row is gone.
    p.a.expire_ephemeral(NOW + 60).unwrap();
    assert_eq!(
        p.a.retry_message(row, NOW + 60, NetKind::Wifi, &mut p.rng),
        Err(CoreError::NothingToRetry)
    );
    // Before it is due, the resend works.
    let other =
        p.a.send_message(&b, "other", None, Some(60), NOW + 100, &mut p.rng)
            .unwrap();
    assert!(
        p.a.drop_outbox_packet(&other[0].encode(), NOW + 101)
            .unwrap()
    );
    let again =
        p.a.retry_message(
            row_of(&p.a, &b, "other"),
            NOW + 102,
            NetKind::Wifi,
            &mut p.rng,
        )
        .unwrap();
    assert!(!again.is_empty());
}

#[test]
fn sync_seen_from_contact_is_refused() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let body = ExtContent::SyncSeen {
        seen: vec![SeenEntry {
            id: MessageId([1; 16]),
            contact: a,
            at: NOW,
        }],
    }
    .to_body();
    let out = seal_body(
        &mut p.b,
        &send::Target::Contact(a),
        &body,
        MessageId([0x64; 16]),
        &mut p.rng,
    );
    assert_eq!(reason(deliver(&mut p.a, &out[0].0, &mut p.rng)), NOT_MINE);
    assert_eq!(pending_seen_rows(&p.a), 0);
}

#[test]
fn history_export_skips_ephemerals() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let eph =
        p.b.send_message(&a, "eph", None, Some(300), NOW, &mut p.rng)
            .unwrap();
    deliver(&mut p.a, &eph[0], &mut p.rng);
    p.a.send_message(&b, "mine", None, Some(300), NOW, &mut p.rng)
        .unwrap();
    p.a.set_reactions(row_of(&p.a, &b, "eph"), &emo(&["👍"]), NOW, &mut p.rng)
        .unwrap();
    p.a.set_reactions(row_of(&p.a, &b, "y"), &emo(&["👍"]), NOW, &mut p.rng)
        .unwrap();
    let contacts = std::collections::HashSet::from([b]);
    let out = history::export(&p.a.store, &contacts).unwrap();
    let bodies: Vec<String> = out.entries.iter().map(|e| format!("{e:?}")).collect();
    // "x" (sent) and "y" (received): the plain messages only.
    assert_eq!(out.entries.len(), 2, "{bodies:?}");
    let eph_id = message_id_of(&p.a, &b, "eph");
    let y_id = message_id_of(&p.a, &b, "y");
    assert!(bodies.iter().all(|e| !e.contains(&format!("{eph_id:?}"))));
    assert_eq!(out.reactions.len(), 1);
    assert_eq!(out.reactions[0].target(), y_id);
}

// --- Task 4, fix 1: an erased message on the Pending screen.

/// The sorts of the "Synchronisation" section but receipts (Alice still
/// owes Bob one for "y"), with their packets and contacts, read at `now`.
fn sync_sorts(c: &mut Core, now: u64) -> Vec<(PendingKind, u32, Vec<Fingerprint>)> {
    c.pending_packets(now)
        .unwrap()
        .sync
        .into_iter()
        .filter(|s| s.kind != PendingKind::Ack)
        .map(|s| (s.kind, s.packets, s.contacts))
        .collect()
}

#[test]
fn erased_messages_are_pending_as_such() {
    // An ephemeral that is due (then erased) before it leaves.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    deposit_rescue_keys(&mut p.a, NOW);
    p.a.send_message(&bob, "brief", None, Some(60), NOW, &mut p.rng)
        .unwrap();
    let erased = vec![(PendingKind::ErasedMessage, 1, vec![bob])];
    for (now, sweep) in [(NOW + 60, false), (NOW + 61, true)] {
        if sweep {
            assert_eq!(p.a.expire_ephemeral(now).unwrap().len(), 1);
        }
        let pending = p.a.pending_packets(now).unwrap();
        assert!(pending.messages.is_empty(), "no row, no text");
        assert_eq!(sync_sorts(&mut p.a, now), erased, "swept: {sweep}");
        assert_eq!(pending.packets, p.a.pending_count(now).unwrap());
    }

    // A plain message deleted after a deposit was tried: it may still go.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    deposit_rescue_keys(&mut p.a, NOW);
    let sent = p.a.send_text(&bob, "tried", NOW, &mut p.rng).unwrap();
    p.a.record_deposit_tried(sent[0].id, NOW + 1).unwrap();
    p.a.delete_message(row_of(&p.a, &bob, "tried"), NOW + 2, &mut p.rng)
        .unwrap();
    assert!(outbox_row(&p.a, sent[0].id).is_some());
    let pending = p.a.pending_packets(NOW + 3).unwrap();
    assert!(pending.messages.is_empty());
    assert_eq!(sync_sorts(&mut p.a, NOW + 3), erased);
}

// --- Final review fixes: a "seen" from another device, a message born due.

/// A "seen" from another of my devices changes the countdown of a row this
/// device shows: the row is noted (`take_delivery_changes`) so the open
/// conversation reloads. A repeat that lowers nothing notes nothing.
#[test]
fn sync_seen_notes_the_row_it_changes() {
    let (_d, mut a, mut t, b, mut rng) = ephemeral_on_both(300);
    let bob = b.fingerprint();
    let on_t = row_of(&t, &bob, "e");
    t.take_delivery_changes();
    let pkts = a
        .mark_seen(&[row_of(&a, &bob, "e")], NOW + 10, &mut rng)
        .unwrap();
    for p in &pkts {
        synced_seen(&t.receive(&p.encode(), "t", NOW + 10, &mut rng).unwrap());
    }
    assert_eq!(t.take_delivery_changes(), vec![(bob, on_t)]);

    // The same date again (or a later one) lowers nothing.
    let id = message_id_of(&t, &bob, "e");
    let again = seal_seen_pkt(
        &mut a,
        vec![SeenEntry {
            id,
            contact: bob,
            at: NOW + 40,
        }],
        0x57,
        &mut rng,
    );
    synced_seen(&t.receive(&again.encode(), "t", NOW + 50, &mut rng).unwrap());
    assert!(t.take_delivery_changes().is_empty());
}

/// An ephemeral whose earlier "seen" (from another of my devices) already
/// ran out when it arrives is never shown nor notified: acked, erased and
/// tombstoned at once, as the sweep would.
#[test]
fn message_born_due_is_not_surfaced() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let sent = b
        .send_message(&alice, "gone", None, Some(60), NOW, &mut rng)
        .unwrap();
    deliver_each(&sent, &mut [&mut a], &mut rng);
    let pkts = a
        .mark_seen(&[row_of(&a, &bob, "gone")], NOW + 1, &mut rng)
        .unwrap();
    for p in &pkts {
        synced_seen(&t.receive(&p.encode(), "t", NOW + 1, &mut rng).unwrap());
    }
    assert_eq!(pending_seen_rows(&t), 1);
    let id = message_id_of(&a, &bob, "gone");
    let mut opened = 0;
    for p in &sent {
        let got = t.receive(&p.encode(), "t", NOW + 100, &mut rng).unwrap();
        if matches!(got, ReceiveOutcome::NotForUs) {
            continue;
        }
        assert!(matches!(got, ReceiveOutcome::Ignored), "born due: {got:?}");
        assert_eq!(acks_for(&mut t, p), 1, "acked all the same");
        opened += 1;
    }
    assert_eq!(opened, 1);
    assert_eq!(stored_rows(&t, "gone"), 0, "erased at once");
    assert!(is_tombstoned(&t, id));
    assert_eq!(pending_seen_rows(&t), 0);
    assert!(t.expire_ephemeral(NOW + 100).unwrap().is_empty());
    // A resend is a plain duplicate: nothing to wake for.
    for p in &sent {
        let again = t.receive(&p.encode(), "t", NOW + 101, &mut rng).unwrap();
        assert!(
            matches!(again, ReceiveOutcome::Duplicate | ReceiveOutcome::NotForUs),
            "{again:?}"
        );
    }
}

// --- Contact requests, task 3: sending and resending an invite.

/// Bob (admin, linked to his tablet) and Alice, who added Bob's card (two
/// devices) without inviting him yet.
fn alice_and_bob_with_tablet() -> (TempDir, TempDir, Core, Core, Core, StdRng) {
    let (db, b, bt, rng) = linked();
    let (da, mut a) = party("a", 9);
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut StdRng::seed_from_u64(3),
    )
    .unwrap();
    (da, db, a, b, bt, rng)
}

fn count_table(c: &Core, table: &str) -> i64 {
    c.store
        .conn()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn invite_seals_one_initial_per_device_in_tier_l() {
    let (_da, _db, mut a, b, bt, mut rng) = alice_and_bob_with_tablet();
    let bob = b.fingerprint();
    let messages_before = count_table(&a, "messages");
    let out = a.invite(&bob, NOW, &mut rng).unwrap();
    // Alice has no other device: only Bob's two devices, three packets each,
    // all of tier L.
    assert_eq!(out.len(), 6);
    let intros: Vec<_> = [&b, &bt]
        .iter()
        .map(|c| own_intro_mailbox(c, day_of(NOW)).unwrap())
        .collect();
    for triple in out.chunks(3) {
        let [first, card, padding] = triple else {
            unreachable!()
        };
        assert_eq!(first.kind, Kind::Message);
        for p in triple {
            assert_eq!(p.tier, Tier::L);
        }
        assert!(matches!(
            parse_wire(&padding.payload).unwrap(),
            Wire::Normal { .. }
        ));
        assert_eq!(padding.mailbox, first.mailbox);
        assert!(matches!(
            parse_wire(&first.payload).unwrap(),
            Wire::Initial { .. }
        ));
        assert!(matches!(
            parse_wire(&card.payload).unwrap(),
            Wire::Normal { .. }
        ));
        assert!(intros.contains(&first.mailbox));
        assert_eq!(card.mailbox, first.mailbox);
        // A delivery each (an ack is recognised); the first packet is the
        // invite's.
        assert!(a.store.is_my_packet(first.id).unwrap());
        assert!(a.store.is_my_packet(card.id).unwrap());
        assert_eq!(
            requests::invite_packet_fp(&a.store, first.id).unwrap(),
            Some(bob)
        );
        assert_eq!(requests::invite_packet_fp(&a.store, card.id).unwrap(), None);
    }
    assert_ne!(out[0].mailbox, out[3].mailbox);
    // No conversation row for an invite.
    assert_eq!(count_table(&a, "messages"), messages_before);
    assert_eq!(
        requests::get_invite(&a.store, bob).unwrap(),
        Some(requests::InviteRow {
            at: NOW,
            accepted_at: None,
            message_id: invite_resends(&a, bob)
                .0
                .map(|v| MessageId(v.try_into().unwrap())),
            auto_resends: 0
        })
    );
    assert!(invite_resends(&a, bob).0.is_some());
    assert_eq!(
        count_events(&a, |e| matches!(
            e,
            TransparencyEvent::InviteSent { contact } if *contact == bob
        )),
        1
    );
}

#[test]
fn invite_refuses_an_unknown_or_blocked_contact() {
    let (_da, _db, mut a, b, _bt, mut rng) = alice_and_bob_with_tablet();
    let stranger = Fingerprint([9; 32]);
    assert!(matches!(
        a.invite(&stranger, NOW, &mut rng),
        Err(CoreError::UnknownContact)
    ));
    a.block_contact(&b.fingerprint(), NOW, &mut rng).unwrap();
    assert!(matches!(
        a.invite(&b.fingerprint(), NOW, &mut rng),
        Err(CoreError::ContactBlocked)
    ));
    assert_eq!(count_table(&a, "invites"), 0);
    assert_eq!(count_table(&a, "invite_packets"), 0);
}

#[test]
fn invite_twice_within_24h_is_too_soon() {
    let (_da, _db, mut a, b, _bt, mut rng) = alice_and_bob_with_tablet();
    let bob = b.fingerprint();
    assert_eq!(a.invite(&bob, NOW, &mut rng).unwrap().len(), 6);
    let packets = count_table(&a, "invite_packets");
    assert!(matches!(
        a.invite(&bob, NOW + 86_399, &mut rng),
        Err(CoreError::TooSoon { retry_at }) if retry_at == NOW + 86_400
    ));
    // Nothing written by the refused resend.
    assert_eq!(count_table(&a, "invite_packets"), packets);
    // A resend in the same pending sessions: one more Initial per device.
    let again = a.invite(&bob, NOW + 86_400, &mut rng).unwrap();
    assert_eq!(again.len(), 6);
    for pair in again.chunks(3) {
        assert!(matches!(
            parse_wire(&pair[0].payload).unwrap(),
            Wire::Initial { .. }
        ));
        assert!(matches!(
            parse_wire(&pair[1].payload).unwrap(),
            Wire::Normal { .. }
        ));
    }
    assert_eq!(
        requests::get_invite(&a.store, bob).unwrap().unwrap().at,
        NOW + 86_400
    );
    assert_eq!(a.store.all_sessions().unwrap().len(), 2);
}

#[test]
fn invite_cap_survives_remove_and_readd() {
    let (_da, _db, mut a, b, _bt, mut rng) = alice_and_bob_with_tablet();
    let bob = b.fingerprint();
    a.invite(&bob, NOW, &mut rng).unwrap();
    a.remove_contact(&bob, NOW + 5, &mut rng).unwrap();
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW + 6,
        &mut rng,
    )
    .unwrap();
    assert!(matches!(
        a.invite(&bob, NOW + 10, &mut rng),
        Err(CoreError::TooSoon { retry_at }) if retry_at == NOW + 86_400
    ));
}

#[test]
fn invite_cap_is_shared_by_my_devices() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, b) = party("b", 9);
    let card = b.contact_card("Bob").unwrap();
    a.add_contact(&card, Some("bob"), NOW, &mut rng).unwrap();
    t.add_contact(&card, Some("bob"), NOW, &mut rng).unwrap();
    let out = a.invite(&b.fingerprint(), NOW, &mut rng).unwrap();
    // Bob's device (the invite, its card and padding), then the
    // `SyncInvite` for the tablet.
    assert_eq!(out.len(), 4);
    assert_eq!(out[0].mailbox, own_intro_mailbox(&b, day_of(NOW)).unwrap());
    let got = t.receive(&out[3].encode(), "t", NOW, &mut rng).unwrap();
    assert!(
        !matches!(got, ReceiveOutcome::Quarantined { .. }),
        "{got:?}"
    );
    assert_eq!(
        count_events(&t, |e| matches!(
            e,
            TransparencyEvent::SyncApplied {
                kind: SyncKind::Contact
            }
        )),
        1
    );
    assert_eq!(
        requests::get_invite(&t.store, b.fingerprint())
            .unwrap()
            .unwrap()
            .at,
        NOW
    );
    assert!(matches!(
        t.invite(&b.fingerprint(), NOW + 10, &mut rng),
        Err(CoreError::TooSoon { retry_at }) if retry_at == NOW + 86_400
    ));
}

#[test]
fn sync_invite_keeps_the_latest_date() {
    let (_d, mut a, mut t, mut rng) = linked();
    let bob = Fingerprint([5; 32]);
    let seal = |a: &mut Core, at: u64, id: u8, rng: &mut StdRng| {
        let body = ExtContent::SyncInvite { to: bob, at }.to_body();
        seal_body(
            a,
            &send::Target::OwnDevices,
            &body,
            MessageId([id; 16]),
            rng,
        )
        .remove(0)
        .0
    };
    let newer = seal(&mut a, NOW + 50, 1, &mut rng);
    let older = seal(&mut a, NOW + 20, 2, &mut rng);
    t.receive(&newer.encode(), "t", NOW, &mut rng).unwrap();
    t.receive(&older.encode(), "t", NOW, &mut rng).unwrap();
    // No contact needed: the cap outlives the contact.
    assert_eq!(
        requests::get_invite(&t.store, bob).unwrap().unwrap().at,
        NOW + 50
    );
}

#[test]
fn sync_invite_from_a_contact_is_not_mine() {
    let mut p = pair();
    let body = ExtContent::SyncInvite {
        to: Fingerprint([5; 32]),
        at: NOW,
    }
    .to_body();
    let bob = p.b.fingerprint();
    let pkt = seal_body(
        &mut p.a,
        &send::Target::Contact(bob),
        &body,
        MessageId([3; 16]),
        &mut p.rng,
    )
    .remove(0)
    .0;
    let got = p.b.receive(&pkt.encode(), "t", NOW, &mut p.rng).unwrap();
    assert_eq!(reason(got), sync::R_NOT_MINE);
    assert_eq!(count_table(&p.b, "invites"), 0);
}

/// Bob, who still has Alice as a contact, invites her after she removed him:
/// every device answered long ago, so the invite opens a new session with each
/// (a fresh Initial, the only kind she can still read).
fn bob_reinvites_after_removal(p: &mut Pair, at: u64) -> InvitePackets {
    let alice = p.a.fingerprint();
    p.a.remove_contact(&p.b.fingerprint(), NOW + 1, &mut p.rng)
        .unwrap();
    let out = p.b.invite(&alice, at, &mut p.rng).unwrap();
    assert_eq!(out.len(), 3);
    let mut out = out.into_iter();
    let invite = InvitePackets {
        first: out.next().unwrap(),
        card: out.next().unwrap(),
        padding: out.next().unwrap(),
    };
    assert!(matches!(
        parse_wire(&invite.payload).unwrap(),
        Wire::Initial { .. }
    ));
    assert_eq!(invite.mailbox, own_intro_mailbox(&p.a, day_of(at)).unwrap());
    invite
}

#[test]
fn reinvite_after_removal_reaches_the_remover_as_a_request() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let at = NOW + 10;
    let invite = bob_reinvites_after_removal(&mut p, at);
    assert_eq!(
        p.b.invite_state(&alice, at).unwrap(),
        InviteState::Sent { at }
    );
    let got = invite.deliver(&mut p.a, at, &mut p.rng);
    assert_eq!(request_outcome(got).0, bob);
    // Written before she accepts: it rides the new session too, and waits
    // with the request.
    let early = p.b.send_text(&alice, "early", at + 1, &mut p.rng).unwrap();
    assert_eq!(early.len(), 1);
    assert_eq!(
        reason(
            p.a.receive(&early[0].encode(), "t", at + 1, &mut p.rng)
                .unwrap()
        ),
        R_PENDING_REQUEST
    );
    let accepted = p.a.accept_request(&bob, None, at + 20, &mut p.rng).unwrap();
    assert!(
        accepted
            .replayed
            .iter()
            .any(|o| matches!(o, ReceiveOutcome::Message { .. })),
        "{:?}",
        accepted.replayed
    );
    for pkt in &accepted.packets {
        p.b.receive(&pkt.encode(), "t", at + 30, &mut p.rng)
            .unwrap();
    }
    assert_eq!(
        p.b.invite_state(&alice, at + 30).unwrap(),
        InviteState::Accepted { at: at + 30 }
    );
    // From then on Bob writes in the new session, answered.
    let next = p.b.send_text(&alice, "again", at + 40, &mut p.rng).unwrap();
    assert!(matches!(
        parse_wire(&next[0].payload).unwrap(),
        Wire::Normal { .. }
    ));
    let got =
        p.a.receive(&next[0].encode(), "t", at + 40, &mut p.rng)
            .unwrap();
    assert!(matches!(got, ReceiveOutcome::Message { .. }), "{got:?}");
}

#[test]
fn reinvite_after_removal_works_from_the_first_inviter() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(invite.deliver(&mut b, NOW, &mut rng));
    let accepted = b.accept_request(&alice, None, NOW + 10, &mut rng).unwrap();
    a.receive(&accepted.packets[0].encode(), "t", NOW + 10, &mut rng)
        .unwrap();
    b.remove_contact(&alice, NOW + 20, &mut rng).unwrap();
    // Within 24 hours of her first invite: refused, nothing written.
    let packets = count_table(&a, "invite_packets");
    assert!(matches!(
        a.invite(&bob, NOW + 30, &mut rng),
        Err(CoreError::TooSoon { retry_at }) if retry_at == NOW + 86_400
    ));
    assert_eq!(count_table(&a, "invite_packets"), packets);
    assert_eq!(
        a.invite_state(&bob, NOW + 30).unwrap(),
        InviteState::Accepted { at: NOW + 10 }
    );
    // A second Initial on the same key packet of Bob's card.
    let later = NOW + 86_400;
    let again = invite_one(&mut a, bob, later, &mut rng);
    assert_eq!(
        a.invite_state(&bob, later).unwrap(),
        InviteState::Sent { at: later }
    );
    let got = again.deliver(&mut b, later, &mut rng);
    assert_eq!(request_outcome(got).0, alice);
}

#[test]
fn reinvite_after_removal_keeps_the_24h_cap() {
    let mut p = pair();
    let alice = p.a.fingerprint();
    let at = NOW + 10;
    bob_reinvites_after_removal(&mut p, at);
    let sessions = p.b.store.all_sessions().unwrap().len();
    assert!(matches!(
        p.b.invite(&alice, at + 86_399, &mut p.rng),
        Err(CoreError::TooSoon { retry_at }) if retry_at == at + 86_400
    ));
    // The resend is the next message of the new pending session.
    let again = p.b.invite(&alice, at + 86_400, &mut p.rng).unwrap();
    assert_eq!(again.len(), 3);
    assert!(matches!(
        parse_wire(&again[0].payload).unwrap(),
        Wire::Initial { .. }
    ));
    assert_eq!(p.b.store.all_sessions().unwrap().len(), sessions);
}

#[test]
fn reinvite_cycles_keep_the_session_cap() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    for (i, at) in [NOW + 10, NOW + 10 + 86_400].into_iter().enumerate() {
        if i > 0 {
            p.a.remove_contact(&bob, at - 5, &mut p.rng).unwrap();
        }
        let out = if i == 0 {
            let invite = bob_reinvites_after_removal(&mut p, at);
            vec![invite.first, invite.card, invite.padding]
        } else {
            p.b.invite(&alice, at, &mut p.rng).unwrap()
        };
        assert_eq!(out.len(), 3);
        let got = deliver_seq(&mut p.a, &out, at, &mut p.rng);
        assert_eq!(request_outcome(got).0, bob);
        let accepted = p.a.accept_request(&bob, None, at + 20, &mut p.rng).unwrap();
        for pkt in &accepted.packets {
            p.b.receive(&pkt.encode(), "t", at + 30, &mut p.rng)
                .unwrap();
        }
        let text = p.b.send_text(&alice, "hi", at + 40, &mut p.rng).unwrap();
        let got =
            p.a.receive(&text[0].encode(), "t", at + 40, &mut p.rng)
                .unwrap();
        assert!(matches!(got, ReceiveOutcome::Message { .. }), "{got:?}");
        // Bob keeps at most two sessions with her device.
        assert_eq!(p.b.store.all_sessions().unwrap().len(), 2);
    }
}

#[test]
fn reinvite_of_a_contact_who_kept_me_is_harmless() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let at = NOW + 10;
    let out = p.b.invite(&alice, at, &mut p.rng).unwrap();
    assert_eq!(out.len(), 3);
    // The invite and its card, both read in the session the first opens:
    // known kinds without effect.
    for pkt in &out {
        let got = p.a.receive(&pkt.encode(), "t", at, &mut p.rng).unwrap();
        assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    }
    assert!(requests::get_request(&p.a.store, bob).unwrap().is_none());
    // Her ack tells Bob she knows him.
    let acks = acks_of(&mut p.a, at);
    let ack = acks.iter().find(|k| k.mailbox == out[0].mailbox).unwrap();
    p.b.receive(&ack.encode(), "t", at + 5, &mut p.rng).unwrap();
    assert_eq!(
        p.b.invite_state(&alice, at + 5).unwrap(),
        InviteState::Accepted { at: at + 5 }
    );
    // Both ways still work.
    let to_a = p.b.send_text(&alice, "b", at + 6, &mut p.rng).unwrap();
    let got =
        p.a.receive(&to_a[0].encode(), "t", at + 6, &mut p.rng)
            .unwrap();
    assert!(matches!(got, ReceiveOutcome::Message { .. }), "{got:?}");
    let to_b = p.a.send_text(&bob, "a", at + 7, &mut p.rng).unwrap();
    let got =
        p.b.receive(&to_b[0].encode(), "t", at + 7, &mut p.rng)
            .unwrap();
    assert!(matches!(got, ReceiveOutcome::Message { .. }), "{got:?}");
}

// --- Invitation state on my other devices after a re-invite (#113).

/// Alice (one device) and Bob (`b`, linked to his tablet `bt`), each the
/// other's contact on every device. Bob invited her at `NOW` from `b`, the
/// tablet got the copy, and a message from her made the invite `Accepted`
/// on both of Bob's devices.
fn alice_accepted_bob_and_tablet() -> (TempDir, TempDir, Core, Core, Core, StdRng) {
    let (da, db, mut a, mut b, mut bt, mut rng) = alice_and_bob_with_tablet();
    let alice = a.fingerprint();
    let card = a.contact_card("Alice").unwrap();
    b.add_contact(&card, Some("alice"), NOW, &mut rng).unwrap();
    bt.add_contact(&card, Some("alice"), NOW, &mut rng).unwrap();
    let out = b.invite(&alice, NOW, &mut rng).unwrap();
    for p in &out {
        a.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
        bt.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
    }
    let hi = a
        .send_text(&b.fingerprint(), "hi", NOW + 1, &mut rng)
        .unwrap();
    for p in &hi {
        b.receive(&p.encode(), "t", NOW + 1, &mut rng).unwrap();
        bt.receive(&p.encode(), "t", NOW + 1, &mut rng).unwrap();
    }
    for c in [&b, &bt] {
        assert_eq!(
            c.invite_state(&alice, NOW + 1).unwrap(),
            InviteState::Accepted { at: NOW + 1 }
        );
    }
    (da, db, a, b, bt, rng)
}

/// What `c` queued since `before` (`pending_outbox`), acks left out.
fn new_copies_since(c: &mut Core, before: &[Vec<u8>], now: u64) -> Vec<Packet> {
    c.pending_outbox(now)
        .unwrap()
        .into_iter()
        .filter(|b| !before.contains(b))
        .map(|b| Packet::decode(&b).unwrap())
        .filter(|p| p.kind != Kind::Ack)
        .collect()
}

#[test]
fn reinvite_after_removal_moves_my_other_devices_back_to_sent() {
    let (_da, _db, mut a, mut b, mut bt, mut rng) = alice_accepted_bob_and_tablet();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    a.remove_contact(&bob, NOW + 2, &mut rng).unwrap();
    let later = NOW + 86_400;
    let out = b.invite(&alice, later, &mut rng).unwrap();
    // Alice's device (the invite, its card and padding), then the copy for
    // the tablet.
    assert_eq!(out.len(), 4);
    let got = bt.receive(&out[3].encode(), "t", later, &mut rng).unwrap();
    assert!(
        !matches!(got, ReceiveOutcome::Quarantined { .. }),
        "{got:?}"
    );
    for c in [&b, &bt] {
        assert_eq!(
            c.invite_state(&alice, later).unwrap(),
            InviteState::Sent { at: later }
        );
    }
    // She accepts: her answer reaches both of Bob's devices.
    request_outcome(deliver_seq(&mut a, &out[..3], later, &mut rng));
    let accepted = a.accept_request(&bob, None, later + 20, &mut rng).unwrap();
    for pkt in &accepted.packets {
        b.receive(&pkt.encode(), "t", later + 30, &mut rng).unwrap();
        bt.receive(&pkt.encode(), "t", later + 30, &mut rng)
            .unwrap();
    }
    for c in [&b, &bt] {
        assert_eq!(
            c.invite_state(&alice, later + 30).unwrap(),
            InviteState::Accepted { at: later + 30 }
        );
    }
}

#[test]
fn reinvite_of_a_contact_who_kept_me_is_accepted_on_my_other_devices() {
    let (_da, _db, mut a, mut b, mut bt, mut rng) = alice_accepted_bob_and_tablet();
    let alice = a.fingerprint();
    let later = NOW + 86_400;
    let out = b.invite(&alice, later, &mut rng).unwrap();
    assert_eq!(out.len(), 4);
    bt.receive(&out[3].encode(), "t", later, &mut rng).unwrap();
    assert_eq!(
        bt.invite_state(&alice, later).unwrap(),
        InviteState::Sent { at: later }
    );
    // She still knows Bob: she only acks, and only the inviting device
    // hears it. It tells the tablet.
    for p in &out[..3] {
        a.receive(&p.encode(), "t", later, &mut rng).unwrap();
    }
    let ack = acks_of(&mut a, later)
        .into_iter()
        .find(|k| k.mailbox == out[0].mailbox)
        .unwrap();
    let before = b.pending_outbox(later).unwrap();
    b.receive(&ack.encode(), "t", later + 5, &mut rng).unwrap();
    let copies = new_copies_since(&mut b, &before, later + 5);
    assert_eq!(copies.len(), 1);
    bt.receive(&copies[0].encode(), "t", later + 6, &mut rng)
        .unwrap();
    for c in [&b, &bt] {
        assert_eq!(
            c.invite_state(&alice, later + 6).unwrap(),
            InviteState::Accepted { at: later + 5 }
        );
    }
    // A second ack of the same invite tells nobody again.
    let before = b.pending_outbox(later + 7).unwrap();
    b.receive(&ack.encode(), "t", later + 7, &mut rng).unwrap();
    assert!(new_copies_since(&mut b, &before, later + 7).is_empty());
}

#[test]
fn reinvite_accepted_before_its_reset_reaches_my_other_device() {
    // The tablet still holds the acceptance of the first invite.
    let (_da, _db, mut a, mut b, mut bt, mut rng) = alice_accepted_bob_and_tablet();
    let alice = a.fingerprint();
    let later = NOW + 86_400;
    let out = b.invite(&alice, later, &mut rng).unwrap();
    assert_eq!(out.len(), 4);
    for p in &out[..3] {
        a.receive(&p.encode(), "t", later, &mut rng).unwrap();
    }
    let ack = acks_of(&mut a, later)
        .into_iter()
        .find(|k| k.mailbox == out[0].mailbox)
        .unwrap();
    let before = b.pending_outbox(later).unwrap();
    b.receive(&ack.encode(), "t", later + 5, &mut rng).unwrap();
    let copies = new_copies_since(&mut b, &before, later + 5);
    assert_eq!(copies.len(), 1);
    // The tablet gets the acceptance first, then the reset of the
    // re-invite: it shows what the inviting device shows.
    bt.receive(&copies[0].encode(), "t", later + 6, &mut rng)
        .unwrap();
    bt.receive(&out[3].encode(), "t", later + 7, &mut rng)
        .unwrap();
    for c in [&b, &bt] {
        assert_eq!(
            c.invite_state(&alice, later + 7).unwrap(),
            InviteState::Accepted { at: later + 5 }
        );
    }
}

#[test]
fn reinvite_answered_by_a_message_reaches_my_other_device() {
    let (_da, _db, mut a, mut b, mut bt, mut rng) = alice_accepted_bob_and_tablet();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let later = NOW + 86_400;
    let out = b.invite(&alice, later, &mut rng).unwrap();
    assert_eq!(out.len(), 4);
    // She writes before her device reads the invite. The tablet gets her
    // message before the copy of the invite, which forgets the acceptance.
    let hi = a
        .send_text(&bob, "still here", later + 1, &mut rng)
        .unwrap();
    for p in &hi {
        bt.receive(&p.encode(), "t", later + 2, &mut rng).unwrap();
    }
    bt.receive(&out[3].encode(), "t", later + 3, &mut rng)
        .unwrap();
    assert_eq!(
        bt.invite_state(&alice, later + 3).unwrap(),
        InviteState::Sent { at: later }
    );
    // The inviting device learns the answer from her message, not from an
    // ack, and tells the tablet.
    let before = b.pending_outbox(later + 4).unwrap();
    for p in &hi {
        b.receive(&p.encode(), "t", later + 4, &mut rng).unwrap();
    }
    let copies = new_copies_since(&mut b, &before, later + 4);
    assert_eq!(copies.len(), 1);
    bt.receive(&copies[0].encode(), "t", later + 5, &mut rng)
        .unwrap();
    for c in [&b, &bt] {
        assert_eq!(
            c.invite_state(&alice, later + 5).unwrap(),
            InviteState::Accepted { at: later + 4 }
        );
    }
}

/// Seals a `SyncInviteState` for `bob` from `a` and has `t` receive it.
fn deliver_invite_state(
    a: &mut Core,
    t: &mut Core,
    id: u8,
    bob: Fingerprint,
    at: u64,
    accepted: Option<u64>,
    rng: &mut StdRng,
) {
    let body = ExtContent::SyncInviteState {
        to: bob,
        at,
        accepted,
    }
    .to_body();
    let pkt = seal_body(
        a,
        &send::Target::OwnDevices,
        &body,
        MessageId([id; 16]),
        rng,
    )
    .remove(0)
    .0;
    let got = t.receive(&pkt.encode(), "t", NOW, rng).unwrap();
    assert!(
        !matches!(got, ReceiveOutcome::Quarantined { .. }),
        "{got:?}"
    );
}

#[test]
fn sync_invite_state_merges_by_invite_date() {
    let (_d, mut a, mut t, mut rng) = linked();
    let bob = Fingerprint([5; 32]);
    let state = |t: &Core| t.invite_state(&bob, NOW).unwrap();
    // The acceptance of an invite may come before its reset: it stays.
    deliver_invite_state(&mut a, &mut t, 1, bob, NOW - 100, Some(NOW - 50), &mut rng);
    deliver_invite_state(&mut a, &mut t, 2, bob, NOW - 100, None, &mut rng);
    assert_eq!(state(&t), InviteState::Accepted { at: NOW - 50 });
    // A newer invite forgets an acceptance learned before it.
    deliver_invite_state(&mut a, &mut t, 3, bob, NOW - 10, None, &mut rng);
    assert_eq!(state(&t), InviteState::Sent { at: NOW - 10 });
    // An older one changes nothing.
    deliver_invite_state(&mut a, &mut t, 4, bob, NOW - 100, Some(NOW - 50), &mut rng);
    assert_eq!(state(&t), InviteState::Sent { at: NOW - 10 });
    deliver_invite_state(&mut a, &mut t, 5, bob, NOW - 5, Some(NOW - 2), &mut rng);
    assert_eq!(state(&t), InviteState::Accepted { at: NOW - 2 });
    deliver_invite_state(&mut a, &mut t, 6, bob, NOW - 10, None, &mut rng);
    assert_eq!(state(&t), InviteState::Accepted { at: NOW - 2 });
}

#[test]
fn sync_invite_state_keeps_an_acceptance_learned_after_the_reinvite() {
    let (_d, mut a, mut t, mut rng) = linked();
    let bob = Fingerprint([5; 32]);
    t.store
        .transaction(|tx| {
            requests::put_invite_at(tx, bob, NOW - 100)?;
            requests::set_invite_accepted(tx, bob, NOW - 5)
        })
        .unwrap();
    // My other device re-invited at `NOW - 10`; Bob's answer reached this
    // one first.
    deliver_invite_state(&mut a, &mut t, 1, bob, NOW - 10, None, &mut rng);
    assert_eq!(
        t.invite_state(&bob, NOW).unwrap(),
        InviteState::Accepted { at: NOW - 5 }
    );
}

// --- Contact requests, task 5: receiving an invite from an unknown sender.

/// Alice (display name "Alice") added Bob; Bob does not know her.
fn alice_knows_bob() -> (TempDir, Core, TempDir, Core, StdRng) {
    let (da, mut a) = party("a", 1);
    let (db, b) = party("b", 2);
    a.contact_card("Alice").unwrap();
    a.add_contact(
        &b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut StdRng::seed_from_u64(0),
    )
    .unwrap();
    (da, a, db, b, StdRng::seed_from_u64(8))
}

/// The two packets of an invite for Bob's single device: its first packet
/// and the card that follows.
fn invite_one(a: &mut Core, bob: Fingerprint, at: u64, rng: &mut StdRng) -> InvitePackets {
    let mut out = a.invite(&bob, at, rng).unwrap().into_iter();
    let packets = InvitePackets {
        first: out.next().unwrap(),
        card: out.next().unwrap(),
        padding: out.next().unwrap(),
    };
    // What follows is for my other devices.
    for p in out {
        assert!(
            requests::invite_packet_fp(&a.store, p.id)
                .unwrap()
                .is_none()
        );
    }
    packets
}

/// An invitation carrying `card`, sealed by `from` for `to` under
/// `message_id` (no 24-hour cap: forged below the public API): its first
/// packet (`ContactRequest`, the card's hash) and the card that follows,
/// with `hash` announced instead of the card's when given.
fn sealed_invite_with(
    from: &mut Core,
    to: Fingerprint,
    card: ContactCard,
    hash: Option<[u8; 32]>,
    message_id: u8,
    rng: &mut StdRng,
) -> InvitePackets {
    let first = ExtContent::ContactRequest {
        card_hash: hash.unwrap_or_else(|| crate::content::card_hash(&card)),
    }
    .to_body();
    let follow = [
        (
            ExtContent::ContactRequestCard {
                card: Box::new(card),
            }
            .to_body(),
            MessageId([message_id ^ 0x80; 16]),
        ),
        (
            ExtContent::Padding.to_body(),
            MessageId([message_id ^ 0x40; 16]),
        ),
    ];
    let Core { store, device, .. } = from;
    let mut sealed = store
        .transaction(|tx| {
            send::seal_split(
                tx,
                device,
                &send::Target::Contact(to),
                &first,
                MessageId([message_id; 16]),
                &follow,
                send::SealTime::at(NOW),
                rng,
            )
        })
        .unwrap();
    let s = sealed.remove(0);
    let mut follow = s.follow.into_iter();
    InvitePackets {
        first: s.packet,
        card: follow.next().unwrap(),
        padding: follow.next().unwrap(),
    }
}

fn sealed_invite(
    from: &mut Core,
    to: Fingerprint,
    card: ContactCard,
    message_id: u8,
    rng: &mut StdRng,
) -> InvitePackets {
    sealed_invite_with(from, to, card, None, message_id, rng)
}

/// The three packets of an invitation (the first, the card, the padding);
/// reads as its first.
struct InvitePackets {
    first: Packet,
    card: Packet,
    padding: Packet,
}

impl core::ops::Deref for InvitePackets {
    type Target = Packet;
    fn deref(&self) -> &Packet {
        &self.first
    }
}

/// Delivers `packets` to `to` at `at`, in order: the last outcome that is
/// not `Ignored` (an invitation's padding is), `Ignored` if all are.
fn deliver_seq(to: &mut Core, packets: &[Packet], at: u64, rng: &mut StdRng) -> ReceiveOutcome {
    assert!(!packets.is_empty());
    let mut out = ReceiveOutcome::Ignored;
    for p in packets {
        let got = to.receive(&p.encode(), "t", at, rng).unwrap();
        if !matches!(got, ReceiveOutcome::Ignored) {
            out = got;
        }
    }
    out
}

/// The invitation among `packets` for the device of `mailbox`: its first
/// packet and the card that follows, in that mailbox.
fn invite_in(packets: &[Packet], mailbox: crate::packet::MailboxId) -> InvitePackets {
    let mut mine = packets.iter().filter(|p| p.mailbox == mailbox).cloned();
    InvitePackets {
        first: mine.next().unwrap(),
        card: mine.next().unwrap(),
        padding: mine.next().unwrap(),
    }
}

impl InvitePackets {
    /// Delivers the three packets to `to` at `at`: the outcome of the
    /// card's (the padding's is checked: dropped or acked, nothing shown).
    fn deliver(&self, to: &mut Core, at: u64, rng: &mut StdRng) -> ReceiveOutcome {
        to.receive(&self.first.encode(), "t", at, rng).unwrap();
        let card = to.receive(&self.card.encode(), "t", at, rng).unwrap();
        let padding = to.receive(&self.padding.encode(), "t", at, rng).unwrap();
        assert!(
            matches!(
                padding,
                ReceiveOutcome::Ignored
                    | ReceiveOutcome::Duplicate
                    | ReceiveOutcome::Quarantined { .. }
            ),
            "{padding:?}"
        );
        card
    }

    fn packets(&self) -> [&Packet; 3] {
        [&self.first, &self.card, &self.padding]
    }
}

fn request_outcome(o: ReceiveOutcome) -> (Fingerprint, bool, bool) {
    match o {
        ReceiveOutcome::ContactRequest {
            contact,
            resent,
            notify,
        } => (contact, resent, notify),
        other => panic!("ContactRequest expected, got {other:?}"),
    }
}

fn held_messages(c: &Core, fp: Fingerprint) -> usize {
    requests::list_pending_by_fp(&c.store, fp)
        .unwrap()
        .iter()
        .filter(|p| !p.invite)
        .count()
}

#[test]
fn invitation_creates_request_without_session_or_ack() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let outbox_before = b.pending_outbox(NOW).unwrap().len();
    let p = invite_one(&mut a, b.fingerprint(), NOW, &mut rng);
    let got = p.deliver(&mut b, NOW, &mut rng);
    assert_eq!(request_outcome(got), (alice, false, true));
    let list = requests::list_requests(&b.store).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].fingerprint, alice);
    assert_eq!(list[0].display_name, "Alice");
    assert_eq!(list[0].invite_count, 1);
    assert_eq!(list[0].pending_messages, 0);
    assert!(list[0].unseen);
    // The packet is held, not accepted: no session, no ack, not seen.
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    assert_eq!(held.len(), 1);
    assert!(held[0].invite);
    assert_eq!(held[0].packet_id, p.id);
    assert!(b.store.all_sessions().unwrap().is_empty());
    assert_eq!(b.pending_outbox(NOW).unwrap().len(), outbox_before);
    // Only the card and the padding are marked seen: taken, they would
    // come back on every poll; the first packet stays held.
    assert_eq!(count_table(&b, "seen"), 2);
    assert!(b.store.is_seen(p.card.id).unwrap());
    assert!(b.store.is_seen(p.padding.id).unwrap());
    assert!(b.contacts().unwrap().is_empty());
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactRequestReceived { contact } if *contact == alice
        )),
        1
    );
}

#[test]
fn forged_invitation_creates_no_request() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    // Carol's real card, sealed by Alice's device: it does not list it.
    let (_dc, c) = party("c", 3);
    let carol = c.contact_card("Carol").unwrap();
    let p = sealed_invite(&mut a, b.fingerprint(), carol, 1, &mut rng);
    let got = p.deliver(&mut b, NOW, &mut rng);
    assert_eq!(reason(got), R_REQUEST_FORGED);
    assert!(requests::list_requests(&b.store).unwrap().is_empty());
    // Refused before any write: the first packet still waits for a card in
    // the queue of unknown senders (purged with it), joined to nothing.
    let waiting = requests::get_pending(&b.store, p.id).unwrap().unwrap();
    assert_eq!(waiting.fp, None);
    assert!(waiting.card_hash.is_some());
    assert_eq!(count_table(&b, "pending_initials"), 1);
    assert!(!b.store.is_seen(p.card.id).unwrap());
}

#[test]
fn invitation_is_always_three_packets() {
    // My usual card and the largest one: an Initial announcing the card,
    // the card, then padding, as `Normal`s of the same session, in the same
    // mailbox, all of tier L.
    for big in [false, true] {
        let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
        if big {
            let card = max_card(crate::identity::device_list::MAX_DEVICES, &mut rng);
            use_stored_card(&mut a, &card);
        }
        let p = invite_one(&mut a, b.fingerprint(), NOW, &mut rng);
        assert!(matches!(
            parse_wire(&p.first.payload).unwrap(),
            Wire::Initial { .. }
        ));
        for q in [&p.card, &p.padding] {
            assert!(matches!(
                parse_wire(&q.payload).unwrap(),
                Wire::Normal { .. }
            ));
        }
        for q in p.packets() {
            assert_eq!(q.mailbox, p.first.mailbox);
            assert_eq!(q.tier, Tier::L);
        }
        // The session stays waiting for Bob's answer: a resend is three
        // packets again.
        let row = a.store.all_sessions().unwrap().pop().unwrap();
        assert!(row.pending_initial.is_some());
        let again = a.invite(&b.fingerprint(), NOW + 86_400, &mut rng).unwrap();
        assert_eq!(again.len(), 3);
    }
}

#[test]
fn second_invite_card_keeps_the_first_packet_replayable() {
    // Review fix: two first packets of one session wait for their cards;
    // the first card must neither attach nor drop the second one.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let one = invite_one(&mut a, bob, NOW, &mut rng);
    let later = NOW + 86_400;
    let two = invite_one(&mut a, bob, later, &mut rng);
    for p in [&one.first, &two.first] {
        let got = b.receive(&p.encode(), "t", later, &mut rng).unwrap();
        assert_eq!(reason(got), requests::R_AWAITING_CARD);
    }
    for p in [&one.card, &one.padding, &two.card, &two.padding] {
        b.receive(&p.encode(), "t", later, &mut rng).unwrap();
    }
    assert_eq!(b.requests().unwrap().len(), 1);
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].packet_id, two.id);
    assert!(!b.store.is_seen(two.id).unwrap());
    // Accepted: the newest invite replays, opens the session and is acked.
    let accepted = b
        .accept_request(&alice, None, later + 10, &mut rng)
        .unwrap();
    assert!(
        !accepted.replayed.iter().any(|o| matches!(
            o,
            ReceiveOutcome::Duplicate | ReceiveOutcome::Quarantined { .. }
        )),
        "{:?}",
        accepted.replayed
    );
    assert!(
        !b.store
            .sessions_for(alice, a.device.public().id())
            .unwrap()
            .is_empty()
    );
    assert!(b.pending_outbox(later + 10).unwrap().iter().any(|bytes| {
        let p = Packet::decode(bytes).unwrap();
        p.kind == Kind::Ack && p.payload[..16] == two.id.0
    }));
}

#[test]
fn card_update_at_device_cap_reaches_a_device_without_session() {
    // Review fix: Bob's card at `MAX_DEVICES` (names and node hints at
    // their maximum), sent to Alice with whom he has no session yet.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    assert!(b.store.all_sessions().unwrap().is_empty());
    let root = b.root.take().unwrap();
    let mut certs = b.devices.certs.clone();
    let mut bundles = vec![b.own_bundle(&b.store).unwrap()];
    for i in 1..crate::identity::device_list::MAX_DEVICES {
        let d = DeviceKeys::generate(&mut rng);
        let name = format!("{i:0>64}");
        certs.push(DeviceCertificate::issue(&root, &d, &name, NOW).unwrap());
        let pk = PrekeySecrets::generate(&mut rng, 0).bundle(&d, false);
        bundles.push(VersionedBundle::sign(&d, pk, 0, NOW));
    }
    let list = DeviceList::sign(&root, b.devices.version + 1, certs).unwrap();
    let nodes =
        vec![vec![0xab; crate::contact::MAX_NODE_HINT_BYTES]; crate::contact::MAX_CARD_NODES];
    let intro = b.intro().unwrap();
    let card =
        stamped(ContactCard::sign(&root, &"x".repeat(64), list, bundles, nodes, intro).unwrap());
    b.root = Some(root);
    let body = Body::CardUpdate(Box::new(card.clone()));
    assert!(!crate::envelope::fits_initial(&body));
    let sealed = seal_body(
        &mut b,
        &send::Target::Contact(alice),
        &body,
        MessageId([77; 16]),
        &mut rng,
    );
    assert_eq!(sealed.len(), 1);
    // A small Initial opens the session, the card follows as a `Normal` of
    // tier L, both in Alice's introduction mailbox.
    let queued: Vec<Packet> = b
        .pending_outbox(NOW)
        .unwrap()
        .iter()
        .map(|bytes| Packet::decode(bytes).unwrap())
        .collect();
    assert_eq!(queued.len(), 2);
    assert!(matches!(
        parse_wire(&queued[0].payload).unwrap(),
        Wire::Initial { .. }
    ));
    assert!(matches!(
        parse_wire(&queued[1].payload).unwrap(),
        Wire::Normal { .. }
    ));
    assert_eq!(queued[1].id, sealed[0].0.id);
    assert_eq!(queued[1].tier, Tier::L);
    assert_eq!(queued[0].mailbox, queued[1].mailbox);
    let opened = a.receive(&queued[0].encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(opened, ReceiveOutcome::Ignored), "{opened:?}");
    let got = a.receive(&queued[1].encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::CardUpdated { .. }), "{got:?}");
    assert_eq!(stored_card(&a, bob), card);
}

#[test]
fn request_hidden_until_card() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let p = invite_one(&mut a, b.fingerprint(), NOW, &mut rng);
    // The first packet alone: nothing shown, nothing counted.
    let got = b.receive(&p.first.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), requests::R_AWAITING_CARD);
    assert!(b.requests().unwrap().is_empty());
    assert!(requests::get_request(&b.store, alice).unwrap().is_none());
    let waiting = requests::get_pending(&b.store, p.id).unwrap().unwrap();
    assert_eq!(waiting.fp, None);
    assert!(waiting.invite);
    // Seen again (nodes keep it): still held once.
    let got = b
        .receive(&p.first.encode(), "t", NOW + 1, &mut rng)
        .unwrap();
    assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    // The card comes: the request shows.
    let got = b.receive(&p.card.encode(), "t", NOW + 2, &mut rng).unwrap();
    assert_eq!(request_outcome(got), (alice, false, true));
    assert_eq!(b.requests().unwrap().len(), 1);
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].card_hash, None);
    // And again: a duplicate, nothing moves.
    let got = b.receive(&p.card.encode(), "t", NOW + 3, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");

    // A first packet whose card never comes expires with the queue.
    let (_dc, mut c) = party("c", 4);
    c.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let lone = invite_one(&mut c, b.fingerprint(), NOW, &mut rng);
    let got = b.receive(&lone.first.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), requests::R_AWAITING_CARD);
    assert!(requests::get_pending(&b.store, lone.id).unwrap().is_some());
    b.mark_polled(NOW + requests::UNKNOWN_RETENTION_SECS + 1)
        .unwrap();
    assert!(requests::get_pending(&b.store, lone.id).unwrap().is_none());
    assert!(
        requests::get_request(&b.store, c.fingerprint())
            .unwrap()
            .is_none()
    );
}

#[test]
fn card_hash_mismatch_refused() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let card = a.contact_card("Alice").unwrap();
    let mut other = card.clone();
    other.display_name = "Mallory".into();
    let p = sealed_invite_with(
        &mut a,
        b.fingerprint(),
        card,
        Some(crate::content::card_hash(&other)),
        1,
        &mut rng,
    );
    let got = p.deliver(&mut b, NOW, &mut rng);
    assert_eq!(reason(got), requests::R_CARD_MISMATCH);
    assert!(b.requests().unwrap().is_empty());
    // Nothing written: the first packet still waits, the card not seen.
    assert!(
        requests::get_pending(&b.store, p.id)
            .unwrap()
            .unwrap()
            .card_hash
            .is_some()
    );
    assert!(!b.store.is_seen(p.card.id).unwrap());
}

#[test]
fn message_before_invitation_joins_request() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let text = a.send_text(&bob, "un", NOW, &mut rng).unwrap();
    let got = b.receive(&text[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), R_UNKNOWN_SENDER);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
    let p = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(p.deliver(&mut b, NOW, &mut rng));
    let list = requests::list_requests(&b.store).unwrap();
    assert_eq!(list[0].pending_messages, 1);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    // A later message of the same sender joins the request directly.
    let more = a.send_text(&bob, "deux", NOW, &mut rng).unwrap();
    let got = b.receive(&more[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), R_PENDING_REQUEST);
    assert_eq!(held_messages(&b, alice), 2);
    assert!(b.store.all_sessions().unwrap().is_empty());
}

#[test]
fn resend_updates_single_request_and_counts() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    first.deliver(&mut b, NOW, &mut rng);
    let later = NOW + 86_400;
    let second = invite_one(&mut a, bob, later, &mut rng);
    let got = second.deliver(&mut b, later, &mut rng);
    assert_eq!(request_outcome(got), (alice, true, true));
    let list = requests::list_requests(&b.store).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].invite_count, 2);
    assert_eq!(list[0].last_seen, later);
    // The resend replaced the stored invite.
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].packet_id, second.id);
    // The same packet again, or the replaced one redelivered (never acked,
    // nodes keep it): nothing changes.
    for p in [&second, &first] {
        let got = b.receive(&p.encode(), "t", later, &mut rng).unwrap();
        assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    }
    assert_eq!(
        requests::list_requests(&b.store).unwrap()[0].invite_count,
        2
    );
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].packet_id, second.id);
}

#[test]
fn notification_at_most_once_per_24h() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let card = a.contact_card("Alice").unwrap();
    let one = sealed_invite(&mut a, bob, card.clone(), 1, &mut rng);
    let two = sealed_invite(&mut a, bob, card, 2, &mut rng);
    let got = one.deliver(&mut b, NOW, &mut rng);
    assert_eq!(request_outcome(got), (alice, false, true));
    let got = two.deliver(&mut b, NOW + 3_600, &mut rng);
    assert_eq!(request_outcome(got), (alice, true, false));
    let row = requests::get_request(&b.store, alice).unwrap().unwrap();
    assert_eq!(row.invite_count, 2);
    assert_eq!(row.last_notified, Some(NOW));
}

#[test]
fn caps_drop_newest() {
    // A full list of requests, all opened (spec B8): a new sender is dropped.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    for n in 0..requests::MAX_PENDING_REQUESTS {
        let mut fp = [0xee; 32];
        fp[..4].copy_from_slice(&n.to_be_bytes());
        requests::upsert_request(
            &b.store,
            &requests::RequestRow {
                fp: Fingerprint(fp),
                card: vec![1],
                display_name: format!("r{n}"),
                first_seen: NOW,
                last_seen: NOW,
                invite_count: 1,
                hidden: false,
                unseen: false,
                last_notified: None,
            },
        )
        .unwrap();
        b.mark_request_opened(&Fingerprint(fp)).unwrap();
    }
    let p = invite_one(&mut a, bob, NOW, &mut rng);
    let got = p.deliver(&mut b, NOW, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert_eq!(requests::count_requests(&b.store).unwrap(), 50);
    assert!(requests::get_request(&b.store, alice).unwrap().is_none());
    assert_eq!(count_table(&b, "pending_initials"), 0);

    // A request holds its newest invite and 3 messages: the 4th is dropped.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let p = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(p.deliver(&mut b, NOW, &mut rng));
    for i in 0..4 {
        let text = a.send_text(&bob, &format!("m{i}"), NOW, &mut rng).unwrap();
        let got = b.receive(&text[0].encode(), "t", NOW, &mut rng).unwrap();
        assert_eq!(reason(got), R_PENDING_REQUEST);
    }
    assert_eq!(held_messages(&b, alice), 3);
    assert_eq!(
        requests::count_pending_for_fp(&b.store, alice).unwrap(),
        requests::MAX_PACKETS_PER_REQUEST
    );

    // The queue of unknown senders holds 16 packets: the 17th is dropped.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    for i in 0..=requests::MAX_UNKNOWN_INITIALS {
        let text = a.send_text(&bob, &format!("u{i}"), NOW, &mut rng).unwrap();
        let got = b.receive(&text[0].encode(), "t", NOW, &mut rng).unwrap();
        assert_eq!(reason(got), R_UNKNOWN_SENDER);
    }
    assert_eq!(
        requests::count_unknown(&b.store).unwrap(),
        requests::MAX_UNKNOWN_INITIALS
    );
    // Attached to the request when the invite comes: within its cap, the
    // others are dropped.
    let p = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(p.deliver(&mut b, NOW, &mut rng));
    assert_eq!(held_messages(&b, alice), 3);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
}

/// Number of invites waiting for their card.
fn awaiting_cards(c: &Core) -> i64 {
    c.store
        .conn()
        .query_row(
            "SELECT count(*) FROM pending_initials WHERE card_hash IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn awaiting_card_queue_evicts_oldest() {
    // Final review I3: first packets whose card never comes fill the queue
    // of invites waiting for their card; a genuine invite still gets in
    // (the oldest waiting one leaves, marked seen) and its card shows it.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let bob_card = b.contact_card("Bob").unwrap();
    let mut firsts = Vec::new();
    for n in 0..requests::MAX_AWAITING_CARD {
        let (_d, mut s) = party("s", 40 + u8::try_from(n).unwrap());
        s.add_contact(&bob_card, None, NOW, &mut rng).unwrap();
        let p = invite_one(&mut s, bob, NOW, &mut rng);
        let got = b
            .receive(&p.first.encode(), "t", NOW + u64::from(n), &mut rng)
            .unwrap();
        assert_eq!(reason(got), requests::R_AWAITING_CARD);
        firsts.push(p.first.clone());
    }
    assert_eq!(awaiting_cards(&b), i64::from(requests::MAX_AWAITING_CARD));
    let p = invite_one(&mut a, bob, NOW, &mut rng);
    let got = p.deliver(&mut b, NOW + 100, &mut rng);
    assert_eq!(request_outcome(got), (alice, false, true));
    assert_eq!(b.requests().unwrap().len(), 1);
    // The oldest left for good: fetched again, a duplicate.
    assert!(
        requests::get_pending(&b.store, firsts[0].id)
            .unwrap()
            .is_none()
    );
    let got = b
        .receive(&firsts[0].encode(), "t", NOW + 101, &mut rng)
        .unwrap();
    assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    assert!(
        requests::get_pending(&b.store, firsts[1].id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn awaiting_card_one_slot_per_sender() {
    // Final review I3: one identity key holds at most one waiting invite;
    // a new one replaces it, and the others' stay.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let (_dc, mut c) = party("c", 4);
    c.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let other = invite_one(&mut c, bob, NOW, &mut rng);
    let got = b
        .receive(&other.first.encode(), "t", NOW, &mut rng)
        .unwrap();
    assert_eq!(reason(got), requests::R_AWAITING_CARD);
    let card = a.contact_card("Alice").unwrap();
    let mut last = None;
    for n in 1..=10u8 {
        let p = sealed_invite(&mut a, bob, card.clone(), n, &mut rng);
        let got = b
            .receive(&p.first.encode(), "t", NOW + u64::from(n), &mut rng)
            .unwrap();
        assert_eq!(reason(got), requests::R_AWAITING_CARD, "n={n}");
        last = Some(p);
    }
    assert_eq!(awaiting_cards(&b), 2);
    assert!(requests::get_pending(&b.store, other.id).unwrap().is_some());
    let last = last.unwrap();
    assert!(requests::get_pending(&b.store, last.id).unwrap().is_some());
    // The newest one's card shows the request.
    let got = b
        .receive(&last.card.encode(), "t", NOW + 30, &mut rng)
        .unwrap();
    assert_eq!(request_outcome(got), (alice, false, true));
}

#[test]
fn blocked_fingerprint_invitation_is_dropped() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    // Bob blocked Alice, then removed her: the block outlives the contact.
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    b.block_contact(&alice, NOW, &mut rng).unwrap();
    b.remove_contact(&alice, NOW, &mut rng).unwrap();
    let p = invite_one(&mut a, b.fingerprint(), NOW, &mut rng);
    let got = p.deliver(&mut b, NOW, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert!(requests::list_requests(&b.store).unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
}

#[test]
fn refused_fingerprint_older_invitation_is_dropped() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    requests::put_refusal(&b.store, alice, NOW).unwrap();
    let p = invite_one(&mut a, b.fingerprint(), NOW, &mut rng);
    let got = p.deliver(&mut b, NOW, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert!(requests::list_requests(&b.store).unwrap().is_empty());
    // Sealed after the refusal: a request again.
    let later = NOW + 86_400;
    let p = invite_one(&mut a, b.fingerprint(), later, &mut rng);
    let got = p.deliver(&mut b, later, &mut rng);
    assert_eq!(request_outcome(got), (alice, false, true));
}

#[test]
fn resend_from_another_session_replaces_its_packets() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let p = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(p.deliver(&mut b, NOW, &mut rng));
    let text = a.send_text(&bob, "old", NOW, &mut rng).unwrap();
    b.receive(&text[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(held_messages(&b, alice), 1);
    // Alice drops her session (removed and added Bob again): her next
    // invite opens another one.
    a.remove_contact(&bob, NOW, &mut rng).unwrap();
    a.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let later = NOW + 86_400;
    let again = invite_one(&mut a, bob, later, &mut rng);
    let got = again.deliver(&mut b, later, &mut rng);
    assert_eq!(request_outcome(got), (alice, true, true));
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].packet_id, again.id);
    // The replaced message, redelivered, does not come back.
    let got = b.receive(&text[0].encode(), "t", later, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    assert_eq!(held_messages(&b, alice), 0);
}

/// A text in `a`'s pending session to Bob whose Initial names the device
/// `claimed` (another device's keys, to forge it), with the envelope secret
/// `[secret; 16]`.
fn initial_claiming(
    a: &Core,
    b: &Core,
    claimed: DevicePublic,
    secret: u8,
    rng: &mut StdRng,
) -> Packet {
    let row = best_session(a);
    let mut init = de_init(row.pending_initial.as_deref().unwrap()).unwrap();
    init.sig = claimed.sig;
    init.ik = claimed.dh;
    let mut ratchet = de_state(&row.state).unwrap();
    let env = Envelope {
        sent_at: NOW,
        ack_secret: [secret; 16],
        message_id: [secret; 16],
        body: Body::Text("old".into()),
        frank: Some(crate::envelope::Frank::ZERO),
    };
    let peer = b.device.public();
    let pq_ek = own_bundle(&b.store, &b.device).unwrap().bundle.pq_ek;
    crate::envelope::seal(
        &env,
        &mut ratchet,
        &row.ad,
        Some((&init, &peer.dh, &pq_ek)),
        own_intro_mailbox(b, day_of(NOW)).unwrap(),
        NOW,
        rng,
    )
    .unwrap()
}

#[test]
fn known_contact_new_device_invitation_updates_card() {
    // Bob knows Alice with one device; she links a tablet whose card never
    // reached Bob. The tablet writes to him, then invites him.
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(77);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let (db, mut b) = party("b", 9);
    let alice = a.fingerprint();
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t, req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
    t.finish_link(&out.bundle, None, NOW).unwrap();
    t.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let to_bob = |pkts: Vec<Packet>| {
        pkts.into_iter()
            .find(|p| p.mailbox == own_intro_mailbox(&b, day_of(NOW)).unwrap())
            .unwrap()
    };
    let text = to_bob(
        t.send_text(&b.fingerprint(), "tablette", NOW, &mut rng)
            .unwrap(),
    );
    let intro = own_intro_mailbox(&b, day_of(NOW)).unwrap();
    let invite: Vec<Packet> = t
        .invite(&b.fingerprint(), NOW, &mut rng)
        .unwrap()
        .into_iter()
        .filter(|p| p.mailbox == intro)
        .collect();
    let got = b.receive(&text.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), R_UNKNOWN_SENDER);
    let got = deliver_seq(&mut b, &invite, NOW, &mut rng);
    assert_eq!(reason(got), R_PENDING_REQUEST);
    // No request: the card of a known contact is updated instead, and the
    // tablet's packets are replayed at once.
    assert!(requests::list_requests(&b.store).unwrap().is_empty());
    assert_eq!(stored_card(&b, alice).devices.certs.len(), 2);
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(texts_with(&b, alice, NOW), ["tablette"]);
    let tablet = t.device.public().id();
    assert!(
        b.store
            .all_sessions()
            .unwrap()
            .iter()
            .any(|s| s.contact_device == tablet)
    );
    drop(db);
}

/// Bob knows Alice (her card signed at NOW) and has a session with her;
/// Alice then recovers her identity from her phrase on a new device at
/// `recovered_at` (a new device, a list of version `recovered_at`), adds Bob
/// again and invites him. Returns the recovered device, Bob, Alice's
/// fingerprint and the invite.
fn recovered_alice_invites(recovered_at: u64) -> (TempDir, Core, Core, Fingerprint, InvitePackets) {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(31);
    let (mut a, phrase) =
        Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let (mut b, _) = Core::create(&dir.path().join("b"), &[2; 32], "b", NOW, &mut rng).unwrap();
    let alice = a.fingerprint();
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    a.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let p = a
        .send_text(&b.fingerprint(), "before", NOW, &mut rng)
        .unwrap();
    b.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(b.store.all_sessions().unwrap().len(), 1);
    let mut r = Core::recover(
        &dir.path().join("r"),
        &[3; 32],
        phrase.as_str(),
        "r",
        recovered_at,
        &mut rng,
    )
    .unwrap();
    assert_eq!(r.fingerprint(), alice);
    r.contact_card("Alice").unwrap();
    r.add_contact(
        &b.contact_card("Bob").unwrap(),
        None,
        recovered_at,
        &mut rng,
    )
    .unwrap();
    let invite = invite_one(&mut r, b.fingerprint(), recovered_at, &mut rng);
    (dir, r, b, alice, invite)
}

#[test]
fn recovered_identity_invitation_updates_card() {
    let (_d, r, mut b, alice, invite) = recovered_alice_invites(NOW + 100);
    let old = stored_card(&b, alice);
    let mut rng = StdRng::seed_from_u64(32);
    let got = invite.deliver(&mut b, NOW + 100, &mut rng);
    assert_eq!(reason(got), R_PENDING_REQUEST);
    // No request: a card update, applied; the old device's session goes.
    assert!(requests::list_requests(&b.store).unwrap().is_empty());
    let card = stored_card(&b, alice);
    assert!(card.devices.supersedes(&old.devices));
    assert_eq!(card.devices.certs.len(), 1);
    assert_ne!(card.devices.certs[0].device, old.devices.certs[0].device);
    // The old device's session went; the replayed invite opened one with
    // the new device.
    let sessions = b.store.all_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].contact_device, r.device.public().id());
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactCardUpdated { contact, .. } if *contact == alice
        )),
        1
    );
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactKeyChanged { .. }
        )),
        0
    );
    // Held with Alice's fingerprint, then replayed: nothing left.
    assert_eq!(count_table(&b, "pending_initials"), 0);
}

#[test]
fn recovered_identity_older_list_refused() {
    // Recovered with a clock behind: its list is older than the known one.
    let (_d, _r, mut b, alice, invite) = recovered_alice_invites(NOW - 100);
    let old = stored_card(&b, alice);
    let mut rng = StdRng::seed_from_u64(32);
    let got = invite.deliver(&mut b, NOW, &mut rng);
    assert_eq!(reason(got), contacts::R_CARD_REFUSED);
    assert_eq!(stored_card(&b, alice), old);
    assert!(requests::list_requests(&b.store).unwrap().is_empty());
    // Refused before any write: the first packet still waits for a card.
    let waiting = requests::get_pending(&b.store, invite.id).unwrap().unwrap();
    assert!(waiting.card_hash.is_some());
    assert_eq!(count_table(&b, "pending_initials"), 1);
    assert_eq!(b.store.all_sessions().unwrap().len(), 1);
}

/// Mallory, who added Bob, and a pending session of hers toward him: her
/// Initials can name Alice's identity key, but not prove it.
fn mallory_toward(b: &Core, rng: &mut StdRng) -> (TempDir, Core) {
    let (dm, mut m) = party("m", 5);
    m.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, rng)
        .unwrap();
    m.send_text(&b.fingerprint(), "m", NOW, rng).unwrap();
    (dm, m)
}

#[test]
fn forged_initial_cannot_join_a_request() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let p = invite_one(&mut a, b.fingerprint(), NOW, &mut rng);
    request_outcome(p.deliver(&mut b, NOW, &mut rng));
    let mut row = requests::get_request(&b.store, alice).unwrap().unwrap();
    row.unseen = false;
    requests::upsert_request(&b.store, &row).unwrap();
    // Mallory's Initials name Alice's device, which they cannot prove.
    let (_dm, m) = mallory_toward(&b, &mut rng);
    for secret in 1..=4 {
        let forged = initial_claiming(&m, &b, a.device.public(), secret, &mut rng);
        let got = b
            .receive(&forged.encode(), "t", NOW + 60, &mut rng)
            .unwrap();
        assert_eq!(reason(got), R_UNDECRYPTABLE);
    }
    // No slot taken, the request untouched.
    assert_eq!(held_messages(&b, alice), 0);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    assert_eq!(
        requests::get_request(&b.store, alice).unwrap().unwrap(),
        row
    );
}

#[test]
fn forged_initial_is_never_queued() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    // Before any invite: the forged one is refused, the genuine one queued.
    let (_dm, m) = mallory_toward(&b, &mut rng);
    let forged = initial_claiming(&m, &b, a.device.public(), 1, &mut rng);
    let got = b.receive(&forged.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), R_UNDECRYPTABLE);
    let genuine = a.send_text(&bob, "un", NOW, &mut rng).unwrap().remove(0);
    let got = b.receive(&genuine.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), R_UNKNOWN_SENDER);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
    // The invite comes: the genuine one joins the request.
    let p = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(p.deliver(&mut b, NOW, &mut rng));
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    let messages: Vec<_> = held.iter().filter(|h| !h.invite).collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].packet_id, genuine.id);
    assert_eq!(messages[0].sealer, a.device.public().id());
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
}

// --- Contact requests, task 6: accepting, replaying, resolving by an add.

/// The texts of my conversation with `fp`, oldest first.
fn texts_with(c: &Core, fp: Fingerprint, now: u64) -> Vec<String> {
    c.messages_with(&fp, now)
        .unwrap()
        .into_iter()
        .map(|m| m.body)
        .collect()
}

/// The texts of the `Message` outcomes, in order.
fn replayed_texts(outcomes: &[ReceiveOutcome]) -> Vec<String> {
    outcomes
        .iter()
        .filter_map(|o| match o {
            ReceiveOutcome::Message { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Packets of `kind` in `c`'s send queue at `now`.
fn outbox_of(c: &mut Core, kind: Kind, now: u64) -> usize {
    c.pending_outbox(now)
        .unwrap()
        .iter()
        .filter(|b| Packet::decode(b).unwrap().kind == kind)
        .count()
}

/// Alice invites Bob, then writes "un" and "deux"; Bob receives the three
/// packets at `at`: a request holding the invite and two messages.
fn bob_with_request(at: u64) -> (TempDir, Core, TempDir, Core, StdRng) {
    let (da, mut a, db, mut b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    let un = a.send_text(&bob, "un", NOW, &mut rng).unwrap();
    let deux = a.send_text(&bob, "deux", NOW, &mut rng).unwrap();
    request_outcome(invite.deliver(&mut b, at, &mut rng));
    for p in [&un[0], &deux[0]] {
        assert_eq!(
            reason(b.receive(&p.encode(), "t", at, &mut rng).unwrap()),
            R_PENDING_REQUEST
        );
    }
    (da, a, db, b, rng)
}

#[test]
fn accept_replays_messages_in_order() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    let accepted = b.accept_request(&alice, None, NOW, &mut rng).unwrap();
    assert_eq!(accepted.contact, alice);
    assert_eq!(replayed_texts(&accepted.replayed), ["un", "deux"]);
    assert_eq!(texts_with(&b, alice, NOW), ["un", "deux"]);
    // REQUEST_ACCEPTED, sealed for Alice.
    assert!(!accepted.packets.is_empty());
    assert!(requests::get_request(&b.store, alice).unwrap().is_none());
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactRequestResolved {
                contact,
                how: RequestResolution::Accepted,
            } if *contact == alice
        )),
        1
    );
    // Accepted without an alias: the declared name stays the card's.
    assert_eq!(b.store.get_contact(alice).unwrap().unwrap().alias, "");
}

#[test]
fn accept_never_replaces_contact_with_same_name() {
    let (_dx, mut x, _db, mut b, mut rng) = alice_knows_bob();
    let (_dl, l) = party("l", 6);
    let lea = l.fingerprint();
    b.add_contact(&l.contact_card("Léa").unwrap(), Some("léa"), NOW, &mut rng)
        .unwrap();
    // An unknown X declares "Léa".
    let xfp = x.fingerprint();
    x.contact_card("Léa").unwrap();
    let card = x.contact_card("Léa").unwrap();
    let p = sealed_invite(&mut x, b.fingerprint(), card, 1, &mut rng);
    request_outcome(p.deliver(&mut b, NOW, &mut rng));
    // An explicit alias already taken: refused, nothing written.
    let got = b.accept_request(&xfp, Some("léa"), NOW, &mut rng);
    assert!(matches!(got, Err(CoreError::Malformed(_))), "{got:?}");
    assert_eq!(b.store.get_contact(lea).unwrap().unwrap().alias, "léa");
    assert!(b.store.get_contact(xfp).unwrap().is_none());
    assert!(requests::get_request(&b.store, xfp).unwrap().is_some());
    assert_eq!(
        requests::list_pending_by_fp(&b.store, xfp).unwrap().len(),
        1
    );
    // Accepted without an alias: Léa stays, X is added without one.
    b.accept_request(&xfp, None, NOW, &mut rng).unwrap();
    assert_eq!(b.store.get_contact(lea).unwrap().unwrap().alias, "léa");
    assert_eq!(b.store.get_contact(xfp).unwrap().unwrap().alias, "");
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactKeyChanged { .. }
        )),
        0
    );
}

#[test]
fn request_safety_number_matches_after_accept() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    // No request yet.
    assert!(matches!(
        b.request_safety_number(&alice),
        Err(CoreError::UnknownContact)
    ));
    let invite = invite_one(&mut a, b.fingerprint(), NOW, &mut rng);
    request_outcome(invite.deliver(&mut b, NOW, &mut rng));
    let before = b.request_safety_number(&alice).unwrap();
    b.accept_request(&alice, None, NOW, &mut rng).unwrap();
    assert_eq!(before, b.safety_number(&alice).unwrap());
}

#[test]
fn accept_on_day_20_replays_without_acks() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    let day_20 = NOW + 20 * 86_400;
    let accepted = b.accept_request(&alice, None, day_20, &mut rng).unwrap();
    assert_eq!(replayed_texts(&accepted.replayed), ["un", "deux"]);
    assert_eq!(texts_with(&b, alice, day_20), ["un", "deux"]);
    assert_eq!(outbox_of(&mut b, Kind::Ack, day_20), 0);
    assert_eq!(
        count_events(&b, |e| matches!(e, TransparencyEvent::AckEmitted { .. })),
        0
    );
}

#[test]
fn accept_within_grace_acks_replayed_packets() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    let later = NOW + 3_600;
    b.accept_request(&alice, None, later, &mut rng).unwrap();
    // The invite and both messages.
    assert_eq!(outbox_of(&mut b, Kind::Ack, later), 3);
}

#[test]
fn replay_is_resumable() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    // Accepted (step 1), then a crash after the first packet's replay.
    let row = requests::get_request(&b.store, alice).unwrap().unwrap();
    let card = load_card(&row.card).unwrap();
    {
        let Core { store, device, .. } = &mut b;
        store
            .transaction(|tx| {
                contacts::add_in(tx, device, &card, None, NOW, &mut rng)?;
                requests::delete_request_row(tx, alice)
            })
            .unwrap();
    }
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    assert_eq!(held.len(), 3);
    requests::replay_held(&mut b, &held[0], NOW, &mut rng).unwrap();
    assert_eq!(
        requests::list_pending_by_fp(&b.store, alice).unwrap().len(),
        2
    );
    // Resumed: the rest only, nothing twice.
    let rest = requests::replay_pending(&mut b, alice, NOW, &mut rng).unwrap();
    assert_eq!(rest.len(), 2);
    assert_eq!(texts_with(&b, alice, NOW), ["un", "deux"]);
    assert!(
        requests::replay_pending(&mut b, alice, NOW, &mut rng)
            .unwrap()
            .is_empty()
    );
    assert_eq!(texts_with(&b, alice, NOW), ["un", "deux"]);
}

#[test]
fn adding_requester_resolves_request() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    assert!(requests::get_request(&b.store, alice).unwrap().is_none());
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(texts_with(&b, alice, NOW), ["un", "deux"]);
    // No REQUEST_ACCEPTED: nothing but the acks and Bob's rescue certificate,
    // which the replayed first packets of Alice triggered (Bob has no other
    // device).
    assert_eq!(outbox_of(&mut b, Kind::Message, NOW), 1);
    assert_eq!(outbox_of(&mut b, Kind::Ack, NOW), 3);
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactRequestResolved {
                how: RequestResolution::AddedDirectly,
                ..
            }
        )),
        1
    );
}

#[test]
fn recovered_identity_invitation_switches_contact_to_new_device() {
    // Alice (here the one who recovers) and Bob know each other; Alice
    // recovers from her phrase, adds Bob again, invites him and writes.
    let at = NOW + 100;
    let (_d, mut r, mut b, alice, invite) = recovered_alice_invites(at);
    let mut rng = StdRng::seed_from_u64(33);
    let bob = b.fingerprint();
    let text = r.send_text(&bob, "back", at, &mut rng).unwrap();
    // The message first: its device is not in Alice's card yet.
    let got = b.receive(&text[0].encode(), "t", at, &mut rng).unwrap();
    assert_eq!(reason(got), R_UNKNOWN_SENDER);
    invite.deliver(&mut b, at, &mut rng);
    // No request; the card lists the new device only; the message replayed.
    assert!(requests::list_requests(&b.store).unwrap().is_empty());
    let card = stored_card(&b, alice);
    assert_eq!(card.devices.certs.len(), 1);
    assert_eq!(card.devices.certs[0].device, r.device.public());
    let new_id = r.device.public().id();
    let sessions = b.store.all_sessions().unwrap();
    assert!(!sessions.is_empty());
    assert!(sessions.iter().all(|s| s.contact_device == new_id));
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(texts_with(&b, alice, at), ["before", "back"]);
    // Bob answers; the recovered device reads it.
    let reply = b.send_text(&alice, "ok", at, &mut rng).unwrap();
    assert_eq!(reply.len(), 1);
    match r.receive(&reply[0].encode(), "t", at, &mut rng).unwrap() {
        ReceiveOutcome::Message { text, .. } => assert_eq!(text, "ok"),
        other => panic!("Message expected, got {other:?}"),
    }
}

#[test]
fn accept_on_one_device_resolves_on_the_other() {
    // Bob has two devices, each received its invite.
    let (_d, mut b1, mut b2, mut rng) = linked();
    let (_da, mut a) = party("alice", 7);
    let alice = a.fingerprint();
    a.contact_card("Alice").unwrap();
    a.add_contact(&b1.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let packets = a.invite(&b1.fingerprint(), NOW, &mut rng).unwrap();
    assert_eq!(packets.len(), 6);
    for bob in [&mut b1, &mut b2] {
        let mailbox = own_intro_mailbox(bob, day_of(NOW)).unwrap();
        let p = invite_in(&packets, mailbox);
        request_outcome(p.deliver(bob, NOW, &mut rng));
    }
    b1.accept_request(&alice, None, NOW, &mut rng).unwrap();
    // The SyncContact reaches B2: its packets replayed, its request gone.
    for bytes in b1.pending_outbox(NOW).unwrap() {
        b2.receive(&bytes, "t", NOW, &mut rng).unwrap();
    }
    assert!(b2.store.get_contact(alice).unwrap().is_some());
    assert!(requests::get_request(&b2.store, alice).unwrap().is_none());
    assert_eq!(count_table(&b2, "pending_initials"), 0);
    assert!(
        b2.store
            .all_sessions()
            .unwrap()
            .iter()
            .any(|s| s.contact_fp == alice)
    );
    assert_eq!(
        count_events(&b2, |e| matches!(
            e,
            TransparencyEvent::ContactRequestResolved {
                how: RequestResolution::AddedDirectly,
                ..
            }
        )),
        1
    );
}

#[test]
fn adding_a_card_replays_its_queued_packets() {
    // Spec §7.3, step 3: the queue of unknown senders for the card's keys is
    // replayed too. Alice writes without an invite; Bob adds her card.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let text = a
        .send_text(&b.fingerprint(), "sans invitation", NOW, &mut rng)
        .unwrap();
    let got = b.receive(&text[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(got), R_UNKNOWN_SENDER);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(texts_with(&b, alice, NOW), ["sans invitation"]);
}

// --- Contact requests, task 7: the invite's state on the inviting side.

/// The `Kind::Ack` packets in `c`'s send queue at `now`.
fn acks_of(c: &mut Core, now: u64) -> Vec<Packet> {
    c.pending_outbox(now)
        .unwrap()
        .iter()
        .map(|b| Packet::decode(b).unwrap())
        .filter(|p| p.kind == Kind::Ack)
        .collect()
}

/// The status of my outgoing message `text` to `fp`.
fn sent_status(c: &Core, fp: Fingerprint, text: &str, now: u64) -> MessageStatus {
    c.messages_with(&fp, now)
        .unwrap()
        .into_iter()
        .find(|m| m.body == text && m.direction == Direction::Out)
        .unwrap()
        .status
}

#[test]
fn invite_state_moves_from_sent_to_unanswered() {
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    assert_eq!(a.invite_state(&bob, NOW).unwrap(), InviteState::None);
    invite_one(&mut a, bob, NOW, &mut rng);
    assert_eq!(
        a.invite_state(&bob, NOW + 1).unwrap(),
        InviteState::Sent { at: NOW }
    );
    assert_eq!(
        a.invite_state(&bob, NOW + 604_799).unwrap(),
        InviteState::Sent { at: NOW }
    );
    assert_eq!(
        a.invite_state(&bob, NOW + 604_800).unwrap(),
        InviteState::Unanswered { at: NOW }
    );
}

#[test]
fn request_accepted_marks_state_and_replayed_messages() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    let salut = a.send_text(&bob, "salut", NOW, &mut rng).unwrap();
    request_outcome(invite.deliver(&mut b, NOW, &mut rng));
    assert_eq!(
        reason(b.receive(&salut[0].encode(), "t", NOW, &mut rng).unwrap()),
        R_PENDING_REQUEST
    );
    // Never deposited: the delivery expires at Alice's.
    let expired = NOW + DEFAULT_TTL_SECS + 1;
    a.expire_due(expired).unwrap();
    assert_eq!(
        sent_status(&a, bob, "salut", expired),
        MessageStatus::NotDelivered
    );
    let day_20 = NOW + 20 * 86_400;
    let accepted = b.accept_request(&alice, None, day_20, &mut rng).unwrap();
    assert_eq!(accepted.packets.len(), 1);
    let got = a
        .receive(&accepted.packets[0].encode(), "t", day_20, &mut rng)
        .unwrap();
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert_eq!(
        a.invite_state(&bob, day_20).unwrap(),
        InviteState::Accepted { at: day_20 }
    );
    assert_eq!(
        sent_status(&a, bob, "salut", day_20),
        MessageStatus::Received
    );
    // Acked like any message, so Bob stops resending it.
    assert_eq!(acks_of(&mut a, day_20).len(), 1);
    // The first date stays.
    let later = day_20 + 3_600;
    let text = b.send_text(&alice, "plus tard", later, &mut rng).unwrap();
    a.receive(&text[0].encode(), "t", later, &mut rng).unwrap();
    assert_eq!(
        a.invite_state(&bob, later).unwrap(),
        InviteState::Accepted { at: day_20 }
    );
}

#[test]
fn request_accepted_ignores_other_messages() {
    // The list names only my outgoing messages to the sender.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let (_dc, c) = party("c", 7);
    a.add_contact(&c.contact_card("Carol").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let carol = c.fingerprint();
    a.send_text(&carol, "pour carol", NOW, &mut rng).unwrap();
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(invite.deliver(&mut b, NOW, &mut rng));
    let expired = NOW + DEFAULT_TTL_SECS + 1;
    a.expire_due(expired).unwrap();
    b.accept_request(&alice, None, expired, &mut rng).unwrap();
    // A forged list naming Alice's message to Carol, sealed by Bob.
    let carol_id = a
        .messages_with(&carol, expired)
        .unwrap()
        .into_iter()
        .find(|m| m.body == "pour carol")
        .unwrap()
        .message_id;
    let body = ExtContent::RequestAccepted {
        replayed: vec![carol_id],
    }
    .to_body();
    let forged = seal_body(
        &mut b,
        &send::Target::Contact(alice),
        &body,
        MessageId([9; 16]),
        &mut rng,
    )
    .remove(0)
    .0;
    a.receive(&forged.encode(), "t", expired, &mut rng).unwrap();
    assert_eq!(
        sent_status(&a, carol, "pour carol", expired),
        MessageStatus::NotDelivered
    );
}

#[test]
fn request_accepted_from_my_own_device_is_refused() {
    let (_dir, mut a, mut tablet, mut rng) = linked();
    let (_db, b) = party("b", 2);
    let bob = b.fingerprint();
    a.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    a.invite(&bob, NOW, &mut rng).unwrap();
    let body = ExtContent::RequestAccepted { replayed: vec![] }.to_body();
    let p = seal_body(
        &mut tablet,
        &send::Target::OwnDevices,
        &body,
        MessageId([4; 16]),
        &mut rng,
    )
    .remove(0)
    .0;
    let got = a.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Quarantined { .. }), "{got:?}");
    assert_eq!(
        a.invite_state(&bob, NOW).unwrap(),
        InviteState::Sent { at: NOW }
    );
}

#[test]
fn invitation_to_known_contact_is_acked_and_ignored() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    let at = NOW + 60;
    let got = invite.deliver(&mut b, at, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert!(requests::get_request(&b.store, alice).unwrap().is_none());
    assert_eq!(count_table(&b, "pending_initials"), 0);
    // The three packets are acked: the invite's, its card's, the padding's.
    let acks = acks_of(&mut b, at);
    assert_eq!(acks.len(), 3);
    let later = at + 60;
    let got = a.receive(&acks[0].encode(), "t", later, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::AckReceived { .. }), "{got:?}");
    // The invite's ack settled the others: their own acks are repeats.
    assert!(a.store.delivery_acked(invite.card.id).unwrap());
    assert!(a.store.delivery_acked(invite.padding.id).unwrap());
    for ack in &acks[1..] {
        let got = a.receive(&ack.encode(), "t", later, &mut rng).unwrap();
        assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    }
    assert_eq!(
        a.invite_state(&bob, later).unwrap(),
        InviteState::Accepted { at: later }
    );
}

#[test]
fn any_message_from_the_invited_marks_the_invite_accepted() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    invite_one(&mut a, bob, NOW, &mut rng);
    let text = b.send_text(&alice, "coucou", NOW + 5, &mut rng).unwrap();
    a.receive(&text[0].encode(), "t", NOW + 10, &mut rng)
        .unwrap();
    assert_eq!(
        a.invite_state(&bob, NOW + 10).unwrap(),
        InviteState::Accepted { at: NOW + 10 }
    );
}

// --- Contact requests, task 8: refusing, blocking, hiding, listing, purging.

fn unknown_packet(id: u8, received_at: u64) -> requests::PendingInitial {
    requests::PendingInitial {
        packet_id: PacketId([id; 16]),
        ik: [id; 32],
        fp: None,
        session_id: [id; 16],
        message_id: MessageId([id; 16]),
        bytes: vec![id; 5],
        received_at,
        invite: false,
        sealer: DeviceId([id; 16]),
        state: vec![id; 3],
        card_hash: None,
        proof: None,
    }
}

/// Alice invites Bob and his tablet; each device holds a request.
fn both_devices_have_request() -> (TempDir, TempDir, Core, Core, Core, StdRng) {
    let (da, db, mut a, mut b, mut bt, mut rng) = alice_and_bob_with_tablet();
    let bob = b.fingerprint();
    let out = a.invite(&bob, NOW, &mut rng).unwrap();
    for target in [&mut b, &mut bt] {
        let mailbox = own_intro_mailbox(target, day_of(NOW)).unwrap();
        let invite = invite_in(&out, mailbox);
        // The first packet waits for its card; the card makes the request.
        let got = target
            .receive(&invite.first.encode(), "t", NOW, &mut rng)
            .unwrap();
        assert_eq!(reason(got), requests::R_AWAITING_CARD);
        request_outcome(invite.deliver(target, NOW, &mut rng));
    }
    (da, db, a, b, bt, rng)
}

#[test]
fn refuse_sends_nothing_to_requester() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    let queued = b.pending_outbox(NOW).unwrap().len();
    let out = b.refuse_request(&alice, NOW + 1, &mut rng).unwrap();
    // No other device of mine: no `SyncRefused` either.
    assert!(out.is_empty());
    assert_eq!(b.pending_outbox(NOW + 1).unwrap().len(), queued);
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(
        requests::get_refusal(&b.store, alice).unwrap(),
        Some(NOW + 1)
    );
    assert!(matches!(
        b.refuse_request(&alice, NOW + 2, &mut rng),
        Err(CoreError::UnknownContact)
    ));
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactRequestResolved {
                how: RequestResolution::Refused,
                ..
            }
        )),
        1
    );
}

#[test]
fn invitation_sealed_before_refusal_is_dropped() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    let card = a.contact_card("Alice").unwrap();
    let opening = sealed_invite(&mut a, bob, card, 7, &mut rng);
    request_outcome(opening.deliver(&mut b, NOW, &mut rng));
    b.refuse_request(&alice, NOW + 1, &mut rng).unwrap();
    // Sealed at NOW, fetched only at NOW + 5.
    let got = first.deliver(&mut b, NOW + 5, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert!(b.requests().unwrap().is_empty());
    // A resend sealed a day later is a new request, notified.
    let later = NOW + 86_400;
    let resend = invite_one(&mut a, bob, later, &mut rng);
    let got = resend.deliver(&mut b, later, &mut rng);
    assert_eq!(request_outcome(got), (alice, false, true));
}

#[test]
fn refusal_syncs_to_my_other_devices() {
    let (_da, _db, a, mut b, mut bt, mut rng) = both_devices_have_request();
    let alice = a.fingerprint();
    assert_eq!(bt.requests().unwrap().len(), 1);
    let out = b.refuse_request(&alice, NOW + 1, &mut rng).unwrap();
    assert_eq!(out.len(), 1);
    // Also in the send queue: `barking outbox` rewrites it.
    assert!(
        b.pending_outbox(NOW + 1)
            .unwrap()
            .contains(&out[0].encode())
    );
    let got = bt
        .receive(&out[0].encode(), "t", NOW + 1, &mut rng)
        .unwrap();
    assert!(
        !matches!(got, ReceiveOutcome::Quarantined { .. }),
        "{got:?}"
    );
    assert!(bt.requests().unwrap().is_empty());
    assert_eq!(count_table(&bt, "pending_initials"), 0);
    assert_eq!(
        requests::get_refusal(&bt.store, alice).unwrap(),
        Some(NOW + 1)
    );
    // Last writer wins: an older refusal does not move the date back.
    let older = ExtContent::SyncRefused { fp: alice, at: NOW }.to_body();
    let pkt = seal_body(
        &mut b,
        &send::Target::OwnDevices,
        &older,
        MessageId([9; 16]),
        &mut rng,
    )
    .remove(0)
    .0;
    bt.receive(&pkt.encode(), "t", NOW + 2, &mut rng).unwrap();
    assert_eq!(
        requests::get_refusal(&bt.store, alice).unwrap(),
        Some(NOW + 1)
    );
}

#[test]
fn block_request_drops_later_invitations() {
    let (_da, _db, mut a, mut b, mut bt, mut rng) = both_devices_have_request();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let out = b.block_request(&alice, NOW + 1, &mut rng).unwrap();
    assert_eq!(out.len(), 1);
    assert!(
        b.pending_outbox(NOW + 1)
            .unwrap()
            .contains(&out[0].encode())
    );
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert!(b.store.block_state(alice).unwrap().blocked);
    // `SyncOp::Block` closes the request on the tablet too.
    bt.receive(&out[0].encode(), "t", NOW + 1, &mut rng)
        .unwrap();
    assert!(bt.store.block_state(alice).unwrap().blocked);
    assert!(bt.requests().unwrap().is_empty());
    let later = NOW + 86_400;
    let resend = a.invite(&bob, later, &mut rng).unwrap();
    let mine = own_intro_mailbox(&b, day_of(later)).unwrap();
    let resend = invite_in(&resend, mine);
    let got = resend.deliver(&mut b, later, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactRequestResolved {
                how: RequestResolution::Blocked,
                ..
            }
        )),
        1
    );
}

#[test]
fn hidden_request_stays_listed_and_lights_indicator() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    first.deliver(&mut b, NOW, &mut rng);
    assert!(b.requests().unwrap()[0].unseen);
    b.set_request_hidden(&alice, true).unwrap();
    // Hiding touches neither `unseen` nor the other devices.
    let list = b.requests().unwrap();
    assert!(list[0].hidden && list[0].unseen);
    assert_eq!(count_table(&b, "outbox"), 0);
    b.mark_requests_seen().unwrap();
    assert!(!b.requests().unwrap()[0].unseen);
    let later = NOW + 86_400;
    let resend = invite_one(&mut a, bob, later, &mut rng);
    resend.deliver(&mut b, later, &mut rng);
    let list = b.requests().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].hidden && list[0].unseen);
    b.set_request_hidden(&alice, false).unwrap();
    assert!(!b.requests().unwrap()[0].hidden);
    assert!(matches!(
        b.set_request_hidden(&Fingerprint([9; 32]), true),
        Err(CoreError::UnknownContact)
    ));
}

/// Spec §7.2: a message held for a hidden request, already seen, lights
/// the indicator again; the request stays hidden.
#[test]
fn held_message_relights_hidden_request() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(first.deliver(&mut b, NOW, &mut rng));
    b.set_request_hidden(&alice, true).unwrap();
    b.mark_requests_seen().unwrap();
    assert!(!b.requests().unwrap()[0].unseen);
    let text = a.send_text(&bob, "un", NOW + 60, &mut rng).unwrap();
    let got = b
        .receive(&text[0].encode(), "t", NOW + 60, &mut rng)
        .unwrap();
    assert_eq!(reason(got), R_PENDING_REQUEST);
    let list = b.requests().unwrap();
    assert!(list[0].hidden && list[0].unseen);
    assert_eq!(list[0].pending_messages, 1);
    assert_eq!(list[0].last_seen, NOW + 60);
}

/// A blocked requester is no contact: `blocked_strangers` lists it, so
/// that it can be unblocked; a blocked contact is not listed there.
#[test]
fn blocked_strangers_lists_blocked_non_contacts() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let (_dc, c) = party("c", 3);
    let carol_card = c.contact_card("Carol").unwrap();
    let carol = c.fingerprint();
    b.add_contact(&carol_card, Some("carol"), NOW, &mut rng)
        .unwrap();
    b.block_contact(&carol, NOW, &mut rng).unwrap();
    assert!(b.blocked_strangers().unwrap().is_empty());
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(first.deliver(&mut b, NOW, &mut rng));
    b.block_request(&alice, NOW + 1, &mut rng).unwrap();
    assert_eq!(b.blocked_strangers().unwrap(), vec![alice]);
    b.unblock_contact(&alice, NOW + 2, &mut rng).unwrap();
    assert!(b.blocked_strangers().unwrap().is_empty());
    drop(c);
}

#[test]
fn requests_are_listed_most_recent_first() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (_dc, mut c) = party("c", 3);
    c.contact_card("Carol").unwrap();
    c.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let bob = b.fingerprint();
    let pa = invite_one(&mut a, bob, NOW, &mut rng);
    let pc = invite_one(&mut c, bob, NOW + 10, &mut rng);
    pc.deliver(&mut b, NOW + 10, &mut rng);
    pa.deliver(&mut b, NOW + 20, &mut rng);
    let list = b.requests().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].fingerprint, a.fingerprint());
    assert_eq!(list[1].fingerprint, c.fingerprint());
}

#[test]
fn purge_expires_requests_queue_and_refusals() {
    let (_da, a, _db, b, _rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    let (day, week) = (86_400, requests::UNKNOWN_RETENTION_SECS);
    requests::insert_pending_initial(&b.store, &unknown_packet(200, NOW)).unwrap();
    requests::put_refusal(&b.store, Fingerprint([8; 32]), NOW).unwrap();
    // Exactly at the limit nothing goes.
    requests::purge_requests(&b.store, NOW + week).unwrap();
    assert_eq!(count_table(&b, "pending_initials") as usize, 4);
    assert_eq!(count_table(&b, "refused_requests"), 1);
    requests::purge_requests(&b.store, NOW + week + 1).unwrap();
    assert_eq!(count_table(&b, "refused_requests"), 0);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    // The request itself keeps its 30 days.
    assert_eq!(b.requests().unwrap().len(), 1);
    assert_eq!(held_messages(&b, alice), 2);
    requests::purge_requests(&b.store, NOW + 30 * day).unwrap();
    assert_eq!(b.requests().unwrap().len(), 1);
    requests::purge_requests(&b.store, NOW + 30 * day + 1).unwrap();
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactRequestResolved {
                how: RequestResolution::Expired,
                ..
            }
        )),
        1
    );
}

#[test]
fn purge_drops_old_packets_held_for_a_contact() {
    let p = pair();
    let alice = p.a.fingerprint();
    let mut old = unknown_packet(1, NOW);
    old.fp = Some(alice);
    let mut recent = unknown_packet(2, NOW + 100);
    recent.fp = Some(alice);
    requests::insert_pending_initial(&p.b.store, &old).unwrap();
    requests::insert_pending_initial(&p.b.store, &recent).unwrap();
    let limit = NOW + requests::UNKNOWN_RETENTION_SECS;
    requests::purge_requests(&p.b.store, limit + 1).unwrap();
    let left = requests::list_pending_by_fp(&p.b.store, alice).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].packet_id, recent.packet_id);
}

#[test]
fn polling_purges_expired_requests() {
    let (_da, _a, _db, mut b, _rng) = bob_with_request(NOW);
    b.mark_polled(NOW + 30 * 86_400 + 1).unwrap();
    assert!(b.requests().unwrap().is_empty());
}

// --- Contact requests, whole-branch review fixes.

/// Alice invites Bob and writes "un" to him; Bob holds a request with that
/// message. Returns the invite and the message packets.
fn bob_holds_invite_and_message(
    a: &mut Core,
    b: &mut Core,
    rng: &mut StdRng,
) -> (InvitePackets, Packet) {
    let bob = b.fingerprint();
    let invite = invite_one(a, bob, NOW, rng);
    let un = a.send_text(&bob, "un", NOW, rng).unwrap().remove(0);
    request_outcome(invite.deliver(b, NOW, rng));
    assert_eq!(
        reason(b.receive(&un.encode(), "t", NOW, rng).unwrap()),
        R_PENDING_REQUEST
    );
    (invite, un)
}

#[test]
fn refused_requester_packets_do_not_come_back() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    let alice = a.fingerprint();
    let (invite, un) = bob_holds_invite_and_message(&mut a, &mut b, &mut rng);
    b.refuse_request(&alice, NOW + 1, &mut rng).unwrap();
    // Nodes keep the packets (never acked): the next poll fetches them
    // again. They do not land in the queue of unknown senders.
    for p in [&invite.first, &invite.card, &un] {
        let got = b.receive(&p.encode(), "t", NOW + 2, &mut rng).unwrap();
        assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    }
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    // A fresh resend opens a new request without the refused message,
    // even when that message is fetched again afterwards.
    let later = NOW + 86_400;
    let resend = invite_one(&mut a, bob, later, &mut rng);
    request_outcome(resend.deliver(&mut b, later, &mut rng));
    b.receive(&un.encode(), "t", later, &mut rng).unwrap();
    let list = b.requests().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].pending_messages, 0);
}

#[test]
fn blocked_requester_packets_do_not_come_back() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    let alice = a.fingerprint();
    let (invite, un) = bob_holds_invite_and_message(&mut a, &mut b, &mut rng);
    b.block_request(&alice, NOW + 1, &mut rng).unwrap();
    for p in [&invite.first, &invite.card, &un] {
        let got = b.receive(&p.encode(), "t", NOW + 2, &mut rng).unwrap();
        assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    }
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    // Unblocked, then invited again: the message blocked stays out.
    b.unblock_contact(&alice, NOW + 3, &mut rng).unwrap();
    let later = NOW + 86_400;
    let resend = invite_one(&mut a, bob, later, &mut rng);
    request_outcome(resend.deliver(&mut b, later, &mut rng));
    b.receive(&un.encode(), "t", later, &mut rng).unwrap();
    let list = b.requests().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].pending_messages, 0);
}

#[test]
fn blocked_sender_invitation_empties_its_queued_messages() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    b.block_contact(&alice, NOW, &mut rng).unwrap();
    b.remove_contact(&alice, NOW, &mut rng).unwrap();
    // A message before the invite: no card yet, it is queued.
    let un = a.send_text(&bob, "un", NOW, &mut rng).unwrap().remove(0);
    assert_eq!(
        reason(b.receive(&un.encode(), "t", NOW, &mut rng).unwrap()),
        R_UNKNOWN_SENDER
    );
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
    // The invite names her devices: her queued packets go, for good.
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    let got = invite.deliver(&mut b, NOW, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    let got = b.receive(&un.encode(), "t", NOW + 1, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
}

#[test]
fn message_of_a_blocked_requester_is_not_held() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(invite.deliver(&mut b, NOW, &mut rng));
    // A block that did not close the request (a crossing it cannot be
    // reproduced with: set below the API).
    let state = crate::store::BlockState {
        blocked: true,
        at: NOW,
        since: NOW,
    };
    b.store.set_block_state(alice, &state).unwrap();
    let un = a.send_text(&bob, "un", NOW, &mut rng).unwrap().remove(0);
    let got = b.receive(&un.encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert_eq!(held_messages(&b, alice), 0);
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
}

#[test]
fn invite_after_remove_and_readd_is_not_accepted() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(invite.deliver(&mut b, NOW, &mut rng));
    let accepted = b.accept_request(&alice, None, NOW + 10, &mut rng).unwrap();
    a.receive(&accepted.packets[0].encode(), "t", NOW + 10, &mut rng)
        .unwrap();
    assert_eq!(
        a.invite_state(&bob, NOW + 10).unwrap(),
        InviteState::Accepted { at: NOW + 10 }
    );
    a.remove_contact(&bob, NOW + 20, &mut rng).unwrap();
    a.add_contact(&b.contact_card("Bob").unwrap(), None, NOW + 20, &mut rng)
        .unwrap();
    let later = NOW + 86_400;
    invite_one(&mut a, bob, later, &mut rng);
    assert_eq!(
        a.invite_state(&bob, later).unwrap(),
        InviteState::Sent { at: later }
    );
}

#[test]
fn invite_to_the_devices_still_waiting_keeps_the_acceptance() {
    let (_da, _db, mut a, mut b, _bt, mut rng) = alice_and_bob_with_tablet();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let out = a.invite(&bob, NOW, &mut rng).unwrap();
    let mine = own_intro_mailbox(&b, day_of(NOW)).unwrap();
    let to_phone = invite_in(&out, mine);
    request_outcome(to_phone.deliver(&mut b, NOW, &mut rng));
    let accepted = b.accept_request(&alice, None, NOW + 10, &mut rng).unwrap();
    a.receive(&accepted.packets[0].encode(), "t", NOW + 10, &mut rng)
        .unwrap();
    // The tablet has not answered: the resend goes to it only.
    let later = NOW + 86_400;
    assert_eq!(a.invite(&bob, later, &mut rng).unwrap().len(), 3);
    assert_eq!(
        a.invite_state(&bob, later).unwrap(),
        InviteState::Accepted { at: NOW + 10 }
    );
}

/// A held row for `fp` that cannot be read back (`ik` of 3 bytes): the
/// replay logs it as failed and deletes it.
fn corrupt_held_row(c: &Core, fp: Fingerprint) {
    c.store
        .conn()
        .execute(
            "INSERT INTO pending_initials
                (packet_id, ik, fp, session_id, message_id, bytes, received_at, invite,
                 sealer, state)
             VALUES (?1, ?2, ?3, ?4, ?1, ?5, ?6, 0, ?1, x'00')",
            rusqlite::params![
                vec![0xcc_u8; 16],
                vec![1_u8, 2, 3],
                fp.0.to_vec(),
                vec![0_u8; 16],
                vec![0_u8; 5],
                i64::try_from(NOW).unwrap(),
            ],
        )
        .unwrap();
}

fn replay_failures(c: &Core) -> usize {
    count_events(c, |e| {
        matches!(
            e,
            TransparencyEvent::DecryptFailed { reason, .. } if reason == requests::R_REPLAY_FAILED
        )
    })
}

#[test]
fn failed_replay_does_not_fail_a_committed_receive() {
    let mut p = pair();
    let alice = p.a.fingerprint();
    corrupt_held_row(&p.b, alice);
    let text =
        p.a.send_text(&p.b.fingerprint(), "ok", NOW, &mut p.rng)
            .unwrap();
    let got =
        p.b.receive(&text[0].encode(), "t", NOW, &mut p.rng)
            .unwrap();
    assert!(matches!(got, ReceiveOutcome::Message { .. }), "{got:?}");
    assert!(texts_with(&p.b, alice, NOW).contains(&"ok".to_owned()));
    assert_eq!(replay_failures(&p.b), 1);
}

#[test]
fn failed_replay_does_not_fail_a_committed_add() {
    let (_da, a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    corrupt_held_row(&b, alice);
    let added = b
        .add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    assert_eq!(added, alice);
    assert!(b.store.get_contact(alice).unwrap().is_some());
    assert_eq!(replay_failures(&b), 1);
}

#[test]
fn block_contact_on_a_requester_closes_the_request() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    b.block_contact(&alice, NOW + 1, &mut rng).unwrap();
    assert!(b.store.block_state(alice).unwrap().blocked);
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(
        count_events(&b, |e| matches!(
            e,
            TransparencyEvent::ContactRequestResolved {
                how: RequestResolution::Blocked,
                ..
            }
        )),
        1
    );
    // Still refused for a fingerprint that is neither a contact nor a
    // requester.
    assert!(matches!(
        b.block_contact(&Fingerprint([9; 32]), NOW + 2, &mut rng),
        Err(CoreError::UnknownContact)
    ));
}

#[test]
fn acceptance_learned_from_an_ack_survives_a_resend() {
    // Bob already knew Alice: he acks her invite without writing, so her
    // session with him still waits for a first answer.
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    let at = NOW + 60;
    invite.deliver(&mut b, at, &mut rng);
    let acks = acks_of(&mut b, at);
    a.receive(&acks[0].encode(), "t", at + 60, &mut rng)
        .unwrap();
    assert_eq!(
        a.invite_state(&bob, at + 60).unwrap(),
        InviteState::Accepted { at: at + 60 }
    );
    let later = NOW + 86_400;
    a.invite(&bob, later, &mut rng).unwrap();
    assert_eq!(
        a.invite_state(&bob, later).unwrap(),
        InviteState::Accepted { at: at + 60 }
    );
}

// --- Contact requests, fix pass 2: unreadable held rows.

/// A row of the queue of unknown senders sealed by `device` that cannot
/// be read back (`session_id` of 3 bytes).
fn corrupt_queued_row(c: &Core, device: DevicePublic) {
    c.store
        .conn()
        .execute(
            "INSERT INTO pending_initials
                (packet_id, ik, fp, session_id, message_id, bytes, received_at, invite,
                 sealer, state)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, 0, ?7, x'00')",
            rusqlite::params![
                vec![0xdd_u8; 16],
                device.dh.to_vec(),
                vec![1_u8, 2, 3],
                vec![0xee_u8; 16],
                vec![0_u8; 5],
                i64::try_from(NOW).unwrap(),
                device.id().0.to_vec(),
            ],
        )
        .unwrap();
}

/// Bob holds a request of Alice with unreadable rows: one held for her
/// fingerprint, one queued under her device key.
fn bob_with_unreadable_rows() -> (TempDir, Core, TempDir, Core, StdRng) {
    let (da, a, db, b, rng) = bob_with_request(NOW);
    corrupt_held_row(&b, a.fingerprint());
    corrupt_queued_row(&b, a.device.public());
    (da, a, db, b, rng)
}

const REQUEST_EXPIRED: u64 = NOW + requests::REQUEST_RETENTION_SECS + 1;

#[test]
fn open_closes_an_expired_request_with_unreadable_rows() {
    let (_da, _a, db, b, _rng) = bob_with_unreadable_rows();
    drop(b);
    let b = Core::open(&db.path().join("db"), &[2; 32], REQUEST_EXPIRED).unwrap();
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
}

#[test]
fn polling_closes_an_expired_request_with_unreadable_rows() {
    let (_da, _a, _db, mut b, _rng) = bob_with_unreadable_rows();
    b.mark_polled(REQUEST_EXPIRED).unwrap();
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
}

#[test]
fn refuse_closes_a_request_with_unreadable_rows() {
    let (_da, a, _db, mut b, mut rng) = bob_with_unreadable_rows();
    b.refuse_request(&a.fingerprint(), NOW + 1, &mut rng)
        .unwrap();
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
}

#[test]
fn block_closes_a_request_with_unreadable_rows() {
    let (_da, a, _db, mut b, mut rng) = bob_with_unreadable_rows();
    b.block_request(&a.fingerprint(), NOW + 1, &mut rng)
        .unwrap();
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(count_table(&b, "pending_initials"), 0);
}

#[test]
fn blocked_sender_invitation_drops_an_unreadable_queued_row() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    b.block_contact(&alice, NOW, &mut rng).unwrap();
    b.remove_contact(&alice, NOW, &mut rng).unwrap();
    corrupt_queued_row(&b, a.device.public());
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    let got = invite.deliver(&mut b, NOW, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
}

#[test]
fn accept_skips_an_unreadable_row_and_replays_the_next() {
    // The genuine packets arrive after the unreadable row (held at NOW).
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW + 1);
    let alice = a.fingerprint();
    corrupt_held_row(&b, alice);
    let accepted = b.accept_request(&alice, None, NOW + 2, &mut rng).unwrap();
    assert_eq!(replayed_texts(&accepted.replayed), ["un", "deux"]);
    assert_eq!(texts_with(&b, alice, NOW + 2), ["un", "deux"]);
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(replay_failures(&b), 1);
}

#[test]
fn committed_replay_skips_an_unreadable_row_and_replays_the_next() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW + 1);
    let alice = a.fingerprint();
    corrupt_held_row(&b, alice);
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW + 2, &mut rng)
        .unwrap();
    assert_eq!(texts_with(&b, alice, NOW + 2), ["un", "deux"]);
    assert_eq!(count_table(&b, "pending_initials"), 0);
    assert_eq!(replay_failures(&b), 1);
}

// --- Contact requests, fix pass 2: late-ack cutoff from the sending time.

/// Rewrites the header expiry of every packet held for `fp` to `u32::MAX`,
/// as a malicious node could serve them (not covered by the packet id nor
/// the AEAD).
fn rewrite_held_expiry(c: &Core, fp: Fingerprint) {
    for held in requests::list_pending_by_fp(&c.store, fp).unwrap() {
        let mut packet = Packet::decode(&held.bytes).unwrap();
        packet.expires_at = u32::MAX;
        c.store
            .conn()
            .execute(
                "UPDATE pending_initials SET bytes = ?2 WHERE packet_id = ?1",
                rusqlite::params![held.packet_id.0.to_vec(), packet.encode()],
            )
            .unwrap();
    }
}

#[test]
fn accept_on_day_20_ignores_a_rewritten_header_expiry() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    rewrite_held_expiry(&b, alice);
    let day_20 = NOW + 20 * 86_400;
    let accepted = b.accept_request(&alice, None, day_20, &mut rng).unwrap();
    assert_eq!(replayed_texts(&accepted.replayed), ["un", "deux"]);
    assert_eq!(outbox_of(&mut b, Kind::Ack, day_20), 0);
    assert_eq!(
        count_events(&b, |e| matches!(e, TransparencyEvent::AckEmitted { .. })),
        0
    );
}

#[test]
fn accept_within_grace_acks_despite_a_rewritten_header_expiry() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    rewrite_held_expiry(&b, alice);
    let later = NOW + 3_600;
    b.accept_request(&alice, None, later, &mut rng).unwrap();
    assert_eq!(outbox_of(&mut b, Kind::Ack, later), 3);
}

// Contact avatars: a register synchronized between my devices (last writer
// wins), copied by a link, never logged nor sent to the contact.

use crate::core::{ContactAvatar, MAX_AVATAR_PHOTO_LEN};
use crate::store::{AvatarKind, AvatarRegister};

/// A tiny byte string that starts like a JPEG (SOI marker).
fn jpeg(len: usize) -> Vec<u8> {
    let mut v = vec![0xAB; len];
    v[0] = 0xFF;
    v[1] = 0xD8;
    v
}

fn dog() -> ContactAvatar {
    ContactAvatar::Emoji("\u{1F436}".into())
}

fn cat() -> ContactAvatar {
    ContactAvatar::Emoji("\u{1F431}".into())
}

fn avatar_of(core: &Core, fp: &Fingerprint) -> Option<ContactAvatar> {
    core.contact_avatars()
        .unwrap()
        .into_iter()
        .find(|(f, _)| f == fp)
        .map(|(_, a)| a)
}

fn outbox_count(core: &Core) -> i64 {
    core.store
        .conn()
        .query_row("SELECT count(*) FROM outbox", [], |r| r.get(0))
        .unwrap()
}

/// Deliveries addressed to a contact (not to one of my devices).
fn contact_deliveries(core: &Core) -> i64 {
    core.store
        .conn()
        .query_row("SELECT count(*) FROM deliveries WHERE own = 0", [], |r| {
            r.get(0)
        })
        .unwrap()
}

/// A (admin) linked to T, both knowing Bob (added on A, synchronized).
fn linked_with_bob() -> (TempDir, TempDir, Core, Core, Fingerprint, StdRng) {
    let (d, mut a, mut t, mut rng) = linked();
    let (db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert!(t.resolve("bob").is_ok());
    (d, db, a, t, fp, rng)
}

/// The packets `c` queued since `before` (a previous `pending_outbox`).
fn queued_since(c: &mut Core, before: &[Vec<u8>]) -> Vec<Vec<u8>> {
    c.pending_outbox(NOW + 9)
        .unwrap()
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect()
}

fn deliver_bytes(to: &mut Core, packets: &[Vec<u8>], rng: &mut StdRng) {
    for p in packets {
        let _ = to.receive(p, "t", NOW + 9, rng);
    }
}

#[test]
fn avatar_emoji_roundtrip() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    assert!(p.a.contact_avatars().unwrap().is_empty());
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let avatar = ContactAvatar::Emoji(family.into());
    p.a.set_contact_avatar(&bob, Some(&avatar), NOW, &mut p.rng)
        .unwrap();
    assert_eq!(p.a.contact_avatars().unwrap(), vec![(bob, avatar)]);
}

#[test]
fn avatar_photo_roundtrip_and_replace() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    let photo = ContactAvatar::Photo(jpeg(MAX_AVATAR_PHOTO_LEN));
    p.a.set_contact_avatar(&bob, Some(&photo), NOW, &mut p.rng)
        .unwrap();
    assert_eq!(avatar_of(&p.a, &bob), Some(photo));
    p.a.set_contact_avatar(&bob, Some(&dog()), NOW, &mut p.rng)
        .unwrap();
    assert_eq!(p.a.contact_avatars().unwrap(), vec![(bob, dog())]);
}

#[test]
fn avatar_clear() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    // Clearing without an avatar is no error, and writes nothing.
    p.a.set_contact_avatar(&bob, None, NOW, &mut p.rng).unwrap();
    assert_eq!(p.a.store.contact_avatar(bob).unwrap(), None);
    p.a.set_contact_avatar(&bob, Some(&dog()), NOW, &mut p.rng)
        .unwrap();
    p.a.set_contact_avatar(&bob, None, NOW, &mut p.rng).unwrap();
    assert!(p.a.contact_avatars().unwrap().is_empty());
    // A tombstone, dated after the set (same second: one more).
    assert_eq!(
        p.a.store.contact_avatar(bob).unwrap(),
        Some(AvatarRegister {
            at: NOW + 1,
            value: None
        })
    );
}

#[test]
fn avatar_unknown_contact_refused() {
    let mut p = pair();
    assert_eq!(
        p.a.set_contact_avatar(&Fingerprint([7; 32]), Some(&dog()), NOW, &mut p.rng),
        Err(CoreError::UnknownContact)
    );
    assert_eq!(
        p.a.set_contact_avatar(&Fingerprint([7; 32]), None, NOW, &mut p.rng),
        Err(CoreError::UnknownContact)
    );
}

#[test]
fn avatar_photo_refused_when_oversize_or_not_jpeg() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    p.a.set_contact_avatar(&bob, Some(&dog()), NOW, &mut p.rng)
        .unwrap();
    assert_eq!(MAX_AVATAR_PHOTO_LEN, 12 * 1024);
    assert_eq!(
        p.a.set_contact_avatar(
            &bob,
            Some(&ContactAvatar::Photo(jpeg(MAX_AVATAR_PHOTO_LEN + 1))),
            NOW,
            &mut p.rng
        ),
        Err(CoreError::TooLarge)
    );
    for bad in [
        Vec::new(),
        vec![0xFF],
        b"\x89PNG\r\n\x1a\n".to_vec(),
        vec![0xD8, 0xFF, 0x00],
    ] {
        assert!(
            matches!(
                p.a.set_contact_avatar(&bob, Some(&ContactAvatar::Photo(bad)), NOW, &mut p.rng),
                Err(CoreError::Malformed(_))
            ),
            "accepted"
        );
    }
    // The previous avatar is kept.
    assert_eq!(avatar_of(&p.a, &bob), Some(dog()));
}

#[test]
fn avatar_emoji_refused_when_empty_too_long_or_control() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    // 16 four-byte emoji: 64 bytes, the limit.
    let max = "\u{1F436}".repeat(16);
    p.a.set_contact_avatar(
        &bob,
        Some(&ContactAvatar::Emoji(max.clone())),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    assert_eq!(
        p.a.set_contact_avatar(
            &bob,
            Some(&ContactAvatar::Emoji(format!("{max}a"))),
            NOW,
            &mut p.rng
        ),
        Err(CoreError::TooLarge)
    );
    for bad in ["", "   ", "\u{1F436}\n", "\u{1F436}\u{7}", "\t"] {
        assert!(
            matches!(
                p.a.set_contact_avatar(
                    &bob,
                    Some(&ContactAvatar::Emoji(bad.into())),
                    NOW,
                    &mut p.rng
                ),
                Err(CoreError::Malformed(_))
            ),
            "{bad:?} accepted"
        );
    }
    assert_eq!(avatar_of(&p.a, &bob), Some(ContactAvatar::Emoji(max)));
}

#[test]
fn avatar_removed_with_contact() {
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    p.a.set_contact_avatar(&bob, Some(&ContactAvatar::Photo(jpeg(10))), NOW, &mut p.rng)
        .unwrap();
    p.a.remove_contact(&bob, NOW, &mut p.rng).unwrap();
    assert!(p.a.contact_avatars().unwrap().is_empty());
    assert_eq!(p.a.store.contact_avatar(bob).unwrap(), None);
    // Added again: no avatar.
    p.a.add_contact(
        &p.b.contact_card("Bob").unwrap(),
        Some("bob"),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    assert!(p.a.contact_avatars().unwrap().is_empty());
}

#[test]
fn avatar_survives_reopen() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("db");
    let mut rng = StdRng::seed_from_u64(9);
    let (mut a, _) = Core::create(&path, &[9; 32], "a", NOW, &mut rng).unwrap();
    let (_db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    a.set_contact_avatar(&fp, Some(&ContactAvatar::Photo(jpeg(100))), NOW, &mut rng)
        .unwrap();
    drop(a);
    let a = Core::open(&path, &[9; 32], NOW).unwrap();
    assert_eq!(avatar_of(&a, &fp), Some(ContactAvatar::Photo(jpeg(100))));
}

#[test]
fn avatar_alone_neither_logged_nor_queued() {
    // Without another device of mine: nothing to synchronize.
    let mut p = pair();
    let bob = p.a.resolve("bob").unwrap();
    let events = p.a.store.recent_events(10_000).unwrap().len();
    let queued = outbox_count(&p.a);
    p.a.set_contact_avatar(&bob, Some(&dog()), NOW, &mut p.rng)
        .unwrap();
    p.a.set_contact_avatar(&bob, None, NOW, &mut p.rng).unwrap();
    assert_eq!(p.a.store.recent_events(10_000).unwrap().len(), events);
    assert_eq!(outbox_count(&p.a), queued);
}

#[test]
fn avatar_never_sent_to_the_contact() {
    let (_d, _db, mut a, _t, fp, mut rng) = linked_with_bob();
    let to_contacts = contact_deliveries(&a);
    let queued = outbox_count(&a);
    a.set_contact_avatar(&fp, Some(&ContactAvatar::Photo(jpeg(50))), NOW, &mut rng)
        .unwrap();
    // One copy, for T only.
    assert_eq!(outbox_count(&a), queued + 1);
    assert_eq!(contact_deliveries(&a), to_contacts);
}

#[test]
fn avatar_emoji_synchronized_to_linked_device() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    a.set_contact_avatar(&fp, Some(&dog()), NOW + 1, &mut rng)
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(t.contact_avatars().unwrap(), vec![(fp, dog())]);
    // The other way too.
    t.set_contact_avatar(&fp, Some(&cat()), NOW + 2, &mut rng)
        .unwrap();
    deliver_all(&mut t, &mut a, &mut rng);
    assert_eq!(a.contact_avatars().unwrap(), vec![(fp, cat())]);
}

#[test]
fn avatar_max_photo_synchronized_to_linked_device() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    let photo = ContactAvatar::Photo(jpeg(MAX_AVATAR_PHOTO_LEN));
    a.set_contact_avatar(&fp, Some(&photo), NOW + 1, &mut rng)
        .unwrap();
    // Sealed, not skipped for its size.
    let skipped = a
        .transparency_log(1_000)
        .unwrap()
        .into_iter()
        .any(|(_, e)| matches!(e, TransparencyEvent::SyncSkipped { .. }));
    assert!(!skipped);
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(avatar_of(&t, &fp), Some(photo));
    assert_eq!(
        t.store.contact_avatar(fp).unwrap().map(|r| r.at),
        a.store.contact_avatar(fp).unwrap().map(|r| r.at)
    );
}

#[test]
fn avatar_clear_synchronized() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    a.set_contact_avatar(&fp, Some(&dog()), NOW + 1, &mut rng)
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(avatar_of(&t, &fp), Some(dog()));
    a.set_contact_avatar(&fp, None, NOW + 2, &mut rng).unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert!(t.contact_avatars().unwrap().is_empty());
    assert_eq!(
        t.store.contact_avatar(fp).unwrap(),
        Some(AvatarRegister {
            at: NOW + 2,
            value: None
        })
    );
}

#[test]
fn avatar_older_op_arriving_late_is_ignored() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    let before = a.pending_outbox(NOW + 9).unwrap();
    a.set_contact_avatar(&fp, Some(&dog()), NOW + 5, &mut rng)
        .unwrap();
    let old = queued_since(&mut a, &before);
    let mut seen = before.clone();
    seen.extend(old.iter().cloned());
    a.set_contact_avatar(&fp, Some(&cat()), NOW + 10, &mut rng)
        .unwrap();
    let new = queued_since(&mut a, &seen);
    assert_eq!((old.len(), new.len()), (1, 1));
    // The newer op first, then the older one: the newer stays.
    deliver_bytes(&mut t, &new, &mut rng);
    deliver_bytes(&mut t, &old, &mut rng);
    assert_eq!(avatar_of(&t, &fp), Some(cat()));
    // A clear is a tombstone: an older set arriving after it stays out.
    let mut seen = a.pending_outbox(NOW + 9).unwrap();
    a.set_contact_avatar(&fp, None, NOW + 20, &mut rng).unwrap();
    let clear = queued_since(&mut a, &seen);
    seen.extend(clear.iter().cloned());
    deliver_bytes(&mut t, &clear, &mut rng);
    deliver_bytes(&mut t, &new, &mut rng);
    assert!(t.contact_avatars().unwrap().is_empty());
}

#[test]
fn avatar_concurrent_changes_converge() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    // T's change is older than A's: A's wins on both.
    t.set_contact_avatar(&fp, Some(&cat()), NOW + 7, &mut rng)
        .unwrap();
    a.set_contact_avatar(&fp, Some(&dog()), NOW + 10, &mut rng)
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    deliver_all(&mut t, &mut a, &mut rng);
    assert_eq!(avatar_of(&a, &fp), Some(dog()));
    assert_eq!(avatar_of(&t, &fp), Some(dog()));
    // Same date on both: the same value wins on both.
    a.set_contact_avatar(&fp, Some(&cat()), NOW + 20, &mut rng)
        .unwrap();
    t.set_contact_avatar(
        &fp,
        Some(&ContactAvatar::Photo(jpeg(40))),
        NOW + 20,
        &mut rng,
    )
    .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    deliver_all(&mut t, &mut a, &mut rng);
    assert_eq!(avatar_of(&a, &fp), avatar_of(&t, &fp));
    assert_eq!(avatar_of(&a, &fp), Some(ContactAvatar::Photo(jpeg(40))));
}

#[test]
fn avatar_op_before_contact_shows_once_contact_arrives() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let before = a.pending_outbox(NOW + 9).unwrap();
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    let contact = queued_since(&mut a, &before);
    let mut seen = before.clone();
    seen.extend(contact.iter().cloned());
    a.set_contact_avatar(&fp, Some(&dog()), NOW + 1, &mut rng)
        .unwrap();
    let avatar = queued_since(&mut a, &seen);
    deliver_bytes(&mut t, &avatar, &mut rng);
    // Kept, not shown: no such contact yet.
    assert!(t.contact_avatars().unwrap().is_empty());
    assert!(t.store.contact_avatar(fp).unwrap().is_some());
    deliver_bytes(&mut t, &contact, &mut rng);
    assert!(t.resolve("bob").is_ok());
    assert_eq!(t.contact_avatars().unwrap(), vec![(fp, dog())]);
}

#[test]
fn avatar_removed_on_both_devices_with_the_contact() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    a.set_contact_avatar(&fp, Some(&dog()), NOW + 1, &mut rng)
        .unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(avatar_of(&t, &fp), Some(dog()));
    a.remove_contact(&fp, NOW + 5, &mut rng).unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(t.resolve("bob"), Err(CoreError::UnknownContact));
    assert!(a.contact_avatars().unwrap().is_empty());
    assert!(t.contact_avatars().unwrap().is_empty());
    assert_eq!(t.store.contact_avatar(fp).unwrap(), None);
}

#[test]
fn avatar_set_before_a_removal_arriving_after_it_stays_out() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    let before = a.pending_outbox(NOW + 9).unwrap();
    a.set_contact_avatar(&fp, Some(&dog()), NOW + 1, &mut rng)
        .unwrap();
    let set = queued_since(&mut a, &before);
    let mut seen = before.clone();
    seen.extend(set.iter().cloned());
    a.remove_contact(&fp, NOW + 5, &mut rng).unwrap();
    let removal = queued_since(&mut a, &seen);
    // The removal first, then the older set: no orphan left behind, so
    // adding the contact again on T shows no avatar.
    deliver_bytes(&mut t, &removal, &mut rng);
    assert_eq!(t.resolve("bob"), Err(CoreError::UnknownContact));
    deliver_bytes(&mut t, &set, &mut rng);
    assert_eq!(t.store.contact_avatar(fp).unwrap(), None);
}

#[test]
fn avatar_received_before_the_contact_goes_with_its_removal() {
    let (_d, mut a, mut t, mut rng) = linked();
    let (_db, bob) = party("bob", 5);
    let before = a.pending_outbox(NOW + 9).unwrap();
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    let contact = queued_since(&mut a, &before);
    let mut seen = before.clone();
    seen.extend(contact.iter().cloned());
    a.set_contact_avatar(&fp, Some(&dog()), NOW + 1, &mut rng)
        .unwrap();
    let avatar = queued_since(&mut a, &seen);
    seen.extend(avatar.iter().cloned());
    a.remove_contact(&fp, NOW + 5, &mut rng).unwrap();
    let removal = queued_since(&mut a, &seen);
    // T never sees the contact: the avatar, then the removal.
    deliver_bytes(&mut t, &avatar, &mut rng);
    assert!(t.store.contact_avatar(fp).unwrap().is_some());
    deliver_bytes(&mut t, &removal, &mut rng);
    assert_eq!(t.store.contact_avatar(fp).unwrap(), None);
    // The late Upsert (older than the removal) changes nothing.
    deliver_bytes(&mut t, &contact, &mut rng);
    assert_eq!(t.resolve("bob"), Err(CoreError::UnknownContact));
    assert!(t.contact_avatars().unwrap().is_empty());
}

#[test]
fn avatar_removed_when_contact_removed_by_sync() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    t.set_contact_avatar(&fp, Some(&dog()), NOW, &mut rng)
        .unwrap();
    a.remove_contact(&fp, NOW + 5, &mut rng).unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(t.resolve("bob"), Err(CoreError::UnknownContact));
    assert!(t.contact_avatars().unwrap().is_empty());
}

#[test]
fn avatar_copied_to_a_newly_linked_device() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(77);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let mut fps = Vec::new();
    for (i, name) in ["bob", "carol", "dan"].iter().enumerate() {
        let (_dc, c) = party(name, 10 + i as u8);
        fps.push(
            a.add_contact(&c.contact_card(name).unwrap(), Some(name), NOW, &mut rng)
                .unwrap(),
        );
    }
    let photo = ContactAvatar::Photo(jpeg(MAX_AVATAR_PHOTO_LEN));
    a.set_contact_avatar(&fps[0], Some(&photo), NOW + 1, &mut rng)
        .unwrap();
    a.set_contact_avatar(&fps[1], Some(&dog()), NOW + 2, &mut rng)
        .unwrap();
    a.set_contact_avatar(&fps[2], Some(&cat()), NOW + 3, &mut rng)
        .unwrap();
    a.set_contact_avatar(&fps[2], None, NOW + 4, &mut rng)
        .unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t, req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    let out = a.link_device(&req, false, NOW + 5, &mut rng).unwrap();
    t.finish_link(&out.bundle, None, NOW + 5).unwrap();
    // On T as soon as the link is finished, with A's dates.
    let mut want = vec![(fps[0], photo), (fps[1], dog())];
    want.sort_by_key(|(fp, _)| fp.0);
    assert_eq!(t.contact_avatars().unwrap(), want);
    for fp in &fps {
        assert_eq!(
            t.store.contact_avatar(*fp).unwrap(),
            a.store.contact_avatar(*fp).unwrap()
        );
    }
}

#[test]
fn max_avatar_op_fits_one_packet() {
    let op = |len: usize| {
        Body::SyncContact(SyncOp::Avatar {
            contact: Fingerprint([0xFF; 32]),
            avatar: Some(ContactAvatar::Photo(jpeg(len))),
            at: u64::MAX,
        })
    };
    assert!(crate::envelope::fits_initial(&op(MAX_AVATAR_PHOTO_LEN)));
    // With margin: the limit is not the edge.
    assert!(crate::envelope::fits_initial(&op(
        MAX_AVATAR_PHOTO_LEN + 1024
    )));
    assert!(!crate::envelope::fits_initial(&op(16 * 1024)));
}

#[test]
fn legacy_oversize_avatar_kept_locally_but_not_synchronized() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(77);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let (_db, bob) = party("bob", 5);
    let fp = a
        .add_contact(
            &bob.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
    // Stored by the local-only build (64 KiB limit), migrated with date 0.
    let legacy = jpeg(64 * 1024);
    a.store
        .put_contact_avatar(fp, Some((AvatarKind::Photo, &legacy)), 0)
        .unwrap();
    assert_eq!(
        avatar_of(&a, &fp),
        Some(ContactAvatar::Photo(legacy.clone()))
    );
    // The link neither fails nor copies it.
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t, req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
    t.finish_link(&out.bundle, None, NOW).unwrap();
    assert!(t.contact_avatars().unwrap().is_empty());
    assert_eq!(t.store.contact_avatar(fp).unwrap(), None);
    // Nor does a sync of it: nothing queued, no error.
    let queued = outbox_count(&a);
    let Core { store, device, .. } = &mut a;
    store
        .transaction(|tx| {
            sync::send_avatar(
                tx,
                device,
                fp,
                Some(&ContactAvatar::Photo(legacy.clone())),
                1,
                send::SealTime::at(NOW),
                &mut rng,
            )
        })
        .unwrap();
    assert_eq!(outbox_count(&a), queued);
    // Still shown here.
    assert_eq!(avatar_of(&a, &fp), Some(ContactAvatar::Photo(legacy)));
}

#[test]
fn invalid_avatar_op_from_my_device_refused() {
    let (_d, _db, mut a, mut t, fp, mut rng) = linked_with_bob();
    a.set_contact_avatar(&fp, Some(&dog()), NOW, &mut rng)
        .unwrap();
    for (i, avatar) in [
        ContactAvatar::Photo(jpeg(MAX_AVATAR_PHOTO_LEN + 1)),
        ContactAvatar::Photo(vec![1, 2, 3]),
        ContactAvatar::Emoji("\n".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let body = Body::SyncContact(SyncOp::Avatar {
            contact: fp,
            avatar: Some(avatar),
            at: NOW + 100,
        });
        let id = MessageId([i as u8 + 50; 16]);
        let out = seal_body(&mut t, &send::Target::OwnDevices, &body, id, &mut rng);
        let r = a.receive(&out[0].0.encode(), "t", NOW, &mut rng).unwrap();
        assert_eq!(reason(r), "synchronization refused", "case {i}");
    }
    assert_eq!(avatar_of(&a, &fp), Some(dog()));
}

// --- GIF, task 2: send, receive and store.

use crate::media::MediaRef;

fn hello_gif() -> MediaRef {
    MediaRef {
        kind: 1,
        source: crate::media::MediaSource::Provider {
            provider: 1,
            id: "hello-hi-662".into(),
        },
        width: 480,
        height: 270,
    }
}

/// The newest row of the conversation with `contact`, shown at `NOW`.
fn last_row(c: &Core, contact: &Fingerprint) -> crate::store::MessageRow {
    c.messages_with(contact, NOW).unwrap().pop().unwrap()
}

/// Rows of the conversation with `contact` that carry a GIF.
fn gif_rows(c: &Core, contact: &Fingerprint) -> usize {
    c.messages_with(contact, NOW)
        .unwrap()
        .iter()
        .filter(|m| m.media.is_some())
        .count()
}

#[test]
fn gif_send_receive_round_trip() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let out =
        p.a.send_media(&b, hello_gif(), None, None, NOW, 0, &mut p.rng)
            .unwrap();
    assert_eq!(out.len(), 1);
    let mine = last_row(&p.a, &b);
    assert_eq!(mine.direction, Direction::Out);
    assert_eq!(mine.media, Some(hello_gif()));
    assert_eq!(mine.body, "");
    assert!(!mine.placeholder);
    // The contact reads a GIF kind, never a text.
    assert!(matches!(
        peek_envelope(&p.b, &out[0]).body,
        Body::Ext {
            kind: crate::content::KIND_MEDIA,
            ..
        }
    ));
    let r = deliver(&mut p.b, &out[0], &mut p.rng);
    assert!(
        matches!(
            &r,
            ReceiveOutcome::Message {
                text,
                ephemeral: false,
                ..
            } if text == "GIF"
        ),
        "{r:?}"
    );
    let got = last_row(&p.b, &a);
    assert_eq!(got.direction, Direction::In);
    assert_eq!(got.media, Some(hello_gif()));
    assert_eq!(got.body, "");
    assert!(!got.placeholder);
    assert!(got.wire_id.is_some());
    // Only the sender counts a send; receiving counts nothing.
    let day = |sent| {
        [MediaUsageDay {
            day: (NOW / 86_400) as u32,
            provider: 1,
            searches: 0,
            shown: 0,
            sent,
            previews: 0,
        }]
    };
    assert_eq!(p.a.media_usage(7).unwrap(), day(1));
    assert!(p.b.media_usage(7).unwrap().is_empty());
    // A repeat adds nothing and shows as a stored message.
    assert!(matches!(
        deliver(&mut p.b, &out[0], &mut p.rng),
        ReceiveOutcome::DuplicateMessage
    ));
    assert_eq!(gif_rows(&p.b, &a), 1);
}

#[test]
fn gif_copy_reaches_my_other_device() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let first = b.send_text(&alice, "q", NOW, &mut rng).unwrap();
    deliver_each(&first, &mut [&mut a, &mut t], &mut rng);
    let sent = a
        .send_media(&bob, hello_gif(), None, None, NOW, 0, &mut rng)
        .unwrap();
    assert_eq!(sent.len(), 2, "one for Bob, one copy for the tablet");
    let got = t.receive(&sent[1].encode(), "t", NOW, &mut rng).unwrap();
    assert!(
        matches!(
            got,
            ReceiveOutcome::Synced {
                kind: SyncKind::Sent,
                contact: Some(c)
            } if c == bob
        ),
        "{got:?}"
    );
    let row = last_row(&t, &bob);
    let mine = last_row(&a, &bob);
    assert_eq!(row.direction, Direction::Out);
    assert_eq!(row.media, Some(hello_gif()));
    assert_eq!(row.body, "");
    assert_eq!(row.message_id, mine.message_id);
    assert_eq!(row.at, NOW);
    assert!(matches!(
        deliver(&mut b, &sent[0], &mut rng),
        ReceiveOutcome::Message { .. }
    ));
    assert_eq!(last_row(&b, &alice).media, Some(hello_gif()));
}

#[test]
fn gif_ephemeral_copy_is_seen_on_my_other_device() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a
        .send_media(&bob, hello_gif(), None, Some(300), NOW, 0, &mut rng)
        .unwrap();
    assert_eq!(
        sent.len(),
        3,
        "one for Bob, one copy and its \"seen\" for the tablet"
    );
    let mine = last_row(&a, &bob);
    assert_eq!(
        (mine.ttl_secs, mine.seen_at, mine.expire_at),
        (Some(300), Some(NOW), Some(NOW + 300))
    );
    let r = NOW + 9;
    t.receive(&sent[1].encode(), "t", r, &mut rng).unwrap();
    let row = last_row(&t, &bob);
    assert_eq!(row.media, Some(hello_gif()));
    assert_eq!(
        (row.ttl_secs, row.seen_at, row.expire_at),
        (Some(300), None, Some(r + UNSEEN_CEILING_SECS))
    );
}

#[test]
fn gif_unknown_provider_is_kept() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let other = MediaRef {
        kind: 1,
        source: crate::media::MediaSource::Provider {
            provider: 2,
            id: "x".into(),
        },
        width: 1,
        height: 1,
    };
    let out =
        p.a.send_media(&b, other.clone(), None, None, NOW, 0, &mut p.rng)
            .unwrap();
    assert!(matches!(
        deliver(&mut p.b, &out[0], &mut p.rng),
        ReceiveOutcome::Message { .. }
    ));
    let got = last_row(&p.b, &a);
    assert_eq!(
        got.media.as_ref().map(|g| g.source.clone()),
        Some(crate::media::MediaSource::Provider {
            provider: 2,
            id: "x".into()
        })
    );
    assert_eq!(got.media, Some(other));
    assert!(!got.placeholder);
}

#[test]
fn gif_invalid_reference_is_refused_on_send() {
    let mut p = pair();
    let b = p.b.fingerprint();
    for gif in [
        MediaRef {
            kind: 1,
            source: crate::media::MediaSource::Provider {
                provider: 0,
                id: "x".into(),
            },
            width: 1,
            height: 1,
        },
        MediaRef {
            kind: 1,
            source: crate::media::MediaSource::Provider {
                provider: 1,
                id: "not_klipy".into(),
            },
            width: 1,
            height: 1,
        },
        MediaRef {
            kind: 1,
            source: crate::media::MediaSource::Provider {
                provider: 1,
                id: String::new(),
            },
            width: 1,
            height: 1,
        },
    ] {
        assert!(matches!(
            p.a.send_media(&b, gif, None, None, NOW, 0, &mut p.rng),
            Err(CoreError::Malformed(_))
        ));
    }
    assert!(matches!(
        p.a.send_media(&b, hello_gif(), None, Some(1), NOW, 0, &mut p.rng),
        Err(CoreError::InvalidTtl)
    ));
    assert_eq!(gif_rows(&p.a, &b), 0);
}

#[test]
fn sync_gif_from_contact_is_rejected() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let b = p.b.fingerprint();
    let body = ExtContent::SyncMedia {
        to: a,
        media: hello_gif(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let out = seal_body(
        &mut p.b,
        &send::Target::Contact(a),
        &body,
        MessageId([0x70; 16]),
        &mut p.rng,
    );
    assert_eq!(reason(deliver(&mut p.a, &out[0].0, &mut p.rng)), NOT_MINE);
    assert_eq!(gif_rows(&p.a, &b), 0);

    // A `Gif` from one of my own devices is not a copy: refused too.
    let (_d, mut a, mut t, mut rng) = linked();
    let body = ExtContent::Media {
        media: hello_gif(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let out = seal_body(
        &mut a,
        &send::Target::OwnDevices,
        &body,
        MessageId([0x71; 16]),
        &mut rng,
    );
    let r = t.receive(&out[0].0.encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(r), "unexpected content for this mailbox");
}

#[test]
fn gif_from_blocked_contact_is_dropped() {
    let mut p = pair();
    let a = p.a.fingerprint();
    let bob = p.a.resolve("bob").unwrap();
    let out =
        p.b.send_media(&a, hello_gif(), None, None, NOW, 0, &mut p.rng)
            .unwrap();
    p.a.block_contact(&bob, NOW, &mut p.rng).unwrap();
    let r = p.a.receive(&out[0].encode(), "t", NOW, &mut p.rng).unwrap();
    assert_eq!(reason(r), "blocked contact");
    assert_eq!(acks_for(&mut p.a, &out[0]), 0);
    assert_eq!(gif_rows(&p.a, &bob), 0);
}

#[test]
fn gif_reply_and_ttl_preserved() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let pk = p.a.send_text(&b, "18 h ?", NOW, &mut p.rng).unwrap();
    deliver(&mut p.b, &pk[0], &mut p.rng);
    let quoted = full_row(&p.b, &a, "18 h ?");
    let out =
        p.b.send_media(
            &a,
            hello_gif(),
            Some(quoted.id),
            Some(300),
            NOW,
            0,
            &mut p.rng,
        )
        .unwrap();
    let mine = last_row(&p.b, &a);
    assert_eq!(mine.reply_to, Some(quoted.message_id));
    assert_eq!(
        mine.reply_ref,
        Some(MessageRef {
            id: quoted.wire_id.unwrap(),
            by_sender: false
        })
    );
    assert_eq!(
        (mine.ttl_secs, mine.seen_at, mine.expire_at),
        (Some(300), Some(NOW), Some(NOW + 300))
    );
    let r = deliver(&mut p.a, &out[0], &mut p.rng);
    assert!(
        matches!(
            r,
            ReceiveOutcome::Message {
                ephemeral: true,
                ..
            }
        ),
        "{r:?}"
    );
    let original = full_row(&p.a, &b, "18 h ?");
    let got = last_row(&p.a, &b);
    assert_eq!(got.media, Some(hello_gif()));
    assert_eq!(got.reply_to, Some(original.message_id));
    assert_eq!(got.reply_ref, mine.reply_ref);
    assert_eq!(
        (got.ttl_secs, got.seen_at, got.expire_at),
        (Some(300), None, Some(NOW + UNSEEN_CEILING_SECS))
    );
    // A text replying to the GIF resolves its quote on both sides.
    let back =
        p.a.send_message(&b, "yes", Some(got.id), None, NOW, &mut p.rng)
            .unwrap();
    assert_eq!(full_row(&p.a, &b, "yes").reply_to, Some(got.message_id));
    deliver(&mut p.b, &back[0], &mut p.rng);
    assert_eq!(full_row(&p.b, &a, "yes").reply_to, Some(mine.message_id));
    // A missing quote writes nothing.
    assert!(matches!(
        p.b.send_media(&a, hello_gif(), Some(i64::MAX), None, NOW, 0, &mut p.rng),
        Err(CoreError::MessageNotFound)
    ));
}

#[test]
fn gif_retry_sends_the_gif_again() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let sent =
        p.a.send_media(&b, hello_gif(), None, None, NOW, 0, &mut p.rng)
            .unwrap();
    let row = last_row(&p.a, &b);
    let late = NOW + 4;
    assert!(p.a.drop_outbox_packet(&sent[0].encode(), late).unwrap());
    assert_eq!(last_row(&p.a, &b).status, MessageStatus::NotDelivered);
    let again =
        p.a.retry_message(row.id, late, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert!(matches!(
        peek_envelope(&p.b, &again[0]).body,
        Body::Ext {
            kind: crate::content::KIND_MEDIA,
            ..
        }
    ));
    p.b.receive(&again[0].encode(), "t", late, &mut p.rng)
        .unwrap();
    let got = last_row(&p.b, &a);
    assert_eq!(got.media, Some(hello_gif()));
    assert_eq!(got.body, "");
}

#[test]
fn gif_survives_history_export() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    let out =
        p.b.send_media(&a, hello_gif(), None, None, NOW, 0, &mut p.rng)
            .unwrap();
    deliver(&mut p.a, &out[0], &mut p.rng);
    p.a.send_media(&b, hello_gif(), None, None, NOW, 0, &mut p.rng)
        .unwrap();
    let contacts = std::collections::HashSet::from([b]);
    let history = history::export(&p.a.store, &contacts).unwrap();
    // Through the wire form, as a linked device reads it.
    let bytes = postcard::to_allocvec(&history).unwrap();
    let history: history::History = postcard::from_bytes(&bytes).unwrap();
    let (_dt, t) = party("t", 9);
    assert_eq!(history::import(&t.store, &history, a, NOW).unwrap(), 4);
    let gifs: Vec<_> = t
        .store
        .all_messages()
        .unwrap()
        .into_iter()
        .filter_map(|m| m.media.map(|g| (m.direction, g)))
        .collect();
    assert_eq!(
        gifs,
        [(Direction::In, hello_gif()), (Direction::Out, hello_gif())]
    );
}

// --- GIF, task 3: consent and synced settings.

/// Delivers every packet queued by `from` to `to` at `now`.
fn deliver_all_at(from: &mut Core, to: &mut Core, now: u64, rng: &mut StdRng) {
    for b in from.pending_outbox(now).unwrap() {
        to.receive(&b, "t", now, rng)
            .expect("a queued packet is delivered");
    }
}

/// A consent with every field set.
fn consent(device: DeviceId, at: u64) -> crate::media::MediaConsent {
    crate::media::MediaConsent {
        warning_version: 2,
        device,
        at,
    }
}

#[test]
fn gif_disabled_by_default() {
    let (_d, a) = party("a", 1);
    let s = a.media_settings().unwrap();
    assert!(s.enabled.is_empty());
    assert!(!s.auto_load);
    assert!(!a.media_allowed(1).unwrap());
}

#[test]
fn enable_records_device_and_date() {
    let (_d, mut a) = party("a", 1);
    let mut rng = StdRng::seed_from_u64(1);
    a.enable_media_provider(1, 2, 1000, &mut rng).unwrap();
    let s = a.media_settings().unwrap();
    assert_eq!(s.enabled.get(&1), Some(&consent(this_device(&a), 1000)));
    assert!(a.media_allowed(1).unwrap());
    // Provider 0 is refused, and so is a provider this client does not know.
    assert!(matches!(
        a.enable_media_provider(0, 1, 1001, &mut rng),
        Err(CoreError::Malformed(_))
    ));
    assert!(matches!(
        a.enable_media_provider(7, 1, 1001, &mut rng),
        Err(CoreError::Malformed(_))
    ));
    a.disable_media_provider(1, 1002, &mut rng).unwrap();
    assert!(!a.media_allowed(1).unwrap());
    assert!(a.media_settings().unwrap().enabled.is_empty());
}

#[test]
fn stale_warning_version_is_not_allowed() {
    let (_d, mut a) = party("a", 1);
    let mut rng = StdRng::seed_from_u64(1);
    a.enable_media_provider(1, 0, NOW, &mut rng).unwrap();
    assert!(!a.media_allowed(1).unwrap());
    a.enable_media_provider(
        1,
        crate::media::MIN_MEDIA_WARNING_VERSION,
        NOW + 1,
        &mut rng,
    )
    .unwrap();
    assert!(a.media_allowed(1).unwrap());
}

#[test]
fn gif_settings_sync_to_other_device() {
    let (_d, mut a, mut t, mut rng) = linked();
    a.enable_media_provider(1, 2, NOW + 10, &mut rng).unwrap();
    a.set_media_auto_load(true, NOW + 11, &mut rng).unwrap();
    deliver_all_at(&mut a, &mut t, NOW + 30, &mut rng);
    assert!(t.media_allowed(1).unwrap());
    let s = t.media_settings().unwrap();
    assert_eq!(s, a.media_settings().unwrap());
    assert_eq!(s.enabled[&1].device, this_device(&a));
    assert!(s.auto_load);
    // And back: a change on T reaches A.
    t.disable_media_provider(1, NOW + 40, &mut rng).unwrap();
    deliver_all_at(&mut t, &mut a, NOW + 50, &mut rng);
    assert!(!a.media_allowed(1).unwrap());
    assert!(a.media_settings().unwrap().auto_load, "kept when disabled");
}

#[test]
fn gif_settings_last_writer_wins() {
    for a_first in [true, false] {
        let (_d, mut a, mut t, mut rng) = linked();
        a.enable_media_provider(1, 2, NOW + 10, &mut rng).unwrap();
        // Disabling a provider T never had is still a change, dated later.
        t.disable_media_provider(1, NOW + 20, &mut rng).unwrap();
        if a_first {
            deliver_all_at(&mut a, &mut t, NOW + 30, &mut rng);
            deliver_all_at(&mut t, &mut a, NOW + 30, &mut rng);
        } else {
            deliver_all_at(&mut t, &mut a, NOW + 30, &mut rng);
            deliver_all_at(&mut a, &mut t, NOW + 30, &mut rng);
        }
        assert!(!a.media_allowed(1).unwrap(), "A, a_first {a_first}");
        assert!(!t.media_allowed(1).unwrap(), "T, a_first {a_first}");
        assert_eq!(a.media_settings().unwrap(), t.media_settings().unwrap());
    }
}

#[test]
fn gif_settings_tie_breaks_on_device_id() {
    let (_d, mut a, mut t, mut rng) = linked();
    a.enable_media_provider(1, 2, NOW + 10, &mut rng).unwrap();
    t.set_media_auto_load(true, NOW + 10, &mut rng).unwrap();
    let winner = if this_device(&a) > this_device(&t) {
        a.media_settings().unwrap()
    } else {
        t.media_settings().unwrap()
    };
    deliver_all_at(&mut a, &mut t, NOW + 30, &mut rng);
    deliver_all_at(&mut t, &mut a, NOW + 30, &mut rng);
    assert_eq!(a.media_settings().unwrap(), winner);
    assert_eq!(t.media_settings().unwrap(), winner);
}

/// `SyncMediaSettings` carrying `settings` dated `at`, sealed by `from` for
/// `target`.
fn gif_settings_packet(
    from: &mut Core,
    target: &send::Target,
    settings: crate::media::MediaSettings,
    at: u64,
    id: u8,
    rng: &mut StdRng,
) -> Packet {
    let body = ExtContent::SyncMediaSettings { settings, at }.to_body();
    seal_body(from, target, &body, MessageId([id; 16]), rng)
        .remove(0)
        .0
}

#[test]
fn gif_settings_from_contact_rejected() {
    let mut p = pair();
    let a_fp = p.a.fingerprint();
    let settings = crate::media::MediaSettings {
        enabled: [(1, consent(this_device(&p.b), NOW))].into(),
        auto_load: true,
        clip_sound: false,
    };
    let pkt = gif_settings_packet(
        &mut p.b,
        &send::Target::Contact(a_fp),
        settings,
        NOW,
        1,
        &mut p.rng,
    );
    let r = p.a.receive(&pkt.encode(), "t", NOW, &mut p.rng).unwrap();
    assert_eq!(reason(r), NOT_MINE);
    assert_eq!(
        p.a.media_settings().unwrap(),
        crate::media::MediaSettings::default()
    );
    assert!(!p.a.media_allowed(1).unwrap());
}

#[test]
fn gif_settings_unknown_provider_kept() {
    let (_d, mut a, mut t, mut rng) = linked();
    let td = this_device(&t);
    let settings = crate::media::MediaSettings {
        enabled: [(1, consent(td, NOW)), (7, consent(td, NOW))].into(),
        auto_load: false,
        clip_sound: false,
    };
    let pkt = gif_settings_packet(
        &mut t,
        &send::Target::OwnDevices,
        settings.clone(),
        NOW + 5,
        1,
        &mut rng,
    );
    assert!(matches!(
        a.receive(&pkt.encode(), "t", NOW + 5, &mut rng).unwrap(),
        ReceiveOutcome::Synced {
            kind: SyncKind::GifSettings,
            ..
        }
    ));
    assert_eq!(a.media_settings().unwrap(), settings);
    assert!(a.media_allowed(1).unwrap());
    assert!(!a.media_allowed(7).unwrap());
    // The next change on A sends provider 7 on, untouched.
    a.set_media_auto_load(true, NOW + 6, &mut rng).unwrap();
    deliver_all_at(&mut a, &mut t, NOW + 30, &mut rng);
    let got = t.media_settings().unwrap();
    assert_eq!(got.enabled, settings.enabled);
    assert!(got.auto_load);
}

#[test]
fn newly_linked_device_gets_gif_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(77);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    a.enable_media_provider(1, 2, NOW, &mut rng).unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut c, req) =
        Core::begin_link(&dir.path().join("c"), &[2; 32], &offer, "c", NOW, &mut rng).unwrap();
    let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
    c.finish_link(&out.bundle, None, NOW).unwrap();
    assert!(!c.media_allowed(1).unwrap());
    deliver_all_at(&mut a, &mut c, NOW + 1, &mut rng);
    assert!(c.media_allowed(1).unwrap());
    assert_eq!(c.media_settings().unwrap(), a.media_settings().unwrap());
}

#[test]
fn gif_consent_is_logged() {
    let (_d, mut a, mut t, mut rng) = linked();
    // Both sides name the device that made the change: A, by its name.
    let me = a.my_devices().into_iter().find(|d| d.this_device).unwrap();
    assert!(!me.name.is_empty());
    let consent_event = |enabled, remote| TransparencyEvent::GifConsent {
        provider: 1,
        enabled,
        remote,
        by: Some((me.id, me.name.clone())),
    };
    a.enable_media_provider(1, 2, NOW + 10, &mut rng).unwrap();
    assert_eq!(count_events(&a, |e| *e == consent_event(true, false)), 1);
    deliver_all_at(&mut a, &mut t, NOW + 30, &mut rng);
    assert_eq!(count_events(&t, |e| *e == consent_event(true, true)), 1);
    assert_eq!(
        count_events(&t, |e| *e
            == TransparencyEvent::SyncApplied {
                kind: SyncKind::GifSettings
            }),
        1
    );
    // A change that leaves the provider as it was logs no consent.
    a.set_media_auto_load(true, NOW + 31, &mut rng).unwrap();
    deliver_all_at(&mut a, &mut t, NOW + 40, &mut rng);
    assert_eq!(
        count_events(&t, |e| matches!(e, TransparencyEvent::GifConsent { .. })),
        1
    );
    a.disable_media_provider(1, NOW + 41, &mut rng).unwrap();
    assert_eq!(count_events(&a, |e| *e == consent_event(false, false)), 1);
    deliver_all_at(&mut a, &mut t, NOW + 50, &mut rng);
    assert_eq!(count_events(&t, |e| *e == consent_event(false, true)), 1);
}

#[test]
fn gif_settings_fit_tier_m() {
    let (_d, mut a, mut t, mut rng) = linked();
    answer_own_session(&mut a, &mut t, &mut rng);
    let wide = crate::media::MediaConsent {
        warning_version: u16::MAX,
        device: DeviceId([0xff; 16]),
        at: u64::MAX,
    };
    let settings = crate::media::MediaSettings {
        enabled: (1..=8).map(|p| (p, wide.clone())).collect(),
        auto_load: true,
        clip_sound: false,
    };
    let pkt = gif_settings_packet(
        &mut a,
        &send::Target::OwnDevices,
        settings,
        u64::MAX,
        1,
        &mut rng,
    );
    assert_eq!(pkt.tier, Tier::M);
}

#[test]
fn stale_consent_logs_no_enabled_event() {
    let (_d, mut a, _t, mut rng) = linked();
    let on =
        |e: &TransparencyEvent| matches!(e, TransparencyEvent::GifConsent { enabled: true, .. });
    // A warning below the minimum does not make Klipy reachable: no claim.
    a.enable_media_provider(1, 0, NOW, &mut rng).unwrap();
    assert!(!a.media_allowed(1).unwrap());
    assert_eq!(
        count_events(&a, |e| matches!(e, TransparencyEvent::GifConsent { .. })),
        0
    );
    a.enable_media_provider(
        1,
        crate::media::MIN_MEDIA_WARNING_VERSION,
        NOW + 1,
        &mut rng,
    )
    .unwrap();
    assert_eq!(count_events(&a, on), 1);
    // Back to a stale version: effectively off, logged as such.
    a.enable_media_provider(1, 0, NOW + 2, &mut rng).unwrap();
    assert_eq!(count_events(&a, on), 1);
    assert_eq!(
        count_events(&a, |e| matches!(
            e,
            TransparencyEvent::GifConsent { enabled: false, .. }
        )),
        1
    );
}

#[test]
fn unknown_provider_by_sync_logs_no_consent() {
    let (_d, mut a, mut t, mut rng) = linked();
    let settings = crate::media::MediaSettings {
        enabled: [(7, consent(this_device(&t), NOW))].into(),
        auto_load: false,
        clip_sound: false,
    };
    let pkt = gif_settings_packet(
        &mut t,
        &send::Target::OwnDevices,
        settings,
        NOW + 5,
        1,
        &mut rng,
    );
    a.receive(&pkt.encode(), "t", NOW + 5, &mut rng).unwrap();
    assert!(a.media_settings().unwrap().enabled.contains_key(&7));
    assert_eq!(
        count_events(&a, |e| matches!(e, TransparencyEvent::GifConsent { .. })),
        0
    );
}

#[test]
fn gif_settings_from_far_future_ignored() {
    let (_d, mut a, mut t, mut rng) = linked();
    let settings = crate::media::MediaSettings {
        enabled: [(1, consent(this_device(&t), NOW))].into(),
        auto_load: true,
        clip_sound: false,
    };
    let now = NOW + 5;
    let too_far = now + super::MAX_FUTURE_SECS + 1;
    let pkt = gif_settings_packet(
        &mut t,
        &send::Target::OwnDevices,
        settings.clone(),
        too_far,
        1,
        &mut rng,
    );
    let r = a.receive(&pkt.encode(), "t", now, &mut rng).unwrap();
    assert!(!matches!(r, ReceiveOutcome::Synced { .. }), "{r:?}");
    assert_eq!(
        a.media_settings().unwrap(),
        crate::media::MediaSettings::default()
    );
    // At the tolerance it is still applied.
    let pkt = gif_settings_packet(
        &mut t,
        &send::Target::OwnDevices,
        settings.clone(),
        now + super::MAX_FUTURE_SECS,
        2,
        &mut rng,
    );
    a.receive(&pkt.encode(), "t", now, &mut rng).unwrap();
    assert_eq!(a.media_settings().unwrap(), settings);
}

// --- GIF, task 4: daily usage counters.

fn usage_day(day: u32, searches: u32, shown: u32, sent: u32) -> MediaUsageDay {
    MediaUsageDay {
        day,
        provider: 1,
        searches,
        shown,
        sent,
        previews: 0,
    }
}

#[test]
fn gif_usage_counts_per_day() {
    let (_d, mut a) = party("a", 1);
    assert!(a.media_usage(7).unwrap().is_empty());
    a.record_media_use(1, MediaUse::Search, 10, 0).unwrap();
    a.record_media_use(1, MediaUse::Search, 20, 0).unwrap();
    a.record_media_use(1, MediaUse::Shown, 30, 0).unwrap();
    a.record_media_use(1, MediaUse::Sent, 86_400 + 5, 0)
        .unwrap();
    assert_eq!(
        a.media_usage(7).unwrap(),
        [usage_day(1, 0, 0, 1), usage_day(0, 2, 1, 0)]
    );
    assert_eq!(a.media_usage(1).unwrap(), [usage_day(1, 0, 0, 1)]);
    assert!(a.media_usage(0).unwrap().is_empty());
    // An earlier day recorded late (clock moved back) lands in its place.
    a.record_media_use(1, MediaUse::Shown, 40, 0).unwrap();
    assert_eq!(
        a.media_usage(7).unwrap(),
        [usage_day(1, 0, 0, 1), usage_day(0, 2, 2, 0)]
    );
}

#[test]
fn gif_usage_keeps_30_days() {
    let (_d, mut a) = party("a", 1);
    for day in 0..40u64 {
        a.record_media_use(1, MediaUse::Search, day * 86_400, 0)
            .unwrap();
    }
    let rows = a.media_usage(255).unwrap();
    assert_eq!(rows.len(), 30);
    assert_eq!(rows[0].day, 39);
    assert_eq!(rows[29].day, 10);
}

#[test]
fn gif_usage_saturates() {
    let (_d, mut a) = party("a", 1);
    a.store
        .put_meta(META_MEDIA_USAGE, &vec![usage_day(0, u32::MAX, 0, 0)])
        .unwrap();
    a.record_media_use(1, MediaUse::Search, 1, 0).unwrap();
    assert_eq!(a.media_usage(1).unwrap(), [usage_day(0, u32::MAX, 0, 0)]);
}

#[test]
fn gif_usage_never_stores_content() {
    // A row holds six numbers and nothing else.
    let (_d, mut a) = party("a", 1);
    a.record_media_use(1, MediaUse::Search, 1, 0).unwrap();
    let raw: Vec<MediaUsageDay> = a.store.get_meta(META_MEDIA_USAGE).unwrap().unwrap();
    assert_eq!(postcard::to_allocvec(&raw).unwrap().len(), 7);
}

#[test]
fn gif_usage_counts_previews() {
    let (_d, mut a) = party("a", 1);
    a.record_media_use(1, MediaUse::Preview, 10, 0).unwrap();
    a.record_media_use(1, MediaUse::Preview, 20, 0).unwrap();
    a.record_media_use(1, MediaUse::Search, 30, 0).unwrap();
    let rows = a.media_usage(1).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].searches, rows[0].previews), (1, 2));
}

/// A day is the device's local date: `(now + offset) / 86_400`. 19:00 at
/// UTC-8 is 03:00 UTC the next day, and still counts on its own date.
#[test]
fn gif_usage_counts_on_the_local_day() {
    const PST: i32 = -8 * 3600;
    // 2026-11-27 19:00 at UTC-8 = 2026-11-28 03:00 UTC.
    let evening = 1_795_834_800;
    let utc_day = u32::try_from(evening / 86_400).unwrap();
    assert_eq!(local_day(evening, 0), utc_day);
    assert_eq!(local_day(evening, PST), utc_day - 1);
    // Ahead of UTC: 20:00 at UTC+2 on the 27th is 18:00 UTC, same date.
    assert_eq!(local_day(evening - 9 * 3600, 2 * 3600), utc_day - 1);
    // Past local midnight at UTC+14 while still the evening before in UTC.
    assert_eq!(local_day(evening - 4 * 3600, 14 * 3600), utc_day);
    // Before 1970 in local time: day 0, never a wrap.
    assert_eq!(local_day(100, PST), 0);
    assert_eq!(local_day(u64::MAX, i32::MAX), u32::MAX);
    let (_d, mut a) = party("a", 1);
    a.record_media_use(1, MediaUse::Search, evening, PST)
        .unwrap();
    // The next morning, local: a new day.
    a.record_media_use(1, MediaUse::Shown, evening + 13 * 3600, PST)
        .unwrap();
    let rows = a.media_usage(7).unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (r.day, r.searches, r.shown))
            .collect::<Vec<_>>(),
        [(utc_day, 0, 1), (utc_day - 1, 1, 0)]
    );
}

/// A GIF sent counts on the sender's local day.
#[test]
fn gif_sent_counts_on_the_local_day() {
    let mut p = pair();
    let b = p.b.fingerprint();
    let evening = 1_795_834_800;
    p.a.send_media(&b, hello_gif(), None, None, evening, -8 * 3600, &mut p.rng)
        .unwrap();
    let rows = p.a.media_usage(1).unwrap();
    assert_eq!(rows[0].day, local_day(evening, -8 * 3600));
    assert_eq!(rows[0].sent, 1);
}

// --- Rescue certificates, task 4: exchange between contacts.

/// Hands every packet in `from`'s send queue to `to` at `now`; returns the
/// outcomes. Packets that are not for `to` come back as `NotForUs`.
fn pump(from: &mut Core, to: &mut Core, now: u64, rng: &mut StdRng) -> Vec<ReceiveOutcome> {
    from.pending_outbox(now)
        .unwrap()
        .iter()
        .map(|bytes| to.receive(bytes, "t", now, rng).unwrap())
        .collect()
}

/// The rescue certificate `c` hands to its contacts (`None`: no root here).
fn own_cert(c: &Core) -> Option<crate::identity::RescueCert> {
    rescue::own_cert(&c.store).unwrap()
}

/// Number of rows, over every column of every table of `c`'s database,
/// that contain `needle`.
fn db_rows_containing(c: &Core, needle: &[u8]) -> usize {
    let conn = c.store.conn();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let mut hits = 0;
    for table in tables {
        let columns: Vec<String> = conn
            .prepare(&format!("PRAGMA table_info(\"{table}\")"))
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for col in columns {
            let sql = format!(
                "SELECT count(*) FROM \"{table}\" WHERE instr(CAST(\"{col}\" AS BLOB), ?1) > 0"
            );
            let n: i64 = conn.query_row(&sql, [needle], |r| r.get(0)).unwrap();
            hits += usize::try_from(n).unwrap();
        }
    }
    hits
}

#[test]
fn accepting_invitation_sends_rescue_key() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let invite = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(invite.deliver(&mut b, NOW, &mut rng));
    assert!(a.store.contact_rescue(bob).unwrap().is_none());
    b.accept_request(&alice, None, NOW, &mut rng).unwrap();
    pump(&mut b, &mut a, NOW, &mut rng);
    let cert = a.store.contact_rescue(bob).unwrap().expect("cert stored");
    assert_eq!(Some(cert.clone()), own_cert(&b));
    cert.verify(&b.contact_card("Bob").unwrap().devices.root)
        .unwrap();
}

#[test]
fn first_authenticated_packet_from_new_contact_sends_rescue_key() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    assert!(b.store.contact_rescue(alice).unwrap().is_none());
    // Bob's first packet to Alice: she answers with her certificate.
    let first = b.send_text(&alice, "salut", NOW, &mut rng).unwrap();
    a.receive(&first[0].encode(), "t", NOW, &mut rng).unwrap();
    pump(&mut a, &mut b, NOW, &mut rng);
    assert_eq!(b.store.contact_rescue(alice).unwrap(), own_cert(&a));
    // Only the first one: a second packet costs Alice an ack and nothing else.
    let sealed = count_events(&a, |e| matches!(e, TransparencyEvent::PacketSealed { .. }));
    let second = b.send_text(&alice, "encore", NOW, &mut rng).unwrap();
    a.receive(&second[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(
        count_events(&a, |e| matches!(e, TransparencyEvent::PacketSealed { .. })),
        sealed
    );
    // Alice's certificate went out, so Bob's follows once he receives it.
    pump(&mut b, &mut a, NOW, &mut rng);
    assert_eq!(a.store.contact_rescue(bob).unwrap(), own_cert(&b));
}

#[test]
fn rescue_key_with_foreign_root_is_refused() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    // pair() queued the genuine certificates; Alice receives Bob's.
    pump(&mut p.b, &mut p.a, NOW, &mut p.rng);
    let genuine = p.a.store.contact_rescue(bob).unwrap();
    assert_eq!(genuine, own_cert(&p.b));
    // A certificate over a bundle of Bob's choosing, signed by another root.
    let other_seed = [9u8; 32];
    let other = RootIdentity::from_seed(&Zeroizing::new(other_seed));
    let cert = crate::identity::RescueKeys::from_seed(&other_seed)
        .unwrap()
        .cert(&other);
    let body = ExtContent::RescueKey { cert }.to_body();
    let packet = seal_body(
        &mut p.b,
        &send::Target::Contact(alice),
        &body,
        MessageId([77; 16]),
        &mut p.rng,
    )
    .remove(0)
    .0;
    let got = p.a.receive(&packet.encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert_eq!(p.a.store.contact_rescue(bob).unwrap(), genuine);
    assert_eq!(
        count_events(&p.a, |e| matches!(
            e,
            TransparencyEvent::RescueKeyRefused { from } if *from == bob
        )),
        1
    );
}

#[test]
fn rescue_key_from_my_own_device_is_unexpected() {
    let (_d, mut a, mut t, mut rng) = linked();
    let cert = own_cert(&a).unwrap();
    let body = ExtContent::RescueKey { cert }.to_body();
    let packet = seal_body(
        &mut a,
        &send::Target::OwnDevices,
        &body,
        MessageId([78; 16]),
        &mut rng,
    )
    .remove(0)
    .0;
    let got = t.receive(&packet.encode(), "t", NOW, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Quarantined { .. }), "{got:?}");
    assert!(t.store.contact_rescue(a.fingerprint()).unwrap().is_none());
}

/// Plaintext envelopes of the packets in `packets` that `to` can open, read
/// without touching `to`'s state: the sessions are rebuilt on copies, in
/// order, from the Initials. `from` is the sending device.
fn open_packets_for(to: &Core, from: DeviceId, packets: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut sessions: Vec<(RatchetState, Vec<u8>)> = Vec::new();
    let mut opened = Vec::new();
    for bytes in packets {
        let Ok(packet) = Packet::decode(bytes) else {
            continue;
        };
        if packet.kind != Kind::Message {
            continue;
        }
        match parse_wire(&packet.payload).unwrap() {
            Wire::Initial {
                ek,
                kem_ct,
                sealed_init,
                msg,
            } => {
                let mut ring = crate::handshake::ring::load_ring(&to.store).unwrap();
                let Ok(init) = crate::envelope::open_initial(
                    &to.device,
                    ring.kem_keys(),
                    &ek,
                    &kem_ct,
                    &sealed_init,
                ) else {
                    continue;
                };
                let Some(pk) = ring.find_mut(init.spk_id, init.pq_id) else {
                    continue;
                };
                let Ok(secrets) = crate::handshake::pqxdh::respond(&to.device, pk, &init) else {
                    continue;
                };
                let mut ratchet = RatchetState::init_responder(&secrets.sk, pk.spk());
                let ad = session_ad(&secrets.ad, &from, &this_device(to));
                if let Ok(pt) = ratchet.decrypt(&msg, &ad, NOW) {
                    opened.push(pt);
                    sessions.push((ratchet, ad));
                }
            }
            Wire::Normal { msg } => {
                for (ratchet, ad) in &mut sessions {
                    if !ratchet.could_open(&msg) {
                        continue;
                    }
                    if let Ok(pt) = ratchet.decrypt(&msg, ad, NOW) {
                        opened.push(pt);
                        break;
                    }
                }
            }
        }
    }
    opened
}

/// A (admin) with a contact C whose certificate it holds, and T linked to A.
/// T is handed everything A queued, the link's packets included; the
/// envelopes T could open (read before T receives them) come with it.
fn linked_with_contact_cert_opened() -> (TempDir, Core, Core, Fingerprint, Vec<Vec<u8>>, StdRng) {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(78);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let (c, _) = Core::create(&dir.path().join("c"), &[4; 32], "c", NOW, &mut rng).unwrap();
    let c_fp = c.fingerprint();
    a.add_contact(
        &c.contact_card("Carol").unwrap(),
        Some("carol"),
        NOW,
        &mut rng,
    )
    .unwrap();
    a.store
        .put_contact_rescue(c_fp, &own_cert(&c).unwrap(), NOW)
        .unwrap();
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (mut t, req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
    let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
    t.finish_link(&out.bundle, None, NOW).unwrap();
    // Traffic for T after the link: a verification and a sent message, as
    // syncs (the link itself reaches T through the bundle only).
    a.mark_verified(&c_fp, NOW, &mut rng).unwrap();
    a.send_text(&c_fp, "hello", NOW, &mut rng).unwrap();
    let queued = a.pending_outbox(NOW).unwrap();
    let opened = open_packets_for(&t, this_device(&a), &queued);
    for bytes in &queued {
        t.receive(bytes, "t", NOW, &mut rng).unwrap();
    }
    (dir, a, t, c_fp, opened, rng)
}

fn linked_with_contact_cert() -> (TempDir, Core, Core, Fingerprint, StdRng) {
    let (d, a, t, c, _, rng) = linked_with_contact_cert_opened();
    (d, a, t, c, rng)
}

#[test]
fn contact_snapshot_carries_contact_rescue_certs() {
    let (_d, a, t, c_fp, _rng) = linked_with_contact_cert();
    let cert = t.store.contact_rescue(c_fp).unwrap().expect("cert copied");
    assert_eq!(Some(cert), a.store.contact_rescue(c_fp).unwrap());
}

#[test]
fn linked_device_never_holds_rescue_keys() {
    let (_d, a, t, _c, opened, _rng) = linked_with_contact_cert_opened();
    assert!(a.rescue.is_some());
    assert!(t.rescue.is_none());
    let seed = a.store.get_meta::<[u8; 32]>(META_ROOT).unwrap().unwrap();
    let keys = crate::identity::RescueKeys::from_seed(&seed).unwrap();
    let needles = [
        seed.to_vec(),
        keys.device.to_bytes().to_vec(),
        postcard::to_allocvec(&keys.prekeys).unwrap(),
    ];
    // The packets A queued for T, decoded: several syncs (devices, contact,
    // card update...), and none carries a rescue secret or the root seed.
    assert!(opened.len() >= 2, "{} packets opened", opened.len());
    for pt in &opened {
        crate::envelope::decode(pt).expect("a well-formed envelope");
        for needle in &needles {
            assert!(!pt.windows(needle.len()).any(|w| w == &needle[..]));
        }
    }
    // The scan sees a secret where it is stored (A's root seed)...
    assert!(opened.iter().all(|pt| !pt.is_empty()));
    assert!(db_rows_containing(&a, &seed) > 0);
    // ...and T's database holds none of them.
    for needle in &needles {
        assert_eq!(db_rows_containing(&t, needle), 0);
    }
    // T has nothing to announce either.
    assert!(
        t.store
            .get_meta::<bool>(rescue::META_RESCUE_ANNOUNCED)
            .unwrap()
            .is_none()
    );
}

#[test]
fn announce_rescue_keys_runs_once() {
    let mut p = pair();
    // Contacts made before this version: no certificate exchanged, and the
    // announcement not done yet (a new identity marks it done, R53).
    p.a.store
        .delete_meta(rescue::META_RESCUE_ANNOUNCED)
        .unwrap();
    p.a.store
        .conn()
        .execute("DELETE FROM contact_rescue", [])
        .unwrap();
    p.b.store
        .conn()
        .execute("DELETE FROM contact_rescue", [])
        .unwrap();
    assert_eq!(p.a.announce_rescue_keys(NOW, &mut p.rng).unwrap(), 1);
    assert_eq!(p.a.announce_rescue_keys(NOW, &mut p.rng).unwrap(), 0);
    pump(&mut p.a, &mut p.b, NOW, &mut p.rng);
    assert_eq!(
        p.b.store.contact_rescue(p.a.fingerprint()).unwrap(),
        own_cert(&p.a)
    );
}

#[test]
fn announce_rescue_keys_does_nothing_without_the_root() {
    let (_d, _a, mut t, _c, mut rng) = linked_with_contact_cert();
    assert_eq!(t.announce_rescue_keys(NOW, &mut rng).unwrap(), 0);
    // Not marked as done: a later admin still announces.
    assert!(
        t.store
            .get_meta::<bool>(rescue::META_RESCUE_ANNOUNCED)
            .unwrap()
            .is_none()
    );
}

#[test]
fn new_admin_derives_rescue_keys_after_transfer() {
    let (_d, mut a, mut t, mut rng) = linked();
    let t_id = this_device(&t);
    let before = own_cert(&a).unwrap();
    assert!(t.rescue.is_none());
    a.transfer_admin(t_id, NOW, &mut rng).unwrap();
    pump(&mut a, &mut t, NOW, &mut rng);
    pump(&mut t, &mut a, NOW, &mut rng);
    // Same root, same derived keys: T hands out the certificate A did.
    assert_eq!(own_cert(&t), Some(before.clone()));
    assert!(t.rescue.is_some());
    assert!(a.rescue.is_none());
    // The keys kept in memory follow the root: T now watches the rescue
    // mailbox, A no longer does; neither proves it owns it (R52).
    let rescue = *before.device();
    let day = day_of(NOW);
    let mailbox = rescue_mailbox(&rescue, day).unwrap();
    let hash = [0x5Au8; 32];
    assert!(
        t.watched_rescue_mailboxes(NOW)
            .iter()
            .any(|(m, _)| *m == mailbox)
    );
    assert!(t.watched_mailboxes(NOW).unwrap().contains(&mailbox));
    assert!(t.sign_intro_ownership(&mailbox, day, &hash).is_none());
    assert!(a.watched_rescue_mailboxes(NOW).is_empty());
    assert!(!a.watched_mailboxes(NOW).unwrap().contains(&mailbox));
    assert!(a.sign_intro_ownership(&mailbox, day, &hash).is_none());
}

/// Alice with Bob as a contact and the first packet from Bob already
/// received (Alice's certificate for Bob queued, not deposited).
fn alice_got_bobs_first_packet() -> (TempDir, Core, TempDir, Core, StdRng) {
    let (da, mut a, db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let first = b.send_text(&alice, "salut", NOW, &mut rng).unwrap();
    a.receive(&first[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(outbox_of(&mut a, Kind::Message, NOW), 1);
    (da, a, db, b, rng)
}

#[test]
fn rescue_key_is_sent_again_after_remove_and_readd() {
    let (_da, mut a, _db, mut b, mut rng) = alice_got_bobs_first_packet();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    // Alice removes Bob before depositing: the queued certificate goes with him.
    a.remove_contact(&bob, NOW, &mut rng).unwrap();
    assert_eq!(outbox_of(&mut a, Kind::Message, NOW), 0);
    // Both add each other again, and Bob writes anew.
    a.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    b.remove_contact(&alice, NOW, &mut rng).unwrap();
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let again = b.send_text(&alice, "re-salut", NOW, &mut rng).unwrap();
    a.receive(&again[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(outbox_of(&mut a, Kind::Message, NOW), 1);
    pump(&mut a, &mut b, NOW, &mut rng);
    assert_eq!(b.store.contact_rescue(alice).unwrap(), own_cert(&a));
}

#[test]
fn rescue_key_that_expired_unsent_is_sent_again() {
    let (_da, mut a, _db, mut b, mut rng) = alice_got_bobs_first_packet();
    let alice = a.fingerprint();
    // Never deposited, and past its lifetime.
    let later = NOW + DEFAULT_TTL_SECS + 2 * 86_400;
    assert_eq!(outbox_of(&mut a, Kind::Message, later), 0);
    let next = b.send_text(&alice, "toujours là", later, &mut rng).unwrap();
    a.receive(&next[0].encode(), "t", later, &mut rng).unwrap();
    assert_eq!(outbox_of(&mut a, Kind::Message, later), 1);
    pump(&mut a, &mut b, later, &mut rng);
    assert_eq!(b.store.contact_rescue(alice).unwrap(), own_cert(&a));
}

#[test]
fn rescue_key_still_queued_or_acked_is_not_sent_again() {
    let (_da, mut a, _db, mut b, mut rng) = alice_got_bobs_first_packet();
    let alice = a.fingerprint();
    let sealed =
        |c: &Core| count_events(c, |e| matches!(e, TransparencyEvent::PacketSealed { .. }));
    // Still queued.
    let before = sealed(&a);
    let next = b.send_text(&alice, "deux", NOW, &mut rng).unwrap();
    a.receive(&next[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(sealed(&a), before);
    // Delivered and acked: still not.
    pump(&mut a, &mut b, NOW, &mut rng);
    pump(&mut b, &mut a, NOW, &mut rng);
    let before = sealed(&a);
    let next = b.send_text(&alice, "trois", NOW, &mut rng).unwrap();
    a.receive(&next[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(sealed(&a), before);
}

// --- Rescue delivery state: `ever_acked`, `Rescued`, receipt by fingerprint.

/// Records a pending rescue packet `id` to `fp` carrying `messages`, queued
/// for `expires_at`, as the rescue sender will (nothing sends one yet).
fn put_rescue(
    c: &mut Core,
    fp: Fingerprint,
    id: u8,
    messages: &[MessageId],
    expires_at: u64,
    bytes: &Packet,
) {
    c.store
        .transaction(|tx| {
            tx.insert_rescue_packet(PacketId([id; 16]), fp, NOW, messages)?;
            tx.outbox_put(
                PacketId([id; 16]),
                &bytes.encode(),
                Kind::Message,
                expires_at,
                NOW,
                None,
            )?;
            for m in messages {
                delivery::recompute_message_status(tx, *m)?;
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn ack_sets_ever_acked() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    // A rescue was sent twice without an answer.
    p.a.store.put_rescue_send(bob, NOW - 10, 2).unwrap();
    let sent = p.a.send_text(&bob, "ack me", NOW, &mut p.rng).unwrap();
    p.a.store
        .conn()
        .execute("UPDATE contacts SET ever_acked = 0", [])
        .unwrap();
    assert!(!p.a.store.ever_acked(bob).unwrap());
    let ack = ack_from(&mut p.b, &sent[0], &mut p.rng).unwrap();
    p.a.receive(&ack.encode(), "t", NOW + 1, &mut p.rng)
        .unwrap();
    assert!(p.a.store.ever_acked(bob).unwrap());
    assert_eq!(p.a.store.rescue_send(bob).unwrap(), Some((NOW - 10, 0)));
}

#[test]
fn ack_of_my_own_device_does_not_set_ever_acked() {
    let (_dir, mut a, mut tablet, mut rng) = linked();
    let (_db, b) = party("b", 2);
    let bob = b.fingerprint();
    a.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let sent = a.send_text(&bob, "copy", NOW, &mut rng).unwrap();
    let own: Vec<Packet> = a
        .pending_outbox(NOW)
        .unwrap()
        .iter()
        .map(|b| Packet::decode(b).unwrap())
        .filter(|p| p.kind == Kind::Message && !sent.iter().any(|s| s.id == p.id))
        .collect();
    assert!(!own.is_empty());
    a.store.put_rescue_send(bob, NOW, 1).unwrap();
    for packet in &own {
        tablet
            .receive(&packet.encode(), "t", NOW, &mut rng)
            .unwrap();
    }
    let acks = acks_of(&mut tablet, NOW);
    assert!(!acks.is_empty());
    for ack in &acks {
        let got = a.receive(&ack.encode(), "t", NOW + 1, &mut rng).unwrap();
        assert!(matches!(got, ReceiveOutcome::AckReceived { .. }), "{got:?}");
    }
    assert!(!a.store.ever_acked(bob).unwrap());
    assert_eq!(a.store.rescue_send(bob).unwrap(), Some((NOW, 1)));
}

#[test]
fn rescued_status_while_rescue_packet_on_network() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "lost", NOW, &mut p.rng).unwrap();
    let mid = message_id_of(&p.a, &bob, "lost");
    p.a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::OnNetwork);
    // A rescue packet queued: Rescued, and still once it is deposited.
    put_rescue(&mut p.a, bob, 0x51, &[mid], NOW + 86_400, &sent[0]);
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Rescued);
    p.a.take_delivery_changes();
    p.a.record_deposit(PacketId([0x51; 16]), NODE, NOW + 2)
        .unwrap();
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Rescued);
    assert_eq!(
        p.a.store.rescue_packets_for_message(mid).unwrap(),
        [MessageStatus::OnNetwork]
    );
    assert_eq!(
        p.a.take_delivery_changes(),
        vec![(bob, row_of(&p.a, &bob, "lost"))]
    );
    // The contact's own ack beats it.
    let ack = ack_from(&mut p.b, &sent[0], &mut p.rng).unwrap();
    p.a.receive(&ack.encode(), "t", NOW + 3, &mut p.rng)
        .unwrap();
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Received);
}

#[test]
fn expired_rescue_packet_makes_message_not_delivered() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "gone", NOW, &mut p.rng).unwrap();
    cap_auto_resends(&p.a);
    let mid = message_id_of(&p.a, &bob, "gone");
    let expires = u64::from(sent[0].expires_at);
    p.a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    put_rescue(&mut p.a, bob, 0x52, &[mid], expires + 100, &sent[0]);
    p.a.record_deposit(PacketId([0x52; 16]), NODE, NOW + 2)
        .unwrap();
    // The message packet is lost on the network (verdict), but the rescue
    // one is still out there: the message stays rescued.
    assert!(p.a.confirm_expired(sent[0].id, expires + 1).unwrap());
    assert_eq!(status_of(&p.a, &bob, "gone"), MessageStatus::Rescued);
    p.a.take_failed_notices();
    // Then the rescue packet is lost too.
    assert!(
        p.a.awaiting_verdict(expires + 101)
            .unwrap()
            .iter()
            .any(|(id, _)| *id == PacketId([0x52; 16]))
    );
    assert!(
        p.a.confirm_expired(PacketId([0x52; 16]), expires + 101)
            .unwrap()
    );
    assert_eq!(status_of(&p.a, &bob, "gone"), MessageStatus::NotDelivered);
    assert_eq!(
        p.a.take_failed_notices(),
        vec![(bob, row_of(&p.a, &bob, "gone"))]
    );
    assert_eq!(
        p.a.store.rescue_packets_for_message(mid).unwrap(),
        [MessageStatus::NotDelivered]
    );
    assert!(
        !p.a.confirm_expired(PacketId([0x52; 16]), expires + 102)
            .unwrap()
    );
}

#[test]
fn rescue_packet_expiring_before_deposit_falls_back_to_deliveries() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "never", NOW, &mut p.rng).unwrap();
    let mid = message_id_of(&p.a, &bob, "never");
    put_rescue(&mut p.a, bob, 0x53, &[mid], NOW + 50, &sent[0]);
    assert_eq!(status_of(&p.a, &bob, "never"), MessageStatus::Rescued);
    // The rescue packet expires first: the message goes back to Pending.
    p.a.expire_due(NOW + 51).unwrap();
    assert_eq!(status_of(&p.a, &bob, "never"), MessageStatus::Pending);
    assert!(p.a.take_failed_notices().is_empty());
    // Then its own packet: now it fails.
    p.a.expire_due(u64::from(sent[0].expires_at) + 1).unwrap();
    assert_eq!(status_of(&p.a, &bob, "never"), MessageStatus::NotDelivered);
}

/// Alice sent "salut" to Bob's phone only, still queued, and a rescue packet
/// for it is on the network. Bob's tablet, which is in Bob's card but got no packet, knows Alice.
fn alice_rescued_to_bobs_phone() -> (TempDir, TempDir, Core, Core, Core, StdRng, MessageId) {
    let (da, db, mut a, b, mut bt, mut rng) = alice_and_bob_with_tablet();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "salut", NOW, &mut rng).unwrap();
    let mid = message_id_of(&a, &bob, "salut");
    // Only the phone was a recipient.
    let tablet = bt.device.public().id();
    bt.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    a.store
        .conn()
        .execute(
            "DELETE FROM deliveries WHERE device = ?1",
            [tablet.0.as_slice()],
        )
        .unwrap();
    put_rescue(&mut a, bob, 0x54, &[mid], NOW + 7 * 86_400, &sent[0]);
    a.record_deposit(PacketId([0x54; 16]), NODE, NOW + 2)
        .unwrap();
    assert_eq!(status_of(&a, &bob, "salut"), MessageStatus::Rescued);
    a.store.put_rescue_send(bob, NOW, 2).unwrap();
    (da, db, a, b, bt, rng, mid)
}

#[test]
fn request_accepted_from_new_device_marks_rescued_received() {
    let (_da, _db, mut a, b, mut bt, mut rng, mid) = alice_rescued_to_bobs_phone();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let body = ExtContent::RequestAccepted {
        replayed: vec![mid],
    }
    .to_body();
    let accepted = seal_body(
        &mut bt,
        &send::Target::Contact(alice),
        &body,
        MessageId([9; 16]),
        &mut rng,
    )
    .remove(0)
    .0;
    let at = NOW + 60;
    a.take_delivery_changes();
    let got = a.receive(&accepted.encode(), "t", at, &mut rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert_eq!(status_of(&a, &bob, "salut"), MessageStatus::Received);
    assert_eq!(
        a.store.rescue_packets_for_message(mid).unwrap(),
        [MessageStatus::Received]
    );
    // The phone's delivery too, though the tablet answered.
    assert_eq!(
        count_table(&a, "deliveries WHERE own = 0 AND status = 3"),
        1
    );
    // Its packets left the queue, and the rescue sender may try again.
    assert_eq!(outbox_row(&a, PacketId([0x54; 16])), None);
    assert_eq!(a.store.rescue_send(bob).unwrap(), Some((NOW, 0)));
    assert_eq!(
        a.take_delivery_changes(),
        vec![(bob, row_of(&a, &bob, "salut"))]
    );
}

#[test]
fn request_accepted_from_unlisted_device_is_ignored() {
    let (_da, _db, mut a, b, _bt, mut rng, mid) = alice_rescued_to_bobs_phone();
    let bob = b.fingerprint();
    let stranger = DeviceId([0xee; 16]);
    let marked = a
        .store
        .transaction(|tx| {
            delivery::mark_received_by_fingerprint(tx, bob, stranger, &[mid], NOW + 5)
        })
        .unwrap();
    assert_eq!(marked, 0);
    assert_eq!(status_of(&a, &bob, "salut"), MessageStatus::Rescued);
    assert_eq!(
        a.store.rescue_packets_for_message(mid).unwrap(),
        [MessageStatus::OnNetwork]
    );
    assert_eq!(a.store.rescue_send(bob).unwrap(), Some((NOW, 2)));
    // A listed device of another contact does not count either.
    let (_dc, c) = party("c", 7);
    a.add_contact(&c.contact_card("Carol").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let marked = a
        .store
        .transaction(|tx| {
            delivery::mark_received_by_fingerprint(
                tx,
                c.fingerprint(),
                c.device.public().id(),
                &[mid],
                NOW + 5,
            )
        })
        .unwrap();
    assert_eq!(marked, 0);
    assert_eq!(status_of(&a, &bob, "salut"), MessageStatus::Rescued);
}

#[test]
fn receipt_of_one_message_settles_the_whole_rescue_packet() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let one = p.a.send_text(&bob, "one", NOW, &mut p.rng).unwrap();
    p.a.send_text(&bob, "two", NOW, &mut p.rng).unwrap();
    let (m1, m2) = (
        message_id_of(&p.a, &bob, "one"),
        message_id_of(&p.a, &bob, "two"),
    );
    put_rescue(&mut p.a, bob, 0x55, &[m1, m2], NOW + 86_400, &one[0]);
    assert_eq!(status_of(&p.a, &bob, "one"), MessageStatus::Rescued);
    assert_eq!(status_of(&p.a, &bob, "two"), MessageStatus::Rescued);
    p.a.take_delivery_changes();
    // Only "one" is replayed, by a device of Bob's card.
    let sender = p.b.device.public().id();
    let marked = p
        .a
        .store
        .transaction(|tx| delivery::mark_received_by_fingerprint(tx, bob, sender, &[m1], NOW + 5))
        .unwrap();
    assert_eq!(marked, 2);
    assert_eq!(status_of(&p.a, &bob, "one"), MessageStatus::Received);
    assert_eq!(status_of(&p.a, &bob, "two"), MessageStatus::Received);
    let mut changes = p.a.take_delivery_changes();
    changes.sort_by_key(|c| c.1);
    let mut expected = vec![
        (bob, row_of(&p.a, &bob, "one")),
        (bob, row_of(&p.a, &bob, "two")),
    ];
    expected.sort_by_key(|c| c.1);
    assert_eq!(changes, expected);
}

// --- Rescue copies, task 6: sending them.

/// `settled_pair` where Alice holds Bob's rescue certificate; Bob already
/// acknowledged one of her packets.
fn rescue_pair() -> Pair {
    let p = settled_pair();
    let bob = p.b.fingerprint();
    p.a.store
        .put_contact_rescue(bob, &own_cert(&p.b).unwrap(), NOW)
        .unwrap();
    assert!(p.a.store.ever_acked(bob).unwrap());
    p
}

/// Alice's text `text` to Bob, sent at `at` and deposited at once, never
/// acknowledged.
fn deposited_text(p: &mut Pair, text: &str, at: u64) -> Packet {
    let bob = p.b.fingerprint();
    let mut sent = p.a.send_text(&bob, text, at, &mut p.rng).unwrap();
    p.a.record_deposit(sent[0].id, NODE, at).unwrap();
    sent.remove(0)
}

/// The rescue packets `c` still holds in its send queue, oldest first.
fn queued_rescues(c: &Core) -> Vec<Packet> {
    c.store
        .conn()
        .prepare(
            "SELECT o.bytes FROM outbox o JOIN rescue_packets r ON r.packet_id = o.packet_id \
             ORDER BY r.sent_at, r.rowid",
        )
        .unwrap()
        .query_map([], |r| r.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|b| Packet::decode(&b.unwrap()).unwrap())
        .collect()
}

/// Opens `packet` as the rescue device of `to` would (keys derived from its
/// root seed), the Initial sent by `from`; nothing of `to` is touched.
fn open_rescue(to: &Core, from: DeviceId, packet: &Packet) -> Envelope {
    let seed = to.store.get_meta::<[u8; 32]>(META_ROOT).unwrap().unwrap();
    let mut keys = crate::identity::RescueKeys::from_seed(&seed).unwrap();
    let Wire::Initial {
        ek,
        kem_ct,
        sealed_init,
        msg,
    } = parse_wire(&packet.payload).unwrap()
    else {
        panic!("Initial expected");
    };
    let kem = [keys.prekeys.pq_dk()];
    let init =
        crate::envelope::open_initial(&keys.device, kem, &ek, &kem_ct, &sealed_init).unwrap();
    let secrets = crate::handshake::pqxdh::respond(&keys.device, &mut keys.prekeys, &init).unwrap();
    let mut ratchet = RatchetState::init_responder(&secrets.sk, keys.prekeys.spk());
    let ad = session_ad(&secrets.ad, &from, &keys.device.public().id());
    let pt = ratchet.decrypt(&msg, &ad, NOW).unwrap();
    crate::envelope::decode(&pt).unwrap()
}

/// The three packets of the last rescue copy `c` queued: the Initial, the
/// card, the messages.
fn last_copy(c: &Core) -> Vec<Packet> {
    let mut all = queued_rescues(c);
    assert!(all.len() >= 3, "a rescue copy is three packets");
    all.split_off(all.len() - 3)
}

/// Opens the packets of a rescue copy as the rescue device of `to` would,
/// sent by `from`: the Initial, then each `Normal` of its session, all in
/// one mailbox.
fn open_copy(to: &Core, from: DeviceId, packets: &[Packet]) -> Vec<Envelope> {
    let seed = to.store.get_meta::<[u8; 32]>(META_ROOT).unwrap().unwrap();
    let mut keys = crate::identity::RescueKeys::from_seed(&seed).unwrap();
    let Wire::Initial {
        ek,
        kem_ct,
        sealed_init,
        msg,
    } = parse_wire(&packets[0].payload).unwrap()
    else {
        panic!("Initial expected");
    };
    let kem = [keys.prekeys.pq_dk()];
    let init =
        crate::envelope::open_initial(&keys.device, kem, &ek, &kem_ct, &sealed_init).unwrap();
    let secrets = crate::handshake::pqxdh::respond(&keys.device, &mut keys.prekeys, &init).unwrap();
    let mut ratchet = RatchetState::init_responder(&secrets.sk, keys.prekeys.spk());
    let ad = session_ad(&secrets.ad, &from, &keys.device.public().id());
    let mut out = vec![crate::envelope::decode(&ratchet.decrypt(&msg, &ad, NOW).unwrap()).unwrap()];
    for p in &packets[1..] {
        assert_eq!(p.mailbox, packets[0].mailbox);
        let Wire::Normal { msg } = parse_wire(&p.payload).unwrap() else {
            panic!("Normal expected");
        };
        out.push(crate::envelope::decode(&ratchet.decrypt(&msg, &ad, NOW).unwrap()).unwrap());
    }
    out
}

fn ext_of(env: &Envelope) -> ExtContent {
    let Body::Ext { kind, data, .. } = &env.body else {
        panic!("Ext expected, got {:?}", env.body);
    };
    ExtContent::decode(*kind, data).unwrap().unwrap()
}

/// The card and messages of an opened rescue copy (`open_copy`): a first
/// packet without message, the card it announces, then the messages.
fn rescued_content(envs: &[Envelope]) -> (ContactCard, Vec<crate::content::RescuedMessage>) {
    let [first, card, last] = envs else {
        panic!("three packets expected");
    };
    let ExtContent::Rescue {
        card_hash,
        messages,
    } = ext_of(first)
    else {
        panic!("Rescue expected");
    };
    assert!(messages.is_empty());
    let ExtContent::ContactRequestCard { card } = ext_of(card) else {
        panic!("ContactRequestCard expected");
    };
    assert_eq!(crate::content::card_hash(&card), card_hash);
    let ExtContent::Rescue {
        card_hash: again,
        messages,
    } = ext_of(last)
    else {
        panic!("Rescue expected");
    };
    assert_eq!(again, card_hash);
    (*card, messages)
}

/// The messages carried by the last rescue copy `a` queued for `b`.
fn last_rescue_messages(a: &Core, b: &Core) -> Vec<crate::content::RescuedMessage> {
    rescued_content(&open_copy(b, this_device(a), &last_copy(a))).1
}

fn rescue_sent_at(c: &Core, message: MessageId) -> Option<i64> {
    c.store
        .conn()
        .query_row(
            "SELECT rescue_sent_at FROM messages WHERE message_id = ?1",
            [message.0.as_slice()],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn rescue_sent_after_48h_without_ack() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    deposited_text(&mut p, "lost", NOW);
    let mid = message_id_of(&p.a, &bob, "lost");
    let at = NOW + RESCUE_AFTER_SECS + 1;
    p.a.take_delivery_changes();
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Rescued);
    assert_eq!(rescue_sent_at(&p.a, mid), Some(i(at)));
    assert_eq!(
        p.a.take_delivery_changes(),
        vec![(bob, row_of(&p.a, &bob, "lost"))]
    );
    // A genuine Initial in the rescue device's introduction mailbox, tier L,
    // expiring like any message.
    let cert = p.a.store.contact_rescue(bob).unwrap().unwrap();
    let packets = queued_rescues(&p.a);
    assert_eq!(packets.len(), 3);
    let packet = &packets[2];
    for p in &packets {
        assert_eq!(
            p.mailbox,
            rescue_mailbox(cert.device(), day_of(at)).unwrap()
        );
        assert_eq!(p.kind, Kind::Message);
        assert_eq!(p.expires_at, crate::envelope::sealed_expiry(at));
    }
    assert_eq!(packets[0].tier, Tier::L);
    // Only Bob's rescue device opens it: my card and the message.
    let (card, messages) = rescued_content(&open_copy(&p.b, this_device(&p.a), &packets));
    assert_eq!(card.fingerprint(), p.a.fingerprint());
    assert_eq!(
        messages,
        vec![crate::content::RescuedMessage {
            id: mid,
            sent_at: NOW,
            body: crate::content::RescuedBody::Text("lost".into()),
        }]
    );
    // Its own row, no delivery, no session kept with the rescue device.
    assert_eq!(
        p.a.store.rescue_packets_for_message(mid).unwrap(),
        [MessageStatus::Pending]
    );
    assert_eq!(
        count_table(
            &p.a,
            &format!(
                "deliveries WHERE packet_id = x'{}'",
                packet
                    .id
                    .0
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            )
        ),
        0
    );
    assert!(
        p.a.store
            .sessions_for(bob, cert.device().id())
            .unwrap()
            .is_empty()
    );
    assert_eq!(p.a.store.rescue_send(bob).unwrap(), Some((at, 1)));
    assert_eq!(
        count_events(&p.a, |e| matches!(
            e,
            TransparencyEvent::RescueSent { to, messages: 1 } if *to == bob
        )),
        1
    );
    // Nothing more within the interval.
    assert_eq!(p.a.send_rescues(at + 60, &mut p.rng).unwrap(), 0);
}

#[test]
fn no_rescue_before_48h() {
    let mut p = rescue_pair();
    deposited_text(&mut p, "lost", NOW);
    assert_eq!(
        p.a.send_rescues(NOW + RESCUE_AFTER_SECS - 1, &mut p.rng)
            .unwrap(),
        0
    );
    assert!(queued_rescues(&p.a).is_empty());
    assert_eq!(
        p.a.send_rescues(NOW + RESCUE_AFTER_SECS, &mut p.rng)
            .unwrap(),
        1
    );
}

#[test]
fn no_rescue_for_undeposited_message() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    p.a.send_text(&bob, "never left", NOW, &mut p.rng).unwrap();
    for at in [NOW + RESCUE_AFTER_SECS + 1, NOW + 8 * 86_400] {
        p.a.expire_due(at).unwrap();
        assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 0);
    }
    assert!(queued_rescues(&p.a).is_empty());
    assert_eq!(p.a.store.rescue_send(bob).unwrap(), None);
}

#[test]
fn deposited_then_expired_message_stays_eligible_within_the_ack_window() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    let sent = deposited_text(&mut p, "lost", NOW);
    let mid = message_id_of(&p.a, &bob, "lost");
    // Day 7: the message packet is confirmed lost on the network, before
    // any copy left (no sync since day 0).
    let expires = u64::from(sent.expires_at);
    assert!(p.a.confirm_expired(sent.id, expires + 1).unwrap());
    let at = expires + 2;
    p.a.expire_due(at).unwrap();
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::NotDelivered);
    // The message failed, but is still within the 8-day ack window (R58):
    // it goes in the copy.
    assert!(at - NOW <= rescue::RESCUE_MAX_AGE_SECS);
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
    let messages = last_rescue_messages(&p.a, &p.b);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].id, mid);
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Rescued);
    assert_eq!(rescue_sent_at(&p.a, mid), Some(i(at)));
    assert_eq!(p.a.store.rescue_send(bob).unwrap(), Some((at, 1)));
}

/// Alice's text "lost" to Bob, its own packet confirmed lost, then its
/// rescue copy deposited: the copy's packets, and the message's own expiry
/// passed. The automatic resends are used up.
fn deposited_rescue(p: &mut Pair) -> Vec<Packet> {
    let sent = deposited_text(p, "lost", NOW);
    cap_auto_resends(&p.a);
    let at = NOW + RESCUE_AFTER_SECS;
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
    let copy = queued_rescues(&p.a);
    assert_eq!(copy.len(), 3);
    for packet in &copy {
        p.a.record_deposit(packet.id, NODE, at + 1).unwrap();
    }
    let own = u64::from(sent.expires_at) + 1;
    p.a.expire_due(own).unwrap();
    assert!(p.a.confirm_expired(sent.id, own).unwrap());
    let bob = p.b.fingerprint();
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Rescued);
    p.a.take_failed_notices();
    copy
}

#[test]
fn deposited_rescue_waits_for_its_verdict_past_expiry() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    let copy = deposited_rescue(&mut p);
    let after = copy.iter().map(|c| u64::from(c.expires_at)).max().unwrap() + 1;
    // Every read and every sync expires the due packets first.
    p.a.expire_due(after).unwrap();
    let mut awaiting: Vec<PacketId> =
        p.a.awaiting_verdict(after)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
    awaiting.sort_by_key(|id| id.0);
    let mut expected: Vec<PacketId> = copy.iter().map(|c| c.id).collect();
    expected.sort_by_key(|id| id.0);
    assert_eq!(awaiting, expected);
    // Never deposited again meanwhile.
    assert!(p.a.pending_outbox(after).unwrap().is_empty());
    for packet in &copy {
        assert!(p.a.confirm_expired(packet.id, after).unwrap());
    }
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::NotDelivered);
    let row = row_of(&p.a, &bob, "lost");
    assert_eq!(p.a.take_failed_notices(), vec![(bob, row)]);
    assert_eq!(
        p.a.retry_message(row, after, NetKind::Wifi, &mut p.rng)
            .unwrap()
            .len(),
        1,
        "Retry works"
    );
}

/// As a message whose verdict never came stays `OnNetwork`
/// (`verdict_never_given_ends_past_the_ack_grace_on_the_network`), one
/// whose rescue copy had none stays `Rescued`: the clock alone proves no loss.
#[test]
fn rescue_verdict_never_given_ends_past_the_ack_grace_rescued() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    let copy = deposited_rescue(&mut p);
    let last = u64::from(copy[0].expires_at) + ACK_GRACE_SECS;
    p.a.expire_due(last).unwrap();
    assert_eq!(p.a.awaiting_verdict(last).unwrap().len(), 3);
    p.a.expire_due(last + 1).unwrap();
    assert!(p.a.awaiting_verdict(last + 1).unwrap().is_empty());
    assert!(queued_rescues(&p.a).is_empty(), "dropped from the queue");
    assert!(!p.a.confirm_expired(copy[2].id, last + 1).unwrap());
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Rescued);
    assert!(p.a.take_failed_notices().is_empty());
}

#[test]
fn no_rescue_without_ever_acked() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    deposited_text(&mut p, "lost", NOW);
    p.a.store
        .conn()
        .execute("UPDATE contacts SET ever_acked = 0", [])
        .unwrap();
    let at = NOW + RESCUE_AFTER_SECS + 1;
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 0);
    p.a.store.set_ever_acked(bob).unwrap();
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
}

#[test]
fn no_rescue_without_cert() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    deposited_text(&mut p, "lost", NOW);
    let at = NOW + RESCUE_AFTER_SECS + 1;
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 0);
    assert!(queued_rescues(&p.a).is_empty());
    p.a.store
        .put_contact_rescue(bob, &own_cert(&p.b).unwrap(), NOW)
        .unwrap();
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
}

#[test]
fn one_rescue_per_7_days_across_my_devices() {
    let (_dir, mut a, mut tablet, mut rng) = linked();
    let (_db, b) = party("b", 2);
    let bob = b.fingerprint();
    a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    deliver_all_at(&mut a, &mut tablet, NOW, &mut rng);
    assert!(tablet.resolve("bob").is_ok());
    // Both devices hold Bob's certificate, he answered both, and each has
    // a message to him deposited and never acknowledged.
    for (c, text) in [(&mut a, "from a"), (&mut tablet, "from tablet")] {
        c.store
            .put_contact_rescue(bob, &own_cert(&b).unwrap(), NOW)
            .unwrap();
        c.store.set_ever_acked(bob).unwrap();
        let sent = c.send_text(&bob, text, NOW, &mut rng).unwrap();
        c.record_deposit(sent[0].id, NODE, NOW).unwrap();
    }
    let at = NOW + RESCUE_AFTER_SECS + 1;
    // The tablet alone would send one.
    assert_eq!(rescue::rescue_due(&tablet.store, bob, at).unwrap(), Some(0));
    assert_eq!(a.send_rescues(at, &mut rng).unwrap(), 1);
    // The copy is shared: the tablet learns it and sends nothing.
    deliver_all_at(&mut a, &mut tablet, at, &mut rng);
    assert_eq!(tablet.store.rescue_send(bob).unwrap(), Some((at, 1)));
    assert_eq!(tablet.send_rescues(at + 60, &mut rng).unwrap(), 0);
    assert!(queued_rescues(&tablet).is_empty());
    // A week later, the tablet's turn counts the copy A sent (card only:
    // the message is past the ack window by then, R58, R60).
    let next = at + RESCUE_INTERVAL_SECS;
    assert_eq!(tablet.send_rescues(next, &mut rng).unwrap(), 1);
    assert_eq!(tablet.store.rescue_send(bob).unwrap(), Some((next, 2)));
    // An older copy arriving late changes nothing.
    assert!(!rescue::apply_sync_rescue(&tablet.store, bob, at, 1, at).unwrap());
    assert_eq!(tablet.store.rescue_send(bob).unwrap(), Some((next, 2)));
    // A copy dated far ahead (a skewed or compromised device) is taken an
    // hour ahead at most: it holds the copies back one interval, not forever.
    let later = next + 10;
    assert!(rescue::apply_sync_rescue(&tablet.store, bob, u64::MAX, 0, later).unwrap());
    assert_eq!(
        tablet.store.rescue_send(bob).unwrap(),
        Some((later + 3_600, 0))
    );
}

#[test]
fn rescue_stops_after_two_unanswered_and_resumes_after_ack() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    deposited_text(&mut p, "lost", NOW);
    let t1 = NOW + RESCUE_AFTER_SECS;
    let t2 = t1 + RESCUE_INTERVAL_SECS;
    let t3 = t2 + RESCUE_INTERVAL_SECS;
    assert_eq!(p.a.send_rescues(t1, &mut p.rng).unwrap(), 1);
    // The second copy, for the same lost message, is card only (R60).
    assert_eq!(p.a.send_rescues(t2, &mut p.rng).unwrap(), 1);
    assert!(last_rescue_messages(&p.a, &p.b).is_empty());
    // A newer message lost too; two copies unanswered: no third.
    deposited_text(&mut p, "lost 3", t3 - RESCUE_AFTER_SECS);
    assert_eq!(p.a.send_rescues(t3, &mut p.rng).unwrap(), 0);
    assert_eq!(p.a.store.rescue_send(bob).unwrap(), Some((t2, 2)));
    // Bob acknowledges another message: the count goes back to 0, and the
    // message he never got is rescued again.
    let ping = p.a.send_text(&bob, "ping", t3, &mut p.rng).unwrap();
    let ack = ack_at(&mut p.b, &ping[0], t3, &mut p.rng).unwrap();
    p.a.receive(&ack.encode(), "t", t3, &mut p.rng).unwrap();
    assert_eq!(p.a.store.rescue_send(bob).unwrap(), Some((t2, 0)));
    assert_eq!(p.a.send_rescues(t3 + 1, &mut p.rng).unwrap(), 1);
    let messages = last_rescue_messages(&p.a, &p.b);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].id, message_id_of(&p.a, &bob, "lost 3"));
    assert_eq!(p.a.store.rescue_send(bob).unwrap(), Some((t3 + 1, 1)));
}

#[test]
fn rescue_never_carries_ephemeral_gif_or_reaction() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    let deposit = |p: &mut Pair, packets: Vec<Packet>, at: u64| {
        for packet in packets {
            p.a.record_deposit(packet.id, NODE, at).unwrap();
        }
    };
    // A reaction alone never triggers a copy: it is no message.
    let y = row_of(&p.a, &bob, "y");
    let reaction =
        p.a.set_reactions(y, &emo(&["👍"]), NOW, &mut p.rng)
            .unwrap();
    deposit(&mut p, reaction, NOW);
    assert_eq!(
        p.a.send_rescues(NOW + RESCUE_AFTER_SECS + 1, &mut p.rng)
            .unwrap(),
        0
    );
    let ephemeral =
        p.a.send_message(
            &bob,
            "vanishing",
            None,
            Some(crate::content::MIN_TTL_SECS),
            NOW + 1,
            &mut p.rng,
        )
        .unwrap();
    deposit(&mut p, ephemeral, NOW + 1);
    let gif =
        p.a.send_media(&bob, hello_gif(), None, None, NOW + 2, 0, &mut p.rng)
            .unwrap();
    deposit(&mut p, gif, NOW + 2);
    let plain = p.a.send_text(&bob, "plain", NOW + 3, &mut p.rng).unwrap();
    deposit(&mut p, plain, NOW + 3);
    let reply =
        p.a.send_message(&bob, "answer", Some(y), None, NOW + 4, &mut p.rng)
            .unwrap();
    deposit(&mut p, reply, NOW + 4);
    let at = NOW + 4 + RESCUE_AFTER_SECS;
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
    let messages = last_rescue_messages(&p.a, &p.b);
    let bodies: Vec<_> = messages.iter().map(|m| m.body.clone()).collect();
    let reply_ref =
        p.a.messages_with(&bob, NOW)
            .unwrap()
            .into_iter()
            .find(|m| m.body == "answer")
            .unwrap()
            .reply_ref
            .unwrap();
    assert_eq!(
        bodies,
        vec![
            crate::content::RescuedBody::Text("plain".into()),
            crate::content::RescuedBody::Reply {
                text: "answer".into(),
                reply_to: reply_ref,
            },
        ]
    );
    // The ephemeral message and the GIF are not rescued.
    for row in p.a.messages_with(&bob, NOW).unwrap() {
        if row.ttl_secs.is_some() || row.media.is_some() {
            assert!(
                p.a.store
                    .rescue_packets_for_message(row.message_id)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(rescue_sent_at(&p.a, row.message_id), None);
        }
    }
}

#[test]
fn rescue_for_an_ephemeral_alone_carries_the_card_only() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    let sent =
        p.a.send_message(
            &bob,
            "vanishing",
            None,
            Some(crate::content::MIN_TTL_SECS),
            NOW,
            &mut p.rng,
        )
        .unwrap();
    p.a.record_deposit(sent[0].id, NODE, NOW).unwrap();
    // A message without a receipt is due a copy whatever it is: the card
    // goes alone, so Bob can still invite Alice back.
    assert_eq!(
        p.a.send_rescues(NOW + RESCUE_AFTER_SECS, &mut p.rng)
            .unwrap(),
        1
    );
    let (card, messages) = rescued_content(&open_copy(&p.b, this_device(&p.a), &last_copy(&p.a)));
    assert_eq!(card.fingerprint(), p.a.fingerprint());
    assert!(messages.is_empty());
    assert_eq!(
        count_events(&p.a, |e| matches!(
            e,
            TransparencyEvent::RescueSent { messages: 0, .. }
        )),
        1
    );
}

#[test]
fn rescue_degrades_to_fit_tier_l() {
    let texts: Vec<String> = ["a", "b", "c", "d"]
        .iter()
        .map(|c| c.repeat(crate::envelope::MAX_TEXT_LEN))
        .collect();
    let rescue_of_four = |big_card: bool| {
        let mut p = rescue_pair();
        let bob = p.b.fingerprint();
        if big_card {
            let card = max_card(crate::identity::device_list::MAX_DEVICES, &mut p.rng);
            use_stored_card(&mut p.a, &card);
        }
        let mut ids = Vec::new();
        for (n, text) in texts.iter().enumerate() {
            deposited_text(&mut p, text, NOW + n as u64);
            ids.push(message_id_of(&p.a, &bob, text));
        }
        assert_eq!(
            p.a.send_rescues(NOW + 3 + RESCUE_AFTER_SECS, &mut p.rng)
                .unwrap(),
            1
        );
        let copy = last_copy(&p.a);
        assert_eq!(copy[0].tier, Tier::L);
        assert_eq!(copy[2].tier, Tier::L);
        let (card, messages) = rescued_content(&open_copy(&p.b, this_device(&p.a), &copy));
        if big_card {
            assert_eq!(
                card.devices.certs.len(),
                crate::identity::device_list::MAX_DEVICES
            );
        }
        // The oldest first; only those carried are rescued.
        let carried: Vec<MessageId> = messages.iter().map(|m| m.id).collect();
        assert_eq!(carried, ids[..carried.len()]);
        for (n, id) in ids.iter().enumerate() {
            let expected = if n < carried.len() {
                MessageStatus::Rescued
            } else {
                MessageStatus::OnNetwork
            };
            assert_eq!(status_of(&p.a, &bob, &texts[n]), expected, "message {n}");
            assert_eq!(rescue_sent_at(&p.a, *id).is_some(), n < carried.len());
        }
        carried.len()
    };
    // The messages travel apart from the card (spec, "Tailles"): the four
    // longest fit, whatever the card, the largest included, frank and all.
    let usual = rescue_of_four(false);
    assert_eq!(usual, 4);
    assert_eq!(rescue_of_four(true), usual);
}

#[test]
fn max_card_rescue_fits() {
    use crate::identity::device_list::MAX_DEVICES;
    let mut p = rescue_pair();
    let card = max_card(MAX_DEVICES, &mut p.rng);
    let first = ExtContent::Rescue {
        card_hash: crate::content::card_hash(&card),
        messages: Vec::new(),
    }
    .to_body();
    assert!(crate::envelope::fits_initial(&first));
    let card_body = ExtContent::ContactRequestCard {
        card: Box::new(card.clone()),
    }
    .to_body();
    assert!(crate::envelope::fits_normal(&card_body));
    // A copy with that card is sealed and opens, card and all.
    use_stored_card(&mut p.a, &card);
    deposited_text(&mut p, "lost", NOW);
    assert_eq!(
        p.a.send_rescues(NOW + RESCUE_AFTER_SECS, &mut p.rng)
            .unwrap(),
        1
    );
    let (got, messages) = rescued_content(&open_copy(&p.b, this_device(&p.a), &last_copy(&p.a)));
    assert_eq!(got, card);
    assert_eq!(messages.len(), 1);
}

#[test]
fn rescue_packet_is_tier_l_and_initial_shaped() {
    let (mut p, _dc, carol) = with_carol();
    let bob = p.b.fingerprint();
    let invite = p.a.invite(&carol.fingerprint(), NOW, &mut p.rng).unwrap();
    assert_eq!(invite.len(), 3);
    p.a.store
        .put_contact_rescue(bob, &own_cert(&p.b).unwrap(), NOW)
        .unwrap();
    p.a.store.set_ever_acked(bob).unwrap();
    deposited_text(&mut p, "lost", NOW);
    assert_eq!(
        p.a.send_rescues(NOW + RESCUE_AFTER_SECS, &mut p.rng)
            .unwrap(),
        1
    );
    let sent = last_copy(&p.a);
    // Copies carrying no message and the most, sealed the same way.
    let card = p.a.current_card().unwrap();
    let longest = |n: u8| crate::content::RescuedMessage {
        id: MessageId([n; 16]),
        sent_at: NOW,
        body: crate::content::RescuedBody::Text("a".repeat(crate::envelope::MAX_TEXT_LEN)),
    };
    let none = seal_copy(&mut p.a, bob, &card, Vec::new(), 1, &mut p.rng);
    let most = seal_copy(
        &mut p.a,
        bob,
        &card,
        (1..=4).map(longest).collect(),
        2,
        &mut p.rng,
    );
    // What a node reads is the same as for an invitation, packet by
    // packet: count, kind, hops, tier (always L), size, wire variant, one
    // mailbox; the expiry differs only by date.
    for copy in [&sent, &none.packets, &most.packets] {
        assert_eq!(copy.len(), invite.len());
        for (r, i) in copy.iter().zip(&invite) {
            assert_eq!(r.kind, i.kind);
            assert_eq!(r.hops, i.hops);
            assert_eq!(r.tier, Tier::L);
            assert_eq!(i.tier, Tier::L);
            assert_eq!(r.encode().len(), i.encode().len());
            assert_eq!(r.payload.len(), i.payload.len());
            assert_eq!(r.payload[0], i.payload[0]);
            assert_eq!(r.mailbox, copy[0].mailbox);
        }
        assert!(matches!(
            parse_wire(&copy[0].payload).unwrap(),
            Wire::Initial { .. }
        ));
        for r in &copy[1..] {
            assert!(matches!(
                parse_wire(&r.payload).unwrap(),
                Wire::Normal { .. }
            ));
        }
    }
    assert_eq!(
        u64::from(sent[0].expires_at) - u64::from(invite[0].expires_at),
        RESCUE_AFTER_SECS
    );
}

// --- Receiving a rescue copy (spec §7.6).

/// When Alice's rescue copy is due for a text deposited at `NOW`.
const RESCUED_AT: u64 = NOW + RESCUE_AFTER_SECS + 1;

/// Alice and Bob in contact: sessions both ways, Alice's first message
/// acked and Bob's rescue certificate received by Alice the normal way.
/// Bob's phrase is kept for a recovery.
struct RescueWorld {
    dir: TempDir,
    a: Core,
    b: Core,
    phrase: String,
    rng: StdRng,
}

fn rescue_world() -> RescueWorld {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(71);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let (mut b, phrase) =
        Core::create(&dir.path().join("b"), &[2; 32], "b", NOW, &mut rng).unwrap();
    a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let x = a.send_text(&b.fingerprint(), "x", NOW, &mut rng).unwrap();
    assert!(matches!(
        b.receive(&x[0].encode(), "t", NOW, &mut rng).unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    // Bob's ack and rescue certificate.
    deliver_all_at(&mut b, &mut a, NOW, &mut rng);
    let bob = b.fingerprint();
    assert!(a.store.ever_acked(bob).unwrap());
    assert!(a.store.contact_rescue(bob).unwrap().is_some());
    RescueWorld {
        dir,
        a,
        b,
        phrase: phrase.as_str().to_owned(),
        rng,
    }
}

impl RescueWorld {
    /// Bob recovered from his phrase at `at`, without a backup: Alice is
    /// unknown to this device.
    fn recover_bob(&mut self, name: &str, at: u64) -> Core {
        Core::recover(
            &self.dir.path().join(name),
            &[3; 32],
            &self.phrase,
            name,
            at,
            &mut self.rng,
        )
        .unwrap()
    }

    /// Alice's texts `texts` to Bob, sent and deposited at `NOW`, never
    /// acked, then her rescue copy at `RESCUED_AT`: the copy, and the
    /// original packets.
    fn rescue_of(&mut self, texts: &[&str]) -> (RescueCopy, Vec<Packet>) {
        let bob = self.b.fingerprint();
        let mut originals = Vec::new();
        for text in texts {
            let mut sent = self.a.send_text(&bob, text, NOW, &mut self.rng).unwrap();
            self.a.record_deposit(sent[0].id, NODE, NOW).unwrap();
            originals.push(sent.remove(0));
        }
        assert_eq!(self.a.send_rescues(RESCUED_AT, &mut self.rng).unwrap(), 1);
        (RescueCopy::new(last_copy(&self.a)), originals)
    }
}

/// The three packets of a rescue copy, in their mailbox.
struct RescueCopy {
    mailbox: crate::packet::MailboxId,
    packets: Vec<Packet>,
}

impl RescueCopy {
    fn new(packets: Vec<Packet>) -> Self {
        assert_eq!(packets.len(), 3);
        RescueCopy {
            mailbox: packets[0].mailbox,
            packets,
        }
    }

    /// Delivers the three packets to `to`, in order: their outcomes.
    fn outcomes(&self, to: &mut Core, at: u64, rng: &mut StdRng) -> Vec<ReceiveOutcome> {
        self.packets
            .iter()
            .map(|p| to.receive(&p.encode(), "t", at, rng).unwrap())
            .collect()
    }

    /// `outcomes`, the last only (the first two only open the copy).
    fn receive_by(&self, to: &mut Core, at: u64, rng: &mut StdRng) -> Result<ReceiveOutcome> {
        Ok(self.outcomes(to, at, rng).pop().unwrap())
    }
}

/// A rescue copy of `card` and `messages`, sealed by `from` for the rescue
/// device of `to` below the public API (any card, no due check), its
/// envelope ids from `n`.
fn seal_copy(
    from: &mut Core,
    to: Fingerprint,
    card: &ContactCard,
    messages: Vec<crate::content::RescuedMessage>,
    n: u8,
    rng: &mut StdRng,
) -> RescueCopy {
    seal_copy_with(from, to, card, None, messages, n, rng)
}

/// `seal_copy`, announcing `hash` instead of the card's when given.
fn seal_copy_with(
    from: &mut Core,
    to: Fingerprint,
    card: &ContactCard,
    hash: Option<[u8; 32]>,
    messages: Vec<crate::content::RescuedMessage>,
    n: u8,
    rng: &mut StdRng,
) -> RescueCopy {
    let card_hash = hash.unwrap_or_else(|| crate::content::card_hash(card));
    let first = ExtContent::Rescue {
        card_hash,
        messages: Vec::new(),
    }
    .to_body();
    let follow = [
        (
            ExtContent::ContactRequestCard {
                card: Box::new(card.clone()),
            }
            .to_body(),
            MessageId([n.wrapping_add(101); 16]),
        ),
        (
            ExtContent::Rescue {
                card_hash,
                messages,
            }
            .to_body(),
            MessageId([n.wrapping_add(102); 16]),
        ),
    ];
    let Core { store, device, .. } = from;
    let mut sealed = store
        .transaction(|tx| {
            send::seal_split(
                tx,
                device,
                &send::Target::Rescue(to),
                &first,
                MessageId([n.wrapping_add(100); 16]),
                &follow,
                send::SealTime::at(NOW),
                rng,
            )
        })
        .unwrap();
    let s = sealed.remove(0);
    RescueCopy::new(core::iter::once(s.packet).chain(s.follow).collect())
}

/// The `RescueReceived` events of `c`'s log, oldest first.
fn rescue_logged(c: &Core) -> Vec<(Fingerprint, u8)> {
    c.transparency_log(100_000)
        .unwrap()
        .into_iter()
        .filter_map(|(_, e)| match e {
            TransparencyEvent::RescueReceived { from, outcome } => Some((from, outcome)),
            _ => None,
        })
        .collect()
}

fn request_of(c: &Core, fp: Fingerprint) -> Option<ContactRequest> {
    c.requests()
        .unwrap()
        .into_iter()
        .find(|r| r.fingerprint == fp)
}

fn rescued_text(n: u8) -> crate::content::RescuedMessage {
    crate::content::RescuedMessage {
        id: MessageId([n; 16]),
        sent_at: NOW,
        body: crate::content::RescuedBody::Text(format!("m{n}")),
    }
}

/// `on_rescue` on `to` for a copy of `from`'s current card, sealed at
/// `sent_at` by `sender`, received at `now`.
#[allow(clippy::too_many_arguments)]
fn on_rescue_as(
    to: &mut Core,
    from: &Core,
    sender: DevicePublic,
    messages: Vec<crate::content::RescuedMessage>,
    sent_at: u64,
    now: u64,
    rng: &mut StdRng,
) -> rescue::RescueOutcome {
    let card = from.current_card().unwrap();
    let Core { store, device, .. } = to;
    store
        .transaction(|tx| rescue::on_rescue(tx, device, sender, card, messages, sent_at, now, rng))
        .unwrap()
}

/// `on_rescue_as` with the device that holds `from`'s card.
fn on_rescue_from(
    to: &mut Core,
    from: &Core,
    messages: Vec<crate::content::RescuedMessage>,
    sent_at: u64,
    now: u64,
    rng: &mut StdRng,
) -> rescue::RescueOutcome {
    on_rescue_as(to, from, from.device.public(), messages, sent_at, now, rng)
}

/// Security review F1: a contact sending rescue copies in a loop gets one
/// answer per hour at most, and my certificate once, not a burst of
/// packets for each of its devices on every copy.
#[test]
fn rescue_copies_in_a_loop_get_one_answer_an_hour() {
    let mut w = rescue_world();
    let at = NOW + 1_000;
    let before = count_table(&w.b, "outbox");
    let first = on_rescue_from(&mut w.b, &w.a, vec![rescued_text(1)], at, at, &mut w.rng);
    assert_eq!(first, rescue::RescueOutcome::Recorded(1));
    let answered = count_table(&w.b, "outbox");
    assert!(answered > before);
    // More copies within the hour: recorded, never answered.
    for n in 2..6 {
        let out = on_rescue_from(
            &mut w.b,
            &w.a,
            vec![rescued_text(n)],
            at + 10,
            at + 10,
            &mut w.rng,
        );
        assert_eq!(out, rescue::RescueOutcome::Recorded(1));
    }
    assert_eq!(count_table(&w.b, "outbox"), answered);
    // An hour later: answered again.
    let later = at + 3_600;
    on_rescue_from(
        &mut w.b,
        &w.a,
        vec![rescued_text(9)],
        later,
        later,
        &mut w.rng,
    );
    assert!(count_table(&w.b, "outbox") > answered);
}

/// Security review F2: a rescued message dated before the rescue window
/// (or after its copy) is taken at the bound, never years back.
#[test]
fn rescued_message_dates_are_bounded_by_the_copy() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let at = NOW + 1_000;
    let mut ancient = rescued_text(1);
    ancient.sent_at = 1;
    let mut ahead = rescued_text(2);
    ahead.sent_at = at + 500;
    on_rescue_from(
        &mut w.b,
        &w.a,
        vec![ancient, ahead],
        at,
        at + 1_000,
        &mut w.rng,
    );
    let mut dates: Vec<i64> = {
        let mut stmt =
            w.b.store
                .conn()
                .prepare(
                    "SELECT at FROM messages WHERE contact_fp = ?1 AND direction = ?2 \
                 AND wire_id IN (?3, ?4)",
                )
                .unwrap();
        stmt.query_map(
            rusqlite::params![
                alice.0.as_slice(),
                Direction::In as i64,
                [1u8; 16].as_slice(),
                [2u8; 16].as_slice()
            ],
            |r| r.get(0),
        )
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    };
    dates.sort_unstable();
    let floor = i64::try_from(at - rescue::RESCUE_MAX_AGE_SECS).unwrap();
    assert_eq!(dates, vec![floor, i64::try_from(at).unwrap()]);
}

#[test]
fn admin_watches_rescue_mailbox_linked_device_does_not() {
    let (_dir, a, t, _rng) = linked();
    let rescue = *own_cert(&a).unwrap().device();
    let today = day_of(NOW);
    let days: Vec<u32> = (today - MAX_POLL_BACK_DAYS..=today + 1).collect();
    // The admin polls its rescue device's mailbox over the whole window,
    // with its intro mailboxes, and subscribes to it.
    let watched = a.watched_mailbox_groups(NOW).unwrap();
    for &d in &days {
        assert!(
            watched.intro.contains(&rescue_mailbox(&rescue, d).unwrap()),
            "day {d}"
        );
        assert!(
            !watched
                .sessions
                .contains(&rescue_mailbox(&rescue, d).unwrap())
        );
    }
    let rescue_today = rescue_mailbox(&rescue, today).unwrap();
    assert!(a.watched_mailboxes(NOW).unwrap().contains(&rescue_today));
    assert!(
        a.own_mailboxes(&[today])
            .unwrap()
            .contains(&(rescue_today, today))
    );
    assert!(a.own_intro_mailboxes(&[today]).contains(&rescue_today));
    // The linked device has no root, so no rescue key: none of it.
    assert!(own_cert(&t).is_none());
    let t_watched = t.watched_mailboxes(NOW).unwrap();
    for &d in &days {
        assert!(
            !t_watched.contains(&rescue_mailbox(&rescue, d).unwrap()),
            "day {d}"
        );
    }
    assert!(
        !t.own_mailboxes(&[today])
            .unwrap()
            .iter()
            .any(|(m, _)| *m == rescue_today)
    );
    assert!(!t.own_intro_mailboxes(&[today]).contains(&rescue_today));
    // Its own intro mailbox is still there (control).
    assert!(
        t.own_intro_mailboxes(&[today])
            .contains(&own_intro_mailbox(&t, today).unwrap())
    );
}

/// R58: only messages sent within the 8-day ack window are rescued; an
/// older unacked one never makes a copy due and is never carried.
/// R58, R60: a copy carries only messages sent within the 8-day ack
/// window; one older still makes a copy due (up to 17 days), card only.
#[test]
fn rescue_carries_only_messages_within_the_ack_window() {
    let mut w = rescue_world();
    let bob = w.b.fingerprint();
    // A text from 9 days before, deposited then, never acked: a copy is
    // due, with the card alone.
    let old = w.a.send_text(&bob, "old", NOW, &mut w.rng).unwrap();
    w.a.record_deposit(old[0].id, NODE, NOW).unwrap();
    let late = NOW + 9 * 86_400;
    let sent_at = late - RESCUE_AFTER_SECS - 1;
    let new = w.a.send_text(&bob, "new", sent_at, &mut w.rng).unwrap();
    w.a.record_deposit(new[0].id, NODE, sent_at).unwrap();
    assert_eq!(w.a.send_rescues(late, &mut w.rng).unwrap(), 1);
    let carried: Vec<MessageId> = last_rescue_messages(&w.a, &w.b)
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(carried, [message_id_of(&w.a, &bob, "new")]);
    assert_eq!(status_of(&w.a, &bob, "new"), MessageStatus::Rescued);
    assert_ne!(status_of(&w.a, &bob, "old"), MessageStatus::Rescued);
}

/// R60: one lost message and nothing newer: the first copy carries it,
/// the second (a week later, past the 8-day window) is card only, and the
/// cap of 2 unanswered copies stops a third.
#[test]
fn one_lost_message_gets_two_copies_the_second_card_only() {
    let mut w = rescue_world();
    let bob = w.b.fingerprint();
    let lost = w.a.send_text(&bob, "lost", NOW, &mut w.rng).unwrap();
    w.a.record_deposit(lost[0].id, NODE, NOW).unwrap();
    let t1 = NOW + RESCUE_AFTER_SECS;
    let t2 = t1 + RESCUE_INTERVAL_SECS;
    let t3 = t2 + RESCUE_INTERVAL_SECS;
    assert_eq!(w.a.send_rescues(t1, &mut w.rng).unwrap(), 1);
    let first: Vec<MessageId> = last_rescue_messages(&w.a, &w.b)
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(first, [message_id_of(&w.a, &bob, "lost")]);
    assert_eq!(w.a.send_rescues(t2, &mut w.rng).unwrap(), 1);
    assert!(last_rescue_messages(&w.a, &w.b).is_empty(), "card only");
    assert_eq!(w.a.store.rescue_send(bob).unwrap(), Some((t2, 2)));
    assert_eq!(w.a.send_rescues(t3, &mut w.rng).unwrap(), 0);
}

/// R60: a message unacked for 20 days triggers nothing: the rescue path
/// recovers recent losses, not long-dead ones.
#[test]
fn twenty_day_old_message_triggers_no_rescue() {
    let mut w = rescue_world();
    let bob = w.b.fingerprint();
    let old = w.a.send_text(&bob, "old", NOW, &mut w.rng).unwrap();
    w.a.record_deposit(old[0].id, NODE, NOW).unwrap();
    assert_eq!(w.a.send_rescues(NOW + 20 * 86_400, &mut w.rng).unwrap(), 0);
    assert!(queued_rescues(&w.a).is_empty());
}

#[test]
fn recovered_device_finds_rescue_sent_days_before() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    // Day 2: Alice's copy.
    let (packet, _) = w.rescue_of(&["lost"]);
    assert_eq!(day_of(RESCUED_AT), day_of(NOW) + 2);
    // Day 7: Bob restores without a backup. The poll window
    // (`MAX_POLL_BACK_DAYS`) still covers the copy's mailbox.
    let restored_at = NOW + 7 * 86_400;
    let mut b_new = w.recover_bob("b_new", restored_at);
    assert!(
        b_new
            .watched_mailboxes(restored_at)
            .unwrap()
            .contains(&packet.mailbox)
    );
    let out = packet
        .receive_by(&mut b_new, restored_at, &mut w.rng)
        .unwrap();
    assert!(
        matches!(out, ReceiveOutcome::ContactRequest { contact, resent: false, notify: true } if contact == alice),
        "{out:?}"
    );
    let request = request_of(&b_new, alice).unwrap();
    assert!(request.via_rescue);
    assert_eq!(request.held, 1);
}

#[test]
fn rescue_mailbox_gets_no_wake_subscription_or_proof() {
    // R52: a wake subscription would show a node the rescue device's keys,
    // which a restore keeps, so the rescue mailboxes are only polled.
    let (_dir, a, t, _rng) = linked();
    let rescue = *own_cert(&a).unwrap().device();
    let day = day_of(NOW);
    let hash = [0x5Au8; 32];
    let mailbox = rescue_mailbox(&rescue, day).unwrap();
    assert!(a.sign_intro_ownership(&mailbox, day, &hash).is_none());
    assert!(t.sign_intro_ownership(&mailbox, day, &hash).is_none());
    let days: Vec<u32> = (day..=day + 3).collect();
    let wake = a.own_wake_mailboxes(&days).unwrap();
    for &d in &days {
        assert!(
            !wake
                .iter()
                .any(|(m, _)| *m == rescue_mailbox(&rescue, d).unwrap())
        );
    }
    // Still polled (control), and this device's own intro mailbox still
    // gets its wake-up and its proof.
    assert!(a.own_mailboxes(&[day]).unwrap().contains(&(mailbox, day)));
    let me = a.device.public();
    assert!(wake.contains(&(own_intro_mailbox(&a, day).unwrap(), day)));
    let s = a
        .sign_intro_ownership(&own_intro_mailbox(&a, day).unwrap(), day, &hash)
        .unwrap();
    assert_eq!(Some(s.blinded), barking_packet::blind_public(&me.sig, day));
}

#[test]
fn rescue_from_unknown_creates_request_with_held_messages() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let (packet, _) = w.rescue_of(&["one", "two"]);
    let mut b_new = w.recover_bob("b_new", NOW + 1);
    let at = RESCUED_AT + 10;
    let out = packet.receive_by(&mut b_new, at, &mut w.rng).unwrap();
    assert!(
        matches!(out, ReceiveOutcome::ContactRequest { contact, resent: false, notify: true } if contact == alice),
        "{out:?}"
    );
    let request = request_of(&b_new, alice).unwrap();
    assert!(request.via_rescue);
    assert_eq!(request.held, 2);
    assert_eq!(request.pending_messages, 0);
    assert_eq!(request.invite_count, 1);
    // Held unread: nothing in a conversation, no session, no ack.
    assert_eq!(count_table(&b_new, "messages"), 0);
    assert!(b_new.store.all_sessions().unwrap().is_empty());
    assert!(b_new.pending_outbox(at).unwrap().is_empty());
    let held: Vec<crate::content::RescuedBody> = b_new
        .store
        .held_for(alice)
        .unwrap()
        .into_iter()
        .map(|h| postcard::from_bytes(&h.body).unwrap())
        .collect();
    assert_eq!(
        held,
        vec![
            crate::content::RescuedBody::Text("one".into()),
            crate::content::RescuedBody::Text("two".into())
        ]
    );
    assert_eq!(
        rescue_logged(&b_new),
        vec![(alice, crate::transparency::RESCUE_HELD)]
    );
    // The same copy again (nodes keep it until it expires): nothing more.
    assert!(matches!(
        packet.receive_by(&mut b_new, at + 60, &mut w.rng).unwrap(),
        ReceiveOutcome::Duplicate
    ));
    assert_eq!(request_of(&b_new, alice).unwrap().held, 2);
    assert_eq!(rescue_logged(&b_new).len(), 1);
}

#[test]
fn rescue_from_known_contact_records_and_confirms() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let (packet, originals) = w.rescue_of(&["lost"]);
    let mid = message_id_of(&w.a, &bob, "lost");
    let at = RESCUED_AT + 10;
    let out = packet.receive_by(&mut w.b, at, &mut w.rng).unwrap();
    assert!(
        matches!(&out, ReceiveOutcome::Rescued { from, messages: 1, text, .. } if *from == alice && text == "lost"),
        "{out:?}"
    );
    // In Bob's conversation, received, at its sending date, under the
    // identifier the original packet would give.
    let row =
        w.b.messages_with(&alice, at)
            .unwrap()
            .into_iter()
            .find(|m| m.body == "lost")
            .unwrap();
    assert_eq!(row.direction, Direction::In);
    assert_eq!(row.status, MessageStatus::Received);
    assert_eq!(row.at, NOW);
    assert_eq!(row.message_id, MessageId::incoming(&alice, &mid.0));
    assert_eq!(
        rescue_logged(&w.b),
        vec![(alice, crate::transparency::RESCUE_RECORDED)]
    );
    // Bob's REQUEST_ACCEPTED reaches Alice: her message is Received.
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::Rescued);
    deliver_all_at(&mut w.b, &mut w.a, at + 20, &mut w.rng);
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::Received);
    // The copy again: nothing recorded nor sent again.
    let queued = w.b.pending_outbox(at + 30).unwrap().len();
    assert!(matches!(
        packet.receive_by(&mut w.b, at + 30, &mut w.rng).unwrap(),
        ReceiveOutcome::Duplicate
    ));
    assert_eq!(w.b.pending_outbox(at + 30).unwrap().len(), queued);
    assert_eq!(rescue_logged(&w.b).len(), 1);
    // The original packet, late: a duplicate, still one row.
    let late =
        w.b.receive(&originals[0].encode(), "t", at + 40, &mut w.rng)
            .unwrap();
    assert!(matches!(late, ReceiveOutcome::DuplicateMessage), "{late:?}");
    let rows = w.b.messages_with(&alice, at).unwrap();
    assert_eq!(rows.iter().filter(|m| m.body == "lost").count(), 1);
}

#[test]
fn rescue_after_the_original_adds_nothing_and_still_confirms() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let (packet, originals) = w.rescue_of(&["lost"]);
    // Bob got the original after all; its ack never reached Alice.
    assert!(matches!(
        w.b.receive(&originals[0].encode(), "t", RESCUED_AT + 5, &mut w.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    w.b.pending_outbox(RESCUED_AT + 5).unwrap();
    let out = packet
        .receive_by(&mut w.b, RESCUED_AT + 10, &mut w.rng)
        .unwrap();
    assert!(
        matches!(&out, ReceiveOutcome::Rescued { from, messages: 0, text, .. } if *from == alice && text.is_empty()),
        "{out:?}"
    );
    let rows = w.b.messages_with(&alice, RESCUED_AT).unwrap();
    assert_eq!(rows.iter().filter(|m| m.body == "lost").count(), 1);
    // REQUEST_ACCEPTED lists it all the same: Alice's copy turns Received
    // through it alone (the ack is dropped here).
    for bytes in w.b.pending_outbox(RESCUED_AT + 20).unwrap() {
        if Packet::decode(&bytes).unwrap().kind == Kind::Message {
            w.a.receive(&bytes, "t", RESCUED_AT + 20, &mut w.rng)
                .unwrap();
        }
    }
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::Received);
}

#[test]
fn rescue_from_removed_contact_is_dropped_silently() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let (packet, _) = w.rescue_of(&["lost"]);
    w.b.remove_contact(&alice, NOW + 100, &mut w.rng).unwrap();
    let at = RESCUED_AT + 10;
    let queued = w.b.pending_outbox(at).unwrap().len();
    let out = packet.receive_by(&mut w.b, at, &mut w.rng).unwrap();
    assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
    // No request, nothing held, no log, nothing sent.
    assert!(w.b.requests().unwrap().is_empty());
    assert!(w.b.store.held_for(alice).unwrap().is_empty());
    assert!(rescue_logged(&w.b).is_empty());
    assert!(w.b.store.get_contact(alice).unwrap().is_none());
    assert_eq!(w.b.pending_outbox(at).unwrap().len(), queued);
    assert_eq!(
        on_rescue_from(&mut w.b, &w.a, vec![rescued_text(1)], at, at, &mut w.rng),
        rescue::RescueOutcome::Dropped(rescue::DropReason::Removed)
    );
    assert!(w.b.requests().unwrap().is_empty());
}

#[test]
fn rescue_from_blocked_contact_is_dropped() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let (packet, _) = w.rescue_of(&["lost"]);
    w.b.block_contact(&alice, NOW + 100, &mut w.rng).unwrap();
    let at = RESCUED_AT + 10;
    let queued = w.b.pending_outbox(at).unwrap().len();
    let out = packet.receive_by(&mut w.b, at, &mut w.rng).unwrap();
    assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
    assert!(!has_message(&w.b, &alice, "lost"));
    assert!(rescue_logged(&w.b).is_empty());
    assert_eq!(w.b.pending_outbox(at).unwrap().len(), queued);
    assert_eq!(
        on_rescue_from(&mut w.b, &w.a, vec![rescued_text(1)], at, at, &mut w.rng),
        rescue::RescueOutcome::Dropped(rescue::DropReason::Blocked)
    );
    // Blocked and then removed: still dropped as blocked, never a request.
    w.b.remove_contact(&alice, NOW + 200, &mut w.rng).unwrap();
    assert_eq!(
        on_rescue_from(&mut w.b, &w.a, vec![rescued_text(1)], at, at, &mut w.rng),
        rescue::RescueOutcome::Dropped(rescue::DropReason::Blocked)
    );
    assert!(w.b.requests().unwrap().is_empty());
}

#[test]
fn rescue_with_sender_not_in_card_is_dropped() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let mut b_new = w.recover_bob("b_new", NOW + 1);
    // Carol holds Bob's certificate and seals a copy carrying Alice's card.
    let (_dc, mut carol) = party("c", 9);
    carol
        .store
        .put_contact_rescue(bob, &own_cert(&w.b).unwrap(), NOW)
        .unwrap();
    let forged = seal_copy(
        &mut carol,
        bob,
        &w.a.current_card().unwrap(),
        vec![crate::content::RescuedMessage {
            id: MessageId([7; 16]),
            sent_at: NOW,
            body: crate::content::RescuedBody::Text("forged".into()),
        }],
        8,
        &mut w.rng,
    );
    // To Bob, who knows Alice, and to Bob restored, who does not.
    for c in [&mut w.b, &mut b_new] {
        let queued = c.pending_outbox(NOW + 10).unwrap().len();
        let out = forged.receive_by(c, NOW + 10, &mut w.rng).unwrap();
        assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
        assert!(request_of(c, alice).is_none());
        assert!(c.store.held_for(alice).unwrap().is_empty());
        assert!(rescue_logged(c).is_empty());
        assert_eq!(c.pending_outbox(NOW + 10).unwrap().len(), queued);
    }
    assert!(!has_message(&w.b, &alice, "forged"));
    // Directly: a device the card does not list, or a card its root did
    // not sign.
    let stranger = DeviceKeys::generate(&mut w.rng).public();
    assert_eq!(
        on_rescue_as(
            &mut b_new,
            &w.a,
            stranger,
            vec![rescued_text(1)],
            NOW,
            NOW + 20,
            &mut w.rng
        ),
        rescue::RescueOutcome::Dropped(rescue::DropReason::Forged)
    );
    let mut tampered = w.a.current_card().unwrap();
    tampered.display_name = "Mallory".into();
    let sender = w.a.device.public();
    let Core { store, device, .. } = &mut b_new;
    let out = store
        .transaction(|tx| {
            rescue::on_rescue(
                tx,
                device,
                sender,
                tampered,
                vec![rescued_text(1)],
                NOW,
                NOW + 20,
                &mut w.rng,
            )
        })
        .unwrap();
    assert_eq!(
        out,
        rescue::RescueOutcome::Dropped(rescue::DropReason::Forged)
    );
    assert!(request_of(&b_new, alice).is_none());
    // Control: the device the card lists is taken.
    assert_eq!(
        on_rescue_from(
            &mut b_new,
            &w.a,
            vec![rescued_text(1)],
            NOW,
            NOW + 20,
            &mut w.rng
        ),
        rescue::RescueOutcome::Held(1)
    );
}

#[test]
fn rescue_split_roundtrip() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let (copy, _) = w.rescue_of(&["lost"]);
    let mut b_new = w.recover_bob("b_new", NOW + 1);
    let at = RESCUED_AT + 10;
    let [first, card, messages] = &copy.packets[..] else {
        panic!("three packets");
    };
    // The first packet opens the copy: its responder state is kept.
    let got = b_new.receive(&first.encode(), "t", at, &mut w.rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert_eq!(count_table(&b_new, "rescue_copies"), 1);
    assert!(request_of(&b_new, alice).is_none());
    // The messages before the card: they wait, nothing written.
    let got = b_new
        .receive(&messages.encode(), "t", at, &mut w.rng)
        .unwrap();
    assert_eq!(reason(got), requests::R_AWAITING_CARD);
    assert!(!b_new.store.is_seen(messages.id).unwrap());
    // The card, then the messages: the request, its message held.
    let got = b_new.receive(&card.encode(), "t", at, &mut w.rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert!(request_of(&b_new, alice).is_none());
    let got = b_new
        .receive(&messages.encode(), "t", at, &mut w.rng)
        .unwrap();
    assert!(
        matches!(got, ReceiveOutcome::ContactRequest { contact, .. } if contact == alice),
        "{got:?}"
    );
    let request = request_of(&b_new, alice).unwrap();
    assert!(request.via_rescue);
    assert_eq!(request.held, 1);
    // The copy is closed; seen again, each packet is a duplicate.
    assert_eq!(count_table(&b_new, "rescue_copies"), 0);
    for p in &copy.packets {
        let got = b_new.receive(&p.encode(), "t", at + 5, &mut w.rng).unwrap();
        assert!(matches!(got, ReceiveOutcome::Duplicate), "{got:?}");
    }
    // A copy whose card does not match the hash its first packet announced
    // is refused on the card, nothing written.
    let mut other = w.a.current_card().unwrap();
    other.display_name = "Mallory".into();
    let card = w.a.current_card().unwrap();
    let bob = w.b.fingerprint();
    let forged = seal_copy_with(
        &mut w.a,
        bob,
        &card,
        Some(crate::content::card_hash(&other)),
        vec![rescued_text(9)],
        9,
        &mut w.rng,
    );
    let mut b2 = w.recover_bob("b_two", NOW + 2);
    let mut got = forged.outcomes(&mut b2, at, &mut w.rng);
    assert_eq!(reason(got.pop().unwrap()), requests::R_AWAITING_CARD);
    assert_eq!(reason(got.pop().unwrap()), requests::R_CARD_MISMATCH);
    assert!(request_of(&b2, alice).is_none());
}

#[test]
fn rescue_after_refusal_with_older_card_is_dropped() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let mut b_new = w.recover_bob("b_new", NOW + 1);
    // Two copies Alice sealed at NOW, with the card she had then.
    let card = w.a.current_card().unwrap();
    let copy = |w: &mut RescueWorld, n: u8| {
        seal_copy(&mut w.a, bob, &card, vec![rescued_text(n)], n, &mut w.rng)
    };
    let first = copy(&mut w, 1);
    let second = copy(&mut w, 2);
    assert!(matches!(
        first.receive_by(&mut b_new, NOW + 10, &mut w.rng).unwrap(),
        ReceiveOutcome::ContactRequest { .. }
    ));
    b_new.refuse_request(&alice, NOW + 20, &mut w.rng).unwrap();
    assert!(request_of(&b_new, alice).is_none());
    // The second one, sealed before the refusal, arrives after it.
    let out = second.receive_by(&mut b_new, NOW + 30, &mut w.rng).unwrap();
    assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
    assert!(request_of(&b_new, alice).is_none());
    assert_eq!(rescue_logged(&b_new).len(), 1);
    assert_eq!(
        on_rescue_from(
            &mut b_new,
            &w.a,
            vec![rescued_text(3)],
            NOW + 20,
            NOW + 40,
            &mut w.rng
        ),
        rescue::RescueOutcome::Dropped(rescue::DropReason::Refused)
    );
    // Control: a copy sealed after the refusal brings the request back.
    assert_eq!(
        on_rescue_from(
            &mut b_new,
            &w.a,
            vec![rescued_text(3)],
            NOW + 21,
            NOW + 40,
            &mut w.rng
        ),
        rescue::RescueOutcome::Held(1)
    );
    assert!(request_of(&b_new, alice).unwrap().via_rescue);
}

#[test]
fn rescue_beyond_caps_is_dropped() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let (packet, _) = w.rescue_of(&["lost"]);
    // A full list of requests: a new sender is dropped.
    let mut b_new = w.recover_bob("b_new", NOW + 1);
    for n in 0..requests::MAX_PENDING_REQUESTS {
        let fp = Fingerprint([u8::try_from(n).unwrap() + 100; 32]);
        requests::upsert_request(
            &b_new.store,
            &requests::RequestRow {
                fp,
                card: Vec::new(),
                display_name: format!("r{n}"),
                first_seen: NOW,
                last_seen: NOW,
                invite_count: 1,
                hidden: false,
                unseen: false,
                last_notified: None,
            },
        )
        .unwrap();
    }
    let at = RESCUED_AT + 10;
    let out = packet.receive_by(&mut b_new, at, &mut w.rng).unwrap();
    assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
    assert!(request_of(&b_new, alice).is_none());
    assert!(b_new.store.held_for(alice).unwrap().is_empty());
    assert!(rescue_logged(&b_new).is_empty());
    assert_eq!(
        on_rescue_from(&mut b_new, &w.a, vec![rescued_text(1)], at, at, &mut w.rng),
        rescue::RescueOutcome::Dropped(rescue::DropReason::Caps)
    );
    // Held messages per request: up to `MAX_PACKETS_PER_REQUEST`, then a
    // copy with a new message is dropped; one with known messages only is
    // not beyond the cap.
    let mut b_other = w.recover_bob("b_other", NOW + 1);
    let four: Vec<_> = (1..=4).map(rescued_text).collect();
    assert_eq!(
        u32::try_from(four.len()).unwrap(),
        requests::MAX_PACKETS_PER_REQUEST
    );
    assert_eq!(
        on_rescue_from(&mut b_other, &w.a, four, NOW, NOW + 10, &mut w.rng),
        rescue::RescueOutcome::Held(4)
    );
    assert_eq!(
        on_rescue_from(
            &mut b_other,
            &w.a,
            vec![rescued_text(5)],
            NOW,
            NOW + 20,
            &mut w.rng
        ),
        rescue::RescueOutcome::Dropped(rescue::DropReason::Caps)
    );
    assert_eq!(request_of(&b_other, alice).unwrap().held, 4);
    assert_eq!(
        on_rescue_from(
            &mut b_other,
            &w.a,
            vec![rescued_text(1)],
            NOW,
            NOW + 30,
            &mut w.rng
        ),
        rescue::RescueOutcome::Held(0)
    );
}

#[test]
fn rescued_reply_is_recorded_as_the_original_would_be() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    // Bob's message Alice answers; her reply never reaches Bob.
    let sent = w.b.send_text(&alice, "question", NOW, &mut w.rng).unwrap();
    w.a.receive(&sent[0].encode(), "t", NOW, &mut w.rng)
        .unwrap();
    let question = row_of(&w.a, &bob, "question");
    let wire =
        w.a.messages_with(&bob, NOW)
            .unwrap()
            .into_iter()
            .find(|m| m.body == "question")
            .unwrap()
            .wire_id
            .unwrap();
    let packets =
        w.a.send_message(&bob, "answer", Some(question), None, NOW, &mut w.rng)
            .unwrap();
    w.a.record_deposit(packets[0].id, NODE, NOW).unwrap();
    assert_eq!(w.a.send_rescues(RESCUED_AT, &mut w.rng).unwrap(), 1);
    let copy = last_copy(&w.a);
    let (_, messages) = rescued_content(&open_copy(&w.b, this_device(&w.a), &copy));
    assert!(matches!(
        &messages[..],
        [crate::content::RescuedMessage {
            body: crate::content::RescuedBody::Reply { .. },
            ..
        }]
    ));
    // What Bob stores from the copy, and what the original packet gives on
    // a second Bob that receives it normally.
    let out = RescueCopy::new(copy)
        .receive_by(&mut w.b, RESCUED_AT + 10, &mut w.rng)
        .unwrap();
    assert!(
        matches!(&out, ReceiveOutcome::Rescued { messages: 1, text, .. } if text == "answer"),
        "{out:?}"
    );
    let rescued =
        w.b.messages_with(&alice, NOW)
            .unwrap()
            .into_iter()
            .find(|m| m.body == "answer")
            .unwrap();
    // Bob's own question, as Bob stores it.
    let mine = message_id_of(&w.b, &alice, "question");
    assert_eq!(rescued.reply_to, Some(mine));
    let reply_ref = rescued.reply_ref.unwrap();
    assert_eq!(reply_ref.id, wire);
    assert!(!reply_ref.by_sender);
    assert_eq!(reply_ref.resolve(false, &alice), mine);
    // The original, late: the same row, a duplicate.
    assert!(matches!(
        w.b.receive(&packets[0].encode(), "t", RESCUED_AT + 20, &mut w.rng)
            .unwrap(),
        ReceiveOutcome::DuplicateMessage
    ));
    let rows = w.b.messages_with(&alice, NOW).unwrap();
    assert_eq!(rows.iter().filter(|m| m.body == "answer").count(), 1);
}

// --- Accepting, refusing or closing a request that came through rescue
// (spec §7.7).

/// Bob restored without a backup at `NOW + 1` (a card strictly newer than
/// the one Alice holds) holding a request of Alice's with the copy of her
/// texts `texts`, received at `RESCUED_AT + 10`.
fn rescued_request(w: &mut RescueWorld, texts: &[&str]) -> Core {
    let alice = w.a.fingerprint();
    let (packet, _) = w.rescue_of(texts);
    let mut b_new = w.recover_bob("b_new", NOW + 1);
    let out = packet
        .receive_by(&mut b_new, RESCUED_AT + 10, &mut w.rng)
        .unwrap();
    assert!(
        matches!(out, ReceiveOutcome::ContactRequest { contact, .. } if contact == alice),
        "{out:?}"
    );
    let request = request_of(&b_new, alice).unwrap();
    assert!(request.via_rescue);
    assert_eq!(request.held, u32::try_from(texts.len()).unwrap());
    b_new
}

/// `c`'s messages with `contact` as (direction, status, at, body).
fn conversation(c: &Core, contact: &Fingerprint) -> Vec<(Direction, MessageStatus, u64, String)> {
    c.messages_with(contact, NOW)
        .unwrap()
        .into_iter()
        .map(|m| (m.direction, m.status, m.at, m.body))
        .collect()
}

#[test]
fn restore_without_backup_full_scenario() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let b_old = w.b.device.public();
    let mut b_new = rescued_request(&mut w, &["lost"]);
    let b_new_device = b_new.device.public();
    let at = RESCUED_AT + 20;
    let accepted = b_new.accept_request(&alice, None, at, &mut w.rng).unwrap();
    assert_eq!(accepted.contact, alice);
    // Held messages: in the conversation, received, at their sending date.
    assert_eq!(
        conversation(&b_new, &alice),
        vec![(Direction::In, MessageStatus::Received, NOW, "lost".into())]
    );
    assert_eq!(count_table(&b_new, "rescue_held"), 0);
    assert!(request_of(&b_new, alice).is_none());
    // On the wire, in order: the invitation (its first packet, then my new
    // card and padding, in new sessions), REQUEST_ACCEPTED, then my rescue
    // certificate. Alice has one device.
    assert_eq!(accepted.packets.len(), 4);
    let queued = b_new.pending_outbox(at).unwrap();
    assert_eq!(queued.len(), 5);
    for (q, p) in queued.iter().zip(&accepted.packets) {
        assert_eq!(*q, p.encode());
    }
    let outcomes: Vec<ReceiveOutcome> = queued
        .iter()
        .map(|bytes| w.a.receive(bytes, "t", at + 10, &mut w.rng).unwrap())
        .collect();
    // The invitation of a device Bob's card does not list waits for its
    // card, which is his card update: held to be replayed. REQUEST_ACCEPTED
    // and the certificate are answers from a contact.
    assert!(
        matches!(
            outcomes.as_slice(),
            [
                ReceiveOutcome::Quarantined { reason: waiting },
                ReceiveOutcome::Quarantined { reason },
                ReceiveOutcome::Ignored,
                ReceiveOutcome::Ignored,
                ReceiveOutcome::Ignored
            ] if waiting == requests::R_AWAITING_CARD && reason == receive::R_PENDING_REQUEST
        ),
        "{outcomes:?}"
    );
    // At Alice's: Bob's card now lists the restored device only, the old
    // device is dropped, and she is told Bob changed devices.
    let card = load_card(&w.a.store.get_contact(bob).unwrap().unwrap().card).unwrap();
    assert!(requests::lists(&card, &b_new_device));
    assert!(!requests::lists(&card, &b_old));
    assert!(w.a.store.sessions_for(bob, b_old.id()).unwrap().is_empty());
    assert!(w.a.transparency_log(100_000).unwrap().iter().any(|(_, e)| matches!(
        e,
        TransparencyEvent::ContactCardUpdated { contact, removed, .. } if *contact == bob && *removed >= 1
    )));
    // REQUEST_ACCEPTED lists the held message: Received at Alice's.
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::Received);
    // Alice acked the invitation (opened by its replay).
    let invite = accepted.packets[0].id;
    assert!(w.a.pending_outbox(at + 10).unwrap().iter().any(|b| {
        let p = Packet::decode(b).unwrap();
        p.kind == Kind::Ack && p.payload[..16] == invite.0
    }));
    // Alice's answers reach Bob; the conversation still holds one copy.
    deliver_all_at(&mut w.a, &mut b_new, at + 20, &mut w.rng);
    assert_eq!(
        conversation(&b_new, &alice),
        vec![(Direction::In, MessageStatus::Received, NOW, "lost".into())]
    );
    assert!(
        !queued_contents(&mut b_new, at + 20)
            .iter()
            .any(|b| Packet::decode(b).unwrap().id == invite)
    );
    // Back and forth until quiet: every content Bob's new device queued is
    // acked, and leaves its send queue.
    for round in 0..4 {
        let t = at + 30 + round * 10;
        deliver_all_at(&mut b_new, &mut w.a, t, &mut w.rng);
        deliver_all_at(&mut w.a, &mut b_new, t + 5, &mut w.rng);
    }
    assert_eq!(queued_contents(&mut b_new, at + 100), Vec::<Vec<u8>>::new());
}

#[test]
fn refusing_rescue_request_drops_held_messages() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let mut b_new = rescued_request(&mut w, &["one", "two"]);
    b_new
        .refuse_request(&alice, RESCUED_AT + 20, &mut w.rng)
        .unwrap();
    assert!(request_of(&b_new, alice).is_none());
    assert_eq!(count_table(&b_new, "rescue_held"), 0);
    assert_eq!(count_table(&b_new, "messages"), 0);
}

#[test]
fn blocking_rescue_request_drops_held_messages() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let mut b_new = rescued_request(&mut w, &["one", "two"]);
    b_new
        .block_request(&alice, RESCUED_AT + 20, &mut w.rng)
        .unwrap();
    assert!(request_of(&b_new, alice).is_none());
    assert_eq!(count_table(&b_new, "rescue_held"), 0);
    assert_eq!(count_table(&b_new, "messages"), 0);
}

#[test]
fn expired_rescue_request_drops_held_messages() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let mut b_new = rescued_request(&mut w, &["one"]);
    b_new
        .mark_polled(RESCUED_AT + 10 + requests::REQUEST_RETENTION_SECS + 1)
        .unwrap();
    assert!(request_of(&b_new, alice).is_none());
    assert_eq!(count_table(&b_new, "rescue_held"), 0);
    assert_eq!(count_table(&b_new, "messages"), 0);
}

#[test]
fn adding_rescue_sender_directly_records_held_messages() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let mut b_new = rescued_request(&mut w, &["one", "two"]);
    let card = w.a.contact_card("Alice").unwrap();
    b_new
        .add_contact(&card, Some("alice"), RESCUED_AT + 20, &mut w.rng)
        .unwrap();
    assert!(request_of(&b_new, alice).is_none());
    assert_eq!(count_table(&b_new, "rescue_held"), 0);
    assert_eq!(
        conversation(&b_new, &alice),
        vec![
            (Direction::In, MessageStatus::Received, NOW, "one".into()),
            (Direction::In, MessageStatus::Received, NOW, "two".into()),
        ]
    );
}

#[test]
fn synced_add_of_rescue_sender_records_held_messages() {
    let mut w = rescue_world();
    let alice = w.a.fingerprint();
    let mut b_new = rescued_request(&mut w, &["one"]);
    // A tablet linked to the restored account adds Alice by her card; the
    // admin, which holds the request, learns it by synchronization.
    let at = RESCUED_AT + 20;
    let offer = b_new.link_offer(at, &mut w.rng).unwrap();
    let (mut tablet, req) = Core::begin_link(
        &w.dir.path().join("tablet"),
        &[4; 32],
        &offer,
        "tablet",
        at,
        &mut w.rng,
    )
    .unwrap();
    let out = b_new.link_device(&req, false, at, &mut w.rng).unwrap();
    tablet.finish_link(&out.bundle, None, at).unwrap();
    let card = w.a.contact_card("Alice").unwrap();
    tablet
        .add_contact(&card, Some("alice"), at + 10, &mut w.rng)
        .unwrap();
    deliver_all_at(&mut tablet, &mut b_new, at + 20, &mut w.rng);
    assert!(b_new.store.get_contact(alice).unwrap().is_some());
    assert!(request_of(&b_new, alice).is_none());
    assert_eq!(count_table(&b_new, "rescue_held"), 0);
    assert_eq!(
        conversation(&b_new, &alice),
        vec![(Direction::In, MessageStatus::Received, NOW, "one".into())]
    );
}

// --- Resending to a contact's new device (spec §9).

/// The packets of `c`'s contact deliveries of `message` to `device`.
fn deliveries_to(c: &Core, message: MessageId, device: DeviceId) -> Vec<PacketId> {
    let mut stmt = c
        .store
        .conn()
        .prepare(
            "SELECT packet_id FROM deliveries \
             WHERE message_id = ?1 AND device = ?2 AND own = 0",
        )
        .unwrap();
    stmt.query_map(
        rusqlite::params![message.0.as_slice(), device.0.as_slice()],
        |r| r.get::<_, Vec<u8>>(0),
    )
    .unwrap()
    .map(|p| PacketId(p.unwrap().try_into().unwrap()))
    .collect()
}

/// The queued packet `id` of `c`, encoded.
fn queued_packet(c: &mut Core, id: PacketId, now: u64) -> Vec<u8> {
    c.pending_outbox(now)
        .unwrap()
        .into_iter()
        .find(|b| Packet::decode(b).unwrap().id == id)
        .expect("the packet is queued")
}

/// `c`'s queued packets that carry a content (receipts left out: they stay
/// queued until they expire).
fn queued_contents(c: &mut Core, now: u64) -> Vec<Vec<u8>> {
    c.pending_outbox(now)
        .unwrap()
        .into_iter()
        .filter(|b| Packet::decode(b).unwrap().kind == Kind::Message)
        .collect()
}

/// Bob's card from the device he recovered at `NOW + 1`, sent to Alice by
/// his old device as a card update: his old device goes, the new one comes.
fn bob_moves_to(w: &mut RescueWorld, b_new: &Core) -> Packet {
    let alice = w.a.fingerprint();
    let card = b_new.contact_card("Bob").unwrap();
    card_update(&mut w.b, alice, card, &mut w.rng)
}

#[test]
fn card_update_resends_unreceived_to_new_device() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let sent = w.a.send_text(&bob, "lost", NOW, &mut w.rng).unwrap();
    w.a.record_deposit(sent[0].id, NODE, NOW).unwrap();
    let id = message_id_of(&w.a, &bob, "lost");
    let mut b_new = w.recover_bob("b_new", NOW + 1);
    let new_device = this_device(&b_new);
    let update = bob_moves_to(&mut w, &b_new);
    let at = NOW + 100;
    assert!(matches!(
        w.a.receive(&update.encode(), "t", at, &mut w.rng).unwrap(),
        ReceiveOutcome::CardUpdated { .. }
    ));
    // A new delivery to Bob's new device, with the same message id.
    let resent = deliveries_to(&w.a, id, new_device);
    assert_eq!(resent.len(), 1);
    // The delivery to the old device keeps its state.
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::OnNetwork);
    let bytes = queued_packet(&mut w.a, resent[0], at);
    // Bob's new device, which knows Alice again, reads it as her message.
    b_new
        .add_contact(&w.a.contact_card("Alice").unwrap(), None, at, &mut w.rng)
        .unwrap();
    let out = b_new.receive(&bytes, "t", at + 10, &mut w.rng).unwrap();
    assert!(
        matches!(&out, ReceiveOutcome::Message { text, .. } if text == "lost"),
        "{out:?}"
    );
    let row = b_new
        .messages_with(&alice, NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.body == "lost")
        .unwrap();
    assert_eq!(row.wire_id, Some(id.0));
    // Its receipt makes the message received at Alice's.
    deliver_all_at(&mut b_new, &mut w.a, at + 20, &mut w.rng);
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::Received);
}

#[test]
fn resend_skips_already_received() {
    let mut w = rescue_world();
    let bob = w.b.fingerprint();
    let at = NOW + 100;
    // Received by Bob's old device (rescue_world's "x", and "seen").
    let seen = w.a.send_text(&bob, "seen", NOW, &mut w.rng).unwrap();
    w.b.receive(&seen[0].encode(), "t", NOW, &mut w.rng)
        .unwrap();
    deliver_all_at(&mut w.b, &mut w.a, NOW, &mut w.rng);
    assert_eq!(status_of(&w.a, &bob, "seen"), MessageStatus::Received);
    // An ephemeral already erased at `at`, and a message out of the window.
    w.a.send_message(&bob, "gone", None, Some(60), NOW, &mut w.rng)
        .unwrap();
    w.a.send_text(&bob, "old", NOW, &mut w.rng).unwrap();
    w.a.store
        .conn()
        .execute(
            "UPDATE messages SET at = ?1 WHERE body = 'old'",
            [i(at - MAX_AGE_SECS)],
        )
        .unwrap();
    // Only this one goes again.
    w.a.send_text(&bob, "pending", NOW, &mut w.rng).unwrap();
    let b_new = w.recover_bob("b_new", NOW + 1);
    let new_device = this_device(&b_new);
    let update = bob_moves_to(&mut w, &b_new);
    w.a.receive(&update.encode(), "t", at, &mut w.rng).unwrap();
    let resent: Vec<String> =
        w.a.messages_with(&bob, NOW)
            .unwrap()
            .into_iter()
            .filter(|m| !deliveries_to(&w.a, m.message_id, new_device).is_empty())
            .map(|m| m.body)
            .collect();
    assert_eq!(resent, vec!["pending".to_owned()]);
}

#[test]
fn rescue_then_resend_shows_message_once() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let mut b_new = rescued_request(&mut w, &["lost"]);
    let new_device = this_device(&b_new);
    let at = RESCUED_AT + 20;
    b_new.accept_request(&alice, None, at, &mut w.rng).unwrap();
    // Only the invitation reaches Alice (its first packet and Bob's card),
    // not REQUEST_ACCEPTED.
    for invite in b_new.pending_outbox(at).unwrap().into_iter().take(2) {
        w.a.receive(&invite, "t", at + 10, &mut w.rng).unwrap();
    }
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::Rescued);
    // Alice resends her message to the new device, which got its copy.
    let id = message_id_of(&w.a, &bob, "lost");
    let resent = deliveries_to(&w.a, id, new_device);
    assert_eq!(resent.len(), 1);
    let bytes = queued_packet(&mut w.a, resent[0], at + 10);
    let out = b_new.receive(&bytes, "t", at + 20, &mut w.rng).unwrap();
    assert!(
        matches!(
            out,
            ReceiveOutcome::DuplicateMessage | ReceiveOutcome::Duplicate
        ),
        "{out:?}"
    );
    assert_eq!(
        conversation(&b_new, &alice),
        vec![(Direction::In, MessageStatus::Received, NOW, "lost".into())]
    );
    // The duplicate is acked: its receipt alone makes the message received.
    let acks: Vec<Vec<u8>> = b_new
        .pending_outbox(at + 20)
        .unwrap()
        .into_iter()
        .filter(|b| {
            let p = Packet::decode(b).unwrap();
            p.kind == Kind::Ack && p.payload[..16] == resent[0].0
        })
        .collect();
    assert_eq!(acks.len(), 1);
    w.a.receive(&acks[0], "t", at + 30, &mut w.rng).unwrap();
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::Received);
}

#[test]
fn request_accepted_cancels_resends_of_listed_messages() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let mut b_new = rescued_request(&mut w, &["one", "two"]);
    let new_device = this_device(&b_new);
    let at = RESCUED_AT + 20;
    b_new.accept_request(&alice, None, at, &mut w.rng).unwrap();
    // The invitation (Bob's card) and REQUEST_ACCEPTED behind it, read in
    // one pass, as one introduction fetch brings them.
    for bytes in b_new.pending_outbox(at).unwrap() {
        w.a.receive(&bytes, "t", at + 10, &mut w.rng).unwrap();
    }
    let queued: Vec<PacketId> =
        w.a.pending_outbox(at + 10)
            .unwrap()
            .iter()
            .map(|b| Packet::decode(b).unwrap().id)
            .collect();
    for text in ["one", "two"] {
        // The card resent it to the new device; the list cancelled that.
        let resent = deliveries_to(&w.a, message_id_of(&w.a, &bob, text), new_device);
        assert_eq!(resent.len(), 1, "{text}");
        assert!(!queued.contains(&resent[0]), "{text}");
        assert_eq!(status_of(&w.a, &bob, text), MessageStatus::Received);
    }
}

#[test]
fn resend_takes_the_oldest_fifty() {
    let mut w = rescue_world();
    let bob = w.b.fingerprint();
    let count = u64::from(send::MAX_RESENT) + 1;
    for k in 0..count {
        w.a.send_text(&bob, &format!("m{k}"), NOW + k, &mut w.rng)
            .unwrap();
    }
    let b_new = w.recover_bob("b_new", NOW + 1);
    let new_device = this_device(&b_new);
    let update = bob_moves_to(&mut w, &b_new);
    w.a.receive(&update.encode(), "t", NOW + count + 10, &mut w.rng)
        .unwrap();
    let resent: Vec<String> =
        w.a.messages_with(&bob, NOW)
            .unwrap()
            .into_iter()
            .filter(|m| !deliveries_to(&w.a, m.message_id, new_device).is_empty())
            .map(|m| m.body)
            .collect();
    let oldest: Vec<String> = (0..count - 1).map(|k| format!("m{k}")).collect();
    assert_eq!(resent, oldest);
}

/// Minor 13: card updates that keep adding devices reseal my unreceived
/// messages at most `MAX_RESENT` packets per contact per day.
#[test]
fn resends_are_capped_per_contact_per_day() {
    let mut w = rescue_world();
    let bob = w.b.fingerprint();
    let count = u64::from(send::MAX_RESENT);
    for k in 0..count {
        w.a.send_text(&bob, &format!("m{k}"), NOW + k, &mut w.rng)
            .unwrap();
    }
    let b_new = w.recover_bob("b_new", NOW + 1);
    let new_device = this_device(&b_new);
    let update = bob_moves_to(&mut w, &b_new);
    let at = NOW + count + 10;
    w.a.receive(&update.encode(), "t", at, &mut w.rng).unwrap();
    let resent_to = |c: &Core| {
        c.messages_with(&bob, NOW)
            .unwrap()
            .iter()
            .map(|m| deliveries_to(c, m.message_id, new_device).len())
            .sum::<usize>()
    };
    assert_eq!(resent_to(&w.a), 50);
    // Another device flip the same day: nothing more.
    let again = w.a.store.transaction(|tx| {
        send::resend_unreceived(tx, &w.a.device, bob, &[new_device], at + 60, &mut w.rng)
    });
    assert_eq!(again.unwrap(), 0);
    assert_eq!(resent_to(&w.a), 50);
    // The next day, the budget is back.
    let next = at + 86_400;
    let later = w.a.store.transaction(|tx| {
        send::resend_unreceived(tx, &w.a.device, bob, &[new_device], next, &mut w.rng)
    });
    assert_eq!(later.unwrap(), 50);
}

// --- Contacts backup (spec §8).

use backup::{
    BACKUP_MAX_JITTER_SECS, BACKUP_MIN_INTERVAL_SECS, BACKUP_REFRESH_SECS, BACKUP_RETRY_FIRST_SECS,
    BACKUP_RETRY_MAX_SECS, BackupError, RestoreLookup, SlotCandidate, SlotWrite,
};

/// Past this long after the last write, any change has made the backup due.
const CHANGE_DUE: u64 = BACKUP_MIN_INTERVAL_SECS + BACKUP_MAX_JITTER_SECS;

/// When `c`'s unwritten changes make its backup due, the last write at
/// `last`.
fn change_due_at(c: &Core, last: u64) -> u64 {
    let keys = c.backup_keys().unwrap().unwrap();
    backup::change_due_at(&c.store, &keys, last)
        .unwrap()
        .expect("a change not written yet")
}

/// What a node that holds every part of `w` serves back.
fn candidate(w: &SlotWrite) -> SlotCandidate {
    SlotCandidate {
        seq: w.seq,
        parts: w.parts.iter().map(|(_, _, data, _)| data.clone()).collect(),
    }
}

/// Five node names, as the network layer reports them.
fn five_nodes() -> Vec<String> {
    (0..5).map(|i| format!("node{i}")).collect()
}

/// `c`'s due write at `now`, recorded as stored on five nodes.
fn write_backup(c: &mut Core, now: u64, rng: &mut StdRng) -> SlotWrite {
    let w = c.backup_due(now).unwrap().expect("a backup is due");
    c.record_backup_written(w.seq, w.generation, five_nodes(), w.size_bucket, now, rng)
        .unwrap();
    w
}

/// Alice (admin, phrase kept) with Bob (alias "bob", verified, with his
/// rescue certificate), Carol (a contact she blocked) and Dave (a contact
/// she removed).
struct BackupWorld {
    dir: TempDir,
    a: Core,
    phrase: String,
    bob: Core,
    carol: Core,
    dave: Core,
    rng: StdRng,
}

fn backup_world() -> BackupWorld {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(91);
    let (mut a, phrase) =
        Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let mut others = Vec::new();
    for (name, key) in [("bob", 2u8), ("carol", 3), ("dave", 4)] {
        let (c, _) = Core::create(&dir.path().join(name), &[key; 32], name, NOW, &mut rng).unwrap();
        a.add_contact(&c.contact_card(name).unwrap(), Some(name), NOW, &mut rng)
            .unwrap();
        others.push(c);
    }
    let dave = others.pop().unwrap();
    let carol = others.pop().unwrap();
    let bob = others.pop().unwrap();
    a.mark_verified(&bob.fingerprint(), NOW, &mut rng).unwrap();
    a.store
        .put_contact_rescue(bob.fingerprint(), &own_cert(&bob).unwrap(), NOW)
        .unwrap();
    a.block_contact(&carol.fingerprint(), NOW, &mut rng)
        .unwrap();
    a.remove_contact(&dave.fingerprint(), NOW, &mut rng)
        .unwrap();
    BackupWorld {
        dir,
        a,
        phrase: phrase.as_str().to_owned(),
        bob,
        carol,
        dave,
        rng,
    }
}

impl BackupWorld {
    /// Alice recovered from her phrase on a new device at `at`.
    fn recover_alice(&mut self, name: &str, at: u64) -> Core {
        Core::recover(
            &self.dir.path().join(name),
            &[9; 32],
            &self.phrase,
            name,
            at,
            &mut self.rng,
        )
        .unwrap()
    }
}

fn restore_rows(c: &Core) -> Vec<(Fingerprint, u64)> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT fp, due_at FROM restore_invites ORDER BY due_at, fp")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))
        .unwrap()
        .map(|r| {
            let (fp, at) = r.unwrap();
            (
                Fingerprint(fp.try_into().unwrap()),
                u64::try_from(at).unwrap(),
            )
        })
        .collect()
}

/// R53: rescue keys derive from the root and the restored contacts already
/// hold my certificate (from the backup's own invitations), so a restored
/// device announces nothing: no burst of Initials in its first sync.
#[test]
fn restored_device_announces_no_rescue_key() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let written = write_backup(&mut w.a, NOW + 1, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    let out = r
        .finish_restore(
            RestoreLookup::Found(vec![candidate(&written)]),
            at,
            &mut w.rng,
        )
        .unwrap();
    assert_eq!(out.contacts, 2);
    let before = r.pending_outbox(at).unwrap().len();
    assert_eq!(r.announce_rescue_keys(at, &mut w.rng).unwrap(), 0);
    assert_eq!(r.pending_outbox(at).unwrap().len(), before);
    // A new identity has no older contact to tell either.
    let (_dir, mut fresh) = {
        let dir = tempfile::tempdir().unwrap();
        let (c, _) = Core::create(&dir.path().join("f"), &[9; 32], "f", NOW, &mut w.rng).unwrap();
        (dir, c)
    };
    assert!(
        fresh
            .store
            .get_meta::<bool>(rescue::META_RESCUE_ANNOUNCED)
            .unwrap()
            .is_some()
    );
    assert_eq!(fresh.announce_rescue_keys(NOW, &mut w.rng).unwrap(), 0);
}

#[test]
fn backup_round_trip_restores_contacts_blocked_removed_and_certs() {
    let mut w = backup_world();
    let (bob, carol, dave) = (
        w.bob.fingerprint(),
        w.carol.fingerprint(),
        w.dave.fingerprint(),
    );
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let written = write_backup(&mut w.a, NOW + 1, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    let out = r
        .finish_restore(
            RestoreLookup::Found(vec![candidate(&written)]),
            at,
            &mut w.rng,
        )
        .unwrap();
    assert_eq!((out.contacts, out.skipped_removed), (2, 1));
    // Bob: card, alias, verified mark and rescue certificate.
    let row = r.store.get_contact(bob).unwrap().unwrap();
    assert_eq!(row.alias, "bob");
    assert!(row.verified);
    assert_eq!(row.card, w.a.store.get_contact(bob).unwrap().unwrap().card);
    assert_eq!(
        r.store.contact_rescue(bob).unwrap(),
        Some(own_cert(&w.bob).unwrap())
    );
    // Carol: a contact again, still blocked.
    assert!(r.store.get_contact(carol).unwrap().is_some());
    assert!(r.store.block_state(carol).unwrap().blocked);
    // Dave: not a contact, his removal trace kept.
    assert!(r.store.get_contact(dave).unwrap().is_none());
    assert!(r.store.contact_clock(dave).unwrap().unwrap().removed);
    // The backup is back on, written from this device from now on.
    let status = r.backup_status().unwrap();
    assert!(status.enabled && status.is_admin && !status.restore_pending);
    let next = r
        .backup_due(at)
        .unwrap()
        .expect("due on the restored device");
    assert!(next.seq > written.seq);
    assert_eq!(r.backup_slot(), w.a.backup_slot());
    // Only Bob is invited: Carol is blocked, Dave removed.
    assert_eq!(restore_rows(&r), vec![(bob, at)]);
}

#[test]
fn backup_padded_to_bucket() {
    let mut w = backup_world();
    // Three contacts (Carol blocked, Dave removed: one trace).
    let (_de, eve) = party("eve", 6);
    w.a.add_contact(&eve.contact_card("Eve").unwrap(), None, NOW, &mut w.rng)
        .unwrap();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let due = w.a.backup_due(NOW).unwrap().unwrap();
    assert_eq!(due.size_bucket, 16 * 1024);
    let total: usize = due.parts.iter().map(|(_, _, d, _)| d.len()).sum();
    assert_eq!(total, 16 * 1024);
    // One part: 16 KiB fits in a slot part.
    assert_eq!(due.parts.len(), 1);
    assert_eq!((due.parts[0].0, due.parts[0].1), (0, 1));
    assert_eq!(backup::bucket_for(16 * 1024).unwrap(), 16 * 1024);
    assert_eq!(backup::bucket_for(16 * 1024 + 1).unwrap(), 64 * 1024);
    assert_eq!(backup::bucket_for(1 << 20).unwrap(), 1 << 20);
    assert_eq!(backup::bucket_for((1 << 20) + 1), Err(CoreError::TooLarge));
}

#[test]
fn backup_not_due_on_linked_device() {
    let (_dir, mut a, mut t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    write_backup(&mut a, NOW + 1, &mut rng);
    deliver_all(&mut a, &mut t, &mut rng);
    // The tablet never has the backup keys: nothing due, nothing to enable,
    // no slot to read. It shows what the admin told it.
    assert_eq!(t.backup_due(NOW + 2 * BACKUP_REFRESH_SECS).unwrap(), None);
    assert_eq!(t.enable_backup(NOW, &mut rng), Err(CoreError::NotAdmin));
    assert_eq!(t.backup_slot(), None);
    let status = t.backup_status().unwrap();
    assert!(status.enabled && !status.is_admin);
    assert_eq!(status.last_written, Some(NOW + 1));
    assert_eq!(status.nodes, five_nodes());
    assert_eq!(status.size_bucket, 16 * 1024);
    assert_eq!(status.last_error, None);
    // A contact added on the tablet reaches the admin: its backup is due
    // again once the hour has passed.
    let (_db, bob) = party("bob", 5);
    t.add_contact(&bob.contact_card("Bob").unwrap(), None, NOW + 2, &mut rng)
        .unwrap();
    assert_eq!(a.backup_due(NOW + 1 + CHANGE_DUE).unwrap(), None);
    deliver_all(&mut t, &mut a, &mut rng);
    assert!(a.store.get_contact(bob.fingerprint()).unwrap().is_some());
    assert!(a.backup_due(NOW + 1 + CHANGE_DUE).unwrap().is_some());
}

#[test]
fn backup_due_after_change_but_at_most_hourly() {
    let mut w = backup_world();
    // Off by default.
    assert_eq!(w.a.backup_due(NOW).unwrap(), None);
    assert!(!w.a.backup_status().unwrap().enabled);
    // Turned on: written at once.
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let first = write_backup(&mut w.a, NOW, &mut w.rng);
    assert_eq!(first.seq, NOW - NOW % SEQ_CLOCK_STEP_SECS);
    assert_eq!(w.a.backup_due(NOW + 10).unwrap(), None);
    // A change: due again, at least an hour after the last write plus a
    // keyed delay below six hours, never before.
    w.a.set_alias(&w.bob.fingerprint(), "bobby", NOW + 10, &mut w.rng)
        .unwrap();
    let at = change_due_at(&w.a, NOW);
    assert!((NOW + BACKUP_MIN_INTERVAL_SECS..NOW + CHANGE_DUE).contains(&at));
    assert_eq!(w.a.backup_due(NOW + 10).unwrap(), None);
    assert_eq!(w.a.backup_due(at - 1).unwrap(), None);
    let second = w.a.backup_due(at).unwrap().expect("due after the delay");
    assert!(second.seq > first.seq && second.seq <= at);
    w.a.record_backup_written(
        second.seq,
        second.generation,
        five_nodes(),
        second.size_bucket,
        at,
        &mut w.rng,
    )
    .unwrap();
    assert_eq!(w.a.backup_due(at + CHANGE_DUE).unwrap(), None);
    // Every kind of change counts: a block, a verification, a removal, a
    // received certificate.
    let carol = w.carol.fingerprint();
    let bob = w.bob.fingerprint();
    let mut t = at;
    for case in 0..3 {
        let last = t;
        t += 10;
        match case {
            0 => w.a.unblock_contact(&carol, t, &mut w.rng).unwrap(),
            1 => w.a.unmark_verified(&bob, t, &mut w.rng).unwrap(),
            _ => w.a.remove_contact(&bob, t, &mut w.rng).unwrap(),
        }
        t = change_due_at(&w.a, last);
        assert_eq!(w.a.backup_due(t - 1).unwrap(), None, "case {case}");
        let due = w.a.backup_due(t).unwrap().expect("a change makes it due");
        w.a.record_backup_written(
            due.seq,
            due.generation,
            five_nodes(),
            due.size_bucket,
            t,
            &mut w.rng,
        )
        .unwrap();
        assert_eq!(w.a.backup_due(t + CHANGE_DUE).unwrap(), None);
    }
    let carol_cert = own_cert(&w.carol).unwrap();
    {
        let Core { store, .. } = &mut w.a;
        store
            .transaction(|tx| rescue::on_rescue_key(tx, carol, carol_cert.clone(), t + 10))
            .unwrap();
    }
    assert!(w.a.backup_due(t + CHANGE_DUE).unwrap().is_some());
    // The delay is a keyed function of the change: it varies from one
    // change to the next, always within its bound.
    let keys = w.a.backup_keys().unwrap().unwrap();
    let delays: std::collections::HashSet<u64> = (1..=64)
        .map(|g| BACKUP_MIN_INTERVAL_SECS + backup::change_jitter(&keys, g))
        .collect();
    assert!(
        delays
            .iter()
            .all(|d| (BACKUP_MIN_INTERVAL_SECS..CHANGE_DUE).contains(d))
    );
    assert!(delays.len() > 50, "{}", delays.len());
}

#[test]
fn change_during_a_write_keeps_the_backup_due() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    // A write is handed out; while it travels, a removal comes in.
    let due = w.a.backup_due(NOW).unwrap().unwrap();
    w.a.remove_contact(&w.bob.fingerprint(), NOW + 1, &mut w.rng)
        .unwrap();
    w.a.record_backup_written(
        due.seq,
        due.generation,
        five_nodes(),
        due.size_bucket,
        NOW + 2,
        &mut w.rng,
    )
    .unwrap();
    // The block written still holds Bob: due again after the delay.
    assert!(w.a.backup_due(NOW + 2 + CHANGE_DUE).unwrap().is_some());
    let next = write_backup(&mut w.a, NOW + 2 + CHANGE_DUE, &mut w.rng);
    // Written with nothing new: not due before the refresh.
    assert_eq!(w.a.backup_due(NOW + 2 + 2 * CHANGE_DUE).unwrap(), None);
    assert!(next.seq > due.seq);
}

/// R54: a due write that keeps failing waits 1 min, then twice as long
/// each time, at most 6 h; nothing is due before its retry date.
#[test]
fn failing_backup_write_backs_off_exponentially() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let mut t = NOW;
    let mut delay = BACKUP_RETRY_FIRST_SECS;
    for failure in 1..=12 {
        assert!(w.a.backup_due(t).unwrap().is_some(), "failure {failure}");
        w.a.record_backup_failed(BackupError::Unreachable, t)
            .unwrap();
        assert_eq!(w.a.backup_due(t + delay - 1).unwrap(), None, "{failure}");
        t += delay;
        delay = (delay * 2).min(BACKUP_RETRY_MAX_SECS);
    }
    assert_eq!(delay, BACKUP_RETRY_MAX_SECS);
    // A write that succeeds starts the back-off again from 1 min.
    write_backup(&mut w.a, t, &mut w.rng);
    let t = t + BACKUP_REFRESH_SECS;
    w.a.record_backup_failed(BackupError::Unreachable, t)
        .unwrap();
    assert_eq!(
        w.a.backup_due(t + BACKUP_RETRY_FIRST_SECS - 1).unwrap(),
        None
    );
    assert!(
        w.a.backup_due(t + BACKUP_RETRY_FIRST_SECS)
            .unwrap()
            .is_some()
    );
}

/// R54: a new change (a new dirty generation) ends the back-off: the write
/// is due on the usual terms, and its next failure waits 1 min again.
#[test]
fn backup_back_off_resets_on_a_new_change() {
    let mut w = backup_world();
    let bob = w.bob.fingerprint();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let mut t = NOW;
    for _ in 0..6 {
        w.a.record_backup_failed(BackupError::Unreachable, t)
            .unwrap();
        t += 1;
    }
    assert_eq!(w.a.backup_due(t).unwrap(), None);
    w.a.set_alias(&bob, "bobby", t, &mut w.rng).unwrap();
    assert!(w.a.backup_due(t).unwrap().is_some());
    w.a.record_backup_failed(BackupError::Unreachable, t)
        .unwrap();
    assert_eq!(
        w.a.backup_due(t + BACKUP_RETRY_FIRST_SECS - 1).unwrap(),
        None
    );
    assert!(
        w.a.backup_due(t + BACKUP_RETRY_FIRST_SECS)
            .unwrap()
            .is_some()
    );
    // Turning it on again also clears it.
    w.a.record_backup_failed(BackupError::Unreachable, t)
        .unwrap();
    w.a.enable_backup(t, &mut w.rng).unwrap();
    assert!(w.a.backup_due(t).unwrap().is_some());
}

/// M11: a backup too large for the largest bucket is not collected and
/// sealed again on every sync: `TooLarge` holds for its dirty generation,
/// and a change makes it due again.
#[test]
fn too_large_backup_waits_for_a_change() {
    let mut w = backup_world();
    let bob = w.bob.fingerprint();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    w.a.record_backup_failed(BackupError::TooLarge, NOW)
        .unwrap();
    assert_eq!(w.a.backup_due(NOW).unwrap(), None);
    assert_eq!(w.a.backup_due(NOW + 2 * BACKUP_REFRESH_SECS).unwrap(), None);
    assert_eq!(
        w.a.backup_status().unwrap().last_error,
        Some(BackupError::TooLarge)
    );
    w.a.set_alias(&bob, "bobby", NOW + 10, &mut w.rng).unwrap();
    assert!(w.a.backup_due(NOW + 10).unwrap().is_some());
}

#[test]
fn backup_refreshed_after_30_days() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    write_backup(&mut w.a, NOW, &mut w.rng);
    assert_eq!(w.a.backup_due(NOW + BACKUP_REFRESH_SECS - 1).unwrap(), None);
    let due = w.a.backup_due(NOW + BACKUP_REFRESH_SECS).unwrap().unwrap();
    let clock = NOW + BACKUP_REFRESH_SECS;
    assert_eq!(due.seq, clock - clock % SEQ_CLOCK_STEP_SECS);
    // A failure leaves it due after its back-off (R54), and never reuses
    // the seq it handed out.
    w.a.record_backup_failed(BackupError::Unreachable, NOW + BACKUP_REFRESH_SECS)
        .unwrap();
    assert_eq!(
        w.a.backup_status().unwrap().last_error,
        Some(BackupError::Unreachable)
    );
    let retry =
        w.a.backup_due(NOW + BACKUP_REFRESH_SECS + BACKUP_RETRY_FIRST_SECS)
            .unwrap()
            .unwrap();
    assert!(retry.seq > due.seq);
    // Stored on two nodes out of five: written, but partial.
    w.a.record_backup_written(
        retry.seq,
        retry.generation,
        vec!["n1".into(), "n2".into()],
        retry.size_bucket,
        NOW + BACKUP_REFRESH_SECS,
        &mut w.rng,
    )
    .unwrap();
    let status = w.a.backup_status().unwrap();
    assert_eq!(status.last_error, Some(BackupError::Partial));
    assert_eq!(status.last_written, Some(NOW + BACKUP_REFRESH_SECS));
    assert!(
        w.a.transparency_log(100)
            .unwrap()
            .iter()
            .any(|(_, e)| matches!(
                e,
                TransparencyEvent::BackupWritten {
                    size_bucket: 16_384,
                    nodes: 2
                }
            ))
    );
}

#[test]
fn restore_picks_highest_valid_seq() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let old = write_backup(&mut w.a, NOW, &mut w.rng);
    let (_de, eve) = party("eve", 6);
    let later = NOW + CHANGE_DUE;
    w.a.add_contact(
        &eve.contact_card("Eve").unwrap(),
        None,
        NOW + 10,
        &mut w.rng,
    )
    .unwrap();
    let new = write_backup(&mut w.a, later, &mut w.rng);
    assert!(new.seq > old.seq);
    // The older block served under a higher seq (it would bring back what
    // changed since), a higher seq whose bytes were tampered with, the
    // newer parts served under the older seq, an empty answer: all skipped.
    let mut replayed = candidate(&old);
    replayed.seq = new.seq + 10;
    let mut relabelled = candidate(&new);
    relabelled.seq = old.seq;
    let mut flipped = candidate(&new);
    flipped.parts[0][100] ^= 1;
    flipped.seq = new.seq + 7;
    let empty = SlotCandidate {
        seq: new.seq + 20,
        parts: Vec::new(),
    };
    // A seq no node stores (above `i64::MAX`) is not taken as mine.
    let absurd = SlotCandidate {
        seq: u64::MAX,
        parts: vec![vec![0; 100]],
    };
    let mut r = w.recover_alice("r", later + 10);
    let out = r
        .finish_restore(
            RestoreLookup::Found(vec![
                candidate(&old),
                replayed,
                relabelled,
                flipped,
                empty,
                absurd,
                candidate(&new),
            ]),
            later + 10,
            &mut w.rng,
        )
        .unwrap();
    // The newer backup, with Eve.
    assert_eq!(out.contacts, 3);
    assert!(r.store.get_contact(eve.fingerprint()).unwrap().is_some());
    // The next write goes above every seq a node served, readable or not
    // (a node holding seq + 20 would refuse anything lower).
    let next = r.backup_due(later + 10).unwrap().unwrap();
    assert!(next.seq > new.seq + 20, "{} {}", next.seq, new.seq);
    assert!(next.seq < 1 << 40);
}

#[test]
fn restore_rejects_missing_or_mixed_parts() {
    let mut w = backup_world();
    // Enough contacts for more than one part: a 64 KiB block.
    for k in 0..12u8 {
        let (_d, c) = party("x", 20 + k);
        w.a.add_contact(&c.contact_card("X").unwrap(), None, NOW, &mut w.rng)
            .unwrap();
    }
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let old = write_backup(&mut w.a, NOW, &mut w.rng);
    assert!(old.parts.len() > 1, "{}", old.parts.len());
    let later = NOW + CHANGE_DUE;
    w.a.set_alias(&w.bob.fingerprint(), "bobby", NOW + 10, &mut w.rng)
        .unwrap();
    let new = write_backup(&mut w.a, later, &mut w.rng);
    assert_eq!(new.parts.len(), old.parts.len());
    let mut missing = candidate(&new);
    missing.parts.pop();
    let mut mixed = candidate(&new);
    mixed.parts[0] = old.parts[0].2.clone();
    let mut r = w.recover_alice("r", later + 10);
    let refused = r.finish_restore(
        RestoreLookup::Found(vec![missing, mixed]),
        later + 10,
        &mut w.rng,
    );
    assert!(refused.is_err());
    // Nothing usable: the guard stays, and a retry can still succeed.
    assert!(r.backup_status().unwrap().restore_pending);
    let out = r
        .finish_restore(
            RestoreLookup::Found(vec![candidate(&old)]),
            later + 20,
            &mut w.rng,
        )
        .unwrap();
    assert_eq!(out.contacts, 2 + 12);
}

#[test]
fn restore_does_not_invite_removed_contacts() {
    let mut w = backup_world();
    let dave = w.dave.fingerprint();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let written = write_backup(&mut w.a, NOW, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    let out = r
        .finish_restore(
            RestoreLookup::Found(vec![candidate(&written)]),
            at,
            &mut w.rng,
        )
        .unwrap();
    assert_eq!(out.skipped_removed, 1);
    assert!(restore_rows(&r).iter().all(|(fp, _)| *fp != dave));
    assert_eq!(r.send_restore_invites(at + 1_000, &mut w.rng).unwrap(), 1);
    // Nothing sealed for Dave's device.
    let dave_device = w.dave.device.public().id();
    let to_dave: i64 = r
        .store
        .conn()
        .query_row(
            "SELECT count(*) FROM deliveries WHERE device = ?1",
            [dave_device.0.as_slice()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(to_dave, 0);
    // Not a contact, and a rescue copy from him is still dropped.
    assert!(r.store.get_contact(dave).unwrap().is_none());
    let w_dave = &w.dave;
    let outcome = on_rescue_from(&mut r, w_dave, vec![rescued_text(1)], at, at, &mut w.rng);
    assert_eq!(
        outcome,
        rescue::RescueOutcome::Dropped(rescue::DropReason::Removed)
    );
}

/// Ruling R33: syncs far apart never send the restore invitations in one
/// burst. One call sends at most `RESTORE_INVITES_PER_CALL`, and the rows
/// left are spaced again from it, a random gap apart.
#[test]
fn restore_invites_leave_three_at_most_then_spaced_again() {
    let mut w = backup_world();
    let others: Vec<(TempDir, Core)> = [("eve", 6), ("fay", 7), ("gus", 8), ("hal", 9)]
        .into_iter()
        .map(|(n, seed)| party(n, seed))
        .collect();
    for (_, c) in &others {
        w.a.add_contact(&c.contact_card("X").unwrap(), None, NOW, &mut w.rng)
            .unwrap();
    }
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let written = write_backup(&mut w.a, NOW, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    r.finish_restore(
        RestoreLookup::Found(vec![candidate(&written)]),
        at,
        &mut w.rng,
    )
    .unwrap();
    // Bob and the four others (Carol is blocked).
    assert_eq!(restore_rows(&r).len(), 5);
    // The first sync comes a day later: every row is due, 3 leave.
    let day = at + 86_400;
    assert_eq!(r.send_restore_invites(day, &mut w.rng).unwrap(), 3);
    let left: Vec<u64> = restore_rows(&r).iter().map(|(_, d)| *d).collect();
    assert_eq!(left.len(), 2);
    assert_gaps(day, &left);
    assert_eq!(r.send_restore_invites(left[0] - 1, &mut w.rng).unwrap(), 0);
    assert_eq!(r.send_restore_invites(left[0], &mut w.rng).unwrap(), 1);
    // The last one keeps its spacing from the one before.
    let last: Vec<u64> = restore_rows(&r).iter().map(|(_, d)| *d).collect();
    assert_eq!(last.len(), 1);
    assert!(last[0] >= left[0] + RESTORE_INVITE_SPACING_SECS);
    assert_eq!(
        r.send_restore_invites(day + 100_000, &mut w.rng).unwrap(),
        1
    );
    assert!(restore_rows(&r).is_empty());
}

#[test]
fn restore_invites_are_staggered() {
    let mut w = backup_world();
    let (_de, eve) = party("eve", 6);
    let (_df, fay) = party("fay", 7);
    for c in [&eve, &fay] {
        w.a.add_contact(&c.contact_card("X").unwrap(), None, NOW, &mut w.rng)
            .unwrap();
    }
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let written = write_backup(&mut w.a, NOW, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    r.finish_restore(
        RestoreLookup::Found(vec![candidate(&written)]),
        at,
        &mut w.rng,
    )
    .unwrap();
    // Bob, Eve and Fay (Carol is blocked), a random gap apart.
    let rows = restore_rows(&r);
    let due: Vec<u64> = rows.iter().map(|(_, d)| *d).collect();
    assert_eq!(due.len(), 3);
    assert_eq!(due[0], at);
    assert_gaps(at, &due[1..]);
    let contents = |r: &mut Core, now: u64| -> Vec<Packet> {
        queued_contents(r, now)
            .iter()
            .map(|b| Packet::decode(b).unwrap())
            .collect()
    };
    assert_eq!(r.send_restore_invites(at, &mut w.rng).unwrap(), 1);
    // To the first contact: an invitation (a first message in a new
    // session, then my card and padding in it), then my rescue certificate
    // behind it.
    let first = contents(&mut r, at);
    assert_eq!(first.len(), 4);
    assert!(matches!(
        parse_wire(&first[0].payload).unwrap(),
        Wire::Initial { .. }
    ));
    assert!(matches!(
        parse_wire(&first[1].payload).unwrap(),
        Wire::Normal { .. }
    ));
    // The rows left are spaced again from that call.
    let next = |r: &Core| restore_rows(r).first().map(|(_, d)| *d).unwrap();
    let second = next(&r);
    assert_gaps(at, &[second]);
    assert_eq!(r.send_restore_invites(second - 1, &mut w.rng).unwrap(), 0);
    assert_eq!(r.send_restore_invites(second, &mut w.rng).unwrap(), 1);
    assert_eq!(contents(&mut r, second).len(), 8);
    let third = next(&r);
    assert_gaps(second, &[third]);
    assert_eq!(r.send_restore_invites(third, &mut w.rng).unwrap(), 1);
    assert_eq!(contents(&mut r, third).len(), 12);
    assert_eq!(restore_rows(&r), Vec::new());
    assert_eq!(
        r.send_restore_invites(third + 10_000, &mut w.rng).unwrap(),
        0
    );
}

/// Each of `due` comes a gap in `RESTORE_INVITE_SPACING_SECS..=
/// RESTORE_INVITE_MAX_SPACING_SECS` after the one before, the first after
/// `from`.
fn assert_gaps(from: u64, due: &[u64]) {
    let mut prev = from;
    for &d in due {
        let gap = d - prev;
        assert!(
            (RESTORE_INVITE_SPACING_SECS..=RESTORE_INVITE_MAX_SPACING_SECS).contains(&gap),
            "gap {gap}"
        );
        prev = d;
    }
}

#[test]
fn restore_with_backup_full_scenario() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let b_old = w.b.device.public();
    // Bob's backup holds Alice.
    w.b.enable_backup(NOW, &mut w.rng).unwrap();
    let written = write_backup(&mut w.b, NOW, &mut w.rng);
    // Alice writes; Bob's old device never reads it.
    let sent = w.a.send_text(&bob, "lost", NOW + 5, &mut w.rng).unwrap();
    w.a.record_deposit(sent[0].id, NODE, NOW + 5).unwrap();
    // Bob restores with his phrase and finds his backup.
    let at = NOW + 100;
    let mut b_new = w.recover_bob("b_new", at);
    let b_new_device = b_new.device.public();
    let out = b_new
        .finish_restore(
            RestoreLookup::Found(vec![candidate(&written)]),
            at,
            &mut w.rng,
        )
        .unwrap();
    assert_eq!(out.contacts, 1);
    assert!(b_new.store.get_contact(alice).unwrap().is_some());
    assert_eq!(b_new.send_restore_invites(at, &mut w.rng).unwrap(), 1);
    // Alice reads the invitation as Bob's new card: no request.
    deliver_all_at(&mut b_new, &mut w.a, at + 10, &mut w.rng);
    assert!(request_of(&w.a, bob).is_none());
    let card = load_card(&w.a.store.get_contact(bob).unwrap().unwrap().card).unwrap();
    assert!(requests::lists(&card, &b_new_device));
    assert!(!requests::lists(&card, &b_old));
    // She resends what Bob never got to his new device, which knows her.
    deliver_all_at(&mut w.a, &mut b_new, at + 20, &mut w.rng);
    assert!(request_of(&b_new, alice).is_none());
    assert!(
        b_new
            .messages_with(&alice, NOW)
            .unwrap()
            .iter()
            .any(|m| m.body == "lost" && m.direction == Direction::In)
    );
    // Its receipt: received at Alice's.
    deliver_all_at(&mut b_new, &mut w.a, at + 30, &mut w.rng);
    assert_eq!(status_of(&w.a, &bob, "lost"), MessageStatus::Received);
}

/// R57: an erase counts as done only once every node of the last write
/// took the deletion; until then the core remembers it (across launches)
/// and a retry adds the nodes it reaches.
#[test]
fn erase_is_done_only_when_every_writer_took_it() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    write_backup(&mut w.a, NOW, &mut w.rng);
    assert_eq!(w.a.backup_status().unwrap().erase, None);
    w.a.erase_backup(NOW + 1, &mut w.rng).unwrap();
    let got =
        w.a.record_erase(vec!["node0".into(), "node1".into(), "elsewhere".into()])
            .unwrap();
    assert_eq!(
        got,
        backup::EraseProgress {
            reached: 2,
            expected: 5,
            done: false
        }
    );
    assert_eq!(w.a.backup_status().unwrap().erase, Some(got));
    // The retry sends a new deletion, to the same 5, and adds the 3 left.
    w.a.erase_backup(NOW + 2, &mut w.rng).unwrap();
    let got =
        w.a.record_erase(vec!["node2".into(), "node3".into(), "node4".into()])
            .unwrap();
    assert_eq!(
        got,
        backup::EraseProgress {
            reached: 5,
            expected: 5,
            done: true
        }
    );
    assert_eq!(w.a.backup_status().unwrap().erase, None);
}

/// R57: a backup never written has no node to wait for: any node taking
/// the deletion ends it. Turning the backup on again forgets a pending
/// erase (the new write goes above the deletion).
#[test]
fn erase_without_a_write_and_enable_after_a_partial_erase() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    w.a.erase_backup(NOW + 1, &mut w.rng).unwrap();
    let got = w.a.record_erase(vec!["n".into()]).unwrap();
    assert_eq!((got.reached, got.expected, got.done), (1, 1, true));
    w.a.enable_backup(NOW + 2, &mut w.rng).unwrap();
    write_backup(&mut w.a, NOW + 2, &mut w.rng);
    w.a.erase_backup(NOW + 3, &mut w.rng).unwrap();
    assert!(!w.a.record_erase(vec!["node0".into()]).unwrap().done);
    w.a.enable_backup(NOW + 4, &mut w.rng).unwrap();
    assert_eq!(w.a.backup_status().unwrap().erase, None);
}

#[test]
fn erase_backup_returns_delete_and_syncs() {
    use ed25519_dalek::{Signature, VerifyingKey};
    let (_dir, mut a, mut t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    let written = write_backup(&mut a, NOW, &mut rng);
    deliver_all(&mut a, &mut t, &mut rng);
    assert!(t.backup_status().unwrap().enabled);
    let del = a.erase_backup(NOW + 5, &mut rng).unwrap();
    assert_eq!(Some(del.slot), a.backup_slot());
    assert_eq!(del.owner, written.owner);
    assert!(del.seq > written.seq);
    VerifyingKey::from_bytes(&del.owner)
        .unwrap()
        .verify_strict(
            &backup::delete_signed_bytes(&del.slot, del.seq),
            &Signature::from_bytes(&del.sig),
        )
        .unwrap();
    // Off, forgotten, logged, and told to the tablet.
    let status = a.backup_status().unwrap();
    assert!(!status.enabled);
    assert_eq!(status.last_written, None);
    assert_eq!(status.nodes, Vec::<String>::new());
    assert_eq!(a.backup_due(NOW + 2 * BACKUP_REFRESH_SECS).unwrap(), None);
    assert!(
        a.transparency_log(100)
            .unwrap()
            .iter()
            .any(|(_, e)| matches!(e, TransparencyEvent::BackupDeleted))
    );
    deliver_all(&mut a, &mut t, &mut rng);
    assert!(!t.backup_status().unwrap().enabled);
    assert_eq!(t.erase_backup(NOW + 6, &mut rng), Err(CoreError::NotAdmin));
    // Turned on again: a seq above the deletion's, which nodes keep.
    a.enable_backup(NOW + 7, &mut rng).unwrap();
    let again = a.backup_due(NOW + 7).unwrap().unwrap();
    assert!(again.seq > del.seq);
}

#[test]
fn no_backup_write_while_restore_pending() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    write_backup(&mut w.a, NOW, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    let status = r.backup_status().unwrap();
    assert!(status.restore_pending && status.is_admin && !status.enabled);
    assert_eq!(r.backup_due(at).unwrap(), None);
    assert_eq!(
        r.enable_backup(at, &mut w.rng),
        Err(CoreError::RestorePending)
    );
    // Nor a deletion: it would go above the backup not read yet.
    assert_eq!(
        r.erase_backup(at, &mut w.rng),
        Err(CoreError::RestorePending)
    );
    // The nodes said there is no backup: the guard goes, the backup can be
    // turned on.
    let out = r
        .finish_restore(RestoreLookup::NoBackup, at + 1, &mut w.rng)
        .unwrap();
    assert_eq!((out.contacts, out.skipped_removed), (0, 0));
    assert!(!r.backup_status().unwrap().restore_pending);
    assert_eq!(r.backup_due(at + 1).unwrap(), None);
    r.enable_backup(at + 2, &mut w.rng).unwrap();
    assert!(r.backup_due(at + 2).unwrap().is_some());
    // A fresh identity never has the guard.
    let (_d, fresh) = party("fresh", 8);
    assert!(!fresh.backup_status().unwrap().restore_pending);
}

#[test]
fn restore_reconciles_what_came_before_it() {
    let mut w = backup_world();
    let (bob, carol, dave) = (
        w.bob.fingerprint(),
        w.carol.fingerprint(),
        w.dave.fingerprint(),
    );
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let written = write_backup(&mut w.a, NOW, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    let alice = r.fingerprint();
    // Before the backup is read: a rescue copy from each of them, and an
    // invitation from Bob. To this device they are strangers: requests.
    for (from, n) in [(&w.bob, 1u8), (&w.carol, 2), (&w.dave, 3)] {
        let out = on_rescue_from(&mut r, from, vec![rescued_text(n)], at, at, &mut w.rng);
        assert_eq!(out, rescue::RescueOutcome::Held(1));
    }
    w.bob
        .add_contact(&r.contact_card("Alice").unwrap(), None, at, &mut w.rng)
        .unwrap();
    let invite = w.bob.invite(&alice, at, &mut w.rng).unwrap();
    assert!(matches!(
        deliver_seq(&mut r, &invite[..2], at + 1, &mut w.rng),
        ReceiveOutcome::ContactRequest { .. }
    ));
    assert_eq!(r.requests().unwrap().len(), 3);
    r.finish_restore(
        RestoreLookup::Found(vec![candidate(&written)]),
        at + 2,
        &mut w.rng,
    )
    .unwrap();
    // Bob, restored: his request is resolved as an addition, his rescued
    // message is in the conversation, his invitation replayed.
    assert!(request_of(&r, bob).is_none());
    assert_eq!(
        conversation(&r, &bob),
        vec![(Direction::In, MessageStatus::Received, NOW, "m1".into())]
    );
    assert_eq!(
        count_events(&r, |e| matches!(
            e,
            TransparencyEvent::ContactRequestResolved {
                contact,
                how: RequestResolution::AddedDirectly
            } if *contact == bob
        )),
        1
    );
    // Carol, restored and blocked: her request closed for good, her
    // message never shown.
    assert!(request_of(&r, carol).is_none());
    assert!(conversation(&r, &carol).is_empty());
    assert!(r.store.block_state(carol).unwrap().blocked);
    // Dave, removed: his request closed for good, nothing to accept, not a
    // contact again.
    assert!(request_of(&r, dave).is_none());
    assert_eq!(
        r.accept_request(&dave, None, at + 3, &mut w.rng).map(drop),
        Err(CoreError::UnknownContact)
    );
    assert!(r.store.get_contact(dave).unwrap().is_none());
    assert!(conversation(&r, &dave).is_empty());
    assert_eq!(count_table(&r, "rescue_held"), 0);
    assert!(r.requests().unwrap().is_empty());
}

#[test]
fn abandon_restore_goes_on_without_the_backup() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    write_backup(&mut w.a, NOW, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    // The backup could not be read: the user goes on without it.
    r.abandon_restore(at, &mut w.rng).unwrap();
    let status = r.backup_status().unwrap();
    assert!(!status.restore_pending && !status.enabled);
    assert!(r.contacts().unwrap().is_empty());
    assert_eq!(count_table(&r, "restore_invites"), 0);
    // The backup can be turned on again, and then written.
    r.enable_backup(at + 1, &mut w.rng).unwrap();
    assert!(r.backup_due(at + 1).unwrap().is_some());
    // Without the root: refused.
    let (_dir, _a, mut t, mut rng) = linked();
    assert_eq!(t.abandon_restore(NOW, &mut rng), Err(CoreError::NotAdmin));
}

#[test]
fn new_admin_continues_the_backup_seq() {
    let (_dir, mut a, mut t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    // The admin's clock runs far ahead: its seqs too.
    let ahead = NOW + 10_000_000;
    // T's bundle, issued at NOW, would be too old to write to by then: T
    // rotates at `ahead` and A learns the new bundle (as a `BundleUpdate`
    // would bring it).
    t.store
        .immediate_transaction(|tx| {
            crate::handshake::ring::update_ring(tx, |r| Ok(r.rotate_if_due(ahead, &mut rng)))
        })
        .unwrap();
    let fresh = own_bundle(&t.store, &t.device).unwrap();
    a.store.put_meta(META_LINKED_BUNDLES, &vec![fresh]).unwrap();
    let written = write_backup(&mut a, ahead, &mut rng);
    deliver_all_at(&mut a, &mut t, ahead, &mut rng);
    let t_id = this_device(&t);
    let root = RootIdentity::from_seed(&a.root.as_ref().unwrap().to_seed());
    a.transfer_admin(t_id, NOW, &mut rng).unwrap();
    pump(&mut a, &mut t, NOW, &mut rng);
    pump(&mut t, &mut a, NOW, &mut rng);
    assert!(t.backup_status().unwrap().is_admin);
    assert!(t.backup_status().unwrap().enabled);
    // An older copy changes nothing; a copy's seq moves mine at most 30
    // days ahead of the clock.
    let copy = |at, seq| {
        let mut c = crate::content::BackupSync {
            enabled: false,
            at,
            last_written: None,
            nodes: Vec::new(),
            size_bucket: 0,
            last_error: None,
            seq,
            sig: [0; 64],
        };
        c.sig = root.sign(crate::crypto::labels::BACKUP_SYNC, &c.signed_bytes());
        c
    };
    assert!(!backup::apply_sync(&t.store, &copy(1, u64::MAX), NOW + 20).unwrap());
    assert!(t.backup_status().unwrap().enabled);
    // At the right time, it still goes above the old admin's seq, and the
    // forged seq did not pin it.
    let del = t.erase_backup(NOW + 20, &mut rng).unwrap();
    assert!(del.seq > written.seq);
    assert!(del.seq <= ahead.max(NOW + 20 + 30 * 86_400) + 1);
}

/// A linked device holds no root: a backup state it sends (turning the
/// backup on, or off) is refused by the admin, which keeps the state the
/// user chose behind Face ID (security review M1). A copy signed by the
/// root with a date far ahead is capped, so it cannot pin the state.
#[test]
fn backup_state_from_a_linked_device_is_refused() {
    let (_dir, mut a, t, mut rng) = linked();
    assert!(!a.backup_status().unwrap().enabled);
    let forged = |sig| crate::content::BackupSync {
        enabled: true,
        at: NOW + 1,
        last_written: None,
        nodes: Vec::new(),
        size_bucket: 0,
        last_error: None,
        seq: NOW + 1,
        sig,
    };
    // Unsigned, or signed by the linked device's own key: refused.
    assert!(!backup::apply_sync(&a.store, &forged([0; 64]), NOW + 2).unwrap());
    let mut by_device = forged([0; 64]);
    by_device.sig = t.device.sign(
        crate::crypto::labels::BACKUP_SYNC,
        &by_device.signed_bytes(),
    );
    assert!(!backup::apply_sync(&a.store, &by_device, NOW + 2).unwrap());
    assert!(!a.backup_status().unwrap().enabled);
    assert!(a.backup_due(NOW + 2).unwrap().is_none());
    // Signed by the root, dated far ahead: applied with its date capped.
    let root = RootIdentity::from_seed(&a.root.as_ref().unwrap().to_seed());
    let mut far = forged([0; 64]);
    far.at = u64::MAX;
    far.sig = root.sign(crate::crypto::labels::BACKUP_SYNC, &far.signed_bytes());
    assert!(backup::apply_sync(&a.store, &far, NOW + 2).unwrap());
    a.enable_backup(NOW + 3, &mut rng).unwrap();
    a.erase_backup(NOW + 4, &mut rng).unwrap();
    assert!(!a.backup_status().unwrap().enabled);
}

#[test]
fn erase_on_the_old_admin_during_a_handover_stands() {
    let (_dir, mut a, mut t, mut rng) = linked();
    a.enable_backup(NOW, &mut rng).unwrap();
    write_backup(&mut a, NOW, &mut rng);
    deliver_all(&mut a, &mut t, &mut rng);
    let t_id = this_device(&t);
    a.transfer_admin(t_id, NOW + 10, &mut rng).unwrap();
    // The tablet holds the root now; the old admin, not acked yet, still does.
    pump(&mut a, &mut t, NOW + 10, &mut rng);
    assert!(t.backup_status().unwrap().is_admin);
    assert!(a.backup_status().unwrap().is_admin);
    // The user erases the backup on the old admin in that window.
    let del = a.erase_backup(NOW + 20, &mut rng).unwrap();
    pump(&mut a, &mut t, NOW + 20, &mut rng);
    pump(&mut t, &mut a, NOW + 20, &mut rng);
    // The new admin takes it: off, nothing to write, above the deletion
    // when turned on again.
    assert!(!t.backup_status().unwrap().enabled);
    assert_eq!(t.backup_due(NOW + 2 * BACKUP_REFRESH_SECS).unwrap(), None);
    t.enable_backup(NOW + 30, &mut rng).unwrap();
    assert!(t.backup_due(NOW + 30).unwrap().unwrap().seq > del.seq);
}

#[test]
fn change_long_after_a_write_waits_for_its_delay() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    write_backup(&mut w.a, NOW, &mut w.rng);
    // Days later, a change: not written at the next sync, but within the
    // keyed delay of it, at most six hours.
    let change = NOW + 5 * 86_400;
    w.a.set_alias(&w.bob.fingerprint(), "bobby", change, &mut w.rng)
        .unwrap();
    let at = change_due_at(&w.a, NOW);
    assert!(
        (change..change + BACKUP_MAX_JITTER_SECS).contains(&at),
        "{}",
        at - change
    );
    assert_eq!(w.a.backup_due(at - 1).unwrap(), None);
    // Further changes before the write do not move it.
    for k in 1..=5 {
        w.a.set_alias(
            &w.bob.fingerprint(),
            &format!("b{k}"),
            change + k,
            &mut w.rng,
        )
        .unwrap();
        assert_eq!(change_due_at(&w.a, NOW), at);
    }
    let due = w.a.backup_due(at).unwrap().expect("due at its delay");
    assert!(w.a.backup_due(change + CHANGE_DUE).unwrap().is_some());
    w.a.record_backup_written(
        due.seq,
        due.generation,
        five_nodes(),
        due.size_bucket,
        at,
        &mut w.rng,
    )
    .unwrap();
    assert_eq!(w.a.backup_due(at + CHANGE_DUE).unwrap(), None);
}

#[test]
fn forged_seq_on_restore_leaves_the_seq_usable() {
    let mut w = backup_world();
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    let written = write_backup(&mut w.a, NOW, &mut w.rng);
    let at = NOW + 100;
    let mut r = w.recover_alice("r", at);
    let forged = SlotCandidate {
        seq: i64::MAX as u64,
        parts: vec![vec![0; 16 * 1024]],
    };
    r.finish_restore(
        RestoreLookup::Found(vec![forged, candidate(&written)]),
        at,
        &mut w.rng,
    )
    .unwrap();
    // Above the backup read, at most 30 days ahead of the clock.
    let next = r.backup_due(at).unwrap().unwrap();
    assert!(next.seq > written.seq);
    assert!(next.seq <= at + 30 * 86_400 + 1, "{}", next.seq);
}

// --- Task 13: what the interface reads of rescues and invitations.

/// The message sheet shows the rescue copy apart: its date and state, while
/// the deliveries to the contact's devices and the relays stay those of the
/// original packets (the rescue packet is no delivery, spec §10).
#[test]
fn message_delivery_shows_the_rescue_apart_from_devices() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    deposited_text(&mut p, "lost", NOW);
    let row = row_of(&p.a, &bob, "lost");
    let before = p.a.message_delivery(row, NOW + 10).unwrap().unwrap();
    assert_eq!((before.rescue_sent_at, before.rescue_state), (None, None));
    let at = NOW + RESCUE_AFTER_SECS + 1;
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
    let queued = p.a.message_delivery(row, at).unwrap().unwrap();
    assert_eq!(queued.summary.state, MessageStatus::Rescued);
    assert_eq!(queued.rescue_sent_at, Some(at));
    assert_eq!(queued.rescue_state, Some(MessageStatus::Pending));
    let rescue = queued_rescues(&p.a).pop().unwrap();
    p.a.record_deposit(rescue.id, "R3SCUE77", at + 1).unwrap();
    let after = p.a.message_delivery(row, at + 2).unwrap().unwrap();
    assert_eq!(after.summary.state, MessageStatus::Rescued);
    assert_eq!(after.rescue_sent_at, Some(at));
    assert_eq!(after.rescue_state, Some(MessageStatus::OnNetwork));
    assert_eq!(after.deliveries, before.deliveries);
    assert_eq!(after.relays, before.relays);
    assert_eq!(after.own_copies, before.own_copies);
}

/// Every delivery summary of a rescued message carries when its rescue copy
/// left, so a bubble can say it (the list, a delivery change, the sheet).
#[test]
fn delivery_summaries_carry_the_rescue_time() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    deposited_text(&mut p, "lost", NOW);
    let row = row_of(&p.a, &bob, "lost");
    let summary_of = |c: &mut Core, now| {
        c.messages_with_delivery(&bob, now)
            .unwrap()
            .into_iter()
            .find(|(m, _)| m.id == row)
            .and_then(|(_, s)| s)
            .unwrap()
    };
    assert_eq!(summary_of(&mut p.a, NOW + 10).rescue_sent_at, None);
    let at = NOW + RESCUE_AFTER_SECS + 1;
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
    let listed = summary_of(&mut p.a, at);
    assert_eq!(listed.state, MessageStatus::Rescued);
    assert_eq!(listed.rescue_sent_at, Some(at));
    assert_eq!(
        p.a.deliveries_of(&[row], at).unwrap(),
        vec![(row, Some(listed))]
    );
    let detail = p.a.message_delivery(row, at).unwrap().unwrap();
    assert_eq!(detail.summary.rescue_sent_at, Some(at));
}

/// A rescued message has its own count and page: neither "on the network"
/// nor any other state lists it.
#[test]
fn rescued_messages_are_counted_and_paged_apart() {
    let mut p = rescue_pair();
    let bob = p.b.fingerprint();
    deposited_text(&mut p, "lost", NOW);
    let at = NOW + RESCUE_AFTER_SECS + 1;
    assert_eq!(p.a.send_rescues(at, &mut p.rng).unwrap(), 1);
    // Sent after the rescue copy left: only on the network.
    deposited_text(&mut p, "late", at + 10);
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Rescued);
    assert_eq!(status_of(&p.a, &bob, "late"), MessageStatus::OnNetwork);
    // [pending, on_network, received, not_delivered, rescued]: the pair's
    // first exchange is the received one.
    assert_eq!(p.a.delivery_counts(&bob, at + 10).unwrap(), [0, 1, 1, 0, 1]);
    let rescued =
        p.a.delivery_page(&bob, MessageStatus::Rescued, 10, 0, at)
            .unwrap();
    assert_eq!(
        rescued
            .iter()
            .map(|(m, _)| m.body.as_str())
            .collect::<Vec<_>>(),
        ["lost"]
    );
    let on_network =
        p.a.delivery_page(&bob, MessageStatus::OnNetwork, 10, 0, at)
            .unwrap();
    assert_eq!(
        on_network
            .iter()
            .map(|(m, _)| m.body.as_str())
            .collect::<Vec<_>>(),
        ["late"]
    );
}

/// "Awaiting acceptance" (spec §10): an invitation sent or unanswered,
/// and nothing received from the contact, neither a message (which marks
/// the invitation accepted) nor a receipt.
#[test]
fn awaiting_acceptance_follows_the_invitation() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    assert!(!a.awaiting_acceptance(&bob, NOW).unwrap());
    invite_one(&mut a, bob, NOW, &mut rng);
    assert!(a.awaiting_acceptance(&bob, NOW + 1).unwrap());
    // Unanswered still waits.
    let late = NOW + DEFAULT_TTL_SECS;
    assert_eq!(
        a.invite_state(&bob, late).unwrap(),
        InviteState::Unanswered { at: NOW }
    );
    assert!(a.awaiting_acceptance(&bob, late).unwrap());
    // A receipt from the contact: it has me.
    a.store
        .conn()
        .execute("UPDATE contacts SET ever_acked = 1", [])
        .unwrap();
    assert!(!a.awaiting_acceptance(&bob, NOW + 1).unwrap());
    a.store
        .conn()
        .execute("UPDATE contacts SET ever_acked = 0", [])
        .unwrap();
    // A message from the contact accepts the invitation.
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let hello = b.send_text(&alice, "hello", NOW + 2, &mut rng).unwrap();
    a.receive(&hello[0].encode(), "t", NOW + 3, &mut rng)
        .unwrap();
    assert!(matches!(
        a.invite_state(&bob, NOW + 4).unwrap(),
        InviteState::Accepted { .. }
    ));
    assert!(!a.awaiting_acceptance(&bob, NOW + 4).unwrap());
}

/// Adding directly a sender whose request came through a rescue copy
/// (ruling R14): as when the request is accepted, my current card goes to
/// it in new sessions, so that it learns my new device. The invitation
/// keeps no state: the user's own invitation still goes, without
/// `TooSoon`.
#[test]
fn adding_a_rescued_sender_directly_sends_my_card() {
    let mut w = rescue_world();
    let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
    let b_old = w.b.device.public();
    let mut b_new = rescued_request(&mut w, &["lost"]);
    let b_new_device = b_new.device.public();
    let at = RESCUED_AT + 20;
    let card = w.a.contact_card("Alice").unwrap();
    assert_eq!(
        b_new.add_contact(&card, None, at, &mut w.rng).unwrap(),
        alice
    );
    assert_eq!(
        conversation(&b_new, &alice),
        vec![(Direction::In, MessageStatus::Received, NOW, "lost".into())]
    );
    assert_eq!(b_new.invite_state(&alice, at).unwrap(), InviteState::None);
    let queued = queued_contents(&mut b_new, at);
    assert!(!queued.is_empty());
    for bytes in &queued {
        w.a.receive(bytes, "t", at + 10, &mut w.rng).unwrap();
    }
    // At Alice's: Bob's card now lists the restored device only.
    let card = load_card(&w.a.store.get_contact(bob).unwrap().unwrap().card).unwrap();
    assert!(requests::lists(&card, &b_new_device));
    assert!(!requests::lists(&card, &b_old));
    // The user's own invitation is not refused as too soon.
    assert_eq!(b_new.invite(&alice, at + 30, &mut w.rng).unwrap().len(), 3);
}

/// Minor 1: the outcomes that may move the root, which the receive path
/// reloads after and a replay asserts it never returns.
#[test]
fn moves_root_names_device_admin_syncs_and_removal() {
    use super::receive::moves_root;
    for kind in [SyncKind::Devices, SyncKind::Admin] {
        assert!(moves_root(&ReceiveOutcome::Synced {
            kind,
            contact: None
        }));
    }
    assert!(moves_root(&ReceiveOutcome::Removed));
    assert!(!moves_root(&ReceiveOutcome::Synced {
        kind: SyncKind::Sent,
        contact: None
    }));
    assert!(!moves_root(&ReceiveOutcome::Expired));
}

// --- R55: the invitation outcome recorded at add.

/// A contact I added myself, whose invitation never went: `NotSent`; the
/// invitation sent: `Sent`. Something from the contact makes it moot.
#[test]
fn invite_outcome_of_a_contact_i_added() {
    let (_da, mut a) = party("a", 1);
    let (_db, b) = party("b", 2);
    let mut rng = StdRng::seed_from_u64(5);
    let bob = b.fingerprint();
    a.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
        .unwrap();
    assert_eq!(a.invite_outcome(&bob).unwrap(), InviteOutcome::NotSent);
    let sent = a.invite(&bob, NOW, &mut rng).unwrap();
    assert!(!sent.is_empty());
    assert_eq!(a.invite_outcome(&bob).unwrap(), InviteOutcome::Sent);
    // Another one, never invited, then a message from it: moot.
    let (_dc, mut c) = party("c", 3);
    let carol = c.fingerprint();
    a.add_contact(&c.contact_card("Carol").unwrap(), None, NOW, &mut rng)
        .unwrap();
    c.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    let hi = c.send_text(&a.fingerprint(), "hi", NOW, &mut rng).unwrap();
    a.receive(&hi[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(a.invite_outcome(&carol).unwrap(), InviteOutcome::NoneNeeded);
}

/// A contact whose invitation I accepted, or who invited me before I added
/// them, never needed mine; nor did an established contact (no record).
#[test]
fn invite_outcome_none_needed_after_their_invitation() {
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    let alice = a.fingerprint();
    b.accept_request(&alice, None, NOW, &mut rng).unwrap();
    assert_eq!(b.invite_outcome(&alice).unwrap(), InviteOutcome::NoneNeeded);
    // Added from the card while their request waits: resolved, none needed.
    let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
    b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
        .unwrap();
    assert_eq!(b.invite_outcome(&alice).unwrap(), InviteOutcome::NoneNeeded);
    // An established pair: no record at all.
    let p = pair();
    p.a.store
        .delete_meta(&requests::invite_outcome_key(p.b.fingerprint()))
        .unwrap();
    assert_eq!(
        p.a.invite_outcome(&p.b.fingerprint()).unwrap(),
        InviteOutcome::NoneNeeded
    );
}

// --- Security review M4: the root seed sealed behind the user's presence.

const PROTECT: [u8; 32] = [0x42; 32];

#[test]
fn protected_root_is_sealed_and_locked_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(5);
    let path = dir.path().join("db");
    let (mut a, _) = Core::create(&path, &[3; 32], "a", NOW, &mut rng).unwrap();
    assert_eq!(a.root_state().unwrap(), RootState::Unprotected);
    let seed = a.root.as_ref().unwrap().to_seed();
    a.protect_root(&PROTECT).unwrap();
    assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
    assert!(a.store.get_meta::<[u8; 32]>(META_ROOT).unwrap().is_none());
    assert_eq!(db_rows_containing(&a, &*seed), 0);
    a.enable_backup(NOW, &mut rng).unwrap();
    let cert = own_cert(&a).unwrap();
    drop(a);
    let mut a = Core::open(&path, &[3; 32], NOW).unwrap();
    assert_eq!(a.root_state().unwrap(), RootState::Locked);
    assert!(a.holds_root());
    assert!(a.backup_status().unwrap().is_admin);
    // Automatic paths skip; the ones the user starts say `RootLocked`.
    assert_eq!(a.backup_due(NOW).unwrap(), None);
    assert!(a.watched_rescue_mailboxes(NOW).is_empty());
    assert!(matches!(
        a.erase_backup(NOW, &mut rng),
        Err(CoreError::RootLocked)
    ));
    assert_eq!(a.leave(NOW, &mut rng), Err(CoreError::IsAdmin));
    // My certificate is public: still handed out.
    assert_eq!(own_cert(&a), Some(cert));
    // A wrong key is refused, mine unlocks.
    assert_eq!(
        a.unlock_root(&[1; 32], NOW, &mut rng),
        Err(CoreError::Crypto)
    );
    a.unlock_root(&PROTECT, NOW, &mut rng).unwrap();
    assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
    assert!(!a.watched_rescue_mailboxes(NOW).is_empty());
    assert!(a.backup_due(NOW).unwrap().is_some());
    a.lock_root().unwrap();
    assert_eq!(a.root_state().unwrap(), RootState::Locked);
    assert_eq!(a.backup_due(NOW).unwrap(), None);
}

/// A locked admin goes through a whole tick (receive, rescue copies,
/// announcements, backup) without an error and never watches its rescue
/// mailbox.
#[test]
fn locked_admin_runs_a_tick_without_errors() {
    let mut p = pair();
    p.a.protect_root(&PROTECT).unwrap();
    p.a.lock_root().unwrap();
    let bob = p.b.fingerprint();
    let alice = p.a.fingerprint();
    for packet in p.b.send_text(&alice, "hi", NOW + 10, &mut p.rng).unwrap() {
        p.a.receive(&packet.encode(), "t", NOW + 10, &mut p.rng)
            .unwrap();
    }
    p.a.send_text(&bob, "back", NOW + 20, &mut p.rng).unwrap();
    let later = NOW + 3 * 86_400;
    p.a.send_rescues(later, &mut p.rng).unwrap();
    p.a.announce_rescue_keys(later, &mut p.rng).unwrap();
    assert_eq!(p.a.backup_due(later).unwrap(), None);
    p.a.send_restore_invites(later, &mut p.rng).unwrap();
    assert!(p.a.watched_rescue_mailboxes(later).is_empty());
    assert_eq!(p.a.root_state().unwrap(), RootState::Locked);
}

/// A seed handed over by an admin transfer to a protected device is sealed
/// at once, never in clear, and usable once unlocked.
#[test]
fn transferred_root_is_sealed_on_a_protected_device() {
    let (_d, mut a, mut t, mut rng) = linked();
    t.protect_root(&[9; 32]).unwrap();
    assert_eq!(t.root_state().unwrap(), RootState::None);
    let t_id = this_device(&t);
    a.transfer_admin(t_id, NOW, &mut rng).unwrap();
    pump(&mut a, &mut t, NOW, &mut rng);
    pump(&mut t, &mut a, NOW, &mut rng);
    assert!(t.store.get_meta::<[u8; 32]>(META_ROOT).unwrap().is_none());
    assert_eq!(t.root_state().unwrap(), RootState::Locked);
    assert!(t.holds_root());
    t.unlock_root(&[9; 32], NOW, &mut rng).unwrap();
    assert_eq!(t.root_state().unwrap(), RootState::Unlocked);
    assert_eq!(a.root_state().unwrap(), RootState::None);
}

/// `RemoveMe` received while the admin's root is locked is not lost: it is
/// carried out at the next unlock.
#[test]
fn remove_me_waits_for_the_unlock() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    for p in a.send_text(&b.fingerprint(), "hi", NOW, &mut rng).unwrap() {
        t.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
    }
    a.protect_root(&PROTECT).unwrap();
    a.lock_root().unwrap();
    let packets = t.leave(NOW, &mut rng).unwrap();
    a.receive(&packets[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(a.my_devices().len(), 2);
    a.unlock_root(&PROTECT, NOW, &mut rng).unwrap();
    assert_eq!(a.my_devices().len(), 1);
}

/// The protection key gone (the passcode removed), the phrase seals the
/// root again to a new key; another phrase is refused.
#[test]
fn lost_protection_key_is_replaced_with_the_phrase() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(6);
    let path = dir.path().join("db");
    let (mut a, phrase) = Core::create(&path, &[3; 32], "a", NOW, &mut rng).unwrap();
    a.protect_root(&PROTECT).unwrap();
    a.lock_root().unwrap();
    let wrong = Core::create(&dir.path().join("w"), &[4; 32], "w", NOW, &mut rng)
        .unwrap()
        .1;
    assert_eq!(
        a.reseal_root(wrong.as_str(), &[5; 32], NOW, &mut rng),
        Err(CoreError::InvalidPhrase)
    );
    a.reseal_root(phrase.as_str(), &[5; 32], NOW, &mut rng)
        .unwrap();
    assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
    a.lock_root().unwrap();
    assert_eq!(
        a.unlock_root(&PROTECT, NOW, &mut rng),
        Err(CoreError::Crypto)
    );
    a.unlock_root(&[5; 32], NOW, &mut rng).unwrap();
}

/// A read that finds my last write missing from some nodes makes the backup
/// due again, after the keyed delay; never while it is off.
#[test]
fn missing_copies_make_the_backup_due_again() {
    let mut w = backup_world();
    w.a.backup_copies_missing(NOW).unwrap();
    assert_eq!(w.a.backup_due(NOW + CHANGE_DUE).unwrap(), None);
    w.a.enable_backup(NOW, &mut w.rng).unwrap();
    write_backup(&mut w.a, NOW, &mut w.rng);
    let at = NOW + 10;
    assert_eq!(w.a.backup_due(at + CHANGE_DUE).unwrap(), None);
    w.a.backup_copies_missing(at).unwrap();
    assert!(w.a.backup_due(at + CHANGE_DUE).unwrap().is_some());
}

#[test]
fn media_sent_is_received_with_its_kind() {
    let (_d, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let first = b.send_text(&alice, "q", NOW, &mut rng).unwrap();
    deliver_each(&first, &mut [&mut a, &mut t], &mut rng);
    let sticker = MediaRef {
        kind: 2,
        ..hello_gif()
    };
    let sent = a
        .send_media(&bob, sticker.clone(), None, None, NOW, 0, &mut rng)
        .unwrap();
    assert_eq!(sent.len(), 2, "one for Bob, one copy for the tablet");
    let r = deliver(&mut b, &sent[0], &mut rng);
    assert!(
        matches!(&r, ReceiveOutcome::Message { text, .. } if text == "Sticker"),
        "{r:?}"
    );
    let got = last_row(&b, &alice);
    assert_eq!(got.media.as_ref().map(|m| m.kind), Some(2));
    assert_eq!(got.media, Some(sticker.clone()));
    t.receive(&sent[1].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(last_row(&t, &bob).media, Some(sticker));
    // The pending row keeps the reference, so it can name the kind.
    let pending = a.pending_packets(NOW + 1).unwrap();
    let row = pending.messages.iter().find(|m| m.contact == bob).unwrap();
    assert_eq!(row.media.as_ref().map(|m| m.preview()), Some("Sticker"));
}

// --- Media, task 3: clip sound, warning version, counters per provider.

#[test]
fn clip_sound_defaults_off_and_syncs() {
    let (_d, mut a, mut t, mut rng) = linked();
    assert!(!a.media_settings().unwrap().clip_sound);
    a.set_media_auto_load(true, NOW + 10, &mut rng).unwrap();
    a.set_media_clip_sound(true, NOW + 11, &mut rng).unwrap();
    assert!(a.media_settings().unwrap().clip_sound);
    deliver_all_at(&mut a, &mut t, NOW + 30, &mut rng);
    let s = t.media_settings().unwrap();
    assert!(s.clip_sound, "applied on the other device");
    assert!(s.auto_load, "auto_load unchanged");
    assert_eq!(s, a.media_settings().unwrap());
    // Switching it off keeps auto_load.
    a.set_media_clip_sound(false, NOW + 40, &mut rng).unwrap();
    assert!(!a.media_settings().unwrap().clip_sound);
    assert!(a.media_settings().unwrap().auto_load);
}

#[test]
fn warning_version_1_no_longer_counts() {
    let (_d, mut a) = party("a", 1);
    let mut rng = StdRng::seed_from_u64(7);
    a.enable_media_provider(1, 1, NOW, &mut rng).unwrap();
    assert!(!a.media_allowed(1).unwrap());
    a.enable_media_provider(1, 2, NOW + 1, &mut rng).unwrap();
    assert!(a.media_allowed(1).unwrap());
}

#[test]
fn usage_is_counted_per_provider() {
    let (_d, mut a) = party("a", 1);
    a.record_media_use(1, MediaUse::Search, 10, 0).unwrap();
    a.record_media_use(2, MediaUse::Shown, 20, 0).unwrap();
    a.record_media_use(1, MediaUse::Search, 30, 0).unwrap();
    let rows = a.media_usage(7).unwrap();
    assert_eq!(
        rows,
        [
            MediaUsageDay {
                day: 0,
                provider: 1,
                searches: 2,
                ..Default::default()
            },
            MediaUsageDay {
                day: 0,
                provider: 2,
                shown: 1,
                ..Default::default()
            },
        ]
    );
}

#[test]
fn media_sent_counts_for_its_provider_and_unknown_source_counts_nothing() {
    let mut p = pair();
    let b = p.b.fingerprint();
    p.a.send_media(&b, hello_gif(), None, None, NOW, 0, &mut p.rng)
        .unwrap();
    let unknown = crate::media::MediaRef {
        kind: 20,
        source: crate::media::MediaSource::Unknown {
            tag: 9,
            payload: vec![1],
        },
        width: 1,
        height: 1,
    };
    p.a.send_media(&b, unknown, None, None, NOW + 1, 0, &mut p.rng)
        .unwrap();
    let rows = p.a.media_usage(1).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].provider, rows[0].sent), (1, 1));
}

// --- Post-quantum task 6: versioned bundles of my own devices.

#[test]
fn new_device_signs_its_versioned_bundle() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(78);
    let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let ring = crate::handshake::ring::load_ring(&a.store).unwrap();
    assert_eq!((ring.current().r#gen, ring.current().issued_at), (0, NOW));
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let at = NOW + 5;
    let (mut t, req) =
        Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", at, &mut rng).unwrap();
    // Generation 0 issued at the request, signed by T: its ring's current
    // generation.
    req.bundle.verify().unwrap();
    assert_eq!((req.bundle.r#gen, req.bundle.issued_at), (0, at));
    let ring = crate::handshake::ring::load_ring(&t.store).unwrap();
    assert_eq!(req.bundle, ring.current_bundle(&t.device));
    let out = a.link_device(&req, false, at, &mut rng).unwrap();
    // My card carries T's bundle as T signed it.
    let card = a.contact_card("Alice").unwrap();
    card.verify().unwrap();
    assert_eq!(card.bundle_of(&t.device.public()), Some(&req.bundle));
    assert_eq!(a.linked_bundles, vec![req.bundle.clone()]);
    t.finish_link(&out.bundle, None, at).unwrap();
    assert_eq!(t.linked_bundles, vec![a.own_bundle(&a.store).unwrap()]);
    // Reopened, both read the same.
    let t = Core::open(&dir.path().join("t"), &[2; 32], at).unwrap();
    assert_eq!(t.linked_bundles, vec![a.own_bundle(&a.store).unwrap()]);
}

#[test]
fn listed_device_without_bundle_is_never_left_out_of_my_card() {
    let missing = Err(CoreError::Malformed("device without key bundle"));
    let (dir, mut a, _t, mut rng) = linked();
    // A's record of T's bundle lost: no card that silently drops T.
    a.store
        .put_meta(META_LINKED_BUNDLES, &Vec::<VersionedBundle>::new())
        .unwrap();
    a.reload_own_devices().unwrap();
    assert_eq!(a.contact_card("Alice").map(|_| ()), missing);
    // Nor when linking another device.
    let offer = a.link_offer(NOW, &mut rng).unwrap();
    let (_t2, req) = Core::begin_link(
        &dir.path().join("t2"),
        &[3; 32],
        &offer,
        "t2",
        NOW,
        &mut rng,
    )
    .unwrap();
    assert_eq!(
        a.link_device(&req, false, NOW, &mut rng).map(|_| ()),
        missing
    );
}

#[test]
fn set_display_name_refuses_invisibles() {
    let (_d, mut a) = party("a", 1);
    let refused = Err(CoreError::Malformed("display name"));
    assert_eq!(a.set_display_name("Mom\u{200B}"), refused);
    assert_eq!(a.contact_card("a\nb").map(|_| ()), refused);
    a.set_display_name("Zoé").unwrap();
    assert_eq!(a.display_name().unwrap(), "Zoé");
}

// --- Post-quantum task 7: prekey generation ring, read in every transaction.

mod prekey_ring {
    use super::*;
    use crate::handshake::ring::{KEEP_RETIRED_SECS, ROTATE_AFTER_SECS, load_ring, update_ring};

    /// Rotates the stored ring of `store` once, dated `at` (due or not:
    /// the current generation is dated far enough back).
    fn rotate(store: &mut Store, at: u64, rng: &mut StdRng) {
        let rotated = store
            .immediate_transaction(|tx| {
                update_ring(tx, |r| {
                    let at = at.max(r.current().issued_at + ROTATE_AFTER_SECS);
                    Ok(r.rotate_if_due(at, rng))
                })
            })
            .unwrap();
        assert!(rotated);
    }

    fn is_message(o: &ReceiveOutcome) -> bool {
        matches!(o, ReceiveOutcome::Message { .. })
    }

    /// Alice, and Bob opened twice on the same database (`b`: the app,
    /// `ext`: its notification extension), each knowing the other's card
    /// as it is now.
    fn alice_and_two_bobs() -> (TempDir, TempDir, Core, Core, Core, StdRng) {
        let (da, a) = party("a", 1);
        let (db, mut b) = party("b", 2);
        let ext = Core::open(&db.path().join("db"), &[2; 32], NOW).unwrap();
        let mut rng = StdRng::seed_from_u64(70);
        b.add_contact(&a.contact_card("Alice").unwrap(), Some("a"), NOW, &mut rng)
            .unwrap();
        (da, db, a, b, ext, rng)
    }

    #[test]
    fn new_identity_and_linked_device_publish_their_ring() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(71);
        let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
        let ring = load_ring(&a.store).unwrap();
        assert_eq!((ring.current().r#gen, ring.current().issued_at), (0, NOW));
        assert!(ring.retired().is_empty());
        let card = a.contact_card("Alice").unwrap();
        assert_eq!(
            card.bundle_of(&a.device.public()),
            Some(&ring.current_bundle(&a.device))
        );
        // No other copy of the secrets.
        assert_eq!(a.store.get_meta_raw("prekeys").unwrap(), None);
        assert_eq!(a.store.get_meta_raw("prekeys_gen").unwrap(), None);

        let offer = a.link_offer(NOW, &mut rng).unwrap();
        let at = NOW + 5;
        let (t, req) =
            Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", at, &mut rng).unwrap();
        let ring = load_ring(&t.store).unwrap();
        assert_eq!((ring.current().r#gen, ring.current().issued_at), (0, at));
        assert_eq!(req.bundle, ring.current_bundle(&t.device));
        a.link_device(&req, false, at, &mut rng).unwrap();
        // After a rotation the card carries the new generation.
        rotate(&mut a.store, NOW, &mut rng);
        let card = a.contact_card("Alice").unwrap();
        let mine = card.bundle_of(&a.device.public()).unwrap();
        assert_eq!(mine.r#gen, 1);
        assert_eq!(
            mine,
            &load_ring(&a.store).unwrap().current_bundle(&a.device)
        );
    }

    #[test]
    fn respond_with_retired_generation() {
        let (_da, _db, mut a, mut b, _ext, mut rng) = alice_and_two_bobs();
        // Alice holds Bob's generation 0; Bob rotates twice since.
        a.add_contact(&b.contact_card("Bob").unwrap(), Some("b"), NOW, &mut rng)
            .unwrap();
        rotate(&mut b.store, NOW, &mut rng);
        rotate(&mut b.store, NOW, &mut rng);
        let p = a.send_text(&b.fingerprint(), "hi", NOW, &mut rng).unwrap();
        let out = b.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap();
        assert!(is_message(&out), "{out:?}");
        // The session does not depend on the generation any more.
        let ring = load_ring(&b.store).unwrap();
        assert_eq!(ring.retired().len(), 2);
        let q = b.send_text(&a.fingerprint(), "yo", NOW, &mut rng).unwrap();
        assert!(is_message(
            &a.receive(&q[0].encode(), "t", NOW, &mut rng).unwrap()
        ));
    }

    /// Review Focus 1: the app rotates, the extension (opened before)
    /// opens a first packet sealed to the new generation.
    #[test]
    fn extension_sees_generation_created_by_app() {
        let (_da, _db, mut a, mut b, mut ext, mut rng) = alice_and_two_bobs();
        rotate(&mut b.store, NOW, &mut rng);
        let card = b.contact_card("Bob").unwrap();
        assert_eq!(card.bundle_of(&b.device.public()).unwrap().r#gen, 1);
        // The new generation is dated at the rotation: Alice takes it in
        // from then on (a bundle dated ahead is set aside, spec §5.3).
        let at = NOW + ROTATE_AFTER_SECS;
        a.add_contact(&card, Some("b"), at, &mut rng).unwrap();
        let p = a.send_text(&b.fingerprint(), "hi", at, &mut rng).unwrap();
        let out = ext.receive(&p[0].encode(), "t", at, &mut rng).unwrap();
        assert!(is_message(&out), "{out:?}");
        // The app reads the session the extension wrote.
        let q = b.send_text(&a.fingerprint(), "yo", at, &mut rng).unwrap();
        assert!(is_message(
            &a.receive(&q[0].encode(), "t", at, &mut rng).unwrap()
        ));
    }

    #[test]
    fn concurrent_writer_not_lost() {
        let (db, b) = party("b", 2);
        drop(b);
        let path = db.path().join("db");
        let writers: Vec<_> = (0..2u64)
            .map(|w| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut store = Store::open(&path, &[2; 32]).unwrap();
                    let mut rng = StdRng::seed_from_u64(100 + w);
                    for _ in 0..8 {
                        store
                            .immediate_transaction(|tx| {
                                update_ring(tx, |r| {
                                    let at = r.current().issued_at + ROTATE_AFTER_SECS;
                                    // Leaves the other writer time to try.
                                    std::thread::sleep(std::time::Duration::from_millis(3));
                                    Ok(r.rotate_if_due(at, &mut rng))
                                })
                            })
                            .unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let store = Store::open(&path, &[2; 32]).unwrap();
        // Sixteen rotations, none lost: one generation each.
        assert_eq!(load_ring(&store).unwrap().current().r#gen, 16);
    }

    #[test]
    fn destroyed_generation_gone_for_both_processes() {
        let (_da, _db, mut a, mut b, mut ext, mut rng) = alice_and_two_bobs();
        // Alice holds Bob's generation 0.
        a.add_contact(&b.contact_card("Bob").unwrap(), Some("b"), NOW, &mut rng)
            .unwrap();
        let gen0 = {
            let ring = load_ring(&ext.store).unwrap();
            let s = &ring.current().secrets;
            (s.spk_id(), s.pq_id())
        };
        rotate(&mut b.store, NOW, &mut rng);
        let destroyed = b
            .store
            .immediate_transaction(|tx| {
                update_ring(tx, |r| {
                    Ok(r.expire(NOW + ROTATE_AFTER_SECS + KEEP_RETIRED_SECS))
                })
            })
            .unwrap();
        assert_eq!(destroyed, 1);
        b.store.checkpoint_truncate().unwrap();
        for c in [&b, &ext] {
            assert!(load_ring(&c.store).unwrap().find(gen0.0, gen0.1).is_none());
        }
        // Sealed to generation 0's ML-KEM key, gone: the outer seal no
        // longer opens in either process.
        let p = a.send_text(&b.fingerprint(), "hi", NOW, &mut rng).unwrap();
        let bytes = p[0].encode();
        assert_eq!(
            reason(ext.receive(&bytes, "t", NOW, &mut rng).unwrap()),
            R_UNDECRYPTABLE
        );
        assert_eq!(
            reason(b.receive(&bytes, "t", NOW, &mut rng).unwrap()),
            R_UNDECRYPTABLE
        );
    }
}

/// Held first packets keep their responder state, never key packets (spec
/// §5.5); held copies from a revoked device (spec B7).
mod held_first {
    use super::*;
    use crate::handshake::ring::{KEEP_RETIRED_SECS, MAX_RETIRED, load_ring, update_ring};
    use crate::store::ContactClock;

    const DAY: u64 = 86_400;

    /// The foreground maintenance of `c`'s ring at `at`: a rotation when
    /// due, then the destruction of what is past its keep.
    fn maintain(c: &mut Core, at: u64, rng: &mut StdRng) -> u32 {
        c.store
            .immediate_transaction(|tx| {
                update_ring(tx, |r| {
                    r.rotate_if_due(at, rng);
                    Ok(r.expire(at))
                })
            })
            .unwrap()
    }

    fn held_states(c: &Core) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut stmt = c
            .store
            .conn()
            .prepare("SELECT state, bytes FROM pending_initials ORDER BY rowid")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn contains(blob: &[u8], part: &[u8]) -> bool {
        blob.windows(part.len()).any(|w| w == part)
    }

    #[test]
    fn held_request_opens_after_generation_destroyed() {
        let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
        let (alice, bob) = (a.fingerprint(), b.fingerprint());
        // Alice holds Bob's generation 0.
        let gen0 = {
            let ring = load_ring(&b.store).unwrap();
            (
                ring.current().secrets.spk_id(),
                ring.current().secrets.pq_id(),
            )
        };
        for week in 1..=4 {
            maintain(&mut b, NOW + week * 7 * DAY, &mut rng);
        }
        // J0: the request arrives, sealed to generation 0 (retired at J7).
        let j0 = NOW + 30 * DAY;
        let invite = invite_one(&mut a, bob, j0, &mut rng);
        let text = a.send_text(&bob, "tard", j0, &mut rng).unwrap();
        request_outcome(invite.deliver(&mut b, j0, &mut rng));
        assert_eq!(
            reason(b.receive(&text[0].encode(), "t", j0, &mut rng).unwrap()),
            R_PENDING_REQUEST
        );
        // Rotations go on; generation 0 is destroyed 30 days after its
        // retirement, the request still pending.
        maintain(&mut b, NOW + 35 * DAY, &mut rng);
        assert_eq!(maintain(&mut b, NOW + 37 * DAY, &mut rng), 1);
        maintain(&mut b, NOW + 42 * DAY, &mut rng);
        maintain(&mut b, NOW + 49 * DAY, &mut rng);
        assert!(load_ring(&b.store).unwrap().find(gen0.0, gen0.1).is_none());
        // J29: accepted, the held packets open.
        let accepted = b
            .accept_request(&alice, None, j0 + 29 * DAY, &mut rng)
            .unwrap();
        assert_eq!(replayed_texts(&accepted.replayed), ["tard"]);
        assert_eq!(count_table(&b, "pending_initials"), 0);
        let q = b.send_text(&alice, "vu", j0 + 29 * DAY, &mut rng).unwrap();
        assert!(matches!(
            a.receive(&q[0].encode(), "t", j0 + 29 * DAY, &mut rng)
                .unwrap(),
            ReceiveOutcome::Message { .. }
        ));
    }

    #[test]
    fn held_state_contains_no_prekey() {
        let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
        let bob = b.fingerprint();
        let (spk, stored) = {
            let ring = load_ring(&b.store).unwrap();
            let secrets = &ring.current().secrets;
            (
                secrets.spk().to_bytes(),
                postcard::to_allocvec(secrets).unwrap(),
            )
        };
        let invite = invite_one(&mut a, bob, NOW, &mut rng);
        let text = a.send_text(&bob, "un", NOW, &mut rng).unwrap();
        request_outcome(invite.deliver(&mut b, NOW, &mut rng));
        b.receive(&text[0].encode(), "t", NOW, &mut rng).unwrap();
        let rows = held_states(&b);
        assert_eq!(rows.len(), 2);
        for (state, bytes) in &rows {
            assert!(!state.is_empty());
            for blob in [state, bytes] {
                assert!(!contains(blob, &spk));
                for part in stored.as_chunks::<32>().0 {
                    assert!(!contains(blob, part));
                }
            }
        }
    }

    #[test]
    fn refused_request_erases_held_state() {
        let (_da, a, _db, mut b, mut rng) = bob_with_request(NOW);
        let alice = a.fingerprint();
        assert_eq!(held_states(&b).len(), 3);
        b.refuse_request(&alice, NOW + 10, &mut rng).unwrap();
        assert_eq!(count_table(&b, "pending_initials"), 0);
        // Expired: the same.
        let (_da, _a, _db, mut b, _rng) = bob_with_request(NOW);
        assert_eq!(held_states(&b).len(), 3);
        b.mark_polled(NOW + requests::REQUEST_RETENTION_SECS + 1)
            .unwrap();
        assert!(b.requests().unwrap().is_empty());
        assert_eq!(count_table(&b, "pending_initials"), 0);
    }

    #[test]
    fn initial_without_sig_refused() {
        let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
        let bob = b.fingerprint();
        let mut p = a.send_text(&bob, "x", NOW, &mut rng).unwrap().remove(0);
        let Wire::Initial {
            ek,
            kem_ct,
            sealed_init,
            msg,
        } = parse_wire(&p.payload).unwrap()
        else {
            panic!("Initial expected");
        };
        let ring = crate::handshake::ring::load_ring(&b.store).unwrap();
        let init =
            crate::envelope::open_initial(&b.device, ring.kem_keys(), &ek, &kem_ct, &sealed_init)
                .unwrap();
        // The same Initial without its trailing `sig`, sealed again.
        let bytes = init.encode().unwrap();
        let pq_ek = own_bundle(&b.store, &b.device).unwrap().bundle.pq_ek;
        let (ek, kem_ct, sealed_init) = crate::envelope::seal_initial_bytes(
            &bytes[..bytes.len() - 32],
            &b.device.public().dh,
            &pq_ek,
            &mut rng,
        )
        .unwrap();
        p.payload = postcard::to_allocvec(&Wire::Initial {
            ek,
            kem_ct,
            sealed_init,
            msg,
        })
        .unwrap();
        let got = b.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
        assert_eq!(reason(got), R_UNDECRYPTABLE);
        assert_eq!(count_table(&b, "pending_initials"), 0);
        assert!(b.requests().unwrap().is_empty());
    }

    /// Review Focus 3: a request a week for ten weeks never keeps more
    /// than `MAX_RETIRED` generations, none past `KEEP_RETIRED_SECS`.
    #[test]
    fn request_flood_does_not_keep_keys() {
        let (_db, mut b) = party("b", 2);
        let bob = b.fingerprint();
        let mut rng = StdRng::seed_from_u64(90);
        let mut senders = Vec::new();
        for week in 0..10u8 {
            let at = NOW + u64::from(week) * 7 * DAY;
            maintain(&mut b, at, &mut rng);
            let (d, mut s) = party("s", 40 + week);
            s.contact_card("S").unwrap();
            s.add_contact(&b.contact_card("Bob").unwrap(), None, at, &mut rng)
                .unwrap();
            let p = invite_one(&mut s, bob, at, &mut rng);
            request_outcome(p.deliver(&mut b, at, &mut rng));
            let ring = load_ring(&b.store).unwrap();
            assert!(ring.retired().len() <= MAX_RETIRED);
            assert!(
                ring.retired()
                    .iter()
                    .all(|(_, retired_at)| at - retired_at <= KEEP_RETIRED_SECS)
            );
            senders.push((d, s));
        }
        assert_eq!(load_ring(&b.store).unwrap().current().r#gen, 9);
        // The oldest request still pending opens, whatever its generation.
        let last = NOW + 9 * 7 * DAY;
        let (_, oldest) = &senders[5];
        let accepted = b
            .accept_request(&oldest.fingerprint(), None, last, &mut rng)
            .unwrap();
        assert!(
            accepted
                .replayed
                .iter()
                .all(|o| !matches!(o, ReceiveOutcome::Quarantined { .. })),
            "{:?}",
            accepted.replayed
        );
        assert!(b.store.get_contact(oldest.fingerprint()).unwrap().is_some());
        assert_eq!(b.store.all_sessions().unwrap().len(), 1);
    }

    /// A card of `c` older than its current one that also lists `extra`.
    fn older_card_with(c: &Core, extra: &DeviceKeys, rng: &mut StdRng) -> ContactCard {
        let root = c.root.as_ref().unwrap();
        let current = c.current_card().unwrap();
        let mut certs = current.devices.certs.clone();
        certs.push(DeviceCertificate::issue(root, extra, "old", NOW).unwrap());
        let list = DeviceList::sign(root, current.devices.version - 1, certs).unwrap();
        let mut bundles = current.bundles.clone();
        let b = PrekeySecrets::generate(rng, 0).bundle(extra, false);
        bundles.push(VersionedBundle::sign(extra, b, 0, NOW));
        ContactCard::sign(
            root,
            &current.display_name,
            list,
            bundles,
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .map(stamped)
        .unwrap()
    }

    fn on_rescue_with(
        to: &mut Core,
        sender: DevicePublic,
        card: ContactCard,
        message: u8,
        now: u64,
        rng: &mut StdRng,
    ) -> rescue::RescueOutcome {
        let Core { store, device, .. } = to;
        store
            .transaction(|tx| {
                rescue::on_rescue(
                    tx,
                    device,
                    sender,
                    card,
                    vec![rescued_text(message)],
                    NOW,
                    now,
                    rng,
                )
            })
            .unwrap()
    }

    /// `to` holds two rescued messages of `from`, both with an older card
    /// of `from` (the request keeps it): "m1" sealed by a device of that
    /// card revoked since, "m2" by `from`'s own device.
    fn revoked_then_genuine(to: &mut Core, from: &Core, now: u64, rng: &mut StdRng) {
        let revoked = DeviceKeys::generate(rng);
        let old = older_card_with(from, &revoked, rng);
        assert_eq!(
            on_rescue_with(to, revoked.public(), old.clone(), 1, now, rng),
            rescue::RescueOutcome::Held(1)
        );
        assert_eq!(
            on_rescue_with(to, from.device.public(), old, 2, now, rng),
            rescue::RescueOutcome::Held(1)
        );
        assert_eq!(request_of(to, from.fingerprint()).unwrap().held, 2);
    }

    fn only_genuine_recorded(c: &Core, from: Fingerprint) {
        assert!(has_message(c, &from, "m2"));
        assert!(!has_message(c, &from, "m1"));
        assert_eq!(count_table(c, "rescue_held"), 0);
    }

    /// F8: what a device absent from the contact's final card sealed is
    /// never recorded, whatever adds the contact.
    #[test]
    fn revoked_device_rescue_copy_not_recorded() {
        let mut rng = StdRng::seed_from_u64(93);
        let (_da, alice) = party("a", 31);
        let fp = alice.fingerprint();
        let card = alice.current_card().unwrap();
        // add_contact
        let (_d1, mut b) = party("b", 32);
        revoked_then_genuine(&mut b, &alice, NOW + 10, &mut rng);
        b.add_contact(&card, Some("alice"), NOW + 20, &mut rng)
            .unwrap();
        only_genuine_recorded(&b, fp);
        // accept_request: the request takes Alice's current card first.
        let (_d2, mut b) = party("b", 33);
        revoked_then_genuine(&mut b, &alice, NOW + 10, &mut rng);
        assert_eq!(
            on_rescue_with(
                &mut b,
                alice.device.public(),
                card.clone(),
                3,
                NOW + 15,
                &mut rng
            ),
            rescue::RescueOutcome::Held(1)
        );
        b.accept_request(&fp, None, NOW + 20, &mut rng).unwrap();
        assert!(has_message(&b, &fp, "m3"));
        only_genuine_recorded(&b, fp);
        // Upsert from one of my devices
        let (_d3, mut b) = party("b", 34);
        revoked_then_genuine(&mut b, &alice, NOW + 10, &mut rng);
        let clock = ContactClock {
            at: NOW + 20,
            removed: false,
            writer: DeviceId([9; 16]),
        };
        let Core { store, device, .. } = &mut b;
        store
            .transaction(|tx| {
                contacts::upsert_in(tx, device, &card, "", false, &clock, NOW + 20, &mut rng)
            })
            .unwrap();
        only_genuine_recorded(&b, fp);
        // apply_backup
        let mut w = backup_world();
        let bob = w.bob.fingerprint();
        w.a.enable_backup(NOW, &mut w.rng).unwrap();
        let written = write_backup(&mut w.a, NOW, &mut w.rng);
        let at = NOW + 100;
        let mut r = w.recover_alice("r", at);
        revoked_then_genuine(&mut r, &w.bob, at, &mut w.rng);
        r.finish_restore(
            RestoreLookup::Found(vec![candidate(&written)]),
            at + 2,
            &mut w.rng,
        )
        .unwrap();
        assert!(r.store.get_contact(bob).unwrap().is_some());
        only_genuine_recorded(&r, bob);
    }

    /// Alice, with a tablet linked then removed (its card before the
    /// removal kept), and Bob, who does not know her: Alice and the tablet
    /// both hold his card and his rescue certificate.
    struct Revoked {
        _dir: TempDir,
        a: Core,
        t: Core,
        b: Core,
        old: ContactCard,
        rng: StdRng,
    }

    fn revoked_tablet() -> Revoked {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(94);
        let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
        let (b, _) = Core::create(&dir.path().join("b"), &[4; 32], "b", NOW, &mut rng).unwrap();
        let offer = a.link_offer(NOW, &mut rng).unwrap();
        let (mut t, req) =
            Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
        let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
        t.finish_link(&out.bundle, None, NOW).unwrap();
        let bob_card = b.contact_card("Bob").unwrap();
        let cert = own_cert(&b).unwrap();
        for c in [&mut a, &mut t] {
            c.add_contact(&bob_card, Some("bob"), NOW, &mut rng)
                .unwrap();
            c.store
                .put_contact_rescue(b.fingerprint(), &cert, NOW)
                .unwrap();
        }
        let old = a.current_card().unwrap();
        assert_eq!(old.devices.certs.len(), 2);
        a.remove_device(t.device.public().id(), NOW + 5, &mut rng)
            .unwrap();
        assert_eq!(a.current_card().unwrap().devices.certs.len(), 1);
        Revoked {
            _dir: dir,
            a,
            t,
            b,
            old,
            rng,
        }
    }

    fn rescue_copy(
        from: &mut Core,
        to: Fingerprint,
        card: ContactCard,
        n: u8,
        rng: &mut StdRng,
    ) -> RescueCopy {
        seal_copy(from, to, &card, vec![rescued_text(n)], n, rng)
    }

    /// Review fix: a revoked device that filled a request with the old card
    /// (rescued messages, held first packets) loses its rows as soon as the
    /// newer card comes: the genuine content gets the slots and its ids.
    #[test]
    fn superseding_card_drops_rows_of_unlisted_devices() {
        let mut rng = StdRng::seed_from_u64(95);
        let (_da, alice) = party("a", 31);
        let (_db, mut b) = party("b", 32);
        let fp = alice.fingerprint();
        let revoked = DeviceKeys::generate(&mut rng);
        let old = older_card_with(&alice, &revoked, &mut rng);
        let rescue = |b: &mut Core,
                      sender: DevicePublic,
                      card: ContactCard,
                      ids: &[u8],
                      rng: &mut StdRng| {
            let Core { store, device, .. } = b;
            store
                .transaction(|tx| {
                    rescue::on_rescue(
                        tx,
                        device,
                        sender,
                        card,
                        ids.iter().map(|n| rescued_text(*n)).collect(),
                        NOW,
                        NOW + 10,
                        rng,
                    )
                })
                .unwrap()
        };
        // The revoked device fills the request, claiming id 5 too.
        assert_eq!(
            rescue(&mut b, revoked.public(), old, &[1, 2, 3, 5], &mut rng),
            rescue::RescueOutcome::Held(4)
        );
        let card = alice.current_card().unwrap();
        assert_eq!(
            rescue(&mut b, alice.device.public(), card, &[5, 6, 7, 8], &mut rng),
            rescue::RescueOutcome::Held(4)
        );
        b.accept_request(&fp, None, NOW + 20, &mut rng).unwrap();
        for n in [5, 6, 7, 8] {
            assert!(has_message(&b, &fp, &format!("m{n}")), "m{n}");
        }
        for n in [1, 2, 3] {
            assert!(!has_message(&b, &fp, &format!("m{n}")), "m{n}");
        }
    }

    #[test]
    fn superseding_invite_drops_held_packets_of_unlisted_devices() {
        let mut w = revoked_tablet();
        let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
        let intro = own_intro_mailbox(&w.b, day_of(NOW)).unwrap();
        let to_bob = |pkts: Vec<Packet>| pkts.into_iter().find(|p| p.mailbox == intro).unwrap();
        // Before any request: the tablet's invite with the old card, then
        // three texts, fill the request.
        let old = w.old.clone();
        let invite = sealed_invite(&mut w.t, bob, old, 7, &mut w.rng);
        request_outcome(invite.deliver(&mut w.b, NOW, &mut w.rng));
        for text in ["t1", "t2", "t3"] {
            let p = to_bob(w.t.send_text(&bob, text, NOW, &mut w.rng).unwrap());
            assert_eq!(
                reason(w.b.receive(&p.encode(), "t", NOW, &mut w.rng).unwrap()),
                R_PENDING_REQUEST
            );
        }
        assert_eq!(
            requests::count_pending_for_fp(&w.b.store, alice).unwrap(),
            4
        );
        // Alice's invite with the newer card, then her text.
        let genuine = invite_in(&w.a.invite(&bob, NOW + 10, &mut w.rng).unwrap(), intro);
        request_outcome(genuine.deliver(&mut w.b, NOW + 10, &mut w.rng));
        let text = to_bob(w.a.send_text(&bob, "a1", NOW + 10, &mut w.rng).unwrap());
        assert_eq!(
            reason(
                w.b.receive(&text.encode(), "t", NOW + 10, &mut w.rng)
                    .unwrap()
            ),
            R_PENDING_REQUEST
        );
        let sealers: Vec<DeviceId> = requests::list_pending_by_fp(&w.b.store, alice)
            .unwrap()
            .iter()
            .map(|p| p.sealer)
            .collect();
        assert_eq!(sealers, vec![w.a.device.public().id(); 2]);
        let accepted =
            w.b.accept_request(&alice, None, NOW + 20, &mut w.rng)
                .unwrap();
        assert_eq!(replayed_texts(&accepted.replayed), ["a1"]);
    }

    /// F36: once a request exists, a copy with an older card from a device
    /// the stored card does not list is quarantined, nothing written.
    #[test]
    fn old_card_rescue_copy_quarantined_when_request_exists() {
        let mut w = revoked_tablet();
        let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
        let card = w.a.current_card().unwrap();
        let genuine = rescue_copy(&mut w.a, bob, card, 1, &mut w.rng);
        let got = genuine.receive_by(&mut w.b, NOW + 10, &mut w.rng).unwrap();
        assert!(
            matches!(got, ReceiveOutcome::ContactRequest { .. }),
            "{got:?}"
        );
        let row = requests::get_request(&w.b.store, alice).unwrap().unwrap();
        let held = w.b.store.held_for(alice).unwrap();
        assert_eq!(held.len(), 1);
        let old = w.old.clone();
        let forged = rescue_copy(&mut w.t, bob, old, 2, &mut w.rng);
        // Refused on its card, before anything is written; its messages
        // then wait for a card that never came.
        let mut got = forged.outcomes(&mut w.b, NOW + 20, &mut w.rng);
        assert_eq!(reason(got.pop().unwrap()), requests::R_AWAITING_CARD);
        assert_eq!(reason(got.pop().unwrap()), R_REQUEST_FORGED);
        assert_eq!(
            requests::get_request(&w.b.store, alice).unwrap().unwrap(),
            row
        );
        assert_eq!(w.b.store.held_for(alice).unwrap(), held);
        assert_eq!(rescue_logged(&w.b).len(), 1);
        // Directly: dropped as forged.
        let sender = w.t.device.public();
        assert_eq!(
            on_rescue_with(&mut w.b, sender, w.old.clone(), 3, NOW + 30, &mut w.rng),
            rescue::RescueOutcome::Dropped(rescue::DropReason::Forged)
        );
        assert_eq!(w.b.store.held_for(alice).unwrap(), held);
    }

    /// F28: an invitation with an older card from a revoked device leaves
    /// the genuine request and its held invitation as they were.
    #[test]
    fn old_card_invite_from_revoked_device_keeps_genuine_invite() {
        let mut w = revoked_tablet();
        let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
        let intro = own_intro_mailbox(&w.b, day_of(NOW + 10)).unwrap();
        let invite = invite_in(&w.a.invite(&bob, NOW + 10, &mut w.rng).unwrap(), intro);
        request_outcome(invite.deliver(&mut w.b, NOW + 10, &mut w.rng));
        let row = requests::get_request(&w.b.store, alice).unwrap().unwrap();
        let held = requests::list_pending_by_fp(&w.b.store, alice).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].packet_id, invite.id);
        let old = w.old.clone();
        let forged = sealed_invite(&mut w.t, bob, old, 7, &mut w.rng);
        let got = forged.deliver(&mut w.b, NOW + 3_600, &mut w.rng);
        assert_eq!(reason(got), R_REQUEST_FORGED);
        let after = requests::get_request(&w.b.store, alice).unwrap().unwrap();
        assert_eq!(after, row);
        assert_eq!(
            (after.invite_count, after.last_seen, after.last_notified),
            (row.invite_count, row.last_seen, row.last_notified)
        );
        assert_eq!(
            requests::list_pending_by_fp(&w.b.store, alice).unwrap(),
            held
        );
    }
}

/// The hybrid seal of first packets (spec §2): to the effective bundle,
/// refused when that bundle is too old, never for the rescue bundle.
mod hybrid_seal {
    use super::*;
    use crate::core::send::MAX_BUNDLE_AGE_SECS;
    use crate::handshake::ring::{ROTATE_AFTER_SECS, load_ring, update_ring};

    const DAY: u64 = 86_400;

    /// Alice and Bob know each other (cards as of NOW); no session yet.
    fn contacts() -> (TempDir, Core, TempDir, Core, StdRng) {
        let (da, mut a) = party("a", 1);
        let (db, mut b) = party("b", 2);
        let mut rng = StdRng::seed_from_u64(9);
        a.add_contact(&b.contact_card("Bob").unwrap(), Some("b"), NOW, &mut rng)
            .unwrap();
        b.add_contact(&a.contact_card("Alice").unwrap(), Some("a"), NOW, &mut rng)
            .unwrap();
        (da, a, db, b, rng)
    }

    fn outer(p: &Packet) -> ([u8; 32], Vec<u8>, Vec<u8>) {
        let Wire::Initial {
            ek,
            kem_ct,
            sealed_init,
            ..
        } = parse_wire(&p.payload).unwrap()
        else {
            panic!("Initial expected");
        };
        (ek, kem_ct, sealed_init)
    }

    #[test]
    fn stale_bundle_refused() {
        let (_da, mut a, _db, mut b, mut rng) = contacts();
        let bob = b.fingerprint();
        let issued = own_bundle(&b.store, &b.device).unwrap().issued_at;
        assert_eq!(issued, NOW);
        // 37 days: still sealed to.
        let edge = NOW + MAX_BUNDLE_AGE_SECS;
        let sent = a.send_text(&bob, "edge", edge, &mut rng).unwrap();
        assert_eq!(sent.len(), 1);
        // 38 days: refused, for a session pending (its Initial sent again)
        // as for a new one; nothing written.
        let late = NOW + 38 * DAY;
        assert_eq!(
            a.send_text(&bob, "late", late, &mut rng),
            Err(CoreError::StaleCard)
        );
        assert_eq!(a.messages_with(&bob, late).unwrap().len(), 1);
        a.store.conn().execute("DELETE FROM sessions", []).unwrap();
        assert_eq!(
            a.send_text(&bob, "late", late, &mut rng),
            Err(CoreError::StaleCard)
        );
        assert!(a.store.all_sessions().unwrap().is_empty());
        // Retrying a failed message is refused the same way.
        let row = row_of(&a, &bob, "edge");
        for table in ["deliveries", "messages"] {
            a.store
                .conn()
                .execute(
                    &format!("UPDATE {table} SET status = ?1"),
                    [MessageStatus::NotDelivered as i64],
                )
                .unwrap();
        }
        assert_eq!(
            a.retry_message(row, late, NetKind::Wifi, &mut rng),
            Err(CoreError::StaleCard)
        );
        assert_eq!(
            a.retry_all(&bob, late, NetKind::Wifi, &mut rng),
            Err(CoreError::StaleCard)
        );
        // An established session does not depend on the bundle any more.
        let mut p = pair();
        let bob2 = p.b.fingerprint();
        let sent = p.a.send_text(&bob2, "later", late, &mut p.rng).unwrap();
        assert!(matches!(
            parse_wire(&sent[0].payload).unwrap(),
            Wire::Normal { .. }
        ));
        // Bob's newer bundle (a new card) lifts the refusal.
        update_ring(&b.store, |r| Ok(r.rotate_if_due(late, &mut rng))).unwrap();
        let card = b.contact_card("Bob").unwrap();
        a.add_contact(&card, Some("b"), late, &mut rng).unwrap();
        let sent = a.send_text(&bob, "fresh", late, &mut rng).unwrap();
        assert_eq!(sent.len(), 1);
        assert!(matches!(
            b.receive(&sent[0].encode(), "t", late, &mut rng).unwrap(),
            ReceiveOutcome::Message { .. }
        ));
    }

    #[test]
    fn rescue_bundle_never_stale() {
        let mut p = rescue_pair();
        let bob = p.b.fingerprint();
        // Long after Bob's regular bundle is too old to write to.
        let at = NOW + 100 * DAY;
        p.a.store
            .conn()
            .execute("DELETE FROM sessions", [])
            .unwrap();
        assert_eq!(
            p.a.send_text(&bob, "lost", at, &mut p.rng),
            Err(CoreError::StaleCard)
        );
        // The rescue device's bundle (issued 0, never rotated) still is.
        let Core { store, device, .. } = &mut p.a;
        let sealed = store
            .transaction(|tx| {
                send::seal_for(
                    tx,
                    device,
                    &send::Target::Rescue(bob),
                    &Body::Text("rescued".into()),
                    MessageId([4; 16]),
                    send::SealTime::at(at),
                    &mut p.rng,
                )
            })
            .unwrap();
        assert_eq!(sealed.len(), 1);
        let env = open_rescue(&p.b, this_device(&p.a), &sealed[0].0);
        assert_eq!(env.body, Body::Text("rescued".into()));
    }

    #[test]
    fn pending_initial_resend_seals_to_current_bundle() {
        let (_da, mut a, _db, mut b, mut rng) = contacts();
        let bob = b.fingerprint();
        let first = a.send_text(&bob, "one", NOW, &mut rng).unwrap();
        // Bob rotates; Alice learns his new bundle (a newer card).
        let at = NOW + ROTATE_AFTER_SECS;
        update_ring(&b.store, |r| Ok(r.rotate_if_due(at, &mut rng))).unwrap();
        let card = b.contact_card("Bob").unwrap();
        a.add_contact(&card, Some("b"), at, &mut rng).unwrap();
        let kept = crate::core::contacts::effective_bundle(&a.store, bob, this_device(&b))
            .unwrap()
            .unwrap();
        assert_eq!(kept.r#gen, 1);
        // Still no answer from Bob: the same Initial goes again.
        let second = a.send_text(&bob, "two", at, &mut rng).unwrap();
        let ring = load_ring(&b.store).unwrap();
        let gen1 = ring.current().secrets.pq_dk();
        let gen0 = ring.retired()[0].0.secrets.pq_dk();
        let (ek, kem_ct, sealed_init) = outer(&first[0]);
        let init1 =
            crate::envelope::open_initial(&b.device, [gen0], &ek, &kem_ct, &sealed_init).unwrap();
        let (ek, kem_ct, sealed_init) = outer(&second[0]);
        // The outer seal is to generation 1's key only...
        assert_eq!(
            crate::envelope::open_initial(&b.device, [gen0], &ek, &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
        let init2 =
            crate::envelope::open_initial(&b.device, [gen1], &ek, &kem_ct, &sealed_init).unwrap();
        // ...while the PQXDH inside still names generation 0.
        assert_eq!(init2, init1);
        let g0 = &ring.retired()[0].0.secrets;
        assert_eq!((init2.spk_id, init2.pq_id), (g0.spk_id(), g0.pq_id()));
        // Bob opens both, in order.
        for (p, text) in [(&first[0], "one"), (&second[0], "two")] {
            match b.receive(&p.encode(), "t", at, &mut rng).unwrap() {
                ReceiveOutcome::Message { text: got, .. } => assert_eq!(got, text),
                other => panic!("Message expected, got {other:?}"),
            }
        }
    }

    #[test]
    fn invite_to_stale_card_refused() {
        let (_da, mut a, _db, b, mut rng) = contacts();
        let bob = b.fingerprint();
        let late = NOW + 38 * DAY;
        assert_eq!(a.invite(&bob, late, &mut rng), Err(CoreError::StaleCard));
        // Nothing recorded: no invite date, so no 24-hour cap either.
        assert!(requests::get_invite(&a.store, bob).unwrap().is_none());
        assert!(a.store.all_sessions().unwrap().is_empty());
        // At 37 days it still goes.
        let edge = NOW + MAX_BUNDLE_AGE_SECS;
        assert_eq!(a.invite(&bob, edge, &mut rng).unwrap().len(), 3);
    }

    #[test]
    fn reaction_to_stale_card_refused() {
        let mut p = pair();
        let bob = p.b.fingerprint();
        let row = row_of(&p.a, &bob, "y");
        let target = message_id_of(&p.a, &bob, "y");
        // No session left with Bob, whose bundle (NOW) is too old by then.
        p.a.store
            .conn()
            .execute("DELETE FROM sessions", [])
            .unwrap();
        let late = NOW + 38 * DAY;
        assert_eq!(
            p.a.set_reactions(row, &emo(&["👍"]), late, &mut p.rng),
            Err(CoreError::StaleCard)
        );
        assert!(p.a.store.reaction(target, ME_REACTOR).unwrap().is_none());
        // A failed reaction retried then: refused the same way.
        let mut p = pair();
        let (row, _, _) = failed_reaction_on_y(&mut p);
        p.a.store
            .conn()
            .execute("DELETE FROM sessions", [])
            .unwrap();
        assert_eq!(
            p.a.retry_reactions(row, late, &mut p.rng),
            Err(CoreError::StaleCard)
        );
        assert_eq!(
            p.a.my_reaction_state(row),
            Ok(Some(MessageStatus::NotDelivered))
        );
    }

    #[test]
    fn accept_with_stale_card_refused() {
        // Alice's invite arrives at 10 days, her card dated NOW.
        let (_da, mut a, _db, mut b, mut rng) = super::alice_knows_bob();
        let alice = a.fingerprint();
        let bob = b.fingerprint();
        let sent = NOW + 10 * DAY;
        let invite = invite_one(&mut a, bob, sent, &mut rng);
        request_outcome(invite.deliver(&mut b, sent, &mut rng));
        // Its held state cannot be read back: the replay opens no session,
        // and the acceptance would need an Initial to Alice's stale bundle.
        b.store
            .conn()
            .execute("UPDATE pending_initials SET state = x'00'", [])
            .unwrap();
        let late = NOW + 38 * DAY;
        assert_eq!(
            b.accept_request(&alice, None, late, &mut rng).err(),
            Some(CoreError::StaleCard)
        );
        // The contact is added (the request resolved); no acceptance queued.
        assert!(b.store.get_contact(alice).unwrap().is_some());
        assert!(
            b.pending_outbox(late)
                .unwrap()
                .iter()
                .all(|bytes| { Packet::decode(bytes).unwrap().kind != Kind::Message })
        );
    }
}

// --- Task 11: one entry point for key bundles (`observe_bundle`), their
// `BundleUpdate` and its propagation (spec §5.3, §5.6, B6).

mod bundle_observe {
    use super::*;
    use crate::core::contacts::{
        KEEP_REMOVED_MARKS_SECS, Observed, R_BUNDLE_REFUSED, effective_bundle, observe_bundle,
    };
    use crate::handshake::ring::{ROTATE_AFTER_SECS, update_ring};
    use rand_core::Rng;

    const DAY: u64 = 86_400;
    /// One rotation period: a rotation at `NOW + k * WEEK` is always due.
    const WEEK: u64 = ROTATE_AFTER_SECS;

    /// `c` rotates its keys at `at` (as the foreground app does): its new
    /// bundle.
    fn rotate(c: &mut Core, at: u64) -> VersionedBundle {
        let mut rng = StdRng::seed_from_u64(at);
        assert!(update_ring(&c.store, |r| Ok(r.rotate_if_due(at, &mut rng))).unwrap());
        own_bundle(&c.store, &c.device).unwrap()
    }

    /// `from`'s `BundleUpdate` of `vb`, sealed at `at` for `target`: for
    /// each device, the small first packet when one is needed, then the
    /// update itself (`seal_split`).
    fn bundle_update(
        from: &mut Core,
        target: &send::Target,
        vb: &VersionedBundle,
        at: u64,
        rng: &mut StdRng,
    ) -> Vec<Packet> {
        let body = ExtContent::BundleUpdate {
            bundle: Box::new(vb.clone()),
        }
        .to_body();
        let mut id = [0u8; 16];
        rng.fill_bytes(&mut id);
        let Core { store, device, .. } = from;
        store
            .transaction(|tx| {
                send::seal_split(
                    tx,
                    device,
                    target,
                    &body,
                    MessageId(id),
                    &[],
                    send::SealTime::at(at),
                    rng,
                )
            })
            .unwrap()
            .into_iter()
            .flat_map(|s| s.opener.into_iter().chain([s.packet]))
            .collect()
    }

    /// Hands every packet to `to` at `at`: the outcome of the last one.
    fn deliver_all(to: &mut Core, packets: &[Packet], at: u64, rng: &mut StdRng) -> ReceiveOutcome {
        let mut last = ReceiveOutcome::NotForUs;
        for p in packets {
            last = to.receive(&p.encode(), "t", at, rng).unwrap();
        }
        last
    }

    /// Hands `from`'s whole send queue to `to` at `at`.
    fn deliver_outbox(from: &mut Core, to: &mut Core, at: u64, rng: &mut StdRng) {
        for bytes in from.pending_outbox(at).unwrap() {
            to.receive(&bytes, "t", at, rng).unwrap();
        }
    }

    /// The `gen` of the high mark `c` keeps for device `dev` of `fp`.
    fn mark(c: &Core, fp: Fingerprint, dev: DeviceId) -> Option<u64> {
        effective_bundle(&c.store, fp, dev)
            .unwrap()
            .map(|vb| vb.r#gen)
    }

    /// The `gen` of the bundle `c` keeps for its own device `dev`.
    fn own_mark(c: &Core, dev: DeviceId) -> Option<u64> {
        OwnDevices::read(&c.store)
            .unwrap()
            .unwrap()
            .bundles
            .iter()
            .find(|b| b.bundle.device.id() == dev)
            .map(|b| b.r#gen)
    }

    fn acks_queued(c: &mut Core, at: u64) -> usize {
        c.pending_outbox(at)
            .unwrap()
            .iter()
            .filter(|b| Packet::decode(b).unwrap().kind == Kind::Ack)
            .count()
    }

    fn bundle_logs(c: &Core) -> usize {
        c.transparency_log(10_000)
            .unwrap()
            .iter()
            .filter(|(_, e)| matches!(e, TransparencyEvent::BundleUpdated { .. }))
            .count()
    }

    fn deferred_rows(c: &Core) -> i64 {
        c.store
            .conn()
            .query_row("SELECT count(*) FROM deferred_bundles", [], |r| r.get(0))
            .unwrap()
    }

    /// Bob, admin, with a linked tablet; Alice knows his card (both
    /// devices) and Bob knows hers. No session yet.
    struct WithTablet {
        _d: TempDir,
        a: Core,
        b: Core,
        t: Core,
        rng: StdRng,
    }

    fn bob_with_tablet() -> WithTablet {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(111);
        let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
        let (mut b, _) = Core::create(&dir.path().join("b"), &[2; 32], "b", NOW, &mut rng).unwrap();
        let offer = b.link_offer(NOW, &mut rng).unwrap();
        let (mut t, req) =
            Core::begin_link(&dir.path().join("t"), &[3; 32], &offer, "t", NOW, &mut rng).unwrap();
        let out = b.link_device(&req, false, NOW, &mut rng).unwrap();
        t.finish_link(&out.bundle, None, NOW).unwrap();
        let card = b.contact_card("Bob").unwrap();
        assert_eq!(card.devices.certs.len(), 2);
        a.add_contact(&card, Some("bob"), NOW, &mut rng).unwrap();
        b.add_contact(
            &a.contact_card("Alice").unwrap(),
            Some("alice"),
            NOW,
            &mut rng,
        )
        .unwrap();
        WithTablet {
            _d: dir,
            a,
            b,
            t,
            rng,
        }
    }

    #[test]
    fn bundle_update_accepted_and_used() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        assert_eq!(mark(&p.a, bob, bob_dev), Some(0));
        let at = NOW + WEEK;
        let vb = rotate(&mut p.b, at);
        assert_eq!(vb.r#gen, 1);
        let acks = acks_queued(&mut p.a, at);
        let pk = bundle_update(&mut p.b, &send::Target::Contact(alice), &vb, at, &mut p.rng);
        assert_eq!(pk.len(), 1, "a Normal in the open session");
        assert!(matches!(
            deliver_all(&mut p.a, &pk, at, &mut p.rng),
            ReceiveOutcome::Ignored
        ));
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        // Acked, and logged as routine (a contact can send them at will).
        assert_eq!(acks_queued(&mut p.a, at), acks + 1);
        let event = TransparencyEvent::BundleUpdated {
            contact: bob,
            device: bob_dev,
        };
        assert!(!event.is_security());
        assert!(
            p.a.transparency_log(100)
                .unwrap()
                .iter()
                .any(|(t, e)| *e == event && *t == at)
        );
        // Used: once Bob destroyed generation 0, a new session of Alice
        // still reaches him (sealed to generation 1).
        let late = at + 31 * DAY;
        assert_eq!(update_ring(&p.b.store, |r| Ok(r.expire(late))).unwrap(), 1);
        p.a.store
            .conn()
            .execute("DELETE FROM sessions", [])
            .unwrap();
        let sent = p.a.send_text(&bob, "new", late, &mut p.rng).unwrap();
        assert!(matches!(
            parse_wire(&sent[0].payload).unwrap(),
            Wire::Initial { .. }
        ));
        assert!(matches!(
            p.b.receive(&sent[0].encode(), "t", late, &mut p.rng)
                .unwrap(),
            ReceiveOutcome::Message { .. }
        ));
    }

    #[test]
    fn replay_ignored() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        let at = NOW + WEEK;
        let vb = rotate(&mut p.b, at);
        let pk = bundle_update(&mut p.b, &send::Target::Contact(alice), &vb, at, &mut p.rng);
        deliver_all(&mut p.a, &pk, at, &mut p.rng);
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        // The same packet again, then the same bundle in a new packet:
        // nothing changes, nothing more is logged, nothing quarantined.
        let again = deliver_all(&mut p.a, &pk, at, &mut p.rng);
        assert!(!matches!(again, ReceiveOutcome::Quarantined { .. }));
        let resent = bundle_update(&mut p.b, &send::Target::Contact(alice), &vb, at, &mut p.rng);
        assert!(matches!(
            deliver_all(&mut p.a, &resent, at, &mut p.rng),
            ReceiveOutcome::Duplicate
        ));
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        assert_eq!(bundle_logs(&p.a), 1);
        // And so is observing it directly: not above the mark.
        let card = load_card(&p.a.store.get_contact(bob).unwrap().unwrap().card).unwrap();
        assert_eq!(
            observe_bundle(&p.a.store, bob, &card, &vb, at).unwrap(),
            Observed::Stale
        );
    }

    #[test]
    fn lower_gen_ignored() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        let vb1 = rotate(&mut p.b, NOW + WEEK);
        let at = NOW + 2 * WEEK;
        let vb2 = rotate(&mut p.b, at);
        assert_eq!((vb1.r#gen, vb2.r#gen), (1, 2));
        // The newer one first, then the older one: the mark stays at 2.
        let newer = bundle_update(
            &mut p.b,
            &send::Target::Contact(alice),
            &vb2,
            at,
            &mut p.rng,
        );
        let older = bundle_update(
            &mut p.b,
            &send::Target::Contact(alice),
            &vb1,
            at,
            &mut p.rng,
        );
        deliver_all(&mut p.a, &newer, at, &mut p.rng);
        assert!(matches!(
            deliver_all(&mut p.a, &older, at, &mut p.rng),
            ReceiveOutcome::Duplicate
        ));
        assert_eq!(mark(&p.a, bob, bob_dev), Some(2));
        assert_eq!(bundle_logs(&p.a), 1);
    }

    #[test]
    fn uncertified_device_refused() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        // A device Bob's card does not certify, its bundle signed by itself.
        let stranger = DeviceKeys::generate(&mut p.rng);
        let inner = PrekeySecrets::generate(&mut p.rng, 0).bundle(&stranger, false);
        let vb = VersionedBundle::sign(&stranger, inner, 5, NOW);
        vb.verify().unwrap();
        let card = load_card(&p.a.store.get_contact(bob).unwrap().unwrap().card).unwrap();
        assert_eq!(
            observe_bundle(&p.a.store, bob, &card, &vb, NOW).unwrap(),
            Observed::Refused
        );
        assert_eq!(mark(&p.a, bob, stranger.public().id()), None);
        // Sent by Bob's device: quarantined, nothing kept.
        let pk = bundle_update(
            &mut p.b,
            &send::Target::Contact(alice),
            &vb,
            NOW,
            &mut p.rng,
        );
        assert_eq!(
            reason(deliver_all(&mut p.a, &pk, NOW, &mut p.rng)),
            R_BUNDLE_REFUSED
        );
        assert_eq!(mark(&p.a, bob, stranger.public().id()), None);
        assert_eq!(mark(&p.a, bob, bob_dev), Some(0));
    }

    #[test]
    fn bad_signature_refused() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        let at = NOW + WEEK;
        let good = rotate(&mut p.b, at);
        let card = load_card(&p.a.store.get_contact(bob).unwrap().unwrap().card).unwrap();
        let mut bad_sig = good.clone();
        bad_sig.sig[0] ^= 1;
        let mut bad_gen = good.clone();
        bad_gen.r#gen = 9;
        let mut bad_inner = good.clone();
        bad_inner.bundle.spk[0] ^= 1;
        for vb in [&bad_sig, &bad_gen, &bad_inner] {
            assert_eq!(
                observe_bundle(&p.a.store, bob, &card, vb, at).unwrap(),
                Observed::Refused
            );
            let pk = bundle_update(&mut p.b, &send::Target::Contact(alice), vb, at, &mut p.rng);
            assert_eq!(
                reason(deliver_all(&mut p.a, &pk, at, &mut p.rng)),
                R_BUNDLE_REFUSED
            );
        }
        assert_eq!(mark(&p.a, bob, bob_dev), Some(0));
        assert_eq!(bundle_logs(&p.a), 0);
    }

    #[test]
    fn wrong_device_field_refused() {
        let mut w = bob_with_tablet();
        let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
        let tablet = w.t.device.public().id();
        // The tablet's own bundle, well signed by it, but sent by Bob's
        // other device: a bundle comes only from its own device.
        let at = NOW + WEEK;
        let vb = rotate(&mut w.t, at);
        vb.verify().unwrap();
        let pk = bundle_update(&mut w.b, &send::Target::Contact(alice), &vb, at, &mut w.rng);
        assert_eq!(
            reason(deliver_all(&mut w.a, &pk, at, &mut w.rng)),
            R_BUNDLE_REFUSED
        );
        assert_eq!(mark(&w.a, bob, tablet), Some(0));
        // From the tablet itself, the same bundle is taken in.
        w.t.add_contact(
            &w.a.contact_card("Alice").unwrap(),
            Some("alice"),
            at,
            &mut w.rng,
        )
        .unwrap();
        let pk = bundle_update(&mut w.t, &send::Target::Contact(alice), &vb, at, &mut w.rng);
        assert!(matches!(
            deliver_all(&mut w.a, &pk, at, &mut w.rng),
            ReceiveOutcome::Ignored
        ));
        assert_eq!(mark(&w.a, bob, tablet), Some(1));
    }

    /// Review Focus 2: Bob's clock jumps a year ahead, he rotates and tells
    /// Alice, then his clock is put right. Nothing freezes: the bundle dated
    /// ahead is set aside, the next rotation is taken in.
    #[test]
    fn future_bundle_deferred_then_accepted() {
        // A bundle dated a year ahead: set aside, acked, the mark unchanged.
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        let ahead = rotate(&mut p.b, NOW + 365 * DAY);
        let acks = acks_queued(&mut p.a, NOW);
        let pk = bundle_update(
            &mut p.b,
            &send::Target::Contact(alice),
            &ahead,
            NOW,
            &mut p.rng,
        );
        assert!(matches!(
            deliver_all(&mut p.a, &pk, NOW, &mut p.rng),
            ReceiveOutcome::Ignored
        ));
        assert_eq!(acks_queued(&mut p.a, NOW), acks + 1);
        assert_eq!(mark(&p.a, bob, bob_dev), Some(0));
        assert_eq!(deferred_rows(&p.a), 1);
        p.a.recheck_bundles(NOW + DAY, &mut p.rng).unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev), Some(0));
        // Bob's clock put right: he rotates at once (gen 2, dated now),
        // which Alice takes in; the one set aside goes with it.
        let at = NOW + DAY;
        let right = rotate(&mut p.b, at);
        assert_eq!(right.r#gen, 2);
        let pk = bundle_update(
            &mut p.b,
            &send::Target::Contact(alice),
            &right,
            at,
            &mut p.rng,
        );
        deliver_all(&mut p.a, &pk, at, &mut p.rng);
        assert_eq!(mark(&p.a, bob, bob_dev), Some(2));
        assert_eq!(deferred_rows(&p.a), 0);
        p.a.store
            .conn()
            .execute("DELETE FROM sessions", [])
            .unwrap();
        let sent = p.a.send_text(&bob, "on time", at, &mut p.rng).unwrap();
        assert!(matches!(
            p.b.receive(&sent[0].encode(), "t", at, &mut p.rng).unwrap(),
            ReceiveOutcome::Message { .. }
        ));

        // A bundle set aside is taken in once the clock reaches it (a day
        // ahead at most), at a sync.
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let soon = rotate(&mut p.b, NOW + 10 * DAY);
        let pk = bundle_update(
            &mut p.b,
            &send::Target::Contact(alice),
            &soon,
            NOW,
            &mut p.rng,
        );
        deliver_all(&mut p.a, &pk, NOW, &mut p.rng);
        assert_eq!(mark(&p.a, bob, bob_dev_of(&p.b)), Some(0));
        p.a.recheck_bundles(NOW + 8 * DAY, &mut p.rng).unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev_of(&p.b)), Some(0));
        p.a.recheck_bundles(NOW + 9 * DAY, &mut p.rng).unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev_of(&p.b)), Some(1));
        assert_eq!(deferred_rows(&p.a), 0);

        // One still ahead 30 days after it arrived is dropped.
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let far = rotate(&mut p.b, NOW + 60 * DAY);
        let pk = bundle_update(
            &mut p.b,
            &send::Target::Contact(alice),
            &far,
            NOW,
            &mut p.rng,
        );
        deliver_all(&mut p.a, &pk, NOW, &mut p.rng);
        assert_eq!(deferred_rows(&p.a), 1);
        p.a.recheck_bundles(NOW + 30 * DAY, &mut p.rng).unwrap();
        assert_eq!(deferred_rows(&p.a), 0);
        assert_eq!(mark(&p.a, bob, bob_dev_of(&p.b)), Some(0));
    }

    fn bob_dev_of(b: &Core) -> DeviceId {
        b.device.public().id()
    }

    #[test]
    fn card_with_lower_gen_does_not_roll_back() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        let old_card = p.b.contact_card("Bob").unwrap();
        let at = NOW + WEEK;
        let vb = rotate(&mut p.b, at);
        let pk = bundle_update(&mut p.b, &send::Target::Contact(alice), &vb, at, &mut p.rng);
        deliver_all(&mut p.a, &pk, at, &mut p.rng);
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        // The older card imported again.
        p.a.add_contact(&old_card, Some("bob"), at, &mut p.rng)
            .unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        // And received as a card update (same list: superseded, acked).
        let body = Body::CardUpdate(Box::new(old_card));
        let sealed = seal_body_at(
            &mut p.b,
            &send::Target::Contact(alice),
            &body,
            at,
            &mut p.rng,
        );
        assert!(matches!(
            deliver_all(&mut p.a, &sealed, at, &mut p.rng),
            ReceiveOutcome::Duplicate
        ));
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        // A card signed anew with the same list but a newer bundle is
        // taken in through the same entry point.
        let vb2 = rotate(&mut p.b, at + WEEK);
        let body = Body::CardUpdate(Box::new(p.b.contact_card("Bob").unwrap()));
        let sealed = seal_body_at(
            &mut p.b,
            &send::Target::Contact(alice),
            &body,
            at + WEEK,
            &mut p.rng,
        );
        deliver_all(&mut p.a, &sealed, at + WEEK, &mut p.rng);
        assert_eq!(mark(&p.a, bob, bob_dev), Some(vb2.r#gen));
    }

    /// `seal_body` at `at`: the packets only.
    fn seal_body_at(
        from: &mut Core,
        target: &send::Target,
        body: &Body,
        at: u64,
        rng: &mut StdRng,
    ) -> Vec<Packet> {
        let mut id = [0u8; 16];
        rng.fill_bytes(&mut id);
        let Core { store, device, .. } = from;
        store
            .transaction(|tx| {
                send::seal_split(
                    tx,
                    device,
                    target,
                    body,
                    MessageId(id),
                    &[],
                    send::SealTime::at(at),
                    rng,
                )
            })
            .unwrap()
            .into_iter()
            .flat_map(|s| s.opener.into_iter().chain([s.packet]))
            .collect()
    }

    #[test]
    fn removed_device_drops_bundle() {
        let mut w = bob_with_tablet();
        let bob = w.b.fingerprint();
        let (bob_dev, tablet) = (w.b.device.public().id(), w.t.device.public().id());
        assert_eq!(mark(&w.a, bob, tablet), Some(0));
        assert_eq!(mark(&w.a, bob, bob_dev), Some(0));
        let packets = w.b.remove_device(tablet, NOW, &mut w.rng).unwrap();
        deliver_all(&mut w.a, &packets, NOW, &mut w.rng);
        let card = load_card(&w.a.store.get_contact(bob).unwrap().unwrap().card).unwrap();
        assert_eq!(card.devices.certs.len(), 1);
        assert_eq!(mark(&w.a, bob, tablet), None);
        assert_eq!(mark(&w.a, bob, bob_dev), Some(0));
    }

    /// Review Focus 5: a device of mine without a session with Bob learns
    /// his new bundle from my device that has one.
    #[test]
    fn propagates_to_contact_device_without_session() {
        let (_d, mut a, mut t, mut rng) = linked();
        let (db, mut b) = party("b", 2);
        let _db = db;
        let (alice, bob) = (a.fingerprint(), b.fingerprint());
        let bob_dev = b.device.public().id();
        a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
            .unwrap();
        deliver_outbox(&mut a, &mut t, NOW, &mut rng);
        assert_eq!(mark(&t, bob, bob_dev), Some(0));
        b.add_contact(
            &a.contact_card("Alice").unwrap(),
            Some("alice"),
            NOW,
            &mut rng,
        )
        .unwrap();
        // Bob's update reaches only Alice's admin device.
        let at = NOW + WEEK;
        let vb = rotate(&mut b, at);
        let only_a = send::Target::ContactDevices(alice, vec![a.device.public().id()]);
        let pk = bundle_update(&mut b, &only_a, &vb, at, &mut rng);
        deliver_all(&mut a, &pk, at, &mut rng);
        assert_eq!(mark(&a, bob, bob_dev), Some(1));
        assert!(t.store.sessions_for(bob, bob_dev).unwrap().is_empty());
        // Passed on to the tablet (`SyncOp::ContactBundle`).
        deliver_outbox(&mut a, &mut t, at, &mut rng);
        assert_eq!(mark(&t, bob, bob_dev), Some(1));
        // Which reaches Bob after he destroyed generation 0.
        let late = at + 31 * DAY;
        assert_eq!(update_ring(&b.store, |r| Ok(r.expire(late))).unwrap(), 1);
        let sent = t
            .send_text(&bob, "from the tablet", late, &mut rng)
            .unwrap();
        let to_bob: Vec<Packet> = sent
            .into_iter()
            .filter(|p| matches!(parse_wire(&p.payload), Ok(Wire::Initial { .. })))
            .collect();
        assert!(matches!(
            deliver_all(&mut b, &to_bob, late, &mut rng),
            ReceiveOutcome::Message { .. }
        ));
    }

    #[test]
    fn new_linked_device_gets_bundles() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        let at = NOW + WEEK;
        let vb = rotate(&mut p.b, at);
        let pk = bundle_update(&mut p.b, &send::Target::Contact(alice), &vb, at, &mut p.rng);
        deliver_all(&mut p.a, &pk, at, &mut p.rng);
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        // Alice links a tablet: it starts from her high marks, not from
        // the card's bundles.
        let dir = tempfile::tempdir().unwrap();
        let offer = p.a.link_offer(at, &mut p.rng).unwrap();
        let (mut t, req) =
            Core::begin_link(&dir.path().join("t"), &[7; 32], &offer, "t", at, &mut p.rng).unwrap();
        let out = p.a.link_device(&req, false, at, &mut p.rng).unwrap();
        t.finish_link(&out.bundle, None, at).unwrap();
        let card = load_card(&t.store.get_contact(bob).unwrap().unwrap().card).unwrap();
        assert_eq!(card.bundle_of(&p.b.device.public()).unwrap().r#gen, 0);
        assert_eq!(mark(&t, bob, bob_dev), Some(1));
    }

    #[test]
    fn backup_restore_keeps_bundles() {
        let mut w = backup_world();
        let (alice, bob) = (w.a.fingerprint(), w.bob.fingerprint());
        let bob_dev = w.bob.device.public().id();
        w.bob
            .add_contact(
                &w.a.contact_card("Alice").unwrap(),
                Some("alice"),
                NOW,
                &mut w.rng,
            )
            .unwrap();
        let at = NOW + WEEK;
        let vb = rotate(&mut w.bob, at);
        let pk = bundle_update(
            &mut w.bob,
            &send::Target::Contact(alice),
            &vb,
            at,
            &mut w.rng,
        );
        assert!(matches!(
            deliver_all(&mut w.a, &pk, at, &mut w.rng),
            ReceiveOutcome::Ignored
        ));
        assert_eq!(mark(&w.a, bob, bob_dev), Some(1));
        w.a.enable_backup(at, &mut w.rng).unwrap();
        let written = write_backup(&mut w.a, at + 1, &mut w.rng);
        let later = at + 100;
        let mut r = w.recover_alice("r", later);
        r.finish_restore(
            RestoreLookup::Found(vec![candidate(&written)]),
            later,
            &mut w.rng,
        )
        .unwrap();
        assert_eq!(mark(&r, bob, bob_dev), Some(1));
    }

    #[test]
    fn own_device_out_of_order_no_rollback() {
        let (dir, mut a, mut t1, mut rng) = linked();
        // A second tablet, T2, linked: T1 learns it.
        let offer = a.link_offer(NOW, &mut rng).unwrap();
        let (mut t2, req) = Core::begin_link(
            &dir.path().join("t2"),
            &[3; 32],
            &offer,
            "t2",
            NOW,
            &mut rng,
        )
        .unwrap();
        let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
        t2.finish_link(&out.bundle, None, NOW).unwrap();
        deliver_all(&mut t1, &out.packets, NOW, &mut rng);
        let t2_dev = t2.device.public().id();
        assert_eq!(own_mark(&t1, t2_dev), Some(0));
        // T2 rotates and tells T1. Meanwhile the admin, which has not heard
        // of it yet, links a third tablet: its new list carries T2's
        // generation 0.
        let at = NOW + WEEK;
        let vb = rotate(&mut t2, at);
        let update = bundle_update(
            &mut t2,
            &send::Target::OwnDevice(t1.device.public().id()),
            &vb,
            at,
            &mut rng,
        );
        let offer = a.link_offer(at, &mut rng).unwrap();
        let (mut t3, req) =
            Core::begin_link(&dir.path().join("t3"), &[4; 32], &offer, "t3", at, &mut rng).unwrap();
        let out = a.link_device(&req, false, at, &mut rng).unwrap();
        t3.finish_link(&out.bundle, None, at).unwrap();
        // T1 gets T2's update first, then the admin's older list.
        assert!(matches!(
            deliver_all(&mut t1, &update, at, &mut rng),
            ReceiveOutcome::Synced {
                kind: SyncKind::Devices,
                ..
            }
        ));
        assert_eq!(own_mark(&t1, t2_dev), Some(1));
        assert!(
            t1.linked_bundles
                .iter()
                .any(|b| b.bundle.device.id() == t2_dev && b.r#gen == 1)
        );
        // Logged as what it is, a new bundle of my device, not a new list.
        let own_update = TransparencyEvent::BundleUpdated {
            contact: t1.fingerprint(),
            device: t2_dev,
        };
        let log = t1.transparency_log(100).unwrap();
        let at_update = log.iter().rposition(|(_, e)| *e == own_update).unwrap();
        assert!(!log[at_update..].iter().any(|(_, e)| matches!(
            e,
            TransparencyEvent::SyncApplied {
                kind: SyncKind::Devices
            }
        )));
        deliver_all(&mut t1, &out.packets, at, &mut rng);
        assert_eq!(t1.my_devices().len(), 4);
        assert_eq!(own_mark(&t1, t2_dev), Some(1));
        assert!(
            t1.linked_bundles
                .iter()
                .any(|b| b.bundle.device.id() == t2_dev && b.r#gen == 1)
        );
        // The admin takes it in late: its next card carries generation 1.
        let to_admin = bundle_update(
            &mut t2,
            &send::Target::OwnDevice(a.device.public().id()),
            &vb,
            at,
            &mut rng,
        );
        deliver_all(&mut a, &to_admin, at, &mut rng);
        assert_eq!(own_mark(&a, t2_dev), Some(1));
        let card = a.contact_card("Alice").unwrap();
        assert_eq!(card.bundle_of(&t2.device.public()).unwrap().r#gen, 1);
        // Again from T2: older than nothing, acked without effect.
        let again = bundle_update(
            &mut t2,
            &send::Target::OwnDevice(a.device.public().id()),
            &vb,
            at,
            &mut rng,
        );
        assert!(matches!(
            deliver_all(&mut a, &again, at, &mut rng),
            ReceiveOutcome::Duplicate
        ));
        assert_eq!(own_mark(&a, t2_dev), Some(1));
    }

    /// Ruling (Task 9 carry): a deleted contact's high marks are kept 37
    /// days, so its older card added back does not roll them back; past
    /// that, they are gone.
    #[test]
    fn readd_after_delete_does_not_roll_back() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        let old_card = p.b.contact_card("Bob").unwrap();
        let at = NOW + WEEK;
        let vb = rotate(&mut p.b, at);
        let pk = bundle_update(&mut p.b, &send::Target::Contact(alice), &vb, at, &mut p.rng);
        deliver_all(&mut p.a, &pk, at, &mut p.rng);
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        p.a.remove_contact(&bob, at, &mut p.rng).unwrap();
        // Kept through a sync within the window.
        p.a.recheck_bundles(at + KEEP_REMOVED_MARKS_SECS - 1, &mut p.rng)
            .unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        p.a.add_contact(&old_card, Some("bob"), at + DAY, &mut p.rng)
            .unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        // A contact again: its marks no longer expire.
        p.a.recheck_bundles(at + 2 * KEEP_REMOVED_MARKS_SECS, &mut p.rng)
            .unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        // Deleted again and past the window: dropped; the old card added
        // back then sets generation 0.
        let gone = at + 2 * KEEP_REMOVED_MARKS_SECS;
        p.a.remove_contact(&bob, gone, &mut p.rng).unwrap();
        p.a.recheck_bundles(gone + KEEP_REMOVED_MARKS_SECS, &mut p.rng)
            .unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev), None);
        p.a.add_contact(
            &old_card,
            Some("bob"),
            gone + KEEP_REMOVED_MARKS_SECS,
            &mut p.rng,
        )
        .unwrap();
        assert_eq!(mark(&p.a, bob, bob_dev), Some(0));
    }

    /// Task 9 carry: a device skipped because its bundle was too old gets
    /// my unreceived messages once its fresh bundle is known.
    #[test]
    fn fresh_bundle_resends_to_stale_device() {
        let mut w = bob_with_tablet();
        let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
        // A session with Bob's phone only.
        let hello = w.b.send_text(&alice, "hello", NOW, &mut w.rng).unwrap();
        deliver_all(&mut w.a, &hello, NOW, &mut w.rng);
        // 38 days later the tablet's bundle is too old: Alice's message
        // goes to the phone only (which does not ack it).
        let late = NOW + 38 * DAY;
        let sent = w.a.send_text(&bob, "while away", late, &mut w.rng).unwrap();
        assert_eq!(sent.len(), 1, "nothing sealed for the tablet");
        // The tablet rotates; Bob's card signed anew carries its fresh
        // bundle, which Alice imports: the message goes to the tablet too.
        // (Bob's phone takes the tablet's bundle in as its `BundleUpdate`
        // would: their own sessions are as old as the bundles.)
        let vb = rotate(&mut w.t, late);
        let phone = w.b.device.public();
        assert_eq!(
            crate::core::contacts::observe_own_bundle(&w.b.store, &phone, &vb, late).unwrap(),
            Observed::Accepted
        );
        let card = w.b.contact_card("Bob").unwrap();
        assert_eq!(card.bundle_of(&w.t.device.public()).unwrap().r#gen, 1);
        let before = w.a.pending_outbox(late).unwrap().len();
        w.a.add_contact(&card, Some("bob"), late, &mut w.rng)
            .unwrap();
        let queued: Vec<Vec<u8>> = w.a.pending_outbox(late).unwrap();
        assert!(queued.len() > before);
        w.t.add_contact(
            &w.a.contact_card("Alice").unwrap(),
            Some("alice"),
            late,
            &mut w.rng,
        )
        .unwrap();
        let got: Vec<ReceiveOutcome> = queued
            .iter()
            .map(|b| w.t.receive(b, "t", late, &mut w.rng).unwrap())
            .collect();
        assert!(got.iter().any(|o| matches!(
            o,
            ReceiveOutcome::Message { text, .. } if text == "while away"
        )));
    }

    /// As above, the fresh bundle coming as the tablet's own `BundleUpdate`.
    #[test]
    fn fresh_bundle_update_resends_to_stale_device() {
        let mut w = bob_with_tablet();
        let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
        let tablet = w.t.device.public().id();
        let hello = w.b.send_text(&alice, "hello", NOW, &mut w.rng).unwrap();
        deliver_all(&mut w.a, &hello, NOW, &mut w.rng);
        let late = NOW + 38 * DAY;
        let sent = w.a.send_text(&bob, "while away", late, &mut w.rng).unwrap();
        assert_eq!(sent.len(), 1, "nothing sealed for the tablet");
        // Both rotated by then; the tablet knows Alice's fresh card and
        // tells her its new bundle.
        rotate(&mut w.a, late);
        w.t.add_contact(
            &w.a.contact_card("Alice").unwrap(),
            Some("alice"),
            late,
            &mut w.rng,
        )
        .unwrap();
        let vb = rotate(&mut w.t, late);
        let up = bundle_update(
            &mut w.t,
            &send::Target::Contact(alice),
            &vb,
            late,
            &mut w.rng,
        );
        let before = w.a.pending_outbox(late).unwrap();
        assert!(matches!(
            deliver_all(&mut w.a, &up, late, &mut w.rng),
            ReceiveOutcome::Ignored
        ));
        assert_eq!(mark(&w.a, bob, tablet), Some(1));
        let got: Vec<ReceiveOutcome> =
            w.a.pending_outbox(late)
                .unwrap()
                .iter()
                .filter(|b| !before.contains(b))
                .map(|b| w.t.receive(b, "t", late, &mut w.rng).unwrap())
                .collect();
        assert!(got.iter().any(|o| matches!(
            o,
            ReceiveOutcome::Message { text, .. } if text == "while away"
        )));
        // The same bundle again, as a `SyncOp::ContactBundle` from another
        // device of Alice's that got it too: stale now, nothing resent.
        let queued = w.a.pending_outbox(late).unwrap();
        let card = stored_card(&w.a, bob);
        let again = {
            let Core { store, device, .. } = &mut w.a;
            crate::core::contacts::observe_and_resend(
                store, device, bob, &card, &vb, late, &mut w.rng,
            )
            .unwrap()
        };
        assert_eq!(again, Observed::Stale);
        assert_eq!(w.a.pending_outbox(late).unwrap(), queued);
    }

    /// Spec B6: a blocked contact's bundle update is applied, never acked.
    #[test]
    fn blocked_contact_bundle_applied_without_ack() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let bob_dev = p.b.device.public().id();
        p.a.block_contact(&bob, NOW, &mut p.rng).unwrap();
        let at = NOW + WEEK;
        let vb = rotate(&mut p.b, at);
        let acks = acks_queued(&mut p.a, at);
        let pk = bundle_update(&mut p.b, &send::Target::Contact(alice), &vb, at, &mut p.rng);
        assert!(matches!(
            deliver_all(&mut p.a, &pk, at, &mut p.rng),
            ReceiveOutcome::Ignored
        ));
        assert_eq!(mark(&p.a, bob, bob_dev), Some(1));
        assert_eq!(acks_queued(&mut p.a, at), acks);
    }
}

/// Weekly rotation from the foreground app and the spread-out
/// `BundleUpdate` (spec PQ §5.2, §5.6, B6).
mod maintain {
    use super::*;
    use crate::core::contacts::effective_bundle;
    use crate::core::rotation::MAX_BUNDLE_UPDATE_DELAY_SECS;
    use crate::handshake::ring::{KEEP_RETIRED_SECS, ROTATE_AFTER_SECS, load_ring};

    const DAY: u64 = 86_400;
    const WEEK: u64 = ROTATE_AFTER_SECS;

    /// `a` and `x` know each other's card and have each answered the
    /// other: a session both ways.
    fn acquaint(a: &mut Core, x: &mut Core, rng: &mut StdRng) {
        a.add_contact(&x.contact_card("X").unwrap(), None, NOW, rng)
            .unwrap();
        x.add_contact(&a.contact_card("A").unwrap(), None, NOW, rng)
            .unwrap();
        let (fa, fx) = (a.fingerprint(), x.fingerprint());
        for p in a.send_text(&fx, "hi", NOW, rng).unwrap() {
            x.receive(&p.encode(), "t", NOW, rng).unwrap();
        }
        for p in x.send_text(&fa, "yo", NOW, rng).unwrap() {
            a.receive(&p.encode(), "t", NOW, rng).unwrap();
        }
    }

    /// The `BundleUpdate`s waiting in `c`: (recipient fp, device, gen,
    /// not before), ordered by device.
    fn waiting(c: &Core) -> Vec<(Fingerprint, DeviceId, u64, u64)> {
        let mut stmt = c
            .store
            .conn()
            .prepare(
                "SELECT contact_fp, device_id, gen, not_before FROM bundle_sends \
                 ORDER BY device_id",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                Fingerprint(r.get::<_, Vec<u8>>(0)?.try_into().unwrap()),
                DeviceId(r.get::<_, Vec<u8>>(1)?.try_into().unwrap()),
                r.get::<_, i64>(2)? as u64,
                r.get::<_, i64>(3)? as u64,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    /// Packets `c` queued for the device `dev`, whatever they carry.
    fn deliveries_to(c: &Core, dev: DeviceId) -> i64 {
        c.store
            .conn()
            .query_row(
                "SELECT count(*) FROM deliveries WHERE device = ?1",
                [dev.0.as_slice()],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn mark(c: &Core, fp: Fingerprint, dev: DeviceId) -> Option<u64> {
        effective_bundle(&c.store, fp, dev)
            .unwrap()
            .map(|vb| vb.r#gen)
    }

    fn bundle_logs(c: &Core) -> usize {
        c.transparency_log(10_000)
            .unwrap()
            .iter()
            .filter(|(_, e)| matches!(e, TransparencyEvent::BundleUpdated { .. }))
            .count()
    }

    fn dev(c: &Core) -> DeviceId {
        c.device.public().id()
    }

    /// Hands `from`'s whole send queue to `to` at `at`: the outcomes.
    fn deliver_outbox(from: &mut Core, to: &mut Core, at: u64, rng: &mut StdRng) {
        for bytes in from.pending_outbox(at).unwrap() {
            to.receive(&bytes, "t", at, rng).unwrap();
        }
    }

    #[test]
    fn maintain_rotates_and_queues_jittered_updates() {
        let (_d, mut a, t, mut rng) = linked();
        let (_db, mut b) = party("b", 2);
        let (_dc, mut c) = party("c", 3);
        let (_dd, mut d) = party("d", 4);
        let (_de, e) = party("e", 5);
        for x in [&mut b, &mut c, &mut d] {
            acquaint(&mut a, x, &mut rng);
        }
        // A contact without a session: it learns the bundle otherwise.
        a.add_contact(&e.contact_card("E").unwrap(), None, NOW, &mut rng)
            .unwrap();
        let t1 = NOW + WEEK;
        let out = a
            .maintain_prekeys(t1, &mut StdRng::seed_from_u64(9))
            .unwrap();
        assert_eq!(
            out,
            MaintainOutcome {
                rotated: true,
                destroyed: 0
            }
        );
        assert_eq!(load_ring(&a.store).unwrap().current().r#gen, 1);
        let rows = waiting(&a);
        let mut expected = vec![
            (b.fingerprint(), dev(&b)),
            (c.fingerprint(), dev(&c)),
            (d.fingerprint(), dev(&d)),
            (a.fingerprint(), dev(&t)),
        ];
        expected.sort_by_key(|(_, dv)| dv.0);
        assert_eq!(
            rows.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(),
            expected
        );
        assert!(rows.iter().all(|r| r.2 == 1));
        let mut delays: Vec<u64> = rows.iter().map(|r| r.3 - t1).collect();
        assert!(delays.iter().all(|s| *s <= MAX_BUNDLE_UPDATE_DELAY_SECS));
        delays.sort_unstable();
        delays.dedup();
        assert_eq!(delays.len(), 4, "independent delays");
        // Nothing leaves before its own date.
        let first = rows.iter().map(|r| r.3).min().unwrap();
        let before: Vec<i64> = expected
            .iter()
            .map(|(_, dv)| deliveries_to(&a, *dv))
            .collect();
        a.send_due_bundle_updates(first - 1, &mut rng).unwrap();
        assert_eq!(waiting(&a).len(), 4);
        let at = t1 + MAX_BUNDLE_UPDATE_DELAY_SECS;
        a.send_due_bundle_updates(at, &mut rng).unwrap();
        assert!(waiting(&a).is_empty());
        for ((_, dv), n) in expected.iter().zip(before) {
            assert!(deliveries_to(&a, *dv) > n, "nothing for {dv:?}");
        }
        assert_eq!(deliveries_to(&a, dev(&e)), 0);
        // Taken in by the recipient.
        assert_eq!(mark(&b, a.fingerprint(), dev(&a)), Some(0));
        deliver_outbox(&mut a, &mut b, at, &mut rng);
        assert_eq!(mark(&b, a.fingerprint(), dev(&a)), Some(1));
    }

    #[test]
    fn maintain_after_ninety_days_offline() {
        let mut p = pair();
        let mut rng = StdRng::seed_from_u64(5);
        let bob = p.b.device.public().id();
        let w2 = NOW + 2 * WEEK;
        assert!(p.a.maintain_prekeys(NOW + WEEK, &mut rng).unwrap().rotated);
        assert!(p.a.maintain_prekeys(w2, &mut rng).unwrap().rotated);
        p.a.send_due_bundle_updates(w2 + MAX_BUNDLE_UPDATE_DELAY_SECS, &mut rng)
            .unwrap();
        assert!(waiting(&p.a).is_empty());
        let back = w2 + 90 * DAY;
        let sent = deliveries_to(&p.a, bob);
        let out = p.a.maintain_prekeys(back, &mut rng).unwrap();
        assert_eq!(
            out,
            MaintainOutcome {
                rotated: true,
                destroyed: 2
            }
        );
        let ring = load_ring(&p.a.store).unwrap();
        assert_eq!(ring.current().r#gen, 3);
        assert_eq!(ring.retired().len(), 1);
        // One rotation however late, and one update queued.
        let out = p.a.maintain_prekeys(back + 1, &mut rng).unwrap();
        assert_eq!(out, MaintainOutcome::default());
        let rows = waiting(&p.a);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].1, rows[0].2), (bob, 3));
        p.a.send_due_bundle_updates(back + MAX_BUNDLE_UPDATE_DELAY_SECS, &mut rng)
            .unwrap();
        assert_eq!(deliveries_to(&p.a, bob), sent + 1);
    }

    #[test]
    fn maintain_noop_before_seven_days() {
        let mut p = pair();
        let at = NOW + WEEK - 1;
        let queued = p.a.pending_outbox(at).unwrap();
        let out = p.a.maintain_prekeys(at, &mut p.rng).unwrap();
        assert_eq!(out, MaintainOutcome::default());
        let ring = load_ring(&p.a.store).unwrap();
        assert_eq!(ring.current().r#gen, 0);
        assert!(ring.retired().is_empty());
        assert!(waiting(&p.a).is_empty());
        assert_eq!(p.a.pending_outbox(at).unwrap(), queued);
    }

    #[test]
    fn superseded_update_not_sent() {
        let mut p = pair();
        let mut rng = StdRng::seed_from_u64(6);
        let (alice, a_dev) = (p.a.fingerprint(), dev(&p.a));
        p.a.maintain_prekeys(NOW + WEEK, &mut rng).unwrap();
        assert_eq!(waiting(&p.a)[0].2, 1);
        // No sync before the next rotation: generation 2 replaces it.
        let w2 = NOW + 2 * WEEK;
        p.a.maintain_prekeys(w2, &mut rng).unwrap();
        let rows = waiting(&p.a);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].2, 2);
        assert!(rows[0].3 >= w2);
        let at = w2 + MAX_BUNDLE_UPDATE_DELAY_SECS;
        p.a.send_due_bundle_updates(at, &mut rng).unwrap();
        let logs = bundle_logs(&p.b);
        deliver_outbox(&mut p.a, &mut p.b, at, &mut rng);
        assert_eq!(mark(&p.b, alice, a_dev), Some(2));
        assert_eq!(bundle_logs(&p.b), logs + 1, "generation 1 never sent");
    }

    /// Spec B6 (F27).
    #[test]
    fn blocked_contact_gets_no_bundle_update() {
        let (_da, mut a) = party("a", 1);
        let (_db, mut b) = party("b", 2);
        let (_dc, mut c) = party("c", 3);
        let (_dd, mut d) = party("d", 4);
        let mut rng = StdRng::seed_from_u64(7);
        for x in [&mut b, &mut c, &mut d] {
            acquaint(&mut a, x, &mut rng);
        }
        a.block_contact(&c.fingerprint(), NOW, &mut rng).unwrap();
        let t1 = NOW + WEEK;
        a.maintain_prekeys(t1, &mut rng).unwrap();
        let mut recipients: Vec<DeviceId> = waiting(&a).iter().map(|r| r.1).collect();
        recipients.sort_by_key(|dv| dv.0);
        let mut expected = vec![dev(&b), dev(&d)];
        expected.sort_by_key(|dv| dv.0);
        assert_eq!(recipients, expected);
        // Blocked while its update waits: it never leaves.
        a.block_contact(&d.fingerprint(), t1, &mut rng).unwrap();
        let (to_b, to_c, to_d) = (
            deliveries_to(&a, dev(&b)),
            deliveries_to(&a, dev(&c)),
            deliveries_to(&a, dev(&d)),
        );
        a.send_due_bundle_updates(t1 + MAX_BUNDLE_UPDATE_DELAY_SECS, &mut rng)
            .unwrap();
        assert!(waiting(&a).is_empty());
        assert_eq!(deliveries_to(&a, dev(&b)), to_b + 1);
        assert_eq!(deliveries_to(&a, dev(&c)), to_c);
        assert_eq!(deliveries_to(&a, dev(&d)), to_d);
    }

    /// Spec B6: at unblock, my current card and bundle go to the contact.
    #[test]
    fn unblock_sends_current_card_and_bundle() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let (a_dev, b_dev) = (dev(&p.a), dev(&p.b));
        p.a.block_contact(&bob, NOW, &mut p.rng).unwrap();
        let t1 = NOW + WEEK;
        assert!(p.a.maintain_prekeys(t1, &mut p.rng).unwrap().rotated);
        assert!(waiting(&p.a).is_empty());
        let queued = p.a.pending_outbox(t1).unwrap();
        let sent = deliveries_to(&p.a, b_dev);
        p.a.unblock_contact(&bob, t1, &mut p.rng).unwrap();
        assert_eq!(deliveries_to(&p.a, b_dev), sent + 2, "card and bundle");
        // Queued card first: handed over the other way round, the update
        // brings the bundle (`Ignored`), then the card signed anew with
        // the same list is acked as known (`Duplicate`).
        let outcomes: Vec<ReceiveOutcome> =
            p.a.pending_outbox(t1)
                .unwrap()
                .iter()
                .filter(|b| !queued.contains(b))
                .rev()
                .map(|b| p.b.receive(b, "t", t1, &mut p.rng).unwrap())
                .collect();
        assert!(
            matches!(
                outcomes.as_slice(),
                [ReceiveOutcome::Ignored, ReceiveOutcome::Duplicate]
            ),
            "{outcomes:?}"
        );
        assert_eq!(mark(&p.b, alice, a_dev), Some(1));
    }

    /// The `gen` of this device's bundle in the card `c` stores as its own.
    fn stored_own_gen(c: &Core) -> Option<u64> {
        sync::own_card(&c.store)
            .unwrap()
            .and_then(|card| card.bundle_of(&c.device.public()).map(|b| b.r#gen))
    }

    /// Review ruling 1: a rotation with the root at hand signs my card anew
    /// and stores it; with the root locked the stored card is the current
    /// one, and the maintenance still succeeds.
    #[test]
    fn rotation_refreshes_stored_card_when_unlocked() {
        let mut p = pair();
        assert!(
            p.a.maintain_prekeys(NOW + WEEK, &mut p.rng)
                .unwrap()
                .rotated
        );
        assert_eq!(stored_own_gen(&p.a), Some(1));
        let card = p.a.current_card().unwrap();
        assert_eq!(card.bundle_of(&p.a.device.public()).unwrap().r#gen, 1);
    }

    #[test]
    fn locked_root_current_card_is_the_stored_one() {
        let mut p = pair();
        p.a.current_card().unwrap();
        assert_eq!(stored_own_gen(&p.a), Some(0));
        p.a.protect_root(&[9; 32]).unwrap();
        p.a.lock_root().unwrap();
        assert!(
            p.a.maintain_prekeys(NOW + WEEK, &mut p.rng)
                .unwrap()
                .rotated
        );
        assert_eq!(stored_own_gen(&p.a), Some(0));
        let card = p.a.current_card().unwrap();
        assert_eq!(card.bundle_of(&p.a.device.public()).unwrap().r#gen, 0);
    }

    /// Review ruling 3: a row that cannot be sent is dropped alone; the
    /// others still leave.
    #[test]
    fn failing_row_does_not_block_the_others() {
        let mut p = pair();
        let b_dev = dev(&p.b);
        let t1 = NOW + WEEK;
        p.a.maintain_prekeys(t1, &mut p.rng).unwrap();
        // Unreadable, and due first.
        p.a.store
            .conn()
            .execute(
                "INSERT INTO bundle_sends(contact_fp, device_id, gen, not_before) \
                 VALUES (x'010203', x'0405', 1, 0)",
                [],
            )
            .unwrap();
        let sent = deliveries_to(&p.a, b_dev);
        let dropped =
            p.a.send_due_bundle_updates(t1 + MAX_BUNDLE_UPDATE_DELAY_SECS, &mut p.rng)
                .unwrap();
        assert_eq!(dropped, 1);
        assert_eq!(deliveries_to(&p.a, b_dev), sent + 1);
        assert!(waiting(&p.a).is_empty());
    }

    #[test]
    fn existing_session_survives_rotation() {
        let mut p = pair();
        let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
        let talk = |p: &mut Pair, at: u64| {
            for (from_a, text) in [(true, "from a"), (false, "from b")] {
                let (from, to, fp) = if from_a {
                    (&mut p.a, &mut p.b, bob)
                } else {
                    (&mut p.b, &mut p.a, alice)
                };
                let sent = from.send_text(&fp, text, at, &mut p.rng).unwrap();
                assert_eq!(sent.len(), 1);
                assert!(matches!(
                    parse_wire(&sent[0].payload).unwrap(),
                    Wire::Normal { .. }
                ));
                assert!(matches!(
                    to.receive(&sent[0].encode(), "t", at, &mut p.rng).unwrap(),
                    ReceiveOutcome::Message { .. }
                ));
            }
        };
        let t1 = NOW + WEEK;
        assert!(p.a.maintain_prekeys(t1, &mut p.rng).unwrap().rotated);
        assert!(p.b.maintain_prekeys(t1, &mut p.rng).unwrap().rotated);
        talk(&mut p, t1);
        // Generation 0 destroyed on both sides: the sessions do not need it.
        let late = t1 + KEEP_RETIRED_SECS;
        assert_eq!(p.a.maintain_prekeys(late, &mut p.rng).unwrap().destroyed, 1);
        assert_eq!(p.b.maintain_prekeys(late, &mut p.rng).unwrap().destroyed, 1);
        talk(&mut p, late);
    }
}

/// A device is its full `DeviceId (sig, dh)`, never its X25519 key alone
/// (spec B4; F3, F31, F48).
mod device_identity {
    use super::*;
    use crate::crypto::labels;

    /// `m`'s card with one more device, `extra`, whose proof of possession
    /// `proof_by` signs (its signing key must be `extra.sig`), with the key
    /// packet `bundle` for it.
    pub(super) fn card_listing(
        m: &mut Core,
        extra: DevicePublic,
        proof_by: &DeviceKeys,
        bundle: VersionedBundle,
    ) -> ContactCard {
        let root = m.root.take().unwrap();
        let bytes = postcard::to_allocvec(&(root.public(), extra, "tel", NOW)).unwrap();
        let proof = proof_by.sign(labels::DEVICE_POSSESSION, &bytes);
        let cert = DeviceCertificate::issue_with_proof(&root, extra, "tel", NOW, proof).unwrap();
        let mut certs = m.devices.certs.clone();
        certs.push(cert);
        let list = DeviceList::sign(&root, m.devices.version + 1, certs).unwrap();
        let bundles = vec![m.own_bundle(&m.store).unwrap(), bundle];
        let card = ContactCard::sign(
            &root,
            "Mallory",
            list,
            bundles,
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        card.verify().unwrap();
        m.root = Some(root);
        stamped(card)
    }

    /// Mallory's card listing, besides her own device, a device of hers
    /// that pairs her signing key with `victim`'s X25519 key.
    fn mixed_with(m: &mut Core, victim: &DevicePublic, rng: &mut StdRng) -> ContactCard {
        let keys = DeviceKeys::generate(rng);
        let extra = DevicePublic {
            sig: keys.public().sig,
            dh: victim.dh,
        };
        let mut b = PrekeySecrets::generate(rng, 0).bundle(&keys, false);
        b.device = extra;
        b.sig = keys.sign(labels::PREKEYS, &b.signed_bytes());
        card_listing(m, extra, &keys, VersionedBundle::sign(&keys, b, 0, NOW))
    }

    #[test]
    fn card_listing_third_party_dh_does_not_lock_them_out() {
        let (_db, mut b) = party("b", 2);
        let (_dv, mut v) = party("v", 3);
        let mut rng = StdRng::seed_from_u64(20);
        let bob = b.fingerprint();
        let victor = v.fingerprint();
        // Mallory, already a contact of Bob's, lists Victor's X25519 key.
        let mallory = mixed_card(&v.device.public(), None, &mut rng);
        b.add_contact(&mallory, Some("mallory"), NOW, &mut rng)
            .unwrap();
        // Victor's own card is still added.
        b.add_contact(
            &v.contact_card("Victor").unwrap(),
            Some("victor"),
            NOW,
            &mut rng,
        )
        .unwrap();
        // Victor's Initials reach Bob as Victor's.
        v.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
            .unwrap();
        let p = v.send_text(&bob, "from Victor", NOW, &mut rng).unwrap();
        assert!(matches!(
            b.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap(),
            ReceiveOutcome::Message { .. }
        ));
        assert_eq!(texts_with(&b, victor, NOW), ["from Victor"]);
        assert!(texts_with(&b, mallory.fingerprint(), NOW).is_empty());

        // The other order: Victor a contact first, then Mallory's card.
        let (_dc, mut c) = party("c", 4);
        c.add_contact(
            &v.contact_card("Victor").unwrap(),
            Some("victor"),
            NOW,
            &mut rng,
        )
        .unwrap();
        let mallory = mixed_card(&v.device.public(), None, &mut rng);
        c.add_contact(&mallory, Some("mallory"), NOW, &mut rng)
            .unwrap();
        v.add_contact(
            &c.contact_card("Carol").unwrap(),
            Some("carol"),
            NOW,
            &mut rng,
        )
        .unwrap();
        let p = v
            .send_text(&c.fingerprint(), "to Carol", NOW, &mut rng)
            .unwrap();
        assert!(matches!(
            c.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap(),
            ReceiveOutcome::Message { .. }
        ));
        assert_eq!(texts_with(&c, victor, NOW), ["to Carol"]);
        assert!(texts_with(&c, mallory.fingerprint(), NOW).is_empty());
    }

    /// Victor wrote to Bob without an invite (his packet waits in the
    /// queue of unknown senders); Mallory's request card lists his X25519
    /// key. Returns Bob, Victor, Victor's queued packet and Mallory's
    /// fingerprint, her request pending at Bob.
    fn victim_queued_and_mixed_request(
        rng: &mut StdRng,
    ) -> ((TempDir, Core), (TempDir, Core), Packet, Fingerprint) {
        let (db, mut b) = party("b", 2);
        let (dv, mut v) = party("v", 3);
        let (_dm, mut m) = party("m", 5);
        let bob = b.fingerprint();
        v.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, rng)
            .unwrap();
        let queued = v.send_text(&bob, "queued", NOW, rng).unwrap().remove(0);
        assert_eq!(
            reason(b.receive(&queued.encode(), "t", NOW, rng).unwrap()),
            R_UNKNOWN_SENDER
        );
        assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
        m.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, rng)
            .unwrap();
        let card = mixed_with(&mut m, &v.device.public(), rng);
        let invite = sealed_invite(&mut m, bob, card, 1, rng);
        let (mallory, _, _) = request_outcome(invite.deliver(&mut b, NOW + 1, rng));
        assert_eq!(mallory, m.fingerprint());
        // Her request did not take Victor's packet.
        assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
        ((db, b), (dv, v), queued, mallory)
    }

    #[test]
    fn refused_request_does_not_drop_victims_queue() {
        let mut rng = StdRng::seed_from_u64(21);
        let ((_db, mut b), (_dv, v), queued, mallory) = victim_queued_and_mixed_request(&mut rng);
        b.refuse_request(&mallory, NOW + 2, &mut rng).unwrap();
        assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
        assert!(!b.store.is_seen(queued.id).unwrap());
        // Victor's card replays his packet.
        let victor = v.fingerprint();
        b.add_contact(&v.contact_card("Victor").unwrap(), None, NOW + 3, &mut rng)
            .unwrap();
        assert_eq!(texts_with(&b, victor, NOW + 3), ["queued"]);
    }

    #[test]
    fn blocked_request_does_not_drop_victims_queue() {
        let mut rng = StdRng::seed_from_u64(22);
        let ((_db, mut b), (_dv, v), queued, mallory) = victim_queued_and_mixed_request(&mut rng);
        b.block_request(&mallory, NOW + 2, &mut rng).unwrap();
        assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
        assert!(!b.store.is_seen(queued.id).unwrap());
        let victor = v.fingerprint();
        b.add_contact(&v.contact_card("Victor").unwrap(), None, NOW + 3, &mut rng)
            .unwrap();
        assert_eq!(texts_with(&b, victor, NOW + 3), ["queued"]);
    }

    #[test]
    fn accepted_mixed_request_does_not_take_victims_queue() {
        let mut rng = StdRng::seed_from_u64(23);
        let ((_db, mut b), (_dv, v), queued, mallory) = victim_queued_and_mixed_request(&mut rng);
        b.accept_request(&mallory, None, NOW + 2, &mut rng).unwrap();
        // Victor's packet stays his: not attached to Mallory, nor lost.
        assert_eq!(requests::count_unknown(&b.store).unwrap(), 1);
        assert!(!b.store.is_seen(queued.id).unwrap());
        let victor = v.fingerprint();
        b.add_contact(&v.contact_card("Victor").unwrap(), None, NOW + 3, &mut rng)
            .unwrap();
        assert_eq!(texts_with(&b, victor, NOW + 3), ["queued"]);
        assert!(texts_with(&b, mallory, NOW + 3).is_empty());
    }

    #[test]
    fn same_device_under_two_contacts_is_ambiguous() {
        // Defense in depth: a card listing Alice's very device stored
        // under another contact (checks bypassed): her Initial is
        // attributed to neither.
        let (_da, mut a) = party("a", 1);
        let (_db, mut b) = party("b", 2);
        let (_dm, mut m) = party("m", 5);
        let mut rng = StdRng::seed_from_u64(25);
        a.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, &mut rng)
            .unwrap();
        b.add_contact(&a.contact_card("Alice").unwrap(), None, NOW, &mut rng)
            .unwrap();
        let bundle = a.own_bundle(&a.store).unwrap();
        let card = card_listing(&mut m, a.device.public(), &a.device, bundle);
        b.store
            .upsert_contact(card.fingerprint(), &card.encode(), "mallory", false, 0)
            .unwrap();
        let p = a
            .send_text(&b.fingerprint(), "from Alice", NOW, &mut rng)
            .unwrap();
        assert_eq!(
            reason(b.receive(&p[0].encode(), "t", NOW, &mut rng).unwrap()),
            R_AMBIGUOUS_SENDER
        );
        assert!(texts_with(&b, a.fingerprint(), NOW).is_empty());
        assert!(texts_with(&b, card.fingerprint(), NOW).is_empty());
    }

    #[test]
    fn same_device_id_still_conflicts_and_names_holder() {
        // Victor's very device, its possession proven for a second identity
        // (the same device holding two accounts): a real conflict.
        let (_db, mut b) = party("b", 2);
        let (_dv, v) = party("v", 3);
        let (_dm, mut m) = party("m", 5);
        let mut rng = StdRng::seed_from_u64(24);
        let victor = v.fingerprint();
        b.add_contact(
            &v.contact_card("Victor").unwrap(),
            Some("victor"),
            NOW,
            &mut rng,
        )
        .unwrap();
        let card = card_listing(
            &mut m,
            v.device.public(),
            &v.device,
            v.own_bundle(&v.store).unwrap(),
        );
        assert_eq!(
            b.add_contact(&card, Some("mallory"), NOW, &mut rng),
            Err(CoreError::DeviceTaken { by: victor })
        );
        assert_eq!(b.contacts().unwrap().len(), 1);
        // The same through a request that would be accepted.
        let (_dc, mut c) = party("c", 4);
        let carol = c.fingerprint();
        m.add_contact(&c.contact_card("Carol").unwrap(), None, NOW, &mut rng)
            .unwrap();
        let invite = sealed_invite(&mut m, carol, card.clone(), 1, &mut rng);
        let (mallory, _, _) = request_outcome(invite.deliver(&mut c, NOW, &mut rng));
        c.add_contact(&v.contact_card("Victor").unwrap(), None, NOW + 1, &mut rng)
            .unwrap();
        assert_eq!(
            c.accept_request(&mallory, None, NOW + 2, &mut rng).err(),
            Some(CoreError::DeviceTaken { by: victor })
        );
        assert!(c.store.get_contact(mallory).unwrap().is_none());
        assert!(requests::get_request(&c.store, mallory).unwrap().is_some());
    }
}

/// Spec B6 and B8 (F20, F22, F27): a blocked contact gets nothing from a
/// card it sends, my new card skips it, and a full list of requests makes
/// room for a new sender and says so.
mod blocked_and_full {
    use super::*;
    use crate::core::requests::{RequestOverflow, RequestRow};
    use crate::transparency::RequestResolution;

    /// Alice (A, T1, T2 linked) and Bob, contacts of each other. Bob
    /// stored the card `[A, T1]` of version `base`, sent her a text
    /// (sessions with A and T1), then blocked her, and keeps a card of his
    /// own (`current_card`). Also returns the root and Alice's three
    /// devices' certificates and bundles, to sign her later cards.
    struct Blocked {
        _d: TempDir,
        _db: TempDir,
        a: Core,
        b: Core,
        certs: Vec<DeviceCertificate>,
        bundles: Vec<VersionedBundle>,
        rng: StdRng,
    }

    impl Blocked {
        fn card(&mut self, version: u64, which: &[usize]) -> ContactCard {
            let root = self.a.root.take().unwrap();
            let certs = which.iter().map(|&i| self.certs[i].clone()).collect();
            let list = DeviceList::sign(&root, version, certs).unwrap();
            let card = card_for(&root, list, &self.bundles, None);
            self.a.root = Some(root);
            card
        }
    }

    fn blocked() -> Blocked {
        let (d, a, t1, t2, mut rng) = linked_twice();
        let (db, b) = party("b", 5);
        let alice = a.fingerprint();
        let ids = [a.device.public(), t1.device.public(), t2.device.public()];
        let certs: Vec<DeviceCertificate> = ids
            .iter()
            .map(|id| {
                a.devices
                    .certs
                    .iter()
                    .find(|c| c.device == *id)
                    .unwrap()
                    .clone()
            })
            .collect();
        let bundles = all_bundles(&a);
        let mut w = Blocked {
            _d: d,
            _db: db,
            a,
            b,
            certs,
            bundles,
            rng: StdRng::seed_from_u64(0),
        };
        let first = w.card(100, &[0, 1]);
        w.b.add_contact(&first, Some("alice"), NOW, &mut rng)
            .unwrap();
        w.a.add_contact(
            &w.b.contact_card("Bob").unwrap(),
            Some("bob"),
            NOW,
            &mut rng,
        )
        .unwrap();
        w.b.send_text(&alice, "hi", NOW, &mut rng).unwrap();
        let t1_id = t1.device.public().id();
        assert!(!w.b.store.sessions_for(alice, t1_id).unwrap().is_empty());
        w.b.block_contact(&alice, NOW, &mut rng).unwrap();
        w.b.current_card().unwrap();
        assert!(sync::own_card(&w.b.store).unwrap().is_some());
        w.rng = rng;
        w
    }

    /// F20: no card from a blocked contact, newer, known or of my own, is
    /// acked, and none makes me send anything to it (my card to its new
    /// device, its card to its revoked one).
    #[test]
    fn blocked_card_update_not_acked() {
        let mut w = blocked();
        let (alice, bob) = (w.a.fingerprint(), w.b.fingerprint());
        let queued = w.b.pending_outbox(NOW).unwrap();
        // A newer card adding T2: applied.
        let added = w.card(101, &[0, 1, 2]);
        let p = card_update(&mut w.a, bob, added.clone(), &mut w.rng);
        assert!(matches!(
            w.b.receive(&p.encode(), "t", NOW, &mut w.rng).unwrap(),
            ReceiveOutcome::CardUpdated { .. }
        ));
        assert_eq!(stored_card(&w.b, alice), added);
        assert_eq!(w.b.pending_outbox(NOW).unwrap(), queued, "added device");
        // A newer card dropping T1: applied.
        let dropped = w.card(102, &[0, 2]);
        let p = card_update(&mut w.a, bob, dropped.clone(), &mut w.rng);
        assert!(matches!(
            w.b.receive(&p.encode(), "t", NOW, &mut w.rng).unwrap(),
            ReceiveOutcome::CardUpdated { .. }
        ));
        assert_eq!(stored_card(&w.b, alice), dropped);
        assert_eq!(w.b.pending_outbox(NOW).unwrap(), queued, "revoked device");
        // The same card again, then my own card relayed: no ack.
        let mine = w.b.contact_card("Bob").unwrap();
        for (card, why) in [(dropped, "known card"), (mine, "my own card")] {
            let p = card_update(&mut w.a, bob, card, &mut w.rng);
            assert!(
                matches!(
                    w.b.receive(&p.encode(), "t", NOW, &mut w.rng).unwrap(),
                    ReceiveOutcome::Duplicate
                ),
                "{why}"
            );
            assert_eq!(w.b.pending_outbox(NOW).unwrap(), queued, "{why}");
        }
    }

    /// F27: linking a device sends my new card to my contacts, the blocked
    /// one apart.
    #[test]
    fn card_update_skips_blocked() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(78);
        let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
        let (mut b, _) = Core::create(&dir.path().join("b"), &[4; 32], "b", NOW, &mut rng).unwrap();
        let (mut c, _) = Core::create(&dir.path().join("c"), &[5; 32], "c", NOW, &mut rng).unwrap();
        let card = a.contact_card("Alice").unwrap();
        for x in [&mut b, &mut c] {
            x.add_contact(&card, Some("alice"), NOW, &mut rng).unwrap();
            a.add_contact(&x.contact_card("X").unwrap(), None, NOW, &mut rng)
                .unwrap();
        }
        a.block_contact(&c.fingerprint(), NOW, &mut rng).unwrap();
        let offer = a.link_offer(NOW, &mut rng).unwrap();
        let (mut t, req) =
            Core::begin_link(&dir.path().join("t"), &[2; 32], &offer, "t", NOW, &mut rng).unwrap();
        let out = a.link_device(&req, false, NOW, &mut rng).unwrap();
        t.finish_link(&out.bundle, None, NOW).unwrap();
        assert_eq!(out.packets.len(), 1, "Bob's only");
        assert!(matches!(
            b.receive(&out.packets[0].encode(), "t", NOW, &mut rng)
                .unwrap(),
            ReceiveOutcome::CardUpdated { .. }
        ));
    }

    /// A request row that no packet backs, for `n`, shown in the list
    /// already (`unseen` cleared, as `mark_requests_seen` leaves it).
    fn row(n: u32, last_seen: u64, hidden: bool) -> RequestRow {
        let mut fp = [0xee; 32];
        fp[..4].copy_from_slice(&n.to_be_bytes());
        RequestRow {
            fp: Fingerprint(fp),
            card: vec![1],
            display_name: format!("r{n}"),
            first_seen: last_seen,
            last_seen,
            invite_count: 1,
            hidden,
            unseen: false,
            last_notified: None,
        }
    }

    /// Fills the list with `rows`, the user having opened the request page
    /// of those `opened` says.
    fn fill(c: &mut Core, rows: impl Fn(u32) -> RequestRow, opened: impl Fn(u32) -> bool) {
        for n in 0..requests::MAX_PENDING_REQUESTS {
            let r = rows(n);
            requests::upsert_request(&c.store, &r).unwrap();
            if opened(n) {
                c.mark_request_opened(&r.fp).unwrap();
            }
        }
    }

    fn has(c: &Core, r: &RequestRow) -> bool {
        requests::get_request(&c.store, r.fp).unwrap().is_some()
    }

    /// Someone new who knows Bob's card and invites him.
    fn stranger(b: &Core, name: &str, seed: u8, rng: &mut StdRng) -> (TempDir, Core) {
        let (d, mut x) = party(name, seed);
        x.add_contact(&b.contact_card("Bob").unwrap(), None, NOW, rng)
            .unwrap();
        (d, x)
    }

    fn overflow(evicted: u32, ignored: u32) -> RequestOverflow {
        RequestOverflow { evicted, ignored }
    }

    fn evictions(c: &Core) -> usize {
        c.transparency_log(10_000)
            .unwrap()
            .iter()
            .filter(|(_, e)| {
                matches!(
                    e,
                    TransparencyEvent::ContactRequestResolved {
                        how: RequestResolution::Evicted,
                        ..
                    }
                )
            })
            .count()
    }

    /// F22: the list full of requests never opened, a new sender's request
    /// takes the place of the oldest of them, hidden ones first; an opened
    /// one stays, however old.
    #[test]
    fn full_list_evicts_oldest_unopened() {
        let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
        let (alice, bob) = (a.fingerprint(), b.fingerprint());
        // 0: opened, the oldest; 1..48: visible, never opened; 48, 49:
        // hidden, never opened, the newest.
        let at = |n: u32| NOW - 1_000 + u64::from(n);
        let rows = |n: u32| row(n, at(n), n >= 48);
        fill(&mut b, rows, |n| n == 0);
        let got = invite_one(&mut a, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng);
        assert_eq!(request_outcome(got).0, alice);
        let shown = b.requests().unwrap();
        assert!(shown.iter().any(|r| r.fingerprint == alice && !r.hidden));
        assert_eq!(requests::count_requests(&b.store).unwrap(), 50);
        assert!(!has(&b, &rows(48)) && has(&b, &rows(49)));
        assert_eq!(b.request_overflow().unwrap(), overflow(1, 0));
        assert_eq!(evictions(&b), 1);
        // The other hidden one, then the oldest visible never opened.
        let (_dc, mut c) = stranger(&b, "c", 3, &mut rng);
        request_outcome(invite_one(&mut c, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng));
        assert!(!has(&b, &rows(49)) && has(&b, &rows(1)));
        let (_dd, mut d) = stranger(&b, "d", 4, &mut rng);
        request_outcome(invite_one(&mut d, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng));
        assert!(!has(&b, &rows(1)) && has(&b, &rows(0)) && has(&b, &rows(2)));
        assert_eq!(requests::count_requests(&b.store).unwrap(), 50);
        assert_eq!(b.request_overflow().unwrap(), overflow(3, 0));
        assert_eq!(evictions(&b), 3);
    }

    /// Seeing the Invitations list (`mark_requests_seen`) opens no request:
    /// a list full of requests only seen there still makes room.
    #[test]
    fn requests_seen_alone_do_not_protect() {
        let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
        let (alice, bob) = (a.fingerprint(), b.fingerprint());
        let rows = |n: u32| row(n, NOW - 1_000 + u64::from(n), false);
        fill(&mut b, rows, |_| false);
        b.mark_requests_seen().unwrap();
        let got = invite_one(&mut a, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng);
        assert_eq!(request_outcome(got).0, alice);
        assert!(!has(&b, &rows(0)));
        assert_eq!(b.request_overflow().unwrap(), overflow(1, 0));
    }

    /// An opened request stays opened when its sender writes again: a new
    /// packet never makes it "never opened".
    #[test]
    fn opened_request_resent_survives_eviction() {
        let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
        let (alice, bob) = (a.fingerprint(), b.fingerprint());
        request_outcome(invite_one(&mut a, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng));
        b.mark_request_opened(&alice).unwrap();
        // Alice's first, then 49 opened ones.
        for n in 0..requests::MAX_PENDING_REQUESTS - 1 {
            let r = row(n, NOW + 1, false);
            requests::upsert_request(&b.store, &r).unwrap();
            b.mark_request_opened(&r.fp).unwrap();
        }
        let later = NOW + 2 * requests::INVITE_INTERVAL_SECS;
        let got = invite_one(&mut a, bob, later, &mut rng).deliver(&mut b, later, &mut rng);
        assert_eq!(request_outcome(got), (alice, true, true));
        let (_dc, mut c) = stranger(&b, "c", 3, &mut rng);
        let got = invite_one(&mut c, bob, later, &mut rng).deliver(&mut b, later, &mut rng);
        assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
        assert!(requests::get_request(&b.store, alice).unwrap().is_some());
        assert_eq!(b.request_overflow().unwrap(), overflow(0, 1));
        // No request: `UnknownContact`.
        assert_eq!(
            b.mark_request_opened(&Fingerprint([3; 32])).err(),
            Some(CoreError::UnknownContact)
        );
    }

    /// F22: every request opened, a new sender is ignored, and counted.
    #[test]
    fn full_list_of_opened_ignores_and_counts() {
        let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
        let (alice, bob) = (a.fingerprint(), b.fingerprint());
        fill(
            &mut b,
            |n| row(n, NOW - 1_000 + u64::from(n), n % 2 == 0),
            |_| true,
        );
        let got = invite_one(&mut a, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng);
        assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
        assert!(requests::get_request(&b.store, alice).unwrap().is_none());
        assert_eq!(requests::count_requests(&b.store).unwrap(), 50);
        assert_eq!(b.request_overflow().unwrap(), overflow(0, 1));
        let (_dc, mut c) = stranger(&b, "c", 3, &mut rng);
        let got = invite_one(&mut c, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng);
        assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
        assert_eq!(b.request_overflow().unwrap(), overflow(0, 2));
        assert_eq!(evictions(&b), 0);
    }

    /// The Invitations screen takes both counts: returned, then back to
    /// zero, in one step.
    #[test]
    fn overflow_ack_resets() {
        let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
        let (alice, bob) = (a.fingerprint(), b.fingerprint());
        assert_eq!(b.take_request_overflow().unwrap(), overflow(0, 0));
        // One never opened: Alice takes its place; Carol finds no room.
        fill(&mut b, |n| row(n, NOW - 1_000, false), |n| n != 7);
        request_outcome(invite_one(&mut a, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng));
        b.mark_request_opened(&alice).unwrap();
        let (_dc, mut c) = stranger(&b, "c", 3, &mut rng);
        let got = invite_one(&mut c, bob, NOW, &mut rng).deliver(&mut b, NOW, &mut rng);
        assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
        assert_eq!(b.take_request_overflow().unwrap(), overflow(1, 1));
        assert_eq!(b.request_overflow().unwrap(), overflow(0, 0));
        assert_eq!(b.take_request_overflow().unwrap(), overflow(0, 0));
    }
}

// --- Automatic resends: message candidates and guards.

/// Candidates of `c` at `now`, as `(body, lost_only, capped)`.
fn auto_candidates(c: &Core, contact: &Fingerprint, now: u64) -> Vec<(String, bool, bool)> {
    let rows = c.messages_with(contact, NOW).unwrap();
    auto_resend::message_candidates(&c.store, now)
        .unwrap()
        .into_iter()
        .map(|k| {
            assert_eq!(k.contact, *contact);
            let body = rows.iter().find(|m| m.id == k.row_id).unwrap().body.clone();
            (body, k.lost_only, k.capped)
        })
        .collect()
}

/// End of the wait for a delivery sealed at `sealed_at`: its packet expired
/// and no node can hold its ack any more.
fn lost_from(sealed_at: u64) -> u64 {
    sealed_at + DEFAULT_TTL_SECS + ACK_GRACE_SECS
}

/// A time when a delivery sealed at `NOW` is lost: out of the send queue
/// (past its expiry plus the ack grace) and past `lost_from(NOW)`.
const LOST: u64 = NOW + DEFAULT_TTL_SECS + ACK_GRACE_SECS + 1;

/// `text` sent by Alice at `NOW` and deposited, then let go from her send
/// queue without a verdict (still `OnNetwork`) at `LOST`.
fn send_lost(p: &mut Pair, text: &str) -> Packet {
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, text, NOW, &mut p.rng).unwrap();
    p.a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    p.a.expire_due(LOST).unwrap();
    assert_eq!(outbox_row(&p.a, sent[0].id), None);
    assert_eq!(status_of(&p.a, &bob, text), MessageStatus::OnNetwork);
    sent[0].clone()
}

#[test]
fn auto_candidates_include_not_delivered() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "never left", NOW, &mut p.rng).unwrap();
    let expiry = u64::from(sent[0].expires_at);
    assert!(auto_candidates(&p.a, &bob, expiry + 1).is_empty());
    p.a.expire_due(expiry + 1).unwrap();
    assert_eq!(
        status_of(&p.a, &bob, "never left"),
        MessageStatus::NotDelivered
    );
    assert_eq!(
        auto_candidates(&p.a, &bob, expiry + 1),
        vec![("never left".to_string(), false, false)]
    );
}

/// A message still uploading its attachments was never sealed: neither the
/// automatic pass nor a manual Retry sends it (whatever its deliveries).
#[test]
fn uploading_message_is_never_retried() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "uploading", NOW, &mut p.rng).unwrap();
    let expiry = u64::from(sent[0].expires_at);
    p.a.expire_due(expiry + 1).unwrap();
    let row = row_of(&p.a, &bob, "uploading");
    p.a.store
        .conn()
        .execute(
            "UPDATE messages SET status = ?1 WHERE id = ?2",
            rusqlite::params![MessageStatus::Uploading as i64, row],
        )
        .unwrap();
    assert!(auto_candidates(&p.a, &bob, expiry + 1).is_empty());
    assert_eq!(
        p.a.retry_message(row, expiry + 1, NetKind::Wifi, &mut p.rng)
            .err(),
        Some(CoreError::NothingToRetry)
    );
    assert_eq!(
        p.a.retry_all(&bob, expiry + 1, NetKind::Wifi, &mut p.rng),
        Ok(crate::core::RetryAllReport::default())
    );
    assert_eq!(status_of(&p.a, &bob, "uploading"), MessageStatus::Uploading);
}

#[test]
fn auto_candidates_include_lost_without_verdict() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    // Sealed between two expiry steps: its packet expires before the wait
    // counted from its sealing is over.
    let sealed = NOW + 300;
    let sent = p.a.send_text(&bob, "lost", sealed, &mut p.rng).unwrap();
    p.a.record_deposit(sent[0].id, NODE, sealed + 1).unwrap();
    let gone = u64::from(sent[0].expires_at) + ACK_GRACE_SECS + 1;
    assert!(gone < lost_from(sealed));
    p.a.expire_due(gone).unwrap();
    assert_eq!(outbox_row(&p.a, sent[0].id), None);
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::OnNetwork);
    // Out of the queue, but not lost before that wait is over.
    assert!(auto_candidates(&p.a, &bob, lost_from(sealed) - 1).is_empty());
    assert_eq!(
        auto_candidates(&p.a, &bob, lost_from(sealed)),
        vec![("lost".to_string(), true, false)]
    );
}

#[test]
fn auto_candidates_lost_waits_for_the_queue() {
    // Still in the send queue (the verdict may come): not lost, whatever
    // the time.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "awaiting", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    assert!(outbox_row(&p.a, sent[0].id).is_some());
    assert!(auto_candidates(&p.a, &bob, LOST).is_empty());
}

#[test]
fn auto_candidates_skip_received_blocked_removed_ephemeral_rescued() {
    // Received: its ack came, then its packet left the queue.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "received", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    let ack = ack_from(&mut p.b, &sent[0], &mut p.rng).unwrap();
    p.a.receive(&ack.encode(), "t", NOW + 2, &mut p.rng)
        .unwrap();
    p.a.expire_due(LOST).unwrap();
    assert_eq!(status_of(&p.a, &bob, "received"), MessageStatus::Received);
    assert!(auto_candidates(&p.a, &bob, LOST).is_empty());

    // Blocked contact: a lost message and a failed one.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    send_lost(&mut p, "to blocked");
    let failed = p.a.send_text(&bob, "failed", NOW, &mut p.rng).unwrap();
    p.a.expire_due(u64::from(failed[0].expires_at) + 1).unwrap();
    assert_eq!(auto_candidates(&p.a, &bob, LOST).len(), 2);
    p.a.block_contact(&bob, NOW, &mut p.rng).unwrap();
    assert!(auto_candidates(&p.a, &bob, LOST).is_empty());

    // Removed contact: its history is kept, nothing goes.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    send_lost(&mut p, "to removed");
    assert_eq!(auto_candidates(&p.a, &bob, LOST).len(), 1);
    p.a.remove_contact(&bob, NOW, &mut p.rng).unwrap();
    assert!(has_message(&p.a, &bob, "to removed"));
    assert!(auto_candidates(&p.a, &bob, LOST).is_empty());

    // Ephemeral past its `expire_at`: its longest delay ends with its
    // packet, so it is due once it failed.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent =
        p.a.send_message(
            &bob,
            "ephemeral",
            None,
            Some(crate::content::MAX_TTL_SECS),
            NOW,
            &mut p.rng,
        )
        .unwrap();
    let expiry = u64::from(sent[0].expires_at);
    p.a.expire_due(expiry + 1).unwrap();
    assert_eq!(
        status_of(&p.a, &bob, "ephemeral"),
        MessageStatus::NotDelivered
    );
    assert!(auto_candidates(&p.a, &bob, expiry + 1).is_empty());
    // The same row without a due date is listed.
    p.a.store
        .conn()
        .execute(
            "UPDATE messages SET expire_at = NULL WHERE ttl_secs IS NOT NULL",
            [],
        )
        .unwrap();
    assert_eq!(
        auto_candidates(&p.a, &bob, expiry + 1),
        vec![("ephemeral".to_string(), false, false)]
    );

    // Rescued: its delivery failed, a rescue packet carries it.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "rescued", NOW, &mut p.rng).unwrap();
    let mid = message_id_of(&p.a, &bob, "rescued");
    let expiry = u64::from(sent[0].expires_at);
    p.a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    put_rescue(&mut p.a, bob, 0x51, &[mid], expiry + 86_400, &sent[0]);
    assert!(p.a.confirm_expired(sent[0].id, expiry + 1).unwrap());
    assert_eq!(delivery_state(&p.a, sent[0].id).0, 5);
    assert_eq!(status_of(&p.a, &bob, "rescued"), MessageStatus::Rescued);
    assert!(auto_candidates(&p.a, &bob, expiry + 1).is_empty());
}

#[test]
fn auto_candidates_skip_what_failed_before_a_readd_or_an_unblock() {
    // Removed, then added again: what failed before stays as it was.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let card = p.b.contact_card("Bob").unwrap();
    send_lost(&mut p, "lost before");
    let failed =
        p.a.send_text(&bob, "failed before", NOW, &mut p.rng)
            .unwrap();
    p.a.expire_due(u64::from(failed[0].expires_at) + 1).unwrap();
    assert_eq!(auto_candidates(&p.a, &bob, LOST).len(), 2);
    p.a.remove_contact(&bob, LOST, &mut p.rng).unwrap();
    p.a.add_contact(&card, Some("bob"), LOST + 1, &mut p.rng)
        .unwrap();
    assert!(auto_candidates(&p.a, &bob, LOST + 2).is_empty());
    // Blocked, then unblocked: likewise.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    send_lost(&mut p, "lost before");
    let failed =
        p.a.send_text(&bob, "failed before", NOW, &mut p.rng)
            .unwrap();
    p.a.expire_due(u64::from(failed[0].expires_at) + 1).unwrap();
    p.a.block_contact(&bob, LOST, &mut p.rng).unwrap();
    p.a.unblock_contact(&bob, LOST + 1, &mut p.rng).unwrap();
    assert!(auto_candidates(&p.a, &bob, LOST + 2).is_empty());
    // A message sent after the unblock goes again as usual.
    let after = p.a.send_text(&bob, "after", LOST + 2, &mut p.rng).unwrap();
    let at = u64::from(after[0].expires_at) + 1;
    p.a.expire_due(at).unwrap();
    assert_eq!(
        auto_candidates(&p.a, &bob, at),
        vec![("after".to_string(), false, false)]
    );
}

#[test]
fn auto_pass_skips_invites_from_before_a_readd_or_an_unblock() {
    let due = invite_due(NOW + 2);
    // Removed, then added again.
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    let card = a.store.get_contact(bob).unwrap().unwrap().card;
    invite_one(&mut a, bob, NOW, &mut rng);
    a.remove_contact(&bob, NOW + 1, &mut rng).unwrap();
    a.add_contact(
        &crate::contact::ContactCard::decode(&card).unwrap(),
        Some("bob"),
        NOW + 2,
        &mut rng,
    )
    .unwrap();
    assert_eq!(
        a.send_auto_resends(due, NetKind::Wifi, &mut rng).unwrap(),
        AutoResendReport::default()
    );
    // Blocked, then unblocked.
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    invite_one(&mut a, bob, NOW, &mut rng);
    a.block_contact(&bob, NOW + 1, &mut rng).unwrap();
    a.unblock_contact(&bob, NOW + 2, &mut rng).unwrap();
    assert_eq!(
        a.send_auto_resends(due, NetKind::Wifi, &mut rng).unwrap(),
        AutoResendReport::default()
    );
}

#[test]
fn auto_candidates_capped() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let failed = p.a.send_text(&bob, "failed", NOW, &mut p.rng).unwrap();
    p.a.expire_due(u64::from(failed[0].expires_at) + 1).unwrap();
    send_lost(&mut p, "lost");
    p.a.store
        .conn()
        .execute(
            "UPDATE messages SET auto_resends = ?1",
            [i64::from(auto_resend::AUTO_RESEND_MAX)],
        )
        .unwrap();
    // A failed one at the cap is listed until its stop is logged, then
    // waits for a manual Retry; a lost one is listed to be turned
    // `NotDelivered`.
    assert_eq!(
        auto_candidates(&p.a, &bob, LOST),
        vec![
            ("failed".to_string(), false, true),
            ("lost".to_string(), true, true)
        ]
    );
    p.a.store
        .conn()
        .execute("UPDATE messages SET auto_stopped_at = ?1", [i(NOW)])
        .unwrap();
    assert_eq!(
        auto_candidates(&p.a, &bob, LOST),
        vec![("lost".to_string(), true, true)]
    );
    p.a.store
        .conn()
        .execute("UPDATE messages SET auto_resends = 2", [])
        .unwrap();
    assert_eq!(
        auto_candidates(&p.a, &bob, LOST),
        vec![
            ("failed".to_string(), false, false),
            ("lost".to_string(), true, false)
        ]
    );

    // A mixed one at the cap (one delivery failed, the other lost) is
    // listed too, so that it can end `NotDelivered`.
    let (_dir, a, _tablet, mut rng) = linked();
    let (_dc, mut c) = party("c", 3);
    let alice = a.fingerprint();
    c.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let sent = c.send_text(&alice, "mixed", NOW, &mut rng).unwrap();
    c.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    c.expire_due(LOST).unwrap();
    c.store
        .conn()
        .execute(
            "UPDATE messages SET auto_resends = ?1",
            [i64::from(auto_resend::AUTO_RESEND_MAX)],
        )
        .unwrap();
    assert_eq!(
        auto_candidates(&c, &alice, LOST),
        vec![("mixed".to_string(), false, true)]
    );
}

#[test]
fn auto_candidates_skip_other_devices() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "from a", NOW, &mut rng).unwrap();
    // Bob's device first, then the copy for my tablet.
    t.receive(&sent[1].encode(), "t", NOW, &mut rng).unwrap();
    assert!(t.store.get_contact(bob).unwrap().is_some());
    assert!(has_message(&t, &bob, "from a"));
    let expiry = u64::from(sent[0].expires_at);
    a.expire_due(expiry + 1).unwrap();
    t.expire_due(expiry + 1).unwrap();
    assert_eq!(auto_candidates(&a, &bob, expiry + 1).len(), 1);
    assert!(auto_candidates(&t, &bob, expiry + 1).is_empty());
    assert!(auto_candidates(&t, &bob, LOST).is_empty());
}

#[test]
fn auto_candidates_wait_for_in_flight_delivery() {
    // Carol writes to Alice's two devices: one delivery fails while the
    // other is on the network, so the message is `OnNetwork`.
    let (_dir, a, _tablet, mut rng) = linked();
    let (_dc, mut c) = party("c", 3);
    let alice = a.fingerprint();
    c.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let sent = c.send_text(&alice, "split", NOW, &mut rng).unwrap();
    assert_eq!(sent.len(), 2);
    let expiry = u64::from(sent[0].expires_at);
    c.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    c.expire_due(expiry + 1).unwrap();
    assert_eq!(delivery_state(&c, sent[1].id).0, 5);
    assert_eq!(status_of(&c, &alice, "split"), MessageStatus::OnNetwork);
    assert!(auto_candidates(&c, &alice, expiry + 1).is_empty());
    // Its state settles: failed everywhere, it is listed.
    assert!(c.confirm_expired(sent[0].id, expiry + 1).unwrap());
    assert_eq!(status_of(&c, &alice, "split"), MessageStatus::NotDelivered);
    assert_eq!(
        auto_candidates(&c, &alice, expiry + 1),
        vec![("split".to_string(), false, false)]
    );
}

#[test]
fn auto_candidates_mixed_not_delivered_and_lost() {
    // One delivery failed, the other lost without a verdict: the message
    // stays `OnNetwork` (decision I) but is listed, not `lost_only`.
    let (_dir, a, _tablet, mut rng) = linked();
    let (_dc, mut c) = party("c", 3);
    let alice = a.fingerprint();
    c.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let sent = c.send_text(&alice, "mixed", NOW, &mut rng).unwrap();
    assert_eq!(sent.len(), 2);
    c.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    c.expire_due(LOST).unwrap();
    assert_eq!(delivery_state(&c, sent[1].id).0, 5);
    assert_eq!(delivery_state(&c, sent[0].id).0, 1);
    assert_eq!(outbox_row(&c, sent[0].id), None);
    assert_eq!(status_of(&c, &alice, "mixed"), MessageStatus::OnNetwork);
    assert_eq!(
        auto_candidates(&c, &alice, LOST),
        vec![("mixed".to_string(), false, false)]
    );
}

#[test]
fn contact_alive_counts_from_added_at() {
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    let mut rng = StdRng::seed_from_u64(5);
    let t0 = NOW;
    let day = 86_400;
    a.add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), t0, &mut rng)
        .unwrap();
    let bob = b.fingerprint();
    // Never heard of: alive for 30 days from its addition.
    assert!(auto_resend::contact_alive(&a.store, bob, t0 + 29 * day).unwrap());
    assert!(!auto_resend::contact_alive(&a.store, bob, t0 + 30 * day).unwrap());
    assert!(!auto_resend::contact_alive(&a.store, bob, t0 + 31 * day).unwrap());
    // A packet from it 30 days on: alive again, for 30 days from then.
    let heard = t0 + 30 * day;
    b.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        heard,
        &mut rng,
    )
    .unwrap();
    let pkt = b
        .send_text(&a.fingerprint(), "hello", heard, &mut rng)
        .unwrap();
    assert!(matches!(
        a.receive(&pkt[0].encode(), "t", heard, &mut rng).unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    assert!(auto_resend::contact_alive(&a.store, bob, t0 + 31 * day).unwrap());
    assert!(auto_resend::contact_alive(&a.store, bob, heard + 30 * day - 1).unwrap());
    assert!(!auto_resend::contact_alive(&a.store, bob, heard + 30 * day).unwrap());
    // An unknown contact is never alive.
    assert!(!auto_resend::contact_alive(&a.store, Fingerprint([9; 32]), t0).unwrap());
}

#[test]
fn contact_alive_counts_acks() {
    // Bob only acks what Alice sends: he is heard of all the same.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let day = 86_400;
    let heard = NOW + 25 * day;
    let sent = p.a.send_text(&bob, "ping", heard, &mut p.rng).unwrap();
    let ack = match p
        .b
        .receive(&sent[0].encode(), "t", heard, &mut p.rng)
        .unwrap()
    {
        ReceiveOutcome::Message { ack, .. } => ack,
        o => panic!("{o:?}"),
    };
    p.a.receive(&ack.encode(), "t", heard, &mut p.rng).unwrap();
    assert!(auto_resend::contact_alive(&p.a.store, bob, NOW + 40 * day).unwrap());
    assert!(!auto_resend::contact_alive(&p.a.store, bob, heard + 30 * day).unwrap());
}

#[test]
fn contact_alive_survives_session_changes() {
    let mut p = settled_pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let day = 86_400;
    let heard = NOW + 20 * day;
    let hello = p.b.send_text(&alice, "hello", heard, &mut p.rng).unwrap();
    assert!(matches!(
        p.a.receive(&hello[0].encode(), "t", heard, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    // A newer session demotes the others (`last_rx` back to 0), and old
    // ones are pruned: the contact was heard of all the same.
    p.a.store
        .conn()
        .execute("UPDATE sessions SET last_rx = 0", [])
        .unwrap();
    assert!(auto_resend::contact_alive(&p.a.store, bob, NOW + 40 * day).unwrap());
    p.a.store
        .conn()
        .execute(
            "DELETE FROM sessions WHERE contact_fp = ?1",
            [bob.0.as_slice()],
        )
        .unwrap();
    assert!(auto_resend::contact_alive(&p.a.store, bob, NOW + 40 * day).unwrap());
    assert!(!auto_resend::contact_alive(&p.a.store, bob, heard + 30 * day).unwrap());
}

// --- Automatic resends: resealing lost deliveries.

#[test]
fn reseal_failed_includes_lost_when_asked() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let old = send_lost(&mut p, "lost");
    let row = row_of(&p.a, &bob, "lost");
    let mid = message_id_of(&p.a, &bob, "lost");
    let Core { store, device, .. } = &mut p.a;
    // Without the flag a lost delivery is not a failed one.
    let none = store
        .transaction(|tx| Ok(send::reseal_failed(tx, device, row, false, LOST, &mut p.rng).err()));
    assert!(matches!(none.unwrap(), Some(CoreError::NothingToRetry)));
    let (packets, change) = store
        .transaction(|tx| send::reseal_failed(tx, device, row, true, LOST, &mut p.rng))
        .unwrap();
    assert_eq!(change, (bob, row));
    assert_eq!(packets.len(), 1);
    assert_ne!(packets[0].id, old.id);
    assert_eq!(message_id_of(&p.a, &bob, "lost"), mid);
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::Pending);
}

#[test]
fn reseal_failed_with_lost_takes_mixed_deliveries() {
    // A message with one delivery failed and one lost: both go again.
    let (_dir, a, _tablet, mut rng) = linked();
    let (_dc, mut c) = party("c", 3);
    let alice = a.fingerprint();
    c.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let sent = c.send_text(&alice, "mixed", NOW, &mut rng).unwrap();
    assert_eq!(sent.len(), 2);
    c.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    c.expire_due(LOST).unwrap();
    let row = row_of(&c, &alice, "mixed");
    let Core { store, device, .. } = &mut c;
    let (packets, _) = store
        .transaction(|tx| send::reseal_failed(tx, device, row, true, LOST, &mut rng))
        .unwrap();
    assert_eq!(packets.len(), 2);
}

#[test]
fn fail_lost_marks_not_delivered() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let old = send_lost(&mut p, "lost");
    let row = row_of(&p.a, &bob, "lost");
    let failed =
        p.a.store
            .transaction(|tx| send::fail_lost(tx, row, LOST))
            .unwrap();
    assert_eq!(failed.change, Some((bob, row)));
    // The pass would send it again: no notice from here.
    assert_eq!(failed.notice, None);
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::NotDelivered);
    let (status, _, _, expired_at) = delivery_state(&p.a, old.id);
    assert_eq!(status, MessageStatus::NotDelivered as i64);
    assert_eq!(
        expired_at,
        Some(i64::try_from(NOW + DEFAULT_TTL_SECS).unwrap())
    );
    // Nothing lost any more: nothing to do.
    let again =
        p.a.store
            .transaction(|tx| send::fail_lost(tx, row, LOST))
            .unwrap();
    assert_eq!((again.change, again.notice), (None, None));
    let packets =
        p.a.retry_message(row, LOST, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(packets.len(), 1);
}

#[test]
fn manual_retry_resets_auto_counter() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "failed", NOW, &mut p.rng).unwrap();
    p.a.expire_due(u64::from(sent[0].expires_at) + 1).unwrap();
    let row = row_of(&p.a, &bob, "failed");
    let set = |c: &Core| {
        c.store
            .conn()
            .execute(
                "UPDATE messages SET auto_resends = 2, auto_resent_at = 5",
                [],
            )
            .unwrap();
    };
    let counter = |c: &Core| -> (i64, Option<i64>) {
        c.store
            .conn()
            .query_row(
                "SELECT auto_resends, auto_resent_at FROM messages WHERE id = ?1",
                [row],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    set(&p.a);
    let at = u64::from(sent[0].expires_at) + 2;
    p.a.retry_message(row, at, NetKind::Wifi, &mut p.rng)
        .unwrap();
    assert_eq!(counter(&p.a), (0, None));
    // `retry_all` too.
    p.a.expire_due(at + DEFAULT_TTL_SECS + 1).unwrap();
    assert_eq!(status_of(&p.a, &bob, "failed"), MessageStatus::NotDelivered);
    set(&p.a);
    p.a.retry_all(&bob, at + DEFAULT_TTL_SECS + 2, NetKind::Wifi, &mut p.rng)
        .unwrap();
    assert_eq!(counter(&p.a), (0, None));
}

// --- Automatic resends: the message pass.

/// `(auto_resends, auto_resent_at)` of the message `row` of `c`.
fn auto_counter(c: &Core, row: i64) -> (i64, Option<i64>) {
    c.store
        .conn()
        .query_row(
            "SELECT auto_resends, auto_resent_at FROM messages WHERE id = ?1",
            [row],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

/// The packets other than acks that `c` holds in its send queue at `now`.
fn queued_messages(c: &mut Core, now: u64) -> Vec<Packet> {
    c.pending_outbox(now)
        .unwrap()
        .iter()
        .map(|b| Packet::decode(b).unwrap())
        .filter(|p| p.kind != Kind::Ack)
        .collect()
}

/// Contact deliveries of `c` sealed at `at`.
fn sealed_at(c: &Core, at: u64) -> i64 {
    c.store
        .conn()
        .query_row(
            "SELECT count(*) FROM deliveries WHERE own = 0 AND sealed_at = ?1",
            [i(at)],
            |r| r.get(0),
        )
        .unwrap()
}

fn auto_stopped(c: &Core, reason: crate::transparency::AutoResendStop) -> usize {
    count_events(
        c,
        |e| matches!(e, TransparencyEvent::AutoResendStopped { reason: r, .. } if *r == reason),
    )
}

fn auto_resent(c: &Core) -> usize {
    count_events(c, |e| matches!(e, TransparencyEvent::AutoResent { .. }))
}

const AUTO_DAY: u64 = 86_400;

#[test]
fn auto_pass_resends_with_same_id_and_counts() {
    let mut p = settled_pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let sent = p.a.send_text(&bob, "again", NOW, &mut p.rng).unwrap();
    let at = u64::from(sent[0].expires_at) + 1;
    p.a.expire_due(at).unwrap();
    assert_eq!(status_of(&p.a, &bob, "again"), MessageStatus::NotDelivered);
    let row = row_of(&p.a, &bob, "again");
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(
        report,
        AutoResendReport {
            messages: 1,
            invites: 0,
            stopped: 0,
            reuploads: 0
        }
    );
    assert_eq!(auto_counter(&p.a, row), (1, Some(i(at))));
    assert_eq!(status_of(&p.a, &bob, "again"), MessageStatus::Pending);
    assert_eq!(
        count_events(&p.a, |e| matches!(
            e,
            TransparencyEvent::AutoResent { contact, attempt: 1 } if *contact == bob
        )),
        1
    );
    assert_eq!(auto_resent(&p.a), 1);
    // A new packet, delivering the same message identifier (the recipient
    // dedups by it, `recipient_dedups_resent_message`).
    let queued = queued_messages(&mut p.a, at);
    assert_eq!(queued.len(), 1);
    assert_ne!(queued[0].id, sent[0].id);
    let carried: Vec<u8> =
        p.a.store
            .conn()
            .query_row(
                "SELECT message_id FROM deliveries WHERE packet_id = ?1",
                [queued[0].id.0.as_slice()],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(carried, message_id_of(&p.a, &bob, "again").0.to_vec());
    assert!(matches!(
        p.b.receive(&queued[0].encode(), "t", at, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    assert!(has_message(&p.b, &alice, "again"));
}

#[test]
fn auto_pass_stops_after_three() {
    use crate::transparency::AutoResendStop;
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "thrice", NOW, &mut p.rng).unwrap();
    let row = row_of(&p.a, &bob, "thrice");
    let mut at = u64::from(sent[0].expires_at) + 1;
    for attempt in 1..=3 {
        p.a.expire_due(at).unwrap();
        assert_eq!(status_of(&p.a, &bob, "thrice"), MessageStatus::NotDelivered);
        let report =
            p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
                .unwrap();
        assert_eq!(report.messages, 1, "attempt {attempt}");
        assert_eq!(auto_counter(&p.a, row), (attempt, Some(i(at))));
        // The new packet expires undeposited.
        at += DEFAULT_TTL_SECS + 1;
    }
    // The third expired in the send queue: the stop is logged, once.
    p.a.expire_due(at).unwrap();
    assert_eq!(status_of(&p.a, &bob, "thrice"), MessageStatus::NotDelivered);
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(
        report,
        AutoResendReport {
            messages: 0,
            invites: 0,
            stopped: 1,
            reuploads: 0
        }
    );
    assert_eq!(sealed_at(&p.a, at), 0);
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Cap), 1);
    let report =
        p.a.send_auto_resends(at + 60, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report, AutoResendReport::default());
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Cap), 1);
    assert_eq!(auto_resent(&p.a), 3);
    assert_eq!(auto_counter(&p.a, row).0, 3);
    // A manual Retry starts a new cycle: its stop will be logged again.
    p.a.retry_message(row, at + 60, NetKind::Wifi, &mut p.rng)
        .unwrap();
    let stopped_at: Option<i64> =
        p.a.store
            .conn()
            .query_row(
                "SELECT auto_stopped_at FROM messages WHERE id = ?1",
                [row],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(stopped_at, None);
}

#[test]
fn auto_pass_capped_lost_becomes_not_delivered() {
    use crate::transparency::AutoResendStop;
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    send_lost(&mut p, "capped");
    let row = row_of(&p.a, &bob, "capped");
    p.a.store
        .conn()
        .execute("UPDATE messages SET auto_resends = 2 WHERE id = ?1", [row])
        .unwrap();
    // The third resend, deposited, then let go without a verdict.
    assert_eq!(
        p.a.send_auto_resends(LOST, NetKind::Wifi, &mut p.rng)
            .unwrap()
            .messages,
        1
    );
    assert_eq!(auto_counter(&p.a, row), (3, Some(i(LOST))));
    let third = queued_messages(&mut p.a, LOST);
    assert_eq!(third.len(), 1);
    p.a.record_deposit(third[0].id, NODE, LOST + 1).unwrap();
    let gone = lost_from(LOST) + 1;
    p.a.expire_due(gone).unwrap();
    assert_eq!(outbox_row(&p.a, third[0].id), None);
    assert_eq!(status_of(&p.a, &bob, "capped"), MessageStatus::OnNetwork);
    let report =
        p.a.send_auto_resends(gone, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(
        report,
        AutoResendReport {
            messages: 0,
            invites: 0,
            stopped: 1,
            reuploads: 0
        }
    );
    assert_eq!(status_of(&p.a, &bob, "capped"), MessageStatus::NotDelivered);
    assert_eq!(
        delivery_state(&p.a, third[0].id).0,
        MessageStatus::NotDelivered as i64
    );
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Cap), 1);
    assert_eq!(sealed_at(&p.a, gone), 0);
    // It now waits for a manual Retry.
    let report =
        p.a.send_auto_resends(gone + 1, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report, AutoResendReport::default());
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Cap), 1);
    assert_eq!(auto_counter(&p.a, row).0, 3);
}

/// `(rows, events)` of the log entries of `kind` in `c`: one row stands
/// for `count` events (spec B5).
fn log_rows_of_kind(c: &Core, kind: u32) -> (i64, i64) {
    c.store
        .conn()
        .query_row(
            "SELECT count(*), coalesce(sum(count), 0) FROM transparency WHERE kind = ?1",
            [i64::from(kind)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn auto_pass_logs_per_contact_and_hour() {
    use crate::transparency::AutoResendStop;
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let resent = TransparencyEvent::AutoResent {
        contact: bob,
        attempt: 1,
    }
    .kind();
    let stopped = TransparencyEvent::AutoResendStopped {
        contact: bob,
        reason: AutoResendStop::Cap,
    }
    .kind();
    for k in 0..3 {
        p.a.send_text(&bob, &format!("m{k}"), NOW + k, &mut p.rng)
            .unwrap();
    }
    let at = NOW + DEFAULT_TTL_SECS + 10;
    p.a.expire_due(at).unwrap();
    assert_eq!(
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap()
            .messages,
        3
    );
    // Three resends to Bob within the hour: one entry, counting three.
    assert_eq!(log_rows_of_kind(&p.a, resent), (1, 3));
    // Three stops at the cap within the hour: one entry too.
    p.a.store
        .conn()
        .execute(
            "UPDATE messages SET auto_resends = ?1",
            [i64::from(auto_resend::AUTO_RESEND_MAX)],
        )
        .unwrap();
    let late = at + DEFAULT_TTL_SECS + 1;
    p.a.expire_due(late).unwrap();
    assert_eq!(
        p.a.send_auto_resends(late, NetKind::Wifi, &mut p.rng)
            .unwrap()
            .stopped,
        3
    );
    assert_eq!(log_rows_of_kind(&p.a, stopped), (1, 3));
    // A stop for another reason within the hour keeps its own entry.
    p.a.store
        .transaction(|tx| auto_resend::log_stop(tx, bob, AutoResendStop::Silent, late + 1))
        .unwrap();
    assert_eq!(log_rows_of_kind(&p.a, stopped), (2, 4));
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Silent), 1);
}

#[test]
fn auto_pass_respects_silence() {
    use crate::transparency::AutoResendStop;
    let mut p = settled_pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    p.a.send_text(&bob, "one", NOW, &mut p.rng).unwrap();
    p.a.send_text(&bob, "two", NOW + 1, &mut p.rng).unwrap();
    // Nothing from Bob since `NOW`.
    let at = NOW + 31 * AUTO_DAY;
    p.a.expire_due(at).unwrap();
    for text in ["one", "two"] {
        assert_eq!(status_of(&p.a, &bob, text), MessageStatus::NotDelivered);
    }
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    // One stop for the contact, logged once, whatever its messages.
    assert_eq!(
        report,
        AutoResendReport {
            messages: 0,
            invites: 0,
            stopped: 1,
            reuploads: 0
        }
    );
    assert_eq!(sealed_at(&p.a, at), 0);
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Silent), 1);
    for text in ["one", "two"] {
        assert_eq!(auto_counter(&p.a, row_of(&p.a, &bob, text)), (0, None));
        assert_eq!(status_of(&p.a, &bob, text), MessageStatus::NotDelivered);
    }
    // Logged once per silence, not on every pass.
    let report =
        p.a.send_auto_resends(at + 60, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report, AutoResendReport::default());
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Silent), 1);
    // A packet from Bob: alive again, the pass resends.
    let heard = at + 120;
    let hello = p.b.send_text(&alice, "hello", heard, &mut p.rng).unwrap();
    assert!(matches!(
        p.a.receive(&hello[0].encode(), "t", heard, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    let report =
        p.a.send_auto_resends(heard, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.messages, 2);
    assert_eq!(report.stopped, 0);
    // A later silence is logged again.
    let later = heard + 31 * AUTO_DAY;
    p.a.expire_due(later).unwrap();
    let report =
        p.a.send_auto_resends(later, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.messages, 0);
    assert_eq!(report.stopped, 1);
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Silent), 2);
    // Bob comes back while no message of his is a candidate (a manual
    // Retry all took them): his next silence is still a new one.
    let back = later + 60;
    p.a.retry_all(&bob, back, NetKind::Wifi, &mut p.rng)
        .unwrap();
    let hello = p.b.send_text(&alice, "back", back, &mut p.rng).unwrap();
    assert!(matches!(
        p.a.receive(&hello[0].encode(), "t", back, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    assert_eq!(
        p.a.send_auto_resends(back, NetKind::Wifi, &mut p.rng)
            .unwrap(),
        AutoResendReport::default()
    );
    let again = back + 31 * AUTO_DAY;
    p.a.expire_due(again).unwrap();
    for text in ["one", "two"] {
        assert_eq!(status_of(&p.a, &bob, text), MessageStatus::NotDelivered);
    }
    let report =
        p.a.send_auto_resends(again, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.stopped, 1);
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Silent), 3);
}

#[test]
fn auto_pass_budget_after_device_change() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let bob_device = this_device(&p.b);
    send_lost(&mut p, "lost");
    let row = row_of(&p.a, &bob, "lost");
    // A card update the same day resent 50 unreceived messages to Bob
    // (the lost one is too old for it).
    let count = u64::from(send::MAX_RESENT);
    for k in 0..count {
        p.a.send_text(&bob, &format!("m{k}"), LOST, &mut p.rng)
            .unwrap();
    }
    let Core { store, device, .. } = &mut p.a;
    let resent = store
        .transaction(|tx| send::resend_unreceived(tx, device, bob, &[bob_device], LOST, &mut p.rng))
        .unwrap();
    assert_eq!(resent, send::MAX_RESENT);
    let report =
        p.a.send_auto_resends(LOST, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report, AutoResendReport::default());
    assert_eq!(auto_counter(&p.a, row), (0, None));
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::OnNetwork);
    // The next day, the budget is back.
    let next = LOST + AUTO_DAY;
    let report =
        p.a.send_auto_resends(next, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.messages, 1);
    assert_eq!(auto_counter(&p.a, row), (1, Some(i(next))));
}

#[test]
fn auto_pass_never_overruns_contact_budget() {
    // Carol writes to Alice's two devices: a resend seals two packets.
    let (_dir, a, _tablet, mut rng) = linked();
    let (_dc, mut c) = party("c", 3);
    let alice = a.fingerprint();
    c.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    let sent = c.send_text(&alice, "two", NOW, &mut rng).unwrap();
    assert_eq!(sent.len(), 2);
    let at = u64::from(sent[0].expires_at) + 1;
    c.expire_due(at).unwrap();
    assert_eq!(status_of(&c, &alice, "two"), MessageStatus::NotDelivered);
    let row = row_of(&c, &alice, "two");
    // One packet left in Alice's budget today: the resealing is undone.
    c.store
        .transaction(|tx| send::spend_resend_budget(tx, alice, at, send::MAX_RESENT - 1))
        .unwrap();
    let report = c.send_auto_resends(at, NetKind::Wifi, &mut rng).unwrap();
    assert_eq!(report, AutoResendReport::default());
    assert_eq!(sealed_at(&c, at), 0);
    assert_eq!(auto_counter(&c, row), (0, None));
    assert_eq!(status_of(&c, &alice, "two"), MessageStatus::NotDelivered);
    assert_eq!(auto_resent(&c), 0);
    assert_eq!(
        c.store
            .transaction(|tx| send::resend_budget_used(tx, alice, at))
            .unwrap(),
        send::MAX_RESENT - 1
    );
    // Two packets left: it goes.
    let next = at + AUTO_DAY;
    let report = c.send_auto_resends(next, NetKind::Wifi, &mut rng).unwrap();
    assert_eq!(report.messages, 1);
    assert_eq!(sealed_at(&c, next), 2);
    assert_eq!(
        c.store
            .transaction(|tx| send::resend_budget_used(tx, alice, next))
            .unwrap(),
        2
    );
}

#[test]
fn auto_pass_caps_total_per_pass() {
    let (_da, mut a) = party("a", 1);
    let mut rng = StdRng::seed_from_u64(7);
    let mut parties = Vec::new();
    for (name, seed) in [("b", 2), ("c", 3), ("d", 4)] {
        let (dir, c) = party(name, seed);
        a.add_contact(&c.contact_card(name).unwrap(), Some(name), NOW, &mut rng)
            .unwrap();
        parties.push((dir, c.fingerprint()));
    }
    // 120 messages over three contacts, interleaved.
    for k in 0..40u64 {
        for (n, (_, fp)) in parties.iter().enumerate() {
            let at = NOW + k * 3 + n as u64;
            a.send_text(fp, &format!("m{k}-{n}"), at, &mut rng).unwrap();
        }
    }
    let at = NOW + DEFAULT_TTL_SECS + 1_000;
    a.expire_due(at).unwrap();
    let report = a.send_auto_resends(at, NetKind::Wifi, &mut rng).unwrap();
    assert_eq!(report.messages, send::MAX_RESENT);
    assert_eq!(sealed_at(&a, at), i64::from(send::MAX_RESENT));
    // The oldest went first.
    let first = &parties[0].1;
    assert_eq!(auto_counter(&a, row_of(&a, first, "m0-0")).0, 1);
    assert_eq!(auto_counter(&a, row_of(&a, first, "m39-0")).0, 0);
}

#[test]
fn auto_passes_share_an_hourly_budget() {
    let (_da, mut a) = party("a", 1);
    let mut rng = StdRng::seed_from_u64(7);
    let mut parties = Vec::new();
    for (name, seed) in [("b", 2), ("c", 3), ("d", 4)] {
        let (dir, c) = party(name, seed);
        a.add_contact(&c.contact_card(name).unwrap(), Some(name), NOW, &mut rng)
            .unwrap();
        parties.push((dir, c.fingerprint()));
    }
    for k in 0..40u64 {
        for (n, (_, fp)) in parties.iter().enumerate() {
            let at = NOW + k * 3 + n as u64;
            a.send_text(fp, &format!("m{k}-{n}"), at, &mut rng).unwrap();
        }
    }
    let at = NOW + DEFAULT_TTL_SECS + 1_000;
    a.expire_due(at).unwrap();
    assert_eq!(
        a.send_auto_resends(at, NetKind::Wifi, &mut rng)
            .unwrap()
            .messages,
        send::MAX_RESENT
    );
    // Back-to-back syncs within the hour: nothing more.
    for later in [at + 1, at + 600, at + 3_599] {
        assert_eq!(
            a.send_auto_resends(later, NetKind::Wifi, &mut rng).unwrap(),
            AutoResendReport::default()
        );
        assert_eq!(sealed_at(&a, later), 0);
    }
    // The next hour, the next ones.
    let next = at + 3_600;
    assert_eq!(
        a.send_auto_resends(next, NetKind::Wifi, &mut rng)
            .unwrap()
            .messages,
        send::MAX_RESENT
    );
    assert_eq!(sealed_at(&a, next), i64::from(send::MAX_RESENT));
}

#[test]
fn auto_pass_full_skips_invites() {
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    let (_dc, c) = party("c", 3);
    let carol = c.fingerprint();
    a.add_contact(
        &c.contact_card("Carol").unwrap(),
        Some("carol"),
        NOW,
        &mut rng,
    )
    .unwrap();
    invite_one(&mut a, bob, NOW, &mut rng);
    for k in 0..u64::from(send::MAX_RESENT) {
        a.send_text(&carol, &format!("m{k}"), NOW + k, &mut rng)
            .unwrap();
    }
    let due = invite_due(NOW + 100);
    a.expire_due(due).unwrap();
    let report = a.send_auto_resends(due, NetKind::Wifi, &mut rng).unwrap();
    assert_eq!(report.messages, send::MAX_RESENT);
    assert_eq!(report.invites, 0);
    assert_eq!(invite_resends(&a, bob).1, 0);
    // The next hour, the invitation goes.
    let report = a
        .send_auto_resends(due + 3_600, NetKind::Wifi, &mut rng)
        .unwrap();
    assert_eq!(report.invites, 1);
}

#[test]
fn auto_pass_contact_budget_blocks_reinvite() {
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    invite_one(&mut a, bob, NOW, &mut rng);
    let due = invite_due(NOW);
    // Bob's budget nearly spent today (by resends of messages): the
    // invitation's three packets do not fit, it waits.
    a.store
        .transaction(|tx| send::spend_resend_budget(tx, bob, due, send::MAX_RESENT - 2))
        .unwrap();
    assert_eq!(
        a.send_auto_resends(due, NetKind::Wifi, &mut rng).unwrap(),
        AutoResendReport::default()
    );
    assert_eq!(invite_resends(&a, bob).1, 0);
    assert!(invite_ids_sealed_at(&a, due).is_empty());
    let next = due + AUTO_DAY;
    assert_eq!(
        a.send_auto_resends(next, NetKind::Wifi, &mut rng)
            .unwrap()
            .invites,
        1
    );
}

#[test]
fn auto_pass_commits_per_item() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let (_dc, c) = party("c", 3);
    let carol = c.fingerprint();
    p.a.add_contact(
        &c.contact_card("Carol").unwrap(),
        Some("carol"),
        NOW,
        &mut p.rng,
    )
    .unwrap();
    p.a.send_text(&bob, "to bob", NOW, &mut p.rng).unwrap();
    p.a.send_text(&carol, "to carol", NOW + 1, &mut p.rng)
        .unwrap();
    // 38 days on: Carol's card is too old to open a session with, while
    // the session with Bob holds. Both were heard of lately.
    let late = NOW + 38 * AUTO_DAY;
    p.a.expire_due(late).unwrap();
    p.a.store
        .conn()
        .execute(
            "DELETE FROM sessions WHERE contact_fp = ?1",
            [carol.0.as_slice()],
        )
        .unwrap();
    p.a.store
        .conn()
        .execute("UPDATE contacts SET last_heard = ?1", [i(late)])
        .unwrap();
    let report =
        p.a.send_auto_resends(late, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.messages, 1);
    assert_eq!(
        auto_counter(&p.a, row_of(&p.a, &bob, "to bob")),
        (1, Some(i(late)))
    );
    assert_eq!(status_of(&p.a, &bob, "to bob"), MessageStatus::Pending);
    assert_eq!(
        auto_counter(&p.a, row_of(&p.a, &carol, "to carol")),
        (0, None)
    );
    assert_eq!(
        status_of(&p.a, &carol, "to carol"),
        MessageStatus::NotDelivered
    );
}

#[test]
fn auto_pass_only_on_sender_device() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    let bob = b.fingerprint();
    let sent = a.send_text(&bob, "from a", NOW, &mut rng).unwrap();
    // Bob's device first, then the copy for my tablet.
    t.receive(&sent[1].encode(), "t", NOW, &mut rng).unwrap();
    assert!(has_message(&t, &bob, "from a"));
    let at = u64::from(sent[0].expires_at) + 1;
    a.expire_due(at).unwrap();
    t.expire_due(at).unwrap();
    assert_eq!(
        t.send_auto_resends(at, NetKind::Wifi, &mut rng).unwrap(),
        AutoResendReport::default()
    );
    assert_eq!(sealed_at(&t, at), 0);
    assert_eq!(
        a.send_auto_resends(at, NetKind::Wifi, &mut rng)
            .unwrap()
            .messages,
        1
    );
}

// --- Automatic resends: the failure notice, given once the app stops
// trying.

#[test]
fn failure_notice_waits_for_the_last_automatic_resend() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "thrice", NOW, &mut p.rng).unwrap();
    let row = row_of(&p.a, &bob, "thrice");
    let mut at = u64::from(sent[0].expires_at) + 1;
    // Each failure the pass will send again: no notice.
    for _ in 1..=auto_resend::AUTO_RESEND_MAX {
        p.a.expire_due(at).unwrap();
        assert_eq!(status_of(&p.a, &bob, "thrice"), MessageStatus::NotDelivered);
        assert!(p.a.take_failed_notices().is_empty());
        assert_eq!(
            p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
                .unwrap()
                .messages,
            1
        );
        at += DEFAULT_TTL_SECS + 1;
    }
    // The last one fails: the app stops trying, the user is told, once.
    p.a.expire_due(at).unwrap();
    assert_eq!(p.a.take_failed_notices(), vec![(bob, row)]);
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.stopped, 1);
    assert!(p.a.take_failed_notices().is_empty());
    // A verdict on a deposited packet counts the same way.
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let sent = p.a.send_text(&bob, "gone", NOW, &mut p.rng).unwrap();
    let expiry = u64::from(sent[0].expires_at);
    p.a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    assert!(p.a.confirm_expired(sent[0].id, expiry + 1).unwrap());
    assert!(p.a.take_failed_notices().is_empty());
}

#[test]
fn failure_notice_when_the_pass_gives_up_a_lost_message() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    send_lost(&mut p, "capped");
    let row = row_of(&p.a, &bob, "capped");
    p.a.store
        .conn()
        .execute(
            "UPDATE messages SET auto_resends = ?2 WHERE id = ?1",
            [row, i64::from(auto_resend::AUTO_RESEND_MAX)],
        )
        .unwrap();
    assert!(p.a.take_failed_notices().is_empty());
    let report =
        p.a.send_auto_resends(LOST, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.stopped, 1);
    assert_eq!(status_of(&p.a, &bob, "capped"), MessageStatus::NotDelivered);
    assert_eq!(p.a.take_failed_notices(), vec![(bob, row)]);
    p.a.send_auto_resends(LOST + 60, NetKind::Wifi, &mut p.rng)
        .unwrap();
    assert!(p.a.take_failed_notices().is_empty());
}

#[test]
fn silent_contact_lost_message_becomes_not_delivered() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    send_lost(&mut p, "lost");
    let row = row_of(&p.a, &bob, "lost");
    // Nothing from Bob for 30 days: the pass will not send it again, so
    // it gets its Retry and its notice.
    let late = NOW + 31 * AUTO_DAY;
    assert!(late > LOST);
    let report =
        p.a.send_auto_resends(late, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.messages, 0);
    assert_eq!(report.stopped, 1);
    assert_eq!(status_of(&p.a, &bob, "lost"), MessageStatus::NotDelivered);
    assert_eq!(auto_counter(&p.a, row), (0, None));
    assert_eq!(p.a.take_failed_notices(), vec![(bob, row)]);
    p.a.send_auto_resends(late + 60, NetKind::Wifi, &mut p.rng)
        .unwrap();
    assert!(p.a.take_failed_notices().is_empty());
    // A failure to a contact already silent is told at once.
    let sent = p.a.send_text(&bob, "late", late, &mut p.rng).unwrap();
    p.a.expire_due(u64::from(sent[0].expires_at) + 1).unwrap();
    assert_eq!(
        p.a.take_failed_notices(),
        vec![(bob, row_of(&p.a, &bob, "late"))]
    );
}

#[test]
fn recipient_dedups_resent_message() {
    let mut p = settled_pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let sent = p.a.send_text(&bob, "once", NOW, &mut p.rng).unwrap();
    p.a.record_deposit(sent[0].id, NODE, NOW + 1).unwrap();
    // Bob gets it; his receipt never reaches Alice.
    assert!(matches!(
        p.b.receive(&sent[0].encode(), "t", NOW + 2, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    p.a.expire_due(LOST).unwrap();
    assert_eq!(status_of(&p.a, &bob, "once"), MessageStatus::OnNetwork);
    assert_eq!(
        p.a.send_auto_resends(LOST, NetKind::Wifi, &mut p.rng)
            .unwrap()
            .messages,
        1
    );
    let queued = queued_messages(&mut p.a, LOST);
    assert_eq!(queued.len(), 1);
    let out =
        p.b.receive(&queued[0].encode(), "t", LOST, &mut p.rng)
            .unwrap();
    assert!(
        matches!(
            out,
            ReceiveOutcome::DuplicateMessage | ReceiveOutcome::Duplicate
        ),
        "{out:?}"
    );
    let rows: Vec<_> =
        p.b.messages_with(&alice, NOW)
            .unwrap()
            .into_iter()
            .filter(|m| m.body == "once")
            .collect();
    assert_eq!(rows.len(), 1);
}

// --- Automatic resends: invitations.

/// `(message_id, auto_resends, auto_resent_at, at)` of my invite to `fp`.
fn invite_resends(c: &Core, fp: Fingerprint) -> (Option<Vec<u8>>, i64, Option<i64>, i64) {
    c.store
        .conn()
        .query_row(
            "SELECT message_id, auto_resends, auto_resent_at, at FROM invites WHERE fp = ?1",
            [fp.0.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

/// Message identifiers of the invite packets (first packets) `c` sealed at
/// `at`.
fn invite_ids_sealed_at(c: &Core, at: u64) -> Vec<Vec<u8>> {
    let mut stmt = c
        .store
        .conn()
        .prepare(
            "SELECT d.message_id FROM invite_packets ip \
             JOIN deliveries d ON d.packet_id = ip.packet_id \
             WHERE d.own = 0 AND d.sealed_at = ?1",
        )
        .unwrap();
    stmt.query_map([i(at)], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// When the invitation `c` sent last at `at` is due for an automatic
/// resend: its packets expired and their ack grace passed.
const fn invite_due(at: u64) -> u64 {
    at + DEFAULT_TTL_SECS + ACK_GRACE_SECS
}

#[test]
fn auto_pass_reinvites_with_same_id() {
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    let (id, resends, resent_at, at) = invite_resends(&a, bob);
    let id = id.unwrap();
    assert_eq!((resends, resent_at, at), (0, None, i(NOW)));
    assert_eq!(invite_ids_sealed_at(&a, NOW), vec![id.clone()]);
    assert!(a.store.is_my_packet(first.id).unwrap());
    // Not before its packets expired and their ack grace passed.
    let due = invite_due(NOW);
    assert_eq!(
        a.send_auto_resends(due - 1, NetKind::Wifi, &mut rng)
            .unwrap(),
        AutoResendReport::default()
    );
    let report = a.send_auto_resends(due, NetKind::Wifi, &mut rng).unwrap();
    assert_eq!(
        report,
        AutoResendReport {
            messages: 0,
            invites: 1,
            stopped: 0,
            reuploads: 0
        }
    );
    // Same message identifier, dated now: the next expiry counts from it.
    assert_eq!(invite_ids_sealed_at(&a, due), vec![id.clone()]);
    assert_eq!(invite_resends(&a, bob), (Some(id), 1, Some(i(due)), i(due)));
    assert_eq!(
        a.invite_state(&bob, due).unwrap(),
        InviteState::Sent { at: due }
    );
    // The invitation's three packets wait in the send queue.
    assert_eq!(queued_messages(&mut a, due).len(), 3);
    // Logged as an invitation, not as a message.
    assert_eq!(
        count_events(&a, |e| matches!(
            e,
            TransparencyEvent::AutoReinvited { contact, attempt: 1 } if *contact == bob
        )),
        1
    );
    assert_eq!(auto_resent(&a), 0);
    // Its budget is spent like a message's.
    assert_eq!(send::resend_budget_used(&a.store, bob, due).unwrap(), 3);
    // Not again before the new attempt expires.
    assert_eq!(
        a.send_auto_resends(due + 60, NetKind::Wifi, &mut rng)
            .unwrap(),
        AutoResendReport::default()
    );
}

#[test]
fn auto_pass_reinvites_three_times_at_most() {
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    invite_one(&mut a, bob, NOW, &mut rng);
    let mut at = NOW;
    for attempt in 1..=auto_resend::AUTO_RESEND_MAX {
        at = invite_due(at);
        assert_eq!(
            a.send_auto_resends(at, NetKind::Wifi, &mut rng)
                .unwrap()
                .invites,
            1
        );
        assert_eq!(invite_resends(&a, bob).1, i64::from(attempt));
    }
    let late = invite_due(at);
    assert_eq!(
        a.send_auto_resends(late, NetKind::Wifi, &mut rng).unwrap(),
        AutoResendReport::default()
    );
    assert_eq!(invite_ids_sealed_at(&a, late), Vec::<Vec<u8>>::new());
    assert_eq!(invite_resends(&a, bob).1, 3);
    // Capped, it shows unanswered: no stop logged, the manual resend stays.
    assert_eq!(
        a.invite_state(&bob, late).unwrap(),
        InviteState::Unanswered { at }
    );
    assert_eq!(
        count_events(&a, |e| matches!(e, TransparencyEvent::AutoReinvited { .. })),
        3
    );
    assert_eq!(
        count_events(&a, |e| matches!(
            e,
            TransparencyEvent::AutoResendStopped { .. }
        )),
        0
    );
    assert!(!a.invite(&bob, late, &mut rng).unwrap().is_empty());
}

#[test]
fn auto_pass_skips_accepted_blocked_removed_invites() {
    let due = invite_due(NOW);
    let none = AutoResendReport::default();
    // Accepted.
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    invite_one(&mut a, bob, NOW, &mut rng);
    assert!(requests::set_invite_accepted(&a.store, bob, NOW + 1).unwrap());
    assert_eq!(
        a.send_auto_resends(due, NetKind::Wifi, &mut rng).unwrap(),
        none
    );
    // Blocked.
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    invite_one(&mut a, bob, NOW, &mut rng);
    a.block_contact(&bob, NOW + 1, &mut rng).unwrap();
    assert_eq!(
        a.send_auto_resends(due, NetKind::Wifi, &mut rng).unwrap(),
        none
    );
    // Removed: the invite row outlives the contact.
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    invite_one(&mut a, bob, NOW, &mut rng);
    a.remove_contact(&bob, NOW + 1, &mut rng).unwrap();
    assert!(requests::get_invite(&a.store, bob).unwrap().is_some());
    assert_eq!(
        a.send_auto_resends(due, NetKind::Wifi, &mut rng).unwrap(),
        none
    );
    // Invited last by another of my devices: that device resends it.
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    invite_one(&mut a, bob, NOW, &mut rng);
    assert!(requests::apply_sync_invite(&a.store, bob, NOW + 10).unwrap());
    assert_eq!(invite_resends(&a, bob).0, None);
    assert_eq!(
        a.send_auto_resends(invite_due(NOW + 10), NetKind::Wifi, &mut rng)
            .unwrap(),
        none
    );
}

#[test]
fn manual_invite_resets_auto_counter_and_id() {
    let (_da, mut a, _db, b, mut rng) = alice_knows_bob();
    let bob = b.fingerprint();
    invite_one(&mut a, bob, NOW, &mut rng);
    let old = invite_resends(&a, bob).0.unwrap();
    let first = invite_due(NOW);
    let second = invite_due(first);
    assert_eq!(
        a.send_auto_resends(first, NetKind::Wifi, &mut rng)
            .unwrap()
            .invites,
        1
    );
    assert_eq!(
        a.send_auto_resends(second, NetKind::Wifi, &mut rng)
            .unwrap()
            .invites,
        1
    );
    assert_eq!(
        invite_resends(&a, bob),
        (Some(old.clone()), 2, Some(i(second)), i(second))
    );
    // An automatic resend keeps the 24-hour cap of the manual one.
    assert!(matches!(
        a.invite(&bob, second + 60, &mut rng),
        Err(CoreError::TooSoon { .. })
    ));
    let manual = second + 86_400;
    invite_one(&mut a, bob, manual, &mut rng);
    let (id, resends, resent_at, at) = invite_resends(&a, bob);
    let id = id.unwrap();
    assert_ne!(id, old);
    assert_eq!((resends, resent_at, at), (0, None, i(manual)));
    assert_eq!(invite_ids_sealed_at(&a, manual), vec![id]);
}

#[test]
fn recipient_ignores_repeated_invite() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(first.deliver(&mut b, NOW, &mut rng));
    let row = requests::get_request(&b.store, alice).unwrap().unwrap();
    let held = requests::list_pending_by_fp(&b.store, alice).unwrap();
    let received = count_events(&b, |e| {
        matches!(e, TransparencyEvent::ContactRequestReceived { .. })
    });
    let due = invite_due(NOW);
    assert_eq!(
        a.send_auto_resends(due, NetKind::Wifi, &mut rng)
            .unwrap()
            .invites,
        1
    );
    let again = queued_messages(&mut a, due);
    assert_eq!(again.len(), 3);
    // Bob holds that invitation already: he sees nothing new.
    for p in &again {
        let got = b.receive(&p.encode(), "t", due, &mut rng).unwrap();
        assert!(
            !matches!(got, ReceiveOutcome::ContactRequest { .. }),
            "{got:?}"
        );
    }
    assert_eq!(requests::list_requests(&b.store).unwrap().len(), 1);
    let after = requests::get_request(&b.store, alice).unwrap().unwrap();
    assert_eq!(after, row);
    assert_eq!(
        (after.invite_count, after.last_seen, after.last_notified),
        (1, NOW, Some(NOW))
    );
    assert_eq!(requests::list_pending_by_fp(&b.store, alice).unwrap(), held);
    assert_eq!(
        count_events(&b, |e| {
            matches!(e, TransparencyEvent::ContactRequestReceived { .. })
        }),
        received
    );
    // Nothing waits for its card: the repeat is gone for good.
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    // He still accepts it.
    let accepted = b.accept_request(&alice, None, due + 10, &mut rng).unwrap();
    assert_eq!(accepted.contact, alice);
}

#[test]
fn refused_invite_resent_stays_refused() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(first.deliver(&mut b, NOW, &mut rng));
    b.refuse_request(&alice, NOW + 10, &mut rng).unwrap();
    assert!(b.requests().unwrap().is_empty());
    let received = count_events(&b, |e| {
        matches!(e, TransparencyEvent::ContactRequestReceived { .. })
    });
    // Every automatic resend, dated after the refusal, under the same
    // identifier: Bob sees none of them.
    let mut at = NOW;
    for _ in 0..auto_resend::AUTO_RESEND_MAX {
        at = invite_due(at);
        assert_eq!(
            a.send_auto_resends(at, NetKind::Wifi, &mut rng)
                .unwrap()
                .invites,
            1
        );
        for p in queued_messages(&mut a, at) {
            let got = b.receive(&p.encode(), "t", at, &mut rng).unwrap();
            assert!(
                !matches!(got, ReceiveOutcome::ContactRequest { .. }),
                "{got:?}"
            );
        }
        a.expire_due(at + DEFAULT_TTL_SECS + 1).unwrap();
    }
    assert!(b.requests().unwrap().is_empty());
    assert_eq!(requests::count_unknown(&b.store).unwrap(), 0);
    assert_eq!(
        count_events(&b, |e| {
            matches!(e, TransparencyEvent::ContactRequestReceived { .. })
        }),
        received
    );
    // A new invitation (a manual one, new identifier) still comes through.
    let manual = at + 86_400;
    let again = invite_one(&mut a, bob, manual, &mut rng);
    assert!(matches!(
        again.deliver(&mut b, manual, &mut rng),
        ReceiveOutcome::ContactRequest { .. }
    ));
}

#[test]
fn refused_invites_are_purged_after_the_resend_horizon() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    let first = invite_one(&mut a, bob, NOW, &mut rng);
    request_outcome(first.deliver(&mut b, NOW, &mut rng));
    b.refuse_request(&alice, NOW + 10, &mut rng).unwrap();
    let horizon = NOW + 10 + requests::REFUSED_INVITE_RETENTION_SECS;
    requests::purge_requests(&b.store, horizon).unwrap();
    assert_eq!(count_table(&b, "refused_invites"), 1);
    requests::purge_requests(&b.store, horizon + 1).unwrap();
    assert_eq!(count_table(&b, "refused_invites"), 0);
}

mod transparency;

mod attachments;

mod share_queue;

mod frank;

mod report;

mod bulletin;
mod intro;
mod stamp;
