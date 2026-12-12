//! Sealed wake tokens and push subscription types.
//!
//! A client seals its APNs token to a relay's hybrid key (X25519 +
//! ML-KEM-768): the node that stores the subscription never sees the token,
//! only the relay can open it. Sealed layout (frozen, version 3):
//! `[3] [key_id] [ephemeral X25519 public key, 32] [ML-KEM ciphertext, 1088]
//! [ChaCha20-Poly1305(postcard(WakeToken)), zero nonce]`. The AEAD key is
//! HKDF-SHA256(empty salt, IKM = ss_mlkem || ss_x25519,
//! info = `SEAL_CONTEXT || ephemeral || kem_ct || relay_x25519_pub ||
//! SHA-256(relay_mlkem_ek)`). The key is unique per seal (fresh ephemeral and
//! encapsulation), hence the zero nonce.

use std::net::{IpAddr, SocketAddr};

use barking_hybrid::{
    DecapsulationKey, Encapsulated, MLKEM_CT_LEN, PUBLIC_LEN, decapsulate, derive_kem_seed,
    derive_x25519, encapsulate, encapsulate_derived, kem_from_seed,
};
use barking_packet::MailboxId;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use ed25519_dalek::{Signature, VerifyingKey};
use hkdf::Hkdf;
use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::node_id::NodeId;
use crate::record::routable;

/// Maximum size of a sealed token: a token sealed with a `MAX_APNS_TOKEN`
/// device token and the largest varints takes 1291 bytes (header 1122,
/// token 153, tag 16), rounded up to a multiple of 64.
pub const MAX_SEALED: usize = 1344;
/// Maximum size of an APNs device token. Apple documents tokens as variable
/// length: devices give 32 bytes, the iOS 26 simulator 80.
pub const MAX_APNS_TOKEN: usize = 128;
/// Version byte of a sealed token.
pub const SEAL_VERSION: u8 = 3;
/// HKDF context of the sealing key.
pub const SEAL_CONTEXT: &str = "barking/v3/push-seal";
/// HKDF label deriving the relay's X25519 secret from its key file secret.
pub const SEAL_X25519_LABEL: &str = "barking/v3/push-seal/x25519";
/// HKDF label deriving the relay's ML-KEM-768 seed from its key file secret.
pub const SEAL_MLKEM_LABEL: &str = "barking/v3/push-seal/mlkem";
/// Relay public key: `x25519_pub (32) || mlkem_ek (1184)`.
pub const SEAL_PUBLIC_LEN: usize = PUBLIC_LEN;
/// BLAKE3 context of the subscription proof of work.
pub const SUBSCRIBE_POW_CONTEXT: &str = "barking/v0/subscribe";
/// BLAKE3 context of the owner signature over a subscription.
pub use barking_packet::OWNER_CONTEXT;
/// Maximum length of a relay host name.
pub const MAX_RELAY_HOST: usize = 253;

const HEADER_LEN: usize = 2 + 32 + MLKEM_CT_LEN;

/// Where a relay is reached, and which node identity it must present.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RelayRef {
    pub host: String,
    pub port: u16,
    pub id: NodeId,
}

impl RelayRef {
    /// Syntax check: non-zero port; an IP literal (bare or bracketed IPv6) must
    /// be routable; otherwise a DNS name of 1 to 253 ASCII letters, digits, `.`
    /// and `-` with no empty label.
    pub fn well_formed(&self) -> bool {
        if self.port == 0 || self.host.is_empty() || self.host.len() > MAX_RELAY_HOST {
            return false;
        }
        let bare = self
            .host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(&self.host);
        if let Ok(ip) = bare.parse::<IpAddr>() {
            return routable(&SocketAddr::new(ip, self.port));
        }
        self.host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            && self.host.split('.').all(|label| !label.is_empty())
    }
}

/// APNs environment the device token belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ApnsEnv {
    Sandbox,
    Production,
}

/// Why a device is woken. Travels sealed: neither the node nor the relay
/// operator learns it from the subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WakeReason {
    /// A message is waiting for the device.
    Message = 0,
    /// A delivery receipt (or a failure) concerns a message the device sent.
    Receipt = 1,
}

/// What a subscription wakes its mailbox for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SubKind {
    /// Wake when a message is deposited in the mailbox.
    Messages = 0,
    /// Wake when an acknowledgement arrives or a packet expires unacked.
    Acks = 1,
}

/// What a relay needs to wake one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeToken {
    pub apns_token: Vec<u8>,
    pub env: ApnsEnv,
    /// Collapse label sent as the APNs collapse identifier.
    pub collapse: [u8; 16],
    pub expires_day: u32,
    pub reason: WakeReason,
}

/// A relay's sealing key, derived one-way from the 32-byte secret of its key
/// file. Neither half is the X25519 key of that secret.
#[derive(Clone)]
pub struct SealKey {
    x25519: StaticSecret,
    mlkem: DecapsulationKey,
    public: Box<[u8; SEAL_PUBLIC_LEN]>,
    mlkem_ek_hash: [u8; 32],
}

impl SealKey {
    pub fn from_secret(secret: &[u8; 32]) -> SealKey {
        let x25519 = derive_x25519(secret, SEAL_X25519_LABEL.as_bytes());
        let (mlkem, ek) = kem_from_seed(&derive_kem_seed(secret, SEAL_MLKEM_LABEL.as_bytes()));
        let mut public = Box::new([0u8; SEAL_PUBLIC_LEN]);
        public[..32].copy_from_slice(PublicKey::from(&x25519).as_bytes());
        public[32..].copy_from_slice(&ek);
        SealKey {
            x25519,
            mlkem,
            mlkem_ek_hash: Sha256::digest(&ek).into(),
            public,
        }
    }

    /// The key clients seal to: `x25519_pub || mlkem_ek`.
    pub fn public(&self) -> &[u8; SEAL_PUBLIC_LEN] {
        &self.public
    }
}

fn aead(
    ikm: &[u8; 64],
    ephemeral: &[u8; 32],
    kem_ct: &[u8],
    relay_x25519: &[u8],
    relay_mlkem_ek_hash: &[u8; 32],
) -> ChaCha20Poly1305 {
    let mut info = Vec::with_capacity(SEAL_CONTEXT.len() + 32 + kem_ct.len() + 64);
    info.extend_from_slice(SEAL_CONTEXT.as_bytes());
    info.extend_from_slice(ephemeral);
    info.extend_from_slice(kem_ct);
    info.extend_from_slice(relay_x25519);
    info.extend_from_slice(relay_mlkem_ek_hash);
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, ikm)
        .expand(&info, key.as_mut())
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    // Borrowed, not copied: the key stays only in the zeroized buffer.
    ChaCha20Poly1305::new(<&Key>::try_from(key.as_slice()).expect("32-byte key"))
}

/// True if clients can seal to `relay_public`: its ML-KEM encapsulation key
/// decodes and its X25519 key is not of low order. `seal` panics otherwise.
pub fn relay_public_ok(relay_public: &[u8; SEAL_PUBLIC_LEN]) -> bool {
    let (x, ek) = split_public(relay_public);
    encapsulate_derived(x, ek, &[1; 32], &[1; 32]).is_ok()
}

fn split_public(relay_public: &[u8; SEAL_PUBLIC_LEN]) -> (&[u8; 32], &[u8]) {
    let (x, ek) = relay_public.split_at(32);
    (x.try_into().expect("32-byte prefix"), ek)
}

/// Seals `token` to `relay_public` with a fresh ephemeral key and
/// encapsulation.
///
/// Panics if the APNs token exceeds `MAX_APNS_TOKEN`, or if `relay_public`
/// fails `relay_public_ok`: caller bugs (check the key when it is configured).
pub fn seal(
    relay_public: &[u8; SEAL_PUBLIC_LEN],
    key_id: u8,
    token: &WakeToken,
    rng: &mut impl CryptoRng,
) -> Vec<u8> {
    check_token(token);
    let (x, ek) = split_public(relay_public);
    let enc = encapsulate(x, ek, rng).expect("relay public key fails relay_public_ok");
    seal_encapsulated(relay_public, key_id, token, &enc)
}

/// Deterministic `seal` (test vectors).
#[cfg(test)]
fn seal_derived(
    relay_public: &[u8; SEAL_PUBLIC_LEN],
    key_id: u8,
    token: &WakeToken,
    eph_secret: &[u8; 32],
    m: &[u8; 32],
) -> Vec<u8> {
    check_token(token);
    let (x, ek) = split_public(relay_public);
    let enc = encapsulate_derived(x, ek, eph_secret, m).expect("valid relay public key");
    seal_encapsulated(relay_public, key_id, token, &enc)
}

fn check_token(token: &WakeToken) {
    assert!(
        token.apns_token.len() <= MAX_APNS_TOKEN,
        "APNs token longer than {MAX_APNS_TOKEN} bytes"
    );
}

fn seal_encapsulated(
    relay_public: &[u8; SEAL_PUBLIC_LEN],
    key_id: u8,
    token: &WakeToken,
    enc: &Encapsulated,
) -> Vec<u8> {
    let (x, ek) = split_public(relay_public);
    let ek_hash: [u8; 32] = Sha256::digest(ek).into();
    let plain = Zeroizing::new(postcard::to_allocvec(token).expect("a wake token always encodes"));
    let cipher = aead(&enc.ikm, &enc.eph, &enc.kem_ct, x, &ek_hash)
        .encrypt(&Nonce::default(), plain.as_slice())
        .expect("encrypting in memory cannot fail");
    let mut out = Vec::with_capacity(HEADER_LEN + cipher.len());
    out.push(SEAL_VERSION);
    out.push(key_id);
    out.extend_from_slice(&enc.eph);
    out.extend_from_slice(&enc.kem_ct);
    out.extend_from_slice(&cipher);
    out
}

/// Opens a sealed token with the relay key published under its `key_id`.
/// `None` for an unknown version or key, an oversized or truncated blob, a
/// low-order ephemeral key, a failed authentication or an APNs token that is
/// too long.
pub fn open(keys: &[(u8, SealKey)], sealed: &[u8]) -> Option<WakeToken> {
    if sealed.len() > MAX_SEALED || sealed.len() <= HEADER_LEN || sealed[0] != SEAL_VERSION {
        return None;
    }
    let (_, key) = keys.iter().find(|(id, _)| *id == sealed[1])?;
    let ephemeral: [u8; 32] = sealed[2..34].try_into().ok()?;
    let kem_ct = &sealed[34..HEADER_LEN];
    let x_dh = Zeroizing::new(
        key.x25519
            .diffie_hellman(&PublicKey::from(ephemeral))
            .to_bytes(),
    );
    let ikm = decapsulate(&x_dh, &key.mlkem, kem_ct).ok()?;
    let plain = Zeroizing::new(
        aead(
            &ikm,
            &ephemeral,
            kem_ct,
            &key.public[..32],
            &key.mlkem_ek_hash,
        )
        .decrypt(&Nonce::default(), &sealed[HEADER_LEN..])
        .ok()?,
    );
    let token: WakeToken = postcard::from_bytes(&plain).ok()?;
    (token.apns_token.len() <= MAX_APNS_TOKEN).then_some(token)
}

/// A wake subscription stored by a node on behalf of a mailbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    pub mailbox: MailboxId,
    pub relay: RelayRef,
    pub sealed: Vec<u8>,
    pub cancel_hash: [u8; 32],
    pub expires_day: u32,
    pub kind: SubKind,
}

/// Content fingerprint of a subscription, to feed `pow::check`.
pub fn subscription_hash(sub: &Subscription) -> [u8; 32] {
    let bytes = postcard::to_allocvec(sub).expect("a subscription always encodes");
    blake3::derive_key(SUBSCRIBE_POW_CONTEXT, &bytes)
}

/// Proof that the sender of a subscription owns its intro mailbox of `day`
/// (spec B3): the mailbox is `intro_mailbox_blinded(blinded, day,
/// day_key)`, and
/// `sig` is the Ed25519 signature of `owner_message(sub, day, blinded)`
/// under `blinded`, the owner's device key blinded for `day`
/// (`barking_packet::sign_blinded`). Neither of the device's long-term keys
/// is in it, nor the identity's introduction secret: `day_key` is that
/// day's key of the secret (`barking_packet::intro_day_key`), so a node
/// can neither compute the device's mailbox of another day nor link two
/// days, or two devices of one identity, by it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerProof {
    pub day: u32,
    pub blinded: [u8; 32],
    pub day_key: [u8; 32],
    #[serde(with = "signature_bytes")]
    pub sig: [u8; 64],
}

/// Serde has no `[u8; 64]` impl: a tuple of 64 bytes, which postcard writes
/// without a length prefix.
pub(crate) mod signature_bytes {
    use serde::de::{Error, SeqAccess, Visitor};
    use serde::ser::SerializeTuple;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8; 64], s: S) -> Result<S::Ok, S::Error> {
        let mut t = s.serialize_tuple(64)?;
        for b in bytes {
            t.serialize_element(b)?;
        }
        t.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 64], D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = [u8; 64];

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("64 bytes")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<[u8; 64], A::Error> {
                let mut out = [0u8; 64];
                for (i, slot) in out.iter_mut().enumerate() {
                    *slot = seq
                        .next_element()?
                        .ok_or_else(|| A::Error::invalid_length(i, &self))?;
                }
                Ok(out)
            }
        }
        d.deserialize_tuple(64, V)
    }
}

/// Message the owner signs: BLAKE3 `derive_key(OWNER_CONTEXT,
/// subscription_hash(sub) || day.to_be_bytes() || blinded)`, raw 32 bytes.
pub fn owner_message(sub: &Subscription, day: u32, blinded: &[u8; 32]) -> [u8; 32] {
    barking_packet::owner_message(&subscription_hash(sub), day, blinded)
}

/// True if `owner` is the owner of `sub.mailbox`: the mailbox derives from
/// the proof's blinded key and day, and the signature over the subscription
/// is valid (`verify_strict`: no small-order key) under that blinded key.
/// Checks neither the subscription kind nor the day window (the node does).
pub fn verify_owner(sub: &Subscription, owner: &OwnerProof) -> bool {
    if barking_packet::intro_mailbox_blinded(&owner.blinded, owner.day, &owner.day_key)
        != sub.mailbox
    {
        return false;
    }
    let Ok(key) = VerifyingKey::from_bytes(&owner.blinded) else {
        return false;
    };
    key.verify_strict(
        &owner_message(sub, owner.day, &owner.blinded),
        &Signature::from_bytes(&owner.sig),
    )
    .is_ok()
}

/// Hash of the cancel secret, stored in the subscription.
pub fn cancel_hash(secret: &[u8; 32]) -> [u8; 32] {
    *blake3::hash(secret).as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use barking_hybrid::{decapsulate, derive_kem_seed, derive_x25519, kem_from_seed};
    use ed25519_dalek::{Signer, SigningKey};
    use hex_literal::hex;
    use rand::SeedableRng;
    use rand::rngs::StdRng;
    use sha2::Digest;
    use x25519_dalek::{PublicKey, StaticSecret};

    fn token() -> WakeToken {
        WakeToken {
            apns_token: vec![0xab; 32],
            env: ApnsEnv::Sandbox,
            collapse: [5; 16],
            expires_day: 20_000,
            reason: WakeReason::Message,
        }
    }

    fn sample_subscription() -> Subscription {
        Subscription {
            mailbox: MailboxId([1; 16]),
            relay: RelayRef {
                host: "push.example.org".into(),
                port: 443,
                id: NodeId([2; 32]),
            },
            sealed: vec![3; 100],
            cancel_hash: [4; 32],
            expires_day: 20_000,
            kind: SubKind::Messages,
        }
    }

    fn relay_key(seed: u8) -> SealKey {
        SealKey::from_secret(&[seed; 32])
    }

    /// The largest token: longest APNs token, largest varints.
    fn max_token() -> WakeToken {
        WakeToken {
            apns_token: vec![0xff; MAX_APNS_TOKEN],
            env: ApnsEnv::Production,
            collapse: [0xff; 16],
            expires_day: u32::MAX,
            reason: WakeReason::Receipt,
        }
    }

    #[test]
    fn seal_open_roundtrip_v3() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(1);
        let t = token();
        let sealed = seal(key.public(), 3, &t, &mut rng);
        assert_eq!(SEAL_VERSION, 3);
        assert_eq!(sealed[0], 3);
        assert_eq!(sealed[1], 3);
        let plain = postcard::to_allocvec(&t).unwrap();
        assert_eq!(sealed.len(), 2 + 32 + 1088 + plain.len() + 16);
        assert_eq!(open(&[(3, key)], &sealed), Some(t));
    }

    #[test]
    fn seal_key_derives_both_halves_under_distinct_labels() {
        let secret = [1u8; 32];
        let key = SealKey::from_secret(&secret);
        let x = derive_x25519(&secret, b"barking/v3/push-seal/x25519");
        let seed = derive_kem_seed(&secret, b"barking/v3/push-seal/mlkem");
        let (_, ek) = kem_from_seed(&seed);
        assert_eq!(key.public()[..32], PublicKey::from(&x).to_bytes());
        assert_eq!(key.public()[32..], ek[..]);
        // Neither half is the raw secret's X25519 key (published for v2).
        assert_ne!(
            key.public()[..32],
            PublicKey::from(&StaticSecret::from(secret)).to_bytes()
        );
        assert_ne!(seed[..32], x.to_bytes());
    }

    /// Recomputes the AEAD key from the spec (§3), without `aead`: HKDF-SHA256,
    /// empty salt, IKM = ss_mlkem || ss_x25519, info = SEAL_CONTEXT || eph ||
    /// kem_ct || relay_x25519_pub || SHA-256(relay_mlkem_ek), zero nonce.
    #[test]
    fn aead_key_follows_the_spec() {
        let secret = [9u8; 32];
        let key = SealKey::from_secret(&secret);
        let mut rng = StdRng::seed_from_u64(5);
        let sealed = seal(key.public(), 1, &token(), &mut rng);
        let eph: [u8; 32] = sealed[2..34].try_into().unwrap();
        let kem_ct = &sealed[34..34 + 1088];

        let x = derive_x25519(&secret, b"barking/v3/push-seal/x25519");
        let (dk, ek) = kem_from_seed(&derive_kem_seed(&secret, b"barking/v3/push-seal/mlkem"));
        let x_dh = x.diffie_hellman(&PublicKey::from(eph)).to_bytes();
        let ikm = decapsulate(&x_dh, &dk, kem_ct).unwrap();
        assert_eq!(ikm[32..], x_dh[..]);

        let mut info = b"barking/v3/push-seal".to_vec();
        info.extend_from_slice(&eph);
        info.extend_from_slice(kem_ct);
        info.extend_from_slice(&key.public()[..32]);
        info.extend_from_slice(&Sha256::digest(&ek));
        let mut k = [0u8; 32];
        Hkdf::<Sha256>::new(None, &ikm[..])
            .expand(&info, &mut k)
            .unwrap();
        let plain = ChaCha20Poly1305::new(&Key::from(k))
            .decrypt(&Nonce::default(), &sealed[34 + 1088..])
            .unwrap();
        assert_eq!(postcard::from_bytes::<WakeToken>(&plain).unwrap(), token());
    }

    #[test]
    fn kind_is_covered_by_the_subscription_hash() {
        let mut s = sample_subscription();
        let a = subscription_hash(&s);
        s.kind = SubKind::Acks;
        assert_ne!(a, subscription_hash(&s));
    }

    #[test]
    fn reason_survives_seal_and_open() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(10);
        let mut t = token();
        t.reason = WakeReason::Receipt;
        let sealed = seal(key.public(), 3, &t, &mut rng);
        let opened = open(&[(3, key)], &sealed).expect("opens");
        assert_eq!(opened.reason, WakeReason::Receipt);
        assert_eq!(opened, t);
    }

    #[test]
    fn open_rejects_unknown_key_id() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(4);
        let sealed = seal(key.public(), 3, &token(), &mut rng);
        assert_eq!(open(&[(4, key.clone())], &sealed), None);
        assert_eq!(open(&[], &sealed), None);
        // The id only selects the key: renamed to an id this relay lacks.
        let mut other_id = sealed.clone();
        other_id[1] = 4;
        assert_eq!(open(&[(3, key)], &other_id), None);
    }

    #[test]
    fn open_rejects_tampered_kem_ct() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(6);
        let sealed = seal(key.public(), 3, &token(), &mut rng);
        let keys = [(3, key)];
        assert!(open(&keys, &sealed).is_some());
        for at in [34, 34 + 500, 34 + 1087] {
            let mut bad = sealed.clone();
            bad[at] ^= 1;
            assert_eq!(open(&keys, &bad), None, "kem_ct byte {at}");
        }
    }

    #[test]
    fn open_rejects_tampered_eph() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(7);
        let sealed = seal(key.public(), 3, &token(), &mut rng);
        let keys = [(3, key)];
        for at in [2, 33] {
            let mut bad = sealed.clone();
            bad[at] ^= 1;
            assert_eq!(open(&keys, &bad), None, "eph byte {at}");
        }
        // A low-order ephemeral key (all-zero shared secret).
        let mut zero = sealed.clone();
        zero[2..34].fill(0);
        assert_eq!(open(&keys, &zero), None);
    }

    #[test]
    fn open_rejects_malformed() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(8);
        let sealed = seal(key.public(), 3, &token(), &mut rng);
        let keys = [(3, key)];
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(open(&keys, &bad), None);
        for version in [2, 4] {
            let mut bad = sealed.clone();
            bad[0] = version;
            assert_eq!(open(&keys, &bad), None);
        }
        let mut long = sealed.clone();
        long.resize(MAX_SEALED + 1, 0);
        assert_eq!(open(&keys, &long), None);
        assert_eq!(open(&keys, &sealed[..34 + 1088]), None);
        assert_eq!(open(&keys, &sealed[..34 + 1088 + 15]), None);
        assert_eq!(open(&keys, &sealed[..100]), None);
        assert_eq!(open(&keys, &[]), None);
    }

    #[test]
    fn open_with_second_rotation_key() {
        let old = relay_key(1);
        let new = relay_key(2);
        let mut rng = StdRng::seed_from_u64(9);
        let t = token();
        let to_new = seal(new.public(), 2, &t, &mut rng);
        let to_old = seal(old.public(), 1, &t, &mut rng);
        let keys = [(1, old.clone()), (2, new.clone())];
        assert_eq!(open(&keys, &to_new), Some(t.clone()));
        assert_eq!(open(&keys, &to_old), Some(t.clone()));
        // The key id picks the key: sealed to one, named as the other.
        let misnamed = seal(new.public(), 1, &t, &mut rng);
        assert_eq!(open(&keys, &misnamed), None);
    }

    #[test]
    fn relay_public_is_checked() {
        let key = relay_key(1);
        assert!(relay_public_ok(key.public()));
        let mut zero_x = *key.public();
        zero_x[..32].fill(0);
        assert!(!relay_public_ok(&zero_x));
        // ML-KEM coefficients out of range.
        let mut bad_ek = *key.public();
        bad_ek[32..].fill(0xff);
        assert!(!relay_public_ok(&bad_ek));
    }

    #[test]
    fn sealed_fits_max_sealed() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(2);
        let sealed = seal(key.public(), 1, &max_token(), &mut rng);
        // Header 1122, postcard token 153, tag 16.
        assert_eq!(sealed.len(), 1291);
        assert_eq!(MAX_SEALED, sealed.len().next_multiple_of(64));
        assert_eq!(open(&[(1, key)], &sealed), Some(max_token()));
    }

    /// Simulator tokens are 80 bytes (iOS 26).
    #[test]
    fn eighty_byte_token_roundtrips() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(12);
        let mut t = token();
        t.apns_token = (0..80).collect();
        let sealed = seal(key.public(), 3, &t, &mut rng);
        assert_eq!(open(&[(3, key)], &sealed), Some(t));
    }

    #[test]
    fn a_full_wake_batch_fits_a_request_frame() {
        assert_eq!(crate::MAX_WAKE_ITEMS, 40);
        // Each item: the sealed bytes and a 2-byte length prefix, plus room
        // for the request envelope.
        let batch = crate::MAX_WAKE_ITEMS * (MAX_SEALED + 2);
        assert!(batch + 1024 <= crate::frame::MAX_REQUEST_BYTES);
        let wake = crate::Request::Wake {
            items: vec![vec![0xff; MAX_SEALED]; crate::MAX_WAKE_ITEMS],
        };
        assert!(postcard::to_allocvec(&wake).unwrap().len() <= crate::frame::MAX_REQUEST_BYTES);
    }

    #[test]
    fn two_seals_differ() {
        let key = relay_key(1);
        let mut rng = StdRng::seed_from_u64(3);
        let t = token();
        assert_ne!(
            seal(key.public(), 1, &t, &mut rng),
            seal(key.public(), 1, &t, &mut rng)
        );
    }

    #[test]
    #[should_panic(expected = "APNs token longer")]
    fn seal_panics_on_oversized_token() {
        let key = relay_key(1);
        let mut t = token();
        t.apns_token = vec![0; MAX_APNS_TOKEN + 1];
        seal(key.public(), 1, &t, &mut StdRng::seed_from_u64(1));
    }

    /// Frozen on 2026-12-04 by running this implementation once: relay secret
    /// [9; 32], key id 1, `token()`, ephemeral X25519 secret [7; 32], ML-KEM
    /// randomness [5; 32]. The public key and kem_ct are frozen by their
    /// SHA-256, the rest byte for byte.
    #[test]
    fn sealed_v3_golden_bytes() {
        let key = relay_key(9);
        assert_eq!(
            Sha256::digest(key.public())[..],
            hex!("20e479f034f70b528c23e3e94ee9dfc3872fed23c34c2a180d68cb0923fba8fc")
        );
        let sealed = seal_derived(key.public(), 1, &token(), &[7; 32], &[5; 32]);
        assert_eq!(sealed[..2], [3, 1]);
        assert_eq!(
            sealed[2..34],
            PublicKey::from(&StaticSecret::from([7u8; 32])).to_bytes()
        );
        assert_eq!(
            Sha256::digest(&sealed[34..34 + 1088])[..],
            hex!("6e0b5fb4462a72fcfd32b315b52254eb58560f7da579c441259820aa10d6f80c")
        );
        assert_eq!(
            sealed[34 + 1088..],
            hex!(
                "a324e7abb9ed85dd9414075835a22dd129adfb0e7727325a73e78023e447271a"
                "b75121f06b7c9699feeb5010001f7c581ca98361bde8c0c81793220422cafce1"
                "2274279d8aa7"
            )
        );
        assert_eq!(open(&[(1, key)], &sealed), Some(token()));
    }

    #[test]
    fn relay_well_formed() {
        let r = |host: &str, port: u16| RelayRef {
            host: host.to_string(),
            port,
            id: NodeId([1; 32]),
        };
        assert!(r("push.example.org", 443).well_formed());
        assert!(r("8.8.8.8", 443).well_formed());
        assert!(r("2606:4700:4700::1111", 443).well_formed());
        assert!(r("[2606:4700:4700::1111]", 443).well_formed());
        assert!(!r("", 443).well_formed());
        assert!(!r(&"a".repeat(300), 443).well_formed());
        assert!(r(&"a".repeat(63), 443).well_formed());
        assert!(!r("push.example.org", 0).well_formed());
        assert!(!r("127.0.0.1", 443).well_formed());
        assert!(!r("::1", 443).well_formed());
        assert!(!r("[::1]", 443).well_formed());
        assert!(!r("10.0.0.1", 443).well_formed());
        assert!(!r("exa mple", 443).well_formed());
        assert!(!r("a..b", 443).well_formed());
        assert!(!r(".a", 443).well_formed());
        assert!(!r("é.org", 443).well_formed());
    }

    #[test]
    fn subscription_hash_changes_with_each_field() {
        let base = Subscription {
            mailbox: MailboxId([1; 16]),
            relay: RelayRef {
                host: "push.example.org".into(),
                port: 443,
                id: NodeId([2; 32]),
            },
            sealed: vec![3; 100],
            cancel_hash: [4; 32],
            expires_day: 20_000,
            kind: SubKind::Messages,
        };
        let h = subscription_hash(&base);
        assert_eq!(h, subscription_hash(&base.clone()));
        let mut variants = Vec::new();
        let mut s = base.clone();
        s.mailbox = MailboxId([9; 16]);
        variants.push(s);
        let mut s = base.clone();
        s.relay.host = "other.example.org".into();
        variants.push(s);
        let mut s = base.clone();
        s.relay.port = 444;
        variants.push(s);
        let mut s = base.clone();
        s.relay.id = NodeId([9; 32]);
        variants.push(s);
        let mut s = base.clone();
        s.sealed[0] ^= 1;
        variants.push(s);
        let mut s = base.clone();
        s.cancel_hash = [9; 32];
        variants.push(s);
        let mut s = base.clone();
        s.expires_day += 1;
        variants.push(s);
        let mut s = base.clone();
        s.kind = SubKind::Acks;
        variants.push(s);
        for v in variants {
            assert_ne!(subscription_hash(&v), h);
        }
        assert_eq!(cancel_hash(&[1; 32]), *blake3::hash(&[1; 32]).as_bytes());
    }

    fn owner_device() -> SigningKey {
        SigningKey::from_bytes(&[9; 32])
    }

    /// The introduction secret of the owner's identity.
    const INTRO: [u8; 16] = [4; 16];

    /// A subscription on `dev`'s intro mailbox of `day` and the proof of
    /// it, signed with the key blinded for `day`.
    fn owned_by(dev: &SigningKey, day: u32) -> (Subscription, OwnerProof) {
        let blinded = barking_packet::blind_public(&dev.verifying_key().to_bytes(), day).unwrap();
        let mut sub = sample_subscription();
        let day_key = barking_packet::intro_day_key(&INTRO, day);
        sub.mailbox = barking_packet::intro_mailbox_blinded(&blinded, day, &day_key);
        let (signed_by, sig) =
            barking_packet::sign_blinded(dev, day, &owner_message(&sub, day, &blinded));
        assert_eq!(signed_by, blinded);
        (
            sub,
            OwnerProof {
                day,
                blinded,
                day_key,
                sig,
            },
        )
    }

    fn owner_fixture(day: u32) -> (Subscription, OwnerProof) {
        owned_by(&owner_device(), day)
    }

    #[test]
    fn verify_owner_accepts_owner() {
        let (sub, owner) = owner_fixture(20_000);
        assert!(verify_owner(&sub, &owner));
        // The sender's mailbox, computed from the long-term key.
        assert_eq!(
            barking_packet::intro_mailbox(
                &owner_device().verifying_key().to_bytes(),
                20_000,
                &INTRO
            ),
            Some(sub.mailbox)
        );
    }

    /// The day key must be the one of the mailbox: another secret's, or
    /// another day's, derives another mailbox.
    #[test]
    fn verify_owner_rejects_other_day_key() {
        let (sub, mut owner) = owner_fixture(20_000);
        owner.day_key = barking_packet::intro_day_key(&[5; 16], 20_000);
        assert!(!verify_owner(&sub, &owner));
        owner.day_key = barking_packet::intro_day_key(&INTRO, 20_001);
        assert!(!verify_owner(&sub, &owner));
    }

    #[test]
    fn verify_owner_rejects_foreign_key() {
        let (sub, victim) = owner_fixture(20_000);
        let attacker = SigningKey::from_bytes(&[10; 32]);
        // The attacker's own blinded key: not the mailbox's.
        let (_, own) = owned_by(&attacker, 20_000);
        let (_, sig) = barking_packet::sign_blinded(
            &attacker,
            20_000,
            &owner_message(&sub, 20_000, &own.blinded),
        );
        let owner = OwnerProof {
            sig,
            blinded: own.blinded,
            ..victim.clone()
        };
        assert!(!verify_owner(&sub, &owner));
        // The victim's blinded key, signed by the attacker: refused.
        let owner = OwnerProof { sig, ..victim };
        assert!(!verify_owner(&sub, &owner));
    }

    #[test]
    fn verify_owner_rejects_long_term_signature() {
        // A plain Ed25519 signature by the device key over the same message.
        let dev = owner_device();
        let (sub, mut owner) = owner_fixture(20_000);
        owner.sig = dev
            .sign(&owner_message(&sub, 20_000, &owner.blinded))
            .to_bytes();
        assert!(!verify_owner(&sub, &owner));
    }

    #[test]
    fn verify_owner_rejects_other_content() {
        let (mut sub, owner) = owner_fixture(20_000);
        sub.cancel_hash = [99; 32];
        assert!(!verify_owner(&sub, &owner));
    }

    #[test]
    fn verify_owner_rejects_other_day() {
        let (sub, mut owner) = owner_fixture(20_000);
        owner.day += 1;
        assert!(!verify_owner(&sub, &owner));
        // A full proof for the next day does not cover today's mailbox.
        let (_, next) = owner_fixture(20_001);
        assert!(!verify_owner(&sub, &next));
    }

    #[test]
    fn verify_owner_rejects_small_order_key() {
        // The identity as blinded key with an all-zero mailbox derivation:
        // `verify_strict` refuses weak keys.
        let mut identity = [0u8; 32];
        identity[0] = 1;
        let mut sub = sample_subscription();
        sub.mailbox = barking_packet::intro_mailbox_blinded(&identity, 20_000, &[0; 32]);
        let mut sig = [0u8; 64];
        sig[0] = 1; // R = identity, S = 0: valid for any message under it
        let owner = OwnerProof {
            day: 20_000,
            blinded: identity,
            day_key: [0; 32],
            sig,
        };
        assert!(!verify_owner(&sub, &owner));
    }

    /// F11: the proof carries neither of the device's long-term keys.
    #[test]
    fn owner_proof_has_no_long_term_key() {
        let dev = owner_device();
        let sig_key = dev.verifying_key().to_bytes();
        let dh = [7u8; 32];
        let (sub, owner) = owner_fixture(20_000);
        let bytes = postcard::to_allocvec(&owner).unwrap();
        let request = postcard::to_allocvec(&(sub, owner)).unwrap();
        for encoded in [&bytes, &request] {
            for key in [sig_key, dh] {
                assert!(!encoded.windows(32).any(|w| w == key));
            }
        }
    }

    #[test]
    fn owner_proof_roundtrips_through_postcard() {
        let (_, owner) = owner_fixture(20_000);
        let bytes = postcard::to_allocvec(&owner).unwrap();
        // Fixed-size arrays carry no length prefix; `day` is a 3-byte varint.
        assert_eq!(bytes.len(), 3 + 32 + 32 + 64);
        assert_eq!(&bytes[3..35], &owner.blinded);
        assert_eq!(&bytes[35..67], &owner.day_key);
        assert_eq!(postcard::from_bytes::<OwnerProof>(&bytes).unwrap(), owner);
    }
}
