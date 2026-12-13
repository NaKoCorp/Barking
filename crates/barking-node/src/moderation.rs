//! The moderation bulletin on the node (spec §6.5): fetched from the site
//! every 15 minutes, verified (signature, monotonic date), kept in memory
//! and served to clients in parts (`Request::Bulletin`).
//!
//! A bad fetch or a refused bulletin keeps the previous one. Serving logs
//! nothing; a failed fetch logs its kind only, never the URL.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use barking_proto::bulletin::{self, Refusal, Trust};
use barking_proto::{BULLETIN_PART_BYTES, BulletinPart};
use ed25519_dalek::VerifyingKey;
use tokio::sync::watch;

/// Period of the fetch (spec §6.4).
pub const REFRESH: Duration = Duration::from_secs(15 * 60);
/// Where the site publishes the bulletin (spec §6.3).
pub const DEFAULT_BULLETIN_URL: &str = "https://www.nakocorp.com/moderation/bulletin.json";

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
        st.issued_at = b.issued_at;
        st.bytes = Some(Arc::new(b.bytes));
        Ok(true)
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

/// Fetches `url` now, then every `REFRESH`, until `stop`.
pub async fn refresh_loop(
    moderation: Arc<Moderation>,
    url: String,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        refresh(&moderation, &url).await;
        tokio::select! {
            () = tokio::time::sleep(REFRESH) => {}
            _ = stop.changed() => return,
        }
    }
}

async fn refresh(moderation: &Moderation, url: &str) {
    match barking_proto::bulletin_fetch::fetch(url).await {
        Ok(bytes) => {
            if let Err(e) = moderation.accept(&bytes, unix_now()) {
                tracing::warn!("moderation: bulletin refused ({e}), previous one kept");
            }
        }
        Err(e) => tracing::warn!("moderation: bulletin not fetched ({e}), previous one kept"),
    }
}

fn unix_now() -> u64 {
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
