//! The introduction secret (anti-abuse spec F3 §7.2): a card that can be
//! renewed.
//!
//! My identity's secret is drawn with it (`Core::init`), kept under
//! `META_INTRO` and carried by my card, outside the root signature. A
//! linked device takes it from the card its link brings. `renew_card`, on
//! any of my devices, draws a new one: my other devices get it with my card
//! (`SyncDevices`, the same list), my contacts that are not blocked with a
//! `CardUpdate`. From then on my devices watch only the new introduction
//! mailboxes: a request sent to the old ones is lost, and a card handed out
//! before (a printed code, a published link) no longer reaches me.
//!
//! Of two secrets, the newer is the one with the greater `(at, secret)`
//! (`Intro::newer_than`): every path that brings a card, mine or a
//! contact's, keeps the newer one, so that a card update sent again late,
//! or a contact's card synchronized by one of my devices behind on it,
//! never brings an old secret back.

use rand_core::CryptoRng;

use super::send::Target;
use super::{Core, META_INTRO, load_card, sync};
use crate::contact::{ContactCard, Intro};
use crate::envelope::Body;
use crate::identity::Fingerprint;
use crate::packet::Packet;
use crate::store::Queries;
use crate::{CoreError, Result};

/// My identity's introduction secret. Absent only while awaiting a link:
/// `LinkPending`.
pub(super) fn my_intro(q: &impl Queries) -> Result<Intro> {
    q.get_meta::<Intro>(META_INTRO)?
        .ok_or(CoreError::LinkPending)
}

/// Takes `intro`, from a card of mine one of my devices sent, if it is
/// newer than mine (or I have none yet). Returns whether it was taken.
pub(super) fn adopt_own(q: &impl Queries, intro: &Intro) -> Result<bool> {
    let newer = match q.get_meta::<Intro>(META_INTRO)? {
        Some(mine) => intro.newer_than(&mine),
        None => true,
    };
    if newer {
        q.put_meta(META_INTRO, intro)?;
    }
    Ok(newer)
}

/// `card` as stored for its contact: with the stored card's secret when
/// that one is newer, and its stamp when `card` has none (`old`: the card
/// stored now, if any). A stamp is bound to the root key alone, which a
/// contact's cards share.
pub(super) fn keep_newest(old: Option<&ContactCard>, card: &ContactCard) -> ContactCard {
    let mut card = card.clone();
    if let Some(old) = old {
        if old.intro.newer_than(&card.intro) {
            card.intro = old.intro;
        }
        if card.stamp.is_none() {
            card.stamp = old.stamp;
        }
    }
    card
}

/// Takes the secret of `card`, a card of contact `fp` that verified and
/// was not stored (its list is not newer), into the stored one when it is
/// newer. Returns whether it was written.
pub(super) fn adopt_contact(
    q: &impl Queries,
    fp: Fingerprint,
    card: &ContactCard,
    now: u64,
) -> Result<bool> {
    let Some(row) = q.get_contact(fp)? else {
        return Ok(false);
    };
    let mut stored = load_card(&row.card)?;
    if !card.intro.newer_than(&stored.intro) {
        return Ok(false);
    }
    stored.intro = card.intro;
    q.upsert_contact(fp, &stored.encode(), &row.alias, row.verified, now)?;
    Ok(true)
}

impl Core {
    /// My identity's introduction secret: the one my card carries and my
    /// introduction mailboxes derive from.
    pub fn intro(&self) -> Result<Intro> {
        my_intro(&self.store)
    }

    /// Renews my card (spec F3 §7.2): draws a new introduction secret,
    /// then queues my card carrying it for my other devices (`SyncDevices`)
    /// and for every contact that is not blocked (`CardUpdate`); these
    /// packets are returned. From then on, a card given out before no
    /// longer reaches me: a contact request sent with it is lost. Allowed
    /// on any of my devices, the root not needed.
    ///
    /// The copy for my other devices is sealed under the previous secret:
    /// a device of mine with no answered session gets it as a first packet,
    /// in the introduction mailbox it still watches. Two of my devices that
    /// never exchanged a packet and renew at the same time each miss the
    /// other's; with a session between them, they converge on the newer.
    pub fn renew_card(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        let next = my_intro(&self.store)?.renewed(rng, now);
        // The secret is not signed: my current card, carrying the new one.
        let mut card = self.current_card()?;
        card.intro = next;
        let device = &self.device;
        self.store.transaction(|tx| {
            let mut out = Vec::new();
            let body = Body::SyncDevices {
                card: Box::new(card.clone()),
            };
            if crate::envelope::fits_normal(&body) {
                out.extend(sync::seal_rowless(
                    tx,
                    device,
                    &Target::OwnDevices,
                    &body,
                    now,
                    rng,
                )?);
            }
            tx.put_meta(META_INTRO, &next)?;
            out.extend(sync::send_card_update(tx, device, &card, now, rng)?);
            Ok(out)
        })
    }
}
