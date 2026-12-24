//! The signed relay lists on the node: fetched every hour from the URLs of
//! `[relay_lists]`, verified, kept in memory and served to clients
//! (`Request::RelayList`), one list per signer.
//!
//! A bad fetch or a refused list keeps the previous one. An expired list is
//! no longer served. Serving logs nothing; a failed fetch logs its kind
//! only, never the URL nor an address of the list. The node serves the
//! lists but does not use them: its own bootstrap is `[dht]`.
//!
//! With [`RelayLists::keep_in`], each list kept is also saved in the node's
//! data directory (`relay-list-<keyid>.json`) and loaded again at startup,
//! checked as a fetched one: a restart while the site is down, when clients
//! need the list most, still serves it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use barking_proto::bulletin::key_id;
use barking_proto::bulletin_fetch::{fetch_capped, next_wait};
use barking_proto::relay_list::{self, ListRefusal, MAX_LIST_BYTES, RelayList, SignerId};
use ed25519_dalek::VerifyingKey;
use tokio::sync::watch;

use crate::moderation::{unix_now, write_whole};

/// Period of the fetch.
pub const REFRESH: Duration = Duration::from_secs(3600);

/// The last accepted list of each signer.
pub struct RelayLists {
    keys: Vec<VerifyingKey>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    lists: HashMap<SignerId, RelayList>,
    /// The last accepted `seq` of each signer: that of its list held, or of
    /// a saved one that could no longer be loaded (expired).
    last_seq: HashMap<SignerId, u64>,
    /// Where each list kept is saved (`keep_in`); `None`: memory only.
    dir: Option<PathBuf>,
}

impl RelayLists {
    /// Trusting `keys` (those of `relay_list::SIGNERS` in production).
    pub fn new(keys: Vec<VerifyingKey>) -> RelayLists {
        RelayLists {
            keys,
            state: Mutex::new(State::default()),
        }
    }

    /// Verifies `bytes` and keeps them if newer than the list held for the
    /// same signer: `Ok(true)` when kept, `Ok(false)` for the same `seq`
    /// again.
    pub fn accept(&self, bytes: &[u8], now: u64) -> Result<bool, ListRefusal> {
        // The last `seq` depends on the signer, known once verified.
        let list = relay_list::verify(bytes, &self.keys, None, now, false)?;
        let mut st = self.state.lock().expect("relay lists lock");
        if st.last_seq.get(&list.signer).is_some_and(|l| list.seq < *l) {
            return Err(ListRefusal::Older);
        }
        let held = st.lists.get(&list.signer);
        if held.is_some_and(|held| held.seq == list.seq) {
            return Ok(false);
        }
        if let Some(dir) = &st.dir {
            save(dir, &list);
        }
        st.last_seq.insert(list.signer, list.seq);
        st.lists.insert(list.signer, list);
        Ok(true)
    }

    /// The list file of `signer`, if its `seq` is above `have` and it has
    /// not expired at `now`.
    pub fn answer(&self, signer: SignerId, have: u64, now: u64) -> Option<Vec<u8>> {
        let st = self.state.lock().expect("relay lists lock");
        let list = st.lists.get(&signer)?;
        (list.seq > have && now < list.expires_at).then(|| list.bytes.clone())
    }

    /// From now on saves each list kept in `dir`. First loads those saved
    /// there for the signers without a list yet, checked as fetched ones at
    /// `now`; one refused, or unreadable, is left out, but the `seq` of one
    /// correctly signed (expired since) still counts as the last accepted.
    /// The lists already held are saved at once.
    pub fn keep_in(&self, dir: &Path, now: u64) {
        let missing: Vec<SignerId> = {
            let mut st = self.state.lock().expect("relay lists lock");
            st.dir = Some(dir.to_path_buf());
            st.lists.values().for_each(|list| save(dir, list));
            let ids = self.keys.iter().map(key_id);
            ids.filter(|id| !st.lists.contains_key(id)).collect()
        };
        for signer in missing {
            let bytes = match std::fs::read(file_of(dir, signer)) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    tracing::warn!("relay lists: saved list not read ({})", e.kind());
                    continue;
                }
            };
            match self.accept(&bytes, now) {
                Ok(_) => tracing::info!("relay lists: saved list loaded"),
                Err(e) => {
                    tracing::warn!("relay lists: saved list refused ({e}), none held");
                    self.restore_seq(&bytes);
                }
            }
        }
    }

    /// Counts the `seq` of the saved list `bytes` as accepted, if its
    /// signature is good.
    fn restore_seq(&self, bytes: &[u8]) {
        if let Ok((signer, seq)) = relay_list::signed_seq(bytes, &self.keys) {
            let mut st = self.state.lock().expect("relay lists lock");
            let last = st.last_seq.entry(signer).or_insert(seq);
            *last = seq.max(*last);
        }
    }
}

fn file_of(dir: &Path, signer: SignerId) -> PathBuf {
    let id = data_encoding::HEXLOWER.encode(&signer);
    dir.join(format!("relay-list-{id}.json"))
}

/// Writes `list` in `dir`. A failure is logged, its kind only, and the node
/// goes on from memory.
fn save(dir: &Path, list: &RelayList) {
    if let Err(e) = write_whole(&file_of(dir, list.signer), &list.bytes) {
        tracing::warn!("relay lists: list not saved ({})", e.kind());
    }
}

/// Fetches `url` now, then every `REFRESH`, until `stop`. After a failed
/// fetch or a refused list, the next try comes sooner
/// (`bulletin_fetch::next_wait`).
pub async fn refresh_loop(lists: Arc<RelayLists>, url: String, mut stop: watch::Receiver<bool>) {
    let mut failures = 0u32;
    loop {
        failures = if refresh(&lists, &url).await {
            0
        } else {
            failures.saturating_add(1)
        };
        tokio::select! {
            () = tokio::time::sleep(next_wait(failures, REFRESH)) => {}
            _ = stop.changed() => return,
        }
    }
}

/// One fetch; false when it failed or the list was refused.
async fn refresh(lists: &RelayLists, url: &str) -> bool {
    match fetch_capped(url, MAX_LIST_BYTES).await {
        Ok(bytes) => match lists.accept(&bytes, unix_now()) {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!("relay lists: list refused ({e}), previous one kept");
                false
            }
        },
        Err(e) => {
            tracing::warn!("relay lists: list not fetched ({e}), previous one kept");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use barking_proto::NodeId;
    use barking_proto::bulletin::key_id;
    use barking_proto::relay_list::{self, RelayEntry};
    use ed25519_dalek::SigningKey;

    const NOW: u64 = 1_700_000_000;
    const DAY: u64 = 86_400;

    fn key(n: u8) -> SigningKey {
        SigningKey::from_bytes(&[n; 32])
    }

    fn id(n: u8) -> SignerId {
        key_id(&key(n).verifying_key())
    }

    fn trusting(keys: &[u8]) -> RelayLists {
        RelayLists::new(keys.iter().map(|n| key(*n).verifying_key()).collect())
    }

    /// A list of one relay signed by key `n`, valid for a day.
    fn list(n: u8, seq: u64) -> Vec<u8> {
        let entry = RelayEntry {
            id: NodeId([1; 32]),
            addr: "93.184.216.34:4433".parse().unwrap(),
        };
        relay_list::sign(&key(n), seq, NOW, NOW + DAY, &[entry])
    }

    /// A list of a later schema, signed by key 9: its fields are not ours.
    fn later_schema() -> Vec<u8> {
        let payload = br#"{"schema":2,"seq":99,"relays":{"eu":[]},"region":"eu"}"#;
        let signed = [relay_list::LIST_SIG_CONTEXT, payload].concat();
        let sig = ed25519_dalek::Signer::sign(&key(9), &signed);
        let b64 = data_encoding::BASE64URL_NOPAD;
        serde_json::to_vec(&serde_json::json!({
            "payload": b64.encode(payload),
            "keyid": data_encoding::HEXLOWER.encode(&id(9)),
            "sig": b64.encode(&sig.to_bytes()),
        }))
        .unwrap()
    }

    /// The operator moved to a later schema before this node was updated: it
    /// goes on with the list it holds, and its count of `seq` is untouched.
    #[test]
    fn a_later_schema_keeps_the_previous_list() {
        let dir = tempfile::tempdir().unwrap();
        let l = trusting(&[9]);
        l.keep_in(dir.path(), NOW);
        assert_eq!(l.accept(&list(9, 5), NOW), Ok(true));
        assert_eq!(l.accept(&later_schema(), NOW), Err(ListRefusal::Schema));
        assert_eq!(l.answer(id(9), 0, NOW), Some(list(9, 5)));
        assert_eq!(l.accept(&list(9, 6), NOW), Ok(true));

        // Saved by a later version, then this one again.
        std::fs::write(file_of(dir.path(), id(9)), later_schema()).unwrap();
        let again = trusting(&[9]);
        again.keep_in(dir.path(), NOW);
        assert_eq!(again.answer(id(9), 0, NOW), None);
        assert_eq!(again.accept(&list(9, 6), NOW), Ok(true));
    }

    #[test]
    fn serves_only_a_newer_list() {
        let l = trusting(&[9]);
        assert_eq!(l.answer(id(9), 0, NOW), None);
        assert_eq!(l.accept(&list(9, 5), NOW), Ok(true));
        assert_eq!(l.answer(id(9), 4, NOW), Some(list(9, 5)));
        assert_eq!(l.answer(id(9), 5, NOW), None);
        assert_eq!(l.answer(id(9), 6, NOW), None);
        assert_eq!(l.accept(&list(9, 6), NOW), Ok(true));
        assert_eq!(l.answer(id(9), 5, NOW), Some(list(9, 6)));
    }

    #[test]
    fn a_refused_list_keeps_the_previous_one() {
        let l = trusting(&[9]);
        let held = list(9, 5);
        assert_eq!(l.accept(&held, NOW), Ok(true));
        assert_eq!(l.accept(b"garbage", NOW), Err(ListRefusal::Malformed));
        assert_eq!(l.accept(&list(9, 4), NOW), Err(ListRefusal::Older));
        assert_eq!(l.accept(&list(3, 6), NOW), Err(ListRefusal::UnknownSigner));
        // The same number again, here with other dates: nothing replaced.
        let same = relay_list::sign(
            &key(9),
            5,
            NOW,
            NOW + 2 * DAY,
            &[RelayEntry {
                id: NodeId([2; 32]),
                addr: "93.184.216.35:4433".parse().unwrap(),
            }],
        );
        assert_eq!(l.accept(&same, NOW), Ok(false));
        assert_eq!(l.answer(id(9), 0, NOW), Some(held));
    }

    #[test]
    fn an_expired_list_is_no_longer_served() {
        let l = trusting(&[9]);
        l.accept(&list(9, 5), NOW).unwrap();
        assert_eq!(l.answer(id(9), 0, NOW + DAY - 1), Some(list(9, 5)));
        assert_eq!(l.answer(id(9), 0, NOW + DAY), None);
    }

    #[test]
    fn kept_across_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let first = trusting(&[9, 10]);
        first.keep_in(dir.path(), NOW);
        first.accept(&list(9, 5), NOW).unwrap();
        first.accept(&list(10, 2), NOW).unwrap();
        first.accept(&list(9, 6), NOW).unwrap();

        let again = trusting(&[9, 10]);
        again.keep_in(dir.path(), NOW + 60);
        assert_eq!(again.answer(id(9), 0, NOW + 60), Some(list(9, 6)));
        assert_eq!(again.answer(id(10), 0, NOW + 60), Some(list(10, 2)));
        // An older list is still refused after the restart.
        assert_eq!(again.accept(&list(9, 5), NOW + 60), Err(ListRefusal::Older));
    }

    #[test]
    fn a_saved_list_is_checked_again() {
        let dir = tempfile::tempdir().unwrap();
        let first = trusting(&[9]);
        first.keep_in(dir.path(), NOW);
        first.accept(&list(9, 5), NOW).unwrap();
        let hex = data_encoding::HEXLOWER.encode(&id(9));
        let path = dir.path().join(format!("relay-list-{hex}.json"));
        assert_eq!(std::fs::read(&path).unwrap(), list(9, 5));

        // No key trusted (`urls = []`): the saved list is not served.
        let none = trusting(&[]);
        none.keep_in(dir.path(), NOW);
        assert_eq!(none.answer(id(9), 0, NOW), None);
        // Expired since.
        let late = trusting(&[9]);
        late.keep_in(dir.path(), NOW + DAY);
        assert_eq!(late.answer(id(9), 0, NOW), None);
        // Damaged.
        std::fs::write(&path, b"{garbage").unwrap();
        let damaged = trusting(&[9]);
        damaged.keep_in(dir.path(), NOW);
        assert_eq!(damaged.answer(id(9), 0, NOW), None);
        // And replaced by the next list accepted.
        damaged.accept(&list(9, 4), NOW).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), list(9, 4));
    }

    #[test]
    fn the_last_seq_survives_a_restart_after_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let entry = RelayEntry {
            id: NodeId([1; 32]),
            addr: "93.184.216.34:4433".parse().unwrap(),
        };
        let short = relay_list::sign(&key(9), 6, NOW, NOW + 60, &[entry]);
        let first = trusting(&[9]);
        first.keep_in(dir.path(), NOW);
        assert_eq!(first.accept(&short, NOW), Ok(true));

        // Restarted once it has expired: not served, its number remembered.
        let later = NOW + 120;
        for fresh in [6, 7] {
            let again = trusting(&[9]);
            again.keep_in(dir.path(), later);
            assert_eq!(again.answer(id(9), 0, later), None);
            assert_eq!(again.accept(&list(9, 5), later), Err(ListRefusal::Older));
            assert_eq!(again.answer(id(9), 0, later), None);
            let path = file_of(dir.path(), id(9));
            assert_eq!(std::fs::read(&path).unwrap(), short);
            assert_eq!(again.accept(&list(9, fresh), later), Ok(true));
            assert_eq!(again.answer(id(9), 0, later), Some(list(9, fresh)));
            std::fs::write(&path, &short).unwrap();
        }
    }

    #[test]
    fn a_saved_file_with_a_bad_signature_restores_no_seq() {
        let dir = tempfile::tempdir().unwrap();
        let mut forged: serde_json::Value = serde_json::from_slice(&list(9, 6)).unwrap();
        let other: serde_json::Value = serde_json::from_slice(&list(9, 7)).unwrap();
        forged["sig"] = other["sig"].clone();
        let path = file_of(dir.path(), id(9));
        std::fs::write(&path, serde_json::to_vec(&forged).unwrap()).unwrap();
        let l = trusting(&[9]);
        l.keep_in(dir.path(), NOW);
        assert_eq!(l.accept(&list(9, 5), NOW), Ok(true));
    }

    #[test]
    fn a_list_held_before_keep_in_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let first = trusting(&[9]);
        first.accept(&list(9, 5), NOW).unwrap();
        first.keep_in(dir.path(), NOW);
        let again = trusting(&[9]);
        again.keep_in(dir.path(), NOW);
        assert_eq!(again.answer(id(9), 0, NOW), Some(list(9, 5)));
    }

    #[test]
    fn two_signers_are_kept_apart() {
        let l = trusting(&[9, 10]);
        l.accept(&list(9, 50), NOW).unwrap();
        // Each signer counts its own lists.
        assert_eq!(l.accept(&list(10, 2), NOW), Ok(true));
        assert_eq!(l.answer(id(9), 0, NOW), Some(list(9, 50)));
        assert_eq!(l.answer(id(10), 0, NOW), Some(list(10, 2)));
        assert_eq!(l.answer(id(10), 2, NOW), None);
        assert_eq!(l.answer(id(3), 0, NOW), None);
    }
}
