//! Errors seen by the apps. The detail goes to the logs, never to the
//! interface (spec §11.1): it holds no message content.

use barking_core::CoreError;
use barking_net::media::MediaError;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum BarkingError {
    /// The database lock was not obtained in time (the other process holds it).
    #[error("database locked by another process")]
    Locked,
    #[error("not found")]
    NotFound,
    #[error("invalid input: {detail}")]
    InvalidInput { detail: String },
    #[error("storage error: {detail}")]
    Storage { detail: String },
    #[error("network error: {detail}")]
    Network { detail: String },
    #[error("internal error: {detail}")]
    Internal { detail: String },
    /// Device linking refused; the reason is a stable code, never text.
    #[error("link refused: {reason:?}")]
    LinkRefused { reason: LinkReason },
    /// The root key was sent to another device and its receipt is not yet
    /// acknowledged: no linking and no second transfer meanwhile.
    #[error("admin transfer pending")]
    AdminTransferPending,
    /// This device was removed from the account by a newer device list: it
    /// can only receive and read.
    #[error("device removed from the account")]
    DeviceRemoved,
    /// The administrator cannot leave on its own: it hands the root key to
    /// another device first (`transfer_and_leave`).
    #[error("this device is the administrator")]
    IsAdmin,
    /// The message is not `NotDelivered` (it left or is still waiting):
    /// nothing to send again.
    #[error("nothing to retry")]
    NothingToRetry,
    /// No session with any device of the contact (every device left their
    /// card): the message cannot be sealed again. Added last.
    #[error("no session")]
    NoSession,
    /// The contact is blocked: nothing is sent to it, and its card is not
    /// added again until it is unblocked. Added last.
    #[error("contact blocked")]
    ContactBlocked,
    /// A set of reactions over the limit of 20 emoji. Added last.
    #[error("too many emoji")]
    TooManyEmoji,
    /// A reaction that is not one emoji (several, text, too long, empty).
    /// Added last.
    #[error("invalid emoji")]
    InvalidEmoji,
    /// No such message in a conversation: a reply or a reaction to a row that
    /// is gone, never existed, or has no identifier the other side knows.
    /// Added last.
    #[error("message not found")]
    MessageNotFound,
    /// Refused until `retry_at` (Unix seconds): an invite to the same person
    /// less than 24 hours after the last one. Added last.
    #[error("too soon")]
    TooSoon { retry_at: u64 },
    /// A media call failed: `kind` says what the interface shows;
    /// `retry_after_secs` is the wait for `RateLimited`, 0 otherwise.
    /// Added last.
    #[error("media error: {kind:?}")]
    Media {
        kind: MediaErrorKind,
        retry_after_secs: u32,
    },
    /// Only the device holding the root (the phrase) may do this: sign my
    /// card, manage the contacts backup. Added last.
    #[error("not the administrator")]
    NotAdmin,
    /// Recovered from the phrase, the contacts backup not read yet
    /// (`restore_contacts`, or `abandon_restore` to go on without it):
    /// the backup can be neither turned on nor erased meanwhile. Added last.
    #[error("restore pending")]
    RestorePending,
    /// Nodes served the backup but no copy of it opens with this phrase:
    /// the restore can be tried again later, or given up
    /// (`abandon_restore`). Added last.
    #[error("backup unreadable")]
    BackupUnreadable,
    /// This device holds the root, sealed behind the user's presence, and
    /// it is not unlocked: the app asks for Face ID (or the passcode),
    /// reads the protection key and calls `unlock_root`, then tries again.
    /// Added last.
    #[error("root locked")]
    RootLocked,
    /// The contact's card is too old to open a session: nothing was sent.
    /// The app says so where the action failed and offers no retry; only a
    /// new card helps. Added last.
    #[error("card too old")]
    StaleCard,
    /// A device of the card already belongs to another contact (spec B4):
    /// `name` is that contact's declared name (empty when unknown), shown
    /// with `fingerprint` by `DeclaredName.quoted`. Nothing was written.
    /// Added last.
    #[error("device already belongs to another contact")]
    DeviceTaken { name: String, fingerprint: String },
    /// The database was written by an earlier version of Barking and is not
    /// read (no migration): the app erases it, as a wipe does, and starts
    /// onboarding again. Added last.
    #[error("database from an earlier version")]
    IncompatibleStore,
    /// My identity is excluded by the moderation bulletin (anti-abuse spec
    /// §6.6): nothing is sent; reception goes on. Added last.
    #[error("identity excluded")]
    IdentityExcluded,
    /// The contact's identity is excluded by the moderation bulletin:
    /// nothing is sent to it. Added last.
    #[error("contact excluded")]
    ContactExcluded,
}

/// Why a media call failed (spec GIF §6.6, §7; spec media §6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MediaErrorKind {
    /// Media are not turned on for this provider: nothing was sent.
    NotEnabled,
    /// No key for this provider in this build, or the provider refuses it.
    NotConfigured,
    Offline,
    Unreachable,
    /// The provider's quota: retry after `retry_after_secs`.
    RateLimited,
    /// Removed, above the content filter, or an unknown provider.
    NotFound,
    TooLarge,
    /// A reply this client does not understand.
    Malformed,
    /// A kind this client does not know, or that the provider does not
    /// serve: nothing was sent. Added last.
    Unsupported,
}

impl From<MediaError> for BarkingError {
    fn from(e: MediaError) -> Self {
        let (kind, retry_after_secs) = match e {
            MediaError::NotEnabled => (MediaErrorKind::NotEnabled, 0),
            MediaError::NotConfigured => (MediaErrorKind::NotConfigured, 0),
            MediaError::Offline => (MediaErrorKind::Offline, 0),
            MediaError::Unreachable | MediaError::NotConnected => (MediaErrorKind::Unreachable, 0),
            MediaError::RateLimited { retry_after_secs } => {
                (MediaErrorKind::RateLimited, retry_after_secs)
            }
            MediaError::NotFound => (MediaErrorKind::NotFound, 0),
            MediaError::Unsupported => (MediaErrorKind::Unsupported, 0),
            MediaError::TooLarge => (MediaErrorKind::TooLarge, 0),
            MediaError::Malformed => (MediaErrorKind::Malformed, 0),
        };
        BarkingError::Media {
            kind,
            retry_after_secs,
        }
    }
}

/// Why a link step was refused (spec iOS messaging §5.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum LinkReason {
    /// The offer is older than its 10 minutes.
    Expired,
    /// The offer was already used, or replaced by a newer one.
    Used,
    /// The request or bundle does not belong to this offer or identity.
    Mismatch,
    /// Not a link file, or too large.
    Unreadable,
    /// This device is not waiting for a link.
    NoPending,
    /// Only the device holding the root can link new ones.
    NotAdmin,
}

impl BarkingError {
    /// A core error met during a link step.
    pub(crate) fn from_link(e: CoreError) -> Self {
        let reason = match e {
            CoreError::Link("offer expired") => LinkReason::Expired,
            CoreError::Link("offer missing or already used") => LinkReason::Used,
            CoreError::Link(
                "unreadable link file" | "link file too large" | "link bundle too large",
            ) => LinkReason::Unreadable,
            CoreError::Link("no pending link") => LinkReason::NoPending,
            CoreError::NotAdmin => LinkReason::NotAdmin,
            CoreError::Link(_) | CoreError::InvalidSignature | CoreError::Malformed(_) => {
                LinkReason::Mismatch
            }
            other => return other.into(),
        };
        BarkingError::LinkRefused { reason }
    }
}

impl BarkingError {
    pub(crate) fn invalid(detail: impl Into<String>) -> Self {
        BarkingError::InvalidInput {
            detail: detail.into(),
        }
    }

    pub(crate) fn storage(detail: impl ToString) -> Self {
        BarkingError::Storage {
            detail: detail.to_string(),
        }
    }

    pub(crate) fn internal(detail: impl ToString) -> Self {
        BarkingError::Internal {
            detail: detail.to_string(),
        }
    }
}

impl From<CoreError> for BarkingError {
    fn from(e: CoreError) -> Self {
        let detail = e.to_string();
        match e {
            CoreError::Malformed("alias already used by another contact") => {
                BarkingError::invalid("alias taken")
            }
            CoreError::InvalidSignature
            | CoreError::Malformed(_)
            | CoreError::TooLarge
            | CoreError::InvalidTtl
            | CoreError::InvalidStamp
            | CoreError::InvalidPhrase => BarkingError::InvalidInput { detail },
            CoreError::UnknownContact | CoreError::NotFound => BarkingError::NotFound,
            CoreError::StoreLocked | CoreError::Store(_) | CoreError::File(_) => {
                BarkingError::Storage { detail }
            }
            CoreError::AdminTransferPending => BarkingError::AdminTransferPending,
            CoreError::DeviceRemoved => BarkingError::DeviceRemoved,
            CoreError::IsAdmin => BarkingError::IsAdmin,
            CoreError::NothingToRetry => BarkingError::NothingToRetry,
            CoreError::NoSession => BarkingError::NoSession,
            CoreError::ContactBlocked => BarkingError::ContactBlocked,
            CoreError::IdentityExcluded => BarkingError::IdentityExcluded,
            CoreError::ContactExcluded => BarkingError::ContactExcluded,
            CoreError::TooManyEmoji => BarkingError::TooManyEmoji,
            CoreError::InvalidEmoji => BarkingError::InvalidEmoji,
            CoreError::MessageNotFound => BarkingError::MessageNotFound,
            CoreError::TooSoon { retry_at } => BarkingError::TooSoon { retry_at },
            CoreError::NotAdmin => BarkingError::NotAdmin,
            CoreError::RestorePending => BarkingError::RestorePending,
            CoreError::RootLocked => BarkingError::RootLocked,
            CoreError::StaleCard => BarkingError::StaleCard,
            CoreError::IncompatibleStore => BarkingError::IncompatibleStore,
            // The name needs the store: `device::device_taken` fills it in
            // where a card is added.
            CoreError::DeviceTaken { by } => BarkingError::DeviceTaken {
                name: String::new(),
                fingerprint: by.to_string(),
            },
            _ => BarkingError::Internal { detail },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_errors_keep_their_kind_and_wait() {
        assert!(matches!(
            BarkingError::from(MediaError::RateLimited {
                retry_after_secs: 42
            }),
            BarkingError::Media {
                kind: MediaErrorKind::RateLimited,
                retry_after_secs: 42
            }
        ));
        assert!(matches!(
            BarkingError::from(MediaError::NotFound),
            BarkingError::Media {
                kind: MediaErrorKind::NotFound,
                retry_after_secs: 0
            }
        ));
    }

    /// A connection never opened reads as unreachable: the app says the
    /// same thing; only Transparency tells them apart (it counts neither).
    #[test]
    fn not_connected_is_shown_as_unreachable() {
        assert!(matches!(
            BarkingError::from(MediaError::NotConnected),
            BarkingError::Media {
                kind: MediaErrorKind::Unreachable,
                retry_after_secs: 0
            }
        ));
    }

    /// The backup's refusals keep their own variant (they were `Internal`).
    #[test]
    fn backup_errors_keep_their_own_variant() {
        assert!(matches!(
            BarkingError::from(CoreError::NotAdmin),
            BarkingError::NotAdmin
        ));
        assert!(matches!(
            BarkingError::from(CoreError::RestorePending),
            BarkingError::RestorePending
        ));
        // A link step still names its own reason.
        assert!(matches!(
            BarkingError::from_link(CoreError::NotAdmin),
            BarkingError::LinkRefused {
                reason: LinkReason::NotAdmin
            }
        ));
    }

    /// A database of an earlier version keeps its own variant: the app
    /// erases it and starts onboarding again.
    #[test]
    fn incompatible_store_keeps_its_own_variant() {
        assert!(matches!(
            BarkingError::from(CoreError::IncompatibleStore),
            BarkingError::IncompatibleStore
        ));
    }

    /// A card too old for a session keeps its own variant (it was `Internal`).
    #[test]
    fn stale_card_keeps_its_own_variant() {
        assert!(matches!(
            BarkingError::from(CoreError::StaleCard),
            BarkingError::StaleCard
        ));
    }

    /// Something gone (a queued batch completed or dropped) is `NotFound`
    /// (it was `Internal`): the app's preparer drops its work.
    #[test]
    fn not_found_keeps_its_own_variant() {
        assert!(matches!(
            BarkingError::from(CoreError::NotFound),
            BarkingError::NotFound
        ));
    }

    /// A device conflict keeps its own variant and names the holder.
    #[test]
    fn device_taken_names_the_holder() {
        let by = barking_core::identity::Fingerprint([7; 32]);
        assert!(matches!(
            BarkingError::from(CoreError::DeviceTaken { by }),
            BarkingError::DeviceTaken { name, fingerprint }
                if name.is_empty() && fingerprint == by.to_string()
        ));
    }

    /// The apps recognize a card too large for an invitation by this exact
    /// detail (Swift `BarkingError.isCardTooLarge`).
    #[test]
    fn too_large_is_invalid_input_data_too_large() {
        assert!(matches!(
            BarkingError::from(CoreError::TooLarge),
            BarkingError::InvalidInput { detail } if detail == "data too large"
        ));
    }
}
