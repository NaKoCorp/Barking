//! The moderation key (spec §5.2): NakoCorp's hybrid X25519 + ML-KEM-768
//! key that a report file is sealed to. The app pins its public half; the
//! private half stays offline with NakoCorp.
//!
//! Sealed layout (version 1): `[1] [ephemeral X25519 public key, 32]
//! [ML-KEM ciphertext, 1088] [ChaCha20-Poly1305(plaintext), zero nonce]`.
//! The AEAD key is HKDF-SHA256(empty salt, IKM = ss_mlkem || ss_x25519,
//! info = `MODERATION_SEAL || ephemeral || kem_ct || x25519_pub ||
//! SHA-256(mlkem_ek)`). The key is unique per seal (fresh ephemeral and
//! encapsulation), hence the zero nonce. This is the construction of the
//! push relay's sealed token (`barking_proto::push`), under its own labels.
//!
//! Also the appeal against an exclusion (spec §6.7): a dated statement
//! signed by a device of the excluded identity, with the identity's signed
//! device list, which proves its author controls that identity.

use barking_hybrid::{
    DecapsulationKey, MLKEM_CT_LEN, PUBLIC_LEN, decapsulate, derive_kem_seed, derive_x25519,
    encapsulate, kem_from_seed,
};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::crypto::{aead, kdf::hkdf_sha256, labels};
use crate::identity::root::labelled;
use crate::identity::{DeviceKeys, DeviceList, Fingerprint};
use crate::{CoreError, Result};

/// Prefix of an appeal's text form.
pub const APPEAL_PREFIX: &str = "barking-appeal1:";

/// Public half of the moderation key: `x25519_pub (32) || mlkem_ek (1184)`.
pub const PUBLIC_KEY_LEN: usize = PUBLIC_LEN;
/// Version byte of a sealed file.
pub const SEAL_VERSION: u8 = 1;
/// Header of a sealed file: version, ephemeral key, ML-KEM ciphertext.
pub const SEAL_HEADER_LEN: usize = 1 + 32 + MLKEM_CT_LEN;
/// Prefix of the private key file's single line.
pub const SECRET_PREFIX: &str = "barking-moderation-key:";

/// The moderation key, derived one-way from a 32-byte secret: neither half
/// is the X25519 key of that secret.
pub struct ModerationKey {
    x25519: StaticSecret,
    mlkem: DecapsulationKey,
    public: Box<[u8; PUBLIC_KEY_LEN]>,
}

impl ModerationKey {
    /// A new key, with its secret (to be written to the private key file).
    pub fn generate(rng: &mut impl CryptoRng) -> (ModerationKey, Zeroizing<[u8; 32]>) {
        let mut secret = Zeroizing::new([0u8; 32]);
        rng.fill_bytes(secret.as_mut());
        (ModerationKey::from_secret(&secret), secret)
    }

    pub fn from_secret(secret: &[u8; 32]) -> ModerationKey {
        let (x25519, mlkem, public) = hybrid_key(
            secret,
            labels::MODERATION_SEAL_X25519,
            labels::MODERATION_SEAL_MLKEM,
        );
        ModerationKey {
            x25519,
            mlkem,
            public,
        }
    }

    /// The key a report is sealed to.
    pub fn public(&self) -> &[u8; PUBLIC_KEY_LEN] {
        &self.public
    }

    /// Opens a file sealed by [`seal`] to this key. Wrong version, wrong
    /// key, truncated or altered: `Crypto`.
    pub fn open(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        open_under(
            labels::MODERATION_SEAL,
            &self.x25519,
            &self.mlkem,
            &self.public,
            sealed,
        )
    }

    /// The private key file: one line, `SECRET_PREFIX` then the secret in
    /// unpadded base64url.
    pub fn secret_text(secret: &[u8; 32]) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "{SECRET_PREFIX}{}\n",
            data_encoding::BASE64URL_NOPAD.encode(secret)
        ))
    }

    /// Reads a private key file written by [`ModerationKey::secret_text`].
    pub fn from_secret_text(text: &str) -> Result<ModerationKey> {
        let b64 = text
            .trim()
            .strip_prefix(SECRET_PREFIX)
            .ok_or(CoreError::Malformed("moderation key"))?;
        let raw = Zeroizing::new(
            data_encoding::BASE64URL_NOPAD
                .decode(b64.as_bytes())
                .map_err(|_| CoreError::Malformed("moderation key"))?,
        );
        let secret: Zeroizing<[u8; 32]> = Zeroizing::new(
            raw.as_slice()
                .try_into()
                .map_err(|_| CoreError::Malformed("moderation key"))?,
        );
        Ok(ModerationKey::from_secret(&secret))
    }
}

/// Key identifier: the first 8 bytes of SHA-256 of the public key, the
/// form of the bulletin's key ids (`barking_proto::bulletin::key_id`).
pub fn key_id(public: &[u8; PUBLIC_KEY_LEN]) -> [u8; 8] {
    let h = Sha256::digest(public);
    h[..8].try_into().expect("8-byte prefix")
}

/// The entry of the identity `fp` in the moderation bulletin's exclusions
/// (spec §6.3): `blake3::derive_key(EXCLUSION_ENTRY, fingerprint)`, shown as
/// 64 lowercase hex digits.
pub fn exclusion_entry(fp: &crate::identity::Fingerprint) -> [u8; 32] {
    blake3::derive_key(labels::EXCLUSION_ENTRY, &fp.0)
}

/// Can a file be sealed to `public`: its ML-KEM key decodes and its X25519
/// key is not of low order?
pub fn public_ok(public: &[u8; PUBLIC_KEY_LEN]) -> bool {
    let (x, ek) = public.split_at(32);
    let x: &[u8; 32] = x.try_into().expect("32-byte prefix");
    barking_hybrid::encapsulate_derived(x, ek, &[1; 32], &[1; 32]).is_ok()
}

/// Seals `plaintext` to the moderation key `public`, with a fresh ephemeral
/// key and encapsulation. A public key that fails [`public_ok`]: `Crypto`.
pub fn seal(
    public: &[u8; PUBLIC_KEY_LEN],
    plaintext: &[u8],
    rng: &mut impl CryptoRng,
) -> Result<Vec<u8>> {
    seal_under(labels::MODERATION_SEAL, public, plaintext, rng)
}

/// A hybrid key derived one-way from `secret` under two labels: the
/// X25519 half, the ML-KEM half, and the public key `x25519_pub ||
/// mlkem_ek`.
pub(crate) fn hybrid_key(
    secret: &[u8; 32],
    x25519_label: &[u8],
    mlkem_label: &[u8],
) -> (StaticSecret, DecapsulationKey, Box<[u8; PUBLIC_KEY_LEN]>) {
    let x25519 = derive_x25519(secret, x25519_label);
    let (mlkem, ek) = kem_from_seed(&derive_kem_seed(secret, mlkem_label));
    let mut public = Box::new([0u8; PUBLIC_KEY_LEN]);
    public[..32].copy_from_slice(PublicKey::from(&x25519).as_bytes());
    public[32..].copy_from_slice(&ek);
    (x25519, mlkem, public)
}

/// Opens what [`seal_under`] sealed under `context` to the key whose
/// halves are given. Wrong version, wrong key, truncated or altered:
/// `Crypto`.
pub(crate) fn open_under(
    context: &[u8],
    x25519: &StaticSecret,
    mlkem: &DecapsulationKey,
    public: &[u8; PUBLIC_KEY_LEN],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    if sealed.len() < SEAL_HEADER_LEN || sealed[0] != SEAL_VERSION {
        return Err(CoreError::Crypto);
    }
    let eph: [u8; 32] = sealed[1..33].try_into().map_err(|_| CoreError::Crypto)?;
    let kem_ct = &sealed[33..SEAL_HEADER_LEN];
    let dh = Zeroizing::new(x25519.diffie_hellman(&PublicKey::from(eph)).to_bytes());
    if dh.iter().all(|&b| b == 0) {
        return Err(CoreError::Crypto);
    }
    let ikm = decapsulate(&dh, mlkem, kem_ct).map_err(|_| CoreError::Crypto)?;
    let key = aead_key(context, &ikm, &eph, kem_ct, public)?;
    aead::open(&key, &[0; 12], &[], &sealed[SEAL_HEADER_LEN..]).map(Zeroizing::new)
}

/// [`seal`] under another `context` (the HKDF info's prefix): the layout
/// of this module, for another key and purpose.
pub(crate) fn seal_under(
    context: &[u8],
    public: &[u8; PUBLIC_KEY_LEN],
    plaintext: &[u8],
    rng: &mut impl CryptoRng,
) -> Result<Vec<u8>> {
    let (x, ek) = public.split_at(32);
    let x: &[u8; 32] = x.try_into().expect("32-byte prefix");
    let enc = encapsulate(x, ek, rng).map_err(|_| CoreError::Crypto)?;
    let key = aead_key(context, &enc.ikm, &enc.eph, &enc.kem_ct, public)?;
    let ct = aead::seal(&key, &[0; 12], &[], plaintext);
    let mut out = Vec::with_capacity(SEAL_HEADER_LEN + ct.len());
    out.push(SEAL_VERSION);
    out.extend_from_slice(&enc.eph);
    out.extend_from_slice(&enc.kem_ct);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn aead_key(
    context: &[u8],
    ikm: &[u8; 64],
    eph: &[u8; 32],
    kem_ct: &[u8],
    public: &[u8; PUBLIC_KEY_LEN],
) -> Result<Zeroizing<[u8; 32]>> {
    let (x, ek) = public.split_at(32);
    let mut info = Vec::with_capacity(context.len() + 32 + kem_ct.len() + 64);
    info.extend_from_slice(context);
    info.extend_from_slice(eph);
    info.extend_from_slice(kem_ct);
    info.extend_from_slice(x);
    info.extend_from_slice(&Sha256::digest(ek));
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf_sha256(None, ikm, &info, key.as_mut())?;
    Ok(key)
}

/// An appeal against an exclusion (spec §6.7): `device`, listed in the
/// identity's signed device list `list`, states at `at` that it contests
/// the exclusion of that identity.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Appeal {
    pub list: DeviceList,
    /// Index in `list.certs` of the signing device.
    pub device: u8,
    pub at: u64,
    #[serde(with = "crate::crypto::bytes64")]
    pub sig: [u8; 64],
}

/// What a verified appeal proves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppealCheck {
    pub identity: Fingerprint,
    /// The bulletin entry the appeal is about (`exclusion_entry`).
    pub entry: [u8; 32],
    pub at: u64,
    /// The signing device's declared name.
    pub device_name: String,
}

/// Bytes an appeal signs: postcard of `(root, version, device index, at)`.
fn appeal_bytes(list: &DeviceList, device: u8, at: u64) -> Result<Vec<u8>> {
    postcard::to_allocvec(&(&list.root, list.version, device, at))
        .map_err(|_| CoreError::Malformed("appeal not serializable"))
}

impl Appeal {
    /// The appeal `device` signs at `now`; `device` must be in `list`.
    pub fn sign(list: &DeviceList, device: &DeviceKeys, now: u64) -> Result<Appeal> {
        let me = device.public();
        let index = list
            .certs
            .iter()
            .position(|c| c.device == me)
            .and_then(|i| u8::try_from(i).ok())
            .ok_or(CoreError::DeviceRemoved)?;
        let sig = device.sign(labels::APPEAL, &appeal_bytes(list, index, now)?);
        Ok(Appeal {
            list: list.clone(),
            device: index,
            at: now,
            sig,
        })
    }

    /// The text form mailed to NakoCorp: `APPEAL_PREFIX` then
    /// base64url(postcard), unpadded.
    pub fn to_text(&self) -> Result<String> {
        let bytes = postcard::to_allocvec(self)
            .map_err(|_| CoreError::Malformed("appeal not serializable"))?;
        Ok(format!(
            "{APPEAL_PREFIX}{}",
            data_encoding::BASE64URL_NOPAD.encode(&bytes)
        ))
    }

    /// Reads and verifies an appeal's text form: the device list signed by
    /// its root, the device listed, its signature.
    pub fn verify_text(text: &str) -> Result<AppealCheck> {
        let body = text
            .trim()
            .strip_prefix(APPEAL_PREFIX)
            .ok_or(CoreError::Malformed("not an appeal"))?;
        let bytes = data_encoding::BASE64URL_NOPAD
            .decode(body.as_bytes())
            .map_err(|_| CoreError::Malformed("appeal encoding"))?;
        let appeal: Appeal =
            postcard::from_bytes(&bytes).map_err(|_| CoreError::Malformed("appeal"))?;
        appeal.verify()
    }

    /// Verifies the appeal: see `verify_text`.
    pub fn verify(&self) -> Result<AppealCheck> {
        self.list.verify()?;
        let cert = self
            .list
            .certs
            .get(usize::from(self.device))
            .ok_or(CoreError::InvalidSignature)?;
        let key = ed25519_dalek::VerifyingKey::from_bytes(&cert.device.sig)
            .map_err(|_| CoreError::InvalidSignature)?;
        let data = labelled(
            labels::APPEAL,
            &appeal_bytes(&self.list, self.device, self.at)?,
        );
        key.verify_strict(&data, &ed25519_dalek::Signature::from_bytes(&self.sig))
            .map_err(|_| CoreError::InvalidSignature)?;
        let identity = self.list.root.fingerprint();
        Ok(AppealCheck {
            identity,
            entry: exclusion_entry(&identity),
            at: self.at,
            device_name: cert.name.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    fn identity(seed: u64) -> (DeviceList, DeviceKeys) {
        use crate::identity::{DeviceCertificate, RootIdentity};
        let mut rng = StdRng::seed_from_u64(seed);
        let (root, _) = RootIdentity::generate(&mut rng);
        let device = DeviceKeys::generate(&mut rng);
        let cert = DeviceCertificate::issue(&root, &device, "phone", 1_700_000_000).unwrap();
        let list = DeviceList::sign(&root, 1, vec![cert]).unwrap();
        (list, device)
    }

    #[test]
    fn appeal_roundtrip_proves_the_identity() {
        let (list, device) = identity(10);
        let text = Appeal::sign(&list, &device, 1_800_000_000)
            .unwrap()
            .to_text()
            .unwrap();
        let check = Appeal::verify_text(&text).unwrap();
        assert_eq!(check.identity, list.root.fingerprint());
        assert_eq!(check.entry, exclusion_entry(&list.root.fingerprint()));
        assert_eq!(
            (check.at, check.device_name.as_str()),
            (1_800_000_000, "phone")
        );
    }

    #[test]
    fn appeal_by_a_device_outside_the_identity_fails() {
        let (list, device) = identity(11);
        let (_, stranger) = identity(12);
        // Not in the list: nothing to sign with.
        assert_eq!(
            Appeal::sign(&list, &stranger, 1_800_000_000).err(),
            Some(CoreError::DeviceRemoved)
        );
        // Signed by the stranger under the listed device's index.
        let mut forged = Appeal::sign(&list, &device, 1_800_000_000).unwrap();
        forged.sig = stranger.sign(
            labels::APPEAL,
            &appeal_bytes(&forged.list, forged.device, forged.at).unwrap(),
        );
        assert_eq!(forged.verify().err(), Some(CoreError::InvalidSignature));
        // A date changed after signing.
        let mut redated = Appeal::sign(&list, &device, 1_800_000_000).unwrap();
        redated.at += 1;
        assert_eq!(redated.verify().err(), Some(CoreError::InvalidSignature));
        assert!(Appeal::verify_text("barking-appeal1:AAAA").is_err());
        assert!(Appeal::verify_text("hello").is_err());
    }

    #[test]
    fn seal_open_roundtrip() {
        let mut rng = StdRng::seed_from_u64(1);
        let (key, secret) = ModerationKey::generate(&mut rng);
        assert!(public_ok(key.public()));
        let sealed = seal(key.public(), b"report", &mut rng).unwrap();
        assert_eq!(key.open(&sealed).unwrap().as_slice(), b"report");
        // The same secret read back from its file opens it too.
        let back = ModerationKey::from_secret_text(&ModerationKey::secret_text(&secret)).unwrap();
        assert_eq!(back.public(), key.public());
        assert_eq!(back.open(&sealed).unwrap().as_slice(), b"report");
    }

    #[test]
    fn wrong_key_altered_or_truncated_fails_closed() {
        let mut rng = StdRng::seed_from_u64(2);
        let (key, _) = ModerationKey::generate(&mut rng);
        let (other, _) = ModerationKey::generate(&mut rng);
        let sealed = seal(key.public(), b"report", &mut rng).unwrap();
        assert_eq!(other.open(&sealed).err(), Some(CoreError::Crypto));
        for i in [0, 1, 40, SEAL_HEADER_LEN, sealed.len() - 1] {
            let mut bad = sealed.clone();
            bad[i] ^= 1;
            assert_eq!(key.open(&bad).err(), Some(CoreError::Crypto), "byte {i}");
        }
        assert_eq!(
            key.open(&sealed[..SEAL_HEADER_LEN]).err(),
            Some(CoreError::Crypto)
        );
        assert_eq!(key.open(&[]).err(), Some(CoreError::Crypto));
    }

    #[test]
    fn secret_text_refuses_other_keys() {
        assert!(ModerationKey::from_secret_text("barking-bulletin-key:AAAA").is_err());
        assert!(ModerationKey::from_secret_text(&format!("{SECRET_PREFIX}AAAA")).is_err());
    }

    #[test]
    fn halves_are_not_the_secret_x25519_key() {
        let secret = [7u8; 32];
        let key = ModerationKey::from_secret(&secret);
        let raw = PublicKey::from(&StaticSecret::from(secret));
        assert_ne!(&key.public()[..32], raw.as_bytes());
    }
}
