//! Token issuance (spec §8.3): the request a device sends to the gate, and
//! the gate's answer.
//!
//! The request carries the device certificate (which ties the device to its
//! root), the identity's stamp, the day and the blinded tokens, and the
//! device signs it (label `ADMISSION_ISSUE`); the root key, behind Face ID,
//! does not sign. It is sealed to the gate's hybrid key with the layout of
//! the moderation seal (`moderation::seal_under`, context `GATE_SEAL`), so
//! that the relaying node reads none of it.
//!
//! The answer, blind signatures or a refusal, is encrypted with the
//! request's fresh 32-byte reply key (ChaCha20-Poly1305, zero nonce, AD
//! `ADMISSION_REPLY`): the node cannot tell a refusal from a batch either.

use barking_hybrid::DecapsulationKey;
use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};
use x25519_dalek::StaticSecret;
use zeroize::Zeroizing;

use crate::crypto::{aead, labels};
use crate::identity::root::labelled;
use crate::identity::{DeviceCertificate, DeviceKeys};
use crate::moderation::{PUBLIC_KEY_LEN, hybrid_key, open_under, seal_under};
use crate::{CoreError, Result};

/// Bytes of one blinded token and of one blind signature (RSA-2048).
pub const BLINDED_BYTES: usize = 256;
/// Most tokens one request asks for: a batch (spec §8.3).
pub const MAX_BATCH: usize = 128;
/// Prefix of the gate's private key file.
pub const SECRET_PREFIX: &str = "barking-gate-key:";

/// A token request, as the device signs it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueRequest {
    pub certificate: DeviceCertificate,
    /// The identity's stamp (`crate::stamp`).
    pub stamp: u64,
    /// The UTC day the tokens are for: today or tomorrow.
    pub day: u32,
    /// The blinded tokens, `BLINDED_BYTES` each, end to end.
    pub blinded: Vec<u8>,
    /// The key the answer is encrypted with.
    pub reply_key: [u8; 32],
    /// The device's signature (label `ADMISSION_ISSUE`).
    #[serde(with = "crate::crypto::bytes64")]
    pub sig: [u8; 64],
}

/// Bytes the device signs: postcard of `(certificate, stamp, day, blinded,
/// reply_key)`.
fn signed_bytes(
    certificate: &DeviceCertificate,
    stamp: u64,
    day: u32,
    blinded: &[u8],
    reply_key: &[u8; 32],
) -> Result<Vec<u8>> {
    postcard::to_allocvec(&(certificate, stamp, day, blinded, reply_key))
        .map_err(|_| CoreError::Malformed("issue request not serializable"))
}

impl IssueRequest {
    /// The request of `device`, certified by `certificate`, for `blinded`
    /// tokens of `day`, with a fresh reply key. More than `MAX_BATCH`
    /// tokens, or bytes that are not whole tokens: `Malformed`.
    pub fn sign(
        certificate: &DeviceCertificate,
        device: &DeviceKeys,
        stamp: u64,
        day: u32,
        blinded: Vec<u8>,
        rng: &mut impl CryptoRng,
    ) -> Result<IssueRequest> {
        if !whole_batch(&blinded) {
            return Err(CoreError::Malformed("blinded tokens"));
        }
        let mut reply_key = [0u8; 32];
        rng.fill_bytes(&mut reply_key);
        let bytes = signed_bytes(certificate, stamp, day, &blinded, &reply_key)?;
        Ok(IssueRequest {
            certificate: certificate.clone(),
            stamp,
            day,
            blinded,
            reply_key,
            sig: device.sign(labels::ADMISSION_ISSUE, &bytes),
        })
    }

    /// Sealed to the gate's public key, for `Request::Issue`.
    pub fn seal(&self, gate: &[u8; PUBLIC_KEY_LEN], rng: &mut impl CryptoRng) -> Result<Vec<u8>> {
        let plain = Zeroizing::new(
            postcard::to_allocvec(self)
                .map_err(|_| CoreError::Malformed("issue request not serializable"))?,
        );
        seal_under(labels::GATE_SEAL, gate, &plain, rng)
    }

    /// Number of tokens asked for.
    pub fn tokens(&self) -> usize {
        self.blinded.len() / BLINDED_BYTES
    }

    /// The blinded tokens, one by one.
    pub fn blinded_tokens(&self) -> impl Iterator<Item = &[u8; BLINDED_BYTES]> {
        self.blinded.as_chunks::<BLINDED_BYTES>().0.iter()
    }

    /// The identity's entry in the bulletin's exclusions
    /// (`moderation::exclusion_entry` of the certificate's root).
    pub fn exclusion_entry(&self) -> [u8; 32] {
        crate::moderation::exclusion_entry(&self.certificate.root.fingerprint())
    }

    /// What the gate counts the quota by: a hash of the root key, never the
    /// key itself.
    pub fn quota_key(&self) -> [u8; 32] {
        blake3::derive_key("barking/v0/admission-quota", &self.certificate.root.0)
    }

    /// The certificate and the device's signature (spec §8.3: after the
    /// cheaper day, exclusion and quota checks).
    pub fn verify_signature(&self) -> Result<()> {
        if !whole_batch(&self.blinded) {
            return Err(CoreError::Malformed("blinded tokens"));
        }
        self.certificate.verify()?;
        let bytes = signed_bytes(
            &self.certificate,
            self.stamp,
            self.day,
            &self.blinded,
            &self.reply_key,
        )?;
        let key = ed25519_dalek::VerifyingKey::from_bytes(&self.certificate.device.sig)
            .map_err(|_| CoreError::InvalidSignature)?;
        key.verify_strict(
            &labelled(labels::ADMISSION_ISSUE, &bytes),
            &ed25519_dalek::Signature::from_bytes(&self.sig),
        )
        .map_err(|_| CoreError::InvalidSignature)
    }

    /// The identity's stamp (the most expensive check).
    pub fn stamp_ok(&self) -> bool {
        crate::stamp::check(&self.certificate.root, self.stamp)
    }
}

fn whole_batch(blinded: &[u8]) -> bool {
    !blinded.is_empty()
        && blinded.len().is_multiple_of(BLINDED_BYTES)
        && blinded.len() / BLINDED_BYTES <= MAX_BATCH
}

/// Why the gate refused a request. Sealed: the relaying node never sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueRefusal {
    /// Unreadable, or not a whole batch.
    Malformed,
    /// The day is neither today nor tomorrow, or the gate has no key for it.
    WrongDay,
    /// The identity is in the bulletin's exclusions.
    Excluded,
    /// The identity has had its batches for the day.
    Quota,
    /// The gate's quota table is full for the day.
    Busy,
    /// The certificate or the device's signature does not verify.
    BadSignature,
    /// The stamp is not the identity's.
    BadStamp,
}

/// The gate's answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueAnswer {
    /// One blind signature per blinded token, in order, end to end.
    Signed(Vec<u8>),
    Refused(IssueRefusal),
}

impl IssueAnswer {
    /// Encrypted with `reply_key`, for `Response::Issued`.
    pub fn seal(&self, reply_key: &[u8; 32]) -> Vec<u8> {
        let plain = postcard::to_allocvec(self).expect("an answer always encodes");
        aead::seal(reply_key, &[0; 12], labels::ADMISSION_REPLY, &plain)
    }

    /// Decrypts an answer sealed with `reply_key`. Altered or wrong key:
    /// `Crypto`.
    pub fn open(reply_key: &[u8; 32], sealed: &[u8]) -> Result<IssueAnswer> {
        let plain = aead::open(reply_key, &[0; 12], labels::ADMISSION_REPLY, sealed)?;
        postcard::from_bytes(&plain).map_err(|_| CoreError::Malformed("issue answer"))
    }
}

/// The gate's sealing key, derived one-way from a 32-byte secret, like the
/// moderation key but under the gate's labels.
pub struct GateKey {
    x25519: StaticSecret,
    mlkem: DecapsulationKey,
    public: Box<[u8; PUBLIC_KEY_LEN]>,
}

impl GateKey {
    /// A new key, with its secret (for the private key file).
    pub fn generate(rng: &mut impl CryptoRng) -> (GateKey, Zeroizing<[u8; 32]>) {
        let mut secret = Zeroizing::new([0u8; 32]);
        rng.fill_bytes(secret.as_mut());
        (GateKey::from_secret(&secret), secret)
    }

    pub fn from_secret(secret: &[u8; 32]) -> GateKey {
        let (x25519, mlkem, public) =
            hybrid_key(secret, labels::GATE_SEAL_X25519, labels::GATE_SEAL_MLKEM);
        GateKey {
            x25519,
            mlkem,
            public,
        }
    }

    /// The key requests are sealed to (the bulletin's `seal`).
    pub fn public(&self) -> &[u8; PUBLIC_KEY_LEN] {
        &self.public
    }

    /// Opens a request sealed by [`IssueRequest::seal`]: `Crypto` if it was
    /// not sealed to this key, `Malformed` if it does not decode.
    pub fn open(&self, sealed: &[u8]) -> Result<IssueRequest> {
        let plain = open_under(
            labels::GATE_SEAL,
            &self.x25519,
            &self.mlkem,
            &self.public,
            sealed,
        )?;
        postcard::from_bytes(&plain).map_err(|_| CoreError::Malformed("issue request"))
    }

    /// The private key file: one line, `SECRET_PREFIX` then the secret in
    /// unpadded base64url.
    pub fn secret_text(secret: &[u8; 32]) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "{SECRET_PREFIX}{}\n",
            data_encoding::BASE64URL_NOPAD.encode(secret)
        ))
    }

    /// Reads a private key file written by [`GateKey::secret_text`].
    pub fn from_secret_text(text: &str) -> Result<GateKey> {
        let raw = Zeroizing::new(
            text.trim()
                .strip_prefix(SECRET_PREFIX)
                .and_then(|b| data_encoding::BASE64URL_NOPAD.decode(b.as_bytes()).ok())
                .ok_or(CoreError::Malformed("gate key"))?,
        );
        let secret: Zeroizing<[u8; 32]> = Zeroizing::new(
            raw.as_slice()
                .try_into()
                .map_err(|_| CoreError::Malformed("gate key"))?,
        );
        Ok(GateKey::from_secret(&secret))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::RootIdentity;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    fn setup() -> (RootIdentity, DeviceKeys, DeviceCertificate) {
        let mut rng = StdRng::seed_from_u64(5);
        let (root, _) = RootIdentity::generate(&mut rng);
        let device = DeviceKeys::generate(&mut rng);
        let cert = DeviceCertificate::issue(&root, &device, "phone", 1_000).unwrap();
        (root, device, cert)
    }

    #[test]
    fn a_request_seals_opens_and_verifies() {
        let mut rng = StdRng::seed_from_u64(6);
        let (_root, device, cert) = setup();
        let (gate, secret) = GateKey::generate(&mut rng);
        let req =
            IssueRequest::sign(&cert, &device, 42, 20_800, vec![7; 2 * 256], &mut rng).unwrap();
        let sealed = req.seal(gate.public(), &mut rng).unwrap();
        let back = GateKey::from_secret_text(&GateKey::secret_text(&secret))
            .unwrap()
            .open(&sealed)
            .unwrap();
        assert_eq!(back, req);
        assert_eq!(back.tokens(), 2);
        back.verify_signature().unwrap();
        assert_eq!(
            back.exclusion_entry(),
            crate::moderation::exclusion_entry(&cert.root.fingerprint())
        );
        // Another gate cannot open it.
        let (other, _) = GateKey::generate(&mut rng);
        assert!(other.open(&sealed).is_err());
    }

    #[test]
    fn an_altered_request_or_a_foreign_certificate_fails() {
        let mut rng = StdRng::seed_from_u64(7);
        let (_root, device, cert) = setup();
        let mut req =
            IssueRequest::sign(&cert, &device, 42, 20_800, vec![7; 256], &mut rng).unwrap();
        req.day += 1;
        assert!(req.verify_signature().is_err());
        // A device signing under someone else's certificate.
        let stranger = DeviceKeys::generate(&mut rng);
        let req = IssueRequest::sign(&cert, &stranger, 42, 20_800, vec![7; 256], &mut rng).unwrap();
        assert!(req.verify_signature().is_err());
        // Not whole tokens, or more than a batch.
        assert!(IssueRequest::sign(&cert, &device, 0, 1, vec![7; 255], &mut rng).is_err());
        assert!(IssueRequest::sign(&cert, &device, 0, 1, vec![7; 129 * 256], &mut rng).is_err());
    }

    #[test]
    fn an_answer_opens_only_with_its_reply_key() {
        let answer = IssueAnswer::Refused(IssueRefusal::Quota);
        let sealed = answer.seal(&[1; 32]);
        assert_eq!(IssueAnswer::open(&[1; 32], &sealed).unwrap(), answer);
        assert!(IssueAnswer::open(&[2; 32], &sealed).is_err());
        let signed = IssueAnswer::Signed(vec![9; 512]);
        assert_eq!(
            IssueAnswer::open(&[3; 32], &signed.seal(&[3; 32])).unwrap(),
            signed
        );
    }
}
