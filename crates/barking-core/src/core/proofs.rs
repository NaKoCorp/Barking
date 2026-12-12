//! Proofs of received messages (anti-abuse spec §4.2): for each incoming
//! message shown, what a report needs to prove it later (`message_proofs`),
//! and the certificate of each device that sealed one (`proof_devices`), so
//! that a message stays provable after its sender drops that device. Both
//! leave with the message (triggers of the schema).

use rusqlite::{OptionalExtension, params};

use super::load_card;
use crate::envelope::{Envelope, Frank, Proof};
use crate::identity::{DeviceCertificate, DeviceId, Fingerprint};
use crate::store::{MessageId, Queries, arr, map_err, to_i64, to_u64};
use crate::{CoreError, Result};

/// Keeps the proof of `env`, shown as the message `message_id` of the
/// contact `from`, sealed by its device `device` for my device `me`; and
/// that device's certificate from the contact's card, once. What a contact
/// shows is always franked (`check_envelope`): an envelope without a frank
/// keeps nothing.
pub(super) fn record(
    q: &impl Queries,
    message_id: MessageId,
    from: Fingerprint,
    device: DeviceId,
    me: &DeviceId,
    env: &Envelope,
) -> Result<()> {
    let Some(proof) = Proof::of(env, device, me)? else {
        return Ok(());
    };
    q.conn()
        .execute(
            "INSERT OR IGNORE INTO message_proofs(message_id, device_id, envelope_id, sent_at, \
             salt, sig, body) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                message_id.0.as_slice(),
                device.0.as_slice(),
                proof.envelope_id.as_slice(),
                to_i64(proof.sent_at),
                proof.salt.as_slice(),
                proof.frank.sig.as_slice(),
                proof.body
            ],
        )
        .map_err(map_err)?;
    let Some(contact) = q.get_contact(from)? else {
        return Ok(());
    };
    let card = load_card(&contact.card)?;
    if let Some(cert) = card.devices.certs.iter().find(|c| c.device.id() == device) {
        let cert = postcard::to_allocvec(cert).map_err(|_| ser())?;
        q.conn()
            .execute(
                "INSERT OR IGNORE INTO proof_devices(device_id, certificate) VALUES (?1, ?2)",
                params![device.0.as_slice(), cert],
            )
            .map_err(map_err)?;
    }
    Ok(())
}

/// The proof kept for the message `message_id`, if any.
#[allow(dead_code)] // Read by the report (anti-abuse plan, lot 2) and the tests.
pub(crate) fn get(q: &impl Queries, message_id: MessageId) -> Result<Option<Proof>> {
    type Raw = (Vec<u8>, Vec<u8>, i64, Vec<u8>, Vec<u8>, Vec<u8>);
    let raw: Option<Raw> = q
        .conn()
        .query_row(
            "SELECT device_id, envelope_id, sent_at, salt, sig, body FROM message_proofs \
             WHERE message_id = ?1",
            params![message_id.0.as_slice()],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(map_err)?;
    raw.map(|(device, envelope_id, sent_at, salt, sig, body)| {
        Ok(Proof {
            device: DeviceId(arr(device)?),
            envelope_id: arr(envelope_id)?,
            sent_at: to_u64(sent_at),
            salt: arr(salt)?,
            frank: Frank { sig: arr(sig)? },
            body,
        })
    })
    .transpose()
}

/// The certificate kept for the device `device`, while a proof names it.
#[allow(dead_code)] // Read by the report (anti-abuse plan, lot 2) and the tests.
pub(crate) fn device_certificate(
    q: &impl Queries,
    device: DeviceId,
) -> Result<Option<DeviceCertificate>> {
    let raw: Option<Vec<u8>> = q
        .conn()
        .query_row(
            "SELECT certificate FROM proof_devices WHERE device_id = ?1",
            params![device.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    raw.map(|b| postcard::from_bytes(&b).map_err(|_| ser()))
        .transpose()
}

/// The proof of the invitation held for the contact request of `fp`: its
/// oldest held invite packet (anti-abuse spec §4.2).
#[allow(dead_code)] // Read by the report (anti-abuse plan, lot 2) and the tests.
pub(crate) fn invitation(q: &impl Queries, fp: Fingerprint) -> Result<Option<Proof>> {
    let raw: Option<Option<Vec<u8>>> = q
        .conn()
        .query_row(
            "SELECT proof FROM pending_initials WHERE fp = ?1 AND invite = 1 \
             ORDER BY received_at, rowid LIMIT 1",
            params![fp.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    raw.flatten()
        .map(|b| postcard::from_bytes(&b).map_err(|_| ser()))
        .transpose()
}

fn ser() -> CoreError {
    CoreError::Store("serialization".into())
}
