//! Attachment chunks on a running node (protocol 7): deposit, read without
//! signature, signed deletion, expiry, quotas and the capability the node
//! announces. Its own test binary: some tests move the process-wide test
//! clock, so every test of this binary holds `CLOCK` (`cargo test` runs them
//! in one process).

use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_node::testing::{
    LONG, NodeSpec, TestNode, anon, local_dht, local_socket, set_clock_offset, start_node,
};
use barking_packet::{DEFAULT_HOPS, Kind, MailboxId, Packet, PacketId, Tier};
use barking_proto::chunk::{CHUNK_LIFETIME_SECS, delete_signed_bytes};
use barking_proto::client::{self, ClientError, Session};
use barking_proto::{ChunkRead, ErrorReason, MAX_CHUNK_BYTES, MIN_CHUNK_BYTES, Request, Response};
use ed25519_dalek::{Signer, SigningKey};
use tokio::sync::{Mutex, MutexGuard};

/// Held by every test: the clock offset is process-wide.
static CLOCK: Mutex<()> = Mutex::const_new(());

/// The clock lock; the offset goes back to 0 when it is dropped, even after
/// a failed assertion.
struct Clock(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for Clock {
    fn drop(&mut self) {
        set_clock_offset(0);
    }
}

async fn clock() -> Clock {
    let g = CLOCK.lock().await;
    set_clock_offset(0);
    Clock(g)
}

const MIB: usize = 1 << 20;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn node_with(configure: impl FnOnce(&mut NodeSpec)) -> TestNode {
    let (socket, v4) = local_socket();
    let mut spec = NodeSpec::new(0, None);
    configure(&mut spec);
    start_node(spec, vec![socket], SocketAddr::V4(v4))
}

/// A node of another key than `node_with`'s.
fn other_node() -> TestNode {
    let (socket, v4) = local_socket();
    start_node(NodeSpec::new(1, None), vec![socket], SocketAddr::V4(v4))
}

/// A node with a hash table (it answers `Ping` with its record).
fn dht_node_with(configure: impl FnOnce(&mut NodeSpec)) -> TestNode {
    let (socket, v4) = local_socket();
    let mut spec = NodeSpec::new(0, Some(local_dht(v4, vec![], 1 << 20)));
    configure(&mut spec);
    start_node(spec, vec![socket], SocketAddr::V4(v4))
}

fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn deletion_key() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

async fn put(s: &mut Session, id: u8, key: &SigningKey, bytes: &[u8]) -> Result<u64, ErrorReason> {
    s.put_chunk(
        [id; 32],
        key.verifying_key().to_bytes(),
        now() + 86_400,
        bytes,
    )
    .await
    .expect("put answered")
}

async fn delete(
    s: &mut Session,
    key: &SigningKey,
    signer: &SigningKey,
    at: u64,
) -> Result<(), ErrorReason> {
    let dk = key.verifying_key().to_bytes();
    let sig = signer
        .sign(&delete_signed_bytes(&s.node_id(), &dk, at))
        .to_bytes();
    s.delete_chunks_proved(dk, at, sig)
        .await
        .expect("delete answered")
}

async fn read(s: &Session, id: u8) -> ChunkRead {
    s.get_chunk([id; 32]).await.expect("get answered")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn put_then_get_without_signature() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let mut s = anon(&node).await;
    assert!(s.attachments_supported());
    assert_eq!(s.limits().max_chunk_bytes, MAX_CHUNK_BYTES);
    let bytes = data(MAX_CHUNK_BYTES as usize, 7);
    assert_eq!(bytes.len(), 4 * MIB + 16);
    let key = deletion_key();
    // Asked a little beyond 7 days (within the clock skew): the node keeps
    // it 7 days at most and says so.
    let stored = s
        .put_chunk(
            [1; 32],
            key.verifying_key().to_bytes(),
            now() + CHUNK_LIFETIME_SECS + 3_000,
            &bytes,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(stored <= now() + CHUNK_LIFETIME_SECS, "expiry clamped");
    assert!(stored + 60 >= now() + CHUNK_LIFETIME_SECS);
    assert_eq!(node.chunk_puts(), 1);
    assert_eq!(node.stored_chunks(), 1);
    assert_eq!(node.chunk_files(), 1);
    // Another session, no signature: the id is enough.
    let other = anon(&node).await;
    let ChunkRead::Data {
        bytes: got,
        expires_at,
    } = read(&other, 1).await
    else {
        panic!("chunk not found");
    };
    assert!(got == bytes, "same bytes");
    assert_eq!(expires_at, stored);
    assert!(expires_at <= now() + 604_800);
    assert_eq!(read(&other, 2).await, ChunkRead::NotFound);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn put_with_wrong_hash_is_malformed_and_not_stored() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(64 * 1024, 1);
    let mut req = barking_proto::PutChunk {
        chunk: [3; 32],
        len: bytes.len() as u32,
        // The hash of other bytes.
        data_hash: *blake3::hash(b"other bytes").as_bytes(),
        delete_key: key.verifying_key().to_bytes(),
        expires_at: now() + 3_600,
        pow: 0,
    };
    req.pow = barking_proto::chunk::solve_put_pow(&req, &s.node_id(), s.pow_bits()).unwrap();
    let (mut send, mut recv) = s.connection().open_bi().await.unwrap();
    barking_proto::frame::write(
        &mut send,
        &Request::from(req),
        barking_proto::frame::MAX_REQUEST_BYTES,
    )
    .await
    .unwrap();
    send.write_all(&bytes).await.unwrap();
    send.finish().unwrap();
    let resp: Response =
        barking_proto::frame::read(&mut recv, barking_proto::frame::MAX_RESPONSE_BYTES)
            .await
            .unwrap();
    assert_eq!(resp, Response::Error(ErrorReason::Malformed));
    assert_eq!(node.stored_chunks(), 0);
    assert_eq!(node.chunk_files(), 0);
    assert_eq!(node.chunk_puts(), 0);
    assert_eq!(read(&s, 3).await, ChunkRead::NotFound);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_needs_the_key_signature() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(2 * MIB, 2);
    put(&mut s, 4, &key, &bytes).await.unwrap();
    put(&mut s, 5, &key, &bytes).await.unwrap();
    assert_eq!(node.stored_chunks(), 2);
    let at = now();
    // Signed by another key: refused, the chunks stay.
    let thief = SigningKey::from_bytes(&[43; 32]);
    assert_eq!(
        delete(&mut s, &key, &thief, at).await,
        Err(ErrorReason::Malformed)
    );
    assert!(matches!(read(&s, 4).await, ChunkRead::Data { .. }));
    // Signed by the deletion key: both chunks and their files go.
    assert_eq!(delete(&mut s, &key, &key, at).await, Ok(()));
    assert_eq!(read(&s, 4).await, ChunkRead::NotFound);
    assert_eq!(read(&s, 5).await, ChunkRead::NotFound);
    assert_eq!(node.stored_chunks(), 0);
    assert_eq!(node.chunk_files(), 0);
    // Nothing left to delete: still `Ok`.
    assert_eq!(delete(&mut s, &key, &key, at).await, Ok(()));
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replayed_delete_spares_reupload() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(256 * 1024, 3);
    put(&mut s, 6, &key, &bytes).await.unwrap();
    let at = now();
    assert_eq!(delete(&mut s, &key, &key, at).await, Ok(()));
    assert_eq!(read(&s, 6).await, ChunkRead::NotFound);
    // The re-upload lands at least 2 s after the deletion's time.
    set_clock_offset(2);
    put(&mut s, 6, &key, &bytes).await.unwrap();
    // The same deletion, sent again, spares it.
    assert_eq!(delete(&mut s, &key, &key, at).await, Ok(()));
    let ChunkRead::Data { bytes: got, .. } = read(&s, 6).await else {
        panic!("the re-upload was erased");
    };
    assert!(got == bytes);
    assert_eq!(node.stored_chunks(), 1);
    assert_eq!(node.chunk_files(), 1);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_then_reput_and_put_then_delete_keep_rows_and_files_together() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let key = deletion_key();
    let bytes = data(512 * 1024, 4);
    let mut a = anon(&node).await;
    let mut b = anon(&node).await;
    for round in 0..6u8 {
        // A deletion and a re-upload of the same chunk race; whatever the
        // order, a row has its file and a file its row.
        put(&mut a, 7, &key, &bytes).await.unwrap();
        set_clock_offset(u64::from(round) * 2 + 2);
        let at = now() + u64::from(round) * 2 + 2;
        let (p, d) = tokio::join!(put(&mut a, 7, &key, &bytes), delete(&mut b, &key, &key, at));
        p.unwrap();
        d.unwrap();
        assert_eq!(
            node.stored_chunks(),
            node.chunk_files() as u64,
            "round {round}"
        );
        match read(&a, 7).await {
            ChunkRead::Data { bytes: got, .. } => assert!(got == bytes),
            ChunkRead::NotFound => assert_eq!(node.stored_chunks(), 0),
            ChunkRead::WrongLength => panic!("its own length"),
        }
    }
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chunks_expire_after_seven_days() {
    let _clock = clock().await;
    let node = node_with(|spec| spec.purge_interval = Some(Duration::from_millis(100)));
    let mut s = anon(&node).await;
    let key = deletion_key();
    put(&mut s, 8, &key, &data(64 * 1024, 5)).await.unwrap();
    assert_eq!(node.chunk_files(), 1);
    set_clock_offset(604_800 + 120);
    let deadline = tokio::time::Instant::now() + LONG;
    while node.stored_chunks() > 0 || node.chunk_files() > 0 {
        assert!(tokio::time::Instant::now() < deadline, "chunk not purged");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(read(&s, 8).await, ChunkRead::NotFound);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attachment_quota_is_separate() {
    let _clock = clock().await;
    let node = node_with(|spec| spec.attachments_max_bytes = 8 * MIB as u64 + 32);
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(MAX_CHUNK_BYTES as usize, 6);
    put(&mut s, 9, &key, &bytes).await.unwrap();
    put(&mut s, 10, &key, &bytes).await.unwrap();
    assert_eq!(
        put(&mut s, 11, &key, &bytes).await,
        Err(ErrorReason::NodeFull)
    );
    assert_eq!(node.stored_chunks(), 2);
    assert_eq!(node.chunk_files(), 2);
    // Messages have their own quota.
    let packet = Packet {
        kind: Kind::Message,
        hops: DEFAULT_HOPS,
        tier: Tier::S,
        id: PacketId([1; 16]),
        expires_at: u32::try_from(now() + 86_400).unwrap(),
        mailbox: MailboxId([1; 16]),
        payload: vec![1; 16],
    };
    assert_eq!(s.deposit(&packet.encode()).await.unwrap(), Ok(()));
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn per_address_daily_bytes() {
    let _clock = clock().await;
    let node = node_with(|spec| {
        spec.chunk_bytes_per_ip_per_day = 8 * MIB as u64 + 32;
        spec.shared_ip = false;
    });
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(MAX_CHUNK_BYTES as usize, 8);
    put(&mut s, 12, &key, &bytes).await.unwrap();
    put(&mut s, 13, &key, &bytes).await.unwrap();
    assert_eq!(
        put(&mut s, 14, &key, &bytes).await,
        Err(ErrorReason::RateLimited)
    );
    assert_eq!(node.stored_chunks(), 2);
    assert_eq!(node.chunk_puts(), 2);
    node.stop().await;
}

/// A transfer slower than the connection's idle timeout, within its own
/// deadline, is not cut: a stream running keeps the connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_transfer_outlasts_the_idle_timeout() {
    let _clock = clock().await;
    let node = node_with(|spec| {
        spec.idle_timeout = Some(Duration::from_secs(2));
        // 1 MiB at 256 KiB/s: about 4 s each way.
        spec.chunk_rate = Some(256 * 1024);
    });
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(MIB, 10);
    let started = tokio::time::Instant::now();
    put(&mut s, 16, &key, &bytes).await.unwrap();
    assert!(started.elapsed() > Duration::from_secs(3));
    let started = tokio::time::Instant::now();
    let ChunkRead::Data { bytes: got, .. } = read(&s, 16).await else {
        panic!("chunk not found");
    };
    assert!(started.elapsed() > Duration::from_secs(3));
    assert!(got == bytes);
    node.stop().await;
}

/// Opens a deposit of `len` bytes and sends the first `sent` of them.
async fn partial_put(s: &Session, id: u8, len: usize, sent: usize) -> quinn::SendStream {
    let key = deletion_key();
    let bytes = data(len, 11);
    let mut req = barking_proto::PutChunk {
        chunk: [id; 32],
        len: len as u32,
        data_hash: *blake3::hash(&bytes).as_bytes(),
        delete_key: key.verifying_key().to_bytes(),
        expires_at: now() + 3_600,
        pow: 0,
    };
    req.pow = barking_proto::chunk::solve_put_pow(&req, &s.node_id(), s.pow_bits()).unwrap();
    let (mut send, _recv) = s.connection().open_bi().await.unwrap();
    barking_proto::frame::write(
        &mut send,
        &Request::from(req),
        barking_proto::frame::MAX_REQUEST_BYTES,
    )
    .await
    .unwrap();
    send.write_all(&bytes[..sent]).await.unwrap();
    send
}

async fn wait_temp_files(node: &TestNode, n: usize) {
    let deadline = tokio::time::Instant::now() + LONG;
    while node.temp_chunk_files() != n {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} temporary files, {n} expected",
            node.temp_chunk_files()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A body cut mid-stream, or a deposit stopped with the node, leaves no
/// temporary file behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cut_bodies_leave_no_temporary_file() {
    let _clock = clock().await;
    let node = node_with(|spec| spec.chunk_rate = Some(256 * 1024));
    let s = anon(&node).await;
    let mut send = partial_put(&s, 17, MIB, 256 * 1024).await;
    wait_temp_files(&node, 1).await;
    send.reset(0u32.into()).unwrap();
    wait_temp_files(&node, 0).await;
    assert_eq!(node.stored_chunks(), 0);

    // The node stops while a deposit is in progress.
    let _send = partial_put(&s, 18, MIB, 256 * 1024).await;
    wait_temp_files(&node, 1).await;
    let stopped = node.halt().await;
    assert_eq!(stopped.temp_chunk_files(), 0);
}

/// A key's chunks are deleted over several database operations.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_of_many_chunks_goes_by_batches() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(MIN_CHUNK_BYTES as usize, 12);
    let n = 300;
    for i in 0..n {
        let mut id = [0u8; 32];
        id[..2].copy_from_slice(&(i as u16).to_le_bytes());
        s.put_chunk(id, key.verifying_key().to_bytes(), now() + 3_600, &bytes)
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(node.stored_chunks(), n);
    assert_eq!(node.chunk_files(), n as usize);
    assert_eq!(delete(&mut s, &key, &key, now()).await, Ok(()));
    assert_eq!(node.stored_chunks(), 0);
    assert_eq!(node.chunk_files(), 0);
    node.stop().await;
}

async fn pong_record(node: &TestNode) -> barking_proto::NodeRecord {
    let s = anon(node).await;
    match s.request(&Request::Ping { from: None }).await.unwrap() {
        Response::Pong { record } => record,
        other => panic!("Pong expected, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabled_node_refuses_and_announces_none() {
    let _clock = clock().await;
    let node = dht_node_with(|spec| spec.attachments_max_bytes = 0);
    let mut s = anon(&node).await;
    assert!(!s.attachments_supported());
    assert_eq!(s.limits().max_chunk_bytes, 0);
    let key = deletion_key();
    assert_eq!(
        put(&mut s, 15, &key, &data(64 * 1024, 9)).await,
        Err(ErrorReason::Unsupported)
    );
    assert!(matches!(
        s.get_chunk([15; 32]).await,
        Err(ClientError::Refused(ErrorReason::Unsupported))
    ));
    assert_eq!(
        delete(&mut s, &key, &key, now()).await,
        Err(ErrorReason::Unsupported)
    );
    assert_eq!(node.stored_chunks(), 0);
    assert!(!pong_record(&node).await.attachments);
    node.stop().await;

    let node = dht_node_with(|_| {});
    assert!(pong_record(&node).await.attachments);
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_protocol_is_refused() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let (_endpoint, conn) = client::open_connection(node.addr, node.id).await.unwrap();
    let resp = client::request(
        &conn,
        &Request::Hello {
            version: 6,
            min_version: 6,
        },
    )
    .await
    .unwrap();
    assert_eq!(resp, Response::Error(ErrorReason::VersionTooOld));
    node.stop().await;
}

#[test]
fn client_and_node_share_the_chunk_deadline() {
    // 10 s + len / 32 KiB/s, the same rule on both sides.
    assert_eq!(client::chunk_timeout(0), Duration::from_secs(10));
    assert_eq!(client::chunk_timeout(32 * 1024), Duration::from_secs(11));
    assert_eq!(
        client::chunk_timeout(MAX_CHUNK_BYTES),
        barking_proto::chunk::chunk_deadline(MAX_CHUNK_BYTES)
    );
    // About 138 s for a full chunk: a slow phone is not cut early.
    assert!(client::chunk_timeout(MAX_CHUNK_BYTES) > Duration::from_secs(138));
}

/// Plan, "live byte progress": a put's body goes in pieces of
/// `CHUNK_PIECE_BYTES`, each reported with the bytes of the chunk moved so
/// far, the last one at its length.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn put_chunk_reports_pieces() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(4 * MIB + 16, 12);
    let seen = std::sync::Mutex::new(Vec::new());
    let hook = |b: u64| {
        seen.lock().unwrap().push(b);
        true
    };
    let stored = s
        .put_chunk_with(
            [40; 32],
            key.verifying_key().to_bytes(),
            now() + 3_600,
            &bytes,
            &hook,
        )
        .await
        .unwrap();
    assert!(stored.is_ok(), "{stored:?}");
    let seen = seen.into_inner().unwrap();
    assert!(seen.len() >= 64, "{} calls", seen.len());
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
    assert_eq!(seen.last().copied(), Some(bytes.len() as u64));
    assert!(
        seen.windows(2)
            .all(|w| w[1] - w[0] <= client::CHUNK_PIECE_BYTES as u64)
    );
    assert_eq!(node.stored_chunks(), 1);

    // A read reports its pieces the same way.
    let seen = std::sync::Mutex::new(Vec::new());
    let hook = |b: u64| {
        seen.lock().unwrap().push(b);
        true
    };
    let ChunkRead::Data { bytes: got, .. } = s.get_chunk_with([40; 32], None, &hook).await.unwrap()
    else {
        panic!("chunk not found");
    };
    assert!(got == bytes);
    let seen = seen.into_inner().unwrap();
    assert!(seen.len() >= 64, "{} calls", seen.len());
    assert!(seen.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(seen.last().copied(), Some(bytes.len() as u64));
    node.stop().await;
}

/// A hook answering `false` stops the put within a piece: the stream is
/// reset, the call is `Cancelled` and the node stores nothing; a read
/// stopped the same way is `Cancelled` too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn put_chunk_hook_false_cancels() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(4 * MIB + 16, 13);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let hook = |_| calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 < 3;
    let r = s
        .put_chunk_with(
            [41; 32],
            key.verifying_key().to_bytes(),
            now() + 3_600,
            &bytes,
            &hook,
        )
        .await;
    assert!(matches!(r, Err(ClientError::Cancelled)), "{r:?}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 3);
    wait_temp_files(&node, 0).await;
    assert_eq!(node.stored_chunks(), 0);

    // The session still works; a read stopped at its first piece.
    put(&mut s, 42, &key, &data(MIB, 14)).await.unwrap();
    let r = s.get_chunk_with([42; 32], None, &|b| b == 0).await;
    assert!(matches!(r, Err(ClientError::Cancelled)), "{r:?}");
    let ChunkRead::Data { bytes: got, .. } = read(&s, 42).await else {
        panic!("chunk not found");
    };
    assert!(got == data(MIB, 14));
    node.stop().await;
}

/// Sends `req` and its `bytes` as is, and reads the answer.
async fn raw_put(s: &Session, req: barking_proto::PutChunk, bytes: &[u8]) -> Response {
    let (mut send, mut recv) = s.connection().open_bi().await.unwrap();
    barking_proto::frame::write(
        &mut send,
        &Request::from(req),
        barking_proto::frame::MAX_REQUEST_BYTES,
    )
    .await
    .unwrap();
    // A refusal stops the stream before the body: the write may fail.
    let _ = send.write_all(bytes).await;
    let _ = send.finish();
    barking_proto::frame::read(&mut recv, barking_proto::frame::MAX_RESPONSE_BYTES)
        .await
        .unwrap()
}

/// Puts `bytes` as chunk `id` until the node takes it: the bytes of the
/// day a deposit gives back land just after its stream ends.
async fn put_when_given_back(s: &mut Session, id: u8, bytes: &[u8]) {
    let deadline = tokio::time::Instant::now() + LONG;
    loop {
        match put(s, id, &deletion_key(), bytes).await {
            Ok(_) => return,
            Err(ErrorReason::RateLimited) => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the day's bytes never came back"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(r) => panic!("{r:?}"),
        }
    }
}

/// The bytes of the day are taken before the body and given back unless
/// the chunk ends stored: a deposit cut, or with the wrong hash, spends
/// nothing; one running holds them, so two cannot both take the last.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daily_bytes_only_for_chunks_stored() {
    let _clock = clock().await;
    let node = node_with(|spec| {
        // One chunk a day.
        spec.chunk_bytes_per_ip_per_day = u64::from(MAX_CHUNK_BYTES);
        spec.shared_ip = false;
    });
    let mut s = anon(&node).await;
    let len = MAX_CHUNK_BYTES as usize;
    // A deposit announced, then cut: while it runs, its bytes are held.
    let mut cut = partial_put(&s, 20, len, 64 * 1024).await;
    wait_temp_files(&node, 1).await;
    assert_eq!(
        put(&mut s, 21, &deletion_key(), &data(len, 1)).await,
        Err(ErrorReason::RateLimited)
    );
    cut.reset(0u32.into()).unwrap();
    wait_temp_files(&node, 0).await;
    // Given back: the day's chunk can still be stored.
    put_when_given_back(&mut s, 21, &data(len, 1)).await;
    assert_eq!(
        put(&mut s, 22, &deletion_key(), &data(len, 2)).await,
        Err(ErrorReason::RateLimited)
    );
    // Deleted (the held bytes free), the day is still spent.
    assert_eq!(
        delete(&mut s, &deletion_key(), &deletion_key(), now()).await,
        Ok(())
    );
    assert_eq!(
        put(&mut s, 22, &deletion_key(), &data(len, 2)).await,
        Err(ErrorReason::RateLimited)
    );
    node.stop().await;

    // The wrong hash: refused after the body, given back.
    let node = node_with(|spec| {
        spec.chunk_bytes_per_ip_per_day = u64::from(MAX_CHUNK_BYTES);
        spec.shared_ip = false;
    });
    let mut s = anon(&node).await;
    let bytes = data(len, 3);
    let mut req = barking_proto::PutChunk {
        chunk: [23; 32],
        len: len as u32,
        data_hash: *blake3::hash(b"other bytes").as_bytes(),
        delete_key: deletion_key().verifying_key().to_bytes(),
        expires_at: now() + 3_600,
        pow: 0,
    };
    req.pow = barking_proto::chunk::solve_put_pow(&req, &s.node_id(), s.pow_bits()).unwrap();
    assert_eq!(
        raw_put(&s, req, &bytes).await,
        Response::Error(ErrorReason::Malformed)
    );
    put_when_given_back(&mut s, 24, &bytes).await;
    assert_eq!(node.stored_chunks(), 1);
    node.stop().await;
}

/// One address group holds at most its share of the quota: beyond, its
/// deposits are refused (`NodeFull`) while other nodes' room is untouched;
/// a deletion frees its share.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_group_holds_its_share_only() {
    let _clock = clock().await;
    let node = node_with(|spec| {
        // Room for four chunks, half of it for one group: two chunks.
        spec.attachments_max_bytes = 4 * u64::from(MAX_CHUNK_BYTES);
        spec.chunk_held_percent = 50;
    });
    let mut s = anon(&node).await;
    let key = deletion_key();
    let bytes = data(MAX_CHUNK_BYTES as usize, 30);
    put(&mut s, 30, &key, &bytes).await.unwrap();
    put(&mut s, 31, &key, &bytes).await.unwrap();
    assert_eq!(
        put(&mut s, 32, &key, &bytes).await,
        Err(ErrorReason::NodeFull)
    );
    assert_eq!(node.stored_chunks(), 2);
    assert_eq!(node.temp_chunk_files(), 0);
    // Its own chunk uploaded again fits: its bytes are counted once.
    put(&mut s, 31, &key, &bytes).await.unwrap();
    // A deletion frees the group's share.
    assert_eq!(delete(&mut s, &key, &key, now()).await, Ok(()));
    put(&mut s, 32, &key, &bytes).await.unwrap();
    put(&mut s, 33, &key, &bytes).await.unwrap();
    node.stop().await;
}

/// A chunk id held, live, under another key is refused (`Malformed`); once
/// expired, purged or not, it no longer holds the id: the sender can store
/// its chunk there again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_chunk_does_not_hold_its_id() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let mut s = anon(&node).await;
    let squatter = SigningKey::from_bytes(&[44; 32]);
    let bytes = data(64 * 1024, 40);
    s.put_chunk(
        [40; 32],
        squatter.verifying_key().to_bytes(),
        now() + 60,
        &bytes,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        put(&mut s, 40, &deletion_key(), &bytes).await,
        Err(ErrorReason::Malformed)
    );
    // Expired, not purged yet (no purge ran): the id is free.
    set_clock_offset(120);
    assert_eq!(node.stored_chunks(), 1);
    s.put_chunk(
        [40; 32],
        deletion_key().verifying_key().to_bytes(),
        now() + 86_400,
        &bytes,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(node.stored_chunks(), 1);
    assert!(matches!(read(&s, 40).await, ChunkRead::Data { .. }));
    // The squatter's deletion no longer touches it.
    assert_eq!(
        delete(&mut s, &squatter, &squatter, now() + 120).await,
        Ok(())
    );
    assert!(matches!(read(&s, 40).await, ChunkRead::Data { .. }));
    node.stop().await;
}

/// A deletion names its node: the same deletion sent to another holder is
/// refused there (`Malformed`), and one dated more than two minutes ahead
/// is refused everywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_is_bound_to_its_node_and_time() {
    let _clock = clock().await;
    let a = node_with(|_| {});
    let b = other_node();
    let mut sa = anon(&a).await;
    let mut sb = anon(&b).await;
    let key = deletion_key();
    let dk = key.verifying_key().to_bytes();
    let bytes = data(64 * 1024, 50);
    put(&mut sa, 50, &key, &bytes).await.unwrap();
    put(&mut sb, 50, &key, &bytes).await.unwrap();
    // Signed for A, replayed on B: refused, B keeps its chunk.
    let at = now();
    let for_a = key.sign(&delete_signed_bytes(&a.id, &dk, at)).to_bytes();
    assert_eq!(
        sb.delete_chunks_proved(dk, at, for_a).await.unwrap(),
        Err(ErrorReason::Malformed)
    );
    assert!(matches!(read(&sb, 50).await, ChunkRead::Data { .. }));
    assert_eq!(
        sa.delete_chunks_proved(dk, at, for_a).await.unwrap(),
        Ok(())
    );
    assert_eq!(read(&sa, 50).await, ChunkRead::NotFound);
    // Ahead by more than two minutes: refused.
    let ahead = now() + 600;
    assert_eq!(
        delete(&mut sb, &key, &key, ahead).await,
        Err(ErrorReason::Malformed)
    );
    assert!(matches!(read(&sb, 50).await, ChunkRead::Data { .. }));
    assert_eq!(delete(&mut sb, &key, &key, now() + 60).await, Ok(()));
    assert_eq!(read(&sb, 50).await, ChunkRead::NotFound);
    a.stop().await;
    b.stop().await;
}

/// A deposit's proof of work is bound to its node: a proof computed for A
/// is too weak on B.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn put_pow_is_bound_to_its_node() {
    let _clock = clock().await;
    let a = node_with(|_| {});
    let b = other_node();
    let sa = anon(&a).await;
    let sb = anon(&b).await;
    let bytes = data(64 * 1024, 60);
    let mut req = barking_proto::PutChunk {
        chunk: [60; 32],
        len: bytes.len() as u32,
        data_hash: *blake3::hash(&bytes).as_bytes(),
        delete_key: deletion_key().verifying_key().to_bytes(),
        expires_at: now() + 3_600,
        pow: 0,
    };
    let bits = sa.pow_bits();
    // A proof for A that does not happen to pass for B too.
    req.pow = (0u64..)
        .find(|n| {
            barking_proto::chunk::check_put_pow(&req, &a.id, *n, bits)
                && !barking_proto::chunk::check_put_pow(&req, &b.id, *n, bits)
        })
        .unwrap();
    assert_eq!(
        raw_put(&sb, req.clone(), &bytes).await,
        Response::Error(ErrorReason::PowTooWeak)
    );
    assert_eq!(b.stored_chunks(), 0);
    assert!(matches!(
        raw_put(&sa, req, &bytes).await,
        Response::ChunkStored { .. }
    ));
    a.stop().await;
    b.stop().await;
}

/// A sender that announces a chunk and sends nothing more loses its stream
/// at the pace's limit (`ChunkPace`: 15 s of slack, then 32 KiB/s), long
/// before the chunk's deadline (about 143 s for 4 MiB).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_sender_is_dropped_early() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let s = anon(&node).await;
    let started = tokio::time::Instant::now();
    let _send = partial_put(&s, 70, MAX_CHUNK_BYTES as usize, 64 * 1024).await;
    wait_temp_files(&node, 1).await;
    let deadline = started + Duration::from_secs(40);
    while node.temp_chunk_files() > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "stalled deposit kept"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(started.elapsed() > Duration::from_secs(10));
    assert_eq!(node.stored_chunks(), 0);
    node.stop().await;
}

/// Slow deposits never take every chunk stream: reads keep a share of
/// their own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deposits_leave_streams_to_reads() {
    let _clock = clock().await;
    let node = node_with(|_| {});
    let mut s = anon(&node).await;
    let key = deletion_key();
    put(&mut s, 80, &key, &data(64 * 1024, 80)).await.unwrap();
    // Deposits held open, each on its own connection (4 streams each),
    // until the node refuses one more.
    let limits = barking_node::limits::ChunkLimits::default();
    let mut open = Vec::new();
    for i in 0..limits.streams_one_way() {
        let other = anon(&node).await;
        let send = partial_put(&other, 100 + i as u8, MIB, 1024).await;
        open.push((other, send));
    }
    wait_temp_files(&node, limits.streams_one_way()).await;
    let bytes = data(64 * 1024, 81);
    assert_eq!(
        put(&mut s, 81, &key, &bytes).await,
        Err(ErrorReason::RateLimited)
    );
    // A read still goes through.
    assert!(matches!(read(&s, 80).await, ChunkRead::Data { .. }));
    drop(open);
    node.stop().await;
}
