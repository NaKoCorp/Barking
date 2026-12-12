//! The frank (spec §4.2): every envelope carries the sending device's
//! signature over a salted commitment to the message, so that the recipient
//! holds a proof any third party can check against the sender's card.
//!
//! ```text
//! engagement  = keyed_hash(derive_key(FRANK_COMMIT, salt),
//!                          device_id ‖ recipient fingerprint ‖ message_id ‖ sent_at LE ‖ body digest)
//! sig         = Ed25519(device signing key, FRANK ‖ engagement)
//! body digest = blake3(blake3(redacted body) ‖ blake3(reserved part))
//! ```
//!
//! The redacted body is the postcard of the `Body` in which each attachment
//! reference has its file key zeroed (`FileKey::zero`) and its waveform and
//! BlurHash preview removed (`None`); the reserved part is what was taken
//! out, in order (`postcard((key, waveform, blurhash))` per attachment). A
//! text's reserved part is empty. A report can so open an attachment's
//! description without its key (spec §2, decision 3).

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{Body, Envelope};
use crate::attachment::crypto::FileKey;
use crate::content::{
    ExtContent, KIND_ATTACHMENTS, KIND_MEDIA, KIND_SYNC_ATTACHMENTS, KIND_SYNC_MEDIA,
};
use crate::crypto::labels;
use crate::identity::{DeviceId, DeviceKeys, DevicePublic, Fingerprint};
use crate::media::{MediaRef, MediaSource};
use crate::{CoreError, Result};

/// Salt and signature of a frank: 80 bytes in postcard.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frank {
    pub salt: [u8; 16],
    #[serde(with = "crate::crypto::bytes64")]
    pub sig: [u8; 64],
}

impl Frank {
    /// All zeros: never verifies. Stands in where only the size counts
    /// (`fits_with`).
    pub const ZERO: Frank = Frank {
        salt: [0; 16],
        sig: [0; 64],
    };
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
            let taken = (a.key.0, a.waveform.take(), a.blurhash.take());
            let bytes = Zeroizing::new(
                postcard::to_allocvec(&taken).map_err(|_| CoreError::Malformed("body"))?,
            );
            reserved.extend_from_slice(&bytes);
            a.key = FileKey::zero();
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
    /// The frank of a message `device` sends to the identity `to` (my own
    /// fingerprint for one of my devices), with a fresh salt.
    pub fn sign(
        device: &DeviceKeys,
        to: &Fingerprint,
        message_id: &[u8; 16],
        sent_at: u64,
        body: &Body,
        rng: &mut impl rand_core::CryptoRng,
    ) -> Result<Frank> {
        let mut salt = [0u8; 16];
        rng.fill_bytes(&mut salt);
        let digest = redact(body)?.digest();
        let e = engagement(
            &salt,
            &device.public().id(),
            to,
            message_id,
            sent_at,
            &digest,
        );
        Ok(Frank {
            salt,
            sig: device.sign(labels::FRANK, &e),
        })
    }

    /// Was this frank made by the device `from` for a message to `to` with
    /// this identifier, date and body digest? Strict Ed25519 verification.
    pub fn verify(
        &self,
        from: &DevicePublic,
        to: &Fingerprint,
        message_id: &[u8; 16],
        sent_at: u64,
        body_digest: &[u8; 32],
    ) -> bool {
        let e = engagement(&self.salt, &from.id(), to, message_id, sent_at, body_digest);
        let Ok(key) = ed25519_dalek::VerifyingKey::from_bytes(&from.sig) else {
            return false;
        };
        let msg = crate::identity::root::labelled(labels::FRANK, &e);
        key.verify_strict(&msg, &ed25519_dalek::Signature::from_bytes(&self.sig))
            .is_ok()
    }
}

impl Envelope {
    /// A new envelope from `device` to the identity `to`, with a fresh ack
    /// secret and its frank.
    pub fn new(
        device: &DeviceKeys,
        to: &Fingerprint,
        sent_at: u64,
        message_id: [u8; 16],
        body: Body,
        rng: &mut impl rand_core::CryptoRng,
    ) -> Result<Envelope> {
        let ack_secret = crate::packet::ack::new_secret(rng);
        let frank = Frank::sign(device, to, &message_id, sent_at, &body, rng)?;
        Ok(Envelope {
            sent_at,
            ack_secret,
            message_id,
            body,
            frank,
        })
    }

    /// Does this envelope's frank verify as sent by the device `from` to the
    /// identity `to`?
    pub fn frank_verifies(&self, from: &DevicePublic, to: &Fingerprint) -> bool {
        let Ok(redacted) = redact(&self.body) else {
            return false;
        };
        self.frank
            .verify(from, to, &self.message_id, self.sent_at, &redacted.digest())
    }
}

/// What a recipient keeps of a received message to prove it later (spec
/// §4.2, `message_proofs`): the sealing device, the envelope's identifier
/// and date, the frank and the body as received (postcard).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    pub device: DeviceId,
    pub envelope_id: [u8; 16],
    pub sent_at: u64,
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
    /// The proof of `env`, received from the device `device`.
    pub fn of(env: &Envelope, device: DeviceId) -> Result<Proof> {
        Ok(Proof {
            device,
            envelope_id: env.message_id,
            sent_at: env.sent_at,
            frank: env.frank,
            body: postcard::to_allocvec(&env.body).map_err(|_| CoreError::Malformed("body"))?,
        })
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
            &self.envelope_id,
            self.sent_at,
            &redacted.digest(),
        )
    }
}
