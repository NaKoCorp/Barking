//! SQLite storage of the node (spec §6).
//!
//! The total of stored bytes (packets + acks, sum of the lengths of
//! `bytes`) is kept up to date in `meta('stored_bytes')`, in the same
//! transactions as the writes: the `storage_max_bytes` quota is checked
//! without scanning the table.
//!
//! Durable slots (protocol 6) live in `slots` (the complete `seq` served for
//! each slot, or a deletion tombstone with `parts = 0`) and `slot_parts`
//! (the parts of that `seq`, and of at most one newer pending `seq`). Only
//! pending parts carry a `received_at`; a complete `seq`'s parts have it
//! `NULL`.
//!
//! Every slot held has a row in `slot_meta` (`SlotState`), written with its
//! first accepted part, or alone for a creation refused as too large (a
//! reservation, so that the slot can grow): when this node first held it,
//! the newest epoch whose slot proof it checked, and the bucket it may hold
//! and since when. The row goes with the slot: with its last data once it
//! is `SLOT_RETENTION_SECS` old, with its tombstone, with an eviction, or
//! with the owner's deletion of a slot that has no row in `slots`.
//!
//! **Young and established slots** (security review E1). A slot is young
//! for `SLOT_YOUNG_SECS` after this node first held it, then established.
//! Young slots may take `SlotLimits::young_percent` of `max_slots` and of
//! `max_slot_bytes_total`. A write that would go beyond a cap or that share
//! evicts young slots drawn uniformly at random first (`slot_room`), never
//! an established slot nor a tombstone, and never the slot written; when
//! no young slot is left to evict, it is refused (`NodeFull`). A flooder
//! thus draws lots with honest newcomers and evicts its own slots, and only
//! the slots that outlive the draws for a week become established.
//!
//! An established slot stays so only while it pays its upkeep: one whose
//! proven epoch (`SlotState::proven_epoch`) is more than one epoch behind
//! the clock has *lapsed* and may be evicted too, after the draw, when the
//! caps (not only the young share) are reached. An honest owner rewrites
//! at least monthly and proves each new epoch (~24 days), so it never
//! lapses; a flooder that proved once and went quiet loses its places
//! within about two epochs instead of holding them for the whole retention.
//!
//! The byte total and the slot count are kept in `meta('slot_bytes')` and
//! `meta('slot_count')`, apart from `stored_bytes`, in the same savepoints as
//! the writes, evictions included. `slot_count` counts the slots held other
//! than tombstones (a tombstone takes no room: a deletion cannot turn a young
//! slot into one that is never evicted). On open, `slot_bytes` is rebuilt if
//! missing and `slot_count` recounted.
//!
//! Attachment chunks (protocol 7) have a row each in `chunks` (deletion key,
//! length, when stored, expiry, the hashed address groups it was deposited
//! from) and their bytes in a file of their own (`chunk_store`). Their
//! total length is kept in `meta('chunk_bytes')`, and per address group in
//! `chunk_groups`, in the same transactions as the rows, against
//! `attachments_max_bytes` and its per-group shares.
//!
//! The node migrates one schema back only: a schema 5 database gains the
//! chunk tables and loses its `peers` rows (the node records changed form);
//! an older one is refused (`SchemaVersion`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use barking_packet::{ACK_GRACE_SECS, MailboxId};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use barking_proto::slot::{SLOT_BUCKETS, bucket_index, proof_epoch};

use crate::limits::SlotLimits;
use crate::{Error, Result};

/// Index of the largest of `SLOT_BUCKETS`, the bucket of a legacy slot.
const LAST_BUCKET: usize = SLOT_BUCKETS.len() - 1;

pub const SCHEMA_VERSION: i64 = 6;
/// Previous schema, migrated at startup by `NodeStore::open`.
const PREVIOUS_SCHEMA_VERSION: i64 = 5;
/// Maximum number of rows kept in `peers` (spec §7).
pub const MAX_PEER_ROWS: usize = 1024;
/// Wait for a lock held by another process (`status` during `run`).
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a slot is kept after its last complete write or its deletion.
pub const SLOT_RETENTION_SECS: u64 = 90 * 86_400;
/// How long a part of a `seq` that is not complete is kept.
pub const SLOT_PENDING_SECS: u64 = 3_600;
/// Largest slot `seq` a node stores (an SQLite integer); larger is `Malformed`.
pub const MAX_SLOT_SEQ: u64 = i64::MAX as u64;
/// Most a slot `seq` (a Unix time) may lead the node's clock: the core's
/// 30-day lead (`MAX_SEQ_LEAD_SECS`) plus two days. Beyond, a writer could
/// prove one epoch far ahead and refresh under it for good.
pub const SLOT_SEQ_MAX_LEAD_SECS: u64 = 32 * 86_400;
/// How long a slot stays young after this node first held it.
pub const SLOT_YOUNG_SECS: u64 = 7 * 86_400;
/// A slot may grow by one bucket (`SLOT_BUCKETS`) per this long.
pub const SLOT_GROWTH_SECS: u64 = 86_400;
/// Oldest slot write a node takes, as the age of its `seq` (a Unix time,
/// possibly rounded down by the client): `SLOT_RETENTION_SECS` plus two
/// days. An older one is `StaleSeq`, so that signed parts kept by anyone
/// cannot bring a backup back once the tombstones of its deletion expired.
pub const SLOT_SEQ_MAX_AGE_SECS: u64 = SLOT_RETENTION_SECS + 2 * 86_400;
/// Rows deleted per table and per purge batch: one batch holds the writer
/// briefly, deposits run between two batches.
pub const PURGE_BATCH: usize = 2_000;
/// Page cache of the write connection (negative: KiB), 64 MiB.
const WRITER_CACHE_KIB: i64 = -65_536;
/// Read connections of a running node, beside the writer.
pub const READERS: usize = 4;
/// Page cache of each read connection (negative: KiB), 16 MiB.
const READER_CACHE_KIB: i64 = -16_384;
/// Memory-mapped reads: the system page cache, not process memory.
const MMAP_BYTES: i64 = 256 << 20;
/// Size the WAL file is brought back to after a checkpoint.
const JOURNAL_SIZE_LIMIT: i64 = 64 << 20;

/// Node counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub packets: u64,
    pub acks: u64,
    pub bytes: u64,
}

pub struct NodeStore {
    conn: Connection,
}

/// A served slot part: `(seq, parts, data, stored_at)`.
pub type SlotPartRow = (u64, u16, Vec<u8>, u64);

/// What `NodeStore::slot_read` finds for a part of a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotReadRow {
    /// The part of the complete seq, with the owner's signature of it.
    Part(SlotPartRow, [u8; 64]),
    /// The slot's tombstone: the deletion's seq and the owner's signature
    /// of it.
    Deleted(u64, [u8; 64]),
}

/// What a node keeps of a slot beside its data (`slot_meta`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotState {
    /// When this node first held the slot.
    pub created_at: u64,
    /// The newest epoch whose slot proof this node checked for the slot
    /// (`slot::proof_epoch`).
    pub proven_epoch: u64,
    /// Index in `SLOT_BUCKETS` of the largest bucket a complete seq of the
    /// slot took, at `grown_at` (a seq grows the slot when it completes).
    pub bucket: u8,
    pub grown_at: u64,
    /// The slot is a deletion tombstone.
    pub tombstone: bool,
}

impl SlotState {
    /// Within `SLOT_YOUNG_SECS` of `created_at`.
    pub fn young(&self, now: u64) -> bool {
        now < self.created_at.saturating_add(SLOT_YOUNG_SECS)
    }

    /// Index of the largest bucket the slot may hold at `now`: its bucket,
    /// one more per `SLOT_GROWTH_SECS` since it grew to it.
    pub fn allowed_bucket(&self, now: u64) -> usize {
        let days = now.saturating_sub(self.grown_at) / SLOT_GROWTH_SECS;
        usize::from(self.bucket)
            .saturating_add(usize::try_from(days).unwrap_or(usize::MAX))
            .min(SLOT_BUCKETS.len() - 1)
    }
}

/// What a slot write changes beside its data (`put_slot_part`,
/// `reserve_slot`), in the same savepoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotUpkeep {
    /// Young slots evicted first (`slot_room`).
    pub evict: Vec<[u8; 32]>,
    /// The epoch whose slot proof this write carried, checked.
    pub proven_epoch: Option<u64>,
}

/// Effect of `NodeStore::put_slot_part`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutOutcome {
    /// The part is put aside until every part of its `seq` is there.
    Pending,
    /// This part completed its `seq`, which replaced the stored slot.
    Complete,
    /// The `seq` is not newer than the stored one (or than the pending one):
    /// nothing was written.
    Stale,
}

/// A peer of the routing table, as kept in `peers`. `first_seen` and
/// `last_seen` are rounded to the hour by the caller; `record` is the
/// encoded signed record (the only address written to disk is the one the
/// peer publishes itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRow {
    pub node_id: [u8; 32],
    pub record: Vec<u8>,
    pub first_seen: u64,
    pub last_seen: u64,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS packets(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id BLOB NOT NULL, mailbox BLOB NOT NULL, kind INTEGER NOT NULL,
    tier INTEGER NOT NULL, expires_at INTEGER NOT NULL,
    received_at INTEGER NOT NULL, hash BLOB NOT NULL, bytes BLOB NOT NULL,
    pow INTEGER NOT NULL DEFAULT 0,
    UNIQUE(id, hash));
CREATE INDEX IF NOT EXISTS packets_mailbox ON packets(mailbox);
CREATE INDEX IF NOT EXISTS packets_expires ON packets(expires_at);
CREATE TABLE IF NOT EXISTS acks(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    packet_id BLOB NOT NULL, mailbox BLOB NOT NULL,
    expires_at INTEGER NOT NULL, bytes BLOB NOT NULL,
    UNIQUE(packet_id, mailbox));
CREATE INDEX IF NOT EXISTS acks_packet ON acks(packet_id);
CREATE INDEX IF NOT EXISTS acks_mailbox ON acks(mailbox);
CREATE INDEX IF NOT EXISTS acks_expires ON acks(expires_at);
CREATE TABLE IF NOT EXISTS peers(
    node_id BLOB PRIMARY KEY, record BLOB NOT NULL,
    first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS subscriptions(
    mailbox BLOB NOT NULL, relay BLOB NOT NULL, sealed BLOB NOT NULL,
    cancel_hash BLOB NOT NULL, expires_day INTEGER NOT NULL,
    last_wake INTEGER NOT NULL DEFAULT 0, pending INTEGER NOT NULL DEFAULT 0,
    kind INTEGER NOT NULL DEFAULT 0, owned INTEGER NOT NULL DEFAULT 0,
    UNIQUE(mailbox, cancel_hash));
CREATE INDEX IF NOT EXISTS subscriptions_mailbox ON subscriptions(mailbox);
CREATE INDEX IF NOT EXISTS subscriptions_pending ON subscriptions(pending, last_wake);
CREATE TABLE IF NOT EXISTS slots(
    slot BLOB PRIMARY KEY, owner BLOB NOT NULL, seq INTEGER NOT NULL,
    parts INTEGER NOT NULL, stored_at INTEGER NOT NULL, sig BLOB);
CREATE INDEX IF NOT EXISTS slots_stored ON slots(stored_at);
CREATE TABLE IF NOT EXISTS slot_parts(
    slot BLOB, seq INTEGER, part INTEGER, data BLOB, received_at INTEGER, sig BLOB,
    PRIMARY KEY(slot, seq, part));
CREATE INDEX IF NOT EXISTS slot_parts_received ON slot_parts(received_at);
CREATE TABLE IF NOT EXISTS slot_meta(
    slot BLOB PRIMARY KEY, created_at INTEGER NOT NULL, proven_epoch INTEGER NOT NULL,
    bucket INTEGER NOT NULL, grown_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS slot_meta_created ON slot_meta(created_at);
CREATE TABLE IF NOT EXISTS chunks(
    id BLOB PRIMARY KEY, delete_key BLOB NOT NULL, len INTEGER NOT NULL,
    stored_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
    groups BLOB NOT NULL DEFAULT x'');
CREATE INDEX IF NOT EXISTS chunks_expires ON chunks(expires_at);
CREATE INDEX IF NOT EXISTS chunks_delete_key ON chunks(delete_key);
CREATE TABLE IF NOT EXISTS chunk_groups(
    grp BLOB PRIMARY KEY, bytes INTEGER NOT NULL) WITHOUT ROWID;
";

impl NodeStore {
    pub fn open(path: impl AsRef<Path>) -> Result<NodeStore> {
        Self::init(Connection::open(path)?)
    }

    /// Read-only opening (`status`): no write, neither schema nor persistent
    /// pragma. The database must exist and have the right schema: a
    /// version 5 database, which must be migrated first, yields
    /// `SchemaVersion(5)`.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<NodeStore> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        if check_version(&conn)? {
            return Err(Error::SchemaVersion(PREVIOUS_SCHEMA_VERSION));
        }
        let has_meta: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta')",
            [],
            |r| r.get(0),
        )?;
        if !has_meta {
            return Err(Error::SchemaVersion(0));
        }
        Ok(NodeStore { conn })
    }

    /// Read connection of a running node (`READERS` of them, beside the
    /// writer): the database must exist; neither schema nor migration, and
    /// `query_only` refuses any write.
    pub fn open_reader(path: impl AsRef<Path>) -> Result<NodeStore> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "query_only", "ON")?;
        conn.pragma_update(None, "cache_size", READER_CACHE_KIB)?;
        conn.pragma_update(None, "mmap_size", MMAP_BYTES)?;
        conn.set_prepared_statement_cache_capacity(crate::rules::STATEMENT_CACHE);
        Ok(NodeStore { conn })
    }

    /// File of the database; `None` in memory.
    pub fn file_path(&self) -> Option<PathBuf> {
        self.conn
            .path()
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    }

    /// In-memory database (tests).
    pub fn open_in_memory() -> Result<NodeStore> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<NodeStore> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        // The version is read BEFORE any write (persistent pragmas, schema):
        // a database of another schema is refused without being modified.
        let migrate = check_version(&conn)?;
        // `journal_mode` returns a row: we read it so as not to leave it dangling.
        let _mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        // A deposit confirmed to the client survives a power cut.
        conn.pragma_update(None, "synchronous", "FULL")?;
        // Cache sized for databases of several GiB; the WAL file is
        // truncated back to this size after a checkpoint.
        conn.pragma_update(None, "cache_size", WRITER_CACHE_KIB)?;
        conn.pragma_update(None, "mmap_size", MMAP_BYTES)?;
        conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT)?;
        conn.set_prepared_statement_cache_capacity(crate::rules::STATEMENT_CACHE);
        // Creation or migration, in a single transaction. A database
        // written before slots gains their tables here, and one written
        // before `slot_meta` an established row for each slot it holds,
        // free to grow (legacy slots); `slot_count` is recounted. A schema 5
        // database gains `chunks` and loses its `peers` rows, signed in a
        // form protocol 7 no longer verifies; the table refills from the
        // network. `SCHEMA` does not touch existing tables.
        let migration = if migrate { "DELETE FROM peers;" } else { "" };
        conn.execute_batch(&format!(
            "BEGIN; {SCHEMA} {migration}
             INSERT OR IGNORE INTO meta(k,v) VALUES('schema_version', {SCHEMA_VERSION}), ('stored_bytes', 0);
             INSERT OR IGNORE INTO meta(k,v) VALUES
                 ('slot_bytes', (SELECT COALESCE(SUM(length(data)), 0) FROM slot_parts)),
                 ('slot_count', 0),
                 ('chunk_bytes', (SELECT COALESCE(SUM(len), 0) FROM chunks));
             INSERT OR IGNORE INTO slot_meta(slot,created_at,proven_epoch,bucket,grown_at)
                 SELECT slot, 0, CAST(strftime('%s','now') AS INTEGER) >> 21, {LAST_BUCKET}, 0
                 FROM (SELECT slot FROM slots UNION SELECT slot FROM slot_parts);
             UPDATE meta SET v=(SELECT COUNT(*) FROM slot_meta m WHERE NOT EXISTS
                 (SELECT 1 FROM slots s WHERE s.slot=m.slot AND s.parts=0)) WHERE k='slot_count';
             UPDATE meta SET v={SCHEMA_VERSION} WHERE k='schema_version';
             COMMIT;"
        ))?;
        Ok(NodeStore { conn })
    }

    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    pub(crate) fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn stats(&self) -> Result<Stats> {
        let count = |t: &str| -> Result<u64> {
            let n: i64 = self
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))?;
            Ok(u64::try_from(n).unwrap_or(0))
        };
        Ok(Stats {
            packets: count("packets")?,
            acks: count("acks")?,
            bytes: stored_bytes(&self.conn)?,
        })
    }

    /// Mailboxes holding at least one packet or ack, without duplicates.
    pub fn held_mailboxes(&self) -> Result<Vec<MailboxId>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT mailbox FROM packets UNION SELECT mailbox FROM acks")?;
        let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for row in rows {
            // A mailbox of unexpected length (damaged database) is ignored.
            if let Ok(id) = <[u8; 16]>::try_from(row?.as_slice()) {
                out.push(MailboxId(id));
            }
        }
        Ok(out)
    }

    /// Records the replicated volume in the hourly window started at
    /// `window_start` (read by `status`).
    pub fn set_replicated(&mut self, window_start: u64, bytes: u64) -> Result<()> {
        let mut st = self
            .conn
            .prepare_cached("INSERT OR REPLACE INTO meta(k,v) VALUES(?1,?2)")?;
        st.execute(params![
            "replicated_window",
            i64::try_from(window_start).unwrap_or(i64::MAX)
        ])?;
        st.execute(params![
            "replicated_bytes",
            i64::try_from(bytes).unwrap_or(i64::MAX)
        ])?;
        Ok(())
    }

    /// Recorded hourly window and replicated volume, `(0, 0)` if none.
    pub fn replicated(&self) -> Result<(u64, u64)> {
        let get = |k: &str| -> Result<u64> {
            let v: Option<i64> = self
                .conn
                .query_row("SELECT v FROM meta WHERE k=?1", params![k], |r| r.get(0))
                .optional()?;
            Ok(v.map_or(0, |v| u64::try_from(v).unwrap_or(0)))
        };
        Ok((get("replicated_window")?, get("replicated_bytes")?))
    }

    /// Replaces the whole content of `peers` with `rows` (at most
    /// `MAX_PEER_ROWS` rows, the first ones: the caller puts active nodes
    /// first).
    pub fn save_peers(&mut self, rows: &[PeerRow]) -> Result<()> {
        let tx = self.conn.savepoint()?;
        tx.execute("DELETE FROM peers", [])?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR REPLACE INTO peers(node_id,record,first_seen,last_seen) VALUES(?1,?2,?3,?4)",
            )?;
            for r in rows.iter().take(MAX_PEER_ROWS) {
                st.execute(params![
                    &r.node_id[..],
                    &r.record[..],
                    i64::try_from(r.first_seen).unwrap_or(i64::MAX),
                    i64::try_from(r.last_seen).unwrap_or(i64::MAX)
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Recorded peers, most recently seen first.
    pub fn load_peers(&self) -> Result<Vec<PeerRow>> {
        let mut st = self.conn.prepare_cached(
            "SELECT node_id,record,first_seen,last_seen FROM peers ORDER BY last_seen DESC, node_id",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, record, first, last) = row?;
            let Ok(node_id) = <[u8; 32]>::try_from(id.as_slice()) else {
                continue;
            };
            out.push(PeerRow {
                node_id,
                record,
                first_seen: u64::try_from(first).unwrap_or(0),
                last_seen: u64::try_from(last).unwrap_or(0),
            });
        }
        Ok(out)
    }

    /// Bytes of slot data held, pending parts included (`meta`, no scan).
    pub fn slot_bytes(&self) -> Result<u64> {
        meta_value(&self.conn, "slot_bytes")
    }

    /// Slots held other than tombstones: complete, pending or reserved
    /// (`meta`, no scan).
    pub fn slot_count(&self) -> Result<u64> {
        meta_value(&self.conn, "slot_count")
    }

    /// The `seq` stored for `slot`: its complete write or its deletion
    /// tombstone. `None` if neither is held.
    pub fn slot_seq(&self, slot: &[u8; 32]) -> Result<Option<u64>> {
        stored_slot_seq(&self.conn, slot)
    }

    /// True if `slot` is held (it has a `slot_meta` row): a write to it is
    /// an update, not a creation.
    pub fn slot_held(&self, slot: &[u8; 32]) -> Result<bool> {
        slot_held(&self.conn, slot)
    }

    /// What this node keeps of `slot` beside its data; `None` if it does
    /// not hold it.
    pub fn slot_state(&self, slot: &[u8; 32]) -> Result<Option<SlotState>> {
        let row: Option<(i64, i64, i64, i64, bool)> = self
            .conn
            .prepare_cached(
                "SELECT m.created_at, m.proven_epoch, m.bucket, m.grown_at, \
                 EXISTS(SELECT 1 FROM slots s WHERE s.slot=m.slot AND s.parts=0) \
                 FROM slot_meta m WHERE m.slot=?1",
            )?
            .query_row(params![&slot[..]], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?;
        Ok(
            row.map(|(created, epoch, bucket, grown, tombstone)| SlotState {
                created_at: u64::try_from(created).unwrap_or(0),
                proven_epoch: u64::try_from(epoch).unwrap_or(0),
                bucket: u8::try_from(bucket).unwrap_or(0),
                grown_at: u64::try_from(grown).unwrap_or(0),
                tombstone,
            }),
        )
    }

    /// Bytes held of `seq` of `slot`, part `part` left out.
    pub fn slot_seq_bytes(&self, slot: &[u8; 32], seq: u64, part: u16) -> Result<u64> {
        let n: i64 = self
            .conn
            .prepare_cached(
                "SELECT COALESCE(SUM(length(data)), 0) FROM slot_parts \
                 WHERE slot=?1 AND seq=?2 AND part!=?3",
            )?
            .query_row(params![&slot[..], sql(seq), part], |r| r.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// Young slots other than tombstones at `now` and their bytes, through
    /// the index on `created_at` (at most the young share of the caps).
    pub fn young_slots(&self, now: u64) -> Result<(u64, u64)> {
        let (n, bytes): (i64, i64) = self
            .conn
            .prepare_cached(
                "SELECT COUNT(*), COALESCE(SUM((SELECT COALESCE(SUM(length(p.data)), 0) \
                 FROM slot_parts p WHERE p.slot=m.slot)), 0) FROM slot_meta m \
                 WHERE m.created_at > ?1 \
                 AND NOT EXISTS(SELECT 1 FROM slots s WHERE s.slot=m.slot AND s.parts=0)",
            )?
            .query_row(params![young_cut(now)], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((
            u64::try_from(n).unwrap_or(0),
            u64::try_from(bytes).unwrap_or(0),
        ))
    }

    /// Room for writing `len` bytes as part `part` of `seq` of `slot`
    /// (`state`: the slot's, `None` for a creation) within `limits`: the
    /// young slots to evict first (often none), or `None` if no eviction
    /// makes room (`NodeFull`). Reads the `meta` counters, the young slots
    /// and indexed rows; writes nothing.
    ///
    /// A slot held may always write a `seq` no larger than its older
    /// seqs, whatever the totals: its refresh cannot be blocked by others'
    /// pending parts. Beyond that, the byte total once `seq` replaces the
    /// older seqs (a part sent again counts its new size only) must fit,
    /// and the slot count for a creation or a write over a tombstone. A
    /// young slot (a creation is one) must also fit the young share. Each
    /// eviction, of a young slot other than tombstones and than `slot`
    /// drawn uniformly at random, frees its bytes and its place. While a
    /// refresh is pending, its old and new seqs are both held: the disk use
    /// may reach about twice `max_slot_bytes_total`, for
    /// `SLOT_PENDING_SECS` without a new part.
    #[allow(clippy::too_many_arguments)]
    pub fn slot_room(
        &self,
        slot: &[u8; 32],
        seq: u64,
        part: u16,
        len: usize,
        state: Option<&SlotState>,
        limits: &SlotLimits,
        now: u64,
    ) -> Result<Option<Vec<[u8; 32]>>> {
        let (replaced, older, this_seq): (i64, i64, i64) = self
            .conn
            .prepare_cached(
                "SELECT COALESCE((SELECT length(data) FROM slot_parts \
                 WHERE slot=?1 AND seq=?2 AND part=?3), 0), \
                 (SELECT COALESCE(SUM(length(data)), 0) FROM slot_parts \
                 WHERE slot=?1 AND seq<?2), \
                 (SELECT COALESCE(SUM(length(data)), 0) FROM slot_parts \
                 WHERE slot=?1 AND seq=?2)",
            )?
            .query_row(params![&slot[..], sql(seq), part], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        // A seq no larger than the one it replaces always fits, whatever
        // other slots hold (their pending parts included).
        let new = i64::try_from(len).unwrap_or(i64::MAX);
        if older > 0 && this_seq.saturating_sub(replaced).saturating_add(new) <= older {
            return Ok(Some(Vec::new()));
        }
        let freed = u64::try_from(replaced.saturating_add(older)).unwrap_or(0);
        let len = len as u64;
        let adds = u64::from(state.is_none_or(|st| st.tombstone));
        // A write over a tombstone is a creation: young.
        let young = state.is_none_or(|st| st.tombstone || st.young(now));
        let mut count = self.slot_count()?.saturating_add(adds);
        let mut bytes = self.slot_bytes()?.saturating_sub(freed).saturating_add(len);
        let (mut young_count, mut young_bytes) = if young {
            let (n, b) = self.young_slots(now)?;
            (
                n.saturating_add(adds),
                b.saturating_sub(freed).saturating_add(len),
            )
        } else {
            (0, 0)
        };
        let over = |count: u64, bytes: u64, young_count: u64, young_bytes: u64| {
            count > limits.max_slots
                || bytes > limits.max_slot_bytes_total
                || young_count > limits.young_max_slots()
                || young_bytes > limits.young_max_bytes()
        };
        let mut evict = Vec::new();
        if !over(count, bytes, young_count, young_bytes) {
            return Ok(Some(evict));
        }
        // Young slots first, in random order, then lapsed established ones
        // (their proof more than one epoch old), in random order too.
        let mut st = self.conn.prepare_cached(
            "SELECT m.slot, (SELECT COALESCE(SUM(length(p.data)), 0) FROM slot_parts p \
             WHERE p.slot=m.slot), m.created_at > ?1 FROM slot_meta m \
             WHERE (m.created_at > ?1 OR m.proven_epoch + 1 < ?3) AND m.slot != ?2 \
             AND NOT EXISTS(SELECT 1 FROM slots s WHERE s.slot=m.slot AND s.parts=0) \
             ORDER BY m.created_at > ?1 DESC, random()",
        )?;
        let epoch = i64::try_from(proof_epoch(now)).unwrap_or(i64::MAX);
        let mut rows = st.query(params![young_cut(now), &slot[..], epoch])?;
        while over(count, bytes, young_count, young_bytes) {
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            let victim: Vec<u8> = row.get(0)?;
            let held = u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0);
            let is_young: bool = row.get(2)?;
            let Ok(victim) = <[u8; 32]>::try_from(victim.as_slice()) else {
                continue;
            };
            // A lapsed slot frees room under the caps, not in the young
            // share: useless when only that share is full.
            let caps_full = count > limits.max_slots || bytes > limits.max_slot_bytes_total;
            if !is_young && !caps_full {
                continue;
            }
            count = count.saturating_sub(1);
            bytes = bytes.saturating_sub(held);
            if is_young {
                young_count = young_count.saturating_sub(1);
                young_bytes = young_bytes.saturating_sub(held);
            }
            evict.push(victim);
        }
        Ok(Some(evict))
    }

    /// Holds `slot` without data (a creation refused as too large, so that
    /// it may grow), or records what `upkeep` says of a slot held, its
    /// evictions first, in one savepoint.
    pub fn reserve_slot(&mut self, slot: &[u8; 32], upkeep: &SlotUpkeep, now: u64) -> Result<()> {
        let tx = self.conn.savepoint()?;
        evict_slots(&tx, &upkeep.evict)?;
        if keep_state(&tx, slot, upkeep, now)? {
            add_meta(&tx, "slot_count", 1)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Writes part `part` of `parts` of `seq` of the slot `slot` of `owner`,
    /// whose signature the caller checked. A `seq` not newer than the stored
    /// one is `Stale`. A slot keeps one pending `seq`: an older one is
    /// `Stale`, a newer one replaces it. Every part of the pending `seq`
    /// carries the reception time of its newest part, so that the purge
    /// drops the `seq` as a whole. When its last part arrives, it replaces
    /// the stored slot in the same savepoint, and its parts lose their
    /// reception time (the pending purge never looks at them again).
    /// Unless `Stale`, `upkeep` applies in the same savepoint, its
    /// evictions first, and a slot not held gains its `slot_meta` row. A
    /// complete seq in a larger bucket than the slot's grows it, from
    /// `now` (`SlotState::bucket`). A seq completed over a tombstone starts
    /// the slot anew: created at `now`, young, at the smallest bucket.
    #[allow(clippy::too_many_arguments)]
    pub fn put_slot_part(
        &mut self,
        slot: &[u8; 32],
        owner: &[u8; 32],
        seq: u64,
        part: u16,
        parts: u16,
        data: &[u8],
        sig: &[u8; 64],
        now: u64,
        upkeep: &SlotUpkeep,
    ) -> Result<PutOutcome> {
        let tx = self.conn.savepoint()?;
        let stored = stored_slot_seq(&tx, slot)?;
        if stored.is_some_and(|q| seq <= q) {
            return Ok(PutOutcome::Stale);
        }
        // Parts newer than the stored seq belong to the pending seq.
        let floor = stored.map_or(-1, sql);
        let pending: Option<i64> = tx
            .prepare_cached("SELECT MAX(seq) FROM slot_parts WHERE slot=?1 AND seq>?2")?
            .query_row(params![&slot[..], floor], |r| r.get(0))?;
        if pending.is_some_and(|p| sql(seq) < p) {
            return Ok(PutOutcome::Stale);
        }
        evict_slots(&tx, &upkeep.evict)?;
        let new_slot = keep_state(&tx, slot, upkeep, now)?;
        let over_tombstone: bool = tx
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM slots WHERE slot=?1 AND parts=0)")?
            .query_row(params![&slot[..]], |r| r.get(0))?;
        // A newer seq replaces the pending one.
        let mut delta = -remove_parts(&tx, slot, floor, sql(seq) - 1)?;
        let replaced: Option<i64> = tx
            .prepare_cached(
                "SELECT length(data) FROM slot_parts WHERE slot=?1 AND seq=?2 AND part=?3",
            )?
            .query_row(params![&slot[..], sql(seq), part], |r| r.get(0))
            .optional()?;
        tx.prepare_cached(
            "INSERT OR REPLACE INTO slot_parts(slot,seq,part,data,received_at,sig) \
             VALUES(?1,?2,?3,?4,?5,?6)",
        )?
        .execute(params![&slot[..], sql(seq), part, data, sql(now), &sig[..]])?;
        delta += i64::try_from(data.len()).unwrap_or(i64::MAX) - replaced.unwrap_or(0);
        let have: i64 = tx
            .prepare_cached("SELECT COUNT(*) FROM slot_parts WHERE slot=?1 AND seq=?2 AND part<?3")?
            .query_row(params![&slot[..], sql(seq), parts], |r| r.get(0))?;
        let complete = have == i64::from(parts);
        let outcome = if complete {
            // Complete: the older seq and stray parts beyond `parts` go.
            delta -= remove_parts(&tx, slot, -1, sql(seq) - 1)?;
            delta -= tx
                .prepare_cached(
                    "DELETE FROM slot_parts WHERE slot=?1 AND seq=?2 AND part>=?3 \
                     RETURNING length(data)",
                )?
                .query_map(params![&slot[..], sql(seq), parts], |r| r.get::<_, i64>(0))?
                .sum::<rusqlite::Result<i64>>()?;
            tx.prepare_cached(
                "INSERT OR REPLACE INTO slots(slot,owner,seq,parts,stored_at) \
                 VALUES(?1,?2,?3,?4,?5)",
            )?
            .execute(params![&slot[..], &owner[..], sql(seq), parts, sql(now)])?;
            if over_tombstone {
                // Written over its tombstone, the slot starts anew: young,
                // at the smallest bucket.
                tx.prepare_cached(
                    "UPDATE slot_meta SET created_at=?2, bucket=0, grown_at=?2 WHERE slot=?1",
                )?
                .execute(params![&slot[..], sql(now)])?;
            }
            let total: i64 = tx
                .prepare_cached(
                    "SELECT COALESCE(SUM(length(data)), 0) FROM slot_parts WHERE slot=?1 AND seq=?2",
                )?
                .query_row(params![&slot[..], sql(seq)], |r| r.get(0))?;
            let bucket =
                i64::try_from(bucket_index(u64::try_from(total).unwrap_or(0)).min(LAST_BUCKET))
                    .unwrap_or(0);
            tx.prepare_cached(
                "UPDATE slot_meta SET bucket=?2, grown_at=?3 WHERE slot=?1 AND bucket<?2",
            )?
            .execute(params![&slot[..], bucket, sql(now)])?;
            PutOutcome::Complete
        } else {
            PutOutcome::Pending
        };
        // Pending: the whole seq is as recent as this part. Complete: no
        // reception time.
        tx.prepare_cached("UPDATE slot_parts SET received_at=?3 WHERE slot=?1 AND seq=?2")?
            .execute(params![
                &slot[..],
                sql(seq),
                if complete { None } else { Some(sql(now)) }
            ])?;
        add_meta(&tx, "slot_bytes", delta)?;
        // A new slot, or a tombstone written over, takes a place.
        if new_slot || (complete && over_tombstone) {
            add_meta(&tx, "slot_count", 1)?;
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// Part `part` of the complete `seq` of `slot`, as `(seq, parts, data,
    /// stored_at)`. `None` if the slot is not held, deleted, or has no
    /// complete `seq` yet: pending parts are never served.
    pub fn slot_part(&self, slot: &[u8; 32], part: u16) -> Result<Option<SlotPartRow>> {
        let row = self
            .conn
            .prepare_cached(
                "SELECT s.seq, s.parts, p.data, s.stored_at FROM slots s \
                 JOIN slot_parts p ON p.slot=s.slot AND p.seq=s.seq \
                 WHERE s.slot=?1 AND p.part=?2 AND p.part<s.parts",
            )?
            .query_row(params![&slot[..], part], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .optional()?;
        Ok(row.map(|(seq, parts, data, at)| {
            (
                u64::try_from(seq).unwrap_or(0),
                u16::try_from(parts).unwrap_or(0),
                data,
                u64::try_from(at).unwrap_or(0),
            )
        }))
    }

    /// What `GetSlot` serves for part `part` of `slot`: the part of its
    /// complete seq with the owner's signature (as `slot_part`), or its
    /// tombstone with the deletion's signature (rulings R57, M6). `None`
    /// if neither is held.
    pub fn slot_read(&self, slot: &[u8; 32], part: u16) -> Result<Option<SlotReadRow>> {
        let tombstone: Option<(i64, Vec<u8>)> = self
            .conn
            .prepare_cached("SELECT seq, sig FROM slots WHERE slot=?1 AND parts=0")?
            .query_row(params![&slot[..]], |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Option<Vec<u8>>>(1)?.unwrap_or_default(),
                ))
            })
            .optional()?;
        if let Some((seq, sig)) = tombstone {
            return Ok(
                sig_of(&sig).map(|sig| SlotReadRow::Deleted(u64::try_from(seq).unwrap_or(0), sig))
            );
        }
        let Some(row) = self.slot_part(slot, part)? else {
            return Ok(None);
        };
        let sig: Option<Vec<u8>> = self
            .conn
            .prepare_cached("SELECT sig FROM slot_parts WHERE slot=?1 AND seq=?2 AND part=?3")?
            .query_row(params![&slot[..], sql(row.0), part], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(sig
            .as_deref()
            .and_then(sig_of)
            .map(|sig| SlotReadRow::Part(row, sig)))
    }

    /// Deletes the slot `slot` of `owner` up to `seq`, whose signature `sig`
    /// the caller checked: its parts at or below `seq` go, and a tombstone
    /// keeps `seq` and `sig` for `SLOT_SEQ_MAX_AGE_SECS` from `now`, so that
    /// an older signed write cannot be replayed into it and a reader learns
    /// the slot was erased (`slot_read`). `false` (no tombstone) if `seq`
    /// is older than the stored one or if the slot has no row (complete or
    /// tombstone): pending parts at or below `seq` are then dropped, but no
    /// tombstone is planted, so that an old part and an old deletion
    /// replayed to a node that never held the slot cannot make it read as
    /// erased; with no newer part left either, the slot is no longer held.
    /// A deletion at the tombstone's own `seq` (a replay) is accepted
    /// without extending the tombstone. A tombstone takes no place in
    /// `slot_count`.
    pub fn delete_slot(
        &mut self,
        slot: &[u8; 32],
        owner: &[u8; 32],
        seq: u64,
        sig: &[u8; 64],
        now: u64,
    ) -> Result<bool> {
        let tx = self.conn.savepoint()?;
        let stored = stored_slot_seq(&tx, slot)?;
        if stored.is_some_and(|q| seq < q) {
            return Ok(false);
        }
        let tombstone: bool = tx
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM slots WHERE slot=?1 AND parts=0)")?
            .query_row(params![&slot[..]], |r| r.get(0))?;
        if tombstone && stored == Some(seq) {
            return Ok(true);
        }
        if stored.is_none() {
            // Pending parts only, a reservation, or nothing: no tombstone.
            let freed = remove_parts(&tx, slot, -1, sql(seq))?;
            add_meta(&tx, "slot_bytes", -freed)?;
            if !has_parts(&tx, slot)? && drop_state(&tx, &slot[..])? {
                add_meta(&tx, "slot_count", -1)?;
            }
            tx.commit()?;
            return Ok(false);
        }
        let freed = remove_parts(&tx, slot, -1, sql(seq))?;
        tx.prepare_cached(
            "INSERT OR REPLACE INTO slots(slot,owner,seq,parts,stored_at,sig) \
             VALUES(?1,?2,?3,0,?4,?5)",
        )?
        .execute(params![&slot[..], &owner[..], sql(seq), sql(now), &sig[..]])?;
        add_meta(&tx, "slot_bytes", -freed)?;
        // A complete slot becomes a tombstone: it gives its place back,
        // and a write over it grows again from the smallest bucket.
        if !tombstone {
            add_meta(&tx, "slot_count", -1)?;
            tx.prepare_cached("UPDATE slot_meta SET bucket=0, grown_at=?2 WHERE slot=?1")?
                .execute(params![&slot[..], sql(now)])?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Deletes all expired packets (`expires_at <= now`), acks
    /// (`expires_at + ACK_GRACE_SECS <= now`), subscriptions, slots (after
    /// `SLOT_RETENTION_SECS`) and parts of a `seq` that did not complete
    /// (after `SLOT_PENDING_SECS`), batch after batch. Returns the number of deleted rows.
    pub fn purge_expired(&mut self, now: u64) -> Result<usize> {
        let mut removed = 0;
        loop {
            let (n, more, _) = self.purge_expired_batch(now, PURGE_BATCH)?;
            removed += n;
            if !more {
                return Ok(removed);
            }
        }
    }

    /// Deletes at most `limit` expired packets, `limit` acks, `limit`
    /// subscriptions, and slots within `slot_parts_per_batch(limit)` part
    /// rows and `limit` slot rows, oldest expiry first. Returns the number of deleted rows,
    /// whether expired rows may remain (a table reached `limit`), and whether
    /// a subscription was marked pending. An expired packet is an unacked
    /// message (an ack deletes its message): its mailbox's `Acks`
    /// subscriptions are marked, in the same savepoint.
    pub fn purge_expired_batch(&mut self, now: u64, limit: usize) -> Result<(usize, bool, bool)> {
        let today = i64::from(crate::wake::day_of(now));
        let now_sql = i64::try_from(now).unwrap_or(i64::MAX);
        let limit_sql = i64::try_from(limit).unwrap_or(i64::MAX);
        let tx = self.conn.savepoint()?;
        let mut freed: i64 = 0;
        let mut removed = 0;
        let mut more = false;
        let mut expired_boxes: Vec<MailboxId> = Vec::new();
        {
            let mut st = tx.prepare_cached(
                "DELETE FROM packets WHERE seq IN (SELECT seq FROM packets \
                 WHERE expires_at <= ?1 ORDER BY expires_at, seq LIMIT ?2) \
                 RETURNING mailbox, kind, length(bytes)",
            )?;
            let rows = st.query_map(params![now_sql, limit_sql], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            let mut n = 0;
            for row in rows {
                let (mailbox, kind, len) = row?;
                freed += len;
                n += 1;
                if kind == i64::from(barking_packet::Kind::Message as u8)
                    && let Ok(id) = <[u8; 16]>::try_from(&mailbox[..])
                {
                    let id = MailboxId(id);
                    if !expired_boxes.contains(&id) {
                        expired_boxes.push(id);
                    }
                }
            }
            removed += n;
            more |= n >= limit;
        }
        {
            // An ack stays `ACK_GRACE_SECS` past its stored expiry (the
            // later of its own and its message's): a sender that missed the
            // receipt wake-up still finds it a day later.
            let ack_cut = i64::try_from(now.saturating_sub(ACK_GRACE_SECS)).unwrap_or(i64::MAX);
            let mut st = tx.prepare_cached(
                "DELETE FROM acks WHERE seq IN (SELECT seq FROM acks \
                 WHERE expires_at <= ?1 ORDER BY expires_at, seq LIMIT ?2) \
                 RETURNING length(bytes)",
            )?;
            let lens = st.query_map(params![ack_cut, limit_sql], |r| r.get::<_, i64>(0))?;
            let mut n = 0;
            for len in lens {
                freed += len?;
                n += 1;
            }
            removed += n;
            more |= n >= limit;
        }
        add_stored_bytes(&tx, -freed)?;
        let marked = crate::wake::mark_expired(&tx, &expired_boxes, now)?;
        let subs = tx.execute(
            "DELETE FROM subscriptions WHERE rowid IN (SELECT rowid FROM subscriptions \
             WHERE expires_day < ?1 LIMIT ?2)",
            params![today, limit_sql],
        )?;
        removed += subs;
        more |= subs >= limit;
        let (n, slots_more) = purge_slots(&tx, now, limit)?;
        removed += n;
        more |= slots_more;
        tx.commit()?;
        Ok((removed, more, marked))
    }
}

/// Seconds or `seq` as SQLite stores them (saturated at `i64::MAX`; the
/// server refuses a `seq` above `MAX_SLOT_SEQ`).
pub(crate) fn sql(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Slot part rows a purge batch of `limit` may delete: a part is up to three
/// times the largest packet, so a batch frees no more bytes than `limit`
/// packets of the largest tier would.
pub(crate) fn slot_parts_per_batch(limit: usize) -> usize {
    (limit / 3).max(1)
}

pub(crate) fn meta_value(conn: &Connection, key: &str) -> Result<u64> {
    let n: i64 = conn
        .prepare_cached("SELECT COALESCE((SELECT v FROM meta WHERE k=?1), 0)")?
        .query_row(params![key], |r| r.get(0))?;
    Ok(u64::try_from(n).unwrap_or(0))
}

pub(crate) fn add_meta(conn: &Connection, key: &str, delta: i64) -> Result<()> {
    if delta != 0 {
        conn.prepare_cached("UPDATE meta SET v = MAX(v + ?2, 0) WHERE k=?1")?
            .execute(params![key, delta])?;
    }
    Ok(())
}

/// A stored signature as its 64 bytes; `None` if missing or of another size.
fn sig_of(bytes: &[u8]) -> Option<[u8; 64]> {
    bytes.try_into().ok()
}

fn stored_slot_seq(conn: &Connection, slot: &[u8; 32]) -> Result<Option<u64>> {
    let seq: Option<i64> = conn
        .prepare_cached("SELECT seq FROM slots WHERE slot=?1")?
        .query_row(params![&slot[..]], |r| r.get(0))
        .optional()?;
    Ok(seq.map(|q| u64::try_from(q).unwrap_or(0)))
}

/// True if `slot` is held: it has a `slot_meta` row.
fn slot_held(conn: &Connection, slot: &[u8; 32]) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM slot_meta WHERE slot=?1)")?
        .query_row(params![&slot[..]], |r| r.get(0))?)
}

/// True if `slot` has a part.
fn has_parts(conn: &Connection, slot: &[u8]) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM slot_parts WHERE slot=?1)")?
        .query_row(params![slot], |r| r.get(0))?)
}

/// Drops the `slot_meta` row of `slot`; true if there was one.
fn drop_state(conn: &Connection, slot: &[u8]) -> Result<bool> {
    Ok(conn
        .prepare_cached("DELETE FROM slot_meta WHERE slot=?1")?
        .execute(params![slot])?
        > 0)
}

/// `created_at` above which a slot is young at `now`.
fn young_cut(now: u64) -> i64 {
    sql(now.saturating_sub(SLOT_YOUNG_SECS))
}

/// Writes what `upkeep` says of `slot` into its `slot_meta` row, created
/// (young, at the first bucket) if missing; true if it was missing. A row
/// created takes the epoch of `now` as proven when `upkeep` names none: the
/// server never creates a slot without checking its proof (`put_slot`), and
/// a reservation is a creation that passed it.
fn keep_state(conn: &Connection, slot: &[u8; 32], upkeep: &SlotUpkeep, now: u64) -> Result<bool> {
    let epoch = upkeep.proven_epoch.map(sql);
    let created =
        conn.prepare_cached(
            "INSERT OR IGNORE INTO slot_meta(slot,created_at,proven_epoch,bucket,grown_at) \
             VALUES(?1,?2,?3,0,?2)",
        )?
        .execute(params![
            &slot[..],
            sql(now),
            epoch.unwrap_or_else(|| sql(proof_epoch(now)))
        ])? > 0;
    if created {
        return Ok(true);
    }
    if let Some(epoch) = epoch {
        conn.prepare_cached(
            "UPDATE slot_meta SET proven_epoch=?2 WHERE slot=?1 AND proven_epoch<?2",
        )?
        .execute(params![&slot[..], epoch])?;
    }
    Ok(false)
}

/// Evicts the young slots `victims` (`NodeStore::slot_room`): their parts,
/// rows and `slot_meta` rows go, and the counters follow.
fn evict_slots(conn: &Connection, victims: &[[u8; 32]]) -> Result<()> {
    for victim in victims {
        let freed = remove_parts(conn, victim, -1, i64::MAX)?;
        conn.prepare_cached("DELETE FROM slots WHERE slot=?1")?
            .execute(params![&victim[..]])?;
        add_meta(conn, "slot_bytes", -freed)?;
        if drop_state(conn, &victim[..])? {
            add_meta(conn, "slot_count", -1)?;
        }
    }
    Ok(())
}

/// Deletes the parts of `slot` with `above < seq <= upto`; returns their bytes.
fn remove_parts(conn: &Connection, slot: &[u8; 32], above: i64, upto: i64) -> Result<i64> {
    let freed = conn
        .prepare_cached(
            "DELETE FROM slot_parts WHERE slot=?1 AND seq>?2 AND seq<=?3 RETURNING length(data)",
        )?
        .query_map(params![&slot[..], above, upto], |r| r.get::<_, i64>(0))?
        .sum::<rusqlite::Result<i64>>()?;
    Ok(freed)
}

/// One bounded purge step of the slots, in at most
/// `slot_parts_per_batch(limit)` part rows and `limit` slot rows:
/// - the parts of slots (or tombstones) stored `SLOT_RETENTION_SECS` ago,
///   oldest first, then those slots' rows once no part is left;
/// - pending parts whose `seq` got no part for `SLOT_PENDING_SECS` (only
///   pending parts carry a reception time, through its index).
///
/// - the `slot_meta` rows of slots left with neither row nor part whose
///   first hold is `SLOT_RETENTION_SECS` old (reservations, and pending
///   slots whose parts expired).
///
/// A slot whose row goes loses its `slot_meta` row with it, unless newer
/// pending parts keep it held. Keeps `slot_bytes` and `slot_count` exact.
/// Returns the deleted rows and whether some may remain.
fn purge_slots(conn: &Connection, now: u64, limit: usize) -> Result<(usize, bool)> {
    let slot_cut = sql(now.saturating_sub(SLOT_RETENTION_SECS));
    // A tombstone outlives the oldest seq a write may still carry
    // (`SLOT_SEQ_MAX_AGE_SECS`): no signed write it covers can be planted
    // again once it is gone.
    let tomb_cut = sql(now.saturating_sub(SLOT_SEQ_MAX_AGE_SECS));
    let pending_cut = sql(now.saturating_sub(SLOT_PENDING_SECS));
    let part_budget = slot_parts_per_batch(limit);
    let sql_n = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    let mut freed: i64 = 0;
    let mut collect = |rows: Vec<(Vec<u8>, i64)>| {
        freed += rows.iter().map(|(_, len)| len).sum::<i64>();
        rows.len()
    };
    let expired_parts: Vec<(Vec<u8>, i64)> = conn
        .prepare_cached(
            "DELETE FROM slot_parts WHERE rowid IN (SELECT p.rowid FROM slots s \
             JOIN slot_parts p ON p.slot=s.slot AND p.seq<=s.seq \
             WHERE s.stored_at <= ?1 ORDER BY s.stored_at LIMIT ?2) \
             RETURNING slot, length(data)",
        )?
        .query_map(params![slot_cut, sql_n(part_budget)], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let parts_done = collect(expired_parts);
    let mut more = parts_done >= part_budget;
    let expired_slots: Vec<(Vec<u8>, i64)> = conn
        .prepare_cached(
            "DELETE FROM slots WHERE slot IN (SELECT s.slot FROM slots s \
             WHERE s.stored_at <= CASE WHEN s.parts = 0 THEN ?3 ELSE ?1 END \
             AND NOT EXISTS (SELECT 1 FROM slot_parts p \
             WHERE p.slot=s.slot AND p.seq<=s.seq) ORDER BY s.stored_at LIMIT ?2) \
             RETURNING slot, parts",
        )?
        .query_map(params![slot_cut, sql_n(limit), tomb_cut], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let slots_done = expired_slots.len();
    more |= slots_done >= limit;
    let mut places: i64 = 0;
    for (slot, parts) in &expired_slots {
        let tombstone = *parts == 0;
        if has_parts(conn, slot)? {
            // Newer pending parts keep it held: a tombstone's slot takes a
            // place again.
            places += i64::from(tombstone);
        } else if drop_state(conn, slot)? && !tombstone {
            places -= 1;
        }
    }
    let mut pending_done = 0;
    let pending_budget = part_budget.saturating_sub(parts_done);
    if pending_budget > 0 {
        let pending: Vec<(Vec<u8>, i64)> = conn
            .prepare_cached(
                "DELETE FROM slot_parts WHERE rowid IN (SELECT rowid FROM slot_parts \
                 WHERE received_at <= ?1 ORDER BY received_at LIMIT ?2) \
                 RETURNING slot, length(data)",
            )?
            .query_map(params![pending_cut, sql_n(pending_budget)], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        pending_done = collect(pending);
        more |= pending_done >= pending_budget;
    }
    let unheld = conn
        .prepare_cached(
            "DELETE FROM slot_meta WHERE slot IN (SELECT m.slot FROM slot_meta m \
             WHERE m.created_at <= ?1 \
             AND NOT EXISTS (SELECT 1 FROM slots s WHERE s.slot=m.slot) \
             AND NOT EXISTS (SELECT 1 FROM slot_parts p WHERE p.slot=m.slot) \
             ORDER BY m.created_at LIMIT ?2)",
        )?
        .execute(params![slot_cut, sql_n(limit)])?;
    more |= unheld >= limit;
    places -= i64::try_from(unheld).unwrap_or(i64::MAX);
    add_meta(conn, "slot_bytes", -freed)?;
    add_meta(conn, "slot_count", places)?;
    Ok((parts_done + slots_done + pending_done + unheld, more))
}

/// Empty database: accepted. Database with `meta`: `schema_version` must be
/// `SCHEMA_VERSION`, or the previous version (then returns `true`: it must
/// be migrated). Database with other tables but without `meta`: refused.
fn check_version(conn: &Connection) -> Result<bool> {
    let table_exists = |name: &str| -> Result<bool> {
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            params![name],
            |r| r.get(0),
        )?)
    };
    if table_exists("meta")? {
        let version: Option<i64> = conn
            .query_row("SELECT v FROM meta WHERE k='schema_version'", [], |r| {
                r.get(0)
            })
            .optional()?;
        return match version {
            Some(SCHEMA_VERSION) => Ok(false),
            Some(PREVIOUS_SCHEMA_VERSION) => Ok(true),
            other => Err(Error::SchemaVersion(other.unwrap_or(0))),
        };
    }
    let any_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%')",
        [],
        |r| r.get(0),
    )?;
    if any_table {
        return Err(Error::SchemaVersion(0));
    }
    Ok(false)
}

pub(crate) fn stored_bytes(conn: &Connection) -> Result<u64> {
    let n: i64 = conn.query_row("SELECT v FROM meta WHERE k='stored_bytes'", [], |r| {
        r.get(0)
    })?;
    Ok(u64::try_from(n).unwrap_or(0))
}

pub(crate) fn add_stored_bytes(conn: &Connection, delta: i64) -> Result<()> {
    conn.execute(
        "UPDATE meta SET v = MAX(v + ?1, 0) WHERE k='stored_bytes'",
        params![delta],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_open_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.db");
        // Missing database: refused, nothing is created.
        assert!(NodeStore::open_read_only(&path).is_err());
        assert!(!path.exists());
        drop(NodeStore::open(&path).unwrap());
        let before = std::fs::read(&path).unwrap();
        let ro = NodeStore::open_read_only(&path).unwrap();
        assert_eq!(ro.stats().unwrap().packets, 0);
        // A write is refused by SQLite.
        assert!(ro.conn().execute("DELETE FROM packets", []).is_err());
        drop(ro);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn pragmas_and_cache() {
        let s = NodeStore::open_in_memory().unwrap();
        let sync: i64 = s
            .conn()
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sync, 2, "synchronous=FULL");
        let busy: i64 = s
            .conn()
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(busy, 5_000);
    }

    /// Schema 5 as it was before the migration (no `chunks`).
    const SCHEMA_V5: &str = "
        CREATE TABLE IF NOT EXISTS packets(
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            id BLOB NOT NULL, mailbox BLOB NOT NULL, kind INTEGER NOT NULL,
            tier INTEGER NOT NULL, expires_at INTEGER NOT NULL,
            received_at INTEGER NOT NULL, hash BLOB NOT NULL, bytes BLOB NOT NULL,
            pow INTEGER NOT NULL DEFAULT 0,
            UNIQUE(id, hash));
        CREATE INDEX IF NOT EXISTS packets_mailbox ON packets(mailbox);
        CREATE INDEX IF NOT EXISTS packets_expires ON packets(expires_at);
        CREATE TABLE IF NOT EXISTS acks(
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            packet_id BLOB NOT NULL, mailbox BLOB NOT NULL,
            expires_at INTEGER NOT NULL, bytes BLOB NOT NULL,
            UNIQUE(packet_id, mailbox));
        CREATE INDEX IF NOT EXISTS acks_packet ON acks(packet_id);
        CREATE INDEX IF NOT EXISTS acks_mailbox ON acks(mailbox);
        CREATE INDEX IF NOT EXISTS acks_expires ON acks(expires_at);
        CREATE TABLE IF NOT EXISTS peers(
            node_id BLOB PRIMARY KEY, record BLOB NOT NULL,
            first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS subscriptions(
            mailbox BLOB NOT NULL, relay BLOB NOT NULL, sealed BLOB NOT NULL,
            cancel_hash BLOB NOT NULL, expires_day INTEGER NOT NULL,
            last_wake INTEGER NOT NULL DEFAULT 0, pending INTEGER NOT NULL DEFAULT 0,
            kind INTEGER NOT NULL DEFAULT 0, owned INTEGER NOT NULL DEFAULT 0,
            UNIQUE(mailbox, cancel_hash));
        CREATE INDEX IF NOT EXISTS subscriptions_mailbox ON subscriptions(mailbox);
        CREATE INDEX IF NOT EXISTS subscriptions_pending ON subscriptions(pending, last_wake);
        CREATE TABLE IF NOT EXISTS slots(
            slot BLOB PRIMARY KEY, owner BLOB NOT NULL, seq INTEGER NOT NULL,
            parts INTEGER NOT NULL, stored_at INTEGER NOT NULL, sig BLOB);
        CREATE INDEX IF NOT EXISTS slots_stored ON slots(stored_at);
        CREATE TABLE IF NOT EXISTS slot_parts(
            slot BLOB, seq INTEGER, part INTEGER, data BLOB, received_at INTEGER, sig BLOB,
            PRIMARY KEY(slot, seq, part));
        CREATE INDEX IF NOT EXISTS slot_parts_received ON slot_parts(received_at);
        CREATE TABLE IF NOT EXISTS slot_meta(
            slot BLOB PRIMARY KEY, created_at INTEGER NOT NULL, proven_epoch INTEGER NOT NULL,
            bucket INTEGER NOT NULL, grown_at INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS slot_meta_created ON slot_meta(created_at);
        INSERT INTO meta VALUES('schema_version', 5), ('stored_bytes', 0);";

    const T0: u64 = 1_800_000_000;

    use std::collections::HashSet;

    use crate::limits::SlotLimits;

    fn sample_packet() -> barking_packet::Packet {
        use barking_packet::{DEFAULT_HOPS, Kind, Packet, PacketId, Tier};
        Packet {
            kind: Kind::Message,
            hops: DEFAULT_HOPS,
            tier: Tier::S,
            id: PacketId([5; 16]),
            expires_at: u32::try_from(T0 + 86_400).unwrap(),
            mailbox: MailboxId([9; 16]),
            payload: vec![1; 8],
        }
    }

    /// (columns of `packets`, `subscriptions` and `chunks`, index definitions): the shape of the schema.
    fn shape(s: &NodeStore) -> (Vec<String>, Vec<(String, String)>) {
        let cols = s
            .conn()
            .prepare("SELECT 'packets.' || name || ' ' || type || ' ' || \"notnull\" || ' ' || COALESCE(dflt_value,'') FROM pragma_table_info('packets') UNION ALL SELECT 'subscriptions.' || name || ' ' || type || ' ' || \"notnull\" || ' ' || COALESCE(dflt_value,'') FROM pragma_table_info('subscriptions') UNION ALL SELECT 'chunks.' || name || ' ' || type || ' ' || \"notnull\" || ' ' || COALESCE(dflt_value,'') FROM pragma_table_info('chunks')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<core::result::Result<_, _>>()
            .unwrap();
        let idx = s
            .conn()
            .prepare("SELECT name, COALESCE(sql,'') FROM sqlite_master WHERE type='index' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<core::result::Result<_, _>>()
            .unwrap();
        (cols, idx)
    }

    const SLOT: [u8; 32] = [4; 32];
    const OWNER: [u8; 32] = [5; 32];
    const SIG: [u8; 64] = [6; 64];

    fn part_of(s: &NodeStore, part: u16) -> Option<(u64, u16, Vec<u8>, u64)> {
        s.slot_part(&SLOT, part).unwrap()
    }

    fn part_rows(s: &NodeStore) -> i64 {
        s.conn()
            .query_row("SELECT COUNT(*) FROM slot_parts", [], |r| r.get(0))
            .unwrap()
    }

    fn put(
        s: &mut NodeStore,
        seq: u64,
        part: u16,
        parts: u16,
        data: &[u8],
        now: u64,
    ) -> PutOutcome {
        s.put_slot_part(
            &SLOT,
            &OWNER,
            seq,
            part,
            parts,
            data,
            &SIG,
            now,
            &SlotUpkeep::default(),
        )
        .unwrap()
    }

    #[test]
    fn slot_replaced_only_when_all_parts_arrive() {
        let mut s = NodeStore::open_in_memory().unwrap();
        assert_eq!(part_of(&s, 0), None);
        assert_eq!(put(&mut s, 1, 0, 2, b"a0", T0), PutOutcome::Pending);
        // Incomplete: nothing is served yet.
        assert_eq!(part_of(&s, 0), None);
        assert_eq!(put(&mut s, 1, 1, 2, b"a1", T0 + 1), PutOutcome::Complete);
        assert_eq!(part_of(&s, 0), Some((1, 2, b"a0".to_vec(), T0 + 1)));
        assert_eq!(part_of(&s, 1), Some((1, 2, b"a1".to_vec(), T0 + 1)));
        assert_eq!(part_of(&s, 2), None);
        // A newer seq is put aside until its last part arrives.
        assert_eq!(put(&mut s, 2, 1, 3, b"b1", T0 + 2), PutOutcome::Pending);
        assert_eq!(put(&mut s, 2, 0, 3, b"b0", T0 + 2), PutOutcome::Pending);
        assert_eq!(part_of(&s, 0), Some((1, 2, b"a0".to_vec(), T0 + 1)));
        assert_eq!(s.slot_bytes().unwrap(), 8);
        assert_eq!(put(&mut s, 2, 2, 3, b"b2!", T0 + 3), PutOutcome::Complete);
        assert_eq!(part_of(&s, 0), Some((2, 3, b"b0".to_vec(), T0 + 3)));
        assert_eq!(part_of(&s, 2), Some((2, 3, b"b2!".to_vec(), T0 + 3)));
        // The old seq is gone, and its bytes with it.
        assert_eq!(part_rows(&s), 3);
        assert_eq!(s.slot_bytes().unwrap(), 7);
        assert_eq!(s.slot_seq(&SLOT).unwrap(), Some(2));
    }

    #[test]
    fn stale_seq_is_refused() {
        let mut s = NodeStore::open_in_memory().unwrap();
        assert_eq!(put(&mut s, 5, 0, 1, b"x", T0), PutOutcome::Complete);
        assert_eq!(put(&mut s, 5, 0, 1, b"y", T0), PutOutcome::Stale);
        assert_eq!(put(&mut s, 4, 0, 1, b"y", T0), PutOutcome::Stale);
        assert_eq!(part_of(&s, 0), Some((5, 1, b"x".to_vec(), T0)));
        // One pending seq per slot: an older one is stale, a newer one
        // supersedes it.
        assert_eq!(put(&mut s, 8, 0, 2, b"p", T0), PutOutcome::Pending);
        assert_eq!(put(&mut s, 7, 0, 2, b"q", T0), PutOutcome::Stale);
        assert_eq!(put(&mut s, 9, 0, 2, b"r", T0), PutOutcome::Pending);
        assert_eq!(part_rows(&s), 2);
        assert_eq!(s.slot_bytes().unwrap(), 2);
    }

    #[test]
    fn slot_expires_after_90_days() {
        let mut s = NodeStore::open_in_memory().unwrap();
        put(&mut s, 1, 0, 1, b"keep", T0);
        s.purge_expired(T0 + SLOT_RETENTION_SECS - 1).unwrap();
        assert!(part_of(&s, 0).is_some());
        assert_eq!(s.purge_expired(T0 + SLOT_RETENTION_SECS).unwrap(), 2);
        assert_eq!(part_of(&s, 0), None);
        assert_eq!(s.slot_seq(&SLOT).unwrap(), None);
        assert_eq!(part_rows(&s), 0);
        assert_eq!(s.slot_bytes().unwrap(), 0);
        // A refresh restarts the 90 days.
        put(&mut s, 2, 0, 1, b"v2", T0);
        put(&mut s, 3, 0, 1, b"v3", T0 + 80 * 86_400);
        s.purge_expired(T0 + SLOT_RETENTION_SECS).unwrap();
        assert_eq!(part_of(&s, 0).unwrap().0, 3);
    }

    #[test]
    fn incomplete_seq_purged_after_one_hour() {
        let mut s = NodeStore::open_in_memory().unwrap();
        put(&mut s, 1, 0, 1, b"done", T0);
        put(&mut s, 2, 0, 2, b"half", T0);
        s.purge_expired(T0 + SLOT_PENDING_SECS - 1).unwrap();
        assert_eq!(part_rows(&s), 2);
        assert_eq!(s.purge_expired(T0 + SLOT_PENDING_SECS).unwrap(), 1);
        assert_eq!(part_rows(&s), 1);
        assert_eq!(s.slot_bytes().unwrap(), 4);
        // The complete seq is untouched; the purged one can be sent again.
        assert_eq!(part_of(&s, 0), Some((1, 1, b"done".to_vec(), T0)));
        assert_eq!(
            put(&mut s, 2, 0, 2, b"half", T0 + 3_600),
            PutOutcome::Pending
        );
    }

    #[test]
    fn delete_leaves_a_tombstone() {
        let mut s = NodeStore::open_in_memory().unwrap();
        // Nothing held: nothing deleted, nothing recorded.
        assert!(!s.delete_slot(&SLOT, &OWNER, 1, &SIG, T0).unwrap());
        assert_eq!(s.slot_seq(&SLOT).unwrap(), None);
        put(&mut s, 3, 0, 1, b"x", T0);
        // A deletion older than the stored seq changes nothing.
        assert!(!s.delete_slot(&SLOT, &OWNER, 2, &SIG, T0).unwrap());
        assert_eq!(part_of(&s, 0).unwrap().0, 3);
        put(&mut s, 6, 0, 2, b"pending", T0);
        assert!(s.delete_slot(&SLOT, &OWNER, 5, &SIG, T0 + 10).unwrap());
        assert_eq!(part_of(&s, 0), None);
        // The newer pending seq survives the deletion; the tombstone keeps 5.
        assert_eq!(part_rows(&s), 1);
        assert_eq!(s.slot_bytes().unwrap(), 7);
        assert_eq!(s.slot_seq(&SLOT).unwrap(), Some(5));
        // An old write cannot come back; a newer one can.
        assert_eq!(put(&mut s, 5, 0, 1, b"old", T0), PutOutcome::Stale);
        assert_eq!(put(&mut s, 4, 0, 1, b"old", T0), PutOutcome::Stale);
        // Deleting the tombstone again at its seq is accepted but, being
        // replayable, does not extend it; an older deletion changes nothing.
        assert!(s.delete_slot(&SLOT, &OWNER, 5, &SIG, T0 + 20).unwrap());
        assert!(!s.delete_slot(&SLOT, &OWNER, 4, &SIG, T0 + 20).unwrap());
        s.purge_expired(T0 + 10 + SLOT_RETENTION_SECS - 1).unwrap();
        assert_eq!(s.slot_seq(&SLOT).unwrap(), Some(5));
        // A newer deletion moves the tombstone and restarts its life, which
        // outlasts the oldest seq a write may carry (92 days).
        assert!(s.delete_slot(&SLOT, &OWNER, 6, &SIG, T0 + 30).unwrap());
        assert_eq!(part_rows(&s), 0);
        s.purge_expired(T0 + 30 + SLOT_SEQ_MAX_AGE_SECS - 1)
            .unwrap();
        assert_eq!(s.slot_seq(&SLOT).unwrap(), Some(6));
        s.purge_expired(T0 + 30 + SLOT_SEQ_MAX_AGE_SECS).unwrap();
        assert_eq!(s.slot_seq(&SLOT).unwrap(), None);
        assert_eq!(s.slot_count().unwrap(), 0);
    }

    /// R57, M6: `GetSlot` serves each part with the owner's signature, and
    /// a tombstone as the deletion with its signature.
    #[test]
    fn slot_read_serves_signatures_and_tombstones() {
        let mut s = NodeStore::open_in_memory().unwrap();
        assert_eq!(s.slot_read(&SLOT, 0).unwrap(), None);
        put(&mut s, 3, 0, 1, b"x", T0);
        assert_eq!(
            s.slot_read(&SLOT, 0).unwrap(),
            Some(SlotReadRow::Part((3, 1, b"x".to_vec(), T0), SIG))
        );
        assert_eq!(s.slot_read(&SLOT, 1).unwrap(), None);
        let del = [7u8; 64];
        assert!(s.delete_slot(&SLOT, &OWNER, 5, &del, T0 + 1).unwrap());
        assert_eq!(
            s.slot_read(&SLOT, 0).unwrap(),
            Some(SlotReadRow::Deleted(5, del))
        );
        // A newer write replaces the tombstone.
        put(&mut s, 6, 0, 1, b"y", T0 + 2);
        assert_eq!(
            s.slot_read(&SLOT, 0).unwrap(),
            Some(SlotReadRow::Part((6, 1, b"y".to_vec(), T0 + 2), SIG))
        );
    }

    #[test]
    fn delete_at_the_largest_seq_removes_its_parts() {
        let mut s = NodeStore::open_in_memory().unwrap();
        put(&mut s, 1, 0, 1, b"c", T0);
        put(&mut s, MAX_SLOT_SEQ, 0, 2, b"p", T0);
        assert!(
            s.delete_slot(&SLOT, &OWNER, MAX_SLOT_SEQ, &SIG, T0)
                .unwrap()
        );
        assert_eq!(part_rows(&s), 0);
        assert_eq!(s.slot_bytes().unwrap(), 0);
    }

    /// M3: a node that never held a complete seq of the slot plants no
    /// tombstone, so that an old part and an old deletion replayed to it
    /// cannot make the slot read as erased.
    #[test]
    fn delete_of_pending_parts_plants_no_tombstone() {
        let mut s = NodeStore::open_in_memory().unwrap();
        put(&mut s, 3, 0, 2, b"old", T0);
        assert_eq!(s.slot_count().unwrap(), 1);
        assert!(!s.delete_slot(&SLOT, &OWNER, 4, &SIG, T0).unwrap());
        // The pending parts at or below the deletion are gone, nothing
        // else is recorded, and the counters follow.
        assert_eq!(part_rows(&s), 0);
        assert_eq!(s.slot_seq(&SLOT).unwrap(), None);
        assert_eq!(s.slot_read(&SLOT, 0).unwrap(), None);
        assert_eq!((s.slot_count().unwrap(), s.slot_bytes().unwrap()), (0, 0));
        // A newer pending seq survives an older deletion, still counted.
        put(&mut s, 9, 0, 2, b"new", T0);
        assert!(!s.delete_slot(&SLOT, &OWNER, 5, &SIG, T0).unwrap());
        assert_eq!(part_rows(&s), 1);
        assert_eq!((s.slot_count().unwrap(), s.slot_bytes().unwrap()), (1, 3));
        assert_counters(&s);
        // The owner's write still completes afterwards.
        assert_eq!(put(&mut s, 9, 1, 2, b"!", T0), PutOutcome::Complete);
        assert_eq!(s.slot_seq(&SLOT).unwrap(), Some(9));
    }

    /// The counters, recomputed from the tables: the `slot_meta` rows of
    /// slots other than tombstones, and the bytes of every part.
    fn recount(s: &NodeStore) -> (u64, u64) {
        s.conn()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM slot_meta m WHERE NOT EXISTS \
                 (SELECT 1 FROM slots t WHERE t.slot=m.slot AND t.parts=0)), \
                 (SELECT COALESCE(SUM(length(data)), 0) FROM slot_parts)",
                [],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
            )
            .unwrap()
    }

    /// Slots with a row or a part but no `slot_meta` row (none, ever).
    fn unstated(s: &NodeStore) -> i64 {
        s.conn()
            .query_row(
                "SELECT COUNT(*) FROM (SELECT slot FROM slots UNION SELECT slot FROM slot_parts) d \
                 WHERE NOT EXISTS (SELECT 1 FROM slot_meta m WHERE m.slot=d.slot)",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn assert_counters(s: &NodeStore) {
        assert_eq!(
            (s.slot_count().unwrap(), s.slot_bytes().unwrap()),
            recount(s)
        );
        assert_eq!(unstated(s), 0);
    }

    #[allow(clippy::too_many_arguments)]
    fn step(s: &mut NodeStore, slot: &[u8; 32], seq: u64, part: u16, parts: u16, data: &[u8]) {
        s.put_slot_part(
            slot,
            &OWNER,
            seq,
            part,
            parts,
            data,
            &SIG,
            T0,
            &SlotUpkeep::default(),
        )
        .unwrap();
        assert_counters(s);
    }

    #[test]
    fn slot_counters_stay_exact() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let a = [10u8; 32];
        let b = [11u8; 32];
        let c = [12u8; 32];
        // Put, pending, complete, replace, supersede a pending seq.
        step(&mut s, &a, 1, 0, 1, b"aaaa");
        step(&mut s, &b, 1, 0, 2, b"bb");
        step(&mut s, &b, 1, 1, 2, b"bbb");
        step(&mut s, &a, 2, 0, 2, b"x");
        step(&mut s, &a, 3, 0, 1, b"yy");
        step(&mut s, &c, 4, 0, 3, b"c");
        step(&mut s, &c, 4, 0, 3, b"cccc");
        step(&mut s, &c, 5, 0, 3, b"c5");
        assert_eq!(s.slot_count().unwrap(), 3);
        // Stale puts change nothing.
        step(&mut s, &a, 3, 0, 1, b"zz");
        // Delete to a tombstone (which takes no place), delete of a
        // pending-only slot (its parts and state go, without a tombstone),
        // refused delete.
        assert!(s.delete_slot(&a, &OWNER, 3, &SIG, T0).unwrap());
        assert_counters(&s);
        assert!(!s.delete_slot(&c, &OWNER, 5, &SIG, T0).unwrap());
        assert_counters(&s);
        assert!(!s.delete_slot(&[13; 32], &OWNER, 1, &SIG, T0).unwrap());
        assert_counters(&s);
        assert_eq!(s.slot_count().unwrap(), 1);
        // A write over the tombstone takes its place back once complete.
        step(&mut s, &a, 4, 0, 2, b"a4");
        assert_eq!(s.slot_count().unwrap(), 1);
        step(&mut s, &a, 4, 1, 2, b"!");
        assert_eq!(s.slot_count().unwrap(), 2);
        assert!(s.delete_slot(&a, &OWNER, 4, &SIG, T0).unwrap());
        assert_counters(&s);
        // A pending-only slot's parts purged after an hour: it stays held,
        // without data, until its first hold is 90 days old.
        step(&mut s, &[14; 32], 1, 0, 2, b"zz");
        assert_eq!(s.slot_count().unwrap(), 2);
        s.purge_expired(T0 + SLOT_PENDING_SECS).unwrap();
        assert_counters(&s);
        assert_eq!(s.slot_count().unwrap(), 2);
        assert!(s.slot_held(&[14; 32]).unwrap());
        s.purge_expired(T0 + SLOT_SEQ_MAX_AGE_SECS).unwrap();
        assert_counters(&s);
        assert_eq!((s.slot_count().unwrap(), s.slot_bytes().unwrap()), (0, 0));
    }

    #[test]
    fn purge_batch_bounds_slot_parts() {
        let mut s = NodeStore::open_in_memory().unwrap();
        // 3 slots of 22 parts: 66 part rows, all expiring at once.
        for n in 0..3u8 {
            for part in 0..22 {
                s.put_slot_part(
                    &[20 + n; 32],
                    &OWNER,
                    1,
                    part,
                    22,
                    &[n; 4],
                    &SIG,
                    T0,
                    &SlotUpkeep::default(),
                )
                .unwrap();
            }
        }
        let limit = 30;
        let mut batches = 0;
        loop {
            let before = part_rows(&s);
            let (_, more, _) = s
                .purge_expired_batch(T0 + SLOT_RETENTION_SECS, limit)
                .unwrap();
            let freed = usize::try_from(before - part_rows(&s)).unwrap();
            assert!(
                freed <= slot_parts_per_batch(limit),
                "{freed} parts in a batch"
            );
            assert_counters(&s);
            batches += 1;
            if !more {
                break;
            }
        }
        assert!(batches >= 66 / slot_parts_per_batch(limit));
        assert_eq!(part_rows(&s), 0);
        assert_eq!(s.slot_count().unwrap(), 0);
    }

    #[test]
    fn pending_seq_purged_as_a_whole() {
        let mut s = NodeStore::open_in_memory().unwrap();
        put(&mut s, 1, 0, 3, b"p0", T0);
        // A later part keeps the whole seq alive.
        put(&mut s, 1, 1, 3, b"p1", T0 + 3_000);
        s.purge_expired(T0 + SLOT_PENDING_SECS).unwrap();
        assert_eq!(part_rows(&s), 2);
        s.purge_expired(T0 + 3_000 + SLOT_PENDING_SECS).unwrap();
        assert_eq!(part_rows(&s), 0);
        assert_counters(&s);
    }

    #[test]
    fn complete_parts_are_not_scanned_by_the_pending_purge() {
        let mut s = NodeStore::open_in_memory().unwrap();
        put(&mut s, 1, 0, 1, b"done", T0);
        put(&mut s, 2, 0, 2, b"half", T0);
        // Only the pending part carries a reception time, which the
        // pending purge selects through its index.
        let timed: i64 = s
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM slot_parts WHERE received_at IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(timed, 1);
    }

    /// The young slots `slot_room` would evict for writing `len` bytes as
    /// part `part` of `seq` of `slot` at `now`, or `None` (`NodeFull`).
    fn room(
        s: &NodeStore,
        slot: &[u8; 32],
        (seq, part, len): (u64, u16, usize),
        caps: &SlotLimits,
        now: u64,
    ) -> Option<Vec<[u8; 32]>> {
        let state = s.slot_state(slot).unwrap();
        s.slot_room(slot, seq, part, len, state.as_ref(), caps, now)
            .unwrap()
    }

    /// Room without evicting anything.
    fn fits(
        s: &NodeStore,
        slot: &[u8; 32],
        write: (u64, u16, usize),
        caps: &SlotLimits,
        now: u64,
    ) -> bool {
        room(s, slot, write, caps, now).is_some_and(|v| v.is_empty())
    }

    /// When everything held is established.
    const T1: u64 = T0 + SLOT_YOUNG_SECS;

    /// An established slot that stopped paying its upkeep (its proof more
    /// than one epoch old) is evicted once the caps are reached; one whose
    /// proof is current never is.
    #[test]
    fn lapsed_established_slots_are_evicted() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let caps = SlotLimits {
            max_slots: 1,
            max_slot_bytes_total: 10,
            young_percent: 100,
            ..SlotLimits::default()
        };
        put(&mut s, 1, 0, 1, b"x", T0);
        let established = T0 + SLOT_YOUNG_SECS;
        assert_eq!(room(&s, &[9; 32], (1, 0, 1), &caps, established), None);
        // Two epochs later without a new proof: lapsed, its place is taken.
        let lapsed = T0 + (2 << barking_proto::slot::SLOT_EPOCH_SHIFT) + 1;
        assert_eq!(
            room(&s, &[9; 32], (1, 0, 1), &caps, lapsed),
            Some(vec![SLOT])
        );
    }

    #[test]
    fn slot_room_respects_caps() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let caps = SlotLimits {
            max_slots: 2,
            max_slot_bytes_total: 10,
            young_percent: 100,
            ..SlotLimits::default()
        };
        let other = |n: u8| [n; 32];
        assert!(fits(&s, &SLOT, (1, 0, 6), &caps, T0));
        put(&mut s, 1, 0, 1, b"123456", T0);
        // Bytes: 6 held, 4 more fit, 5 do not, and an established slot is
        // never evicted for them.
        assert!(fits(&s, &other(1), (1, 0, 4), &caps, T1));
        assert_eq!(room(&s, &other(1), (1, 0, 5), &caps, T1), None);
        // A pending slot counts as a slot, and its bytes as bytes.
        s.put_slot_part(
            &other(1),
            &OWNER,
            1,
            0,
            2,
            b"ab",
            &SIG,
            T1,
            &SlotUpkeep::default(),
        )
        .unwrap();
        // A third slot evicts the young one rather than being refused.
        assert_eq!(
            room(&s, &other(2), (1, 0, 1), &caps, T1),
            Some(vec![other(1)])
        );
        // A newer seq of a slot held counts the seq it replaces as freed:
        // 8 bytes held, 6 of them replaced, so 8 fit; 9 evict the young slot.
        assert!(fits(&s, &SLOT, (2, 0, 8), &caps, T1));
        assert_eq!(room(&s, &SLOT, (2, 0, 9), &caps, T1), Some(vec![other(1)]));
        // A young slot never evicts itself: alone, it is refused.
        assert_eq!(room(&s, &other(1), (1, 1, 9), &caps, T1), None);
        // Resending a part counts its new size only.
        assert!(fits(&s, &other(1), (1, 0, 4), &caps, T1));
        // Once established too, nothing is left to evict: `NodeFull`.
        let later = T1 + SLOT_YOUNG_SECS;
        assert_eq!(room(&s, &other(2), (1, 0, 1), &caps, later), None);
        // A tombstone takes no place.
        assert!(s.delete_slot(&SLOT, &OWNER, 1, &SIG, T1).unwrap());
        assert!(fits(&s, &other(3), (1, 0, 1), &caps, later));
        // A write over it takes one again, two of two, and starts the slot
        // anew: young, it is the one a creation draws.
        assert!(fits(&s, &SLOT, (2, 0, 1), &caps, later));
        assert_eq!(put(&mut s, 2, 0, 1, b"x", later), PutOutcome::Complete);
        assert_eq!(s.slot_count().unwrap(), 2);
        assert_eq!(s.slot_state(&SLOT).unwrap().unwrap().created_at, later);
        assert_eq!(
            room(&s, &other(3), (1, 0, 1), &caps, later),
            Some(vec![SLOT])
        );
    }

    /// E1 (d): at both caps, a slot held can still be refreshed, part by
    /// part, while a new slot cannot be created.
    #[test]
    fn held_slot_refreshes_at_the_caps() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let caps = SlotLimits {
            max_slots: 2,
            max_slot_bytes_total: 10,
            creations_per_day: 1,
            ..SlotLimits::default()
        };
        put(&mut s, 1, 0, 2, b"abc", T0);
        put(&mut s, 1, 1, 2, b"de", T0);
        s.put_slot_part(
            &[1; 32],
            &OWNER,
            1,
            0,
            1,
            b"vwxyz",
            &SIG,
            T0,
            &SlotUpkeep::default(),
        )
        .unwrap();
        assert_eq!((s.slot_count().unwrap(), s.slot_bytes().unwrap()), (2, 10));
        assert_eq!(room(&s, &[2; 32], (1, 0, 1), &caps, T1), None);
        // The next seq of the same size, part by part.
        assert!(fits(&s, &SLOT, (2, 0, 3), &caps, T1));
        put(&mut s, 2, 0, 2, b"ABC", T1);
        assert!(fits(&s, &SLOT, (2, 1, 2), &caps, T1));
        assert_eq!(room(&s, &SLOT, (2, 1, 3), &caps, T1), None);
        assert_eq!(put(&mut s, 2, 1, 2, b"DE", T1), PutOutcome::Complete);
        assert_eq!(s.slot_bytes().unwrap(), 10);
        // Another holder's refresh left pending (over the cap) cannot block
        // this one: a seq no larger than the one it replaces always fits.
        s.put_slot_part(
            &[1; 32],
            &OWNER,
            2,
            0,
            2,
            b"zzz",
            &SIG,
            T1,
            &SlotUpkeep::default(),
        )
        .unwrap();
        assert_eq!(s.slot_bytes().unwrap(), 13);
        assert!(fits(&s, &SLOT, (3, 0, 3), &caps, T1));
        put(&mut s, 3, 0, 2, b"abc", T1);
        assert!(fits(&s, &SLOT, (3, 1, 2), &caps, T1));
        // Growth beyond it still meets the cap.
        assert_eq!(room(&s, &SLOT, (3, 1, 3), &caps, T1), None);
        assert_eq!(put(&mut s, 3, 1, 2, b"de", T1), PutOutcome::Complete);
    }

    /// E1: young slots take at most their share of the caps; beyond it, a
    /// young slot drawn at random among the others is evicted, never an
    /// established one nor a tombstone, and the eviction is exact.
    #[test]
    fn young_slots_are_evicted_within_their_share() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let caps = SlotLimits {
            max_slots: 10,
            max_slot_bytes_total: 1_000,
            ..SlotLimits::default()
        };
        assert_eq!((caps.young_max_slots(), caps.young_max_bytes()), (2, 200));
        let at = |slot: [u8; 32], data: &[u8], now: u64, s: &mut NodeStore| {
            s.put_slot_part(
                &slot,
                &OWNER,
                1,
                0,
                1,
                data,
                &SIG,
                now,
                &SlotUpkeep::default(),
            )
            .unwrap();
        };
        // Two established slots and an established tombstone.
        at([1; 32], b"e1", T0, &mut s);
        at([2; 32], b"e2", T0, &mut s);
        at([3; 32], b"t", T0, &mut s);
        assert!(s.delete_slot(&[3; 32], &OWNER, 1, &SIG, T0).unwrap());
        // A young tombstone: takes no young place, is never evicted.
        at([4; 32], b"t", T1, &mut s);
        assert!(s.delete_slot(&[4; 32], &OWNER, 1, &SIG, T1).unwrap());
        // Two young slots fill the young share of the slots.
        at([10; 32], b"y1", T1, &mut s);
        at([11; 32], b"y2", T1, &mut s);
        assert_eq!(s.young_slots(T1).unwrap(), (2, 4));
        // A third draws one of them, uniformly: over many draws, both.
        let mut drawn = HashSet::new();
        for _ in 0..64 {
            let victims = room(&s, &[12; 32], (1, 0, 3), &caps, T1).unwrap();
            assert_eq!(victims.len(), 1);
            drawn.insert(victims[0]);
        }
        assert_eq!(drawn, HashSet::from([[10; 32], [11; 32]]));
        // Stored with its eviction, in one savepoint: counters exact, the
        // victim gone with its state.
        let victims = room(&s, &[12; 32], (1, 0, 3), &caps, T1).unwrap();
        let upkeep = SlotUpkeep {
            evict: victims.clone(),
            ..SlotUpkeep::default()
        };
        s.put_slot_part(&[12; 32], &OWNER, 1, 0, 1, b"y3!", &SIG, T1, &upkeep)
            .unwrap();
        assert_counters(&s);
        assert!(!s.slot_held(&victims[0]).unwrap());
        assert_eq!(s.slot_part(&victims[0], 0).unwrap(), None);
        assert_eq!(s.young_slots(T1).unwrap(), (2, 5));
        // The young share of the bytes: 200 (5 held), so 199 more evict
        // both other young slots.
        let held: Vec<[u8; 32]> = [[10; 32], [11; 32], [12; 32]]
            .into_iter()
            .filter(|v| s.slot_held(v).unwrap())
            .collect();
        let victims = room(&s, &[13; 32], (1, 0, 199), &caps, T1).unwrap();
        assert_eq!(victims.len(), 2);
        assert!(victims.iter().all(|v| held.contains(v)));
        // The established slots and the tombstones are still there.
        for kept in [[1; 32], [2; 32], [3; 32], [4; 32]] {
            assert!(s.slot_held(&kept).unwrap());
        }
        // Established ones never draw: a week on, the young are old.
        let later = T1 + SLOT_YOUNG_SECS;
        assert_eq!(s.young_slots(later).unwrap(), (0, 0));
        assert!(fits(&s, &[13; 32], (1, 0, 199), &caps, later));
    }

    /// A creation refused as too large holds the slot without data, so
    /// that it may grow; it counts, is young, and goes 90 days on.
    #[test]
    fn a_reservation_holds_the_slot_without_data() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let upkeep = SlotUpkeep {
            proven_epoch: Some(7),
            ..SlotUpkeep::default()
        };
        s.reserve_slot(&SLOT, &upkeep, T0).unwrap();
        assert_counters(&s);
        assert_eq!((s.slot_count().unwrap(), s.slot_bytes().unwrap()), (1, 0));
        assert_eq!(
            s.slot_state(&SLOT).unwrap(),
            Some(SlotState {
                created_at: T0,
                proven_epoch: 7,
                bucket: 0,
                grown_at: T0,
                tombstone: false,
            })
        );
        assert_eq!(s.young_slots(T0).unwrap(), (1, 0));
        assert_eq!(s.slot_read(&SLOT, 0).unwrap(), None);
        // Reserving again changes nothing but the proved epoch.
        s.reserve_slot(&SLOT, &upkeep, T0 + 5).unwrap();
        assert_eq!(s.slot_count().unwrap(), 1);
        assert_eq!(s.slot_state(&SLOT).unwrap().unwrap().created_at, T0);
        s.purge_expired(T0 + SLOT_RETENTION_SECS - 1).unwrap();
        assert!(s.slot_held(&SLOT).unwrap());
        s.purge_expired(T0 + SLOT_RETENTION_SECS).unwrap();
        assert!(!s.slot_held(&SLOT).unwrap());
        assert_counters(&s);
        // The owner's deletion drops a reservation, without a tombstone.
        s.reserve_slot(&SLOT, &upkeep, T0).unwrap();
        assert!(!s.delete_slot(&SLOT, &OWNER, 9, &SIG, T0).unwrap());
        assert!(!s.slot_held(&SLOT).unwrap());
        assert_counters(&s);
    }

    /// The state of a slot follows its writes: the proved epoch only
    /// rises, and a complete seq in a larger bucket grows the slot, from
    /// then on (never back); a slot may grow one bucket a day.
    #[test]
    fn slot_state_follows_proofs_and_growth() {
        const PART: usize = barking_proto::MAX_SLOT_PART;
        let mut s = NodeStore::open_in_memory().unwrap();
        let first = SlotUpkeep {
            proven_epoch: Some(5),
            ..SlotUpkeep::default()
        };
        s.put_slot_part(&SLOT, &OWNER, 1, 0, 1, b"x", &SIG, T0, &first)
            .unwrap();
        let st = s.slot_state(&SLOT).unwrap().unwrap();
        assert_eq!((st.proven_epoch, st.bucket, st.grown_at), (5, 0, T0));
        assert!(st.young(T1 - 1) && !st.young(T1));
        assert_eq!(st.allowed_bucket(T0), 0);
        assert_eq!(st.allowed_bucket(T0 + SLOT_GROWTH_SECS - 1), 0);
        assert_eq!(st.allowed_bucket(T0 + SLOT_GROWTH_SECS), 1);
        assert_eq!(st.allowed_bucket(T0 + 30 * SLOT_GROWTH_SECS), 3);
        // A 64 KiB seq: no growth while pending, growth once complete.
        let older = SlotUpkeep {
            proven_epoch: Some(4),
            ..SlotUpkeep::default()
        };
        let t = T0 + SLOT_GROWTH_SECS;
        s.put_slot_part(&SLOT, &OWNER, 2, 0, 2, &[0; PART], &SIG, t, &older)
            .unwrap();
        assert_eq!(s.slot_state(&SLOT).unwrap().unwrap().bucket, 0);
        s.put_slot_part(&SLOT, &OWNER, 2, 1, 2, &[0; 100], &SIG, t + 9, &older)
            .unwrap();
        let st = s.slot_state(&SLOT).unwrap().unwrap();
        assert_eq!((st.proven_epoch, st.bucket, st.grown_at), (5, 1, t + 9));
        assert_eq!(st.created_at, T0);
        // A smaller seq does not move it back.
        let none = SlotUpkeep::default();
        s.put_slot_part(&SLOT, &OWNER, 3, 0, 1, b"z", &SIG, t + 99, &none)
            .unwrap();
        let st = s.slot_state(&SLOT).unwrap().unwrap();
        assert_eq!((st.bucket, st.grown_at), (1, t + 9));
        // A stale write changes nothing.
        let stale = SlotUpkeep {
            proven_epoch: Some(50),
            ..SlotUpkeep::default()
        };
        assert_eq!(
            s.put_slot_part(&SLOT, &OWNER, 3, 0, 1, b"z", &SIG, T0, &stale)
                .unwrap(),
            PutOutcome::Stale
        );
        assert_eq!(s.slot_state(&SLOT).unwrap().unwrap().proven_epoch, 5);
    }

    /// A database written before `slot_meta` holds its slots as
    /// established and free to grow.
    #[test]
    fn legacy_slots_gain_an_established_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.db");
        {
            let mut s = NodeStore::open(&path).unwrap();
            put(&mut s, 1, 0, 1, b"abc", T0);
            s.conn().execute_batch("DROP TABLE slot_meta;").unwrap();
        }
        let s = NodeStore::open(&path).unwrap();
        let st = s.slot_state(&SLOT).unwrap().unwrap();
        assert_eq!((st.created_at, st.bucket), (0, 3));
        assert!(!st.young(T0));
        assert_counters(&s);
    }

    #[test]
    fn existing_database_gains_slot_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v5.db");
        {
            let s = NodeStore::open(&path).unwrap();
            s.conn()
                .execute_batch(
                    "DROP TABLE slot_parts; DROP TABLE slots; \
                     DELETE FROM meta WHERE k IN ('slot_bytes', 'slot_count');",
                )
                .unwrap();
        }
        let mut s = NodeStore::open(&path).unwrap();
        assert_eq!(put(&mut s, 1, 0, 1, b"x", T0), PutOutcome::Complete);
        assert_eq!(s.slot_bytes().unwrap(), 1);
        assert_eq!(s.slot_count().unwrap(), 1);
        drop(s);
        assert!(NodeStore::open_read_only(&path).is_ok());
    }

    #[test]
    fn missing_slot_counters_are_rebuilt_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.db");
        {
            let mut s = NodeStore::open(&path).unwrap();
            put(&mut s, 1, 0, 1, b"abc", T0);
            put(&mut s, 2, 0, 2, b"de", T0);
            s.conn()
                .execute(
                    "DELETE FROM meta WHERE k IN ('slot_bytes', 'slot_count')",
                    [],
                )
                .unwrap();
        }
        let s = NodeStore::open(&path).unwrap();
        assert_eq!((s.slot_count().unwrap(), s.slot_bytes().unwrap()), (1, 5));
    }

    #[test]
    fn replicated_window_round_trips() {
        let mut s = NodeStore::open_in_memory().unwrap();
        assert_eq!(s.replicated().unwrap(), (0, 0));
        s.set_replicated(7200, 1234).unwrap();
        s.set_replicated(10_800, 99).unwrap();
        assert_eq!(s.replicated().unwrap(), (10_800, 99));
    }

    #[test]
    fn migrates_v5_to_v6() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v5.db");
        let p = sample_packet();
        let bytes = p.encode();
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(SCHEMA_V5).unwrap();
            c.execute(
                "INSERT INTO packets(id,mailbox,kind,tier,expires_at,received_at,hash,bytes,pow) VALUES(?1,?2,0,0,?3,0,?4,?5,7)",
                params![
                    &p.id.0[..],
                    &p.mailbox.0[..],
                    i64::from(p.expires_at),
                    &barking_proto::pow::content_hash(&bytes)[..],
                    &bytes[..]
                ],
            )
            .unwrap();
            c.execute(
                "UPDATE meta SET v=? WHERE k='stored_bytes'",
                params![bytes.len() as i64],
            )
            .unwrap();
            c.execute(
                "INSERT INTO peers(node_id,record,first_seen,last_seen) VALUES(?1,x'0102',5,6)",
                params![&[3u8; 32][..]],
            )
            .unwrap();
        }
        // `status` refuses version 5 without modifying it.
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(
            NodeStore::open_read_only(&path),
            Err(Error::SchemaVersion(5))
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let s = NodeStore::open(&path).unwrap();
        let version: i64 = s
            .conn()
            .query_row("SELECT v FROM meta WHERE k='schema_version'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(SCHEMA_VERSION, 6);
        // The peer records changed form: the table starts empty.
        assert!(s.load_peers().unwrap().is_empty());
        // The chunk table exists, empty, with its counter.
        let chunks: i64 = s
            .conn()
            .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(chunks, 0);
        assert_eq!(s.chunk_bytes().unwrap(), 0);
        // Packets are kept.
        let (page, _) = crate::rules::fetch(&s, &[p.mailbox], None, 1 << 20)
            .unwrap()
            .unwrap();
        assert_eq!(page, vec![bytes.clone()]);
        assert_eq!(s.stats().unwrap().bytes, bytes.len() as u64);
        // Same shape as a fresh database (columns and indexes).
        assert_eq!(shape(&s), shape(&NodeStore::open_in_memory().unwrap()));
        // Reopening: no effect, and `status` accepts the database.
        drop(s);
        drop(NodeStore::open(&path).unwrap());
        assert!(NodeStore::open_read_only(&path).is_ok());
    }

    /// The node migrates one schema back only: a version 4 database is
    /// refused, by `run` as by `status`, and left as it was.
    #[test]
    fn v4_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v4.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE meta(k TEXT PRIMARY KEY, v INTEGER NOT NULL);
                 INSERT INTO meta VALUES('schema_version', 4), ('stored_bytes', 0);",
            )
            .unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(
            NodeStore::open(&path),
            Err(Error::SchemaVersion(4))
        ));
        assert!(matches!(
            NodeStore::open_read_only(&path),
            Err(Error::SchemaVersion(4))
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn unknown_schema_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v7.db");
        {
            let s = NodeStore::open(&path).unwrap();
            s.conn()
                .execute("UPDATE meta SET v=7 WHERE k='schema_version'", [])
                .unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(
            NodeStore::open(&path),
            Err(Error::SchemaVersion(7))
        ));
        assert!(matches!(
            NodeStore::open_read_only(&path),
            Err(Error::SchemaVersion(7))
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn held_mailboxes_unique() {
        use crate::rules::{Policy, deposit};
        let mut s = NodeStore::open_in_memory().unwrap();
        assert!(s.held_mailboxes().unwrap().is_empty());
        let pol = Policy {
            pow_bits: 0,
            ..Policy::default()
        };
        // Two packets in mailbox 9, one in mailbox 3.
        for (n, mb) in [(1u8, 9u8), (2, 9), (3, 3)] {
            let mut p = sample_packet();
            p.id = barking_packet::PacketId([n; 16]);
            p.mailbox = MailboxId([mb; 16]);
            let nonce = barking_proto::pow::solve(
                &barking_proto::pow::content_hash(&p.encode()),
                &p.mailbox,
                0,
            )
            .unwrap();
            assert_eq!(
                deposit(&mut s, &pol, &p.encode(), nonce, T0).unwrap(),
                Ok(())
            );
        }
        // A mailbox holding only an ack counts too.
        s.conn()
            .execute(
                "INSERT INTO acks(packet_id,mailbox,expires_at,bytes) VALUES(?1,?2,?3,?4)",
                params![&[7u8; 16][..], &[9u8; 16][..], 1, &[0u8][..]],
            )
            .unwrap();
        s.conn()
            .execute(
                "INSERT INTO acks(packet_id,mailbox,expires_at,bytes) VALUES(?1,?2,?3,?4)",
                params![&[8u8; 16][..], &[5u8; 16][..], 1, &[0u8][..]],
            )
            .unwrap();
        let mut got: Vec<[u8; 16]> = s.held_mailboxes().unwrap().iter().map(|m| m.0).collect();
        got.sort_unstable();
        assert_eq!(got, vec![[3; 16], [5; 16], [9; 16]]);
    }

    fn peer(n: u16) -> PeerRow {
        let mut id = [0u8; 32];
        id[..2].copy_from_slice(&n.to_be_bytes());
        PeerRow {
            node_id: id,
            record: vec![1, 2, 3, (n % 256) as u8],
            first_seen: 3_600 * u64::from(n),
            last_seen: 3_600 * u64::from(n) + 7_200,
        }
    }

    #[test]
    fn reader_refuses_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.db");
        let s = NodeStore::open(&path).unwrap();
        // SQLite gives the canonical path.
        assert_eq!(
            s.file_path().map(|p| p.canonicalize().unwrap()),
            Some(path.canonicalize().unwrap())
        );
        assert_eq!(NodeStore::open_in_memory().unwrap().file_path(), None);
        let r = NodeStore::open_reader(&path).unwrap();
        assert_eq!(r.stats().unwrap().packets, 0);
        assert!(
            r.conn()
                .execute("INSERT INTO meta(k,v) VALUES('x', 0)", [])
                .is_err()
        );
        // A reader never creates a database.
        assert!(NodeStore::open_reader(dir.path().join("missing.db")).is_err());
    }

    #[test]
    fn peers_roundtrip_and_cap() {
        let mut s = NodeStore::open_in_memory().unwrap();
        assert!(s.load_peers().unwrap().is_empty());
        s.save_peers(&[peer(1), peer(2)]).unwrap();
        let mut got = s.load_peers().unwrap();
        got.sort_by_key(|r| r.node_id);
        assert_eq!(got, vec![peer(1), peer(2)]);
        // `save_peers` replaces everything, and caps at 1,024 rows.
        let rows: Vec<PeerRow> = (10..1_110).map(peer).collect();
        assert_eq!(rows.len(), 1_100);
        s.save_peers(&rows).unwrap();
        let got = s.load_peers().unwrap();
        assert_eq!(got.len(), 1_024);
        assert!(!got.contains(&peer(1)));
        // The rows kept are the first ones given.
        assert!(got.contains(&peer(10)));
        assert!(!got.contains(&peer(1_109)));
    }
}
