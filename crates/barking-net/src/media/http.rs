//! HTTPS for the media providers: the transport trait, the reqwest
//! implementation and the mapping of HTTP replies to [`MediaError`].

use std::sync::Arc;
use std::time::Duration;

use url::Url;

use super::{MediaError, providers, url_allowed};

/// `User-Agent` of every media request: the same for every install, no
/// version, no identifier.
pub const USER_AGENT: &str = "Barking";
/// Whole-request delay.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// Wait before retrying after a `429` that gives no usable `Retry-After`.
pub const DEFAULT_RETRY_AFTER_SECS: u32 = 60;
/// Longest wait taken from a `Retry-After`.
pub const MAX_RETRY_AFTER_SECS: u32 = 3600;

/// Fetches a URL for a media provider. Used through generics
/// (`t: &impl MediaTransport`).
pub trait MediaTransport: Send + Sync {
    /// `GET url`, body of at most `max_bytes` bytes. `Offline` only when
    /// nothing left the phone (no network to connect over), `NotConnected`
    /// only when no connection to the provider was opened; a failure once
    /// the connection is open is another error.
    fn get(
        &self,
        url: &Url,
        max_bytes: usize,
    ) -> impl Future<Output = Result<Vec<u8>, MediaError>> + Send;
}

/// What the transport keeps of an HTTP response.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HttpReply {
    pub status: u16,
    /// Raw `Retry-After` header, if any.
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

/// Maps a reply to its body or to the error the interface shows.
///
/// Beyond `404`, `429` and `5xx`: `401`/`403` mean the app's key is refused
/// (`NotConfigured`, retrying will not help), another `4xx` or a `2xx` other
/// than `200` a request or reply this client does not understand
/// (`Malformed`), a `3xx` (redirects are never followed) or `1xx`
/// `Unreachable`. These are the API host's meanings: on a media host,
/// [`super::data`] reads `401`, `403` and `404` alike as `NotFound` (the
/// file is gone or refused, the key is not in that request).
pub fn map_reply(reply: HttpReply) -> Result<Vec<u8>, MediaError> {
    match reply.status {
        200 => Ok(reply.body),
        404 => Err(MediaError::NotFound),
        429 => Err(MediaError::RateLimited {
            retry_after_secs: reply
                .retry_after
                .as_deref()
                .map_or(DEFAULT_RETRY_AFTER_SECS, retry_after_secs),
        }),
        401 | 403 => Err(MediaError::NotConfigured),
        201..=299 | 400..=499 => Err(MediaError::Malformed),
        _ => Err(MediaError::Unreachable),
    }
}

/// Seconds to wait from a `Retry-After` value: delay-seconds clamped to
/// [`MAX_RETRY_AFTER_SECS`], an all-digit value too large for any integer
/// included; a date or anything else gives [`DEFAULT_RETRY_AFTER_SECS`].
fn retry_after_secs(value: &str) -> u32 {
    let v = value.trim();
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return DEFAULT_RETRY_AFTER_SECS;
    }
    v.parse::<u64>()
        .ok()
        .and_then(|s| u32::try_from(s).ok())
        .map_or(MAX_RETRY_AFTER_SECS, |s| s.min(MAX_RETRY_AFTER_SECS))
}

/// Whether the transport may contact `url`: HTTPS on port 443 to a host of
/// a known provider. Checked before any connection.
pub(crate) fn transport_allows(url: &Url) -> bool {
    providers().iter().any(|p| url_allowed(*p, url))
}

/// Body accumulator refusing more than `max` bytes.
pub(crate) struct CappedBody {
    buf: Vec<u8>,
    max: usize,
}

impl CappedBody {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            buf: Vec::new(),
            max,
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<(), MediaError> {
        if chunk.len() > self.max - self.buf.len() {
            return Err(MediaError::TooLarge);
        }
        self.buf.extend_from_slice(chunk);
        Ok(())
    }

    pub(crate) fn into_inner(self) -> Vec<u8> {
        self.buf
    }
}

/// reqwest over rustls (`ring`, webpki roots), HTTP/1.1, no cookie, no
/// redirect, no proxy, no connection kept between requests and no TLS
/// session resumed (a ticket would tie one request to the next): nothing
/// outlives the call, and each call may run on its own runtime (the FFI
/// builds one per call), which a pooled connection would not survive.
pub struct HttpsTransport {
    client: reqwest::Client,
}

impl HttpsTransport {
    /// # Errors
    /// `Unreachable` if the HTTP client cannot be built.
    pub fn new() -> Result<Self, MediaError> {
        let client = https_client(tls_config()?, TIMEOUT)?;
        Ok(Self { client })
    }
}

/// The HTTP client described at [`HttpsTransport`], over `tls`; the relay
/// lists are fetched with it too.
pub(crate) fn https_client(
    tls: rustls::ClientConfig,
    timeout: Duration,
) -> Result<reqwest::Client, MediaError> {
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .http1_only()
        .https_only(true)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .pool_max_idle_per_host(0)
        .timeout(timeout)
        .build()
        .map_err(|_| MediaError::Unreachable)
}

/// The TLS client of [`HttpsTransport`]: `ring`, webpki roots, HTTP/1.1
/// by ALPN, and no session resumption (neither tickets nor session IDs).
pub(crate) fn tls_config() -> Result<rustls::ClientConfig, MediaError> {
    tls_config_with(rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    })
}

/// [`tls_config`] with other roots: tests alone call it directly.
pub(crate) fn tls_config_with(
    roots: rustls::RootCertStore,
) -> Result<rustls::ClientConfig, MediaError> {
    let provider = Arc::new(barking_proto::tls::ring_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| MediaError::Unreachable)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    tls.resumption = rustls::client::Resumption::disabled();
    Ok(tls)
}

impl MediaTransport for HttpsTransport {
    // Neither the URL (it holds the key) nor a reqwest error (its text
    // holds the URL) is ever logged or returned.
    async fn get(&self, url: &Url, max_bytes: usize) -> Result<Vec<u8>, MediaError> {
        if !transport_allows(url) {
            return Err(MediaError::Malformed);
        }
        let sent = self.client.get(url.clone()).send().await;
        let resp = sent.map_err(|e| connect_error(&e))?;
        let status = resp.status().as_u16();
        if status != 200 {
            let retry_after = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            return map_reply(HttpReply {
                status,
                retry_after,
                body: Vec::new(),
            });
        }
        map_reply(HttpReply {
            status,
            retry_after: None,
            body: read_capped(resp, max_bytes).await?,
        })
    }
}

/// Why a request got no response.
pub(crate) fn connect_error(e: &reqwest::Error) -> MediaError {
    // Past the connection, the request may have gone out.
    if e.is_connect() {
        classify_error(e)
    } else {
        MediaError::Unreachable
    }
}

/// The body of `resp`, of at most `max_bytes` bytes.
pub(crate) async fn read_capped(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, MediaError> {
    if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
        return Err(MediaError::TooLarge);
    }
    let mut body = CappedBody::new(max_bytes);
    // The request went out: a network lost now is not `Offline`.
    while let Some(chunk) = resp.chunk().await.map_err(|_| MediaError::Unreachable)? {
        body.push(&chunk)?;
    }
    Ok(body.into_inner())
}

/// Classifies a failed connection: no network at all is `Offline`; a TLS
/// failure, which comes once the connection to the provider's address is
/// open (it saw the device's IP), `Unreachable`; anything else (name not
/// resolved, refused, no answer) `NotConnected`.
pub(crate) fn classify_error(err: &(dyn std::error::Error + 'static)) -> MediaError {
    use std::io::ErrorKind;
    let mut cur = Some(err);
    while let Some(e) = cur {
        if e.is::<rustls::Error>() {
            return MediaError::Unreachable;
        }
        cur = match e.downcast_ref::<std::io::Error>() {
            Some(io)
                if matches!(
                    io.kind(),
                    ErrorKind::NetworkUnreachable | ErrorKind::NetworkDown
                ) =>
            {
                return MediaError::Offline;
            }
            // An I/O error hides the error it wraps from `source`: reqwest
            // gives the handshake's error two I/O errors deep.
            Some(io) => match io.get_ref() {
                Some(inner) => Some(inner),
                None => e.source(),
            },
            None => e.source(),
        };
    }
    MediaError::NotConnected
}

#[cfg(test)]
pub(crate) mod fake {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;

    /// Transport serving queued replies and counting calls.
    #[derive(Default)]
    pub(crate) struct FakeTransport {
        replies: Mutex<VecDeque<HttpReply>>,
        urls: Mutex<Vec<Url>>,
    }

    impl FakeTransport {
        pub(crate) fn new(replies: impl IntoIterator<Item = HttpReply>) -> Self {
            Self {
                replies: Mutex::new(replies.into_iter().collect()),
                urls: Mutex::default(),
            }
        }

        pub(crate) fn calls(&self) -> usize {
            self.urls.lock().unwrap().len()
        }

        pub(crate) fn urls(&self) -> Vec<Url> {
            self.urls.lock().unwrap().clone()
        }
    }

    impl HttpReply {
        pub(crate) fn ok(body: impl Into<Vec<u8>>) -> Self {
            Self {
                status: 200,
                retry_after: None,
                body: body.into(),
            }
        }

        pub(crate) fn status(status: u16) -> Self {
            Self {
                status,
                retry_after: None,
                body: Vec::new(),
            }
        }
    }

    impl MediaTransport for FakeTransport {
        async fn get(&self, url: &Url, max_bytes: usize) -> Result<Vec<u8>, MediaError> {
            // No host check: `sent_get` makes it, against the route's own provider.
            self.urls.lock().unwrap().push(url.clone());
            let reply = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .ok_or(MediaError::Unreachable)?;
            if reply.body.len() > max_bytes {
                return Err(MediaError::TooLarge);
            }
            map_reply(reply)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeTransport;
    use super::*;
    use crate::media::{MAX_MEDIA_BYTES, klipy};
    use barking_core::media::MediaKind;

    fn rate_limited(retry_after: Option<&str>) -> HttpReply {
        HttpReply {
            status: 429,
            retry_after: retry_after.map(String::from),
            body: Vec::new(),
        }
    }

    #[tokio::test]
    async fn klipy_429_maps_to_rate_limited() {
        let t = FakeTransport::new([
            rate_limited(Some("30")),
            rate_limited(None),
            rate_limited(Some("Wed, 21 Oct 2026 07:28:00 GMT")),
            rate_limited(Some("999999")),
            rate_limited(Some("99999999999999999999")),
            rate_limited(Some("3600")),
        ]);
        let url = klipy().search_url(MediaKind::Gif, "KEY", "hello", 1);
        let expect = |secs| {
            Err(MediaError::RateLimited {
                retry_after_secs: secs,
            })
        };
        assert_eq!(t.get(&url, MAX_MEDIA_BYTES).await, expect(30));
        assert_eq!(t.get(&url, MAX_MEDIA_BYTES).await, expect(60));
        assert_eq!(t.get(&url, MAX_MEDIA_BYTES).await, expect(60));
        // Clamped to an hour, however large, beyond any integer included.
        assert_eq!(t.get(&url, MAX_MEDIA_BYTES).await, expect(3600));
        assert_eq!(t.get(&url, MAX_MEDIA_BYTES).await, expect(3600));
        assert_eq!(t.get(&url, MAX_MEDIA_BYTES).await, expect(3600));
        assert_eq!(t.calls(), 6);
        assert_eq!(t.urls()[0], url);
    }

    #[test]
    fn status_mapping() {
        assert_eq!(map_reply(HttpReply::ok("body")), Ok(b"body".to_vec()));
        for (status, err) in [
            (404, MediaError::NotFound),
            (500, MediaError::Unreachable),
            (502, MediaError::Unreachable),
            (503, MediaError::Unreachable),
            (401, MediaError::NotConfigured),
            (403, MediaError::NotConfigured),
            (400, MediaError::Malformed),
            (410, MediaError::Malformed),
            (301, MediaError::Unreachable),
            (302, MediaError::Unreachable),
            (204, MediaError::Malformed),
        ] {
            assert_eq!(map_reply(HttpReply::status(status)), Err(err), "{status}");
        }
    }

    #[tokio::test]
    async fn https_transport_refuses_non_443_and_http() {
        let t = HttpsTransport::new().expect("client builds without network");
        for url in [
            "http://api.klipy.com/api/v1/KEY/gifs/search",
            "https://api.klipy.com:8443/api/v1/KEY/gifs/search",
            "https://api.klipy.com:80/api/v1/KEY/gifs/search",
            "https://user:pw@api.klipy.com/api/v1/KEY/gifs/search",
            "https://example.com/",
            "https://api.klipy.com.example.com/",
            "https://93.184.216.34/",
            "ftp://api.klipy.com/",
        ] {
            let url = Url::parse(url).unwrap();
            // Refused before any connection: no network needed, instant.
            assert_eq!(
                t.get(&url, MAX_MEDIA_BYTES).await,
                Err(MediaError::Malformed),
                "{url}"
            );
        }
    }

    #[test]
    fn capped_body_refuses_more_than_max() {
        let chunk = vec![0u8; 1024 * 1024];
        let mut body = CappedBody::new(MAX_MEDIA_BYTES);
        for _ in 0..8 {
            body.push(&chunk).unwrap();
        }
        // 9 MiB in all: refused, and nothing beyond the cap is kept.
        assert_eq!(body.push(&chunk), Err(MediaError::TooLarge));
        assert!(body.into_inner().len() <= MAX_MEDIA_BYTES);
        let mut exact = CappedBody::new(MAX_MEDIA_BYTES);
        exact.push(&vec![0u8; MAX_MEDIA_BYTES]).unwrap();
        assert_eq!(exact.push(&[0]), Err(MediaError::TooLarge));
    }

    #[derive(Debug)]
    struct Wrapped(std::io::Error);

    impl std::fmt::Display for Wrapped {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("connect")
        }
    }

    impl std::error::Error for Wrapped {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn no_network_is_offline() {
        use std::io::{Error, ErrorKind};
        for kind in [ErrorKind::NetworkUnreachable, ErrorKind::NetworkDown] {
            assert_eq!(
                classify_error(&Wrapped(Error::from(kind))),
                MediaError::Offline
            );
        }
    }

    /// No connection to the provider was opened (its name did not resolve,
    /// its address refused or never answered): it received nothing.
    #[test]
    fn connection_never_opened_is_not_connected() {
        use std::io::{Error, ErrorKind};
        for kind in [
            ErrorKind::ConnectionRefused,
            ErrorKind::TimedOut,
            ErrorKind::HostUnreachable,
        ] {
            assert_eq!(
                classify_error(&Wrapped(Error::from(kind))),
                MediaError::NotConnected,
                "{kind:?}"
            );
        }
        // What a failed name lookup gives: a plain I/O error.
        let dns = Error::other("failed to lookup address information");
        assert_eq!(classify_error(&Wrapped(dns)), MediaError::NotConnected);
    }

    fn tls_clone(io: &std::io::Error) -> rustls::Error {
        io.get_ref()
            .and_then(|e| e.downcast_ref::<rustls::Error>())
            .cloned()
            .unwrap()
    }

    /// A TLS failure comes once the connection is open: the provider's
    /// address received the handshake, with the device's IP. It counts.
    #[test]
    fn tls_failure_is_unreachable() {
        use std::io::{Error, ErrorKind};
        for tls in [
            rustls::Error::InvalidCertificate(rustls::CertificateError::Expired),
            rustls::Error::AlertReceived(rustls::AlertDescription::HandshakeFailure),
        ] {
            let io = Error::new(ErrorKind::InvalidData, tls);
            // As reqwest gives it: the handshake's error in another I/O error.
            let nested = Error::other(Error::new(ErrorKind::InvalidData, tls_clone(&io)));
            assert_eq!(classify_error(&Wrapped(io)), MediaError::Unreachable);
            assert_eq!(classify_error(&Wrapped(nested)), MediaError::Unreachable);
        }
    }

    /// No TLS session is stored, so none is resumed: each request starts
    /// a full handshake, unlinkable to the one before.
    #[test]
    fn tls_resumption_is_disabled() {
        let tls = tls_config().unwrap();
        let resumption = format!("{:?}", tls.resumption);
        assert!(
            resumption.contains("NoClientSessionStorage"),
            "{resumption}"
        );
        assert!(resumption.contains("Disabled"), "{resumption}");
        assert_eq!(tls.alpn_protocols, [b"http/1.1".to_vec()]);
    }

    #[tokio::test]
    async fn fake_transport_without_reply_is_unreachable() {
        let t = FakeTransport::default();
        let url = klipy().trending_url(MediaKind::Gif, "KEY", 1);
        assert_eq!(
            t.get(&url, MAX_MEDIA_BYTES).await,
            Err(MediaError::Unreachable)
        );
        assert_eq!(t.calls(), 1);
    }
}
