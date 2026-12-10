//! Attachments (spec partie B): files of up to 200 MiB, encrypted end to
//! end in 4 MiB chunks stored on 3 nodes; the message carries only a
//! reference. This module holds the limits, the chunk crypto and the local
//! files, and the automatic download policy.

pub mod crypto;
pub mod files;
pub mod name;

pub use name::clean_file_name;

use crate::media::MediaKind;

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
/// Re-upload budget per UTC day for the "ask again" requests of one
/// contact, out of `REUPLOAD_BYTES_PER_DAY`: 200 MiB, so that one contact
/// asking for every media it got never takes the whole day's budget (the
/// resends to the others still go), while its largest attachment
/// (`MAX_ATTACHMENT_BYTES`) can still be answered.
pub const ASK_REUPLOAD_BYTES_PER_CONTACT: u64 = 200 << 20;
/// Clock skew allowed on an expiry another device gives (a reference, a
/// renewal): at most `LIFETIME_SECS` plus this after the time it is read.
pub const EXPIRY_SKEW_SECS: u64 = 3_600;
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

/// The network a transfer would use, as the app sees it (plan, "network
/// kind"): Low Data Mode is `Constrained` whatever the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetKind {
    Wifi,
    Cellular,
    Constrained,
}

/// Whether a received attachment downloads by itself or waits for a touch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadPolicy {
    Auto,
    OnDemand,
}

/// The automatic download table of the spec (partie B, "Téléchargement
/// automatique") for an attachment of `kind` and `size` bytes on `net`:
/// a photo on Wi-Fi and cellular, a voice message always, a video on Wi-Fi
/// only, a file of at most `AUTO_FILE_MAX` on Wi-Fi and cellular, a larger
/// file never; nothing but a voice message in Low Data Mode. A kind that is
/// no attachment waits.
#[must_use]
pub fn download_policy(kind: MediaKind, size: u64, net: NetKind) -> DownloadPolicy {
    let auto = match kind {
        MediaKind::Voice => true,
        MediaKind::Photo => net != NetKind::Constrained,
        MediaKind::Video => net == NetKind::Wifi,
        MediaKind::File => size <= AUTO_FILE_MAX && net != NetKind::Constrained,
        MediaKind::Gif | MediaKind::Sticker | MediaKind::Clip | MediaKind::Meme => false,
    };
    if auto {
        DownloadPolicy::Auto
    } else {
        DownloadPolicy::OnDemand
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 15 cells of the spec table, a file at the limit and one byte
    /// over it among them.
    #[test]
    fn download_policy_table() {
        use DownloadPolicy::{Auto, OnDemand};
        let small = AUTO_FILE_MAX;
        let big = AUTO_FILE_MAX + 1;
        let table = [
            (MediaKind::Photo, 1_000, [Auto, Auto, OnDemand]),
            (MediaKind::Voice, 1_000, [Auto, Auto, Auto]),
            (MediaKind::Video, 1_000, [Auto, OnDemand, OnDemand]),
            (MediaKind::File, small, [Auto, Auto, OnDemand]),
            (MediaKind::File, big, [OnDemand, OnDemand, OnDemand]),
        ];
        for (kind, size, row) in table {
            for (net, want) in [NetKind::Wifi, NetKind::Cellular, NetKind::Constrained]
                .into_iter()
                .zip(row)
            {
                assert_eq!(
                    download_policy(kind, size, net),
                    want,
                    "{kind:?} {size} {net:?}"
                );
            }
        }
        assert_eq!(small, 10 << 20);
    }
}
