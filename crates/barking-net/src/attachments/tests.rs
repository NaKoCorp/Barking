use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use barking_core::attachment::crypto::padded_size;
use barking_core::core::HolderProgress;
use barking_proto::NodeRecord;

use super::*;
use crate::test_support::{addr, id_of, key};

const NOW: u64 = 1_800_000_000;
const EXPIRES: u64 = NOW + 604_800;
/// Two chunks: 4 MiB, then 1 MiB (padded to 5 MiB).
const TWO_CHUNKS: u64 = (4 << 20) + 1_000;
/// Three chunks: 4 MiB, 4 MiB, 1 MiB.
const THREE_CHUNKS: u64 = 9 << 20;

/// The attachment's key in these tests.
fn file_key() -> FileKey {
    FileKey::from_bytes(&[9; 32])
}

/// Another attachment's key.
fn other_key() -> FileKey {
    FileKey::from_bytes(&[10; 32])
}

/// Record of node `n` at `10.0.n.1:4000`, storing chunks or not.
fn record_of(n: usize, attachments: bool) -> NodeRecord {
    NodeRecord::sign_with(
        &key(n),
        Some(addr(0, u8::try_from(n).unwrap(), 1)),
        None,
        attachments,
        NOW,
    )
}

fn holder_of(n: usize) -> HolderNode {
    HolderNode {
        id: id_of(n).0,
        addr: SocketAddr::V4(addr(0, u8::try_from(n).unwrap(), 1)),
    }
}

/// The plaintext of a file of `size` bytes.
fn content(size: u64) -> Vec<u8> {
    (0..size).map(|i| (i * 7 % 251) as u8).collect()
}

/// Writes the prepared file of `size` bytes in `dir`, with its chunk
/// hashes, as the core imports it (`read_plain` checks each chunk).
fn prepared(dir: &Path, size: u64) -> PathBuf {
    let path = dir.join("file");
    std::fs::write(&path, content(size)).unwrap();
    let hashes = AttachmentFiles::hashes(&path).unwrap();
    AttachmentFiles::record_chunk_hashes(&path, &hashes.chunks).unwrap();
    path
}

/// The sealed chunks of a file of `size` bytes under `key`.
fn sealed_chunks(key: &FileKey, size: u64) -> Vec<Vec<u8>> {
    let dir = tempfile::tempdir().unwrap();
    let path = prepared(dir.path(), size);
    let padded = padded_size(size);
    (0..chunk_count(padded))
        .map(|i| {
            let plain = AttachmentFiles::read_plain(&path, size, padded, i).unwrap();
            seal_chunk(key, i, padded, &plain).unwrap()
        })
        .collect()
}

/// Chunk bytes by node and chunk id.
type Held = HashMap<(NodeId, [u8; 32]), Vec<u8>>;

/// Pieces the fake node reports per chunk, as the proto client reports
/// its 64 KiB pieces.
const PIECES: u64 = 4;

/// Reports `len` bytes in `PIECES` pieces to `progress`: `Cancelled` as
/// soon as it answers `false`.
fn pieces(len: usize, progress: ChunkProgress<'_>) -> Result<(), DialError> {
    let len = len as u64;
    for k in 1..=PIECES {
        if !progress(len * k / PIECES) {
            return Err(DialError::Cancelled);
        }
    }
    Ok(())
}

/// Nodes in memory: what each holds, which are down or full, and what
/// was asked of them.
#[derive(Default)]
struct ChunkNet {
    down: HashSet<NodeId>,
    full: HashSet<NodeId>,
    /// Nodes that refuse every chunk request in passing (`RateLimited`).
    limited: HashSet<NodeId>,
    /// Nodes holding every chunk id under another deletion key: a deposit
    /// is `Malformed`.
    squatted: HashSet<NodeId>,
    /// Nodes whose every chunk transfer ends stopped by its hook
    /// (`Cancelled`), whatever the sink says.
    stopping: HashSet<NodeId>,
    /// Every dial waits this long before it connects.
    stall_dial: Option<Duration>,
    /// Every chunk answer waits this long after the bytes moved.
    stall_answer: Option<Duration>,
    held: Mutex<Held>,
    connects: Mutex<Vec<NodeId>>,
    puts: Mutex<Vec<(NodeId, u16)>>,
    deletes: Mutex<Vec<NodeId>>,
    /// The signature each deletion came with, by node.
    delete_sigs: Mutex<HashMap<NodeId, [u8; 64]>>,
}

impl ChunkNet {
    /// `node` serves `bytes` as chunk `index` of the test attachment.
    fn serve(&self, node: NodeId, index: u16, bytes: Vec<u8>) {
        self.held
            .lock()
            .unwrap()
            .insert((node, chunk_id(&file_key(), index)), bytes);
    }

    fn puts(&self) -> Vec<(NodeId, u16)> {
        self.puts.lock().unwrap().clone()
    }
}

impl Dialer for ChunkNet {
    async fn ping(&self, _id: NodeId, _addrs: &[SocketAddr]) -> Result<NodeRecord, DialError> {
        Err(DialError::Unreachable)
    }

    async fn find_node(
        &self,
        _id: NodeId,
        _addrs: &[SocketAddr],
        _target: [u8; 32],
    ) -> Result<Vec<NodeRecord>, DialError> {
        Err(DialError::Unreachable)
    }
}

impl Connector for ChunkNet {
    type Conn = NodeId;

    async fn connect(&self, id: NodeId, _addrs: &[SocketAddr]) -> Result<NodeId, DialError> {
        self.connects.lock().unwrap().push(id);
        if let Some(stall) = self.stall_dial {
            tokio::time::sleep(stall).await;
        }
        if self.down.contains(&id) {
            Err(DialError::Unreachable)
        } else {
            Ok(id)
        }
    }

    async fn close(&self, _conn: NodeId) {}

    fn remote_addr(&self, _conn: &NodeId) -> Option<SocketAddr> {
        None
    }
}

impl Chunker for ChunkNet {
    async fn put_chunk(
        &self,
        conn: &mut NodeId,
        chunk: [u8; 32],
        _delete_key: [u8; 32],
        expires_at: u64,
        data: &[u8],
        progress: ChunkProgress<'_>,
    ) -> Result<Result<u64, ErrorReason>, DialError> {
        if self.full.contains(conn) {
            return Ok(Err(ErrorReason::NodeFull));
        }
        if self.limited.contains(conn) {
            return Ok(Err(ErrorReason::RateLimited));
        }
        if self.squatted.contains(conn) {
            return Ok(Err(ErrorReason::Malformed));
        }
        if self.stopping.contains(conn) {
            return Err(DialError::Cancelled);
        }
        pieces(data.len(), progress)?;
        if let Some(stall) = self.stall_answer {
            tokio::time::sleep(stall).await;
        }
        let index = (0..50)
            .find(|i| chunk_id(&file_key(), *i) == chunk)
            .expect("a chunk of the test attachment");
        self.puts.lock().unwrap().push((*conn, index));
        self.held
            .lock()
            .unwrap()
            .insert((*conn, chunk), data.to_vec());
        Ok(Ok(expires_at))
    }

    async fn get_chunk(
        &self,
        conn: &mut NodeId,
        chunk: [u8; 32],
        len: u32,
        progress: ChunkProgress<'_>,
    ) -> Result<ChunkRead, DialError> {
        if self.limited.contains(conn) {
            return Err(DialError::Refused(ErrorReason::RateLimited));
        }
        if self.stopping.contains(conn) {
            return Err(DialError::Cancelled);
        }
        let held = self.held.lock().unwrap().get(&(*conn, chunk)).cloned();
        Ok(match held {
            // As the proto client: another length is refused unread.
            Some(bytes) if bytes.len() != len as usize => ChunkRead::WrongLength,
            Some(bytes) => {
                pieces(bytes.len(), progress)?;
                if let Some(stall) = self.stall_answer {
                    tokio::time::sleep(stall).await;
                }
                ChunkRead::Data {
                    bytes,
                    expires_at: EXPIRES,
                }
            }
            None => ChunkRead::NotFound,
        })
    }

    async fn delete_chunks(
        &self,
        conn: &mut NodeId,
        _delete_key: [u8; 32],
        _at: u64,
        sig: [u8; 64],
    ) -> Result<Result<(), ErrorReason>, DialError> {
        self.deletes.lock().unwrap().push(*conn);
        self.delete_sigs.lock().unwrap().insert(*conn, sig);
        self.held
            .lock()
            .unwrap()
            .retain(|(node, _), _| node != conn);
        Ok(Ok(()))
    }
}

/// What the runner reported.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Stored(NodeId, u16),
    HolderFailed(NodeId),
    Downloaded(u16),
    DownloadFailed(bool),
    Erased(Vec<NodeId>),
}

type Hook = Box<dyn Fn(u16) + Send + Sync>;

/// A sink keeping the events and the partial progress apart; it cancels
/// the job once `cancel_at` chunks are stored, or at the `cancel_at_piece`th
/// piece reported, if asked, and runs `on_downloaded` at each chunk
/// downloaded.
#[derive(Default)]
struct Sink {
    events: Mutex<Vec<Event>>,
    /// Each `partial`: chunk, node, bytes.
    partials: Mutex<Vec<(u16, NodeId, u64)>>,
    cancel_at: Option<usize>,
    cancel_at_piece: Option<usize>,
    cancelled: AtomicBool,
    on_downloaded: Option<Hook>,
}

impl Sink {
    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    fn partials(&self) -> Vec<(u16, NodeId, u64)> {
        self.partials.lock().unwrap().clone()
    }

    fn push(&self, e: Event) {
        self.events.lock().unwrap().push(e);
    }
}

impl TransferSink for Sink {
    fn chunk_stored(&self, attachment: i64, node: HolderNode, index: u16, expires_at: u64) {
        assert_eq!((attachment, expires_at), (1, EXPIRES));
        self.push(Event::Stored(NodeId(node.id), index));
        let stored = self
            .events()
            .iter()
            .filter(|e| matches!(e, Event::Stored(..)))
            .count();
        if self.cancel_at.is_some_and(|at| stored >= at) {
            self.cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn holder_failed(&self, _attachment: i64, node: [u8; 32]) {
        self.push(Event::HolderFailed(NodeId(node)));
    }

    fn chunk_downloaded(&self, _attachment: i64, index: u16) {
        self.push(Event::Downloaded(index));
        if let Some(hook) = &self.on_downloaded {
            hook(index);
        }
    }

    fn download_failed(&self, _attachment: i64, expired: bool) {
        self.push(Event::DownloadFailed(expired));
    }

    fn erased(&self, _attachment: i64, nodes: Vec<[u8; 32]>) {
        self.push(Event::Erased(nodes.into_iter().map(NodeId).collect()));
    }

    fn partial(&self, attachment: i64, index: u16, node: [u8; 32], bytes: u64) {
        assert_eq!(attachment, 1);
        let mut partials = self.partials.lock().unwrap();
        partials.push((index, NodeId(node), bytes));
        if self.cancel_at_piece.is_some_and(|at| partials.len() >= at) {
            self.cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn cancelled(&self, _attachment: i64) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

fn opts(allow_private: bool) -> TransferOptions {
    TransferOptions {
        deadline: Duration::from_secs(60),
        allow_private,
        now: Some(NOW),
    }
}

/// A view of the nodes `capable` (storing chunks) and `plain` (not).
fn view_of(capable: &[usize], plain: &[usize]) -> View {
    let mut view = View::new(true);
    for &n in capable {
        assert!(view.insert(record_of(n, true), NOW));
    }
    for &n in plain {
        assert!(view.insert(record_of(n, false), NOW));
    }
    view
}

/// The upload of the prepared file at `file` (`size` bytes) of the test
/// attachment, with `holders` known.
fn upload_job(file: PathBuf, size: u64, holders: Vec<HolderProgress>) -> UploadJob {
    UploadJob {
        attachment: 1,
        key: file_key(),
        file,
        size,
        padded: padded_size(size),
        placement: [0x5A; 16],
        delete_public: [3; 32],
        expires_at: EXPIRES,
        holders,
        again: false,
    }
}

/// The download of the test attachment (`size` bytes) from `holders`
/// into a new empty file under `dir`.
fn download_job(dir: &Path, size: u64, holders: Vec<HolderNode>) -> DownloadJob {
    let file = dir.join("download");
    std::fs::write(&file, b"").unwrap();
    DownloadJob {
        attachment: 1,
        key: file_key(),
        file,
        size,
        padded: padded_size(size),
        holders,
        done: Vec::new(),
        expires_at: EXPIRES,
    }
}

/// `bytes` with one bit flipped.
fn flipped(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes[100] ^= 1;
    bytes
}

/// Review Focus 2: holder A serves altered bytes and holder C another
/// attachment's chunk under the asked id; both are rejected, the chunks
/// come from B, and the file never holds their bytes (checked at each
/// chunk recorded, the first one included).
#[tokio::test]
async fn bad_bytes_fall_back_to_next_holder() {
    let dir = tempfile::tempdir().unwrap();
    let (a, c, b) = (id_of(1), id_of(2), id_of(3));
    let good = sealed_chunks(&file_key(), TWO_CHUNKS);
    let foreign = sealed_chunks(&other_key(), TWO_CHUNKS);
    let net = ChunkNet::default();
    for i in 0..2u16 {
        net.serve(a, i, flipped(good[usize::from(i)].clone()));
        net.serve(c, i, foreign[usize::from(i)].clone());
        net.serve(b, i, good[usize::from(i)].clone());
    }
    let job = download_job(
        dir.path(),
        TWO_CHUNKS,
        vec![holder_of(1), holder_of(2), holder_of(3)],
    );
    let path = job.file.clone();
    let expected = content(TWO_CHUNKS);
    let checked = std::sync::Arc::new(AtomicU64::new(0));
    let seen = std::sync::Arc::clone(&checked);
    let recorded = Mutex::new(HashSet::new());
    let sink = Sink {
        on_downloaded: Some(Box::new(move |index| {
            // The chunks recorded hold the original bytes; the others
            // nothing yet (absent, or the zeros of a sparse file).
            let mut recorded = recorded.lock().unwrap();
            recorded.insert(index);
            let file = std::fs::read(&path).unwrap();
            for chunk in 0..2u16 {
                let start = usize::from(chunk) * (4 << 20);
                let end = (start + (4 << 20)).min(expected.len());
                if recorded.contains(&chunk) {
                    assert_eq!(&file[start..end], &expected[start..end], "chunk {chunk}");
                } else {
                    let there = &file[start.min(file.len())..end.min(file.len())];
                    assert!(
                        there.iter().all(|b| *b == 0),
                        "chunk {chunk} not recorded yet"
                    );
                }
            }
            seen.fetch_add(1, Ordering::Relaxed);
        })),
        ..Sink::default()
    };
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(
        report,
        TransferReport {
            downloaded: 1,
            ..TransferReport::default()
        }
    );
    assert_eq!(checked.load(Ordering::Relaxed), 2);
    let mut events = sink.events();
    events.sort_by_key(|e| format!("{e:?}"));
    assert_eq!(events, [Event::Downloaded(0), Event::Downloaded(1)]);
    let file = std::fs::read(dir.path().join("download")).unwrap();
    assert!(file == content(TWO_CHUNKS), "the file is the original");
}

/// Every holder serves bytes that do not open: the download fails, not as
/// expired, and the file stays empty.
#[tokio::test]
async fn every_holder_bad_fails_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let size = 3_000;
    let good = sealed_chunks(&file_key(), size);
    let foreign = sealed_chunks(&other_key(), size);
    let net = ChunkNet::default();
    net.serve(id_of(1), 0, flipped(good[0].clone()));
    net.serve(id_of(2), 0, foreign[0].clone());
    let job = download_job(dir.path(), size, vec![holder_of(1), holder_of(2)]);
    let sink = Sink::default();
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.failed, 1);
    assert_eq!(sink.events(), [Event::DownloadFailed(false)]);
    assert!(
        std::fs::read(dir.path().join("download"))
            .unwrap()
            .is_empty()
    );
}

/// Every holder answers "not found": the download fails as expired.
#[tokio::test]
async fn all_not_found_fails_as_expired() {
    let dir = tempfile::tempdir().unwrap();
    let job = download_job(dir.path(), 3_000, vec![holder_of(1), holder_of(2)]);
    let sink = Sink::default();
    run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &ChunkNet::default(),
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(sink.events(), [Event::DownloadFailed(true)]);
}

/// A holder named at a private address is never dialed outside the tests'
/// private networks: a reference must not make a recipient dial its own
/// network.
#[tokio::test]
async fn private_holder_never_dialed() {
    let dir = tempfile::tempdir().unwrap();
    let net = ChunkNet::default();
    let job = download_job(dir.path(), 3_000, vec![holder_of(1)]);
    let sink = Sink::default();
    run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(false),
    )
    .await;
    assert!(net.connects.lock().unwrap().is_empty());
    assert_eq!(sink.events(), [Event::DownloadFailed(false)]);
}

/// The closest capable node refuses (full): it is reported and the next
/// candidate takes its place; every chunk ends on three holders, sealed
/// under the attachment's key.
#[tokio::test]
async fn upload_replaces_refusing_holder() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[1, 2, 3, 4], &[]);
    let job = upload_job(prepared(dir.path(), TWO_CHUNKS), TWO_CHUNKS, Vec::new());
    let order = view.closest_capable(&MailboxId(job.placement), HOLDER_CANDIDATES, NOW);
    assert_eq!(order.len(), 4);
    let refusing = order[0];
    let net = ChunkNet {
        full: HashSet::from([refusing]),
        ..ChunkNet::default()
    };
    let sink = Sink::default();
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(
        report,
        TransferReport {
            uploaded: 1,
            ..TransferReport::default()
        }
    );
    let events = sink.events();
    assert!(events.contains(&Event::HolderFailed(refusing)));
    for holder in &order[1..] {
        for i in 0..2 {
            assert!(events.contains(&Event::Stored(*holder, i)), "{i}");
        }
    }
    assert!(!events.contains(&Event::Stored(refusing, 0)));
    assert_eq!(net.puts().len(), 6, "each chunk once per holder");
    let good = sealed_chunks(&file_key(), TWO_CHUNKS);
    let held = net.held.lock().unwrap();
    for holder in &order[1..] {
        for i in 0..2u16 {
            let bytes = &held[&(*holder, chunk_id(&file_key(), i))];
            assert_eq!(bytes, &good[usize::from(i)]);
        }
    }
    // Each holder reported each chunk up to its sealed length.
    let mut reached: HashMap<(u16, NodeId), u64> = HashMap::new();
    for (index, node, bytes) in sink.partials() {
        let at = reached.entry((index, node)).or_default();
        *at = (*at).max(bytes);
    }
    assert_eq!(
        reached.values().sum::<u64>(),
        3 * good.iter().map(|c| c.len() as u64).sum::<u64>()
    );
}

/// A node holding the chunk ids under another deletion key (squatted by
/// someone who knows the file key) answers `Malformed`: that holder is
/// reported failed, even a known one, and another node takes its place.
#[tokio::test]
async fn upload_replaces_squatted_holder() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[1, 2, 3, 4], &[]);
    let holders = vec![HolderProgress {
        node: holder_of(1),
        done: vec![0],
    }];
    let job = upload_job(prepared(dir.path(), TWO_CHUNKS), TWO_CHUNKS, holders);
    let net = ChunkNet {
        squatted: HashSet::from([id_of(1)]),
        ..ChunkNet::default()
    };
    let sink = Sink::default();
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.uploaded, 1);
    let events = sink.events();
    assert!(events.contains(&Event::HolderFailed(id_of(1))));
    let stored: HashSet<NodeId> = events
        .iter()
        .filter_map(|e| match e {
            Event::Stored(node, 1) => Some(*node),
            _ => None,
        })
        .collect();
    assert_eq!(stored.len(), 3, "three other holders: {events:?}");
    assert!(!stored.contains(&id_of(1)));
}

/// A holder announcing a chunk at another length is not read: the chunk
/// comes from the next holder, and a download from that holder alone fails
/// without writing.
#[tokio::test]
async fn wrong_length_falls_back_to_next_holder() {
    let dir = tempfile::tempdir().unwrap();
    let size = 3_000;
    let good = sealed_chunks(&file_key(), size);
    let net = ChunkNet::default();
    let mut long = good[0].clone();
    long.extend_from_slice(&[0; 4096]);
    net.serve(id_of(1), 0, long);
    net.serve(id_of(2), 0, good[0].clone());
    let job = download_job(dir.path(), size, vec![holder_of(1), holder_of(2)]);
    let sink = Sink::default();
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.downloaded, 1);
    assert_eq!(sink.events(), [Event::Downloaded(0)]);

    let dir = tempfile::tempdir().unwrap();
    let job = download_job(dir.path(), size, vec![holder_of(1)]);
    let sink = Sink::default();
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.failed, 1);
    assert_eq!(sink.events(), [Event::DownloadFailed(false)]);
}

/// A known holder that has every chunk keeps its place and is not dialed;
/// one that has some gets only the rest.
#[tokio::test]
async fn upload_sends_only_missing_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[1, 2, 3], &[]);
    let holders = vec![
        HolderProgress {
            node: holder_of(1),
            done: vec![0, 1, 2],
        },
        HolderProgress {
            node: holder_of(2),
            done: vec![0],
        },
    ];
    let job = upload_job(prepared(dir.path(), THREE_CHUNKS), THREE_CHUNKS, holders);
    let net = ChunkNet::default();
    let sink = Sink::default();
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.uploaded, 1);
    let mut puts = net.puts();
    puts.sort_by_key(|(id, i)| (id.0, *i));
    let mut expected = vec![
        (id_of(2), 1),
        (id_of(2), 2),
        (id_of(3), 0),
        (id_of(3), 1),
        (id_of(3), 2),
    ];
    expected.sort_by_key(|(id, i)| (id.0, *i));
    assert_eq!(puts, expected);
    assert!(!net.connects.lock().unwrap().contains(&id_of(1)));
}

/// The job cancelled after its first chunk: nothing more is sent.
#[tokio::test]
async fn cancel_stops_between_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[1], &[]);
    let job = upload_job(prepared(dir.path(), THREE_CHUNKS), THREE_CHUNKS, Vec::new());
    let net = ChunkNet::default();
    let sink = Sink {
        cancel_at: Some(1),
        ..Sink::default()
    };
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report, TransferReport::default());
    assert_eq!(net.puts(), [(id_of(1), 0)]);
    assert_eq!(sink.events(), [Event::Stored(id_of(1), 0)]);
}

/// The file swept after the first chunk: the download stops as cancelled,
/// fails nothing and never creates the file again.
#[tokio::test]
async fn swept_file_stops_download() {
    let dir = tempfile::tempdir().unwrap();
    let good = sealed_chunks(&file_key(), THREE_CHUNKS);
    let net = ChunkNet::default();
    for (i, chunk) in good.iter().enumerate() {
        net.serve(id_of(1), u16::try_from(i).unwrap(), chunk.clone());
    }
    let job = download_job(dir.path(), THREE_CHUNKS, vec![holder_of(1)]);
    let path = job.file.clone();
    let swept = path.clone();
    let sink = Sink {
        on_downloaded: Some(Box::new(move |_| {
            let _ = std::fs::remove_file(&swept);
        })),
        ..Sink::default()
    };
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report, TransferReport::default());
    assert_eq!(sink.events(), [Event::Downloaded(0)]);
    assert!(!path.exists());
}

/// The erasure goes to every holder; those that take it are reported.
#[tokio::test]
async fn erase_counts_holders_that_took_it() {
    let net = ChunkNet {
        down: HashSet::from([id_of(3)]),
        ..ChunkNet::default()
    };
    let job = EraseJob {
        attachment: 1,
        holders: vec![holder_of(1), holder_of(2), holder_of(3)],
        delete_public: [3; 32],
        at: NOW,
        sigs: vec![[1; 64], [2; 64], [3; 64]],
    };
    let sink = Sink::default();
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Erase(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.erased, 1);
    let reported = match &sink.events()[..] {
        [Event::Erased(nodes)] => {
            let mut nodes = nodes.clone();
            nodes.sort_by_key(|id| id.0);
            nodes
        }
        other => panic!("{other:?}"),
    };
    let mut deletes = net.deletes.lock().unwrap().clone();
    deletes.sort_by_key(|id| id.0);
    let mut expected = vec![id_of(1), id_of(2)];
    expected.sort_by_key(|id| id.0);
    assert_eq!(deletes, expected);
    assert_eq!(reported, expected);
    // Each holder got its own signature.
    let sigs = net.delete_sigs.lock().unwrap().clone();
    assert_eq!(sigs[&id_of(1)], [1; 64]);
    assert_eq!(sigs[&id_of(2)], [2; 64]);
}

/// The job's holders come first (their recorded address first), then the
/// capable nodes closest to the placement; a closer node that stores no
/// chunks is skipped.
#[test]
fn choose_holders_keeps_known_then_capable() {
    let placement = [0x5A; 16];
    let all = view_of(&[1, 2, 3, 4, 5], &[]);
    let closest = all.closest(&MailboxId(placement), 5, NOW);
    // The closest node stores no chunks.
    let plain = closest[0];
    let n_of = |id: NodeId| (1..=5).find(|n| id_of(*n) == id).unwrap();
    let capable: Vec<usize> = closest[1..].iter().map(|id| n_of(*id)).collect();
    let view = view_of(&capable, &[n_of(plain)]);
    let known = HolderNode {
        id: id_of(7).0,
        addr: "192.0.2.7:4433".parse().unwrap(),
    };
    let job = UploadJob {
        placement,
        holders: vec![
            HolderProgress {
                node: known,
                done: vec![0],
            },
            // Also a capable node of the view: listed once.
            HolderProgress {
                node: holder_of(capable[0]),
                done: Vec::new(),
            },
        ],
        ..upload_job(PathBuf::from("unused"), 3_000, Vec::new())
    };
    let chosen = choose_holders(&view, &job, NOW);
    let ids: Vec<NodeId> = chosen.iter().map(|(id, _)| *id).collect();
    let mut expected = vec![id_of(7), id_of(capable[0])];
    expected.extend(capable[1..].iter().map(|n| id_of(*n)));
    assert_eq!(ids, expected);
    assert!(!ids.contains(&plain));
    assert_eq!(chosen[0].1, [known.addr]);
    assert_eq!(chosen[1].1, [holder_of(capable[0]).addr]);
}

/// A holder of the job that holds some chunks goes unreachable, and the
/// closest new candidate too: nothing is reported (its holder row stays,
/// the next run resumes on it); the new candidate gives way to the next
/// one, and the holder's place waits for the next run.
#[tokio::test]
async fn interrupted_holder_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[2, 3, 4], &[]);
    let holders = vec![HolderProgress {
        node: holder_of(1),
        done: vec![0],
    }];
    let job = upload_job(prepared(dir.path(), TWO_CHUNKS), TWO_CHUNKS, holders);
    let order = view.closest_capable(&MailboxId(job.placement), HOLDER_CANDIDATES, NOW);
    let net = ChunkNet {
        down: HashSet::from([id_of(1), order[0]]),
        ..ChunkNet::default()
    };
    let sink = Sink::default();
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.uploaded, 1, "{report:?}");
    let events = sink.events();
    assert!(
        !events.iter().any(|e| matches!(e, Event::HolderFailed(_))),
        "{events:?}"
    );
    let mut puts = net.puts();
    puts.sort_by_key(|(id, i)| (id.0, *i));
    let mut expected = vec![(order[1], 0), (order[1], 1), (order[2], 0), (order[2], 1)];
    expected.sort_by_key(|(id, i)| (id.0, *i));
    assert_eq!(puts, expected);
}

/// A holder refusing in passing (`RateLimited`) on upload is not reported
/// either.
#[tokio::test]
async fn rate_limited_holder_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[2, 3], &[]);
    let holders = vec![HolderProgress {
        node: holder_of(1),
        done: vec![0],
    }];
    let job = upload_job(prepared(dir.path(), TWO_CHUNKS), TWO_CHUNKS, holders);
    let net = ChunkNet {
        limited: HashSet::from([id_of(1)]),
        ..ChunkNet::default()
    };
    let sink = Sink::default();
    run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert!(
        !sink
            .events()
            .iter()
            .any(|e| matches!(e, Event::HolderFailed(_)))
    );
}

/// Every holder fails a chunk only in passing (one rate limited, one
/// unreachable): the download fails nothing, the next run asks again.
#[tokio::test]
async fn passing_failures_fail_no_download() {
    let dir = tempfile::tempdir().unwrap();
    let net = ChunkNet {
        limited: HashSet::from([id_of(1)]),
        down: HashSet::from([id_of(2)]),
        ..ChunkNet::default()
    };
    let job = download_job(dir.path(), TWO_CHUNKS, vec![holder_of(1), holder_of(2)]);
    let sink = Sink::default();
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report, TransferReport::default());
    assert!(sink.events().is_empty(), "{:?}", sink.events());
}

/// An upload cancelled at its last record (the sink could not record it)
/// does not count as uploaded.
#[tokio::test]
async fn cancel_at_last_record_counts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[1, 2], &[]);
    let job = upload_job(prepared(dir.path(), 3_000), 3_000, Vec::new());
    let net = ChunkNet::default();
    let sink = Sink {
        cancel_at: Some(2),
        ..Sink::default()
    };
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(net.puts().len(), 2);
    assert_eq!(report, TransferReport::default());
}

/// Plan, "live byte progress": every piece the chunker reports reaches the
/// sink as a `partial` of its chunk and holder, the last at the chunk's
/// sealed length; on a download too.
#[tokio::test]
async fn partial_progress_reported() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[1, 2, 3], &[]);
    let job = upload_job(prepared(dir.path(), TWO_CHUNKS), TWO_CHUNKS, Vec::new());
    let net = ChunkNet::default();
    let sink = Sink::default();
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.uploaded, 1, "{report:?}");
    let good = sealed_chunks(&file_key(), TWO_CHUNKS);
    let partials = sink.partials();
    assert_eq!(partials.len(), 3 * 2 * PIECES as usize);
    for n in 1..=3 {
        for i in 0..2u16 {
            let seen: Vec<u64> = partials
                .iter()
                .filter(|(index, node, _)| *index == i && *node == id_of(n))
                .map(|(.., b)| *b)
                .collect();
            assert_eq!(seen.len(), PIECES as usize, "{n} {i}");
            assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
            assert_eq!(
                seen.last().copied(),
                Some(good[usize::from(i)].len() as u64)
            );
        }
    }

    // A download reports its pieces by holder.
    let down = tempfile::tempdir().unwrap();
    let net = ChunkNet::default();
    for (i, bytes) in good.iter().enumerate() {
        net.serve(id_of(1), u16::try_from(i).unwrap(), bytes.clone());
    }
    let job = download_job(down.path(), TWO_CHUNKS, vec![holder_of(1)]);
    let sink = Sink::default();
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.downloaded, 1, "{report:?}");
    let partials = sink.partials();
    assert_eq!(partials.len(), 2 * PIECES as usize);
    assert!(partials.iter().all(|(_, node, _)| *node == id_of(1)));
    assert!(partials.contains(&(1, id_of(1), good[1].len() as u64)));
}

/// A transfer that ends `Cancelled` (its progress hook said stop) ends the
/// holder as stopped: no other candidate is dialed in its place, no holder
/// is reported as failed, nothing counts as failed; a download the same,
/// no download failed. The fake node answers `Cancelled` by itself here,
/// the sink never cancelling: only the outcome stops the job.
#[tokio::test]
async fn dial_cancelled_ends_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let view = view_of(&[1, 2, 3, 4], &[]);
    let job = upload_job(prepared(dir.path(), TWO_CHUNKS), TWO_CHUNKS, Vec::new());
    let order = view.closest_capable(&MailboxId(job.placement), HOLDER_CANDIDATES, NOW);
    let net = ChunkNet {
        stopping: HashSet::from([order[0]]),
        ..ChunkNet::default()
    };
    let sink = Sink::default();
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report, TransferReport::default());
    assert!(
        !sink
            .events()
            .iter()
            .any(|e| matches!(e, Event::HolderFailed(_))),
        "{:?}",
        sink.events()
    );
    let connects = net.connects.lock().unwrap().clone();
    assert!(
        !connects.contains(&order[HOLDERS]),
        "a candidate dialed in a stopped place: {connects:?}"
    );

    let down = tempfile::tempdir().unwrap();
    let good = sealed_chunks(&file_key(), TWO_CHUNKS);
    let net = ChunkNet {
        stopping: HashSet::from([id_of(1)]),
        ..ChunkNet::default()
    };
    for n in 1..=2 {
        for (i, bytes) in good.iter().enumerate() {
            net.serve(id_of(n), u16::try_from(i).unwrap(), bytes.clone());
        }
    }
    let job = download_job(down.path(), TWO_CHUNKS, vec![holder_of(1), holder_of(2)]);
    let sink = Sink::default();
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report, TransferReport::default());
    let events = sink.events();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::DownloadFailed(_) | Event::Downloaded(0))),
        "no download failed and chunk 0 not fetched elsewhere: {events:?}"
    );
}

/// A download cancelled within a chunk stops there: nothing written past
/// it, no holder failed, no download failed, nothing counts as failed.
#[tokio::test]
async fn cancel_mid_chunk_stops_without_failing() {
    let dir = tempfile::tempdir().unwrap();
    let good = sealed_chunks(&file_key(), THREE_CHUNKS);
    let net = ChunkNet::default();
    for n in 1..=2 {
        for (i, bytes) in good.iter().enumerate() {
            net.serve(id_of(n), u16::try_from(i).unwrap(), bytes.clone());
        }
    }
    let job = download_job(dir.path(), THREE_CHUNKS, vec![holder_of(1), holder_of(2)]);
    // Within the first chunk of the second holder.
    let sink = Sink {
        cancel_at_piece: Some(PIECES as usize + 2),
        ..Sink::default()
    };
    let report = run_transfers(
        &View::new(true),
        vec![TransferJob::Download(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report, TransferReport::default());
    let events = sink.events();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::DownloadFailed(_) | Event::HolderFailed(_))),
        "{events:?}"
    );
    assert!(events.len() <= 1, "{events:?}");

    // The same within an upload chunk.
    let up = tempfile::tempdir().unwrap();
    let view = view_of(&[1, 2, 3], &[]);
    let job = upload_job(prepared(up.path(), TWO_CHUNKS), TWO_CHUNKS, Vec::new());
    let net = ChunkNet::default();
    let sink = Sink {
        cancel_at_piece: Some(PIECES as usize + 1),
        ..Sink::default()
    };
    let report = run_transfers(
        &view,
        vec![TransferJob::Upload(job)],
        &net,
        &sink,
        opts(true),
    )
    .await;
    assert_eq!(report.failed, 0, "{report:?}");
    assert_eq!(report, TransferReport::default());
    assert!(
        !sink
            .events()
            .iter()
            .any(|e| matches!(e, Event::HolderFailed(_))),
        "{:?}",
        sink.events()
    );
}

/// Plan, "`close()` during a run": a job cancelled while a dial or a
/// node's answer waits (a stalled node) stops within the poll, not at the
/// stall's end: nothing reported failed, nothing counted.
#[tokio::test]
async fn stop_cuts_a_stalled_dial_or_answer() {
    const STALL: Duration = Duration::from_secs(30);
    // One small chunk: sealing it costs nothing next to the poll.
    const SIZE: u64 = 3_000;
    let good = sealed_chunks(&file_key(), SIZE);
    for (dial, answer) in [(true, false), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let view = view_of(&[1, 2, 3], &[]);
        let up = upload_job(prepared(dir.path(), SIZE), SIZE, Vec::new());
        let down = download_job(dir.path(), SIZE, vec![holder_of(1)]);
        for job in [TransferJob::Upload(up), TransferJob::Download(down)] {
            let net = ChunkNet {
                stall_dial: dial.then_some(STALL),
                stall_answer: answer.then_some(STALL),
                ..ChunkNet::default()
            };
            for (i, bytes) in good.iter().enumerate() {
                net.serve(id_of(1), u16::try_from(i).unwrap(), bytes.clone());
            }
            let sink = Sink::default();
            let started = Instant::now();
            let (report, ()) = tokio::join!(
                run_transfers(&view, vec![job], &net, &sink, opts(true)),
                async {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    sink.cancelled.store(true, Ordering::Relaxed);
                }
            );
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "dial {dial}, answer {answer}: {:?}",
                started.elapsed()
            );
            assert_eq!(report, TransferReport::default());
            assert!(
                !sink
                    .events()
                    .iter()
                    .any(|e| matches!(e, Event::HolderFailed(_) | Event::DownloadFailed(_))),
                "{:?}",
                sink.events()
            );
        }
    }
}
