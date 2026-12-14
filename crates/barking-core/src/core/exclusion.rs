//! The moderation bulletin in the core (anti-abuse spec §6.5, §6.6): the
//! last accepted bulletin, its exclusions, and the one question the
//! receive and send paths ask.
//!
//! `barking-net` asks nodes for a bulletin during a sync when mine is more
//! than an hour old (`bulletin_due`), checks what they serve
//! (`check_bulletin`) and gives the newest valid one to `accept_bulletin`,
//! which replaces the exclusions whole and logs what changed, without any
//! fingerprint. An expired bulletin keeps applying: the app shows its age.

use std::collections::HashSet;

use barking_packet::Packet;
use barking_packet::bulletin::{self, Bulletin, Refusal, Trust};
use ed25519_dalek::VerifyingKey;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::log_limit::{LogLimiter, log_limited};
use super::receive::{R_BLOCKED, R_EXCLUDED};
use super::{Core, log};
use crate::identity::Fingerprint;
use crate::store::{Queries, map_err};
use crate::transparency::TransparencyEvent;
use crate::{CoreError, Result};

/// The last accepted bulletin (`Held`), under this meta key.
const META_BULLETIN: &str = "bulletin";
/// The applied bulletin's `admission` section, as JSON text (spec §8.5).
const META_ADMISSION: &str = "bulletin_admission";
/// `issued_at` of the bulletin whose staleness was last logged (`u64`).
const META_STALE_LOGGED: &str = "bulletin_stale_logged";
/// A bulletin older than this is asked for again (spec §6.5).
pub const BULLETIN_REFRESH_SECS: u64 = 3600;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Held {
    issued_at: u64,
    expires_at: u64,
    /// Key ids seen retired, refused for ever.
    retired: Vec<[u8; 8]>,
}

/// The bulletin this core applies, as the app shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BulletinStatus {
    pub issued_at: u64,
    pub expires_at: u64,
    pub exclusions: u32,
    /// Past `expires_at`: still applied, shown as stale.
    pub stale: bool,
}

/// What an accepted bulletin changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BulletinChange {
    pub added: u32,
    pub removed: u32,
}

impl Core {
    /// The keys a bulletin is checked against: the pinned ones, or those a
    /// test gives (`set_bulletin_keys`).
    pub(super) fn default_bulletin_keys() -> Vec<VerifyingKey> {
        bulletin::pinned_keys()
    }

    /// Tests only: trusts `keys` instead of the pinned bulletin keys.
    #[cfg(any(test, feature = "test-keys"))]
    pub fn set_bulletin_keys(&mut self, keys: Vec<VerifyingKey>) {
        self.bulletin_keys = keys;
    }

    /// My appeal against an exclusion (spec §6.7), dated `now` and signed
    /// by this device, in its text form (`Appeal::to_text`), for the mail
    /// to NakoCorp.
    pub fn appeal(&self, now: u64) -> Result<String> {
        crate::moderation::Appeal::sign(&self.devices, &self.device, now)?.to_text()
    }

    /// Is my identity excluded by the bulletin applied?
    pub fn identity_excluded(&self) -> Result<bool> {
        excluded(&self.store, &self.fingerprint())
    }

    /// Since when my own identity is excluded (the entry's `since`,
    /// `YYYY-MM-DD`); `None` when it is not.
    pub fn identity_excluded_since(&self) -> Result<Option<String>> {
        self.contact_excluded_since(&self.fingerprint())
    }

    /// Since when `contact` is excluded by the bulletin applied (the
    /// entry's `since`, `YYYY-MM-DD`); `None` when it is not.
    pub fn contact_excluded_since(&self, contact: &Fingerprint) -> Result<Option<String>> {
        self.store
            .conn()
            .query_row(
                "SELECT since FROM exclusions WHERE entry = ?1",
                params![crate::moderation::exclusion_entry(contact).as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)
    }

    /// `issued_at` of the bulletin applied, if any: what to tell a node
    /// (`Request::Bulletin { have }`).
    pub fn bulletin_have(&self) -> Result<Option<u64>> {
        Ok(held(&self.store)?.map(|h| h.issued_at))
    }

    /// The applied bulletin's `admission` section as JSON text (spec §8.5),
    /// if it has one: the gates and day keys the network client parses.
    pub fn bulletin_admission(&self) -> Result<Option<String>> {
        Ok(self
            .store
            .get_meta::<Option<String>>(META_ADMISSION)?
            .flatten())
    }

    /// A token request for `day` over `blinded` (spec §8.3), signed by this
    /// device under its certificate, with my stamp. No stamp yet:
    /// `InvalidStamp`; a device not in my list (or a link pending):
    /// `DeviceRemoved` / `LinkPending`.
    pub fn issue_request(
        &self,
        day: u32,
        blinded: Vec<u8>,
        rng: &mut impl rand_core::CryptoRng,
    ) -> Result<crate::admission::IssueRequest> {
        if self.pending {
            return Err(CoreError::LinkPending);
        }
        let stamp = super::identity_stamp::my_stamp(&self.store)?.ok_or(CoreError::InvalidStamp)?;
        let me = self.device.public();
        let cert = self
            .devices
            .certs
            .iter()
            .find(|c| c.device == me)
            .ok_or(CoreError::DeviceRemoved)?;
        crate::admission::IssueRequest::sign(cert, &self.device, stamp, day, blinded, rng)
    }

    /// No bulletin yet, or mine is more than an hour old: a sync asks.
    pub fn bulletin_due(&self, now: u64) -> Result<bool> {
        Ok(match held(&self.store)? {
            None => true,
            Some(h) => now.saturating_sub(h.issued_at) > BULLETIN_REFRESH_SECS,
        })
    }

    /// Checks a bulletin a node served, against the trusted keys and those
    /// seen retired, not against the date of mine: a valid bulletin older
    /// than mine is a stale node, not a lying one.
    pub fn check_bulletin(&self, bytes: &[u8], now: u64) -> std::result::Result<Bulletin, Refusal> {
        let retired = held(&self.store)
            .ok()
            .flatten()
            .map(|h| h.retired)
            .unwrap_or_default();
        bulletin::verify(
            bytes,
            Trust {
                keys: &self.bulletin_keys,
                retired: &retired,
                last_issued_at: None,
            },
            now,
        )
    }

    /// Applies `b` (from `check_bulletin`) if newer than mine: replaces the
    /// exclusions and logs `BulletinAccepted`. `None` when it is not newer.
    pub fn accept_bulletin(&mut self, b: &Bulletin, now: u64) -> Result<Option<BulletinChange>> {
        self.store.transaction(|tx| {
            let kept = held(tx)?;
            if kept.as_ref().is_some_and(|h| b.issued_at <= h.issued_at) {
                return Ok(None);
            }
            let before: HashSet<[u8; 32]> = entries(tx)?.into_iter().collect();
            let after: HashSet<[u8; 32]> = b.exclusions.iter().map(|e| e.entry).collect();
            let added = after.difference(&before).count();
            let removed = before.difference(&after).count();
            tx.conn()
                .execute("DELETE FROM exclusions", [])
                .map_err(map_err)?;
            {
                let mut ins = tx
                    .conn()
                    .prepare("INSERT INTO exclusions(entry, since) VALUES (?1, ?2)")
                    .map_err(map_err)?;
                for e in &b.exclusions {
                    ins.execute(params![&e.entry[..], e.since])
                        .map_err(map_err)?;
                }
            }
            let mut retired = kept.map(|h| h.retired).unwrap_or_default();
            for id in &b.retired_keys {
                if !retired.contains(id) {
                    retired.push(*id);
                }
            }
            tx.put_meta(
                META_BULLETIN,
                &Held {
                    issued_at: b.issued_at,
                    expires_at: b.expires_at,
                    retired,
                },
            )?;
            tx.put_meta(
                META_ADMISSION,
                &b.admission
                    .as_ref()
                    .filter(|v| !v.is_null())
                    .map(|v| v.to_string()),
            )?;
            let change = BulletinChange {
                added: u32::try_from(added).unwrap_or(u32::MAX),
                removed: u32::try_from(removed).unwrap_or(u32::MAX),
            };
            log(
                tx,
                now,
                None,
                &TransparencyEvent::BulletinAccepted {
                    issued_at: b.issued_at,
                    added: change.added,
                    removed: change.removed,
                },
            )?;
            Ok(Some(change))
        })
    }

    /// The bulletin applied, if any. A read only: the app asks it during a
    /// sync, on the read connection (`note_stale_bulletin` logs).
    pub fn bulletin_status(&self, now: u64) -> Result<Option<BulletinStatus>> {
        let Some(h) = held(&self.store)? else {
            return Ok(None);
        };
        let exclusions: u32 = self
            .store
            .conn()
            .query_row("SELECT count(*) FROM exclusions", [], |r| r.get(0))
            .map_err(map_err)?;
        Ok(Some(BulletinStatus {
            issued_at: h.issued_at,
            expires_at: h.expires_at,
            exclusions,
            stale: now >= h.expires_at,
        }))
    }

    /// Logs `BulletinStale` once per bulletin, the first time it is seen
    /// past its expiry (spec §6.6). Each sync asks, before it looks for a
    /// newer one.
    pub fn note_stale_bulletin(&mut self, now: u64) -> Result<()> {
        let Some(h) = held(&self.store)? else {
            return Ok(());
        };
        if now >= h.expires_at
            && self.store.get_meta::<u64>(META_STALE_LOGGED)? != Some(h.issued_at)
        {
            self.store.transaction(|tx| {
                tx.put_meta(META_STALE_LOGGED, &h.issued_at)?;
                log(
                    tx,
                    now,
                    None,
                    &TransparencyEvent::BulletinStale {
                        issued_at: h.issued_at,
                    },
                )
            })?;
        }
        Ok(())
    }
}

/// The one question the receive path asks (spec §6.6): does this core
/// refuse a packet from `fp` dated `sent_at`? `R_BLOCKED` for a local block
/// (`BlockState::drops`), `R_EXCLUDED` for an identity the last accepted
/// bulletin excludes, `None` otherwise.
pub(super) fn refusal(
    q: &impl Queries,
    fp: Fingerprint,
    sent_at: u64,
) -> Result<Option<&'static str>> {
    if q.block_state(fp)?.drops(sent_at) {
        Ok(Some(R_BLOCKED))
    } else if excluded(q, &fp)? {
        Ok(Some(R_EXCLUDED))
    } else {
        Ok(None)
    }
}

/// Is `fp` excluded by the last accepted bulletin?
pub(super) fn excluded(q: &impl Queries, fp: &Fingerprint) -> Result<bool> {
    q.conn()
        .query_row(
            "SELECT 1 FROM exclusions WHERE entry = ?1",
            params![crate::moderation::exclusion_entry(fp).as_slice()],
            |_| Ok(()),
        )
        .optional()
        .map(|r| r.is_some())
        .map_err(map_err)
}

/// Logs a packet dropped by `refusal` on a path that otherwise drops in
/// silence: an exclusion is logged with its packet and never its sender
/// (spec §6.6); a block stays silent, as before.
pub(super) fn log_dropped(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    now: u64,
    reason: &'static str,
) -> Result<()> {
    if reason != R_EXCLUDED {
        return Ok(());
    }
    log_limited(
        q,
        limiter,
        now,
        Some(packet.id),
        &TransparencyEvent::DecryptFailed {
            packet_id: packet.id,
            reason: reason.to_owned(),
        },
    )
}

/// Can this core send to `to`? Refused when it is blocked
/// (`ContactBlocked`), when my identity is excluded (`IdentityExcluded`,
/// reception goes on) or when `to` is (`ContactExcluded`).
pub(super) fn may_send(q: &impl Queries, me: &Fingerprint, to: &Fingerprint) -> Result<()> {
    if q.block_state(*to)?.blocked {
        return Err(CoreError::ContactBlocked);
    }
    if excluded(q, me)? {
        return Err(CoreError::IdentityExcluded);
    }
    if excluded(q, to)? {
        return Err(CoreError::ContactExcluded);
    }
    Ok(())
}

fn held(q: &impl Queries) -> Result<Option<Held>> {
    q.get_meta::<Held>(META_BULLETIN)
}

fn entries(q: &impl Queries) -> Result<Vec<[u8; 32]>> {
    let mut st = q
        .conn()
        .prepare("SELECT entry FROM exclusions")
        .map_err(map_err)?;
    let rows = st
        .query_map([], |r| r.get::<_, Vec<u8>>(0))
        .map_err(map_err)?;
    let mut out = Vec::new();
    for r in rows {
        if let Ok(e) = <[u8; 32]>::try_from(r.map_err(map_err)?) {
            out.push(e);
        }
    }
    Ok(out)
}
