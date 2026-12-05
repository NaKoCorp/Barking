//! Key rotation from the foreground app (spec PQ §5.2) and the spread-out
//! broadcast of the new bundle (`BundleUpdate`, §5.6, B6).
//!
//! A rotation queues one `BundleUpdate` per recipient device in
//! `bundle_sends`, each with its own random delay: a send of all of them
//! at once would link every mailbox of mine for the relays and show how
//! many contacts I have. A due row is sealed then (`send_due`), with the
//! current bundle, and goes through the normal send queue, deposited again
//! until its ack. A newer rotation replaces a row still waiting, so a
//! superseded update never leaves.

use rand_core::CryptoRng;
use rusqlite::params;

use super::send::Target;
use super::{Core, OwnDevices, own_bundle, sync};
use crate::contact::ContactCard;
use crate::content::ExtContent;
use crate::envelope::Body;
use crate::handshake::ring::update_ring;
use crate::identity::{DeviceId, DeviceKeys, Fingerprint};
use crate::store::{Queries, arr, map_err, to_i64};
use crate::{CoreError, Result};

/// Longest random delay before a `BundleUpdate` leaves for one recipient
/// (72 hours, spec §5.6); each recipient draws its own, uniform over
/// `0..=MAX_BUNDLE_UPDATE_DELAY_SECS`.
pub const MAX_BUNDLE_UPDATE_DELAY_SECS: u64 = 259_200;

/// What a key maintenance did (`Core::maintain_prekeys`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MaintainOutcome {
    /// A new generation was issued (and its `BundleUpdate`s queued).
    pub rotated: bool,
    /// Retired generations destroyed.
    pub destroyed: u32,
}

impl Core {
    /// The foreground app's key maintenance, when it comes to the front and
    /// before its sync; the notification extension never calls it (spec
    /// §5.2). In one `IMMEDIATE` transaction on the ring read from the
    /// database: a rotation if the current generation is due (one at most,
    /// however late), then the destruction of the retired generations past
    /// their keep. A rotation queues a `BundleUpdate` for each device of
    /// each contact not blocked with which a session exists, and for each
    /// of my other devices, each after its own random delay
    /// (`MAX_BUNDLE_UPDATE_DELAY_SECS`); one still waiting is replaced.
    ///
    /// After a destruction the freed pages are already overwritten
    /// (`secure_delete`, on for every opening): the database runs in
    /// rollback journal mode, whose journal holds the pages as they were
    /// before the transaction and is deleted at its commit (encrypted by
    /// SQLCipher like the database, and on iOS under a per-file key the
    /// system drops with the file). `checkpoint_truncate` follows anyway:
    /// nothing in this mode, it empties the write-ahead log should the
    /// database ever use one.
    ///
    /// Then the set-aside bundles are observed again (`recheck_bundles`)
    /// and the updates due are sealed (`send_due_bundle_updates`). Does
    /// nothing on a core opened for reading.
    pub fn maintain_prekeys(
        &mut self,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<MaintainOutcome> {
        self.ensure_active()?;
        if self.store.is_read_only() {
            return Ok(MaintainOutcome::default());
        }
        let me = self.fingerprint();
        let Core { store, device, .. } = self;
        let outcome = store.immediate_transaction(|tx| {
            let (rotated, destroyed, r#gen) = update_ring(tx, |r| {
                let rotated = r.rotate_if_due(now, rng);
                let destroyed = r.expire(now);
                Ok((rotated, destroyed, r.current().r#gen))
            })?;
            if rotated {
                queue_bundle_updates(tx, device, me, r#gen, now, rng)?;
            }
            Ok(MaintainOutcome { rotated, destroyed })
        })?;
        if outcome.destroyed > 0 {
            self.store.checkpoint_truncate()?;
        }
        if outcome.rotated {
            // My stored card carries the new generation when the root is
            // at hand (`current_card` signs and stores it); locked, the
            // next signature does.
            match self.current_card() {
                Ok(_) | Err(CoreError::RootLocked | CoreError::NotAdmin) => {}
                Err(e) => return Err(e),
            }
        }
        self.recheck_bundles(now, rng)?;
        self.send_due_bundle_updates(now, rng)?;
        Ok(outcome)
    }

    /// Seals the `BundleUpdate`s whose delay is over (at each key
    /// maintenance and after each sync's deposits): this device's current
    /// bundle, for the device of the row, into the normal send queue. A row
    /// whose contact is now blocked or gone, or whose device left my list
    /// or the contact's card, is dropped unsent. Each row on its own: one
    /// that fails (unreadable, or its sealing fails) is dropped alone,
    /// what it wrote undone, and the others still leave; the next rotation
    /// queues its device again. Returns the number of rows so dropped, for
    /// the caller to log. Does nothing on a core opened for reading.
    pub fn send_due_bundle_updates(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<u32> {
        self.ensure_active()?;
        if self.store.is_read_only() {
            return Ok(0);
        }
        let me = self.fingerprint();
        let Core { store, device, .. } = self;
        store.immediate_transaction(|tx| send_due(tx, device, me, now, rng))
    }
}

/// Queues the `BundleUpdate` of generation `gen` for each recipient
/// (spec §5.6, B6): each device of a contact not blocked with which I hold
/// a session, and each of my other devices (`me` is my fingerprint), each
/// after its own delay drawn uniformly over `0..=MAX_BUNDLE_UPDATE_DELAY_SECS`.
/// A row still waiting for the same device is replaced.
fn queue_bundle_updates(
    q: &impl Queries,
    device: &DeviceKeys,
    me: Fingerprint,
    r#gen: u64,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let blocked = q.blocked_fingerprints()?;
    let mut recipients: Vec<(Fingerprint, DeviceId)> = Vec::new();
    for (fp, dev) in session_peers(q)? {
        if fp != me && !blocked.contains(&fp) && q.get_contact(fp)?.is_some() {
            recipients.push((fp, dev));
        }
    }
    if let Some(own) = OwnDevices::read(q)? {
        for (d, _) in own.others(&device.public()) {
            recipients.push((me, d.id()));
        }
    }
    for (fp, dev) in recipients {
        // Modulo bias below 2^-45: negligible for a delay.
        let delay = rng.next_u64() % (MAX_BUNDLE_UPDATE_DELAY_SECS + 1);
        q.conn()
            .execute(
                "INSERT INTO bundle_sends(contact_fp, device_id, gen, not_before) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(contact_fp, device_id) \
                 DO UPDATE SET gen = excluded.gen, not_before = excluded.not_before",
                params![
                    fp.0.as_slice(),
                    dev.0.as_slice(),
                    to_i64(r#gen),
                    to_i64(now.saturating_add(delay))
                ],
            )
            .map_err(map_err)?;
    }
    Ok(())
}

/// Drops the updates waiting for the contact `fp` (blocked: spec B6).
pub(super) fn drop_waiting(q: &impl Queries, fp: Fingerprint) -> Result<()> {
    q.conn()
        .execute(
            "DELETE FROM bundle_sends WHERE contact_fp = ?1",
            params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Every (contact, device) with which a session is stored.
fn session_peers(q: &impl Queries) -> Result<Vec<(Fingerprint, DeviceId)>> {
    let mut stmt = q
        .conn()
        .prepare("SELECT DISTINCT contact_fp, contact_device FROM sessions")
        .map_err(map_err)?;
    let rows: Vec<(Vec<u8>, Vec<u8>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?;
    rows.into_iter()
        .map(|(fp, dev)| Ok((Fingerprint(arr(fp)?), DeviceId(arr(dev)?))))
        .collect()
}

/// Seals the rows due at `now` (`Core::send_due_bundle_updates`), each
/// deleted, each under its own savepoint: a row that fails is undone and
/// counted (the returned number).
fn send_due(
    q: &impl Queries,
    device: &DeviceKeys,
    me: Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<u32> {
    let due: Vec<(Vec<u8>, Vec<u8>)> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT contact_fp, device_id FROM bundle_sends WHERE not_before <= ?1 \
                 ORDER BY not_before",
            )
            .map_err(map_err)?;
        stmt.query_map(params![to_i64(now)], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)?
    };
    if due.is_empty() {
        return Ok(0);
    }
    q.conn()
        .execute(
            "DELETE FROM bundle_sends WHERE not_before <= ?1",
            params![to_i64(now)],
        )
        .map_err(map_err)?;
    let body = bundle_update_body(q, device)?;
    let mut dropped = 0u32;
    for (fp, dev) in due {
        q.conn()
            .execute_batch("SAVEPOINT bundle_row")
            .map_err(map_err)?;
        let end = match send_row(q, device, me, fp, dev, &body, now, rng) {
            Ok(()) => "RELEASE bundle_row",
            Err(_) => {
                dropped = dropped.saturating_add(1);
                "ROLLBACK TO bundle_row; RELEASE bundle_row"
            }
        };
        q.conn().execute_batch(end).map_err(map_err)?;
    }
    Ok(dropped)
}

/// One due row of `send_due`: `body` sealed for its device, unless its
/// contact is now blocked or gone.
#[allow(clippy::too_many_arguments)]
fn send_row(
    q: &impl Queries,
    device: &DeviceKeys,
    me: Fingerprint,
    fp: Vec<u8>,
    dev: Vec<u8>,
    body: &Body,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let (fp, dev) = (Fingerprint(arr(fp)?), DeviceId(arr(dev)?));
    let target = if fp == me {
        Target::OwnDevice(dev)
    } else if q.get_contact(fp)?.is_none() || q.block_state(fp)?.blocked {
        return Ok(());
    } else {
        Target::ContactDevices(fp, vec![dev])
    };
    sync::seal_rowless(q, device, &target, body, now, rng).map(drop)
}

/// The `BundleUpdate` of this device's current bundle.
fn bundle_update_body(q: &impl Queries, device: &DeviceKeys) -> Result<Body> {
    Ok(ExtContent::BundleUpdate {
        bundle: Box::new(own_bundle(q, device)?),
    }
    .to_body())
}

/// At unblock (spec B6): my current card `card` (if any) for every device
/// of the contact `fp`, and this device's current bundle for those with
/// which I hold a session, at once. Nothing for a contact deleted since,
/// nor a card too large for a packet (logged).
pub(super) fn send_current_to(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    card: Option<&ContactCard>,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    if q.get_contact(fp)?.is_none() {
        return Ok(());
    }
    if let Some(card) = card {
        let body = Body::CardUpdate(Box::new(card.clone()));
        if sync::card_fits(q, &body, fp, now)? {
            sync::seal_rowless(q, device, &Target::Contact(fp), &body, now, rng)?;
        }
    }
    let devices: Vec<DeviceId> = session_peers(q)?
        .into_iter()
        .filter(|(f, _)| *f == fp)
        .map(|(_, d)| d)
        .collect();
    if !devices.is_empty() {
        let body = bundle_update_body(q, device)?;
        sync::seal_rowless(
            q,
            device,
            &Target::ContactDevices(fp, devices),
            &body,
            now,
            rng,
        )?;
    }
    Ok(())
}
