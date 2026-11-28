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

use rand_core::CryptoRng;
use zeroize::Zeroizing;

use super::send::{SealTime, Target, seal_for};
use super::{META_ROOT, delivery, load_card, log};
use crate::Result;
use crate::content::ExtContent;
use crate::envelope;
use crate::identity::{DeviceKeys, Fingerprint, RescueCert, RescueKeys, RootIdentity};
use crate::packet::PacketId;
use crate::store::{MessageId, Queries};
use crate::transparency::TransparencyEvent;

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

impl super::Core {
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
