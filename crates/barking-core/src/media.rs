//! Media types shared by the message contents and the stored settings.
//!
//! A media (GIF, sticker, clip, meme) travels as a reference (kind, source,
//! size), never as bytes: each device loads it from the provider itself. An
//! attachment (photo, video, voice message, file; spec partie B) travels as
//! a reference too: its key, layout and holders ([`AttachmentRef`]), the
//! encrypted bytes sitting on nodes.

use core::fmt;
use std::collections::BTreeMap;
use std::net::SocketAddr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

use crate::attachment::crypto::FileKey;
use crate::identity::DeviceId;

/// What a notification or a conversation row shows for a media whose kind
/// this client does not know.
pub const UNKNOWN_MEDIA_PREVIEW: &str = "Media";

/// Longest media identifier, in bytes.
pub const MAX_MEDIA_ID_LEN: usize = 64;

/// Kind of a media. Numbers are the wire values; 0 is never valid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaKind {
    Gif = 1,
    Sticker = 2,
    Clip = 3,
    Meme = 4,
    Photo = 5,
    Video = 6,
    Voice = 7,
    File = 8,
}

impl MediaKind {
    /// The kind numbered `value`, if this client knows it.
    #[must_use]
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Gif),
            2 => Some(Self::Sticker),
            3 => Some(Self::Clip),
            4 => Some(Self::Meme),
            5 => Some(Self::Photo),
            6 => Some(Self::Video),
            7 => Some(Self::Voice),
            8 => Some(Self::File),
            _ => None,
        }
    }

    /// Number of the kind on the wire.
    #[must_use]
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    /// What a notification of a received media of this kind shows in place
    /// of a text.
    #[must_use]
    pub fn preview(self) -> &'static str {
        match self {
            Self::Gif => "GIF",
            Self::Sticker => "Sticker",
            Self::Clip => "Clip",
            Self::Meme => "Meme",
            Self::Photo => "Photo",
            Self::Video => "Video",
            Self::Voice => "Voice message",
            Self::File => "File",
        }
    }

    /// Whether this kind is an attachment, carried by an
    /// [`MediaSource::Attachment`], rather than a provider's media.
    #[must_use]
    pub fn is_attachment(self) -> bool {
        matches!(self, Self::Photo | Self::Video | Self::Voice | Self::File)
    }
}

/// A media provider this client knows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaProviderId {
    Klipy = 1,
}

impl MediaProviderId {
    /// The provider numbered `value`, if this client knows it.
    #[must_use]
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Klipy),
            _ => None,
        }
    }

    /// Number of the provider on the wire.
    #[must_use]
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    /// Name shown to the user.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Klipy => "Klipy",
        }
    }
}

/// Oldest version of a provider's warning that still counts as consent:
/// an older accepted version is treated as not enabled until the user
/// accepts the current text.
pub const MIN_MEDIA_WARNING_VERSION: u16 = 2;

/// Wire tag of [`MediaSource::Provider`].
const SOURCE_PROVIDER: u8 = 1;
/// Wire tag of [`MediaSource::Attachment`].
const SOURCE_ATTACHMENT: u8 = 2;

/// A node holding the chunks of an attachment: its full identifier, so the
/// recipient dials it with a pinned certificate and no lookup, and one
/// address (IPv4 first when it has one).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HolderNode {
    pub id: [u8; 32],
    pub addr: SocketAddr,
}

impl fmt::Debug for HolderNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // No address: nothing logs where a chunk sits.
        write!(f, "HolderNode(<node>)")
    }
}

/// Reference to an attachment, as a message carries it (spec partie B,
/// "Référence dans le message"): what a recipient needs to fetch, decrypt
/// and show the file. The chunk layout (`chunks`, `padded_size`) is bound
/// into every chunk's encryption, so a node cannot reorder or truncate.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentRef {
    /// The file key, wiped on drop; zero ([`FileKey::zero`]) in a history
    /// export, which never downloads.
    pub key: FileKey,
    /// Number of chunks: `chunk_count(padded_size)`.
    pub chunks: u16,
    /// Size after padding: `padded_size(size)`.
    pub padded_size: u64,
    /// Exact size of the file, in bytes.
    pub size: u64,
    /// BLAKE3 hash of the file (its `size` bytes, no padding), recorded by
    /// the sender as it imports the file (`attachments.plain_hash`). Every
    /// recipient holds the file key and could seal chunks of another
    /// plaintext that authenticate: a download is kept only once the whole
    /// file hashes to this.
    pub plain_hash: [u8; 32],
    /// MIME type: 1 to 64 printable ASCII bytes.
    pub mime: String,
    /// Length of a video or a voice message, in milliseconds.
    pub duration_ms: Option<u32>,
    /// Waveform of a voice message: 64 values of 4 bits.
    pub waveform: Option<[u8; 32]>,
    /// Name of a file: up to 255 bytes, already clean (`clean_file_name`).
    pub file_name: Option<String>,
    /// BlurHash preview of a photo or a video: up to 64 bytes.
    pub blurhash: Option<String>,
    /// The nodes holding the chunks, up to 3; none: no longer available.
    pub holders: Vec<HolderNode>,
    /// When the nodes drop the chunks (seconds since the epoch).
    pub expires_at: u64,
}

impl fmt::Debug for AttachmentRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // No key, no file name, no holder: sizes and display data only.
        f.debug_struct("AttachmentRef")
            .field("chunks", &self.chunks)
            .field("padded_size", &self.padded_size)
            .field("size", &self.size)
            .field("mime", &self.mime)
            .field("duration_ms", &self.duration_ms)
            .field("holders", &self.holders.len())
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Where a media is loaded from. On the wire: `(tag, payload)`, the payload
/// of a provider source being the postcard of `(provider, id)`, the one of
/// an attachment the postcard of its [`AttachmentRef`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MediaSource {
    /// An identifier at a provider. `provider` is the raw number, kept as is
    /// so an unknown provider survives.
    Provider { provider: u8, id: String },
    /// An attachment: chunks encrypted end to end on nodes.
    Attachment(Box<AttachmentRef>),
    /// A source this client does not know, kept so it is re-sent unchanged.
    Unknown { tag: u8, payload: Vec<u8> },
}

impl Serialize for MediaSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Provider { provider, id } => {
                let payload =
                    postcard::to_allocvec(&(provider, id)).map_err(serde::ser::Error::custom)?;
                (SOURCE_PROVIDER, payload).serialize(serializer)
            }
            Self::Attachment(attachment) => {
                // It holds the file key: wiped once copied out.
                let payload = Zeroizing::new(
                    postcard::to_allocvec(attachment).map_err(serde::ser::Error::custom)?,
                );
                (SOURCE_ATTACHMENT, &*payload).serialize(serializer)
            }
            Self::Unknown { tag, payload } => (tag, payload).serialize(serializer),
        }
    }
}

/// `T` from all of `payload`, no trailing byte.
fn from_payload<'de, T: Deserialize<'de>, E: serde::de::Error>(
    payload: &'de [u8],
    what: &'static str,
) -> Result<T, E> {
    let (value, rest) = postcard::take_from_bytes(payload).map_err(|_| E::custom(what))?;
    if !rest.is_empty() {
        return Err(E::custom(what));
    }
    Ok(value)
}

impl<'de> Deserialize<'de> for MediaSource {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (tag, payload) = <(u8, Vec<u8>)>::deserialize(deserializer)?;
        match tag {
            SOURCE_PROVIDER => {
                let (provider, id) = from_payload(&payload, "media provider source")?;
                Ok(Self::Provider { provider, id })
            }
            SOURCE_ATTACHMENT => {
                // It holds the file key: wiped once parsed.
                let payload = Zeroizing::new(payload);
                Ok(Self::Attachment(Box::new(from_payload(
                    &payload,
                    "attachment source",
                )?)))
            }
            _ => Ok(Self::Unknown { tag, payload }),
        }
    }
}

/// Reference to a media.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct MediaRef {
    /// Raw [`MediaKind`] number, kept as is so an unknown kind survives.
    pub kind: u8,
    pub source: MediaSource,
    pub width: u16,
    pub height: u16,
}

impl MediaRef {
    /// What a notification or a conversation row shows in place of a text:
    /// the kind's preview, [`UNKNOWN_MEDIA_PREVIEW`] for a kind this client
    /// does not know.
    #[must_use]
    pub fn preview(&self) -> &'static str {
        MediaKind::from_u8(self.kind).map_or(UNKNOWN_MEDIA_PREVIEW, MediaKind::preview)
    }
}

/// What a notification or a conversation row says of a message's
/// attachments; the app localizes it ("Photo", "3 photos", "3 items").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AttachmentPreview {
    /// Kind of the first attachment.
    pub kind: MediaKind,
    /// Number of attachments.
    pub count: u8,
    /// The attachments are not all of one kind.
    pub mixed: bool,
}

/// The preview of `items`, counting only attachments of a kind this client
/// knows; `None` when there is none.
#[must_use]
pub fn attachment_preview(items: &[MediaRef]) -> Option<AttachmentPreview> {
    let mut kinds = items
        .iter()
        .filter_map(|m| MediaKind::from_u8(m.kind).filter(|k| k.is_attachment()));
    let kind = kinds.next()?;
    let mut count: u8 = 1;
    let mut mixed = false;
    for k in kinds {
        count = count.saturating_add(1);
        mixed |= k != kind;
    }
    Some(AttachmentPreview { kind, count, mixed })
}

/// Consent given for one provider.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct MediaConsent {
    /// Version of the warning the user accepted.
    pub warning_version: u16,
    /// Device on which it was accepted.
    pub device: DeviceId,
    /// Date of the consent (seconds since the epoch).
    pub at: u64,
}

/// Media settings of the account, synced between my devices.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct MediaSettings {
    /// Consent per provider number.
    pub enabled: BTreeMap<u8, MediaConsent>,
    /// Load media without a tap.
    pub auto_load: bool,
    /// Play clips with their sound.
    pub clip_sound: bool,
}
