//! SQL storage schema (v18: the exclusions of the moderation bulletin), created whole in a new database.
//!
//! Blank slate (anti-abuse spec §3.3): a database written by an earlier
//! version (a lower `schema_version`, or tables without a version) is
//! refused with `CoreError::IncompatibleStore`, and the app erases it and
//! starts onboarding again. Nothing is migrated.

use rusqlite::{Connection, params};

pub const SCHEMA_VERSION: u32 = 18;

/// The whole schema.
///
/// - `messages`: one row per logical message. `message_id` is unique: an
///   outgoing message carries the identifier drawn by one of my devices; a
///   received one, the identifier derived from the sender's fingerprint and
///   its envelope identifier (`MessageId::incoming`), so that a contact can
///   neither hide nor overwrite another contact's message or one of mine
///   (only a resend of its own collides). A media message carries the
///   postcard of its `MediaRef` (`media`). `ttl_secs` and `expire_at` are NULL for a message that is not
///   ephemeral; `seen_at` is the first time one of my devices showed it;
///   `rescue_sent_at`: when a rescue packet last covered it.
/// - `deliveries`: one per packet, hence per recipient device. `own` = 1: a
///   synchronisation copy for one of my devices (its acknowledgement never
///   marks the message as delivered). `deposited_at`, `node`: the first node
///   that accepted the packet; `size`: its bytes; `expired_at`: set when it
///   expired before any deposit.
/// - `inbound`: for each received packet, the message it carries and the
///   conversation (or my own fingerprint, for a sync).
/// - `outbox`: queued packets. `deposited_at`: first node acceptance, any
///   kind; `ref`: for an ack, the acked packet id; `deposit_tried_at`: first
///   deposit request sent.
/// - `contact_clock`: for each fingerprint, the date of the last operation on
///   the contact, whether it was a deletion, and the device that made it
///   (tie-breaker at equal date). Last writer wins between my devices.
/// - `contacts.verified_at`: date of the last verification change;
///   `ever_acked`: the contact acknowledged one of my messages;
///   `added_at` (v13): when the contact was first stored (kept by upserts);
///   `last_heard` (v13): when its last authenticated packet (message or
///   ack) arrived, never moved back, 0 before any.
/// - Automatic resends (v13): `messages.auto_resends` counts the automatic
///   resends of an outgoing message, `messages.auto_resent_at` dates the
///   last one, `messages.auto_stopped_at` dates the stop logged when it
///   reached the cap (once per cycle); `invites.message_id` is the identifier kept across the
///   resends of an invitation, `invites.auto_resends` and
///   `invites.auto_resent_at` count and date them likewise.
/// - `transparency`: the log. `class` (see `LogClass`); `kind`
///   (`TransparencyEvent::kind`), `contact` when a contact triggered the
///   entry, `count` the events it stands for (spec B5: one line per
///   contact, type and hour).
/// - `contact_blocks`: one register per fingerprint, kept when the contact
///   is deleted so that adding its card again does not lift the block;
///   `since` with `at` bounds the period whose messages stay dropped after
///   an unblock. Synchronized (`SyncOp::Block`).
/// - `drafts`: unsent text per contact, never synchronized nor logged.
/// - `route_steps`: route of each packet (spec block 2b §4.1); `step` is
///   `RouteStep` as stored, `node` a short node identifier, never an
///   address. Purged with the log.
/// - `reactions`, `reaction_sends` (replies and reactions); `superseded`:
///   a packet a newer send on the same target replaced.
/// - `pending_seen`: a "seen" from another of my devices for a message not
///   arrived yet.
/// - Contact requests: `contact_requests` (`via_rescue`: the invite came
///   through a rescue; `opened`: the user opened its page, spec B8),
///   `pending_initials` (first packets held until accepted, `fp` NULL for
///   unknown senders; each names the device that sealed it, `sealer`, spec
///   B7, and keeps its responder state, spec §5.5; `card_hash`: an invite
///   whose card has not followed yet), `refused_requests`, `invites`,
///   `invite_packets`; `refused_invites` (v13): the envelope identifiers
///   of the invitations held when their request was refused, so that
///   their automatic resends, dated after the refusal, stay dropped.
/// - `contact_avatars`: a register per contact synchronized between my
///   devices (`SyncOp::Avatar`); a cleared avatar is a tombstone (`kind` and
///   `data` NULL, `at` kept).
/// - Rescue path and contacts backup: `contact_rescue`, `rescue_sends`,
///   `rescue_packets`, `rescue_packet_messages`, `rescue_held` (with its
///   `sealer`), `restore_invites`, `rescue_copies` (a rescue copy opened by
///   its first packet, until its card and messages follow).
/// - Versioned bundles (spec §5.3): `contact_bundles` (per `(contact,
///   device)`, the bundle of greatest `gen` accepted; `removed_at`: the
///   contact was deleted then, its marks kept 37 days), `deferred_bundles`
///   (one set aside because dated too far in the future), `bundle_sends`
///   (a `BundleUpdate` waiting for its recipient's random delay, spec §5.6;
///   `contact_fp` is my own fingerprint for one of my devices).
/// - Attachments (v13, spec partie B): `attachments`, one per attachment
///   sent or received (`id` never reused, `AUTOINCREMENT`: a transfer
///   job recorded late for a row dropped meanwhile never lands on a newer
///   one; `direction`; `sender_fp` NULL for mine, the
///   contact's fingerprint for a received one; `wire_id` unique per
///   sender, though SQLite lets NULLs repeat: mine rely on their random
///   key), `ref` the postcard of its current `MediaRef`, `delete_key`
///   the deletion key (on the sending device only), `state`
///   (`AttachmentState`), `file` the local plaintext path (under
///   `attachments_dir`, named by the row's `LocalId`), `plain_hash` the BLAKE3 of
///   the prepared plaintext (sending device only, recorded at import and
///   checked before any re-encryption), `done` the bitmap of the
///   chunks downloaded, `requested` a download asked by the user,
///   `declined` a download the user cancelled (never started again by
///   itself),
///   `original_bytes` and `stripped` (size before compression, metadata
///   removed) for the log, `asks`/`asked_at` the "ask again" requests
///   sent, `progress_at` the last chunk accepted or received,
///   `reupload_at` the start of a re-upload, `erased_at` every holder
///   erased, `played_at` (v14, spec partie E) the first play here of a
///   voice received from a contact (never synchronized, gone with the
///   row); `message_attachments` links a message row to its attachments
///   in album order (`idx`); `attachment_holders` the nodes holding one
///   (full node id, a socket address, `done` the bitmap of the chunks they
///   accepted, `expires_at` the smallest expiry they returned,
///   `erased_at` once it took the deletion: it holds nothing any more);
///   `attachment_expected` the devices `(account, device)` expected to
///   confirm a download, `confirmed_at` once they did;
///   `attachment_asks` the asks honoured by the sender, per contact
///   (`count`, the last at `last_at`, `owed` while not answered yet).
///   `meta('attachment_reupload_day')` holds `(day, bytes)`, the re-upload
///   budget spent on a UTC day.
/// - Share queue (v15, spec partie G; `core::share_queue`):
///   `share_batches` one per `queue_attachments` call (`id` never reused,
///   `AUTOINCREMENT`: a stale batch id never lands on a newer batch);
///   `attachments.batch` names the batch of a queued attachment
///   (`AttachmentState::Queued`, its `file` the raw source), NULL
///   otherwise.
/// - Franks (v16, anti-abuse spec §4.2): `message_proofs`, one per incoming
///   message shown (`message_id` that of its `messages` row): the device
///   that sealed it, the envelope's identifier and date, the frank's salt
///   and signature, and the body as received (postcard). It goes with its
///   message (trigger `message_proofs_follow`: deleted, ephemeral erased,
///   conversation cleared). `proof_devices`: the certificate of each device
///   a proof names (postcard of its `DeviceCertificate`), kept while a
///   proof names it, so that a message stays provable after the contact
///   drops that device. `pending_initials.proof`: a held first packet's own
///   proof (`envelope::Proof`, postcard), so that a contact request keeps
///   its invitation's frank.
const SCHEMA: &str = "
CREATE TABLE meta (
    k TEXT PRIMARY KEY NOT NULL,
    v BLOB NOT NULL
);
CREATE TABLE contacts (
    fp BLOB PRIMARY KEY NOT NULL,
    card BLOB NOT NULL,
    alias TEXT NOT NULL,
    verified INTEGER NOT NULL,
    verified_at INTEGER NOT NULL DEFAULT 0,
    ever_acked INTEGER NOT NULL DEFAULT 0,
    added_at INTEGER NOT NULL DEFAULT 0,
    last_heard INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE sessions (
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
CREATE TABLE messages (
    id INTEGER PRIMARY KEY,
    message_id BLOB UNIQUE NOT NULL,
    contact_fp BLOB NOT NULL,
    direction INTEGER NOT NULL,
    body TEXT NOT NULL,
    status INTEGER NOT NULL,
    at INTEGER NOT NULL,
    wire_id BLOB,
    reply_to BLOB,
    reply_ref BLOB,
    placeholder INTEGER NOT NULL DEFAULT 0,
    ttl_secs INTEGER,
    seen_at INTEGER,
    expire_at INTEGER,
    rescue_sent_at INTEGER,
    media BLOB,
    auto_resends INTEGER NOT NULL DEFAULT 0,
    auto_resent_at INTEGER,
    auto_stopped_at INTEGER
);
CREATE INDEX messages_delivery ON messages(contact_fp, direction, status, at);
CREATE INDEX messages_expire ON messages(expire_at) WHERE expire_at IS NOT NULL;
CREATE TABLE seen (
    packet_id BLOB PRIMARY KEY NOT NULL,
    at INTEGER NOT NULL
);
CREATE TABLE outbox (
    packet_id BLOB PRIMARY KEY NOT NULL,
    bytes BLOB NOT NULL,
    kind INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    deposited_at INTEGER,
    ref BLOB,
    deposit_tried_at INTEGER
);
CREATE INDEX outbox_waiting ON outbox(deposited_at, expires_at);
CREATE TABLE transparency (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    packet_id BLOB,
    event BLOB NOT NULL,
    -- 0: regular, 1: security, 2: proof (see `LogClass`).
    class INTEGER NOT NULL DEFAULT 0,
    contact BLOB,
    kind INTEGER,
    count INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX transparency_at ON transparency(at);
CREATE INDEX transparency_class_id ON transparency(class, id);
CREATE INDEX transparency_kind ON transparency(kind, at);
CREATE INDEX transparency_contact ON transparency(contact, kind, at);
CREATE TABLE deliveries (
    message_id BLOB NOT NULL,
    packet_id BLOB UNIQUE NOT NULL,
    device BLOB NOT NULL,
    status INTEGER NOT NULL,
    own INTEGER NOT NULL DEFAULT 0,
    sealed_at INTEGER NOT NULL DEFAULT 0,
    deposited_at INTEGER,
    node TEXT,
    size INTEGER,
    acked_at INTEGER,
    expired_at INTEGER
);
CREATE INDEX deliveries_message ON deliveries(message_id);
CREATE TABLE inbound (
    packet_id BLOB PRIMARY KEY NOT NULL,
    message_id BLOB NOT NULL,
    contact_fp BLOB
);
CREATE TABLE contact_clock (
    fp BLOB PRIMARY KEY NOT NULL,
    at INTEGER NOT NULL,
    removed INTEGER NOT NULL,
    writer BLOB NOT NULL DEFAULT x'00000000000000000000000000000000'
);
CREATE TABLE contact_blocks (
    fp BLOB PRIMARY KEY NOT NULL,
    blocked INTEGER NOT NULL,
    at INTEGER NOT NULL,
    since INTEGER NOT NULL
);
CREATE TABLE drafts (
    fp BLOB PRIMARY KEY NOT NULL,
    text TEXT NOT NULL,
    at INTEGER NOT NULL
);
CREATE TABLE route_steps (
    packet_id BLOB NOT NULL,
    at INTEGER NOT NULL,
    step INTEGER NOT NULL,
    node TEXT,
    size INTEGER
);
CREATE INDEX route_steps_packet ON route_steps(packet_id);
CREATE INDEX route_steps_at ON route_steps(at);
CREATE TABLE deleted_messages (
    message_id BLOB PRIMARY KEY NOT NULL,
    at INTEGER NOT NULL
);
CREATE TABLE reactions (
    message_id BLOB NOT NULL, reactor BLOB NOT NULL, contact_fp BLOB NOT NULL,
    emojis TEXT NOT NULL, clock INTEGER NOT NULL, tie BLOB NOT NULL,
    first_seen INTEGER NOT NULL, first_tie BLOB NOT NULL,
    PRIMARY KEY (message_id, reactor));
CREATE INDEX reactions_contact ON reactions(contact_fp);
CREATE TABLE reaction_sends (
    packet_id BLOB PRIMARY KEY NOT NULL, message_id BLOB NOT NULL,
    contact_fp BLOB NOT NULL, own INTEGER NOT NULL, expired INTEGER NOT NULL DEFAULT 0,
    superseded INTEGER NOT NULL DEFAULT 0);
CREATE INDEX reaction_sends_target ON reaction_sends(message_id, contact_fp);
CREATE TABLE pending_seen (
    message_id BLOB PRIMARY KEY NOT NULL,
    contact_fp BLOB NOT NULL,
    seen_at INTEGER NOT NULL,
    received_at INTEGER NOT NULL
);
CREATE INDEX pending_seen_contact ON pending_seen(contact_fp);
CREATE TABLE contact_requests (
    fp BLOB PRIMARY KEY NOT NULL, card BLOB NOT NULL, display_name TEXT NOT NULL,
    first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL,
    invite_count INTEGER NOT NULL, hidden INTEGER NOT NULL DEFAULT 0,
    unseen INTEGER NOT NULL DEFAULT 0, last_notified INTEGER,
    via_rescue INTEGER NOT NULL DEFAULT 0, opened INTEGER NOT NULL DEFAULT 0);
CREATE TABLE pending_initials (
    packet_id BLOB PRIMARY KEY NOT NULL, ik BLOB NOT NULL, fp BLOB,
    session_id BLOB NOT NULL, message_id BLOB NOT NULL, bytes BLOB NOT NULL,
    received_at INTEGER NOT NULL, invite INTEGER NOT NULL,
    sealer BLOB NOT NULL /* DeviceId */,
    state BLOB NOT NULL /* HeldResponder */,
    card_hash BLOB /* invite whose card has not arrived yet */,
    proof BLOB /* envelope::Proof */);
CREATE INDEX pending_initials_ik ON pending_initials(ik);
CREATE INDEX pending_initials_fp ON pending_initials(fp);
CREATE TABLE refused_requests (
    fp BLOB PRIMARY KEY NOT NULL, at INTEGER NOT NULL);
CREATE TABLE refused_invites (
    fp BLOB NOT NULL, message_id BLOB NOT NULL, at INTEGER NOT NULL,
    PRIMARY KEY (fp, message_id));
CREATE TABLE invites (
    fp BLOB PRIMARY KEY NOT NULL, at INTEGER NOT NULL, accepted_at INTEGER,
    message_id BLOB,
    auto_resends INTEGER NOT NULL DEFAULT 0,
    auto_resent_at INTEGER);
CREATE TABLE invite_packets (
    packet_id BLOB PRIMARY KEY NOT NULL, fp BLOB NOT NULL);
CREATE TABLE contact_avatars (
    fp BLOB PRIMARY KEY NOT NULL,
    kind INTEGER,
    data BLOB,
    at INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE contact_rescue (
    fp BLOB PRIMARY KEY NOT NULL, cert BLOB NOT NULL, at INTEGER NOT NULL);
CREATE TABLE rescue_sends (
    fp BLOB PRIMARY KEY NOT NULL, at INTEGER NOT NULL,
    unanswered INTEGER NOT NULL);
CREATE TABLE rescue_packets (
    packet_id BLOB PRIMARY KEY NOT NULL, fp BLOB NOT NULL,
    sent_at INTEGER NOT NULL, status INTEGER NOT NULL);
CREATE TABLE rescue_packet_messages (
    packet_id BLOB NOT NULL, message_id BLOB NOT NULL,
    PRIMARY KEY (packet_id, message_id));
CREATE TABLE rescue_held (
    message_id BLOB PRIMARY KEY NOT NULL, fp BLOB NOT NULL,
    sent_at INTEGER NOT NULL, body BLOB NOT NULL,
    received_at INTEGER NOT NULL,
    sealer BLOB NOT NULL /* DeviceId */);
CREATE TABLE restore_invites (
    fp BLOB PRIMARY KEY NOT NULL, due_at INTEGER NOT NULL);
CREATE TABLE rescue_copies (
    packet_id BLOB PRIMARY KEY NOT NULL /* the copy's first packet */,
    card_hash BLOB NOT NULL, card BLOB,
    state BLOB NOT NULL /* HeldResponder */,
    received_at INTEGER NOT NULL);
CREATE TABLE contact_bundles (
    contact_fp BLOB NOT NULL,
    device_id BLOB NOT NULL,
    gen INTEGER NOT NULL,
    bundle BLOB NOT NULL /* VersionedBundle */,
    removed_at INTEGER,
    PRIMARY KEY (contact_fp, device_id)
);
CREATE TABLE deferred_bundles (
    contact_fp BLOB NOT NULL,
    device_id BLOB NOT NULL,
    gen INTEGER NOT NULL,
    bundle BLOB NOT NULL /* VersionedBundle */,
    received_at INTEGER NOT NULL,
    PRIMARY KEY (contact_fp, device_id)
);
CREATE TABLE bundle_sends (
    contact_fp BLOB NOT NULL,
    device_id BLOB NOT NULL,
    gen INTEGER NOT NULL,
    not_before INTEGER NOT NULL,
    PRIMARY KEY (contact_fp, device_id)
);
CREATE TABLE attachments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    wire_id BLOB NOT NULL,
    direction INTEGER NOT NULL,
    sender_fp BLOB,
    ref BLOB NOT NULL /* MediaRef */,
    delete_key BLOB,
    state INTEGER NOT NULL,
    file TEXT,
    plain_hash BLOB,
    done BLOB,
    requested INTEGER NOT NULL DEFAULT 0,
    declined INTEGER NOT NULL DEFAULT 0,
    original_bytes INTEGER,
    stripped INTEGER NOT NULL DEFAULT 0,
    asks INTEGER NOT NULL DEFAULT 0,
    asked_at INTEGER,
    progress_at INTEGER,
    reupload_at INTEGER,
    erased_at INTEGER,
    played_at INTEGER,
    created_at INTEGER NOT NULL,
    batch INTEGER,
    UNIQUE (direction, sender_fp, wire_id)
);
CREATE INDEX attachments_batch ON attachments(batch) WHERE batch IS NOT NULL;
CREATE TABLE message_attachments (
    message_row INTEGER NOT NULL,
    idx INTEGER NOT NULL,
    attachment INTEGER NOT NULL,
    PRIMARY KEY (message_row, idx)
);
CREATE INDEX message_attachments_attachment ON message_attachments(attachment);
CREATE TABLE attachment_holders (
    attachment INTEGER NOT NULL,
    node BLOB NOT NULL,
    addr BLOB NOT NULL,
    done BLOB NOT NULL,
    expires_at INTEGER,
    erased_at INTEGER,
    PRIMARY KEY (attachment, node)
);
CREATE TABLE attachment_expected (
    attachment INTEGER NOT NULL,
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    confirmed_at INTEGER,
    PRIMARY KEY (attachment, device)
);
CREATE TABLE attachment_asks (
    attachment INTEGER NOT NULL,
    contact BLOB NOT NULL,
    count INTEGER NOT NULL,
    last_at INTEGER NOT NULL,
    owed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (attachment, contact)
);
";

/// The share queue (v15).
const SHARE_QUEUE: &str = "
CREATE TABLE share_batches (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at INTEGER NOT NULL
);
";

/// The proofs of received messages (v16, anti-abuse spec §4.2).
const PROOFS: &str = "
CREATE TABLE message_proofs (
    message_id BLOB PRIMARY KEY NOT NULL,
    device_id BLOB NOT NULL,
    envelope_id BLOB NOT NULL,
    sent_at INTEGER NOT NULL,
    salt BLOB NOT NULL,
    sig BLOB NOT NULL,
    body BLOB NOT NULL
);
CREATE INDEX message_proofs_device ON message_proofs(device_id);
CREATE TABLE proof_devices (
    device_id BLOB PRIMARY KEY NOT NULL,
    certificate BLOB NOT NULL
);
CREATE TRIGGER message_proofs_follow AFTER DELETE ON messages BEGIN
    DELETE FROM message_proofs WHERE message_id = OLD.message_id;
END;
CREATE TRIGGER proof_devices_follow AFTER DELETE ON message_proofs
WHEN NOT EXISTS (SELECT 1 FROM message_proofs WHERE device_id = OLD.device_id)
BEGIN
    DELETE FROM proof_devices WHERE device_id = OLD.device_id;
END;
";

/// The exclusions of the last accepted moderation bulletin (v18,
/// anti-abuse spec §6.6): the entry (`exclusion_entry` of a fingerprint)
/// and the day it was decided. Replaced whole by each bulletin.
const EXCLUSIONS: &str = "
CREATE TABLE exclusions (
    entry BLOB PRIMARY KEY NOT NULL,
    since TEXT NOT NULL
) WITHOUT ROWID;
";

/// Creates the whole schema in an empty database and sets its
/// `schema_version`. The caller holds the transaction (`Store::open`:
/// `BEGIN IMMEDIATE`, emptiness checked inside).
pub fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)?;
    conn.execute_batch(SHARE_QUEUE)?;
    conn.execute_batch(PROOFS)?;
    conn.execute_batch(EXCLUSIONS)?;
    let version = postcard::to_allocvec(&SCHEMA_VERSION).unwrap_or_default();
    conn.execute(
        "INSERT INTO meta(k, v) VALUES ('schema_version', ?1)",
        params![version],
    )?;
    Ok(())
}
