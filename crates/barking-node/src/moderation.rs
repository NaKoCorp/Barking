//! The moderation bulletin on the node (spec §6.5): fetched from the site
//! every 15 minutes, verified (signature, monotonic date), kept in memory
//! and served to clients in parts (`Request::Bulletin`).
//!
//! A bad fetch or a refused bulletin keeps the previous one. Serving logs
//! nothing; a failed fetch logs its kind only, never the URL.
//!
//! The bulletin's `admission` section (spec §8.5, §8.6) decides whether a
//! deposit needs an admission proof: [`Moderation::rule`].
//!
//! With [`Moderation::keep_in`], each bulletin kept is also saved in the
//! node's data directory with the keys seen retired, and loaded again at
//! startup, checked as a fetched one: a restart while the fetch fails keeps
//! the rule of the last bulletin instead of opening the node (issue #165).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use barking_proto::admission::{self, AdmissionProof, Section, day_of};
use barking_proto::bulletin::{self, Refusal, Trust};
use barking_proto::{BULLETIN_PART_BYTES, BulletinPart, ErrorReason};
use ed25519_dalek::VerifyingKey;
use tokio::sync::watch;

/// Period of the fetch (spec §6.4).
pub const REFRESH: Duration = Duration::from_secs(15 * 60);
/// Where the site publishes the bulletin (spec §6.3).
pub const DEFAULT_BULLETIN_URL: &str = "https://www.nakocorp.com/moderation/bulletin.json";
/// The last bulletin kept, its exact bytes, in the data directory.
pub const BULLETIN_FILE: &str = "bulletin.json";
/// The key ids seen retired, one lowercase hex id per line.
pub const RETIRED_FILE: &str = "bulletin-retired";

/// The last accepted bulletin and the keys seen retired.
pub struct Moderation {
    keys: Vec<VerifyingKey>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    issued_at: u64,
    bytes: Option<Arc<Vec<u8>>>,
    retired: Vec<[u8; 8]>,
    /// The held bulletin's admission section; an absent or malformed one
    /// lists no key.
    admission: Arc<Section>,
    /// Where each bulletin kept is saved (`keep_in`); `None`: memory only.
    dir: Option<PathBuf>,
}

/// Whether a deposit needs an admission proof (spec §8.6).
#[derive(Clone, Debug)]
pub enum Rule {
    /// No proof needed: the signed opening, no bulletin ever held, or the
    /// held bulletin, even expired, has no key for today.
    Open,
    /// A valid proof needed, checked against these keys.
    Closed(Arc<Section>),
}

/// How far back a copy's token may date from its packet's expiry (spec
/// §8.4): the bound of loss P7.
pub const COPY_WINDOW_DAYS: u32 = 8;

/// Checks the admission proof of a message (spec §8.4), after its shape and
/// work: day, then token, then packet signature. `copy`: a replicated
/// packet, whose token may date from up to `COPY_WINDOW_DAYS` before the
/// day of `expires_at`; a deposit's day is today give or take one.
pub fn check(
    section: &Section,
    proof: Option<&AdmissionProof>,
    content_hash: &[u8; 32],
    expires_at: u64,
    now: u64,
    copy: bool,
) -> Result<(), ErrorReason> {
    let proof = proof.ok_or(ErrorReason::NotAdmitted)?;
    let today = day_of(now);
    let day_ok = if copy {
        let oldest = day_of(expires_at).saturating_sub(COPY_WINDOW_DAYS);
        proof.day >= oldest && proof.day <= today.saturating_add(1)
    } else {
        proof.day.abs_diff(today) <= 1
    };
    if !day_ok {
        return Err(ErrorReason::NotAdmitted);
    }
    let key = section.key(proof.day).ok_or(ErrorReason::NotAdmitted)?;
    admission::verify_proof(key, proof, content_hash).map_err(|_| ErrorReason::NotAdmitted)
}

impl Moderation {
    /// Trusting `keys` (`bulletin::pinned_keys` in production).
    pub fn new(keys: Vec<VerifyingKey>) -> Moderation {
        Moderation {
            keys,
            state: Mutex::new(State::default()),
        }
    }

    /// Verifies `bytes` and keeps them if newer than the bulletin held:
    /// `Ok(true)` when kept, `Ok(false)` for the same bulletin again.
    pub fn accept(&self, bytes: &[u8], now: u64) -> Result<bool, Refusal> {
        let mut st = self.state.lock().expect("moderation lock");
        let held = st.bytes.as_ref().map(|_| st.issued_at);
        let b = bulletin::verify(
            bytes,
            Trust {
                keys: &self.keys,
                retired: &st.retired,
                last_issued_at: held,
            },
            now,
        )?;
        if held == Some(b.issued_at) {
            return Ok(false);
        }
        for id in b.retired_keys {
            if !st.retired.contains(&id) {
                st.retired.push(id);
            }
        }
        st.admission = Arc::new(Section::parse(b.admission.as_ref()).unwrap_or_else(|| {
            tracing::warn!("moderation: admission section malformed, read as listing no key");
            Section::default()
        }));
        st.issued_at = b.issued_at;
        st.bytes = Some(Arc::new(b.bytes));
        save(&st);
        Ok(true)
    }

    /// From now on saves each bulletin kept in `dir`. First loads the one
    /// saved there, if no bulletin is held yet, checked as a fetched one
    /// at `now` against the keys saved retired with it; one refused, or
    /// unreadable, is left out and the node starts without. A bulletin
    /// already held is saved at once.
    pub fn keep_in(&self, dir: &Path, now: u64) {
        let bulletin = {
            let mut st = self.state.lock().expect("moderation lock");
            st.dir = Some(dir.to_path_buf());
            if st.bytes.is_some() {
                save(&st);
                return;
            }
            match std::fs::read_to_string(dir.join(RETIRED_FILE)) {
                Ok(text) => {
                    for line in text.lines().filter(|l| !l.trim().is_empty()) {
                        let id = data_encoding::HEXLOWER
                            .decode(line.trim().as_bytes())
                            .ok()
                            .and_then(|v| <[u8; 8]>::try_from(v).ok());
                        match id {
                            Some(id) if !st.retired.contains(&id) => st.retired.push(id),
                            Some(_) => {}
                            None => tracing::warn!("moderation: saved retired key id unreadable"),
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => tracing::warn!("moderation: saved retired keys not read ({})", e.kind()),
            }
            match std::fs::read(dir.join(BULLETIN_FILE)) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(e) => {
                    tracing::warn!("moderation: saved bulletin not read ({})", e.kind());
                    return;
                }
            }
        };
        match self.accept(&bulletin, now) {
            Ok(_) => tracing::info!("moderation: saved bulletin loaded"),
            Err(e) => tracing::warn!("moderation: saved bulletin refused ({e}), none held"),
        }
    }

    /// Whether a deposit at `now` needs an admission proof (spec §8.6).
    pub fn rule(&self, now: u64) -> Rule {
        let st = self.state.lock().expect("moderation lock");
        if st.bytes.is_none() || st.admission.open || st.admission.key(day_of(now)).is_none() {
            return Rule::Open;
        }
        Rule::Closed(Arc::clone(&st.admission))
    }

    /// The held bulletin's admission section (gates and keys).
    pub fn admission(&self) -> Arc<Section> {
        Arc::clone(&self.state.lock().expect("moderation lock").admission)
    }

    /// `issued_at` of the bulletin held, if any.
    pub fn issued_at(&self) -> Option<u64> {
        let st = self.state.lock().expect("moderation lock");
        st.bytes.as_ref().map(|_| st.issued_at)
    }

    /// Part `part` of the bulletin held, if issued after `have`; `None`
    /// otherwise, and for a part past the end.
    pub fn answer(&self, have: u64, part: u16) -> Option<BulletinPart> {
        let (issued_at, bytes) = {
            let st = self.state.lock().expect("moderation lock");
            (st.issued_at, Arc::clone(st.bytes.as_ref()?))
        };
        if issued_at <= have {
            return None;
        }
        let parts = bytes.len().div_ceil(BULLETIN_PART_BYTES).max(1);
        if usize::from(part) >= parts {
            return None;
        }
        let start = usize::from(part) * BULLETIN_PART_BYTES;
        let end = (start + BULLETIN_PART_BYTES).min(bytes.len());
        Some(BulletinPart {
            issued_at,
            part,
            parts: u16::try_from(parts).ok()?,
            data: bytes[start..end].to_vec(),
        })
    }
}

/// Writes the held bulletin and the retired key ids in `st.dir`, each file
/// replaced whole (written aside, then renamed). The retired ids go first:
/// a crash between the two leaves them a superset of the bulletin's. A
/// failure is logged, its kind only, and the node goes on from memory.
fn save(st: &State) {
    let (Some(dir), Some(bytes)) = (st.dir.as_deref(), st.bytes.as_deref()) else {
        return;
    };
    let retired: String = st
        .retired
        .iter()
        .map(|id| format!("{}\n", data_encoding::HEXLOWER.encode(id)))
        .collect();
    let written = write_whole(&dir.join(RETIRED_FILE), retired.as_bytes())
        .and_then(|()| write_whole(&dir.join(BULLETIN_FILE), bytes));
    if let Err(e) = written {
        tracing::warn!("moderation: bulletin not saved ({})", e.kind());
    }
}

/// Replaces the file `path` whole: written aside, then renamed.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Fetches `url` now, then every `REFRESH`, until `stop`. After a failed
/// fetch or a refused bulletin, the next try comes sooner
/// (`bulletin_fetch::next_wait`).
pub async fn refresh_loop(
    moderation: Arc<Moderation>,
    url: String,
    mut stop: watch::Receiver<bool>,
) {
    let mut failures = 0u32;
    loop {
        failures = if refresh(&moderation, &url).await {
            0
        } else {
            failures.saturating_add(1)
        };
        let wait = barking_proto::bulletin_fetch::next_wait(failures, REFRESH);
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = stop.changed() => return,
        }
    }
}

/// One fetch; false when it failed or the bulletin was refused.
async fn refresh(moderation: &Moderation, url: &str) -> bool {
    match barking_proto::bulletin_fetch::fetch(url).await {
        Ok(bytes) => match moderation.accept(&bytes, unix_now()) {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!("moderation: bulletin refused ({e}), previous one kept");
                false
            }
        },
        Err(e) => {
            tracing::warn!("moderation: bulletin not fetched ({e}), previous one kept");
            false
        }
    }
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    const NOW: u64 = 1_700_000_000;

    fn file(key: &SigningKey, issued_at: u64, pad: usize) -> Vec<u8> {
        let payload = serde_json::json!({
            "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 3600,
            "exclusions": [], "stats": {"note": "x".repeat(pad)}, "retired_keys": [], "admission": null
        });
        bulletin::sign_file(&serde_json::to_vec(&payload).unwrap(), &[key])
    }

    fn setup() -> (SigningKey, Moderation) {
        let key = SigningKey::from_bytes(&[9; 32]);
        let m = Moderation::new(vec![key.verifying_key()]);
        (key, m)
    }

    #[test]
    fn serves_newer_than_have_and_none_otherwise() {
        let (key, m) = setup();
        assert_eq!(m.answer(0, 0), None);
        let f = file(&key, NOW, 0);
        assert_eq!(m.accept(&f, NOW), Ok(true));
        let p = m.answer(NOW - 1, 0).unwrap();
        assert_eq!((p.issued_at, p.part, p.parts), (NOW, 0, 1));
        assert_eq!(p.data, f);
        assert_eq!(m.answer(NOW, 0), None);
        assert_eq!(m.answer(NOW - 1, 1), None);
    }

    #[test]
    fn a_bad_or_older_bulletin_keeps_the_previous_one() {
        let (key, m) = setup();
        m.accept(&file(&key, NOW, 0), NOW).unwrap();
        assert_eq!(m.accept(b"garbage", NOW), Err(Refusal::Malformed));
        assert_eq!(m.accept(&file(&key, NOW - 5, 0), NOW), Err(Refusal::Older));
        let stranger = SigningKey::from_bytes(&[3; 32]);
        assert_eq!(
            m.accept(&file(&stranger, NOW + 5, 0), NOW),
            Err(Refusal::UnknownKey)
        );
        assert_eq!(m.issued_at(), Some(NOW));
        assert_eq!(m.accept(&file(&key, NOW, 0), NOW), Ok(false));
        assert_eq!(m.accept(&file(&key, NOW + 5, 0), NOW), Ok(true));
        assert_eq!(m.issued_at(), Some(NOW + 5));
    }

    fn file_with(key: &SigningKey, issued_at: u64, admission: serde_json::Value) -> Vec<u8> {
        let payload = serde_json::json!({
            "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 3600,
            "exclusions": [], "stats": {}, "retired_keys": [], "admission": admission
        });
        bulletin::sign_file(&serde_json::to_vec(&payload).unwrap(), &[key])
    }

    fn section(open: bool, keys: Vec<admission::DayKey>) -> serde_json::Value {
        Section {
            open,
            gates: Vec::new(),
            keys,
        }
        .to_json()
    }

    fn today() -> u32 {
        day_of(NOW)
    }

    /// A proof for `packet` from a token of `secret`'s day.
    fn proof_for(secret: &admission::DaySecret, packet: &[u8]) -> AdmissionProof {
        let key = secret.public().unwrap();
        let (pending, blinded) = admission::blind(&key, &mut rand::rng()).unwrap();
        let token = pending
            .finalize(&key, &secret.sign(&blinded).unwrap())
            .unwrap();
        token.prove(&barking_proto::pow::content_hash(packet))
    }

    #[test]
    fn open_when_no_bulletin_was_ever_held() {
        let (_, m) = setup();
        assert!(matches!(m.rule(NOW), Rule::Open));
    }

    #[test]
    fn open_when_the_bulletin_says_so_and_closed_again_with_keys() {
        let (key, m) = setup();
        let secret = admission::DaySecret::generate(today()).unwrap();
        let k = secret.public().unwrap();
        m.accept(&file_with(&key, NOW, section(true, vec![k.clone()])), NOW)
            .unwrap();
        assert!(matches!(m.rule(NOW), Rule::Open));
        m.accept(&file_with(&key, NOW + 1, section(false, vec![k])), NOW)
            .unwrap();
        assert!(matches!(m.rule(NOW), Rule::Closed(_)));
    }

    #[test]
    fn open_when_the_held_bulletin_has_no_key_for_today() {
        let (key, m) = setup();
        // No section at all: no key.
        m.accept(&file(&key, NOW, 0), NOW).unwrap();
        assert!(matches!(m.rule(NOW), Rule::Open));
        // Keys for yesterday only: open today, closed yesterday.
        let past = admission::DaySecret::generate(today() - 1).unwrap();
        m.accept(
            &file_with(&key, NOW + 1, section(false, vec![past.public().unwrap()])),
            NOW,
        )
        .unwrap();
        assert!(matches!(m.rule(NOW), Rule::Open));
        assert!(matches!(m.rule(NOW - DAY), Rule::Closed(_)));
    }

    #[test]
    fn an_expired_bulletin_with_keys_keeps_the_node_closed() {
        let (key, m) = setup();
        let secret = admission::DaySecret::generate(today()).unwrap();
        m.accept(
            &file_with(&key, NOW, section(false, vec![secret.public().unwrap()])),
            NOW,
        )
        .unwrap();
        // Past its expiry (one hour), no newer bulletin, same day: still
        // closed.
        assert_eq!(day_of(NOW + 5_000), today());
        assert!(matches!(m.rule(NOW + 5_000), Rule::Closed(_)));
    }

    const DAY: u64 = 86_400;

    #[test]
    fn a_proof_is_checked_day_token_then_signature() {
        let secret = admission::DaySecret::generate(today()).unwrap();
        let other = admission::DaySecret::generate(today()).unwrap();
        let s = Section {
            open: false,
            gates: Vec::new(),
            keys: vec![secret.public().unwrap()],
        };
        let packet = b"a packet".to_vec();
        let hash = barking_proto::pow::content_hash(&packet);
        let exp = NOW + 7 * DAY;
        let good = proof_for(&secret, &packet);
        assert_eq!(check(&s, Some(&good), &hash, exp, NOW, false), Ok(()));
        // No proof.
        assert_eq!(
            check(&s, None, &hash, exp, NOW, false),
            Err(ErrorReason::NotAdmitted)
        );
        // Another packet.
        let other_hash = barking_proto::pow::content_hash(b"another");
        assert_eq!(
            check(&s, Some(&good), &other_hash, exp, NOW, false),
            Err(ErrorReason::NotAdmitted)
        );
        // A token signed by a key that is not the bulletin's.
        let forged = proof_for(&other, &packet);
        assert_eq!(
            check(&s, Some(&forged), &hash, exp, NOW, false),
            Err(ErrorReason::NotAdmitted)
        );
        // A bad packet signature.
        let mut bad_sig = good.clone();
        bad_sig.packet_sig[0] ^= 1;
        assert_eq!(
            check(&s, Some(&bad_sig), &hash, exp, NOW, false),
            Err(ErrorReason::NotAdmitted)
        );
        // Wrong day: a deposit two days later is refused, a copy is not.
        assert_eq!(
            check(&s, Some(&good), &hash, exp, NOW + 2 * DAY, false),
            Err(ErrorReason::NotAdmitted)
        );
        assert_eq!(
            check(&s, Some(&good), &hash, exp, NOW + 2 * DAY, true),
            Ok(())
        );
        // A copy whose token is older than 8 days before the expiry.
        assert_eq!(
            check(&s, Some(&good), &hash, NOW + 10 * DAY, NOW + 2 * DAY, true),
            Err(ErrorReason::NotAdmitted)
        );
    }

    #[test]
    fn a_restart_keeps_the_rule_and_the_bulletin() {
        let dir = tempfile::tempdir().unwrap();
        let (key, m) = setup();
        m.keep_in(dir.path(), NOW);
        let secret = admission::DaySecret::generate(today()).unwrap();
        let f = file_with(&key, NOW, section(false, vec![secret.public().unwrap()]));
        m.accept(&f, NOW).unwrap();

        let (_, again) = setup();
        again.keep_in(dir.path(), NOW + 60);
        assert!(matches!(again.rule(NOW + 60), Rule::Closed(_)));
        assert_eq!(again.issued_at(), Some(NOW));
        assert_eq!(again.answer(0, 0).unwrap().data, f);
    }

    #[test]
    fn the_retired_keys_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let a = SigningKey::from_bytes(&[9; 32]);
        let b = SigningKey::from_bytes(&[10; 32]);
        let keys = vec![a.verifying_key(), b.verifying_key()];
        let retiring = |by: &SigningKey, issued_at: u64, retired: Vec<String>| {
            let payload = serde_json::json!({
                "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 3600,
                "exclusions": [], "stats": {}, "retired_keys": retired, "admission": null
            });
            bulletin::sign_file(&serde_json::to_vec(&payload).unwrap(), &[by])
        };
        let m = Moderation::new(keys.clone());
        m.keep_in(dir.path(), NOW);
        let b_id = data_encoding::HEXLOWER.encode(&bulletin::key_id(&b.verifying_key()));
        m.accept(&retiring(&a, NOW, vec![b_id]), NOW).unwrap();
        // The next bulletin no longer lists B: only the saved ids remember it.
        m.accept(&retiring(&a, NOW + 1, Vec::new()), NOW).unwrap();

        let again = Moderation::new(keys);
        again.keep_in(dir.path(), NOW);
        assert_eq!(again.issued_at(), Some(NOW + 1));
        assert_eq!(
            again.accept(&retiring(&b, NOW + 2, Vec::new()), NOW),
            Err(Refusal::RetiredKey)
        );
    }

    #[test]
    fn a_saved_bulletin_no_longer_trusted_is_not_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let (key, m) = setup();
        m.keep_in(dir.path(), NOW);
        let secret = admission::DaySecret::generate(today()).unwrap();
        m.accept(
            &file_with(&key, NOW, section(false, vec![secret.public().unwrap()])),
            NOW,
        )
        .unwrap();
        // Another pinned key (a new release): the saved file is refused.
        let other = Moderation::new(vec![SigningKey::from_bytes(&[3; 32]).verifying_key()]);
        other.keep_in(dir.path(), NOW);
        assert_eq!(other.issued_at(), None);
        // A damaged file is refused too.
        std::fs::write(dir.path().join(BULLETIN_FILE), b"{garbage").unwrap();
        let (_, damaged) = setup();
        damaged.keep_in(dir.path(), NOW);
        assert_eq!(damaged.issued_at(), None);
    }

    #[test]
    fn a_bulletin_held_before_keep_in_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let (key, m) = setup();
        let f = file(&key, NOW, 0);
        m.accept(&f, NOW).unwrap();
        m.keep_in(dir.path(), NOW);
        assert_eq!(std::fs::read(dir.path().join(BULLETIN_FILE)).unwrap(), f);
        let (_, nothing) = setup();
        nothing.keep_in(tempfile::tempdir().unwrap().path(), NOW);
        assert_eq!(nothing.issued_at(), None);
    }

    #[test]
    fn a_large_bulletin_is_served_in_parts() {
        let (key, m) = setup();
        let f = file(&key, NOW, BULLETIN_PART_BYTES + 10);
        m.accept(&f, NOW).unwrap();
        let a = m.answer(0, 0).unwrap();
        let b = m.answer(0, 1).unwrap();
        assert_eq!((a.parts, b.parts), (2, 2));
        assert_eq!([a.data, b.data].concat(), f);
        assert_eq!(m.answer(0, 2), None);
    }
}
