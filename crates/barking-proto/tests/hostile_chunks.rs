//! The chunk client against a hostile holder, a minimal quinn server: a
//! proof of work asked again and again, a length other than the chunk's, a
//! chunk announced and never sent.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use barking_proto::client::Client;
use barking_proto::frame::{self, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
use barking_proto::msg::{Limits, Request, Response};
use barking_proto::{ChunkRead, ErrorReason, MAX_CHUNK_BYTES, NodeId, tls};
use ed25519_dalek::SigningKey;
use quinn::Endpoint;

/// Seed of a key solving the 20-bit puzzle (same as `info.rs`).
const SEED: [u8; 32] = [
    109, 33, 207, 142, 255, 118, 3, 197, 255, 37, 245, 98, 29, 38, 206, 73, 204, 227, 116, 134,
    207, 149, 45, 186, 178, 63, 22, 1, 91, 51, 3, 154,
];

/// The chunk the server announces at full length and sends whole.
const BIG: [u8; 32] = [1; 32];
/// The chunk the server announces and never sends.
const STALLED: [u8; 32] = [2; 32];

/// A holder that answers every deposit `PowTooWeak` (counting them),
/// announces `BIG` at `MAX_CHUNK_BYTES` and sends it, and announces
/// `STALLED` but sends none of its bytes.
fn spawn_server(key: &SigningKey) -> (SocketAddr, Arc<AtomicUsize>, Endpoint) {
    let ep = Endpoint::server(
        tls::quinn_server_config(key),
        (Ipv4Addr::LOCALHOST, 0).into(),
    )
    .unwrap();
    let addr = ep.local_addr().unwrap();
    let node_id = NodeId::from_public_key(&key.verifying_key());
    let puts = Arc::new(AtomicUsize::new(0));
    let (ep2, puts2) = (ep.clone(), puts.clone());
    tokio::spawn(async move {
        while let Some(incoming) = ep2.accept().await {
            let puts = puts2.clone();
            tokio::spawn(async move {
                let Ok(conn) = incoming.await else { return };
                while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                    let puts = puts.clone();
                    tokio::spawn(async move {
                        let Ok(req) = frame::read::<Request>(&mut recv, MAX_REQUEST_BYTES).await
                        else {
                            return;
                        };
                        let resp = match req {
                            Request::Hello { .. } => Response::Hello {
                                version: barking_proto::PROTOCOL_VERSION,
                                min_version: barking_proto::PROTOCOL_VERSION,
                                node_id,
                                pow_bits: 4,
                                limits: Limits {
                                    max_mailboxes_per_fetch: 8,
                                    max_request_bytes: MAX_REQUEST_BYTES as u32,
                                    max_response_bytes: MAX_RESPONSE_BYTES as u32,
                                    wake: false,
                                    max_chunk_bytes: MAX_CHUNK_BYTES,
                                },
                            },
                            Request::PutChunk { .. } => {
                                puts.fetch_add(1, Ordering::SeqCst);
                                let _ = recv.stop(0u32.into());
                                Response::Error(ErrorReason::PowTooWeak)
                            }
                            Request::GetChunk { chunk } if chunk == BIG => {
                                let head = Response::Chunk {
                                    len: MAX_CHUNK_BYTES,
                                    expires_at: 1,
                                };
                                let _ = frame::write(&mut send, &head, MAX_RESPONSE_BYTES).await;
                                let _ = send.write_all(&vec![0; MAX_CHUNK_BYTES as usize]).await;
                                let _ = send.finish();
                                let _ = send.stopped().await;
                                return;
                            }
                            Request::GetChunk { .. } => {
                                let head = Response::Chunk {
                                    len: 128 * 1024,
                                    expires_at: 1,
                                };
                                let _ = frame::write(&mut send, &head, MAX_RESPONSE_BYTES).await;
                                // Never a byte: the stream stays open.
                                let _ = send.stopped().await;
                                return;
                            }
                            _ => Response::Error(ErrorReason::Unsupported),
                        };
                        let _ = frame::write(&mut send, &resp, MAX_RESPONSE_BYTES).await;
                        let _ = send.finish();
                    });
                }
            });
        }
    });
    (addr, puts, ep)
}

fn id_of(k: &SigningKey) -> NodeId {
    NodeId::from_public_key(&k.verifying_key())
}

/// A holder asking a stronger proof again and again: the client retries
/// once, then gives up with the refusal (the caller moves on), the bytes
/// sent twice at most.
#[tokio::test]
async fn put_retries_its_proof_once() {
    let key = SigningKey::from_bytes(&SEED);
    let (addr, puts, _ep) = spawn_server(&key);
    let mut session = Client::connect(addr, id_of(&key)).await.unwrap();
    let r = session
        .put_chunk([3; 32], [4; 32], 1_000, &[5; 2_000])
        .await
        .unwrap();
    assert_eq!(r, Err(ErrorReason::PowTooWeak));
    assert_eq!(puts.load(Ordering::SeqCst), 2);
}

/// A length other than the one expected is refused before a byte is read;
/// without an expectation, the chunk is read whole.
#[tokio::test]
async fn read_refuses_another_length_unread() {
    let key = SigningKey::from_bytes(&SEED);
    let (addr, _puts, _ep) = spawn_server(&key);
    let session = Client::connect(addr, id_of(&key)).await.unwrap();
    let seen = AtomicUsize::new(0);
    let hook = |b: u64| {
        seen.fetch_max(b as usize, Ordering::SeqCst);
        true
    };
    let r = session
        .get_chunk_with(BIG, Some(2_000), &hook)
        .await
        .unwrap();
    assert_eq!(r, ChunkRead::WrongLength);
    assert_eq!(seen.load(Ordering::SeqCst), 0, "no byte read");
    let ChunkRead::Data { bytes, .. } = session
        .get_chunk_with(BIG, Some(MAX_CHUNK_BYTES), &hook)
        .await
        .unwrap()
    else {
        panic!("the chunk at its length is read");
    };
    assert_eq!(bytes.len(), MAX_CHUNK_BYTES as usize);
}

/// A holder announcing a chunk and sending nothing is left at the pace's
/// limit (10 s of slack and 2 s for the first piece), far before the
/// chunk's deadline.
#[tokio::test]
async fn read_leaves_a_stalled_holder_early() {
    let key = SigningKey::from_bytes(&SEED);
    let (addr, _puts, _ep) = spawn_server(&key);
    let session = Client::connect(addr, id_of(&key)).await.unwrap();
    let started = Instant::now();
    let r = session.get_chunk(STALLED).await;
    assert!(
        matches!(r, Err(barking_proto::client::ClientError::Timeout)),
        "{r:?}"
    );
    let took = started.elapsed();
    assert!(took >= Duration::from_secs(11), "{took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
}
