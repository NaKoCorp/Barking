//! Relay integration tests: real QUIC on 127.0.0.1, a recording `Pusher`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_proto::client::{Client, ClientError, Session};
use barking_proto::push::{ApnsEnv, SealKey, WakeReason, WakeToken, seal};
use barking_proto::{ErrorReason, MAX_WAKE_ITEMS, NodeId, Request, Response, tls};
use barking_push::{ConnLimits, PushOutcome, Pusher, RelayStats, bind, serve};
use ed25519_dalek::SigningKey;
use tokio::sync::{Notify, watch};

/// A key that solves the node puzzle (first key of the node test harness).
const SEED: [u8; 32] = [
    66, 125, 129, 83, 32, 106, 225, 91, 180, 232, 72, 26, 247, 131, 101, 82, 217, 244, 181, 75,
    156, 236, 14, 63, 198, 19, 50, 80, 99, 40, 172, 214,
];

#[derive(Default)]
struct Recorder {
    got: Mutex<Vec<WakeToken>>,
    notify: Notify,
}

impl Pusher for Recorder {
    async fn push(&self, token: WakeToken) -> PushOutcome {
        self.got.lock().unwrap().push(token);
        self.notify.notify_waiters();
        PushOutcome::Sent
    }
    async fn probe(&self, _env: ApnsEnv) -> PushOutcome {
        PushOutcome::Sent
    }
}

struct Relay {
    addr: std::net::SocketAddr,
    id: NodeId,
    pusher: Arc<Recorder>,
    stats: Arc<RelayStats>,
    key: SealKey,
    stop: watch::Sender<bool>,
}

fn today() -> u32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    u32::try_from(secs / 86_400).unwrap()
}

fn token(byte: u8, expires_day: u32) -> WakeToken {
    WakeToken {
        apns_token: vec![byte; 32],
        env: ApnsEnv::Sandbox,
        collapse: [byte; 16],
        expires_day,
        reason: WakeReason::Message,
    }
}

async fn start(limits: ConnLimits) -> Relay {
    let pusher = Arc::new(Recorder::default());
    start_with(limits, pusher.clone(), pusher).await
}

/// Relay served by `served`; `recorder` is what `Relay::pusher` exposes.
async fn start_with<P: Pusher>(
    limits: ConnLimits,
    served: Arc<P>,
    recorder: Arc<Recorder>,
) -> Relay {
    let key = SigningKey::from_bytes(&SEED);
    let id = NodeId::from_public_key(&key.verifying_key());
    let endpoints = bind(&["127.0.0.1:0".to_string()], &key).unwrap();
    let addr = endpoints[0].local_addr().unwrap();
    let key = SealKey::from_secret(&[7u8; 32]);
    let pusher = recorder;
    let stats = Arc::new(RelayStats::default());
    let (stop, rx) = watch::channel(false);
    tokio::spawn(serve(
        endpoints,
        id,
        vec![(3, key.clone())],
        served,
        stats.clone(),
        vec![ApnsEnv::Sandbox, ApnsEnv::Production],
        limits,
        rx,
    ));
    Relay {
        addr,
        id,
        pusher,
        stats,
        key,
        stop,
    }
}

impl Relay {
    /// A session presenting a node certificate, as nodes connect for `Wake`.
    async fn node_session(&self) -> Session {
        let identity = tls::NodeIdentity::new(&SigningKey::from_bytes(&SEED));
        Client::connect_as(self.addr, self.id, &identity)
            .await
            .unwrap()
    }

    fn sealed(&self, t: &WakeToken) -> Vec<u8> {
        seal(self.key.public(), 3, t, &mut rand::rng())
    }

    async fn wait_pushed(&self, n: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while self.pusher.got.lock().unwrap().len() < n {
            assert!(tokio::time::Instant::now() < deadline, "push not received");
            let _ = tokio::time::timeout(Duration::from_millis(50), self.pusher.notify.notified())
                .await;
        }
    }
}

#[tokio::test]
async fn valid_wake_reaches_pusher() {
    let relay = start(ConnLimits::default()).await;
    let t = token(1, today() + 1);
    let session = relay.node_session().await;
    session.wake(vec![relay.sealed(&t)]).await.unwrap();
    relay.wait_pushed(1).await;
    assert_eq!(relay.pusher.got.lock().unwrap().as_slice(), &[t]);
    assert_eq!(relay.stats.snapshot().wakes_in, 1);
    let _ = relay.stop.send(true);
}

/// Simulator tokens are 80 bytes (iOS 26).
#[tokio::test]
async fn eighty_byte_token_reaches_pusher() {
    let relay = start(ConnLimits::default()).await;
    let mut t = token(4, today() + 1);
    t.apns_token = (0..80).collect();
    let session = relay.node_session().await;
    session.wake(vec![relay.sealed(&t)]).await.unwrap();
    relay.wait_pushed(1).await;
    assert_eq!(relay.pusher.got.lock().unwrap().as_slice(), &[t]);
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn receipt_reason_reaches_pusher() {
    let relay = start(ConnLimits::default()).await;
    let mut t = token(2, today() + 1);
    t.reason = WakeReason::Receipt;
    let session = relay.node_session().await;
    session.wake(vec![relay.sealed(&t)]).await.unwrap();
    relay.wait_pushed(1).await;
    assert_eq!(relay.pusher.got.lock().unwrap().as_slice(), &[t]);
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn invalid_expired_and_unknown_key_are_counted() {
    let relay = start(ConnLimits::default()).await;
    let session = relay.node_session().await;

    let expired = relay.sealed(&token(2, today().saturating_sub(1)));
    let unknown_key = seal(
        relay.key.public(),
        9, // no such key id
        &token(3, today() + 1),
        &mut rand::rng(),
    );
    let other = SealKey::from_secret(&[8u8; 32]);
    let wrong_key = seal(other.public(), 3, &token(4, today() + 1), &mut rand::rng());
    let garbage = vec![0xAB; 50];
    for item in [expired, unknown_key, wrong_key, garbage] {
        session.wake(vec![item]).await.unwrap();
    }
    let s = relay.stats.snapshot();
    assert_eq!((s.wakes_in, s.invalid, s.expired), (4, 3, 1));
    assert!(relay.pusher.got.lock().unwrap().is_empty());
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn more_than_max_wake_items_is_malformed() {
    let relay = start(ConnLimits::default()).await;
    let session = relay.node_session().await;
    let item = relay.sealed(&token(5, today() + 1));
    let err = session
        .wake(vec![item.clone(); MAX_WAKE_ITEMS + 1])
        .await
        .unwrap_err();
    assert!(
        matches!(err, ClientError::Refused(ErrorReason::Malformed)),
        "{err:?}"
    );
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn exactly_max_wake_items_is_accepted() {
    let relay = start(ConnLimits::default()).await;
    let session = relay.node_session().await;
    // Distinct seals of one device token: no replay, the device limit.
    let t = token(5, today() + 1);
    let items: Vec<_> = (0..MAX_WAKE_ITEMS).map(|_| relay.sealed(&t)).collect();
    assert_eq!(MAX_WAKE_ITEMS, 40);
    session.wake(items).await.unwrap();
    relay.wait_pushed(6).await; // the bucket of 6; the rest is limited
    let s = relay.stats.snapshot();
    assert_eq!((s.wakes_in, s.limited), (40, 34));
    let _ = relay.stop.send(true);
}

/// A pusher that never completes.
struct Hung;
impl Pusher for Hung {
    async fn push(&self, _token: WakeToken) -> PushOutcome {
        std::future::pending().await
    }
    async fn probe(&self, _env: ApnsEnv) -> PushOutcome {
        PushOutcome::Sent
    }
}

#[tokio::test]
async fn ok_returns_while_push_is_pending() {
    let relay = start_with(ConnLimits::default(), Arc::new(Hung), Arc::default()).await;
    let session = relay.node_session().await;
    let item = relay.sealed(&token(7, today() + 1));
    tokio::time::timeout(Duration::from_secs(5), session.wake(vec![item]))
        .await
        .expect("response does not wait for the push")
        .unwrap();
    let s = relay.stats.snapshot();
    assert_eq!((s.wakes_in, s.sent, s.failed), (1, 0, 0));
    let _ = relay.stop.send(true);
}

/// Answers by the first byte of the device token.
struct Scripted;
impl Pusher for Scripted {
    async fn push(&self, token: WakeToken) -> PushOutcome {
        match token.apns_token[0] {
            1 => PushOutcome::Sent,
            2 => PushOutcome::Unregistered,
            3 | 4 => PushOutcome::Failed(429),
            5 => PushOutcome::Failed(503),
            _ => PushOutcome::Failed(418),
        }
    }
    async fn probe(&self, _env: ApnsEnv) -> PushOutcome {
        PushOutcome::Sent
    }
}

#[tokio::test]
async fn apns_errors_are_counted_by_code() {
    let relay = start_with(ConnLimits::default(), Arc::new(Scripted), Arc::default()).await;
    let session = relay.node_session().await;
    let items: Vec<_> = (1..=6u8)
        .map(|b| relay.sealed(&token(b, today() + 1)))
        .collect();
    session.wake(items).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while {
        let s = relay.stats.snapshot();
        s.sent + s.unregistered + s.failed < 6
    } {
        assert!(tokio::time::Instant::now() < deadline, "pushes not done");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let s = relay.stats.snapshot();
    assert_eq!((s.sent, s.unregistered, s.failed), (1, 1, 4));
    let slot = |code: u16| {
        barking_push::stats::APNS_CODES
            .iter()
            .position(|c| *c == code)
            .unwrap()
    };
    assert_eq!(s.apns_errors[slot(429)], 2);
    assert_eq!(s.apns_errors[slot(503)], 1);
    assert_eq!(s.apns_errors[barking_push::stats::APNS_SLOTS - 1], 1); // 418: other
    assert_eq!(s.apns_errors.iter().sum::<u64>(), 4);
    // `take` resets everything.
    assert_eq!(relay.stats.take().failed, 4);
    assert_eq!(relay.stats.snapshot(), Default::default());
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn hello_announces_relay_limits() {
    let relay = start(ConnLimits::default()).await;
    let session = Client::connect(relay.addr, relay.id).await.unwrap();
    assert_eq!(session.pow_bits(), 0);
    let l = session.limits();
    assert_eq!(l.max_mailboxes_per_fetch, 1);
    assert_eq!(
        l.max_request_bytes as usize,
        barking_proto::frame::MAX_REQUEST_BYTES
    );
    assert_eq!(
        l.max_response_bytes as usize,
        barking_proto::frame::MAX_RESPONSE_BYTES
    );
    assert!(!l.wake);
    assert!(!session.wake_supported());
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn hello_below_v8_refused() {
    // The oldest protocol a relay serves is MIN_PROTOCOL_VERSION; a peer
    // that reaches it is served whatever its own minimum.
    use barking_proto::client::MIN_PROTOCOL_VERSION as MIN;
    let relay = start(ConnLimits::default()).await;
    let session = Client::connect(relay.addr, relay.id).await.unwrap();
    for (version, min_version) in [(2, 2), (7, 7), (8, 8), (MIN, 2)] {
        let (mut send, mut recv) = session.connection().open_bi().await.unwrap();
        let hello = Request::Hello {
            version,
            min_version,
        };
        barking_proto::frame::write(&mut send, &hello, barking_proto::frame::MAX_REQUEST_BYTES)
            .await
            .unwrap();
        send.finish().unwrap();
        let resp: Response =
            barking_proto::frame::read(&mut recv, barking_proto::frame::MAX_RESPONSE_BYTES)
                .await
                .unwrap();
        match (version, resp) {
            (
                v,
                Response::Hello {
                    version,
                    min_version,
                    ..
                },
            ) if v >= MIN => {
                assert_eq!(version, barking_proto::PROTOCOL_VERSION);
                assert_eq!(min_version, MIN);
            }
            (v, Response::Error(barking_proto::ErrorReason::VersionTooOld)) if v < MIN => {}
            (_, other) => panic!("unexpected answer to Hello: {other:?}"),
        }
    }
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn clients_connect_through_retry() {
    // The first Initial of every client carries an unvalidated source
    // address and is answered with a Retry; connecting and waking still work.
    let relay = start(ConnLimits {
        max_connections: 100,
        max_connections_per_ip: 1,
    })
    .await;
    let session = relay.node_session().await;
    session
        .wake(vec![relay.sealed(&token(8, today() + 1))])
        .await
        .unwrap();
    relay.wait_pushed(1).await;
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn other_requests_are_unsupported() {
    let relay = start(ConnLimits::default()).await;
    let session = Client::connect(relay.addr, relay.id).await.unwrap();
    let resp = session
        .request(&Request::Fetch {
            mailboxes: vec![],
            cursor: None,
            max_bytes: 1024,
        })
        .await
        .unwrap();
    assert_eq!(resp, Response::Error(ErrorReason::Unsupported));
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn repeated_token_is_rate_limited() {
    let relay = start(ConnLimits::default()).await;
    let session = relay.node_session().await;
    let t = token(6, today() + 1);
    session
        .wake((0..8).map(|_| relay.sealed(&t)).collect())
        .await
        .unwrap();
    relay.wait_pushed(6).await;
    let s = relay.stats.snapshot();
    assert_eq!((s.wakes_in, s.limited), (8, 2));
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn per_ip_connection_cap_refuses_extra_connections() {
    let relay = start(ConnLimits {
        max_connections: 100,
        max_connections_per_ip: 1,
    })
    .await;
    let first = Client::connect(relay.addr, relay.id).await.unwrap();
    let r = Client::connect(relay.addr, relay.id).await;
    assert!(
        matches!(r, Err(ClientError::ConnectionRefused)),
        "{:?}",
        r.err()
    );
    drop(first);
    let _ = relay.stop.send(true);
}

#[tokio::test]
async fn one_peer_cannot_exceed_its_intake_budget() {
    let relay = start(ConnLimits::default()).await;
    let session = relay.node_session().await;
    // Junk is opened (and fails) only within the peer's budget: 400 in a
    // burst, 200 more per second.
    let junk = vec![0xAB; 50];
    let mut node_full = 0;
    for _ in 0..1000 / MAX_WAKE_ITEMS {
        match session.wake(vec![junk.clone(); MAX_WAKE_ITEMS]).await {
            Ok(()) => {}
            // Items dropped over budget: the node is told, and reroutes.
            Err(ClientError::Refused(ErrorReason::NodeFull)) => node_full += 1,
            Err(e) => panic!("{e:?}"),
        }
    }
    let s = relay.stats.snapshot();
    assert_eq!(s.wakes_in, 1000);
    assert!(s.over_budget > 0, "{s:?}");
    assert!(node_full > 0);
    assert_eq!(s.invalid + s.over_budget, 1000, "{s:?}");
    let _ = relay.stop.send(true);
}

/// F1: `Wake` is only taken from a connection with a node certificate;
/// anyone may still say `Hello`.
#[tokio::test]
async fn wake_without_node_cert_refused() {
    let relay = start(ConnLimits::default()).await;
    let session = Client::connect(relay.addr, relay.id).await.unwrap();
    let err = session
        .wake(vec![relay.sealed(&token(1, today() + 1))])
        .await
        .unwrap_err();
    assert!(
        matches!(err, ClientError::Refused(ErrorReason::Unsupported)),
        "{err:?}"
    );
    // Refused unopened, nothing pushed.
    assert_eq!(relay.stats.snapshot(), Default::default());
    assert!(relay.pusher.got.lock().unwrap().is_empty());
    let _ = relay.stop.send(true);
}

/// F4, F34: items shed for lack of permits are answered `NodeFull`, not `Ok`.
#[tokio::test]
async fn shed_items_answer_node_full() {
    let relay = start_with(ConnLimits::default(), Arc::new(Hung), Arc::default()).await;
    let session = relay.node_session().await;
    // Distinct devices: 32 pushes hang, holding this group's permits.
    let items: Vec<_> = (0..40u8)
        .map(|b| relay.sealed(&token(b, today() + 1)))
        .collect();
    let err = session.wake(items).await.unwrap_err();
    assert!(
        matches!(err, ClientError::Refused(ErrorReason::NodeFull)),
        "{err:?}"
    );
    let s = relay.stats.snapshot();
    assert_eq!((s.wakes_in, s.shed), (40, 8));
    let _ = relay.stop.send(true);
}

/// F16: a sealed token sent again within a minute is not pushed again (and
/// the node is still answered `Ok`: nothing was lost).
#[tokio::test]
async fn same_sealed_token_replayed_within_60s_pushed_once() {
    let relay = start(ConnLimits::default()).await;
    let session = relay.node_session().await;
    let item = relay.sealed(&token(9, today() + 1));
    session.wake(vec![item.clone()]).await.unwrap();
    session.wake(vec![item]).await.unwrap();
    relay.wait_pushed(1).await;
    let s = relay.stats.snapshot();
    assert_eq!((s.wakes_in, s.replayed, s.limited), (2, 1, 0));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(relay.pusher.got.lock().unwrap().len(), 1);
    let _ = relay.stop.send(true);
}

/// What the relay answers a connection it closes after the handshake: the
/// application close code.
async fn close_code(conn: &quinn::Connection) -> u32 {
    let e = tokio::time::timeout(Duration::from_secs(10), conn.closed())
        .await
        .expect("closed in time");
    match e {
        quinn::ConnectionError::ApplicationClosed(c) => {
            u32::try_from(c.error_code.into_inner()).expect("small code")
        }
        other => panic!("not an application close: {other:?}"),
    }
}

/// The 16-per-node cap is applied once the handshake has shown the node:
/// real connections, the 17th is closed with `CLOSE_CAPS`.
#[tokio::test]
async fn node_connection_cap_applies_after_handshake() {
    let relay = start(ConnLimits {
        max_connections: 1_000,
        max_connections_per_ip: 100,
    })
    .await;
    let mut held = Vec::new();
    for _ in 0..16 {
        held.push(relay.node_session().await);
    }
    let identity = tls::NodeIdentity::new(&SigningKey::from_bytes(&SEED));
    let ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls::node_client_config_for(
        relay.id, &identity,
    ))
    .unwrap();
    let conn = ep
        .connect_with(
            quinn::ClientConfig::new(Arc::new(crypto)),
            relay.addr,
            tls::CERT_NAME,
        )
        .unwrap()
        .await
        .unwrap();
    assert_eq!(
        close_code(&conn).await,
        barking_push::server::CLOSE_CAPS,
        "the 17th connection of a node is closed"
    );
    // The held ones are untouched, and a freed slot is usable again.
    held[0]
        .wake(vec![relay.sealed(&token(1, today() + 1))])
        .await
        .unwrap();
    held.pop();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if Client::connect_as(relay.addr, relay.id, &identity)
            .await
            .is_ok()
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "slot never freed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = relay.stop.send(true);
}

/// An anonymous connection beyond 80 % of `max_connections` is closed after
/// its handshake with `CLOSE_CAPS`, while a node still gets in.
#[tokio::test]
async fn anonymous_in_reserve_is_closed_after_handshake() {
    let relay = start(ConnLimits {
        max_connections: 10,
        max_connections_per_ip: 100,
    })
    .await;
    let mut anon = Vec::new();
    for _ in 0..8 {
        anon.push(Client::connect(relay.addr, relay.id).await.unwrap());
    }
    let (_ep, conn) = barking_proto::client::open_connection(relay.addr, relay.id)
        .await
        .unwrap();
    assert_eq!(close_code(&conn).await, barking_push::server::CLOSE_CAPS);
    let node = relay.node_session().await;
    node.wake(vec![relay.sealed(&token(2, today() + 1))])
        .await
        .unwrap();
    let _ = relay.stop.send(true);
}
