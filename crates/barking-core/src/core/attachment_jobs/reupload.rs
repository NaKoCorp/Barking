//! Uploads again: the guards and budget (`plan_reupload`), the freshness of
//! a held upload and what a resend waits for (`attachments_ready`).

use std::path::PathBuf;

use rusqlite::params;

use super::jobs::holder_rows;
use super::{Row, chunks_of, ids, load_row, mine, set_state};
use crate::attachment::files::AttachmentFiles;
use crate::attachment::{
    ASK_REUPLOAD_BYTES_PER_CONTACT, LIFETIME_SECS, MIN_HOLDERS, NetKind, REUPLOAD_BYTES_PER_DAY,
    UPLOAD_GIVE_UP_SECS, WIFI_ONLY_ABOVE,
};
use crate::core::attachments::{
    attachment_of, bitmap_len, has_bit, rebuild_ref, sent_links, store_ref,
};
use crate::identity::Fingerprint;
use crate::media::{MediaRef, MediaSource};
use crate::store::{AttachmentState, Direction, Queries, arr, map_err, to_i64};
use crate::{CoreError, Result};

/// My `Uploading` attachments with no chunk accepted for
/// `UPLOAD_GIVE_UP_SECS` (since the last one, else since their creation)
/// become `UploadFailed`.
pub(super) fn give_up_uploads(q: &impl Queries, now: u64) -> Result<()> {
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
pub(super) fn give_up_reuploads(q: &impl Queries, now: u64) -> Result<()> {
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
pub(in crate::core) enum ReuploadCause {
    /// Before an automatic resend of a message linking it, or a manual
    /// Retry of one.
    Resend,
    /// To answer a contact's "Demander à nouveau" (`answer_asks`).
    Ask(Fingerprint),
}

/// What `plan_reupload` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::core) enum ReuploadPlan {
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
pub(super) fn reupload_allowed(padded: u64, net: NetKind) -> bool {
    match net {
        NetKind::Wifi => true,
        NetKind::Cellular => padded <= WIFI_ONLY_ABOVE,
        NetKind::Constrained => false,
    }
}

/// Padded bytes charged on the UTC day of `now` to the budget kept under
/// the meta key `key` (`META_REUPLOAD_DAY`, or one contact's asks,
/// `ask_budget_key`).
fn budget_used(q: &impl Queries, key: &str, now: u64) -> Result<u64> {
    Ok(match q.get_meta::<(u32, u64)>(key)? {
        Some((day, used)) if day == crate::mailbox::day_of(now) => used,
        _ => 0,
    })
}

/// Charges `padded` bytes to the budget kept under `key` for the UTC day
/// of `now` (`budget_used`).
fn charge(q: &impl Queries, key: &str, padded: u64, now: u64) -> Result<()> {
    let used = budget_used(q, key, now)?;
    q.put_meta(
        key,
        &(crate::mailbox::day_of(now), used.saturating_add(padded)),
    )
}

/// Meta key of the re-upload budget of `contact`'s asks
/// (`ASK_REUPLOAD_BYTES_PER_CONTACT`): `(UTC day, padded bytes charged that
/// day)`, as `META_REUPLOAD_DAY`.
fn ask_budget_key(contact: Fingerprint) -> String {
    format!(
        "attachment_reupload_ask_day/{}",
        data_encoding::HEXLOWER.encode(&contact.0)
    )
}

/// Plans my attachment `attachment` to upload again (`cause`) at `now` on
/// `net` (plan, "re-upload guards"), in the caller's transaction:
///
/// - `Running` when it is `Reuploading` already;
/// - a new cycle for one erased from the nodes (`erased_at`): its holder
///   rows go, it is no longer erased; its expected devices keep their
///   confirmations (one that has the file never fetches it again, so never
///   confirms again): the erasure waits for those still to confirm (the
///   ones it goes again for), or the expiry;
/// - `NoFile` when its prepared file is missing, or no longer the one
///   imported (`AttachmentFiles::verify_plain`: the same key and nonces
///   over another plaintext would reuse a nonce): no upload starts from it;
///   any other I/O error reading it is taken as temporary: `Waiting`;
/// - `Waiting` on `Constrained`, above `WIFI_ONLY_ABOVE` padded bytes off
///   Wi-Fi, or when the UTC day's budget (`REUPLOAD_BYTES_PER_DAY`, all
///   contacts) lacks its padded size, or, for an ask, the asking contact's
///   own (`ASK_REUPLOAD_BYTES_PER_CONTACT`): one contact's asks never take
///   the whole day's budget from the resends to the others;
/// - otherwise `Planned`: its padded size charged to the day (and to the
///   asking contact's), never
///   refunded; `Reuploading`, `reupload_at` and `progress_at` = `now`; its
///   reference expiring at `now + LIFETIME_SECS`; the holders that took
///   every chunk kept, their chunks and expiries cleared (the nodes take
///   each chunk again under the new expiry, a failing one is replaced by
///   the runner), the others dropped (`reset_holders`): a holder gone for
///   good is not dialed again.
///
/// `Malformed` for an attachment that is not one I send.
pub(in crate::core) fn plan_reupload(
    q: &impl Queries,
    attachment: i64,
    cause: ReuploadCause,
    net: NetKind,
    now: u64,
) -> Result<ReuploadPlan> {
    // Both causes go through the same guards and day's budget; an ask
    // also through its contact's.
    let ask_key = match cause {
        ReuploadCause::Ask(contact) => Some(ask_budget_key(contact)),
        ReuploadCause::Resend => None,
    };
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
        || budget_used(q, META_REUPLOAD_DAY, now)?.saturating_add(padded) > REUPLOAD_BYTES_PER_DAY
    {
        return Ok(ReuploadPlan::Waiting);
    }
    if let Some(key) = &ask_key
        && budget_used(q, key, now)?.saturating_add(padded) > ASK_REUPLOAD_BYTES_PER_CONTACT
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
    charge(q, META_REUPLOAD_DAY, padded, now)?;
    if let Some(key) = &ask_key {
        charge(q, key, padded, now)?;
    }
    if row.erased_at.is_some() {
        // A new cycle: the nodes dropped it, none of them holds it. The
        // confirmations stay: the erasure waits only for the devices that
        // have not got it.
        q.conn()
            .execute(
                "DELETE FROM attachment_holders WHERE attachment = ?1",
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
pub(super) enum Prepared {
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
pub(super) fn check_prepared(q: &impl Queries, row: &Row, verify: bool) -> Result<Prepared> {
    let Some(file) = row.file.as_deref().map(PathBuf::from) else {
        return Ok(Prepared::Gone);
    };
    match std::fs::symlink_metadata(&file) {
        Ok(m) if m.file_type().is_file() => {}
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
pub(super) fn reset_holders(q: &impl Queries, id: i64, chunks: u16) -> Result<()> {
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
pub(super) fn leave_without_holders(q: &impl Queries, id: i64, mut media: MediaRef) -> Result<()> {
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
pub(super) fn held_fresh(q: &impl Queries, row: &Row, now: u64) -> Result<bool> {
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
pub(in crate::core) enum ResendReady {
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
pub(in crate::core) fn attachments_ready(
    q: &impl Queries,
    message_row: i64,
    net: NetKind,
    now: u64,
) -> Result<ResendReady> {
    let mut fresh_ids = Vec::new();
    let mut planned = 0u32;
    let mut waiting = false;
    for id in sent_links(q, message_row)? {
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
