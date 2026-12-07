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
//! guard (`contact_alive`) and the daily budget (`send::MAX_RESENT`); and
//! one budget for all contacts: `MAX_RESENT` packets per hour, stored, as
//! passes run on every full sync.
//!
//! An invitation not accepted goes again once the packets of its last
//! attempt expired past their ack grace (`invite_candidates`), under the
//! same message identifier (`requests::reinvite`): its recipient never
//! acks it before accepting, and drops a repeat in silence. Same cap and
//! daily budget, no silence guard (I never heard of that person).

use std::collections::HashMap;

use rand_core::CryptoRng;
use rusqlite::{OptionalExtension, params};

use super::attachment_jobs::{ResendReady, answer_asks, attachments_ready};
use super::log_limit::log_per_contact;
use super::send::{self, MAX_RESENT};
use super::{Core, delivery, requests};
use crate::attachment::NetKind;
use crate::identity::{DeviceKeys, Fingerprint};
use crate::packet::{ACK_GRACE_SECS, DEFAULT_TTL_SECS};
use crate::store::{Direction, MessageId, MessageStatus, Queries, arr, map_err, to_i64, to_u64};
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

/// SQL condition on my message aliased `m`, joined to its contact `c`, at
/// the time bound to `now` (a parameter, `"?1"`): nothing about the
/// message or its contact rules out an automatic resend. Not an ephemeral
/// due at `now`; sent since the contact was last added (`added_at`: what
/// failed before a removal stays as it was); the contact not blocked, and
/// the message sent since its last block or unblock (`contact_blocks.at`:
/// what failed before an unblock stays as it was). The contact being
/// known is the join.
fn open_message_sql(now: &str) -> String {
    format!(
        "(m.expire_at IS NULL OR m.expire_at > {now}) AND m.at >= c.added_at \
         AND NOT EXISTS (SELECT 1 FROM contact_blocks b \
         WHERE b.fp = m.contact_fp AND (b.blocked <> 0 OR b.at > m.at))"
    )
}

/// My sent messages that may go again automatically at `now`, oldest first
/// (`messages.at`, then `messages.id`): direction `Out`, to a contact still
/// known and not blocked, sent since its addition and its last unblock
/// (`open_message_sql`), not an ephemeral due at `now`, neither `Rescued`
/// (a rescue packet is a try in flight) nor `Received` nor `Uploading`
/// (never sealed yet), and either failed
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
             WHERE m.direction = ?3 AND m.status NOT IN (?4, ?5, ?8) AND {open}) \
             WHERE (status = ?2 AND failed) OR (lost AND NOT in_flight) \
             ORDER BY at, id",
            lost = lost_delivery_sql("?1"),
            open = open_message_sql("?1"),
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
                MessageStatus::Uploading as i64,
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

/// Whether the automatic pass may still send my message `message` again
/// once it failed at `now`: below its cap (`AUTO_RESEND_MAX`), nothing
/// about it or its contact rules it out (`open_message_sql`), and the
/// contact alive (`contact_alive`). While it may, no failure notice is
/// given (`delivery::recompute_failed`): the user is told once, when the
/// app stops trying. Its deliveries are not looked at (only the sending
/// device holds contact deliveries, and only those fail a message).
pub(super) fn will_resend(q: &impl Queries, message: MessageId, now: u64) -> Result<bool> {
    let contact: Option<Vec<u8>> = q
        .conn()
        .query_row(
            &format!(
                "SELECT m.contact_fp FROM messages m JOIN contacts c ON c.fp = m.contact_fp \
                 WHERE m.message_id = ?2 AND m.direction = ?3 AND m.auto_resends < ?4 \
                 AND {open}",
                open = open_message_sql("?1"),
            ),
            params![
                to_i64(now),
                message.0.as_slice(),
                Direction::Out as i64,
                i64::from(AUTO_RESEND_MAX),
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    match contact {
        Some(fp) => contact_alive(q, Fingerprint(arr(fp)?), now),
        None => Ok(false),
    }
}

/// An invitation that may go again (`invite_candidates`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InviteCandidate {
    pub contact: Fingerprint,
    /// The identifier its every attempt carries (`invites.message_id`).
    pub message_id: MessageId,
}

/// My invitations that may go again automatically at `now`, oldest
/// attempt first (`invites.at`): not accepted, sent last by this device
/// (`message_id` set: another device that invited later resends its own),
/// below the cap (`AUTO_RESEND_MAX`), the packets of the last attempt
/// expired past the nodes' ack grace (`at + DEFAULT_TTL_SECS +
/// ACK_GRACE_SECS <= now`), to a contact still known and not blocked, the
/// last attempt made since the contact was last added and since its last
/// block or unblock (as `open_message_sql` for a message). A capped
/// invitation is not listed: it shows unanswered and waits for a manual
/// `invite`.
pub(super) fn invite_candidates(q: &impl Queries, now: u64) -> Result<Vec<InviteCandidate>> {
    let mut stmt = q
        .conn()
        .prepare(
            "SELECT i.fp, i.message_id FROM invites i JOIN contacts c ON c.fp = i.fp \
             WHERE i.accepted_at IS NULL AND i.message_id IS NOT NULL \
             AND i.auto_resends < ?1 AND i.at + ?2 <= ?3 AND i.at >= c.added_at \
             AND NOT EXISTS (SELECT 1 FROM contact_blocks b \
             WHERE b.fp = i.fp AND (b.blocked <> 0 OR b.at > i.at)) \
             ORDER BY i.at, i.fp",
        )
        .map_err(map_err)?;
    let rows = stmt
        .query_map(
            params![
                i64::from(AUTO_RESEND_MAX),
                to_i64(DEFAULT_TTL_SECS + ACK_GRACE_SECS),
                to_i64(now),
            ],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
        )
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;
    rows.into_iter()
        .map(|(fp, id)| {
            Ok(InviteCandidate {
                contact: Fingerprint(arr(fp)?),
                message_id: MessageId(arr(id)?),
            })
        })
        .collect()
}

/// Whether the contact `fp` sent me anything recently enough for an
/// automatic resend at `now`: its last authenticated packet, message or
/// ack (`contacts.last_heard`, kept whatever becomes of its sessions), or
/// its addition when later (`contacts.added_at`: a contact that has not
/// answered yet gets its 30 days too), is less than `CONTACT_SILENCE_SECS`
/// old. An unknown contact is not.
pub(super) fn contact_alive(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<bool> {
    Ok(last_heard(q, fp)?.is_some_and(|h| h.saturating_add(CONTACT_SILENCE_SECS) > now))
}

/// When I last heard of the contact `fp`: its last authenticated packet,
/// or its addition when later (`contact_alive`). `None` for an unknown
/// contact.
fn last_heard(q: &impl Queries, fp: Fingerprint) -> Result<Option<u64>> {
    let heard: Option<i64> = q
        .conn()
        .query_row(
            "SELECT max(added_at, last_heard) FROM contacts WHERE fp = ?1",
            params![fp.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    Ok(heard.map(to_u64))
}

/// What one automatic pass did (`Core::send_auto_resends`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoResendReport {
    /// Messages sealed again.
    pub messages: u32,
    /// Invitations sealed again.
    pub invites: u32,
    /// Stops noted (`AutoResendStopped`): a message at its cap, failed or
    /// lost (once per cycle, `auto_stopped_at`), or a contact fallen silent
    /// (once per silence). Each counts here even when the log groups it
    /// with others of the hour (`log_auto`).
    pub stopped: u32,
    /// Attachments planned to upload again before their message goes
    /// again, or to answer an ask (`attachment_jobs::plan_reupload`).
    pub reuploads: u32,
}

/// The turn of one candidate in the pass (`within_budget`).
enum Resend<T> {
    /// Sealed again: what the resealing returned.
    Sealed(T),
    /// Left as it was: no device to seal for, or the contact's daily
    /// budget would be overrun.
    Skipped,
    /// Left as it was, its counter untouched: an attachment of it uploads
    /// again, or waits to (`attachments_ready`). `planned` re-uploads were
    /// planned for it.
    Uploading { planned: u32 },
    /// The hourly budget of the passes (`hourly_budget_used`) would be
    /// overrun: the pass ends here.
    PassFull,
}

impl Core {
    /// First, in one transaction, the "Demander à nouveau" asks owed get
    /// their answer, or an upload again planned on `net` under the same
    /// guards and budget as a resend's (`attachment_jobs::answer_asks`;
    /// `reuploads` counts those plans too): an ask is not a resend, no
    /// message goes again for it.
    ///
    /// Then sends again, without the user touching Retry, my messages that
    /// no device of their contact confirmed (`message_candidates`), oldest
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
    /// 3. A message with attachments (spec partie B, "Renvoi des médias";
    ///    `attachment_jobs::attachments_ready`): each attachment not fresh
    ///    (`Uploaded`, every chunk on 2 holders keeping it more than a day)
    ///    is planned to upload again on `net`, under the media guards (Low
    ///    Data Mode, Wi-Fi above 20 MiB, 500 MiB a day); while one uploads
    ///    again or waits to, the message is left as it was, its counter
    ///    untouched (`reuploads` counts the plans), and the pass after the
    ///    upload seals it: each re-upload precedes one counted resend. One
    ///    whose prepared file is gone loses its holders and the message
    ///    goes at once ("plus disponible" for the recipient).
    /// 4. Once the passes sealed `MAX_RESENT` packets within the hour, all
    ///    contacts together (`hourly_budget_used`, stored: back-to-back
    ///    syncs share it), the pass stops: a resealing that would go past
    ///    them is undone and ends the pass.
    /// 5. The contact's daily budget (`MAX_RESENT` packets, shared with
    ///    `send::resend_unreceived`) is never overrun: a message that would
    ///    is left as it was.
    /// 6. Its failed and lost deliveries are sealed again
    ///    (`send::reseal_failed`), same message identifier, envelope dated
    ///    `now`; with no device to seal for (`NoSession`, `StaleCard`) it
    ///    is left as it was.
    /// 7. Its packets are spent from both budgets, its counter goes up
    ///    (`auto_resends`, `auto_resent_at` = `now`) and `AutoResent` is
    ///    logged. Every event of the pass is logged per contact and hour
    ///    (`log_auto`, spec B5).
    ///
    /// The counter is untouched by every step but the last.
    ///
    /// Then, unless the pass is full, my invitations not accepted
    /// (`invite_candidates`), oldest first, each in its own transaction,
    /// under the same hourly and daily budgets (steps 4 and 5): sealed again
    /// under their message identifier (`requests::reinvite`, my card
    /// refreshed once before), their counter up (`invites.auto_resends`,
    /// `auto_resent_at`) and `AutoReinvited` logged with their attempt. A
    /// capped invitation is not listed, and no stop is logged for it: it
    /// shows unanswered, a manual `invite` starts a new cycle.
    ///
    /// Returns what was done. To be called by the synchronisation.
    pub fn send_auto_resends(
        &mut self,
        now: u64,
        net: NetKind,
        rng: &mut impl CryptoRng,
    ) -> Result<AutoResendReport> {
        self.ensure_active()?;
        let mut report = AutoResendReport::default();
        let Core { store, device, .. } = self;
        report.reuploads += store.transaction(|tx| answer_asks(tx, device, Some(net), now, rng))?;
        let mut alive: HashMap<Fingerprint, bool> = HashMap::new();
        let mut full = false;
        for candidate in message_candidates(&self.store, now)? {
            let contact = candidate.contact;
            if candidate.capped {
                let (failed, logged) = self.store.transaction(|tx| {
                    let failed = send::fail_lost(tx, candidate.row_id, now)?;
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
                    Ok((failed, first))
                })?;
                if logged {
                    report.stopped += 1;
                }
                self.settle(failed);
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
                // Not sent again: a lost one gets its Retry and its notice.
                let failed = self
                    .store
                    .transaction(|tx| send::fail_lost(tx, candidate.row_id, now))?;
                self.settle(failed);
                continue;
            }
            let Core { store, device, .. } = self;
            match store.transaction(|tx| resend_one(tx, device, &candidate, net, now, rng))? {
                Resend::Sealed(change) => {
                    report.messages += 1;
                    self.note_changes([change]);
                }
                Resend::Skipped => {}
                Resend::Uploading { planned } => report.reuploads += planned,
                Resend::PassFull => {
                    full = true;
                    break;
                }
            }
        }
        if full {
            return Ok(report);
        }
        let invites = invite_candidates(&self.store, now)?;
        if invites.is_empty() {
            return Ok(report);
        }
        // The card `reinvite` seals is the stored one: refreshed here, as
        // `invite` signs it (a locked root keeps the one stored).
        match self.current_card() {
            Ok(_) | Err(CoreError::RootLocked | CoreError::NotAdmin) => {}
            Err(e) => return Err(e),
        }
        for candidate in invites {
            let Core { store, device, .. } = self;
            match store.transaction(|tx| reinvite_one(tx, device, candidate, now, rng))? {
                Resend::Sealed(..) => {
                    report.invites += 1;
                }
                Resend::Skipped | Resend::Uploading { .. } => {}
                Resend::PassFull => break,
            }
        }
        Ok(report)
    }
}

/// Meta key of the hourly budget of the automatic passes, all
/// contacts together: `(start of the hour, packets sealed since)`.
const META_HOURLY_BUDGET: &str = "auto_resend_hour";

/// Length of the window of the hourly budget (`hourly_budget_used`).
const BUDGET_HOUR_SECS: u64 = 3_600;

/// Packets the automatic passes sealed, all contacts together, in the hour
/// that holds `now`, out of `MAX_RESENT` (spec pièces jointes, partie A,
/// smoothing: passes run on every full sync, so the cap is stored, not
/// per pass). The hour starts with the first packet sealed after the last
/// one ended; a clock moved back starts a new one.
fn hourly_budget_used(q: &impl Queries, now: u64) -> Result<u32> {
    Ok(current_hour(q, now)?.map_or(0, |(_, used)| used))
}

/// The hourly budget's window holding `now`, if one is open.
fn current_hour(q: &impl Queries, now: u64) -> Result<Option<(u64, u32)>> {
    Ok(q.get_meta::<(u64, u32)>(META_HOURLY_BUDGET)?
        .filter(|(start, _)| *start <= now && now < start.saturating_add(BUDGET_HOUR_SECS)))
}

/// Counts `packets` more sealed by the automatic passes at `now`
/// (`hourly_budget_used`), opening a new hour when none holds `now`.
fn spend_hourly_budget(q: &impl Queries, now: u64, packets: u32) -> Result<()> {
    let (start, used) = current_hour(q, now)?.unwrap_or((now, 0));
    q.put_meta(META_HOURLY_BUDGET, &(start, used.saturating_add(packets)))
}

/// Runs `reseal` for `contact` in the caller's transaction and keeps it
/// only when its packets fit both what is left of the hourly budget of
/// the passes (`hourly_budget_used`) and the contact's daily budget
/// (`MAX_RESENT` each, both spent here): otherwise it is rolled back to
/// before it. `reseal` returns how many packets it sealed and its result,
/// `None` when it sealed nothing (rolled back too). With the hourly budget
/// spent the pass is full; a contact whose daily budget is spent is
/// skipped; neither runs `reseal`.
fn within_budget<T>(
    q: &impl Queries,
    contact: Fingerprint,
    now: u64,
    reseal: impl FnOnce() -> Result<Option<(u32, T)>>,
) -> Result<Resend<T>> {
    let room = MAX_RESENT.saturating_sub(hourly_budget_used(q, now)?);
    if room == 0 {
        return Ok(Resend::PassFull);
    }
    let used = send::resend_budget_used(q, contact, now)?;
    if used >= MAX_RESENT {
        return Ok(Resend::Skipped);
    }
    q.conn()
        .execute_batch("SAVEPOINT auto_resend")
        .map_err(map_err)?;
    let rollback = || {
        q.conn()
            .execute_batch("ROLLBACK TO auto_resend")
            .map_err(map_err)
    };
    let Some((count, out)) = reseal()? else {
        rollback()?;
        return Ok(Resend::Skipped);
    };
    if count > room || used.saturating_add(count) > MAX_RESENT {
        rollback()?;
        return Ok(if count > room {
            Resend::PassFull
        } else {
            Resend::Skipped
        });
    }
    send::spend_resend_budget(q, contact, now, count)?;
    spend_hourly_budget(q, now, count)?;
    Ok(Resend::Sealed(out))
}

fn packet_count<T>(packets: &[T]) -> u32 {
    u32::try_from(packets.len()).unwrap_or(u32::MAX)
}

/// Steps 4 and 5 of `Core::send_auto_resends` for the invitation
/// `candidate` (`within_budget`), then its counter and `AutoReinvited`, in
/// the caller's transaction. With nothing to seal (`requests::reinvite`
/// empty, `StaleCard`, `TooLarge`) it is left as it was.
fn reinvite_one(
    q: &impl Queries,
    device: &DeviceKeys,
    candidate: InviteCandidate,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Resend<()>> {
    let contact = candidate.contact;
    // Every packet counts against the contact's budget and the pass's,
    // the copy for my other devices (`SyncInvite`) included: it is sealed
    // and deposited like the others.
    let resent = within_budget(q, contact, now, || {
        match requests::reinvite(q, device, contact, candidate.message_id, now, rng) {
            Ok(packets) if packets.is_empty() => Ok(None),
            Ok(packets) => Ok(Some((packet_count(&packets), ()))),
            Err(CoreError::StaleCard | CoreError::TooLarge) => Ok(None),
            Err(e) => Err(e),
        }
    })?;
    if matches!(resent, Resend::Sealed(..)) {
        let attempt: i64 = q
            .conn()
            .query_row(
                "UPDATE invites SET auto_resends = auto_resends + 1, auto_resent_at = ?2 \
                 WHERE fp = ?1 RETURNING auto_resends",
                params![contact.0.as_slice(), to_i64(now)],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        let attempt = u8::try_from(attempt).unwrap_or(u8::MAX);
        log_auto(
            q,
            contact,
            &TransparencyEvent::AutoReinvited { contact, attempt },
            now,
        )?;
    }
    Ok(resent)
}

/// Steps 3 to 7 of `Core::send_auto_resends` for `candidate`, in the
/// caller's transaction (`within_budget`), its attachments first (step 3,
/// `attachments_ready` on `net`: what it plans is kept whatever follows),
/// once `send::check_resealable` found a device to seal for (otherwise it
/// is skipped, nothing planned nor charged). A
/// resealing that would overrun the hourly budget of the passes or the
/// contact's daily budget is rolled back to before it.
fn resend_one(
    q: &impl Queries,
    device: &DeviceKeys,
    candidate: &Candidate,
    net: NetKind,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Resend<delivery::Change>> {
    let contact = candidate.contact;
    // Nothing planned nor charged for a message that cannot leave.
    match send::check_resealable(q, candidate.row_id, true, now) {
        Ok(()) => {}
        Err(CoreError::NoSession | CoreError::StaleCard | CoreError::NothingToRetry) => {
            return Ok(Resend::Skipped);
        }
        Err(e) => return Err(e),
    }
    if let ResendReady::Waiting { planned } = attachments_ready(q, candidate.row_id, net, now)? {
        return Ok(Resend::Uploading { planned });
    }
    let resent = within_budget(q, contact, now, || {
        match send::reseal_failed(q, device, candidate.row_id, true, now, rng) {
            Ok((packets, change)) => Ok(Some((packet_count(&packets), change))),
            Err(CoreError::NoSession | CoreError::StaleCard | CoreError::NothingToRetry) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    })?;
    if matches!(resent, Resend::Sealed(..)) {
        let attempt: i64 = q
            .conn()
            .query_row(
                "UPDATE messages SET auto_resends = auto_resends + 1, auto_resent_at = ?2 \
                 WHERE id = ?1 RETURNING auto_resends",
                params![candidate.row_id, to_i64(now)],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        let attempt = u8::try_from(attempt).unwrap_or(u8::MAX);
        log_auto(
            q,
            contact,
            &TransparencyEvent::AutoResent { contact, attempt },
            now,
        )?;
    }
    Ok(resent)
}

/// Logs `event`, an automatic resend to `contact` or its stop, at most
/// once per contact, type and hour (`log_per_contact`, spec B5).
fn log_auto(
    q: &impl Queries,
    contact: Fingerprint,
    event: &TransparencyEvent,
    now: u64,
) -> Result<()> {
    log_per_contact(q, contact, event, now)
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
    if contact_alive(q, contact, now)? {
        return Ok((true, false));
    }
    let Some(heard) = last_heard(q, contact)? else {
        return Ok((false, false));
    };
    let key = silent_key(contact);
    if q.get_meta::<u64>(&key)? == Some(heard) {
        return Ok((false, false));
    }
    q.put_meta(&key, &heard)?;
    log_stop(q, contact, AutoResendStop::Silent, now)?;
    Ok((false, true))
}

/// Logs `AutoResendStopped` for `contact` (`reason`), per contact and hour
/// (`log_auto`).
pub(super) fn log_stop(
    q: &impl Queries,
    contact: Fingerprint,
    reason: AutoResendStop,
    now: u64,
) -> Result<()> {
    log_auto(
        q,
        contact,
        &TransparencyEvent::AutoResendStopped { contact, reason },
        now,
    )
}
