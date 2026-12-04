//! Envelope with hidden sender.
//!
//! The encrypted content carries no sender identity: the
//! recipient obtains it from the session that decrypts (`Wire::Normal`) or
//! from `InitialMessage::ik` (`Wire::Initial`). The initial message is
//! itself sealed so that relays cannot see the sender's `ik`
//! key.

use core::fmt;

use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};

use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::contact::{ContactAvatar, ContactCard};
use crate::content::{ExtContent, UnknownPolicy};
use crate::crypto::aead;
use crate::crypto::kdf::hkdf_sha256;
use crate::crypto::labels;
use crate::handshake::pqxdh::InitialMessage;
use crate::identity::{DeviceKeys, Fingerprint};
use crate::mailbox::MailboxId;
use crate::packet::{DEFAULT_HOPS, DEFAULT_TTL_SECS, Kind, OVERHEAD, Packet, Tier, ack};
use crate::ratchet::{BODY_TAG_LEN, ENC_HEADER_LEN, RatchetMessage, RatchetState};
use crate::{CoreError, Result};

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
    Initial {
        ek: [u8; 32],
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
/// the serialized envelope: tag, `ek` (32), sealed initial message
/// (keys, identifiers, 1088-byte ML-KEM ciphertext, initiator's signing
/// key, AEAD tag, lengths ≈ 1,220), encrypted header (80) and body tag
/// (16), lengths included. Worst case 1,352 (5-byte identifiers, one-time
/// key); 0.6.0's 1,340 plus the 32 bytes of `sig`. Verified by a test on
/// real packets.
pub const MAX_WIRE_OVERHEAD: usize = 1_372;

/// Does the content fit in a single packet (L tier), whatever the
/// session (opening included)? Computed without writing or advancing anything:
/// to be called before `seal`, which would refuse (`TooLarge`) after the fact.
pub fn fits_in_packet(body: &Body) -> bool {
    // Maximum timestamp: the longest variable-length integer.
    let env = Envelope {
        sent_at: u64::MAX,
        ack_secret: [0; 16],
        message_id: [0; 16],
        body: body.clone(),
    };
    postcard::to_allocvec(&env)
        .ok()
        .and_then(|b| b.len().checked_add(MAX_WIRE_OVERHEAD))
        .is_some_and(|len| Tier::fit(len).is_ok())
}

/// Non-zero X25519 output (otherwise weak-order point: non-contributory exchange).
fn nonzero_dh(dh: [u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
    let dh = Zeroizing::new(dh);
    if dh.iter().fold(0u8, |acc, b| acc | b) == 0 {
        return Err(CoreError::Crypto);
    }
    Ok(dh)
}

/// `key(32) || nonce(12) = HKDF(None, dh, INITIAL_SEAL)`.
fn initial_key(dh: &[u8; 32]) -> Result<(Zeroizing<[u8; 32]>, [u8; 12])> {
    let mut okm = Zeroizing::new([0u8; 44]);
    hkdf_sha256(None, dh, labels::INITIAL_SEAL, okm.as_mut())?;
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&okm[..32]);
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&okm[32..]);
    Ok((key, nonce))
}

/// Seals `init` for `ik_b` with a fresh ephemeral key; returns `(ek, sealed_init)`.
fn seal_initial(
    init: &InitialMessage,
    ik_b: &[u8; 32],
    rng: &mut impl CryptoRng,
) -> Result<([u8; 32], Vec<u8>)> {
    seal_initial_bytes(&init.encode()?, ik_b, rng)
}

/// Seals the bytes `pt` of an initial message for `ik_b` (tests: a form
/// that `InitialMessage::encode` no longer writes).
pub(crate) fn seal_initial_bytes(
    pt: &[u8],
    ik_b: &[u8; 32],
    rng: &mut impl CryptoRng,
) -> Result<([u8; 32], Vec<u8>)> {
    let mut e_bytes = Zeroizing::new([0u8; 32]);
    rng.fill_bytes(e_bytes.as_mut());
    let e_seal = StaticSecret::from(*e_bytes);
    let ek = PublicKey::from(&e_seal).to_bytes();
    let dh = nonzero_dh(e_seal.diffie_hellman(&PublicKey::from(*ik_b)).to_bytes())?;
    let (key, nonce) = initial_key(&dh)?;
    // Each ephemeral key is new: the (key, nonce) pair is never reused.
    Ok((ek, aead::seal(&key, &nonce, &ek, pt)))
}

/// Encrypts `env` in the `ratchet` session and wraps it in a message packet.
///
/// With `initial = Some((init, ik_b))`, the packet is a `Wire::Initial`: the
/// PQXDH message is sealed for the recipient's X25519 identity key `ik_b`.
/// On error, `ratchet` has not advanced.
///
/// The plaintext is padded with zeros so that the payload always fills its
/// tier (`tier.size() - OVERHEAD` bytes): neither the clear `payload_len`
/// nor the postcard lengths inside the payload reveal the message size,
/// only the tier (issue #82).
pub fn seal(
    env: &Envelope,
    ratchet: &mut RatchetState,
    ad: &[u8],
    initial: Option<(&InitialMessage, &[u8; 32])>,
    mailbox: MailboxId,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Packet> {
    env.body.check()?;
    // All fallible checks before advancing the ratchet.
    let base = postcard::experimental::serialized_size(env)
        .map_err(|_| CoreError::Malformed("envelope"))?;
    let sealed = initial
        .map(|(init, ik_b)| seal_initial(init, ik_b, rng))
        .transpose()?;
    // Tier chosen on the unpadded size.
    let unpadded = wire_len(sealed.as_ref(), base)?;
    let mut tier = Tier::fit(unpadded)?;
    if sealed.is_some() && tier == Tier::S {
        // Session opening: never in tier S (not over LoRa).
        tier = Tier::M;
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
        Some((ek, sealed_init)) => Wire::Initial {
            ek,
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
fn wire_len(sealed: Option<&([u8; 32], Vec<u8>)>, pt_len: usize) -> Result<usize> {
    let ct_len = pt_len
        .checked_add(BODY_TAG_LEN)
        .ok_or(CoreError::TooLarge)?;
    let msg = RatchetMessage {
        enc_header: vec![0; ENC_HEADER_LEN],
        ct: vec![0; ct_len],
    };
    let wire = match sealed {
        Some((ek, sealed_init)) => Wire::Initial {
            ek: *ek,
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

/// Opens the initial message sealed for `me` with the ephemeral key `ek`.
pub fn open_initial(me: &DeviceKeys, ek: &[u8; 32], sealed_init: &[u8]) -> Result<InitialMessage> {
    let dh = nonzero_dh(me.dh(&PublicKey::from(*ek)))?;
    let (key, nonce) = initial_key(&dh)?;
    let pt = Zeroizing::new(aead::open(&key, &nonce, ek, sealed_init)?);
    // Without `sig`: refused (`Malformed`).
    InitialMessage::decode(&pt)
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
        }
    }

    fn env(rng: &mut ChaCha20Rng, text: &str) -> Envelope {
        Envelope {
            sent_at: NOW,
            ack_secret: ack::new_secret(rng),
            message_id: [7; 16],
            body: Body::Text(text.to_owned()),
        }
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    /// Alice sends the Initial, Bob receives it; returns the packet.
    fn send_initial(s: &mut Setup, e: &Envelope) -> Packet {
        let ik_b = s.bob.public().dh;
        let ad = s.sa.ad.clone();
        seal(
            e,
            &mut s.a,
            &ad,
            Some((&s.init, &ik_b)),
            MB,
            NOW,
            &mut s.rng,
        )
        .unwrap()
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
            sealed_init,
            msg,
        } = parse_wire(&decoded.payload).unwrap()
        else {
            panic!("Initial expected");
        };
        // The sealing uses its own ephemeral key, distinct from that of the PQXDH.
        assert_ne!(ek, s.init.ek);
        let init = open_initial(&s.bob, &ek, &sealed_init).unwrap();
        assert_eq!(init, s.init);
        let ad = s.sa.ad.clone();
        assert_eq!(open(&msg, &mut s.b, &ad, NOW).unwrap(), e);
    }

    #[test]
    fn open_initial_rejects_wrong_key_and_tamper() {
        let mut s = setup(3);
        let e = env(&mut s.rng, "x");
        let p = send_initial(&mut s, &e);
        let Wire::Initial {
            ek, sealed_init, ..
        } = parse_wire(&p.payload).unwrap()
        else {
            panic!("Initial expected");
        };
        // Wrong recipient.
        assert_eq!(
            open_initial(&s.alice, &ek, &sealed_init),
            Err(CoreError::Crypto)
        );
        // Tampering with the seal or the ephemeral key (associated data).
        let mut bad = sealed_init.clone();
        bad[0] ^= 1;
        assert_eq!(open_initial(&s.bob, &ek, &bad), Err(CoreError::Crypto));
        let mut bad_ek = ek;
        bad_ek[0] ^= 1;
        assert!(open_initial(&s.bob, &bad_ek, &sealed_init).is_err());
        // Weak-order point: all-zero DH output rejected.
        assert_eq!(
            open_initial(&s.bob, &[0u8; 32], &sealed_init),
            Err(CoreError::Crypto)
        );
        assert_eq!(open_initial(&s.bob, &ek, &[]), Err(CoreError::Crypto));
    }

    #[test]
    fn seal_rejects_low_order_recipient_key() {
        let mut s = setup(4);
        let e = env(&mut s.rng, "x");
        let ad = s.sa.ad.clone();
        let snapshot = postcard::to_allocvec(&s.a).unwrap();
        let r = seal(
            &e,
            &mut s.a,
            &ad,
            Some((&s.init, &[0u8; 32])),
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

    #[test]
    fn short_text_tier_s() {
        let mut s = setup(8);
        let ad = s.sa.ad.clone();
        // Normal: Bob replies after having received the Initial.
        let e0 = env(&mut s.rng, "x");
        let p0 = send_initial(&mut s, &e0);
        let Wire::Initial { msg, .. } = parse_wire(&p0.payload).unwrap() else {
            panic!("Initial expected");
        };
        open(&msg, &mut s.b, &ad, NOW).unwrap();
        for (len, tier) in [(60, Tier::S), (120, Tier::M)] {
            let e = env(&mut s.rng, &"a".repeat(len));
            let p = seal(&e, &mut s.b, &ad, None, MB, NOW, &mut s.rng).unwrap();
            assert_eq!(p.tier, tier);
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
            sealed in proptest::collection::vec(any::<u8>(), 0..300),
        ) {
            let mut rng = ChaCha20Rng::seed_from_u64(0);
            let me = DeviceKeys::generate(&mut rng);
            prop_assert!(open_initial(&me, &ek, &sealed).is_err());
        }
    }
}
