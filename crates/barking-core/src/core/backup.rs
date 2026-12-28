//! Contacts backup (spec §8): the device that holds the root seed seals my
//! contact list with a key derived from the seed and hands it to the network
//! layer as a durable node slot; a restore by phrase reads it back.
//!
//! Keys (`BackupKeys`): derived from the root seed on demand, never stored,
//! never sent to a linked device (decision 7). `backup_key` encrypts the
//! block, `backup_owner` (Ed25519) signs the slot writes, and the slot is
//! `BLAKE3(BACKUP_SLOT || backup_owner.public)`.
//!
//! Block: `postcard(ContactsBackup)` behind its length (`u32` LE), padded with
//! zeros so that the sealed block (nonce, ciphertext, tag) is exactly one of
//! `BACKUP_BUCKETS`, then XChaCha20-Poly1305 under `backup_key`. Its
//! associated data binds the slot and the seq, so that a node cannot serve an
//! older block under a newer seq. The nonce is a keyed hash of the associated
//! data and the plaintext: `backup_due` takes no random generator, and the
//! same state at the same seq always gives the same bytes, so a re-put never
//! mixes two chunkings under one seq. The block is cut into parts of
//! `MAX_SLOT_PART` bytes, each signed (`put_signed_bytes`).
//!
//! The signed bytes and the slot identifier are those of `barking-proto`
//! (`slot.rs`), which this crate does not depend on: the shared vector in the
//! tests keeps both copies identical.
//!
//! State: in `meta` (`backup_*` keys). On the admin, `backup_due` says when
//! a write is due and `record_backup_written` / `record_backup_failed` record
//! what the network layer did with it; the state is copied to my other
//! devices (`SyncBackup`), which only show it. Every change to a contact, a
//! block, an alias, a verification, a removal or a received rescue
//! certificate marks the backup dirty (`mark_dirty`, called by the helpers of
//! `contacts.rs` and `rescue.rs`, whichever device the change came from).
//!
//! Turning the backup off asks the nodes to delete it (`erase_backup`). Until
//! every node of the last write took the deletion, the state shared with my
//! devices says so: off, still with the date of that write (`last_written`),
//! `nodes` being those left. The erase is thus known on every device and goes
//! with the root (an admin transfer): whichever holds it signs the same
//! deletion again (`erase_due`) and records the answers (`record_erase`). It
//! ends when no node is left, when the backup is turned on again, or once the
//! nodes dropped the copy by themselves (`SLOT_RETENTION_SECS`).
//!
//! After `Core::recover`, `backup_restore_pending` keeps the backup from being
//! written or turned on until `finish_restore` says what the nodes hold: a
//! restore that could not reach them must never overwrite the good backup
//! with an empty list.

use core::cmp::Ordering;
use core::fmt;
use std::collections::HashSet;

use ed25519_dalek::{Signer, SigningKey};
use rand_core::CryptoRng;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::send::SealTime;
use super::{Core, contacts, load_card, log, requests, rescue, sync};
use crate::contact::ContactCard;
use crate::content::{BackupSync, ExtContent};
use crate::crypto::{aead, kdf::hkdf_sha256, labels};
use crate::handshake::VersionedBundle;
use crate::identity::{DeviceId, DeviceKeys, Fingerprint, RescueCert, RootIdentity};
use crate::store::{BlockState, ContactClock, MessageId, Queries, map_err, to_i64};
use crate::transparency::{RequestResolution, SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

/// Least time between two writes of the backup after a change.
pub const BACKUP_MIN_INTERVAL_SECS: u64 = 3_600;
/// The backup is written again after this long even without a change, so
/// that the nodes keep it (they drop a slot `SLOT_RETENTION_SECS` after its
/// last write).
pub const BACKUP_REFRESH_SECS: u64 = 30 * 86_400;
/// How long a node keeps a slot after its last write or its deletion.
pub const SLOT_RETENTION_SECS: u64 = 90 * 86_400;
/// Sizes of the sealed block, in bytes: the smallest that fits is used.
/// Beyond the largest: `TooLarge`.
pub const BACKUP_BUCKETS: [u32; 4] = [16 << 10, 64 << 10, 256 << 10, 1 << 20];
/// Number of nodes a write goes to (the slot's responsibles). Fewer that
/// confirm make the write `BackupError::Partial`.
pub const BACKUP_NODES: usize = 5;
/// Wait after the first failure of a due write (ruling R54); it doubles
/// with each failure in a row, up to `BACKUP_RETRY_MAX_SECS`.
pub const BACKUP_RETRY_FIRST_SECS: u64 = 60;
/// Longest wait between two tries of a write that keeps failing.
pub const BACKUP_RETRY_MAX_SECS: u64 = 6 * 3_600;
/// Format of `ContactsBackup`.
pub const BACKUP_VERSION: u8 = 1;
/// Least time between two restore invitations (spec §8.5). Each gap is
/// drawn at random up to `RESTORE_INVITE_MAX_SPACING_SECS`, so that the
/// deposits after a restore follow no regular beat a node could count
/// (security review, paced invites residual).
pub const RESTORE_INVITE_SPACING_SECS: u64 = 120;
/// Most time between two restore invitations.
pub const RESTORE_INVITE_MAX_SPACING_SECS: u64 = 1_200;

/// A random gap between two restore invitations, in
/// `RESTORE_INVITE_SPACING_SECS..=RESTORE_INVITE_MAX_SPACING_SECS`.
fn invite_gap(rng: &mut impl CryptoRng) -> u64 {
    let span = RESTORE_INVITE_MAX_SPACING_SECS - RESTORE_INVITE_SPACING_SECS + 1;
    RESTORE_INVITE_SPACING_SECS + rng.next_u64() % span
}
/// Restore invitations sent by one `send_restore_invites` call at most
/// (ruling R33): the rest wait, spaced again from that call, so that syncs
/// spread far apart never send them in one burst.
pub const RESTORE_INVITES_PER_CALL: u32 = 3;
/// The `CoreError::Malformed` detail of a restore whose candidates were
/// served but none opens (`finish_restore`): the caller tells it apart.
pub const NO_READABLE_BACKUP: &str = "no readable backup";
/// Most bytes in one part of a slot (`barking_proto::MAX_SLOT_PART`).
pub const MAX_SLOT_PART: usize = 48 * 1024;
/// Most parts of a block: the largest bucket in parts of `MAX_SLOT_PART`.
const MAX_PARTS: usize = (1_usize << 20).div_ceil(MAX_SLOT_PART);
/// Nonce and tag of the sealed block.
const SEAL_OVERHEAD: usize = aead::XNONCE_LEN + 16;
/// The length that precedes the encoded backup in the plaintext.
const LEN_PREFIX: usize = 4;
/// Most node names kept from a write or a `SyncBackup`.
const MAX_NODE_NAMES: usize = 32;
/// Most bytes of one node name kept.
const MAX_NODE_NAME_LEN: usize = 255;

const META_ENABLED: &str = "backup_enabled";
const META_SEQ: &str = "backup_seq";
const META_LAST_WRITTEN: &str = "backup_last_written";
/// Change generation (`u64`): bumped by every change (`mark_dirty`).
const META_DIRTY: &str = "backup_dirty";
/// The first change not yet written: `(at, generation)`.
const META_DIRTY_SINCE: &str = "backup_dirty_since";
/// The change generation the last write covered: dirty while below
/// `META_DIRTY`.
const META_CLEAN: &str = "backup_clean";
const META_NODES: &str = "backup_nodes";
const META_SIZE_BUCKET: &str = "backup_size_bucket";
/// Code of the last failure (`BackupError`), absent after a full write.
const META_LAST_ERROR: &str = "backup_last_error";
/// Date of the backup state, last writer wins with `SyncBackup`.
const META_STATE_AT: &str = "backup_state_at";
/// The back-off of a due write that failed (`Retry`, ruling R54), or of an
/// erase some nodes did not take: absent after a write, on turning the backup
/// on or off.
const META_RETRY: &str = "backup_retry";
/// An erase not done yet, as earlier versions kept it, on the admin only
/// (`carry_over_erase`).
const META_ERASE: &str = "backup_erase";
/// Set (`UnheardWrite`) where an erase made on another device that holds the
/// root stands over a write of this one, which its author had not heard of:
/// what is told of the erase at the seq I know may leave out the nodes of my
/// write (`apply_sync`). Cleared with my first answer, told one seq above
/// (`record_erase`), by a decision of the person, and with the root
/// (`on_root_gone`).
const META_UNHEARD_WRITE: &str = "backup_unheard_write";
/// Set by `recover`, cleared by `finish_restore`.
pub(super) const META_RESTORE_PENDING: &str = "backup_restore_pending";

/// Identifier of the slot of `owner`: `BLAKE3(BACKUP_SLOT || owner)`.
pub fn slot_of(owner: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(labels::BACKUP_SLOT);
    h.update(owner);
    *h.finalize().as_bytes()
}

/// Bytes the owner signs to write one part: `SLOT_PUT || slot || seq_le ||
/// part_le || parts_le || BLAKE3(data)`.
pub fn put_signed_bytes(slot: &[u8; 32], seq: u64, part: u16, parts: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(labels::SLOT_PUT.len() + 32 + 8 + 2 + 2 + 32);
    out.extend_from_slice(labels::SLOT_PUT);
    out.extend_from_slice(slot);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&part.to_le_bytes());
    out.extend_from_slice(&parts.to_le_bytes());
    out.extend_from_slice(blake3::hash(data).as_bytes());
    out
}

/// Bytes the owner signs to delete a slot: `SLOT_DELETE || slot || seq_le`.
pub fn delete_signed_bytes(slot: &[u8; 32], seq: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(labels::SLOT_DELETE.len() + 32 + 8);
    out.extend_from_slice(labels::SLOT_DELETE);
    out.extend_from_slice(slot);
    out.extend_from_slice(&seq.to_le_bytes());
    out
}

/// The backup keys, derived from the root seed (spec §8.2). Only the device
/// that holds the seed has them.
pub struct BackupKeys {
    key: Zeroizing<[u8; 32]>,
    /// Keys the nonce of the sealed block.
    nonce_key: Zeroizing<[u8; 32]>,
    /// Keys the delay of a write after a change.
    jitter_key: Zeroizing<[u8; 32]>,
    owner: SigningKey,
}

impl fmt::Debug for BackupKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupKeys")
            .field("owner", &self.owner_public())
            .finish_non_exhaustive()
    }
}

impl BackupKeys {
    /// Derives the backup key, the nonce and jitter keys and the owner key
    /// from the root seed (HKDF, labels `BACKUP_KEY`, `BACKUP_NONCE`,
    /// `BACKUP_JITTER` and `BACKUP_OWNER`): one key per use. Deterministic.
    pub fn from_seed(seed: &[u8; 32]) -> Result<BackupKeys> {
        let derive = |label: &[u8]| -> Result<Zeroizing<[u8; 32]>> {
            let mut out = Zeroizing::new([0u8; 32]);
            hkdf_sha256(None, seed, label, &mut *out)?;
            Ok(out)
        };
        let owner = derive(labels::BACKUP_OWNER)?;
        Ok(BackupKeys {
            key: derive(labels::BACKUP_KEY)?,
            nonce_key: derive(labels::BACKUP_NONCE)?,
            jitter_key: derive(labels::BACKUP_JITTER)?,
            owner: SigningKey::from_bytes(&owner),
        })
    }

    /// Public key of the owner: what the nodes see and check the writes
    /// against.
    pub fn owner_public(&self) -> [u8; 32] {
        self.owner.verifying_key().to_bytes()
    }

    /// The slot of my backup.
    pub fn slot(&self) -> [u8; 32] {
        slot_of(&self.owner_public())
    }
}

/// What the backup holds (spec §8.1): neither history, nor messages, nor
/// avatars, nor requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactsBackup {
    /// `BACKUP_VERSION`.
    pub version: u8,
    /// When it was sealed, Unix seconds.
    pub written_at: u64,
    pub contacts: Vec<BackedContact>,
    /// Blocked fingerprints, contacts or not.
    pub blocked: Vec<Fingerprint>,
    /// Removal traces (spec decision 8): a fingerprint removed at `at`, no
    /// longer a contact and not blocked. Never added back nor invited by a
    /// restore.
    pub removed: Vec<(Fingerprint, u64)>,
}

/// One contact in the backup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackedContact {
    pub card: ContactCard,
    /// Empty: no alias.
    pub alias: String,
    pub verified: bool,
    /// The contact's last-writer-wins clock among my devices.
    pub clock: ContactClock,
    /// The contact's rescue certificate, if I hold one.
    pub rescue_cert: Option<RescueCert>,
    /// The key bundles I hold for the contact's devices beyond those of its
    /// card (newer ones learnt since, spec §5.6): the restored device starts
    /// from the same high marks.
    pub bundles: Vec<VersionedBundle>,
}

/// A slot write for the network layer, from `Core::backup_due`. Each part is
/// `(part, parts, data, sig)`, with `sig` the owner's Ed25519 signature of
/// `put_signed_bytes(slot, seq, part, parts, data)`; `size_bucket` is the
/// size of the whole block.
///
/// What a node answers, and how the caller must read it (ruling R21):
/// - a part accepted while the seq is still incomplete (`Pending`) and the
///   last part completing it (`Complete`) both come back as `Ok`: that the
///   node holds the whole seq is only confirmed by reading it back
///   (`GetSlot`);
/// - `StaleSeq` on a re-put of the seq I am writing counts as success (the
///   node already holds it);
/// - a seq is never reused with a different chunking. `backup_due` does not
///   record the seq it hands out, and the block carries the time it was
///   sealed, so a second call may return the same seq with other bytes. The
///   caller therefore retries **this** `SlotWrite` (same bytes), or records
///   the outcome (`record_backup_written` / `record_backup_failed`, which
///   raise the seq) before it asks `backup_due` for a new one;
/// - `seq` is `max(last seq + 1, now)` in seconds: far below `i64::MAX`,
///   which nodes refuse beyond.
///
/// `generation` is the change mark the block covers: handed back to
/// `record_backup_written`, it clears the mark only if no change came since
/// (ruling R22).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotWrite {
    pub slot: [u8; 32],
    pub owner: [u8; 32],
    pub seq: u64,
    pub parts: Vec<(u16, u16, Vec<u8>, [u8; 64])>,
    pub size_bucket: u32,
    pub generation: u64,
}

/// A slot deletion for the network layer, from `Core::erase_backup`: `sig`
/// is the owner's Ed25519 signature of `delete_signed_bytes(slot, seq)`.
///
/// `NotFound` from a node counts as success: it holds nothing (ruling R21;
/// a node that never held the slot keeps no tombstone, R20). `StaleSeq`
/// means it holds a newer write: the backup was turned on again since. A
/// retry (`Core::erase_due`) is the same deletion, at the same seq (or just
/// above a write learnt of since), which a node that took it accepts again:
/// it is below every write made once the backup is turned on again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotDelete {
    pub slot: [u8; 32],
    pub owner: [u8; 32],
    pub seq: u64,
    pub sig: [u8; 64],
}

/// What one node served for my slot: the data of its parts `0..parts`, in
/// order, every one of them of `seq` (the caller drops a node whose parts
/// carry different seqs). A candidate with a missing, extra or mixed part
/// does not open and is skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotCandidate {
    pub seq: u64,
    pub parts: Vec<Vec<u8>>,
}

/// What the nodes said about my slot after a restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreLookup {
    /// Slots served by nodes, one candidate per node.
    Found(Vec<SlotCandidate>),
    /// No backup: the nodes answered that they hold no such slot. A node
    /// that answers `NotFound` for a deleted slot counts the same (R20).
    NoBackup,
}

/// Result of a restore.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestoreOutcome {
    /// Contacts added back.
    pub contacts: u32,
    /// Removed contacts whose trace was restored: neither added back nor
    /// invited.
    pub skipped_removed: u32,
}

/// Why the last write did not reach every node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupError {
    /// No node confirmed it.
    Unreachable,
    /// Some nodes confirmed it, fewer than `BACKUP_NODES`.
    Partial,
    /// The backup exceeds the largest bucket (`backup_due` returned
    /// `TooLarge`): nothing can be written.
    TooLarge,
}

impl BackupError {
    fn code(self) -> u8 {
        match self {
            BackupError::Unreachable => 1,
            BackupError::Partial => 2,
            BackupError::TooLarge => 3,
        }
    }

    fn from_code(code: u8) -> Option<BackupError> {
        match code {
            1 => Some(BackupError::Unreachable),
            2 => Some(BackupError::Partial),
            3 => Some(BackupError::TooLarge),
            _ => None,
        }
    }
}

/// State of the backup for the interface (`Core::backup_status`). On a
/// device without the root, what the admin last told it (`SyncBackup`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupStatus {
    pub enabled: bool,
    /// This device holds the root and manages the backup.
    pub is_admin: bool,
    /// Restored from the phrase, the backup not read yet
    /// (`Core::finish_restore`).
    pub restore_pending: bool,
    /// When the backup was last stored on a node, Unix seconds. While an
    /// erase is pending, the date its end counts from (`EraseProgress::until`).
    pub last_written: Option<u64>,
    /// The nodes that confirmed the last write; while an erase is pending,
    /// those that still have to take the deletion.
    pub nodes: Vec<String>,
    /// Size of the last block, in bytes (0: none).
    pub size_bucket: u32,
    pub last_error: Option<BackupError>,
    /// An erase that did not reach every node of the last write yet
    /// (ruling R57), on every device of the account; `None` otherwise.
    pub erase: Option<EraseProgress>,
}

/// An erase not done yet (`Core::record_erase`, ruling R57).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EraseProgress {
    /// Nodes that still have to take the deletion; 0 while their names are
    /// not known (a backup restored, or never confirmed, and no node asked
    /// yet).
    pub left: u32,
    /// Unix seconds: by then the nodes dropped the copy by themselves, and
    /// the erase is over.
    pub until: u64,
}

/// `META_UNHEARD_WRITE`: where the author of the erase may have known of my
/// write after all, or cannot hear of it (it failed), the date of the last
/// write and the nodes left by its word.
type UnheardWrite = Option<(Option<u64>, Vec<String>)>;

/// The part of the state shared with my other devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct State {
    enabled: bool,
    at: u64,
    last_written: Option<u64>,
    nodes: Vec<String>,
    size_bucket: u32,
    last_error: Option<BackupError>,
}

impl State {
    /// The backup is off, and nodes may still hold its last write, of this
    /// date: `nodes` are those left, empty while their names are not known.
    fn erasing_since(&self) -> Option<u64> {
        self.last_written.filter(|_| !self.enabled)
    }

    /// Where the pending erase stands.
    fn erase(&self) -> Option<EraseProgress> {
        self.erasing_since().map(|written| EraseProgress {
            left: u32::try_from(self.nodes.len()).unwrap_or(u32::MAX),
            until: written.saturating_add(SLOT_RETENTION_SECS),
        })
    }

    /// When a node may last have taken a write: a write that no node
    /// confirmed may have reached one all the same, `now` at the latest.
    fn maybe_written(&self, now: u64) -> Option<u64> {
        match self.last_error {
            None | Some(BackupError::Partial) => self.last_written,
            Some(_) => Some(self.last_written.map_or(now, |w| w.max(now))),
        }
    }

    /// The erase waits for `nodes` too, that took a write of `written`.
    fn wait_for(&mut self, nodes: &[String], written: u64) {
        for n in nodes {
            if !self.nodes.contains(n) {
                self.nodes.push(n.clone());
            }
        }
        self.last_written = self.last_written.max(Some(written));
    }

    /// Which of two states stands: the later one; of the same date, the one
    /// that is off, then the later write.
    fn rank(&self) -> (u64, bool, Option<u64>) {
        (self.at, !self.enabled, self.last_written)
    }
}

fn read_state(q: &impl Queries) -> Result<State> {
    Ok(State {
        enabled: q.get_meta::<bool>(META_ENABLED)?.unwrap_or(false),
        at: q.get_meta::<u64>(META_STATE_AT)?.unwrap_or(0),
        last_written: q.get_meta::<u64>(META_LAST_WRITTEN)?,
        nodes: q.get_meta::<Vec<String>>(META_NODES)?.unwrap_or_default(),
        size_bucket: q.get_meta::<u32>(META_SIZE_BUCKET)?.unwrap_or(0),
        last_error: q
            .get_meta::<u8>(META_LAST_ERROR)?
            .and_then(BackupError::from_code),
    })
}

fn write_state(q: &impl Queries, s: &State) -> Result<()> {
    q.put_meta(META_ENABLED, &s.enabled)?;
    q.put_meta(META_STATE_AT, &s.at)?;
    match s.last_written {
        Some(at) => q.put_meta(META_LAST_WRITTEN, &at)?,
        None => drop(q.delete_meta(META_LAST_WRITTEN)?),
    }
    q.put_meta(META_NODES, &s.nodes)?;
    q.put_meta(META_SIZE_BUCKET, &s.size_bucket)?;
    match s.last_error {
        Some(e) => q.put_meta(META_LAST_ERROR, &e.code())?,
        None => drop(q.delete_meta(META_LAST_ERROR)?),
    }
    Ok(())
}

/// The date of a state after an automatic write or an answer to an erase,
/// one step after the state it follows and never the clock: it is no
/// decision of the person, so an erase or an enable made meanwhile on
/// another device that holds the root (an admin transfer) stands
/// (`decided_at`).
fn next_step(was: &State) -> u64 {
    was.at.saturating_add(1)
}

/// A date for a restored state: `now`, or just after the stored one.
fn stamp(q: &impl Queries, now: u64) -> Result<u64> {
    let at = q.get_meta::<u64>(META_STATE_AT)?.unwrap_or(0);
    Ok(now.max(at.saturating_add(1)))
}

/// How far, in seconds, a decision of the person (the backup turned on, or
/// erased) is dated after the state it replaces, at least: beyond every step
/// (`next_step`) another device can add to that state before it hears of the
/// decision, whatever the clocks say. More than 40 days of hourly writes.
const DECISION_STEPS: u64 = 1_024;

/// The date of a decision of the person at `now`, after the state `was`.
fn decided_at(was: &State, now: u64) -> u64 {
    now.max(was.at.saturating_add(DECISION_STEPS))
}

/// At most `MAX_NODE_NAMES` names of at most `MAX_NODE_NAME_LEN` bytes.
fn capped(nodes: Vec<String>) -> Vec<String> {
    nodes
        .into_iter()
        .filter(|n| n.len() <= MAX_NODE_NAME_LEN)
        .take(MAX_NODE_NAMES)
        .collect()
}

/// Granularity of the clock part of a seq: `now` rounded down to a multiple
/// of it (about 18 hours). The seq stays above every earlier one, and close
/// to the clock so that nodes and restores can tell an ancient one, but
/// whoever reads the slot no longer learns to the second when my contacts
/// changed (security review, seq-as-timestamp residual).
pub const SEQ_CLOCK_STEP_SECS: u64 = 1 << 16;

/// A restore that read no backup (`NoBackup`, `abandon_restore`) starts its
/// seq half a step above the rounded clock: the lost device may have
/// written a few seqs above it in the same step, which the nodes would
/// hold against a new write (`StaleSeq`).
fn seq_after_lost_device(q: &impl Queries, now: u64) -> Result<()> {
    raise_seq(
        q,
        (now - now % SEQ_CLOCK_STEP_SECS).saturating_add(SEQ_CLOCK_STEP_SECS / 2),
    )
}

/// The seq of the next write or deletion: `max(last + 1, now rounded down
/// to SEQ_CLOCK_STEP_SECS)`.
fn next_seq(q: &impl Queries, now: u64) -> Result<u64> {
    let last = last_seq(q)?;
    Ok(last.saturating_add(1).max(now - now % SEQ_CLOCK_STEP_SECS))
}

/// How far turning the backup on moves the seq up. Another device that holds
/// the root (an admin transfer) deletes at its own last seq: above mine by
/// each write it made, and each it failed to make, that I have not heard of,
/// and by one for its first answer (`record_erase`). The new write has to be
/// above that deletion. Small beside the lead the nodes accept, so that
/// turning the backup on and off does not come near it.
const ENABLE_SEQ_MARGIN: u64 = 64;

/// The highest seq used or heard of (0: none).
fn last_seq(q: &impl Queries) -> Result<u64> {
    Ok(q.get_meta::<u64>(META_SEQ)?.unwrap_or(0))
}

/// Raises the stored seq to at least `seq`.
fn raise_seq(q: &impl Queries, seq: u64) -> Result<()> {
    let last = last_seq(q)?;
    q.put_meta(META_SEQ, &last.max(seq))
}

fn restore_pending(q: &impl Queries) -> Result<bool> {
    Ok(q.get_meta::<bool>(META_RESTORE_PENDING)?.unwrap_or(false))
}

/// Marks the backup as changed at `now`. The first change since the backup
/// was last clean also records `(now, generation)` (`META_DIRTY_SINCE`):
/// the write's delay counts from it, and later changes do not move it
/// (ruling R29). Harmless on a device without the root.
pub(super) fn mark_dirty(q: &impl Queries, now: u64) -> Result<()> {
    let generation = dirty_generation(q)?.saturating_add(1);
    q.put_meta(META_DIRTY, &generation)?;
    if q.get_meta::<(u64, u64)>(META_DIRTY_SINCE)?.is_none() {
        q.put_meta(META_DIRTY_SINCE, &(now, generation))?;
    }
    Ok(())
}

/// The first change not yet written: when it happened, and its generation.
pub(super) fn dirty_since(q: &impl Queries) -> Result<Option<(u64, u64)>> {
    q.get_meta::<(u64, u64)>(META_DIRTY_SINCE)
}

/// The back-off of a due write that failed (ruling R54): no write before
/// `at`, while the change generation is still `generation` (a new change
/// ends it). `failures` in a row so far. A `TooLarge` failure waits for a
/// new change (`at` = `u64::MAX`, Minor 11), so that the whole list is not
/// collected and sealed again on every sync.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Retry {
    at: u64,
    failures: u32,
    generation: u64,
}

/// Whether the back-off of a failed write still holds at `now`, the change
/// generation being `generation`.
fn backing_off(q: &impl Queries, generation: u64, now: u64) -> Result<bool> {
    Ok(q.get_meta::<Retry>(META_RETRY)?
        .is_some_and(|r| r.generation == generation && now < r.at))
}

/// The change generation of the back-off of an erase: no change ends it.
const ERASE_GENERATION: u64 = u64::MAX;

/// Records one more failure, at `now`, of the write due for `generation` (or
/// of the erase, `ERASE_GENERATION`): the next try waits
/// `BACKUP_RETRY_FIRST_SECS`, doubled with each failure in a row of the
/// same change generation, at most `BACKUP_RETRY_MAX_SECS`; for `TooLarge`,
/// until the next change.
fn record_retry(q: &impl Queries, error: BackupError, generation: u64, now: u64) -> Result<()> {
    let failures = q
        .get_meta::<Retry>(META_RETRY)?
        .filter(|r| r.generation == generation)
        .map_or(0, |r| r.failures)
        .saturating_add(1);
    let at = if error == BackupError::TooLarge {
        u64::MAX
    } else {
        let doublings = failures.saturating_sub(1).min(16);
        let wait = BACKUP_RETRY_FIRST_SECS
            .saturating_mul(1 << doublings)
            .min(BACKUP_RETRY_MAX_SECS);
        now.saturating_add(wait)
    };
    q.put_meta(
        META_RETRY,
        &Retry {
            at,
            failures,
            generation,
        },
    )
}

/// The current change generation.
pub(super) fn dirty_generation(q: &impl Queries) -> Result<u64> {
    Ok(q.get_meta::<u64>(META_DIRTY)?.unwrap_or(0))
}

/// Marks the changes up to `generation` as written, at `now`. A change that
/// came after `generation` (while the write travelled) stays unwritten: its
/// delay counts from `now`, the closest known bound of when it happened.
fn mark_clean(q: &impl Queries, generation: u64, now: u64) -> Result<()> {
    let clean = q.get_meta::<u64>(META_CLEAN)?.unwrap_or(0).max(generation);
    q.put_meta(META_CLEAN, &clean)?;
    let current = dirty_generation(q)?;
    if current > clean {
        q.put_meta(META_DIRTY_SINCE, &(now, current))?;
    } else {
        q.delete_meta(META_DIRTY_SINCE)?;
    }
    Ok(())
}

/// Most delay between a change and the write it makes due (rulings R27,
/// R29): the write does not follow a change at a time a contact who caused
/// it could predict, so its timing does not link my slot to my fingerprint.
pub const BACKUP_MAX_JITTER_SECS: u64 = 6 * 3_600;

/// The delay after the first unwritten change, of generation `generation`:
/// in `0..BACKUP_MAX_JITTER_SECS`, a keyed hash of the generation. The same
/// on every call, so `backup_due` stays a pure read.
pub(super) fn change_jitter(keys: &BackupKeys, generation: u64) -> u64 {
    let h = blake3::keyed_hash(&keys.jitter_key, &generation.to_le_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&h.as_bytes()[..8]);
    u64::from_le_bytes(first) % BACKUP_MAX_JITTER_SECS
}

/// When unwritten changes make the backup due, the last write at `last`:
/// at least `BACKUP_MIN_INTERVAL_SECS` after it, and at least the keyed
/// delay after the first unwritten change (`dirty_since`). `None`: nothing
/// unwritten.
pub(super) fn change_due_at(q: &impl Queries, keys: &BackupKeys, last: u64) -> Result<Option<u64>> {
    let clean = q.get_meta::<u64>(META_CLEAN)?.unwrap_or(0);
    if dirty_generation(q)? <= clean {
        return Ok(None);
    }
    // A database written before `dirty_since` existed: from the last write.
    let (since, generation) = dirty_since(q)?.unwrap_or((last, dirty_generation(q)?));
    let after_change = since.saturating_add(change_jitter(keys, generation));
    Ok(Some(
        last.saturating_add(BACKUP_MIN_INTERVAL_SECS)
            .max(after_change),
    ))
}

/// Furthest ahead of the clock a seq learned from a node or a copy may set
/// mine (ruling R30): a forged seq moves my counter by at most this much.
const MAX_SEQ_LEAD_SECS: u64 = 30 * 86_400;

/// Size of the sealed block for `sealed_len` bytes (plaintext with its
/// length and padding, nonce and tag): the smallest of `BACKUP_BUCKETS`
/// that holds it, otherwise `TooLarge`.
pub fn bucket_for(sealed_len: usize) -> Result<u32> {
    BACKUP_BUCKETS
        .into_iter()
        .find(|b| sealed_len <= *b as usize)
        .ok_or(CoreError::TooLarge)
}

/// Associated data of the block of `slot` at `seq`.
fn blob_ad(slot: &[u8; 32], seq: u64) -> Vec<u8> {
    let mut ad = Vec::with_capacity(labels::BACKUP_BLOB.len() + 32 + 8);
    ad.extend_from_slice(labels::BACKUP_BLOB);
    ad.extend_from_slice(slot);
    ad.extend_from_slice(&seq.to_le_bytes());
    ad
}

/// Nonce of the block: keyed BLAKE3 (its own key, from the seed) of
/// the associated data and the padded plaintext, first 24 bytes.
fn blob_nonce(keys: &BackupKeys, ad: &[u8], pt: &[u8]) -> [u8; aead::XNONCE_LEN] {
    let mut h = blake3::Hasher::new_keyed(&keys.nonce_key);
    h.update(ad);
    h.update(pt);
    let mut nonce = [0u8; aead::XNONCE_LEN];
    nonce.copy_from_slice(&h.finalize().as_bytes()[..aead::XNONCE_LEN]);
    nonce
}

/// Seals `backup` as the block of seq `seq`, cut and signed into a slot
/// write. `TooLarge` beyond the largest bucket.
pub(super) fn seal(keys: &BackupKeys, backup: &ContactsBackup, seq: u64) -> Result<SlotWrite> {
    let body = Zeroizing::new(
        postcard::to_allocvec(backup).map_err(|_| CoreError::Malformed("backup encoding"))?,
    );
    let bucket = bucket_for(LEN_PREFIX + body.len() + SEAL_OVERHEAD)?;
    let len = u32::try_from(body.len()).map_err(|_| CoreError::TooLarge)?;
    let mut pt = Zeroizing::new(Vec::with_capacity(bucket as usize - SEAL_OVERHEAD));
    pt.extend_from_slice(&len.to_le_bytes());
    pt.extend_from_slice(&body);
    pt.resize(bucket as usize - SEAL_OVERHEAD, 0);
    let slot = keys.slot();
    let ad = blob_ad(&slot, seq);
    let nonce = blob_nonce(keys, &ad, &pt);
    let blob = aead::xseal_with_nonce(&keys.key, &nonce, &ad, &pt);
    let chunks: Vec<&[u8]> = blob.chunks(MAX_SLOT_PART).collect();
    let parts = u16::try_from(chunks.len()).map_err(|_| CoreError::TooLarge)?;
    let parts = chunks
        .into_iter()
        .zip(0u16..)
        .map(|(data, part)| {
            let sig = keys
                .owner
                .sign(&put_signed_bytes(&slot, seq, part, parts, data))
                .to_bytes();
            (part, parts, data.to_vec(), sig)
        })
        .collect();
    Ok(SlotWrite {
        slot,
        owner: keys.owner_public(),
        seq,
        parts,
        size_bucket: bucket,
        generation: 0,
    })
}

/// The deletion of my slot at `seq`, signed.
pub(super) fn sign_delete(keys: &BackupKeys, seq: u64) -> SlotDelete {
    let slot = keys.slot();
    SlotDelete {
        slot,
        owner: keys.owner_public(),
        seq,
        sig: keys.owner.sign(&delete_signed_bytes(&slot, seq)).to_bytes(),
    }
}

/// Opens a node's candidate: parts in the chunking `seal` produces (every
/// part but the last of `MAX_SLOT_PART` bytes, at most `MAX_PARTS`), a
/// total that is one of the buckets, an AEAD that opens under my key for
/// this slot and seq, a known version. Anything else: `Malformed` or
/// `Crypto`. Never panics on what a node sends.
pub(super) fn open(keys: &BackupKeys, c: &SlotCandidate) -> Result<ContactsBackup> {
    let n = c.parts.len();
    if n == 0 || n > MAX_PARTS {
        return Err(CoreError::Malformed("backup part count"));
    }
    for (i, part) in c.parts.iter().enumerate() {
        let canonical = if i + 1 < n {
            part.len() == MAX_SLOT_PART
        } else {
            !part.is_empty() && part.len() <= MAX_SLOT_PART
        };
        if !canonical {
            return Err(CoreError::Malformed("backup chunking"));
        }
    }
    let total: usize = c.parts.iter().map(Vec::len).sum();
    if !BACKUP_BUCKETS.iter().any(|b| *b as usize == total) {
        return Err(CoreError::Malformed("backup size"));
    }
    let blob = c.parts.concat();
    let pt = Zeroizing::new(aead::xopen(
        &keys.key,
        &blob_ad(&keys.slot(), c.seq),
        &blob,
    )?);
    let (len, rest) = pt
        .split_first_chunk::<LEN_PREFIX>()
        .ok_or(CoreError::Malformed("backup length"))?;
    let len = usize::try_from(u32::from_le_bytes(*len))
        .map_err(|_| CoreError::Malformed("backup length"))?;
    let body = rest
        .get(..len)
        .ok_or(CoreError::Malformed("backup length"))?;
    let backup: ContactsBackup =
        postcard::from_bytes(body).map_err(|_| CoreError::Malformed("backup encoding"))?;
    if backup.version != BACKUP_VERSION {
        return Err(CoreError::Malformed("backup version"));
    }
    Ok(backup)
}

/// The fingerprints removed and still traced: `contact_clock.removed`, not a
/// contact, not blocked.
fn removal_traces(q: &impl Queries) -> Result<Vec<(Fingerprint, u64)>> {
    let mut stmt = q
        .conn()
        .prepare(
            "SELECT fp, at FROM contact_clock WHERE removed = 1 \
             AND fp NOT IN (SELECT fp FROM contacts) \
             AND fp NOT IN (SELECT fp FROM contact_blocks WHERE blocked = 1) \
             ORDER BY fp",
        )
        .map_err(map_err)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;
    rows.into_iter()
        .map(|(fp, at)| {
            let fp: [u8; 32] = fp
                .try_into()
                .map_err(|_| CoreError::Store("fingerprint size".into()))?;
            Ok((Fingerprint(fp), u64::try_from(at).unwrap_or(0)))
        })
        .collect()
}

/// What the backup holds now, sealed at `now`. A stored card that cannot be
/// read is left out.
fn collect(q: &impl Queries, now: u64) -> Result<ContactsBackup> {
    let mut rows = q.list_contacts()?;
    rows.sort_by_key(|r| r.fp.0);
    let mut contacts = Vec::with_capacity(rows.len());
    for row in rows {
        let Ok(card) = load_card(&row.card) else {
            continue;
        };
        let clock = q.contact_clock(row.fp)?.unwrap_or(ContactClock {
            at: 0,
            removed: false,
            writer: DeviceId([0; 16]),
        });
        let bundles = contacts::marks_beyond_card(q, row.fp, &card)?;
        contacts.push(BackedContact {
            card,
            alias: row.alias,
            verified: row.verified,
            clock,
            rescue_cert: q.contact_rescue(row.fp)?,
            bundles,
        });
    }
    let mut blocked: Vec<Fingerprint> = q.blocked_fingerprints()?.into_iter().collect();
    blocked.sort_by_key(|fp| fp.0);
    Ok(ContactsBackup {
        version: BACKUP_VERSION,
        written_at: now,
        contacts,
        blocked,
        removed: removal_traces(q)?,
    })
}

/// Clears an erase still pending at `now`, `SLOT_RETENTION_SECS` after the
/// last write: the nodes dropped the copy. Each device does it by itself, so
/// it is over even where no other device can tell it.
pub(super) fn expire_erase(q: &impl Queries, now: u64) -> Result<()> {
    let mut state = read_state(q)?;
    if state.erase().is_none_or(|e| now < e.until) {
        return Ok(());
    }
    state.last_written = None;
    state.nodes = Vec::new();
    write_state(q, &state)?;
    q.delete_meta(META_RETRY).map(drop)
}

/// Stores the note of `META_UNHEARD_WRITE`: its type is checked here.
fn put_unheard_write(q: &impl Queries, note: &UnheardWrite) -> Result<()> {
    q.put_meta(META_UNHEARD_WRITE, note)
}

/// This device no longer holds the root: it cannot ask the nodes again, so
/// the erase stands as told (`UnheardWrite`), unless its author did not know
/// of my write: the device that holds the root hears of it itself.
pub(super) fn on_root_gone(q: &impl Queries) -> Result<()> {
    let unheard = q.get_meta::<UnheardWrite>(META_UNHEARD_WRITE)?;
    q.delete_meta(META_UNHEARD_WRITE)?;
    let mut state = read_state(q)?;
    if !state.enabled
        && let Some(Some((last_written, nodes))) = unheard
    {
        state.last_written = last_written;
        state.nodes = nodes;
        write_state(q, &state)?;
    }
    Ok(())
}

/// Moves an erase left pending by an earlier version (`META_ERASE`: the nodes
/// expected, those that took the deletion) into the shared state. The date of
/// its last write was not kept: the erase's own, the latest it can be. The
/// seq goes up: my other devices were told that the erase of the former was
/// over. Forgotten on a device without the root: what the new admin told
/// stands.
pub(super) fn carry_over_erase(q: &impl Queries) -> Result<()> {
    let Some((expected, reached)) = q.get_meta::<(Vec<String>, Vec<String>)>(META_ERASE)? else {
        return Ok(());
    };
    q.delete_meta(META_ERASE)?;
    let mut state = read_state(q)?;
    if !super::root_lock::holds_seed(q)? || state.enabled || state.last_written.is_some() {
        return Ok(());
    }
    state.nodes = expected
        .into_iter()
        .filter(|n| !reached.contains(n))
        .collect();
    if state.nodes.is_empty() {
        return Ok(());
    }
    state.last_written = Some(state.at);
    state.at = next_step(&state);
    write_state(q, &state)?;
    raise_seq(q, last_seq(q)?.saturating_add(1))
}

/// Tells my other devices about an erase still pending, for the one that has
/// just been linked, or is about to take the root.
pub(super) fn send_pending_erase(
    q: &impl Queries,
    device: &DeviceKeys,
    root: &RootIdentity,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    if read_state(q)?.erasing_since().is_none() {
        return Ok(());
    }
    send_sync(q, device, root, now, rng)
}

/// Queues the backup state for my other devices (`SyncBackup`).
fn send_sync(
    q: &impl Queries,
    device: &DeviceKeys,
    root: &RootIdentity,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<()> {
    let s = read_state(q)?;
    let mut sync = BackupSync {
        enabled: s.enabled,
        at: s.at,
        last_written: s.last_written,
        nodes: s.nodes,
        size_bucket: s.size_bucket,
        last_error: s.last_error.map(BackupError::code),
        seq: last_seq(q)?,
        sig: [0; 64],
    };
    sync.sig = root.sign(labels::BACKUP_SYNC, &sync.signed_bytes());
    let body = ExtContent::SyncBackup(sync).to_body();
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    sync::seal_to_own(
        q,
        device,
        &body,
        SyncKind::Contact,
        MessageId(id),
        SealTime::at(now),
        rng,
    )
    .map(drop)
}

/// A `SyncBackup` from one of my devices, received at `now`. It must be
/// signed by my root (`BackupSync::sig`): only a device that holds the
/// root changes the backup state, so a linked device (compromised, or a
/// stolen phone not removed yet) can neither turn the backup on nor off
/// for the account, which the user does behind Face ID. Its dates are capped
/// at `MAX_SEQ_LEAD_SECS` ahead of `now`, so that a forged or skewed one
/// cannot pin the state. Its seq raises mine, at most `MAX_SEQ_LEAD_SECS` ahead of `now`,
/// so that a device that becomes admin (an admin transfer) writes above
/// the last write (rulings R26, R30). Its state is applied if newer than
/// the one I hold, last writer wins (`State::rank`), on every device, the
/// admin included (ruling R31): during an admin transfer both devices hold
/// the root, and an erase or an enable on either must stand. An erase that
/// stands over a write its author had not heard of is for the nodes of that
/// write too (`State::wait_for`), and two states of an erase are put together
/// whatever their dates (`merge_erases`). Returns whether the state changed.
pub(super) fn apply_sync(q: &impl Queries, s: &BackupSync, now: u64) -> Result<bool> {
    let Some(own) = super::OwnDevices::read(q)? else {
        return Ok(false);
    };
    if own
        .list
        .root
        .verify(labels::BACKUP_SYNC, &s.signed_bytes(), &s.sig)
        .is_err()
    {
        return Ok(false);
    }
    let lead = now.saturating_add(MAX_SEQ_LEAD_SECS);
    let mine = Told {
        state: read_state(q)?,
        seq: last_seq(q)?,
    };
    let theirs = Told {
        state: State {
            enabled: s.enabled,
            at: s.at.min(lead),
            last_written: s.last_written.map(|w| w.min(lead)),
            nodes: capped(s.nodes.clone()),
            size_bucket: s.size_bucket,
            last_error: s.last_error.and_then(BackupError::from_code),
        },
        seq: s.seq.min(lead),
    };
    let was = mine.state.clone();
    let holds_seed = super::root_lock::holds_seed(q)?;
    let mut next = if !mine.state.enabled && !theirs.state.enabled {
        let unheard = q.get_meta::<UnheardWrite>(META_UNHEARD_WRITE)?;
        let is_unheard = unheard.is_some();
        if mine.seq < theirs.seq {
            q.delete_meta(META_UNHEARD_WRITE)?;
        } else if mine.seq == theirs.seq
            && let Some(Some((last_written, nodes))) = unheard
        {
            let told = Told {
                state: State {
                    last_written,
                    nodes,
                    ..State::default()
                },
                seq: mine.seq,
            };
            let told = merge_erases(told, theirs.clone(), true, false).state;
            put_unheard_write(q, &Some((told.last_written, told.nodes)))?;
        }
        merge_erases(mine, theirs, holds_seed, is_unheard)
    } else {
        let mine_stands = theirs.state.rank() <= mine.state.rank();
        let (mut kept, other) = if mine_stands {
            (mine, theirs)
        } else {
            (theirs, mine)
        };
        if other.state.enabled
            && !kept.state.enabled
            && let Some(written) = other.state.maybe_written(now)
            && !erase_knows(&kept, written, other.seq, holds_seed)
        {
            if !mine_stands && holds_seed {
                let told = (kept.state.last_written, kept.state.nodes.clone());
                // A write that failed is told to nobody.
                let failed = other.state.last_written != Some(written);
                let may_know = failed || erase_knows(&kept, written, other.seq, false);
                put_unheard_write(q, &may_know.then_some(told))?;
            }
            kept.state.wait_for(&other.state.nodes, written);
        }
        Told {
            seq: kept.seq.max(other.seq),
            ..kept
        }
    };
    next.state.nodes = capped(next.state.nodes);
    raise_seq(q, next.seq)?;
    if next.state == was {
        return Ok(false);
    }
    write_state(q, &next.state)?;
    // Nothing waits behind the back-off of what came before.
    if next.state.enabled != was.enabled || next.state.nodes.iter().any(|n| !was.nodes.contains(n))
    {
        q.delete_meta(META_RETRY)?;
    }
    // A date alone is nothing to show.
    next.state.at = was.at;
    Ok(next.state != was)
}

/// A state and the highest seq known with it.
#[derive(Clone)]
struct Told {
    state: State,
    seq: u64,
}

/// Whether the author of the erase `off` knew of the write of `written` at
/// `seq`: it then erased its nodes too, and carries that very date. With a
/// later date (a write of its own, or one it could not confirm, by its own
/// clock), or over, the erase does not say: a device that holds the root asks
/// the nodes again, the others take it at its word.
fn erase_knows(off: &Told, written: u64, seq: u64, holds_seed: bool) -> bool {
    off.seq > seq
        && match off.state.last_written {
            Some(erased) if erased <= written => erased == written,
            _ => !holds_seed,
        }
}

/// Two states of an erase (off on both), put together. The one at the higher
/// seq knows more, except for a device without the root, where the later of
/// the two is the last word of those that hold it. At the same seq: over if
/// one saw it over, otherwise left with the nodes left on both, a list whose
/// names are not known yielding to the other. `unheard`: mine is also for a
/// write the other may not know of, so what it says at the same seq does not
/// end mine. With a later write to erase than the one that stands: left with
/// the nodes of both.
fn merge_erases(mine: Told, theirs: Told, holds_seed: bool, unheard: bool) -> Told {
    let at = mine.state.at.max(theirs.state.at);
    let seq = mine.seq.max(theirs.seq);
    let same_seq = mine.seq == theirs.seq;
    let mine_stands = match mine.seq.cmp(&theirs.seq) {
        Ordering::Less => false,
        Ordering::Equal => true,
        Ordering::Greater => holds_seed || theirs.state.at <= mine.state.at,
    };
    let (kept, other) = if mine_stands {
        (mine.state, theirs.state)
    } else {
        (theirs.state, mine.state)
    };
    let mut state = State { at, ..kept };
    match (state.last_written, other.last_written) {
        (Some(k), Some(o)) if k < o || (same_seq && !unheard && k != o) => {
            state.wait_for(&other.nodes, o);
        }
        _ if !same_seq || unheard => {}
        (Some(_), Some(_)) if other.nodes.is_empty() => {}
        (Some(_), Some(_)) if state.nodes.is_empty() => state.nodes = other.nodes,
        (Some(_), Some(_)) => {
            state.nodes.retain(|n| other.nodes.contains(n));
            if state.nodes.is_empty() {
                state.last_written = None;
            }
        }
        _ => {
            state.nodes.clear();
            state.last_written = None;
        }
    }
    Told { state, seq }
}

/// Writes the contents of `backup` (opened at `seq`) in `q`, through the
/// same reconciliation as the normal paths (ruling R23), since the restored
/// device may already hold requests and rescue copies received before the
/// restore:
/// - each block is set as a block is (`contacts::on_blocked`): the pending
///   request of that fingerprint closes for good, with what it held;
/// - each contact is added (`contacts::add_in`, card verified) with its
///   alias, verified mark, clock, rescue certificate (verified against
///   its card) and newer key bundles (`contacts::observe_card`); unless
///   blocked, its pending request is resolved as an
///   addition (`AddedDirectly`: the rescued messages held for it go to the
///   conversation) and its queued packets join the held ones, which the
///   caller replays once committed;
/// - each removal trace is set (`contact_clock.removed`) and the pending
///   request of that fingerprint closes for good (spec decision 8: a
///   removed contact does not come back by accepting it). A contact also
///   traced as removed is not added back.
///
/// Then the invitations to send, a minute apart, to the restored contacts
/// that are not blocked. A card or certificate that does not verify is left
/// out. The backup is then on again, due at once, and its seq at least
/// `seq`. Returns the outcome and the contacts whose held packets to
/// replay.
fn apply_backup(
    q: &impl Queries,
    device: &DeviceKeys,
    root: &RootIdentity,
    backup: &ContactsBackup,
    seq: u64,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<(RestoreOutcome, Vec<Fingerprint>)> {
    let me = device.public().id();
    // The restored contacts get my rescue certificate with their restore
    // invitation (`send_restore_invites`): no announcement burst (R53).
    q.put_meta(super::rescue::META_RESCUE_ANNOUNCED, &true)?;
    let removed: HashSet<Fingerprint> = backup.removed.iter().map(|(fp, _)| *fp).collect();
    let blocked: HashSet<Fingerprint> = backup.blocked.iter().copied().collect();
    let mut out = RestoreOutcome::default();
    let mut invites = Vec::new();
    for fp in &backup.blocked {
        let known = q.block_state(*fp)?;
        if !known.blocked {
            let at = now.max(known.at.saturating_add(1));
            q.set_block_state(
                *fp,
                &BlockState {
                    blocked: true,
                    at,
                    since: at,
                },
            )?;
        }
        contacts::on_blocked(q, *fp, now)?;
    }
    for c in &backup.contacts {
        let fp = c.card.fingerprint();
        if removed.contains(&fp) {
            continue;
        }
        match contacts::add_in(q, device, &c.card, None, now, rng) {
            Ok(_) => {}
            Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
            Err(_) => continue,
        }
        // The newer bundles the backup held, each observed against the
        // card just added (`observe_bundle`: a forged one is refused).
        contacts::observe_card_and_resend(q, device, fp, &c.card, &c.bundles, now, rng)?;
        if !c.alias.is_empty() {
            // Taken by another restored contact: kept without one.
            if let Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) =
                contacts::set_alias_in(q, fp, &c.alias, now)
            {
                return Err(e);
            }
        }
        if c.verified {
            q.set_verified(fp, true, backup.written_at)?;
        }
        let clock = ContactClock {
            removed: false,
            ..c.clock
        };
        if clock.newer_than(q.contact_clock(fp)?.as_ref()) {
            q.set_contact_clock(fp, &clock)?;
        }
        if let Some(cert) = &c.rescue_cert
            && cert.verify(&c.card.devices.root).is_ok()
        {
            q.put_contact_rescue(fp, cert, now)?;
        }
        out.contacts = out.contacts.saturating_add(1);
        if !blocked.contains(&fp) {
            requests::resolve_request(q, fp, RequestResolution::AddedDirectly, now)?;
            requests::attach_queued_to_contact(q, fp)?;
            invites.push(fp);
        }
    }
    for (fp, at) in &backup.removed {
        if q.get_contact(*fp)?.is_some() || blocked.contains(fp) {
            continue;
        }
        let clock = ContactClock {
            at: *at,
            removed: true,
            writer: me,
        };
        if clock.newer_than(q.contact_clock(*fp)?.as_ref()) {
            q.set_contact_clock(*fp, &clock)?;
        }
        requests::close_request(q, *fp, RequestResolution::Refused, now)?;
        out.skipped_removed = out.skipped_removed.saturating_add(1);
    }
    let mut due = now;
    for (rank, fp) in invites.iter().enumerate() {
        if rank > 0 {
            due = due.saturating_add(invite_gap(rng));
        }
        q.conn()
            .execute(
                "INSERT INTO restore_invites(fp, due_at) VALUES (?1, ?2) \
                 ON CONFLICT(fp) DO UPDATE SET due_at = excluded.due_at",
                params![fp.0.as_slice(), to_i64(due)],
            )
            .map_err(map_err)?;
    }
    let state = State {
        enabled: true,
        at: stamp(q, now)?,
        ..State::default()
    };
    write_state(q, &state)?;
    raise_seq(q, seq)?;
    mark_dirty(q, now)?;
    q.delete_meta(META_RESTORE_PENDING)?;
    send_sync(q, device, root, now, rng)?;
    Ok((out, invites))
}

/// The restore invitations due at `now`, oldest first.
fn due_invites(q: &impl Queries, now: u64) -> Result<Vec<Fingerprint>> {
    let mut stmt = q
        .conn()
        .prepare("SELECT fp FROM restore_invites WHERE due_at <= ?1 ORDER BY due_at, fp")
        .map_err(map_err)?;
    let rows = stmt
        .query_map(params![to_i64(now)], |r| r.get::<_, Vec<u8>>(0))
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;
    rows.into_iter()
        .map(|fp| {
            fp.try_into()
                .map(Fingerprint)
                .map_err(|_| CoreError::Store("fingerprint size".into()))
        })
        .collect()
}

/// Spaces the restore invitations still queued from `now` (ruling R33): each
/// left (oldest first) is due at least one random gap (`invite_gap`) after
/// the one before, the first one after `now`, never earlier than it was.
fn respace_invites(q: &impl Queries, now: u64, rng: &mut impl CryptoRng) -> Result<()> {
    let left = due_invites(q, u64::MAX)?;
    let mut at = now;
    for fp in left {
        at = at.saturating_add(invite_gap(rng));
        q.conn()
            .execute(
                "UPDATE restore_invites SET due_at = max(due_at, ?2) WHERE fp = ?1",
                params![fp.0.as_slice(), to_i64(at)],
            )
            .map_err(map_err)?;
    }
    Ok(())
}

/// Forgets the restore invitation of `fp`, sent or skipped.
fn drop_invite(q: &impl Queries, fp: Fingerprint) -> Result<()> {
    q.conn()
        .execute(
            "DELETE FROM restore_invites WHERE fp = ?1",
            params![fp.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(())
}

impl Core {
    /// My backup keys, derived from the root seed; `None` without the root.
    pub(super) fn backup_keys(&self) -> Result<Option<BackupKeys>> {
        self.root
            .as_ref()
            .map(|root| BackupKeys::from_seed(&root.to_seed()))
            .transpose()
    }

    /// The slot write due at `now`, if any (spec §8.4). `None` on a device
    /// without the root, while a restore is pending, with the backup off,
    /// or while a failed write backs off (ruling R54; a `TooLarge` one until
    /// the next change). Otherwise due when never written since it was turned on, when
    /// unwritten changes are due (`change_due_at`: at least
    /// `BACKUP_MIN_INTERVAL_SECS` after the last write and a keyed delay
    /// below `BACKUP_MAX_JITTER_SECS` after the first unwritten change,
    /// rulings R27 and R29), or when the last write is at least
    /// `BACKUP_REFRESH_SECS` old. Writes nothing: the caller sends the
    /// parts, then calls `record_backup_written` or `record_backup_failed`
    /// (see `SlotWrite` for retries). `TooLarge` if the backup exceeds the
    /// largest bucket (`record_backup_failed(TooLarge)` shows it).
    pub fn backup_due(&self, now: u64) -> Result<Option<SlotWrite>> {
        let Some(keys) = self.backup_keys()? else {
            return Ok(None);
        };
        if restore_pending(&self.store)? {
            return Ok(None);
        }
        let state = read_state(&self.store)?;
        if !state.enabled {
            return Ok(None);
        }
        let generation = dirty_generation(&self.store)?;
        if backing_off(&self.store, generation, now)? {
            return Ok(None);
        }
        let due = match state.last_written {
            None => true,
            Some(last) => {
                change_due_at(&self.store, &keys, last)?.is_some_and(|at| now >= at)
                    || now.saturating_sub(last) >= BACKUP_REFRESH_SECS
            }
        };
        if !due {
            return Ok(None);
        }
        let seq = next_seq(&self.store, now)?;
        let backup = collect(&self.store, now)?;
        let mut write = seal(&keys, &backup, seq)?;
        write.generation = generation;
        Ok(Some(write))
    }

    /// The write of seq `seq` (`size_bucket` bytes, covering the change
    /// generation `generation`, both from its `SlotWrite`) was stored on
    /// `nodes` (the nodes that confirmed it). Records it, logs
    /// `BackupWritten` and tells my other devices (`SyncBackup`). The
    /// changes up to `generation` count as written; one that came after
    /// `backup_due` (a sync received meanwhile) keeps the backup due
    /// (ruling R22). Fewer than `BACKUP_NODES` nodes: the write counts, with
    /// `last_error` `Partial`. No node: as
    /// `record_backup_failed(Unreachable)`. Without the root: `NotAdmin`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_backup_written(
        &mut self,
        seq: u64,
        generation: u64,
        nodes: Vec<String>,
        size_bucket: u32,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<()> {
        if self.backup_keys()?.is_none() {
            return Err(self.no_root());
        }
        if nodes.is_empty() {
            return self.record_backup_failed(BackupError::Unreachable, now);
        }
        let count = u8::try_from(nodes.len()).unwrap_or(u8::MAX);
        let partial = nodes.len() < BACKUP_NODES;
        let Core {
            store,
            device,
            root,
            ..
        } = self;
        let root = root.as_ref().ok_or(CoreError::NotAdmin)?;
        store.transaction(|tx| {
            raise_seq(tx, seq)?;
            let was = read_state(tx)?;
            let at = next_step(&was);
            let (nodes, last_written) = if was.enabled {
                (nodes, Some(now))
            } else {
                // Turned off while this write was under way: its nodes have
                // to take the deletion too. Above what was told of the erase
                // without them.
                let mut off = was.clone();
                off.wait_for(&nodes, now);
                raise_seq(tx, last_seq(tx)?.saturating_add(1))?;
                (off.nodes, off.last_written)
            };
            let state = State {
                enabled: was.enabled,
                at,
                last_written,
                nodes: capped(nodes),
                size_bucket,
                last_error: partial.then_some(BackupError::Partial),
            };
            write_state(tx, &state)?;
            mark_clean(tx, generation, now)?;
            tx.delete_meta(META_RETRY)?;
            log(
                tx,
                now,
                None,
                &TransparencyEvent::BackupWritten {
                    size_bucket,
                    nodes: count,
                },
            )?;
            send_sync(tx, device, root, now, rng)
        })
    }

    /// The last write failed with `error`: recorded for `backup_status`, and
    /// the next one takes a greater seq (the seq just handed out is never
    /// reused, R21). The write stays due after a back-off (ruling R54):
    /// `BACKUP_RETRY_FIRST_SECS`, doubled with each failure in a row, at
    /// most `BACKUP_RETRY_MAX_SECS`; `TooLarge` waits for the next change.
    /// A new change ends the back-off. Not sent to my other devices, so the
    /// date of the state stays. Nothing if the backup was turned off
    /// meanwhile: the deletion is at its seq or above. Without the root: `NotAdmin`.
    pub fn record_backup_failed(&mut self, error: BackupError, now: u64) -> Result<()> {
        if self.backup_keys()?.is_none() {
            return Err(self.no_root());
        }
        self.store.transaction(|tx| {
            let mut state = read_state(tx)?;
            if !state.enabled {
                return Ok(());
            }
            let seq = next_seq(tx, now)?;
            raise_seq(tx, seq)?;
            state.last_error = Some(error);
            write_state(tx, &state)?;
            record_retry(tx, error, dirty_generation(tx)?, now)
        })
    }

    /// Turns the backup on (spec §8.4): written by the next `backup_due`,
    /// at once, above every deletion. Ends a pending erase, on my other
    /// devices too, which are told. Without the root: `NotAdmin`.
    /// Restored from the phrase and the backup not read yet:
    /// `RestorePending`.
    pub fn enable_backup(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<()> {
        if self.backup_keys()?.is_none() {
            return Err(self.no_root());
        }
        if restore_pending(&self.store)? {
            return Err(CoreError::RestorePending);
        }
        let Core {
            store,
            device,
            root,
            ..
        } = self;
        let root = root.as_ref().ok_or(CoreError::NotAdmin)?;
        store.transaction(|tx| {
            let mut state = read_state(tx)?;
            state.at = if state.enabled {
                next_step(&state)
            } else {
                state.last_written = None;
                state.nodes = Vec::new();
                state.size_bucket = 0;
                raise_seq(tx, last_seq(tx)?.saturating_add(ENABLE_SEQ_MARGIN))?;
                tx.delete_meta(META_UNHEARD_WRITE)?;
                decided_at(&state, now)
            };
            state.enabled = true;
            state.last_error = None;
            write_state(tx, &state)?;
            tx.delete_meta(META_RETRY)?;
            mark_dirty(tx, now)?;
            send_sync(tx, device, root, now, rng)
        })
    }

    /// A read of my slot found my last write missing from some of the nodes
    /// that took it (a young copy evicted by a node under a flood, a node
    /// that lost it): the backup is due again, after the usual keyed delay
    /// (`change_due_at`), so that the nodes hold it again before the next
    /// refresh. Nothing on a device whose root is not unlocked, with the
    /// backup off or a restore pending.
    pub fn backup_copies_missing(&mut self, now: u64) -> Result<()> {
        if self.backup_keys()?.is_none()
            || restore_pending(&self.store)?
            || !read_state(&self.store)?.enabled
        {
            return Ok(());
        }
        self.store.transaction(|tx| mark_dirty(tx, now))
    }

    /// State of the backup, for the interface. On a device without the
    /// root, as the admin last told it.
    pub fn backup_status(&self) -> Result<BackupStatus> {
        let s = read_state(&self.store)?;
        let erase = s.erase();
        Ok(BackupStatus {
            enabled: s.enabled,
            is_admin: self.holds_root(),
            restore_pending: restore_pending(&self.store)?,
            last_written: s.last_written,
            nodes: s.nodes,
            size_bucket: s.size_bucket,
            last_error: s.last_error,
            erase,
        })
    }

    /// The deletion to send again at `now`, if an erase is pending: the one
    /// `erase_backup` returned, at the same seq, or just above once it is for
    /// a write it did not know of (`record_erase`): below any write that
    /// follows, whichever device turns the backup on. For the nodes left
    /// (`backup_status`), without a word to the person: `None` on a device
    /// whose root is not at hand (not the admin, or locked), while a restore
    /// is pending, once the nodes dropped the copy, or while the last try
    /// backs off (`record_erase`). The caller reports the answers with
    /// `record_erase`.
    pub fn erase_due(&self, now: u64) -> Result<Option<SlotDelete>> {
        let Some(keys) = self.backup_keys()? else {
            return Ok(None);
        };
        if read_state(&self.store)?
            .erase()
            .is_none_or(|e| now >= e.until)
            || restore_pending(&self.store)?
            || backing_off(&self.store, ERASE_GENERATION, now)?
        {
            return Ok(None);
        }
        self.pending_deletion(&keys).map(Some)
    }

    /// The deletion of the pending erase, at the last seq: while the backup
    /// is off, only what is learnt of the erase raises it (`apply_sync`, a
    /// write under way recorded).
    fn pending_deletion(&self, keys: &BackupKeys) -> Result<SlotDelete> {
        Ok(sign_delete(keys, last_seq(&self.store)?))
    }

    /// Of the nodes `asked` to take the deletion of `erase_backup` or
    /// `erase_due`, those in `taken` took it (or held nothing). The erase is
    /// over (`None`) only once every node of the last write did (ruling
    /// R57); when these are not known (`EraseProgress::left`), once every
    /// node asked did. A shorter list of nodes left is told to my other
    /// devices. Without one, nothing is logged nor sent, and the next
    /// `erase_due` waits longer: `BACKUP_RETRY_FIRST_SECS`, doubled each time,
    /// at most `BACKUP_RETRY_MAX_SECS`. `None` too if the backup was turned
    /// on again. Without the root: `NotAdmin`.
    pub fn record_erase(
        &mut self,
        asked: Vec<String>,
        taken: Vec<String>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Option<EraseProgress>> {
        if self.backup_keys()?.is_none() {
            return Err(self.no_root());
        }
        let Core {
            store,
            device,
            root,
            ..
        } = self;
        let root = root.as_ref().ok_or(CoreError::NotAdmin)?;
        store.transaction(|tx| {
            let mut state = read_state(tx)?;
            if state.erasing_since().is_none() {
                return Ok(None);
            }
            let before = state.nodes.clone();
            if state.nodes.is_empty() {
                state.nodes = capped(asked);
            }
            let known = !state.nodes.is_empty();
            state.nodes.retain(|n| !taken.contains(n));
            if state.nodes != before || (known && state.nodes.is_empty()) {
                state.at = next_step(&state);
                if state.nodes.is_empty() {
                    state.last_written = None;
                }
                write_state(tx, &state)?;
                tx.delete_meta(META_RETRY)?;
                // Told above what the others said without knowing of my write.
                if tx.delete_meta(META_UNHEARD_WRITE)? {
                    raise_seq(tx, last_seq(tx)?.saturating_add(1))?;
                }
                send_sync(tx, device, root, now, rng)?;
            }
            let progress = state.erase();
            if progress.is_some() {
                record_retry(tx, BackupError::Partial, ERASE_GENERATION, now)?;
            }
            Ok(progress)
        })
    }

    /// The public key that signs my backup's slot writes and deletions,
    /// against which a restore checks what the nodes serve (Minor 6).
    /// `None` without the root.
    pub fn backup_owner(&self) -> Option<[u8; 32]> {
        self.backup_keys().ok().flatten().map(|k| k.owner_public())
    }

    /// The slot of my backup, where the network layer reads and writes it.
    /// `None` without the root.
    pub fn backup_slot(&self) -> Option<[u8; 32]> {
        self.backup_keys().ok().flatten().map(|k| k.slot())
    }

    /// Turns the backup off and returns the deletion to send to the nodes
    /// (spec §8.4): the only way to stop it. The caller then reports which
    /// nodes took it (`record_erase`). Its seq is above every write,
    /// and the next write after turning it on again goes above it. The
    /// nodes of the last write and its date are kept, for the erase to be
    /// followed; `BackupDeleted` is logged and my other devices told. Again
    /// while the erase is pending: the same deletion, without the wait of
    /// `erase_due`, and nothing more to log or tell. Without the root:
    /// `NotAdmin`. Restored from the phrase and the backup not read yet:
    /// `RestorePending` (ruling R24), since a deletion now would go above the
    /// backup the restore is still to read.
    pub fn erase_backup(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<SlotDelete> {
        let keys = self.backup_keys()?.ok_or_else(|| self.no_root())?;
        if restore_pending(&self.store)? {
            return Err(CoreError::RestorePending);
        }
        if read_state(&self.store)?
            .erase()
            .is_some_and(|e| now < e.until)
        {
            return self.pending_deletion(&keys);
        }
        let Core {
            store,
            device,
            root,
            ..
        } = self;
        let root = root.as_ref().ok_or(CoreError::NotAdmin)?;
        store.transaction(|tx| {
            let seq = next_seq(tx, now)?;
            raise_seq(tx, seq)?;
            let was = read_state(tx)?;
            let written = was.maybe_written(now).unwrap_or(now);
            let state = State {
                at: decided_at(&was, now),
                last_written: Some(written.min(now.saturating_add(MAX_SEQ_LEAD_SECS))),
                nodes: was.nodes,
                ..State::default()
            };
            write_state(tx, &state)?;
            tx.delete_meta(META_UNHEARD_WRITE)?;
            mark_clean(tx, dirty_generation(tx)?, now)?;
            tx.delete_meta(META_RETRY)?;
            log(tx, now, None, &TransparencyEvent::BackupDeleted)?;
            send_sync(tx, device, root, now, rng)?;
            Ok(sign_delete(&keys, seq))
        })
    }

    /// What the nodes hold, after `recover` (spec §8.5). `Found`: the
    /// backup is restored (`restore_from_backup`), and the guard set by
    /// `recover` goes with it; if no candidate opens, the error is returned
    /// and the guard stays, so that the caller can retry. `NoBackup`: the
    /// guard goes, nothing else changes (the backup stays off). The caller
    /// sends `NoBackup` only when nodes really answered `NotFound`, never
    /// because some could not be reached: then it does not call this, the
    /// guard stays, and a later call can still find the backup. To go on
    /// without the backup anyway, the user's explicit choice is
    /// `abandon_restore`.
    ///
    /// The caller builds the candidates from `GetSlot` answers (R21): one
    /// per node, its parts `0..parts` in order, all of the same seq; a node
    /// whose parts carry different seqs or that misses a part is left out
    /// (a mixed or short candidate does not open anyway). A node that
    /// answers `NotFound`, even for a slot deleted since, holds no backup
    /// (R20).
    pub fn finish_restore(
        &mut self,
        outcome: RestoreLookup,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<RestoreOutcome> {
        match outcome {
            RestoreLookup::Found(candidates) => self.restore_from_backup(candidates, now, rng),
            RestoreLookup::NoBackup => {
                if self.backup_keys()?.is_none() {
                    return Err(self.no_root());
                }
                self.store.transaction(|tx| {
                    seq_after_lost_device(tx, now)?;
                    tx.delete_meta(META_RESTORE_PENDING).map(drop)
                })?;
                Ok(RestoreOutcome::default())
            }
        }
    }

    /// The user goes on without the backup (ruling R25): the restore guard
    /// goes, nothing is restored, and the backup stays off until turned on
    /// (which then writes over what the nodes held). For a backup that
    /// could not be read or reached. Without the root: `NotAdmin`. Its seq
    /// starts above what the lost device may have written (`rng` unused).
    pub fn abandon_restore(&mut self, now: u64, _rng: &mut impl CryptoRng) -> Result<()> {
        if self.backup_keys()?.is_none() {
            return Err(self.no_root());
        }
        self.store.transaction(|tx| {
            seq_after_lost_device(tx, now)?;
            tx.delete_meta(META_RESTORE_PENDING).map(drop)
        })
    }

    /// Restores the backup from the nodes' candidates: the highest seq that
    /// opens under my key (a higher one that does not, or with missing or
    /// mixed parts, is skipped). In one transaction (`apply_backup`, which
    /// reconciles the requests received before the restore): its contacts,
    /// blocks, removal traces and rescue certificates are written, the
    /// restore invitations queued (`send_restore_invites`, a minute apart),
    /// the backup turned on again and the restore guard cleared. Its next
    /// seq goes above the seq it opened, and above any higher seq a node
    /// served (a node holding it would refuse a lower one, ruling R26), at
    /// most `MAX_SEQ_LEAD_SECS` ahead of `now`: such a seq is not signed,
    /// so a forged one cannot pin mine near `i64::MAX` (ruling R30). Then
    /// the held first packets of the restored contacts are replayed, as
    /// after `add_contact`. Removed contacts are neither added back nor
    /// invited, and their pending request is closed (spec decision 8). No
    /// candidate opens: `Malformed`, nothing written. Without the root:
    /// `NotAdmin`.
    pub fn restore_from_backup(
        &mut self,
        mut candidates: Vec<SlotCandidate>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<RestoreOutcome> {
        self.ensure_active()?;
        let keys = self.backup_keys()?.ok_or_else(|| self.no_root())?;
        candidates.sort_by_key(|c| core::cmp::Reverse(c.seq));
        let (opened, backup) = candidates
            .iter()
            .find_map(|c| open(&keys, c).ok().map(|b| (c.seq, b)))
            .ok_or(CoreError::Malformed(NO_READABLE_BACKUP))?;
        // A node may hold a newer seq I cannot read, but nothing signs the
        // seq a node serves: a higher one moves mine at most
        // `MAX_SEQ_LEAD_SECS` ahead of the clock (ruling R30).
        let highest = candidates.first().map_or(0, |c| c.seq);
        let seen = opened.max(highest.min(now.saturating_add(MAX_SEQ_LEAD_SECS)));
        let Core {
            store,
            device,
            root,
            ..
        } = self;
        let root = root.as_ref().ok_or(CoreError::NotAdmin)?;
        let (out, restored) =
            store.transaction(|tx| apply_backup(tx, device, root, &backup, seen, now, rng))?;
        // Committed: a failed replay is logged, and retried by the next
        // receive (as `add_contact`).
        for fp in restored {
            requests::replay_committed(self, fp, now, rng);
        }
        Ok(out)
    }

    /// Sends the restore invitations due at `now` (spec §8.5): to each
    /// restored contact, an invitation with my current card in a new
    /// session (`Target::ContactAnew`, read as my card update by a contact
    /// that knew my former device), then my rescue certificate. Neither the
    /// invitation's date nor its state is kept, as for the invitation of an
    /// acceptance. A contact removed or blocked since is skipped; its row
    /// goes either way. At most `RESTORE_INVITES_PER_CALL` are sent; the
    /// rows left are then spaced again from `now` (ruling R33), so that a
    /// burst never tells the nodes how many contacts came back. Returns
    /// the number of contacts invited.
    pub fn send_restore_invites(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<u32> {
        self.ensure_active()?;
        let due = due_invites(&self.store, now)?;
        // My card goes in each: it waits for my stamp (spec F3 §7.3).
        if due.is_empty() || super::identity_stamp::my_stamp(&self.store)?.is_none() {
            return Ok(0);
        }
        let card = self.current_card()?;
        let invite = requests::invitation_fits(&card).then_some(card);
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let mut sent = 0u32;
            for fp in due {
                if sent == RESTORE_INVITES_PER_CALL {
                    break;
                }
                drop_invite(tx, fp)?;
                if tx.get_contact(fp)?.is_none() || tx.block_state(fp)?.blocked {
                    continue;
                }
                let packets = match &invite {
                    Some(card) => requests::send_acceptance_invite(tx, device, fp, card, now, rng)?,
                    None => Vec::new(),
                };
                rescue::send_rescue_key(tx, device, fp, now, rng)?;
                if !packets.is_empty() {
                    sent = sent.saturating_add(1);
                }
            }
            respace_invites(tx, now, rng)?;
            Ok(sent)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, VerifyingKey};
    use hex_literal::hex;

    /// Inputs and outputs pinned by `barking-proto` (`slot.rs`,
    /// `shared_slot_vector`): the same bytes, computed here with this
    /// crate's own BLAKE3 call.
    #[test]
    fn shared_slot_vector() {
        let owner: [u8; 32] = core::array::from_fn(|i| i as u8);
        let data: Vec<u8> = (0..40u8).map(|i| i.wrapping_mul(7)).collect();
        let seq = 0x0102_0304_0506_0708;
        let slot = slot_of(&owner);
        assert_eq!(
            slot,
            hex!("79abbc06b30ef038a67fd6486902796e1bf7bb7c74cb3948362065d06360e6ed")
        );
        assert_eq!(
            put_signed_bytes(&slot, seq, 2, 5, &data),
            hex!(
                "6261726b696e672f76312f736c6f742d70757479abbc06b30ef038a67fd6486902796e1bf7bb7c74cb3948362065d06360e6ed080706050403020102000500fa3ba8715a2554b8584a9b21bd0b9566a2610ee32d813c575bc90747888369cb"
            )
        );
        assert_eq!(
            delete_signed_bytes(&slot, seq),
            hex!(
                "6261726b696e672f76312f736c6f742d64656c65746579abbc06b30ef038a67fd6486902796e1bf7bb7c74cb3948362065d06360e6ed0807060504030201"
            )
        );
    }

    /// The derivation and the slot are pinned: a change to a label or a
    /// layout would orphan every backup already on the nodes.
    #[test]
    fn backup_keys_are_pinned() {
        let keys = BackupKeys::from_seed(&[7; 32]).unwrap();
        let hexs = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hexs(&keys.owner_public()),
            "8096136713be639cf3900acae63592158113075a33dc3dedd3849c5a084c92c1"
        );
        assert_eq!(
            hexs(&keys.slot()),
            "ea82762cac185556734b9f304850e1adb70ef31666de424ac52e6d798e8d5919"
        );
        assert_eq!(
            hexs(&*keys.key),
            "f487315288095cd4ef93ce6c4aef0dd4bc2cc9afec4a4ce39186a33f0dcd3e02"
        );
        // The sealed format: padding, nonce, associated data, chunking.
        let w = seal(&keys, &sample(2), 9).unwrap();
        let blob: Vec<u8> = w.parts.iter().flat_map(|p| p.2.clone()).collect();
        assert_eq!(
            hexs(blake3::hash(&blob).as_bytes()),
            "cc2249febe72549ffd5cecc225fcadb31ccc6e218a82e7ef5f3dd5d60b8421f7"
        );
    }

    #[test]
    fn backup_keys_are_derived_from_the_seed() {
        let a = BackupKeys::from_seed(&[7; 32]).unwrap();
        let b = BackupKeys::from_seed(&[7; 32]).unwrap();
        let c = BackupKeys::from_seed(&[8; 32]).unwrap();
        assert_eq!(a.owner_public(), b.owner_public());
        assert_eq!(*a.key, *b.key);
        assert_ne!(a.owner_public(), c.owner_public());
        assert_ne!(*a.key, *c.key);
        // Distinct from each other and from the seed.
        assert_ne!(*a.key, a.owner.to_bytes());
        assert_ne!(*a.key, [7; 32]);
        assert_eq!(a.slot(), slot_of(&a.owner_public()));
    }

    fn sample(n: usize) -> ContactsBackup {
        ContactsBackup {
            version: BACKUP_VERSION,
            written_at: 1_800_000_000,
            contacts: Vec::new(),
            blocked: (0..n)
                .map(|i| crate::identity::Fingerprint([(i % 251) as u8; 32]))
                .collect(),
            removed: vec![(crate::identity::Fingerprint([9; 32]), 5)],
        }
    }

    #[test]
    fn sealed_parts_are_signed_and_open_back() {
        let keys = BackupKeys::from_seed(&[3; 32]).unwrap();
        // 3000 fingerprints: about 96 KiB, the 256 KiB tier, six parts.
        let backup = sample(3000);
        let w = seal(&keys, &backup, 42).unwrap();
        assert_eq!(w.size_bucket, 256 * 1024);
        assert_eq!(
            (w.slot, w.owner, w.seq),
            (keys.slot(), keys.owner_public(), 42)
        );
        assert_eq!(w.parts.len(), 6);
        let owner = VerifyingKey::from_bytes(&w.owner).unwrap();
        for (i, (part, parts, data, sig)) in w.parts.iter().enumerate() {
            assert_eq!((usize::from(*part), *parts), (i, 6));
            let full = i < 5;
            assert_eq!(data.len() == MAX_SLOT_PART, full, "part {i}");
            owner
                .verify_strict(
                    &put_signed_bytes(&w.slot, w.seq, *part, *parts, data),
                    &Signature::from_bytes(sig),
                )
                .unwrap();
        }
        let candidate = SlotCandidate {
            seq: 42,
            parts: w.parts.iter().map(|p| p.2.clone()).collect(),
        };
        assert_eq!(open(&keys, &candidate).unwrap(), backup);
        // The same state at the same seq gives the same bytes: a re-put
        // never mixes two chunkings under one seq.
        assert_eq!(seal(&keys, &backup, 42).unwrap(), w);
        // Another key, another seq, a missing or extra or reordered part,
        // or an odd chunking: refused.
        let other = BackupKeys::from_seed(&[4; 32]).unwrap();
        assert!(open(&other, &candidate).is_err());
        let mut c = candidate.clone();
        c.seq = 43;
        assert!(open(&keys, &c).is_err());
        let mut c = candidate.clone();
        c.parts.pop();
        assert!(open(&keys, &c).is_err());
        let mut c = candidate.clone();
        c.parts.swap(0, 1);
        assert!(open(&keys, &c).is_err());
        let mut c = candidate.clone();
        let tail = c.parts[0].split_off(MAX_SLOT_PART - 1);
        c.parts.insert(1, tail);
        assert!(open(&keys, &c).is_err());
        let mut c = candidate.clone();
        c.parts.push(vec![0; 10]);
        assert!(open(&keys, &c).is_err());
        let c = SlotCandidate {
            seq: 42,
            parts: vec![vec![0; MAX_SLOT_PART]; 40],
        };
        assert!(open(&keys, &c).is_err());
    }

    #[test]
    fn oversized_backup_is_too_large() {
        let keys = BackupKeys::from_seed(&[3; 32]).unwrap();
        // 40 000 fingerprints: about 1.3 MB.
        assert_eq!(
            seal(&keys, &sample(40_000), 1),
            Err(crate::CoreError::TooLarge)
        );
    }

    #[test]
    fn delete_is_signed_by_the_owner() {
        let keys = BackupKeys::from_seed(&[3; 32]).unwrap();
        let d = sign_delete(&keys, 77);
        assert_eq!(
            (d.slot, d.owner, d.seq),
            (keys.slot(), keys.owner_public(), 77)
        );
        VerifyingKey::from_bytes(&d.owner)
            .unwrap()
            .verify_strict(
                &delete_signed_bytes(&d.slot, 77),
                &Signature::from_bytes(&d.sig),
            )
            .unwrap();
    }
}
