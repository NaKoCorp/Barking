//! Test helpers: node keys that solve the 20-bit identifier puzzle.
//!
//! Seeds come from the node test harness (`barking_node::testing`).

use std::net::{Ipv4Addr, SocketAddrV4};

use barking_proto::{NodeId, NodeRecord};

pub(crate) use barking_node::testing::key;

pub(crate) fn id_of(n: usize) -> NodeId {
    NodeId::from_public_key(&key(n).verifying_key())
}

/// Address `10.<a>.<b>.<host>:4000`.
pub(crate) fn addr(a: u8, b: u8, host: u8) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(10, a, b, host), 4000)
}

/// Record of key `n` at a distinct /24 (`10.0.n.1`), issued at `now`.
pub(crate) fn record(n: usize, now: u64) -> NodeRecord {
    record_at(n, addr(0, n as u8, 1), now)
}

pub(crate) fn record_at(n: usize, at: SocketAddrV4, now: u64) -> NodeRecord {
    NodeRecord::sign(&key(n), Some(at), None, now)
}

/// A core with a session and a send queue: Bob, after receiving Alice's
/// first message (his receipt is queued) and replying on the session.
/// Returns the temporary directory (to keep alive) and Bob's core.
pub(crate) fn subject(now: u64) -> (tempfile::TempDir, barking_core::Core) {
    let (dir, bob, _) = subject_with_ack(now);
    (dir, bob)
}

/// `subject`, plus Alice's first message (encoded packets), already
/// received by Bob.
pub(crate) fn subject_with_hello(
    now: u64,
) -> (tempfile::TempDir, barking_core::Core, Vec<Vec<u8>>) {
    let (dir, bob, _, hello) = build_subject(now, false);
    (dir, bob, hello)
}

/// `subject`, plus Alice's receipt for Bob's reply (encoded), as a node
/// would serve it in the reply's mailbox.
pub(crate) fn subject_with_ack(now: u64) -> (tempfile::TempDir, barking_core::Core, Vec<u8>) {
    subject_with_ack_at(now, now)
}

/// `subject_with_ack`, Alice receiving Bob's reply (and sealing her
/// receipt) at `ack_at` rather than at `now`.
pub(crate) fn subject_with_ack_at(
    now: u64,
    ack_at: u64,
) -> (tempfile::TempDir, barking_core::Core, Vec<u8>) {
    let (dir, bob, ack, _) = build_subject_at(now, false, ack_at);
    (dir, bob, ack)
}

/// `subject`, where Bob also sent a second message the next day (another
/// session mailbox).
pub(crate) fn subject_two_messages(now: u64) -> (tempfile::TempDir, barking_core::Core) {
    let (dir, bob, _, _) = build_subject(now, true);
    (dir, bob)
}

type Subject = (tempfile::TempDir, barking_core::Core, Vec<u8>, Vec<Vec<u8>>);

fn build_subject(now: u64, second: bool) -> Subject {
    build_subject_at(now, second, now)
}

fn build_subject_at(now: u64, second: bool, ack_at: u64) -> Subject {
    use barking_core::{Core, ReceiveOutcome};
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    let dir = tempfile::tempdir().unwrap();
    let mut rng = StdRng::seed_from_u64(7);
    let (mut alice, _) = Core::create(
        &dir.path().join("alice.db"),
        &[1; 32],
        "alice",
        now,
        &mut rng,
    )
    .unwrap();
    let (mut bob, _) =
        Core::create(&dir.path().join("bob.db"), &[2; 32], "bob", now, &mut rng).unwrap();
    let card_a = alice.contact_card("Alice").unwrap();
    let card_b = bob.contact_card("Bob").unwrap();
    let fa = bob
        .add_contact(&card_a, Some("alice"), now, &mut rng)
        .unwrap();
    let fb = alice
        .add_contact(&card_b, Some("bob"), now, &mut rng)
        .unwrap();
    let mut hello = Vec::new();
    for p in alice.send_text(&fb, "hello", now, &mut rng).unwrap() {
        bob.receive(&p.encode(), "test", now, &mut rng).unwrap();
        hello.push(p.encode());
    }
    // Alice's first packet got her my rescue certificate (spec §7.2); it
    // reached her and her receipt came back, so only my receipt for "hello"
    // waits, then the reply.
    hand_over_certificate(&mut bob, &mut alice, now, &mut rng);
    let mut ack = None;
    for p in bob.send_text(&fa, "hi", now, &mut rng).unwrap() {
        if let ReceiveOutcome::Message { ack: a, .. } = alice
            .receive(&p.encode(), "test", ack_at, &mut rng)
            .unwrap()
        {
            ack = Some(a.encode());
        }
    }
    if second {
        bob.send_text(&fa, "again", now + 86_400, &mut rng).unwrap();
    }
    (dir, bob, ack.unwrap(), hello)
}

/// Hands `from`'s queued rescue certificate (its only queued message) to
/// `to`, and `to`'s receipt for it back to `from`: afterwards `from` has no
/// message left in its send queue.
pub(crate) fn hand_over_certificate(
    from: &mut barking_core::Core,
    to: &mut barking_core::Core,
    now: u64,
    rng: &mut impl rand::CryptoRng,
) {
    use barking_packet::{Kind, Packet};
    use std::collections::HashSet;

    let messages = |c: &mut barking_core::Core, kind: Kind| -> Vec<Vec<u8>> {
        c.pending_outbox(now)
            .unwrap()
            .into_iter()
            .filter(|b| Packet::decode(b).is_ok_and(|p| p.kind == kind))
            .collect()
    };
    let certs = messages(from, Kind::Message);
    assert_eq!(certs.len(), 1, "one rescue certificate queued");
    let acks_before: HashSet<Vec<u8>> = messages(to, Kind::Ack).into_iter().collect();
    to.receive(&certs[0], "test", now, rng).unwrap();
    let receipts: Vec<Vec<u8>> = messages(to, Kind::Ack)
        .into_iter()
        .filter(|b| !acks_before.contains(b))
        .collect();
    assert_eq!(receipts.len(), 1, "one receipt for the certificate");
    from.receive(&receipts[0], "test", now, rng).unwrap();
    assert!(messages(from, Kind::Message).is_empty());
}
