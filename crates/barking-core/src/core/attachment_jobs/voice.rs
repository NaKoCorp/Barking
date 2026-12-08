//! Voice messages (spec partie E, "Écoute"): the played marker of a voice
//! received from a contact, and the next unplayed one that playback chains
//! to. Local to this device: no packet, no sync; the marker goes with its
//! attachment row, hence with its message.

use rusqlite::{OptionalExtension, params};

use super::{AttachmentPhase, attachment_at, load_row};
use crate::attachment::NetKind;
use crate::core::Core;
use crate::core::attachments::known;
use crate::identity::Fingerprint;
use crate::media::MediaKind;
use crate::store::{AttachmentState, Direction, Queries, live_sql, map_err, to_i64};
use crate::{CoreError, Result};

impl Core {
    /// Marks attachment `index` of `message_row` played at `now`: a voice
    /// received from a contact, `Downloaded` (its view `Ready`), not played
    /// yet. Returns whether it was marked now; `false` for one already
    /// played, not ready, mine (or a copy of mine), or not a voice.
    /// `MessageNotFound`, or `Malformed` for no such attachment.
    pub fn mark_voice_played(&mut self, message_row: i64, index: u8, now: u64) -> Result<bool> {
        self.ensure_active()?;
        let me = self.fingerprint();
        self.store.transaction(|tx| {
            let id = attachment_at(tx, message_row, index)?;
            let row = load_row(tx, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
            let playable = row.direction == Direction::In
                && row.sender_fp != Some(me)
                && known(&row.media).is_some()
                && MediaKind::from_u8(row.media.kind) == Some(MediaKind::Voice)
                && row.state == AttachmentState::Downloaded
                && row.played_at.is_none();
            if !playable {
                return Ok(false);
            }
            let changed = tx
                .conn()
                .execute(
                    "UPDATE attachments SET played_at = ?2 WHERE id = ?1 AND played_at IS NULL",
                    params![id, to_i64(now)],
                )
                .map_err(map_err)?;
            Ok(changed == 1)
        })
    }

    /// The next voice to play after the message row `after` in the
    /// conversation with `contact`: the first message in its order
    /// (`messages_with`: `at`, then row) strictly after `after` (compared
    /// on `(at, row)`; 0 or a row no longer stored: from the start), shown
    /// at `now` (an ephemeral due is left out), whose only attachment is a
    /// voice `unplayed` and `Ready` (`attachment_views` on `net`).
    pub fn next_unplayed_voice(
        &self,
        contact: &Fingerprint,
        after: i64,
        now: u64,
        net: NetKind,
    ) -> Result<Option<i64>> {
        let me = self.fingerprint();
        let conn = self.store.conn();
        let anchor: Option<i64> = if after == 0 {
            None
        } else {
            conn.query_row(
                "SELECT at FROM messages WHERE id = ?1",
                params![after],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)?
        };
        // Candidates: one attachment, received from someone else than me
        // (a copy of mine from another device of mine is never in the
        // chain), Downloaded, not played. The view then tells a contact's
        // voice from the rest.
        let mut stmt = conn
            .prepare(&format!(
                "SELECT m.id FROM messages m \
                 WHERE m.contact_fp = ?1 AND {} \
                 AND (?3 IS NULL OR m.at > ?3 OR (m.at = ?3 AND m.id > ?4)) \
                 AND (SELECT count(*) FROM message_attachments l \
                      WHERE l.message_row = m.id) = 1 \
                 AND EXISTS (SELECT 1 FROM message_attachments l \
                      JOIN attachments a ON a.id = l.attachment \
                      WHERE l.message_row = m.id AND a.direction = ?5 \
                      AND a.sender_fp IS NOT ?7 \
                      AND a.state = ?6 AND a.played_at IS NULL) \
                 ORDER BY m.at, m.id",
                live_sql(2)
            ))
            .map_err(map_err)?;
        let rows = stmt
            .query_map(
                params![
                    contact.0.as_slice(),
                    to_i64(now),
                    anchor,
                    after,
                    Direction::In as i64,
                    AttachmentState::Downloaded as i64,
                    me.0.as_slice(),
                ],
                |r| r.get::<_, i64>(0),
            )
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        for row in rows {
            let views = self.attachment_views(row, now, net)?;
            if let [v] = views.as_slice()
                && v.kind == Some(MediaKind::Voice)
                && v.unplayed
                && v.phase == AttachmentPhase::Ready
            {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }
}
