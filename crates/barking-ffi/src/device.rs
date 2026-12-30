//! `Device`: one identity on this device. Each call takes the lock, opens the
//! core, works, closes the core and releases the lock (spec iOS foundations
//! §3.3): the app never holds the database while suspended.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_core::attachment::NetKind;
use barking_core::contact::ContactCard;
use barking_core::core::{InviteOutcome, MediaUse};
use barking_core::identity::Fingerprint;
use barking_core::store::{DeliverySummary, Direction};
use barking_core::{Core, CoreError};
use barking_net::AfterSilence;
use barking_net::geo::IpDb;
use barking_net::media::{HttpsTransport, MediaKeys};
use zeroize::{Zeroize, Zeroizing};

use crate::attachments::{AttachmentInfo, Transfers, message_attachments};
use crate::delivery::{Delivery, DeliveryState, delivery_of, state_of};
use crate::lock::DbLock;
use crate::media::{MediaInfo, MediaUnavailableInfo, message_media};
use crate::reactions::{Quote, ReactionChip, chips_of, quote_of};
use crate::requests::{InviteLine, invite_line};
use crate::rescue::Rescues;
use crate::{BarkingError, guard};

/// The share extension's staging folder, beside the attachment directory
/// in the shared container (`SharedPaths.shareInbox` of the app:
/// `<container>/share-inbox`, `attachments_dir` being
/// `<container>/attachments`). `queue_attachments` takes a source only from
/// under it.
pub(crate) const SHARE_INBOX_DIR: &str = "share-inbox";

/// Where the database lives and how to open it.
#[derive(Clone, uniffi::Record)]
pub struct DeviceConfig {
    /// SQLCipher database, in the shared container.
    pub db_path: String,
    /// Lock file, next to the database.
    pub lock_path: String,
    /// 32-byte database key (from the keychain).
    pub db_key: Vec<u8>,
    /// Longest wait for the lock: 2 s in the extension, 10 s in the app.
    pub lock_timeout_ms: u64,
    /// Accept non-routable node addresses (development builds only).
    pub allow_private: bool,
    /// Directory of the attachment files, in the shared container (App
    /// Group): the app's only. Empty in the notification and share
    /// extensions: their core has no attachment directory, so it never
    /// sweeps it (it could remove a file the app has just imported and not
    /// yet linked) and runs no transfer (`run_attachment_transfers`).
    pub attachments_dir: String,
}

/// Never prints the key.
impl std::fmt::Debug for DeviceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceConfig")
            .field("db_path", &self.db_path)
            .field("lock_path", &self.lock_path)
            .field("db_key", &"<redacted>")
            .field("lock_timeout_ms", &self.lock_timeout_ms)
            .field("allow_private", &self.allow_private)
            .field("attachments_dir", &self.attachments_dir)
            .finish()
    }
}

/// A new identity and its recovery phrase, shown once.
#[derive(uniffi::Record)]
pub struct CreatedDevice {
    pub device: Arc<Device>,
    pub recovery_phrase: String,
}

#[derive(Debug, uniffi::Record)]
pub struct Contact {
    pub fingerprint: String,
    pub alias: Option<String>,
    pub display_name: String,
    pub verified: bool,
    /// Blocked: left out of `contacts` and `chat_summaries`, listed by
    /// `blocked_contacts`.
    #[uniffi(default = false)]
    pub blocked: bool,
    /// The line under the name (spec §11.1): the invitation I sent, with
    /// "Accepted" shown for 7 days only.
    pub invite_line: InviteLine,
    /// I added this contact myself and my invitation never went (it failed
    /// or was not sent), and nothing came from them since (ruling R55):
    /// the conversation says they haven't received it. Never for a contact
    /// whose invitation I accepted, nor an established one.
    #[uniffi(default = false)]
    pub invitation_missing: bool,
}

/// The contact `c` as the lists show it at `now`.
pub(crate) fn contact_of(
    core: &Core,
    c: barking_core::ContactSummary,
    now: u64,
) -> Result<Contact, BarkingError> {
    let state = core.invite_state(&c.fingerprint, now)?;
    Ok(Contact {
        fingerprint: c.fingerprint.to_string(),
        alias: c.alias,
        display_name: c.display_name,
        verified: c.verified,
        blocked: c.blocked,
        invite_line: invite_line(state, now),
        invitation_missing: core.invite_outcome(&c.fingerprint)? == InviteOutcome::NotSent,
    })
}

#[derive(Debug, uniffi::Record)]
pub struct Message {
    /// Stable, increasing: retries and unread marks refer to it.
    pub id: i64,
    pub outgoing: bool,
    pub body: String,
    /// Unix time, in seconds.
    pub at: u64,
    /// Delivery of a sent message; `None` for a received message, or one
    /// sent from another of my devices.
    #[uniffi(default = None)]
    pub delivery: Option<Delivery>,
    /// Route badge: `internet:N` (N distinct relay nodes), `None` while
    /// none is recorded.
    #[uniffi(default = None)]
    pub route: Option<String>,
    /// What this message answers, if it is a reply.
    #[uniffi(default = None)]
    pub reply_to: Option<Quote>,
    /// The emoji under it, in first-seen order (spec reply/reactions §5.4).
    #[uniffi(default = [])]
    pub reactions: Vec<ReactionChip>,
    /// Send state of my reactions toward the contact; `None` when I have no
    /// tracked send (nothing sent, or no session when I last changed them).
    #[uniffi(default = None)]
    pub my_reaction_state: Option<DeliveryState>,
    /// A placeholder for content this version cannot read (`body` is empty):
    /// the row asks for a newer version of the app.
    #[uniffi(default = false)]
    pub needs_update: bool,
    /// Delay of an ephemeral message, in seconds: it is erased that long
    /// after it is seen. `None` for a plain message.
    #[uniffi(default = None)]
    pub ttl_secs: Option<u32>,
    /// Unix seconds an ephemeral was first seen on one of my devices;
    /// `None` while it was never shown (or for a plain message). Until it
    /// is set, `expire_at` is only the "never shown" ceiling.
    #[uniffi(default = None)]
    pub seen_at: Option<u64>,
    /// Unix seconds an ephemeral is erased at (`seen_at + ttl_secs`, or the
    /// "never shown" ceiling); `None` for a plain message.
    #[uniffi(default = None)]
    pub expire_at: Option<u64>,
    /// The attachments of this message, in album order (`body` is then
    /// its caption), as read on the network last given to `set_network`;
    /// `Device::attachments` adds the progress of a running transfer.
    #[uniffi(default = [])]
    pub attachments: Vec<AttachmentInfo>,
    /// The media this message is, from a provider; `body` then reads its
    /// kind ("GIF", "Sticker"...; never its title). `None` for a text, and
    /// for a media from a source this client does not know (see
    /// `media_unavailable`).
    #[uniffi(default = None)]
    pub media: Option<MediaInfo>,
    /// A media from a source this client does not know: shown as
    /// unavailable, at its size. Never set with `media`.
    #[uniffi(default = None)]
    pub media_unavailable: Option<MediaUnavailableInfo>,
}

#[derive(uniffi::Object)]
pub struct Device {
    config: DeviceConfig,
    key: [u8; 32],
    /// The embedded IP base (`set_ipdb_path`), opened at its first use.
    ipdb: Mutex<IpDbSlot>,
    /// The requests as the last sync of this device left them (in memory
    /// only): the next sync reports those that moved since, whatever moved
    /// them (`net::RequestStamp`).
    pub(crate) requests_seen: Mutex<Option<Vec<crate::net::RequestStamp>>>,
    /// The app's media provider keys (`configure_media`), in memory only.
    pub(crate) media_keys: Mutex<MediaKeys>,
    /// The HTTPS client of the media calls, built at the first one.
    pub(crate) media_transport: Mutex<Option<Arc<HttpsTransport>>>,
    /// Media uses not counted yet: the database was busy (a sync) when the
    /// call ended. Counted with the next use (`media::DeviceGate`): what,
    /// when, and the UTC offset given with the call.
    pub(crate) media_uncounted: Mutex<Vec<(u8, MediaUse, u64, i32)>>,
    /// The protection key of the root seed (`unlock_root`), in memory only,
    /// while the app is in the foreground: each opening of the core unlocks
    /// the root with it. Never set in the notification extension.
    root_key: Mutex<Option<Zeroizing<[u8; 32]>>>,
    /// The network the app last reported (`set_network`), in memory only:
    /// `Constrained` until it does. Read at the start of each automatic
    /// resend pass (and each manual Retry) for the re-upload guards.
    network: Mutex<NetworkKind>,
    /// The attachment transfer run of this process, its progress and the
    /// cancels it must see (in memory only).
    pub(crate) transfers: Transfers,
    /// The rescue entry of this process, and whether it was stopped (in
    /// memory only).
    pub(crate) rescue: Rescues,
    /// The relays just proven alive after a silence, for the next syncs to
    /// start with (`SyncOptions::after_silence`). In memory only.
    pub(crate) after_silence: Mutex<AfterSilence>,
}

/// The network the phone uses, as the app sees it (plan, "network kind"):
/// Low Data Mode is `Constrained` whatever the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum NetworkKind {
    Wifi,
    Cellular,
    Constrained,
}

impl From<NetworkKind> for NetKind {
    fn from(k: NetworkKind) -> Self {
        match k {
            NetworkKind::Wifi => NetKind::Wifi,
            NetworkKind::Cellular => NetKind::Cellular,
            NetworkKind::Constrained => NetKind::Constrained,
        }
    }
}

/// Where the root of this device stands (security review M4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RootState {
    /// This device does not hold the root (a linked device).
    None,
    /// Held without protection: `protect_root` was never called, or the
    /// phone has no passcode.
    Unprotected,
    /// Sealed, not unlocked in this process.
    Locked,
    /// Sealed, unlocked until `lock_root`.
    Unlocked,
}

impl From<barking_core::core::RootState> for RootState {
    fn from(s: barking_core::core::RootState) -> Self {
        use barking_core::core::RootState as S;
        match s {
            S::None => RootState::None,
            S::Unprotected => RootState::Unprotected,
            S::Locked => RootState::Locked,
            S::Unlocked => RootState::Unlocked,
        }
    }
}

/// A protection key handed by the app: exactly 32 bytes, the copy zeroized.
fn protection_key(mut k: Vec<u8>) -> Result<Zeroizing<[u8; 32]>, BarkingError> {
    let key: Result<[u8; 32], _> = k.as_slice().try_into();
    k.zeroize();
    key.map(Zeroizing::new)
        .map_err(|_| BarkingError::invalid("protection key must be 32 bytes"))
}

/// Where the IP base is and, once opened, the base. An open that failed is
/// not tried again until a new path is given.
#[derive(Default)]
struct IpDbSlot {
    path: Option<PathBuf>,
    db: Option<Arc<IpDb>>,
    tried: bool,
}

/// New identity (`Device::create`). A free function: UniFFI constructors
/// return the object itself, not a record.
#[uniffi::export]
pub fn create_device(
    config: DeviceConfig,
    device_name: String,
) -> Result<CreatedDevice, BarkingError> {
    Device::create(config, device_name)
}

/// Switches this process to the test stamp (`barking_core::stamp::LIGHT`):
/// for an app run by its tests, before any identity is created or opened,
/// since a card stamped one way fails the other's check. True if switched;
/// a release build never switches and returns false.
#[uniffi::export]
pub fn use_light_stamps() -> bool {
    #[cfg(debug_assertions)]
    {
        barking_core::stamp::use_light_params();
        true
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

/// A database file is present (whether its key is right or not).
#[uniffi::export]
pub fn device_exists(mut config: DeviceConfig) -> bool {
    config.db_key.zeroize();
    db_exists(&config.db_path)
}

fn db_exists(db_path: &str) -> bool {
    Path::new(db_path).exists()
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Device {
    /// `after_silence`, to read or to replace.
    pub(crate) fn after_silence(&self) -> MutexGuard<'_, AfterSilence> {
        self.after_silence
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the key out of `config` (spec §7.1): it lives once, in
    /// `Device::key`, zeroized when the device goes. Each call reopens the
    /// database, so the key stays for the device's lifetime. The copies made
    /// on the way in (Swift, the UniFFI buffer) are outside this crate.
    fn new(mut config: DeviceConfig) -> Result<Device, BarkingError> {
        let key: Result<[u8; 32], _> = config.db_key.as_slice().try_into();
        config.db_key.zeroize();
        let key = key.map_err(|_| BarkingError::invalid("database key must be 32 bytes"))?;
        Ok(Device {
            config,
            key,
            ipdb: Mutex::default(),
            requests_seen: Mutex::default(),
            media_keys: Mutex::default(),
            media_transport: Mutex::default(),
            media_uncounted: Mutex::default(),
            root_key: Mutex::default(),
            network: Mutex::new(NetworkKind::Constrained),
            transfers: Transfers::default(),
            rescue: Rescues::default(),
            after_silence: Mutex::default(),
        })
    }

    fn lock(&self) -> Result<DbLock, BarkingError> {
        DbLock::acquire(
            Path::new(&self.config.lock_path),
            Duration::from_millis(self.config.lock_timeout_ms),
        )
    }

    /// New identity. An existing database is never touched: `InvalidInput`.
    /// A creation that fails removes the file it started, so that the next
    /// attempt starts clean.
    pub fn create(
        config: DeviceConfig,
        device_name: String,
    ) -> Result<CreatedDevice, BarkingError> {
        guard(move || {
            let mut phrase = String::new();
            let device = Device::init(config, |path, key| {
                let (core, p) = Core::create(path, key, &device_name, now(), &mut rand::rng())?;
                phrase = p.as_str().to_owned();
                Ok::<_, CoreError>(core)
            })?;
            Ok(CreatedDevice {
                device: Arc::new(device),
                recovery_phrase: phrase,
            })
        })
    }

    /// Creates the database with `make`, under the lock, never over an
    /// existing one; removes the file if `make` fails.
    pub(crate) fn init<E: Into<BarkingError>>(
        config: DeviceConfig,
        make: impl FnOnce(&Path, &[u8; 32]) -> Result<Core, E>,
    ) -> Result<Device, BarkingError> {
        let device = Device::new(config)?;
        let lock = device.lock()?;
        // Checked under the lock: two creations cannot both pass.
        if db_exists(&device.config.db_path) {
            return Err(BarkingError::invalid("database already exists"));
        }
        let path = PathBuf::from(&device.config.db_path);
        match make(&path, &device.key) {
            Ok(core) => drop(core),
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return Err(e.into());
            }
        }
        drop(lock);
        Ok(device)
    }

    pub(crate) fn allow_private(&self) -> bool {
        self.config.allow_private
    }

    /// The attachment directory, `None` in an extension (empty).
    pub(crate) fn attachments_dir(&self) -> Option<PathBuf> {
        let dir = &self.config.attachments_dir;
        (!dir.is_empty()).then(|| PathBuf::from(dir))
    }

    /// Gives `core` the attachment directory, if this process has one: at
    /// every opening. With it, the share inbox beside it
    /// (`SHARE_INBOX_DIR`): a queued source must lie under it.
    fn attach_files(&self, core: &mut Core) {
        if let Some(dir) = self.attachments_dir() {
            if let Some(container) = dir.parent() {
                core.set_share_inbox(container.join(SHARE_INBOX_DIR));
            }
            core.set_attachments_dir(dir);
        }
    }

    /// The network last reported by the app (`set_network`),
    /// `Constrained` until then.
    pub(crate) fn network(&self) -> NetKind {
        (*self.network.lock().unwrap_or_else(PoisonError::into_inner)).into()
    }

    /// The IP base given to `set_ipdb_path`, opened at the first call that
    /// needs it and kept. `None` without a path, or if it does not open (a
    /// warning, once, without the path: origins then read as not in the
    /// base).
    pub(crate) fn ipdb(&self) -> Option<Arc<IpDb>> {
        let mut slot = self.ipdb.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.db.is_none() && !slot.tried {
            slot.tried = true;
            let path = slot.path.clone()?;
            match IpDb::open(&path) {
                Ok(db) => slot.db = Some(Arc::new(db)),
                Err(_) => tracing::warn!("the IP base does not open: origins are not checked"),
            }
        }
        slot.db.clone()
    }

    /// Runs `f` on the opened core, under the lock. The core is closed before
    /// the lock is released.
    pub(crate) fn with_core<T>(
        &self,
        f: impl FnOnce(&mut Core) -> Result<T, BarkingError>,
    ) -> Result<T, BarkingError> {
        let lock = self.lock()?;
        self.run_on_core(lock, f)
    }

    /// Runs `f` like `with_core`, waiting at most `wait` for the lock (and
    /// never longer than the configured wait).
    pub(crate) fn with_core_within<T>(
        &self,
        wait: Duration,
        f: impl FnOnce(&mut Core) -> Result<T, BarkingError>,
    ) -> Result<T, BarkingError> {
        let wait = wait.min(Duration::from_millis(self.config.lock_timeout_ms));
        let lock = DbLock::acquire(Path::new(&self.config.lock_path), wait)?;
        self.run_on_core(lock, f)
    }

    /// Runs the sync `f` like `with_core`, its lock open to the reads of
    /// this process (`with_core_read`) for its whole run.
    pub(crate) fn with_core_sync<T>(
        &self,
        f: impl FnOnce(&mut Core) -> Result<T, BarkingError>,
    ) -> Result<T, BarkingError> {
        let lock = DbLock::acquire_for_sync(
            Path::new(&self.config.lock_path),
            Duration::from_millis(self.config.lock_timeout_ms),
        )?;
        self.run_on_core(lock, f)
    }

    /// Runs `f`, a read, on the opened core. During a sync of this process it
    /// does not wait for the sync: it joins its lock and reads through a
    /// read-only connection, beside the sync's (the core then leaves the due
    /// packets to the sync to expire, `Core::expire_due`). Otherwise as
    /// `with_core`. A write in `f` fails while it joins (`Storage`).
    pub(crate) fn with_core_read<T>(
        &self,
        f: impl FnOnce(&mut Core) -> Result<T, BarkingError>,
    ) -> Result<T, BarkingError> {
        let lock = DbLock::acquire_read(
            Path::new(&self.config.lock_path),
            Duration::from_millis(self.config.lock_timeout_ms),
        )?;
        if !lock.joined() {
            return self.run_on_core(lock, f);
        }
        let mut core = Core::open_read(&PathBuf::from(&self.config.db_path), &self.key)?;
        self.attach_files(&mut core);
        let out = f(&mut core);
        drop(core);
        drop(lock);
        out
    }

    /// Runs `f` on the core opened under `lock`; the core is closed before
    /// the lock is released.
    fn run_on_core<T>(
        &self,
        lock: DbLock,
        f: impl FnOnce(&mut Core) -> Result<T, BarkingError>,
    ) -> Result<T, BarkingError> {
        let mut core = Core::open(&PathBuf::from(&self.config.db_path), &self.key, now())?;
        self.attach_files(&mut core);
        // The files of messages deleted before a crash (or a sweep that
        // failed): removed now. Best effort; logged without a path.
        if let Err(e) = core.sweep_if_due(now()) {
            tracing::warn!("attachment files not swept at opening: {e}");
        }
        self.unlock_with_key(&mut core)?;
        let out = f(&mut core);
        drop(core);
        drop(lock);
        out
    }
}

impl Device {
    /// Unlocks the root of `core` with the protection key kept in memory,
    /// if any. A key that no longer opens it (the seed went to another
    /// device, or was sealed again) is forgotten.
    fn unlock_with_key(&self, core: &mut Core) -> Result<(), BarkingError> {
        let mut slot = self.root_key.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(k) = slot.as_ref() else {
            return Ok(());
        };
        match core.unlock_root(k, now(), &mut rand::rng()) {
            Ok(()) | Err(CoreError::NotAdmin) => Ok(()),
            Err(CoreError::Crypto) => {
                *slot = None;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }
}

#[uniffi::export]
impl Device {
    /// Sets this device's protection key `key` (32 random bytes the app
    /// keeps in the keychain behind the user's presence) and seals the root
    /// seed with it (security review M4). To be called on every device,
    /// admin or not, once the app has created the key; the key stays in
    /// memory, the root unlocked, until `lock_root`. A device already
    /// protected by another key: `Internal` unless `key` opens its seed.
    pub fn protect_root(&self, key: Vec<u8>) -> Result<RootState, BarkingError> {
        guard(move || {
            let k = protection_key(key)?;
            let state = self.with_core(|core| {
                core.protect_root(&k)?;
                Ok(core.root_state()?.into())
            })?;
            *self.root_key.lock().unwrap_or_else(PoisonError::into_inner) = Some(k);
            Ok(state)
        })
    }

    /// Unlocks the root with the protection key read after Face ID (or the
    /// passcode): kept in memory until `lock_root`, so that the operations
    /// that need the root (backup, rescue mailbox, linking) run. `Internal`
    /// if `key` does not open the seed. Nothing to open (no root here, or
    /// held unprotected) is not an error.
    pub fn unlock_root(&self, key: Vec<u8>) -> Result<(), BarkingError> {
        guard(move || {
            let k = protection_key(key)?;
            self.with_core(|core| match core.unlock_root(&k, now(), &mut rand::rng()) {
                Ok(()) | Err(CoreError::NotAdmin) => Ok(()),
                Err(e) => Err(e.into()),
            })?;
            *self.root_key.lock().unwrap_or_else(PoisonError::into_inner) = Some(k);
            Ok(())
        })
    }

    /// Seals the root again from the recovery `phrase` to the new
    /// protection `key`, when the old key is gone (the passcode was
    /// removed, which deletes it): `InvalidPhrase` for another identity's
    /// phrase. The root is unlocked, the key kept in memory.
    pub fn reseal_root(&self, phrase: String, key: Vec<u8>) -> Result<RootState, BarkingError> {
        guard(move || {
            let k = protection_key(key)?;
            let mut phrase = Zeroizing::new(phrase);
            let state = self.with_core(|core| {
                core.reseal_root(phrase.as_str(), &k, now(), &mut rand::rng())?;
                Ok(core.root_state()?.into())
            });
            phrase.zeroize();
            let state = state?;
            *self.root_key.lock().unwrap_or_else(PoisonError::into_inner) = Some(k);
            Ok(state)
        })
    }

    /// Forgets the protection key (the app going to the background): the
    /// root is locked again at the next opening of the core.
    pub fn lock_root(&self) {
        *self.root_key.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The network the phone now uses (`NWPath`, Low Data Mode as
    /// `Constrained`), given at start and on each change; kept in memory.
    /// Until the first call the device behaves as on `Constrained`: no
    /// attachment uploads again, nothing but voice messages downloads by
    /// itself. The app calls it before its first `sync` (whose automatic
    /// resends read it) and before any `run_attachment_transfers`; a run
    /// reads it as it starts, so the app starts a new one on a change.
    pub fn set_network(&self, kind: NetworkKind) {
        *self.network.lock().unwrap_or_else(PoisonError::into_inner) = kind;
    }

    /// Where the root of this device stands.
    pub fn root_state(&self) -> Result<RootState, BarkingError> {
        guard(|| self.with_core(|core| Ok(core.root_state()?.into())))
    }

    /// Whether this device has a protection key already (`protect_root`).
    pub fn root_protected(&self) -> Result<bool, BarkingError> {
        guard(|| self.with_core(|core| Ok(core.root_protected()?)))
    }
}

#[uniffi::export]
impl Device {
    /// Opens an existing identity: `NotFound` without a database, `Storage`
    /// if it does not open with this key.
    #[uniffi::constructor]
    pub fn open(config: DeviceConfig) -> Result<Arc<Device>, BarkingError> {
        guard(move || {
            let device = Device::new(config)?;
            if !db_exists(&device.config.db_path) {
                return Err(BarkingError::NotFound);
            }
            device.with_core(|_| Ok(()))?;
            Ok(Arc::new(device))
        })
    }

    /// The existing identity, without opening it: no lock taken, nothing
    /// read. For the extension, whose time and lock budget go to the quick
    /// sync alone (spec iOS foundations §5.3). A wrong key shows at the first
    /// call (`Storage`).
    #[uniffi::constructor]
    pub fn at(config: DeviceConfig) -> Result<Arc<Device>, BarkingError> {
        guard(move || {
            let device = Device::new(config)?;
            if !db_exists(&device.config.db_path) {
                return Err(BarkingError::NotFound);
            }
            Ok(Arc::new(device))
        })
    }

    /// Path of the embedded IP base (spec node transparency §6.3), which
    /// checks the origins the nodes declare. Read lazily, at the first call
    /// that shows an origin; nothing is checked before it is given. A new
    /// path replaces the base.
    pub fn set_ipdb_path(&self, path: String) {
        let mut slot = self.ipdb.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = IpDbSlot {
            path: Some(PathBuf::from(path)),
            ..IpDbSlot::default()
        };
    }

    pub fn fingerprint(&self) -> Result<String, BarkingError> {
        guard(|| self.with_core_read(|core| Ok(core.fingerprint().to_string())))
    }

    /// Signed contact card, as text (`ContactCard::to_text`).
    pub fn contact_card(&self, display_name: String) -> Result<String, BarkingError> {
        guard(|| self.with_core(|core| Ok(core.contact_card(&display_name)?.to_text())))
    }

    /// Adds a contact from its card; returns its fingerprint.
    pub fn add_contact(&self, card: String, alias: Option<String>) -> Result<String, BarkingError> {
        guard(|| {
            let card = ContactCard::from_text(&card).map_err(card_error)?;
            self.with_core(|core| {
                let fp = core
                    .add_contact(&card, alias.as_deref(), now(), &mut rand::rng())
                    .map_err(|e| match e {
                        CoreError::DeviceTaken { by } => device_taken(core, by),
                        other => card_error(other),
                    })?;
                Ok(fp.to_string())
            })
        })
    }

    /// Contacts, blocked ones left out (see `blocked_contacts`).
    pub fn contacts(&self) -> Result<Vec<Contact>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let t = now();
                core.contacts()?
                    .into_iter()
                    .filter(|c| !c.blocked)
                    .map(|c| contact_of(core, c, t))
                    .collect()
            })
        })
    }

    /// Blocked contacts, for the list where they are unblocked.
    pub fn blocked_contacts(&self) -> Result<Vec<Contact>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let t = now();
                core.contacts()?
                    .into_iter()
                    .filter(|c| c.blocked)
                    .map(|c| contact_of(core, c, t))
                    .collect()
            })
        })
    }

    /// Blocked fingerprints that are no contact (a blocked requester, or a
    /// blocked contact deleted since), sorted: `blocked_contacts` does not
    /// list them, and `unblock_contact` takes them.
    pub fn blocked_fingerprints(&self) -> Result<Vec<String>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                Ok(core
                    .blocked_strangers()?
                    .iter()
                    .map(ToString::to_string)
                    .collect())
            })
        })
    }

    /// Queues a text for `contact` (fingerprint or alias); the next sync sends it.
    /// `reply_to`: the row (`Message::id`) of a message of this conversation
    /// the text answers; `MessageNotFound` if it is not one (or is not
    /// quotable), nothing queued.
    /// `ttl_secs`: an ephemeral message, erased that long after it is seen
    /// (60 to 604 800 seconds, else `InvalidInput`, nothing queued); `None`
    /// for a plain one.
    #[uniffi::method(default(ttl_secs = None))]
    pub fn send_text(
        &self,
        contact: String,
        text: String,
        reply_to: Option<i64>,
        ttl_secs: Option<u32>,
    ) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| {
                let fp = core.resolve(&contact)?;
                // The packets are queued by the core in its transaction.
                core.send_message(&fp, &text, reply_to, ttl_secs, now(), &mut rand::rng())?;
                Ok(())
            })
        })
    }

    pub fn messages_with(&self, contact: String) -> Result<Vec<Message>, BarkingError> {
        guard(|| {
            let net = self.network();
            self.with_core_read(|core| {
                let fp = core.resolve(&contact)?;
                core.messages_with_delivery(&fp, now())?
                    .into_iter()
                    .map(|(m, d)| message_of(core, m, d, net))
                    .collect()
            })
        })
    }
}

/// A card that does not decode or verify is the caller's input.
/// `DeviceTaken` naming `by`, the contact that holds the device, with
/// its declared name (spec B4, B11).
pub(crate) fn device_taken(core: &Core, by: Fingerprint) -> BarkingError {
    let name = core
        .contacts()
        .ok()
        .and_then(|all| all.into_iter().find(|c| c.fingerprint == by))
        .map(|c| c.display_name)
        .unwrap_or_default();
    BarkingError::DeviceTaken {
        name,
        fingerprint: by.to_string(),
    }
}

fn card_error(e: CoreError) -> BarkingError {
    match e {
        CoreError::InvalidSignature | CoreError::Malformed(_) | CoreError::TooLarge => {
            BarkingError::invalid(format!("invalid contact card: {e}"))
        }
        other => other.into(),
    }
}

/// The message row `m` as the apps show it, its attachments read on `net`.
pub(crate) fn message_of(
    core: &Core,
    m: barking_core::store::MessageRow,
    delivery: Option<DeliverySummary>,
    net: NetKind,
) -> Result<Message, BarkingError> {
    let (media, media_unavailable) = message_media(m.media.clone());
    Ok(Message {
        attachments: message_attachments(core, m.id, net)?,
        route: crate::route::route_hint(core, m.id)?,
        reply_to: quote_of(core, &m)?,
        reactions: chips_of(core, &m)?,
        my_reaction_state: core.my_reaction_state(m.id)?.map(state_of),
        needs_update: m.placeholder,
        ttl_secs: m.ttl_secs,
        seen_at: m.seen_at,
        expire_at: m.expire_at,
        id: m.id,
        outgoing: m.direction == Direction::Out,
        body: shown_text(&m),
        media,
        media_unavailable,
        at: m.at,
        delivery: delivery.map(delivery_of),
    })
}

/// The text the apps show for a message row: the kind of a media ("GIF",
/// "Sticker"...; its body is empty, its title never shown outside the
/// bubble), else its body.
pub(crate) fn shown_text(m: &barking_core::store::MessageRow) -> String {
    m.media
        .as_ref()
        .map_or_else(|| m.body.clone(), |g| g.preview().to_owned())
}

impl Drop for Device {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(key: Vec<u8>) -> DeviceConfig {
        DeviceConfig {
            db_path: "/nonexistent/barking.db".into(),
            lock_path: "/nonexistent/barking.lock".into(),
            db_key: key,
            lock_timeout_ms: 0,
            allow_private: false,
            attachments_dir: String::new(),
        }
    }

    /// The key handed over by the app lives once, in `Device::key`: the
    /// config's copy is zeroized as soon as it is taken (spec §7.1).
    #[test]
    fn config_key_zeroized_once_taken() {
        let device = Device::new(config(vec![7; 32])).unwrap();
        assert!(device.config.db_key.iter().all(|b| *b == 0));
        assert_eq!(device.key, [7; 32]);
    }

    /// The network kind is `Constrained` until the app reports one (no
    /// re-upload before), then the last one reported.
    #[test]
    fn network_constrained_until_set() {
        let device = Device::new(config(vec![7; 32])).unwrap();
        assert_eq!(device.network(), NetKind::Constrained);
        device.set_network(NetworkKind::Cellular);
        assert_eq!(device.network(), NetKind::Cellular);
        device.set_network(NetworkKind::Wifi);
        assert_eq!(device.network(), NetKind::Wifi);
    }

    /// Logs and panics never carry the key.
    #[test]
    fn debug_never_prints_the_key() {
        let shown = format!("{:?}", config(vec![0xAB; 32]));
        assert!(!shown.contains("171"), "{shown}");
    }

    /// A device conflict names the contact holding the device by its
    /// declared name, not its alias (spec B4, B11).
    #[test]
    fn device_taken_carries_the_declared_name() {
        let dir = tempfile::tempdir().unwrap();
        let rng = &mut rand::rng();
        let (mut a, _) = Core::create(&dir.path().join("a"), &[1; 32], "a", now(), rng).unwrap();
        let (b, _) = Core::create(&dir.path().join("b"), &[2; 32], "b", now(), rng).unwrap();
        let card = b.contact_card("Bob").unwrap();
        let fp = a.add_contact(&card, Some("bobby"), now(), rng).unwrap();
        assert!(matches!(
            device_taken(&a, fp),
            BarkingError::DeviceTaken { name, fingerprint }
                if name == "Bob" && fingerprint == fp.to_string()
        ));
    }
}
