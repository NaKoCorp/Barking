//! `Core` facade: assembles identity, handshake, ratchet, mailboxes,
//! packets, storage and the transparency log.
//!
//! Bytes in and bytes out; the clock (`now`, Unix seconds) and the
//! random generator are always passed as parameters. Each operation
//! that writes (`send_text`, `receive`, `add_contact`, …) does so in a single
//! storage transaction.
//!
//! Layout: `contacts.rs` (cards, alias, verification), `send.rs`
//! (`send_text`), `receive.rs` (`receive`), `frames.rs` (fragmentation and
//! reassembly of frames), `link.rs` (linking a new device),
//! `history.rs` (history archive transferred at link time), `requests.rs`
//! (storage of contact requests), `sync.rs`
//! (synchronization between my devices), `backup.rs` (contacts backup on
//! the nodes, and its restore), `attachments.rs` (sending attachments,
//! sealed once uploaded), `attachment_jobs.rs` (their transfer jobs and
//! progress).

mod admin;
mod attachment_jobs;
mod attachments;
mod auto_resend;
mod backup;
mod contacts;
pub(crate) mod delivery;
pub(crate) mod ephemeral;
mod exclusion;
mod frames;
mod history;
mod identity_stamp;
mod intro;
mod link;
mod log_limit;
mod media;
mod proofs;
mod reactions;
mod receive;
mod remove;
mod removed;
mod report;
mod requests;
mod rescue;
pub use report::Reportable;
mod root_lock;
mod rotation;
mod route;
mod send;
mod share_queue;
mod sync;

#[cfg(test)]
mod tests;

use core::fmt;
use std::path::{Path, PathBuf};

use rand_core::CryptoRng;
use zeroize::{Zeroize, Zeroizing};

use crate::attachment::files::AttachmentFiles;
use crate::contact::{ContactCard, Intro};
use crate::fragment::Reassembler;
use crate::handshake::VersionedBundle;
use crate::handshake::pqxdh::InitialMessage;
use crate::handshake::ring::{self, PrekeyRing};
use crate::identity::{
    DeviceCertificate, DeviceId, DeviceKeys, DeviceList, DevicePublic, Fingerprint, RecoveryPhrase,
    RescueKeys, RootIdentity, safety_number,
};
use crate::mailbox::{MailboxId, day_of, intro_mailbox, rescue_mailbox, session_mailbox};
use crate::media::AttachmentPreview;
use crate::packet::{DEFAULT_TTL_SECS, Kind, Packet, PacketId};
use crate::ratchet::RatchetState;
use crate::store::{MessageId, MessageRow, MessageStatus, Queries, Store};
use crate::transparency::TransparencyEvent;
use crate::{CoreError, Result};

pub use crate::contact::{ContactAvatar, MAX_AVATAR_EMOJI_LEN, MAX_AVATAR_PHOTO_LEN};
pub use crate::transparency::{AutoResendStop, RequestResolution, SyncKind};
pub use attachment_jobs::{
    AskOutcome, AttachmentPhase, AttachmentView, DownloadJob, EraseJob, HolderProgress,
    TransferJob, UploadJob,
};
pub use attachments::AttachmentInput;
pub use auto_resend::AutoResendReport;
pub use backup::{
    BACKUP_BUCKETS, BACKUP_MIN_INTERVAL_SECS, BACKUP_NODES, BACKUP_REFRESH_SECS, BackedContact,
    BackupError, BackupKeys, BackupStatus, ContactsBackup, EraseProgress, NO_READABLE_BACKUP,
    RESTORE_INVITE_MAX_SPACING_SECS, RESTORE_INVITE_SPACING_SECS, RESTORE_INVITES_PER_CALL,
    RestoreLookup, RestoreOutcome, SEQ_CLOCK_STEP_SECS, SLOT_RETENTION_SECS, SlotCandidate,
    SlotDelete, SlotWrite,
};
pub use contacts::{ContactSummary, parse_fingerprint};
pub use delivery::{AwaitingVerdict, DeleteOutcome, MAX_NOTED_CHANGES};
pub use exclusion::{BULLETIN_REFRESH_SECS, BulletinChange, BulletinStatus};
pub use frames::{FRAME_REJECT_LOG_INTERVAL_SECS, FRAME_TTL_SECS, MAX_PENDING_FRAMES};
pub use history::{HistoryArchive, MAX_ARCHIVE_BYTES};
pub use identity_stamp::StampState;
pub use link::{
    ContactSnapshot, LINK_OFFER_TTL_SECS, LinkBundle, LinkOffer, LinkOutcome, LinkRequest,
    MAX_LINK_BUNDLE_BYTES, MAX_LINK_FILE_BYTES,
};
pub use log_limit::NOISY_EVENT_LOG_INTERVAL_SECS;
pub use media::{MediaUsageDay, MediaUse, local_day};
pub use reactions::{ME_REACTOR, ReactionChip, ReactionResend};
pub use receive::{
    R_AMBIGUOUS_SENDER, R_BAD_CONTENT, R_BLOCKED, R_EXCLUDED, R_HANDSHAKE, R_ID_MISMATCH,
    R_ID_REUSED, R_PENDING_REQUEST, R_REQUEST_FORGED, R_STALE, R_UNDECRYPTABLE, R_UNEXPECTED,
    R_UNKNOWN_SENDER, R_UNREADABLE,
};
pub use remove::LeaveState;
pub use removed::Removed;
pub use requests::{
    Accepted, ContactRequest, InviteOutcome, InviteState, R_AWAITING_CARD, R_CARD_MISMATCH,
    RequestOverflow,
};
pub use rescue::{DropReason, RESCUE_AFTER_SECS, RESCUE_INTERVAL_SECS, RescueOutcome};
pub use rotation::{MAX_BUNDLE_UPDATE_DELAY_SECS, MaintainOutcome};
pub use route::{RouteEntry, RouteStep};
pub use send::RetryAllReport;
pub use share_queue::{QueuedBatch, QueuedInput, QueuedItem, ShareTarget};

use log_limit::LogLimiter;

const META_ROOT: &str = "root_seed";
const META_DEVICE: &str = "device_keys";
const META_DEVICE_NAME: &str = "device_name";
/// My display name: last name passed to `contact_card` or `set_display_name`,
/// carried by the cards the core signs itself (link, card update
/// sent to contacts). Absent: empty name.
const META_DISPLAY_NAME: &str = "display_name";
/// Node hints carried by my contact card (`set_card_nodes`).
pub(super) const META_CARD_NODES: &str = "card_nodes";
/// My identity's introduction secret (`Intro`, spec F3 §7.2), carried by
/// my card: drawn with the identity, taken from my card by a linked
/// device, renewed by `renew_card` on any of my devices.
pub(super) const META_INTRO: &str = "intro";
const META_DEVICE_LIST: &str = "device_list";
/// Versioned key packets of my other devices (`Vec<VersionedBundle>`).
const META_LINKED_BUNDLES: &str = "linked_bundles";
/// Last day (day number) on which this device polled its mailboxes.
const META_LAST_POLLED: &str = "last_polled_day";
/// Media settings register (`media.rs`): `(MediaSettings, at, author device)`.
const META_MEDIA_SETTINGS: &str = "media/settings";
/// Daily media usage counters (`media.rs`): `Vec<MediaUsageDay>`,
/// device-local, one row per day and provider.
const META_MEDIA_USAGE: &str = "media/usage";
/// Polling window: 8 days back, the current day and the next day = 10
/// days, always. A packet's mailbox is fixed at its seal day, and a packet
/// sealed offline may be deposited days later, up to its lifetime: the
/// window covers every day of `accepted_days` (receive) that may still hold
/// an unexpired packet (lifetime up to 7 days, plus a day of clock skew).
const MAX_POLL_BACK_DAYS: u32 = 8;

/// Mailboxes to poll, by class. A poll reads the sessions first: the
/// introduction mailbox is derivable from my public key, so anyone who has my
/// card can fill it, and reading it must not delay the sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatchedMailboxes {
    /// My session mailboxes, and the session mailboxes where I await an
    /// ack: known only to my correspondents.
    pub sessions: Vec<MailboxId>,
    /// My introduction mailboxes, and those of my contacts where I await
    /// the ack of a first contact.
    pub intro: Vec<MailboxId>,
}

/// Maximum size of a transport's state.
pub const MAX_TRANSPORT_STATE: usize = 4 << 20;

fn transport_key(key: &str) -> Result<String> {
    if key.is_empty()
        || key.len() > 64
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(CoreError::Malformed("transport state key"));
    }
    Ok(format!("transport/{key}"))
}

/// Maximum accepted age of a message (authenticated envelope timestamp):
/// packet lifetime plus one day of clock skew.
const MAX_AGE_SECS: u64 = DEFAULT_TTL_SECS + 86_400;
/// Maximum accepted lead of the sender's clock.
const MAX_FUTURE_SECS: u64 = 86_400;
/// Retention of the `seen` table. A packet seen longer ago has an
/// authenticated timestamp `sent_at <= seen + MAX_FUTURE`, so it is now
/// refused as too old: the purge does not reopen the door to replays.
const SEEN_RETENTION_SECS: u64 = MAX_AGE_SECS + MAX_FUTURE_SECS;

/// Result of receiving bytes from outside.
pub enum ReceiveOutcome {
    /// Decrypted message. `ack` is the receipt acknowledgement to send back
    /// (also queued), except for a held message replayed by
    /// `accept_request` once its sender no longer waits for it: that one is
    /// not queued and must not be sent (spec §7.3).
    /// `ephemeral`: the message carries a delay (its notification must not
    /// show the text). `attachments`: what the message's attachments are
    /// (kind, count), for the app to word in its language; `text` is then
    /// the caption, possibly empty (plan, "previews").
    Message {
        from: Fingerprint,
        alias: Option<String>,
        text: String,
        ack: Packet,
        ephemeral: bool,
        attachments: Option<AttachmentPreview>,
    },
    /// Verified ack for one of my packets, its delivery now `Received`.
    AckReceived {
        packet_id: PacketId,
    },
    /// Frame accepted, but the packet it announces is still incomplete.
    Partial,
    Duplicate,
    NotForUs,
    Expired,
    /// Packet for me but refused; its content is never shown.
    Quarantined {
        reason: String,
    },
    /// Synchronization coming from one of my devices, applied; its ack
    /// is in the send queue.
    Synced {
        kind: SyncKind,
        /// The contact a synced sent message went to (`SyncKind::Sent`):
        /// its conversation gains a row.
        contact: Option<Fingerprint>,
    },
    /// New card from a contact (new device list), applied;
    /// its ack is in the send queue.
    CardUpdated {
        from: Fingerprint,
        alias: Option<String>,
    },
    /// A newer list signed by my root no longer contains this device: it is
    /// removed from my account (see `Core::removed`); the ack is queued.
    Removed,
    /// Nothing to show. For example: content of a kind this version does not know,
    /// acknowledged and set aside (`UnknownPolicy::Ignore`, or one of my
    /// own devices'), an ephemeral already due, or a first packet dropped
    /// (an invitation from a blocked or refused sender, or beyond the list
    /// of requests; a message for a blocked requester). Nothing is added to
    /// the conversation.
    Ignored,
    /// Content of an unknown kind its sender wants shown
    /// (`UnknownPolicy::ShowUpdate`): the conversation gains a placeholder
    /// row asking for a newer version; the ack is queued.
    NeedsUpdate {
        from: Fingerprint,
        alias: Option<String>,
    },
    /// A contact's reactions on `target` (stored identifier, in the
    /// conversation with `from`), applied or already superseded; the ack is
    /// queued. `added`: the emoji its newer set adds to the one it replaced
    /// (empty for a removal or a superseded packet: nothing to notify).
    Reaction {
        from: Fingerprint,
        alias: Option<String>,
        target: MessageId,
        added: Vec<String>,
    },
    /// A message (text, reply or update placeholder) received again while
    /// its row is still in the conversation: nothing is added, but what the
    /// packet carried is visible here, so a wake-up that came for it must
    /// not be dropped as having nothing to show. Any other repeat (a
    /// reaction, a sync, an ack, a message deleted since) is `Duplicate`.
    DuplicateMessage,
    /// An invite from a person who is not a contact: a pending request,
    /// created or updated. Nothing is acked and no session is written
    /// before it is accepted. `resent`: the request already existed.
    /// `notify`: no notification for this request in the last
    /// `NOTIFY_INTERVAL_SECS`.
    ContactRequest {
        contact: Fingerprint,
        resent: bool,
        notify: bool,
    },
    /// A rescue copy from the contact `from`, opened with my rescue keys
    /// (spec §7.6): `messages` of the messages it carried were new here and
    /// are now in the conversation, with their original dates. Nothing is
    /// acked; `REQUEST_ACCEPTED` is queued for the contact. `text`: the
    /// newest of those messages (empty when none was new), for a
    /// notification.
    Rescued {
        from: Fingerprint,
        alias: Option<String>,
        messages: u32,
        text: String,
    },
}

impl fmt::Debug for ReceiveOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message {
                from,
                alias,
                text,
                ephemeral,
                ..
            } => f
                .debug_struct("Message")
                .field("from", from)
                .field("alias", alias)
                .field("text", &format_args!("<{} bytes>", text.len()))
                .field("ephemeral", ephemeral)
                .finish_non_exhaustive(),
            Self::AckReceived { packet_id } => f
                .debug_struct("AckReceived")
                .field("packet_id", packet_id)
                .finish(),
            Self::Partial => f.write_str("Partial"),
            Self::Duplicate => f.write_str("Duplicate"),
            Self::DuplicateMessage => f.write_str("DuplicateMessage"),
            Self::NotForUs => f.write_str("NotForUs"),
            Self::Expired => f.write_str("Expired"),
            Self::Quarantined { reason } => f
                .debug_struct("Quarantined")
                .field("reason", reason)
                .finish(),
            Self::Synced { kind, contact } => f
                .debug_struct("Synced")
                .field("kind", kind)
                .field("contact", contact)
                .finish(),
            Self::CardUpdated { from, alias } => f
                .debug_struct("CardUpdated")
                .field("from", from)
                .field("alias", alias)
                .finish(),
            Self::Removed => f.write_str("Removed"),
            Self::Ignored => f.write_str("Ignored"),
            Self::NeedsUpdate { from, alias } => f
                .debug_struct("NeedsUpdate")
                .field("from", from)
                .field("alias", alias)
                .finish(),
            // The emoji are content: only their number.
            Self::Reaction {
                from,
                alias,
                target,
                added,
            } => f
                .debug_struct("Reaction")
                .field("from", from)
                .field("alias", alias)
                .field("target", target)
                .field("added", &format_args!("<{} emoji>", added.len()))
                .finish(),
            Self::ContactRequest {
                contact,
                resent,
                notify,
            } => f
                .debug_struct("ContactRequest")
                .field("contact", contact)
                .field("resent", resent)
                .field("notify", notify)
                .finish(),
            Self::Rescued {
                from,
                alias,
                messages,
                text,
            } => f
                .debug_struct("Rescued")
                .field("from", from)
                .field("alias", alias)
                .field("messages", messages)
                .field("text", &format_args!("<{} bytes>", text.len()))
                .finish(),
        }
    }
}

/// Proof that a device owns its introduction mailbox of a day: the device
/// signing key blinded for that day, the day key of my introduction secret
/// (`barking_packet::intro_day_key`) and an Ed25519 signature under the
/// blinded key (`barking_packet::sign_blinded`). No long-term key, nor the
/// secret.
pub struct IntroOwnerSignature {
    pub blinded: [u8; 32],
    pub day_key: [u8; 32],
    pub signature: [u8; 64],
}

/// Where the root of this device stands (security review M4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootState {
    /// This device does not hold the root (a linked device).
    None,
    /// Held in clear: no protection key yet (`Core::protect_root`), or a
    /// phone without passcode.
    Unprotected,
    /// Sealed to the protection key, not unlocked: the app asks for Face ID
    /// (or the passcode) and calls `Core::unlock_root`.
    Locked,
    /// Sealed, and unlocked until `Core::lock_root`.
    Unlocked,
}

/// Messaging core for one device.
pub struct Core {
    store: Store,
    /// Absent on a non-admin device.
    root: Option<RootIdentity>,
    /// The rescue keys derived from `root` (spec §7.1), derived once with it
    /// (`assemble`, `reload_root`): absent with it.
    rescue: Option<RescueKeys>,
    device: DeviceKeys,
    /// My signed device list (the most recent one I know).
    devices: DeviceList,
    /// Versioned key packets of my other devices (`link_device` on
    /// the admin, link packet on a linked device).
    linked_bundles: Vec<VersionedBundle>,
    /// Awaiting link (`begin_link` without `finish_link`): `devices`
    /// is then a dummy list (see `link.rs`) and any operation that
    /// requires a linked device returns `CoreError::LinkPending`.
    pending: bool,
    /// Frames received for a still-incomplete packet (in memory, not persisted).
    frames: Reassembler,
    /// Grouping of noisy events in the log (rejected frames,
    /// undecryptable packets, duplicates), in memory.
    log_limiter: LogLimiter,
    /// Sent messages that became `NotDelivered` since the last
    /// `take_failed_notices`, as `(contact, row id)`, in memory.
    failed_notices: delivery::ChangeList,
    /// Sent messages whose delivery changed since the last
    /// `take_delivery_changes`, as `(contact, row id)`, in memory.
    delivery_changes: delivery::ChangeList,
    /// Introduction mailboxes already computed, in memory.
    intro_memo: crate::mailbox::IntroMemo,
    /// Where the attachment files live (`set_attachments_dir`), given by
    /// the app at each opening; absent until then.
    attachment_files: Option<AttachmentFiles>,
    /// The share extension's staging folder (`set_share_inbox`): when set, a
    /// queued source must lie under it (`share_queue`). In memory.
    share_inbox: Option<PathBuf>,
    /// The keys a moderation bulletin is checked against (`exclusion`).
    bulletin_keys: Vec<ed25519_dalek::VerifyingKey>,
}

impl fmt::Debug for Core {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Core")
            .field("fingerprint", &self.fingerprint().to_string())
            .field("device", &self.device.public().id())
            .field("admin", &self.root.is_some())
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

/// One of my devices (`Core::my_devices`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MyDevice {
    pub id: DeviceId,
    pub name: String,
    /// Certificate date (Unix seconds).
    pub issued_at: u64,
    pub this_device: bool,
    pub admin: bool,
}

impl Core {
    /// New identity: root, recovery phrase, device, initial list
    /// (version `max(1, now)`).
    pub fn create(
        path: &Path,
        db_key: &[u8; 32],
        device_name: &str,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<(Core, RecoveryPhrase)> {
        let store = Store::open(path, db_key)?;
        ensure_empty(&store)?;
        let (root, phrase) = RootIdentity::generate(rng);
        let core = Self::init(store, root, device_name, false, now, rng)?;
        Ok((core, phrase))
    }

    /// New device for an existing identity, from its phrase.
    /// Contacts come back only from the contacts backup
    /// (`finish_restore`): until then the backup is neither written nor
    /// turned on (`RestorePending`), so that a restore that could not reach
    /// the nodes never replaces the good backup with an empty list. The
    /// device list is signed with version `max(1, now)`: it replaces, on
    /// contacts, the list of the lost device (signed earlier).
    pub fn recover(
        path: &Path,
        db_key: &[u8; 32],
        phrase: &str,
        device_name: &str,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Core> {
        let root = RootIdentity::from_phrase(phrase)?;
        let store = Store::open(path, db_key)?;
        ensure_empty(&store)?;
        Self::init(store, root, device_name, true, now, rng)
    }

    /// Writes a new identity in the empty `store`. `restoring`: recovered
    /// from the phrase, so the contacts backup waits for `finish_restore`
    /// (set in the same transaction as the keys).
    fn init(
        mut store: Store,
        root: RootIdentity,
        device_name: &str,
        restoring: bool,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Core> {
        let device = DeviceKeys::generate(rng);
        // Generation 0 issued now (`ring::META_PREKEYS_V2`).
        let key_ring = PrekeyRing::new(rng, now);
        let cert = DeviceCertificate::issue(&root, &device, device_name, now)?;
        // Version = timestamp (at least 1): a later recovery
        // replaces the contacts' known list, `link_device` stays monotonic.
        let devices = DeviceList::sign(&root, now.max(1), vec![cert])?;
        let linked_bundles: Vec<VersionedBundle> = Vec::new();
        store.transaction(|tx| {
            root_lock::store_seed(tx, &root.to_seed())?;
            let dev = Zeroizing::new(device.to_bytes().to_vec());
            tx.put_meta(META_DEVICE, &*dev)?;
            tx.put_meta(META_DEVICE_NAME, &device_name)?;
            ring::create_ring(tx, &key_ring)?;
            tx.put_meta(META_DEVICE_LIST, &devices)?;
            tx.put_meta(META_INTRO, &Intro::first(&device.to_bytes()[..], now))?;
            // The stamp is the app's to compute; in tests, at once.
            if let Some(nonce) = identity_stamp::solve_if_light(&devices.root) {
                tx.put_meta(identity_stamp::META_STAMP, &nonce)?;
            }
            if restoring {
                tx.put_meta(backup::META_RESTORE_PENDING, &true)?;
            }
            // The announcement is for contacts made before this version; a
            // new or recovered identity has none (its restored contacts get
            // my certificate with their restore invitation), R53.
            tx.put_meta(rescue::META_RESCUE_ANNOUNCED, &true)?;
            tx.put_meta(META_LINKED_BUNDLES, &linked_bundles)
        })?;
        Core::assemble(store, Some(root), device, devices, linked_bundles, false)
    }

    fn assemble(
        store: Store,
        root: Option<RootIdentity>,
        device: DeviceKeys,
        devices: DeviceList,
        linked_bundles: Vec<VersionedBundle>,
        pending: bool,
    ) -> Result<Core> {
        let rescue = rescue_keys_of(root.as_ref())?;
        rescue::cache_cert(&store, root.as_ref(), rescue.as_ref())?;
        Ok(Core {
            store,
            root,
            rescue,
            device,
            devices,
            linked_bundles,
            pending,
            frames: Reassembler::new(MAX_PENDING_FRAMES, FRAME_TTL_SECS),
            log_limiter: LogLimiter::default(),
            failed_notices: delivery::ChangeList::default(),
            delivery_changes: delivery::ChangeList::default(),
            intro_memo: crate::mailbox::IntroMemo::default(),
            attachment_files: None,
            share_inbox: None,
            bulletin_keys: Core::default_bulletin_keys(),
        })
    }

    /// Reopens an existing database. Wrong key: `StoreLocked`. Skipped keys
    /// older than 8 days (`MAX_SKIPPED_AGE_SECS`) at `now` are purged
    /// (irreversible, including a `now` very far in the future, as in
    /// decryption).
    pub fn open(path: &Path, db_key: &[u8; 32], now: u64) -> Result<Core> {
        // Do not create an empty database when trying to open one.
        if !path.exists() {
            return Err(CoreError::Store("database missing".into()));
        }
        let mut core = Core::load(Store::open(path, db_key)?)?;
        core.store.transaction(|tx| {
            link::purge_expired_offer(tx, now)?;
            admin::purge_expired(tx, now)?;
            requests::purge_requests(tx, now)?;
            backup::carry_over_erase(tx)?;
            sweep_skipped(tx, now)
        })?;
        Ok(core)
    }

    /// Reopens an existing database for reading only, while another opening
    /// of this process (a sync) may be writing it: a read-only connection,
    /// no schema step and no purge. Calls that write fail (`Store`).
    pub fn open_read(path: &Path, db_key: &[u8; 32]) -> Result<Core> {
        if !path.exists() {
            return Err(CoreError::Store("database missing".into()));
        }
        Core::load(Store::open_read(path, db_key)?)
    }

    /// Reads the keys and lists kept in `store` and assembles the core.
    fn load(store: Store) -> Result<Core> {
        let dev = Zeroizing::new(
            store
                .get_meta::<Vec<u8>>(META_DEVICE)?
                .ok_or_else(|| CoreError::Store("database not initialized".into()))?,
        );
        let mut dev_bytes = Zeroizing::new([0u8; 64]);
        if dev.len() != 64 {
            return Err(CoreError::Store("corrupted device keys".into()));
        }
        dev_bytes.copy_from_slice(&dev);
        let device = DeviceKeys::from_bytes(&dev_bytes);
        // A sealed seed stays sealed until `unlock_root`.
        let root = root_lock::clear_seed(&store)?.map(|seed| RootIdentity::from_seed(&seed));
        // Device awaiting link: no signed list yet.
        let pending_root = link::pending_root(&store)?;
        let devices = match pending_root {
            Some(root) => link::pending_devices(root),
            None => store
                .get_meta::<DeviceList>(META_DEVICE_LIST)?
                .ok_or_else(|| CoreError::Store("device list missing".into()))?,
        };
        let linked_bundles = store
            .get_meta::<Vec<VersionedBundle>>(META_LINKED_BUNDLES)?
            .unwrap_or_default();
        Core::assemble(
            store,
            root,
            device,
            devices,
            linked_bundles,
            pending_root.is_some(),
        )
    }

    /// Rereads my device list and the key packets of my other
    /// devices from the database (after a `SyncDevices`, or a link
    /// refused because another opening of the database changed the list).
    fn reload_own_devices(&mut self) -> Result<()> {
        if let Some(own) = OwnDevices::read(&self.store)? {
            self.devices = own.list;
            self.linked_bundles = own.bundles;
        }
        Ok(())
    }

    /// Fingerprint of my identity (root).
    pub fn fingerprint(&self) -> Fingerprint {
        self.devices.root.fingerprint()
    }

    /// My devices, from the signed device list. `admin`: this device if it
    /// holds the root, or the device this one handed it to (admin transfer).
    /// Other devices may hold it without the list saying so.
    pub fn my_devices(&self) -> Vec<MyDevice> {
        let me = self.device.public().id();
        // A failed read only hides the hint.
        let holder = self
            .store
            .get_meta::<DeviceId>(admin::META_ROOT_HOLDER)
            .ok()
            .flatten();
        self.devices
            .certs
            .iter()
            .map(|c| {
                let id = c.device.id();
                let this_device = id == me;
                MyDevice {
                    id,
                    name: c.name.clone(),
                    issued_at: c.issued_at,
                    this_device,
                    admin: (this_device && self.holds_root())
                        || (!self.holds_root() && holder == Some(id)),
                }
            })
            .collect()
    }

    /// My signed contact card: device list and one key packet per
    /// device. `display_name` is recorded as my display name (reused
    /// by the cards the core signs itself, see `set_display_name`).
    pub fn contact_card(&self, display_name: &str) -> Result<ContactCard> {
        self.ensure_active()?;
        let card = self.sign_card(display_name)?;
        if self.store.get_meta::<String>(META_DISPLAY_NAME)?.as_deref() != Some(display_name) {
            self.store.put_meta(META_DISPLAY_NAME, &display_name)?;
        }
        Ok(card)
    }

    /// My card signed now by my root (admin only, `NotAdmin` otherwise),
    /// under `display_name`, with this device's key packet, those of my
    /// linked devices and my node hints. Writes nothing.
    pub(super) fn sign_card(&self, display_name: &str) -> Result<ContactCard> {
        let root = self.admin_root()?;
        let mut bundles = vec![self.own_bundle(&self.store)?];
        // As stored now: another opening of the database may have taken a
        // newer bundle of one of my devices since this one read them.
        let linked = OwnDevices::read(&self.store)?
            .map_or_else(|| self.linked_bundles.clone(), |own| own.bundles);
        bundles.extend(
            linked
                .iter()
                .filter(|b| {
                    self.devices
                        .certs
                        .iter()
                        .any(|c| c.device == b.bundle.device)
                })
                .cloned(),
        );
        crate::contact::require_bundles(&self.devices, &bundles)?;
        let nodes = self
            .store
            .get_meta::<Vec<Vec<u8>>>(META_CARD_NODES)?
            .unwrap_or_default();
        let mut card = ContactCard::sign(
            root,
            display_name,
            self.devices.clone(),
            bundles,
            nodes,
            intro::my_intro(&self.store)?,
        )?;
        card.stamp = identity_stamp::my_stamp(&self.store)?;
        Ok(card)
    }

    /// This device's current key packet: the current generation of the
    /// ring as stored now, versioned and signed by this device.
    pub(super) fn own_bundle(&self, q: &impl Queries) -> Result<VersionedBundle> {
        own_bundle(q, &self.device)
    }

    /// Sets the node hints carried by my contact card (opaque to the core:
    /// at most `MAX_CARD_NODES` of at most `MAX_NODE_HINT_BYTES` bytes
    /// each, otherwise `TooLarge`). They appear in the next card signed.
    pub fn set_card_nodes(&mut self, nodes: Vec<Vec<u8>>) -> Result<()> {
        crate::contact::check_nodes(&nodes)?;
        self.store.put_meta(META_CARD_NODES, &nodes)
    }

    /// Node hints carried by the cards of all my contacts, without
    /// duplicates. A stored card that cannot be read is skipped.
    pub fn contact_node_hints(&self) -> Result<Vec<Vec<u8>>> {
        let mut out: Vec<Vec<u8>> = Vec::new();
        for row in self.store.list_contacts()? {
            let Ok(card) = load_card(&row.card) else {
                continue;
            };
            for n in card.nodes {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        Ok(out)
    }

    /// My display name: the last one recorded, empty if none.
    pub fn display_name(&self) -> Result<String> {
        Ok(self
            .store
            .get_meta::<String>(META_DISPLAY_NAME)?
            .unwrap_or_default())
    }

    /// Changes my display name, carried by the cards the core signs
    /// itself (link packet, card update sent to
    /// contacts). More than 64 bytes: `TooLarge`; a control, format or
    /// default-ignorable character (`display_name_ok`): `Malformed("display
    /// name")`.
    pub fn set_display_name(&mut self, name: &str) -> Result<()> {
        if name.len() > crate::identity::device::MAX_NAME_LEN {
            return Err(CoreError::TooLarge);
        }
        if !crate::contact::display_name_ok(name) {
            return Err(CoreError::Malformed("display name"));
        }
        self.store.put_meta(META_DISPLAY_NAME, &name)
    }

    /// Mailboxes to poll: this device's introduction mailbox (and that of
    /// my rescue device, on the device that holds the root) and those of
    /// each session (from `MAX_POLL_BACK_DAYS` back to the next
    /// day, 10 days), plus the mailbox of each of my messages awaiting an
    /// ack, where the ack will arrive.
    /// Union of the two groups of `watched_mailbox_groups`, introduction
    /// first.
    ///
    /// A storage read error is returned: a partial list would let the
    /// caller poll, then `mark_polled`, past unread session mailboxes.
    pub fn watched_mailboxes(&self, now: u64) -> Result<Vec<MailboxId>> {
        let g = self.watched_mailbox_groups(now)?;
        let mut out = g.intro;
        for m in g.sessions {
            if !out.contains(&m) {
                out.push(m);
            }
        }
        Ok(out)
    }

    /// Mailboxes to poll, by class (see `WatchedMailboxes`). An expected-ack
    /// mailbox is a session mailbox if it is the send mailbox of one of
    /// my sessions (over the receive window), otherwise an introduction mailbox
    /// (first contact). A storage read error is returned (see
    /// `watched_mailboxes`).
    pub fn watched_mailbox_groups(&self, now: u64) -> Result<WatchedMailboxes> {
        let mut g = WatchedMailboxes::default();
        // Awaiting link: nothing to poll (`receive` would refuse).
        if self.pending {
            return Ok(g);
        }
        let me = self.device.public();
        let my_id = me.id();
        let days = self.watched_days(now);
        let push = |v: &mut Vec<MailboxId>, m: MailboxId| {
            if !v.contains(&m) {
                v.push(m);
            }
        };
        let rescue = self.rescue_device();
        let intro = intro::my_intro(&self.store)?;
        for m in days.iter().filter_map(|&d| intro_mailbox(&me, d, &intro)) {
            push(&mut g.intro, m);
        }
        // The rescue device's introduction mailbox (spec §7.3), watched only
        // where the root is: no other device can open what lands there.
        if let Some(rescue) = &rescue {
            for m in days.iter().filter_map(|&d| rescue_mailbox(rescue, d)) {
                push(&mut g.intro, m);
            }
        }
        let sessions = self.store.all_sessions()?;
        // A blocked contact's mailboxes are not watched: nothing fetched,
        // no push wake. Those where I await its ack still are (below).
        let blocked = self.store.blocked_fingerprints()?;
        for s in sessions.iter().filter(|s| !blocked.contains(&s.contact_fp)) {
            for &d in &days {
                push(
                    &mut g.sessions,
                    session_mailbox(&s.mailbox_secret, &my_id, d),
                );
            }
        }
        let pending = self.store.outbox_pending(now)?;
        // Send mailboxes of my sessions, over the whole window in which a
        // queued packet may have been sealed.
        let first = day_of(now.saturating_sub(MAX_AGE_SECS));
        let last = day_of(now).saturating_add(1);
        let mut sent: Vec<MailboxId> = Vec::new();
        let mut sent_ready = false;
        for (_, bytes) in pending {
            let Ok(p) = Packet::decode(&bytes) else {
                continue;
            };
            if p.kind != Kind::Message {
                continue;
            }
            if !sent_ready {
                for s in &sessions {
                    for d in first..=last {
                        sent.push(session_mailbox(&s.mailbox_secret, &s.contact_device, d));
                    }
                }
                sent_ready = true;
            }
            if sent.contains(&p.mailbox) {
                push(&mut g.sessions, p.mailbox);
            } else {
                push(&mut g.intro, p.mailbox);
            }
        }
        // A mailbox is in one group only: the sessions group takes precedence.
        g.intro.retain(|m| !g.sessions.contains(m));
        Ok(g)
    }

    /// My own mailboxes (introduction, that of my rescue device where the
    /// root is, and one per session, me as recipient) for each of `days`, as
    /// `(mailbox, day)` in the order of `days`, without duplicates. Unlike
    /// `watched_mailbox_groups` it leaves out the mailboxes where I await an
    /// ack. Empty while awaiting the link. A storage read error is returned.
    pub fn own_mailboxes(&self, days: &[u32]) -> Result<Vec<(MailboxId, u32)>> {
        if self.pending {
            return Ok(Vec::new());
        }
        let me = self.device.public();
        let my_id = me.id();
        let blocked = self.store.blocked_fingerprints()?;
        let sessions: Vec<_> = self
            .store
            .all_sessions()?
            .into_iter()
            .filter(|s| !blocked.contains(&s.contact_fp))
            .collect();
        let rescue = self.rescue_device();
        let intro = intro::my_intro(&self.store)?;
        let mut out: Vec<(MailboxId, u32)> = Vec::new();
        let mut push = |m: MailboxId, d: u32| {
            if !out.iter().any(|(x, _)| *x == m) {
                out.push((m, d));
            }
        };
        for &d in days {
            if let Some(m) = intro_mailbox(&me, d, &intro) {
                push(m, d);
            }
            if let Some(m) = rescue.as_ref().and_then(|r| rescue_mailbox(r, d)) {
                push(m, d);
            }
            for s in &sessions {
                push(session_mailbox(&s.mailbox_secret, &my_id, d), d);
            }
        }
        Ok(out)
    }

    /// Mailbox and day of each queued packet that carries a message to a
    /// contact's device, not yet acknowledged and not expired at `now`:
    /// where an acknowledgement (or the node's expiry notice) is awaited.
    /// Oldest first, without duplicates. `SyncSent` copies for my own
    /// devices, receipts and messageless packets (card updates, syncs) are
    /// left out. The day is that of the sealing (the mailbox's day). A
    /// storage read error is returned.
    pub fn awaited_ack_mailboxes(&self, now: u64) -> Result<Vec<(MailboxId, u32)>> {
        let mut out: Vec<(MailboxId, u32)> = Vec::new();
        for (bytes, queued_at) in self.store.outbox_awaiting_ack(now)? {
            let Ok(p) = Packet::decode(&bytes) else {
                continue;
            };
            if p.kind != Kind::Message || out.iter().any(|(m, _)| *m == p.mailbox) {
                continue;
            }
            out.push((p.mailbox, day_of(queued_at)));
        }
        Ok(out)
    }

    /// My introduction mailboxes for each of `days`, in that order (this
    /// device's, then that of my rescue device where the root is): the part
    /// of `own_mailboxes` anyone holding the right public key can write to.
    /// Empty while awaiting the link.
    pub fn own_intro_mailboxes(&self, days: &[u32]) -> Vec<MailboxId> {
        if self.pending {
            return Vec::new();
        }
        let me = self.device.public();
        let rescue = self.rescue_device();
        // Absent only while awaiting the link, refused above.
        let intro = intro::my_intro(&self.store).ok();
        let mut out: Vec<MailboxId> = Vec::new();
        for &d in days {
            let mut push = |m: MailboxId| {
                if !out.contains(&m) {
                    out.push(m);
                }
            };
            if let Some(m) = intro.as_ref().and_then(|i| intro_mailbox(&me, d, i)) {
                push(m);
            }
            if let Some(m) = rescue.as_ref().and_then(|r| rescue_mailbox(r, d)) {
                push(m);
            }
        }
        out
    }

    /// The public keys of my rescue device (spec §7.1), on the device that
    /// holds the root only; `None` elsewhere.
    fn rescue_device(&self) -> Option<DevicePublic> {
        self.rescue.as_ref().map(|keys| keys.device.public())
    }

    /// Whether this device holds the root, unlocked or not.
    pub fn holds_root(&self) -> bool {
        self.root.is_some() || root_lock::holds_seed(&self.store).unwrap_or(false)
    }

    /// The root, for an operation that needs it: `RootLocked` while it is
    /// sealed and not unlocked, `NotAdmin` on a device that does not hold it.
    pub(super) fn admin_root(&self) -> Result<&RootIdentity> {
        match &self.root {
            Some(root) => Ok(root),
            None if root_lock::holds_seed(&self.store)? => Err(CoreError::RootLocked),
            None => Err(CoreError::NotAdmin),
        }
    }

    /// The error of an operation that needs the root, without it.
    pub(super) fn no_root(&self) -> CoreError {
        match root_lock::holds_seed(&self.store) {
            Ok(true) => CoreError::RootLocked,
            _ => CoreError::NotAdmin,
        }
    }

    /// Where the root of this device stands (security review M4).
    pub fn root_state(&self) -> Result<RootState> {
        Ok(if !root_lock::holds_seed(&self.store)? {
            RootState::None
        } else if !root_lock::is_sealed(&self.store)? {
            RootState::Unprotected
        } else if self.root.is_some() {
            RootState::Unlocked
        } else {
            RootState::Locked
        })
    }

    /// Whether this device has a protection key (`protect_root`).
    pub fn root_protected(&self) -> Result<bool> {
        root_lock::is_protected(&self.store)
    }

    /// Sets this device's protection key `k` (32 random bytes the platform
    /// keeps behind the user's presence) and seals the root seed held in
    /// clear, if any; a seed received later is sealed to it at once. To be
    /// called on every device, admin or not, as soon as the platform has the
    /// key. The root stays usable until `lock_root`. A device already
    /// protected: `Crypto` unless `k` opens its sealed seed (a key replaced
    /// by the platform). The seal is hybrid (spec PQ §4). The freed pages are overwritten (`secure_delete`)
    /// and the write-ahead log truncated, so the clear seed is gone from disk.
    pub fn protect_root(&mut self, k: &[u8; 32]) -> Result<()> {
        self.store
            .immediate_transaction(|tx| root_lock::protect(tx, k))?;
        self.store.checkpoint_truncate()
    }

    /// Opens the sealed root with the protection key `k`, read by the app
    /// after Face ID or the device passcode: the root and the rescue and
    /// backup keys are usable until `lock_root`. The removal requests
    /// received meanwhile are carried out. `Crypto` if `k` is not this
    /// device's key; `NotAdmin` on a device that does not hold the root.
    pub fn unlock_root(&mut self, k: &[u8; 32], now: u64, rng: &mut impl CryptoRng) -> Result<()> {
        let mine = self.devices.root;
        let opened = self.store.immediate_transaction(|tx| {
            root_lock::unlock(tx, k, |seed| RootIdentity::from_seed(seed).public() == mine)
        })?;
        let Some(seed) = opened else {
            return Err(CoreError::NotAdmin);
        };
        let root = RootIdentity::from_seed(&seed);
        self.rescue = rescue_keys_of(Some(&root))?;
        self.root = Some(root);
        let Core {
            store,
            root,
            rescue,
            device,
            ..
        } = self;
        store.transaction(|tx| {
            rescue::cache_cert(tx, root.as_ref(), rescue.as_ref())?;
            let waiting = tx
                .get_meta::<Vec<DeviceId>>(remove::META_DEFERRED_REMOVALS)?
                .unwrap_or_default();
            tx.delete_meta(remove::META_DEFERRED_REMOVALS)?;
            for sender in waiting {
                remove::on_remove_me(tx, device, root.as_ref(), sender, None, now, rng)?;
            }
            Ok(())
        })?;
        self.reload_own_devices()?;
        Ok(())
    }

    /// Seals the root again from the recovery `phrase`, to the new
    /// protection key `k`: for a device whose protection key is gone (the
    /// platform deletes it with the passcode), which still holds the root
    /// sealed but can no longer open it. The phrase must derive the root of
    /// my device list (`InvalidPhrase` otherwise). The root is unlocked.
    pub fn reseal_root(
        &mut self,
        phrase: &str,
        k: &[u8; 32],
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        let root = RootIdentity::from_phrase(phrase)?;
        if root.public() != self.devices.root {
            return Err(CoreError::InvalidPhrase);
        }
        if !root_lock::holds_seed(&self.store)? {
            return Err(CoreError::NotAdmin);
        }
        let seed = root.to_seed();
        self.store
            .immediate_transaction(|tx| root_lock::reseal(tx, &seed, k))?;
        self.store.checkpoint_truncate()?;
        self.unlock_root(k, now, rng)
    }

    /// Forgets the unlocked root (the app going to the background): what
    /// needs it waits for the next `unlock_root`. A root held in clear (no
    /// protection key) stays.
    pub fn lock_root(&mut self) -> Result<()> {
        if root_lock::is_sealed(&self.store)? {
            self.root = None;
            self.rescue = None;
        }
        Ok(())
    }

    /// My rescue device's introduction mailboxes over the poll window
    /// (`MAX_POLL_BACK_DAYS` back to the next day), as `(mailbox, day)`,
    /// oldest day first: the part of `watched_mailbox_groups`' introductions
    /// that only the root device watches. Empty elsewhere, and while
    /// awaiting the link.
    pub fn watched_rescue_mailboxes(&self, now: u64) -> Vec<(MailboxId, u32)> {
        let Some(rescue) = self.rescue_device().filter(|_| !self.pending) else {
            return Vec::new();
        };
        self.watched_days(now)
            .into_iter()
            .filter_map(|d| Some((rescue_mailbox(&rescue, d)?, d)))
            .collect()
    }

    /// The part of `own_mailboxes` a push wake subscription may name: all
    /// of it but my rescue device's introduction mailboxes. Those are only
    /// polled (R52): a subscription would show a node the rescue device's
    /// keys, which a phrase restore keeps, so the node could link the old
    /// and the restored device and compute the rescue mailbox of every
    /// future day. Rescue copies leave 48 h late by construction, so the
    /// next full sync is soon enough. A storage read error is returned.
    pub fn own_wake_mailboxes(&self, days: &[u32]) -> Result<Vec<(MailboxId, u32)>> {
        let own = self.own_mailboxes(days)?;
        let Some(rescue) = self.rescue_device() else {
            return Ok(own);
        };
        Ok(own
            .into_iter()
            .filter(|(m, d)| Some(*m) != rescue_mailbox(&rescue, *d))
            .collect())
    }

    /// Signs the owner message of a push subscription (`subscription_hash`,
    /// see `barking_packet::owner_message`) to prove this device owns
    /// `mailbox`, its introduction mailbox for `day`, with the device key
    /// blinded for `day` (spec B3): the proof shows that day's blinded key
    /// only, never the device's long-term keys. The message is derived here,
    /// so no key ever signs caller-chosen bytes. `None` while awaiting the
    /// link, or for any other mailbox: my rescue device's mailbox included,
    /// which gets no wake subscription (`own_wake_mailboxes`).
    pub fn sign_intro_ownership(
        &self,
        mailbox: &MailboxId,
        day: u32,
        subscription_hash: &[u8; 32],
    ) -> Option<IntroOwnerSignature> {
        if self.pending {
            return None;
        }
        let blinded = barking_packet::blind_public(&self.device.public().sig, day)?;
        let intro = intro::my_intro(&self.store).ok()?;
        let day_key = barking_packet::intro_day_key(&intro.secret, day);
        if *mailbox != barking_packet::intro_mailbox_blinded(&blinded, day, &day_key) {
            return None;
        }
        let message = barking_packet::owner_message(subscription_hash, day, &blinded);
        let (signed_by, signature) = self.device.sign_blinded(day, &message);
        debug_assert_eq!(signed_by, blinded);
        Some(IntroOwnerSignature {
            blinded,
            day_key,
            signature,
        })
    }

    /// Records that the mailboxes were polled at `now`. To be called after
    /// polling all mailboxes successfully; deliberately overwrites the
    /// previous value. The polling window no longer depends on it (it always
    /// covers the whole lifetime); `last_polled_day` reads it back.
    pub fn mark_polled(&mut self, now: u64) -> Result<()> {
        self.store.transaction(|tx| {
            requests::purge_requests(tx, now)?;
            tx.put_meta(META_LAST_POLLED, &day_of(now))
        })
    }

    /// Day of the last poll recorded by `mark_polled`, if any.
    pub fn last_polled_day(&self) -> Result<Option<u32>> {
        self.store.get_meta(META_LAST_POLLED)
    }

    /// Days to poll: `MAX_POLL_BACK_DAYS` back to the next day, whatever
    /// the last poll. A packet sealed offline lands in the mailbox of its
    /// seal day and may be deposited any time within its lifetime, after a
    /// poll already covered that day.
    fn watched_days(&self, now: u64) -> Vec<u32> {
        let today = day_of(now);
        let start = today.saturating_sub(MAX_POLL_BACK_DAYS);
        (start..=today.saturating_add(1)).collect()
    }

    /// Security code to compare with the contact.
    pub fn safety_number(&self, contact: &Fingerprint) -> Result<String> {
        self.store
            .get_contact(*contact)?
            .ok_or(CoreError::UnknownContact)?;
        Ok(safety_number(&self.fingerprint(), contact))
    }

    /// The `limit` most recent events, from oldest to newest.
    pub fn transparency_log(&self, limit: usize) -> Result<Vec<(u64, TransparencyEvent)>> {
        self.store
            .recent_events(limit)?
            .into_iter()
            .map(|(at, bytes)| {
                postcard::from_bytes(&bytes)
                    .map(|e| (at, e))
                    .map_err(|_| CoreError::Store("unreadable event".into()))
            })
            .collect()
    }

    /// Entries of type `kind` (`TransparencyEvent::kind`) dated `since` or
    /// later, oldest first.
    ///
    /// Read by type, never through the window of the newest rows: a
    /// contact's routine noise cannot push a proof out of it (spec B5). A
    /// proof (`LogClass::Proof`) stays until it is 30 days old; a security
    /// entry within its own cap.
    pub fn events_of_kind(&self, kind: u32, since: u64) -> Result<Vec<(u64, TransparencyEvent)>> {
        self.store
            .events_of_kind(kind, since)?
            .into_iter()
            .map(|(at, bytes)| {
                postcard::from_bytes(&bytes)
                    .map(|e| (at, e))
                    .map_err(|_| CoreError::Store("unreadable event".into()))
            })
            .collect()
    }

    /// A page of the log, newest first: up to `limit` events older than the
    /// event `before` (none: from the newest), with their ids. Paging by id
    /// keeps a page stable while events are appended or purged.
    /// `security_only` keeps the security class only.
    pub fn transparency_page(
        &self,
        limit: usize,
        before: Option<i64>,
        security_only: bool,
    ) -> Result<Vec<(i64, u64, TransparencyEvent)>> {
        self.store
            .transparency_page(limit, before, security_only)?
            .into_iter()
            .map(|(id, at, bytes)| {
                postcard::from_bytes(&bytes)
                    .map(|e| (id, at, e))
                    .map_err(|_| CoreError::Store("unreadable event".into()))
            })
            .collect()
    }

    /// Devices of a contact as its card lists them: (id, name, issue date).
    pub fn contact_devices(&self, contact: &Fingerprint) -> Result<Vec<(DeviceId, String, u64)>> {
        let row = self
            .store
            .get_contact(*contact)?
            .ok_or(CoreError::UnknownContact)?;
        Ok(load_card(&row.card)?
            .devices
            .certs
            .iter()
            .map(|c| (c.device.id(), c.name.clone(), c.issued_at))
            .collect())
    }

    /// Expires the packets that no node accepted in time (`expire_due`),
    /// purges the expired ones that await no verdict, then returns the
    /// bytes to (re)transmit, from oldest to newest. A packet stays there
    /// until its receipt ack or its expiry; a deposited one until its
    /// verdict (`confirm_expired`).
    pub fn pending_outbox(&mut self, now: u64) -> Result<Vec<Vec<u8>>> {
        self.expire_due(now)?;
        self.store.transaction(|tx| {
            admin::purge_expired(tx, now)?;
            sweep_skipped(tx, now)?;
            Ok(tx
                .outbox_pending(now)?
                .into_iter()
                .map(|(_, bytes)| bytes)
                .collect())
        })
    }

    /// Removes an undeliverable packet (encoded `bytes`) from the send
    /// queue, for example one whose expiry a node refused as too far in
    /// the future: it will never be accepted, so its pending deliveries are
    /// `NotDelivered` from `now`. A packet a node already accepted stays
    /// queued for its verdict (`confirm_expired`): only the network may
    /// fail it. `true` if it left the queue.
    pub fn drop_outbox_packet(&mut self, bytes: &[u8], now: u64) -> Result<bool> {
        let Ok(packet) = Packet::decode(bytes) else {
            return Ok(false);
        };
        let (dropped, failed) = self.store.transaction(|tx| {
            if delivery::on_network(tx, packet.id)? {
                return Ok((false, Vec::new()));
            }
            let mut failed = vec![delivery::fail(
                tx,
                packet.id,
                MessageStatus::Pending,
                now,
                now,
            )?];
            failed.extend(delivery::fail_rescue(
                tx,
                packet.id,
                MessageStatus::Pending,
                now,
            )?);
            Ok((tx.outbox_remove(packet.id)?, failed))
        })?;
        for f in failed {
            self.settle(f);
        }
        Ok(dropped)
    }

    /// Sets the directory of the attachment files (`DeviceConfig.attachments_dir`),
    /// in memory: the app gives it at each opening. Nothing is created
    /// before a file is stored there.
    pub fn set_attachments_dir(&mut self, dir: PathBuf) {
        self.attachment_files = Some(AttachmentFiles::new(dir));
    }

    /// Sets the share extension's staging folder (spec partie G), in
    /// memory: from then on `queue_attachments` takes a source only from
    /// under it, every link of its path resolved, so that a link or a path
    /// planted in the shared container (to the database, the keys) is never
    /// moved in nor uploaded. Unset, any regular file is taken.
    pub fn set_share_inbox(&mut self, dir: PathBuf) {
        self.share_inbox = Some(dir);
    }

    /// The attachment files, once `set_attachments_dir` was called.
    pub fn attachment_files(&self) -> Option<&AttachmentFiles> {
        self.attachment_files.as_ref()
    }

    /// Opaque state of a transport (for example poll positions and deposits
    /// per node of the CLI), kept in the encrypted database under `transport/<key>`.
    /// `key`: 1 to 64 ASCII alphanumeric characters, `_` or `-`.
    pub fn transport_state(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.store.get_meta(&transport_key(key)?)
    }

    /// Replaces a transport's state (at most `MAX_TRANSPORT_STATE` bytes).
    pub fn set_transport_state(&mut self, key: &str, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_TRANSPORT_STATE {
            return Err(CoreError::TooLarge);
        }
        self.store.put_meta(&transport_key(key)?, &bytes)
    }

    /// Logs a transport event (deposit or poll on a node, a node set aside,
    /// blocked or unblocked): only `NodeDeposit`, `NodeFetch`,
    /// `NodeAvoided`, `NodeBlocked` and `NodeUnblocked` are accepted.
    pub fn log_transport_event(&mut self, event: TransparencyEvent, now: u64) -> Result<()> {
        if !matches!(
            event,
            TransparencyEvent::NodeDeposit { .. }
                | TransparencyEvent::NodeFetch { .. }
                | TransparencyEvent::NodeAvoided { .. }
                | TransparencyEvent::NodeBlocked { .. }
                | TransparencyEvent::NodeUnblocked { .. }
        ) {
            return Err(CoreError::Malformed("transport event"));
        }
        log(&self.store, now, None, &event)
    }

    /// The message `id` of the conversation with `contact`, for a quote.
    /// `None` if it is absent (not received yet, deleted, an ephemeral due
    /// at `now`) or belongs to another conversation.
    pub fn message_in(
        &self,
        contact: &Fingerprint,
        id: MessageId,
        now: u64,
    ) -> Result<Option<MessageRow>> {
        self.store.message_in(*contact, id, now)
    }

    /// History with a contact shown at `now`, from oldest to newest: an
    /// ephemeral due is left out even before `expire_ephemeral` erases it.
    pub fn messages_with(&self, contact: &Fingerprint, now: u64) -> Result<Vec<MessageRow>> {
        self.store.messages_with(*contact, now)
    }
}

/// The rescue keys of the root `root` (spec §7.1), if there is one.
fn rescue_keys_of(root: Option<&RootIdentity>) -> Result<Option<RescueKeys>> {
    root.map(|r| RescueKeys::from_seed(&r.to_seed()))
        .transpose()
}

/// Purges too-old skipped keys from all sessions, even
/// inactive ones; rewrites only the modified sessions. An unreadable session
/// is ignored (it must not block opening). A `now` very far
/// in the future purges keys irreversibly, exactly like
/// decryption.
fn sweep_skipped(q: &impl Queries, now: u64) -> Result<()> {
    for mut row in q.all_sessions()? {
        let Ok(mut state) = de_state(&row.state) else {
            continue;
        };
        if state.purge_skipped(now) {
            let new = ser_state(&state)?;
            // The old serialized state contains the purged keys.
            let mut old = std::mem::replace(&mut row.state, new);
            old.zeroize();
            q.put_session(&row)?;
        }
    }
    Ok(())
}

/// Refuses to overwrite an already initialized database.
fn ensure_empty(store: &Store) -> Result<()> {
    if store.get_meta::<Vec<u8>>(META_DEVICE)?.is_some() {
        return Err(CoreError::Store("database already initialized".into()));
    }
    Ok(())
}

/// Session identifier: `BLAKE3(ek)[..16]`, where `ek` is the ephemeral PQXDH
/// key of the initial message (never the packet's sealing ephemeral).
fn session_id(ek: &[u8; 32]) -> [u8; 16] {
    let mut id = [0u8; 16];
    id.copy_from_slice(&blake3::hash(ek).as_bytes()[..16]);
    id
}

/// Ratchet associated data: `IK_A || IK_B` (PQXDH), then the
/// full identifiers of both devices (initiator, responder).
///
/// The proof of possession of a certificate covers only the signing key,
/// not the X25519 key: a card could pair its own signing key
/// with a third party's `dh` key. The device identifier hashes both keys;
/// binding it here makes any session fail whose two sides do not see
/// exactly the same devices.
fn session_ad(pqxdh_ad: &[u8], initiator: &DeviceId, responder: &DeviceId) -> Vec<u8> {
    let mut ad = Vec::with_capacity(pqxdh_ad.len() + 32);
    ad.extend_from_slice(pqxdh_ad);
    ad.extend_from_slice(&initiator.0);
    ad.extend_from_slice(&responder.0);
    ad
}

fn log(
    q: &impl Queries,
    at: u64,
    packet: Option<PacketId>,
    event: &TransparencyEvent,
) -> Result<()> {
    log_about(q, at, packet, None, event)
}

/// `log`, the entry filed under `contact` (the contact that triggered it,
/// `log_limit::log_per_contact`).
fn log_about(
    q: &impl Queries,
    at: u64,
    packet: Option<PacketId>,
    contact: Option<Fingerprint>,
    event: &TransparencyEvent,
) -> Result<()> {
    let bytes = postcard::to_allocvec(event).map_err(|_| CoreError::Store("event".into()))?;
    // The variant index heads the postcard form (`TransparencyEvent::kind`).
    let kind = postcard::take_from_bytes::<u32>(&bytes)
        .ok()
        .map(|(k, _)| k);
    q.append_event_as(at, packet, event.class(), kind, contact, &bytes)
}

/// My devices as stored: my signed list and the key packets
/// of my other devices. Same source on the admin (`link_device`)
/// and on a linked device (`finish_link`); absent while a link is
/// pending.
pub(super) struct OwnDevices {
    pub list: DeviceList,
    pub bundles: Vec<VersionedBundle>,
}

impl OwnDevices {
    pub fn read(q: &impl Queries) -> Result<Option<OwnDevices>> {
        let Some(list) = q.get_meta::<DeviceList>(META_DEVICE_LIST)? else {
            return Ok(None);
        };
        let bundles = q
            .get_meta::<Vec<VersionedBundle>>(META_LINKED_BUNDLES)?
            .unwrap_or_default();
        Ok(Some(OwnDevices { list, bundles }))
    }

    /// My other devices (all except `me`), with their versioned key packet
    /// if known.
    pub fn others(&self, me: &DevicePublic) -> Vec<(DevicePublic, Option<VersionedBundle>)> {
        self.list
            .certs
            .iter()
            .filter(|c| c.device != *me)
            .map(|c| {
                let bundle = self
                    .bundles
                    .iter()
                    .find(|b| b.bundle.device == c.device)
                    .cloned();
                (c.device, bundle)
            })
            .collect()
    }
}

/// The current key packet of `device`: the current generation of the ring
/// read in `q` (never a copy kept in memory), versioned and signed by
/// `device`.
pub(super) fn own_bundle(q: &impl Queries, device: &DeviceKeys) -> Result<VersionedBundle> {
    Ok(ring::load_ring(q)?.current_bundle(device))
}

fn load_card(bytes: &[u8]) -> Result<ContactCard> {
    ContactCard::decode(bytes).map_err(|_| CoreError::Store("unreadable stored card".into()))
}

fn ser_state(state: &RatchetState) -> Result<Vec<u8>> {
    postcard::to_allocvec(state).map_err(|_| CoreError::Store("serialization".into()))
}

fn de_state(bytes: &[u8]) -> Result<RatchetState> {
    postcard::from_bytes(bytes).map_err(|_| CoreError::Store("corrupted session".into()))
}

/// Same bytes as on the wire ([`InitialMessage::encode`]).
fn ser_init(init: &InitialMessage) -> Result<Vec<u8>> {
    init.encode()
        .map_err(|_| CoreError::Store("serialization".into()))
}

fn de_init(bytes: &[u8]) -> Result<InitialMessage> {
    InitialMessage::decode(bytes).map_err(|_| CoreError::Store("corrupted session".into()))
}
