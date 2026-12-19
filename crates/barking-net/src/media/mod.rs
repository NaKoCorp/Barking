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
    /// No connection to the provider could be opened: its name did not
    /// resolve, or its address refused or never answered. Nothing reached
    /// it. Shown as `Unreachable`; not counted in Transparency.
    #[error("media provider not connected")]
    NotConnected,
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

/// The provider used for search and trending of each kind; `None` for an
/// attachment kind, which no provider serves. Changing the provider of a
/// kind is done here only.
#[must_use]
pub fn active_provider(kind: MediaKind) -> Option<MediaProviderId> {
    match kind {
        MediaKind::Gif | MediaKind::Sticker | MediaKind::Clip | MediaKind::Meme => {
            Some(MediaProviderId::Klipy)
        }
        MediaKind::Photo | MediaKind::Video | MediaKind::Voice | MediaKind::File => None,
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
    active: &'a dyn Fn(MediaKind) -> Option<u8>,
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
            active: &|kind| active_provider(kind).map(MediaProviderId::as_u8),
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
        let route = (self.active)(kind)
            .and_then(|number| self.route(number))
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

/// `GET url` through `t`, counting `use_` for the `route`'s provider for every request
/// sent to it, whatever its reply: Transparency shows every request sent
/// (a media shown counts once, its resolution and download together). Not
/// counted when nothing reached the provider: a URL the transport would
/// refuse (checked here first against the route's own provider, so that a
/// refusal is told apart from a `Malformed` reply), `Offline` or
/// `NotConnected`.
async fn sent_get(
    g: &impl MediaGate,
    t: &impl MediaTransport,
    route: Route<'_>,
    url: &Url,
    use_: MediaUse,
) -> Result<Vec<u8>, MediaError> {
    if !url_allowed(route.provider, url) {
        return Err(MediaError::Malformed);
    }
    let body = t.get(url, MAX_MEDIA_BYTES).await;
    if !matches!(body, Err(MediaError::Offline | MediaError::NotConnected)) {
        g.record(route.number, use_);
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
    let body = sent_get(g, t, route, &url, MediaUse::Search).await?;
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
    let body = sent_get(g, t, route, &url, MediaUse::Search).await?;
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
    let body = sent_get(g, t, route, &resolve, MediaUse::Shown).await?;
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
    let body = sent_get(g, t, route, &url, MediaUse::Preview).await;
    body.map_err(|e| match e {
        MediaError::NotConfigured => MediaError::NotFound,
        e => e,
    })
}

#[cfg(test)]
mod tests;
