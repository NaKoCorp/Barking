//! Attachment chunk requests (protocol 7): `PutChunk`, `GetChunk` and
//! `DeleteChunks`, beside the message requests. The rows live in
//! `NodeStore`, the bytes in `ChunkDir` (`chunk_store`).
//!
//! Documented choices:
//! - **Capability**: a node with `attachments_max_bytes == 0`, or without a
//!   data directory (database in memory), answers `Unsupported` to the three
//!   requests and announces `max_chunk_bytes = 0` and a record without the
//!   attachments flag.
//! - **Streams**: `PutChunk` and `GetChunk` carry their bytes on the
//!   request's stream, past the frame limits: they are served here, before
//!   the response reservation of the other requests (the node holds 64 KiB
//!   of a chunk at a time, never a whole chunk). Each holds a chunk stream
//!   of the caller's address group (`ChunkLimits::streams_per_group`), one
//!   of the node (`ChunkLimits::streams`) and one of its way (deposits or
//!   reads, `ChunkLimits::streams_one_way` each: slow deposits never take
//!   every stream of the reads, nor the reverse), `RateLimited` beyond.
//!   Their bytes, both ways, go through the group's chunk bucket
//!   (`ChunkLimits::bytes_per_sec_per_group`): the transfer waits for it,
//!   apart from the message bucket, which counts the frames only. The peer
//!   keeps the pace of `ChunkPace` (the client's deadline rule, held at
//!   every 64 KiB piece, `DEADLINE_GRACE` more): one that sends or reads
//!   nothing, or drips, loses its stream within seconds, not at the end of
//!   the chunk's deadline.
//! - **Deposit**: shape and proof of work at the base difficulty first
//!   (both bound to this node), then, from a read connection, the proof at
//!   the base difficulty plus `fill_surcharge` of the chunk bytes held, the
//!   chunk held, live, under another key (`Malformed`; an expired row not
//!   purged yet holds nothing), the quota and the share of it each of the
//!   caller's address groups may hold (`limits::held_groups`: `NodeFull`),
//!   then the group's bytes of the day (`ChunkLimits::bytes_per_ip_per_day`,
//!   `RateLimited`), taken before the body and given back unless the chunk
//!   ends stored (cut, too slow, wrong hash, refused at commit): a peer
//!   announcing chunks it never sends spends no one's budget. A refusal
//!   there is answered without reading the body, and the stream is
//!   stopped. The body goes to a temporary file within `chunk_deadline(len)`
//!   plus `DEADLINE_GRACE` (the client's rule, never shorter: too slow or
//!   cut, stream reset, nothing kept), is hashed on the way (`Malformed` if
//!   it is not `data_hash`) and synced to disk before the row commits, the
//!   quota and group caps checked again in its transaction. The row's
//!   expiry is at most `CHUNK_LIFETIME_SECS` from now, and `ChunkStored`
//!   says which.
//! - **File order**: the rename of a deposit into place, and the removals
//!   after a deletion or a purge, run on the writer thread once their batch
//!   is committed, in commit order (`Writer::run_then`): a deletion racing
//!   a re-upload of the same chunk never leaves a row without its file nor
//!   a file without its row. A crash in between leaves a temporary or an
//!   orphan file, which `ChunkDir::open` sweeps before the node listens.
//! - **Read**: no signature, the id is enough; missing, expired or without
//!   its file: `NotFound`. The bytes follow the `Chunk` frame, within the
//!   same deadline and pace as a deposit's body.
//! - **Deletion**: proof of work at the base difficulty, then the
//!   signature, which names this node, and the time (`chunk::check_delete`:
//!   an hour back, two minutes ahead); `Ok` whether or not anything was
//!   held. It erases the chunks of the key stored at or before its time: a
//!   replayed deletion spares a later re-upload.
//! - Nothing here logs a chunk id, a key or an address.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use barking_proto::chunk::{
    CHUNK_DEADLINE_BASE, CHUNK_LIFETIME_SECS, ChunkPace, check_delete, check_delete_pow,
    check_put_pow, check_put_shape, chunk_deadline,
};
use barking_proto::{ErrorReason, MAX_CHUNK_BYTES, NodeId, PutChunk, Request, Response, pow};
use quinn::{RecvStream, SendStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use crate::chunk_store::ChunkDir;
use crate::limits::{ChunkLimits, ChunkStream, ConnectionSlot, GroupTokens, held_groups};
use crate::rules::fill_surcharge;
use crate::server::{STREAM_REFUSED, Shared, Stored, encode, respond, unix_now};

/// Bytes of a chunk read, written or sent at a time.
const PIECE: usize = 64 * 1024;
/// Added to `chunk_deadline` on the node's side: the client, which uses
/// it as is, gives up first.
const DEADLINE_GRACE: Duration = Duration::from_secs(5);
/// Chunks purged, or deleted, per database operation.
pub(crate) const PURGE_BATCH: usize = 256;

/// BLAKE3 context of the key the address groups of the chunks held are
/// hashed under (`limits::held_groups`), derived from the node's secret key.
const GROUP_KEY_CONTEXT: &str = "barking/v1/chunk-groups";

/// The node's chunk state, shared by its connections.
pub(crate) struct Chunks {
    /// The chunk files; `None` for a database in memory.
    dir: Option<ChunkDir>,
    limits: ChunkLimits,
    /// This node: the deposits' proofs and the deletions name it.
    node: NodeId,
    /// Key of the address groups' hashes (`GROUP_KEY_CONTEXT`).
    group_key: [u8; 32],
    /// Chunk streams open, all peers combined (`ChunkLimits::streams`).
    streams: Arc<Semaphore>,
    /// Deposit streams open (`ChunkLimits::streams_one_way`).
    put_streams: Arc<Semaphore>,
    /// Read streams open (`ChunkLimits::streams_one_way`).
    get_streams: Arc<Semaphore>,
    /// Chunk bytes deposited per address group and day.
    daily: Arc<GroupTokens>,
    /// Tests only: `ServerConfig::test_chunk_rate`.
    test_rate: Option<u64>,
}

impl Chunks {
    /// The chunk state of the node of secret key `secret` (its id `node`).
    pub(crate) fn new(
        dir: Option<ChunkDir>,
        limits: ChunkLimits,
        node: NodeId,
        secret: &[u8; 32],
        test_rate: Option<u64>,
    ) -> Chunks {
        Chunks {
            dir,
            limits,
            node,
            group_key: blake3::derive_key(GROUP_KEY_CONTEXT, secret),
            streams: Arc::new(Semaphore::new(limits.streams)),
            put_streams: Arc::new(Semaphore::new(limits.streams_one_way())),
            get_streams: Arc::new(Semaphore::new(limits.streams_one_way())),
            daily: Arc::new(GroupTokens::bytes_per_day(limits.bytes_per_ip_per_day)),
            test_rate,
        }
    }

    /// The node stores chunks: a quota above 0 and a data directory.
    pub(crate) fn enabled(&self) -> bool {
        self.dir.is_some() && self.limits.max_bytes > 0
    }

    /// `Limits::max_chunk_bytes` announced by `Hello`.
    pub(crate) fn max_chunk_bytes(&self) -> u32 {
        if self.enabled() { MAX_CHUNK_BYTES } else { 0 }
    }

    /// The chunk directory, when chunks are stored.
    fn dir(&self) -> Option<&ChunkDir> {
        self.dir.as_ref().filter(|_| self.limits.max_bytes > 0)
    }

    /// A chunk stream of the node, of its way (`put`: a deposit) and of the
    /// caller's group, or `None` (`RateLimited`).
    fn stream(&self, slot: &ConnectionSlot, put: bool) -> Option<Streams> {
        let way = if put {
            &self.put_streams
        } else {
            &self.get_streams
        };
        let way = Arc::clone(way).try_acquire_owned().ok()?;
        let node = Arc::clone(&self.streams).try_acquire_owned().ok()?;
        let group = slot.try_chunk_stream(self.limits.streams_per_group)?;
        Some(Streams(node, way, group))
    }

    /// Waits until the group's chunk bucket allows the next bytes, after
    /// `n` moved (and, in tests, at `test_rate` bytes per second).
    async fn pace(&self, slot: &ConnectionSlot, n: usize) {
        let mut wait = slot.chunk_pace(n, self.limits.bytes_per_sec_per_group, Instant::now());
        if let Some(rate) = self.test_rate {
            wait = wait.max(Duration::from_secs_f64(n as f64 / rate.max(1) as f64));
        }
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

/// The chunk streams one transfer holds (`Chunks::stream`), returned when
/// dropped.
struct Streams(
    #[allow(dead_code)] OwnedSemaphorePermit,
    #[allow(dead_code)] OwnedSemaphorePermit,
    #[allow(dead_code)] ChunkStream,
);

/// How a chunk stream ends.
enum End {
    /// This answer, then the stream is closed.
    Answer(Response),
    /// The stream is reset without an answer (cut, too slow, internal
    /// error, or the bytes already sent).
    Reset,
    /// Everything sent and acknowledged.
    Done,
}

/// Serves `PutChunk` or `GetChunk` on its own stream, from the caller's
/// address group `slot` and address `ip`.
pub(crate) async fn serve(
    req: Request,
    mut send: SendStream,
    mut recv: RecvStream,
    shared: &Arc<Shared>,
    slot: &ConnectionSlot,
    ip: IpAddr,
) {
    let chunks = &shared.chunks;
    let end = if !chunks.enabled() {
        End::Answer(Response::Error(ErrorReason::Unsupported))
    } else {
        let put = matches!(req, Request::PutChunk { .. });
        match chunks.stream(slot, put) {
            None => End::Answer(Response::Error(ErrorReason::RateLimited)),
            Some(_streams) => match req {
                Request::PutChunk {
                    chunk,
                    len,
                    data_hash,
                    delete_key,
                    expires_at,
                    pow,
                } => {
                    let put = PutChunk {
                        chunk,
                        len,
                        data_hash,
                        delete_key,
                        expires_at,
                        pow,
                    };
                    put_chunk(put, &mut recv, shared, slot, ip).await
                }
                Request::GetChunk { chunk } => get_chunk(chunk, &mut send, shared, slot).await,
                _ => End::Answer(Response::Error(ErrorReason::Malformed)),
            },
        }
    };
    match end {
        End::Answer(resp) => {
            if let Response::Error(r) = &resp {
                shared.stats().refuse(*r);
                // A refused deposit's body is not read.
                let _ = recv.stop(STREAM_REFUSED.into());
            }
            let bytes = encode(&resp);
            respond(&mut send, &bytes, shared.write_deadline(bytes.len())).await;
            slot.charge_bytes(bytes.len(), Instant::now());
        }
        End::Reset => {
            let _ = recv.stop(STREAM_REFUSED.into());
            let _ = send.reset(STREAM_REFUSED.into());
        }
        End::Done => {}
    }
}

/// A deposit's bytes of the day (`Chunks::daily`), taken before its body
/// and given back when dropped unless `kept`: only a chunk stored spends
/// its group's budget, whatever ends the deposit otherwise (refusal, cut,
/// too slow, wrong hash, task aborted). Concurrent deposits each hold
/// their bytes while they run, so together they never go past the budget.
/// Once the body is in, the guard goes with the row's action on the writer
/// thread: kept there if the row commits, whether or not the request
/// still waits for it.
struct DailyBytes {
    daily: Arc<GroupTokens>,
    ip: IpAddr,
    n: u64,
    kept: bool,
}

impl DailyBytes {
    /// Takes `n` bytes of the group of `ip`; `None` if it has fewer left.
    fn take(daily: &Arc<GroupTokens>, ip: IpAddr, n: u64) -> Option<DailyBytes> {
        // Built only once taken (`then`, not `then_some`): a guard dropped
        // after a refusal would give back bytes never taken.
        daily.try_take_n(ip, n, Instant::now()).then(|| DailyBytes {
            daily: Arc::clone(daily),
            ip,
            n,
            kept: false,
        })
    }
}

impl Drop for DailyBytes {
    fn drop(&mut self) {
        if !self.kept {
            self.daily.give_back_n(self.ip, self.n, Instant::now());
        }
    }
}

async fn put_chunk(
    put: PutChunk,
    recv: &mut RecvStream,
    shared: &Arc<Shared>,
    slot: &ConnectionSlot,
    ip: IpAddr,
) -> End {
    let chunks = &shared.chunks;
    let Some(dir) = chunks.dir() else {
        return End::Answer(Response::Error(ErrorReason::Unsupported));
    };
    let max = chunks.limits.max_bytes;
    let refuse = |r| End::Answer(Response::Error(r));
    // Cheap checks first, without the database.
    if let Err(r) = check_put_shape(&put, unix_now()) {
        return refuse(r);
    }
    let base = shared.policy.pow_bits;
    if !check_put_pow(&put, &chunks.node, put.pow, base) {
        return refuse(ErrorReason::PowTooWeak);
    }
    // The address groups the chunk counts for: hashed, never the address.
    let groups = held_groups(ip, &chunks.group_key, &chunks.limits);
    let (id, key, len) = (put.chunk, put.delete_key, put.len);
    let checked = groups.clone();
    let held = match shared
        .with_reader(Some(slot), move |s| {
            let room = s.chunk_put_check(&id, &key, len, unix_now(), max, &checked)?;
            Ok((s.chunk_bytes()?, room))
        })
        .await
    {
        Stored::Done(h) => h,
        Stored::Busy => return refuse(ErrorReason::RateLimited),
        Stored::Failed => return End::Reset,
    };
    let (bytes, room) = held;
    let bits = u32::from(base)
        .saturating_add(fill_surcharge(bytes, max))
        .min(u32::from(pow::MAX_POW_BITS)) as u8;
    if !check_put_pow(&put, &chunks.node, put.pow, bits) {
        return refuse(ErrorReason::PowTooWeak);
    }
    if let Err(r) = room {
        return refuse(r);
    }
    let Some(daily) = DailyBytes::take(&chunks.daily, ip, u64::from(put.len)) else {
        return refuse(ErrorReason::RateLimited);
    };

    // The body, into a temporary file, removed whatever ends the deposit
    // (refusal, cut, task aborted, commit failed) unless moved into place.
    let temp_dir = dir.clone();
    let made = tokio::task::spawn_blocking(move || {
        temp_dir.temp().map(|(path, file)| (TempFile(path), file))
    });
    let (temp, file) = match made.await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => {
            tracing::error!("chunk temporary file not created: {e}");
            return End::Reset;
        }
        Err(_) => return End::Reset,
    };
    let limit = node_deadline(put.len);
    let received = timeout(
        limit,
        receive(recv, tokio::fs::File::from_std(file), put.len, chunks, slot),
    )
    .await;
    let hash = match received {
        Ok(Ok(hash)) => hash,
        Ok(Err(Received::Cut)) | Err(_) => return End::Reset,
        Ok(Err(Received::File(e))) => {
            tracing::error!("chunk temporary file not written: {e}");
            return End::Reset;
        }
    };
    if hash != put.data_hash {
        return refuse(ErrorReason::Malformed);
    }

    // The row, then the file into place on the writer thread. The
    // temporary file goes with the action: whether the job commits, fails
    // or is never run, it is gone once the action is dropped.
    let target = dir.path_of(&put.chunk);
    let PutChunk {
        chunk,
        delete_key,
        len,
        expires_at,
        ..
    } = put;
    let stored = shared
        .with_store_then(
            false,
            Some(slot),
            move |s, _| {
                let now = unix_now();
                let expires_at = expires_at.min(now.saturating_add(CHUNK_LIFETIME_SECS));
                Ok(
                    s.chunk_put(&chunk, &delete_key, len, expires_at, now, max, &groups)?
                        .map(|()| expires_at),
                )
            },
            move |r| {
                if r.is_ok()
                    && let Err(e) = std::fs::rename(&temp.0, &target)
                {
                    // The row stays and reads as not found until it expires.
                    tracing::error!("chunk file not moved into place: {e}");
                }
                drop(temp);
                let mut daily = daily;
                daily.kept = r.is_ok();
            },
        )
        .await;
    match stored {
        Stored::Done(Ok(expires_at)) => {
            shared.stats().chunk_stored();
            End::Answer(Response::ChunkStored { expires_at })
        }
        Stored::Done(Err(r)) => refuse(r),
        Stored::Busy => refuse(ErrorReason::RateLimited),
        Stored::Failed => End::Reset,
    }
}

/// Why a body was not received whole.
enum Received {
    /// The stream ended early or failed, or the sender fell behind the
    /// pace (`ChunkPace`).
    Cut,
    /// The temporary file could not be written.
    File(std::io::Error),
}

/// The pace a peer keeps on a chunk stream of this node: the client's,
/// `DEADLINE_GRACE` more.
fn node_pace() -> ChunkPace {
    ChunkPace::new(CHUNK_DEADLINE_BASE.saturating_add(DEADLINE_GRACE))
}

/// Reads exactly `len` bytes from `recv` into `file`, `PIECE` at a time,
/// at the sender's pace (`node_pace`) and paced by the group's chunk
/// bucket; syncs the file and returns the bytes' BLAKE3 hash.
async fn receive(
    recv: &mut RecvStream,
    mut file: tokio::fs::File,
    len: u32,
    chunks: &Chunks,
    slot: &ConnectionSlot,
) -> Result<[u8; 32], Received> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; PIECE];
    let mut pace = node_pace();
    let mut left = len as usize;
    while left > 0 {
        let n = left.min(PIECE);
        pace.step(n, recv.read_exact(&mut buf[..n]))
            .await
            .ok_or(Received::Cut)?
            .map_err(|_| Received::Cut)?;
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).await.map_err(Received::File)?;
        left -= n;
        chunks.pace(slot, n).await;
    }
    file.flush().await.map_err(Received::File)?;
    file.sync_all().await.map_err(Received::File)?;
    Ok(*hasher.finalize().as_bytes())
}

async fn get_chunk(
    id: [u8; 32],
    send: &mut SendStream,
    shared: &Arc<Shared>,
    slot: &ConnectionSlot,
) -> End {
    let chunks = &shared.chunks;
    let Some(dir) = chunks.dir() else {
        return End::Answer(Response::Error(ErrorReason::Unsupported));
    };
    let not_found = End::Answer(Response::Error(ErrorReason::NotFound));
    let (len, expires_at) = match shared
        .with_reader(Some(slot), move |s| s.chunk_get(&id, unix_now()))
        .await
    {
        Stored::Done(Some(row)) => row,
        Stored::Done(None) => return not_found,
        Stored::Busy => return End::Answer(Response::Error(ErrorReason::RateLimited)),
        Stored::Failed => return End::Reset,
    };
    // A file removed since is not found; one already open is read whole.
    let Ok(mut file) = tokio::fs::File::open(dir.path_of(&id)).await else {
        return not_found;
    };
    match file.metadata().await {
        Ok(m) if m.len() == u64::from(len) => {}
        _ => return not_found,
    }
    let header = encode(&Response::Chunk { len, expires_at });
    let limit = node_deadline(len);
    let sent = timeout(limit, async {
        // The reader keeps the pace too: one that stops reading (the
        // stream's window full) loses its stream within seconds.
        let mut pace = node_pace();
        pace.step(0, send.write_all(&header)).await?.ok()?;
        let mut buf = vec![0u8; PIECE];
        let mut left = len as usize;
        while left > 0 {
            let n = left.min(PIECE);
            file.read_exact(&mut buf[..n]).await.ok()?;
            pace.step(n, send.write_all(&buf[..n])).await?.ok()?;
            left -= n;
            chunks.pace(slot, n).await;
        }
        send.finish().ok()?;
        pace.step(0, send.stopped()).await?.ok()
    })
    .await;
    slot.charge_bytes(header.len(), Instant::now());
    match sent {
        Ok(Some(None)) => End::Done,
        _ => End::Reset,
    }
}

/// `DeleteChunks`: erases the chunks of `delete_key` stored at or before
/// `at`, `PURGE_BATCH` at a time, the files of each batch after its commit.
/// `Ok` whether or not any was held.
pub(crate) async fn delete(
    shared: &Arc<Shared>,
    slot: &ConnectionSlot,
    delete_key: [u8; 32],
    at: u64,
    sig: [u8; 64],
    pow: u64,
) -> Stored<Response> {
    let Some(dir) = shared.chunks.dir().cloned() else {
        return Stored::Done(Response::Error(ErrorReason::Unsupported));
    };
    if !check_delete_pow(
        &shared.chunks.node,
        &delete_key,
        at,
        pow,
        shared.policy.pow_bits,
    ) {
        return Stored::Done(Response::Error(ErrorReason::PowTooWeak));
    }
    if let Err(r) = check_delete(&shared.chunks.node, &delete_key, at, &sig, unix_now()) {
        return Stored::Done(Response::Error(r));
    }
    // `PURGE_BATCH` rows per database operation, the files of each batch
    // after its commit: one key's many chunks never hold the writer long.
    loop {
        let files = dir.clone();
        match shared
            .with_store_then(
                false,
                Some(slot),
                move |s, _| s.chunks_delete(&delete_key, at, PURGE_BATCH),
                move |ids| remove_files(&files, ids),
            )
            .await
        {
            Stored::Done(ids) if ids.len() < PURGE_BATCH => return Stored::Done(Response::Ok),
            Stored::Done(_) => {}
            Stored::Busy => return Stored::Busy,
            Stored::Failed => return Stored::Failed,
        }
    }
}

/// Purges the expired chunks and their files, `PURGE_BATCH` at a time
/// (requests run between two batches). Nothing to do without a chunk
/// directory.
pub(crate) async fn purge(shared: &Arc<Shared>) {
    let Some(dir) = shared.chunks.dir.clone() else {
        return;
    };
    loop {
        let now = unix_now();
        let files = dir.clone();
        match shared
            .with_store_then(
                true,
                None,
                move |s, _| s.chunks_purge_expired(now, PURGE_BATCH),
                move |ids| remove_files(&files, ids),
            )
            .await
        {
            Stored::Done(ids) => {
                shared.stats().purged(ids.len());
                if ids.len() < PURGE_BATCH {
                    return;
                }
            }
            Stored::Busy | Stored::Failed => return,
        }
    }
}

/// Removes the files of the chunks `ids` (on the writer thread, after the
/// commit that deleted their rows). A file already gone is fine.
fn remove_files(dir: &ChunkDir, ids: &[[u8; 32]]) {
    for id in ids {
        match std::fs::remove_file(dir.path_of(id)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::error!("chunk file not removed: {e}"),
        }
    }
}

/// How long the node gives a chunk transfer of `len` bytes, either way:
/// never less than the client (`chunk_deadline`).
fn node_deadline(len: u32) -> Duration {
    chunk_deadline(len).saturating_add(DEADLINE_GRACE)
}

/// A deposit's temporary file, removed when dropped (after its rename into
/// place, there is nothing left to remove).
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Where the chunk files of a database at `db` live: beside it.
pub(crate) fn data_dir_of(db: &Path) -> PathBuf {
    db.parent().map(Path::to_path_buf).unwrap_or_default()
}
