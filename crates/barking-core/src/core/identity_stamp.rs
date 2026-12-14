//! My identity's stamp (anti-abuse spec F3 §7.3), in the core.
//!
//! A new or recovered identity has none: the app computes it in the
//! background (`stamp_state` gives the root key and the progress,
//! `crate::stamp::search` runs outside any lock on the core,
//! `record_stamp_progress` and `record_stamp` take the result). Kept under
//! `META_STAMP` and carried by my card, outside the root signature. My
//! other devices get it with my card (`SyncDevices`), a linked device from
//! the card its link brings.
//!
//! Until it exists, a contact can be added but no invitation goes: `invite`
//! remembers the contact (`META_STAMP_INVITES`), and `record_stamp` invites
//! each one still there. A card update to my contacts goes without it:
//! each of them keeps the stamp of the card it stored (`check_card`).

use rand_core::CryptoRng;

use super::send::Target;
use super::{Core, sync};
use crate::envelope::Body;
use crate::identity::{Fingerprint, RootPublic};
use crate::packet::Packet;
use crate::store::Queries;
use crate::{CoreError, Result};

/// My identity's stamp (`u64` nonce), once computed or received.
pub(super) const META_STAMP: &str = "stamp";
/// Evaluations the search of my stamp has run so far on this device
/// (`u64`), for its progress.
const META_STAMP_EVALUATED: &str = "stamp_evaluated";
/// Contacts to invite once my stamp exists (`Vec<Fingerprint>`).
const META_STAMP_INVITES: &str = "stamp_invites";

/// Where my identity's stamp stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StampState {
    /// Computed or received: my card carries it.
    Ready,
    /// Not yet: search the stamp of `root`. `evaluated` evaluations ran so
    /// far on this device; a search takes `expected` on average.
    Pending {
        root: RootPublic,
        evaluated: u64,
        expected: u64,
    },
}

/// My identity's stamp, if I have one.
pub(super) fn my_stamp(q: &impl Queries) -> Result<Option<u64>> {
    q.get_meta::<u64>(META_STAMP)
}

/// Takes `stamp`, from a card of mine, when I have none and it is the
/// stamp of `root`. Returns whether it was taken.
pub(super) fn adopt_own(q: &impl Queries, root: &RootPublic, stamp: Option<u64>) -> Result<bool> {
    let Some(nonce) = stamp else {
        return Ok(false);
    };
    if my_stamp(q)?.is_some() || !crate::stamp::check(root, nonce) {
        return Ok(false);
    }
    q.put_meta(META_STAMP, &nonce)?;
    Ok(true)
}

/// Remembers to invite `fp` once my stamp exists.
pub(super) fn wait_for_stamp(q: &impl Queries, fp: Fingerprint) -> Result<()> {
    let mut waiting = q
        .get_meta::<Vec<Fingerprint>>(META_STAMP_INVITES)?
        .unwrap_or_default();
    if !waiting.contains(&fp) {
        waiting.push(fp);
        q.put_meta(META_STAMP_INVITES, &waiting)?;
    }
    Ok(())
}

/// Solves the stamp of `root` from nonce 0, at once: only at the test
/// parameters (`crate::stamp::is_light`), where it takes a few
/// evaluations. `None` at the network's: the app computes it.
pub(super) fn solve_if_light(root: &RootPublic) -> Option<u64> {
    if !crate::stamp::is_light() {
        return None;
    }
    crate::stamp::search(root, 0, None).found
}

impl Core {
    /// Where my identity's stamp stands.
    pub fn stamp_state(&self) -> Result<StampState> {
        if my_stamp(&self.store)?.is_some() {
            return Ok(StampState::Ready);
        }
        Ok(StampState::Pending {
            root: self.devices.root,
            evaluated: self
                .store
                .get_meta::<u64>(META_STAMP_EVALUATED)?
                .unwrap_or(0),
            expected: crate::stamp::expected_evaluations(),
        })
    }

    /// Counts `evaluated` more evaluations of the search of my stamp.
    pub fn record_stamp_progress(&mut self, evaluated: u64) -> Result<()> {
        let done = self
            .store
            .get_meta::<u64>(META_STAMP_EVALUATED)?
            .unwrap_or(0);
        self.store
            .put_meta(META_STAMP_EVALUATED, &done.saturating_add(evaluated))
    }

    /// Takes `nonce` as my identity's stamp: `InvalidStamp` if it is not
    /// the stamp of my root key, nothing written. Then my card, carrying
    /// it, goes to my other devices (`SyncDevices`), and every contact
    /// `invite` remembered is invited (`invite`: one removed, blocked or
    /// invited too recently since is skipped). Returns those packets. A
    /// stamp already there: nothing done, no packet.
    pub fn record_stamp(
        &mut self,
        nonce: u64,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        if my_stamp(&self.store)?.is_some() {
            return Ok(Vec::new());
        }
        if !crate::stamp::check(&self.devices.root, nonce) {
            return Err(CoreError::InvalidStamp);
        }
        let mut card = self.current_card()?;
        card.stamp = Some(nonce);
        let device = &self.device;
        let mut out = self.store.transaction(|tx| {
            tx.put_meta(META_STAMP, &nonce)?;
            tx.delete_meta(META_STAMP_EVALUATED)?;
            let body = Body::SyncDevices {
                card: Box::new(card),
            };
            if !crate::envelope::fits_normal(&body) {
                return Ok(Vec::new());
            }
            sync::seal_rowless(tx, device, &Target::OwnDevices, &body, now, rng)
        })?;
        let waiting = self
            .store
            .get_meta::<Vec<Fingerprint>>(META_STAMP_INVITES)?
            .unwrap_or_default();
        for (i, fp) in waiting.iter().enumerate() {
            match self.invite(fp, now, rng) {
                Ok(packets) => out.extend(packets),
                Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => {
                    // The ones left are invited by the next call.
                    self.store
                        .put_meta(META_STAMP_INVITES, &waiting[i..].to_vec())?;
                    return Err(e);
                }
                Err(_) => {}
            }
        }
        self.store.delete_meta(META_STAMP_INVITES)?;
        Ok(out)
    }

    /// Searches my stamp until `deadline` (`None`: until found) from a
    /// random nonce, then records the progress, or the stamp and its
    /// packets (`record_stamp`). Holds the core all along: for the CLI and
    /// tests; the app searches outside its lock. Ready already: no packet.
    pub fn compute_stamp(
        &mut self,
        deadline: Option<std::time::Instant>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        let StampState::Pending { root, .. } = self.stamp_state()? else {
            return Ok(Vec::new());
        };
        let searched = crate::stamp::search(&root, rng.next_u64(), deadline);
        self.record_stamp_progress(searched.evaluated)?;
        match searched.found {
            Some(nonce) => self.record_stamp(nonce, now, rng),
            None => Ok(Vec::new()),
        }
    }

    /// Forgets my stamp: a test of what happens before it exists.
    #[cfg(test)]
    pub(crate) fn forget_stamp(&mut self) -> Result<()> {
        self.store.delete_meta(META_STAMP).map(drop)
    }
}
