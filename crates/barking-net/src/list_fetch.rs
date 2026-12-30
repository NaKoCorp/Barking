//! Fetches the signed relay lists from the signers' sites, over the same
//! HTTPS client as the media. What comes back is only bytes:
//! `ListStore::accept` checks them.

use std::sync::OnceLock;
use std::time::Duration;

use barking_proto::bulletin::key_id;
use barking_proto::relay_list::{MAX_LIST_BYTES, SIGNERS, Signer, SignerId, signer_keys};
use ed25519_dalek::VerifyingKey;
use rand::seq::SliceRandom;
use url::Url;

use crate::media::MediaError;
use crate::media::http::{connect_error, https_client, read_capped, tls_config};
use crate::slots::join_all;

/// Whole-request delay of one URL.
const TIMEOUT: Duration = Duration::from_secs(8);

/// Why a list was not fetched. Holds neither address nor URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ListFetchError {
    /// No network at all: nothing left the device.
    #[error("offline")]
    Offline,
    /// No connection was opened: name not resolved, address refused or
    /// silent, or a URL outside the signer table.
    #[error("not connected")]
    NotConnected,
    /// A connection was opened, but the site did not prove its name over TLS
    /// (a Wi-Fi portal), or the exchange failed.
    #[error("unreachable")]
    Unreachable,
    /// The site answered another status than 200, a redirect included.
    #[error("HTTP status {0}")]
    Status(u16),
    #[error("response too large")]
    TooLarge,
}

impl From<MediaError> for ListFetchError {
    fn from(e: MediaError) -> ListFetchError {
        match e {
            MediaError::Offline => ListFetchError::Offline,
            MediaError::NotConnected => ListFetchError::NotConnected,
            MediaError::TooLarge => ListFetchError::TooLarge,
            _ => ListFetchError::Unreachable,
        }
    }
}

/// Fetches one list file, of [`MAX_LIST_BYTES`] at most.
pub trait ListTransport: Sync {
    fn get(&self, url: &Url) -> impl Future<Output = Result<Vec<u8>, ListFetchError>> + Send;
}

/// The URLs of a signer's list.
#[derive(Clone, Debug)]
pub struct SignerUrls {
    pub id: SignerId,
    pub urls: Vec<Url>,
}

/// The URLs of every signer of [`SIGNERS`]: with `relay_list::signer_keys`,
/// what a rescue is given.
pub fn signer_urls() -> Vec<SignerUrls> {
    urls_of(SIGNERS)
}

/// What a client gives a rescue: [`signer_urls`] and `signer_keys`, or
/// nothing for one that accepts private addresses (tests, a local network),
/// as for `barking_dht::builtin_bootstrap_for`. Without it, a test would
/// contact the real site and the public relays of its list.
pub fn signers_for(allow_private: bool) -> (Vec<SignerUrls>, Vec<VerifyingKey>) {
    if allow_private {
        (Vec::new(), Vec::new())
    } else {
        (signer_urls(), signer_keys())
    }
}

/// A key or a URL that does not parse is left out.
fn urls_of(signers: &[Signer]) -> Vec<SignerUrls> {
    let parsed = signers.iter().filter_map(|s| {
        Some(SignerUrls {
            id: key_id(&VerifyingKey::from_bytes(&s.key).ok()?),
            urls: s.urls.iter().filter_map(|u| Url::parse(u).ok()).collect(),
        })
    });
    parsed.collect()
}

/// The site itself answered over authenticated TLS, whatever it said: the
/// internet connection works.
pub fn site_reached(r: &Result<Vec<u8>, ListFetchError>) -> bool {
    matches!(
        r,
        Ok(_) | Err(ListFetchError::Status(_) | ListFetchError::TooLarge)
    )
}

/// A connection was opened: whoever answered saw the device's address, even
/// if it was not the site. What Transparency counts.
pub fn contacted(r: &Result<Vec<u8>, ListFetchError>) -> bool {
    !matches!(
        r,
        Err(ListFetchError::Offline | ListFetchError::NotConnected)
    )
}

/// Fetches the lists of `signers` in parallel. The URLs of one signer are
/// tried in turn, in random order, up to the first that gives a file `valid`
/// accepts: a host with a stale or tampered file does not hide the next one.
///
/// Returns the result of every URL tried, failures and refused files (`Ok`)
/// included. The caller makes one `ListStore::note_web` call of them all:
/// `ok` if at least one file is a valid list, `contacted` if at least one
/// result is [`contacted`].
pub async fn fetch_lists<T: ListTransport>(
    t: &T,
    signers: &[SignerUrls],
    valid: impl Fn(&[u8]) -> bool + Sync,
    rng: &mut impl rand_core::Rng,
) -> Vec<Result<Vec<u8>, ListFetchError>> {
    let mut orders: Vec<Vec<&Url>> = signers.iter().map(|s| s.urls.iter().collect()).collect();
    for urls in &mut orders {
        urls.shuffle(rng);
    }
    let valid = &valid;
    let by_signer = join_all(orders.into_iter().map(|urls| async move {
        let mut results = Vec::new();
        for url in urls {
            let r = t.get(url).await;
            let done = r.as_ref().is_ok_and(|bytes| valid(bytes));
            results.push(r);
            if done {
                break;
            }
        }
        results
    }))
    .await;
    by_signer.into_iter().flatten().collect()
}

/// The HTTPS client of the media (public roots, no cookie, no redirect, no
/// proxy, nothing kept between requests), limited to the exact URLs of the
/// signer table. The client is built by the first fetch: a sync that needs
/// no site does not depend on it.
pub struct HttpsListTransport {
    build: Box<dyn Fn() -> Result<reqwest::Client, MediaError> + Send + Sync>,
    /// `None`: it could not be built.
    client: OnceLock<Option<reqwest::Client>>,
    allowed: Vec<Url>,
}

impl HttpsListTransport {
    /// May fetch `allowed`, and nothing else.
    pub fn new(allowed: Vec<Url>) -> HttpsListTransport {
        HttpsListTransport::building(allowed, || https_client(tls_config()?, TIMEOUT))
    }

    fn building(
        allowed: Vec<Url>,
        build: impl Fn() -> Result<reqwest::Client, MediaError> + Send + Sync + 'static,
    ) -> HttpsListTransport {
        HttpsListTransport {
            build: Box::new(build),
            client: OnceLock::new(),
            allowed,
        }
    }

    /// As `new`, trusting `root` alone: the certificate of a test server.
    #[cfg(test)]
    fn trusting(
        allowed: Vec<Url>,
        root: rustls::pki_types::CertificateDer<'static>,
    ) -> HttpsListTransport {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(root).unwrap();
        HttpsListTransport::building(allowed, move || {
            let tls = crate::media::http::tls_config_with(roots.clone())?;
            https_client(tls, TIMEOUT)
        })
    }
}

impl ListTransport for HttpsListTransport {
    // Neither the URL nor a reqwest error (its text holds the URL) is ever
    // logged or returned.
    async fn get(&self, url: &Url) -> Result<Vec<u8>, ListFetchError> {
        if url.scheme() != "https" || !self.allowed.contains(url) {
            return Err(ListFetchError::NotConnected);
        }
        // Without a client nothing leaves the device.
        let client = self.client.get_or_init(|| (self.build)().ok());
        let client = client.as_ref().ok_or(ListFetchError::NotConnected)?;
        let sent = client.get(url.clone()).send().await;
        let resp = sent.map_err(|e| connect_error(&e))?;
        match resp.status().as_u16() {
            200 => Ok(read_capped(resp, MAX_LIST_BYTES).await?),
            status => Err(ListFetchError::Status(status)),
        }
    }
}

#[cfg(test)]
mod tests;
