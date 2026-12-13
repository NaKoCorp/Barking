//! The share queue (spec partie G; plan, "the queue lives in the core"):
//! the share extension moves what is shared in, raw, and queues it here
//! (`queue_attachments`), each recipient's bubble showing at once
//! (`AttachmentPhase::Preparing`); the app prepares each source later
//! (photo stripped and encoded, video compressed, file as is) and
//! completes the batch (`complete_queued`), which continues exactly as
//! `send_attachments` would have, the message ids kept.
//!
//! Storage (schema v15):
//! - `share_batches`: one row per queue call (`id` never reused).
//! - Each queued item is an ordinary attachment row of mine, state
//!   `AttachmentState::Queued`, `batch` naming its batch, linked to the
//!   message of each recipient at its album place (`message_attachments`),
//!   like a shared upload. Its `ref` is a real reference (the column is
//!   `NOT NULL`): a fresh file key (which names the row's directory,
//!   `LocalId`), the source's size and chunk count, kind, MIME and file
//!   name, no holder. No deletion key nor hash (it is never uploaded);
//!   `file` is the source, `<attachments>/<hex local id>/source`,
//!   read-only.
//! - Linked, the source is kept by the sweep; `Queued`, it is never
//!   uploaded, given up, sealed nor resent (those take `Uploading`,
//!   `Uploaded` or `Reuploading` rows only, and a message whose rows are
//!   all `Uploaded`).
//! - Completing replaces the queued row of each prepared item by the row
//!   `send_attachments` would have inserted (new key and directory,
//!   `Uploading`, created at the completion), linked at the same place of
//!   every message. An item not prepared stays, withheld
//!   (`attachments::WITHHELD`: mine, `Unavailable`, no file): shown, never
//!   sent. When none is, the messages become `NotDelivered`.
//! - A batch with no message `Uploading` left (each cancelled, erased, or
//!   stranded: its contact removed or blocked) is dropped by the sweep,
//!   which `queued_batches` runs first (`drop_dead_batches`): its items are
//!   withheld, or go when no message links them any more, and their
//!   sources are removed.
//!
//! Nothing here logs: no path, name, MIME, contact or id leaves the core.

use core::fmt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rand_core::CryptoRng;
use rusqlite::params;

use super::attachments::{
    Album, AttachmentInput, Prepared, check_album, drop_row, import_prepared,
    insert_album_messages, insert_attachment, load_ref, prepare,
};
use super::{ContactSummary, Core, attachments, delivery};
use crate::attachment::crypto::{FileKey, chunk_count, padded_size, wire_id};
use crate::attachment::files::{AttachmentFiles, LocalId, regular_file};
use crate::attachment::{LIFETIME_SECS, MAX_ATTACHMENT_BYTES, clean_file_name};
use crate::content::MAX_MIME_LEN;
use crate::identity::Fingerprint;
use crate::media::{AttachmentRef, MediaKind, MediaRef, MediaSource};
use crate::store::{
    AttachmentState, Direction, MessageStatus, Queries, arr, map_err, to_i64, to_u64,
};
use crate::{CoreError, Result};

/// The MIME type of a source whose own is not one a reference may carry
/// (at most `MAX_MIME_LEN` printable ASCII bytes).
const FALLBACK_MIME: &str = "application/octet-stream";

/// A batch the app has not completed this long after it was queued is
/// dropped by the sweep, its raw sources removed (`drop_dead_batches`):
/// 7 days, the lifetime of an upload.
pub const STALE_BATCH_SECS: u64 = LIFETIME_SECS;

/// A shared item, staged by the extension: moved in raw by
/// `queue_attachments`, prepared by the app later.
pub struct QueuedInput {
    /// The staged copy; moved away when the queue call is accepted.
    pub path: PathBuf,
    /// An attachment kind other than `Voice`.
    pub kind: MediaKind,
    /// Its name (cleaned, `clean_file_name`).
    pub file_name: Option<String>,
    pub mime: String,
    /// Its pixel size as the extension read it (orientation applied), 0
    /// when unknown; shown by the `Preparing` bubble, so the prepared item
    /// (same ratio) moves nothing. Not kept for a `File`.
    pub width: u32,
    pub height: u32,
}

impl fmt::Debug for QueuedInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // No path, name nor MIME.
        f.debug_struct("QueuedInput")
            .field("kind", &self.kind)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// A batch waiting for the app to prepare it (`queued_batches`).
pub struct QueuedBatch {
    pub batch: i64,
    /// In album order.
    pub items: Vec<QueuedItem>,
}

/// One item of a queued batch. No `Debug`: it holds a path and a name.
pub struct QueuedItem {
    /// Its place in the album.
    pub index: u8,
    /// The source, `<attachments>/<hex local id>/source`, read-only: the
    /// app prepares from it, or hands it back as the prepared file (a file
    /// sent as is).
    pub path: PathBuf,
    pub kind: MediaKind,
    pub file_name: Option<String>,
    pub mime: String,
    /// The source's size.
    pub bytes: u64,
}

/// A contact the share sheet offers (`share_targets`).
pub struct ShareTarget {
    pub contact: ContactSummary,
    /// The newest message with the contact, either way; `None` if none.
    pub last_at: Option<u64>,
}

/// One item checked, before its source moves in.
struct Staged<'a> {
    input: &'a QueuedInput,
    id: LocalId,
    wire: [u8; 16],
    media: MediaRef,
}

impl Core {
    /// Queues `items` (1 to `MAX_ALBUM` staged sources) with `caption` for
    /// each contact of `to` (1 to `MAX_RECIPIENTS`, none blocked, no
    /// repeat), as `send_attachments` checks them: one message per
    /// recipient (`Uploading`, body = caption), its items `Preparing`.
    /// Each source moves (a rename) to `<attachments>/<hex local id>/source`
    /// and becomes read-only. One transaction, under the write lock from
    /// the start (`BEGIN IMMEDIATE`, see `sweep_attachment_files`), the
    /// sources moved inside it. Returns the message rows, in the order of
    /// `to`.
    ///
    /// Refused, writing nothing and leaving every source where it was:
    /// `Malformed` (recipients, items, a `Voice` or a kind that is no
    /// attachment), `TooLarge` (a source over `MAX_ATTACHMENT_BYTES`, a
    /// caption over `MAX_TEXT_LEN`), `UnknownContact`, `ContactBlocked`,
    /// `File` (a source that is no file or cannot be moved, no attachment
    /// directory). A MIME type a reference cannot carry becomes
    /// `application/octet-stream`.
    pub fn queue_attachments(
        &mut self,
        to: &[Fingerprint],
        items: Vec<QueuedInput>,
        caption: &str,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<i64>> {
        self.ensure_active()?;
        check_album(&self.store, &self.fingerprint(), to, items.len(), caption)?;
        let files = self
            .attachment_files
            .clone()
            .ok_or(CoreError::File("no attachment directory"))?;
        let inbox = self.share_inbox.clone();
        let staged = items
            .iter()
            .map(|input| stage(input, inbox.as_deref(), now, rng))
            .collect::<Result<Vec<_>>>()?;
        let mut moved: Vec<(LocalId, &Path)> = Vec::with_capacity(staged.len());
        let result = self.store.immediate_transaction(|tx| {
            tx.conn()
                .execute(
                    "INSERT INTO share_batches(created_at) VALUES (?1)",
                    params![to_i64(now)],
                )
                .map_err(map_err)?;
            let batch = tx.conn().last_insert_rowid();
            let mut ids = Vec::with_capacity(staged.len());
            // `stage` checked them before the lock: checked again (and
            // `import_source` once more after the move), a link swapped in
            // meanwhile is refused.
            for s in &staged {
                within_inbox(inbox.as_deref(), &s.input.path)?;
            }
            for s in &staged {
                let source = files.import_source(&s.id, &s.input.path)?;
                moved.push((s.id, &s.input.path));
                ids.push(insert_queued(tx, s, &source, batch, now)?);
            }
            let album = Album {
                caption,
                reference: None,
                ttl_secs: None,
            };
            insert_album_messages(tx, to, &ids, &album, now, rng)
        });
        match result {
            Ok(rows) => {
                self.note_changes(to.iter().copied().zip(rows.iter().copied()));
                Ok(rows)
            }
            Err(e) => {
                for (id, from) in moved.iter().rev() {
                    let _ = files.give_back_source(id, from);
                }
                Err(e)
            }
        }
    }

    /// The batches waiting to be prepared, oldest first, each with a
    /// message still `Uploading`. The sweep runs first
    /// (`sweep_attachment_files`, best effort): messages to a contact
    /// removed or blocked are stranded, and a batch with no message
    /// `Uploading` left is dropped, its sources removed.
    pub fn queued_batches(&mut self, now: u64) -> Result<Vec<QueuedBatch>> {
        self.ensure_active()?;
        let _ = self.sweep_attachment_files(now);
        let q = &self.store;
        live_batches(q)?
            .into_iter()
            .map(|batch| {
                let items = batch_rows(q, batch)?
                    .into_iter()
                    .map(|(index, id)| queued_item(q, index, id))
                    .collect::<Result<_>>()?;
                Ok(QueuedBatch { batch, items })
            })
            .collect()
    }

    /// Completes the queued batch `batch` with what the app prepared, one
    /// entry per item in album order: `Some` a prepared file (as
    /// `send_attachments` takes it; a file sent as is may be its source),
    /// `None` an item that could not be prepared. In one transaction, the
    /// message ids kept: each prepared item continues as `send_attachments`
    /// would have made it (moved in, hashed, `Uploading`, its 24 h give-up
    /// counted from `now`); each other one is withheld (`Unavailable`,
    /// never sent). With none prepared, nothing is sent: the messages
    /// become `NotDelivered`. Once committed, the sources are removed.
    /// Returns the messages still waiting for the batch (`Uploading`),
    /// oldest first.
    ///
    /// `NotFound` when the batch is gone (completed, or no message of it
    /// `Uploading`); `Malformed` when `items` does not have one entry per
    /// item; any refusal of `send_attachments` for a prepared file. Refused,
    /// nothing changes: the prepared files are left where they were, for
    /// the caller to remove.
    pub fn complete_queued(
        &mut self,
        batch: i64,
        items: Vec<Option<AttachmentInput>>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<i64>> {
        self.ensure_active()?;
        let files = self
            .attachment_files
            .clone()
            .ok_or(CoreError::File("no attachment directory"))?;
        let slots = self.store.transaction(|tx| batch_slots(tx, batch))?;
        if items.len() != slots.len() {
            return Err(CoreError::Malformed("number of items"));
        }
        let (places, prepared): (Vec<usize>, Vec<Prepared<'_>>) = items
            .iter()
            .enumerate()
            .filter_map(|(place, item)| item.as_ref().map(|input| (place, input)))
            .map(|(place, input)| prepare(input, now, rng).map(|p| (place, p)))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .unzip();
        // Hashed before the write lock is taken (whole and per chunk);
        // moved in under it, with their chunk hashes.
        let hashes = prepared
            .iter()
            .map(|p| AttachmentFiles::hashes(&p.input.path))
            .collect::<Result<Vec<_>>>()?;
        let mut imported = Vec::with_capacity(prepared.len());
        // Under the write lock from the start, the files moved in inside
        // it: a sweep (another process's too: the notification extension
        // sweeps after a receive) lists the directories under that lock,
        // so it never takes a file moved in, not committed yet, for one
        // left behind (`sweep_attachment_files`).
        let result = {
            let imported = &mut imported;
            self.store.immediate_transaction(|tx| {
                if batch_slots(tx, batch)? != slots {
                    return Err(CoreError::NotFound);
                }
                let live = live_messages(tx, batch)?;
                let mut kept = vec![false; slots.len()];
                for ((place, p), hash) in places.iter().zip(&prepared).zip(&hashes) {
                    let (local, path) = import_prepared(&files, p, &hash.chunks)?;
                    imported.push(local);
                    let id = insert_attachment(tx, p, &path, &hash.whole, now)?;
                    let old = slots[*place].0;
                    tx.conn()
                        .execute(
                            "UPDATE message_attachments SET attachment = ?2 WHERE attachment = ?1",
                            params![old, id],
                        )
                        .map_err(map_err)?;
                    drop_row(tx, old)?;
                    kept[*place] = true;
                }
                for ((old, _), _) in slots.iter().zip(&kept).filter(|(_, kept)| !**kept) {
                    withhold(tx, *old)?;
                }
                if prepared.is_empty() {
                    for (row, _) in &live {
                        tx.conn()
                            .execute(
                                "UPDATE messages SET status = ?2 WHERE id = ?1",
                                params![row, MessageStatus::NotDelivered as i64],
                            )
                            .map_err(map_err)?;
                    }
                }
                tx.conn()
                    .execute("DELETE FROM share_batches WHERE id = ?1", params![batch])
                    .map_err(map_err)?;
                Ok(live)
            })
        };
        match result {
            Ok(live) => {
                // A source that cannot be removed now goes with the next
                // sweep: nothing links it any more.
                for (_, id) in &slots {
                    let _ = files.remove(id);
                }
                let rows = if prepared.is_empty() {
                    Vec::new()
                } else {
                    live.iter().map(|(row, _)| *row).collect()
                };
                self.note_changes(live.into_iter().map(|(row, fp)| (fp, row)));
                Ok(rows)
            }
            Err(e) => {
                for (id, p) in imported.iter().zip(&prepared) {
                    let _ = files.give_back_file(id, &p.input.path);
                }
                Err(e)
            }
        }
    }

    /// The contacts a share may go to: not blocked, the one with the
    /// newest message (either way) first, those without any last (by
    /// alias among themselves, as `contacts`).
    pub fn share_targets(&self) -> Result<Vec<ShareTarget>> {
        let last = last_message_times(&self.store)?;
        let mut targets: Vec<ShareTarget> = self
            .contacts()?
            .into_iter()
            .filter(|c| !c.blocked)
            .map(|contact| ShareTarget {
                last_at: last.get(&contact.fingerprint).copied(),
                contact,
            })
            .collect();
        // Stable: equal times keep the alias order.
        targets.sort_by_key(|t| std::cmp::Reverse(t.last_at));
        Ok(targets)
    }
}

/// Checks `input` and draws the key naming its row: an attachment kind
/// other than `Voice` (`Malformed`), a regular file, not a symbolic link
/// (`File`), inside the share inbox when the core knows it
/// (`within_inbox`), of at most `MAX_ATTACHMENT_BYTES` (`TooLarge`); its
/// name cleaned, its MIME type one a reference may carry or
/// `FALLBACK_MIME`.
fn stage<'a>(
    input: &'a QueuedInput,
    inbox: Option<&Path>,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Staged<'a>> {
    if !input.kind.is_attachment() || input.kind == MediaKind::Voice {
        return Err(CoreError::Malformed("queued kind"));
    }
    let meta =
        std::fs::symlink_metadata(&input.path).map_err(|_| CoreError::File("missing file"))?;
    if !meta.file_type().is_file() {
        return Err(CoreError::File("not a file"));
    }
    within_inbox(inbox, &input.path)?;
    let size = meta.len();
    if size > MAX_ATTACHMENT_BYTES {
        return Err(CoreError::TooLarge);
    }
    let mime = if input.mime.len() <= MAX_MIME_LEN
        && input.mime.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        input.mime.clone()
    } else {
        FALLBACK_MIME.to_owned()
    };
    let key = FileKey::generate(rng);
    let wire = wire_id(&key);
    let padded = padded_size(size);
    let (width, height) = if input.kind == MediaKind::File {
        (0, 0)
    } else {
        fit_u16(input.width, input.height)
    };
    let media = MediaRef {
        kind: input.kind.as_u8(),
        source: MediaSource::Attachment(Box::new(AttachmentRef {
            key,
            chunks: chunk_count(padded),
            padded_size: padded,
            size,
            // Never uploaded: the prepared item gets its own reference.
            plain_hash: [0; 32],
            mime,
            duration_ms: None,
            waveform: None,
            file_name: input.file_name.as_deref().and_then(clean_file_name),
            blurhash: None,
            holders: Vec::new(),
            expires_at: now.saturating_add(LIFETIME_SECS),
        })),
        width,
        height,
    };
    Ok(Staged {
        input,
        id: LocalId::of(Direction::Out, None, &wire),
        wire,
        media,
    })
}

/// `Ok` when `source` is a regular file, not a symbolic link, and, when
/// the core knows the share inbox (`Core::set_share_inbox`), lies under it
/// once every link of the path is resolved; `File("not a file")` or
/// `File("outside the share inbox")` otherwise. The extension stages each
/// share there: a source anywhere else (a link or a path to the database,
/// the keys, another app file) is never moved in nor uploaded.
fn within_inbox(inbox: Option<&Path>, source: &Path) -> Result<()> {
    regular_file(source)?;
    let Some(inbox) = inbox else {
        return Ok(());
    };
    let outside = || CoreError::File("outside the share inbox");
    let inbox = std::fs::canonicalize(inbox).map_err(|_| outside())?;
    let source = std::fs::canonicalize(source).map_err(|_| outside())?;
    if source != inbox && source.starts_with(&inbox) {
        Ok(())
    } else {
        Err(outside())
    }
}

/// `width` × `height` as a reference carries it: as given when both fit
/// in a `u16`, else scaled down to fit, its ratio kept (a side never
/// rounds to 0 unless it was 0).
fn fit_u16(width: u32, height: u32) -> (u16, u16) {
    let max = u64::from(u16::MAX);
    let longest = u64::from(width.max(height)).max(max);
    // `longest` is `max` when both fit: each side as given.
    let scale = |side: u32| -> u16 {
        if side == 0 {
            return 0;
        }
        let scaled = u64::from(side) * max / longest;
        u16::try_from(scaled.max(1)).unwrap_or(u16::MAX)
    };
    (scale(width), scale(height))
}

/// Inserts the queued row of `s` (`Queued`, in `batch`), its source at
/// `source`; returns its id.
fn insert_queued(
    q: &impl Queries,
    s: &Staged<'_>,
    source: &Path,
    batch: i64,
    now: u64,
) -> Result<i64> {
    let media =
        postcard::to_allocvec(&s.media).map_err(|_| CoreError::Store("reference".into()))?;
    let source = source.to_str().ok_or(CoreError::File("path"))?;
    q.conn()
        .execute(
            "INSERT INTO attachments(wire_id, direction, sender_fp, ref, state, file, \
             created_at, batch) VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7)",
            params![
                s.wire.as_slice(),
                Direction::Out as i64,
                media,
                AttachmentState::Queued as i64,
                source,
                to_i64(now),
                batch,
            ],
        )
        .map_err(map_err)?;
    Ok(q.conn().last_insert_rowid())
}

/// Withholds the queued row `id`: `Unavailable`, no file, out of its
/// batch (`attachments::WITHHELD`). Its directory is left to the caller.
fn withhold(q: &impl Queries, id: i64) -> Result<()> {
    q.conn()
        .execute(
            "UPDATE attachments SET state = ?2, file = NULL, batch = NULL WHERE id = ?1",
            params![id, AttachmentState::Unavailable as i64],
        )
        .map_err(map_err)?;
    Ok(())
}

/// SQL: a message whose status is `status` links a row of the batch
/// `batch`.
fn live_sql(batch: &str, status: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM attachments a \
         JOIN message_attachments ma ON ma.attachment = a.id \
         JOIN messages m ON m.id = ma.message_row \
         WHERE a.batch = {batch} AND m.status = {status})"
    )
}

/// Whether a message `Uploading` links a row of `batch`.
fn is_live(q: &impl Queries, batch: i64) -> Result<bool> {
    q.conn()
        .query_row(
            &format!("SELECT {}", live_sql("?1", "?2")),
            params![batch, MessageStatus::Uploading as i64],
            |r| r.get(0),
        )
        .map_err(map_err)
}

/// Drops each batch with no message `Uploading` left, and each queued
/// `STALE_BATCH_SECS` or more before `now` (the app never completed it:
/// its raw sources, photos and videos with their location and capture
/// data, are not kept for ever; its messages `Uploading` become
/// `NotDelivered`, as when nothing could be prepared), in the sweep's
/// transaction (`sweep_attachment_files`): its rows are withheld, so that
/// the sweep removes their sources once committed (one no message links
/// goes with `drop_unlinked`). Returns the changes of the messages it
/// stopped.
pub(super) fn drop_dead_batches(q: &impl Queries, now: u64) -> Result<Vec<delivery::Change>> {
    let batches: Vec<(i64, i64)> = {
        let mut stmt = q
            .conn()
            .prepare("SELECT id, created_at FROM share_batches")
            .map_err(map_err)?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)?
    };
    let mut changes = Vec::new();
    for (batch, created_at) in batches {
        let stale = to_u64(created_at).saturating_add(STALE_BATCH_SECS) <= now;
        if !stale && is_live(q, batch)? {
            continue;
        }
        for (row, fp) in live_messages(q, batch)? {
            q.conn()
                .execute(
                    "UPDATE messages SET status = ?2 WHERE id = ?1",
                    params![row, MessageStatus::NotDelivered as i64],
                )
                .map_err(map_err)?;
            changes.push((fp, row));
        }
        q.conn()
            .execute(
                "UPDATE attachments SET state = ?2, file = NULL, batch = NULL WHERE batch = ?1",
                params![batch, AttachmentState::Unavailable as i64],
            )
            .map_err(map_err)?;
        q.conn()
            .execute("DELETE FROM share_batches WHERE id = ?1", params![batch])
            .map_err(map_err)?;
    }
    Ok(changes)
}

/// The batches with a message `Uploading`, oldest first.
fn live_batches(q: &impl Queries) -> Result<Vec<i64>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT b.id FROM share_batches b WHERE {} ORDER BY b.created_at, b.id",
            live_sql("b.id", "?1")
        ))
        .map_err(map_err)?;
    stmt.query_map(params![MessageStatus::Uploading as i64], |r| r.get(0))
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)
}

/// The queued rows of `batch` with their album place, in album order.
fn batch_rows(q: &impl Queries, batch: i64) -> Result<Vec<(i64, i64)>> {
    let mut stmt = q
        .conn()
        .prepare(
            "SELECT DISTINCT ma.idx, a.id FROM attachments a \
             JOIN message_attachments ma ON ma.attachment = a.id \
             WHERE a.batch = ?1 AND a.state = ?2 ORDER BY ma.idx",
        )
        .map_err(map_err)?;
    stmt.query_map(params![batch, AttachmentState::Queued as i64], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
    .map_err(map_err)?
    .collect::<rusqlite::Result<_>>()
    .map_err(map_err)
}

/// The queued rows of the live batch `batch` in album order, with their
/// directories; `NotFound` for a batch gone or with no message
/// `Uploading`.
fn batch_slots(q: &impl Queries, batch: i64) -> Result<Vec<(i64, LocalId)>> {
    if !is_live(q, batch)? {
        return Err(CoreError::NotFound);
    }
    let rows = batch_rows(q, batch)?;
    let mut slots = Vec::with_capacity(rows.len());
    for (_, id) in rows {
        let wire: Vec<u8> = q
            .conn()
            .query_row(
                "SELECT wire_id FROM attachments WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        slots.push((id, LocalId::of(Direction::Out, None, &arr(wire)?)));
    }
    Ok(slots)
}

/// The messages `Uploading` linking a row of `batch`, oldest first, with
/// their contact.
fn live_messages(q: &impl Queries, batch: i64) -> Result<Vec<(i64, Fingerprint)>> {
    let rows: Vec<(i64, Vec<u8>)> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT DISTINCT m.id, m.contact_fp FROM attachments a \
                 JOIN message_attachments ma ON ma.attachment = a.id \
                 JOIN messages m ON m.id = ma.message_row \
                 WHERE a.batch = ?1 AND m.status = ?2 ORDER BY m.id",
            )
            .map_err(map_err)?;
        stmt.query_map(params![batch, MessageStatus::Uploading as i64], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?
    };
    rows.into_iter()
        .map(|(row, fp)| Ok((row, Fingerprint(arr(fp)?))))
        .collect()
}

/// The queued row `id`, at album place `index`, as `queued_batches` gives
/// it.
fn queued_item(q: &impl Queries, index: i64, id: i64) -> Result<QueuedItem> {
    let (mut media, _) = load_ref(q, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
    let file: Option<String> = q
        .conn()
        .query_row(
            "SELECT file FROM attachments WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    let kind = MediaKind::from_u8(media.kind).ok_or(CoreError::Store("attachment kind".into()))?;
    let a = attachments::attachment_of(&mut media)?;
    Ok(QueuedItem {
        index: u8::try_from(index).map_err(|_| CoreError::Store("album place".into()))?,
        path: PathBuf::from(file.ok_or(CoreError::Store("missing source".into()))?),
        kind,
        file_name: a.file_name.take(),
        mime: std::mem::take(&mut a.mime),
        bytes: a.size,
    })
}

/// The time of the newest message with each contact, either way.
fn last_message_times(q: &impl Queries) -> Result<HashMap<Fingerprint, u64>> {
    let mut stmt = q
        .conn()
        .prepare("SELECT contact_fp, max(at) FROM messages GROUP BY contact_fp")
        .map_err(map_err)?;
    let rows: Vec<(Vec<u8>, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?;
    rows.into_iter()
        .map(|(fp, at)| Ok((Fingerprint(arr(fp)?), to_u64(at))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_debug_hides_path_name_and_mime() {
        let input = QueuedInput {
            path: "/secret/dir/holiday.heic".into(),
            kind: MediaKind::File,
            mime: "application/x-tax".into(),
            file_name: Some("tax-return.pdf".into()),
            width: 0,
            height: 0,
        };
        let shown = format!("{input:?}");
        for hidden in ["secret", "tax", "holiday"] {
            assert!(!shown.contains(hidden), "{shown}");
        }
    }
}
