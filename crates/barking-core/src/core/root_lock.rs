//! The root seed at rest, sealed to a per-device protection key (security
//! review M4, spec PQ §4).
//!
//! The seed derives the root (which signs my device list and my card), the
//! rescue keys and the backup keys: whoever reads it is me. The database
//! key opens without the user (the notification extension reads the
//! database while the phone is locked), so the seed must not sit there in
//! clear. Instead:
//!
//! - each device has a protection key `k2` (32 random bytes) that the
//!   platform keeps behind the user's presence (Face ID or the device
//!   passcode); the database holds only its hybrid public key
//!   (`META_ROOT_SEAL_PUB`: X25519 and ML-KEM-768, each derived one-way
//!   from `k2` under its own label; `k2` is never a scalar itself);
//! - the seed is stored sealed to that public key (`META_ROOT_SEALED`):
//!   an X25519 exchange with an ephemeral key and an ML-KEM encapsulation,
//!   HKDF over both shared values, then XChaCha20-Poly1305. Sealing takes
//!   no secret key, so a seed received by an admin transfer while the phone
//!   is locked (in the extension) is sealed at once, never written in clear;
//! - opening it takes `k2`, handed by the app after the user's presence
//!   (`Core::unlock_root`). Until then the device holds the root but cannot
//!   use it: the automatic paths that need it (rescue mailbox, backup
//!   writes) skip, and the ones the user starts answer `RootLocked`.
//!
//! A device without a protection key (no passcode on the phone) keeps the
//! seed in clear (`META_ROOT`) until `Core::protect_root` seals it.
//!
//! The ephemeral secrets of a seal are derived from the seed and the public
//! key, so sealing is deterministic: the same seed to the same key gives the
//! same bytes, which reveals nothing more than that it did not change.

use barking_hybrid::{PUBLIC_LEN, X25519_LEN, decapsulate, encapsulate_derived, kem_from_seed};
use serde::{Deserialize, Serialize};
use x25519_dalek::PublicKey;
use zeroize::Zeroizing;

use super::META_ROOT;
use crate::crypto::{aead, kdf::hkdf_sha256};
use crate::store::Queries;
use crate::{CoreError, Result};

/// The seed sealed to the protection key `k2` (`SealedSeed`).
pub(super) const META_ROOT_SEALED: &str = "root_seed_sealed_v2";
/// The hybrid public key of `k2`: `x25519_pub || mlkem_ek` (1216 bytes).
pub(super) const META_ROOT_SEAL_PUB: &str = "root_seal_public_v2";

/// HKDF info of the X25519 secret derived from `k2`.
const SEAL_X25519: &[u8] = b"barking/v2/root-seal-x25519";
/// HKDF info of the ML-KEM seed derived from `k2`.
const SEAL_MLKEM: &[u8] = b"barking/v2/root-seal-mlkem";
/// HKDF info prefix (then the public key) of the ephemeral X25519 secret of
/// a seal, from the seed.
const SEAL_EPHEMERAL: &[u8] = b"barking/v2/root-seal-ephemeral";
/// HKDF info prefix (then the public key) of the ML-KEM randomness `m` of a
/// seal, from the seed.
const SEAL_M: &[u8] = b"barking/v2/root-seal-m";
/// HKDF info prefix of the sealing key (then `eph || kem_ct || public`).
const SEAL_KEY: &[u8] = b"barking/v2/root-seal-key";
/// Associated data of the sealed seed.
const SEAL_AD: &[u8] = b"barking/v2/root-seal";

/// The seed sealed to the hybrid public key of `k2`.
#[derive(Serialize, Deserialize)]
pub(super) struct SealedSeed {
    /// Ephemeral X25519 public key.
    eph: [u8; 32],
    /// ML-KEM-768 ciphertext (1088 bytes).
    kem_ct: Vec<u8>,
    /// Nonce-prefixed XChaCha20-Poly1305 of the seed.
    ct: Vec<u8>,
}

/// The hybrid public key of the protection key `k2`:
/// `x25519_pub (32) || mlkem_ek (1184)`, each half derived one-way from
/// `k2` under its own label.
pub(super) fn protection_public(k2: &[u8; 32]) -> [u8; PUBLIC_LEN] {
    let x = barking_hybrid::derive_x25519(k2, SEAL_X25519);
    let (_, ek) = kem_from_seed(&barking_hybrid::derive_kem_seed(k2, SEAL_MLKEM));
    let mut public = [0u8; PUBLIC_LEN];
    public[..X25519_LEN].copy_from_slice(PublicKey::from(&x).as_bytes());
    public[X25519_LEN..].copy_from_slice(&ek);
    public
}

/// HKDF-SHA256 of the seed, no salt, `info = label || public`: the
/// ephemeral secrets of a seal.
fn seal_secret(seed: &[u8; 32], label: &[u8], public: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let mut info = Vec::with_capacity(label.len() + public.len());
    info.extend_from_slice(label);
    info.extend_from_slice(public);
    let mut out = Zeroizing::new([0u8; 32]);
    hkdf_sha256(None, seed, &info, &mut *out)?;
    Ok(out)
}

/// `HKDF(IKM = ss_mlkem || dh, info = SEAL_KEY || eph || kem_ct || public)`.
fn sealing_key(
    ikm: &[u8; 64],
    eph: &[u8; 32],
    kem_ct: &[u8],
    public: &[u8],
) -> Result<Zeroizing<[u8; 32]>> {
    let mut info = Vec::with_capacity(SEAL_KEY.len() + 32 + kem_ct.len() + public.len());
    info.extend_from_slice(SEAL_KEY);
    info.extend_from_slice(eph);
    info.extend_from_slice(kem_ct);
    info.extend_from_slice(public);
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf_sha256(None, ikm, &info, &mut *key)?;
    Ok(key)
}

fn seal(seed: &[u8; 32], public: &[u8; PUBLIC_LEN]) -> Result<SealedSeed> {
    let eph_secret = seal_secret(seed, SEAL_EPHEMERAL, public)?;
    let m = seal_secret(seed, SEAL_M, public)?;
    let (x, ek) = public.split_at(X25519_LEN);
    let x: &[u8; 32] = x.try_into().map_err(|_| CoreError::Crypto)?;
    let enc = encapsulate_derived(x, ek, &eph_secret, &m).map_err(|_| CoreError::Crypto)?;
    let key = sealing_key(&enc.ikm, &enc.eph, &enc.kem_ct, public)?;
    // One seal per (key, seed): a fixed nonce is safe, the key is unique to
    // this ephemeral key and encapsulation, unique to the seed and the
    // public key.
    let ct = aead::xseal_with_nonce(&key, &[0; aead::XNONCE_LEN], SEAL_AD, seed);
    Ok(SealedSeed {
        eph: enc.eph,
        kem_ct: enc.kem_ct,
        ct,
    })
}

fn open(sealed: &SealedSeed, k2: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
    let x = barking_hybrid::derive_x25519(k2, SEAL_X25519);
    let (dk, _) = kem_from_seed(&barking_hybrid::derive_kem_seed(k2, SEAL_MLKEM));
    let public = protection_public(k2);
    let x_dh = Zeroizing::new(x.diffie_hellman(&PublicKey::from(sealed.eph)).to_bytes());
    let ikm = decapsulate(&x_dh, &dk, &sealed.kem_ct).map_err(|_| CoreError::Crypto)?;
    let key = sealing_key(&ikm, &sealed.eph, &sealed.kem_ct, &public)?;
    let pt = Zeroizing::new(aead::xopen(&key, SEAL_AD, &sealed.ct)?);
    let seed: [u8; 32] = pt.as_slice().try_into().map_err(|_| CoreError::Crypto)?;
    Ok(Zeroizing::new(seed))
}

/// The protection public key in the database, if any.
fn public_key(q: &impl Queries) -> Result<Option<[u8; PUBLIC_LEN]>> {
    q.get_meta::<Vec<u8>>(META_ROOT_SEAL_PUB)?
        .map(crate::store::arr)
        .transpose()
}

/// Whether this device holds the root seed, sealed or not.
pub(super) fn holds_seed(q: &impl Queries) -> Result<bool> {
    Ok(is_sealed(q)? || q.get_meta_raw(META_ROOT)?.is_some())
}

/// Whether the seed is sealed (so the root is usable only once unlocked).
pub(super) fn is_sealed(q: &impl Queries) -> Result<bool> {
    Ok(q.get_meta_raw(META_ROOT_SEALED)?.is_some())
}

/// Whether this device has a protection key.
pub(super) fn is_protected(q: &impl Queries) -> Result<bool> {
    Ok(q.get_meta_raw(META_ROOT_SEAL_PUB)?.is_some())
}

/// The seed in clear: a device without a protection key only.
pub(super) fn clear_seed(q: &impl Queries) -> Result<Option<Zeroizing<[u8; 32]>>> {
    Ok(q.get_meta::<[u8; 32]>(META_ROOT)?.map(Zeroizing::new))
}

/// Stores `seed`: sealed when this device has a protection key, in clear
/// otherwise (a phone without passcode, or before `protect_root`).
pub(super) fn store_seed(q: &impl Queries, seed: &[u8; 32]) -> Result<()> {
    if let Some(public) = public_key(q)? {
        q.put_meta(META_ROOT_SEALED, &seal(seed, &public)?)?;
        q.delete_meta(META_ROOT)?;
    } else {
        q.put_meta(META_ROOT, seed)?;
    }
    Ok(())
}

/// Forgets the seed, sealed or not.
pub(super) fn delete_seed(q: &impl Queries) -> Result<()> {
    q.delete_meta(META_ROOT)?;
    q.delete_meta(META_ROOT_SEALED)?;
    Ok(())
}

/// Opens the seed with the protection key `k2`: the seed this device holds,
/// if any (one in clear as it is), once `is_mine` has checked it against my
/// root. `Crypto` if `k2` does not open it.
pub(super) fn unlock(
    q: &impl Queries,
    k2: &[u8; 32],
    is_mine: impl Fn(&[u8; 32]) -> bool,
) -> Result<Option<Zeroizing<[u8; 32]>>> {
    let seed = match q.get_meta::<SealedSeed>(META_ROOT_SEALED)? {
        Some(sealed) => Some(open(&sealed, k2)?),
        None => clear_seed(q)?,
    };
    match seed {
        Some(seed) if !is_mine(&seed) => Err(CoreError::Crypto),
        seed => Ok(seed),
    }
}

/// Sets the protection key whose public key is that of `k2` and seals the
/// seed held in clear, if any. A device already protected keeps its key:
/// `Crypto` unless `k2` opens the sealed seed (then the seed is sealed again
/// to `k2`, a key replaced by the platform).
pub(super) fn protect(q: &impl Queries, k2: &[u8; 32]) -> Result<()> {
    let seed = match q.get_meta::<SealedSeed>(META_ROOT_SEALED)? {
        Some(sealed) => Some(open(&sealed, k2)?),
        None => clear_seed(q)?,
    };
    q.put_meta(META_ROOT_SEAL_PUB, &protection_public(k2).to_vec())?;
    if let Some(seed) = seed {
        store_seed(q, &seed)?;
    }
    Ok(())
}

/// Seals `seed` to the new protection key `k2` in place of whatever
/// protected it (the phrase stands for the lost key).
pub(super) fn reseal(q: &impl Queries, seed: &[u8; 32], k2: &[u8; 32]) -> Result<()> {
    q.put_meta(META_ROOT_SEAL_PUB, &protection_public(k2).to_vec())?;
    store_seed(q, seed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Core, RootState};
    use crate::store::Store;
    use hex_literal::hex;
    use rand::SeedableRng;
    use rand::rngs::StdRng;
    use sha2::{Digest, Sha256};

    const NOW: u64 = 1_700_000_000;
    const DB: [u8; 32] = [3; 32];
    /// Another protection key.
    const K: [u8; 32] = [0x42; 32];
    /// This device's protection key.
    const K2: [u8; 32] = [0x24; 32];

    #[test]
    fn seal_never_holds_the_seed_in_clear() {
        let seed = [0xA5u8; 32];
        let sealed = seal(&seed, &protection_public(&[1; 32])).unwrap();
        assert!(!sealed.ct.windows(32).any(|w| w == seed));
    }

    #[test]
    fn roundtrip() {
        let seed = [5u8; 32];
        let public = protection_public(&K2);
        assert_eq!(public.len(), 1216);
        let sealed = seal(&seed, &public).unwrap();
        assert_eq!(sealed.kem_ct.len(), 1088);
        assert_eq!(*open(&sealed, &K2).unwrap(), seed);
    }

    /// Sealing takes the public key only: a database holding `PUB` alone
    /// (the extension, phone locked) seals a seed it receives, and only
    /// `k2` opens it.
    #[test]
    fn seal_needs_no_k2() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("db"), &DB).unwrap();
        let seed = [7u8; 32];
        store
            .transaction(|tx| {
                tx.put_meta(META_ROOT_SEAL_PUB, &protection_public(&K2).to_vec())?;
                store_seed(tx, &seed)
            })
            .unwrap();
        assert!(store.get_meta::<[u8; 32]>(META_ROOT).unwrap().is_none());
        let sealed = store
            .get_meta::<SealedSeed>(META_ROOT_SEALED)
            .unwrap()
            .unwrap();
        assert_eq!(*open(&sealed, &K2).unwrap(), seed);
    }

    /// Another key, or any byte of the seal changed, opens nothing.
    #[test]
    fn wrong_k2_fails() {
        let seed = [5u8; 32];
        let sealed = seal(&seed, &protection_public(&K2)).unwrap();
        assert_eq!(open(&sealed, &K).err(), Some(CoreError::Crypto));
        for i in [0usize, 1, 2] {
            let mut bad = SealedSeed {
                eph: sealed.eph,
                kem_ct: sealed.kem_ct.clone(),
                ct: sealed.ct.clone(),
            };
            match i {
                0 => bad.eph[0] ^= 1,
                1 => bad.kem_ct[0] ^= 1,
                _ => bad.ct[30] ^= 1,
            }
            assert!(open(&bad, &K2).is_err(), "tamper {i}");
        }
        let short = SealedSeed {
            eph: sealed.eph,
            kem_ct: sealed.kem_ct[..100].to_vec(),
            ct: sealed.ct.clone(),
        };
        assert!(open(&short, &K2).is_err());
    }

    /// Same seed, same key: same bytes. Another seed or another key: other
    /// bytes (ephemeral key and encapsulation both).
    #[test]
    fn seal_is_deterministic() {
        let public = protection_public(&K2);
        let a = seal(&[5; 32], &public).unwrap();
        let b = seal(&[5; 32], &public).unwrap();
        assert_eq!(
            postcard::to_allocvec(&a).unwrap(),
            postcard::to_allocvec(&b).unwrap()
        );
        let c = seal(&[6; 32], &public).unwrap();
        assert_ne!(a.eph, c.eph);
        assert_ne!(a.kem_ct, c.kem_ct);
        let d = seal(&[5; 32], &protection_public(&K)).unwrap();
        assert_ne!(a.eph, d.eph);
        assert_ne!(a.kem_ct, d.kem_ct);
    }

    /// Frozen on 2026-12-04 by running this implementation once: seed
    /// [5; 32] sealed to `protection_public([9; 32])`, as stored
    /// (postcard). The public key and kem_ct are frozen by their SHA-256,
    /// the rest byte for byte.
    #[test]
    fn sealed_seed_golden_bytes() {
        let public = protection_public(&[9; 32]);
        assert_eq!(
            Sha256::digest(public)[..],
            hex!("3cfbf342697a50c9b01fb7d83fff570a2519c602b4c936d733b50805477f455e")
        );
        let sealed = seal(&[5; 32], &public).unwrap();
        let bytes = postcard::to_allocvec(&sealed).unwrap();
        // eph (32), then kem_ct with its length (1088 = varint c0 08), then
        // ct with its length (24-byte nonce + 32 + 16).
        assert_eq!(bytes.len(), 32 + 2 + 1088 + 1 + 72);
        assert_eq!(
            bytes[..32],
            hex!("93f3d42cf124474e144b2c93d13c9781fd0a78bf4ad4c0e9b56a239994bddf78")
        );
        assert_eq!(bytes[32..34], [0xc0, 0x08]);
        assert_eq!(
            Sha256::digest(&bytes[34..34 + 1088])[..],
            hex!("c5696db469fb594d2845e153c843acb5999c364205409c70eb0741c6e3c9904c")
        );
        assert_eq!(bytes[34 + 1088], 72);
        assert_eq!(
            bytes[34 + 1088 + 1..],
            hex!(
                "000000000000000000000000000000000000000000000000"
                "da6d636418e1a9b73d4ffc3d1b7c4b56c5cb5b5375b354ed54b83b40153e73a3"
                "a74a71600fa9d020125d761acd72bb01"
            )
        );
        assert_eq!(*open(&sealed, &[9; 32]).unwrap(), [5; 32]);
    }

    /// The two derivations from `k2` are distinct (distinct labels).
    #[test]
    fn derivations_are_distinct() {
        let x = barking_hybrid::derive_x25519(&K2, SEAL_X25519).to_bytes();
        let m = barking_hybrid::derive_kem_seed(&K2, SEAL_MLKEM);
        assert_ne!(x, m[..32]);
    }

    fn has(c: &Core, key: &str) -> bool {
        c.store.get_meta_raw(key).unwrap().is_some()
    }

    /// One key opens the root (blank slate, spec PQ §4): the protection
    /// key the seed was sealed to, nothing else; no second key, no outcome.
    #[test]
    fn unlock_root_takes_one_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(10);
        let path = dir.path().join("db");
        let (mut a, _) = Core::create(&path, &DB, "a", NOW, &mut rng).unwrap();
        a.protect_root(&K2).unwrap();
        drop(a);
        let mut a = Core::open(&path, &DB, NOW).unwrap();
        assert_eq!(a.root_state().unwrap(), RootState::Locked);
        assert_eq!(a.unlock_root(&K, NOW, &mut rng), Err(CoreError::Crypto));
        assert_eq!(a.root_state().unwrap(), RootState::Locked);
        a.unlock_root(&K2, NOW, &mut rng).unwrap();
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
    }

    /// `protect_root` seals the seed held in clear; a seed received later
    /// is sealed too. Another key on a protected device is refused.
    #[test]
    fn protect_seals_the_seed() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(16);
        let (mut a, _) = Core::create(&dir.path().join("db"), &DB, "a", NOW, &mut rng).unwrap();
        let seed = *a.root.as_ref().unwrap().to_seed();
        assert!(has(&a, META_ROOT));
        assert!(!a.root_protected().unwrap());
        a.protect_root(&K2).unwrap();
        assert!(a.root_protected().unwrap());
        assert!(!has(&a, META_ROOT));
        assert_eq!(
            a.store
                .get_meta::<Vec<u8>>(META_ROOT_SEAL_PUB)
                .unwrap()
                .unwrap(),
            protection_public(&K2).to_vec()
        );
        let sealed = a
            .store
            .get_meta::<SealedSeed>(META_ROOT_SEALED)
            .unwrap()
            .unwrap();
        assert_eq!(*open(&sealed, &K2).unwrap(), seed);
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
        assert_eq!(a.protect_root(&K), Err(CoreError::Crypto));
        a.store.transaction(|tx| store_seed(tx, &seed)).unwrap();
        assert!(!has(&a, META_ROOT));
        assert!(has(&a, META_ROOT_SEALED));
    }

    /// The phrase seals the root again to a new key: the old one opens
    /// nothing any more.
    #[test]
    fn reseal_replaces_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(17);
        let path = dir.path().join("db");
        let (mut a, phrase) = Core::create(&path, &DB, "a", NOW, &mut rng).unwrap();
        a.protect_root(&K).unwrap();
        a.reseal_root(phrase.as_str(), &K2, NOW, &mut rng).unwrap();
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
        a.lock_root().unwrap();
        assert_eq!(a.unlock_root(&K, NOW, &mut rng), Err(CoreError::Crypto));
        a.unlock_root(&K2, NOW, &mut rng).unwrap();
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
    }
}
