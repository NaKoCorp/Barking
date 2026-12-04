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
//!   (`META_ROOT_SEAL_PUB_V2`: X25519 and ML-KEM-768, each derived one-way
//!   from `k2` under its own label; `k2` is never a scalar itself);
//! - the seed is stored sealed to that public key (`META_ROOT_SEALED_V2`):
//!   an X25519 exchange with an ephemeral key and an ML-KEM encapsulation,
//!   HKDF over both shared values, then XChaCha20-Poly1305. Sealing takes
//!   no secret key, so a seed received by an admin transfer while the phone
//!   is locked (in the extension) is sealed at once, never written in clear;
//! - opening it takes `k2`, handed by the app after the user's presence
//!   (`Core::unlock_root`). Until then the device holds the root but cannot
//!   use it: the automatic paths that need it (rescue mailbox, backup
//!   writes) skip, and the ones the user starts answer `RootLocked`.
//!
//! A device without a protection key (no passcode on the phone, or a
//! database written before protection) keeps the seed in clear
//! (`META_ROOT`) until `Core::protect_root` seals it.
//!
//! Version 1 (`META_ROOT_SEAL_PUB`, `META_ROOT_SEALED`) used the protection
//! key `k` directly as an X25519 scalar, whose public key sits in the
//! database: a quantum attacker gets `k` from it. Its code stays only to
//! read and migrate: the first unlock with `k` asks the platform for a
//! fresh `k2` (`UnlockOutcome::NeedsNewKey`) and moves the seed to v2 in
//! one transaction; the platform then destroys `k`. Until then a seed
//! received while locked is still sealed v1.
//!
//! The ephemeral secrets of a seal are derived from the seed and the public
//! key, so sealing is deterministic: the same seed to the same key gives the
//! same bytes, which reveals nothing more than that it did not change.

use barking_hybrid::{PUBLIC_LEN, X25519_LEN, decapsulate, encapsulate_derived, kem_from_seed};
use serde::{Deserialize, Serialize};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use super::{META_ROOT, UnlockOutcome};
use crate::crypto::{aead, kdf::hkdf_sha256};
use crate::store::Queries;
use crate::{CoreError, Result};

/// The seed sealed v1 to the protection key `k` (read and migrated only).
pub(super) const META_ROOT_SEALED: &str = "root_seed_sealed";
/// The X25519 public key of the v1 protection key `k` (read and migrated only).
pub(super) const META_ROOT_SEAL_PUB: &str = "root_seal_public";
/// The seed sealed v2 to the protection key `k2` (`SealedSeedV2`).
pub(super) const META_ROOT_SEALED_V2: &str = "root_seed_sealed_v2";
/// The hybrid public key of `k2`: `x25519_pub || mlkem_ek` (1216 bytes).
pub(super) const META_ROOT_SEAL_PUB_V2: &str = "root_seal_public_v2";

/// HKDF info of the ephemeral key of a v1 seal (from the seed).
const SEAL_EPHEMERAL: &[u8] = b"barking/v1/root-seal-ephemeral";
/// HKDF info of the v1 sealing key (from the exchange).
const SEAL_KEY: &[u8] = b"barking/v1/root-seal-key";
/// Associated data of the v1 sealed seed.
const SEAL_AD: &[u8] = b"barking/v1/root-seal";

/// HKDF info of the X25519 secret derived from `k2`.
const SEAL_X25519_V2: &[u8] = b"barking/v2/root-seal-x25519";
/// HKDF info of the ML-KEM seed derived from `k2`.
const SEAL_MLKEM_V2: &[u8] = b"barking/v2/root-seal-mlkem";
/// HKDF info prefix (then the public key) of the ephemeral X25519 secret of
/// a v2 seal, from the seed.
const SEAL_EPHEMERAL_V2: &[u8] = b"barking/v2/root-seal-ephemeral";
/// HKDF info prefix (then the public key) of the ML-KEM randomness `m` of a
/// v2 seal, from the seed.
const SEAL_M_V2: &[u8] = b"barking/v2/root-seal-m";
/// HKDF info prefix of the v2 sealing key (then `eph || kem_ct || public`).
const SEAL_KEY_V2: &[u8] = b"barking/v2/root-seal-key";
/// Associated data of the v2 sealed seed.
const SEAL_AD_V2: &[u8] = b"barking/v2/root-seal";

#[derive(Serialize, Deserialize)]
struct SealedSeed {
    /// Ephemeral X25519 public key.
    eph: [u8; 32],
    /// Nonce-prefixed XChaCha20-Poly1305 of the seed.
    ct: Vec<u8>,
}

/// The seed sealed to the hybrid public key of `k2`.
#[derive(Serialize, Deserialize)]
pub(super) struct SealedSeedV2 {
    /// Ephemeral X25519 public key.
    eph: [u8; 32],
    /// ML-KEM-768 ciphertext (1088 bytes).
    kem_ct: Vec<u8>,
    /// Nonce-prefixed XChaCha20-Poly1305 of the seed.
    ct: Vec<u8>,
}

/// The X25519 public key of the v1 protection key `k` (a scalar itself).
pub(super) fn protection_public(k: &[u8; 32]) -> [u8; 32] {
    PublicKey::from(&StaticSecret::from(*k)).to_bytes()
}

/// The hybrid public key of the protection key `k2`:
/// `x25519_pub (32) || mlkem_ek (1184)`, each half derived one-way from
/// `k2` under its own label.
pub(super) fn protection_public_v2(k2: &[u8; 32]) -> [u8; PUBLIC_LEN] {
    let x = barking_hybrid::derive_x25519(k2, SEAL_X25519_V2);
    let (_, ek) = kem_from_seed(&barking_hybrid::derive_kem_seed(k2, SEAL_MLKEM_V2));
    let mut public = [0u8; PUBLIC_LEN];
    public[..X25519_LEN].copy_from_slice(PublicKey::from(&x).as_bytes());
    public[X25519_LEN..].copy_from_slice(&ek);
    public
}

fn sealing_key(
    shared: &[u8; 32],
    eph: &[u8; 32],
    public: &[u8; 32],
) -> Result<Zeroizing<[u8; 32]>> {
    let mut info = Vec::with_capacity(SEAL_KEY.len() + 64);
    info.extend_from_slice(SEAL_KEY);
    info.extend_from_slice(eph);
    info.extend_from_slice(public);
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf_sha256(None, shared, &info, &mut *key)?;
    Ok(key)
}

fn seal(seed: &[u8; 32], public: &[u8; 32]) -> Result<SealedSeed> {
    let mut info = Vec::with_capacity(SEAL_EPHEMERAL.len() + 32);
    info.extend_from_slice(SEAL_EPHEMERAL);
    info.extend_from_slice(public);
    let mut e = Zeroizing::new([0u8; 32]);
    hkdf_sha256(None, seed, &info, &mut *e)?;
    let secret = StaticSecret::from(*e);
    let eph = PublicKey::from(&secret).to_bytes();
    let shared = Zeroizing::new(secret.diffie_hellman(&PublicKey::from(*public)).to_bytes());
    let key = sealing_key(&shared, &eph, public)?;
    // One seal per (key, seed): a fixed nonce is safe, the key is unique to
    // this ephemeral key, which is unique to the seed and the public key.
    let ct = aead::xseal_with_nonce(&key, &[0; aead::XNONCE_LEN], SEAL_AD, seed);
    Ok(SealedSeed { eph, ct })
}

fn open(sealed: &SealedSeed, k: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
    let secret = StaticSecret::from(*k);
    let public = PublicKey::from(&secret).to_bytes();
    let shared = Zeroizing::new(
        secret
            .diffie_hellman(&PublicKey::from(sealed.eph))
            .to_bytes(),
    );
    let key = sealing_key(&shared, &sealed.eph, &public)?;
    let pt = Zeroizing::new(aead::xopen(&key, SEAL_AD, &sealed.ct)?);
    let seed: [u8; 32] = pt.as_slice().try_into().map_err(|_| CoreError::Crypto)?;
    Ok(Zeroizing::new(seed))
}

/// HKDF-SHA256 of the seed, no salt, `info = label || public`: the
/// ephemeral secrets of a v2 seal.
fn seal_secret(seed: &[u8; 32], label: &[u8], public: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let mut info = Vec::with_capacity(label.len() + public.len());
    info.extend_from_slice(label);
    info.extend_from_slice(public);
    let mut out = Zeroizing::new([0u8; 32]);
    hkdf_sha256(None, seed, &info, &mut *out)?;
    Ok(out)
}

/// `HKDF(IKM = ss_mlkem || dh, info = SEAL_KEY_V2 || eph || kem_ct || public)`.
fn sealing_key_v2(
    ikm: &[u8; 64],
    eph: &[u8; 32],
    kem_ct: &[u8],
    public: &[u8],
) -> Result<Zeroizing<[u8; 32]>> {
    let mut info = Vec::with_capacity(SEAL_KEY_V2.len() + 32 + kem_ct.len() + public.len());
    info.extend_from_slice(SEAL_KEY_V2);
    info.extend_from_slice(eph);
    info.extend_from_slice(kem_ct);
    info.extend_from_slice(public);
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf_sha256(None, ikm, &info, &mut *key)?;
    Ok(key)
}

fn seal_v2(seed: &[u8; 32], public: &[u8; PUBLIC_LEN]) -> Result<SealedSeedV2> {
    let eph_secret = seal_secret(seed, SEAL_EPHEMERAL_V2, public)?;
    let m = seal_secret(seed, SEAL_M_V2, public)?;
    let (x, ek) = public.split_at(X25519_LEN);
    let x: &[u8; 32] = x.try_into().map_err(|_| CoreError::Crypto)?;
    let enc = encapsulate_derived(x, ek, &eph_secret, &m).map_err(|_| CoreError::Crypto)?;
    let key = sealing_key_v2(&enc.ikm, &enc.eph, &enc.kem_ct, public)?;
    // One seal per (key, seed): a fixed nonce is safe, the key is unique to
    // this ephemeral key and encapsulation, unique to the seed and the
    // public key.
    let ct = aead::xseal_with_nonce(&key, &[0; aead::XNONCE_LEN], SEAL_AD_V2, seed);
    Ok(SealedSeedV2 {
        eph: enc.eph,
        kem_ct: enc.kem_ct,
        ct,
    })
}

fn open_v2(sealed: &SealedSeedV2, k2: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
    let x = barking_hybrid::derive_x25519(k2, SEAL_X25519_V2);
    let (dk, _) = kem_from_seed(&barking_hybrid::derive_kem_seed(k2, SEAL_MLKEM_V2));
    let public = protection_public_v2(k2);
    let x_dh = Zeroizing::new(x.diffie_hellman(&PublicKey::from(sealed.eph)).to_bytes());
    let ikm = decapsulate(&x_dh, &dk, &sealed.kem_ct).map_err(|_| CoreError::Crypto)?;
    let key = sealing_key_v2(&ikm, &sealed.eph, &sealed.kem_ct, &public)?;
    let pt = Zeroizing::new(aead::xopen(&key, SEAL_AD_V2, &sealed.ct)?);
    let seed: [u8; 32] = pt.as_slice().try_into().map_err(|_| CoreError::Crypto)?;
    Ok(Zeroizing::new(seed))
}

/// The v2 public key in the database, if any.
fn public_v2(q: &impl Queries) -> Result<Option<[u8; PUBLIC_LEN]>> {
    q.get_meta::<Vec<u8>>(META_ROOT_SEAL_PUB_V2)?
        .map(crate::store::arr)
        .transpose()
}

/// Sets the v2 protection key to that of `k2`; the v1 key is gone.
fn set_public_v2(q: &impl Queries, k2: &[u8; 32]) -> Result<()> {
    q.put_meta(META_ROOT_SEAL_PUB_V2, &protection_public_v2(k2).to_vec())?;
    q.delete_meta(META_ROOT_SEAL_PUB)?;
    Ok(())
}

/// Whether this device holds the root seed, sealed or not.
pub(super) fn holds_seed(q: &impl Queries) -> Result<bool> {
    Ok(is_sealed(q)? || q.get_meta_raw(META_ROOT)?.is_some())
}

/// Whether the seed is sealed (so the root is usable only once unlocked).
pub(super) fn is_sealed(q: &impl Queries) -> Result<bool> {
    Ok(q.get_meta_raw(META_ROOT_SEALED_V2)?.is_some()
        || q.get_meta_raw(META_ROOT_SEALED)?.is_some())
}

/// Whether this device has a protection key that needs nothing more from
/// the platform: a v2 key, or a v1 key that seals a seed (migrated at the
/// next unlock). A v1 key that seals nothing is not counted: the app gives
/// the device a new key (`protect`), so that no seed is sealed v1 later.
pub(super) fn is_protected(q: &impl Queries) -> Result<bool> {
    Ok(q.get_meta_raw(META_ROOT_SEAL_PUB_V2)?.is_some()
        || q.get_meta_raw(META_ROOT_SEALED)?.is_some())
}

/// The seed in clear: a device without a protection key only.
pub(super) fn clear_seed(q: &impl Queries) -> Result<Option<Zeroizing<[u8; 32]>>> {
    Ok(q.get_meta::<[u8; 32]>(META_ROOT)?.map(Zeroizing::new))
}

/// Stores `seed`: sealed v2 when this device has a v2 protection key,
/// sealed v1 when it has a v1 key only (not migrated yet: the extension,
/// phone locked), in clear otherwise (a phone without passcode, or before
/// `protect_root`).
pub(super) fn store_seed(q: &impl Queries, seed: &[u8; 32]) -> Result<()> {
    if let Some(public) = public_v2(q)? {
        q.put_meta(META_ROOT_SEALED_V2, &seal_v2(seed, &public)?)?;
        q.delete_meta(META_ROOT_SEALED)?;
        q.delete_meta(META_ROOT)?;
    } else if let Some(public) = q.get_meta::<[u8; 32]>(META_ROOT_SEAL_PUB)? {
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
    q.delete_meta(META_ROOT_SEALED_V2)?;
    Ok(())
}

/// What `unlock` found: the seed, if this device holds one, and what the
/// platform does next.
pub(super) struct Unlocked {
    pub(super) seed: Option<Zeroizing<[u8; 32]>>,
    pub(super) outcome: UnlockOutcome,
}

/// Opens the seed with the protection key `k`, migrating from v1 when
/// needed (spec PQ §4). To run in one `IMMEDIATE` transaction: everything
/// is read, checked and written there. `is_mine` checks an opened seed
/// against my root before anything is written.
///
/// - v1 seed, no v2 key: `k` opens it; without `new_k2`, `NeedsNewKey` and
///   nothing written; with it, the v2 key of `new_k2` written, the seed
///   sealed to it, the v1 key and seed deleted: `Migrated`.
/// - v1 seed beside a v2 key (sealed v1 by a process that still saw the v1
///   key): the newer one. If `k` opens it, sealed again to the v2 key and
///   deleted: `Migrated`. Otherwise `k` is taken as `k2` for the v2 seed.
/// - v1 key, no seed, no v2 key: `k` must be that key; `NeedsNewKey`, or
///   with `new_k2` its v2 key replaces it: `Migrated`, no seed.
/// - v2 seed: opened with `k`. A seed in clear: as it is.
///
/// `Crypto` if `k` opens nothing or `new_k2` is `k`.
pub(super) fn unlock(
    q: &impl Queries,
    k: &[u8; 32],
    new_k2: Option<&[u8; 32]>,
    is_mine: impl Fn(&[u8; 32]) -> bool,
) -> Result<Unlocked> {
    if new_k2 == Some(k) {
        return Err(CoreError::Crypto);
    }
    let checked = |seed: Zeroizing<[u8; 32]>| {
        if is_mine(&seed) {
            Ok(seed)
        } else {
            Err(CoreError::Crypto)
        }
    };
    let v2 = public_v2(q)?;
    if let Some(sealed) = q.get_meta::<SealedSeed>(META_ROOT_SEALED)? {
        match (open(&sealed, k), v2) {
            (Ok(seed), Some(public)) => {
                let seed = checked(seed)?;
                q.put_meta(META_ROOT_SEALED_V2, &seal_v2(&seed, &public)?)?;
                q.delete_meta(META_ROOT_SEALED)?;
                q.delete_meta(META_ROOT_SEAL_PUB)?;
                return Ok(Unlocked {
                    seed: Some(seed),
                    outcome: UnlockOutcome::Migrated,
                });
            }
            (Ok(seed), None) => {
                let seed = checked(seed)?;
                let Some(k2) = new_k2 else {
                    return Ok(Unlocked {
                        seed: None,
                        outcome: UnlockOutcome::NeedsNewKey,
                    });
                };
                set_public_v2(q, k2)?;
                store_seed(q, &seed)?;
                return Ok(Unlocked {
                    seed: Some(seed),
                    outcome: UnlockOutcome::Migrated,
                });
            }
            // Not `k`'s: the v2 seed beside it may be.
            (Err(_), Some(_)) => {}
            (Err(e), None) => return Err(e),
        }
    } else if v2.is_none()
        && let Some(public) = q.get_meta::<[u8; 32]>(META_ROOT_SEAL_PUB)?
    {
        if protection_public(k) != public {
            return Err(CoreError::Crypto);
        }
        let Some(k2) = new_k2 else {
            return Ok(Unlocked {
                seed: None,
                outcome: UnlockOutcome::NeedsNewKey,
            });
        };
        set_public_v2(q, k2)?;
        return Ok(Unlocked {
            seed: clear_seed(q)?.map(checked).transpose()?,
            outcome: UnlockOutcome::Migrated,
        });
    }
    let seed = match q.get_meta::<SealedSeedV2>(META_ROOT_SEALED_V2)? {
        Some(sealed) => Some(open_v2(&sealed, k)?),
        None => clear_seed(q)?,
    };
    Ok(Unlocked {
        seed: seed.map(checked).transpose()?,
        outcome: UnlockOutcome::Unlocked,
    })
}

/// Sets the v2 protection key whose public key is that of `k2` and seals
/// the seed held in clear, if any. A device already protected by a v2 key
/// keeps it: `Crypto` unless `k2` opens the sealed seed (then the seed is
/// sealed again to `k2`, a key replaced by the platform). A seed sealed v1
/// is refused (`Crypto`): it moves to v2 through `unlock` with a new key.
/// A v1 key that seals nothing is replaced.
pub(super) fn protect(q: &impl Queries, k2: &[u8; 32]) -> Result<()> {
    if q.get_meta_raw(META_ROOT_SEALED)?.is_some() {
        return Err(CoreError::Crypto);
    }
    let seed = match q.get_meta::<SealedSeedV2>(META_ROOT_SEALED_V2)? {
        Some(sealed) => Some(open_v2(&sealed, k2)?),
        None => clear_seed(q)?,
    };
    set_public_v2(q, k2)?;
    if let Some(seed) = seed {
        store_seed(q, &seed)?;
    }
    Ok(())
}

/// Seals `seed` to the new v2 protection key `k2` in place of whatever
/// protected it (the phrase stands for the lost key).
pub(super) fn reseal(q: &impl Queries, seed: &[u8; 32], k2: &[u8; 32]) -> Result<()> {
    q.delete_meta(META_ROOT_SEALED)?;
    set_public_v2(q, k2)?;
    store_seed(q, seed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Core, RootState, UnlockOutcome};
    use crate::store::Store;
    use hex_literal::hex;
    use rand::SeedableRng;
    use rand::rngs::StdRng;
    use sha2::{Digest, Sha256};

    const NOW: u64 = 1_700_000_000;
    const DB: [u8; 32] = [3; 32];
    /// The protection key of a device protected before this version.
    const K: [u8; 32] = [0x42; 32];
    /// The fresh protection key of the migration.
    const K2: [u8; 32] = [0x24; 32];

    #[test]
    fn seal_opens_with_its_key_only() {
        let seed = [5u8; 32];
        let k = [9u8; 32];
        let sealed = seal(&seed, &protection_public(&k)).unwrap();
        assert_eq!(*open(&sealed, &k).unwrap(), seed);
        assert!(open(&sealed, &[8u8; 32]).is_err());
        let mut bad = sealed;
        bad.ct[30] ^= 1;
        assert!(open(&bad, &k).is_err());
    }

    #[test]
    fn seal_never_holds_the_seed_in_clear() {
        let seed = [0xA5u8; 32];
        let sealed = seal(&seed, &protection_public(&[1; 32])).unwrap();
        assert!(!sealed.ct.windows(32).any(|w| w == seed));
        let sealed = seal_v2(&seed, &protection_public_v2(&[1; 32])).unwrap();
        assert!(!sealed.ct.windows(32).any(|w| w == seed));
    }

    #[test]
    fn v2_roundtrip() {
        let seed = [5u8; 32];
        let public = protection_public_v2(&K2);
        assert_eq!(public.len(), 1216);
        let sealed = seal_v2(&seed, &public).unwrap();
        assert_eq!(sealed.kem_ct.len(), 1088);
        assert_eq!(*open_v2(&sealed, &K2).unwrap(), seed);
    }

    /// Sealing takes the public key only: a database holding `PUB_V2`
    /// alone (the extension, phone locked) seals a seed it receives, and
    /// only `k2` opens it.
    #[test]
    fn v2_seal_needs_no_k2() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("db"), &DB).unwrap();
        let seed = [7u8; 32];
        store
            .transaction(|tx| {
                tx.put_meta(META_ROOT_SEAL_PUB_V2, &protection_public_v2(&K2).to_vec())?;
                store_seed(tx, &seed)
            })
            .unwrap();
        assert!(store.get_meta::<[u8; 32]>(META_ROOT).unwrap().is_none());
        assert!(
            store
                .get_meta::<SealedSeed>(META_ROOT_SEALED)
                .unwrap()
                .is_none()
        );
        let sealed = store
            .get_meta::<SealedSeedV2>(META_ROOT_SEALED_V2)
            .unwrap()
            .unwrap();
        assert_eq!(*open_v2(&sealed, &K2).unwrap(), seed);
    }

    #[test]
    fn v2_wrong_k2_fails() {
        let seed = [5u8; 32];
        let sealed = seal_v2(&seed, &protection_public_v2(&K2)).unwrap();
        assert_eq!(open_v2(&sealed, &K).err(), Some(CoreError::Crypto));
        // The v1 key of the same bytes does not open it either.
        let v1 = seal(&seed, &protection_public(&K2)).unwrap();
        assert!(open(&v1, &K2).is_ok());
        for i in [0usize, 1, 2] {
            let mut bad = SealedSeedV2 {
                eph: sealed.eph,
                kem_ct: sealed.kem_ct.clone(),
                ct: sealed.ct.clone(),
            };
            match i {
                0 => bad.eph[0] ^= 1,
                1 => bad.kem_ct[0] ^= 1,
                _ => bad.ct[30] ^= 1,
            }
            assert!(open_v2(&bad, &K2).is_err(), "tamper {i}");
        }
        let short = SealedSeedV2 {
            eph: sealed.eph,
            kem_ct: sealed.kem_ct[..100].to_vec(),
            ct: sealed.ct.clone(),
        };
        assert!(open_v2(&short, &K2).is_err());
    }

    /// Same seed, same key: same bytes. Another seed or another key: other
    /// bytes (ephemeral key and encapsulation both).
    #[test]
    fn v2_is_deterministic() {
        let public = protection_public_v2(&K2);
        let a = seal_v2(&[5; 32], &public).unwrap();
        let b = seal_v2(&[5; 32], &public).unwrap();
        assert_eq!(
            postcard::to_allocvec(&a).unwrap(),
            postcard::to_allocvec(&b).unwrap()
        );
        let c = seal_v2(&[6; 32], &public).unwrap();
        assert_ne!(a.eph, c.eph);
        assert_ne!(a.kem_ct, c.kem_ct);
        let d = seal_v2(&[5; 32], &protection_public_v2(&K)).unwrap();
        assert_ne!(a.eph, d.eph);
        assert_ne!(a.kem_ct, d.kem_ct);
    }

    /// Frozen on 2026-12-04 by running this implementation once: seed
    /// [5; 32] sealed to `protection_public_v2([9; 32])`, as stored
    /// (postcard). The public key and kem_ct are frozen by their SHA-256,
    /// the rest byte for byte.
    #[test]
    fn sealed_v2_golden_bytes() {
        let public = protection_public_v2(&[9; 32]);
        assert_eq!(
            Sha256::digest(public)[..],
            hex!("3cfbf342697a50c9b01fb7d83fff570a2519c602b4c936d733b50805477f455e")
        );
        let sealed = seal_v2(&[5; 32], &public).unwrap();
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
        assert_eq!(*open_v2(&sealed, &[9; 32]).unwrap(), [5; 32]);
    }

    /// The X25519 half of the v2 key is not `k`'s v1 public key: nothing
    /// published under v1 says anything about `k2`'s derivations.
    #[test]
    fn v2_x25519_half_differs_from_v1() {
        for k in [K, K2, [0; 32], [0xff; 32]] {
            assert_ne!(protection_public_v2(&k)[..32], protection_public(&k));
        }
        // The two derivations from `k2` are distinct (distinct labels).
        let x = barking_hybrid::derive_x25519(&K2, SEAL_X25519_V2).to_bytes();
        let m = barking_hybrid::derive_kem_seed(&K2, SEAL_MLKEM_V2);
        assert_ne!(x, m[..32]);
    }

    /// A device protected before this version: `PUB` v1, the seed sealed
    /// v1 to `K`, reopened (locked). Returns the database path and the seed.
    fn v1_device(dir: &tempfile::TempDir) -> (std::path::PathBuf, [u8; 32]) {
        let mut rng = StdRng::seed_from_u64(11);
        let path = dir.path().join("db");
        let (mut a, _) = Core::create(&path, &DB, "a", NOW, &mut rng).unwrap();
        let seed = *a.root.as_ref().unwrap().to_seed();
        a.store
            .transaction(|tx| {
                tx.put_meta(META_ROOT_SEAL_PUB, &protection_public(&K))?;
                store_seed(tx, &seed)
            })
            .unwrap();
        (path, seed)
    }

    fn has(c: &Core, key: &str) -> bool {
        c.store.get_meta_raw(key).unwrap().is_some()
    }

    /// Before the migration, `store_seed` (the extension, phone locked)
    /// seals v1 to the v1 key: never in clear, never v2.
    #[test]
    fn store_seed_before_migration_writes_v1() {
        let dir = tempfile::tempdir().unwrap();
        let (path, seed) = v1_device(&dir);
        let a = Core::open(&path, &DB, NOW).unwrap();
        assert!(has(&a, META_ROOT_SEALED));
        assert!(!has(&a, META_ROOT));
        assert!(!has(&a, META_ROOT_SEALED_V2));
        assert!(!has(&a, META_ROOT_SEAL_PUB_V2));
        let sealed = a
            .store
            .get_meta::<SealedSeed>(META_ROOT_SEALED)
            .unwrap()
            .unwrap();
        assert_eq!(*open(&sealed, &K).unwrap(), seed);
        assert_eq!(a.root_state().unwrap(), RootState::Locked);
        assert!(a.root_protected().unwrap());
    }

    /// The first unlock after the update: `NeedsNewKey`, nothing written;
    /// then with `k2`, migrated in one go; `k` opens nothing any more.
    #[test]
    fn unlock_needs_new_key_then_migrates() {
        let dir = tempfile::tempdir().unwrap();
        let (path, seed) = v1_device(&dir);
        let mut rng = StdRng::seed_from_u64(12);
        let mut a = Core::open(&path, &DB, NOW).unwrap();
        // A wrong key is refused before anything else.
        assert_eq!(
            a.unlock_root(&[1; 32], None, NOW, &mut rng),
            Err(CoreError::Crypto)
        );
        let before = a.store.get_meta_raw(META_ROOT_SEALED).unwrap();
        assert_eq!(
            a.unlock_root(&K, None, NOW, &mut rng).unwrap(),
            UnlockOutcome::NeedsNewKey
        );
        assert_eq!(a.store.get_meta_raw(META_ROOT_SEALED).unwrap(), before);
        assert!(has(&a, META_ROOT_SEAL_PUB));
        assert!(!has(&a, META_ROOT_SEAL_PUB_V2));
        assert_eq!(a.root_state().unwrap(), RootState::Locked);
        // `k2` must be another key.
        assert_eq!(
            a.unlock_root(&K, Some(&K), NOW, &mut rng),
            Err(CoreError::Crypto)
        );
        assert_eq!(
            a.unlock_root(&K, Some(&K2), NOW, &mut rng).unwrap(),
            UnlockOutcome::Migrated
        );
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
        assert!(!has(&a, META_ROOT_SEAL_PUB));
        assert!(!has(&a, META_ROOT_SEALED));
        assert!(!has(&a, META_ROOT));
        let public = a
            .store
            .get_meta::<Vec<u8>>(META_ROOT_SEAL_PUB_V2)
            .unwrap()
            .unwrap();
        assert_eq!(public, protection_public_v2(&K2).to_vec());
        let sealed = a
            .store
            .get_meta::<SealedSeedV2>(META_ROOT_SEALED_V2)
            .unwrap()
            .unwrap();
        assert_eq!(*open_v2(&sealed, &K2).unwrap(), seed);
        drop(a);
        let mut a = Core::open(&path, &DB, NOW).unwrap();
        assert_eq!(a.root_state().unwrap(), RootState::Locked);
        assert_eq!(
            a.unlock_root(&K, None, NOW, &mut rng),
            Err(CoreError::Crypto)
        );
        assert_eq!(
            a.unlock_root(&K2, None, NOW, &mut rng).unwrap(),
            UnlockOutcome::Unlocked
        );
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
        // A seed stored after the migration is sealed v2.
        a.store.transaction(|tx| store_seed(tx, &seed)).unwrap();
        assert!(!has(&a, META_ROOT_SEALED));
        assert!(has(&a, META_ROOT_SEALED_V2));
    }

    /// v1 and v2 side by side after the migration: the v1 is the newer,
    /// opened, sealed again v2 (no new key) and deleted.
    #[test]
    fn v1_written_after_migration_is_resealed() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = v1_device(&dir);
        let mut rng = StdRng::seed_from_u64(13);
        let mut a = Core::open(&path, &DB, NOW).unwrap();
        a.unlock_root(&K, Some(&K2), NOW, &mut rng).unwrap();
        let seed = *a.root.as_ref().unwrap().to_seed();
        a.lock_root().unwrap();
        // Written v1 by a process that still saw the v1 key.
        a.store
            .put_meta(
                META_ROOT_SEALED,
                &seal(&seed, &protection_public(&K)).unwrap(),
            )
            .unwrap();
        // `k2` opens the root still (the v1 it cannot read stays).
        assert_eq!(
            a.unlock_root(&K2, None, NOW, &mut rng).unwrap(),
            UnlockOutcome::Unlocked
        );
        assert!(has(&a, META_ROOT_SEALED));
        a.lock_root().unwrap();
        // `k` opens the v1: sealed again v2, without a new key.
        assert_eq!(
            a.unlock_root(&K, None, NOW, &mut rng).unwrap(),
            UnlockOutcome::Migrated
        );
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
        assert!(!has(&a, META_ROOT_SEALED));
        assert_eq!(
            a.store
                .get_meta::<Vec<u8>>(META_ROOT_SEAL_PUB_V2)
                .unwrap()
                .unwrap(),
            protection_public_v2(&K2).to_vec()
        );
        let sealed = a
            .store
            .get_meta::<SealedSeedV2>(META_ROOT_SEALED_V2)
            .unwrap()
            .unwrap();
        assert_eq!(*open_v2(&sealed, &K2).unwrap(), seed);
        a.lock_root().unwrap();
        assert_eq!(
            a.unlock_root(&K2, None, NOW, &mut rng).unwrap(),
            UnlockOutcome::Unlocked
        );
    }

    /// A v1 key without a seed (a linked device): not counted as protected,
    /// so the app gives it a new key; `protect_root` moves it to v2 and a
    /// seed received later is sealed v2.
    #[test]
    fn v1_key_without_seed_moves_to_v2() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(14);
        let (mut a, _) = Core::create(&dir.path().join("db"), &DB, "a", NOW, &mut rng).unwrap();
        let seed = *a.root.as_ref().unwrap().to_seed();
        a.store.transaction(|tx| delete_seed(tx)).unwrap();
        a.store
            .put_meta(META_ROOT_SEAL_PUB, &protection_public(&K))
            .unwrap();
        assert!(!a.root_protected().unwrap());
        // Through the unlock too: `k` is checked, then `NeedsNewKey`.
        assert_eq!(
            a.unlock_root(&[1; 32], None, NOW, &mut rng),
            Err(CoreError::Crypto)
        );
        assert_eq!(
            a.unlock_root(&K, None, NOW, &mut rng).unwrap(),
            UnlockOutcome::NeedsNewKey
        );
        a.protect_root(&K2).unwrap();
        assert!(a.root_protected().unwrap());
        assert!(!has(&a, META_ROOT_SEAL_PUB));
        assert!(has(&a, META_ROOT_SEAL_PUB_V2));
        a.store.transaction(|tx| store_seed(tx, &seed)).unwrap();
        assert!(!has(&a, META_ROOT_SEALED));
        assert!(!has(&a, META_ROOT));
        assert!(has(&a, META_ROOT_SEALED_V2));
    }

    /// The same through the unlock with a new key.
    #[test]
    fn v1_key_without_seed_migrates_on_unlock() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(15);
        let (mut a, _) = Core::create(&dir.path().join("db"), &DB, "a", NOW, &mut rng).unwrap();
        a.store.transaction(|tx| delete_seed(tx)).unwrap();
        a.store
            .put_meta(META_ROOT_SEAL_PUB, &protection_public(&K))
            .unwrap();
        assert_eq!(
            a.unlock_root(&K, Some(&K2), NOW, &mut rng).unwrap(),
            UnlockOutcome::Migrated
        );
        assert!(!has(&a, META_ROOT_SEAL_PUB));
        assert!(has(&a, META_ROOT_SEAL_PUB_V2));
        assert_eq!(a.root_state().unwrap(), RootState::None);
    }

    /// A database without a protection key goes to v2 through
    /// `protect_root`; one sealed v1 is refused there (its migration takes
    /// a new key, through `unlock_root`).
    #[test]
    fn protect_writes_v2() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(16);
        let (mut a, _) = Core::create(&dir.path().join("db"), &DB, "a", NOW, &mut rng).unwrap();
        let seed = *a.root.as_ref().unwrap().to_seed();
        assert!(has(&a, META_ROOT));
        a.protect_root(&K2).unwrap();
        assert!(!has(&a, META_ROOT));
        assert!(!has(&a, META_ROOT_SEAL_PUB));
        assert!(!has(&a, META_ROOT_SEALED));
        assert_eq!(
            a.store
                .get_meta::<Vec<u8>>(META_ROOT_SEAL_PUB_V2)
                .unwrap()
                .unwrap(),
            protection_public_v2(&K2).to_vec()
        );
        let sealed = a
            .store
            .get_meta::<SealedSeedV2>(META_ROOT_SEALED_V2)
            .unwrap()
            .unwrap();
        assert_eq!(*open_v2(&sealed, &K2).unwrap(), seed);
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);

        let dir = tempfile::tempdir().unwrap();
        let (path, _) = v1_device(&dir);
        let mut a = Core::open(&path, &DB, NOW).unwrap();
        assert_eq!(a.protect_root(&K), Err(CoreError::Crypto));
        assert_eq!(a.protect_root(&K2), Err(CoreError::Crypto));
        assert!(has(&a, META_ROOT_SEALED));
        assert!(!has(&a, META_ROOT_SEAL_PUB_V2));
    }

    /// The phrase seals the root again v2, the v1 gone.
    #[test]
    fn reseal_writes_v2() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = StdRng::seed_from_u64(17);
        let path = dir.path().join("db");
        let (mut a, phrase) = Core::create(&path, &DB, "a", NOW, &mut rng).unwrap();
        let seed = *a.root.as_ref().unwrap().to_seed();
        a.store
            .transaction(|tx| {
                tx.put_meta(META_ROOT_SEAL_PUB, &protection_public(&K))?;
                store_seed(tx, &seed)
            })
            .unwrap();
        a.reseal_root(phrase.as_str(), &K2, NOW, &mut rng).unwrap();
        assert!(!has(&a, META_ROOT_SEAL_PUB));
        assert!(!has(&a, META_ROOT_SEALED));
        assert!(has(&a, META_ROOT_SEALED_V2));
        assert_eq!(a.root_state().unwrap(), RootState::Unlocked);
    }
}
