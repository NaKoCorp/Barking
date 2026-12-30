//! Transparency log: what the core did, and what the
//! intermediaries could see of it (spec §8). Local only.

use crate::identity::device::DeviceId;
use crate::identity::root::Fingerprint;
use crate::mailbox::MailboxId;
use crate::media::MediaProviderId;
use crate::packet::{PacketId, Tier};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransparencyEvent {
    SessionEstablished {
        contact: Fingerprint,
        device: DeviceId,
        initiator: bool,
        post_quantum: bool,
    },
    PacketSealed {
        packet_id: PacketId,
        tier: Tier,
        size: u32,
        mailbox: MailboxId,
        expires_at: u32,
        recipient_device: DeviceId,
        /// First message of a session (introduction mailbox).
        first_contact: bool,
    },
    PacketOpened {
        packet_id: PacketId,
        sender: Fingerprint,
        transport: String,
        /// The packet opened a session (introduction mailbox).
        first_contact: bool,
    },
    AckEmitted {
        for_packet: PacketId,
    },
    AckVerified {
        for_packet: PacketId,
    },
    DecryptFailed {
        packet_id: PacketId,
        reason: String,
    },
    DuplicateIgnored {
        packet_id: PacketId,
    },
    ContactKeyChanged {
        alias: String,
        old: Fingerprint,
        new: Fingerprint,
    },
    /// Frame rejected at reassembly; `reason` is a fixed text.
    FrameRejected {
        reason: String,
    },
    /// Administrator side: a new device was linked to my account.
    DeviceLinked {
        device: DeviceId,
        name: String,
    },
    /// New device side: the linking is finished.
    LinkFinished {
        device_count: u32,
        contacts: u32,
    },
    /// Synchronisation content received from one of my devices and applied.
    SyncApplied {
        kind: SyncKind,
    },
    /// Synchronisation copy not sent: too large for a packet.
    SyncSkipped {
        kind: SyncKind,
    },
    /// Card of a contact replaced by a new device list:
    /// `added` devices added, `removed` removed. `alias`: that of the
    /// contact at the time of the update (empty: none).
    ContactCardUpdated {
        contact: Fingerprint,
        alias: String,
        added: u32,
        removed: u32,
    },
    /// New device side: `count` history messages imported
    /// during the linking (offline archive).
    HistoryImported {
        count: u32,
    },
    /// My device list changed, received from one of my devices
    /// (`SyncDevices`): `added` devices added, `removed` removed.
    /// Added last: the order of the variants is the stored format.
    OwnDevicesUpdated {
        added: u32,
        removed: u32,
    },
    /// Deposits on a node: `node` is the short identifier (8 base32
    /// characters), never a mailbox or an address. Added last.
    NodeDeposit {
        node: String,
        count: u32,
        refused: u32,
    },
    /// Fetch on a node: `mailboxes` mailboxes fetched, `received` items
    /// received. Added last.
    NodeFetch {
        node: String,
        mailboxes: u32,
        received: u32,
    },
    /// A node was set aside by the client's scoring (`node` is the short
    /// identifier, never an address). Added last.
    NodeAvoided {
        node: String,
        reason: AvoidReason,
    },
    /// A packet was not sealed for one device of a contact (or of mine):
    /// its published keys are unusable. The other devices still get
    /// theirs. Added last.
    SealSkipped {
        contact: Fingerprint,
        device: DeviceId,
    },
    /// The root key was sent to another of my devices; it stays here until
    /// that device acknowledges it. Added last.
    AdminTransferStarted {
        device: DeviceId,
    },
    /// The root key was received by `device` and erased here. Added last.
    AdminTransferred {
        device: DeviceId,
    },
    /// The root key arrived from another of my devices. Added last.
    AdminReceived,
    /// A newer device list signed by my root no longer contains this device:
    /// it is removed from my account, its root key (if any) erased. Added last.
    ThisDeviceRemoved {
        version: u64,
    },
    /// Administrator side: my device `device` (`name`) was removed from my
    /// list, which went to my devices and contacts. Added last.
    DeviceRemoved {
        device: DeviceId,
        name: String,
    },
    /// Administrator side: my device `device` (`name`) asked to leave my
    /// account (`RemoveMe`) and was removed. Added last.
    RemoveRequested {
        device: DeviceId,
        name: String,
    },
    /// `count` messages deleted from this device: `cancelled` of them
    /// before any packet to the contact left it (nobody receives them),
    /// `already_left` with at least one packet already on the network or
    /// received (the contact still receives them). No content, no
    /// contact. Added last.
    MessagesDeleted {
        count: u32,
        cancelled: u32,
        already_left: u32,
        /// Deleted on another of my devices (`SyncDelete`). Added after the
        /// other fields: an entry stored before it ends there and reads as
        /// `false` (`trailing_flag`).
        #[serde(deserialize_with = "trailing_flag")]
        from_other_device: bool,
    },
    /// An authenticated content of kind `kind`, which this version does not
    /// know, was acknowledged and set aside. No content. Added last.
    UnknownContent {
        packet_id: PacketId,
        kind: u16,
    },
    /// The user blocked a node (`id_short`: the short identifier, never an
    /// address): it is no longer contacted. Added last.
    NodeBlocked {
        id_short: String,
    },
    /// The user unblocked a node. Added last.
    NodeUnblocked {
        id_short: String,
    },
    /// A contact invite (my card) was sealed for the devices of `contact`
    /// still waiting for a first answer. No name, no content. Added last.
    InviteSent {
        contact: Fingerprint,
    },
    /// An invite from `contact`, who is not a contact, created or updated a
    /// pending request. Nothing was sent back. Added last.
    ContactRequestReceived {
        contact: Fingerprint,
    },
    /// The pending request of `contact` was closed (`how`). Added last.
    ContactRequestResolved {
        contact: Fingerprint,
        how: RequestResolution,
    },
    /// GIFs from `provider` were turned on (`enabled`) or off, on this
    /// device or, `remote`, on another of my devices (received by
    /// synchronization). Added last.
    GifConsent {
        provider: u8,
        enabled: bool,
        remote: bool,
        /// The device that made the change, with its name then (empty if
        /// it had none). Added after the other fields: an entry stored
        /// before it ends there and reads as `None` (`trailing_default`).
        #[serde(deserialize_with = "trailing_default")]
        by: Option<(DeviceId, String)>,
    },
    /// A rescue certificate received from `from` was not attested by the root
    /// of the card I hold for it: not kept. No content. Added last.
    RescueKeyRefused {
        from: Fingerprint,
    },
    /// A rescue copy was sealed and queued for the rescue device of `to`, a
    /// contact that has not acknowledged my messages for two days: my card
    /// and `messages` of those messages. No relay has it yet. No content. Added last.
    RescueSent {
        to: Fingerprint,
        messages: u8,
    },
    /// A rescue copy from `from` was taken in: its messages recorded in the
    /// conversation (`outcome` = [`RESCUE_RECORDED`], `from` is a contact),
    /// or held with its request (`outcome` = [`RESCUE_HELD`]). A copy
    /// dropped is never logged. No content. Added last.
    RescueReceived {
        from: Fingerprint,
        outcome: u8,
    },
    /// My contacts backup was stored on `nodes` nodes, as an encrypted
    /// block of `size_bucket` bytes. No content. Added last.
    BackupWritten {
        size_bucket: u32,
        nodes: u8,
    },
    /// My contacts backup was turned off and its deletion asked of the
    /// nodes. Added last.
    BackupDeleted,
    /// Device `device` of `contact` sent the new key bundle it publishes
    /// for first messages (`BundleUpdate`), accepted: new sessions with it
    /// use it (`contact` my own fingerprint for one of my devices).
    /// Routine: a contact can send them at will, logged at most once per
    /// contact and hour. Added last.
    BundleUpdated {
        contact: Fingerprint,
        device: DeviceId,
    },
    /// My card was not sent to `contact`: too large for a packet. Added last.
    CardSkipped {
        contact: Fingerprint,
    },
    /// A message to `contact` that no device of theirs confirmed was sealed
    /// again by the automatic pass, its `attempt`-th automatic resend (of
    /// 3). Same message identifier; no content. Added last.
    AutoResent {
        contact: Fingerprint,
        attempt: u8,
    },
    /// The automatic pass stopped resending to `contact` (`reason`): a
    /// message reached its three attempts, or the contact is silent. Added
    /// last.
    AutoResendStopped {
        contact: Fingerprint,
        reason: AutoResendStop,
    },
    /// An invitation to `contact`, not accepted before the packets of its
    /// last attempt expired, was sealed again by the automatic pass, its
    /// `attempt`-th automatic resend (of 3). Same message identifier: a
    /// recipient who holds it already sees nothing. Added last.
    AutoReinvited {
        contact: Fingerprint,
        attempt: u8,
    },
    /// The attachments of a message to `contact` were encrypted and stored
    /// on `nodes` nodes until `expires_at` (spec partie B): `kind` the
    /// `MediaKind` of the first, `bytes_before` their size before
    /// compression, `bytes_after` the size sent, `stripped` the metadata
    /// removed (`attachment::STRIPPED_*` bits), `again` a re-upload. No
    /// key, chunk, node address nor file name. Routine, at most once per
    /// contact and hour (`log_per_contact`). Added last.
    AttachmentStored {
        contact: Fingerprint,
        kind: u8,
        nodes: u8,
        expires_at: u64,
        bytes_before: u64,
        bytes_after: u64,
        stripped: u8,
        again: bool,
    },
    /// An attachment sent to `contact` was erased from its `nodes` nodes:
    /// every expected device confirmed it. Routine, at most once per
    /// contact and hour. Added last.
    AttachmentErased {
        contact: Fingerprint,
        nodes: u8,
    },
    /// A moderation bulletin was accepted (anti-abuse spec §6.6): its date,
    /// and how many exclusions it added and lifted. No entry, no
    /// fingerprint. Routine. Added last.
    BulletinAccepted {
        issued_at: u64,
        added: u32,
        removed: u32,
    },
    /// The bulletin applied is past its expiry: it keeps applying, and no
    /// newer one reached this device. Once per bulletin. Routine. Added last.
    BulletinStale {
        issued_at: u64,
    },
}

/// Why automatic resends to a contact stopped (`AutoResendStopped`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoResendStop {
    /// A message was sent again automatically three times without an
    /// answer: it now waits for a manual Retry.
    Cap,
    /// Nothing came from the contact for 30 days.
    Silent,
}

/// `RescueReceived::outcome`: the messages of a contact's rescue copy were
/// recorded in the conversation.
pub const RESCUE_RECORDED: u8 = 0;
/// `RescueReceived::outcome`: the rescue copy of someone who is not a
/// contact went to its request, its messages held unread.
pub const RESCUE_HELD: u8 = 1;

/// How a pending contact request was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestResolution {
    /// Accepted (`Core::accept_request`): its held packets were replayed.
    Accepted,
    /// Refused: the request and its packets were deleted.
    Refused,
    /// The sender was blocked.
    Blocked,
    /// No new packet for `REQUEST_RETENTION_SECS` (30 days): deleted, with
    /// its packets.
    Expired,
    /// The sender was added as a contact (here or on another of my
    /// devices): its held packets were replayed.
    AddedDirectly,
    /// Never opened, it gave its place to a new sender's request in a full
    /// list (spec B8): deleted, with its packets. Appended last: the stored
    /// tags of the variants above do not move.
    Evicted,
}

/// A `bool` added at the end of a stored variant. The log stores postcard,
/// which is positional: an entry written before the field was added has no
/// byte left for it and reads as `false`, so old rows stay readable.
fn trailing_flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(bool::deserialize(d).unwrap_or(false))
}

/// A field added at the end of a variant: absent from an entry stored
/// before it, it reads as its default.
fn trailing_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(T::deserialize(d).unwrap_or_default())
}

/// Why a node was set aside.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AvoidReason {
    /// A message deposited there was lost.
    MessageLost,
    /// The node kept failing to answer.
    Unreachable,
}

/// Type of synchronisation between my devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncKind {
    Sent,
    Contact,
    Devices,
    /// The root key (admin transfer).
    Admin,
    /// My emoji reactions on a message. Added last.
    Reaction,
    /// Messages I deleted on another device (`SyncDelete`). Added last.
    Delete,
    /// Ephemeral messages shown on another device (`SyncSeen`). Added last.
    Seen,
    /// My GIF settings (`SyncGifSettings`). Added last.
    GifSettings,
}

impl SyncKind {
    /// Displayed name: "sent message", "contact", "device list".
    pub fn label(self) -> &'static str {
        match self {
            SyncKind::Sent => "sent message",
            SyncKind::Contact => "contact",
            SyncKind::Devices => "device list",
            SyncKind::Admin => "admin key",
            SyncKind::Reaction => "reaction",
            SyncKind::Delete => "deletion",
            SyncKind::Seen => "seen",
            SyncKind::GifSettings => "GIF settings",
        }
    }
}

/// What any relay reads in the plaintext header of a packet.
const RELAYS_SEE: &str = "Relays see: the size, the type (message or acknowledgement), \
    the hop count, a packet identifier, the mailbox, the expiry.";

/// What relays do not see (real identity, real recipient, content).
const RELAYS_DONT_SEE: &str = "They do not see: who you are, whom you are writing to, the content.";

/// Variant for a first message: the introduction mailbox designates the recipient.
const RELAYS_DONT_SEE_FIRST: &str = "They see neither who you are nor the content. But \
    anyone who has the recipient's contact card can tell that this is a first \
    message for that person.";

/// Message / acknowledgement link, visible to relays.
const ACK_LINK: &str = "The packet identifier lets relays link a message to its \
    acknowledgement, and the acknowledgement reuses the message's mailbox: they can therefore link \
    the two, without learning anyone's real identity.";

fn tier_label(tier: Tier) -> &'static str {
    match tier {
        Tier::S => "small",
        Tier::M => "medium",
        Tier::L => "large",
    }
}

/// Class of a log entry (column `class`): what may evict it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogClass {
    /// Regular entry, subject to the `LOG_MAX_ROWS` cap.
    Routine = 0,
    /// Security entry (an established session, a contact's new card, a
    /// finished linking...), subject to the separate
    /// `LOG_MAX_SECURITY_ROWS` cap. A contact can trigger some of them:
    /// those are throttled per contact (`log_per_contact`).
    Security = 1,
    /// Proof (spec B5): only my actions or my root's create one. Purged by
    /// age only, never by row count, so no third party can flush it.
    Proof = 2,
}

/// Stored type of a `SessionEstablished` entry (column `kind`).
pub const KIND_SESSION_ESTABLISHED: u32 = 0;
/// Stored type of a `ContactKeyChanged` entry (column `kind`).
pub const KIND_CONTACT_KEY_CHANGED: u32 = 7;
/// Stored type of a `ContactCardUpdated` entry (column `kind`).
pub const KIND_CONTACT_CARD_UPDATED: u32 = 13;
/// Stored type of a `BundleUpdated` entry (column `kind`).
pub const KIND_BUNDLE_UPDATED: u32 = 39;

impl TransparencyEvent {
    /// Class of the entry (spec B5). Proof: a changed contact key, a device
    /// linked to or removed from my account, my device list updated, the
    /// root key handed over, this device removed. Security: an established
    /// session, a contact's updated device list, a finished linking, the
    /// root key received, a removal asked by one of my devices. The
    /// others are routine (a third party can trigger them in bulk).
    pub fn class(&self) -> LogClass {
        match self {
            Self::ContactKeyChanged { .. }
            | Self::DeviceLinked { .. }
            | Self::DeviceRemoved { .. }
            | Self::OwnDevicesUpdated { .. }
            | Self::AdminTransferred { .. }
            | Self::ThisDeviceRemoved { .. } => LogClass::Proof,
            Self::SessionEstablished { .. }
            | Self::LinkFinished { .. }
            | Self::ContactCardUpdated { .. }
            | Self::AdminReceived
            | Self::RemoveRequested { .. } => LogClass::Security,
            _ => LogClass::Routine,
        }
    }

    /// Shown as a security entry: of the security or proof class.
    pub fn is_security(&self) -> bool {
        self.class() != LogClass::Routine
    }

    /// Stored type of the entry (column `kind`): the index of its variant,
    /// the first field of its postcard form. The variants are only ever
    /// added last, so an index never changes.
    pub fn kind(&self) -> u32 {
        postcard::to_allocvec(self)
            .ok()
            .and_then(|b| postcard::take_from_bytes::<u32>(&b).ok().map(|(k, _)| k))
            .unwrap_or(u32::MAX)
    }

    /// English text intended for the user. Never includes message
    /// text (events do not carry any).
    pub fn describe(&self) -> String {
        match self {
            Self::SessionEstablished {
                contact,
                device,
                initiator,
                post_quantum,
            } => {
                let role = if *initiator {
                    "You opened"
                } else {
                    "Your contact opened"
                };
                let crypto = if *post_quantum {
                    "also protected against quantum computers"
                } else {
                    "without post-quantum protection"
                };
                format!(
                    "{role} a session with contact {contact} (device {}), {crypto}.",
                    hex(&device.0[..4])
                )
            }
            Self::PacketSealed {
                tier,
                size,
                expires_at,
                first_contact,
                ..
            } => {
                let (mailbox, hidden) = if *first_contact {
                    (
                        "First message of a session: the introduction mailbox \
                         is computed from the public keys (signing and key \
                         agreement) of the recipient device and the day.",
                        RELAYS_DONT_SEE_FIRST,
                    )
                } else {
                    (
                        "The mailbox is temporary: it changes every day and does not \
                         reveal your contact's real identity.",
                        RELAYS_DONT_SEE,
                    )
                };
                format!(
                    "Encrypted packet of {size} bytes ({} tier), expires on {}. {mailbox} \
                     {RELAYS_SEE} {hidden}",
                    tier_label(*tier),
                    format_utc(*expires_at)
                )
            }
            Self::PacketOpened {
                sender,
                transport,
                first_contact,
                ..
            } => {
                let (intro, hidden) = if *first_contact {
                    (
                        " It opened a session: it arrived in your introduction \
                         mailbox, computed from the public keys (signing and key \
                         agreement) of your device and the day.",
                        RELAYS_DONT_SEE_FIRST,
                    )
                } else {
                    ("", RELAYS_DONT_SEE)
                };
                format!(
                    "Packet received via {transport} and decrypted: it comes from {sender}.{intro} \
                     The relays that carried it were able to read its header. {RELAYS_SEE} \
                     {hidden}"
                )
            }
            Self::AckEmitted { for_packet } => format!(
                "Acknowledgement published for packet {}. {RELAYS_SEE} {ACK_LINK} \
                 The acknowledgement secret lets them delete their copies.",
                hex(&for_packet.0[..4])
            ),
            Self::AckVerified { for_packet } => format!(
                "Your packet {} has arrived: the acknowledgement has been verified. \
                 {RELAYS_SEE} {ACK_LINK}",
                hex(&for_packet.0[..4])
            ),
            Self::DecryptFailed { packet_id, reason } => format!(
                "Packet {} could not be decrypted ({reason}). It was ignored. \
                 {RELAYS_SEE} They do not know whether it was read.",
                hex(&packet_id.0[..4])
            ),
            Self::DuplicateIgnored { packet_id } => format!(
                "Packet {} already received: the copy was ignored. \
                 Relays may carry several copies of it; this is normal.",
                hex(&packet_id.0[..4])
            ),
            Self::ContactKeyChanged { alias, old, new } => format!(
                "Warning: the key of {alias} has changed (old fingerprint {old}, \
                 new {new}). Check the safety number with this person \
                 before continuing."
            ),
            Self::FrameRejected { reason } => format!(
                "Frame rejected ({reason}): it does not match the announced packet. \
                 The packet was not reassembled; the sender will resend it."
            ),
            Self::DeviceLinked { name, .. } => format!(
                "New device \"{name}\" linked to your account. \
                 Your contacts will receive your new device list."
            ),
            Self::LinkFinished {
                device_count,
                contacts,
            } => format!(
                "This device is now linked to your account ({device_count} devices, \
                 {contacts} contacts copied). The root key was not copied."
            ),
            Self::SyncApplied { kind } => {
                format!("Synchronized from one of your devices: {}.", kind.label())
            }
            Self::SyncSkipped { kind } => format!(
                "Copy to your other devices not sent ({}): too large. \
                 Your devices may differ on this point.",
                kind.label()
            ),
            Self::ContactCardUpdated {
                contact,
                alias,
                added,
                removed,
            } => format!(
                "{} updated their device list (+{added}, \u{2212}{removed}). \
                 Messages will also be encrypted for their new devices.",
                if alias.is_empty() {
                    contact.to_string()
                } else {
                    alias.clone()
                }
            ),
            Self::HistoryImported { count } => format!(
                "{count} history messages copied from your other device. \
                 They did not pass through any node."
            ),
            Self::OwnDevicesUpdated { added, removed } => {
                format!("Your device list has changed (+{added}, \u{2212}{removed}).")
            }
            Self::NodeDeposit {
                node,
                count,
                refused,
            } => format!(
                "{count} packets deposited on node {node} ({refused} refused). \
                 The node sees the mailbox, the size, the time and your IP address; \
                 not the content."
            ),
            Self::NodeFetch {
                node,
                mailboxes,
                received,
            } => format!(
                "Mailboxes fetched from node {node}: {mailboxes} mailboxes, {received} items \
                 received. The node sees which mailboxes you fetch and your IP address during the \
                 connection, and can link together the deposits and the fetch of a single \
                 connection. Your introduction mailbox is computed from your public key: \
                 fetching it links your identity to this IP address."
            ),
            Self::NodeAvoided { node, reason } => {
                let why = match reason {
                    AvoidReason::MessageLost => "a message deposited there was lost",
                    AvoidReason::Unreachable => "it kept failing to answer",
                };
                format!("Node {node} is set aside for 7 days: {why}.")
            }
            Self::SealSkipped { contact, device } => format!(
                "Nothing was encrypted for device {} of {contact}: its published keys \
                 are unusable. Its other devices still receive the packet.",
                hex(&device.0[..4])
            ),
            Self::AdminTransferStarted { device } => format!(
                "The root key was sent, encrypted, to your device {}. This device keeps \
                 it until that device confirms receipt, then erases it.",
                hex(&device.0[..4])
            ),
            Self::AdminTransferred { device } => format!(
                "Your device {} is now the administrator: it holds the root key. \
                 This device erased its copy.",
                hex(&device.0[..4])
            ),
            Self::AdminReceived => "This device is now the administrator: it received the \
                 root key from another of your devices."
                .to_owned(),
            Self::ThisDeviceRemoved { version } => format!(
                "This device was removed from your account by a newer device list \
                 (version {version}), for example after a recovery from the 24 words. \
                 It can no longer send; its root key, if it had one, was erased."
            ),
            Self::DeviceRemoved { device, name } => format!(
                "Your device \"{name}\" ({}) was removed from your account: your other \
                 devices and your contacts will no longer encrypt anything for it once \
                 they receive the new device list.",
                hex(&device.0[..4])
            ),
            Self::RemoveRequested { device, name } => format!(
                "Your device \"{name}\" ({}) asked to leave your account; it was \
                 removed from your device list.",
                hex(&device.0[..4])
            ),
            Self::MessagesDeleted {
                count,
                cancelled,
                already_left,
                from_other_device,
            } => format!(
                "{count} message(s) deleted from this device{}: {cancelled} cancelled before \
                 leaving it, {already_left} had already left (the contact still receives \
                 them).",
                if *from_other_device {
                    ", as on another of your devices"
                } else {
                    ""
                }
            ),
            Self::UnknownContent { packet_id, kind } => format!(
                "Packet {} carried content this version cannot read (kind {kind}). \
                 It was acknowledged and set aside.",
                hex(&packet_id.0[..4])
            ),
            Self::NodeBlocked { id_short } => format!(
                "You blocked node {id_short}: it is no longer contacted, and the copies \
                 it held are deposited on other nodes."
            ),
            Self::NodeUnblocked { id_short } => format!(
                "You unblocked node {id_short}: it can come back through discovery or \
                 by being added by hand."
            ),
            Self::InviteSent { contact } => format!(
                "Invite sent to {contact}: your contact card, encrypted for each of \
                 their devices that has not answered yet."
            ),
            Self::ContactRequestReceived { contact } => format!(
                "Contact request from {contact}: their card is kept until you accept, \
                 refuse or block it. Nothing was sent back, not even a receipt."
            ),
            Self::ContactRequestResolved { contact, how } => match how {
                RequestResolution::Accepted => format!(
                    "Contact request from {contact} accepted: the messages it held were \
                     opened, and {contact} was told."
                ),
                RequestResolution::Refused => {
                    format!("Contact request from {contact} refused: nothing was sent back.")
                }
                RequestResolution::Blocked => {
                    format!("Contact request from {contact} closed: {contact} is blocked.")
                }
                RequestResolution::Expired => {
                    format!("Contact request from {contact} expired: nothing new came for 30 days.")
                }
                RequestResolution::AddedDirectly => format!(
                    "Contact request from {contact} closed: {contact} was added as a \
                     contact, and the messages it held were opened."
                ),
                RequestResolution::Evicted => format!(
                    "Contact request from {contact} removed: never opened, it made room \
                     for a new one in a full list."
                ),
            },
            Self::GifConsent {
                provider,
                enabled,
                remote,
                by,
            } => {
                let name = MediaProviderId::from_u8(*provider).map_or_else(
                    || format!("GIF provider {provider}"),
                    |p| p.name().to_owned(),
                );
                let from = match by {
                    _ if !*remote => "from this device".to_owned(),
                    Some((_, name)) if !name.is_empty() => format!("from your device “{name}”"),
                    _ => "from another of your devices".to_owned(),
                };
                if *enabled {
                    format!(
                        "GIFs from {name} turned on {from}. {name} receives your IP \
                         address, your GIF searches, and which GIFs you show."
                    )
                } else {
                    format!("GIFs from {name} turned off {from}. {name} is no longer contacted.")
                }
            }
            Self::RescueKeyRefused { from } => format!(
                "A rescue key from {from} was refused: the root of its contact card did not \
                 sign it. It was not kept."
            ),
            Self::RescueSent { to, messages } => format!(
                "A rescue copy was prepared for {to}, who has not acknowledged your messages for two \
                 days: your contact card and {messages} of those messages, encrypted for the \
                 rescue key of its contact card. Relays see a first message, like an invitation."
            ),
            Self::RescueReceived { from, outcome } => {
                if *outcome == RESCUE_HELD {
                    format!(
                        "A rescue copy from {from}, who is not a contact, joined its invitation: \
                         its messages are kept unread until you accept it. Only this device's \
                         rescue key could open it."
                    )
                } else {
                    format!(
                        "A rescue copy from {from} was opened with this device's rescue key: the \
                         messages you had not received are in the conversation, and {from} was \
                         told they arrived."
                    )
                }
            }
            Self::BackupWritten { size_bucket, nodes } => format!(
                "Your contacts backup was stored: a block of {} KiB, encrypted with a key \
                 only your recovery phrase gives. Nodes that confirmed it: {nodes}. Nodes see \
                 its size, the key that signs it, and when it is written; not your contacts.",
                size_bucket / 1024
            ),
            Self::BackupDeleted => "Your contacts backup was erased: it is turned off, and the \
                nodes were asked to delete it."
                .to_owned(),
            Self::BundleUpdated { contact, device } => format!(
                "Device {} of {contact} renewed the keys it publishes for first messages. \
                 New sessions with it use them; open sessions do not change.",
                hex(&device.0[..4])
            ),
            Self::CardSkipped { contact } => format!(
                "Your card was not sent to {contact}: too large for a packet. \
                 They keep the card they have."
            ),
            Self::AutoResent { contact, attempt } => format!(
                "Message sent again automatically to {contact} (attempt {attempt} of 3): \
                 no device of theirs confirmed it."
            ),
            Self::AutoResendStopped { contact, reason } => match reason {
                AutoResendStop::Cap => {
                    format!("Automatic resends to {contact} stopped: three attempts got no answer.")
                }
                AutoResendStop::Silent => format!(
                    "Automatic resends to {contact} stopped: nothing came from them for 30 days."
                ),
            },
            Self::AutoReinvited { contact, attempt } => format!(
                "Invitation sent again automatically to {contact} (attempt {attempt} of 3): \
                 it was not accepted before its packets expired."
            ),
            Self::AttachmentStored {
                nodes,
                expires_at,
                bytes_before,
                bytes_after,
                stripped,
                again,
                ..
            } => format!(
                "{} on {nodes} nodes until {} ({} before compression, {} sent; removed: {}).",
                if *again {
                    "Attachment sent again, encrypted"
                } else {
                    "Attachment encrypted"
                },
                format_utc(u32::try_from(*expires_at).unwrap_or(u32::MAX)),
                format_bytes(*bytes_before),
                format_bytes(*bytes_after),
                stripped_list(*stripped),
            ),
            Self::AttachmentErased { nodes, .. } => {
                format!("Attachment removed from {nodes} nodes: every expected device received it.")
            }
            Self::BulletinAccepted {
                issued_at,
                added,
                removed,
            } => format!(
                "Moderation bulletin of {} applied: {added} exclusions added, {removed} lifted.",
                format_utc(u32::try_from(*issued_at).unwrap_or(u32::MAX))
            ),
            Self::BulletinStale { issued_at } => format!(
                "The moderation bulletin of {} has expired and no newer one arrived: it still applies.",
                format_utc(u32::try_from(*issued_at).unwrap_or(u32::MAX))
            ),
        }
    }
}

/// The metadata `stripped` names (`attachment::STRIPPED_*` bits), in
/// English: "GPS, device model, date", "nothing" for none.
fn stripped_list(stripped: u8) -> String {
    use crate::attachment::{STRIPPED_DATE, STRIPPED_DEVICE, STRIPPED_LOCATION};
    let names: Vec<&str> = [
        (STRIPPED_LOCATION, "GPS"),
        (STRIPPED_DEVICE, "device model"),
        (STRIPPED_DATE, "date"),
    ]
    .into_iter()
    .filter(|(bit, _)| stripped & bit != 0)
    .map(|(_, name)| name)
    .collect();
    if names.is_empty() {
        "nothing".to_owned()
    } else {
        names.join(", ")
    }
}

/// A size in bytes, in binary units ("512 B", "1.5 MiB").
fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    // Tenths of the unit, in integers: no float rounding surprise.
    let mut unit = 0;
    let mut scale: u64 = 1024;
    while unit + 1 < UNITS.len() && bytes >= scale * 1024 {
        scale *= 1024;
        unit += 1;
    }
    let tenths = (u128::from(bytes) * 10 + u128::from(scale) / 2) / u128::from(scale);
    if tenths % 10 == 0 {
        format!("{} {}", tenths / 10, UNITS[unit])
    } else {
        format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Readable UTC date `YYYY-MM-DD HH:MM UTC`, with no clock or dependency
/// (Howard Hinnant's "civil from days" algorithm).
fn format_utc(secs: u32) -> String {
    let secs = i64::from(secs);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rem / 3_600,
        rem % 3_600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pid() -> PacketId {
        PacketId([0xab; 16])
    }
    fn fp(b: u8) -> Fingerprint {
        Fingerprint([b; 32])
    }
    fn sealed() -> TransparencyEvent {
        TransparencyEvent::PacketSealed {
            packet_id: pid(),
            tier: Tier::M,
            size: 1024,
            mailbox: MailboxId([1; 16]),
            expires_at: 1_700_000_000,
            recipient_device: DeviceId([2; 16]),
            first_contact: false,
        }
    }
    fn sealed_first() -> TransparencyEvent {
        match sealed() {
            TransparencyEvent::PacketSealed {
                packet_id,
                tier,
                size,
                mailbox,
                expires_at,
                recipient_device,
                ..
            } => TransparencyEvent::PacketSealed {
                packet_id,
                tier,
                size,
                mailbox,
                expires_at,
                recipient_device,
                first_contact: true,
            },
            _ => unreachable!(),
        }
    }

    fn all() -> Vec<TransparencyEvent> {
        vec![
            TransparencyEvent::SessionEstablished {
                contact: fp(1),
                device: DeviceId([2; 16]),
                initiator: true,
                post_quantum: true,
            },
            sealed(),
            TransparencyEvent::PacketOpened {
                packet_id: pid(),
                sender: fp(3),
                transport: "file".into(),
                first_contact: false,
            },
            TransparencyEvent::PacketOpened {
                packet_id: pid(),
                sender: fp(3),
                transport: "file".into(),
                first_contact: true,
            },
            TransparencyEvent::AckEmitted { for_packet: pid() },
            TransparencyEvent::AckVerified { for_packet: pid() },
            TransparencyEvent::DecryptFailed {
                packet_id: pid(),
                reason: "invalid authentication".into(),
            },
            TransparencyEvent::DuplicateIgnored { packet_id: pid() },
            TransparencyEvent::ContactKeyChanged {
                alias: "Alice".into(),
                old: fp(4),
                new: fp(5),
            },
            TransparencyEvent::FrameRejected {
                reason: "bad frame hash".into(),
            },
            TransparencyEvent::DeviceLinked {
                device: DeviceId([6; 16]),
                name: "tablet".into(),
            },
            TransparencyEvent::LinkFinished {
                device_count: 2,
                contacts: 3,
            },
            TransparencyEvent::SyncApplied {
                kind: SyncKind::Sent,
            },
            TransparencyEvent::SyncApplied {
                kind: SyncKind::Contact,
            },
            TransparencyEvent::SyncApplied {
                kind: SyncKind::Devices,
            },
            TransparencyEvent::SyncSkipped {
                kind: SyncKind::Contact,
            },
            TransparencyEvent::ContactCardUpdated {
                contact: fp(7),
                alias: "Alice".into(),
                added: 1,
                removed: 0,
            },
            TransparencyEvent::HistoryImported { count: 3 },
            TransparencyEvent::OwnDevicesUpdated {
                added: 1,
                removed: 0,
            },
            TransparencyEvent::NodeDeposit {
                node: "ABCDEFGH".into(),
                count: 2,
                refused: 1,
            },
            TransparencyEvent::NodeFetch {
                node: "ABCDEFGH".into(),
                mailboxes: 5,
                received: 3,
            },
            TransparencyEvent::NodeAvoided {
                node: "ABCDEFGH".into(),
                reason: AvoidReason::MessageLost,
            },
            TransparencyEvent::NodeAvoided {
                node: "ABCDEFGH".into(),
                reason: AvoidReason::Unreachable,
            },
            TransparencyEvent::SealSkipped {
                contact: fp(8),
                device: DeviceId([9; 16]),
            },
            TransparencyEvent::SyncApplied {
                kind: SyncKind::Admin,
            },
            TransparencyEvent::AdminTransferStarted {
                device: DeviceId([10; 16]),
            },
            TransparencyEvent::AdminTransferred {
                device: DeviceId([10; 16]),
            },
            TransparencyEvent::AdminReceived,
            TransparencyEvent::ThisDeviceRemoved { version: 7 },
            TransparencyEvent::DeviceRemoved {
                device: DeviceId([11; 16]),
                name: "iPad".to_owned(),
            },
            TransparencyEvent::RemoveRequested {
                device: DeviceId([12; 16]),
                name: "iPad".to_owned(),
            },
            TransparencyEvent::MessagesDeleted {
                count: 3,
                cancelled: 2,
                already_left: 1,
                from_other_device: true,
            },
            TransparencyEvent::SyncApplied {
                kind: SyncKind::Delete,
            },
            TransparencyEvent::SyncApplied {
                kind: SyncKind::Seen,
            },
            TransparencyEvent::NodeBlocked {
                id_short: "ABCDEFGH".into(),
            },
            TransparencyEvent::NodeUnblocked {
                id_short: "ABCDEFGH".into(),
            },
            TransparencyEvent::InviteSent { contact: fp(13) },
            TransparencyEvent::ContactRequestReceived { contact: fp(14) },
            TransparencyEvent::ContactRequestResolved {
                contact: fp(15),
                how: RequestResolution::Accepted,
            },
            TransparencyEvent::ContactRequestResolved {
                contact: fp(16),
                how: RequestResolution::AddedDirectly,
            },
            TransparencyEvent::ContactRequestResolved {
                contact: fp(16),
                how: RequestResolution::Evicted,
            },
            TransparencyEvent::SyncApplied {
                kind: SyncKind::GifSettings,
            },
            TransparencyEvent::GifConsent {
                provider: 1,
                enabled: true,
                remote: false,
                by: Some((DeviceId([1; 16]), "iPhone".into())),
            },
            TransparencyEvent::GifConsent {
                provider: 7,
                enabled: false,
                remote: true,
                by: None,
            },
            TransparencyEvent::RescueKeyRefused { from: fp(17) },
            TransparencyEvent::RescueSent {
                to: fp(18),
                messages: 2,
            },
            TransparencyEvent::RescueReceived {
                from: fp(19),
                outcome: RESCUE_RECORDED,
            },
            TransparencyEvent::RescueReceived {
                from: fp(20),
                outcome: RESCUE_HELD,
            },
            TransparencyEvent::BackupWritten {
                size_bucket: 65_536,
                nodes: 5,
            },
            TransparencyEvent::BackupDeleted,
            TransparencyEvent::BundleUpdated {
                contact: fp(21),
                device: DeviceId([12; 16]),
            },
            TransparencyEvent::CardSkipped { contact: fp(22) },
            TransparencyEvent::AutoResent {
                contact: fp(23),
                attempt: 2,
            },
            TransparencyEvent::AutoResendStopped {
                contact: fp(24),
                reason: AutoResendStop::Cap,
            },
            TransparencyEvent::AutoResendStopped {
                contact: fp(25),
                reason: AutoResendStop::Silent,
            },
            TransparencyEvent::AutoReinvited {
                contact: fp(26),
                attempt: 1,
            },
            TransparencyEvent::AttachmentStored {
                contact: fp(27),
                kind: 5,
                nodes: 3,
                expires_at: 1_800_604_800,
                bytes_before: 4_000_000,
                bytes_after: 1_500_000,
                stripped: 7,
                again: false,
            },
            TransparencyEvent::AttachmentErased {
                contact: fp(28),
                nodes: 3,
            },
            TransparencyEvent::BulletinAccepted {
                issued_at: 1_800_000_000,
                added: 2,
                removed: 1,
            },
            TransparencyEvent::BulletinStale {
                issued_at: 1_800_000_000,
            },
        ]
    }

    /// Logged as the copy is sealed (`Core::send_rescues`), before any relay
    /// took it: the sentence never says that it left.
    #[test]
    fn a_rescue_copy_is_logged_as_prepared() {
        let text = TransparencyEvent::RescueSent {
            to: Fingerprint([18; 32]),
            messages: 2,
        }
        .describe();
        assert!(
            text.starts_with("A rescue copy was prepared for "),
            "{text}"
        );
        assert!(!text.contains("sent"), "{text}");
    }

    #[test]
    fn gif_consent_stored_before_its_device_still_reads() {
        #[derive(Serialize)]
        enum Old {
            GifConsent {
                provider: u8,
                enabled: bool,
                remote: bool,
            },
        }
        let new = |by| TransparencyEvent::GifConsent {
            provider: 1,
            enabled: true,
            remote: true,
            by,
        };
        // Same variant index as today's `GifConsent`.
        let index = postcard::to_allocvec(&new(None)).unwrap()[0];
        let mut old = postcard::to_allocvec(&Old::GifConsent {
            provider: 1,
            enabled: true,
            remote: true,
        })
        .unwrap();
        old[0] = index;
        assert_eq!(
            postcard::from_bytes::<TransparencyEvent>(&old).unwrap(),
            new(None)
        );
        let named = new(Some((DeviceId([7; 16]), "iPad".into())));
        let bytes = postcard::to_allocvec(&named).unwrap();
        assert_eq!(
            postcard::from_bytes::<TransparencyEvent>(&bytes).unwrap(),
            named
        );
        assert!(named.describe().contains("from your device “iPad”"));
        assert!(
            new(None)
                .describe()
                .contains("from another of your devices")
        );
    }

    #[test]
    fn messages_deleted_stored_before_its_flag_still_reads() {
        #[derive(Serialize)]
        enum Old {
            MessagesDeleted {
                count: u32,
                cancelled: u32,
                already_left: u32,
            },
        }
        // Same variant index as today's `MessagesDeleted`.
        let index = postcard::to_allocvec(&TransparencyEvent::MessagesDeleted {
            count: 0,
            cancelled: 0,
            already_left: 0,
            from_other_device: false,
        })
        .unwrap()[0];
        let mut old = postcard::to_allocvec(&Old::MessagesDeleted {
            count: 5,
            cancelled: 4,
            already_left: 1,
        })
        .unwrap();
        old[0] = index;
        assert_eq!(
            postcard::from_bytes::<TransparencyEvent>(&old).unwrap(),
            TransparencyEvent::MessagesDeleted {
                count: 5,
                cancelled: 4,
                already_left: 1,
                from_other_device: false,
            }
        );
        let e = |from_other_device| TransparencyEvent::MessagesDeleted {
            count: 2,
            cancelled: 1,
            already_left: 1,
            from_other_device,
        };
        assert_eq!(
            e(false).describe(),
            "2 message(s) deleted from this device: 1 cancelled before leaving it, \
             1 had already left (the contact still receives them)."
        );
        assert_eq!(
            e(true).describe(),
            "2 message(s) deleted from this device, as on another of your devices: \
             1 cancelled before leaving it, 1 had already left (the contact still \
             receives them)."
        );
    }

    /// Logged before the `CardUpdate` leaves: the contacts stop encrypting
    /// for the device only once they receive the new list.
    #[test]
    fn describe_device_removed_exact() {
        let e = TransparencyEvent::DeviceRemoved {
            device: DeviceId([0xab; 16]),
            name: "iPad".to_owned(),
        };
        assert_eq!(
            e.describe(),
            "Your device \"iPad\" (abababab) was removed from your account: your \
             other devices and your contacts will no longer encrypt anything for \
             it once they receive the new device list."
        );
    }

    #[test]
    fn node_avoided_event_roundtrip() {
        let e = TransparencyEvent::NodeAvoided {
            node: "ABCDEFGH".into(),
            reason: AvoidReason::MessageLost,
        };
        assert!(!e.is_security());
        let bytes = postcard::to_allocvec(&e).unwrap();
        assert_eq!(
            postcard::from_bytes::<TransparencyEvent>(&bytes).unwrap(),
            e
        );
        assert_eq!(
            e.describe(),
            "Node ABCDEFGH is set aside for 7 days: a message deposited there was lost."
        );
        let u = TransparencyEvent::NodeAvoided {
            node: "ABCDEFGH".into(),
            reason: AvoidReason::Unreachable,
        };
        assert_eq!(
            u.describe(),
            "Node ABCDEFGH is set aside for 7 days: it kept failing to answer."
        );
    }

    #[test]
    fn node_blocked_and_unblocked_roundtrip() {
        let blocked = TransparencyEvent::NodeBlocked {
            id_short: "ABCDEFGH".into(),
        };
        let unblocked = TransparencyEvent::NodeUnblocked {
            id_short: "ABCDEFGH".into(),
        };
        for e in [&blocked, &unblocked] {
            assert!(!e.is_security());
            let bytes = postcard::to_allocvec(e).unwrap();
            assert_eq!(
                &postcard::from_bytes::<TransparencyEvent>(&bytes).unwrap(),
                e
            );
        }
        assert_eq!(
            blocked.describe(),
            "You blocked node ABCDEFGH: it is no longer contacted, and the copies it \
             held are deposited on other nodes."
        );
        assert_eq!(
            unblocked.describe(),
            "You unblocked node ABCDEFGH: it can come back through discovery or by \
             being added by hand."
        );
    }

    #[test]
    fn describe_sync_applied_exact() {
        let d = |kind| TransparencyEvent::SyncApplied { kind }.describe();
        assert_eq!(
            d(SyncKind::Sent),
            "Synchronized from one of your devices: sent message."
        );
        assert_eq!(
            d(SyncKind::Contact),
            "Synchronized from one of your devices: contact."
        );
        assert_eq!(
            d(SyncKind::Devices),
            "Synchronized from one of your devices: device list."
        );
        assert_eq!(
            d(SyncKind::Reaction),
            "Synchronized from one of your devices: reaction."
        );
        assert_eq!(
            d(SyncKind::Delete),
            "Synchronized from one of your devices: deletion."
        );
        assert_eq!(
            d(SyncKind::Seen),
            "Synchronized from one of your devices: seen."
        );
        assert!(
            !TransparencyEvent::SyncApplied {
                kind: SyncKind::Devices
            }
            .is_security()
        );
        let skipped = |kind| TransparencyEvent::SyncSkipped { kind };
        assert_eq!(
            skipped(SyncKind::Contact).describe(),
            "Copy to your other devices not sent (contact): too large. \
             Your devices may differ on this point."
        );
        assert_eq!(
            skipped(SyncKind::Devices).describe(),
            "Copy to your other devices not sent (device list): too \
             large. Your devices may differ on this point."
        );
        assert!(!skipped(SyncKind::Sent).is_security());
    }

    #[test]
    fn describe_sealed_mentions_what_relays_see() {
        let d = sealed().describe();
        assert!(d.contains("Relays see"), "{d}");
        assert!(d.contains("They do not see"), "{d}");
        assert!(d.contains("1024 bytes"), "{d}");
        // 1_700_000_000 = 2023-11-14 22:13:20 UTC
        assert!(d.contains("2023-11-14 22:13 UTC"), "{d}");
    }

    #[test]
    fn describe_is_nonempty_for_all_variants() {
        for e in all() {
            assert!(!e.describe().is_empty(), "{e:?}");
        }
    }

    #[test]
    fn describe_packet_events_explain_visibility() {
        for e in all() {
            if matches!(
                e,
                TransparencyEvent::PacketOpened { .. }
                    | TransparencyEvent::DecryptFailed { .. }
                    | TransparencyEvent::AckEmitted { .. }
            ) {
                let d = e.describe();
                assert!(d.contains("Relays see"), "{d}");
            }
        }
    }

    #[test]
    fn describe_lists_all_visible_header_fields() {
        let ack = TransparencyEvent::AckEmitted { for_packet: pid() }.describe();
        for d in [sealed().describe(), ack] {
            for w in ["type", "hop count", "identifier", "mailbox", "expiry"] {
                assert!(d.contains(w), "{w} missing: {d}");
            }
        }
        assert!(!sealed().describe().contains("Tier"));
        assert!(sealed().describe().contains("medium"));
    }

    #[test]
    fn describe_ack_states_linkability() {
        let d = TransparencyEvent::AckVerified { for_packet: pid() }.describe();
        assert!(d.contains("link"), "{d}");
    }

    #[test]
    fn describe_first_contact_mentions_contact_card() {
        let d = sealed_first().describe();
        assert!(d.contains("contact card"), "{d}");
        assert!(!sealed().describe().contains("contact card"));
    }

    #[test]
    fn describe_first_contact_does_not_claim_recipient_hidden() {
        let opened = |first_contact| TransparencyEvent::PacketOpened {
            packet_id: pid(),
            sender: fp(3),
            transport: "file".into(),
            first_contact,
        };
        for d in [sealed_first().describe(), opened(true).describe()] {
            assert!(!d.contains("whom you are writing to"), "{d}");
            assert!(d.contains("contact card"), "{d}");
            assert!(d.contains("Relays see"), "{d}");
            assert!(d.contains("who you are"), "{d}");
        }
        assert!(sealed().describe().contains("whom you are writing to"));
        assert!(!opened(false).describe().contains("contact card"));
    }

    #[test]
    fn security_class_is_session_key_change_and_link_only() {
        let security: Vec<_> = all().into_iter().filter(|e| e.is_security()).collect();
        assert_eq!(security.len(), 11);
        assert!(security.iter().all(|e| matches!(
            e,
            TransparencyEvent::SessionEstablished { .. }
                | TransparencyEvent::ContactKeyChanged { .. }
                | TransparencyEvent::DeviceLinked { .. }
                | TransparencyEvent::LinkFinished { .. }
                | TransparencyEvent::ContactCardUpdated { .. }
                | TransparencyEvent::AdminTransferred { .. }
                | TransparencyEvent::AdminReceived
                | TransparencyEvent::ThisDeviceRemoved { .. }
                | TransparencyEvent::DeviceRemoved { .. }
                | TransparencyEvent::RemoveRequested { .. }
                | TransparencyEvent::OwnDevicesUpdated { .. }
        )));
    }

    #[test]
    fn proof_class_is_the_six_types_of_spec_b5() {
        let proofs: Vec<_> = all()
            .into_iter()
            .filter(|e| e.class() == LogClass::Proof)
            .collect();
        assert_eq!(proofs.len(), 6);
        assert!(proofs.iter().all(|e| matches!(
            e,
            TransparencyEvent::ContactKeyChanged { .. }
                | TransparencyEvent::DeviceLinked { .. }
                | TransparencyEvent::DeviceRemoved { .. }
                | TransparencyEvent::OwnDevicesUpdated { .. }
                | TransparencyEvent::AdminTransferred { .. }
                | TransparencyEvent::ThisDeviceRemoved { .. }
        )));
        // A contact's events are never proofs.
        for e in all() {
            if matches!(
                e,
                TransparencyEvent::SessionEstablished { .. }
                    | TransparencyEvent::ContactCardUpdated { .. }
            ) {
                assert_eq!(e.class(), LogClass::Security);
            }
            if matches!(e, TransparencyEvent::BundleUpdated { .. }) {
                assert_eq!(e.class(), LogClass::Routine);
            }
        }
    }

    #[test]
    fn kind_constants_match_variant_index() {
        for e in all() {
            let expected = match e {
                TransparencyEvent::SessionEstablished { .. } => KIND_SESSION_ESTABLISHED,
                TransparencyEvent::ContactKeyChanged { .. } => KIND_CONTACT_KEY_CHANGED,
                TransparencyEvent::ContactCardUpdated { .. } => KIND_CONTACT_CARD_UPDATED,
                TransparencyEvent::BundleUpdated { .. } => KIND_BUNDLE_UPDATED,
                _ => continue,
            };
            assert_eq!(e.kind(), expected, "{e:?}");
        }
    }

    #[test]
    fn describe_link_events_exact() {
        let linked = TransparencyEvent::DeviceLinked {
            device: DeviceId([6; 16]),
            name: "tablet".into(),
        };
        assert_eq!(
            linked.describe(),
            "New device \"tablet\" linked to your account. \
             Your contacts will receive your new device list."
        );
        let finished = TransparencyEvent::LinkFinished {
            device_count: 2,
            contacts: 3,
        };
        assert_eq!(
            finished.describe(),
            "This device is now linked to your account (2 devices, 3 contacts copied). \
             The root key was not copied."
        );
    }

    #[test]
    fn describe_history_imported_exact() {
        let e = TransparencyEvent::HistoryImported { count: 42 };
        assert!(!e.is_security());
        assert_eq!(
            e.describe(),
            "42 history messages copied from your other device. \
             They did not pass through any node."
        );
    }

    #[test]
    fn describe_contact_card_updated_exact() {
        let e = |alias: &str| TransparencyEvent::ContactCardUpdated {
            contact: fp(7),
            alias: alias.into(),
            added: 1,
            removed: 2,
        };
        assert_eq!(
            e("Alice").describe(),
            "Alice updated their device list (+1, \u{2212}2). \
             Messages will also be encrypted for their new devices."
        );
        // Without alias: the fingerprint.
        assert_eq!(
            e("").describe(),
            format!(
                "{} updated their device list (+1, \u{2212}2). \
                 Messages will also be encrypted for their new devices.",
                fp(7)
            )
        );
    }

    #[test]
    fn describe_own_devices_updated_exact() {
        let e = TransparencyEvent::OwnDevicesUpdated {
            added: 2,
            removed: 1,
        };
        assert!(e.is_security());
        assert_eq!(
            e.describe(),
            "Your device list has changed (+2, \u{2212}1)."
        );
    }

    #[test]
    fn describe_node_events_exact() {
        let dep = TransparencyEvent::NodeDeposit {
            node: "ABCDEFGH".into(),
            count: 2,
            refused: 1,
        };
        assert!(!dep.is_security());
        assert_eq!(
            dep.describe(),
            "2 packets deposited on node ABCDEFGH (1 refused). \
             The node sees the mailbox, the size, the time and your IP address; \
             not the content."
        );
        let fetch = TransparencyEvent::NodeFetch {
            node: "ABCDEFGH".into(),
            mailboxes: 5,
            received: 3,
        };
        assert!(!fetch.is_security());
        assert_eq!(
            fetch.describe(),
            "Mailboxes fetched from node ABCDEFGH: 5 mailboxes, 3 items received. \
             The node sees which mailboxes you fetch and your IP address during the connection, \
             and can link together the deposits and the fetch of a single connection. \
             Your introduction mailbox is computed from your public key: \
             fetching it links your identity to this IP address."
        );
    }

    #[test]
    fn describe_auto_resend_events_exact() {
        let bob = fp(1);
        let resent = TransparencyEvent::AutoResent {
            contact: bob,
            attempt: 2,
        };
        assert!(!resent.is_security());
        assert_eq!(
            resent.describe(),
            format!(
                "Message sent again automatically to {bob} (attempt 2 of 3): \
                 no device of theirs confirmed it."
            )
        );
        let stopped = |reason| TransparencyEvent::AutoResendStopped {
            contact: bob,
            reason,
        };
        assert!(!stopped(AutoResendStop::Cap).is_security());
        assert_eq!(
            stopped(AutoResendStop::Cap).describe(),
            format!("Automatic resends to {bob} stopped: three attempts got no answer.")
        );
        assert_eq!(
            stopped(AutoResendStop::Silent).describe(),
            format!("Automatic resends to {bob} stopped: nothing came from them for 30 days.")
        );
        let reinvited = TransparencyEvent::AutoReinvited {
            contact: bob,
            attempt: 3,
        };
        assert!(!reinvited.is_security());
        assert_eq!(
            reinvited.describe(),
            format!(
                "Invitation sent again automatically to {bob} (attempt 3 of 3): \
                 it was not accepted before its packets expired."
            )
        );
        // Appended last: the stored tags of the variants before do not move.
        let card = TransparencyEvent::CardSkipped { contact: bob }.kind();
        assert_eq!(resent.kind(), card + 1);
        assert_eq!(stopped(AutoResendStop::Cap).kind(), card + 2);
        assert_eq!(reinvited.kind(), card + 3);
    }

    #[test]
    fn describe_attachment_events_exact() {
        let bob = fp(1);
        let stored = |stripped, again| TransparencyEvent::AttachmentStored {
            contact: bob,
            kind: 5,
            nodes: 3,
            expires_at: 951_782_400,
            bytes_before: 4 << 20,
            bytes_after: 1_572_864,
            stripped,
            again,
        };
        assert!(!stored(7, false).is_security());
        assert_eq!(
            stored(7, false).describe(),
            "Attachment encrypted on 3 nodes until 2000-02-29 00:00 UTC (4 MiB before \
             compression, 1.5 MiB sent; removed: GPS, device model, date)."
        );
        assert_eq!(
            stored(0, true).describe(),
            "Attachment sent again, encrypted on 3 nodes until 2000-02-29 00:00 UTC (4 MiB \
             before compression, 1.5 MiB sent; removed: nothing)."
        );
        assert!(stored(5, false).describe().contains("removed: GPS, date)"));
        let erased = TransparencyEvent::AttachmentErased {
            contact: bob,
            nodes: 2,
        };
        assert!(!erased.is_security());
        assert_eq!(
            erased.describe(),
            "Attachment removed from 2 nodes: every expected device received it."
        );
        // Appended last: the stored tags of the variants before do not move.
        let reinvited = TransparencyEvent::AutoReinvited {
            contact: bob,
            attempt: 1,
        }
        .kind();
        assert_eq!(stored(0, false).kind(), reinvited + 1);
        assert_eq!(erased.kind(), reinvited + 2);
        assert_eq!(erased.kind(), 45);
    }

    #[test]
    fn bytes_in_binary_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1 KiB");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(200 << 20), "200 MiB");
        assert_eq!(format_bytes(u64::MAX), "16777216 TiB");
    }

    #[test]
    fn civil_date_known_values() {
        assert_eq!(format_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(format_utc(u32::MAX), "2106-02-07 06:28 UTC");
    }

    #[test]
    fn serde_roundtrip_all_variants() {
        for e in all() {
            let bytes = postcard::to_allocvec(&e).unwrap();
            let back: TransparencyEvent = postcard::from_bytes(&bytes).unwrap();
            assert_eq!(e, back);
        }
    }
}
