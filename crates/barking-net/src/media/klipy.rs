//! Klipy (<https://docs.klipy.com>), the active GIF provider.
//!
//! JSON fields read (documentation of 2026-11-27, "GIF - Search API",
//! "GIF - Trending API", "GIF - Items API"):
//! - envelope: `result` (must not be `false`), `data.data[]` (entries),
//!   `data.current_page` and `data.has_next` (pages only);
//! - entry: `slug` (identifier), `title`, `type` (only `gif` is kept),
//!   `file.<size>.mp4.{url,width,height}` with size `md` (else `hd`, `sm`,
//!   `xs`) for the GIF itself and `sm` (else `xs`, `md`, `hd`) for the
//!   picker preview;
//! - tags: `tags[]` (strings), empty in every live response seen on
//!   2026-12-02, cleaned by [`clean_tags`];
//! - author: none documented, so `MediaItem::author` stays `None` until a
//!   live response shows one.

use std::collections::BTreeMap;

use barking_core::media::{MAX_MEDIA_ID_LEN, MediaKind, MediaProviderId};
use serde::Deserialize;
use url::Url;

use super::{
    MAX_TAG_LEN, MAX_TAGS, MediaError, MediaFormat, MediaItem, MediaPage, MediaProvider,
    MediaResult, MediaSlot, url_allowed,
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

#[derive(Deserialize)]
struct Entry {
    slug: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    /// Anything: only its strings are kept.
    #[serde(default)]
    tags: Option<Vec<serde_json::Value>>,
    file: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
}

#[derive(Deserialize)]
struct Rendition {
    url: String,
    width: u64,
    height: u64,
}

/// An entry reduced to what the client keeps.
struct Parsed {
    id: String,
    title: String,
    tags: Vec<String>,
    mp4: Url,
    width: u16,
    height: u16,
    preview: Url,
}

impl Klipy {
    fn api_url(key: &str, endpoint: &str) -> Url {
        let mut url = Url::parse(API_BASE).expect("static URL");
        url.path_segments_mut()
            .expect("https URL has a path")
            .pop_if_empty()
            .push(key)
            .push("gifs")
            .push(endpoint);
        url
    }

    fn list_url(key: &str, endpoint: &str, query: Option<&str>, page: u32) -> Url {
        let mut url = Self::api_url(key, endpoint);
        {
            let mut pairs = url.query_pairs_mut();
            if let Some(q) = query {
                pairs.append_pair("q", q);
            }
            pairs
                .append_pair("page", &page.max(1).to_string())
                .append_pair("per_page", PER_PAGE)
                .append_pair("format_filter", FORMAT_FILTER)
                .append_pair("content_filter", CONTENT_FILTER);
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

    /// `Ok(None)` for an entry the client does not use (not a GIF, no MP4,
    /// bad identifier or size); `Malformed` for a media URL outside the
    /// provider's hosts, which is never skipped silently.
    fn entry(&self, value: serde_json::Value) -> Result<Option<Parsed>, MediaError> {
        let Ok(entry) = serde_json::from_value::<Entry>(value) else {
            return Ok(None);
        };
        if entry.kind.as_deref().is_some_and(|k| k != "gif")
            || !self.validate_id(MediaKind::Gif, &entry.slug)
        {
            return Ok(None);
        }
        let (Some(main), Some(preview)) = (
            Self::rendition(&entry, &MAIN_SIZES),
            Self::rendition(&entry, &PREVIEW_SIZES),
        ) else {
            return Ok(None);
        };
        let mp4 = self.media_url(&main.url)?;
        let preview = self.media_url(&preview.url)?;
        let (Some(width), Some(height)) = (dimension(main.width), dimension(main.height)) else {
            return Ok(None);
        };
        Ok(Some(Parsed {
            id: entry.slug,
            title: entry.title.unwrap_or_default(),
            tags: clean_tags(entry.tags.unwrap_or_default()),
            mp4,
            width,
            height,
            preview,
        }))
    }

    /// The MP4 of the first size present; a broken one makes the entry
    /// unusable rather than falling back to another size.
    fn rendition(entry: &Entry, sizes: &[&str]) -> Option<Rendition> {
        let mp4 = sizes
            .iter()
            .find_map(|size| entry.file.get(*size)?.get("mp4"))?;
        serde_json::from_value(mp4.clone()).ok()
    }

    fn media_url(&self, raw: &str) -> Result<Url, MediaError> {
        let url = Url::parse(raw).map_err(|_| MediaError::Malformed)?;
        if url_allowed(self, &url) {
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
        kind == MediaKind::Gif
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
        // Provisional: GIFs only until the other kinds are read (spec §5.2).
        &[MediaKind::Gif]
    }

    fn search_url(&self, _kind: MediaKind, key: &str, query: &str, page: u32) -> Url {
        Self::list_url(key, "search", Some(query), page)
    }

    fn trending_url(&self, _kind: MediaKind, key: &str, page: u32) -> Url {
        Self::list_url(key, "trending", None, page)
    }

    fn resolve_url(&self, _kind: MediaKind, key: &str, id: &str) -> Url {
        let mut url = Self::api_url(key, "items");
        url.query_pairs_mut().append_pair("slugs", id);
        url
    }

    fn parse_page(&self, kind: MediaKind, body: &[u8]) -> Result<MediaPage, MediaError> {
        if kind != MediaKind::Gif {
            return Err(MediaError::Unsupported);
        }
        let data = Self::envelope(body)?;
        let mut slots = Vec::new();
        for value in data.data.unwrap_or_default() {
            if let Some(p) = self.entry(value)? {
                slots.push(MediaSlot::Item(MediaResult {
                    provider: MediaProviderId::Klipy.as_u8(),
                    kind,
                    id: p.id,
                    width: p.width,
                    height: p.height,
                    title: p.title,
                    tags: p.tags,
                    format: MediaFormat::Mp4,
                    preview_url: p.preview,
                    preview_format: MediaFormat::Mp4,
                }));
            }
        }
        let next = match (data.has_next, data.current_page) {
            (Some(true), Some(page)) => page.checked_add(1),
            _ => None,
        };
        Ok(MediaPage { slots, next })
    }

    fn parse_item(&self, kind: MediaKind, body: &[u8]) -> Result<MediaItem, MediaError> {
        if kind != MediaKind::Gif {
            return Err(MediaError::Unsupported);
        }
        let data = Self::envelope(body)?;
        let first = data
            .data
            .unwrap_or_default()
            .into_iter()
            .next()
            .ok_or(MediaError::NotFound)?;
        let p = self.entry(first)?.ok_or(MediaError::Malformed)?;
        Ok(MediaItem {
            id: p.id,
            url: p.mp4,
            format: MediaFormat::Mp4,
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

    #[test]
    fn klipy_bad_page_entries_are_skipped() {
        let bad_slug = replace(SEARCH, "\"hello-hi-662\"", "\"Hello Hi\"");
        let page = klipy().parse_page(MediaKind::Gif, &bad_slug).unwrap();
        assert_eq!(page.slots.len(), 1);
        assert_eq!(item(&page, 0).id, "happy-dance-cat-1k8");
        let not_gif = replace(SEARCH, "\"type\": \"gif\"", "\"type\": \"ad\"");
        assert!(
            klipy()
                .parse_page(MediaKind::Gif, &not_gif)
                .unwrap()
                .slots
                .is_empty()
        );
    }

    /// Calls Klipy for real with the key in `BARKING_KLIPY_KEY`:
    /// `BARKING_KLIPY_KEY=... cargo test -p barking-net klipy_live_smoke -- --ignored`.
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
        let body = t
            .get(
                &p.search_url(MediaKind::Gif, &key, "hello", 1),
                MAX_MEDIA_BYTES,
            )
            .await
            .map_err(|e| format!("search: {e:?}"))
            .unwrap();
        let page = p
            .parse_page(MediaKind::Gif, &body)
            .map_err(|e| format!("search parse: {e:?}"))
            .unwrap();
        assert!(!page.slots.is_empty(), "search returned no result");
        let first = &item(&page, 0);
        let body = t
            .get(
                &p.resolve_url(MediaKind::Gif, &key, &first.id),
                MAX_MEDIA_BYTES,
            )
            .await
            .map_err(|e| format!("items: {e:?}"))
            .unwrap();
        let item = p
            .parse_item(MediaKind::Gif, &body)
            .map_err(|e| format!("items parse: {e:?}"))
            .unwrap();
        assert_eq!((item.width, item.height), (first.width, first.height));
        let mp4 = t
            .get(&item.url, MAX_MEDIA_BYTES)
            .await
            .map_err(|e| format!("mp4: {e:?}"))
            .unwrap();
        assert!(!mp4.is_empty());
        eprintln!(
            "klipy live: {} results, item author present: {}, mp4 {} bytes",
            page.slots.len(),
            item.author.is_some(),
            mp4.len()
        );
    }
}
