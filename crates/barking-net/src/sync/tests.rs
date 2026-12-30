use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Mutex;

use barking_packet::Kind;
use barking_proto::client::FetchResume;
use barking_proto::push::{ApnsEnv, OwnerProof, RelayRef, SubKind, Subscription};
use barking_proto::relay_list::SignerId;
use barking_proto::{FillTier, NodeInfoReport};

use barking_core::Core;
use tempfile::TempDir;

use super::silent::AT_ONCE_IN_TESTS;
use super::*;
use crate::push::{PushConfig, PushPrefs, PushState};
use crate::score::Score;
use crate::test_support::{id_of, record, subject, subject_with_ack, subject_with_ack_at};

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400;
/// Message lifetime.
const TTL: u64 = barking_packet::DEFAULT_TTL_SECS;
/// Furthest expiry from now any node accepts (protocol 4).
const ANY_NODE_MAX: u64 = barking_proto::max_expiry_secs(barking_proto::PROTOCOL_VERSION);
const NODES: usize = 11;

#[derive(Clone, Debug, PartialEq)]
enum Call {
    Ping(NodeId),
    Find(NodeId, [u8; 32]),
    Connect(NodeId),
    /// Node, mailboxes, and those of them that had a position at the call.
    Fetch(NodeId, Vec<MailboxId>, Vec<MailboxId>),
    Deposit(NodeId, [u8; 32]),
    Subscribe(NodeId, MailboxId, SubKind),
    SubscribeOwned(NodeId, MailboxId),
    Unsubscribe(NodeId, MailboxId),
    /// Node, and the relay asked about.
    Info(NodeId, Option<NodeId>),
    Close(NodeId),
    /// A slot part written, read.
    PutSlot(NodeId),
    GetSlot(NodeId),
    /// A slot deletion.
    DeleteSlot(NodeId),
    /// A moderation bulletin asked for.
    Bulletin(NodeId),
    /// A relay list asked for: node, signer, `have`.
    RelayList(NodeId, SignerId, u64),
}

/// In-memory network of the test nodes; every call is logged.
#[derive(Default)]
struct Net {
    records: HashMap<NodeId, NodeRecord>,
    /// Unreachable nodes.
    down: HashSet<NodeId>,
    /// Nodes whose `Ping` and `FindNode` never get an answer (the caller's
    /// deadline drops them).
    hang: HashSet<NodeId>,
    /// Items served by any node to a fetch that asks for this mailbox.
    mailbox_items: HashMap<MailboxId, Vec<Vec<u8>>>,
    /// Items served by that node only to a fetch that asks for this
    /// mailbox (a receipt not replicated yet).
    node_mailbox_items: HashMap<(NodeId, MailboxId), Vec<Vec<u8>>>,
    /// Nodes whose fetch always stops early, for this reason.
    truncate: HashMap<NodeId, FetchStop>,
    /// A fetch asking for one of these mailboxes stops early.
    truncate_mailbox: HashMap<MailboxId, FetchStop>,
    /// A re-read of this mailbox alone, from its start, stops early.
    cut_reread: HashMap<MailboxId, FetchStop>,
    /// Time a re-read of this mailbox (alone, from its start) takes.
    reread_delay: HashMap<MailboxId, Duration>,
    /// Items served only to a re-read of this mailbox (alone, from its
    /// start).
    reread_items: HashMap<MailboxId, Vec<Vec<u8>>>,
    /// Nodes whose fetch answers `RateLimited`.
    rate_limit_fetch: HashSet<NodeId>,
    /// Items every fetch from that node returns.
    items: HashMap<NodeId, Vec<Vec<u8>>>,
    /// Time each fetch takes.
    fetch_delay: Duration,
    /// Time a `Ping` to that node takes (a slow link).
    ping_delay: HashMap<NodeId, Duration>,
    /// Time every `FindNode` takes (a slow link).
    find_delay: Duration,
    /// `FindNode` answered with a refusal (neutral for the score).
    refuse_finds: bool,
    /// Position given to every fetched mailbox (0: none).
    position: u64,
    /// Time each deposit takes.
    deposit_delay: Duration,
    /// Time each message deposit takes on top (its proof of work).
    message_delay: Duration,
    /// Deposits from this one on (0-based) never get an answer.
    stall_deposit_from: Option<usize>,
    /// Message deposits on that node are refused with this reason.
    refuse_deposit: HashMap<NodeId, ErrorReason>,
    /// `refuse_deposit` refuses receipts too.
    refuse_acks: bool,
    /// Message deposits expiring after this date are refused with
    /// `TooFarInFuture`.
    max_expiry: Option<u64>,
    /// Fetches from these nodes time out (on any session).
    fail_fetch: HashSet<NodeId>,
    /// Fetches naming one of these mailboxes time out.
    fail_fetch_mailboxes: HashSet<MailboxId>,
    /// Connections to these nodes are refused (the node answers).
    refuse_connect: HashSet<NodeId>,
    /// The dialer finds no address for these nodes.
    no_address: HashSet<NodeId>,
    /// Connections to these nodes never complete.
    hang_connect: HashSet<NodeId>,
    /// A `Ping` to that node returns this record (someone else's).
    ping_record: HashMap<NodeId, NodeRecord>,
    /// Proof work of a message deposit; beyond the budget: `PowBudget`.
    pow_cost: u64,
    /// The session to that node dies right after any fetch (the node cut
    /// it, or it went idle): later requests on it fail as unreachable.
    die_after_fetch: HashSet<NodeId>,
    /// Sessions that died, by connection number.
    dead: Mutex<HashSet<usize>>,
    /// Page size a fetch from that node ends with (the link's).
    page_after: HashMap<NodeId, u32>,
    /// Nodes whose fetches end with that page size confirmed by a page
    /// timeout at a low throughput.
    page_confirmed: HashSet<NodeId>,
    /// Page size each fetch started from.
    pages: Mutex<Vec<(NodeId, u32)>>,
    /// The moderation bulletin file that node serves.
    bulletins: HashMap<NodeId, Vec<u8>>,
    /// Answers to the requests for a relay list, in the order they are made
    /// whatever the node (those asked are drawn at random). `None`: never
    /// answered. Past the last one: nothing newer.
    relay_lists: Mutex<VecDeque<Option<ListReply>>>,
    /// Time each of these answers takes, in the same order; then none.
    list_delays: Mutex<VecDeque<Duration>>,
    /// Nodes that speak protocol 9: no relay lists.
    v9: HashSet<NodeId>,
    /// Nodes that do not announce wake support in their `Hello`.
    no_wake: HashSet<NodeId>,
    /// Subscriptions on that node are refused with this reason.
    refuse_subscribe: HashMap<NodeId, ErrorReason>,
    /// Cancels on that node are refused with this reason.
    refuse_unsubscribe: HashMap<NodeId, ErrorReason>,
    /// Cancels on these nodes fail: the session dies.
    fail_unsubscribe: HashSet<NodeId>,
    /// Cancels on these nodes never get an answer.
    hang_unsubscribe: HashSet<NodeId>,
    /// Slot deletions on these nodes never get an answer.
    hang_delete: HashSet<NodeId>,
    /// Time each subscription or cancel takes.
    wake_delay: Duration,
    /// The same on that node.
    wake_delay_on: HashMap<NodeId, Duration>,
    /// Time this device takes for the proof of work of a subscription.
    proof_delay: Duration,
    /// Time each connection takes.
    connect_delay: Duration,
    /// The same to that node.
    connect_delay_on: HashMap<NodeId, Duration>,
    /// Subscriptions and cancels go through a node's default request limit
    /// (50 at first, 20 more per second, 100 at most).
    wake_limit: bool,
    /// What is left of it on each node, and when that was.
    wake_tokens: Mutex<HashMap<NodeId, (f64, Instant)>>,
    /// Dials going on, and the most there were at once.
    dialling: Mutex<(usize, usize)>,
    /// Nodes that refuse a subscription with `MailboxFull` unless its owner
    /// proves it (`subscribe_owned`).
    full_unless_owned: HashSet<NodeId>,
    /// Nodes that speak protocol 2: no proved subscriptions.
    v2: HashSet<NodeId>,
    /// Nodes that speak protocol 3: expiries up to 25 h only. The others
    /// (but `v2`) speak protocol 4.
    v3: HashSet<NodeId>,
    /// Fetches honour `max_bytes`: the items beyond it are left out and the
    /// fetch stops with `FetchStop::ClientLimit`.
    honor_max_bytes: bool,
    /// Every fetch: node, `max_bytes` asked, bytes returned.
    fetch_bytes: Mutex<Vec<(NodeId, usize, usize)>>,
    /// Time each closing takes.
    close_delay: Duration,
    /// Nodes that speak protocol 5, with the report their `Info` returns.
    info: HashMap<NodeId, NodeInfoReport>,
    /// Round trip times a session to that node measured.
    rtt: HashMap<NodeId, Vec<Duration>>,
    calls: Mutex<Vec<Call>>,
    /// Every request and closing, by connection number.
    on_conn: Mutex<Vec<(usize, Call)>>,
    /// The slot parts each node holds, as written (one slot, one seq).
    slot_parts: Mutex<HashMap<NodeId, Vec<barking_proto::slot::SlotPart>>>,
}

type ListReply = Result<Option<Vec<u8>>, DialError>;

/// Counts a dial as going on until dropped (a cut dial never completes).
struct Dialling<'a>(&'a Mutex<(usize, usize)>);

impl<'a> Dialling<'a> {
    fn new(count: &'a Mutex<(usize, usize)>) -> Self {
        let mut c = count.lock().unwrap();
        c.0 += 1;
        c.1 = c.1.max(c.0);
        Dialling(count)
    }
}

impl Drop for Dialling<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().0 -= 1;
    }
}

/// A session of the test network: the node, and the connection's number.
struct Conn {
    id: NodeId,
    n: usize,
    /// The address dialled: what the node is seen answering on.
    addr: Option<SocketAddr>,
    /// Round trip times of the wake requests, without their proofs of work.
    rtt: Vec<Duration>,
}

impl Net {
    fn log(&self, c: Call) {
        self.calls.lock().unwrap().push(c);
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    /// Notes `c` as made on the connection numbered `n`.
    fn log_on(&self, n: usize, c: Call) {
        self.on_conn.lock().unwrap().push((n, c));
    }

    fn on_conn(&self) -> Vec<(usize, Call)> {
        self.on_conn.lock().unwrap().clone()
    }

    async fn wake_time(&self, conn: &mut Conn) {
        let delay = self.wake_delay_on.get(&conn.id).unwrap_or(&self.wake_delay);
        tokio::time::sleep(*delay).await;
        conn.rtt.push(*delay);
    }

    /// What a subscription's proof counts: never nothing, as in the client
    /// (`Session::prove`).
    fn proof_cost(&self) -> u64 {
        self.pow_cost.max(1)
    }

    /// One more wake request on `id`: false when it is over its limit.
    fn wake_admitted(&self, id: NodeId) -> bool {
        if !self.wake_limit {
            return true;
        }
        let now = Instant::now();
        let mut tokens = self.wake_tokens.lock().unwrap();
        let (left, at) = tokens.entry(id).or_insert((50.0, now));
        *left = (*left + 20.0 * (now - *at).as_secs_f64()).min(100.0);
        *at = now;
        let admitted = *left >= 1.0;
        if admitted {
            *left -= 1.0;
        }
        admitted
    }

    fn up(&self, id: &NodeId) -> bool {
        self.records.contains_key(id) && !self.down.contains(id)
    }
}

impl Dialer for Net {
    fn ping(
        &self,
        id: NodeId,
        _addrs: &[SocketAddr],
    ) -> impl Future<Output = Result<NodeRecord, DialError>> + Send {
        self.log(Call::Ping(id));
        let r = match self.records.get(&id) {
            Some(r) if self.up(&id) => Ok(self.ping_record.get(&id).unwrap_or(r).clone()),
            _ => Err(DialError::Unreachable),
        };
        let hang = self.hang.contains(&id);
        let delay = self.ping_delay.get(&id).copied().unwrap_or_default();
        async move {
            if hang {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(delay).await;
            r
        }
    }

    fn find_node(
        &self,
        id: NodeId,
        _addrs: &[SocketAddr],
        target: [u8; 32],
    ) -> impl Future<Output = Result<Vec<NodeRecord>, DialError>> + Send {
        self.log(Call::Find(id, target));
        let r = if !self.up(&id) {
            Err(DialError::Unreachable)
        } else if self.refuse_finds {
            Err(DialError::Refused(ErrorReason::RateLimited))
        } else {
            Ok(Vec::new())
        };
        let hang = self.hang.contains(&id);
        let delay = self.find_delay;
        async move {
            if hang {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(delay).await;
            r
        }
    }
}

impl Connector for Net {
    type Conn = Conn;

    async fn connect(&self, id: NodeId, addrs: &[SocketAddr]) -> Result<Conn, DialError> {
        let n = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(Call::Connect(id));
            calls.len()
        };
        if self.hang_connect.contains(&id) {
            let _dial = Dialling::new(&self.dialling);
            std::future::pending::<()>().await;
        }
        let delay = self.connect_delay_on.get(&id);
        tokio::time::sleep(*delay.unwrap_or(&self.connect_delay)).await;
        if self.no_address.contains(&id) {
            Err(DialError::NoAddress)
        } else if self.refuse_connect.contains(&id) {
            Err(DialError::Refused(ErrorReason::NodeFull))
        } else if self.up(&id) {
            Ok(Conn {
                id,
                n,
                addr: addrs.first().copied(),
                rtt: Vec::new(),
            })
        } else {
            Err(DialError::Unreachable)
        }
    }

    async fn close(&self, conn: Conn) {
        tokio::time::sleep(self.close_delay).await;
        self.log(Call::Close(conn.id));
        self.log_on(conn.n, Call::Close(conn.id));
    }

    fn remote_addr(&self, conn: &Conn) -> Option<SocketAddr> {
        conn.addr
    }

    fn rtt_samples(&self, conn: &Conn) -> Vec<Duration> {
        self.rtt.get(&conn.id).unwrap_or(&conn.rtt).clone()
    }

    fn info_supported(&self, conn: &Conn) -> bool {
        self.info.contains_key(&conn.id)
    }

    async fn info(
        &self,
        conn: &mut Conn,
        relay: Option<NodeId>,
    ) -> Result<Option<NodeInfoReport>, DialError> {
        self.log(Call::Info(conn.id, relay));
        self.log_on(conn.n, Call::Info(conn.id, relay));
        Ok(self.info.get(&conn.id).cloned())
    }

    async fn bulletin(&self, conn: &mut Conn, _have: u64) -> Result<Option<Vec<u8>>, DialError> {
        self.log(Call::Bulletin(conn.id));
        self.log_on(conn.n, Call::Bulletin(conn.id));
        Ok(self.bulletins.get(&conn.id).cloned())
    }

    fn relay_list_supported(&self, conn: &Conn) -> bool {
        !self.v9.contains(&conn.id)
    }

    async fn relay_list(&self, conn: &mut Conn, signer: SignerId, have: u64) -> ListReply {
        self.log(Call::RelayList(conn.id, signer, have));
        self.log_on(conn.n, Call::RelayList(conn.id, signer, have));
        let reply = self.relay_lists.lock().unwrap().pop_front();
        let delay = self.list_delays.lock().unwrap().pop_front();
        tokio::time::sleep(delay.unwrap_or_default()).await;
        match reply {
            Some(Some(reply)) => reply,
            Some(None) => std::future::pending().await,
            None => Ok(None),
        }
    }
}

impl Net {
    fn dead(&self, conn: &Conn) -> bool {
        self.dead.lock().unwrap().contains(&conn.n)
    }
}

impl Fetcher for Net {
    async fn fetch(
        &self,
        session: &mut Conn,
        mailboxes: &[MailboxId],
        resume: &mut FetchResume,
        _max_bytes: usize,
        _slice: Duration,
        page: &mut LinkPage,
    ) -> Result<FetchReply, DialError> {
        self.pages.lock().unwrap().push((session.id, page.bytes));
        if let Some(&p) = self.page_after.get(&session.id) {
            page.bytes = p;
        }
        page.confirmed = self.page_confirmed.contains(&session.id);
        let positioned: Vec<MailboxId> = mailboxes
            .iter()
            .filter(|m| resume.seen.get(&m.0).is_some_and(|s| *s > 0))
            .copied()
            .collect();
        let conn = &session.id;
        self.log(Call::Fetch(*conn, mailboxes.to_vec(), positioned.clone()));
        self.log_on(
            session.n,
            Call::Fetch(*conn, mailboxes.to_vec(), positioned.clone()),
        );
        if self.dead(session) {
            return Err(DialError::Unreachable);
        }
        if self.fail_fetch.contains(conn)
            || mailboxes
                .iter()
                .any(|m| self.fail_fetch_mailboxes.contains(m))
        {
            return Err(DialError::Timeout);
        }
        if self.die_after_fetch.contains(conn) {
            self.dead.lock().unwrap().insert(session.n);
        }
        let reread_delay = match mailboxes {
            [m] if positioned.is_empty() => self.reread_delay.get(m).copied(),
            _ => None,
        };
        tokio::time::sleep(reread_delay.unwrap_or(self.fetch_delay)).await;
        if self.rate_limit_fetch.contains(conn) {
            return Ok(FetchReply::RateLimited);
        }
        if self.position > 0 {
            for m in mailboxes {
                resume.seen.insert(m.0, self.position);
            }
        }
        let reread = match mailboxes {
            [m] if !positioned.contains(m) => self.cut_reread.get(m).copied(),
            _ => None,
        };
        let stop = self
            .truncate
            .get(conn)
            .copied()
            .or_else(|| {
                mailboxes
                    .iter()
                    .find_map(|m| self.truncate_mailbox.get(m).copied())
            })
            .or(reread)
            .unwrap_or(FetchStop::Complete);
        let mut items = self.items.get(conn).cloned().unwrap_or_default();
        for m in mailboxes {
            items.extend(self.mailbox_items.get(m).cloned().unwrap_or_default());
            items.extend(
                self.node_mailbox_items
                    .get(&(*conn, *m))
                    .cloned()
                    .unwrap_or_default(),
            );
        }
        if let [m] = mailboxes
            && positioned.is_empty()
        {
            items.extend(self.reread_items.get(m).cloned().unwrap_or_default());
        }
        let mut stop = stop;
        if self.honor_max_bytes {
            let mut total = 0usize;
            let all = items.len();
            items.retain(|i| {
                total += i.len();
                total <= _max_bytes
            });
            if items.len() < all && stop == FetchStop::Complete {
                stop = FetchStop::ClientLimit;
            }
        }
        let bytes = items.iter().map(Vec::len).sum();
        self.fetch_bytes
            .lock()
            .unwrap()
            .push((*conn, _max_bytes, bytes));
        Ok(FetchReply::Items { items, stop })
    }
}

impl Depositor for Net {
    fn max_expiry_secs(&self, conn: &Conn) -> u64 {
        let version = if self.v2.contains(&conn.id) {
            2
        } else if self.v3.contains(&conn.id) {
            3
        } else {
            4
        };
        barking_proto::max_expiry_secs(version)
    }

    async fn issue(
        &self,
        _session: &mut Conn,
        _gate: NodeId,
        _sealed: &[u8],
        _pow_left: u64,
    ) -> IssueReply {
        IssueReply {
            outcome: Ok(IssueOutcome::Answered(Err(ErrorReason::Unsupported))),
            pow_spent: 0,
        }
    }

    async fn deposit(
        &self,
        session: &mut Conn,
        packet: &[u8],
        _admission: Option<&barking_proto::admission::AdmissionProof>,
        pow_left: u64,
    ) -> DepositReply {
        let conn = &session.id;
        let n = {
            let mut calls = self.calls.lock().unwrap();
            let n = calls
                .iter()
                .filter(|c| matches!(c, Call::Deposit(..)))
                .count();
            calls.push(Call::Deposit(*conn, content_hash(packet)));
            self.log_on(session.n, Call::Deposit(*conn, content_hash(packet)));
            n
        };
        if self.dead(session) {
            return DepositReply {
                outcome: Err(DialError::Unreachable),
                pow_spent: 0,
            };
        }
        if self.stall_deposit_from.is_some_and(|from| n >= from) {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(self.deposit_delay).await;
        let message = Packet::decode(packet).is_ok_and(|p| p.kind == Kind::Message);
        if message {
            tokio::time::sleep(self.message_delay).await;
        }
        if message && self.pow_cost > pow_left {
            return DepositReply {
                outcome: Ok(DepositOutcome::PowBudget),
                pow_spent: 0,
            };
        }
        let too_far = message
            && self.max_expiry.is_some_and(|max| {
                Packet::decode(packet).is_ok_and(|p| u64::from(p.expires_at) > max)
            });
        let result = match self.refuse_deposit.get(conn) {
            _ if too_far => Err(ErrorReason::TooFarInFuture),
            Some(reason) if message || self.refuse_acks => Err(*reason),
            _ => Ok(()),
        };
        DepositReply {
            outcome: Ok(DepositOutcome::Answered(result)),
            pow_spent: if message { self.pow_cost } else { 0 },
        }
    }
}

impl Slotter for Net {
    async fn put_slot(
        &self,
        conn: &mut Conn,
        req: barking_proto::slot::PutSlot,
    ) -> Result<Result<(), ErrorReason>, DialError> {
        self.log(Call::PutSlot(conn.id));
        self.log_on(conn.n, Call::PutSlot(conn.id));
        let mut all = self.slot_parts.lock().unwrap();
        let parts = all.entry(conn.id).or_default();
        parts.retain(|p| p.seq == req.seq && p.part != req.part);
        parts.push(barking_proto::slot::SlotPart {
            seq: req.seq,
            part: req.part,
            parts: req.parts,
            data: req.data,
            stored_at: NOW,
            sig: req.sig,
        });
        parts.sort_by_key(|p| p.part);
        Ok(Ok(()))
    }

    async fn get_slot(
        &self,
        conn: &mut Conn,
        _slot: [u8; 32],
        part: u16,
    ) -> Result<barking_proto::slot::SlotRead, DialError> {
        self.log(Call::GetSlot(conn.id));
        self.log_on(conn.n, Call::GetSlot(conn.id));
        let all = self.slot_parts.lock().unwrap();
        Ok(all
            .get(&conn.id)
            .and_then(|parts| parts.iter().find(|p| p.part == part))
            .map_or(barking_proto::slot::SlotRead::NotFound, |p| {
                barking_proto::slot::SlotRead::Part(p.clone())
            }))
    }

    async fn delete_slot(
        &self,
        conn: &mut Conn,
        _del: &barking_core::core::SlotDelete,
    ) -> Result<Result<(), ErrorReason>, DialError> {
        self.log(Call::DeleteSlot(conn.id));
        if self.hang_delete.contains(&conn.id) {
            std::future::pending::<()>().await;
        }
        Ok(Ok(()))
    }
}

impl Subscriber for Net {
    fn wake_supported(&self, conn: &Conn) -> bool {
        !self.no_wake.contains(&conn.id)
    }

    async fn subscribe(
        &self,
        conn: &mut Conn,
        sub: &Subscription,
        pow_left: u64,
    ) -> SubscribeReply {
        self.log(Call::Subscribe(conn.id, sub.mailbox, sub.kind));
        self.log_on(conn.n, Call::Subscribe(conn.id, sub.mailbox, sub.kind));
        tokio::time::sleep(self.proof_delay).await;
        self.wake_time(conn).await;
        if self.dead(conn) {
            return SubscribeReply {
                outcome: Err(DialError::Unreachable),
                pow_spent: 0,
            };
        }
        if self.pow_cost > pow_left {
            return SubscribeReply {
                outcome: Ok(DepositOutcome::PowBudget),
                pow_spent: 0,
            };
        }
        let result = if !self.wake_admitted(conn.id) {
            Err(ErrorReason::RateLimited)
        } else if self.full_unless_owned.contains(&conn.id) {
            Err(ErrorReason::MailboxFull)
        } else {
            self.refuse_subscribe
                .get(&conn.id)
                .map_or(Ok(()), |reason| Err(*reason))
        };
        SubscribeReply {
            outcome: Ok(DepositOutcome::Answered(result)),
            pow_spent: self.proof_cost(),
        }
    }

    fn owner_proof_supported(&self, conn: &Conn) -> bool {
        !self.v2.contains(&conn.id)
    }

    async fn subscribe_owned(
        &self,
        conn: &mut Conn,
        sub: &Subscription,
        owner: &OwnerProof,
        pow_left: u64,
    ) -> SubscribeReply {
        self.log(Call::SubscribeOwned(conn.id, sub.mailbox));
        self.log_on(conn.n, Call::SubscribeOwned(conn.id, sub.mailbox));
        assert!(barking_proto::push::verify_owner(sub, owner), "bad proof");
        if self.dead(conn) {
            return SubscribeReply {
                outcome: Err(DialError::Unreachable),
                pow_spent: 0,
            };
        }
        if self.pow_cost > pow_left {
            return SubscribeReply {
                outcome: Ok(DepositOutcome::PowBudget),
                pow_spent: 0,
            };
        }
        let result = self
            .refuse_subscribe
            .get(&conn.id)
            .map_or(Ok(()), |reason| Err(*reason));
        SubscribeReply {
            outcome: Ok(DepositOutcome::Answered(result)),
            pow_spent: self.proof_cost(),
        }
    }

    async fn unsubscribe(
        &self,
        conn: &mut Conn,
        mailbox: MailboxId,
        _cancel_secret: [u8; 32],
    ) -> Result<(), DialError> {
        self.log(Call::Unsubscribe(conn.id, mailbox));
        self.log_on(conn.n, Call::Unsubscribe(conn.id, mailbox));
        self.wake_time(conn).await;
        if self.hang_unsubscribe.contains(&conn.id) {
            std::future::pending::<()>().await;
        }
        if self.dead(conn) || self.fail_unsubscribe.contains(&conn.id) {
            return Err(DialError::Unreachable);
        }
        if let Some(reason) = self.refuse_unsubscribe.get(&conn.id) {
            return Err(DialError::Refused(*reason));
        }
        if !self.wake_admitted(conn.id) {
            return Err(DialError::Refused(ErrorReason::RateLimited));
        }
        Ok(())
    }
}

/// Bob's core, whose saved view holds the 11 test nodes, all confirmed,
/// and the network that serves them.
fn setup() -> (TempDir, Core, Net) {
    let (dir, mut core) = subject(NOW);
    let net = setup_with(&mut core);
    (dir, core, net)
}

/// Saves the 11 test nodes, all confirmed, as `core`'s view, and returns
/// the network that serves them.
fn setup_with(core: &mut Core) -> Net {
    let mut state = NetState::new(true);
    let mut net = Net::default();
    for n in 0..NODES {
        let r = record(n, NOW);
        state.view.insert(r.clone(), NOW);
        state.view.confirm(&id_of(n), NOW);
        net.records.insert(id_of(n), r);
    }
    state.save(core).unwrap();
    net
}

fn all_nodes(net: &Net, stop: FetchStop) -> HashMap<NodeId, FetchStop> {
    net.records.keys().map(|k| (*k, stop)).collect()
}

fn opts() -> SyncOptions {
    SyncOptions {
        deadline: SYNC_DEADLINE,
        pow_budget: SYNC_POW_BUDGET,
        manual_nodes: Vec::new(),
        builtin: Vec::new(),
        allow_private: true,
        now: Some(NOW),
        push: None,
        signer_keys: Vec::new(),
        after_silence: AfterSilence::default(),
    }
}

fn load(core: &mut Core) -> NetState {
    NetState::load(core, NOW, true).unwrap()
}

fn fetches_of(calls: &[Call], group: &[MailboxId]) -> Vec<(usize, NodeId, Vec<MailboxId>)> {
    calls
        .iter()
        .enumerate()
        .filter_map(|(i, c)| match c {
            Call::Fetch(n, mbs, _) if mbs.iter().all(|m| group.contains(m)) => {
                Some((i, *n, mbs.clone()))
            }
            _ => None,
        })
        .collect()
}

/// My rescue device's introduction mailboxes watched at `NOW`.
fn rescue_of(core: &Core) -> HashSet<MailboxId> {
    core.watched_rescue_mailboxes(NOW)
        .into_iter()
        .map(|(m, _)| m)
        .collect()
}

/// This device's own introduction mailboxes watched at `NOW` (my rescue
/// device's left out: fetched in a stage of their own, M5).
fn own_intro(core: &Core) -> Vec<MailboxId> {
    let rescue = rescue_of(core);
    core.watched_mailbox_groups(NOW)
        .unwrap()
        .intro
        .into_iter()
        .filter(|m| !rescue.contains(m))
        .collect()
}

/// The closings at the end of the sync: those of my rescue device's
/// fetches (each closes its own session at once, M5) left out.
fn end_closes(calls: &[Call], rescue: &HashSet<MailboxId>) -> Vec<usize> {
    positions_of(calls, |c| matches!(c, Call::Close(..)))
        .into_iter()
        .filter(|&i| {
            !(i > 0
                && matches!(&calls[i - 1], Call::Fetch(_, mbs, _)
                    if mbs.iter().all(|m| rescue.contains(m))))
        })
        .collect()
}

fn positions_of(calls: &[Call], pred: impl Fn(&Call) -> bool) -> Vec<usize> {
    calls
        .iter()
        .enumerate()
        .filter(|(_, c)| pred(c))
        .map(|(i, _)| i)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn sync_order_sessions_then_deposits_then_intro_then_maintenance() {
    let (_dir, mut core, net) = setup();
    let groups = core.watched_mailbox_groups(NOW).unwrap();
    assert!(!groups.sessions.is_empty() && !groups.intro.is_empty());
    let report = sync(&mut core, &net, opts()).await;
    let calls = net.calls();

    let sessions = fetches_of(&calls, &groups.sessions);
    let intro = fetches_of(&calls, &own_intro(&core));
    let rescue: Vec<MailboxId> = rescue_of(&core).into_iter().collect();
    let rescued = fetches_of(&calls, &rescue);
    let deposits = positions_of(&calls, |c| matches!(c, Call::Deposit(..)));
    let finds = positions_of(&calls, |c| matches!(c, Call::Find(..)));
    assert!(!sessions.is_empty() && !intro.is_empty() && !rescued.is_empty());
    assert!(!deposits.is_empty() && !finds.is_empty());
    assert!(sessions.last().unwrap().0 < deposits[0]);
    assert!(deposits.last().unwrap() < &intro[0].0);
    assert!(intro.last().unwrap().0 < finds[0]);
    // My rescue device's at a random point, before the maintenance.
    assert!(rescued.last().unwrap().0 < finds[0]);

    // The receipt, one first copy, then two more copies.
    assert_eq!(report.acks_deposited, 1);
    assert_eq!(report.first_copies, 1);
    assert_eq!(report.extra_copies, 2);
    assert!(report.network_up && report.polled_all_sessions && report.maintenance_done);
    assert_eq!(report.view_size, NODES);
    // Connections are closed at the end.
    assert!(matches!(calls.last(), Some(Call::Close(_))));
}

/// A tight deadline: the first copy still leaves before anything else,
/// and the message deposits stop at `INTRO_RESERVE`'s cutoff (a quarter of
/// this sync), so the introductions are still read, before any lookup.
#[tokio::test(start_paused = true)]
async fn first_copy_then_introductions_under_tight_deadline() {
    let (_dir, mut core, mut net) = setup();
    net.message_delay = Duration::from_secs(1);
    let intro = own_intro(&core);
    let report = sync(
        &mut core,
        &net,
        SyncOptions {
            deadline: Duration::from_millis(2500),
            ..opts()
        },
    )
    .await;
    let calls = net.calls();
    assert_eq!(report.acks_deposited, 1);
    assert_eq!(report.first_copies, 1);
    // The first extra copy was cut at 1.875 s.
    assert_eq!(report.extra_copies, 0);
    let fetched = fetches_of(&calls, &intro);
    assert!(!fetched.is_empty());
    let deposits = positions_of(&calls, |c| matches!(c, Call::Deposit(..)));
    assert!(deposits.last().unwrap() < &fetched[0].0);
    let finds = positions_of(&calls, |c| matches!(c, Call::Find(..)));
    assert!(finds.iter().all(|&f| f > fetched.last().unwrap().0));
}

/// A proof of work longer than the sync (the app's 8 s) stops early
/// enough for the introductions: a receipt waiting there, that of an
/// invite I sent, is read in this sync. The proof goes on in the next
/// one (barking-proto keeps its progress), the receipts leave at once.
#[tokio::test(start_paused = true)]
async fn long_proof_leaves_time_for_the_introductions() {
    let (_dir, mut core, mut net) = setup();
    net.message_delay = Duration::from_secs(60);
    let intro = own_intro(&core);
    let started = tokio::time::Instant::now();
    let report = sync(
        &mut core,
        &net,
        SyncOptions {
            deadline: Duration::from_secs(8),
            ..opts()
        },
    )
    .await;
    let calls = net.calls();
    assert_eq!(report.acks_deposited, 1);
    assert_eq!(report.first_copies, 0);
    let fetched = fetches_of(&calls, &intro);
    assert!(!fetched.is_empty(), "no introduction fetched");
    let deposits = positions_of(&calls, |c| matches!(c, Call::Deposit(..)));
    assert!(deposits.last().unwrap() < &fetched[0].0);
    assert!(started.elapsed() <= Duration::from_secs(8) + CLOSE_TIMEOUT);
}

/// Cross-checks already done for `mailboxes` on every node: the sync only
/// makes its primary rounds.
fn no_crosschecks(core: &mut Core, mailboxes: &[MailboxId]) {
    let mut state = load(core);
    for n in 0..NODES {
        for m in mailboxes {
            state.note_crosscheck(&id_of(n), m, NOW);
        }
    }
    state.save(core).unwrap();
}

#[tokio::test(start_paused = true)]
async fn fetch_groups_mailboxes_by_best_responsible() {
    let (_dir, mut core, net) = setup();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    // The second closest node of the first mailbox scores higher than the
    // closest: it becomes the best responsible.
    let mut state = load(&mut core);
    let r = state.view.responsibles_by_score(&sessions[0], NOW);
    state.view.entries.get_mut(&r[1]).unwrap().score = Score::new(0.9);
    state.save(&mut core).unwrap();
    let mut expected: BTreeMap<[u8; 32], BTreeSet<[u8; 16]>> = BTreeMap::new();
    for m in &sessions {
        let best = state.view.responsibles_by_score(m, NOW)[0];
        expected.entry(best.0).or_default().insert(m.0);
    }
    assert!(expected[&r[1].0].contains(&sessions[0].0));
    no_crosschecks(&mut core, &sessions);

    sync(&mut core, &net, opts()).await;
    let mut actual: BTreeMap<[u8; 32], BTreeSet<[u8; 16]>> = BTreeMap::new();
    for (_, node, mbs) in fetches_of(&net.calls(), &sessions) {
        let set = actual.entry(node.0).or_default();
        for m in mbs {
            assert!(set.insert(m.0), "mailbox fetched twice from one node");
        }
    }
    assert_eq!(actual, expected);
}

#[tokio::test(start_paused = true)]
async fn second_responsible_on_failure_or_truncation() {
    let (_dir, mut core, mut net) = setup();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let m = sessions[0];
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    // Best responsible unreachable, the second truncates: the third serves.
    net.down.insert(r[0]);
    net.truncate.insert(r[1], FetchStop::Connection);
    no_crosschecks(&mut core, &sessions);
    let report = sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    let served: Vec<NodeId> = fetches_of(&calls, &sessions)
        .into_iter()
        .filter(|(_, _, mbs)| mbs.contains(&m))
        .map(|(_, n, _)| n)
        .collect();
    assert_eq!(served, vec![r[1], r[2]]);
    assert!(calls.contains(&Call::Connect(r[0])));
    assert!(report.polled_all_sessions);
    // The unreachable node lost score (another node answered).
    let state = load(&mut core);
    assert!(state.view.get(&r[0]).unwrap().score.value() < 0.5);
}

#[tokio::test(start_paused = true)]
async fn crosscheck_reads_another_responsible_every_six_hours() {
    let (_dir, mut core, mut net) = setup();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let m = sessions[0];
    let mut state = load(&mut core);
    let r = state.view.responsibles_by_score(&m, NOW);
    // The best responsible stays best through the three syncs.
    state.view.entries.get_mut(&r[0]).unwrap().score = Score::new(0.9);
    state.save(&mut core).unwrap();
    // Only the second responsible holds the item: the best one answers
    // empty, as a node that keeps nothing would.
    let (item, _) = message(&mut core);
    net.items.insert(r[1], vec![item]);
    let report = sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    assert_eq!(fetches_for(&calls, r[0], m).len(), 1);
    assert_eq!(fetches_for(&calls, r[1], m).len(), 1);
    // After every primary fetch (the first fetch of each session mailbox;
    // the cross-checks of the other mailboxes come after them too), items
    // processed as usual.
    let fetches = fetches_of(&calls, &sessions);
    let last_primary = sessions
        .iter()
        .map(|s| {
            fetches
                .iter()
                .find(|(_, _, mbs)| mbs.contains(s))
                .unwrap()
                .0
        })
        .max()
        .unwrap();
    let crosscheck = fetches_of(&calls, &sessions)
        .into_iter()
        .find(|(_, n, mbs)| *n == r[1] && mbs.contains(&m))
        .unwrap()
        .0;
    assert!(crosscheck > last_primary);
    assert!(report.items_received >= 1);
    assert!(report.polled_all_sessions);

    // Not again within six hours.
    let seen = net.calls().len();
    let at = |t: u64| SyncOptions {
        now: Some(t),
        ..opts()
    };
    sync(&mut core, &net, at(NOW + 3600)).await;
    assert_eq!(fetches_for(&net.calls()[seen..], r[0], m).len(), 1);
    assert!(fetches_for(&net.calls()[seen..], r[1], m).is_empty());
    let seen = net.calls().len();
    sync(&mut core, &net, at(NOW + CROSSCHECK_EVERY_SECS + 3600)).await;
    assert_eq!(fetches_for(&net.calls()[seen..], r[1], m).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn three_failed_dials_end_the_sync_as_network_down() {
    let (_dir, mut core, mut net) = setup();
    net.down = net.records.keys().copied().collect();
    let before = load(&mut core);
    let report = sync(&mut core, &net, opts()).await;
    assert!(!report.network_up && !report.maintenance_done);
    let dials = net
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::Connect(_) | Call::Ping(_) | Call::Find(..)))
        .count();
    assert_eq!(dials, DOWN_AFTER_FAILURES as usize, "{:?}", net.calls());
    let after = load(&mut core);
    for (id, e) in after.view.entries() {
        assert_eq!(e.score, before.view.get(id).unwrap().score);
    }
}

/// Nodes dialled by `calls`, in order.
fn connects(calls: &[Call]) -> Vec<NodeId> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::Connect(n) => Some(*n),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn first_three_dead_then_live_manual_node_keeps_the_sync_going() {
    let (_dir, mut core, mut net) = setup();
    // The three nodes this sync dials first, found by a dry run on the
    // same state.
    let saved = core
        .transport_state(crate::state::STATE_KEY)
        .unwrap()
        .unwrap();
    sync(&mut core, &net, opts()).await;
    let first: Vec<NodeId> = connects(&net.calls()).into_iter().take(3).collect();
    assert_eq!(first.len(), 3);
    core.set_transport_state(crate::state::STATE_KEY, &saved)
        .unwrap();
    net.calls.lock().unwrap().clear();
    net.down = first.iter().copied().collect();
    // A live node added by hand, not among the first dialled.
    let manual = (0..NODES)
        .map(id_of)
        .find(|id| !first.contains(id))
        .unwrap();
    let addr = net.records[&manual].addrs()[0];
    let report = sync(
        &mut core,
        &net,
        SyncOptions {
            manual_nodes: vec![(manual, addr)],
            ..opts()
        },
    )
    .await;
    assert_eq!(
        connects(&net.calls())[..4],
        [first[0], first[1], first[2], manual]
    );
    assert!(report.network_up, "{report:?}");
    assert!(
        report.acks_deposited + report.first_copies > 0,
        "{report:?}"
    );
    // The dead nodes were demoted.
    for id in &first {
        assert!(score_of(&mut core, id) < 0.5);
    }
}

#[tokio::test(start_paused = true)]
async fn after_a_down_sync_other_nodes_are_dialled_first() {
    let (_dir, mut core, mut net) = setup();
    net.down = net.records.keys().copied().collect();
    let report = sync(&mut core, &net, opts()).await;
    assert!(!report.network_up);
    let dead: Vec<NodeId> = connects(&net.calls());
    assert_eq!(dead.len(), DOWN_AFTER_FAILURES as usize);
    let state = load(&mut core);
    for id in &dead {
        assert!(state.down_failed.contains_key(id));
    }
    // Remembered 24 hours at most.
    let later =
        NetState::load(&mut core, NOW + crate::state::DOWN_FAILED_SECS + 3600, true).unwrap();
    assert!(later.down_failed.is_empty());
    // Back up: the next sync starts with other nodes.
    net.down.clear();
    net.calls.lock().unwrap().clear();
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.network_up);
    let next: Vec<NodeId> = connects(&net.calls()).into_iter().take(3).collect();
    assert!(
        next.iter().all(|id| !dead.contains(id)),
        "{next:?} {dead:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn state_saved_after_each_response() {
    let (_dir, mut core, mut net) = setup();
    net.position = 7;
    net.stall_deposit_from = Some(1);
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let cut = tokio::time::timeout(Duration::from_secs(60), sync(&mut core, &net, opts())).await;
    assert!(
        cut.is_err(),
        "the sync is cut in the middle of the deposits"
    );
    let calls = net.calls();
    let state = load(&mut core);
    let fetched = fetches_of(&calls, &sessions);
    assert!(!fetched.is_empty());
    for (_, node, mbs) in fetched {
        for m in mbs {
            assert_eq!(state.positions.get(&(node, m)), Some(&7));
        }
    }
    let deposits: Vec<(NodeId, [u8; 32])> = calls
        .iter()
        .filter_map(|c| match c {
            Call::Deposit(n, h) => Some((*n, *h)),
            _ => None,
        })
        .collect();
    assert_eq!(deposits.len(), 2);
    assert_eq!(state.ledger.holders(&deposits[0].1), vec![deposits[0].0]);
    assert!(state.ledger.holders(&deposits[1].1).is_empty());
}

#[tokio::test(start_paused = true)]
async fn mark_polled_only_when_all_sessions_polled() {
    let (_dir, mut core, mut net) = setup();
    core.mark_polled(NOW - 5 * DAY).unwrap();
    let before = Some(day_of(NOW - 5 * DAY));
    // Every node truncates: no session mailbox is fetched in full.
    net.truncate = all_nodes(&net, FetchStop::Connection);
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.network_up && !report.polled_all_sessions);
    assert_eq!(core.last_polled_day().unwrap(), before);

    net.truncate.clear();
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.polled_all_sessions);
    assert_eq!(core.last_polled_day().unwrap(), Some(day_of(NOW)));
}

#[tokio::test(start_paused = true)]
async fn unreadable_watch_list_aborts_without_mark_polled() {
    use barking_core::store::{Queries, Store};
    let (dir, mut core, net) = setup();
    core.mark_polled(NOW - 5 * DAY).unwrap();
    let before = Some(day_of(NOW - 5 * DAY));
    let raw = Store::open(&dir.path().join("bob.db"), &[2; 32]).unwrap();
    raw.conn()
        .execute_batch("ALTER TABLE sessions RENAME TO sessions_gone;")
        .unwrap();
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.error.is_some());
    assert!(!report.polled_all_sessions);
    assert!(!net.calls().iter().any(|c| matches!(c, Call::Fetch(..))));
    // The poll date did not move.
    raw.conn()
        .execute_batch("ALTER TABLE sessions_gone RENAME TO sessions;")
        .unwrap();
    assert_eq!(core.last_polled_day().unwrap(), before);
}

#[tokio::test(start_paused = true)]
async fn no_node_answers_reports_network_down_and_keeps_outbox() {
    let (_dir, mut core, mut net) = setup();
    net.down = net.records.keys().copied().collect();
    let outbox = core.pending_outbox(NOW).unwrap();
    let before = load(&mut core);
    let report = sync(&mut core, &net, opts()).await;
    assert!(!report.network_up);
    assert!(!report.polled_all_sessions);
    assert_eq!(report.first_copies + report.acks_deposited, 0);
    assert!(report.avoided.is_empty());
    assert_eq!(core.pending_outbox(NOW).unwrap(), outbox);
    // Nobody answered: the client's connection is at fault, no score drops.
    let after = load(&mut core);
    for (id, e) in after.view.entries() {
        assert_eq!(e.score, before.view.get(id).unwrap().score);
    }
    assert!(after.unaudited.is_empty());
    assert_eq!(after.ledger, before.ledger);
}

#[tokio::test(start_paused = true)]
async fn never_completing_node_fails_after_three_syncs() {
    let (_dir, mut core, mut net) = setup();
    net.refuse_finds = true;
    net.truncate = all_nodes(&net, FetchStop::Connection);
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let node = load(&mut core)
        .view
        .responsibles_by_score(&sessions[0], NOW)[0];
    // Whether a queued packet's mailbox falls on this node is chance: a
    // refused deposit scores nothing, so only the fetches count.
    net.refuse_deposit.insert(node, ErrorReason::Malformed);
    net.refuse_acks = true;
    let mut scores = vec![load(&mut core).view.get(&node).unwrap().score.value()];
    for _ in 0..3 {
        sync(&mut core, &net, opts()).await;
        scores.push(load(&mut core).view.get(&node).unwrap().score.value());
    }
    assert_eq!(load(&mut core).unaudited.get(&node), Some(&UNAUDITED_SYNCS));
    let deltas: Vec<f32> = scores.windows(2).map(|w| w[1] - w[0]).collect();
    // Same successes each sync; the third one adds a failure.
    assert!((deltas[0] - deltas[1]).abs() < 1e-4, "{deltas:?}");
    assert!(deltas[2] < deltas[1] - 0.05, "{deltas:?}");
}

// --- Audit, score and deposit wiring ---------------------------------------

/// Bob's queued message and its mailbox.
fn message(core: &mut Core) -> (Vec<u8>, MailboxId) {
    let bytes = core
        .pending_outbox(NOW)
        .unwrap()
        .into_iter()
        .find(|b| Packet::decode(b).unwrap().kind == Kind::Message)
        .unwrap();
    let mailbox = Packet::decode(&bytes).unwrap().mailbox;
    (bytes, mailbox)
}

/// `node` accepted the message earlier.
fn accepted_by(core: &mut Core, node: NodeId, bytes: &[u8]) {
    let mut state = load(core);
    plan::record_outcome(
        &mut state.ledger,
        content_hash(bytes),
        node,
        &Ok(()),
        NOW - 7 * 3600,
    );
    state.save(core).unwrap();
}

fn score_of(core: &mut Core, id: &NodeId) -> f32 {
    load(core).view.get(id).unwrap().score.value()
}

fn holders(core: &mut Core, bytes: &[u8]) -> Vec<NodeId> {
    load(core).ledger.holders(&content_hash(bytes))
}

/// Fetch calls to `node` asking for `m`, with whether `m` was positioned.
fn fetches_for(calls: &[Call], node: NodeId, m: MailboxId) -> Vec<bool> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::Fetch(n, mbs, positioned) if *n == node && mbs.contains(&m) => {
                Some(positioned.contains(&m))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn complete_from_start_fetch_missing_accepted_message_is_lost() {
    let (_dir, mut core, mut net) = setup();
    // Lookup answers would add successes on top of the loss.
    net.refuse_finds = true;
    let (bytes, m) = message(&mut core);
    let x = load(&mut core).view.responsibles_by_score(&m, NOW)[0];
    accepted_by(&mut core, x, &bytes);
    sync(&mut core, &net, opts()).await;
    assert_eq!(fetches_for(&net.calls(), x, m), vec![false]);
    assert!(!holders(&mut core, &bytes).contains(&x));
    assert!(score_of(&mut core, &x) < 0.3);
    assert!(load(&mut core).audited_at.contains_key(&(x, m)));
}

#[tokio::test(start_paused = true)]
async fn positioned_mailbox_is_read_again_for_a_due_audit() {
    let (_dir, mut core, net) = setup();
    let (bytes, m) = message(&mut core);
    let x = load(&mut core).view.responsibles_by_score(&m, NOW)[0];
    accepted_by(&mut core, x, &bytes);
    let mut state = load(&mut core);
    state.positions.insert((x, m), 5);
    state.save(&mut core).unwrap();
    sync(&mut core, &net, opts()).await;
    // The regular fetch resumes, then a re-read from the start (no position
    // sent) sees the loss.
    assert_eq!(fetches_for(&net.calls(), x, m), vec![true, false]);
    assert!(!holders(&mut core, &bytes).contains(&x));
}

#[tokio::test(start_paused = true)]
async fn positioned_mailbox_without_due_audit_reports_no_loss() {
    let (_dir, mut core, net) = setup();
    let (bytes, m) = message(&mut core);
    let x = load(&mut core).view.responsibles_by_score(&m, NOW)[0];
    accepted_by(&mut core, x, &bytes);
    let mut state = load(&mut core);
    state.positions.insert((x, m), 5);
    state.note_audit(&x, &m, NOW - 3600);
    state.save(&mut core).unwrap();
    sync(&mut core, &net, opts()).await;
    // Resumed from its position: the message is not expected there.
    assert_eq!(fetches_for(&net.calls(), x, m), vec![true]);
    assert!(holders(&mut core, &bytes).contains(&x));
    assert!(score_of(&mut core, &x) >= 0.5);
}

#[tokio::test(start_paused = true)]
async fn truncated_reread_audits_nothing_and_keeps_the_position() {
    let (_dir, mut core, mut net) = setup();
    let (bytes, m) = message(&mut core);
    let x = load(&mut core).view.responsibles_by_score(&m, NOW)[0];
    accepted_by(&mut core, x, &bytes);
    let mut state = load(&mut core);
    state.positions.insert((x, m), 5);
    state.save(&mut core).unwrap();
    net.cut_reread.insert(m, FetchStop::ClientLimit);
    sync(&mut core, &net, opts()).await;
    assert_eq!(fetches_for(&net.calls(), x, m), vec![true, false]);
    let state = load(&mut core);
    assert!(state.ledger.holders(&content_hash(&bytes)).contains(&x));
    assert_eq!(state.positions.get(&(x, m)), Some(&5));
    assert!(!state.audited_at.contains_key(&(x, m)));
}

#[tokio::test(start_paused = true)]
async fn receipt_in_the_fetch_prevents_a_loss() {
    let (_dir, mut core, ack) = crate::test_support::subject_with_ack(NOW);
    let mut net = setup_with(&mut core);
    let (bytes, m) = message(&mut core);
    let x = load(&mut core).view.responsibles_by_score(&m, NOW)[0];
    accepted_by(&mut core, x, &bytes);
    net.items.insert(x, vec![ack]);
    let report = sync(&mut core, &net, opts()).await;
    assert!(
        report
            .received
            .iter()
            .any(|o| matches!(o, ReceiveOutcome::AckReceived { .. }))
    );
    // Delivered: out of the queue, and the node is not blamed.
    let h = content_hash(&bytes);
    assert!(
        !core
            .pending_outbox(NOW)
            .unwrap()
            .iter()
            .any(|b| content_hash(b) == h)
    );
    assert!(score_of(&mut core, &x) >= 0.5);
}

#[tokio::test(start_paused = true)]
async fn full_sync_reads_past_v3_responsibles() {
    // A 7-day packet goes only to protocol 4 nodes: here the fourth
    // responsible holds Alice's receipt; the three better-ranked ones speak
    // 3 and answer, complete and empty.
    let (_dir, mut core, ack) = subject_with_ack(NOW);
    let mut net = setup_with(&mut core);
    let (_, m) = message(&mut core);
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    assert!(r.len() >= 4);
    rank_first(&mut core, &r[..3]);
    net.v3.extend(r[..3].iter().copied());
    net.node_mailbox_items.insert((r[3], m), vec![ack]);
    let report = sync(&mut core, &net, opts()).await;
    assert!(
        report
            .received
            .iter()
            .any(|o| matches!(o, ReceiveOutcome::AckReceived { .. })),
        "{:?}",
        report.received
    );
    assert!(report.polled_all_sessions);
}

#[tokio::test(start_paused = true)]
async fn full_sync_on_a_v3_network_still_polls() {
    // Every node speaks 3: a complete fetch from the best responsible
    // settles each mailbox once no newer one is left; the window moves.
    let (_dir, mut core, ack) = subject_with_ack(NOW);
    let mut net = setup_with(&mut core);
    net.v3 = net.records.keys().copied().collect();
    // Every responsible holds the receipt: it is read from each of them.
    let (_, m) = message(&mut core);
    net.mailbox_items.insert(m, vec![ack]);
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.polled_all_sessions);
    assert!(report.mailboxes_polled >= sessions.len());
    // Read again, the same item is neither an error nor a second receipt.
    assert_eq!(report.receive_errors, 0);
    let acks = report
        .received
        .iter()
        .filter(|o| matches!(o, ReceiveOutcome::AckReceived { .. }))
        .count();
    assert_eq!(acks, 1, "{:?}", report.received);
    // Not one mailbox counted twice.
    let mut fresh = setup();
    let base = sync(&mut fresh.1, &fresh.2, opts()).await;
    assert_eq!(report.mailboxes_polled, base.mailboxes_polled);
}

#[tokio::test(start_paused = true)]
async fn quick_sync_does_not_read_past_a_v3_responsible() {
    let (_dir, mut core, mut net) = setup();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    net.v3 = net.records.keys().copied().collect();
    quick_sync(&mut core, &net, quick_opts()).await;
    let calls = net.calls();
    // Each session mailbox it reads is read once, from one node: the
    // quick sync's budget is not spent going past a protocol 3 node.
    let mut read = 0;
    for m in &sessions {
        let n = calls
            .iter()
            .filter(|c| matches!(c, Call::Fetch(_, mbs, _) if mbs.contains(m)))
            .count();
        assert!(n <= 1, "{m:?}: {n}");
        read += n;
    }
    assert!(read > 0);
}

/// A node `x`, best responsible of the message mailbox `m` once scored 0.8,
/// and second (after `y`, scored 0.9) for another session mailbox `m2`.
fn two_groups(core: &mut Core) -> (NodeId, NodeId, MailboxId) {
    let (_, m) = message(core);
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let mut state = load(core);
    let rm = state.view.responsibles(&m, NOW);
    for m2 in sessions.iter().filter(|s| **s != m) {
        let r2 = state.view.responsibles(m2, NOW);
        let x = r2.iter().find(|n| rm.contains(n));
        let y = r2.iter().find(|n| !rm.contains(n));
        if let (Some(&x), Some(&y)) = (x, y) {
            state.view.entries.get_mut(&x).unwrap().score = Score::new(0.8);
            state.view.entries.get_mut(&y).unwrap().score = Score::new(0.9);
            state.save(core).unwrap();
            return (x, y, *m2);
        }
    }
    panic!("no pair of overlapping responsible sets");
}

#[tokio::test(start_paused = true)]
async fn found_applies_once_per_node_across_two_groups() {
    let (_dir, mut core, mut net) = setup();
    let (bytes, _) = message(&mut core);
    let (x, y, _) = two_groups(&mut core);
    accepted_by(&mut core, x, &bytes);
    net.down.insert(y);
    net.refuse_finds = true;
    net.items.insert(x, vec![bytes.clone()]);
    sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    let fetches = calls
        .iter()
        .filter(|c| matches!(c, Call::Fetch(n, ..) if *n == x))
        .count();
    let deposits = calls
        .iter()
        .filter(|c| matches!(c, Call::Deposit(n, _) if *n == x))
        .count();
    assert!(fetches >= 2, "x serves two groups");
    let expected = 0.8 + 0.02 * (fetches + deposits) as f32 + 0.05;
    assert!(
        (score_of(&mut core, &x) - expected).abs() < 2e-3,
        "{} vs {expected}",
        score_of(&mut core, &x)
    );
}

#[tokio::test(start_paused = true)]
async fn complete_then_truncated_fetch_does_not_count_as_never_completing() {
    let (_dir, mut core, mut net) = setup();
    let (x, y, m2) = two_groups(&mut core);
    net.down.insert(y);
    net.truncate_mailbox.insert(m2, FetchStop::Connection);
    sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    let to_x: Vec<bool> = calls
        .iter()
        .filter_map(|c| match c {
            Call::Fetch(n, mbs, _) if *n == x => Some(mbs.contains(&m2)),
            _ => None,
        })
        .collect();
    assert!(to_x.contains(&true) && to_x.contains(&false));
    assert!(!load(&mut core).unaudited.contains_key(&x));
}

#[tokio::test(start_paused = true)]
async fn rate_limited_fetch_does_not_count_as_never_completing() {
    let (_dir, mut core, mut net) = setup();
    net.rate_limit_fetch = net.records.keys().copied().collect();
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.network_up && !report.polled_all_sessions);
    assert!(load(&mut core).unaudited.is_empty());
}

#[tokio::test(start_paused = true)]
async fn truncation_when_the_slice_ran_out_does_not_count() {
    let (_dir, mut core, mut net) = setup();
    net.truncate = all_nodes(&net, FetchStop::Connection);
    net.fetch_delay = SESSION_FETCH_SLICE + Duration::from_secs(10);
    sync(&mut core, &net, opts()).await;
    assert!(load(&mut core).unaudited.is_empty());
}

#[tokio::test(start_paused = true)]
async fn one_failure_per_node_per_sync() {
    let (_dir, mut core, mut net) = setup();
    let x = id_of(0);
    net.down.insert(x);
    // The connection fails: lookups, fallbacks and pings never ask it again.
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.maintenance_done);
    let calls = net.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|c| matches!(c, Call::Connect(n) | Call::Find(n, _) | Call::Ping(n) if *n == x))
            .count(),
        1
    );
    assert!((score_of(&mut core, &x) - 0.4).abs() < 1e-4);
}

/// Bob's core whose view holds only the nodes `ns`, confirmed.
fn view_of(core: &mut Core, ns: &[usize]) -> Net {
    let mut state = NetState::new(true);
    let mut net = Net::default();
    for &n in ns {
        let r = record(n, NOW);
        state.view.insert(r.clone(), NOW);
        state.view.confirm(&id_of(n), NOW);
        net.records.insert(id_of(n), r);
    }
    state.save(core).unwrap();
    net
}

#[tokio::test(start_paused = true)]
async fn only_node_down_ends_fast_without_maintenance() {
    let (_dir, mut core) = subject(NOW);
    let mut net = view_of(&mut core, &[0]);
    let x = id_of(0);
    net.hang.insert(x);
    let start = Instant::now();
    let report = sync(&mut core, &net, opts()).await;
    let took = start.elapsed();
    // The bootstrap ping gets the full dial timeout (a slow link is not a
    // dead node), nothing more.
    assert!(
        took <= crate::discover::DIAL_TIMEOUT + Duration::from_secs(1),
        "took {took:?}"
    );
    assert!(!report.network_up && !report.maintenance_done);
    // The bootstrap ping timed out: never dialled again this sync.
    assert_eq!(net.calls(), vec![Call::Ping(x)]);
    // Nobody answered: no score drop.
    assert!((score_of(&mut core, &x) - 0.5).abs() < 1e-4);
}

#[tokio::test(start_paused = true)]
async fn bootstrap_ping_timeout_counts_as_one_failure() {
    let (_dir, mut core) = subject(NOW);
    let mut net = view_of(&mut core, &[0, 1]);
    let x = id_of(0);
    net.hang.insert(x);
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.network_up);
    let calls = net.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|c| matches!(c, Call::Connect(n) | Call::Find(n, _) | Call::Ping(n) if *n == x))
            .count(),
        1
    );
    assert!((score_of(&mut core, &x) - 0.4).abs() < 1e-4);
}

#[tokio::test(start_paused = true)]
async fn first_contact_receipt_leaves_in_the_same_sync() {
    use rand::SeedableRng;
    let (dir, mut core, mut net) = setup();
    // Carol writes to Bob for the first time: her message waits in Bob's
    // introduction mailbox.
    let mut rng = rand::rngs::StdRng::seed_from_u64(9);
    let (mut carol, _) = Core::create(
        &dir.path().join("carol.db"),
        &[3; 32],
        "carol",
        NOW,
        &mut rng,
    )
    .unwrap();
    let card_c = carol.contact_card("Carol").unwrap();
    let card_b = core.contact_card("Bob").unwrap();
    core.add_contact(&card_c, Some("carol"), NOW, &mut rng)
        .unwrap();
    let fb = carol
        .add_contact(&card_b, Some("bob"), NOW, &mut rng)
        .unwrap();
    let intro = core.watched_mailbox_groups(NOW).unwrap().intro;
    for p in carol.send_text(&fb, "first", NOW, &mut rng).unwrap() {
        assert!(intro.contains(&p.mailbox));
        net.mailbox_items
            .entry(p.mailbox)
            .or_default()
            .push(p.encode());
    }
    let report = sync(&mut core, &net, opts()).await;
    assert!(
        report
            .received
            .iter()
            .any(|o| matches!(o, ReceiveOutcome::Message { .. }))
    );
    // Bob's earlier receipt in the first pass, Carol's after the
    // introductions, in the same sync.
    assert_eq!(report.acks_deposited, 2);
    let calls = net.calls();
    let intro_fetch = fetches_of(&calls, &intro)[0].0;
    let deposits = positions_of(&calls, |c| matches!(c, Call::Deposit(..)));
    assert!(deposits.iter().any(|&d| d > intro_fetch));
}

/// Bob restored his phrase without a backup and accepted Alice's request,
/// which came through her rescue copy (spec §7.7): his invitation (his new
/// card) and `REQUEST_ACCEPTED` wait in her introduction mailbox. The card
/// makes her reseal what Bob's old device never acked for the new one
/// (spec §9); the list behind it cancels the messages it names. In one
/// sync she reads both from the same introduction fetch and deposits only
/// receipts after it: no resent copy of a listed message leaves.
#[tokio::test(start_paused = true)]
async fn listed_messages_resent_on_a_new_card_never_leave() {
    use rand::SeedableRng;
    let mut rng = rand::rngs::StdRng::seed_from_u64(11);
    let dir = tempfile::tempdir().unwrap();
    let t0 = NOW - 3 * DAY;
    let (mut alice, _) =
        Core::create(&dir.path().join("a.db"), &[1; 32], "a", t0, &mut rng).unwrap();
    let (mut bob, phrase) =
        Core::create(&dir.path().join("b.db"), &[2; 32], "b", t0, &mut rng).unwrap();
    let (fa, fb) = (alice.fingerprint(), bob.fingerprint());
    alice
        .add_contact(&bob.contact_card("Bob").unwrap(), Some("bob"), t0, &mut rng)
        .unwrap();
    bob.add_contact(
        &alice.contact_card("Alice").unwrap(),
        Some("alice"),
        t0,
        &mut rng,
    )
    .unwrap();
    // A first exchange: Bob's receipt and rescue certificate reach Alice.
    for p in alice.send_text(&fb, "x", t0, &mut rng).unwrap() {
        bob.receive(&p.encode(), "t", t0, &mut rng).unwrap();
    }
    for b in bob.pending_outbox(t0).unwrap() {
        alice.receive(&b, "t", t0, &mut rng).unwrap();
    }
    // Two texts Bob's phone never gets, then Alice's rescue copy.
    for text in ["one", "two"] {
        let sent = alice.send_text(&fb, text, t0, &mut rng).unwrap();
        alice.record_deposit(sent[0].id, "K7QX2M4A", t0).unwrap();
    }
    let rescued_at = t0 + 2 * DAY + 1;
    assert_eq!(alice.send_rescues(rescued_at, &mut rng).unwrap(), 1);
    // Bob restores his phrase on a new device and gets the copy.
    let mut b_new = Core::recover(
        &dir.path().join("b_new.db"),
        &[3; 32],
        phrase.as_str(),
        "b_new",
        t0 + 1,
        &mut rng,
    )
    .unwrap();
    for b in alice.pending_outbox(rescued_at).unwrap() {
        let _ = b_new.receive(&b, "t", rescued_at + 10, &mut rng);
    }
    assert!(
        b_new
            .requests()
            .unwrap()
            .iter()
            .any(|r| r.fingerprint == fa)
    );
    b_new
        .accept_request(&fa, None, NOW - 100, &mut rng)
        .unwrap();
    let mut net = setup_with(&mut alice);
    let intro = own_intro(&alice);
    for b in b_new.pending_outbox(NOW - 100).unwrap() {
        let p = Packet::decode(&b).unwrap();
        assert!(intro.contains(&p.mailbox));
        net.mailbox_items.entry(p.mailbox).or_default().push(b);
    }
    let before: HashSet<[u8; 32]> = alice
        .pending_outbox(NOW)
        .unwrap()
        .iter()
        .map(|b| content_hash(b))
        .collect();
    sync(&mut alice, &net, opts()).await;
    for text in ["one", "two"] {
        let m = alice
            .messages_with(&fb, NOW)
            .unwrap()
            .into_iter()
            .find(|m| m.body == text)
            .unwrap();
        assert_eq!(
            m.status,
            barking_core::store::MessageStatus::Received,
            "{text}"
        );
    }
    // What is queued now: the receipts, and Alice's card for the new
    // device (it awaits the next sync), plus her stored card for the device
    // her contact's card added (`send_own_card`: since `current_card` stores
    // what it signs, a single-device account has one too). A resent copy,
    // cancelled, is gone.
    let after: HashMap<[u8; 32], Kind> = alice
        .pending_outbox(NOW)
        .unwrap()
        .iter()
        .map(|b| (content_hash(b), Packet::decode(b).unwrap().kind))
        .collect();
    let new_contents: Vec<&[u8; 32]> = after
        .iter()
        .filter(|(h, k)| **k == Kind::Message && !before.contains(*h))
        .map(|(h, _)| h)
        .collect();
    assert_eq!(new_contents.len(), 2, "Alice's card only, twice");
    let calls = net.calls();
    let intro_fetch = fetches_of(&calls, &intro)[0].0;
    let mut late = 0;
    for (i, c) in calls.iter().enumerate() {
        let Call::Deposit(_, h) = c else { continue };
        // Every deposit is of a packet queued before the sync or still
        // queued after it: never of one created and cancelled in between.
        assert!(before.contains(h) || after.contains_key(h), "call {i}");
        if i > intro_fetch {
            late += 1;
            assert_eq!(after.get(h), Some(&Kind::Ack), "call {i}");
        }
    }
    assert!(late > 0, "the receipts of the introductions leave");
}

#[tokio::test(start_paused = true)]
async fn not_responsible_twice_runs_fallback_then_replans() {
    let (_dir, mut core, mut net) = setup();
    let (bytes, m) = message(&mut core);
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    net.refuse_deposit.insert(r[0], ErrorReason::NotResponsible);
    net.refuse_deposit.insert(r[1], ErrorReason::NotResponsible);
    let report = sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    let h = content_hash(&bytes);
    let at = |c: Call| calls.iter().position(|x| *x == c).unwrap();
    let key = barking_dht::mailbox_key(&m);
    let find = calls
        .iter()
        .position(|c| matches!(c, Call::Find(_, t) if *t == key))
        .unwrap();
    assert!(at(Call::Deposit(r[1], h)) < find);
    assert!(find < at(Call::Deposit(r[2], h)));
    // After the new plan, r[2] takes the first copy.
    assert_eq!(report.first_copies, 1);
    assert!(holders(&mut core, &bytes).contains(&r[2]));
}

/// Bob's message sealed at `at` (an outbox packet), found by its expiry.
fn sealed_at(core: &mut Core, at: u64) -> Vec<u8> {
    use rand::SeedableRng;
    let to = core.contacts().unwrap()[0].fingerprint;
    let mut rng = rand::rngs::StdRng::seed_from_u64(9);
    let sent = core.send_text(&to, "sealed", at, &mut rng).unwrap();
    let expires = u64::from(sent[0].expires_at);
    core.pending_outbox(NOW)
        .unwrap()
        .into_iter()
        .find(|b| u64::from(Packet::decode(b).unwrap().expires_at) == expires)
        .unwrap()
}

fn deposits_of(net: &Net, bytes: &[u8]) -> usize {
    let h = content_hash(bytes);
    net.calls()
        .iter()
        .filter(|c| matches!(c, Call::Deposit(_, x) if *x == h))
        .count()
}

#[tokio::test(start_paused = true)]
async fn too_far_in_future_is_refused_not_retried_forever() {
    let (_dir, mut core, mut net) = setup();
    // A packet sealed by a clock two hours ahead: its expiry is beyond
    // what any node accepts (the lifetime plus one hour from its clock).
    net.max_expiry = Some(NOW + ANY_NODE_MAX);
    let legacy = sealed_at(&mut core, NOW + 2 * 3_600);
    let first = sync(&mut core, &net, opts()).await;
    assert!(first.refused >= 1);
    // It will never be accepted: out of the queue, not offered again.
    assert!(!core.pending_outbox(NOW).unwrap().contains(&legacy));
    let before = deposits_of(&net, &legacy);
    let second = sync(&mut core, &net, opts()).await;
    assert_eq!(deposits_of(&net, &legacy), before);
    assert_eq!(second.refused, 0);
}

#[tokio::test(start_paused = true)]
async fn packet_beyond_every_limit_is_dropped_on_a_v3_network() {
    let (_dir, mut core, mut net) = setup();
    // Every node speaks 3 and refuses beyond 25 h. A packet sealed by a
    // clock two hours ahead expires beyond what even a protocol 4 node
    // accepts: no newer node would ever take it, so it does not wait for
    // one. It is offered, refused and dropped, as on a protocol 4 network.
    net.v3 = net.records.keys().copied().collect();
    net.max_expiry = Some(NOW + barking_proto::max_expiry_secs(3));
    let legacy = sealed_at(&mut core, NOW + 2 * 3_600);
    assert!(u64::from(Packet::decode(&legacy).unwrap().expires_at) > NOW + ANY_NODE_MAX);
    let first = sync(&mut core, &net, opts()).await;
    assert!(deposits_of(&net, &legacy) >= 1);
    assert!(first.refused >= 1);
    assert!(!core.pending_outbox(NOW).unwrap().contains(&legacy));
    let before = deposits_of(&net, &legacy);
    sync(&mut core, &net, opts()).await;
    assert_eq!(deposits_of(&net, &legacy), before);
}

/// Deletes Bob's message "hi" (the fixture's outbox message): the outcome
/// tells whether a deposit was tried for its packet (`cancelled == 1`: no).
fn delete_hi(core: &mut Core) -> barking_core::DeleteOutcome {
    let alice = core.contacts().unwrap()[0].fingerprint;
    let row = core
        .messages_with(&alice, NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.body == "hi")
        .unwrap()
        .id;
    core.delete_messages(
        &[row],
        NOW,
        &mut <rand::rngs::StdRng as rand::SeedableRng>::seed_from_u64(0),
    )
    .unwrap()
    .0
}

/// Scores of `nodes` after a sync over `net` of a fresh subject whose
/// message "hi" was deleted first: what the sync gives them without it.
async fn scores_without_hi(
    view: impl Fn(&mut Core) -> Net,
    tweak: impl Fn(&mut Net),
    nodes: &[NodeId],
) -> Vec<f32> {
    let (_dir, mut core) = subject(NOW);
    let mut net = view(&mut core);
    tweak(&mut net);
    assert_eq!(delete_hi(&mut core).cancelled, 1);
    sync(&mut core, &net, opts()).await;
    nodes.iter().map(|n| score_of(&mut core, n)).collect()
}

#[tokio::test(start_paused = true)]
async fn long_packet_waits_for_a_v4_node() {
    let (_dir, mut core, mut net) = setup();
    let (bytes, m) = message(&mut core);
    assert_eq!(
        u64::from(Packet::decode(&bytes).unwrap().expires_at),
        NOW + 604_800
    );
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    let all_v3 = |net: &mut Net| net.v3 = net.records.keys().copied().collect();
    all_v3(&mut net);
    sync(&mut core, &net, opts()).await;
    // Never offered to a protocol 3 node, which would refuse it.
    assert_eq!(deposits_of(&net, &bytes), 0);
    // Not a node failure: the scores are those of a sync without it.
    let after: Vec<f32> = r.iter().map(|n| score_of(&mut core, n)).collect();
    assert_eq!(after, scores_without_hi(setup_with, all_v3, &r).await);
    // Still queued, and no deposit try recorded: it can still be cancelled.
    assert!(core.pending_outbox(NOW).unwrap().contains(&bytes));
    assert_eq!(delete_hi(&mut core).cancelled, 1);
}

#[tokio::test(start_paused = true)]
async fn long_packet_goes_to_v4_node() {
    let (_dir, mut core) = subject(NOW);
    let mut net = view_of(&mut core, &[0, 1]);
    let (bytes, m) = message(&mut core);
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    assert_eq!(r.len(), 2);
    // The better-ranked node speaks 3: skipped, the other one takes it.
    rank_first(&mut core, &r[..1]);
    let old = r[0];
    let v3 = move |net: &mut Net| {
        net.v3.insert(old);
    };
    v3(&mut net);
    sync(&mut core, &net, opts()).await;
    let h = content_hash(&bytes);
    let calls = net.calls();
    assert!(!calls.contains(&Call::Deposit(r[0], h)));
    assert!(calls.contains(&Call::Deposit(r[1], h)));
    assert_eq!(holders(&mut core, &bytes), vec![r[1]]);
    let ranked = |c: &mut Core| {
        let net = view_of(c, &[0, 1]);
        rank_first(c, &[old]);
        net
    };
    let without = scores_without_hi(ranked, v3, &[r[0]]).await;
    assert_eq!(score_of(&mut core, &r[0]), without[0]);
}

/// Raises the scores of `nodes` well above the others', so that the
/// successes of the sync's fetches do not reorder the responsibles.
fn rank_first(core: &mut Core, nodes: &[NodeId]) {
    let mut state = load(core);
    for n in nodes {
        for _ in 0..5 {
            state
                .view
                .apply_score(n, crate::score::ScoreEvent::Found, NOW, true);
        }
    }
    state.save(core).unwrap();
}

#[tokio::test(start_paused = true)]
async fn long_packet_skips_v3_top_responsibles() {
    let (_dir, mut core, mut net) = setup();
    let (bytes, m) = message(&mut core);
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    assert!(r.len() > crate::plan::CLIENT_COPIES);
    // The responsibles the plan picks first all speak 3; the one after
    // them is the only one that speaks 4.
    let old = &r[..crate::plan::CLIENT_COPIES];
    rank_first(&mut core, old);
    net.v3.extend(r.iter().copied());
    net.v3.remove(&r[crate::plan::CLIENT_COPIES]);
    let report = sync(&mut core, &net, opts()).await;
    let h = content_hash(&bytes);
    let calls = net.calls();
    for n in old {
        assert!(!calls.contains(&Call::Deposit(*n, h)));
    }
    // The next responsible, which speaks 4, takes it in the same sync.
    let next = r[crate::plan::CLIENT_COPIES];
    assert!(calls.contains(&Call::Deposit(next, h)));
    assert!(holders(&mut core, &bytes).contains(&next));
    assert_eq!(report.first_copies, 1);
    assert!(core.pending_outbox(NOW).unwrap().contains(&bytes));
}

#[tokio::test(start_paused = true)]
async fn receipt_skips_v3_best_responsible() {
    let (_dir, mut core) = subject(NOW);
    let mut net = view_of(&mut core, &[0, 1]);
    let receipt = core
        .pending_outbox(NOW)
        .unwrap()
        .into_iter()
        .find(|b| Packet::decode(b).unwrap().kind == Kind::Ack)
        .unwrap();
    let p = Packet::decode(&receipt).unwrap();
    assert!(u64::from(p.expires_at) > NOW + barking_proto::max_expiry_secs(3));
    let r = load(&mut core).view.responsibles_by_score(&p.mailbox, NOW);
    assert_eq!(r.len(), 2);
    rank_first(&mut core, &r[..1]);
    net.v3.insert(r[0]);
    let report = sync(&mut core, &net, opts()).await;
    let h = content_hash(&receipt);
    let calls = net.calls();
    assert!(!calls.contains(&Call::Deposit(r[0], h)));
    assert!(calls.contains(&Call::Deposit(r[1], h)));
    assert_eq!(report.acks_deposited, 1);
    assert_eq!(holders(&mut core, &receipt), vec![r[1]]);
}

#[tokio::test(start_paused = true)]
async fn one_skewed_node_refusal_keeps_the_packet() {
    let (_dir, mut core, mut net) = setup();
    let (bytes, m) = message(&mut core);
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    // The best node's clock is behind: it refuses a normal packet.
    net.refuse_deposit.insert(r[0], ErrorReason::TooFarInFuture);
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.refused >= 1);
    // Another node took it, and it stays queued until its receipt.
    assert_eq!(report.first_copies, 1);
    assert!(core.pending_outbox(NOW).unwrap().contains(&bytes));
    assert!(!holders(&mut core, &bytes).contains(&r[0]));
    assert!(!holders(&mut core, &bytes).is_empty());
}

#[tokio::test(start_paused = true)]
async fn pow_budget_exhausted_messages_wait_receipts_go() {
    let (_dir, mut core, mut net) = setup();
    net.pow_cost = 1;
    let (bytes, _) = message(&mut core);
    let report = sync(
        &mut core,
        &net,
        SyncOptions {
            pow_budget: 0,
            ..opts()
        },
    )
    .await;
    assert_eq!(report.acks_deposited, 1);
    assert_eq!(report.first_copies + report.extra_copies, 0);
    assert!(report.pow_exhausted);
    assert!(holders(&mut core, &bytes).is_empty());
}

#[tokio::test(start_paused = true)]
async fn rate_limited_deposit_replans_on_the_next_responsible() {
    let (_dir, mut core, mut net) = setup();
    let (bytes, m) = message(&mut core);
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    net.refuse_deposit.insert(r[0], ErrorReason::RateLimited);
    let report = sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    let h = content_hash(&bytes);
    let limited = calls
        .iter()
        .position(|c| *c == Call::Deposit(r[0], h))
        .unwrap();
    assert!(
        !calls[limited + 1..]
            .iter()
            .any(|c| matches!(c, Call::Deposit(n, _) if *n == r[0]))
    );
    assert_eq!(report.first_copies, 1);
    assert!(holders(&mut core, &bytes).contains(&r[1]));
}

// --- Stop reasons and audit re-reads (R20) ----------------------------------

#[tokio::test(start_paused = true)]
async fn rate_limit_after_some_pages_does_not_count_as_never_completing() {
    let (_dir, mut core, mut net) = setup();
    net.truncate = all_nodes(&net, FetchStop::RateLimited);
    for _ in 0..UNAUDITED_SYNCS {
        let report = sync(&mut core, &net, opts()).await;
        assert!(report.network_up && !report.polled_all_sessions);
    }
    assert!(load(&mut core).unaudited.is_empty());
}

#[tokio::test(start_paused = true)]
async fn client_cap_truncation_does_not_count_as_never_completing() {
    let (_dir, mut core, mut net) = setup();
    net.truncate = all_nodes(&net, FetchStop::ClientLimit);
    for _ in 0..UNAUDITED_SYNCS {
        sync(&mut core, &net, opts()).await;
    }
    assert!(load(&mut core).unaudited.is_empty());
    // A cut connection, on the other hand, does count.
    net.truncate = all_nodes(&net, FetchStop::Connection);
    sync(&mut core, &net, opts()).await;
    assert!(!load(&mut core).unaudited.is_empty());
}

#[tokio::test(start_paused = true)]
async fn large_reread_neither_starves_group_mates_nor_counts() {
    let (_dir, mut core, mut net) = setup();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let (bytes, m) = message(&mut core);
    let x = load(&mut core).view.responsibles_by_score(&m, NOW)[0];
    accepted_by(&mut core, x, &bytes);
    let mut state = load(&mut core);
    for s in &sessions {
        state.positions.insert((x, *s), 5);
    }
    state.save(&mut core).unwrap();
    // The re-read of `m` never fits the client's caps.
    net.cut_reread.insert(m, FetchStop::ClientLimit);
    for _ in 0..UNAUDITED_SYNCS {
        let report = sync(&mut core, &net, opts()).await;
        assert!(report.polled_all_sessions);
    }
    let calls = net.calls();
    // Every sync: the regular, positioned fetch first, then the re-read.
    let to_x: Vec<(Vec<MailboxId>, Vec<MailboxId>)> = calls
        .iter()
        .filter_map(|c| match c {
            Call::Fetch(n, mbs, positioned) if *n == x && mbs.contains(&m) => {
                Some((mbs.clone(), positioned.clone()))
            }
            _ => None,
        })
        .collect();
    // Regular fetch every sync; the cut re-read only once (it backs off).
    let rereads = to_x.iter().filter(|c| c.1.is_empty()).count();
    assert_eq!(rereads, 1);
    assert_eq!(to_x.len(), UNAUDITED_SYNCS as usize + 1);
    assert!(to_x[0].1.contains(&m), "regular fetch resumes");
    assert_eq!(to_x[1], (vec![m], vec![]), "re-read alone, from the start");
    let state = load(&mut core);
    assert!(!state.unaudited.contains_key(&x));
    assert!(!state.audited_at.contains_key(&(x, m)));
    assert!(state.ledger.holders(&content_hash(&bytes)).contains(&x));
}

#[tokio::test(start_paused = true)]
async fn finished_reread_is_audited_even_if_another_is_cut() {
    let (_dir, mut core) = crate::test_support::subject_two_messages(NOW);
    let mut net = setup_with(&mut core);
    let messages: Vec<(Vec<u8>, MailboxId)> = core
        .pending_outbox(NOW)
        .unwrap()
        .into_iter()
        .filter_map(|b| {
            let p = Packet::decode(&b).unwrap();
            (p.kind == Kind::Message).then_some((b, p.mailbox))
        })
        .collect();
    assert_eq!(messages.len(), 2);
    let (m1, m2) = (messages[0].1, messages[1].1);
    assert_ne!(m1, m2);
    // One node responsible for both mailboxes, made the best for both.
    let mut state = load(&mut core);
    let r1 = state.view.responsibles(&m1, NOW);
    let x = *state
        .view
        .responsibles(&m2, NOW)
        .iter()
        .find(|n| r1.contains(n))
        .expect("overlapping responsibles");
    state.view.entries.get_mut(&x).unwrap().score = Score::new(0.9);
    for (b, m) in &messages {
        plan::record_outcome(
            &mut state.ledger,
            content_hash(b),
            x,
            &Ok(()),
            NOW - 7 * 3600,
        );
        state.positions.insert((x, *m), 5);
    }
    state.save(&mut core).unwrap();
    net.cut_reread.insert(m2, FetchStop::ClientLimit);
    sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    // Both mailboxes come in one regular fetch from `x`.
    assert!(calls.iter().any(
        |c| matches!(c, Call::Fetch(n, mbs, _) if *n == x && mbs.contains(&m1) && mbs.contains(&m2))
    ));
    let state = load(&mut core);
    assert!(state.audited_at.contains_key(&(x, m1)));
    assert!(!state.audited_at.contains_key(&(x, m2)));
}

// --- Re-reads after every regular fetch, capped and backed off (R21) -------

/// Lone, positionless fetches of `m` from `node`: audit re-reads.
fn rereads_of(calls: &[Call], node: NodeId, m: MailboxId) -> Vec<usize> {
    positions_of(
        calls,
        |c| matches!(c, Call::Fetch(n, mbs, p) if *n == node && *mbs == [m] && p.is_empty()),
    )
}

/// Bob's core with the message accepted by its best responsible `x`, and
/// every session mailbox positioned on `x`.
fn due_reread(core: &mut Core) -> (NodeId, MailboxId, Vec<u8>) {
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let (bytes, m) = message(core);
    let x = load(core).view.responsibles_by_score(&m, NOW)[0];
    accepted_by(core, x, &bytes);
    let mut state = load(core);
    for s in &sessions {
        state.positions.insert((x, *s), 5);
    }
    // At the top score, `x` stays the best responsible of `m` (ties go by
    // distance, and it is the closest) however the others' scores grow.
    state.view.entries.get_mut(&x).unwrap().score = Score::new(1.0);
    state.save(core).unwrap();
    (x, m, bytes)
}

#[tokio::test(start_paused = true)]
async fn slow_reread_waits_for_every_regular_fetch_and_mark_polled() {
    let (_dir, mut core, mut net) = setup();
    core.mark_polled(NOW - 5 * DAY).unwrap();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let (x, m, _) = due_reread(&mut core);
    // The re-read would take longer than the whole session slice.
    net.reread_delay.insert(m, Duration::from_secs(200));
    let start = Instant::now();
    let report = sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    let reread = rereads_of(&calls, x, m);
    assert_eq!(reread.len(), 1);
    let regular: Vec<(usize, NodeId)> = fetches_of(&calls, &sessions)
        .into_iter()
        .filter(|(i, _, _)| *i != reread[0])
        .map(|(i, n, _)| (i, n))
        .collect();
    assert!(
        regular.iter().any(|(_, n)| *n != x),
        "another node serves a group"
    );
    assert!(regular.iter().all(|(i, _)| *i < reread[0]));
    assert!(report.polled_all_sessions);
    assert_eq!(core.last_polled_day().unwrap(), Some(day_of(NOW)));
    // The re-read was cut by its own cap, and dated.
    let state = load(&mut core);
    assert!(state.reread_at.contains_key(&(x, m)));
    assert!(!state.audited_at.contains_key(&(x, m)));
    assert!(Instant::now() - start < SYNC_DEADLINE);
}

#[tokio::test(start_paused = true)]
async fn cut_reread_backs_off_six_hours() {
    let (_dir, mut core, mut net) = setup();
    let (x, m, _) = due_reread(&mut core);
    net.reread_delay.insert(m, Duration::from_secs(200));
    sync(&mut core, &net, opts()).await;
    sync(&mut core, &net, opts()).await;
    assert_eq!(rereads_of(&net.calls(), x, m).len(), 1);
    // Once the try is 6 h old, the re-read is due again.
    let mut state = load(&mut core);
    state.note_reread(&x, &m, NOW - AUDIT_EVERY_SECS);
    state.save(&mut core).unwrap();
    sync(&mut core, &net, opts()).await;
    assert_eq!(rereads_of(&net.calls(), x, m).len(), 2);
}

#[tokio::test(start_paused = true)]
async fn reread_items_are_recorded_in_the_route() {
    use barking_core::store::Direction;
    let (_dir, mut core, hello) = crate::test_support::subject_with_hello(NOW);
    let mut net = setup_with(&mut core);
    let (x, m, mine) = due_reread(&mut core);
    // The re-read serves Alice's message, and Bob's own reply (an audit of
    // what he deposited: not a step of its route).
    let mut items = hello;
    items.push(mine);
    net.reread_items.insert(m, items);
    sync(&mut core, &net, opts()).await;
    assert_eq!(rereads_of(&net.calls(), x, m).len(), 1);
    let alice = core.contacts().unwrap()[0].fingerprint;
    let rows = core.messages_with(&alice, NOW).unwrap();
    let row = |d| rows.iter().find(|r| r.direction == d).unwrap().id;
    let fetched = |row| -> Vec<Option<String>> {
        core.message_route(row)
            .unwrap()
            .into_iter()
            .filter(|e| e.step == RouteStep::Fetched)
            .map(|e| e.node)
            .collect()
    };
    assert_eq!(fetched(row(Direction::In)), [Some(short_id(&x))]);
    assert!(fetched(row(Direction::Out)).is_empty());
}

#[tokio::test(start_paused = true)]
async fn no_reread_after_a_cut_connection() {
    let (_dir, mut core, mut net) = setup();
    let (x, m, _) = due_reread(&mut core);
    net.truncate.insert(x, FetchStop::Connection);
    sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, Call::Fetch(n, ..) if *n == x))
    );
    assert!(rereads_of(&calls, x, m).is_empty());
}

#[tokio::test(start_paused = true)]
async fn deadline_stop_does_not_count_as_never_completing() {
    let (_dir, mut core, mut net) = setup();
    net.truncate = all_nodes(&net, FetchStop::Deadline);
    for _ in 0..UNAUDITED_SYNCS {
        sync(&mut core, &net, opts()).await;
    }
    assert!(load(&mut core).unaudited.is_empty());
}

// --- Slow links (client caps shorter than the dial timeout) ----------------

#[tokio::test(start_paused = true)]
async fn slow_lookups_lower_no_score() {
    let (_dir, mut core, mut net) = setup();
    // Every lookup request outlasts its 3 s cap: a slow link, not dead nodes.
    net.find_delay = Duration::from_secs(4);
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.network_up && report.maintenance_done, "{report:?}");
    let calls = net.calls();
    // Nodes only asked by lookups: neither failed nor scored.
    let connected: HashSet<NodeId> = connects(&calls).into_iter().collect();
    let idle: Vec<NodeId> = (0..NODES)
        .map(id_of)
        .filter(|id| !connected.contains(id))
        .collect();
    assert!(!idle.is_empty());
    for id in &idle {
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, Call::Find(n, _) if n == id)),
            "{id:?} never asked"
        );
        assert!((score_of(&mut core, id) - 0.5).abs() < 1e-4, "{id:?}");
    }
}

/// A run on `core`'s saved state, as `sync` starts one.
fn run_on<'a>(core: &'a mut Core, net: &'a Net) -> Run<'a, Net> {
    let state = load(core);
    let deadline = Instant::now() + SYNC_DEADLINE;
    Run::new(core, net, state, NOW, deadline, SYNC_POW_BUDGET)
}

#[tokio::test(start_paused = true)]
async fn slow_candidate_ping_lowers_no_score() {
    let (_dir, mut core, mut net) = setup();
    let candidate = id_of(3);
    let mut state = load(&mut core);
    state.view.entries.get_mut(&candidate).unwrap().confirmed = false;
    state.save(&mut core).unwrap();
    net.ping_delay
        .insert(candidate, CONFIRM_TIMEOUT + Duration::from_secs(1));
    let mut run = run_on(&mut core, &net);
    // Another node answered: a failure would count.
    run.answered(id_of(0));
    run.confirm_candidates().await;
    assert!(run.failed.is_empty());
    run.save();
    drop(run);
    assert_eq!(net.calls(), vec![Call::Ping(candidate)]);
    let state = load(&mut core);
    let e = state.view.get(&candidate).unwrap();
    assert!(!e.confirmed);
    assert!((e.score.value() - 0.5).abs() < 1e-4, "{e:?}");
}

#[tokio::test(start_paused = true)]
async fn slow_builtin_seed_joins_on_a_slow_link() {
    let (_dir, mut core) = subject(NOW);
    let mut net = Net::default();
    for n in 0..NODES {
        net.records.insert(id_of(n), record(n, NOW));
    }
    let seed = id_of(0);
    // Its answer takes longer than a bootstrap source's turn.
    net.ping_delay.insert(seed, Duration::from_secs(5));
    let builtin = vec![BootstrapEntry {
        id: seed,
        addr: net.records[&seed].addrs()[0],
    }];
    let report = sync(&mut core, &net, SyncOptions { builtin, ..opts() }).await;
    assert!(report.network_up, "{report:?}");
    let state = load(&mut core);
    let e = state.view.get(&seed).expect("seed in the view");
    assert!(e.confirmed && e.record.is_some(), "{e:?}");
    assert!(e.score.value() >= 0.5, "{e:?}");
}

// --- Dead sessions -----------------------------------------------------------

/// The best responsible of the message's mailbox, raised so that it is also
/// the best responsible of a session mailbox: fetched from, then deposited
/// on, in the same sync.
fn fetched_then_deposited(core: &mut Core) -> (NodeId, Vec<u8>) {
    let (bytes, m) = message(core);
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let mut state = load(core);
    let x = state
        .view
        .responsibles_by_score(&m, NOW)
        .into_iter()
        .find(|id| {
            sessions
                .iter()
                .any(|s| state.view.responsibles_by_score(s, NOW).contains(id))
        })
        .expect("a responsible of both");
    state.view.entries.get_mut(&x).unwrap().score = Score::new(0.9);
    state.save(core).unwrap();
    (x, bytes)
}

fn connects_to(calls: &[Call], id: NodeId) -> usize {
    connects(calls).into_iter().filter(|n| *n == id).count()
}

#[tokio::test(start_paused = true)]
async fn connection_stop_drops_the_session() {
    let (_dir, mut core, mut net) = setup();
    let (x, bytes) = fetched_then_deposited(&mut core);
    // The node cuts the connection in the middle of the fetch.
    net.truncate.insert(x, FetchStop::Connection);
    net.die_after_fetch.insert(x);
    sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    // The deposit went out on a new connection, and was accepted there.
    assert!(connects_to(&calls, x) >= 2, "{calls:?}");
    assert!(holders(&mut core, &bytes).contains(&x));
}

#[tokio::test(start_paused = true)]
async fn request_on_a_dead_kept_session_redials_once() {
    let (_dir, mut core, mut net) = setup();
    let (x, bytes) = fetched_then_deposited(&mut core);
    // A complete fetch, then the session dies unnoticed (idle timeout).
    net.die_after_fetch.insert(x);
    let before = score_of(&mut core, &x);
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.polled_all_sessions, "{report:?}");
    let calls = net.calls();
    assert!(connects_to(&calls, x) >= 2, "{calls:?}");
    assert!(holders(&mut core, &bytes).contains(&x));
    // Never failed for its dead session.
    assert!(score_of(&mut core, &x) > before, "{before}");
}

#[tokio::test(start_paused = true)]
async fn page_size_reached_is_carried_to_the_next_sync() {
    let (_dir, mut core, mut net) = setup();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let x = load(&mut core)
        .view
        .responsibles_by_score(&sessions[0], NOW)[0];
    // A slow link to x: its pages ended at 64 KiB, page timeouts
    // confirming it.
    net.page_after.insert(x, 64 << 10);
    net.page_confirmed.insert(x);
    sync(&mut core, &net, opts()).await;
    let first: Vec<u32> = net
        .pages
        .lock()
        .unwrap()
        .iter()
        .filter(|(n, _)| *n == x)
        .map(|(_, p)| *p)
        .collect();
    assert_eq!(first[0], barking_proto::client::FETCH_PAGE_SIZES[0]);
    assert_eq!(load(&mut core).page_bytes(&x), 64 << 10);
    net.pages.lock().unwrap().clear();
    net.page_after.clear();
    sync(&mut core, &net, opts()).await;
    let pages = net.pages.lock().unwrap().clone();
    let to_x: Vec<u32> = pages
        .iter()
        .filter(|(n, _)| *n == x)
        .map(|(_, p)| *p)
        .collect();
    assert_eq!(to_x.first(), Some(&(64 << 10)), "{pages:?}");
}

/// First page size each sync's fetches from `x` started from.
fn first_pages_to(net: &Net, x: NodeId) -> Option<u32> {
    let pages = std::mem::take(&mut *net.pages.lock().unwrap());
    pages.iter().find(|(n, _)| *n == x).map(|(_, p)| *p)
}

#[tokio::test(start_paused = true)]
async fn forced_page_shrink_recovers_across_syncs() {
    use barking_proto::client::FETCH_PAGE_SIZES;
    let (_dir, mut core, mut net) = setup();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let x = load(&mut core)
        .view
        .responsibles_by_score(&sessions[0], NOW)[0];
    // One sync where x forced its pages down to 16 KiB, no page timeout
    // confirming it.
    net.page_after.insert(x, 16 << 10);
    sync(&mut core, &net, opts()).await;
    net.page_after.clear();
    assert_eq!(first_pages_to(&net, x), Some(FETCH_PAGE_SIZES[0]));
    // It doubles back at each sync, up to the default.
    let mut seen = Vec::new();
    for _ in 0..6 {
        seen.push(load(&mut core).page_bytes(&x));
        sync(&mut core, &net, opts()).await;
        assert_eq!(first_pages_to(&net, x), seen.last().copied());
    }
    assert_eq!(
        seen,
        [32 << 10, 64 << 10, 128 << 10, 256 << 10, 512 << 10, 1 << 20]
    );
    assert_eq!(load(&mut core).page_bytes(&x), FETCH_PAGE_SIZES[0]);
}

#[tokio::test(start_paused = true)]
async fn page_size_confirmed_by_timeouts_stays() {
    let (_dir, mut core, mut net) = setup();
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let x = load(&mut core)
        .view
        .responsibles_by_score(&sessions[0], NOW)[0];
    // A slow link: each sync, page timeouts at a low throughput confirm
    // 16 KiB.
    net.page_after.insert(x, 16 << 10);
    net.page_confirmed.insert(x);
    for _ in 0..3 {
        sync(&mut core, &net, opts()).await;
        assert_eq!(load(&mut core).page_bytes(&x), 16 << 10);
    }
}

#[test]
fn slices_hold_twice_a_first_page() {
    use barking_proto::client::{FETCH_PAGE_SIZES, page_timeout};
    // The smallest page fits twice in every slice; the session slice takes
    // 256 KiB pages from the start.
    assert!(INTRO_FETCH_SLICE >= page_timeout(barking_proto::MIN_PAGE_BYTES) * 2);
    assert!(SESSION_FETCH_SLICE >= page_timeout(FETCH_PAGE_SIZES[1]) * 2);
}

// --- Nodes escaping the audit -----------------------------------------------

#[tokio::test(start_paused = true)]
async fn paced_fetch_counts_as_never_completing() {
    let (_dir, mut core, mut net) = setup();
    net.refuse_finds = true;
    net.truncate = all_nodes(&net, FetchStop::Paced);
    for _ in 0..UNAUDITED_SYNCS {
        sync(&mut core, &net, opts()).await;
    }
    let sessions = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let node = load(&mut core)
        .view
        .responsibles_by_score(&sessions[0], NOW)[0];
    assert_eq!(load(&mut core).unaudited.get(&node), Some(&UNAUDITED_SYNCS));
}

#[tokio::test(start_paused = true)]
async fn paced_or_rate_limited_fetch_is_no_success() {
    let (_dir, mut core, mut net) = setup();
    // Lookups answered with a rate limit, deposits refused (both neutral):
    // the fetches alone could move the score.
    net.refuse_finds = true;
    for n in 0..NODES {
        net.refuse_deposit.insert(id_of(n), ErrorReason::NodeFull);
    }
    net.refuse_acks = true;
    net.truncate = all_nodes(&net, FetchStop::Paced);
    let before: Vec<f32> = (0..NODES).map(|n| score_of(&mut core, &id_of(n))).collect();
    sync(&mut core, &net, opts()).await;
    net.truncate = all_nodes(&net, FetchStop::RateLimited);
    sync(&mut core, &net, opts()).await;
    assert!(net.calls().iter().any(|c| matches!(c, Call::Fetch(..))));
    for (n, was) in before.iter().enumerate() {
        let after = score_of(&mut core, &id_of(n));
        assert!((after - was).abs() < 1e-4, "node {n}: {was} -> {after}");
    }
}

// --- Who answered, what counts as tried, what a down sync remembers ---------

/// The node a sync on `core`'s state dials first, found by a dry run; the
/// state is put back and the calls forgotten.
async fn first_dialled(core: &mut Core, net: &Net) -> NodeId {
    let saved = core
        .transport_state(crate::state::STATE_KEY)
        .unwrap()
        .unwrap();
    sync(core, net, opts()).await;
    let first = connects(&net.calls())[0];
    core.set_transport_state(crate::state::STATE_KEY, &saved)
        .unwrap();
    net.calls.lock().unwrap().clear();
    first
}

#[tokio::test(start_paused = true)]
async fn only_answering_node_is_not_failed_for_its_own_timeout() {
    let (_dir, mut core) = subject(NOW);
    let mut net = view_of(&mut core, &[0]);
    let x = id_of(0);
    // Its handshake answers, its fetch times out: no other node answered.
    net.fail_fetch.insert(x);
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.network_up);
    assert!(
        net.calls()
            .iter()
            .any(|c| matches!(c, Call::Fetch(n, ..) if *n == x))
    );
    assert!(
        score_of(&mut core, &x) >= 0.5,
        "{}",
        score_of(&mut core, &x)
    );
}

#[tokio::test(start_paused = true)]
async fn refused_connection_proves_the_network_up() {
    let (_dir, mut core, mut net) = setup();
    let first = first_dialled(&mut core, &net).await;
    // The first node dialled refuses, every other one is down.
    net.down = net
        .records
        .keys()
        .copied()
        .filter(|n| *n != first)
        .collect();
    net.refuse_connect.insert(first);
    let report = sync(&mut core, &net, opts()).await;
    assert_eq!(connects(&net.calls())[0], first);
    assert!(report.network_up, "{report:?}");
    // The others failed while a node answered.
    let dead = connects(&net.calls())[1];
    assert!(score_of(&mut core, &dead) < 0.5);
    assert!((score_of(&mut core, &first) - 0.5).abs() < 1e-4);
}

#[tokio::test(start_paused = true)]
async fn no_address_is_not_a_try() {
    let (_dir, mut core, mut net) = setup();
    // No session can be opened (no address), lookups still answer.
    net.no_address = net.records.keys().copied().collect();
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.maintenance_done, "{report:?}");
}

#[tokio::test(start_paused = true)]
async fn down_sync_remembers_only_dial_failures() {
    let (_dir, mut core, mut net) = setup();
    let first = first_dialled(&mut core, &net).await;
    net.down = net.records.keys().copied().collect();
    net.no_address.insert(first);
    let report = sync(&mut core, &net, opts()).await;
    assert!(!report.network_up && !report.maintenance_done, "{report:?}");
    assert_eq!(connects(&net.calls())[0], first);
    let state = load(&mut core);
    assert_eq!(state.down_failed.len(), DOWN_AFTER_FAILURES as usize);
    assert!(!state.down_failed.contains_key(&first));
}

#[tokio::test(start_paused = true)]
async fn deadline_during_the_probe_is_not_network_down() {
    let (_dir, mut core, mut net) = setup();
    net.down = net.records.keys().copied().collect();
    // The probe's node, added by hand, never completes its handshake: the
    // sync's deadline cuts it.
    let (manual, addr) = (id_of(10), net.records[&id_of(10)].addrs()[0]);
    net.hang_connect.insert(manual);
    let report = sync(
        &mut core,
        &net,
        SyncOptions {
            manual_nodes: vec![(manual, addr)],
            deadline: Duration::from_secs(60),
            ..opts()
        },
    )
    .await;
    assert!(!report.network_up);
    assert!(net.calls().contains(&Call::Connect(manual)));
    assert!(load(&mut core).down_failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn candidate_answering_with_another_record_gains_nothing() {
    let (_dir, mut core, mut net) = setup();
    let candidate = id_of(3);
    let mut state = load(&mut core);
    state.view.entries.get_mut(&candidate).unwrap().confirmed = false;
    state.save(&mut core).unwrap();
    net.ping_record.insert(candidate, record(4, NOW));
    let mut run = run_on(&mut core, &net);
    run.confirm_candidates().await;
    run.save();
    drop(run);
    assert_eq!(net.calls(), vec![Call::Ping(candidate)]);
    let state = load(&mut core);
    let e = state.view.get(&candidate).unwrap();
    assert!(!e.confirmed);
    assert!((e.score.value() - 0.5).abs() < 1e-4, "{e:?}");
}

#[tokio::test(start_paused = true)]
async fn unreadable_state_is_reported() {
    let (_dir, mut core, net) = setup();
    let report = sync(&mut core, &net, opts()).await;
    assert!(!report.state_reset && !report.state_unsaved);
    core.set_transport_state(crate::state::STATE_KEY, b"not a state")
        .unwrap();
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.state_reset, "{report:?}");
    // Read again, the empty state saved since is fine.
    let report = sync(&mut core, &net, opts()).await;
    assert!(!report.state_reset);
}

// --- Wake subscriptions (push stage) -----------------------------------------

fn push_config() -> PushConfig {
    PushConfig {
        relay: RelayRef {
            host: "relay.example".to_string(),
            port: 4433,
            id: id_of(10),
        },
        seal_public: Box::new(*barking_proto::push::SealKey::from_secret(&[9; 32]).public()),
        seal_key_id: 1,
        apns_token: vec![0xAB; 32],
        env: ApnsEnv::Sandbox,
    }
}

fn push_opts() -> SyncOptions {
    SyncOptions {
        push: Some(push_config()),
        ..opts()
    }
}

fn push_state(core: &Core) -> PushState {
    PushState::load(core).unwrap()
}

fn subscribes(calls: &[Call]) -> Vec<(NodeId, MailboxId)> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::Subscribe(n, m, _) => Some((*n, *m)),
            _ => None,
        })
        .collect()
}

/// The subscriptions of `kind` sent, in call order.
fn subscribes_of(calls: &[Call], kind: SubKind) -> Vec<(NodeId, MailboxId)> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::Subscribe(n, m, k) if *k == kind => Some((*n, *m)),
            _ => None,
        })
        .collect()
}

fn unsubscribes(calls: &[Call]) -> Vec<(NodeId, MailboxId)> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::Unsubscribe(n, m) => Some((*n, *m)),
            _ => None,
        })
        .collect()
}

/// My mailboxes over the push horizon that take a wake subscription
/// (my rescue device's apart, R52), nearest day first.
fn horizon(core: &Core) -> Vec<(MailboxId, u32)> {
    let today = barking_core::mailbox::day_of(NOW);
    let days: Vec<u32> = (today..=today + crate::push::HORIZON_DAYS).collect();
    core.own_wake_mailboxes(&days).unwrap()
}

#[tokio::test(start_paused = true)]
async fn wake_subscriptions_prefer_v4_responsibles() {
    // A receipt lives 7 days: only protocol 4 nodes ever hold it, so only
    // they can wake for it. The three best-ranked responsibles of the
    // awaited mailbox speak 3 (met by the fetch); the two protocol 4 ones
    // take the subscriptions, one protocol 3 node completes them.
    let (_dir, mut core, mut net) = setup();
    let (_, m) = message(&mut core);
    assert!(
        core.awaited_ack_mailboxes(NOW)
            .unwrap()
            .iter()
            .any(|(a, _)| *a == m)
    );
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    assert_eq!(r.len(), crate::RESPONSIBLES);
    rank_first(&mut core, &r[..3]);
    net.v3.extend(r[..3].iter().copied());
    sync(&mut core, &net, push_opts()).await;
    let acks: HashSet<NodeId> = subscribes_of(&net.calls(), SubKind::Acks)
        .into_iter()
        .filter(|(_, mb)| *mb == m)
        .map(|(n, _)| n)
        .collect();
    assert_eq!(acks.len(), crate::push::WAKE_NODES, "{acks:?}");
    assert!(acks.contains(&r[3]) && acks.contains(&r[4]), "{acks:?}");
    assert_eq!(acks.iter().filter(|n| r[..3].contains(n)).count(), 1);
}

#[tokio::test(start_paused = true)]
async fn message_wake_subscriptions_prefer_v4_responsibles() {
    // Today's own mailbox, fetched by the sync: its three best-ranked
    // responsibles speak 3.
    let (_dir, mut core, mut net) = setup();
    let m = horizon(&core)[0].0;
    assert!(
        core.watched_mailbox_groups(NOW)
            .unwrap()
            .sessions
            .contains(&m)
            || core.watched_mailbox_groups(NOW).unwrap().intro.contains(&m)
    );
    let r = load(&mut core).view.responsibles_by_score(&m, NOW);
    assert_eq!(r.len(), crate::RESPONSIBLES);
    rank_first(&mut core, &r[..3]);
    net.v3.extend(r[..3].iter().copied());
    sync(&mut core, &net, push_opts()).await;
    let subs: HashSet<NodeId> = subscribes_of(&net.calls(), SubKind::Messages)
        .into_iter()
        .filter(|(_, mb)| *mb == m)
        .map(|(n, _)| n)
        .collect();
    assert_eq!(subs.len(), crate::push::WAKE_NODES, "{subs:?}");
    assert!(subs.contains(&r[3]) && subs.contains(&r[4]), "{subs:?}");
    assert_eq!(subs.iter().filter(|n| r[..3].contains(n)).count(), 1);
}

#[tokio::test(start_paused = true)]
async fn push_stage_runs_after_maintenance_and_saves_state() {
    let (_dir, mut core, net) = setup();
    let report = sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    let subs = subscribes_of(&calls, SubKind::Messages);
    let wanted = horizon(&core);
    assert!(!wanted.is_empty());
    assert_eq!(
        subs.len(),
        wanted.len() * crate::push::WAKE_NODES,
        "{subs:?}"
    );
    // Plus the mailbox where Bob's reply awaits its ack.
    let awaited = core.awaited_ack_mailboxes(NOW).unwrap();
    let acks = subscribes_of(&calls, SubKind::Acks);
    assert_eq!(acks.len(), awaited.len() * crate::push::WAKE_NODES);
    assert_eq!(report.subscribed, subs.len() + acks.len());
    assert_eq!(report.unsubscribed, 0);
    // After the lookups of the maintenance, before the closings.
    let finds = positions_of(&calls, |c| matches!(c, Call::Find(..)));
    let firsts = positions_of(&calls, |c| matches!(c, Call::Subscribe(..)));
    let closes = end_closes(&calls, &rescue_of(&core));
    assert!(report.maintenance_done);
    assert!(finds.last().unwrap() < &firsts[0]);
    assert!(firsts.last().unwrap() < &closes[0]);
    // Nearest day first: the first subscriptions are for today's mailboxes.
    assert_eq!(subs[0].1, wanted[0].0);
    // Each one went to a responsible of its mailbox, and is kept.
    let st = push_state(&core);
    assert_eq!(
        st.config_hash,
        Some(PushState::config_hash_of(&push_config()))
    );
    let view = load(&mut core).view;
    for (mailbox, day) in &wanted {
        let b = &st.subs[&(*mailbox, SubKind::Messages)];
        assert_eq!(b.day, *day);
        assert_eq!(b.nodes.len(), crate::push::WAKE_NODES);
        let responsibles = view.responsibles(mailbox, NOW);
        assert!(b.nodes.iter().all(|(n, _)| responsibles.contains(n)));
    }
    // A second sync has nothing left to do.
    net.calls.lock().unwrap().clear();
    let report = sync(&mut core, &net, push_opts()).await;
    assert!(subscribes(&net.calls()).is_empty());
    assert_eq!((report.subscribed, report.unsubscribed), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn push_stage_subscribes_awaited_ack_mailboxes() {
    let (_dir, mut core, ack) = subject_with_ack(NOW);
    let mut net = setup_with(&mut core);
    // Bob's reply awaits Alice's receipt in its mailbox.
    let awaited = core.awaited_ack_mailboxes(NOW).unwrap();
    assert_eq!(awaited.len(), 1);
    let (reply, day) = awaited[0];
    sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    let acks = subscribes_of(&calls, SubKind::Acks);
    assert_eq!(acks.len(), crate::push::WAKE_NODES, "{acks:?}");
    assert!(acks.iter().all(|(_, m)| *m == reply));
    // Not one of Bob's mailboxes: never subscribed for messages.
    assert!(
        !subscribes_of(&calls, SubKind::Messages)
            .iter()
            .any(|(_, m)| *m == reply)
    );
    let st = push_state(&core);
    let b = &st.subs[&(reply, SubKind::Acks)];
    assert_eq!(b.day, day);
    let holders: BTreeSet<NodeId> = b.nodes.iter().map(|(n, _)| *n).collect();
    assert_eq!(holders.len(), crate::push::WAKE_NODES);
    // The receipt arrives: the next sync fetches it, then cancels the acks
    // subscriptions of the mailbox, and only those.
    net.mailbox_items.entry(reply).or_default().push(ack);
    net.calls.lock().unwrap().clear();
    let report = sync(&mut core, &net, push_opts()).await;
    assert!(
        report
            .received
            .iter()
            .any(|o| matches!(o, ReceiveOutcome::AckReceived { .. }))
    );
    assert!(core.awaited_ack_mailboxes(NOW).unwrap().is_empty());
    let calls = net.calls();
    let cancelled: BTreeSet<NodeId> = unsubscribes(&calls)
        .iter()
        .filter(|(_, m)| *m == reply)
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(cancelled, holders);
    assert_eq!(report.unsubscribed, holders.len());
    assert!(subscribes(&calls).is_empty());
    let st = push_state(&core);
    assert!(!st.subs.contains_key(&(reply, SubKind::Acks)));
    assert!(st.subs.keys().all(|(_, k)| *k == SubKind::Messages));
}

#[tokio::test(start_paused = true)]
async fn no_push_config_sends_nothing_when_state_empty() {
    let (_dir, mut core, net) = setup();
    let report = sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    assert!(subscribes(&calls).is_empty() && unsubscribes(&calls).is_empty());
    assert_eq!((report.subscribed, report.unsubscribed), (0, 0));
    assert_eq!(
        core.transport_state(crate::push::PUSH_STATE_KEY).unwrap(),
        None
    );
}

/// Spec §6: instant notifications off in the preferences, with the app's
/// config still stored: the sync's effective config is none, so the held
/// subscriptions are cancelled and none is created.
#[tokio::test(start_paused = true)]
async fn full_sync_with_instant_off_cancels_subscriptions() {
    let (_dir, mut core, net) = setup();
    PushConfig::store(&mut core, Some(&push_config())).unwrap();
    let options = SyncOptions {
        push: PushConfig::effective(&core).unwrap(),
        ..opts()
    };
    let first = sync(&mut core, &net, options).await;
    assert!(first.subscribed > 0, "{first:?}");
    net.calls.lock().unwrap().clear();
    PushPrefs {
        instant: false,
        ..PushPrefs::default()
    }
    .store(&mut core)
    .unwrap();
    assert!(
        PushConfig::load(&core).unwrap().is_some(),
        "config stays stored"
    );
    let options = SyncOptions {
        push: PushConfig::effective(&core).unwrap(),
        ..opts()
    };
    assert!(options.push.is_none(), "instant off: no effective config");
    let report = sync(&mut core, &net, options).await;
    let calls = net.calls();
    assert_eq!(unsubscribes(&calls).len(), first.subscribed);
    assert_eq!(report.unsubscribed, first.subscribed);
    assert!(subscribes(&calls).is_empty());
    let st = push_state(&core);
    assert!(st.subs.is_empty() && st.config_hash.is_none());
}

#[tokio::test(start_paused = true)]
async fn push_off_unsubscribes_everything() {
    let (_dir, mut core, net) = setup();
    let first = sync(&mut core, &net, push_opts()).await;
    net.calls.lock().unwrap().clear();
    let report = sync(&mut core, &net, opts()).await;
    assert_eq!(unsubscribes(&net.calls()).len(), first.subscribed);
    assert_eq!(report.unsubscribed, first.subscribed);
    assert!(subscribes(&net.calls()).is_empty());
    let st = push_state(&core);
    assert!(st.subs.is_empty() && st.config_hash.is_none());
}

#[tokio::test(start_paused = true)]
async fn unsupported_node_is_noted_and_skipped() {
    // No node announces wake support: nothing is sent, every node the plan
    // picked is left out.
    let (_dir, mut core, mut net) = setup();
    net.no_wake = net.records.keys().copied().collect();
    let report = sync(&mut core, &net, push_opts()).await;
    assert!(subscribes(&net.calls()).is_empty());
    assert_eq!(report.subscribed, 0);
    let st = push_state(&core);
    assert!(!st.no_wake.is_empty());
    assert!(st.subs.values().all(|b| b.nodes.is_empty()));

    // Every node refuses with `Unsupported`: each is asked once, then left
    // out for the rest of the stage.
    let (_dir, mut core, mut net) = setup();
    for n in 0..NODES {
        net.refuse_subscribe
            .insert(id_of(n), ErrorReason::Unsupported);
    }
    let report = sync(&mut core, &net, push_opts()).await;
    let subs = subscribes(&net.calls());
    let asked: HashSet<NodeId> = subs.iter().map(|(n, _)| *n).collect();
    assert!(!asked.is_empty());
    assert_eq!(subs.len(), asked.len(), "{subs:?}");
    assert_eq!(report.subscribed, 0);
    let st = push_state(&core);
    assert!(asked.iter().all(|n| st.no_wake.contains_key(n)));

    // The next sync leaves them out of the plan altogether.
    net.calls.lock().unwrap().clear();
    sync(&mut core, &net, push_opts()).await;
    assert!(
        subscribes(&net.calls())
            .iter()
            .all(|(n, _)| !asked.contains(n))
    );
}

#[tokio::test(start_paused = true)]
async fn rate_limited_stops_the_stage() {
    let (_dir, mut core, mut net) = setup();
    for n in 0..NODES {
        net.refuse_subscribe
            .insert(id_of(n), ErrorReason::RateLimited);
    }
    let report = sync(&mut core, &net, push_opts()).await;
    assert_eq!(subscribes(&net.calls()).len(), 1);
    assert_eq!(report.subscribed, 0);
    // No node is left out for a rate limit.
    assert!(push_state(&core).no_wake.is_empty());
}

#[tokio::test(start_paused = true)]
async fn pow_budget_exhausted_stops_the_stage() {
    let (_dir, mut core, mut net) = setup();
    // Enough for the first copy and two subscriptions, not more.
    net.pow_cost = 10;
    let report = sync(
        &mut core,
        &net,
        SyncOptions {
            pow_budget: 50,
            ..push_opts()
        },
    )
    .await;
    let spent_on_deposits = 10 * (report.first_copies + report.extra_copies) as u64;
    let expected = ((50 - spent_on_deposits) / 10) as usize;
    assert_eq!(report.subscribed, expected);
    assert_eq!(subscribes(&net.calls()).len(), expected + 1);
    assert_eq!(
        push_state(&core)
            .subs
            .values()
            .map(|b| b.nodes.len())
            .sum::<usize>(),
        expected
    );
}

#[tokio::test(start_paused = true)]
async fn over_deadline_skips_the_stage() {
    let (_dir, mut core, mut net) = setup();
    // The receipt's deposit (no proof of work: it may use the whole
    // sync) runs past the deadline.
    net.deposit_delay = Duration::from_secs(3);
    let report = sync(
        &mut core,
        &net,
        SyncOptions {
            deadline: Duration::from_millis(2500),
            ..push_opts()
        },
    )
    .await;
    assert!(subscribes(&net.calls()).is_empty());
    assert_eq!(report.subscribed, 0);
    assert_eq!(
        core.transport_state(crate::push::PUSH_STATE_KEY).unwrap(),
        None
    );
}

/// Replaces `core`'s view by entries without any record: the 11 test
/// nodes known by hand at their address, plus `extra` more, all confirmed.
fn recordless_view(core: &mut Core, net: &Net, extra: u8) {
    let mut state = NetState::new(true);
    for (id, r) in &net.records {
        state.view.add_manual(*id, r.addrs()[0], NOW);
        state.view.confirm(id, NOW);
    }
    for i in 0..extra {
        let id = NodeId([0xF0 ^ i; 32]);
        state
            .view
            .add_manual(id, crate::test_support::addr(9, 9, i).into(), NOW);
        state.view.confirm(&id, NOW);
    }
    state.save(core).unwrap();
}

#[tokio::test(start_paused = true)]
async fn cold_start_view_without_records_skips_the_stage_but_push_off_cancels() {
    let (_dir, mut core, net) = setup();
    let first = sync(&mut core, &net, push_opts()).await;
    assert!(first.subscribed > 0);
    let before = push_state(&core);
    // Cold start: 23 entries, none with a record (more than `SMALL_VIEW`:
    // the size of the view is no proof of a ranking).
    recordless_view(&mut core, &net, 12);
    assert!(load(&mut core).view.len() > crate::SMALL_VIEW);
    // Push on, same configuration or a new token: nothing is sent, the
    // state stays.
    let new_token = SyncOptions {
        push: Some(PushConfig {
            apns_token: vec![0xCD; 32],
            ..push_config()
        }),
        ..opts()
    };
    for o in [push_opts(), new_token] {
        net.calls.lock().unwrap().clear();
        let report = sync(&mut core, &net, o).await;
        let calls = net.calls();
        assert!(subscribes(&calls).is_empty() && unsubscribes(&calls).is_empty());
        assert_eq!((report.subscribed, report.unsubscribed), (0, 0));
        assert_eq!(push_state(&core), before);
        assert!(
            !load(&mut core)
                .view
                .entries()
                .any(|(_, e)| e.record.is_some())
        );
    }
    // Push off on the same view: the subscriptions are cancelled all the same.
    net.calls.lock().unwrap().clear();
    let report = sync(&mut core, &net, opts()).await;
    assert_eq!(unsubscribes(&net.calls()).len(), first.subscribed);
    assert_eq!(report.unsubscribed, first.subscribed);
    let st = push_state(&core);
    assert!(st.subs.is_empty() && st.config_hash.is_none());
}

#[tokio::test(start_paused = true)]
async fn token_change_unsubscribes_then_resubscribes_in_one_sync() {
    let (_dir, mut core, net) = setup();
    let first = sync(&mut core, &net, push_opts()).await;
    let old = push_state(&core);
    let cfg = PushConfig {
        apns_token: vec![0xCD; 32],
        ..push_config()
    };
    net.calls.lock().unwrap().clear();
    let report = sync(
        &mut core,
        &net,
        SyncOptions {
            push: Some(cfg.clone()),
            ..opts()
        },
    )
    .await;
    let calls = net.calls();
    let unsubs = positions_of(&calls, |c| matches!(c, Call::Unsubscribe(..)));
    let subs = positions_of(&calls, |c| matches!(c, Call::Subscribe(..)));
    assert_eq!(unsubs.len(), first.subscribed);
    assert_eq!(subs.len(), first.subscribed);
    assert!(unsubs.last().unwrap() < &subs[0]);
    assert_eq!(
        (report.unsubscribed, report.subscribed),
        (first.subscribed, first.subscribed)
    );
    // `apply_config` ran: the new hash, fresh secrets.
    let st = push_state(&core);
    assert_eq!(st.config_hash, Some(PushState::config_hash_of(&cfg)));
    assert_eq!(st.subs.len(), old.subs.len());
    for (m, b) in &st.subs {
        assert_eq!(b.nodes.len(), crate::push::WAKE_NODES);
        assert!(b.nodes.iter().all(|n| !old.subs[m].nodes.contains(n)));
    }
}

#[tokio::test(start_paused = true)]
async fn unreached_unsubscribe_is_kept_and_retried() {
    let (_dir, mut core, mut net) = setup();
    let first = sync(&mut core, &net, push_opts()).await;
    let before = push_state(&core);
    let holder = before.subs.values().next().unwrap().nodes[0].0;
    let holder_subs = held_on(&core, holder).len();
    assert!(holder_subs > 0);
    // An expired subscription on the same node: never worth keeping.
    let mut st = before.clone();
    let today = barking_core::mailbox::day_of(NOW);
    st.subs.insert(
        (MailboxId([0xEE; 16]), SubKind::Messages),
        crate::push::BoxSubs {
            day: today - 2,
            nodes: vec![(holder, [3; 32])],
        },
    );
    st.save(&mut core).unwrap();
    // Push off while the node is unreachable: everything else is
    // cancelled, its subscriptions are kept, the configuration is cleared.
    net.down.insert(holder);
    net.calls.lock().unwrap().clear();
    let report = sync(&mut core, &net, opts()).await;
    assert_eq!(report.unsubscribed, first.subscribed - holder_subs);
    let st = push_state(&core);
    assert_eq!(st.config_hash, None);
    assert!(st.subs.is_empty());
    assert_eq!(held_on(&core, holder).len(), holder_subs);
    assert!(
        st.leaving
            .values()
            .all(|b| b.nodes == vec![(holder, b.nodes[0].1)])
    );
    assert!(
        !st.leaving
            .contains_key(&(MailboxId([0xEE; 16]), SubKind::Messages))
    );
    let kept = core
        .transport_state(crate::push::PUSH_STATE_KEY)
        .unwrap()
        .unwrap();

    // The node is back, push still off: the next sync cancels them.
    net.down.clear();
    net.calls.lock().unwrap().clear();
    let report = sync(&mut core, &net, opts()).await;
    assert_eq!(report.unsubscribed, holder_subs);
    assert!(unsubscribes(&net.calls()).iter().all(|(n, _)| *n == holder));
    assert_eq!(push_state(&core).held().count(), 0);

    // Or push comes back on: they are cancelled first, then the mailboxes
    // subscribed afresh.
    core.set_transport_state(crate::push::PUSH_STATE_KEY, &kept)
        .unwrap();
    net.calls.lock().unwrap().clear();
    let report = sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    let unsubs = positions_of(&calls, |c| matches!(c, Call::Unsubscribe(..)));
    let subs = positions_of(&calls, |c| matches!(c, Call::Subscribe(..)));
    assert_eq!(
        (unsubs.len(), report.unsubscribed),
        (holder_subs, holder_subs)
    );
    assert!(unsubs.last().unwrap() < &subs[0]);
    assert_eq!(report.subscribed, first.subscribed);
}

/// Every subscription `core` says `node` may hold, one entry per mailbox
/// and kind.
fn held_on(core: &Core, node: NodeId) -> Vec<(MailboxId, SubKind)> {
    push_state(core)
        .held()
        .flat_map(|(key, b)| {
            let here = b.nodes.iter().filter(|(n, _)| *n == node).count();
            std::iter::repeat_n(*key, here)
        })
        .collect()
}

/// The receipt came, so the mailbox where it was awaited is wanted no more,
/// but a node holding its subscription is down: the subscription still
/// counts as held there, and the next syncs cancel it.
#[tokio::test(start_paused = true)]
async fn unreached_cancel_of_an_unwanted_mailbox_is_kept_and_retried() {
    let (_dir, mut core, ack) = subject_with_ack(NOW);
    let mut net = setup_with(&mut core);
    let (reply, _) = core.awaited_ack_mailboxes(NOW).unwrap()[0];
    let key = (reply, SubKind::Acks);
    sync(&mut core, &net, push_opts()).await;
    let holder = push_state(&core).subs[&key].nodes[0].0;
    net.mailbox_items.entry(reply).or_default().push(ack);
    net.down.insert(holder);
    for _ in 0..2 {
        sync(&mut core, &net, push_opts()).await;
        assert!(core.awaited_ack_mailboxes(NOW).unwrap().is_empty());
        assert!(held_on(&core, holder).contains(&key), "still held there");
        let elsewhere = push_state(&core)
            .held()
            .filter(|(k, _)| **k == key)
            .flat_map(|(_, b)| b.nodes.clone())
            .filter(|(n, _)| *n != holder)
            .count();
        assert_eq!(elsewhere, 0, "the others acknowledged");
    }
    // The node is back: cancelled, then nothing is left to do.
    net.down.clear();
    net.calls.lock().unwrap().clear();
    sync(&mut core, &net, push_opts()).await;
    assert!(unsubscribes(&net.calls()).contains(&(holder, reply)));
    assert!(!held_on(&core, holder).contains(&key));
    net.calls.lock().unwrap().clear();
    sync(&mut core, &net, push_opts()).await;
    assert!(unsubscribes(&net.calls()).is_empty());
}

/// A new token while a node is down: its subscriptions made with the old
/// configuration still count, are cancelled once it answers, and only then
/// is it subscribed again.
#[tokio::test(start_paused = true)]
async fn unreached_cancel_after_a_new_token_is_kept_and_retried() {
    let (_dir, mut core, mut net) = setup();
    sync(&mut core, &net, push_opts()).await;
    let holder = push_state(&core).subs.values().next().unwrap().nodes[0].0;
    let old = held_on(&core, holder);
    assert!(!old.is_empty());
    let new_token = || SyncOptions {
        push: Some(PushConfig {
            apns_token: vec![0xCD; 32],
            ..push_config()
        }),
        ..opts()
    };
    net.down.insert(holder);
    for _ in 0..2 {
        net.calls.lock().unwrap().clear();
        sync(&mut core, &net, new_token()).await;
        let st = push_state(&core);
        assert_eq!(
            st.config_hash,
            new_token().push.as_ref().map(PushState::config_hash_of)
        );
        assert_eq!(held_on(&core, holder), old, "still held there");
        assert!(subscribes(&net.calls()).iter().all(|(n, _)| *n != holder));
        // The push relay of the new configuration is never named to it.
        assert!(!st.subscribed_nodes().contains(&holder));
    }
    net.down.clear();
    net.calls.lock().unwrap().clear();
    sync(&mut core, &net, new_token()).await;
    let calls = net.calls();
    let cancelled = positions_of(
        &calls,
        |c| matches!(c, Call::Unsubscribe(n, _) if *n == holder),
    );
    let again = positions_of(
        &calls,
        |c| matches!(c, Call::Subscribe(n, ..) if *n == holder),
    );
    assert_eq!(cancelled.len(), old.len());
    assert!(again.iter().all(|s| cancelled.iter().all(|c| c < s)));
    // One subscription at most per mailbox and kind on a node.
    let mut now_held = held_on(&core, holder);
    let all = now_held.len();
    now_held.dedup();
    assert_eq!((now_held.len(), all), (again.len(), again.len()));
}

/// The nodes holding each current subscription of `core`: three distinct
/// ones per mailbox and kind wanted, none of them `except`.
fn assert_all_subscribed(core: &Core, except: &[NodeId]) {
    let st = push_state(core);
    let mut wanted: Vec<(MailboxId, SubKind)> = horizon(core)
        .into_iter()
        .map(|(m, _)| (m, SubKind::Messages))
        .collect();
    let awaited = core.awaited_ack_mailboxes(NOW).unwrap();
    wanted.extend(awaited.into_iter().map(|(m, _)| (m, SubKind::Acks)));
    for key in wanted {
        let b = st.subs.get(&key).expect("subscribed");
        let nodes: HashSet<NodeId> = b.nodes.iter().map(|(n, _)| *n).collect();
        assert_eq!(nodes.len(), crate::push::WAKE_NODES, "{key:?}");
        assert!(except.iter().all(|n| !nodes.contains(n)), "{key:?}");
    }
}

/// Nodes that owe a cancel and no longer answer, in the time an app's sync
/// gets (8 s) and a background one (25 s): everything is subscribed, the
/// bulletin is asked, and they cost one bounded wait together.
#[tokio::test(start_paused = true)]
async fn silent_nodes_owing_a_cancel_never_block_the_sync() {
    for secs in [8, 25] {
        let (_dir, mut core, mut net) = setup();
        let mut state = load(&mut core);
        let mut st = PushState::default();
        st.apply_config(Some(&push_config()), barking_core::mailbox::day_of(NOW));
        let silent: Vec<NodeId> = (0..5).map(|i| NodeId([0xF0 + i; 32])).collect();
        for (i, id) in silent.iter().enumerate() {
            let addr = crate::test_support::addr(9, 9, i as u8).into();
            state.view.add_manual(*id, addr, NOW);
            state.view.confirm(id, NOW);
            net.hang_connect.insert(*id);
            st.leaving.insert(
                (MailboxId([0xE0 + i as u8; 16]), SubKind::Messages),
                crate::push::BoxSubs {
                    day: barking_core::mailbox::day_of(NOW),
                    nodes: vec![(*id, [3; 32])],
                },
            );
        }
        state.save(&mut core).unwrap();
        st.save(&mut core).unwrap();
        let start = Instant::now();
        let options = SyncOptions {
            deadline: Duration::from_secs(secs),
            ..push_opts()
        };
        sync(&mut core, &net, options).await;
        assert_all_subscribed(&core, &silent);
        assert_eq!(push_state(&core).leaving.len(), silent.len(), "still owed");
        let calls = net.calls();
        assert!(calls.iter().any(|c| matches!(c, Call::Bulletin(_))));
        // Their cancels were still tried, once each.
        for id in &silent {
            let dials = calls.iter().filter(|c| **c == Call::Connect(*id)).count();
            assert_eq!(dials, 1);
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
    }
}

/// A new token, and a node that holds subscriptions of the old one but
/// never lets them be cancelled: silent, rate-limiting every wake request,
/// failing or not answering the request. In the same sync, another responsible takes its
/// place for every mailbox.
#[tokio::test(start_paused = true)]
async fn a_node_that_never_acknowledges_a_cancel_is_replaced() {
    for case in 0..4 {
        let (_dir, mut core, mut net) = setup();
        sync(&mut core, &net, push_opts()).await;
        let holder = push_state(&core).subs.values().next().unwrap().nodes[0].0;
        let old = held_on(&core, holder);
        match case {
            0 => drop(net.hang_connect.insert(holder)),
            1 => {
                net.refuse_unsubscribe
                    .insert(holder, ErrorReason::RateLimited);
                net.refuse_subscribe
                    .insert(holder, ErrorReason::RateLimited);
            }
            2 => drop(net.fail_unsubscribe.insert(holder)),
            _ => drop(net.hang_unsubscribe.insert(holder)),
        }
        let new = PushConfig {
            apns_token: vec![0xCD; 32],
            ..push_config()
        };
        let state = load(&mut core);
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut run = Run::new(&mut core, &net, state, NOW, deadline, SYNC_POW_BUDGET);
        run.push_stage(Some(&new), false).await;
        assert!(!run.over(), "case {case}: time left for the other stages");
        run.cancel_stage().await;
        assert!(!run.over(), "case {case}");
        drop(run);
        let st = push_state(&core);
        assert_eq!(st.config_hash, Some(PushState::config_hash_of(&new)));
        assert_all_subscribed(&core, &[holder]);
        assert_eq!(held_on(&core, holder), old, "case {case}: still counted");
        assert_eq!(
            st.leaving.values().map(|b| b.nodes.len()).sum::<usize>(),
            old.len()
        );
    }
}

/// Keeps only the first `n` test nodes in the view of `core`.
fn keep_nodes(core: &mut Core, net: &mut Net, n: usize) -> Vec<NodeId> {
    let mut state = NetState::new(true);
    let ids: Vec<NodeId> = (0..n).map(id_of).collect();
    for (i, id) in ids.iter().enumerate() {
        state.view.insert(record(i, NOW), NOW);
        state.view.confirm(id, NOW);
    }
    state.save(core).unwrap();
    net.records.retain(|id, _| ids.contains(id));
    ids
}

/// `core` subscribed with an earlier token: `count` mailboxes on each of
/// `nodes`, those wanted now included.
fn old_subscriptions(core: &mut Core, nodes: &[NodeId], count: u8) {
    let today = barking_core::mailbox::day_of(NOW);
    let old = PushConfig {
        apns_token: vec![0xCD; 32],
        ..push_config()
    };
    let mut st = PushState::default();
    st.apply_config(Some(&old), today);
    let mut boxes: Vec<MailboxId> = (0..count).map(|i| MailboxId([i; 16])).collect();
    for (slot, (m, _)) in boxes.iter_mut().rev().zip(horizon(core)) {
        *slot = m;
    }
    for (i, m) in boxes.into_iter().enumerate() {
        let nodes = nodes.iter().map(|n| (*n, [i as u8; 32])).collect();
        let subs = crate::push::BoxSubs { day: today, nodes };
        st.subs.insert((m, SubKind::Messages), subs);
    }
    st.save(core).unwrap();
}

/// How many subscriptions each node should hold.
fn wanted_count(core: &Core) -> usize {
    horizon(core).len() + core.awaited_ack_mailboxes(NOW).unwrap().len()
}

/// A new token with many old subscriptions on few healthy nodes, which
/// limit the requests as real ones do: a long list of cancels is no silence
/// and leaves room under the limit. The first sync, the app's 8 s or 25 s,
/// makes every new subscription and asks the bulletin, also with a node
/// among them that no longer answers cancels; the next ones end the
/// cancels.
#[tokio::test(start_paused = true)]
async fn a_long_cancel_list_never_costs_a_healthy_node_its_subscriptions() {
    for (count, millis) in [(60, 50), (60, 10), (170, 10)] {
        for (secs, silent) in [(25, false), (8, false), (25, true), (8, true)] {
            let case = format!("{count} old, {millis} ms, {secs} s, silent {silent}");
            let (_dir, mut core, mut net) = setup();
            let nodes = keep_nodes(&mut core, &mut net, 3);
            net.wake_delay = Duration::from_millis(millis);
            net.wake_limit = true;
            let healthy = if silent {
                net.hang_unsubscribe.insert(nodes[0]);
                &nodes[1..]
            } else {
                &nodes[..]
            };
            old_subscriptions(&mut core, &nodes, count);
            let options = || SyncOptions {
                deadline: Duration::from_secs(secs),
                ..push_opts()
            };
            let report = sync(&mut core, &net, options()).await;
            let wanted = wanted_count(&core);
            // Nobody can replace the silent one, which still takes
            // subscriptions: it gets its own at the end.
            assert_eq!(report.subscribed, wanted * nodes.len(), "{case}");
            for b in push_state(&core).subs.values() {
                let on: HashSet<NodeId> = b.nodes.iter().map(|(n, _)| *n).collect();
                assert_eq!(on, nodes.iter().copied().collect(), "{case}");
            }
            let calls = net.calls();
            assert!(
                calls.iter().any(|c| matches!(c, Call::Bulletin(_))),
                "{case}"
            );
            // The sessions of the healthy nodes serve it all.
            let wake = positions_of(&calls, |c| {
                matches!(c, Call::Unsubscribe(..) | Call::Subscribe(..))
            });
            let stage = &calls[wake[0]..=wake[wake.len() - 1]];
            for n in healthy {
                assert!(!stage.contains(&Call::Connect(*n)), "{case}: dialled again");
            }
            let mut cancelled = report.unsubscribed;
            for _ in 0..3 {
                tokio::time::sleep(Duration::from_secs(15)).await;
                cancelled += sync(&mut core, &net, options()).await.unsubscribed;
            }
            assert_eq!(cancelled, usize::from(count) * healthy.len(), "{case}");
        }
    }
}

/// `RateLimited` to a cancel means "not now": the node still takes the new
/// subscriptions.
#[tokio::test(start_paused = true)]
async fn a_rate_limited_cancel_leaves_the_node_its_subscriptions() {
    let (_dir, mut core, mut net) = setup();
    let nodes = keep_nodes(&mut core, &mut net, 3);
    for n in &nodes {
        net.refuse_unsubscribe.insert(*n, ErrorReason::RateLimited);
    }
    old_subscriptions(&mut core, &nodes, 60);
    let report = sync(&mut core, &net, push_opts()).await;
    assert_eq!(report.subscribed, wanted_count(&core) * nodes.len());
    assert_eq!(report.unsubscribed, 0);
    assert_eq!(push_state(&core).owing_nodes().len(), nodes.len());
}

/// Nodes that take 1.9 s to answer, one of three or all of them: the others
/// are subscribed first, the slow ones get some at each sync, and the
/// bulletin is asked in each of the app's syncs, with cancels owed or not.
#[tokio::test(start_paused = true)]
async fn slow_nodes_are_subscribed_last_and_never_cost_the_bulletin() {
    for (slow, owing) in [(1, true), (3, true), (1, false), (3, false)] {
        let case = format!("{slow} slow, owing {owing}");
        let (_dir, mut core, mut net) = setup();
        let nodes = keep_nodes(&mut core, &mut net, 3);
        net.wake_delay = Duration::from_millis(10);
        for n in &nodes[..slow] {
            net.wake_delay_on.insert(*n, Duration::from_millis(1_900));
        }
        if owing {
            old_subscriptions(&mut core, &nodes, 60);
        }
        for round in 0..4 {
            net.calls.lock().unwrap().clear();
            let options = SyncOptions {
                deadline: Duration::from_secs(8),
                ..push_opts()
            };
            let report = sync(&mut core, &net, options).await;
            let calls = net.calls();
            assert!(
                calls.iter().any(|c| matches!(c, Call::Bulletin(_))),
                "{case}, sync {round}"
            );
            assert!(report.subscribed > 0, "{case}, sync {round}");
            let st = push_state(&core);
            for n in &nodes[slow..] {
                let on = |b: &&crate::push::BoxSubs| b.nodes.iter().any(|(h, _)| h == n);
                let held = st.subs.values().filter(on).count();
                assert_eq!(held, wanted_count(&core), "{case}, sync {round}");
            }
        }
    }
}

/// The proof of work is this device's time: a slow phone does not make the
/// nodes slow, whatever is left of the sync.
#[tokio::test(start_paused = true)]
async fn a_long_proof_does_not_make_a_node_slow() {
    let (_dir, mut core, mut net) = setup();
    let nodes = keep_nodes(&mut core, &mut net, 3);
    net.wake_delay = Duration::from_millis(10);
    net.proof_delay = Duration::from_millis(1_100);
    let state = load(&mut core);
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut run = Run::new(&mut core, &net, state, NOW, deadline, SYNC_POW_BUDGET);
    run.push_stage(Some(&push_config()), false).await;
    assert!(run.wake_slow.is_empty());
    assert_eq!(run.report.subscribed, wanted_count(run.core) * nodes.len());
}

/// Every responsible takes 2.5 s per request and owes cancels, which it
/// never answers in time: with nobody to replace them, they are subscribed
/// all the same, some at each of the app's syncs, once the bulletin was
/// asked.
#[tokio::test(start_paused = true)]
async fn slow_nodes_that_owe_cancels_are_subscribed_when_nobody_else_is_left() {
    let (_dir, mut core, mut net) = setup();
    let nodes = keep_nodes(&mut core, &mut net, 3);
    net.wake_delay = Duration::from_millis(2_500);
    old_subscriptions(&mut core, &nodes, 60);
    let mut held = 0;
    for round in 0..4 {
        net.calls.lock().unwrap().clear();
        let options = SyncOptions {
            deadline: Duration::from_secs(8),
            ..push_opts()
        };
        let report = sync(&mut core, &net, options).await;
        let calls = net.calls();
        assert!(report.subscribed > 0, "sync {round}");
        let asked = positions_of(&calls, |c| matches!(c, Call::Bulletin(_)));
        let made = positions_of(&calls, |c| matches!(c, Call::Subscribe(..)));
        assert!(!asked.is_empty(), "sync {round}");
        assert!(made.len() < 2 || asked[0] < made[1], "sync {round}");
        let now_held: usize = push_state(&core).subs.values().map(|b| b.nodes.len()).sum();
        assert!(now_held > held, "sync {round}: what was made stays");
        held = now_held;
    }
}

/// The same with a node that no longer answers at all: it does not take the
/// time of the others.
#[tokio::test(start_paused = true)]
async fn a_dead_node_does_not_take_the_last_tries_of_the_slow_ones() {
    let (_dir, mut core, mut net) = setup();
    let nodes = keep_nodes(&mut core, &mut net, 3);
    net.wake_delay = Duration::from_millis(2_500);
    net.hang_connect.insert(nodes[0]);
    old_subscriptions(&mut core, &nodes, 60);
    let state = load(&mut core);
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut run = Run::new(&mut core, &net, state, NOW, deadline, SYNC_POW_BUDGET);
    run.push_stage(Some(&push_config()), false).await;
    run.cancel_stage().await;
    assert_eq!(run.report.subscribed, 0);
    let start = Instant::now();
    run.push_stage(Some(&push_config()), true).await;
    assert!(run.report.subscribed > 0);
    assert!(run.bulletin_asked);
    // A bounded round: what it began may still be answered.
    let most = WAKE_LAST_ROUND + WAKE_LAST_SILENCE;
    assert!(start.elapsed() <= most, "{:?}", start.elapsed());
}

/// A relay silent in one sync keeps the subscriptions it holds: others
/// stand in for it, and it is not cancelled once it answers again.
#[tokio::test(start_paused = true)]
async fn a_relay_left_out_keeps_its_subscriptions() {
    let (_dir, mut core, net) = setup();
    sync(&mut core, &net, push_opts()).await;
    let before = push_state(&core);
    let silent = *before.subscribed_nodes().iter().min().unwrap();
    let held = |push: &PushState| {
        let nodes = push.subs.iter().flat_map(|(k, b)| {
            let mine = b.nodes.iter().filter(|(n, _)| *n == silent);
            mine.map(move |(_, secret)| (*k, *secret))
        });
        nodes.collect::<HashSet<_>>()
    };
    let kept = held(&before);
    assert!(!kept.is_empty());
    for left_out in [true, false] {
        let state = load(&mut core);
        let deadline = Instant::now() + SYNC_DEADLINE;
        let mut run = Run::new(&mut core, &net, state, NOW, deadline, SYNC_POW_BUDGET);
        if left_out {
            run.left_out.insert(silent);
        }
        run.push_stage(Some(&push_config()), false).await;
        assert_eq!(run.report.subscribed > 0, left_out, "stand-ins, once");
        let push = push_state(&core);
        assert_eq!(held(&push), kept, "left out: {left_out}");
        assert!(!push.owing_nodes().contains(&silent));
    }
    // The places are back to what one plan gives.
    let total = |push: &PushState| push.subs.values().map(|b| b.nodes.len()).sum::<usize>();
    assert_eq!(total(&push_state(&core)), total(&before));
}

/// A relay left out as silent is not dialled for its cancels either: it
/// still owes them, for a later sync.
#[tokio::test(start_paused = true)]
async fn a_relay_left_out_keeps_its_cancels_for_later() {
    let (_dir, mut core, mut net) = setup();
    let nodes = keep_nodes(&mut core, &mut net, 3);
    old_subscriptions(&mut core, &nodes, 2);
    let state = load(&mut core);
    let mut push = push_state(&core);
    push.apply_config(Some(&push_config()), barking_core::mailbox::day_of(NOW));
    let deadline = Instant::now() + SYNC_DEADLINE;
    let mut run = Run::new(&mut core, &net, state, NOW, deadline, SYNC_POW_BUDGET);
    run.left_out.insert(nodes[0]);
    assert!(run.cancel_round(&mut push, None).await);
    assert!(!run.cancel_failed.contains(&nodes[0]));
    assert!(!net.calls().contains(&Call::Connect(nodes[0])));
    assert!(net.calls().contains(&Call::Connect(nodes[1])));
    assert_eq!(push.owing_nodes(), HashSet::from([nodes[0]]));
}

/// The round's time is checked again after a dial: a slow one is not
/// followed by a request, and the session is kept.
#[tokio::test(start_paused = true)]
async fn no_cancel_starts_after_a_dial_that_outlasts_the_round() {
    let (_dir, mut core, mut net) = setup();
    let nodes = keep_nodes(&mut core, &mut net, 3);
    net.connect_delay = Duration::from_millis(1_900);
    net.wake_delay = Duration::from_millis(1_900);
    old_subscriptions(&mut core, &nodes, 60);
    let state = load(&mut core);
    let mut push = push_state(&core);
    push.apply_config(Some(&push_config()), barking_core::mailbox::day_of(NOW));
    let planned = nodes
        .iter()
        .map(|n| (MailboxId([0; 16]), SubKind::Messages, *n))
        .collect();
    let start = Instant::now();
    let deadline = start + Duration::from_secs(4);
    let mut run = Run::new(&mut core, &net, state, NOW, deadline, SYNC_POW_BUDGET);
    assert!(run.cancel_round(&mut push, Some(&planned)).await);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(run.conns.len(), nodes.len());
    assert!(run.cancel_failed.is_empty());
    assert!(unsubscribes(&net.calls()).is_empty());
}

/// Dozens of silent nodes that owe a cancel: never dialled all at once, and
/// still a bounded wait.
#[tokio::test(start_paused = true)]
async fn cancels_dial_a_few_nodes_at_a_time() {
    let (_dir, mut core, mut net) = setup();
    let mut state = load(&mut core);
    let mut st = PushState::default();
    let today = barking_core::mailbox::day_of(NOW);
    for i in 0..60u8 {
        let id = NodeId([0x80 + i; 32]);
        let addr = crate::test_support::addr(9, 9, i).into();
        state.view.add_manual(id, addr, NOW);
        net.hang_connect.insert(id);
        st.leaving.insert(
            (MailboxId([i; 16]), SubKind::Messages),
            crate::push::BoxSubs {
                day: today,
                nodes: vec![(id, [3; 32])],
            },
        );
    }
    st.save(&mut core).unwrap();
    let start = Instant::now();
    let deadline = start + Duration::from_secs(25);
    let mut run = Run::new(&mut core, &net, state, NOW, deadline, SYNC_POW_BUDGET);
    run.cancel_stage().await;
    drop(run);
    let most = net.dialling.lock().unwrap().1;
    assert!((8..=16).contains(&most), "{most} dials at once");
    assert!(start.elapsed() < Duration::from_secs(8));
}

/// A protocol 3 node took the place of a newer one that never acknowledges
/// a cancel: the next sync keeps it there instead of cancelling and
/// subscribing it again.
#[tokio::test(start_paused = true)]
async fn an_older_replacement_is_kept_by_the_next_sync() {
    let (_dir, mut core, mut net) = setup();
    let nodes = keep_nodes(&mut core, &mut net, 5);
    let (stuck, old) = (nodes[0], [nodes[3], nodes[4]]);
    net.fail_unsubscribe.insert(stuck);
    let mut st = PushState::default();
    st.leaving.insert(
        (MailboxId([0xEE; 16]), SubKind::Messages),
        crate::push::BoxSubs {
            day: barking_core::mailbox::day_of(NOW),
            nodes: vec![(stuck, [3; 32])],
        },
    );
    st.save(&mut core).unwrap();
    let mut first = None;
    for round in 0..2 {
        net.calls.lock().unwrap().clear();
        let state = load(&mut core);
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut run = Run::new(&mut core, &net, state, NOW, deadline, SYNC_POW_BUDGET);
        run.short_lived.extend(old);
        run.push_stage(Some(&push_config()), false).await;
        run.cancel_stage().await;
        drop(run);
        assert_all_subscribed(&core, &[stuck]);
        let subs = push_state(&core).subs;
        let first = first.get_or_insert(subs.clone());
        assert!(*first == subs, "round {round}: moved");
        if round == 1 {
            let calls = net.calls();
            assert!(subscribes(&calls).is_empty(), "subscribed again");
            assert!(unsubscribes(&calls).iter().all(|(n, _)| *n == stuck));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn push_stage_leaves_scores_and_log_alone() {
    let (_dir, mut core, mut net) = setup();
    // Some nodes unreachable, others refusing: nothing of it is scored.
    net.down.insert(id_of(0));
    net.refuse_connect.insert(id_of(1));
    net.refuse_subscribe
        .insert(id_of(2), ErrorReason::MailboxFull);
    net.refuse_subscribe
        .insert(id_of(3), ErrorReason::Unsupported);
    let scores =
        |core: &mut Core| -> Vec<f32> { (0..NODES).map(|n| score_of(core, &id_of(n))).collect() };
    let before = scores(&mut core);
    let log_before = core.transparency_log(10_000).unwrap().len();
    let cfg = push_config();
    let mut run = run_on(&mut core, &net);
    run.push_stage(Some(&cfg), false).await;
    assert!(run.report.subscribed > 0);
    run.push_stage(None, false).await;
    assert!(run.report.unsubscribed > 0);
    run.save();
    drop(run);
    assert!(subscribes(&net.calls()).iter().any(|(n, _)| *n == id_of(2)));
    assert_eq!(scores(&mut core), before);
    assert_eq!(core.transparency_log(10_000).unwrap().len(), log_before);
}

#[tokio::test(start_paused = true)]
async fn failed_node_is_skipped_for_the_rest_of_the_stage() {
    let (_dir, mut core, mut net) = setup();
    let wanted = horizon(&core);
    let view = load(&mut core).view;
    let x = view.responsibles_by_score(&wanted[0].0, NOW)[0];
    // Its connections are refused: dialled at most once in the whole sync.
    net.refuse_connect.insert(x);
    let report = sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    assert!(!subscribes(&calls).iter().any(|(n, _)| *n == x));
    assert!(calls.iter().filter(|c| **c == Call::Connect(x)).count() <= 1);
    assert!(report.subscribed > 0);
    // Not left out: a node that cannot be reached is tried again next sync.
    assert!(!push_state(&core).no_wake.contains_key(&x));
}

#[tokio::test(start_paused = true)]
async fn full_refusals_fall_through_to_the_next_responsible() {
    let (_dir, mut core, mut net) = setup();
    let wanted = horizon(&core);
    let ranked = load(&mut core)
        .view
        .responsibles_by_score(&wanted[0].0, NOW);
    let (node_full, mailbox_full) = (ranked[0], ranked[1]);
    net.refuse_subscribe
        .insert(node_full, ErrorReason::NodeFull);
    net.refuse_subscribe
        .insert(mailbox_full, ErrorReason::MailboxFull);
    sync(&mut core, &net, push_opts()).await;
    let st = push_state(&core);
    // Each mailbox is completed, in the same run, by the next responsibles.
    let view = load(&mut core).view;
    for (mailbox, _) in &wanted {
        let expected: BTreeSet<NodeId> = view
            .responsibles_by_score(mailbox, NOW)
            .into_iter()
            .filter(|n| *n != node_full && *n != mailbox_full)
            .take(crate::push::WAKE_NODES)
            .collect();
        let got: BTreeSet<NodeId> = st.subs[&(*mailbox, SubKind::Messages)]
            .nodes
            .iter()
            .map(|(n, _)| *n)
            .collect();
        assert_eq!(got, expected, "{mailbox:?}");
    }
    // A full node is left out as a whole; a full mailbox only for that
    // mailbox, in that run.
    assert!(st.no_wake.contains_key(&node_full));
    assert!(!st.no_wake.contains_key(&mailbox_full));
    let calls = net.calls();
    let to = |node: NodeId| {
        subscribes(&calls)
            .iter()
            .filter(|(n, _)| *n == node)
            .count()
    };
    assert_eq!(to(node_full), 1, "left out after its first NodeFull");
    assert!(to(mailbox_full) > 1, "tried again for the other mailboxes");
}

/// This device's intro mailbox for today.
fn today_intro(core: &Core) -> MailboxId {
    core.own_intro_mailboxes(&[barking_core::mailbox::day_of(NOW)])[0]
}

/// The nodes holding the subscription of `mailbox` for messages.
fn wake_holders(core: &Core, mailbox: MailboxId) -> BTreeSet<NodeId> {
    push_state(core).subs[&(mailbox, SubKind::Messages)]
        .nodes
        .iter()
        .map(|(n, _)| *n)
        .collect()
}

/// Every proved subscription sent, in call order.
fn subscribes_owned(calls: &[Call]) -> Vec<(NodeId, MailboxId)> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::SubscribeOwned(n, m) => Some((*n, *m)),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn owned_retry_on_full_intro_mailbox() {
    let (_dir, mut core, mut net) = setup();
    let intro = today_intro(&core);
    let x = load(&mut core).view.responsibles_by_score(&intro, NOW)[0];
    net.full_unless_owned.insert(x);
    sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    let plain = positions_of(&calls, |c| {
        *c == Call::Subscribe(x, intro, SubKind::Messages)
    });
    let owned = positions_of(&calls, |c| *c == Call::SubscribeOwned(x, intro));
    assert_eq!((plain.len(), owned.len()), (1, 1), "{calls:?}");
    // Right after the refusal, on the same connection.
    assert_eq!(owned[0], plain[0] + 1);
    assert!(wake_holders(&core, intro).contains(&x));
}

/// R52: my rescue device's mailboxes are only polled; no wake
/// subscription, plain or proved, ever names them, so no node is shown the
/// rescue device's keys.
#[tokio::test(start_paused = true)]
async fn rescue_mailboxes_get_no_wake_subscription() {
    let (_dir, mut core, mut net) = setup();
    let rescue: HashSet<MailboxId> = core
        .watched_rescue_mailboxes(NOW)
        .into_iter()
        .map(|(m, _)| m)
        .collect();
    assert!(!rescue.is_empty());
    // Every node refuses a plain subscription as full, so every intro
    // mailbox is retried with an owner proof.
    for n in 0..NODES {
        net.full_unless_owned.insert(id_of(n));
    }
    sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    let owned = subscribes_owned(&calls);
    assert!(
        owned.iter().any(|(_, m)| *m == today_intro(&core)),
        "{calls:?}"
    );
    assert!(!owned.iter().any(|(_, m)| rescue.contains(m)), "{calls:?}");
    assert!(!subscribes(&calls).iter().any(|(_, m)| rescue.contains(m)));
    assert!(
        !push_state(&core)
            .subs
            .keys()
            .any(|(m, _)| rescue.contains(m))
    );
}

#[tokio::test(start_paused = true)]
async fn no_owned_retry_on_session_mailbox() {
    let (_dir, mut core, mut net) = setup();
    let today = barking_core::mailbox::day_of(NOW);
    let intros = core.own_intro_mailboxes(&[today]);
    let (session, _) = *horizon(&core)
        .iter()
        .find(|(m, d)| *d == today && !intros.contains(m))
        .unwrap();
    let ranked = load(&mut core).view.responsibles_by_score(&session, NOW);
    let x = ranked[0];
    net.full_unless_owned.insert(x);
    sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    assert!(
        !subscribes_owned(&calls).iter().any(|(_, m)| *m == session),
        "{calls:?}"
    );
    assert!(subscribes(&calls).contains(&(x, session)));
    // The next responsible takes its place.
    let expected: BTreeSet<NodeId> = ranked
        .into_iter()
        .filter(|n| *n != x)
        .take(crate::push::WAKE_NODES)
        .collect();
    assert_eq!(wake_holders(&core, session), expected);
}

#[tokio::test(start_paused = true)]
async fn no_owned_retry_on_v2_node() {
    let (_dir, mut core, mut net) = setup();
    let intro = today_intro(&core);
    let ranked = load(&mut core).view.responsibles_by_score(&intro, NOW);
    let x = ranked[0];
    net.full_unless_owned.insert(x);
    // Every node speaks 2 (an older one alone would be passed over for
    // the newer responsibles): `x` is still the best one to subscribe on.
    net.v2 = net.records.keys().copied().collect();
    sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    assert!(
        !subscribes_owned(&calls).iter().any(|(n, _)| *n == x),
        "{calls:?}"
    );
    assert!(subscribes(&calls).contains(&(x, intro)));
    let expected: BTreeSet<NodeId> = ranked
        .into_iter()
        .filter(|n| *n != x)
        .take(crate::push::WAKE_NODES)
        .collect();
    assert_eq!(wake_holders(&core, intro), expected);
}

#[tokio::test(start_paused = true)]
async fn owned_retry_once_per_node() {
    let (_dir, mut core, mut net) = setup();
    let intro = today_intro(&core);
    let ranked = load(&mut core).view.responsibles_by_score(&intro, NOW);
    let x = ranked[0];
    // Full even for its owner.
    net.refuse_subscribe.insert(x, ErrorReason::MailboxFull);
    sync(&mut core, &net, push_opts()).await;
    let calls = net.calls();
    let owned = positions_of(&calls, |c| *c == Call::SubscribeOwned(x, intro));
    assert_eq!(owned.len(), 1, "{calls:?}");
    assert_eq!(
        positions_of(&calls, |c| *c
            == Call::Subscribe(x, intro, SubKind::Messages))
        .len(),
        1
    );
    let expected: BTreeSet<NodeId> = ranked
        .into_iter()
        .filter(|n| *n != x)
        .take(crate::push::WAKE_NODES)
        .collect();
    assert_eq!(wake_holders(&core, intro), expected);
}

// ---- Quick sync (notification extension) ----

fn quick_opts() -> QuickOptions {
    QuickOptions {
        deadline: QUICK_DEADLINE,
        builtin: Vec::new(),
        allow_private: true,
        now: Some(NOW),
    }
}

/// My own mailboxes of yesterday and today, sorted.
fn quick_mailboxes(core: &Core) -> Vec<MailboxId> {
    let today = barking_core::mailbox::day_of(NOW);
    let mut out: Vec<MailboxId> = core
        .own_mailboxes(&[today - 1, today])
        .unwrap()
        .into_iter()
        .map(|(m, _)| m)
        .collect();
    out.sort_unstable_by_key(|m| m.0);
    out
}

/// Every (node, mailbox) pair fetched, in call order.
fn fetched_pairs(calls: &[Call]) -> Vec<(NodeId, MailboxId)> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::Fetch(n, mbs, _) => Some(mbs.iter().map(|m| (*n, *m)).collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn best_responsible(state: &NetState, m: &MailboxId) -> NodeId {
    state.order_responsibles(state.view.responsibles_by_score(m, NOW))[0]
}

#[tokio::test(start_paused = true)]
async fn quick_sync_fetches_today_and_yesterday_only() {
    let (_dir, mut core, mut net) = setup();
    let wanted = quick_mailboxes(&core);
    assert!(!wanted.is_empty());
    let groups = core.watched_mailbox_groups(NOW).unwrap();
    let watched: HashSet<MailboxId> = groups
        .sessions
        .iter()
        .chain(&groups.intro)
        .copied()
        .collect();
    assert!(watched.len() > wanted.len(), "the full sync watches more");
    let state = load(&mut core);
    // The best responsible of the first mailbox truncates: no second
    // responsible for it. The best one of another mailbox is down: its
    // mailboxes move to the next responsible.
    let truncating = best_responsible(&state, &wanted[0]);
    net.truncate.insert(truncating, FetchStop::Connection);
    // Chosen among the session mailboxes, fetched first: the scores the
    // sessions stage moves rank the introductions' responsibles anew.
    let today = barking_core::mailbox::day_of(NOW);
    let intro = core.own_intro_mailboxes(&[today - 1, today]);
    let down = wanted
        .iter()
        .filter(|m| !intro.contains(m))
        .map(|m| best_responsible(&state, m))
        .find(|n| *n != truncating)
        .expect("two distinct best responsibles");
    net.down.insert(down);

    let report = quick_sync(&mut core, &net, quick_opts()).await;
    let calls = net.calls();
    let pairs = fetched_pairs(&calls);
    let fetched: BTreeSet<[u8; 16]> = pairs.iter().map(|(_, m)| m.0).collect();
    // Plus the mailbox where Bob's reply awaits its ack.
    let awaited = core.awaited_ack_mailboxes(NOW).unwrap();
    let expected: BTreeSet<[u8; 16]> = wanted
        .iter()
        .chain(awaited.iter().map(|(m, _)| m))
        .map(|m| m.0)
        .collect();
    assert_eq!(fetched, expected);
    for m in &wanted {
        let ranked = state.order_responsibles(state.view.responsibles_by_score(m, NOW));
        let from: Vec<NodeId> = pairs
            .iter()
            .filter(|(_, x)| x == m)
            .map(|(n, _)| *n)
            .collect();
        if intro.contains(m) {
            // Fetched after the sessions, whose answers move the scores
            // that rank its responsibles: one node, never the one down.
            assert_eq!(from.len(), 1, "{m:?}");
            assert_ne!(from[0], down, "{m:?}");
            continue;
        }
        if ranked[0] == down {
            // Failure of the best: the next one only.
            assert!(calls.contains(&Call::Connect(down)));
            assert_eq!(from, vec![ranked[1]], "{m:?}");
        } else {
            // Served (truncated or not) by the best: nobody else.
            assert_eq!(from, vec![ranked[0]], "{m:?}");
        }
    }
    assert!(report.network_up);
    assert!(report.error.is_none());
}

#[tokio::test(start_paused = true)]
async fn quick_sync_fetches_awaited_ack_mailboxes() {
    let (_dir, mut core, ack) = subject_with_ack(NOW);
    let mut net = setup_with(&mut core);
    let awaited = core.awaited_ack_mailboxes(NOW).unwrap();
    assert_eq!(awaited.len(), 1);
    let reply = awaited[0].0;
    assert!(!quick_mailboxes(&core).contains(&reply));
    // A receipt wake-up: Alice's receipt waits in the reply's mailbox.
    net.mailbox_items.entry(reply).or_default().push(ack);
    let report = quick_sync(&mut core, &net, quick_opts()).await;
    assert!(fetched_pairs(&net.calls()).iter().any(|(_, m)| *m == reply));
    assert!(
        report
            .received
            .iter()
            .any(|o| matches!(o, ReceiveOutcome::AckReceived { .. }))
    );
    assert!(core.awaited_ack_mailboxes(NOW).unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn quick_sync_deposits_receipts_but_no_messages() {
    let (_dir, mut core, mut net) = setup();
    net.pow_cost = 0;
    let messages: Vec<[u8; 32]> = core
        .pending_outbox(NOW)
        .unwrap()
        .iter()
        .filter(|b| Packet::decode(b).is_ok_and(|p| p.kind == Kind::Message))
        .map(|b| content_hash(b))
        .collect();
    assert!(!messages.is_empty());
    let report = quick_sync(&mut core, &net, quick_opts()).await;
    let calls = net.calls();
    let deposited: Vec<[u8; 32]> = calls
        .iter()
        .filter_map(|c| match c {
            Call::Deposit(_, h) => Some(*h),
            _ => None,
        })
        .collect();
    assert_eq!(report.acks_deposited, 1);
    assert_eq!((report.first_copies, report.extra_copies), (0, 0));
    assert!(!deposited.is_empty());
    assert!(deposited.iter().all(|h| !messages.contains(h)));
    // After the fetches.
    let last_fetch = positions_of(&calls, |c| matches!(c, Call::Fetch(..)));
    let deposits = positions_of(&calls, |c| matches!(c, Call::Deposit(..)));
    assert!(last_fetch.last().unwrap() < &deposits[0]);
}

#[tokio::test(start_paused = true)]
async fn quick_sync_skips_audit_maintenance_and_push() {
    let (_dir, mut core, mut net) = setup();
    let wanted = quick_mailboxes(&core);
    let mut state = load(&mut core);
    // A node one sync away from its unaudited failure, and best responsible
    // of a mailbox; it cuts every fetch.
    let node = best_responsible(&state, &wanted[0]);
    state.unaudited.insert(node, UNAUDITED_SYNCS - 1);
    state.save(&mut core).unwrap();
    net.truncate.insert(node, FetchStop::Connection);

    let report = quick_sync(&mut core, &net, quick_opts()).await;
    let calls = net.calls();
    // No lookup, no ping, no subscription.
    assert!(!calls.iter().any(|c| matches!(
        c,
        Call::Find(..) | Call::Ping(..) | Call::Subscribe(..) | Call::Unsubscribe(..)
    )));
    assert!(!report.maintenance_done);
    assert_eq!((report.subscribed, report.unsubscribed), (0, 0));
    assert_eq!(
        core.transport_state(crate::push::PUSH_STATE_KEY).unwrap(),
        None
    );
    // No cross-check nor audit re-read: each mailbox fetched once.
    let pairs = fetched_pairs(&calls);
    let mut seen = HashSet::new();
    assert!(pairs.iter().all(|(_, m)| seen.insert(m.0)), "{pairs:?}");
    // No loss audit: neither the unaudited count nor the audit dates move.
    let after = load(&mut core);
    assert_eq!(after.unaudited.get(&node), Some(&(UNAUDITED_SYNCS - 1)));
    for (n, m) in &pairs {
        assert!(after.audit_due(n, m, NOW, AUDIT_EVERY_SECS));
        assert!(after.crosscheck_due(n, m, NOW, CROSSCHECK_EVERY_SECS));
    }
    assert!(report.network_up);
}

#[tokio::test(start_paused = true)]
async fn quick_sync_never_marks_polled() {
    let (_dir, mut core, net) = setup();
    core.mark_polled(NOW - 5 * DAY).unwrap();
    let before = Some(day_of(NOW - 5 * DAY));
    let report = quick_sync(&mut core, &net, quick_opts()).await;
    assert!(report.network_up && report.mailboxes_polled > 0);
    assert!(!report.polled_all_sessions);
    assert_eq!(core.last_polled_day().unwrap(), before);
    // A full sync afterwards does mark it.
    sync(&mut core, &net, opts()).await;
    assert_eq!(core.last_polled_day().unwrap(), Some(day_of(NOW)));
}

#[tokio::test(start_paused = true)]
async fn quick_sync_respects_its_deadline() {
    let (_dir, mut core, mut net) = setup();
    let wanted = quick_mailboxes(&core);
    net.fetch_delay = Duration::from_secs(10);
    net.deposit_delay = Duration::from_secs(10);
    // The closing comes out of the 25 s too.
    net.close_delay = CLOSE_TIMEOUT;
    net.position = 7;
    let start = Instant::now();
    let report = quick_sync(&mut core, &net, quick_opts()).await;
    assert!(start.elapsed() <= QUICK_DEADLINE, "{:?}", start.elapsed());
    // Some fetches went through, not all of them, and their positions are
    // saved.
    assert!(report.mailboxes_polled > 0, "{report:?}");
    assert!(report.mailboxes_polled < wanted.len(), "{report:?}");
    let state = load(&mut core);
    let saved = fetched_pairs(&net.calls())
        .iter()
        .any(|(n, m)| state.resume(n, &[*m]).seen.get(&m.0) == Some(&7));
    assert!(saved);
}

#[test]
fn quick_options_default() {
    let o = QuickOptions::default();
    assert_eq!(o.deadline, QUICK_DEADLINE);
    assert_eq!(QUICK_DEADLINE, Duration::from_secs(25));
    assert_eq!(o.builtin, builtin_bootstrap());
    assert!(!o.allow_private);
    assert_eq!(o.now, None);
}

#[tokio::test(start_paused = true)]
async fn quick_sync_leaves_page_sizes_to_grow_back_in_full_syncs() {
    let (_dir, mut core, net) = setup();
    let mut state = load(&mut core);
    let slow = id_of(0);
    state.set_page_bytes(&slow, 64 << 10);
    state.save(&mut core).unwrap();
    quick_sync(&mut core, &net, quick_opts()).await;
    let after = load(&mut core).page_bytes(&slow);
    assert_eq!(after, 64 << 10);
    sync(&mut core, &net, opts()).await;
    assert!(load(&mut core).page_bytes(&slow) > 64 << 10);
}

#[tokio::test(start_paused = true)]
async fn quick_sync_caps_the_bytes_of_a_flooded_intro() {
    let (_dir, mut core, mut net) = setup();
    net.honor_max_bytes = true;
    let today = barking_core::mailbox::day_of(NOW);
    let days = [today - 1, today];
    let intro = core.own_intro_mailboxes(&days);
    // Per day, this device's and the rescue device's (the subject holds
    // its root).
    assert_eq!(intro.len(), 4);
    let sessions: Vec<MailboxId> = quick_mailboxes(&core)
        .into_iter()
        .filter(|m| !intro.contains(m))
        .collect();
    assert!(!sessions.is_empty());
    // 16 MiB of junk in each introduction mailbox, served by every node.
    for m in &intro {
        net.mailbox_items
            .insert(*m, vec![vec![0xEE; 64 << 10]; 256]);
    }
    let report = quick_sync(&mut core, &net, quick_opts()).await;
    let fetches = net.fetch_bytes.lock().unwrap().clone();
    let calls = net.calls();
    let total: usize = fetches.iter().map(|(_, _, b)| b).sum();
    assert!(total <= QUICK_FETCH_BYTES, "{total}");
    assert!(fetches.iter().all(|(_, max, _)| *max <= QUICK_FETCH_BYTES));
    // Every fetch of an introduction mailbox asked for its small budget at
    // most, and they got no more than it together.
    let mut intro_bytes = 0;
    let mut n = 0;
    for c in &calls {
        if let Call::Fetch(_, mbs, _) = c {
            let (_, max, bytes) = fetches[n];
            n += 1;
            if mbs.iter().any(|m| intro.contains(m)) {
                assert!(mbs.iter().all(|m| intro.contains(m)), "intro apart");
                assert!(max <= QUICK_INTRO_BYTES);
                intro_bytes += bytes;
            }
        }
    }
    assert!(intro_bytes > 0 && intro_bytes <= QUICK_INTRO_BYTES);
    assert!(report.intro_partial);
    // The session mailboxes were fetched first, and in full.
    let pairs = fetched_pairs(&calls);
    let first_intro = pairs.iter().position(|(_, m)| intro.contains(m)).unwrap();
    for m in &sessions {
        let at = pairs
            .iter()
            .position(|(_, x)| x == m)
            .expect("session fetched");
        assert!(at < first_intro);
    }
    assert!(report.mailboxes_polled >= sessions.len());
    // A truncated introduction mailbox is not fetched again elsewhere (and
    // once the budget is spent, not at all).
    for m in &intro {
        assert!(pairs.iter().filter(|(_, x)| x == m).count() <= 1);
    }
}

#[tokio::test(start_paused = true)]
async fn quick_sync_caps_the_bytes_of_a_flooded_session() {
    let (_dir, mut core, mut net) = setup();
    net.honor_max_bytes = true;
    let today = barking_core::mailbox::day_of(NOW);
    let intro = core.own_intro_mailboxes(&[today - 1, today]);
    for m in quick_mailboxes(&core) {
        if !intro.contains(&m) {
            net.mailbox_items.insert(m, vec![vec![0xEE; 64 << 10]; 64]);
        }
    }
    quick_sync(&mut core, &net, quick_opts()).await;
    let fetches = net.fetch_bytes.lock().unwrap().clone();
    let total: usize = fetches.iter().map(|(_, _, b)| b).sum();
    assert!(total > 0 && total <= QUICK_FETCH_BYTES, "{total}");
    // Spent: nothing left for the introductions.
    assert!(fetches.iter().all(|(_, max, _)| *max <= QUICK_FETCH_BYTES));
}

#[tokio::test(start_paused = true)]
async fn quick_sync_bootstraps_only_from_an_empty_view() {
    // Not empty, but no node confirmed (below MIN_REACHABLE): no bootstrap.
    let (_dir, mut core) = subject(NOW);
    let mut state = NetState::new(true);
    let mut net = Net::default();
    for n in 0..NODES {
        let r = record(n, NOW);
        state.view.insert(r.clone(), NOW);
        net.records.insert(id_of(n), r);
    }
    state.save(&mut core).unwrap();
    let seed = id_of(0);
    let builtin = vec![BootstrapEntry {
        id: seed,
        addr: net.records[&seed].addrs()[0],
    }];
    quick_sync(
        &mut core,
        &net,
        QuickOptions {
            builtin: builtin.clone(),
            ..quick_opts()
        },
    )
    .await;
    assert!(
        !net.calls()
            .iter()
            .any(|c| matches!(c, Call::Ping(..) | Call::Find(..))),
        "{:?}",
        net.calls()
    );

    // Empty: bootstrap from the built-in list.
    let (_dir2, mut core) = subject(NOW);
    let mut net = Net::default();
    for n in 0..NODES {
        net.records.insert(id_of(n), record(n, NOW));
    }
    let report = quick_sync(
        &mut core,
        &net,
        QuickOptions {
            builtin,
            ..quick_opts()
        },
    )
    .await;
    assert!(
        net.calls()
            .iter()
            .any(|c| matches!(c, Call::Ping(id) | Call::Find(id, _) if *id == seed))
    );
    assert!(report.view_size > 0);
}

#[tokio::test(start_paused = true)]
async fn quick_sync_moves_on_from_a_rate_limited_best_responsible() {
    let (_dir, mut core, mut net) = setup();
    let wanted = quick_mailboxes(&core);
    let state = load(&mut core);
    let ranked = state.order_responsibles(state.view.responsibles_by_score(&wanted[0], NOW));
    net.rate_limit_fetch.insert(ranked[0]);
    quick_sync(&mut core, &net, quick_opts()).await;
    let from: Vec<NodeId> = fetched_pairs(&net.calls())
        .into_iter()
        .filter(|(_, m)| *m == wanted[0])
        .map(|(n, _)| n)
        .collect();
    assert_eq!(from, vec![ranked[0], ranked[1]]);
}

#[tokio::test(start_paused = true)]
async fn quick_sync_makes_no_fallback_lookup_after_not_responsible() {
    use rand::SeedableRng;
    let (dir, mut core, mut net) = setup();
    // A second receipt, for Carol.
    let mut rng = rand::rngs::StdRng::seed_from_u64(9);
    let (mut carol, _) = Core::create(
        &dir.path().join("carol.db"),
        &[3; 32],
        "carol",
        NOW,
        &mut rng,
    )
    .unwrap();
    let card_c = carol.contact_card("Carol").unwrap();
    let card_b = core.contact_card("Bob").unwrap();
    core.add_contact(&card_c, Some("carol"), NOW, &mut rng)
        .unwrap();
    let fb = carol
        .add_contact(&card_b, Some("bob"), NOW, &mut rng)
        .unwrap();
    // The next day: another receipt mailbox.
    for p in carol.send_text(&fb, "first", NOW + DAY, &mut rng).unwrap() {
        core.receive(&p.encode(), "test", NOW + DAY, &mut rng)
            .unwrap();
    }
    let acks: Vec<(MailboxId, [u8; 32])> = core
        .pending_outbox(NOW)
        .unwrap()
        .iter()
        .filter_map(|b| Some((Packet::decode(b).ok()?, content_hash(b))))
        .filter(|(p, _)| p.kind == Kind::Ack)
        .map(|(p, h)| (p.mailbox, h))
        .collect();
    assert_eq!(acks.len(), 2);
    assert_ne!(acks[0].0, acks[1].0);
    // Receipts are planned in the order of the send queue, once per plan.
    // Every responsible of the first one answers `NotResponsible` (which
    // ones the sync tries first depends on the scores its fetches leave);
    // the second one's best rate-limits in between, so that the plan is
    // redone and the first receipt tries another responsible.
    // A responsible of the second mailbox only, raised to be its best.
    let mut state = load(&mut core);
    let (ma, mc) = (acks[0].0, acks[1].0);
    let only_c = state
        .view
        .responsibles(&mc, NOW)
        .into_iter()
        .find(|n| !state.view.responsibles(&ma, NOW).contains(n))
        .expect("a responsible of the second mailbox only");
    state.view.entries.get_mut(&only_c).unwrap().score = Score::new(0.9);
    state.save(&mut core).unwrap();
    let ranked = |m: &MailboxId| state.order_responsibles(state.view.responsibles_by_score(m, NOW));
    let ha = acks[0].1;
    let refusing = ranked(&ma);
    let limiting = ranked(&mc)[0];
    assert!(!refusing.contains(&limiting));
    net.refuse_acks = true;
    for &n in &refusing {
        net.refuse_deposit.insert(n, ErrorReason::NotResponsible);
    }
    net.refuse_deposit
        .insert(limiting, ErrorReason::RateLimited);
    quick_sync(&mut core, &net, quick_opts()).await;
    let calls = net.calls();
    // Refused by two: a full sync would look the mailbox up here.
    let refused = refusing
        .iter()
        .filter(|&&n| calls.contains(&Call::Deposit(n, ha)))
        .count();
    assert!(refused >= 2, "{calls:?}");
    assert!(!calls.iter().any(|c| matches!(c, Call::Find(..))));
}

// ---- Deposits noted at once, and the failure verdict (spec §15.5) ----

/// Short id of the node that took the expired reply.
const DEPOSIT_NODE: &str = "K7QX2M4A";

/// Sealing date of Bob's reply in `expired_reply`: it expired 20 minutes
/// past the replication slack before `NOW`, so a verdict may come.
const SEALED: u64 = NOW - TTL - REPLICATION_SLACK_SECS - 1_200;
/// Alice's ack for it, sealed 5 minutes before that expiry.
const ACKED: u64 = SEALED + TTL - 300;

/// Bob's reply, sealed at `SEALED`, deposited, and expired without its ack
/// more than `REPLICATION_SLACK_SECS` ago; and Alice's ack for it
/// (encoded), sealed at `ACKED`: still on the network.
struct Expired {
    _dir: TempDir,
    core: Core,
    net: Net,
    alice: barking_core::identity::Fingerprint,
    reply: Vec<u8>,
    id: PacketId,
    mailbox: MailboxId,
    ack: Vec<u8>,
}

fn expired_reply() -> Expired {
    expired_reply_with(SEALED, ACKED, None, None)
}

/// Bob's reply sealed at `sealed` (expired by `NOW`), Alice's ack sealed at
/// `ack_at`. The delivery records as its first node the short id of the
/// responsible of rank `noted_on` (`None`: a node outside the test
/// network); the deposit ledger says the responsible of rank `ledger_on`
/// accepted it (`None`: nobody).
fn expired_reply_with(
    sealed: u64,
    ack_at: u64,
    noted_on: Option<usize>,
    ledger_on: Option<usize>,
) -> Expired {
    let (dir, mut core, ack) = subject_with_ack_at(sealed, ack_at);
    let reply = core
        .pending_outbox(sealed)
        .unwrap()
        .into_iter()
        .find(|b| Packet::decode(b).unwrap().kind == Kind::Message)
        .unwrap();
    let packet = Packet::decode(&reply).unwrap();
    assert!(u64::from(packet.expires_at) < NOW);
    let net = setup_with(&mut core);
    let r = load(&mut core)
        .view
        .responsibles_by_score(&packet.mailbox, NOW);
    let node = noted_on.map_or_else(|| DEPOSIT_NODE.to_string(), |rank| short_id(&r[rank]));
    if let Some(rank) = ledger_on {
        accepted_by(&mut core, r[rank], &reply);
    }
    core.record_deposit(packet.id, &node, sealed).unwrap();
    let alice = core.contacts().unwrap()[0].fingerprint;
    // Within the nodes' ack grace, it awaits its verdict.
    let awaiting = if u64::from(packet.expires_at) + barking_packet::ACK_GRACE_SECS >= NOW {
        vec![(packet.id, packet.mailbox)]
    } else {
        Vec::new()
    };
    assert_eq!(core.awaiting_verdict(NOW).unwrap(), awaiting);
    assert!(core.awaited_ack_mailboxes(NOW).unwrap().is_empty());
    Expired {
        _dir: dir,
        core,
        net,
        alice,
        reply,
        id: packet.id,
        mailbox: packet.mailbox,
        ack,
    }
}

fn reply_status(e: &Expired) -> barking_core::store::MessageStatus {
    e.core
        .messages_with(&e.alice, NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.body == "hi")
        .unwrap()
        .status
}

#[tokio::test(start_paused = true)]
async fn verdict_when_a_responsible_answers_without_packet_or_ack() {
    use barking_core::store::MessageStatus;
    let mut e = expired_reply();
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert!(
        fetched_pairs(&e.net.calls())
            .iter()
            .any(|(_, m)| *m == e.mailbox)
    );
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
    assert!(e.core.awaiting_verdict(NOW).unwrap().is_empty());
    // The verdict mailbox does not hold back the poll record.
    assert!(report.polled_all_sessions);
}

#[tokio::test(start_paused = true)]
async fn no_verdict_without_an_answering_responsible() {
    use barking_core::store::MessageStatus;
    let mut e = expired_reply();
    let state = load(&mut e.core);
    let responsibles = state.view.responsibles_by_score(&e.mailbox, NOW);
    // Every responsible answers but cuts its pages short.
    for n in &responsibles {
        e.net.truncate.insert(*n, FetchStop::Paced);
    }
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert!(report.network_up);
    assert!(
        fetched_pairs(&e.net.calls())
            .iter()
            .any(|(_, m)| *m == e.mailbox)
    );
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // Every responsible fails.
    e.net.truncate.clear();
    for n in &responsibles {
        e.net.fail_fetch.insert(*n);
    }
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // Every responsible is down: the quick sync gives no verdict either.
    e.net.fail_fetch.clear();
    for n in &responsibles {
        e.net.down.insert(*n);
    }
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    assert_eq!(
        e.core.awaiting_verdict(NOW).unwrap(),
        vec![(e.id, e.mailbox)]
    );
}

#[tokio::test(start_paused = true)]
async fn no_verdict_while_a_node_still_returns_the_packet() {
    use barking_core::store::MessageStatus;
    let mut e = expired_reply();
    // A node whose clock is behind still serves my own packet.
    e.net.mailbox_items.insert(e.mailbox, vec![e.reply.clone()]);
    // Positions saved past the packet must not hide it: the verdict
    // mailbox is read from its start.
    let mut state = load(&mut e.core);
    let mut resume = FetchResume::default();
    resume.seen.insert(e.mailbox.0, 99);
    for n in state.view.responsibles_by_score(&e.mailbox, NOW) {
        state.set_positions(&n, &[e.mailbox], &resume);
    }
    state.save(&mut e.core).unwrap();
    // The node's expiry wake-up: a quick sync, then a full one.
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    let calls = e.net.calls();
    let verdict_fetches: Vec<&Call> = calls
        .iter()
        .filter(|c| matches!(c, Call::Fetch(_, mbs, _) if mbs.contains(&e.mailbox)))
        .collect();
    assert!(verdict_fetches.len() >= 2);
    for c in verdict_fetches {
        let Call::Fetch(_, _, positioned) = c else {
            unreachable!()
        };
        assert!(!positioned.contains(&e.mailbox), "{c:?}");
    }
    // Once the network lets it go, the verdict comes.
    e.net.mailbox_items.clear();
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn late_ack_found_after_expiry_makes_received() {
    use barking_core::store::MessageStatus;
    let mut e = expired_reply();
    e.net.mailbox_items.insert(e.mailbox, vec![e.ack.clone()]);
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::Received);
    assert!(report.failed.is_empty());
    assert!(e.core.awaiting_verdict(NOW).unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn quick_sync_fetches_awaiting_verdict_mailboxes() {
    use barking_core::store::MessageStatus;
    let mut e = expired_reply();
    // The node's expiry wake-up: a quick sync gives the verdict.
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert!(
        fetched_pairs(&e.net.calls())
            .iter()
            .any(|(_, m)| *m == e.mailbox)
    );
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn deposit_recorded_before_finish() {
    use barking_core::store::MessageStatus;
    let (_dir, mut core, mut net) = setup();
    let alice = core.contacts().unwrap()[0].fingerprint;
    let status = |core: &Core| {
        core.messages_with(&alice, NOW)
            .unwrap()
            .into_iter()
            .find(|m| m.body == "hi")
            .unwrap()
            .status
    };
    assert_eq!(status(&core), MessageStatus::Pending);
    // The receipt, then the reply's first copy, are accepted; the next
    // deposit never gets an answer and the app is killed mid-sync.
    net.stall_deposit_from = Some(2);
    let cut = tokio::time::timeout(Duration::from_secs(60), sync(&mut core, &net, opts())).await;
    assert!(
        cut.is_err(),
        "the sync is cut in the middle of the deposits"
    );
    assert_eq!(status(&core), MessageStatus::OnNetwork);
    // `finish` never ran: no deposit was logged.
    let logged = core.transparency_log(100).unwrap();
    assert!(
        !logged
            .iter()
            .any(|(_, ev)| matches!(ev, TransparencyEvent::NodeDeposit { .. })),
        "{logged:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn too_far_in_future_packet_is_not_delivered() {
    use barking_core::store::MessageStatus;
    let (_dir, mut core, mut net) = setup();
    net.max_expiry = Some(NOW + ANY_NODE_MAX);
    sealed_at(&mut core, NOW + 2 * 3_600);
    let alice = core.contacts().unwrap()[0].fingerprint;
    let report = sync(&mut core, &net, opts()).await;
    let sealed = core
        .messages_with(&alice, NOW)
        .unwrap()
        .into_iter()
        .find(|m| m.body == "sealed")
        .unwrap();
    assert_eq!(sealed.status, MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn verdict_needs_the_accepting_node_and_every_responsible() {
    use barking_core::store::MessageStatus;
    // Deposited on the second responsible: the best one never held it.
    let mut e = expired_reply_with(SEALED, ACKED, Some(1), Some(1));
    let r = load(&mut e.core)
        .view
        .responsibles_by_score(&e.mailbox, NOW);
    assert!(r.len() >= 3);
    let accepting = r[1];
    // Only the best responsible answers, empty: no verdict.
    for n in &r[1..] {
        e.net.fail_fetch.insert(*n);
    }
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert!(fetched_pairs(&e.net.calls()).contains(&(r[0], e.mailbox)));
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // The accepting node answers, the others still fail: no verdict.
    e.net.fail_fetch.remove(&accepting);
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // Every responsible answers: verdict, the accepting node asked first.
    e.net.fail_fetch.clear();
    let before = e.net.calls().len();
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
    let first = e.net.calls()[before..]
        .iter()
        .find_map(|c| match c {
            Call::Fetch(n, mbs, _) if mbs.contains(&e.mailbox) => Some(*n),
            _ => None,
        })
        .unwrap();
    assert_eq!(first, accepting);

    // Deposited on a node gone from the view: every current responsible
    // must answer in full; two are no longer enough.
    let mut e = expired_reply();
    let r = load(&mut e.core)
        .view
        .responsibles_by_score(&e.mailbox, NOW);
    for n in &r[2..] {
        e.net.fail_fetch.insert(*n);
    }
    e.net.fail_fetch.insert(r[1]);
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    e.net.fail_fetch.remove(&r[1]);
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork, "two answered");
    assert!(report.failed.is_empty());
    e.net.fail_fetch.clear();
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn no_verdict_while_another_holder_is_unreachable() {
    use barking_core::store::MessageStatus;
    // Two responsibles accepted the reply; the second cannot be reached.
    let mut e = expired_reply_with(SEALED, ACKED, Some(0), Some(0));
    let r = load(&mut e.core)
        .view
        .responsibles_by_score(&e.mailbox, NOW);
    accepted_by(&mut e.core, r[1], &e.reply);
    e.net.fail_fetch.insert(r[1]);
    // The first holder answers in full, empty: the second may hold the ack.
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert!(fetched_pairs(&e.net.calls()).contains(&(r[0], e.mailbox)));
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // Both holders answer in full, empty: the verdict comes.
    e.net.fail_fetch.remove(&r[1]);
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn ack_on_a_holder_other_than_the_best_makes_received() {
    use barking_core::store::MessageStatus;
    // The reply went to the two best responsibles; Alice's ack landed on
    // the second only, and replication has not copied it to the first.
    let mut e = expired_reply_with(SEALED, ACKED, Some(0), Some(0));
    let r = load(&mut e.core)
        .view
        .responsibles_by_score(&e.mailbox, NOW);
    accepted_by(&mut e.core, r[1], &e.reply);
    e.net
        .node_mailbox_items
        .insert((r[1], e.mailbox), vec![e.ack.clone()]);
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::Received);
    assert!(report.failed.is_empty());
    // A full sync gives the same.
    let mut e = expired_reply_with(SEALED, ACKED, Some(0), Some(0));
    accepted_by(&mut e.core, r[1], &e.reply);
    e.net
        .node_mailbox_items
        .insert((r[1], e.mailbox), vec![e.ack.clone()]);
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::Received);
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn ack_on_a_responsible_that_is_not_a_holder_makes_received() {
    use barking_core::store::MessageStatus;
    // The reply went to the best responsible only; Alice's ack landed on
    // another current responsible, which never held the reply.
    let mut e = expired_reply_with(SEALED, ACKED, Some(0), Some(0));
    let r = load(&mut e.core)
        .view
        .responsibles_by_score(&e.mailbox, NOW);
    assert!(r.len() >= 3);
    e.net
        .node_mailbox_items
        .insert((r[2], e.mailbox), vec![e.ack.clone()]);
    // Every holder answers in full, empty: not enough.
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::Received);
    assert!(report.failed.is_empty());
    let mut e = expired_reply_with(SEALED, ACKED, Some(0), Some(0));
    e.net
        .node_mailbox_items
        .insert((r[2], e.mailbox), vec![e.ack.clone()]);
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::Received);
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn no_verdict_while_a_current_responsible_is_unreachable() {
    use barking_core::store::MessageStatus;
    // The holder answers in full, empty; a responsible that never held
    // the reply cannot be reached: it may hold the ack.
    let mut e = expired_reply_with(SEALED, ACKED, Some(0), Some(0));
    let r = load(&mut e.core)
        .view
        .responsibles_by_score(&e.mailbox, NOW);
    let last = *r.last().unwrap();
    assert_ne!(last, r[0]);
    e.net.fail_fetch.insert(last);
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert!(fetched_pairs(&e.net.calls()).contains(&(r[0], e.mailbox)));
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // A responsible that rate-limits gives no verdict either.
    e.net.fail_fetch.clear();
    e.net.rate_limit_fetch.insert(last);
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // Every holder and responsible answers in full, empty: the verdict.
    e.net.rate_limit_fetch.clear();
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
    let fetched: HashSet<NodeId> = fetched_pairs(&e.net.calls())
        .into_iter()
        .filter(|(_, m)| *m == e.mailbox)
        .map(|(n, _)| n)
        .collect();
    for n in &r {
        assert!(fetched.contains(n), "{n:?} asked");
    }
}

#[tokio::test(start_paused = true)]
async fn no_verdict_before_the_replication_slack() {
    use barking_core::store::MessageStatus;
    // Expired 20 minutes ago: an ack deposited just before may still be
    // on its way to the other holders.
    let mut e = expired_reply_with(NOW - TTL - 1_200, NOW - 1_500, Some(0), Some(0));
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert!(
        fetched_pairs(&e.net.calls())
            .iter()
            .any(|(_, m)| *m == e.mailbox),
        "its mailbox is read: an ack found there settles it"
    );
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // An ack found within the slack still makes it received.
    e.net.mailbox_items.insert(e.mailbox, vec![e.ack.clone()]);
    sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::Received);
    // Expired exactly the slack ago: the verdict may come.
    let mut e = expired_reply_with(
        NOW - TTL - REPLICATION_SLACK_SECS,
        NOW - REPLICATION_SLACK_SECS - 300,
        Some(0),
        Some(0),
    );
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn past_the_ack_grace_the_verdict_is_no_longer_sought() {
    use barking_core::store::MessageStatus;
    // Deposited, expired more than a day ago, its verdict never came: no
    // node can hold its ack any more.
    let sealed = NOW - TTL - barking_packet::ACK_GRACE_SECS - 60;
    let mut e = expired_reply_with(sealed, sealed + 30, Some(0), Some(0));
    assert_eq!(holders(&mut e.core, &e.reply).len(), 1);
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert!(
        !fetched_pairs(&e.net.calls())
            .iter()
            .any(|(_, m)| *m == e.mailbox),
        "its mailbox is no longer fetched"
    );
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    assert!(
        holders(&mut e.core, &e.reply).is_empty(),
        "ledger entry dropped"
    );
    assert!(e.core.awaiting_verdict(NOW).unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn ack_found_a_day_after_expiry_makes_received() {
    use barking_core::store::MessageStatus;
    // Alice acked right away; Bob missed the wake-up and syncs a day after
    // both expired. The node keeps the ack a day more (`ACK_GRACE_SECS`).
    let sealed = NOW - TTL - DAY + 1_200;
    let mut e = expired_reply_with(sealed, sealed + 60, None, None);
    assert!(u64::from(Packet::decode(&e.ack).unwrap().expires_at) < NOW - DAY + 1_800);
    e.net.mailbox_items.insert(e.mailbox, vec![e.ack.clone()]);
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::Received);
    assert!(report.failed.is_empty());
}

/// A verdict mailbox flooded with junk.
fn flood_verdict_mailbox(e: &mut Expired) {
    e.net.honor_max_bytes = true;
    e.net
        .mailbox_items
        .insert(e.mailbox, vec![vec![0u8; 64 << 10]; 200]);
}

/// Bytes served to the fetches asking for `m`.
fn bytes_for(net: &Net, m: MailboxId) -> usize {
    let calls = net.calls();
    let fetches = calls.iter().filter_map(|c| match c {
        Call::Fetch(_, mbs, _) => Some(mbs),
        _ => None,
    });
    net.fetch_bytes
        .lock()
        .unwrap()
        .iter()
        .zip(fetches)
        .filter(|(_, mbs)| mbs.contains(&m))
        .map(|((_, _, b), _)| *b)
        .sum()
}

#[tokio::test(start_paused = true)]
async fn verdict_fetch_comes_after_sessions_within_its_own_budget() {
    let mut e = expired_reply();
    flood_verdict_mailbox(&mut e);
    let sessions = e.core.watched_mailbox_groups(NOW).unwrap().sessions;
    assert!(!sessions.contains(&e.mailbox));
    let report = sync(&mut e.core, &e.net, opts()).await;
    // The session fetches got their whole budget.
    assert!(report.polled_all_sessions, "{report:?}");
    let calls = e.net.calls();
    let fetches: Vec<&Vec<MailboxId>> = calls
        .iter()
        .filter_map(|c| match c {
            Call::Fetch(_, mbs, _) => Some(mbs),
            _ => None,
        })
        .collect();
    let first_verdict = fetches
        .iter()
        .position(|mbs| mbs.contains(&e.mailbox))
        .unwrap();
    for (i, mbs) in fetches.iter().enumerate() {
        if mbs.contains(&e.mailbox) {
            assert_eq!(mbs.len(), 1, "never grouped: {mbs:?}");
        } else if mbs.iter().any(|m| sessions.contains(m)) {
            assert!(i < first_verdict, "sessions first");
        }
    }
    let verdict_bytes = bytes_for(&e.net, e.mailbox);
    assert!(
        verdict_bytes > 0 && verdict_bytes <= INTRO_FETCH_BYTES,
        "{verdict_bytes}"
    );

    // Quick sync: after my own mailboxes, within the introductions' budget.
    let mut e = expired_reply();
    flood_verdict_mailbox(&mut e);
    let own = quick_mailboxes(&e.core);
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert!(report.error.is_none());
    let pairs = fetched_pairs(&e.net.calls());
    let first_verdict = pairs.iter().position(|(_, m)| *m == e.mailbox).unwrap();
    let last_own = pairs.iter().rposition(|(_, m)| own.contains(m)).unwrap();
    assert!(last_own < first_verdict, "{pairs:?}");
    let verdict_bytes = bytes_for(&e.net, e.mailbox);
    assert!(
        verdict_bytes > 0 && verdict_bytes <= QUICK_INTRO_BYTES,
        "{verdict_bytes}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_shared_short_id_is_not_the_accepting_node() {
    use barking_core::store::MessageStatus;
    // The ledger says the second responsible accepted the reply; the
    // delivery's short id is the best one's (a node sharing the prefix).
    let mut e = expired_reply_with(SEALED, ACKED, Some(0), Some(1));
    let r = load(&mut e.core)
        .view
        .responsibles_by_score(&e.mailbox, NOW);
    e.net.fail_fetch.insert(r[1]);
    // Every node but the accepting one answers, empty (the best one with
    // the shared short id among them): no verdict.
    let report = sync(&mut e.core, &e.net, opts()).await;
    assert!(fetched_pairs(&e.net.calls()).contains(&(r[0], e.mailbox)));
    assert_eq!(reply_status(&e), MessageStatus::OnNetwork);
    assert!(report.failed.is_empty());
    // The node the ledger names answers too: verdict. Its ledger entry
    // survived the deposit stages of the first sync.
    e.net.fail_fetch.remove(&r[1]);
    let report = quick_sync(&mut e.core, &e.net, quick_opts()).await;
    assert_eq!(reply_status(&e), MessageStatus::NotDelivered);
    // Failed, but the automatic resends take it over: no notice yet.
    assert!(report.failed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn session_stage_resumes_a_mailbox_awaiting_a_verdict() {
    // Bob's reply expired awaiting its verdict; a later message in the same
    // session mailbox (sealed the same day) still awaits its ack.
    let mut e = expired_reply();
    let day_start = barking_core::mailbox::day_of(SEALED) as u64 * DAY;
    let later = day_start + DAY - 1;
    let mut rng = rand::rng();
    let sent = e
        .core
        .send_text(&e.alice, "same box", later, &mut rng)
        .unwrap();
    assert_eq!(sent[0].mailbox, e.mailbox);
    assert!(u64::from(sent[0].expires_at) > NOW);
    let sessions = e.core.watched_mailbox_groups(NOW).unwrap().sessions;
    assert!(sessions.contains(&e.mailbox));
    let mut state = load(&mut e.core);
    let mut resume = FetchResume::default();
    resume.seen.insert(e.mailbox.0, 99);
    for n in state.view.responsibles_by_score(&e.mailbox, NOW) {
        state.set_positions(&n, &[e.mailbox], &resume);
    }
    state.save(&mut e.core).unwrap();
    sync(&mut e.core, &e.net, opts()).await;
    let fetches: Vec<(Vec<MailboxId>, bool)> = e
        .net
        .calls()
        .iter()
        .filter_map(|c| match c {
            Call::Fetch(_, mbs, positioned) if mbs.contains(&e.mailbox) => {
                Some((mbs.clone(), positioned.contains(&e.mailbox)))
            }
            _ => None,
        })
        .collect();
    // The session stage resumes it, within its group.
    assert!(fetches[0].1, "{fetches:?}");
    // The verdict stage reads it alone, from its start.
    assert!(
        fetches
            .iter()
            .any(|(mbs, positioned)| mbs == &vec![e.mailbox] && !positioned),
        "{fetches:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn unanswered_deposit_is_not_cancelled_by_a_delete() {
    use barking_core::store::MessageStatus;
    let (_dir, mut core, mut net) = setup();
    let alice = core.contacts().unwrap()[0].fingerprint;
    let reply = |core: &Core| {
        core.messages_with(&alice, NOW)
            .unwrap()
            .into_iter()
            .find(|m| m.body == "hi")
            .unwrap()
    };
    // The receipt is accepted; the reply's deposit request leaves but its
    // answer never comes back, and the app is killed mid-sync.
    net.stall_deposit_from = Some(1);
    let cut = tokio::time::timeout(Duration::from_secs(60), sync(&mut core, &net, opts())).await;
    assert!(cut.is_err());
    assert_eq!(reply(&core).status, MessageStatus::Pending);
    // The node may hold it: deleting it does not claim Alice won't get it.
    let outcome = core
        .delete_message(
            reply(&core).id,
            NOW,
            &mut <rand::rngs::StdRng as rand::SeedableRng>::seed_from_u64(0),
        )
        .unwrap()
        .0;
    assert_eq!((outcome.cancelled, outcome.already_left), (0, 1));
    assert_eq!(outcome.still_receiving, vec![alice]);
    assert!(
        core.pending_outbox(NOW)
            .unwrap()
            .iter()
            .any(|b| Packet::decode(b).is_ok_and(|p| p.kind == Kind::Message))
    );
}

// --- Lot 2, task 5: expired reaction packets are resent by the full sync.

/// Bob's reaction to his own message, sealed so long ago that its packet
/// expired undeposited, on a network where every node is down (the outbox
/// stays as the sync leaves it). Returns the core, the network and the
/// number of packets queued meanwhile.
fn expired_reaction_scene() -> (TempDir, Core, Net, usize) {
    use rand::SeedableRng;
    let (dir, mut core, mut net) = setup();
    net.down = net.records.keys().copied().collect();
    let to = core.contacts().unwrap()[0].fingerprint;
    let row = core.messages_with(&to, NOW).unwrap()[0].id;
    let old = NOW - TTL - 100;
    let mut rng = rand::rngs::StdRng::seed_from_u64(9);
    let sent = core
        .set_reactions(row, &["👍".to_owned()], old, &mut rng)
        .unwrap();
    assert!(u64::from(sent[0].expires_at) < NOW);
    // Expires the old packet (flagged), leaving the baseline.
    let queued = core.pending_outbox(NOW).unwrap().len();
    (dir, core, net, queued)
}

/// A send to the contact that expired is left to the manual resend: the
/// full sync reseals only the copies for my other devices.
#[tokio::test(start_paused = true)]
async fn full_sync_does_not_resend_an_expired_contact_reaction() {
    let (_dir, mut core, net, queued) = expired_reaction_scene();
    sync(&mut core, &net, opts()).await;
    assert_eq!(core.pending_outbox(NOW).unwrap().len(), queued);
    let pending = core.pending_packets(NOW).unwrap();
    assert!(
        pending
            .sync
            .iter()
            .all(|s| s.kind != barking_core::store::PendingKind::Reaction)
    );
}

#[tokio::test(start_paused = true)]
async fn quick_sync_does_not_resend_expired_reactions() {
    let (_dir, mut core, net, queued) = expired_reaction_scene();
    quick_sync(&mut core, &net, quick_opts()).await;
    assert_eq!(core.pending_outbox(NOW).unwrap().len(), queued);
}

/// What the notification extension relies on to drop a wake-up that shows
/// nothing: the quick sync read everything it meant to (a deadline or a
/// truncation that cut a mailbox leaves it false).
#[tokio::test(start_paused = true)]
async fn quick_sync_cut_by_deadline_is_not_fetched_all() {
    let (_dir, mut core, mut net) = setup();
    // Each fetch outlasts a third of the deadline: the first mailboxes
    // answer, the later ones are cut by the deadline.
    net.fetch_delay = Duration::from_secs(10);
    let cut = quick_sync(&mut core, &net, quick_opts()).await;
    assert!(cut.network_up, "{cut:?}");
    assert!(!cut.fetched_all, "{cut:?}");

    // Every mailbox answered in full: true.
    let (_dir, mut core, net) = setup();
    let full = quick_sync(&mut core, &net, quick_opts()).await;
    assert_eq!(full.receive_errors, 0);
    assert!(full.fetched_all, "{full:?}");

    // Every node truncates: no mailbox fetched in full.
    let (_dir, mut core, mut net) = setup();
    net.truncate = all_nodes(&net, FetchStop::Connection);
    let truncated = quick_sync(&mut core, &net, quick_opts()).await;
    assert!(!truncated.fetched_all, "{truncated:?}");
}

/// The full sync reads it the same way: all sessions and introductions.
#[tokio::test(start_paused = true)]
async fn full_sync_fetched_all_follows_the_polling() {
    let (_dir, mut core, mut net) = setup();
    net.truncate = all_nodes(&net, FetchStop::Connection);
    let cut = sync(&mut core, &net, opts()).await;
    assert!(cut.network_up && !cut.fetched_all, "{cut:?}");
    net.truncate.clear();
    let full = sync(&mut core, &net, opts()).await;
    assert!(full.polled_all_sessions && !full.intro_partial);
    assert!(full.fetched_all, "{full:?}");
}

// --- Blocked nodes, latency and node reports ---------------------------------

/// Every call that reaches `node`.
fn calls_to(calls: &[Call], node: NodeId) -> Vec<Call> {
    calls
        .iter()
        .filter(|c| match c {
            Call::Ping(n)
            | Call::Find(n, _)
            | Call::Connect(n)
            | Call::Fetch(n, ..)
            | Call::Deposit(n, _)
            | Call::Subscribe(n, ..)
            | Call::SubscribeOwned(n, _)
            | Call::Unsubscribe(n, _)
            | Call::Info(n, _)
            | Call::Close(n)
            | Call::PutSlot(n)
            | Call::DeleteSlot(n)
            | Call::GetSlot(n)
            | Call::Bulletin(n)
            | Call::RelayList(n, ..) => *n == node,
        })
        .cloned()
        .collect()
}

/// The order spec §6.4 relies on: the sync loads, talks to X and saves; the
/// block then loads, blocks and saves (it waits for the sync's lock). The
/// next sync never reaches X, even listed as built-in or added by hand.
#[tokio::test(start_paused = true)]
async fn block_after_running_sync_is_not_overwritten() {
    let (_dir, mut core, net) = setup();
    let mut first_opts = opts();
    first_opts.push = Some(push_config());
    sync(&mut core, &net, first_opts).await;
    let calls = net.calls();
    let x = connects(&calls)[0];
    assert!(!calls_to(&calls, x).is_empty());
    crate::nodes::block_node_in_core(&mut core, x, NOW, true).unwrap();

    net.calls.lock().unwrap().clear();
    let mut next = opts();
    next.push = Some(push_config());
    next.builtin = vec![BootstrapEntry {
        id: x,
        addr: crate::test_support::addr(0, 0, 1).into(),
    }];
    next.manual_nodes = vec![(x, crate::test_support::addr(0, 0, 1).into())];
    let report = sync(&mut core, &net, next).await;
    assert!(report.network_up);
    assert!(!net.calls().is_empty());
    assert_eq!(calls_to(&net.calls(), x), vec![]);
    let state = load(&mut core);
    assert!(state.blocked.contains_key(&x) && state.view.get(&x).is_none());
}

/// A view too small to go without a bootstrap: neither the built-in list,
/// nor the seed probe, nor a lookup reaches a blocked node.
#[tokio::test(start_paused = true)]
async fn bootstrap_never_dials_a_blocked_node() {
    let (_dir, mut core) = subject(NOW);
    let mut net = view_of(&mut core, &[0, 1]);
    for n in 2..4 {
        net.records.insert(id_of(n), record(n, NOW));
    }
    let x = id_of(0);
    crate::nodes::block_node_in_core(&mut core, x, NOW, true).unwrap();
    let mut o = opts();
    o.builtin = [0, 2, 3]
        .into_iter()
        .map(|n| BootstrapEntry {
            id: id_of(n),
            addr: crate::test_support::addr(0, n as u8, 1).into(),
        })
        .collect();
    sync(&mut core, &net, o.clone()).await;
    assert!(net.calls().iter().any(|c| matches!(c, Call::Ping(_))));
    assert_eq!(calls_to(&net.calls(), x), vec![]);

    // Every other node down: the seed probe does not pick it either.
    net.calls.lock().unwrap().clear();
    for n in 1..4 {
        net.down.insert(id_of(n));
    }
    sync(&mut core, &net, o).await;
    assert_eq!(calls_to(&net.calls(), x), vec![]);
}

fn node_report() -> NodeInfoReport {
    NodeInfoReport {
        software: "barking-node 0.5.0".into(),
        protocol: 5,
        uptime_secs: 60,
        storage: FillTier::Low,
        wake: None,
        push_link: None,
        origin: None,
    }
}

/// Every test node speaks protocol 5; the cache of each holds a report
/// fetched `age` seconds ago.
fn with_cached_info(core: &mut Core, net: &mut Net, age: u64) {
    let mut state = load(core);
    let mut old = node_report();
    old.uptime_secs = 1;
    for n in 0..NODES {
        net.info.insert(id_of(n), node_report());
        net.rtt.insert(
            id_of(n),
            vec![Duration::from_millis(30), Duration::from_millis(50)],
        );
        state.info.insert(
            id_of(n),
            crate::state::CachedInfo {
                report: old.clone(),
                fetched_at: NOW - age,
                observed: None,
            },
        );
    }
    state.save(core).unwrap();
}

fn infos(calls: &[Call]) -> Vec<(NodeId, Option<NodeId>)> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::Info(n, r) => Some((*n, *r)),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn sync_records_latency_and_refreshes_stale_info() {
    // Control: the same sync, nodes without `Info`.
    let (_dir, mut core, net) = setup();
    let mut o = opts();
    o.push = Some(push_config());
    sync(&mut core, &net, o.clone()).await;
    let control = connects(&net.calls());

    // Cache 25 h old: refreshed on the sessions the sync opened anyway.
    let (_dir, mut core, mut net) = setup();
    with_cached_info(&mut core, &mut net, 25 * 3_600);
    sync(&mut core, &net, o.clone()).await;
    let calls = net.calls();
    assert_eq!(connects(&calls), control, "no dial just for Info");
    let asked = infos(&calls);
    assert!(!asked.is_empty());
    // The relay is named only to a node holding one of my subscriptions;
    // any other node is asked about itself.
    let relay = Some(push_config().relay.id);
    let subscribed = PushState::load(&core).unwrap().subscribed_nodes();
    for (n, r) in &asked {
        let expect = if subscribed.contains(n) { relay } else { None };
        assert_eq!(*r, expect, "{n:?}");
        let i = calls.iter().position(|c| *c == Call::Info(*n, *r)).unwrap();
        assert!(calls[..i].contains(&Call::Connect(*n)));
    }
    assert!(
        asked.iter().any(|(_, r)| r.is_some()),
        "a subscribed node is asked about the relay"
    );
    let asked_nodes: HashSet<NodeId> = asked.iter().map(|(n, _)| *n).collect();
    assert_eq!(asked_nodes.len(), asked.len(), "one Info per node");
    let state = load(&mut core);
    for n in 0..NODES {
        let id = id_of(n);
        let cached = state.info.get(&id).unwrap();
        if asked_nodes.contains(&id) {
            assert_eq!(cached.report, node_report());
            assert_eq!(cached.fetched_at, NOW);
            // The address the session reached is kept beside the report.
            let dialled = state.view.get(&id).unwrap().addrs()[0].ip();
            assert_eq!(cached.observed, Some(dialled), "{n}");
        } else {
            assert_eq!(cached.fetched_at, NOW - 25 * 3_600);
            assert_eq!(cached.observed, None);
        }
        // Latency of every node a session reached.
        if connects(&calls).contains(&id) {
            assert_eq!(state.latency.get(&id), Some(&vec![30, 50]), "{n}");
        } else {
            assert!(!state.latency.contains_key(&id));
        }
    }

    // Cache 2 h old: no `Info` at all. Push off: no relay asked about.
    let (_dir, mut core, mut net) = setup();
    with_cached_info(&mut core, &mut net, 2 * 3_600);
    sync(&mut core, &net, opts()).await;
    assert!(infos(&net.calls()).is_empty());
    let state = load(&mut core);
    assert!(!state.latency.is_empty());

    // Push off, stale cache: `Info` about the node itself.
    let (_dir, mut core, mut net) = setup();
    with_cached_info(&mut core, &mut net, 25 * 3_600);
    sync(&mut core, &net, opts()).await;
    let asked = infos(&net.calls());
    assert!(!asked.is_empty() && asked.iter().all(|(_, r)| r.is_none()));
}

/// Push on: a node that holds none of my subscriptions is never told the
/// relay that rings this device; one that holds one is asked about it.
#[tokio::test(start_paused = true)]
async fn info_names_the_relay_only_to_subscribed_nodes() {
    let (_dir, mut core, mut net) = setup();
    with_cached_info(&mut core, &mut net, 25 * 3_600);
    // Half the nodes take no subscription.
    for n in (0..NODES).step_by(2) {
        net.no_wake.insert(id_of(n));
    }
    let mut o = opts();
    o.push = Some(push_config());
    sync(&mut core, &net, o).await;
    let subscribed = PushState::load(&core).unwrap().subscribed_nodes();
    let asked = infos(&net.calls());
    let relay = Some(push_config().relay.id);
    let told: Vec<NodeId> = asked
        .iter()
        .filter(|(_, r)| r.is_some())
        .map(|(n, _)| *n)
        .collect();
    let not_told: Vec<NodeId> = asked
        .iter()
        .filter(|(_, r)| r.is_none())
        .map(|(n, _)| *n)
        .collect();
    assert!(!told.is_empty() && !not_told.is_empty(), "{asked:?}");
    for (n, r) in &asked {
        if subscribed.contains(n) {
            assert_eq!(*r, relay);
        } else {
            assert_eq!(*r, None, "a node without my subscription learns no relay");
        }
    }
}

/// The notification extension never asks `Info`; it records latency.
#[tokio::test(start_paused = true)]
async fn quick_sync_records_latency_without_info() {
    let (_dir, mut core, mut net) = setup();
    with_cached_info(&mut core, &mut net, 25 * 3_600);
    quick_sync(&mut core, &net, quick_opts()).await;
    let calls = net.calls();
    assert!(!connects(&calls).is_empty());
    assert!(infos(&calls).is_empty());
    let state = load(&mut core);
    for id in connects(&calls) {
        assert_eq!(state.latency.get(&id), Some(&vec![30, 50]));
    }
}

/// While the view is small, my rescue device's mailboxes get at most
/// `RESCUE_FALLBACKS_PER_SYNC` fallback lookups per full sync, two days of
/// the window in turn, all ten within `RESCUE_FALLBACK_TURNS` syncs; my
/// other mailboxes keep one each in the first sync.
#[tokio::test(start_paused = true)]
async fn rescue_mailbox_fallbacks_are_capped_and_rotate() {
    let (_dir, mut core, net) = setup();
    let rescue = core.watched_rescue_mailboxes(NOW);
    assert_eq!(rescue.len(), 10);
    let others: Vec<MailboxId> = core
        .watched_mailbox_groups(NOW)
        .unwrap()
        .intro
        .into_iter()
        .filter(|m| !rescue.iter().any(|(r, _)| r == m))
        .collect();
    assert!(!others.is_empty());
    assert!(load(&mut core).view.needs_fallback());
    let mut looked: HashSet<MailboxId> = HashSet::new();
    for turn in 0..RESCUE_FALLBACK_TURNS {
        sync(&mut core, &net, opts()).await;
        let state = load(&mut core);
        let now_looked: HashSet<MailboxId> = rescue
            .iter()
            .filter(|(m, _)| !state.fallbacks.due(m, NOW))
            .map(|(m, _)| *m)
            .collect();
        let new: Vec<u32> = rescue
            .iter()
            .filter(|(m, _)| now_looked.contains(m) && !looked.contains(m))
            .map(|(_, d)| *d)
            .collect();
        assert_eq!(new.len(), RESCUE_FALLBACKS_PER_SYNC, "turn {turn}");
        // Two days of the same turn, five days apart.
        assert!(
            new.iter().all(|d| d % RESCUE_FALLBACK_TURNS == turn),
            "turn {turn}"
        );
        assert!(others.iter().all(|m| !state.fallbacks.due(m, NOW)));
        looked = now_looked;
    }
    assert_eq!(looked.len(), rescue.len());
}

/// A view of 3 nodes, so that each is a responsible of every mailbox, the
/// first one scored best: every group goes to it first.
fn setup_one_responsible() -> (TempDir, Core, Net, NodeId) {
    let (dir, mut core) = subject(NOW);
    let mut state = NetState::new(true);
    let mut net = Net::default();
    for n in 0..3 {
        let r = record(n, NOW);
        state.view.insert(r.clone(), NOW);
        state.view.confirm(&id_of(n), NOW);
        net.records.insert(id_of(n), r);
    }
    state.view.entries.get_mut(&id_of(0)).unwrap().score = Score::new(0.99);
    state.save(&mut core).unwrap();
    (dir, core, net, id_of(0))
}

/// M5: on the sessions of `net`, my rescue device's mailboxes are fetched
/// in requests naming them alone, each on a session that carried nothing
/// else (dialled for it, closed after it); the best node also served my
/// other mailboxes, on sessions of their own. Returns the rescue fetches.
fn assert_rescue_apart(net: &Net, rescue: &HashSet<MailboxId>, best: NodeId) -> usize {
    let on_conn = net.on_conn();
    let mut rescue_conns: HashSet<usize> = HashSet::new();
    let mut rescue_fetches = 0;
    let mut other_on_best = false;
    for (n, c) in &on_conn {
        if let Call::Fetch(node, mbs, _) = c {
            let mine = mbs.iter().filter(|m| rescue.contains(m)).count();
            assert!(mine == 0 || mine == mbs.len(), "mixed request: {c:?}");
            if mine > 0 {
                rescue_conns.insert(*n);
                rescue_fetches += 1;
            } else if *node == best {
                other_on_best = true;
            }
        }
    }
    assert!(rescue_fetches > 0, "{on_conn:?}");
    assert!(other_on_best, "the best node serves my other mailboxes too");
    for n in &rescue_conns {
        let on_it: Vec<&Call> = on_conn
            .iter()
            .filter(|(m, _)| m == n)
            .map(|(_, c)| c)
            .collect();
        assert!(
            on_it.iter().all(|c| match c {
                Call::Fetch(_, mbs, _) => mbs.iter().all(|m| rescue.contains(m)),
                Call::Close(_) => true,
                _ => false,
            }),
            "session {n} carried something else: {on_it:?}"
        );
        assert!(
            matches!(on_it.last(), Some(Call::Close(_))),
            "session {n} closed after its fetch: {on_it:?}"
        );
    }
    rescue_fetches
}

/// M5: a full sync fetches my rescue device's mailboxes in requests of
/// their own, on sessions of their own, whether before or after my own
/// introductions, even with one node best for every mailbox; they still
/// count for `intro_partial` and keep their positions.
#[tokio::test(start_paused = true)]
async fn rescue_mailboxes_are_fetched_apart_on_sessions_of_their_own() {
    for at in [0, 1] {
        RESCUE_AT.with(|c| c.set(Some(at)));
        let (_dir, mut core, mut net, best) = setup_one_responsible();
        net.position = 7;
        let rescue = rescue_of(&core);
        assert!(!rescue.is_empty());
        let report = sync(&mut core, &net, opts()).await;
        assert!(!report.intro_partial, "at {at}");
        assert_rescue_apart(&net, &rescue, best);
        // Every rescue mailbox fetched, its position kept.
        let state = load(&mut core);
        let fetched: HashSet<MailboxId> = net
            .calls()
            .iter()
            .filter_map(|c| match c {
                Call::Fetch(_, mbs, _) => Some(mbs.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(rescue.iter().all(|m| fetched.contains(m)), "at {at}");
        let positions = state.resume(&best, &rescue.iter().copied().collect::<Vec<_>>());
        assert!(rescue.iter().all(|m| positions.seen.get(&m.0) == Some(&7)));
        // A second sync resumes them: they were not dropped as unwatched.
        net.calls.lock().unwrap().clear();
        sync(&mut core, &net, opts()).await;
        assert!(
            net.calls()
                .iter()
                .any(|c| matches!(c, Call::Fetch(_, mbs, pos)
                if mbs.iter().all(|m| rescue.contains(m)) && !pos.is_empty())),
            "at {at}"
        );
    }
    RESCUE_AT.with(|c| c.set(Some(1)));
}

/// M5: a rescue fetch failing keeps `intro_partial` up, and the session
/// kept with the node for my other requests survives it.
#[tokio::test(start_paused = true)]
async fn a_failed_rescue_fetch_leaves_the_intro_partial() {
    let (_dir, mut core, mut net, _) = setup_one_responsible();
    let rescue = rescue_of(&core);
    for m in &rescue {
        net.truncate_mailbox.insert(*m, FetchStop::Connection);
    }
    let report = sync(&mut core, &net, opts()).await;
    assert!(report.intro_partial);
    assert!(report.polled_all_sessions);
}

/// M5: a rescue fetch that fails on its own session (a node refusing a
/// second session from one address, say) leaves the node in the sync: the
/// session kept with it carries my later requests.
#[tokio::test(start_paused = true)]
async fn a_failed_rescue_session_keeps_the_node_in_the_sync() {
    let (_dir, mut core, mut net, best) = setup_one_responsible();
    let rescue = rescue_of(&core);
    // Every fetch naming a rescue mailbox times out; the rescue stage runs
    // first, the node's session kept from the sessions and deposits.
    net.fail_fetch_mailboxes = rescue.clone();
    RESCUE_AT.with(|c| c.set(Some(0)));
    let report = sync(&mut core, &net, opts()).await;
    RESCUE_AT.with(|c| c.set(Some(1)));
    assert!(report.intro_partial);
    let calls = net.calls();
    let is_rescue = |mbs: &Vec<MailboxId>| mbs.iter().all(|m| rescue.contains(m));
    let failed_at = positions_of(
        &calls,
        |c| matches!(c, Call::Fetch(n, mbs, _) if *n == best && is_rescue(mbs)),
    );
    assert!(!failed_at.is_empty(), "{calls:?}");
    // My own introductions still go to the best node, after it.
    assert!(
        calls[failed_at[0]..]
            .iter()
            .any(|c| matches!(c, Call::Fetch(n, mbs, _) if *n == best && !is_rescue(mbs))),
        "{calls:?}"
    );
}

/// M5: a quick sync too fetches my rescue device's mailboxes apart, on
/// sessions of their own, within the introductions' shared budget.
#[tokio::test(start_paused = true)]
async fn quick_sync_fetches_rescue_mailboxes_apart() {
    let (_dir, mut core, net, best) = setup_one_responsible();
    let today = barking_core::mailbox::day_of(NOW);
    let rescue: HashSet<MailboxId> = rescue_of(&core)
        .into_iter()
        .filter(|m| core.own_intro_mailboxes(&[today - 1, today]).contains(m))
        .collect();
    assert_eq!(rescue.len(), 2);
    let report = quick_sync(&mut core, &net, quick_opts()).await;
    assert!(!report.intro_partial);
    assert_rescue_apart(&net, &rescue, best);
}

/// The slot reads of a sync, by connection: every call made on a session
/// that read the slot.
fn slot_read_sessions(net: &Net) -> HashMap<usize, Vec<Call>> {
    let on_conn = net.on_conn();
    let reading: HashSet<usize> = on_conn
        .iter()
        .filter(|(_, c)| matches!(c, Call::GetSlot(_)))
        .map(|(n, _)| *n)
        .collect();
    let mut out: HashMap<usize, Vec<Call>> = HashMap::new();
    for (n, c) in on_conn {
        if reading.contains(&n) {
            out.entry(n).or_default().push(c);
        }
    }
    out
}

/// The `GetSlot` residual: a full sync of the admin reads its backup's
/// slot back (a cover read) once due after a write, as a restore would,
/// each node on a session that carries nothing else; then not again the
/// same day. No slot read before it is due, nor with the backup off.
#[tokio::test(start_paused = true)]
async fn sync_cover_reads_the_backup_after_a_write() {
    let (_dir, mut core, net) = setup();
    // Backup off: nothing read.
    sync(&mut core, &net, opts()).await;
    assert!(slot_read_sessions(&net).is_empty());
    core.enable_backup(NOW, &mut rand::rng()).unwrap();
    let w = core.backup_due(NOW).unwrap().expect("due once turned on");
    let slot_opts = SlotOptions {
        deadline: Duration::from_secs(30),
        allow_private: true,
        builtin: Vec::new(),
        now: Some(NOW),
        proof: barking_proto::slot::ProofParams::LIGHT,
    };
    let held = slots::write_slot(&mut core, &net, &w, slot_opts).await;
    assert_eq!(held.len(), crate::RESPONSIBLES);
    // Not due on the heels of the write.
    net.on_conn.lock().unwrap().clear();
    sync(&mut core, &net, opts()).await;
    assert!(slot_read_sessions(&net).is_empty());
    // A day later: read back from the nodes that took it, and more.
    let later = SyncOptions {
        now: Some(NOW + slots::COVER_EVERY_SECS),
        ..opts()
    };
    net.on_conn.lock().unwrap().clear();
    sync(&mut core, &net, later.clone()).await;
    let sessions = slot_read_sessions(&net);
    assert!(sessions.len() >= crate::RESPONSIBLES, "{sessions:?}");
    for (n, calls) in &sessions {
        assert!(
            calls
                .iter()
                .all(|c| matches!(c, Call::GetSlot(_) | Call::Close(_))),
            "session {n}: {calls:?}"
        );
    }
    // Once a day.
    net.on_conn.lock().unwrap().clear();
    sync(&mut core, &net, later).await;
    assert!(slot_read_sessions(&net).is_empty());
}

/// `core`'s backup was on the nodes of `asked`, and `taken` alone took its
/// deletion.
fn erase_pending(core: &mut Core, asked: &[NodeId], taken: &[NodeId]) {
    let names = |ids: &[NodeId]| ids.iter().map(short_id).collect::<Vec<_>>();
    let rng = &mut rand::rng();
    core.enable_backup(NOW - 200, rng).unwrap();
    let w = core.backup_due(NOW - 200).unwrap().unwrap();
    core.record_backup_written(
        w.seq,
        w.generation,
        names(asked),
        w.size_bucket,
        NOW - 200,
        rng,
    )
    .unwrap();
    core.erase_backup(NOW - 100, rng).unwrap();
    core.record_erase(names(asked), names(taken), NOW - 100, rng)
        .unwrap();
}

fn deletions(calls: &[Call]) -> HashSet<NodeId> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::DeleteSlot(n) => Some(*n),
            _ => None,
        })
        .collect()
}

/// A full sync of the device that holds the root sends the deletion again to
/// the nodes left, and to them only, after everything else; then no more. A
/// quick sync, a locked root, a sync without time left: nothing.
#[tokio::test(start_paused = true)]
async fn sync_finishes_a_pending_erase() {
    let (_dir, mut core, net) = setup();
    let nodes: Vec<NodeId> = (0..5).map(id_of).collect();
    erase_pending(&mut core, &nodes, &nodes[..3]);
    let left = |core: &Core| core.backup_status().unwrap().erase.map(|e| e.left);
    quick_sync(&mut core, &net, quick_opts()).await;
    core.protect_root(&[4; 32]).unwrap();
    core.lock_root().unwrap();
    sync(&mut core, &net, push_opts()).await;
    core.unlock_root(&[4; 32], NOW, &mut rand::rng()).unwrap();
    let short = SyncOptions {
        deadline: ERASE_RETRY_MIN_TIME - Duration::from_millis(1),
        ..opts()
    };
    sync(&mut core, &net, short).await;
    assert_eq!(left(&core), Some(2));
    assert_eq!(deletions(&net.calls()), HashSet::new());
    net.calls.lock().unwrap().clear();
    assert!(sync(&mut core, &net, push_opts()).await.network_up);
    let calls = net.calls();
    assert_eq!(deletions(&calls), nodes[3..].iter().copied().collect());
    let first = positions_of(&calls, |c| matches!(c, Call::DeleteSlot(_)))[0];
    let last = positions_of(&calls, |c| {
        !matches!(c, Call::DeleteSlot(_) | Call::Connect(_) | Call::Close(_))
    });
    assert!(last.iter().all(|i| *i < first));
    assert_eq!(left(&core), None);
    net.calls.lock().unwrap().clear();
    sync(&mut core, &net, push_opts()).await;
    assert_eq!(deletions(&net.calls()), HashSet::new());
}

/// A node that never answers a deletion, on a short sync: my message, the
/// fetches and the wake subscriptions are done as without it, the sync ends
/// in time, and the node is left alone for a while.
#[tokio::test(start_paused = true)]
async fn a_node_silent_to_an_erase_holds_no_sync() {
    let short = |now: u64| SyncOptions {
        deadline: Duration::from_secs(8),
        now: Some(now),
        ..push_opts()
    };
    let (_dir, mut core, net) = setup();
    let (bytes, _) = message(&mut core);
    let expected = sync(&mut core, &net, short(NOW)).await;
    let deposits = deposits_of(&net, &bytes);
    assert!(deposits > 0 && expected.subscribed > 0);
    let (_dir, mut core, mut net) = setup();
    let nodes: Vec<NodeId> = (0..5).map(id_of).collect();
    erase_pending(&mut core, &nodes, &nodes[..3]);
    net.hang_delete.insert(nodes[4]);
    let (bytes, _) = message(&mut core);
    let start = Instant::now();
    let report = sync(&mut core, &net, short(NOW)).await;
    let took = start.elapsed();
    assert!(took <= ERASE_RETRY_TIME, "{took:?}");
    assert_eq!(deposits_of(&net, &bytes), deposits);
    assert!(report.polled_all_sessions);
    assert_eq!(report.subscribed, expected.subscribed);
    let status = core.backup_status().unwrap();
    assert_eq!(status.nodes, [short_id(&nodes[4])]);
    // Not asked again before the back-off ends.
    for (now, asked) in [(NOW + 59, 0), (NOW + 60, 1)] {
        net.calls.lock().unwrap().clear();
        sync(&mut core, &net, short(now)).await;
        assert_eq!(deletions(&net.calls()).len(), asked);
    }
}

// Moderation bulletin (anti-abuse plan lot 5.3, spec §6.5).

fn bulletin_signer() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[77; 32])
}

/// A bulletin file excluding nobody, issued at `issued_at`.
fn bulletin_file(issued_at: u64) -> Vec<u8> {
    bulletin_with(issued_at, serde_json::Value::Null)
}

/// The same with this `admission` section.
fn bulletin_with(issued_at: u64, admission: serde_json::Value) -> Vec<u8> {
    let payload = serde_json::json!({
        "schema": 1, "issued_at": issued_at, "expires_at": issued_at + 72 * 3600,
        "exclusions": [], "stats": {}, "retired_keys": [], "admission": admission
    });
    barking_packet::bulletin::sign_file(
        &serde_json::to_vec(&payload).unwrap(),
        &[&bulletin_signer()],
    )
}

fn bulletin_asks(calls: &[Call]) -> Vec<NodeId> {
    calls
        .iter()
        .filter_map(|c| match c {
            Call::Bulletin(n) => Some(*n),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn bulletin_is_asked_on_sessions_already_open() {
    let (_dir, mut core, net) = setup();
    sync(&mut core, &net, opts()).await;
    let control = connects(&net.calls());

    let (_dir, mut core, mut net) = setup();
    core.set_bulletin_keys(vec![bulletin_signer().verifying_key()]);
    for n in 0..NODES {
        net.bulletins.insert(id_of(n), bulletin_file(NOW - 60));
    }
    sync(&mut core, &net, opts()).await;
    let calls = net.calls();
    assert_eq!(connects(&calls), control, "no dial just for the bulletin");
    let asked = bulletin_asks(&calls);
    assert!(!asked.is_empty() && asked.len() <= 3, "{asked:?}");
    for n in &asked {
        let i = calls.iter().position(|c| *c == Call::Bulletin(*n)).unwrap();
        assert!(calls[..i].contains(&Call::Connect(*n)));
    }
    assert_eq!(core.bulletin_have().unwrap(), Some(NOW - 60));

    // Held and fresh: the next sync does not ask again.
    let net = setup_with(&mut core);
    sync(&mut core, &net, opts()).await;
    assert!(bulletin_asks(&net.calls()).is_empty());
}

#[tokio::test(start_paused = true)]
async fn newer_bulletin_wins_over_an_older_one() {
    let older = NOW - 7_200;
    let newer = NOW - 60;
    // The 3 nodes asked are drawn at random: retry until they served both.
    for _ in 0..50 {
        let (_dir, mut core, mut net) = setup();
        core.set_bulletin_keys(vec![bulletin_signer().verifying_key()]);
        for n in 0..NODES {
            let at = if n % 2 == 0 { older } else { newer };
            net.bulletins.insert(id_of(n), bulletin_file(at));
        }
        sync(&mut core, &net, opts()).await;
        let asked = bulletin_asks(&net.calls());
        let odd = |id: &NodeId| (0..NODES).any(|n| n % 2 == 1 && id_of(n) == *id);
        if asked.iter().any(odd) && !asked.iter().all(odd) {
            assert_eq!(core.bulletin_have().unwrap(), Some(newer));
            return;
        }
    }
    panic!("the asked nodes never mixed older and newer bulletins");
}

#[tokio::test(start_paused = true)]
async fn node_serving_a_bad_bulletin_is_scored_as_failing() {
    let (_dir, mut core, net) = setup();
    sync(&mut core, &net, opts()).await;
    let control: Vec<f32> = (0..NODES).map(|n| score_of(&mut core, &id_of(n))).collect();

    let (_dir, mut core, mut net) = setup();
    core.set_bulletin_keys(vec![bulletin_signer().verifying_key()]);
    for n in 0..NODES {
        net.bulletins.insert(id_of(n), b"not a bulletin".to_vec());
    }
    sync(&mut core, &net, opts()).await;
    let asked = bulletin_asks(&net.calls());
    assert!(!asked.is_empty());
    for (n, before) in control.iter().enumerate() {
        let id = id_of(n);
        if asked.contains(&id) {
            assert!(score_of(&mut core, &id) < *before, "{n}");
        }
    }
    assert_eq!(core.bulletin_have().unwrap(), None);
}

// Signed relay lists asked of the relays.
mod relay_list {
    use barking_proto::bulletin::key_id;
    use barking_proto::relay_list::{RelayEntry, sign};
    use ed25519_dalek::SigningKey;

    use super::*;
    use crate::relay_lists::ListStore;

    fn key(n: u8) -> SigningKey {
        SigningKey::from_bytes(&[n; 32])
    }

    fn signer(n: u8) -> SignerId {
        key_id(&key(n).verifying_key())
    }

    fn entry(port: u16) -> RelayEntry {
        RelayEntry {
            id: id_of(0),
            addr: SocketAddr::from(([93, 184, 216, 34], port)),
        }
    }

    /// A list of signer `n`, valid 30 days from `NOW`.
    fn list(n: u8, seq: u64) -> Vec<u8> {
        sign(&key(n), seq, NOW - 100, NOW + 30 * DAY, &[entry(4433)])
    }

    /// `opts()`, trusting signer 1.
    fn list_opts() -> SyncOptions {
        SyncOptions {
            signer_keys: vec![key(1).verifying_key()],
            ..opts()
        }
    }

    /// The nodes answer the requests for a list with `replies`, in order.
    fn script(net: &Net, replies: impl IntoIterator<Item = ListReply>) {
        *net.relay_lists.lock().unwrap() = replies.into_iter().map(Some).collect();
    }

    /// These answers take that long, in milliseconds.
    fn delays(net: &Net, ms: impl IntoIterator<Item = u64>) {
        *net.list_delays.lock().unwrap() = ms.into_iter().map(Duration::from_millis).collect();
    }

    /// The requests for a list: node, signer, `have`.
    fn asks(net: &Net) -> Vec<(NodeId, SignerId, u64)> {
        let calls = net.calls();
        let asks = calls.iter().filter_map(|c| match c {
            Call::RelayList(n, s, have) => Some((*n, *s, *have)),
            _ => None,
        });
        asks.collect()
    }

    /// The `seq` of each list held.
    fn held(core: &Core) -> Vec<u64> {
        let store = ListStore::load(core).unwrap();
        store.valid(NOW).iter().map(|l| l.seq).collect()
    }

    fn due(core: &Core, now: u64) -> bool {
        ListStore::load(core).unwrap().relays_due(now)
    }

    fn scores(core: &mut Core) -> Vec<f32> {
        (0..NODES).map(|n| score_of(core, &id_of(n))).collect()
    }

    /// The nodes whose score a sync with these answers lowers, compared with
    /// the same sync asking for no list, in the order they were asked (one
    /// signer, so one request each).
    async fn blamed(replies: Vec<ListReply>) -> Vec<bool> {
        let (_dir, mut core, net) = setup();
        sync(&mut core, &net, opts()).await;
        let control = scores(&mut core);

        let (_dir, mut core, net) = setup();
        let count = replies.len();
        script(&net, replies);
        sync(&mut core, &net, list_opts()).await;
        let after = scores(&mut core);
        let asked = asks(&net);
        assert_eq!(asked.len(), count);
        for n in (0..NODES).filter(|n| asked.iter().all(|(id, ..)| *id != id_of(*n))) {
            assert_eq!(after[n], control[n], "{n} was not asked");
        }
        let lowered = asked.iter().map(|(id, ..)| {
            let n = (0..NODES).find(|n| id_of(*n) == *id).unwrap();
            after[n] < control[n]
        });
        lowered.collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_sync_keeps_the_newest_list_of_three_relays() {
        let (_dir, mut core, net) = setup();
        sync(&mut core, &net, opts()).await;
        let control = connects(&net.calls());

        let (_dir, mut core, net) = setup();
        script(&net, [5, 9, 7].map(|seq| Ok(Some(list(1, seq)))));
        sync(&mut core, &net, list_opts()).await;
        assert_eq!(connects(&net.calls()), control, "no dial just for a list");
        let asked = asks(&net);
        let nodes: HashSet<NodeId> = asked.iter().map(|(n, ..)| *n).collect();
        assert_eq!((asked.len(), nodes.len()), (3, 3), "{asked:?}");
        assert_eq!(held(&core), [9]);
        assert!(!due(&core, NOW));

        // A day later the relays are told which list is held.
        let net = setup_with(&mut core);
        let later = SyncOptions {
            now: Some(NOW + DAY),
            ..list_opts()
        };
        sync(&mut core, &net, later).await;
        let asked = asks(&net);
        assert_eq!(asked.len(), 3);
        assert!(asked.iter().all(|a| (a.1, a.2) == (signer(1), 9)));
    }

    #[tokio::test(start_paused = true)]
    async fn each_relay_is_asked_for_each_signer() {
        let (_dir, mut core, net) = setup();
        sync(&mut core, &net, opts()).await;
        let control = scores(&mut core);

        let (_dir, mut core, net) = setup();
        // The three are asked for signer 1's list at once; the second one
        // answers with signer 2's, after the first one gave both.
        let lists = [(1, 4), (2, 9), (1, 6), (2, 8)];
        script(&net, lists.map(|(n, s)| Ok(Some(list(n, s)))));
        delays(&net, [100, 200, 300]);
        let two = SyncOptions {
            signer_keys: vec![key(1).verifying_key(), key(2).verifying_key()],
            ..opts()
        };
        sync(&mut core, &net, two).await;
        let asked = asks(&net);
        assert!(asked[..3].iter().all(|a| (a.1, a.2) == (signer(1), 0)));
        // Caught lying, the second one is asked nothing more. The third is
        // told what the first one gave.
        assert_eq!(
            asked[3..],
            [(asked[0].0, signer(2), 0), (asked[2].0, signer(2), 8)]
        );
        let mut seqs = held(&core);
        seqs.sort_unstable();
        assert_eq!(seqs, [6, 8]);
        let liar = (0..NODES).find(|n| id_of(*n) == asked[1].0).unwrap();
        let after = scores(&mut core);
        let failure = crate::score::FAILURE_DELTA;
        assert!(
            (after[liar] - control[liar] - failure).abs() < 0.001,
            "scored once"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_highest_seq_wins_whatever_the_arrival_order() {
        for ms in [[100, 200, 300], [300, 200, 100], [200, 100, 300]] {
            let (_dir, mut core, net) = setup();
            script(&net, [5, 9, 7].map(|seq| Ok(Some(list(1, seq)))));
            delays(&net, ms);
            sync(&mut core, &net, list_opts()).await;
            assert_eq!(held(&core), [9], "{ms:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_lying_relay_is_scored_and_ignored() {
        let mut forged: serde_json::Value = serde_json::from_slice(&list(1, 9)).unwrap();
        let other: serde_json::Value = serde_json::from_slice(&list(1, 8)).unwrap();
        forged["sig"] = other["sig"].clone();
        let forged = serde_json::to_vec(&forged).unwrap();
        let bad_entry = sign(&key(1), 9, NOW - 100, NOW + DAY, &[entry(0)]);

        let garbage = b"not a list".to_vec();
        let lies = [garbage, forged.clone(), bad_entry].map(|l| Ok(Some(l)));
        assert_eq!(blamed(lies.to_vec()).await, [true, true, true]);
        // Signed by a key other than the one asked for; the honest answers
        // around it are not blamed.
        let answers = [list(1, 5), list(2, 9), list(1, 6)].map(|l| Ok(Some(l)));
        assert_eq!(blamed(answers.to_vec()).await, [false, true, false]);

        let (_dir, mut core, net) = setup();
        script(&net, [forged, list(1, 5)].map(|l| Ok(Some(l))));
        sync(&mut core, &net, list_opts()).await;
        assert_eq!(held(&core), [5]);
    }

    /// A list of a later schema, signed by key 1: its fields are not ours.
    fn later_schema() -> Vec<u8> {
        let payload = br#"{"schema":2,"seq":99,"relays":{"eu":[]},"region":"eu"}"#;
        let signed = [barking_proto::relay_list::LIST_SIG_CONTEXT, payload].concat();
        let sig = ed25519_dalek::Signer::sign(&key(1), &signed);
        let b64 = data_encoding::BASE64URL_NOPAD;
        serde_json::to_vec(&serde_json::json!({
            "payload": b64.encode(payload),
            "keyid": data_encoding::HEXLOWER.encode(&key_id(&key(1).verifying_key())),
            "sig": b64.encode(&sig.to_bytes()),
        }))
        .unwrap()
    }

    /// A relay newer than this app, and the operator's list with it.
    #[tokio::test(start_paused = true)]
    async fn a_relay_serving_a_later_schema_is_not_scored() {
        let later = || Ok(Some(later_schema()));
        assert_eq!(blamed(vec![later(), Ok(None), later()]).await, [false; 3]);
        let (_dir, mut core, net) = setup();
        script(&net, [later(), Ok(Some(list(1, 5)))]);
        sync(&mut core, &net, list_opts()).await;
        assert_eq!(held(&core), [5]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_or_old_relay_is_not_scored() {
        // Older than the first one's, then the same again.
        let old = [list(1, 9), list(1, 5), list(1, 9)].map(|l| Ok(Some(l)));
        assert_eq!(blamed(old.to_vec()).await, [false; 3]);
        let silent = [
            Err(DialError::Timeout),
            Ok(None),
            Err(DialError::Refused(ErrorReason::RateLimited)),
        ];
        assert_eq!(blamed(silent.to_vec()).await, [false; 3]);
        // Only the dates are wrong: maybe this device's clock is.
        let expired = sign(&key(1), 9, NOW - DAY, NOW - 1, &[entry(4433)]);
        let future = sign(&key(1), 9, NOW + DAY, NOW + 2 * DAY, &[entry(4433)]);
        let dated = vec![Ok(Some(expired)), Ok(Some(future)), Ok(None)];
        assert_eq!(blamed(dated).await, [false; 3]);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_asked_within_24_hours() {
        let (_dir, mut core, net) = setup();
        // One relay answers, without a list: enough to wait a day.
        script(
            &net,
            [Err(DialError::Timeout), Ok(None), Err(DialError::Timeout)],
        );
        sync(&mut core, &net, list_opts()).await;
        assert_eq!(asks(&net).len(), 3);
        let at = |now| SyncOptions {
            now: Some(now),
            ..list_opts()
        };
        for (now, count) in [(NOW + DAY - 1, 0), (NOW + DAY, 3)] {
            let net = setup_with(&mut core);
            sync(&mut core, &net, at(now)).await;
            assert_eq!(asks(&net).len(), count, "{}", now - NOW);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn relays_that_do_not_answer_are_asked_again() {
        let (_dir, mut core, net) = setup();
        let refused = Err(DialError::Refused(ErrorReason::RateLimited));
        script(
            &net,
            [
                Err(DialError::Timeout),
                refused,
                Err(DialError::Unreachable),
            ],
        );
        sync(&mut core, &net, list_opts()).await;
        assert_eq!(asks(&net).len(), 3);
        assert!(due(&core, NOW));
        assert_eq!(
            core.transport_state(crate::relay_lists::LISTS_KEY).unwrap(),
            None
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_protocol_9_relay_is_neither_asked_nor_counted() {
        let (_dir, mut core, net) = setup();
        sync(&mut core, &net, list_opts()).await;
        let control = scores(&mut core);

        // All of them: nobody answered, so the next sync asks again.
        let (_dir, mut core, mut net) = setup();
        net.v9 = (0..NODES).map(id_of).collect();
        sync(&mut core, &net, list_opts()).await;
        assert!(asks(&net).is_empty());
        assert!(due(&core, NOW));
        assert_eq!(scores(&mut core), control);

        // All but the 3 asked first: they are found among the others.
        let (_dir, mut core, net) = setup();
        sync(&mut core, &net, list_opts()).await;
        let new: HashSet<NodeId> = asks(&net).iter().map(|(n, ..)| *n).collect();
        assert_eq!(new.len(), 3);
        let (_dir, mut core, mut net) = setup();
        net.v9 = (0..NODES).map(id_of).filter(|n| !new.contains(n)).collect();
        sync(&mut core, &net, list_opts()).await;
        let asked: HashSet<NodeId> = asks(&net).iter().map(|(n, ..)| *n).collect();
        assert_eq!(asked, new);
    }

    #[tokio::test(start_paused = true)]
    async fn a_relay_that_hangs_on_a_list_does_not_fail_the_sync() {
        let (_dir, mut core, net) = setup();
        *net.relay_lists.lock().unwrap() = VecDeque::from([Some(Ok(Some(list(1, 5)))), None]);
        let report = sync(&mut core, &net, list_opts()).await;
        assert_eq!(asks(&net).len(), 3);
        assert_eq!(report.error, None);
        assert!(
            report.polled_all_sessions && report.fetched_all,
            "{report:?}"
        );
        assert_eq!(held(&core), [5]);
    }

    /// A first sync, short: the bulletin brings the admission section, then
    /// the first relay asked for a list hangs.
    #[tokio::test(start_paused = true)]
    async fn after_a_relay_that_hangs_the_next_are_asked_and_the_tokens_too() {
        use barking_proto::admission::{DaySecret, GateRef, Section};
        let seal = barking_proto::push::SealKey::from_secret(&[4; 32]);
        let day = DaySecret::generate(day_of(NOW)).unwrap();
        let section = Section {
            open: true,
            gates: vec![GateRef {
                id: NodeId([9; 32]),
                host: "gate.test".into(),
                port: 7700,
                seal: Box::new(*seal.public()),
            }],
            keys: vec![day.public().unwrap()],
        };
        let (_dir, mut core, mut net) = setup();
        core.set_bulletin_keys(vec![bulletin_signer().verifying_key()]);
        for n in 0..NODES {
            let bulletin = bulletin_with(NOW - 60, section.to_json());
            net.bulletins.insert(id_of(n), bulletin);
        }
        *net.relay_lists.lock().unwrap() =
            VecDeque::from([None, Some(Ok(Some(list(1, 5)))), Some(Ok(Some(list(1, 6))))]);
        let short = SyncOptions {
            deadline: Duration::from_secs(8),
            ..list_opts()
        };
        let report = sync(&mut core, &net, short).await;
        assert_eq!(asks(&net).len(), 3);
        assert_eq!(held(&core), [6]);
        assert!(!due(&core, NOW));
        // The test nodes know no gate: the request reached one of them.
        assert_eq!(report.admission, Some(AdmissionStatus::GateUnreachable));
    }

    /// A slow link: every relay takes 2 s.
    #[tokio::test(start_paused = true)]
    async fn three_slow_relays_answer_within_one_stage() {
        let (_dir, mut core, net) = setup();
        script(&net, [5, 6, 7].map(|seq| Ok(Some(list(1, seq)))));
        delays(&net, [2_000; 3]);
        let start = Instant::now();
        sync(&mut core, &net, list_opts()).await;
        assert!(start.elapsed() < RELAY_LIST_STAGE);
        assert_eq!(asks(&net).len(), 3);
        assert_eq!(held(&core), [7]);
    }

    #[tokio::test(start_paused = true)]
    async fn relays_that_miss_the_cap_keep_their_score_and_session() {
        let (_dir, mut core, net) = setup();
        sync(&mut core, &net, opts()).await;
        let control = scores(&mut core);

        let (_dir, mut core, net) = setup();
        script(
            &net,
            [(1, 5), (1, 5), (1, 5), (2, 6)].map(|(n, s)| Ok(Some(list(n, s)))),
        );
        delays(&net, [2_000; 6]);
        let two = SyncOptions {
            signer_keys: vec![key(1).verifying_key(), key(2).verifying_key()],
            ..opts()
        };
        let start = Instant::now();
        sync(&mut core, &net, two).await;
        // Signer 1's list came at 2 s, signer 2's is cut at 3 s.
        assert!(start.elapsed() < RELAY_LIST_STAGE + Duration::from_millis(100));
        assert_eq!(asks(&net).len(), 6);
        assert_eq!(held(&core), [5]);
        assert!(!due(&core, NOW));
        assert_eq!(scores(&mut core), control);
        // The sessions are still there to close at the end.
        let on_conn = net.on_conn();
        for (n, c) in &on_conn {
            if let Call::RelayList(id, ..) = c {
                assert!(on_conn.contains(&(*n, Call::Close(*id))), "{id:?}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_quick_sync_never_asks() {
        let (_dir, mut core, net) = setup();
        let report = quick_sync(&mut core, &net, quick_opts()).await;
        assert!(report.network_up);
        assert!(asks(&net).is_empty());
        assert!(due(&core, NOW));
    }

    #[tokio::test(start_paused = true)]
    async fn an_empty_signer_table_asks_nothing() {
        let (_dir, mut core, net) = setup();
        script(&net, [Ok(Some(list(1, 5)))]);
        sync(&mut core, &net, opts()).await;
        assert!(asks(&net).is_empty());
        assert!(held(&core).is_empty());
        assert!(due(&core, NOW));
    }

    #[tokio::test(start_paused = true)]
    async fn the_switch_does_not_stop_the_relays() {
        let (_dir, mut core, net) = setup();
        let mut store = ListStore::default();
        store.set_web_enabled(false);
        store.save(&mut core).unwrap();
        script(&net, [Ok(Some(list(1, 5)))]);
        sync(&mut core, &net, list_opts()).await;
        assert_eq!(held(&core), [5]);
        assert!(!ListStore::load(&core).unwrap().web_enabled());
    }
}

// --- Silent relays ---

/// The app's foreground sync.
const APP_SYNC: Duration = Duration::from_secs(8);

fn app_sync(proven: &[usize]) -> SyncOptions {
    SyncOptions {
        deadline: APP_SYNC,
        after_silence: proven
            .iter()
            .map(|n| id_of(*n))
            .collect::<HashSet<_>>()
            .into(),
        ..opts()
    }
}

/// `setup`, the nodes `silent` never answering a dial, and scored best.
fn setup_silent(silent: std::ops::Range<usize>) -> (TempDir, Core, Net) {
    let (dir, mut core, mut net) = setup();
    let mut state = load(&mut core);
    for id in silent.map(id_of) {
        for _ in 0..30 {
            state.view.apply_score(&id, ScoreEvent::Success, NOW, true);
        }
        net.hang_connect.insert(id);
        net.hang.insert(id);
    }
    state.save(&mut core).unwrap();
    (dir, core, net)
}

/// The relays silent at first are left out of the sync, and the other ones
/// take their places: it does all its work well within the app's time.
#[tokio::test(start_paused = true)]
async fn a_relay_proven_alive_is_used_past_ten_silent_ones() {
    let (_dir, mut core, net) = setup_silent(0..10);
    let start = Instant::now();
    let report = sync(&mut core, &net, app_sync(&[10])).await;
    assert!(start.elapsed() < Duration::from_secs(3), "{report:?}");
    assert!(report.polled_all_sessions && !report.intro_partial);
    assert!(report.acks_deposited > 0 && report.first_copies > 0);
    // Nobody is failed for one short silence, and nobody is forgotten.
    assert_eq!(report.after_silence.proven(), &HashSet::from([id_of(10)]));
    let state = load(&mut core);
    assert_eq!((state.view.len(), state.down_failed.len()), (NODES, 10));
    for n in 0..10 {
        assert_eq!(state.view.get(&id_of(n)).unwrap().score.value(), 1.0);
    }
}

/// A silent relay is dialled again at each sync, and used as soon as it
/// answers.
#[tokio::test(start_paused = true)]
async fn a_relay_left_out_comes_back_when_it_answers() {
    let (_dir, mut core, mut net) = setup_silent(0..10);
    let first = sync(&mut core, &net, app_sync(&[10])).await;
    net.hang_connect.clear();
    net.hang.clear();
    let opts = SyncOptions {
        after_silence: first.after_silence,
        ..app_sync(&[])
    };
    let start = Instant::now();
    let second = sync(&mut core, &net, opts).await;
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert!(second.after_silence.is_over(), "nobody left out any more");
    assert!(load(&mut core).down_failed.is_empty());
}

/// Silent once proves little. Silent again while others answer is a failure,
/// so that a relay gone for good is avoided when the mode ends: the ordinary
/// syncs that follow do without it, in the same time.
#[tokio::test(start_paused = true)]
async fn what_is_learned_outlives_the_syncs_after_a_silence() {
    let (_dir, mut core, net) = setup_silent(0..7);
    let mut after = app_sync(&[10]).after_silence;
    let mut n = 0;
    while !after.is_over() {
        assert!(n < AFTER_SILENCE_SYNCS);
        assert_eq!(after.is_first(), n == 0);
        let opts = SyncOptions {
            after_silence: after,
            ..app_sync(&[])
        };
        let report = sync(&mut core, &net, opts).await;
        assert!(report.polled_all_sessions, "sync {n}: {report:?}");
        let expected = (1.0 - 0.1 * f32::from(n)).max(0.1);
        let score = score_of(&mut core, &id_of(0));
        assert!((score - expected).abs() < 0.001, "sync {n}: {score}");
        after = report.after_silence;
        // Never fed by the answers of a sync: the same relay throughout.
        assert!(after.is_over() || *after.proven() == HashSet::from([id_of(10)]));
        n += 1;
    }
    // Every silent relay is avoided by then.
    let view = load(&mut core).view;
    assert!((0..7).all(|n| view.get(&id_of(n)).unwrap().avoided(NOW)));
    for late in [0, 60, 120, 180, 3 * 3600, 86_400, 3 * 86_400] {
        let opts = SyncOptions {
            now: Some(NOW + late),
            ..app_sync(&[])
        };
        let report = sync(&mut core, &net, opts).await;
        assert!(report.polled_all_sessions, "{late}: {report:?}");
    }
}

/// How many session mailboxes `core` watches at `now`, how many of them a
/// live real responsible was asked for, going by `calls`, and the live real
/// responsibles never dialled.
fn reach(core: &mut Core, net: &Net, now: u64) -> (usize, usize, HashSet<NodeId>) {
    let calls = net.calls();
    let dialled: HashSet<NodeId> = connects(&calls).into_iter().collect();
    let view = load(core).view;
    let boxes = core.watched_mailbox_groups(now).unwrap().sessions;
    let mut undialled = HashSet::new();
    let read = boxes.iter().filter(|m| {
        let ids = view.responsibles(m, now).into_iter();
        let live: Vec<NodeId> = ids.filter(|id| !net.hang_connect.contains(id)).collect();
        undialled.extend(live.iter().filter(|id| !dialled.contains(id)));
        let asked =
            |c: &Call| matches!(c, Call::Fetch(n, ms, _) if ms.contains(m) && live.contains(n));
        live.is_empty() || calls.iter().any(asked)
    });
    (boxes.len(), read.count(), undialled)
}

/// N1: a view larger than what is dialled at once, `silent` relays silent
/// and one proven alive. Over four hours of syncs, no live responsible is
/// left out for not having been dialled: each mailbox is read on one of its
/// own live responsibles, at every sync, the first one included.
async fn no_live_relay_is_shut_out(
    at_once: usize,
    silent: std::ops::Range<usize>,
    proven: &[usize],
) {
    AT_ONCE_IN_TESTS.set(at_once);
    let (_dir, mut core, net) = setup_silent(silent.clone());
    let mut after = app_sync(proven).after_silence;
    for n in 0..9 {
        let now = NOW + n * 1800;
        net.calls.lock().unwrap().clear();
        let opts = SyncOptions {
            after_silence: after,
            now: Some(now),
            ..app_sync(&[])
        };
        let report = sync(&mut core, &net, opts).await;
        let (boxes, read, undialled) = reach(&mut core, &net, now);
        assert_eq!(read, boxes, "sync {n}, not dialled: {undialled:?}");
        assert!(report.polled_all_sessions, "sync {n}: {report:?}");
        after = report.after_silence;
    }
}

#[tokio::test(start_paused = true)]
async fn two_silent_relays_do_not_shut_the_live_ones_out() {
    no_live_relay_is_shut_out(4, 1..3, &[0]).await;
}

#[tokio::test(start_paused = true)]
async fn two_silent_relays_do_not_shut_the_live_ones_out_after_many_proven() {
    no_live_relay_is_shut_out(5, 0..2, &[6, 7, 8]).await;
}

#[tokio::test(start_paused = true)]
async fn most_relays_silent_do_not_shut_the_live_ones_out() {
    no_live_relay_is_shut_out(4, 0..6, &[10]).await;
}

/// Every relay dialled in the first round but the proven one is silent: the
/// responsibles there was no room for are dialled in a second one, not
/// taken as silent, and the silent ones among them cost no more than that.
#[tokio::test(start_paused = true)]
async fn relays_beyond_the_first_round_are_dialled_in_a_second_one() {
    AT_ONCE_IN_TESTS.set(6);
    let (_dir, mut core, net) = setup_silent(0..9);
    let start = Instant::now();
    let report = sync(&mut core, &net, app_sync(&[10])).await;
    assert!(report.polled_all_sessions, "{report:?}");
    assert!(start.elapsed() <= 2 * SILENT_AFTER, "{:?}", start.elapsed());
    let dialled: HashSet<NodeId> = connects(&net.calls()).into_iter().collect();
    assert_eq!(dialled.len(), NODES);
}

/// The syncs that follow wait for the silent relays once: these are dialled
/// again, all of them, with those that may not be silent.
#[tokio::test(start_paused = true)]
async fn the_next_syncs_wait_once_for_the_silent_relays() {
    AT_ONCE_IN_TESTS.set(6);
    let (_dir, mut core, net) = setup_silent(0..6);
    let mut after = sync(&mut core, &net, app_sync(&[10])).await.after_silence;
    for n in 0..5 {
        net.calls.lock().unwrap().clear();
        let opts = SyncOptions {
            after_silence: after,
            ..app_sync(&[])
        };
        let start = Instant::now();
        let report = sync(&mut core, &net, opts).await;
        assert_eq!(start.elapsed(), SILENT_AFTER, "sync {n}");
        assert!(report.polled_all_sessions, "{report:?}");
        let dialled: HashSet<NodeId> = connects(&net.calls()).into_iter().collect();
        assert_eq!(dialled.len(), NODES);
        after = report.after_silence;
    }
}

/// Mailboxes read only on relays standing in for responsibles that were not
/// even dialled are not read: the window must not move past them.
#[tokio::test(start_paused = true)]
async fn a_stand_in_is_not_enough_while_a_responsible_was_not_dialled() {
    let (_dir, mut core, net) = setup();
    let boxes = core.watched_mailbox_groups(NOW).unwrap().sessions;
    let m = boxes[0];
    let real = load(&mut core).view.responsibles(&m, NOW);
    let read = async |core: &mut Core, dialled: &[NodeId]| {
        let state = load(core);
        let until = Instant::now() + APP_SYNC;
        let mut run = Run::new(core, &net, state, NOW, until, 0);
        run.left_out.extend(&real);
        run.dialed.extend(dialled);
        run.fetch_stage(&[m], fetch::FetchKind::Sessions).await
    };
    assert!(!read(&mut core, &real[1..]).await);
    assert!(read(&mut core, &real).await);
}

/// N3: told of no relay just proven alive, a sync does what it did before
/// there was such a thing, whatever an outage left in the state: one relay
/// at a time, those that failed lately last, and nobody left out.
#[tokio::test(start_paused = true)]
async fn an_ordinary_sync_dials_one_relay_at_a_time() {
    let (_dir, mut core, net) = setup_silent(0..4);
    let mut state = load(&mut core);
    state.note_down_failures((0..10).map(id_of), NOW);
    state.save(&mut core).unwrap();
    let report = sync(&mut core, &net, app_sync(&[])).await;
    // The relay the mailboxes start with is the live one not noted, or the
    // one the order of the state gives; a silent one takes all the time.
    let calls = net.calls();
    let first_answer = calls.iter().position(|c| !matches!(c, Call::Connect(_)));
    let dialled = connects(&calls[..first_answer.unwrap_or(calls.len())]);
    assert_eq!(dialled.len(), 1, "dialled at once: {dialled:?}");
    assert!(report.after_silence.is_over());
}

/// Nobody answers: the connection is at fault, not the relays.
#[tokio::test(start_paused = true)]
async fn nothing_is_held_against_relays_when_none_answers() {
    let (_dir, mut core, net) = setup_silent(0..NODES);
    let report = sync(&mut core, &net, app_sync(&[10])).await;
    assert!(!report.network_up);
    // The next sync starts as this one did.
    assert_eq!(report.after_silence, app_sync(&[10]).after_silence);
    assert!(load(&mut core).down_failed.is_empty());
}

/// On a slow link every relay is slow: none is taken as silent for it.
#[tokio::test(start_paused = true)]
async fn slow_relays_are_not_silent_ones() {
    let (_dir, mut core, mut net) = setup();
    for n in 0..NODES {
        let secs = if n < 5 { 3 } else { 5 };
        net.connect_delay_on
            .insert(id_of(n), Duration::from_secs(secs));
    }
    let report = sync(&mut core, &net, app_sync(&[0])).await;
    assert!(report.network_up && report.after_silence.is_over());
    assert!(load(&mut core).down_failed.is_empty());
}

/// Every relay answers: the one proven alive changes nothing.
#[tokio::test(start_paused = true)]
async fn a_healthy_network_loses_no_relay_to_a_proven_one() {
    let (_dir, mut core, net) = setup();
    let mut other = setup();
    let report = sync(&mut core, &net, app_sync(&[10])).await;
    let usual = sync(&mut other.1, &other.2, app_sync(&[])).await;
    assert!(report.after_silence.is_over());
    assert_eq!(report.mailboxes_polled, usual.mailboxes_polled);
    // The same relays serve the same mailboxes.
    let served = |net: &Net| -> HashSet<NodeId> {
        let calls = net.calls();
        let fetch = |c: &Call| match c {
            Call::Fetch(n, ..) => Some(*n),
            _ => None,
        };
        calls.iter().filter_map(fetch).collect()
    };
    assert_eq!(served(&net), served(&other.2));
}

/// Told nothing, short syncs that each end on a silent relay do not all end
/// on the same one: every mailbox having a live responsible, they are all
/// read in the end.
#[tokio::test(start_paused = true)]
async fn syncs_cut_by_a_silent_relay_converge() {
    let (_dir, mut core, net) = setup_silent(0..4);
    let mut ended_on = HashSet::new();
    for _ in 0..5 {
        let report = sync(&mut core, &net, app_sync(&[])).await;
        if report.polled_all_sessions {
            return;
        }
        let calls = std::mem::take(&mut *net.calls.lock().unwrap());
        let last = connects(&calls).pop().unwrap();
        assert!(ended_on.insert(last), "the same relay again");
    }
    panic!("never read every mailbox");
}
