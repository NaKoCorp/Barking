use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rand::SeedableRng;
use rand::rngs::StdRng;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// A TLS server on 127.0.0.1 with a self-signed certificate, giving every
/// request the same raw reply.
struct Site {
    url: Url,
    cert: CertificateDer<'static>,
    connections: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Site {
    async fn start(reply: impl Into<Vec<u8>>) -> Site {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()])
            .unwrap()
            .self_signed(&key)
            .unwrap()
            .der()
            .clone();
        let provider = Arc::new(barking_proto::tls::ring_provider());
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let site = Site {
            url: Url::parse(&format!("https://127.0.0.1:{port}/relays/list.json")).unwrap(),
            cert,
            connections: Arc::default(),
            requests: Arc::default(),
        };
        let (connections, requests) = (site.connections.clone(), site.requests.clone());
        let reply = reply.into();
        tokio::spawn(async move {
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                connections.fetch_add(1, Ordering::SeqCst);
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    continue;
                };
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    match tls.read_u8().await {
                        Ok(b) => request.push(b),
                        Err(_) => break,
                    }
                }
                requests
                    .lock()
                    .unwrap()
                    .push(String::from_utf8(request).unwrap());
                // The client may leave before the end of a body too large.
                let _ = tls.write_all(&reply).await;
                let _ = tls.shutdown().await;
            }
        });
        site
    }

    /// A transport that trusts this site and may fetch its URL.
    fn transport(&self) -> HttpsListTransport {
        HttpsListTransport::trusting(vec![self.url.clone()], self.cert.clone())
    }
}

fn reply(head: &str, body: &[u8]) -> Vec<u8> {
    [format!("HTTP/1.1 {head}\r\n\r\n").as_bytes(), body].concat()
}

#[tokio::test]
async fn the_site_gives_the_list_and_learns_nothing() {
    let site = Site::start(reply("200 OK\r\nContent-Length: 4", b"list")).await;
    let r = site.transport().get(&site.url).await;
    assert_eq!(r, Ok(b"list".to_vec()));
    // Not a valid list, but the site did answer.
    assert!(site_reached(&r) && contacted(&r));

    let requests = site.requests.lock().unwrap();
    let mut lines: Vec<String> = requests[0]
        .trim_end()
        .lines()
        .map(str::to_lowercase)
        .collect();
    lines[1..].sort_unstable();
    let host = format!("host: 127.0.0.1:{}", site.url.port().unwrap());
    assert_eq!(
        lines,
        [
            "get /relays/list.json http/1.1",
            "accept: */*",
            host.as_str(),
            "user-agent: barking",
        ]
    );
}

#[tokio::test]
async fn a_url_outside_the_table_is_refused_before_any_connection() {
    let site = Site::start(reply("200 OK\r\nContent-Length: 4", b"list")).await;
    let t = site.transport();
    let port = site.url.port().unwrap();
    for url in [
        format!("https://127.0.0.1:{port}/relays/other.json"),
        format!("https://127.0.0.1:{port}/relays/list.json?id=1"),
        format!("https://127.0.0.1:{port}/"),
        format!("http://127.0.0.1:{port}/relays/list.json"),
    ] {
        let r = t.get(&Url::parse(&url).unwrap()).await;
        assert_eq!(r, Err(ListFetchError::NotConnected), "{url}");
        assert!(!site_reached(&r) && !contacted(&r));
    }
    // In the table, but not HTTPS.
    let plain = Url::parse(&format!("http://127.0.0.1:{port}/relays/list.json")).unwrap();
    let t = HttpsListTransport::trusting(vec![plain.clone()], site.cert.clone());
    assert_eq!(t.get(&plain).await, Err(ListFetchError::NotConnected));
    assert_eq!(site.connections.load(Ordering::SeqCst), 0);
}

/// A hotel's Wi-Fi portal answers in place of the site: a connection
/// problem, not "Internet works".
#[tokio::test]
async fn a_portal_certificate_is_not_the_site() {
    let portal = Site::start(reply("200 OK\r\nContent-Length: 4", b"list")).await;
    // The transport of the app, which trusts the public roots only.
    let t = HttpsListTransport::new(vec![portal.url.clone()]);
    let r = t.get(&portal.url).await;
    assert_eq!(r, Err(ListFetchError::Unreachable));
    assert!(!site_reached(&r));
    // It saw the device's address all the same.
    assert!(contacted(&r));
    assert_eq!(portal.connections.load(Ordering::SeqCst), 1);
    assert!(portal.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_404_is_the_site() {
    let site = Site::start(reply("404 Not Found\r\nContent-Length: 0", b"")).await;
    let r = site.transport().get(&site.url).await;
    assert_eq!(r, Err(ListFetchError::Status(404)));
    assert!(site_reached(&r));
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let target = Site::start(reply("200 OK\r\nContent-Length: 4", b"list")).await;
    let head = format!("302 Found\r\nLocation: {}\r\nContent-Length: 0", target.url);
    let site = Site::start(reply(&head, b"")).await;
    let r = site.transport().get(&site.url).await;
    assert_eq!(r, Err(ListFetchError::Status(302)));
    assert_eq!(site.connections.load(Ordering::SeqCst), 1);
    assert_eq!(target.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_body_above_the_cap_is_refused() {
    let full = vec![b' '; MAX_LIST_BYTES];
    let over = vec![b' '; MAX_LIST_BYTES + 1];
    let announced = format!("200 OK\r\nContent-Length: {}", over.len());
    // Without a length, the body ends with the connection.
    for (head, body, expected) in [
        ("200 OK", &full, Ok(full.clone())),
        ("200 OK", &over, Err(ListFetchError::TooLarge)),
        (announced.as_str(), &over, Err(ListFetchError::TooLarge)),
    ] {
        let site = Site::start(reply(head, body)).await;
        let r = site.transport().get(&site.url).await;
        assert!(r == expected, "{head}, {} bytes", body.len());
        assert!(site_reached(&r));
    }
}

/// What the guide says is not counted: closed before the end of the TLS
/// handshake.
#[tokio::test]
async fn a_connection_closed_during_the_handshake_is_not_counted() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            // The greeting is read, so that the close is a clean one.
            let (mut tcp, _) = listener.accept().await.unwrap();
            let _ = tcp.read(&mut [0; 2048]).await;
        }
    });
    let url = Url::parse(&format!("https://127.0.0.1:{port}/list.json")).unwrap();
    let r = HttpsListTransport::new(vec![url.clone()]).get(&url).await;
    assert_eq!(r, Err(ListFetchError::NotConnected));
    assert!(!contacted(&r));
}

/// A client that cannot be built is no obstacle until a site is asked, and
/// then nothing leaves the device.
#[tokio::test]
async fn the_client_is_built_by_the_first_fetch() {
    static BUILT: AtomicUsize = AtomicUsize::new(0);
    let url = Url::parse("https://site.test/list.json").unwrap();
    let t = HttpsListTransport::building(vec![url.clone()], || {
        BUILT.fetch_add(1, Ordering::SeqCst);
        Err(MediaError::Unreachable)
    });
    assert_eq!(BUILT.load(Ordering::SeqCst), 0);
    for _ in 0..2 {
        assert_eq!(t.get(&url).await, Err(ListFetchError::NotConnected));
    }
    assert_eq!(BUILT.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_refused_connection_is_not_connected() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    };
    let url = Url::parse(&format!("https://127.0.0.1:{port}/list.json")).unwrap();
    let t = HttpsListTransport::new(vec![url.clone()]);
    let r = t.get(&url).await;
    assert_eq!(r, Err(ListFetchError::NotConnected));
    assert!(!site_reached(&r) && !contacted(&r));
}

#[tokio::test(start_paused = true)]
async fn a_silent_site_costs_eight_seconds() {
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let url = Url::parse(&format!("https://127.0.0.1:{port}/list.json")).unwrap();
    let t = HttpsListTransport::new(vec![url.clone()]);
    let start = tokio::time::Instant::now();
    let r = t.get(&url).await;
    assert_eq!(r, Err(ListFetchError::Unreachable));
    assert_eq!(start.elapsed().as_secs(), 8);
}

/// Replies by URL after one second, and the URLs asked with their time.
struct Scripted {
    replies: HashMap<Url, Result<Vec<u8>, ListFetchError>>,
    asked: Mutex<Vec<(Url, u64)>>,
    start: tokio::time::Instant,
}

impl Scripted {
    fn new(replies: impl IntoIterator<Item = (Url, Result<Vec<u8>, ListFetchError>)>) -> Scripted {
        Scripted {
            replies: replies.into_iter().collect(),
            asked: Mutex::default(),
            start: tokio::time::Instant::now(),
        }
    }
}

impl ListTransport for Scripted {
    async fn get(&self, url: &Url) -> Result<Vec<u8>, ListFetchError> {
        let at = self.start.elapsed().as_secs();
        self.asked.lock().unwrap().push((url.clone(), at));
        tokio::time::sleep(Duration::from_secs(1)).await;
        self.replies[url].clone()
    }
}

fn u(name: &str) -> Url {
    Url::parse(&format!("https://{name}.example/list.json")).unwrap()
}

fn signer(n: u8, urls: &[&str]) -> SignerUrls {
    SignerUrls {
        id: [n; 8],
        urls: urls.iter().map(|n| u(n)).collect(),
    }
}

#[tokio::test(start_paused = true)]
async fn signers_are_fetched_together_and_their_urls_in_turn() {
    let t = Scripted::new([
        (u("a1"), Err(ListFetchError::Status(500))),
        (u("a2"), Err(ListFetchError::NotConnected)),
        (u("b"), Ok(b"b".to_vec())),
    ]);
    let signers = [signer(1, &["a1", "a2"]), signer(2, &["b"])];
    let got = fetch_lists(&t, &signers, |_| true, &mut StdRng::seed_from_u64(1)).await;
    // Every failure is told: one URL of the signer did reach a site.
    assert_eq!(got.len(), 3);
    assert!(got.contains(&Err(ListFetchError::Status(500))));
    assert!(got.contains(&Err(ListFetchError::NotConnected)));
    assert!(got.contains(&Ok(b"b".to_vec())));
    let mut times: Vec<u64> = t.asked.lock().unwrap().iter().map(|(_, at)| *at).collect();
    times.sort_unstable();
    assert_eq!(times, [0, 0, 1]);

    assert!(
        fetch_lists(&t, &[], |_| true, &mut StdRng::seed_from_u64(1))
            .await
            .is_empty()
    );
}

#[tokio::test(start_paused = true)]
async fn a_list_received_ends_its_signer_in_random_order() {
    let mut first = HashMap::new();
    for seed in 0..60 {
        let t = Scripted::new(["a1", "a2", "a3"].map(|n| (u(n), Ok(n.into()))));
        let signers = [signer(1, &["a1", "a2", "a3"])];
        let got = fetch_lists(&t, &signers, |_| true, &mut StdRng::seed_from_u64(seed)).await;
        let asked = t.asked.into_inner().unwrap();
        assert_eq!((got.len(), asked.len()), (1, 1));
        *first.entry(asked[0].0.clone()).or_insert(0) += 1;
    }
    assert_eq!(first.len(), 3, "every URL comes first at times: {first:?}");
}

/// A host serving a stale or tampered file does not hide the next one.
#[tokio::test(start_paused = true)]
async fn a_refused_file_moves_on_to_the_next_url() {
    let mut refused_first = 0;
    for seed in 0..20 {
        let t = Scripted::new([
            (u("bad"), Ok(b"bad".to_vec())),
            (u("good"), Ok(b"good".to_vec())),
        ]);
        let signers = [signer(1, &["bad", "good"])];
        let valid = |b: &[u8]| b == b"good";
        let got = fetch_lists(&t, &signers, valid, &mut StdRng::seed_from_u64(seed)).await;
        let asked: Vec<Url> = t
            .asked
            .into_inner()
            .unwrap()
            .into_iter()
            .map(|a| a.0)
            .collect();
        if asked[0] == u("bad") {
            refused_first += 1;
            assert_eq!(asked, [u("bad"), u("good")]);
            // The refused file stays in the results: its site was reached.
            assert_eq!(got, [Ok(b"bad".to_vec()), Ok(b"good".to_vec())]);
            assert!(site_reached(&got[0]) && contacted(&got[0]));
        } else {
            // A valid file ends the search.
            assert_eq!(asked, [u("good")]);
            assert_eq!(got, [Ok(b"good".to_vec())]);
        }
    }
    assert!((1..20).contains(&refused_first), "{refused_first}");
}

#[test]
fn signer_urls_are_those_of_the_table() {
    let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]).verifying_key();
    let signer = Signer {
        name: "test",
        key: key.to_bytes(),
        urls: &["https://a.test/list.json", "no url"],
    };
    // No point of the curve has this encoding.
    let bad_key = Signer {
        key: [2; 32],
        ..signer
    };
    assert!(VerifyingKey::from_bytes(&bad_key.key).is_err());
    let got = urls_of(&[signer, bad_key]);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, key_id(&key));
    assert_eq!(
        got[0].urls,
        [Url::parse("https://a.test/list.json").unwrap()]
    );
    assert_eq!(signer_urls().len(), SIGNERS.len());
}

/// A client that accepts private addresses never contacts a real site.
#[test]
fn a_private_client_uses_no_signer() {
    let (urls, keys) = signers_for(true);
    assert!(urls.is_empty() && keys.is_empty());
    let (urls, keys) = signers_for(false);
    assert_eq!((urls.len(), keys.len()), (SIGNERS.len(), SIGNERS.len()));
}
