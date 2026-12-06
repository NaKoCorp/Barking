//! Hybrid X25519 + ML-KEM-768 encapsulation primitive.
//!
//! The encapsulator combines a fresh X25519 Diffie-Hellman with an ML-KEM-768
//! encapsulation; the input keying material handed to the caller's KDF is
//! `ss_mlkem (32) || dh (32)`. The X25519 half on the opening side is computed
//! by the caller (`x_dh`), so the recipient's X25519 secret never has to pass
//! through this crate.
#![forbid(unsafe_code)]

pub use ml_kem;
pub use x25519_dalek;

use hkdf::Hkdf;
use ml_kem::{
    B32, Ciphertext, Decapsulate, EncapsulationKey, KeyExport, MlKem768, Seed, TryKeyInit,
};
use rand_core::CryptoRng;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, Zeroizing};

/// X25519 public key and shared secret length.
pub const X25519_LEN: usize = 32;
/// ML-KEM-768 encapsulation key length.
pub const MLKEM_EK_LEN: usize = 1184;
/// ML-KEM-768 ciphertext length.
pub const MLKEM_CT_LEN: usize = 1088;
/// Hybrid public key: `x25519_pub (32) || mlkem_ek (1184)`.
pub const PUBLIC_LEN: usize = X25519_LEN + MLKEM_EK_LEN;
/// Input keying material: `ss_mlkem (32) || dh (32)`.
pub const IKM_LEN: usize = 64;

/// ML-KEM-768 decapsulation key.
pub type DecapsulationKey = ml_kem::DecapsulationKey<ml_kem::MlKem768>;

/// Errors of the hybrid primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Encapsulation key or ciphertext of the wrong size (or an encapsulation
    /// key that does not decode).
    BadLength,
    /// The X25519 shared secret is all zeros (low-order public key).
    ZeroDh,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::BadLength => "bad hybrid key or ciphertext length",
            Error::ZeroDh => "all-zero X25519 shared secret",
        })
    }
}

impl std::error::Error for Error {}

/// Result of an encapsulation: what goes on the wire (`eph`, `kem_ct`) and
/// the keying material for the KDF.
pub struct Encapsulated {
    /// Ephemeral X25519 public key.
    pub eph: [u8; 32],
    /// ML-KEM-768 ciphertext (`MLKEM_CT_LEN` bytes).
    pub kem_ct: Vec<u8>,
    /// `ss_mlkem || dh`.
    pub ikm: Zeroizing<[u8; 64]>,
}

/// Encapsulates to `x_pub || kem_ek` with fresh randomness.
///
/// # Errors
/// `BadLength` if `kem_ek` is not a valid ML-KEM-768 encapsulation key,
/// `ZeroDh` if `x_pub` yields an all-zero shared secret.
pub fn encapsulate(
    x_pub: &[u8; 32],
    kem_ek: &[u8],
    rng: &mut impl CryptoRng,
) -> Result<Encapsulated, Error> {
    let mut eph_secret = Zeroizing::new([0u8; 32]);
    let mut m = Zeroizing::new([0u8; 32]);
    rng.fill_bytes(eph_secret.as_mut());
    rng.fill_bytes(m.as_mut());
    encapsulate_derived(x_pub, kem_ek, &eph_secret, &m)
}

/// Deterministic encapsulation: the ephemeral X25519 secret and the ML-KEM
/// randomness `m` are supplied by the caller and must be uniform and secret.
///
/// # Errors
/// As [`encapsulate`].
pub fn encapsulate_derived(
    x_pub: &[u8; 32],
    kem_ek: &[u8],
    eph_secret: &[u8; 32],
    m: &[u8; 32],
) -> Result<Encapsulated, Error> {
    if kem_ek.len() != MLKEM_EK_LEN {
        return Err(Error::BadLength);
    }
    let ek = EncapsulationKey::<MlKem768>::new_from_slice(kem_ek).map_err(|_| Error::BadLength)?;

    let eph = StaticSecret::from(*eph_secret);
    let dh = eph.diffie_hellman(&PublicKey::from(*x_pub));
    if !dh.was_contributory() {
        return Err(Error::ZeroDh);
    }

    let (kem_ct, mut ss) = ek.encapsulate_deterministic(&B32::from(*m));
    let ikm = concat_ikm(&ss, dh.as_bytes());
    ss.zeroize();
    Ok(Encapsulated {
        eph: PublicKey::from(&eph).to_bytes(),
        kem_ct: kem_ct.to_vec(),
        ikm,
    })
}

/// Opens an encapsulation. `x_dh` is the X25519 shared secret computed by the
/// caller (recipient secret × `eph`).
///
/// ML-KEM rejects implicitly: a ciphertext for another key yields a
/// pseudo-random IKM, not an error; the caller's AEAD decides.
///
/// # Errors
/// `BadLength` if `kem_ct` is not `MLKEM_CT_LEN` bytes, `ZeroDh` if `x_dh` is
/// all zeros.
pub fn decapsulate(
    x_dh: &[u8; 32],
    kem_dk: &DecapsulationKey,
    kem_ct: &[u8],
) -> Result<Zeroizing<[u8; 64]>, Error> {
    let ct = Ciphertext::<MlKem768>::try_from(kem_ct).map_err(|_| Error::BadLength)?;
    if x_dh.iter().fold(0u8, |acc, b| acc | b) == 0 {
        return Err(Error::ZeroDh);
    }
    let mut ss = kem_dk.decapsulate(&ct);
    let ikm = concat_ikm(&ss, x_dh);
    ss.zeroize();
    Ok(ikm)
}

/// ML-KEM-768 key pair from a 64-byte seed: `(dk, ek bytes)`.
pub fn kem_from_seed(seed: &[u8; 64]) -> (DecapsulationKey, Vec<u8>) {
    let dk = DecapsulationKey::from_seed(Seed::from(*seed));
    let ek = dk.encapsulation_key().to_bytes().to_vec();
    (dk, ek)
}

/// X25519 secret derived one-way from `secret` (HKDF-SHA256, empty salt,
/// `info = label`).
pub fn derive_x25519(secret: &[u8; 32], label: &[u8]) -> StaticSecret {
    let mut out = Zeroizing::new([0u8; 32]);
    hkdf(secret, label, out.as_mut());
    StaticSecret::from(*out)
}

/// 64-byte ML-KEM seed derived one-way from `secret` (HKDF-SHA256, empty
/// salt, `info = label`).
///
/// The label must differ from the one given to [`derive_x25519`]: with the
/// same label, the X25519 secret would be the first half of this seed.
pub fn derive_kem_seed(secret: &[u8; 32], label: &[u8]) -> Zeroizing<[u8; 64]> {
    let mut out = Zeroizing::new([0u8; 64]);
    hkdf(secret, label, out.as_mut());
    out
}

fn hkdf(secret: &[u8; 32], label: &[u8], out: &mut [u8]) {
    Hkdf::<Sha256>::new(None, secret)
        .expand(label, out)
        .expect("32 or 64 bytes are within HKDF-SHA256's output limit");
}

/// `ss_mlkem || dh`.
fn concat_ikm(ss: &[u8], dh: &[u8; 32]) -> Zeroizing<[u8; 64]> {
    let mut ikm = Zeroizing::new([0u8; IKM_LEN]);
    ikm[..32].copy_from_slice(ss);
    ikm[32..].copy_from_slice(dh);
    ikm
}

#[cfg(test)]
mod tests {
    use super::*;
    use hex_literal::hex;
    use rand::SeedableRng;
    use rand::rngs::StdRng;
    use sha2::Digest;

    struct Recipient {
        x: StaticSecret,
        dk: DecapsulationKey,
        ek: Vec<u8>,
    }

    fn recipient(x: [u8; 32], seed: [u8; 64]) -> Recipient {
        let (dk, ek) = kem_from_seed(&seed);
        Recipient {
            x: StaticSecret::from(x),
            dk,
            ek,
        }
    }

    impl Recipient {
        fn x_pub(&self) -> [u8; 32] {
            PublicKey::from(&self.x).to_bytes()
        }

        fn open(&self, enc: &Encapsulated) -> Result<Zeroizing<[u8; 64]>, Error> {
            let x_dh = self.x.diffie_hellman(&PublicKey::from(enc.eph)).to_bytes();
            decapsulate(&x_dh, &self.dk, &enc.kem_ct)
        }
    }

    #[test]
    fn roundtrip() {
        let r = recipient([1; 32], [2; 64]);
        assert_eq!(r.ek.len(), MLKEM_EK_LEN);
        let mut rng = StdRng::seed_from_u64(1);
        let enc = encapsulate(&r.x_pub(), &r.ek, &mut rng).unwrap();
        assert_eq!(enc.kem_ct.len(), MLKEM_CT_LEN);
        assert_eq!(*r.open(&enc).unwrap(), *enc.ikm);
        // Fresh randomness: a second encapsulation differs.
        let enc2 = encapsulate(&r.x_pub(), &r.ek, &mut rng).unwrap();
        assert_ne!(enc.eph, enc2.eph);
        assert_ne!(*enc.ikm, *enc2.ikm);
    }

    #[test]
    fn wrong_kem_key_gives_different_ikm() {
        let r = recipient([1; 32], [2; 64]);
        let (other_dk, _) = kem_from_seed(&[4; 64]);
        let mut rng = StdRng::seed_from_u64(2);
        let enc = encapsulate(&r.x_pub(), &r.ek, &mut rng).unwrap();
        let x_dh = r.x.diffie_hellman(&PublicKey::from(enc.eph)).to_bytes();
        // ML-KEM implicit rejection: no error, but the KEM half differs and the
        // X25519 half matches.
        let ikm = decapsulate(&x_dh, &other_dk, &enc.kem_ct).unwrap();
        assert_ne!(ikm[..32], enc.ikm[..32]);
        assert_eq!(ikm[32..], enc.ikm[32..]);
    }

    #[test]
    fn zero_dh_rejected() {
        let r = recipient([1; 32], [2; 64]);
        let mut rng = StdRng::seed_from_u64(3);
        assert_eq!(
            encapsulate(&[0; 32], &r.ek, &mut rng).err(),
            Some(Error::ZeroDh)
        );
        assert_eq!(
            encapsulate_derived(&[0; 32], &r.ek, &[3; 32], &[5; 32]).err(),
            Some(Error::ZeroDh)
        );
        let enc = encapsulate(&r.x_pub(), &r.ek, &mut rng).unwrap();
        assert_eq!(
            decapsulate(&[0; 32], &r.dk, &enc.kem_ct).err(),
            Some(Error::ZeroDh)
        );
    }

    #[test]
    fn bad_lengths_rejected() {
        let r = recipient([1; 32], [2; 64]);
        let mut rng = StdRng::seed_from_u64(4);
        let short_ek = &r.ek[..MLKEM_EK_LEN - 1];
        assert_eq!(
            encapsulate(&r.x_pub(), short_ek, &mut rng).err(),
            Some(Error::BadLength)
        );
        assert_eq!(
            encapsulate_derived(&r.x_pub(), short_ek, &[3; 32], &[5; 32]).err(),
            Some(Error::BadLength)
        );
        let enc = encapsulate(&r.x_pub(), &r.ek, &mut rng).unwrap();
        let x_dh = r.x.diffie_hellman(&PublicKey::from(enc.eph)).to_bytes();
        assert_eq!(
            decapsulate(&x_dh, &r.dk, &enc.kem_ct[..MLKEM_CT_LEN - 1]).err(),
            Some(Error::BadLength)
        );
    }

    #[test]
    fn derived_is_deterministic() {
        let r = recipient([1; 32], [2; 64]);
        let a = encapsulate_derived(&r.x_pub(), &r.ek, &[3; 32], &[5; 32]).unwrap();
        let b = encapsulate_derived(&r.x_pub(), &r.ek, &[3; 32], &[5; 32]).unwrap();
        assert_eq!(a.eph, b.eph);
        assert_eq!(a.kem_ct, b.kem_ct);
        assert_eq!(*a.ikm, *b.ikm);
        assert_eq!(*r.open(&a).unwrap(), *a.ikm);
        // Each input matters.
        let c = encapsulate_derived(&r.x_pub(), &r.ek, &[3; 32], &[6; 32]).unwrap();
        assert_ne!(a.kem_ct, c.kem_ct);
        let d = encapsulate_derived(&r.x_pub(), &r.ek, &[4; 32], &[5; 32]).unwrap();
        assert_ne!(a.eph, d.eph);

        assert_eq!(
            derive_x25519(&[9; 32], b"a").to_bytes(),
            derive_x25519(&[9; 32], b"a").to_bytes()
        );
        assert_eq!(
            *derive_kem_seed(&[9; 32], b"a"),
            *derive_kem_seed(&[9; 32], b"a")
        );
    }

    #[test]
    fn derived_halves_are_independent() {
        let s = [9; 32];
        let derived = PublicKey::from(&derive_x25519(&s, b"a"));
        let raw = PublicKey::from(&StaticSecret::from(s));
        assert_ne!(derived, raw);
        // Labels separate the derivations.
        assert_ne!(derived, PublicKey::from(&derive_x25519(&s, b"b")));
        assert_ne!(*derive_kem_seed(&s, b"a"), *derive_kem_seed(&s, b"b"));
        // Distinct labels (as callers use) keep the two halves unrelated.
        assert_ne!(
            derive_kem_seed(&s, b"b")[..32],
            derive_x25519(&s, b"a").to_bytes()
        );
    }

    #[test]
    fn golden_ikm() {
        // Frozen on 2026-12-04 by running this implementation once (ml-kem
        // 0.3.4, x25519-dalek 3.0.0) and printing hex(SHA-256(kem_ct)) and
        // hex(ikm): seed [7; 64], recipient X25519 secret [9; 32],
        // eph_secret [3; 32], m [5; 32]. kem_ct is frozen by its SHA-256.
        let r = recipient([9; 32], [7; 64]);
        let enc = encapsulate_derived(&r.x_pub(), &r.ek, &[3; 32], &[5; 32]).unwrap();
        assert_eq!(
            enc.eph,
            PublicKey::from(&StaticSecret::from([3; 32])).to_bytes()
        );
        assert_eq!(
            Sha256::digest(&enc.kem_ct)[..],
            hex!("a0a26f02f3f858b15346b98a7a7c839d5ee4566cbf00ecf19a2fd1bfd11f1b86")
        );
        assert_eq!(
            *enc.ikm,
            hex!(
                "a460a9f9e894897103262a127e5fa7473bdedf586f6a4e24006a109f5fb435ca"
                "d83b04c3f2684f5b4984644d8d9b3b2e2449148408929c1461ab6a3416bb5a7a"
            )
        );
        assert_eq!(*r.open(&enc).unwrap(), *enc.ikm);
    }
}
