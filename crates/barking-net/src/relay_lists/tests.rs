use std::net::SocketAddr;

use barking_proto::NodeId;
use barking_proto::relay_list::{self, RelayEntry};
use ed25519_dalek::SigningKey;

use super::*;
use crate::test_support::subject;

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400;
const YEAR: u64 = 365 * DAY;

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn keys() -> Vec<VerifyingKey> {
    vec![key(1).verifying_key(), key(2).verifying_key()]
}

/// A list of signer `n`, valid 30 days from `NOW`.
fn list(n: u8, seq: u64) -> Vec<u8> {
    let entry = RelayEntry {
        id: NodeId([n; 32]),
        addr: SocketAddr::from(([93, 184, 216, n], 4433)),
    };
    relay_list::sign(&key(n), seq, NOW - 100, NOW + 30 * DAY, &[entry])
}

fn accept(s: &mut ListStore, bytes: &[u8]) -> Result<bool, ListRefusal> {
    s.accept(bytes, &keys(), NOW, false)
}

fn seqs(s: &ListStore, now: u64) -> Vec<u64> {
    let mut v: Vec<u64> = s.valid(now).iter().map(|l| l.seq).collect();
    v.sort_unstable();
    v
}

#[test]
fn delays() {
    let mut s = ListStore::default();
    assert!(s.relays_due(NOW));
    assert!(s.web_due(NOW));

    s.note_relays_asked(NOW);
    assert!(!s.relays_due(NOW + DAY - 1));
    assert!(s.relays_due(NOW + DAY));
    // The two channels do not delay each other.
    assert!(s.web_due(NOW));

    s.note_web(NOW, true, true);
    assert!(!s.web_due(NOW + 6 * 3600 - 1));
    assert!(s.web_due(NOW + 6 * 3600));

    // Exact to the second, off any round date: a failure waits 15 min.
    let at = NOW + 7 * 3600 + 1234;
    s.note_web(at, false, true);
    assert!(!s.web_due(at + 15 * 60 - 1));
    assert!(s.web_due(at + 15 * 60));

    s.set_web_enabled(false);
    assert!(!s.web_enabled());
    assert!(!s.web_due(NOW + YEAR));
    assert!(s.relays_due(NOW + DAY));
    assert!(!s.relays_due(NOW + DAY - 1));
}

#[test]
fn keeps_the_newest_list_of_each_signer() {
    let mut s = ListStore::default();
    assert_eq!(accept(&mut s, &list(1, 5)), Ok(true));
    assert_eq!(accept(&mut s, &list(1, 5)), Ok(false));
    // The seq of one signer says nothing of another's.
    assert_eq!(accept(&mut s, &list(2, 1)), Ok(true));
    assert_eq!(accept(&mut s, &list(1, 4)), Err(ListRefusal::Older));
    assert_eq!(seqs(&s, NOW), [1, 5]);
    assert_eq!(accept(&mut s, &list(1, 6)), Ok(true));
    assert_eq!(seqs(&s, NOW), [1, 6]);
    assert_eq!(accept(&mut s, &list(3, 9)), Err(ListRefusal::UnknownSigner));
    assert_eq!(accept(&mut s, b"portal"), Err(ListRefusal::Malformed));
    assert_eq!(seqs(&s, NOW), [1, 6]);
}

#[test]
fn store_round_trips() {
    let (_dir, mut core) = subject(NOW);
    let mut s = ListStore::load(&core).unwrap();
    assert_eq!(s, ListStore::default());
    assert!(s.web_enabled());

    accept(&mut s, &list(1, 5)).unwrap();
    accept(&mut s, &list(2, 3)).unwrap();
    s.note_relays_asked(NOW + 1800);
    s.note_web(NOW + 61, true, true);
    s.set_last_rescue_at(NOW + 62);
    s.set_web_enabled(false);
    s.save(&mut core).unwrap();

    let back = ListStore::load(&core).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.valid(NOW)[0].bytes, list(1, 5));
    assert_eq!(back.last_rescue_at(), Some(NOW + 62));
    assert!(!back.web_enabled());
    assert_eq!(back.web_days(), [((NOW / DAY) as u32, 1)]);
}

#[test]
fn an_unreadable_store_starts_empty() {
    let (_dir, mut core) = subject(NOW);
    let mut s = ListStore::default();
    accept(&mut s, &list(1, 5)).unwrap();
    s.set_web_enabled(false);
    let good = s.encode().unwrap();
    assert_eq!(ListStore::decode(&good), Some(s));
    let mut other_format = good.clone();
    other_format[0] = FORMAT + 1;
    for bad in [&b""[..], b"\x01\xff garbage", &good[..20], &other_format] {
        core.set_transport_state(LISTS_KEY, bad).unwrap();
        assert_eq!(ListStore::load(&core).unwrap(), ListStore::default());
    }
    assert!(ListStore::load(&core).unwrap().web_enabled());
}

/// Installed apps hold these bytes: a change of layout must bump `FORMAT`.
#[test]
fn format_1_bytes_are_frozen() {
    let mut s = ListStore::default();
    accept(&mut s, &list(1, 5)).unwrap();
    s.note_relays_asked(NOW);
    s.note_web(NOW, true, true);
    s.set_last_rescue_at(NOW);
    let bytes = s.encode().unwrap();
    assert_eq!(bytes[0], 1);
    assert_eq!(
        blake3::hash(&bytes).to_hex().as_str(),
        "5d8de121327c4acc246a5682a49daaba8c57cce25c8dca51ec9916e1cdd8e9db"
    );
}

#[test]
fn an_expired_list_is_hidden_not_erased() {
    let (_dir, mut core) = subject(NOW);
    let mut s = ListStore::default();
    accept(&mut s, &list(1, 5)).unwrap();
    assert_eq!(seqs(&s, NOW + 30 * DAY - 1), [5]);

    // The clock jumps a year ahead: every list is refused, none is lost.
    assert!(s.valid(NOW + YEAR).is_empty());
    assert_eq!(
        s.accept(&list(1, 6), &keys(), NOW + YEAR, false),
        Err(ListRefusal::Expired)
    );
    // A year behind, too.
    assert_eq!(
        s.accept(&list(1, 6), &keys(), NOW - YEAR, false),
        Err(ListRefusal::FutureDated)
    );
    s.save(&mut core).unwrap();
    assert_eq!(seqs(&ListStore::load(&core).unwrap(), NOW), [5]);
}

#[test]
fn a_future_fetch_date_does_not_block() {
    // Everything was noted while the clock was a year ahead.
    let mut s = ListStore::default();
    s.note_relays_asked(NOW + YEAR);
    s.note_web(NOW + YEAR, true, true);
    assert!(s.relays_due(NOW));
    assert!(s.web_due(NOW));
    // The next fetch puts the dates right, and the delays apply again.
    s.note_relays_asked(NOW);
    s.note_web(NOW, false, true);
    assert!(!s.relays_due(NOW + 60));
    assert!(!s.web_due(NOW + 60));
}

#[test]
fn an_older_seq_is_refused_after_reload() {
    let (_dir, mut core) = subject(NOW);
    let mut s = ListStore::default();
    accept(&mut s, &list(1, 5)).unwrap();
    s.save(&mut core).unwrap();

    let mut s = ListStore::load(&core).unwrap();
    assert_eq!(accept(&mut s, &list(1, 4)), Err(ListRefusal::Older));
    // The list held has expired: its seq still counts.
    let later = NOW + 40 * DAY;
    assert!(s.valid(later).is_empty());
    let entry = RelayEntry {
        id: NodeId([1; 32]),
        addr: SocketAddr::from(([93, 184, 216, 1], 4433)),
    };
    let old = relay_list::sign(&key(1), 4, later, later + DAY, &[entry]);
    assert_eq!(
        s.accept(&old, &keys(), later, false),
        Err(ListRefusal::Older)
    );
}

#[test]
fn web_days_count_contacts_only() {
    use crate::list_fetch::{ListFetchError, contacted};

    let today = (NOW / DAY) as u32;
    let mut s = ListStore::default();
    for e in [ListFetchError::Offline, ListFetchError::NotConnected] {
        s.note_web(NOW, false, contacted(&Err(e)));
    }
    assert!(s.web_days().is_empty());
    // They still count as failed fetches.
    assert!(!s.web_due(NOW + 60));

    for r in [
        Ok(Vec::new()),
        Err(ListFetchError::Unreachable),
        Err(ListFetchError::Status(404)),
        Err(ListFetchError::TooLarge),
    ] {
        s.note_web(NOW, r.is_ok(), contacted(&r));
    }
    assert_eq!(s.web_days(), [(today, 4)]);

    s.note_web(NOW + 89 * DAY, true, true);
    assert_eq!(s.web_days(), [(today, 4), (today + 89, 1)]);
    // 90 days are kept, even without a new contact.
    s.note_relays_asked(NOW + 90 * DAY);
    assert_eq!(s.web_days(), [(today + 89, 1)]);
}

#[test]
fn only_what_an_honest_relay_never_serves_blames_it() {
    use ListRefusal::*;
    for r in [TooLarge, Malformed, UnknownSigner, BadSignature, BadEntry] {
        assert!(blames_relay(r), "{r:?}");
    }
    for r in [Older, FutureDated, Expired, Schema] {
        assert!(!blames_relay(r), "{r:?}");
    }
}

#[test]
fn last_seq_outlives_the_list() {
    let mut s = ListStore::default();
    let signer = barking_proto::bulletin::key_id(&key(1).verifying_key());
    assert_eq!(s.last_seq(&signer), 0);
    accept(&mut s, &list(1, 5)).unwrap();
    assert!(s.valid(NOW + YEAR).is_empty());
    assert_eq!(s.last_seq(&signer), 5);
}
