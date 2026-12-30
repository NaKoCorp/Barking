//! Identity: recovery from the 24 words, display name, my devices.

use std::sync::Arc;
use std::time::{Duration, Instant};

use barking_core::core::{
    BackupError as CoreBackupError, BackupStatus as CoreBackupStatus, EraseProgress,
};
use barking_core::core::{NO_READABLE_BACKUP, RestoreLookup, StampState};
use barking_core::identity::DeviceId;
use barking_core::{Core, CoreError};
use barking_net::slots::SlotLookup;

use crate::device::{Device, DeviceConfig, now};
use crate::net::{delete_backup, read_backup, write_backup_if_due};
use crate::{BarkingError, guard};

/// Where my identity's stamp stands (anti-abuse spec F3 §7.3). Until it
/// is `ready`, the app says "Preparing your identity…": contacts can be
/// added, their invitations wait for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct StampProgress {
    pub ready: bool,
    /// This `compute_stamp` call found it: the invitations that waited for
    /// it are queued, a sync now sends them.
    pub found: bool,
    /// Evaluations run so far on this device (0 once ready).
    pub evaluated: u64,
    /// Evaluations a search takes on average.
    pub expected: u64,
}

impl StampProgress {
    const READY: StampProgress = StampProgress {
        ready: true,
        found: false,
        evaluated: 0,
        expected: 0,
    };
}

impl From<StampState> for StampProgress {
    fn from(s: StampState) -> Self {
        match s {
            StampState::Ready => StampProgress::READY,
            StampState::Pending {
                evaluated,
                expected,
                ..
            } => StampProgress {
                ready: false,
                found: false,
                evaluated,
                expected,
            },
        }
    }
}

/// State of the contacts backup (spec §11.5), as `Core::backup_status`
/// gives it. On a device without the root, what the administrator last
/// told it: read-only there.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct BackupStatus {
    pub enabled: bool,
    /// This device holds the root (the phrase) and manages the backup.
    pub is_admin: bool,
    /// Recovered from the phrase, the backup not read yet
    /// (`restore_contacts`).
    pub restore_pending: bool,
    /// When the backup was last stored on a node, Unix seconds (also while
    /// an erase is pending).
    pub last_written: Option<u64>,
    /// Short ids of the nodes that confirmed the last write; while an erase
    /// is pending, of those that still have to take the deletion.
    pub nodes: Vec<String>,
    /// Size of the last block, in bytes (0: none).
    pub size_bucket: u32,
    pub last_error: Option<BackupError>,
    /// An erase that has not reached every node of the last write yet
    /// (ruling R57), on every device of the account, whichever holds the
    /// root; `None` otherwise.
    #[uniffi(default = None)]
    pub erase: Option<EraseSummary>,
}

/// An erase not over yet (`erase_backup`, ruling R57). The device that holds
/// the root tries again by itself during its syncs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct EraseSummary {
    /// Nodes that still have to take the deletion; 0: which ones is not
    /// known yet.
    pub left: u32,
    /// Unix seconds: by then the nodes have dropped the copy by themselves,
    /// and the erase is over.
    pub until: u64,
}

impl From<EraseProgress> for EraseSummary {
    fn from(p: EraseProgress) -> Self {
        EraseSummary {
            left: p.left,
            until: p.until,
        }
    }
}

/// Why the last write did not reach every node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum BackupError {
    /// No node confirmed it.
    Unreachable,
    /// Some nodes confirmed it, fewer than 5.
    Partial,
    /// The backup exceeds 1 MiB: nothing can be written.
    TooLarge,
}

impl From<CoreBackupError> for BackupError {
    fn from(e: CoreBackupError) -> Self {
        match e {
            CoreBackupError::Unreachable => BackupError::Unreachable,
            CoreBackupError::Partial => BackupError::Partial,
            CoreBackupError::TooLarge => BackupError::TooLarge,
        }
    }
}

impl From<CoreBackupStatus> for BackupStatus {
    fn from(s: CoreBackupStatus) -> Self {
        BackupStatus {
            enabled: s.enabled,
            is_admin: s.is_admin,
            restore_pending: s.restore_pending,
            last_written: s.last_written,
            nodes: s.nodes,
            size_bucket: s.size_bucket,
            last_error: s.last_error.map(BackupError::from),
            erase: s.erase.map(EraseSummary::from),
        }
    }
}

/// What a restore found (spec §8.5, §11.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RestoreSummary {
    /// The backup was read: `contacts` are back, are told of my new device
    /// over the next syncs, and the backup is on again.
    Found { contacts: u32 },
    /// At least 3 nodes hold no backup and none served one: the contacts
    /// were not backed up (or the backup was erased). The restore is over.
    NoBackup,
    /// Too few nodes answered: nothing was written, the restore stays
    /// pending. Try again, or go on without it (`abandon_restore`).
    /// `answered`: some node did answer, so the network works: no reason
    /// for a rescue entry.
    Unreachable { answered: bool },
}

/// One of my devices.
#[derive(Debug, uniffi::Record)]
pub struct MyDeviceInfo {
    /// Device identifier, 32 lowercase hex characters (`transfer_admin`).
    pub id: String,
    pub name: String,
    /// Unix seconds.
    pub issued_at: u64,
    pub this_device: bool,
    /// Holds the root key: can link new devices.
    pub admin: bool,
}

/// Recovers an identity on this device from its 24 words. Contacts and
/// history are not restored (core behaviour).
#[uniffi::export]
pub fn recover_device(
    config: DeviceConfig,
    phrase: String,
    device_name: String,
) -> Result<Arc<Device>, BarkingError> {
    guard(move || {
        let device = Device::init(config, |path, key| {
            Core::recover(
                path,
                key,
                phrase.trim(),
                &device_name,
                now(),
                &mut rand::rng(),
            )
        })
        .map_err(|e| match e {
            BarkingError::InvalidInput { .. } => BarkingError::invalid("phrase"),
            other => other,
        })?;
        Ok(Arc::new(device))
    })
}

/// The English BIP-39 list, for the autocompletion of the recovery words.
#[uniffi::export]
pub fn bip39_words() -> Vec<String> {
    bip39::Language::English
        .word_list()
        .iter()
        .map(|w| (*w).to_owned())
        .collect()
}

#[uniffi::export]
impl Device {
    pub fn display_name(&self) -> Result<String, BarkingError> {
        guard(|| self.with_core_read(|core| Ok(core.display_name()?)))
    }

    /// At most 64 bytes.
    pub fn set_display_name(&self, name: String) -> Result<(), BarkingError> {
        guard(|| self.with_core(|core| Ok(core.set_display_name(name.trim())?)))
    }

    /// Renews my card (anti-abuse spec F3 §7.2): a new introduction
    /// secret, so that every card given out before (a printed code, a
    /// published link) stops working and a request sent with one is lost.
    /// My other devices and my contacts that are not blocked receive the
    /// new card: the packets wait in the send queue for the next sync.
    pub fn renew_card(&self) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| {
                core.renew_card(now(), &mut rand::rng())?;
                Ok(())
            })
        })
    }

    /// Where my identity's stamp stands (anti-abuse spec F3 §7.3).
    pub fn stamp_progress(&self) -> Result<StampProgress, BarkingError> {
        guard(|| self.with_core_read(|core| Ok(core.stamp_state()?.into())))
    }

    /// Searches my identity's stamp for at most `budget_ms`, outside the
    /// database lock, then records the progress, or the stamp: my card then
    /// carries it, and the invitations that waited for it join the send
    /// queue for the next sync. Call it again while `ready` is false, at a
    /// priority above background (anti-abuse plan lot 0.2: background
    /// priority costs a factor 12). Each call starts from a random nonce,
    /// so a search cut short loses nothing.
    pub fn compute_stamp(&self, budget_ms: u32) -> Result<StampProgress, BarkingError> {
        guard(|| {
            let StampState::Pending { root, .. } =
                self.with_core_read(|core| Ok(core.stamp_state()?))?
            else {
                return Ok(StampProgress::READY);
            };
            let deadline = Instant::now() + Duration::from_millis(u64::from(budget_ms));
            let searched = barking_core::stamp::search(&root, rand::random(), Some(deadline));
            self.with_core(|core| {
                core.record_stamp_progress(searched.evaluated)?;
                let Some(nonce) = searched.found else {
                    return Ok(core.stamp_state()?.into());
                };
                core.record_stamp(nonce, now(), &mut rand::rng())?;
                Ok(StampProgress {
                    found: true,
                    ..StampProgress::READY
                })
            })
        })
    }

    pub fn my_devices(&self) -> Result<Vec<MyDeviceInfo>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                Ok(core
                    .my_devices()
                    .into_iter()
                    .map(|d| MyDeviceInfo {
                        id: to_hex(&d.id.0),
                        name: d.name,
                        issued_at: d.issued_at,
                        this_device: d.this_device,
                        admin: d.admin,
                    })
                    .collect())
            })
        })
    }

    /// Devices of `contact` (alias or fingerprint) as its card lists them.
    /// `this_device` and `admin` are always false: they are about my devices.
    pub fn contact_devices(&self, contact: String) -> Result<Vec<MyDeviceInfo>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let fp = core.resolve(&contact)?;
                Ok(core
                    .contact_devices(&fp)?
                    .into_iter()
                    .map(|(id, name, issued_at)| MyDeviceInfo {
                        id: to_hex(&id.0),
                        name,
                        issued_at,
                        this_device: false,
                        admin: false,
                    })
                    .collect())
            })
        })
    }

    /// Hands the root key to my device `device_id` (hex, from `my_devices`).
    /// This device keeps it until the target acknowledges it.
    pub fn transfer_admin(&self, device_id: String) -> Result<(), BarkingError> {
        guard(|| {
            let id = device_id_from_hex(&device_id)?;
            self.with_core(|core| Ok(core.transfer_admin(id, now(), &mut rand::rng())?))
        })
    }

    /// Hex identifier of the device a root key transfer awaits the ack of.
    pub fn admin_transfer_pending(&self) -> Result<Option<String>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                Ok(core.admin_transfer_pending(now())?.map(|id| to_hex(&id.0)))
            })
        })
    }

    /// Removes my device `device_id` (hex, from `my_devices`) from my account
    /// (administrator only). The new list goes out at the next sync. This
    /// device is refused (`InvalidInput`: use `transfer_and_leave`).
    pub fn remove_device(&self, device_id: String) -> Result<(), BarkingError> {
        guard(|| {
            let id = device_id_from_hex(&device_id)?;
            // The packets are in the outbox: the next sync sends them.
            self.with_core(|core| {
                core.remove_device(id, now(), &mut rand::rng())?;
                Ok(())
            })
        })
    }

    /// A linked device leaves the account: asks my other devices to remove
    /// it. Refused on the administrator (`IsAdmin`). `leave_ready` is then
    /// true: once a sync has sent the request, the app may wipe.
    pub fn leave(&self) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| {
                core.leave(now(), &mut rand::rng())?;
                Ok(())
            })
        })
    }

    /// The administrator leaves: hands the root key to `device_id`, then, at
    /// its ack, asks it to remove this device (`leave_ready`). If the
    /// transfer expires, nothing is sent and the root stays here.
    pub fn transfer_and_leave(&self, device_id: String) -> Result<(), BarkingError> {
        guard(|| {
            let id = device_id_from_hex(&device_id)?;
            self.with_core(|core| Ok(core.transfer_and_leave(id, now(), &mut rand::rng())?))
        })
    }

    /// The request to be removed is queued (`leave`, or `transfer_and_leave`
    /// after the ack): the app may wipe once a sync has sent it.
    pub fn leave_ready(&self) -> Result<bool, BarkingError> {
        guard(|| self.with_core_read(|core| Ok(core.leave_ready()?)))
    }

    /// State of the contacts backup (a read: it does not wait for a sync in
    /// flight).
    pub fn backup_status(&self) -> Result<BackupStatus, BarkingError> {
        guard(|| self.with_core_read(|core| Ok(core.backup_status()?.into())))
    }

    /// Turns the contacts backup on and writes it at once, within
    /// `deadline_ms` (spec §8.4); returns the state after the write (its
    /// `last_error` says if it did not reach every node: the next syncs
    /// try again). Without the root: `NotAdmin`. Restored and the backup
    /// not read yet: `RestorePending`. The app asks for Face ID first.
    pub fn enable_backup(&self, deadline_ms: u64) -> Result<BackupStatus, BarkingError> {
        guard(|| {
            let allow_private = self.allow_private();
            self.with_core_sync(|core| {
                core.enable_backup(now(), &mut rand::rng())?;
                write_backup_if_due(core, Duration::from_millis(deadline_ms), allow_private)?;
                Ok(core.backup_status()?.into())
            })
        })
    }

    /// Turns the contacts backup off and erases it from its nodes, within
    /// `deadline_ms` (spec §8.4); `None` once every node of the last write
    /// took the deletion (ruling R57), otherwise what is left: the next syncs
    /// of the device that holds the root send it again, and so does calling
    /// this again (`backup_status().erase` follows it on every device). The
    /// backup is off even when no node took it: then `Network`. Without the
    /// root: `NotAdmin`. Restored and the backup not read yet:
    /// `RestorePending`. The app asks for Face ID first.
    pub fn erase_backup(&self, deadline_ms: u64) -> Result<Option<EraseSummary>, BarkingError> {
        guard(|| {
            let allow_private = self.allow_private();
            self.with_core_sync(|core| {
                let del = core.erase_backup(now(), &mut rand::rng())?;
                let wait = Duration::from_millis(deadline_ms);
                let done = delete_backup(core, &del, wait, allow_private)?;
                let reached = !done.taken.is_empty();
                let left = core.record_erase(done.asked, done.taken, now(), &mut rand::rng())?;
                if !reached {
                    return Err(BarkingError::Network {
                        detail: "no node took the deletion".into(),
                    });
                }
                Ok(left.map(EraseSummary::from))
            })
        })
    }

    /// Restores the contacts from the backup, after `recover_device`
    /// (spec §8.5), within `deadline_ms`: reads it from the 10 nodes
    /// closest to its slot, the view bootstrapped first if needed. Can be
    /// called again after `Unreachable`. Without the root: `NotAdmin`. No
    /// restore pending (done, given up, or an identity created here):
    /// `NotFound`, nothing read. The backup was served but does not open:
    /// `BackupUnreadable`, the restore stays pending.
    pub fn restore_contacts(&self, deadline_ms: u64) -> Result<RestoreSummary, BarkingError> {
        guard(|| {
            let allow_private = self.allow_private();
            self.with_core_sync(|core| {
                let owner = core.backup_owner().ok_or(BarkingError::NotAdmin)?;
                // `restore_from_backup` itself does not check the guard: a
                // restore replayed after success would add the contacts
                // again and queue their invitations twice.
                if !core.backup_status()?.restore_pending {
                    return Err(BarkingError::NotFound);
                }
                let wait = Duration::from_millis(deadline_ms);
                let lookup = read_backup(core, owner, wait, allow_private)?;
                let (t, rng) = (now(), &mut rand::rng());
                match lookup {
                    SlotLookup::Found(candidates) => {
                        match core.finish_restore(RestoreLookup::Found(candidates), t, rng) {
                            Ok(out) => Ok(RestoreSummary::Found {
                                contacts: out.contacts,
                            }),
                            Err(CoreError::Malformed(detail)) if detail == NO_READABLE_BACKUP => {
                                Err(BarkingError::BackupUnreadable)
                            }
                            Err(e) => Err(e.into()),
                        }
                    }
                    SlotLookup::NoBackup => {
                        core.finish_restore(RestoreLookup::NoBackup, t, rng)?;
                        Ok(RestoreSummary::NoBackup)
                    }
                    SlotLookup::Unreachable { answered } => {
                        Ok(RestoreSummary::Unreachable { answered })
                    }
                }
            })
        })
    }

    /// The user goes on without the backup (spec §11.4, ruling R25): the
    /// restore is over, nothing is restored, the backup stays off. Without
    /// the root: `NotAdmin`.
    pub fn abandon_restore(&self) -> Result<(), BarkingError> {
        guard(|| self.with_core(|core| Ok(core.abandon_restore(now(), &mut rand::rng())?)))
    }

    /// Set once a newer device list has removed this device from the account.
    pub fn removed(&self) -> Result<Option<RemovedInfo>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                Ok(core.removed()?.map(|r| RemovedInfo {
                    version: r.version,
                    at: r.at,
                }))
            })
        })
    }
}

/// This device was removed from the account.
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct RemovedInfo {
    /// Version of the list that no longer contains it.
    pub version: u64,
    /// When this device learned it (Unix seconds).
    pub at: u64,
}

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn device_id_from_hex(s: &str) -> Result<DeviceId, BarkingError> {
    let bad = || BarkingError::invalid("device identifier");
    if s.len() != 32 || !s.is_ascii() {
        return Err(bad());
    }
    let mut id = [0u8; 16];
    for (i, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
    }
    Ok(DeviceId(id))
}
