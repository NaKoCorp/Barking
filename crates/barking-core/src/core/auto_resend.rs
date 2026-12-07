//! Automatic resends (spec pièces jointes, partie A): which sent messages
//! go again without the user touching Retry, and the guards around them.
//!
//! A message is a candidate when one of its deliveries to the contact
//! failed (`NotDelivered`) or is **lost**: deposited, then let go from the
//! send queue past the nodes' ack grace without a verdict (still
//! `OnNetwork`, spec decision I), with no contact delivery received. Only
//! the device that sealed it holds those deliveries (`own = 0`): my other
//! devices have a synced copy without any, and never resend it.
//!
//! The per-message cap is applied here (`Candidate::capped`); the pass
//! (later) applies the guards per contact: the silence guard
//! (`contact_alive`) and the daily budget.

#![cfg_attr(not(test), expect(dead_code, reason = "used by the resend pass"))]

use rusqlite::{OptionalExtension, params};

use crate::Result;
use crate::identity::Fingerprint;
use crate::packet::{ACK_GRACE_SECS, DEFAULT_TTL_SECS};
use crate::store::{Direction, MessageStatus, Queries, arr, map_err, to_i64, to_u64};

/// Most automatic resends of one message (and of one invitation): a manual
/// Retry starts a new cycle.
pub const AUTO_RESEND_MAX: u8 = 3;

/// No automatic resend of a message to a contact that sent me nothing for
/// this long, counted from its last packet or from its addition.
pub const CONTACT_SILENCE_SECS: u64 = 30 * 86_400;

/// A sent message that may go again (`message_candidates`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Candidate {
    /// `messages.id`.
    pub row_id: i64,
    pub contact: Fingerprint,
    /// Every failing delivery is lost (none is `NotDelivered`).
    pub lost_only: bool,
    /// `auto_resends` reached `AUTO_RESEND_MAX`: listed only when a
    /// delivery is lost (whatever `lost_only`), for its lost deliveries to
    /// be turned `NotDelivered` instead of resent.
    pub capped: bool,
}

/// SQL condition on the delivery aliased `d`: a delivery to the contact
/// that is lost at the time bound to `now` (a parameter, `"?1"`). It was
/// deposited and never settled (`OnNetwork`), its packet is out of the
/// send queue, the wait counted from its sealing (packet lifetime plus the
/// nodes' ack grace) is over, and no delivery of its message to the
/// contact is `Received`. The one definition of a lost delivery, shared by
/// the candidates and their resealing.
pub(super) fn lost_delivery_sql(now: &str) -> String {
    format!(
        "(d.own = 0 AND d.status = {on_network} \
         AND NOT EXISTS (SELECT 1 FROM outbox o WHERE o.packet_id = d.packet_id) \
         AND d.sealed_at + {wait} <= {now} \
         AND NOT EXISTS (SELECT 1 FROM deliveries r WHERE r.message_id = d.message_id \
         AND r.own = 0 AND r.status = {received}))",
        on_network = MessageStatus::OnNetwork as i64,
        received = MessageStatus::Received as i64,
        wait = DEFAULT_TTL_SECS + ACK_GRACE_SECS,
    )
}

/// My sent messages that may go again automatically at `now`, oldest first
/// (`messages.at`, then `messages.id`): direction `Out`, to a contact still
/// known and not blocked, not an ephemeral due at `now`, neither `Rescued`
/// (a rescue packet is a try in flight) nor `Received`, and either failed
/// (state `NotDelivered`, as for `retry_all`, with a `NotDelivered`
/// delivery to the contact) or lost: a delivery to the contact lost
/// (`lost_delivery_sql`, none `Received`) and none still in flight
/// (`Pending`, or `OnNetwork` and not lost: in the send queue, or not past
/// its wait yet). The failing deliveries are the `NotDelivered` and the
/// lost ones; a message with one of them and another in flight waits.
/// A message at the cap (`AUTO_RESEND_MAX`) is listed only when it is
/// lost (whatever `lost_only`), for its lost deliveries to be failed: one
/// failed only waits for a manual Retry. The silence guard is not applied here
/// (`contact_alive`, per contact).
pub(super) fn message_candidates(q: &impl Queries, now: u64) -> Result<Vec<Candidate>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT id, contact_fp, auto_resends, failed, lost AND NOT in_flight FROM ( \
             SELECT m.id, m.contact_fp, m.auto_resends, m.at, m.status, \
             EXISTS (SELECT 1 FROM deliveries d WHERE d.message_id = m.message_id \
             AND d.own = 0 AND d.status = ?2) AS failed, \
             EXISTS (SELECT 1 FROM deliveries d WHERE d.message_id = m.message_id \
             AND {lost}) AS lost, \
             EXISTS (SELECT 1 FROM deliveries d WHERE d.message_id = m.message_id \
             AND d.own = 0 AND (d.status = ?6 OR (d.status = ?7 AND NOT {lost}))) \
             AS in_flight \
             FROM messages m JOIN contacts c ON c.fp = m.contact_fp \
             WHERE m.direction = ?3 AND m.status NOT IN (?4, ?5) \
             AND (m.expire_at IS NULL OR m.expire_at > ?1) \
             AND NOT EXISTS (SELECT 1 FROM contact_blocks b \
             WHERE b.fp = m.contact_fp AND b.blocked <> 0)) \
             WHERE (status = ?2 AND failed) OR (lost AND NOT in_flight) \
             ORDER BY at, id",
            lost = lost_delivery_sql("?1"),
        ))
        .map_err(map_err)?;
    let rows = stmt
        .query_map(
            params![
                to_i64(now),
                MessageStatus::NotDelivered as i64,
                Direction::Out as i64,
                MessageStatus::Rescued as i64,
                MessageStatus::Received as i64,
                MessageStatus::Pending as i64,
                MessageStatus::OnNetwork as i64,
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            },
        )
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;
    let mut out = Vec::new();
    for (row_id, fp, resends, failed, lost) in rows {
        let capped = resends >= i64::from(AUTO_RESEND_MAX);
        if capped && !lost {
            continue;
        }
        out.push(Candidate {
            row_id,
            contact: Fingerprint(arr(fp)?),
            lost_only: !failed,
            capped,
        });
    }
    Ok(out)
}

/// Whether the contact `fp` sent me anything recently enough for an
/// automatic resend at `now`: its last packet received on any session
/// (`sessions.last_rx`), or its addition when later (`contacts.added_at`:
/// a contact that has not answered yet gets its 30 days too), is less than
/// `CONTACT_SILENCE_SECS` old. An unknown contact is not.
pub(super) fn contact_alive(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<bool> {
    let heard: Option<i64> = q
        .conn()
        .query_row(
            "SELECT max(c.added_at, coalesce((SELECT MAX(s.last_rx) FROM sessions s \
             WHERE s.contact_fp = c.fp), 0)) FROM contacts c WHERE c.fp = ?1",
            params![fp.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    Ok(heard.is_some_and(|h| to_u64(h).saturating_add(CONTACT_SILENCE_SECS) > now))
}
