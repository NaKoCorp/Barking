//! Fetches the bulletin file over HTTPS (spec §6.5): the node's timer and
//! `barking bulletin verify <url>`. The app never calls it: it gets the
//! bulletin from the nodes.
//!
//! The GIF client's settings (`barking-net` `HttpsTransport`): reqwest over
//! rustls with `ring` and the webpki roots, HTTPS only, HTTP/1.1, no
//! redirect, no proxy, no cookie, no connection kept, and a body capped at
//! [`crate::bulletin::MAX_BYTES`]. Neither the URL nor a reqwest error is
//! returned: the caller logs the kind only.

use std::sync::Arc;
use std::time::Duration;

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
}

/// The body of `url`, at most `MAX_BYTES`.
pub async fn fetch(url: &str) -> Result<Vec<u8>, FetchError> {
    if !url.starts_with("https://") {
        return Err(FetchError::NotHttps);
    }
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(tls_config()?)
        .http1_only()
        .https_only(true)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .pool_max_idle_per_host(0)
        .timeout(TIMEOUT)
        .build()
        .map_err(|_| FetchError::Unreachable)?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|_| FetchError::Unreachable)?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(FetchError::Status(status));
    }
    if resp.content_length().is_some_and(|n| n > MAX_BYTES as u64) {
        return Err(FetchError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| FetchError::Unreachable)? {
        if chunk.len() > MAX_BYTES - body.len() {
            return Err(FetchError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn tls_config() -> Result<rustls::ClientConfig, FetchError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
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

    #[tokio::test]
    async fn only_https_is_fetched() {
        assert_eq!(
            fetch("http://www.nakocorp.com/moderation/bulletin.json").await,
            Err(FetchError::NotHttps)
        );
    }
}
