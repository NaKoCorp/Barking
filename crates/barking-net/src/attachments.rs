//! Attachment transfers against the nodes (spec partie B, "Cycle de vie";
//! plan, "no lock during transfers"): the runner of the jobs the core
//! hands out (`Core::next_transfers`). It works outside the database lock
//! and reports each chunk to a `TransferSink`, which records it in the
//! core with a short lock of its own.
//!
//! **Upload.** The holders are the job's, then the capable nodes closest
//! to its placement (`choose_holders`). Up to `HOLDERS` of them are filled
//! at once, one stream each: a holder gets the chunks not in its `done`,
//! in order, each read from the prepared file and sealed just before it is
//! sent. A holder that refuses for good (`NodeFull`, `Unsupported`:
//! `permanent`; or `Malformed`, the chunk id held there under another
//! deletion key, which a recipient knowing the file key could have put
//! first) is reported (`holder_failed`) and the next candidate takes its
//! place. One that cannot be reached, loses the connection or refuses
//! in passing (`RateLimited`) is not reported: a holder ends its place for
//! this run and the next run resumes on it (a phone losing the network
//! never sends its chunks again elsewhere: Review Focus 1, the data plan);
//! a candidate holding nothing yet gives way to the next one. A holder that
//! already accepted every chunk keeps its place and is not dialed.
//!
//! **Download.** The chunks are spread round-robin over the reference's
//! holders, one stream each. A chunk whose bytes do not open under the
//! attachment's key (altered bytes, another attachment's chunk: Review
//! Focus 2), announced at another length than the chunk's (not read: a
//! holder cannot make the recipient download more than the file), that a
//! holder does not hold (`NotFound`) or that it fails to serve moves to the
//! next holder. Only a chunk that opened is written
//! (`AttachmentFiles::write_plain`): the file never holds unauthenticated
//! bytes. A write that fails (the file swept while the download ran: plan,
//! "local files") stops the job as cancelled. A chunk every holder failed
//! for good (bytes that do not open, `NotFound`, a permanent refusal)
//! fails the download (`download_failed`), as expired when every answer
//! for it was `NotFound`. One a holder failed only in passing (unreachable,
//! connection lost, `RateLimited`) fails nothing: the next run asks again.
//!
//! **Erase.** The signed deletion goes to every holder of the job, each its
//! own signature (a deletion names its node); those that take it are
//! reported, the core lists the others again next run.
//! None taking it leaves the erasure for the next run.
//!
//! **Progress and stop** (plan, "live byte progress"): the chunker calls
//! a hook after each piece of a chunk's bytes; the runner's hook reports
//! them (`TransferSink::partial`) and asks `cancelled`, as it does between
//! chunks: a job the user cancelled, a run stopped, or one whose row the
//! sink could not record (a deleted message), stops within a piece. A
//! transfer stopped that way (`DialError::Cancelled`) ends the job as
//! stopped, not failed: no holder reported, no other holder dialed, no
//! download failed; the next run resumes it. The waits between pieces (a
//! dial, the proof of work, the node's answer) are cut the same way:
//! `cancelled` is asked every `STOP_POLL` while one runs, so a stop takes
//! effect within that, whatever the node does.
//!
//! A holder is dialed only at a routable address, unless the options allow
//! private ones (tests): a reference names the addresses its sender chose,
//! which must not make a recipient dial its own network. Jobs run one after
//! the other until the run's deadline, which cuts the job in progress (what
//! was recorded stays). Nothing logs a key, a chunk id, a node address or a
//! file name.

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::Duration;

use barking_core::attachment::crypto::{
    FileKey, chunk_count, chunk_id, chunk_sealed_len, open_chunk, seal_chunk,
};
use barking_core::attachment::files::AttachmentFiles;
use barking_core::attachment::{HOLDERS, MIN_HOLDERS};
use barking_core::core::{DownloadJob, EraseJob, TransferJob, UploadJob};
use barking_core::media::HolderNode;
use barking_packet::MailboxId;
use barking_proto::chunk::ChunkRead;
use barking_proto::client::{ChunkProgress, Session};
use barking_proto::record::routable;
use barking_proto::{ErrorReason, NodeId};
use tokio::time::Instant;

use crate::discover::{DialError, Dialer, QuicDialer, dial_error};
use crate::slots::{clock, close, connect, join_all};
use crate::sync::Connector;
use crate::view::View;

/// Capable nodes around the placement an upload draws its new holders
/// from, the job's own holders first.
pub const HOLDER_CANDIDATES: usize = 6;

/// How often `cancelled` is asked while a dial or an exchange waits (plan,
/// "`close()` during a run": a stop takes effect well within 2 s).
const STOP_POLL: Duration = Duration::from_millis(50);

/// Chunk requests on a kept connection (see `Session::put_chunk_with`). A
/// refusal is the inner `Err`; a failed exchange is the outer one. The
/// bytes of a chunk move in pieces, each reported to `progress` (bytes of
/// the chunk so far); its `false` ends the exchange as
/// `DialError::Cancelled`.
pub trait Chunker: Connector {
    /// Stores the sealed chunk `data` under `chunk` with the attachment's
    /// public deletion key, proof of work included; the expiry the node
    /// stored.
    fn put_chunk(
        &self,
        conn: &mut Self::Conn,
        chunk: [u8; 32],
        delete_key: [u8; 32],
        expires_at: u64,
        data: &[u8],
        progress: ChunkProgress<'_>,
    ) -> impl Future<Output = Result<Result<u64, ErrorReason>, DialError>> + Send;

    /// Reads a chunk of `len` bytes: its bytes, unchecked, `NotFound`, or
    /// `WrongLength` (another length announced, nothing read).
    fn get_chunk(
        &self,
        conn: &mut Self::Conn,
        chunk: [u8; 32],
        len: u32,
        progress: ChunkProgress<'_>,
    ) -> impl Future<Output = Result<ChunkRead, DialError>> + Send;

    /// Erases the chunks held under `delete_key` stored at or before `at`
    /// (`sig` by the deletion key, naming the node of `conn`), proof of
    /// work included.
    fn delete_chunks(
        &self,
        conn: &mut Self::Conn,
        delete_key: [u8; 32],
        at: u64,
        sig: [u8; 64],
    ) -> impl Future<Output = Result<Result<(), ErrorReason>, DialError>> + Send;
}

impl Chunker for QuicDialer {
    async fn put_chunk(
        &self,
        conn: &mut Session,
        chunk: [u8; 32],
        delete_key: [u8; 32],
        expires_at: u64,
        data: &[u8],
        progress: ChunkProgress<'_>,
    ) -> Result<Result<u64, ErrorReason>, DialError> {
        conn.put_chunk_with(chunk, delete_key, expires_at, data, progress)
            .await
            .map_err(dial_error)
    }

    async fn get_chunk(
        &self,
        conn: &mut Session,
        chunk: [u8; 32],
        len: u32,
        progress: ChunkProgress<'_>,
    ) -> Result<ChunkRead, DialError> {
        conn.get_chunk_with(chunk, Some(len), progress)
            .await
            .map_err(dial_error)
    }

    async fn delete_chunks(
        &self,
        conn: &mut Session,
        delete_key: [u8; 32],
        at: u64,
        sig: [u8; 64],
    ) -> Result<Result<(), ErrorReason>, DialError> {
        conn.delete_chunks_proved(delete_key, at, sig)
            .await
            .map_err(dial_error)
    }
}

/// Where the runner reports, as it goes. Each call records one fact in the
/// core (`Core::record_chunk_stored`, `drop_holder`,
/// `record_chunk_downloaded`, `record_download_failed`, `record_erased`),
/// taking the lock briefly or keeping it for the end of the run. A record
/// the core refuses for a row cancelled meanwhile (`Malformed` from
/// `record_chunk_stored` on a deleted message) must make `cancelled` true
/// for that attachment: the runner then stops its job.
pub trait TransferSink: Sync {
    /// `node` accepted chunk `index` of my attachment and keeps it until
    /// `expires_at`.
    fn chunk_stored(&self, attachment: i64, node: HolderNode, index: u16, expires_at: u64);
    /// `node` refused or failed as a holder of my attachment: another node
    /// takes its place.
    fn holder_failed(&self, attachment: i64, node: [u8; 32]);
    /// Chunk `index` of a received attachment is authenticated and written.
    fn chunk_downloaded(&self, attachment: i64, index: u16);
    /// A chunk of a received attachment failed on every holder; `expired`
    /// when every answer for it was "not found".
    fn download_failed(&self, attachment: i64, expired: bool);
    /// The holders `nodes` of my attachment took its deletion.
    fn erased(&self, attachment: i64, nodes: Vec<[u8; 32]>);
    /// `bytes` of sealed chunk `index` went to or came from holder `node`
    /// so far, within the chunk: the progress shown. Called after each
    /// piece, without a lock held. A drop back to 0 is expected: at the
    /// start of each attempt (a proof-of-work retry sends the bytes again)
    /// and after an attempt that failed on that holder (refused, lost,
    /// bytes that do not open), whose bytes no longer count.
    fn partial(&self, attachment: i64, index: u16, node: [u8; 32], bytes: u64);
    /// The attachment's job must stop (asked between chunks and after
    /// each piece).
    fn cancelled(&self, attachment: i64) -> bool;
}

/// Settings of a transfer run.
#[derive(Clone, Debug)]
pub struct TransferOptions {
    /// Longest run; the job in progress is cut there.
    pub deadline: Duration,
    /// Dial non-routable addresses (tests, private networks).
    pub allow_private: bool,
    /// Date of the run (tests); `None`: the system clock.
    pub now: Option<u64>,
}

/// What a run did, by job.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferReport {
    /// Uploads that ended with every chunk on `MIN_HOLDERS` holders at
    /// least.
    pub uploaded: u32,
    /// Downloads that got every chunk.
    pub downloaded: u32,
    /// Erasures at least one holder took.
    pub erased: u32,
    /// Jobs that ended short of that (cancelled and cut ones not
    /// included).
    pub failed: u32,
}

/// How a job ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobEnd {
    Done,
    Failed,
    /// Cancelled, or its file gone: nothing to count.
    Stopped,
}

/// The holders an upload tries, in order: the job's holders (their
/// recorded address first, then the view's), then the capable nodes of
/// the view closest to its placement (`View::closest_capable`, at most
/// `HOLDER_CANDIDATES`), those already holders left out. The runner fills
/// `HOLDERS` places from the front and draws a replacement from the rest.
pub fn choose_holders(view: &View, job: &UploadJob, now: u64) -> Vec<(NodeId, Vec<SocketAddr>)> {
    let view_addrs = |id: &NodeId| view.get(id).map(|e| e.addrs()).unwrap_or_default();
    let mut out: Vec<(NodeId, Vec<SocketAddr>)> = Vec::new();
    for h in &job.holders {
        let id = NodeId(h.node.id);
        if out.iter().any(|(known, _)| *known == id) {
            continue;
        }
        let mut addrs = vec![h.node.addr];
        for a in view_addrs(&id) {
            if !addrs.contains(&a) {
                addrs.push(a);
            }
        }
        out.push((id, addrs));
    }
    for id in view.closest_capable(&MailboxId(job.placement), HOLDER_CANDIDATES, now) {
        if out.iter().any(|(known, _)| *known == id) {
            continue;
        }
        out.push((id, view_addrs(&id)));
    }
    out
}

/// Runs `jobs` in their order (module documentation) until the deadline
/// of `opts`, reporting to `sink`.
pub async fn run_transfers<D: Dialer + Chunker + Sync>(
    view: &View,
    jobs: Vec<TransferJob>,
    dialer: &D,
    sink: &impl TransferSink,
    opts: TransferOptions,
) -> TransferReport {
    let deadline = Instant::now() + opts.deadline;
    let now = clock(opts.now);
    let run = Run {
        dialer,
        sink,
        allow_private: opts.allow_private,
        deadline,
    };
    let mut report = TransferReport::default();
    for job in jobs {
        if Instant::now() >= deadline {
            break;
        }
        let (end, done) = match &job {
            TransferJob::Upload(u) => (
                tokio::time::timeout_at(deadline, run.upload(view, u, now)).await,
                &mut report.uploaded,
            ),
            TransferJob::Download(d) => (
                tokio::time::timeout_at(deadline, run.download(d)).await,
                &mut report.downloaded,
            ),
            TransferJob::Erase(e) => (
                tokio::time::timeout_at(deadline, run.erase(e)).await,
                &mut report.erased,
            ),
        };
        match end {
            Ok(JobEnd::Done) => *done += 1,
            Ok(JobEnd::Failed) => report.failed += 1,
            Ok(JobEnd::Stopped) => {}
            Err(_) => break,
        }
    }
    report
}

/// One run's settings, shared by its jobs.
struct Run<'a, D, S> {
    dialer: &'a D,
    sink: &'a S,
    allow_private: bool,
    deadline: Instant,
}

/// A holder an upload may fill.
struct Candidate {
    id: NodeId,
    addrs: Vec<SocketAddr>,
    /// The chunks it still needs.
    pending: Vec<u16>,
    /// A holder of the job (it holds chunks already).
    known: bool,
}

/// How one holder's part of an upload ended.
enum HolderEnd {
    /// Every chunk it was given is on it.
    Done,
    /// It refused for good (`permanent`), or has no address this run may
    /// dial: reported, the next candidate takes its place.
    Refused,
    /// A failed connection or exchange, or a passing refusal: nothing is
    /// reported. `held`: it accepted a chunk of this run.
    Interrupted { held: bool },
    /// The job stops (cancelled between chunks or within one, its file
    /// gone): nothing reported, no other candidate dialed.
    Stopped,
}

/// How one chunk of a download went on one holder.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fetched {
    Written,
    NotFound,
    /// Bytes that do not open, or a refusal for good.
    Bad,
    /// A failed connection or exchange, or a passing refusal: the holder
    /// may hold it all the same.
    Transient,
}

/// A refusal that holds for good, unlike a passing one (`RateLimited`,
/// clocks apart): the node is full, or does not store chunks (or not for
/// this client), or asks a proof of work beyond the most a client solves.
fn permanent(reason: ErrorReason) -> bool {
    matches!(
        reason,
        ErrorReason::NodeFull
            | ErrorReason::Unsupported
            | ErrorReason::VersionTooOld
            | ErrorReason::PowTooWeak
    )
}

/// A chunk deposit refused for good: `permanent`, or `Malformed`, which a
/// node answers when it holds the chunk id under another deletion key
/// (the client's own requests are well formed). Someone who knows the
/// file key (a recipient) may have put it there first: that node can
/// neither take nor erase my chunk, another one must.
fn put_refused_for_good(reason: ErrorReason) -> bool {
    permanent(reason) || reason == ErrorReason::Malformed
}

impl<D: Chunker + Sync, S: TransferSink> Run<'_, D, S> {
    /// The addresses of `addrs` this run may dial.
    fn dialable(&self, addrs: &[SocketAddr]) -> Vec<SocketAddr> {
        addrs
            .iter()
            .copied()
            .filter(|a| self.allow_private || routable(a))
            .collect()
    }

    /// Whether `attachment`'s job goes on: neither `stop` (a place or
    /// holder of the job stopped) nor cancelled.
    fn going(&self, attachment: i64, stop: &AtomicBool) -> bool {
        !stop.load(Ordering::Relaxed) && !self.sink.cancelled(attachment)
    }

    /// `fut`'s outcome, or `None` as soon as `attachment`'s job stops
    /// (`going` asked every `STOP_POLL`): `fut` is then dropped, its
    /// exchange abandoned.
    async fn unless_stopped<T>(
        &self,
        attachment: i64,
        stop: &AtomicBool,
        fut: impl Future<Output = T>,
    ) -> Option<T> {
        let mut fut = pin!(fut);
        let mut watch = pin!(async {
            loop {
                tokio::time::sleep(STOP_POLL).await;
                if !self.going(attachment, stop) {
                    return;
                }
            }
        });
        poll_fn(|cx| {
            if let Poll::Ready(out) = fut.as_mut().poll(cx) {
                return Poll::Ready(Some(out));
            }
            watch.as_mut().poll(cx).map(|()| None)
        })
        .await
    }

    /// A connection to `id` at its dialable addresses, or `None`.
    async fn open(&self, id: NodeId, addrs: &[SocketAddr]) -> Option<D::Conn> {
        let addrs = self.dialable(addrs);
        if addrs.is_empty() {
            return None;
        }
        connect(self.dialer, id, &addrs, self.deadline).await
    }

    async fn upload(&self, view: &View, job: &UploadJob, now: u64) -> JobEnd {
        let chunks = chunk_count(job.padded);
        let candidates = choose_holders(view, job, now);
        // What each candidate still needs: all chunks for a new one.
        let mut complete = 0;
        let mut queue = VecDeque::new();
        for (id, addrs) in candidates {
            let known = job.holders.iter().find(|h| h.node.id == id.0);
            let done = known.map(|h| h.done.as_slice()).unwrap_or_default();
            let pending: Vec<u16> = (0..chunks).filter(|i| !done.contains(i)).collect();
            if pending.is_empty() {
                complete += 1;
            } else {
                queue.push_back(Candidate {
                    id,
                    addrs,
                    pending,
                    known: known.is_some(),
                });
            }
        }
        let places = HOLDERS.saturating_sub(complete);
        let queue = Mutex::new(queue);
        let stop = AtomicBool::new(false);
        let filled = join_all((0..places).map(|_| self.fill_place(job, &queue, &stop))).await;
        // A job cancelled at its last record counts as nothing either.
        if stop.load(Ordering::Relaxed) || self.sink.cancelled(job.attachment) {
            return JobEnd::Stopped;
        }
        let holders = complete + filled.into_iter().filter(|done| *done).count();
        if holders >= MIN_HOLDERS {
            JobEnd::Done
        } else {
            JobEnd::Failed
        }
    }

    /// Fills one holder place of `job` from `queue`: candidates in turn
    /// until one takes every chunk it is given (true), none is left or the
    /// job stops (false). A holder that refused for good is reported and
    /// replaced. One interrupted (network lost, a passing refusal) is not
    /// reported: a holder of the job, or one that took a chunk of this run,
    /// ends the place for this run, so that the next run resumes on it
    /// rather than sending its chunks again elsewhere (Review Focus 1); a
    /// candidate holding nothing yet gives way to the next one.
    async fn fill_place(
        &self,
        job: &UploadJob,
        queue: &Mutex<VecDeque<Candidate>>,
        stop: &AtomicBool,
    ) -> bool {
        loop {
            if !self.going(job.attachment, stop) {
                return false;
            }
            let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
            let Some(c) = next else {
                return false;
            };
            match self
                .fill_holder(job, c.id, &c.addrs, &c.pending, stop)
                .await
            {
                HolderEnd::Done => return true,
                HolderEnd::Refused => {
                    tracing::debug!("attachment upload: a holder refused, trying the next");
                    self.sink.holder_failed(job.attachment, c.id.0);
                }
                HolderEnd::Interrupted { held } => {
                    if c.known || held {
                        return false;
                    }
                }
                HolderEnd::Stopped => {
                    stop.store(true, Ordering::Relaxed);
                    return false;
                }
            }
        }
    }

    /// Puts the chunks `pending` of `job` on `id`, in order, on one
    /// connection.
    async fn fill_holder(
        &self,
        job: &UploadJob,
        id: NodeId,
        addrs: &[SocketAddr],
        pending: &[u16],
        stop: &AtomicBool,
    ) -> HolderEnd {
        let dialable = self.dialable(addrs);
        let Some(&first) = dialable.first() else {
            return HolderEnd::Refused;
        };
        let dialed = connect(self.dialer, id, &dialable, self.deadline);
        let Some(dialed) = self.unless_stopped(job.attachment, stop, dialed).await else {
            return HolderEnd::Stopped;
        };
        let Some(mut conn) = dialed else {
            return HolderEnd::Interrupted { held: false };
        };
        let addr = self.dialer.remote_addr(&conn).unwrap_or(first);
        let node = HolderNode { id: id.0, addr };
        let mut held = false;
        for &index in pending {
            if !self.going(job.attachment, stop) {
                close(self.dialer, conn).await;
                return HolderEnd::Stopped;
            }
            // Read and sealed just before it goes: a file changed or gone
            // stops the job (the core's lifecycle takes it from there).
            let sealed = match AttachmentFiles::read_plain(&job.file, job.size, job.padded, index)
                .and_then(|plain| seal_chunk(&job.key, index, job.padded, &plain))
            {
                Ok(sealed) => sealed,
                Err(e) => {
                    tracing::debug!("attachment upload stopped: {e}");
                    close(self.dialer, conn).await;
                    return HolderEnd::Stopped;
                }
            };
            let chunk = chunk_id(&job.key, index);
            let progress = |bytes| {
                self.sink.partial(job.attachment, index, id.0, bytes);
                self.going(job.attachment, stop)
            };
            let put = self.dialer.put_chunk(
                &mut conn,
                chunk,
                job.delete_public,
                job.expires_at,
                &sealed,
                &progress,
            );
            let put = self
                .unless_stopped(job.attachment, stop, put)
                .await
                .unwrap_or(Err(DialError::Cancelled));
            if !matches!(put, Ok(Ok(_)) | Err(DialError::Cancelled)) {
                // Not on it: its bytes no longer count.
                self.sink.partial(job.attachment, index, id.0, 0);
            }
            match put {
                Ok(Ok(expires_at)) => {
                    self.sink
                        .chunk_stored(job.attachment, node, index, expires_at);
                    held = true;
                }
                Ok(Err(reason)) => {
                    tracing::debug!("attachment chunk refused: {}", reason.describe());
                    close(self.dialer, conn).await;
                    return if put_refused_for_good(reason) {
                        HolderEnd::Refused
                    } else {
                        HolderEnd::Interrupted { held }
                    };
                }
                Err(DialError::Cancelled) => {
                    close(self.dialer, conn).await;
                    return HolderEnd::Stopped;
                }
                Err(e) => {
                    tracing::debug!("attachment chunk not sent: {e}");
                    close(self.dialer, conn).await;
                    return HolderEnd::Interrupted { held };
                }
            }
        }
        close(self.dialer, conn).await;
        HolderEnd::Done
    }

    async fn download(&self, job: &DownloadJob) -> JobEnd {
        let chunks = chunk_count(job.padded);
        let holders: Vec<(NodeId, Vec<SocketAddr>)> = job
            .holders
            .iter()
            .map(|h| (NodeId(h.id), self.dialable(&[h.addr])))
            .collect();
        let pending: Vec<u16> = (0..chunks).filter(|i| !job.done.contains(i)).collect();
        if pending.is_empty() {
            return JobEnd::Done;
        }
        if holders.iter().all(|(_, addrs)| addrs.is_empty()) {
            self.sink.download_failed(job.attachment, false);
            return JobEnd::Failed;
        }
        let n = holders.len();
        // Per chunk: the holder it goes to next, holders tried, whether
        // every answer so far was "not found", and whether a holder failed
        // it only in passing.
        let mut tries: Vec<(u16, usize, usize, bool, bool)> = pending
            .iter()
            .enumerate()
            .map(|(p, &index)| (index, p % n, 0, true, false))
            .collect();
        let mut conns: Vec<Option<D::Conn>> = (0..n).map(|_| None).collect();
        let mut dead = vec![false; n];
        let stop = AtomicBool::new(false);
        let mut failed: Vec<bool> = Vec::new();
        let mut unsettled = false;
        while !tries.is_empty() {
            let mut queues: Vec<Vec<u16>> = vec![Vec::new(); n];
            for (index, holder, ..) in &tries {
                queues[*holder].push(*index);
            }
            let rounds = holders
                .iter()
                .zip(queues)
                .zip(conns.iter_mut())
                .zip(&dead)
                .map(|((((id, addrs), queue), conn), dead)| {
                    self.fetch_from(job, *id, addrs, queue, conn.take(), *dead, &stop)
                });
            let results = join_all(rounds).await;
            let mut outcomes: Vec<(u16, Fetched)> = Vec::new();
            for (h, (conn, alive, fetched)) in results.into_iter().enumerate() {
                conns[h] = conn;
                dead[h] |= !alive;
                outcomes.extend(fetched);
            }
            if stop.load(Ordering::Relaxed) {
                for conn in conns.into_iter().flatten() {
                    close(self.dialer, conn).await;
                }
                return JobEnd::Stopped;
            }
            let mut next = Vec::new();
            for (index, holder, tried, not_found, transient) in tries {
                let outcome = outcomes
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map_or(Fetched::Transient, |(_, f)| *f);
                if outcome == Fetched::Written {
                    continue;
                }
                let not_found = not_found && outcome == Fetched::NotFound;
                let transient = transient || outcome == Fetched::Transient;
                if tried + 1 < n {
                    next.push((index, (holder + 1) % n, tried + 1, not_found, transient));
                } else if transient {
                    // A holder may hold it all the same: the next run
                    // asks again, nothing failed.
                    unsettled = true;
                } else {
                    failed.push(not_found);
                }
            }
            tries = next;
        }
        for conn in conns.into_iter().flatten() {
            close(self.dialer, conn).await;
        }
        if !failed.is_empty() {
            let expired = failed.iter().all(|not_found| *not_found);
            self.sink.download_failed(job.attachment, expired);
            JobEnd::Failed
        } else if unsettled {
            JobEnd::Stopped
        } else {
            JobEnd::Done
        }
    }

    /// Fetches the chunks `queue` of `job` from `id`, in order, on `conn`
    /// (dialed if `None`, unless the holder is `dead`): the connection to
    /// keep, whether the holder still answers, and each chunk's outcome.
    /// Stops (setting `stop`) when the job is cancelled or a write fails.
    #[allow(clippy::too_many_arguments)]
    async fn fetch_from(
        &self,
        job: &DownloadJob,
        id: NodeId,
        addrs: &[SocketAddr],
        queue: Vec<u16>,
        conn: Option<D::Conn>,
        dead: bool,
        stop: &AtomicBool,
    ) -> (Option<D::Conn>, bool, Vec<(u16, Fetched)>) {
        let mut out = Vec::with_capacity(queue.len());
        if queue.is_empty() {
            return (conn, !dead, out);
        }
        if addrs.is_empty() {
            // No address this run may dial: it never will.
            out.extend(queue.into_iter().map(|i| (i, Fetched::Bad)));
            return (None, false, out);
        }
        let conn = match conn {
            Some(conn) => Some(conn),
            None if dead => None,
            None => {
                let dialed = connect(self.dialer, id, addrs, self.deadline);
                let Some(dialed) = self.unless_stopped(job.attachment, stop, dialed).await else {
                    stop.store(true, Ordering::Relaxed);
                    out.extend(queue.into_iter().map(|i| (i, Fetched::Transient)));
                    return (None, true, out);
                };
                dialed
            }
        };
        let Some(mut conn) = conn else {
            out.extend(queue.into_iter().map(|i| (i, Fetched::Transient)));
            return (None, false, out);
        };
        for (at, &index) in queue.iter().enumerate() {
            if !self.going(job.attachment, stop) {
                stop.store(true, Ordering::Relaxed);
                return (Some(conn), true, out);
            }
            let progress = |bytes| {
                self.sink.partial(job.attachment, index, id.0, bytes);
                self.going(job.attachment, stop)
            };
            let len = u32::try_from(chunk_sealed_len(job.padded, index)).unwrap_or(u32::MAX);
            let got = self
                .dialer
                .get_chunk(&mut conn, chunk_id(&job.key, index), len, &progress);
            let got = self
                .unless_stopped(job.attachment, stop, got)
                .await
                .unwrap_or(Err(DialError::Cancelled));
            let plain = match &got {
                Ok(ChunkRead::Data { bytes, .. }) => opened(&job.key, index, job.padded, bytes),
                _ => None,
            };
            if plain.is_none() && !matches!(got, Err(DialError::Cancelled)) {
                // Not from this holder: its bytes no longer count.
                self.sink.partial(job.attachment, index, id.0, 0);
            }
            match got {
                Ok(ChunkRead::Data { .. }) => {
                    let Some(plain) = plain else {
                        tracing::debug!("attachment chunk rejected: it does not authenticate");
                        out.push((index, Fetched::Bad));
                        continue;
                    };
                    if let Err(e) = AttachmentFiles::write_plain(&job.file, job.size, index, &plain)
                    {
                        // Swept while downloading: the job is cancelled.
                        tracing::debug!("attachment download stopped: {e}");
                        stop.store(true, Ordering::Relaxed);
                        return (Some(conn), true, out);
                    }
                    self.sink.chunk_downloaded(job.attachment, index);
                    out.push((index, Fetched::Written));
                }
                Ok(ChunkRead::NotFound) => out.push((index, Fetched::NotFound)),
                Ok(ChunkRead::WrongLength) => {
                    tracing::debug!("attachment chunk rejected: announced at another length");
                    out.push((index, Fetched::Bad));
                }
                Err(DialError::Cancelled) => {
                    stop.store(true, Ordering::Relaxed);
                    return (Some(conn), true, out);
                }
                Err(DialError::Refused(reason)) => {
                    tracing::debug!("attachment chunk refused: {}", reason.describe());
                    let outcome = if permanent(reason) {
                        Fetched::Bad
                    } else {
                        Fetched::Transient
                    };
                    out.push((index, outcome));
                }
                Err(e) => {
                    // The connection is lost: the rest goes elsewhere.
                    tracing::debug!("attachment chunk not received: {e}");
                    out.extend(queue[at..].iter().map(|&i| (i, Fetched::Transient)));
                    close(self.dialer, conn).await;
                    return (None, false, out);
                }
            }
        }
        (Some(conn), true, out)
    }

    async fn erase(&self, job: &EraseJob) -> JobEnd {
        let stop = AtomicBool::new(false);
        let erased = join_all(job.holders.iter().zip(&job.sigs).map(|(h, sig)| {
            let stop = &stop;
            self.unless_stopped(job.attachment, stop, async move {
                let mut conn = self.open(NodeId(h.id), &[h.addr]).await?;
                let answer = self
                    .dialer
                    .delete_chunks(&mut conn, job.delete_public, job.at, *sig)
                    .await;
                close(self.dialer, conn).await;
                matches!(answer, Ok(Ok(()))).then_some(h.id)
            })
        }))
        .await;
        let nodes: Vec<[u8; 32]> = erased.into_iter().flatten().flatten().collect();
        if nodes.is_empty() {
            // Stopped before any holder took it: the next run sends it.
            if self.sink.cancelled(job.attachment) {
                return JobEnd::Stopped;
            }
            return JobEnd::Failed;
        }
        self.sink.erased(job.attachment, nodes);
        JobEnd::Done
    }
}

/// The plaintext of a chunk served for `index`, if it opens under `key`.
fn opened(key: &FileKey, index: u16, padded: u64, sealed: &[u8]) -> Option<Vec<u8>> {
    open_chunk(key, index, padded, sealed).ok()
}

#[cfg(test)]
mod tests;
