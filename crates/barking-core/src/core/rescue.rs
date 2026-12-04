//! Rescue certificates between contacts (spec §7.2).
//!
//! The rescue keys are derived from the root seed (`RescueKeys::from_seed`),
//! so only the device that holds the root seed has them: never stored, never
//! sent to a linked device. What goes to a contact is the public certificate
//! (`RescueCert`: the rescue bundle, attested by the root), as a
//! `RescueKey` content. A contact verifies it against the root of the card
//! it holds for the sender, then keeps it by fingerprint.
//!
//! It is sent to a contact:
//! - when I accept its invitation (`send_rescue_key`);
//! - on the first authenticated packet I receive from it, unless it already
//!   got one (`send_rescue_key_once`): the per-contact mark in the meta table
//!   lists the packets sent, and counts only while one of them is acked or
//!   still queued, so a certificate that was deleted with a removed contact
//!   or expired unsent is sent again;
//! - once for every contact I had before this version (`announce_rescue_keys`).
//!
//! Without the root, none of this does anything.
//!
//! Rescue copies (spec §7.5): when a contact has not acknowledged a message
//! for `RESCUE_AFTER_SECS` after its first deposit, `send_rescues` seals my
//! card and up to `MAX_RESCUED` of the messages it has not received in a
//! fresh `Wire::Initial` to the rescue device of its certificate, in that
//! device's introduction mailbox (only the holders of the certificate can
//! compute it). Any of my devices sends them: only the contact's public
//! certificate is needed. The date and the unanswered count are shared with
//! my other devices (`SyncRescue`), so the account sends at most one copy
//! per `RESCUE_INTERVAL_SECS`.
//!
//! Receiving them (spec §7.6): the device that holds the root watches its
//! rescue device's introduction mailbox, opens what lands there with the
//! rescue keys (`rx_rescue`, no session, no ack) and hands the content to
//! `on_rescue`: a contact's messages are recorded and confirmed, an unknown
//! sender's become an invitation with held messages, the rest is dropped
//! in silence.

use rand_core::CryptoRng;
use rusqlite::params;

use super::log_limit::LogLimiter;
use super::receive::{
    PrekeySource, R_BAD_CONTENT, R_REQUEST_FORGED, R_UNDECRYPTABLE, R_UNEXPECTED, R_UNREADABLE,
    RxOut, quarantine, trial_open,
};
use super::send::{SealTime, Target, seal_for};
use super::{Core, ReceiveOutcome, contacts, delivery, load_card, log, requests, sync};
use crate::contact::ContactCard;
use crate::content::{
    ExtContent, MAX_REPLAYED, MAX_RESCUED, MAX_UNANSWERED_RESCUES, RescuedBody, RescuedMessage,
};
use crate::envelope::{self, Body, Wire, parse_wire};
use crate::identity::{
    DeviceKeys, DevicePublic, Fingerprint, RescueCert, RescueKeys, RootIdentity,
};
use crate::packet::{Packet, PacketId};
use crate::store::{
    ContactRow, Direction, MessageId, MessageInsert, MessageStatus, Queries, map_err, to_i64,
};
use crate::transparency::{RESCUE_HELD, RESCUE_RECORDED, SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

/// How long after its first deposit a message the contact has not
/// acknowledged makes a rescue copy due (spec §7.5, condition 1).
pub const RESCUE_AFTER_SECS: u64 = 48 * 3_600;
/// Least time between two rescue copies to a contact, for the account
/// (spec §7.5, condition 4).
pub const RESCUE_INTERVAL_SECS: u64 = 7 * 86_400;

/// Oldest a message may be (from its `sent_at`) to be rescued (ruling R58):
/// the 8-day ack window, a packet's lifetime and the ack grace. The rescue
/// path recovers the messages I still await an ack for; an older unacked
/// one is never carried, so that a copy never brings back long-dead texts.
pub const RESCUE_MAX_AGE_SECS: u64 =
    crate::packet::DEFAULT_TTL_SECS + crate::packet::ACK_GRACE_SECS;
/// Oldest a message may be (from its `sent_at`) to make a rescue copy due
/// (ruling R60): the first copy at `RESCUE_AFTER_SECS`, the second a
/// `RESCUE_INTERVAL_SECS` later, with margin. The second copy of a lost
/// message is past `RESCUE_MAX_AGE_SECS`, so it carries my card alone; a
/// message months old triggers nothing.
pub const RESCUE_TRIGGER_MAX_AGE_SECS: u64 = 17 * 86_400;

/// Set once `announce_rescue_keys` has run with the root.
pub(super) const META_RESCUE_ANNOUNCED: &str = "rescue_keys_announced";
/// Prefix of the per-contact mark: the packets that carried my certificate
/// to this contact (`Vec<PacketId>`).
const META_RESCUE_SENT: &str = "rescue_key_sent/";

/// My rescue certificate, cached (it is public) while the root is
/// unlocked, so that a device whose root is sealed (security review M4)
/// still hands it to a new contact.
pub(super) const META_RESCUE_CERT: &str = "rescue_cert";

/// Caches the certificate of `rescue`, attested by `root`, when both are
/// at hand; forgets it when this device no longer holds the root.
pub(super) fn cache_cert(
    q: &impl Queries,
    root: Option<&RootIdentity>,
    rescue: Option<&RescueKeys>,
) -> Result<()> {
    if let (Some(root), Some(rescue)) = (root, rescue) {
        let cert = rescue.cert(root);
        if q.get_meta::<RescueCert>(META_RESCUE_CERT)?.as_ref() != Some(&cert) {
            q.put_meta(META_RESCUE_CERT, &cert)?;
        }
    } else if !super::root_lock::holds_seed(q)? {
        q.delete_meta(META_RESCUE_CERT)?;
    }
    Ok(())
}

/// My certificate, `None` on a device that does not hold the root (or
/// whose root was never unlocked since this version).
pub(super) fn own_cert(q: &impl Queries) -> Result<Option<RescueCert>> {
    if !super::root_lock::holds_seed(q)? {
        return Ok(None);
    }
    q.get_meta::<RescueCert>(META_RESCUE_CERT)
}

fn sent_key(to: Fingerprint) -> String {
    let hex: String = to.0.iter().map(|b| format!("{b:02x}")).collect();
    format!("{META_RESCUE_SENT}{hex}")
}

/// Seals my certificate for the devices of the contact `to`, with a delivery
/// per packet (so that its ack clears the send queue) and the "sent" mark.
/// Returns the number of packets; 0, nothing written, without the root, for
/// an unknown or blocked contact, or when no device is reachable. Never an
/// error because of the contact: only storage errors.
fn seal_cert(
    q: &impl Queries,
    device: &DeviceKeys,
    to: Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<usize> {
    let Some(cert) = own_cert(q)? else {
        return Ok(0);
    };
    if q.get_contact(to)?.is_none() || q.block_state(to)?.blocked {
        return Ok(0);
    }
    let body = ExtContent::RescueKey { cert }.to_body();
    if !envelope::fits_in_packet(&body) {
        return Ok(0);
    }
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    let message_id = MessageId(id);
    let sealed = seal_for(
        q,
        device,
        &Target::Contact(to),
        &body,
        message_id,
        SealTime::at(now),
        rng,
    )?;
    for (packet, peer) in &sealed {
        q.add_delivery(
            message_id,
            packet.id,
            *peer,
            false,
            now,
            delivery::packet_size(packet),
        )?;
    }
    if !sealed.is_empty() {
        let ids: Vec<PacketId> = sealed.iter().map(|(p, _)| p.id).collect();
        q.put_meta(&sent_key(to), &ids)?;
    }
    Ok(sealed.len())
}

/// Sends my certificate to the contact `to` (queued in the send queue).
/// Does nothing without the root.
pub(super) fn send_rescue_key(
    q: &impl Queries,
    device: &DeviceKeys,
    to: Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    seal_cert(q, device, to, now, rng).map(drop)
}

/// `send_rescue_key`, unless my certificate was already sent to `to`: for
/// the first authenticated packet of a contact.
pub(super) fn send_rescue_key_once(
    q: &impl Queries,
    device: &DeviceKeys,
    to: Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    if still_sent(q, to, now)? {
        return Ok(());
    }
    send_rescue_key(q, device, to, now, rng)
}

/// My certificate counts as sent to `to` while one of the packets that
/// carried it was acked, or is still in the send queue and unexpired.
fn still_sent(q: &impl Queries, to: Fingerprint, now: u64) -> Result<bool> {
    let Some(ids) = q.get_meta::<Vec<PacketId>>(&sent_key(to))? else {
        return Ok(false);
    };
    for id in ids {
        if q.delivery_acked(id)? {
            return Ok(true);
        }
        let queued: i64 = q
            .conn()
            .query_row(
                "SELECT count(*) FROM outbox WHERE packet_id = ?1 AND expires_at >= ?2",
                rusqlite::params![id.0.as_slice(), i64::try_from(now).unwrap_or(i64::MAX)],
                |r| r.get(0),
            )
            .map_err(crate::store::map_err)?;
        if queued > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The certificate `cert` received from the contact `from`: stored if it is
/// valid and attested by the root of the card I hold for `from`, otherwise
/// refused and logged (no content). A packet from someone who is not (or no
/// longer) a contact has no effect.
pub(super) fn on_rescue_key(
    q: &impl Queries,
    from: Fingerprint,
    cert: RescueCert,
    now: u64,
) -> Result<()> {
    let Some(contact) = q.get_contact(from)? else {
        return Ok(());
    };
    let card = load_card(&contact.card)?;
    if cert.verify(&card.devices.root).is_err() {
        return log(q, now, None, &TransparencyEvent::RescueKeyRefused { from });
    }
    // A contact's first certificate makes my backup due; a different one
    // later does not (it goes with the next write). The derivation is
    // deterministic, so an honest contact never changes it, while a contact
    // free to send new ones could trigger my writes at will and match
    // their timing to my slot (security review, write jitter residual).
    let first = q.contact_rescue(from)?.is_none();
    q.put_contact_rescue(from, &cert, now)?;
    if first {
        super::backup::mark_dirty(q, now)?;
    }
    Ok(())
}

fn random_message_id(rng: &mut impl CryptoRng) -> MessageId {
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    MessageId(id)
}

/// The unanswered count of the copy a rescue to `fp` would be, if one is due
/// at `now` (spec §7.5, conditions 1 to 5): one of my messages to `fp` has
/// no receipt although a node first accepted it at least
/// `RESCUE_AFTER_SECS` ago, `fp` acknowledged one of my packets before, I
/// hold its rescue certificate, the last copy (from any of my devices) is
/// at least `RESCUE_INTERVAL_SECS` old, and fewer than
/// `MAX_UNANSWERED_RESCUES` went unanswered. A blocked contact never gets
/// one. Only a message sent within `RESCUE_TRIGGER_MAX_AGE_SECS` counts
/// (R60); what the copy carries is bounded apart (`rescuable`, R58).
pub(super) fn rescue_due(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<Option<u8>> {
    let unanswered = match q.rescue_send(fp)? {
        None => 0,
        Some((at, _)) if now.saturating_sub(at) < RESCUE_INTERVAL_SECS => return Ok(None),
        Some((_, unanswered)) => unanswered,
    };
    if unanswered >= MAX_UNANSWERED_RESCUES
        || !q.ever_acked(fp)?
        || q.contact_rescue(fp)?.is_none()
        || q.block_state(fp)?.blocked
    {
        return Ok(None);
    }
    let Some(deposited_by) = now.checked_sub(RESCUE_AFTER_SECS) else {
        return Ok(None);
    };
    // A message deposited then failed (`NotDelivered`) still counts: its
    // first deposit is kept.
    let waiting: bool = q
        .conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM messages m \
             WHERE m.contact_fp = ?1 AND m.direction = ?2 AND m.status <> ?3 \
             AND NOT EXISTS (SELECT 1 FROM deliveries d \
                 WHERE d.message_id = m.message_id AND d.own = 0 AND d.status = ?3) \
             AND (SELECT min(d.deposited_at) FROM deliveries d \
                 WHERE d.message_id = m.message_id AND d.own = 0) <= ?4 \
             AND m.at >= ?5)",
            params![
                fp.0.as_slice(),
                Direction::Out as i64,
                MessageStatus::Received as i64,
                to_i64(deposited_by),
                to_i64(now.saturating_sub(RESCUE_TRIGGER_MAX_AGE_SECS))
            ],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    Ok(waiting.then_some(unanswered))
}

/// The messages a rescue copy to `fp` may carry, oldest first, at most
/// `MAX_RESCUED`, with their row ids: my texts and replies to `fp` without
/// a receipt, never an ephemeral message nor a GIF (reactions are no
/// messages), sent within `RESCUE_MAX_AGE_SECS` of `now` (R58). Each has a
/// delivery to the contact on this device, so that its state follows the
/// rescue packet (`recompute_message_status`).
fn rescuable(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<Vec<(i64, RescuedMessage)>> {
    let rows: Vec<i64> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT m.id FROM messages m \
                 WHERE m.contact_fp = ?1 AND m.direction = ?2 AND m.status <> ?3 \
                 AND m.placeholder = 0 AND m.ttl_secs IS NULL AND m.media IS NULL \
                 AND EXISTS (SELECT 1 FROM deliveries d \
                     WHERE d.message_id = m.message_id AND d.own = 0) \
                 AND NOT EXISTS (SELECT 1 FROM deliveries d \
                     WHERE d.message_id = m.message_id AND d.own = 0 AND d.status = ?3) \
                 AND m.at >= ?5 \
                 ORDER BY m.at, m.id LIMIT ?4",
            )
            .map_err(map_err)?;
        stmt.query_map(
            params![
                fp.0.as_slice(),
                Direction::Out as i64,
                MessageStatus::Received as i64,
                i64::try_from(MAX_RESCUED).unwrap_or(i64::MAX),
                to_i64(now.saturating_sub(RESCUE_MAX_AGE_SECS))
            ],
            |r| r.get(0),
        )
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?
    };
    let mut out = Vec::with_capacity(rows.len());
    for id in rows {
        let Some(row) = q.message_by_row(id)? else {
            continue;
        };
        let body = match row.reply_ref {
            Some(reply_to) => RescuedBody::Reply {
                text: row.body,
                reply_to,
            },
            None => RescuedBody::Text(row.body),
        };
        out.push((
            id,
            RescuedMessage {
                id: row.message_id,
                sent_at: row.at,
                body,
            },
        ));
    }
    Ok(out)
}

/// Seals a rescue copy to `fp`: `card` and the messages `rescuable` gives,
/// the newest dropped until the content fits in a packet (none at worst).
/// Then, in the caller's transaction: the rescue packet and its messages
/// (`Rescued` from now on, `rescue_sent_at` = `now`), the account's last
/// copy (`unanswered` + 1), the log, and a `SyncRescue` for my other
/// devices. `false`, nothing written, if nothing could be sealed (even the
/// card alone too large, or the rescue device's keys unusable).
#[allow(clippy::too_many_arguments)]
fn send_rescue(
    q: &impl Queries,
    device: &DeviceKeys,
    card: &ContactCard,
    fp: Fingerprint,
    unanswered: u8,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<bool> {
    let mut carried = rescuable(q, fp, now)?;
    let body = loop {
        let body = ExtContent::Rescue {
            card: Box::new(card.clone()),
            messages: carried.iter().map(|(_, m)| m.clone()).collect(),
        }
        .to_body();
        if envelope::fits_in_packet(&body) {
            break body;
        }
        if carried.pop().is_none() {
            return Ok(false);
        }
    };
    let sealed = seal_for(
        q,
        device,
        &Target::Rescue(fp),
        &body,
        random_message_id(rng),
        SealTime::at(now),
        rng,
    )?;
    if sealed.is_empty() {
        return Ok(false);
    }
    let ids: Vec<MessageId> = carried.iter().map(|(_, m)| m.id).collect();
    for (packet, _) in &sealed {
        q.insert_rescue_packet(packet.id, fp, now, &ids)?;
    }
    for (row, m) in &carried {
        q.set_rescue_sent_at(m.id, now)?;
        delivery::recompute_message_status(q, m.id)?;
        q.note_change(fp, *row);
    }
    let unanswered = unanswered.saturating_add(1);
    q.put_rescue_send(fp, now, unanswered)?;
    log(
        q,
        now,
        None,
        &TransparencyEvent::RescueSent {
            to: fp,
            messages: u8::try_from(carried.len()).unwrap_or(u8::MAX),
        },
    )?;
    let copy = ExtContent::SyncRescue {
        to: fp,
        at: now,
        unanswered,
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
    )?;
    Ok(true)
}

/// Furthest ahead of the clock the date of a `SyncRescue` may be: a copy
/// dated later (a device with a skewed clock, or a compromised one) is
/// taken at `now + RESCUE_SYNC_MAX_LEAD_SECS`, so that it cannot hold back
/// the rescue copies to a contact for longer than one interval.
const RESCUE_SYNC_MAX_LEAD_SECS: u64 = 3_600;

/// Applies a `SyncRescue { to, at, unanswered }` from one of my devices,
/// received at `now`: the last copy to `to` becomes the one of the later
/// date (last writer wins on `at`, capped at `RESCUE_SYNC_MAX_LEAD_SECS`
/// ahead of `now`). Returns whether anything was written.
pub(super) fn apply_sync_rescue(
    q: &impl Queries,
    to: Fingerprint,
    at: u64,
    unanswered: u8,
    now: u64,
) -> Result<bool> {
    let at = at.min(now.saturating_add(RESCUE_SYNC_MAX_LEAD_SECS));
    if q.rescue_send(to)?.is_some_and(|(last, _)| last >= at) {
        return Ok(false);
    }
    q.put_rescue_send(to, at, unanswered)?;
    Ok(true)
}

impl super::Core {
    /// Sends a rescue copy to every contact one is due to (`rescue_due`,
    /// spec §7.5), each in a fresh `Wire::Initial` to the contact's rescue
    /// device: my current card and up to `MAX_RESCUED` of my texts and
    /// replies it has not acknowledged, oldest first. The packet goes to
    /// the send queue with its own row (`rescue_packets`, expiry 7 days), no
    /// delivery; its messages are `Rescued` while it is out. Everything is
    /// written in one transaction. Returns the number of copies sealed. To
    /// be called by the synchronisation, beside `expire_due`.
    pub fn send_rescues(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<u32> {
        self.ensure_active()?;
        // My card is signed (or read) only when a copy is due.
        let mut any = false;
        for row in self.store.list_contacts()? {
            if rescue_due(&self.store, row.fp, now)?.is_some() {
                any = true;
                break;
            }
        }
        if !any {
            return Ok(0);
        }
        let card = self.current_card()?;
        let super::Core { store, device, .. } = self;
        store.transaction(|tx| {
            let mut sent = 0;
            for row in tx.list_contacts()? {
                if let Some(unanswered) = rescue_due(tx, row.fp, now)?
                    && send_rescue(tx, device, &card, row.fp, unanswered, now, rng)?
                {
                    sent += 1;
                }
            }
            Ok(sent)
        })
    }

    /// Sends my rescue certificate to every contact, once: contacts made
    /// before this version never got it. Does nothing, and is not marked
    /// done, on a device without the root, so that a device that becomes the
    /// administrator later still announces. A blocked contact, or one with no
    /// reachable device, is skipped. Returns the number of contacts a
    /// certificate was queued for. To be called by the synchronisation.
    pub fn announce_rescue_keys(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<u32> {
        self.ensure_active()?;
        let super::Core { store, device, .. } = self;
        store.transaction(|tx| {
            if tx.get_meta::<bool>(META_RESCUE_ANNOUNCED)?.is_some() || own_cert(tx)?.is_none() {
                return Ok(0);
            }
            let mut sent = 0;
            for row in tx.list_contacts()? {
                if seal_cert(tx, device, row.fp, now, rng)? > 0 {
                    sent += 1;
                }
            }
            tx.put_meta(META_RESCUE_ANNOUNCED, &true)?;
            Ok(sent)
        })
    }
}

/// What `on_rescue` did with a rescue copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RescueOutcome {
    /// From a contact: this many of its messages were new here and are now
    /// in the conversation.
    Recorded(u32),
    /// From someone who is not a contact: its request was created or
    /// updated, and this many messages were newly held with it.
    Held(u32),
    /// Dropped in silence: no request, no notification, no log.
    Dropped(DropReason),
}

/// Why a rescue copy was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    /// The card is not signed by its root, does not list the device that
    /// sealed the copy, or cannot be a contact's (`check_card`).
    Forged,
    /// The sender is blocked.
    Blocked,
    /// The sender was removed (`contact_clock.removed`, not a contact, not
    /// blocked).
    Removed,
    /// The sender was refused after the copy was sealed.
    Refused,
    /// Beyond the caps of the requests. Like every authenticated copy, it
    /// is marked seen: never reconsidered once room frees up.
    Caps,
}

/// A packet in my rescue device's introduction mailbox (spec §7.6), in the
/// receive transaction, past `is_seen`: opened as the responder of its
/// Initial with the rescue keys (`trial_open`, on a copy of the key-packet
/// secrets: no session is written), then handed to `on_rescue`. Only a
/// `Rescue` content is taken; anything else, or a packet that does not
/// open, is quarantined. Never acked.
///
/// An authenticated copy is marked seen whatever `on_rescue` decides: nodes
/// keep it until it expires, and it must not be taken in (nor answered)
/// again on every poll. Its identifier is bound to its content
/// (`check_envelope`), so marking it hides no other packet. Except (spec
/// B7, F36): a copy whose card is older than that of a request already
/// stored, from a device the stored card does not list, is quarantined
/// (`R_REQUEST_FORGED`) before anything is written.
///
/// Outcome: `Rescued` for a contact's copy, `ContactRequest` for one that
/// went to a request (`notify` when that request's notification date moved),
/// `Ignored` for a copy dropped.
#[allow(clippy::too_many_arguments)]
pub(super) fn rx_rescue(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    device: &DeviceKeys,
    keys: &RescueKeys,
    packet: &Packet,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let (ek, kem_ct, sealed_init, msg) = match parse_wire(&packet.payload) {
        Err(_) => return quarantine(q, limiter, packet, now, R_UNREADABLE),
        Ok(Wire::Initial {
            ek,
            kem_ct,
            sealed_init,
            msg,
        }) => (ek, kem_ct, sealed_init, msg),
        Ok(_) => return quarantine(q, limiter, packet, now, R_UNEXPECTED),
    };
    // The rescue bundle's fixed ML-KEM key (spec §5.8): never rotated.
    let kem = [keys.prekeys.pq_dk()];
    let Ok(init) = envelope::open_initial(&keys.device, kem, &ek, &kem_ct, &sealed_init) else {
        return quarantine(q, limiter, packet, now, R_UNDECRYPTABLE);
    };
    // The sealing device names itself: the card has to list it.
    let sender = init.initiator();
    let (env, _) = match trial_open(
        q,
        &keys.device,
        PrekeySource::Fixed(&keys.prekeys),
        packet,
        &init,
        &sender,
        &msg,
        now,
    )? {
        Ok(env) => env,
        Err(reason) => return quarantine(q, limiter, packet, now, reason),
    };
    let (card, messages) = match &env.body {
        Body::Ext { kind, data, .. } => match ExtContent::decode(*kind, data) {
            Ok(Some(ExtContent::Rescue { card, messages })) => (card, messages),
            Ok(_) => return quarantine(q, limiter, packet, now, R_UNEXPECTED),
            Err(_) => return quarantine(q, limiter, packet, now, R_BAD_CONTENT),
        },
        _ => return quarantine(q, limiter, packet, now, R_UNEXPECTED),
    };
    if requests::old_card_from_unlisted(q, &card, &sender)? {
        return quarantine(q, limiter, packet, now, R_REQUEST_FORGED);
    }
    // Marked seen whatever comes next, a copy dropped for `Caps` included:
    // it is never reconsidered when room frees up (the sender's next copy,
    // a week later at most, may be).
    q.mark_seen(packet.id, now)?;
    let fp = card.fingerprint();
    let before = requests::get_request(q, fp)?;
    // Not received yet: the messages a contact's copy may add.
    let mut fresh: Vec<RescuedMessage> = Vec::new();
    for m in &messages {
        if !q.inbound_has_message(MessageId::incoming(&fp, &m.id.0))? {
            fresh.push(m.clone());
        }
    }
    let outcome = on_rescue(q, device, sender, *card, messages, env.sent_at, now, rng)?;
    let out = match outcome {
        RescueOutcome::Recorded(messages) => ReceiveOutcome::Rescued {
            from: fp,
            alias: Core::alias_in(q, fp)?,
            messages,
            text: newest_recorded(q, fp, &fresh, now)?,
        },
        RescueOutcome::Held(_) => {
            let after = requests::get_request(q, fp)?;
            ReceiveOutcome::ContactRequest {
                contact: fp,
                resent: before.is_some(),
                notify: after.map(|r| r.last_notified) != before.map(|r| r.last_notified),
            }
        }
        RescueOutcome::Dropped(_) => ReceiveOutcome::Ignored,
    };
    Ok(out)
}

/// The text of the newest of `fresh` (messages of `fp` not received before
/// the copy) that is now in the conversation, for a notification: one the
/// copy did not add (deleted here before, so tombstoned) never shows.
/// Empty when none was added.
fn newest_recorded(
    q: &impl Queries,
    fp: Fingerprint,
    fresh: &[RescuedMessage],
    now: u64,
) -> Result<String> {
    let mut newest: Option<&RescuedMessage> = None;
    for m in fresh {
        if q.message_in(fp, MessageId::incoming(&fp, &m.id.0), now)?
            .is_some()
            && newest.is_none_or(|n| m.sent_at >= n.sent_at)
        {
            newest = Some(m);
        }
    }
    Ok(newest.map_or_else(String::new, |m| match &m.body {
        RescuedBody::Text(text) | RescuedBody::Reply { text, .. } => text.clone(),
    }))
}

/// A rescue copy opened with my rescue keys (spec §7.6): `card` and
/// `messages`, sealed at `sent_at` by the device `sender`. In this order:
///
/// 1. checks: `card` is signed by its root and lists `sender`; from someone
///    who is not a contact it must also pass `check_card`, and with a
///    request already stored, a card older than the stored one must come
///    from a device the stored card lists (`old_card_from_unlisted`, spec
///    B7). Otherwise `Forged`;
/// 2. a blocked sender (`drops(sent_at)`, as an invite) is `Blocked`; one
///    removed (`contact_clock.removed`, not a contact, not blocked) is
///    `Removed`;
/// 3. a sender refused at or after `sent_at` is `Refused` (spec of the
///    requests §7.1, step 3: the copy, like an invite, must be sealed after
///    the last refusal);
/// 4. a contact: its card is applied if newer (as `on_contact_device`),
///    `sender` must be listed by the card that stands, otherwise `Forged`;
///    the messages new here are recorded as received with their original
///    date (`record_rescued`), then `REQUEST_ACCEPTED` lists every message
///    the copy carried (I hold them all now) and my rescue certificate
///    follows: `Recorded`;
/// 5. someone else: its request is created or updated, marked
///    `via_rescue`, the messages held (`requests::hold_rescue`): `Held`,
///    or `Caps` beyond the caps of the requests.
///
/// Nothing is acked. Logged (`RescueReceived`) when recorded or held, never
/// when dropped. Only storage errors are returned.
#[allow(clippy::too_many_arguments)]
pub(super) fn on_rescue(
    q: &impl Queries,
    device: &DeviceKeys,
    sender: DevicePublic,
    card: ContactCard,
    messages: Vec<RescuedMessage>,
    sent_at: u64,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RescueOutcome> {
    use DropReason::{Blocked, Caps, Forged, Refused, Removed};
    // A carried message is dated within the rescue window before the copy
    // was sealed: an earlier or later date is taken at the bound, so that a
    // sender cannot slip messages years back into the conversation
    // (security review F2). An honest copy carries nothing older.
    let mut messages = messages;
    for m in &mut messages {
        m.sent_at = m
            .sent_at
            .clamp(sent_at.saturating_sub(RESCUE_MAX_AGE_SECS), sent_at);
    }
    let fp = card.fingerprint();
    let contact = q.get_contact(fp)?;
    if card.verify().is_err() || !requests::lists(&card, &sender) {
        return Ok(RescueOutcome::Dropped(Forged));
    }
    if contact.is_none() {
        match contacts::check_card(q, &card) {
            Ok(_) => {}
            Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
            Err(_) => return Ok(RescueOutcome::Dropped(Forged)),
        }
        if requests::old_card_from_unlisted(q, &card, &sender)? {
            return Ok(RescueOutcome::Dropped(Forged));
        }
    }
    let block = q.block_state(fp)?;
    if block.drops(sent_at) {
        return Ok(RescueOutcome::Dropped(Blocked));
    }
    if contact.is_none() && !block.blocked && q.contact_clock(fp)?.is_some_and(|c| c.removed) {
        return Ok(RescueOutcome::Dropped(Removed));
    }
    if requests::get_refusal(q, fp)?.is_some_and(|at| sent_at <= at) {
        return Ok(RescueOutcome::Dropped(Refused));
    }
    let outcome = match contact {
        Some(current) => {
            record_from_contact(q, device, &current, &card, &sender, &messages, now, rng)?
        }
        None => match requests::hold_rescue(q, &card, sender.id(), &messages, now)? {
            Some(held) => RescueOutcome::Held(held),
            None => RescueOutcome::Dropped(Caps),
        },
    };
    let code = match outcome {
        RescueOutcome::Recorded(_) => RESCUE_RECORDED,
        RescueOutcome::Held(_) => RESCUE_HELD,
        RescueOutcome::Dropped(_) => return Ok(outcome),
    };
    log(
        q,
        now,
        None,
        &TransparencyEvent::RescueReceived {
            from: fp,
            outcome: code,
        },
    )?;
    Ok(outcome)
}

/// Least time between two answers (`REQUEST_ACCEPTED`) to the rescue
/// copies of one contact.
const RESCUE_REPLY_INTERVAL_SECS: u64 = 3_600;
/// Prefix of the per-contact date of my last answer to a rescue copy.
const META_RESCUE_REPLY: &str = "rescue_reply/";

fn reply_key(fp: Fingerprint) -> String {
    let hex: String = fp.0.iter().map(|b| format!("{b:02x}")).collect();
    format!("{META_RESCUE_REPLY}{hex}")
}

/// Whether a rescue copy of `fp` may be answered at `now`.
fn reply_due(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<bool> {
    Ok(q.get_meta::<u64>(&reply_key(fp))?
        .is_none_or(|at| now.saturating_sub(at) >= RESCUE_REPLY_INTERVAL_SECS || at > now))
}

/// Step 4 of `on_rescue`, for the contact `current`.
#[allow(clippy::too_many_arguments)]
fn record_from_contact(
    q: &impl Queries,
    device: &DeviceKeys,
    current: &ContactRow,
    card: &ContactCard,
    sender: &DevicePublic,
    messages: &[RescuedMessage],
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RescueOutcome> {
    let fp = current.fp;
    match contacts::verify_card_update(q, current, card)? {
        Ok(contacts::CardUpdate::Newer(verified)) => {
            let (added, removed) =
                contacts::apply_card_update(q, device, current, card, verified, now, rng)?;
            log(
                q,
                now,
                None,
                &TransparencyEvent::ContactCardUpdated {
                    contact: fp,
                    alias: current.alias.clone(),
                    added: u32::try_from(added.len()).unwrap_or(u32::MAX),
                    removed,
                },
            )?;
            sync::send_own_card(q, device, fp, &added, now, rng)?;
        }
        // An older card (or the same): the one I hold stands, and must list
        // the sender too, or a revoked device could replay an old card.
        Ok(contacts::CardUpdate::Superseded) => {
            if !requests::lists(&load_card(&current.card)?, sender) {
                return Ok(RescueOutcome::Dropped(DropReason::Forged));
            }
        }
        Err(_) => return Ok(RescueOutcome::Dropped(DropReason::Forged)),
    }
    let mut recorded = 0u32;
    for m in messages {
        if record_rescued(q, fp, m, now)? {
            recorded += 1;
        }
    }
    // The answer is sealed for every device of the contact: at most one per
    // `RESCUE_REPLY_INTERVAL_SECS`, so that a contact sending copies in a
    // loop cannot make me deposit many packets for each of its (security
    // review F1). An honest contact sends one copy a week.
    if reply_due(q, fp, now)? {
        let replayed: Vec<MessageId> = messages.iter().map(|m| m.id).take(MAX_REPLAYED).collect();
        requests::send_request_accepted(q, device, fp, replayed, now, rng)?;
        q.put_meta(&reply_key(fp), &now)?;
    }
    send_rescue_key_once(q, device, fp, now, rng)?;
    Ok(RescueOutcome::Recorded(recorded))
}

/// Records the rescued message `m` of the contact `fp` in the conversation,
/// as received, dated when it was sent (never later than `now`). Its stored
/// identifier is the one the original packet would give
/// (`MessageId::incoming`), so whichever of the two comes second is a
/// duplicate (`inbound`). A rescue copy carries several messages under one
/// packet identifier: each is noted in `inbound` under its stored
/// identifier instead, which no packet has. Returns whether it was added (a
/// message received or deleted before is not).
pub(super) fn record_rescued(
    q: &impl Queries,
    fp: Fingerprint,
    m: &RescuedMessage,
    now: u64,
) -> Result<bool> {
    let stored = MessageId::incoming(&fp, &m.id.0);
    if q.inbound_has_message(stored)? {
        return Ok(false);
    }
    let (text, reply_ref) = match &m.body {
        RescuedBody::Text(text) => (text.clone(), None),
        RescuedBody::Reply { text, reply_to } => (text.clone(), Some(*reply_to)),
    };
    let inserted = q.insert_message_row(&MessageInsert {
        contact_fp: fp,
        direction: Direction::In,
        body: text,
        status: MessageStatus::Received,
        at: m.sent_at.min(now),
        message_id: stored,
        wire_id: Some(m.id.0),
        reply_to: reply_ref.map(|r| r.resolve(false, &fp)),
        reply_ref,
        placeholder: false,
        ttl_secs: None,
        seen_at: None,
        expire_at: None,
        media: None,
    })?;
    q.record_inbound(PacketId(stored.0), stored, fp)?;
    Ok(inserted)
}

/// Records the rescued messages held for `fp`, now a contact whose final
/// card is `card`, in its conversation (`record_rescued`: received, dated
/// when sent), then drops them, in the caller's transaction (spec §7.7,
/// step 2). Only a message whose copy was sealed by a device `card` lists
/// is recorded (spec B7, F8: a device revoked since sealed the others); a
/// held body that cannot be read back is dropped with the others. Returns
/// the envelope identifiers of every message recorded or already in the
/// conversation, oldest first: the ones `REQUEST_ACCEPTED` lists, as for a
/// copy from a contact.
pub(super) fn record_held(
    q: &impl Queries,
    fp: Fingerprint,
    card: &ContactCard,
    now: u64,
) -> Result<Vec<MessageId>> {
    let mut ids = Vec::new();
    for held in q.held_for(fp)? {
        if !card
            .devices
            .certs
            .iter()
            .any(|c| c.device.id() == held.sealer)
        {
            continue;
        }
        let Ok(body) = postcard::from_bytes::<RescuedBody>(&held.body) else {
            continue;
        };
        let m = RescuedMessage {
            id: held.id,
            sent_at: held.sent_at,
            body,
        };
        record_rescued(q, fp, &m, now)?;
        ids.push(held.id);
    }
    q.drop_held(fp)?;
    Ok(ids)
}
