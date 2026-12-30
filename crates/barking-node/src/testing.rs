//! Test harness: real nodes on 127.0.0.1, for the integration tests of this
//! crate and of the client crates (`barking-net`, `barking-cli`).
//!
//! Behind the non-default `test-harness` feature: production builds
//! (`scripts/repro-build.sh`, `cargo build -p barking-node`) never compile
//! it. Everything here relaxes the spec for a single shared address: private
//! addresses allowed, diversity limits lifted, per-address caps (slot
//! creations and slot proof checks included) raised,
//! cadences brought down to `TICK`, and the test-only hooks of
//! `ServerConfig` (`test_swallow_deposits`, `test_response_delay`,
//! `test_send_rate`, `test_purge_interval`, `test_chunk_rate`), and a clock
//! offset shared by the nodes of the process (`set_clock_offset`).

use std::collections::{BTreeSet, HashSet};
use std::net::{SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use barking_dht::{BootstrapEntry, DiversityLimits};
use barking_proto::client::{Client, Session};
use barking_proto::slot::ProofParams;
use barking_proto::{NodeId, PROTOCOL_VERSION, RecordPolicy, Request, Response};
use ed25519_dalek::SigningKey;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::config::{DEFAULT_REPLICATION_BYTES_PER_HOUR, DhtConfig};
use crate::limits::ChunkLimits;
use crate::server::{self, ServerConfig, ServerStats};
use crate::wake::WakeConfig;
use crate::{NodeStore, Policy};

/// Generous timeout for any test wait.
pub const LONG: Duration = Duration::from_secs(20);
/// Reduced proof-of-work difficulty for fast tests.
pub const TEST_BITS: u8 = 8;
/// Maintenance and replication cadence of the test nodes.
pub const TICK: Duration = Duration::from_millis(200);
/// Diversity limits of the local networks: all nodes share the /24 of
/// 127.0.0.1.
pub const LOCAL: DiversityLimits = DiversityLimits::NONE;

/// Key seeds that solve the 20-bit puzzle: the first eleven keys of
/// `generate_node_key` on `StdRng::seed_from_u64(4243)`, drawn once in
/// optimized mode (~15 s per key without optimization).
pub const SEEDS: [[u8; 32]; 11] = [
    [
        66, 125, 129, 83, 32, 106, 225, 91, 180, 232, 72, 26, 247, 131, 101, 82, 217, 244, 181, 75,
        156, 236, 14, 63, 198, 19, 50, 80, 99, 40, 172, 214,
    ],
    [
        132, 124, 253, 169, 65, 12, 180, 150, 216, 192, 72, 216, 245, 177, 206, 219, 134, 97, 245,
        5, 63, 158, 43, 124, 74, 232, 33, 130, 79, 123, 173, 159,
    ],
    [
        234, 137, 237, 175, 142, 105, 110, 146, 110, 20, 38, 242, 125, 235, 114, 172, 231, 15, 182,
        90, 226, 94, 55, 247, 224, 138, 67, 252, 70, 225, 56, 156,
    ],
    [
        166, 182, 165, 103, 105, 4, 202, 102, 34, 253, 254, 113, 121, 70, 72, 199, 59, 6, 50, 5, 5,
        79, 142, 48, 79, 62, 60, 146, 133, 166, 36, 137,
    ],
    [
        181, 107, 144, 32, 133, 91, 24, 125, 131, 19, 59, 4, 163, 25, 94, 26, 188, 68, 48, 99, 139,
        21, 14, 153, 137, 147, 95, 178, 173, 241, 135, 60,
    ],
    [
        143, 9, 122, 62, 15, 150, 214, 180, 8, 202, 136, 239, 60, 164, 122, 76, 126, 126, 205, 31,
        254, 86, 31, 61, 35, 75, 140, 11, 153, 195, 38, 31,
    ],
    [
        100, 45, 18, 125, 17, 100, 71, 236, 188, 86, 88, 173, 1, 219, 74, 150, 172, 49, 7, 166, 21,
        85, 113, 31, 196, 96, 235, 121, 65, 81, 37, 79,
    ],
    [
        108, 2, 96, 230, 104, 186, 14, 87, 51, 93, 113, 146, 186, 122, 40, 106, 197, 25, 211, 137,
        48, 62, 158, 201, 63, 90, 197, 153, 234, 2, 137, 198,
    ],
    [
        100, 235, 137, 137, 164, 69, 18, 125, 42, 2, 92, 148, 76, 239, 254, 124, 121, 53, 100, 210,
        223, 3, 61, 255, 247, 186, 230, 223, 182, 226, 78, 49,
    ],
    [
        31, 218, 187, 199, 22, 51, 5, 234, 203, 4, 46, 116, 191, 59, 174, 161, 96, 208, 232, 157,
        43, 32, 245, 66, 69, 19, 53, 207, 121, 21, 18, 98,
    ],
    [
        154, 84, 109, 217, 229, 209, 30, 44, 94, 56, 148, 35, 60, 27, 37, 204, 66, 116, 195, 68,
        71, 85, 233, 218, 72, 130, 249, 253, 120, 51, 172, 162,
    ],
];

/// Node key `n` (a seed of `SEEDS`).
pub fn key(n: usize) -> SigningKey {
    SigningKey::from_bytes(&SEEDS[n])
}

pub fn id_of(k: &SigningKey) -> NodeId {
    NodeId::from_public_key(&k.verifying_key())
}

fn now() -> u64 {
    server::unix_now()
}

/// Moves the clock of every node of this process `secs` seconds ahead of
/// the system clock (0: back to it), for tests that need the nodes a day
/// later (expiry, purge). Process-wide: nextest runs each test in a
/// process of its own; under `cargo test`, hold the caller's lock.
pub fn set_clock_offset(secs: u64) {
    server::TEST_CLOCK_OFFSET.store(secs, std::sync::atomic::Ordering::Relaxed);
}

/// How a test node runs; kept so that it can be restarted as it was.
#[derive(Clone, Debug)]
pub struct NodeSpec {
    /// Key index in `SEEDS`.
    pub n: usize,
    /// Hash table; `None`: plain relay.
    pub dht: Option<DhtConfig>,
    /// Diversity limits of the table.
    pub limits: DiversityLimits,
    /// All nodes and the test clients share 127.0.0.1: the per-address
    /// caps and that group's rate are lifted. Otherwise only the per-/24
    /// connection cap is, and the rate buckets keep their spec values.
    pub shared_ip: bool,
    /// Base proof-of-work difficulty.
    pub pow_bits: u8,
    /// `ServerConfig::test_swallow_deposits`.
    pub swallow_deposits: bool,
    /// `ServerConfig::test_response_delay`.
    pub response_delay: Option<Duration>,
    /// `ServerConfig::test_send_rate`.
    pub send_rate: Option<u64>,
    /// `ServerConfig::test_purge_interval`.
    pub purge_interval: Option<Duration>,
    /// `ServerConfig::wake`.
    pub wake: WakeConfig,
    /// `ServerConfig::wake_allow_private`: the fake relay is on 127.0.0.1.
    pub wake_allow_private: bool,
    /// `ServerConfig::version`: highest protocol version spoken (an older
    /// node, for the clients' fallbacks).
    pub version: u16,
    /// `ServerConfig::slot_proof`: the network's by default, which the
    /// clients of other crates use; `ProofParams::LIGHT` for tests that
    /// create many slots and solve with it.
    pub slot_proof: ProofParams,
    /// `ChunkLimits::max_bytes` (`attachments_max_bytes`): the spec's
    /// default; 0 disables attachments.
    pub attachments_max_bytes: u64,
    /// `ChunkLimits::bytes_per_ip_per_day`: lifted by default (1 TiB), the
    /// tests' clients sharing 127.0.0.1.
    pub chunk_bytes_per_ip_per_day: u64,
    /// `ChunkLimits::held_percent_per_ip`, `held_percent_per_prefix` and
    /// `held_percent_per_ipv6_48`: lifted by default (100), the tests'
    /// clients sharing 127.0.0.1.
    pub chunk_held_percent: u8,
    /// `ServerConfig::test_chunk_rate`.
    pub chunk_rate: Option<u64>,
    /// `ServerConfig::idle_timeout`; `None`: the spec's.
    pub idle_timeout: Option<Duration>,
    /// Keys the node's moderation bulletins are checked against; `None`:
    /// the pinned ones. The test feeds bulletins through
    /// `TestNode::moderation`.
    pub bulletin_keys: Option<Vec<ed25519_dalek::VerifyingKey>>,
    /// Keys the node's relay lists are checked against; default: none. The
    /// test feeds lists through `TestNode::relay_lists`.
    pub relay_list_keys: Vec<ed25519_dalek::VerifyingKey>,
    /// `ServerConfig::test_gate_addr`.
    pub gate_addr: Option<SocketAddr>,
}

impl NodeSpec {
    /// Node `n` with the table `dht`, spec diversity limits, shared
    /// address, `TEST_BITS`, no hook.
    pub fn new(n: usize, dht: Option<DhtConfig>) -> NodeSpec {
        NodeSpec {
            n,
            dht,
            limits: DiversityLimits::SPEC,
            shared_ip: true,
            pow_bits: TEST_BITS,
            swallow_deposits: false,
            response_delay: None,
            send_rate: None,
            purge_interval: None,
            wake: WakeConfig::default(),
            wake_allow_private: false,
            version: PROTOCOL_VERSION,
            slot_proof: ProofParams::SLOT,
            attachments_max_bytes: ChunkLimits::default().max_bytes,
            chunk_bytes_per_ip_per_day: 1 << 40,
            chunk_held_percent: 100,
            chunk_rate: None,
            idle_timeout: None,
            bulletin_keys: None,
            relay_list_keys: Vec::new(),
            gate_addr: None,
        }
    }
}

/// A node running in the test's runtime.
pub struct TestNode {
    /// Address the tests reach it at.
    pub addr: SocketAddr,
    /// Listening IPv6 address, if the node also has a `[::1]` socket.
    pub v6: Option<SocketAddr>,
    pub id: NodeId,
    pub stats: Arc<ServerStats>,
    /// The node's moderation bulletin, to feed with `Moderation::accept`.
    pub moderation: Arc<crate::moderation::Moderation>,
    /// The node's relay lists, to feed with `RelayLists::accept`.
    pub relay_lists: Arc<crate::relay_lists::RelayLists>,
    spec: NodeSpec,
    stop: oneshot::Sender<()>,
    task: JoinHandle<crate::Result<()>>,
    dir: tempfile::TempDir,
    /// Duplicates of the node's sockets: the port stays bound while the
    /// node is halted.
    held: Vec<UdpSocket>,
}

/// A stopped node, its database kept, to start again on the same address.
pub struct StoppedNode {
    pub addr: SocketAddr,
    /// Settings of the next start (the previous ones by default).
    pub spec: NodeSpec,
    dir: tempfile::TempDir,
    held: Vec<UdpSocket>,
}

impl TestNode {
    /// Earliest time a pending wake-up becomes due, read from the node's
    /// database (`None`: no subscription is pending).
    pub fn wake_next_due(&self) -> Option<u64> {
        let store = NodeStore::open_read_only(self.dir.path().join("node.db"))
            .expect("node database opens read-only");
        crate::wake::next_due(&store).expect("next_due reads")
    }

    /// Path and contents of every file of the node's data directory (the
    /// database and its journals).
    pub fn data_files(&self) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        std::fs::read_dir(self.dir.path())
            .expect("data directory lists")
            .filter_map(|e| {
                let path = e.ok()?.path();
                let bytes = std::fs::read(&path).ok()?;
                Some((path, bytes))
            })
            .collect()
    }

    /// Number of attachment chunks the node holds, read from its database
    /// (expired ones not yet purged included).
    pub fn stored_chunks(&self) -> u64 {
        let store = NodeStore::open_read_only(self.dir.path().join("node.db"))
            .expect("node database opens read-only");
        store
            .conn()
            .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get::<_, i64>(0))
            .map(|n| u64::try_from(n).unwrap_or(0))
            .expect("chunk rows counted")
    }

    /// Number of chunk files in the node's chunk directory (temporary
    /// files of deposits in progress not included).
    pub fn chunk_files(&self) -> usize {
        let root = self.dir.path().join("chunks");
        std::fs::read_dir(&root)
            .map(|shards| {
                shards
                    .filter_map(|e| e.ok())
                    .filter(|e| e.path().is_dir())
                    .filter_map(|e| std::fs::read_dir(e.path()).ok())
                    .map(|files| files.filter_map(|f| f.ok()).count())
                    .sum()
            })
            .unwrap_or(0)
    }

    /// Temporary files of chunk deposits in progress.
    pub fn temp_chunk_files(&self) -> usize {
        temp_chunk_files(self.dir.path())
    }

    /// `PutChunk` requests the node accepted since it started.
    pub fn chunk_puts(&self) -> u64 {
        self.stats.chunk_puts()
    }

    /// Number of packets the node holds, read from its database.
    pub fn stored_packets(&self) -> u64 {
        NodeStore::open_read_only(self.dir.path().join("node.db"))
            .expect("node database opens read-only")
            .stats()
            .expect("node statistics read")
            .packets
    }

    /// What the node holds, read from its database: the packets (by id
    /// and hash) and the acks (by packet id and mailbox).
    pub fn holdings(&self) -> Holdings {
        let store = NodeStore::open_read_only(self.dir.path().join("node.db"))
            .expect("node database opens read-only");
        let set = |sql: &str| -> BTreeSet<(Vec<u8>, Vec<u8>)> {
            let mut st = store.conn().prepare(sql).expect("holdings query prepares");
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .expect("holdings query runs")
                .collect::<rusqlite::Result<_>>()
                .expect("holdings rows read")
        };
        Holdings {
            packets: set("SELECT id, hash FROM packets"),
            acks: set("SELECT packet_id, mailbox FROM acks"),
        }
    }

    pub fn entry(&self) -> BootstrapEntry {
        BootstrapEntry {
            id: self.id,
            addr: self.addr,
        }
    }

    /// Stops the node and drops its database.
    pub async fn stop(self) {
        self.halt().await;
    }

    /// Stops the node, keeping its database for `StoppedNode::restart`.
    pub async fn halt(self) -> StoppedNode {
        let _ = self.stop.send(());
        timeout(LONG, self.task)
            .await
            .expect("node stops in time")
            .expect("node task")
            .expect("node ran");
        StoppedNode {
            addr: self.addr,
            spec: self.spec,
            dir: self.dir,
            held: self.held,
        }
    }
}

impl StoppedNode {
    /// Temporary chunk files left in the node's data directory.
    pub fn temp_chunk_files(&self) -> usize {
        temp_chunk_files(self.dir.path())
    }

    /// Starts the node again on its address, with its database.
    ///
    /// The sockets were kept bound since the halt: a port released and bound
    /// again could be taken in between by a socket of another test (a client's
    /// ephemeral port), which holds it as long as that test lasts.
    pub async fn restart(self) -> TestNode {
        launch(self.spec, self.held, self.addr, self.dir)
    }
}

/// Temporary chunk files (`*.tmp` under `chunks/`) of a data directory.
fn temp_chunk_files(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir.join("chunks"))
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
                .count()
        })
        .unwrap_or(0)
}

/// Starts node `spec` on `sockets`, reached by the tests at `addr`, with a
/// fresh database.
pub fn start_node(spec: NodeSpec, sockets: Vec<UdpSocket>, addr: SocketAddr) -> TestNode {
    let dir = tempfile::tempdir().expect("temporary directory");
    launch(spec, sockets, addr, dir)
}

fn launch(
    spec: NodeSpec,
    sockets: Vec<UdpSocket>,
    addr: SocketAddr,
    dir: tempfile::TempDir,
) -> TestNode {
    let k = key(spec.n);
    let id = id_of(&k);
    let held = sockets
        .iter()
        .map(|s| s.try_clone().expect("socket duplicates"))
        .collect();
    let mut cfg = ServerConfig::new(sockets, k);
    cfg.dht = spec.dht.clone();
    cfg.dht_tick = Some(TICK);
    cfg.dht_diversity = spec.limits;
    cfg.limits.max_connections_per_ipv4_24 = 1_000;
    // Every client of the tests creates and proves its slots from 127.0.0.1.
    cfg.slot_limits.creations_per_day = 1_000_000;
    cfg.slot_limits.proof_checks_per_hour = 1_000_000;
    cfg.slot_proof = spec.slot_proof;
    cfg.chunk_limits.max_bytes = spec.attachments_max_bytes;
    cfg.chunk_limits.bytes_per_ip_per_day = spec.chunk_bytes_per_ip_per_day;
    cfg.chunk_limits.held_percent_per_ip = spec.chunk_held_percent;
    cfg.chunk_limits.held_percent_per_prefix = spec.chunk_held_percent;
    cfg.chunk_limits.held_percent_per_ipv6_48 = spec.chunk_held_percent;
    if spec.shared_ip {
        cfg.limits.max_connections_per_ip = 1_000;
        cfg.limits.requests_per_sec = 10_000;
        cfg.limits.bytes_per_sec = 1 << 30;
        cfg.chunk_limits.streams_per_group = 1_000;
        cfg.chunk_limits.bytes_per_sec_per_group = 1 << 30;
    }
    cfg.test_swallow_deposits = spec.swallow_deposits;
    cfg.test_response_delay = spec.response_delay;
    cfg.test_send_rate = spec.send_rate;
    cfg.test_purge_interval = spec.purge_interval;
    cfg.test_chunk_rate = spec.chunk_rate;
    if let Some(idle) = spec.idle_timeout {
        cfg.idle_timeout = idle;
    }
    cfg.wake = spec.wake.clone();
    cfg.wake_allow_private = spec.wake_allow_private;
    cfg.version = spec.version;
    if let Some(keys) = &spec.bulletin_keys {
        cfg.moderation = Arc::new(crate::moderation::Moderation::new(keys.clone()));
    }
    cfg.relay_lists = Arc::new(crate::relay_lists::RelayLists::new(
        spec.relay_list_keys.clone(),
    ));
    cfg.test_gate_addr = spec.gate_addr;
    let moderation = Arc::clone(&cfg.moderation);
    let relay_lists = Arc::clone(&cfg.relay_lists);
    let stats = Arc::clone(&cfg.stats);
    let store = NodeStore::open(dir.path().join("node.db")).expect("node database");
    let (tx, rx) = oneshot::channel::<()>();
    let policy = Policy {
        pow_bits: spec.pow_bits,
        ..Policy::default()
    };
    let task = tokio::spawn(server::run(cfg, store, policy, async move {
        let _ = rx.await;
    }));
    TestNode {
        addr,
        v6: None,
        id,
        stats,
        moderation,
        relay_lists,
        spec,
        stop: tx,
        task,
        dir,
        held,
    }
}

/// Table settings of a node at `v4`, private addresses allowed.
pub fn local_dht(v4: SocketAddrV4, bootstrap: Vec<BootstrapEntry>, budget: u64) -> DhtConfig {
    DhtConfig {
        public_v4: Some(v4),
        public_v6: None,
        bootstrap,
        allow_private_addrs: true,
        replication_bytes_per_hour: budget,
    }
}

/// A free port on 127.0.0.1.
pub fn local_socket() -> (UdpSocket, SocketAddrV4) {
    let socket = UdpSocket::bind("127.0.0.1:0").expect("local socket");
    let SocketAddr::V4(v4) = socket.local_addr().expect("local address") else {
        unreachable!("bound on IPv4")
    };
    (socket, v4)
}

/// Starts node `n` on local IPv4, table active bootstrapped on
/// `bootstrap`, with `budget` replication bytes per hour.
pub fn start_dht(
    n: usize,
    bootstrap: Vec<BootstrapEntry>,
    limits: DiversityLimits,
    budget: u64,
) -> TestNode {
    let (socket, v4) = local_socket();
    let mut spec = NodeSpec::new(n, Some(local_dht(v4, bootstrap, budget)));
    spec.limits = limits;
    start_node(spec, vec![socket], SocketAddr::V4(v4))
}

/// Anonymous session with `node`.
pub async fn anon(node: &TestNode) -> Session {
    timeout(LONG, Client::connect(node.addr, node.id))
        .await
        .expect("connects in time")
        .expect("connects")
}

/// Identifiers returned by `FindNode` on `node`'s table.
pub async fn known_by(node: &TestNode) -> HashSet<NodeId> {
    let s = anon(node).await;
    let Response::Nodes { records } = s
        .request(&Request::FindNode {
            target: node.id.0,
            from: None,
        })
        .await
        .expect("FindNode answered")
    else {
        panic!("Nodes expected");
    };
    records
        .iter()
        .map(|r| {
            r.verify(now(), &RecordPolicy::network(true))
                .expect("valid record")
        })
        .collect()
}

/// Waits for each node of `nodes` to know all the others.
pub async fn wait_full_tables(nodes: &[&TestNode]) {
    let deadline = tokio::time::Instant::now() + LONG;
    for n in nodes {
        let want: HashSet<NodeId> = nodes
            .iter()
            .map(|m| m.id)
            .filter(|id| *id != n.id)
            .collect();
        while !known_by(n).await.is_superset(&want) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the tables did not fill up"
            );
            tokio::time::sleep(TICK).await;
        }
    }
}

/// Waits until every node of `nodes` holds at least `packets` packets: the
/// copies a deposit leaves on other responsibles arrive by replication, not
/// with the deposit, and a client reading from one of them before then gets
/// only part of what was deposited.
pub async fn wait_packets(nodes: &[TestNode], packets: u64) {
    let deadline = tokio::time::Instant::now() + LONG;
    while !nodes.iter().all(|n| n.stored_packets() >= packets) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the packets were not replicated to every node"
        );
        tokio::time::sleep(TICK).await;
    }
}

/// Packets and acks a node holds (`TestNode::holdings`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holdings {
    pub packets: BTreeSet<(Vec<u8>, Vec<u8>)>,
    pub acks: BTreeSet<(Vec<u8>, Vec<u8>)>,
}

/// Waits until every node of `nodes` holds the same packets and acks: the
/// deposits and acks a client left on one node have reached the others by
/// replication, and so have the deletions those acks cause. Unlike
/// `wait_packets` with a count taken beforehand, it does not assume the
/// count only grows: an ack deposited in the same sync as a new packet
/// deletes one everywhere while the new one spreads, so a snapshot of the
/// largest count can be a transient that no node ever settles at.
pub async fn wait_converged(nodes: &[TestNode]) {
    let deadline = tokio::time::Instant::now() + LONG;
    loop {
        let held: Vec<Holdings> = nodes.iter().map(TestNode::holdings).collect();
        if held.windows(2).all(|w| w[0] == w[1]) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the nodes never came to hold the same packets and acks: {:?}",
            held.iter()
                .map(|h| (h.packets.len(), h.acks.len()))
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(TICK).await;
    }
}

/// Network of the nodes `keys`, bootstrapped from the first, started one
/// after the other (each known to the first before the next), with
/// `budget(n)` replication bytes per hour.
pub async fn network(keys: std::ops::Range<usize>, budget: impl Fn(usize) -> u64) -> Vec<TestNode> {
    network_with(keys, |spec| {
        if let Some(d) = &mut spec.dht {
            d.replication_bytes_per_hour = budget(spec.n);
        }
    })
    .await
}

/// Like `network`, at the default replication budget, each node's settings
/// adjusted by `configure` before it starts.
pub async fn network_with(
    keys: std::ops::Range<usize>,
    configure: impl Fn(&mut NodeSpec),
) -> Vec<TestNode> {
    let mut nodes: Vec<TestNode> = Vec::new();
    for n in keys {
        let boot = nodes.first().map(|f| vec![f.entry()]).unwrap_or_default();
        let (socket, v4) = local_socket();
        let mut spec = NodeSpec::new(
            n,
            Some(local_dht(v4, boot, DEFAULT_REPLICATION_BYTES_PER_HOUR)),
        );
        spec.limits = LOCAL;
        configure(&mut spec);
        let node = start_node(spec, vec![socket], SocketAddr::V4(v4));
        if let Some(first) = nodes.first() {
            let deadline = tokio::time::Instant::now() + LONG;
            while !known_by(first).await.contains(&node.id) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "node {n} not reached"
                );
                tokio::time::sleep(TICK).await;
            }
        }
        nodes.push(node);
    }
    wait_full_tables(&nodes.iter().collect::<Vec<_>>()).await;
    nodes
}

/// Stops every node of `nodes`.
pub async fn stop_all(nodes: Vec<TestNode>) {
    for n in nodes {
        n.stop().await;
    }
}

/// Minimal push relay for tests: QUIC server that answers `Hello`,
/// records the items of every `Wake` and answers `Ok`. Key: the last of `SEEDS`.
pub struct FakeRelay {
    addr: SocketAddr,
    id: NodeId,
    received: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    conns: Arc<std::sync::Mutex<Vec<quinn::Connection>>>,
    /// Answers `Wake` with `NodeFull` (nothing recorded), as a relay out of
    /// service or stopping does.
    refuse_wakes: Arc<std::sync::atomic::AtomicBool>,
    /// Refuses new connections (QUIC CONNECTION_REFUSED).
    refuse_connections: Arc<std::sync::atomic::AtomicBool>,
    tasks: Vec<JoinHandle<()>>,
}

impl FakeRelay {
    pub async fn start() -> FakeRelay {
        use barking_proto::frame::{self, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
        // Clients check the node puzzle on the TLS identity: only a key of
        // `SEEDS` works (the last one; `key(900)` does not exist).
        let k = key(SEEDS.len() - 1);
        let id = id_of(&k);
        // One endpoint per family on the same port (no reliance on the
        // dual-stack default of the host): a name such as `localhost` may
        // resolve to `::1` before `127.0.0.1`, and a relay serving only one of
        // them would stall the sender until its connect timeout.
        let ep = quinn::Endpoint::server(
            barking_proto::tls::quinn_server_config(&k),
            "127.0.0.1:0".parse().unwrap(),
        )
        .expect("binds a local UDP socket");
        let addr = ep.local_addr().unwrap();
        let received: Arc<std::sync::Mutex<Vec<Vec<u8>>>> = Arc::default();
        let log = received.clone();
        let conns: Arc<std::sync::Mutex<Vec<quinn::Connection>>> = Arc::default();
        let kept = conns.clone();
        let port = addr.port();
        let ep6 = quinn::Endpoint::server(
            barking_proto::tls::quinn_server_config(&k),
            std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port)),
        )
        .ok();
        let refuse_wakes: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let refuse_connections: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let mut tasks = Vec::new();
        for ep in std::iter::once(ep).chain(ep6) {
            let log = log.clone();
            let kept = kept.clone();
            let refuse_wakes = refuse_wakes.clone();
            let refuse_connections = refuse_connections.clone();
            tasks.push(tokio::spawn(async move {
                while let Some(incoming) = ep.accept().await {
                    if refuse_connections.load(std::sync::atomic::Ordering::SeqCst) {
                        incoming.refuse();
                        continue;
                    }
                    let log = log.clone();
                    let kept = kept.clone();
                    let refuse_wakes = refuse_wakes.clone();
                    tokio::spawn(async move {
                        let Ok(conn) = incoming.await else { return };
                        // As the real relay: `Wake` only from a node.
                        let from_node = barking_proto::tls::peer_node_id(&conn).is_some();
                        kept.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(conn.clone());
                        while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                            let Ok(req) =
                                frame::read::<Request>(&mut recv, MAX_REQUEST_BYTES).await
                            else {
                                return;
                            };
                            let resp = match req {
                                Request::Hello { .. } => Response::Hello {
                                    version: PROTOCOL_VERSION,
                                    min_version: barking_proto::client::MIN_PROTOCOL_VERSION,
                                    node_id: id,
                                    pow_bits: TEST_BITS,
                                    limits: barking_proto::Limits {
                                        max_mailboxes_per_fetch: 1,
                                        max_request_bytes: MAX_REQUEST_BYTES as u32,
                                        max_response_bytes: MAX_RESPONSE_BYTES as u32,
                                        wake: false,
                                        max_chunk_bytes: 0,
                                    },
                                },
                                // The real relay also closes the connection
                                // once the answer is acknowledged; not done
                                // here (a close racing the answer would make
                                // the node see a lost stream), the node
                                // closes it itself on a refusal.
                                Request::Wake { .. } if !from_node => {
                                    Response::Error(barking_proto::ErrorReason::Unsupported)
                                }
                                Request::Wake { .. }
                                    if refuse_wakes.load(std::sync::atomic::Ordering::SeqCst) =>
                                {
                                    Response::Error(barking_proto::ErrorReason::NodeFull)
                                }
                                Request::Wake { items } => {
                                    log.lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                                        .extend(items);
                                    Response::Ok
                                }
                                _ => Response::Error(barking_proto::ErrorReason::Unsupported),
                            };
                            let _ = frame::write(&mut send, &resp, MAX_RESPONSE_BYTES).await;
                            let _ = send.finish();
                        }
                    });
                }
            }));
        }
        FakeRelay {
            addr,
            id,
            received,
            conns,
            refuse_wakes,
            refuse_connections,
            tasks,
        }
    }

    /// From now on, `Wake` is answered `NodeFull` (or served again).
    pub fn set_refuse_wakes(&self, on: bool) {
        self.refuse_wakes
            .store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// From now on, new connections are refused (or accepted again); open
    /// ones are kept.
    pub fn set_refuse_connections(&self, on: bool) {
        self.refuse_connections
            .store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// The IPv4 address the relay listens on.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Closes every open connection (as an idle timeout would); the relay
    /// keeps accepting new ones.
    pub fn close_connections(&self) {
        for c in self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
        {
            c.close(1u32.into(), b"test");
        }
    }

    /// Where the relay is reached (host `127.0.0.1`).
    pub fn relay_ref(&self) -> barking_proto::push::RelayRef {
        barking_proto::push::RelayRef {
            host: "127.0.0.1".to_string(),
            port: self.addr.port(),
            id: self.id,
        }
    }

    /// Sealed tokens received so far, in order.
    pub fn received(&self) -> Vec<Vec<u8>> {
        self.received
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn stop(self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_solve_puzzle() {
        for n in 0..SEEDS.len() {
            assert!(id_of(&key(n)).puzzle_ok(), "key {n}");
        }
    }
}
