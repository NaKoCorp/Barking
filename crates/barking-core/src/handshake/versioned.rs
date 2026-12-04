//! Versioned key bundle (spec §5.1): a [`PrekeyBundle`], unchanged, wrapped
//! with its generation counter and issue date under a second signature of
//! the same device. `gen` orders a device's bundles (never the clock);
//! `issued_at` only serves age checks.

use crate::crypto::bytes64;
use crate::crypto::labels;
use crate::handshake::PrekeyBundle;
use crate::identity::DeviceKeys;
use crate::identity::root::labelled;
use crate::{CoreError, Result};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

/// A key bundle with its generation, signed by its device (label
/// `VERSIONED_BUNDLE`) over `gen (8 LE) || issued_at (8 LE) ||
/// bundle.signed_bytes()`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct VersionedBundle {
    pub bundle: PrekeyBundle,
    /// Generation counter of the device: +1 per rotation.
    pub r#gen: u64,
    /// Issue date (Unix seconds), for age checks only.
    pub issued_at: u64,
    #[serde(with = "bytes64")]
    pub sig: [u8; 64],
}

impl VersionedBundle {
    fn signed_bytes(bundle: &PrekeyBundle, r#gen: u64, issued_at: u64) -> Vec<u8> {
        let inner = bundle.signed_bytes();
        let mut out = Vec::with_capacity(16 + inner.len());
        out.extend_from_slice(&r#gen.to_le_bytes());
        out.extend_from_slice(&issued_at.to_le_bytes());
        out.extend_from_slice(&inner);
        out
    }

    /// Wraps `bundle` (which `dev` signed) under generation `gen`.
    pub fn sign(dev: &DeviceKeys, bundle: PrekeyBundle, r#gen: u64, issued_at: u64) -> Self {
        let sig = dev.sign(
            labels::VERSIONED_BUNDLE,
            &Self::signed_bytes(&bundle, r#gen, issued_at),
        );
        VersionedBundle {
            bundle,
            r#gen,
            issued_at,
            sig,
        }
    }

    /// Verifies `bundle` (its own device signature) then the signature of
    /// the same device over the generation and the date.
    pub fn verify(&self) -> Result<()> {
        self.bundle.verify()?;
        let key = VerifyingKey::from_bytes(&self.bundle.device.sig)
            .map_err(|_| CoreError::InvalidSignature)?;
        let data = labelled(
            labels::VERSIONED_BUNDLE,
            &Self::signed_bytes(&self.bundle, self.r#gen, self.issued_at),
        );
        key.verify_strict(&data, &Signature::from_bytes(&self.sig))
            .map_err(|_| CoreError::InvalidSignature)
    }

    /// A bundle read from a card stored before versioning (v1/v2):
    /// generation 0, no date, null signature. Only `ContactCard::decode_stored`
    /// builds one; it never verifies.
    pub(crate) fn legacy(bundle: PrekeyBundle) -> Self {
        VersionedBundle {
            bundle,
            r#gen: 0,
            issued_at: 0,
            sig: [0u8; 64],
        }
    }

    /// Built by [`VersionedBundle::legacy`]: null signature.
    pub fn is_legacy(&self) -> bool {
        self.sig == [0u8; 64]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handshake::PrekeySecrets;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    fn setup() -> (DeviceKeys, PrekeyBundle) {
        let mut rng = StdRng::seed_from_u64(61);
        let dev = DeviceKeys::generate(&mut rng);
        let bundle = PrekeySecrets::generate(&mut rng, 0).bundle(&dev, false);
        (dev, bundle)
    }

    #[test]
    fn versioned_sign_verify() {
        let (dev, bundle) = setup();
        let vb = VersionedBundle::sign(&dev, bundle.clone(), 3, 1_700_000_000);
        vb.verify().unwrap();
        assert_eq!(vb.bundle, bundle);
        assert_eq!((vb.r#gen, vb.issued_at), (3, 1_700_000_000));
        assert!(!vb.is_legacy());
        // Signed by the bundle's device over exactly
        // label || gen LE || issued_at LE || bundle.signed_bytes().
        let mut msg = b"barking/v1/versioned-bundle".to_vec();
        msg.extend_from_slice(&3u64.to_le_bytes());
        msg.extend_from_slice(&1_700_000_000u64.to_le_bytes());
        msg.extend_from_slice(&bundle.signed_bytes());
        VerifyingKey::from_bytes(&dev.public().sig)
            .unwrap()
            .verify_strict(&msg, &Signature::from_bytes(&vb.sig))
            .unwrap();
    }

    #[test]
    fn versioned_rejects_tampered_gen() {
        let (dev, bundle) = setup();
        let good = VersionedBundle::sign(&dev, bundle, 3, 100);
        let mut vb = good.clone();
        vb.r#gen = 4;
        assert_eq!(vb.verify(), Err(CoreError::InvalidSignature));
        let mut vb = good.clone();
        vb.issued_at = 101;
        assert_eq!(vb.verify(), Err(CoreError::InvalidSignature));
        let mut vb = good.clone();
        vb.sig[5] ^= 1;
        assert_eq!(vb.verify(), Err(CoreError::InvalidSignature));
        // The inner bundle is still checked on its own.
        let mut vb = good.clone();
        vb.bundle.spk[0] ^= 1;
        assert_eq!(vb.verify(), Err(CoreError::InvalidSignature));
        // Wrapped by another device than the bundle's.
        let other = DeviceKeys::generate(&mut StdRng::seed_from_u64(62));
        let vb = VersionedBundle::sign(&other, good.bundle.clone(), 3, 100);
        assert_eq!(vb.verify(), Err(CoreError::InvalidSignature));
    }

    #[test]
    fn legacy_bundle_never_verifies() {
        let (_, bundle) = setup();
        let vb = VersionedBundle::legacy(bundle);
        assert!(vb.is_legacy());
        assert_eq!((vb.r#gen, vb.issued_at, vb.sig), (0, 0, [0u8; 64]));
        assert_eq!(vb.verify(), Err(CoreError::InvalidSignature));
    }

    /// Postcard of a fixed versioned bundle (seed 61, gen 3, issued_at
    /// 1_700_000_000), frozen at its introduction.
    const VERSIONED_GOLDEN: &str = include_str!("../../tests/data/versioned-bundle.hex");

    #[test]
    fn versioned_golden_bytes() {
        let (dev, bundle) = setup();
        let vb = VersionedBundle::sign(&dev, bundle, 3, 1_700_000_000);
        let bytes = postcard::to_allocvec(&vb).unwrap();
        assert_eq!(
            data_encoding::HEXLOWER.encode(&bytes),
            VERSIONED_GOLDEN.trim()
        );
        assert_eq!(postcard::from_bytes::<VersionedBundle>(&bytes).unwrap(), vb);
    }
}
