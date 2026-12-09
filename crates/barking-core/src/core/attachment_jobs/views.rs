//! What a bubble shows of an attachment (spec partie H, "Bulles").

use std::path::PathBuf;

use super::jobs::{bytes_of, holder_rows, indices};
use super::{AttachmentPhase, AttachmentView, Row, load_row};
use crate::attachment::{
    DownloadPolicy, MAX_ASKS, MIN_HOLDERS, NetKind, clean_file_name, download_policy,
};
use crate::core::Core;
use crate::core::attachments::{attachment_of, has_bit, known, linked};
use crate::identity::Fingerprint;
use crate::media::MediaKind;
use crate::store::{AttachmentState, Direction, Queries};
use crate::{CoreError, Result};

impl Core {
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
        AttachmentState::Queued => AttachmentPhase::Preparing,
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
    let from_contact = row.direction == Direction::In && row.sender_fp != Some(me);
    let shows_head = row.direction == Direction::In
        && kind == MediaKind::Video
        && !matches!(phase, AttachmentPhase::Ready | AttachmentPhase::Unavailable)
        && indices(&row.done, a.chunks).contains(&0);
    let head_path = row
        .file
        .as_deref()
        .filter(|_| shows_head)
        .map(PathBuf::from)
        .filter(|p| p.is_file());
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
        file_name: a.file_name.as_deref().and_then(clean_file_name),
        blurhash: a.blurhash.clone(),
        path,
        head_path,
        holders: u8::try_from(holders).unwrap_or(u8::MAX),
        expires_at: a.expires_at,
        erased_at: row.erased_at,
        original_bytes: row.original_bytes,
        stripped: row.stripped,
        // Nothing to download nor to ask for once unavailable.
        auto: phase != AttachmentPhase::Unavailable
            && !row.declined
            && download_policy(kind, a.size, net) == DownloadPolicy::Auto,
        asks_left: if from_contact && phase != AttachmentPhase::Unavailable {
            MAX_ASKS.saturating_sub(row.asks)
        } else {
            0
        },
        unplayed: from_contact
            && kind == MediaKind::Voice
            && row.played_at.is_none()
            && phase != AttachmentPhase::Unavailable,
    })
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
        head_path: None,
        holders: 0,
        expires_at: 0,
        erased_at: None,
        original_bytes: None,
        stripped: 0,
        auto: false,
        asks_left: 0,
        unplayed: false,
    }
}
