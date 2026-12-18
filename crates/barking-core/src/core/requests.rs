//! Contact requests: storage of the requests received from unknown senders,
//! of the first packets held until a request is accepted, of the refusals
//! and of the invites I sent. This module is SQL only (simple per-table
//! access); the behavior (invite, receive, accept, refuse) builds on it.
//!
//! A request is keyed by the sender's fingerprint. A held first packet
//! (`pending_initials`) is attached to a request (`fp` set) or, while its
//! sender's card is not known yet, to the queue of unknown senders (`fp`
//! NULL, keyed by the initial message's identity key `ik`). Every held
//! packet was authenticated on arrival as sealed by the device its Initial
//! names (`sealer`), and keeps the responder state of that opening, never a
//! key packet (spec §5.5). When a limit is reached the new item is
//! dropped, except a new sender's invitation in a full list of requests,
//! which takes the place of the oldest request never opened (spec B8).

use rand_core::CryptoRng;
use rusqlite::{OptionalExtension, params};
use zeroize::{Zeroize, Zeroizing};

use super::auto_resend::AUTO_RESEND_MAX;
use super::exclusion;
use super::log_limit::{LogLimiter, log_limited, log_per_contact};
use super::receive::{
    HeldResponder, PrekeySource, R_BAD_CONTENT, R_HANDSHAKE, R_PENDING_REQUEST, R_REQUEST_FORGED,
    R_STAMP, R_UNEXPECTED, R_UNKNOWN_SENDER, R_UNREADABLE, REPLAY_TRANSPORT, Rx, RxClock, RxOut,
    quarantine, rx_packet, trial_open,
};
use super::send::{SealTime, Sealed, Target, refuse_if_stale, seal_for, seal_split};
use super::{
    Core, MAX_AGE_SECS, ReceiveOutcome, contacts, delivery, load_card, log, rescue, session_id,
    sync,
};
use crate::contact::ContactCard;
use crate::content::{self, ExtContent, MAX_REPLAYED, RescuedMessage};
use crate::envelope::{self, Body, Envelope};
use crate::handshake::pqxdh::InitialMessage;
use crate::identity::{DeviceId, DeviceKeys, DevicePublic, Fingerprint, safety_number};
use crate::packet::{ACK_GRACE_SECS, DEFAULT_TTL_SECS, Packet, PacketId};
use crate::ratchet::RatchetMessage;
use crate::store::{ContactRow, HeldRow, MessageId, Queries, arr, map_err, to_i64, to_u64};
use crate::transparency::{RequestResolution, SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

/// Requests kept at most (visible or hidden); a new sender beyond it takes
/// the place of the oldest never opened, or is dropped (spec B8).
pub(super) const MAX_PENDING_REQUESTS: u32 = 50;
/// First packets kept at most for one request; a new one beyond it is dropped.
pub(super) const MAX_PACKETS_PER_REQUEST: u32 = 4;
/// First packets kept at most in the queue of unknown senders.
pub(super) const MAX_UNKNOWN_INITIALS: u32 = 16;
/// Invites kept at most while their card has not arrived (spec,
/// "Tailles"), apart from `MAX_UNKNOWN_INITIALS`: unknown senders' messages
/// cannot crowd them out. Full, the oldest leaves for a new one; one
/// identity key holds one at most (`hold_until_card`).
pub(super) const MAX_AWAITING_CARD: u32 = 16;
/// How long a first packet of an unknown sender is held.
pub(super) const UNKNOWN_RETENTION_SECS: u64 = MAX_AGE_SECS;
/// How long a request is kept without a new invite or message.
pub(super) const REQUEST_RETENTION_SECS: u64 = 30 * 86_400;
/// How long a refusal is remembered.
pub(super) const REFUSAL_RETENTION_SECS: u64 = MAX_AGE_SECS;
/// How long the identifiers of the invitations held at a refusal are
/// remembered (`refused_invites`): their sender may resend each one
/// automatically, under the same identifier and dated after the refusal,
/// up to `AUTO_RESEND_MAX` times, each once the last attempt's packets
/// expired past their ack grace, and the last one may still arrive as
/// late as an envelope is accepted (`MAX_AGE_SECS`). 32 days from the
/// refusal, which came after the first attempt.
pub(super) const REFUSED_INVITE_RETENTION_SECS: u64 =
    AUTO_RESEND_MAX as u64 * (DEFAULT_TTL_SECS + ACK_GRACE_SECS) + MAX_AGE_SECS;
/// Minimum delay between two invites to the same person.
pub(super) const INVITE_INTERVAL_SECS: u64 = 86_400;
/// Minimum delay between two notifications for the same request.
pub(super) const NOTIFY_INTERVAL_SECS: u64 = 86_400;
/// Fixed reason logged (grouped) when held packets could not be replayed
/// after the transaction that resolved their sender was committed.
pub(super) const R_REPLAY_FAILED: &str = "held packet replay failed";

/// A pending contact request, as shown to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactRequest {
    pub fingerprint: Fingerprint,
    pub display_name: String,
    pub first_seen: u64,
    pub last_seen: u64,
    /// Invites received from this sender.
    pub invite_count: u32,
    /// First packets held for this sender that are messages (not invites).
    pub pending_messages: u32,
    /// Hidden by the user on this device.
    pub hidden: bool,
    /// Not shown to the user yet.
    pub unseen: bool,
    /// The request came (at least once) through a rescue copy (spec §7.6).
    pub via_rescue: bool,
    /// Rescued messages held for this sender, unread until accepted.
    pub held: u32,
}

/// State of the invite I sent to a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteState {
    /// No invite sent.
    None,
    /// Invite sent at `at`, no answer yet.
    Sent { at: u64 },
    /// Invite sent at `at` that was refused or got no answer.
    Unanswered { at: u64 },
    /// The invite was accepted: `at` is when I first learned it (an ack of
    /// an invite, `REQUEST_ACCEPTED` or any message from the contact).
    Accepted { at: u64 },
}

/// Whether a contact I added still needs my invitation (ruling R55),
/// recorded at the add on this device. A contact who invited me, whose
/// invitation I accepted, or who was a contact before this version has no
/// record: `NoneNeeded`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteOutcome {
    /// None needed: they invited me, I accepted theirs, nothing was
    /// recorded, or something came from them since.
    NoneNeeded,
    /// I added them and my invitation went (from this device or another).
    Sent,
    /// I added them and no invitation went: it failed, or was never sent.
    NotSent,
}

/// Prefix of the per-contact invitation outcome recorded at the add: `true`
/// once an invitation went, `false` until then.
const META_INVITE_OUTCOME: &str = "invite_outcome/";

/// The `meta` key of `fp`'s invitation outcome.
pub(super) fn invite_outcome_key(fp: Fingerprint) -> String {
    let hex: String = fp.0.iter().map(|b| format!("{b:02x}")).collect();
    format!("{META_INVITE_OUTCOME}{hex}")
}

/// Records, at the add of `fp`, that it needs my invitation (none went yet).
pub(super) fn record_invite_needed(q: &impl Queries, fp: Fingerprint) -> Result<()> {
    q.put_meta(&invite_outcome_key(fp), &false)
}

/// What a full list of requests did to new senders since the user last
/// opened the Invitations screen (spec B8): requests never opened removed to
/// make room, and invitations ignored for lack of room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestOverflow {
    pub evicted: u32,
    pub ignored: u32,
}

/// `meta` keys of the two counts of `RequestOverflow` (`u32`).
const META_REQUESTS_EVICTED: &str = "requests_evicted";
const META_REQUESTS_IGNORED: &str = "requests_ignored";

/// A `contact_requests` row, with the card bytes and the device-local
/// `last_notified` that `ContactRequest` does not expose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RequestRow {
    pub fp: Fingerprint,
    pub card: Vec<u8>,
    pub display_name: String,
    pub first_seen: u64,
    pub last_seen: u64,
    pub invite_count: u32,
    pub hidden: bool,
    pub unseen: bool,
    pub last_notified: Option<u64>,
}

/// A held first packet (`pending_initials` row). `fp` is `None` while it
/// waits in the queue of unknown senders; `session_id` is that of the
/// session its Initial opens; `message_id` that of its content, read on
/// arrival; `invite` marks the packet of an invite rather than a message;
/// `sealer` is the device it was authenticated as; `state` its
/// `HeldResponder` (postcard), from which the replay opens it. Does not
/// derive `Debug`, and erases `state` on drop: it holds session secrets.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct PendingInitial {
    pub packet_id: PacketId,
    pub ik: [u8; 32],
    pub fp: Option<Fingerprint>,
    pub session_id: [u8; 16],
    pub message_id: MessageId,
    pub bytes: Vec<u8>,
    pub received_at: u64,
    pub invite: bool,
    pub sealer: DeviceId,
    pub state: Vec<u8>,
    /// An invite whose card has not arrived yet: the hash it announced
    /// (spec, "Tailles"). It waits in the queue of unknown senders.
    pub card_hash: Option<[u8; 32]>,
    /// The packet's own proof (`envelope::Proof`, postcard), verified on
    /// arrival: an invitation keeps its frank with its request (anti-abuse
    /// spec §4.2).
    pub proof: Option<Vec<u8>>,
}

impl core::fmt::Debug for PendingInitial {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PendingInitial")
            .field("packet_id", &self.packet_id)
            .field("fp", &self.fp)
            .field("message_id", &self.message_id)
            .field("received_at", &self.received_at)
            .field("invite", &self.invite)
            .field("sealer", &self.sealer)
            .field("awaits_card", &self.card_hash.is_some())
            .finish_non_exhaustive()
    }
}

impl Drop for PendingInitial {
    fn drop(&mut self) {
        self.state.zeroize();
    }
}

/// An `invites` row: when I last invited, and when it was accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InviteRow {
    pub at: u64,
    pub accepted_at: Option<u64>,
    /// Message identifier of the invitation this device sent last, kept
    /// by its automatic resends (`reinvite`); `None` once another of my
    /// devices invited later (`apply_sync_invite`): that device resends.
    pub message_id: Option<MessageId>,
    /// Automatic resends of that invitation (`AUTO_RESEND_MAX`), back to
    /// 0 on a manual `invite`.
    pub auto_resends: u8,
}

const REQUEST_COLUMNS: &str =
    "fp, card, display_name, first_seen, last_seen, invite_count, hidden, unseen, last_notified";

fn request_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(RequestRaw, Option<i64>)> {
    Ok((
        (
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
            r.get(6)?,
            r.get(7)?,
        ),
        r.get(8)?,
    ))
}

type RequestRaw = (Vec<u8>, Vec<u8>, String, i64, i64, i64, bool, bool);

fn into_request((raw, notified): (RequestRaw, Option<i64>)) -> Result<RequestRow> {
    let (fp, card, display_name, first_seen, last_seen, count, hidden, unseen) = raw;
    Ok(RequestRow {
        fp: Fingerprint(arr(fp)?),
        card,
        display_name,
        first_seen: to_u64(first_seen),
        last_seen: to_u64(last_seen),
        invite_count: u32::try_from(count).unwrap_or(u32::MAX),
        hidden,
        unseen,
        last_notified: notified.map(to_u64),
    })
}

/// The request of `fp`, if any.
pub(super) fn get_request(q: &impl Queries, fp: Fingerprint) -> Result<Option<RequestRow>> {
    q.conn()
        .query_row(
            &format!("SELECT {REQUEST_COLUMNS} FROM contact_requests WHERE fp = ?1"),
            params![fp.0.as_slice()],
            request_row,
        )
        .optional()
        .map_err(map_err)?
        .map(into_request)
        .transpose()
}

/// Inserts the request, or replaces every column of the existing one.
pub(super) fn upsert_request(q: &impl Queries, row: &RequestRow) -> Result<()> {
    q.conn()
        .execute(
            &format!(
                "INSERT INTO contact_requests ({REQUEST_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(fp) DO UPDATE SET
                    card = excluded.card, display_name = excluded.display_name,
                    first_seen = excluded.first_seen, last_seen = excluded.last_seen,
                    invite_count = excluded.invite_count, hidden = excluded.hidden,
                    unseen = excluded.unseen, last_notified = excluded.last_notified"
            ),
            params![
                row.fp.0.as_slice(),
                row.card,
                row.display_name,
                to_i64(row.first_seen),
                to_i64(row.last_seen),
                i64::from(row.invite_count),
                row.hidden,
                row.unseen,
                row.last_notified.map(to_i64),
            ],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Whether the request of `fp` came (at least once) through a rescue copy
/// (spec §7.6). No request: `false`.
pub(super) fn request_via_rescue(q: &impl Queries, fp: Fingerprint) -> Result<bool> {
    let via = q
        .conn()
        .query_row(
            "SELECT via_rescue FROM contact_requests WHERE fp = ?1",
            params![fp.0.as_slice()],
            |r| r.get::<_, bool>(0),
        )
        .optional()
        .map_err(map_err)?;
    Ok(via.unwrap_or(false))
}

/// Deletes the request of `fp` and the first packets held for it, together.
/// Returns whether a request existed.
pub(super) fn delete_request(q: &impl Queries, fp: Fingerprint) -> Result<bool> {
    q.conn()
        .execute(
            "DELETE FROM pending_initials WHERE fp = ?1",
            params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    let n = q
        .conn()
        .execute(
            "DELETE FROM contact_requests WHERE fp = ?1",
            params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(n > 0)
}

/// Removes the request row of `fp` only: its held packets stay, attached by
/// `fp`, to be replayed. Returns whether a request existed.
pub(super) fn delete_request_row(q: &impl Queries, fp: Fingerprint) -> Result<bool> {
    let n = q
        .conn()
        .execute(
            "DELETE FROM contact_requests WHERE fp = ?1",
            params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(n > 0)
}

/// Closes the request of `fp`, if there is one (`how`, logged); its held
/// packets stay, to be replayed (`replay_pending`). `fp` is a contact by
/// now: the rescued messages held for it that a device of its card sealed
/// go to its conversation (`rescue::record_held`), the others are dropped.
/// Returns whether a request existed.
pub(super) fn resolve_request(
    q: &impl Queries,
    fp: Fingerprint,
    how: RequestResolution,
    now: u64,
) -> Result<bool> {
    match q.get_contact(fp)? {
        Some(contact) => {
            rescue::record_held(q, fp, &load_card(&contact.card)?, now)?;
        }
        None => q.drop_held(fp)?,
    }
    if !delete_request_row(q, fp)? {
        return Ok(false);
    }
    log(
        q,
        now,
        None,
        &TransparencyEvent::ContactRequestResolved { contact: fp, how },
    )?;
    Ok(true)
}

/// Closes the pending request of `fp` for good (`how`, logged), together
/// with the packets held for it and those of its devices waiting in the
/// queue of unknown senders: nothing of it is replayed, nor comes back
/// (`drop_rows_for_good`). The rescued messages held for it go too, never
/// shown. Returns whether a request existed.
pub(super) fn close_request(
    q: &impl Queries,
    fp: Fingerprint,
    how: RequestResolution,
    now: u64,
) -> Result<bool> {
    q.drop_held(fp)?;
    let Some(row) = get_request(q, fp)? else {
        return Ok(false);
    };
    drop_rows_for_good(q, "fp = ?1", &[&fp.0.as_slice()], now)?;
    if let Ok(card) = load_card(&row.card) {
        drop_queued_of_card(q, &card, now)?;
    }
    delete_request(q, fp)?;
    log(
        q,
        now,
        None,
        &TransparencyEvent::ContactRequestResolved { contact: fp, how },
    )?;
    Ok(true)
}

/// Drops for good (`drop_rows_for_good`) the packets of the queue of
/// unknown senders sealed by one of the devices `card` lists: the full
/// device (`sealer`, authenticated on arrival), never its X25519 key alone,
/// which a card may list for anyone (spec B4, F48).
fn drop_queued_of_card(q: &impl Queries, card: &ContactCard, now: u64) -> Result<()> {
    for c in &card.devices.certs {
        let (dh, id) = (c.device.dh, c.device.id());
        drop_rows_for_good(
            q,
            "ik = ?1 AND sealer = ?2 AND fp IS NULL",
            &[&dh.as_slice(), &id.0.as_slice()],
            now,
        )?;
    }
    Ok(())
}

/// `drop_for_good` of the held rows that `filter` selects (`args` are its
/// parameters), read tolerantly: only the packet id is needed, to mark it
/// seen, and a row that cannot be read back is deleted with the others
/// instead of failing the caller (a purge in `Core::open` would otherwise
/// fail on every launch).
fn drop_rows_for_good(
    q: &impl Queries,
    filter: &str,
    args: &[&dyn rusqlite::ToSql],
    now: u64,
) -> Result<()> {
    let seen: Vec<Vec<u8>> = {
        let mut stmt = q
            .conn()
            .prepare(&format!(
                "SELECT packet_id FROM pending_initials WHERE {filter}
                   AND typeof(packet_id) = 'blob' AND length(packet_id) = 16"
            ))
            .map_err(map_err)?;
        let rows = stmt
            .query_map(args, |r| r.get::<_, Vec<u8>>(0))
            .map_err(map_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(map_err)?
    };
    for id in seen {
        q.mark_seen(PacketId(arr(id)?), now)?;
    }
    q.conn()
        .execute(
            &format!("DELETE FROM pending_initials WHERE {filter}"),
            args,
        )
        .map_err(map_err)?;
    Ok(())
}

/// Drops held first packets for good. Each authenticated on arrival, so it
/// is marked seen: never acked, the nodes keep it and it is fetched again,
/// as a duplicate, instead of landing in the queue of unknown senders (or
/// joining a later request of the same sender).
fn drop_for_good(
    q: &impl Queries,
    held: impl IntoIterator<Item = PendingInitial>,
    now: u64,
) -> Result<()> {
    for p in held {
        q.mark_seen(p.packet_id, now)?;
        delete_pending(q, p.packet_id)?;
    }
    Ok(())
}

/// Refuses `fp`: its request and packets are dropped, and the refusal is
/// dated `at` (never moved back), so that an invitation sealed before it is
/// dropped on arrival (spec §7.4). The identifiers of the invitations held
/// for it are kept (`refused_invites`, `REFUSED_INVITE_RETENTION_SECS`):
/// an automatic resend of one is dated after the refusal, and is dropped
/// by its identifier instead (spec pièces jointes, partie A).
fn refuse_in(q: &impl Queries, fp: Fingerprint, at: u64, now: u64) -> Result<()> {
    q.conn()
        .execute(
            "INSERT INTO refused_invites (fp, message_id, at) \
             SELECT fp, message_id, ?2 FROM pending_initials WHERE fp = ?1 AND invite <> 0 \
             ON CONFLICT(fp, message_id) DO UPDATE SET at = excluded.at",
            params![fp.0.as_slice(), to_i64(now)],
        )
        .map_err(map_err)?;
    close_request(q, fp, RequestResolution::Refused, now)?;
    let at = get_refusal(q, fp)?.map_or(at, |known| known.max(at));
    put_refusal(q, fp, at)
}

/// Applies a `SyncRefused { fp, at }` from one of my devices, as a refusal
/// here (last writer wins on the date). Returns whether anything changed.
pub(super) fn apply_sync_refused(
    q: &impl Queries,
    fp: Fingerprint,
    at: u64,
    now: u64,
) -> Result<bool> {
    let known = get_refusal(q, fp)?;
    let had_request = get_request(q, fp)?.is_some();
    if !had_request && known.is_some_and(|k| k >= at) {
        return Ok(false);
    }
    refuse_in(q, fp, at, now)?;
    Ok(true)
}

/// Periodic purge: requests with no new packet for `REQUEST_RETENTION_SECS`
/// (logged `Expired`, with their packets), packets of the queue of unknown
/// senders and refusals older than their retention, and packets held for a
/// fingerprint with no request (a contact's, after an acceptance or a new
/// device) older than `UNKNOWN_RETENTION_SECS` by arrival.
pub(super) fn purge_requests(q: &impl Queries, now: u64) -> Result<()> {
    let expired: Vec<Fingerprint> = {
        let mut stmt = q
            .conn()
            .prepare("SELECT fp FROM contact_requests WHERE last_seen + ?1 < ?2")
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![to_i64(REQUEST_RETENTION_SECS), to_i64(now)], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .map_err(map_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(Fingerprint(arr(row.map_err(map_err)?)?));
        }
        out
    };
    for fp in expired {
        close_request(q, fp, RequestResolution::Expired, now)?;
    }
    rescue::purge_copies(q, now)?;
    q.conn()
        .execute(
            "DELETE FROM pending_initials
             WHERE received_at + ?1 < ?2
               AND (fp IS NULL OR fp NOT IN (SELECT fp FROM contact_requests))",
            params![to_i64(UNKNOWN_RETENTION_SECS), to_i64(now)],
        )
        .map_err(map_err)?;
    q.conn()
        .execute(
            "DELETE FROM refused_requests WHERE at + ?1 < ?2",
            params![to_i64(REFUSAL_RETENTION_SECS), to_i64(now)],
        )
        .map_err(map_err)?;
    q.conn()
        .execute(
            "DELETE FROM refused_invites WHERE at + ?1 < ?2",
            params![to_i64(REFUSED_INVITE_RETENTION_SECS), to_i64(now)],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Attaches to `fp`, a contact, the packets of the queue of unknown senders
/// sealed by one of the devices its stored card lists (spec §7.3, step 3:
/// "the request and the queue of unknown senders for these keys"), to be
/// replayed with the request's. A device is its full `DeviceId` (`sealer`),
/// never its X25519 key alone (spec B4). The replay authenticates each
/// one; one that fails is quarantined and dropped. Returns how many were
/// attached.
pub(super) fn attach_queued_to_contact(q: &impl Queries, fp: Fingerprint) -> Result<usize> {
    let Some(contact) = q.get_contact(fp)? else {
        return Ok(0);
    };
    let card = load_card(&contact.card)?;
    let mut n = 0;
    for c in &card.devices.certs {
        n += q
            .conn()
            .execute(
                "UPDATE pending_initials SET fp = ?1
                 WHERE fp IS NULL AND ik = ?2 AND sealer = ?3",
                params![
                    fp.0.as_slice(),
                    c.device.dh.as_slice(),
                    c.device.id().0.as_slice()
                ],
            )
            .map_err(map_err)?;
    }
    Ok(n)
}

/// Contacts with first packets still held for them: a request resolved
/// (accepted, added here or on another of my devices) whose replay has not
/// run or was interrupted, or a known contact's new device (spec §7.7).
pub(super) fn held_for_contacts(q: &impl Queries) -> Result<Vec<Fingerprint>> {
    let mut stmt = q
        .conn()
        .prepare(
            "SELECT DISTINCT p.fp FROM pending_initials p
             JOIN contacts c ON c.fp = p.fp",
        )
        .map_err(map_err)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, Vec<u8>>(0))
        .map_err(map_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(Fingerprint(arr(row.map_err(map_err)?)?));
    }
    Ok(out)
}

/// Every request (hidden ones too), most recently seen first, with the
/// number of messages held for each.
pub(super) fn list_requests(q: &impl Queries) -> Result<Vec<ContactRequest>> {
    let mut stmt = q
        .conn()
        .prepare(
            "SELECT r.fp, r.display_name, r.first_seen, r.last_seen, r.invite_count,
                    r.hidden, r.unseen,
                    (SELECT count(*) FROM pending_initials p WHERE p.fp = r.fp AND p.invite = 0),
                    r.via_rescue,
                    (SELECT count(*) FROM rescue_held h WHERE h.fp = r.fp)
             FROM contact_requests r ORDER BY r.last_seen DESC, r.fp",
        )
        .map_err(map_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, bool>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, bool>(8)?,
                r.get::<_, i64>(9)?,
            ))
        })
        .map_err(map_err)?;
    let mut out = Vec::new();
    for row in rows {
        let (fp, display_name, first, last, invites, hidden, unseen, pending, via_rescue, held) =
            row.map_err(map_err)?;
        out.push(ContactRequest {
            fingerprint: Fingerprint(arr(fp)?),
            display_name,
            first_seen: to_u64(first),
            last_seen: to_u64(last),
            invite_count: u32::try_from(invites).unwrap_or(u32::MAX),
            pending_messages: u32::try_from(pending).unwrap_or(u32::MAX),
            hidden,
            unseen,
            via_rescue,
            held: u32::try_from(held).unwrap_or(u32::MAX),
        });
    }
    Ok(out)
}

/// The request a full list gives up for a new sender (spec B8): the oldest
/// (`last_seen`) of those whose page was never opened (`opened`, set by
/// `Core::mark_request_opened` only; `unseen` is the "new" dot, cleared by a
/// look at the list and set again by any packet), hidden ones first. None
/// when every request was opened.
fn oldest_unopened(q: &impl Queries) -> Result<Option<Fingerprint>> {
    q.conn()
        .query_row(
            "SELECT fp FROM contact_requests WHERE opened = 0
             ORDER BY hidden DESC, last_seen ASC, fp LIMIT 1",
            [],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()
        .map_err(map_err)?
        .map(|fp| Ok(Fingerprint(arr(fp)?)))
        .transpose()
}

/// One more for the `RequestOverflow` count kept under `key`.
fn count_overflow(q: &impl Queries, key: &str) -> Result<()> {
    let n: u32 = q.get_meta(key)?.unwrap_or(0);
    q.put_meta(key, &n.saturating_add(1))
}

/// Number of requests, hidden ones included.
pub(super) fn count_requests(q: &impl Queries) -> Result<u32> {
    let n: i64 = q
        .conn()
        .query_row("SELECT count(*) FROM contact_requests", [], |r| r.get(0))
        .map_err(map_err)?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

const PENDING_COLUMNS: &str = "packet_id, ik, fp, session_id, message_id, bytes, received_at, \
     invite, sealer, state, card_hash, proof";

type PendingRaw = (
    Vec<u8>,
    Vec<u8>,
    Option<Vec<u8>>,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    i64,
    bool,
    Vec<u8>,
    Vec<u8>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);

/// The `PENDING_COLUMNS` of `r`, from its column `first` on.
fn pending_at(r: &rusqlite::Row<'_>, first: usize) -> rusqlite::Result<PendingRaw> {
    Ok((
        r.get(first)?,
        r.get(first + 1)?,
        r.get(first + 2)?,
        r.get(first + 3)?,
        r.get(first + 4)?,
        r.get(first + 5)?,
        r.get(first + 6)?,
        r.get(first + 7)?,
        r.get(first + 8)?,
        r.get(first + 9)?,
        r.get(first + 10)?,
        r.get(first + 11)?,
    ))
}

fn pending_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PendingRaw> {
    pending_at(r, 0)
}

fn into_pending(raw: PendingRaw) -> Result<PendingInitial> {
    let (
        packet_id,
        ik,
        fp,
        session_id,
        message_id,
        bytes,
        received_at,
        invite,
        sealer,
        state,
        card_hash,
        proof,
    ) = raw;
    Ok(PendingInitial {
        packet_id: PacketId(arr(packet_id)?),
        ik: arr(ik)?,
        fp: fp.map(|v| arr(v).map(Fingerprint)).transpose()?,
        session_id: arr(session_id)?,
        message_id: MessageId(arr(message_id)?),
        bytes,
        received_at: to_u64(received_at),
        invite,
        sealer: DeviceId(arr(sealer)?),
        state,
        card_hash: card_hash.map(arr).transpose()?,
        proof,
    })
}

fn query_pending(q: &impl Queries, sql: &str, key: &[u8]) -> Result<Vec<PendingInitial>> {
    let mut stmt = q.conn().prepare(sql).map_err(map_err)?;
    let rows = stmt.query_map(params![key], pending_row).map_err(map_err)?;
    rows.map(|r| into_pending(r.map_err(map_err)?)).collect()
}

/// Holds a first packet. Returns `false` (and changes nothing) if a packet
/// with the same id is already held.
pub(super) fn insert_pending_initial(q: &impl Queries, p: &PendingInitial) -> Result<bool> {
    let n = q
        .conn()
        .execute(
            &format!(
                "INSERT OR IGNORE INTO pending_initials ({PENDING_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
            ),
            params![
                p.packet_id.0.as_slice(),
                p.ik.as_slice(),
                p.fp.map(|f| f.0.to_vec()),
                p.session_id.as_slice(),
                p.message_id.0.as_slice(),
                p.bytes,
                to_i64(p.received_at),
                p.invite,
                p.sealer.0.as_slice(),
                p.state,
                p.card_hash.map(|h| h.to_vec()),
                p.proof,
            ],
        )
        .map_err(map_err)?;
    Ok(n > 0)
}

/// The first packets held for the request of `fp`, oldest first.
pub(super) fn list_pending_by_fp(q: &impl Queries, fp: Fingerprint) -> Result<Vec<PendingInitial>> {
    query_pending(
        q,
        &format!(
            "SELECT {PENDING_COLUMNS} FROM pending_initials WHERE fp = ?1
             ORDER BY received_at, rowid"
        ),
        &fp.0,
    )
}

/// The first packets held for `fp`, oldest first, to be replayed. A row
/// that cannot be read back could never be replayed and would stop the
/// replay of the rows after it: it is deleted instead, and its packet id
/// (when readable) returned with the others, for the log.
fn take_replayable(
    q: &impl Queries,
    fp: Fingerprint,
) -> Result<(Vec<PendingInitial>, Vec<Option<PacketId>>)> {
    type Row = (i64, Option<Vec<u8>>, rusqlite::Result<PendingRaw>);
    let rows: Vec<Row> = {
        let mut stmt = q
            .conn()
            .prepare(&format!(
                "SELECT rowid, {PENDING_COLUMNS} FROM pending_initials WHERE fp = ?1
                 ORDER BY received_at, rowid"
            ))
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![fp.0.as_slice()], |r| {
                Ok((r.get(0)?, r.get::<_, Vec<u8>>(1).ok(), pending_at(r, 1)))
            })
            .map_err(map_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(map_err)?
    };
    let (mut held, mut dropped) = (Vec::new(), Vec::new());
    for (rowid, packet_id, raw) in rows {
        match raw.map_err(map_err).and_then(into_pending) {
            Ok(p) => held.push(p),
            Err(_) => {
                q.conn()
                    .execute(
                        "DELETE FROM pending_initials WHERE rowid = ?1",
                        params![rowid],
                    )
                    .map_err(map_err)?;
                dropped.push(packet_id.and_then(|v| arr(v).ok()).map(PacketId));
            }
        }
    }
    Ok((held, dropped))
}

/// The first packets held with the initial message identity key `ik`,
/// whether attached to a request or not, oldest first.
pub(super) fn list_pending_by_ik(q: &impl Queries, ik: &[u8; 32]) -> Result<Vec<PendingInitial>> {
    query_pending(
        q,
        &format!(
            "SELECT {PENDING_COLUMNS} FROM pending_initials WHERE ik = ?1
             ORDER BY received_at, rowid"
        ),
        ik,
    )
}

/// Number of first packets held for the request of `fp`, invites included.
pub(super) fn count_pending_for_fp(q: &impl Queries, fp: Fingerprint) -> Result<u32> {
    let n: i64 = q
        .conn()
        .query_row(
            "SELECT count(*) FROM pending_initials WHERE fp = ?1",
            params![fp.0.as_slice()],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Number of first packets in the queue of unknown senders (`fp` NULL),
/// invites waiting for their card apart.
pub(super) fn count_unknown(q: &impl Queries) -> Result<u32> {
    let n: i64 = q
        .conn()
        .query_row(
            "SELECT count(*) FROM pending_initials WHERE fp IS NULL AND card_hash IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Number of invites waiting for their card.
fn count_awaiting_card(q: &impl Queries) -> Result<u32> {
    let n: i64 = q
        .conn()
        .query_row(
            "SELECT count(*) FROM pending_initials WHERE card_hash IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Deletes one held first packet. Returns whether it existed.
pub(super) fn delete_pending(q: &impl Queries, packet_id: PacketId) -> Result<bool> {
    let n = q
        .conn()
        .execute(
            "DELETE FROM pending_initials WHERE packet_id = ?1",
            params![packet_id.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(n > 0)
}

/// Attaches the queued first packets of unknown senders with the identity
/// key `ik` to the request of `fp`, oldest first, while it holds fewer than
/// `MAX_PACKETS_PER_REQUEST`. Each must have been sealed by `sealer` (the
/// device the request's card lists; each was authenticated as its sealer on
/// arrival). The others (another sealer, or beyond the cap) are dropped from
/// the queue. Returns how many were attached.
pub(super) fn attach_unknown_to_fp(
    q: &impl Queries,
    ik: &[u8; 32],
    fp: Fingerprint,
    sealer: DeviceId,
) -> Result<usize> {
    let queued = query_pending(
        q,
        &format!(
            "SELECT {PENDING_COLUMNS} FROM pending_initials
             WHERE ik = ?1 AND fp IS NULL AND card_hash IS NULL
             ORDER BY received_at, rowid"
        ),
        ik,
    )?;
    let mut attached = 0;
    for p in queued {
        if p.sealer != sealer || count_pending_for_fp(q, fp)? >= MAX_PACKETS_PER_REQUEST {
            delete_pending(q, p.packet_id)?;
            continue;
        }
        q.conn()
            .execute(
                "UPDATE pending_initials SET fp = ?2 WHERE packet_id = ?1",
                params![p.packet_id.0.as_slice(), fp.0.as_slice()],
            )
            .map_err(map_err)?;
        attached += 1;
    }
    Ok(attached)
}

/// The held first packet with this id, if any.
pub(super) fn get_pending(q: &impl Queries, packet_id: PacketId) -> Result<Option<PendingInitial>> {
    Ok(query_pending(
        q,
        &format!("SELECT {PENDING_COLUMNS} FROM pending_initials WHERE packet_id = ?1"),
        &packet_id.0,
    )?
    .pop())
}

/// The request whose card lists the device with the X25519 key `ik` and the
/// signing key `sig`, with that device. Several: none (ambiguous).
fn request_of_device(
    q: &impl Queries,
    ik: &[u8; 32],
    sig: [u8; 32],
) -> Result<Option<(Fingerprint, DevicePublic)>> {
    let mut stmt = q
        .conn()
        .prepare("SELECT fp, card FROM contact_requests")
        .map_err(map_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map_err(map_err)?;
    let mut found = None;
    for row in rows {
        let (fp, card) = row.map_err(map_err)?;
        let card = load_card(&card)?;
        let listed = card
            .devices
            .certs
            .iter()
            .find(|c| c.device.dh == *ik && c.device.sig == sig);
        if let Some(cert) = listed {
            if found.is_some() {
                return Ok(None);
            }
            found = Some((Fingerprint(arr(fp)?), cert.device));
        }
    }
    Ok(found)
}

/// When `fp` was refused, if it was.
pub(super) fn get_refusal(q: &impl Queries, fp: Fingerprint) -> Result<Option<u64>> {
    Ok(q.conn()
        .query_row(
            "SELECT at FROM refused_requests WHERE fp = ?1",
            params![fp.0.as_slice()],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(map_err)?
        .map(to_u64))
}

/// Whether the invitation `message_id` of `fp` was held when `fp` was
/// refused (`refuse_in`): an automatic resend of it, dropped.
fn invite_refused(q: &impl Queries, fp: Fingerprint, message_id: MessageId) -> Result<bool> {
    q.conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM refused_invites WHERE fp = ?1 AND message_id = ?2)",
            params![fp.0.as_slice(), message_id.0.as_slice()],
            |r| r.get(0),
        )
        .map_err(map_err)
}

/// Records (or refreshes) the refusal of `fp` at `at`.
pub(super) fn put_refusal(q: &impl Queries, fp: Fingerprint, at: u64) -> Result<()> {
    q.conn()
        .execute(
            "INSERT INTO refused_requests (fp, at) VALUES (?1, ?2)
             ON CONFLICT(fp) DO UPDATE SET at = excluded.at",
            params![fp.0.as_slice(), to_i64(at)],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Forgets the refusal of `fp`. Returns whether there was one. Only the
/// storage test uses it: refusals leave by purge or are overwritten.
#[allow(dead_code)]
pub(super) fn delete_refusal(q: &impl Queries, fp: Fingerprint) -> Result<bool> {
    let n = q
        .conn()
        .execute(
            "DELETE FROM refused_requests WHERE fp = ?1",
            params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(n > 0)
}

/// The invite I sent to `fp`, if any.
pub(super) fn get_invite(q: &impl Queries, fp: Fingerprint) -> Result<Option<InviteRow>> {
    let Some((at, accepted, message_id, resends)) = q
        .conn()
        .query_row(
            "SELECT at, accepted_at, message_id, auto_resends FROM invites WHERE fp = ?1",
            params![fp.0.as_slice()],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<Vec<u8>>>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()
        .map_err(map_err)?
    else {
        return Ok(None);
    };
    Ok(Some(InviteRow {
        at: to_u64(at),
        accepted_at: accepted.map(to_u64),
        message_id: message_id.map(|v| arr(v).map(MessageId)).transpose()?,
        auto_resends: u8::try_from(resends).unwrap_or(u8::MAX),
    }))
}

/// Records that I invited `fp` at `at`, keeping an existing acceptance.
pub(super) fn put_invite_at(q: &impl Queries, fp: Fingerprint, at: u64) -> Result<()> {
    q.conn()
        .execute(
            "INSERT INTO invites (fp, at) VALUES (?1, ?2)
             ON CONFLICT(fp) DO UPDATE SET at = excluded.at",
            params![fp.0.as_slice(), to_i64(at)],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Records that this device invited `fp` at `at` under `message_id` (a
/// manual `invite`), keeping an existing acceptance: its automatic
/// resends start a new cycle (`auto_resends` back to 0).
fn put_invite_sent(
    q: &impl Queries,
    fp: Fingerprint,
    at: u64,
    message_id: MessageId,
) -> Result<()> {
    q.conn()
        .execute(
            "INSERT INTO invites (fp, at, message_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(fp) DO UPDATE SET at = excluded.at,
                message_id = excluded.message_id, auto_resends = 0, auto_resent_at = NULL",
            params![fp.0.as_slice(), to_i64(at), message_id.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Forgets the acceptance of the invite to `fp` (a new invite that no
/// device of the contact answered yet, or one sent in new sessions).
fn clear_invite_accepted(q: &impl Queries, fp: Fingerprint) -> Result<()> {
    q.conn()
        .execute(
            "UPDATE invites SET accepted_at = NULL WHERE fp = ?1",
            params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Marks the invite to `fp` accepted at `at`, keeping an earlier date.
/// Returns whether an invite existed.
pub(super) fn set_invite_accepted(q: &impl Queries, fp: Fingerprint, at: u64) -> Result<bool> {
    let n = q
        .conn()
        .execute(
            "UPDATE invites SET accepted_at = coalesce(accepted_at, ?2) WHERE fp = ?1",
            params![fp.0.as_slice(), to_i64(at)],
        )
        .map_err(map_err)?;
    Ok(n > 0)
}

/// Remembers that `packet_id` carried an invite to `fp` (idempotent).
pub(super) fn insert_invite_packet(
    q: &impl Queries,
    packet_id: PacketId,
    fp: Fingerprint,
) -> Result<()> {
    q.conn()
        .execute(
            "INSERT OR IGNORE INTO invite_packets (packet_id, fp) VALUES (?1, ?2)",
            params![packet_id.0.as_slice(), fp.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(())
}

/// The ack of an invitation's packet `acked` (an invite I sent, or the
/// one of an acceptance or a restore): the other packets sealed for the
/// same device under the same delivery, its card and padding (spec
/// "Tailles"), were taken with it or are no longer needed. Never acked
/// themselves while the invite waits as a request, they are settled here
/// and leave the send queue. Only
/// deliveries without a message row are concerned: a message's resends
/// are left to their own acks.
pub(super) fn settle_invite_card(q: &impl Queries, acked: PacketId, now: u64) -> Result<()> {
    let followers: Vec<Vec<u8>> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT d.packet_id FROM deliveries d JOIN deliveries f ON f.packet_id = ?1
                 WHERE d.message_id = f.message_id AND d.device = f.device
                   AND d.packet_id <> ?1 AND d.own = 0
                   AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.message_id = f.message_id)",
            )
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![acked.0.as_slice()], |r| r.get(0))
            .map_err(map_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(map_err)?
    };
    for id in followers {
        let id = PacketId(arr(id)?);
        q.mark_delivered_by_packet(id, now)?;
        q.outbox_remove(id)?;
    }
    Ok(())
}

/// The person `packet_id` invited, if it was an invite packet.
pub(super) fn invite_packet_fp(
    q: &impl Queries,
    packet_id: PacketId,
) -> Result<Option<Fingerprint>> {
    q.conn()
        .query_row(
            "SELECT fp FROM invite_packets WHERE packet_id = ?1",
            params![packet_id.0.as_slice()],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()
        .map_err(map_err)?
        .map(|v| arr(v).map(Fingerprint))
        .transpose()
}

/// The devices of contact `fp` an invite goes to: those whose session (the
/// one `seal_for` would use: most recently received, otherwise most recently
/// created) still waits for a first answer (`pending_initial`), and those
/// with no session yet. A device that already answered is left out (none
/// waiting: `invite` opens new sessions with all of them).
struct Waiting {
    devices: Vec<DeviceId>,
    /// Every device of the card is waiting: none answered.
    none_answered: bool,
    /// Creation date of the oldest session with the contact's devices.
    oldest_session: Option<u64>,
}

fn waiting_devices(q: &impl Queries, fp: Fingerprint) -> Result<Waiting> {
    let contact = q.get_contact(fp)?.ok_or(CoreError::UnknownContact)?;
    let card = load_card(&contact.card)?;
    let mut devices = Vec::new();
    let mut oldest_session: Option<u64> = None;
    for cert in &card.devices.certs {
        let id = cert.device.id();
        let sessions = q.sessions_for(fp, id)?;
        for s in &sessions {
            oldest_session = Some(oldest_session.map_or(s.created_at, |o| o.min(s.created_at)));
        }
        let chosen = sessions
            .into_iter()
            .max_by_key(|s| (s.last_rx, s.created_at));
        if chosen.is_none_or(|s| s.pending_initial.is_some()) {
            devices.push(id);
        }
    }
    let none_answered = devices.len() == card.devices.certs.len();
    Ok(Waiting {
        devices,
        none_answered,
        oldest_session,
    })
}

/// Whether the acceptance of my invite to `fp` belongs to a former contact
/// (removed and added again since): no device has answered, and every
/// session with it was opened after the acceptance was learned. An
/// acceptance learned from an ack alone leaves the session that carried
/// the invite waiting, but that session is older: it stays.
fn acceptance_outlived(q: &impl Queries, fp: Fingerprint, waiting: &Waiting) -> Result<bool> {
    let Some(accepted_at) = get_invite(q, fp)?.and_then(|row| row.accepted_at) else {
        return Ok(false);
    };
    Ok(waiting.none_answered && waiting.oldest_session.is_none_or(|c| c > accepted_at))
}

/// Applies a `SyncInvite { to, at }` from one of my devices: the invite
/// date of `to` becomes the later of the two (last writer wins), so that
/// the 24-hour cap holds for the account. The contact need not exist: the
/// date outlives its removal. A later date is another device's invitation:
/// this one forgets its own (`message_id`), whose automatic resends are
/// that device's (only the sending device resends). Returns whether
/// anything was written.
pub(super) fn apply_sync_invite(q: &impl Queries, to: Fingerprint, at: u64) -> Result<bool> {
    if get_invite(q, to)?.is_some_and(|row| row.at >= at) {
        return Ok(false);
    }
    put_invite_at(q, to, at)?;
    q.conn()
        .execute(
            "UPDATE invites SET message_id = NULL WHERE fp = ?1",
            params![to.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(true)
}

/// Applies a `SyncInviteState { to, at, accepted }` from one of my devices,
/// so that every device shows the same state of my invitation to `to`. The
/// invite dated `at` is the register: an older one than mine changes
/// nothing; a newer one moves my date as `apply_sync_invite` does. Then
/// `Some(t)` marks it accepted at `t`: an acceptance learned since `at`
/// stays, one learned before belongs to an earlier invitation and gives
/// way (the sending device had none for this one, `note_invite_accepted`),
/// so that a reset arriving after it cannot erase it. `None` (an
/// invitation sent again in new sessions) forgets an acceptance learned
/// before `at`: one learned since answers that invitation, and stays.
/// Returns whether anything was written.
pub(super) fn apply_sync_invite_state(
    q: &impl Queries,
    to: Fingerprint,
    at: u64,
    accepted: Option<u64>,
) -> Result<bool> {
    if get_invite(q, to)?.is_some_and(|row| row.at > at) {
        return Ok(false);
    }
    let mut changed = apply_sync_invite(q, to, at)?;
    let n = match accepted {
        Some(t) => q
            .conn()
            .execute(
                "UPDATE invites SET accepted_at = ?2 \
                 WHERE fp = ?1 AND (accepted_at IS NULL OR accepted_at < ?3)",
                params![to.0.as_slice(), to_i64(t), to_i64(at)],
            )
            .map_err(map_err)?,
        None => q
            .conn()
            .execute(
                "UPDATE invites SET accepted_at = NULL WHERE fp = ?1 AND accepted_at < ?2",
                params![to.0.as_slice(), to_i64(at)],
            )
            .map_err(map_err)?,
    };
    changed |= n > 0;
    Ok(changed)
}

/// An answer from `fp` to my invite, received at `now`: the ack of one of
/// its packets, or any message, reaction, invite or `RequestAccepted` from
/// the contact (spec §6.2). The invite is accepted. The first acceptance
/// of the invite goes to my other devices (`SyncInviteState`): only this
/// device gets the ack, and they may have read the contact's message
/// before the copy of the invite, which forgot an earlier acceptance. A
/// later answer, or an invite no longer listed, sends nothing. Neither
/// does a device without the list of my devices.
pub(super) fn note_invite_accepted(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let Some(row) = get_invite(q, fp)? else {
        return Ok(());
    };
    if row.accepted_at.is_some() {
        return Ok(());
    }
    set_invite_accepted(q, fp, now)?;
    let copy = ExtContent::SyncInviteState {
        to: fp,
        at: row.at,
        accepted: Some(now),
    }
    .to_body();
    match sync::seal_to_own(
        q,
        device,
        &copy,
        SyncKind::Contact,
        random_message_id(rng),
        SealTime::at(now),
        rng,
    ) {
        Ok(_) | Err(CoreError::LinkPending) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Fixed reason logged (grouped) when a new sender finds the list of
/// requests full.
const R_REQUESTS_FULL: &str = "too many pending contact requests";

/// A first packet from a device no contact lists, being handled: it
/// authenticated as sealed by `sealer` (`trial_open`), whose responder
/// state is `state` (`HeldResponder`, postcard).
struct First<'a> {
    device: &'a DeviceKeys,
    packet: &'a Packet,
    init: &'a InitialMessage,
    /// The session its Initial opens.
    session: [u8; 16],
    sealer: DeviceId,
    state: Zeroizing<Vec<u8>>,
    /// Its proof (`envelope::Proof`, postcard).
    proof: Option<Vec<u8>>,
    now: u64,
}

impl First<'_> {
    /// The packet as a held row.
    fn held(&self, fp: Option<Fingerprint>, message_id: MessageId, invite: bool) -> PendingInitial {
        PendingInitial {
            packet_id: self.packet.id,
            ik: self.init.ik,
            fp,
            session_id: self.session,
            message_id,
            bytes: self.packet.encode(),
            received_at: self.now,
            invite,
            sealer: self.sealer,
            state: self.state.to_vec(),
            card_hash: None,
            proof: self.proof.clone(),
        }
    }
}

/// A `Wire::Initial` to my introduction mailbox from a device no contact
/// lists (`find_sender` gave `R_UNKNOWN_SENDER`), handled without accepting
/// anything: no session written, no ack, nothing marked seen (spec §7.1).
///
/// 1. Trial opening (`trial_open`) as the device the Initial names (an
///    Initial always names its signing key); refused, `respond` failing
///    included: quarantine. Nothing is held without passing this trial; what
///    is held keeps the responder state of this opening (spec §5.5), never
///    a key packet.
/// 2. An invite (`ContactRequest`) announces its card by its hash: it waits
///    in the queue of unknown senders, with that hash, until the card
///    follows (`on_intro_normal`), which creates or updates the request
///    (`on_invitation`). Nothing is shown before (spec, "Tailles").
/// 3. Any other content, from a device a request's card lists, joins that
///    request: `R_PENDING_REQUEST`.
/// 4. Otherwise it goes to the queue of unknown senders: `R_UNKNOWN_SENDER`.
///
/// Beyond a limit the new packet is dropped. A packet already held is a
/// `Duplicate`.
#[allow(clippy::too_many_arguments)]
pub(super) fn on_unknown_initial(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    device: &DeviceKeys,
    packet: &Packet,
    init: &InitialMessage,
    msg: &RatchetMessage,
    my_fp: &Fingerprint,
    now: u64,
) -> Result<RxOut> {
    // A held packet's identifier was bound to its content when it was
    // read: a repeat is a duplicate (as `is_seen`).
    if get_pending(q, packet.id)?.is_some() {
        return duplicate(q, limiter, packet, now);
    }
    let peer = init.initiator();
    let (env, held) = match trial_open(
        q,
        device,
        PrekeySource::Ring,
        packet,
        init,
        &peer,
        msg,
        my_fp,
        now,
    )? {
        Ok(opened) => opened,
        Err(reason) => return quarantine(q, limiter, packet, now, reason),
    };
    let first = First {
        device,
        packet,
        init,
        session: session_id(&init.ek),
        sealer: peer.id(),
        state: held.encode()?,
        proof: crate::envelope::Proof::of(&env, peer.id(), &device.public().id())?
            .map(|proof| postcard::to_allocvec(&proof))
            .transpose()
            .map_err(|_| CoreError::Store("serialization".into()))?,
        now,
    };
    let card_hash = match &env.body {
        Body::Ext { kind, data, .. } => match ExtContent::decode(*kind, data) {
            Ok(Some(ExtContent::ContactRequest { card_hash })) => Some(card_hash),
            Ok(_) => None,
            Err(_) => return quarantine(q, limiter, packet, now, R_BAD_CONTENT),
        },
        _ => None,
    };
    match card_hash {
        Some(card_hash) => hold_until_card(q, limiter, &first, &env, card_hash),
        None => hold_message(q, limiter, &first, &peer, &env),
    }
}

/// An invite held until its card arrives (spec, "Tailles").
pub const R_AWAITING_CARD: &str = "contact request awaiting its card";
/// A card that does not match the hash its first packet announced.
pub const R_CARD_MISMATCH: &str = "card does not match its first packet";

/// Step 2 of `on_unknown_initial`: the invite waits for its card in the
/// queue of unknown senders, within `MAX_AWAITING_CARD`, with the hash it
/// announced. It always gets in: it replaces the one its identity key
/// already had waiting, and in a full queue the oldest leaves (first in,
/// first out), so that first packets whose card never comes cannot keep a
/// genuine invite out. What leaves is dropped for good (as `drop_for_good`):
/// marked seen, it comes back as a duplicate, never decrypted again.
/// Nothing is shown nor counted against the requests: a first packet whose
/// card never comes is purged with that queue.
fn hold_until_card(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    first: &First<'_>,
    env: &Envelope,
    card_hash: [u8; 32],
) -> Result<RxOut> {
    make_room_for_card(q, &first.init.ik, first.now)?;
    let mut held = first.held(None, MessageId(env.message_id), true);
    held.card_hash = Some(card_hash);
    insert_pending_initial(q, &held)?;
    quarantine(q, limiter, first.packet, first.now, R_AWAITING_CARD)
}

/// Makes room for one more invite of `ik` waiting for its card: the one
/// `ik` already has waiting leaves, then the oldest ones while the queue is
/// full (`MAX_AWAITING_CARD`). Each is marked seen and deleted.
fn make_room_for_card(q: &impl Queries, ik: &[u8; 32], now: u64) -> Result<()> {
    let drop_where = |filter: &str, key: &dyn rusqlite::ToSql| -> Result<()> {
        let ids: Vec<Vec<u8>> = {
            let mut stmt = q
                .conn()
                .prepare(&format!(
                    "SELECT packet_id FROM pending_initials WHERE card_hash IS NOT NULL {filter}"
                ))
                .map_err(map_err)?;
            let rows = stmt
                .query_map(params![key], |r| r.get::<_, Vec<u8>>(0))
                .map_err(map_err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(map_err)?
        };
        for id in ids {
            if let Ok(packet_id) = arr(id.clone()) {
                q.mark_seen(PacketId(packet_id), now)?;
            }
            q.conn()
                .execute(
                    "DELETE FROM pending_initials WHERE packet_id = ?1",
                    params![id],
                )
                .map_err(map_err)?;
        }
        Ok(())
    };
    drop_where("AND ik = ?1", &ik.as_slice())?;
    let excess = count_awaiting_card(q)?.saturating_sub(MAX_AWAITING_CARD - 1);
    if excess > 0 {
        drop_where("ORDER BY received_at, rowid LIMIT ?1", &i64::from(excess))?;
    }
    Ok(())
}

/// A `Wire::Normal` in my introduction mailbox (spec, "Tailles"): tried
/// with the responder state of each held invite, waiting for its card
/// (`card_hash` set) or attached to a request. `None` when none opens it
/// (the caller tries my recent sessions). A held state that cannot be read
/// back is logged (`R_HANDSHAKE`, grouped) and skipped.
///
/// Opened, its envelope passes `check_envelope`. The invite's last packet
/// (`Padding`) is marked seen and dropped (`Ignored`). Otherwise it must be
/// the `ContactRequestCard` of an invite still waiting (otherwise
/// `R_UNEXPECTED`) whose card has the announced hash (otherwise
/// `R_CARD_MISMATCH`, the invite kept waiting).
/// The invite is then handled as one carrying that card (`on_invitation`):
/// its checks, spec B7 included (`old_card_from_unlisted`,
/// `drop_unlisted_on_supersede`), run now, before the request is shown or
/// updated. Unless it was refused there, the card packet is marked seen:
/// never acked, it would otherwise be taken in again on every poll.
#[allow(clippy::too_many_arguments)]
pub(super) fn on_intro_normal(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    device: &DeviceKeys,
    packet: &Packet,
    msg: &RatchetMessage,
    my_fp: &Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Option<RxOut>> {
    for held in held_invites(q)? {
        let Ok(mut state) = HeldResponder::decode(&held.state) else {
            log_limited(
                q,
                limiter,
                now,
                Some(held.packet_id),
                &TransparencyEvent::DecryptFailed {
                    packet_id: held.packet_id,
                    reason: R_HANDSHAKE.to_owned(),
                },
            )?;
            continue;
        };
        let Some(pt) = state.open_next(device, held.sealer, msg, now) else {
            continue;
        };
        // The device its Initial named, which the held state authenticated.
        let Ok(sealer) = state.init().map(|i| i.initiator()) else {
            continue;
        };
        let Ok(env) = envelope::decode(&pt) else {
            return quarantine(q, limiter, packet, now, R_BAD_CONTENT).map(Some);
        };
        let me = crate::envelope::Recipient {
            to: my_fp,
            device: device.public().id(),
            own: false,
        };
        if let Err(reason) = super::receive::check_envelope(q, packet, &env, now, &sealer, me)? {
            return quarantine(q, limiter, packet, now, reason).map(Some);
        }
        let content = match &env.body {
            Body::Ext { kind, data, .. } => match ExtContent::decode(*kind, data) {
                Ok(content) => content,
                Err(_) => return quarantine(q, limiter, packet, now, R_BAD_CONTENT).map(Some),
            },
            _ => None,
        };
        // A card that this held invite's session also opens (a resend in
        // the same session) belongs to the invite still waiting for it.
        if held.card_hash.is_none()
            && matches!(content, Some(ExtContent::ContactRequestCard { .. }))
        {
            continue;
        }
        return match content {
            Some(ExtContent::Padding) => {
                q.mark_seen(packet.id, now)?;
                Ok(Some(ReceiveOutcome::Ignored))
            }
            Some(ExtContent::ContactRequestCard { card }) => {
                let card_packet = CardPacket {
                    packet,
                    sent_at: env.sent_at,
                    card: &card,
                };
                on_card(q, limiter, device, card_packet, &held, &state, now, rng).map(Some)
            }
            _ => quarantine(q, limiter, packet, now, R_UNEXPECTED).map(Some),
        };
    }
    Ok(None)
}

/// The held invites, waiting for their card or attached to a request,
/// oldest first.
fn held_invites(q: &impl Queries) -> Result<Vec<PendingInitial>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT {PENDING_COLUMNS} FROM pending_initials
             WHERE card_hash IS NOT NULL OR invite = 1 ORDER BY received_at, rowid"
        ))
        .map_err(map_err)?;
    let rows = stmt.query_map([], pending_row).map_err(map_err)?;
    rows.map(|r| into_pending(r.map_err(map_err)?)).collect()
}

/// The card packet of an invite, opened: the packet, its envelope's date
/// and its card.
struct CardPacket<'a> {
    packet: &'a Packet,
    sent_at: u64,
    card: &'a ContactCard,
}

/// `on_intro_normal` once the session of `held`, an invite waiting for its
/// card, opened its card packet.
#[allow(clippy::too_many_arguments)]
fn on_card(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    device: &DeviceKeys,
    opened: CardPacket<'_>,
    held: &PendingInitial,
    state: &HeldResponder,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let CardPacket {
        packet,
        sent_at,
        card,
    } = opened;
    if Some(content::card_hash(card)) != held.card_hash {
        return quarantine(q, limiter, packet, now, R_CARD_MISMATCH);
    }
    let (Ok(first_packet), Ok(init)) = (Packet::decode(&held.bytes), state.init()) else {
        return quarantine(q, limiter, packet, now, R_HANDSHAKE);
    };
    let peer = init.initiator();
    let first = First {
        device,
        packet: &first_packet,
        init: &init,
        session: held.session_id,
        sealer: held.sealer,
        state: Zeroizing::new(held.state.clone()),
        proof: held.proof.clone(),
        now,
    };
    let sent = Sent {
        at: sent_at,
        id: held.message_id,
    };
    let out = on_invitation(q, limiter, &first, &peer, sent, card, rng)?;
    let refused = matches!(
        &out,
        ReceiveOutcome::Quarantined { reason } if reason != R_PENDING_REQUEST
    );
    if !refused {
        q.mark_seen(packet.id, now)?;
        // Dropped (blocked, refused before, beyond the caps): the first
        // packet leaves the queue for good, as an invite dropped on arrival
        // would never be held.
        if get_pending(q, held.packet_id)?.is_some_and(|p| p.card_hash.is_some()) {
            drop_for_good(q, [held.clone()], now)?;
        }
    }
    Ok(out)
}

/// The date and envelope identifier of an invite.
#[derive(Clone, Copy)]
struct Sent {
    at: u64,
    id: MessageId,
}

/// A packet seen again while it is held: nothing changes.
fn duplicate(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    now: u64,
) -> Result<RxOut> {
    log_limited(
        q,
        limiter,
        now,
        Some(packet.id),
        &TransparencyEvent::DuplicateIgnored {
            packet_id: packet.id,
        },
    )?;
    Ok(ReceiveOutcome::Duplicate)
}

/// Steps 3 and 4 of `on_unknown_initial`: a first packet that is not an
/// invite, authenticated as sealed by `peer`, joins the request whose card
/// lists `peer`, otherwise the queue of unknown senders, each within its cap.
/// A request whose sender is blocked (a block that crossed it) takes
/// nothing: the packet is marked seen, so that it does not come back, and
/// dropped (`Ignored`).
fn hold_message(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    first: &First<'_>,
    peer: &DevicePublic,
    env: &Envelope,
) -> Result<RxOut> {
    let message_id = MessageId(env.message_id);
    let Some((fp, _)) = request_of_device(q, &first.init.ik, peer.sig)? else {
        return queue(q, limiter, first, message_id);
    };
    if let Some(reason) = exclusion::refusal(q, fp, env.sent_at)? {
        q.mark_seen(first.packet.id, first.now)?;
        exclusion::log_dropped(q, limiter, first.packet, first.now, reason)?;
        return Ok(ReceiveOutcome::Ignored);
    }
    if count_pending_for_fp(q, fp)? < MAX_PACKETS_PER_REQUEST {
        insert_pending_initial(q, &first.held(Some(fp), message_id, false))?;
        touch_request(q, fp, first.now)?;
    }
    quarantine(q, limiter, first.packet, first.now, R_PENDING_REQUEST)
}

/// Step 4: the queue of unknown senders, within its cap.
fn queue(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    first: &First<'_>,
    message_id: MessageId,
) -> Result<RxOut> {
    if count_unknown(q)? < MAX_UNKNOWN_INITIALS {
        insert_pending_initial(q, &first.held(None, message_id, false))?;
    }
    quarantine(q, limiter, first.packet, first.now, R_UNKNOWN_SENDER)
}

/// A new packet joined the request of `fp`: seen now, and shown again.
fn touch_request(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<()> {
    q.conn()
        .execute(
            "UPDATE contact_requests SET last_seen = ?2, unseen = 1 WHERE fp = ?1",
            params![fp.0.as_slice(), to_i64(now)],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Whether `card` lists `peer` exactly (signing and X25519 keys).
pub(super) fn lists(card: &ContactCard, peer: &DevicePublic) -> bool {
    card.devices.certs.iter().any(|c| c.device == *peer)
}

/// When `card` supersedes the card of the stored request `row` (spec B7):
/// what devices it no longer lists sealed is dropped for good, held first
/// packets and rescued messages alike, before anything is counted against
/// the request's caps or its message ids. Otherwise a revoked device's rows
/// would take the slots (and claim the ids) of the genuine content, and be
/// erased only at the acceptance (`rescue::record_held`).
fn drop_unlisted_on_supersede(
    q: &impl Queries,
    row: &RequestRow,
    card: &ContactCard,
    now: u64,
) -> Result<()> {
    if !card.devices.supersedes(&load_card(&row.card)?.devices) {
        return Ok(());
    }
    let listed = |id: &DeviceId| card.devices.certs.iter().any(|c| c.device.id() == *id);
    let stale = list_pending_by_fp(q, row.fp)?
        .into_iter()
        .filter(|p| !listed(&p.sealer));
    drop_for_good(q, stale, now)?;
    for held in q.held_for(row.fp)? {
        if !listed(&held.sealer) {
            q.conn()
                .execute(
                    "DELETE FROM rescue_held WHERE message_id = ?1",
                    params![held.id.0.as_slice()],
                )
                .map_err(map_err)?;
        }
    }
    Ok(())
}

/// Spec B7 (F28, F36): once a request of `card`'s owner is stored, a card
/// neither newer than the stored one nor equal to it must come from a
/// device the stored card lists, or a revoked device could replay an old
/// card into the request. Whether `sealer` fails that.
pub(super) fn old_card_from_unlisted(
    q: &impl Queries,
    card: &ContactCard,
    sealer: &DevicePublic,
) -> Result<bool> {
    let Some(row) = get_request(q, card.fingerprint())? else {
        return Ok(false);
    };
    let stored = load_card(&row.card)?;
    if card.devices.supersedes(&stored.devices) || card.devices == stored.devices {
        return Ok(false);
    }
    Ok(!lists(&stored, sealer))
}

/// Step 2 of `on_unknown_initial`: an invite, authenticated as sealed by
/// `peer`. Its card must pass `check_card` (otherwise `R_CARD_REFUSED`) and
/// list `peer`, and with a request already stored, a card older than the
/// stored one must come from a device the stored card lists
/// (`old_card_from_unlisted`): otherwise `R_REQUEST_FORGED`, before any
/// write. A blocked fingerprint, or an
/// invite sealed before the last refusal, is dropped (`Ignored`), and a
/// blocked sender's packets in the queue of unknown senders with it. A new
/// sender while `MAX_PENDING_REQUESTS` requests are kept takes the place of
/// the oldest never opened (`oldest_unopened`, closed as `Evicted`), or is
/// dropped when all were opened; both counted (`RequestOverflow`). The request
/// keeps the newest card, counts the distinct invites (envelope message
/// id) and notifies at most once per `NOTIFY_INTERVAL_SECS`. A card of a
/// known contact goes to `on_contact_device` instead.
#[allow(clippy::too_many_arguments)]
fn on_invitation(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    first: &First<'_>,
    peer: &DevicePublic,
    sent: Sent,
    card: &ContactCard,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let (packet, now) = (first.packet, first.now);
    let fp = card.fingerprint();
    if let Some(current) = q.get_contact(fp)? {
        return on_contact_device(q, limiter, first, peer, sent, &current, card, rng);
    }
    match contacts::check_card(q, card) {
        Ok(_) => {}
        Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
        Err(CoreError::InvalidStamp) => return quarantine(q, limiter, packet, now, R_STAMP),
        Err(_) => return quarantine(q, limiter, packet, now, contacts::R_CARD_REFUSED),
    }
    if !lists(card, peer) || old_card_from_unlisted(q, card, peer)? {
        return quarantine(q, limiter, packet, now, R_REQUEST_FORGED);
    }
    let block = q.block_state(fp)?;
    // A blocked sender's card names its devices: what they queued before
    // this invite goes for good.
    if block.blocked {
        drop_queued_of_card(q, card, now)?;
    }
    let refused = exclusion::refusal(q, fp, sent.at)?;
    if let Some(reason) = refused {
        exclusion::log_dropped(q, limiter, packet, now, reason)?;
    }
    if refused.is_some()
        || get_refusal(q, fp)?.is_some_and(|at| sent.at <= at)
        || invite_refused(q, fp, sent.id)?
    {
        return Ok(ReceiveOutcome::Ignored);
    }
    let existing = get_request(q, fp)?;
    let message_id = sent.id;
    let new_invite = !list_pending_by_fp(q, fp)?
        .iter()
        .any(|p| p.invite && p.message_id == message_id);
    // The invitation I hold already, resent under the same identifier (an
    // automatic resend, spec pièces jointes partie A): dropped in silence,
    // the request as it was (not seen again, not notified, not kept
    // longer).
    if existing.is_some() && !new_invite {
        return Ok(ReceiveOutcome::Ignored);
    }
    if existing.is_none() && count_requests(q)? >= MAX_PENDING_REQUESTS {
        // Spec B8: room made by the oldest request never opened, otherwise
        // the invitation is ignored; either way counted for the user.
        if let Some(oldest) = oldest_unopened(q)? {
            close_request(q, oldest, RequestResolution::Evicted, now)?;
            count_overflow(q, META_REQUESTS_EVICTED)?;
        } else {
            count_overflow(q, META_REQUESTS_IGNORED)?;
            log_limited(
                q,
                limiter,
                now,
                Some(packet.id),
                &TransparencyEvent::DecryptFailed {
                    packet_id: packet.id,
                    reason: R_REQUESTS_FULL.to_owned(),
                },
            )?;
            return Ok(ReceiveOutcome::Ignored);
        }
    }
    if let Some(row) = &existing {
        drop_unlisted_on_supersede(q, row, card, now)?;
    }
    let resent = existing.is_some();
    let mut row = match existing {
        Some(mut row) => {
            let kept = load_card(&row.card)?;
            if card.devices.supersedes(&kept.devices) || card.devices == kept.devices {
                row.card = card.encode();
                row.display_name.clone_from(&card.display_name);
            }
            row.invite_count = row.invite_count.saturating_add(u32::from(new_invite));
            row
        }
        None => RequestRow {
            fp,
            card: card.encode(),
            display_name: card.display_name.clone(),
            first_seen: now,
            last_seen: now,
            invite_count: 1,
            hidden: false,
            unseen: true,
            last_notified: None,
        },
    };
    row.last_seen = now;
    row.unseen = true;
    let notify = row
        .last_notified
        .is_none_or(|at| now.saturating_sub(at) >= NOTIFY_INTERVAL_SECS);
    if notify {
        row.last_notified = Some(now);
    }
    upsert_request(q, &row)?;
    hold_invitation(q, first, fp, peer, message_id)?;
    if !resent || new_invite {
        log(
            q,
            now,
            Some(packet.id),
            &TransparencyEvent::ContactRequestReceived { contact: fp },
        )?;
    }
    Ok(ReceiveOutcome::ContactRequest {
        contact: fp,
        resent,
        notify,
    })
}

/// An invite from a device of a known contact that its card, as I know it,
/// does not list: a device linked since, whose card never reached me (spec
/// §13). No request: the newer card it carries is a card update, verified
/// as one (`verify_card_update`; older or identical: `R_CARD_REFUSED`). It
/// must list `peer` (otherwise `R_REQUEST_FORGED`), and is then applied as
/// `accept_card_update` does. The packet is held with the contact's
/// fingerprint, to be replayed: `R_PENDING_REQUEST`. A blocked contact's
/// card is applied too (as its card updates are), its invite dropped.
#[allow(clippy::too_many_arguments)]
fn on_contact_device(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    first: &First<'_>,
    peer: &DevicePublic,
    sent: Sent,
    current: &ContactRow,
    card: &ContactCard,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let (packet, now, fp, device) = (first.packet, first.now, current.fp, first.device);
    let verified = match contacts::verify_card_update(q, current, card)? {
        Ok(contacts::CardUpdate::Newer(verified)) => verified,
        Ok(contacts::CardUpdate::Superseded) => {
            return quarantine(q, limiter, packet, now, contacts::R_CARD_REFUSED);
        }
        Err(reason) => return quarantine(q, limiter, packet, now, reason),
    };
    if !lists(card, peer) {
        return quarantine(q, limiter, packet, now, R_REQUEST_FORGED);
    }
    let (added, removed) =
        contacts::apply_card_update(q, device, current, card, verified, now, rng)?;
    log_per_contact(
        q,
        fp,
        &TransparencyEvent::ContactCardUpdated {
            contact: fp,
            alias: current.alias.clone(),
            added: u32::try_from(added.len()).unwrap_or(u32::MAX),
            removed,
        },
        now,
    )?;
    sync::send_own_card(q, device, fp, &added, now, rng)?;
    if let Some(reason) = exclusion::refusal(q, fp, sent.at)? {
        exclusion::log_dropped(q, limiter, packet, now, reason)?;
        return Ok(ReceiveOutcome::Ignored);
    }
    hold_invitation(q, first, fp, peer, sent.id)?;
    quarantine(q, limiter, packet, now, R_PENDING_REQUEST)
}

/// Holds an invite packet for `fp`. An invite from another session of the
/// same device replaces that device's packets; the newest invite replaces
/// the one held (one per request). The queued packets of the same device
/// then join it, within the cap, each if it was sealed by `peer` (the
/// device the invite's card lists); the others are dropped.
///
/// A replaced packet is marked seen: never acked, it may be delivered
/// again, and must not come back (nor count as a new invite).
fn hold_invitation(
    q: &impl Queries,
    first: &First<'_>,
    fp: Fingerprint,
    peer: &DevicePublic,
    message_id: MessageId,
) -> Result<()> {
    let other_session = list_pending_by_ik(q, &first.init.ik)?
        .into_iter()
        .filter(|p| p.session_id != first.session && p.fp.is_none_or(|f| f == fp));
    let older_invite = list_pending_by_fp(q, fp)?
        .into_iter()
        .filter(|p| p.invite && p.packet_id != first.packet.id);
    drop_for_good(q, other_session.chain(older_invite), first.now)?;
    // Its own row, held until its card came (`on_intro_normal`), is
    // replaced: attached to the request, the card arrived.
    delete_pending(q, first.packet.id)?;
    insert_pending_initial(q, &first.held(Some(fp), message_id, true))?;
    attach_unknown_to_fp(q, &first.init.ik, fp, peer.id())?;
    Ok(())
}

/// Step 5 of `rescue::on_rescue`: the rescue copy of `card`'s owner, who is
/// not a contact, sealed by `sealer`, already checked (card valid and
/// listing `sealer`, not blocked, removed nor refused). Its request is
/// created or updated as an invite's (`on_invitation`: newest card kept,
/// seen now, notified at most once per `NOTIFY_INTERVAL_SECS`; a new request
/// counts one invite) and marked `via_rescue`; the messages not held yet are
/// held unread (`hold_rescued`, the body as postcard of its `RescuedBody`,
/// with `sealer`).
///
/// Caps (nothing written, `None`): a new sender while
/// `MAX_PENDING_REQUESTS` requests are kept, or new messages while
/// `MAX_PACKETS_PER_REQUEST` are already held for it (held messages count
/// apart from the held first packets). Below the cap, the oldest new
/// messages fill what is left. Returns how many messages were newly held.
pub(super) fn hold_rescue(
    q: &impl Queries,
    card: &ContactCard,
    sealer: DeviceId,
    messages: &[RescuedMessage],
    now: u64,
) -> Result<Option<u32>> {
    let fp = card.fingerprint();
    let existing = get_request(q, fp)?;
    if existing.is_none() && count_requests(q)? >= MAX_PENDING_REQUESTS {
        return Ok(None);
    }
    if let Some(row) = &existing {
        drop_unlisted_on_supersede(q, row, card, now)?;
    }
    let held: Vec<MessageId> = q.held_for(fp)?.into_iter().map(|h| h.id).collect();
    let mut new: Vec<&RescuedMessage> = Vec::new();
    for m in messages {
        if !held.contains(&m.id) && !new.iter().any(|n| n.id == m.id) {
            new.push(m);
        }
    }
    let room = usize::try_from(MAX_PACKETS_PER_REQUEST)
        .unwrap_or(usize::MAX)
        .saturating_sub(held.len());
    if !new.is_empty() && room == 0 {
        return Ok(None);
    }
    let mut row = match existing {
        Some(mut row) => {
            let kept = load_card(&row.card)?;
            if card.devices.supersedes(&kept.devices) || card.devices == kept.devices {
                row.card = card.encode();
                row.display_name.clone_from(&card.display_name);
            }
            row
        }
        None => RequestRow {
            fp,
            card: card.encode(),
            display_name: card.display_name.clone(),
            first_seen: now,
            last_seen: now,
            invite_count: 1,
            hidden: false,
            unseen: true,
            last_notified: None,
        },
    };
    row.last_seen = now;
    row.unseen = true;
    if row
        .last_notified
        .is_none_or(|at| now.saturating_sub(at) >= NOTIFY_INTERVAL_SECS)
    {
        row.last_notified = Some(now);
    }
    upsert_request(q, &row)?;
    q.conn()
        .execute(
            "UPDATE contact_requests SET via_rescue = 1 WHERE fp = ?1",
            params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    let kept: Vec<&RescuedMessage> = new.into_iter().take(room).collect();
    for m in &kept {
        let body =
            postcard::to_allocvec(&m.body).map_err(|_| CoreError::Store("serialization".into()))?;
        let held = HeldRow {
            id: m.id,
            sent_at: m.sent_at,
            body,
            sealer,
        };
        q.hold_rescued(fp, &held, now)?;
    }
    Ok(Some(u32::try_from(kept.len()).unwrap_or(u32::MAX)))
}

/// Replays one held first packet (spec §7.3, step 3), in one transaction
/// that also drops its row: an interrupted replay resumes with the next
/// packet, never twice the same. The packet goes through the normal receive
/// path past the mailbox match, a new session starting from its held
/// responder state (spec §5.5), its checks dated at its reception, its
/// writes and ack at `now` (`RxClock`).
pub(super) fn replay_held(
    core: &mut Core,
    held: &PendingInitial,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<ReceiveOutcome> {
    let my_fp = core.fingerprint();
    let Core {
        store,
        device,
        root,
        log_limiter,
        ..
    } = core;
    let clock = RxClock {
        check: held.received_at,
        write: now,
    };
    let outcome = store.immediate_transaction(|tx| -> Result<RxOut> {
        delete_pending(tx, held.packet_id)?;
        let Ok(packet) = Packet::decode(&held.bytes) else {
            let reason = R_UNREADABLE.to_owned();
            return Ok(ReceiveOutcome::Quarantined { reason });
        };
        let Ok(state) = HeldResponder::decode(&held.state) else {
            let reason = R_HANDSHAKE.to_owned();
            return Ok(ReceiveOutcome::Quarantined { reason });
        };
        let rx = Rx {
            limiter: log_limiter,
            device,
            root: root.as_ref(),
            my_fp: &my_fp,
            // A held packet is never a rescue copy (those are not held).
            rescue: None,
        };
        rx_packet(
            tx,
            rx,
            &packet,
            true,
            Vec::new(),
            Some(&state),
            REPLAY_TRANSPORT,
            clock,
            rng,
        )
    })?;
    // Only the first packets of contacts are held: never my own devices'
    // syncs, so a replay never moves the root, and the root and rescue keys
    // kept in memory need no reload here (Minor 1).
    debug_assert!(
        !super::receive::moves_root(&outcome),
        "a replayed packet moved the root: {outcome:?}"
    );
    Ok(outcome)
}

/// Replays the first packets held for `fp`, oldest first (`replay_held`),
/// each with the envelope message id it was held under. A row that cannot
/// be read back is logged and deleted (`take_replayable`), not replayed.
fn replay_all(
    core: &mut Core,
    fp: Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<(MessageId, ReceiveOutcome)>> {
    let (held, dropped) = take_replayable(&core.store, fp)?;
    for packet in dropped {
        note_replay_failure(core, packet, now);
    }
    let mut out = Vec::new();
    for held in held {
        let outcome = replay_held(core, &held, now, rng)?;
        out.push((held.message_id, outcome));
    }
    Ok(out)
}

/// Replays the first packets held for `fp`, now a contact, oldest first:
/// their outcomes, in that order. Only the tests need the outcomes: the
/// callers replay with `replay_committed`.
#[cfg(test)]
pub(super) fn replay_pending(
    core: &mut Core,
    fp: Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<ReceiveOutcome>> {
    Ok(replay_all(core, fp, now, rng)?
        .into_iter()
        .map(|(_, o)| o)
        .collect())
}

/// Replays what is held for every contact (`held_for_contacts`): after an
/// add here or synchronized from another of my devices, after a known
/// contact's card was updated by an invite, or a replay interrupted. Runs
/// after the caller's transaction is committed: a failure is logged
/// (`replay_committed`), never returned.
pub(super) fn replay_for_contacts(core: &mut Core, now: u64, rng: &mut impl CryptoRng) {
    let contacts = match held_for_contacts(&core.store) {
        Ok(contacts) => contacts,
        Err(_) => return note_replay_failure(core, None, now),
    };
    for fp in contacts {
        replay_committed(core, fp, now, rng);
    }
}

/// Replays the first packets held for `fp`, now a contact, oldest first,
/// once the transaction that made it one is committed (`add_contact`, a
/// receive). The outcome of that transaction stands: a failure is logged
/// (`R_REPLAY_FAILED`, no content) instead of returned, and stops the
/// replay of `fp` there (in order); the failed packet stays held and the
/// next receive retries it. A row that cannot be read back is logged the
/// same way and deleted (`take_replayable`): the rows after it replay.
pub(super) fn replay_committed(
    core: &mut Core,
    fp: Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) {
    let held = match take_replayable(&core.store, fp) {
        Ok((held, dropped)) => {
            for packet in dropped {
                note_replay_failure(core, packet, now);
            }
            held
        }
        Err(_) => return note_replay_failure(core, None, now),
    };
    for p in held {
        if replay_held(core, &p, now, rng).is_err() {
            return note_replay_failure(core, Some(p.packet_id), now);
        }
    }
}

/// Logs a failed replay (grouped). Best effort: the store may be what
/// failed.
fn note_replay_failure(core: &mut Core, packet: Option<PacketId>, now: u64) {
    let event = TransparencyEvent::DecryptFailed {
        packet_id: packet.unwrap_or(PacketId([0; 16])),
        reason: R_REPLAY_FAILED.to_owned(),
    };
    let _ = log_limited(&core.store, &mut core.log_limiter, now, packet, &event);
}

/// What `Core::accept_request` did.
#[derive(Debug)]
pub struct Accepted {
    /// The new contact.
    pub contact: Fingerprint,
    /// The outcomes of its held packets, replayed oldest first. The ack of
    /// a packet its sender no longer waits for is not queued: the `ack` of
    /// such a `Message` must not be sent either.
    pub replayed: Vec<ReceiveOutcome>,
    /// `REQUEST_ACCEPTED`, sealed for each of the contact's devices (also
    /// in the send queue), after the invite that opens an acceptance of a
    /// request that came through a rescue copy.
    pub packets: Vec<Packet>,
}

fn random_message_id(rng: &mut impl CryptoRng) -> MessageId {
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    MessageId(id)
}

/// Tells the contact `fp` that I hold its messages `replayed` (envelope
/// identifiers, at most `MAX_REPLAYED`): `REQUEST_ACCEPTED`, sealed for each
/// of its devices by the normal send path, in the caller's transaction.
/// Each packet has a delivery without a message row, as an invite: its ack
/// is recognised and clears the send queue. Returns the packets.
pub(super) fn send_request_accepted(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    replayed: Vec<MessageId>,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let body = ExtContent::RequestAccepted { replayed }.to_body();
    let message_id = random_message_id(rng);
    let sealed = seal_for(
        q,
        device,
        &Target::Contact(fp),
        &body,
        message_id,
        SealTime::at(now),
        rng,
    )?;
    for (packet, peer) in &sealed {
        let size = delivery::packet_size(packet);
        q.add_delivery(message_id, packet.id, *peer, false, now, size)?;
    }
    Ok(sealed.into_iter().map(|(p, _)| p).collect())
}

/// The two contents of an invitation with `card` (spec, "Tailles"): the
/// first packet announces the card by its hash (`ContactRequest`), the card
/// follows in the same session (`ContactRequestCard`).
fn invitation_bodies(card: &ContactCard) -> (Body, Body) {
    let first = ExtContent::ContactRequest {
        card_hash: content::card_hash(card),
    }
    .to_body();
    let follow = ExtContent::ContactRequestCard {
        card: Box::new(card.clone()),
    }
    .to_body();
    (first, follow)
}

/// Whether an invitation with `card` can be sealed: its first packet as an
/// Initial, its card as a `Normal`.
pub(super) fn invitation_fits(card: &ContactCard) -> bool {
    let (first, follow) = invitation_bodies(card);
    envelope::fits_initial(&first) && envelope::fits_normal(&follow)
}

/// Seals my invitation with `card` for the devices of `target`, in the
/// caller's transaction: always three packets per device, all of tier L,
/// as a rescue copy: the first (`ContactRequest`, the card's hash), the
/// card (`ContactRequestCard`), then `Padding`, in the same session and
/// mailbox. Each packet has a delivery
/// under `message_id` without a message row, so that its ack clears the
/// send queue.
fn seal_invitation(
    q: &impl Queries,
    device: &DeviceKeys,
    target: &Target,
    card: &ContactCard,
    message_id: MessageId,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Sealed>> {
    let (first, follow) = invitation_bodies(card);
    // Always three packets, as a rescue copy: the last one is nothing.
    let follow = [
        (follow, random_message_id(rng)),
        (ExtContent::Padding.to_body(), random_message_id(rng)),
    ];
    let sealed = seal_split(
        q,
        device,
        target,
        &first,
        message_id,
        &follow,
        SealTime::at(now),
        rng,
    )?;
    for s in &sealed {
        for p in core::iter::once(&s.packet).chain(&s.follow) {
            let size = delivery::packet_size(p);
            q.add_delivery(message_id, p.id, s.peer, false, now, size)?;
        }
    }
    Ok(sealed)
}

/// The packets of `sealed`, each device's first then its followers.
fn flatten(sealed: Vec<Sealed>) -> Vec<Packet> {
    sealed
        .into_iter()
        .flat_map(|s| s.opener.into_iter().chain([s.packet]).chain(s.follow))
        .collect()
}

/// The invite that opens an acceptance of a request that came through a
/// rescue copy (spec §7.7, step 3): `card` (my card) sealed for each device
/// of the contact `fp` in a new session (`Target::ContactAnew`), as an
/// invitation (`seal_invitation`), in the caller's transaction. Returns the
/// packets.
pub(super) fn send_acceptance_invite(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    card: &ContactCard,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let message_id = random_message_id(rng);
    let target = Target::ContactAnew(fp);
    Ok(flatten(seal_invitation(
        q, device, &target, card, message_id, now, rng,
    )?))
}

/// Seals my invitation `card` under `message_id` for the devices of `fp`
/// in `target` (`seal_invitation`), in the caller's transaction, and
/// remembers each device's first packet as an invite packet: its ack is
/// the invite's. No device reachable: nothing sealed, an empty list, or
/// `StaleCard` if the contact's card is too old to open a session
/// (`refuse_if_stale`).
#[allow(clippy::too_many_arguments)]
fn seal_invite_packets(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    target: &Target,
    card: &ContactCard,
    message_id: MessageId,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Sealed>> {
    let sealed = seal_invitation(q, device, target, card, message_id, now, rng)?;
    if sealed.is_empty() {
        refuse_if_stale(q, fp, now)?;
        return Ok(sealed);
    }
    for s in &sealed {
        insert_invite_packet(q, s.packet.id, fp)?;
    }
    Ok(sealed)
}

/// The copy of an invite to `fp` dated `now` for my other devices, sealed
/// in the caller's transaction: its date (`SyncInvite`), or, when it
/// `forgets` an earlier acceptance, its state (`SyncInviteState` without
/// an acceptance), so that they show `Sent` too.
fn seal_invite_copy(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    now: u64,
    forgets: bool,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let copy = if forgets {
        ExtContent::SyncInviteState {
            to: fp,
            at: now,
            accepted: None,
        }
    } else {
        ExtContent::SyncInvite { to: fp, at: now }
    }
    .to_body();
    sync::seal_to_own(
        q,
        device,
        &copy,
        SyncKind::Contact,
        random_message_id(rng),
        SealTime::at(now),
        rng,
    )
}

/// An automatic resend of my invitation to the contact `fp` (spec pièces
/// jointes, partie A), in the caller's transaction: my stored card
/// (`sync::own_card`, refreshed by the caller) sealed again under the
/// **same** `message_id`, as `Core::invite` seals it, for the devices still
/// waiting for a first answer, a new invite packet each; the invite is
/// dated `now` (the next expiry counts from it) and the date shared with my
/// other devices (`SyncInvite`). No `INVITE_INTERVAL_SECS` check, an
/// acceptance is never cleared, and the counter of automatic resends is
/// the caller's. Since the invite is dated `now`, a manual `Core::invite`
/// waits `INVITE_INTERVAL_SECS` from this resend, as from a manual one:
/// the person is never invited twice within 24 hours.
///
/// Nothing sealed, an empty list: no stored card, no device waiting (every
/// device answered: new sessions are the user's call, `Core::invite`), or
/// none reachable. `StaleCard` if the contact's card is too old to open a
/// session, `TooLarge` if my card does not fit.
pub(super) fn reinvite(
    tx: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    message_id: MessageId,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let Some(card) = sync::own_card(tx)? else {
        return Ok(Vec::new());
    };
    if !invitation_fits(&card) {
        return Err(CoreError::TooLarge);
    }
    let waiting = waiting_devices(tx, fp)?;
    if waiting.devices.is_empty() {
        return Ok(Vec::new());
    }
    let target = Target::ContactDevices(fp, waiting.devices);
    let sealed = seal_invite_packets(tx, device, fp, &target, &card, message_id, now, rng)?;
    if sealed.is_empty() {
        return Ok(Vec::new());
    }
    put_invite_at(tx, fp, now)?;
    let mut out = flatten(sealed);
    out.extend(seal_invite_copy(tx, device, fp, now, false, rng)?);
    Ok(out)
}

impl Core {
    /// Invites `to`, a contact: my current card (`ContactRequest`) sealed
    /// for each of its devices still waiting for a first answer (a first
    /// call after `add_contact` opens a session with each device; a resend
    /// is the next message of the same pending session). Each packet has a
    /// delivery (no message row: nothing in the conversation) so that its
    /// ack is recognised, and is remembered as an invite packet. The invite
    /// date is shared with my other devices (`SyncInvite`), whose packets
    /// come after the contact's. Everything is written in one transaction.
    /// Each call draws a new message identifier, which the automatic
    /// resends keep (`reinvite`), and starts a new cycle of them
    /// (`auto_resends` back to 0).
    ///
    /// When every device already answered, the contact may have removed me
    /// since, and dropped our sessions without telling me: the invite then
    /// opens a new session with each device (`Target::ContactAnew`), a
    /// fresh Initial it can read as a first packet. Removed, it gets a
    /// request; still my contact, it reads an invite from a contact (acked,
    /// without effect). The earlier acceptance is forgotten: the state is
    /// `Sent` until it answers again, on my other devices too
    /// (`SyncInviteState`, in place of `SyncInvite`). The ack that answers
    /// reaches this device only, which tells them (`note_invite_accepted`).
    ///
    /// Refused, writing nothing: `UnknownContact`, `ContactBlocked`,
    /// `TooSoon` while the last invite (sent by any of my devices, even
    /// before the contact was removed and added again) is less than
    /// `INVITE_INTERVAL_SECS` old, `TooLarge` if my card does not fit in a
    /// packet. No device reachable: `Ok(vec![])`, nothing written, or
    /// `StaleCard` if the contact's card is too old to open a session.
    /// Before my identity's stamp exists: `Ok(vec![])`, the contact
    /// remembered, and invited by `record_stamp` (spec F3 §7.3). An
    /// acceptance that belongs to a former contact (removed and added
    /// again, no device answered since: `acceptance_outlived`) is
    /// forgotten too.
    pub fn invite(
        &mut self,
        to: &Fingerprint,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        let fp = *to;
        if self.store.get_contact(fp)?.is_none() {
            return Err(CoreError::UnknownContact);
        }
        exclusion::may_send(&self.store, &self.fingerprint(), &fp)?;
        // Without my stamp, my card would be refused: the invitation goes
        // once it exists (`record_stamp`).
        if super::identity_stamp::my_stamp(&self.store)?.is_none() {
            super::identity_stamp::wait_for_stamp(&self.store, fp)?;
            return Ok(Vec::new());
        }
        if let Some(last) = get_invite(&self.store, fp)? {
            let retry_at = last.at.saturating_add(INVITE_INTERVAL_SECS);
            if retry_at > now {
                return Err(CoreError::TooSoon { retry_at });
            }
        }
        let card = self.current_card()?;
        if !invitation_fits(&card) {
            return Err(CoreError::TooLarge);
        }
        let waiting = waiting_devices(&self.store, fp)?;
        // Every device answered: new sessions, and the acceptance goes.
        let anew = waiting.devices.is_empty();
        let forget = anew || acceptance_outlived(&self.store, fp, &waiting)?;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let message_id = random_message_id(rng);
            let target = if anew {
                Target::ContactAnew(fp)
            } else {
                Target::ContactDevices(fp, waiting.devices)
            };
            let sealed = seal_invite_packets(tx, device, fp, &target, &card, message_id, now, rng)?;
            // No device reachable: no invite went out, the cap is not spent;
            // a card too old says so (`StaleCard`).
            if sealed.is_empty() {
                return Ok(Vec::new());
            }
            // A new invitation: its automatic resends start a new cycle.
            put_invite_sent(tx, fp, now, message_id)?;
            if tx.get_meta::<bool>(&invite_outcome_key(fp))?.is_some() {
                tx.put_meta(&invite_outcome_key(fp), &true)?;
            }
            // A new invite in new sessions, or the contact was removed and
            // added again: an earlier acceptance no longer holds.
            if forget {
                clear_invite_accepted(tx, fp)?;
            }
            log(
                tx,
                now,
                None,
                &TransparencyEvent::InviteSent { contact: fp },
            )?;
            let mut out = flatten(sealed);
            out.extend(seal_invite_copy(tx, device, fp, now, forget, rng)?);
            Ok(out)
        })
    }

    /// State of the invite I sent to `contact` (spec §6.2): `None` without
    /// one; `Accepted` once answered; otherwise `Unanswered` once the last
    /// invite's packet has expired (`at + DEFAULT_TTL_SECS <= now`), `Sent`
    /// before. The row outlives the contact (the 24-hour cap does too).
    pub fn invite_state(&self, contact: &Fingerprint, now: u64) -> Result<InviteState> {
        Ok(match get_invite(&self.store, *contact)? {
            None => InviteState::None,
            Some(InviteRow {
                accepted_at: Some(at),
                ..
            }) => InviteState::Accepted { at },
            Some(InviteRow { at, .. }) if at.saturating_add(DEFAULT_TTL_SECS) <= now => {
                InviteState::Unanswered { at }
            }
            Some(InviteRow { at, .. }) => InviteState::Sent { at },
        })
    }

    /// The outcome of my invitation to `contact`, recorded when I added it
    /// (ruling R55): `NotSent` only for a contact I added myself whose
    /// invitation never went from any of my devices, and from whom nothing
    /// came since (no message, no receipt). The "hasn't received your
    /// invitation" banner reads it.
    pub fn invite_outcome(&self, contact: &Fingerprint) -> Result<InviteOutcome> {
        let fp = *contact;
        let Some(sent) = self.store.get_meta::<bool>(&invite_outcome_key(fp))? else {
            return Ok(InviteOutcome::NoneNeeded);
        };
        if sent || get_invite(&self.store, fp)?.is_some() {
            return Ok(InviteOutcome::Sent);
        }
        let heard: bool = self.store.ever_acked(fp)?
            || self
                .store
                .conn()
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM messages WHERE contact_fp = ?1 AND direction = ?2)",
                    rusqlite::params![fp.0.as_slice(), crate::store::Direction::In as i64],
                    |r| r.get(0),
                )
                .map_err(crate::store::map_err)?;
        Ok(if heard {
            InviteOutcome::NoneNeeded
        } else {
            InviteOutcome::NotSent
        })
    }

    /// My messages to `contact` wait for it to accept my invitation (spec
    /// §10, "awaiting acceptance"): the invitation is `Sent` or
    /// `Unanswered` and nothing came from the contact. A message from it
    /// marks the invitation `Accepted`; a receipt from it (`ever_acked`)
    /// shows it has me too. Derived, never stored.
    pub fn awaiting_acceptance(&self, contact: &Fingerprint, now: u64) -> Result<bool> {
        Ok(match self.invite_state(contact, now)? {
            InviteState::Sent { .. } | InviteState::Unanswered { .. } => {
                !self.store.ever_acked(*contact)?
            }
            InviteState::None | InviteState::Accepted { .. } => false,
        })
    }

    /// Accepts the pending request of `fp` (spec §7.3):
    ///
    /// 1. in one transaction, adds its card as a contact without an alias
    ///    (never the declared name: an alias taken would replace another
    ///    contact), then sets `alias` if given, queues the contact for my
    ///    other devices (`SyncContact`) and closes the request; its devices'
    ///    packets in the queue of unknown senders join the held ones;
    /// 2. replays its held packets, oldest first, one transaction each
    ///    (`replay_held`);
    /// 3. tells the contact (`REQUEST_ACCEPTED`, with the ids of at most
    ///    `MAX_REPLAYED` messages shown), by the normal send path.
    ///
    /// A request that came through a rescue copy (`via_rescue`, spec §7.7):
    /// in step 1, its held rescued messages go to the conversation as
    /// received, dated when sent (`rescue::record_held`), and are dropped.
    /// In step 3, an invite with my current card goes first, in new sessions
    /// (`Target::ContactAnew`): the contact knew a former device of mine,
    /// and reads it as my card update. `REQUEST_ACCEPTED` then lists the
    /// rescued messages first. The invite is part of the acceptance, not an
    /// invite I sent: neither its date nor its state is kept. It is left out
    /// if my card does not fit in a packet.
    ///
    /// No request: `UnknownContact`. An `alias` already used by another
    /// contact: `Malformed`, and nothing is written. Nothing could be sent
    /// to the new contact because its card is too old: `StaleCard`, the
    /// contact added (and its held packets replayed) but no acceptance
    /// sent; a new card from it, or `invite`, sends one.
    pub fn accept_request(
        &mut self,
        fp: &Fingerprint,
        alias: Option<&str>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Accepted> {
        self.ensure_active()?;
        let fp = *fp;
        let row = get_request(&self.store, fp)?.ok_or(CoreError::UnknownContact)?;
        exclusion::may_send(&self.store, &self.fingerprint(), &fp)?;
        let card = load_card(&row.card)?;
        let via_rescue = request_via_rescue(&self.store, fp)?;
        let Core { store, device, .. } = self;
        let rescued = store.transaction(|tx| {
            contacts::add_in(tx, device, &card, None, now, rng)?;
            if let Some(alias) = alias {
                contacts::set_alias_in(tx, fp, alias, now)?;
            }
            let time = sync::touch(tx, fp, now, false, device.public().id())?;
            sync::send_state(tx, device, fp, time, rng)?;
            let rescued = rescue::record_held(tx, fp, &card, now)?;
            resolve_request(tx, fp, RequestResolution::Accepted, now)?;
            attach_queued_to_contact(tx, fp)?;
            Ok(rescued)
        })?;
        let replayed = replay_all(self, fp, now, rng)?;
        let shown: Vec<MessageId> = rescued
            .into_iter()
            .chain(
                replayed
                    .iter()
                    .filter(|(_, o)| {
                        matches!(
                            o,
                            ReceiveOutcome::Message { .. } | ReceiveOutcome::NeedsUpdate { .. }
                        )
                    })
                    .map(|(id, _)| *id),
            )
            .take(MAX_REPLAYED)
            .collect();
        let invite = if via_rescue {
            self.acceptance_invite()?
        } else {
            None
        };
        let Core { store, device, .. } = self;
        let packets = store.transaction(|tx| {
            let mut packets = match &invite {
                Some(card) => send_acceptance_invite(tx, device, fp, card, now, rng)?,
                None => Vec::new(),
            };
            packets.extend(send_request_accepted(tx, device, fp, shown, now, rng)?);
            // Nothing sealed for the new contact: told if its card is too
            // old (spec §2), the acceptance's sends rolled back.
            if packets.is_empty() {
                refuse_if_stale(tx, fp, now)?;
            }
            // My rescue certificate follows (spec §7.2), in the send queue
            // only. A held packet replayed above may already have sent it:
            // a second one is harmless (the contact keeps the latest).
            rescue::send_rescue_key(tx, device, fp, now, rng)?;
            Ok(packets)
        })?;
        Ok(Accepted {
            contact: fp,
            replayed: replayed.into_iter().map(|(_, o)| o).collect(),
            packets,
        })
    }

    /// The invitation that goes with the acceptance of a request that came
    /// through a rescue copy: my current card, for a contact that knew a
    /// former device of mine. `None` if my card does not fit
    /// (`invitation_fits`).
    pub(super) fn acceptance_invite(&self) -> Result<Option<ContactCard>> {
        let card = self.current_card()?;
        Ok(invitation_fits(&card).then_some(card))
    }

    /// Security code to compare with the requester `fp` before accepting,
    /// as `safety_number` gives it once accepted. No request:
    /// `UnknownContact`.
    pub fn request_safety_number(&self, fp: &Fingerprint) -> Result<String> {
        get_request(&self.store, *fp)?.ok_or(CoreError::UnknownContact)?;
        Ok(safety_number(&self.fingerprint(), fp))
    }

    /// The pending requests, hidden ones included, most recently seen first.
    pub fn requests(&self) -> Result<Vec<ContactRequest>> {
        list_requests(&self.store)
    }

    /// Refuses the request of `fp` (spec §7.4): the request and its packets
    /// are dropped and nothing goes to the requester (no ack: for it a
    /// refusal looks like no answer). Only the date is kept, to drop the
    /// invitations sealed before it, and shared with my other devices
    /// (`SyncRefused`): the returned packets are for them. No request:
    /// `UnknownContact`.
    pub fn refuse_request(
        &mut self,
        fp: &Fingerprint,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        let fp = *fp;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            if get_request(tx, fp)?.is_none() {
                return Err(CoreError::UnknownContact);
            }
            refuse_in(tx, fp, now, now)?;
            let copy = ExtContent::SyncRefused { fp, at: now }.to_body();
            sync::seal_to_own(
                tx,
                device,
                &copy,
                SyncKind::Contact,
                random_message_id(rng),
                SealTime::at(now),
                rng,
            )
        })
    }

    /// Blocks the requester `fp` (spec §7.5): `block_contact`'s block, which
    /// needs no contact and is shared with my other devices (`SyncOp::Block`,
    /// whose packets are returned), then the request and its packets are
    /// dropped. Later invitations are dropped silently. No request:
    /// `UnknownContact`.
    pub fn block_request(
        &mut self,
        fp: &Fingerprint,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        let fp = *fp;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            if get_request(tx, fp)?.is_none() {
                return Err(CoreError::UnknownContact);
            }
            // The block closes the request (`set_block_sealed`).
            contacts::set_block_sealed(tx, device, fp, true, now, rng)
        })
    }

    /// Hides or shows the request of `fp` in the main list. Local to this
    /// device: not synchronized, `unseen` untouched. No request:
    /// `UnknownContact`.
    pub fn set_request_hidden(&mut self, fp: &Fingerprint, hidden: bool) -> Result<()> {
        self.ensure_active()?;
        let n = self
            .store
            .conn()
            .execute(
                "UPDATE contact_requests SET hidden = ?2 WHERE fp = ?1",
                params![fp.0.as_slice(), hidden],
            )
            .map_err(map_err)?;
        if n == 0 {
            return Err(CoreError::UnknownContact);
        }
        Ok(())
    }

    /// The user opened the list of requests: none is `unseen` any more
    /// (the indicator goes out until a new packet arrives).
    pub fn mark_requests_seen(&mut self) -> Result<()> {
        self.ensure_active()?;
        self.store
            .conn()
            .execute(
                "UPDATE contact_requests SET unseen = 0 WHERE unseen = 1",
                [],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// What a full list of requests did since the counts were last taken
    /// (`take_request_overflow`), without taking them.
    pub fn request_overflow(&self) -> Result<RequestOverflow> {
        Ok(RequestOverflow {
            evicted: self.store.get_meta(META_REQUESTS_EVICTED)?.unwrap_or(0),
            ignored: self.store.get_meta(META_REQUESTS_IGNORED)?.unwrap_or(0),
        })
    }

    /// The Invitations screen opened: the counts of `request_overflow`,
    /// read and set back to zero in one transaction, so that none that
    /// lands in between is lost.
    pub fn take_request_overflow(&mut self) -> Result<RequestOverflow> {
        self.ensure_active()?;
        self.store.immediate_transaction(|tx| {
            let taken = RequestOverflow {
                evicted: tx.get_meta(META_REQUESTS_EVICTED)?.unwrap_or(0),
                ignored: tx.get_meta(META_REQUESTS_IGNORED)?.unwrap_or(0),
            };
            tx.delete_meta(META_REQUESTS_EVICTED)?;
            tx.delete_meta(META_REQUESTS_IGNORED)?;
            Ok(taken)
        })
    }

    /// The user opened the page of the request of `fp` (from Chats,
    /// Invitations or a notification): it is no longer "never opened", and a
    /// full list never gives it up for a new sender (spec B8). Local to
    /// this device; no packet clears it. No request: `UnknownContact`.
    pub fn mark_request_opened(&mut self, fp: &Fingerprint) -> Result<()> {
        self.ensure_active()?;
        let n = self
            .store
            .conn()
            .execute(
                "UPDATE contact_requests SET opened = 1 WHERE fp = ?1",
                params![fp.0.as_slice()],
            )
            .map_err(map_err)?;
        if n == 0 {
            return Err(CoreError::UnknownContact);
        }
        Ok(())
    }

    /// My current card: signed now under my display name, as
    /// `contact_card` gives it, when this device holds the root unlocked,
    /// and then stored as my own card (`META_OWN_CARD`), so that it carries
    /// the current generation of each of my devices' bundles. Without the
    /// root (`RootLocked`, `NotAdmin`): the stored one (kept by the link,
    /// device list changes and the last signature here), that error if
    /// none is stored. Any other signing error is returned.
    pub(super) fn current_card(&self) -> Result<ContactCard> {
        match self.sign_card(&self.display_name()?) {
            Ok(card) => {
                self.store.put_meta(super::link::META_OWN_CARD, &card)?;
                Ok(card)
            }
            Err(e @ (CoreError::RootLocked | CoreError::NotAdmin)) => {
                sync::own_card(&self.store)?.ok_or(e)
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(&d.path().join("db"), &[7; 32]).unwrap();
        (d, s)
    }

    fn fp(n: u8) -> Fingerprint {
        Fingerprint([n; 32])
    }

    fn request(n: u8, last_seen: u64) -> RequestRow {
        RequestRow {
            fp: fp(n),
            card: vec![n, 1, 2],
            display_name: format!("r{n}"),
            first_seen: 10,
            last_seen,
            invite_count: 1,
            hidden: false,
            unseen: true,
            last_notified: None,
        }
    }

    /// A held packet sealed by the device `[ik; 16]`.
    fn pending(id: u8, ik: u8, owner: Option<u8>, invite: bool) -> PendingInitial {
        PendingInitial {
            packet_id: PacketId([id; 16]),
            ik: [ik; 32],
            fp: owner.map(fp),
            session_id: [ik; 16],
            message_id: MessageId([id; 16]),
            bytes: vec![id; 5],
            received_at: u64::from(id),
            invite,
            sealer: DeviceId([ik; 16]),
            state: vec![id; 3],
            card_hash: None,
            proof: None,
        }
    }

    #[test]
    fn request_upsert_get_list_count() {
        let (_d, s) = store();
        assert_eq!(get_request(&s, fp(1)).unwrap(), None);
        assert_eq!(count_requests(&s).unwrap(), 0);
        upsert_request(&s, &request(1, 100)).unwrap();
        upsert_request(&s, &request(2, 200)).unwrap();
        assert_eq!(count_requests(&s).unwrap(), 2);
        let mut changed = request(1, 300);
        changed.invite_count = 3;
        changed.hidden = true;
        changed.unseen = false;
        changed.last_notified = Some(250);
        upsert_request(&s, &changed).unwrap();
        assert_eq!(count_requests(&s).unwrap(), 2);
        assert_eq!(get_request(&s, fp(1)).unwrap(), Some(changed));
        insert_pending_initial(&s, &pending(1, 9, Some(1), false)).unwrap();
        insert_pending_initial(&s, &pending(2, 9, Some(1), true)).unwrap();
        let list = list_requests(&s).unwrap();
        assert_eq!(list.len(), 2);
        // Most recently seen first.
        assert_eq!(list[0].fingerprint, fp(1));
        assert_eq!(list[0].display_name, "r1");
        assert_eq!((list[0].first_seen, list[0].last_seen), (10, 300));
        assert_eq!(list[0].invite_count, 3);
        // The held invite packet is not a message.
        assert_eq!(list[0].pending_messages, 1);
        assert!(list[0].hidden && !list[0].unseen);
        assert_eq!(list[1].fingerprint, fp(2));
        assert_eq!(list[1].pending_messages, 0);
    }

    #[test]
    fn deleting_a_request_deletes_its_held_packets_only() {
        let (_d, s) = store();
        upsert_request(&s, &request(1, 1)).unwrap();
        upsert_request(&s, &request(2, 1)).unwrap();
        insert_pending_initial(&s, &pending(1, 9, Some(1), false)).unwrap();
        insert_pending_initial(&s, &pending(2, 9, Some(2), false)).unwrap();
        insert_pending_initial(&s, &pending(3, 8, None, false)).unwrap();
        assert!(delete_request(&s, fp(1)).unwrap());
        assert!(!delete_request(&s, fp(1)).unwrap());
        assert_eq!(get_request(&s, fp(1)).unwrap(), None);
        assert!(list_pending_by_fp(&s, fp(1)).unwrap().is_empty());
        assert_eq!(list_pending_by_fp(&s, fp(2)).unwrap().len(), 1);
        assert_eq!(count_unknown(&s).unwrap(), 1);
    }

    #[test]
    fn pending_initials_insert_list_count_delete() {
        let (_d, s) = store();
        let a = pending(1, 9, Some(1), false);
        assert!(insert_pending_initial(&s, &a).unwrap());
        // The same packet is held once.
        assert!(!insert_pending_initial(&s, &a).unwrap());
        insert_pending_initial(&s, &pending(2, 9, None, true)).unwrap();
        insert_pending_initial(&s, &pending(3, 8, None, false)).unwrap();
        assert_eq!(list_pending_by_fp(&s, fp(1)).unwrap(), vec![a.clone()]);
        assert_eq!(count_pending_for_fp(&s, fp(1)).unwrap(), 1);
        assert_eq!(count_unknown(&s).unwrap(), 2);
        let by_ik = list_pending_by_ik(&s, &[9; 32]).unwrap();
        assert_eq!(by_ik.len(), 2);
        assert_eq!(by_ik[0], a);
        assert_eq!(by_ik[1].fp, None);
        assert!(by_ik[1].invite);
        assert_eq!(by_ik[1], pending(2, 9, None, true));
        assert!(delete_pending(&s, PacketId([1; 16])).unwrap());
        assert!(!delete_pending(&s, PacketId([1; 16])).unwrap());
        assert_eq!(count_pending_for_fp(&s, fp(1)).unwrap(), 0);
    }

    #[test]
    fn unknown_packets_attach_to_a_request_by_key() {
        let (_d, s) = store();
        insert_pending_initial(&s, &pending(1, 9, None, false)).unwrap();
        insert_pending_initial(&s, &pending(2, 9, None, true)).unwrap();
        insert_pending_initial(&s, &pending(3, 8, None, false)).unwrap();
        insert_pending_initial(&s, &pending(4, 9, Some(5), false)).unwrap();
        let sealer = DeviceId([9; 16]);
        assert_eq!(
            attach_unknown_to_fp(&s, &[9; 32], fp(7), sealer).unwrap(),
            2
        );
        assert_eq!(count_pending_for_fp(&s, fp(7)).unwrap(), 2);
        // The packet already attached to another request is left alone.
        assert_eq!(count_pending_for_fp(&s, fp(5)).unwrap(), 1);
        assert_eq!(count_unknown(&s).unwrap(), 1);
        assert_eq!(
            attach_unknown_to_fp(&s, &[9; 32], fp(7), sealer).unwrap(),
            0
        );
    }

    #[test]
    fn packets_of_another_sealer_are_dropped_not_attached() {
        let (_d, s) = store();
        insert_pending_initial(&s, &pending(1, 9, Some(7), true)).unwrap();
        for id in 2..5 {
            let mut p = pending(id, 9, None, false);
            if id == 3 {
                // Same X25519 key, another signing key: another device.
                p.sealer = DeviceId([3; 16]);
            }
            insert_pending_initial(&s, &p).unwrap();
        }
        // Packet 3 was sealed by another device: dropped, takes no slot.
        let n = attach_unknown_to_fp(&s, &[9; 32], fp(7), DeviceId([9; 16])).unwrap();
        assert_eq!(n, 2);
        let held = list_pending_by_fp(&s, fp(7)).unwrap();
        let ids: Vec<u8> = held.iter().map(|p| p.packet_id.0[0]).collect();
        assert_eq!(ids, vec![1, 2, 4]);
        assert_eq!(count_unknown(&s).unwrap(), 0);
    }

    #[test]
    fn attaching_beyond_the_cap_drops_the_rest() {
        let (_d, s) = store();
        insert_pending_initial(&s, &pending(1, 9, Some(7), true)).unwrap();
        for id in 2..8 {
            insert_pending_initial(&s, &pending(id, 9, None, false)).unwrap();
        }
        assert_eq!(
            attach_unknown_to_fp(&s, &[9; 32], fp(7), DeviceId([9; 16])).unwrap(),
            3
        );
        let held: Vec<u8> = list_pending_by_fp(&s, fp(7))
            .unwrap()
            .iter()
            .map(|p| p.packet_id.0[0])
            .collect();
        // The oldest join the request; the others leave the queue.
        assert_eq!(held, vec![1, 2, 3, 4]);
        assert_eq!(count_unknown(&s).unwrap(), 0);
    }

    #[test]
    fn refusals_are_put_refreshed_and_deleted() {
        let (_d, s) = store();
        assert_eq!(get_refusal(&s, fp(1)).unwrap(), None);
        put_refusal(&s, fp(1), 50).unwrap();
        put_refusal(&s, fp(1), 60).unwrap();
        assert_eq!(get_refusal(&s, fp(1)).unwrap(), Some(60));
        assert!(delete_refusal(&s, fp(1)).unwrap());
        assert!(!delete_refusal(&s, fp(1)).unwrap());
        assert_eq!(get_refusal(&s, fp(1)).unwrap(), None);
    }

    #[test]
    fn invites_keep_their_acceptance_when_resent() {
        let (_d, s) = store();
        assert_eq!(get_invite(&s, fp(1)).unwrap(), None);
        assert!(!set_invite_accepted(&s, fp(1), 5).unwrap());
        put_invite_at(&s, fp(1), 10).unwrap();
        assert_eq!(
            get_invite(&s, fp(1)).unwrap(),
            Some(InviteRow {
                at: 10,
                accepted_at: None,
                message_id: None,
                auto_resends: 0
            })
        );
        assert!(set_invite_accepted(&s, fp(1), 20).unwrap());
        // The first acceptance date stays.
        assert!(set_invite_accepted(&s, fp(1), 25).unwrap());
        put_invite_at(&s, fp(1), 30).unwrap();
        assert_eq!(
            get_invite(&s, fp(1)).unwrap(),
            Some(InviteRow {
                at: 30,
                accepted_at: Some(20),
                message_id: None,
                auto_resends: 0
            })
        );
    }

    #[test]
    fn invite_packets_map_back_to_the_invited() {
        let (_d, s) = store();
        assert_eq!(invite_packet_fp(&s, PacketId([1; 16])).unwrap(), None);
        insert_invite_packet(&s, PacketId([1; 16]), fp(3)).unwrap();
        insert_invite_packet(&s, PacketId([1; 16]), fp(4)).unwrap();
        assert_eq!(
            invite_packet_fp(&s, PacketId([1; 16])).unwrap(),
            Some(fp(3))
        );
    }

    #[test]
    fn a_fresh_store_has_the_v6_tables() {
        let (_d, s) = store();
        for t in [
            "contact_requests",
            "pending_initials",
            "refused_requests",
            "invites",
            "invite_packets",
        ] {
            let n: i64 = s
                .conn()
                .query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0);
        }
    }
}
