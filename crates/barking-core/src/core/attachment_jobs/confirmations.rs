//! Confirmations of reception: sealed by the recipient, recorded by the
//! device holding the deletion key.

use rand_core::CryptoRng;
use rusqlite::params;

use super::Row;
use crate::Result;
use crate::content::ExtContent;
use crate::core::send::Target;
use crate::core::sync;
use crate::identity::{DeviceId, DeviceKeys, Fingerprint};
use crate::store::{Direction, Queries, map_err, to_i64};

/// Seals `AttachmentReceived { ids: [its wire id] }` for the sender of
/// the received attachment `row`, just downloaded (plan, "confirmations"):
/// to the contact's devices (`Target::Contact`), or to my other devices
/// (`Target::OwnDevices`) for the copy of a message I sent from another
/// one. Queued without a message row (`seal_rowless`): its ack only clears
/// it. Nothing for a sender no longer a contact or blocked (nothing goes
/// to a blocked contact): its nodes erase the chunks at expiry.
pub(super) fn seal_confirmation(
    q: &impl Queries,
    device: &DeviceKeys,
    me: Fingerprint,
    row: &Row,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let Some(sender) = row.sender_fp else {
        return Ok(());
    };
    let target = if sender == me {
        Target::OwnDevices
    } else {
        if q.get_contact(sender)?.is_none() || q.block_state(sender)?.blocked {
            return Ok(());
        }
        Target::Contact(sender)
    };
    let body = ExtContent::AttachmentReceived {
        ids: vec![row.wire_id],
    }
    .to_body();
    sync::seal_rowless(q, device, &target, &body, now, rng)?;
    Ok(())
}

/// Applies an `AttachmentReceived` from `from`'s device `device` (a
/// contact's, or one of mine), received at `now`: on the device holding
/// the deletion key, each attachment of `ids` that expects this device
/// (`attachment_expected`, account and device) gets `confirmed_at = now`,
/// the first confirmation kept. Anything else (an unknown id, a device
/// not expected, such as one linked after the send, an attachment I did
/// not send from here) is ignored.
pub(in crate::core) fn record_confirmations(
    q: &impl Queries,
    from: Fingerprint,
    device: DeviceId,
    ids: &[[u8; 16]],
    now: u64,
) -> Result<()> {
    for id in ids {
        q.conn()
            .execute(
                "UPDATE attachment_expected SET confirmed_at = ?4 \
                 WHERE confirmed_at IS NULL AND account = ?2 AND device = ?3 \
                 AND attachment IN (SELECT id FROM attachments \
                     WHERE wire_id = ?1 AND direction = ?5 AND delete_key IS NOT NULL)",
                params![
                    id.as_slice(),
                    from.0.as_slice(),
                    device.0.as_slice(),
                    to_i64(now),
                    Direction::Out as i64
                ],
            )
            .map_err(map_err)?;
    }
    Ok(())
}
