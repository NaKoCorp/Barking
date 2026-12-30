//! Keys of the moderation bulletin (spec §6.2): the bulletin key, which the
//! site's deployment signs with, and the reserve key, kept offline, which
//! only signs a bulletin that retires a compromised bulletin key. Both are
//! Ed25519. The app, the nodes and the gate pin their public halves.
//!
//! A signature covers `BULLETIN_SIG_CONTEXT || payload` (spec §6.3), where
//! `payload` is the exact bytes of the signed JSON.
//!
//! The bulletin file (spec §6.3):
//!
//! ```text
//! { "payload": "<base64url of the signed JSON>",
//!   "signatures": [ { "keyid": "<16 hex>", "sig": "<base64url>" } ] }
//! ```
//!
//! [`verify`] turns its bytes, the keys trusted, the keys already seen
//! retired and the last accepted `issued_at` into an accepted [`Bulletin`]
//! or a [`Refusal`]. The node, the client and the CLI share it.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Signature domain of a bulletin payload.
pub const BULLETIN_SIG_CONTEXT: &[u8] = b"barking/v0/moderation-bulletin";

/// Which of the two signing keys a private key file holds. The prefix of
/// the file's single line names it, so that one is never loaded as the
/// other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRole {
    /// Signs every bulletin, online, in the site's deployment.
    Bulletin,
    /// Offline; signs a bulletin that retires the bulletin key.
    Reserve,
    /// Signs the list of relays a client falls back on, offline, in the
    /// operator's hands. Its own role so that a bulletin key file is never
    /// loaded as a list key.
    RelayList,
}

impl KeyRole {
    /// Prefix of the private key file's single line.
    pub fn secret_prefix(self) -> &'static str {
        match self {
            KeyRole::Bulletin => "barking-bulletin-key:",
            KeyRole::Reserve => "barking-reserve-key:",
            KeyRole::RelayList => "barking-relay-list-key:",
        }
    }
}

/// Key identifier: the first 8 bytes of SHA-256 of the 32-byte public key,
/// written as 16 hex characters in a bulletin's `keyid` and `retired_keys`.
/// SHA-256 so that the site computes it with `node:crypto`.
pub fn key_id(public: &VerifyingKey) -> [u8; 8] {
    let h = Sha256::digest(public.as_bytes());
    h[..8].try_into().expect("8-byte prefix")
}

/// A new signing key.
pub fn generate(rng: &mut impl CryptoRng) -> SigningKey {
    let mut seed = Zeroizing::new([0u8; 32]);
    rng.fill_bytes(seed.as_mut());
    SigningKey::from_bytes(&seed)
}

/// The private key file of `key` in `role`: one line, the role's prefix
/// then the 32-byte seed in unpadded base64url (the `d` of an Ed25519 JWK,
/// which `node:crypto` imports).
pub fn secret_text(role: KeyRole, key: &SigningKey) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "{}{}\n",
        role.secret_prefix(),
        data_encoding::BASE64URL_NOPAD.encode(key.as_bytes())
    ))
}

/// Reads a private key file of `role`; `None` for another role's file or a
/// malformed one.
pub fn from_secret_text(role: KeyRole, text: &str) -> Option<SigningKey> {
    let b64 = text.trim().strip_prefix(role.secret_prefix())?;
    let raw = Zeroizing::new(data_encoding::BASE64URL_NOPAD.decode(b64.as_bytes()).ok()?);
    let seed: Zeroizing<[u8; 32]> = Zeroizing::new(raw.as_slice().try_into().ok()?);
    Some(SigningKey::from_bytes(&seed))
}

/// Signs the exact bytes of a bulletin payload.
pub fn sign_payload(key: &SigningKey, payload: &[u8]) -> Signature {
    key.sign(&signed_bytes(payload))
}

/// Does `sig` by `public` cover `payload`?
pub fn verify_payload(public: &VerifyingKey, payload: &[u8], sig: &Signature) -> bool {
    public.verify(&signed_bytes(payload), sig).is_ok()
}

fn signed_bytes(payload: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(BULLETIN_SIG_CONTEXT.len() + payload.len());
    m.extend_from_slice(BULLETIN_SIG_CONTEXT);
    m.extend_from_slice(payload);
    m
}

/// Schema of the signed JSON this code reads.
pub const SCHEMA: u32 = 1;
/// Most exclusions a bulletin holds (spec §6.3).
pub const MAX_EXCLUSIONS: usize = 8192;
/// Largest bulletin file accepted: 8 192 entries of about 100 bytes, base64
/// on top, and room for the rest.
pub const MAX_BYTES: usize = 1 << 21;
/// How far in the future an `issued_at` may lie (clock skew).
pub const MAX_FUTURE_SECS: u64 = 3600;
/// Longest validity a bulletin may claim (spec §6.3: 72 h).
pub const MAX_VALIDITY_SECS: u64 = 72 * 3600;

/// The public keys the app, the nodes and the gate pin (spec §6.2): the
/// bulletin key, then the reserve key, written by the key ceremony (plan
/// lot K.2, `scripts/moderation-key-ceremony.sh`) and published in
/// `docs/en/security/` with their key ids.
pub const PINNED_KEYS: &[[u8; 32]] = &[
    // Bulletin key, keyid 43d9b95e045eff10.
    [
        0xa7, 0xfd, 0xf7, 0xd1, 0xbe, 0x6d, 0x66, 0xc0, 0x84, 0x17, 0x12, 0x0d, 0x8d, 0xa0, 0x81,
        0xf0, 0x6f, 0x62, 0x81, 0xd4, 0xcf, 0x9a, 0x08, 0xa3, 0x2c, 0x48, 0xbb, 0x7a, 0x48, 0xaa,
        0x6c, 0xfe,
    ],
    // Reserve key, keyid 91f6be137a901075.
    [
        0x7f, 0xef, 0xc9, 0x3e, 0x24, 0x8d, 0x3d, 0x38, 0xfa, 0x45, 0x99, 0x15, 0xa1, 0x8f, 0x0d,
        0xa9, 0x2e, 0xae, 0x2a, 0xfa, 0xaf, 0x6b, 0xf8, 0xc5, 0x56, 0xe7, 0xc4, 0x2a, 0x04, 0xc6,
        0xd8, 0x97,
    ],
];

/// The pinned keys, parsed (a malformed entry is left out).
pub fn pinned_keys() -> Vec<VerifyingKey> {
    PINNED_KEYS
        .iter()
        .filter_map(|k| VerifyingKey::from_bytes(k).ok())
        .collect()
}

/// Why a bulletin was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("bulletin too large")]
    TooLarge,
    #[error("bulletin malformed")]
    Malformed,
    #[error("unknown bulletin schema")]
    Schema,
    #[error("no signature by a trusted key")]
    UnknownKey,
    #[error("signed only by a retired key")]
    RetiredKey,
    #[error("bad signature")]
    BadSignature,
    #[error("older than the last accepted bulletin")]
    Older,
    #[error("issued in the future")]
    FutureDated,
    #[error("exclusions not sorted or duplicated")]
    Unsorted,
    #[error("too many exclusions")]
    TooMany,
}

/// One exclusion: the entry (`derive_key("barking/v0/exclusion-entry",
/// fingerprint)`) and the day it was decided (`YYYY-MM-DD`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exclusion {
    pub entry: [u8; 32],
    pub since: String,
}

/// An accepted bulletin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bulletin {
    pub issued_at: u64,
    pub expires_at: u64,
    /// Sorted by entry, without duplicates.
    pub exclusions: Vec<Exclusion>,
    /// Keys this bulletin retires, to be refused for ever.
    pub retired_keys: Vec<[u8; 8]>,
    /// The aggregate counters, as published (spec §6.3), unread here.
    pub stats: serde_json::Value,
    /// The gate's section (spec §8.5); `None` until F4.
    pub admission: Option<serde_json::Value>,
    /// The file's exact bytes, to keep and serve again.
    pub bytes: Vec<u8>,
}

impl Bulletin {
    /// Past its `expires_at`: still applied, shown as stale (spec §6.6).
    pub fn is_stale(&self, now: u64) -> bool {
        now >= self.expires_at
    }

    /// The day `entry` was excluded, if it is.
    pub fn excluded_since(&self, entry: &[u8; 32]) -> Option<&str> {
        self.exclusions
            .binary_search_by(|e| e.entry.cmp(entry))
            .ok()
            .map(|i| self.exclusions[i].since.as_str())
    }
}

/// What a bulletin is checked against.
#[derive(Clone, Copy, Debug)]
pub struct Trust<'a> {
    /// The pinned keys ([`pinned_keys`]; tests give their own).
    pub keys: &'a [VerifyingKey],
    /// Key ids seen in the `retired_keys` of an accepted bulletin.
    pub retired: &'a [[u8; 8]],
    /// `issued_at` of the last accepted bulletin; `None` before any.
    pub last_issued_at: Option<u64>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct FileJson {
    payload: String,
    signatures: Vec<SigJson>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct SigJson {
    keyid: String,
    sig: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PayloadJson {
    schema: u32,
    issued_at: u64,
    expires_at: u64,
    exclusions: Vec<ExclusionJson>,
    #[serde(default)]
    stats: serde_json::Value,
    #[serde(default)]
    retired_keys: Vec<String>,
    #[serde(default)]
    admission: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ExclusionJson {
    id: String,
    since: String,
}

/// Checks the bulletin file `bytes` at `now` (spec §6.1): its size, a
/// signature by a trusted key that neither `trust.retired` nor the bulletin
/// itself retires, its schema, a date not in the future, not older than the
/// last accepted, and sorted, unique, bounded exclusions. An expired
/// bulletin is accepted: newer than the one kept, it still says more.
pub fn verify(bytes: &[u8], trust: Trust<'_>, now: u64) -> Result<Bulletin, Refusal> {
    if bytes.len() > MAX_BYTES {
        return Err(Refusal::TooLarge);
    }
    let file: FileJson = serde_json::from_slice(bytes).map_err(|_| Refusal::Malformed)?;
    let payload = data_encoding::BASE64URL_NOPAD
        .decode(file.payload.as_bytes())
        .map_err(|_| Refusal::Malformed)?;
    let p: PayloadJson = serde_json::from_slice(&payload).map_err(|_| Refusal::Malformed)?;
    if p.schema != SCHEMA {
        return Err(Refusal::Schema);
    }
    let retired_here = p
        .retired_keys
        .iter()
        .map(|k| parse_key_id(k).ok_or(Refusal::Malformed))
        .collect::<Result<Vec<_>, _>>()?;
    check_signatures(&file.signatures, &payload, &trust, &retired_here)?;
    if p.expires_at <= p.issued_at || p.expires_at - p.issued_at > MAX_VALIDITY_SECS {
        return Err(Refusal::Malformed);
    }
    if p.issued_at > now.saturating_add(MAX_FUTURE_SECS) {
        return Err(Refusal::FutureDated);
    }
    if trust.last_issued_at.is_some_and(|last| p.issued_at < last) {
        return Err(Refusal::Older);
    }
    if p.exclusions.len() > MAX_EXCLUSIONS {
        return Err(Refusal::TooMany);
    }
    let exclusions = p
        .exclusions
        .into_iter()
        .map(|e| {
            let entry = parse_entry(&e.id).ok_or(Refusal::Malformed)?;
            if !is_day(&e.since) {
                return Err(Refusal::Malformed);
            }
            Ok(Exclusion {
                entry,
                since: e.since,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if exclusions.windows(2).any(|w| w[0].entry >= w[1].entry) {
        return Err(Refusal::Unsorted);
    }
    Ok(Bulletin {
        issued_at: p.issued_at,
        expires_at: p.expires_at,
        exclusions,
        retired_keys: retired_here,
        stats: p.stats,
        admission: p.admission,
        bytes: bytes.to_vec(),
    })
}

/// At least one signature by a trusted, unretired key, and it verifies.
/// Signatures by unknown keys are skipped (a newer app may know more).
fn check_signatures(
    sigs: &[SigJson],
    payload: &[u8],
    trust: &Trust<'_>,
    retired_here: &[[u8; 8]],
) -> Result<(), Refusal> {
    let mut outcome = Refusal::UnknownKey;
    for s in sigs {
        let Some(id) = parse_key_id(&s.keyid) else {
            return Err(Refusal::Malformed);
        };
        let Some(key) = trust.keys.iter().find(|k| key_id(k) == id) else {
            continue;
        };
        if trust.retired.contains(&id) || retired_here.contains(&id) {
            if outcome == Refusal::UnknownKey {
                outcome = Refusal::RetiredKey;
            }
            continue;
        }
        let sig = data_encoding::BASE64URL_NOPAD
            .decode(s.sig.as_bytes())
            .ok()
            .and_then(|b| Signature::from_slice(&b).ok());
        match sig {
            Some(sig) if verify_payload(key, payload, &sig) => return Ok(()),
            _ => outcome = Refusal::BadSignature,
        }
    }
    Err(outcome)
}

/// The bulletin file of `payload` signed by `keys` (the site's build, the
/// reserve key's hand signing, tests).
pub fn sign_file(payload: &[u8], keys: &[&SigningKey]) -> Vec<u8> {
    let file = FileJson {
        payload: data_encoding::BASE64URL_NOPAD.encode(payload),
        signatures: keys
            .iter()
            .map(|k| SigJson {
                keyid: data_encoding::HEXLOWER.encode(&key_id(&k.verifying_key())),
                sig: data_encoding::BASE64URL_NOPAD.encode(&sign_payload(k, payload).to_bytes()),
            })
            .collect(),
    };
    serde_json::to_vec(&file).expect("bulletin file serializes")
}

/// The signed payload of a bulletin file, unchecked (to inspect or re-sign).
pub fn payload_of(bytes: &[u8]) -> Option<Vec<u8>> {
    let file: FileJson = serde_json::from_slice(bytes).ok()?;
    data_encoding::BASE64URL_NOPAD
        .decode(file.payload.as_bytes())
        .ok()
}

/// The `retired_keys` of a payload, unchecked (`sign-reserve` refuses a
/// payload that retires nothing).
pub fn payload_retires(payload: &[u8]) -> Option<Vec<[u8; 8]>> {
    let p: PayloadJson = serde_json::from_slice(payload).ok()?;
    p.retired_keys.iter().map(|k| parse_key_id(k)).collect()
}

fn parse_key_id(s: &str) -> Option<[u8; 8]> {
    parse_hex(s)
}

fn parse_entry(s: &str) -> Option<[u8; 32]> {
    parse_hex(s)
}

/// Lowercase hex of exactly `N` bytes.
fn parse_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || s.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    data_encoding::HEXLOWER
        .decode(s.as_bytes())
        .ok()?
        .try_into()
        .ok()
}

/// `YYYY-MM-DD`, digits in place (the calendar is the site's concern).
fn is_day(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    #[test]
    fn sign_verify_roundtrip_through_the_file() {
        let mut rng = StdRng::seed_from_u64(1);
        for role in [KeyRole::Bulletin, KeyRole::Reserve, KeyRole::RelayList] {
            let key = generate(&mut rng);
            let back = from_secret_text(role, &secret_text(role, &key)).unwrap();
            assert_eq!(back.verifying_key(), key.verifying_key());
            let sig = sign_payload(&back, b"{\"schema\":1}");
            assert!(verify_payload(
                &key.verifying_key(),
                b"{\"schema\":1}",
                &sig
            ));
            assert!(!verify_payload(
                &key.verifying_key(),
                b"{\"schema\":2}",
                &sig
            ));
        }
    }

    #[test]
    fn signature_is_domain_separated() {
        let key = generate(&mut StdRng::seed_from_u64(2));
        // A bare signature over the payload is not a bulletin signature.
        let bare = key.sign(b"payload");
        assert!(!verify_payload(&key.verifying_key(), b"payload", &bare));
    }

    #[test]
    fn roles_do_not_mix() {
        let key = generate(&mut StdRng::seed_from_u64(3));
        let text = secret_text(KeyRole::Reserve, &key);
        assert!(from_secret_text(KeyRole::Bulletin, &text).is_none());
        assert!(from_secret_text(KeyRole::Bulletin, "barking-bulletin-key:AAAA").is_none());
        assert!(from_secret_text(KeyRole::RelayList, &text).is_none());
        let list = secret_text(KeyRole::RelayList, &key);
        assert!(from_secret_text(KeyRole::Bulletin, &list).is_none());
        assert!(from_secret_text(KeyRole::RelayList, &list).is_some());
    }

    const NOW: u64 = 1_800_000_000;

    fn hex_id(k: &SigningKey) -> String {
        data_encoding::HEXLOWER.encode(&key_id(&k.verifying_key()))
    }

    fn payload(issued_at: u64, ids: &[[u8; 32]], retired: &[String]) -> Vec<u8> {
        let exclusions: Vec<_> = ids
            .iter()
            .map(|id| serde_json::json!({"id": data_encoding::HEXLOWER.encode(id), "since": "2026-12-11"}))
            .collect();
        serde_json::to_vec(&serde_json::json!({
            "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 72 * 3600,
            "exclusions": exclusions,
            "stats": {"excluded": ids.len(), "lifted": 0, "reports": 0, "by_category": {}},
            "retired_keys": retired, "admission": null
        }))
        .unwrap()
    }

    struct Keys {
        bulletin: SigningKey,
        reserve: SigningKey,
        trusted: Vec<VerifyingKey>,
    }

    fn keys() -> Keys {
        let mut rng = StdRng::seed_from_u64(7);
        let bulletin = generate(&mut rng);
        let reserve = generate(&mut rng);
        let trusted = vec![bulletin.verifying_key(), reserve.verifying_key()];
        Keys {
            bulletin,
            reserve,
            trusted,
        }
    }

    fn trust(k: &Keys) -> Trust<'_> {
        Trust {
            keys: &k.trusted,
            retired: &[],
            last_issued_at: None,
        }
    }

    /// A bulletin the website signed (Website `lib/moderation.js`, served at
    /// nakocorp.com on 2026-12-13): the site's JSON, base64url and keyid
    /// match what this module reads, against the real pinned keys.
    #[test]
    fn the_website_bulletin_verifies_against_the_pinned_keys() {
        let file = include_bytes!("fixtures/site-bulletin.json");
        let keys = pinned_keys();
        let trust = Trust {
            keys: &keys,
            retired: &[],
            last_issued_at: None,
        };
        let b = verify(file, trust, 1_797_182_125).unwrap();
        assert_eq!((b.issued_at, b.expires_at), (1_797_182_125, 1_797_441_325));
        assert!(b.exclusions.is_empty());
        let mut altered = file.to_vec();
        let at = altered.iter().position(|&c| c == b'e').unwrap();
        altered[at] = b'f';
        assert!(verify(&altered, trust, 1_797_182_125).is_err());
    }

    #[test]
    fn a_signed_bulletin_is_accepted() {
        let k = keys();
        let file = sign_file(&payload(NOW, &[[1; 32], [2; 32]], &[]), &[&k.bulletin]);
        let b = verify(&file, trust(&k), NOW).unwrap();
        assert_eq!(b.issued_at, NOW);
        assert_eq!(b.excluded_since(&[2; 32]), Some("2026-12-11"));
        assert_eq!(b.excluded_since(&[3; 32]), None);
        assert_eq!(b.bytes, file);
        assert!(!b.is_stale(NOW));
        assert!(b.is_stale(NOW + 72 * 3600));
    }

    #[test]
    fn an_altered_bulletin_is_refused() {
        let k = keys();
        let p = payload(NOW, &[[1; 32]], &[]);
        let mut altered = p.clone();
        let i = altered.iter().position(|&c| c == b'1').unwrap();
        altered[i] = b'2';
        // The signature of `p` over the altered payload.
        let good: FileJson = serde_json::from_slice(&sign_file(&p, &[&k.bulletin])).unwrap();
        let forged = FileJson {
            payload: data_encoding::BASE64URL_NOPAD.encode(&altered),
            signatures: good.signatures,
        };
        let file = serde_json::to_vec(&forged).unwrap();
        assert_eq!(verify(&file, trust(&k), NOW), Err(Refusal::BadSignature));
    }

    #[test]
    fn an_older_bulletin_is_refused() {
        let k = keys();
        let file = sign_file(&payload(NOW - 10, &[], &[]), &[&k.bulletin]);
        let t = Trust {
            last_issued_at: Some(NOW),
            ..trust(&k)
        };
        assert_eq!(verify(&file, t, NOW), Err(Refusal::Older));
        // The same bulletin again is no step back.
        let t = Trust {
            last_issued_at: Some(NOW - 10),
            ..trust(&k)
        };
        assert!(verify(&file, t, NOW).is_ok());
    }

    #[test]
    fn a_future_dated_bulletin_is_refused() {
        let k = keys();
        let file = sign_file(
            &payload(NOW + MAX_FUTURE_SECS + 1, &[], &[]),
            &[&k.bulletin],
        );
        assert_eq!(verify(&file, trust(&k), NOW), Err(Refusal::FutureDated));
    }

    #[test]
    fn an_expired_bulletin_still_verifies() {
        let k = keys();
        let file = sign_file(&payload(NOW - 100 * 3600, &[], &[]), &[&k.bulletin]);
        assert!(verify(&file, trust(&k), NOW).unwrap().is_stale(NOW));
    }

    #[test]
    fn an_unknown_key_is_refused() {
        let k = keys();
        let stranger = generate(&mut StdRng::seed_from_u64(99));
        let file = sign_file(&payload(NOW, &[], &[]), &[&stranger]);
        assert_eq!(verify(&file, trust(&k), NOW), Err(Refusal::UnknownKey));
        // An unknown signature beside a trusted one is skipped.
        let file = sign_file(&payload(NOW, &[], &[]), &[&stranger, &k.bulletin]);
        assert!(verify(&file, trust(&k), NOW).is_ok());
    }

    #[test]
    fn a_retired_key_is_refused() {
        let k = keys();
        let file = sign_file(&payload(NOW, &[], &[]), &[&k.bulletin]);
        let retired = [key_id(&k.bulletin.verifying_key())];
        let t = Trust {
            retired: &retired,
            ..trust(&k)
        };
        assert_eq!(verify(&file, t, NOW), Err(Refusal::RetiredKey));
        // A bulletin key cannot vouch for the bulletin that retires it...
        let retiring = payload(NOW, &[], &[hex_id(&k.bulletin)]);
        let file = sign_file(&retiring, &[&k.bulletin]);
        assert_eq!(verify(&file, trust(&k), NOW), Err(Refusal::RetiredKey));
        // ...the reserve key can.
        let file = sign_file(&retiring, &[&k.reserve]);
        let b = verify(&file, trust(&k), NOW).unwrap();
        assert_eq!(b.retired_keys, retired);
    }

    #[test]
    fn an_oversized_bulletin_is_refused() {
        let k = keys();
        let big = vec![b' '; MAX_BYTES + 1];
        assert_eq!(verify(&big, trust(&k), NOW), Err(Refusal::TooLarge));
        let ids: Vec<[u8; 32]> = (0..=MAX_EXCLUSIONS as u32)
            .map(|i| {
                let mut id = [0; 32];
                id[..4].copy_from_slice(&i.to_be_bytes());
                id
            })
            .collect();
        let file = sign_file(&payload(NOW, &ids, &[]), &[&k.bulletin]);
        assert_eq!(verify(&file, trust(&k), NOW), Err(Refusal::TooMany));
    }

    #[test]
    fn unsorted_or_duplicated_exclusions_are_refused() {
        let k = keys();
        for ids in [[[2; 32], [1; 32]], [[1; 32], [1; 32]]] {
            let file = sign_file(&payload(NOW, &ids, &[]), &[&k.bulletin]);
            assert_eq!(verify(&file, trust(&k), NOW), Err(Refusal::Unsorted));
        }
    }

    #[test]
    fn malformed_bulletins_are_refused() {
        let k = keys();
        assert_eq!(verify(b"{}", trust(&k), NOW), Err(Refusal::Malformed));
        let mut bad_schema: serde_json::Value =
            serde_json::from_slice(&payload(NOW, &[], &[])).unwrap();
        bad_schema["schema"] = 2.into();
        let file = sign_file(&serde_json::to_vec(&bad_schema).unwrap(), &[&k.bulletin]);
        assert_eq!(verify(&file, trust(&k), NOW), Err(Refusal::Schema));
        let mut upper: serde_json::Value =
            serde_json::from_slice(&payload(NOW, &[[0xab; 32]], &[])).unwrap();
        upper["exclusions"][0]["id"] = "AB".repeat(32).into();
        let file = sign_file(&serde_json::to_vec(&upper).unwrap(), &[&k.bulletin]);
        assert_eq!(verify(&file, trust(&k), NOW), Err(Refusal::Malformed));
    }

    #[test]
    fn key_id_is_sha256_prefix() {
        let key = SigningKey::from_bytes(&[0; 32]);
        let id = key_id(&key.verifying_key());
        let full = Sha256::digest(key.verifying_key().as_bytes());
        assert_eq!(id, full[..8]);
    }
}
