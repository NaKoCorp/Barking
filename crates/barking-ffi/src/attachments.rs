//! Attachments (spec partie B): sending from a prepared local file, the
//! transfer runs, the downloads and what a bubble shows.
//!
//! **Transfers without the lock** (plan, "no lock during transfers"): a run
//! takes the jobs under a short lock (`Core::next_transfers`), runs them
//! against the nodes with no lock held (`barking_net::run_transfers`), and
//! records each fact as it comes with a short lock of its own
//! (`RECORD_LOCK_WAIT`). A record that cannot take the lock in that time
//! waits in memory, in order behind any other waiting, and is written at
//! the end of the run, before the messages whose attachments are all up are
//! sealed (`Core::seal_ready_attachments`) and the local files swept.
//!
//! **One process only.** Only the app runs transfers and sweeps the
//! attachment directory: the notification and share extensions open the
//! database without one (`DeviceConfig::attachments_dir` empty), so that a
//! sweep there never removes a file the app has just imported and not yet
//! linked.
//!
//! Nothing here logs a key, an attachment or chunk id, a node address or a
//! file name.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use barking_core::attachment::crypto::{chunk_count, chunk_sealed_len, padded_size};
use barking_core::attachment::{
    CHUNK_BYTES, DownloadPolicy, MIN_HOLDERS, NetKind, download_policy,
};
use barking_core::core::{self as core_api, AttachmentView, TransferJob};
use barking_core::media::{HolderNode, MediaKind};
use barking_core::{Core, CoreError};
use barking_net::{NetState, QuicDialer, TransferOptions, TransferSink, run_transfers};

use crate::device::{Contact, Device, NetworkKind, contact_of, now};
use crate::net::block_on;
use crate::{BarkingError, guard};

/// Longest a record of a running transfer waits for the lock before it is
/// kept in memory for the end of the run (plan, "no lock during
/// transfers").
const RECORD_LOCK_WAIT: Duration = Duration::from_secs(2);

/// What an attachment is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AttachmentKind {
    Photo,
    Video,
    Voice,
    File,
}

impl AttachmentKind {
    /// The attachment kind of `k`; `None` for a provider's media.
    fn of(k: MediaKind) -> Option<AttachmentKind> {
        match k {
            MediaKind::Photo => Some(AttachmentKind::Photo),
            MediaKind::Video => Some(AttachmentKind::Video),
            MediaKind::Voice => Some(AttachmentKind::Voice),
            MediaKind::File => Some(AttachmentKind::File),
            MediaKind::Gif | MediaKind::Sticker | MediaKind::Clip | MediaKind::Meme => None,
        }
    }
}

impl From<AttachmentKind> for MediaKind {
    fn from(k: AttachmentKind) -> Self {
        match k {
            AttachmentKind::Photo => MediaKind::Photo,
            AttachmentKind::Video => MediaKind::Video,
            AttachmentKind::Voice => MediaKind::Voice,
            AttachmentKind::File => MediaKind::File,
        }
    }
}

/// What a bubble shows of an attachment (spec partie H, "États").
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AttachmentPhase {
    /// Mine, shared from the share extension, its source not prepared yet:
    /// "En préparation". `AttachmentInfo::path` is the source. Its message
    /// shows `DeliveryState::Pending` meanwhile.
    Preparing,
    /// Mine, its chunks going to the nodes: "Envoi", a ring, cancel. Its
    /// message shows `DeliveryState::Pending` meanwhile.
    Uploading,
    /// Mine, sealed: the delivery states under the bubble.
    Sent,
    /// Received, not downloaded: "Toucher pour télécharger".
    ToDownload,
    /// Received, chunks coming: a ring, cancel.
    Downloading,
    /// The file is here (`AttachmentInfo::path`).
    Ready,
    /// An upload or a download failed: "Réessayer" (`retry_attachment`).
    Failed,
    /// Expired before it was downloaded: "Expiré", "Demander à nouveau"
    /// (`ask_attachment_again`).
    Expired,
    /// No longer on any node, or a device that cannot fetch it (linked
    /// after the send, history): "Plus disponible".
    Unavailable,
}

impl From<core_api::AttachmentPhase> for AttachmentPhase {
    fn from(p: core_api::AttachmentPhase) -> Self {
        use core_api::AttachmentPhase as P;
        match p {
            P::Preparing => AttachmentPhase::Preparing,
            P::Uploading => AttachmentPhase::Uploading,
            P::Sent => AttachmentPhase::Sent,
            P::ToDownload => AttachmentPhase::ToDownload,
            P::Downloading => AttachmentPhase::Downloading,
            P::Ready => AttachmentPhase::Ready,
            P::Failed => AttachmentPhase::Failed,
            P::Expired => AttachmentPhase::Expired,
            P::Unavailable => AttachmentPhase::Unavailable,
        }
    }
}

/// What "Demander à nouveau" did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AskOutcome {
    /// The ask leaves for the sender with the next sync.
    Sent,
    /// Asked less than a day ago.
    TooSoon,
    /// Asked 3 times already.
    NoAsksLeft,
}

impl From<core_api::AskOutcome> for AskOutcome {
    fn from(o: core_api::AskOutcome) -> Self {
        match o {
            core_api::AskOutcome::Sent => AskOutcome::Sent,
            core_api::AskOutcome::TooSoon => AskOutcome::TooSoon,
            core_api::AskOutcome::NoAsksLeft => AskOutcome::NoAsksLeft,
        }
    }
}

/// A file the app prepared to send (compressed, its metadata removed): it
/// is moved into the attachment directory when the send is accepted.
#[derive(Clone, uniffi::Record)]
pub struct AttachmentInput {
    /// The prepared file, in the app's container.
    pub path: String,
    pub kind: AttachmentKind,
    /// At most 64 printable ASCII bytes.
    pub mime: String,
    pub width: u16,
    pub height: u16,
    /// A video or a voice message (at most 30 minutes for a voice).
    pub duration_ms: Option<u32>,
    /// A voice message: 64 values of 4 bits, exactly 32 bytes.
    pub waveform: Option<Vec<u8>>,
    /// A file (`File` only), cleaned by the core (control and bidi
    /// characters removed, cut to 255 bytes).
    pub file_name: Option<String>,
    /// A photo or a video: at most 64 bytes.
    pub blurhash: Option<String>,
    /// Size before compression, for the log.
    pub original_bytes: u64,
    /// Metadata removed: 1 location, 2 device, 4 date (bits), for the log.
    pub stripped: u8,
}

/// No path, no file name.
impl fmt::Debug for AttachmentInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachmentInput")
            .field("kind", &self.kind)
            .field("mime", &self.mime)
            .field("original_bytes", &self.original_bytes)
            .finish_non_exhaustive()
    }
}

impl TryFrom<AttachmentInput> for core_api::AttachmentInput {
    type Error = BarkingError;

    fn try_from(i: AttachmentInput) -> Result<Self, BarkingError> {
        let waveform = i
            .waveform
            .map(|w| <[u8; 32]>::try_from(w.as_slice()))
            .transpose()
            .map_err(|_| BarkingError::invalid("waveform must be 32 bytes"))?;
        Ok(core_api::AttachmentInput {
            path: PathBuf::from(i.path),
            kind: i.kind.into(),
            mime: i.mime,
            width: i.width,
            height: i.height,
            duration_ms: i.duration_ms,
            waveform,
            file_name: i.file_name,
            blurhash: i.blurhash,
            original_bytes: i.original_bytes,
            stripped: i.stripped,
        })
    }
}

/// An item the share extension staged, raw (spec partie G): moved into the
/// attachment directory by `queue_attachments`, prepared by the app later.
#[derive(Clone, uniffi::Record)]
pub struct QueuedInput {
    /// The staged copy, in the shared container.
    pub path: String,
    /// `Photo`, `Video` or `File` (a `Voice` is refused).
    pub kind: AttachmentKind,
    /// Its name, cleaned by the core (a file).
    pub file_name: Option<String>,
    /// Its type as the provider gave it; one a reference cannot carry
    /// becomes `application/octet-stream`.
    pub mime: String,
    /// Its pixel size, orientation applied (a photo or a video), 0 when
    /// unknown: the `Preparing` bubble keeps the item's ratio. A file's is
    /// not kept.
    pub width: u32,
    pub height: u32,
}

/// No path, no file name, no MIME type.
impl fmt::Debug for QueuedInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueuedInput")
            .field("kind", &self.kind)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl From<QueuedInput> for core_api::QueuedInput {
    fn from(i: QueuedInput) -> Self {
        core_api::QueuedInput {
            path: PathBuf::from(i.path),
            kind: i.kind.into(),
            file_name: i.file_name,
            mime: i.mime,
            width: i.width,
            height: i.height,
        }
    }
}

/// A batch the app has to prepare (`queued_batches`).
#[derive(Clone, uniffi::Record)]
pub struct QueuedBatch {
    /// What `complete_queued` takes.
    pub batch: i64,
    /// In album order.
    pub items: Vec<QueuedItem>,
}

/// No batch id, no path, no file name.
impl fmt::Debug for QueuedBatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueuedBatch")
            .field("items", &self.items)
            .finish_non_exhaustive()
    }
}

/// One item of a queued batch.
#[derive(Clone, uniffi::Record)]
pub struct QueuedItem {
    /// Its place in the album.
    pub index: u8,
    /// The source, read-only: the app prepares from it, or gives it back
    /// as the prepared file (a file sent as is).
    pub path: String,
    pub kind: AttachmentKind,
    pub file_name: Option<String>,
    pub mime: String,
    /// The source's size.
    pub bytes: u64,
}

/// No path, no file name, no MIME type.
impl fmt::Debug for QueuedItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueuedItem")
            .field("index", &self.index)
            .field("kind", &self.kind)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl QueuedItem {
    /// The core's `item`; `None` for a kind that is no attachment (the
    /// core never queues one).
    fn of(item: core_api::QueuedItem) -> Option<Self> {
        Some(QueuedItem {
            index: item.index,
            path: item.path.to_string_lossy().into_owned(),
            kind: AttachmentKind::of(item.kind)?,
            file_name: item.file_name,
            mime: item.mime,
            bytes: item.bytes,
        })
    }
}

/// A contact the share sheet offers (`share_targets`).
#[derive(uniffi::Record)]
pub struct ShareTarget {
    pub contact: Contact,
    /// Unix seconds of the newest message with the contact, either way;
    /// `None` without any.
    pub last_at: Option<u64>,
}

/// No contact: neither its name nor its fingerprint.
impl fmt::Debug for ShareTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShareTarget")
            .field("last_at", &self.last_at)
            .finish_non_exhaustive()
    }
}

/// One attachment of a message, as its bubble shows it.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct AttachmentInfo {
    /// Position in the album: the `index` of the calls on it.
    pub index: u8,
    /// `None` for a kind this version does not know (`raw_kind`): shown
    /// as unavailable, asking for a newer version.
    pub kind: Option<AttachmentKind>,
    /// The kind number as received, known or not.
    pub raw_kind: u8,
    pub phase: AttachmentPhase,
    /// Bytes of the file.
    pub size: u64,
    /// Bytes uploaded (on 2 nodes) or downloaded so far.
    pub done_bytes: u64,
    pub mime: String,
    pub width: u16,
    pub height: u16,
    pub duration_ms: Option<u32>,
    /// A voice message's 32 bytes (64 values of 4 bits).
    pub waveform: Option<Vec<u8>>,
    /// A file's name as its sender gave it, cleaned by the core (control
    /// and bidi characters removed, cut to 255 bytes): shown only, never a
    /// path.
    pub file_name: Option<String>,
    pub blurhash: Option<String>,
    /// The local file: once `Ready`, or my own sent file while it is kept.
    pub path: Option<String>,
    /// Nodes holding it.
    pub holders: u8,
    /// Unix seconds the nodes drop it.
    pub expires_at: u64,
    /// Unix seconds its chunks were erased from the nodes (mine).
    pub erased_at: Option<u64>,
    /// Size before compression (mine).
    pub original_bytes: Option<u64>,
    /// Metadata removed (bits, mine).
    pub stripped: u8,
    /// Downloads without a touch on the current network.
    pub auto: bool,
    /// "Demander à nouveau" left.
    pub asks_left: u8,
    /// A received video's file until it is Ready (a downloading video
    /// whose first chunk is on disk): enough for a poster frame, never for
    /// playback, saving or sharing.
    #[uniffi(default = None)]
    pub head_path: Option<String>,
    /// A voice received from a contact, not played on this device yet.
    #[uniffi(default = false)]
    pub unplayed: bool,
}

/// No path, no file name.
impl fmt::Debug for AttachmentInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachmentInfo")
            .field("index", &self.index)
            .field("kind", &self.kind)
            .field("phase", &self.phase)
            .field("size", &self.size)
            .field("done_bytes", &self.done_bytes)
            .finish_non_exhaustive()
    }
}

impl From<AttachmentView> for AttachmentInfo {
    fn from(v: AttachmentView) -> Self {
        AttachmentInfo {
            index: v.index,
            kind: v.kind.and_then(AttachmentKind::of),
            raw_kind: v.raw_kind,
            phase: v.phase.into(),
            size: v.size,
            done_bytes: v.done_bytes,
            mime: v.mime,
            width: v.width,
            height: v.height,
            duration_ms: v.duration_ms,
            waveform: v.waveform.map(|w| w.to_vec()),
            file_name: v.file_name,
            blurhash: v.blurhash,
            path: v.path.map(|p| p.to_string_lossy().into_owned()),
            holders: v.holders,
            expires_at: v.expires_at,
            erased_at: v.erased_at,
            original_bytes: v.original_bytes,
            stripped: v.stripped,
            auto: v.auto,
            asks_left: v.asks_left,
            head_path: v.head_path.map(|p| p.to_string_lossy().into_owned()),
            unplayed: v.unplayed,
        }
    }
}

/// What a notification or a chats line says of a message's attachments
/// (plan, "previews"): the app words it in its language ("Photo",
/// "3 photos", "3 items" when `mixed`); the caption stays the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AttachmentPreview {
    /// Kind of the first attachment.
    pub kind: AttachmentKind,
    pub count: u8,
    /// The attachments are not all of one kind.
    pub mixed: bool,
}

impl AttachmentPreview {
    /// The preview of the core's, `None` for none (or a provider's kind,
    /// which the core never gives).
    pub(crate) fn of(p: Option<barking_core::media::AttachmentPreview>) -> Option<Self> {
        let p = p?;
        Some(AttachmentPreview {
            kind: AttachmentKind::of(p.kind)?,
            count: p.count,
            mixed: p.mixed,
        })
    }

    /// The preview of a message's `items`, counting those of a kind this
    /// version knows; `None` without any.
    pub(crate) fn of_items(items: &[AttachmentInfo]) -> Option<Self> {
        let mut kinds = items.iter().filter_map(|i| i.kind);
        let kind = kinds.next()?;
        let mut count: u8 = 1;
        let mut mixed = false;
        for k in kinds {
            count = count.saturating_add(1);
            mixed |= k != kind;
        }
        Some(AttachmentPreview { kind, count, mixed })
    }
}

/// What a transfer run did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct TransferSummary {
    /// Messages sealed once their attachments were up: they leave with
    /// the next `sync`.
    pub sealed: u32,
    /// Uploads that ended with every chunk on 2 nodes at least.
    pub uploaded: u32,
    /// Downloads that got every chunk.
    pub downloaded: u32,
    /// Erasures from the nodes at least one node took.
    pub erased: u32,
    /// Transfers that ended short (cancelled and cut ones not counted).
    pub failed: u32,
}

/// Whether an attachment of `kind` and `bytes` downloads without a touch
/// on `network` (spec partie B, "Téléchargement automatique").
#[uniffi::export]
pub fn attachment_auto_download(kind: AttachmentKind, bytes: u64, network: NetworkKind) -> bool {
    download_policy(kind.into(), bytes, network.into()) == DownloadPolicy::Auto
}

/// The attachments of the message row `message_row` read on `net`, as the
/// conversation shows them (without the progress of a run in this process:
/// `Device::attachments` adds it).
pub(crate) fn message_attachments(
    core: &Core,
    message_row: i64,
    net: NetKind,
) -> Result<Vec<AttachmentInfo>, BarkingError> {
    Ok(core
        .attachment_views(message_row, now(), net)?
        .into_iter()
        .map(AttachmentInfo::from)
        .collect())
}

/// The transfer run of this device, in memory only: at most one at a time,
/// the progress it made, the attachments the user cancelled while it runs
/// and whether it was stopped (both asked between chunks and after each
/// piece of one). Ids are attachment rows.
#[derive(Default)]
pub(crate) struct Transfers {
    state: Mutex<RunState>,
}

#[derive(Default)]
struct RunState {
    running: bool,
    /// `stop_attachment_transfers`: every job of the run stops.
    stopped: bool,
    cancelled: HashSet<i64>,
    progress: HashMap<i64, Progress>,
}

/// Where one attachment stands in this run: what earlier runs recorded
/// (seeded from its job, `Transfers::seed`) and what this run moved,
/// some perhaps still waiting in memory to be recorded.
#[derive(Default)]
struct Progress {
    /// Upload: the holders that took each chunk, in an earlier run or
    /// this one (a holder that failed since left out: its replacement
    /// takes them again).
    stored: HashMap<u16, HashSet<[u8; 32]>>,
    /// Download: chunks written, in an earlier run or this one.
    downloaded: BTreeSet<u16>,
    /// Sealed bytes of a chunk in flight, by chunk and holder (plan, "live
    /// byte progress"): kept until the chunk is on `MIN_HOLDERS` (upload),
    /// a holder's dropped when it fails.
    partial: HashMap<(u16, [u8; 32]), u64>,
}

/// Plaintext bytes of chunk `index` of a file of `size` bytes.
fn chunk_len(size: u64, index: u16) -> u64 {
    let start = u64::from(index) * CHUNK_BYTES;
    size.min(start + CHUNK_BYTES).saturating_sub(start)
}

/// Bytes of chunk `index` of a file of `size` bytes on the wire (sealed,
/// padding included).
fn sealed_len(size: u64, index: u16) -> u64 {
    chunk_sealed_len(padded_size(size), index)
}

impl Progress {
    /// Bytes of a file of `size` this run moved. An upload (`upload`)
    /// counts each chunk on `MIN_HOLDERS` whole, and one not yet there at
    /// the second-highest count among its holders (sealing needs 2): a
    /// holder that stored it counts it whole, one sending it its partial
    /// bytes. A download counts each chunk written whole, and one in
    /// flight at its highest partial count. Partial bytes are sealed ones,
    /// scaled to the chunk's plaintext; never above the size.
    fn done_bytes(&self, size: u64, upload: bool) -> u64 {
        let mut done: u64 = 0;
        for index in 0..chunk_count(padded_size(size)) {
            let len = chunk_len(size, index);
            let partials = self
                .partial
                .iter()
                .filter(move |((i, _), _)| *i == index)
                .map(|((_, node), bytes)| (*node, self.scaled(size, index, *bytes)));
            let moved = if upload {
                let holders = self.stored.get(&index);
                let stored = |node: &[u8; 32]| holders.is_some_and(|h| h.contains(node));
                let mut counts: Vec<u64> = holders.into_iter().flatten().map(|_| len).collect();
                counts.extend(
                    partials
                        .filter(|(node, _)| !stored(node))
                        .map(|(_, bytes)| bytes),
                );
                counts.sort_unstable_by(|a, b| b.cmp(a));
                counts.get(MIN_HOLDERS - 1).copied().unwrap_or(0)
            } else if self.downloaded.contains(&index) {
                len
            } else {
                partials.map(|(_, bytes)| bytes).max().unwrap_or(0)
            };
            done = done.saturating_add(moved.min(len));
        }
        done.min(size)
    }

    /// `bytes` of sealed chunk `index` as plaintext bytes of the file.
    fn scaled(&self, size: u64, index: u16, bytes: u64) -> u64 {
        let sealed = u128::from(sealed_len(size, index));
        let plain = u128::from(bytes) * u128::from(chunk_len(size, index)) / sealed;
        u64::try_from(plain).unwrap_or(u64::MAX)
    }
}

/// The run in progress; ends it when dropped.
struct RunGuard<'a>(&'a Transfers);

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.running = false;
        s.stopped = false;
        s.cancelled.clear();
        s.progress.clear();
    }
}

impl Transfers {
    fn lock(&self) -> MutexGuard<'_, RunState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a run; `None` while another runs.
    fn begin(&self) -> Option<RunGuard<'_>> {
        let mut s = self.lock();
        if s.running {
            return None;
        }
        s.running = true;
        s.stopped = false;
        s.cancelled.clear();
        s.progress.clear();
        Some(RunGuard(self))
    }

    /// Seeds the progress of the run's `jobs` with what earlier runs
    /// recorded: an upload's holders and the chunks each has, a download's
    /// chunks written. A resumed job then shows its bytes in flight on top
    /// of them (a holder that took the chunk before counts it whole), not
    /// from zero under the recorded figure.
    fn seed(&self, jobs: &[TransferJob]) {
        let mut s = self.lock();
        for job in jobs {
            match job {
                TransferJob::Upload(u) => {
                    let p = s.progress.entry(u.attachment).or_default();
                    for h in &u.holders {
                        for &index in &h.done {
                            p.stored.entry(index).or_default().insert(h.node.id);
                        }
                    }
                }
                TransferJob::Download(d) => {
                    let p = s.progress.entry(d.attachment).or_default();
                    p.downloaded.extend(d.done.iter().copied());
                }
                TransferJob::Erase(_) => {}
            }
        }
    }

    /// Stops the run in progress: every job ends at its next piece, as
    /// cancelled (not failed); the next run resumes them.
    fn stop(&self) {
        self.lock().stopped = true;
    }

    /// The user cancelled `attachment`: a run in progress stops its job.
    fn cancel(&self, attachment: i64) {
        let mut s = self.lock();
        if s.running {
            s.cancelled.insert(attachment);
        }
    }

    /// The user asked for `attachment` again.
    fn resume(&self, attachment: i64) {
        self.lock().cancelled.remove(&attachment);
    }

    fn cancelled(&self, attachment: i64) -> bool {
        let s = self.lock();
        s.stopped || s.cancelled.contains(&attachment)
    }

    fn note_stored(&self, attachment: i64, node: [u8; 32], index: u16) {
        let mut s = self.lock();
        let p = s.progress.entry(attachment).or_default();
        let holders = p.stored.entry(index).or_default();
        holders.insert(node);
        // Counted whole from now on: its bytes in flight no longer matter.
        if holders.len() >= MIN_HOLDERS {
            p.partial.retain(|(i, _), _| *i != index);
        }
    }

    /// `node` failed as a holder of `attachment`: the core drops it, its
    /// chunks and its bytes in flight no longer count.
    fn note_holder_failed(&self, attachment: i64, node: [u8; 32]) {
        if let Some(p) = self.lock().progress.get_mut(&attachment) {
            for holders in p.stored.values_mut() {
                holders.remove(&node);
            }
            p.partial.retain(|(_, n), _| *n != node);
        }
    }

    fn note_downloaded(&self, attachment: i64, index: u16) {
        let mut s = self.lock();
        let p = s.progress.entry(attachment).or_default();
        p.downloaded.insert(index);
        p.partial.retain(|(i, _), _| *i != index);
    }

    /// `bytes` of sealed chunk `index` of `attachment` moved to or from
    /// `node` so far (0: an attempt starts again, or failed).
    fn note_partial(&self, attachment: i64, index: u16, node: [u8; 32], bytes: u64) {
        let mut s = self.lock();
        s.progress
            .entry(attachment)
            .or_default()
            .partial
            .insert((index, node), bytes);
    }

    /// `info` (of attachment row `attachment`) with the progress of the
    /// run in progress, when it moved further than recorded.
    fn add_progress(&self, attachment: i64, info: &mut AttachmentInfo) {
        if let Some(p) = self.lock().progress.get(&attachment) {
            let upload = info.phase == AttachmentPhase::Uploading;
            info.done_bytes = info.done_bytes.max(p.done_bytes(info.size, upload));
        }
    }
}

/// One fact of a run, for the core.
enum Record {
    Stored {
        attachment: i64,
        node: HolderNode,
        index: u16,
        expires_at: u64,
        at: u64,
    },
    HolderFailed {
        attachment: i64,
        node: [u8; 32],
    },
    Downloaded {
        attachment: i64,
        index: u16,
        at: u64,
    },
    DownloadFailed {
        attachment: i64,
        expired: bool,
        at: u64,
    },
    Erased {
        attachment: i64,
        nodes: Vec<[u8; 32]>,
        at: u64,
    },
}

impl Record {
    fn attachment(&self) -> i64 {
        match self {
            Record::Stored { attachment, .. }
            | Record::HolderFailed { attachment, .. }
            | Record::Downloaded { attachment, .. }
            | Record::DownloadFailed { attachment, .. }
            | Record::Erased { attachment, .. } => *attachment,
        }
    }

    fn apply(&self, core: &mut Core) -> Result<(), CoreError> {
        match self {
            Record::Stored {
                attachment,
                node,
                index,
                expires_at,
                at,
            } => core.record_chunk_stored(*attachment, *node, *index, *expires_at, *at),
            Record::HolderFailed { attachment, node } => core.drop_holder(*attachment, *node),
            Record::Downloaded {
                attachment,
                index,
                at,
            } => core.record_chunk_downloaded(*attachment, *index, *at, &mut rand::rng()),
            Record::DownloadFailed {
                attachment,
                expired,
                at,
            } => core.record_download_failed(*attachment, *expired, *at),
            Record::Erased {
                attachment,
                nodes,
                at,
            } => core.record_erased(*attachment, nodes, *at),
        }
    }
}

/// The sink of a run: records each fact under a short lock, in the order
/// they come; those that could not take the lock wait in `queue`, and every
/// later one waits behind them (a replaced holder is dropped before its
/// replacement's chunks are recorded).
struct DeviceSink<'a> {
    device: &'a Device,
    queue: Mutex<Vec<Record>>,
    /// Attachments whose record the core refused (a message deleted,
    /// a cancelled upload): their job stops.
    refused: Mutex<HashSet<i64>>,
}

impl<'a> DeviceSink<'a> {
    fn new(device: &'a Device) -> DeviceSink<'a> {
        DeviceSink {
            device,
            queue: Mutex::default(),
            refused: Mutex::default(),
        }
    }

    /// Records `record` behind those waiting. With none waiting, the lock
    /// is waited for up to `RECORD_LOCK_WAIT`; behind waiting ones it is
    /// only tried (the order is kept by the queue, and a run whose lock
    /// is busy does not stall `RECORD_LOCK_WAIT` per chunk).
    fn record(&self, record: Record) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let wait = if queue.is_empty() {
            RECORD_LOCK_WAIT
        } else {
            Duration::ZERO
        };
        queue.push(record);
        let written = self.device.with_core_within(wait, |core| {
            self.apply_all(core, &mut queue);
            Ok(())
        });
        if written.is_err() {
            tracing::debug!(
                waiting = queue.len(),
                "attachment records kept for the end of the run"
            );
        }
    }

    /// Writes the records waiting, in order.
    fn apply_all(&self, core: &mut Core, queue: &mut Vec<Record>) {
        for record in queue.drain(..) {
            if let Err(e) = record.apply(core) {
                tracing::warn!("attachment record refused: {e}");
                self.refused
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(record.attachment());
            }
        }
    }

    /// Writes what still waits (the end of the run).
    fn flush(&self, core: &mut Core) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        self.apply_all(core, &mut queue);
    }
}

impl TransferSink for DeviceSink<'_> {
    fn chunk_stored(&self, attachment: i64, node: HolderNode, index: u16, expires_at: u64) {
        self.device
            .transfers
            .note_stored(attachment, node.id, index);
        self.record(Record::Stored {
            attachment,
            node,
            index,
            expires_at,
            at: now(),
        });
    }

    fn holder_failed(&self, attachment: i64, node: [u8; 32]) {
        self.device.transfers.note_holder_failed(attachment, node);
        self.record(Record::HolderFailed { attachment, node });
    }

    fn chunk_downloaded(&self, attachment: i64, index: u16) {
        self.device.transfers.note_downloaded(attachment, index);
        self.record(Record::Downloaded {
            attachment,
            index,
            at: now(),
        });
    }

    fn download_failed(&self, attachment: i64, expired: bool) {
        self.record(Record::DownloadFailed {
            attachment,
            expired,
            at: now(),
        });
    }

    fn erased(&self, attachment: i64, nodes: Vec<[u8; 32]>) {
        self.record(Record::Erased {
            attachment,
            nodes,
            at: now(),
        });
    }

    /// In memory only (`Progress::partial`), no lock of the database.
    fn partial(&self, attachment: i64, index: u16, node: [u8; 32], bytes: u64) {
        self.device
            .transfers
            .note_partial(attachment, index, node, bytes);
    }

    fn cancelled(&self, attachment: i64) -> bool {
        self.device.transfers.cancelled(attachment)
            || self
                .refused
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&attachment)
    }
}

/// The attachment row at `index` of `message_row`, if any.
fn row_at(core: &Core, message_row: i64, index: u8) -> Result<Option<i64>, BarkingError> {
    Ok(core
        .attachment_rows(message_row)?
        .get(usize::from(index))
        .copied())
}

#[uniffi::export]
impl Device {
    /// Sends `items` (1 to 10 files the app prepared) with `caption` to each
    /// of `contacts` (1 to 5, fingerprints or aliases), answering
    /// `reply_to` (one contact only) or not, ephemeral for `ttl_secs` or
    /// not. The files are moved into the attachment directory; one message
    /// row per contact is returned, in their order, shown `Pending` with
    /// its attachments `Uploading` until `run_attachment_transfers` has
    /// them on the nodes and seals them. `InvalidInput` (a waveform not
    /// of 32 bytes, too many items or recipients, a file over 200 MiB, a
    /// reference the core refuses), `NotFound` (a contact),
    /// `ContactBlocked`, `MessageNotFound` (`reply_to`), `Storage` (a path
    /// that is no file, no attachment directory): nothing sent, the files
    /// left where they are.
    #[uniffi::method(default(reply_to = None, ttl_secs = None))]
    pub fn send_attachments(
        &self,
        contacts: Vec<String>,
        items: Vec<AttachmentInput>,
        caption: String,
        reply_to: Option<i64>,
        ttl_secs: Option<u32>,
    ) -> Result<Vec<i64>, BarkingError> {
        guard(|| {
            let items = items
                .into_iter()
                .map(core_api::AttachmentInput::try_from)
                .collect::<Result<Vec<_>, _>>()?;
            self.with_core(|core| {
                let to = contacts
                    .iter()
                    .map(|c| core.resolve(c))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(core.send_attachments(
                    &to,
                    items,
                    &caption,
                    reply_to,
                    ttl_secs,
                    now(),
                    &mut rand::rng(),
                )?)
            })
        })
    }

    /// Queues `items` (1 to 10 sources the share extension staged) with
    /// `caption` for each of `contacts` (1 to 5, fingerprints or aliases):
    /// one message per contact, returned in their order, shown `Pending`
    /// with its attachments `Preparing` until the app prepares them
    /// (`queued_batches`, `complete_queued`). The sources are moved into
    /// the attachment directory. `InvalidInput` (a `Voice`, too many items
    /// or recipients, a source over 200 MiB, a caption too long),
    /// `NotFound` (a contact), `ContactBlocked`, `Storage` (a path that is
    /// no file, no attachment directory): nothing queued, the sources left
    /// where they are.
    pub fn queue_attachments(
        &self,
        contacts: Vec<String>,
        items: Vec<QueuedInput>,
        caption: String,
    ) -> Result<Vec<i64>, BarkingError> {
        guard(|| {
            let items = items.into_iter().map(core_api::QueuedInput::from).collect();
            self.with_core(|core| {
                let to = contacts
                    .iter()
                    .map(|c| core.resolve(c))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(core.queue_attachments(&to, items, &caption, now(), &mut rand::rng())?)
            })
        })
    }

    /// The batches the app has to prepare, oldest first. Batches whose
    /// messages are all gone (cancelled, erased, their contact removed or
    /// blocked) are dropped first, their sources removed. The app only.
    pub fn queued_batches(&self) -> Result<Vec<QueuedBatch>, BarkingError> {
        guard(|| {
            self.with_core(|core| {
                Ok(core
                    .queued_batches(now())?
                    .into_iter()
                    .map(|b| QueuedBatch {
                        batch: b.batch,
                        items: b.items.into_iter().filter_map(QueuedItem::of).collect(),
                    })
                    .collect())
            })
        })
    }

    /// Completes the queued `batch` with what the app prepared, one entry
    /// per item in album order: a prepared file (moved in, as
    /// `send_attachments` takes it; a file sent as is may be its source),
    /// or `None` for an item that could not be prepared (shown
    /// `Unavailable`, never sent). The messages keep their ids and continue
    /// as a send: the next `run_attachment_transfers` uploads them. With
    /// none prepared, they become `NotDelivered`. Returns the messages still
    /// waiting for the batch (none when nothing was prepared). `NotFound`
    /// when the batch is gone; `InvalidInput` for a wrong number of items
    /// or a prepared file the core refuses; `Storage` (no attachment
    /// directory, a path that is no file): nothing changes, the prepared
    /// files left where they are.
    pub fn complete_queued(
        &self,
        batch: i64,
        items: Vec<Option<AttachmentInput>>,
    ) -> Result<Vec<i64>, BarkingError> {
        guard(|| {
            let items = items
                .into_iter()
                .map(|i| i.map(core_api::AttachmentInput::try_from).transpose())
                .collect::<Result<Vec<_>, _>>()?;
            self.with_core(|core| {
                Ok(core.complete_queued(batch, items, now(), &mut rand::rng())?)
            })
        })
    }

    /// The contacts a share may go to: not blocked, the one with the newest
    /// message (either way) first, those without any after, by name.
    pub fn share_targets(&self) -> Result<Vec<ShareTarget>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let t = now();
                core.share_targets()?
                    .into_iter()
                    .map(|target| {
                        Ok(ShareTarget {
                            contact: contact_of(core, target.contact, t)?,
                            last_at: target.last_at,
                        })
                    })
                    .collect()
            })
        })
    }

    /// Runs the attachment transfers due on the network last given to
    /// `set_network`, for at most `deadline_ms`: uploads, downloads the
    /// automatic table or the user allows, erasures from the nodes. The
    /// database lock is held only to take the jobs and to record each
    /// chunk (2 s at most, else the record waits for the end of the run);
    /// the messages whose attachments are all up are then sealed (they
    /// leave with the next `sync`) and the local files no message needs
    /// any more removed. The app only, never an extension: `InvalidInput`
    /// without an attachment directory. A run already going in this
    /// process: nothing done, a summary of zeros. The app runs it after
    /// each send and sync, and again on a network change.
    pub fn run_attachment_transfers(
        &self,
        deadline_ms: u64,
    ) -> Result<TransferSummary, BarkingError> {
        guard(|| {
            if self.attachments_dir().is_none() {
                return Err(BarkingError::invalid("no attachment directory"));
            }
            let Some(_run) = self.transfers.begin() else {
                return Ok(TransferSummary::default());
            };
            let net = self.network();
            let allow_private = self.allow_private();
            let (jobs, view) = self.with_core(|core| {
                let t = now();
                let jobs: Vec<TransferJob> = core.next_transfers(t, net)?;
                let state =
                    NetState::load(core, t, allow_private).map_err(BarkingError::storage)?;
                Ok((jobs, state.view))
            })?;
            self.transfers.seed(&jobs);
            let sink = DeviceSink::new(self);
            let report = if jobs.is_empty() {
                barking_net::TransferReport::default()
            } else {
                let opts = TransferOptions {
                    deadline: Duration::from_millis(deadline_ms),
                    allow_private,
                    now: None,
                };
                block_on(run_transfers(&view, jobs, &QuicDialer, &sink, opts))?
            };
            let sealed = self.with_core(|core| {
                sink.flush(core);
                let t = now();
                let sealed = core.seal_ready_attachments(t, &mut rand::rng())?;
                if let Err(e) = core.sweep_attachment_files(t) {
                    tracing::warn!("attachment files not swept: {e}");
                }
                Ok(sealed)
            })?;
            Ok(TransferSummary {
                sealed,
                uploaded: report.uploaded,
                downloaded: report.downloaded,
                erased: report.erased,
                failed: report.failed,
            })
        })
    }

    /// Stops the transfer run going in this process, if any, within one
    /// piece of a chunk (64 KiB): `run_attachment_transfers` returns soon
    /// after, its jobs neither failed nor done; the next run resumes them.
    /// Memory only, no database lock: the app calls it before `close()`.
    pub fn stop_attachment_transfers(&self) {
        self.transfers.stop();
    }

    /// The attachments of the message `message_id`, in album order, with
    /// the progress of a transfer run going in this process (some of it
    /// perhaps not recorded yet). Empty for a message without any.
    pub fn attachments(&self, message_id: i64) -> Result<Vec<AttachmentInfo>, BarkingError> {
        guard(|| {
            let net = self.network();
            self.with_core_read(|core| {
                let rows = core.attachment_rows(message_id)?;
                let mut infos = message_attachments(core, message_id, net)?;
                for (info, row) in infos.iter_mut().zip(rows) {
                    self.transfers.add_progress(row, info);
                }
                Ok(infos)
            })
        })
    }

    /// "Toucher pour télécharger": attachment `index` of the received
    /// message `message_id` downloads at the next run, whatever the
    /// network. `MessageNotFound`; `InvalidInput` for no such attachment
    /// or one I sent.
    pub fn download_attachment(&self, message_id: i64, index: u8) -> Result<(), BarkingError> {
        guard(|| {
            let row = self.with_core(|core| {
                core.request_download(message_id, index, now(), &mut rand::rng())?;
                row_at(core, message_id, index)
            })?;
            if let Some(row) = row {
                self.transfers.resume(row);
            }
            Ok(())
        })
    }

    /// Cancels the transfer of attachment `index` of `message_id`: a
    /// download stops (never again by itself, until
    /// `download_attachment`); an upload not sealed yet erases its message
    /// (nothing was sent). A run going stops its job before the next chunk.
    /// Nothing for a sent message. `MessageNotFound`; `InvalidInput` for
    /// no such attachment.
    pub fn cancel_attachment(&self, message_id: i64, index: u8) -> Result<(), BarkingError> {
        guard(|| {
            let net = self.network();
            let stopped = self.with_core(|core| {
                let row = row_at(core, message_id, index)?;
                let moving = core
                    .attachment_views(message_id, now(), net)?
                    .get(usize::from(index))
                    .is_some_and(|v| {
                        matches!(
                            v.phase,
                            core_api::AttachmentPhase::Uploading
                                | core_api::AttachmentPhase::ToDownload
                                | core_api::AttachmentPhase::Downloading
                        )
                    });
                core.cancel_transfer(message_id, index, now())?;
                Ok(row.filter(|_| moving))
            })?;
            if let Some(row) = stopped {
                self.transfers.cancel(row);
            }
            Ok(())
        })
    }

    /// "Réessayer" on `message_id`: each failed upload starts again (a new
    /// week on the nodes), each failed download is asked again; the next
    /// run does them. `MessageNotFound`.
    pub fn retry_attachment(&self, message_id: i64) -> Result<(), BarkingError> {
        guard(|| self.with_core(|core| Ok(core.retry_transfer(message_id, now())?)))
    }

    /// "Demander à nouveau" on attachment `index` of the received message
    /// `message_id`, expired before it was downloaded: the sender is asked
    /// to put it on the nodes again (the ask leaves with the next sync),
    /// once a day and 3 times at most (`TooSoon`, `NoAsksLeft`).
    /// `MessageNotFound`; `InvalidInput` for an attachment not expired or
    /// not received; `NotFound` or `ContactBlocked` for its sender;
    /// `NoSession` or `StaleCard` when it cannot be sealed for them.
    pub fn ask_attachment_again(
        &self,
        message_id: i64,
        index: u8,
    ) -> Result<AskOutcome, BarkingError> {
        guard(|| {
            self.with_core(|core| {
                Ok(core
                    .ask_again(message_id, index, now(), &mut rand::rng())?
                    .into())
            })
        })
    }

    /// Attachment `index` of the received message `message_id` was played
    /// for the first time: a contact's voice, `Ready`, is no longer
    /// `unplayed`. Returns whether it was marked now (`false` once played,
    /// not ready, mine, or not a voice). Stays on this device.
    /// `MessageNotFound`; `InvalidInput` for no such attachment.
    pub fn mark_voice_played(&self, message_id: i64, index: u8) -> Result<bool, BarkingError> {
        guard(|| self.with_core(|core| Ok(core.mark_voice_played(message_id, index, now())?)))
    }

    /// The message of `contact` to play after `after` (0: from the
    /// start), in the conversation's order: the next whose only attachment
    /// is a voice `unplayed` and `Ready`; `None` at the end.
    /// `NotFound` for an unknown contact.
    pub fn next_unplayed_voice(
        &self,
        contact: String,
        after: i64,
    ) -> Result<Option<i64>, BarkingError> {
        guard(|| {
            let net = self.network();
            self.with_core_read(|core| {
                let fp = core.resolve(&contact)?;
                Ok(core.next_unplayed_voice(&fp, after, now(), net)?)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeviceConfig;
    use crate::lock::DbLock;

    fn info(kind: Option<AttachmentKind>) -> AttachmentInfo {
        AttachmentInfo {
            index: 0,
            kind,
            raw_kind: 0,
            phase: AttachmentPhase::Ready,
            size: 1,
            done_bytes: 1,
            mime: String::new(),
            width: 0,
            height: 0,
            duration_ms: None,
            waveform: None,
            file_name: None,
            blurhash: None,
            path: None,
            holders: 0,
            expires_at: 0,
            erased_at: None,
            original_bytes: None,
            stripped: 0,
            auto: false,
            asks_left: 0,
            head_path: None,
            unplayed: false,
        }
    }

    #[test]
    fn chunk_bytes_of_the_last_chunk() {
        let size = 2 * CHUNK_BYTES + 5;
        assert_eq!(chunk_len(size, 0), CHUNK_BYTES);
        assert_eq!(chunk_len(size, 2), 5);
        assert_eq!(chunk_len(size, 3), 0);
    }

    /// An upload counts a chunk once on `MIN_HOLDERS`; never above the size.
    #[test]
    fn run_progress_counts_chunks_on_enough_holders() {
        let size = CHUNK_BYTES + 10;
        let mut p = Progress::default();
        p.stored.insert(0, HashSet::from([[1; 32]]));
        assert_eq!(p.done_bytes(size, true), 0);
        p.stored.insert(0, HashSet::from([[1; 32], [2; 32]]));
        p.stored
            .insert(1, HashSet::from([[1; 32], [2; 32], [3; 32]]));
        assert_eq!(p.done_bytes(size, true), size);
        let mut d = Progress::default();
        d.downloaded.insert(1);
        assert_eq!(d.done_bytes(size, false), 10);
    }

    /// A holder that failed no longer counts: the progress shown drops back
    /// until its replacement takes the chunks.
    #[test]
    fn failed_holder_leaves_the_progress() {
        let t = Transfers::default();
        let _run = t.begin().unwrap();
        t.note_stored(7, [1; 32], 0);
        t.note_stored(7, [2; 32], 0);
        let shown = |t: &Transfers| {
            let mut info = info(Some(AttachmentKind::Photo));
            info.phase = AttachmentPhase::Uploading;
            info.size = 100;
            info.done_bytes = 0;
            t.add_progress(7, &mut info);
            info.done_bytes
        };
        assert_eq!(shown(&t), 100);
        t.note_holder_failed(7, [2; 32]);
        assert_eq!(shown(&t), 0);
        t.note_stored(7, [3; 32], 0);
        assert_eq!(shown(&t), 100);
    }

    const MIB: u64 = 1 << 20;

    /// The bytes on the wire (sealed) that carry `plain` bytes of chunk
    /// `index` of a file of `size`, rounded up: what a holder reports.
    fn on_wire(size: u64, index: u16, plain: u64) -> u64 {
        (plain * sealed_len(size, index)).div_ceil(chunk_len(size, index))
    }

    /// Plan, "live byte progress": an upload counts a chunk in flight at
    /// the second-highest holder's bytes (sealing needs 2).
    #[test]
    fn done_bytes_counts_second_best_partial() {
        let size = 4 * MIB;
        let mut p = Progress::default();
        p.partial.insert((0, [1; 32]), on_wire(size, 0, MIB));
        p.partial.insert((0, [2; 32]), on_wire(size, 0, 3 * MIB));
        p.partial.insert((0, [3; 32]), on_wire(size, 0, 2 * MIB));
        assert_eq!(p.done_bytes(size, true), 2 * MIB);
        // One holder only: nothing yet.
        let mut one = Progress::default();
        one.partial.insert((0, [1; 32]), on_wire(size, 0, 3 * MIB));
        assert_eq!(one.done_bytes(size, true), 0);
    }

    /// A download counts the chunks written and, for one in flight, its
    /// bytes so far.
    #[test]
    fn done_bytes_download_partial() {
        let size = 6 * MIB;
        let mut p = Progress::default();
        p.downloaded.insert(0);
        p.partial.insert((1, [1; 32]), on_wire(size, 1, MIB));
        assert_eq!(p.done_bytes(size, false), 5 * MIB);
        // Never above the size, a whole sealed chunk included.
        p.partial.insert((1, [1; 32]), sealed_len(size, 1) + 1_000);
        assert_eq!(p.done_bytes(size, false), size);
    }

    /// A holder that stores the chunk counts it whole while the others
    /// still go: the upload's figure never drops; once on `MIN_HOLDERS`
    /// the chunk counts whole and its partial entries go.
    #[test]
    fn done_bytes_never_regresses() {
        let size = 4 * MIB;
        let t = Transfers::default();
        let _run = t.begin().unwrap();
        let shown = |t: &Transfers| {
            let mut info = info(Some(AttachmentKind::Photo));
            info.phase = AttachmentPhase::Uploading;
            info.size = size;
            info.done_bytes = 0;
            t.add_progress(7, &mut info);
            info.done_bytes
        };
        t.note_partial(7, 0, [1; 32], sealed_len(size, 0));
        t.note_partial(7, 0, [2; 32], on_wire(size, 0, 3 * MIB));
        t.note_partial(7, 0, [3; 32], on_wire(size, 0, 2 * MIB));
        let before = shown(&t);
        assert_eq!(before, 3 * MIB);
        t.note_stored(7, [1; 32], 0);
        assert!(shown(&t) >= before, "{} < {before}", shown(&t));
        t.note_partial(7, 0, [2; 32], sealed_len(size, 0));
        assert_eq!(shown(&t), size);
        t.note_stored(7, [2; 32], 0);
        assert_eq!(shown(&t), size);
        assert!(t.lock().progress[&7].partial.is_empty());
    }

    /// A job resumed in a new run starts from what earlier runs recorded:
    /// an upload whose holder A took the chunk before shows B's bytes in
    /// flight at once (A counts it whole), a download its chunks written
    /// plus the one in flight.
    #[test]
    fn seeded_jobs_show_progress_on_resume() {
        use barking_core::attachment::crypto::FileKey;
        use barking_core::core::{DownloadJob, HolderProgress, UploadJob};

        let addr: std::net::SocketAddr = "192.0.2.1:4433".parse().unwrap();
        let up_size = 3 * MIB;
        let up = UploadJob {
            attachment: 7,
            key: FileKey::from_bytes(&[9; 32]),
            file: PathBuf::from("up"),
            size: up_size,
            padded: padded_size(up_size),
            placement: [0; 16],
            delete_public: [3; 32],
            expires_at: 0,
            holders: vec![HolderProgress {
                node: HolderNode { id: [1; 32], addr },
                done: vec![0],
            }],
            again: false,
        };
        let down_size = 6 * MIB;
        let down = DownloadJob {
            attachment: 8,
            key: FileKey::from_bytes(&[9; 32]),
            file: PathBuf::from("down"),
            size: down_size,
            padded: padded_size(down_size),
            holders: vec![HolderNode { id: [1; 32], addr }],
            done: vec![0],
            expires_at: 0,
        };
        let t = Transfers::default();
        let _run = t.begin().unwrap();
        t.seed(&[TransferJob::Upload(up), TransferJob::Download(down)]);
        let shown = |row: i64, phase: AttachmentPhase, size: u64| {
            let mut info = info(Some(AttachmentKind::Photo));
            info.phase = phase;
            info.size = size;
            info.done_bytes = 0;
            t.add_progress(row, &mut info);
            info.done_bytes
        };
        assert_eq!(shown(7, AttachmentPhase::Uploading, up_size), 0);
        t.note_partial(7, 0, [2; 32], on_wire(up_size, 0, MIB));
        assert_eq!(shown(7, AttachmentPhase::Uploading, up_size), MIB);
        assert_eq!(shown(8, AttachmentPhase::Downloading, down_size), 4 * MIB);
        t.note_partial(8, 1, [1; 32], on_wire(down_size, 1, MIB));
        assert_eq!(shown(8, AttachmentPhase::Downloading, down_size), 5 * MIB);
    }

    /// `stop_attachment_transfers`: every job of the run stops; the next
    /// run starts clear.
    #[test]
    fn stop_cancels_every_attachment_until_the_next_run() {
        let t = Transfers::default();
        let run = t.begin().unwrap();
        assert!(!t.cancelled(1));
        t.stop();
        assert!(t.cancelled(1));
        assert!(t.cancelled(2));
        drop(run);
        let _run = t.begin().unwrap();
        assert!(!t.cancelled(1));
    }

    /// Holder rows of my attachment `attachment`, in the order added.
    fn holder_ids(device: &Device, attachment: i64) -> Vec<[u8; 32]> {
        device
            .with_core(|core| {
                Ok(core
                    .next_transfers(now(), NetKind::Wifi)?
                    .into_iter()
                    .find_map(|job| match job {
                        TransferJob::Upload(u) if u.attachment == attachment => {
                            Some(u.holders.iter().map(|h| h.node.id).collect())
                        }
                        _ => None,
                    })
                    .unwrap_or_default())
            })
            .unwrap()
    }

    /// The lock busy (plan, "no lock during transfers"): the records wait
    /// in memory, a later one waits behind them without waiting for the
    /// lock, and once the lock is free they are all written in their
    /// order: the failed holder is dropped before its replacement (a
    /// fourth holder) is recorded.
    #[test]
    fn busy_lock_keeps_records_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let config = |key: u8, name: &str| DeviceConfig {
            db_path: dir.path().join(format!("{name}.db")).display().to_string(),
            lock_path: dir
                .path()
                .join(format!("{name}.lock"))
                .display()
                .to_string(),
            db_key: vec![key; 32],
            lock_timeout_ms: 300,
            allow_private: true,
            attachments_dir: dir
                .path()
                .join(format!("{name}-files"))
                .display()
                .to_string(),
        };
        let alice = Device::create(config(1, "alice"), "a".into())
            .unwrap()
            .device;
        let bob = Device::create(config(2, "bob"), "b".into()).unwrap().device;
        let fb = alice
            .add_contact_bytes(bob.contact_card_bytes().unwrap(), None)
            .unwrap();
        // Two chunks: a holder with one of them is not complete.
        let path = dir.path().join("video.mp4");
        std::fs::write(&path, vec![5u8; (CHUNK_BYTES + 10) as usize]).unwrap();
        let item = AttachmentInput {
            path: path.display().to_string(),
            kind: AttachmentKind::Video,
            mime: "video/mp4".into(),
            width: 1,
            height: 1,
            duration_ms: Some(1_000),
            waveform: None,
            file_name: None,
            blurhash: None,
            original_bytes: 1,
            stripped: 0,
        };
        let row = alice
            .send_attachments(vec![fb], vec![item], String::new(), None, None)
            .unwrap()[0];
        let attachment = alice
            .with_core(|core| Ok(core.attachment_rows(row)?[0]))
            .unwrap();
        let node = |n: u8| HolderNode {
            id: [n; 32],
            addr: "192.0.2.1:4433".parse().unwrap(),
        };
        let expires_at = now() + 3_600;
        // Three holders, each with chunk 0.
        alice
            .with_core(|core| {
                for n in 1..=3 {
                    core.record_chunk_stored(attachment, node(n), 0, expires_at, now())?;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(
            holder_ids(&alice, attachment),
            vec![[1; 32], [2; 32], [3; 32]]
        );

        let sink = DeviceSink::new(&alice);
        let held = DbLock::acquire(&dir.path().join("alice.lock"), Duration::ZERO).unwrap();
        sink.holder_failed(attachment, [1; 32]);
        let started = std::time::Instant::now();
        sink.chunk_stored(attachment, node(4), 0, expires_at);
        // Behind a waiting record: tried, not waited for.
        assert!(started.elapsed() < Duration::from_millis(200));
        assert_eq!(sink.queue.lock().unwrap().len(), 2);
        drop(held);
        assert_eq!(
            holder_ids(&alice, attachment),
            vec![[1; 32], [2; 32], [3; 32]]
        );

        sink.chunk_stored(attachment, node(4), 1, expires_at);
        assert!(sink.queue.lock().unwrap().is_empty());
        assert!(!sink.cancelled(attachment), "every record taken");
        assert_eq!(
            holder_ids(&alice, attachment),
            vec![[2; 32], [3; 32], [4; 32]]
        );
    }

    /// One run at a time; a cancel counts only while one goes.
    #[test]
    fn one_run_at_a_time() {
        let t = Transfers::default();
        t.cancel(1);
        assert!(!t.cancelled(1));
        let run = t.begin().unwrap();
        assert!(t.begin().is_none());
        t.cancel(1);
        assert!(t.cancelled(1));
        t.resume(1);
        assert!(!t.cancelled(1));
        t.cancel(2);
        drop(run);
        assert!(!t.cancelled(2));
        assert!(t.begin().is_some());
    }

    #[test]
    fn preview_of_items_counts_known_kinds() {
        assert_eq!(AttachmentPreview::of_items(&[]), None);
        assert_eq!(AttachmentPreview::of_items(&[info(None)]), None);
        assert_eq!(
            AttachmentPreview::of_items(&[
                info(Some(AttachmentKind::Photo)),
                info(None),
                info(Some(AttachmentKind::Video)),
            ]),
            Some(AttachmentPreview {
                kind: AttachmentKind::Photo,
                count: 2,
                mixed: true,
            })
        );
    }
}
