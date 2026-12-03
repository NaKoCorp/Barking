//! Media types shared by the message contents and the stored settings.
//!
//! A media (GIF, sticker, clip, meme) travels as a reference (kind, source,
//! size), never as bytes: each device loads it from the provider itself.

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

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
        }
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

/// Where a media is loaded from. On the wire: `(tag, payload)`, the payload
/// of a provider source being the postcard of `(provider, id)`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MediaSource {
    /// An identifier at a provider. `provider` is the raw number, kept as is
    /// so an unknown provider survives.
    Provider { provider: u8, id: String },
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
            Self::Unknown { tag, payload } => (tag, payload).serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MediaSource {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (tag, payload) = <(u8, Vec<u8>)>::deserialize(deserializer)?;
        if tag != SOURCE_PROVIDER {
            return Ok(Self::Unknown { tag, payload });
        }
        let ((provider, id), rest) = postcard::take_from_bytes(&payload)
            .map_err(|_| D::Error::custom("media provider source"))?;
        if !rest.is_empty() {
            return Err(D::Error::custom("extra bytes in the media provider source"));
        }
        Ok(Self::Provider { provider, id })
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
