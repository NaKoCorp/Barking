//! Klipy (<https://docs.klipy.com>), the media provider for GIFs, stickers,
//! clips and memes. The shapes below were read on the live API on
//! 2026-12-02 (spec section 5.2).
//!
//! JSON fields read:
//! - envelope: `result` (must not be `false`), `data.data[]` (entries),
//!   `data.current_page` and `data.has_next` (pages only);
//! - every entry: `slug` (identifier), `title`, `type` (`gif`, `sticker`,
//!   `clip`, `static_meme`: the kind's own), `tags[]` (strings, cleaned by
//!   [`clean_tags`]);
//! - GIFs: `file.<size>.mp4.{url,width,height}`, size `md` (else `hd`, `sm`,
//!   `xs`) sent and shown, `sm` (else `xs`, `md`, `hd`) in the picker;
//! - stickers and memes: the same with `webp` instead of `mp4`;
//! - clips: `file.mp4`, a URL (sent, shown and used as the preview), with
//!   its size in `file_meta.mp4.{width,height}`; one size only;
//! - author: none seen, so `MediaItem::author` stays `None`.
//!
//! An entry without a usable rendition is not dropped (Klipy's terms forbid
//! removing results): it becomes a [`MediaSlot::Unavailable`], with the size
//! the entry gives or 1x1. A media URL outside Klipy's hosts is `Malformed`.

use std::collections::BTreeMap;

use barking_core::media::{MAX_MEDIA_ID_LEN, MediaKind, MediaProviderId};
use serde::Deserialize;
use url::Url;

use super::{
    MAX_TAG_LEN, MAX_TAGS, MediaError, MediaFormat, MediaItem, MediaPage, MediaProvider,
    MediaResult, MediaSlot, media_url_allowed,
};

/// API root; the key is the next path segment.
const API_BASE: &str = "https://api.klipy.com/api/v1/";
const HOSTS: &[&str] = &[
    "api.klipy.com",
    "static.klipy.com",
    "static1.klipy.com",
    "static2.klipy.com",
];
/// Version of the warning text (spec §9.2).
const WARNING_VERSION: u16 = 2;
/// Klipy's privacy policy (read 2026-11-27).
const PRIVACY_URL: &str = "https://klipy.com/support/privacy-policy";
/// Results per page (Klipy accepts 8 to 50).
const PER_PAGE: &str = "24";
/// Only GIFs are asked for MP4 (the other kinds have no such file).
const FORMAT_FILTER: &str = "mp4";
const CONTENT_FILTER: &str = "medium";
/// Rendition sent and shown, by preference.
const MAIN_SIZES: [&str; 4] = ["md", "hd", "sm", "xs"];
/// Rendition for the picker grid, by preference.
const PREVIEW_SIZES: [&str; 4] = ["sm", "xs", "md", "hd"];

struct Klipy;

static KLIPY: Klipy = Klipy;

/// The Klipy provider.
#[must_use]
pub fn klipy() -> &'static dyn MediaProvider {
    &KLIPY
}

#[derive(Deserialize)]
struct Envelope {
    result: Option<bool>,
    data: Option<Data>,
}

#[derive(Deserialize)]
struct Data {
    data: Option<Vec<serde_json::Value>>,
    current_page: Option<u32>,
    has_next: Option<bool>,
}

/// What every entry shares.
#[derive(Deserialize)]
struct Head {
    slug: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    /// Anything: only its strings are kept.
    #[serde(default)]
    tags: Option<Vec<serde_json::Value>>,
}

/// A GIF, sticker or meme: `file.<size>.<format>`.
#[derive(Deserialize)]
struct SizedEntry {
    #[serde(flatten)]
    head: Head,
    #[serde(default)]
    file: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
}

#[derive(Deserialize)]
struct Rendition {
    url: String,
    width: u64,
    height: u64,
}

/// A clip: direct URLs, sizes aside.
#[derive(Deserialize)]
struct ClipEntry {
    #[serde(flatten)]
    head: Head,
    #[serde(default)]
    file: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    file_meta: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct Dimensions {
    width: u64,
    height: u64,
}

/// An entry reduced to what the client keeps.
struct Parsed {
    id: String,
    title: String,
    tags: Vec<String>,
    /// Sent and shown.
    url: Url,
    format: MediaFormat,
    width: u16,
    height: u16,
    preview: Url,
    preview_format: MediaFormat,
}

/// What an entry gives.
enum Read {
    Usable(Box<Parsed>),
    /// No usable rendition; the size the entry gives, if any.
    Unusable(Option<(u16, u16)>),
}

/// The `type`, segment and file format of a kind.
struct Shape {
    segment: &'static str,
    entry_type: &'static str,
    /// Format of the sized renditions (unused by clips).
    format: MediaFormat,
    ext: &'static str,
}

/// How Klipy serves `kind`; `None` for a kind it does not serve (an
/// attachment), which the provider table refuses before any request.
fn shape(kind: MediaKind) -> Option<Shape> {
    let (segment, entry_type, format, ext) = match kind {
        MediaKind::Gif => ("gifs", "gif", MediaFormat::Mp4, "mp4"),
        MediaKind::Sticker => ("stickers", "sticker", MediaFormat::Webp, "webp"),
        MediaKind::Clip => ("clips", "clip", MediaFormat::Mp4, "mp4"),
        MediaKind::Meme => ("static-memes", "static_meme", MediaFormat::Webp, "webp"),
        MediaKind::Photo | MediaKind::Video | MediaKind::Voice | MediaKind::File => return None,
    };
    Some(Shape {
        segment,
        entry_type,
        format,
        ext,
    })
}

impl Klipy {
    fn api_url(kind: MediaKind, key: &str, endpoint: &str) -> Url {
        let mut url = Url::parse(API_BASE).expect("static URL");
        url.path_segments_mut()
            .expect("https URL has a path")
            .pop_if_empty()
            .push(key)
            // Never built for an unserved kind: the table refuses it first.
            .push(shape(kind).map_or("", |s| s.segment))
            .push(endpoint);
        url
    }

    fn list_url(kind: MediaKind, key: &str, endpoint: &str, query: Option<&str>, page: u32) -> Url {
        let mut url = Self::api_url(kind, key, endpoint);
        {
            let mut pairs = url.query_pairs_mut();
            if let Some(q) = query {
                pairs.append_pair("q", q);
            }
            pairs
                .append_pair("page", &page.max(1).to_string())
                .append_pair("per_page", PER_PAGE);
            if kind == MediaKind::Gif {
                pairs.append_pair("format_filter", FORMAT_FILTER);
            }
            pairs.append_pair("content_filter", CONTENT_FILTER);
        }
        url
    }

    /// Entries of a response; `Malformed` for anything but a successful
    /// envelope with an entry list.
    fn envelope(body: &[u8]) -> Result<Data, MediaError> {
        let env: Envelope = serde_json::from_slice(body).map_err(|_| MediaError::Malformed)?;
        if env.result == Some(false) {
            return Err(MediaError::Malformed);
        }
        let data = env.data.ok_or(MediaError::Malformed)?;
        if data.data.is_none() {
            return Err(MediaError::Malformed);
        }
        Ok(data)
    }

    /// An entry of `kind`: usable, or unusable (wrong type, bad identifier,
    /// no expected rendition or size); `Malformed` for a media URL outside
    /// the provider's hosts, which is never kept as an unusable entry.
    fn entry(&self, kind: MediaKind, value: serde_json::Value) -> Result<Read, MediaError> {
        if kind == MediaKind::Clip {
            self.clip_entry(value)
        } else {
            self.sized_entry(kind, value)
        }
    }

    /// Whether the head is one this client uses for `kind`.
    fn head_ok(&self, kind: MediaKind, head: &Head) -> bool {
        head.kind
            .as_deref()
            .is_none_or(|t| shape(kind).is_some_and(|s| t == s.entry_type))
            && self.validate_id(kind, &head.slug)
    }

    fn sized_entry(&self, kind: MediaKind, value: serde_json::Value) -> Result<Read, MediaError> {
        let Ok(entry) = serde_json::from_value::<SizedEntry>(value) else {
            return Ok(Read::Unusable(None));
        };
        let Some(shape) = shape(kind) else {
            return Ok(Read::Unusable(None));
        };
        let ext = shape.ext;
        let own_size = MAIN_SIZES
            .iter()
            .filter_map(|size| entry.file.get(*size))
            .flat_map(BTreeMap::values)
            .find_map(|v| {
                let r: Rendition = serde_json::from_value(v.clone()).ok()?;
                Some((dimension(r.width)?, dimension(r.height)?))
            });
        let (Some(main), Some(preview)) = (
            Self::rendition(&entry, &MAIN_SIZES, ext),
            Self::rendition(&entry, &PREVIEW_SIZES, ext),
        ) else {
            return Ok(Read::Unusable(own_size));
        };
        // Hosts first: an off-host URL is refused even in an entry that is
        // otherwise unusable (wrong type, bad identifier).
        let url = self.media_url(&main.url)?;
        let preview = self.media_url(&preview.url)?;
        if !self.head_ok(kind, &entry.head) {
            return Ok(Read::Unusable(own_size));
        }
        let (Some(width), Some(height)) = (dimension(main.width), dimension(main.height)) else {
            return Ok(Read::Unusable(own_size));
        };
        let format = shape.format;
        Ok(Read::Usable(Box::new(Parsed {
            id: entry.head.slug,
            title: entry.head.title.unwrap_or_default(),
            tags: clean_tags(entry.head.tags.unwrap_or_default()),
            url,
            format,
            width,
            height,
            preview,
            preview_format: format,
        })))
    }

    fn clip_entry(&self, value: serde_json::Value) -> Result<Read, MediaError> {
        let Ok(entry) = serde_json::from_value::<ClipEntry>(value) else {
            return Ok(Read::Unusable(None));
        };
        let size = entry
            .file_meta
            .get("mp4")
            .and_then(|v| serde_json::from_value::<Dimensions>(v.clone()).ok())
            .and_then(|d| Some((dimension(d.width)?, dimension(d.height)?)));
        let (Some(serde_json::Value::String(raw)), Some((width, height))) =
            (entry.file.get("mp4"), size)
        else {
            return Ok(Read::Unusable(size));
        };
        let url = self.media_url(raw)?;
        if !self.head_ok(MediaKind::Clip, &entry.head) {
            return Ok(Read::Unusable(size));
        }
        Ok(Read::Usable(Box::new(Parsed {
            id: entry.head.slug,
            title: entry.head.title.unwrap_or_default(),
            tags: clean_tags(entry.head.tags.unwrap_or_default()),
            preview: url.clone(),
            url,
            format: MediaFormat::Mp4,
            width,
            height,
            preview_format: MediaFormat::Mp4,
        })))
    }

    /// The `ext` file of the first size present; a broken one makes the
    /// entry unusable rather than falling back to another size.
    fn rendition(entry: &SizedEntry, sizes: &[&str], ext: &str) -> Option<Rendition> {
        let file = sizes
            .iter()
            .find_map(|size| entry.file.get(*size)?.get(ext))?;
        serde_json::from_value(file.clone()).ok()
    }

    fn media_url(&self, raw: &str) -> Result<Url, MediaError> {
        let url = Url::parse(raw).map_err(|_| MediaError::Malformed)?;
        if media_url_allowed(self, &url) {
            Ok(url)
        } else {
            Err(MediaError::Malformed)
        }
    }
}

/// The tags shown: strings only, trimmed, without control characters,
/// blanks, repeats or ones longer than [`MAX_TAG_LEN`], the first
/// [`MAX_TAGS`] in the provider's order.
fn clean_tags(raw: Vec<serde_json::Value>) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for value in raw {
        let serde_json::Value::String(tag) = value else {
            continue;
        };
        let tag = tag.trim();
        if tag.is_empty()
            || tag.len() > MAX_TAG_LEN
            || tag.chars().any(char::is_control)
            || tags.iter().any(|t| t == tag)
        {
            continue;
        }
        tags.push(tag.to_owned());
        if tags.len() == MAX_TAGS {
            break;
        }
    }
    tags
}

/// A usable dimension: 1 to `u16::MAX`.
fn dimension(value: u64) -> Option<u16> {
    u16::try_from(value).ok().filter(|v| *v > 0)
}

impl MediaProvider for Klipy {
    fn id(&self) -> MediaProviderId {
        MediaProviderId::Klipy
    }

    fn name(&self) -> &'static str {
        MediaProviderId::Klipy.name()
    }

    fn hosts(&self) -> &'static [&'static str] {
        HOSTS
    }

    fn media_hosts(&self) -> &'static [&'static str] {
        &HOSTS[1..]
    }

    fn warning_version(&self) -> u16 {
        WARNING_VERSION
    }

    fn privacy_url(&self) -> &'static str {
        PRIVACY_URL
    }

    /// A Klipy slug: `[A-Za-z0-9-]{1,64}` (live slugs end in a mixed-case
    /// suffix, such as `in-trouble-2--kaF3xgkjS`).
    fn validate_id(&self, kind: MediaKind, id: &str) -> bool {
        self.kinds().contains(&kind)
            && (1..=MAX_MEDIA_ID_LEN).contains(&id.len())
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }

    /// The items endpoint answers a search slug, `name--suffix`, with the
    /// bare `name` (seen live on 2026-12-02).
    fn same_item(&self, asked: &str, answered: &str) -> bool {
        asked == answered
            || (!answered.is_empty()
                && asked
                    .strip_prefix(answered)
                    .and_then(|rest| rest.strip_prefix("--"))
                    .is_some_and(|suffix| !suffix.is_empty()))
    }

    fn kinds(&self) -> &'static [MediaKind] {
        &[
            MediaKind::Gif,
            MediaKind::Sticker,
            MediaKind::Clip,
            MediaKind::Meme,
        ]
    }

    fn search_url(&self, kind: MediaKind, key: &str, query: &str, page: u32) -> Url {
        Self::list_url(kind, key, "search", Some(query), page)
    }

    fn trending_url(&self, kind: MediaKind, key: &str, page: u32) -> Url {
        Self::list_url(kind, key, "trending", None, page)
    }

    fn resolve_url(&self, kind: MediaKind, key: &str, id: &str) -> Url {
        let mut url = Self::api_url(kind, key, "items");
        url.query_pairs_mut().append_pair("slugs", id);
        url
    }

    fn parse_page(&self, kind: MediaKind, body: &[u8]) -> Result<MediaPage, MediaError> {
        let data = Self::envelope(body)?;
        let mut slots = Vec::new();
        for value in data.data.unwrap_or_default() {
            slots.push(match self.entry(kind, value)? {
                Read::Usable(p) => MediaSlot::Item(MediaResult {
                    provider: MediaProviderId::Klipy.as_u8(),
                    kind,
                    id: p.id,
                    width: p.width,
                    height: p.height,
                    title: p.title,
                    tags: p.tags,
                    format: p.format,
                    preview_url: p.preview,
                    preview_format: p.preview_format,
                }),
                Read::Unusable(size) => {
                    let (width, height) = size.unwrap_or((1, 1));
                    MediaSlot::Unavailable { width, height }
                }
            });
        }
        let next = match (data.has_next, data.current_page) {
            (Some(true), Some(page)) => page.checked_add(1),
            _ => None,
        };
        Ok(MediaPage { slots, next })
    }

    fn parse_item(&self, kind: MediaKind, body: &[u8]) -> Result<MediaItem, MediaError> {
        let data = Self::envelope(body)?;
        let first = data
            .data
            .unwrap_or_default()
            .into_iter()
            .next()
            .ok_or(MediaError::NotFound)?;
        let Read::Usable(p) = self.entry(kind, first)? else {
            return Err(MediaError::Malformed);
        };
        Ok(MediaItem {
            id: p.id,
            url: p.url,
            format: p.format,
            width: p.width,
            height: p.height,
            title: p.title,
            author: None,
            tags: p.tags,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::media::{HttpsTransport, MAX_MEDIA_BYTES, MediaTransport, url_allowed};

    const SEARCH: &[u8] = include_bytes!("../../tests/fixtures/klipy/search.json");
    const TRENDING: &[u8] = include_bytes!("../../tests/fixtures/klipy/trending.json");
    const ITEMS: &[u8] = include_bytes!("../../tests/fixtures/klipy/items.json");
    const ITEMS_EMPTY: &[u8] = include_bytes!("../../tests/fixtures/klipy/items_empty.json");
    const GIFS: &[u8] = include_bytes!("../../tests/fixtures/klipy/gifs-trending.json");
    const GIFS_ITEMS: &[u8] = include_bytes!("../../tests/fixtures/klipy/gifs-items.json");
    const STICKERS: &[u8] = include_bytes!("../../tests/fixtures/klipy/stickers-trending.json");
    const STICKERS_ITEMS: &[u8] = include_bytes!("../../tests/fixtures/klipy/stickers-items.json");
    const CLIPS: &[u8] = include_bytes!("../../tests/fixtures/klipy/clips-trending.json");
    const CLIPS_ITEMS: &[u8] = include_bytes!("../../tests/fixtures/klipy/clips-items.json");
    const MEMES: &[u8] = include_bytes!("../../tests/fixtures/klipy/static-memes-trending.json");
    const MEMES_ITEMS: &[u8] = include_bytes!("../../tests/fixtures/klipy/static-memes-items.json");

    const KINDS: [MediaKind; 4] = [
        MediaKind::Gif,
        MediaKind::Sticker,
        MediaKind::Clip,
        MediaKind::Meme,
    ];

    /// The (page, item) live captures of a kind.
    fn fixtures(kind: MediaKind) -> (&'static [u8], &'static [u8]) {
        match kind {
            MediaKind::Gif => (GIFS, GIFS_ITEMS),
            MediaKind::Sticker => (STICKERS, STICKERS_ITEMS),
            MediaKind::Clip => (CLIPS, CLIPS_ITEMS),
            MediaKind::Meme => (MEMES, MEMES_ITEMS),
            MediaKind::Photo | MediaKind::Video | MediaKind::Voice | MediaKind::File => {
                panic!("Klipy serves no {kind:?}")
            }
        }
    }

    /// The result in slot `i`, which must be usable.
    fn item(page: &MediaPage, i: usize) -> &MediaResult {
        match &page.slots[i] {
            MediaSlot::Item(r) => r,
            MediaSlot::Unavailable { .. } => panic!("slot {i} is unavailable"),
        }
    }

    fn keys(u: &Url) -> BTreeSet<String> {
        u.query_pairs().map(|(k, _)| k.into_owned()).collect()
    }

    fn pair(u: &Url, key: &str) -> Option<String> {
        u.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    }

    fn replace(body: &[u8], from: &str, to: &str) -> Vec<u8> {
        String::from_utf8(body.to_vec())
            .unwrap()
            .replace(from, to)
            .into_bytes()
    }

    #[test]
    fn klipy_search_url_has_only_allowed_params() {
        let u = klipy().search_url(MediaKind::Gif, "KEY", "happy dance", 2);
        assert_eq!(u.scheme(), "https");
        assert_eq!(u.host_str(), Some("api.klipy.com"));
        assert_eq!(u.port(), None);
        assert_eq!(u.path(), "/api/v1/KEY/gifs/search");
        let expected: BTreeSet<String> =
            ["content_filter", "format_filter", "page", "per_page", "q"]
                .map(String::from)
                .into();
        assert_eq!(keys(&u), expected);
        assert_eq!(pair(&u, "q").as_deref(), Some("happy dance"));
        assert_eq!(pair(&u, "page").as_deref(), Some("2"));
        assert_eq!(pair(&u, "per_page").as_deref(), Some("24"));
        assert_eq!(pair(&u, "format_filter").as_deref(), Some("mp4"));
        assert_eq!(pair(&u, "content_filter").as_deref(), Some("medium"));
        assert!(url_allowed(klipy(), &u));
    }

    #[test]
    fn klipy_trending_url_has_only_allowed_params() {
        let u = klipy().trending_url(MediaKind::Gif, "KEY", 1);
        assert_eq!(u.host_str(), Some("api.klipy.com"));
        assert_eq!(u.path(), "/api/v1/KEY/gifs/trending");
        let expected: BTreeSet<String> = ["content_filter", "format_filter", "page", "per_page"]
            .map(String::from)
            .into();
        assert_eq!(keys(&u), expected);
        assert!(url_allowed(klipy(), &u));
    }

    #[test]
    fn klipy_resolve_url_sends_only_slugs() {
        let u = klipy().resolve_url(MediaKind::Gif, "KEY", "hello-hi-662");
        assert_eq!(u.host_str(), Some("api.klipy.com"));
        assert_eq!(u.path(), "/api/v1/KEY/gifs/items");
        assert_eq!(keys(&u), BTreeSet::from(["slugs".to_string()]));
        assert_eq!(pair(&u, "slugs").as_deref(), Some("hello-hi-662"));
    }

    #[test]
    fn klipy_page_zero_is_page_one() {
        let u = klipy().trending_url(MediaKind::Gif, "KEY", 0);
        assert_eq!(pair(&u, "page").as_deref(), Some("1"));
    }

    #[test]
    fn klipy_key_stays_one_path_segment() {
        let u = klipy().search_url(MediaKind::Gif, "a/b?c#d", "x", 1);
        assert_eq!(u.path_segments().unwrap().count(), 5);
        assert!(u.path().ends_with("/gifs/search"));
        assert_eq!(u.fragment(), None);
        assert_eq!(keys(&u).len(), 5);
    }

    #[test]
    fn klipy_validate_id() {
        let p = klipy();
        assert!(p.validate_id(MediaKind::Gif, "hello-hi-662"));
        assert!(
            p.validate_id(MediaKind::Gif, "in-trouble-2--kaF3xgkjS"),
            "live slugs are mixed case"
        );
        assert!(p.validate_id(MediaKind::Gif, &"a".repeat(64)));
        for bad in ["", "a b", "a/b", "a_b", "é", &"a".repeat(65)] {
            assert!(!p.validate_id(MediaKind::Gif, bad), "{bad:?}");
        }
    }

    #[test]
    fn klipy_hosts() {
        assert_eq!(
            klipy().hosts(),
            &[
                "api.klipy.com",
                "static.klipy.com",
                "static1.klipy.com",
                "static2.klipy.com"
            ]
        );
        assert_eq!(
            klipy().media_hosts(),
            &["static.klipy.com", "static1.klipy.com", "static2.klipy.com"]
        );
        assert_eq!(klipy().id(), MediaProviderId::Klipy);
        assert!(klipy().warning_version() >= barking_core::media::MIN_MEDIA_WARNING_VERSION);
        assert!(klipy().privacy_url().starts_with("https://klipy.com/"));
        assert_eq!(klipy().name(), "Klipy");
    }

    #[test]
    fn klipy_parses_search_fixture() {
        let page = klipy().parse_page(MediaKind::Gif, SEARCH).unwrap();
        assert_eq!(page.next, Some(2));
        assert_eq!(page.slots.len(), 2);
        for i in 0..page.slots.len() {
            let r = item(&page, i);
            assert_eq!(r.provider, MediaProviderId::Klipy.as_u8());
            assert!(klipy().validate_id(MediaKind::Gif, &r.id));
            assert!(r.width > 0 && r.height > 0);
            assert!(url_allowed(klipy(), &r.preview_url));
        }
        let first = &item(&page, 0);
        assert_eq!(first.id, "hello-hi-662");
        assert_eq!(first.title, "Hello");
        // Size of the rendition `parse_item` resolves to (md), preview from sm.
        assert_eq!((first.width, first.height), (498, 498));
        assert!(first.preview_url.path().ends_with("/3c2Tqd1S.mp4"));
        assert_eq!(item(&page, 1).id, "happy-dance-cat-1k8");
        assert_eq!((item(&page, 1).width, item(&page, 1).height), (480, 270));
    }

    #[test]
    fn klipy_parses_trending_fixture() {
        let page = klipy().parse_page(MediaKind::Gif, TRENDING).unwrap();
        assert_eq!(page.slots.len(), 2);
        assert_eq!(item(&page, 0).id, "happy-dance-cat-1k8");
        assert_eq!(page.next, Some(2));
    }

    #[test]
    fn klipy_last_page_has_no_next() {
        let body = replace(SEARCH, "\"has_next\": true", "\"has_next\": false");
        assert_eq!(
            klipy().parse_page(MediaKind::Gif, &body).unwrap().next,
            None
        );
    }

    #[test]
    fn klipy_empty_page_is_empty() {
        let body = br#"{"result":true,"data":{"data":[],"current_page":1,"per_page":24,"has_next":false}}"#;
        let page = klipy().parse_page(MediaKind::Gif, body).unwrap();
        assert!(page.slots.is_empty());
        assert_eq!(page.next, None);
    }

    #[test]
    fn klipy_parses_item_fixture() {
        let item = klipy().parse_item(MediaKind::Gif, ITEMS).unwrap();
        assert!(url_allowed(klipy(), &item.url));
        assert!(item.url.path().ends_with("/V6da8Awi.mp4"));
        assert_eq!((item.width, item.height), (498, 498));
        assert_eq!(item.title, "Hello");
        // The documented response has no author field.
        assert_eq!(item.author, None);
    }

    /// Tags as Klipy gives them: trimmed, without blanks, repeats, controls
    /// or non-strings, at most `MAX_TAGS` of at most `MAX_TAG_LEN` bytes.
    #[test]
    fn klipy_reads_tags() {
        let body = String::from_utf8(SEARCH.to_vec()).unwrap().replacen(
            "\"tags\": []",
            &format!(
                r#""tags": ["hello", " wave ", "", "hello", 3, "a\u0007b", "{}", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "t9"]"#,
                "x".repeat(MAX_TAG_LEN + 1)
            ),
            1,
        );
        let page = klipy().parse_page(MediaKind::Gif, body.as_bytes()).unwrap();
        assert_eq!(
            item(&page, 0).tags,
            ["hello", "wave", "t1", "t2", "t3", "t4", "t5", "t6"]
        );
        assert_eq!(item(&page, 0).tags.len(), MAX_TAGS);
        assert!(item(&page, 1).tags.is_empty());
        let item = String::from_utf8(ITEMS.to_vec())
            .unwrap()
            .replace("\"tags\": []", r#""tags": ["hi"]"#);
        assert_eq!(
            klipy()
                .parse_item(MediaKind::Gif, item.as_bytes())
                .unwrap()
                .tags,
            ["hi"]
        );
        assert!(
            klipy()
                .parse_item(MediaKind::Gif, ITEMS)
                .unwrap()
                .tags
                .is_empty()
        );
    }

    /// The items endpoint answers a search slug (`name--suffix`) with the
    /// bare name: the same entry.
    #[test]
    fn klipy_same_item_ignores_the_search_suffix() {
        let p = klipy();
        assert!(p.same_item("hello-hi-662", "hello-hi-662"));
        assert!(p.same_item("in-trouble-2--kaF3xgkjS", "in-trouble-2"));
        assert!(!p.same_item("in-trouble-2--kaF3xgkjS", "in-trouble-3"));
        assert!(!p.same_item("in-trouble-2", "in-trouble-2--kaF3xgkjS"));
        assert!(!p.same_item("in-trouble-2--kaF3xgkjS", ""));
        assert!(!p.same_item("in-trouble-2--", "in-trouble-2"));
    }

    #[test]
    fn klipy_item_and_result_sizes_agree() {
        let page = klipy().parse_page(MediaKind::Gif, SEARCH).unwrap();
        let resolved = klipy().parse_item(MediaKind::Gif, ITEMS).unwrap();
        assert_eq!(
            (item(&page, 0).width, item(&page, 0).height),
            (resolved.width, resolved.height)
        );
    }

    #[test]
    fn klipy_empty_item_is_not_found() {
        assert_eq!(
            klipy().parse_item(MediaKind::Gif, ITEMS_EMPTY),
            Err(MediaError::NotFound)
        );
    }

    #[test]
    fn klipy_empty_200_is_malformed() {
        for body in [
            &b""[..],
            b"{}",
            b"null",
            b"[]",
            b"not json",
            br#"{"result":false}"#,
            br#"{"result":false,"data":{"data":[]}}"#,
            br#"{"result":true}"#,
            br#"{"result":true,"data":{}}"#,
        ] {
            assert_eq!(
                klipy().parse_page(MediaKind::Gif, body),
                Err(MediaError::Malformed),
                "{body:?}"
            );
            assert_eq!(
                klipy().parse_item(MediaKind::Gif, body),
                Err(MediaError::Malformed),
                "{body:?}"
            );
        }
    }

    #[test]
    fn klipy_media_url_off_host_is_refused() {
        for (from, to) in [
            ("https://static.klipy.com/", "https://cdn.example.com/"),
            ("https://static.klipy.com/", "http://static.klipy.com/"),
            (
                "https://static.klipy.com/",
                "https://static.klipy.com:8443/",
            ),
            (
                "https://static.klipy.com/",
                "https://user@static.klipy.com/",
            ),
            (
                "https://static.klipy.com/",
                "https://static.klipy.com.evil.net/",
            ),
            // The API host serves requests, never media.
            ("https://static.klipy.com/", "https://api.klipy.com/"),
        ] {
            let items = replace(ITEMS, from, to);
            assert_eq!(
                klipy().parse_item(MediaKind::Gif, &items),
                Err(MediaError::Malformed),
                "{to}"
            );
            let search = replace(SEARCH, from, to);
            assert_eq!(
                klipy().parse_page(MediaKind::Gif, &search),
                Err(MediaError::Malformed),
                "{to}"
            );
        }
    }

    #[test]
    fn klipy_other_static_hosts_are_accepted() {
        let items = replace(
            ITEMS,
            "https://static.klipy.com/",
            "https://static2.klipy.com/",
        );
        let item = klipy().parse_item(MediaKind::Gif, &items).unwrap();
        assert_eq!(item.url.host_str(), Some("static2.klipy.com"));
    }

    #[test]
    fn klipy_bad_item_fields_are_malformed() {
        for (from, to) in [
            ("\"hello-hi-662\"", "\"Hello Hi\""),
            ("\"width\": 498", "\"width\": 0"),
            ("\"height\": 498", "\"height\": 70000"),
            ("\"width\": 498", "\"width\": -1"),
        ] {
            let items = replace(ITEMS, from, to);
            assert_eq!(
                klipy().parse_item(MediaKind::Gif, &items),
                Err(MediaError::Malformed),
                "{to}"
            );
        }
    }

    /// An entry with no usable rendition keeps its slot: Klipy's terms
    /// forbid removing results (spec section 10).
    #[test]
    fn klipy_bad_page_entries_keep_their_slot() {
        let bad_slug = replace(SEARCH, "\"hello-hi-662\"", "\"Hello Hi\"");
        let page = klipy().parse_page(MediaKind::Gif, &bad_slug).unwrap();
        assert_eq!(page.slots.len(), 2);
        assert_eq!(
            page.slots[0],
            MediaSlot::Unavailable {
                width: 498,
                height: 498
            }
        );
        assert_eq!(item(&page, 1).id, "happy-dance-cat-1k8");
        let not_gif = replace(SEARCH, "\"type\": \"gif\"", "\"type\": \"ad\"");
        let page = klipy().parse_page(MediaKind::Gif, &not_gif).unwrap();
        assert_eq!(page.slots.len(), 2);
        assert!(
            page.slots
                .iter()
                .all(|s| matches!(s, MediaSlot::Unavailable { .. }))
        );
    }

    #[test]
    fn klipy_urls_per_kind() {
        for (kind, segment) in [
            (MediaKind::Gif, "gifs"),
            (MediaKind::Sticker, "stickers"),
            (MediaKind::Clip, "clips"),
            (MediaKind::Meme, "static-memes"),
        ] {
            let search = klipy().search_url(kind, "KEY", "hi", 1);
            let trending = klipy().trending_url(kind, "KEY", 1);
            let items = klipy().resolve_url(kind, "KEY", "some-slug");
            assert_eq!(search.path(), format!("/api/v1/KEY/{segment}/search"));
            assert_eq!(trending.path(), format!("/api/v1/KEY/{segment}/trending"));
            assert_eq!(items.path(), format!("/api/v1/KEY/{segment}/items"));
            for u in [&search, &trending] {
                // `format_filter` is for GIFs only.
                assert_eq!(
                    pair(u, "format_filter").as_deref(),
                    (kind == MediaKind::Gif).then_some("mp4"),
                    "{kind:?}"
                );
                assert_eq!(pair(u, "content_filter").as_deref(), Some("medium"));
                assert_eq!(pair(u, "per_page").as_deref(), Some("24"));
                assert!(!keys(u).contains("customer_id") && !keys(u).contains("locale"));
                assert!(url_allowed(klipy(), u));
            }
            assert_eq!(keys(&items), BTreeSet::from(["slugs".to_string()]));
        }
    }

    #[test]
    fn klipy_serves_the_four_kinds() {
        assert_eq!(klipy().kinds(), &KINDS);
        for kind in KINDS {
            assert!(klipy().validate_id(kind, "some-slug-1"), "{kind:?}");
        }
    }

    #[test]
    fn klipy_sticker_uses_webp_md_and_sm() {
        let page = klipy().parse_page(MediaKind::Sticker, STICKERS).unwrap();
        assert_eq!(page.slots.len(), 3);
        assert_eq!(page.next, Some(2));
        let first = item(&page, 0);
        assert_eq!(first.kind, MediaKind::Sticker);
        assert_eq!(first.id, "pokemon-good-night-sticker");
        assert_eq!(first.format, MediaFormat::Webp);
        assert_eq!(first.preview_format, MediaFormat::Webp);
        assert_eq!((first.width, first.height), (498, 498));
        assert!(first.preview_url.path().ends_with("/KVVDfo7S.webp"));
        let resolved = klipy()
            .parse_item(MediaKind::Sticker, STICKERS_ITEMS)
            .unwrap();
        assert_eq!(resolved.format, MediaFormat::Webp);
        assert!(resolved.url.path().ends_with("/oRRCBgrR.webp"));
        assert_eq!((resolved.width, resolved.height), (498, 498));
    }

    #[test]
    fn klipy_clip_reads_direct_urls_and_file_meta() {
        let page = klipy().parse_page(MediaKind::Clip, CLIPS).unwrap();
        assert_eq!(page.slots.len(), 3);
        let first = item(&page, 0);
        assert_eq!(first.kind, MediaKind::Clip);
        assert_eq!(first.id, "sleepy-jiminy-cricket");
        assert_eq!(first.format, MediaFormat::Mp4);
        assert_eq!((first.width, first.height), (637, 480));
        assert_eq!(first.preview_format, MediaFormat::Mp4);
        assert!(first.preview_url.path().ends_with("/lWoE8dZD.mp4"));
        let resolved = klipy().parse_item(MediaKind::Clip, CLIPS_ITEMS).unwrap();
        assert_eq!(resolved.url, first.preview_url);
        assert_eq!(resolved.format, MediaFormat::Mp4);
        assert_eq!((resolved.width, resolved.height), (637, 480));
    }

    #[test]
    fn klipy_meme_uses_static_memes_webp() {
        let page = klipy().parse_page(MediaKind::Meme, MEMES).unwrap();
        assert_eq!(page.slots.len(), 3);
        let first = item(&page, 0);
        assert_eq!(first.kind, MediaKind::Meme);
        assert_eq!(first.format, MediaFormat::Webp);
        assert_eq!(first.preview_format, MediaFormat::Webp);
        assert_eq!((first.width, first.height), (422, 360));
        assert!(
            first
                .preview_url
                .path()
                .ends_with("/IJ8rfRicITXdODpqpA9U.webp")
        );
        let resolved = klipy().parse_item(MediaKind::Meme, MEMES_ITEMS).unwrap();
        assert_eq!(resolved.format, MediaFormat::Webp);
        assert!(resolved.url.path().ends_with("/7H4rzte8MvMS5c.webp"));
        assert!(
            String::from_utf8_lossy(MEMES).contains("\"type\": \"static_meme\""),
            "fixture is a static meme"
        );
    }

    #[test]
    fn klipy_items_resolve_each_kind() {
        for kind in KINDS {
            let (_, items) = fixtures(kind);
            let item = klipy().parse_item(kind, items).unwrap();
            assert!(url_allowed(klipy(), &item.url), "{kind:?}");
            assert!(item.width > 0 && item.height > 0);
            assert!(klipy().validate_id(kind, &item.id));
        }
    }

    /// The entries of a fixture page, as JSON values.
    fn entries(body: &[u8]) -> Vec<serde_json::Value> {
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
        v["data"]["data"].as_array().unwrap().clone()
    }

    /// A page of `n` entries made from the first of `body`, with distinct
    /// slugs, `wreck` applied to the 12th (index 11).
    fn page_of(body: &[u8], n: usize, wreck: impl Fn(&mut serde_json::Value)) -> Vec<u8> {
        let base = entries(body).remove(0);
        let data: Vec<_> = (0..n)
            .map(|i| {
                let mut e = base.clone();
                e["slug"] = format!("entry-{i}").into();
                if i == 11 {
                    wreck(&mut e);
                }
                e
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({
            "result": true,
            "data": {"data": data, "current_page": 1, "per_page": 24, "has_next": true}
        }))
        .unwrap()
    }

    #[test]
    fn klipy_unusable_entry_keeps_its_slot() {
        let unavailable = |kind, body: &[u8]| {
            let page = klipy().parse_page(kind, body).unwrap();
            assert_eq!(page.slots.len(), 24, "{kind:?}");
            for (i, slot) in page.slots.iter().enumerate() {
                assert_eq!(
                    matches!(slot, MediaSlot::Unavailable { .. }),
                    i == 11,
                    "{kind:?} slot {i}"
                );
            }
            page.slots[11].clone()
        };
        // No expected rendition, but the entry gives a size.
        let no_webp = |e: &mut serde_json::Value| {
            for size in e["file"].as_object_mut().unwrap().values_mut() {
                size.as_object_mut().unwrap().remove("webp");
            }
        };
        assert_eq!(
            unavailable(MediaKind::Sticker, &page_of(STICKERS, 24, no_webp)),
            MediaSlot::Unavailable {
                width: 498,
                height: 498
            }
        );
        assert_eq!(
            unavailable(MediaKind::Meme, &page_of(MEMES, 24, no_webp)),
            MediaSlot::Unavailable {
                width: 422,
                height: 360
            }
        );
        // A clip without its MP4: the size comes from `file_meta`.
        assert_eq!(
            unavailable(
                MediaKind::Clip,
                &page_of(CLIPS, 24, |e| {
                    e["file"].as_object_mut().unwrap().remove("mp4");
                })
            ),
            MediaSlot::Unavailable {
                width: 637,
                height: 480
            }
        );
        // No size anywhere: square.
        let nothing = |e: &mut serde_json::Value| {
            e["file"] = serde_json::json!({});
        };
        for (kind, body) in [
            (MediaKind::Sticker, STICKERS),
            (MediaKind::Meme, MEMES),
            (MediaKind::Gif, SEARCH),
        ] {
            assert_eq!(
                unavailable(kind, &page_of(body, 24, nothing)),
                MediaSlot::Unavailable {
                    width: 1,
                    height: 1
                },
                "{kind:?}"
            );
        }
        // Wrong type, bad slug, and an entry that is not even an object.
        assert_eq!(
            unavailable(
                MediaKind::Sticker,
                &page_of(STICKERS, 24, |e| e["type"] = "gif".into())
            ),
            MediaSlot::Unavailable {
                width: 498,
                height: 498
            }
        );
        assert!(matches!(
            unavailable(
                MediaKind::Sticker,
                &page_of(STICKERS, 24, |e| e["slug"] = "no good".into())
            ),
            MediaSlot::Unavailable { .. }
        ));
        assert_eq!(
            unavailable(MediaKind::Clip, &page_of(CLIPS, 24, |e| *e = 7.into())),
            MediaSlot::Unavailable {
                width: 1,
                height: 1
            }
        );
    }

    /// An entry of the wrong type is only unavailable, but if it carries an
    /// off-host URL the page is still refused.
    #[test]
    fn klipy_wrong_type_entry_with_off_host_url_is_malformed() {
        for (kind, body) in [
            (MediaKind::Gif, GIFS),
            (MediaKind::Sticker, STICKERS),
            (MediaKind::Clip, CLIPS),
            (MediaKind::Meme, MEMES),
        ] {
            let wrong = replace(
                body,
                "https://static.klipy.com/",
                "https://cdn.example.com/",
            );
            let types = ["\"gif\"", "\"sticker\"", "\"clip\"", "\"static_meme\""];
            let mut wrong = String::from_utf8(wrong).unwrap();
            for t in types {
                wrong = wrong.replace(&format!("\"type\": {t}"), "\"type\": \"ad\"");
            }
            assert_eq!(
                klipy().parse_page(kind, wrong.as_bytes()),
                Err(MediaError::Malformed),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn klipy_meme_wrong_type_is_unavailable() {
        let body = replace(MEMES, "\"static_meme\"", "\"sticker\"");
        let page = klipy().parse_page(MediaKind::Meme, &body).unwrap();
        assert_eq!(page.slots.len(), 3);
        assert!(
            page.slots
                .iter()
                .all(|s| matches!(s, MediaSlot::Unavailable { .. }))
        );
        let items = replace(MEMES_ITEMS, "\"static_meme\"", "\"sticker\"");
        assert_eq!(
            klipy().parse_item(MediaKind::Meme, &items),
            Err(MediaError::Malformed)
        );
    }

    #[test]
    fn klipy_media_url_off_host_is_refused_for_each_kind() {
        for kind in KINDS {
            let (page, items) = fixtures(kind);
            for to in [
                "https://cdn.example.com/",
                "http://static.klipy.com/",
                "https://static.klipy.com:8443/",
                "https://user@static.klipy.com/",
                "https://static.klipy.com.evil.net/",
            ] {
                let items = replace(items, "https://static.klipy.com/", to);
                assert_eq!(
                    klipy().parse_item(kind, &items),
                    Err(MediaError::Malformed),
                    "{kind:?} {to}"
                );
                let page = replace(page, "https://static.klipy.com/", to);
                assert_eq!(
                    klipy().parse_page(kind, &page),
                    Err(MediaError::Malformed),
                    "{kind:?} {to}"
                );
            }
        }
    }

    /// Calls Klipy for real with the key in `BARKING_KLIPY_KEY`, for every
    /// kind: search and trending, the first usable result resolved, its
    /// media and its picker preview downloaded, and the second page asked for
    /// when the first says there is one:
    /// `BARKING_KLIPY_KEY=... cargo test -p barking-net klipy_live_smoke -- --ignored --nocapture`.
    /// Never prints the key nor a URL holding it.
    #[tokio::test]
    #[ignore = "network; needs BARKING_KLIPY_KEY"]
    async fn klipy_live_smoke() {
        let Some(key) = std::env::var("BARKING_KLIPY_KEY")
            .ok()
            .filter(|k| !k.is_empty())
        else {
            eprintln!("BARKING_KLIPY_KEY not set, skipped");
            return;
        };
        let t = HttpsTransport::new().expect("client");
        let p = klipy();
        for &kind in p.kinds() {
            let get = async |what: &str, url: &Url| {
                t.get(url, MAX_MEDIA_BYTES)
                    .await
                    .map_err(|e| format!("{kind:?} {what}: {e:?}"))
                    .unwrap()
            };
            let search = get("search", &p.search_url(kind, &key, "hello", 1)).await;
            let page = p
                .parse_page(kind, &search)
                .map_err(|e| format!("{kind:?} search parse: {e:?}"))
                .unwrap();
            let trending = get("trending", &p.trending_url(kind, &key, 1)).await;
            let top = p
                .parse_page(kind, &trending)
                .map_err(|e| format!("{kind:?} trending parse: {e:?}"))
                .unwrap();
            assert!(!top.slots.is_empty(), "{kind:?}: trending returned nothing");
            let usable: Vec<&MediaResult> = page
                .slots
                .iter()
                .filter_map(|s| match s {
                    MediaSlot::Item(r) => Some(r),
                    MediaSlot::Unavailable { .. } => None,
                })
                .collect();
            let first = *usable
                .first()
                .unwrap_or_else(|| panic!("{kind:?}: search returned no usable result"));
            assert_eq!(first.kind, kind);
            let preview = get("preview", &first.preview_url).await;
            assert!(!preview.is_empty(), "{kind:?}: empty preview");
            let body = get("items", &p.resolve_url(kind, &key, &first.id)).await;
            let item = p
                .parse_item(kind, &body)
                .map_err(|e| format!("{kind:?} items parse: {e:?}"))
                .unwrap();
            assert!(p.same_item(&first.id, &item.id), "{kind:?}: another entry");
            assert_eq!((item.width, item.height), (first.width, first.height));
            assert_eq!(item.format, first.format);
            let media = get("media", &item.url).await;
            assert!(!media.is_empty(), "{kind:?}: empty media");
            let second = match page.next {
                Some(n) => {
                    let body = get("page 2", &p.search_url(kind, &key, "hello", n)).await;
                    let page2 = p
                        .parse_page(kind, &body)
                        .map_err(|e| format!("{kind:?} page 2 parse: {e:?}"))
                        .unwrap();
                    page2.slots.len()
                }
                None => 0,
            };
            eprintln!(
                "klipy live {kind:?}: search {} ({} usable, next {:?}), trending {}, \
                 page 2 {second}, media {} bytes, preview {} bytes, author {}",
                page.slots.len(),
                usable.len(),
                page.next,
                top.slots.len(),
                media.len(),
                preview.len(),
                item.author.is_some(),
            );
        }
    }
}
