//! The introduction secret (anti-abuse plan, lot 3.2; spec F3 §7.2): a
//! card that can be renewed.

use super::*;

/// The introduction mailboxes `core` watches at `now`.
fn watched_intro(core: &Core, now: u64) -> Vec<MailboxId> {
    core.watched_mailbox_groups(now).unwrap().intro
}

/// After a renewal, a holder of the old card computes a mailbox its owner
/// no longer watches: a contact request sent with it reaches no one.
#[test]
fn an_old_card_finds_a_mailbox_no_longer_watched() {
    let (_db, mut bob) = party("bob", 2);
    let old = bob.contact_card("Bob").unwrap();
    let day = day_of(NOW);
    let me = bob.device.public();
    let old_mailbox = intro_mailbox(&me, day, &old.intro).unwrap();
    assert!(watched_intro(&bob, NOW).contains(&old_mailbox));
    let mut rng = StdRng::seed_from_u64(5);
    bob.renew_card(NOW, &mut rng).unwrap();
    let new = bob.contact_card("Bob").unwrap();
    assert!(new.intro.newer_than(&old.intro));
    assert_eq!(bob.intro().unwrap(), new.intro);
    let watched = watched_intro(&bob, NOW);
    assert!(!watched.contains(&old_mailbox));
    assert!(watched.contains(&intro_mailbox(&me, day, &new.intro).unwrap()));
    // Carol kept the old card: her invitation lands where Bob never looks.
    let (_dc, mut carol) = party("carol", 3);
    carol.contact_card("Carol").unwrap();
    let bob_fp = carol.add_contact(&old, Some("bob"), NOW, &mut rng).unwrap();
    let invite = carol.invite(&bob_fp, NOW, &mut rng).unwrap();
    assert!(!invite.is_empty());
    for p in &invite {
        assert_eq!(p.mailbox, old_mailbox);
        let got = bob.receive(&p.encode(), "t", NOW, &mut rng).unwrap();
        assert!(matches!(got, ReceiveOutcome::NotForUs), "{got:?}");
    }
    assert!(bob.requests().unwrap().is_empty());
}

/// A contact that received the renewed card stores its new secret, and the
/// next session it opens goes to the new introduction mailbox, which the
/// owner watches.
#[test]
fn a_contact_with_the_update_opens_a_new_session() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let old = stored_card(&p.a, bob).intro;
    let sent = p.b.renew_card(NOW, &mut p.rng).unwrap();
    assert!(!sent.is_empty());
    for pk in &sent {
        let _ = p.a.receive(&pk.encode(), "t", NOW, &mut p.rng).unwrap();
    }
    let renewed = p.b.intro().unwrap();
    assert!(renewed.newer_than(&old));
    assert_eq!(stored_card(&p.a, bob).intro, renewed);
    // Alice starts over with Bob: a first packet, to the new mailbox.
    let bob_device = p.b.device.public().id();
    p.a.store
        .delete_sessions_for_device(bob, bob_device)
        .unwrap();
    let out = p.a.send_text(&bob, "again", NOW, &mut p.rng).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(
        out[0].mailbox,
        intro_mailbox(&p.b.device.public(), day_of(NOW), &renewed).unwrap()
    );
    let got = p.b.receive(&out[0].encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(matches!(got, ReceiveOutcome::Message { .. }), "{got:?}");
    assert!(
        p.b.messages_with(&alice, NOW)
            .unwrap()
            .iter()
            .any(|m| m.body == "again")
    );
}

/// The renewed card goes to no blocked contact (spec B6): it keeps the old
/// secret, so it cannot follow the one who blocked it.
#[test]
fn a_blocked_contact_receives_no_update() {
    let mut p = pair();
    let (alice, bob) = (p.a.fingerprint(), p.b.fingerprint());
    let old = stored_card(&p.a, bob).intro;
    p.b.block_contact(&alice, NOW, &mut p.rng).unwrap();
    // Nothing queued before the renewal reaches her either.
    for pk in p.b.pending_outbox(NOW).unwrap() {
        let _ = p.a.receive(&pk, "t", NOW, &mut p.rng);
    }
    let sent = p.b.renew_card(NOW + 1, &mut p.rng).unwrap();
    assert!(sent.is_empty(), "Bob has no other device nor other contact");
    for pk in p.b.pending_outbox(NOW + 1).unwrap() {
        let _ = p.a.receive(&pk, "t", NOW + 1, &mut p.rng);
    }
    assert_eq!(stored_card(&p.a, bob).intro, old);
    assert_ne!(p.b.intro().unwrap(), old);
}

/// A renewal reaches my other device even without a session between them:
/// its copy goes to the mailbox of the previous secret, which that device
/// still watches. The device without the root renews too.
#[test]
fn a_renewal_reaches_my_device_without_a_session() {
    let (_d, mut a, mut t, mut rng) = linked();
    assert_eq!(a.intro().unwrap(), t.intro().unwrap(), "the link brings it");
    a.renew_card(NOW + 1, &mut rng).unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    assert_eq!(t.intro().unwrap(), a.intro().unwrap());
    t.renew_card(NOW + 2, &mut rng).unwrap();
    deliver_all(&mut t, &mut a, &mut rng);
    assert_eq!(a.intro().unwrap(), t.intro().unwrap());
    assert_eq!(a.intro().unwrap().at, NOW + 2);
}

/// Two of my devices renew at once, each with no word of the other's: once
/// they have exchanged their cards, both hold the newer secret and watch
/// the same introduction mailboxes.
#[test]
fn two_own_devices_converge_on_the_newest_secret() {
    let (_d, mut a, mut t, mut rng) = linked();
    // A first exchange: sessions answered both ways, as between devices in
    // use.
    a.renew_card(NOW, &mut rng).unwrap();
    deliver_all(&mut a, &mut t, &mut rng);
    t.renew_card(NOW, &mut rng).unwrap();
    deliver_all(&mut t, &mut a, &mut rng);
    a.renew_card(NOW + 5, &mut rng).unwrap();
    t.renew_card(NOW + 5, &mut rng).unwrap();
    let (from_a, from_t) = (a.intro().unwrap(), t.intro().unwrap());
    assert_ne!(from_a, from_t);
    let (newest, older) = if from_a.newer_than(&from_t) {
        (from_a, from_t)
    } else {
        (from_t, from_a)
    };
    deliver_all(&mut a, &mut t, &mut rng);
    deliver_all(&mut t, &mut a, &mut rng);
    assert_eq!(a.intro().unwrap(), newest);
    assert_eq!(t.intro().unwrap(), newest);
    let day = day_of(NOW);
    let mine = |c: &Core| intro_mailbox(&c.device.public(), day, &newest).unwrap();
    assert!(a.own_intro_mailboxes(&[day]).contains(&mine(&a)));
    assert!(t.own_intro_mailboxes(&[day]).contains(&mine(&t)));
    // The card each one gives out carries it.
    assert_eq!(a.contact_card("A").unwrap().intro, newest);
    assert_eq!(t.current_card().unwrap().intro, newest);
    // A late copy of the older secret changes nothing.
    assert!(!super::super::intro::adopt_own(&a.store, &older).unwrap());
    assert_eq!(a.intro().unwrap(), newest);
}

/// A card update of the same list sent again late, with an older secret,
/// never brings it back on the contact's side.
#[test]
fn a_late_update_with_an_older_secret_is_kept_out() {
    let mut p = pair();
    let bob = p.b.fingerprint();
    let first = p.b.renew_card(NOW, &mut p.rng).unwrap();
    let second = p.b.renew_card(NOW + 1, &mut p.rng).unwrap();
    let newest = p.b.intro().unwrap();
    for pk in second.iter().chain(&first) {
        let _ = p.a.receive(&pk.encode(), "t", NOW + 2, &mut p.rng);
    }
    assert_eq!(stored_card(&p.a, bob).intro, newest);
}
