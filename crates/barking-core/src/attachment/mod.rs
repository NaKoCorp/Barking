//! Attachments (spec partie B): files of up to 200 MiB, encrypted end to
//! end in 4 MiB chunks stored on 3 nodes; the message carries only a
//! reference. This module holds the limits, the chunk crypto and the local
//! files.

pub mod crypto;
pub mod files;

/// Largest file an attachment carries: 200 MiB.
pub const MAX_ATTACHMENT_BYTES: u64 = 200 << 20;
/// Plaintext bytes of a chunk (the last one may be shorter): 4 MiB.
pub const CHUNK_BYTES: u64 = 4 << 20;
/// Most chunks of an attachment (`MAX_ATTACHMENT_BYTES / CHUNK_BYTES`).
pub const MAX_CHUNKS: u16 = 50;
/// Nodes an attachment is placed on.
pub const HOLDERS: usize = 3;
/// Holders every chunk must sit on before the message is sealed.
pub const MIN_HOLDERS: usize = 2;
/// Longest a node keeps a chunk, and the lifetime of a reference: 7 days.
pub const LIFETIME_SECS: u64 = 604_800;
/// Most attachments in one message (an album).
pub const MAX_ALBUM: usize = 10;
/// Most recipients one upload is shared with.
pub const MAX_RECIPIENTS: usize = 5;
/// Re-upload budget per UTC day, all contacts together: 500 MiB.
pub const REUPLOAD_BYTES_PER_DAY: u64 = 500 << 20;
/// Above this size, a re-upload waits for Wi-Fi: 20 MiB.
pub const WIFI_ONLY_ABOVE: u64 = 20 << 20;
/// Largest file downloaded automatically: 10 MiB.
pub const AUTO_FILE_MAX: u64 = 10 << 20;
/// Most "ask again" requests per attachment.
pub const MAX_ASKS: u8 = 3;
/// Shortest delay between two "ask again" requests: one day.
pub const ASK_INTERVAL_SECS: u64 = 86_400;
/// An upload with no chunk accepted for this long fails: one day.
pub const UPLOAD_GIVE_UP_SECS: u64 = 86_400;
/// Metadata removed before sending (bit set given by the app): location.
pub const STRIPPED_LOCATION: u8 = 1;
/// Metadata removed before sending: device (make, model, software).
pub const STRIPPED_DEVICE: u8 = 2;
/// Metadata removed before sending: capture date.
pub const STRIPPED_DATE: u8 = 4;
