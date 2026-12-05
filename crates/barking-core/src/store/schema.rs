//! SQL storage schema (v12) and migrations from v1 to v11.

use rusqlite::{Connection, params};

use crate::media::{MediaKind, MediaRef, MediaSource};

pub const SCHEMA_VERSION: u32 = 12;

/// Schema v1 (batch 1A), kept for the migration and for its tests: a
/// v1 database is opened with this schema, then migrated.
pub const SCHEMA_V1_LEGACY: &str = "
CREATE TABLE IF NOT EXISTS meta (
    k TEXT PRIMARY KEY NOT NULL,
    v BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS contacts (
    fp BLOB PRIMARY KEY NOT NULL,
    card BLOB NOT NULL,
    alias TEXT NOT NULL,
    verified INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    contact_device BLOB NOT NULL,
    contact_fp BLOB NOT NULL,
    session_id BLOB NOT NULL,
    state BLOB NOT NULL,
    mailbox_secret BLOB NOT NULL,
    ad BLOB NOT NULL,
    pending_initial BLOB,
    last_rx INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (contact_fp, contact_device, session_id)
);
CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY,
    contact_fp BLOB NOT NULL,
    direction INTEGER NOT NULL,
    body TEXT NOT NULL,
    status INTEGER NOT NULL,
    at INTEGER NOT NULL,
    packet_id BLOB UNIQUE
);
CREATE TABLE IF NOT EXISTS seen (
    packet_id BLOB PRIMARY KEY NOT NULL,
    at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS outbox (
    packet_id BLOB PRIMARY KEY NOT NULL,
    bytes BLOB NOT NULL,
    kind INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS transparency (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    packet_id BLOB,
    event BLOB NOT NULL,
    -- 0: regular, 1: security, 2: proof (see `LogClass`).
    class INTEGER NOT NULL DEFAULT 0
);
";

/// Tables of v2: one message per logical identifier, one delivery per
/// packet (hence per recipient device), and for each received packet the
/// message it carries (`inbound`, found via the acknowledgement I emitted).
///
/// Uniqueness of `messages.message_id`: an outgoing message carries the identifier
/// drawn by one of my devices; a received message, the identifier derived from
/// the sender's fingerprint and the identifier of its envelope
/// (`MessageId::incoming`). A contact can therefore neither hide nor overwrite a
/// message of another contact or one of mine: only a resend of their own
/// messages collides (duplicate).
pub const SCHEMA_V2_TABLES: &str = "
CREATE TABLE messages (
    id INTEGER PRIMARY KEY,
    message_id BLOB UNIQUE NOT NULL,
    contact_fp BLOB NOT NULL,
    direction INTEGER NOT NULL,
    body TEXT NOT NULL,
    status INTEGER NOT NULL,
    at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS deliveries (
    message_id BLOB NOT NULL,
    packet_id BLOB UNIQUE NOT NULL,
    device BLOB NOT NULL,
    status INTEGER NOT NULL,
    -- 1: synchronisation copy for one of my devices (its acknowledgement
    -- never marks the message as delivered).
    own INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS deliveries_message ON deliveries(message_id);
";

/// Tables of v2 added after the fact: applied on every open
/// (idempotent), because development v2 databases were created before they
/// were added. The v1 → v2 migration creates them too, before filling `inbound`.
///
/// `contact_clock`: for each fingerprint, date (envelope timestamp or
/// local time) of the last operation on this contact, and whether it was a
/// deletion (tombstone), and the device that performed it (tie-breaker at
/// equal date). Last writer wins between my devices.
pub const SCHEMA_V2_INBOUND: &str = "
CREATE TABLE IF NOT EXISTS inbound (
    packet_id BLOB PRIMARY KEY NOT NULL,
    message_id BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS contact_clock (
    fp BLOB PRIMARY KEY NOT NULL,
    at INTEGER NOT NULL,
    removed INTEGER NOT NULL,
    writer BLOB NOT NULL DEFAULT x'00000000000000000000000000000000'
);
";

/// Column `own` of `deliveries`, for a v2 database created before it was added.
pub const DELIVERIES_ADD_OWN: &str =
    "ALTER TABLE deliveries ADD COLUMN own INTEGER NOT NULL DEFAULT 0;";

/// Column `writer` of `contact_clock`, for a v2 database created before it was
/// added (unknown author: null identifier).
pub const CONTACT_CLOCK_ADD_WRITER: &str = "ALTER TABLE contact_clock ADD COLUMN writer BLOB \
     NOT NULL DEFAULT x'00000000000000000000000000000000';";

/// Derivation context of a message identifier from a
/// packet identifier (v1 messages and messages received before batch 1B).
pub const LEGACY_MESSAGE_ID_CONTEXT: &str = "barking/v0/legacy-message-id";

/// Persisted statuses (see `MessageStatus`) used by the migration.
const STATUS_SENT: i64 = 1;
const STATUS_DELIVERED: i64 = 3;
const DIRECTION_OUT: i64 = 0;

/// Migrates a v1 database to v2, in a single transaction: the rows of
/// `messages` receive a `message_id` derived from their `packet_id` (or from
/// their `id` if it is null), outgoing messages having a packet receive
/// the matching delivery, received messages having a packet are
/// recorded in `inbound`, then `schema_version` is set to 2 (the v2 → v3
/// migration follows at open).
pub fn migrate_v1_to_v2(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("ALTER TABLE messages RENAME TO messages_v1;")?;
    tx.execute_batch(SCHEMA_V2_TABLES)?;
    tx.execute_batch(SCHEMA_V2_INBOUND)?;
    {
        let mut old = tx.prepare(
            "SELECT id, contact_fp, direction, body, status, at, packet_id \
             FROM messages_v1 ORDER BY id",
        )?;
        let rows = old
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, Option<Vec<u8>>>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, fp, dir, body, status, at, packet) in rows {
            let material = packet.clone().unwrap_or_else(|| id.to_le_bytes().to_vec());
            let full = blake3::derive_key(LEGACY_MESSAGE_ID_CONTEXT, &material);
            let mid = &full[..16];
            tx.execute(
                "INSERT INTO messages(id, message_id, contact_fp, direction, body, status, at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, mid, fp, dir, body, status, at],
            )?;
            match (dir, packet) {
                (_, None) => {}
                (DIRECTION_OUT, Some(pid)) => {
                    // The recipient device of a v1 packet is not known.
                    tx.execute(
                        "INSERT INTO deliveries(message_id, packet_id, device, status) \
                         VALUES (?1, ?2, ?3, ?4)",
                        params![mid, pid, [0u8; 16].as_slice(), delivery_status(status)],
                    )?;
                }
                (_, Some(pid)) => {
                    tx.execute(
                        "INSERT OR IGNORE INTO inbound(packet_id, message_id) VALUES (?1, ?2)",
                        params![pid, mid],
                    )?;
                }
            }
        }
    }
    tx.execute_batch("DROP TABLE messages_v1;")?;
    set_version(&tx, 2)?;
    tx.commit()
}

fn set_version(conn: &Connection, version: u32) -> rusqlite::Result<()> {
    let version = postcard::to_allocvec(&version).unwrap_or_default();
    conn.execute(
        "INSERT INTO meta(k, v) VALUES ('schema_version', ?1) \
         ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        params![version],
    )?;
    Ok(())
}

fn delivery_status(message_status: i64) -> i64 {
    if message_status == STATUS_DELIVERED {
        STATUS_DELIVERED
    } else {
        STATUS_SENT
    }
}

/// Migration within the v1 schema: `class` column of the log, for a database
/// created before it was added. Applied on open if the column is missing.
pub const TRANSPARENCY_ADD_CLASS: &str =
    "ALTER TABLE transparency ADD COLUMN class INTEGER NOT NULL DEFAULT 0;";

/// Log index (after the migration: `class` must exist). The purge
/// reads `max(at)` and the cap walks one class per identifier on each
/// append.
pub const TRANSPARENCY_INDEXES: &str = "
CREATE INDEX IF NOT EXISTS transparency_at ON transparency(at);
CREATE INDEX IF NOT EXISTS transparency_class_id ON transparency(class, id);
";

/// Date of the last verification change of a contact (`SyncOp::UpsertV2`),
/// added to existing databases at open (idempotent); 0: unknown.
pub const CONTACTS_ADD_VERIFIED_AT: &str =
    "ALTER TABLE contacts ADD COLUMN verified_at INTEGER NOT NULL DEFAULT 0;";

/// Blocked contacts (created at open, idempotent), one register per
/// fingerprint, kept when the contact is deleted so that adding its card
/// again does not lift the block. `blocked`: current state; `at`: date of the
/// last change (the most recent change wins between my devices); `since`:
/// start of the last block, which with `at` bounds the period whose
/// messages stay dropped after an unblock. Synchronized (`SyncOp::Block`).
pub const CONTACT_BLOCKS: &str = "
CREATE TABLE IF NOT EXISTS contact_blocks (
    fp BLOB PRIMARY KEY NOT NULL,
    blocked INTEGER NOT NULL,
    at INTEGER NOT NULL,
    since INTEGER NOT NULL
);
";

/// Unsent text typed for a contact (created at open, idempotent), at most
/// one per fingerprint, in the encrypted database so that it is never in
/// the clear on disk. `at`: date of the last edit. Never synchronized,
/// never logged; erased with the contact and when it is blocked.
pub const DRAFTS: &str = "
CREATE TABLE IF NOT EXISTS drafts (
    fp BLOB PRIMARY KEY NOT NULL,
    text TEXT NOT NULL,
    at INTEGER NOT NULL
);
";

/// Route of each packet (spec block 2b §4.1), created at open
/// (idempotent). `step`: `RouteStep` as stored, fixed order, additions at
/// the end. `node`: a node's short identifier, never an address. `size`:
/// packet bytes, for `Sealed`. Never synchronized, purged with the log.
pub const ROUTE_STEPS: &str = "
CREATE TABLE IF NOT EXISTS route_steps (
    packet_id BLOB NOT NULL,
    at INTEGER NOT NULL,
    step INTEGER NOT NULL,
    node TEXT,
    size INTEGER
);
CREATE INDEX IF NOT EXISTS route_steps_packet ON route_steps(packet_id);
CREATE INDEX IF NOT EXISTS route_steps_at ON route_steps(at);
";

/// Schema changes of v3 (spec 2026-11-06 §5.3): per-delivery times, the
/// first node that accepted a packet, its size; first deposit of any queued
/// packet and, for a receipt, the packet it acknowledges (`ref`).
const SCHEMA_V3_CHANGES: &str = "
ALTER TABLE deliveries ADD COLUMN sealed_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE deliveries ADD COLUMN deposited_at INTEGER;   -- first node acceptance
ALTER TABLE deliveries ADD COLUMN node TEXT;              -- short id of that first node
ALTER TABLE deliveries ADD COLUMN size INTEGER;           -- packet bytes
ALTER TABLE deliveries ADD COLUMN acked_at INTEGER;
ALTER TABLE deliveries ADD COLUMN expired_at INTEGER;     -- set when it expired before any deposit
ALTER TABLE outbox ADD COLUMN deposited_at INTEGER;       -- first node acceptance, any kind
ALTER TABLE outbox ADD COLUMN ref BLOB;                   -- for an ack: the acked packet id
ALTER TABLE outbox ADD COLUMN deposit_tried_at INTEGER;   -- first deposit request sent
CREATE TABLE IF NOT EXISTS deleted_messages (
    message_id BLOB PRIMARY KEY NOT NULL,
    at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS messages_delivery ON messages(contact_fp, direction, status, at);
CREATE INDEX IF NOT EXISTS outbox_waiting ON outbox(deposited_at, expires_at);
";

/// `outbox.deposit_tried_at` for a database migrated to v3 before the
/// column joined `SCHEMA_V3_CHANGES` (development builds only).
pub const OUTBOX_ADD_DEPOSIT_TRIED_AT: &str =
    "ALTER TABLE outbox ADD COLUMN deposit_tried_at INTEGER;";

/// `inbound.contact_fp`, added to v4 before its release: the conversation
/// (or my own fingerprint, for a sync) of the received packet, so that the
/// acks of a removed contact's packets with no message row (reactions,
/// content set aside) can be found. Rows written before it stay NULL.
pub const INBOUND_ADD_CONTACT_FP: &str = "ALTER TABLE inbound ADD COLUMN contact_fp BLOB;";

/// `reaction_sends.superseded`, added to v4 before its release: the row of
/// a packet that a newer send on the same target replaced, kept only while
/// the packet is queued so that the Pending screen still counts it as a
/// reaction. It has no delivery and no state.
pub const REACTION_SENDS_ADD_SUPERSEDED: &str =
    "ALTER TABLE reaction_sends ADD COLUMN superseded INTEGER NOT NULL DEFAULT 0;";

/// The index of `reaction_sends` by target and conversation, added to v4
/// before its release: the rows live as long as their target, and the
/// current send toward the contact is looked up per message. Idempotent.
pub const REACTION_SENDS_TARGET_INDEX: &str = "CREATE INDEX IF NOT EXISTS reaction_sends_target \
     ON reaction_sends(message_id, contact_fp);";

/// Backfill of v3 from the route log (`route_steps`, `RouteStep` as stored:
/// Sealed 0, Deposited 1, AckVerified 4, OwnCopy 5), in the order of §5.3:
/// 1. `sealed_at`: the `Sealed` or `OwnCopy` step, else the message's
///    `at`, else 0;
/// 2. `deposited_at`, `node`: the first `Deposited` step;
/// 3. `size`: the `Sealed` step;
/// 4. `acked_at`: the `AckVerified` step, else `sealed_at` for a delivery
///    stored as delivered (3);
/// 5. `outbox.deposited_at`: that of the packet's delivery;
/// 6. a delivery stored as sent (1) whose packet is still queued without a
///    known deposit goes back to pending (0); one that left the queue
///    without a trace keeps 1;
/// 7. every outgoing message with a delivery to the contact is recomputed
///    (rule of `core::delivery::recompute_message_status`).
///
/// Messages older than the log (30 days) have no route left: their
/// deliveries keep their status.
const SCHEMA_V3_BACKFILL: &str = "
UPDATE deliveries SET sealed_at = coalesce(
    (SELECT min(r.at) FROM route_steps r
     WHERE r.packet_id = deliveries.packet_id AND r.step IN (0, 5)),
    (SELECT m.at FROM messages m WHERE m.message_id = deliveries.message_id),
    0);
UPDATE deliveries SET
    deposited_at = (SELECT min(r.at) FROM route_steps r
                    WHERE r.packet_id = deliveries.packet_id AND r.step = 1),
    node = (SELECT r.node FROM route_steps r
            WHERE r.packet_id = deliveries.packet_id AND r.step = 1
            ORDER BY r.at, r.rowid LIMIT 1);
UPDATE deliveries SET size = (SELECT r.size FROM route_steps r
                              WHERE r.packet_id = deliveries.packet_id AND r.step = 0
                              ORDER BY r.at, r.rowid LIMIT 1);
UPDATE deliveries SET acked_at = coalesce(
    (SELECT min(r.at) FROM route_steps r
     WHERE r.packet_id = deliveries.packet_id AND r.step = 4),
    CASE WHEN status = 3 THEN sealed_at END);
UPDATE outbox SET deposited_at = (SELECT d.deposited_at FROM deliveries d
                                  WHERE d.packet_id = outbox.packet_id);
UPDATE deliveries SET status = 0
WHERE status = 1 AND deposited_at IS NULL
  AND packet_id IN (SELECT packet_id FROM outbox);
UPDATE messages SET status = (
    SELECT CASE
        WHEN sum(d.status = 3) > 0 THEN 3
        WHEN sum(d.status = 1) > 0 THEN 1
        WHEN sum(d.status = 0) > 0 THEN 0
        ELSE 5 END
    FROM deliveries d WHERE d.message_id = messages.message_id AND d.own = 0)
WHERE direction = 0
  AND EXISTS (SELECT 1 FROM deliveries d WHERE d.message_id = messages.message_id AND d.own = 0);
";

/// Migrates a v2 database to v3 in a single transaction: schema changes,
/// backfill, then `schema_version` set to 3. Needs the v2 additions applied
/// at open (`deliveries.own`, `route_steps`).
pub fn migrate_v2_to_v3(conn: &Connection) -> rusqlite::Result<()> {
    migrate_v2_to_v3_hooked(conn, |_| Ok(()))
}

/// [`migrate_v2_to_v3`] with `mid_way` run between the schema changes and
/// the backfill: an error there rolls everything back (tests).
pub(crate) fn migrate_v2_to_v3_hooked(
    conn: &Connection,
    mid_way: impl FnOnce(&Connection) -> rusqlite::Result<()>,
) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA_V3_CHANGES)?;
    mid_way(&tx)?;
    tx.execute_batch(SCHEMA_V3_BACKFILL)?;
    set_version(&tx, 3)?;
    tx.commit()
}

/// Columns v4 adds to `messages`, with their definitions.
const V4_MESSAGE_COLUMNS: [(&str, &str); 4] = [
    ("wire_id", "BLOB"),
    ("reply_to", "BLOB"),
    ("reply_ref", "BLOB"),
    ("placeholder", "INTEGER NOT NULL DEFAULT 0"),
];

/// Schema v4 (replies and reactions): the tables.
const SCHEMA_V4_TABLES: &str = "
CREATE TABLE IF NOT EXISTS reactions (
    message_id BLOB NOT NULL, reactor BLOB NOT NULL, contact_fp BLOB NOT NULL,
    emojis TEXT NOT NULL, clock INTEGER NOT NULL, tie BLOB NOT NULL,
    first_seen INTEGER NOT NULL, first_tie BLOB NOT NULL,
    PRIMARY KEY (message_id, reactor));
CREATE INDEX IF NOT EXISTS reactions_contact ON reactions(contact_fp);
CREATE TABLE IF NOT EXISTS reaction_sends (
    packet_id BLOB PRIMARY KEY NOT NULL, message_id BLOB NOT NULL,
    contact_fp BLOB NOT NULL, own INTEGER NOT NULL, expired INTEGER NOT NULL DEFAULT 0,
    superseded INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS reaction_sends_target ON reaction_sends(message_id, contact_fp);
";

/// Migrates a v3 database to v4 in a single transaction (DDL only): the new
/// columns of `messages` (each added only if missing, so a development
/// database that already has some is not refused), the reaction tables,
/// then `schema_version` set to 4.
pub fn migrate_v3_to_v4(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    add_missing_columns(&tx, "messages", &V4_MESSAGE_COLUMNS)?;
    tx.execute_batch(SCHEMA_V4_TABLES)?;
    set_version(&tx, 4)?;
    tx.commit()
}

/// Columns v5 adds to `messages` (ephemeral messages), with their
/// definitions. `ttl_secs` and `expire_at` are NULL for a message that is
/// not ephemeral; `seen_at` is the first time one of my devices showed it.
const V5_MESSAGE_COLUMNS: [(&str, &str); 3] = [
    ("ttl_secs", "INTEGER"),
    ("seen_at", "INTEGER"),
    ("expire_at", "INTEGER"),
];

/// Schema v5 (ephemeral messages): a "seen" from another of my devices for
/// a message not arrived yet (`pending_seen`), and the index the expiry
/// walks.
const SCHEMA_V5_TABLES: &str = "
CREATE TABLE IF NOT EXISTS pending_seen (
    message_id BLOB PRIMARY KEY NOT NULL,
    contact_fp BLOB NOT NULL,
    seen_at INTEGER NOT NULL,
    received_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS pending_seen_contact ON pending_seen(contact_fp);
CREATE INDEX IF NOT EXISTS messages_expire ON messages(expire_at) WHERE expire_at IS NOT NULL;
";

/// Migrates a v4 database to v5 in a single transaction (DDL only): the new
/// columns of `messages`, each added only if missing, the `pending_seen`
/// table and the indexes, then `schema_version` set to 5.
pub fn migrate_v4_to_v5(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    add_missing_columns(&tx, "messages", &V5_MESSAGE_COLUMNS)?;
    tx.execute_batch(SCHEMA_V5_TABLES)?;
    set_version(&tx, 5)?;
    tx.commit()
}

/// Schema v6 (contact requests): the requests received from unknown
/// senders, the first packets held until the request is accepted
/// (`pending_initials`, `fp` NULL = queue of unknown senders; `session_id`:
/// the session the packet opens), the refusals,
/// the invites I sent (kept when the contact is removed) and the packets of
/// those invites.
const SCHEMA_V6_TABLES: &str = "
CREATE TABLE IF NOT EXISTS contact_requests (
    fp BLOB PRIMARY KEY NOT NULL, card BLOB NOT NULL, display_name TEXT NOT NULL,
    first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL,
    invite_count INTEGER NOT NULL, hidden INTEGER NOT NULL DEFAULT 0,
    unseen INTEGER NOT NULL DEFAULT 0, last_notified INTEGER);
CREATE TABLE IF NOT EXISTS pending_initials (
    packet_id BLOB PRIMARY KEY NOT NULL, ik BLOB NOT NULL, fp BLOB,
    session_id BLOB NOT NULL, message_id BLOB, bytes BLOB NOT NULL,
    received_at INTEGER NOT NULL, invite INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS pending_initials_ik ON pending_initials(ik);
CREATE INDEX IF NOT EXISTS pending_initials_fp ON pending_initials(fp);
CREATE TABLE IF NOT EXISTS refused_requests (
    fp BLOB PRIMARY KEY NOT NULL, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS invites (
    fp BLOB PRIMARY KEY NOT NULL, at INTEGER NOT NULL, accepted_at INTEGER);
CREATE TABLE IF NOT EXISTS invite_packets (
    packet_id BLOB PRIMARY KEY NOT NULL, fp BLOB NOT NULL);
";

/// Migrates a v5 database to v6 in a single transaction (DDL only): the
/// contact request tables, then `schema_version` set to 6.
pub fn migrate_v5_to_v6(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA_V6_TABLES)?;
    set_version(&tx, 6)?;
    tx.commit()
}

/// Schema v7 (contact avatars): the picture I gave a contact, at most one
/// per fingerprint. `kind`: 0 emoji (`data` is its UTF-8 text), 1 JPEG
/// photo. Replaced by v8 (a register synchronized between my devices); a
/// fresh database still goes through it, then through v8.
const SCHEMA_V7_TABLES: &str = "
CREATE TABLE IF NOT EXISTS contact_avatars (
    fp BLOB PRIMARY KEY NOT NULL,
    kind INTEGER NOT NULL,
    data BLOB NOT NULL
);
";

/// Migrates a v6 database to v7 in a single transaction (DDL only): the
/// `contact_avatars` table, then `schema_version` set to 7.
pub fn migrate_v6_to_v7(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA_V7_TABLES)?;
    set_version(&tx, 7)?;
    tx.commit()
}

/// Schema v8 (synchronized contact avatars): each avatar is a register
/// with the date `at` of its last change (`SyncOp::Avatar`, last writer
/// wins). A cleared avatar is a tombstone: `kind` and `data` NULL, `at`
/// kept, so that an older value arriving later does not come back. Erased
/// with the contact (`delete_contact`).
const SCHEMA_V8_AVATARS: &str = "
CREATE TABLE contact_avatars_v8 (
    fp BLOB PRIMARY KEY NOT NULL,
    kind INTEGER,
    data BLOB,
    at INTEGER NOT NULL DEFAULT 0
);
INSERT INTO contact_avatars_v8(fp, kind, data, at)
    SELECT fp, kind, data, 0 FROM contact_avatars;
DROP TABLE contact_avatars;
ALTER TABLE contact_avatars_v8 RENAME TO contact_avatars;
";

/// Migrates a v7 database to v8 in a single transaction: `contact_avatars`
/// recreated with nullable `kind` and `data` and an `at` column (SQLite
/// cannot drop a NOT NULL in place), its rows copied with `at` 0, then
/// `schema_version` set to 8. A table that already has `at` is kept as is:
/// a replay never resets the dates.
pub fn migrate_v7_to_v8(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let has_at: bool = tx.query_row(
        "SELECT count(*) > 0 FROM pragma_table_info('contact_avatars') WHERE name = 'at'",
        [],
        |r| r.get(0),
    )?;
    if !has_at {
        tx.execute_batch(SCHEMA_V8_AVATARS)?;
    }
    set_version(&tx, 8)?;
    tx.commit()
}

/// Column v9 adds to `messages` (GIF messages): the postcard of the
/// `MediaRef` a GIF carries, NULL for any other message.
const V9_MESSAGE_COLUMNS: [(&str, &str); 1] = [("gif", "BLOB")];

/// Migrates a v8 database to v9 in a single transaction (DDL only): the
/// `gif` column of `messages`, added only if missing, then
/// `schema_version` set to 9.
pub fn migrate_v8_to_v9(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    add_missing_columns(&tx, "messages", &V9_MESSAGE_COLUMNS)?;
    set_version(&tx, 9)?;
    tx.commit()
}

/// Tables of v10 (rescue path and contacts backup): the rescue certificate
/// of each contact, the last rescue sent to each contact, the rescue
/// packets and the messages they carry, the rescued messages held until
/// their contact is added back, and the restore invitations due.
const SCHEMA_V10_TABLES: &str = "
CREATE TABLE IF NOT EXISTS contact_rescue (
    fp BLOB PRIMARY KEY NOT NULL, cert BLOB NOT NULL, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS rescue_sends (
    fp BLOB PRIMARY KEY NOT NULL, at INTEGER NOT NULL,
    unanswered INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS rescue_packets (
    packet_id BLOB PRIMARY KEY NOT NULL, fp BLOB NOT NULL,
    sent_at INTEGER NOT NULL, status INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS rescue_packet_messages (
    packet_id BLOB NOT NULL, message_id BLOB NOT NULL,
    PRIMARY KEY (packet_id, message_id));
CREATE TABLE IF NOT EXISTS rescue_held (
    message_id BLOB PRIMARY KEY NOT NULL, fp BLOB NOT NULL,
    sent_at INTEGER NOT NULL, body BLOB NOT NULL,
    received_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS restore_invites (
    fp BLOB PRIMARY KEY NOT NULL, due_at INTEGER NOT NULL);
";

/// Columns v10 adds to `messages`: when the message was last covered by a
/// rescue packet.
const V10_MESSAGE_COLUMNS: [(&str, &str); 1] = [("rescue_sent_at", "INTEGER")];

/// Columns v10 adds to `contacts`: whether the contact ever acknowledged
/// one of my messages.
const V10_CONTACT_COLUMNS: [(&str, &str); 1] = [("ever_acked", "INTEGER NOT NULL DEFAULT 0")];

/// Columns v10 adds to `contact_requests`: the invite came through a rescue.
const V10_REQUEST_COLUMNS: [(&str, &str); 1] = [("via_rescue", "INTEGER NOT NULL DEFAULT 0")];

/// Migrates a v9 database to v10 in a single transaction: the rescue
/// tables and columns (added only if missing), `contacts.ever_acked`
/// backfilled for every contact with a received, non-`own` delivery (the
/// existing conversations would otherwise stay uncovered until the next
/// acknowledgement), then `schema_version` set to 10. Replaying it is harmless.
pub fn migrate_v9_to_v10(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA_V10_TABLES)?;
    add_missing_columns(&tx, "messages", &V10_MESSAGE_COLUMNS)?;
    add_missing_columns(&tx, "contacts", &V10_CONTACT_COLUMNS)?;
    add_missing_columns(&tx, "contact_requests", &V10_REQUEST_COLUMNS)?;
    tx.execute(
        "UPDATE contacts SET ever_acked = 1 WHERE ever_acked = 0 AND EXISTS (\
         SELECT 1 FROM deliveries d JOIN messages m ON m.message_id = d.message_id \
         WHERE m.contact_fp = contacts.fp AND d.own = 0 AND d.status = 3)",
        [],
    )?;
    set_version(&tx, 10)?;
    tx.commit()
}

/// Column v11 adds to `messages`: the postcard of the `MediaRef` a media
/// message carries, NULL for any other message. It replaces `gif`.
const V11_MESSAGE_COLUMNS: [(&str, &str); 1] = [("media", "BLOB")];

/// A GIF reference as v9 and v10 stored it in `messages.gif`: the postcard
/// of `(provider, id, width, height)`.
type LegacyGifRef = (u8, String, u16, u16);

/// Migrates a v10 database to v11 in a single transaction: the `media`
/// column (added only if missing), filled from `gif` (each GIF becomes a
/// media of kind 1; an unreadable value becomes NULL with the row marked
/// `placeholder`, rather than failing the migration), then `gif` dropped and `schema_version` set to 11.
/// Replaying it is harmless.
pub fn migrate_v10_to_v11(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    add_missing_columns(&tx, "messages", &V11_MESSAGE_COLUMNS)?;
    let has_gif: bool = tx.query_row(
        "SELECT count(*) > 0 FROM pragma_table_info('messages') WHERE name = 'gif'",
        [],
        |r| r.get(0),
    )?;
    if has_gif {
        let rows = tx
            .prepare("SELECT id, gif FROM messages WHERE gif IS NOT NULL")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, blob) in rows {
            let media = postcard::from_bytes::<LegacyGifRef>(&blob).ok().and_then(
                |(provider, id, width, height)| {
                    postcard::to_allocvec(&MediaRef {
                        kind: MediaKind::Gif.as_u8(),
                        source: MediaSource::Provider { provider, id },
                        width,
                        height,
                    })
                    .ok()
                },
            );
            // Unreadable: a placeholder row (as for content this version
            // cannot read), never an empty text bubble.
            let placeholder = media.is_none();
            tx.execute(
                "UPDATE messages SET media = ?2, placeholder = placeholder OR ?3 WHERE id = ?1",
                params![id, media, placeholder],
            )?;
        }
        tx.execute_batch("ALTER TABLE messages DROP COLUMN gif;")?;
    }
    set_version(&tx, 11)?;
    tx.commit()
}

/// Columns of v12 in the log: each entry names its type (`kind`,
/// `TransparencyEvent::kind`) and, when a contact triggered it, that
/// contact (`contact`); `count` is how many such events it stands for
/// (spec B5: one line per contact, type and hour).
const V12_TRANSPARENCY_COLUMNS: [(&str, &str); 3] = [
    ("contact", "BLOB"),
    ("kind", "INTEGER"),
    ("count", "INTEGER NOT NULL DEFAULT 1"),
];

/// Indexes of the v12 log columns: read by type, throttled per contact.
const V12_TRANSPARENCY_INDEXES: &str = "
CREATE INDEX IF NOT EXISTS transparency_kind ON transparency(kind, at);
CREATE INDEX IF NOT EXISTS transparency_contact ON transparency(contact, kind, at);
";

/// Tables of v12 (versioned bundles, spec §5.3): for each `(contact,
/// device)`, the high mark, the `VersionedBundle` (postcard) of greatest
/// `gen` accepted (`removed_at`: the contact was deleted then; its marks
/// are kept 37 days against an older card added back); and the bundle set
/// aside because dated too far in the future, at most one per device
/// (`contact_fp` is my own fingerprint for one of my devices), to evaluate
/// again later. The held first packets and rescued
/// messages are made anew (nothing carried over): each names the device
/// that sealed it (`sealer`, spec B7), and a held first packet keeps its
/// responder state (`state`, spec §5.5) and the id of its content, read on
/// arrival (`message_id`); an invite whose card has not followed yet keeps
/// the hash it announced (`card_hash`, spec "Tailles"). A rescue copy
/// opened by its first packet keeps its responder state until its card and
/// messages follow (`rescue_copies`). A `BundleUpdate` waiting for its
/// recipient's random delay (spec §5.6) is one row per recipient device
/// (`bundle_sends`, `contact_fp` my own fingerprint for one of my devices):
/// a newer rotation replaces it, so a superseded update never leaves.
const SCHEMA_V12_TABLES: &str = "
CREATE TABLE IF NOT EXISTS contact_bundles (
    contact_fp BLOB NOT NULL,
    device_id BLOB NOT NULL,
    gen INTEGER NOT NULL,
    bundle BLOB NOT NULL /* VersionedBundle */,
    removed_at INTEGER,
    PRIMARY KEY (contact_fp, device_id)
);
CREATE TABLE IF NOT EXISTS deferred_bundles (
    contact_fp BLOB NOT NULL,
    device_id BLOB NOT NULL,
    gen INTEGER NOT NULL,
    bundle BLOB NOT NULL /* VersionedBundle */,
    received_at INTEGER NOT NULL,
    PRIMARY KEY (contact_fp, device_id)
);
DROP TABLE IF EXISTS pending_initials;
CREATE TABLE pending_initials (
    packet_id BLOB PRIMARY KEY NOT NULL, ik BLOB NOT NULL, fp BLOB,
    session_id BLOB NOT NULL, message_id BLOB NOT NULL, bytes BLOB NOT NULL,
    received_at INTEGER NOT NULL, invite INTEGER NOT NULL,
    sealer BLOB NOT NULL /* DeviceId */,
    state BLOB NOT NULL /* HeldResponder */,
    card_hash BLOB /* invite whose card has not arrived yet */);
CREATE INDEX pending_initials_ik ON pending_initials(ik);
CREATE INDEX pending_initials_fp ON pending_initials(fp);
DROP TABLE IF EXISTS rescue_held;
CREATE TABLE rescue_held (
    message_id BLOB PRIMARY KEY NOT NULL, fp BLOB NOT NULL,
    sent_at INTEGER NOT NULL, body BLOB NOT NULL,
    received_at INTEGER NOT NULL,
    sealer BLOB NOT NULL /* DeviceId */);
CREATE TABLE IF NOT EXISTS bundle_sends (
    contact_fp BLOB NOT NULL,
    device_id BLOB NOT NULL,
    gen INTEGER NOT NULL,
    not_before INTEGER NOT NULL,
    PRIMARY KEY (contact_fp, device_id)
);
CREATE TABLE IF NOT EXISTS rescue_copies (
    packet_id BLOB PRIMARY KEY NOT NULL /* the copy's first packet */,
    card_hash BLOB NOT NULL, card BLOB,
    state BLOB NOT NULL /* HeldResponder */,
    received_at INTEGER NOT NULL);
";

/// Migrates a v11 database to v12 in a single transaction (DDL only): the
/// v12 tables, then `schema_version` set to 12. No data is carried over:
/// a database written before v12 holds cards and key packets this version
/// does not read. Later v12 steps are appended before the version is set.
pub fn migrate_v11_to_v12(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA_V12_TABLES)?;
    set_version(&tx, 12)?;
    tx.commit()
}

/// Columns v12 adds to `contact_requests`: the user opened the request's
/// page (spec B8), never cleared by a packet.
const V12_REQUEST_COLUMNS: [(&str, &str); 1] = [("opened", "INTEGER NOT NULL DEFAULT 0")];

/// The v12 request columns, added after the migrations at every open if
/// missing (idempotent): a v12 database created before them gets them, no
/// request opened.
pub fn ensure_request_columns(conn: &Connection) -> rusqlite::Result<()> {
    add_missing_columns(conn, "contact_requests", &V12_REQUEST_COLUMNS)
}

/// The v12 log columns and their indexes, added at every open if missing
/// (idempotent, like `class`): a log table created before them gets them,
/// its rows of no type and about no contact.
pub fn ensure_log_columns(conn: &Connection) -> rusqlite::Result<()> {
    add_missing_columns(conn, "transparency", &V12_TRANSPARENCY_COLUMNS)?;
    conn.execute_batch(V12_TRANSPARENCY_INDEXES)
}

/// Adds each of `columns` to `table` unless it is already there.
fn add_missing_columns(
    conn: &Connection,
    table: &str,
    columns: &[(&str, &str)],
) -> rusqlite::Result<()> {
    for (name, ddl) in columns {
        let present: bool = conn.query_row(
            "SELECT count(*) > 0 FROM pragma_table_info(?1) WHERE name = ?2",
            params![table, name],
            |r| r.get(0),
        )?;
        if !present {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {name} {ddl};"))?;
        }
    }
    Ok(())
}
