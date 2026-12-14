//! The gate's day keys (spec §8.5): one RSA-2048 pair per UTC day, created
//! `AHEAD` days ahead, the private halves on disk (`days/<day>.der`, PKCS#8,
//! mode 0600), the past `KEEP_PAST` days kept so that the site can still
//! publish their public halves (copies whose token is that old), older ones
//! deleted.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use barking_proto::GateDayKey;
use barking_proto::admission::DaySecret;

/// Days the gate holds a key for, today included (spec §8.5: 14 ahead).
pub const AHEAD: u32 = 14;
/// Past days whose keys stay listed (spec §8.5: copies up to 8 days old).
pub const KEEP_PAST: u32 = 8;

/// The day keys, loaded from and kept in `dir`.
pub struct DayKeys {
    dir: PathBuf,
    ahead: u32,
    secrets: BTreeMap<u32, DaySecret>,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

impl DayKeys {
    /// Loads the keys in `dir` (created if missing), then slides the window
    /// to `today`, holding `ahead` days from today on.
    pub fn open(dir: &Path, today: u32, ahead: u32) -> io::Result<DayKeys> {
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
            ahead,
            secrets,
        };
        keys.slide(today)?;
        Ok(keys)
    }

    /// Creates the missing keys of `today .. today + ahead`, and deletes
    /// those older than `today - KEEP_PAST`. Returns the number created.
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
        let mut created = 0;
        for day in today..today.saturating_add(self.ahead) {
            if self.secrets.contains_key(&day) {
                continue;
            }
            let secret = DaySecret::generate(day).map_err(|_| invalid("key generation failed"))?;
            let der = secret
                .to_der()
                .map_err(|_| invalid("key encoding failed"))?;
            write_private(&self.path(day), &der)?;
            self.secrets.insert(day, secret);
            created += 1;
        }
        Ok(created)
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
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_window_slides_across_a_day_with_no_gap() {
        let dir = tempfile::tempdir().unwrap();
        let mut keys = DayKeys::open(dir.path(), 100, 3).unwrap();
        let days = |k: &DayKeys| k.public().iter().map(|k| k.day).collect::<Vec<_>>();
        assert_eq!(days(&keys), vec![100, 101, 102]);
        let mode = fs::metadata(dir.path().join("100.der"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let before = keys.public();
        // The next day: one key more ahead, the past kept, nothing missing.
        assert_eq!(keys.slide(101).unwrap(), 1);
        assert_eq!(days(&keys), vec![100, 101, 102, 103]);
        assert_eq!(keys.public()[..3], before[..]);
        // Ten days later: the past beyond KEEP_PAST is gone, today and the
        // days ahead are all there.
        keys.slide(111).unwrap();
        let held = days(&keys);
        assert_eq!(held.first(), Some(&(111 - KEEP_PAST)));
        assert!((111..114).all(|d| held.contains(&d)));
        assert!(!dir.path().join("100.der").exists());
        // A restart reads the same keys back.
        let again = DayKeys::open(dir.path(), 111, 3).unwrap();
        assert_eq!(again.public(), keys.public());
    }
}
