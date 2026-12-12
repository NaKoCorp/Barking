//! Contacts: adding a card, alias, resolution, list.

use std::collections::HashSet;

use rand_core::CryptoRng;
use rusqlite::OptionalExtension;

use super::send::SealTime;
use super::{Core, OwnDevices, backup, load_card, log, requests, rotation, send, sync};
use crate::contact::{ContactAvatar, ContactCard};
use crate::envelope::{MAX_TEXT_LEN, SyncOp};
use crate::handshake::VersionedBundle;
use crate::identity::{DeviceId, DeviceKeys, DeviceList, DevicePublic, Fingerprint};
use crate::packet::Packet;
use crate::store::{
    AvatarKind, BlockState, ContactClock, ContactRow, Queries, arr, map_err, to_i64,
};
use crate::transparency::{RequestResolution, TransparencyEvent};
use crate::{CoreError, Result};

/// Maximum size of an alias, in bytes.
pub const MAX_ALIAS_LEN: usize = 64;

/// View of a contact for the interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactSummary {
    pub fingerprint: Fingerprint,
    pub alias: Option<String>,
    pub display_name: String,
    pub verified: bool,
    /// Blocked: hidden from the contact and chat lists, nothing sent to it,
    /// its messages dropped (see `block_contact`).
    pub blocked: bool,
}

/// Stored alias: the empty string means "no alias".
fn alias_of(stored: &str) -> Option<String> {
    (!stored.is_empty()).then(|| stored.to_owned())
}

impl Core {
    /// Adds (or updates) a contact from its signed card.
    ///
    /// - The card is fully verified (root, device list, key packets).
    /// - Fingerprint already known: the device list must be identical or
    ///   replace the known one (`supersedes`); the sessions of removed devices are deleted.
    /// - Alias already taken by another fingerprint: `ContactKeyChanged` event,
    ///   the old contact is replaced and the new one is not verified.
    ///
    /// The resulting state (and the deletion of the replaced contact) is queued
    /// for each of my other devices (`SyncContact`), in the same
    /// transaction.
    ///
    /// A pending request of the same fingerprint is resolved (spec §7.6):
    /// closed in that transaction, then its held packets replayed, without
    /// `REQUEST_ACCEPTED` (my first message will say it). So are the packets
    /// of the card's devices in the queue of unknown senders (spec §7.3).
    /// The rescued messages held for it go to the conversation as received
    /// (`rescue::record_held`, spec §7.7). A request that came through a
    /// rescue copy also gets my current card in new sessions, as when it
    /// is accepted (ruling R14): the contact knew a former device of mine
    /// and reads it as my card update. That invitation keeps neither date
    /// nor state (`invite_state` is unchanged, no 24-hour cap), and is left
    /// out if my card does not fit in a packet.
    pub fn add_contact(
        &mut self,
        card: &ContactCard,
        alias: Option<&str>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Fingerprint> {
        self.ensure_active()?;
        if self.store.block_state(card.fingerprint())?.blocked {
            return Err(CoreError::ContactBlocked);
        }
        let via_rescue = requests::request_via_rescue(&self.store, card.fingerprint())?;
        let Core { store, device, .. } = self;
        let fp = store.transaction(|tx| {
            let me = device.public().id();
            let known = tx.get_contact(card.fingerprint())?.is_some();
            let (fp, replaced) = add_in(tx, device, card, alias, now, rng)?;
            // The new state goes out before the deletion of the replaced contact:
            // received in that order, the alias moves from one fingerprint to the other
            // on my other devices, which log the same
            // `ContactKeyChanged` (in the reverse order, the final state is the
            // same, without the warning).
            let time = sync::touch(tx, fp, now, false, me)?;
            sync::send_state(tx, device, fp, time, rng)?;
            if let Some(old) = replaced {
                let time = sync::touch(tx, old, now, true, me)?;
                sync::send_op(tx, device, SyncOp::Remove(old), time, rng)?;
            }
            let invited_me =
                requests::resolve_request(tx, fp, RequestResolution::AddedDirectly, now)?;
            // A new contact I add myself, who did not invite me: my
            // invitation is still to go (R55).
            if !known && !invited_me && !via_rescue {
                requests::record_invite_needed(tx, fp)?;
            }
            requests::attach_queued_to_contact(tx, fp)?;
            Ok(fp)
        })?;
        // Committed: a failed replay is logged, and retried by the next receive.
        requests::replay_committed(self, fp, now, rng);
        // Best effort, like the replay: the contact is added and committed,
        // so a store error here must not report the add as failed. The
        // user's own invitation, or my next message, still tells it.
        if via_rescue && let Ok(Some(body)) = self.acceptance_invite() {
            let Core { store, device, .. } = self;
            let _ = store.transaction(|tx| {
                requests::send_acceptance_invite(tx, device, fp, &body, now, rng).map(drop)
            });
        }
        Ok(fp)
    }

    /// Deletes a contact, its sessions, its stored card and its packets in the
    /// send queue, in a single transaction. The message history is
    /// kept. Used to get unstuck after adding a fraudulent card
    /// that claimed the keys of a real contact. Unknown: `UnknownContact`.
    /// Synchronized with my other devices.
    pub fn remove_contact(
        &mut self,
        contact: &Fingerprint,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            remove_in(tx, *contact, now)?;
            let time = sync::touch(tx, *contact, now, true, device.public().id())?;
            sync::send_op(tx, device, SyncOp::Remove(*contact), time, rng)
        })
    }

    /// Marks the contact as verified (security code compared).
    /// Synchronized with my other devices.
    pub fn mark_verified(
        &mut self,
        contact: &Fingerprint,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            set_verified_in(tx, *contact, true, now)?;
            let time = sync::touch(tx, *contact, now, false, device.public().id())?;
            sync::send_state(tx, device, *contact, time, rng)
        })
    }

    /// Removes the verified mark (codes compared by mistake, or a doubt).
    /// Synchronized with my other devices.
    pub fn unmark_verified(
        &mut self,
        contact: &Fingerprint,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            set_verified_in(tx, *contact, false, now)?;
            let time = sync::touch(tx, *contact, now, false, device.public().id())?;
            sync::send_state(tx, device, *contact, time, rng)
        })
    }

    /// Blocks a known contact: its texts are dropped without an ack (the
    /// sender sees them undelivered), its mailboxes are no longer watched
    /// (no fetch, no push wake), nothing is sent to it, and the apps hide
    /// it and its history, which stays stored. Its card updates are still
    /// accepted, so that unblocking finds working sessions. The block
    /// survives the contact's deletion: its card is not added again until
    /// it is unblocked. Synchronized with my other devices. The fingerprint
    /// of a pending request can be blocked too (`block_request`): the
    /// request is closed. Neither a contact nor a requester:
    /// `UnknownContact`.
    pub fn block_contact(
        &mut self,
        contact: &Fingerprint,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let known = tx.get_contact(*contact)?.is_some()
                || requests::get_request(tx, *contact)?.is_some();
            if !known {
                return Err(CoreError::UnknownContact);
            }
            set_block_in(tx, device, *contact, true, now, rng)
        })
    }

    /// Keeps the unsent text typed for a known contact, replacing the
    /// previous one; empty or blank: deletes it. Too long: `TooLarge`, the
    /// previous draft kept. Unknown: `UnknownContact`. Blocked (here or by
    /// another of my devices, the block erased the draft): nothing is kept,
    /// and no error. Local to this device: never synchronized, logged or
    /// noted as a change.
    pub fn set_draft(&mut self, contact: &Fingerprint, text: &str, now: u64) -> Result<()> {
        self.ensure_active()?;
        if text.len() > MAX_TEXT_LEN {
            return Err(CoreError::TooLarge);
        }
        self.store.transaction(|tx| {
            tx.get_contact(*contact)?.ok_or(CoreError::UnknownContact)?;
            if tx.block_state(*contact)?.blocked {
                return Ok(());
            }
            if text.trim().is_empty() {
                tx.delete_draft(*contact)
            } else {
                tx.put_draft(*contact, text, now)
            }
        })
    }

    /// The draft kept for `contact`, if any.
    pub fn draft(&self, contact: &Fingerprint) -> Result<Option<String>> {
        self.store.draft(*contact)
    }

    /// Sets (`Some`) or clears (`None`) the avatar of a known contact,
    /// replacing the previous one. Invalid: `Malformed` or `TooLarge`, the
    /// previous avatar kept. Unknown: `UnknownContact`. Kept while the
    /// contact is blocked, so that unblocking finds it; erased with the
    /// contact. Synchronized with my other devices (`SyncOp::Avatar`, in
    /// the same transaction), its date strictly after the last known one;
    /// never logged, noted as a change nor sent to the contact. Clearing
    /// an absent avatar does nothing.
    pub fn set_contact_avatar(
        &mut self,
        contact: &Fingerprint,
        avatar: Option<&ContactAvatar>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        if let Some(avatar) = avatar {
            avatar.check()?;
        }
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            tx.get_contact(*contact)?.ok_or(CoreError::UnknownContact)?;
            let known = tx.contact_avatar(*contact)?;
            if avatar.is_none() && known.as_ref().is_none_or(|r| r.value.is_none()) {
                return Ok(());
            }
            let at = now.max(known.map_or(0, |r| r.at).saturating_add(1));
            tx.put_contact_avatar(*contact, avatar.map(avatar_row), at)?;
            sync::send_avatar(tx, device, *contact, avatar, at, SealTime::at(now), rng)
        })
    }

    /// Every contact's avatar on this device, by fingerprint. A read
    /// only: it works on the read-only opening. A photo stored before the
    /// limit was lowered is still shown.
    pub fn contact_avatars(&self) -> Result<Vec<(Fingerprint, ContactAvatar)>> {
        self.store
            .contact_avatars()?
            .into_iter()
            .map(|(fp, kind, data)| Ok((fp, avatar_of_row(kind, data)?)))
            .collect()
    }

    /// Lifts the block of `contact`, known or not (a blocked contact may
    /// have been deleted since). The messages it sent while blocked stay
    /// dropped, even those fetched only now. Never blocked: no effect.
    /// Synchronized with my other devices.
    ///
    /// Nothing went to it while blocked (spec B6): my current card goes to
    /// it at once (`current_card`: signed now when this device holds the
    /// root unlocked, otherwise the stored one, if any), and this device's
    /// current bundle to its devices I hold a session with
    /// (`rotation::send_current_to`).
    pub fn unblock_contact(
        &mut self,
        contact: &Fingerprint,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        // Before the transaction (it reads and writes the store). Without
        // the root and without a stored card: no card, the bundle only.
        let card = match self.current_card() {
            Ok(card) => Some(card),
            Err(CoreError::RootLocked | CoreError::NotAdmin) => None,
            Err(e) => return Err(e),
        };
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            if !tx.block_state(*contact)?.blocked {
                return Ok(());
            }
            set_block_in(tx, device, *contact, false, now, rng)?;
            rotation::send_current_to(tx, device, *contact, card.as_ref(), now, rng)
        })
    }

    /// Changes the alias of a known contact; an empty alias removes it. Alias
    /// too long: `TooLarge`; already taken by another contact: refused.
    /// Synchronized with my other devices.
    pub fn set_alias(
        &mut self,
        contact: &Fingerprint,
        alias: &str,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.ensure_active()?;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            set_alias_in(tx, *contact, alias, now)?;
            let time = sync::touch(tx, *contact, now, false, device.public().id())?;
            sync::send_state(tx, device, *contact, time, rng)
        })
    }

    /// Finds a contact by alias, otherwise by fingerprint (displayed form, with
    /// or without dashes). Unknown: `UnknownContact`.
    pub fn resolve(&self, fp_or_alias: &str) -> Result<Fingerprint> {
        let s = fp_or_alias.trim();
        if !s.is_empty()
            && let Some(c) = self.store.find_contact_by_alias(s)?
        {
            return Ok(c.fp);
        }
        if let Some(fp) = parse_fingerprint(s)
            && self.store.get_contact(fp)?.is_some()
        {
            return Ok(fp);
        }
        Err(CoreError::UnknownContact)
    }

    /// All contacts, sorted by alias.
    pub fn contacts(&self) -> Result<Vec<ContactSummary>> {
        let blocked = self.store.blocked_fingerprints()?;
        self.store
            .list_contacts()?
            .into_iter()
            .map(|row| {
                let card = load_card(&row.card)?;
                Ok(ContactSummary {
                    fingerprint: row.fp,
                    alias: alias_of(&row.alias),
                    display_name: card.display_name,
                    verified: row.verified,
                    blocked: blocked.contains(&row.fp),
                })
            })
            .collect()
    }

    /// The blocked fingerprints that are no contact (a blocked requester,
    /// or a blocked contact deleted since), sorted: `contacts` does not
    /// list them, and `unblock_contact` takes them.
    pub fn blocked_strangers(&self) -> Result<Vec<Fingerprint>> {
        let mut out = Vec::new();
        for fp in self.store.blocked_fingerprints()? {
            if self.store.get_contact(fp)?.is_none() {
                out.push(fp);
            }
        }
        out.sort_by_key(|fp| fp.0);
        Ok(out)
    }

    /// Upkeep of the key bundles, at each sync (and each key maintenance):
    /// the bundles set aside because dated too far ahead are observed again
    /// (spec §5.3: accepted once my clock reaches them, dropped 30 days
    /// after they arrived), and the high marks of a contact deleted 37 days
    /// ago are dropped. Does nothing on a core opened for reading.
    pub fn recheck_bundles(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<()> {
        self.ensure_active()?;
        if self.store.is_read_only() {
            return Ok(());
        }
        let Core { store, device, .. } = self;
        let own_changed = store.transaction(|tx| recheck_deferred(tx, device, now, rng))?;
        if own_changed {
            self.reload_own_devices()?;
        }
        Ok(())
    }

    /// Alias of a known contact, if it has one.
    pub(super) fn alias_in(q: &impl Queries, fp: Fingerprint) -> Result<Option<String>> {
        Ok(q.get_contact(fp)?.and_then(|c| alias_of(&c.alias)))
    }
}

/// Verified card, ready to be written.
pub(super) struct Checked {
    fp: Fingerprint,
    bytes: Vec<u8>,
    /// Devices removed relative to the known card.
    revoked: Vec<DeviceId>,
    old: Option<ContactRow>,
}

/// All the checks of a contact card, without writing anything:
/// signature, not my identity nor one of my devices, no device of
/// another contact, a valid identity stamp (its own or the stored card's:
/// `InvalidStamp` otherwise), list identical to or newer than the known
/// one.
pub(super) fn check_card(q: &impl Queries, card: &ContactCard) -> Result<Checked> {
    card.verify()?;
    let fp = card.fingerprint();
    let own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
    if fp == own.list.root.fingerprint() {
        return Err(CoreError::Malformed("card of my own identity"));
    }
    let claimed: Vec<DevicePublic> = card.devices.certs.iter().map(|c| c.device).collect();
    if own
        .list
        .certs
        .iter()
        .any(|mine| claimed.iter().any(|d| overlaps(d, &mine.device)))
    {
        return Err(CoreError::Malformed("card claiming one of my devices"));
    }
    // A device (its full `DeviceId`) belongs to a single contact only:
    // otherwise a contact could get itself attributed another's messages.
    // Its X25519 key alone proves nothing (spec B4): two contacts listing
    // the same `dh` with different signing keys do not exclude each other.
    if let Some(by) = contact_claiming(q, Some(fp), &claimed)? {
        return Err(CoreError::DeviceTaken { by });
    }
    let old = q.get_contact(fp)?;
    let old_card = old.as_ref().map(|o| load_card(&o.card)).transpose()?;
    // Stored with the newer introduction secret, and the stamp of the card
    // stored when this one has none (`intro::keep_newest`), which must be
    // the identity's (spec F3 §7.3): one evaluation, remembered.
    let kept = super::intro::keep_newest(old_card.as_ref(), card);
    if !kept
        .stamp
        .is_some_and(|nonce| crate::stamp::check(&card.devices.root, nonce))
    {
        return Err(CoreError::InvalidStamp);
    }
    let bytes = kept.encode();
    let mut revoked = Vec::new();
    if let Some(old_card) = &old_card
        && card.devices != old_card.devices
    {
        if !card.devices.supersedes(&old_card.devices) {
            return Err(CoreError::Malformed(
                "device list older than or diverging from the known one",
            ));
        }
        let kept: HashSet<DeviceId> = card.devices.certs.iter().map(|c| c.device.id()).collect();
        revoked = old_card
            .devices
            .certs
            .iter()
            .map(|c| c.device.id())
            .filter(|id| !kept.contains(id))
            .collect();
    }
    Ok(Checked {
        fp,
        bytes,
        revoked,
        old,
    })
}

/// Normalizes an alias: no surrounding whitespace, at most `MAX_ALIAS_LEN` bytes.
fn clean_alias(alias: &str) -> Result<&str> {
    let alias = alias.trim();
    if alias.len() > MAX_ALIAS_LEN {
        return Err(CoreError::TooLarge);
    }
    Ok(alias)
}

/// Adds (or updates) a contact in `q`, with all the
/// checks of `add_contact`. Every check precedes the first
/// write. Returns the fingerprint and the replaced contact (same alias, other
/// fingerprint), if there is one.
pub(super) fn add_in(
    q: &impl Queries,
    device: &DeviceKeys,
    card: &ContactCard,
    alias: Option<&str>,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<(Fingerprint, Option<Fingerprint>)> {
    let alias = alias
        .map(clean_alias)
        .transpose()?
        .filter(|a| !a.is_empty());
    let c = check_card(q, card)?;
    let fp = c.fp;
    let mut verified = c.old.as_ref().is_some_and(|o| o.verified);
    let stored_alias = match (alias, &c.old) {
        (Some(a), _) => a.to_owned(),
        (None, Some(old)) => old.alias.clone(),
        (None, None) => String::new(),
    };
    // Revoked devices: told (they may not know), then no more sessions.
    sync::notify_revoked(q, device, card, &c.revoked, now, rng)?;
    for id in &c.revoked {
        q.delete_sessions_for_device(fp, *id)?;
    }
    let mut replaced = None;
    if let Some(a) = alias
        && let Some(other) = q.find_contact_by_alias(a)?
        && other.fp != fp
    {
        // Dated by my clock, never by the card's (spec B5): its owner
        // chooses the dates of its certificates.
        log(
            q,
            now,
            None,
            &TransparencyEvent::ContactKeyChanged {
                alias: a.to_owned(),
                old: other.fp,
                new: fp,
            },
        )?;
        delete_in(q, other.fp, now)?;
        replaced = Some(other.fp);
        verified = false;
    }
    q.upsert_contact(fp, &c.bytes, &stored_alias, verified, now)?;
    observe_card_and_resend(q, device, fp, card, &card.bundles, now, rng)?;
    backup::mark_dirty(q, now)?;
    Ok((fp, replaced))
}

/// State of a contact received from one of my devices (`SyncOp::Upsert`): card
/// (kept if the known card is newer), exact alias (empty: none). The verified
/// status of a known contact is its own register (`merge_verified`, applied
/// by the caller); `verified` only seeds a contact this device did not know.
/// Every check precedes the first write.
///
/// Alias held by another contact: if the operation (`clock`) beats
/// the last known operation on that other contact, it loses it; otherwise
/// the received alias is dropped (the contact no longer has one). Thus the alias goes to
/// the most recent operation on all my devices, whatever the
/// arrival order.
///
/// A pending request of the same fingerprint is closed (spec §7.6), and the
/// card's devices' packets in the queue of unknown senders join its held
/// ones: the receive replays them once committed. The rescued messages held
/// for it go to the conversation as received (`rescue::record_held`).
#[allow(clippy::too_many_arguments)]
pub(super) fn upsert_in(
    q: &impl Queries,
    device: &DeviceKeys,
    card: &ContactCard,
    alias: &str,
    verified: bool,
    clock: &ContactClock,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let mut alias = clean_alias(alias)?;
    let fp = card.fingerprint();
    let known = q.get_contact(fp)?;
    // Known card is newer (already updated): only the state changes.
    let keep_known = match &known {
        Some(old) => {
            card.verify().is_ok() && load_card(&old.card)?.devices.supersedes(&card.devices)
        }
        None => false,
    };
    let (bytes, revoked) = if keep_known {
        let old = known.ok_or(CoreError::UnknownContact)?;
        let kept = super::intro::keep_newest(Some(card), &load_card(&old.card)?);
        (kept.encode(), Vec::new())
    } else {
        let c = check_card(q, card)?;
        (c.bytes, c.revoked)
    };
    let mut strip = None;
    if !alias.is_empty()
        && let Some(other) = q.find_contact_by_alias(alias)?
        && other.fp != fp
    {
        if clock.newer_than(q.contact_clock(other.fp)?.as_ref()) {
            // The alias moves to another fingerprint: same warning as a local
            // add (`add_in`).
            log(
                q,
                now,
                None,
                &TransparencyEvent::ContactKeyChanged {
                    alias: alias.to_owned(),
                    old: other.fp,
                    new: fp,
                },
            )?;
            strip = Some(other);
        } else {
            alias = "";
        }
    }
    // Revoked devices: told (this device may be the only one of the contact
    // with a session with them), then no more sessions.
    sync::notify_revoked(q, device, card, &revoked, now, rng)?;
    for id in &revoked {
        q.delete_sessions_for_device(fp, *id)?;
    }
    if let Some(other) = strip {
        q.upsert_contact(other.fp, &other.card, "", other.verified, now)?;
    }
    let verified = match q.get_contact(fp)? {
        Some(known) => known.verified,
        None => verified,
    };
    q.upsert_contact(fp, &bytes, alias, verified, now)?;
    // The received card's bundles, against the card kept (the received one
    // when newer): an older card's are stale, or refused for a device the
    // kept card no longer lists.
    let kept = load_card(&bytes)?;
    observe_card_and_resend(q, device, fp, &kept, &card.bundles, now, rng)?;
    backup::mark_dirty(q, now)?;
    requests::resolve_request(q, fp, RequestResolution::AddedDirectly, now)?;
    requests::attach_queued_to_contact(q, fp)?;
    Ok(())
}

/// Quarantine reason for a refused card update (fixed text).
pub(super) const R_CARD_REFUSED: &str = "card update refused";

/// Outcome of verifying an acceptable card update.
pub(super) enum CardUpdate {
    /// Valid card, with the same root, with a version lower than or identical to the known one:
    /// already superseded, nothing to write (duplicate acked).
    Superseded,
    /// Newer and verified: to apply with [`apply_card_update`].
    Newer(VerifiedCard),
}

/// New card, fully verified, ready to be written.
pub(super) struct VerifiedCard {
    checked: Checked,
    /// Devices absent from the known card.
    added: Vec<DeviceId>,
}

/// Verifies the new card `card` of a known contact (`current`), received from
/// it (`Body::CardUpdate`): same fingerprint and same root (otherwise refusal);
/// valid card with a lower version, or same version and same list:
/// superseded; same version and different list: refusal; newer: all
/// the checks of `add_contact` (`check_card`, shared: signatures,
/// none of my devices, no device of another contact). Writes nothing.
/// Refusal: `Ok(Err(reason))`; `Err`: storage failure only.
pub(super) fn verify_card_update(
    q: &impl Queries,
    current: &ContactRow,
    card: &ContactCard,
) -> Result<core::result::Result<CardUpdate, &'static str>> {
    let old = load_card(&current.card)?;
    if card.fingerprint() != current.fp || card.devices.root != old.devices.root {
        return Ok(Err(R_CARD_REFUSED));
    }
    let version = card.devices.version;
    if version < old.devices.version
        || (version == old.devices.version && card.devices == old.devices)
    {
        // Acked only if valid: the ack never covers
        // a forged card.
        if card.verify().is_err() {
            return Ok(Err(R_CARD_REFUSED));
        }
        return Ok(Ok(CardUpdate::Superseded));
    }
    if version == old.devices.version {
        // Two different lists signed at the same version: root
        // equivocation, never masked.
        return Ok(Err(R_CARD_REFUSED));
    }
    let checked = match check_card(q, card) {
        Ok(c) => c,
        Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
        Err(_) => return Ok(Err(R_CARD_REFUSED)),
    };
    let added = card
        .devices
        .certs
        .iter()
        .map(|n| n.device.id())
        .filter(|id| !old.devices.certs.iter().any(|o| o.device.id() == *id))
        .collect();
    Ok(Ok(CardUpdate::Newer(VerifiedCard { checked, added })))
}

/// Applies a card update verified by [`verify_card_update`]:
/// the card is replaced (alias and verified status kept: same root) and
/// the sessions of removed devices are deleted, including that of
/// the device that sent it if it is one of them. Returns the added devices
/// and the number of removed devices. My messages the contact never
/// received go again to the added devices (`send::resend_unreceived`, spec
/// §9: whichever path brought the card, the contact may have changed
/// devices). To be called in the receive transaction. The sender's session
/// may not be written yet (an invite held by `on_contact_device`): sealing
/// for an added device then opens a session of mine with it. No error due
/// to the content.
pub(super) fn apply_card_update(
    q: &impl Queries,
    device: &DeviceKeys,
    current: &ContactRow,
    card: &ContactCard,
    verified: VerifiedCard,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<(Vec<DeviceId>, u32)> {
    let c = verified.checked;
    sync::notify_revoked(q, device, card, &c.revoked, now, rng)?;
    for id in &c.revoked {
        q.delete_sessions_for_device(c.fp, *id)?;
    }
    q.upsert_contact(c.fp, &c.bytes, &current.alias, current.verified, now)?;
    observe_card_and_resend(q, device, c.fp, card, &card.bundles, now, rng)?;
    // Not a backup change: a contact free to send card updates could
    // otherwise trigger my backup writes at will and match their timing to
    // my slot. The new card goes with the next write (one of my own
    // changes, or the refresh within `BACKUP_REFRESH_SECS`).
    send::resend_unreceived(q, device, c.fp, &verified.added, now, rng)?;
    let removed = u32::try_from(c.revoked.len()).unwrap_or(u32::MAX);
    Ok((verified.added, removed))
}

/// The bundle a send to `device` of the contact `fp` uses (spec §5.3): the
/// high mark kept for it in `contact_bundles`, the `VersionedBundle` of
/// greatest `gen` accepted. `None`: no bundle known for that device.
pub(super) fn effective_bundle(
    q: &impl Queries,
    fp: Fingerprint,
    device: DeviceId,
) -> Result<Option<VersionedBundle>> {
    let row: Option<Vec<u8>> = q
        .conn()
        .query_row(
            "SELECT bundle FROM contact_bundles WHERE contact_fp = ?1 AND device_id = ?2",
            rusqlite::params![fp.0.as_slice(), device.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    row.map(|b| {
        postcard::from_bytes(&b).map_err(|_| CoreError::Store("unreadable stored bundle".into()))
    })
    .transpose()
}

/// Quarantine reason for a refused key bundle (fixed text).
pub(super) const R_BUNDLE_REFUSED: &str = "key bundle refused";

/// A bundle dated more than this ahead of my clock is set aside (spec §5.3
/// (d)): one day.
pub(super) const MAX_BUNDLE_FUTURE_SECS: u64 = 86_400;

/// A bundle set aside is dropped this long after it arrived: 30 days.
pub(super) const KEEP_DEFERRED_SECS: u64 = 2_592_000;

/// The high marks of a deleted contact are kept this long, the age past
/// which a card is too old to write to (`send::MAX_BUNDLE_AGE_SECS`, 37
/// days): an older card added back within it cannot roll them back.
pub(super) const KEEP_REMOVED_MARKS_SECS: u64 = send::MAX_BUNDLE_AGE_SECS;

/// What [`observe_bundle`] made of a key bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observed {
    /// Kept: the device's new high mark.
    Accepted,
    /// Valid, but its `gen` is not above the high mark (a replay, an older
    /// card): nothing written.
    Stale,
    /// Valid and newer, but dated more than a day ahead: set aside in
    /// `deferred_bundles`, observed again later (`recheck_deferred`).
    Deferred,
    /// Not of a device the card certifies, or not signed by it.
    Refused,
}

/// Checks (a) and (b) of `observe_bundle`, without reading or writing
/// anything: `vb` is the bundle of a device that `devices` certifies, signed
/// by it (`VersionedBundle::verify`), without one-time key.
pub(super) fn bundle_ok(devices: &DeviceList, vb: &VersionedBundle) -> bool {
    devices.certs.iter().any(|c| c.device == vb.bundle.device)
        && vb.bundle.opk.is_none()
        && vb.verify().is_ok()
}

/// The single entry point of a contact's key bundle (spec §5.3), whatever
/// brought it: card added, `CardUpdate`, `Upsert` and `SyncDevices` of my
/// devices, link packet, backup restore, `BundleUpdate`. `card` is the
/// verified card of `fp` as stored. Accepted only if (a) `card` certifies
/// the device `vb.bundle.device`, (b) that device signed `vb`, (c) `gen` is
/// strictly above the device's high mark and (d) `issued_at` is at most a
/// day ahead of `now`. A bundle failing only (d) is set aside
/// (`deferred_bundles`, at most one per device, the greatest `gen`) and
/// observed again later instead of being lost. An accepted bundle becomes
/// the high mark (its `removed_at` cleared) and drops a set-aside one of no
/// greater `gen`.
pub(super) fn observe_bundle(
    q: &impl Queries,
    fp: Fingerprint,
    card: &ContactCard,
    vb: &VersionedBundle,
    now: u64,
) -> Result<Observed> {
    if !bundle_ok(&card.devices, vb) {
        return Ok(Observed::Refused);
    }
    let device = vb.bundle.device.id();
    if effective_bundle(q, fp, device)?.is_some_and(|mark| vb.r#gen <= mark.r#gen) {
        return Ok(Observed::Stale);
    }
    if vb.issued_at > now.saturating_add(MAX_BUNDLE_FUTURE_SECS) {
        defer(q, fp, device, vb, now)?;
        return Ok(Observed::Deferred);
    }
    q.conn()
        .execute(
            "INSERT INTO contact_bundles (contact_fp, device_id, gen, bundle, removed_at) \
             VALUES (?1, ?2, ?3, ?4, NULL) \
             ON CONFLICT (contact_fp, device_id) DO UPDATE \
             SET gen = excluded.gen, bundle = excluded.bundle, removed_at = NULL",
            rusqlite::params![
                fp.0.as_slice(),
                device.0.as_slice(),
                to_i64(vb.r#gen),
                ser_bundle(vb)?
            ],
        )
        .map_err(map_err)?;
    drop_deferred_upto(q, fp, device, vb.r#gen)?;
    Ok(Observed::Accepted)
}

/// [`observe_bundle`], then, when it lifted a mark too old to write to
/// (`send::bundle_stale`) with a fresh one, my messages the contact never
/// received go again to that device (`send::resend_unreceived`): a device
/// skipped because its bundle was stale gets them once its new bundle is
/// known.
#[allow(clippy::too_many_arguments)]
pub(super) fn observe_and_resend(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    card: &ContactCard,
    vb: &VersionedBundle,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Observed> {
    let (seen, refreshed) = observe_refresh(q, fp, card, vb, now)?;
    if refreshed {
        send::resend_unreceived(q, device, fp, &[vb.bundle.device.id()], now, rng)?;
    }
    Ok(seen)
}

/// [`observe_bundle`], also telling whether the accepted bundle replaced a
/// stale mark (`send::bundle_stale` at `now`) with one that is not.
fn observe_refresh(
    q: &impl Queries,
    fp: Fingerprint,
    card: &ContactCard,
    vb: &VersionedBundle,
    now: u64,
) -> Result<(Observed, bool)> {
    let was_stale = effective_bundle(q, fp, vb.bundle.device.id())?
        .is_some_and(|mark| send::bundle_stale(mark.issued_at, now));
    let seen = observe_bundle(q, fp, card, vb, now)?;
    let refreshed =
        seen == Observed::Accepted && was_stale && !send::bundle_stale(vb.issued_at, now);
    Ok((seen, refreshed))
}

/// The bundles `bundles` of contact `fp` whose verified card `card` was just
/// stored (or is the stored one): first the marks and set-aside bundles of
/// the devices `card` no longer lists are dropped (spec §5.3: a device
/// removed from a card loses its mark), the marks of those it lists are the
/// contact's again (kept from a deletion, `delete_in`); then each bundle is
/// observed (`observe_bundle`, an older one changes nothing). Returns the
/// devices whose stale mark a fresh bundle replaced.
pub(super) fn observe_card(
    q: &impl Queries,
    fp: Fingerprint,
    card: &ContactCard,
    bundles: &[VersionedBundle],
    now: u64,
) -> Result<Vec<DeviceId>> {
    let listed: Vec<DeviceId> = card.devices.certs.iter().map(|c| c.device.id()).collect();
    for table in ["contact_bundles", "deferred_bundles"] {
        for gone in device_ids(q, table, fp)?
            .into_iter()
            .filter(|d| !listed.contains(d))
        {
            q.conn()
                .execute(
                    &format!("DELETE FROM {table} WHERE contact_fp = ?1 AND device_id = ?2"),
                    rusqlite::params![fp.0.as_slice(), gone.0.as_slice()],
                )
                .map_err(map_err)?;
        }
    }
    q.conn()
        .execute(
            "UPDATE contact_bundles SET removed_at = NULL WHERE contact_fp = ?1",
            rusqlite::params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    let mut refreshed = Vec::new();
    for vb in bundles {
        if observe_refresh(q, fp, card, vb, now)?.1 {
            refreshed.push(vb.bundle.device.id());
        }
    }
    Ok(refreshed)
}

/// [`observe_card`], then my messages the contact never received go again
/// to the devices whose stale mark it replaced (`send::resend_unreceived`).
#[allow(clippy::too_many_arguments)]
pub(super) fn observe_card_and_resend(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    card: &ContactCard,
    bundles: &[VersionedBundle],
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let refreshed = observe_card(q, fp, card, bundles, now)?;
    send::resend_unreceived(q, device, fp, &refreshed, now, rng)?;
    Ok(())
}

/// The high marks of `fp` that its card `card` does not carry (a newer
/// bundle learnt since): what a link packet or a backup adds to the card so
/// that the new device starts from the same marks. A deleted contact's
/// kept marks are not among them.
pub(super) fn marks_beyond_card(
    q: &impl Queries,
    fp: Fingerprint,
    card: &ContactCard,
) -> Result<Vec<VersionedBundle>> {
    let mut stmt = q
        .conn()
        .prepare(
            "SELECT bundle FROM contact_bundles WHERE contact_fp = ?1 AND removed_at IS NULL \
             ORDER BY device_id",
        )
        .map_err(map_err)?;
    let rows: Vec<Vec<u8>> = stmt
        .query_map(rusqlite::params![fp.0.as_slice()], |r| r.get(0))
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?;
    let mut out = Vec::new();
    for bytes in rows {
        let vb = de_bundle(&bytes)?;
        if card.bundle_of(&vb.bundle.device) != Some(&vb) {
            out.push(vb);
        }
    }
    Ok(out)
}

/// The rule of [`observe_bundle`] for the bundle of one of my other devices
/// (`me`: this device), kept in `linked_bundles`: (a) my stored list
/// certifies it and it is not this device, (b) signed by it, (c) `gen`
/// above the one kept, (d) at most a day ahead, otherwise set aside under
/// my own fingerprint. An accepted bundle replaces the kept one.
pub(super) fn observe_own_bundle(
    q: &impl Queries,
    me: &DevicePublic,
    vb: &VersionedBundle,
    now: u64,
) -> Result<Observed> {
    let mut own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
    if vb.bundle.device == *me || !bundle_ok(&own.list, vb) {
        return Ok(Observed::Refused);
    }
    let device = vb.bundle.device;
    if own
        .bundles
        .iter()
        .any(|b| b.bundle.device == device && vb.r#gen <= b.r#gen)
    {
        return Ok(Observed::Stale);
    }
    let my_fp = own.list.root.fingerprint();
    if vb.issued_at > now.saturating_add(MAX_BUNDLE_FUTURE_SECS) {
        defer(q, my_fp, device.id(), vb, now)?;
        return Ok(Observed::Deferred);
    }
    own.bundles.retain(|b| b.bundle.device != device);
    own.bundles.push(vb.clone());
    q.put_meta(super::META_LINKED_BUNDLES, &own.bundles)?;
    drop_deferred_upto(q, my_fp, device.id(), vb.r#gen)?;
    Ok(Observed::Accepted)
}

/// My new list `list` written: the kept bundles of my devices it no
/// longer lists are dropped, then each of `bundles` (those of a card signed
/// by my root) is observed (`observe_own_bundle`, this device's skipped): a
/// list sealed before a newer bundle of mine arrived never rolls it back.
pub(super) fn observe_own_card(
    q: &impl Queries,
    me: &DevicePublic,
    list: &DeviceList,
    bundles: &[VersionedBundle],
    now: u64,
) -> Result<()> {
    let kept: Vec<VersionedBundle> = OwnDevices::read(q)?
        .map(|own| own.bundles)
        .unwrap_or_default()
        .into_iter()
        .filter(|b| list.certs.iter().any(|c| c.device == b.bundle.device))
        .collect();
    q.put_meta(super::META_LINKED_BUNDLES, &kept)?;
    for vb in bundles.iter().filter(|b| b.bundle.device != *me) {
        observe_own_bundle(q, me, vb, now)?;
    }
    Ok(())
}

/// Upkeep of the bundles, at each sync (`Core::recheck_bundles`) and each
/// key maintenance: the marks of a contact deleted `KEEP_REMOVED_MARKS_SECS`
/// ago and the bundles set aside `KEEP_DEFERRED_SECS` ago are dropped, then
/// each bundle still set aside is observed again (a contact's against its
/// stored card, one of mine against my list); one no longer deferred
/// leaves the table, whatever the outcome. Returns whether one of my own
/// devices' bundles was accepted (`linked_bundles` changed).
pub(super) fn recheck_deferred(
    q: &impl Queries,
    device: &DeviceKeys,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<bool> {
    q.conn()
        .execute(
            "DELETE FROM contact_bundles WHERE removed_at IS NOT NULL AND removed_at <= ?1",
            rusqlite::params![to_i64(now.saturating_sub(KEEP_REMOVED_MARKS_SECS))],
        )
        .map_err(map_err)?;
    q.conn()
        .execute(
            "DELETE FROM deferred_bundles WHERE received_at <= ?1",
            rusqlite::params![to_i64(now.saturating_sub(KEEP_DEFERRED_SECS))],
        )
        .map_err(map_err)?;
    let rows: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT contact_fp, device_id, bundle FROM deferred_bundles \
                 ORDER BY contact_fp, device_id",
            )
            .map_err(map_err)?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)?
    };
    let me = device.public();
    let my_fp = OwnDevices::read(q)?.map(|own| own.list.root.fingerprint());
    let mut own_changed = false;
    for (fp, id, bytes) in rows {
        let fp = Fingerprint(arr(fp)?);
        let id = DeviceId(arr(id)?);
        let vb = de_bundle(&bytes)?;
        let seen = if Some(fp) == my_fp {
            observe_own_bundle(q, &me, &vb, now)?
        } else if let Some(row) = q.get_contact(fp)? {
            observe_and_resend(q, device, fp, &load_card(&row.card)?, &vb, now, rng)?
        } else {
            Observed::Refused
        };
        own_changed |= Some(fp) == my_fp && seen == Observed::Accepted;
        if seen != Observed::Deferred {
            q.conn()
                .execute(
                    "DELETE FROM deferred_bundles WHERE contact_fp = ?1 AND device_id = ?2 \
                     AND gen <= ?3",
                    rusqlite::params![fp.0.as_slice(), id.0.as_slice(), to_i64(vb.r#gen)],
                )
                .map_err(map_err)?;
        }
    }
    Ok(own_changed)
}

/// Sets `vb` aside for the device `device` of `fp`: it replaces the one set
/// aside unless that one has a `gen` at least as great (at most one per
/// device). Dated `now`, its arrival.
fn defer(
    q: &impl Queries,
    fp: Fingerprint,
    device: DeviceId,
    vb: &VersionedBundle,
    now: u64,
) -> Result<()> {
    q.conn()
        .execute(
            "INSERT INTO deferred_bundles (contact_fp, device_id, gen, bundle, received_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT (contact_fp, device_id) DO UPDATE \
             SET gen = excluded.gen, bundle = excluded.bundle, \
             received_at = excluded.received_at \
             WHERE excluded.gen > deferred_bundles.gen",
            rusqlite::params![
                fp.0.as_slice(),
                device.0.as_slice(),
                to_i64(vb.r#gen),
                ser_bundle(vb)?,
                to_i64(now)
            ],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Drops the bundle set aside for `device` of `fp` if its `gen` is at most
/// `upto` (an accepted bundle supersedes it).
fn drop_deferred_upto(
    q: &impl Queries,
    fp: Fingerprint,
    device: DeviceId,
    upto: u64,
) -> Result<()> {
    q.conn()
        .execute(
            "DELETE FROM deferred_bundles WHERE contact_fp = ?1 AND device_id = ?2 AND gen <= ?3",
            rusqlite::params![fp.0.as_slice(), device.0.as_slice(), to_i64(upto)],
        )
        .map_err(map_err)?;
    Ok(())
}

/// The devices of `fp` with a row in `table` (`contact_bundles` or
/// `deferred_bundles`).
fn device_ids(q: &impl Queries, table: &str, fp: Fingerprint) -> Result<Vec<DeviceId>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT device_id FROM {table} WHERE contact_fp = ?1"
        ))
        .map_err(map_err)?;
    let rows: Vec<Vec<u8>> = stmt
        .query_map(rusqlite::params![fp.0.as_slice()], |r| r.get(0))
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?;
    rows.into_iter().map(|d| Ok(DeviceId(arr(d)?))).collect()
}

fn ser_bundle(vb: &VersionedBundle) -> Result<Vec<u8>> {
    postcard::to_allocvec(vb).map_err(|_| CoreError::Store("serialization".into()))
}

fn de_bundle(bytes: &[u8]) -> Result<VersionedBundle> {
    postcard::from_bytes(bytes).map_err(|_| CoreError::Store("unreadable stored bundle".into()))
}

/// Deletes a known contact from `q` (see `remove_contact`).
pub(super) fn remove_in(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<()> {
    q.get_contact(fp)?.ok_or(CoreError::UnknownContact)?;
    delete_in(q, fp, now)
}

/// Deletes the contact `fp` (`Queries::delete_contact`) after settling the
/// deliveries its deletion strands: the contact packets of my messages
/// that never left this device are failed at `now` (no failure notice: the
/// contact is gone) and leave the queue; those a node accepted, or may
/// hold (a deposit was tried), stay queued for their verdict or redeposit.
/// The changes are noted for `take_delivery_changes`.
pub(super) fn delete_in(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<()> {
    q.delete_meta(&requests::invite_outcome_key(fp))?;
    super::delivery::fail_stranded(q, fp, now)?;
    // Its high marks stay, dated, for `KEEP_REMOVED_MARKS_SECS`: the card
    // added back within it (an older one) cannot roll them back. What was
    // set aside goes.
    q.conn()
        .execute(
            "UPDATE contact_bundles SET removed_at = ?2 \
             WHERE contact_fp = ?1 AND removed_at IS NULL",
            rusqlite::params![fp.0.as_slice(), to_i64(now)],
        )
        .map_err(map_err)?;
    q.conn()
        .execute(
            "DELETE FROM deferred_bundles WHERE contact_fp = ?1",
            rusqlite::params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    q.delete_contact(fp)?;
    backup::mark_dirty(q, now)
}

/// Marks a known contact of `q` as verified.
/// A local verification change: its date strictly follows the last known
/// one, so that it wins over every change this device has seen.
fn set_verified_in(q: &impl Queries, fp: Fingerprint, verified: bool, now: u64) -> Result<()> {
    q.get_contact(fp)?.ok_or(CoreError::UnknownContact)?;
    let at = now.max(q.verified_at(fp)?.saturating_add(1));
    q.set_verified(fp, verified, at)?;
    backup::mark_dirty(q, now)
}

/// Local block change of `fp`, queued for my other devices. Its date
/// strictly follows the last known one, so that it wins over every change
/// this device has seen; a block starts its period, an unblock keeps it.
fn set_block_in(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    blocked: bool,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    set_block_sealed(q, device, fp, blocked, now, rng).map(drop)
}

/// As `set_block_in`, returning the packets sealed for my other devices.
pub(super) fn set_block_sealed(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    blocked: bool,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Packet>> {
    let known = q.block_state(fp)?;
    let at = now.max(known.at.saturating_add(1));
    let since = if blocked && !known.blocked {
        at
    } else {
        known.since
    };
    let state = BlockState { blocked, at, since };
    q.set_block_state(fp, &state)?;
    backup::mark_dirty(q, now)?;
    if blocked {
        on_blocked(q, fp, now)?;
    }
    sync::seal_block(q, device, fp, &state, SealTime::at(now), rng)
}

/// Merges a received block register: the most recent change wins; at an
/// equal date, the block, so that all my devices decide the same way. A
/// block also closes the pending request of `fp`.
pub(super) fn merge_block(
    q: &impl Queries,
    fp: Fingerprint,
    state: &BlockState,
    now: u64,
) -> Result<()> {
    let known = q.block_state(fp)?;
    if (state.at, state.blocked) > (known.at, known.blocked) {
        q.set_block_state(fp, state)?;
        backup::mark_dirty(q, now)?;
        if state.blocked {
            on_blocked(q, fp, now)?;
        }
    }
    Ok(())
}

/// What a block of `fp` erases, whichever path set it (local, synced,
/// restored): its draft, the reactions with it and their packets, the
/// ephemeral `seen` copies waiting, my key bundle updates waiting for it
/// (spec B6), and its pending request with every packet and rescued
/// message held for it.
pub(super) fn on_blocked(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<()> {
    q.delete_draft(fp)?;
    rotation::drop_waiting(q, fp)?;
    q.delete_reactions_with(fp)?;
    q.drop_reaction_packets_with(fp)?;
    q.delete_pending_seen_with(fp)?;
    requests::close_request(q, fp, RequestResolution::Blocked, now)?;
    Ok(())
}

/// Merges a received verified register: the most recent change wins; an
/// unknown date (an older device's `Upsert`, 0) can only add the mark.
pub(super) fn merge_verified(
    q: &impl Queries,
    fp: Fingerprint,
    verified: bool,
    at: u64,
    now: u64,
) -> Result<()> {
    let Some(row) = q.get_contact(fp)? else {
        return Ok(());
    };
    let known = q.verified_at(fp)?;
    if at > known {
        q.set_verified(fp, verified, at)?;
    } else if at == 0 && verified && !row.verified {
        q.set_verified(fp, true, known)?;
    } else {
        return Ok(());
    }
    backup::mark_dirty(q, now)
}

/// An avatar as stored: its kind and its bytes.
pub(super) fn avatar_row(avatar: &ContactAvatar) -> (AvatarKind, &[u8]) {
    match avatar {
        ContactAvatar::Emoji(value) => (AvatarKind::Emoji, value.as_bytes()),
        ContactAvatar::Photo(jpeg) => (AvatarKind::Photo, jpeg),
    }
}

/// Inverse of [`avatar_row`].
pub(super) fn avatar_of_row(kind: AvatarKind, data: Vec<u8>) -> Result<ContactAvatar> {
    Ok(match kind {
        AvatarKind::Emoji => ContactAvatar::Emoji(
            String::from_utf8(data)
                .map_err(|_| CoreError::Store("avatar emoji not UTF-8".into()))?,
        ),
        AvatarKind::Photo => ContactAvatar::Photo(data),
    })
}

/// Merges a received avatar register of `fp`, known contact or not (the
/// op may arrive before the contact's `Upsert`; `contact_avatars` shows it
/// once the contact exists). Checked first: invalid, `Malformed` or
/// `TooLarge`, nothing written. The most recent change wins; at an equal
/// date, the greater value (a set beats a clear, then by kind and bytes),
/// so that all my devices decide the same way. A value dated no later
/// than the contact's removal is dropped: the removal erased the avatar.
pub(super) fn merge_avatar(
    q: &impl Queries,
    fp: Fingerprint,
    avatar: Option<&ContactAvatar>,
    at: u64,
) -> Result<()> {
    if let Some(avatar) = avatar {
        avatar.check()?;
    }
    if q.contact_clock(fp)?
        .is_some_and(|c| c.removed && c.at >= at)
    {
        return Ok(());
    }
    let new = avatar.map(avatar_row);
    let known = q.contact_avatar(fp)?;
    let newer = match &known {
        None => true,
        Some(r) => {
            let old = r.value.as_ref().map(|(k, d)| (*k as u8, d.as_slice()));
            (at, new.map(|(k, d)| (k as u8, d))) > (r.at, old)
        }
    };
    if newer {
        q.put_contact_avatar(fp, new, at)?;
    }
    Ok(())
}

/// Changes the alias of a known contact of `q` at `now`; returns the stored
/// alias.
pub(super) fn set_alias_in(
    q: &impl Queries,
    fp: Fingerprint,
    alias: &str,
    now: u64,
) -> Result<String> {
    let row = q.get_contact(fp)?.ok_or(CoreError::UnknownContact)?;
    let alias = clean_alias(alias)?;
    if !alias.is_empty()
        && q.find_contact_by_alias(alias)?
            .is_some_and(|other| other.fp != fp)
    {
        return Err(CoreError::Malformed(
            "alias already used by another contact",
        ));
    }
    q.upsert_contact(row.fp, &row.card, alias, row.verified, now)?;
    backup::mark_dirty(q, now)?;
    Ok(alias.to_owned())
}

/// Are two devices the same device? A device is its full `DeviceId`
/// `(sig, dh)`, never its X25519 key alone (spec B4): a certificate proves
/// the signing key only, so a card can list anyone's `dh`.
pub(super) fn overlaps(a: &DevicePublic, b: &DevicePublic) -> bool {
    a.id() == b.id()
}

/// True if a contact other than `except`, or if my own device list
/// (read from the database, on the admin as on a linked device),
/// claims one of these devices. My devices open sessions between
/// themselves: a contact claiming one could impersonate me.
pub(super) fn claimed_by_other(
    q: &impl Queries,
    except: Option<Fingerprint>,
    devices: &[DevicePublic],
) -> Result<bool> {
    if let Some(own) = OwnDevices::read(q)?
        && own
            .list
            .certs
            .iter()
            .any(|c| devices.iter().any(|d| overlaps(d, &c.device)))
    {
        return Ok(true);
    }
    claimed_by_contact(q, except, devices)
}

/// True if a contact other than `except` claims one of these devices.
pub(super) fn claimed_by_contact(
    q: &impl Queries,
    except: Option<Fingerprint>,
    devices: &[DevicePublic],
) -> Result<bool> {
    Ok(contact_claiming(q, except, devices)?.is_some())
}

/// The contact other than `except` whose card lists one of these devices.
fn contact_claiming(
    q: &impl Queries,
    except: Option<Fingerprint>,
    devices: &[DevicePublic],
) -> Result<Option<Fingerprint>> {
    for row in q.list_contacts()? {
        if Some(row.fp) == except {
            continue;
        }
        let card = load_card(&row.card)?;
        if card
            .devices
            .certs
            .iter()
            .any(|c| devices.iter().any(|d| overlaps(d, &c.device)))
        {
            return Ok(Some(row.fp));
        }
    }
    Ok(None)
}

/// Inverse of `Display` for `Fingerprint`: lowercase base32, groups separated by `-`.
pub fn parse_fingerprint(s: &str) -> Option<Fingerprint> {
    let compact: String = s
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let bytes = data_encoding::BASE32_NOPAD
        .decode(compact.as_bytes())
        .ok()?;
    let arr: [u8; 32] = bytes.try_into().ok()?;
    Some(Fingerprint(arr))
}
