//! Core errors. No external input may cause a panic.

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("cryptographic error")]
    Crypto,
    #[error("invalid signature")]
    InvalidSignature,
    #[error("malformed data: {0}")]
    Malformed(&'static str),
    #[error("data too large")]
    TooLarge,
    #[error("unknown contact")]
    UnknownContact,
    #[error("no session")]
    NoSession,
    #[error("expired")]
    Expired,
    #[error("database locked")]
    StoreLocked,
    #[error("storage error: {0}")]
    Store(String),
    #[error("invalid recovery phrase")]
    InvalidPhrase,
    #[error("this device does not hold the root key")]
    NotAdmin,
    /// Device awaiting linking (`begin_link` without `finish_link`):
    /// local state, never caused by the content of a packet.
    #[error("device awaiting linking")]
    LinkPending,
    /// Linking refused; the reason is a fixed text. No state modified.
    #[error("linking refused: {0}")]
    Link(&'static str),
    /// The root key was sent to another of my devices and its receipt is
    /// not yet acknowledged: no linking and no second transfer meanwhile.
    #[error("admin transfer pending")]
    AdminTransferPending,
    /// A newer device list signed by my root no longer contains this
    /// device: it can only receive and read.
    #[error("this device was removed from the account")]
    DeviceRemoved,
    /// The administrator cannot leave on its own: it hands the root key to
    /// another device first (`transfer_and_leave`).
    #[error("this device is the administrator")]
    IsAdmin,
    /// `retry_message`: no delivery of the message to the contact's devices
    /// is `NotDelivered`. Added last.
    #[error("nothing to retry")]
    NothingToRetry,
    /// The contact is blocked: nothing is sent to it, and its card is not
    /// added again until it is unblocked. Added last.
    #[error("contact blocked")]
    ContactBlocked,
    /// A reaction carries more than 20 emoji. Added last.
    #[error("too many emoji")]
    TooManyEmoji,
    /// Not exactly one emoji, or a duplicate in a reaction. Added last.
    #[error("invalid emoji")]
    InvalidEmoji,
    /// The message a reply or reaction points at is not in the conversation.
    /// Added last.
    #[error("message not found")]
    MessageNotFound,
    /// An ephemeral delay outside `MIN_TTL_SECS..=MAX_TTL_SECS`. Added last.
    #[error("invalid ephemeral delay")]
    InvalidTtl,
    /// An invite to this person was sent less than 24 hours ago, by this
    /// device or another of mine: possible again at `retry_at` (Unix
    /// seconds). Added last.
    #[error("invite sent less than 24 hours ago")]
    TooSoon { retry_at: u64 },
    /// This device was restored from the recovery phrase and has not yet
    /// read its contacts backup from the nodes (`Core::finish_restore`):
    /// turning the backup on now could overwrite the good one with an
    /// empty list. Added last.
    #[error("contacts backup restore pending")]
    RestorePending,
    /// This device holds the root, sealed to its protection key, and the
    /// app has not unlocked it (`Core::unlock_root`, after Face ID or the
    /// device passcode). Added last.
    #[error("root key locked")]
    RootLocked,
    /// The contact's key bundle is too old to open a session with (issued
    /// more than 37 days ago, spec §2): the contact has to send a newer
    /// card. Added last.
    #[error("contact card too old")]
    StaleCard,
    /// A device of the card (its full `DeviceId`) already belongs to the
    /// contact `by` (spec B4): the app names that contact. Added last.
    #[error("device already associated with another contact")]
    DeviceTaken { by: crate::identity::Fingerprint },
    /// The database was written by an earlier version of Barking: nothing
    /// is migrated (blank slate), it is refused untouched. The app erases
    /// it and starts onboarding again. Added last.
    #[error("database written by an earlier version")]
    IncompatibleStore,
    /// A local attachment file could not be read, written or moved (the
    /// text names the operation, never the path). Added last.
    #[error("attachment file error: {0}")]
    File(&'static str),
    /// A queued share batch that is gone (`Core::complete_queued`): every
    /// message of it erased or stranded, or the batch already completed.
    /// Added last.
    #[error("not found")]
    NotFound,
    /// A card without a valid identity stamp (anti-abuse spec F3 §7.3):
    /// not added. Added last.
    #[error("card without a valid identity stamp")]
    InvalidStamp,
    /// My identity is excluded by the moderation bulletin (anti-abuse spec
    /// §6.6): nothing is sent; reception goes on. Added last.
    #[error("identity excluded")]
    IdentityExcluded,
    /// The contact's identity is excluded by the moderation bulletin:
    /// nothing is sent to it; its conversation stays readable. Added last.
    #[error("contact excluded")]
    ContactExcluded,
}

impl From<barking_packet::PacketError> for CoreError {
    fn from(e: barking_packet::PacketError) -> Self {
        match e {
            barking_packet::PacketError::Malformed(m) => CoreError::Malformed(m),
            barking_packet::PacketError::TooLarge => CoreError::TooLarge,
        }
    }
}

pub type Result<T> = core::result::Result<T, CoreError>;
