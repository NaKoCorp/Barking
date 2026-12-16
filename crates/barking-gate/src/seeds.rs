//! The gate's key seeds: `seeds/<start day>.key`, each 32 secret bytes as 64
//! lowercase hex digits and a newline (mode 0600). The day key of a day is
//! computed from the seed with the latest start day not after it, so that
//! several copies of the gate holding the same seeds serve the same keys.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use data_encoding::HEXLOWER;
use rand::CryptoRng;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::keys::{KEEP_PAST, create_private};

/// The SHA-256 of a seed: tells whether a seed file was rewritten under
/// the same start day. Only ever compared; never logged (its `Debug` hides
/// it) and nothing is derived from it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    fn of(seed: &[u8; 32]) -> Fingerprint {
        Fingerprint(Sha256::digest(seed).into())
    }
}

impl std::fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Fingerprint(..)")
    }
}

struct Entry {
    seed: Zeroizing<[u8; 32]>,
    fp: Fingerprint,
}

/// The seeds of a `seeds/` folder, by start day.
pub struct Seeds {
    dir: std::path::PathBuf,
    seeds: BTreeMap<u32, Entry>,
}

fn invalid(name: &str, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("seed file {name}: {why}"),
    )
}

/// The start day of a file named `<start>.key`, where `<start>` is the
/// canonical decimal form of a `u32`. `None` for a file that is not a seed
/// file (no `.key` suffix); an error for a `.key` file with any other stem.
fn start_of(name: &str) -> io::Result<Option<u32>> {
    let Some(stem) = name.strip_suffix(".key") else {
        return Ok(None);
    };
    match stem.parse::<u32>() {
        Ok(start) if start.to_string() == stem => Ok(Some(start)),
        _ => Err(invalid(
            name,
            "the name must be <start day>.key in plain decimal",
        )),
    }
}

/// Reads one seed file. Errors name the file, never its content.
fn read_seed(path: &Path, name: &str) -> io::Result<Zeroizing<[u8; 32]>> {
    let text = Zeroizing::new(fs::read(path).map_err(|e| invalid(name, &e.to_string()))?);
    let hex = match text.as_slice() {
        [hex @ .., b'\n'] if hex.len() == 64 => hex,
        _ => return Err(invalid(name, "expected 64 hex digits and a newline")),
    };
    if !hex.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(invalid(name, "expected lowercase hex digits"));
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    HEXLOWER
        .decode_mut(hex, &mut *seed)
        .map_err(|_| invalid(name, "expected lowercase hex digits"))?;
    Ok(seed)
}

impl Seeds {
    /// Reads every `<start day>.key` of `dir`, creating the folder if it is
    /// missing. Other files are ignored; a malformed seed file is refused.
    pub fn open(dir: &Path) -> io::Result<Seeds> {
        fs::create_dir_all(dir)?;
        let mut seeds = BTreeMap::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            let Some(start) = start_of(&name)? else {
                continue;
            };
            let seed = read_seed(&entry.path(), &name)?;
            let fp = Fingerprint::of(&seed);
            seeds.insert(start, Entry { seed, fp });
        }
        Ok(Seeds {
            dir: dir.to_owned(),
            seeds,
        })
    }

    /// Re-reads the folder, so that a seed added since is used. On an error
    /// the current seeds are kept.
    pub fn refresh(&mut self) -> io::Result<()> {
        *self = Seeds::open(&self.dir)?;
        Ok(())
    }

    /// The seed for `day`: the one with the latest start day not after it.
    pub fn seed_for(&self, day: u32) -> Option<&[u8; 32]> {
        self.entry_for(day).map(|(_, _, seed)| seed)
    }

    /// `seed_for`, with the seed's start day and fingerprint.
    pub fn entry_for(&self, day: u32) -> Option<(u32, Fingerprint, &[u8; 32])> {
        self.seeds
            .range(..=day)
            .next_back()
            .map(|(start, e)| (*start, e.fp, &*e.seed))
    }

    /// The start days, ascending.
    pub fn starts(&self) -> Vec<u32> {
        self.seeds.keys().copied().collect()
    }

    /// Writes a new random seed starting at `start` into `dir` (created if
    /// missing). `AlreadyExists` if that start day already has one.
    pub fn create(dir: &Path, start: u32, rng: &mut impl CryptoRng) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let path = dir.join(format!("{start}.key"));
        let mut seed = Zeroizing::new([0u8; 32]);
        rng.fill_bytes(&mut *seed);
        let mut text = Zeroizing::new(String::with_capacity(65));
        HEXLOWER.encode_append(&*seed, &mut text);
        text.push('\n');
        create_private(&path, text.as_bytes()).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("seed file {start}.key already exists"),
            ),
            _ => e,
        })
    }

    /// Deletes the seeds no day of `today - KEEP_PAST ..` can use any more:
    /// one goes only if a newer seed starts at `today - KEEP_PAST` or before.
    /// Returns the number deleted.
    pub fn prune(&mut self, today: u32) -> io::Result<usize> {
        let oldest = today.saturating_sub(KEEP_PAST);
        let Some(&keep_from) = self.seeds.range(..=oldest).next_back().map(|(s, _)| s) else {
            return Ok(0);
        };
        let stale: Vec<u32> = self.seeds.range(..keep_from).map(|(s, _)| *s).collect();
        for start in &stale {
            fs::remove_file(self.dir.join(format!("{start}.key")))?;
            self.seeds.remove(start);
        }
        Ok(stale.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn seed_of(dir: &Path, day: u32) -> [u8; 32] {
        *Seeds::open(dir).unwrap().seed_for(day).unwrap()
    }

    #[test]
    fn seed_for_picks_the_latest_start_not_after_the_day() {
        for order in [[100, 110], [110, 100]] {
            let dir = tempfile::tempdir().unwrap();
            for start in order {
                Seeds::create(dir.path(), start, &mut rand::rng()).unwrap();
            }
            let seeds = Seeds::open(dir.path()).unwrap();
            assert_eq!(seeds.starts(), vec![100, 110]);
            assert!(seeds.seed_for(99).is_none());
            let (a, b) = (seed_of(dir.path(), 100), seed_of(dir.path(), 110));
            assert_ne!(a, b);
            assert_eq!(seeds.seed_for(100), Some(&a));
            assert_eq!(seeds.seed_for(109), Some(&a));
            assert_eq!(seeds.seed_for(110), Some(&b));
            assert_eq!(seeds.seed_for(500), Some(&b));
        }
    }

    #[test]
    fn create_writes_a_private_hex_file() {
        let dir = tempfile::tempdir().unwrap();
        let seeds_dir = dir.path().join("seeds");
        Seeds::create(&seeds_dir, 120, &mut rand::rng()).unwrap();
        let path = seeds_dir.join("120.key");
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.len(), 65);
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.ends_with('\n'));
        let seeds = Seeds::open(&seeds_dir).unwrap();
        let read = seeds.seed_for(120).unwrap();
        assert_eq!(data_encoding::HEXLOWER.encode(read), text.trim_end());
        let again = Seeds::create(&seeds_dir, 120, &mut rand::rng()).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        let names: Vec<_> = std::fs::read_dir(&seeds_dir).unwrap().collect();
        assert_eq!(names.len(), 1, "no temporary file left");
    }

    #[test]
    fn a_malformed_seed_file_is_refused_without_its_content() {
        let good = "ab".repeat(32);
        let bad = [
            good.to_uppercase(),
            good[..63].to_owned(),
            format!("{}zz", &good[..62]),
        ];
        for content in bad {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("130.key"), format!("{content}\n")).unwrap();
            std::fs::write(dir.path().join("notes.txt"), "not a seed").unwrap();
            let err = Seeds::open(dir.path()).err().expect("refused");
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            let msg = err.to_string();
            assert!(msg.contains("130.key"), "{msg}");
            assert!(!msg.contains(&content[..16]), "{msg}");
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "not a seed").unwrap();
        assert!(Seeds::open(dir.path()).unwrap().starts().is_empty());
    }

    #[test]
    fn a_non_canonical_seed_name_is_refused() {
        let good = format!("{}\n", "ab".repeat(32));
        for name in ["0100.key", "abc.key", "99999999999.key", ".key", "+5.key"] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(name), &good).unwrap();
            let err = Seeds::open(dir.path()).err().expect("refused");
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{name}");
            assert!(err.to_string().contains(name), "{err}");
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("100.key.bak"), &good).unwrap();
        assert!(Seeds::open(dir.path()).unwrap().starts().is_empty());
        std::fs::create_dir(dir.path().join("5.key")).unwrap();
        let err = Seeds::open(dir.path()).err().expect("refused");
        assert!(err.to_string().contains("5.key"), "{err}");
    }

    #[test]
    fn prune_keeps_the_seed_still_in_use() {
        let dir = tempfile::tempdir().unwrap();
        for start in [100, 110] {
            Seeds::create(dir.path(), start, &mut rand::rng()).unwrap();
        }
        let mut seeds = Seeds::open(dir.path()).unwrap();
        assert_eq!(seeds.prune(117).unwrap(), 0);
        assert_eq!(seeds.starts(), vec![100, 110]);
        assert_eq!(seeds.prune(118).unwrap(), 1);
        assert_eq!(seeds.starts(), vec![110]);
        assert!(!dir.path().join("100.key").exists());
        assert!(dir.path().join("110.key").exists());
        assert_eq!(Seeds::open(dir.path()).unwrap().starts(), vec![110]);
    }
}
