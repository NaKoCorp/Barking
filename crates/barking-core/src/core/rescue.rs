//! Rescue certificates between contacts (spec §7.2).
//!
//! The rescue keys are derived from the root seed (`RescueKeys::from_seed`),
//! so only the device that holds `META_ROOT` has them: never stored, never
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

use rand_core::CryptoRng;
use rusqlite::params;
use zeroize::Zeroizing;

use super::send::{SealTime, Target, seal_for};
use super::{META_ROOT, delivery, load_card, log, sync};
use crate::Result;
use crate::contact::ContactCard;
use crate::content::{
    ExtContent, MAX_RESCUED, MAX_UNANSWERED_RESCUES, RescuedBody, RescuedMessage,
};
use crate::envelope;
use crate::identity::{DeviceKeys, Fingerprint, RescueCert, RescueKeys, RootIdentity};
use crate::packet::PacketId;
use crate::store::{Direction, MessageId, MessageStatus, Queries, map_err, to_i64};
use crate::transparency::{SyncKind, TransparencyEvent};

/// How long after its first deposit a message the contact has not
/// acknowledged makes a rescue copy due (spec §7.5, condition 1).
pub const RESCUE_AFTER_SECS: u64 = 48 * 3_600;
/// Least time between two rescue copies to a contact, for the account
/// (spec §7.5, condition 4).
pub const RESCUE_INTERVAL_SECS: u64 = 7 * 86_400;

/// Set once `announce_rescue_keys` has run with the root.
pub(super) const META_RESCUE_ANNOUNCED: &str = "rescue_keys_announced";
/// Prefix of the per-contact mark: the packets that carried my certificate
/// to this contact (`Vec<PacketId>`).
const META_RESCUE_SENT: &str = "rescue_key_sent/";

/// The root seed, on the device that holds it.
fn root_seed(q: &impl Queries) -> Result<Option<Zeroizing<[u8; 32]>>> {
    Ok(q.get_meta::<[u8; 32]>(META_ROOT)?.map(Zeroizing::new))
}

/// The rescue keys derived from the root seed, `None` on a device without
/// the root (a linked device, or one that handed the root over).
pub(super) fn own_rescue(q: &impl Queries) -> Result<Option<RescueKeys>> {
    root_seed(q)?
        .map(|seed| RescueKeys::from_seed(&seed))
        .transpose()
}

/// My certificate, `None` without the root.
fn own_cert(q: &impl Queries) -> Result<Option<RescueCert>> {
    let (Some(keys), Some(seed)) = (own_rescue(q)?, root_seed(q)?) else {
        return Ok(None);
    };
    Ok(Some(keys.cert(&RootIdentity::from_seed(&seed))))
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
    q.put_contact_rescue(from, &cert, now)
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
/// one.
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
                 WHERE d.message_id = m.message_id AND d.own = 0) <= ?4)",
            params![
                fp.0.as_slice(),
                Direction::Out as i64,
                MessageStatus::Received as i64,
                to_i64(deposited_by)
            ],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    Ok(waiting.then_some(unanswered))
}

/// The messages a rescue copy to `fp` may carry, oldest first, at most
/// `MAX_RESCUED`, with their row ids: my texts and replies to `fp` without
/// a receipt, never an ephemeral message nor a GIF (reactions are no
/// messages). Each has a delivery to the contact on this device, so that
/// its state follows the rescue packet (`recompute_message_status`).
fn rescuable(q: &impl Queries, fp: Fingerprint) -> Result<Vec<(i64, RescuedMessage)>> {
    let rows: Vec<i64> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT m.id FROM messages m \
                 WHERE m.contact_fp = ?1 AND m.direction = ?2 AND m.status <> ?3 \
                 AND m.placeholder = 0 AND m.ttl_secs IS NULL AND m.gif IS NULL \
                 AND EXISTS (SELECT 1 FROM deliveries d \
                     WHERE d.message_id = m.message_id AND d.own = 0) \
                 AND NOT EXISTS (SELECT 1 FROM deliveries d \
                     WHERE d.message_id = m.message_id AND d.own = 0 AND d.status = ?3) \
                 ORDER BY m.at, m.id LIMIT ?4",
            )
            .map_err(map_err)?;
        stmt.query_map(
            params![
                fp.0.as_slice(),
                Direction::Out as i64,
                MessageStatus::Received as i64,
                i64::try_from(MAX_RESCUED).unwrap_or(i64::MAX)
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
    let mut carried = rescuable(q, fp)?;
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

/// Applies a `SyncRescue { to, at, unanswered }` from one of my devices:
/// the last copy to `to` becomes the one of the later date (last writer
/// wins on `at`). Returns whether anything was written.
pub(super) fn apply_sync_rescue(
    q: &impl Queries,
    to: Fingerprint,
    at: u64,
    unanswered: u8,
) -> Result<bool> {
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
