//! The moderation bulletin in the core (anti-abuse plan lots 5.3, 5.4;
//! spec §6.5, §6.6).

use super::*;
use crate::core::{BULLETIN_REFRESH_SECS, BulletinChange, R_EXCLUDED};
use barking_packet::bulletin as format;
use ed25519_dalek::SigningKey;

pub(super) fn signer() -> SigningKey {
    SigningKey::from_bytes(&[77; 32])
}

pub(super) fn reserve() -> SigningKey {
    SigningKey::from_bytes(&[78; 32])
}

/// A core that trusts `signer` and `reserve`.
pub(super) fn trusting(core: &mut Core) {
    core.set_bulletin_keys(vec![signer().verifying_key(), reserve().verifying_key()]);
}

/// The bulletin file excluding `fps`, issued at `issued_at`, retiring
/// `retired`, signed by `by`.
pub(super) fn bulletin_file(
    by: &SigningKey,
    issued_at: u64,
    fps: &[Fingerprint],
    retired: &[[u8; 8]],
) -> Vec<u8> {
    let mut ids: Vec<[u8; 32]> = fps.iter().map(crate::moderation::exclusion_entry).collect();
    ids.sort_unstable();
    let exclusions: Vec<_> = ids
        .iter()
        .map(|id| {
            serde_json::json!({"id": data_encoding::HEXLOWER.encode(id), "since": "2026-12-11"})
        })
        .collect();
    let retired: Vec<String> = retired
        .iter()
        .map(|k| data_encoding::HEXLOWER.encode(k))
        .collect();
    let payload = serde_json::json!({
        "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 72 * 3600,
        "exclusions": exclusions, "stats": {}, "retired_keys": retired, "admission": null
    });
    format::sign_file(&serde_json::to_vec(&payload).unwrap(), &[by])
}

/// Checks and applies `file`.
pub(super) fn apply(core: &mut Core, file: &[u8], now: u64) -> Option<BulletinChange> {
    let b = core.check_bulletin(file, now).unwrap();
    core.accept_bulletin(&b, now).unwrap()
}

fn bulletin_events(core: &Core) -> Vec<TransparencyEvent> {
    core.transparency_log(100)
        .unwrap()
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| {
            matches!(
                e,
                TransparencyEvent::BulletinAccepted { .. }
                    | TransparencyEvent::BulletinStale { .. }
            )
        })
        .collect()
}

#[test]
fn a_bulletin_replaces_the_exclusions_and_logs_counts_only() {
    let (_d, mut a) = party("a", 1);
    trusting(&mut a);
    assert!(a.bulletin_due(NOW).unwrap());
    assert_eq!(a.bulletin_have().unwrap(), None);
    let (x, y, z) = (
        Fingerprint([1; 32]),
        Fingerprint([2; 32]),
        Fingerprint([3; 32]),
    );
    let first = bulletin_file(&signer(), NOW, &[x, y], &[]);
    assert_eq!(
        apply(&mut a, &first, NOW),
        Some(BulletinChange {
            added: 2,
            removed: 0
        })
    );
    let second = bulletin_file(&signer(), NOW + 10, &[y, z], &[]);
    assert_eq!(
        apply(&mut a, &second, NOW + 10),
        Some(BulletinChange {
            added: 1,
            removed: 1
        })
    );
    let status = a.bulletin_status(NOW + 10).unwrap().unwrap();
    assert_eq!(
        (status.issued_at, status.exclusions, status.stale),
        (NOW + 10, 2, false)
    );
    let mut events = bulletin_events(&a);
    events.sort_by_key(|e| match e {
        TransparencyEvent::BulletinAccepted { issued_at, .. } => *issued_at,
        _ => 0,
    });
    assert_eq!(
        events,
        vec![
            TransparencyEvent::BulletinAccepted {
                issued_at: NOW,
                added: 2,
                removed: 0
            },
            TransparencyEvent::BulletinAccepted {
                issued_at: NOW + 10,
                added: 1,
                removed: 1
            },
        ]
    );
}

#[test]
fn an_older_or_same_bulletin_changes_nothing() {
    let (_d, mut a) = party("a", 1);
    trusting(&mut a);
    let newer = bulletin_file(&signer(), NOW + 10, &[Fingerprint([1; 32])], &[]);
    apply(&mut a, &newer, NOW + 10).unwrap();
    // A stale node's bulletin still verifies: it is not a lying node.
    let older = bulletin_file(&signer(), NOW, &[], &[]);
    assert_eq!(apply(&mut a, &older, NOW + 10), None);
    assert_eq!(apply(&mut a, &newer, NOW + 10), None);
    assert_eq!(a.bulletin_status(NOW + 10).unwrap().unwrap().exclusions, 1);
}

#[test]
fn a_retired_key_stays_refused() {
    let (_d, mut a) = party("a", 1);
    trusting(&mut a);
    let id = format::key_id(&signer().verifying_key());
    let retiring = bulletin_file(&reserve(), NOW, &[], &[id]);
    apply(&mut a, &retiring, NOW).unwrap();
    // The bulletin key, retired, signs a later one: refused for ever.
    let later = bulletin_file(&signer(), NOW + 10, &[], &[]);
    assert_eq!(
        a.check_bulletin(&later, NOW + 10),
        Err(format::Refusal::RetiredKey)
    );
}

#[test]
fn a_bulletin_is_asked_again_after_an_hour() {
    let (_d, mut a) = party("a", 1);
    trusting(&mut a);
    apply(&mut a, &bulletin_file(&signer(), NOW, &[], &[]), NOW).unwrap();
    assert!(!a.bulletin_due(NOW + BULLETIN_REFRESH_SECS).unwrap());
    assert!(a.bulletin_due(NOW + BULLETIN_REFRESH_SECS + 1).unwrap());
}

#[test]
fn an_expired_bulletin_still_applies_and_is_logged_stale_once() {
    let (_d, mut a) = party("a", 1);
    trusting(&mut a);
    let file = bulletin_file(&signer(), NOW, &[Fingerprint([1; 32])], &[]);
    apply(&mut a, &file, NOW).unwrap();
    let later = NOW + 72 * 3600;
    let status = a.bulletin_status(later).unwrap().unwrap();
    assert!(status.stale);
    assert_eq!(status.exclusions, 1);
    assert!(
        bulletin_events(&a)
            .iter()
            .all(|e| !matches!(e, TransparencyEvent::BulletinStale { .. })),
        "reading the status logs nothing"
    );
    a.note_stale_bulletin(later).unwrap();
    a.note_stale_bulletin(later + 1).unwrap();
    let stale = bulletin_events(&a)
        .into_iter()
        .filter(|e| matches!(e, TransparencyEvent::BulletinStale { .. }))
        .count();
    assert_eq!(stale, 1);
}

#[test]
fn an_untrusted_bulletin_is_refused() {
    let (_d, a) = party("a", 1);
    // The pinned keys: none before the key ceremony.
    let file = bulletin_file(&signer(), NOW, &[], &[]);
    assert_eq!(
        a.check_bulletin(&file, NOW),
        Err(format::Refusal::UnknownKey)
    );
}

// Enforcement (lot 5.4, spec §6.6).

/// Does a log entry after the first `skip` name `fp`, in any form?
fn log_names(core: &Core, skip: usize, fp: &Fingerprint) -> bool {
    let needle = fp.0;
    let mut log = core.transparency_log(500).unwrap();
    log.sort_by_key(|(id, _)| *id);
    log[skip..].iter().any(|(_, e)| {
        postcard::to_allocvec(e)
            .unwrap()
            .windows(32)
            .any(|w| w == needle)
            || format!("{e:?}").contains(&fp.to_string())
    })
}

fn dropped_for_exclusion(core: &Core) -> usize {
    core.transparency_log(500)
        .unwrap()
        .iter()
        .filter(|(_, e)| {
            matches!(e, TransparencyEvent::DecryptFailed { reason, .. } if reason == R_EXCLUDED)
        })
        .count()
}

#[test]
fn message_from_an_excluded_contact_is_dropped_without_ack() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    trusting(&mut p.a);
    apply(&mut p.a, &bulletin_file(&signer(), NOW, &[b], &[]), NOW).unwrap();
    let out =
        p.b.send_message(&a, "spam", None, None, NOW, &mut p.rng)
            .unwrap();
    let before = p.a.transparency_log(500).unwrap().len();
    let r = p.a.receive(&out[0].encode(), "t", NOW, &mut p.rng).unwrap();
    assert_eq!(reason(r), R_EXCLUDED);
    assert_eq!(acks_for(&mut p.a, &out[0]), 0);
    assert!(
        p.a.messages_with(&b, NOW)
            .unwrap()
            .iter()
            .all(|m| m.body != "spam")
    );
    assert_eq!(dropped_for_exclusion(&p.a), 1);
    assert!(
        !log_names(&p.a, before, &b),
        "the log never names the excluded identity"
    );
}

#[test]
fn invitation_from_an_excluded_identity_is_dropped() {
    let (_da, mut a, _db, mut b, mut rng) = alice_knows_bob();
    let alice = a.fingerprint();
    trusting(&mut b);
    apply(&mut b, &bulletin_file(&signer(), NOW, &[alice], &[]), NOW).unwrap();
    let p = invite_one(&mut a, b.fingerprint(), NOW, &mut rng);
    let before = b.transparency_log(500).unwrap().len();
    let got = p.deliver(&mut b, NOW, &mut rng);
    assert!(matches!(got, ReceiveOutcome::Ignored), "{got:?}");
    assert!(requests::list_requests(&b.store).unwrap().is_empty());
    assert_eq!(dropped_for_exclusion(&b), 1);
    assert!(!log_names(&b, before, &alice));
}

#[test]
fn my_own_exclusion_refuses_sending_and_still_receives_until_lifted() {
    let mut p = pair();
    let (a, b) = (p.a.fingerprint(), p.b.fingerprint());
    trusting(&mut p.a);
    apply(&mut p.a, &bulletin_file(&signer(), NOW, &[a], &[]), NOW).unwrap();
    assert!(matches!(
        p.a.send_message(&b, "hi", None, None, NOW, &mut p.rng),
        Err(CoreError::IdentityExcluded)
    ));
    let out =
        p.b.send_message(&a, "still here", None, None, NOW, &mut p.rng)
            .unwrap();
    p.a.receive(&out[0].encode(), "t", NOW, &mut p.rng).unwrap();
    assert!(
        p.a.messages_with(&b, NOW)
            .unwrap()
            .iter()
            .any(|m| m.body == "still here")
    );
    // Lifted by the next bulletin: sending resumes.
    apply(
        &mut p.a,
        &bulletin_file(&signer(), NOW + 10, &[], &[]),
        NOW + 10,
    )
    .unwrap();
    p.a.send_message(&b, "back", None, None, NOW + 10, &mut p.rng)
        .unwrap();
}

#[test]
fn an_excluded_contact_cannot_be_written_to_until_lifted() {
    let mut p = pair();
    let b = p.b.fingerprint();
    trusting(&mut p.a);
    apply(&mut p.a, &bulletin_file(&signer(), NOW, &[b], &[]), NOW).unwrap();
    assert!(matches!(
        p.a.send_message(&b, "hi", None, None, NOW, &mut p.rng),
        Err(CoreError::ContactExcluded)
    ));
    apply(
        &mut p.a,
        &bulletin_file(&signer(), NOW + 10, &[], &[]),
        NOW + 10,
    )
    .unwrap();
    p.a.send_message(&b, "hi", None, None, NOW + 10, &mut p.rng)
        .unwrap();
}

#[test]
fn the_admission_section_is_kept_and_a_token_request_verifies() {
    let (_d, mut a) = party("a", 1);
    trusting(&mut a);
    assert_eq!(a.bulletin_admission().unwrap(), None);
    let admission = serde_json::json!({"open": true, "gates": [], "keys": []});
    let payload = serde_json::json!({
        "schema": 1, "issued_at": NOW, "expires_at": NOW + 3600,
        "exclusions": [], "stats": {}, "retired_keys": [], "admission": admission
    });
    let file = format::sign_file(&serde_json::to_vec(&payload).unwrap(), &[&signer()]);
    apply(&mut a, &file, NOW).unwrap();
    let kept: serde_json::Value =
        serde_json::from_str(&a.bulletin_admission().unwrap().unwrap()).unwrap();
    assert_eq!(kept, admission);
    // A bulletin without the section clears it.
    apply(
        &mut a,
        &bulletin_file(&signer(), NOW + 1, &[], &[]),
        NOW + 1,
    )
    .unwrap();
    assert_eq!(a.bulletin_admission().unwrap(), None);
    // A request signed by this device, with my stamp, under my certificate.
    let req = a.issue_request(7, vec![1; 256], &mut rand::rng()).unwrap();
    req.verify_signature().unwrap();
    assert!(req.stamp_ok());
    assert_eq!(
        req.exclusion_entry(),
        crate::moderation::exclusion_entry(&a.fingerprint())
    );
}
