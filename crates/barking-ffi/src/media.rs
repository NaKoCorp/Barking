//! Media (GIFs, stickers, clips, memes; spec media §6.4): the providers,
//! the consent and its settings, search, trending, the media of a received
//! message, sending one, and the usage counters of the Transparency screen.
//!
//! The requests run without the core: consent is read right before each
//! request and a use is counted after it (`DeviceGate`), each by opening
//! the core for that moment only. A request lasts up to the transport's
//! timeout; the database stays free for every other call meanwhile.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use barking_core::MyDevice;
use barking_core::core::{MediaUsageDay, MediaUse};
use barking_core::identity::DeviceId;
use barking_core::media::{MediaKind, MediaProviderId, MediaRef, MediaSettings, MediaSource};
use barking_net::media::{
    self as net, HttpsTransport, MediaError, MediaFormat, MediaGate, MediaKeys, MediaPage,
    MediaProvider, MediaSlot, MediaTransport, active_provider,
};

use crate::device::{Device, now};
use crate::{BarkingError, guard};

/// Longest wait for the database to count a use: a sync holds it for its
/// whole run, and the result of a media call is not kept waiting for it.
const COUNT_WAIT: Duration = Duration::from_millis(200);

/// A kind of media the app can search, pick and send.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MediaKindInfo {
    Gif,
    Sticker,
    Clip,
    Meme,
}

impl MediaKindInfo {
    const ALL: [Self; 4] = [Self::Gif, Self::Sticker, Self::Clip, Self::Meme];

    /// The provider serving this kind. Every kind the app picks has one
    /// (`every_picker_kind_has_a_provider`); Klipy stands in should the
    /// table ever lose one.
    fn provider(self) -> MediaProviderId {
        active_provider(self.into()).unwrap_or(MediaProviderId::Klipy)
    }
}

impl From<MediaKindInfo> for MediaKind {
    fn from(k: MediaKindInfo) -> Self {
        match k {
            MediaKindInfo::Gif => MediaKind::Gif,
            MediaKindInfo::Sticker => MediaKind::Sticker,
            MediaKindInfo::Clip => MediaKind::Clip,
            MediaKindInfo::Meme => MediaKind::Meme,
        }
    }
}

/// A kind the app can pick; an attachment kind is not one.
impl TryFrom<MediaKind> for MediaKindInfo {
    type Error = MediaKind;

    fn try_from(k: MediaKind) -> Result<Self, MediaKind> {
        match k {
            MediaKind::Gif => Ok(MediaKindInfo::Gif),
            MediaKind::Sticker => Ok(MediaKindInfo::Sticker),
            MediaKind::Clip => Ok(MediaKindInfo::Clip),
            MediaKind::Meme => Ok(MediaKindInfo::Meme),
            MediaKind::Photo | MediaKind::Video | MediaKind::Voice | MediaKind::File => Err(k),
        }
    }
}

/// How the bytes of a media or a preview are to be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MediaFormatInfo {
    Mp4,
    Webp,
    Gif,
    Png,
}

impl From<MediaFormat> for MediaFormatInfo {
    fn from(f: MediaFormat) -> Self {
        match f {
            MediaFormat::Mp4 => MediaFormatInfo::Mp4,
            MediaFormat::Webp => MediaFormatInfo::Webp,
            MediaFormat::Gif => MediaFormatInfo::Gif,
            MediaFormat::Png => MediaFormatInfo::Png,
        }
    }
}

/// A media as a message carries it. Raw numbers, so a kind or a provider
/// this client does not know survives (the app shows it as unavailable).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MediaInfo {
    /// Kind number (1 GIF, 2 sticker, 3 clip, 4 meme).
    pub kind: u8,
    /// Provider number (1: Klipy).
    pub provider: u8,
    /// Identifier at the provider.
    pub id: String,
    /// Size of the rendition: the bubble reserves it before loading.
    pub width: u16,
    pub height: u16,
}

impl From<MediaInfo> for MediaRef {
    fn from(m: MediaInfo) -> Self {
        MediaRef {
            kind: m.kind,
            source: MediaSource::Provider {
                provider: m.provider,
                id: m.id,
            },
            width: m.width,
            height: m.height,
        }
    }
}

/// A received media whose source this client does not know: nothing can
/// load it, the bubble keeps its size and says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MediaUnavailableInfo {
    /// Kind number, as [`MediaInfo::kind`].
    pub kind: u8,
    pub width: u16,
    pub height: u16,
}

/// What a message row exposes of its media: a provider source as
/// [`MediaInfo`], any other source (an attachment in `Media` is refused on
/// receipt, so only an unknown one) as [`MediaUnavailableInfo`]; at most
/// one of the two.
pub(crate) fn message_media(
    media: Option<MediaRef>,
) -> (Option<MediaInfo>, Option<MediaUnavailableInfo>) {
    match media {
        None => (None, None),
        Some(MediaRef {
            kind,
            source: MediaSource::Provider { provider, id },
            width,
            height,
        }) => (
            Some(MediaInfo {
                kind,
                provider,
                id,
                width,
                height,
            }),
            None,
        ),
        Some(MediaRef {
            kind,
            source: MediaSource::Unknown { .. } | MediaSource::Attachment(_),
            width,
            height,
        }) => (
            None,
            Some(MediaUnavailableInfo {
                kind,
                width,
                height,
            }),
        ),
    }
}

/// One search or trending result.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MediaResultInfo {
    /// What `send_media` takes.
    pub media: MediaInfo,
    /// Shown in the picker (its preview and accessibility), never sent.
    pub title: String,
    /// The provider's tags, for the picker's preview; often empty. Never
    /// sent.
    pub tags: Vec<String>,
    /// How the media itself (`media_data`) is read.
    pub format: MediaFormatInfo,
    /// Small rendition for the picker grid (`media_preview`), valid for this
    /// display only: never stored.
    pub preview_url: String,
    pub preview_format: MediaFormatInfo,
}

/// One cell of a page: a result, or an entry the client cannot use whose
/// size keeps the grid in place.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MediaSlotInfo {
    Item(MediaResultInfo),
    Unavailable { width: u16, height: u16 },
}

/// One page of results, in the provider's order.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MediaPageInfo {
    pub slots: Vec<MediaSlotInfo>,
    /// Next page, if the provider has one.
    pub next: Option<u32>,
}

impl From<MediaPage> for MediaPageInfo {
    fn from(p: MediaPage) -> Self {
        MediaPageInfo {
            slots: p
                .slots
                .into_iter()
                .map(|slot| match slot {
                    MediaSlot::Item(r) => MediaSlotInfo::Item(MediaResultInfo {
                        media: MediaInfo {
                            kind: r.kind.as_u8(),
                            provider: r.provider,
                            id: r.id,
                            width: r.width,
                            height: r.height,
                        },
                        title: r.title,
                        tags: r.tags,
                        format: r.format.into(),
                        preview_url: r.preview_url.into(),
                        preview_format: r.preview_format.into(),
                    }),
                    MediaSlot::Unavailable { width, height } => {
                        MediaSlotInfo::Unavailable { width, height }
                    }
                })
                .collect(),
            next: p.next,
        }
    }
}

/// A received media, for the bubble that shows it. Never stored.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MediaDataInfo {
    pub bytes: Vec<u8>,
    /// How `bytes` are read.
    pub format: MediaFormatInfo,
    /// Attribution, when the provider gives one.
    pub author: Option<String>,
    /// Accessibility label after loading ("GIF: {title}"), and the title
    /// of the message sheet's media section. Never stored.
    pub title: String,
    /// The provider's tags, for the message sheet; often empty. Never
    /// stored.
    pub tags: Vec<String>,
}

/// A provider the app uses, for the warning sheet and Settings.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MediaProviderInfo {
    pub id: u8,
    pub name: String,
    /// Version of the warning shown now: what `enable_media_provider` takes
    /// once the user accepted it.
    pub warning_version: u16,
    pub privacy_url: String,
    /// The kinds the app gets from this provider, in the app's order: its
    /// consent covers them all.
    pub kinds: Vec<MediaKindInfo>,
}

fn provider_info(p: &dyn MediaProvider) -> MediaProviderInfo {
    MediaProviderInfo {
        id: p.id().as_u8(),
        name: p.name().to_owned(),
        warning_version: p.warning_version(),
        privacy_url: p.privacy_url().to_owned(),
        kinds: MediaKindInfo::ALL
            .into_iter()
            .filter(|k| k.provider() == p.id())
            .collect(),
    }
}

/// The media settings, for the provider of GIFs (`media_settings`).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MediaSettingsInfo {
    /// Turned on, with a warning version still accepted.
    pub enabled: bool,
    /// Play media automatically (kept while media are off).
    pub auto_load: bool,
    /// While enabled and turned on from another of my devices still listed
    /// with a name: that name. `None` otherwise (turned on here, or see
    /// `enabled_from_unlisted_device`). Never empty.
    pub enabled_from_other_device: Option<String>,
    /// While enabled, when it was turned on (Unix seconds).
    pub enabled_at: Option<u64>,
    /// A consent for the provider is stored, but for a warning older than
    /// `MIN_MEDIA_WARNING_VERSION`: media are off (`enabled` is false) and
    /// the warning shows again marked "Updated".
    pub consent_outdated: bool,
    /// While enabled: turned on from another device of mine that is no
    /// longer listed (or has no name). The app says "another device" in its
    /// own language.
    pub enabled_from_unlisted_device: bool,
    /// Play clips with their sound when they start on their own; only acts
    /// with `auto_load`, kept otherwise.
    pub clip_sound: bool,
}

/// Counters of one day for one provider. `day` is the device's local date
/// when the uses happened, as days since 1970-01-01:
/// `(unix + utc_offset_secs) / 86 400`, the offset given with each call.
/// Read it as a calendar date (its UTC components), not as an instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MediaUsageDayInfo {
    pub day: u32,
    /// Provider number, raw: one that is no longer used keeps its rows.
    pub provider: u8,
    pub searches: u32,
    pub shown: u32,
    pub sent: u32,
    /// Picker previews fetched.
    pub previews: u32,
}

impl From<MediaUsageDay> for MediaUsageDayInfo {
    fn from(d: MediaUsageDay) -> Self {
        MediaUsageDayInfo {
            day: d.day,
            provider: d.provider,
            searches: d.searches,
            shown: d.shown,
            sent: d.sent,
            previews: d.previews,
        }
    }
}

/// Most media uses kept in memory while the database is busy; beyond it,
/// the oldest is dropped.
const UNCOUNTED_MAX: usize = 256;

/// Where consent was given, for "Turned on from {name}".
#[derive(Clone, Debug, PartialEq, Eq)]
enum ConsentOrigin {
    ThisDevice,
    /// A listed device of mine, with its name.
    Named(String),
    /// A device no longer listed, or listed without a name.
    Unlisted,
}

fn consent_origin(devices: &[MyDevice], from: DeviceId) -> ConsentOrigin {
    if devices.iter().any(|d| d.this_device && d.id == from) {
        return ConsentOrigin::ThisDevice;
    }
    devices
        .iter()
        .find(|d| d.id == from)
        .map(|d| d.name.clone())
        .filter(|n| !n.is_empty())
        .map_or(ConsentOrigin::Unlisted, ConsentOrigin::Named)
}

/// What `media_settings` gives for `provider`, `enabled` being the core's
/// `media_allowed`.
fn settings_info(
    settings: &MediaSettings,
    provider: u8,
    enabled: bool,
    devices: &[MyDevice],
) -> MediaSettingsInfo {
    let stored = settings.enabled.get(&provider);
    let consent_outdated =
        stored.is_some_and(|c| c.warning_version < barking_core::media::MIN_MEDIA_WARNING_VERSION);
    let consent = stored.filter(|_| enabled);
    let origin = consent.map(|c| consent_origin(devices, c.device));
    let enabled_from_unlisted_device = origin == Some(ConsentOrigin::Unlisted);
    let enabled_from_other_device = match origin {
        Some(ConsentOrigin::Named(name)) => Some(name),
        _ => None,
    };
    MediaSettingsInfo {
        enabled,
        auto_load: settings.auto_load,
        enabled_from_other_device,
        enabled_at: consent.map(|c| c.at),
        consent_outdated,
        enabled_from_unlisted_device,
        clip_sound: settings.clip_sound,
    }
}

/// A use waiting to be counted: which provider, what, when (Unix seconds), and the
/// device's UTC offset then (seconds), which picks its local day.
type Uncounted = (u8, MediaUse, u64, i32);

/// Adds a waiting use, dropping the oldest beyond [`UNCOUNTED_MAX`].
fn push_uncounted(buf: &mut Vec<Uncounted>, item: Uncounted) {
    if buf.len() >= UNCOUNTED_MAX {
        let extra = buf.len() + 1 - UNCOUNTED_MAX;
        buf.drain(..extra);
    }
    buf.push(item);
}

/// Consent and counters of a media call, from the core opened for each one.
struct DeviceGate<'a> {
    device: &'a Device,
    /// The device's UTC offset at the call, in seconds: a use counts on
    /// that local day.
    utc_offset_secs: i32,
    /// Why the core could not answer a consent check, if it could not: the
    /// call is refused (fail closed) and reports this error rather than
    /// `NotEnabled`.
    error: Mutex<Option<BarkingError>>,
}

impl<'a> DeviceGate<'a> {
    fn new(device: &'a Device, utc_offset_secs: i32) -> Self {
        Self {
            device,
            utc_offset_secs,
            error: Mutex::default(),
        }
    }

    /// The call's result for the app: a refusal caused by a core that could
    /// not answer becomes that core's error.
    fn finish<T>(self, r: Result<T, MediaError>) -> Result<T, BarkingError> {
        let error = self
            .error
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        match (r, error) {
            (Err(MediaError::NotEnabled), Some(e)) => Err(e),
            (r, _) => r.map_err(Into::into),
        }
    }
}

impl MediaGate for DeviceGate<'_> {
    /// A core that cannot answer (lock, storage) refuses; its error is kept
    /// for `finish`.
    fn allowed(&self, provider: u8) -> bool {
        match self
            .device
            .with_core_read(|core| Ok(core.media_allowed(provider)?))
        {
            Ok(allowed) => allowed,
            Err(e) => {
                *self.error.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
                false
            }
        }
    }

    /// Counts `use_` with the uses left waiting before (`flush_uncounted`).
    fn record(&self, provider: u8, use_: MediaUse) {
        self.device
            .flush_uncounted(Some((provider, use_, now(), self.utc_offset_secs)));
    }
}

impl Device {
    /// Counts the waiting uses, `new` added. If the database stays busy
    /// past `COUNT_WAIT`, they keep waiting, in memory and capped. A use
    /// the core refuses to count is dropped: it never holds up the others.
    fn flush_uncounted(&self, new: Option<Uncounted>) {
        let mut uncounted = self
            .media_uncounted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(item) = new {
            push_uncounted(&mut uncounted, item);
        }
        if uncounted.is_empty() {
            return;
        }
        let todo = std::mem::take(&mut *uncounted);
        let done = self.with_core_within(COUNT_WAIT, |core| {
            for (provider, u, at, offset) in &todo {
                // Best effort: counters never fail a call.
                let _ = core.record_media_use(*provider, *u, *at, *offset);
            }
            Ok(())
        });
        if done.is_err() {
            *uncounted = todo;
        }
    }

    fn media_keys(&self) -> MediaKeys {
        self.media_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The HTTPS client, built at the first media call (no connection made).
    fn media_transport(&self) -> Result<Arc<HttpsTransport>, BarkingError> {
        let mut slot = self
            .media_transport
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(t) = slot.as_ref() {
            return Ok(Arc::clone(t));
        }
        let t = Arc::new(HttpsTransport::new()?);
        *slot = Some(Arc::clone(&t));
        Ok(t)
    }

    pub(crate) fn search_with(
        &self,
        t: &impl MediaTransport,
        kind: MediaKind,
        query: &str,
        page: u32,
        utc_offset_secs: i32,
    ) -> Result<MediaPageInfo, BarkingError> {
        let keys = self.media_keys();
        let gate = DeviceGate::new(self, utc_offset_secs);
        let r = crate::net::block_on(net::search(&gate, &keys, t, kind, query, page))?;
        Ok(gate.finish(r)?.into())
    }

    fn trending_with(
        &self,
        t: &impl MediaTransport,
        kind: MediaKind,
        page: u32,
        utc_offset_secs: i32,
    ) -> Result<MediaPageInfo, BarkingError> {
        let keys = self.media_keys();
        let gate = DeviceGate::new(self, utc_offset_secs);
        let r = crate::net::block_on(net::trending(&gate, &keys, t, kind, page))?;
        Ok(gate.finish(r)?.into())
    }

    pub(crate) fn preview_with(
        &self,
        t: &impl MediaTransport,
        kind: MediaKind,
        url: &str,
        utc_offset_secs: i32,
    ) -> Result<Vec<u8>, BarkingError> {
        let gate = DeviceGate::new(self, utc_offset_secs);
        let r = crate::net::block_on(net::preview(&gate, t, kind, url))?;
        gate.finish(r)
    }

    /// `kind` is the raw number a message carries: one this client does
    /// not know is `Unsupported`, nothing sent.
    fn data_with(
        &self,
        t: &impl MediaTransport,
        kind: u8,
        provider: u8,
        id: &str,
        utc_offset_secs: i32,
    ) -> Result<MediaDataInfo, BarkingError> {
        let kind = MediaKind::from_u8(kind).ok_or(MediaError::Unsupported)?;
        let keys = self.media_keys();
        let gate = DeviceGate::new(self, utc_offset_secs);
        let r = crate::net::block_on(net::data(&gate, &keys, t, kind, provider, id))?;
        let media = gate.finish(r)?;
        Ok(MediaDataInfo {
            bytes: media.bytes,
            format: media.format.into(),
            author: media.author,
            title: media.title,
            tags: media.tags,
        })
    }
}

#[uniffi::export]
impl Device {
    /// The app's provider keys, given at each start. Kept in memory only,
    /// never stored or logged. `None` or empty: that provider's calls give
    /// `NotConfigured`.
    pub fn configure_media(&self, klipy_key: Option<String>) {
        *self
            .media_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = MediaKeys { klipy: klipy_key };
    }

    /// The providers the app uses now, each with the kinds it serves for
    /// the app, in the order of the kinds.
    pub fn media_providers(&self) -> Vec<MediaProviderInfo> {
        let mut out: Vec<MediaProviderInfo> = Vec::new();
        for kind in MediaKindInfo::ALL {
            let p = net::provider(kind.provider());
            if !out.iter().any(|o| o.id == p.id().as_u8()) {
                out.push(provider_info(p));
            }
        }
        out
    }

    /// The provider of `kind`: what its tab's warning sheet names and
    /// links.
    pub fn media_provider_for(&self, kind: MediaKindInfo) -> MediaProviderInfo {
        provider_info(net::provider(kind.provider()))
    }

    /// The settings, consent being the one of the provider of GIFs.
    pub fn media_settings(&self) -> Result<MediaSettingsInfo, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let provider = MediaKindInfo::Gif.provider().as_u8();
                let settings = core.media_settings()?;
                let enabled = core.media_allowed(provider)?;
                Ok(settings_info(
                    &settings,
                    provider,
                    enabled,
                    &core.my_devices(),
                ))
            })
        })
    }

    /// Turns `provider` on, for every kind it serves, once the user
    /// accepted version `warning_version` of its warning. Synchronized with
    /// my other devices. An unknown provider: `InvalidInput`.
    pub fn enable_media_provider(
        &self,
        provider: u8,
        warning_version: u16,
    ) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| {
                Ok(core.enable_media_provider(
                    provider,
                    warning_version,
                    now(),
                    &mut rand::rng(),
                )?)
            })
        })
    }

    /// Turns `provider` off, at once. Synchronized with my other devices.
    pub fn disable_media_provider(&self, provider: u8) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| {
                Ok(core.disable_media_provider(provider, now(), &mut rand::rng())?)
            })
        })
    }

    /// Plays media without a tap, or not. Synchronized with my other
    /// devices.
    pub fn set_media_auto_load(&self, on: bool) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| Ok(core.set_media_auto_load(on, now(), &mut rand::rng())?))
        })
    }

    /// Starts clips with their sound when they play on their own, or not.
    /// Synchronized with my other devices.
    pub fn set_media_clip_sound(&self, on: bool) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| Ok(core.set_media_clip_sound(on, now(), &mut rand::rng())?))
        })
    }

    /// One page of search results of `kind` from its provider. Refused
    /// (`Media { NotEnabled }`) without consent: nothing is sent.
    /// `utc_offset_secs`, the device's UTC offset now (seconds east of
    /// UTC), picks the local day the request counts on (`media_usage`); the
    /// same for every media call.
    pub fn media_search(
        &self,
        kind: MediaKindInfo,
        query: String,
        page: u32,
        utc_offset_secs: i32,
    ) -> Result<MediaPageInfo, BarkingError> {
        guard(|| {
            self.search_with(
                &*self.media_transport()?,
                kind.into(),
                &query,
                page,
                utc_offset_secs,
            )
        })
    }

    /// One page of trending media of `kind`, as `media_search`.
    pub fn media_trending(
        &self,
        kind: MediaKindInfo,
        page: u32,
        utc_offset_secs: i32,
    ) -> Result<MediaPageInfo, BarkingError> {
        guard(|| {
            self.trending_with(
                &*self.media_transport()?,
                kind.into(),
                page,
                utc_offset_secs,
            )
        })
    }

    /// The bytes of a received media, from the provider its message names
    /// (`kind` and `provider` as `MediaInfo` carries them). `NotEnabled`
    /// without consent for that provider (nothing is sent), `NotFound` for
    /// an unknown provider or a media gone, `Unsupported` for a kind this
    /// client does not know or the provider does not serve.
    pub fn media_data(
        &self,
        kind: u8,
        provider: u8,
        id: String,
        utc_offset_secs: i32,
    ) -> Result<MediaDataInfo, BarkingError> {
        guard(|| {
            self.data_with(
                &*self.media_transport()?,
                kind,
                provider,
                &id,
                utc_offset_secs,
            )
        })
    }

    /// The small rendition of a picker result of `kind`
    /// (`MediaResultInfo::preview_url`, as given), fetched by the core:
    /// consent checked right before the request, the provider's media
    /// hosts only, counted in `media_usage`. Kept nowhere.
    /// `Media { NotEnabled }` without consent and `Media { Malformed }` for
    /// another URL: nothing is sent.
    pub fn media_preview(
        &self,
        kind: MediaKindInfo,
        url: String,
        utc_offset_secs: i32,
    ) -> Result<Vec<u8>, BarkingError> {
        guard(|| {
            self.preview_with(
                &*self.media_transport()?,
                kind.into(),
                &url,
                utc_offset_secs,
            )
        })
    }

    /// Queues `media` for `contact` (fingerprint or alias), as `send_text`
    /// a text: the same `reply_to` and `ttl_secs` rules. Only the reference
    /// leaves; no provider is contacted. An invalid reference:
    /// `InvalidInput`, nothing queued. Counted as sent on the local day
    /// `utc_offset_secs` gives, as `media_search`.
    #[uniffi::method(default(ttl_secs = None))]
    pub fn send_media(
        &self,
        contact: String,
        media: MediaInfo,
        utc_offset_secs: i32,
        reply_to: Option<i64>,
        ttl_secs: Option<u32>,
    ) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| {
                let fp = core.resolve(&contact)?;
                core.send_media(
                    &fp,
                    media.into(),
                    reply_to,
                    ttl_secs,
                    now(),
                    utc_offset_secs,
                    &mut rand::rng(),
                )?;
                Ok(())
            })
        })
    }

    /// Usage counters of the last `days` local days with a use, newest
    /// first, one entry per provider used that day (this device only).
    /// Counts the uses left waiting first, if the database is free.
    pub fn media_usage(&self, days: u8) -> Result<Vec<MediaUsageDayInfo>, BarkingError> {
        guard(|| {
            self.flush_uncounted(None);
            self.with_core_read(|core| {
                Ok(core
                    .media_usage(days)?
                    .into_iter()
                    .map(Into::into)
                    .collect())
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use url::Url;

    use super::*;
    use crate::device::{CreatedDevice, DeviceConfig};
    use crate::error::MediaErrorKind;

    const SEARCH: &[u8] = include_bytes!("../../barking-net/tests/fixtures/klipy/search.json");

    fn config(dir: &tempfile::TempDir, key_byte: u8) -> DeviceConfig {
        DeviceConfig {
            db_path: dir.path().join("barking.db").display().to_string(),
            lock_path: dir.path().join("barking.lock").display().to_string(),
            db_key: vec![key_byte; 32],
            lock_timeout_ms: 1_000,
            allow_private: true,
            attachments_dir: dir.path().join("attachments").display().to_string(),
        }
    }

    fn device(dir: &tempfile::TempDir, key_byte: u8, name: &str) -> Arc<Device> {
        let CreatedDevice { device, .. } =
            Device::create(config(dir, key_byte), format!("{name}-phone")).unwrap();
        device.set_display_name(name.to_owned()).unwrap();
        device
    }

    /// Alice and Bob know each other's card; no network.
    fn paired(da: &tempfile::TempDir, db: &tempfile::TempDir) -> (Arc<Device>, String) {
        let alice = device(da, 1, "Alice");
        let bob = device(db, 2, "Bob");
        let fb = alice
            .add_contact_bytes(bob.contact_card_bytes().unwrap(), None)
            .unwrap();
        bob.add_contact_bytes(alice.contact_card_bytes().unwrap(), None)
            .unwrap();
        (alice, fb)
    }

    fn hello() -> MediaInfo {
        MediaInfo {
            kind: 1,
            provider: 1,
            id: "hello-hi-662".into(),
            width: 480,
            height: 270,
        }
    }

    fn is_media_error(r: Result<impl std::fmt::Debug, BarkingError>, want: MediaErrorKind) -> bool {
        matches!(r, Err(BarkingError::Media { kind, retry_after_secs: 0 }) if kind == want)
    }

    #[test]
    fn ffi_media_search_without_consent_is_not_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.configure_media(Some("KEY".into()));
        assert!(is_media_error(
            d.media_search(MediaKindInfo::Gif, "x".into(), 1, 0),
            MediaErrorKind::NotEnabled
        ));
        assert!(is_media_error(
            d.media_trending(MediaKindInfo::Gif, 1, 0),
            MediaErrorKind::NotEnabled
        ));
        assert!(is_media_error(
            d.media_data(1, 1, "hello-hi-662".into(), 0),
            MediaErrorKind::NotEnabled
        ));
        assert!(d.media_usage(7).unwrap().is_empty());
    }

    #[test]
    fn ffi_media_without_key_is_not_configured() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.enable_media_provider(1, 2).unwrap();
        assert!(is_media_error(
            d.media_search(MediaKindInfo::Gif, "x".into(), 1, 0),
            MediaErrorKind::NotConfigured
        ));
        d.configure_media(Some(String::new()));
        assert!(is_media_error(
            d.media_trending(MediaKindInfo::Gif, 1, 0),
            MediaErrorKind::NotConfigured
        ));
    }

    #[test]
    fn ffi_media_settings_default() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        assert_eq!(
            d.media_settings().unwrap(),
            MediaSettingsInfo {
                enabled: false,
                auto_load: false,
                clip_sound: false,
                enabled_from_other_device: None,
                enabled_at: None,
                consent_outdated: false,
                enabled_from_unlisted_device: false,
            }
        );
    }

    #[test]
    fn ffi_media_settings_follow_changes() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.enable_media_provider(1, 2).unwrap();
        d.set_media_auto_load(true).unwrap();
        let s = d.media_settings().unwrap();
        assert!(s.enabled && s.auto_load && !s.consent_outdated);
        // Turned on here: no other device to name.
        assert_eq!(s.enabled_from_other_device, None);
        assert!(!s.enabled_from_unlisted_device);
        assert!(s.enabled_at.is_some());
        d.disable_media_provider(1).unwrap();
        let s = d.media_settings().unwrap();
        // Auto-load is kept while GIFs are off.
        assert!(!s.enabled && s.auto_load && s.enabled_at.is_none());
        // Turned off is not outdated: the warning shows without "Updated".
        assert!(!s.consent_outdated);
        // A stale warning version is not consent, and says so.
        d.enable_media_provider(1, 0).unwrap();
        let s = d.media_settings().unwrap();
        assert!(!s.enabled && s.consent_outdated);
        assert_eq!(s.enabled_at, None);
        // Accepting the current text clears it.
        d.enable_media_provider(1, barking_core::media::MIN_MEDIA_WARNING_VERSION)
            .unwrap();
        let s = d.media_settings().unwrap();
        assert!(s.enabled && !s.consent_outdated);
        assert!(matches!(
            d.enable_media_provider(0, 1),
            Err(BarkingError::InvalidInput { .. })
        ));
    }

    #[test]
    fn every_picker_kind_has_a_provider() {
        for kind in MediaKindInfo::ALL {
            assert!(active_provider(kind.into()).is_some(), "{kind:?}");
            assert_eq!(MediaKindInfo::try_from(MediaKind::from(kind)), Ok(kind));
        }
        for kind in [
            MediaKind::Photo,
            MediaKind::Video,
            MediaKind::Voice,
            MediaKind::File,
        ] {
            assert_eq!(MediaKindInfo::try_from(kind), Err(kind));
        }
    }

    #[test]
    fn ffi_media_provider_is_klipy_for_every_kind() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        let all = [
            MediaKindInfo::Gif,
            MediaKindInfo::Sticker,
            MediaKindInfo::Clip,
            MediaKindInfo::Meme,
        ];
        let providers = d.media_providers();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].kinds, all);
        for kind in all {
            assert_eq!(d.media_provider_for(kind), providers[0]);
        }
        let p = d.media_provider_for(MediaKindInfo::Gif);
        assert_eq!(p.id, 1);
        assert_eq!(p.name, "Klipy");
        assert!(p.warning_version >= barking_core::media::MIN_MEDIA_WARNING_VERSION);
        assert_eq!(p.privacy_url, "https://klipy.com/support/privacy-policy");
    }

    #[test]
    fn ffi_message_exposes_gif() {
        let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (alice, fb) = paired(&da, &db);
        alice
            .send_media(fb.clone(), hello(), 0, None, None)
            .unwrap();
        let last = alice.messages_with(fb.clone()).unwrap().pop().unwrap();
        assert_eq!(last.media, Some(hello()));
        assert_eq!(last.body, "GIF");
        assert_eq!(alice.media_usage(1).unwrap()[0].sent, 1);
        // An invalid reference queues nothing.
        let bad = MediaInfo {
            id: "Bad Id!".into(),
            ..hello()
        };
        assert!(matches!(
            alice.send_media(fb.clone(), bad, 0, None, None),
            Err(BarkingError::InvalidInput { .. })
        ));
        assert_eq!(alice.messages_with(fb).unwrap().len(), 1);
    }

    /// A GIF shows as "GIF" wherever a message becomes text: the chat
    /// list, a quote, the pending list.
    #[test]
    fn ffi_media_reads_gif_in_summaries_and_quotes() {
        let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (alice, fb) = paired(&da, &db);
        alice
            .send_media(fb.clone(), hello(), 0, None, None)
            .unwrap();
        let summaries = alice.chat_summaries().unwrap();
        let last = summaries[0].last.as_ref().unwrap();
        assert_eq!(last.body, "GIF");
        let gif_row = last.id;
        alice
            .send_text(fb.clone(), "nice".into(), Some(gif_row), None)
            .unwrap();
        let reply = alice.messages_with(fb).unwrap().pop().unwrap();
        let quote = reply.reply_to.unwrap();
        assert_eq!(quote.id, Some(gif_row));
        assert_eq!(quote.excerpt.as_deref(), Some("GIF"));
        let pending = alice.pending_packets().unwrap();
        let bodies: Vec<_> = pending.messages.iter().map(|m| m.body.as_str()).collect();
        assert!(bodies.contains(&"GIF"), "{bodies:?}");
    }

    #[test]
    fn ffi_log_variants_cover_gif_consent() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        assert!(crate::log_keys().contains(&"log.gif_consent".to_owned()));
        d.enable_media_provider(1, 2).unwrap();
        let log = d.transparency_log(50, None, false).unwrap();
        assert!(log.iter().any(|e| e.key == "log.gif_consent"));
    }

    /// Transport that checks, during its request, that the core is free:
    /// other calls (a read and a write) go through while it runs.
    struct CoreFreeTransport {
        device: Arc<Device>,
    }

    impl MediaTransport for CoreFreeTransport {
        async fn get(&self, _url: &Url, _max: usize) -> Result<Vec<u8>, MediaError> {
            self.device
                .media_settings()
                .expect("read during a GIF request");
            self.device
                .set_media_auto_load(true)
                .expect("write during a GIF request");
            Ok(SEARCH.to_vec())
        }
    }

    #[test]
    fn ffi_media_request_does_not_hold_the_core() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.enable_media_provider(1, 2).unwrap();
        d.configure_media(Some("KEY".into()));
        let t = CoreFreeTransport { device: d.clone() };
        let page = d.search_with(&t, MediaKind::Gif, "hi", 1, 0).unwrap();
        assert!(!page.slots.is_empty());
        assert!(d.media_settings().unwrap().auto_load);
        assert_eq!(d.media_usage(1).unwrap()[0].searches, 1);
    }

    /// A use that finds the database busy (a sync) is not lost: it is
    /// counted with the next use.
    #[test]
    fn ffi_media_use_counted_later_when_the_database_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.with_core_sync(|_| {
            DeviceGate::new(&d, 0).record(1, MediaUse::Search);
            Ok(())
        })
        .unwrap();
        assert_eq!(d.media_uncounted.lock().unwrap().len(), 1);
        DeviceGate::new(&d, 0).record(1, MediaUse::Shown);
        assert!(d.media_uncounted.lock().unwrap().is_empty());
        let day = d.media_usage(1).unwrap()[0];
        assert_eq!((day.searches, day.shown), (1, 1));
    }

    /// A transport that answers every request with `body`, recording URLs.
    struct Answer {
        body: Vec<u8>,
        urls: std::sync::Mutex<Vec<String>>,
    }

    impl MediaTransport for Answer {
        async fn get(&self, url: &Url, _max: usize) -> Result<Vec<u8>, MediaError> {
            self.urls.lock().unwrap().push(url.to_string());
            Ok(self.body.clone())
        }
    }

    const PREVIEW: &str = "https://static.klipy.com/ii/abc/preview.mp4";

    /// A preview goes only with consent, and counts as a preview.
    #[test]
    fn ffi_media_preview_gated_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        let t = Answer {
            body: b"MP4".to_vec(),
            urls: std::sync::Mutex::default(),
        };
        assert!(is_media_error(
            d.preview_with(&t, MediaKind::Gif, PREVIEW, 0),
            MediaErrorKind::NotEnabled
        ));
        assert!(is_media_error(
            d.media_preview(MediaKindInfo::Gif, PREVIEW.into(), 0),
            MediaErrorKind::NotEnabled
        ));
        assert!(t.urls.lock().unwrap().is_empty());
        d.enable_media_provider(1, 2).unwrap();
        assert_eq!(
            d.preview_with(&t, MediaKind::Gif, PREVIEW, 0).unwrap(),
            b"MP4".to_vec()
        );
        assert!(is_media_error(
            d.preview_with(&t, MediaKind::Gif, "https://cdn.example.com/a.mp4", 0),
            MediaErrorKind::Malformed
        ));
        assert_eq!(t.urls.lock().unwrap().len(), 1);
        let day = d.media_usage(1).unwrap()[0];
        assert_eq!((day.previews, day.searches), (1, 0));
        // Turned off again: nothing more is sent.
        d.disable_media_provider(1).unwrap();
        assert!(is_media_error(
            d.preview_with(&t, MediaKind::Gif, PREVIEW, 0),
            MediaErrorKind::NotEnabled
        ));
        assert_eq!(t.urls.lock().unwrap().len(), 1);
    }

    fn my_device(id: u8, name: &str, this_device: bool) -> barking_core::MyDevice {
        barking_core::MyDevice {
            id: barking_core::identity::DeviceId([id; 16]),
            name: name.into(),
            issued_at: 0,
            this_device,
            admin: false,
        }
    }

    /// Turned on here: no name; on a listed device: its name; on a device
    /// no longer listed, or without a name: unlisted, which the app words
    /// in its own language. No English text crosses the FFI.
    #[test]
    fn ffi_media_consent_origin_names_the_device_or_falls_back() {
        use barking_core::identity::DeviceId;
        let devices = [
            my_device(1, "iPhone", true),
            my_device(2, "iPad", false),
            my_device(3, "", false),
        ];
        assert_eq!(
            consent_origin(&devices, DeviceId([1; 16])),
            ConsentOrigin::ThisDevice
        );
        assert_eq!(
            consent_origin(&devices, DeviceId([2; 16])),
            ConsentOrigin::Named("iPad".into())
        );
        for unlisted in [3, 9] {
            assert_eq!(
                consent_origin(&devices, DeviceId([unlisted; 16])),
                ConsentOrigin::Unlisted
            );
        }
    }

    /// The settings carry the origin as data: a listed device by its
    /// name, one no longer listed by the flag alone; neither while off.
    #[test]
    fn ffi_media_settings_name_the_origin_as_data() {
        use barking_core::identity::DeviceId;
        use barking_core::media::{MIN_MEDIA_WARNING_VERSION, MediaConsent};
        let devices = [my_device(1, "iPhone", true), my_device(2, "iPad", false)];
        let from = |id: u8| {
            let mut s = MediaSettings::default();
            s.enabled.insert(
                1,
                MediaConsent {
                    warning_version: MIN_MEDIA_WARNING_VERSION,
                    device: DeviceId([id; 16]),
                    at: 5,
                },
            );
            s
        };
        let named = settings_info(&from(2), 1, true, &devices);
        assert_eq!(named.enabled_from_other_device.as_deref(), Some("iPad"));
        assert!(!named.enabled_from_unlisted_device);
        let gone = settings_info(&from(9), 1, true, &devices);
        assert_eq!(gone.enabled_from_other_device, None);
        assert!(gone.enabled_from_unlisted_device);
        assert_eq!(gone.enabled_at, Some(5));
        let here = settings_info(&from(1), 1, true, &devices);
        assert_eq!(here.enabled_from_other_device, None);
        assert!(!here.enabled_from_unlisted_device);
        let off = settings_info(&from(9), 1, false, &devices);
        assert!(!off.enabled_from_unlisted_device && off.enabled_at.is_none());
    }

    /// A use counts on the local day of the offset given with its call:
    /// 19:00 at UTC-8 is the next day in UTC, still its own date here.
    #[test]
    fn ffi_media_use_counts_on_the_local_day() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        let pst = -8 * 3600;
        let evening = 1_795_834_800;
        d.flush_uncounted(Some((1, MediaUse::Search, evening, pst)));
        d.flush_uncounted(Some((1, MediaUse::Shown, evening, 0)));
        let days = d.media_usage(7).unwrap();
        let local = barking_core::core::local_day(evening, pst);
        assert_eq!(local + 1, barking_core::core::local_day(evening, 0));
        assert_eq!(
            days.iter()
                .map(|u| (u.day, u.searches, u.shown))
                .collect::<Vec<_>>(),
            [(local + 1, 0, 1), (local, 1, 0)]
        );
    }

    /// `media_usage` counts the uses left waiting before it reads.
    #[test]
    fn ffi_media_usage_shows_buffered_use() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.with_core_sync(|_| {
            DeviceGate::new(&d, 0).record(1, MediaUse::Search);
            Ok(())
        })
        .unwrap();
        assert_eq!(d.media_uncounted.lock().unwrap().len(), 1);
        assert_eq!(d.media_usage(1).unwrap()[0].searches, 1);
        assert!(d.media_uncounted.lock().unwrap().is_empty());
    }

    /// The waiting uses are capped: the oldest goes first.
    #[test]
    fn ffi_media_uncounted_buffer_is_capped() {
        let mut buf = Vec::new();
        push_uncounted(&mut buf, (1, MediaUse::Sent, 0, 0));
        for at in 1..=UNCOUNTED_MAX as u64 {
            push_uncounted(&mut buf, (1, MediaUse::Search, at, 0));
        }
        assert_eq!(buf.len(), UNCOUNTED_MAX);
        assert_eq!(buf[0], (1, MediaUse::Search, 1, 0));
        assert_eq!(
            buf[UNCOUNTED_MAX - 1],
            (1, MediaUse::Search, UNCOUNTED_MAX as u64, 0)
        );
        assert_eq!(UNCOUNTED_MAX, 256);
    }

    /// A core that cannot answer refuses the request, with its own error:
    /// the interface must not say "GIFs are off" to a user who turned them
    /// on.
    #[test]
    fn ffi_media_core_error_is_not_not_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.enable_media_provider(1, 2).unwrap();
        // The same database under a wrong key: every read fails.
        let wrong = Device::at(config(&dir, 2)).unwrap();
        wrong.configure_media(Some("KEY".into()));
        assert!(matches!(
            wrong.media_search(MediaKindInfo::Gif, "x".into(), 1, 0),
            Err(BarkingError::Storage { .. })
        ));
        assert!(matches!(
            wrong.media_data(1, 1, "hello-hi-662".into(), 0),
            Err(BarkingError::Storage { .. })
        ));
        // Without consent it still reads NotEnabled.
        let dir2 = tempfile::tempdir().unwrap();
        let off = device(&dir2, 1, "Bob");
        assert!(is_media_error(
            off.media_trending(MediaKindInfo::Gif, 1, 0),
            MediaErrorKind::NotEnabled
        ));
    }

    /// A kind the provider does not serve is refused before anything is
    /// sent, with its own error: never "not found". Every kind of the app
    /// has a provider today, so the refusal is reached through a received
    /// media of a kind this client does not know.
    #[test]
    fn media_search_unsupported_kind_maps_to_media_unsupported() {
        assert!(matches!(
            BarkingError::from(MediaError::Unsupported),
            BarkingError::Media {
                kind: MediaErrorKind::Unsupported,
                retry_after_secs: 0
            }
        ));
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.enable_media_provider(1, 2).unwrap();
        d.configure_media(Some("KEY".into()));
        let t = Answer {
            body: SEARCH.to_vec(),
            urls: std::sync::Mutex::default(),
        };
        assert!(is_media_error(
            d.data_with(&t, 9, 1, "hello-hi-662", 0),
            MediaErrorKind::Unsupported
        ));
        assert!(is_media_error(
            d.media_data(0, 1, "hello-hi-662".into(), 0),
            MediaErrorKind::Unsupported
        ));
        assert!(t.urls.lock().unwrap().is_empty());
        assert!(d.media_usage(1).unwrap().is_empty());
    }

    /// A page keeps its unavailable slots in place, with their size, and
    /// every result carries its kind and formats.
    #[test]
    fn ffi_media_page_keeps_unavailable_slots() {
        let item = net::MediaResult {
            provider: 1,
            kind: MediaKind::Sticker,
            id: "wave-1".into(),
            width: 200,
            height: 200,
            title: "Wave".into(),
            tags: vec!["hi".into()],
            format: net::MediaFormat::Webp,
            preview_url: "https://static.klipy.com/ii/a/p.webp".parse().unwrap(),
            preview_format: net::MediaFormat::Png,
        };
        let page = MediaPageInfo::from(MediaPage {
            slots: vec![
                MediaSlot::Unavailable {
                    width: 10,
                    height: 20,
                },
                MediaSlot::Item(item),
            ],
            next: Some(2),
        });
        assert_eq!(
            page,
            MediaPageInfo {
                slots: vec![
                    MediaSlotInfo::Unavailable {
                        width: 10,
                        height: 20
                    },
                    MediaSlotInfo::Item(MediaResultInfo {
                        media: MediaInfo {
                            kind: 2,
                            provider: 1,
                            id: "wave-1".into(),
                            width: 200,
                            height: 200,
                        },
                        title: "Wave".into(),
                        tags: vec!["hi".into()],
                        format: MediaFormatInfo::Webp,
                        preview_url: "https://static.klipy.com/ii/a/p.webp".into(),
                        preview_format: MediaFormatInfo::Png,
                    }),
                ],
                next: Some(2),
            }
        );
    }

    /// A media from a source this client does not know is shown as
    /// unavailable, with its kind and size: never as a provider it is not.
    #[test]
    fn ffi_media_unknown_source_is_unavailable() {
        let unknown = MediaRef {
            kind: 7,
            source: MediaSource::Unknown {
                tag: 9,
                payload: vec![1, 2],
            },
            width: 30,
            height: 40,
        };
        assert_eq!(
            message_media(Some(unknown)),
            (
                None,
                Some(MediaUnavailableInfo {
                    kind: 7,
                    width: 30,
                    height: 40
                })
            )
        );
        let known = MediaRef {
            kind: 3,
            source: MediaSource::Provider {
                provider: 5,
                id: "a".into(),
            },
            width: 1,
            height: 2,
        };
        assert_eq!(
            message_media(Some(known)),
            (
                Some(MediaInfo {
                    kind: 3,
                    provider: 5,
                    id: "a".into(),
                    width: 1,
                    height: 2
                }),
                None
            )
        );
        assert_eq!(message_media(None), (None, None));
    }

    /// A sticker is sent with its kind, and comes back with it.
    #[test]
    fn ffi_send_media_keeps_the_kind() {
        let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (alice, fb) = paired(&da, &db);
        let sticker = MediaInfo { kind: 2, ..hello() };
        alice
            .send_media(fb.clone(), sticker.clone(), 0, None, None)
            .unwrap();
        let last = alice.messages_with(fb).unwrap().pop().unwrap();
        assert_eq!(last.media, Some(sticker));
        assert_eq!(last.body, "Sticker");
    }

    #[test]
    fn ffi_media_clip_sound_setting() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.set_media_clip_sound(true).unwrap();
        assert!(d.media_settings().unwrap().clip_sound);
        d.set_media_clip_sound(false).unwrap();
        assert!(!d.media_settings().unwrap().clip_sound);
    }

    /// Usage comes per provider and per day.
    #[test]
    fn ffi_media_usage_names_the_provider() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir, 1, "Alice");
        d.flush_uncounted(Some((1, MediaUse::Search, 1_795_834_800, 0)));
        d.flush_uncounted(Some((9, MediaUse::Shown, 1_795_834_800, 0)));
        let days = d.media_usage(1).unwrap();
        assert_eq!(
            days.iter()
                .map(|u| (u.provider, u.searches, u.shown))
                .collect::<Vec<_>>(),
            [(1, 1, 0), (9, 0, 1)]
        );
    }
}
