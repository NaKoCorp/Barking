use rand::SeedableRng;
use rand::rngs::StdRng;

use barking_proto::push::{SealKey, open};

use super::*;
use crate::test_support::{id_of, subject};

const NOW: u64 = 1_800_000_000;
const M: SubKind = SubKind::Messages;
const A: SubKind = SubKind::Acks;

fn today() -> u32 {
    day_of(NOW)
}

/// The relay's sealing key of `cfg`, from a test-only secret.
static SEAL_KEY: std::sync::LazyLock<SealKey> =
    std::sync::LazyLock::new(|| SealKey::from_secret(&[5; 32]));

fn mb(n: u8) -> MailboxId {
    MailboxId([n; 16])
}

fn cfg(token: u8) -> PushConfig {
    PushConfig {
        relay: RelayRef {
            host: "relay.example.org".into(),
            port: 443,
            id: id_of(9),
        },
        seal_public: Box::new(*SEAL_KEY.public()),
        seal_key_id: 1,
        apns_token: vec![token; 32],
        env: ApnsEnv::Sandbox,
    }
}

/// Every mailbox is served by nodes 0..5 (its five responsibles), best first.
fn ranked(_: &MailboxId) -> Vec<NodeId> {
    (0..5).map(id_of).collect()
}

fn state_for(c: &PushConfig) -> PushState {
    let mut s = PushState::default();
    s.apply_config(Some(c), today());
    s
}

fn subbed(s: &mut PushState, m: MailboxId, day: u32, nodes: &[usize]) {
    subbed_kind(s, m, M, day, nodes);
}

fn subbed_kind(s: &mut PushState, m: MailboxId, kind: SubKind, day: u32, nodes: &[usize]) {
    for &n in nodes {
        s.note_subscribed(m, kind, day, id_of(n), [n as u8; 32]);
    }
}

#[test]
fn fresh_state_subscribes_three_nodes_per_mailbox() {
    let c = cfg(1);
    assert_eq!(WAKE_NODES, 3);
    let wanted = [(mb(1), today(), M), (mb(2), today() + 1, M)];
    let plan = plan_push(&state_for(&c), Some(&c), &wanted, ranked, NOW);
    assert_eq!(
        plan.subscribe,
        vec![
            (mb(1), M, id_of(0)),
            (mb(1), M, id_of(1)),
            (mb(1), M, id_of(2)),
            (mb(2), M, id_of(0)),
            (mb(2), M, id_of(1)),
            (mb(2), M, id_of(2)),
        ]
    );
    assert!(plan.unsubscribe.is_empty());
    assert!(plan.forget.is_empty());
}

#[test]
fn kept_nodes_stay_and_missing_are_completed() {
    let c = cfg(1);
    let mut s = state_for(&c);
    // Node 3 is subscribed (not among the best): it stays, nodes 0 and 1
    // complete it.
    subbed(&mut s, mb(1), today(), &[3]);
    let plan = plan_push(&s, Some(&c), &[(mb(1), today(), M)], ranked, NOW);
    assert_eq!(
        plan.subscribe,
        vec![(mb(1), M, id_of(0)), (mb(1), M, id_of(1))]
    );
    assert!(plan.unsubscribe.is_empty());
    // Complete: nothing to do.
    subbed(&mut s, mb(1), today(), &[0, 1]);
    let plan = plan_push(&s, Some(&c), &[(mb(1), today(), M)], ranked, NOW);
    assert_eq!(plan, PushPlan::default());
}

#[test]
fn node_leaving_responsibles_is_unsubscribed() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today(), &[0, 5]);
    let plan = plan_push(&s, Some(&c), &[(mb(1), today(), M)], ranked, NOW);
    assert_eq!(plan.unsubscribe, vec![(mb(1), M, id_of(5), [5; 32])]);
    assert_eq!(
        plan.subscribe,
        vec![(mb(1), M, id_of(1)), (mb(1), M, id_of(2))]
    );
}

#[test]
fn no_wake_node_is_skipped_for_a_day() {
    let c = cfg(1);
    let mut s = state_for(&c);
    s.note_no_wake(id_of(0), NOW);
    let wanted = [(mb(1), today(), M)];
    let plan = plan_push(&s, Some(&c), &wanted, ranked, NOW);
    let without_0 = vec![
        (mb(1), M, id_of(1)),
        (mb(1), M, id_of(2)),
        (mb(1), M, id_of(3)),
    ];
    assert_eq!(plan.subscribe, without_0);
    // Still left out just before the end, back after it.
    let wanted = [(mb(1), today() + 1, M)];
    let plan = plan_push(&s, Some(&c), &wanted, ranked, NOW + NO_WAKE_SECS - 1);
    assert_eq!(plan.subscribe, without_0);
    let plan = plan_push(&s, Some(&c), &wanted, ranked, NOW + NO_WAKE_SECS);
    assert_eq!(
        plan.subscribe,
        vec![
            (mb(1), M, id_of(0)),
            (mb(1), M, id_of(1)),
            (mb(1), M, id_of(2))
        ]
    );
}

#[test]
fn token_change_resubscribes_all() {
    let old = cfg(1);
    let new = cfg(2);
    let mut s = state_for(&old);
    subbed(&mut s, mb(1), today(), &[0, 1]);
    subbed(&mut s, mb(2), today() + 1, &[0, 1]);
    let wanted = [(mb(1), today(), M), (mb(2), today() + 1, M)];
    let plan = plan_push(&s, Some(&new), &wanted, ranked, NOW);
    assert_eq!(plan.unsubscribe.len(), 4);
    assert!(plan.unsubscribe.contains(&(mb(2), M, id_of(1), [1; 32])));
    assert_eq!(plan.subscribe.len(), 2 * WAKE_NODES);
    assert!(plan.forget.is_empty());
    assert_ne!(
        PushState::config_hash_of(&old),
        PushState::config_hash_of(&new)
    );
}

#[test]
fn disabled_unsubscribes_all() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today(), &[0, 1]);
    subbed(&mut s, mb(2), today() + 1, &[2]);
    let plan = plan_push(&s, None, &[(mb(1), today(), M)], ranked, NOW);
    assert_eq!(
        plan.unsubscribe,
        vec![
            (mb(1), M, id_of(0), [0; 32]),
            (mb(1), M, id_of(1), [1; 32]),
            (mb(2), M, id_of(2), [2; 32]),
        ]
    );
    assert!(plan.subscribe.is_empty());
    assert_eq!(plan.forget, vec![(mb(1), M), (mb(2), M)]);
}

#[test]
fn past_days_are_forgotten_without_unsubscribe() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today() - 1, &[0, 1]);
    subbed(&mut s, mb(2), today(), &[0, 1, 2]);
    subbed(&mut s, mb(3), today() - 2, &[0, 1]);
    let plan = plan_push(&s, Some(&c), &[(mb(2), today(), M)], ranked, NOW);
    // Yesterday's runs until tonight on its nodes: it stays until then.
    assert_eq!(expires_day(today() - 1, M), today());
    assert_eq!(plan.forget, vec![(mb(3), M)]);
    assert!(plan.unsubscribe.is_empty());
    assert!(plan.subscribe.is_empty());
    // A past wanted day is not subscribed either, beyond the horizon neither.
    let wanted = [
        (mb(3), today() - 1, M),
        (mb(4), today() + HORIZON_DAYS, M),
        (mb(5), today() + HORIZON_DAYS + 1, M),
    ];
    let plan = plan_push(&state_for(&c), Some(&c), &wanted, ranked, NOW);
    assert!(plan.subscribe.iter().all(|(m, _, _)| *m == mb(4)));
    assert_eq!(plan.subscribe.len(), WAKE_NODES);
}

#[test]
fn collapse_same_for_all_mailboxes_same_day() {
    let c = cfg(1);
    let mut s = state_for(&c);
    let tag = s.collapse_for(WakeReason::Message, today());
    // Nothing of the mailbox enters the label, and noting subscriptions
    // never changes it.
    s.note_subscribed(mb(1), M, today(), id_of(0), [0; 32]);
    s.note_subscribed(mb(1), M, today(), id_of(1), [1; 32]);
    s.note_subscribed(mb(2), M, today(), id_of(0), [0; 32]);
    assert_eq!(s.collapse_for(WakeReason::Message, today()), tag);
    assert_eq!(s.subs[&(mb(1), M)].nodes.len(), 2);
    // Unsubscribing the last node drops the mailbox, not the label.
    s.note_unsubscribed(&mb(1), M, &id_of(0), &[0; 32]);
    s.note_unsubscribed(&mb(1), M, &id_of(1), &[1; 32]);
    assert!(!s.subs.contains_key(&(mb(1), M)));
    assert_eq!(s.collapse_for(WakeReason::Message, today()), tag);
}

#[test]
fn collapse_differs_by_reason_and_day() {
    let s = state_for(&cfg(1));
    let msg = s.collapse_for(WakeReason::Message, today());
    assert_ne!(msg, s.collapse_for(WakeReason::Receipt, today()));
    assert_ne!(msg, s.collapse_for(WakeReason::Message, today() + 1));
    assert_ne!(
        s.collapse_for(WakeReason::Receipt, today()),
        s.collapse_for(WakeReason::Receipt, today() + 1)
    );
    // Stable for the same reason and day.
    assert_eq!(msg, s.collapse_for(WakeReason::Message, today()));
}

#[test]
fn collapse_differs_between_devices() {
    let c = cfg(1);
    let (a, b) = (state_for(&c), state_for(&c));
    assert_ne!(a.label_key, b.label_key);
    assert_ne!(
        a.collapse_for(WakeReason::Message, today()),
        b.collapse_for(WakeReason::Message, today())
    );
}

#[test]
fn collapse_label_is_the_keyed_hash_of_reason_and_day() {
    let s = PushState {
        label_key: [0x5A; 32],
        ..PushState::default()
    };
    let mut msg = b"barking/v1/apns-collapse".to_vec();
    msg.push(1);
    msg.extend_from_slice(&20_000u32.to_le_bytes());
    let want = blake3::keyed_hash(&[0x5A; 32], &msg);
    assert_eq!(
        s.collapse_for(WakeReason::Receipt, 20_000),
        want.as_bytes()[..16]
    );
}

#[test]
fn label_key_survives_save_and_load() {
    let (_dir, mut core) = subject(NOW);
    let s = state_for(&cfg(1));
    s.save(&mut core).unwrap();
    assert_eq!(PushState::load(&core).unwrap().label_key, s.label_key);
}

#[test]
fn expires_day_is_day_plus_one() {
    let c = cfg(1);
    let mut rng = StdRng::seed_from_u64(4);
    let (sub, secret) = build_subscription(&c, mb(1), 100, M, [8; 16], &mut rng);
    assert_eq!(sub.expires_day, 101);
    assert_eq!(sub.mailbox, mb(1));
    assert_eq!(sub.relay, c.relay);
    assert_eq!(sub.cancel_hash, cancel_hash(&secret));
    assert!(!sub.sealed.is_empty());
    assert!(sub.sealed.len() <= barking_proto::push::MAX_SEALED);
}

#[test]
fn sealed_token_carries_expiry_and_collapse() {
    let c = cfg(1);
    let mut rng = StdRng::seed_from_u64(4);
    let (sub, _) = build_subscription(&c, mb(1), 100, M, [8; 16], &mut rng);
    let token = open(&[(1, SEAL_KEY.clone())], &sub.sealed).unwrap();
    assert_eq!(token.expires_day, 101);
    assert_eq!(token.collapse, [8; 16]);
    assert_eq!(token.apns_token, c.apns_token);
    assert_eq!(token.env, ApnsEnv::Sandbox);
}

#[test]
fn stored_node_in_no_wake_is_unsubscribed() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today(), &[0, 1, 2]);
    s.note_no_wake(id_of(0), NOW);
    let plan = plan_push(&s, Some(&c), &[(mb(1), today(), M)], ranked, NOW);
    assert_eq!(plan.unsubscribe, vec![(mb(1), M, id_of(0), [0; 32])]);
    assert_eq!(plan.subscribe, vec![(mb(1), M, id_of(3))]);
}

#[test]
fn surplus_stored_nodes_are_unsubscribed() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today(), &[0, 1, 2, 3]);
    let plan = plan_push(&s, Some(&c), &[(mb(1), today(), M)], ranked, NOW);
    assert_eq!(plan.unsubscribe, vec![(mb(1), M, id_of(3), [3; 32])]);
    assert!(plan.subscribe.is_empty());
}

#[test]
fn future_mailbox_no_longer_wanted_is_unsubscribed_and_forgotten() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today() + 2, &[0, 1]);
    subbed(&mut s, mb(2), today(), &[0, 1, 2]);
    let plan = plan_push(&s, Some(&c), &[(mb(2), today(), M)], ranked, NOW);
    assert_eq!(
        plan.unsubscribe,
        vec![(mb(1), M, id_of(0), [0; 32]), (mb(1), M, id_of(1), [1; 32])]
    );
    assert_eq!(plan.forget, vec![(mb(1), M)]);
    assert!(plan.subscribe.is_empty());
}

#[test]
fn apply_config_sets_hash_and_sets_subs_aside() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today(), &[0]);
    subbed(&mut s, mb(2), today() - 2, &[1]);
    s.apply_config(Some(&cfg(2)), today());
    assert!(s.subs.is_empty());
    // What was not cancelled still runs on its node; the expired one is gone.
    assert_eq!(s.leaving.len(), 1);
    assert_eq!(s.leaving[&(mb(1), M)].nodes, vec![(id_of(0), [0; 32])]);
    assert_eq!(s.config_hash, Some(PushState::config_hash_of(&cfg(2))));
    s.apply_config(None, today());
    assert_eq!(s.config_hash, None);
}

#[test]
fn load_save_roundtrip_and_unreadable_state() {
    let (_dir, mut core) = subject(NOW);
    assert_eq!(
        PushState::load(&core).unwrap().subs,
        PushState::default().subs
    );
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today(), &[0, 1]);
    s.note_no_wake(id_of(3), NOW);
    s.save(&mut core).unwrap();
    assert_eq!(PushState::load(&core).unwrap(), s);
    core.set_transport_state(PUSH_STATE_KEY, b"\xff\xfe garbage")
        .unwrap();
    let fresh = PushState::load(&core).unwrap();
    assert_eq!(fresh, with_key(PushState::default(), &fresh));
    let mut bytes = s.encode();
    bytes[0] = FORMAT + 1;
    assert!(PushState::decode(&bytes).is_none());
}

/// A subscription set aside is nobody's current one, and is kept until its
/// node acknowledges the cancel, is blocked, or it expires. A node that owes
/// one is chosen last.
#[test]
fn leaving_is_kept_until_it_expires() {
    let (old, new) = (cfg(1), cfg(2));
    let mut s = state_for(&old);
    subbed(&mut s, mb(1), today(), &[0]);
    let wanted = [(mb(1), today(), M)];
    let plan = plan_push(&s, Some(&new), &wanted, ranked, NOW);
    s.apply_plan(&plan, Some(&new), today());
    assert_eq!(s.config_hash, Some(PushState::config_hash_of(&new)));
    assert!(s.subs.is_empty());
    assert_eq!(s.owing_nodes(), HashSet::from([id_of(0)]));
    let plan = plan_push(&s, Some(&new), &wanted, ranked, NOW);
    assert!(plan.unsubscribe.is_empty() && plan.forget.is_empty());
    let chosen: Vec<NodeId> = plan.subscribe.iter().map(|t| t.2).collect();
    assert_eq!(chosen, [id_of(1), id_of(2), id_of(3)]);
    subbed(&mut s, mb(1), today(), &[1, 2, 3]);
    // Its last day, then the day after.
    let mut later = s.clone();
    later.apply_plan(&PushPlan::default(), Some(&new), today() + 1);
    assert_eq!(later.leaving, s.leaving);
    later.apply_plan(&PushPlan::default(), Some(&new), today() + 2);
    assert!(later.leaving.is_empty());
    // Acknowledged: only that one goes.
    s.note_unsubscribed(&mb(1), M, &id_of(0), &[0; 32]);
    assert!(s.leaving.is_empty());
    assert_eq!(s.subs[&(mb(1), M)].nodes.len(), 3);
    // Push off, and a blocked node, forgotten there too.
    let plan = plan_push(&s, None, &[], ranked, NOW);
    s.apply_plan(&plan, None, today());
    assert_eq!(s.config_hash, None);
    s.forget_node(&id_of(1));
    assert_eq!(s.leaving[&(mb(1), M)].nodes.len(), 2);
    assert_eq!(s.held().count(), 1);
    assert!(s.subscribed_nodes().is_empty());
}

/// Of an entry still wanted, only the node to cancel is set aside.
#[test]
fn apply_plan_sets_one_node_aside() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today(), &[0, 1, 2]);
    s.note_no_wake(id_of(1), NOW);
    let wanted = [(mb(1), today(), M)];
    let plan = plan_push(&s, Some(&c), &wanted, ranked, NOW);
    s.apply_plan(&plan, Some(&c), today());
    let nodes = |b: &BoxSubs| b.nodes.iter().map(|(n, _)| *n).collect::<Vec<_>>();
    assert_eq!(nodes(&s.subs[&(mb(1), M)]), [id_of(0), id_of(2)]);
    assert_eq!(nodes(&s.leaving[&(mb(1), M)]), [id_of(1)]);
}

fn hex(b: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(b)
}

fn golden_state() -> PushState {
    let mut s = PushState {
        config_hash: Some([0xAB; 32]),
        label_key: [0x5A; 32],
        ..PushState::default()
    };
    s.subs.insert(
        (MailboxId([1; 16]), M),
        BoxSubs {
            day: 20_000,
            nodes: vec![(NodeId([3; 32]), [4; 32]), (NodeId([5; 32]), [6; 32])],
        },
    );
    s.no_wake.insert(NodeId([7; 32]), 1_800_086_400);
    s
}

const FORMAT_1_HEX: &str = "0101abababababababababababababababababababababababababababababababab0101010101010101010101010101010101a09c010202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304040404040404040404040404040404040404040404040404040404040404040505050505050505050505050505050505050505050505050505050505050505060606060606060606060606060606060606060606060606060606060606060601070707070707070707070707070707070707070707070707070707070707070780c7acda06";

/// `golden_state` plus an `Acks` entry: what format 2 added.
fn golden_state_2() -> PushState {
    let mut s = golden_state();
    s.subs.insert(
        (MailboxId([8; 16]), A),
        BoxSubs {
            day: 20_001,
            nodes: vec![(NodeId([10; 32]), [11; 32])],
        },
    );
    s
}

const FORMAT_2_HEX: &str = "0201abababababababababababababababababababababababababababababababab020101010101010101010101010101010100a09c01020202020202020202020202020202020203030303030303030303030303030303030303030303030303030303030303030404040404040404040404040404040404040404040404040404040404040404050505050505050505050505050505050505050505050505050505050505050506060606060606060606060606060606060606060606060606060606060606060808080808080808080808080808080801a19c0109090909090909090909090909090909010a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b01070707070707070707070707070707070707070707070707070707070707070780c7acda06";

const FORMAT_3_HEX: &str = "0301abababababababababababababababababababababababababababababababab5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a020101010101010101010101010101010100a09c010203030303030303030303030303030303030303030303030303030303030303030404040404040404040404040404040404040404040404040404040404040404050505050505050505050505050505050505050505050505050505050505050506060606060606060606060606060606060606060606060606060606060606060808080808080808080808080808080801a19c01010a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b01070707070707070707070707070707070707070707070707070707070707070780c7acda06";

/// `golden_state_2` plus a cancel not acknowledged: what format 4 added.
fn golden_state_4() -> PushState {
    let mut s = golden_state_2();
    s.leaving.insert(
        (MailboxId([12; 16]), M),
        BoxSubs {
            day: 20_002,
            nodes: vec![(NodeId([13; 32]), [14; 32])],
        },
    );
    s
}

/// What format 4 appends to the bytes of format 3.
const FORMAT_4_TAIL_HEX: &str = "010c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c00a29c01010d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e";

/// `s` with the label key of `back` (a fresh state draws its own).
fn with_key(mut s: PushState, back: &PushState) -> PushState {
    s.label_key = back.label_key;
    s
}

#[test]
fn push_state_golden_bytes() {
    assert_eq!(FORMAT, 4);
    let golden = format!("04{}{FORMAT_4_TAIL_HEX}", &FORMAT_3_HEX[2..]);
    assert_eq!(
        hex(&golden_state_4().encode()),
        golden,
        "the stored push state changed: bump FORMAT and migrate"
    );
    let bytes = data_encoding::HEXLOWER.decode(golden.as_bytes()).unwrap();
    assert_eq!(PushState::decode(&bytes), Some(golden_state_4()));
    // Cut short: unreadable, never a state that forgot a subscription.
    assert_eq!(PushState::decode(&bytes[..bytes.len() - 1]), None);
}

/// The state the previous version stored reads whole: its subscriptions
/// keep their cancel secrets.
#[test]
fn push_state_format_3_reads() {
    let bytes = data_encoding::HEXLOWER
        .decode(FORMAT_3_HEX.as_bytes())
        .unwrap();
    assert_eq!(PushState::decode(&bytes), Some(golden_state_2()));
}

/// Blank slate before format 3. The bytes formats 1 and
/// 2 wrote (a collapse label per mailbox, no label key) read as no state:
/// the next sync starts from an empty one.
#[test]
fn push_state_old_formats_are_absent() {
    for old in [FORMAT_1_HEX, FORMAT_2_HEX] {
        let bytes = data_encoding::HEXLOWER.decode(old.as_bytes()).unwrap();
        assert_eq!(PushState::decode(&bytes), None);
        let (_dir, mut core) = subject(NOW);
        core.set_transport_state(PUSH_STATE_KEY, &bytes).unwrap();
        let loaded = PushState::load(&core).unwrap();
        assert!(loaded.subs.is_empty());
        assert_eq!(loaded.config_hash, None);
    }
}

#[test]
fn plan_push_keeps_kinds_apart() {
    let c = cfg(1);
    // The same mailbox wanted for messages and for acks: two subscriptions
    // on each node.
    let wanted = [(mb(1), today(), M), (mb(1), today(), A)];
    let plan = plan_push(&state_for(&c), Some(&c), &wanted, ranked, NOW);
    assert_eq!(
        plan.subscribe,
        vec![
            (mb(1), M, id_of(0)),
            (mb(1), M, id_of(1)),
            (mb(1), M, id_of(2)),
            (mb(1), A, id_of(0)),
            (mb(1), A, id_of(1)),
            (mb(1), A, id_of(2)),
        ]
    );
    // Held for messages, no longer awaited for acks: only the acks are
    // cancelled and forgotten.
    let mut s = state_for(&c);
    subbed_kind(&mut s, mb(1), M, today(), &[0, 1, 2]);
    subbed_kind(&mut s, mb(1), A, today(), &[3, 4]);
    let plan = plan_push(&s, Some(&c), &[(mb(1), today(), M)], ranked, NOW);
    assert!(plan.subscribe.is_empty());
    assert_eq!(
        plan.unsubscribe,
        vec![(mb(1), A, id_of(3), [3; 32]), (mb(1), A, id_of(4), [4; 32])]
    );
    assert_eq!(plan.forget, vec![(mb(1), A)]);
    // Each kind has its own nodes.
    s.note_unsubscribed(&mb(1), A, &id_of(3), &[3; 32]);
    s.note_unsubscribed(&mb(1), A, &id_of(4), &[4; 32]);
    assert!(!s.subs.contains_key(&(mb(1), A)));
    assert_eq!(s.subs[&(mb(1), M)].nodes.len(), 3);
}

#[test]
fn acks_of_yesterday_are_still_subscribed() {
    let c = cfg(1);
    // A message sealed yesterday may be acked today: its mailbox (of
    // yesterday) is still subscribed for acks, not for messages. One sealed
    // a day before the lifetime began is no longer awaited.
    let old = today() - lifetime_days() - 1;
    let wanted = [
        (mb(1), today() - 1, A),
        (mb(2), today() - 1, M),
        (mb(3), old, A),
    ];
    let plan = plan_push(&state_for(&c), Some(&c), &wanted, ranked, NOW);
    assert_eq!(
        plan.subscribe,
        vec![
            (mb(1), A, id_of(0)),
            (mb(1), A, id_of(1)),
            (mb(1), A, id_of(2))
        ]
    );
    // No longer awaited: yesterday's is cancelled (its subscription still
    // runs), older ones are forgotten.
    let mut s = state_for(&c);
    subbed_kind(&mut s, mb(1), A, today() - 1, &[0]);
    subbed_kind(&mut s, mb(3), A, old, &[1]);
    subbed_kind(&mut s, mb(4), A, old - 1, &[1]);
    let plan = plan_push(&s, Some(&c), &[], ranked, NOW);
    assert_eq!(plan.unsubscribe, vec![(mb(1), A, id_of(0), [0; 32])]);
    // The last day of `mb(3)` is today: kept until it is over.
    assert_eq!(expires_day(old, A), today());
    assert_eq!(plan.forget, vec![(mb(1), A), (mb(4), A)]);
}

#[test]
fn subscription_carries_its_kind_and_the_wake_reason() {
    let c = cfg(1);
    let mut rng = StdRng::seed_from_u64(4);
    for (kind, reason) in [(M, WakeReason::Message), (A, WakeReason::Receipt)] {
        let (sub, _) = build_subscription(&c, mb(1), 100, kind, [8; 16], &mut rng);
        assert_eq!(sub.kind, kind);
        let token = open(&[(1, SEAL_KEY.clone())], &sub.sealed).unwrap();
        assert_eq!(token.reason, reason);
        // Acks outlive the message lifetime by a day: the expiry purge may
        // run past the next midnight.
        let expires = if kind == A {
            100 + lifetime_days() + 1
        } else {
            101
        };
        assert_eq!(sub.expires_day, expires);
        assert_eq!(token.expires_day, expires);
    }
}

#[test]
fn mailbox_without_responsibles_keeps_its_subscriptions() {
    let c = cfg(1);
    let mut s = state_for(&c);
    subbed(&mut s, mb(1), today(), &[0, 1]);
    // No responsible known for the mailbox (a view without records): its
    // stored nodes are neither cancelled nor replaced, nor forgotten.
    let plan = plan_push(&s, Some(&c), &[(mb(1), today(), M)], |_| Vec::new(), NOW);
    assert_eq!(plan, PushPlan::default());
    // Wanted but without responsibles, next to a mailbox that has some.
    let wanted = [(mb(1), today(), M), (mb(2), today(), M)];
    let plan = plan_push(
        &s,
        Some(&c),
        &wanted,
        |m| if *m == mb(1) { Vec::new() } else { ranked(m) },
        NOW,
    );
    assert_eq!(
        plan.subscribe,
        vec![
            (mb(2), M, id_of(0)),
            (mb(2), M, id_of(1)),
            (mb(2), M, id_of(2))
        ]
    );
    assert!(plan.unsubscribe.is_empty() && plan.forget.is_empty());
}

#[test]
fn wake_nodes_always_meet_the_first_copies() {
    // A sender puts its first copies on CLIENT_COPIES of the RESPONSIBLES;
    // the recipient subscribes on WAKE_NODES of them. With agreeing views,
    // the two sets always share a node, so the first wake-up does not wait
    // for replication (spec §1).
    const { assert!(WAKE_NODES + crate::plan::CLIENT_COPIES > crate::RESPONSIBLES) };
    // The node keeps at most 4 subscriptions per mailbox.
    const { assert!(WAKE_NODES <= 4) };
}

#[test]
fn push_config_load_store_and_clear() {
    let (_dir, mut core) = subject(NOW);
    assert_eq!(PushConfig::load(&core).unwrap(), None);
    let c = cfg(4);
    PushConfig::store(&mut core, Some(&c)).unwrap();
    assert_eq!(PushConfig::load(&core).unwrap(), Some(c));
    PushConfig::store(&mut core, None).unwrap();
    assert_eq!(PushConfig::load(&core).unwrap(), None);
    // An unreadable config reads as push off, never as an error.
    core.set_transport_state(PUSH_CONFIG_KEY, b"\xff garbage")
        .unwrap();
    assert_eq!(PushConfig::load(&core).unwrap(), None);
}

/// Format 1 of the configuration (an X25519-only sealing key of 32 bytes):
/// `cfg(4)` with `seal_public` [7; 32], as format 1 stored it.
const PUSH_CONFIG_V1: &str = "011172656c61792e6578616d706c652e6f7267bb03f5954b3061ca9baf0b2000d6b900dcc5584bd887d0a41ce6d21290fd2df2733a07070707070707070707070707070707070707070707070707070707070707070120040404040404040404040404040404040404040404040404040404040404040400";

/// `cfg(4)` with `seal_public` [7; 1216] (a well-formed hybrid key): format
/// 2, then the relay, the key as 1216 bytes without a length prefix, the key
/// id, the APNs token and the environment.
fn push_config_golden() -> String {
    [
        "02",
        "1172656c61792e6578616d706c652e6f7267bb03",
        "f5954b3061ca9baf0b2000d6b900dcc5584bd887d0a41ce6d21290fd2df2733a",
        &"07".repeat(SEAL_PUBLIC_LEN),
        "01",
        "200404040404040404040404040404040404040404040404040404040404040404",
        "00",
    ]
    .concat()
}

#[test]
fn push_config_golden_bytes() {
    let (_dir, mut core) = subject(NOW);
    let c = PushConfig {
        seal_public: Box::new([7; SEAL_PUBLIC_LEN]),
        ..cfg(4)
    };
    assert!(barking_proto::push::relay_public_ok(&c.seal_public));
    PushConfig::store(&mut core, Some(&c)).unwrap();
    let bytes = core.transport_state(PUSH_CONFIG_KEY).unwrap().unwrap();
    assert_eq!(
        hex(&bytes),
        push_config_golden(),
        "the stored push config changed: bump its format and migrate"
    );
    assert_eq!(PushConfig::load(&core).unwrap(), Some(c));
}

/// Blank slate: only the current format reads. Format 1 (an X25519-only
/// key) and a format byte this version does not know read as push off; the
/// app sets the configuration again at launch.
#[test]
fn push_config_unknown_format_is_absent() {
    let (_dir, mut core) = subject(NOW);
    let v1 = data_encoding::HEXLOWER
        .decode(PUSH_CONFIG_V1.as_bytes())
        .unwrap();
    core.set_transport_state(PUSH_CONFIG_KEY, &v1).unwrap();
    assert_eq!(PushConfig::load(&core).unwrap(), None);
    let mut other = data_encoding::HEXLOWER
        .decode(push_config_golden().as_bytes())
        .unwrap();
    for format in [0u8, 1, 3, 0xff] {
        other[0] = format;
        core.set_transport_state(PUSH_CONFIG_KEY, &other).unwrap();
        assert_eq!(PushConfig::load(&core).unwrap(), None, "format {format}");
    }
    other[0] = 2;
    core.set_transport_state(PUSH_CONFIG_KEY, &other).unwrap();
    assert!(PushConfig::load(&core).unwrap().is_some());
}

/// A stored key clients cannot seal to (here, an ML-KEM part that does not
/// decode) reads as push off: `seal` is never handed it.
#[test]
fn push_config_with_an_unusable_key_reads_as_off() {
    let (_dir, mut core) = subject(NOW);
    let bad = PushConfig {
        seal_public: Box::new([0xff; SEAL_PUBLIC_LEN]),
        ..cfg(4)
    };
    assert!(!barking_proto::push::relay_public_ok(&bad.seal_public));
    PushConfig::store(&mut core, Some(&bad)).unwrap();
    assert_eq!(PushConfig::load(&core).unwrap(), None);
}

fn wake_prefs() -> PushPrefs {
    PushPrefs {
        instant: false,
        preview: Preview::NameOnly,
        last_wake: Some(1_763_100_000),
        invites: true,
    }
}

#[test]
fn push_prefs_default_when_absent() {
    let (_dir, core) = subject(NOW);
    assert_eq!(PushPrefs::load(&core).unwrap(), PushPrefs::default());
    assert_eq!(
        PushPrefs::default(),
        PushPrefs {
            instant: true,
            preview: Preview::NameAndText,
            last_wake: None,
            invites: true,
        }
    );
}

#[test]
fn push_prefs_default_invites_on() {
    assert!(PushPrefs::default().invites);
}

#[test]
fn push_prefs_round_trip() {
    let (_dir, mut core) = subject(NOW);
    wake_prefs().store(&mut core).unwrap();
    assert_eq!(PushPrefs::load(&core).unwrap(), wake_prefs());
    let off = PushPrefs {
        invites: false,
        ..wake_prefs()
    };
    off.store(&mut core).unwrap();
    assert_eq!(PushPrefs::load(&core).unwrap(), off);
}

#[test]
fn push_prefs_golden_bytes() {
    let (_dir, mut core) = subject(NOW);
    wake_prefs().store(&mut core).unwrap();
    let bytes = core.transport_state(PUSH_PREFS_KEY).unwrap().unwrap();
    assert_eq!(bytes[0], 0x02);
    assert_eq!(
        hex(&bytes),
        "02000101e08adbc80601",
        "the stored push prefs changed: bump their format and migrate"
    );
}

/// Blank slate: format 1 (no `invites`) reads as no preferences, the
/// defaults.
#[test]
fn push_prefs_old_format_is_absent() {
    let (_dir, mut core) = subject(NOW);
    let v1 = [0x01, 0x00, 0x01, 0x01, 0xe0, 0x8a, 0xdb, 0xc8, 0x06];
    core.set_transport_state(PUSH_PREFS_KEY, &v1).unwrap();
    assert_eq!(PushPrefs::load(&core).unwrap(), PushPrefs::default());
}

#[test]
fn push_prefs_unreadable_reads_as_default() {
    let (_dir, mut core) = subject(NOW);
    wake_prefs().store(&mut core).unwrap();
    core.set_transport_state(PUSH_PREFS_KEY, &[0x09, 0xff])
        .unwrap();
    assert_eq!(PushPrefs::load(&core).unwrap(), PushPrefs::default());
    core.set_transport_state(PUSH_PREFS_KEY, &[0x01]).unwrap();
    assert_eq!(PushPrefs::load(&core).unwrap(), PushPrefs::default());
}

#[test]
fn effective_config_none_when_instant_off() {
    let (_dir, mut core) = subject(NOW);
    let c = cfg(2);
    PushConfig::store(&mut core, Some(&c)).unwrap();
    PushPrefs {
        instant: false,
        ..PushPrefs::default()
    }
    .store(&mut core)
    .unwrap();
    assert_eq!(PushConfig::effective(&core).unwrap(), None);
    PushPrefs {
        instant: true,
        ..PushPrefs::default()
    }
    .store(&mut core)
    .unwrap();
    assert_eq!(PushConfig::effective(&core).unwrap(), Some(c));
}

#[test]
fn preview_variant_golden_bytes() {
    for (preview, byte) in [
        (Preview::NameAndText, 0u8),
        (Preview::NameOnly, 1),
        (Preview::Generic, 2),
    ] {
        assert_eq!(
            postcard::to_allocvec(&preview).unwrap(),
            [byte],
            "{preview:?} changed encoding: stored prefs would read back differently"
        );
    }
}

#[test]
fn ack_subscription_window_follows_lifetime() {
    // Derived from `DEFAULT_TTL_SECS`: with a 7-day lifetime these are
    // `T - 7` and `D + 8`.
    let t = today();
    assert_eq!(first_day(A, t), t - lifetime_days());
    assert_eq!(expires_day(t, A), t + lifetime_days() + 1);
    assert_eq!(first_day(M, t), t);
    assert_eq!(expires_day(t, M), t + 1);
}

#[test]
fn ack_subscription_within_node_bound() {
    use barking_node::wake::MAX_EXPIRY_DAYS;
    // Every sealing day an ack is still awaited for, from the oldest to today.
    let t = today();
    for d in first_day(A, t)..=t {
        assert!(
            expires_day(d, A) <= t + MAX_EXPIRY_DAYS,
            "day {d}: the node would refuse the subscription"
        );
    }
    // One day of clock slack: a node whose day already turned still takes
    // today's receipt subscription.
    assert!(expires_day(t, A) < t + MAX_EXPIRY_DAYS);
}

#[test]
fn prefer_long_lived_puts_old_nodes_last_and_only_to_fill() {
    use std::collections::HashSet;
    let n = |b: u8| NodeId([b; 32]);
    let ranked = vec![n(1), n(2), n(3), n(4), n(5)];
    let short: HashSet<NodeId> = [n(1), n(2), n(3)].into_iter().collect();
    let none = HashSet::new();
    // Protocol 4 (or not met) first, in score order; old ones only up to
    // WAKE_NODES, best first.
    assert_eq!(
        prefer_long_lived(ranked.clone(), &short, &none),
        vec![n(4), n(5), n(1)]
    );
    // Nothing known: unchanged.
    assert_eq!(prefer_long_lived(ranked.clone(), &none, &none), ranked);
    // All old: the best WAKE_NODES of them.
    let all: HashSet<NodeId> = ranked.iter().copied().collect();
    assert_eq!(
        prefer_long_lived(ranked.clone(), &all, &none),
        vec![n(1), n(2), n(3)]
    );
    // A node owing a cancel goes last and does not count.
    assert_eq!(
        prefer_long_lived(ranked, &[n(1), n(2)].into(), &[n(3)].into()),
        vec![n(4), n(5), n(1), n(3)]
    );
}

#[test]
fn debug_redacts_label_key() {
    // Final review M4: the collapse label key never leaves the device, nor
    // shows in a log.
    let s = PushState {
        label_key: [0xab; 32],
        ..PushState::default()
    };
    let shown = format!("{s:?}");
    assert!(shown.contains("label_key"), "{shown}");
    assert!(!shown.contains("171"), "{shown}");
}
