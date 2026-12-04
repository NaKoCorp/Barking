//! Removing one of my devices from my account.
//!
//! The administrator signs my device list at `version + 1` without the
//! device and sends it like a link does: `SyncDevices` to my other devices,
//! the removed one included (it learns it at once, `removed.rs` on its
//! side), and `CardUpdate` to my contacts, which stop encrypting for it. No
//! new packet format between contacts: the list travels in the existing
//! cards.
//!
//! A linked device leaves by sending `Body::RemoveMe` to my other devices:
//! only the one holding the root acts on it (same removal, plus
//! `RemoveRequested`), the others ack it without effect. The administrator
//! leaves through `transfer_and_leave` (`admin.rs`), which sends `RemoveMe`
//! to the new holder at the transfer's ack. Once `RemoveMe` is queued,
//! `leave_ready` lets the app wipe the device.

use rand_core::CryptoRng;

use super::delivery;
use super::link::{META_OWN_CARD, rebuild_card};
use super::send::{SealTime, Target, seal_for};
use super::{Core, META_DEVICE_LIST, META_LINKED_VBUNDLES, OwnDevices, admin, log, sync};
use crate::contact::ContactCard;
use crate::envelope::{self, Body};
use crate::handshake::{PrekeySecrets, VersionedBundle};
use crate::identity::{DeviceId, DeviceKeys, DeviceList, RootIdentity};
use crate::packet::{Packet, PacketId};
use crate::store::{MessageId, Queries};
use crate::transparency::{SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

/// `RemoveMe` was queued on this device: it may be wiped.
const META_LEAVE_SENT: &str = "leave_sent";
/// The latest request to be removed: each `RemoveMe` packet identifier,
/// with `true` once it has left (a node accepted it, or it was acked).
const META_LEAVE_REQUESTS: &str = "leave_requests";

/// Where the request to be removed stands (`Core::leave_state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaveState {
    /// No request queued.
    NotQueued,
    /// Queued, some copy has not left yet.
    Waiting,
    /// Every copy left (accepted by a node, or acked): the app may wipe.
    Left,
    /// A copy expired before leaving: `leave` queues a new request.
    Expired,
}

/// Records that the request copy `id` has left (accepted or acked).
/// Unknown identifiers are ignored.
pub(super) fn note_left(q: &impl Queries, ids: &[PacketId]) -> Result<()> {
    let mut requests: Vec<([u8; 16], bool)> = q.get_meta(META_LEAVE_REQUESTS)?.unwrap_or_default();
    let mut changed = false;
    for (id, left) in &mut requests {
        if !*left && ids.iter().any(|p| p.0 == *id) {
            *left = true;
            changed = true;
        }
    }
    if changed {
        q.put_meta(META_LEAVE_REQUESTS, &requests)?;
    }
    Ok(())
}

/// A removal checked by [`plan`], not yet written.
pub(super) struct Plan {
    target: DeviceId,
    /// Name of the removed device.
    name: String,
    devices: DeviceList,
    linked: Vec<VersionedBundle>,
    card: ContactCard,
}

/// A removal written by [`write`].
pub(super) struct Removal {
    /// `SyncDevices` for my devices (the removed one included), then
    /// `CardUpdate` for my contacts.
    pub packets: Vec<Packet>,
    pub devices: DeviceList,
    /// Key packets of my other devices still listed.
    pub linked: Vec<VersionedBundle>,
    /// Name of the removed device.
    pub name: String,
}

/// Validation step of removing `target` from my list, on the administrator
/// (`root`; `my_bundle`: this device's key packet): writes nothing. Its
/// errors other than storage ones are refusals: a pending admin transfer
/// (`AdminTransferPending`), this device or a device not in my list
/// (`Malformed`), a version overflow or a card too large (`TooLarge`).
pub(super) fn plan(
    q: &impl Queries,
    me: &DeviceKeys,
    my_bundle: VersionedBundle,
    root: &RootIdentity,
    target: DeviceId,
    now: u64,
) -> Result<Plan> {
    admin::ensure_none_pending(q, now)?;
    let own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
    if target == me.public().id() {
        return Err(CoreError::Malformed("cannot remove this device"));
    }
    let name = own
        .list
        .certs
        .iter()
        .find(|c| c.device.id() == target)
        .ok_or(CoreError::Malformed("unknown device"))?
        .name
        .clone();
    let version = own.list.version.checked_add(1).ok_or(CoreError::TooLarge)?;
    let certs = own
        .list
        .certs
        .iter()
        .filter(|c| c.device.id() != target)
        .cloned()
        .collect();
    let devices = DeviceList::sign(root, version, certs)?;
    let linked: Vec<VersionedBundle> = own
        .versioned
        .into_iter()
        .filter(|b| devices.certs.iter().any(|c| c.device == b.bundle.device))
        .collect();
    let mut bundles = vec![my_bundle];
    bundles.extend(linked.iter().cloned());
    let card = rebuild_card(q, root, &devices, bundles)?;
    if !envelope::fits_in_packet(&Body::CardUpdate(Box::new(card.clone()))) {
        return Err(CoreError::TooLarge);
    }
    Ok(Plan {
        target,
        name,
        devices,
        linked,
        card,
    })
}

/// Write step of a removal checked by [`plan`], in the caller's
/// transaction: `SyncDevices` to my devices (the removed one included),
/// the new list stored, the removed device's sessions purged,
/// `DeviceRemoved` logged, `CardUpdate` to my contacts. Any error is a
/// failure that must abort the transaction, never a refusal.
pub(super) fn write(
    q: &impl Queries,
    me: &DeviceKeys,
    plan: Plan,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Removal> {
    let Plan {
        target,
        name,
        devices,
        linked,
        card,
    } = plan;
    // Sealed before writing the new list: the stored one still lists the
    // removed device, which thus gets it too.
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    let devices_body = Body::SyncDevices {
        card: Box::new(card.clone()),
    };
    let mut packets = sync::seal_to_own(
        q,
        me,
        &devices_body,
        SyncKind::Devices,
        MessageId(id),
        SealTime::at(now),
        rng,
    )?;
    q.put_meta(META_DEVICE_LIST, &devices)?;
    q.put_meta(META_LINKED_VBUNDLES, &linked)?;
    q.put_meta(META_OWN_CARD, &card)?;
    sync::purge_removed_own_sessions(q, &devices)?;
    log(
        q,
        now,
        None,
        &TransparencyEvent::DeviceRemoved {
            device: target,
            name: name.clone(),
        },
    )?;
    packets.extend(sync::send_card_update(q, me, &card, now, rng)?);
    Ok(Removal {
        packets,
        devices,
        linked,
        name,
    })
}

/// `RemoveMe` from `sender`, one of my listed devices, received in the
/// transaction `q`. On the administrator (`admin`: my root and key-packet
/// secrets), removes it and logs `RemoveRequested`: `true`. Elsewhere, or
/// when [`plan`] refuses the removal (a pending admin transfer), nothing:
/// the caller acks it without effect, `false`. Storage errors and any
/// failure of the write step propagate, aborting the receive transaction.
pub(super) fn on_remove_me(
    q: &impl Queries,
    device: &DeviceKeys,
    admin: Option<(&RootIdentity, &PrekeySecrets)>,
    sender: DeviceId,
    packet: Option<PacketId>,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<bool> {
    let Some((root, prekeys)) = admin else {
        // The administrator with its root sealed and not unlocked yet
        // (security review M4): the request waits for `unlock_root`.
        if super::root_lock::holds_seed(q)? {
            defer_removal(q, sender)?;
        }
        return Ok(false);
    };
    let my_bundle = super::own_bundle(q, device, prekeys)?;
    let plan = match plan(q, device, my_bundle, root, sender, now) {
        Ok(plan) => plan,
        Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
        Err(_) => return Ok(false),
    };
    let removal = write(q, device, plan, now, rng)?;
    log(
        q,
        now,
        packet,
        &TransparencyEvent::RemoveRequested {
            device: sender,
            name: removal.name,
        },
    )?;
    Ok(true)
}

/// Most `RemoveMe` requests kept for a locked administrator.
const MAX_DEFERRED_REMOVALS: usize = 16;
/// The senders of `RemoveMe` received while my root was locked.
pub(super) const META_DEFERRED_REMOVALS: &str = "deferred_removals";

fn defer_removal(q: &impl Queries, sender: DeviceId) -> Result<()> {
    let mut list = q
        .get_meta::<Vec<DeviceId>>(META_DEFERRED_REMOVALS)?
        .unwrap_or_default();
    if !list.contains(&sender) && list.len() < MAX_DEFERRED_REMOVALS {
        list.push(sender);
        q.put_meta(META_DEFERRED_REMOVALS, &list)?;
    }
    Ok(())
}

/// Seals `RemoveMe` for `target` (my other devices, or the new holder of
/// the root) and records that it is queued (`leave_ready`). Returns the
/// packets; none if no device could be reached, and then nothing recorded.
pub(super) fn send_remove_me(
    q: &impl Queries,
    device: &DeviceKeys,
    target: &Target,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    let message_id = MessageId(id);
    let sealed = seal_for(
        q,
        device,
        target,
        &Body::RemoveMe,
        message_id,
        SealTime::at(now),
        rng,
    )?;
    for (packet, peer) in &sealed {
        q.add_delivery(
            message_id,
            packet.id,
            *peer,
            true,
            now,
            delivery::packet_size(packet),
        )?;
    }
    if !sealed.is_empty() {
        q.put_meta(META_LEAVE_SENT, &true)?;
        // A new request replaces the previous one (expired, or superseded).
        let requests: Vec<([u8; 16], bool)> = sealed.iter().map(|(p, _)| (p.id.0, false)).collect();
        q.put_meta(META_LEAVE_REQUESTS, &requests)?;
    }
    Ok(sealed.into_iter().map(|(p, _)| p).collect())
}

impl Core {
    /// Removes my device `device` from my account (administrator only):
    /// my list signed at `version + 1` without it, sent to my other devices
    /// and to the removed one (`SyncDevices`), and to my contacts
    /// (`CardUpdate`); these packets are returned. Refused without the root
    /// (`NotAdmin`), while an admin transfer is pending
    /// (`AdminTransferPending`), for this device (use `transfer_and_leave`)
    /// or a device not in my list (`Malformed`).
    pub fn remove_device(
        &mut self,
        device: DeviceId,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        self.admin_root()?;
        let Core {
            store,
            device: me,
            root,
            prekeys,
            ..
        } = self;
        let root = root.as_ref().ok_or(CoreError::NotAdmin)?;
        let removal = store.transaction(|tx| {
            let my_bundle = super::own_bundle(tx, me, prekeys)?;
            let plan = plan(tx, me, my_bundle, root, device, now)?;
            write(tx, me, plan, now, rng)
        })?;
        self.devices = removal.devices;
        self.linked_bundles = removal.linked;
        Ok(removal.packets)
    }

    /// A linked device leaves my account: `RemoveMe` sealed to my other
    /// devices, of which the administrator removes this one (the others
    /// ignore it). Returns the packets; `leave_ready` is then true and the
    /// app may wipe. Refused on the administrator (`IsAdmin`: use
    /// `transfer_and_leave`), and without any reachable device (`NoSession`).
    pub fn leave(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        if self.holds_root() {
            return Err(CoreError::IsAdmin);
        }
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let packets = send_remove_me(tx, device, &Target::OwnDevices, now, rng)?;
            if packets.is_empty() {
                return Err(CoreError::NoSession);
            }
            Ok(packets)
        })
    }

    /// The copies of the request to be removed that have not left yet and
    /// are still in the outbox (unexpired): the transport checks whether a
    /// node accepted them (`mark_leave_left`).
    pub fn leave_packets(&self, now: u64) -> Result<Vec<(PacketId, Vec<u8>)>> {
        let waiting: Vec<[u8; 16]> = self
            .leave_requests()?
            .into_iter()
            .filter(|(_, left)| !left)
            .map(|(id, _)| id)
            .collect();
        Ok(self
            .store
            .outbox_pending(now)?
            .into_iter()
            .filter(|(id, _)| waiting.contains(&id.0))
            .collect())
    }

    /// A node accepted these copies of the request to be removed.
    pub fn mark_leave_left(&mut self, ids: &[PacketId]) -> Result<()> {
        self.store.transaction(|tx| note_left(tx, ids))
    }

    /// Where the request to be removed stands. A copy neither left nor in
    /// the outbox expired without ever leaving: `Expired`, never `Left`.
    pub fn leave_state(&self, now: u64) -> Result<LeaveState> {
        let requests = self.leave_requests()?;
        if requests.is_empty() {
            return Ok(LeaveState::NotQueued);
        }
        if requests.iter().all(|(_, left)| *left) {
            return Ok(LeaveState::Left);
        }
        let queued: Vec<[u8; 16]> = self
            .store
            .outbox_pending(now)?
            .into_iter()
            .map(|(id, _)| id.0)
            .collect();
        if requests
            .iter()
            .any(|(id, left)| !left && !queued.contains(id))
        {
            return Ok(LeaveState::Expired);
        }
        Ok(LeaveState::Waiting)
    }

    fn leave_requests(&self) -> Result<Vec<([u8; 16], bool)>> {
        Ok(self
            .store
            .get_meta(META_LEAVE_REQUESTS)?
            .unwrap_or_default())
    }

    /// `RemoveMe` is queued (`leave`, or `transfer_and_leave` after the
    /// transfer's ack): the app may wipe this device once it has left
    /// (`leave_state`).
    pub fn leave_ready(&self) -> Result<bool> {
        Ok(self
            .store
            .get_meta::<bool>(META_LEAVE_SENT)?
            .unwrap_or(false))
    }
}
