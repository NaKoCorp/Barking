//! Rescue identity: a pseudo-device derived from the root seed, so that
//! contacts can still reach a user who restored their account from the
//! recovery phrase alone.

use super::device::{DeviceKeys, DevicePublic};
use super::root::{RootIdentity, RootPublic};
use crate::crypto::{bytes64, kdf::hkdf_sha256, labels};
use crate::handshake::prekeys::{PrekeyBundle, PrekeySecrets};
use crate::{CoreError, Result};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Identifier of the rescue signed prekey and ML-KEM key.
const RESCUE_PREKEY_ID: u32 = 1;

/// Secret keys of the rescue device. Never leave the device holding the
/// root seed.
#[derive(Debug)]
pub struct RescueKeys {
    pub device: DeviceKeys,
    pub prekeys: PrekeySecrets,
}

impl RescueKeys {
    /// Derives the rescue device and its prekeys from the root seed.
    /// Deterministic; the bundle has no one-time key.
    pub fn from_seed(seed: &[u8; 32]) -> Result<RescueKeys> {
        let mut dev = Zeroizing::new([0u8; 64]);
        hkdf_sha256(None, seed, labels::RESCUE_DEVICE, &mut *dev)?;
        let mut sig = Zeroizing::new([0u8; 32]);
        let mut dh = Zeroizing::new([0u8; 32]);
        sig.copy_from_slice(&dev[..32]);
        dh.copy_from_slice(&dev[32..]);
        let device = DeviceKeys::from_secrets(*sig, *dh);

        // spk(32) || ML-KEM seed d||z (64)
        let mut pre = Zeroizing::new([0u8; 96]);
        hkdf_sha256(None, seed, labels::RESCUE_PREKEYS, &mut *pre)?;
        let mut spk = Zeroizing::new([0u8; 32]);
        let mut pq_seed = Zeroizing::new([0u8; 64]);
        spk.copy_from_slice(&pre[..32]);
        pq_seed.copy_from_slice(&pre[32..]);
        let prekeys = PrekeySecrets::from_parts(RESCUE_PREKEY_ID, *spk, RESCUE_PREKEY_ID, &pq_seed);
        Ok(RescueKeys { device, prekeys })
    }

    /// Bundle signed by the rescue device, without one-time key.
    pub fn bundle(&self) -> PrekeyBundle {
        self.prekeys.bundle(&self.device, false)
    }

    /// Certificate: the root attests the rescue bundle.
    pub fn cert(&self, root: &RootIdentity) -> RescueCert {
        let bundle = self.bundle();
        let root_sig = root.sign(labels::RESCUE_CERT, &bundle.signed_bytes());
        RescueCert { bundle, root_sig }
    }
}

/// Public rescue certificate handed to contacts: the rescue bundle and the
/// root's signature over it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct RescueCert {
    pub bundle: PrekeyBundle,
    /// Root signature (label `RESCUE_CERT`) over `bundle.signed_bytes()`.
    #[serde(with = "bytes64")]
    pub root_sig: [u8; 64],
}

impl RescueCert {
    /// Verifies the bundle (own device signature, key size), that it offers
    /// no one-time key, then the root signature.
    pub fn verify(&self, root: &RootPublic) -> Result<()> {
        self.bundle.verify()?;
        if self.bundle.opk.is_some() {
            return Err(CoreError::Malformed("rescue bundle with one-time key"));
        }
        root.verify(
            labels::RESCUE_CERT,
            &self.bundle.signed_bytes(),
            &self.root_sig,
        )
    }

    /// Public keys of the rescue device.
    pub fn device(&self) -> &DevicePublic {
        &self.bundle.device
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescue_keys_are_deterministic() {
        let s = [7u8; 32];
        assert_eq!(
            RescueKeys::from_seed(&s).unwrap().bundle(),
            RescueKeys::from_seed(&s).unwrap().bundle()
        );
    }

    #[test]
    fn rescue_keys_differ_per_seed() {
        assert_ne!(
            RescueKeys::from_seed(&[1; 32]).unwrap().bundle().device,
            RescueKeys::from_seed(&[2; 32]).unwrap().bundle().device
        );
    }

    #[test]
    fn rescue_cert_verifies_against_own_root_only() {
        let root = RootIdentity::from_seed(&[3; 32]);
        let cert = RescueKeys::from_seed(&[3; 32]).unwrap().cert(&root);
        assert!(cert.verify(&root.public()).is_ok());
        assert!(
            cert.verify(&RootIdentity::from_seed(&[4; 32]).public())
                .is_err()
        );
    }

    #[test]
    fn tampered_rescue_cert_is_refused() {
        let root = RootIdentity::from_seed(&[3; 32]);
        let good = RescueKeys::from_seed(&[3; 32]).unwrap().cert(&root);
        let mut cert = good.clone();
        cert.bundle.pq_ek[0] ^= 1;
        assert!(cert.verify(&root.public()).is_err());
        let mut cert = good.clone();
        cert.root_sig[0] ^= 1;
        assert!(cert.verify(&root.public()).is_err());
    }

    #[test]
    fn rescue_bundle_has_no_one_time_key() {
        assert_eq!(RescueKeys::from_seed(&[5; 32]).unwrap().bundle().opk, None);
    }

    #[test]
    fn rescue_cert_roundtrips_and_exposes_device() {
        let root = RootIdentity::from_seed(&[3; 32]);
        let keys = RescueKeys::from_seed(&[3; 32]).unwrap();
        let cert = keys.cert(&root);
        let back: RescueCert =
            postcard::from_bytes(&postcard::to_allocvec(&cert).unwrap()).unwrap();
        assert_eq!(back, cert);
        assert_eq!(*back.device(), keys.device.public());
    }

    #[test]
    fn rescue_cert_with_one_time_key_is_refused() {
        let root = RootIdentity::from_seed(&[3; 32]);
        let keys = RescueKeys::from_seed(&[3; 32]).unwrap();
        let mut bundle = keys.bundle();
        bundle.opk = Some((9, [1; 32]));
        bundle.sig = keys.device.sign(labels::PREKEYS, &bundle.signed_bytes());
        let root_sig = root.sign(labels::RESCUE_CERT, &bundle.signed_bytes());
        let cert = RescueCert { bundle, root_sig };
        assert!(cert.verify(&root.public()).is_err());
    }

    /// Pinned public output of the rescue derivation for a fixed root seed:
    /// a change to the labels, the HKDF layout or the key generation breaks
    /// every rescue certificate already handed to contacts.
    #[test]
    fn rescue_public_keys_are_pinned() {
        use data_encoding::HEXLOWER;
        let bundle = RescueKeys::from_seed(&[7; 32]).unwrap().bundle();
        assert_eq!(
            HEXLOWER.encode(&bundle.device.sig),
            "afcdb4fd110af0a1cf095551adaf44232dd50629cfa7f12f20968195750be488"
        );
        assert_eq!(
            HEXLOWER.encode(&bundle.device.dh),
            "3af781063857b53bf7c2aa6122efd0a6b16911399b1996dc2be705f63c435902"
        );
        assert_eq!(
            HEXLOWER.encode(&bundle.spk),
            "51fa4d28eb31027dd394dd70fbf566d509e66efd5b253928c1cde229bd193d41"
        );
        // The ML-KEM key is 1184 bytes: pinned by its BLAKE3 hash.
        assert_eq!(bundle.pq_ek.len(), 1184);
        assert_eq!(
            HEXLOWER.encode(blake3::hash(&bundle.pq_ek).as_bytes()),
            "5a26b715aa3aeaf319871d85b30aee2ff9c831422b0872a85ad3918d93e47332"
        );
    }
}
