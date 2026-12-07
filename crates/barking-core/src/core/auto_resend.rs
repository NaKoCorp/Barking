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
//! (`Core::send_auto_resends`) applies the guards per contact: the silence
//! guard (`contact_alive`) and the daily budget (`send::MAX_RESENT`).

use std::collections::HashMap;

use rand_core::CryptoRng;
use rusqlite::{OptionalExtension, params};

use super::send::{self, MAX_RESENT};
use super::{Core, delivery, log};
use crate::identity::{DeviceKeys, Fingerprint};
use crate::packet::{ACK_GRACE_SECS, DEFAULT_TTL_SECS};
use crate::store::{Direction, MessageStatus, Queries, arr, map_err, to_i64, to_u64};
use crate::transparency::{AutoResendStop, TransparencyEvent};
use crate::{CoreError, Result};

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
    /// be turned `NotDelivered` instead of resent, or when its stop is not
    /// logged yet (`auto_stopped_at`), for it to be logged once.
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
/// lost (whatever `lost_only`), for its lost deliveries to be failed, or
/// when its stop is not logged yet (`auto_stopped_at` unset): one failed
/// and stopped only waits for a manual Retry. The silence guard is not
/// applied here (`contact_alive`, per contact).
pub(super) fn message_candidates(q: &impl Queries, now: u64) -> Result<Vec<Candidate>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT id, contact_fp, auto_resends, failed, lost AND NOT in_flight, stopped FROM ( \
             SELECT m.id, m.contact_fp, m.auto_resends, m.at, m.status, \
             m.auto_stopped_at IS NOT NULL AS stopped, \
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
                    r.get::<_, bool>(5)?,
                ))
            },
        )
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;
    let mut out = Vec::new();
    for (row_id, fp, resends, failed, lost, stopped) in rows {
        let capped = resends >= i64::from(AUTO_RESEND_MAX);
        if capped && !lost && stopped {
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
    Ok(last_heard(q, fp)?.is_some_and(|h| alive_at(h, now)))
}

/// When I last heard of the contact `fp`: its last packet received on any
/// session, or its addition when later (`contact_alive`). `None` for an
/// unknown contact.
fn last_heard(q: &impl Queries, fp: Fingerprint) -> Result<Option<u64>> {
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
    Ok(heard.map(to_u64))
}

/// Whether a contact last heard of at `heard` is still alive at `now`.
fn alive_at(heard: u64, now: u64) -> bool {
    heard.saturating_add(CONTACT_SILENCE_SECS) > now
}

/// What one automatic pass did (`Core::send_auto_resends`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoResendReport {
    /// Messages sealed again.
    pub messages: u32,
    /// Invitations sealed again.
    pub invites: u32,
    /// Stops logged (`AutoResendStopped`): a message at its cap whose lost
    /// deliveries were failed, or a contact fallen silent (once per
    /// silence).
    pub stopped: u32,
}

/// The turn of one candidate in the pass (`resend_one`).
enum Resend {
    /// Sealed again: its packets, and its change.
    Sealed(u32, delivery::Change),
    /// Left as it was: no device to seal for, or the contact's daily
    /// budget would be overrun.
    Skipped,
    /// What one pass may seal would be overrun: the pass ends here.
    PassFull,
}

impl Core {
    /// Sends again, without the user touching Retry, my messages that no
    /// device of their contact confirmed (`message_candidates`), oldest
    /// first, each in its own transaction: a crash keeps what was
    /// committed. For each candidate:
    ///
    /// 1. At its cap (`AUTO_RESEND_MAX`): its lost deliveries become
    ///    `NotDelivered` (`send::fail_lost`), it waits for a manual Retry;
    ///    `AutoResendStopped { Cap }` is logged once per cycle
    ///    (`auto_stopped_at`, cleared by a manual Retry).
    /// 2. A contact silent for `CONTACT_SILENCE_SECS` (`contact_alive`)
    ///    gets nothing; `AutoResendStopped { Silent }` is logged once per
    ///    silence (`note_silence`), not on every pass.
    /// 3. Once this pass sealed `MAX_RESENT` packets, it stops: a resealing
    ///    that would go past them is undone and ends the pass.
    /// 4. The contact's daily budget (`MAX_RESENT` packets, shared with
    ///    `send::resend_unreceived`) is never overrun: a message that would
    ///    is left as it was.
    /// 5. Its failed and lost deliveries are sealed again
    ///    (`send::reseal_failed`), same message identifier, envelope dated
    ///    `now`; with no device to seal for (`NoSession`, `StaleCard`) it
    ///    is left as it was.
    /// 6. Its packets are spent from the budget, its counter goes up
    ///    (`auto_resends`, `auto_resent_at` = `now`) and `AutoResent` is
    ///    logged.
    ///
    /// The counter is untouched by every step but the last. Returns what
    /// was done. To be called by the synchronisation.
    pub fn send_auto_resends(
        &mut self,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<AutoResendReport> {
        self.ensure_active()?;
        let mut report = AutoResendReport::default();
        let mut alive: HashMap<Fingerprint, bool> = HashMap::new();
        let mut sealed = 0u32;
        for candidate in message_candidates(&self.store, now)? {
            let contact = candidate.contact;
            if candidate.capped {
                let (change, logged) = self.store.transaction(|tx| {
                    let change = send::fail_lost(tx, candidate.row_id, now)?;
                    let first = tx
                        .conn()
                        .execute(
                            "UPDATE messages SET auto_stopped_at = ?2 \
                             WHERE id = ?1 AND auto_stopped_at IS NULL",
                            params![candidate.row_id, to_i64(now)],
                        )
                        .map_err(map_err)?
                        > 0;
                    if first {
                        log_stop(tx, contact, AutoResendStop::Cap, now)?;
                    }
                    Ok((change, first))
                })?;
                if logged {
                    report.stopped += 1;
                }
                self.note_changes(change);
                continue;
            }
            let is_alive = match alive.get(&contact) {
                Some(known) => *known,
                None => {
                    let (known, logged) = self
                        .store
                        .transaction(|tx| note_silence(tx, contact, now))?;
                    if logged {
                        report.stopped += 1;
                    }
                    alive.insert(contact, known);
                    known
                }
            };
            if !is_alive {
                continue;
            }
            let room = MAX_RESENT.saturating_sub(sealed);
            if room == 0 {
                break;
            }
            let Core { store, device, .. } = self;
            match store.transaction(|tx| resend_one(tx, device, &candidate, room, now, rng))? {
                Resend::Sealed(packets, change) => {
                    sealed = sealed.saturating_add(packets);
                    report.messages += 1;
                    self.note_changes([change]);
                }
                Resend::Skipped => {}
                Resend::PassFull => break,
            }
        }
        Ok(report)
    }
}

/// Steps 4 to 6 of `Core::send_auto_resends` for `candidate`, in the
/// caller's transaction, with at most `room` packets left to this pass. A
/// resealing that would overrun `room` or the contact's daily budget is
/// rolled back to before it.
fn resend_one(
    q: &impl Queries,
    device: &DeviceKeys,
    candidate: &Candidate,
    room: u32,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Resend> {
    let contact = candidate.contact;
    let used = send::resend_budget_used(q, contact, now)?;
    if used >= MAX_RESENT {
        return Ok(Resend::Skipped);
    }
    q.conn()
        .execute_batch("SAVEPOINT auto_resend")
        .map_err(map_err)?;
    let (packets, change) = match send::reseal_failed(q, device, candidate.row_id, true, now, rng) {
        Ok(sealed) => sealed,
        Err(CoreError::NoSession | CoreError::StaleCard | CoreError::NothingToRetry) => {
            return Ok(Resend::Skipped);
        }
        Err(e) => return Err(e),
    };
    let count = u32::try_from(packets.len()).unwrap_or(u32::MAX);
    if count > room || used.saturating_add(count) > MAX_RESENT {
        q.conn()
            .execute_batch("ROLLBACK TO auto_resend")
            .map_err(map_err)?;
        return Ok(if count > room {
            Resend::PassFull
        } else {
            Resend::Skipped
        });
    }
    send::spend_resend_budget(q, contact, now, count)?;
    let attempt: i64 = q
        .conn()
        .query_row(
            "UPDATE messages SET auto_resends = auto_resends + 1, auto_resent_at = ?2 \
             WHERE id = ?1 RETURNING auto_resends",
            params![candidate.row_id, to_i64(now)],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    log(
        q,
        now,
        None,
        &TransparencyEvent::AutoResent {
            contact,
            attempt: u8::try_from(attempt).unwrap_or(u8::MAX),
        },
    )?;
    Ok(Resend::Sealed(count, change))
}

/// Prefix of the per-contact mark of a silence already logged: when the
/// contact was last heard of at the time (`note_silence`).
const META_SILENT: &str = "auto_resend_silent/";

fn silent_key(fp: Fingerprint) -> String {
    let hex: String = fp.0.iter().map(|b| format!("{b:02x}")).collect();
    format!("{META_SILENT}{hex}")
}

/// Whether `contact` is alive at `now` (`contact_alive`) and, when it is
/// not, logs `AutoResendStopped { Silent }` once per silence: the mark
/// keeps when the contact was last heard of (`last_heard`), and a silence
/// is a new one when that time moved since (a packet came, or the contact
/// was added again), whatever happened to its messages in between.
/// Returns `(alive, logged)`.
fn note_silence(q: &impl Queries, contact: Fingerprint, now: u64) -> Result<(bool, bool)> {
    let Some(heard) = last_heard(q, contact)? else {
        return Ok((false, false));
    };
    if alive_at(heard, now) {
        return Ok((true, false));
    }
    let key = silent_key(contact);
    if q.get_meta::<u64>(&key)? == Some(heard) {
        return Ok((false, false));
    }
    q.put_meta(&key, &heard)?;
    log_stop(q, contact, AutoResendStop::Silent, now)?;
    Ok((false, true))
}

fn log_stop(
    q: &impl Queries,
    contact: Fingerprint,
    reason: AutoResendStop,
    now: u64,
) -> Result<()> {
    log(
        q,
        now,
        None,
        &TransparencyEvent::AutoResendStopped { contact, reason },
    )
}
