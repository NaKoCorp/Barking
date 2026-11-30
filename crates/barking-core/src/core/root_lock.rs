//! The root seed at rest, sealed to a per-device protection key (security
//! review M4).
//!
//! The seed derives the root (which signs my device list and my card), the
//! rescue keys and the backup keys: whoever reads it is me. The database
//! key opens without the user (the notification extension reads the
//! database while the phone is locked), so the seed must not sit there in
//! clear. Instead:
//!
//! - each device has a protection key `k` (32 random bytes) that the
//!   platform keeps behind the user's presence (Face ID or the device
//!   passcode); the database holds only its X25519 public key
//!   (`META_ROOT_SEAL_PUB`);
//! - the seed is stored sealed to that public key (`META_ROOT_SEALED`):
//!   an X25519 exchange with an ephemeral key, HKDF, XChaCha20-Poly1305.
//!   Sealing needs no secret, so a seed received by an admin transfer while
//!   the phone is locked (in the extension) is sealed at once, never written
//!   in clear;
//! - opening it takes `k`, handed by the app after the user's presence
//!   (`Core::unlock_root`). Until then the device holds the root but cannot
//!   use it: the automatic paths that need it (rescue mailbox, backup
//!   writes) skip, and the ones the user starts answer `RootLocked`.
//!
//! A device without a protection key (no passcode on the phone, or a
//! database written before this version) keeps the seed in clear
//! (`META_ROOT`), as before, until `Core::protect_root` seals it.
//!
//! The ephemeral key of a seal is derived from the seed and the public key,
//! so sealing is deterministic: the same seed to the same key gives the same
//! bytes, which reveals nothing more than that it did not change.

use serde::{Deserialize, Serialize};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use super::META_ROOT;
use crate::crypto::{aead, kdf::hkdf_sha256};
use crate::store::Queries;
use crate::{CoreError, Result};

/// The seed sealed to the protection key.
pub(super) const META_ROOT_SEALED: &str = "root_seed_sealed";
/// The X25519 public key of this device's protection key.
pub(super) const META_ROOT_SEAL_PUB: &str = "root_seal_public";

/// HKDF info of the ephemeral key of a seal (from the seed).
const SEAL_EPHEMERAL: &[u8] = b"barking/v1/root-seal-ephemeral";
/// HKDF info of the sealing key (from the exchange).
const SEAL_KEY: &[u8] = b"barking/v1/root-seal-key";
/// Associated data of the sealed seed.
const SEAL_AD: &[u8] = b"barking/v1/root-seal";

#[derive(Serialize, Deserialize)]
struct SealedSeed {
    /// Ephemeral X25519 public key.
    eph: [u8; 32],
    /// Nonce-prefixed XChaCha20-Poly1305 of the seed.
    ct: Vec<u8>,
}

/// The public key of the protection key `k`.
pub(super) fn protection_public(k: &[u8; 32]) -> [u8; 32] {
    PublicKey::from(&StaticSecret::from(*k)).to_bytes()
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

/// Whether this device holds the root seed, sealed or not.
pub(super) fn holds_seed(q: &impl Queries) -> Result<bool> {
    Ok(q.get_meta::<SealedSeed>(META_ROOT_SEALED)?.is_some()
        || q.get_meta::<[u8; 32]>(META_ROOT)?.is_some())
}

/// Whether the seed is sealed (so the root is usable only once unlocked).
pub(super) fn is_sealed(q: &impl Queries) -> Result<bool> {
    Ok(q.get_meta::<SealedSeed>(META_ROOT_SEALED)?.is_some())
}

/// Whether this device has a protection key.
pub(super) fn is_protected(q: &impl Queries) -> Result<bool> {
    Ok(q.get_meta::<[u8; 32]>(META_ROOT_SEAL_PUB)?.is_some())
}

/// The seed in clear: a device without a protection key only.
pub(super) fn clear_seed(q: &impl Queries) -> Result<Option<Zeroizing<[u8; 32]>>> {
    Ok(q.get_meta::<[u8; 32]>(META_ROOT)?.map(Zeroizing::new))
}

/// Stores `seed`: sealed when this device has a protection key, in clear
/// otherwise (a phone without passcode, or before `protect_root`).
pub(super) fn store_seed(q: &impl Queries, seed: &[u8; 32]) -> Result<()> {
    match q.get_meta::<[u8; 32]>(META_ROOT_SEAL_PUB)? {
        Some(public) => {
            q.put_meta(META_ROOT_SEALED, &seal(seed, &public)?)?;
            q.delete_meta(META_ROOT)?;
        }
        None => q.put_meta(META_ROOT, seed)?,
    }
    Ok(())
}

/// Forgets the seed, sealed or not.
pub(super) fn delete_seed(q: &impl Queries) -> Result<()> {
    q.delete_meta(META_ROOT)?;
    q.delete_meta(META_ROOT_SEALED)?;
    Ok(())
}

/// The seed, opened with the protection key `k` (or in clear on a device
/// without one). `Crypto` if `k` is not this device's key; `None` without a
/// seed.
pub(super) fn open_seed(q: &impl Queries, k: &[u8; 32]) -> Result<Option<Zeroizing<[u8; 32]>>> {
    match q.get_meta::<SealedSeed>(META_ROOT_SEALED)? {
        Some(sealed) => open(&sealed, k).map(Some),
        None => clear_seed(q),
    }
}

/// Sets the protection key whose public key is that of `k` and seals the
/// seed held in clear, if any. A device already protected by another key
/// keeps it: `Crypto` unless `k` opens the sealed seed (then the seed is
/// sealed again to `k`, a key replaced by the platform).
pub(super) fn protect(q: &impl Queries, k: &[u8; 32]) -> Result<()> {
    let public = protection_public(k);
    let seed = match q.get_meta::<SealedSeed>(META_ROOT_SEALED)? {
        Some(sealed) => Some(open(&sealed, k)?),
        None => clear_seed(q)?,
    };
    q.put_meta(META_ROOT_SEAL_PUB, &public)?;
    if let Some(seed) = seed {
        store_seed(q, &seed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
