//! Envelope with hidden sender.
//!
//! The encrypted content carries no sender identity: the
//! recipient obtains it from the session that decrypts (`Wire::Normal`) or
//! from `InitialMessage::ik` (`Wire::Initial`). The initial message is
//! itself sealed, hybrid X25519 + ML-KEM-768 (spec §2), so that relays
//! cannot see the sender's `ik` key, nor recover it later with a quantum
//! computer.

use core::fmt;

use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};

use barking_hybrid::DecapsulationKey;
use x25519_dalek::PublicKey;
use zeroize::Zeroizing;

use crate::contact::{ContactAvatar, ContactCard};
use crate::content::{ExtContent, UnknownPolicy};
use crate::crypto::aead;
use crate::crypto::kdf::hkdf_sha256;
use crate::crypto::labels;
use crate::handshake::VersionedBundle;
use crate::handshake::pqxdh::InitialMessage;
use crate::handshake::ring::MAX_KEM_KEYS;
use crate::identity::{DeviceKeys, Fingerprint};
use crate::mailbox::MailboxId;
use crate::packet::{DEFAULT_HOPS, DEFAULT_TTL_SECS, Kind, OVERHEAD, Packet, Tier, ack};
use crate::ratchet::{BODY_TAG_LEN, ENC_HEADER_LEN, RatchetMessage, RatchetState};
use crate::{CoreError, Result};

mod frank;
pub use frank::{Frank, Proof, Recipient, Redacted, digest_of, is_franked, redact, salt};

/// Maximum size of a text, in bytes.
pub const MAX_TEXT_LEN: usize = 4000;

/// Content of a message. New variants: always at the end (postcard
/// format, variant index).
///
/// **Frozen after `Ext`**: no variant is ever added after it. Everything new
/// goes through `Ext` kinds (see `content.rs`), which an older version can
/// ignore or flag instead of refusing the packet. `body_has_no_variant_after_ext`
/// fails if one is added.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    Text(String),
    /// Copy of a message I sent to `to` from another of my
    /// devices. The identifier and date are those of the envelope.
    SyncSent {
        to: Fingerprint,
        text: String,
    },
    /// State of one of my contacts after an operation done on another of
    /// my devices (last writer wins, see `core/sync.rs`).
    SyncContact(SyncOp),
    /// New list of my devices: my card, signed by my root, which
    /// carries the list and one key bundle per device.
    SyncDevices {
        card: Box<ContactCard>,
    },
    /// New card of a contact (new device list), sent to
    /// each of its contacts after a linking. Boxed card (size of
    /// the enum); same postcard format as `CardUpdate(ContactCard)`.
    CardUpdate(Box<ContactCard>),
    /// The root key (32-byte seed), sent to one of my devices only: admin
    /// transfer (`core/admin.rs`), with the version of the sender's device
    /// list (the target refuses it while its own list is older). Added last.
    AdminTransfer {
        seed: [u8; 32],
        version: u64,
    },
    /// Request of one of my devices to leave my account, handled by the
    /// administrator (`core/remove.rs`), ignored elsewhere. Added last.
    RemoveMe,
    /// Extensible content: `data` is the postcard of the fields of `kind`
    /// (see `content::ExtContent`). `unknown` tells a version that does not
    /// know `kind` what to do. Last variant: the enum is frozen after it.
    Ext {
        kind: u16,
        unknown: UnknownPolicy,
        data: Vec<u8>,
    },
}

/// State of a contact, replayed on my other devices. Idempotent: the same
/// state applied twice changes nothing.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncOp {
    /// Contact present with this card, this alias (empty: none) and this
    /// verified status (merged by "or"). Sent by older versions only (see
    /// `UpsertV2`). Boxed card (size of
    /// the enum); same postcard format.
    Upsert {
        card: Box<ContactCard>,
        alias: String,
        verified: bool,
    },
    /// Contact removed (no effect if unknown).
    Remove(Fingerprint),
    /// `Upsert` with the date of the last verification change: the verified
    /// status is its own register, the most recent change wins whatever the
    /// contact's other operations (a device behind on them neither erases
    /// nor loses a mark). Appended last: older devices still read `Upsert`,
    /// whose status counts as unknown (date 0, merged by "or").
    UpsertV2 {
        card: Box<ContactCard>,
        alias: String,
        verified: bool,
        verified_at: u64,
    },
    /// Block register of a contact: its own register, the most recent
    /// change wins, whatever the contact's other operations (and whether the
    /// contact is known yet). `since`: start of the last block. Appended
    /// last: older devices refuse it and keep showing the contact.
    Block {
        fp: Fingerprint,
        blocked: bool,
        at: u64,
        since: u64,
    },
    /// Avatar register of a contact (`None`: cleared): its own register,
    /// the most recent change wins (ties broken by the value), whatever the
    /// contact's other operations and whether the contact is known yet.
    /// Between my devices only, never sent to the contact. Appended last:
    /// older devices refuse it.
    Avatar {
        contact: Fingerprint,
        avatar: Option<ContactAvatar>,
        at: u64,
    },
    /// A key bundle of a device of contact `fp`, which one of my devices
    /// took in (spec §5.6), passed on so that my devices without a
    /// session with that device learn it too. Each device decides by
    /// `observe_bundle`, whatever the contact's other operations. Appended
    /// last.
    ContactBundle {
        fp: Fingerprint,
        bundle: Box<VersionedBundle>,
    },
}

/// Encrypted content of a packet. No sender identity.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub sent_at: u64,
    pub ack_secret: [u8; 16],
    /// Logical identifier of the message, chosen by the sender: the same for
    /// every packet (one per recipient device) and for every resend.
    pub message_id: [u8; 16],
    pub body: Body,
    /// The sending device's signature over the message (spec §4.2),
    /// verified on receipt before any effect; `None` exactly when
    /// [`is_franked`] says so.
    pub frank: Option<Frank>,
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Body::Text(t) => write!(f, "Text(<{} bytes>)", t.len()),
            Body::SyncSent { text, .. } => write!(f, "SyncSent(<{} bytes>)", text.len()),
            Body::SyncContact(op) => write!(f, "SyncContact({op:?})"),
            Body::SyncDevices { card } => {
                write!(f, "SyncDevices(version {})", card.devices.version)
            }
            Body::CardUpdate(card) => {
                write!(f, "CardUpdate(version {})", card.devices.version)
            }
            Body::AdminTransfer { .. } => f.write_str("AdminTransfer(<secret>)"),
            Body::RemoveMe => f.write_str("RemoveMe"),
            Body::Ext { kind, data, .. } => {
                write!(f, "Ext(kind {kind}, <{} bytes>)", data.len())
            }
        }
    }
}

impl fmt::Debug for SyncOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // No card, no alias, no fingerprint: only the operation type.
        f.write_str(match self {
            SyncOp::Upsert { .. } => "Upsert",
            SyncOp::Remove(_) => "Remove",
            SyncOp::UpsertV2 { .. } => "UpsertV2",
            SyncOp::Block { .. } => "Block",
            SyncOp::Avatar { .. } => "Avatar",
            SyncOp::ContactBundle { .. } => "ContactBundle",
        })
    }
}

impl fmt::Debug for Envelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Envelope")
            .field("sent_at", &self.sent_at)
            .field(
                "message_id",
                &data_encoding::HEXLOWER.encode(&self.message_id[..4]),
            )
            .field("body", &self.body)
            .finish_non_exhaustive()
    }
}

/// Payload of a message packet.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Wire {
    /// First packets of a session: the PQXDH message sealed for the
    /// recipient device (spec §2), hybrid X25519 + ML-KEM-768. No key
    /// identifier in clear: the recipient tries its ML-KEM keys in turn.
    Initial {
        /// Ephemeral X25519 key of the seal.
        ek: [u8; 32],
        /// ML-KEM-768 ciphertext of the seal (1088 bytes).
        kem_ct: Vec<u8>,
        sealed_init: Vec<u8>,
        msg: RatchetMessage,
    },
    Normal {
        msg: RatchetMessage,
    },
}

impl Body {
    /// Rejects a text longer than [`MAX_TEXT_LEN`] bytes, and an `Ext` of a
    /// known kind that does not decode or validate (an unknown kind passes).
    fn check(&self) -> Result<()> {
        match self {
            Body::Text(t) | Body::SyncSent { text: t, .. } if t.len() > MAX_TEXT_LEN => {
                Err(CoreError::TooLarge)
            }
            Body::Ext { kind, data, .. } => ExtContent::decode(*kind, data).map(|_| ()),
            _ => Ok(()),
        }
    }
}

/// Upper bound of what the `Wire::Initial` payload (the heaviest) adds to
/// the serialized envelope: tag, `ek` (32), seal ciphertext (1088 + 2-byte
/// length), sealed initial message (keys, identifiers, 1088-byte PQXDH
/// ML-KEM ciphertext, initiator's signing key, AEAD tag, lengths ≈ 1,220),
/// encrypted header (80) and body tag (16), lengths included. Worst case
/// 2,462 (5-byte identifiers, one-time key): the X25519-only seal's 1,372
/// plus the 1,090 bytes of `kem_ct`. Verified by a test on real packets.
pub const MAX_WIRE_OVERHEAD: usize = 2_462;

/// Upper bound of what a `Wire::Normal` payload adds to the serialized
/// envelope: tag (1), encrypted header with its length (1 + 80), body
/// length (at most 2 bytes below the L tier) and body tag (16). Verified by
/// a test on real packets.
pub const MAX_NORMAL_OVERHEAD: usize = 100;

/// Does the content fit in the L tier once `overhead` is added?
fn fits_with(body: &Body, overhead: usize) -> bool {
    // Maximum timestamp: the longest variable-length integer.
    let env = Envelope {
        sent_at: u64::MAX,
        ack_secret: [0; 16],
        message_id: [0; 16],
        body: body.clone(),
        frank: Some(Frank::ZERO),
    };
    postcard::to_allocvec(&env)
        .ok()
        .and_then(|b| b.len().checked_add(overhead))
        .is_some_and(|len| Tier::fit(len).is_ok())
}

/// Does the content fit in one `Wire::Normal` packet (L tier), the message
/// of a session already open? `CardUpdate`, `SyncDevices`, `Upsert` and the
/// card that follows an invitation travel so (spec, "Tailles"). Computed
/// without writing or advancing anything: to be called before `seal`, which
/// would refuse (`TooLarge`) after the fact.
pub fn fits_normal(body: &Body) -> bool {
    fits_with(body, MAX_NORMAL_OVERHEAD)
}

/// Does the content fit in one `Wire::Initial` packet (L tier), the
/// heaviest: whatever the session, opening included? As `fits_normal`,
/// before `seal`.
pub fn fits_initial(body: &Body) -> bool {
    fits_with(body, MAX_WIRE_OVERHEAD)
}

/// Non-zero X25519 output (otherwise weak-order point: non-contributory exchange).
fn nonzero_dh(dh: [u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
    let dh = Zeroizing::new(dh);
    if dh.iter().fold(0u8, |acc, b| acc | b) == 0 {
        return Err(CoreError::Crypto);
    }
    Ok(dh)
}

/// `key(32) || nonce(12) = HKDF(None, ikm, INITIAL_SEAL || ek || kem_ct ||
/// ik_b)`, `ikm = ss_mlkem || dh` (spec §2, step 3).
fn initial_key(
    ikm: &[u8; 64],
    ek: &[u8; 32],
    kem_ct: &[u8],
    ik_b: &[u8; 32],
) -> Result<(Zeroizing<[u8; 32]>, [u8; 12])> {
    let mut info = Vec::with_capacity(labels::INITIAL_SEAL.len() + 64 + kem_ct.len());
    info.extend_from_slice(labels::INITIAL_SEAL);
    info.extend_from_slice(ek);
    info.extend_from_slice(kem_ct);
    info.extend_from_slice(ik_b);
    let mut okm = Zeroizing::new([0u8; 44]);
    hkdf_sha256(None, ikm, &info, okm.as_mut())?;
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&okm[..32]);
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&okm[32..]);
    Ok((key, nonce))
}

/// AEAD associated data of the seal: `ek || kem_ct`.
fn initial_ad(ek: &[u8; 32], kem_ct: &[u8]) -> Vec<u8> {
    let mut ad = Vec::with_capacity(32 + kem_ct.len());
    ad.extend_from_slice(ek);
    ad.extend_from_slice(kem_ct);
    ad
}

/// The outer seal of an Initial: `ek`, `kem_ct`, `sealed_init`.
type SealedInit = ([u8; 32], Vec<u8>, Vec<u8>);

/// Seals `init` for the device whose X25519 identity key is `ik_b` and whose
/// current ML-KEM encapsulation key is `pq_ek`, with a fresh ephemeral key
/// and encapsulation; returns `(ek, kem_ct, sealed_init)`.
fn seal_initial(
    init: &InitialMessage,
    ik_b: &[u8; 32],
    pq_ek: &[u8],
    rng: &mut impl CryptoRng,
) -> Result<SealedInit> {
    seal_initial_bytes(&init.encode()?, ik_b, pq_ek, rng)
}

/// Seals the bytes `pt` of an initial message for `ik_b` and `pq_ek`
/// (tests: a form that `InitialMessage::encode` no longer writes). A
/// low-order `ik_b` (all-zero DH) or an invalid `pq_ek`: `Crypto`.
pub(crate) fn seal_initial_bytes(
    pt: &[u8],
    ik_b: &[u8; 32],
    pq_ek: &[u8],
    rng: &mut impl CryptoRng,
) -> Result<SealedInit> {
    let enc = barking_hybrid::encapsulate(ik_b, pq_ek, rng).map_err(|_| CoreError::Crypto)?;
    let (key, nonce) = initial_key(&enc.ikm, &enc.eph, &enc.kem_ct, ik_b)?;
    // Each ephemeral key and encapsulation is new: the (key, nonce) pair
    // is never reused.
    let sealed = aead::seal(&key, &nonce, &initial_ad(&enc.eph, &enc.kem_ct), pt);
    Ok((enc.eph, enc.kem_ct, sealed))
}

/// Encrypts `env` in the `ratchet` session and wraps it in a message packet.
///
/// With `initial = Some((init, ik_b, pq_ek))`, the packet is a
/// `Wire::Initial`: the PQXDH message is sealed for the recipient's X25519
/// identity key `ik_b` and the ML-KEM key `pq_ek` of its current bundle
/// (whatever generation `init` itself names). On error, `ratchet` has not
/// advanced.
///
/// The plaintext is padded with zeros so that the payload always fills its
/// tier (`tier.size() - OVERHEAD` bytes): neither the clear `payload_len`
/// nor the postcard lengths inside the payload reveal the message size,
/// only the tier (issue #82).
pub fn seal(
    env: &Envelope,
    ratchet: &mut RatchetState,
    ad: &[u8],
    initial: Option<(&InitialMessage, &[u8; 32], &[u8])>,
    mailbox: MailboxId,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Packet> {
    seal_at_least(env, ratchet, ad, initial, mailbox, Tier::S, now, rng)
}

/// `seal`, padded to at least the tier `min`: the packets of an invitation
/// or of a rescue copy are all of tier L, whatever they carry (spec,
/// "Tailles": nothing told by the shape).
#[allow(clippy::too_many_arguments)]
pub fn seal_at_least(
    env: &Envelope,
    ratchet: &mut RatchetState,
    ad: &[u8],
    initial: Option<(&InitialMessage, &[u8; 32], &[u8])>,
    mailbox: MailboxId,
    min: Tier,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Packet> {
    env.body.check()?;
    // All fallible checks before advancing the ratchet.
    let base = postcard::experimental::serialized_size(env)
        .map_err(|_| CoreError::Malformed("envelope"))?;
    let sealed = initial
        .map(|(init, ik_b, pq_ek)| seal_initial(init, ik_b, pq_ek, rng))
        .transpose()?;
    // Tier chosen on the unpadded size.
    let unpadded = wire_len(sealed.as_ref(), base)?;
    let mut tier = Tier::fit(unpadded)?;
    if sealed.is_some() && tier == Tier::S {
        // Session opening: never in tier S (not over LoRa).
        tier = Tier::M;
    }
    if (tier as u8) < (min as u8) {
        tier = min;
    }
    let target = tier.size() - OVERHEAD;
    let mut pad = target - unpadded;
    // A postcard length that grows from 1 to 2 bytes with the padding
    // overshoots the target: corrected once, then checked.
    pad = pad.saturating_sub(wire_len(sealed.as_ref(), base + pad)?.saturating_sub(target));
    if wire_len(sealed.as_ref(), base + pad)? != target {
        return Err(CoreError::Malformed("padding"));
    }
    // Exact-size buffer: no reallocation leaves a copy of the plaintext
    // in freed memory.
    let mut pt = Zeroizing::new(vec![0u8; base + pad]);
    postcard::to_slice(env, pt.as_mut_slice()).map_err(|_| CoreError::Malformed("envelope"))?;
    let mut next = ratchet.clone();
    let msg = next.encrypt(&pt, ad, rng)?;
    let wire = match sealed {
        Some((ek, kem_ct, sealed_init)) => Wire::Initial {
            ek,
            kem_ct,
            sealed_init,
            msg,
        },
        None => Wire::Normal { msg },
    };
    let payload = postcard::to_allocvec(&wire).map_err(|_| CoreError::Malformed("payload"))?;
    if payload.len() != target {
        return Err(CoreError::Malformed("padding"));
    }
    *ratchet = next;
    Ok(Packet {
        kind: Kind::Message,
        hops: DEFAULT_HOPS,
        tier,
        id: ack::packet_id_for(&env.ack_secret),
        expires_at: sealed_expiry(now),
        mailbox,
        payload,
    })
}

/// Postcard size of the `Wire` that a plaintext of `pt_len` bytes gives, of
/// the same variant as `sealed` (`Initial` with that sealed message, or
/// `Normal`). Measured on a zeroed stand-in: the ratchet message has a
/// fixed-size encrypted header and a body `BODY_TAG_LEN` longer than the
/// plaintext.
fn wire_len(sealed: Option<&SealedInit>, pt_len: usize) -> Result<usize> {
    let ct_len = pt_len
        .checked_add(BODY_TAG_LEN)
        .ok_or(CoreError::TooLarge)?;
    let msg = RatchetMessage {
        enc_header: vec![0; ENC_HEADER_LEN],
        ct: vec![0; ct_len],
    };
    let wire = match sealed {
        Some((ek, kem_ct, sealed_init)) => Wire::Initial {
            ek: *ek,
            kem_ct: kem_ct.clone(),
            sealed_init: sealed_init.clone(),
            msg,
        },
        None => Wire::Normal { msg },
    };
    postcard::experimental::serialized_size(&wire).map_err(|_| CoreError::Malformed("payload"))
}

/// Granularity of the expiry of a packet sealed by the core.
pub const EXPIRY_GRANULARITY_SECS: u64 = 600;

/// Expiry of a packet sealed at `now`: `now` + `DEFAULT_TTL_SECS` (7 days), rounded down
/// to 10 minutes (nodes do not see the second of sealing).
/// Saturated at `u32::MAX`.
pub fn sealed_expiry(now: u64) -> u32 {
    match u32::try_from(now.saturating_add(DEFAULT_TTL_SECS)) {
        Ok(e) => {
            let g = EXPIRY_GRANULARITY_SECS as u32;
            e / g * g
        }
        Err(_) => u32::MAX,
    }
}

/// Decodes the payload of a message packet. Rejects extra bytes.
pub fn parse_wire(payload: &[u8]) -> Result<Wire> {
    let (wire, rest) =
        postcard::take_from_bytes(payload).map_err(|_| CoreError::Malformed("payload"))?;
    if !rest.is_empty() {
        return Err(CoreError::Malformed("extra bytes in the payload"));
    }
    Ok(wire)
}

/// Opens the initial message sealed for `me` (spec §2): the X25519 half
/// with `me`'s identity key and `ek`, the ML-KEM half with each of
/// `kem_keys` in turn (current then retired, newest first), at most
/// `MAX_KEM_KEYS` of them. ML-KEM rejects implicitly: the AEAD decides.
/// No key opens it, or a malformed seal: `Crypto`.
pub fn open_initial<'a>(
    me: &DeviceKeys,
    kem_keys: impl IntoIterator<Item = &'a DecapsulationKey>,
    ek: &[u8; 32],
    kem_ct: &[u8],
    sealed_init: &[u8],
) -> Result<InitialMessage> {
    if kem_ct.len() != barking_hybrid::MLKEM_CT_LEN {
        return Err(CoreError::Crypto);
    }
    let dh = nonzero_dh(me.dh(&PublicKey::from(*ek)))?;
    let ik_b = me.public().dh;
    let ad = initial_ad(ek, kem_ct);
    for dk in kem_keys.into_iter().take(MAX_KEM_KEYS) {
        let ikm = barking_hybrid::decapsulate(&dh, dk, kem_ct).map_err(|_| CoreError::Crypto)?;
        let (key, nonce) = initial_key(&ikm, ek, kem_ct, &ik_b)?;
        if let Ok(pt) = aead::open(&key, &nonce, &ad, sealed_init) {
            let pt = Zeroizing::new(pt);
            // Authenticated: its content decides. Without `sig`: refused
            // (`Malformed`).
            return InitialMessage::decode(&pt);
        }
    }
    Err(CoreError::Crypto)
}

/// Decrypts `msg` in the `ratchet` session and decodes the envelope.
///
/// Decryption is transactional; once the message is authenticated, the
/// ratchet advances even if the envelope is subsequently rejected (malformed content
/// or text too long), since the message does come from the correspondent.
pub fn open(
    msg: &RatchetMessage,
    ratchet: &mut RatchetState,
    ad: &[u8],
    now: u64,
) -> Result<Envelope> {
    let pt = Zeroizing::new(ratchet.decrypt(msg, ad, now)?);
    decode(&pt)
}

/// Decodes and validates an envelope that is already decrypted and authenticated.
///
/// Separate from [`open`] so that the caller can tell a decryption failure
/// (ratchet unchanged) from authenticated but rejected content (ratchet advanced).
///
/// The plaintext is `postcard(Envelope)` followed by zero padding that makes
/// the packet fill its tier (issue #82); any non-zero byte after the
/// envelope is refused.
pub fn decode(pt: &[u8]) -> Result<Envelope> {
    let (env, rest): (Envelope, _) =
        postcard::take_from_bytes(pt).map_err(|_| CoreError::Malformed("envelope"))?;
    if rest.iter().any(|&b| b != 0) {
        return Err(CoreError::Malformed("non-zero padding in the envelope"));
    }
    env.body.check()?;
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{ExtContent, MessageRef};
    use crate::handshake::pqxdh::{SessionSecrets, initiate, respond};
    use crate::handshake::prekeys::PrekeySecrets;
    use crate::handshake::ring::{
        KEEP_RETIRED_SECS, MAX_KEM_KEYS, MAX_RETIRED, PrekeyRing, ROTATE_AFTER_SECS,
    };
    use crate::identity::RootIdentity;
    use crate::packet::{DEFAULT_TTL_SECS, OVERHEAD};
    use crate::store::MessageId;
    use chacha20::ChaCha20Rng;
    use proptest::prelude::*;
    use rand_core::SeedableRng;

    const NOW: u64 = 1_800_000_000;
    const MB: MailboxId = MailboxId([9; 16]);

    struct Setup {
        rng: ChaCha20Rng,
        alice_root: RootIdentity,
        alice: DeviceKeys,
        bob: DeviceKeys,
        a: RatchetState,
        b: RatchetState,
        sa: SessionSecrets,
        init: InitialMessage,
        /// Bob's key packet secrets (the ML-KEM key of the outer seal).
        bob_pre: PrekeySecrets,
        /// Bob's ML-KEM encapsulation key, from his bundle.
        pq_ek: Vec<u8>,
    }

    /// Opens a real PQXDH session between Alice and Bob, then the two ratchets.
    fn setup(seed: u64) -> Setup {
        let mut rng = ChaCha20Rng::seed_from_u64(seed);
        let (alice_root, _) = RootIdentity::generate(&mut rng);
        let alice = DeviceKeys::generate(&mut rng);
        let bob = DeviceKeys::generate(&mut rng);
        let mut pre = PrekeySecrets::generate(&mut rng, 1);
        let bundle = pre.bundle(&bob, true);
        let (sa, init) = initiate(&alice, &bundle, &mut rng).unwrap();
        let sb = respond(&bob, &mut pre, &init).unwrap();
        let a = RatchetState::init_initiator(&sa.sk, bundle.spk, &mut rng).unwrap();
        let b = RatchetState::init_responder(&sb.sk, pre.spk());
        Setup {
            rng,
            alice_root,
            alice,
            bob,
            a,
            b,
            sa,
            init,
            bob_pre: pre,
            pq_ek: bundle.pq_ek,
        }
    }

    fn env(rng: &mut ChaCha20Rng, text: &str) -> Envelope {
        Envelope {
            sent_at: NOW,
            ack_secret: ack::new_secret(rng),
            message_id: [7; 16],
            body: Body::Text(text.to_owned()),
            frank: Some(crate::envelope::Frank::ZERO),
        }
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    /// Alice sends the Initial, Bob receives it; returns the packet.
    fn send_initial(s: &mut Setup, e: &Envelope) -> Packet {
        let ik_b = s.bob.public().dh;
        let ad = s.sa.ad.clone();
        let pq_ek = s.pq_ek.clone();
        seal(
            e,
            &mut s.a,
            &ad,
            Some((&s.init, &ik_b, &pq_ek)),
            MB,
            NOW,
            &mut s.rng,
        )
        .unwrap()
    }

    /// The outer seal of an Initial packet: `(ek, kem_ct, sealed_init)`.
    fn outer(p: &Packet) -> SealedInit {
        let Wire::Initial {
            ek,
            kem_ct,
            sealed_init,
            ..
        } = parse_wire(&p.payload).unwrap()
        else {
            panic!("Initial expected");
        };
        (ek, kem_ct, sealed_init)
    }

    #[test]
    fn seal_open_roundtrip_normal() {
        let mut s = setup(1);
        // First message as Initial, then reply and exchanges as Normal.
        let e0 = env(&mut s.rng, "hello");
        let p0 = send_initial(&mut s, &e0);
        let Wire::Initial { msg, .. } = parse_wire(&p0.payload).unwrap() else {
            panic!("Initial expected");
        };
        let ad = s.sa.ad.clone();
        assert_eq!(open(&msg, &mut s.b, &ad, NOW).unwrap(), e0);

        for (i, (from_b, text)) in [(true, "hi"), (false, "how are you?"), (true, "yes")]
            .into_iter()
            .enumerate()
        {
            let e = env(&mut s.rng, text);
            let (snd, rcv) = if from_b {
                (&mut s.b, &mut s.a)
            } else {
                (&mut s.a, &mut s.b)
            };
            let p = seal(&e, snd, &ad, None, MB, NOW + i as u64, &mut s.rng).unwrap();
            assert_eq!(p.kind, Kind::Message);
            assert_eq!(p.hops, DEFAULT_HOPS);
            assert_eq!(p.mailbox, MB);
            assert_eq!(
                p.expires_at as u64,
                (NOW + i as u64 + DEFAULT_TTL_SECS) / 600 * 600
            );
            let decoded = Packet::decode(&p.encode()).unwrap();
            let Wire::Normal { msg } = parse_wire(&decoded.payload).unwrap() else {
                panic!("Normal expected");
            };
            assert_eq!(open(&msg, rcv, &ad, NOW).unwrap(), e);
        }
    }

    #[test]
    fn seal_open_roundtrip_initial() {
        let mut s = setup(2);
        let e = env(&mut s.rng, "first message");
        let p = send_initial(&mut s, &e);
        let decoded = Packet::decode(&p.encode()).unwrap();
        let Wire::Initial {
            ek,
            kem_ct,
            sealed_init,
            msg,
        } = parse_wire(&decoded.payload).unwrap()
        else {
            panic!("Initial expected");
        };
        // The sealing uses its own ephemeral key and its own encapsulation,
        // distinct from those of the PQXDH.
        assert_ne!(ek, s.init.ek);
        assert_eq!(kem_ct.len(), barking_hybrid::MLKEM_CT_LEN);
        assert_ne!(kem_ct, s.init.kem_ct);
        let init = open_initial(&s.bob, [s.bob_pre.pq_dk()], &ek, &kem_ct, &sealed_init).unwrap();
        assert_eq!(init, s.init);
        let ad = s.sa.ad.clone();
        assert_eq!(open(&msg, &mut s.b, &ad, NOW).unwrap(), e);
    }

    #[test]
    fn open_initial_rejects_tamper() {
        let mut s = setup(3);
        let e = env(&mut s.rng, "x");
        let p = send_initial(&mut s, &e);
        let (ek, kem_ct, sealed_init) = outer(&p);
        let dk = s.bob_pre.pq_dk();
        assert_eq!(
            open_initial(&s.bob, [dk], &ek, &kem_ct, &sealed_init).unwrap(),
            s.init
        );
        // Wrong recipient: X25519 half or ML-KEM half alone is not enough.
        assert_eq!(
            open_initial(&s.alice, [dk], &ek, &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
        let other = PrekeySecrets::generate(&mut s.rng, 0);
        assert_eq!(
            open_initial(&s.bob, [other.pq_dk()], &ek, &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
        // Each part of the seal is bound: the ephemeral key, the ML-KEM
        // ciphertext (associated data and KDF info) and the sealed message.
        let mut bad_ek = ek;
        bad_ek[0] ^= 1;
        assert_eq!(
            open_initial(&s.bob, [dk], &bad_ek, &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
        for i in [0, 543, kem_ct.len() - 1] {
            let mut bad = kem_ct.clone();
            bad[i] ^= 1;
            assert_eq!(
                open_initial(&s.bob, [dk], &ek, &bad, &sealed_init),
                Err(CoreError::Crypto),
                "kem_ct byte {i}"
            );
        }
        for i in [0, sealed_init.len() / 2, sealed_init.len() - 1] {
            let mut bad = sealed_init.clone();
            bad[i] ^= 1;
            assert_eq!(
                open_initial(&s.bob, [dk], &ek, &kem_ct, &bad),
                Err(CoreError::Crypto),
                "sealed_init byte {i}"
            );
        }
        // Truncated or lengthened ciphertext, empty seal, no key at all.
        assert_eq!(
            open_initial(&s.bob, [dk], &ek, &kem_ct[1..], &sealed_init),
            Err(CoreError::Crypto)
        );
        let mut longer = kem_ct.clone();
        longer.push(0);
        assert_eq!(
            open_initial(&s.bob, [dk], &ek, &longer, &sealed_init),
            Err(CoreError::Crypto)
        );
        assert_eq!(
            open_initial(&s.bob, [dk], &ek, &kem_ct, &[]),
            Err(CoreError::Crypto)
        );
        assert_eq!(
            open_initial(&s.bob, [], &ek, &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
        // Weak-order point: all-zero DH output rejected.
        assert_eq!(
            open_initial(&s.bob, [dk], &[0u8; 32], &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
    }

    /// Bob's ring, and an Initial sealed by Alice to the generation current
    /// at `T`; returns the ring and the outer seal.
    fn sealed_to_ring(seed: u64) -> (Setup, PrekeyRing, SealedInit) {
        let mut s = setup(seed);
        let ring = PrekeyRing::new(&mut s.rng, T);
        let bundle = ring.current_bundle(&s.bob).bundle;
        let ik_b = s.bob.public().dh;
        let (ek, kem_ct, sealed_init) =
            seal_initial(&s.init, &ik_b, &bundle.pq_ek, &mut s.rng).unwrap();
        (s, ring, (ek, kem_ct, sealed_init))
    }

    const T: u64 = 1_800_000_000;

    #[test]
    fn open_initial_with_retired_key() {
        let (mut s, mut ring, (ek, kem_ct, sealed_init)) = sealed_to_ring(30);
        // Five rotations later the generation sealed to is the oldest
        // retired one kept, the sixth key tried.
        for i in 1..=MAX_RETIRED as u64 {
            assert!(ring.rotate_if_due(T + i * ROTATE_AFTER_SECS, &mut s.rng));
        }
        assert_eq!(ring.kem_keys().len(), MAX_KEM_KEYS);
        let init = open_initial(&s.bob, ring.kem_keys(), &ek, &kem_ct, &sealed_init).unwrap();
        assert_eq!(init, s.init);
        // Only the first `MAX_KEM_KEYS` keys are tried: one more key in
        // front pushes the right one out.
        let extra = PrekeySecrets::generate(&mut s.rng, 0);
        let keys = core::iter::once(extra.pq_dk()).chain(ring.kem_keys());
        assert_eq!(
            open_initial(&s.bob, keys, &ek, &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
    }

    #[test]
    fn open_initial_fails_after_destruction() {
        let (mut s, mut ring, (ek, kem_ct, sealed_init)) = sealed_to_ring(31);
        assert!(ring.rotate_if_due(T + ROTATE_AFTER_SECS, &mut s.rng));
        assert!(open_initial(&s.bob, ring.kem_keys(), &ek, &kem_ct, &sealed_init).is_ok());
        // Destroyed 30 days after its retirement: the seal no longer opens.
        assert_eq!(ring.expire(T + ROTATE_AFTER_SECS + KEEP_RETIRED_SECS), 1);
        assert_eq!(
            open_initial(&s.bob, ring.kem_keys(), &ek, &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
        // Same once pushed out by rotations (at most `MAX_RETIRED` kept).
        let (mut s, mut ring, (ek, kem_ct, sealed_init)) = sealed_to_ring(32);
        for i in 1..=(MAX_RETIRED as u64 + 1) {
            assert!(ring.rotate_if_due(T + i * ROTATE_AFTER_SECS, &mut s.rng));
        }
        assert_eq!(
            open_initial(&s.bob, ring.kem_keys(), &ek, &kem_ct, &sealed_init),
            Err(CoreError::Crypto)
        );
    }

    #[test]
    fn wire_initial_golden_has_no_pq_id() {
        // Layout of `Wire::Initial`: variant 0, `ek`, `kem_ct` (length
        // 1088 = varint c0 08), `sealed_init`, then the ratchet message.
        // Nothing else: no ML-KEM key identifier in clear.
        let wire = Wire::Initial {
            ek: [0xe1; 32],
            kem_ct: vec![0xc7; barking_hybrid::MLKEM_CT_LEN],
            sealed_init: vec![0x5e; 3],
            msg: RatchetMessage {
                enc_header: vec![0xaa; 2],
                ct: vec![0xbb; 1],
            },
        };
        let mut want = vec![0x00];
        want.extend([0xe1; 32]);
        want.extend([0xc0, 0x08]);
        want.extend([0xc7; 1088]);
        want.extend([0x03, 0x5e, 0x5e, 0x5e]);
        want.extend([0x02, 0xaa, 0xaa, 0x01, 0xbb]);
        assert_eq!(postcard::to_allocvec(&wire).unwrap(), want);
        assert_eq!(parse_wire(&want).unwrap(), wire);

        // Key and nonce: HKDF-SHA256, empty salt, IKM = ss || dh, info =
        // label || ek || kem_ct || ik_B; frozen.
        let ikm = [0x11; 64];
        let ek = [0x22; 32];
        let kem_ct = [0x33; 1088];
        let ik_b = [0x44; 32];
        let (key, nonce) = initial_key(&ikm, &ek, &kem_ct, &ik_b).unwrap();
        let mut info = b"barking/v2/initial-seal".to_vec();
        info.extend_from_slice(&ek);
        info.extend_from_slice(&kem_ct);
        info.extend_from_slice(&ik_b);
        let mut okm = [0u8; 44];
        hkdf::Hkdf::<sha2::Sha256>::new(None, &ikm)
            .expand(&info, &mut okm)
            .unwrap();
        assert_eq!(key.as_slice(), &okm[..32]);
        assert_eq!(nonce.as_slice(), &okm[32..]);
        assert_eq!(
            hex(&okm),
            "c291c6a9a2dd79f4726fa297b98dc6ef331641f42521d119446d3261815f5909867ea05a83b28e98462dfdb6"
        );

        // A real packet: the outer seal is to Bob's encapsulation key, and
        // neither the PQXDH identifiers nor its ciphertext appear in clear.
        let mut s = setup(33);
        s.init.pq_id = 0xa1b2_c3d4;
        s.init.spk_id = 0x0f1e_2d3c;
        let e = env(&mut s.rng, "x");
        let p = send_initial(&mut s, &e);
        let bytes = p.encode();
        assert!(!contains(&bytes, &s.init.pq_id.to_le_bytes()));
        assert!(!contains(&bytes, &s.init.spk_id.to_le_bytes()));
        assert!(!contains(&bytes, &s.init.kem_ct[..32]));
        let (ek, kem_ct, sealed_init) = outer(&p);
        // AD = ek || kem_ct: the AEAD opens with exactly that.
        let x_dh = s.bob.dh(&PublicKey::from(ek));
        let ikm = barking_hybrid::decapsulate(&x_dh, s.bob_pre.pq_dk(), &kem_ct).unwrap();
        let (key, nonce) = initial_key(&ikm, &ek, &kem_ct, &s.bob.public().dh).unwrap();
        let mut ad = ek.to_vec();
        ad.extend_from_slice(&kem_ct);
        let pt = aead::open(&key, &nonce, &ad, &sealed_init).unwrap();
        assert_eq!(InitialMessage::decode(&pt).unwrap(), s.init);
        assert!(aead::open(&key, &nonce, &ek, &sealed_init).is_err());
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn seal_rejects_low_order_recipient_key() {
        let mut s = setup(4);
        let e = env(&mut s.rng, "x");
        let ad = s.sa.ad.clone();
        let snapshot = postcard::to_allocvec(&s.a).unwrap();
        let pq_ek = s.pq_ek.clone();
        let r = seal(
            &e,
            &mut s.a,
            &ad,
            Some((&s.init, &[0u8; 32], &pq_ek)),
            MB,
            NOW,
            &mut s.rng,
        );
        assert_eq!(r, Err(CoreError::Crypto));
        // An ML-KEM key of the wrong size: refused the same way.
        let bob = s.bob.public().dh;
        let r = seal(
            &e,
            &mut s.a,
            &ad,
            Some((&s.init, &bob, &pq_ek[1..])),
            MB,
            NOW,
            &mut s.rng,
        );
        assert_eq!(r, Err(CoreError::Crypto));
        // The ratchet has not advanced.
        assert_eq!(postcard::to_allocvec(&s.a).unwrap(), snapshot);
    }

    #[test]
    fn packet_hides_sender() {
        let mut s = setup(5);
        let root = s.alice_root.public().0;
        let dev = s.alice.public();
        let ad = s.sa.ad.clone();
        let e = env(&mut s.rng, "secret");
        let p0 = send_initial(&mut s, &e).encode();
        let Wire::Initial { msg, .. } = parse_wire(&Packet::decode(&p0).unwrap().payload).unwrap()
        else {
            panic!("Initial expected");
        };
        open(&msg, &mut s.b, &ad, NOW).unwrap();
        let e = env(&mut s.rng, "reply");
        let p1 = seal(&e, &mut s.a, &ad, None, MB, NOW, &mut s.rng)
            .unwrap()
            .encode();
        for bytes in [&p0, &p1] {
            assert!(!contains(bytes, &root));
            assert!(!contains(bytes, &dev.dh));
            assert!(!contains(bytes, &dev.sig));
            // Nor the PQXDH ephemeral key, which would link the Initial to the session.
            assert!(!contains(bytes, &s.init.ek));
        }
    }

    #[test]
    fn packet_id_is_ack_hash() {
        let mut s = setup(6);
        let e = env(&mut s.rng, "ack");
        let p = send_initial(&mut s, &e);
        assert_eq!(p.id, ack::packet_id_for(&e.ack_secret));
        assert!(ack::verify(&p.id, &e.ack_secret));
    }

    #[test]
    fn initial_goes_to_tier_l() {
        let mut s = setup(7);
        let e = env(&mut s.rng, "x");
        let p = send_initial(&mut s, &e);
        assert_eq!(p.tier, Tier::L);
    }

    /// The longest text each tier holds once a contact's frank is in (65
    /// bytes: its signature, the salt derived; plan Lot 0.1: S 65, M 842,
    /// L 4,000 before it): tier S holds only an empty text, M up to 777
    /// bytes, L up to `MAX_TEXT_LEN`.
    #[test]
    fn text_limits_per_tier() {
        let mut s = setup(8);
        let ad = s.sa.ad.clone();
        // Normal: Bob replies after having received the Initial.
        let e0 = env(&mut s.rng, "x");
        let p0 = send_initial(&mut s, &e0);
        let Wire::Initial { msg, .. } = parse_wire(&p0.payload).unwrap() else {
            panic!("Initial expected");
        };
        open(&msg, &mut s.b, &ad, NOW).unwrap();
        for (len, tier) in [
            (0, Tier::S),
            (1, Tier::M),
            (777, Tier::M),
            (778, Tier::L),
            (MAX_TEXT_LEN, Tier::L),
        ] {
            let e = env(&mut s.rng, &"a".repeat(len));
            let p = seal(&e, &mut s.b, &ad, None, MB, NOW, &mut s.rng).unwrap();
            assert_eq!(p.tier, tier, "len {len}");
            // What a node sees is unchanged: the tier's size, nothing else.
            assert_eq!(p.encode().len(), tier.size(), "len {len}");
            let decoded = Packet::decode(&p.encode()).unwrap();
            let Wire::Normal { msg } = parse_wire(&decoded.payload).unwrap() else {
                panic!("Normal expected");
            };
            assert_eq!(open(&msg, &mut s.a, &ad, NOW).unwrap(), e);
        }
    }

    #[test]
    fn text_over_4000_rejected() {
        let mut s = setup(9);
        let ad = s.sa.ad.clone();
        let snapshot = postcard::to_allocvec(&s.a).unwrap();
        let e = env(&mut s.rng, &"a".repeat(MAX_TEXT_LEN + 1));
        assert_eq!(
            seal(&e, &mut s.a, &ad, None, MB, NOW, &mut s.rng),
            Err(CoreError::TooLarge)
        );
        assert_eq!(postcard::to_allocvec(&s.a).unwrap(), snapshot);
        // 4000 bytes pass.
        let e = env(&mut s.rng, &"a".repeat(MAX_TEXT_LEN));
        let p = seal(&e, &mut s.a, &ad, None, MB, NOW, &mut s.rng).unwrap();
        assert_eq!(p.tier, Tier::L);
    }

    #[test]
    fn expiry_rounded_down_to_ten_minutes() {
        let base = 1_800_000_000u64 / 600 * 600;
        for (now, want) in [
            (base, base + DEFAULT_TTL_SECS),
            (base + 1, base + DEFAULT_TTL_SECS),
            (base + 599, base + DEFAULT_TTL_SECS),
            (base + 600, base + 600 + DEFAULT_TTL_SECS),
        ] {
            assert_eq!(u64::from(sealed_expiry(now)), want);
            // Always accepted by a node: in the future, at the lifetime
            // + 1 h at most.
            assert!(want > now && want <= now + DEFAULT_TTL_SECS + 3_600);
        }
    }

    #[test]
    fn expiry_saturates() {
        let mut s = setup(10);
        let ad = s.sa.ad.clone();
        let e = env(&mut s.rng, "x");
        let p = seal(&e, &mut s.a, &ad, None, MB, u64::MAX, &mut s.rng).unwrap();
        assert_eq!(p.expires_at, u32::MAX);
    }

    #[test]
    fn open_rejects_garbage_plaintext_and_wrong_ad() {
        let mut s = setup(11);
        let ad = s.sa.ad.clone();
        // Authentic encrypted content that is not an envelope.
        let msg = s.a.encrypt(b"\xff\xff\xff", &ad, &mut s.rng).unwrap();
        assert!(matches!(
            open(&msg, &mut s.b, &ad, NOW),
            Err(CoreError::Malformed(_))
        ));
        // Wrong associated data.
        let e = env(&mut s.rng, "x");
        let p = seal(&e, &mut s.a, &ad, None, MB, NOW, &mut s.rng).unwrap();
        let Wire::Normal { msg } = parse_wire(&p.payload).unwrap() else {
            panic!("Normal expected");
        };
        assert_eq!(open(&msg, &mut s.b, b"other", NOW), Err(CoreError::Crypto));
        assert_eq!(open(&msg, &mut s.b, &ad, NOW).unwrap(), e);
    }

    #[test]
    fn open_rejects_oversized_text() {
        let mut s = setup(12);
        let ad = s.sa.ad.clone();
        let e = env(&mut s.rng, &"a".repeat(MAX_TEXT_LEN + 1));
        let pt = postcard::to_allocvec(&e).unwrap();
        let msg = s.a.encrypt(&pt, &ad, &mut s.rng).unwrap();
        assert_eq!(open(&msg, &mut s.b, &ad, NOW), Err(CoreError::TooLarge));
    }

    #[test]
    fn parse_wire_rejects_trailing_and_empty() {
        let mut s = setup(13);
        let ad = s.sa.ad.clone();
        let e = env(&mut s.rng, "x");
        let p = seal(&e, &mut s.a, &ad, None, MB, NOW, &mut s.rng).unwrap();
        let mut bytes = p.payload.clone();
        bytes.push(0);
        assert!(matches!(parse_wire(&bytes), Err(CoreError::Malformed(_))));
        assert!(matches!(parse_wire(&[]), Err(CoreError::Malformed(_))));
        assert!(matches!(parse_wire(&[7]), Err(CoreError::Malformed(_))));
    }

    #[test]
    fn decode_accepts_zero_padding() {
        let mut rng = ChaCha20Rng::seed_from_u64(40);
        let e = env(&mut rng, "hi");
        let mut pt = postcard::to_allocvec(&e).unwrap();
        pt.extend_from_slice(&[0; 500]);
        assert_eq!(decode(&pt).unwrap(), e);
    }

    #[test]
    fn decode_rejects_nonzero_trailing() {
        let mut rng = ChaCha20Rng::seed_from_u64(41);
        let e = env(&mut rng, "hi");
        let mut pt = postcard::to_allocvec(&e).unwrap();
        pt.extend_from_slice(&[0, 0, 1, 0]);
        assert!(matches!(decode(&pt), Err(CoreError::Malformed(_))));
    }

    #[test]
    fn payload_fills_tier_for_every_text_len() {
        let mut s = setup(42);
        let ad = s.sa.ad.clone();
        let e0 = env(&mut s.rng, "x");
        let p0 = send_initial(&mut s, &e0);
        let Wire::Initial { msg, .. } = parse_wire(&p0.payload).unwrap() else {
            panic!("Initial expected");
        };
        open(&msg, &mut s.b, &ad, NOW).unwrap();
        for len in 0..=MAX_TEXT_LEN {
            let e = env(&mut s.rng, &"a".repeat(len));
            let p = seal(&e, &mut s.b, &ad, None, MB, NOW, &mut s.rng).unwrap();
            assert_eq!(p.payload.len(), p.tier.size() - OVERHEAD, "len {len}");
            let decoded = Packet::decode(&p.encode()).unwrap();
            let Wire::Normal { msg } = parse_wire(&decoded.payload).unwrap() else {
                panic!("Normal expected");
            };
            assert_eq!(open(&msg, &mut s.a, &ad, NOW).unwrap(), e, "len {len}");
        }
    }

    #[test]
    fn initial_payload_fills_tier() {
        for len in [0, 1, 500, MAX_TEXT_LEN] {
            let mut s = setup(43);
            let e = env(&mut s.rng, &"a".repeat(len));
            let p = send_initial(&mut s, &e);
            assert_eq!(p.tier, Tier::L);
            assert_eq!(p.payload.len(), Tier::L.size() - OVERHEAD, "len {len}");
        }
    }

    fn mref(n: u8, by_sender: bool) -> MessageRef {
        MessageRef {
            id: [n; 16],
            by_sender,
        }
    }

    #[test]
    fn ext_roundtrip_each_kind() {
        let to = Fingerprint([5; 32]);
        let cases = [
            (
                ExtContent::Reply {
                    text: "re".to_owned(),
                    reply_to: mref(1, true),
                },
                1u16,
                UnknownPolicy::ShowUpdate,
            ),
            (
                ExtContent::SyncReply {
                    to,
                    text: "re".to_owned(),
                    reply_to: mref(2, false),
                },
                2,
                UnknownPolicy::Ignore,
            ),
            (
                ExtContent::Reaction {
                    target: mref(3, true),
                    emojis: vec!["👍".to_owned(), "❤\u{FE0F}".to_owned()],
                },
                3,
                UnknownPolicy::Ignore,
            ),
            (
                ExtContent::SyncReaction {
                    to,
                    target: mref(4, false),
                    emojis: vec![],
                },
                4,
                UnknownPolicy::Ignore,
            ),
        ];
        for (content, want_kind, want_policy) in cases {
            let body = content.to_body();
            let Body::Ext {
                kind,
                unknown,
                ref data,
            } = body
            else {
                panic!("Ext expected");
            };
            assert_eq!((kind, unknown), (want_kind, want_policy));
            assert!(!data.is_empty());
            let e = Envelope {
                sent_at: NOW,
                ack_secret: [1; 16],
                message_id: [7; 16],
                body: body.clone(),
                frank: Some(crate::envelope::Frank::ZERO),
            };
            let pt = postcard::to_allocvec(&e).unwrap();
            let back = decode(&pt).unwrap();
            assert_eq!(back.body, body);
            let Body::Ext { kind, data, .. } = back.body else {
                panic!("Ext expected");
            };
            assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(content));
        }
    }

    #[test]
    fn unknown_kind_passes_check() {
        let e = Envelope {
            sent_at: NOW,
            ack_secret: [1; 16],
            message_id: [7; 16],
            body: Body::Ext {
                kind: 999,
                unknown: UnknownPolicy::Ignore,
                data: vec![1, 2, 3],
            },
            frank: Some(crate::envelope::Frank::ZERO),
        };
        let pt = postcard::to_allocvec(&e).unwrap();
        assert_eq!(decode(&pt).unwrap(), e);
        assert_eq!(ExtContent::decode(999, &[1, 2, 3]), Ok(None));
    }

    fn decode_ext(kind: u16, data: Vec<u8>) -> Result<Envelope> {
        let e = Envelope {
            sent_at: NOW,
            ack_secret: [1; 16],
            message_id: [7; 16],
            body: Body::Ext {
                kind,
                unknown: UnknownPolicy::Ignore,
                data,
            },
            frank: Some(crate::envelope::Frank::ZERO),
        };
        decode(&postcard::to_allocvec(&e).unwrap())
    }

    #[test]
    fn known_kind_malformed_refused() {
        assert!(matches!(
            decode_ext(3, vec![0xff]),
            Err(CoreError::Malformed(_))
        ));
        // Trailing bytes after a valid payload.
        let Body::Ext { mut data, .. } = (ExtContent::Reaction {
            target: mref(1, true),
            emojis: vec![],
        })
        .to_body() else {
            panic!("Ext expected");
        };
        data.push(0);
        assert!(matches!(decode_ext(3, data), Err(CoreError::Malformed(_))));
        let many = ExtContent::Reaction {
            target: mref(1, true),
            emojis: (0..21)
                .map(|i| char::from_u32(0x1F600 + i).unwrap().to_string())
                .collect(),
        };
        let Body::Ext { data, .. } = many.to_body() else {
            panic!("Ext expected");
        };
        assert_eq!(decode_ext(3, data).unwrap_err(), CoreError::TooManyEmoji);
        let big = ExtContent::Reply {
            text: "a".repeat(MAX_TEXT_LEN + 1),
            reply_to: mref(1, true),
        };
        let Body::Ext { data, .. } = big.to_body() else {
            panic!("Ext expected");
        };
        assert_eq!(decode_ext(1, data).unwrap_err(), CoreError::TooLarge);
    }

    #[test]
    fn body_has_no_variant_after_ext() {
        // No wildcard arm: adding a variant breaks this compile, and must
        // not happen after `Ext` (see the comment on `Body`).
        fn index(b: &Body) -> u8 {
            match b {
                Body::Text(_) => 0,
                Body::SyncSent { .. } => 1,
                Body::SyncContact(_) => 2,
                Body::SyncDevices { .. } => 3,
                Body::CardUpdate(_) => 4,
                Body::AdminTransfer { .. } => 5,
                Body::RemoveMe => 6,
                Body::Ext { .. } => 7,
            }
        }
        let ext = Body::Ext {
            kind: 1,
            unknown: UnknownPolicy::Ignore,
            data: vec![],
        };
        assert_eq!(index(&ext), 7);
        assert_eq!(postcard::to_allocvec(&ext).unwrap()[0], 7);
    }

    #[test]
    fn message_ref_resolves_both_ways() {
        let c = Fingerprint([9; 32]);
        let id = [3; 16];
        let by_sender = MessageRef {
            id,
            by_sender: true,
        };
        let by_receiver = MessageRef {
            id,
            by_sender: false,
        };
        assert!(by_sender.resolve(true, &c) == MessageId(id));
        assert!(by_receiver.resolve(false, &c) == MessageId(id));
        assert!(by_sender.resolve(false, &c) == MessageId::incoming(&c, &id));
        assert!(by_receiver.resolve(true, &c) == MessageId::incoming(&c, &id));
    }

    proptest! {
        #[test]
        fn proptest_parse_wire_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..2000)) {
            let _ = parse_wire(&bytes);
        }

        #[test]
        fn proptest_open_initial_never_panics(
            ek in any::<[u8; 32]>(),
            kem_ct in proptest::collection::vec(any::<u8>(), 1086..1090),
            sealed in proptest::collection::vec(any::<u8>(), 0..300),
        ) {
            let mut rng = ChaCha20Rng::seed_from_u64(0);
            let me = DeviceKeys::generate(&mut rng);
            let pre = PrekeySecrets::generate(&mut rng, 0);
            prop_assert!(open_initial(&me, [pre.pq_dk()], &ek, &kem_ct, &sealed).is_err());
        }
    }
}
