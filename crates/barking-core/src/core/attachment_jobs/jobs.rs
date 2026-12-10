//! The self-contained jobs of `next_transfers`: what a runner needs to move
//! one attachment's chunks, outside the database lock.

use std::path::PathBuf;

use rusqlite::params;
use zeroize::Zeroizing;

use super::reupload::reupload_allowed;
use super::{DownloadJob, EraseJob, HolderProgress, UploadJob, load_row, mine};
use crate::attachment::crypto::{DeleteKey, placement};
use crate::attachment::files::{AttachmentFiles, LocalId};
use crate::attachment::{CHUNK_BYTES, DownloadPolicy, HOLDERS, NetKind, download_policy};
use crate::core::attachments::{attachment_of, has_bit};
use crate::media::HolderNode;
use crate::store::{AttachmentState, Queries, arr, map_err, to_u64};
use crate::{CoreError, Result};

/// The holder rows of my attachment `id`, in the order they were added,
/// with their chunk bitmaps.
pub(super) fn holder_rows(q: &impl Queries, id: i64) -> Result<Vec<(HolderNode, Vec<u8>)>> {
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
pub(super) fn indices(map: &[u8], chunks: u16) -> Vec<u16> {
    (0..chunks).filter(|i| has_bit(map, *i)).collect()
}

/// Plaintext bytes of a file of `size` bytes the chunks `done` cover.
pub(super) fn bytes_of(size: u64, done: impl IntoIterator<Item = u16>) -> u64 {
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
pub(super) fn upload_job(
    q: &impl Queries,
    id: i64,
    now: u64,
    net: NetKind,
) -> Result<Option<UploadJob>> {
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
    if crate::attachment::files::regular_file(&file).is_err() {
        return Ok(None);
    }
    let Some(delete) = delete_key(q, id)? else {
        return Ok(None);
    };
    let delete_public = delete.public();
    let key = a.key.clone();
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
pub(super) fn download_job(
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
        key: a.key.clone(),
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
pub(super) fn delete_key(q: &impl Queries, id: i64) -> Result<Option<DeleteKey>> {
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
    Ok(Some(DeleteKey::from_bytes(bytes)))
}

/// The erase job of my attachment `id`, signed at `now`: its holders that
/// have not taken the deletion yet, while their chunks may still be there
/// (before the expiry they returned, else the reference's); `None` when
/// none is left.
pub(super) fn erase_job(q: &impl Queries, id: i64, now: u64) -> Result<Option<EraseJob>> {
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
    let sigs = holders
        .iter()
        .map(|h| key.sign_delete(&h.id, now))
        .collect();
    Ok(Some(EraseJob {
        attachment: id,
        holders,
        delete_public: key.public(),
        at: now,
        sigs,
    }))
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
