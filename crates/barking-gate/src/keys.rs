//! The gate's day keys (spec §8.5): one RSA-2048 pair per UTC day, held
//! `AHEAD` days ahead, the past `KEEP_PAST` days kept so that the site can
//! still publish their public halves (copies whose token is that old),
//! older ones deleted. A key is read from `days/<day>.der` (PKCS#8) when
//! that file exists at startup, else derived from the day's seed (`seeds`);
//! derived keys are never written. Each slide re-reads the seeds folder and
//! re-derives a day whose seed changed, so the keys held depend only on the
//! `days/` files read at startup, the seeds and the day.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use barking_proto::GateDayKey;
use barking_proto::admission::{AdmissionError, DaySecret};
use zeroize::Zeroizing;

use crate::seeds::{Fingerprint, Seeds};

/// Days the gate holds a key for, today included (spec §8.5: 14 ahead).
pub const AHEAD: u32 = 14;
/// Past days whose keys stay listed (spec §8.5: copies up to 8 days old).
pub const KEEP_PAST: u32 = 8;

/// Where a held key comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// A `days/` file read at startup: kept whatever the seeds say.
    Disk,
    /// Derived from the seed starting on day `start`, whose content has
    /// the fingerprint `fp` (a seed rewritten under the same start day is
    /// another seed).
    Seed { start: u32, fp: Fingerprint },
}

struct Held {
    secret: DaySecret,
    origin: Origin,
}

/// The day keys: those of `dir` read at startup, the others derived from
/// the seeds and held in memory only.
pub struct DayKeys {
    dir: PathBuf,
    seeds: Seeds,
    ahead: u32,
    held: BTreeMap<u32, Held>,
}

/// The work of a slide that needs no lock: the keys to derive, each with a
/// copy of its seed (`DayKeys::plan`, `Plan::run`, `DayKeys::apply`).
pub struct Plan {
    today: u32,
    jobs: Vec<(u32, Origin, Zeroizing<[u8; 32]>)>,
    missing: Option<u32>,
    err: Option<io::Error>,
}

/// A `Plan` run: the derived keys, to hand to `DayKeys::apply`.
pub struct Derived {
    today: u32,
    keys: Vec<(u32, Origin, Result<DaySecret, AdmissionError>)>,
    missing: Option<u32>,
    err: Option<io::Error>,
}

impl Plan {
    /// Derives the planned keys (RSA generation: slow, run it unlocked).
    pub fn run(self) -> Derived {
        let keys = self
            .jobs
            .into_iter()
            .map(|(day, origin, seed)| (day, origin, DaySecret::derive(day, &seed)))
            .collect();
        Derived {
            today: self.today,
            keys,
            missing: self.missing,
            err: self.err,
        }
    }
}

/// The outcome of `DayKeys::hold`: keys held, the first day of `today ..
/// today + ahead` with neither a key nor a seed, the first other error.
struct Slid {
    count: usize,
    missing: Option<u32>,
    err: Option<io::Error>,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

fn no_seed(day: u32) -> io::Error {
    invalid(&format!("no key seed for day {day}"))
}

impl DayKeys {
    /// Loads the keys in `dir` (created if missing), then slides the window
    /// to `today`, holding `ahead` days from today on. A day of `today ..
    /// today + ahead` left without a key is an error; any other error of
    /// the slide (a cleanup) is logged at ERROR, as at runtime.
    pub fn open(dir: &Path, seeds: Seeds, today: u32, ahead: u32) -> io::Result<DayKeys> {
        fs::create_dir_all(dir)?;
        let mut held = BTreeMap::new();
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let Some(day) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".der"))
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            let der = Zeroizing::new(fs::read(&path)?);
            let secret = DaySecret::from_der(day, &der).map_err(|_| invalid("bad day key file"))?;
            held.insert(
                day,
                Held {
                    secret,
                    origin: Origin::Disk,
                },
            );
        }
        let mut keys = DayKeys {
            dir: dir.to_owned(),
            seeds,
            ahead,
            held,
        };
        let plan = keys.plan(today);
        let slid = keys.hold(plan.run());
        if let Some(day) = slid.missing {
            return Err(no_seed(day));
        }
        if let Some(day) = (today..today.saturating_add(ahead)).find(|d| !keys.held.contains_key(d))
        {
            return Err(invalid(&format!("no key for day {day}")));
        }
        // Only a missing key is fatal: a cleanup error is logged as at
        // runtime (`refresh_loop`), and the gate serves.
        if let Some(e) = slid.err {
            tracing::error!("day keys not derived: {e}");
        }
        Ok(keys)
    }

    /// `plan`, `Plan::run` and `apply` in one go (startup and tests).
    pub fn slide(&mut self, today: u32) -> io::Result<usize> {
        let plan = self.plan(today);
        self.apply(plan.run())
    }

    /// The first half of a slide to `today`, quick enough to run under a
    /// lock. Deletes the keys older than `today - KEEP_PAST` (and their
    /// files), re-reads the seeds and deletes those no day from there on can
    /// use (`Seeds::prune`). Then plans the keys of `today - KEEP_PAST ..
    /// today + ahead` to derive: every day not held, and every derived day
    /// whose seed is no longer the one it came from (another start day, or
    /// the same start day with another content). A derived day left
    /// without a seed is dropped. Errors (a cleanup, a seeds folder that
    /// cannot be read: the seeds held are kept) do not stop the rest; they
    /// are returned by `apply`.
    pub fn plan(&mut self, today: u32) -> Plan {
        let mut err = None;
        let oldest = today.saturating_sub(KEEP_PAST);
        let stale: Vec<u32> = self.held.range(..oldest).map(|(d, _)| *d).collect();
        for day in stale {
            self.held.remove(&day);
            match fs::remove_file(self.path(day)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    err.get_or_insert(e);
                }
                _ => {}
            }
        }
        if let Err(e) = self.seeds.refresh() {
            err.get_or_insert(e);
        }
        if let Err(e) = self.seeds.prune(today) {
            err.get_or_insert(e);
        }
        let mut jobs = Vec::new();
        let mut missing = None;
        for day in oldest..today.saturating_add(self.ahead) {
            let origin = self.held.get(&day).map(|h| h.origin);
            if origin == Some(Origin::Disk) {
                continue;
            }
            match self.seeds.entry_for(day) {
                Some((start, fp, _)) if origin == Some(Origin::Seed { start, fp }) => {}
                Some((start, fp, seed)) => {
                    jobs.push((day, Origin::Seed { start, fp }, Zeroizing::new(*seed)));
                }
                None => {
                    self.held.remove(&day);
                    if day >= today {
                        missing.get_or_insert(day);
                    }
                }
            }
        }
        Plan {
            today,
            jobs,
            missing,
            err,
        }
    }

    /// The second half of a slide: holds the keys of `derived` whose seed
    /// (start day and fingerprint) is still the current one for their day (a
    /// slide planned since may have read other seeds) and returns their
    /// number. Errors, in order: a day of
    /// `today .. today + ahead` with neither a key nor a seed, then the first
    /// other error of the slide.
    pub fn apply(&mut self, derived: Derived) -> io::Result<usize> {
        match self.hold(derived) {
            Slid {
                missing: Some(day), ..
            } => Err(no_seed(day)),
            Slid { err: Some(e), .. } => Err(e),
            Slid { count, .. } => Ok(count),
        }
    }

    /// `apply`, with its outcomes apart.
    fn hold(&mut self, derived: Derived) -> Slid {
        let Derived {
            today,
            keys,
            missing,
            mut err,
        } = derived;
        let oldest = today.saturating_sub(KEEP_PAST);
        let mut count = 0;
        for (day, from, secret) in keys {
            let current = self
                .seeds
                .entry_for(day)
                .map(|(start, fp, _)| Origin::Seed { start, fp });
            let held = self.held.get(&day).map(|h| h.origin);
            if day < oldest
                || current != Some(from)
                || held == Some(Origin::Disk)
                || held == Some(from)
            {
                continue;
            }
            match secret {
                Ok(secret) => {
                    self.held.insert(
                        day,
                        Held {
                            secret,
                            origin: from,
                        },
                    );
                    count += 1;
                }
                Err(_) => {
                    err.get_or_insert_with(|| invalid("key derivation failed"));
                }
            }
        }
        Slid {
            count,
            missing,
            err,
        }
    }

    fn path(&self, day: u32) -> PathBuf {
        self.dir.join(format!("{day}.der"))
    }

    /// The private key of `day`, if held.
    pub fn secret(&self, day: u32) -> Option<&DaySecret> {
        self.held.get(&day).map(|h| &h.secret)
    }

    /// The public halves, sorted by day (`Response::GateKeys`).
    pub fn public(&self) -> Vec<GateDayKey> {
        self.held
            .values()
            .filter_map(|h| h.secret.public().ok())
            .map(|k| GateDayKey {
                day: k.day,
                n: k.modulus(),
            })
            .collect()
    }
}

/// Writes `data` to `tmp` as a new 0600 file, synced.
fn write_new(tmp: &Path, data: &[u8]) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(tmp)
        .and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all()))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Writes `data` to `path` as 0600 through a temporary file, then renames
/// it: the file never exists half written.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = with_suffix(path, ".tmp");
    let _ = fs::remove_file(&tmp);
    let res = write_new(&tmp, data).and_then(|()| fs::rename(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// `write_private` for a file that must not exist yet: the temporary file
/// `<path>.<pid>.tmp` is linked into place, which fails with
/// `AlreadyExists` if `path` appeared meanwhile, instead of being renamed
/// over it. On a filesystem without hard links, `path` is created directly
/// (exclusively, 0600): a crash may then leave it half written, and the
/// reader refuses it. A temporary file left by a crash is removed by
/// `Seeds::open`.
pub fn create_private(path: &Path, data: &[u8]) -> io::Result<()> {
    create_private_with(path, data, |a, b| fs::hard_link(a, b))
}

fn create_private_with(
    path: &Path,
    data: &[u8],
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let tmp = with_suffix(path, &format!(".{}.tmp", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let res = write_new(&tmp, data).and_then(|()| match link(&tmp, path) {
        // No hard links here (`EOPNOTSUPP`, or `EPERM` on FAT and the
        // like): the directory is writable, since `tmp` was written.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied
            ) =>
        {
            let _ = fs::remove_file(&tmp);
            create_in_place(path, data)
        }
        other => other,
    });
    let _ = fs::remove_file(&tmp);
    res
}

/// Creates `path` (0600, `AlreadyExists` if it exists) and writes `data`;
/// a file left half written by a failed write is removed.
fn create_in_place(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let res = file.write_all(data).and_then(|()| file.sync_all());
    if res.is_err() {
        let _ = fs::remove_file(path);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::seeds::Seeds;

    fn seeds_with(dir: &Path, starts: &[u32]) -> Seeds {
        for start in starts {
            Seeds::create(dir, *start, &mut rand::rng()).unwrap();
        }
        Seeds::open(dir).unwrap()
    }

    fn days(k: &DayKeys) -> Vec<u32> {
        k.public().iter().map(|k| k.day).collect()
    }

    #[test]
    fn create_private_falls_back_when_hard_links_are_unsupported() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("100.key");
        let no_link = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::Unsupported));
        create_private_with(&path, b"first", no_link).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let err = create_private_with(&path, b"second", no_link).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no temporary file"
        );
    }

    #[test]
    fn the_window_slides_with_seeds_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let days_dir = dir.path().join("days");
        let seeds = seeds_with(&dir.path().join("seeds"), &[100]);
        let mut keys = DayKeys::open(&days_dir, seeds, 100, 3).unwrap();
        assert_eq!(days(&keys), vec![100, 101, 102]);
        let before = keys.public();
        assert_eq!(keys.slide(101).unwrap(), 1);
        assert_eq!(days(&keys), vec![100, 101, 102, 103]);
        assert_eq!(keys.public()[..3], before[..]);
        keys.slide(111).unwrap();
        let held = days(&keys);
        assert_eq!(held.first(), Some(&(111 - KEEP_PAST)));
        assert!((111..114).all(|d| held.contains(&d)));
        assert_eq!(fs::read_dir(&days_dir).unwrap().count(), 0);
    }

    #[test]
    fn a_restarted_gate_serves_the_keys_of_the_gate_that_slid() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100, 102]);
        let mut slid = DayKeys::open(&dir.path().join("days"), seeds, 100, 3).unwrap();
        slid.slide(111).unwrap();
        let reopened = Seeds::open(&seeds_dir).unwrap();
        let restarted = DayKeys::open(&dir.path().join("days2"), reopened, 111, 3).unwrap();
        assert_eq!(days(&restarted), (111 - KEEP_PAST..114).collect::<Vec<_>>());
        assert_eq!(slid.public(), restarted.public());
    }

    #[test]
    fn a_seed_added_while_running_is_read_at_the_next_slide() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 3).unwrap();
        Seeds::create(&seeds_dir, 105, &mut rand::rng()).unwrap();
        // Day 105 enters the window at today = 103 (103 .. 106).
        keys.slide(103).unwrap();
        let new_seed = *Seeds::open(&seeds_dir).unwrap().seed_for(105).unwrap();
        let expected = DaySecret::derive(105, &new_seed).unwrap().public().unwrap();
        let got = keys.secret(105).unwrap().public().unwrap();
        assert_eq!(got.modulus(), expected.modulus());
    }

    fn modulus_of(k: &DayKeys, day: u32) -> Vec<u8> {
        k.secret(day).unwrap().public().unwrap().modulus()
    }

    fn derived_modulus(seeds_dir: &Path, day: u32) -> Vec<u8> {
        let seed = *Seeds::open(seeds_dir).unwrap().seed_for(day).unwrap();
        DaySecret::derive(day, &seed)
            .unwrap()
            .public()
            .unwrap()
            .modulus()
    }

    #[test]
    fn a_seed_copied_in_for_a_day_already_held_re_derives_it() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 6).unwrap();
        let before: Vec<Vec<u8>> = (100..106).map(|d| modulus_of(&keys, d)).collect();
        // Day 104 is already held, from seed 100; a seed for it arrives.
        Seeds::create(&seeds_dir, 104, &mut rand::rng()).unwrap();
        keys.slide(100).unwrap();
        for day in 100..106 {
            assert_eq!(
                modulus_of(&keys, day),
                derived_modulus(&seeds_dir, day),
                "{day}"
            );
        }
        assert_eq!(modulus_of(&keys, 103), before[3]);
        assert_ne!(modulus_of(&keys, 104), before[4]);
        // The seed deleted again: back to the keys of seed 100.
        fs::remove_file(seeds_dir.join("104.key")).unwrap();
        keys.slide(100).unwrap();
        let after: Vec<Vec<u8>> = (100..106).map(|d| modulus_of(&keys, d)).collect();
        assert_eq!(after, before);
    }

    /// Replaces the seed of `start` by a new random one, as an emergency
    /// rotation on that start day does (delete, then create).
    fn rewrite_seed(seeds_dir: &Path, start: u32) {
        fs::remove_file(seeds_dir.join(format!("{start}.key"))).unwrap();
        Seeds::create(seeds_dir, start, &mut rand::rng()).unwrap();
    }

    #[test]
    fn a_seed_rewritten_under_the_same_start_re_derives_its_days() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 3).unwrap();
        let before: Vec<Vec<u8>> = (100..103).map(|d| modulus_of(&keys, d)).collect();
        rewrite_seed(&seeds_dir, 100);
        assert_eq!(keys.slide(100).unwrap(), 3);
        for (i, day) in (100..103).enumerate() {
            assert_eq!(modulus_of(&keys, day), derived_modulus(&seeds_dir, day));
            assert_ne!(modulus_of(&keys, day), before[i], "{day}");
        }
    }

    #[test]
    fn a_result_planned_before_a_seed_was_rewritten_is_not_applied() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 3).unwrap();
        // Planned from the first content of seed 100: day 103.
        let stale = keys.plan(101);
        rewrite_seed(&seeds_dir, 100);
        let fresh = keys.plan(101);
        assert_eq!(keys.apply(stale.run()).unwrap(), 0);
        assert!(keys.secret(103).is_none());
        assert_eq!(keys.apply(fresh.run()).unwrap(), 4);
        for day in 100..104 {
            assert_eq!(modulus_of(&keys, day), derived_modulus(&seeds_dir, day));
        }
    }

    #[test]
    fn a_failed_cleanup_still_derives_the_new_days() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100, 102]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 3).unwrap();
        // Seed 100 is pruned at 110, but the folder is read-only.
        fs::set_permissions(&seeds_dir, fs::Permissions::from_mode(0o500)).unwrap();
        let res = keys.slide(110);
        fs::set_permissions(&seeds_dir, fs::Permissions::from_mode(0o700)).unwrap();
        if !seeds_dir.join("100.key").exists() {
            return; // root ignores the mode: nothing to test
        }
        assert!(res.is_err());
        let held = days(&keys);
        assert!((110..113).all(|d| held.contains(&d)), "{held:?}");
    }

    #[test]
    fn startup_logs_a_failed_cleanup_and_serves() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[80, 92]);
        // Seed 80 is pruned at 100, but the folder is read-only.
        fs::set_permissions(&seeds_dir, fs::Permissions::from_mode(0o500)).unwrap();
        let res = DayKeys::open(&dir.path().join("days"), seeds, 100, 3);
        fs::set_permissions(&seeds_dir, fs::Permissions::from_mode(0o700)).unwrap();
        if !seeds_dir.join("80.key").exists() {
            return; // root ignores the mode: nothing to test
        }
        let keys = res.expect("a cleanup error does not stop the startup");
        assert_eq!(days(&keys), (92..103).collect::<Vec<_>>());
    }

    #[test]
    fn a_backwards_slide_re_derives_the_past_days() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[90]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 110, 3).unwrap();
        assert_eq!(days(&keys), (102..113).collect::<Vec<_>>());
        // The clock goes back five days: 97 .. 108 come back in.
        assert_eq!(keys.slide(105).unwrap(), 5);
        let held = days(&keys);
        assert!((97..108).all(|d| held.contains(&d)), "{held:?}");
        for day in 97..108 {
            assert_eq!(modulus_of(&keys, day), derived_modulus(&seeds_dir, day));
        }
    }

    #[test]
    fn a_window_near_day_zero_starts_at_day_zero() {
        let dir = tempfile::tempdir().unwrap();
        let seeds = seeds_with(&dir.path().join("seeds"), &[0]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 3, 3).unwrap();
        assert_eq!(days(&keys), (0..6).collect::<Vec<_>>());
        keys.slide(KEEP_PAST + 1).unwrap();
        assert_eq!(days(&keys).first(), Some(&1));
    }

    #[test]
    fn a_result_planned_from_older_seeds_is_not_applied() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 3).unwrap();
        // Planned before seed 103 arrives: day 103 from seed 100.
        let stale = keys.plan(101);
        Seeds::create(&seeds_dir, 103, &mut rand::rng()).unwrap();
        let fresh = keys.plan(101);
        assert_eq!(keys.apply(stale.run()).unwrap(), 0);
        assert!(keys.secret(103).is_none());
        assert_eq!(keys.apply(fresh.run()).unwrap(), 1);
        assert_eq!(modulus_of(&keys, 103), derived_modulus(&seeds_dir, 103));
    }

    #[test]
    fn an_unreadable_seeds_folder_keeps_the_current_seeds_and_reports() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 3).unwrap();
        fs::write(seeds_dir.join("bad.key"), "x").unwrap();
        fs::write(seeds_dir.join("101.key"), "not a seed").unwrap();
        assert!(keys.slide(101).is_err());
        assert_eq!(days(&keys), vec![100, 101, 102, 103]);
    }

    #[test]
    fn a_past_day_without_a_seed_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let seeds = seeds_with(&dir.path().join("seeds"), &[105]);
        let keys = DayKeys::open(&dir.path().join("days"), seeds, 108, 2).unwrap();
        assert_eq!(days(&keys), vec![105, 106, 107, 108, 109]);
        let seeds = seeds_with(&dir.path().join("seeds2"), &[107]);
        let keys = DayKeys::open(&dir.path().join("days2"), seeds, 108, 2).unwrap();
        assert_eq!(days(&keys), vec![107, 108, 109]);
    }

    #[test]
    fn slide_prunes_a_seed_once_a_newer_one_starts_at_the_oldest_kept_day() {
        let dir = tempfile::tempdir().unwrap();
        let seeds = seeds_with(&dir.path().join("seeds"), &[100, 102]);
        let mut keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 3).unwrap();
        keys.slide(109).unwrap();
        assert_eq!(keys.seeds.starts(), vec![100, 102]);
        keys.slide(110).unwrap();
        assert_eq!(keys.seeds.starts(), vec![102]);
        assert!(!dir.path().join("seeds/100.key").exists());
    }

    #[test]
    fn two_gates_with_the_same_seed_serve_the_same_keys() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let seeds_a = seeds_with(&a.path().join("seeds"), &[100]);
        fs::create_dir_all(b.path().join("seeds")).unwrap();
        fs::copy(
            a.path().join("seeds/100.key"),
            b.path().join("seeds/100.key"),
        )
        .unwrap();
        let seeds_b = Seeds::open(&b.path().join("seeds")).unwrap();
        let ka = DayKeys::open(&a.path().join("days"), seeds_a, 100, 2).unwrap();
        let kb = DayKeys::open(&b.path().join("days"), seeds_b, 100, 2).unwrap();
        assert_eq!(ka.public(), kb.public());
    }

    #[test]
    fn a_key_on_disk_wins_over_the_derived_one() {
        let dir = tempfile::tempdir().unwrap();
        let days_dir = dir.path().join("days");
        fs::create_dir_all(&days_dir).unwrap();
        let on_disk = DaySecret::generate(100).unwrap();
        write_private(&days_dir.join("100.der"), &on_disk.to_der().unwrap()).unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[90]);
        let seed = *seeds.seed_for(100).unwrap();
        let keys = DayKeys::open(&days_dir, seeds, 100, 2).unwrap();
        let public = keys.public();
        let n_of = |day: u32| public.iter().find(|k| k.day == day).unwrap().n.clone();
        assert_eq!(n_of(100), on_disk.public().unwrap().modulus());
        let derived = DaySecret::derive(101, &seed).unwrap();
        assert_eq!(n_of(101), derived.public().unwrap().modulus());
    }

    #[test]
    fn no_seed_and_no_key_for_a_day_refuses_to_open() {
        let dir = tempfile::tempdir().unwrap();
        let seeds = seeds_with(&dir.path().join("seeds"), &[105]);
        let err = DayKeys::open(&dir.path().join("days"), seeds, 100, 3)
            .err()
            .unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("100"), "{err}");
    }

    #[test]
    fn a_seed_rotation_inside_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        let seeds = seeds_with(&seeds_dir, &[100, 102]);
        let old = *seeds.seed_for(100).unwrap();
        let new = *seeds.seed_for(102).unwrap();
        let keys = DayKeys::open(&dir.path().join("days"), seeds, 100, 4).unwrap();
        for (i, seed) in [&old, &old, &new, &new].into_iter().enumerate() {
            let day = 100 + i as u32;
            let want = DaySecret::derive(day, seed).unwrap().public().unwrap();
            assert_eq!(keys.public()[i].n, want.modulus(), "day {day}");
        }
    }
}
