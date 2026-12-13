//! Sending attachments (spec partie B, "Envoi"): the prepared files are
//! moved into the attachment directory under a fresh key each, the message
//! rows wait (`MessageStatus::Uploading`) while the chunks go to the
//! nodes, and a message is sealed once every chunk of each of its
//! attachments sits on `MIN_HOLDERS` nodes (`seal_ready_attachments`).
//!
//! One upload is shared by every recipient of a send (plan, "shared
//! upload"): one attachment row per file, one message row per recipient,
//! each linked to the attachments (`message_attachments`).

use core::fmt;
use std::collections::HashSet;
use std::path::PathBuf;

use rand_core::CryptoRng;
use rusqlite::{OptionalExtension, params};
use zeroize::{Zeroize, Zeroizing};

use super::exclusion;
use super::log_limit::log_per_contact;
use super::send::{SealTime, Target, new_message_id, quote_ref, seal_for, stored_bodies};
use super::{Core, delivery, ephemeral, route, share_queue, sync};
use crate::attachment::crypto::{DeleteKey, FileKey, chunk_count, padded_size, wire_id};
use crate::attachment::files::{AttachmentFiles, LocalId};
use crate::attachment::{
    EXPIRY_SKEW_SECS, HOLDERS, LIFETIME_SECS, MAX_ALBUM, MAX_ATTACHMENT_BYTES, MAX_RECIPIENTS,
    MIN_HOLDERS, clean_file_name,
};
use crate::content::{self, MessageRef, SeenEntry};
use crate::envelope::MAX_TEXT_LEN;
use crate::identity::Fingerprint;
use crate::media::{AttachmentRef, HolderNode, MediaKind, MediaRef, MediaSource};
use crate::store::{
    AttachmentState, Direction, MessageInsert, MessageStatus, Queries, map_err, to_i64, to_u64,
};
use crate::transparency::{SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

/// A prepared file to send (the app compressed it and removed its
/// metadata): moved into the attachment directory by `send_attachments`.
pub struct AttachmentInput {
    /// The prepared file; moved away when the send is accepted.
    pub path: PathBuf,
    /// An attachment kind (`MediaKind::is_attachment`).
    pub kind: MediaKind,
    pub mime: String,
    pub width: u16,
    pub height: u16,
    pub duration_ms: Option<u32>,
    pub waveform: Option<[u8; 32]>,
    /// Name of a file (`MediaKind::File` only).
    pub file_name: Option<String>,
    pub blurhash: Option<String>,
    /// Size before compression, for the log.
    pub original_bytes: u64,
    /// Metadata removed (`attachment::STRIPPED_*` bits), for the log.
    pub stripped: u8,
}

impl fmt::Debug for AttachmentInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // No path, no file name.
        f.debug_struct("AttachmentInput")
            .field("kind", &self.kind)
            .field("mime", &self.mime)
            .field("original_bytes", &self.original_bytes)
            .finish_non_exhaustive()
    }
}

/// One item of a send, checked, before its file is imported.
pub(super) struct Prepared<'a> {
    pub(super) input: &'a AttachmentInput,
    key: FileKey,
    delete: DeleteKey,
    media: MediaRef,
}

impl Core {
    /// Sends `items` (1 to `MAX_ALBUM` prepared files) with `caption` to
    /// each contact of `to` (1 to `MAX_RECIPIENTS`, none blocked, no
    /// repeat), answering `reply_to` (a row of the conversation, one
    /// recipient only) or not, ephemeral for `ttl_secs` or not.
    ///
    /// Each item gets one attachment row (`Uploading`, a fresh file key and
    /// deletion key, no holder, `expires_at = now + LIFETIME_SECS`), its
    /// file moved into the attachment directory and hashed
    /// (`attachments.plain_hash`); each recipient one message row
    /// (`Uploading`, body = caption) linked to every attachment, in order.
    /// Nothing is sealed: `seal_ready_attachments` does it once uploaded.
    /// Returns the message rows, in the order of `to`.
    ///
    /// Refused, writing nothing and leaving the files where they are:
    /// `Malformed` (recipients, items, a reply to several, a reference
    /// Task 5 refuses), `TooLarge` (a file over `MAX_ATTACHMENT_BYTES`, a
    /// caption over `MAX_TEXT_LEN`), `InvalidTtl`, `UnknownContact`,
    /// `ContactBlocked`, `MessageNotFound` (`reply_to`), `File` (a source
    /// that is no file, no attachment directory). A failure once a file
    /// was moved in removes every file moved in.
    #[allow(clippy::too_many_arguments)]
    pub fn send_attachments(
        &mut self,
        to: &[Fingerprint],
        items: Vec<AttachmentInput>,
        caption: &str,
        reply_to: Option<i64>,
        ttl_secs: Option<u32>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<i64>> {
        self.ensure_active()?;
        if reply_to.is_some() && to.len() != 1 {
            return Err(CoreError::Malformed("reply to several recipients"));
        }
        if !content::ttl_in_bounds(ttl_secs) {
            return Err(CoreError::InvalidTtl);
        }
        check_album(&self.store, &self.fingerprint(), to, items.len(), caption)?;
        let reference = reply_to
            .map(|id| quote_ref(&self.store, &to[0], id, now))
            .transpose()?;
        let files = self
            .attachment_files
            .clone()
            .ok_or(CoreError::File("no attachment directory"))?;
        let prepared = items
            .iter()
            .map(|input| prepare(input, now, rng))
            .collect::<Result<Vec<_>>>()?;
        let mut imported = Vec::with_capacity(prepared.len());
        let result = import_all(&files, &prepared, &mut imported).and_then(|paths| {
            self.store.transaction(|tx| {
                let ids = prepared
                    .iter()
                    .zip(&paths)
                    .map(|(p, (path, hash))| insert_attachment(tx, p, path, hash, now))
                    .collect::<Result<Vec<_>>>()?;
                let album = Album {
                    caption,
                    reference,
                    ttl_secs,
                };
                insert_album_messages(tx, to, &ids, &album, now, rng)
            })
        });
        match result {
            Ok(rows) => {
                self.note_changes(to.iter().copied().zip(rows.iter().copied()));
                Ok(rows)
            }
            Err(e) => {
                for id in &imported {
                    let _ = files.remove(id);
                }
                Err(e)
            }
        }
    }

    /// Records that the node `node` accepted chunk `index` of my
    /// attachment `attachment` and keeps it until `expires_at`: its holder
    /// row is added if new (a fourth holder is `Malformed`), the chunk
    /// marked, the holder's expiry lowered to `expires_at` (one that took
    /// the deletion holds chunks again), `progress_at`
    /// set to `now`. An `Uploading` or `Reuploading` attachment becomes
    /// `Uploaded` once every chunk has `MIN_HOLDERS` holders. `Malformed`
    /// for an attachment that is not one I send, or a chunk past its last.
    pub fn record_chunk_stored(
        &mut self,
        attachment: i64,
        node: HolderNode,
        index: u16,
        expires_at: u64,
        now: u64,
    ) -> Result<()> {
        self.ensure_active()?;
        self.store
            .transaction(|tx| record_chunk(tx, attachment, &node, index, expires_at, now))
    }

    /// Seals each of my `Uploading` messages whose attachments are all
    /// `Uploaded`, oldest first: each reference names every holder row,
    /// complete or not, with the smallest expiry
    /// (`attachments.ref` rewritten), the message goes as `Attachments` to
    /// its contact's devices and as `SyncAttachments` to my other devices,
    /// its state follows from its deliveries, and an ephemeral one is seen
    /// from then on (`SyncSeen` to my other devices). The devices sealed
    /// for (the contact's and mine) are recorded as expected to confirm
    /// each attachment, and `AttachmentStored` is logged once per message.
    /// A message whose contact is gone or blocked, or for whom no device
    /// could be sealed, waits. One transaction; the packets wait in the
    /// send queue. Then, once committed, the asks owed whose attachment is
    /// uploaded again get their answer (`Core::answer_asks`, planning
    /// nothing). Returns the messages sealed.
    pub fn seal_ready_attachments(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<u32> {
        self.ensure_active()?;
        let me = self.fingerprint();
        let Core { store, device, .. } = self;
        let changes = store.transaction(|tx| {
            let mut changes = Vec::new();
            for row in ready_messages(tx)? {
                if let Some(change) = seal_ready(tx, device, me, row, now, rng)? {
                    changes.push(change);
                }
            }
            Ok(changes)
        })?;
        // After the commit: an ask that fails never holds a message back.
        self.answer_asks(None, now, rng);
        let sealed = u32::try_from(changes.len()).unwrap_or(u32::MAX);
        self.note_changes(changes);
        Ok(sealed)
    }

    /// The local lifecycle (spec partie B, "Cycle de vie"): what goes with
    /// the messages erased (`ephemeral::erase_row` unlinks them,
    /// `unlink_message`). Run after each path that erases messages commits
    /// (deletion here or from my other devices, ephemeral expiry, a
    /// cancelled upload) and at each `next_transfers`. In one transaction:
    ///
    /// - a received attachment no message links any more: its row goes
    ///   (a download still running records nothing more);
    /// - one of mine no message links: its local file goes at once
    ///   (`file` cleared: nothing uploads from it again), its row stays
    ///   for its deletion bookkeeping (deletion key, expected devices:
    ///   the nodes are erased once every expected device confirmed) until
    ///   the nodes are erased (`erased_at`) or it is past its expiry;
    /// - my messages still `Uploading` to a contact removed or blocked
    ///   meanwhile (never sealed, nothing goes to them) become
    ///   `NotDelivered`, so that they wait for nothing; their attachments
    ///   no longer upload for them;
    /// - a queued share batch with no message `Uploading` left is dropped
    ///   (`share_queue::drop_dead_batches`): its sources go.
    ///
    /// Then, once committed, every directory under the attachment
    /// directory that no attachment linked to a message owns is removed:
    /// those above, and any left behind by an interrupted run. An
    /// attachment linked by several messages (a shared upload, the same
    /// reference twice) keeps its file while one of them is stored. The
    /// directories are listed under the write lock (`BEGIN IMMEDIATE`):
    /// the share extension moves its sources in under that lock too
    /// (`queue_attachments`), so a source not committed yet is never
    /// taken for one left behind.
    /// Returns the directories removed. Nothing on a core opened for
    /// reading.
    pub fn sweep_attachment_files(&mut self, now: u64) -> Result<u32> {
        if self.store.is_read_only() {
            return Ok(0);
        }
        let files = self.attachment_files.clone();
        let (stale, changes, due) = self.store.immediate_transaction(|tx| {
            let mut changes = strand_uploading(tx)?;
            changes.extend(share_queue::drop_dead_batches(tx, now)?);
            drop_unlinked(tx, now)?;
            let kept = linked_local_ids(tx)?;
            let stale = files.as_ref().map(|files| {
                files
                    .stored()
                    .map(|ids| ids.into_iter().filter(|id| !kept.contains(id)).collect())
            });
            Ok((stale, changes, tx.get_meta::<u64>(META_SWEEP_DUE)?))
        })?;
        self.note_changes(changes);
        let (Some(files), Some(stale)) = (&self.attachment_files, stale) else {
            return Ok(0);
        };
        let stale: Vec<LocalId> = stale?;
        let mut removed = 0u32;
        let mut left = false;
        for id in stale {
            // A directory that cannot be removed now is tried again by the
            // next sweep.
            if files.remove(&id).is_ok() {
                removed += 1;
            } else {
                left = true;
            }
        }
        // Every file the deletions committed before it left is gone: no
        // longer due, unless a deletion committed since (a newer mark).
        if let Some(due) = due
            && !left
        {
            self.store.transaction(|tx| {
                if tx.get_meta::<u64>(META_SWEEP_DUE)? == Some(due) {
                    tx.delete_meta(META_SWEEP_DUE)?;
                }
                Ok(())
            })?;
        }
        Ok(removed)
    }

    /// Runs `sweep_attachment_files` when a message deletion committed
    /// since the last complete sweep (`unlink_message` marks it, in the
    /// deletion's transaction): the sweep each deleting path runs once
    /// committed may never have run (a crash, a kill) or failed, leaving
    /// the plaintext of a deleted message's attachment on disk. The app
    /// calls it as it opens the core; cheap when nothing is due. Nothing
    /// without an attachment directory (an extension that keeps no file),
    /// nor on a core opened for reading. Returns the directories removed.
    pub fn sweep_if_due(&mut self, now: u64) -> Result<u32> {
        if self.attachment_files.is_none() || self.store.is_read_only() {
            return Ok(0);
        }
        if self.store.get_meta::<u64>(META_SWEEP_DUE)?.is_none() {
            return Ok(0);
        }
        self.sweep_attachment_files(now)
    }
}

/// Meta key marking a sweep due (`Core::sweep_if_due`): a counter raised by
/// each message deletion (`unlink_message`), cleared by a sweep that removed
/// everything it found, if no deletion raised it meanwhile.
const META_SWEEP_DUE: &str = "attachment_sweep_due";

/// Checks an album send (`send_attachments`, `share_queue`): 1 to
/// `MAX_RECIPIENTS` contacts (`Malformed`), no repeat (`Malformed`), each
/// known (`UnknownContact`) and not blocked (`ContactBlocked`); 1 to
/// `MAX_ALBUM` items (`Malformed`); a caption of at most `MAX_TEXT_LEN`
/// bytes (`TooLarge`).
pub(super) fn check_album(
    q: &impl Queries,
    me: &Fingerprint,
    to: &[Fingerprint],
    items: usize,
    caption: &str,
) -> Result<()> {
    if !(1..=MAX_RECIPIENTS).contains(&to.len()) {
        return Err(CoreError::Malformed("number of recipients"));
    }
    if to.iter().enumerate().any(|(i, fp)| to[..i].contains(fp)) {
        return Err(CoreError::Malformed("repeated recipient"));
    }
    if !(1..=MAX_ALBUM).contains(&items) {
        return Err(CoreError::Malformed("number of attachments"));
    }
    if caption.len() > MAX_TEXT_LEN {
        return Err(CoreError::TooLarge);
    }
    for fp in to {
        q.get_contact(*fp)?.ok_or(CoreError::UnknownContact)?;
        exclusion::may_send(q, me, fp)?;
    }
    Ok(())
}

/// What every message of an album send carries (`insert_album_messages`).
pub(super) struct Album<'a> {
    pub caption: &'a str,
    pub reference: Option<MessageRef>,
    pub ttl_secs: Option<u32>,
}

/// Inserts one message row per contact of `to` (`Uploading`, body = the
/// caption), each linked to every attachment of `ids` in album order
/// (`send_attachments`, `share_queue`). Returns the rows, in the order of
/// `to`.
pub(super) fn insert_album_messages(
    q: &impl Queries,
    to: &[Fingerprint],
    ids: &[i64],
    album: &Album<'_>,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<i64>> {
    let mut rows = Vec::with_capacity(to.len());
    for fp in to {
        let message_id = new_message_id(rng);
        let inserted = q.insert_message_row(&MessageInsert {
            contact_fp: *fp,
            direction: Direction::Out,
            body: album.caption.to_owned(),
            status: MessageStatus::Uploading,
            at: now,
            message_id,
            wire_id: None,
            reply_to: album.reference.map(|r| r.resolve(true, fp)),
            reply_ref: album.reference,
            placeholder: false,
            ttl_secs: album.ttl_secs,
            // Seen, hence counting down, once sealed.
            seen_at: None,
            expire_at: None,
            media: None,
        })?;
        // Identifier drawn on 128 bits: a collision is a local failure.
        if !inserted {
            return Err(CoreError::Store("duplicate message identifier".into()));
        }
        let row = message_row(q, message_id)?;
        for (idx, attachment) in ids.iter().enumerate() {
            q.conn()
                .execute(
                    "INSERT INTO message_attachments(message_row, idx, attachment) \
                     VALUES (?1, ?2, ?3)",
                    params![row, i64::try_from(idx).unwrap_or(i64::MAX), attachment],
                )
                .map_err(map_err)?;
        }
        rows.push(row);
    }
    Ok(rows)
}

/// Unlinks the attachments of the message row `message_row`, as it is
/// erased (`ephemeral::erase_row`, in its transaction: every path that
/// deletes a message row). The attachments themselves, and their files, go
/// in the next sweep (`Core::sweep_attachment_files`) unless another
/// message still links them. When it linked any, a sweep is marked due in
/// the same transaction (`Core::sweep_if_due`): committed with the
/// deletion, so that a crash before its sweep never leaves the plaintext
/// behind for good.
pub(super) fn unlink_message(q: &impl Queries, message_row: i64) -> Result<()> {
    let unlinked = q
        .conn()
        .execute(
            "DELETE FROM message_attachments WHERE message_row = ?1",
            params![message_row],
        )
        .map_err(map_err)?;
    if unlinked > 0 {
        let mark = q.get_meta::<u64>(META_SWEEP_DUE)?.unwrap_or(0);
        q.put_meta(META_SWEEP_DUE, &mark.wrapping_add(1))?;
    }
    Ok(())
}

/// Deletes the attachment row `id`, with its holders, expected devices and
/// asks. Its files are left to the caller.
pub(super) fn drop_row(q: &impl Queries, id: i64) -> Result<()> {
    for table in [
        "attachment_holders",
        "attachment_expected",
        "attachment_asks",
    ] {
        q.conn()
            .execute(
                &format!("DELETE FROM {table} WHERE attachment = ?1"),
                params![id],
            )
            .map_err(map_err)?;
    }
    q.conn()
        .execute("DELETE FROM attachments WHERE id = ?1", params![id])
        .map_err(map_err)?;
    Ok(())
}

/// My messages `Uploading` to a contact no longer known or blocked
/// (`sweep_attachment_files`, `queued_batches`) become `NotDelivered`;
/// returns their changes.
pub(super) fn strand_uploading(q: &impl Queries) -> Result<Vec<delivery::Change>> {
    let rows: Vec<(i64, Vec<u8>)> = {
        let mut stmt = q
            .conn()
            .prepare("SELECT id, contact_fp FROM messages WHERE direction = ?1 AND status = ?2")
            .map_err(map_err)?;
        stmt.query_map(
            params![Direction::Out as i64, MessageStatus::Uploading as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?
    };
    let mut changes = Vec::new();
    for (row, contact) in rows {
        let contact = Fingerprint(crate::store::arr(contact)?);
        if q.get_contact(contact)?.is_some() && !q.block_state(contact)?.blocked {
            continue;
        }
        q.conn()
            .execute(
                "UPDATE messages SET status = ?2 WHERE id = ?1",
                params![row, MessageStatus::NotDelivered as i64],
            )
            .map_err(map_err)?;
        changes.push((contact, row));
    }
    Ok(changes)
}

/// The attachment rows no message links (`sweep_attachment_files`): a
/// received one goes; one of mine has its file cleared, and goes once its
/// nodes are erased or it is past its expiry at `now`, at once when it
/// was never uploaded (no deletion key: queued, `share_queue`).
fn drop_unlinked(q: &impl Queries, now: u64) -> Result<()> {
    let rows: Vec<(i64, i64, Option<i64>, bool)> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT id, direction, erased_at, delete_key IS NULL FROM attachments a \
                 WHERE NOT EXISTS \
                 (SELECT 1 FROM message_attachments ma WHERE ma.attachment = a.id)",
            )
            .map_err(map_err)?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)?
    };
    for (id, direction, erased_at, never_uploaded) in rows {
        let done = direction != Direction::Out as i64 || erased_at.is_some() || never_uploaded || {
            let (mut media, _) =
                load_ref(q, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
            attachment_of(&mut media)?.expires_at < now
        };
        if done {
            drop_row(q, id)?;
        } else {
            q.conn()
                .execute(
                    "UPDATE attachments SET file = NULL WHERE id = ?1 AND file IS NOT NULL",
                    params![id],
                )
                .map_err(map_err)?;
        }
    }
    Ok(())
}

/// The local ids of the attachments a stored message links: the
/// directories a sweep keeps. Not those of mine withheld (`WITHHELD`):
/// they have no file.
fn linked_local_ids(q: &impl Queries) -> Result<HashSet<LocalId>> {
    let rows: Vec<(i64, Option<Vec<u8>>, Vec<u8>)> = {
        let mut stmt = q
            .conn()
            .prepare(&format!(
                "SELECT direction, sender_fp, wire_id FROM attachments a WHERE EXISTS \
                 (SELECT 1 FROM message_attachments ma WHERE ma.attachment = a.id) \
                 AND NOT {WITHHELD}"
            ))
            .map_err(map_err)?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)?
    };
    rows.into_iter()
        .map(|(direction, sender_fp, wire_id)| {
            let direction = if direction == Direction::Out as i64 {
                Direction::Out
            } else {
                Direction::In
            };
            let sender = sender_fp
                .map(crate::store::arr)
                .transpose()?
                .map(Fingerprint);
            Ok(LocalId::of(
                direction,
                sender.as_ref(),
                &crate::store::arr(wire_id)?,
            ))
        })
        .collect()
}

/// Records the attachments of the received message row `message_row` from
/// `sender` (a contact, or my own fingerprint for a copy of a message I
/// sent from another device): one `In` attachment row per item, in album
/// order, `Announced`, or `Unavailable` when it has no holder or is
/// expired at `now`. Nothing is downloaded nor any file created here (the
/// download creates it).
///
/// An item of a kind or a source this client does not know is kept,
/// `Unavailable` (never downloaded, confirmed nor erased), as received: its
/// bubble says "unavailable" with its raw kind. Its wire id is a stand-in
/// ([`stand_in_id`]).
///
/// Rows are per `(sender, wire id)`: the same reference from another
/// sender gets its own row (and directory, `LocalId`); from the same
/// sender again (a shared upload copied to me once per recipient) it links
/// the row already there. The caller records the message once only (the
/// message dedup), so a repeat of the same message adds nothing.
pub(super) fn record_received_attachments(
    q: &impl Queries,
    message_row: i64,
    sender: Fingerprint,
    items: &[MediaRef],
    now: u64,
) -> Result<()> {
    for (idx, media) in items.iter().enumerate() {
        let mut media = media.clone();
        let (wire, state) = match known_mut(&mut media) {
            Some(a) => {
                // No node keeps a chunk longer than `LIFETIME_SECS`: an
                // expiry past it (and the skew) is the sender's mistake or
                // lie, never a reason to show it downloadable for longer.
                a.expires_at = clamp_expiry(a.expires_at, now);
                let state = if a.holders.is_empty() || a.expires_at <= now {
                    AttachmentState::Unavailable
                } else {
                    AttachmentState::Announced
                };
                (wire_id(&a.key), state)
            }
            None => (
                stand_in_id(q, message_row, idx)?,
                AttachmentState::Unavailable,
            ),
        };
        link_received(q, message_row, idx, sender, &wire, &media, state, now)?;
    }
    Ok(())
}

/// `expires_at`, an expiry another device gave at `now`, at most
/// `LIFETIME_SECS` plus `EXPIRY_SKEW_SECS` after `now`.
pub(super) fn clamp_expiry(expires_at: u64, now: u64) -> u64 {
    expires_at.min(now.saturating_add(LIFETIME_SECS + EXPIRY_SKEW_SECS))
}

/// `known`, mutable.
fn known_mut(media: &mut MediaRef) -> Option<&mut AttachmentRef> {
    let kind = media.kind;
    match &mut media.source {
        MediaSource::Attachment(a)
            if MediaKind::from_u8(kind).is_some_and(MediaKind::is_attachment) =>
        {
            Some(a)
        }
        _ => None,
    }
}

/// The attachment of `media` when this client knows its kind (an
/// attachment kind) and its source.
pub(super) fn known(media: &MediaRef) -> Option<&AttachmentRef> {
    match &media.source {
        MediaSource::Attachment(a)
            if MediaKind::from_u8(media.kind).is_some_and(MediaKind::is_attachment) =>
        {
            Some(a)
        }
        _ => None,
    }
}

/// `media` as a history archive carries it: an attachment source has its
/// key zeroed and no holder; any other source is kept as is.
pub(super) fn stripped(media: &MediaRef) -> MediaRef {
    let mut media = media.clone();
    if let MediaSource::Attachment(a) = &mut media.source {
        a.key = FileKey::zero();
        a.holders.clear();
    }
    media
}

/// The stand-in wire id of item `idx` of the message row `message_row`,
/// for an attachment whose key is unknown here (`ATTACHMENT_STAND_IN_ID`
/// over `message id ‖ position`): unique per message.
fn stand_in_id(q: &impl Queries, message_row: i64, idx: usize) -> Result<[u8; 16]> {
    let message_id: Vec<u8> = q
        .conn()
        .query_row(
            "SELECT message_id FROM messages WHERE id = ?1",
            params![message_row],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    let mut input = message_id;
    input.push(u8::try_from(idx).unwrap_or(u8::MAX));
    let derived = blake3::derive_key(crate::crypto::labels::ATTACHMENT_STAND_IN_ID, &input);
    let mut wire = [0u8; 16];
    wire.copy_from_slice(&derived[..16]);
    Ok(wire)
}

/// Records the attachments of the message row `message_row` imported from
/// a history archive (`history::import`): `Unavailable` rows, never
/// downloaded nor confirmed, stripped ([`stripped`]) whatever the archive
/// says. Their wire id is unknown (the key is not exported): each gets a
/// stand-in ([`stand_in_id`]).
pub(super) fn record_imported_attachments(
    q: &impl Queries,
    message_row: i64,
    sender: Fingerprint,
    items: &[MediaRef],
    now: u64,
) -> Result<()> {
    for (idx, item) in items.iter().enumerate() {
        let wire = stand_in_id(q, message_row, idx)?;
        link_received(
            q,
            message_row,
            idx,
            sender,
            &wire,
            &stripped(item),
            AttachmentState::Unavailable,
            now,
        )?;
    }
    Ok(())
}

/// Inserts the received attachment row `(sender, wire)` unless there is
/// one, and links it at `idx` of `message_row`.
#[allow(clippy::too_many_arguments)]
fn link_received(
    q: &impl Queries,
    message_row: i64,
    idx: usize,
    sender: Fingerprint,
    wire: &[u8; 16],
    media: &MediaRef,
    state: AttachmentState,
    now: u64,
) -> Result<()> {
    let bytes = postcard::to_allocvec(media).map_err(|_| CoreError::Store("reference".into()))?;
    q.conn()
        .execute(
            "INSERT INTO attachments(wire_id, direction, sender_fp, ref, state, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(direction, sender_fp, wire_id) DO NOTHING",
            params![
                wire.as_slice(),
                Direction::In as i64,
                sender.0.as_slice(),
                bytes,
                state as i64,
                to_i64(now),
            ],
        )
        .map_err(map_err)?;
    let attachment: i64 = q
        .conn()
        .query_row(
            "SELECT id FROM attachments WHERE direction = ?1 AND sender_fp = ?2 AND wire_id = ?3",
            params![Direction::In as i64, sender.0.as_slice(), wire.as_slice()],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    q.conn()
        .execute(
            "INSERT INTO message_attachments(message_row, idx, attachment) VALUES (?1, ?2, ?3)",
            params![
                message_row,
                i64::try_from(idx).unwrap_or(i64::MAX),
                attachment
            ],
        )
        .map_err(map_err)?;
    Ok(())
}

/// The row of the stored message `message_id`.
pub(super) fn message_row(q: &impl Queries, message_id: crate::store::MessageId) -> Result<i64> {
    q.conn()
        .query_row(
            "SELECT id FROM messages WHERE message_id = ?1",
            params![message_id.0.as_slice()],
            |r| r.get(0),
        )
        .map_err(map_err)
}

/// Checks `input` and draws its keys: a regular file, not a symbolic link
/// (`File`), of at most `MAX_ATTACHMENT_BYTES` (`TooLarge`), its file name
/// cleaned (`clean_file_name`), its reference valid
/// (`content::check_attachment`). Its `plain_hash` is set once the file is
/// hashed (`insert_attachment`).
pub(super) fn prepare<'a>(
    input: &'a AttachmentInput,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Prepared<'a>> {
    let meta =
        std::fs::symlink_metadata(&input.path).map_err(|_| CoreError::File("missing file"))?;
    if !meta.file_type().is_file() {
        return Err(CoreError::File("not a file"));
    }
    let size = meta.len();
    if size > MAX_ATTACHMENT_BYTES {
        return Err(CoreError::TooLarge);
    }
    let key = FileKey::generate(rng);
    let padded = padded_size(size);
    let media = MediaRef {
        kind: input.kind.as_u8(),
        source: MediaSource::Attachment(Box::new(AttachmentRef {
            key: key.clone(),
            chunks: chunk_count(padded),
            padded_size: padded,
            size,
            plain_hash: [0; 32],
            mime: input.mime.clone(),
            duration_ms: input.duration_ms,
            waveform: input.waveform,
            // A file's name is cleaned; on another kind it stays, to be
            // refused.
            file_name: if input.kind == MediaKind::File {
                input.file_name.as_deref().and_then(clean_file_name)
            } else {
                input.file_name.clone()
            },
            blurhash: input.blurhash.clone(),
            holders: Vec::new(),
            expires_at: now.saturating_add(LIFETIME_SECS),
        })),
        width: input.width,
        height: input.height,
    };
    content::check_attachment(&media)?;
    Ok(Prepared {
        input,
        key,
        delete: DeleteKey::generate(rng),
        media,
    })
}

/// Moves each prepared file in (`AttachmentFiles::import`), hashes it
/// whole and per chunk, and records its chunk hashes
/// (`AttachmentFiles::record_chunk_hashes`: each chunk is checked against
/// them before it is sealed); the local id of each file moved in is pushed
/// to `imported`, for the caller to remove on a later failure.
pub(super) fn import_all(
    files: &AttachmentFiles,
    prepared: &[Prepared<'_>],
    imported: &mut Vec<LocalId>,
) -> Result<Vec<(String, [u8; 32])>> {
    let mut out = Vec::with_capacity(prepared.len());
    for p in prepared {
        let id = LocalId::of(Direction::Out, None, &wire_id(&p.key));
        let path = files.import(&id, &p.input.path)?;
        imported.push(id);
        let hashes = AttachmentFiles::hashes(&path)?;
        AttachmentFiles::record_chunk_hashes(&path, &hashes.chunks)?;
        let path = path
            .into_os_string()
            .into_string()
            .map_err(|_| CoreError::File("path"))?;
        out.push((path, hashes.whole));
    }
    Ok(out)
}

/// Moves the prepared file of `p` in (`AttachmentFiles::import`) without
/// hashing it: `complete_queued` hashes each input first
/// (`AttachmentFiles::hashes`), then moves them under the write lock (see
/// `sweep_attachment_files`), so that the lock is not held while 200 MB
/// are read; its chunk hashes `chunks` are recorded with it. Returns its
/// local id and path.
pub(super) fn import_prepared(
    files: &AttachmentFiles,
    p: &Prepared<'_>,
    chunks: &[[u8; 32]],
) -> Result<(LocalId, String)> {
    let id = LocalId::of(Direction::Out, None, &wire_id(&p.key));
    let path = files.import(&id, &p.input.path)?;
    if let Err(e) = AttachmentFiles::record_chunk_hashes(&path, chunks) {
        let _ = files.give_back_file(&id, &p.input.path);
        return Err(e);
    }
    let path = path.into_os_string().into_string().map_err(|_| {
        let _ = files.give_back_file(&id, &p.input.path);
        CoreError::File("path")
    })?;
    Ok((id, path))
}

/// Inserts the attachment row of `p` (`Uploading`), its file at `path`
/// hashing to `hash` (recorded on the row, and in its reference for the
/// recipients to check: `AttachmentRef::plain_hash`); returns its id.
pub(super) fn insert_attachment(
    q: &impl Queries,
    p: &Prepared<'_>,
    path: &str,
    hash: &[u8; 32],
    now: u64,
) -> Result<i64> {
    let mut media = p.media.clone();
    attachment_of(&mut media)?.plain_hash = *hash;
    // It holds the file key: wiped once stored.
    let media = Zeroizing::new(
        postcard::to_allocvec(&media).map_err(|_| CoreError::Store("reference".into()))?,
    );
    let delete_key = p.delete.to_bytes();
    q.conn()
        .execute(
            "INSERT INTO attachments(wire_id, direction, sender_fp, ref, delete_key, state, \
             file, plain_hash, original_bytes, stripped, created_at) \
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                wire_id(&p.key).as_slice(),
                Direction::Out as i64,
                media.as_slice(),
                delete_key.as_slice(),
                AttachmentState::Uploading as i64,
                path,
                hash.as_slice(),
                to_i64(p.input.original_bytes),
                p.input.stripped,
                to_i64(now),
            ],
        )
        .map_err(map_err)?;
    Ok(q.conn().last_insert_rowid())
}

/// The reference of the attachment row `id`, with its state.
pub(super) fn load_ref(q: &impl Queries, id: i64) -> Result<Option<(MediaRef, AttachmentState)>> {
    let Some((bytes, state)) = q
        .conn()
        .query_row(
            "SELECT ref, state FROM attachments WHERE id = ?1",
            params![id],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(map_err)?
    else {
        return Ok(None);
    };
    let media = postcard::from_bytes(&bytes).map_err(|_| CoreError::Store("reference".into()))?;
    Ok(Some((media, AttachmentState::from_i64(state)?)))
}

/// The attachment part of a stored reference.
pub(super) fn attachment_of(media: &mut MediaRef) -> Result<&mut AttachmentRef> {
    match &mut media.source {
        MediaSource::Attachment(a) => Ok(a),
        _ => Err(CoreError::Store("not an attachment".into())),
    }
}

pub(super) fn store_ref(q: &impl Queries, id: i64, media: &MediaRef) -> Result<()> {
    // It holds the file key: wiped once stored.
    let bytes = Zeroizing::new(
        postcard::to_allocvec(media).map_err(|_| CoreError::Store("reference".into()))?,
    );
    q.conn()
        .execute(
            "UPDATE attachments SET ref = ?2 WHERE id = ?1",
            params![id, bytes.as_slice()],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Bytes of a bitmap of `chunks` chunks.
pub(super) fn bitmap_len(chunks: u16) -> usize {
    usize::from(chunks).div_ceil(8)
}

pub(super) fn has_bit(map: &[u8], i: u16) -> bool {
    map.get(usize::from(i / 8))
        .is_some_and(|b| b & (1 << (i % 8)) != 0)
}

/// `Core::record_chunk_stored` inside the caller's transaction.
fn record_chunk(
    q: &impl Queries,
    attachment: i64,
    node: &HolderNode,
    index: u16,
    expires_at: u64,
    now: u64,
) -> Result<()> {
    let mine: Option<i64> = q
        .conn()
        .query_row(
            "SELECT direction FROM attachments WHERE id = ?1",
            params![attachment],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    if mine != Some(Direction::Out as i64) {
        return Err(CoreError::Malformed("attachment"));
    }
    let (mut media, state) = load_ref(q, attachment)?.ok_or(CoreError::Malformed("attachment"))?;
    let chunks = attachment_of(&mut media)?.chunks;
    if index >= chunks {
        return Err(CoreError::Malformed("chunk index"));
    }
    let done: Option<Vec<u8>> = q
        .conn()
        .query_row(
            "SELECT done FROM attachment_holders WHERE attachment = ?1 AND node = ?2",
            params![attachment, node.id.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    let mut done = match done {
        Some(done) => done,
        None => {
            let holders: i64 = q
                .conn()
                .query_row(
                    "SELECT count(*) FROM attachment_holders WHERE attachment = ?1",
                    params![attachment],
                    |r| r.get(0),
                )
                .map_err(map_err)?;
            if usize::try_from(holders).unwrap_or(usize::MAX) >= HOLDERS {
                return Err(CoreError::Malformed("too many holders"));
            }
            let addr = postcard::to_allocvec(&node.addr)
                .map_err(|_| CoreError::Store("address".into()))?;
            q.conn()
                .execute(
                    "INSERT INTO attachment_holders(attachment, node, addr, done, expires_at) \
                     VALUES (?1, ?2, ?3, ?4, NULL)",
                    params![
                        attachment,
                        node.id.as_slice(),
                        addr,
                        vec![0u8; bitmap_len(chunks)]
                    ],
                )
                .map_err(map_err)?;
            vec![0u8; bitmap_len(chunks)]
        }
    };
    done.resize(bitmap_len(chunks), 0);
    done[usize::from(index / 8)] |= 1 << (index % 8);
    q.conn()
        .execute(
            "UPDATE attachment_holders SET done = ?3, \
             expires_at = min(coalesce(expires_at, ?4), ?4), erased_at = NULL \
             WHERE attachment = ?1 AND node = ?2",
            params![attachment, node.id.as_slice(), done, to_i64(expires_at)],
        )
        .map_err(map_err)?;
    q.conn()
        .execute(
            "UPDATE attachments SET progress_at = ?2 WHERE id = ?1",
            params![attachment, to_i64(now)],
        )
        .map_err(map_err)?;
    if matches!(
        state,
        AttachmentState::Uploading | AttachmentState::Reuploading
    ) && every_chunk_held(q, attachment, chunks)?
    {
        q.conn()
            .execute(
                "UPDATE attachments SET state = ?2 WHERE id = ?1",
                params![attachment, AttachmentState::Uploaded as i64],
            )
            .map_err(map_err)?;
    }
    Ok(())
}

/// Whether each of the `chunks` chunks of `attachment` sits on
/// `MIN_HOLDERS` holders.
fn every_chunk_held(q: &impl Queries, attachment: i64, chunks: u16) -> Result<bool> {
    let maps: Vec<Vec<u8>> = {
        let mut stmt = q
            .conn()
            .prepare("SELECT done FROM attachment_holders WHERE attachment = ?1")
            .map_err(map_err)?;
        stmt.query_map(params![attachment], |r| r.get(0))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)?
    };
    Ok((0..chunks).all(|i| maps.iter().filter(|m| has_bit(m, i)).count() >= MIN_HOLDERS))
}

/// My `Uploading` messages whose attachments are all `Uploaded`, oldest
/// first (those withheld, `WITHHELD`, do not go with it).
fn ready_messages(q: &impl Queries) -> Result<Vec<i64>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT m.id FROM messages m \
             WHERE m.direction = ?1 AND m.status = ?2 \
             AND EXISTS (SELECT 1 FROM message_attachments ma \
                 JOIN attachments a ON a.id = ma.attachment \
                 WHERE ma.message_row = m.id AND NOT {WITHHELD}) \
             AND NOT EXISTS (SELECT 1 FROM message_attachments ma \
                 JOIN attachments a ON a.id = ma.attachment \
                 WHERE ma.message_row = m.id AND a.state <> ?3 AND NOT {WITHHELD}) \
             ORDER BY m.at, m.id"
        ))
        .map_err(map_err)?;
    stmt.query_map(
        params![
            Direction::Out as i64,
            MessageStatus::Uploading as i64,
            AttachmentState::Uploaded as i64
        ],
        |r| r.get(0),
    )
    .map_err(map_err)?
    .collect::<rusqlite::Result<_>>()
    .map_err(map_err)
}

/// The attachment rows linked to the message row `row`, in album order.
pub(super) fn linked(q: &impl Queries, row: i64) -> Result<Vec<i64>> {
    let mut stmt = q
        .conn()
        .prepare("SELECT attachment FROM message_attachments WHERE message_row = ?1 ORDER BY idx")
        .map_err(map_err)?;
    stmt.query_map(params![row], |r| r.get(0))
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)
}

/// An attachment row `a` of mine withheld from its message: an item of a
/// share the app could not prepare (`share_queue`), never sent, sealed
/// nor exported.
pub(super) const WITHHELD: &str = "(a.direction = 0 AND a.state = 15)";

/// The attachment rows of the message row `row` that go with it, in album
/// order: those `linked`, but the ones withheld (`WITHHELD`).
pub(super) fn sent_links(q: &impl Queries, row: i64) -> Result<Vec<i64>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT ma.attachment FROM message_attachments ma \
             JOIN attachments a ON a.id = ma.attachment \
             WHERE ma.message_row = ?1 AND NOT {WITHHELD} ORDER BY ma.idx"
        ))
        .map_err(map_err)?;
    stmt.query_map(params![row], |r| r.get(0))
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)
}

/// The current references of the attachments of the message row `row`
/// that go with it (`sent_links`), in album order; empty for a message
/// without attachment.
pub(super) fn linked_refs(q: &impl Queries, row: i64) -> Result<Vec<MediaRef>> {
    sent_links(q, row)?
        .into_iter()
        .map(|id| {
            load_ref(q, id)?
                .map(|(m, _)| m)
                .ok_or(CoreError::Store("missing attachment".into()))
        })
        .collect()
}

/// Rewrites the reference of attachment `id` from its holder rows, in the
/// order they were added, complete or not (but not those that took its
/// deletion: they hold nothing): they all go in, and its expiry becomes
/// the smallest of its own and theirs.
pub(super) fn rebuild_ref(q: &impl Queries, id: i64) -> Result<()> {
    let (mut media, _) = load_ref(q, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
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
    let a = attachment_of(&mut media)?;
    a.holders.clear();
    for (node, addr, expires_at) in rows {
        a.holders.push(HolderNode {
            id: crate::store::arr(node)?,
            addr: postcard::from_bytes(&addr).map_err(|_| CoreError::Store("address".into()))?,
        });
        if let Some(e) = expires_at {
            a.expires_at = a.expires_at.min(to_u64(e));
        }
    }
    store_ref(q, id, &media)
}

/// Seals my `Uploading` message `row_id` (`seal_ready_attachments`), its
/// attachments all `Uploaded`. Returns its change, `None` if it waits.
fn seal_ready(
    q: &impl Queries,
    device: &crate::identity::DeviceKeys,
    me: Fingerprint,
    row_id: i64,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Option<delivery::Change>> {
    let Some(mut row) = q.message_by_row(row_id)? else {
        return Ok(None);
    };
    let contact = row.contact_fp;
    if q.get_contact(contact)?.is_none() || q.block_state(contact)?.blocked {
        row.body.zeroize();
        return Ok(None);
    }
    let links = sent_links(q, row_id)?;
    for id in &links {
        rebuild_ref(q, *id)?;
    }
    let message_id = row.message_id;
    let ttl_secs = row.ttl_secs;
    let (body, copy) = stored_bodies(q, &mut row)?;
    let sealed = seal_for(
        q,
        device,
        &Target::Contact(contact),
        &body.0,
        message_id,
        SealTime::at(now),
        rng,
    )?;
    if sealed.is_empty() {
        return Ok(None);
    }
    for (packet, peer) in &sealed {
        q.add_delivery(
            message_id,
            packet.id,
            *peer,
            false,
            now,
            delivery::packet_size(packet),
        )?;
        route::record_sealed(q, packet, now)?;
    }
    // Sealed: no longer uploading; seen here as it leaves.
    q.conn()
        .execute(
            "UPDATE messages SET status = ?2, \
             seen_at = CASE WHEN ttl_secs IS NULL THEN seen_at ELSE ?3 END, \
             expire_at = CASE WHEN ttl_secs IS NULL THEN expire_at ELSE ?3 + ttl_secs END \
             WHERE id = ?1",
            params![row_id, MessageStatus::Pending as i64, to_i64(now)],
        )
        .map_err(map_err)?;
    delivery::recompute_message_status(q, message_id)?;
    sync::seal_to_own(
        q,
        device,
        &copy.0,
        SyncKind::Sent,
        message_id,
        SealTime::at(now),
        rng,
    )?;
    if ttl_secs.is_some() {
        let seen = SeenEntry {
            id: message_id,
            contact,
            at: now,
        };
        ephemeral::seal_seen(q, device, &[seen], now, rng)?;
    }
    record_expected(q, &links, message_id, contact, me)?;
    log_stored(q, &links, contact, false, now)?;
    Ok(Some((contact, row_id)))
}

/// Records the devices the message `message_id` was sealed for (its
/// deliveries: the contact's, then my other devices') as expected to
/// confirm each attachment of `links`.
fn record_expected(
    q: &impl Queries,
    links: &[i64],
    message_id: crate::store::MessageId,
    contact: Fingerprint,
    me: Fingerprint,
) -> Result<()> {
    let devices: Vec<(Vec<u8>, bool)> = {
        let mut stmt = q
            .conn()
            .prepare("SELECT device, own FROM deliveries WHERE message_id = ?1")
            .map_err(map_err)?;
        stmt.query_map(params![message_id.0.as_slice()], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?
    };
    for attachment in links {
        for (device, own) in &devices {
            let account = if *own { me } else { contact };
            q.conn()
                .execute(
                    "INSERT OR IGNORE INTO attachment_expected(attachment, account, device) \
                     VALUES (?1, ?2, ?3)",
                    params![attachment, account.0.as_slice(), device],
                )
                .map_err(map_err)?;
        }
    }
    Ok(())
}

/// Logs `AttachmentStored { again: true }` for the attachments of my
/// message `row` uploaded again since it was last sealed (`reupload_at`
/// after `last_sealed`; any, for a message never sealed before), as it is
/// sealed again for `contact` at `now` (`send::reseal_failed`): once per
/// upload again, the next sealing finding it older. Nothing for a message
/// without one.
pub(super) fn log_uploaded_again(
    q: &impl Queries,
    row: i64,
    contact: Fingerprint,
    last_sealed: Option<u64>,
    now: u64,
) -> Result<()> {
    let mut again = Vec::new();
    for id in linked(q, row)? {
        let reupload_at: Option<i64> = q
            .conn()
            .query_row(
                "SELECT reupload_at FROM attachments WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        if reupload_at.is_some_and(|at| last_sealed.is_none_or(|last| to_u64(at) > last)) {
            again.push(id);
        }
    }
    if again.is_empty() {
        return Ok(());
    }
    log_stored(q, &again, contact, true, now)
}

/// Logs `AttachmentStored` for the attachments `links` sent to `contact`
/// (a message's, or one uploaded again to answer its ask: `again`): the
/// kind of the first, the fewest holders and the smallest expiry among
/// them, their sizes before compression and sent summed, the metadata
/// removed from any.
pub(super) fn log_stored(
    q: &impl Queries,
    links: &[i64],
    contact: Fingerprint,
    again: bool,
    now: u64,
) -> Result<()> {
    let mut kind = 0;
    let mut nodes = u8::MAX;
    let mut expires_at = u64::MAX;
    let (mut bytes_before, mut bytes_after, mut stripped) = (0u64, 0u64, 0u8);
    for (i, id) in links.iter().enumerate() {
        let (mut media, _) =
            load_ref(q, *id)?.ok_or(CoreError::Store("missing attachment".into()))?;
        let (original, removed): (Option<i64>, u8) = q
            .conn()
            .query_row(
                "SELECT original_bytes, stripped FROM attachments WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(map_err)?;
        if i == 0 {
            kind = media.kind;
        }
        let a = attachment_of(&mut media)?;
        nodes = nodes.min(u8::try_from(a.holders.len()).unwrap_or(u8::MAX));
        expires_at = expires_at.min(a.expires_at);
        bytes_before = bytes_before.saturating_add(original.map_or(a.size, to_u64));
        bytes_after = bytes_after.saturating_add(a.size);
        stripped |= removed;
    }
    log_per_contact(
        q,
        contact,
        &TransparencyEvent::AttachmentStored {
            contact,
            kind,
            nodes,
            expires_at,
            bytes_before,
            bytes_after,
            stripped,
            again,
        },
        now,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmaps_mark_each_chunk() {
        assert_eq!(bitmap_len(1), 1);
        assert_eq!(bitmap_len(8), 1);
        assert_eq!(bitmap_len(9), 2);
        assert_eq!(bitmap_len(50), 7);
        let map = [0b1000_0001, 0b0000_0010];
        assert!(has_bit(&map, 0) && has_bit(&map, 7) && has_bit(&map, 9));
        assert!(!has_bit(&map, 1) && !has_bit(&map, 8) && !has_bit(&map, 49));
    }

    #[test]
    fn withheld_names_mine_unavailable() {
        assert_eq!(
            WITHHELD,
            format!(
                "(a.direction = {} AND a.state = {})",
                Direction::Out as i64,
                AttachmentState::Unavailable as i64
            )
        );
    }

    #[test]
    fn input_debug_hides_path_and_name() {
        let input = AttachmentInput {
            path: "/secret/dir/holiday.jpg".into(),
            kind: MediaKind::File,
            mime: "application/pdf".into(),
            width: 0,
            height: 0,
            duration_ms: None,
            waveform: None,
            file_name: Some("tax-return.pdf".into()),
            blurhash: None,
            original_bytes: 10,
            stripped: 0,
        };
        let shown = format!("{input:?}");
        assert!(
            !shown.contains("secret") && !shown.contains("tax-return"),
            "{shown}"
        );
    }
}
