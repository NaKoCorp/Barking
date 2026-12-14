//! barking-core: core of the Barking messenger (no network, no platform).

pub mod admission;
pub mod attachment;
pub mod contact;
pub mod content;
pub mod core;
pub mod crypto;
pub mod emoji;
pub mod envelope;
pub mod error;
pub mod fragment {
    //! Fragmentation: re-exported from `barking-packet`.
    pub use barking_packet::fragment::*;
}
pub mod handshake;
pub mod identity;
pub mod mailbox;
pub mod media;
pub mod moderation;
pub mod packet {
    //! Universal packet: re-exported from `barking-packet`.
    pub use barking_packet::*;
}
pub mod ratchet;
pub mod report;
pub mod stamp;
pub mod store;
pub mod transparency;

pub use self::core::{
    Accepted, ContactRequest, ContactSummary, Core, DeleteOutcome, HistoryArchive, InviteState,
    LeaveState, LinkBundle, LinkOffer, LinkOutcome, LinkRequest, MyDevice, ReceiveOutcome,
    RequestOverflow, RequestResolution, RouteEntry, RouteStep, SyncKind, WatchedMailboxes,
    parse_fingerprint,
};
pub use self::core::{MAX_ARCHIVE_BYTES, MAX_LINK_BUNDLE_BYTES, MAX_LINK_FILE_BYTES};
pub use error::{CoreError, Result};
