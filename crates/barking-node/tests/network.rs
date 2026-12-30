//! Network integration: a real QUIC node on 127.0.0.1 (free port), the
//! `barking-proto` client, and rigged peers for the hostile cases.

use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_core::{Core, ReceiveOutcome};
use barking_node::limits::LimitConfig;
use barking_node::server::{self, ServerConfig, ServerStats};
use barking_node::{NodeStore, Policy};
use barking_packet::{DEFAULT_HOPS, Kind, MailboxId, Packet, PacketId, Tier};
use barking_proto::client::{self, Client, ClientError, Session};
use barking_proto::frame::{self, MAX_REQUEST_BYTES};
use barking_proto::slot::ProofParams;
use barking_proto::{ErrorReason, NodeId, PROTOCOL_VERSION, Request, Response, tls};
use ed25519_dalek::SigningKey;
use rand::SeedableRng;
use rand::rngs::StdRng;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;

/// Generous timeout for any test wait.
const LONG: Duration = Duration::from_secs(20);
/// Reduced difficulty for fast tests.
const TEST_BITS: u8 = 8;

/// Precomputed puzzle-solving keys: each test runs in its own process
/// under cargo-nextest, so a key drawn at run time would cost every test.
fn key(n: usize) -> SigningKey {
    barking_node::testing::key(n)
}

fn id_of(k: &SigningKey) -> NodeId {
    NodeId::from_public_key(&k.verifying_key())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn policy() -> Policy {
    Policy {
        pow_bits: TEST_BITS,
        ..Policy::default()
    }
}

struct Node {
    addr: SocketAddr,
    id: NodeId,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<barking_node::Result<()>>,
}

impl Node {
    async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        timeout(LONG, self.task).await.unwrap().unwrap().unwrap();
    }
}

fn start_with(
    db: &Path,
    key: SigningKey,
    policy: Policy,
    tweak: impl FnOnce(&mut ServerConfig),
) -> Node {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = socket.local_addr().unwrap();
    let id = id_of(&key);
    let mut cfg = ServerConfig::new(vec![socket], key);
    // The slot writes below carry a light slot proof (`slot_put`).
    cfg.slot_proof = ProofParams::LIGHT;
    tweak(&mut cfg);
    let store = NodeStore::open(db).unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(server::run(cfg, store, policy, async move {
        let _ = rx.await;
    }));
    Node {
        addr,
        id,
        stop: Some(tx),
        task,
    }
}

fn start(db: &Path) -> Node {
    start_with(db, key(0), policy(), |_| {})
}

fn db() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("node.db");
    (d, p)
}

/// Valid synthetic message packet (tier S) in mailbox `mb`.
fn message(n: u32, mb: u8) -> Vec<u8> {
    message_tier(n, mb, Tier::S)
}

/// Expiry fixed once and for all: the same packet has the same bytes
/// from one call to the next.
fn expiry() -> u32 {
    static E: OnceLock<u32> = OnceLock::new();
    *E.get_or_init(|| u32::try_from(now() + 86_400).unwrap())
}

fn message_tier(n: u32, mb: u8, tier: Tier) -> Vec<u8> {
    let mut id = [0u8; 16];
    id[..4].copy_from_slice(&n.to_le_bytes());
    id[4] = mb;
    Packet {
        kind: Kind::Message,
        hops: DEFAULT_HOPS,
        tier,
        id: PacketId(id),
        expires_at: expiry(),
        mailbox: MailboxId([mb; 16]),
        payload: vec![n as u8; 16],
    }
    .encode()
}

async fn raw_stream(conn: &quinn::Connection, bytes: &[u8], finish: bool) -> Vec<u8> {
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    // The node may cut the stream during the send: errors ignored.
    let _ = send.write_all(bytes).await;
    if finish {
        let _ = send.finish();
    }
    timeout(LONG, recv.read_to_end(1 << 21))
        .await
        .expect("the node must close the stream")
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deposit_then_fetch_roundtrip() {
    let (_d, path) = db();
    let node = start(&path);
    let t = now();
    let mut rng = StdRng::seed_from_u64(7);

    let dir = tempfile::tempdir().unwrap();
    let (mut alice, _) =
        Core::create(&dir.path().join("a.db"), &[1; 32], "alice", t, &mut rng).unwrap();
    let (mut bob, _) =
        Core::create(&dir.path().join("b.db"), &[2; 32], "bob", t, &mut rng).unwrap();
    let ca = alice.contact_card("Alice").unwrap();
    let cb = bob.contact_card("Bob").unwrap();
    let bob_fp = alice.add_contact(&cb, Some("bob"), t, &mut rng).unwrap();
    bob.add_contact(&ca, Some("alice"), t, &mut rng).unwrap();

    let packets = alice.send_text(&bob_fp, "hello Bob", t, &mut rng).unwrap();
    let mut sa = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(sa.node_id(), node.id);
    assert_eq!(sa.pow_bits(), TEST_BITS);
    for p in &packets {
        assert_eq!(sa.deposit(&p.encode()).await.unwrap(), Ok(()));
    }

    let mut sb = Client::connect(node.addr, node.id).await.unwrap();
    let items = sb.fetch(&bob.watched_mailboxes(t).unwrap()).await.unwrap();
    assert!(!items.is_empty());
    let mut acks = Vec::new();
    let mut text = None;
    for it in &items {
        if let ReceiveOutcome::Message { text: m, ack, .. } =
            bob.receive(it, "node", t, &mut rng).unwrap()
        {
            text = Some(m);
            acks.push(ack);
        }
    }
    assert_eq!(text.as_deref(), Some("hello Bob"));
    for a in &acks {
        assert_eq!(sb.deposit(&a.encode()).await.unwrap(), Ok(()));
    }

    // The ack deleted the copy: Alice now fetches only the ack.
    let items = sa
        .fetch(&alice.watched_mailboxes(t).unwrap())
        .await
        .unwrap();
    let got_ack = items.iter().any(|it| {
        matches!(
            alice.receive(it, "node", t, &mut rng).unwrap(),
            ReceiveOutcome::AckReceived { .. }
        )
    });
    assert!(got_ack);
    let again = sb.fetch(&bob.watched_mailboxes(t).unwrap()).await.unwrap();
    assert!(packets.iter().all(|p| !again.contains(&p.encode())));
    node.stop().await;
}

/// Anti-abuse lot 1.5: the frank travels inside the sealed envelope, so a
/// node sees the same packets as before: each one exactly its tier's size,
/// accepted, and served back byte for byte. An empty text (S), a short one
/// (M), the longest (L) and the acks (S).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn franked_packets_keep_their_tier_sizes() {
    let (_d, path) = db();
    let node = start(&path);
    let t = now();
    let mut rng = StdRng::seed_from_u64(11);
    let dir = tempfile::tempdir().unwrap();
    let (mut alice, _) =
        Core::create(&dir.path().join("a.db"), &[1; 32], "alice", t, &mut rng).unwrap();
    let (mut bob, _) =
        Core::create(&dir.path().join("b.db"), &[2; 32], "bob", t, &mut rng).unwrap();
    let ca = alice.contact_card("Alice").unwrap();
    let cb = bob.contact_card("Bob").unwrap();
    let bob_fp = alice.add_contact(&cb, Some("bob"), t, &mut rng).unwrap();
    let alice_fp = bob.add_contact(&ca, Some("alice"), t, &mut rng).unwrap();
    // One exchange first: a session opening is never sent below tier L.
    for p in alice.send_text(&bob_fp, "a", t, &mut rng).unwrap() {
        bob.receive(&p.encode(), "t", t, &mut rng).unwrap();
    }
    for p in bob.send_text(&alice_fp, "b", t, &mut rng).unwrap() {
        alice.receive(&p.encode(), "t", t, &mut rng).unwrap();
    }

    let longest = "x".repeat(barking_core::envelope::MAX_TEXT_LEN);
    let mut packets = Vec::new();
    for text in ["", "salut", longest.as_str()] {
        packets.extend(alice.send_text(&bob_fp, text, t, &mut rng).unwrap());
    }
    let mut tiers = std::collections::BTreeSet::new();
    let mut sa = Client::connect(node.addr, node.id).await.unwrap();
    for p in &packets {
        let bytes = p.encode();
        assert_eq!(bytes.len(), p.tier.size());
        assert_eq!(sa.deposit(&bytes).await.unwrap(), Ok(()));
        tiers.insert(p.tier as u8);
    }
    let mut sb = Client::connect(node.addr, node.id).await.unwrap();
    let items = sb.fetch(&bob.watched_mailboxes(t).unwrap()).await.unwrap();
    for p in &packets {
        assert!(items.contains(&p.encode()));
    }
    let mut texts = Vec::new();
    for it in &items {
        if let ReceiveOutcome::Message { text, ack, .. } =
            bob.receive(it, "node", t, &mut rng).unwrap()
        {
            texts.push(text);
            let bytes = ack.encode();
            assert_eq!((ack.tier, bytes.len()), (Tier::S, Tier::S.size()));
            assert_eq!(sb.deposit(&bytes).await.unwrap(), Ok(()));
            tiers.insert(ack.tier as u8);
        }
    }
    assert_eq!(texts.len(), 3);
    assert_eq!(
        tiers.into_iter().collect::<Vec<_>>(),
        [Tier::S as u8, Tier::M as u8, Tier::L as u8]
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_node_id_refused_by_client() {
    let (_d, path) = db();
    // The node presents a valid self-signed certificate, but for another
    // identifier (puzzle solved): man in the middle refused.
    let node = start_with(&path, key(1), policy(), |_| {});
    let r = Client::connect(node.addr, id_of(&key(0))).await;
    assert!(matches!(r, Err(ClientError::Connect(_))), "{:?}", r.err());
    // Control: the right identifier passes.
    Client::connect(node.addr, node.id).await.unwrap();
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_id_without_puzzle_refused() {
    let (_d, path) = db();
    let weak = SigningKey::from_bytes(&[9; 32]);
    assert!(!id_of(&weak).puzzle_ok());
    let node = start_with(&path, weak, policy(), |_| {});
    let r = Client::connect(node.addr, node.id).await;
    assert!(matches!(r, Err(ClientError::Connect(_))), "{:?}", r.err());
    node.stop().await;
}

/// Rigged peer: presents the real node's certificate `victim` but signs the
/// TLS handshake with another key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stolen_certificate_without_key_refused() {
    let victim = key(0);
    let attacker = SigningKey::from_bytes(&[3; 32]);
    let cert = tls::self_signed_cert(&victim);
    let der = tls::pkcs8_der(&attacker);
    let signer = rustls::crypto::ring::sign::any_eddsa_type(
        &rustls::pki_types::PrivatePkcs8KeyDer::from(&der[..]),
    )
    .unwrap();
    let certified = Arc::new(rustls::sign::CertifiedKey::new(vec![cert], signer));
    #[derive(Debug)]
    struct Fixed(Arc<rustls::sign::CertifiedKey>);
    impl rustls::server::ResolvesServerCert for Fixed {
        fn resolve(
            &self,
            _: rustls::server::ClientHello<'_>,
        ) -> Option<Arc<rustls::sign::CertifiedKey>> {
            Some(self.0.clone())
        }
    }
    // Same key exchange group as the real node: only the signature differs.
    let mut cfg =
        rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::CryptoProvider {
            kx_groups: vec![tls::X25519MLKEM768],
            ..tls::ring_provider()
        }))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Fixed(certified)));
    cfg.alpn_protocols = vec![barking_proto::ALPN.to_vec()];
    let qcfg = quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(cfg).unwrap(),
    ));
    let ep = quinn::Endpoint::server(qcfg, "127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = ep.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        if let Some(inc) = ep.accept().await {
            let _ = inc.await;
        }
    });
    let r = Client::connect(addr, id_of(&victim)).await;
    assert!(matches!(r, Err(ClientError::Connect(_))), "{:?}", r.err());
    srv.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_version_refused() {
    let (_d, path) = db();
    // A default node (minimum protocol version 2) no longer accepts version 1.
    let node = start(&path);
    // A raw version-1 request: `Error(VersionTooOld)`, then closing.
    let (_ep, conn) = client::open_connection(node.addr, node.id).await.unwrap();
    let resp = client::request(
        &conn,
        &Request::Hello {
            version: 1,
            min_version: 1,
        },
    )
    .await
    .unwrap();
    assert_eq!(resp, Response::Error(ErrorReason::VersionTooOld));
    timeout(LONG, conn.closed()).await.unwrap();
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hello_v8_is_refused() {
    // Protocol 9 is the oldest a node serves: an older peer is told so.
    let (_d, path) = db();
    let node = start(&path);
    for (version, min_version) in [(2, 2), (8, 2), (8, 8)] {
        let (_ep, conn) = client::open_connection(node.addr, node.id).await.unwrap();
        let resp = client::request(
            &conn,
            &Request::Hello {
                version,
                min_version,
            },
        )
        .await
        .unwrap();
        assert_eq!(resp, Response::Error(ErrorReason::VersionTooOld));
        conn.close(0u32.into(), b"");
    }
    // A peer that reaches 9 is served: the node announces its own
    // version and its minimum, 9.
    let (_ep, conn) = client::open_connection(node.addr, node.id).await.unwrap();
    let resp = client::request(
        &conn,
        &Request::Hello {
            version: 9,
            min_version: 2,
        },
    )
    .await
    .unwrap();
    match resp {
        Response::Hello {
            version,
            min_version,
            node_id,
            ..
        } => {
            assert_eq!(version, PROTOCOL_VERSION);
            assert_eq!(min_version, 9);
            assert_eq!(node_id, node.id);
        }
        other => panic!("expected Hello, got {other:?}"),
    }
    conn.close(0u32.into(), b"");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_refuses_node_below_v7() {
    // A node that only speaks protocol 2 is refused by the client.
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.version = 2;
        c.min_version = 2;
    });
    let err = timeout(LONG, Client::connect(node.addr, node.id))
        .await
        .unwrap()
        .err()
        .expect("refused");
    assert!(matches!(err, ClientError::Version), "{err:?}");
    node.stop().await;
    // The default node speaks 7 and understands `SubscribeOwned`.
    let (_d, path) = db();
    let node = start(&path);
    let s = timeout(LONG, Client::connect(node.addr, node.id))
        .await
        .unwrap()
        .unwrap();
    assert!(s.owner_proof_supported());
    s.close().await;
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_before_hello_refused() {
    let (_d, path) = db();
    let node = start(&path);
    let (_ep, conn) = client::open_connection(node.addr, node.id).await.unwrap();
    let resp = client::request(
        &conn,
        &Request::Fetch {
            mailboxes: vec![MailboxId([1; 16])],
            cursor: None,
            max_bytes: 1 << 20,
        },
    )
    .await
    .unwrap();
    assert_eq!(resp, Response::Error(ErrorReason::Malformed));
    timeout(LONG, conn.closed()).await.unwrap();
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hello_timeout_and_idle_close_connection() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.hello_timeout = Duration::from_millis(500);
        c.idle_timeout = Duration::from_millis(800);
    });
    // No Hello: closed.
    let (_ep, conn) = client::open_connection(node.addr, node.id).await.unwrap();
    timeout(LONG, conn.closed()).await.unwrap();
    // Hello then silence: closed for inactivity.
    let s = Client::connect(node.addr, node.id).await.unwrap();
    timeout(LONG, s.connection().closed()).await.unwrap();
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_or_truncated_frame_closes_stream() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.request_timeout = Duration::from_millis(500);
    });
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let conn = s.connection().clone();

    // Announced length beyond 64 KiB: stream closed without a response.
    let mut big = ((MAX_REQUEST_BYTES + 1) as u32).to_be_bytes().to_vec();
    big.extend_from_slice(&[0u8; 1024]);
    assert!(raw_stream(&conn, &big, true).await.is_empty());
    // 4 GiB announced: no buffer, stream closed.
    assert!(
        raw_stream(&conn, &u32::MAX.to_be_bytes(), false)
            .await
            .is_empty()
    );
    // Truncated frame (the client cuts in the middle).
    let mut cut = 100u32.to_be_bytes().to_vec();
    cut.extend_from_slice(&[0u8; 10]);
    assert!(raw_stream(&conn, &cut, true).await.is_empty());
    // Truncated frame without end of stream: cut by the read timeout.
    assert!(raw_stream(&conn, &cut, false).await.is_empty());
    // Corps invalide : `Error(Malformed)`.
    let mut junk = 3u32.to_be_bytes().to_vec();
    junk.extend_from_slice(&[0xff; 3]);
    let resp = raw_stream(&conn, &junk, true).await;
    let mut r = &resp[..];
    assert_eq!(
        frame::read::<Response>(&mut r, frame::MAX_RESPONSE_BYTES)
            .await
            .unwrap(),
        Response::Error(ErrorReason::Malformed)
    );

    // The same connection and a second connection are still served.
    assert_eq!(
        s.request(&Request::Ping { from: None }).await.unwrap(),
        Response::Error(ErrorReason::Unsupported)
    );
    let mut s2 = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(s2.deposit(&message(1, 1)).await.unwrap(), Ok(()));
    assert_eq!(
        s2.fetch(&[MailboxId([1; 16])]).await.unwrap(),
        vec![message(1, 1)]
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rate_limited() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 1;
        c.limits.burst = 5;
    });
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let mut seen = Vec::new();
    for _ in 0..20 {
        seen.push(s.request(&Request::Ping { from: None }).await.unwrap());
    }
    assert_eq!(seen[0], Response::Error(ErrorReason::Unsupported));
    assert!(seen.contains(&Response::Error(ErrorReason::RateLimited)));
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn byte_rate_limited() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.bytes_per_sec = 1_000;
        c.limits.burst = 2;
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    let mut refused = false;
    for n in 0..20 {
        if s.deposit(&message(n, 2)).await.unwrap() == Err(ErrorReason::RateLimited) {
            refused = true;
            break;
        }
    }
    assert!(refused);
    node.stop().await;
}

/// F25: the node advertises no datagram frame, so no datagram buffer can be
/// filled by a peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_refuses_datagrams() {
    let (_d, path) = db();
    let node = start(&path);
    let session = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(session.connection().max_datagram_size(), None);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn too_many_connections_per_ip() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.max_connections_per_ip = 2;
    });
    let a = Client::connect(node.addr, node.id).await.unwrap();
    let _b = Client::connect(node.addr, node.id).await.unwrap();
    let r = Client::connect(node.addr, node.id).await;
    // Refused explicitly (QUIC CONNECTION_REFUSED), not left to time out.
    assert!(
        matches!(r, Err(ClientError::ConnectionRefused)),
        "{:?}",
        r.err()
    );
    // A slot frees up on close.
    a.close().await;
    let deadline = tokio::time::Instant::now() + LONG;
    loop {
        if Client::connect(node.addr, node.id).await.is_ok() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dht_requests_unsupported() {
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    for req in [
        Request::Ping { from: None },
        Request::FindNode {
            target: [1; 32],
            from: None,
        },
        Request::Store {
            packet: message(1, 1),
            pow: 0,
            admission: None,
        },
        Request::FindValue {
            mailbox: MailboxId([1; 16]),
            cursor: None,
        },
    ] {
        assert_eq!(
            s.request(&req).await.unwrap(),
            Response::Error(ErrorReason::Unsupported)
        );
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reader_sees_committed_deposit() {
    let (_d, path) = db();
    let node = start(&path);
    let mut writer = Client::connect(node.addr, node.id).await.unwrap();
    let mut reader = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..5 {
        assert_eq!(writer.deposit(&message(n, 4)).await.unwrap(), Ok(()));
        // Fetched by another connection right after the `Ok`.
        let items = reader.fetch(&[MailboxId([4; 16])]).await.unwrap();
        assert_eq!(items, (0..=n).map(|k| message(k, 4)).collect::<Vec<_>>());
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_keeps_confirmed_deposits() {
    let (_d, path) = db();
    let node = start(&path);
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..5 {
        assert_eq!(s.deposit(&message(n, 3)).await.unwrap(), Ok(()));
    }
    drop(s);
    // Abrupt shutdown: the server task is abandoned without clean closing.
    node.task.abort();
    let _ = node.task.await;

    let node = start(&path);
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    let items = s.fetch(&[MailboxId([3; 16])]).await.unwrap();
    assert_eq!(items, (0..5).map(|n| message(n, 3)).collect::<Vec<_>>());
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deposit_retries_progressive_pow() {
    let (_d, path) = db();
    // Base difficulty 4: beyond 64 packets the mailbox requires 5,
    // beyond 128, 6. The client raises its proof on `PowTooWeak`.
    let node = start_with(
        &path,
        key(0),
        Policy {
            pow_bits: 4,
            ..Policy::default()
        },
        |c| c.limits.requests_per_sec = 10_000,
    );
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..200 {
        assert_eq!(s.deposit(&message(n, 4)).await.unwrap(), Ok(()), "n={n}");
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_splits_mailboxes_and_pages() {
    let (_d, path) = db();
    let node = start(&path);
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    let boxes: Vec<MailboxId> = (0..150u8).map(|n| MailboxId([n; 16])).collect();
    for n in [0u8, 63, 64, 149] {
        assert_eq!(s.deposit(&message(u32::from(n), n)).await.unwrap(), Ok(()));
    }
    let items = s.fetch(&boxes).await.unwrap();
    assert_eq!(items.len(), 4);
    assert!(!s.last_fetch_truncated());
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Complete);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_with_excessive_pow_refused() {
    let (_d, path) = db();
    let node = start_with(
        &path,
        key(0),
        Policy {
            pow_bits: 25,
            ..Policy::default()
        },
        |_| {},
    );
    let r = timeout(LONG, node.task).await.unwrap().unwrap();
    assert!(r.is_err());
}

/// A genuine encoded packet of `tier` (empty payload) for `mailbox`, with a
/// fresh id and a far expiry: what a node serves in a fetch page.
fn fake_packet(tier: Tier, mailbox: MailboxId) -> Vec<u8> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut p = vec![0; tier.size()];
    p[3] = tier as u8;
    p[4..12].copy_from_slice(&n.to_be_bytes());
    p[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
    p[24..40].copy_from_slice(&mailbox.0);
    assert!(Packet::decode(&p).is_ok());
    p
}

fn packets(tier: Tier, mailbox: MailboxId, n: usize) -> Vec<Vec<u8>> {
    (0..n).map(|_| fake_packet(tier, mailbox)).collect()
}

/// The mailbox the fake-node tests ask for.
const MB: MailboxId = MailboxId([1; 16]);

/// Fake node: authentic TLS (key `k`), responses supplied by `answer`.
fn fake_node(
    k: SigningKey,
    answer: impl Fn(Request) -> Option<Response> + Send + Sync + 'static,
) -> (SocketAddr, JoinHandle<()>) {
    slow_fake_node(k, move |req| (answer(req), Duration::ZERO))
}

/// `fake_node` answering (or cutting the stream) after the delay given
/// with each answer, as a slow link or a node's write deadline would.
fn slow_fake_node(
    k: SigningKey,
    answer: impl Fn(Request) -> (Option<Response>, Duration) + Send + Sync + 'static,
) -> (SocketAddr, JoinHandle<()>) {
    let ep = quinn::Endpoint::server(tls::quinn_server_config(&k), "127.0.0.1:0".parse().unwrap())
        .unwrap();
    let addr = ep.local_addr().unwrap();
    let answer = Arc::new(answer);
    let h = tokio::spawn(async move {
        while let Some(inc) = ep.accept().await {
            let answer = answer.clone();
            tokio::spawn(async move {
                let Ok(conn) = inc.await else { return };
                while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                    let Ok(req) = frame::read::<Request>(&mut recv, MAX_REQUEST_BYTES).await else {
                        return;
                    };
                    let (resp, delay) = answer(req);
                    tokio::time::sleep(delay).await;
                    match resp {
                        Some(resp) => {
                            let _ = frame::write(&mut send, &resp, frame::MAX_RESPONSE_BYTES).await;
                            let _ = send.finish();
                        }
                        // Stream cut, like a node whose write deadline expires.
                        None => {
                            let _ = send.reset(1u32.into());
                        }
                    }
                }
            });
        }
    });
    (addr, h)
}

fn hello(k: &SigningKey, pow_bits: u8) -> Response {
    Response::Hello {
        version: PROTOCOL_VERSION,
        min_version: PROTOCOL_VERSION,
        node_id: id_of(k),
        pow_bits,
        limits: barking_proto::Limits {
            max_mailboxes_per_fetch: 64,
            max_request_bytes: MAX_REQUEST_BYTES as u32,
            max_response_bytes: frame::MAX_RESPONSE_BYTES as u32,
            wake: false,
            max_chunk_bytes: 0,
        },
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_rejects_excessive_pow_bits() {
    let k = key(0);
    let h = hello(&k, 30);
    let (addr, srv) = fake_node(k.clone(), move |_| Some(h.clone()));
    let r = Client::connect(addr, id_of(&k)).await;
    assert!(matches!(r, Err(ClientError::Protocol(_))), "{:?}", r.err());
    srv.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_caps_hostile_pagination() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { cursor, .. } => Response::Items {
                items: packets(Tier::S, MB, 100),
                next: Some(cursor.unwrap_or(0) + 1),
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let items = timeout(LONG, s.fetch(&[MailboxId([1; 16])]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(items.len(), client::MAX_FETCH_ITEMS);
    assert!(s.last_fetch_truncated());
    // Pages of 800 bytes announcing more: the node paces them.
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced);
    srv.abort();
}

/// F13: 10 pages of 1,024 one-byte items would reach the 10,000-item client
/// cap and be graded `ClientLimit` (a success for the node): junk items are a
/// violation, the pickup stops `Paced` without taking them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn junk_pages_grade_paced_not_client_limit() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { cursor, .. } => Response::Items {
                items: vec![vec![1]; 1_024],
                next: Some(cursor.unwrap_or(0) + 1),
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let items = timeout(LONG, s.fetch(&[MailboxId([1; 16])]))
        .await
        .unwrap()
        .unwrap();
    assert!(items.is_empty());
    assert!(s.last_fetch_truncated());
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced);
    // Same for an item of the right size that is not a packet.
    srv.abort();
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { .. } => Response::Items {
                items: vec![vec![0xff; Tier::S.size()]],
                next: None,
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let items = timeout(LONG, s.fetch(&[MailboxId([1; 16])]))
        .await
        .unwrap()
        .unwrap();
    assert!(items.is_empty());
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced);
    srv.abort();
}

/// F13 again: well-formed 245-byte packets fill pages for a requested
/// mailbox; the item cap reached through the node's continuations is the
/// node's doing, graded `Paced`, never `ClientLimit`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn valid_shaped_packet_flood_grades_paced() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { cursor, .. } => Response::Items {
                items: packets(Tier::S, MB, 1_024),
                next: Some(cursor.unwrap_or(0) + 1),
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let items = timeout(LONG, s.fetch(&[MB])).await.unwrap().unwrap();
    assert!(items.len() <= client::MAX_FETCH_ITEMS);
    assert!(s.last_fetch_truncated());
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced);
    srv.abort();
}

/// A packet for a mailbox that was not asked for, or a duplicate id:
/// Paced at the first such item, the page not taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_or_duplicate_packets_grade_paced() {
    let dup = fake_packet(Tier::S, MB);
    let cases: Vec<(&str, Vec<Vec<u8>>)> = vec![
        (
            "foreign",
            vec![
                fake_packet(Tier::S, MB),
                fake_packet(Tier::S, MailboxId([9; 16])),
            ],
        ),
        ("duplicate", vec![dup.clone(), dup]),
    ];
    for (name, items) in cases {
        let k = key(0);
        let h = hello(&k, TEST_BITS);
        let (addr, srv) = fake_node(k.clone(), move |req| {
            Some(match req {
                Request::Hello { .. } => h.clone(),
                Request::Fetch { .. } => Response::Items {
                    items: items.clone(),
                    next: None,
                },
                _ => Response::Error(ErrorReason::Unsupported),
            })
        });
        let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
        let got = timeout(LONG, s.fetch(&[MB])).await.unwrap().unwrap();
        assert!(got.is_empty(), "{name}");
        assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced, "{name}");
        srv.abort();
    }
}

fn expired_packet(mailbox: MailboxId) -> Vec<u8> {
    let mut p = fake_packet(Tier::S, mailbox);
    p[20..24].copy_from_slice(&1u32.to_be_bytes());
    p
}

/// Final review I4: an expired packet (a node's purge lagging, or a client
/// clock far ahead) is skipped, not taken, and the page with it is: the
/// valid items arrive and the pickup goes past it instead of stalling.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_item_is_skipped_and_page_taken() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let page1 = vec![
        fake_packet(Tier::S, MB),
        expired_packet(MB),
        fake_packet(Tier::S, MB),
    ];
    let page2 = vec![fake_packet(Tier::S, MB)];
    let want: Vec<Vec<u8>> = vec![page1[0].clone(), page1[2].clone(), page2[0].clone()];
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { cursor: None, .. } => Response::Items {
                items: page1.clone(),
                next: Some(1),
            },
            Request::Fetch { .. } => Response::Items {
                items: page2.clone(),
                next: None,
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let mut resume = client::FetchResume::default();
    let got = timeout(LONG, s.fetch_resumable(&[MB], &mut resume, 1 << 20))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got, want);
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Complete);
    srv.abort();
}

/// Full pages mostly of expired packets count against the node like junk:
/// still taken (nothing stalls), but the pickup they stop at the client's
/// byte budget is graded `Paced`, not `ClientLimit`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mostly_expired_pages_grade_paced_at_a_cap() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { cursor, .. } => Response::Items {
                items: {
                    let mut v: Vec<Vec<u8>> = (1..barking_proto::MAX_PAGE_ITEMS)
                        .map(|_| expired_packet(MB))
                        .collect();
                    v.push(fake_packet(Tier::S, MB));
                    v
                },
                next: Some(cursor.unwrap_or(0) + 1),
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let mut resume = client::FetchResume::default();
    let got = timeout(
        LONG,
        s.fetch_resumable(
            &[MB],
            &mut resume,
            3 * barking_proto::MAX_PAGE_ITEMS * Tier::S.size(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!got.is_empty());
    assert!(got.iter().all(|p| p[20..24] == u32::MAX.to_be_bytes()));
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced);
    srv.abort();
}

/// The byte cap respects `paced`: a node that already paced a page is
/// graded `Paced` when the next page crosses the client's byte budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn over_bytes_respects_paced() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { cursor, .. } => Response::Items {
                // A valid packet, continued far below the page size asked.
                items: vec![fake_packet(Tier::S, MB)],
                next: Some(cursor.unwrap_or(0) + 1),
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let mut resume = client::FetchResume::default();
    let items = timeout(
        LONG,
        s.fetch_resumable(&[MailboxId([1; 16])], &mut resume, Tier::S.size() + 1),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced);
    srv.abort();
}

/// A page holding more items than any node puts in one: protocol error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_rejects_page_beyond_item_cap() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { .. } => Response::Items {
                items: vec![vec![0; 8]; barking_proto::MAX_PAGE_ITEMS + 1],
                next: None,
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let r = timeout(LONG, s.fetch(&[MailboxId([1; 16])])).await.unwrap();
    assert!(matches!(r, Err(ClientError::Protocol(_))), "{r:?}");
    srv.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_caps_page_count() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::Fetch { cursor, .. } => Response::Items {
                items: vec![fake_packet(Tier::S, MB)],
                next: Some(cursor.unwrap_or(0) + 1),
            },
            _ => Response::Error(ErrorReason::Unsupported),
        })
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let items = timeout(Duration::from_secs(60), s.fetch(&[MailboxId([1; 16])]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(items.len(), client::MAX_FETCH_PAGES);
    assert!(s.last_fetch_truncated());
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced);
    srv.abort();
}

/// Connection whose reader barely opens its receive window:
/// responses stay blocked on the node side.
async fn stuck_connection(addr: SocketAddr, id: NodeId) -> (quinn::Endpoint, quinn::Connection) {
    let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls::client_config(id)).unwrap();
    let mut cfg = quinn::ClientConfig::new(Arc::new(crypto));
    let mut t = quinn::TransportConfig::default();
    t.stream_receive_window(2048u32.into())
        .receive_window(8192u32.into());
    cfg.transport_config(Arc::new(t));
    ep.set_default_client_config(cfg);
    let conn = ep.connect(addr, tls::CERT_NAME).unwrap().await.unwrap();
    let r = client::request(
        &conn,
        &Request::Hello {
            version: PROTOCOL_VERSION,
            min_version: PROTOCOL_VERSION,
        },
    )
    .await
    .unwrap();
    assert!(matches!(r, Response::Hello { .. }));
    (ep, conn)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stuck_readers_bounded_by_global_cap() {
    let (_d, path) = db();
    let stats = Arc::new(ServerStats::default());
    const CAP: usize = 2 << 20;
    let st = stats.clone();
    let node = start_with(&path, key(0), policy(), move |c| {
        c.stats = st;
        c.max_response_bytes_in_flight = CAP;
        c.request_timeout = Duration::from_secs(5);
        // Write deadline ≈ request_timeout: short test.
        c.min_send_rate = 1 << 30;
        c.limits.requests_per_sec = 10_000;
        c.limits.bytes_per_sec = 1 << 30;
    });
    // More than one page of L packets in mailbox 9.
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..70 {
        assert_eq!(
            s.deposit(&message_tier(n, 9, Tier::L)).await.unwrap(),
            Ok(())
        );
    }
    // 3 connections × 4 fetch streams never read.
    let fetch = frame::encode(
        &Request::Fetch {
            mailboxes: vec![MailboxId([9; 16])],
            cursor: None,
            max_bytes: 1 << 20,
        },
        MAX_REQUEST_BYTES,
    )
    .unwrap();
    let mut held = Vec::new();
    let mut endpoints = Vec::new();
    for _ in 0..3 {
        let (ep, conn) = stuck_connection(node.addr, node.id).await;
        for _ in 0..4 {
            let (mut send, recv) = conn.open_bi().await.unwrap();
            send.write_all(&fetch).await.unwrap();
            send.finish().unwrap();
            held.push((send, recv));
        }
        endpoints.push((ep, conn));
    }
    // Synchronize on the node's gauge rather than a fixed delay.
    let deadline = tokio::time::Instant::now() + LONG;
    while stats.response_bytes.now() <= 1 << 20 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "blocked streams not reserved"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(stats.response_bytes.peak() <= CAP);
    // Another client is still served.
    let mut other = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(other.deposit(&message(1, 1)).await.unwrap(), Ok(()));
    // Past `request_timeout`, the blocked streams are cut and memory returned.
    let deadline = tokio::time::Instant::now() + LONG;
    while stats.response_bytes.now() != 0 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        other.fetch(&[MailboxId([1; 16])]).await.unwrap(),
        vec![message(1, 1)]
    );
    assert!(stats.response_bytes.peak() <= CAP);
    drop(held);
    drop(endpoints);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn db_queue_bounded_across_connection_churn() {
    let (_d, path) = db();
    let stats = Arc::new(ServerStats::default());
    let st = stats.clone();
    let node = start_with(&path, key(0), policy(), move |c| {
        c.stats = st;
        c.max_db_jobs = 1;
        c.limits.requests_per_sec = 10_000;
    });
    // Enough to make a 64-mailbox fetch non-instantaneous.
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..64u32 {
        assert_eq!(s.deposit(&message(n, n as u8)).await.unwrap(), Ok(()));
    }
    s.close().await;
    let boxes: Vec<MailboxId> = (0..64u8).map(|n| MailboxId([n; 16])).collect();
    let mut limited = 0;
    for round in 0..10u32 {
        let s = Client::connect(node.addr, node.id).await.unwrap();
        let mut reqs = Vec::new();
        for _ in 0..4 {
            let conn = s.connection().clone();
            let req = Request::Fetch {
                mailboxes: boxes.clone(),
                cursor: None,
                max_bytes: 16 * 1024,
            };
            reqs.push(tokio::spawn(
                async move { client::request(&conn, &req).await },
            ));
        }
        if round % 2 == 0 {
            for r in reqs {
                if let Ok(Ok(Response::Error(ErrorReason::RateLimited))) = r.await {
                    limited += 1;
                }
            }
        }
        // Odd rounds: closing while requests are in progress.
        s.close().await;
        assert!(stats.db_jobs.peak() <= 1);
    }
    // Four simultaneous fetches for a single slot: refusals.
    assert!(limited > 0);
    // All connections and their base jobs finish.
    let deadline = tokio::time::Instant::now() + LONG;
    while stats.db_jobs.now() != 0 || stats.connections.now() != 0 {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(stats.db_jobs.peak() <= 1);
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(s.deposit(&message(999, 6)).await.unwrap(), Ok(()));
    node.stop().await;
}

/// Reader that stops the stream (STOP_SENDING): the response is still
/// debited from its byte bucket.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_reader_is_charged() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
        c.limits.bytes_per_sec = 100 * 1024;
        c.limits.burst = 2;
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    // 20 L packets (320 KiB) deposited from another connection (its own
    // bucket, awaited when it is empty).
    let mut filler = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..20 {
        loop {
            match filler.deposit(&message_tier(n, 11, Tier::L)).await.unwrap() {
                Ok(()) => break,
                Err(ErrorReason::RateLimited) => {
                    tokio::time::sleep(Duration::from_millis(100)).await
                }
                Err(e) => panic!("{e:?}"),
            }
        }
    }
    let page = frame::encode(
        &Request::Fetch {
            mailboxes: vec![MailboxId([11; 16])],
            cursor: None,
            max_bytes: 1 << 20,
        },
        MAX_REQUEST_BYTES,
    )
    .unwrap();
    let conn = s.connection().clone();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    send.write_all(&page).await.unwrap();
    send.finish().unwrap();
    recv.stop(7u32.into()).unwrap();
    // The stopped response (~320 KiB) exceeds the bucket's capacity (200 KiB):
    // the following requests are limited until it is refilled.
    let deadline = tokio::time::Instant::now() + LONG;
    loop {
        if s.request(&Request::Ping { from: None }).await.unwrap()
            == Response::Error(ErrorReason::RateLimited)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "stopped response not debited"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _ = s.fetch(&[]).await;
    node.stop().await;
}

/// A page that is too slow (stream cut by the node) is requested again smaller.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_shrinks_page_after_reset() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = asked.clone();
    let (addr, srv) = fake_node(k.clone(), move |req| match req {
        Request::Hello { .. } => Some(h.clone()),
        Request::Fetch {
            cursor, max_bytes, ..
        } => {
            log.lock().unwrap().push((cursor, max_bytes));
            // "Slow" link: any page beyond 64 KiB is cut.
            if max_bytes > 64 * 1024 {
                return None;
            }
            let c = cursor.unwrap_or(0);
            Some(Response::Items {
                items: vec![fake_packet(Tier::S, MB)],
                next: (c < 2).then_some(c + 1),
            })
        }
        _ => Some(Response::Error(ErrorReason::Unsupported)),
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let items = s.fetch(&[MailboxId([1; 16])]).await.unwrap();
    assert_eq!(items.len(), 3);
    assert!(!s.last_fetch_truncated());
    // The default call deadline (120 s) holds two 256 KiB page timeouts,
    // not two 1 MiB ones: the first page is asked at 256 KiB.
    assert_eq!(
        *asked.lock().unwrap(),
        vec![
            (None, 256 << 10),
            (None, 64 << 10),
            (Some(1), 64 << 10),
            (Some(2), 64 << 10)
        ]
    );
    assert_eq!(s.page_bytes(), 64 << 10);
    // The size reached is kept for the next call on the session.
    asked.lock().unwrap().clear();
    s.fetch(&[MailboxId([1; 16])]).await.unwrap();
    assert_eq!(asked.lock().unwrap()[0], (None, 64 << 10));
    srv.abort();
}

/// All sizes cut: give up after 16 KiB.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_gives_up_below_smallest_page() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| match req {
        Request::Hello { .. } => Some(h.clone()),
        _ => None,
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    assert!(s.fetch(&[MailboxId([1; 16])]).await.is_err());
    srv.abort();
}

/// A node resetting every page above 16 KiB costs it nothing: this
/// session goes on at 16 KiB, but the size carried to the next sessions
/// stops at 64 KiB.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resets_carry_no_page_below_64_kib() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = asked.clone();
    let (addr, srv) = fake_node(k.clone(), move |req| match req {
        Request::Hello { .. } => Some(h.clone()),
        Request::Fetch {
            cursor, max_bytes, ..
        } => {
            log.lock().unwrap().push(max_bytes);
            if max_bytes > barking_proto::MIN_PAGE_BYTES {
                return None;
            }
            let c = cursor.unwrap_or(0);
            Some(Response::Items {
                items: vec![fake_packet(Tier::L, MB)],
                next: (c < 2).then_some(c + 1),
            })
        }
        _ => Some(Response::Error(ErrorReason::Unsupported)),
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    s.fetch(&[MailboxId([1; 16])]).await.unwrap();
    assert_eq!(asked.lock().unwrap()[..2], [256 << 10, 64 << 10]);
    assert_eq!(*asked.lock().unwrap().last().unwrap(), 16 << 10);
    assert_eq!(s.page_bytes(), client::MIN_CARRIED_PAGE_BYTES);
    assert!(!s.page_confirmed());
    // The session itself keeps its 16 KiB pages.
    asked.lock().unwrap().clear();
    s.fetch(&[MailboxId([1; 16])]).await.unwrap();
    assert_eq!(asked.lock().unwrap()[0], 16 << 10);
    srv.abort();
}

/// A node that resets its larger pages, then paces one small item per
/// 16 KiB page until the page cap: reported paced, although no 16 KiB page
/// is far below its size.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn small_items_paced_at_16_kib_are_paced() {
    let k = key(0);
    let h = hello(&k, TEST_BITS);
    let (addr, srv) = fake_node(k.clone(), move |req| match req {
        Request::Hello { .. } => Some(h.clone()),
        Request::Fetch {
            cursor, max_bytes, ..
        } => {
            if max_bytes > barking_proto::MIN_PAGE_BYTES {
                return None;
            }
            Some(Response::Items {
                items: vec![fake_packet(Tier::S, MB)],
                next: Some(cursor.unwrap_or(0) + 1),
            })
        }
        _ => Some(Response::Error(ErrorReason::Unsupported)),
    });
    let mut s = Client::connect(addr, id_of(&k)).await.unwrap();
    let items = timeout(Duration::from_secs(60), s.fetch(&[MailboxId([1; 16])]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(items.len(), client::MAX_FETCH_PAGES - 2);
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Paced);
    srv.abort();
}

/// A real node serving 16 KiB pages of mixed sizes, cut by the call's
/// deadline: its pages end where the next item does not fit, never paced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn honest_node_at_16_kib_is_never_paced() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    let boxes: Vec<MailboxId> = (40..44).map(|b| MailboxId([b; 16])).collect();
    for n in 0..150u32 {
        let tier = if n % 3 == 2 { Tier::S } else { Tier::M };
        let mb = 40 + (n % 4) as u8;
        assert_eq!(s.deposit(&message_tier(n, mb, tier)).await.unwrap(), Ok(()));
    }
    s.close().await;
    node.stop().await;
    // The same store behind a slow node: a few pages per call.
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
        c.test_response_delay = Some(Duration::from_millis(250));
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    s.set_page_bytes(barking_proto::MIN_PAGE_BYTES);
    s.set_fetch_deadline(Duration::from_millis(1_200));
    let items = s.fetch(&boxes).await.unwrap();
    // Several continued pages taken, the rest left by the deadline.
    assert!(items.len() > 2 * 16 && items.len() < 150, "{}", items.len());
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Deadline);
    node.stop().await;
}

/// Delay before a slow node cuts a 64 KiB page: below a default node's
/// write deadline (10 s + 64 KiB at 32 KiB/s), as a node with a tighter
/// one would.
const LATE_CUT: Duration = Duration::from_secs(9);
/// Delay of each 16 KiB page of a slow node: one 16 KiB packet in it, 4 KiB/s.
const SLOW_PAGE: Duration = Duration::from_secs(4);

/// A node on a slow link: pages above 64 KiB cut at once, 64 KiB pages cut
/// after `cut_64k`, 16 KiB pages of one 16 KiB packet after `SLOW_PAGE`,
/// `pages` of them per call. Logs the sizes asked.
fn slow_link_node(
    k: SigningKey,
    cut_64k: Duration,
    pages: u64,
) -> (SocketAddr, JoinHandle<()>, Arc<std::sync::Mutex<Vec<u32>>>) {
    let h = hello(&k, TEST_BITS);
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = asked.clone();
    let (addr, srv) = slow_fake_node(k, move |req| match req {
        Request::Hello { .. } => (Some(h.clone()), Duration::ZERO),
        Request::Fetch {
            cursor, max_bytes, ..
        } => {
            log.lock().unwrap().push(max_bytes);
            if max_bytes > 64 << 10 {
                return (None, Duration::ZERO);
            }
            if max_bytes > barking_proto::MIN_PAGE_BYTES {
                return (None, cut_64k);
            }
            let c = cursor.unwrap_or(0);
            let page = Response::Items {
                items: vec![fake_packet(Tier::L, MB)],
                next: (c + 1 < pages).then_some(c + 1),
            };
            (Some(page), SLOW_PAGE)
        }
        _ => (
            Some(Response::Error(ErrorReason::Unsupported)),
            Duration::ZERO,
        ),
    });
    (addr, srv, asked)
}

/// A 64 KiB page cut late, then a slow 16 KiB page measured: the link is
/// slow, 16 KiB is carried and confirmed. Cut at once: 64 KiB carried.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_cut_at_a_slow_rate_carries_16_kib() {
    let (addr, srv, _) = slow_link_node(key(0), LATE_CUT, 1);
    let mut s = Client::connect(addr, id_of(&key(0))).await.unwrap();
    s.set_page_bytes(64 << 10);
    s.fetch(&[MailboxId([1; 16])]).await.unwrap();
    assert_eq!(s.page_bytes(), barking_proto::MIN_PAGE_BYTES);
    assert!(s.page_confirmed());
    srv.abort();

    let (addr, srv, _) = slow_link_node(key(0), Duration::ZERO, 1);
    let mut s = Client::connect(addr, id_of(&key(0))).await.unwrap();
    s.set_page_bytes(64 << 10);
    s.fetch(&[MailboxId([1; 16])]).await.unwrap();
    assert_eq!(s.page_bytes(), client::MIN_CARRIED_PAGE_BYTES);
    assert!(!s.page_confirmed());
    srv.abort();
}

/// A real node on a slow link (4 KiB/s) whose operator tightened its
/// request timeout: its write deadline cuts a 64 KiB page at about 9 s, below
/// a default node's 12 s. The client still learns the link is slow and
/// carries 16 KiB, confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tight_write_deadline_cut_still_carries_16_kib() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..48u32 {
        assert_eq!(
            s.deposit(&message_tier(n, 45, Tier::M)).await.unwrap(),
            Ok(())
        );
    }
    s.close().await;
    node.stop().await;
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
        c.request_timeout = Duration::from_secs(7);
        c.test_send_rate = Some(4 * 1024);
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    s.set_page_bytes(64 << 10);
    // Room for a 64 KiB page first (twice its 24 s timeout).
    s.set_fetch_deadline(Duration::from_secs(60));
    let started = tokio::time::Instant::now();
    let items = s.fetch(&[MailboxId([45; 16])]).await.unwrap();
    assert_eq!(items.len(), 48);
    assert!(started.elapsed() >= Duration::from_secs(8));
    assert_eq!(s.page_bytes(), barking_proto::MIN_PAGE_BYTES);
    assert!(s.page_confirmed());
    node.stop().await;
}

/// As `QuicDialer` does: the stored size set before each fetch on the same
/// session. The calls after the first one start from the 16 KiB reached
/// (no 64 KiB page cut again) and keep it confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kept_session_keeps_its_small_pages_across_calls() {
    let (addr, srv, asked) = slow_link_node(key(0), LATE_CUT, 1);
    let mut s = Client::connect(addr, id_of(&key(0))).await.unwrap();
    // The caller's stored size stays 64 KiB (say, grown back by a
    // recovery since).
    let stored = 64 << 10;
    for call in 0..3 {
        asked.lock().unwrap().clear();
        s.set_page_bytes(stored);
        s.fetch(&[MailboxId([1; 16])]).await.unwrap();
        let first = asked.lock().unwrap()[0];
        let want = if call == 0 { 64 << 10 } else { 16 << 10 };
        assert_eq!(first, want, "call {call}");
        assert!(s.page_confirmed(), "call {call}");
        assert_eq!(s.page_bytes(), barking_proto::MIN_PAGE_BYTES);
    }
    srv.abort();
}

/// Pages of 245-byte items while the cursor is below `small`, then pages
/// filled with 16 KiB items as an honest node would; every response after
/// 50 ms.
fn cut_early_node(k: SigningKey, small: u64) -> (SocketAddr, JoinHandle<()>) {
    let h = hello(&k, TEST_BITS);
    slow_fake_node(k, move |req| match req {
        Request::Hello { .. } => (Some(h.clone()), Duration::ZERO),
        Request::Fetch {
            cursor, max_bytes, ..
        } => {
            let c = cursor.unwrap_or(0);
            let items = if c < small {
                vec![fake_packet(Tier::S, MB)]
            } else {
                let n = (max_bytes as usize / Tier::L.size()).max(1);
                packets(Tier::L, MB, n)
            };
            let page = Response::Items {
                items,
                next: Some(c + 1),
            };
            (Some(page), Duration::from_millis(50))
        }
        _ => (
            Some(Response::Error(ErrorReason::Unsupported)),
            Duration::ZERO,
        ),
    })
}

/// One page cut before an item that fitted may be an honest node's (an ack
/// deleted the item that ended it in between): not paced. Two are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_single_page_cut_early_is_not_paced() {
    for (small, stop) in [
        (2, client::FetchStop::Deadline),
        (3, client::FetchStop::Paced),
    ] {
        let (addr, srv) = cut_early_node(key(0), small);
        let mut s = Client::connect(addr, id_of(&key(0))).await.unwrap();
        s.set_page_bytes(barking_proto::MIN_PAGE_BYTES);
        s.set_fetch_deadline(Duration::from_millis(1_500));
        s.fetch(&[MailboxId([1; 16])]).await.unwrap();
        assert_eq!(s.last_fetch_stop(), stop, "{small} small pages");
        srv.abort();
    }
}

/// The node serves the requested page size (floor 16 KiB).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_honors_requested_page_size() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..40 {
        assert_eq!(
            s.deposit(&message_tier(n, 12, Tier::M)).await.unwrap(),
            Ok(())
        );
    }
    for (asked, per_page) in [(0u32, 16usize), (16 * 1024, 16), (32 * 1024, 32)] {
        let r = s
            .request(&Request::Fetch {
                mailboxes: vec![MailboxId([12; 16])],
                cursor: None,
                max_bytes: asked,
            })
            .await
            .unwrap();
        let Response::Items { items, next } = r else {
            panic!("{r:?}")
        };
        assert_eq!(items.len(), per_page, "requested {asked}");
        assert!(next.is_some());
    }
    node.stop().await;
}

/// An address group takes only its share of the response budget; a
/// client of another group always fetches.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ip_group_capped_share_of_response_budget() {
    let Ok(v6) = UdpSocket::bind("[::1]:0") else {
        eprintln!("local IPv6 unavailable: test skipped");
        return;
    };
    let v6_addr = v6.local_addr().unwrap();
    let v4 = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = v4.local_addr().unwrap();
    let (_d, path) = db();
    let k = key(0);
    let id = id_of(&k);
    let stats = Arc::new(ServerStats::default());
    let mut cfg = ServerConfig::new(vec![v4, v6], k);
    cfg.stats = stats.clone();
    cfg.request_timeout = Duration::from_secs(10);
    cfg.limits.requests_per_sec = 10_000;
    cfg.limits.bytes_per_sec = 1 << 30;
    const PER_IP: usize = 4 << 20;
    assert_eq!(cfg.max_response_bytes_per_ip, PER_IP);
    let (tx, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(server::run(
        cfg,
        NodeStore::open(&path).unwrap(),
        policy(),
        async move {
            let _ = rx.await;
        },
    ));
    let node = Node {
        addr,
        id,
        stop: Some(tx),
        task,
    };
    let mut s = Client::connect(addr, id).await.unwrap();
    for n in 0..70 {
        assert_eq!(
            s.deposit(&message_tier(n, 9, Tier::L)).await.unwrap(),
            Ok(())
        );
    }
    // 7 blocked IPv4 connections (one page each at most).
    let fetch = frame::encode(
        &Request::Fetch {
            mailboxes: vec![MailboxId([9; 16])],
            cursor: None,
            max_bytes: 1 << 20,
        },
        MAX_REQUEST_BYTES,
    )
    .unwrap();
    s.close().await;
    let mut held = Vec::new();
    let mut endpoints = Vec::new();
    for _ in 0..7 {
        let (ep, conn) = stuck_connection(addr, id).await;
        for _ in 0..2 {
            let (mut send, recv) = conn.open_bi().await.unwrap();
            send.write_all(&fetch).await.unwrap();
            send.finish().unwrap();
            held.push((send, recv));
        }
        endpoints.push((ep, conn));
    }
    // Four pages (~1 MiB each) fit within the group's share.
    let deadline = tokio::time::Instant::now() + LONG;
    while stats.response_bytes.now() < 4_000_000 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "blocked streams not reserved"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        stats.response_bytes.peak() <= PER_IP,
        "{}",
        stats.response_bytes.peak()
    );
    // The IPv4 group is full: its fetch is refused.
    let mut v4c = Client::connect(addr, id).await.unwrap();
    assert!(matches!(
        v4c.fetch(&[MailboxId([9; 16])]).await,
        Err(ClientError::Refused(ErrorReason::RateLimited))
    ));
    // An IPv6 client fetches normally.
    let mut v6c = Client::connect(v6_addr, id).await.unwrap();
    let items = v6c.fetch(&[MailboxId([9; 16])]).await.unwrap();
    assert_eq!(items.len(), 70);
    drop(held);
    drop(endpoints);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_rate_limit_closes_connection() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 1;
        c.limits.burst = 1;
    });
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let mut closed = false;
    for _ in 0..100 {
        if s.request(&Request::Ping { from: None }).await.is_err() {
            closed = true;
            break;
        }
    }
    assert!(closed);
    timeout(LONG, s.connection().closed()).await.unwrap();
    node.stop().await;
}

#[test]
fn limit_defaults_match_spec() {
    let l = LimitConfig::default();
    assert_eq!(
        (
            l.max_connections,
            l.max_connections_per_ip,
            l.requests_per_sec,
            l.bytes_per_sec,
            l.burst
        ),
        (1_000, 8, 20, 1 << 20, 5)
    );
    let c = ServerConfig::new(vec![], key(0));
    assert_eq!(c.hello_timeout, Duration::from_secs(5));
    assert_eq!(c.idle_timeout, Duration::from_secs(60));
    assert_eq!(c.max_streams, 4);
    assert_eq!(c.max_response_bytes_in_flight, 64 << 20);
}

/// The rate bucket is the address group's: reconnecting does not
/// refill it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_does_not_refill_rate_bucket() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 1;
        c.limits.burst = 10;
    });
    let s = Client::connect(node.addr, node.id).await.unwrap();
    // Bucket emptied (without reaching the abuse close).
    let mut drained = false;
    for _ in 0..15 {
        if s.request(&Request::Ping { from: None }).await.unwrap()
            == Response::Error(ErrorReason::RateLimited)
        {
            drained = true;
            break;
        }
    }
    assert!(drained);
    s.close().await;
    // New connection from the same address: still limited.
    let s = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(
        s.request(&Request::Ping { from: None }).await.unwrap(),
        Response::Error(ErrorReason::RateLimited)
    );
    node.stop().await;
}

/// A false proof of work at the base difficulty is refused without
/// taking a place in the database queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_pow_never_takes_db_job() {
    let (_d, path) = db();
    let stats = Arc::new(ServerStats::default());
    let st = stats.clone();
    let node = start_with(
        &path,
        key(0),
        Policy {
            pow_bits: 20,
            ..Policy::default()
        },
        move |c| {
            c.stats = st;
            c.limits.requests_per_sec = 10_000;
        },
    );
    let s = Client::connect(node.addr, node.id).await.unwrap();
    // The startup purge (done before accepting) took its place: forgotten.
    assert_eq!(stats.db_jobs.now(), 0);
    stats.db_jobs.take_peak();
    let mut refused = 0;
    for n in 0..20u32 {
        let p = message(n, 7);
        let h = barking_proto::pow::content_hash(&p);
        // A nonce that does not pass the base difficulty.
        let bad = (0u64..)
            .find(|x| !barking_proto::pow::check(&h, &MailboxId([7; 16]), *x, 20))
            .unwrap();
        let r = s
            .request(&Request::Deposit {
                packet: p,
                pow: bad,
                admission: None,
            })
            .await
            .unwrap();
        if r == Response::Error(ErrorReason::PowTooWeak) {
            refused += 1;
        }
    }
    assert_eq!(refused, 20);
    assert_eq!(stats.db_jobs.peak(), 0);
    node.stop().await;
}

/// Resumed fetch: a byte budget cuts the fetch, the next resumes
/// at each mailbox's position; the position survives a change of the
/// mailbox list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumable_fetch_continues_where_it_stopped() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
        c.limits.bytes_per_sec = 1 << 30;
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..100 {
        assert_eq!(
            s.deposit(&message_tier(n, 9, Tier::L)).await.unwrap(),
            Ok(())
        );
    }
    for n in 0..5 {
        assert_eq!(s.deposit(&message(1000 + n, 8)).await.unwrap(), Ok(()));
    }
    let nine = [MailboxId([9; 16])];
    let mut resume = client::FetchResume::default();
    // Budget under one page: a whole page anyway.
    let first = s.fetch_resumable(&nine, &mut resume, 1).await.unwrap();
    assert!(s.last_fetch_truncated());
    assert_eq!(s.last_fetch_stop(), client::FetchStop::ClientLimit);
    assert!(!first.is_empty() && first.len() < 100);
    assert!(resume.seen[&[9; 16]] > 0);
    // List changed (mailbox 8 added): mailbox 9 resumes at its position,
    // mailbox 8 is read from the start.
    let both = [MailboxId([8; 16]), MailboxId([9; 16])];
    let mut all = first.clone();
    loop {
        let more = s
            .fetch_resumable(&both, &mut resume, 1 << 20)
            .await
            .unwrap();
        all.extend(more);
        if !s.last_fetch_truncated() {
            break;
        }
    }
    let mut want: Vec<Vec<u8>> = (0..100).map(|n| message_tier(n, 9, Tier::L)).collect();
    want.extend((0..5).map(|n| message(1000 + n, 8)));
    for w in &want {
        assert!(all.contains(w));
    }
    // No re-read from the start: at most one page re-read per mailbox.
    assert!(all.len() < want.len() + 70, "{}", all.len());
    // Mailbox removed: forgotten.
    resume.retain(&nine);
    assert!(!resume.seen.contains_key(&[8; 16]));
    node.stop().await;
}

/// The client starts from the base difficulty plus the tier surcharge, and
/// a proof budget stops it before computing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deposit_pow_budget_and_tier_surcharge() {
    let (_d, path) = db();
    let node = start(&path);
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(
        s.deposit(&message_tier(1, 5, Tier::L)).await.unwrap(),
        Ok(())
    );
    // A single proof, at base + 6 bits: no new attempt.
    assert_eq!(
        s.pow_spent(),
        barking_proto::pow::expected_work(TEST_BITS + 6)
    );
    s.set_pow_budget(Some(s.pow_spent()));
    assert!(matches!(
        s.deposit(&message(2, 5)).await,
        Err(ClientError::PowBudget)
    ));
    node.stop().await;
}

/// A node that drops the connection after a page: the pickup keeps the
/// page taken, reports a lost connection, and the next call resumes after
/// it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_cut_by_the_node_keeps_taken_pages() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
        c.limits.bytes_per_sec = 1 << 30;
        c.test_close_after_fetches = Some(1);
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    let want: Vec<Vec<u8>> = (0..100).map(|n| message_tier(n, 9, Tier::L)).collect();
    for p in &want {
        assert_eq!(s.deposit(p).await.unwrap(), Ok(()));
    }
    let nine = [MailboxId([9; 16])];
    let mut resume = client::FetchResume::default();
    let mut all = s
        .fetch_resumable(&nine, &mut resume, 1 << 30)
        .await
        .unwrap();
    assert_eq!(s.last_fetch_stop(), client::FetchStop::Connection);
    assert!(!all.is_empty() && all.len() < want.len(), "{}", all.len());
    // Each new connection takes one more page, from where the last stopped.
    for _ in 0..want.len() {
        let mut s = Client::connect(node.addr, node.id).await.unwrap();
        all.extend(
            s.fetch_resumable(&nine, &mut resume, 1 << 30)
                .await
                .unwrap(),
        );
        if s.last_fetch_stop() == client::FetchStop::Complete {
            break;
        }
        assert_eq!(s.last_fetch_stop(), client::FetchStop::Connection);
    }
    assert_eq!(all, want);
    node.stop().await;
}

/// The node's rate limit after pages already taken: a partial pickup
/// stopped at `RateLimited`; with no page taken, a refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_rate_limited_after_pages() {
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 10_000;
        c.limits.bytes_per_sec = 1 << 30;
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    let want: Vec<Vec<u8>> = (0..200).map(|n| message_tier(n, 9, Tier::L)).collect();
    for p in &want {
        assert_eq!(s.deposit(p).await.unwrap(), Ok(()));
    }
    s.close().await;
    node.stop().await;
    // Same store, tight bucket: 1 request/s, 4 tokens at the start, 2 per
    // page of a single mailbox.
    let node = start_with(&path, key(0), policy(), |c| {
        c.limits.requests_per_sec = 1;
        c.limits.burst = 8;
        c.limits.bytes_per_sec = 1 << 30;
    });
    assert_eq!(barking_node::server::fetch_cost(1), 2);
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    let nine = [MailboxId([9; 16])];
    let mut resume = client::FetchResume::default();
    let taken = s
        .fetch_resumable(&nine, &mut resume, 1 << 30)
        .await
        .unwrap();
    assert_eq!(s.last_fetch_stop(), client::FetchStop::RateLimited);
    assert!(
        !taken.is_empty() && taken.len() < want.len(),
        "{}",
        taken.len()
    );
    assert_eq!(taken[..], want[..taken.len()]);
    // Bucket empty: no page taken, the refusal comes back as an error.
    assert!(matches!(
        s.fetch_resumable(&nine, &mut resume, 1 << 30).await,
        Err(ClientError::Refused(ErrorReason::RateLimited))
    ));
    node.stop().await;
}

/// Spec §6.5: the node serves the bulletin it holds, part by part, to a
/// client that has an older one, and nothing to one that has it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulletin_is_served_newer_than_have() {
    use barking_node::moderation::Moderation;
    use barking_proto::bulletin;
    let signer = SigningKey::from_bytes(&[42; 32]);
    let moderation = Arc::new(Moderation::new(vec![signer.verifying_key()]));
    let (_d, db) = db();
    let held = Arc::clone(&moderation);
    let node = start_with(&db, key(0), policy(), move |c| c.moderation = held);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(timeout(LONG, s.bulletin(0)).await.unwrap().unwrap(), None);
    let issued_at = now();
    // Larger than one part: served in two.
    let payload = serde_json::json!({
        "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 3600,
        "exclusions": [], "stats": {"pad": "x".repeat(barking_proto::BULLETIN_PART_BYTES)},
        "retired_keys": [], "admission": null
    });
    let file = bulletin::sign_file(&serde_json::to_vec(&payload).unwrap(), &[&signer]);
    assert_eq!(moderation.accept(&file, issued_at), Ok(true));
    let got = timeout(LONG, s.bulletin(issued_at - 1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.as_deref(), Some(&file[..]));
    assert_eq!(
        timeout(LONG, s.bulletin(issued_at)).await.unwrap().unwrap(),
        None
    );
    node.stop().await;
}

/// Issue #165: a node whose last bulletin was closed, restarted while the
/// fetch fails, stays closed and keeps serving that bulletin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_a_closed_bulletin() {
    use barking_node::moderation::Moderation;
    use barking_proto::admission::{DaySecret, Section, day_of};
    use barking_proto::bulletin;
    let signer = SigningKey::from_bytes(&[42; 32]);
    let issued_at = now();
    let secret = DaySecret::generate(day_of(issued_at)).unwrap();
    let admission = Section {
        open: false,
        gates: Vec::new(),
        keys: vec![secret.public().unwrap()],
    }
    .to_json();
    let payload = serde_json::json!({
        "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 3600,
        "exclusions": [], "stats": {}, "retired_keys": [], "admission": admission
    });
    let file = bulletin::sign_file(&serde_json::to_vec(&payload).unwrap(), &[&signer]);
    let (_d, db) = db();

    let first = Arc::new(Moderation::new(vec![signer.verifying_key()]));
    let held = Arc::clone(&first);
    let node = start_with(&db, key(0), policy(), move |c| c.moderation = held);
    assert_eq!(first.accept(&file, issued_at), Ok(true));
    node.stop().await;

    // A fresh process: nothing in memory, and the site unreachable.
    let node = start_with(&db, key(0), policy(), |c| {
        c.moderation = Arc::new(Moderation::new(vec![signer.verifying_key()]));
        c.bulletin_url = Some("https://127.0.0.1:1/bulletin.json".into());
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(
        timeout(LONG, s.deposit(&message(1, 1)))
            .await
            .unwrap()
            .unwrap(),
        Err(ErrorReason::NotAdmitted)
    );
    let got = timeout(LONG, s.bulletin(0)).await.unwrap().unwrap();
    assert_eq!(got.as_deref(), Some(&file[..]));
    node.stop().await;
}

/// A list of one relay, signed by `signer`, valid for an hour.
fn relay_list_file(signer: &SigningKey, seq: u64) -> Vec<u8> {
    let entry = barking_proto::relay_list::RelayEntry {
        id: NodeId([1; 32]),
        addr: "93.184.216.34:4433".parse().unwrap(),
    };
    barking_proto::relay_list::sign(signer, seq, now(), now() + 3600, &[entry])
}

/// A client reads the relay list a node holds when its own is older. The
/// node restarted with the site unreachable still serves the saved list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_reads_the_list_of_a_node() {
    use barking_node::relay_lists::RelayLists;
    let signer = SigningKey::from_bytes(&[43; 32]);
    let id = barking_proto::bulletin::key_id(&signer.verifying_key());
    let lists = Arc::new(RelayLists::new(vec![signer.verifying_key()]));
    let (_d, db) = db();
    let held = Arc::clone(&lists);
    let node = start_with(&db, key(0), policy(), move |c| c.relay_lists = held);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    assert!(s.relay_list_supported());
    let ask = |have| timeout(LONG, s.relay_list(id, have));
    assert_eq!(ask(0).await.unwrap().unwrap(), None);
    let file = relay_list_file(&signer, 7);
    assert_eq!(lists.accept(&file, now()), Ok(true));
    assert_eq!(ask(6).await.unwrap().unwrap(), Some(file.clone()));
    assert_eq!(ask(7).await.unwrap().unwrap(), None);
    let other = timeout(LONG, s.relay_list([0; 8], 0)).await.unwrap();
    assert_eq!(other.unwrap(), None);
    node.stop().await;

    let node = start_with(&db, key(0), policy(), |c| {
        c.relay_lists = Arc::new(RelayLists::new(vec![signer.verifying_key()]));
        c.relay_list_urls = vec!["https://127.0.0.1:1/list.json".into()];
    });
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let got = timeout(LONG, s.relay_list(id, 0)).await.unwrap().unwrap();
    assert_eq!(got, Some(file));
    node.stop().await;
}

/// A node of protocol 9 would refuse the request as malformed: the client
/// sends it nothing, and still talks to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_protocol_9_session_is_never_asked() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let k = key(0);
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let mut h = hello(&k, TEST_BITS);
    if let Response::Hello {
        version,
        min_version,
        ..
    } = &mut h
    {
        (*version, *min_version) = (9, 9);
    }
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::RelayList { .. } => {
                count.fetch_add(1, Ordering::SeqCst);
                Response::Error(ErrorReason::Malformed)
            }
            _ => Response::Bulletin(None),
        })
    });
    let s = Client::connect(addr, id_of(&k)).await.unwrap();
    assert_eq!(s.peer_version(), 9);
    assert!(!s.relay_list_supported());
    let r = timeout(LONG, s.relay_list([0; 8], 0)).await.unwrap();
    assert_eq!(r.unwrap(), None);
    assert_eq!(timeout(LONG, s.bulletin(0)).await.unwrap().unwrap(), None);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    srv.abort();
}

/// A node that sends more than a list may hold, or something else, is at
/// fault; one that refuses is reported as such.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_answer_to_relay_list_is_an_error() {
    use barking_proto::relay_list::MAX_LIST_BYTES;
    let k = key(0);
    let mut h = hello(&k, TEST_BITS);
    if let Response::Hello { version, .. } = &mut h {
        *version = 10;
    }
    let (addr, srv) = fake_node(k.clone(), move |req| {
        Some(match req {
            Request::Hello { .. } => h.clone(),
            Request::RelayList { have: 0, .. } => {
                Response::RelayList(Some(vec![0; MAX_LIST_BYTES]))
            }
            Request::RelayList { have: 1, .. } => {
                Response::RelayList(Some(vec![0; MAX_LIST_BYTES + 1]))
            }
            Request::RelayList { have: 2, .. } => Response::Ok,
            _ => Response::Error(ErrorReason::RateLimited),
        })
    });
    let s = Client::connect(addr, id_of(&k)).await.unwrap();
    let ask = |have| timeout(LONG, s.relay_list([0; 8], have));
    let largest = ask(0).await.unwrap().unwrap().unwrap();
    assert_eq!(largest.len(), MAX_LIST_BYTES);
    for have in [1, 2] {
        let r = ask(have).await.unwrap();
        assert!(matches!(r, Err(ClientError::Protocol(_))), "{r:?}");
    }
    let r = ask(3).await.unwrap();
    assert!(
        matches!(r, Err(ClientError::Refused(ErrorReason::RateLimited))),
        "{r:?}"
    );
    srv.abort();
}

/// `Info` is answered with the public report: software, protocol, no origin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn info_request_answers_over_quic() {
    let (_d, db) = db();
    let node = start(&db);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let report = timeout(LONG, s.info(None))
        .await
        .unwrap()
        .unwrap()
        .expect("the node answers Info");
    assert_eq!(report.software, env!("CARGO_PKG_VERSION"));
    assert_eq!(report.protocol, 10);
    assert_eq!(report.protocol, PROTOCOL_VERSION);
    assert_eq!(report.uptime_secs % 3600, 0);
    assert_eq!(report.push_link, None);
    assert_eq!(report.origin, None);
    // A relay asked about, never contacted: no data.
    let r = timeout(LONG, s.info(Some(NodeId([3; 32]))))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(r.push_link, Some(barking_proto::PushLink::Unknown));
    node.stop().await;
}

/// A node without wake-ups reports neither the subscription table nor a link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn info_without_wake_reports_none() {
    let (_d, db) = db();
    let node = start_with(&db, key(0), policy(), |c| c.wake.enabled = false);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let report = timeout(LONG, s.info(Some(NodeId([3; 32]))))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!((report.wake, report.push_link), (None, None));
    node.stop().await;
}

struct Capture(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Answering `Info` logs nothing: no address, no relay asked about. The
/// subscriber is local to this thread, and the runtime runs on it alone.
#[tokio::test(flavor = "current_thread")]
async fn info_request_logs_nothing() {
    let (_d, db) = db();
    let node = start(&db);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    // The node is up and answering: its start is behind us.
    timeout(LONG, s.info(None)).await.unwrap().unwrap().unwrap();
    let buf = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&buf);
    // The node's and the protocol crate's events, at every level (the QUIC
    // library's own traces are not the node's logs).
    let targets = Targets::new()
        .with_target("barking_node", tracing::Level::TRACE)
        .with_target("barking_proto", tracing::Level::TRACE);
    let subscriber = tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_writer(move || Capture(Arc::clone(&sink)))
            .with_filter(targets),
    );
    let guard = tracing::subscriber::set_default(subscriber);
    for i in 0..3u8 {
        let r = timeout(LONG, s.info(Some(NodeId([i; 32]))))
            .await
            .unwrap()
            .unwrap();
        assert!(r.is_some());
    }
    drop(guard);
    let logged = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    assert_eq!(logged, "", "Info logged something");
    node.stop().await;
}

// Durable slots (protocol 6).

/// Difficulty of a slot creation on a node at `TEST_BITS` with empty slots.
const CREATE_BITS: u8 = TEST_BITS + barking_node::limits::SLOT_CREATE_SURCHARGE;

/// Slot `seq` number `n`: a Unix time, as clients write, fixed for the
/// whole test binary (a node refuses a `seq` older than
/// `SLOT_SEQ_MAX_AGE_SECS`).
fn seq(n: u64) -> u64 {
    static BASE: OnceLock<u64> = OnceLock::new();
    *BASE.get_or_init(now) + n
}

fn slot_owner() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

/// Part `part` of `parts` of `seq` of `key`'s slot, signed, with its proof
/// of work at `bits` and its slot proof (`ProofParams::LIGHT`, as the test
/// nodes ask: a node checks it only when it needs it).
fn slot_put(
    key: &SigningKey,
    seq: u64,
    part: u16,
    parts: u16,
    data: Vec<u8>,
    bits: u8,
) -> barking_proto::PutSlot {
    use barking_proto::slot;
    use ed25519_dalek::Signer;
    let owner = key.verifying_key().to_bytes();
    let s = slot::slot_of(&owner);
    let signed = slot::put_signed_bytes(&s, seq, part, parts, &data);
    barking_proto::PutSlot {
        slot: s,
        owner,
        seq,
        part,
        parts,
        sig: key.sign(&signed).to_bytes(),
        pow: slot::solve_pow(&s, &signed, bits).unwrap(),
        data,
        slot_proof: Some(light_proof(&s, &owner, seq)),
    }
}

/// The light slot proof of `slot` and `owner` for the epoch of `seq`.
fn light_proof(slot_id: &[u8; 32], owner: &[u8; 32], seq: u64) -> u64 {
    use barking_proto::slot;
    let epoch = slot::proof_epoch(seq);
    slot::solve_proof(ProofParams::LIGHT, slot_id, owner, epoch, 0, None).unwrap()
}

/// `(slot, owner, sig, pow)` of a deletion of `key`'s slot up to `seq`.
fn slot_delete(key: &SigningKey, seq: u64, bits: u8) -> ([u8; 32], [u8; 32], [u8; 64], u64) {
    use barking_proto::slot;
    use ed25519_dalek::Signer;
    let owner = key.verifying_key().to_bytes();
    let s = slot::slot_of(&owner);
    let signed = slot::delete_signed_bytes(&s, seq);
    let pow = slot::solve_pow(&s, &signed, bits).unwrap();
    (s, owner, key.sign(&signed).to_bytes(), pow)
}

/// The part a `GetSlot` served, if it served one.
fn served(r: barking_proto::SlotRead) -> Option<barking_proto::SlotPart> {
    match r {
        barking_proto::SlotRead::Part(p) => Some(p),
        _ => None,
    }
}

fn refused(r: barking_proto::client::Result<()>) -> ErrorReason {
    match r {
        Err(ClientError::Refused(reason)) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_put_get_delete_roundtrip() {
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    // Within the smallest bucket, the most a new slot holds.
    let full = vec![7u8; 8 << 10];
    let p0 = slot_put(&key, seq(1), 0, 2, full.clone(), CREATE_BITS);
    let slot = p0.slot;
    s.put_slot(p0).await.unwrap();
    // Incomplete: not served.
    assert_eq!(
        s.get_slot(slot, 0).await.unwrap(),
        barking_proto::SlotRead::NotFound
    );
    // The slot is held from its first part: the next ones pay the base.
    s.put_slot(slot_put(&key, seq(1), 1, 2, vec![8; 10], TEST_BITS))
        .await
        .unwrap();
    let got = served(s.get_slot(slot, 0).await.unwrap()).unwrap();
    assert_eq!((got.seq, got.part, got.parts), (seq(1), 0, 2));
    assert_eq!(got.data, full);
    assert!(got.stored_at.abs_diff(now()) < 60);
    // Served with the owner's signature, which the reader checks (M6).
    let owner = key.verifying_key().to_bytes();
    assert!(barking_proto::slot::part_signed(&slot, &owner, &got));
    assert_eq!(
        served(s.get_slot(slot, 1).await.unwrap()).unwrap().data,
        vec![8; 10]
    );
    // A retry of the complete seq is stale.
    assert_eq!(
        refused(
            s.put_slot(slot_put(&key, seq(1), 1, 2, vec![8; 10], TEST_BITS))
                .await
        ),
        ErrorReason::StaleSeq
    );
    let (slot, owner, sig, pow) = slot_delete(&key, seq(1), TEST_BITS);
    s.delete_slot(slot, owner, seq(1), sig, pow).await.unwrap();
    // The tombstone is served as the signed deletion (R57).
    match s.get_slot(slot, 0).await.unwrap() {
        barking_proto::SlotRead::Deleted { seq: q, sig } => {
            assert_eq!(q, seq(1));
            assert!(barking_proto::slot::deletion_signed(&slot, &owner, q, &sig));
        }
        other => panic!("expected the deletion, got {other:?}"),
    }
    // Nothing left to delete under an unknown slot.
    let (slot, owner, sig, pow) =
        slot_delete(&SigningKey::from_bytes(&[44; 32]), seq(1), TEST_BITS);
    assert_eq!(
        refused(s.delete_slot(slot, owner, seq(1), sig, pow).await),
        ErrorReason::NotFound
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_requires_owner_signature() {
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    s.put_slot(slot_put(&key, seq(3), 0, 1, vec![1; 5], CREATE_BITS))
        .await
        .unwrap();
    // Altered signature.
    let (slot, owner, mut sig, pow) = slot_delete(&key, seq(3), TEST_BITS);
    sig[0] ^= 1;
    assert_eq!(
        refused(s.delete_slot(slot, owner, seq(3), sig, pow).await),
        ErrorReason::Malformed
    );
    // Another key cannot delete it, under its own key or the owner's.
    let thief = SigningKey::from_bytes(&[43; 32]);
    let (_, thief_owner, thief_sig, _) = slot_delete(&thief, seq(3), TEST_BITS);
    assert_eq!(
        refused(
            s.delete_slot(slot, thief_owner, seq(3), thief_sig, pow)
                .await
        ),
        ErrorReason::Malformed
    );
    assert_eq!(
        refused(s.delete_slot(slot, owner, seq(3), thief_sig, pow).await),
        ErrorReason::Malformed
    );
    // An older deletion is stale.
    let (slot, owner, sig, pow) = slot_delete(&key, seq(2), TEST_BITS);
    assert_eq!(
        refused(s.delete_slot(slot, owner, seq(2), sig, pow).await),
        ErrorReason::StaleSeq
    );
    assert!(served(s.get_slot(slot, 0).await.unwrap()).is_some());
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_slot_refuses_replayed_put() {
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    let put = slot_put(&key, seq(5), 0, 1, vec![9; 32], CREATE_BITS);
    s.put_slot(put.clone()).await.unwrap();
    let (slot, owner, sig, pow) = slot_delete(&key, seq(5), TEST_BITS);
    s.delete_slot(slot, owner, seq(5), sig, pow).await.unwrap();
    // The signed write, captured before the deletion, cannot bring it back.
    assert_eq!(refused(s.put_slot(put).await), ErrorReason::StaleSeq);
    assert_eq!(
        refused(
            s.put_slot(slot_put(&key, seq(4), 0, 1, vec![9; 32], TEST_BITS))
                .await
        ),
        ErrorReason::StaleSeq
    );
    assert!(matches!(
        s.get_slot(slot, 0).await.unwrap(),
        barking_proto::SlotRead::Deleted { seq: q, .. } if q == seq(5)
    ));
    // The owner can write again with a newer seq, as a creation (E1: a
    // deletion does not take a slot out of the young slots' draws).
    s.put_slot(slot_put(&key, seq(6), 0, 1, vec![1; 3], CREATE_BITS))
        .await
        .unwrap();
    assert_eq!(
        served(s.get_slot(slot, 0).await.unwrap()).unwrap().seq,
        seq(6)
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_requests_require_proof_of_work() {
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    let mut put = slot_put(&key, seq(1), 0, 1, vec![1; 4], TEST_BITS);
    let signed = barking_proto::slot::put_signed_bytes(&put.slot, seq(1), 0, 1, &put.data);
    put.pow = (0..)
        .find(|n| !barking_proto::slot::check_pow(&put.slot, &signed, *n, TEST_BITS))
        .unwrap();
    assert_eq!(
        refused(s.put_slot(put.clone()).await),
        ErrorReason::PowTooWeak
    );
    // A put proof does not pay for a delete.
    put.pow = slot_put(&key, seq(1), 0, 1, vec![1; 4], CREATE_BITS).pow;
    s.put_slot(put.clone()).await.unwrap();
    let (slot, owner, sig, _) = slot_delete(&key, seq(1), TEST_BITS);
    let del = barking_proto::slot::delete_signed_bytes(&slot, seq(1));
    assert!(!barking_proto::slot::check_pow(
        &slot, &del, put.pow, TEST_BITS
    ));
    assert_eq!(
        refused(s.delete_slot(slot, owner, seq(1), sig, put.pow).await),
        ErrorReason::PowTooWeak
    );
    assert!(served(s.get_slot(slot, 0).await.unwrap()).is_some());
    node.stop().await;
}

/// E1: at the caps, a creation evicts a young slot drawn at random
/// rather than being refused (all are young here: the established case is
/// in the node's unit tests), and a slot held is still refreshed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_caps_evict_young_slots() {
    use barking_node::limits::SlotLimits;
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.slot_limits = SlotLimits {
            max_slots: 2,
            max_slot_bytes_total: 1_000,
            young_percent: 100,
            ..SlotLimits::default()
        };
    });
    // Proofs through the session: the fill surcharge rises as slots fill.
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    let keys: Vec<SigningKey> = (50..53).map(|n| SigningKey::from_bytes(&[n; 32])).collect();
    let slot_of = |k: &SigningKey| barking_proto::slot::slot_of(&k.verifying_key().to_bytes());
    let held = async |s: &Session, k: &SigningKey| {
        served(s.get_slot(slot_of(k), 0).await.unwrap()).is_some()
    };
    s.put_slot_proved(slot_put(&keys[0], seq(1), 0, 1, vec![0; 600], TEST_BITS))
        .await
        .unwrap();
    s.put_slot_proved(slot_put(&keys[1], seq(1), 0, 1, vec![0; 300], TEST_BITS))
        .await
        .unwrap();
    // A third slot: one of the first two goes.
    s.put_slot_proved(slot_put(&keys[2], seq(1), 0, 1, vec![0; 1], TEST_BITS))
        .await
        .unwrap();
    assert!(held(&s, &keys[2]).await);
    let survivor = if held(&s, &keys[0]).await { 0 } else { 1 };
    assert!(!held(&s, &keys[1 - survivor]).await);
    // The survivor is refreshed; growing past the bytes evicts the third.
    s.put_slot(slot_put(
        &keys[survivor],
        seq(2),
        0,
        1,
        vec![1; 1_000],
        TEST_BITS,
    ))
    .await
    .unwrap();
    assert!(!held(&s, &keys[2]).await);
    assert_eq!(
        served(s.get_slot(slot_of(&keys[survivor]), 0).await.unwrap())
            .unwrap()
            .seq,
        seq(2)
    );
    // Alone and too large: nothing left to evict.
    assert_eq!(
        refused(
            s.put_slot(slot_put(
                &keys[survivor],
                seq(3),
                0,
                1,
                vec![1; 1_001],
                TEST_BITS
            ))
            .await
        ),
        ErrorReason::NodeFull
    );
    node.stop().await;
}

/// E1: a creation, and the first write of a newer epoch, need the slot
/// proof: missing or wrong, `SlotProofRequired`; each proof checked takes
/// one of the address's checks (`RateLimited` beyond). The other writes of
/// an epoch proved need none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_writes_need_the_slot_proof() {
    use barking_node::limits::SlotLimits;
    use barking_proto::slot;
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.slot_limits = SlotLimits {
            proof_checks_per_hour: 3,
            ..SlotLimits::default()
        };
    });
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    let mut put = slot_put(&key, seq(1), 0, 1, vec![1; 4], CREATE_BITS);
    let proof = put.slot_proof;
    put.slot_proof = None;
    assert_eq!(
        refused(s.put_slot(put.clone()).await),
        ErrorReason::SlotProofRequired
    );
    // A wrong nonce: checked (one check), refused.
    let epoch = slot::proof_epoch(seq(1));
    let wrong = (0..)
        .find(|n| !slot::check_proof(ProofParams::LIGHT, &put.slot, &put.owner, epoch, *n))
        .unwrap();
    put.slot_proof = Some(wrong);
    assert_eq!(
        refused(s.put_slot(put.clone()).await),
        ErrorReason::SlotProofRequired
    );
    assert_eq!(
        s.get_slot(put.slot, 0).await.unwrap(),
        barking_proto::SlotRead::NotFound
    );
    // The right one (a second check): created.
    put.slot_proof = proof;
    s.put_slot(put.clone()).await.unwrap();
    // The same epoch: none needed, none checked.
    let mut next = slot_put(&key, seq(2), 0, 1, vec![2; 4], TEST_BITS);
    next.slot_proof = None;
    s.put_slot(next).await.unwrap();
    // A third check is the last of the hour: a fourth proof sent is
    // refused before it is checked, even a right one.
    let other = SigningKey::from_bytes(&[90; 32]);
    let mut wrong_put = slot_put(&other, seq(1), 0, 1, vec![1], CREATE_BITS);
    let other_epoch = slot::proof_epoch(seq(1));
    wrong_put.slot_proof = (0..).find(|n| {
        !slot::check_proof(
            ProofParams::LIGHT,
            &wrong_put.slot,
            &wrong_put.owner,
            other_epoch,
            *n,
        )
    });
    assert_eq!(
        refused(s.put_slot(wrong_put).await),
        ErrorReason::SlotProofRequired
    );
    assert_eq!(
        refused(
            s.put_slot(slot_put(&other, seq(1), 0, 1, vec![1], CREATE_BITS))
                .await
        ),
        ErrorReason::RateLimited
    );
    node.stop().await;
}

/// E1: a first write beyond the smallest bucket is refused at its first
/// part, but holds the slot (created, proved) so that it can grow: the
/// owner's next writes are updates, at the base difficulty, without a
/// proof in the same epoch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_first_write_holds_the_slot_to_grow() {
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    let big = slot_put(
        &key,
        seq(1),
        0,
        2,
        vec![1; barking_proto::MAX_SLOT_PART],
        CREATE_BITS,
    );
    let slot = big.slot;
    assert_eq!(refused(s.put_slot(big).await), ErrorReason::SlotTooLarge);
    assert_eq!(
        s.get_slot(slot, 0).await.unwrap(),
        barking_proto::SlotRead::NotFound
    );
    // Refused again the same day, now as an update.
    let mut again = slot_put(
        &key,
        seq(2),
        0,
        2,
        vec![1; barking_proto::MAX_SLOT_PART],
        TEST_BITS,
    );
    again.slot_proof = None;
    assert_eq!(refused(s.put_slot(again).await), ErrorReason::SlotTooLarge);
    let mut small = slot_put(&key, seq(3), 0, 1, vec![2; 16 << 10], TEST_BITS);
    small.slot_proof = None;
    s.put_slot(small).await.unwrap();
    assert_eq!(
        served(s.get_slot(slot, 0).await.unwrap()).unwrap().seq,
        seq(3)
    );
    node.stop().await;
}

/// E1: a slot `seq` far ahead of the node's clock could prove an epoch
/// for good: refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_seq_far_ahead_is_refused() {
    use barking_node::store::SLOT_SEQ_MAX_LEAD_SECS;
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let ahead = now() + SLOT_SEQ_MAX_LEAD_SECS + 3_600;
    assert_eq!(
        refused(
            s.put_slot(slot_put(&slot_owner(), ahead, 0, 1, vec![1], CREATE_BITS))
                .await
        ),
        ErrorReason::TooFarInFuture
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_proof_rises_with_slot_fill() {
    use barking_node::limits::SlotLimits;
    let (_d, path) = db();
    // An eighth of 8 slots is 1: from the second slot held, one more bit.
    let node = start_with(&path, key(0), policy(), |c| {
        c.slot_limits = SlotLimits {
            max_slots: 8,
            max_slot_bytes_total: 1 << 20,
            creations_per_day: 8,
            young_percent: 100,
            ..SlotLimits::default()
        };
    });
    let mut s = Client::connect(node.addr, node.id).await.unwrap();
    for n in 0..2u8 {
        s.put_slot(slot_put(
            &SigningKey::from_bytes(&[60 + n; 32]),
            seq(1),
            0,
            1,
            vec![n],
            CREATE_BITS,
        ))
        .await
        .unwrap();
    }
    // A creation proof that misses the fill surcharge's bit is refused.
    let key = SigningKey::from_bytes(&[70; 32]);
    let mut put = slot_put(&key, seq(1), 0, 1, vec![1], TEST_BITS);
    let signed = barking_proto::slot::put_signed_bytes(&put.slot, seq(1), 0, 1, &put.data);
    put.pow = (0..)
        .find(|n| {
            barking_proto::slot::check_pow(&put.slot, &signed, *n, CREATE_BITS)
                && !barking_proto::slot::check_pow(&put.slot, &signed, *n, CREATE_BITS + 1)
        })
        .unwrap();
    assert_eq!(
        refused(s.put_slot(put.clone()).await),
        ErrorReason::PowTooWeak
    );
    // The session learns the difficulty from the node, as for a deposit.
    s.put_slot_proved(put).await.unwrap();
    assert!(
        served(
            s.get_slot(
                barking_proto::slot::slot_of(&key.verifying_key().to_bytes()),
                0
            )
            .await
            .unwrap()
        )
        .is_some()
    );
    // An update of a slot held pays the base difficulty only.
    s.put_slot(slot_put(&key, seq(2), 0, 1, vec![2], TEST_BITS))
        .await
        .unwrap();
    // Deletes pay the fill surcharge.
    let (slot, owner, sig, _) = slot_delete(&key, seq(2), TEST_BITS);
    let del = barking_proto::slot::delete_signed_bytes(&slot, seq(2));
    let weak = (0..)
        .find(|n| {
            barking_proto::slot::check_pow(&slot, &del, *n, TEST_BITS)
                && !barking_proto::slot::check_pow(&slot, &del, *n, TEST_BITS + 1)
        })
        .unwrap();
    assert_eq!(
        refused(s.delete_slot(slot, owner, seq(2), sig, weak).await),
        ErrorReason::PowTooWeak
    );
    s.delete_slot_proved(slot, owner, seq(2), sig)
        .await
        .unwrap();
    assert!(matches!(
        s.get_slot(slot, 0).await.unwrap(),
        barking_proto::SlotRead::Deleted { seq: q, .. } if q == seq(2)
    ));
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_creation_costs_more_than_an_update() {
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    // A creation at the base difficulty, or one bit short of the creation
    // surcharge, is refused.
    let mut put = slot_put(&key, seq(1), 0, 1, vec![1; 4], TEST_BITS);
    let signed = barking_proto::slot::put_signed_bytes(&put.slot, seq(1), 0, 1, &put.data);
    put.pow = (0..)
        .find(|n| {
            barking_proto::slot::check_pow(&put.slot, &signed, *n, CREATE_BITS - 1)
                && !barking_proto::slot::check_pow(&put.slot, &signed, *n, CREATE_BITS)
        })
        .unwrap();
    assert_eq!(
        refused(s.put_slot(put.clone()).await),
        ErrorReason::PowTooWeak
    );
    assert_eq!(
        s.get_slot(put.slot, 0).await.unwrap(),
        barking_proto::SlotRead::NotFound
    );
    put.pow = slot_put(&key, seq(1), 0, 1, vec![1; 4], CREATE_BITS).pow;
    s.put_slot(put.clone()).await.unwrap();
    // Its updates pay the base only.
    for n in 2..5 {
        s.put_slot(slot_put(&key, seq(n), 0, 1, vec![1; 4], TEST_BITS))
            .await
            .unwrap();
    }
    assert_eq!(
        served(s.get_slot(put.slot, 0).await.unwrap()).unwrap().seq,
        seq(4)
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_creations_are_rate_limited_per_address() {
    use barking_node::limits::SlotLimits;
    let (_d, path) = db();
    let node = start_with(&path, key(0), policy(), |c| {
        c.slot_limits = SlotLimits {
            creations_per_day: 2,
            ..SlotLimits::default()
        };
    });
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let a = SigningKey::from_bytes(&[80; 32]);
    let b = SigningKey::from_bytes(&[81; 32]);
    let c = SigningKey::from_bytes(&[82; 32]);
    for k in [&a, &b] {
        s.put_slot(slot_put(k, seq(1), 0, 1, vec![1], CREATE_BITS))
            .await
            .unwrap();
    }
    // A third creation from the same address is refused, and takes nothing.
    let third = slot_put(&c, seq(1), 0, 1, vec![1], CREATE_BITS);
    assert_eq!(
        refused(s.put_slot(third.clone()).await),
        ErrorReason::RateLimited
    );
    assert_eq!(
        s.get_slot(third.slot, 0).await.unwrap(),
        barking_proto::SlotRead::NotFound
    );
    // The slots held are still refreshed.
    s.put_slot(slot_put(&a, seq(2), 0, 1, vec![2], TEST_BITS))
        .await
        .unwrap();
    // The bucket belongs to the address, not to the connection.
    let s2 = Client::connect(node.addr, node.id).await.unwrap();
    assert_eq!(refused(s2.put_slot(third).await), ErrorReason::RateLimited);
    node.stop().await;
}

/// M3: a deletion of a slot the node holds only pending parts of plants no
/// tombstone, so a stale deletion replayed with an old part cannot make a
/// fresh node read the slot as erased.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_of_a_pending_slot_leaves_no_tombstone() {
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    let old = slot_put(&key, seq(1), 0, 2, vec![1; 8], CREATE_BITS);
    let slot = old.slot;
    s.put_slot(old).await.unwrap();
    let (_, owner, sig, pow) = slot_delete(&key, seq(1), TEST_BITS);
    assert_eq!(
        refused(s.delete_slot(slot, owner, seq(1), sig, pow).await),
        ErrorReason::NotFound
    );
    assert_eq!(
        s.get_slot(slot, 0).await.unwrap(),
        barking_proto::SlotRead::NotFound
    );
    // The slot is gone: writing it again is a creation, and it completes.
    s.put_slot(slot_put(&key, seq(2), 0, 1, vec![2; 8], CREATE_BITS))
        .await
        .unwrap();
    assert_eq!(
        served(s.get_slot(slot, 0).await.unwrap()).unwrap().seq,
        seq(2)
    );
    node.stop().await;
}

/// F4: a write whose seq is older than the retention, plus a margin, is
/// refused, so parts kept past their deletion's tombstone cannot come back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ancient_slot_seq_is_refused() {
    use barking_node::store::SLOT_SEQ_MAX_AGE_SECS;
    let (_d, path) = db();
    let node = start(&path);
    let s = Client::connect(node.addr, node.id).await.unwrap();
    let key = slot_owner();
    let ancient = now() - SLOT_SEQ_MAX_AGE_SECS - 60;
    assert_eq!(
        refused(
            s.put_slot(slot_put(&key, ancient, 0, 1, vec![1], CREATE_BITS))
                .await
        ),
        ErrorReason::StaleSeq
    );
    // Within the margin: taken.
    let old = now() - SLOT_SEQ_MAX_AGE_SECS + 3_600;
    s.put_slot(slot_put(&key, old, 0, 1, vec![1], CREATE_BITS))
        .await
        .unwrap();
    node.stop().await;
}
