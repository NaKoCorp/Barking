//! Attachment transfers (spec partie B, "Cycle de vie"; plan, "no lock
//! during transfers"): the core hands self-contained jobs (keys, paths,
//! holders, signed deletions) to a runner that works outside the database
//! lock, and records each chunk as it goes.
//!
//! - Upload: my `Uploading` attachments, and my `Uploaded` ones, not erased
//!   nor expired, while a chunk sits on fewer than `HOLDERS` holders (the
//!   third keeps filling after the seal). One with no chunk accepted for
//!   `UPLOAD_GIVE_UP_SECS` becomes `UploadFailed` until a manual retry.
//!   My `Reuploading` ones (`plan_reupload`), and any once uploaded again,
//!   only on a network the re-upload guards allow (`reupload_allowed`);
//!   a re-upload not finished `UPLOAD_GIVE_UP_SECS` after it started is
//!   dropped (`give_up_reuploads`).
//! - Download: received attachments `Announced` or `Downloading` that the
//!   automatic download table allows on this network (unless the user
//!   cancelled them), or that the user asked for, on a message still
//!   stored, with a holder, not expired.
//! - Erase: my attachments every expected device confirmed, no message
//!   linking them still waiting to be sealed (a shared upload's later
//!   recipients become expected only then) and not uploading again,
//!   signed here (the deletion key never leaves the core).
//!
//! Confirmations: a received attachment that becomes `Downloaded` seals
//! `AttachmentReceived` for its sender (`seal_confirmation`); the device
//! holding the deletion key records those of expected devices
//! (`record_confirmations`, from `receive.rs`).
//!
//! "Demander à nouveau" (spec partie B, "Renvoi des médias"; plan,
//! Decisions): the recipient of an attachment expired undownloaded asks
//! its sender (`ask_again`, `AttachmentAsk`); the sender records the ask
//! within its own limits (`record_ask`) and answers it in a later pass
//! (`answer_asks`): with the holders of an upload again planned through
//! the same guards and budget as a resend's, or with none when the file is
//! gone (`AttachmentRenewed`), to the asker only. The recipient applies the
//! answer to the reference it has (`apply_renewal`).
//!
//! `attachment_views` gives what a bubble shows (spec partie H, "Bulles").

use std::path::PathBuf;

use rand_core::CryptoRng;
use rusqlite::{OptionalExtension, params};
use zeroize::{Zeroize, Zeroizing};

use super::attachments::{
    attachment_of, bitmap_len, drop_row, has_bit, known, linked, log_stored, rebuild_ref, store_ref,
};
use super::log_limit::log_per_contact;
use super::send::{Target, nothing_sealed};
use super::{Core, ephemeral, sync};
use crate::attachment::crypto::{DeleteKey, FileKey, placement};
use crate::attachment::files::{AttachmentFiles, LocalId};
use crate::attachment::{
    ASK_INTERVAL_SECS, CHUNK_BYTES, DownloadPolicy, HOLDERS, LIFETIME_SECS, MAX_ASKS, MIN_HOLDERS,
    NetKind, REUPLOAD_BYTES_PER_DAY, UPLOAD_GIVE_UP_SECS, WIFI_ONLY_ABOVE, download_policy,
};
use crate::content::ExtContent;
use crate::identity::{DeviceId, DeviceKeys, Fingerprint};
use crate::media::{HolderNode, MediaKind, MediaRef, MediaSource};
use crate::store::{
    AttachmentState, Direction, MessageStatus, Queries, arr, map_err, to_i64, to_u64,
};
use crate::transparency::TransparencyEvent;
use crate::{CoreError, Result};

/// A node holding chunks of an attachment I send, and the chunks it
/// accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HolderProgress {
    pub node: HolderNode,
    /// Indices of the chunks it accepted, ascending.
    pub done: Vec<u16>,
}

/// Chunks of my attachment to put on its holders: each holder gets the
/// chunks not in its `done`, read from `file` and sealed with `key` just
/// before sending; the runner completes `holders` to `HOLDERS` with nodes
/// around `placement`.
pub struct UploadJob {
    pub attachment: i64,
    pub key: FileKey,
    /// The prepared plaintext.
    pub file: PathBuf,
    pub size: u64,
    pub padded: u64,
    /// The mailbox the holders are chosen around.
    pub placement: [u8; 16],
    /// The public deletion key the nodes keep with the chunks.
    pub delete_public: [u8; 32],
    /// The expiry asked of the nodes (they clamp it to 7 days).
    pub expires_at: u64,
    /// The holders known so far, in the order they were added.
    pub holders: Vec<HolderProgress>,
    /// An upload again (re-upload), not the first one.
    pub again: bool,
}

/// Chunks of a received attachment to fetch, each opened with `key` and
/// written at its offset in `file` once authenticated.
pub struct DownloadJob {
    pub attachment: i64,
    pub key: FileKey,
    /// The local file, created empty (sparse) for the download.
    pub file: PathBuf,
    pub size: u64,
    pub padded: u64,
    /// The holders of the reference, in its order.
    pub holders: Vec<HolderNode>,
    /// Indices of the chunks already written, ascending.
    pub done: Vec<u16>,
    pub expires_at: u64,
}

/// The deletion of my attachment's chunks from its holders that have not
/// taken it yet, signed at `at` by its deletion key over
/// `delete_signed_bytes(delete_public, at)`.
pub struct EraseJob {
    pub attachment: i64,
    pub holders: Vec<HolderNode>,
    pub delete_public: [u8; 32],
    pub at: u64,
    pub sig: [u8; 64],
}

/// A transfer for the runner (`Core::next_transfers`).
pub enum TransferJob {
    Upload(UploadJob),
    Download(DownloadJob),
    Erase(EraseJob),
}

/// What a bubble shows of an attachment (spec partie H, "États").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentPhase {
    /// Mine, its chunks going to the holders: "Envoi", a ring, cancel.
    Uploading,
    /// Mine, sealed: the delivery states under the bubble.
    Sent,
    /// Received, not downloaded: "Toucher pour télécharger".
    ToDownload,
    /// Received, chunks coming: a ring, cancel.
    Downloading,
    /// The file is here.
    Ready,
    /// An upload or a download failed: "Réessayer".
    Failed,
    /// Expired, never downloaded: "Expiré", "Demander à nouveau".
    Expired,
    /// No holder, or a device that cannot fetch it: "Plus disponible".
    Unavailable,
}

/// One attachment of a message, for its bubble (`Core::attachment_views`).
/// No `Debug`: it holds a file name and a path.
#[derive(Clone, PartialEq)]
pub struct AttachmentView {
    /// Position in the album.
    pub index: u8,
    /// `None` for a kind this client does not know (`raw_kind`).
    pub kind: Option<MediaKind>,
    /// The kind number as received, known or not.
    pub raw_kind: u8,
    pub phase: AttachmentPhase,
    pub size: u64,
    /// Bytes of the file uploaded (on `MIN_HOLDERS` holders) or downloaded.
    pub done_bytes: u64,
    pub mime: String,
    pub width: u16,
    pub height: u16,
    pub duration_ms: Option<u32>,
    pub waveform: Option<[u8; 32]>,
    pub file_name: Option<String>,
    pub blurhash: Option<String>,
    /// The local file: set only once `Ready`, or for my own sent file.
    pub path: Option<PathBuf>,
    /// Nodes holding it: my holder rows, or the reference's holders.
    pub holders: u8,
    pub expires_at: u64,
    /// When its chunks were erased from the nodes (mine).
    pub erased_at: Option<u64>,
    /// Size before compression (mine).
    pub original_bytes: Option<u64>,
    /// Metadata removed (`attachment::STRIPPED_*`, mine).
    pub stripped: u8,
    /// Downloaded without a touch on this network (never once the user
    /// cancelled its download).
    pub auto: bool,
    /// "Demander à nouveau" left (received from a contact, not
    /// unavailable).
    pub asks_left: u8,
}

/// What `Core::ask_again` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskOutcome {
    /// The ask is sealed for the sender.
    Sent,
    /// Asked less than `ASK_INTERVAL_SECS` ago.
    TooSoon,
    /// Asked `MAX_ASKS` times already.
    NoAsksLeft,
}

/// An attachment row.
struct Row {
    id: i64,
    direction: Direction,
    sender_fp: Option<Fingerprint>,
    wire_id: [u8; 16],
    media: MediaRef,
    state: AttachmentState,
    file: Option<String>,
    done: Vec<u8>,
    requested: bool,
    declined: bool,
    original_bytes: Option<u64>,
    stripped: u8,
    asks: u8,
    erased_at: Option<u64>,
    /// When its last re-upload started (`plan_reupload`).
    reupload_at: Option<u64>,
}

impl Row {
    fn kind(&self) -> Result<MediaKind> {
        MediaKind::from_u8(self.media.kind).ok_or(CoreError::Store("attachment kind".into()))
    }
}

impl Core {
    /// The transfers to run now on `net` (module doc), uploads first, then
    /// downloads, then erasures, each by attachment row. An `Uploading`
    /// attachment with no chunk accepted for `UPLOAD_GIVE_UP_SECS` (since
    /// its last chunk, else its creation) becomes `UploadFailed` here and is
    /// not listed; a `Reuploading` one started `UPLOAD_GIVE_UP_SECS` ago is
    /// dropped (`give_up_reuploads`). An upload again (`Reuploading`, or
    /// filling its third holder once uploaded again) is listed only on a
    /// network the re-upload guards allow (`reupload_allowed`), its budget
    /// already charged by `plan_reupload`. A download's local file is
    /// created (empty) here when it has none; without an attachment
    /// directory nothing is downloaded. The local lifecycle runs first
    /// (`sweep_attachment_files`): an attachment no message links any more
    /// is neither downloaded nor uploaded, and an `Uploading` one only for
    /// a message still `Uploading`. Best effort: a sweep that fails never
    /// holds the transfers back (it is done again at the next call).
    pub fn next_transfers(&mut self, now: u64, net: NetKind) -> Result<Vec<TransferJob>> {
        self.ensure_active()?;
        let _ = self.sweep_attachment_files(now);
        let files = self.attachment_files.clone();
        self.store.transaction(|tx| {
            give_up_uploads(tx, now)?;
            give_up_reuploads(tx, now)?;
            let mut jobs = Vec::new();
            for id in ids(
                tx,
                // Not once every expected device confirmed: the erasure
                // takes it, a holder filled later would keep its chunks.
                // An `Uploading` one only for a message still waiting for
                // it (not one stranded, `sweep_attachment_files`).
                "direction = ?1 AND state IN (?2, ?3, ?4) AND erased_at IS NULL \
                 AND NOT (EXISTS (SELECT 1 FROM attachment_expected e \
                         WHERE e.attachment = attachments.id) \
                     AND NOT EXISTS (SELECT 1 FROM attachment_expected e \
                         WHERE e.attachment = attachments.id AND e.confirmed_at IS NULL)) \
                 AND (state <> ?2 OR EXISTS (SELECT 1 FROM message_attachments ma \
                     JOIN messages m ON m.id = ma.message_row \
                     WHERE ma.attachment = attachments.id AND m.status = ?5))",
                params![
                    Direction::Out as i64,
                    AttachmentState::Uploading as i64,
                    AttachmentState::Uploaded as i64,
                    AttachmentState::Reuploading as i64,
                    MessageStatus::Uploading as i64
                ],
            )? {
                if let Some(job) = upload_job(tx, id, now, net)? {
                    jobs.push(TransferJob::Upload(job));
                }
            }
            if let Some(files) = &files {
                for id in ids(
                    tx,
                    "direction = ?1 AND state IN (?2, ?3) AND EXISTS (SELECT 1 FROM \
                     message_attachments ma JOIN messages m ON m.id = ma.message_row \
                     WHERE ma.attachment = attachments.id)",
                    params![
                        Direction::In as i64,
                        AttachmentState::Announced as i64,
                        AttachmentState::Downloading as i64
                    ],
                )? {
                    if let Some(job) = download_job(tx, files, id, now, net)? {
                        jobs.push(TransferJob::Download(job));
                    }
                }
            }
            for id in ids(
                tx,
                // Not while a message linking it waits to be sealed (a
                // shared upload: its recipients become expected only
                // then), nor while it uploads again.
                "direction = ?1 AND delete_key IS NOT NULL AND erased_at IS NULL \
                 AND state <> ?2 \
                 AND EXISTS (SELECT 1 FROM attachment_expected e \
                     WHERE e.attachment = attachments.id) \
                 AND NOT EXISTS (SELECT 1 FROM attachment_expected e \
                     WHERE e.attachment = attachments.id AND e.confirmed_at IS NULL) \
                 AND NOT EXISTS (SELECT 1 FROM message_attachments ma \
                     JOIN messages m ON m.id = ma.message_row \
                     WHERE ma.attachment = attachments.id AND m.status = ?3) \
                 AND EXISTS (SELECT 1 FROM attachment_holders h \
                     WHERE h.attachment = attachments.id AND h.erased_at IS NULL)",
                params![
                    Direction::Out as i64,
                    AttachmentState::Reuploading as i64,
                    MessageStatus::Uploading as i64
                ],
            )? {
                if let Some(job) = erase_job(tx, id, now)? {
                    jobs.push(TransferJob::Erase(job));
                }
            }
            Ok(jobs)
        })
    }

    /// Forgets the node `node` as a holder of my attachment `attachment`
    /// (it refused or failed), so another node can take its place. A holder
    /// that accepted every chunk is kept: nothing changes. An unknown holder
    /// is no error; `Malformed` for an attachment that is not one I send.
    pub fn drop_holder(&mut self, attachment: i64, node: [u8; 32]) -> Result<()> {
        self.ensure_active()?;
        self.store.transaction(|tx| {
            let row = mine(tx, attachment)?;
            let chunks = chunks_of(&row)?;
            let done: Option<Vec<u8>> = tx
                .conn()
                .query_row(
                    "SELECT done FROM attachment_holders WHERE attachment = ?1 AND node = ?2",
                    params![attachment, node.as_slice()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_err)?;
            let Some(done) = done else {
                return Ok(());
            };
            if (0..chunks).all(|i| has_bit(&done, i)) {
                return Ok(());
            }
            tx.conn()
                .execute(
                    "DELETE FROM attachment_holders WHERE attachment = ?1 AND node = ?2",
                    params![attachment, node.as_slice()],
                )
                .map_err(map_err)?;
            Ok(())
        })
    }

    /// Records that chunk `index` of the received attachment `attachment`
    /// is written and authenticated: it becomes `Downloading`, and
    /// `Downloaded` once every chunk is, which seals its confirmation for
    /// its sender (`seal_confirmation`); one the user cancelled (declined,
    /// not asked again) keeps the chunk but stays `Announced`. Nothing for
    /// a row gone, no longer linked to a message (its message erased: the
    /// sweep drops it) or not downloading (`Announced`, `Downloading`);
    /// `Malformed` for an attachment I send or a chunk past its last.
    pub fn record_chunk_downloaded(
        &mut self,
        attachment: i64,
        index: u16,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        let me = self.fingerprint();
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let Some(row) = load_row(tx, attachment)? else {
                return Ok(());
            };
            if row.direction != Direction::In {
                return Err(CoreError::Malformed("attachment"));
            }
            if !matches!(
                row.state,
                AttachmentState::Announced | AttachmentState::Downloading
            ) || linked_to_none(tx, attachment)?
            {
                return Ok(());
            }
            let chunks = chunks_of(&row)?;
            if index >= chunks {
                return Err(CoreError::Malformed("chunk index"));
            }
            let mut done = row.done.clone();
            done.resize(bitmap_len(chunks), 0);
            done[usize::from(index / 8)] |= 1 << (index % 8);
            let state = if row.declined && !row.requested {
                // A chunk still in flight when the user cancelled: kept,
                // the download stays cancelled.
                AttachmentState::Announced
            } else if (0..chunks).all(|i| has_bit(&done, i)) {
                AttachmentState::Downloaded
            } else {
                AttachmentState::Downloading
            };
            tx.conn()
                .execute(
                    "UPDATE attachments SET done = ?2, state = ?3, progress_at = ?4 WHERE id = ?1",
                    params![attachment, done, state as i64, to_i64(now)],
                )
                .map_err(map_err)?;
            if state == AttachmentState::Downloaded {
                seal_confirmation(tx, device, me, &row, now, rng)?;
            }
            Ok(())
        })
    }

    /// Records that the download of `attachment` failed: `Expired` when
    /// every holder answered "not found" (`expired`) and its reference is
    /// past its expiry, else `DownloadFailed` ("Réessayer"). Nothing for a
    /// row gone or not downloading; `Malformed` for an attachment I send.
    pub fn record_download_failed(
        &mut self,
        attachment: i64,
        expired: bool,
        now: u64,
    ) -> Result<()> {
        self.ensure_active()?;
        self.store.transaction(|tx| {
            let Some(mut row) = load_row(tx, attachment)? else {
                return Ok(());
            };
            if row.direction != Direction::In {
                return Err(CoreError::Malformed("attachment"));
            }
            if !matches!(
                row.state,
                AttachmentState::Announced | AttachmentState::Downloading
            ) {
                return Ok(());
            }
            let state = if expired && now >= attachment_of(&mut row.media)?.expires_at {
                AttachmentState::Expired
            } else {
                AttachmentState::DownloadFailed
            };
            set_state(tx, attachment, state)
        })
    }

    /// Records that the holders `nodes` of my attachment `attachment` took
    /// its deletion at `now`: each holds nothing any more (`erased_at`, its
    /// chunks and expiry cleared); one not a holder, or erased already,
    /// changes nothing. The others stay listed for the erasure
    /// (`next_transfers`). Once every holder took it, the attachment is
    /// erased (`erased_at = now`) and `AttachmentErased` is logged, with
    /// the holders that took it, for each contact it went to (a message
    /// linking it, or a contact expected to confirm it: the message may be
    /// deleted here already). Once only: nothing for an attachment already
    /// erased. `Malformed` for an attachment that is not one I send.
    pub fn record_erased(&mut self, attachment: i64, nodes: &[[u8; 32]], now: u64) -> Result<()> {
        self.ensure_active()?;
        let me = self.fingerprint();
        self.store.transaction(|tx| {
            let row = mine(tx, attachment)?;
            if row.erased_at.is_some() {
                return Ok(());
            }
            let chunks = chunks_of(&row)?;
            for node in nodes {
                tx.conn()
                    .execute(
                        "UPDATE attachment_holders SET erased_at = ?3, done = ?4, \
                         expires_at = NULL \
                         WHERE attachment = ?1 AND node = ?2 AND erased_at IS NULL",
                        params![
                            attachment,
                            node.as_slice(),
                            to_i64(now),
                            vec![0u8; bitmap_len(chunks)]
                        ],
                    )
                    .map_err(map_err)?;
            }
            let (left, erased): (i64, i64) = tx
                .conn()
                .query_row(
                    "SELECT count(*) FILTER (WHERE erased_at IS NULL), \
                     count(*) FILTER (WHERE erased_at IS NOT NULL) \
                     FROM attachment_holders WHERE attachment = ?1",
                    params![attachment],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(map_err)?;
            if left > 0 || erased == 0 {
                return Ok(());
            }
            let nodes = u8::try_from(erased).unwrap_or(u8::MAX);
            tx.conn()
                .execute(
                    "UPDATE attachments SET erased_at = ?2 WHERE id = ?1",
                    params![attachment, to_i64(now)],
                )
                .map_err(map_err)?;
            let contacts: Vec<Vec<u8>> = {
                let mut stmt = tx
                    .conn()
                    .prepare(
                        "SELECT m.contact_fp FROM message_attachments ma \
                         JOIN messages m ON m.id = ma.message_row WHERE ma.attachment = ?1 \
                         UNION SELECT account FROM attachment_expected \
                         WHERE attachment = ?1 AND account <> ?2 ORDER BY 1",
                    )
                    .map_err(map_err)?;
                stmt.query_map(params![attachment, me.0.as_slice()], |r| r.get(0))
                    .map_err(map_err)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(map_err)?
            };
            for contact in contacts {
                let contact = Fingerprint(arr(contact)?);
                log_per_contact(
                    tx,
                    contact,
                    &TransparencyEvent::AttachmentErased { contact, nodes },
                    now,
                )?;
            }
            Ok(())
        })
    }

    /// The user asks for attachment `index` of the received message
    /// `message_row`: it downloads whatever the network
    /// (`requested = 1`), a cancel before forgotten (`declined = 0`). One
    /// whose every chunk came in while it was cancelled becomes
    /// `Downloaded` here, its confirmation sealed at `now`.
    /// `MessageNotFound`, or `Malformed` for no such
    /// attachment or one I send.
    pub fn request_download(
        &mut self,
        message_row: i64,
        index: u8,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        let me = self.fingerprint();
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let id = attachment_at(tx, message_row, index)?;
            let row = load_row(tx, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
            if row.direction != Direction::In {
                return Err(CoreError::Malformed("attachment"));
            }
            // An item this client cannot read: nothing to download.
            if known(&row.media).is_none() {
                return Ok(());
            }
            tx.conn()
                .execute(
                    "UPDATE attachments SET requested = 1, declined = 0 WHERE id = ?1",
                    params![id],
                )
                .map_err(map_err)?;
            // Every chunk came in while it was cancelled: nothing to fetch.
            let chunks = chunks_of(&row)?;
            if matches!(
                row.state,
                AttachmentState::Announced | AttachmentState::Downloading
            ) && (0..chunks).all(|i| has_bit(&row.done, i))
            {
                set_state(tx, id, AttachmentState::Downloaded)?;
                seal_confirmation(tx, device, me, &row, now, rng)?;
            }
            Ok(())
        })
    }

    /// Cancels the transfer of attachment `index` of `message_row`. A
    /// download: no longer requested and declined (never started again by
    /// itself, whatever the network, until `request_download`), back to
    /// `Announced` if it was `Downloading`, its chunks already written
    /// kept. An upload of a
    /// message still `Uploading`: the message is erased
    /// (`ephemeral::erase_row`), tombstoned at `now`, with the rows of its
    /// attachments no other message links (never sealed: no one holds
    /// their reference; chunks already on nodes expire there); their files
    /// go once committed (`sweep_attachment_files`). Nothing for a message
    /// already sealed. `MessageNotFound`, or `Malformed` for no such
    /// attachment.
    pub fn cancel_transfer(&mut self, message_row: i64, index: u8, now: u64) -> Result<()> {
        self.ensure_active()?;
        let change = self.store.transaction(|tx| {
            let id = attachment_at(tx, message_row, index)?;
            let row = load_row(tx, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
            if row.direction == Direction::In {
                tx.conn()
                    .execute(
                        "UPDATE attachments SET requested = 0, declined = 1, \
                         state = CASE WHEN state = ?2 THEN ?3 ELSE state END WHERE id = ?1",
                        params![
                            id,
                            AttachmentState::Downloading as i64,
                            AttachmentState::Announced as i64
                        ],
                    )
                    .map_err(map_err)?;
                return Ok(None);
            }
            let Some(mut message) = tx.message_by_row(message_row)? else {
                return Err(CoreError::MessageNotFound);
            };
            message.body.zeroize();
            if message.status != MessageStatus::Uploading {
                return Ok(None);
            }
            let links = linked(tx, message_row)?;
            ephemeral::erase_row(tx, message_row, now)?;
            for attachment in links {
                if linked_to_none(tx, attachment)? {
                    drop_row(tx, attachment)?;
                }
            }
            Ok(Some((message.contact_fp, message_row)))
        })?;
        self.note_changes(change);
        // Committed: the files go. A sweep that fails is done again at the
        // next `next_transfers`.
        let _ = self.sweep_attachment_files(now);
        Ok(())
    }

    /// "Réessayer" on `message_row`: each attachment `UploadFailed` whose
    /// prepared file is still the one imported (`check_prepared`) uploads
    /// again (`Uploading`, its reference expiring at `now + LIFETIME_SECS`,
    /// the holders that took every chunk kept but their chunks and expiries
    /// cleared, the nodes taking each chunk again under the new expiry, the
    /// others dropped so that new nodes are tried: `reset_holders`); one
    /// whose file is gone or changed leaves with no holder (`Uploaded`, no
    /// holder row, no file: the recipient shows it "plus disponible");
    /// one whose file cannot be read now stays `UploadFailed`. Each
    /// `DownloadFailed` downloads again (`Downloading`, requested).
    /// `MessageNotFound`.
    pub fn retry_transfer(&mut self, message_row: i64, now: u64) -> Result<()> {
        self.ensure_active()?;
        self.store.transaction(|tx| {
            if tx.message_by_row(message_row)?.is_none() {
                return Err(CoreError::MessageNotFound);
            }
            for id in linked(tx, message_row)? {
                let Some(mut row) = load_row(tx, id)? else {
                    continue;
                };
                match row.state {
                    AttachmentState::UploadFailed => {
                        match check_prepared(tx, &row, true)? {
                            Prepared::Unchanged => {}
                            Prepared::Unreadable => continue,
                            Prepared::Gone => {
                                leave_without_holders(tx, id, row.media)?;
                                continue;
                            }
                        }
                        let chunks = chunks_of(&row)?;
                        attachment_of(&mut row.media)?.expires_at =
                            now.saturating_add(LIFETIME_SECS);
                        store_ref(tx, id, &row.media)?;
                        reset_holders(tx, id, chunks)?;
                        tx.conn()
                            .execute(
                                "UPDATE attachments SET state = ?2, progress_at = ?3 \
                                 WHERE id = ?1",
                                params![id, AttachmentState::Uploading as i64, to_i64(now)],
                            )
                            .map_err(map_err)?;
                    }
                    AttachmentState::DownloadFailed => {
                        tx.conn()
                            .execute(
                                "UPDATE attachments SET state = ?2, requested = 1, declined = 0 \
                                 WHERE id = ?1",
                                params![id, AttachmentState::Downloading as i64],
                            )
                            .map_err(map_err)?;
                    }
                    _ => {}
                }
            }
            Ok(())
        })
    }

    /// "Demander à nouveau" on attachment `index` of the received message
    /// `message_row`, expired before it was downloaded (`Expired`, or still
    /// `Announced` or `Downloading` past its expiry: its view shows
    /// `Expired`): `NoAsksLeft` once asked `MAX_ASKS` times, `TooSoon`
    /// within `ASK_INTERVAL_SECS` of the last ask; otherwise
    /// `AttachmentAsk { id }` is sealed for its sender's devices (queued
    /// without a message row) and counted (`asks`, `asked_at = now`): `Sent`.
    /// `MessageNotFound`; `Malformed` for no such attachment, one I send, a
    /// copy of mine from another device of mine, one of a kind this client
    /// does not know, or one not expired; `UnknownContact` or
    /// `ContactBlocked` for its sender; `NoSession` or `StaleCard` when no
    /// device of the sender could be sealed for (nothing spent).
    pub fn ask_again(
        &mut self,
        message_row: i64,
        index: u8,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<AskOutcome> {
        self.ensure_active()?;
        let me = self.fingerprint();
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let id = attachment_at(tx, message_row, index)?;
            let mut row = load_row(tx, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
            let sender = match row.sender_fp {
                Some(sender)
                    if row.direction == Direction::In
                        && sender != me
                        && known(&row.media).is_some() =>
                {
                    sender
                }
                _ => return Err(CoreError::Malformed("attachment")),
            };
            let expired = match row.state {
                AttachmentState::Expired => true,
                AttachmentState::Announced | AttachmentState::Downloading => {
                    now >= attachment_of(&mut row.media)?.expires_at
                }
                _ => false,
            };
            if !expired {
                return Err(CoreError::Malformed("attachment not expired"));
            }
            if row.asks >= MAX_ASKS {
                return Ok(AskOutcome::NoAsksLeft);
            }
            let asked_at: Option<i64> = tx
                .conn()
                .query_row(
                    "SELECT asked_at FROM attachments WHERE id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .map_err(map_err)?;
            if asked_at.is_some_and(|at| to_u64(at).saturating_add(ASK_INTERVAL_SECS) > now) {
                return Ok(AskOutcome::TooSoon);
            }
            if tx.get_contact(sender)?.is_none() {
                return Err(CoreError::UnknownContact);
            }
            if tx.block_state(sender)?.blocked {
                return Err(CoreError::ContactBlocked);
            }
            let body = ExtContent::AttachmentAsk { id: row.wire_id }.to_body();
            if sync::seal_rowless(tx, device, &Target::Contact(sender), &body, now, rng)?.is_empty()
            {
                // Nothing left: the ask is not spent.
                return Err(nothing_sealed(tx, sender, now)?);
            }
            tx.conn()
                .execute(
                    "UPDATE attachments SET asks = asks + 1, asked_at = ?2 WHERE id = ?1",
                    params![id, to_i64(now)],
                )
                .map_err(map_err)?;
            Ok(AskOutcome::Sent)
        })
    }

    /// Answers the asks owed (`record_ask`), oldest first, at `now`, each in
    /// its own transaction (`answer_ask`): one that fails is left owed, tried
    /// again by the next pass (and lapses in time), without stopping the
    /// others nor undoing the caller's work. Returns the uploads again it
    /// planned. For each:
    ///
    /// - its contact gone or blocked: no answer (nothing goes to a blocked
    ///   contact), the ask no longer owed;
    /// - owed for `LIFETIME_SECS` already (an upload again still waiting for
    ///   its network or budget, or running): it lapses unanswered, nothing
    ///   more charged for it; the asker may ask again within its limits;
    /// - its attachment `Uploaded` and held for a while yet (`held_fresh`):
    ///   its reference rebuilt from its holders (`rebuild_ref`) and sent as
    ///   `AttachmentRenewed { id, holders, expires_at }`, to the asker's
    ///   devices only (none reachable: still owed);
    ///   `AttachmentStored { again: true }` logged when it was uploaded
    ///   again since the ask;
    /// - its prepared file gone (`ReuploadPlan::NoFile`):
    ///   `AttachmentRenewed { id, holders: [], expires_at: 0 }`, "plus
    ///   disponible";
    /// - otherwise (its chunks erased from the nodes too: a new cycle), on
    ///   `net` (`None`: a pass that plans nothing), an upload again
    ///   (`plan_reupload`, `ReuploadCause::Ask`) through the guards and
    ///   budget of a resend's: the answer waits for it, or for a pass where
    ///   it may run.
    pub(super) fn answer_asks(
        &mut self,
        net: Option<NetKind>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> u32 {
        let Ok(owed) = owed_asks(&self.store) else {
            return 0;
        };
        let mut planned = 0u32;
        for (id, contact, asked_at) in owed {
            let Core { store, device, .. } = self;
            let answered = store
                .transaction(|tx| answer_ask(tx, device, id, &contact, asked_at, net, now, rng));
            // An error leaves the ask owed: the next pass tries it again.
            if let Ok(true) = answered {
                planned += 1;
            }
        }
        planned
    }

    /// The attachment rows of `message_row` in album order (the ids the
    /// transfer jobs and their records carry), empty for a message without
    /// any: what lets a runner match its in-flight progress and the user's
    /// cancels to the views of `attachment_views`.
    pub fn attachment_rows(&self, message_row: i64) -> Result<Vec<i64>> {
        linked(&self.store, message_row)
    }

    /// The attachments of `message_row` in album order, as its bubble
    /// shows them at `now` on `net` (empty for a message without any). A
    /// received attachment not downloaded past its expiry shows `Expired`.
    pub fn attachment_views(
        &self,
        message_row: i64,
        now: u64,
        net: NetKind,
    ) -> Result<Vec<AttachmentView>> {
        let q = &self.store;
        let me = self.fingerprint();
        linked(q, message_row)?
            .into_iter()
            .enumerate()
            .map(|(index, id)| {
                let row = load_row(q, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
                view(q, row, u8::try_from(index).unwrap_or(u8::MAX), me, now, net)
            })
            .collect()
    }
}

/// Columns `load_row` reads, in `Row` order.
const ROW_COLUMNS: &str = "id, direction, sender_fp, wire_id, ref, state, file, done, \
     requested, declined, original_bytes, stripped, asks, erased_at, reupload_at";

fn load_row(q: &impl Queries, id: i64) -> Result<Option<Row>> {
    type Raw = (
        i64,
        i64,
        Option<Vec<u8>>,
        Vec<u8>,
        Vec<u8>,
        i64,
        Option<String>,
        Option<Vec<u8>>,
        bool,
        bool,
        Option<i64>,
        u8,
        i64,
        Option<i64>,
        Option<i64>,
    );
    let raw: Option<Raw> = q
        .conn()
        .query_row(
            &format!("SELECT {ROW_COLUMNS} FROM attachments WHERE id = ?1"),
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                    r.get(14)?,
                ))
            },
        )
        .optional()
        .map_err(map_err)?;
    let Some((
        id,
        direction,
        sender_fp,
        wire_id,
        media,
        state,
        file,
        done,
        requested,
        declined,
        original_bytes,
        stripped,
        asks,
        erased_at,
        reupload_at,
    )) = raw
    else {
        return Ok(None);
    };
    Ok(Some(Row {
        id,
        direction: if direction == Direction::Out as i64 {
            Direction::Out
        } else {
            Direction::In
        },
        sender_fp: sender_fp.map(arr).transpose()?.map(Fingerprint),
        wire_id: arr(wire_id)?,
        media: postcard::from_bytes(&media).map_err(|_| CoreError::Store("reference".into()))?,
        state: AttachmentState::from_i64(state)?,
        file,
        done: done.unwrap_or_default(),
        requested,
        declined,
        original_bytes: original_bytes.map(to_u64),
        stripped,
        asks: u8::try_from(asks).unwrap_or(u8::MAX),
        erased_at: erased_at.map(to_u64),
        reupload_at: reupload_at.map(to_u64),
    }))
}

/// My attachment row `id`; `Malformed` for a received one or none.
fn mine(q: &impl Queries, id: i64) -> Result<Row> {
    match load_row(q, id)? {
        Some(row) if row.direction == Direction::Out => Ok(row),
        _ => Err(CoreError::Malformed("attachment")),
    }
}

fn chunks_of(row: &Row) -> Result<u16> {
    match &row.media.source {
        MediaSource::Attachment(a) => Ok(a.chunks),
        _ => Err(CoreError::Store("not an attachment".into())),
    }
}

fn set_state(q: &impl Queries, id: i64, state: AttachmentState) -> Result<()> {
    q.conn()
        .execute(
            "UPDATE attachments SET state = ?2 WHERE id = ?1",
            params![id, state as i64],
        )
        .map_err(map_err)?;
    Ok(())
}

/// The attachment rows matching `condition`, by id.
fn ids(q: &impl Queries, condition: &str, args: impl rusqlite::Params) -> Result<Vec<i64>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT id FROM attachments WHERE {condition} ORDER BY id"
        ))
        .map_err(map_err)?;
    stmt.query_map(args, |r| r.get(0))
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)
}

/// The attachment at `index` of the message row `message_row`.
fn attachment_at(q: &impl Queries, message_row: i64, index: u8) -> Result<i64> {
    let exists: bool = q
        .conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE id = ?1)",
            params![message_row],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    if !exists {
        return Err(CoreError::MessageNotFound);
    }
    q.conn()
        .query_row(
            "SELECT attachment FROM message_attachments WHERE message_row = ?1 AND idx = ?2",
            params![message_row, index],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?
        .ok_or(CoreError::Malformed("attachment index"))
}

/// My `Uploading` attachments with no chunk accepted for
/// `UPLOAD_GIVE_UP_SECS` (since the last one, else since their creation)
/// become `UploadFailed`.
fn give_up_uploads(q: &impl Queries, now: u64) -> Result<()> {
    q.conn()
        .execute(
            "UPDATE attachments SET state = ?3 \
             WHERE direction = ?1 AND state = ?2 \
             AND coalesce(progress_at, created_at) <= ?4",
            params![
                Direction::Out as i64,
                AttachmentState::Uploading as i64,
                AttachmentState::UploadFailed as i64,
                to_i64(now.saturating_sub(UPLOAD_GIVE_UP_SECS)),
            ],
        )
        .map_err(map_err)?;
    Ok(())
}

/// My `Reuploading` attachments started `UPLOAD_GIVE_UP_SECS` ago or more
/// (`reupload_at`) are dropped: back to `Uploaded`, their holders and their
/// reference expired at `now`, so that no third-holder upload takes them up
/// outside the guards; the next pass may plan them again, and charge them
/// again (`plan_reupload`).
fn give_up_reuploads(q: &impl Queries, now: u64) -> Result<()> {
    let late = ids(
        q,
        "direction = ?1 AND state = ?2 AND coalesce(reupload_at, created_at) <= ?3",
        params![
            Direction::Out as i64,
            AttachmentState::Reuploading as i64,
            to_i64(now.saturating_sub(UPLOAD_GIVE_UP_SECS)),
        ],
    )?;
    for id in late {
        let Some(mut row) = load_row(q, id)? else {
            continue;
        };
        let a = attachment_of(&mut row.media)?;
        a.expires_at = a.expires_at.min(now);
        store_ref(q, id, &row.media)?;
        q.conn()
            .execute(
                "UPDATE attachment_holders SET expires_at = min(coalesce(expires_at, ?2), ?2) \
                 WHERE attachment = ?1",
                params![id, to_i64(now)],
            )
            .map_err(map_err)?;
        set_state(q, id, AttachmentState::Uploaded)?;
    }
    Ok(())
}

/// The `CoreError::File` operations of `AttachmentFiles` that mean the
/// prepared file is gone or changed for good (`plan_reupload`).
const FILE_MISSING: &str = "missing file";
const FILE_CHANGED: &str = "file changed";

/// Meta key of the re-upload budget, all contacts together: `(UTC day of
/// `mailbox::day_of`, padded bytes charged that day)`.
const META_REUPLOAD_DAY: &str = "attachment_reupload_day";

/// A sent attachment is fresh enough to go out again as it is when every
/// chunk stays on its holders this much longer.
const FRESH_FOR_SECS: u64 = 86_400;

/// Why my attachment uploads again (`plan_reupload`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReuploadCause {
    /// Before an automatic resend of a message linking it, or a manual
    /// Retry of one.
    Resend,
    /// To answer a contact's "Demander à nouveau" (`answer_asks`).
    Ask(Fingerprint),
}

/// What `plan_reupload` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReuploadPlan {
    /// The re-upload is planned and charged: `Reuploading`.
    Planned,
    /// Already uploading again: nothing changed, nothing charged.
    Running,
    /// Not on this network, or not within today's budget: nothing changed.
    Waiting,
    /// The prepared file is gone or changed (`verify_plain`): nothing can
    /// be uploaded from it.
    NoFile,
}

/// Whether an upload again of `padded` bytes may go on `net` (spec partie
/// B, "Garde-fous propres aux médias"): never in Low Data Mode
/// (`Constrained`), above `WIFI_ONLY_ABOVE` on Wi-Fi only.
fn reupload_allowed(padded: u64, net: NetKind) -> bool {
    match net {
        NetKind::Wifi => true,
        NetKind::Cellular => padded <= WIFI_ONLY_ABOVE,
        NetKind::Constrained => false,
    }
}

/// Padded bytes of re-upload charged on the UTC day of `now`, out of
/// `REUPLOAD_BYTES_PER_DAY`.
fn reupload_budget_used(q: &impl Queries, now: u64) -> Result<u64> {
    Ok(match q.get_meta::<(u32, u64)>(META_REUPLOAD_DAY)? {
        Some((day, used)) if day == crate::mailbox::day_of(now) => used,
        _ => 0,
    })
}

/// Plans my attachment `attachment` to upload again (`cause`) at `now` on
/// `net` (plan, "re-upload guards"), in the caller's transaction:
///
/// - `Running` when it is `Reuploading` already;
/// - a new cycle for one erased from the nodes (`erased_at`): its holder
///   rows go, its expected devices are to confirm again (the erasure then
///   waits for them, or the expiry), it is no longer erased;
/// - `NoFile` when its prepared file is missing, or no longer the one
///   imported (`AttachmentFiles::verify_plain`: the same key and nonces
///   over another plaintext would reuse a nonce): no upload starts from it;
///   any other I/O error reading it is taken as temporary: `Waiting`;
/// - `Waiting` on `Constrained`, above `WIFI_ONLY_ABOVE` padded bytes off
///   Wi-Fi, or when the UTC day's budget (`REUPLOAD_BYTES_PER_DAY`, all
///   contacts) lacks its padded size;
/// - otherwise `Planned`: its padded size charged to the day, never
///   refunded; `Reuploading`, `reupload_at` and `progress_at` = `now`; its
///   reference expiring at `now + LIFETIME_SECS`; the holders that took
///   every chunk kept, their chunks and expiries cleared (the nodes take
///   each chunk again under the new expiry, a failing one is replaced by
///   the runner), the others dropped (`reset_holders`): a holder gone for
///   good is not dialed again.
///
/// `Malformed` for an attachment that is not one I send.
pub(super) fn plan_reupload(
    q: &impl Queries,
    attachment: i64,
    cause: ReuploadCause,
    net: NetKind,
    now: u64,
) -> Result<ReuploadPlan> {
    // Both causes go through the same guards and budget.
    let _ = cause;
    let mut row = mine(q, attachment)?;
    if row.state == AttachmentState::Reuploading {
        return Ok(ReuploadPlan::Running);
    }
    // The cheap check first: the guards, then the whole file read.
    match check_prepared(q, &row, false)? {
        Prepared::Unchanged => {}
        Prepared::Gone => return Ok(ReuploadPlan::NoFile),
        Prepared::Unreadable => return Ok(ReuploadPlan::Waiting),
    }
    let padded = attachment_of(&mut row.media)?.padded_size;
    if !reupload_allowed(padded, net)
        || reupload_budget_used(q, now)?.saturating_add(padded) > REUPLOAD_BYTES_PER_DAY
    {
        return Ok(ReuploadPlan::Waiting);
    }
    match check_prepared(q, &row, true)? {
        Prepared::Unchanged => {}
        Prepared::Gone => return Ok(ReuploadPlan::NoFile),
        Prepared::Unreadable => return Ok(ReuploadPlan::Waiting),
    }
    let a = attachment_of(&mut row.media)?;
    let chunks = a.chunks;
    a.expires_at = now.saturating_add(LIFETIME_SECS);
    store_ref(q, attachment, &row.media)?;
    let used = reupload_budget_used(q, now)?;
    q.put_meta(
        META_REUPLOAD_DAY,
        &(crate::mailbox::day_of(now), used.saturating_add(padded)),
    )?;
    if row.erased_at.is_some() {
        // A new cycle: the nodes dropped it, none of them holds it.
        q.conn()
            .execute(
                "DELETE FROM attachment_holders WHERE attachment = ?1",
                params![attachment],
            )
            .map_err(map_err)?;
        q.conn()
            .execute(
                "UPDATE attachment_expected SET confirmed_at = NULL WHERE attachment = ?1",
                params![attachment],
            )
            .map_err(map_err)?;
    }
    reset_holders(q, attachment, chunks)?;
    q.conn()
        .execute(
            "UPDATE attachments SET state = ?2, reupload_at = ?3, progress_at = ?3, \
             erased_at = NULL WHERE id = ?1",
            params![attachment, AttachmentState::Reuploading as i64, to_i64(now)],
        )
        .map_err(map_err)?;
    Ok(ReuploadPlan::Planned)
}

/// What the prepared file of my attachment allows (`check_prepared`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prepared {
    /// There (and, when verified, still the one imported).
    Unchanged,
    /// Gone, never kept, or no longer the one imported: nothing may be
    /// uploaded from it (the same key and nonces over another plaintext
    /// would reuse a nonce).
    Gone,
    /// Another I/O error: taken as temporary.
    Unreadable,
}

/// The prepared file of my attachment `row`: whether it is there, and with
/// `verify` whether it is still the one imported (`verify_plain` against
/// its `plain_hash`, a read of the whole file).
fn check_prepared(q: &impl Queries, row: &Row, verify: bool) -> Result<Prepared> {
    let Some(file) = row.file.as_deref().map(PathBuf::from) else {
        return Ok(Prepared::Gone);
    };
    match std::fs::metadata(&file) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Ok(Prepared::Gone),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Prepared::Gone),
        Err(_) => return Ok(Prepared::Unreadable),
    }
    if !verify {
        return Ok(Prepared::Unchanged);
    }
    let hash: Option<Vec<u8>> = q
        .conn()
        .query_row(
            "SELECT plain_hash FROM attachments WHERE id = ?1",
            params![row.id],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    let Some(hash) = hash.map(arr::<32>).transpose()? else {
        return Ok(Prepared::Gone);
    };
    let size = match &row.media.source {
        MediaSource::Attachment(a) => a.size,
        _ => return Err(CoreError::Store("not an attachment".into())),
    };
    match AttachmentFiles::verify_plain(&file, size, &hash) {
        Ok(()) => Ok(Prepared::Unchanged),
        Err(CoreError::File(FILE_MISSING | FILE_CHANGED)) => Ok(Prepared::Gone),
        Err(CoreError::File(_)) => Ok(Prepared::Unreadable),
        Err(e) => Err(e),
    }
}

/// Before my attachment `id` of `chunks` chunks uploads again: the holders
/// that took every chunk are kept, their chunks and expiries cleared (each
/// chunk is put again under the new expiry); the others are dropped, so
/// that a holder gone for good gives its place to a new node.
fn reset_holders(q: &impl Queries, id: i64, chunks: u16) -> Result<()> {
    for (node, done) in holder_rows(q, id)? {
        if !(0..chunks).all(|i| has_bit(&done, i)) {
            q.conn()
                .execute(
                    "DELETE FROM attachment_holders WHERE attachment = ?1 AND node = ?2",
                    params![id, node.id.as_slice()],
                )
                .map_err(map_err)?;
        }
    }
    q.conn()
        .execute(
            "UPDATE attachment_holders SET done = ?2, expires_at = NULL WHERE attachment = ?1",
            params![id, vec![0u8; bitmap_len(chunks)]],
        )
        .map_err(map_err)?;
    Ok(())
}

/// My attachment `id`, whose prepared file is gone or changed, leaves with
/// no holder: `Uploaded`, its holder rows and its reference's holders
/// gone, its file forgotten (nothing uploads from it again); the recipient
/// shows it "plus disponible".
fn leave_without_holders(q: &impl Queries, id: i64, mut media: MediaRef) -> Result<()> {
    attachment_of(&mut media)?.holders.clear();
    store_ref(q, id, &media)?;
    q.conn()
        .execute(
            "DELETE FROM attachment_holders WHERE attachment = ?1",
            params![id],
        )
        .map_err(map_err)?;
    q.conn()
        .execute(
            "UPDATE attachments SET state = ?2, file = NULL WHERE id = ?1",
            params![id, AttachmentState::Uploaded as i64],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Whether my attachment `row` may go out again as it is at `now`: not
/// erased from the nodes, and every expected device confirmed it (nothing
/// left to fetch: an erasure may be under way), or it is `Uploaded` with
/// every chunk on `MIN_HOLDERS` holders that keep it more than
/// `FRESH_FOR_SECS` longer.
fn fresh(q: &impl Queries, row: &Row, now: u64) -> Result<bool> {
    if row.erased_at.is_some() {
        return Ok(false);
    }
    let confirmed: bool = q
        .conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM attachment_expected WHERE attachment = ?1) \
             AND NOT EXISTS (SELECT 1 FROM attachment_expected \
                 WHERE attachment = ?1 AND confirmed_at IS NULL)",
            params![row.id],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    if confirmed {
        return Ok(true);
    }
    held_fresh(q, row, now)
}

/// Whether my attachment `row` is `Uploaded`, not erased from the nodes,
/// with every chunk on `MIN_HOLDERS` holders that keep it more than
/// `FRESH_FOR_SECS` after `now`.
fn held_fresh(q: &impl Queries, row: &Row, now: u64) -> Result<bool> {
    if row.state != AttachmentState::Uploaded || row.erased_at.is_some() {
        return Ok(false);
    }
    let chunks = chunks_of(row)?;
    let maps: Vec<Vec<u8>> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT done FROM attachment_holders \
                 WHERE attachment = ?1 AND expires_at > ?2",
            )
            .map_err(map_err)?;
        stmt.query_map(
            params![row.id, to_i64(now.saturating_add(FRESH_FOR_SECS))],
            |r| r.get(0),
        )
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?
    };
    Ok((0..chunks).all(|i| maps.iter().filter(|m| has_bit(m, i)).count() >= MIN_HOLDERS))
}

/// Whether my sent message `message_row` may be sealed again now
/// (`attachments_ready`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResendReady {
    /// No attachment, or each fresh (its reference rebuilt from its
    /// holders) or with no file left (its reference without holders).
    Ready,
    /// An attachment uploads again or waits to: not now. `planned` of them
    /// were planned by this call.
    Waiting { planned: u32 },
}

/// Gets the attachments of my sent message `message_row` ready for it to
/// be sealed again at `now` on `net` (spec partie B, "Renvoi des médias"),
/// in the caller's transaction. Each attachment not fresh (`fresh`) is
/// planned to upload again (`plan_reupload`, `ReuploadCause::Resend`); one
/// with no prepared file left loses the holders of its reference at once
/// (the recipient shows it "plus disponible"). Once none uploads again or
/// waits to, the fresh ones get their reference rebuilt from their holders
/// (`rebuild_ref`: new holders, new expiry) and the message is `Ready`.
pub(super) fn attachments_ready(
    q: &impl Queries,
    message_row: i64,
    net: NetKind,
    now: u64,
) -> Result<ResendReady> {
    let mut fresh_ids = Vec::new();
    let mut planned = 0u32;
    let mut waiting = false;
    for id in linked(q, message_row)? {
        let row = mine(q, id)?;
        if fresh(q, &row, now)? {
            fresh_ids.push(id);
            continue;
        }
        match plan_reupload(q, id, ReuploadCause::Resend, net, now)? {
            ReuploadPlan::Planned => {
                planned += 1;
                waiting = true;
            }
            ReuploadPlan::Running | ReuploadPlan::Waiting => waiting = true,
            ReuploadPlan::NoFile => {
                let mut media = row.media;
                attachment_of(&mut media)?.holders.clear();
                store_ref(q, id, &media)?;
            }
        }
    }
    if waiting {
        return Ok(ResendReady::Waiting { planned });
    }
    for id in fresh_ids {
        rebuild_ref(q, id)?;
    }
    Ok(ResendReady::Ready)
}

/// The holder rows of my attachment `id`, in the order they were added,
/// with their chunk bitmaps.
fn holder_rows(q: &impl Queries, id: i64) -> Result<Vec<(HolderNode, Vec<u8>)>> {
    let rows: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT node, addr, done FROM attachment_holders \
                 WHERE attachment = ?1 ORDER BY rowid",
            )
            .map_err(map_err)?;
        stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)?
    };
    rows.into_iter()
        .map(|(node, addr, done)| {
            let node = HolderNode {
                id: arr(node)?,
                addr: postcard::from_bytes(&addr)
                    .map_err(|_| CoreError::Store("address".into()))?,
            };
            Ok((node, done))
        })
        .collect()
}

/// The indices set in the bitmap `map` of `chunks` chunks.
fn indices(map: &[u8], chunks: u16) -> Vec<u16> {
    (0..chunks).filter(|i| has_bit(map, *i)).collect()
}

/// Plaintext bytes of a file of `size` bytes the chunks `done` cover.
fn bytes_of(size: u64, done: impl IntoIterator<Item = u16>) -> u64 {
    done.into_iter()
        .map(|i| {
            let start = u64::from(i).saturating_mul(CHUNK_BYTES);
            size.min(start.saturating_add(CHUNK_BYTES)) - size.min(start)
        })
        .sum()
}

/// The upload job of my attachment `id` (`Uploading`, `Reuploading`, or
/// `Uploaded` with a chunk on fewer than `HOLDERS` holders and not
/// expired), `None` when there is nothing to send, nothing to send from (no
/// prepared file), or an upload again on a network its guards rule out
/// (`reupload_allowed`).
fn upload_job(q: &impl Queries, id: i64, now: u64, net: NetKind) -> Result<Option<UploadJob>> {
    let Some(mut row) = load_row(q, id)? else {
        return Ok(None);
    };
    let again = row.state == AttachmentState::Reuploading || row.reupload_at.is_some();
    let a = attachment_of(&mut row.media)?;
    if again && !reupload_allowed(a.padded_size, net) {
        return Ok(None);
    }
    let holders = holder_rows(q, id)?;
    if row.state == AttachmentState::Uploaded {
        let short =
            (0..a.chunks).any(|i| holders.iter().filter(|(_, m)| has_bit(m, i)).count() < HOLDERS);
        if !short || a.expires_at <= now {
            return Ok(None);
        }
    }
    let Some(file) = row.file.map(PathBuf::from) else {
        return Ok(None);
    };
    if !file.is_file() {
        return Ok(None);
    }
    let Some(delete) = delete_key(q, id)? else {
        return Ok(None);
    };
    let delete_public = delete.public();
    let key = FileKey(a.key);
    Ok(Some(UploadJob {
        attachment: id,
        placement: placement(&key),
        key,
        file,
        size: a.size,
        padded: a.padded_size,
        delete_public,
        expires_at: a.expires_at,
        holders: holders
            .into_iter()
            .map(|(node, done)| HolderProgress {
                node,
                done: indices(&done, a.chunks),
            })
            .collect(),
        again: row.state == AttachmentState::Reuploading,
    }))
}

/// The download job of the received attachment `id`, when the download
/// table allows it on `net` or the user asked, it has a holder and is not
/// expired. Its local file is created here if it has none.
fn download_job(
    q: &impl Queries,
    files: &AttachmentFiles,
    id: i64,
    now: u64,
    net: NetKind,
) -> Result<Option<DownloadJob>> {
    let Some(mut row) = load_row(q, id)? else {
        return Ok(None);
    };
    let kind = row.kind()?;
    let a = attachment_of(&mut row.media)?;
    let wanted = row.requested
        || (!row.declined && download_policy(kind, a.size, net) == DownloadPolicy::Auto);
    if !wanted || a.holders.is_empty() || now >= a.expires_at {
        return Ok(None);
    }
    let file = match row.file {
        Some(file) => PathBuf::from(file),
        None => {
            let local = LocalId::of(row.direction, row.sender_fp.as_ref(), &row.wire_id);
            let path = files.create(&local)?;
            let text = path.to_str().ok_or(CoreError::File("path"))?;
            q.conn()
                .execute(
                    "UPDATE attachments SET file = ?2 WHERE id = ?1",
                    params![id, text],
                )
                .map_err(map_err)?;
            path
        }
    };
    Ok(Some(DownloadJob {
        attachment: id,
        key: FileKey(a.key),
        file,
        size: a.size,
        padded: a.padded_size,
        holders: a.holders.clone(),
        done: indices(&row.done, a.chunks),
        expires_at: a.expires_at,
    }))
}

/// The deletion key of my attachment `id`, if it has one. The copy of the
/// secret read from the store is wiped once the key is built (the key
/// wipes its own on drop); the stored secret stays in the encrypted store
/// until the attachment row goes.
fn delete_key(q: &impl Queries, id: i64) -> Result<Option<DeleteKey>> {
    let secret: Option<Zeroizing<Vec<u8>>> = q
        .conn()
        .query_row(
            "SELECT delete_key FROM attachments WHERE id = ?1",
            params![id],
            |r| Ok(r.get::<_, Option<Vec<u8>>>(0)?.map(Zeroizing::new)),
        )
        .map_err(map_err)?;
    let Some(secret) = secret else {
        return Ok(None);
    };
    let bytes: &[u8; 32] = secret
        .as_slice()
        .try_into()
        .map_err(|_| CoreError::Store("invalid field length".into()))?;
    Ok(Some(DeleteKey::from_bytes(*bytes)))
}

/// The erase job of my attachment `id`, signed at `now`: its holders that
/// have not taken the deletion yet, while their chunks may still be there
/// (before the expiry they returned, else the reference's); `None` when
/// none is left.
fn erase_job(q: &impl Queries, id: i64, now: u64) -> Result<Option<EraseJob>> {
    let mut row = mine(q, id)?;
    let fallback = attachment_of(&mut row.media)?.expires_at;
    let rows: Vec<(Vec<u8>, Vec<u8>, Option<i64>)> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT node, addr, expires_at FROM attachment_holders \
                 WHERE attachment = ?1 AND erased_at IS NULL ORDER BY rowid",
            )
            .map_err(map_err)?;
        stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)?
    };
    let mut holders = Vec::new();
    for (node, addr, expires_at) in rows {
        if expires_at.map_or(fallback, to_u64) <= now {
            continue;
        }
        holders.push(HolderNode {
            id: arr(node)?,
            addr: postcard::from_bytes(&addr).map_err(|_| CoreError::Store("address".into()))?,
        });
    }
    if holders.is_empty() {
        return Ok(None);
    }
    let key = delete_key(q, id)?.ok_or(CoreError::Store("missing deletion key".into()))?;
    Ok(Some(EraseJob {
        attachment: id,
        holders,
        delete_public: key.public(),
        at: now,
        sig: key.sign_delete(now),
    }))
}

/// Seals `AttachmentReceived { ids: [its wire id] }` for the sender of
/// the received attachment `row`, just downloaded (plan, "confirmations"):
/// to the contact's devices (`Target::Contact`), or to my other devices
/// (`Target::OwnDevices`) for the copy of a message I sent from another
/// one. Queued without a message row (`seal_rowless`): its ack only clears
/// it. Nothing for a sender no longer a contact or blocked (nothing goes
/// to a blocked contact): its nodes erase the chunks at expiry.
fn seal_confirmation(
    q: &impl Queries,
    device: &DeviceKeys,
    me: Fingerprint,
    row: &Row,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let Some(sender) = row.sender_fp else {
        return Ok(());
    };
    let target = if sender == me {
        Target::OwnDevices
    } else {
        if q.get_contact(sender)?.is_none() || q.block_state(sender)?.blocked {
            return Ok(());
        }
        Target::Contact(sender)
    };
    let body = ExtContent::AttachmentReceived {
        ids: vec![row.wire_id],
    }
    .to_body();
    sync::seal_rowless(q, device, &target, &body, now, rng)?;
    Ok(())
}

/// Applies an `AttachmentReceived` from `from`'s device `device` (a
/// contact's, or one of mine), received at `now`: on the device holding
/// the deletion key, each attachment of `ids` that expects this device
/// (`attachment_expected`, account and device) gets `confirmed_at = now`,
/// the first confirmation kept. Anything else (an unknown id, a device
/// not expected, such as one linked after the send, an attachment I did
/// not send from here) is ignored.
pub(super) fn record_confirmations(
    q: &impl Queries,
    from: Fingerprint,
    device: DeviceId,
    ids: &[[u8; 16]],
    now: u64,
) -> Result<()> {
    for id in ids {
        q.conn()
            .execute(
                "UPDATE attachment_expected SET confirmed_at = ?4 \
                 WHERE confirmed_at IS NULL AND account = ?2 AND device = ?3 \
                 AND attachment IN (SELECT id FROM attachments \
                     WHERE wire_id = ?1 AND direction = ?5 AND delete_key IS NOT NULL)",
                params![
                    id.as_slice(),
                    from.0.as_slice(),
                    device.0.as_slice(),
                    to_i64(now),
                    Direction::Out as i64
                ],
            )
            .map_err(map_err)?;
    }
    Ok(())
}

/// Records the `AttachmentAsk { id }` of the contact `from` at `now`, on
/// the device that sent attachment `id` (plan, Decisions): only from a
/// recipient of a message of mine linking it, and within the limits kept
/// per attachment and contact (`attachment_asks`): `MAX_ASKS` asks, one per
/// `ASK_INTERVAL_SECS`. An ask honoured is counted and owed an answer
/// (`answer_asks`); anything else is ignored.
pub(super) fn record_ask(
    q: &impl Queries,
    from: Fingerprint,
    id: &[u8; 16],
    now: u64,
) -> Result<()> {
    let attachment: Option<i64> = q
        .conn()
        .query_row(
            "SELECT a.id FROM attachments a WHERE a.direction = ?1 AND a.wire_id = ?2 \
             AND EXISTS (SELECT 1 FROM message_attachments ma \
                 JOIN messages m ON m.id = ma.message_row \
                 WHERE ma.attachment = a.id AND m.direction = ?1 AND m.contact_fp = ?3) \
             ORDER BY a.id LIMIT 1",
            params![Direction::Out as i64, id.as_slice(), from.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    let Some(attachment) = attachment else {
        return Ok(());
    };
    let before: Option<(i64, i64)> = q
        .conn()
        .query_row(
            "SELECT count, last_at FROM attachment_asks WHERE attachment = ?1 AND contact = ?2",
            params![attachment, from.0.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(map_err)?;
    if let Some((count, last_at)) = before
        && (count >= i64::from(MAX_ASKS) || to_u64(last_at).saturating_add(ASK_INTERVAL_SECS) > now)
    {
        return Ok(());
    }
    q.conn()
        .execute(
            "INSERT INTO attachment_asks(attachment, contact, count, last_at, owed) \
             VALUES (?1, ?2, 1, ?3, 1) \
             ON CONFLICT (attachment, contact) DO UPDATE \
             SET count = count + 1, last_at = ?3, owed = 1",
            params![attachment, from.0.as_slice(), to_i64(now)],
        )
        .map_err(map_err)?;
    Ok(())
}

/// The asks owed an answer (`record_ask`), oldest first:
/// `(attachment, contact, last_at)`.
fn owed_asks(q: &impl Queries) -> Result<Vec<(i64, Vec<u8>, u64)>> {
    let mut stmt = q
        .conn()
        .prepare(
            "SELECT attachment, contact, last_at FROM attachment_asks \
             WHERE owed = 1 ORDER BY last_at, attachment, contact",
        )
        .map_err(map_err)?;
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?)))
        .map_err(map_err)?
        .map(|r| r.map(|(id, contact, at)| (id, contact, to_u64(at))))
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)
}

/// Answers the ask of `contact` for my attachment `id`, honoured at
/// `asked_at` (`Core::answer_asks`), in the caller's transaction. Returns
/// whether it planned an upload again.
#[allow(clippy::too_many_arguments)]
fn answer_ask(
    q: &impl Queries,
    device: &DeviceKeys,
    id: i64,
    contact: &[u8],
    asked_at: u64,
    net: Option<NetKind>,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<bool> {
    let contact = Fingerprint(arr(contact.to_vec())?);
    let reachable = q.get_contact(contact)?.is_some() && !q.block_state(contact)?.blocked;
    if !reachable || asked_at.saturating_add(LIFETIME_SECS) <= now {
        settle_ask(q, id, contact)?;
        return Ok(false);
    }
    let row = match load_row(q, id)? {
        Some(row) if row.direction == Direction::Out => row,
        _ => {
            settle_ask(q, id, contact)?;
            return Ok(false);
        }
    };
    let held = if held_fresh(q, &row, now)? {
        true
    } else {
        let Some(net) = net else {
            return Ok(false);
        };
        match plan_reupload(q, id, ReuploadCause::Ask(contact), net, now)? {
            ReuploadPlan::Planned => return Ok(true),
            ReuploadPlan::Running | ReuploadPlan::Waiting => return Ok(false),
            ReuploadPlan::NoFile => false,
        }
    };
    let (holders, expires_at) = if held {
        rebuild_ref(q, id)?;
        let mut row = mine(q, id)?;
        let a = attachment_of(&mut row.media)?;
        (std::mem::take(&mut a.holders), a.expires_at)
    } else {
        (Vec::new(), 0)
    };
    let body = ExtContent::AttachmentRenewed {
        id: row.wire_id,
        holders,
        expires_at,
    }
    .to_body();
    let sealed = sync::seal_rowless(q, device, &Target::Contact(contact), &body, now, rng)?;
    // No device of the asker reachable now: still owed, tried again.
    if sealed.is_empty() {
        return Ok(false);
    }
    if held && row.reupload_at.is_some_and(|at| at >= asked_at) {
        log_stored(q, &[id], contact, true, now)?;
    }
    settle_ask(q, id, contact)?;
    Ok(false)
}

/// The ask of `contact` for attachment `id` is no longer owed an answer.
fn settle_ask(q: &impl Queries, id: i64, contact: Fingerprint) -> Result<()> {
    q.conn()
        .execute(
            "UPDATE attachment_asks SET owed = 0 WHERE attachment = ?1 AND contact = ?2",
            params![id, contact.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Applies the `AttachmentRenewed` of `from` to the attachment `id` it sent
/// me (`direction = In`, `sender_fp = from`; anything else is ignored): its
/// reference gets `holders` and `expires_at`, and it becomes `Announced`
/// to download again, `Unavailable` with no holder, or `Expired` (still
/// to ask again) when already past its expiry at `now`. A `Downloaded` one, or one of a kind this client does not
/// know, is left as it is.
pub(super) fn apply_renewal(
    q: &impl Queries,
    from: Fingerprint,
    id: &[u8; 16],
    holders: Vec<HolderNode>,
    expires_at: u64,
    now: u64,
) -> Result<()> {
    let row: Option<i64> = q
        .conn()
        .query_row(
            "SELECT id FROM attachments WHERE direction = ?1 AND sender_fp = ?2 AND wire_id = ?3",
            params![Direction::In as i64, from.0.as_slice(), id.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    let Some(mut row) = row.map(|row| load_row(q, row)).transpose()?.flatten() else {
        return Ok(());
    };
    if row.state == AttachmentState::Downloaded || known(&row.media).is_none() {
        return Ok(());
    }
    let state = if holders.is_empty() {
        AttachmentState::Unavailable
    } else if expires_at <= now {
        AttachmentState::Expired
    } else {
        AttachmentState::Announced
    };
    let a = attachment_of(&mut row.media)?;
    a.holders = holders;
    a.expires_at = expires_at;
    store_ref(q, row.id, &row.media)?;
    set_state(q, row.id, state)
}

/// Whether no message links the attachment `id` (its messages erased).
fn linked_to_none(q: &impl Queries, id: i64) -> Result<bool> {
    let linked: bool = q
        .conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM message_attachments WHERE attachment = ?1)",
            params![id],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    Ok(!linked)
}

/// The view of an album item of a kind or source this client does not
/// know (`attachments::record_received_attachments`): unavailable, its raw
/// kind and dimensions, nothing else.
fn unknown_view(row: &Row, index: u8) -> AttachmentView {
    AttachmentView {
        index,
        kind: MediaKind::from_u8(row.media.kind),
        raw_kind: row.media.kind,
        phase: AttachmentPhase::Unavailable,
        size: 0,
        done_bytes: 0,
        mime: String::new(),
        width: row.media.width,
        height: row.media.height,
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

/// The view of the attachment `row` at position `index`.
/// `me` tells my own copies (received from another device of mine) from a
/// contact's: only a contact's may be asked again.
fn view(
    q: &impl Queries,
    mut row: Row,
    index: u8,
    me: Fingerprint,
    now: u64,
    net: NetKind,
) -> Result<AttachmentView> {
    if known(&row.media).is_none() {
        return Ok(unknown_view(&row, index));
    }
    let kind = row.kind()?;
    let (width, height) = (row.media.width, row.media.height);
    let a = attachment_of(&mut row.media)?;
    let expired = now >= a.expires_at;
    let phase = match row.state {
        AttachmentState::Uploading | AttachmentState::Reuploading => AttachmentPhase::Uploading,
        AttachmentState::Uploaded => AttachmentPhase::Sent,
        AttachmentState::UploadFailed | AttachmentState::DownloadFailed => AttachmentPhase::Failed,
        AttachmentState::Announced | AttachmentState::Downloading if expired => {
            AttachmentPhase::Expired
        }
        AttachmentState::Announced => AttachmentPhase::ToDownload,
        AttachmentState::Downloading => AttachmentPhase::Downloading,
        AttachmentState::Downloaded => AttachmentPhase::Ready,
        AttachmentState::Expired => AttachmentPhase::Expired,
        AttachmentState::Unavailable => AttachmentPhase::Unavailable,
    };
    let (done_bytes, holders) = if row.direction == Direction::Out {
        let rows = holder_rows(q, row.id)?;
        let done = if row.state == AttachmentState::Uploaded {
            a.size
        } else {
            bytes_of(
                a.size,
                (0..a.chunks)
                    .filter(|i| rows.iter().filter(|(_, m)| has_bit(m, *i)).count() >= MIN_HOLDERS),
            )
        };
        (done, rows.len())
    } else {
        let done = if row.state == AttachmentState::Downloaded {
            a.size
        } else {
            bytes_of(a.size, indices(&row.done, a.chunks))
        };
        (done, a.holders.len())
    };
    let shows_file = row.direction == Direction::Out || phase == AttachmentPhase::Ready;
    let path = row
        .file
        .take()
        .filter(|_| shows_file)
        .map(PathBuf::from)
        .filter(|p| p.is_file());
    Ok(AttachmentView {
        index,
        kind: Some(kind),
        raw_kind: kind.as_u8(),
        phase,
        size: a.size,
        done_bytes,
        mime: a.mime.clone(),
        width,
        height,
        duration_ms: a.duration_ms,
        waveform: a.waveform,
        file_name: a.file_name.clone(),
        blurhash: a.blurhash.clone(),
        path,
        holders: u8::try_from(holders).unwrap_or(u8::MAX),
        expires_at: a.expires_at,
        erased_at: row.erased_at,
        original_bytes: row.original_bytes,
        stripped: row.stripped,
        // Nothing to download nor to ask for once unavailable.
        auto: phase != AttachmentPhase::Unavailable
            && !row.declined
            && download_policy(kind, a.size, net) == DownloadPolicy::Auto,
        asks_left: if row.direction == Direction::In
            && phase != AttachmentPhase::Unavailable
            && row.sender_fp != Some(me)
        {
            MAX_ASKS.saturating_sub(row.asks)
        } else {
            0
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_of_stops_at_the_file_end() {
        let size = 2 * CHUNK_BYTES + 10;
        assert_eq!(bytes_of(size, []), 0);
        assert_eq!(bytes_of(size, [0]), CHUNK_BYTES);
        assert_eq!(bytes_of(size, [2]), 10);
        assert_eq!(bytes_of(size, [0, 1, 2]), size);
        // A chunk of padding only adds nothing.
        assert_eq!(bytes_of(10, [1]), 0);
    }
}
