//! Encrypted SQLCipher storage.
//!
//! Shared typed methods: they are defined once in the
//! [`Queries`] trait (default methods on top of a `&Connection`), which
//! [`Store`] (plain call) and [`Tx`] (inside [`Store::transaction`]) implement.
//! The trait must be imported (`use barking_core::store::Queries`).
//! Any `Err` returned by the `transaction` closure rolls back all
//! writes.

mod schema;

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::content::MessageRef;
use crate::identity::RescueCert;
use crate::identity::device::DeviceId;
use crate::identity::root::Fingerprint;
use crate::media::MediaRef;
use crate::packet::{Kind, Packet, PacketId};
use crate::{CoreError, Result};

/// State of a delivery (`deliveries.status`) or of a message
/// (`messages.status`). The stored values are those of v2 (`Queued`,
/// `Sent`, `Delivered`, `Failed`): only the names changed in v3.
///
/// An outgoing message takes the best state of its deliveries to the
/// contact's devices (`own = 0`), see `core::delivery::recompute_message_status`;
/// a copy for one of my devices never makes it `Received`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageStatus {
    /// Delivery: queued, no node accepted it yet. Message: no delivery
    /// accepted, at least one pending.
    Pending = 0,
    /// Delivery: a node accepted it. Message: at least one delivery
    /// accepted, none received.
    OnNetwork = 1,
    /// Delivery: its acknowledgement is verified. Message: at least one
    /// delivery received. Also the state of every received message.
    Received = 3,
    /// Message: no delivery received and a rescue packet carrying it is
    /// pending or on the network. Never the state of a delivery or of a
    /// rescue packet (those are `Pending`, `OnNetwork`, `Received` or
    /// `NotDelivered`).
    Rescued = 4,
    /// Delivery: expired without a deposit, or deposited then expired
    /// without an acknowledgement (confirmed). Message: all deliveries so.
    NotDelivered = 5,
    /// Message: its attachments are uploading (spec partie B), nothing
    /// sealed yet; sealed once every chunk sits on `MIN_HOLDERS` nodes.
    /// Never the state of a delivery. Not retried (`NothingToRetry`).
    Uploading = 6,
}

impl MessageStatus {
    fn from_i64(v: i64) -> Result<Self> {
        match v {
            0 => Ok(Self::Pending),
            1 => Ok(Self::OnNetwork),
            3 => Ok(Self::Received),
            4 => Ok(Self::Rescued),
            5 => Ok(Self::NotDelivered),
            6 => Ok(Self::Uploading),
            _ => Err(CoreError::Store("unknown status".into())),
        }
    }
}

/// State of an attachment (`attachments.state`, spec partie B). The
/// sending device's states are below 10, a receiving device's from 10.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentState {
    /// Chunks going to the holders; the message waits (`Uploading`).
    Uploading = 0,
    /// Every chunk on `MIN_HOLDERS` holders: the message is sealed (the
    /// third holder may still be filling).
    Uploaded = 1,
    /// Uploading again before an automatic resend or an answered ask.
    Reuploading = 2,
    /// No chunk accepted for `UPLOAD_GIVE_UP_SECS`: waits for a manual
    /// retry.
    UploadFailed = 3,
    /// Mine, shared from the extension, its raw source not prepared yet
    /// (`core::share_queue`): never uploaded, given up, swept nor resent.
    Queued = 4,
    /// Reference received, nothing downloaded.
    Announced = 10,
    Downloading = 11,
    /// Whole file downloaded and authenticated.
    Downloaded = 12,
    /// Every holder failed for a chunk: "Réessayer".
    DownloadFailed = 13,
    /// Every holder answered `NotFound` past the reference's expiry.
    Expired = 14,
    /// No holder in the reference, or a device linked after the send or a
    /// history import: never downloaded. Mine (`Direction::Out`): an item
    /// of a share the app could not prepare (`core::share_queue`), withheld
    /// from its message.
    Unavailable = 15,
}

impl AttachmentState {
    pub fn from_i64(v: i64) -> Result<Self> {
        match v {
            0 => Ok(Self::Uploading),
            1 => Ok(Self::Uploaded),
            2 => Ok(Self::Reuploading),
            3 => Ok(Self::UploadFailed),
            4 => Ok(Self::Queued),
            10 => Ok(Self::Announced),
            11 => Ok(Self::Downloading),
            12 => Ok(Self::Downloaded),
            13 => Ok(Self::DownloadFailed),
            14 => Ok(Self::Expired),
            15 => Ok(Self::Unavailable),
            _ => Err(CoreError::Store("unknown attachment state".into())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Out = 0,
    In = 1,
}

impl Direction {
    fn from_i64(v: i64) -> Result<Self> {
        match v {
            0 => Ok(Self::Out),
            1 => Ok(Self::In),
            _ => Err(CoreError::Store("unknown direction".into())),
        }
    }
}

/// What a `contact_avatars` row holds: fixed values, stored as is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarKind {
    /// `data` is the emoji's UTF-8 text.
    Emoji = 0,
    /// `data` is a JPEG file.
    Photo = 1,
}

impl AvatarKind {
    fn from_i64(v: i64) -> Result<Self> {
        match v {
            0 => Ok(Self::Emoji),
            1 => Ok(Self::Photo),
            _ => Err(CoreError::Store("unknown avatar kind".into())),
        }
    }
}

/// Avatar register of a contact (`contact_avatars`): the date of its last
/// change and its value, `None` once cleared (a tombstone).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvatarRegister {
    pub at: u64,
    pub value: Option<(AvatarKind, Vec<u8>)>,
}

/// Stored contact: `card` is the postcard of `ContactCard` (opaque here).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactRow {
    pub fp: Fingerprint,
    pub card: Vec<u8>,
    pub alias: String,
    pub verified: bool,
}

/// Block register of a contact (`contact_blocks`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockState {
    pub blocked: bool,
    /// Date of the last change (0: never changed).
    pub at: u64,
    /// Start of the last block (0: never blocked).
    pub since: u64,
}

impl BlockState {
    /// Is a message dated `sent_at` dropped? Every message while blocked;
    /// after an unblock, those dated within the last blocked period,
    /// which this device may fetch only now (it stopped watching the
    /// contact's mailboxes).
    pub fn drops(&self, sent_at: u64) -> bool {
        self.blocked || (self.since != 0 && self.since <= sent_at && sent_at < self.at)
    }
}

/// Last known operation on a contact (last writer wins between
/// my devices). The order is `(at, removed, writer)`: at equal date, a
/// deletion wins, then the device with the greatest identifier, so
/// that all my devices decide the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactClock {
    pub at: u64,
    pub removed: bool,
    /// Device that performed the operation (zero: unknown, earlier database).
    pub writer: DeviceId,
}

impl ContactClock {
    /// Comparison key: `(at, removed, writer)`.
    pub fn key(&self) -> (u64, bool, [u8; 16]) {
        (self.at, self.removed, self.writer.0)
    }

    /// `true` if `self` strictly wins over `other` (absent: always).
    pub fn newer_than(&self, other: Option<&ContactClock>) -> bool {
        other.is_none_or(|o| self.key() > o.key())
    }
}

/// Stored session. `state` is the postcard of `RatchetState` and
/// `pending_initial` that of `InitialMessage`; Core (de)serializes them.
/// Does not derive `Debug`: contains secrets.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub contact_device: DeviceId,
    pub contact_fp: Fingerprint,
    pub session_id: [u8; 16],
    pub state: Vec<u8>,
    pub mailbox_secret: [u8; 32],
    pub ad: Vec<u8>,
    pub pending_initial: Option<Vec<u8>>,
    pub last_rx: u64,
    pub created_at: u64,
}

impl fmt::Debug for SessionRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionRow")
            .field("contact_device", &self.contact_device)
            .field("contact_fp", &self.contact_fp)
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl Drop for SessionRow {
    fn drop(&mut self) {
        self.state.zeroize();
        self.mailbox_secret.zeroize();
        self.ad.zeroize();
        if let Some(p) = self.pending_initial.as_mut() {
            p.zeroize();
        }
    }
}

/// Logical identifier of a message (16 bytes), common to all the packets
/// (one per recipient device) that carry it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct MessageId(pub [u8; 16]);

impl MessageId {
    /// Stored identifier of a message received from `sender` with envelope
    /// identifier `envelope_id` (chosen by the sender): see
    /// `schema::SCHEMA`. Two packets of the same message (resend) have
    /// the same stored identifier; two senders, never.
    #[must_use]
    pub fn incoming(sender: &Fingerprint, envelope_id: &[u8; 16]) -> MessageId {
        let mut material = [0u8; 48];
        material[..32].copy_from_slice(&sender.0);
        material[32..].copy_from_slice(envelope_id);
        let full = blake3::derive_key(crate::crypto::labels::MESSAGE_ID_IN, &material);
        let mut id = [0u8; 16];
        id.copy_from_slice(&full[..16]);
        MessageId(id)
    }
}

impl fmt::Debug for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MessageId({})",
            data_encoding::HEXLOWER.encode(&self.0[..4])
        )
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct MessageRow {
    pub id: i64,
    pub contact_fp: Fingerprint,
    pub direction: Direction,
    pub body: String,
    pub status: MessageStatus,
    pub at: u64,
    pub message_id: MessageId,
    /// Raw envelope identifier of a received message (what a reply or a
    /// reaction of the other side refers to).
    pub wire_id: Option<[u8; 16]>,
    /// Stored identifier of the message this one replies to.
    pub reply_to: Option<MessageId>,
    /// The reference a reply carries, sent or received: the original's
    /// author stays derivable after the original is deleted.
    pub reply_ref: Option<MessageRef>,
    /// Stands for content this version cannot read ("needs a newer version").
    pub placeholder: bool,
    /// Delay after which an ephemeral message is erased once seen; `None`
    /// for a message that is not ephemeral.
    pub ttl_secs: Option<u32>,
    /// When one of my devices first showed this ephemeral message.
    pub seen_at: Option<u64>,
    /// When this ephemeral message is erased from this device.
    pub expire_at: Option<u64>,
    /// The media this message is (its `body` is then empty); `None` for a
    /// text.
    pub media: Option<MediaRef>,
}

/// A message row to insert (`Queries::insert_message_row`). Its body is
/// plaintext, wiped when the value is dropped.
#[derive(Clone)]
pub struct MessageInsert {
    pub contact_fp: Fingerprint,
    pub direction: Direction,
    pub body: String,
    pub status: MessageStatus,
    pub at: u64,
    pub message_id: MessageId,
    pub wire_id: Option<[u8; 16]>,
    pub reply_to: Option<MessageId>,
    pub reply_ref: Option<MessageRef>,
    pub placeholder: bool,
    pub ttl_secs: Option<u32>,
    pub seen_at: Option<u64>,
    pub expire_at: Option<u64>,
    pub media: Option<MediaRef>,
}

impl Drop for MessageInsert {
    fn drop(&mut self) {
        self.body.zeroize();
    }
}

impl zeroize::ZeroizeOnDrop for MessageInsert {}

/// One reactor's set of emoji on a message (`reactions` table): a
/// last-writer-wins register per `(message_id, reactor)`, keyed
/// `(clock, tie)`.
#[derive(Clone, PartialEq, Eq)]
pub struct ReactionRow {
    /// Stored identifier of the target message.
    pub message_id: MessageId,
    /// The contact's fingerprint, or `core::ME_REACTOR` for my devices.
    pub reactor: [u8; 32],
    /// The conversation.
    pub contact_fp: Fingerprint,
    pub emojis: Vec<String>,
    /// `sent_at` of the envelope that carried the set.
    pub clock: u64,
    /// Envelope identifier of that packet: breaks a tie on `clock`.
    pub tie: [u8; 16],
    /// `(clock, tie)` of the write that created the row, kept when it is
    /// replaced: the chips keep their place, the same on every side.
    pub first_seen: u64,
    pub first_tie: [u8; 16],
}

impl fmt::Debug for ReactionRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The emoji are content: only their number.
        f.debug_struct("ReactionRow")
            .field("message_id", &self.message_id)
            .field("contact_fp", &self.contact_fp)
            .field("emojis", &format_args!("<{} emoji>", self.emojis.len()))
            .field("clock", &self.clock)
            .field("first_seen", &self.first_seen)
            .finish_non_exhaustive()
    }
}

/// `reactions.emojis`: the set joined by `'\n'` (no valid emoji contains one).
fn join_emojis(emojis: &[String]) -> String {
    emojis.join("\n")
}

fn split_emojis(stored: &str) -> Vec<String> {
    if stored.is_empty() {
        Vec::new()
    } else {
        stored.split('\n').map(str::to_owned).collect()
    }
}

type ReactionRaw = (
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    String,
    i64,
    Vec<u8>,
    i64,
    Vec<u8>,
);

const REACTION_COLUMNS: &str =
    "message_id, reactor, contact_fp, emojis, clock, tie, first_seen, first_tie";

fn reaction_raw(r: &rusqlite::Row<'_>) -> rusqlite::Result<ReactionRaw> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
    ))
}

fn reaction_from_raw(raw: ReactionRaw) -> Result<ReactionRow> {
    let (message_id, reactor, contact_fp, emojis, clock, tie, first_seen, first_tie) = raw;
    Ok(ReactionRow {
        message_id: MessageId(arr(message_id)?),
        reactor: arr(reactor)?,
        contact_fp: Fingerprint(arr(contact_fp)?),
        emojis: split_emojis(&emojis),
        clock: to_u64(clock),
        tie: arr(tie)?,
        first_seen: to_u64(first_seen),
        first_tie: arr(first_tie)?,
    })
}

impl fmt::Debug for MessageRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The message text never appears: only its size.
        f.debug_struct("MessageRow")
            .field("id", &self.id)
            .field("contact_fp", &self.contact_fp)
            .field("direction", &self.direction)
            .field("body", &format_args!("<{} bytes>", self.body.len()))
            .field("status", &self.status)
            .field("at", &self.at)
            .field("message_id", &self.message_id)
            .field("reply_to", &self.reply_to)
            .field("placeholder", &self.placeholder)
            .field("ttl_secs", &self.ttl_secs)
            .field("seen_at", &self.seen_at)
            .field("expire_at", &self.expire_at)
            // Never the media identifier: only its size.
            .field(
                "media",
                &self
                    .media
                    .as_ref()
                    .map(|g| format!("<{}x{}>", g.width, g.height)),
            )
            .finish()
    }
}

/// Delivery of a sent message to the contact's devices (`own = 0`
/// deliveries only), spec §5.8. Absent for a received message and for a
/// sent message without any delivery to the contact (sent from another of
/// my devices, imported history).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliverySummary {
    /// The message's state (`messages.status`).
    pub state: MessageStatus,
    /// First sealing of its contact packets.
    pub sealed_at: u64,
    /// First node acceptance of one of them.
    pub deposited_at: Option<u64>,
    /// First verified acknowledgement of one of them.
    pub received_at: Option<u64>,
    /// Latest expiry of its contact packets, set only when the message is
    /// `NotDelivered` (every contact packet failed).
    pub expired_at: Option<u64>,
    /// Contact devices it was sealed for (its deliveries, not the card).
    pub devices: u32,
    pub devices_received: u32,
    /// On the network or received.
    pub devices_left: u32,
    /// Still `Pending`, but a deposit request was sent (its answer may have
    /// been lost): a node may have it, so it counts as left when deleting
    /// (spec §14.1). Included in `devices_pending`.
    pub devices_tried: u32,
    /// Still waiting on this device (not deposited, not failed).
    pub devices_pending: u32,
    /// A delivery on the network is still in the send queue: the network
    /// client still looks for its ack and, past its expiry, for its
    /// verdict (spec §15.5). False once the queue let it go unconfirmed
    /// (past the nodes' ack grace, or a migrated delivery without a queue
    /// row): the relays can no longer confirm it.
    pub awaiting_verdict: bool,
    /// When a rescue copy last carried the message (`messages.rescue_sent_at`),
    /// so a bubble can say when it left; `None` if none ever did, and for a
    /// reaction's send.
    pub rescue_sent_at: Option<u64>,
}

/// One delivery of a sent message (`Queries::message_delivery`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceDeliveryRow {
    /// Recipient device: the contact's, or one of mine (`own`).
    pub device: DeviceId,
    /// Synchronisation copy for one of my devices.
    pub own: bool,
    pub state: MessageStatus,
    pub sealed_at: u64,
    pub deposited_at: Option<u64>,
    /// Short id of the first node that accepted it.
    pub node: Option<String>,
    pub received_at: Option<u64>,
    pub expired_at: Option<u64>,
    /// Packet bytes on the wire.
    pub size: Option<u32>,
}

/// A node that accepted at least one of the contact packets of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayHop {
    /// Short node id.
    pub node: String,
    /// First acceptance on that node.
    pub at: u64,
    /// Packet bytes (the largest of its packets there; 0 if unknown).
    pub size: u32,
}

/// Copies of a message for my other devices (`own = 1` deliveries).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnCopies {
    pub total: u32,
    /// On the network or received.
    pub left: u32,
    /// Still waiting on this device.
    pub waiting: u32,
}

/// Delivery detail of a sent message (the message sheet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageDeliveryDetail {
    pub row_id: i64,
    pub contact: Fingerprint,
    pub summary: DeliverySummary,
    /// Deliveries to the contact's devices, then the copies for mine; each
    /// group by sealing date.
    pub deliveries: Vec<DeviceDeliveryRow>,
    /// Distinct nodes that accepted a contact packet, first acceptance
    /// first: from the route steps, or, once those are purged, from each
    /// delivery's first node. Only the latest attempt of a retried
    /// message is known (a retry drops the failed delivery and its steps).
    pub relays: Vec<RelayHop>,
    pub own_copies: OwnCopies,
    /// When a rescue packet last carried the message (spec §10); `None`
    /// if none ever did. The rescue packet is no delivery: it is neither in
    /// `deliveries` nor in `relays`.
    pub rescue_sent_at: Option<u64>,
    /// Status of the latest rescue packet carrying the message.
    pub rescue_state: Option<MessageStatus>,
    /// Automatic resends done so far (`messages.auto_resends`, at most
    /// `AUTO_RESEND_MAX`); a manual Retry resets it to 0.
    pub auto_resends: u8,
    /// When the latest automatic resend sealed (`messages.auto_resent_at`);
    /// `None` if none did since the last reset.
    pub auto_resent_at: Option<u64>,
}

/// Delivery detail of my current reaction send toward the contact on a
/// message (the reaction sheet): the same fields as `MessageDeliveryDetail`,
/// over the deliveries of that send's tie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionDeliveryDetail {
    /// The target message's row.
    pub row_id: i64,
    pub contact: Fingerprint,
    /// My current set on the target; empty for a removal.
    pub emojis: Vec<String>,
    pub summary: DeliverySummary,
    /// Deliveries to the contact's devices, then the copies for mine.
    pub deliveries: Vec<DeviceDeliveryRow>,
    pub relays: Vec<RelayHop>,
    pub own_copies: OwnCopies,
}

/// The summary, deliveries (contact devices first), relays and copies
/// for my devices of one send (`Queries::send_detail`).
pub type SendDetail = (
    DeliverySummary,
    Vec<DeviceDeliveryRow>,
    Vec<RelayHop>,
    OwnCopies,
);

/// The state of a send from its deliveries `d` to the contact's devices,
/// as an SQL aggregate: `Received` (3) if one is received, else
/// `OnNetwork` (1) if one is on the network, else `Pending` (0) if one is
/// pending, else `NotDelivered` (5). Shared by the message state
/// (`recompute_message_status`) and the reaction state.
pub(crate) const SEND_STATE_SQL: &str = "CASE \
    WHEN sum(d.status = 3) > 0 THEN 3 \
    WHEN sum(d.status = 1) > 0 THEN 1 \
    WHEN sum(d.status = 0) > 0 THEN 0 \
    ELSE 5 END";

/// Sort of a pending packet that is not one of my messages to a contact
/// (spec §5.7): the "Synchronisation" section, read only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PendingKind {
    /// A receipt for a message I received.
    Ack,
    /// A copy of one of my sent messages for my other devices. Includes
    /// the copies of a message I deleted after it left for the contact:
    /// the contact receives it, so its copies keep going without a row.
    OwnCopy,
    /// Synchronisation content for my devices without a message
    /// (contacts, device list, administration, leaving).
    DeviceSync,
    /// My card update for a contact's device.
    CardUpdate,
    /// A reaction packet (to a contact's device, or a copy for one of mine).
    Reaction,
    /// One of my messages to a contact whose row is gone: deleted after a
    /// deposit was tried, or an ephemeral expired (or due) before it left.
    /// It still goes; no text is left to show. Added last.
    ErasedMessage,
}

/// One of my messages with packets to the contact still pending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingMessage {
    pub row_id: i64,
    pub contact: Fingerprint,
    pub body: String,
    /// The media the message is (`body` is then empty); `None` for a text.
    pub media: Option<MediaRef>,
    pub sealed_at: u64,
    /// Earliest expiry of its pending packets.
    pub expires_at: u64,
    /// Its pending packets.
    pub packets: u32,
    /// Its contact deliveries.
    pub devices: u32,
    /// Its contact deliveries on the network or received.
    pub devices_left: u32,
    /// Its contact deliveries still pending whose deposit was tried: a node
    /// may have them (spec §14.1).
    pub devices_tried: u32,
}

/// Pending packets of one sort of the "Synchronisation" section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingSync {
    pub kind: PendingKind,
    pub packets: u32,
    /// Distinct contacts concerned, when known.
    pub contacts: Vec<Fingerprint>,
}

/// Packets in the send queue that no node accepted yet and that have not
/// expired (spec §5.7). `packets` = the sum of both sections.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingPackets {
    /// Oldest expiry first.
    pub messages: Vec<PendingMessage>,
    /// In `PendingKind` order, only the sorts that have packets.
    pub sync: Vec<PendingSync>,
    pub packets: u32,
}

/// Drops the reaction packets tracked by the `reaction_sends` rows that
/// match `rows` (a condition on its columns, with `p`): first their queued
/// packets, then their tracking (`forget_reaction_tracking`): their
/// deliveries (keyed on these packet ids only: cards and syncs also have
/// deliveries without a message row), then the rows, which the others
/// select from.
pub(crate) fn drop_reaction_packets(
    q: &(impl Queries + ?Sized),
    rows: &str,
    p: impl rusqlite::Params + Copy,
) -> Result<()> {
    q.conn()
        .execute(
            &format!(
                "DELETE FROM outbox WHERE packet_id IN \
                 (SELECT packet_id FROM reaction_sends WHERE {rows})"
            ),
            p,
        )
        .map_err(map_err)?;
    forget_reaction_tracking(q, rows, p)
}

/// Forgets the tracking of the reaction packets of the `reaction_sends`
/// rows that match `rows` (as `drop_reaction_packets`): their deliveries
/// go, then the rows of packets no longer queued. The rows of queued
/// packets stay, flagged `superseded`: the packets still leave (an older
/// set is a valid state, only no longer followed) and the Pending screen
/// still counts them as reactions. A superseded row has no state, is never
/// flagged expired nor resent, and goes at the full sync once its packet
/// left the queue (`drop_left_superseded`).
pub(crate) fn forget_reaction_tracking(
    q: &(impl Queries + ?Sized),
    rows: &str,
    p: impl rusqlite::Params + Copy,
) -> Result<()> {
    for sql in [
        format!(
            "DELETE FROM deliveries WHERE packet_id IN \
             (SELECT packet_id FROM reaction_sends WHERE {rows})"
        ),
        format!(
            "DELETE FROM reaction_sends WHERE ({rows}) \
             AND packet_id NOT IN (SELECT packet_id FROM outbox)"
        ),
        format!("UPDATE reaction_sends SET superseded = 1 WHERE {rows}"),
    ] {
        q.conn().execute(&sql, p).map_err(map_err)?;
    }
    Ok(())
}

/// Attempts at beginning an `IMMEDIATE` transaction on a busy database
/// (`Store::immediate_transaction`), each after `BEGIN_BUSY_TIMEOUT`.
const BEGIN_ATTEMPTS: u32 = 4;
/// Pause before the second attempt, doubled before each next one.
const BEGIN_FIRST_PAUSE: std::time::Duration = std::time::Duration::from_millis(25);
/// Busy timeout of each attempt at beginning an `IMMEDIATE` transaction,
/// in place of the connection's (5 s) when that one is longer: about 1.8 s
/// in all before giving up, short enough for the foreground key
/// maintenance. The other opening's writes are short.
const BEGIN_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(400);

/// The database is locked by another connection.
fn is_busy(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(f, _)
            if matches!(f.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

pub(crate) fn map_err(e: rusqlite::Error) -> CoreError {
    if let rusqlite::Error::SqliteFailure(f, _) = &e
        && f.code == ErrorCode::NotADatabase
    {
        return CoreError::StoreLocked;
    }
    // The SQLite message contains no user data or key.
    CoreError::Store(e.to_string())
}

fn ser<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    postcard::to_allocvec(v).map_err(|_| CoreError::Store("serialization".into()))
}

/// Fixed-size field. On a length error the bytes (possibly key material)
/// are wiped before being dropped.
pub(crate) fn arr<const N: usize>(b: Vec<u8>) -> Result<[u8; N]> {
    b.try_into().map_err(|mut v: Vec<u8>| {
        v.zeroize();
        CoreError::Store("invalid field length".into())
    })
}

/// Maximum age of transparency log entries (30 days).
pub const LOG_MAX_AGE_SECS: u64 = 30 * 86_400;
/// Maximum advance of the log purge clock per event (2 days).
///
/// More than one day: daily activity makes a lagging clock gain a day per day
/// (after a period of rare activity), so it catches up
/// with real time. With exactly one day, a lag would be permanent.
pub const LOG_PURGE_CLOCK_STEP_SECS: u64 = 2 * 86_400;

/// `meta` key of the log purge clock (u64, monotonic).
const META_LOG_PURGE_CLOCK: &str = "transparency_purge_clock";
/// Maximum number of regular entries kept in the transparency log.
pub const LOG_MAX_ROWS: u64 = 10_000;
/// Maximum number of security entries kept, a separate cap: regular
/// entries (which a third party can trigger) never evict them. Proofs
/// (`LogClass::Proof`) have no cap at all.
pub const LOG_MAX_SECURITY_ROWS: u64 = 10_000;

pub use crate::transparency::LogClass;

pub(crate) fn to_i64(v: u64) -> i64 {
    // Unix seconds fit comfortably in an i64.
    i64::try_from(v).unwrap_or(i64::MAX)
}

pub(crate) fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

/// A rescued message held for a contact (`Queries::held_for`): the raw
/// bytes of the message body, kept until the contact is added back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldRow {
    /// Logical identifier of the message.
    pub id: MessageId,
    /// Sending date claimed by the sender.
    pub sent_at: u64,
    /// The message, as handed to `hold_rescued`.
    pub body: Vec<u8>,
    /// The device that sealed the rescue copy that carried it.
    pub sealer: DeviceId,
}

/// A stored route step, joined to its packet's delivery (see
/// `Queries::route_of_message`). `step`: `RouteStep` as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteRow {
    pub at: u64,
    pub step: u8,
    pub node: Option<String>,
    pub size: Option<u32>,
    pub device: Option<DeviceId>,
    pub own: bool,
}

pub struct Store {
    conn: Connection,
    /// Changes noted by `Queries::note_change` (committed ones only).
    noted: RefCell<Vec<(Fingerprint, i64)>>,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

/// Transaction handle, passed to the closure of [`Store::transaction`].
pub struct Tx<'a> {
    conn: &'a Connection,
    /// Changes noted in this transaction: handed to the store on commit,
    /// dropped on rollback.
    noted: RefCell<Vec<(Fingerprint, i64)>>,
}

impl Store {
    /// Opens (or creates) the encrypted database with a 32-byte key.
    pub fn open(path: &Path, key: &[u8; 32]) -> Result<Store> {
        let conn = Connection::open(path).map_err(map_err)?;
        // Another process (`barking send` during `barking sync`) may hold
        // the write lock: wait a bit rather than failing immediately.
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(map_err)?;
        let mut hex = data_encoding::HEXLOWER.encode(key);
        let mut pragma = format!("PRAGMA key = \"x'{hex}'\";");
        let r = conn.execute_batch(&pragma);
        hex.zeroize();
        pragma.zeroize();
        r.map_err(map_err)?;
        Self::keyed(conn)
    }

    /// The end of `open`, once the key is set: checks it, turns
    /// `secure_delete` on and creates the schema in a new database (an
    /// older one is refused, `IncompatibleStore`).
    fn keyed(conn: Connection) -> Result<Store> {
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(map_err)?;
        // Freed pages overwritten with zeros (deleted messages, sessions).
        conn.execute_batch("PRAGMA secure_delete = ON;")
            .map_err(map_err)?;
        let store = Store {
            conn,
            noted: RefCell::new(Vec::new()),
        };
        store.apply_schema()?;
        Ok(store)
    }

    /// `open` without the key step: an unencrypted database, with the same
    /// schema and `secure_delete`, whose raw pages a test can read.
    #[cfg(test)]
    pub(crate) fn open_unencrypted(path: &Path) -> Result<Store> {
        let conn = Connection::open(path).map_err(map_err)?;
        Self::keyed(conn)
    }

    /// Flushes and empties the write-ahead log, if the database uses one,
    /// so that a page overwritten since (`secure_delete`) leaves no copy
    /// there. Nothing to do in the rollback journal mode the store runs in
    /// (`DELETE`: the journal, holding the pages as they were before a
    /// transaction, is deleted at its commit); kept after each erasure of
    /// secrets so that a move to WAL cannot leave copies behind.
    pub fn checkpoint_truncate(&self) -> Result<()> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(map_err)
    }

    /// Opened by `open_read`: every write fails.
    pub fn is_read_only(&self) -> bool {
        self.conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false)
    }

    /// Opens the existing database for reading only, beside another
    /// opening that may be writing it (a sync of the same process): a
    /// read-only connection, no schema step. The schema must already be
    /// current (the other opening created it): `IncompatibleStore` for a
    /// database of an earlier version, `Store` otherwise.
    pub fn open_read(path: &Path, key: &[u8; 32]) -> Result<Store> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI;
        let conn = Connection::open_with_flags(path, flags).map_err(map_err)?;
        // The writer's commits are short: wait for them.
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(map_err)?;
        let mut hex = data_encoding::HEXLOWER.encode(key);
        let mut pragma = format!("PRAGMA key = \"x'{hex}'\";");
        let r = conn.execute_batch(&pragma);
        hex.zeroize();
        pragma.zeroize();
        r.map_err(map_err)?;
        let store = Store {
            conn,
            noted: RefCell::new(Vec::new()),
        };
        // Empty: the other opening has not created the schema yet.
        if store.object_count()? == 0 {
            return Err(CoreError::Store("database schema not current".into()));
        }
        store.check_version()?;
        Ok(store)
    }

    /// A new (empty) database gets the whole schema. A v14 one is migrated
    /// (`schema::migrate_14`). Any other must be at `SCHEMA_VERSION`
    /// (`check_version`): nothing older is migrated (blank slate, spec PQ
    /// "Contraintes"). Nothing is written to a refused database.
    ///
    /// The schema is created, or migrated, under `BEGIN IMMEDIATE`, the
    /// emptiness or the version checked again inside: two first openings
    /// at once (the app and its extension) create or migrate it once, the
    /// second one then checks the version.
    fn apply_schema(&self) -> Result<()> {
        if self.object_count()? == 0 {
            let tx = rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Immediate,
            )
            .map_err(map_err)?;
            let empty: i64 = tx
                .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
                .map_err(map_err)?;
            if empty == 0 {
                schema::create(&tx).map_err(map_err)?;
            }
            tx.commit().map_err(map_err)?;
        } else if self.has_meta()?
            && self.get_meta::<u32>("schema_version")? == Some(schema::MIGRATED_FROM)
        {
            let tx = rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Immediate,
            )
            .map_err(map_err)?;
            let version: Option<Vec<u8>> = tx
                .query_row("SELECT v FROM meta WHERE k = 'schema_version'", [], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(map_err)?;
            let version = version.and_then(|v| postcard::from_bytes::<u32>(&v).ok());
            if version == Some(schema::MIGRATED_FROM) {
                schema::migrate_14(&tx).map_err(map_err)?;
            }
            tx.commit().map_err(map_err)?;
        }
        self.check_version()
    }

    /// The database holds the `meta` table.
    fn has_meta(&self) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
                [],
                |r| r.get(0),
            )
            .map_err(map_err)
    }

    /// Objects (tables, indexes) in the database: 0 for a new one.
    fn object_count(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
            .map_err(map_err)
    }

    /// Checks the schema version of a database that holds objects.
    /// `IncompatibleStore` only when an earlier version is positively shown:
    /// no `meta` table, no `schema_version` row, or a version below
    /// `SCHEMA_VERSION` other than `MIGRATED_FROM`. A newer version is
    /// `Store`, and so is a v14 one (`open_read` before the writer migrated
    /// it: never erased); any read error (busy, I/O, an undecodable version)
    /// is returned as it is, never taken for an old database: the app
    /// erases an incompatible one.
    fn check_version(&self) -> Result<()> {
        if !self.has_meta()? {
            return Err(CoreError::IncompatibleStore);
        }
        match self.get_meta::<u32>("schema_version")? {
            Some(schema::SCHEMA_VERSION) => Ok(()),
            Some(v) if v > schema::SCHEMA_VERSION => Err(CoreError::Store(
                "database newer than this version of Barking".into(),
            )),
            Some(schema::MIGRATED_FROM) => {
                Err(CoreError::Store("database schema not current".into()))
            }
            Some(_) | None => Err(CoreError::IncompatibleStore),
        }
    }

    /// Runs `f` in a single transaction; `Err` => full rollback.
    pub fn transaction<R>(&mut self, f: impl FnOnce(&Tx) -> Result<R>) -> Result<R> {
        self.transaction_with(rusqlite::TransactionBehavior::Deferred, f)
    }

    /// As `transaction`, holding the write lock from the start (`BEGIN
    /// IMMEDIATE`): what `f` reads cannot change before it writes. Another
    /// opening of the database (the app beside its extension) may hold the
    /// lock: each `BEGIN` waits `BEGIN_BUSY_TIMEOUT` at most and is tried
    /// again, at most `BEGIN_ATTEMPTS` times with a doubling pause, before
    /// `f` runs (about 1.8 s in all).
    pub fn immediate_transaction<R>(&mut self, f: impl FnOnce(&Tx) -> Result<R>) -> Result<R> {
        self.transaction_with(rusqlite::TransactionBehavior::Immediate, f)
    }

    /// Begins a transaction; an `IMMEDIATE` one finding the database busy
    /// is begun again (`immediate_transaction`).
    fn begin(&self, behavior: rusqlite::TransactionBehavior) -> Result<rusqlite::Transaction<'_>> {
        if !matches!(behavior, rusqlite::TransactionBehavior::Immediate) {
            return rusqlite::Transaction::new_unchecked(&self.conn, behavior).map_err(map_err);
        }
        // Each attempt waits `BEGIN_BUSY_TIMEOUT` at most; the connection's
        // own timeout is back for the statements of the transaction (its
        // commit may wait for readers).
        let timeout_ms: i64 = self
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .map_err(map_err)?;
        let timeout = std::time::Duration::from_millis(to_u64(timeout_ms));
        let shortened = timeout > BEGIN_BUSY_TIMEOUT;
        if shortened {
            self.conn
                .busy_timeout(BEGIN_BUSY_TIMEOUT)
                .map_err(map_err)?;
        }
        let mut pause = BEGIN_FIRST_PAUSE;
        let mut attempt = 1;
        let begun = loop {
            match rusqlite::Transaction::new_unchecked(&self.conn, behavior) {
                Err(e) if attempt < BEGIN_ATTEMPTS && is_busy(&e) => {
                    std::thread::sleep(pause);
                    pause *= 2;
                    attempt += 1;
                }
                other => break other.map_err(map_err),
            }
        };
        if shortened {
            self.conn.busy_timeout(timeout).map_err(map_err)?;
        }
        begun
    }

    fn transaction_with<R>(
        &mut self,
        behavior: rusqlite::TransactionBehavior,
        f: impl FnOnce(&Tx) -> Result<R>,
    ) -> Result<R> {
        let txn = self.begin(behavior)?;
        let tx = Tx {
            conn: &txn,
            noted: RefCell::new(Vec::new()),
        };
        let out = f(&tx);
        let noted = tx.noted.into_inner();
        match out {
            Ok(v) => {
                txn.commit().map_err(map_err)?;
                self.noted.get_mut().extend(noted);
                Ok(v)
            }
            Err(e) => {
                let _ = txn.rollback();
                Err(e)
            }
        }
    }

    /// Takes the changes noted by `Queries::note_change` since the last
    /// call (committed transactions only).
    pub fn take_noted_changes(&mut self) -> Vec<(Fingerprint, i64)> {
        std::mem::take(self.noted.get_mut())
    }
}

/// Typed methods, common to [`Store`] and [`Tx`].
pub trait Queries {
    #[doc(hidden)]
    fn noted(&self) -> &RefCell<Vec<(Fingerprint, i64)>>;

    /// Notes that the delivery of the sent message `(contact, row id)`
    /// changed, from code too deep in a transaction to return it: kept in
    /// memory, handed over on commit (`Store::take_noted_changes`).
    fn note_change(&self, contact: Fingerprint, row_id: i64) {
        self.noted().borrow_mut().push((contact, row_id));
    }

    #[doc(hidden)]
    fn conn(&self) -> &Connection;

    fn put_meta<T: Serialize>(&self, k: &str, v: &T) -> Result<()> {
        let mut bytes = ser(v)?;
        let r = self.conn().execute(
            "INSERT INTO meta(k, v) VALUES (?1, ?2) \
             ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            params![k, bytes],
        );
        bytes.zeroize();
        r.map_err(map_err)?;
        Ok(())
    }

    /// Raw bytes of a `meta` entry (for formats that changed over time).
    fn get_meta_raw(&self, k: &str) -> Result<Option<Vec<u8>>> {
        self.conn()
            .query_row("SELECT v FROM meta WHERE k = ?1", params![k], |r| r.get(0))
            .optional()
            .map_err(map_err)
    }

    fn get_meta<T: DeserializeOwned>(&self, k: &str) -> Result<Option<T>> {
        let mut raw: Option<Vec<u8>> = self
            .conn()
            .query_row("SELECT v FROM meta WHERE k = ?1", params![k], |r| r.get(0))
            .optional()
            .map_err(map_err)?;
        let out = match raw.as_deref() {
            None => Ok(None),
            Some(b) => postcard::from_bytes(b)
                .map(Some)
                .map_err(|_| CoreError::Store("corrupted meta data".into())),
        };
        if let Some(r) = raw.as_mut() {
            r.zeroize();
        }
        out
    }

    /// Deletes an entry; `true` if it existed.
    fn delete_meta(&self, k: &str) -> Result<bool> {
        let n = self
            .conn()
            .execute("DELETE FROM meta WHERE k = ?1", params![k])
            .map_err(map_err)?;
        Ok(n == 1)
    }

    fn upsert_contact(
        &self,
        fp: Fingerprint,
        card: &[u8],
        alias: &str,
        verified: bool,
        now: u64,
    ) -> Result<()> {
        // `added_at` is written by the insert only: an upsert of a known
        // contact keeps the date it was added.
        self.conn()
            .execute(
                "INSERT INTO contacts(fp, card, alias, verified, added_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(fp) DO UPDATE SET card = excluded.card, \
                 alias = excluded.alias, verified = excluded.verified",
                params![
                    fp.0.as_slice(),
                    card,
                    alias,
                    verified,
                    i64::try_from(now).unwrap_or(i64::MAX)
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Date of the contact's last verification change (0: unknown).
    fn verified_at(&self, fp: Fingerprint) -> Result<u64> {
        let at: Option<i64> = self
            .conn()
            .query_row(
                "SELECT verified_at FROM contacts WHERE fp = ?1",
                params![fp.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)?;
        Ok(at.map_or(0, |a| u64::try_from(a).unwrap_or(0)))
    }

    /// Sets the verified register of a known contact.
    fn set_verified(&self, fp: Fingerprint, verified: bool, at: u64) -> Result<()> {
        self.conn()
            .execute(
                "UPDATE contacts SET verified = ?2, verified_at = ?3 WHERE fp = ?1",
                params![
                    fp.0.as_slice(),
                    verified,
                    i64::try_from(at).unwrap_or(i64::MAX)
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    fn get_contact(&self, fp: Fingerprint) -> Result<Option<ContactRow>> {
        let row = self
            .conn()
            .query_row(
                "SELECT fp, card, alias, verified FROM contacts WHERE fp = ?1",
                params![fp.0.as_slice()],
                contact_raw,
            )
            .optional()
            .map_err(map_err)?;
        row.map(contact_from_raw).transpose()
    }

    fn list_contacts(&self) -> Result<Vec<ContactRow>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT fp, card, alias, verified FROM contacts ORDER BY alias, fp")
            .map_err(map_err)?;
        let raws = stmt
            .query_map([], contact_raw)
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raws.into_iter().map(contact_from_raw).collect()
    }

    fn find_contact_by_alias(&self, alias: &str) -> Result<Option<ContactRow>> {
        let row = self
            .conn()
            .query_row(
                "SELECT fp, card, alias, verified FROM contacts WHERE alias = ?1 \
                 ORDER BY fp LIMIT 1",
                params![alias],
                contact_raw,
            )
            .optional()
            .map_err(map_err)?;
        row.map(contact_from_raw).transpose()
    }

    fn put_session(&self, s: &SessionRow) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO sessions(contact_device, contact_fp, session_id, state, \
                 mailbox_secret, ad, pending_initial, last_rx, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                 ON CONFLICT(contact_fp, contact_device, session_id) DO UPDATE SET \
                 state = excluded.state, \
                 mailbox_secret = excluded.mailbox_secret, ad = excluded.ad, \
                 pending_initial = excluded.pending_initial, \
                 last_rx = excluded.last_rx, created_at = excluded.created_at",
                params![
                    s.contact_device.0.as_slice(),
                    s.contact_fp.0.as_slice(),
                    s.session_id.as_slice(),
                    s.state,
                    s.mailbox_secret.as_slice(),
                    s.ad,
                    s.pending_initial,
                    to_i64(s.last_rx),
                    to_i64(s.created_at)
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Sessions with device `device` of contact `contact_fp`. A session
    /// always belongs to a (contact, device) pair: the same device
    /// claimed by two contacts never shares a session.
    fn sessions_for(&self, contact_fp: Fingerprint, device: DeviceId) -> Result<Vec<SessionRow>> {
        query_sessions(
            self.conn(),
            "WHERE contact_fp = ?1 AND contact_device = ?2 ORDER BY created_at, session_id",
            params![contact_fp.0.as_slice(), device.0.as_slice()],
        )
    }

    fn all_sessions(&self) -> Result<Vec<SessionRow>> {
        query_sessions(self.conn(), "ORDER BY created_at, session_id", [])
    }

    /// Inserts a message. `false` if `message_id` already exists, or was
    /// deleted from this device (a tombstone in `deleted_messages`, kept
    /// for good): nothing is written. A late `SyncSent` copy, a resend or
    /// retry by the contact or a history import thus never brings a deleted
    /// message back.
    fn insert_message(
        &self,
        contact_fp: Fingerprint,
        direction: Direction,
        body: &str,
        status: MessageStatus,
        at: u64,
        message_id: MessageId,
    ) -> Result<bool> {
        self.insert_message_row(&MessageInsert {
            contact_fp,
            direction,
            body: body.to_owned(),
            status,
            at,
            message_id,
            wire_id: None,
            reply_to: None,
            reply_ref: None,
            placeholder: false,
            ttl_secs: None,
            seen_at: None,
            expire_at: None,
            media: None,
        })
    }

    /// `insert_message` with the reply, wire and ephemeral columns. Same
    /// tombstone rule. An ephemeral inserted takes the "seen" another of my
    /// devices sent before it arrived (`pending_seen`, same conversation):
    /// `seen_at` and `expire_at` lowered as `SyncSeen` does, the pending
    /// row deleted.
    fn insert_message_row(&self, m: &MessageInsert) -> Result<bool> {
        let reply_ref = m
            .reply_ref
            .as_ref()
            .map(postcard::to_allocvec)
            .transpose()
            .map_err(|_| CoreError::Store("serialization".into()))?;
        let media = m
            .media
            .as_ref()
            .map(postcard::to_allocvec)
            .transpose()
            .map_err(|_| CoreError::Store("serialization".into()))?;
        let n = self
            .conn()
            .execute(
                "INSERT OR IGNORE INTO messages(message_id, contact_fp, direction, body, \
                 status, at, wire_id, reply_to, reply_ref, placeholder, ttl_secs, seen_at, \
                 expire_at, media) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14 \
                 WHERE NOT EXISTS \
                 (SELECT 1 FROM deleted_messages WHERE message_id = ?1)",
                params![
                    m.message_id.0.as_slice(),
                    m.contact_fp.0.as_slice(),
                    m.direction as i64,
                    m.body,
                    m.status as i64,
                    to_i64(m.at),
                    m.wire_id.as_ref().map(<[u8; 16]>::as_slice),
                    m.reply_to.as_ref().map(|id| id.0.as_slice()),
                    reply_ref,
                    i64::from(m.placeholder),
                    m.ttl_secs,
                    m.seen_at.map(to_i64),
                    m.expire_at.map(to_i64),
                    media,
                ],
            )
            .map_err(map_err)?;
        if n == 1
            && let Some(ttl) = m.ttl_secs
        {
            self.take_pending_seen(m.message_id, m.contact_fp, ttl)?;
        }
        Ok(n == 1)
    }

    /// Applies and deletes the `pending_seen` row of the ephemeral
    /// `message_id` just inserted (`insert_message_row`). A row of another
    /// conversation is only deleted.
    fn take_pending_seen(
        &self,
        message_id: MessageId,
        contact_fp: Fingerprint,
        ttl_secs: u32,
    ) -> Result<()> {
        let pending: Option<(Vec<u8>, i64)> = self
            .conn()
            .query_row(
                "DELETE FROM pending_seen WHERE message_id = ?1 RETURNING contact_fp, seen_at",
                params![message_id.0.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_err)?;
        let Some((contact, seen_at)) = pending else {
            return Ok(());
        };
        if contact != contact_fp.0 {
            return Ok(());
        }
        let seen_at = to_u64(seen_at);
        self.conn()
            .execute(
                "UPDATE messages SET seen_at = min(coalesce(seen_at, ?2), ?2), \
                 expire_at = min(coalesce(expire_at, ?3), ?3) WHERE message_id = ?1",
                params![
                    message_id.0.as_slice(),
                    to_i64(seen_at),
                    to_i64(seen_at.saturating_add(u64::from(ttl_secs)))
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Drops the "seen" entries waiting for a message of the conversation
    /// with `contact` (`pending_seen`): on its removal or its block.
    fn delete_pending_seen_with(&self, contact: Fingerprint) -> Result<()> {
        self.conn()
            .execute(
                "DELETE FROM pending_seen WHERE contact_fp = ?1",
                params![contact.0.as_slice()],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Tombstone of the message `message_id`, deleted at `at`:
    /// `insert_message` refuses it from now on. Never purged (16 bytes
    /// and a date per deleted message): a retry may come any time later.
    fn add_tombstone(&self, message_id: MessageId, at: u64) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO deleted_messages(message_id, at) VALUES (?1, ?2) \
                 ON CONFLICT(message_id) DO UPDATE SET at = excluded.at",
                params![message_id.0.as_slice(), to_i64(at)],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Records that the received packet `packet_id`, from the conversation
    /// with `contact` (my own fingerprint for a sync), carried the message
    /// `message_id` (a resend adds a row for the same message).
    fn record_inbound(
        &self,
        packet_id: PacketId,
        message_id: MessageId,
        contact: Fingerprint,
    ) -> Result<()> {
        self.conn()
            .execute(
                "INSERT OR IGNORE INTO inbound(packet_id, message_id, contact_fp) \
                 VALUES (?1, ?2, ?3)",
                params![
                    packet_id.0.as_slice(),
                    message_id.0.as_slice(),
                    contact.0.as_slice()
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Records the packet `packet_id`, destined for device `device`, as a
    /// `Pending` delivery of the message `message_id`, sealed at
    /// `sealed_at`, of `size` bytes. `own`: synchronisation copy for one of
    /// my devices.
    fn add_delivery(
        &self,
        message_id: MessageId,
        packet_id: PacketId,
        device: DeviceId,
        own: bool,
        sealed_at: u64,
        size: u32,
    ) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO deliveries(message_id, packet_id, device, status, own, \
                 sealed_at, size) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    message_id.0.as_slice(),
                    packet_id.0.as_slice(),
                    device.0.as_slice(),
                    MessageStatus::Pending as i64,
                    i64::from(own),
                    to_i64(sealed_at),
                    i64::from(size)
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// `true` if a received packet carrying the message `message_id` is already
    /// recorded in `inbound`.
    fn inbound_has_message(&self, message_id: MessageId) -> Result<bool> {
        let n: i64 = self
            .conn()
            .query_row(
                "SELECT count(*) FROM inbound WHERE message_id = ?1",
                params![message_id.0.as_slice()],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        Ok(n > 0)
    }

    /// The reactions of `reactor` on `message`, if any.
    fn reaction(&self, message: MessageId, reactor: [u8; 32]) -> Result<Option<ReactionRow>> {
        let raw = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {REACTION_COLUMNS} FROM reactions \
                     WHERE message_id = ?1 AND reactor = ?2"
                ),
                params![message.0.as_slice(), reactor.as_slice()],
                reaction_raw,
            )
            .optional()
            .map_err(map_err)?;
        raw.map(reaction_from_raw).transpose()
    }

    /// Writes `r` if no row exists for its `(message_id, reactor)`, or if
    /// its `(clock, tie)` is strictly greater than the stored one (`tie`
    /// compared bytewise) within the same conversation; a replaced row keeps
    /// its `first_seen` and `first_tie`. Returns whether it was written.
    fn put_reaction_if_newer(&self, r: &ReactionRow) -> Result<bool> {
        let n = self
            .conn()
            .execute(
                &format!(
                    "INSERT INTO reactions({REACTION_COLUMNS}) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
                     ON CONFLICT(message_id, reactor) DO UPDATE SET \
                     emojis = excluded.emojis, clock = excluded.clock, tie = excluded.tie \
                     WHERE reactions.contact_fp = excluded.contact_fp \
                     AND (excluded.clock, excluded.tie) > (reactions.clock, reactions.tie)"
                ),
                params![
                    r.message_id.0.as_slice(),
                    r.reactor.as_slice(),
                    r.contact_fp.0.as_slice(),
                    join_emojis(&r.emojis),
                    to_i64(r.clock),
                    r.tie.as_slice(),
                    to_i64(r.first_seen),
                    r.first_tie.as_slice(),
                ],
            )
            .map_err(map_err)?;
        Ok(n == 1)
    }

    /// The reactions on `message` in the conversation with `contact`, in
    /// first-seen order: `(first_seen, first_tie)`, the same on both sides.
    fn reactions_on(&self, contact: Fingerprint, message: MessageId) -> Result<Vec<ReactionRow>> {
        let mut stmt = self
            .conn()
            .prepare(&format!(
                "SELECT {REACTION_COLUMNS} FROM reactions \
                 WHERE message_id = ?1 AND contact_fp = ?2 ORDER BY first_seen, first_tie"
            ))
            .map_err(map_err)?;
        let raws = stmt
            .query_map(
                params![message.0.as_slice(), contact.0.as_slice()],
                reaction_raw,
            )
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raws.into_iter().map(reaction_from_raw).collect()
    }

    /// Every reaction of the conversation with `contact`, whether its
    /// target is stored or not yet received (history archive).
    fn reactions_with(&self, contact: Fingerprint) -> Result<Vec<ReactionRow>> {
        let mut stmt = self
            .conn()
            .prepare(&format!(
                "SELECT {REACTION_COLUMNS} FROM reactions WHERE contact_fp = ?1 \
                 ORDER BY first_seen, first_tie, message_id, reactor"
            ))
            .map_err(map_err)?;
        let raws = stmt
            .query_map(params![contact.0.as_slice()], reaction_raw)
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raws.into_iter().map(reaction_from_raw).collect()
    }

    /// Erases every reaction on `message`.
    fn delete_reactions_of(&self, message: MessageId) -> Result<()> {
        self.conn()
            .execute(
                "DELETE FROM reactions WHERE message_id = ?1",
                params![message.0.as_slice()],
            )
            .map_err(map_err)?;
        // Nor may its queued reaction packets, their deliveries and their
        // tracking keep the link (a removal still queued goes with them).
        drop_reaction_packets(self, "message_id = ?1", params![message.0.as_slice()])
    }

    /// Drops my queued reaction packets about the conversation with
    /// `contact` (to the contact and to my other devices), with their
    /// deliveries and their tracking (`drop_reaction_packets`).
    fn drop_reaction_packets_with(&self, contact: Fingerprint) -> Result<()> {
        drop_reaction_packets(self, "contact_fp = ?1", params![contact.0.as_slice()])
    }

    /// Erases every reaction of the conversation with `contact`, mine
    /// included.
    fn delete_reactions_with(&self, contact: Fingerprint) -> Result<()> {
        self.conn()
            .execute(
                "DELETE FROM reactions WHERE contact_fp = ?1",
                params![contact.0.as_slice()],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Marks the delivery `packet_id` as `Received`, acknowledged at `now`
    /// (the first acknowledgement's time is kept). Returns the message
    /// concerned, or `None` if no delivery carries this packet. The
    /// message's state is left to the caller
    /// (`core::delivery::recompute_message_status`): an acknowledgement from
    /// a single recipient device makes it `Received`; that of a copy for one
    /// of my devices (`own`) never does.
    fn mark_delivered_by_packet(&self, packet_id: PacketId, now: u64) -> Result<Option<MessageId>> {
        let mid: Option<Vec<u8>> = self
            .conn()
            .query_row(
                "SELECT message_id FROM deliveries WHERE packet_id = ?1",
                params![packet_id.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)?;
        let Some(mid) = mid else {
            return Ok(None);
        };
        self.conn()
            .execute(
                "UPDATE deliveries SET status = ?1, acked_at = coalesce(acked_at, ?2) \
                 WHERE packet_id = ?3",
                params![
                    MessageStatus::Received as i64,
                    to_i64(now),
                    packet_id.0.as_slice()
                ],
            )
            .map_err(map_err)?;
        Ok(Some(MessageId(arr(mid)?)))
    }

    /// Block register of `fp` (default: never blocked).
    fn block_state(&self, fp: Fingerprint) -> Result<BlockState> {
        let row: Option<(bool, i64, i64)> = self
            .conn()
            .query_row(
                "SELECT blocked, at, since FROM contact_blocks WHERE fp = ?1",
                params![fp.0.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(map_err)?;
        Ok(
            row.map_or_else(BlockState::default, |(blocked, at, since)| BlockState {
                blocked,
                at: to_u64(at),
                since: to_u64(since),
            }),
        )
    }

    /// The draft typed for `fp`, if any.
    fn draft(&self, fp: Fingerprint) -> Result<Option<String>> {
        self.conn()
            .query_row(
                "SELECT text FROM drafts WHERE fp = ?1",
                params![fp.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)
    }

    /// Writes the draft of `fp`, replacing the previous one.
    fn put_draft(&self, fp: Fingerprint, text: &str, at: u64) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO drafts(fp, text, at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(fp) DO UPDATE SET text = excluded.text, at = excluded.at",
                params![fp.0.as_slice(), text, to_i64(at)],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Deletes the draft of `fp`, if any.
    fn delete_draft(&self, fp: Fingerprint) -> Result<()> {
        self.conn()
            .execute("DELETE FROM drafts WHERE fp = ?1", params![fp.0.as_slice()])
            .map_err(map_err)?;
        Ok(())
    }

    /// Writes the avatar register of `fp`: `value` (`None`: a tombstone)
    /// dated `at`, replacing the previous one. The caller checks `value`
    /// and the date (`core::contacts`).
    fn put_contact_avatar(
        &self,
        fp: Fingerprint,
        value: Option<(AvatarKind, &[u8])>,
        at: u64,
    ) -> Result<()> {
        let (kind, data) = match value {
            Some((kind, data)) => (Some(kind as i64), Some(data)),
            None => (None, None),
        };
        self.conn()
            .execute(
                "INSERT INTO contact_avatars(fp, kind, data, at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(fp) DO UPDATE SET kind = excluded.kind, data = excluded.data, \
                 at = excluded.at",
                params![fp.0.as_slice(), kind, data, to_i64(at)],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// The avatar register of `fp`, known contact or not: its date and
    /// its value (`None`: a tombstone). No row: `None`.
    fn contact_avatar(&self, fp: Fingerprint) -> Result<Option<AvatarRegister>> {
        let row: Option<(Option<i64>, Option<Vec<u8>>, i64)> = self
            .conn()
            .query_row(
                "SELECT kind, data, at FROM contact_avatars WHERE fp = ?1",
                params![fp.0.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(map_err)?;
        row.map(|(kind, data, at)| {
            let value = match (kind, data) {
                (Some(kind), Some(data)) => Some((AvatarKind::from_i64(kind)?, data)),
                _ => None,
            };
            Ok(AvatarRegister {
                at: to_u64(at),
                value,
            })
        })
        .transpose()
    }

    /// Deletes the avatar of `fp`, tombstone included, if any.
    fn delete_contact_avatar(&self, fp: Fingerprint) -> Result<()> {
        self.conn()
            .execute(
                "DELETE FROM contact_avatars WHERE fp = ?1",
                params![fp.0.as_slice()],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Every avatar of a known contact, by fingerprint. A row whose
    /// contact is gone (or not there yet) is skipped rather than shown
    /// under no name; so is a tombstone.
    fn contact_avatars(&self) -> Result<Vec<(Fingerprint, AvatarKind, Vec<u8>)>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT a.fp, a.kind, a.data FROM contact_avatars a \
                 JOIN contacts c ON c.fp = a.fp \
                 WHERE a.kind IS NOT NULL AND a.data IS NOT NULL ORDER BY a.fp",
            )
            .map_err(map_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        rows.into_iter()
            .map(|(fp, kind, data)| Ok((Fingerprint(arr(fp)?), AvatarKind::from_i64(kind)?, data)))
            .collect()
    }

    /// Writes the block register of `fp`.
    fn set_block_state(&self, fp: Fingerprint, state: &BlockState) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO contact_blocks(fp, blocked, at, since) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(fp) DO UPDATE SET blocked = excluded.blocked, at = excluded.at, \
                 since = excluded.since",
                params![
                    fp.0.as_slice(),
                    state.blocked,
                    to_i64(state.at),
                    to_i64(state.since)
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Every block register, by fingerprint.
    fn block_states(&self) -> Result<Vec<(Fingerprint, BlockState)>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT fp, blocked, at, since FROM contact_blocks ORDER BY fp")
            .map_err(map_err)?;
        let raws = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raws.into_iter()
            .map(|(fp, blocked, at, since)| {
                Ok((
                    Fingerprint(arr(fp)?),
                    BlockState {
                        blocked,
                        at: to_u64(at),
                        since: to_u64(since),
                    },
                ))
            })
            .collect()
    }

    /// Fingerprints currently blocked.
    fn blocked_fingerprints(&self) -> Result<HashSet<Fingerprint>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT fp FROM contact_blocks WHERE blocked = 1")
            .map_err(map_err)?;
        let raws = stmt
            .query_map([], |r| r.get::<_, Vec<u8>>(0))
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raws.into_iter()
            .map(|fp| Ok(Fingerprint(arr(fp)?)))
            .collect()
    }

    /// Last known operation on the contact `fp`.
    fn contact_clock(&self, fp: Fingerprint) -> Result<Option<ContactClock>> {
        let row: Option<(i64, i64, Vec<u8>)> = self
            .conn()
            .query_row(
                "SELECT at, removed, writer FROM contact_clock WHERE fp = ?1",
                params![fp.0.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(map_err)?;
        row.map(|(at, removed, writer)| {
            Ok(ContactClock {
                at: to_u64(at),
                removed: removed != 0,
                writer: DeviceId(arr(writer)?),
            })
        })
        .transpose()
    }

    /// Records the last operation on the contact `fp` (`removed`:
    /// tombstone of a deletion).
    fn set_contact_clock(&self, fp: Fingerprint, clock: &ContactClock) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO contact_clock(fp, at, removed, writer) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(fp) DO UPDATE SET at = excluded.at, removed = excluded.removed, \
                 writer = excluded.writer",
                params![
                    fp.0.as_slice(),
                    to_i64(clock.at),
                    i64::from(clock.removed),
                    clock.writer.0.as_slice()
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Stores the rescue certificate of the contact `fp`, replacing any
    /// older one.
    fn put_contact_rescue(&self, fp: Fingerprint, cert: &RescueCert, at: u64) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO contact_rescue(fp, cert, at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(fp) DO UPDATE SET cert = excluded.cert, at = excluded.at",
                params![fp.0.as_slice(), ser(cert)?, to_i64(at)],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// The rescue certificate of the contact `fp`, if known.
    fn contact_rescue(&self, fp: Fingerprint) -> Result<Option<RescueCert>> {
        let raw: Option<Vec<u8>> = self
            .conn()
            .query_row(
                "SELECT cert FROM contact_rescue WHERE fp = ?1",
                params![fp.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)?;
        raw.map(|b| {
            postcard::from_bytes(&b).map_err(|_| CoreError::Store("corrupted rescue cert".into()))
        })
        .transpose()
    }

    /// Date of the last rescue sent to `fp` and the count of rescues sent
    /// since the contact last answered.
    fn rescue_send(&self, fp: Fingerprint) -> Result<Option<(u64, u8)>> {
        let row: Option<(i64, i64)> = self
            .conn()
            .query_row(
                "SELECT at, unanswered FROM rescue_sends WHERE fp = ?1",
                params![fp.0.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_err)?;
        Ok(row.map(|(at, n)| (to_u64(at), u8::try_from(n).unwrap_or(u8::MAX))))
    }

    /// Records the last rescue sent to `fp` and its unanswered count.
    fn put_rescue_send(&self, fp: Fingerprint, at: u64, unanswered: u8) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO rescue_sends(fp, at, unanswered) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(fp) DO UPDATE SET at = excluded.at, \
                 unanswered = excluded.unanswered",
                params![fp.0.as_slice(), to_i64(at), i64::from(unanswered)],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Records a rescue packet to `fp` and the messages it carries. Its
    /// status starts at `Pending`.
    fn insert_rescue_packet(
        &self,
        packet_id: PacketId,
        fp: Fingerprint,
        sent_at: u64,
        messages: &[MessageId],
    ) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO rescue_packets(packet_id, fp, sent_at, status) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    packet_id.0.as_slice(),
                    fp.0.as_slice(),
                    to_i64(sent_at),
                    MessageStatus::Pending as i64
                ],
            )
            .map_err(map_err)?;
        for m in messages {
            self.conn()
                .execute(
                    "INSERT OR IGNORE INTO rescue_packet_messages(packet_id, message_id) \
                     VALUES (?1, ?2)",
                    params![packet_id.0.as_slice(), m.0.as_slice()],
                )
                .map_err(map_err)?;
        }
        Ok(())
    }

    /// Sets the status of a rescue packet.
    fn set_rescue_packet_status(&self, packet_id: PacketId, status: MessageStatus) -> Result<()> {
        self.conn()
            .execute(
                "UPDATE rescue_packets SET status = ?2 WHERE packet_id = ?1",
                params![packet_id.0.as_slice(), status as i64],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// When `message_id` was last carried by a rescue packet
    /// (`messages.rescue_sent_at`), and the status of the latest rescue
    /// packet that carries it: `(None, None)` for a message never rescued.
    fn rescue_info(&self, message_id: MessageId) -> Result<(Option<u64>, Option<MessageStatus>)> {
        let sent_at: Option<i64> = self
            .conn()
            .query_row(
                "SELECT rescue_sent_at FROM messages WHERE message_id = ?1",
                params![message_id.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)?
            .flatten();
        let status: Option<i64> = self
            .conn()
            .query_row(
                "SELECT p.status FROM rescue_packets p \
                 JOIN rescue_packet_messages m ON m.packet_id = p.packet_id \
                 WHERE m.message_id = ?1 ORDER BY p.sent_at DESC, p.rowid DESC LIMIT 1",
                params![message_id.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)?;
        Ok((
            sent_at.map(to_u64),
            status.map(MessageStatus::from_i64).transpose()?,
        ))
    }

    /// The status of each rescue packet that carries `message_id`.
    fn rescue_packets_for_message(&self, message_id: MessageId) -> Result<Vec<MessageStatus>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT p.status FROM rescue_packets p \
                 JOIN rescue_packet_messages m ON m.packet_id = p.packet_id \
                 WHERE m.message_id = ?1 ORDER BY p.sent_at, p.rowid",
            )
            .map_err(map_err)?;
        let raw = stmt
            .query_map(params![message_id.0.as_slice()], |r| r.get::<_, i64>(0))
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raw.into_iter().map(MessageStatus::from_i64).collect()
    }

    /// Holds a rescued message from `fp`, carried by a copy that `sealer`
    /// sealed, until the contact is added back. A message already held is
    /// kept as is.
    fn hold_rescued(&self, fp: Fingerprint, held: &HeldRow, received_at: u64) -> Result<()> {
        self.conn()
            .execute(
                "INSERT OR IGNORE INTO rescue_held(message_id, fp, sent_at, body, received_at, \
                 sealer) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    held.id.0.as_slice(),
                    fp.0.as_slice(),
                    to_i64(held.sent_at),
                    held.body,
                    to_i64(received_at),
                    held.sealer.0.as_slice()
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// The messages held for `fp`, oldest `sent_at` first.
    fn held_for(&self, fp: Fingerprint) -> Result<Vec<HeldRow>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT message_id, sent_at, body, sealer FROM rescue_held WHERE fp = ?1 \
                 ORDER BY sent_at, rowid",
            )
            .map_err(map_err)?;
        let raw = stmt
            .query_map(params![fp.0.as_slice()], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raw.into_iter()
            .map(|(id, at, body, sealer)| {
                Ok(HeldRow {
                    id: MessageId(
                        id.try_into()
                            .map_err(|_| CoreError::Store("corrupted held id".into()))?,
                    ),
                    sent_at: to_u64(at),
                    body,
                    sealer: DeviceId(
                        sealer
                            .try_into()
                            .map_err(|_| CoreError::Store("corrupted held sealer".into()))?,
                    ),
                })
            })
            .collect()
    }

    /// Drops every message held for `fp`.
    fn drop_held(&self, fp: Fingerprint) -> Result<()> {
        self.conn()
            .execute(
                "DELETE FROM rescue_held WHERE fp = ?1",
                params![fp.0.as_slice()],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Marks the contact `fp` as having acknowledged one of my messages.
    fn set_ever_acked(&self, fp: Fingerprint) -> Result<()> {
        self.conn()
            .execute(
                "UPDATE contacts SET ever_acked = 1 WHERE fp = ?1",
                params![fp.0.as_slice()],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Notes that an authenticated packet came from the contact `fp` at
    /// `at` (`contacts.last_heard`, never moved back). No effect on a
    /// fingerprint that is not a contact (my own, a stranger).
    fn note_heard(&self, fp: Fingerprint, at: u64) -> Result<()> {
        self.conn()
            .execute(
                "UPDATE contacts SET last_heard = max(last_heard, ?2) WHERE fp = ?1",
                params![fp.0.as_slice(), to_i64(at)],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// `true` if the contact `fp` ever acknowledged one of my messages.
    fn ever_acked(&self, fp: Fingerprint) -> Result<bool> {
        Ok(self
            .conn()
            .query_row(
                "SELECT ever_acked FROM contacts WHERE fp = ?1",
                params![fp.0.as_slice()],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .map_err(map_err)?
            .unwrap_or(false))
    }

    /// Records when `message_id` was last covered by a rescue packet.
    fn set_rescue_sent_at(&self, message_id: MessageId, at: u64) -> Result<()> {
        self.conn()
            .execute(
                "UPDATE messages SET rescue_sent_at = ?2 WHERE message_id = ?1",
                params![message_id.0.as_slice(), to_i64(at)],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// `true` if the delivery carrying `packet_id` has already received its acknowledgement.
    fn delivery_acked(&self, packet_id: PacketId) -> Result<bool> {
        let n: i64 = self
            .conn()
            .query_row(
                "SELECT count(*) FROM deliveries WHERE packet_id = ?1 AND status = ?2",
                params![packet_id.0.as_slice(), MessageStatus::Received as i64],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        Ok(n > 0)
    }

    /// `true` if `packet_id` is one of my sent packets (a delivery).
    fn is_my_packet(&self, packet_id: PacketId) -> Result<bool> {
        let n: i64 = self
            .conn()
            .query_row(
                "SELECT count(*) FROM deliveries WHERE packet_id = ?1",
                params![packet_id.0.as_slice()],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        Ok(n > 0)
    }

    /// Messages of a contact shown at `now` (an ephemeral due is left
    /// out, `live_sql`), from oldest to newest.
    fn messages_with(&self, contact_fp: Fingerprint, now: u64) -> Result<Vec<MessageRow>> {
        let mut stmt = self
            .conn()
            .prepare(&format!(
                "SELECT id, contact_fp, direction, body, status, at, message_id, \
                 wire_id, reply_to, reply_ref, placeholder, ttl_secs, seen_at, expire_at, media \
                 FROM messages m WHERE contact_fp = ?1 AND {} ORDER BY at, id",
                live_sql(2)
            ))
            .map_err(map_err)?;
        let raws = stmt
            .query_map(params![contact_fp.0.as_slice(), to_i64(now)], message_raw)
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raws.into_iter().map(message_from_raw).collect()
    }

    /// The message with row id `id`, whatever its conversation.
    fn message_by_row(&self, id: i64) -> Result<Option<MessageRow>> {
        let raw = self
            .conn()
            .query_row(
                "SELECT id, contact_fp, direction, body, status, at, message_id, \
                 wire_id, reply_to, reply_ref, placeholder, ttl_secs, seen_at, expire_at, media \
                 FROM messages WHERE id = ?1",
                params![id],
                message_raw,
            )
            .optional()
            .map_err(map_err)?;
        raw.map(message_from_raw).transpose()
    }

    /// The message `message_id` of the conversation with `contact_fp`,
    /// shown at `now`; one of another conversation, or an ephemeral due,
    /// reads as absent.
    fn message_in(
        &self,
        contact_fp: Fingerprint,
        message_id: MessageId,
        now: u64,
    ) -> Result<Option<MessageRow>> {
        let raw = self
            .conn()
            .query_row(
                &format!(
                    "SELECT id, contact_fp, direction, body, status, at, message_id, \
                     wire_id, reply_to, reply_ref, placeholder, ttl_secs, seen_at, expire_at, media \
                     FROM messages m WHERE message_id = ?1 AND contact_fp = ?2 AND {}",
                    live_sql(3)
                ),
                params![
                    message_id.0.as_slice(),
                    contact_fp.0.as_slice(),
                    to_i64(now)
                ],
                message_raw,
            )
            .optional()
            .map_err(map_err)?;
        raw.map(message_from_raw).transpose()
    }

    /// All messages, in insertion order (history archive).
    fn all_messages(&self) -> Result<Vec<MessageRow>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT id, contact_fp, direction, body, status, at, message_id, \
                 wire_id, reply_to, reply_ref, placeholder, ttl_secs, seen_at, expire_at, media \
                 FROM messages ORDER BY id",
            )
            .map_err(map_err)?;
        let raws = stmt
            .query_map([], message_raw)
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raws.into_iter().map(message_from_raw).collect()
    }

    /// `true` if the packet is new, `false` if it was already seen.
    fn mark_seen(&self, packet_id: PacketId, at: u64) -> Result<bool> {
        let n = self
            .conn()
            .execute(
                "INSERT OR IGNORE INTO seen(packet_id, at) VALUES (?1, ?2)",
                params![packet_id.0.as_slice(), to_i64(at)],
            )
            .map_err(map_err)?;
        Ok(n == 1)
    }

    /// `true` if the packet has already been seen (without recording it).
    fn is_seen(&self, packet_id: PacketId) -> Result<bool> {
        let n: i64 = self
            .conn()
            .query_row(
                "SELECT count(*) FROM seen WHERE packet_id = ?1",
                params![packet_id.0.as_slice()],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        Ok(n > 0)
    }

    /// Deletes packets seen before `before`; returns the number of rows deleted.
    fn purge_seen(&self, before: u64) -> Result<usize> {
        self.conn()
            .execute("DELETE FROM seen WHERE at < ?1", params![to_i64(before)])
            .map_err(map_err)
    }

    /// Puts a packet in the send queue; no effect if it is already there.
    /// `reference`: for a receipt, the packet it acknowledges (`outbox.ref`).
    fn outbox_put(
        &self,
        packet_id: PacketId,
        bytes: &[u8],
        kind: Kind,
        expires_at: u64,
        now: u64,
        reference: Option<PacketId>,
    ) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO outbox(packet_id, bytes, kind, expires_at, created_at, ref)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(packet_id) DO NOTHING",
                params![
                    packet_id.0.as_slice(),
                    bytes,
                    kind as i64,
                    to_i64(expires_at),
                    to_i64(now),
                    reference.as_ref().map(|r| r.0.as_slice())
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Removes a packet from the queue; `true` if it was there.
    fn outbox_remove(&self, packet_id: PacketId) -> Result<bool> {
        let n = self
            .conn()
            .execute(
                "DELETE FROM outbox WHERE packet_id = ?1",
                params![packet_id.0.as_slice()],
            )
            .map_err(map_err)?;
        Ok(n > 0)
    }

    /// Unexpired packets (`expires_at >= now`), from oldest to newest.
    fn outbox_pending(&self, now: u64) -> Result<Vec<(PacketId, Vec<u8>)>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT packet_id, bytes FROM outbox WHERE expires_at >= ?1
                 ORDER BY created_at, rowid",
            )
            .map_err(map_err)?;
        let raws = stmt
            .query_map(params![to_i64(now)], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        raws.into_iter()
            .map(|(id, bytes)| Ok((PacketId(arr(id)?), bytes)))
            .collect()
    }

    /// Queued packets (`expires_at >= now`) that carry a message (a
    /// `messages` row) to a contact's device (`own = 0`) and still await
    /// its acknowledgement (`Pending` or `OnNetwork`), with the date they
    /// were queued; oldest first.
    fn outbox_awaiting_ack(&self, now: u64) -> Result<Vec<(Vec<u8>, u64)>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT o.bytes, o.created_at FROM outbox o \
                 JOIN deliveries d ON d.packet_id = o.packet_id \
                 JOIN messages m ON m.message_id = d.message_id \
                 WHERE o.expires_at >= ?1 AND d.own = 0 AND d.status IN (?2, ?3) \
                 ORDER BY o.created_at, o.rowid",
            )
            .map_err(map_err)?;
        let awaiting = params![
            to_i64(now),
            MessageStatus::Pending as i64,
            MessageStatus::OnNetwork as i64
        ];
        let rows = stmt
            .query_map(awaiting, |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        Ok(rows.into_iter().map(|(b, at)| (b, to_u64(at))).collect())
    }

    /// Deletes expired packets, except the deposited ones whose delivery
    /// still awaits its verdict (`OnNetwork`, spec §15.5) up to the nodes'
    /// ack grace (`expires_at + ACK_GRACE_SECS`): past it, no node can hold
    /// their ack any more, and they leave the queue unconfirmed, their
    /// delivery still `OnNetwork`. Returns the number of rows deleted.
    fn outbox_purge_expired(&self, now: u64) -> Result<usize> {
        let grace_start = now.saturating_sub(crate::packet::ACK_GRACE_SECS);
        self.conn()
            .execute(
                "DELETE FROM outbox WHERE expires_at < ?1 AND NOT ( \
                 expires_at >= ?3 AND deposited_at IS NOT NULL \
                 AND EXISTS (SELECT 1 FROM deliveries d \
                 WHERE d.packet_id = outbox.packet_id AND d.status = ?2))",
                params![
                    to_i64(now),
                    MessageStatus::OnNetwork as i64,
                    to_i64(grace_start)
                ],
            )
            .map_err(map_err)
    }

    /// Message linked to the packet identifier `packet_id`. Outgoing: via the
    /// `deliveries` table. Incoming: via the `inbound` table (never purged,
    /// unlike `seen`).
    fn message_by_packet(&self, packet_id: PacketId) -> Result<Option<MessageRow>> {
        const COLS: &str = "SELECT m.id, m.contact_fp, m.direction, m.body, m.status, m.at, \
                            m.message_id, m.wire_id, m.reply_to, m.reply_ref, m.placeholder, \
                            m.ttl_secs, m.seen_at, m.expire_at, m.media \
                            FROM messages m";
        let out = self
            .conn()
            .query_row(
                &format!(
                    "{COLS} JOIN deliveries d ON d.message_id = m.message_id \
                     WHERE d.packet_id = ?1 AND m.direction = ?2"
                ),
                params![packet_id.0.as_slice(), Direction::Out as i64],
                message_raw,
            )
            .optional()
            .map_err(map_err)?;
        let raw = match out {
            Some(r) => Some(r),
            None => self
                .conn()
                .query_row(
                    &format!(
                        "{COLS} JOIN inbound i ON i.message_id = m.message_id \
                         WHERE i.packet_id = ?1 AND m.direction = ?2"
                    ),
                    params![packet_id.0.as_slice(), Direction::In as i64],
                    message_raw,
                )
                .optional()
                .map_err(map_err)?,
        };
        raw.map(message_from_raw).transpose()
    }

    /// Deletes a contact, all its sessions and its packets in the send
    /// queue: my messages for it that never left (no deposit recorded nor
    /// tried: a deposited one stays for its verdict, `confirm_expired`), my
    /// card updates for its devices, my acknowledgements of its packets
    /// (messages, reactions, content set aside: the history is kept), and
    /// my reaction packets about the conversation, to it and to my other
    /// devices, with their deliveries, and the "seen" entries waiting for
    /// one of its messages (`pending_seen`). The `SyncSent` copies of my
    /// messages for my other devices stay in the queue. Their pending
    /// deliveries are the caller's (`core::contacts::delete_in`).
    fn delete_contact(&self, fp: Fingerprint) -> Result<()> {
        self.conn()
            .execute(
                "DELETE FROM outbox WHERE deposited_at IS NULL AND deposit_tried_at IS NULL \
                 AND packet_id IN (SELECT d.packet_id FROM deliveries d \
                  JOIN messages m ON m.message_id = d.message_id \
                  WHERE m.contact_fp = ?1 AND m.direction = ?2 AND d.own = 0)",
                params![fp.0.as_slice(), Direction::Out as i64],
            )
            .map_err(map_err)?;
        // Card updates have no message row: found by the contact's devices,
        // those of its stored card and those it has a session with (devices
        // it has since dropped).
        const CARD_UPDATES: &str = "DELETE FROM outbox WHERE packet_id IN \
             (SELECT d.packet_id FROM deliveries d \
              WHERE d.own = 0 AND d.device IN ({devices}) AND NOT EXISTS \
              (SELECT 1 FROM messages m WHERE m.message_id = d.message_id))";
        self.conn()
            .execute(
                &CARD_UPDATES.replace(
                    "{devices}",
                    "SELECT contact_device FROM sessions WHERE contact_fp = ?1",
                ),
                params![fp.0.as_slice()],
            )
            .map_err(map_err)?;
        let card_devices: Vec<DeviceId> = self
            .get_contact(fp)?
            .and_then(|c| crate::contact::ContactCard::decode(&c.card).ok())
            .map(|card| card.devices.certs.iter().map(|c| c.device.id()).collect())
            .unwrap_or_default();
        for device in card_devices {
            self.conn()
                .execute(
                    &CARD_UPDATES.replace("{devices}", "?1"),
                    params![device.0.as_slice()],
                )
                .map_err(map_err)?;
        }
        // An acknowledgement carries the identifier of the received message it confirms.
        let acks = {
            let mut stmt = self
                .conn()
                .prepare("SELECT packet_id, bytes FROM outbox WHERE kind = ?1")
                .map_err(map_err)?;
            stmt.query_map(params![Kind::Ack as i64], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?
        };
        for (id, bytes) in acks {
            let Some(acked) = Packet::decode(&bytes)
                .ok()
                .and_then(|p| p.payload.get(..16).map(<[u8; 16]>::try_from))
                .and_then(core::result::Result::ok)
            else {
                continue;
            };
            if self
                .message_by_packet(PacketId(acked))?
                .is_some_and(|m| m.contact_fp == fp && m.direction == Direction::In)
            {
                self.outbox_remove(PacketId(arr(id)?))?;
            }
        }
        // And those of its packets without a message row (reactions,
        // content set aside, cards), by the sender `inbound` recorded.
        self.conn()
            .execute(
                "DELETE FROM outbox WHERE kind = ?1 AND ref IN \
                 (SELECT packet_id FROM inbound WHERE contact_fp = ?2)",
                params![Kind::Ack as i64, fp.0.as_slice()],
            )
            .map_err(map_err)?;
        self.conn()
            .execute(
                "DELETE FROM sessions WHERE contact_fp = ?1",
                params![fp.0.as_slice()],
            )
            .map_err(map_err)?;
        // The key bundles' high marks stay (`contacts::delete_in` dates
        // them): an older card added back must not roll them back.
        self.delete_draft(fp)?;
        self.delete_contact_avatar(fp)?;
        self.delete_reactions_with(fp)?;
        self.drop_reaction_packets_with(fp)?;
        self.delete_pending_seen_with(fp)?;
        self.conn()
            .execute(
                "DELETE FROM contacts WHERE fp = ?1",
                params![fp.0.as_slice()],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Deletes a session.
    fn delete_session(
        &self,
        contact_fp: Fingerprint,
        device: DeviceId,
        session_id: &[u8; 16],
    ) -> Result<()> {
        self.conn()
            .execute(
                "DELETE FROM sessions WHERE contact_fp = ?1 AND contact_device = ?2 \
                 AND session_id = ?3",
                params![
                    contact_fp.0.as_slice(),
                    device.0.as_slice(),
                    session_id.as_slice()
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Deletes all sessions with a contact's device (revoked device).
    fn delete_sessions_for_device(&self, contact_fp: Fingerprint, device: DeviceId) -> Result<()> {
        self.conn()
            .execute(
                "DELETE FROM sessions WHERE contact_fp = ?1 AND contact_device = ?2",
                params![contact_fp.0.as_slice(), device.0.as_slice()],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// The `limit` most recent events, from oldest to newest.
    fn recent_events(&self, limit: usize) -> Result<Vec<(u64, Vec<u8>)>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT at, event FROM (SELECT id, at, event FROM transparency \
                 ORDER BY id DESC LIMIT ?1) ORDER BY id",
            )
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![to_i64(limit as u64)], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        Ok(rows.into_iter().map(|(a, e)| (to_u64(a), e)).collect())
    }

    /// A page of the log, newest first: up to `limit` rows older than the
    /// row id `before` (none: from the newest), as (id, at, event).
    /// `security_only` keeps the security and proof classes only.
    fn transparency_page(
        &self,
        limit: usize,
        before: Option<i64>,
        security_only: bool,
    ) -> Result<Vec<(i64, u64, Vec<u8>)>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT id, at, event FROM transparency \
                 WHERE id < ?1 AND (?2 = 0 OR class >= 1) ORDER BY id DESC LIMIT ?3",
            )
            .map_err(map_err)?;
        let rows = stmt
            .query_map(
                params![
                    before.unwrap_or(i64::MAX),
                    i64::from(security_only),
                    to_i64(limit as u64)
                ],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        Ok(rows
            .into_iter()
            .map(|(i, a, e)| (i, to_u64(a), e))
            .collect())
    }

    /// Appends a transparency event (postcard, opaque here), of no type
    /// and about no contact.
    fn append_event(
        &self,
        at: u64,
        packet_id: Option<PacketId>,
        class: LogClass,
        event: &[u8],
    ) -> Result<()> {
        self.append_event_as(at, packet_id, class, None, None, event)
    }

    /// Appends a transparency event (postcard, opaque here) of type `kind`,
    /// triggered by `contact` if any.
    fn append_event_as(
        &self,
        at: u64,
        packet_id: Option<PacketId>,
        class: LogClass,
        kind: Option<u32>,
        contact: Option<Fingerprint>,
        event: &[u8],
    ) -> Result<()> {
        // Monotonic purge clock, stored in `meta` (same transaction):
        // it never goes backwards and advances by at most LOG_PURGE_CLOCK_STEP_SECS
        // per event. Events dated far in the future
        // (misadjusted local clock) only advance it by 2 days each:
        // the log is not emptied. Trade-off: a low-activity log (fewer
        // than one event every 2 days) keeps its entries a bit longer than
        // 30 days, until activity lets the clock catch up (at
        // most the row caps); we prefer keeping too long to
        // losing a proof.
        let previous: Option<u64> = self.get_meta(META_LOG_PURGE_CLOCK)?;
        let clock = match previous {
            Some(p) => at.min(p.saturating_add(LOG_PURGE_CLOCK_STEP_SECS)).max(p),
            // First write (or database predating the clock): start from
            // the most recent existing entry, bounded in the same way.
            None => {
                let newest: Option<i64> = self
                    .conn()
                    .query_row("SELECT max(at) FROM transparency", [], |r| r.get(0))
                    .map_err(map_err)?;
                newest.map_or(at, |n| {
                    at.min(to_u64(n).saturating_add(LOG_PURGE_CLOCK_STEP_SECS))
                })
            }
        };
        if previous != Some(clock) {
            self.put_meta(META_LOG_PURGE_CLOCK, &clock)?;
        }
        // A date before the purge clock (spec B5) is brought up to it: no
        // date, wherever it came from, can make the next purge delete the
        // entry. A clock set back after an advance thus never purges the
        // new entries right away either.
        let at = at.max(clock);
        self.conn()
            .execute(
                "INSERT INTO transparency(at, packet_id, event, class, kind, contact) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    to_i64(at),
                    packet_id.map(|p| p.0.to_vec()),
                    event,
                    class as i64,
                    kind,
                    contact.map(|c| c.0.to_vec())
                ],
            )
            .map_err(map_err)?;
        // Bounded purge, on the same connection (hence in the same transaction).
        // The age applies to all classes, and to the route steps.
        let oldest = to_i64(clock.saturating_sub(LOG_MAX_AGE_SECS));
        self.conn()
            .execute("DELETE FROM transparency WHERE at < ?1", params![oldest])
            .map_err(map_err)?;
        self.conn()
            .execute("DELETE FROM route_steps WHERE at < ?1", params![oldest])
            .map_err(map_err)?;
        // Per-class cap: only the class of the added entry has grown. The
        // proof class has none: only its age purges it.
        let cap = match class {
            LogClass::Routine => LOG_MAX_ROWS,
            LogClass::Security => LOG_MAX_SECURITY_ROWS,
            LogClass::Proof => return Ok(()),
        };
        self.conn()
            .execute(
                "DELETE FROM transparency WHERE class = ?2 AND id <= \
                 (SELECT id FROM transparency WHERE class = ?2 \
                 ORDER BY id DESC LIMIT 1 OFFSET ?1)",
                params![to_i64(cap), class as i64],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// The newest entry of type `kind` about `contact` dated after
    /// `after`, as (id, event).
    fn latest_event_about(
        &self,
        contact: Fingerprint,
        kind: u32,
        after: u64,
    ) -> Result<Option<(i64, Vec<u8>)>> {
        self.conn()
            .query_row(
                "SELECT id, event FROM transparency WHERE contact = ?1 AND kind = ?2 \
                 AND at > ?3 ORDER BY id DESC LIMIT 1",
                params![contact.0.as_slice(), kind, to_i64(after)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_err)
    }

    /// Counts one more event on the entry `id`, which now reads `event`.
    fn bump_event(&self, id: i64, event: &[u8]) -> Result<()> {
        self.conn()
            .execute(
                "UPDATE transparency SET count = count + 1, event = ?2 WHERE id = ?1",
                params![id, event],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// The entries of type `kind` dated `since` or later, of every class,
    /// oldest first, as (at, event).
    fn events_of_kind(&self, kind: u32, since: u64) -> Result<Vec<(u64, Vec<u8>)>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT at, event FROM transparency WHERE kind = ?1 AND at >= ?2 ORDER BY id")
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![kind, to_i64(since)], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        Ok(rows.into_iter().map(|(a, e)| (to_u64(a), e)).collect())
    }

    /// Appends a route step of the packet `packet_id` (`step`: `RouteStep`
    /// as stored). A step on a node (`node` set) is kept once per packet,
    /// step and node: a refetch or a cross-check of the same packet on the
    /// same node adds nothing, the first date stays.
    fn add_route_step(
        &self,
        packet_id: PacketId,
        at: u64,
        step: u8,
        node: Option<&str>,
        size: Option<u32>,
    ) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO route_steps(packet_id, at, step, node, size) \
                 SELECT ?1, ?2, ?3, ?4, ?5 WHERE ?4 IS NULL OR NOT EXISTS ( \
                 SELECT 1 FROM route_steps WHERE packet_id = ?1 AND step = ?3 \
                 AND node = ?4)",
                params![
                    packet_id.0.as_slice(),
                    to_i64(at),
                    i64::from(step),
                    node,
                    size.map(i64::from)
                ],
            )
            .map_err(map_err)?;
        Ok(())
    }

    /// Whether `packet_id` carries a message: `(sent, received)`, sent if
    /// it is one of my deliveries, received if it is recorded in `inbound`.
    fn packet_has_message(&self, packet_id: PacketId) -> Result<(bool, bool)> {
        let (sent, received): (i64, i64) = self
            .conn()
            .query_row(
                "SELECT (SELECT count(*) FROM deliveries WHERE packet_id = ?1), \
                 (SELECT count(*) FROM inbound WHERE packet_id = ?1)",
                params![packet_id.0.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(map_err)?;
        Ok((sent > 0, received > 0))
    }

    /// Route steps of every packet of the message whose row is `row_id`
    /// (sent: through `deliveries`, with the recipient device and `own`;
    /// received: through `inbound`), by date then insertion order.
    fn route_of_message(&self, row_id: i64) -> Result<Vec<RouteRow>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT at, step, node, size, device, own FROM ( \
                 SELECT r.rowid AS seq, r.at, r.step, r.node, r.size, d.device, d.own \
                 FROM messages m JOIN deliveries d ON d.message_id = m.message_id \
                 JOIN route_steps r ON r.packet_id = d.packet_id WHERE m.id = ?1 \
                 UNION ALL \
                 SELECT r.rowid, r.at, r.step, r.node, r.size, NULL, 0 \
                 FROM messages m JOIN inbound i ON i.message_id = m.message_id \
                 JOIN route_steps r ON r.packet_id = i.packet_id WHERE m.id = ?1) \
                 ORDER BY at, seq",
            )
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![row_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<Vec<u8>>>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        rows.into_iter()
            .map(|(at, step, node, size, device, own)| {
                Ok(RouteRow {
                    at: to_u64(at),
                    step: u8::try_from(step).unwrap_or(u8::MAX),
                    node,
                    size: size.map(|s| u32::try_from(s).unwrap_or(u32::MAX)),
                    device: device.map(|d| arr(d).map(DeviceId)).transpose()?,
                    own: own != 0,
                })
            })
            .collect()
    }

    /// Messages with `contact`, oldest first, each with its delivery
    /// summary (spec §5.8; `None`: received, or no delivery to the contact).
    fn messages_with_delivery(
        &self,
        contact_fp: Fingerprint,
        now: u64,
    ) -> Result<Vec<(MessageRow, Option<DeliverySummary>)>> {
        summaries(
            self.conn(),
            "m.contact_fp = ?1",
            "m.at, m.id",
            "",
            "m.at, m.id",
            &[&contact_fp.0.as_slice()],
            now,
        )
    }

    /// `messages_with_delivery` for the rows `ids` (any contact), at most
    /// `SUMMARY_CHUNK` per query: the rows found, in no given order.
    fn deliveries_of(
        &self,
        ids: &[i64],
        now: u64,
    ) -> Result<Vec<(MessageRow, Option<DeliverySummary>)>> {
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(SUMMARY_CHUNK) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let args: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            out.extend(summaries(
                self.conn(),
                &format!("m.id IN ({marks})"),
                "m.id",
                "",
                "m.id",
                &args,
                now,
            )?);
        }
        Ok(out)
    }

    /// Sent messages to `contact` with a delivery to the contact, per
    /// state: `[pending, on_network, received, not_delivered, rescued]`.
    fn delivery_counts(&self, contact_fp: Fingerprint, now: u64) -> Result<[u32; 5]> {
        let mut stmt = self
            .conn()
            .prepare(&format!(
                "SELECT m.status, count(*) FROM messages m \
                 WHERE m.contact_fp = ?1 AND m.direction = ?2 AND {} AND EXISTS ( \
                 SELECT 1 FROM deliveries d WHERE d.message_id = m.message_id AND d.own = 0) \
                 GROUP BY m.status",
                live_sql(3)
            ))
            .map_err(map_err)?;
        let rows = stmt
            .query_map(
                params![contact_fp.0.as_slice(), Direction::Out as i64, to_i64(now)],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        let mut counts = [0u32; 5];
        for (status, n) in rows {
            let slot = match MessageStatus::from_i64(status)? {
                // An uploading message has no delivery yet: never listed.
                MessageStatus::Pending | MessageStatus::Uploading => 0,
                MessageStatus::OnNetwork => 1,
                MessageStatus::Received => 2,
                MessageStatus::NotDelivered => 3,
                MessageStatus::Rescued => 4,
            };
            counts[slot] = u32::try_from(n).unwrap_or(u32::MAX);
        }
        Ok(counts)
    }

    /// One page of the sent messages to `contact` in `state` that have a
    /// delivery to the contact, newest first.
    fn delivery_page(
        &self,
        contact_fp: Fingerprint,
        state: MessageStatus,
        limit: u32,
        offset: u32,
        now: u64,
    ) -> Result<Vec<(MessageRow, DeliverySummary)>> {
        let rows = summaries(
            self.conn(),
            "m.contact_fp = ?1 AND m.direction = 0 AND m.status = ?2",
            "m.at, m.id",
            "HAVING count(d.packet_id) > 0",
            "m.at DESC, m.id DESC LIMIT ?3 OFFSET ?4",
            &[
                &contact_fp.0.as_slice(),
                &(state as i64),
                &i64::from(limit),
                &i64::from(offset),
            ],
            now,
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|(m, s)| s.map(|s| (m, s)))
            .collect())
    }

    /// Delivery detail of the sent message `row_id`: its deliveries (to
    /// the contact, then to my devices) and the nodes that accepted its
    /// contact packets. `None` if unknown, received, or without any
    /// delivery to the contact.
    fn message_delivery(&self, row_id: i64, now: u64) -> Result<Option<MessageDeliveryDetail>> {
        let Some((message, Some(summary))) = summaries(
            self.conn(),
            "m.id = ?1",
            "m.id",
            "",
            "m.id",
            &[&row_id],
            now,
        )?
        .pop() else {
            return Ok(None);
        };
        let (deliveries, relays, own_copies) =
            deliveries_and_relays(self.conn(), message.message_id)?;
        let (rescue_sent_at, rescue_state) = self.rescue_info(message.message_id)?;
        let (auto_resends, auto_resent_at): (i64, Option<i64>) = self
            .conn()
            .query_row(
                "SELECT auto_resends, auto_resent_at FROM messages WHERE id = ?1",
                params![row_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(map_err)?;
        Ok(Some(MessageDeliveryDetail {
            row_id,
            contact: message.contact_fp,
            summary,
            deliveries,
            relays,
            own_copies,
            rescue_sent_at,
            rescue_state,
            auto_resends: u8::try_from(auto_resends).unwrap_or(u8::MAX),
            auto_resent_at: auto_resent_at.map(to_u64),
        }))
    }

    /// The state of the send whose packets carry `tie` as message
    /// identifier, from its deliveries to the contact (`SEND_STATE_SQL`);
    /// `None` without any.
    fn send_state(&self, tie: MessageId) -> Result<Option<MessageStatus>> {
        let state: Option<i64> = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {SEND_STATE_SQL} FROM deliveries d \
                     WHERE d.message_id = ?1 AND d.own = 0 HAVING count(*) > 0"
                ),
                params![tie.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_err)?;
        state.map(MessageStatus::from_i64).transpose()
    }

    /// The summary, deliveries and relays of the send whose packets carry
    /// `tie`, computed as `message_delivery` computes them for a message
    /// (its state from `send_state`). `None` without a delivery to the
    /// contact.
    fn send_detail(&self, tie: MessageId) -> Result<Option<SendDetail>> {
        let Some(state) = self.send_state(tie)? else {
            return Ok(None);
        };
        let agg = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {SUMMARY_AGG_SQL} FROM deliveries d \
                     LEFT JOIN outbox o ON o.packet_id = d.packet_id \
                     WHERE d.message_id = ?1 AND d.own = 0"
                ),
                params![tie.0.as_slice()],
                |r| summary_agg(r, 0),
            )
            .map_err(map_err)?;
        // A reaction's send: rescue copies never carry reactions.
        let Some(summary) = summary_from_agg(state, agg, None) else {
            return Ok(None);
        };
        let (deliveries, relays, own_copies) = deliveries_and_relays(self.conn(), tie)?;
        Ok(Some((summary, deliveries, relays, own_copies)))
    }

    /// Number of packets in the send queue that no node accepted yet and
    /// that have not expired (`expires_at >= now`), every sort.
    fn pending_count(&self, now: u64) -> Result<u32> {
        let n: i64 = self
            .conn()
            .query_row(
                "SELECT count(*) FROM outbox WHERE deposited_at IS NULL AND expires_at >= ?1",
                params![to_i64(now)],
                |r| r.get(0),
            )
            .map_err(map_err)?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// The packets of `pending_count`, classified (spec §5.7): my messages
    /// to a contact, then the other sorts.
    fn pending_packets(&self, now: u64) -> Result<PendingPackets> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT m.id, m.contact_fp, m.body, m.media, min(d.sealed_at), \
                 min(o.expires_at), \
                 count(*), \
                 (SELECT count(*) FROM deliveries d2 \
                  WHERE d2.message_id = m.message_id AND d2.own = 0), \
                 (SELECT count(*) FROM deliveries d3 \
                  WHERE d3.message_id = m.message_id AND d3.own = 0 AND d3.status IN (?2, ?3)), \
                 (SELECT count(*) FROM deliveries d4 \
                  JOIN outbox o4 ON o4.packet_id = d4.packet_id \
                  WHERE d4.message_id = m.message_id AND d4.own = 0 AND d4.status = ?5 \
                  AND o4.deposit_tried_at IS NOT NULL) \
                 FROM outbox o \
                 JOIN deliveries d ON d.packet_id = o.packet_id AND d.own = 0 \
                 JOIN messages m ON m.message_id = d.message_id AND m.direction = ?4 \
                 AND (m.expire_at IS NULL OR m.expire_at > ?1) \
                 WHERE o.deposited_at IS NULL AND o.expires_at >= ?1 \
                 GROUP BY m.id ORDER BY min(o.expires_at), m.id",
            )
            .map_err(map_err)?;
        type Raw = (
            i64,
            Vec<u8>,
            String,
            Option<Vec<u8>>,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        );
        let raws = stmt
            .query_map(
                params![
                    to_i64(now),
                    MessageStatus::OnNetwork as i64,
                    MessageStatus::Received as i64,
                    Direction::Out as i64,
                    MessageStatus::Pending as i64
                ],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<Raw>>>()
            .map_err(map_err)?;
        let count = |n: i64| u32::try_from(n).unwrap_or(u32::MAX);
        let mut out = PendingPackets::default();
        for (row_id, fp, body, media, sealed, expires, packets, devices, left, tried) in raws {
            out.packets = out.packets.saturating_add(count(packets));
            out.messages.push(PendingMessage {
                row_id,
                contact: Fingerprint(arr(fp)?),
                body,
                media: media
                    .map(|b| postcard::from_bytes(&b))
                    .transpose()
                    .map_err(|_| CoreError::Store("invalid media reference".into()))?,
                sealed_at: to_u64(sealed),
                expires_at: to_u64(expires),
                packets: count(packets),
                devices: count(devices),
                devices_left: count(left),
                devices_tried: count(tried),
            });
        }
        // Every other pending packet, with what classifies it: its kind,
        // its delivery (`own`), its shown message row, whether it carries a
        // message at all (`erased`: a tombstone, or a row due and hidden),
        // and the contact it concerns when known.
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT o.kind, d.packet_id IS NOT NULL, d.own, m.contact_fp, \
                 EXISTS (SELECT 1 FROM deleted_messages t WHERE t.message_id = d.message_id) \
                 OR EXISTS (SELECT 1 FROM messages mx WHERE mx.message_id = d.message_id), \
                 (SELECT mi.contact_fp FROM inbound i \
                  JOIN messages mi ON mi.message_id = i.message_id AND mi.direction = ?3 \
                  WHERE i.packet_id = o.ref LIMIT 1), \
                 (SELECT s.contact_fp FROM sessions s \
                  WHERE s.contact_device = d.device LIMIT 1), \
                 rs.packet_id IS NOT NULL, rs.contact_fp \
                 FROM outbox o \
                 LEFT JOIN reaction_sends rs ON rs.packet_id = o.packet_id \
                 LEFT JOIN deliveries d ON d.packet_id = o.packet_id \
                 LEFT JOIN messages m ON m.message_id = d.message_id AND m.direction = ?2 \
                 AND (m.expire_at IS NULL OR m.expire_at > ?1) \
                 WHERE o.deposited_at IS NULL AND o.expires_at >= ?1 \
                 AND NOT (d.own = 0 AND m.id IS NOT NULL)",
            )
            .map_err(map_err)?;
        type SyncRaw = (
            i64,
            bool,
            Option<bool>,
            Option<Vec<u8>>,
            Option<bool>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            bool,
            Option<Vec<u8>>,
        );
        let raws = stmt
            .query_map(
                params![to_i64(now), Direction::Out as i64, Direction::In as i64],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<SyncRaw>>>()
            .map_err(map_err)?;
        let mut sync: std::collections::BTreeMap<PendingKind, (u32, Vec<Fingerprint>)> =
            std::collections::BTreeMap::new();
        for (
            kind,
            delivered,
            own,
            row_contact,
            erased,
            ack_contact,
            device_contact,
            reaction,
            reaction_contact,
        ) in raws
        {
            let (kind, contact) = if reaction {
                (PendingKind::Reaction, reaction_contact)
            } else if kind == Kind::Ack as i64 {
                (PendingKind::Ack, ack_contact)
            } else if !delivered {
                // A queued message packet without a delivery: none is
                // written so today; counted with my devices' sync.
                (PendingKind::DeviceSync, None)
            } else if own == Some(true) {
                if row_contact.is_some() || erased == Some(true) {
                    (PendingKind::OwnCopy, row_contact)
                } else {
                    (PendingKind::DeviceSync, None)
                }
            } else if erased == Some(true) {
                // A message to the contact without its row: never shown as
                // what it is not (a card update), never with a text.
                (PendingKind::ErasedMessage, device_contact)
            } else {
                (PendingKind::CardUpdate, device_contact)
            };
            let entry = sync.entry(kind).or_default();
            entry.0 += 1;
            if let Some(fp) = contact {
                let fp = Fingerprint(arr(fp)?);
                if !entry.1.contains(&fp) {
                    entry.1.push(fp);
                }
            }
        }
        for (kind, (packets, mut contacts)) in sync {
            contacts.sort_by_key(|c| c.0);
            out.packets = out.packets.saturating_add(packets);
            out.sync.push(PendingSync {
                kind,
                packets,
                contacts,
            });
        }
        Ok(out)
    }

    /// The first `limit` events, in insertion order: `(at, event)`.
    fn events(&self, limit: usize) -> Result<Vec<(u64, Vec<u8>)>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT at, event FROM transparency ORDER BY id LIMIT ?1")
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![to_i64(limit as u64)], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        Ok(rows.into_iter().map(|(a, e)| (to_u64(a), e)).collect())
    }
}

impl Queries for Store {
    fn conn(&self) -> &Connection {
        &self.conn
    }

    fn noted(&self) -> &RefCell<Vec<(Fingerprint, i64)>> {
        &self.noted
    }
}

impl Queries for Tx<'_> {
    fn conn(&self) -> &Connection {
        self.conn
    }

    fn noted(&self) -> &RefCell<Vec<(Fingerprint, i64)>> {
        &self.noted
    }
}

type MessageRaw = (
    i64,
    Vec<u8>,
    i64,
    String,
    i64,
    i64,
    Vec<u8>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    i64,
    Option<u32>,
    Option<i64>,
    Option<i64>,
    Option<Vec<u8>>,
);

/// Columns `message_raw` reads, in order; the next one is the first after
/// them.
const MESSAGE_COLUMNS: usize = 15;

/// Ids per query of `Queries::deliveries_of`.
pub const SUMMARY_CHUNK: usize = 200;

/// `RouteStep::Deposited` as stored (`core::route`).
const ROUTE_STEP_DEPOSITED: i64 = 1;

/// The deliveries keyed on `message_id` (to the contact, then to my
/// devices, each group by sealing date), the nodes that accepted its
/// contact packets, and the count of its copies for my devices
/// (`Queries::message_delivery`, `Queries::send_detail`).
fn deliveries_and_relays(
    conn: &Connection,
    message_id: MessageId,
) -> Result<(Vec<DeviceDeliveryRow>, Vec<RelayHop>, OwnCopies)> {
    let mid = message_id.0;
    let mut stmt = conn
        .prepare(
            "SELECT device, own, status, sealed_at, deposited_at, node, acked_at, \
             expired_at, size FROM deliveries WHERE message_id = ?1 \
             ORDER BY own, sealed_at, rowid",
        )
        .map_err(map_err)?;
    type Raw = (
        Vec<u8>,
        bool,
        i64,
        i64,
        Option<i64>,
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    );
    let raws = stmt
        .query_map(params![mid.as_slice()], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<Raw>>>()
        .map_err(map_err)?;
    let mut deliveries = Vec::with_capacity(raws.len());
    let mut own_copies = OwnCopies::default();
    for (device, own, status, sealed, deposited, node, acked, expired, size) in raws {
        let state = MessageStatus::from_i64(status)?;
        if own {
            own_copies.total += 1;
            match state {
                // Never the state of a delivery.
                MessageStatus::Pending | MessageStatus::Uploading => own_copies.waiting += 1,
                MessageStatus::OnNetwork | MessageStatus::Rescued | MessageStatus::Received => {
                    own_copies.left += 1;
                }
                MessageStatus::NotDelivered => {}
            }
        }
        deliveries.push(DeviceDeliveryRow {
            device: DeviceId(arr(device)?),
            own,
            state,
            sealed_at: to_u64(sealed),
            deposited_at: deposited.map(to_u64),
            node,
            received_at: acked.map(to_u64),
            expired_at: expired.map(to_u64),
            size: size.map(|s| u32::try_from(s).unwrap_or(u32::MAX)),
        });
    }
    // Relays: the `Deposited` steps of the contact packets, or, for a
    // packet whose steps are purged, its delivery's first node.
    let mut stmt = conn
        .prepare(
            "SELECT node, min(at), max(size) FROM ( \
             SELECT r.node AS node, r.at AS at, d.size AS size FROM deliveries d \
             JOIN route_steps r ON r.packet_id = d.packet_id AND r.step = ?2 \
             WHERE d.message_id = ?1 AND d.own = 0 AND r.node IS NOT NULL \
             UNION ALL \
             SELECT d.node, d.deposited_at, d.size FROM deliveries d \
             WHERE d.message_id = ?1 AND d.own = 0 AND d.node IS NOT NULL \
             AND d.deposited_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM route_steps r \
             WHERE r.packet_id = d.packet_id AND r.step = ?2)) \
             GROUP BY node ORDER BY min(at), node",
        )
        .map_err(map_err)?;
    let relays = stmt
        .query_map(params![mid.as_slice(), ROUTE_STEP_DEPOSITED], |r| {
            Ok(RelayHop {
                node: r.get(0)?,
                at: to_u64(r.get(1)?),
                size: r
                    .get::<_, Option<i64>>(2)?
                    .map_or(0, |s| u32::try_from(s).unwrap_or(u32::MAX)),
            })
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;
    Ok((deliveries, relays, own_copies))
}

/// The aggregate columns of a send's deliveries `d` to the contact
/// (`own = 0`), with the send queue `o` left-joined on each packet: read
/// by `summary_agg`, mapped by `summary_from_agg`. Shared by `summaries`
/// (per message) and `Queries::send_detail` (per reaction tie).
const SUMMARY_AGG_SQL: &str = "count(d.packet_id), coalesce(sum(d.status = 3), 0), \
     coalesce(sum(d.status IN (1, 3)), 0), coalesce(sum(d.status = 0), 0), \
     min(d.sealed_at), min(d.deposited_at), min(d.acked_at), max(d.expired_at), \
     coalesce(sum(d.status = 0 AND o.deposit_tried_at IS NOT NULL), 0), \
     coalesce(sum(d.status = 1 AND o.packet_id IS NOT NULL), 0)";

/// Number of columns in `SUMMARY_AGG_SQL`.
const SUMMARY_AGG_COLUMNS: usize = 10;

/// The values of `SUMMARY_AGG_SQL`, in its order.
type SummaryAgg = (
    i64,
    i64,
    i64,
    i64,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    i64,
    i64,
);

/// Reads the `SUMMARY_AGG_SQL` columns of `r` from column `at`.
fn summary_agg(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<SummaryAgg> {
    Ok((
        r.get(at)?,
        r.get(at + 1)?,
        r.get(at + 2)?,
        r.get(at + 3)?,
        r.get(at + 4)?,
        r.get(at + 5)?,
        r.get(at + 6)?,
        r.get(at + 7)?,
        r.get(at + 8)?,
        r.get(at + 9)?,
    ))
}

/// The summary of a send in `state` from its aggregate; `None` without
/// any delivery to the contact. The latest expiry counts only once the
/// send is `NotDelivered`. `rescue_sent_at` is the message's column.
fn summary_from_agg(
    state: MessageStatus,
    agg: SummaryAgg,
    rescue_sent_at: Option<i64>,
) -> Option<DeliverySummary> {
    let (devices, received, left, pending, sealed, deposited, acked, expired, tried, awaiting) =
        agg;
    let count = |n: i64| u32::try_from(n).unwrap_or(u32::MAX);
    (devices > 0).then(|| DeliverySummary {
        state,
        sealed_at: sealed.map_or(0, to_u64),
        deposited_at: deposited.map(to_u64),
        received_at: acked.map(to_u64),
        expired_at: expired
            .filter(|_| state == MessageStatus::NotDelivered)
            .map(to_u64),
        devices: count(devices),
        devices_received: count(received),
        devices_left: count(left),
        devices_tried: count(tried),
        devices_pending: count(pending),
        awaiting_verdict: awaiting > 0,
        rescue_sent_at: rescue_sent_at.map(to_u64),
    })
}

/// The condition, on `messages m`, that a row is shown at the date bound
/// to parameter `?{index}`: not ephemeral, or not due yet. A due row is
/// hidden before the sweep erases it (`core::ephemeral`).
pub(crate) fn live_sql(index: usize) -> String {
    format!("(m.expire_at IS NULL OR m.expire_at > ?{index})")
}

/// The delivery summary query of spec §5.8: messages matching `filter`,
/// each with the aggregate of its deliveries to the contact (`own = 0`;
/// a received message joins none), grouped per message. `group` lists
/// columns that identify a message (`m.id` among them); giving the order's
/// columns lets one sort serve both the grouping and the order.
fn summaries(
    conn: &Connection,
    filter: &str,
    group: &str,
    having: &str,
    order: &str,
    args: &[&dyn rusqlite::ToSql],
    now: u64,
) -> Result<Vec<(MessageRow, Option<DeliverySummary>)>> {
    // `now` binds after `args`: numbered past them.
    let live = live_sql(args.len() + 1);
    let now = to_i64(now);
    let mut all: Vec<&dyn rusqlite::ToSql> = args.to_vec();
    all.push(&now);
    let sql = format!(
        "SELECT m.id, m.contact_fp, m.direction, m.body, m.status, m.at, m.message_id, \
         m.wire_id, m.reply_to, m.reply_ref, m.placeholder, m.ttl_secs, m.seen_at, m.expire_at, m.media, \
         {SUMMARY_AGG_SQL}, m.rescue_sent_at \
         FROM messages m \
         LEFT JOIN deliveries d ON d.message_id = m.message_id AND d.own = 0 AND m.direction = 0 \
         LEFT JOIN outbox o ON o.packet_id = d.packet_id \
         WHERE ({filter}) AND {live} GROUP BY {group} {having} ORDER BY {order}"
    );
    let mut stmt = conn.prepare_cached(&sql).map_err(map_err)?;
    let raws = stmt
        .query_map(all.as_slice(), |r| {
            Ok((
                message_raw(r)?,
                summary_agg(r, MESSAGE_COLUMNS)?,
                r.get::<_, Option<i64>>(MESSAGE_COLUMNS + SUMMARY_AGG_COLUMNS)?,
            ))
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<(MessageRaw, SummaryAgg, Option<i64>)>>>()
        .map_err(map_err)?;
    raws.into_iter()
        .map(|(raw, agg, rescue_sent_at)| {
            let message = message_from_raw(raw)?;
            let summary = summary_from_agg(message.status, agg, rescue_sent_at);
            Ok((message, summary))
        })
        .collect()
}

fn message_raw(r: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRaw> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
        r.get(12)?,
        r.get(13)?,
        r.get(14)?,
    ))
}

fn message_from_raw(
    (
        id,
        fp,
        dir,
        body,
        st,
        at,
        mid,
        wire,
        reply_to,
        reply_ref,
        placeholder,
        ttl,
        seen,
        expire,
        media,
    ): MessageRaw,
) -> Result<MessageRow> {
    Ok(MessageRow {
        id,
        contact_fp: Fingerprint(arr(fp)?),
        direction: Direction::from_i64(dir)?,
        body,
        status: MessageStatus::from_i64(st)?,
        at: to_u64(at),
        message_id: MessageId(arr(mid)?),
        wire_id: wire.map(arr).transpose()?,
        reply_to: reply_to.map(|b| arr(b).map(MessageId)).transpose()?,
        reply_ref: reply_ref
            .map(|b| postcard::from_bytes(&b))
            .transpose()
            .map_err(|_| CoreError::Store("invalid reply reference".into()))?,
        placeholder: placeholder != 0,
        ttl_secs: ttl,
        seen_at: seen.map(to_u64),
        expire_at: expire.map(to_u64),
        media: media
            .map(|b| postcard::from_bytes(&b))
            .transpose()
            .map_err(|_| CoreError::Store("invalid media reference".into()))?,
    })
}

type ContactRaw = (Vec<u8>, Vec<u8>, String, bool);

fn contact_raw(r: &rusqlite::Row<'_>) -> rusqlite::Result<ContactRaw> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
}

fn contact_from_raw((fp, card, alias, verified): ContactRaw) -> Result<ContactRow> {
    Ok(ContactRow {
        fp: Fingerprint(arr(fp)?),
        card,
        alias,
        verified,
    })
}

fn query_sessions(
    conn: &Connection,
    tail: &str,
    p: impl rusqlite::Params,
) -> Result<Vec<SessionRow>> {
    let sql = format!(
        "SELECT contact_device, contact_fp, session_id, state, mailbox_secret, ad, \
         pending_initial, last_rx, created_at FROM sessions {tail}"
    );
    let mut stmt = conn.prepare(&sql).map_err(map_err)?;
    let raws = stmt
        .query_map(p, |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, Vec<u8>>(4)?,
                r.get::<_, Vec<u8>>(5)?,
                r.get::<_, Option<Vec<u8>>>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;
    raws.into_iter()
        .map(|(dev, fp, sid, state, ms, ad, pi, rx, cr)| {
            Ok(SessionRow {
                contact_device: DeviceId(arr(dev)?),
                contact_fp: Fingerprint(arr(fp)?),
                session_id: arr(sid)?,
                state,
                mailbox_secret: arr(ms)?,
                ad,
                pending_initial: pi,
                last_rx: to_u64(rx),
                created_at: to_u64(cr),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
