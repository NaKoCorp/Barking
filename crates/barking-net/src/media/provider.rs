//! What a media provider must offer. Settings, sync, message contents and the
//! interface only go through this trait.

use barking_core::media::{MediaKind, MediaProviderId};
use url::Url;

use super::{MediaError, MediaItem, MediaPage};

pub trait MediaProvider: Send + Sync {
    fn id(&self) -> MediaProviderId;
    /// Name shown in the interface.
    fn name(&self) -> &'static str;
    /// Version of this provider's warning the interface shows now; at
    /// least `MIN_MEDIA_WARNING_VERSION`, raised when its text changes in a
    /// way that matters.
    fn warning_version(&self) -> u16;
    /// The provider's privacy policy, linked from the warning.
    fn privacy_url(&self) -> &'static str;
    /// The only hosts ever contacted for this provider, API and media.
    fn hosts(&self) -> &'static [&'static str];
    /// The hosts serving media only (a subset of [`Self::hosts`]): the
    /// only ones a picker preview may be fetched from.
    fn media_hosts(&self) -> &'static [&'static str];
    /// The kinds of media this provider serves. A call for another kind
    /// is refused (`Unsupported`), never sent.
    fn kinds(&self) -> &'static [MediaKind];
    /// Whether `id` has the format of an identifier of this provider for
    /// `kind`.
    fn validate_id(&self, kind: MediaKind, id: &str) -> bool;
    /// Search request. `key` is the app's key for this provider.
    fn search_url(&self, kind: MediaKind, key: &str, query: &str, page: u32) -> Url;
    fn trending_url(&self, kind: MediaKind, key: &str, page: u32) -> Url;
    /// Whether the entry a resolution answered with (`answered`) is the
    /// one asked for (`asked`). By default, the same identifier.
    fn same_item(&self, asked: &str, answered: &str) -> bool {
        asked == answered
    }
    /// Request resolving a received media from its identifier.
    fn resolve_url(&self, kind: MediaKind, key: &str, id: &str) -> Url;
    /// Reads a search or trending response.
    fn parse_page(&self, kind: MediaKind, body: &[u8]) -> Result<MediaPage, MediaError>;
    /// Reads a resolution response.
    fn parse_item(&self, kind: MediaKind, body: &[u8]) -> Result<MediaItem, MediaError>;
}
