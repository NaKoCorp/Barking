//! Prekey generation ring (spec §5.2): this device's current key packet
//! secrets and the retired generations, with their retirement dates.
//!
//! The ring is never kept in memory between two transactions: every
//! transaction that needs it reads it from the database (`load_ring`), and
//! `update_ring` is the only way to change it. So another opening of the
//! database (the app beside its notification extension) sees a generation
//! the other one created, and a destroyed generation is gone for both.

use crate::handshake::prekeys::PqDecapsulationKey;
use crate::handshake::{PrekeySecrets, VersionedBundle};
use crate::identity::DeviceKeys;
use crate::store::Queries;
use crate::{CoreError, Result};
use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};

/// Meta key holding the whole ring (`PrekeyRing`).
pub const META_PREKEYS_V2: &str = "prekeys_v2";
/// Age of the current generation that triggers a rotation (7 days).
pub const ROTATE_AFTER_SECS: u64 = 604_800;
/// Time a retired generation is kept after its retirement (30 days).
pub const KEEP_RETIRED_SECS: u64 = 2_592_000;
/// Retired generations kept at most, the oldest destroyed first.
pub const MAX_RETIRED: usize = 5;
/// An issue date further than this in the future is a clock that went back:
/// the generation rotates at once.
pub const MAX_FUTURE_ISSUE_SECS: u64 = 86_400;
/// ML-KEM keys tried at most when opening a first packet: the current
/// generation and the retired ones.
pub const MAX_KEM_KEYS: usize = 1 + MAX_RETIRED;

/// One generation of key packet secrets.
#[derive(Debug, Serialize, Deserialize)]
pub struct Generation {
    pub secrets: PrekeySecrets,
    /// Generation counter: +1 per rotation, orders this device's bundles.
    pub r#gen: u64,
    /// Issue date (Unix seconds), for age checks only.
    pub issued_at: u64,
}

impl Generation {
    fn draw(rng: &mut impl CryptoRng, r#gen: u64, issued_at: u64) -> Generation {
        Generation {
            // No one-time key: cards are public and reused.
            secrets: PrekeySecrets::generate(rng, 0),
            r#gen,
            issued_at,
        }
    }

    fn has_ids(&self, spk_id: u32, pq_id: u32) -> bool {
        self.secrets.spk_id() == spk_id && self.secrets.pq_id() == pq_id
    }
}

/// The current generation and the retired ones, newest first, each with
/// its retirement date (Unix seconds).
#[derive(Debug, Serialize, Deserialize)]
pub struct PrekeyRing {
    current: Generation,
    retired: Vec<(Generation, u64)>,
}

impl PrekeyRing {
    /// A new ring: generation 0 issued at `now`, nothing retired.
    pub fn new(rng: &mut impl CryptoRng, now: u64) -> PrekeyRing {
        PrekeyRing {
            current: Generation::draw(rng, 0, now),
            retired: Vec::new(),
        }
    }

    /// The current generation.
    pub fn current(&self) -> &Generation {
        &self.current
    }

    /// The retired generations, newest first, with their retirement dates.
    pub fn retired(&self) -> &[(Generation, u64)] {
        &self.retired
    }

    fn generations_mut(&mut self) -> impl Iterator<Item = &mut Generation> {
        core::iter::once(&mut self.current).chain(self.retired.iter_mut().map(|(g, _)| g))
    }

    fn generations(&self) -> impl Iterator<Item = &Generation> {
        core::iter::once(&self.current).chain(self.retired.iter().map(|(g, _)| g))
    }

    /// The secrets of the generation whose signed key is `spk_id` and whose
    /// ML-KEM key is `pq_id`: both ids of one generation, never mixed.
    pub fn find(&self, spk_id: u32, pq_id: u32) -> Option<&PrekeySecrets> {
        self.generations()
            .find(|g| g.has_ids(spk_id, pq_id))
            .map(|g| &g.secrets)
    }

    /// As [`find`](Self::find), mutable (a one-time key consumed).
    pub fn find_mut(&mut self, spk_id: u32, pq_id: u32) -> Option<&mut PrekeySecrets> {
        self.generations_mut()
            .find(|g| g.has_ids(spk_id, pq_id))
            .map(|g| &mut g.secrets)
    }

    /// The ML-KEM keys to try on a first packet: the current generation's,
    /// then the retired ones newest first, at most `MAX_KEM_KEYS`.
    pub fn kem_keys(&self) -> Vec<&PqDecapsulationKey> {
        self.generations()
            .take(MAX_KEM_KEYS)
            .map(|g| g.secrets.pq_dk())
            .collect()
    }

    /// The current generation's key packet, versioned and signed by `dev`.
    pub fn current_bundle(&self, dev: &DeviceKeys) -> VersionedBundle {
        VersionedBundle::sign(
            dev,
            self.current.secrets.bundle(dev, false),
            self.current.r#gen,
            self.current.issued_at,
        )
    }

    /// Rotates once if due at `now`: the current generation is retired at
    /// `now` and a new one, `gen + 1`, is issued at `now`. Due when the
    /// current one has no issue date (0), is at least `ROTATE_AFTER_SECS`
    /// old, or is dated more than `MAX_FUTURE_ISSUE_SECS` ahead (the clock
    /// went back after a jump forward: every retirement date in the future
    /// is then brought back to `now`, so that no date can freeze the
    /// rotation or the destruction). One rotation at most per call,
    /// however late. `true` when it rotated.
    pub fn rotate_if_due(&mut self, now: u64, rng: &mut impl CryptoRng) -> bool {
        let issued_at = self.current.issued_at;
        let clock_back = issued_at > now.saturating_add(MAX_FUTURE_ISSUE_SECS);
        let due =
            issued_at == 0 || now >= issued_at.saturating_add(ROTATE_AFTER_SECS) || clock_back;
        if !due {
            return false;
        }
        if clock_back {
            for (_, retired_at) in &mut self.retired {
                *retired_at = (*retired_at).min(now);
            }
        }
        let next = Generation::draw(rng, self.current.r#gen.saturating_add(1), now);
        let old = core::mem::replace(&mut self.current, next);
        self.retired.insert(0, (old, now));
        true
    }

    /// Destroys the retired generations retired `KEEP_RETIRED_SECS` ago or
    /// more, then the oldest beyond `MAX_RETIRED`, without any exception.
    /// Returns the number destroyed; after a destruction the caller
    /// truncates the write-ahead log (`Store::checkpoint_truncate`), outside
    /// the transaction.
    pub fn expire(&mut self, now: u64) -> u32 {
        let before = self.retired.len();
        self.retired
            .retain(|(_, retired_at)| now < retired_at.saturating_add(KEEP_RETIRED_SECS));
        // Newest first: the oldest are at the end.
        self.retired.truncate(MAX_RETIRED);
        u32::try_from(before - self.retired.len()).unwrap_or(u32::MAX)
    }
}

/// The ring as stored now, read in the caller's transaction.
pub fn load_ring(q: &impl Queries) -> Result<PrekeyRing> {
    q.get_meta::<PrekeyRing>(META_PREKEYS_V2)?
        .ok_or_else(|| CoreError::Store("key packets missing".into()))
}

/// Writes a new ring in a database that has none (identity creation,
/// device link). `Store` if one is already there.
pub fn create_ring(q: &impl Queries, ring: &PrekeyRing) -> Result<()> {
    if q.get_meta_raw(META_PREKEYS_V2)?.is_some() {
        return Err(CoreError::Store("key packets already exist".into()));
    }
    q.put_meta(META_PREKEYS_V2, ring)
}

/// The only way to change the stored ring: reads it in the caller's
/// transaction `q`, applies `f`, writes it back. Called in a transaction
/// that holds the write lock from the start (`Store::immediate_transaction`)
/// so that no other opening of the database writes it in between.
pub fn update_ring<T>(q: &impl Queries, f: impl FnOnce(&mut PrekeyRing) -> Result<T>) -> Result<T> {
    let mut ring = load_ring(q)?;
    let out = f(&mut ring)?;
    q.put_meta(META_PREKEYS_V2, &ring)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use ml_kem::KeyExport;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    const T: u64 = 1_800_000_000;
    const DAY: u64 = 86_400;

    fn ring_at(now: u64) -> (PrekeyRing, StdRng) {
        let mut rng = StdRng::seed_from_u64(7);
        (PrekeyRing::new(&mut rng, now), rng)
    }

    fn ek(k: &PqDecapsulationKey) -> Vec<u8> {
        k.encapsulation_key().to_bytes().to_vec()
    }

    fn ids(g: &Generation) -> (u32, u32) {
        (g.secrets.spk_id(), g.secrets.pq_id())
    }

    #[test]
    fn rotates_after_seven_days_only() {
        let (mut ring, mut rng) = ring_at(T);
        assert!(!ring.rotate_if_due(T, &mut rng));
        assert!(!ring.rotate_if_due(T + ROTATE_AFTER_SECS - 1, &mut rng));
        assert_eq!(ring.current().r#gen, 0);
        assert!(ring.retired().is_empty());
        assert!(ring.rotate_if_due(T + ROTATE_AFTER_SECS, &mut rng));
        assert_eq!(ring.current().r#gen, 1);
        assert_eq!(ring.current().issued_at, T + ROTATE_AFTER_SECS);
        assert_eq!(ring.retired().len(), 1);
        assert_eq!(ring.retired()[0].1, T + ROTATE_AFTER_SECS);
        // A generation without issue date rotates at once.
        let (mut ring, mut rng) = ring_at(0);
        assert!(ring.rotate_if_due(T, &mut rng));
        assert_eq!(ring.current().issued_at, T);
    }

    #[test]
    fn one_rotation_after_long_sleep() {
        let (mut ring, mut rng) = ring_at(T);
        let later = T + 90 * DAY;
        assert!(ring.rotate_if_due(later, &mut rng));
        assert!(!ring.rotate_if_due(later, &mut rng));
        assert_eq!(ring.current().r#gen, 1);
        assert_eq!(ring.current().issued_at, later);
        assert_eq!(ring.retired().len(), 1);
    }

    #[test]
    fn gen_increments_by_one() {
        let (mut ring, mut rng) = ring_at(T);
        let mut now = T;
        let mut seen = vec![ids(ring.current())];
        for expected in 1..=12u64 {
            now += ROTATE_AFTER_SECS * 3;
            assert!(ring.rotate_if_due(now, &mut rng));
            assert_eq!(ring.current().r#gen, expected);
            assert_eq!(ring.retired()[0].0.r#gen, expected - 1);
            seen.push(ids(ring.current()));
        }
        // Every generation draws new keys.
        let mut dedup = seen.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(dedup.len(), seen.len());
    }

    #[test]
    fn expire_after_thirty_days() {
        let (mut ring, mut rng) = ring_at(T);
        let r1 = T + ROTATE_AFTER_SECS;
        assert!(ring.rotate_if_due(r1, &mut rng));
        let r2 = r1 + ROTATE_AFTER_SECS;
        assert!(ring.rotate_if_due(r2, &mut rng));
        assert_eq!(ring.expire(r1 + KEEP_RETIRED_SECS - 1), 0);
        assert_eq!(ring.retired().len(), 2);
        // The generation retired at r1 goes at r1 + 30 days, not the other.
        assert_eq!(ring.expire(r1 + KEEP_RETIRED_SECS), 1);
        assert_eq!(ring.retired().len(), 1);
        assert_eq!(ring.retired()[0].1, r2);
        assert_eq!(ring.expire(r2 + KEEP_RETIRED_SECS), 1);
        assert!(ring.retired().is_empty());
        // The current generation is never destroyed.
        assert_eq!(ring.current().r#gen, 2);
        assert_eq!(ring.expire(u64::MAX), 0);
    }

    #[test]
    fn expire_cap_five_no_exception() {
        let (mut ring, mut rng) = ring_at(T);
        // Eight rotations within a few days (rotation is due at once for a
        // generation without date): all retired generations are young.
        for i in 0..8u64 {
            ring.current.issued_at = 0;
            assert!(ring.rotate_if_due(T + i, &mut rng));
        }
        assert_eq!(ring.retired().len(), 8);
        assert_eq!(ring.expire(T + 8), 3);
        let kept: Vec<u64> = ring.retired().iter().map(|(g, _)| g.r#gen).collect();
        assert_eq!(kept, vec![7, 6, 5, 4, 3]);
        assert_eq!(ring.expire(T + 8), 0);
    }

    #[test]
    fn clock_far_future_then_corrected_rotates_now() {
        // The clock jumped 400 days ahead: generations issued and retired
        // in that future.
        let far = T + 400 * DAY;
        let (mut ring, mut rng) = ring_at(far);
        assert!(ring.rotate_if_due(far + ROTATE_AFTER_SECS, &mut rng));
        assert_eq!(ring.current().issued_at, far + ROTATE_AFTER_SECS);
        // Back to the true time: within a day ahead, nothing happens.
        let (mut near, mut rng2) = ring_at(T + MAX_FUTURE_ISSUE_SECS);
        assert!(!near.rotate_if_due(T, &mut rng2));
        // Further ahead: rotation at once, every date brought back to now.
        assert!(ring.rotate_if_due(T, &mut rng));
        assert_eq!(ring.current().r#gen, 2);
        assert_eq!(ring.current().issued_at, T);
        assert!(ring.retired().iter().all(|(_, at)| *at == T));
        // Neither the rotation nor the destruction stays frozen.
        assert!(!ring.rotate_if_due(T + 1, &mut rng));
        assert!(ring.rotate_if_due(T + ROTATE_AFTER_SECS, &mut rng));
        assert_eq!(ring.expire(T + KEEP_RETIRED_SECS), 2);
        assert_eq!(ring.retired().len(), 1);
    }

    #[test]
    fn find_requires_same_generation() {
        let (mut ring, mut rng) = ring_at(T);
        let (spk0, pq0) = ids(ring.current());
        assert!(ring.rotate_if_due(T + ROTATE_AFTER_SECS, &mut rng));
        let (spk1, pq1) = ids(ring.current());
        assert_eq!(
            ring.find(spk1, pq1).map(|s| (s.spk_id(), s.pq_id())),
            Some((spk1, pq1))
        );
        assert_eq!(
            ring.find(spk0, pq0).map(|s| (s.spk_id(), s.pq_id())),
            Some((spk0, pq0))
        );
        assert!(ring.find(spk1, pq0).is_none());
        assert!(ring.find(spk0, pq1).is_none());
        assert!(ring.find_mut(spk1, pq0).is_none());
        assert_eq!(
            ring.find_mut(spk0, pq0).map(|s| (s.spk_id(), s.pq_id())),
            Some((spk0, pq0))
        );
        // Gone once destroyed.
        ring.expire(T + ROTATE_AFTER_SECS + KEEP_RETIRED_SECS);
        assert!(ring.find(spk0, pq0).is_none());
    }

    #[test]
    fn kem_keys_order_and_cap() {
        let (mut ring, mut rng) = ring_at(T);
        let mut eks = vec![ek(ring.current().secrets.pq_dk())];
        for i in 1..=7u64 {
            assert!(ring.rotate_if_due(T + i * ROTATE_AFTER_SECS, &mut rng));
            eks.push(ek(ring.current().secrets.pq_dk()));
        }
        // Current (generation 7), then 6, 5, … : six keys at most.
        let got: Vec<Vec<u8>> = ring.kem_keys().into_iter().map(ek).collect();
        let want: Vec<Vec<u8>> = eks.iter().rev().take(MAX_KEM_KEYS).cloned().collect();
        assert_eq!(got.len(), 6);
        assert_eq!(got, want);
        let (fresh, _) = ring_at(T);
        assert_eq!(fresh.kem_keys().len(), 1);
    }

    #[test]
    fn current_bundle_is_the_current_generation() {
        let (mut ring, mut rng) = ring_at(T);
        let dev = DeviceKeys::generate(&mut rng);
        assert!(ring.rotate_if_due(T + ROTATE_AFTER_SECS, &mut rng));
        let vb = ring.current_bundle(&dev);
        vb.verify().unwrap();
        assert_eq!((vb.r#gen, vb.issued_at), (1, T + ROTATE_AFTER_SECS));
        assert_eq!((vb.bundle.spk_id, vb.bundle.pq_id), ids(ring.current()));
        assert_eq!(vb.bundle.opk, None);
    }

    #[test]
    fn ring_stored_roundtrip_and_single_creation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db"), &[3; 32]).unwrap();
        assert!(matches!(load_ring(&store), Err(CoreError::Store(_))));
        let (mut ring, mut rng) = ring_at(T);
        assert!(ring.rotate_if_due(T + ROTATE_AFTER_SECS, &mut rng));
        create_ring(&store, &ring).unwrap();
        assert!(create_ring(&store, &ring).is_err());
        let back = load_ring(&store).unwrap();
        assert_eq!(back.current().r#gen, 1);
        assert_eq!(ids(back.current()), ids(ring.current()));
        assert_eq!(back.retired().len(), 1);
        assert_eq!(back.retired()[0].1, T + ROTATE_AFTER_SECS);
        assert_eq!(ids(&back.retired()[0].0), ids(&ring.retired()[0].0));
        // `update_ring` writes what `f` changed, nothing when `f` fails.
        let rotated = update_ring(&store, |r| {
            Ok(r.rotate_if_due(T + 3 * ROTATE_AFTER_SECS, &mut rng))
        })
        .unwrap();
        assert!(rotated);
        assert_eq!(load_ring(&store).unwrap().current().r#gen, 2);
        let failed: Result<()> = update_ring(&store, |r| {
            r.rotate_if_due(T + 9 * ROTATE_AFTER_SECS, &mut rng);
            Err(CoreError::Crypto)
        });
        assert!(failed.is_err());
        assert_eq!(load_ring(&store).unwrap().current().r#gen, 2);
    }

    /// The secret bytes of `g` as stored: its signed X25519 key and the
    /// seed of its ML-KEM key.
    fn secret_parts(g: &Generation) -> [Vec<u8>; 2] {
        [
            g.secrets.spk().to_bytes().to_vec(),
            g.secrets.pq_dk().to_seed().unwrap().to_vec(),
        ]
    }

    fn holds(bytes: &[u8], part: &[u8]) -> bool {
        bytes.windows(part.len()).any(|w| w == part)
    }

    struct Destroyed {
        gen0: [Vec<u8>; 2],
        current: [Vec<u8>; 2],
        before: Vec<u8>,
        after: Vec<u8>,
    }

    /// An unencrypted store at `path` (`secure_delete` as given) whose
    /// generation 0 is rotated out, then destroyed as a maintenance after a
    /// long absence does it (a rotation and `expire` in one write).
    /// Returns generation 0's secrets, the current generation's, and the
    /// raw file before the destruction and after the store is closed.
    fn destroy_gen0(path: &std::path::Path, secure_delete: bool) -> Destroyed {
        let mut store = Store::open_unencrypted(path).unwrap();
        if !secure_delete {
            store
                .conn()
                .execute_batch("PRAGMA secure_delete = OFF;")
                .unwrap();
        }
        let (ring, mut rng) = ring_at(T);
        let gen0 = secret_parts(ring.current());
        create_ring(&store, &ring).unwrap();
        // A row written after it: the ring, growing, is not rewritten in
        // place, and its old copy is freed.
        store.put_meta("after", &[1u8; 64].to_vec()).unwrap();
        let r1 = T + ROTATE_AFTER_SECS;
        store
            .immediate_transaction(|tx| update_ring(tx, |r| Ok(r.rotate_if_due(r1, &mut rng))))
            .unwrap();
        let before = std::fs::read(path).unwrap();
        let late = r1 + KEEP_RETIRED_SECS;
        let destroyed = store
            .immediate_transaction(|tx| {
                update_ring(tx, |r| {
                    assert!(r.rotate_if_due(late, &mut rng));
                    Ok(r.expire(late))
                })
            })
            .unwrap();
        assert_eq!(destroyed, 1);
        store.checkpoint_truncate().unwrap();
        let current = secret_parts(load_ring(&store).unwrap().current());
        drop(store);
        let mut journal = path.as_os_str().to_owned();
        journal.push("-journal");
        assert!(
            !std::path::Path::new(&journal).exists(),
            "no rollback journal left"
        );
        Destroyed {
            gen0,
            current,
            before,
            after: std::fs::read(path).unwrap(),
        }
    }

    /// A destroyed generation leaves its secrets in no page of the
    /// database, free pages included, and no rollback journal behind.
    /// Read through an unencrypted test store (`Store::open_unencrypted`:
    /// the production opening with `secure_delete`, only the key step left
    /// out; the bundled SQLCipher has no `sqlite_dbpage`), whose raw file is
    /// every page in clear. Positive controls: the secrets are there before,
    /// the current ones after; with `secure_delete = OFF` a freed copy
    /// still holds them, which shows the scan sees freed pages.
    #[test]
    fn destroyed_generation_absent_from_decrypted_pages() {
        let dir = tempfile::tempdir().unwrap();
        let d = destroy_gen0(&dir.path().join("plain.sqlite"), true);
        assert!(
            d.gen0.iter().all(|p| holds(&d.before, p)),
            "positive control"
        );
        assert!(
            d.current.iter().all(|p| holds(&d.after, p)),
            "the scan sees the ring"
        );
        assert!(
            !d.gen0.iter().any(|p| holds(&d.after, p)),
            "destroyed secret left in the pages"
        );
        let c = destroy_gen0(&dir.path().join("control.sqlite"), false);
        assert!(
            c.gen0.iter().all(|p| holds(&c.after, p)),
            "without secure_delete the freed copy keeps the secrets"
        );
    }
}
