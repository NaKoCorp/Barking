use std::collections::HashSet;

use barking_proto::NodeId;
use barking_proto::admission::{DaySecret, GateRef, verify_proof};

use super::*;

/// Noon UTC on day 20 800.
const DAY: u32 = 20_800;
const NOON: u64 = DAY as u64 * DAY_SECS + 12 * 3600;
const MIDNIGHT: u64 = DAY as u64 * DAY_SECS;

fn rng() -> rand::rngs::ThreadRng {
    rand::rng()
}

fn section(days: &[u32]) -> (Section, Vec<DaySecret>) {
    let secrets: Vec<DaySecret> = days
        .iter()
        .map(|d| DaySecret::generate(*d).unwrap())
        .collect();
    let section = Section {
        open: false,
        gates: vec![GateRef {
            id: NodeId([7; 32]),
            host: "gate.test".into(),
            port: 7700,
            seal: Box::new([0; barking_proto::push::SEAL_PUBLIC_LEN]),
        }],
        keys: secrets.iter().map(|s| s.public().unwrap()).collect(),
    };
    (section, secrets)
}

/// `n` tokens for the key of `secret`, signed as the gate would.
fn issue(secret: &DaySecret, n: usize) -> Vec<Token> {
    let key = secret.public().unwrap();
    let mut batch = Batch::new(&key, &mut rng()).unwrap();
    batch.pending.truncate(n);
    batch.blinded.truncate(n * BLINDED_BYTES);
    let signed: Vec<u8> = batch
        .blinded
        .as_chunks::<BLINDED_BYTES>()
        .0
        .iter()
        .flat_map(|b| secret.sign(b).unwrap())
        .collect();
    batch.finish(&key, IssueAnswer::Signed(signed)).unwrap()
}

#[test]
fn refill_rhythm_today_low_then_tomorrow_after_its_delay() {
    let (section, secrets) = section(&[DAY, DAY + 1]);
    let mut r = Reserve::default();
    // Nothing held: today first.
    assert_eq!(r.due(NOON, &section, &mut rng()), Some(DAY));
    r.add(DAY, issue(&secrets[0], LOW_WATER));
    // Today at the low mark: tomorrow, once the day's random delay passed.
    r.due(MIDNIGHT, &section, &mut rng());
    let (day, delay) = r.ahead_after.unwrap();
    assert_eq!(day, DAY);
    assert!(delay < AHEAD_JITTER_SECS);
    if delay > 0 {
        assert_eq!(r.due(MIDNIGHT + delay - 1, &section, &mut rng()), None);
    }
    assert_eq!(r.due(MIDNIGHT + delay, &section, &mut rng()), Some(DAY + 1));
    assert_eq!(r.ahead_after, Some((DAY, delay)), "one delay per day");
    r.add(DAY + 1, issue(&secrets[1], LOW_WATER));
    assert_eq!(r.due(NOON, &section, &mut rng()), None, "both days stocked");
    // Today worn under the low mark: one more batch for today.
    r.proof([1; 32], NOON).unwrap();
    assert_eq!(r.count(DAY), LOW_WATER - 1);
    assert_eq!(r.due(NOON, &section, &mut rng()), Some(DAY));
}

#[test]
fn nothing_is_asked_without_a_gate_or_a_key() {
    let (mut section, _) = section(&[DAY]);
    let mut r = Reserve::default();
    assert_eq!(
        r.due(NOON + DAY_SECS, &section, &mut rng()),
        None,
        "no key for the next day"
    );
    section.gates.clear();
    assert_eq!(r.due(NOON, &section, &mut rng()), None, "no gate");
}

#[test]
fn a_refusal_lasts_until_the_next_day() {
    let (section, _) = section(&[DAY, DAY + 1]);
    let mut r = Reserve::default();
    r.refused(NOON);
    assert_eq!(r.due(NOON + 3600, &section, &mut rng()), None);
    assert_eq!(r.due(NOON + DAY_SECS, &section, &mut rng()), Some(DAY + 1));
}

#[test]
fn quota_refusal_comes_back_typed() {
    let (_, secrets) = section(&[DAY]);
    let key = secrets[0].public().unwrap();
    let batch = Batch::new(&key, &mut rng()).unwrap();
    assert_eq!(batch.blinded.len(), BATCH * BLINDED_BYTES);
    let refused = batch.finish(&key, IssueAnswer::Refused(IssueRefusal::Quota));
    assert_eq!(
        refused.err(),
        Some(AdmissionStatus::Refused(IssueRefusal::Quota))
    );
    let batch = Batch::new(&key, &mut rng()).unwrap();
    let short = batch.finish(&key, IssueAnswer::Signed(vec![0; BLINDED_BYTES]));
    assert_eq!(short.err(), Some(AdmissionStatus::BadAnswer));
}

#[test]
fn tokens_of_past_days_are_discarded() {
    let (_, secrets) = section(&[DAY - 1, DAY]);
    let mut r = Reserve::default();
    r.add(DAY - 1, issue(&secrets[0], 2));
    r.add(DAY, issue(&secrets[1], 2));
    r.discard_past(DAY);
    assert_eq!(r.count(DAY - 1), 0);
    assert_eq!(r.count(DAY), 2);
    // A reserve read back after a restart behaves the same.
    let mut back = Reserve::decode(Some(&r.encode()));
    assert_eq!(back.count(DAY), 2);
    back.discard_past(DAY + 1);
    assert_eq!(back.count(DAY), 0);
}

#[test]
fn one_proof_per_packet_and_never_a_shared_key() {
    let (section, secrets) = section(&[DAY]);
    let key = section.key(DAY).unwrap();
    let mut r = Reserve::default();
    r.add(DAY, issue(&secrets[0], 3));
    let a = r.proof([1; 32], NOON).unwrap();
    // Every node gets the same proof for the same packet, after a restart too.
    let mut r = Reserve::decode(Some(&r.encode()));
    assert_eq!(r.proof([1; 32], NOON).unwrap(), a);
    let b = r.proof([2; 32], NOON).unwrap();
    assert_ne!(a.admit_key, b.admit_key);
    verify_proof(key, &a, &[1; 32]).unwrap();
    verify_proof(key, &b, &[2; 32]).unwrap();
    assert_eq!(r.count(DAY), 1);
    // A refused proof is replaced by a fresh token.
    r.forget(&[1; 32]);
    let c = r.proof([1; 32], NOON).unwrap();
    assert_ne!(c.admit_key, a.admit_key);
    assert_eq!(r.proof([3; 32], NOON), None, "reserve spent");
    // Proofs of packets no longer queued go.
    r.prune(&HashSet::from([[2; 32]]));
    assert_eq!(r.proofs.len(), 1);
}

#[test]
fn tomorrows_token_serves_when_today_is_spent() {
    let (_, secrets) = section(&[DAY + 1]);
    let mut r = Reserve::default();
    r.add(DAY + 1, issue(&secrets[0], 1));
    assert_eq!(r.proof([9; 32], NOON).unwrap().day, DAY + 1);
}

#[test]
fn an_unreadable_reserve_reads_as_empty() {
    assert_eq!(Reserve::decode(Some(&[FORMAT, 0xff, 0xff])).count(DAY), 0);
    assert_eq!(Reserve::decode(Some(&[9, 1, 2])).count(DAY), 0);
    assert_eq!(Reserve::decode(None).count(DAY), 0);
}
