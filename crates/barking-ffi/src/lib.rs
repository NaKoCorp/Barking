//! Bindings of the Barking core for the iOS and Android apps (spec iOS
//! foundations §3). The only surface the apps see: every exported function
//! is blocking, takes the database lock for the duration of the call and
//! never lets a panic cross into Swift or Kotlin.

mod attachments;
mod contacts;
mod delivery;
mod device;
mod error;
mod identity;
mod link;
mod lock;
mod log;
mod media;
mod messages;
mod net;
mod nodes;
mod push;
mod reactions;
mod report;
mod requests;
mod rescue;
mod route;

use std::panic::{UnwindSafe, catch_unwind};

pub use attachments::{
    AskOutcome, AttachmentInfo, AttachmentInput, AttachmentKind, AttachmentPhase,
    AttachmentPreview, QueuedBatch, QueuedInput, QueuedItem, ShareTarget, TransferSummary,
    attachment_auto_download,
};
pub use contacts::{
    CardPreview, ContactAvatar, ContactAvatarEntry, avatar_photo_max_bytes, inspect_card,
    inspect_card_text,
};
pub use delivery::{
    DeleteOutcome, Delivery, DeliveryChange, DeliveryCounts, DeliveryRowInfo, DeliveryState,
    DeliveryUpdate, DeviceDelivery, MessageDelivery, OwnCopies, PendingKind, PendingMessage,
    PendingPackets, PendingSync, ReactionDelivery, RelayHop,
};
pub use device::{
    Contact, CreatedDevice, Device, DeviceConfig, Message, NetworkKind, RootState, create_device,
    device_exists,
};
pub use error::{BarkingError, LinkReason, MediaErrorKind};
pub use identity::{
    BackupError, BackupStatus, EraseSummary, MyDeviceInfo, RemovedInfo, RestoreSummary,
    bip39_words, recover_device,
};
pub use link::{PendingLink, begin_link, inspect_link_request};
pub use log::{LogEntry, log_arg_tokens, log_keys};
pub use media::{
    MediaDataInfo, MediaFormatInfo, MediaInfo, MediaKindInfo, MediaPageInfo, MediaProviderInfo,
    MediaResultInfo, MediaSettingsInfo, MediaSlotInfo, MediaUnavailableInfo, MediaUsageDayInfo,
};
pub use messages::{ChatSummary, DeviceChange, KeyChange, UnreadCount};
pub use net::{LeaveState, NewMessage, NewRequest, SyncSummary};
pub use nodes::{
    AvoidReason, BlockedNode, DefaultNode, FillTierView, NodeDetail, NodeInfo, NodeOriginKind,
    NodeReportView, OriginVerdictView, OriginView, PushLinkView, Reliability,
};
pub use push::{NotificationPrefs, PushPreview, PushSettings, WakeNode, WakeStatus};
pub use reactions::{NewReaction, Quote, ReactionChip, excerpt};
pub use report::{
    ModerationStatus, ReportAttachment, ReportCategory, ReportFile, ReportableMessage,
};
pub use requests::{ContactRequestInfo, InviteLine, InviteStatus, RequestOverflow};
pub use rescue::{RelayListUsage, RescueResult};
pub use route::RouteStepInfo;

uniffi::setup_scaffolding!();

/// Runs one exported call: a panic becomes `Internal`, without its message
/// (it may hold data).
pub(crate) fn guard<T>(
    f: impl FnOnce() -> Result<T, BarkingError> + UnwindSafe,
) -> Result<T, BarkingError> {
    catch_unwind(f).unwrap_or_else(|_| Err(BarkingError::internal("panic")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_becomes_internal() {
        let r: Result<(), BarkingError> = guard(|| panic!("secret detail"));
        match r {
            Err(BarkingError::Internal { detail }) => assert!(!detail.contains("secret")),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn retry_errors_keep_their_own_variant() {
        use barking_core::CoreError;
        assert!(matches!(
            BarkingError::from(CoreError::NoSession),
            BarkingError::NoSession
        ));
        assert!(matches!(
            BarkingError::from(CoreError::NothingToRetry),
            BarkingError::NothingToRetry
        ));
    }
}
