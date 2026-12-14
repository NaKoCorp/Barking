use super::*;
use crate::rules::{self, Policy};
use barking_packet::{DEFAULT_HOPS, Kind, Packet, PacketId, Tier, ack};
use barking_proto::node_id::NodeId;
use barking_proto::push::{OwnerProof, SubKind, owner_message};
use ed25519_dalek::SigningKey;

const NOW: u64 = 1_800_000_000;
const BITS: u8 = 1;

fn today() -> u32 {
    day_of(NOW)
}

fn mb(n: u8) -> MailboxId {
    MailboxId([n; 16])
}

fn relay(host: &str) -> RelayRef {
    RelayRef {
        host: host.to_string(),
        port: 4433,
        id: NodeId([7; 32]),
    }
}

fn policy() -> Policy {
    Policy {
        pow_bits: BITS,
        max_per_mailbox: 1_000,
        storage_max_bytes: 1 << 30,
    }
}

fn store() -> NodeStore {
    NodeStore::open_in_memory().unwrap()
}

/// A valid subscription for `mailbox`, identified by `cancel`.
fn raw_sub(mailbox: u8, cancel: u8) -> Subscription {
    Subscription {
        mailbox: mb(mailbox),
        relay: relay("relay.example.org"),
        sealed: vec![cancel; 80],
        cancel_hash: cancel_hash(&[cancel; 32]),
        expires_day: today() + 1,
        kind: SubKind::Messages,
    }
}

fn solve(sub: &Subscription) -> u64 {
    pow::solve(&subscription_hash(sub), &sub.mailbox, BITS).unwrap()
}

fn sub(mailbox: u8, cancel: u8) -> (Subscription, u64) {
    let s = raw_sub(mailbox, cancel);
    let n = solve(&s);
    (s, n)
}

fn subscribe_ok(s: &mut NodeStore, mailbox: u8, cancel: u8) {
    let (sb, n) = sub(mailbox, cancel);
    assert_eq!(
        subscribe(s, &WakeConfig::default(), BITS, &sb, n, None, NOW).unwrap(),
        Ok(())
    );
}

fn try_subscribe(
    s: &mut NodeStore,
    cfg: &WakeConfig,
    sb: &Subscription,
) -> core::result::Result<(), ErrorReason> {
    subscribe(s, cfg, BITS, sb, solve(sb), None, NOW).unwrap()
}

fn message(n: u8, mailbox: u8) -> Packet {
    let mut id = [0u8; 16];
    id[0] = n;
    id[1] = mailbox;
    Packet {
        kind: Kind::Message,
        hops: DEFAULT_HOPS,
        tier: Tier::S,
        id: PacketId(id),
        expires_at: u32::try_from(NOW + 86_400).unwrap(),
        mailbox: mb(mailbox),
        payload: vec![n; 8],
    }
}

fn deposit_at(s: &mut NodeStore, p: &Packet, now: u64) {
    let bits = rules::required_pow_bits(s, &policy(), &p.mailbox, p.tier).unwrap();
    let nonce = pow::solve(&pow::content_hash(&p.encode()), &p.mailbox, bits).unwrap();
    assert_eq!(
        rules::deposit(s, &policy(), &p.encode(), nonce, None, now).unwrap(),
        Ok(())
    );
}

fn order(sb: &Subscription) -> WakeOrder {
    WakeOrder {
        relay: sb.relay.clone(),
        sealed: sb.sealed.clone(),
    }
}

#[test]
fn subscribe_then_message_gives_one_wake() {
    let mut s = store();
    let (sb, n) = sub(1, 1);
    subscribe(&mut s, &WakeConfig::default(), BITS, &sb, n, None, NOW)
        .unwrap()
        .unwrap();
    deposit_at(&mut s, &message(1, 1), NOW);
    assert_eq!(take_due(&mut s, NOW, 100).unwrap(), vec![order(&sb)]);
    assert!(take_due(&mut s, NOW, 100).unwrap().is_empty());
}

#[test]
fn burst_is_coalesced_to_the_next_minute() {
    let mut s = store();
    let (sb, _) = sub(1, 1);
    subscribe_ok(&mut s, 1, 1);
    deposit_at(&mut s, &message(1, 1), NOW);
    assert_eq!(take_due(&mut s, NOW, 100).unwrap().len(), 1);
    deposit_at(&mut s, &message(2, 1), NOW + 10);
    assert!(take_due(&mut s, NOW + 10, 100).unwrap().is_empty());
    assert_eq!(next_due(&s).unwrap(), Some(NOW + 60));
    assert_eq!(take_due(&mut s, NOW + 60, 100).unwrap(), vec![order(&sb)]);
    assert_eq!(next_due(&s).unwrap(), None);
}

const SECRET: [u8; 16] = [9; 16];

/// A message of `mailbox` whose id is derived from `SECRET`, expiring at `expires`.
fn acked_message(mailbox: u8, expires: u64) -> Packet {
    Packet {
        id: ack::packet_id_for(&SECRET),
        expires_at: u32::try_from(expires).unwrap(),
        ..message(1, mailbox)
    }
}

fn ack_of(m: &Packet) -> Packet {
    let mut payload = m.id.0.to_vec();
    payload.extend_from_slice(&SECRET);
    Packet {
        kind: Kind::Ack,
        hops: DEFAULT_HOPS,
        tier: Tier::S,
        id: PacketId([0xA0; 16]),
        expires_at: u32::try_from(NOW + 86_400).unwrap(),
        mailbox: m.mailbox,
        payload,
    }
}

fn subscribe_kind(s: &mut NodeStore, mailbox: u8, cancel: u8, kind: SubKind) -> Subscription {
    let sb = Subscription {
        kind,
        ..raw_sub(mailbox, cancel)
    };
    assert_eq!(try_subscribe(s, &WakeConfig::default(), &sb), Ok(()));
    sb
}

fn kind_of(s: &NodeStore, cancel: u8) -> i64 {
    s.conn()
        .query_row(
            "SELECT kind FROM subscriptions WHERE cancel_hash=?1",
            params![&cancel_hash(&[cancel; 32])[..]],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn ack_marks_only_ack_subscribers() {
    let mut s = store();
    let msgs = subscribe_kind(&mut s, 1, 1, SubKind::Messages);
    let acks = subscribe_kind(&mut s, 1, 2, SubKind::Acks);
    assert_eq!(kind_of(&s, 1), 0);
    assert_eq!(kind_of(&s, 2), 1);
    // Deposit then drain the message's own wake-up, so only the ack could mark.
    let m = acked_message(1, NOW + 86_400);
    deposit_at(&mut s, &m, NOW);
    assert_eq!(take_due(&mut s, NOW, 100).unwrap(), vec![order(&msgs)]);
    assert_eq!(
        rules::deposit(&mut s, &policy(), &ack_of(&m).encode(), 0, None, NOW + 120).unwrap(),
        Ok(())
    );
    assert_eq!(
        take_due(&mut s, NOW + 120, 100).unwrap(),
        vec![order(&acks)]
    );
}

#[test]
fn message_marks_only_message_subscribers() {
    let mut s = store();
    let msgs = subscribe_kind(&mut s, 1, 1, SubKind::Messages);
    subscribe_kind(&mut s, 1, 2, SubKind::Acks);
    deposit_at(&mut s, &message(1, 1), NOW);
    assert_eq!(take_due(&mut s, NOW, 100).unwrap(), vec![order(&msgs)]);
    assert!(take_due(&mut s, NOW + 120, 100).unwrap().is_empty());
}

#[test]
fn replicated_ack_marks_once() {
    let mut s = store();
    let acks = subscribe_kind(&mut s, 1, 1, SubKind::Acks);
    let m = acked_message(1, NOW + 86_400);
    deposit_at(&mut s, &m, NOW);
    let a = ack_of(&m).encode();
    assert_eq!(
        rules::deposit(&mut s, &policy(), &a, 0, None, NOW + 1).unwrap(),
        Ok(())
    );
    assert_eq!(take_due(&mut s, NOW + 1, 100).unwrap(), vec![order(&acks)]);
    // The same ack arriving again by replication is already known.
    assert_eq!(
        rules::store_copy(&mut s, &policy(), &a, 0, None, NOW + 120).unwrap(),
        Ok(())
    );
    assert!(take_due(&mut s, NOW + 120, 100).unwrap().is_empty());
}

#[test]
fn ack_arriving_by_replication_marks_ack_subscribers() {
    let mut s = store();
    let acks = subscribe_kind(&mut s, 1, 1, SubKind::Acks);
    let m = acked_message(1, NOW + 86_400);
    deposit_at(&mut s, &m, NOW);
    assert_eq!(
        rules::store_copy(&mut s, &policy(), &ack_of(&m).encode(), 0, None, NOW + 1).unwrap(),
        Ok(())
    );
    assert_eq!(take_due(&mut s, NOW + 1, 100).unwrap(), vec![order(&acks)]);
}

#[test]
fn expired_unacked_message_marks_ack_subscribers() {
    let mut s = store();
    let acks = subscribe_kind(&mut s, 1, 1, SubKind::Acks);
    subscribe_kind(&mut s, 1, 2, SubKind::Messages);
    let m = message(1, 1);
    let m = Packet {
        expires_at: u32::try_from(NOW + 60).unwrap(),
        ..m
    };
    deposit_at(&mut s, &m, NOW);
    // Drain the message subscriber's own wake-up.
    assert_eq!(take_due(&mut s, NOW, 100).unwrap().len(), 1);
    // Not expired yet: nothing marked.
    let (_, _, marked) = s.purge_expired_batch(NOW + 59, 100).unwrap();
    assert!(!marked);
    let (removed, more, marked) = s.purge_expired_batch(NOW + 61, 100).unwrap();
    assert_eq!((removed, more, marked), (1, false, true));
    assert_eq!(take_due(&mut s, NOW + 61, 100).unwrap(), vec![order(&acks)]);
}

#[test]
fn acked_message_purge_does_not_mark() {
    let mut s = store();
    let acks = subscribe_kind(&mut s, 1, 1, SubKind::Acks);
    let m = acked_message(1, NOW + 60);
    deposit_at(&mut s, &m, NOW);
    assert_eq!(
        rules::deposit(&mut s, &policy(), &ack_of(&m).encode(), 0, None, NOW + 1).unwrap(),
        Ok(())
    );
    assert_eq!(take_due(&mut s, NOW + 1, 100).unwrap(), vec![order(&acks)]);
    // The message is gone with its ack; purging just past the expiry of both
    // marks nothing again, and the subscription is still there (unexpired).
    let late = NOW + 86_401;
    assert!(day_of(late) <= today() + 1);
    let (removed, _, marked) = s.purge_expired_batch(late, 100).unwrap();
    assert_eq!(removed, 0, "the ack row stays a day past its expiry");
    assert!(!marked);
    let subs: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM subscriptions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(subs, 1);
    assert!(take_due(&mut s, late, 100).unwrap().is_empty());
    // Its purge after the grace marks nothing either.
    let after = late + barking_packet::ACK_GRACE_SECS;
    let (removed, _, marked) = s.purge_expired_batch(after, 100).unwrap();
    assert!(removed >= 1, "the ack row expired");
    assert!(!marked);
}

#[test]
fn resubscribe_with_another_kind_is_refused() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let sb = subscribe_kind(&mut s, 1, 1, SubKind::Messages);
    let other = Subscription {
        kind: SubKind::Acks,
        sealed: vec![0x55; 80],
        ..sb.clone()
    };
    assert_eq!(
        try_subscribe(&mut s, &cfg, &other),
        Err(ErrorReason::Malformed)
    );
    // Untouched: same kind, same sealed token.
    assert_eq!(kind_of(&s, 1), 0);
    let sealed: Vec<u8> = s
        .conn()
        .query_row("SELECT sealed FROM subscriptions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sealed, sb.sealed);
    // Same kind: still a replacement.
    assert_eq!(try_subscribe(&mut s, &cfg, &sb), Ok(()));
}

#[test]
fn cap_is_per_kind() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let of = |cancel: u8, kind: SubKind| Subscription {
        kind,
        ..raw_sub(1, cancel)
    };
    for c in 1..=4 {
        assert_eq!(
            try_subscribe(&mut s, &cfg, &of(c, SubKind::Messages)),
            Ok(())
        );
    }
    for c in 11..=14 {
        assert_eq!(try_subscribe(&mut s, &cfg, &of(c, SubKind::Acks)), Ok(()));
    }
    assert_eq!(
        try_subscribe(&mut s, &cfg, &of(15, SubKind::Acks)),
        Err(ErrorReason::MailboxFull)
    );
    assert_eq!(
        try_subscribe(&mut s, &cfg, &of(5, SubKind::Messages)),
        Err(ErrorReason::MailboxFull)
    );
}

#[test]
fn known_packet_does_not_mark() {
    let mut s = store();
    subscribe_ok(&mut s, 1, 1);
    let p = message(1, 1);
    deposit_at(&mut s, &p, NOW);
    assert_eq!(take_due(&mut s, NOW, 100).unwrap().len(), 1);
    // The replicated copy of the same message is already known.
    assert_eq!(
        rules::store_copy(&mut s, &policy(), &p.encode(), 0, None, NOW + 120).unwrap(),
        Ok(())
    );
    assert!(take_due(&mut s, NOW + 120, 100).unwrap().is_empty());
}

#[test]
fn subscribe_day_bounds() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let at = |day: u32, cancel: u8| Subscription {
        expires_day: day,
        ..raw_sub(1, cancel)
    };
    assert_eq!(try_subscribe(&mut s, &cfg, &at(today(), 1)), Ok(()));
    assert_eq!(
        try_subscribe(&mut s, &cfg, &at(today() + MAX_EXPIRY_DAYS, 2)),
        Ok(())
    );
    assert_eq!(
        try_subscribe(&mut s, &cfg, &at(today() - 1, 3)),
        Err(ErrorReason::Expired)
    );
    assert_eq!(
        try_subscribe(&mut s, &cfg, &at(today() + MAX_EXPIRY_DAYS + 1, 3)),
        Err(ErrorReason::TooFarInFuture)
    );
}

#[test]
fn subscribe_caps() {
    let mut s = store();
    let cfg = WakeConfig::default();
    for c in 1..=4 {
        assert_eq!(try_subscribe(&mut s, &cfg, &raw_sub(1, c)), Ok(()));
    }
    assert_eq!(
        try_subscribe(&mut s, &cfg, &raw_sub(1, 5)),
        Err(ErrorReason::MailboxFull)
    );
    // Same (mailbox, cancel_hash): replacement, not counted against the cap.
    assert_eq!(try_subscribe(&mut s, &cfg, &raw_sub(1, 2)), Ok(()));
    let count: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM subscriptions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 4);
    // Another mailbox is unaffected by the per-mailbox cap.
    assert_eq!(try_subscribe(&mut s, &cfg, &raw_sub(2, 1)), Ok(()));

    let mut s = store();
    let cfg = WakeConfig {
        max_subscriptions: 1,
        ..WakeConfig::default()
    };
    assert_eq!(try_subscribe(&mut s, &cfg, &raw_sub(1, 1)), Ok(()));
    assert_eq!(
        try_subscribe(&mut s, &cfg, &raw_sub(2, 1)),
        Err(ErrorReason::NodeFull)
    );
    // Replacement still works when the node is full.
    assert_eq!(try_subscribe(&mut s, &cfg, &raw_sub(1, 1)), Ok(()));
}

#[test]
fn subscribe_rejects_bad_relay() {
    let mut s = store();
    let cfg = WakeConfig::default();
    for host in ["127.0.0.1", "::1", "10.0.0.1", &"a".repeat(300)] {
        let sb = Subscription {
            relay: relay(host),
            ..raw_sub(1, 1)
        };
        assert_eq!(
            try_subscribe(&mut s, &cfg, &sb),
            Err(ErrorReason::Malformed),
            "{host}"
        );
    }
    let port0 = Subscription {
        relay: RelayRef {
            port: 0,
            ..relay("relay.example.org")
        },
        ..raw_sub(1, 1)
    };
    assert_eq!(
        try_subscribe(&mut s, &cfg, &port0),
        Err(ErrorReason::Malformed)
    );
    let big = Subscription {
        sealed: vec![1; MAX_SEALED + 1],
        ..raw_sub(1, 1)
    };
    assert_eq!(
        try_subscribe(&mut s, &cfg, &big),
        Err(ErrorReason::Malformed)
    );
    let empty = Subscription {
        sealed: vec![],
        ..raw_sub(1, 1)
    };
    assert_eq!(
        try_subscribe(&mut s, &cfg, &empty),
        Err(ErrorReason::Malformed)
    );
}

#[test]
fn subscribe_disabled_and_weak_pow() {
    let mut s = store();
    let off = WakeConfig {
        enabled: false,
        ..WakeConfig::default()
    };
    assert_eq!(
        try_subscribe(&mut s, &off, &raw_sub(1, 1)),
        Err(ErrorReason::Unsupported)
    );
    let sb = raw_sub(1, 1);
    let bad = (0u64..)
        .find(|n| !pow::check(&subscription_hash(&sb), &sb.mailbox, *n, 8))
        .unwrap();
    assert_eq!(
        subscribe(&mut s, &WakeConfig::default(), 8, &sb, bad, None, NOW).unwrap(),
        Err(ErrorReason::PowTooWeak)
    );
}

#[test]
fn unsubscribe_needs_the_secret() {
    let mut s = store();
    subscribe_ok(&mut s, 1, 1);
    unsubscribe(&mut s, &mb(1), &[99; 32]).unwrap();
    deposit_at(&mut s, &message(1, 1), NOW);
    assert_eq!(take_due(&mut s, NOW, 100).unwrap().len(), 1);
    unsubscribe(&mut s, &mb(1), &[1; 32]).unwrap();
    deposit_at(&mut s, &message(2, 1), NOW + 120);
    assert!(take_due(&mut s, NOW + 120, 100).unwrap().is_empty());
    // Silent when nothing matches.
    unsubscribe(&mut s, &mb(1), &[1; 32]).unwrap();
}

#[test]
fn purge_drops_expired_subscriptions() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let expiring = Subscription {
        expires_day: today(),
        ..raw_sub(1, 1)
    };
    assert_eq!(try_subscribe(&mut s, &cfg, &expiring), Ok(()));
    // A later expiry must survive the purge.
    let keeper = Subscription {
        expires_day: today() + 2,
        ..raw_sub(1, 2)
    };
    assert_eq!(try_subscribe(&mut s, &cfg, &keeper), Ok(()));
    let count = |s: &NodeStore| -> i64 {
        s.conn()
            .query_row("SELECT COUNT(*) FROM subscriptions", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count(&s), 2);
    // Purging on the same day removes nothing.
    s.purge_expired(NOW).unwrap();
    assert_eq!(count(&s), 2);
    // The next day, the expired row is deleted and the other one kept.
    let removed = s.purge_expired(NOW + 86_400).unwrap();
    assert_eq!(removed, 1);
    assert_eq!(count(&s), 1);
    let left: Vec<u8> = s
        .conn()
        .query_row("SELECT sealed FROM subscriptions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, keeper.sealed);
}

#[test]
fn expired_subscription_is_not_marked_before_purge() {
    let mut s = store();
    let sb = Subscription {
        expires_day: today(),
        ..raw_sub(1, 1)
    };
    assert_eq!(try_subscribe(&mut s, &WakeConfig::default(), &sb), Ok(()));
    // Next day, purge has not run yet: the expired subscription stays silent.
    let tx = s.conn_mut().transaction().unwrap();
    mark_new_message(&tx, &mb(1), NOW + 86_400).unwrap();
    tx.commit().unwrap();
    assert!(take_due(&mut s, NOW + 86_400, 100).unwrap().is_empty());
}

#[test]
fn take_due_respects_max_and_drops_undecodable_relays() {
    let mut s = store();
    for c in 1..=3 {
        subscribe_ok(&mut s, 1, c);
    }
    deposit_at(&mut s, &message(1, 1), NOW);
    assert_eq!(take_due(&mut s, NOW, 2).unwrap().len(), 2);
    assert_eq!(take_due(&mut s, NOW, 2).unwrap().len(), 1);
    subscribe_ok(&mut s, 2, 1);
    s.conn()
        .execute(
            "UPDATE subscriptions SET relay=x'ff', pending=1 WHERE mailbox=?1",
            params![&mb(2).0[..]],
        )
        .unwrap();
    assert!(take_due(&mut s, NOW + 60, 100).unwrap().is_empty());
    let left: i64 = s
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM subscriptions WHERE mailbox=?1",
            params![&mb(2).0[..]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn config_wake_section() {
    use crate::config::Config;
    let c = Config::parse("[wake]\nenabled = false\nmax_subscriptions = 10\n").unwrap();
    assert_eq!(
        c.wake,
        WakeConfig {
            enabled: false,
            max_subscriptions: 10
        }
    );
    assert!(Config::parse("[wake]\nbogus = 1\n").is_err());
    let d = Config::parse("").unwrap();
    assert_eq!(d.wake, WakeConfig::default());
    assert!(d.wake.enabled);
    assert_eq!(d.wake.max_subscriptions, 1_000_000);
}

#[tokio::test(start_paused = true)]
async fn wake_signal_is_silent_until_armed() {
    use std::time::Duration;
    let s = WakeSignal::new(false);
    // No subscription on the node: a new message wakes nobody.
    s.message_arrived();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), s.notified())
            .await
            .is_err()
    );
    s.arm();
    s.message_arrived();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), s.notified())
            .await
            .is_ok()
    );
    // Armed at startup when the database already holds subscriptions.
    let s = WakeSignal::new(true);
    s.message_arrived();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), s.notified())
            .await
            .is_ok()
    );
}

#[test]
fn has_subscriptions_reads_the_table() {
    let mut store = NodeStore::open_in_memory().unwrap();
    assert!(!has_subscriptions(&store).unwrap());
    subscribe_ok(&mut store, 1, 1);
    assert!(has_subscriptions(&store).unwrap());
}

fn device() -> SigningKey {
    SigningKey::from_bytes(&[0x21; 32])
}

/// The day key of the owner identity's introduction secret.
fn day_key(day: u32) -> [u8; 32] {
    barking_packet::intro_day_key(&[0x33; 16], day)
}

/// A message subscription on the intro mailbox of `dev` for `day`, with the
/// owner proof signed by `dev`'s key blinded for `day`.
fn owned_sub_on(dev: &SigningKey, cancel: u8, day: u32) -> (Subscription, OwnerProof) {
    let blinded = barking_packet::blind_public(&dev.verifying_key().to_bytes(), day).unwrap();
    let sb = Subscription {
        mailbox: barking_packet::intro_mailbox_blinded(&blinded, day, &day_key(day)),
        ..raw_sub(0, cancel)
    };
    let (_, sig) = barking_packet::sign_blinded(dev, day, &owner_message(&sb, day, &blinded));
    let owner = OwnerProof {
        day,
        blinded,
        day_key: day_key(day),
        sig,
    };
    (sb, owner)
}

fn owned_sub(dev: &SigningKey, cancel: u8) -> (Subscription, OwnerProof) {
    owned_sub_on(dev, cancel, today())
}

fn try_owned(
    s: &mut NodeStore,
    cfg: &WakeConfig,
    sb: &Subscription,
    owner: &OwnerProof,
) -> core::result::Result<(), ErrorReason> {
    subscribe(s, cfg, BITS, sb, solve(sb), Some(owner), NOW).unwrap()
}

/// An unproved subscription of a third party on `mailbox`.
fn third_party(mailbox: MailboxId, cancel: u8) -> Subscription {
    Subscription {
        mailbox,
        ..raw_sub(0, cancel)
    }
}

/// `owned` of the row identified by `cancel`; `None` if absent.
fn owned_of(s: &NodeStore, cancel: u8) -> Option<i64> {
    s.conn()
        .query_row(
            "SELECT owned FROM subscriptions WHERE cancel_hash=?1",
            params![&cancel_hash(&[cancel; 32])[..]],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
}

fn rows_in(s: &NodeStore, mailbox: &MailboxId) -> i64 {
    s.conn()
        .query_row(
            "SELECT COUNT(*) FROM subscriptions WHERE mailbox=?1",
            params![&mailbox.0[..]],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn owned_takes_oldest_third_party_slot() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let (sb, owner) = owned_sub(&device(), 9);
    for c in 1..=4 {
        assert_eq!(
            try_subscribe(&mut s, &cfg, &third_party(sb.mailbox, c)),
            Ok(())
        );
        assert_eq!(owned_of(&s, c), Some(0));
    }
    assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    assert_eq!(rows_in(&s, &sb.mailbox), 4);
    assert_eq!(owned_of(&s, 1), None);
    assert_eq!(owned_of(&s, 9), Some(1));
}

#[test]
fn owned_eviction_prefers_unowned_rows() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let (first, first_owner) = owned_sub(&device(), 1);
    assert_eq!(try_owned(&mut s, &cfg, &first, &first_owner), Ok(()));
    for c in 2..=4 {
        assert_eq!(
            try_subscribe(&mut s, &cfg, &third_party(first.mailbox, c)),
            Ok(())
        );
    }
    let (sb, owner) = owned_sub(&device(), 9);
    assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    // The oldest unproved row goes, not the older proved one.
    assert_eq!(owned_of(&s, 1), Some(1));
    assert_eq!(owned_of(&s, 2), None);
    assert_eq!(rows_in(&s, &sb.mailbox), 4);
}

#[test]
fn owned_evicts_oldest_owned_when_all_owned() {
    let mut s = store();
    let cfg = WakeConfig::default();
    for c in 1..=4 {
        let (sb, owner) = owned_sub(&device(), c);
        assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    }
    let (sb, owner) = owned_sub(&device(), 5);
    assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    assert_eq!(owned_of(&s, 1), None);
    assert_eq!(owned_of(&s, 5), Some(1));
    assert_eq!(rows_in(&s, &sb.mailbox), 4);
}

#[test]
fn unowned_cannot_replace_owned_row() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let (sb, owner) = owned_sub(&device(), 7);
    assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    let hijack = Subscription {
        sealed: vec![0x66; 80],
        ..sb.clone()
    };
    assert_eq!(
        try_subscribe(&mut s, &cfg, &hijack),
        Err(ErrorReason::MailboxFull)
    );
    let sealed: Vec<u8> = s
        .conn()
        .query_row("SELECT sealed FROM subscriptions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sealed, sb.sealed);
    assert_eq!(owned_of(&s, 7), Some(1));
}

#[test]
fn owned_replacement_keeps_the_row_proved() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let (sb, owner) = owned_sub(&device(), 7);
    assert_eq!(try_subscribe(&mut s, &cfg, &sb), Ok(()));
    assert_eq!(owned_of(&s, 7), Some(0));
    // A proved replacement marks an unproved row as proved.
    assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    assert_eq!(owned_of(&s, 7), Some(1));
}

#[test]
fn unowned_still_refused_when_full() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let (sb, _) = owned_sub(&device(), 9);
    for c in 1..=4 {
        assert_eq!(
            try_subscribe(&mut s, &cfg, &third_party(sb.mailbox, c)),
            Ok(())
        );
    }
    assert_eq!(
        try_subscribe(&mut s, &cfg, &third_party(sb.mailbox, 5)),
        Err(ErrorReason::MailboxFull)
    );
    assert_eq!(rows_in(&s, &sb.mailbox), 4);
}

#[test]
fn owned_proof_bound_to_content() {
    let mut s = store();
    let (sb, owner) = owned_sub(&device(), 1);
    let other = Subscription {
        cancel_hash: cancel_hash(&[2; 32]),
        ..sb
    };
    assert_eq!(
        try_owned(&mut s, &WakeConfig::default(), &other, &owner),
        Err(ErrorReason::Malformed)
    );
    assert_eq!(rows_in(&s, &other.mailbox), 0);
}

#[test]
fn owned_foreign_sig_key_refused() {
    let mut s = store();
    let (victim, victim_owner) = owned_sub(&device(), 1);
    let attacker = SigningKey::from_bytes(&[0x99; 32]);
    let day = today();
    // The attacker's own blinded key, or the victim's signed by the
    // attacker: neither proves the victim's mailbox.
    let (_, own) = owned_sub(&attacker, 2);
    let (_, sig) =
        barking_packet::sign_blinded(&attacker, day, &owner_message(&victim, day, &own.blinded));
    for owner in [
        OwnerProof {
            day,
            blinded: own.blinded,
            day_key: own.day_key,
            sig,
        },
        OwnerProof {
            sig,
            ..victim_owner
        },
    ] {
        assert_eq!(
            try_owned(&mut s, &WakeConfig::default(), &victim, &owner),
            Err(ErrorReason::Malformed)
        );
    }
}

#[test]
fn owned_acks_refused() {
    let mut s = store();
    let dev = device();
    let (sb, _) = owned_sub(&dev, 1);
    let acks = Subscription {
        kind: SubKind::Acks,
        ..sb
    };
    let day = today();
    let blinded = barking_packet::blind_public(&dev.verifying_key().to_bytes(), day).unwrap();
    let (_, sig) = barking_packet::sign_blinded(&dev, day, &owner_message(&acks, day, &blinded));
    let owner = OwnerProof {
        day,
        blinded,
        day_key: day_key(day),
        sig,
    };
    assert_eq!(
        try_owned(&mut s, &WakeConfig::default(), &acks, &owner),
        Err(ErrorReason::Malformed)
    );
}

/// A valid proof of the owner's mailbox for another day (inside the
/// node's window) proves nothing about today's: its blinded key derives
/// another mailbox, and the day is bound in the signed message.
#[test]
fn node_rejects_proof_for_other_day() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let (today_sub, today_owner) = owned_sub(&device(), 1);
    let (_, tomorrow_owner) = owned_sub_on(&device(), 1, today() + 1);
    assert_eq!(
        try_owned(&mut s, &cfg, &today_sub, &tomorrow_owner),
        Err(ErrorReason::Malformed)
    );
    // Today's proof relabelled with tomorrow's day: refused too.
    let relabelled = OwnerProof {
        day: today() + 1,
        ..today_owner.clone()
    };
    assert_eq!(
        try_owned(&mut s, &cfg, &today_sub, &relabelled),
        Err(ErrorReason::Malformed)
    );
    assert_eq!(rows_in(&s, &today_sub.mailbox), 0);
    // Control: today's own proof.
    assert_eq!(try_owned(&mut s, &cfg, &today_sub, &today_owner), Ok(()));
}

#[test]
fn owned_day_window() {
    let mut s = store();
    let cfg = WakeConfig::default();
    let at = |day: u32, cancel: u8| owned_sub_on(&device(), cancel, day);
    let (sb, owner) = at(today() - 1, 1);
    assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    let (sb, owner) = at(today() - 2, 2);
    assert_eq!(
        try_owned(&mut s, &cfg, &sb, &owner),
        Err(ErrorReason::Expired)
    );
    // Inclusive upper bound. `sub.expires_day` stays `today + 1` (from
    // `raw_sub`), inside precheck's own window: only the proof day varies.
    let (sb, owner) = at(today() + MAX_EXPIRY_DAYS, 4);
    assert!(sb.expires_day <= today() + MAX_EXPIRY_DAYS);
    assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    let (sb, owner) = at(today() + MAX_EXPIRY_DAYS + 1, 3);
    assert_eq!(
        try_owned(&mut s, &cfg, &sb, &owner),
        Err(ErrorReason::TooFarInFuture)
    );
}

#[test]
fn owned_eviction_ignores_node_full() {
    let mut s = store();
    let cfg = WakeConfig {
        max_subscriptions: 4,
        ..WakeConfig::default()
    };
    let (sb, owner) = owned_sub(&device(), 9);
    for c in 1..=4 {
        assert_eq!(
            try_subscribe(&mut s, &cfg, &third_party(sb.mailbox, c)),
            Ok(())
        );
    }
    assert_eq!(try_owned(&mut s, &cfg, &sb, &owner), Ok(()));
    assert_eq!(owned_of(&s, 9), Some(1));
}

#[test]
fn max_expiry_days_is_fixed_by_protocol_4() {
    // The protocol 4 lifetime (7 days) plus two, whatever the client's own
    // lifetime (`DEFAULT_TTL_SECS`, the revert switch).
    assert_eq!(MAX_EXPIRY_DAYS, 9);
    assert_eq!(
        MAX_EXPIRY_DAYS,
        (barking_proto::P4_LIFETIME_SECS / 86_400) as u32 + 2
    );
}

/// The finding behind `[info] probe_relays`: a relay that only a
/// subscription names is never probed, and reads `Unknown` exactly as on a
/// node without that subscription. Only the configured relay is probed.
#[tokio::test]
async fn subscriptions_never_choose_the_probed_relays() {
    use crate::info::{InfoState, measure};
    use barking_proto::PushLink;
    use probe::Prober;
    use probe::tests::{Fake, at};

    let x = relay("relay.example.org");
    let y = at("configured.example.org", NodeId([9; 32]));
    let fake = Fake::default();
    fake.set_up(&["relay.example.org", "configured.example.org"]);
    let cfg = WakeConfig::default();
    let mut reports = Vec::new();
    for subscribed in [true, false] {
        let mut s = store();
        if subscribed {
            let a = raw_sub(1, 1);
            assert_eq!(a.relay, x);
            assert_eq!(try_subscribe(&mut s, &cfg, &a), Ok(()));
        }
        let info = InfoState::new(1000, &cfg, 5);
        info.update(measure(&s).unwrap());
        let mut p = Prober::new(fake.clone(), std::slice::from_ref(&y));
        info.set_probed(p.round().await);
        info.update(measure(&s).unwrap());
        assert_eq!(fake.calls(), vec![y.clone()], "only the configured relay");
        assert_eq!(info.snapshot(Some(y.id)).push_link, Some(PushLink::Ok));
        let r = info.snapshot(Some(x.id));
        assert_eq!(r.push_link, Some(PushLink::Unknown));
        reports.push(r.push_link);
    }
    assert_eq!(reports[0], reports[1]);
}
