//! The gate's day keys (spec §8.5): one RSA-2048 pair per UTC day, held
//! `AHEAD` days ahead, the past `KEEP_PAST` days kept so that the site can
//! still publish their public halves (copies whose token is that old),
//! older ones deleted. A key is read from `days/<day>.der` (PKCS#8) when
//! that file exists, else derived from the day's seed (`seeds`); derived
//! keys are never written. Each slide re-reads the seeds folder.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use barking_proto::GateDayKey;
use barking_proto::admission::DaySecret;

use crate::seeds::Seeds;

/// Days the gate holds a key for, today included (spec §8.5: 14 ahead).
pub const AHEAD: u32 = 14;
/// Past days whose keys stay listed (spec §8.5: copies up to 8 days old).
pub const KEEP_PAST: u32 = 8;

/// The day keys, loaded from and kept in `dir`.
pub struct DayKeys {
    dir: PathBuf,
    seeds: Seeds,
    ahead: u32,
    secrets: BTreeMap<u32, DaySecret>,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

impl DayKeys {
    /// Loads the keys in `dir` (created if missing), then slides the window
    /// to `today`, holding `ahead` days from today on. A day of the window
    /// with neither a file nor a seed is an error.
    pub fn open(dir: &Path, seeds: Seeds, today: u32, ahead: u32) -> io::Result<DayKeys> {
        fs::create_dir_all(dir)?;
        let mut secrets = BTreeMap::new();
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
            let der = zeroize::Zeroizing::new(fs::read(&path)?);
            let secret = DaySecret::from_der(day, &der).map_err(|_| invalid("bad day key file"))?;
            secrets.insert(day, secret);
        }
        let mut keys = DayKeys {
            dir: dir.to_owned(),
            seeds,
            ahead,
            secrets,
        };
        keys.slide(today)?;
        Ok(keys)
    }

    /// Deletes the keys older than `today - KEEP_PAST` and the seeds no day
    /// from there on can use (`Seeds::prune(today)`), and derives the missing
    /// keys of `today - KEEP_PAST .. today + ahead` from the seeds, writing
    /// nothing. Returns the number derived. A past day with neither a key nor
    /// a seed is skipped; a day of `today .. today + ahead` with neither is an
    /// error, as is a seeds folder that cannot be read (the seeds held are
    /// kept); both are returned after everything else is done.
    pub fn slide(&mut self, today: u32) -> io::Result<usize> {
        let oldest = today.saturating_sub(KEEP_PAST);
        let stale: Vec<u32> = self.secrets.range(..oldest).map(|(d, _)| *d).collect();
        for day in stale {
            self.secrets.remove(&day);
            match fs::remove_file(self.path(day)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        // A seed copied in since the last slide is used from now on; if the
        // folder cannot be read, keep the seeds held and report it at the end.
        let refresh_err = self.seeds.refresh().err();
        self.seeds.prune(today)?;
        let mut derived = 0;
        let mut missing = None;
        for day in oldest..today.saturating_add(self.ahead) {
            if self.secrets.contains_key(&day) {
                continue;
            }
            let Some(seed) = self.seeds.seed_for(day) else {
                if day >= today {
                    missing.get_or_insert(day);
                }
                continue;
            };
            let secret =
                DaySecret::derive(day, seed).map_err(|_| invalid("key derivation failed"))?;
            self.secrets.insert(day, secret);
            derived += 1;
        }
        match (missing, refresh_err) {
            (Some(day), _) => Err(invalid(&format!("no key seed for day {day}"))),
            (None, Some(e)) => Err(e),
            (None, None) => Ok(derived),
        }
    }

    fn path(&self, day: u32) -> PathBuf {
        self.dir.join(format!("{day}.der"))
    }

    /// The private key of `day`, if held.
    pub fn secret(&self, day: u32) -> Option<&DaySecret> {
        self.secrets.get(&day)
    }

    /// The public halves, sorted by day (`Response::GateKeys`).
    pub fn public(&self) -> Vec<GateDayKey> {
        self.secrets
            .values()
            .filter_map(|s| s.public().ok())
            .map(|k| GateDayKey {
                day: k.day,
                n: k.modulus(),
            })
            .collect()
    }
}

/// Writes `data` to `path` as 0600 through a temporary file, then renames
/// it: the file never exists half written.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = fs::remove_file(&tmp);
    let res = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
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
