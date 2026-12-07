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

use barking_core::attachment::{
    CHUNK_BYTES, DownloadPolicy, MIN_HOLDERS, NetKind, download_policy,
};
use barking_core::core::{self as core_api, AttachmentView, TransferJob};
use barking_core::media::{HolderNode, MediaKind};
use barking_core::{Core, CoreError};
use barking_net::{NetState, QuicDialer, TransferOptions, TransferSink, run_transfers};

use crate::device::{Device, NetworkKind, now};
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
    /// A file (`File` only): at most 255 bytes, no control character.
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
    /// A file's name, as its sender gave it: shown only, never a path.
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
/// the progress it made, and the attachments the user cancelled while it
/// runs (asked between chunks). Ids are attachment rows.
#[derive(Default)]
pub(crate) struct Transfers {
    state: Mutex<RunState>,
}

#[derive(Default)]
struct RunState {
    running: bool,
    cancelled: HashSet<i64>,
    progress: HashMap<i64, Progress>,
}

/// The chunks a run recorded, some perhaps still waiting in memory.
#[derive(Default)]
struct Progress {
    /// Upload: the holders that took each chunk (a holder that failed
    /// since left out: its replacement takes them again).
    stored: HashMap<u16, HashSet<[u8; 32]>>,
    /// Download: chunks written.
    downloaded: BTreeSet<u16>,
}

/// Plaintext bytes of chunk `index` of a file of `size` bytes.
fn chunk_len(size: u64, index: u16) -> u64 {
    let start = u64::from(index) * CHUNK_BYTES;
    size.min(start + CHUNK_BYTES).saturating_sub(start)
}

impl Progress {
    /// Bytes of a file of `size` this run moved: the chunks on
    /// `MIN_HOLDERS`, or written.
    fn done_bytes(&self, size: u64) -> u64 {
        let up: u64 = self
            .stored
            .iter()
            .filter(|(_, holders)| holders.len() >= MIN_HOLDERS)
            .map(|(i, _)| chunk_len(size, *i))
            .sum();
        let down: u64 = self.downloaded.iter().map(|i| chunk_len(size, *i)).sum();
        up.max(down).min(size)
    }
}

/// The run in progress; ends it when dropped.
struct RunGuard<'a>(&'a Transfers);

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.running = false;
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
        s.cancelled.clear();
        s.progress.clear();
        Some(RunGuard(self))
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
        self.lock().cancelled.contains(&attachment)
    }

    fn note_stored(&self, attachment: i64, node: [u8; 32], index: u16) {
        let mut s = self.lock();
        s.progress
            .entry(attachment)
            .or_default()
            .stored
            .entry(index)
            .or_default()
            .insert(node);
    }

    /// `node` failed as a holder of `attachment`: the core drops it, its
    /// chunks no longer count.
    fn note_holder_failed(&self, attachment: i64, node: [u8; 32]) {
        if let Some(p) = self.lock().progress.get_mut(&attachment) {
            for holders in p.stored.values_mut() {
                holders.remove(&node);
            }
        }
    }

    fn note_downloaded(&self, attachment: i64, index: u16) {
        let mut s = self.lock();
        s.progress
            .entry(attachment)
            .or_default()
            .downloaded
            .insert(index);
    }

    /// `info` (of attachment row `attachment`) with the progress of the
    /// run in progress, when it moved further than recorded.
    fn add_progress(&self, attachment: i64, info: &mut AttachmentInfo) {
        if let Some(p) = self.lock().progress.get(&attachment) {
            info.done_bytes = info.done_bytes.max(p.done_bytes(info.size));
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

    /// The progress shown is that of the chunks recorded (`note_stored`,
    /// `note_downloaded`): the bytes put on each holder are not the file's.
    fn bytes_moved(&self, _attachment: i64, _bytes: u64) {}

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
        assert_eq!(p.done_bytes(size), 0);
        p.stored.insert(0, HashSet::from([[1; 32], [2; 32]]));
        p.stored
            .insert(1, HashSet::from([[1; 32], [2; 32], [3; 32]]));
        assert_eq!(p.done_bytes(size), size);
        let mut d = Progress::default();
        d.downloaded.insert(1);
        assert_eq!(d.done_bytes(size), 10);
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
