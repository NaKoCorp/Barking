//! Media providers: search, trending and resolution of a received media
//! (GIF, sticker, clip or meme).
//!
//! Everything specific to a provider sits behind [`MediaProvider`]; the
//! HTTPS requests go through [`MediaTransport`]. The table of providers
//! ([`active_provider`], [`provider`]) is the only place that says who
//! serves which kind. Nothing here is cached: responses, URLs and media
//! only live for the call that fetched them.

pub mod http;
pub mod klipy;
pub mod provider;

pub use barking_core::core::MediaUse;
use barking_core::media::{MediaKind, MediaProviderId};
use url::Url;

pub use http::{HttpsTransport, MediaTransport};
pub use klipy::klipy;
pub use provider::MediaProvider;

/// Largest response or media accepted, in bytes.
pub const MAX_MEDIA_BYTES: usize = 8 * 1024 * 1024;
/// Tags kept per media: the first ones the provider gives.
pub const MAX_TAGS: usize = 8;
/// Longest tag kept, in bytes; a longer one is dropped.
pub const MAX_TAG_LEN: usize = 32;

/// How the bytes of a media are to be read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaFormat {
    Mp4,
    Webp,
    Gif,
    Png,
}

/// One page of search or trending results.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MediaPage {
    pub slots: Vec<MediaSlot>,
    /// Number of the next page, if the provider has one.
    pub next: Option<u32>,
}

/// One cell of a page: a usable result, or an entry the client cannot use
/// whose size still keeps the grid in place.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MediaSlot {
    Item(MediaResult),
    Unavailable { width: u16, height: u16 },
}

/// One result in a page.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MediaResult {
    /// Provider number (`MediaProviderId::as_u8`).
    pub provider: u8,
    pub kind: MediaKind,
    /// Identifier at the provider, the only part sent in a message with
    /// the provider and the size.
    pub id: String,
    /// Size of the rendition a received media is resolved to.
    pub width: u16,
    pub height: u16,
    pub title: String,
    /// The provider's tags, cleaned ([`MAX_TAGS`] at most); empty when it
    /// gives none. Shown in the picker only, never sent.
    pub tags: Vec<String>,
    /// How the rendition sent and shown is read.
    pub format: MediaFormat,
    /// Small rendition for the picker grid only, never kept.
    pub preview_url: Url,
    pub preview_format: MediaFormat,
}

/// A media resolved from its identifier.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MediaItem {
    /// Identifier of the entry the provider answered with.
    pub id: String,
    pub url: Url,
    pub format: MediaFormat,
    pub width: u16,
    pub height: u16,
    pub title: String,
    /// Name of the author, when the provider gives one (attribution).
    pub author: Option<String>,
    /// The provider's tags, cleaned; empty when it gives none.
    pub tags: Vec<String>,
}

/// Why a media call failed, distinct so the interface can say the right
/// thing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, thiserror::Error)]
pub enum MediaError {
    #[error("media is not enabled for this provider")]
    NotEnabled,
    #[error("no key for this media provider")]
    NotConfigured,
    #[error("offline")]
    Offline,
    #[error("media provider unreachable")]
    Unreachable,
    #[error("media provider rate limit, retry in {retry_after_secs} s")]
    RateLimited { retry_after_secs: u32 },
    #[error("media not found")]
    NotFound,
    #[error("media response too large")]
    TooLarge,
    #[error("malformed media response")]
    Malformed,
    #[error("this provider does not serve this kind of media")]
    Unsupported,
}

/// Every provider this client knows.
#[must_use]
pub fn providers() -> [&'static dyn MediaProvider; 1] {
    [klipy()]
}

/// The provider used for search and trending of each kind. Changing the
/// provider of a kind is done here only.
#[must_use]
pub fn active_provider(kind: MediaKind) -> MediaProviderId {
    match kind {
        MediaKind::Gif | MediaKind::Sticker | MediaKind::Clip | MediaKind::Meme => {
            MediaProviderId::Klipy
        }
    }
}

/// The provider numbered `id`.
#[must_use]
pub fn provider(id: MediaProviderId) -> &'static dyn MediaProvider {
    match id {
        MediaProviderId::Klipy => klipy(),
    }
}

/// Whether `url` may be fetched for `provider`: HTTPS on port 443, no
/// credentials, host exactly one of the provider's hosts.
#[must_use]
pub fn url_allowed(provider: &dyn MediaProvider, url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.host(), Some(url::Host::Domain(h)) if provider.hosts().contains(&h))
}

/// Whether `url` may be fetched as a picker preview: as [`url_allowed`],
/// with the host one of the provider's media hosts, never its API host.
#[must_use]
pub fn media_url_allowed(provider: &dyn MediaProvider, url: &Url) -> bool {
    url_allowed(provider, url)
        && matches!(url.host(), Some(url::Host::Domain(h)) if provider.media_hosts().contains(&h))
}

/// The app's key for each provider, handed to the core at startup.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MediaKeys {
    pub klipy: Option<String>,
}

impl MediaKeys {
    /// The key of provider number `provider`, if it has one.
    fn of(&self, provider: u8) -> Option<&str> {
        match MediaProviderId::from_u8(provider)? {
            MediaProviderId::Klipy => self.klipy.as_deref(),
        }
    }
}

// Never prints a key.
impl std::fmt::Debug for MediaKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaKeys")
            .field("klipy", &self.klipy.as_ref().map(|_| "<set>"))
            .finish()
    }
}

/// A received media, fetched for display and kept nowhere.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MediaData {
    pub bytes: Vec<u8>,
    pub format: MediaFormat,
    pub author: Option<String>,
    pub title: String,
    pub tags: Vec<String>,
}

/// Consent and usage counters, as the caller keeps them. Asked for each
/// check and each count, never held across a request: the FFI answers each
/// by opening the core briefly, so a request (up to [`http::TIMEOUT`]) never
/// keeps the core from other calls. Both are per provider.
pub trait MediaGate {
    /// Whether this client may contact `provider` now. A caller that cannot
    /// tell answers `false`.
    fn allowed(&self, provider: u8) -> bool;
    /// Counts one use for `provider`, once its request was sent (see
    /// `sent_get`). A count that cannot be written never fails the call.
    fn record(&self, provider: u8, use_: MediaUse);
}

/// A provider with its number on the wire.
#[derive(Clone, Copy)]
struct Route<'a> {
    number: u8,
    provider: &'a dyn MediaProvider,
}

/// The providers a call may use and who is active for each kind. The live
/// one is [`Table::live`]; tests build their own.
struct Table<'a> {
    routes: Vec<Route<'a>>,
    active: &'a dyn Fn(MediaKind) -> u8,
}

impl Table<'static> {
    fn live() -> Self {
        Self {
            routes: providers()
                .into_iter()
                .map(|p| Route {
                    number: p.id().as_u8(),
                    provider: p,
                })
                .collect(),
            active: &|kind| active_provider(kind).as_u8(),
        }
    }
}

impl<'a> Table<'a> {
    fn route(&self, number: u8) -> Option<Route<'a>> {
        self.routes.iter().copied().find(|r| r.number == number)
    }

    /// The active provider of `kind`, which must serve it: `Unsupported`
    /// otherwise, before anything is sent.
    fn active_for(&self, kind: MediaKind) -> Result<Route<'a>, MediaError> {
        let route = self
            .route((self.active)(kind))
            .ok_or(MediaError::Unsupported)?;
        serves(route, kind)?;
        Ok(route)
    }
}

fn serves(route: Route<'_>, kind: MediaKind) -> Result<(), MediaError> {
    if route.provider.kinds().contains(&kind) {
        Ok(())
    } else {
        Err(MediaError::Unsupported)
    }
}

/// `GET url` through `t`, counting `use_` for `provider` for every request
/// sent to it, whatever its reply: Transparency shows every request sent
/// (a media shown counts once, its resolution and download together). Not
/// counted when nothing left the phone: a URL the transport would refuse
/// (checked here first, so that a refusal is told apart from a `Malformed`
/// reply), or `Offline`.
async fn sent_get(
    g: &impl MediaGate,
    t: &impl MediaTransport,
    provider: u8,
    url: &Url,
    use_: MediaUse,
) -> Result<Vec<u8>, MediaError> {
    if !http::transport_allows(url) {
        return Err(MediaError::Malformed);
    }
    let body = t.get(url, MAX_MEDIA_BYTES).await;
    if body != Err(MediaError::Offline) {
        g.record(provider, use_);
    }
    body
}

/// Consent, then key: the provider's key if this client may contact it
/// now. Asked again before every request.
fn gate(g: &impl MediaGate, keys: &MediaKeys, number: u8) -> Result<String, MediaError> {
    if !g.allowed(number) {
        return Err(MediaError::NotEnabled);
    }
    keys.of(number)
        .filter(|k| !k.is_empty())
        .map(str::to_owned)
        .ok_or(MediaError::NotConfigured)
}

/// One page of search results of `kind`. Counts a search once the request
/// was sent, whatever came back (`sent_get`).
///
/// # Errors
/// `Unsupported` if the active provider of `kind` does not serve it,
/// `NotEnabled` without consent (nothing is sent in either case),
/// `NotConfigured` without a key, otherwise what the transport or the
/// provider's reply gives.
pub async fn search(
    g: &impl MediaGate,
    keys: &MediaKeys,
    t: &impl MediaTransport,
    kind: MediaKind,
    query: &str,
    page: u32,
) -> Result<MediaPage, MediaError> {
    search_in(&Table::live(), g, keys, t, kind, query, page).await
}

async fn search_in(
    table: &Table<'_>,
    g: &impl MediaGate,
    keys: &MediaKeys,
    t: &impl MediaTransport,
    kind: MediaKind,
    query: &str,
    page: u32,
) -> Result<MediaPage, MediaError> {
    let route = table.active_for(kind)?;
    let key = gate(g, keys, route.number)?;
    let url = route.provider.search_url(kind, &key, query, page);
    let body = sent_get(g, t, route.number, &url, MediaUse::Search).await?;
    route.provider.parse_page(kind, &body)
}

/// One page of trending media of `kind`. Counted as a search once the
/// request was sent, as [`search`]: it is a request to the provider too.
///
/// # Errors
/// As [`search`].
pub async fn trending(
    g: &impl MediaGate,
    keys: &MediaKeys,
    t: &impl MediaTransport,
    kind: MediaKind,
    page: u32,
) -> Result<MediaPage, MediaError> {
    trending_in(&Table::live(), g, keys, t, kind, page).await
}

async fn trending_in(
    table: &Table<'_>,
    g: &impl MediaGate,
    keys: &MediaKeys,
    t: &impl MediaTransport,
    kind: MediaKind,
    page: u32,
) -> Result<MediaPage, MediaError> {
    let route = table.active_for(kind)?;
    let key = gate(g, keys, route.number)?;
    let url = route.provider.trending_url(kind, &key, page);
    let body = sent_get(g, t, route.number, &url, MediaUse::Search).await?;
    route.provider.parse_page(kind, &body)
}

/// Resolves the media `id` of `kind` at `provider` and downloads it.
/// Consent is checked again before the download. Counts one media shown
/// once the resolution was sent, whatever follows (the download is part of
/// it).
///
/// # Errors
/// `NotFound` for an unknown provider or a malformed identifier (nothing
/// is sent), and for a media host that refuses or no longer serves the
/// media (`401`, `403`, `404`: on a media host this means the file is
/// gone, not that the app's key is wrong); `Unsupported` if the provider
/// does not serve `kind` (nothing is sent); `Malformed` if the provider
/// answers with another entry; `NotEnabled` if consent was withdrawn during
/// the resolution (the media is then never requested); else as [`search`].
pub async fn data(
    g: &impl MediaGate,
    keys: &MediaKeys,
    t: &impl MediaTransport,
    kind: MediaKind,
    provider: u8,
    id: &str,
) -> Result<MediaData, MediaError> {
    data_in(&Table::live(), g, keys, t, kind, provider, id).await
}

async fn data_in(
    table: &Table<'_>,
    g: &impl MediaGate,
    keys: &MediaKeys,
    t: &impl MediaTransport,
    kind: MediaKind,
    provider: u8,
    id: &str,
) -> Result<MediaData, MediaError> {
    let route = table.route(provider).ok_or(MediaError::NotFound)?;
    serves(route, kind)?;
    let p = route.provider;
    if !p.validate_id(kind, id) {
        return Err(MediaError::NotFound);
    }
    let key = gate(g, keys, provider)?;
    let resolve = p.resolve_url(kind, &key, id);
    let body = sent_get(g, t, provider, &resolve, MediaUse::Shown).await?;
    let item = p.parse_item(kind, &body)?;
    if !p.same_item(id, &item.id) {
        return Err(MediaError::Malformed);
    }
    // Consent may have been withdrawn while the first request was running.
    gate(g, keys, provider)?;
    let bytes = t
        .get(&item.url, MAX_MEDIA_BYTES)
        .await
        .map_err(|e| match e {
            // `401`/`403` from the media host: the file is refused, not the key.
            MediaError::NotConfigured => MediaError::NotFound,
            e => e,
        })?;
    Ok(MediaData {
        bytes,
        format: item.format,
        author: item.author,
        title: item.title,
        tags: item.tags,
    })
}

/// Fetches a picker preview (`MediaResult::preview_url`, given back as a
/// string by the app). The provider checked and counted is the one whose
/// media hosts contain the URL's host; it must serve `kind`. Consent is
/// checked right before the request; the URL must be on one of that
/// provider's media hosts, HTTPS on 443 ([`media_url_allowed`]), and is
/// used as given. Counts a preview once the request was sent, whatever came
/// back. No key is needed: media hosts are public.
///
/// # Errors
/// `Malformed` for a URL this client may not fetch (no provider owns its
/// host), `Unsupported` if that provider does not serve `kind`, `NotEnabled`
/// without consent (nothing is sent in any of these cases); `NotFound` for a
/// preview the media host refuses or no longer serves; else what the
/// transport gives.
pub async fn preview(
    g: &impl MediaGate,
    t: &impl MediaTransport,
    kind: MediaKind,
    url: &str,
) -> Result<Vec<u8>, MediaError> {
    preview_in(&Table::live(), g, t, kind, url).await
}

async fn preview_in(
    table: &Table<'_>,
    g: &impl MediaGate,
    t: &impl MediaTransport,
    kind: MediaKind,
    url: &str,
) -> Result<Vec<u8>, MediaError> {
    let url = Url::parse(url).map_err(|_| MediaError::Malformed)?;
    let route = table
        .routes
        .iter()
        .copied()
        .find(|r| media_url_allowed(r.provider, &url))
        .ok_or(MediaError::Malformed)?;
    serves(route, kind)?;
    if !g.allowed(route.number) {
        return Err(MediaError::NotEnabled);
    }
    let body = sent_get(g, t, route.number, &url, MediaUse::Preview).await;
    body.map_err(|e| match e {
        MediaError::NotConfigured => MediaError::NotFound,
        e => e,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::http::HttpReply;
    use super::http::fake::FakeTransport;
    use super::*;

    const SEARCH: &[u8] = include_bytes!("../../tests/fixtures/klipy/search.json");
    const TRENDING: &[u8] = include_bytes!("../../tests/fixtures/klipy/trending.json");
    const ITEMS: &[u8] = include_bytes!("../../tests/fixtures/klipy/items.json");
    const SLUG: &str = "hello-hi-662";

    /// Consent answered by a script: `true` for the first `allow` checks,
    /// then `false` (`usize::MAX`: always). Records the checks and uses.
    struct FakeGate {
        allow: usize,
        checks: AtomicUsize,
        /// Providers consent is given for.
        providers: Vec<u8>,
        uses: Mutex<Vec<(u8, MediaUse)>>,
    }

    impl FakeGate {
        fn new(allow: usize) -> Self {
            Self {
                allow,
                checks: AtomicUsize::new(0),
                providers: vec![1, 2],
                uses: Mutex::default(),
            }
        }

        /// Consent given for `providers` only.
        fn only(providers: &[u8]) -> Self {
            Self {
                providers: providers.to_vec(),
                ..Self::new(usize::MAX)
            }
        }

        fn on() -> Self {
            Self::new(usize::MAX)
        }

        fn off() -> Self {
            Self::new(0)
        }

        fn uses(&self) -> Vec<MediaUse> {
            self.uses.lock().unwrap().iter().map(|(_, u)| *u).collect()
        }

        fn uses_of(&self, provider: u8) -> Vec<MediaUse> {
            let uses = self.uses.lock().unwrap();
            uses.iter()
                .filter(|(p, _)| *p == provider)
                .map(|(_, u)| *u)
                .collect()
        }

        fn checks(&self) -> usize {
            self.checks.load(Ordering::SeqCst)
        }
    }

    impl MediaGate for FakeGate {
        fn allowed(&self, provider: u8) -> bool {
            self.checks.fetch_add(1, Ordering::SeqCst) < self.allow
                && self.providers.contains(&provider)
        }

        fn record(&self, provider: u8, use_: MediaUse) {
            self.uses.lock().unwrap().push((provider, use_));
        }
    }

    fn keys() -> MediaKeys {
        MediaKeys {
            klipy: Some("KEY".into()),
        }
    }

    #[tokio::test]
    async fn gif_calls_refused_without_consent() {
        let g = FakeGate::off();
        let t = FakeTransport::new([HttpReply::ok(SEARCH), HttpReply::ok(ITEMS)]);
        assert_eq!(
            search(&g, &keys(), &t, MediaKind::Gif, "hi", 1).await.err(),
            Some(MediaError::NotEnabled)
        );
        assert_eq!(
            trending(&g, &keys(), &t, MediaKind::Gif, 1).await.err(),
            Some(MediaError::NotEnabled)
        );
        assert_eq!(
            data(&g, &keys(), &t, MediaKind::Gif, 1, SLUG).await.err(),
            Some(MediaError::NotEnabled)
        );
        assert_eq!(t.calls(), 0);
        assert!(g.uses().is_empty());
    }

    /// The gate is asked again for every call: an answer that turns to no
    /// stops the next call before any request.
    #[tokio::test]
    async fn gif_disable_between_calls_blocks_next_call() {
        let g = FakeGate::new(1);
        let t = FakeTransport::new([HttpReply::ok(SEARCH), HttpReply::ok(SEARCH)]);
        search(&g, &keys(), &t, MediaKind::Gif, "hi", 1)
            .await
            .unwrap();
        assert_eq!(
            search(&g, &keys(), &t, MediaKind::Gif, "hi", 1).await.err(),
            Some(MediaError::NotEnabled)
        );
        assert_eq!(t.calls(), 1);
        assert_eq!(g.checks(), 2);
    }

    /// Consent withdrawn while the resolution was running: the MP4 is never
    /// requested; the resolution went out, so it counts as the GIF's call.
    #[tokio::test]
    async fn gif_data_consent_withdrawn_before_download_is_not_enabled() {
        let g = FakeGate::new(1);
        let t = FakeTransport::new([HttpReply::ok(ITEMS), HttpReply::ok("MP4")]);
        assert_eq!(
            data(&g, &keys(), &t, MediaKind::Gif, 1, SLUG).await.err(),
            Some(MediaError::NotEnabled)
        );
        assert_eq!(t.calls(), 1);
        assert_eq!(g.checks(), 2);
        assert_eq!(g.uses(), vec![MediaUse::Shown]);
    }

    #[tokio::test]
    async fn gif_missing_key_is_not_configured() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok(SEARCH)]);
        let none = MediaKeys::default();
        let empty = MediaKeys {
            klipy: Some(String::new()),
        };
        for k in [&none, &empty] {
            assert_eq!(
                search(&g, k, &t, MediaKind::Gif, "hi", 1).await.err(),
                Some(MediaError::NotConfigured)
            );
            assert_eq!(
                trending(&g, k, &t, MediaKind::Gif, 1).await.err(),
                Some(MediaError::NotConfigured)
            );
            assert_eq!(
                data(&g, k, &t, MediaKind::Gif, 1, SLUG).await.err(),
                Some(MediaError::NotConfigured)
            );
        }
        assert_eq!(t.calls(), 0);
    }

    #[tokio::test]
    async fn gif_unknown_provider_data_is_not_found_without_call() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok(ITEMS)]);
        for provider in [0, 2] {
            assert_eq!(
                data(&g, &keys(), &t, MediaKind::Gif, provider, SLUG)
                    .await
                    .err(),
                Some(MediaError::NotFound)
            );
        }
        assert_eq!(
            data(&g, &keys(), &t, MediaKind::Gif, 1, "Bad Id!")
                .await
                .err(),
            Some(MediaError::NotFound)
        );
        assert_eq!(t.calls(), 0);
        assert_eq!(g.checks(), 0);
    }

    #[tokio::test]
    async fn gif_data_resolves_then_downloads() {
        let g = FakeGate::on();
        let mp4 = b"MP4-BYTES".to_vec();
        let t = FakeTransport::new([HttpReply::ok(ITEMS), HttpReply::ok(mp4.clone())]);
        let media = data(&g, &keys(), &t, MediaKind::Gif, 1, SLUG)
            .await
            .unwrap();
        assert_eq!(media.bytes, mp4);
        assert_eq!(media.format, MediaFormat::Mp4);
        assert_eq!(t.calls(), 2);
        // Consent checked before each of the two requests.
        assert_eq!(g.checks(), 2);
        let urls = t.urls();
        assert_eq!(urls[0].path(), "/api/v1/KEY/gifs/items");
        assert!(urls[1].host_str().unwrap().ends_with("klipy.com"));
        assert_ne!(urls[1].host_str(), Some("api.klipy.com"));
        assert_eq!(g.uses(), vec![MediaUse::Shown]);
    }

    /// A slug from a search (`name--suffix`) resolves to the bare name.
    #[tokio::test]
    async fn gif_data_accepts_the_search_slug_of_the_entry() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok(ITEMS), HttpReply::ok("MP4")]);
        let media = data(
            &g,
            &keys(),
            &t,
            MediaKind::Gif,
            1,
            &format!("{SLUG}--kaF3xgkjS"),
        )
        .await
        .unwrap();
        assert_eq!(media.bytes, b"MP4");
        assert_eq!(media.title, "Hello");
        assert!(media.tags.is_empty());
    }

    #[tokio::test]
    async fn gif_data_refuses_another_entry_without_download() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok(ITEMS), HttpReply::ok("x")]);
        assert_eq!(
            data(&g, &keys(), &t, MediaKind::Gif, 1, "other-slug-1")
                .await
                .err(),
            Some(MediaError::Malformed)
        );
        assert_eq!(t.calls(), 1);
        // The resolution went out: one call, counted.
        assert_eq!(g.uses(), vec![MediaUse::Shown]);
    }

    #[tokio::test]
    async fn gif_data_media_refusal_is_not_found_api_refusal_is_not_configured() {
        let g = FakeGate::on();
        for media in [401, 403, 404] {
            let t = FakeTransport::new([HttpReply::ok(ITEMS), HttpReply::status(media)]);
            assert_eq!(
                data(&g, &keys(), &t, MediaKind::Gif, 1, SLUG).await.err(),
                Some(MediaError::NotFound),
                "{media}"
            );
            assert_eq!(t.calls(), 2);
        }
        for api in [401, 403] {
            let t = FakeTransport::new([HttpReply::status(api)]);
            assert_eq!(
                data(&g, &keys(), &t, MediaKind::Gif, 1, SLUG).await.err(),
                Some(MediaError::NotConfigured),
                "{api}"
            );
            assert_eq!(t.calls(), 1);
        }
        // Every attempt sent a request: one GIF call each, whatever came back.
        assert_eq!(g.uses(), vec![MediaUse::Shown; 5]);
    }

    #[tokio::test]
    async fn gif_search_counts_usage() {
        let g = FakeGate::on();
        let t = FakeTransport::new([
            HttpReply::ok(SEARCH),
            HttpReply::ok(TRENDING),
            HttpReply::status(500),
        ]);
        let page = search(&g, &keys(), &t, MediaKind::Gif, "hi", 1)
            .await
            .unwrap();
        assert!(!page.slots.is_empty());
        assert_eq!(g.uses(), vec![MediaUse::Search]);
        // Trending is a call to the provider too, counted as a search; a
        // failed search went out as well, so it counts: Transparency shows
        // every request sent (spec GIF §6.7).
        trending(&g, &keys(), &t, MediaKind::Gif, 1).await.unwrap();
        assert_eq!(g.uses(), vec![MediaUse::Search, MediaUse::Search]);
        assert_eq!(
            search(&g, &keys(), &t, MediaKind::Gif, "hi", 1).await.err(),
            Some(MediaError::Unreachable)
        );
        assert_eq!(g.uses(), vec![MediaUse::Search; 3]);
    }

    const PREVIEW: &str = "https://static.klipy.com/ii/abc/preview.mp4";

    #[tokio::test]
    async fn gif_preview_fetches_and_counts() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok("MP4")]);
        assert_eq!(
            preview(&g, &t, MediaKind::Gif, PREVIEW).await.unwrap(),
            b"MP4".to_vec()
        );
        assert_eq!(t.urls()[0].as_str(), PREVIEW);
        assert_eq!(g.checks(), 1);
        assert_eq!(g.uses(), vec![MediaUse::Preview]);
    }

    /// GIFs turned off (by sync, in Settings) while the picker is open:
    /// the next preview sends nothing.
    #[tokio::test]
    async fn gif_preview_refused_without_consent() {
        let g = FakeGate::new(1);
        let t = FakeTransport::new([HttpReply::ok("MP4"), HttpReply::ok("MP4")]);
        preview(&g, &t, MediaKind::Gif, PREVIEW).await.unwrap();
        assert_eq!(
            preview(&g, &t, MediaKind::Gif, PREVIEW).await.err(),
            Some(MediaError::NotEnabled)
        );
        assert_eq!(t.calls(), 1);
        assert_eq!(g.uses(), vec![MediaUse::Preview]);
    }

    #[tokio::test]
    async fn gif_preview_refuses_other_urls_without_call() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok("MP4")]);
        for bad in [
            "",
            "not a url",
            "http://static.klipy.com/a.mp4",
            "https://static.klipy.com:8443/a.mp4",
            "https://user@static.klipy.com/a.mp4",
            "https://static.klipy.com.evil.net/a.mp4",
            "https://cdn.example.com/a.mp4",
            // The API host is the provider's, but never a preview's.
            "https://api.klipy.com/a.mp4",
            "https://api.klipy.com/api/v1/KEY/gifs/trending",
        ] {
            assert_eq!(
                preview(&g, &t, MediaKind::Gif, bad).await.err(),
                Some(MediaError::Malformed),
                "{bad}"
            );
        }
        assert_eq!(t.calls(), 0);
        assert_eq!(g.checks(), 0);
    }

    #[tokio::test]
    async fn gif_preview_failure_is_counted() {
        let g = FakeGate::on();
        for (status, want) in [
            (403, MediaError::NotFound),
            (404, MediaError::NotFound),
            (500, MediaError::Unreachable),
        ] {
            let t = FakeTransport::new([HttpReply::status(status)]);
            assert_eq!(
                preview(&g, &t, MediaKind::Gif, PREVIEW).await.err(),
                Some(want),
                "{status}"
            );
        }
        assert_eq!(g.uses(), vec![MediaUse::Preview; 3]);
    }

    /// A transport that fails every request with its error.
    struct Fails(MediaError);

    impl MediaTransport for Fails {
        async fn get(&self, _url: &Url, _max: usize) -> Result<Vec<u8>, MediaError> {
            Err(self.0)
        }
    }

    /// Offline, nothing left the phone: nothing counts. Any other failure
    /// may follow a request that reached the provider: it counts.
    #[tokio::test]
    async fn gif_offline_is_not_counted() {
        let g = FakeGate::on();
        let off = Fails(MediaError::Offline);
        assert_eq!(
            search(&g, &keys(), &off, MediaKind::Gif, "hi", 1)
                .await
                .err(),
            Some(MediaError::Offline)
        );
        assert_eq!(
            trending(&g, &keys(), &off, MediaKind::Gif, 1).await.err(),
            Some(MediaError::Offline)
        );
        assert_eq!(
            data(&g, &keys(), &off, MediaKind::Gif, 1, SLUG).await.err(),
            Some(MediaError::Offline)
        );
        assert_eq!(
            preview(&g, &off, MediaKind::Gif, PREVIEW).await.err(),
            Some(MediaError::Offline)
        );
        assert!(g.uses().is_empty());
        let lost = Fails(MediaError::Unreachable);
        search(&g, &keys(), &lost, MediaKind::Gif, "hi", 1)
            .await
            .unwrap_err();
        preview(&g, &lost, MediaKind::Gif, PREVIEW)
            .await
            .unwrap_err();
        assert_eq!(g.uses(), vec![MediaUse::Search, MediaUse::Preview]);
    }

    /// A URL the transport would refuse is refused before it: nothing is
    /// sent, nothing counts. A `Malformed` reply (a request sent) counts.
    #[tokio::test]
    async fn gif_refused_url_is_not_counted_malformed_reply_is() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::status(400)]);
        for bad in [
            "https://cdn.example.com/a.mp4",
            "http://api.klipy.com/api/v1/KEY/gifs/trending",
        ] {
            let url = Url::parse(bad).unwrap();
            assert_eq!(
                sent_get(&g, &t, 1, &url, MediaUse::Search).await.err(),
                Some(MediaError::Malformed),
                "{bad}"
            );
        }
        assert_eq!(t.calls(), 0);
        assert!(g.uses().is_empty());
        assert_eq!(
            search(&g, &keys(), &t, MediaKind::Gif, "hi", 1).await.err(),
            Some(MediaError::Malformed)
        );
        assert_eq!(t.calls(), 1);
        assert_eq!(g.uses(), vec![MediaUse::Search]);
    }

    #[test]
    fn every_provider_id_has_its_provider() {
        let id = MediaProviderId::Klipy;
        assert_eq!(provider(id).id(), id);
        for kind in [
            MediaKind::Gif,
            MediaKind::Sticker,
            MediaKind::Clip,
            MediaKind::Meme,
        ] {
            assert_eq!(active_provider(kind), MediaProviderId::Klipy);
        }
    }

    #[test]
    fn media_keys_debug_hides_the_key() {
        assert!(!format!("{:?}", keys()).contains("KEY"));
    }

    /// A second provider serving stickers only, on its own hosts.
    struct FakeStickers;

    impl MediaProvider for FakeStickers {
        fn id(&self) -> MediaProviderId {
            // The id enum only knows Klipy; the table gives the number.
            MediaProviderId::Klipy
        }
        fn name(&self) -> &'static str {
            "Fake"
        }
        fn warning_version(&self) -> u16 {
            2
        }
        fn privacy_url(&self) -> &'static str {
            "https://fake.example/privacy"
        }
        fn hosts(&self) -> &'static [&'static str] {
            &["api.fake.example", "static.fake.example"]
        }
        fn media_hosts(&self) -> &'static [&'static str] {
            &["static.fake.example"]
        }
        fn kinds(&self) -> &'static [MediaKind] {
            &[MediaKind::Sticker]
        }
        fn validate_id(&self, _: MediaKind, _: &str) -> bool {
            true
        }
        fn search_url(&self, _: MediaKind, _: &str, _: &str, _: u32) -> Url {
            Url::parse("https://api.fake.example/x").unwrap()
        }
        fn trending_url(&self, _: MediaKind, _: &str, _: u32) -> Url {
            Url::parse("https://api.fake.example/x").unwrap()
        }
        fn resolve_url(&self, _: MediaKind, _: &str, _: &str) -> Url {
            Url::parse("https://api.fake.example/x").unwrap()
        }
        fn parse_page(&self, _: MediaKind, _: &[u8]) -> Result<MediaPage, MediaError> {
            Ok(MediaPage {
                slots: Vec::new(),
                next: None,
            })
        }
        fn parse_item(&self, _: MediaKind, _: &[u8]) -> Result<MediaItem, MediaError> {
            Err(MediaError::Malformed)
        }
    }

    const FAKE_PREVIEW: &str = "https://static.fake.example/s.webp";

    /// Klipy for everything but stickers, which go to provider 2 (the
    /// fake) unless `all_fake`, which sends every kind there.
    fn table(all_fake: bool) -> Table<'static> {
        let mut t = Table::live();
        t.routes.push(Route {
            number: 2,
            provider: &FakeStickers,
        });
        t.active = if all_fake {
            &|_| 2
        } else {
            &|kind| if kind == MediaKind::Sticker { 2 } else { 1 }
        };
        t
    }

    #[tokio::test]
    async fn unserved_kind_is_refused_without_request() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok(SEARCH)]);
        let table = table(true);
        assert_eq!(
            search_in(&table, &g, &keys(), &t, MediaKind::Gif, "hi", 1)
                .await
                .err(),
            Some(MediaError::Unsupported)
        );
        assert_eq!(
            trending_in(&table, &g, &keys(), &t, MediaKind::Gif, 1)
                .await
                .err(),
            Some(MediaError::Unsupported)
        );
        assert_eq!(
            data_in(&table, &g, &keys(), &t, MediaKind::Gif, 2, "x")
                .await
                .err(),
            Some(MediaError::Unsupported)
        );
        assert_eq!(
            preview_in(&table, &g, &t, MediaKind::Gif, FAKE_PREVIEW)
                .await
                .err(),
            Some(MediaError::Unsupported)
        );
        // Klipy does not serve stickers yet either: refused the same way.
        assert_eq!(
            search(&g, &keys(), &t, MediaKind::Sticker, "hi", 1)
                .await
                .err(),
            Some(MediaError::Unsupported)
        );
        assert_eq!(t.calls(), 0);
        assert_eq!(g.checks(), 0);
        assert!(g.uses().is_empty());
    }

    /// Klipy turned on, the second provider not: a sticker search goes to
    /// the second one and is refused before any request.
    #[tokio::test]
    async fn consent_is_per_provider() {
        let g = FakeGate::only(&[1]);
        let t = FakeTransport::new([HttpReply::ok(SEARCH)]);
        let table = table(false);
        assert_eq!(
            search_in(&table, &g, &keys(), &t, MediaKind::Sticker, "hi", 1)
                .await
                .err(),
            Some(MediaError::NotEnabled)
        );
        assert_eq!(t.calls(), 0);
        // Gifs still go to Klipy, which is on.
        search_in(&table, &g, &keys(), &t, MediaKind::Gif, "hi", 1)
            .await
            .unwrap();
        assert_eq!(t.calls(), 1);
        assert_eq!(g.uses_of(1), vec![MediaUse::Search]);
        assert!(g.uses_of(2).is_empty());
    }

    /// The preview is checked and counted for the provider that owns the
    /// URL's host, whatever the active provider of the kind.
    #[tokio::test]
    async fn preview_counts_to_the_provider_of_the_host() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok("WEBP")]);
        let table = table(false);
        let r = preview_in(&table, &g, &t, MediaKind::Sticker, FAKE_PREVIEW).await;
        assert_eq!(r.unwrap(), b"WEBP".to_vec());
        assert_eq!(g.uses_of(2), vec![MediaUse::Preview]);
        assert!(g.uses_of(1).is_empty());
        // Klipy's host: counted to provider 1.
        let t = FakeTransport::new([HttpReply::ok("MP4")]);
        preview_in(&table, &g, &t, MediaKind::Gif, PREVIEW)
            .await
            .unwrap();
        assert_eq!(g.uses_of(1), vec![MediaUse::Preview]);
        assert_eq!(g.uses_of(2), vec![MediaUse::Preview]);
    }

    /// Every kind's active provider is 2, yet a preview on a Klipy host is
    /// checked and counted to Klipy: the host's owner, not the active one.
    #[tokio::test]
    async fn preview_host_owner_wins_over_active_provider() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok("MP4")]);
        let table = table(true);
        preview_in(&table, &g, &t, MediaKind::Gif, PREVIEW)
            .await
            .unwrap();
        assert_eq!(g.uses_of(1), vec![MediaUse::Preview]);
        assert!(g.uses_of(2).is_empty());
    }

    /// Under two providers, the second one's API host and a host of its
    /// domain outside its media hosts are never fetched as previews.
    #[tokio::test]
    async fn preview_off_media_host_is_refused_with_two_providers() {
        let g = FakeGate::on();
        let t = FakeTransport::new([HttpReply::ok("WEBP")]);
        let table = table(false);
        for bad in [
            "https://api.fake.example/s.webp",
            "https://other.fake.example/s.webp",
        ] {
            assert_eq!(
                preview_in(&table, &g, &t, MediaKind::Sticker, bad)
                    .await
                    .err(),
                Some(MediaError::Malformed),
                "{bad}"
            );
        }
        assert_eq!(t.calls(), 0);
        assert_eq!(g.checks(), 0);
        assert!(g.uses().is_empty());
    }
}
