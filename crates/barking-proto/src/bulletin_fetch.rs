//! Fetches the bulletin file over HTTPS (spec §6.5): the node's timer and
//! `barking bulletin verify <url>`. The app never calls it: it gets the
//! bulletin from the nodes.
//!
//! A single HTTP/1.1 GET over rustls (`ring`, the webpki roots), written on
//! hyper's connection API rather than reqwest: reqwest 0.13 brings
//! `rustls-platform-verifier` and with it `openssl-probe`, which the node's
//! build refuses (`scripts/repro-build.sh`). HTTPS only, no redirect, no
//! proxy, no cookie, no connection kept, 20 s for the whole exchange, and a
//! body capped at [`crate::bulletin::MAX_BYTES`]. Neither the URL nor an
//! error's detail is returned: the caller logs the kind only.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper::{Request, Uri, header};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;

use crate::bulletin::MAX_BYTES;

const TIMEOUT: Duration = Duration::from_secs(20);
const USER_AGENT: &str = "barking-bulletin";

/// Why a fetch failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("not an https URL")]
    NotHttps,
    #[error("bulletin unreachable")]
    Unreachable,
    #[error("bulletin answered HTTP {0}")]
    Status(u16),
    #[error("bulletin too large")]
    TooLarge,
    /// A 200 with no body: a CDN edge can serve one for a while after a
    /// deploy.
    #[error("bulletin empty")]
    Empty,
}

/// The first wait after a failed fetch.
pub const RETRY_FIRST: Duration = Duration::from_secs(60);

/// The wait before the next fetch, after `failures` failed fetches in a row
/// (a refused bulletin counts as one): `period` when the last one went
/// well, else 1, 2, 4… minutes, never more than `period`. A fetch that
/// failed for a moment (an empty file from a CDN edge after a deploy) is
/// tried again within minutes, not at the next period.
pub fn next_wait(failures: u32, period: Duration) -> Duration {
    if failures == 0 {
        return period;
    }
    let doublings = (failures - 1).min(16);
    RETRY_FIRST.saturating_mul(1 << doublings).min(period)
}

/// The body of `url`, at most `MAX_BYTES`.
pub async fn fetch(url: &str) -> Result<Vec<u8>, FetchError> {
    fetch_capped(url, MAX_BYTES).await
}

/// The body of `url`, at most `max` bytes: the same exchange as [`fetch`]
/// for another file (the relay list).
pub async fn fetch_capped(url: &str, max: usize) -> Result<Vec<u8>, FetchError> {
    let uri: Uri = url.parse().map_err(|_| FetchError::NotHttps)?;
    if uri.scheme_str() != Some("https") || uri.host().is_none() {
        return Err(FetchError::NotHttps);
    }
    tokio::time::timeout(TIMEOUT, get(&uri, max))
        .await
        .map_err(|_| FetchError::Unreachable)?
}

/// Stops the connection's task however [`get`] returns.
struct Driver(JoinHandle<()>);

impl Drop for Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn get(uri: &Uri, max: usize) -> Result<Vec<u8>, FetchError> {
    let unreachable = |_| FetchError::Unreachable;
    let authority = uri.authority().ok_or(FetchError::NotHttps)?.as_str();
    let host = uri
        .host()
        .ok_or(FetchError::NotHttps)?
        .trim_start_matches('[')
        .trim_end_matches(']');
    let name = ServerName::try_from(host.to_owned()).map_err(|_| FetchError::Unreachable)?;
    let tcp = TcpStream::connect((host, uri.port_u16().unwrap_or(443)))
        .await
        .map_err(unreachable)?;
    let tls = TlsConnector::from(Arc::new(tls_config()?))
        .connect(name, tcp)
        .await
        .map_err(unreachable)?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .map_err(|_| FetchError::Unreachable)?;
    let _driver = Driver(tokio::spawn(async move {
        let _ = conn.await;
    }));
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    let req = Request::get(path)
        .header(header::HOST, authority)
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .map_err(|_| FetchError::Unreachable)?;
    let mut resp = sender
        .send_request(req)
        .await
        .map_err(|_| FetchError::Unreachable)?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(FetchError::Status(status));
    }
    let declared = resp
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    if declared.is_some_and(|n| n > max as u64) {
        return Err(FetchError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(frame) = resp.body_mut().frame().await {
        let frame = frame.map_err(|_| FetchError::Unreachable)?;
        if let Ok(chunk) = frame.into_data() {
            if chunk.len() > max - body.len() {
                return Err(FetchError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
    }
    if body.is_empty() {
        return Err(FetchError::Empty);
    }
    Ok(body)
}

fn tls_config() -> Result<rustls::ClientConfig, FetchError> {
    let provider = Arc::new(crate::tls::ring_provider());
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| FetchError::Unreachable)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    tls.resumption = rustls::client::Resumption::disabled();
    Ok(tls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_fetch_is_tried_again_sooner() {
        let period = Duration::from_secs(15 * 60);
        assert_eq!(next_wait(0, period), period);
        let waits: Vec<u64> = (1..=6).map(|n| next_wait(n, period).as_secs()).collect();
        assert_eq!(waits, [60, 120, 240, 480, 900, 900]);
        assert_eq!(next_wait(u32::MAX, period), period);
    }

    #[tokio::test]
    async fn only_https_is_fetched() {
        for url in [
            "http://www.nakocorp.com/moderation/bulletin.json",
            "www.nakocorp.com/moderation/bulletin.json",
            "https:///moderation/bulletin.json",
            "not a url",
        ] {
            assert_eq!(fetch(url).await, Err(FetchError::NotHttps), "{url}");
            assert_eq!(
                fetch_capped(url, 1024).await,
                Err(FetchError::NotHttps),
                "{url}"
            );
        }
    }
}
