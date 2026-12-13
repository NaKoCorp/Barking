//! The report file (anti-abuse spec §5): what a person sends NakoCorp to
//! show what a contact sent them, and its verification. Two operations:
//!
//! - [`build`]: from the proofs a recipient kept (`message_proofs`), the
//!   bodies redacted, sealed to the moderation key;
//! - [`open`]: unsealed with the moderation key, a verdict per item.
//!
//! ```text
//! Report     { version: 1, created_at, category, reporter: Fingerprint,
//!              reported: card (ContactCard::encode), devices: Vec<DeviceCertificate>,
//!              items: Vec<ReportItem>, invitation: Option<ReportItem> }
//! ReportItem { device_id, envelope_id, sent_at, salt, sig,
//!              redacted_body, reserved_digest }
//! ```
//!
//! Postcard, then sealed by [`crate::moderation::seal`]. An item carries the
//! redacted body and the digest of its reserved part (an attachment's key,
//! plaintext hash, waveform and preview): the frank verifies without them, so no key leaves
//! the phone. Caps: [`MAX_ITEMS`] messages, [`MAX_FILE_LEN`] bytes sealed.

use serde::{Deserialize, Serialize};

use crate::contact::ContactCard;
use crate::content::ExtContent;
use crate::envelope::{Body, Frank, Proof, digest_of, redact};
use crate::identity::{DeviceCertificate, DeviceId, Fingerprint};
use crate::media::{MediaRef, MediaSource};
use crate::moderation::{self, ModerationKey, PUBLIC_KEY_LEN};
use crate::{CoreError, Result};

/// Version of the plaintext format.
pub const VERSION: u8 = 1;
/// Messages a report may carry.
pub const MAX_ITEMS: usize = 100;
/// Size of a sealed report file: 512 KiB.
pub const MAX_FILE_LEN: usize = 512 * 1024;
/// Name of the file attached to the e-mail.
pub const FILE_NAME: &str = "signalement.barkingreport";

/// Why a person reports (the categories of the terms of use).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Category {
    /// Illegal content.
    Illegal,
    /// Harassment or threats.
    Harassment,
    /// Intimate images shared without consent.
    IntimateImages,
    Spam,
    Other,
}

/// A message as the report carries it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportItem {
    pub device_id: DeviceId,
    pub envelope_id: [u8; 16],
    pub sent_at: u64,
    pub salt: [u8; 16],
    #[serde(with = "crate::crypto::bytes64")]
    pub sig: [u8; 64],
    /// Postcard of the body with every attachment's key, waveform and
    /// preview taken out (`envelope::redact`).
    pub redacted_body: Vec<u8>,
    /// `blake3` of what was taken out.
    pub reserved_digest: [u8; 32],
}

impl core::fmt::Debug for ReportItem {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ReportItem")
            .field("sent_at", &self.sent_at)
            .field("redacted_body", &self.redacted_body.len())
            .finish_non_exhaustive()
    }
}

impl ReportItem {
    /// The item of a kept proof: its body redacted.
    pub fn of(proof: &Proof) -> Result<ReportItem> {
        let redacted = redact(&proof.decode_body()?)?;
        Ok(ReportItem {
            device_id: proof.device,
            envelope_id: proof.envelope_id,
            sent_at: proof.sent_at,
            salt: proof.salt,
            sig: proof.frank.sig,
            reserved_digest: redacted.reserved_digest(),
            redacted_body: redacted.body,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Report {
    version: u8,
    created_at: u64,
    category: Category,
    reporter: Fingerprint,
    /// `ContactCard::encode`.
    reported: Vec<u8>,
    devices: Vec<DeviceCertificate>,
    items: Vec<ReportItem>,
    invitation: Option<ReportItem>,
}

/// What a report is built from: read from the store by
/// `Core::build_report` and `Core::build_request_report`.
pub struct Selection {
    pub created_at: u64,
    pub category: Category,
    /// My fingerprint: the recipient every frank names.
    pub reporter: Fingerprint,
    /// The reported identity's card (a contact's, or a requester's).
    pub reported: ContactCard,
    /// The certificate of every device that sealed a proof, kept even
    /// after the device left the card (`proof_devices`).
    pub devices: Vec<DeviceCertificate>,
    pub proofs: Vec<Proof>,
    /// The held invitation of a contact request.
    pub invitation: Option<Proof>,
}

/// The sealed report file of `selection`, for the moderation key `public`.
/// More than [`MAX_ITEMS`] messages, or a sealed file over
/// [`MAX_FILE_LEN`]: `TooLarge`.
pub fn build(
    selection: Selection,
    public: &[u8; PUBLIC_KEY_LEN],
    rng: &mut impl rand_core::CryptoRng,
) -> Result<Vec<u8>> {
    if selection.proofs.len() > MAX_ITEMS {
        return Err(CoreError::TooLarge);
    }
    let items = selection
        .proofs
        .iter()
        .map(ReportItem::of)
        .collect::<Result<Vec<_>>>()?;
    let invitation = selection
        .invitation
        .as_ref()
        .map(ReportItem::of)
        .transpose()?;
    // One certificate per device an item names.
    let mut devices: Vec<DeviceCertificate> = Vec::new();
    for item in items.iter().chain(invitation.iter()) {
        if devices.iter().any(|c| c.device.id() == item.device_id) {
            continue;
        }
        let cert = selection
            .devices
            .iter()
            .chain(selection.reported.devices.certs.iter())
            .find(|c| c.device.id() == item.device_id);
        if let Some(cert) = cert {
            devices.push(cert.clone());
        }
    }
    let report = Report {
        version: VERSION,
        created_at: selection.created_at,
        category: selection.category,
        reporter: selection.reporter,
        reported: selection.reported.encode(),
        devices,
        items,
        invitation,
    };
    let plain = zeroize::Zeroizing::new(
        postcard::to_allocvec(&report).map_err(|_| CoreError::Malformed("report"))?,
    );
    let sealed = moderation::seal(public, &plain, rng)?;
    if sealed.len() > MAX_FILE_LEN {
        return Err(CoreError::TooLarge);
    }
    Ok(sealed)
}

/// Why an item does not verify.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unverified {
    /// No certificate of the report, nor of the card, names its device.
    UnknownDevice,
    /// The device's certificate is of another identity than the reported.
    OtherIdentity,
    /// The device's certificate does not verify.
    Certificate,
    /// The frank does not match this text, date, device and recipient.
    Signature,
}

impl Unverified {
    /// One line, for the CLI.
    pub fn reason(self) -> &'static str {
        match self {
            Unverified::UnknownDevice => "unknown device",
            Unverified::OtherIdentity => "device of another identity",
            Unverified::Certificate => "device certificate does not verify",
            Unverified::Signature => "frank does not match the content, date, device or recipient",
        }
    }
}

/// An attachment or a provider media, without any key.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ShownMedia {
    Attachment {
        /// Raw `MediaKind`.
        kind: u8,
        mime: String,
        size: u64,
        duration_ms: Option<u32>,
        file_name: Option<String>,
    },
    /// A media at a provider (a GIF, for instance): its identifier there.
    Provider {
        kind: u8,
        provider: u8,
        id: String,
    },
    Unknown {
        kind: u8,
    },
}

/// What an item shows, as the recipient saw it, keys excepted.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Shown {
    /// A text, a reply, a caption.
    pub text: Option<String>,
    /// A reaction's emoji.
    pub emojis: Vec<String>,
    pub media: Vec<ShownMedia>,
    /// A contact request (an invitation).
    pub request: bool,
    /// The kind of an extension this version does not describe.
    pub other_kind: Option<u16>,
}

fn shown_media(m: &MediaRef) -> ShownMedia {
    match &m.source {
        MediaSource::Attachment(a) => ShownMedia::Attachment {
            kind: m.kind,
            mime: a.mime.clone(),
            size: a.size,
            duration_ms: a.duration_ms,
            file_name: a.file_name.clone(),
        },
        MediaSource::Provider { provider, id } => ShownMedia::Provider {
            kind: m.kind,
            provider: *provider,
            id: id.clone(),
        },
        MediaSource::Unknown { .. } => ShownMedia::Unknown { kind: m.kind },
    }
}

/// What `body` shows. Keys are never part of it: a redacted body has none,
/// and a whole one keeps them out of [`Shown`].
pub fn describe(body: &Body) -> Shown {
    let mut s = Shown::default();
    let (kind, data) = match body {
        Body::Text(t) => {
            s.text = Some(t.clone());
            return s;
        }
        Body::Ext { kind, data, .. } => (*kind, data),
        _ => return s,
    };
    match ExtContent::decode(kind, data) {
        Ok(Some(ExtContent::Reply { text, .. } | ExtContent::Message { text, .. })) => {
            s.text = Some(text);
        }
        Ok(Some(ExtContent::Reaction { emojis, .. })) => s.emojis = emojis,
        Ok(Some(ExtContent::Media { media, .. })) => s.media.push(shown_media(&media)),
        Ok(Some(ExtContent::Attachments { items, caption, .. })) => {
            if !caption.is_empty() {
                s.text = Some(caption);
            }
            s.media = items.iter().map(shown_media).collect();
        }
        Ok(Some(ExtContent::ContactRequest { .. } | ExtContent::ContactRequestCard { .. })) => {
            s.request = true;
        }
        _ => s.other_kind = Some(kind),
    }
    s
}

/// An item of an opened report.
#[derive(Clone, Debug)]
pub struct OpenedItem {
    pub device_id: DeviceId,
    /// The device's name, from its certificate.
    pub device_name: Option<String>,
    pub sent_at: u64,
    pub verdict: core::result::Result<(), Unverified>,
    /// `None` when the redacted body does not decode.
    pub shown: Option<Shown>,
}

/// A report, opened and checked.
#[derive(Clone, Debug)]
pub struct Opened {
    pub created_at: u64,
    pub category: Category,
    pub reporter: Fingerprint,
    pub reported: ContactCard,
    pub items: Vec<OpenedItem>,
    pub invitation: Option<OpenedItem>,
    /// The reported identity's entry in the moderation bulletin.
    pub exclusion_entry: [u8; 32],
}

impl Opened {
    pub fn reported_fingerprint(&self) -> Fingerprint {
        self.reported.fingerprint()
    }
}

/// Opens a report file with the moderation key and checks each item:
/// its device's certificate (kept in the report, or listed on the card),
/// of the reported identity, then the frank against the reporter's
/// fingerprint. Fails closed: a file over [`MAX_FILE_LEN`] (`TooLarge`),
/// a wrong key or an altered file (`Crypto`), another version, trailing
/// bytes, too many items or a card that does not verify (`Malformed`).
pub fn open(sealed: &[u8], key: &ModerationKey) -> Result<Opened> {
    if sealed.len() > MAX_FILE_LEN {
        return Err(CoreError::TooLarge);
    }
    let plain = key.open(sealed)?;
    let report: Report = match postcard::take_from_bytes(&plain) {
        Ok((r, [])) => r,
        _ => return Err(CoreError::Malformed("report")),
    };
    if report.version != VERSION {
        return Err(CoreError::Malformed("report version"));
    }
    if report.items.len() > MAX_ITEMS {
        return Err(CoreError::TooLarge);
    }
    let reported =
        ContactCard::decode(&report.reported).map_err(|_| CoreError::Malformed("reported card"))?;
    reported
        .verify()
        .map_err(|_| CoreError::Malformed("reported card"))?;
    let check = |item: &ReportItem| -> OpenedItem {
        let cert = report
            .devices
            .iter()
            .chain(reported.devices.certs.iter())
            .find(|c| c.device.id() == item.device_id);
        let verdict = match cert {
            None => Err(Unverified::UnknownDevice),
            Some(c) if c.root != reported.devices.root => Err(Unverified::OtherIdentity),
            Some(c) if c.verify().is_err() => Err(Unverified::Certificate),
            Some(c) => {
                let digest = digest_of(&item.redacted_body, &item.reserved_digest);
                let frank = Frank { sig: item.sig };
                if frank.verify(
                    &c.device,
                    &report.reporter,
                    &item.salt,
                    &item.envelope_id,
                    item.sent_at,
                    &digest,
                ) {
                    Ok(())
                } else {
                    Err(Unverified::Signature)
                }
            }
        };
        OpenedItem {
            device_id: item.device_id,
            device_name: cert.map(|c| c.name.clone()),
            sent_at: item.sent_at,
            verdict,
            shown: postcard::from_bytes::<Body>(&item.redacted_body)
                .ok()
                .map(|b| describe(&b)),
        }
    };
    let items = report.items.iter().map(check).collect();
    let invitation = report.invitation.as_ref().map(check);
    Ok(Opened {
        created_at: report.created_at,
        category: report.category,
        reporter: report.reporter,
        exclusion_entry: moderation::exclusion_entry(&reported.fingerprint()),
        reported,
        items,
        invitation,
    })
}
