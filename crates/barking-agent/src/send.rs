//! Signed requests to the API and to the watcher.

use std::error::Error;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use barking_machine::{Enrolled, Enrolment, Kind, MACHINE_HEADER, Report, SIGNATURE_HEADER, sign};
use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::SigningKey;
use reqwest::{Client, Response, Url};
use serde::Serialize;
use tracing::warn;

use crate::state::{Config, is_machine_id};

/// The longest a request takes, its answer included.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The most that is read of an answer.
const MAX_ANSWER: usize = 4096;

/// The address of `/machines/v1/<what>` under `base`: HTTPS, or HTTP to this
/// machine itself.
pub fn endpoint(base: &str, what: &str) -> io::Result<Url> {
    let url = Url::parse(&format!(
        "{}/machines/v1/{what}",
        base.trim_end_matches('/')
    ))
    .map_err(|e| io::Error::other(format!("{base}: {e}")))?;
    let host = url.host_str().unwrap_or_default();
    let loopback = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match url.scheme() {
        "https" => Ok(url),
        "http" if loopback => Ok(url),
        _ => Err(io::Error::other(format!("{base}: not an https address"))),
    }
}

/// `value` as it is signed and sent.
pub fn json(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("plain data")
}

/// Sends what the machine signs.
pub struct Sender {
    client: Client,
    key: SigningKey,
    enrol: Url,
    inventory: Url,
    api_report: Url,
    watcher_report: Url,
}

impl Sender {
    /// # Errors
    /// An address of the configuration that is refused by [`endpoint`].
    pub fn new(config: &Config, key: SigningKey) -> io::Result<Sender> {
        let client = Client::builder()
            .tls_backend_preconfigured(tls_config()?)
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            // A minute between two requests: a kept connection is often dead.
            .pool_max_idle_per_host(0)
            .timeout(TIMEOUT)
            .build()
            .map_err(io::Error::other)?;
        Ok(Sender {
            client,
            key,
            enrol: endpoint(&config.api_url, "enrol")?,
            inventory: endpoint(&config.api_url, "inventory")?,
            api_report: endpoint(&config.api_url, "report")?,
            watcher_report: endpoint(&config.watcher_url, "report")?,
        })
    }

    /// The machine's public key, base64url.
    pub fn public_key(&self) -> String {
        BASE64URL_NOPAD.encode(self.key.verifying_key().as_bytes())
    }

    /// Asks to be known: the machine's identifier.
    pub async fn enrol(&self, enrolment: &Enrolment) -> io::Result<String> {
        let mut answer = self
            .post(&self.enrol, Kind::Enrolment, "", json(enrolment))
            .await?;
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err(io::Error::other("the answer is too long"));
            }
            body.extend_from_slice(&chunk);
        }
        // The answer is never quoted.
        serde_json::from_slice(&body)
            .ok()
            .map(|Enrolled { machine }| machine)
            .filter(|id| is_machine_id(id))
            .ok_or_else(|| io::Error::other("the answer is not an identifier"))
    }

    /// Sends one report to both, at the same time. One that does not arrive
    /// is lost: the next one follows in a minute.
    pub async fn report(&self, machine: &str, report: &Report) {
        let body = json(report);
        // An answer is dropped at once, unread: it must not hold the other.
        let send = async |url, body| {
            let answer = self.post(url, Kind::Report, machine, body).await;
            answer.map(drop)
        };
        let (api, watcher) = tokio::join!(
            send(&self.api_report, body.clone()),
            send(&self.watcher_report, body),
        );
        for (whom, sent) in [("the API", api), ("the watcher", watcher)] {
            if let Err(e) = sent {
                warn!("report not received by {whom}: {e}");
            }
        }
    }

    /// Sends the inventory to the API; whether it was accepted.
    pub async fn inventory(&self, machine: &str, body: Vec<u8>) -> bool {
        let sent = self
            .post(&self.inventory, Kind::Inventory, machine, body)
            .await;
        if let Err(e) = &sent {
            warn!("inventory not received: {e}");
        }
        sent.is_ok()
    }

    /// Posts a signed body. The answer's status must be a success; its body
    /// is not read here.
    async fn post(
        &self,
        url: &Url,
        kind: Kind,
        machine: &str,
        body: Vec<u8>,
    ) -> io::Result<Response> {
        let mut request = self
            .client
            .post(url.clone())
            .header("content-type", "application/json")
            .header(SIGNATURE_HEADER, sign(kind, machine, &body, &self.key));
        if kind != Kind::Enrolment {
            request = request.header(MACHINE_HEADER, machine);
        }
        let answer = request.body(body).send().await.map_err(failed)?;
        if answer.status().is_success() {
            Ok(answer)
        } else {
            Err(io::Error::other(format!("status {}", answer.status())))
        }
    }
}

/// A request's error with its causes: alone, it only says that the request
/// failed.
fn failed(error: reqwest::Error) -> io::Error {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(e) = cause {
        text = format!("{text}: {e}");
        cause = e.source();
    }
    io::Error::other(text)
}

/// `ring`, webpki roots, HTTP/1.1.
fn tls_config() -> io::Result<rustls::ClientConfig> {
    // As in `barking_proto::tls`, whose dependencies (QUIC, blind signatures)
    // stay out of this program.
    #[expect(
        deprecated,
        reason = "classic key exchange only: ring has no hybrid one"
    )]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tls)
}
