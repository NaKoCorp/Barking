//! What the client keeps about the signed relay lists: the last valid list
//! of each signer, when it last asked for one, and the switch of the web
//! channel. Encoded with postcard in the core's encrypted database under its
//! own key, apart from `NetState`, whose format is frozen.

use std::collections::BTreeMap;

use barking_core::Core;
use barking_proto::relay_list::{self, ListRefusal, RelayList, SignerId};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

use crate::state::StateError;
use crate::view::hour;

/// Key of the store in the core's database.
pub const LISTS_KEY: &str = "relay-lists";
/// Wait before asking the relays for a newer list again.
const RELAYS_EVERY_SECS: u64 = 86_400;
/// Wait before contacting the site again, after a valid list.
const WEB_EVERY_SECS: u64 = 6 * 3600;
/// The same, after a failure.
const WEB_RETRY_SECS: u64 = 15 * 60;
/// Days of web contacts kept.
const WEB_DAYS_KEPT: u32 = 90;
/// Version of the encoding, its first byte. A change to the layout, that of
/// `RelayList` included, must bump it (`format_1_bytes_are_frozen`).
const FORMAT: u8 = 1;

/// The signed lists a client holds, and the dates of its requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListStore {
    lists: BTreeMap<SignerId, RelayList>,
    /// Last accepted `seq` of each signer, apart from its list: it outlives
    /// it.
    last_seq: BTreeMap<SignerId, u64>,
    /// Last fetch from the web, to the second: the shortest delay is 15 min.
    fetched_at: Option<u64>,
    /// Whether that fetch gave a valid list.
    last_fetch_ok: bool,
    /// Last time a relay answered about the lists, to the hour.
    asked_at: Option<u64>,
    last_rescue_at: Option<u64>,
    web_enabled: bool,
    /// (day since 1970, contacts with a site), oldest first.
    web_days: Vec<(u32, u32)>,
}

impl Default for ListStore {
    fn default() -> ListStore {
        ListStore {
            lists: BTreeMap::new(),
            last_seq: BTreeMap::new(),
            fetched_at: None,
            last_fetch_ok: false,
            asked_at: None,
            last_rescue_at: None,
            web_enabled: true,
            web_days: Vec::new(),
        }
    }
}

impl ListStore {
    /// Reads the store. An absent or unreadable one gives a default store.
    /// Only a database error fails: starting empty would then overwrite a
    /// good store.
    pub fn load(core: &Core) -> Result<ListStore, StateError> {
        let Some(bytes) = core.transport_state(LISTS_KEY)? else {
            return Ok(ListStore::default());
        };
        Ok(ListStore::decode(&bytes).unwrap_or_else(|| {
            tracing::warn!("unreadable relay list store: starting from an empty one");
            ListStore::default()
        }))
    }

    /// Writes the store to the core's encrypted database.
    pub fn save(&self, core: &mut Core) -> Result<(), StateError> {
        Ok(core.set_transport_state(LISTS_KEY, &self.encode()?)?)
    }

    fn encode(&self) -> Result<Vec<u8>, StateError> {
        postcard::to_allocvec(&(FORMAT, self)).map_err(|_| StateError::Encode)
    }

    /// `None` if unreadable or of another format.
    fn decode(bytes: &[u8]) -> Option<ListStore> {
        // Postcard writes a `u8` as is.
        if *bytes.first()? != FORMAT {
            return None;
        }
        let (_, store): (u8, ListStore) = postcard::from_bytes(bytes).ok()?;
        Some(store)
    }

    /// Verifies `bytes` and keeps them if newer than the last list accepted
    /// of the same signer: `Ok(true)` when kept, `Ok(false)` for the same
    /// `seq` again. A refusal changes nothing: a wrong clock never loses a
    /// good list.
    pub fn accept(
        &mut self,
        bytes: &[u8],
        keys: &[VerifyingKey],
        now: u64,
        allow_private: bool,
    ) -> Result<bool, ListRefusal> {
        // The last `seq` depends on the signer, known once verified.
        let list = relay_list::verify(bytes, keys, None, now, allow_private)?;
        match self.last_seq.get(&list.signer) {
            Some(last) if list.seq < *last => return Err(ListRefusal::Older),
            Some(last) if list.seq == *last => return Ok(false),
            _ => {}
        }
        self.last_seq.insert(list.signer, list.seq);
        self.lists.insert(list.signer, list);
        Ok(true)
    }

    /// The lists not expired at `now`, one per signer at most. The others
    /// stay in the store: the clock may be what is wrong. A list was checked
    /// against the keys given to `accept`; a signer dropped by a later
    /// version of the app is for the caller to leave out (`RelayList::signer`).
    pub fn valid(&self, now: u64) -> Vec<RelayList> {
        let lists = self.lists.values();
        lists.filter(|l| now < l.expires_at).cloned().collect()
    }

    /// The last `seq` accepted of `signer`, 0 when none was: a relay with
    /// nothing above it has nothing to send.
    pub fn last_seq(&self, signer: &SignerId) -> u64 {
        self.last_seq.get(signer).copied().unwrap_or(0)
    }

    /// Whether to ask the relays for a newer list.
    pub fn relays_due(&self, now: u64) -> bool {
        due(self.asked_at, now, RELAYS_EVERY_SECS)
    }

    /// At least one relay answered about the lists, whether or not it had
    /// one to give.
    pub fn note_relays_asked(&mut self, now: u64) {
        self.asked_at = Some(hour(now));
        self.prune_web_days(now);
    }

    /// Whether a rescue may contact the site; never when it is turned off.
    pub fn web_due(&self, now: u64) -> bool {
        let every = if self.last_fetch_ok {
            WEB_EVERY_SECS
        } else {
            WEB_RETRY_SECS
        };
        self.web_enabled && due(self.fetched_at, now, every)
    }

    /// A fetch from the web ended. `ok`: it gave a valid list. `contacted`:
    /// a connection to a site was opened (`list_fetch::contacted`), which
    /// Transparency counts.
    pub fn note_web(&mut self, now: u64, ok: bool, contacted: bool) {
        self.fetched_at = Some(now);
        self.last_fetch_ok = ok;
        if contacted {
            let day = day(now);
            match self.web_days.binary_search_by_key(&day, |(d, _)| *d) {
                Ok(i) => self.web_days[i].1 = self.web_days[i].1.saturating_add(1),
                Err(i) => self.web_days.insert(i, (day, 1)),
            }
        }
        self.prune_web_days(now);
    }

    fn prune_web_days(&mut self, now: u64) {
        let today = day(now);
        self.web_days
            .retain(|(d, _)| today.saturating_sub(*d) < WEB_DAYS_KEPT);
    }

    /// Whether the user lets a rescue contact the site. The relay channel
    /// does not depend on it.
    pub fn web_enabled(&self) -> bool {
        self.web_enabled
    }

    pub fn set_web_enabled(&mut self, on: bool) {
        self.web_enabled = on;
    }

    /// Contacts with a site, by day since 1970, over the last 90 days.
    pub fn web_days(&self) -> &[(u32, u32)] {
        &self.web_days
    }

    /// Date of the last rescue entry.
    pub fn last_rescue_at(&self) -> Option<u64> {
        self.last_rescue_at
    }

    pub fn set_last_rescue_at(&mut self, now: u64) {
        self.last_rescue_at = Some(now);
    }
}

/// Whether a relay that served a list refused for this reason is at fault:
/// it checks a list before it serves it, so an honest one never sends these.
pub(crate) fn blames_relay(refusal: ListRefusal) -> bool {
    match refusal {
        ListRefusal::TooLarge
        | ListRefusal::Malformed
        | ListRefusal::UnknownSigner
        | ListRefusal::BadSignature
        | ListRefusal::BadEntry => true,
        // Only behind.
        ListRefusal::Older => false,
        // Refused for its dates alone: this device's clock may be what is
        // wrong, and it would then blame every relay.
        ListRefusal::FutureDated | ListRefusal::Expired => false,
        // The signature is good: a list made for later versions, served by
        // a relay newer than this app.
        ListRefusal::Schema => false,
    }
}

/// Whether `every` seconds passed since `last`. A date from the future (the
/// clock was set back) is no reason to wait: the request it allows notes the
/// right date.
pub(crate) fn due(last: Option<u64>, now: u64, every: u64) -> bool {
    last.is_none_or(|t| t > now || now - t >= every)
}

fn day(now: u64) -> u32 {
    u32::try_from(now / 86_400).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests;
