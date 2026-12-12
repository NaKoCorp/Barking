//! The identity stamp (anti-abuse plan, lot 3.3; spec F3 §7.3): a card
//! without a valid one is refused, and my invitations wait for mine.

use super::*;
use crate::core::StampState;

/// A nonce that is not the stamp of `root` at the test parameters.
fn not_a_stamp(root: &crate::identity::RootPublic) -> u64 {
    (0u64..).find(|n| !crate::stamp::check(root, *n)).unwrap()
}

/// A new identity has its stamp at once at the test parameters, and its
/// card carries it: another identity adds that card.
#[test]
fn a_card_with_a_valid_stamp_is_accepted() {
    let (_da, mut a) = party("a", 1);
    let (_db, b) = party("b", 2);
    assert_eq!(b.stamp_state().unwrap(), StampState::Ready);
    let card = b.contact_card("Bob").unwrap();
    let nonce = card.stamp.expect("the card carries the stamp");
    assert!(crate::stamp::check(&card.devices.root, nonce));
    let mut rng = StdRng::seed_from_u64(1);
    a.add_contact(&card, Some("bob"), NOW, &mut rng).unwrap();
}

/// A card without a stamp, or with another identity's, is not added.
#[test]
fn a_card_without_its_own_stamp_is_refused() {
    let (_da, mut a) = party("a", 1);
    let (_db, b) = party("b", 2);
    let (_dc, c) = party("c", 3);
    let mut rng = StdRng::seed_from_u64(1);
    let mut card = b.contact_card("Bob").unwrap();
    card.stamp = None;
    assert_eq!(
        a.add_contact(&card, None, NOW, &mut rng),
        Err(CoreError::InvalidStamp)
    );
    // Carol's stamp on Bob's card: it is bound to Carol's root key.
    let theirs = c.contact_card("Carol").unwrap().stamp.unwrap();
    card.stamp = Some(theirs);
    if crate::stamp::check(&card.devices.root, theirs) {
        // At 2 bits, one draw in four passes for Bob too: take one that
        // fails for him.
        card.stamp = Some(not_a_stamp(&card.devices.root));
    }
    assert_eq!(
        a.add_contact(&card, None, NOW, &mut rng),
        Err(CoreError::InvalidStamp)
    );
    assert!(a.store.get_contact(b.fingerprint()).unwrap().is_none());
}

/// A contact request whose card has no valid stamp is dropped: no request,
/// no ack, no session; the sender learns nothing.
#[test]
fn a_request_without_a_valid_stamp_leaves_no_trace() {
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    let mut rng = StdRng::seed_from_u64(3);
    let bob = a
        .add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    let mut card = a.contact_card("Alice").unwrap();
    card.stamp = Some(not_a_stamp(&card.devices.root));
    let invite = sealed_invite(&mut a, bob, card, 9, &mut rng);
    let before = b.pending_outbox(NOW).unwrap().len();
    let got = invite.deliver(&mut b, NOW, &mut rng);
    assert!(
        matches!(&got, ReceiveOutcome::Quarantined { reason } if reason == receive::R_STAMP),
        "{got:?}"
    );
    assert!(b.requests().unwrap().is_empty());
    assert!(b.store.all_sessions().unwrap().is_empty());
    assert_eq!(b.pending_outbox(NOW).unwrap().len(), before, "no ack");
}

/// Before my stamp exists, a contact is added but its invitation waits;
/// it goes with the stamp, and the contact reads a valid request.
#[test]
fn an_invitation_waits_for_my_stamp() {
    let (_da, mut a) = party("a", 1);
    let (_db, mut b) = party("b", 2);
    let mut rng = StdRng::seed_from_u64(4);
    a.forget_stamp().unwrap();
    let StampState::Pending { root, .. } = a.stamp_state().unwrap() else {
        panic!("no stamp yet");
    };
    assert_eq!(root, a.devices.root);
    assert_eq!(a.contact_card("Alice").unwrap().stamp, None);
    let bob = a
        .add_contact(&b.contact_card("Bob").unwrap(), Some("bob"), NOW, &mut rng)
        .unwrap();
    assert!(a.invite(&bob, NOW, &mut rng).unwrap().is_empty());
    assert_eq!(a.invite_state(&bob, NOW).unwrap(), InviteState::None);
    // A wrong stamp is refused, nothing written.
    assert_eq!(
        a.record_stamp(not_a_stamp(&root), NOW, &mut rng),
        Err(CoreError::InvalidStamp)
    );
    // The search, in slices: progress, then the stamp and the invitation.
    let searched = crate::stamp::search(&root, 0, None);
    a.record_stamp_progress(searched.evaluated).unwrap();
    let StampState::Pending { evaluated, .. } = a.stamp_state().unwrap() else {
        panic!("still pending");
    };
    assert_eq!(evaluated, searched.evaluated);
    let out = a
        .record_stamp(searched.found.unwrap(), NOW + 1, &mut rng)
        .unwrap();
    assert_eq!(a.stamp_state().unwrap(), StampState::Ready);
    assert!(matches!(
        a.invite_state(&bob, NOW + 1).unwrap(),
        InviteState::Sent { .. }
    ));
    let mut requested = false;
    for p in &out {
        if let ReceiveOutcome::ContactRequest { contact, .. } =
            b.receive(&p.encode(), "t", NOW + 1, &mut rng).unwrap()
        {
            requested = contact == a.fingerprint();
        }
    }
    assert!(requested, "Bob reads Alice's request");
    // Recorded once: a second stamp changes nothing.
    assert!(a.record_stamp(0, NOW + 2, &mut rng).unwrap().is_empty());
}

/// A card update without a stamp, from a contact whose stored card has
/// one, is taken, and keeps the stored stamp.
#[test]
fn a_known_contact_keeps_its_stamp_through_an_update() {
    let mut p = pair();
    let bob = p.b.fingerprint();
    let kept = stored_card(&p.a, bob).stamp;
    assert!(kept.is_some());
    p.b.forget_stamp().unwrap();
    let sent = p.b.renew_card(NOW + 1, &mut p.rng).unwrap();
    assert!(!sent.is_empty());
    for pk in &sent {
        let _ = p.a.receive(&pk.encode(), "t", NOW + 1, &mut p.rng).unwrap();
    }
    let stored = stored_card(&p.a, bob);
    assert_eq!(stored.intro, p.b.intro().unwrap(), "the update was taken");
    assert_eq!(stored.stamp, kept);
}

/// Recovered from the phrase, a device has no stamp in its new database:
/// it computes it again, for the same root key.
#[test]
fn recovery_computes_the_stamp_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(6);
    let (first, phrase) =
        Core::create(&dir.path().join("a"), &[1; 32], "a", NOW, &mut rng).unwrap();
    let root = first.devices.root;
    drop(first);
    let mut again = Core::recover(
        &dir.path().join("b"),
        &[2; 32],
        phrase.as_str(),
        "b",
        NOW + 9,
        &mut rng,
    )
    .unwrap();
    // At the test parameters it is there at once; at the network's, the
    // app computes it: as here, once forgotten.
    assert_eq!(again.stamp_state().unwrap(), StampState::Ready);
    again.forget_stamp().unwrap();
    assert!(matches!(
        again.stamp_state().unwrap(),
        StampState::Pending { root: r, .. } if r == root
    ));
    again.compute_stamp(None, NOW + 10, &mut rng).unwrap();
    assert_eq!(again.stamp_state().unwrap(), StampState::Ready);
    let card = again.contact_card("A").unwrap();
    assert!(crate::stamp::check(&root, card.stamp.unwrap()));
}

/// A linked device takes the stamp from the card its link brings; one
/// linked before the stamp gets it with my card once it exists.
#[test]
fn my_devices_share_the_stamp() {
    let (_d, a, t, _rng) = linked();
    assert_eq!(t.stamp_state().unwrap(), StampState::Ready);
    assert_eq!(
        t.current_card().unwrap().stamp,
        a.contact_card("a").unwrap().stamp
    );
    let (_d, mut a, mut t, mut rng) = linked();
    a.forget_stamp().unwrap();
    t.forget_stamp().unwrap();
    // A first exchange, so that the copy finds a session.
    a.renew_card(NOW, &mut rng).unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    a.compute_stamp(None, NOW + 1, &mut rng).unwrap();
    assert_eq!(a.stamp_state().unwrap(), StampState::Ready);
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(t.stamp_state().unwrap(), StampState::Ready);
    assert_eq!(
        t.current_card().unwrap().stamp,
        a.contact_card("a").unwrap().stamp
    );
}
