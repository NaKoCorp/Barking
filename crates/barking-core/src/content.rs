//! Contents carried by `Body::Ext`: replies, reactions, deletions synced
//! to my other devices, and ephemeral messages.
//!
//! `Body::Ext { kind, unknown, data }` is the extensible envelope: `data` is
//! the postcard of the kind's fields. A receiver that does not know a kind
//! applies the `unknown` policy chosen by the sender instead of refusing the
//! packet.

use core::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::attachment::crypto::{chunk_count, padded_size};
use crate::attachment::{HOLDERS, MAX_ALBUM, MAX_ATTACHMENT_BYTES, clean_file_name};
use crate::contact::ContactCard;
use crate::emoji;
use crate::envelope::{Body, MAX_TEXT_LEN};
use crate::handshake::VersionedBundle;
use crate::identity::{Fingerprint, RescueCert};
use crate::media::{
    HolderNode, MAX_MEDIA_ID_LEN, MediaKind, MediaProviderId, MediaRef, MediaSettings, MediaSource,
};
use crate::store::MessageId;
use crate::{CoreError, Result};

/// Kind number of [`ExtContent::Reply`].
pub const KIND_REPLY: u16 = 1;
/// Kind number of [`ExtContent::SyncReply`].
pub const KIND_SYNC_REPLY: u16 = 2;
/// Kind number of [`ExtContent::Reaction`].
pub const KIND_REACTION: u16 = 3;
/// Kind number of [`ExtContent::SyncReaction`].
pub const KIND_SYNC_REACTION: u16 = 4;
/// Kind number of [`ExtContent::SyncDelete`].
pub const KIND_SYNC_DELETE: u16 = 5;
/// Kind number of [`ExtContent::Message`].
pub const KIND_MESSAGE: u16 = 6;
/// Kind number of [`ExtContent::SyncMessage`].
pub const KIND_SYNC_MESSAGE: u16 = 7;
/// Kind number of [`ExtContent::SyncSeen`].
pub const KIND_SYNC_SEEN: u16 = 8;
/// Kind number of [`ExtContent::ContactRequest`].
pub const KIND_CONTACT_REQUEST: u16 = 9;
/// Kind number of [`ExtContent::RequestAccepted`].
pub const KIND_REQUEST_ACCEPTED: u16 = 10;
/// Kind number of [`ExtContent::SyncInvite`].
pub const KIND_SYNC_INVITE: u16 = 11;
/// Kind number of [`ExtContent::SyncRefused`].
pub const KIND_SYNC_REFUSED: u16 = 12;
// Kinds 13 to 15 belonged to the retired GIF contents and are never reused.
/// Kind number of [`ExtContent::RescueKey`].
pub const KIND_RESCUE_KEY: u16 = 16;
/// Kind number of [`ExtContent::Rescue`].
pub const KIND_RESCUE: u16 = 17;
/// Kind number of [`ExtContent::SyncRescue`].
pub const KIND_SYNC_RESCUE: u16 = 18;
/// Kind number of [`ExtContent::SyncBackup`].
pub const KIND_SYNC_BACKUP: u16 = 19;
/// Kind number of [`ExtContent::Media`].
pub const KIND_MEDIA: u16 = 20;
/// Kind number of [`ExtContent::SyncMedia`].
pub const KIND_SYNC_MEDIA: u16 = 21;
/// Kind number of [`ExtContent::SyncMediaSettings`].
pub const KIND_SYNC_MEDIA_SETTINGS: u16 = 22;
/// Kind number of [`ExtContent::BundleUpdate`].
pub const KIND_BUNDLE_UPDATE: u16 = 23;
/// Kind number of [`ExtContent::ContactRequestCard`].
pub const KIND_CONTACT_REQUEST_CARD: u16 = 24;
/// Kind number of [`ExtContent::Padding`].
pub const KIND_PADDING: u16 = 25;
/// Kind number of [`ExtContent::Attachments`].
pub const KIND_ATTACHMENTS: u16 = 26;
/// Kind number of [`ExtContent::SyncAttachments`].
pub const KIND_SYNC_ATTACHMENTS: u16 = 27;
/// Kind number of [`ExtContent::AttachmentReceived`].
pub const KIND_ATTACHMENT_RECEIVED: u16 = 28;
/// Kind number of [`ExtContent::AttachmentAsk`].
pub const KIND_ATTACHMENT_ASK: u16 = 29;
/// Kind number of [`ExtContent::AttachmentRenewed`].
pub const KIND_ATTACHMENT_RENEWED: u16 = 30;
/// Kind number of [`ExtContent::SyncInviteState`].
pub const KIND_SYNC_INVITE_STATE: u16 = 31;

/// Longest MIME type of an attachment, in bytes.
pub const MAX_MIME_LEN: usize = 64;
/// Longest file name of an attachment, in bytes.
pub const MAX_FILE_NAME_LEN: usize = 255;
/// Longest BlurHash of an attachment, in bytes.
pub const MAX_BLURHASH_LEN: usize = 64;
/// Longest voice message: 30 minutes, in milliseconds.
pub const MAX_VOICE_MS: u32 = 1_800_000;
/// Longest video a reference may announce: 24 hours, in milliseconds (a
/// 200 MiB video is far shorter; the bound only refuses nonsense).
pub const MAX_VIDEO_MS: u32 = 86_400_000;

/// The fingerprint of a card that a first packet announces and the
/// `ContactRequestCard` that follows must match: BLAKE3 of
/// `card.encode()` (spec, "Tailles").
pub fn card_hash(card: &ContactCard) -> [u8; 32] {
    *blake3::hash(&card.encode()).as_bytes()
}

/// Most messages a [`ExtContent::Rescue`] carries.
pub const MAX_RESCUED: usize = 4;
/// Most rescues sent to a contact without an answer before I stop.
pub const MAX_UNANSWERED_RESCUES: u8 = 2;

/// Shortest ephemeral delay: one minute.
pub const MIN_TTL_SECS: u32 = 60;
/// Longest ephemeral delay: seven days.
pub const MAX_TTL_SECS: u32 = 604_800;
/// An ephemeral never shown on a device is erased this long after it was
/// inserted there (seven days).
pub const UNSEEN_CEILING_SECS: u64 = 604_800;

/// Most identifiers in one `SyncDelete`: 32 × 16 bytes keep it in tier M
/// (1 024 bytes). A larger deletion goes in several packets.
pub const MAX_SYNC_DELETE_IDS: usize = 32;

/// Most entries in one `SyncSeen`: each takes 49 bytes plus its date (5
/// bytes today, 10 at most: identifier, contact, date), and 14 keep the
/// packet in tier M (1 024 bytes) whatever the dates; it goes to my own
/// devices only, so it carries no frank (`sync_seen_cap_fits_tier_m`).
/// More go in several packets.
pub const MAX_SYNC_SEEN: usize = 14;

/// Most messages replayed in one `RequestAccepted`.
pub const MAX_REPLAYED: usize = 4;

/// What a receiver does with a kind it does not know.
///
/// A future kind must never be dangerous to ignore: `Ignore` means that
/// dropping the content silently loses nothing the user must see, and a kind
/// for which that is false must use `ShowUpdate`.
///
/// On the wire: one raw byte (`0` Ignore, `1` ShowUpdate), inside the frozen
/// `Body::Ext`. A value this version does not know (a policy added later)
/// reads as `Later`, handled as `ShowUpdate`, never as an error: the
/// envelope still decodes and the user is asked to update rather than
/// losing the content silently.
/// A kind never gains fields: new fields need a new kind (`ExtContent`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnknownPolicy {
    /// Acknowledge and drop silently.
    Ignore,
    /// Show a placeholder asking the user to update the app.
    ShowUpdate,
    /// A policy of a later version, kept as received so that the body
    /// re-encodes to the bytes its frank commits to (spec §4.2); handled as
    /// `ShowUpdate`.
    Later(u8),
}

impl UnknownPolicy {
    /// Whether a kind this version does not know shows a placeholder: any
    /// policy but `Ignore`.
    #[must_use]
    pub fn shows_update(self) -> bool {
        self != UnknownPolicy::Ignore
    }
}

impl UnknownPolicy {
    const IGNORE: u8 = 0;
    const SHOW_UPDATE: u8 = 1;
}

impl Serialize for UnknownPolicy {
    fn serialize<S: serde::Serializer>(&self, s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_u8(match self {
            UnknownPolicy::Ignore => Self::IGNORE,
            UnknownPolicy::ShowUpdate => Self::SHOW_UPDATE,
            UnknownPolicy::Later(b) => *b,
        })
    }
}

impl<'de> Deserialize<'de> for UnknownPolicy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> core::result::Result<Self, D::Error> {
        Ok(match u8::deserialize(d)? {
            Self::IGNORE => UnknownPolicy::Ignore,
            Self::SHOW_UPDATE => UnknownPolicy::ShowUpdate,
            later => UnknownPolicy::Later(later),
        })
    }
}

/// Reference to a message, never its text (a message deleted here never comes
/// back through a quote).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct MessageRef {
    /// Envelope identifier of the message, chosen by its sender.
    pub id: [u8; 16],
    /// The message was written by the account that sealed this packet.
    pub by_sender: bool,
}

impl MessageRef {
    /// Stored identifier of the referenced message, in the conversation with
    /// `contact`. `sealer_is_me`: the packet carrying the reference was
    /// sealed by my account.
    #[must_use]
    pub fn resolve(&self, sealer_is_me: bool, contact: &Fingerprint) -> MessageId {
        if self.by_sender == sealer_is_me {
            MessageId(self.id)
        } else {
            MessageId::incoming(contact, &self.id)
        }
    }
}

/// One ephemeral message shown on one of my devices (`SyncSeen`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SeenEntry {
    /// Stored identifier of the message, the same on all my devices.
    pub id: MessageId,
    /// The conversation it belongs to: a block or a removal of this contact
    /// drops the entries still waiting for their message (`pending_seen`).
    pub contact: Fingerprint,
    /// When it was first shown, on the sealer's clock.
    pub at: u64,
}

/// A known content of `Body::Ext`.
///
/// A kind never gains fields: its `data` is parsed with no trailing byte
/// allowed (`parse`), so an older reader would refuse the longer form. New
/// fields need a new kind.
// `RescueKey` holds its certificate inline, as the plan specifies.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq, Eq)]
pub enum ExtContent {
    /// Text answering `reply_to` (kind 1).
    Reply { text: String, reply_to: MessageRef },
    /// Copy of a reply I sent to `to` from another of my devices (kind 2).
    SyncReply {
        to: Fingerprint,
        text: String,
        reply_to: MessageRef,
    },
    /// The whole set of emoji the sender holds on `target` (kind 3).
    Reaction {
        target: MessageRef,
        emojis: Vec<String>,
    },
    /// Copy of a reaction I sent to `to` from another of my devices (kind 4).
    SyncReaction {
        to: Fingerprint,
        target: MessageRef,
        emojis: Vec<String>,
    },
    /// Messages I deleted on another of my devices (kind 5): 1 to
    /// [`MAX_SYNC_DELETE_IDS`] identifiers, the same on all my devices.
    SyncDelete { ids: Vec<MessageId> },
    /// A text, answering `reply_to` or not, erased `ttl_secs` after it is
    /// seen when that is set (kind 6). Only ephemeral sends use it: plain
    /// texts and replies keep `Text` and `Reply`.
    Message {
        text: String,
        reply_to: Option<MessageRef>,
        ttl_secs: Option<u32>,
    },
    /// Copy of a `Message` I sent to `to` from another of my devices
    /// (kind 7).
    SyncMessage {
        to: Fingerprint,
        text: String,
        reply_to: Option<MessageRef>,
        ttl_secs: Option<u32>,
    },
    /// Ephemeral messages shown on another of my devices (kind 8): 1 to
    /// [`MAX_SYNC_SEEN`] entries.
    SyncSeen { seen: Vec<SeenEntry> },
    /// A contact request, sent to someone who has not accepted me yet
    /// (kind 9): the hash (`card_hash`) of my card, which follows in the
    /// next packet of the same session (`ContactRequestCard`).
    ContactRequest { card_hash: [u8; 32] },
    /// The request I received was accepted (kind 10): 0 to [`MAX_REPLAYED`]
    /// identifiers of the messages sent while it was pending, replayed.
    RequestAccepted { replayed: Vec<MessageId> },
    /// An invitation I sent to `to` at `at`, copied to my other devices
    /// (kind 11).
    SyncInvite { to: Fingerprint, at: u64 },
    /// A request from `fp` that I refused at `at` on another of my devices
    /// (kind 12).
    SyncRefused { fp: Fingerprint, at: u64 },
    /// The state of my invitation to `to`, sent at `at`, copied to my other
    /// devices (kind 31): `accepted` is when one of my devices learned
    /// that it was accepted, `None` for an invitation that forgot an earlier
    /// acceptance (sent again in new sessions). A device that does not know
    /// the kind ignores it.
    SyncInviteState {
        to: Fingerprint,
        at: u64,
        accepted: Option<u64>,
    },
    /// My rescue certificate, handed to a contact (kind 16).
    RescueKey { cert: RescueCert },
    /// A rescue packet (kind 17): the hash (`card_hash`) of my card, which
    /// follows in the session as a `ContactRequestCard`, and 0 to
    /// [`MAX_RESCUED`] messages the recipient may not have received. The
    /// first packet of a rescue copy carries none; the last, after the card,
    /// carries them.
    Rescue {
        card_hash: [u8; 32],
        messages: Vec<RescuedMessage>,
    },
    /// A rescue I sent to `to` at `at`, with `unanswered` rescues sent since
    /// their last answer, copied to my other devices (kind 18).
    SyncRescue {
        to: Fingerprint,
        at: u64,
        unanswered: u8,
    },
    /// The state of my contacts backup, copied to my other devices
    /// (kind 19).
    SyncBackup(BackupSync),
    /// A media (GIF, sticker, clip, meme), answering `reply_to` or not,
    /// erased `ttl_secs` after it is seen when that is set (kind 20).
    Media {
        media: MediaRef,
        reply_to: Option<MessageRef>,
        ttl_secs: Option<u32>,
    },
    /// Copy of a `Media` I sent to `to` from another of my devices
    /// (kind 21).
    SyncMedia {
        to: Fingerprint,
        media: MediaRef,
        reply_to: Option<MessageRef>,
        ttl_secs: Option<u32>,
    },
    /// My media settings as of `at`, copied to my other devices (kind 22).
    SyncMediaSettings { settings: MediaSettings, at: u64 },
    /// The card announced by the first packet of an invitation or of a
    /// rescue copy (kind 24), in the next packet of the same session.
    ContactRequestCard { card: Box<ContactCard> },
    /// Nothing (kind 25), ignored by the receiver: the last packet of an
    /// invitation, so that it is as many packets as a rescue copy, and the
    /// small first packet of a session whose first content travels as the
    /// `Normal` that follows it (spec, "Tailles").
    Padding,
    /// The sender device's new key bundle (kind 23, spec §5.6): taken in
    /// by `observe_bundle` only, from that very device.
    BundleUpdate { bundle: Box<VersionedBundle> },
    /// 1 to [`MAX_ALBUM`] attachments with a caption, answering `reply_to`
    /// or not, erased `ttl_secs` after they are seen when that is set
    /// (kind 26).
    Attachments {
        items: Vec<MediaRef>,
        caption: String,
        reply_to: Option<MessageRef>,
        ttl_secs: Option<u32>,
    },
    /// Copy of an `Attachments` I sent to `to` from another of my devices
    /// (kind 27).
    SyncAttachments {
        to: Fingerprint,
        items: Vec<MediaRef>,
        caption: String,
        reply_to: Option<MessageRef>,
        ttl_secs: Option<u32>,
    },
    /// Attachments this device downloaded whole (kind 28): 1 to
    /// [`MAX_ALBUM`] wire identifiers (`attachment::crypto::wire_id`).
    AttachmentReceived { ids: Vec<[u8; 16]> },
    /// "Ask again": the recipient asks the sender to upload attachment `id`
    /// again (kind 29).
    AttachmentAsk { id: [u8; 16] },
    /// Attachment `id` was uploaded again, to `holders` until `expires_at`
    /// (kind 30).
    AttachmentRenewed {
        id: [u8; 16],
        holders: Vec<HolderNode>,
        expires_at: u64,
    },
}

/// Body of a [`RescuedMessage`]: only plain text or a reply, never
/// ephemeral.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum RescuedBody {
    /// A text message.
    Text(String),
    /// A text message answering `reply_to`.
    Reply { text: String, reply_to: MessageRef },
}

/// A message copied into a rescue packet.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RescuedMessage {
    /// Envelope identifier of the original message.
    pub id: MessageId,
    /// When it was sent, in seconds since the epoch.
    pub sent_at: u64,
    /// What it said.
    pub body: RescuedBody,
}

/// State of the contacts backup, as of `at`, copied to my other devices.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BackupSync {
    /// The backup is on.
    pub enabled: bool,
    /// When this state was written.
    pub at: u64,
    /// When the backup block was last stored on a node. With the backup off:
    /// an erase is pending, whose end counts from it.
    pub last_written: Option<u64>,
    /// Nodes holding the block: with the backup off, those that still have to
    /// take the deletion (empty with a date: not known yet).
    pub nodes: Vec<String>,
    /// Size tier of the last block, in bytes.
    pub size_bucket: u32,
    /// Code of the last failure, if any.
    pub last_error: Option<u8>,
    /// The seq of the last write or deletion of the slot: a device that
    /// becomes admin continues above it.
    pub seq: u64,
    /// Root signature (label `BACKUP_SYNC`) over `signed_bytes`: only a
    /// device that holds the root can change the backup state, so a linked
    /// device cannot turn the backup on or off for the account.
    pub sig: [u8; 64],
}

impl BackupSync {
    /// What the root signs: every field but `sig`, postcard-encoded.
    pub fn signed_bytes(&self) -> Vec<u8> {
        encode(&(
            self.enabled,
            self.at,
            self.last_written,
            &self.nodes,
            self.size_bucket,
            self.last_error,
            self.seq,
        ))
    }
}

impl fmt::Debug for ExtContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Sizes only: no text, no emoji, no identifier.
        match self {
            ExtContent::Reply { text, .. } => write!(f, "Reply(<{} bytes>)", text.len()),
            ExtContent::SyncReply { text, .. } => write!(f, "SyncReply(<{} bytes>)", text.len()),
            ExtContent::Reaction { emojis, .. } => write!(f, "Reaction(<{} emoji>)", emojis.len()),
            ExtContent::SyncReaction { emojis, .. } => {
                write!(f, "SyncReaction(<{} emoji>)", emojis.len())
            }
            ExtContent::SyncDelete { ids } => write!(f, "SyncDelete(<{} ids>)", ids.len()),
            ExtContent::Message { text, .. } => write!(f, "Message(<{} bytes>)", text.len()),
            ExtContent::SyncMessage { text, .. } => {
                write!(f, "SyncMessage(<{} bytes>)", text.len())
            }
            ExtContent::SyncSeen { seen } => write!(f, "SyncSeen(<{} entries>)", seen.len()),
            ExtContent::ContactRequest { .. } => write!(f, "ContactRequest"),
            ExtContent::Padding => write!(f, "Padding"),
            ExtContent::BundleUpdate { bundle } => write!(f, "BundleUpdate(gen {})", bundle.r#gen),
            ExtContent::ContactRequestCard { card } => write!(
                f,
                "ContactRequestCard(<{} devices>)",
                card.devices.certs.len()
            ),
            ExtContent::RequestAccepted { replayed } => {
                write!(f, "RequestAccepted(<{} ids>)", replayed.len())
            }
            ExtContent::SyncInvite { .. } => write!(f, "SyncInvite"),
            ExtContent::SyncRefused { .. } => write!(f, "SyncRefused"),
            ExtContent::SyncInviteState { .. } => write!(f, "SyncInviteState"),
            ExtContent::RescueKey { .. } => write!(f, "RescueKey"),
            ExtContent::Rescue { messages, .. } => {
                write!(f, "Rescue(<{} messages>)", messages.len())
            }
            ExtContent::SyncRescue { .. } => write!(f, "SyncRescue"),
            ExtContent::SyncBackup(sync) => {
                write!(f, "SyncBackup(<{} nodes>)", sync.nodes.len())
            }
            ExtContent::Media { media, .. } => {
                write!(f, "Media(<{}x{}>)", media.width, media.height)
            }
            ExtContent::SyncMedia { media, .. } => {
                write!(f, "SyncMedia(<{}x{}>)", media.width, media.height)
            }
            ExtContent::SyncMediaSettings { settings, .. } => {
                write!(
                    f,
                    "SyncMediaSettings(<{} providers>)",
                    settings.enabled.len()
                )
            }
            ExtContent::Attachments { items, .. } => {
                write!(f, "Attachments(<{} items>)", items.len())
            }
            ExtContent::SyncAttachments { items, .. } => {
                write!(f, "SyncAttachments(<{} items>)", items.len())
            }
            ExtContent::AttachmentReceived { ids } => {
                write!(f, "AttachmentReceived(<{} ids>)", ids.len())
            }
            ExtContent::AttachmentAsk { .. } => write!(f, "AttachmentAsk"),
            ExtContent::AttachmentRenewed { holders, .. } => {
                write!(f, "AttachmentRenewed(<{} holders>)", holders.len())
            }
        }
    }
}

/// Postcard of `value`, which cannot fail for these types (strings, byte
/// arrays and vectors serialized to memory).
fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    postcard::to_allocvec(value).unwrap_or_default()
}

fn parse<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    let (value, rest) =
        postcard::take_from_bytes(data).map_err(|_| CoreError::Malformed("extension content"))?;
    if !rest.is_empty() {
        return Err(CoreError::Malformed("extra bytes in the extension content"));
    }
    Ok(value)
}

/// Each emoji of `emojis` in its canonical spelling.
fn canonical(emojis: &[String]) -> Vec<String> {
    emojis.iter().map(|e| emoji::canonical(e)).collect()
}

/// A media reference with a kind other than 0, neither an attachment kind
/// nor an attachment source (those travel in `Attachments`), and, for a provider source, a provider number
/// other than 0 and an identifier of 1 to [`MAX_MEDIA_ID_LEN`] printable
/// ASCII bytes; Klipy's are `[A-Za-z0-9-]`. An unknown kind or source is
/// kept.
pub(crate) fn check_media(media: &MediaRef) -> Result<()> {
    if media.kind == 0 || MediaKind::from_u8(media.kind).is_some_and(MediaKind::is_attachment) {
        return Err(CoreError::Malformed("media kind"));
    }
    let (provider, id) = match &media.source {
        MediaSource::Provider { provider, id } => (provider, id),
        MediaSource::Attachment(_) => return Err(CoreError::Malformed("attachment as media")),
        MediaSource::Unknown { .. } => return Ok(()),
    };
    if *provider == 0 {
        return Err(CoreError::Malformed("media provider"));
    }
    if id.is_empty() || id.len() > MAX_MEDIA_ID_LEN {
        return Err(CoreError::Malformed("media identifier length"));
    }
    if !id.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err(CoreError::Malformed("media identifier"));
    }
    if MediaProviderId::from_u8(*provider) == Some(MediaProviderId::Klipy)
        && !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(CoreError::Malformed("Klipy media identifier"));
    }
    Ok(())
}

/// An attachment reference (spec partie B, "Référence dans le message"):
/// an attachment kind and source; a size of at most
/// [`MAX_ATTACHMENT_BYTES`] with the padded size and chunk count it gives;
/// valid holders ([`check_holders`]); a MIME type of 1 to [`MAX_MIME_LEN`]
/// printable ASCII bytes; a file name (files only) already clean
/// ([`clean_file_name`] gives it back unchanged: no control, bidi or
/// invisible character, no `/` nor `\`, not `.` nor `..`, at most
/// [`MAX_FILE_NAME_LEN`] bytes), so that no device ever keeps a name that
/// could read as a path or hide its extension; a BlurHash (photos and
/// videos only) of at most [`MAX_BLURHASH_LEN`] bytes of its alphabet; a
/// pixel size other than 0 for a photo or a video; a waveform for voice
/// messages only, of at most [`MAX_VOICE_MS`]; a video of at most
/// [`MAX_VIDEO_MS`]. The expiry is clamped where the time of reception is
/// known (`record_received_attachments`), not here.
pub(crate) fn check_attachment(media: &MediaRef) -> Result<()> {
    let kind = MediaKind::from_u8(media.kind)
        .filter(|k| k.is_attachment())
        .ok_or(CoreError::Malformed("attachment kind"))?;
    let MediaSource::Attachment(a) = &media.source else {
        return Err(CoreError::Malformed("attachment source"));
    };
    if a.size > MAX_ATTACHMENT_BYTES {
        return Err(CoreError::Malformed("attachment size"));
    }
    if a.padded_size != padded_size(a.size) || a.chunks != chunk_count(a.padded_size) {
        return Err(CoreError::Malformed("attachment layout"));
    }
    check_holders(&a.holders)?;
    if a.mime.is_empty()
        || a.mime.len() > MAX_MIME_LEN
        || !a.mime.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return Err(CoreError::Malformed("attachment MIME type"));
    }
    if let Some(name) = &a.file_name
        && (kind != MediaKind::File
            || name.len() > MAX_FILE_NAME_LEN
            || clean_file_name(name).as_ref() != Some(name))
    {
        return Err(CoreError::Malformed("attachment file name"));
    }
    if matches!(kind, MediaKind::Photo | MediaKind::Video)
        && (media.width == 0 || media.height == 0)
    {
        return Err(CoreError::Malformed("attachment pixel size"));
    }
    if kind == MediaKind::Video && a.duration_ms.is_some_and(|d| d > MAX_VIDEO_MS) {
        return Err(CoreError::Malformed("video length"));
    }
    if let Some(hash) = &a.blurhash
        && (!matches!(kind, MediaKind::Photo | MediaKind::Video)
            || hash.len() > MAX_BLURHASH_LEN
            || !hash.bytes().all(is_blurhash_byte))
    {
        return Err(CoreError::Malformed("attachment BlurHash"));
    }
    if a.waveform.is_some() && kind != MediaKind::Voice {
        return Err(CoreError::Malformed("attachment waveform"));
    }
    if kind == MediaKind::Voice && a.duration_ms.is_some_and(|d| d > MAX_VOICE_MS) {
        return Err(CoreError::Malformed("voice message length"));
    }
    Ok(())
}

/// A byte of the BlurHash alphabet (base 83).
fn is_blurhash_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"#$%*+,-.:;=?@[]^_{|}~".contains(&b)
}

/// An album: 1 to [`MAX_ALBUM`] items, each valid ([`check_album_item`]),
/// and a caption of at most `MAX_TEXT_LEN`.
fn check_album(items: &[MediaRef], caption: &str) -> Result<()> {
    if !(1..=MAX_ALBUM).contains(&items.len()) {
        return Err(CoreError::Malformed("number of attachments"));
    }
    items.iter().try_for_each(check_album_item)?;
    check_text(caption)
}

/// An album item: a known attachment kind with an attachment source is
/// checked whole ([`check_attachment`]); a kind or a source this client
/// does not know is kept, shown as unavailable, as for a media. Kind 0, a
/// provider's kind and a provider source are refused.
pub(crate) fn check_album_item(media: &MediaRef) -> Result<()> {
    if media.kind == 0 {
        return Err(CoreError::Malformed("attachment kind"));
    }
    if matches!(media.source, MediaSource::Provider { .. }) {
        return Err(CoreError::Malformed("attachment source"));
    }
    match MediaKind::from_u8(media.kind) {
        None => Ok(()),
        Some(kind) if !kind.is_attachment() => Err(CoreError::Malformed("attachment kind")),
        Some(_) => match media.source {
            MediaSource::Unknown { .. } => Ok(()),
            _ => check_attachment(media),
        },
    }
}

/// Holders of an attachment: at most [`HOLDERS`], each with a port other
/// than 0 and its own node. Whether an address is routable is checked when
/// it is dialed, by the network layer.
fn check_holders(holders: &[HolderNode]) -> Result<()> {
    if holders.len() > HOLDERS {
        return Err(CoreError::Malformed("number of attachment holders"));
    }
    for (i, h) in holders.iter().enumerate() {
        if h.addr.port() == 0 {
            return Err(CoreError::Malformed("attachment holder port"));
        }
        if holders[..i].iter().any(|o| o.id == h.id) {
            return Err(CoreError::Malformed("duplicate attachment holder"));
        }
    }
    Ok(())
}

fn check_text(text: &str) -> Result<()> {
    if text.len() > MAX_TEXT_LEN {
        return Err(CoreError::TooLarge);
    }
    Ok(())
}

/// `ttl_secs` is absent or within `MIN_TTL_SECS..=MAX_TTL_SECS`.
#[must_use]
pub fn ttl_in_bounds(ttl_secs: Option<u32>) -> bool {
    ttl_secs.is_none_or(|t| (MIN_TTL_SECS..=MAX_TTL_SECS).contains(&t))
}

impl ExtContent {
    /// The `Body::Ext` carrying this content.
    #[must_use]
    pub fn to_body(&self) -> Body {
        let (kind, unknown, data) = match self {
            ExtContent::Reply { text, reply_to } => (
                KIND_REPLY,
                UnknownPolicy::ShowUpdate,
                encode(&(text, reply_to)),
            ),
            ExtContent::SyncReply { to, text, reply_to } => (
                KIND_SYNC_REPLY,
                UnknownPolicy::Ignore,
                encode(&(to, text, reply_to)),
            ),
            ExtContent::Reaction { target, emojis } => (
                KIND_REACTION,
                UnknownPolicy::Ignore,
                encode(&(target, emojis)),
            ),
            ExtContent::SyncReaction { to, target, emojis } => (
                KIND_SYNC_REACTION,
                UnknownPolicy::Ignore,
                encode(&(to, target, emojis)),
            ),
            ExtContent::SyncDelete { ids } => (
                KIND_SYNC_DELETE,
                UnknownPolicy::Ignore,
                encode(&ids.iter().map(|id| id.0).collect::<Vec<_>>()),
            ),
            ExtContent::Message {
                text,
                reply_to,
                ttl_secs,
            } => (
                KIND_MESSAGE,
                UnknownPolicy::ShowUpdate,
                encode(&(text, reply_to, ttl_secs)),
            ),
            // `Ignore` like `SyncReply`: an unknown kind from my own devices
            // is never shown.
            ExtContent::SyncMessage {
                to,
                text,
                reply_to,
                ttl_secs,
            } => (
                KIND_SYNC_MESSAGE,
                UnknownPolicy::Ignore,
                encode(&(to, text, reply_to, ttl_secs)),
            ),
            ExtContent::SyncSeen { seen } => (
                KIND_SYNC_SEEN,
                UnknownPolicy::Ignore,
                encode(
                    &seen
                        .iter()
                        .map(|e| (e.id.0, e.contact, e.at))
                        .collect::<Vec<_>>(),
                ),
            ),
            ExtContent::ContactRequest { card_hash } => (
                KIND_CONTACT_REQUEST,
                UnknownPolicy::Ignore,
                encode(card_hash),
            ),
            ExtContent::ContactRequestCard { card } => (
                KIND_CONTACT_REQUEST_CARD,
                UnknownPolicy::Ignore,
                encode(&card),
            ),
            ExtContent::Padding => (KIND_PADDING, UnknownPolicy::Ignore, Vec::new()),
            ExtContent::BundleUpdate { bundle } => {
                (KIND_BUNDLE_UPDATE, UnknownPolicy::Ignore, encode(bundle))
            }
            ExtContent::RequestAccepted { replayed } => (
                KIND_REQUEST_ACCEPTED,
                UnknownPolicy::Ignore,
                encode(&replayed.iter().map(|id| id.0).collect::<Vec<_>>()),
            ),
            ExtContent::SyncInvite { to, at } => {
                (KIND_SYNC_INVITE, UnknownPolicy::Ignore, encode(&(to, at)))
            }
            ExtContent::SyncRefused { fp, at } => {
                (KIND_SYNC_REFUSED, UnknownPolicy::Ignore, encode(&(fp, at)))
            }
            ExtContent::SyncInviteState { to, at, accepted } => (
                KIND_SYNC_INVITE_STATE,
                UnknownPolicy::Ignore,
                encode(&(to, at, accepted)),
            ),
            ExtContent::RescueKey { cert } => {
                (KIND_RESCUE_KEY, UnknownPolicy::Ignore, encode(cert))
            }
            ExtContent::Rescue {
                card_hash,
                messages,
            } => (
                KIND_RESCUE,
                UnknownPolicy::Ignore,
                encode(&(
                    card_hash,
                    messages
                        .iter()
                        .map(|m| (m.id.0, m.sent_at, &m.body))
                        .collect::<Vec<_>>(),
                )),
            ),
            ExtContent::SyncRescue { to, at, unanswered } => (
                KIND_SYNC_RESCUE,
                UnknownPolicy::Ignore,
                encode(&(to, at, unanswered)),
            ),
            ExtContent::Media {
                media,
                reply_to,
                ttl_secs,
            } => (
                KIND_MEDIA,
                UnknownPolicy::ShowUpdate,
                encode(&(media, reply_to, ttl_secs)),
            ),
            // Shown like the `Media` it copies: an old client that cannot
            // decode it must not lose track of my own message.
            ExtContent::SyncMedia {
                to,
                media,
                reply_to,
                ttl_secs,
            } => (
                KIND_SYNC_MEDIA,
                UnknownPolicy::ShowUpdate,
                encode(&(to, media, reply_to, ttl_secs)),
            ),
            ExtContent::SyncMediaSettings { settings, at } => (
                KIND_SYNC_MEDIA_SETTINGS,
                UnknownPolicy::Ignore,
                encode(&(settings, at)),
            ),
            ExtContent::Attachments {
                items,
                caption,
                reply_to,
                ttl_secs,
            } => (
                KIND_ATTACHMENTS,
                UnknownPolicy::ShowUpdate,
                encode(&(items, caption, reply_to, ttl_secs)),
            ),
            ExtContent::SyncAttachments {
                to,
                items,
                caption,
                reply_to,
                ttl_secs,
            } => (
                KIND_SYNC_ATTACHMENTS,
                UnknownPolicy::Ignore,
                encode(&(to, items, caption, reply_to, ttl_secs)),
            ),
            ExtContent::AttachmentReceived { ids } => {
                (KIND_ATTACHMENT_RECEIVED, UnknownPolicy::Ignore, encode(ids))
            }
            ExtContent::AttachmentAsk { id } => {
                (KIND_ATTACHMENT_ASK, UnknownPolicy::Ignore, encode(id))
            }
            ExtContent::AttachmentRenewed {
                id,
                holders,
                expires_at,
            } => (
                KIND_ATTACHMENT_RENEWED,
                UnknownPolicy::Ignore,
                encode(&(id, holders, expires_at)),
            ),
            ExtContent::SyncBackup(sync) => (
                KIND_SYNC_BACKUP,
                UnknownPolicy::Ignore,
                encode(&(
                    sync.enabled,
                    sync.at,
                    sync.last_written,
                    &sync.nodes,
                    sync.size_bucket,
                    sync.last_error,
                    sync.seq,
                    sync.sig.as_slice(),
                )),
            ),
        };
        Body::Ext {
            kind,
            unknown,
            data,
        }
    }

    /// Reads the content of kind `kind`; `None` for a kind this version does
    /// not know. The content is validated (text length, emoji set), its emoji
    /// in their canonical spelling (`emoji::canonical`): two spellings of
    /// one emoji in a set are a duplicate.
    ///
    /// # Errors
    /// `Malformed` on bad or trailing bytes, for a `SyncDelete` without
    /// identifier or with too many, for a `SyncSeen` without entry or with
    /// too many, for a `RequestAccepted` with more than [`MAX_REPLAYED`]
    /// identifiers, and for a delay out of
    /// `MIN_TTL_SECS..=MAX_TTL_SECS`, `TooLarge` for a long text,
    /// `TooManyEmoji` or `InvalidEmoji` for a bad emoji set.
    pub fn decode(kind: u16, data: &[u8]) -> Result<Option<ExtContent>> {
        let content = match kind {
            KIND_REPLY => {
                let (text, reply_to) = parse(data)?;
                ExtContent::Reply { text, reply_to }
            }
            KIND_SYNC_REPLY => {
                let (to, text, reply_to) = parse(data)?;
                ExtContent::SyncReply { to, text, reply_to }
            }
            KIND_REACTION => {
                let (target, emojis): (_, Vec<String>) = parse(data)?;
                ExtContent::Reaction {
                    target,
                    emojis: canonical(&emojis),
                }
            }
            KIND_SYNC_REACTION => {
                let (to, target, emojis): (_, _, Vec<String>) = parse(data)?;
                ExtContent::SyncReaction {
                    to,
                    target,
                    emojis: canonical(&emojis),
                }
            }
            KIND_SYNC_DELETE => {
                let ids: Vec<[u8; 16]> = parse(data)?;
                ExtContent::SyncDelete {
                    ids: ids.into_iter().map(MessageId).collect(),
                }
            }
            KIND_MESSAGE => {
                let (text, reply_to, ttl_secs) = parse(data)?;
                ExtContent::Message {
                    text,
                    reply_to,
                    ttl_secs,
                }
            }
            KIND_SYNC_MESSAGE => {
                let (to, text, reply_to, ttl_secs) = parse(data)?;
                ExtContent::SyncMessage {
                    to,
                    text,
                    reply_to,
                    ttl_secs,
                }
            }
            KIND_SYNC_SEEN => {
                let seen: Vec<([u8; 16], Fingerprint, u64)> = parse(data)?;
                ExtContent::SyncSeen {
                    seen: seen
                        .into_iter()
                        .map(|(id, contact, at)| SeenEntry {
                            id: MessageId(id),
                            contact,
                            at,
                        })
                        .collect(),
                }
            }
            KIND_CONTACT_REQUEST => ExtContent::ContactRequest {
                card_hash: parse(data)?,
            },
            KIND_CONTACT_REQUEST_CARD => ExtContent::ContactRequestCard { card: parse(data)? },
            KIND_PADDING => {
                parse::<()>(data)?;
                ExtContent::Padding
            }
            KIND_BUNDLE_UPDATE => ExtContent::BundleUpdate {
                bundle: parse(data)?,
            },
            KIND_REQUEST_ACCEPTED => {
                let replayed: Vec<[u8; 16]> = parse(data)?;
                ExtContent::RequestAccepted {
                    replayed: replayed.into_iter().map(MessageId).collect(),
                }
            }
            KIND_SYNC_INVITE => {
                let (to, at) = parse(data)?;
                ExtContent::SyncInvite { to, at }
            }
            KIND_SYNC_REFUSED => {
                let (fp, at) = parse(data)?;
                ExtContent::SyncRefused { fp, at }
            }
            KIND_SYNC_INVITE_STATE => {
                let (to, at, accepted) = parse(data)?;
                ExtContent::SyncInviteState { to, at, accepted }
            }
            KIND_RESCUE_KEY => ExtContent::RescueKey { cert: parse(data)? },
            KIND_RESCUE => {
                let (card_hash, messages): (_, Vec<([u8; 16], u64, RescuedBody)>) = parse(data)?;
                ExtContent::Rescue {
                    card_hash,
                    messages: messages
                        .into_iter()
                        .map(|(id, sent_at, body)| RescuedMessage {
                            id: MessageId(id),
                            sent_at,
                            body,
                        })
                        .collect(),
                }
            }
            KIND_SYNC_RESCUE => {
                let (to, at, unanswered) = parse(data)?;
                ExtContent::SyncRescue { to, at, unanswered }
            }
            KIND_SYNC_BACKUP => {
                let (enabled, at, last_written, nodes, size_bucket, last_error, seq, sig): (
                    _,
                    _,
                    _,
                    _,
                    _,
                    _,
                    _,
                    Vec<u8>,
                ) = parse(data)?;
                let sig: [u8; 64] = sig
                    .try_into()
                    .map_err(|_| CoreError::Malformed("backup sync signature"))?;
                ExtContent::SyncBackup(BackupSync {
                    enabled,
                    at,
                    last_written,
                    nodes,
                    size_bucket,
                    last_error,
                    seq,
                    sig,
                })
            }
            KIND_MEDIA => {
                let (media, reply_to, ttl_secs) = parse(data)?;
                ExtContent::Media {
                    media,
                    reply_to,
                    ttl_secs,
                }
            }
            KIND_SYNC_MEDIA => {
                let (to, media, reply_to, ttl_secs) = parse(data)?;
                ExtContent::SyncMedia {
                    to,
                    media,
                    reply_to,
                    ttl_secs,
                }
            }
            KIND_SYNC_MEDIA_SETTINGS => {
                let (settings, at) = parse(data)?;
                ExtContent::SyncMediaSettings { settings, at }
            }
            KIND_ATTACHMENTS => {
                let (items, caption, reply_to, ttl_secs) = parse(data)?;
                ExtContent::Attachments {
                    items,
                    caption,
                    reply_to,
                    ttl_secs,
                }
            }
            KIND_SYNC_ATTACHMENTS => {
                let (to, items, caption, reply_to, ttl_secs) = parse(data)?;
                ExtContent::SyncAttachments {
                    to,
                    items,
                    caption,
                    reply_to,
                    ttl_secs,
                }
            }
            KIND_ATTACHMENT_RECEIVED => ExtContent::AttachmentReceived { ids: parse(data)? },
            KIND_ATTACHMENT_ASK => ExtContent::AttachmentAsk { id: parse(data)? },
            KIND_ATTACHMENT_RENEWED => {
                let (id, holders, expires_at) = parse(data)?;
                ExtContent::AttachmentRenewed {
                    id,
                    holders,
                    expires_at,
                }
            }
            _ => return Ok(None),
        };
        content.validate()?;
        Ok(Some(content))
    }

    fn validate(&self) -> Result<()> {
        match self {
            ExtContent::Reply { text, .. } | ExtContent::SyncReply { text, .. } => check_text(text),
            ExtContent::Reaction { emojis, .. } | ExtContent::SyncReaction { emojis, .. } => {
                emoji::check_set(emojis)
            }
            ExtContent::SyncDelete { ids } => {
                if (1..=MAX_SYNC_DELETE_IDS).contains(&ids.len()) {
                    Ok(())
                } else {
                    Err(CoreError::Malformed("number of deleted messages"))
                }
            }
            ExtContent::Message { text, ttl_secs, .. }
            | ExtContent::SyncMessage { text, ttl_secs, .. } => {
                check_text(text)?;
                if ttl_in_bounds(*ttl_secs) {
                    Ok(())
                } else {
                    Err(CoreError::Malformed("ephemeral delay"))
                }
            }
            ExtContent::SyncSeen { seen } => {
                if (1..=MAX_SYNC_SEEN).contains(&seen.len()) {
                    Ok(())
                } else {
                    Err(CoreError::Malformed("number of seen messages"))
                }
            }
            ExtContent::RequestAccepted { replayed } => {
                if replayed.len() <= MAX_REPLAYED {
                    Ok(())
                } else {
                    Err(CoreError::Malformed("number of replayed messages"))
                }
            }
            ExtContent::Media {
                media, ttl_secs, ..
            }
            | ExtContent::SyncMedia {
                media, ttl_secs, ..
            } => {
                check_media(media)?;
                if ttl_in_bounds(*ttl_secs) {
                    Ok(())
                } else {
                    Err(CoreError::Malformed("ephemeral delay"))
                }
            }
            ExtContent::Attachments {
                items,
                caption,
                ttl_secs,
                ..
            }
            | ExtContent::SyncAttachments {
                items,
                caption,
                ttl_secs,
                ..
            } => {
                check_album(items, caption)?;
                if ttl_in_bounds(*ttl_secs) {
                    Ok(())
                } else {
                    Err(CoreError::Malformed("ephemeral delay"))
                }
            }
            ExtContent::AttachmentReceived { ids } => {
                if (1..=MAX_ALBUM).contains(&ids.len()) {
                    Ok(())
                } else {
                    Err(CoreError::Malformed("number of received attachments"))
                }
            }
            ExtContent::AttachmentRenewed { holders, .. } => check_holders(holders),
            // Provider 0 is refused everywhere; an unknown one is kept.
            ExtContent::SyncMediaSettings { settings, .. } => {
                if settings.enabled.contains_key(&0) {
                    Err(CoreError::Malformed("media provider"))
                } else {
                    Ok(())
                }
            }
            ExtContent::Rescue { messages, .. } => {
                if messages.len() > MAX_RESCUED {
                    return Err(CoreError::Malformed("number of rescued messages"));
                }
                for m in messages {
                    match &m.body {
                        RescuedBody::Text(text) | RescuedBody::Reply { text, .. } => {
                            check_text(text)?;
                        }
                    }
                }
                Ok(())
            }
            ExtContent::SyncRescue { unanswered, .. } => {
                if *unanswered <= MAX_UNANSWERED_RESCUES {
                    Ok(())
                } else {
                    Err(CoreError::Malformed("number of unanswered rescues"))
                }
            }
            ExtContent::ContactRequest { .. }
            | ExtContent::ContactRequestCard { .. }
            | ExtContent::Padding
            | ExtContent::BundleUpdate { .. }
            | ExtContent::SyncInvite { .. }
            | ExtContent::SyncRefused { .. }
            | ExtContent::SyncInviteState { .. }
            | ExtContent::RescueKey { .. }
            | ExtContent::AttachmentAsk { .. }
            | ExtContent::SyncBackup(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contact::ContactCard;

    #[test]
    fn policy_is_one_byte_and_unknown_values_ask_for_an_update() {
        assert_eq!(postcard::to_allocvec(&UnknownPolicy::Ignore).unwrap(), [0]);
        assert_eq!(
            postcard::to_allocvec(&UnknownPolicy::ShowUpdate).unwrap(),
            [1]
        );
        let read = |b: u8| postcard::from_bytes::<UnknownPolicy>(&[b]).unwrap();
        assert_eq!(read(0), UnknownPolicy::Ignore);
        assert_eq!(read(1), UnknownPolicy::ShowUpdate);
        // Kept as read, so that the re-encoded body still matches its
        // frank digest; shown as an update all the same.
        for b in [2, 7, 0x7f, 0x80, 0xff] {
            assert_eq!(read(b), UnknownPolicy::Later(b), "{b}");
            assert!(read(b).shows_update(), "{b}");
            assert_eq!(postcard::to_allocvec(&read(b)).unwrap(), [b], "{b}");
        }
    }

    fn ids(n: usize) -> Vec<MessageId> {
        (0..n)
            .map(|i| MessageId([u8::try_from(i).unwrap(); 16]))
            .collect()
    }

    #[test]
    fn message_kinds_round_trip() {
        let to = Fingerprint([3; 32]);
        let quote = MessageRef {
            id: [1; 16],
            by_sender: false,
        };
        for reply_to in [None, Some(quote)] {
            for ttl_secs in [None, Some(MIN_TTL_SECS), Some(300), Some(MAX_TTL_SECS)] {
                let message = ExtContent::Message {
                    text: "hi".into(),
                    reply_to,
                    ttl_secs,
                };
                let copy = ExtContent::SyncMessage {
                    to,
                    text: "hi".into(),
                    reply_to,
                    ttl_secs,
                };
                for (content, kind, policy) in [
                    (message, KIND_MESSAGE, UnknownPolicy::ShowUpdate),
                    (copy, KIND_SYNC_MESSAGE, UnknownPolicy::Ignore),
                ] {
                    let Body::Ext {
                        kind: k,
                        unknown,
                        data,
                    } = content.to_body()
                    else {
                        panic!("Ext expected");
                    };
                    assert_eq!((k, unknown), (kind, policy));
                    assert_eq!(ExtContent::decode(k, &data).unwrap(), Some(content));
                    let mut trailing = data.clone();
                    trailing.push(0);
                    assert!(matches!(
                        ExtContent::decode(k, &trailing),
                        Err(CoreError::Malformed(_))
                    ));
                }
            }
        }
        let long = ExtContent::Message {
            text: "a".repeat(MAX_TEXT_LEN + 1),
            reply_to: None,
            ttl_secs: Some(300),
        };
        let Body::Ext { kind, data, .. } = long.to_body() else {
            panic!("Ext expected");
        };
        assert_eq!(ExtContent::decode(kind, &data), Err(CoreError::TooLarge));
        assert_eq!(
            format!("{long:?}"),
            format!("Message(<{} bytes>)", MAX_TEXT_LEN + 1)
        );
    }

    #[test]
    fn ttl_bounds_on_decode() {
        let to = Fingerprint([3; 32]);
        let raw = |ttl: u32| {
            let message = postcard::to_allocvec(&("hi", None::<MessageRef>, Some(ttl))).unwrap();
            let copy = postcard::to_allocvec(&(to, "hi", None::<MessageRef>, Some(ttl))).unwrap();
            [(KIND_MESSAGE, message), (KIND_SYNC_MESSAGE, copy)]
        };
        for ttl in [59, 604_801, 0, u32::MAX] {
            for (kind, data) in raw(ttl) {
                assert!(
                    matches!(
                        ExtContent::decode(kind, &data),
                        Err(CoreError::Malformed(_))
                    ),
                    "{kind} {ttl}"
                );
            }
        }
        for ttl in [60, 604_800] {
            for (kind, data) in raw(ttl) {
                assert!(
                    ExtContent::decode(kind, &data).unwrap().is_some(),
                    "{kind} {ttl}"
                );
            }
        }
    }

    /// The largest message and its copy (longest text, a quote, the longest
    /// delay) still fit in a packet.
    #[test]
    fn largest_message_fits_in_a_packet() {
        let reply_to = Some(MessageRef {
            id: [1; 16],
            by_sender: true,
        });
        let text = "a".repeat(MAX_TEXT_LEN);
        let ttl_secs = Some(MAX_TTL_SECS);
        for content in [
            ExtContent::Message {
                text: text.clone(),
                reply_to,
                ttl_secs,
            },
            ExtContent::SyncMessage {
                to: Fingerprint([3; 32]),
                text: text.clone(),
                reply_to,
                ttl_secs,
            },
        ] {
            assert!(crate::envelope::fits_initial(&content.to_body()));
        }
    }

    #[test]
    fn sync_delete_round_trips_and_refuses_bad_sizes() {
        let full = ExtContent::SyncDelete {
            ids: ids(MAX_SYNC_DELETE_IDS),
        };
        let Body::Ext {
            kind,
            unknown,
            data,
        } = full.to_body()
        else {
            panic!("Ext expected");
        };
        assert_eq!((kind, unknown), (KIND_SYNC_DELETE, UnknownPolicy::Ignore));
        assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(full));
        assert_eq!(
            format!("{:?}", ExtContent::SyncDelete { ids: ids(3) }),
            "SyncDelete(<3 ids>)"
        );
        let raw = |n: usize| {
            let ids: Vec<[u8; 16]> = ids(n).iter().map(|m| m.0).collect();
            postcard::to_allocvec(&ids).unwrap()
        };
        for n in [0, MAX_SYNC_DELETE_IDS + 1] {
            assert!(
                matches!(
                    ExtContent::decode(KIND_SYNC_DELETE, &raw(n)),
                    Err(CoreError::Malformed(_))
                ),
                "{n} ids"
            );
        }
        let mut trailing = raw(1);
        trailing.push(0);
        assert!(matches!(
            ExtContent::decode(KIND_SYNC_DELETE, &trailing),
            Err(CoreError::Malformed(_))
        ));
    }
    fn card() -> ContactCard {
        use crate::identity::{DeviceCertificate, DeviceKeys, DeviceList, RootIdentity};
        use rand::SeedableRng;
        let mut rng = rand::rngs::StdRng::seed_from_u64(9);
        let (root, _) = RootIdentity::generate(&mut rng);
        let device = DeviceKeys::generate(&mut rng);
        let cert = DeviceCertificate::issue(&root, &device, "phone", 1).unwrap();
        let list = DeviceList::sign(&root, 1, vec![cert]).unwrap();
        let bundle = crate::handshake::PrekeySecrets::generate(&mut rng, 0).bundle(&device, false);
        let bundle = crate::handshake::VersionedBundle::sign(&device, bundle, 0, 1);
        ContactCard::sign(
            &root,
            "Alice",
            list,
            vec![bundle],
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap()
    }

    fn request_contents() -> [(ExtContent, u16); 7] {
        [
            (
                ExtContent::ContactRequest {
                    card_hash: card_hash(&card()),
                },
                KIND_CONTACT_REQUEST,
            ),
            (
                ExtContent::ContactRequestCard {
                    card: Box::new(card()),
                },
                KIND_CONTACT_REQUEST_CARD,
            ),
            (
                ExtContent::RequestAccepted { replayed: ids(2) },
                KIND_REQUEST_ACCEPTED,
            ),
            (
                ExtContent::SyncInvite {
                    to: Fingerprint([3; 32]),
                    at: 1_700_000_000,
                },
                KIND_SYNC_INVITE,
            ),
            (
                ExtContent::SyncRefused {
                    fp: Fingerprint([4; 32]),
                    at: 1_700_000_001,
                },
                KIND_SYNC_REFUSED,
            ),
            (
                ExtContent::SyncInviteState {
                    to: Fingerprint([5; 32]),
                    at: 1_700_000_002,
                    accepted: Some(1_700_000_003),
                },
                KIND_SYNC_INVITE_STATE,
            ),
            (
                ExtContent::SyncInviteState {
                    to: Fingerprint([6; 32]),
                    at: 1_700_000_004,
                    accepted: None,
                },
                KIND_SYNC_INVITE_STATE,
            ),
        ]
    }

    #[test]
    fn request_kinds_roundtrip_and_are_ignored_when_unknown() {
        for (content, kind) in request_contents() {
            let Body::Ext {
                kind: k,
                unknown,
                data,
            } = content.to_body()
            else {
                panic!("Ext expected");
            };
            assert_eq!((k, unknown), (kind, UnknownPolicy::Ignore));
            assert_eq!(ExtContent::decode(k, &data).unwrap(), Some(content));
        }
    }

    /// Frozen bytes of the first packet of an invitation and of a rescue
    /// copy: the card's hash, then (rescue) the messages.
    #[test]
    fn card_hash_contents_golden_bytes() {
        assert_eq!(KIND_CONTACT_REQUEST_CARD, 24);
        let Body::Ext { kind, data, .. } = ExtContent::ContactRequest {
            card_hash: [0xAB; 32],
        }
        .to_body() else {
            panic!("Ext expected");
        };
        assert_eq!(kind, KIND_CONTACT_REQUEST);
        assert_eq!(data, [0xAB; 32]);
        let Body::Ext { kind, data, .. } = ExtContent::Rescue {
            card_hash: [0xCD; 32],
            messages: vec![RescuedMessage {
                id: MessageId([1; 16]),
                sent_at: 300,
                body: RescuedBody::Text("hi".into()),
            }],
        }
        .to_body() else {
            panic!("Ext expected");
        };
        assert_eq!(kind, KIND_RESCUE);
        let mut want = vec![0xCD; 32];
        want.push(1);
        want.extend([1; 16]);
        want.extend([0xAC, 0x02, 0, 2, b'h', b'i']);
        assert_eq!(data, want);
        // Padding: no byte at all; one is refused.
        let Body::Ext {
            kind,
            unknown,
            data,
        } = ExtContent::Padding.to_body()
        else {
            panic!("Ext expected");
        };
        assert_eq!((kind, unknown), (25, UnknownPolicy::Ignore));
        assert!(data.is_empty());
        assert_eq!(
            ExtContent::decode(kind, &[]).unwrap(),
            Some(ExtContent::Padding)
        );
        assert!(ExtContent::decode(kind, &[0]).is_err());
        // The card's hash is BLAKE3 of its encoding.
        let c = card();
        assert_eq!(card_hash(&c), *blake3::hash(&c.encode()).as_bytes());
        // A hash of any other length does not decode.
        assert!(ExtContent::decode(KIND_CONTACT_REQUEST, &[0xAB; 31]).is_err());
        assert!(ExtContent::decode(KIND_CONTACT_REQUEST, &[0xAB; 33]).is_err());
    }

    /// Frozen bytes of a `BundleUpdate` (kind 23, spec §5.6) and of its
    /// copy between my devices (`SyncOp::ContactBundle`, appended last):
    /// the postcard of the `VersionedBundle`, field after field.
    #[test]
    fn bundle_update_golden_bytes() {
        use crate::envelope::SyncOp;
        use crate::handshake::PrekeyBundle;
        use crate::identity::DevicePublic;
        let vb = VersionedBundle {
            bundle: PrekeyBundle {
                device: DevicePublic {
                    sig: [1; 32],
                    dh: [2; 32],
                },
                spk_id: 3,
                spk: [4; 32],
                pq_id: 5,
                pq_ek: vec![6, 6],
                opk: None,
                sig: [7; 64],
            },
            r#gen: 8,
            issued_at: 300,
            sig: [9; 64],
        };
        let mut want = Vec::new();
        want.extend([1; 32]);
        want.extend([2; 32]);
        want.push(3);
        want.extend([4; 32]);
        want.push(5);
        want.extend([2, 6, 6]);
        want.push(0);
        want.extend([7; 64]);
        want.push(8);
        want.extend([0xAC, 0x02]);
        want.extend([9; 64]);
        let content = ExtContent::BundleUpdate {
            bundle: Box::new(vb.clone()),
        };
        let Body::Ext {
            kind,
            unknown,
            data,
        } = content.to_body()
        else {
            panic!("Ext expected");
        };
        assert_eq!((kind, unknown), (23, UnknownPolicy::Ignore));
        assert_eq!(KIND_BUNDLE_UPDATE, 23);
        assert_eq!(data, want);
        assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(content));
        let mut longer = data.clone();
        longer.push(0);
        assert!(ExtContent::decode(kind, &longer).is_err());
        assert_eq!(
            format!(
                "{:?}",
                ExtContent::BundleUpdate {
                    bundle: Box::new(vb.clone())
                }
            ),
            "BundleUpdate(gen 8)"
        );
        let op = SyncOp::ContactBundle {
            fp: Fingerprint([0xF0; 32]),
            bundle: Box::new(vb),
        };
        let mut want_op = vec![5];
        want_op.extend([0xF0; 32]);
        want_op.extend(&want);
        assert_eq!(postcard::to_allocvec(&op).unwrap(), want_op);
        assert_eq!(postcard::from_bytes::<SyncOp>(&want_op).unwrap(), op);
        assert_eq!(format!("{op:?}"), "ContactBundle");
    }

    #[test]
    fn request_accepted_caps_replayed() {
        let raw = |n: usize| {
            let ids: Vec<[u8; 16]> = ids(n).iter().map(|m| m.0).collect();
            postcard::to_allocvec(&ids).unwrap()
        };
        assert!(matches!(
            ExtContent::decode(KIND_REQUEST_ACCEPTED, &raw(MAX_REPLAYED + 1)),
            Err(CoreError::Malformed(_))
        ));
        assert!(
            ExtContent::decode(KIND_REQUEST_ACCEPTED, &raw(MAX_REPLAYED))
                .unwrap()
                .is_some()
        );
        assert!(
            ExtContent::decode(KIND_REQUEST_ACCEPTED, &raw(0))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn request_kinds_reject_trailing_bytes() {
        for (content, kind) in request_contents() {
            let Body::Ext { mut data, .. } = content.to_body() else {
                panic!("Ext expected");
            };
            data.push(0);
            assert!(
                matches!(
                    ExtContent::decode(kind, &data),
                    Err(CoreError::Malformed(_))
                ),
                "{kind}"
            );
        }
    }

    #[test]
    fn request_kinds_debug_shows_sizes_only() {
        let [
            (request, _),
            (card, _),
            (accepted, _),
            (invite, _),
            (refused, _),
            (state, _),
            (reset, _),
        ] = request_contents();
        assert_eq!(format!("{request:?}"), "ContactRequest");
        assert_eq!(format!("{card:?}"), "ContactRequestCard(<1 devices>)");
        assert_eq!(format!("{accepted:?}"), "RequestAccepted(<2 ids>)");
        assert_eq!(format!("{invite:?}"), "SyncInvite");
        assert_eq!(format!("{refused:?}"), "SyncRefused");
        assert_eq!(format!("{state:?}"), "SyncInviteState");
        assert_eq!(format!("{reset:?}"), "SyncInviteState");
    }

    fn media_ref(kind: u8, provider: u8, id: &str) -> MediaRef {
        MediaRef {
            kind,
            source: MediaSource::Provider {
                provider,
                id: id.into(),
            },
            width: 480,
            height: 270,
        }
    }

    fn body_of(c: &ExtContent) -> (u16, UnknownPolicy, Vec<u8>) {
        let Body::Ext {
            kind,
            unknown,
            data,
        } = c.to_body()
        else {
            panic!("Ext expected")
        };
        (kind, unknown, data)
    }

    #[test]
    fn media_round_trips_for_each_kind() {
        for kind in 1..=4 {
            let c = ExtContent::Media {
                media: media_ref(kind, 1, "hello-hi-662"),
                reply_to: None,
                ttl_secs: Some(3600),
            };
            let (k, unknown, data) = body_of(&c);
            assert_eq!((k, unknown), (KIND_MEDIA, UnknownPolicy::ShowUpdate));
            assert_eq!(ExtContent::decode(k, &data).unwrap(), Some(c));
        }
    }

    #[test]
    fn sync_media_round_trips() {
        let c = ExtContent::SyncMedia {
            to: Fingerprint([3; 32]),
            media: media_ref(2, 1, "hello-hi-662"),
            reply_to: Some(MessageRef {
                id: [4; 16],
                by_sender: false,
            }),
            ttl_secs: None,
        };
        let (kind, unknown, data) = body_of(&c);
        assert_eq!(
            (kind, unknown),
            (KIND_SYNC_MEDIA, UnknownPolicy::ShowUpdate)
        );
        assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(c));
    }

    #[test]
    fn sync_media_settings_round_trips() {
        let mut enabled = std::collections::BTreeMap::new();
        enabled.insert(
            1u8,
            crate::media::MediaConsent {
                warning_version: 2,
                device: crate::identity::DeviceId([5; 16]),
                at: 1_700_000_000,
            },
        );
        let c = ExtContent::SyncMediaSettings {
            settings: MediaSettings {
                enabled,
                auto_load: true,
                clip_sound: true,
            },
            at: 1_700_000_001,
        };
        let (kind, unknown, data) = body_of(&c);
        assert_eq!(
            (kind, unknown),
            (KIND_SYNC_MEDIA_SETTINGS, UnknownPolicy::Ignore)
        );
        assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(c));
    }

    #[test]
    fn media_unknown_kind_and_provider_are_kept() {
        let c = ExtContent::Media {
            media: media_ref(9, 7, "abc"),
            reply_to: None,
            ttl_secs: None,
        };
        let (kind, _, data) = body_of(&c);
        assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(c));
    }

    #[test]
    fn media_unknown_source_is_kept() {
        let data = encode(&(
            (1u8, 3u8, vec![1u8, 2, 3], 480u16, 270u16),
            None::<MessageRef>,
            None::<u32>,
        ));
        // Same bytes as the typed value: kind, then (tag, payload), size.
        let c = ExtContent::decode(KIND_MEDIA, &data).unwrap().unwrap();
        let ExtContent::Media { ref media, .. } = c else {
            panic!("Media expected")
        };
        assert_eq!(
            media.source,
            MediaSource::Unknown {
                tag: 3,
                payload: vec![1, 2, 3]
            }
        );
        let (kind, _, again) = body_of(&c);
        assert_eq!(kind, KIND_MEDIA);
        assert_eq!(again, data);
    }

    #[test]
    fn media_refuses_zero_kind_zero_provider_and_bad_id() {
        let decode_media = |kind: u8, provider: u8, id: &str| {
            let c = ExtContent::Media {
                media: media_ref(kind, provider, id),
                reply_to: None,
                ttl_secs: None,
            };
            let (k, _, data) = body_of(&c);
            ExtContent::decode(k, &data)
        };
        let bad = |r: Result<Option<ExtContent>>| matches!(r, Err(CoreError::Malformed(_)));
        assert!(bad(decode_media(0, 1, "abc")), "kind 0");
        assert!(bad(decode_media(1, 0, "abc")), "provider 0");
        assert!(bad(decode_media(1, 1, "")), "empty id");
        assert!(bad(decode_media(1, 2, "")), "empty id, unknown provider");
        assert!(bad(decode_media(1, 1, &"a".repeat(65))), "65 bytes");
        assert!(
            decode_media(1, 1, &"a".repeat(64)).unwrap().is_some(),
            "64 bytes"
        );
        assert!(bad(decode_media(1, 2, "a\nb")), "newline");
        assert!(bad(decode_media(1, 2, "ab\u{e9}")), "non ASCII");
        assert!(bad(decode_media(1, 2, "a b")), "space");
        assert!(bad(decode_media(1, 2, "a\u{7f}")), "DEL");
        assert!(
            decode_media(1, 2, "ABC_x").unwrap().is_some(),
            "unknown provider"
        );
        assert!(
            decode_media(1, 1, "in-trouble-2--kaF3xgkjS")
                .unwrap()
                .is_some(),
            "Klipy slugs are mixed case"
        );
        assert!(bad(decode_media(1, 1, "a_b")), "Klipy has no underscore");
    }

    #[test]
    fn sync_media_settings_refuses_provider_zero() {
        let consent = crate::media::MediaConsent {
            warning_version: 2,
            device: crate::identity::DeviceId([5; 16]),
            at: 1_700_000_000,
        };
        let decode = |providers: &[u8]| {
            let c = ExtContent::SyncMediaSettings {
                settings: MediaSettings {
                    enabled: providers.iter().map(|p| (*p, consent.clone())).collect(),
                    auto_load: false,
                    clip_sound: false,
                },
                at: 1_700_000_001,
            };
            let (kind, _, data) = body_of(&c);
            ExtContent::decode(kind, &data)
        };
        assert!(matches!(decode(&[0]), Err(CoreError::Malformed(_))));
        assert!(matches!(decode(&[0, 1]), Err(CoreError::Malformed(_))));
        assert!(decode(&[1, 7]).unwrap().is_some(), "unknown provider kept");
        assert!(decode(&[]).unwrap().is_some(), "nothing enabled");
    }

    #[test]
    fn media_ttl_out_of_bounds_is_malformed() {
        for ttl in [0, MIN_TTL_SECS - 1, MAX_TTL_SECS + 1, u32::MAX] {
            let c = ExtContent::Media {
                media: media_ref(1, 1, "hello-hi-662"),
                reply_to: None,
                ttl_secs: Some(ttl),
            };
            let (kind, _, data) = body_of(&c);
            assert!(
                matches!(
                    ExtContent::decode(kind, &data),
                    Err(CoreError::Malformed(_))
                ),
                "{ttl}"
            );
        }
    }

    #[test]
    fn retired_gif_kinds_are_unknown() {
        for kind in [13, 14, 15] {
            assert_eq!(
                ExtContent::decode(kind, &[1, 2, 3]).unwrap(),
                None,
                "{kind}"
            );
        }
    }

    #[test]
    fn media_preview_per_kind() {
        use crate::media::{MediaKind, UNKNOWN_MEDIA_PREVIEW};
        assert_eq!(MediaKind::Sticker.preview(), "Sticker");
        assert_eq!(MediaKind::Gif.preview(), "GIF");
        assert_eq!(media_ref(3, 1, "x").preview(), "Clip");
        assert_eq!(media_ref(9, 1, "x").preview(), UNKNOWN_MEDIA_PREVIEW);
    }

    #[test]
    fn media_debug_hides_the_id() {
        let c = ExtContent::Media {
            media: media_ref(1, 1, "secret-id"),
            reply_to: None,
            ttl_secs: None,
        };
        assert!(!format!("{c:?}").contains("secret"));
    }

    fn rescue_cert() -> RescueCert {
        use crate::identity::{RescueKeys, RootIdentity};
        RescueKeys::from_seed(&[7; 32])
            .unwrap()
            .cert(&RootIdentity::from_seed(&[3; 32]))
    }

    fn rescued(n: usize, text: String) -> Vec<RescuedMessage> {
        (0..n)
            .map(|i| RescuedMessage {
                id: MessageId([u8::try_from(i).unwrap(); 16]),
                sent_at: 1_700_000_000 + i as u64,
                body: if i % 2 == 0 {
                    RescuedBody::Text(text.clone())
                } else {
                    RescuedBody::Reply {
                        text: text.clone(),
                        reply_to: MessageRef {
                            id: [9; 16],
                            by_sender: true,
                        },
                    }
                },
            })
            .collect()
    }

    fn rescue_body(n: usize, text: String) -> (u16, Vec<u8>) {
        let c = ExtContent::Rescue {
            card_hash: [7; 32],
            messages: rescued(n, text),
        };
        let Body::Ext { kind, data, .. } = c.to_body() else {
            panic!()
        };
        (kind, data)
    }

    #[test]
    fn rescue_payload_round_trips() {
        let c = ExtContent::Rescue {
            card_hash: [7; 32],
            messages: rescued(MAX_RESCUED, "hello".into()),
        };
        let Body::Ext {
            kind,
            unknown,
            data,
        } = c.to_body()
        else {
            panic!()
        };
        assert_eq!((kind, unknown), (KIND_RESCUE, UnknownPolicy::Ignore));
        assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(c));
        assert_eq!(
            format!(
                "{:?}",
                ExtContent::decode(kind, &rescue_body(2, "secret".into()).1)
                    .unwrap()
                    .unwrap()
            ),
            "Rescue(<2 messages>)"
        );
    }

    #[test]
    fn rescue_payload_with_five_messages_is_refused() {
        let (kind, data) = rescue_body(MAX_RESCUED + 1, "hello".into());
        assert!(matches!(
            ExtContent::decode(kind, &data),
            Err(CoreError::Malformed(_))
        ));
    }

    #[test]
    fn rescue_text_too_long_is_refused() {
        let (kind, data) = rescue_body(1, "a".repeat(MAX_TEXT_LEN + 1));
        assert!(matches!(
            ExtContent::decode(kind, &data),
            Err(CoreError::TooLarge)
        ));
        let (kind, data) = rescue_body(2, "a".repeat(MAX_TEXT_LEN));
        assert!(ExtContent::decode(kind, &data).unwrap().is_some());
    }

    #[test]
    fn unknown_policy_of_new_kinds_is_ignore() {
        let contents = [
            (
                ExtContent::RescueKey {
                    cert: rescue_cert(),
                },
                KIND_RESCUE_KEY,
            ),
            (
                ExtContent::Rescue {
                    card_hash: [7; 32],
                    messages: Vec::new(),
                },
                KIND_RESCUE,
            ),
            (
                ExtContent::SyncRescue {
                    to: Fingerprint([3; 32]),
                    at: 1_700_000_000,
                    unanswered: MAX_UNANSWERED_RESCUES,
                },
                KIND_SYNC_RESCUE,
            ),
            (
                ExtContent::SyncBackup(BackupSync {
                    enabled: true,
                    at: 1,
                    last_written: None,
                    nodes: Vec::new(),
                    size_bucket: 0,
                    last_error: None,
                    seq: 0,
                    sig: [7; 64],
                }),
                KIND_SYNC_BACKUP,
            ),
        ];
        for (c, want) in contents {
            let Body::Ext {
                kind,
                unknown,
                data,
            } = c.to_body()
            else {
                panic!()
            };
            assert_eq!((kind, unknown), (want, UnknownPolicy::Ignore));
            assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(c));
        }
        assert_eq!(
            [
                KIND_RESCUE_KEY,
                KIND_RESCUE,
                KIND_SYNC_RESCUE,
                KIND_SYNC_BACKUP
            ],
            [16, 17, 18, 19]
        );
    }

    #[test]
    fn sync_rescue_with_too_many_unanswered_is_refused() {
        let c = ExtContent::SyncRescue {
            to: Fingerprint([3; 32]),
            at: 1,
            unanswered: MAX_UNANSWERED_RESCUES + 1,
        };
        let Body::Ext { kind, data, .. } = c.to_body() else {
            panic!()
        };
        assert!(matches!(
            ExtContent::decode(kind, &data),
            Err(CoreError::Malformed(_))
        ));
    }

    #[test]
    fn sync_backup_round_trips() {
        let c = ExtContent::SyncBackup(BackupSync {
            enabled: true,
            at: 1_700_000_000,
            last_written: Some(1_699_999_000),
            nodes: vec!["a.example".into(), "b.example".into()],
            size_bucket: 65_536,
            last_error: Some(2),
            seq: 1_700_000_001,
            sig: [9; 64],
        });
        let Body::Ext { kind, data, .. } = c.to_body() else {
            panic!()
        };
        assert_eq!(kind, KIND_SYNC_BACKUP);
        assert_eq!(ExtContent::decode(kind, &data).unwrap(), Some(c.clone()));
        assert_eq!(format!("{c:?}"), "SyncBackup(<2 nodes>)");
    }

    /// A valid attachment of `kind` and `size` bytes, with the display data
    /// its kind allows.
    fn attachment(kind: MediaKind, size: u64) -> MediaRef {
        let padded = padded_size(size);
        let mut a = crate::media::AttachmentRef {
            key: crate::attachment::crypto::FileKey::from_bytes(&[7; 32]),
            chunks: chunk_count(padded),
            padded_size: padded,
            size,
            plain_hash: [0; 32],
            mime: "application/octet-stream".into(),
            duration_ms: None,
            waveform: None,
            file_name: None,
            blurhash: None,
            holders: vec![HolderNode {
                id: [8; 32],
                addr: "192.0.2.1:4433".parse().unwrap(),
            }],
            expires_at: 1_700_604_800,
        };
        match kind {
            MediaKind::Photo => {
                a.mime = "image/jpeg".into();
                a.blurhash = Some("LEHV6nWB2yk8pyo0adR*.7kCMdnj".into());
            }
            MediaKind::Video => {
                a.mime = "video/mp4".into();
                a.duration_ms = Some(61_000);
                a.blurhash = Some("L6PZfSi_.AyE_3t7t7R**0o#DgR4".into());
            }
            MediaKind::Voice => {
                a.mime = "audio/mp4".into();
                a.duration_ms = Some(MAX_VOICE_MS);
                a.waveform = Some([0x5a; 32]);
            }
            _ => a.file_name = Some("rapport final.pdf".into()),
        }
        MediaRef {
            kind: kind.as_u8(),
            source: MediaSource::Attachment(Box::new(a)),
            width: 1280,
            height: 720,
        }
    }

    /// `media` with its attachment reference changed by `f`.
    fn with_ref(mut media: MediaRef, f: impl FnOnce(&mut crate::media::AttachmentRef)) -> MediaRef {
        let MediaSource::Attachment(a) = &mut media.source else {
            panic!("attachment expected")
        };
        f(a);
        media
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    /// Anti-abuse lot 1.1: what a frank commits to. A text is encoded whole
    /// with an empty reserved part; an album's keys, waveforms and previews
    /// go to the reserved part, so that two albums differing only by a file
    /// key share their redacted encoding and differ in digest; the digest
    /// survives an encode/decode.
    #[test]
    fn frank_digest_reserves_attachment_secrets() {
        use crate::attachment::crypto::FileKey;
        use crate::envelope::{digest_of, redact};
        let text = Body::Text("bonjour".into());
        let r = redact(&text).unwrap();
        assert!(r.reserved.is_empty());
        assert_eq!(r.body, postcard::to_allocvec(&text).unwrap());
        assert_eq!(r.digest(), digest_of(&r.body, &r.reserved_digest()));

        for kind in [
            MediaKind::Photo,
            MediaKind::Video,
            MediaKind::Voice,
            MediaKind::File,
        ] {
            let one = attachment(kind, 9000);
            let other = with_ref(one.clone(), |a| a.key = FileKey::from_bytes(&[9; 32]));
            let first = album(vec![one.clone(), one.clone()]).to_body();
            let second = album(vec![one.clone(), other]).to_body();
            assert_ne!(first, second);
            let (r1, r2) = (redact(&first).unwrap(), redact(&second).unwrap());
            assert_eq!(r1.body, r2.body, "{kind:?}");
            assert!(!r1.reserved.is_empty());
            assert_ne!(r1.reserved_digest(), r2.reserved_digest(), "{kind:?}");
            assert_ne!(r1.digest(), r2.digest(), "{kind:?}");
            // Nothing secret left in the redacted encoding.
            assert!(!contains(&r1.body, &[7; 32]), "{kind:?}");
            assert!(contains(&r1.reserved, &[7; 32]), "{kind:?}");
            let MediaSource::Attachment(a) = &one.source else {
                unreachable!()
            };
            if let Some(w) = a.waveform {
                assert!(!contains(&r1.body, &w), "{kind:?}");
            }
            if let Some(b) = &a.blurhash {
                assert!(!contains(&r1.body, b.as_bytes()), "{kind:?}");
            }
            // The redacted body still decodes, its kind and caption kept.
            let back: Body = postcard::from_bytes(&r1.body).unwrap();
            let Body::Ext { kind: k, data, .. } = &back else {
                panic!("ext expected")
            };
            let Some(ExtContent::Attachments { caption, items, .. }) =
                ExtContent::decode(*k, data).unwrap()
            else {
                panic!("attachments expected")
            };
            assert_eq!((caption.as_str(), items.len()), ("Vacances", 2));
            // Stable across encode/decode.
            let wire = postcard::to_allocvec(&first).unwrap();
            let decoded: Body = postcard::from_bytes(&wire).unwrap();
            assert_eq!(redact(&decoded).unwrap().digest(), r1.digest(), "{kind:?}");
        }
    }

    fn album(items: Vec<MediaRef>) -> ExtContent {
        ExtContent::Attachments {
            items,
            caption: "Vacances".into(),
            reply_to: None,
            ttl_secs: None,
        }
    }

    #[test]
    fn attachments_round_trip_each_kind() {
        for (kind, size) in [
            (MediaKind::Photo, 2_000_000),
            (MediaKind::Video, 10_000_000),
            (MediaKind::Voice, 40_000),
            (MediaKind::File, crate::attachment::MAX_ATTACHMENT_BYTES),
        ] {
            let c = ExtContent::Attachments {
                items: vec![attachment(kind, size)],
                caption: "Regarde".into(),
                reply_to: Some(MessageRef {
                    id: [4; 16],
                    by_sender: true,
                }),
                ttl_secs: Some(3600),
            };
            let (k, unknown, data) = body_of(&c);
            assert_eq!((k, unknown), (KIND_ATTACHMENTS, UnknownPolicy::ShowUpdate));
            assert_eq!(ExtContent::decode(k, &data).unwrap(), Some(c), "{kind:?}");
        }
        let all = vec![
            attachment(MediaKind::Photo, 1),
            attachment(MediaKind::Video, 1 << 20),
            attachment(MediaKind::Voice, 0),
            attachment(MediaKind::File, (4 << 20) + 1),
        ];
        let sync = ExtContent::SyncAttachments {
            to: Fingerprint([3; 32]),
            items: all,
            caption: String::new(),
            reply_to: None,
            ttl_secs: None,
        };
        let (k, unknown, data) = body_of(&sync);
        assert_eq!((k, unknown), (KIND_SYNC_ATTACHMENTS, UnknownPolicy::Ignore));
        assert_eq!(ExtContent::decode(k, &data).unwrap(), Some(sync.clone()));
        assert_eq!(format!("{sync:?}"), "SyncAttachments(<4 items>)");
    }

    #[test]
    fn attachment_signals_round_trip() {
        let holders = vec![
            HolderNode {
                id: [1; 32],
                addr: "192.0.2.1:4433".parse().unwrap(),
            },
            HolderNode {
                id: [2; 32],
                addr: "[2001:db8::1]:4433".parse().unwrap(),
            },
        ];
        for (c, kind) in [
            (
                ExtContent::AttachmentReceived {
                    ids: vec![[5; 16]; MAX_ALBUM],
                },
                KIND_ATTACHMENT_RECEIVED,
            ),
            (
                ExtContent::AttachmentAsk { id: [6; 16] },
                KIND_ATTACHMENT_ASK,
            ),
            (
                ExtContent::AttachmentRenewed {
                    id: [6; 16],
                    holders,
                    expires_at: 1_700_604_800,
                },
                KIND_ATTACHMENT_RENEWED,
            ),
        ] {
            let (k, unknown, data) = body_of(&c);
            assert_eq!((k, unknown), (kind, UnknownPolicy::Ignore));
            assert_eq!(ExtContent::decode(k, &data).unwrap(), Some(c));
        }
        let bad = |c: ExtContent| {
            let (k, _, data) = body_of(&c);
            matches!(ExtContent::decode(k, &data), Err(CoreError::Malformed(_)))
        };
        assert!(bad(ExtContent::AttachmentReceived { ids: vec![] }));
        assert!(bad(ExtContent::AttachmentReceived {
            ids: vec![[5; 16]; MAX_ALBUM + 1]
        }));
        assert!(bad(ExtContent::AttachmentRenewed {
            id: [6; 16],
            holders: vec![
                HolderNode {
                    id: [1; 32],
                    addr: "192.0.2.1:4433".parse().unwrap(),
                };
                HOLDERS + 1
            ],
            expires_at: 0,
        }));
    }

    #[test]
    fn attachment_ref_checks() {
        let bad = |c: ExtContent| {
            let (k, _, data) = body_of(&c);
            matches!(ExtContent::decode(k, &data), Err(CoreError::Malformed(_)))
        };
        let one = |media: MediaRef| bad(album(vec![media]));
        let photo = || attachment(MediaKind::Photo, 2_000_000);
        assert!(!one(photo()), "valid");
        assert!(
            one(with_ref(photo(), |a| a.padded_size += 1)),
            "padded not a bucket"
        );
        assert!(one(with_ref(photo(), |a| a.chunks += 1)), "chunk count");
        assert!(
            one(with_ref(photo(), |a| {
                let h = a.holders[0];
                a.holders = vec![h; HOLDERS + 1];
            })),
            "4 holders"
        );
        assert!(
            one(with_ref(photo(), |a| a.mime = "a".repeat(MAX_MIME_LEN + 1))),
            "MIME of 65 bytes"
        );
        assert!(
            !one(with_ref(photo(), |a| a.mime = "a".repeat(MAX_MIME_LEN))),
            "MIME of 64 bytes"
        );
        assert!(
            one(with_ref(attachment(MediaKind::File, 10), |a| {
                a.file_name = Some("a\nb.txt".into());
            })),
            "file name with a newline"
        );
        assert!(
            one(with_ref(photo(), |a| a.waveform = Some([0; 32]))),
            "waveform on a photo"
        );
        assert!(
            one(with_ref(attachment(MediaKind::Voice, 40_000), |a| {
                a.duration_ms = Some(MAX_VOICE_MS + 1);
            })),
            "voice of 1_800_001 ms"
        );
        assert!(bad(album(vec![photo(); MAX_ALBUM + 1])), "11 items");
        assert!(!bad(album(vec![photo(); MAX_ALBUM])), "10 items");
        assert!(bad(album(vec![])), "no item");
        assert!(
            bad(album(vec![photo(), media_ref(1, 1, "hello-hi-662")])),
            "a provider source inside Attachments"
        );
        assert!(
            bad(album(vec![with_source(
                photo(),
                MediaSource::Provider {
                    provider: 1,
                    id: "a".into()
                }
            )])),
            "a provider source with a photo kind"
        );
        assert!(
            bad(ExtContent::Media {
                media: with_source(
                    photo(),
                    MediaSource::Unknown {
                        tag: 3,
                        payload: vec![1]
                    }
                ),
                reply_to: None,
                ttl_secs: None,
            }),
            "an attachment kind inside Media"
        );
        let h = |id: u8, addr: &str| HolderNode {
            id: [id; 32],
            addr: addr.parse().unwrap(),
        };
        assert!(
            one(with_ref(photo(), |a| a.holders = vec![h(1, "192.0.2.1:0")])),
            "holder port 0"
        );
        assert!(
            one(with_ref(photo(), |a| {
                a.holders = vec![h(1, "192.0.2.1:4433"), h(1, "192.0.2.2:4433")];
            })),
            "the same holder twice"
        );
        assert!(
            !one(with_ref(photo(), |a| {
                a.holders = vec![h(1, "192.0.2.1:4433"), h(2, "192.0.2.1:4433")];
            })),
            "two holders"
        );
        let renewed = |holders| ExtContent::AttachmentRenewed {
            id: [6; 16],
            holders,
            expires_at: 0,
        };
        assert!(bad(renewed(vec![h(1, "192.0.2.1:0")])), "renewed port 0");
        assert!(
            bad(renewed(vec![h(1, "192.0.2.1:1"), h(1, "192.0.2.2:1")])),
            "renewed duplicate"
        );
        assert!(
            bad(ExtContent::Media {
                media: photo(),
                reply_to: None,
                ttl_secs: None,
            }),
            "an attachment source inside Media"
        );
        // The other limits of a reference.
        assert!(
            one(with_ref(photo(), |a| {
                a.size = crate::attachment::MAX_ATTACHMENT_BYTES + 1;
                a.padded_size = padded_size(a.size);
                a.chunks = chunk_count(a.padded_size);
            })),
            "201 MiB"
        );
        assert!(
            one(with_ref(photo(), |a| a.file_name = Some("p.jpg".into()))),
            "file name on a photo"
        );
        assert!(
            one(with_ref(attachment(MediaKind::File, 10), |a| {
                a.file_name = Some("a".repeat(MAX_FILE_NAME_LEN + 1));
            })),
            "file name of 256 bytes"
        );
        assert!(
            one(with_ref(attachment(MediaKind::Voice, 10), |a| {
                a.blurhash = Some("LEHV6nWB".into());
            })),
            "BlurHash on a voice message"
        );
        assert!(
            one(with_ref(photo(), |a| a.blurhash = Some("a".repeat(65)))),
            "BlurHash of 65 bytes"
        );
        assert!(
            one(with_ref(photo(), |a| a.blurhash = Some("ab cd".into()))),
            "BlurHash outside its alphabet"
        );
        assert!(
            one(with_ref(photo(), |a| a.mime = "image/\u{e9}".into())),
            "MIME not ASCII"
        );
        let mut gif_kind = photo();
        gif_kind.kind = MediaKind::Gif.as_u8();
        assert!(one(gif_kind), "a provider kind with an attachment source");
        assert!(
            matches!(
                ExtContent::decode(
                    KIND_ATTACHMENTS,
                    &encode(&(
                        vec![photo()],
                        "a".repeat(MAX_TEXT_LEN + 1),
                        None::<MessageRef>,
                        None::<u32>
                    ))
                ),
                Err(CoreError::TooLarge)
            ),
            "long caption"
        );
    }

    /// A reference a modified client could send is bounded: a file name
    /// only as `clean_file_name` leaves it (no path separator, no `.` or
    /// `..`, no bidi or filler character, nothing to trim), a MIME type,
    /// a pixel size for a photo or a video, a video of at most a day. Each
    /// refuses the album, and its copy to my devices alike.
    #[test]
    fn attachment_ref_bounds() {
        let refused = |media: MediaRef| {
            [
                album(vec![media.clone()]),
                ExtContent::SyncAttachments {
                    to: Fingerprint([3; 32]),
                    items: vec![media],
                    caption: String::new(),
                    reply_to: None,
                    ttl_secs: None,
                },
            ]
            .into_iter()
            .all(|c| {
                let (k, _, data) = body_of(&c);
                matches!(ExtContent::decode(k, &data), Err(CoreError::Malformed(_)))
            })
        };
        let file = |name: &str| {
            with_ref(attachment(MediaKind::File, 10), |a| {
                a.file_name = Some(name.into());
            })
        };
        assert!(!refused(file("rapport final.pdf")), "a clean name");
        assert!(!refused(file("...")), "dots only, not . nor ..");
        for name in [
            "../../etc/passwd",
            "a/b.pdf",
            "a\\b.pdf",
            ".",
            "..",
            "Facture\u{202E}fdp.exe",
            "facture\u{3164}\u{3164}.pdf.exe",
            "a\u{E0041}.pdf",
            " a.pdf",
            "a.pdf ",
            "a  b.pdf",
        ] {
            assert!(refused(file(name)), "{name:?}");
        }
        let photo = || attachment(MediaKind::Photo, 2_000_000);
        let video = || attachment(MediaKind::Video, 2_000_000);
        assert!(refused(with_ref(photo(), |a| a.mime.clear())), "empty MIME");
        for (w, h) in [(0, 720), (1280, 0), (0, 0)] {
            let mut p = photo();
            (p.width, p.height) = (w, h);
            assert!(refused(p), "photo {w}x{h}");
            let mut v = video();
            (v.width, v.height) = (w, h);
            assert!(refused(v), "video {w}x{h}");
        }
        // A file or a voice message has no pixel size to give.
        let mut f = file("a.pdf");
        (f.width, f.height) = (0, 0);
        assert!(!refused(f), "file 0x0");
        assert!(
            !refused(with_ref(video(), |a| a.duration_ms = Some(MAX_VIDEO_MS))),
            "a day of video"
        );
        assert!(
            refused(with_ref(video(), |a| a.duration_ms = Some(MAX_VIDEO_MS + 1))),
            "a day and a millisecond"
        );
        assert!(
            refused(with_ref(video(), |a| a.duration_ms = Some(u32::MAX))),
            "49 days"
        );
    }

    /// `media` with source `source`.
    fn with_source(mut media: MediaRef, source: MediaSource) -> MediaRef {
        media.source = source;
        media
    }

    #[test]
    fn album_keeps_unknown_kinds_and_sources() {
        let unknown = MediaSource::Unknown {
            tag: 3,
            payload: vec![1, 2, 3],
        };
        let mut future = with_source(attachment(MediaKind::Photo, 10), unknown.clone());
        future.kind = 9;
        let c = album(vec![
            attachment(MediaKind::Photo, 10),
            future,
            with_source(attachment(MediaKind::Photo, 10), unknown),
        ]);
        let (k, _, data) = body_of(&c);
        assert_eq!(ExtContent::decode(k, &data).unwrap(), Some(c));
        // A future kind with an attachment source is kept too.
        let mut later = attachment(MediaKind::File, 10);
        later.kind = 9;
        let c = album(vec![later]);
        let (k, _, data) = body_of(&c);
        assert_eq!(ExtContent::decode(k, &data).unwrap(), Some(c));
    }

    #[test]
    fn attachment_ref_debug_hides_key_name_and_holders() {
        let media = attachment(MediaKind::File, 10);
        let shown = format!("{media:?}");
        assert!(!shown.contains("rapport"), "{shown}");
        assert!(!shown.contains("192.0.2.1"), "{shown}");
        assert!(!shown.contains("[7, 7"), "{shown}");
        assert!(shown.contains("holders: 1"), "{shown}");
        assert_eq!(
            format!("{:?}", album(vec![media])),
            "Attachments(<1 items>)"
        );
    }

    #[test]
    fn preview_kind_and_count() {
        use crate::media::{AttachmentPreview, attachment_preview};
        let photo = attachment(MediaKind::Photo, 10);
        assert_eq!(
            attachment_preview(&[photo.clone(), photo.clone(), photo.clone()]),
            Some(AttachmentPreview {
                kind: MediaKind::Photo,
                count: 3,
                mixed: false
            })
        );
        assert_eq!(
            attachment_preview(&[photo.clone(), attachment(MediaKind::Video, 10)]),
            Some(AttachmentPreview {
                kind: MediaKind::Photo,
                count: 2,
                mixed: true
            })
        );
        assert_eq!(attachment_preview(&[]), None);
        assert_eq!(attachment_preview(&[media_ref(1, 1, "a")]), None);
        assert_eq!(MediaKind::Voice.preview(), "Voice message");
        assert!(MediaKind::File.is_attachment() && !MediaKind::Meme.is_attachment());
    }
}
