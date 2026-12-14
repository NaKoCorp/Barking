//! The frank (spec §4.2): an envelope to a contact carries the sending
//! device's signature over a salted commitment to the message, so that the
//! recipient holds a proof any third party can check against the sender's
//! card. Envelopes between my own devices, and the few contents a contact
//! sends that are never shown ([`is_franked`]), carry none.
//!
//! ```text
//! salt        = derive_key(FRANK_SALT, message_id ‖ recipient device id)[..16]  (never sent)
//! engagement  = keyed_hash(derive_key(FRANK_COMMIT, salt),
//!                          device_id ‖ recipient fingerprint ‖ message_id ‖ sent_at LE ‖ body digest)
//! sig         = Ed25519(device signing key, FRANK ‖ engagement)
//! body digest = blake3(blake3(redacted body) ‖ blake3(reserved part))
//! ```
//!
//! The redacted body is the postcard of the `Body` in which each attachment
//! reference has its file key and plaintext hash zeroed (`FileKey::zero`,
//! `[0; 32]`) and its waveform and BlurHash preview removed (`None`); the
//! reserved part is what was taken out, in order
//! (`postcard((key, plain_hash, waveform, blurhash))` per attachment). A
//! text's reserved part is empty. A report can so open an attachment's
//! description without its key (spec §2, decision 3), nor a hash that would
//! confirm a guessed file.

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{Body, Envelope};
use crate::attachment::crypto::FileKey;
use crate::content::{
    ExtContent, KIND_ATTACHMENT_ASK, KIND_ATTACHMENT_RECEIVED, KIND_ATTACHMENT_RENEWED,
    KIND_ATTACHMENTS, KIND_BUNDLE_UPDATE, KIND_MEDIA, KIND_PADDING, KIND_REQUEST_ACCEPTED,
    KIND_SYNC_ATTACHMENTS, KIND_SYNC_MEDIA,
};
use crate::crypto::labels;
use crate::identity::{DeviceId, DeviceKeys, DevicePublic, Fingerprint};
use crate::media::{MediaRef, MediaSource};
use crate::{CoreError, Result};

/// The signature of a frank: 64 bytes in postcard (65 as the envelope's
/// `Some`). Its salt is derived, never sent ([`salt`]).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frank {
    #[serde(with = "crate::crypto::bytes64")]
    pub sig: [u8; 64],
}

impl Frank {
    /// All zeros: never verifies. Stands in where only the size counts
    /// (`fits_with`).
    pub const ZERO: Frank = Frank { sig: [0; 64] };
}

/// Contents a contact sends that are never shown and that no report can
/// use: they carry no frank. Padding, a key bundle, the replay list of an
/// accepted request, and the transfer notices of an attachment (whose
/// content stays bound to the franked message that announced it).
const UNFRANKED_KINDS: [u16; 6] = [
    KIND_PADDING,
    KIND_BUNDLE_UPDATE,
    KIND_REQUEST_ACCEPTED,
    KIND_ATTACHMENT_RECEIVED,
    KIND_ATTACHMENT_ASK,
    KIND_ATTACHMENT_RENEWED,
];

/// Does an envelope with `body` carry a frank? Never between my own
/// devices (`own`): nobody reports themselves. Toward a contact, always,
/// but for [`UNFRANKED_KINDS`]; a kind this version does not know is
/// franked (it may be shown).
pub fn is_franked(body: &Body, own: bool) -> bool {
    if own {
        return false;
    }
    !matches!(body, Body::Ext { kind, .. } if UNFRANKED_KINDS.contains(kind))
}

/// The salt of the frank of the message `message_id` to the device
/// `recipient`: secret as the identifier is (128 random bits inside the
/// encryption, disclosed only with the proof), distinct per device.
pub fn salt(message_id: &[u8; 16], recipient: &DeviceId) -> [u8; 16] {
    let mut material = [0u8; 32];
    material[..16].copy_from_slice(message_id);
    material[16..].copy_from_slice(&recipient.0);
    let key = blake3::derive_key(labels::FRANK_SALT, &material);
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&key[..16]);
    salt
}

impl core::fmt::Debug for Frank {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Frank(..)")
    }
}

/// The two parts of a body a frank commits to, separately.
pub struct Redacted {
    /// Postcard of the body with every attachment's key, waveform and
    /// preview taken out.
    pub body: Vec<u8>,
    /// What was taken out, in order; empty when nothing was.
    pub reserved: Zeroizing<Vec<u8>>,
}

impl Redacted {
    /// `blake3(reserved)`: what a report carries in place of the reserved
    /// part (spec §5.2, `reserved_digest`).
    pub fn reserved_digest(&self) -> [u8; 32] {
        *blake3::hash(&self.reserved).as_bytes()
    }

    /// The body digest the frank commits to.
    pub fn digest(&self) -> [u8; 32] {
        digest_of(&self.body, &self.reserved_digest())
    }
}

/// The body digest from a redacted body and the digest of its reserved
/// part: `blake3(blake3(redacted) ‖ reserved_digest)`.
pub fn digest_of(redacted: &[u8], reserved_digest: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(blake3::hash(redacted).as_bytes());
    h.update(reserved_digest);
    *h.finalize().as_bytes()
}

/// The redacted encoding and the reserved part of `body`. Only the kinds
/// that carry attachment references are redacted (`Media`, `SyncMedia`,
/// `Attachments`, `SyncAttachments`); their `kind` and `unknown` policy are
/// kept as received. Any other body, or one of those whose content does not
/// decode, is encoded whole: sender and recipient compute the same bytes
/// from the same `Body`.
pub fn redact(body: &Body) -> Result<Redacted> {
    let whole = |b: &Body| -> Result<Redacted> {
        Ok(Redacted {
            body: postcard::to_allocvec(b).map_err(|_| CoreError::Malformed("body"))?,
            reserved: Zeroizing::new(Vec::new()),
        })
    };
    let Body::Ext {
        kind,
        unknown,
        data,
    } = body
    else {
        return whole(body);
    };
    if ![
        KIND_MEDIA,
        KIND_SYNC_MEDIA,
        KIND_ATTACHMENTS,
        KIND_SYNC_ATTACHMENTS,
    ]
    .contains(kind)
    {
        return whole(body);
    }
    let Ok(Some(mut content)) = ExtContent::decode(*kind, data) else {
        return whole(body);
    };
    let mut reserved = Zeroizing::new(Vec::new());
    let refs: Vec<&mut MediaRef> = match &mut content {
        ExtContent::Media { media, .. } | ExtContent::SyncMedia { media, .. } => vec![media],
        ExtContent::Attachments { items, .. } | ExtContent::SyncAttachments { items, .. } => {
            items.iter_mut().collect()
        }
        _ => Vec::new(),
    };
    for media in refs {
        if let MediaSource::Attachment(a) = &mut media.source {
            let taken = (
                *a.key.as_bytes(),
                a.plain_hash,
                a.waveform.take(),
                a.blurhash.take(),
            );
            let bytes = Zeroizing::new(
                postcard::to_allocvec(&taken).map_err(|_| CoreError::Malformed("body"))?,
            );
            reserved.extend_from_slice(&bytes);
            a.key = FileKey::zero();
            a.plain_hash = [0; 32];
        }
    }
    let Body::Ext { data: redacted, .. } = content.to_body() else {
        return Err(CoreError::Malformed("body"));
    };
    let redacted = Body::Ext {
        kind: *kind,
        unknown: *unknown,
        data: redacted,
    };
    Ok(Redacted {
        body: postcard::to_allocvec(&redacted).map_err(|_| CoreError::Malformed("body"))?,
        reserved,
    })
}

/// The engagement a frank's signature covers.
fn engagement(
    salt: &[u8; 16],
    device: &DeviceId,
    to: &Fingerprint,
    message_id: &[u8; 16],
    sent_at: u64,
    body_digest: &[u8; 32],
) -> [u8; 32] {
    let key = blake3::derive_key(labels::FRANK_COMMIT, salt);
    let mut h = blake3::Hasher::new_keyed(&key);
    h.update(&device.0);
    h.update(&to.0);
    h.update(message_id);
    h.update(&sent_at.to_le_bytes());
    h.update(body_digest);
    *h.finalize().as_bytes()
}

impl Frank {
    /// The frank of a message `device` sends to the device `recipient` of
    /// the identity `to`. Deterministic: a resend carries the same.
    pub fn sign(
        device: &DeviceKeys,
        to: &Fingerprint,
        recipient: &DeviceId,
        message_id: &[u8; 16],
        sent_at: u64,
        body: &Body,
    ) -> Result<Frank> {
        let digest = redact(body)?.digest();
        let e = engagement(
            &salt(message_id, recipient),
            &device.public().id(),
            to,
            message_id,
            sent_at,
            &digest,
        );
        Ok(Frank {
            sig: device.sign(labels::FRANK, &e),
        })
    }

    /// Was this frank made by the device `from` for a message to `to` with
    /// this salt, identifier, date and body digest? Strict Ed25519
    /// verification.
    pub fn verify(
        &self,
        from: &DevicePublic,
        to: &Fingerprint,
        salt: &[u8; 16],
        message_id: &[u8; 16],
        sent_at: u64,
        body_digest: &[u8; 32],
    ) -> bool {
        let e = engagement(salt, &from.id(), to, message_id, sent_at, body_digest);
        let Ok(key) = ed25519_dalek::VerifyingKey::from_bytes(&from.sig) else {
            return false;
        };
        let msg = crate::identity::root::labelled(labels::FRANK, &e);
        key.verify_strict(&msg, &ed25519_dalek::Signature::from_bytes(&self.sig))
            .is_ok()
    }
}

/// The recipient of an envelope, as its frank names it.
#[derive(Clone, Copy, Debug)]
pub struct Recipient<'a> {
    /// The recipient's identity (mine for one of my devices).
    pub to: &'a Fingerprint,
    /// The recipient device.
    pub device: DeviceId,
    /// Sender and recipient are devices of the same identity.
    pub own: bool,
}

impl Envelope {
    /// A new envelope from `device` to `recipient`, with a fresh ack secret
    /// and its frank when [`is_franked`].
    pub fn new(
        device: &DeviceKeys,
        recipient: Recipient<'_>,
        sent_at: u64,
        message_id: [u8; 16],
        body: Body,
        rng: &mut impl rand_core::CryptoRng,
    ) -> Result<Envelope> {
        let ack_secret = crate::packet::ack::new_secret(rng);
        let frank = if is_franked(&body, recipient.own) {
            Some(Frank::sign(
                device,
                recipient.to,
                &recipient.device,
                &message_id,
                sent_at,
                &body,
            )?)
        } else {
            None
        };
        Ok(Envelope {
            sent_at,
            ack_secret,
            message_id,
            body,
            frank,
        })
    }

    /// Is this envelope franked as it must be ([`is_franked`]), and does its
    /// frank verify as sent by the device `from` to `recipient`? A frank
    /// where none belongs is refused as well: one encoding per content.
    pub fn frank_verifies(&self, from: &DevicePublic, recipient: Recipient<'_>) -> bool {
        match (&self.frank, is_franked(&self.body, recipient.own)) {
            (None, false) => true,
            (Some(frank), true) => {
                let Ok(redacted) = redact(&self.body) else {
                    return false;
                };
                frank.verify(
                    from,
                    recipient.to,
                    &salt(&self.message_id, &recipient.device),
                    &self.message_id,
                    self.sent_at,
                    &redacted.digest(),
                )
            }
            _ => false,
        }
    }
}

/// What a recipient keeps of a received message to prove it later (spec
/// §4.2, `message_proofs`): the sealing device, the envelope's identifier
/// and date, the frank's salt (derived for my device) and signature, and
/// the body as received (postcard).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    pub device: DeviceId,
    pub envelope_id: [u8; 16],
    pub sent_at: u64,
    pub salt: [u8; 16],
    pub frank: Frank,
    pub body: Vec<u8>,
}

impl core::fmt::Debug for Proof {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Proof")
            .field("sent_at", &self.sent_at)
            .field("body", &self.body.len())
            .finish_non_exhaustive()
    }
}

impl Proof {
    /// The proof of `env`, received by my device `me` from the device
    /// `device`; `None` for an envelope without a frank.
    pub fn of(env: &Envelope, device: DeviceId, me: &DeviceId) -> Result<Option<Proof>> {
        let Some(frank) = env.frank else {
            return Ok(None);
        };
        Ok(Some(Proof {
            device,
            envelope_id: env.message_id,
            sent_at: env.sent_at,
            salt: salt(&env.message_id, me),
            frank,
            body: postcard::to_allocvec(&env.body).map_err(|_| CoreError::Malformed("body"))?,
        }))
    }

    /// The body, decoded.
    pub fn decode_body(&self) -> Result<Body> {
        postcard::from_bytes(&self.body).map_err(|_| CoreError::Malformed("body"))
    }

    /// Does the proof verify for the device `from` (whose id it names) and
    /// the recipient `to`?
    pub fn verifies(&self, from: &DevicePublic, to: &Fingerprint) -> bool {
        if from.id() != self.device {
            return false;
        }
        let Ok(body) = self.decode_body() else {
            return false;
        };
        let Ok(redacted) = redact(&body) else {
            return false;
        };
        self.frank.verify(
            from,
            to,
            &self.salt,
            &self.envelope_id,
            self.sent_at,
            &redacted.digest(),
        )
    }
}
