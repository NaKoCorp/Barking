//! Issuance (spec §8.3): opens a sealed request, checks it from the
//! cheapest to the most expensive check (day, exclusion, quota, certificate
//! and signature, stamp), signs the blinded tokens with the day's key and
//! seals the answer to the request's reply key.
//!
//! The quota is counted in memory per hash of the root key, 32 batches a
//! day, in a table bounded to `MAX_ROOTS` that refuses when full and is
//! forgotten with the day: a restart loses only the day's counters. Nothing
//! here logs.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use barking_core::admission::{GateKey, IssueAnswer, IssueRefusal, IssueRequest};
use barking_proto::GateDayKey;
use barking_proto::admission::day_of;

use crate::keys::DayKeys;
use crate::seeds::Seeds;

/// Batches per root identity and day (spec §8.3: 4 096 packets).
pub const QUOTA_BATCHES: u8 = 32;
/// Roots the quota table holds in a day; beyond, new roots get `Busy`.
pub const MAX_ROOTS: usize = 200_000;

#[derive(Default)]
struct Quota {
    day: u32,
    counts: HashMap<[u8; 32], u8>,
}

impl Quota {
    fn at(&mut self, day: u32) -> &mut HashMap<[u8; 32], u8> {
        if self.day != day {
            self.day = day;
            self.counts = HashMap::new();
        }
        &mut self.counts
    }

    /// `Ok(())` if `root` may have one more batch on `day`.
    fn check(&mut self, day: u32, root: &[u8; 32]) -> Result<(), IssueRefusal> {
        let counts = self.at(day);
        match counts.get(root) {
            Some(n) if *n >= QUOTA_BATCHES => Err(IssueRefusal::Quota),
            None if counts.len() >= MAX_ROOTS => Err(IssueRefusal::Busy),
            _ => Ok(()),
        }
    }

    fn take(&mut self, day: u32, root: [u8; 32]) -> Result<(), IssueRefusal> {
        self.check(day, &root)?;
        *self.at(day).entry(root).or_insert(0) += 1;
        Ok(())
    }
}

/// Counts for the periodic report: totals only.
#[derive(Default)]
pub struct Stats {
    pub issued: AtomicU64,
    pub refused: AtomicU64,
    pub unreadable: AtomicU64,
}

/// The gate's state.
pub struct Issuer {
    seal: GateKey,
    keys: Mutex<DayKeys>,
    quota: Mutex<Quota>,
    exclusions: RwLock<Arc<HashSet<[u8; 32]>>>,
    pub stats: Stats,
}

impl Issuer {
    /// With the seal key `seal` and the day keys of `data/days` and
    /// `data/seeds` (slid to the day of `now`, `ahead` days held).
    pub fn new(seal: GateKey, data: &Path, now: u64, ahead: u32) -> std::io::Result<Issuer> {
        let seeds = Seeds::open(&data.join("seeds"))?;
        Ok(Issuer {
            seal,
            keys: Mutex::new(DayKeys::open(
                &data.join("days"),
                seeds,
                day_of(now),
                ahead,
            )?),
            quota: Mutex::new(Quota::default()),
            exclusions: RwLock::new(Arc::new(HashSet::new())),
            stats: Stats::default(),
        })
    }

    /// The seal key's public half (the bulletin's `seal`).
    pub fn seal_public(&self) -> &[u8; barking_core::moderation::PUBLIC_KEY_LEN] {
        self.seal.public()
    }

    /// Replaces the exclusions (from a verified bulletin).
    pub fn set_exclusions(&self, entries: impl IntoIterator<Item = [u8; 32]>) {
        *self
            .exclusions
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(entries.into_iter().collect());
    }

    /// Slides the day keys to the day of `now`. The keys are derived
    /// without the lock (RSA generation takes a while), so that issuance
    /// goes on meanwhile; blocking, run it off the async workers.
    ///
    /// Must not run concurrently with itself: two interleaved slides would
    /// derive the same keys twice, and one planned for an earlier day could
    /// hold again days the other dropped. Its only caller is `refresh_loop`,
    /// which awaits each slide before the next.
    pub fn slide(&self, now: u64) -> std::io::Result<usize> {
        let lock = || self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        let plan = lock().plan(day_of(now));
        let derived = plan.run();
        lock().apply(derived)
    }

    /// The public day keys (`Response::GateKeys`).
    pub fn public_keys(&self) -> Vec<GateDayKey> {
        self.keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .public()
    }

    /// The sealed answer to the sealed request `sealed` at `now`; `None` if
    /// the request does not open (no reply key to answer under).
    pub fn answer(&self, sealed: &[u8], now: u64) -> Option<Vec<u8>> {
        let Ok(req) = self.seal.open(sealed) else {
            self.stats.unreadable.fetch_add(1, Relaxed);
            return None;
        };
        let answer = self.decide(&req, now);
        match answer {
            IssueAnswer::Signed(_) => self.stats.issued.fetch_add(1, Relaxed),
            IssueAnswer::Refused(_) => self.stats.refused.fetch_add(1, Relaxed),
        };
        Some(answer.seal(&req.reply_key))
    }

    fn decide(&self, req: &IssueRequest, now: u64) -> IssueAnswer {
        match self.check_and_sign(req, now) {
            Ok(sigs) => IssueAnswer::Signed(sigs),
            Err(r) => IssueAnswer::Refused(r),
        }
    }

    fn check_and_sign(&self, req: &IssueRequest, now: u64) -> Result<Vec<u8>, IssueRefusal> {
        let today = day_of(now);
        // 1. Day: today or tomorrow, with a key.
        if req.day != today && req.day != today.saturating_add(1) {
            return Err(IssueRefusal::WrongDay);
        }
        let secret = self
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .secret(req.day)
            .cloned()
            .ok_or(IssueRefusal::WrongDay)?;
        // 2. Exclusion.
        let excluded = self
            .exclusions
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&req.exclusion_entry());
        if excluded {
            return Err(IssueRefusal::Excluded);
        }
        // 3. Quota, counted on the day of issuance.
        let root = req.quota_key();
        self.quota
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .check(today, &root)?;
        // 4. Certificate and signature, 5. stamp.
        req.verify_signature()
            .map_err(|_| IssueRefusal::BadSignature)?;
        if !req.stamp_ok() {
            return Err(IssueRefusal::BadStamp);
        }
        self.quota
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(today, root)?;
        // Each signature is checked against the public key before it is
        // returned (`DaySecret::sign`).
        let mut out = Vec::with_capacity(req.blinded.len());
        for blinded in req.blinded_tokens() {
            let sig = secret.sign(blinded).map_err(|_| IssueRefusal::Malformed)?;
            out.extend_from_slice(&sig);
        }
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use barking_core::identity::{DeviceCertificate, DeviceKeys, RootIdentity};
    use barking_proto::admission::{DayKey, blind};
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    pub const NOW: u64 = 1_800_000_000;

    pub struct Who {
        pub root: RootIdentity,
        pub device: DeviceKeys,
        pub cert: DeviceCertificate,
        pub stamp: u64,
    }

    pub fn who(seed: u64) -> Who {
        barking_core::stamp::use_light_params();
        let mut rng = StdRng::seed_from_u64(seed);
        let (root, _) = RootIdentity::generate(&mut rng);
        let device = DeviceKeys::generate(&mut rng);
        let cert = DeviceCertificate::issue(&root, &device, "phone", 1).unwrap();
        let stamp = barking_core::stamp::search(&root.public(), 0, None)
            .found
            .unwrap();
        Who {
            root,
            device,
            cert,
            stamp,
        }
    }

    pub fn issuer(dir: &Path) -> Issuer {
        let seal = GateKey::from_secret(&[8; 32]);
        let seeds = dir.join("seeds");
        if !seeds.exists() {
            Seeds::create(&seeds, day_of(NOW), &mut rand::rng()).unwrap();
        }
        Issuer::new(seal, dir, NOW, 2).unwrap()
    }

    fn day_key(issuer: &Issuer, day: u32) -> DayKey {
        let k = issuer
            .public_keys()
            .into_iter()
            .find(|k| k.day == day)
            .unwrap();
        DayKey::from_modulus(day, &k.n).unwrap()
    }

    /// A sealed request of `w` for `n` tokens of `day`, and its reply key.
    pub fn request(
        issuer: &Issuer,
        w: &Who,
        day: u32,
        n: usize,
        stamp: u64,
    ) -> (Vec<u8>, [u8; 32]) {
        request_by(issuer, &w.cert, &w.device, day, n, stamp)
    }

    fn request_by(
        issuer: &Issuer,
        cert: &DeviceCertificate,
        device: &DeviceKeys,
        day: u32,
        n: usize,
        stamp: u64,
    ) -> (Vec<u8>, [u8; 32]) {
        let key = day_key(issuer, day.clamp(day_of(NOW), day_of(NOW) + 1));
        let mut blinded = Vec::new();
        for _ in 0..n {
            blinded.extend_from_slice(&blind(&key, &mut rand::rng()).unwrap().1);
        }
        let mut rng = StdRng::seed_from_u64(n as u64);
        let req = IssueRequest::sign(cert, device, stamp, day, blinded, &mut rng).unwrap();
        (
            req.seal(issuer.seal_public(), &mut rng).unwrap(),
            req.reply_key,
        )
    }

    fn ask(issuer: &Issuer, sealed: &[u8], reply: &[u8; 32], now: u64) -> IssueAnswer {
        IssueAnswer::open(reply, &issuer.answer(sealed, now).unwrap()).unwrap()
    }

    #[test]
    fn a_valid_request_gets_signatures_that_finalize() {
        let dir = tempfile::tempdir().unwrap();
        let g = issuer(dir.path());
        let w = who(1);
        let today = day_of(NOW);
        let key = day_key(&g, today);
        let (pending, blinded) = blind(&key, &mut rand::rng()).unwrap();
        let mut rng = StdRng::seed_from_u64(9);
        let req = IssueRequest::sign(
            &w.cert,
            &w.device,
            w.stamp,
            today,
            blinded.to_vec(),
            &mut rng,
        )
        .unwrap();
        let sealed = req.seal(g.seal_public(), &mut rng).unwrap();
        let IssueAnswer::Signed(sigs) = ask(&g, &sealed, &req.reply_key, NOW) else {
            panic!("refused");
        };
        let token = pending.finalize(&key, &sigs).unwrap();
        let hash = [5; 32];
        barking_proto::admission::verify_proof(&key, &token.prove(&hash), &hash).unwrap();
    }

    #[test]
    fn each_refusal_has_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        let g = issuer(dir.path());
        let w = who(2);
        let today = day_of(NOW);
        // Unreadable: no answer at all.
        assert_eq!(g.answer(b"garbage", NOW), None);
        // Wrong day: yesterday, the day after tomorrow.
        for day in [today - 1, today + 2] {
            let (s, r) = request(&g, &w, day, 1, w.stamp);
            assert_eq!(
                ask(&g, &s, &r, NOW),
                IssueAnswer::Refused(IssueRefusal::WrongDay)
            );
        }
        // Bad stamp.
        let (s, r) = request(&g, &w, today, 1, w.stamp.wrapping_add(1));
        assert_eq!(
            ask(&g, &s, &r, NOW),
            IssueAnswer::Refused(IssueRefusal::BadStamp)
        );
        // Bad signature: a device that is not the certificate's.
        let other = who(3);
        let mut rng = StdRng::seed_from_u64(4);
        let key = day_key(&g, today);
        let req = IssueRequest::sign(
            &w.cert,
            &other.device,
            w.stamp,
            today,
            blind(&key, &mut rand::rng()).unwrap().1.to_vec(),
            &mut rng,
        )
        .unwrap();
        let s = req.seal(g.seal_public(), &mut rng).unwrap();
        assert_eq!(
            ask(&g, &s, &req.reply_key, NOW),
            IssueAnswer::Refused(IssueRefusal::BadSignature)
        );
        // Excluded.
        g.set_exclusions([barking_core::moderation::exclusion_entry(
            &w.root.public().fingerprint(),
        )]);
        let (s, r) = request(&g, &w, today, 1, w.stamp);
        assert_eq!(
            ask(&g, &s, &r, NOW),
            IssueAnswer::Refused(IssueRefusal::Excluded)
        );
        g.set_exclusions([]);
        // Quota: 32 batches, then refused; tomorrow's tokens count on today.
        for i in 0..QUOTA_BATCHES {
            let day = if i % 2 == 0 { today } else { today + 1 };
            let (s, r) = request(&g, &w, day, 1, w.stamp);
            assert!(
                matches!(ask(&g, &s, &r, NOW), IssueAnswer::Signed(_)),
                "{i}"
            );
        }
        let (s, r) = request(&g, &w, today, 1, w.stamp);
        assert_eq!(
            ask(&g, &s, &r, NOW),
            IssueAnswer::Refused(IssueRefusal::Quota)
        );
        // Another device of the same root shares the quota.
        let mut rng = StdRng::seed_from_u64(5);
        let second = DeviceKeys::generate(&mut rng);
        let cert = DeviceCertificate::issue(&w.root, &second, "tablet", 2).unwrap();
        let (s, r) = request_by(&g, &cert, &second, today, 1, w.stamp);
        assert_eq!(
            ask(&g, &s, &r, NOW),
            IssueAnswer::Refused(IssueRefusal::Quota)
        );
        // The next day the count starts again.
        let tomorrow = NOW + 86_400;
        g.slide(tomorrow).unwrap();
        let (s, r) = request(&g, &w, today + 1, 1, w.stamp);
        assert!(matches!(ask(&g, &s, &r, tomorrow), IssueAnswer::Signed(_)));
    }

    #[test]
    fn the_quota_table_refuses_new_roots_when_full() {
        let mut q = Quota::default();
        for i in 0..MAX_ROOTS {
            let mut root = [0u8; 32];
            root[..8].copy_from_slice(&(i as u64).to_le_bytes());
            q.take(1, root).unwrap();
        }
        assert_eq!(q.take(1, [0xff; 32]), Err(IssueRefusal::Busy));
        // A root already counted still gets its batches.
        assert_eq!(q.take(1, [0; 32]), Ok(()));
        // A new day empties it.
        assert_eq!(q.take(2, [0xff; 32]), Ok(()));
    }

    #[test]
    fn a_restart_loses_only_the_counters() {
        let dir = tempfile::tempdir().unwrap();
        let w = who(6);
        let today = day_of(NOW);
        let keys_before;
        {
            let g = issuer(dir.path());
            keys_before = g.public_keys();
            for _ in 0..QUOTA_BATCHES {
                let (s, r) = request(&g, &w, today, 1, w.stamp);
                assert!(matches!(ask(&g, &s, &r, NOW), IssueAnswer::Signed(_)));
            }
            let (s, r) = request(&g, &w, today, 1, w.stamp);
            assert_eq!(
                ask(&g, &s, &r, NOW),
                IssueAnswer::Refused(IssueRefusal::Quota)
            );
        }
        let g = issuer(dir.path());
        assert_eq!(g.public_keys(), keys_before);
        let (s, r) = request(&g, &w, today, 1, w.stamp);
        assert!(matches!(ask(&g, &s, &r, NOW), IssueAnswer::Signed(_)));
    }
}
