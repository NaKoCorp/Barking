//! Admission tokens (anti-abuse spec §8.3–8.5): a day key signs blinded
//! messages, the client unblinds them into tokens, and each packet carries
//! a proof made with a fresh admission key.
//!
//! RSABSSA-SHA384-PSS-Deterministic (RFC 9474) over RSA-2048 with
//! e = 65537, and nothing else: the deterministic variant is safe here
//! because the signed message holds a random admission public key. The
//! message is `"barking/v0/admission" ‖ day (u32, big endian) ‖ admission
//! public key`; the proof's packet signature is Ed25519 over
//! `"barking/v0/admission-packet" ‖ content_hash`.

use blind_rsa_signatures::reexports::crypto_bigint::BoxedUint;
use blind_rsa_signatures::reexports::rsa::PublicKey as RsaPublicKey;
use blind_rsa_signatures::{
    BlindSignature, BlindingResult, DefaultRng, KeyPairSha384PSSDeterministic,
    PublicKeySha384PSSDeterministic, SecretKeySha384PSSDeterministic, Signature,
};
use chacha20::ChaCha20Rng;
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::{CryptoRng, SeedableRng};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Bytes of a day key's modulus, of a blinded message, of a token.
pub const TOKEN_BYTES: usize = 256;
/// HKDF info prefix of the day-key derivation (`DaySecret::derive`).
pub const DAY_KEY_INFO: &[u8] = b"barking-gate day key v1";
/// The only public exponent accepted.
pub const EXPONENT: u32 = 65_537;
/// Tokens in one batch (spec §8.3).
pub const BATCH: usize = 128;
/// Seconds in a day: a day is `unix_time / DAY_SECS` (UTC).
pub const DAY_SECS: u64 = 86_400;

const TOKEN_LABEL: &[u8] = b"barking/v0/admission";
const PACKET_LABEL: &[u8] = b"barking/v0/admission-packet";

/// The UTC day of `unix` seconds.
pub fn day_of(unix: u64) -> u32 {
    u32::try_from(unix / DAY_SECS).unwrap_or(u32::MAX)
}

/// Why a key, a token or a proof is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AdmissionError {
    #[error("not a 2048-bit modulus with exponent 65537")]
    BadKey,
    #[error("blinded message or signature of the wrong size or value")]
    BadInput,
    #[error("token does not verify")]
    BadToken,
    #[error("packet signature does not verify")]
    BadPacketSig,
    #[error("no key for this day")]
    WrongDay,
    #[error("internal RSA failure")]
    Internal,
}

/// The public half of a day key, as the bulletin carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayKey {
    pub day: u32,
    pk: PublicKeySha384PSSDeterministic,
}

impl DayKey {
    /// From the big-endian modulus of the bulletin: exactly 256 bytes, top
    /// bit set, exponent 65537.
    pub fn from_modulus(day: u32, n: &[u8]) -> Result<DayKey, AdmissionError> {
        if n.len() != TOKEN_BYTES || n[0] & 0x80 == 0 {
            return Err(AdmissionError::BadKey);
        }
        let bits = u32::try_from(TOKEN_BYTES * 8).map_err(|_| AdmissionError::BadKey)?;
        let n = BoxedUint::from_be_slice(n, bits).map_err(|_| AdmissionError::BadKey)?;
        let e = BoxedUint::from(EXPONENT);
        let inner = RsaPublicKey::new(n, e).map_err(|_| AdmissionError::BadKey)?;
        Ok(DayKey {
            day,
            pk: PublicKeySha384PSSDeterministic::new(inner),
        })
    }

    /// The big-endian modulus, 256 bytes.
    pub fn modulus(&self) -> Vec<u8> {
        let n = self.pk.components().n();
        let skip = n.len().saturating_sub(TOKEN_BYTES);
        n[skip..].to_vec()
    }

    /// Whether `token` is this day key's signature for `admit_key`.
    pub fn verify(&self, admit_key: &[u8; 32], token: &[u8; TOKEN_BYTES]) -> bool {
        self.pk
            .verify(
                &Signature(token.to_vec()),
                None,
                token_message(self.day, admit_key),
            )
            .is_ok()
    }
}

/// The private half of a day key, held by the gate.
#[derive(Clone)]
pub struct DaySecret {
    pub day: u32,
    sk: SecretKeySha384PSSDeterministic,
}

impl DaySecret {
    /// A fresh RSA-2048 key for `day`.
    pub fn generate(day: u32) -> Result<DaySecret, AdmissionError> {
        let kp = KeyPairSha384PSSDeterministic::generate(&mut DefaultRng, TOKEN_BYTES * 8)
            .map_err(|_| AdmissionError::Internal)?;
        Ok(DaySecret { day, sk: kp.sk })
    }

    /// The key of `day` computed from a 32-byte secret: HKDF-SHA256 (no
    /// salt, info `DAY_KEY_INFO ‖ day` big endian) seeds a ChaCha20 RNG that
    /// drives the RSA-2048 generation, so every gate copy holding the same
    /// secret gets the same key.
    ///
    /// The RNG seed and the ChaCha20 state (crate feature `zeroize`) are
    /// wiped after use. The HKDF pseudorandom key inside `Hkdf` is not: the
    /// crate does not zeroize it. Accepted, since whoever can read the gate's
    /// memory can read its seeds anyway.
    pub fn derive(day: u32, seed: &[u8; 32]) -> Result<DaySecret, AdmissionError> {
        let mut info = Vec::with_capacity(DAY_KEY_INFO.len() + 4);
        info.extend_from_slice(DAY_KEY_INFO);
        info.extend_from_slice(&day.to_be_bytes());
        let mut rng_seed = Zeroizing::new([0u8; 32]);
        hkdf::Hkdf::<sha2::Sha256>::new(None, seed)
            .expand(&info, rng_seed.as_mut())
            .map_err(|_| AdmissionError::Internal)?;
        // `from_seed` takes the seed by value: wipe ours as soon as the RNG
        // holds it, rather than at the end of the RSA generation. The copy
        // passed by value (on the stack or in registers, inside
        // `from_seed`) cannot be wiped from here; accepted for the same
        // reason as the HKDF key above.
        let mut rng = ChaCha20Rng::from_seed(*rng_seed);
        drop(rng_seed);
        let kp = KeyPairSha384PSSDeterministic::generate(&mut rng, TOKEN_BYTES * 8)
            .map_err(|_| AdmissionError::Internal)?;
        Ok(DaySecret { day, sk: kp.sk })
    }

    /// PKCS#8 DER, for the gate's key file.
    pub fn to_der(&self) -> Result<Zeroizing<Vec<u8>>, AdmissionError> {
        self.sk
            .to_der()
            .map(Zeroizing::new)
            .map_err(|_| AdmissionError::Internal)
    }

    /// Back from `to_der`; refuses any key but RSA-2048 with e = 65537.
    pub fn from_der(day: u32, der: &[u8]) -> Result<DaySecret, AdmissionError> {
        let sk =
            SecretKeySha384PSSDeterministic::from_der(der).map_err(|_| AdmissionError::BadKey)?;
        let s = DaySecret { day, sk };
        let public = s.public()?;
        DayKey::from_modulus(day, &public.modulus())?;
        Ok(s)
    }

    /// The public half.
    pub fn public(&self) -> Result<DayKey, AdmissionError> {
        Ok(DayKey {
            day: self.day,
            pk: self.sk.public_key().map_err(|_| AdmissionError::BadKey)?,
        })
    }

    /// Signs one blinded message. The crate checks the result against the
    /// public key before returning it (a CRT fault would leak the key).
    pub fn sign(&self, blinded: &[u8]) -> Result<[u8; TOKEN_BYTES], AdmissionError> {
        if blinded.len() != TOKEN_BYTES {
            return Err(AdmissionError::BadInput);
        }
        self.sign_any(blinded)?
            .try_into()
            .map_err(|_| AdmissionError::Internal)
    }

    /// `sign` for a key of any size the crate accepts (the RFC vectors use
    /// RSA-4096).
    fn sign_any(&self, blinded: &[u8]) -> Result<Vec<u8>, AdmissionError> {
        let sig = self
            .sk
            .blind_sign(blinded)
            .map_err(|_| AdmissionError::BadInput)?;
        Ok(sig.0)
    }
}

/// The message a token signs.
fn token_message(day: u32, admit_key: &[u8; 32]) -> Vec<u8> {
    let mut m = Vec::with_capacity(TOKEN_LABEL.len() + 4 + 32);
    m.extend_from_slice(TOKEN_LABEL);
    m.extend_from_slice(&day.to_be_bytes());
    m.extend_from_slice(admit_key);
    m
}

/// A token being issued: the admission key and the blinding secret, kept by
/// the client until the gate answers.
pub struct Pending {
    day: u32,
    admit: SigningKey,
    blinding: BlindingResult,
}

/// Draws an admission key and blinds its message for `key`: the pending
/// token, and the 256 bytes to send to the gate.
pub fn blind(
    key: &DayKey,
    rng: &mut impl CryptoRng,
) -> Result<(Pending, [u8; TOKEN_BYTES]), AdmissionError> {
    let mut seed = Zeroizing::new([0u8; 32]);
    rng.fill_bytes(&mut *seed);
    let admit = SigningKey::from_bytes(&seed);
    let msg = token_message(key.day, admit.verifying_key().as_bytes());
    let blinding = key
        .pk
        .blind(&mut DefaultRng, msg)
        .map_err(|_| AdmissionError::Internal)?;
    let blinded: [u8; TOKEN_BYTES] = blinding
        .blind_message
        .0
        .clone()
        .try_into()
        .map_err(|_| AdmissionError::Internal)?;
    Ok((
        Pending {
            day: key.day,
            admit,
            blinding,
        },
        blinded,
    ))
}

impl Pending {
    /// The token, from the gate's blind signature; verified before it is
    /// returned.
    pub fn finalize(self, key: &DayKey, blind_sig: &[u8]) -> Result<Token, AdmissionError> {
        if key.day != self.day {
            return Err(AdmissionError::WrongDay);
        }
        let msg = token_message(self.day, self.admit.verifying_key().as_bytes());
        let sig = key
            .pk
            .finalize(&BlindSignature(blind_sig.to_vec()), &self.blinding, msg)
            .map_err(|_| AdmissionError::BadToken)?;
        Ok(Token {
            day: self.day,
            admit: self.admit.to_bytes(),
            token: sig.0.try_into().map_err(|_| AdmissionError::Internal)?,
        })
    }
}

/// An unspent token: the admission secret key and its signature.
#[derive(Clone, Serialize, Deserialize)]
pub struct Token {
    pub day: u32,
    admit: [u8; 32],
    #[serde(with = "fixed_bytes")]
    token: [u8; TOKEN_BYTES],
}

impl Drop for Token {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.admit);
    }
}

impl Token {
    /// The proof for one packet, whose proof-of-work `content_hash` is
    /// given. A token proves one packet: never reuse it for another.
    pub fn prove(&self, content_hash: &[u8; 32]) -> AdmissionProof {
        let admit = SigningKey::from_bytes(&self.admit);
        AdmissionProof {
            day: self.day,
            admit_key: admit.verifying_key().to_bytes(),
            token: self.token,
            packet_sig: admit.sign(&packet_message(content_hash)).to_bytes(),
        }
    }
}

fn packet_message(content_hash: &[u8; 32]) -> Vec<u8> {
    let mut m = Vec::with_capacity(PACKET_LABEL.len() + 32);
    m.extend_from_slice(PACKET_LABEL);
    m.extend_from_slice(content_hash);
    m
}

/// What a deposit or a copy carries (spec §8.4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmissionProof {
    pub day: u32,
    pub admit_key: [u8; 32],
    #[serde(with = "fixed_bytes")]
    pub token: [u8; TOKEN_BYTES],
    #[serde(with = "fixed_bytes")]
    pub packet_sig: [u8; 64],
}

/// Checks `proof` for the packet of `content_hash` against `key`, the day
/// key of `proof.day`: token, then packet signature (spec §8.4; form,
/// proof of work and day are the caller's).
pub fn verify_proof(
    key: &DayKey,
    proof: &AdmissionProof,
    content_hash: &[u8; 32],
) -> Result<(), AdmissionError> {
    if key.day != proof.day {
        return Err(AdmissionError::WrongDay);
    }
    if !key.verify(&proof.admit_key, &proof.token) {
        return Err(AdmissionError::BadToken);
    }
    let vk = VerifyingKey::from_bytes(&proof.admit_key).map_err(|_| AdmissionError::BadToken)?;
    let sig = ed25519_dalek::Signature::from_bytes(&proof.packet_sig);
    vk.verify(&packet_message(content_hash), &sig)
        .map_err(|_| AdmissionError::BadPacketSig)
}

/// Context of the work over an issuance request (`Request::Issue`).
pub const ISSUE_POW_CONTEXT: &str = "barking/v0/issue";

/// What the work of `Request::Issue` covers: `SHA-256(ISSUE_POW_CONTEXT ||
/// sealed)`, bound to the gate (the first 16 bytes of its id in place of a
/// mailbox), so that a proof serves one request to one gate.
pub fn issue_pow_target(
    gate: &crate::node_id::NodeId,
    sealed: &[u8],
) -> ([u8; 32], barking_packet::MailboxId) {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(ISSUE_POW_CONTEXT.as_bytes());
    h.update(sealed);
    let mailbox = barking_packet::MailboxId(gate.0[..16].try_into().expect("16-byte prefix"));
    (h.finalize().into(), mailbox)
}

/// Most gates and day keys a bulletin's admission section may list.
pub const MAX_GATES: usize = 4;
/// Day keys a bulletin carries: the 8 past days (copies of packets whose
/// token is that old, spec §8.4) and the 14 ahead (§8.5), with today.
pub const MAX_DAY_KEYS: usize = 8 + 1 + 14;

/// Where a gate is reached and the key requests are sealed to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateRef {
    pub id: crate::node_id::NodeId,
    pub host: String,
    pub port: u16,
    pub seal: Box<[u8; crate::push::SEAL_PUBLIC_LEN]>,
}

/// The bulletin's `admission` section (spec §8.5), checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    /// The signed opening: nodes accept deposits without proof.
    pub open: bool,
    pub gates: Vec<GateRef>,
    /// Sorted by day, one per day.
    pub keys: Vec<DayKey>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SectionJson {
    open: bool,
    #[serde(default)]
    gates: Vec<GateJson>,
    #[serde(default)]
    keys: Vec<KeyJson>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GateJson {
    id: String,
    host: String,
    port: u16,
    seal: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyJson {
    day: u32,
    n: String,
}

impl Section {
    /// From a bulletin's `admission` value; `None` for a malformed one
    /// (an unknown field, a bad key, a gate that cannot be sealed to, more
    /// than the caps, days unsorted or repeated). A bulletin without the
    /// section (`null`) has no admission: `Section::default()`, closed with
    /// no key, which a node reads as open (§8.6, no key for today).
    pub fn parse(value: Option<&serde_json::Value>) -> Option<Section> {
        let Some(v) = value.filter(|v| !v.is_null()) else {
            return Some(Section::default());
        };
        let j: SectionJson = serde_json::from_value(v.clone()).ok()?;
        if j.gates.len() > MAX_GATES || j.keys.len() > MAX_DAY_KEYS {
            return None;
        }
        let b64 = data_encoding::BASE64URL_NOPAD;
        let gates = j
            .gates
            .into_iter()
            .map(|g| {
                let id: crate::node_id::NodeId = g.id.parse().ok()?;
                let seal: Box<[u8; crate::push::SEAL_PUBLIC_LEN]> =
                    b64.decode(g.seal.as_bytes()).ok()?.try_into().ok()?;
                let r = crate::push::RelayRef {
                    host: g.host.clone(),
                    port: g.port,
                    id,
                };
                (r.well_formed() && crate::push::relay_public_ok(&seal)).then_some(GateRef {
                    id,
                    host: g.host,
                    port: g.port,
                    seal,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let keys = j
            .keys
            .into_iter()
            .map(|k| DayKey::from_modulus(k.day, &b64.decode(k.n.as_bytes()).ok()?).ok())
            .collect::<Option<Vec<_>>>()?;
        if keys.windows(2).any(|w| w[0].day >= w[1].day) {
            return None;
        }
        Some(Section {
            open: j.open,
            gates,
            keys,
        })
    }

    /// The key of `day`, if listed.
    pub fn key(&self, day: u32) -> Option<&DayKey> {
        self.keys
            .binary_search_by(|k| k.day.cmp(&day))
            .ok()
            .map(|i| &self.keys[i])
    }

    /// The gate of `id`, if listed.
    pub fn gate(&self, id: &crate::node_id::NodeId) -> Option<&GateRef> {
        self.gates.iter().find(|g| &g.id == id)
    }

    /// The section as the site writes it (JSON value).
    pub fn to_json(&self) -> serde_json::Value {
        let b64 = data_encoding::BASE64URL_NOPAD;
        serde_json::json!({
            "open": self.open,
            "gates": self.gates.iter().map(|g| serde_json::json!({
                "id": g.id.to_string(), "host": g.host, "port": g.port,
                "seal": b64.encode(&g.seal[..]),
            })).collect::<Vec<_>>(),
            "keys": self.keys.iter().map(|k| serde_json::json!({
                "day": k.day, "n": b64.encode(&k.modulus()),
            })).collect::<Vec<_>>(),
        })
    }
}

/// Serde for byte arrays of any length, as a tuple: postcard writes them
/// raw, with no length.
pub(crate) mod fixed_bytes {
    use serde::de::{Error, SeqAccess, Visitor};
    use serde::ser::SerializeTuple;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer, const N: usize>(
        bytes: &[u8; N],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let mut t = s.serialize_tuple(N)?;
        for b in bytes {
            t.serialize_element(b)?;
        }
        t.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        d: D,
    ) -> Result<[u8; N], D::Error> {
        struct V<const N: usize>;
        impl<'de, const N: usize> Visitor<'de> for V<N> {
            type Value = [u8; N];

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "{N} bytes")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<[u8; N], A::Error> {
                let mut out = [0u8; N];
                for (i, slot) in out.iter_mut().enumerate() {
                    *slot = seq
                        .next_element()?
                        .ok_or_else(|| A::Error::invalid_length(i, &self))?;
                }
                Ok(out)
            }
        }
        d.deserialize_tuple(N, V::<N>)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blind_rsa_signatures::reexports::rsa::PrivateKey as RsaPrivateKey;
    use blind_rsa_signatures::{BlindMessage, Secret};
    use rand::SeedableRng;

    const PINNED_MODULUS_SHA256: &str =
        "826b34fc13945894658d5af3bf64eda4b43699adef0d6b74aa7f8c4c4f18ae12";

    #[test]
    fn derive_is_deterministic() {
        let a = DaySecret::derive(20_800, &[0x42; 32]).unwrap();
        let b = DaySecret::derive(20_800, &[0x42; 32]).unwrap();
        assert_eq!(a.public().unwrap().modulus(), b.public().unwrap().modulus());
    }

    #[test]
    fn derive_differs_by_day_and_by_seed() {
        let m = |d, s: u8| {
            DaySecret::derive(d, &[s; 32])
                .unwrap()
                .public()
                .unwrap()
                .modulus()
        };
        assert_ne!(m(20_800, 0x42), m(20_801, 0x42));
        assert_ne!(m(20_800, 0x42), m(20_800, 0x43));
    }

    /// Pinned: every gate copy must compute the same day keys. If this fails
    /// after a dependency update, the derivation changed: copies on two
    /// versions would serve different keys and the nodes would refuse the
    /// tokens of one of them. Do not update the value; pin the dependency.
    #[test]
    fn derive_matches_the_pinned_vector() {
        use sha2::Digest;
        let s = DaySecret::derive(20_800, &[0x42; 32]).unwrap();
        let digest = sha2::Sha256::digest(s.public().unwrap().modulus());
        assert_eq!(
            data_encoding::HEXLOWER.encode(&digest),
            PINNED_MODULUS_SHA256
        );
    }

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        data_encoding::HEXLOWER.decode(s.as_bytes()).unwrap()
    }

    // RFC 9474, appendix A.3 (RSABSSA-SHA384-PSS-Deterministic).
    const P: &str = "
    e1f4d7a34802e27c7392a3cea32a262a34dc3691bd87f3f310dc756734889305
    59c120fd0410194fb8a0da55bd0b81227e843fdca6692ae80e5a5d414116d4803fca
    7d8c30eaaae57e44a1816ebb5c5b0606c536246c7f11985d731684150b63c9a3ad9e
    41b04c0b5b27cb188a692c84696b742a80d3cd00ab891f2457443dadfeba6d6daf10
    8602be26d7071803c67105a5426838e6889d77e8474b29244cefaf418e381b312048
    b457d73419213063c60ee7b0d81820165864fef93523c9635c22210956e53a8d9632
    2493ffc58d845368e2416e078e5bcb5d2fd68ae6acfa54f9627c42e84a9d3f277401
    7e32ebca06308a12ecc290c7cd1156dcccfb2311";
    const Q: &str = "
    c601a9caea66dc3835827b539db9df6f6f5ae77244692780cd334a006ab353c8
    06426b60718c05245650821d39445d3ab591ed10a7339f15d83fe13f6a3dfb20b945
    2c6a9b42eaa62a68c970df3cadb2139f804ad8223d56108dfde30ba7d367e9b0a7a8
    0c4fdba2fd9dde6661fc73fc2947569d2029f2870fc02d8325acf28c9afa19ecf962
    daa7916e21afad09eb62fe9f1cf91b77dc879b7974b490d3ebd2e95426057f35d0a3
    c9f45f79ac727ab81a519a8b9285932d9b2e5ccd347e59f3f32ad9ca359115e7da00
    8ab7406707bd0e8e185a5ed8758b5ba266e8828f8d863ae133846304a2936ad7bc7c
    9803879d2fc4a28e69291d73dbd799f8bc238385";
    const N: &str = "
    aec4d69addc70b990ea66a5e70603b6fee27aafebd08f2d94cbe1250c556e047
    a928d635c3f45ee9b66d1bc628a03bac9b7c3f416fe20dabea8f3d7b4bbf7f963be3
    35d2328d67e6c13ee4a8f955e05a3283720d3e1f139c38e43e0338ad058a9495c533
    77fc35be64d208f89b4aa721bf7f7d3fef837be2a80e0f8adf0bcd1eec5bb040443a
    2b2792fdca522a7472aed74f31a1ebe1eebc1f408660a0543dfe2a850f106a617ec6
    685573702eaaa21a5640a5dcaf9b74e397fa3af18a2f1b7c03ba91a6336158de420d
    63188ee143866ee415735d155b7c2d854d795b7bc236cffd71542df34234221a0413
    e142d8c61355cc44d45bda94204974557ac2704cd8b593f035a5724b1adf442e78c5
    42cd4414fce6f1298182fb6d8e53cef1adfd2e90e1e4deec52999bdc6c29144e8d52
    a125232c8c6d75c706ea3cc06841c7bda33568c63a6c03817f722b50fcf898237d78
    8a4400869e44d90a3020923dc646388abcc914315215fcd1bae11b1c751fd52443aa
    c8f601087d8d42737c18a3fa11ecd4131ecae017ae0a14acfc4ef85b83c19fed33cf
    d1cd629da2c4c09e222b398e18d822f77bb378dea3cb360b605e5aa58b20edc29d00
    0a66bd177c682a17e7eb12a63ef7c2e4183e0d898f3d6bf567ba8ae84f84f1d23bf8
    b8e261c3729e2fa6d07b832e07cddd1d14f55325c6f924267957121902dc19b3b329
    48bdead5";
    const D: &str = "
    0d43242aefe1fb2c13fbc66e20b678c4336d20b1808c558b6e62ad16a2870771
    80b177e1f01b12f9c6cd6c52630257ccef26a45135a990928773f3bd2fc01a313f1d
    ac97a51cec71cb1fd7efc7adffdeb05f1fb04812c924ed7f4a8269925dad88bd7dcf
    bc4ef01020ebfc60cb3e04c54f981fdbd273e69a8a58b8ceb7c2d83fbcbd6f784d05
    2201b88a9848186f2a45c0d2826870733e6fd9aa46983e0a6e82e35ca20a439c5ee7
    b502a9062e1066493bdadf8b49eb30d9558ed85abc7afb29b3c9bc644199654a4676
    681af4babcea4e6f71fe4565c9c1b85d9985b84ec1abf1a820a9bbebee0df1398aae
    2c85ab580a9f13e7743afd3108eb32100b870648fa6bc17e8abac4d3c99246b1f0ea
    9f7f93a5dd5458c56d9f3f81ff2216b3c3680a13591673c43194d8e6fc93fc1e37ce
    2986bd628ac48088bc723d8fbe293861ca7a9f4a73e9fa63b1b6d0074f5dea2a624c
    5249ff3ad811b6255b299d6bc5451ba7477f19c5a0db690c3e6476398b1483d10314
    afd38bbaf6e2fbdbcd62c3ca9797a420ca6034ec0a83360a3ee2adf4b9d4ba29731d
    131b099a38d6a23cc463db754603211260e99d19affc902c915d7854554aabf608e3
    ac52c19b8aa26ae042249b17b2d29669b5c859103ee53ef9bdc73ba3c6b537d5c34b
    6d8f034671d7f3a8a6966cc4543df223565343154140fd7391c7e7be03e241f4ecfe
    b877a051";
    const MSG: &str = "
    8f3dc6fb8c4a02f4d6352edf0907822c1210a9b32f9bdda4c45a698c80023a
    a6b59f8cfec5fdbb36331372ebefedae7d";
    const INV: &str = "
    80682c48982407b489d53d1261b19ec8627d02b8cda5336750b8cee332ae26
    0de57b02d72609c1e0e9f28e2040fc65b6f02d56dbd6aa9af8fde656f70495dfb723
    ba01173d4707a12fddac628ca29f3e32340bd8f7ddb557cf819f6b01e445ad96f874
    ba235584ee71f6581f62d4f43bf03f910f6510deb85e8ef06c7f09d9794a008be7ff
    2529f0ebb69decef646387dc767b74939265fec0223aa6d84d2a8a1cc912d5ca25b4
    e144ab8f6ba054b54910176d5737a2cff011da431bd5f2a0d2d66b9e70b39f4b050e
    45c0d9c16f02deda9ddf2d00f3e4b01037d7029cd49c2d46a8e1fc2c0c17520af1f4
    b5e25ba396afc4cd60c494a4c426448b35b49635b337cfb08e7c22a39b256dd032c0
    0adddafb51a627f99a0e1704170ac1f1912e49d9db10ec04c19c58f420212973e0cb
    329524223a6aa56c7937c5dffdb5d966b6cd4cbc26f3201dd25c80960a1a111b3294
    7bb78973d269fac7f5186530930ed19f68507540eed9e1bab8b00f00d8ca09b3f099
    aae46180e04e3584bd7ca054df18a1504b89d1d1675d0966c4ae1407be325cdf623c
    f13ff13e4a28b594d59e3eadbadf6136eee7a59d6a444c9eb4e2198e8a974f27a39e
    b63af2c9af3870488b8adaad444674f512133ad80b9220e09158521614f1faadfe85
    05ef57b7df6813048603f0dd04f4280177a11380fbfc861dbcbd7418d62155248dad
    5fdec0991f";
    const BLINDED: &str = "
    10c166c6a711e81c46f45b18e5873cc4f494f003180dd7f115585d
    871a28930259654fe28a54dab319cc5011204c8373b50a57b0fdc7a678bd74c52325
    9dfe4fd5ea9f52f170e19dfa332930ad1609fc8a00902d725cfe50685c95e5b2968c
    9a2828a21207fcf393d15f849769e2af34ac4259d91dfd98c3a707c509e1af55647e
    faa31290ddf48e0133b798562af5eabd327270ac2fb6c594734ce339a14ea4fe1b9a
    2f81c0bc230ca523bda17ff42a377266bc2778a274c0ae5ec5a8cbbe364fcf0d2403
    f7ee178d77ff28b67a20c7ceec009182dbcaa9bc99b51ebbf13b7d542be337172c64
    74f2cd3561219fe0dfa3fb207cff89632091ab841cf38d8aa88af6891539f263adb8
    eac6402c41b6ebd72984e43666e537f5f5fe27b2b5aa114957e9a580730308a5f5a9
    c63a1eb599f093ab401d0c6003a451931b6d124180305705845060ebba6b0036154f
    cef3e5e9f9e4b87e8f084542fd1dd67e7782a5585150181c01eb6d90cb9588383738
    4a5b91dbb606f266059ecc51b5acbaa280e45cfd2eec8cc1cdb1b7211c8e14805ba6
    83f9b78824b2eb005bc8a7d7179a36c152cb87c8219e5569bba911bb32a1b923ca83
    de0e03fb10fba75d85c55907dda5a2606bf918b056c3808ba496a4d95532212040a5
    f44f37e1097f26dc27b98a51837daa78f23e532156296b64352669c94a8a855acf30
    533d8e0594ace7c442";
    const BLIND_SIG: &str = "
    364f6a40dbfbc3bbb257943337eeff791a0f290898a6791283bba581
    d9eac90a6376a837241f5f73a78a5c6746e1306ba3adab6067c32ff69115734ce014
    d354e2f259d4cbfb890244fd451a497fe6ecf9aa90d19a2d441162f7eaa7ce3fc4e8
    9fd4e76b7ae585be2a2c0fd6fb246b8ac8d58bcb585634e30c9168a434786fe5e0b7
    4bfe8187b47ac091aa571ffea0a864cb906d0e28c77a00e8cd8f6aba4317a8cc7bf3
    2ce566bd1ef80c64de041728abe087bee6cadd0b7062bde5ceef308a23bd1ccc154f
    d0c3a26110df6193464fc0d24ee189aea8979d722170ba945fdcce9b1b4b63349980
    f3a92dc2e5418c54d38a862916926b3f9ca270a8cf40dfb9772bfbdd9a3e0e089236
    9c18249211ba857f35963d0e05d8da98f1aa0c6bba58f47487b8f663e395091275f8
    2941830b050b260e4767ce2fa903e75ff8970c98bfb3a08d6db91ab1746c86420ee2
    e909bf681cac173697135983c3594b2def673736220452fde4ddec867d40ff42dd3d
    a36c84e3e52508b891a00f50b4f62d112edb3b6b6cc3dbd546ba10f36b03f06c0d82
    aeec3b25e127af545fac28e1613a0517a6095ad18a98ab79f68801e05c175e15bae2
    1f821e80c80ab4fdec6fb34ca315e194502b8f3dcf7892b511aee45060e3994cd15e
    003861bc7220a2babd7b40eda03382548a34a7110f9b1779bf3ef6011361611e6bc5
    c0dc851e1509de1a";
    const SIG: &str = "
    6fef8bf9bc182cd8cf7ce45c7dcf0e6f3e518ae48f06f3c670c649ac737a8b
    8119a34d51641785be151a697ed7825fdfece82865123445eab03eb4bb91cecf4d69
    51738495f8481151b62de869658573df4e50a95c17c31b52e154ae26a04067d5ecdc
    1592c287550bb982a5bb9c30fd53a768cee6baabb3d483e9f1e2da954c7f4cf492fe
    3944d2fe456c1ecaf0840369e33fb4010e6b44bb1d721840513524d8e9a3519f40d1
    b81ae34fb7a31ee6b7ed641cb16c2ac999004c2191de0201457523f5a4700dd64926
    7d9286f5c1d193f1454c9f868a57816bf5ff76c838a2eeb616a3fc9976f65d4371de
    ecfbab29362caebdff69c635fe5a2113da4d4d8c24f0b16a0584fa05e80e607c5d9a
    2f765f1f069f8d4da21f27c2a3b5c984b4ab24899bef46c6d9323df4862fe51ce300
    fca40fb539c3bb7fe2dcc9409e425f2d3b95e70e9c49c5feb6ecc9d43442c33d5000
    3ee936845892fb8be475647da9a080f5bc7f8a716590b3745c2209fe05b17992830c
    e15f32c7b22cde755c8a2fe50bd814a0434130b807dc1b7218d4e85342d70695a5d7
    f29306f25623ad1e8aa08ef71b54b8ee447b5f64e73d09bdd6c3b7ca224058d7c67c
    c7551e9241688ada12d859cb7646fbd3ed8b34312f3b49d69802f0eaa11bc4211c2f
    7a29cd5c01ed01a39001c5856fab36228f5ee2f2e1110811872fe7c865c42ed59029
    c706195d52";

    fn big(h: &str) -> BoxedUint {
        let b = hex(h);
        BoxedUint::from_be_slice(&b, u32::try_from(b.len() * 8).unwrap()).unwrap()
    }

    fn rfc_secret() -> DaySecret {
        let sk = RsaPrivateKey::from_components(
            big(N),
            BoxedUint::from(EXPONENT),
            big(D),
            vec![big(P), big(Q)],
        )
        .unwrap();
        DaySecret {
            day: 0,
            sk: SecretKeySha384PSSDeterministic::new(sk),
        }
    }

    #[test]
    fn rfc_9474_vector_a3_through_the_wrapper() {
        // The vector's key is RSA-4096, which `DayKey::from_modulus`
        // refuses: it goes through the same code on the inner path.
        let secret = rfc_secret();
        let key = secret.public().unwrap();
        assert_eq!(
            DayKey::from_modulus(0, &hex(N)),
            Err(AdmissionError::BadKey)
        );
        // The gate's blind signature.
        assert_eq!(secret.sign_any(&hex(BLINDED)).unwrap(), hex(BLIND_SIG));
        // Unblinding with the vector's inverse gives the vector's signature,
        // which verifies.
        let blinding = BlindingResult {
            blind_message: BlindMessage(hex(BLINDED)),
            secret: Secret(hex(INV)),
            msg_randomizer: None,
        };
        let sig = key
            .pk
            .finalize(&BlindSignature(hex(BLIND_SIG)), &blinding, hex(MSG))
            .unwrap();
        assert_eq!(sig.0, hex(SIG));
        assert!(key.pk.verify(&sig, None, hex(MSG)).is_ok());
    }

    fn issue(secret: &DaySecret, rng: &mut impl CryptoRng) -> Token {
        let key = secret.public().unwrap();
        let (pending, blinded) = blind(&key, rng).unwrap();
        let blind_sig = secret.sign(&blinded).unwrap();
        pending.finalize(&key, &blind_sig).unwrap()
    }

    #[test]
    fn round_trip_and_a_token_of_another_day_refused() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let today = DaySecret::generate(20_800).unwrap();
        let tomorrow = DaySecret::generate(20_801).unwrap();
        let token = issue(&today, &mut rng);
        let hash = [5u8; 32];
        let proof = token.prove(&hash);
        assert_eq!(
            verify_proof(&today.public().unwrap(), &proof, &hash),
            Ok(())
        );
        // Under another day's key: wrong day; with the day field forged,
        // the token fails.
        assert_eq!(
            verify_proof(&tomorrow.public().unwrap(), &proof, &hash),
            Err(AdmissionError::WrongDay)
        );
        let forged = AdmissionProof {
            day: 20_801,
            ..proof.clone()
        };
        assert_eq!(
            verify_proof(&tomorrow.public().unwrap(), &forged, &hash),
            Err(AdmissionError::BadToken)
        );
        // Another packet.
        assert_eq!(
            verify_proof(&today.public().unwrap(), &proof, &[6u8; 32]),
            Err(AdmissionError::BadPacketSig)
        );
        // A token one bit off.
        let mut bad = proof.clone();
        bad.token[100] ^= 1;
        assert_eq!(
            verify_proof(&today.public().unwrap(), &bad, &hash),
            Err(AdmissionError::BadToken)
        );
        // A blind signature from another day's key does not finalize. The
        // two moduli are random: a message blinded under today's key can
        // also be too large for tomorrow's, which then refuses to sign.
        let (pending, blinded) = blind(&today.public().unwrap(), &mut rng).unwrap();
        match tomorrow.sign(&blinded) {
            Ok(wrong) => assert!(pending.finalize(&today.public().unwrap(), &wrong).is_err()),
            Err(e) => assert_eq!(e, AdmissionError::BadInput),
        }
    }

    #[test]
    fn keys_round_trip_and_odd_keys_are_refused() {
        let secret = DaySecret::generate(3).unwrap();
        let back = DaySecret::from_der(3, &secret.to_der().unwrap()).unwrap();
        assert_eq!(back.public().unwrap(), secret.public().unwrap());
        let n = secret.public().unwrap().modulus();
        assert_eq!(n.len(), TOKEN_BYTES);
        assert_eq!(
            DayKey::from_modulus(3, &n[1..]),
            Err(AdmissionError::BadKey)
        );
        let mut low = n.clone();
        low[0] = 0x01;
        assert_eq!(DayKey::from_modulus(3, &low), Err(AdmissionError::BadKey));
        assert_eq!(secret.sign(&[1u8; 10]), Err(AdmissionError::BadInput));
    }

    #[test]
    fn a_token_and_its_proof_survive_postcard() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(9);
        let secret = DaySecret::generate(1).unwrap();
        let token = issue(&secret, &mut rng);
        let bytes = postcard::to_allocvec(&token).unwrap();
        let back: Token = postcard::from_bytes(&bytes).unwrap();
        let proof = back.prove(&[1; 32]);
        let wire = postcard::to_allocvec(&proof).unwrap();
        // Day 1 is one varint byte; the arrays are raw.
        assert_eq!(wire.len(), 1 + 32 + 256 + 64);
        assert_eq!(
            postcard::from_bytes::<AdmissionProof>(&wire).unwrap(),
            proof
        );
        assert_eq!(
            verify_proof(&secret.public().unwrap(), &proof, &[1; 32]),
            Ok(())
        );
    }

    #[test]
    fn a_section_parses_round_trips_and_refuses_odd_ones() {
        assert_eq!(Section::parse(None), Some(Section::default()));
        assert_eq!(
            Section::parse(Some(&serde_json::Value::Null)),
            Some(Section::default())
        );
        let k1 = DaySecret::generate(10).unwrap().public().unwrap();
        let k2 = DaySecret::generate(11).unwrap().public().unwrap();
        let seal = crate::push::SealKey::from_secret(&[4; 32]);
        let gate = GateRef {
            id: crate::node_id::NodeId([9; 32]),
            host: "gate.example.org".into(),
            port: 7700,
            seal: Box::new(*seal.public()),
        };
        let s = Section {
            open: true,
            gates: vec![gate.clone()],
            keys: vec![k1.clone(), k2.clone()],
        };
        let back = Section::parse(Some(&s.to_json())).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.key(11), Some(&k2));
        assert_eq!(back.key(12), None);
        assert_eq!(back.gate(&gate.id), Some(&gate));
        // Days out of order, a stray field, a short modulus.
        let swapped = Section {
            keys: vec![k2, k1],
            ..s.clone()
        };
        assert_eq!(Section::parse(Some(&swapped.to_json())), None);
        let mut extra = s.to_json();
        extra["more"] = serde_json::json!(1);
        assert_eq!(Section::parse(Some(&extra)), None);
        let mut short = s.to_json();
        short["keys"][0]["n"] = serde_json::json!("AAAA");
        assert_eq!(Section::parse(Some(&short)), None);
    }

    #[test]
    fn day_of_is_utc_days() {
        assert_eq!(day_of(1_797_120_000), 20_800);
        assert_eq!(day_of(1_797_120_000 + DAY_SECS - 1), 20_800);
        assert_eq!(day_of(1_797_120_000 + DAY_SECS), 20_801);
    }
}
