//! Media settings of the account (spec §6.4, §6.5): which providers the user
//! turned on, after accepting their warning, whether media load without a
//! tap, and whether clips play with their sound.
//!
//! A register, last writer wins: stored as `(settings, at, author)` under
//! [`META_MEDIA_SETTINGS`]. Each local change dates it `at` (strictly after
//! the stored date) and sends it whole to my other devices
//! (`SyncMediaSettings`); a received register replaces mine only if
//! `(at, author)` is greater, the larger device identifier breaking a tie.
//! A provider this client does not know is kept as received and sent on,
//! never allowed.
//!
//! Also the daily usage counters (spec §6.6): searches, previews, media
//! shown and media sent, per provider and per day of the device's local
//! calendar, for the last [`USAGE_DAYS`] days. Device-local, never
//! synchronized, and never holding a query or a media identifier.

use rand_core::CryptoRng;

use super::send::SealTime;
use super::{Core, MAX_FUTURE_SECS, META_MEDIA_SETTINGS, META_MEDIA_USAGE, OwnDevices, log, sync};
use crate::content::ExtContent;
use crate::identity::{DeviceId, DeviceKeys};
use crate::media::{MIN_MEDIA_WARNING_VERSION, MediaConsent, MediaProviderId, MediaSettings};
use crate::store::{MessageId, Queries};
use crate::transparency::{SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

/// Days of usage counters kept.
const USAGE_DAYS: usize = 30;

/// What a usage counter counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaUse {
    /// A search sent to the provider.
    Search,
    /// A media fetched and shown.
    Shown,
    /// A media sent in a conversation.
    Sent,
    /// A picker preview fetched from the provider. Added last.
    Preview,
}

/// The day number of `now` (Unix seconds) on a calendar `utc_offset_secs`
/// ahead of UTC: `(now + offset) / 86_400`, rounded down, so that the
/// counters of a day are those of the user's own date (19:00 at UTC-8 is
/// still that day, although 03:00 the next day in UTC). Before 1970: 0.
#[must_use]
pub fn local_day(now: u64, utc_offset_secs: i32) -> u32 {
    let local = i128::from(now) + i128::from(utc_offset_secs);
    u32::try_from(local.div_euclid(86_400).max(0)).unwrap_or(u32::MAX)
}

/// The counters of one provider on one day (`day` is [`local_day`]: the
/// device's local date when the use happened, as a number of days since
/// 1970-01-01).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MediaUsageDay {
    pub day: u32,
    /// Raw provider number.
    pub provider: u8,
    pub searches: u32,
    pub shown: u32,
    pub sent: u32,
    /// Picker previews fetched.
    pub previews: u32,
}

/// The stored rows, newest day first, then by provider.
fn usage_rows(q: &impl Queries) -> Result<Vec<MediaUsageDay>> {
    Ok(q.get_meta::<Vec<MediaUsageDay>>(META_MEDIA_USAGE)?
        .unwrap_or_default())
}

/// Counts one use of `provider` on the local day of `now` ([`local_day`]
/// with `utc_offset_secs`, the device's offset at that moment): rows kept
/// newest day first then by provider, the days beyond the newest
/// [`USAGE_DAYS`] dropped, counters saturating. Read-modify-write: the
/// caller holds the transaction.
pub(super) fn record_use(
    q: &impl Queries,
    provider: u8,
    kind: MediaUse,
    now: u64,
    utc_offset_secs: i32,
) -> Result<()> {
    let mut rows = usage_rows(q)?;
    let day = local_day(now, utc_offset_secs);
    // Newest day first, then provider ascending.
    let key = |r: &MediaUsageDay| (std::cmp::Reverse(r.day), r.provider);
    let at = match rows.binary_search_by_key(&(std::cmp::Reverse(day), provider), key) {
        Ok(i) => i,
        Err(i) => {
            rows.insert(
                i,
                MediaUsageDay {
                    day,
                    provider,
                    ..Default::default()
                },
            );
            i
        }
    };
    let row = &mut rows[at];
    let counter = match kind {
        MediaUse::Search => &mut row.searches,
        MediaUse::Shown => &mut row.shown,
        MediaUse::Sent => &mut row.sent,
        MediaUse::Preview => &mut row.previews,
    };
    *counter = counter.saturating_add(1);
    // Keep the newest USAGE_DAYS distinct days.
    let mut days = 0;
    let mut last = None;
    let keep = rows
        .iter()
        .position(|r| {
            if last != Some(r.day) {
                last = Some(r.day);
                days += 1;
            }
            days > USAGE_DAYS
        })
        .unwrap_or(rows.len());
    rows.truncate(keep);
    q.put_meta(META_MEDIA_USAGE, &rows)
}

/// The stored register: settings, date of the change, device that made it.
type Register = (MediaSettings, u64, DeviceId);

/// The register; never written: the defaults, dated 0.
fn read(q: &impl Queries) -> Result<Register> {
    Ok(q.get_meta::<Register>(META_MEDIA_SETTINGS)?
        .unwrap_or_else(|| (MediaSettings::default(), 0, DeviceId([0; 16]))))
}

/// Whether a consent lets this build contact its provider: the provider is
/// known and the accepted warning is current.
fn effective(provider: u8, consent: &MediaConsent) -> bool {
    MediaProviderId::from_u8(provider).is_some()
        && consent.warning_version >= MIN_MEDIA_WARNING_VERSION
}

/// Logs a `MediaConsent` for each provider turned on or off between `old` and
/// `new` (a renewed consent counts as turned on). Only what is effective is
/// logged: a stale or unknown-provider consent never claims that the
/// provider receives data.
fn log_changes(
    q: &impl Queries,
    old: &MediaSettings,
    new: &MediaSettings,
    remote: bool,
    by: DeviceId,
    now: u64,
) -> Result<()> {
    let by = Some((by, device_name(q, by)?));
    let providers = old.enabled.keys().chain(new.enabled.keys());
    let mut seen = std::collections::BTreeSet::new();
    for provider in providers {
        if !seen.insert(*provider) {
            continue;
        }
        let before = old.enabled.get(provider);
        let after = new.enabled.get(provider);
        if before == after {
            continue;
        }
        let was = before.is_some_and(|c| effective(*provider, c));
        let is = after.is_some_and(|c| effective(*provider, c));
        if !was && !is {
            continue;
        }
        let event = TransparencyEvent::GifConsent {
            provider: *provider,
            enabled: is,
            remote,
            by: by.clone(),
        };
        log(q, now, None, &event)?;
    }
    Ok(())
}

/// Name of my device `device` in my current list; empty if it has none or
/// is not listed.
fn device_name(q: &impl Queries, device: DeviceId) -> Result<String> {
    Ok(OwnDevices::read(q)?
        .and_then(|own| {
            own.list
                .certs
                .into_iter()
                .find(|c| c.device.id() == device)
                .map(|c| c.name)
        })
        .unwrap_or_default())
}

/// Queues the stored register for my other devices (`SyncMediaSettings`),
/// under a fresh message identifier. Never written (date 0): nothing to
/// send. Too large for a packet: `SyncSkipped` (see `seal_to_own`).
pub(super) fn send_settings(
    q: &impl Queries,
    device: &DeviceKeys,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let (settings, at, _) = read(q)?;
    if at == 0 {
        return Ok(());
    }
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    let body = ExtContent::SyncMediaSettings { settings, at }.to_body();
    sync::seal_to_own(
        q,
        device,
        &body,
        SyncKind::GifSettings,
        MessageId(id),
        SealTime::at(now),
        rng,
    )
    .map(drop)
}

/// Applies a register received from `sender`, one of my listed devices
/// (checked by the caller): kept only if `(at, sender)` is greater than the
/// stored `(at, author)`. Returns whether it was applied.
pub(super) fn apply_settings(
    q: &impl Queries,
    sender: DeviceId,
    settings: MediaSettings,
    at: u64,
    now: u64,
) -> Result<bool> {
    let (old, stored_at, author) = read(q)?;
    // A date far ahead of my clock would win over every later change.
    if at > now.saturating_add(MAX_FUTURE_SECS) {
        return Ok(false);
    }
    if (at, sender) <= (stored_at, author) {
        return Ok(false);
    }
    log_changes(q, &old, &settings, true, sender, now)?;
    q.put_meta(META_MEDIA_SETTINGS, &(settings, at, sender))?;
    Ok(true)
}

/// A provider number accepted by the local operations: known to this
/// client (provider 0 never is).
fn known(provider: u8) -> Result<MediaProviderId> {
    MediaProviderId::from_u8(provider).ok_or(CoreError::Malformed("media provider"))
}

impl Core {
    /// The media settings of the account (as last written here or received
    /// from another of my devices). Never written: nothing enabled, no
    /// automatic loading, clips muted.
    pub fn media_settings(&self) -> Result<MediaSettings> {
        Ok(read(&self.store)?.0)
    }

    /// Counts one use of `provider` on the local day of `now`, the device
    /// being `utc_offset_secs` ahead of UTC then (device-local).
    pub fn record_media_use(
        &mut self,
        provider: u8,
        kind: MediaUse,
        now: u64,
        utc_offset_secs: i32,
    ) -> Result<()> {
        self.store
            .transaction(|tx| record_use(tx, provider, kind, now, utc_offset_secs))
    }

    /// The counters of the last `days` local days with a use (30 at most),
    /// newest day first, one entry per day and provider, by provider within
    /// a day. Days without a use have no row.
    pub fn media_usage(&self, days: u8) -> Result<Vec<MediaUsageDay>> {
        let rows = usage_rows(&self.store)?;
        let mut seen = 0usize;
        let mut last = None;
        let keep = rows
            .iter()
            .position(|r| {
                if last != Some(r.day) {
                    last = Some(r.day);
                    seen += 1;
                }
                seen > usize::from(days)
            })
            .unwrap_or(rows.len());
        let mut rows = rows;
        rows.truncate(keep);
        Ok(rows)
    }

    /// Whether this client may contact `provider`: enabled with an
    /// effective consent (known provider, accepted warning at least
    /// `MIN_MEDIA_WARNING_VERSION`), the rule the log follows too.
    pub fn media_allowed(&self, provider: u8) -> Result<bool> {
        Ok(self
            .media_settings()?
            .enabled
            .get(&provider)
            .is_some_and(|c| effective(provider, c)))
    }

    /// Turns `provider` on, once the user accepted version
    /// `warning_version` of its warning: the consent records this device
    /// and `now`. Synchronized with my other devices, logged. A provider
    /// this client does not know (0 included): `Malformed`.
    pub fn enable_media_provider(
        &mut self,
        provider: u8,
        warning_version: u16,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        let provider = known(provider)?.as_u8();
        let consent = MediaConsent {
            warning_version,
            device: self.device.public().id(),
            at: now,
        };
        self.change_media_settings(now, rng, |s| {
            s.enabled.insert(provider, consent);
        })
    }

    /// Turns `provider` off, at once. Synchronized with my other devices
    /// even if it was not on here (a later change than one still on its
    /// way), logged if it was. Provider 0: `Malformed`.
    pub fn disable_media_provider(
        &mut self,
        provider: u8,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        if provider == 0 {
            return Err(CoreError::Malformed("media provider"));
        }
        self.change_media_settings(now, rng, |s| {
            s.enabled.remove(&provider);
        })
    }

    /// Loads media without a tap (`on`) or not. Kept while providers are
    /// off. Synchronized with my other devices.
    pub fn set_media_auto_load(
        &mut self,
        on: bool,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.change_media_settings(now, rng, |s| s.auto_load = on)
    }

    /// Plays clips with their sound (`on`) or muted. Same register as
    /// `auto_load`: last writer wins, kept while providers are off,
    /// synchronized with my other devices.
    pub fn set_media_clip_sound(
        &mut self,
        on: bool,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        self.change_media_settings(now, rng, |s| s.clip_sound = on)
    }

    /// A local change: applied to the stored settings (an unknown provider
    /// stays), dated strictly after the stored register so that it wins
    /// over everything this device already knows, authored by this device,
    /// logged, and sent to my other devices, in one transaction. Always
    /// dated and sent, even when nothing changes here.
    fn change_media_settings(
        &mut self,
        now: u64,
        rng: &mut impl CryptoRng,
        change: impl FnOnce(&mut MediaSettings),
    ) -> Result<()> {
        self.ensure_active()?;
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let (old, stored_at, _) = read(tx)?;
            let mut settings = old.clone();
            change(&mut settings);
            let at = if stored_at >= now {
                stored_at.saturating_add(1)
            } else {
                now
            };
            log_changes(tx, &old, &settings, false, device.public().id(), now)?;
            tx.put_meta(META_MEDIA_SETTINGS, &(settings, at, device.public().id()))?;
            send_settings(tx, device, now, rng)
        })
    }
}
