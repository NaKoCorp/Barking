//! QUIC server of the gate: `Hello`, `Issue` taken only from a connection
//! with a node certificate (spec §8.2: nodes relay, clients never reach the
//! gate), `GateKeys` from anyone (the site's build); everything else is
//! `Unsupported`. No address, node or request content is logged.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_proto::client::MIN_PROTOCOL_VERSION;
use barking_proto::frame::{self, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
use barking_proto::{
    ErrorReason, Limits, MAX_ISSUE_SEALED, NodeId, PROTOCOL_VERSION, Request, Response, tls,
    versions_overlap,
};
use ed25519_dalek::SigningKey;
use quinn::{Endpoint, RecvStream, SendStream};
use tokio::sync::{Semaphore, watch};
use tokio::time::timeout;

use crate::issue::Issuer;

/// Idle connections are closed after this long.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Concurrent bidirectional streams per connection.
pub const MAX_STREAMS: u32 = 4;
/// Open connections at most.
pub const MAX_CONNECTIONS: usize = 1_024;
/// Issuances signed at once at most (each is up to 128 RSA signatures).
pub const MAX_SIGNING: usize = 4;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_TIMEOUT: Duration = Duration::from_secs(20);
const STREAM_REFUSED: u32 = 1;

fn transport_config() -> quinn::TransportConfig {
    let request = u64::try_from(MAX_REQUEST_BYTES).expect("fits u64");
    let response = u64::try_from(MAX_RESPONSE_BYTES).expect("fits u64");
    let mut t = quinn::TransportConfig::default();
    t.max_concurrent_bidi_streams(MAX_STREAMS.into())
        .max_concurrent_uni_streams(0u32.into())
        .datagram_receive_buffer_size(None)
        .stream_receive_window(quinn::VarInt::try_from(2 * request).expect("fits a VarInt"))
        .receive_window(
            quinn::VarInt::try_from(u64::from(MAX_STREAMS) * 2 * request).expect("fits a VarInt"),
        )
        .send_window(4 * response)
        .max_idle_timeout(Some(IDLE_TIMEOUT.try_into().expect("fits")));
    t
}

/// One endpoint per listen address (`host:port`, no name resolution).
pub fn bind(listen: &[String], key: &SigningKey) -> std::io::Result<Vec<Endpoint>> {
    let transport = Arc::new(transport_config());
    listen
        .iter()
        .map(|addr| {
            let addr: SocketAddr = addr.parse().map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid listen address")
            })?;
            let mut cfg = tls::quinn_server_config(key);
            cfg.transport_config(transport.clone());
            cfg.migration(false);
            Endpoint::server(cfg, addr)
        })
        .collect()
}

struct Shared {
    node_id: NodeId,
    issuer: Arc<Issuer>,
    connections: Arc<Semaphore>,
    signing: Semaphore,
}

/// Serves `endpoints` until `stop` turns true.
pub async fn serve(
    endpoints: Vec<Endpoint>,
    node_id: NodeId,
    issuer: Arc<Issuer>,
    mut stop: watch::Receiver<bool>,
) {
    let shared = Arc::new(Shared {
        node_id,
        issuer,
        connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
        signing: Semaphore::new(MAX_SIGNING),
    });
    let loops: Vec<_> = endpoints
        .iter()
        .map(|ep| tokio::spawn(accept_loop(ep.clone(), shared.clone())))
        .collect();
    let _ = stop.wait_for(|s| *s).await;
    for ep in &endpoints {
        ep.close(0u32.into(), b"stop");
    }
    for l in loops {
        let _ = l.await;
    }
}

async fn accept_loop(ep: Endpoint, shared: Arc<Shared>) {
    while let Some(incoming) = ep.accept().await {
        // The source address of an Initial can be spoofed: Retry first.
        if !incoming.remote_address_validated() {
            if incoming.may_retry() {
                let _ = incoming.retry();
            } else {
                incoming.ignore();
            }
            continue;
        }
        let Ok(permit) = shared.connections.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(conn)) = timeout(HANDSHAKE_TIMEOUT, async { incoming.accept()?.await }).await
            else {
                return;
            };
            let node = tls::peer_node_id(&conn).is_some();
            while let Ok((send, recv)) = conn.accept_bi().await {
                tokio::spawn(stream(send, recv, node, shared.clone()));
            }
        });
    }
}

async fn stream(mut send: SendStream, mut recv: RecvStream, node: bool, shared: Arc<Shared>) {
    let req = timeout(
        STREAM_TIMEOUT,
        frame::read::<Request>(&mut recv, MAX_REQUEST_BYTES),
    )
    .await;
    let resp = match req {
        Ok(Ok(req)) => handle(req, node, &shared).await,
        _ => {
            let _ = recv.stop(STREAM_REFUSED.into());
            let _ = send.reset(STREAM_REFUSED.into());
            return;
        }
    };
    let bytes = frame::encode(&resp, MAX_RESPONSE_BYTES).unwrap_or_default();
    let _ = timeout(STREAM_TIMEOUT, async {
        send.write_all(&bytes).await.ok()?;
        send.finish().ok()?;
        send.stopped().await.ok()
    })
    .await;
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

async fn handle(req: Request, node: bool, shared: &Arc<Shared>) -> Response {
    match req {
        Request::Hello {
            version,
            min_version,
        } => {
            if min_version > version
                || !versions_overlap(min_version, version, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION)
            {
                return Response::Error(ErrorReason::VersionTooOld);
            }
            Response::Hello {
                version: PROTOCOL_VERSION,
                min_version: MIN_PROTOCOL_VERSION,
                node_id: shared.node_id,
                pow_bits: 0,
                limits: Limits {
                    max_mailboxes_per_fetch: 1,
                    max_request_bytes: MAX_REQUEST_BYTES as u32,
                    max_response_bytes: MAX_RESPONSE_BYTES as u32,
                    wake: false,
                    max_chunk_bytes: 0,
                },
            }
        }
        Request::Issue { sealed, .. } => {
            if !node {
                return Response::Error(ErrorReason::Unsupported);
            }
            if sealed.len() > MAX_ISSUE_SEALED {
                return Response::Error(ErrorReason::Malformed);
            }
            let Ok(_permit) = shared.signing.acquire().await else {
                return Response::Error(ErrorReason::NodeFull);
            };
            let issuer = shared.issuer.clone();
            match tokio::task::spawn_blocking(move || issuer.answer(&sealed, unix_now())).await {
                Ok(Some(sealed)) => Response::Issued { sealed },
                _ => Response::Error(ErrorReason::Malformed),
            }
        }
        Request::GateKeys => Response::GateKeys(shared.issuer.public_keys()),
        _ => Response::Error(ErrorReason::Unsupported),
    }
}
