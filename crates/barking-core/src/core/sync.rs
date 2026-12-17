//! Synchronization between my own devices: copies of my sent
//! messages (`SyncSent`, `SyncReply`, `SyncMessage`, `SyncGif`), operations on
//! contacts (`SyncContact`),
//! new device list (`SyncDevices`), my deletions (`SyncDelete`), the
//! ephemeral messages I saw (`SyncSeen`), the date of my last invite
//! to a person (`SyncInvite`) and its state (`SyncInviteState`), my GIF settings (`SyncGifSettings`),
//! the last rescue copy to a contact (`SyncRescue`), and the state of my
//! contacts backup (`SyncBackup`).
//!
//! Sending: through the double ratchet sessions with my other devices
//! (`Target::OwnDevices`), one delivery per packet so that their acks
//! drain the send queue. Receiving: only from one of my devices
//! (checked by the caller), with the same checks as the local operation.
//! A refused content is quarantined, never an `Err`.

use std::collections::HashSet;

use rand_core::CryptoRng;

use super::delivery;
use super::link::META_OWN_CARD;
use super::route::{self, RouteStep};
use super::send::{SealTime, Target, seal_for};
use super::{META_DEVICE_LIST, OwnDevices, contacts, load_card, log};
use crate::contact::{ContactAvatar, ContactCard};
use crate::content::{ExtContent, UNSEEN_CEILING_SECS};
use crate::envelope::{self, Body, Envelope, SyncOp};
use crate::identity::{DeviceId, DeviceKeys, DeviceList, DevicePublic, Fingerprint};
use crate::packet::Packet;
use crate::store::{
    BlockState, ContactClock, Direction, MessageId, MessageInsert, MessageStatus, Queries,
};
use crate::transparency::{SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

// Quarantine reasons: fixed texts.
pub(super) const R_NOT_MINE: &str = "synchronization from a device that is not mine";
pub(super) const R_SYNC_REFUSED: &str = "synchronization refused";
pub(super) const R_DEVICES_REFUSED: &str = "device list refused";

/// The device `device` is in my current list (not just a session kept from
/// before its removal): required of anything it sends as one of mine.
pub(super) fn sender_is_listed(q: &impl Queries, device: DeviceId) -> Result<bool> {
    Ok(OwnDevices::read(q)?
        .is_some_and(|own| own.list.certs.iter().any(|c| c.device.id() == device)))
}

/// Seals `body` for each of my other devices; each packet is
/// recorded as an `own` delivery of `message_id` (its ack does not make
/// the message `Received`). Without another device, nothing is done.
///
/// A content too large for a packet is not sent: the local
/// operation succeeds anyway, and `SyncSkipped` is logged. The size is
/// checked before `seal_for`, which already writes sessions and log.
pub(super) fn seal_to_own(
    q: &impl Queries,
    device: &DeviceKeys,
    body: &Body,
    kind: SyncKind,
    message_id: MessageId,
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
    if own.others(&device.public()).is_empty() {
        return Ok(Vec::new());
    }
    if !envelope::fits_normal(body) {
        log(q, time.now, None, &TransparencyEvent::SyncSkipped { kind })?;
        return Ok(Vec::new());
    }
    let sealed = seal_for(q, device, &Target::OwnDevices, body, message_id, time, rng)?;
    for (packet, peer) in &sealed {
        q.add_delivery(
            message_id,
            packet.id,
            *peer,
            true,
            time.now,
            delivery::packet_size(packet),
        )?;
        route::record(q, packet.id, RouteStep::OwnCopy, time.now, None)?;
    }
    Ok(sealed.into_iter().map(|(p, _)| p).collect())
}

/// Seals `items` for my other devices in chunks of at most `cap`, each
/// chunk's content made by `make`: one `seal_to_own` per chunk, under a
/// fresh random message identifier, dated `now`. Without another device,
/// nothing is sealed.
#[allow(clippy::too_many_arguments)]
pub(super) fn seal_sync_chunks<T: Clone>(
    q: &impl Queries,
    device: &DeviceKeys,
    items: &[T],
    cap: usize,
    make: impl Fn(Vec<T>) -> ExtContent,
    kind: SyncKind,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let mut out = Vec::new();
    for chunk in items.chunks(cap.max(1)) {
        let mut id = [0u8; 16];
        rng.fill_bytes(&mut id);
        let body = make(chunk.to_vec()).to_body();
        out.extend(seal_to_own(
            q,
            device,
            &body,
            kind,
            MessageId(id),
            SealTime::at(now),
            rng,
        )?);
    }
    Ok(out)
}

/// Queues my new card (`CardUpdate`) for each reachable device
/// of each of my contacts not blocked, one delivery per packet (without a message
/// row, under a fresh identifier per contact). Size checked before
/// any sealing (`fits_normal`): a card too large for a `Normal` packet
/// (impossible with the device cap) makes the call fail (`TooLarge`)
/// without writing anything. A device with no answered session gets it
/// after a small Initial (`seal_split`).
pub(super) fn send_card_update(
    q: &impl Queries,
    device: &DeviceKeys,
    card: &ContactCard,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let body = Body::CardUpdate(Box::new(card.clone()));
    if !envelope::fits_normal(&body) {
        return Err(CoreError::TooLarge);
    }
    // Nothing goes to a blocked contact (spec B6): it gets my current card
    // when unblocked (`unblock_contact`).
    let blocked = q.blocked_fingerprints()?;
    let mut out = Vec::new();
    for row in q
        .list_contacts()?
        .into_iter()
        .filter(|r| !blocked.contains(&r.fp))
    {
        out.extend(seal_rowless(
            q,
            device,
            &Target::Contact(row.fp),
            &body,
            now,
            rng,
        )?);
    }
    Ok(out)
}

/// Seals `body` for `target` under a fresh identifier and queues each
/// packet as a delivery without a message row (a card, a key bundle):
/// its ack only clears it. A copy for one of my devices counts as such
/// (`own`).
pub(super) fn seal_rowless(
    q: &impl Queries,
    device: &DeviceKeys,
    target: &Target,
    body: &Body,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    let message_id = MessageId(id);
    let own = matches!(target, Target::OwnDevices | Target::OwnDevice(_));
    let sealed = seal_for(q, device, target, body, message_id, SealTime::at(now), rng)?;
    let mut out = Vec::with_capacity(sealed.len());
    for (packet, peer) in sealed {
        q.add_delivery(
            message_id,
            packet.id,
            peer,
            own,
            now,
            delivery::packet_size(&packet),
        )?;
        out.push(packet);
    }
    Ok(out)
}

/// My stored card, with my current introduction secret (renewed since it
/// was stored, maybe). An unreadable entry counts as none (the callers
/// must never fail because of it).
pub(super) fn own_card(q: &impl Queries) -> Result<Option<ContactCard>> {
    let Some(raw) = q.get_meta_raw(META_OWN_CARD)? else {
        return Ok(None);
    };
    let Ok(mut card) = postcard::from_bytes::<ContactCard>(&raw) else {
        return Ok(None);
    };
    if let Some(intro) = q.get_meta::<crate::contact::Intro>(super::META_INTRO)? {
        card.intro = intro;
    }
    if let Some(stamp) = super::identity_stamp::my_stamp(q)? {
        card.stamp = Some(stamp);
    }
    Ok(Some(card))
}

/// True if the card update `body` for `contact` fits one packet; otherwise
/// it is not sent, and the log says so (`CardSkipped`).
pub(super) fn card_fits(
    q: &impl Queries,
    body: &Body,
    contact: Fingerprint,
    now: u64,
) -> Result<bool> {
    if envelope::fits_normal(body) {
        return Ok(true);
    }
    log(q, now, None, &TransparencyEvent::CardSkipped { contact })?;
    Ok(false)
}

/// Queues my current card (`CardUpdate`) for only the `devices`
/// of contact `fp`: its new devices, learned through an update of
/// its card. They may have been linked with a copy of my card older
/// than the one I sent to its other devices (two crossed
/// linkings); without this, they would only learn about my new devices at the
/// next change of my list. An already known card is a duplicate
/// acked on their side.
///
/// Without a stored card (no linking on this account: my contacts have the
/// card I gave them) or a card too large for a packet, nothing
/// is sent: the receipt must never fail because of it. Nor to a blocked
/// contact (spec B6).
pub(super) fn send_own_card(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    devices: &[DeviceId],
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    if devices.is_empty() || q.block_state(fp)?.blocked {
        return Ok(());
    }
    let Some(card) = own_card(q)? else {
        return Ok(());
    };
    let body = Body::CardUpdate(Box::new(card));
    if !card_fits(q, &body, fp, now)? {
        return Ok(());
    }
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    let message_id = MessageId(id);
    let target = Target::ContactDevices(fp, devices.to_vec());
    let sealed = seal_for(
        q,
        device,
        &target,
        &body,
        message_id,
        SealTime::at(now),
        rng,
    )?;
    for (packet, peer) in sealed {
        q.add_delivery(
            message_id,
            packet.id,
            peer,
            false,
            now,
            delivery::packet_size(&packet),
        )?;
    }
    Ok(())
}

/// Queues `card`, the newer card of contact `fp`, for those of its `revoked`
/// devices with which a session is still open, before the caller deletes
/// those sessions: the only way a device removed by a recovery learns it
/// (`removed.rs` on its side). Read against the stored (old) card, which
/// still lists them. No session is opened for it; a card too large for a
/// packet is not sent, nor anything to a blocked contact (spec B6).
/// Delivery without a message row.
pub(super) fn notify_revoked(
    q: &impl Queries,
    device: &DeviceKeys,
    card: &ContactCard,
    revoked: &[DeviceId],
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let fp = card.fingerprint();
    if q.block_state(fp)?.blocked {
        return Ok(());
    }
    let mut reachable = Vec::new();
    for id in revoked {
        if !q.sessions_for(fp, *id)?.is_empty() {
            reachable.push(*id);
        }
    }
    let body = Body::CardUpdate(Box::new(card.clone()));
    if reachable.is_empty() || !envelope::fits_normal(&body) {
        return Ok(());
    }
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    let message_id = MessageId(id);
    let target = Target::ContactDevices(fp, reachable);
    let sealed = seal_for(
        q,
        device,
        &target,
        &body,
        message_id,
        SealTime::at(now),
        rng,
    )?;
    for (packet, peer) in sealed {
        q.add_delivery(
            message_id,
            packet.id,
            peer,
            false,
            now,
            delivery::packet_size(&packet),
        )?;
    }
    Ok(())
}

/// Queues operation `op` for each of my other devices, under a fresh
/// message identifier (without a message row). `time.sent_at` is
/// the operation date (contact's clock, see [`touch`]).
pub(super) fn send_op(
    q: &impl Queries,
    device: &DeviceKeys,
    op: SyncOp,
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    seal_op(q, device, op, time, rng).map(drop)
}

/// As [`send_op`], returning the packets sealed for my other devices.
fn seal_op(
    q: &impl Queries,
    device: &DeviceKeys,
    op: SyncOp,
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    let body = Body::SyncContact(op);
    seal_to_own(
        q,
        device,
        &body,
        SyncKind::Contact,
        MessageId(id),
        time,
        rng,
    )
}

/// Queues the stored state of contact `fp` (`SyncOp::Upsert`).
pub(super) fn send_state(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let row = q.get_contact(fp)?.ok_or(CoreError::UnknownContact)?;
    let op = SyncOp::UpsertV2 {
        card: Box::new(load_card(&row.card)?),
        alias: row.alias.clone(),
        verified: row.verified,
        verified_at: q.verified_at(fp)?,
    };
    send_op(q, device, op, time, rng)?;
    // The block register goes along, once it has ever changed: a device
    // that missed the `Block` operation catches up with the next state.
    let block = q.block_state(fp)?;
    if block.at != 0 {
        send_block(q, device, fp, &block, time, rng)?;
    }
    Ok(())
}

/// Queues the block register of `fp` (`SyncOp::Block`).
pub(super) fn send_block(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    state: &BlockState,
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    seal_block(q, device, fp, state, time, rng).map(drop)
}

/// As [`send_block`], returning the packets sealed for my other devices.
pub(super) fn seal_block(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    state: &BlockState,
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let op = SyncOp::Block {
        fp,
        blocked: state.blocked,
        at: state.at,
        since: state.since,
    };
    seal_op(q, device, op, time, rng)
}

/// Queues the avatar register of `fp` (`SyncOp::Avatar`): `avatar`
/// (`None`: cleared) dated `at`. A photo stored before the limit was
/// lowered is not sent (no error): the op would not fit in a packet.
pub(super) fn send_avatar(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    avatar: Option<&ContactAvatar>,
    at: u64,
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    if avatar.is_some_and(|a| a.check().is_err()) {
        return Ok(());
    }
    let op = SyncOp::Avatar {
        contact: fp,
        avatar: avatar.cloned(),
        at,
    };
    send_op(q, device, op, time, rng)
}

/// Local operation of device `me` on contact `fp` at `now`:
/// the contact's clock advances strictly (a local operation wins
/// over everything this device already knows), and `removed` sets or clears the
/// tombstone. Returns the dates for sealing its copy: `sent_at`
/// is the operation date, `now` remains the wall clock.
pub(super) fn touch(
    q: &impl Queries,
    fp: Fingerprint,
    now: u64,
    removed: bool,
    me: DeviceId,
) -> Result<SealTime> {
    let at = match q.contact_clock(fp)? {
        Some(last) if last.at >= now => last.at.saturating_add(1),
        _ => now,
    };
    let clock = ContactClock {
        at,
        removed,
        writer: me,
    };
    q.set_contact_clock(fp, &clock)?;
    Ok(SealTime { now, sent_at: at })
}

/// Applies an authenticated sync content, coming from one of my
/// devices. A newer list without this device removes it (`removed.rs`). Every check precedes the first write: a refusal
/// (`Ok(Err(reason))`) leaves nothing written. `Err`: local failure only.
/// `Ok(Ok(None))`: valid content but already superseded (an authentic
/// device list older than mine), nothing written, to be acked like
/// a duplicate.
///
/// `sender`: the device (among mine) that authenticated the content; it
/// breaks the tie between two operations with the same date on a contact.
pub(super) fn apply(
    q: &impl Queries,
    device: &DeviceKeys,
    sender: DeviceId,
    env: &Envelope,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<core::result::Result<Option<SyncKind>, &'static str>> {
    let me = &device.public();
    match &env.body {
        Body::Text(_) | Body::CardUpdate(_) => Ok(Err(R_SYNC_REFUSED)),
        Body::Ext { kind, data, .. } => {
            let own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
            // Only `SyncReply`, `SyncMessage`, `SyncGif`, `SyncAttachments`,
            // `SyncReaction`, `SyncDelete`, `SyncSeen`, `SyncInvite`,
            // `SyncInviteState`, `SyncRefused`, `SyncGifSettings`, `SyncRescue` and
            // `SyncBackup` are sync contents; any other kind is refused.
            let (to, text, reply_to, ttl_secs, media, items) = match ExtContent::decode(*kind, data)
            {
                Ok(Some(ExtContent::SyncReply { to, text, reply_to })) => {
                    (to, text, Some(reply_to), None, None, Vec::new())
                }
                Ok(Some(ExtContent::SyncMessage {
                    to,
                    text,
                    reply_to,
                    ttl_secs,
                })) => (to, text, reply_to, ttl_secs, None, Vec::new()),
                // A GIF: an empty body, the reference in its own column.
                Ok(Some(ExtContent::SyncMedia {
                    to,
                    media,
                    reply_to,
                    ttl_secs,
                })) => (
                    to,
                    String::new(),
                    reply_to,
                    ttl_secs,
                    Some(media),
                    Vec::new(),
                ),
                // Attachments: the caption as body, the references in
                // their own rows.
                Ok(Some(ExtContent::SyncAttachments {
                    to,
                    items,
                    caption,
                    reply_to,
                    ttl_secs,
                })) => (to, caption, reply_to, ttl_secs, None, items),
                Ok(Some(ExtContent::SyncDelete { ids })) => {
                    // As a deletion here, without sending it on: each
                    // identifier is tombstoned even with no row yet.
                    let (out, changes) = delivery::delete_by_message_ids(q, &ids, now)?;
                    delivery::log_deleted(q, &out, true, now)?;
                    for (contact, row) in changes {
                        q.note_change(contact, row);
                    }
                    return Ok(Ok(Some(SyncKind::Delete)));
                }
                Ok(Some(ExtContent::SyncSeen { seen })) => {
                    // Never sent on either: each device erases on its own.
                    super::ephemeral::apply_seen(q, &seen, now)?;
                    return Ok(Ok(Some(SyncKind::Seen)));
                }
                Ok(Some(ExtContent::SyncReaction { to, target, emojis }))
                    if to != own.list.root.fingerprint() =>
                {
                    // Blocked here: the block erased my reactions with `to`
                    // and `set_reactions` refuses it; a copy crossing the
                    // block is acked without effect.
                    if q.block_state(to)?.blocked {
                        return Ok(Ok(None));
                    }
                    // Removed since this copy was sealed: the removal erased
                    // my reactions with `to`, a late copy must not bring one
                    // back. One sealed after the removal (or before the
                    // contact's first `Upsert` arrives) still applies.
                    if q.contact_clock(to)?
                        .is_some_and(|c| c.removed && c.at >= env.sent_at)
                    {
                        return Ok(Ok(None));
                    }
                    // My set, the same rules as a contact's: a target deleted
                    // here or of another conversation is ignored (acked).
                    let applied = super::reactions::apply(
                        q,
                        to,
                        super::reactions::ME_REACTOR,
                        target.resolve(true, &to),
                        emojis,
                        env.sent_at,
                        env.message_id,
                    )?;
                    return Ok(Ok(applied.map(|_| SyncKind::Reaction)));
                }
                Ok(Some(ExtContent::SyncMediaSettings { settings, at })) => {
                    // A register, last writer wins: an older one is acked
                    // without effect.
                    let applied = super::media::apply_settings(q, sender, settings, at, now)?;
                    return Ok(Ok(applied.then_some(SyncKind::GifSettings)));
                }
                Ok(Some(ExtContent::SyncInvite { to, at }))
                    if to != own.list.root.fingerprint() =>
                {
                    let applied = super::requests::apply_sync_invite(q, to, at)?;
                    return Ok(Ok(applied.then_some(SyncKind::Contact)));
                }
                Ok(Some(ExtContent::SyncInviteState { to, at, accepted }))
                    if to != own.list.root.fingerprint() =>
                {
                    let applied = super::requests::apply_sync_invite_state(q, to, at, accepted)?;
                    return Ok(Ok(applied.then_some(SyncKind::Contact)));
                }
                Ok(Some(ExtContent::SyncRefused { fp, at }))
                    if fp != own.list.root.fingerprint() =>
                {
                    let applied = super::requests::apply_sync_refused(q, fp, at, now)?;
                    return Ok(Ok(applied.then_some(SyncKind::Contact)));
                }
                Ok(Some(ExtContent::SyncRescue { to, at, unanswered }))
                    if to != own.list.root.fingerprint() =>
                {
                    // Last writer wins on the date: the account sends one
                    // rescue copy per interval, whichever device sent it.
                    let applied = super::rescue::apply_sync_rescue(q, to, at, unanswered, now)?;
                    return Ok(Ok(applied.then_some(SyncKind::Contact)));
                }
                Ok(Some(ExtContent::SyncBackup(state))) => {
                    // The admin's backup state, last writer wins on its date.
                    let applied = super::backup::apply_sync(q, &state, now)?;
                    return Ok(Ok(applied.then_some(SyncKind::Contact)));
                }
                // The sending device's own new bundle (spec §5.6), kept by
                // the rule of a contact's (`observe_own_bundle`): from that
                // very device only. An older one, or one set aside, is
                // acked without effect.
                Ok(Some(ExtContent::BundleUpdate { bundle })) => {
                    if bundle.bundle.device.id() != sender {
                        return Ok(Err(contacts::R_BUNDLE_REFUSED));
                    }
                    return Ok(match contacts::observe_own_bundle(q, me, &bundle, now)? {
                        contacts::Observed::Accepted => Ok(Some(SyncKind::Devices)),
                        contacts::Observed::Stale | contacts::Observed::Deferred => Ok(None),
                        contacts::Observed::Refused => Err(contacts::R_BUNDLE_REFUSED),
                    });
                }
                _ => return Ok(Err(R_SYNC_REFUSED)),
            };
            if to == own.list.root.fingerprint() {
                return Ok(Err(R_SYNC_REFUSED));
            }
            // As `SyncSent`, with the quote: `reply_to` is resolved as my
            // own packet's (I am the sealer's account). An ephemeral copy is
            // not seen on this device yet: erased `UNSEEN_CEILING_SECS` after
            // its arrival here, unless shown first. Its attachments are
            // received ones here, from me: downloaded like a contact's, the
            // deletion key staying on the sending device.
            let message_id = MessageId(env.message_id);
            let inserted = q.insert_message_row(&MessageInsert {
                contact_fp: to,
                direction: Direction::Out,
                body: text,
                status: MessageStatus::OnNetwork,
                at: env.sent_at,
                message_id,
                wire_id: None,
                reply_to: reply_to.map(|r| r.resolve(true, &to)),
                reply_ref: reply_to,
                placeholder: false,
                ttl_secs,
                seen_at: None,
                expire_at: ttl_secs.map(|_| now.saturating_add(UNSEEN_CEILING_SECS)),
                media,
            })?;
            if inserted && !items.is_empty() {
                let row = super::attachments::message_row(q, message_id)?;
                super::attachments::record_received_attachments(
                    q,
                    row,
                    own.list.root.fingerprint(),
                    &items,
                    now,
                )?;
            }
            Ok(Ok(Some(SyncKind::Sent)))
        }
        Body::AdminTransfer { seed, version } => super::admin::apply(q, seed, *version),
        // Handled by the receiver once the session is written (`remove.rs`).
        Body::RemoveMe => Ok(Ok(None)),
        Body::SyncSent { to, text } => {
            let own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
            if *to == own.list.root.fingerprint() {
                return Ok(Err(R_SYNC_REFUSED));
            }
            // Raw identifier, outgoing direction: the same as on the device
            // that sent it. Already present (imported history): nothing to do.
            q.insert_message(
                *to,
                Direction::Out,
                text,
                MessageStatus::OnNetwork,
                env.sent_at,
                MessageId(env.message_id),
            )?;
            Ok(Ok(Some(SyncKind::Sent)))
        }
        Body::SyncContact(op) => {
            let applied = apply_op(q, device, op, env.sent_at, sender, now, rng);
            Ok(content(applied)?.map(|()| Some(SyncKind::Contact)))
        }
        Body::SyncDevices { card } => {
            let own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
            if card.devices.root == own.list.root && card.devices.version <= own.list.version {
                let verdict = older_devices(&own.list, me, card);
                // My card renewed on another of my devices (`renew_card`):
                // the same list, a newer introduction secret.
                if verdict.is_ok() {
                    super::intro::adopt_own(q, &card.intro)?;
                    // Or my stamp, computed on another of my devices.
                    super::identity_stamp::adopt_own(q, &own.list.root, card.stamp)?;
                }
                return Ok(verdict);
            }
            // A newer list without me: removed (`removed.rs`).
            if super::removed::is_removal(&own.list, me, card) {
                let newly = super::removed::enter(q, device, card, now, rng)?;
                return Ok(Ok(newly.then_some(SyncKind::Devices)));
            }
            if !devices_ok(q, &own.list, me, card)? {
                return Ok(Err(R_DEVICES_REFUSED));
            }
            q.put_meta(META_DEVICE_LIST, &card.devices)?;
            // The card's bundles of my other devices, by the same rule as
            // a contact's: a list sealed before a newer bundle of one of
            // them reached me does not roll it back.
            contacts::observe_own_card(q, me, &card.devices, &card.bundles, now)?;
            q.put_meta(META_OWN_CARD, card)?;
            super::intro::adopt_own(q, &card.intro)?;
            super::identity_stamp::adopt_own(q, &card.devices.root, card.stamp)?;
            purge_removed_own_sessions(q, &card.devices)?;
            Ok(Ok(Some(SyncKind::Devices)))
        }
    }
}

/// The contact a `SyncSent`, `SyncReply`, `SyncMessage`, `SyncGif`,
/// `SyncAttachments` or `SyncReaction` body was sent to.
/// `None` for a `SyncDelete` or a `SyncSeen`: its messages may be of
/// several contacts.
pub(super) fn sent_to(body: &Body) -> Option<Fingerprint> {
    match body {
        Body::SyncSent { to, .. } => Some(*to),
        Body::Ext { kind, data, .. } => match ExtContent::decode(*kind, data) {
            Ok(Some(
                ExtContent::SyncReply { to, .. }
                | ExtContent::SyncMessage { to, .. }
                | ExtContent::SyncMedia { to, .. }
                | ExtContent::SyncAttachments { to, .. }
                | ExtContent::SyncReaction { to, .. },
            )) => Some(to),
            Ok(Some(ExtContent::SyncDelete { .. } | ExtContent::SyncSeen { .. })) => None,
            _ => None,
        },
        _ => None,
    }
}

/// List received with a version lower than or equal to mine. Authentic (card
/// and list signed by my root) and containing this device: already superseded,
/// duplicate acked (a delayed copy, as for `CardUpdate`). Same
/// version but different list: root equivocation, refusal; likewise
/// for an invalid card or one that does not contain me.
fn older_devices(
    current: &DeviceList,
    me: &DevicePublic,
    card: &ContactCard,
) -> core::result::Result<Option<SyncKind>, &'static str> {
    let equivocation = card.devices.version == current.version && card.devices != *current;
    if equivocation || card.verify().is_err() || !card.devices.certs.iter().any(|c| c.device == *me)
    {
        return Err(R_DEVICES_REFUSED);
    }
    Ok(None)
}

/// Error due to the content → refusal; storage error → propagated.
fn content<T>(r: Result<T>) -> Result<core::result::Result<T, &'static str>> {
    match r {
        Ok(v) => Ok(Ok(v)),
        Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => Err(e),
        Err(_) => Ok(Err(R_SYNC_REFUSED)),
    }
}

/// State of a contact, last writer wins per fingerprint, on
/// `(at, deleted, author)` ([`ContactClock`]): `at` is the authenticated
/// timestamp of the envelope, `sender` the device that sent it. An
/// operation that does not beat the last known one has no effect
/// (accepted and acked). On equal dates, a deletion beats a present
/// state, then the device with the greatest identifier: all my devices
/// decide the same way, whatever the arrival order. The tombstone of a
/// deletion prevents an older state from resurrecting the contact; a
/// more recent state clears it.
fn apply_op(
    q: &impl Queries,
    device: &DeviceKeys,
    op: &SyncOp,
    at: u64,
    sender: DeviceId,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let (fp, removing) = match op {
        SyncOp::Upsert { card, .. } | SyncOp::UpsertV2 { card, .. } => (card.fingerprint(), false),
        SyncOp::Remove(fp) => (*fp, true),
        SyncOp::Block {
            fp,
            blocked,
            at,
            since,
        } => {
            let state = BlockState {
                blocked: *blocked,
                at: *at,
                since: *since,
            };
            return contacts::merge_block(q, *fp, &state, now);
        }
        SyncOp::Avatar {
            contact,
            avatar,
            at,
        } => return contacts::merge_avatar(q, *contact, avatar.as_ref(), *at),
        // Observed against the card stored here, whatever the contact's
        // clock; an unknown contact, or a bundle refused or older, changes
        // nothing (acked).
        SyncOp::ContactBundle { fp, bundle } => {
            if let Some(row) = q.get_contact(*fp)? {
                let card = load_card(&row.card)?;
                contacts::observe_and_resend(q, device, *fp, &card, bundle, now, rng)?;
            }
            return Ok(());
        }
    };
    // The verified status is its own register: merged whatever the clock of
    // the contact's other operations.
    let register = match op {
        SyncOp::Upsert { verified, .. } => Some((*verified, 0)),
        SyncOp::UpsertV2 {
            verified,
            verified_at,
            ..
        } => Some((*verified, *verified_at)),
        SyncOp::Remove(_)
        | SyncOp::Block { .. }
        | SyncOp::Avatar { .. }
        | SyncOp::ContactBundle { .. } => None,
    };
    if let Some((verified, at)) = register {
        contacts::merge_verified(q, fp, verified, at, now)?;
    }
    let clock = ContactClock {
        at,
        removed: removing,
        writer: sender,
    };
    if !clock.newer_than(q.contact_clock(fp)?.as_ref()) {
        return Ok(());
    }
    match op {
        SyncOp::Upsert {
            card,
            alias,
            verified,
        } => contacts::upsert_in(q, device, card, alias, *verified, &clock, now, rng)?,
        SyncOp::UpsertV2 {
            card,
            alias,
            verified,
            verified_at,
        } => {
            let new = q.get_contact(fp)?.is_none();
            contacts::upsert_in(q, device, card, alias, *verified, &clock, now, rng)?;
            if new {
                q.set_verified(fp, *verified, *verified_at)?;
            }
        }
        SyncOp::Remove(fp) => {
            if q.get_contact(*fp)?.is_some() {
                contacts::delete_in(q, *fp, now)?;
            } else {
                // An avatar that came before the contact goes with it.
                q.delete_contact_avatar(*fp)?;
            }
        }
        // Returned above.
        SyncOp::Block { .. } | SyncOp::Avatar { .. } | SyncOp::ContactBundle { .. } => {}
    }
    q.set_contact_clock(fp, &clock)
}

/// Acceptable new card: list signed by my root, with a strictly
/// greater version, containing this device; verified card, with a
/// key packet for this device; no new device claimed by a
/// contact.
fn devices_ok(
    q: &impl Queries,
    current: &DeviceList,
    me: &DevicePublic,
    card: &ContactCard,
) -> Result<bool> {
    let devices = &card.devices;
    if !devices.supersedes(current)
        || card.verify().is_err()
        || !devices.certs.iter().any(|c| c.device == *me)
        || card.bundle_of(me).is_none()
    {
        return Ok(false);
    }
    let added: Vec<DevicePublic> = devices
        .certs
        .iter()
        .map(|c| c.device)
        .filter(|d| !current.certs.iter().any(|c| c.device == *d))
        .collect();
    Ok(!contacts::claimed_by_contact(q, None, &added)?)
}
/// Removes the sessions filed under my fingerprint with a device absent
/// from `list` (my new list).
pub(super) fn purge_removed_own_sessions(q: &impl Queries, list: &DeviceList) -> Result<()> {
    let fp = list.root.fingerprint();
    let kept: HashSet<DeviceId> = list.certs.iter().map(|c| c.device.id()).collect();
    let mut removed: Vec<DeviceId> = q
        .all_sessions()?
        .iter()
        .filter(|s| s.contact_fp == fp && !kept.contains(&s.contact_device))
        .map(|s| s.contact_device)
        .collect();
    removed.dedup();
    for id in removed {
        q.delete_sessions_for_device(fp, id)?;
    }
    Ok(())
}
