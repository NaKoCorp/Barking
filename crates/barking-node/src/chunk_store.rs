//! Attachment chunks held by the node (protocol 7): their rows in
//! `NodeStore` and their bytes in files under `<data_dir>/chunks/`.
//!
//! A chunk's bytes live in `chunks/<2 hex>/<64 hex>`, named after its id.
//! A deposit writes them to a temporary file (`ChunkDir::temp`), commits
//! the row (`NodeStore::chunk_put`), then renames the file into place; a
//! deletion or a purge removes the rows first and the files after the
//! commit. A crash between the two leaves a temporary file, or a file
//! without a row: `ChunkDir::open` sweeps both at startup. A row whose file
//! is missing reads as a chunk not found.
//!
//! The total length of the rows is kept in `meta('chunk_bytes')`, in the
//! same transactions, and checked against `attachments_max_bytes` without a
//! scan.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use barking_proto::msg::ErrorReason;
use data_encoding::HEXLOWER;
use rusqlite::{OptionalExtension, params};

use crate::store::{add_meta, meta_value, sql};
use crate::{NodeStore, Result};

/// Directory of the chunk files, under the data directory.
const CHUNK_DIR: &str = "chunks";
/// Suffix of a chunk file not yet renamed into place.
const TEMP_SUFFIX: &str = ".tmp";

/// The directory holding the chunk files.
#[derive(Debug, Clone)]
pub struct ChunkDir {
    root: PathBuf,
}

impl ChunkDir {
    /// Opens `<data_dir>/chunks/`, creating it and its 256 shard
    /// directories, and sweeps what a crash may have left: temporary files,
    /// and chunk files `store` has no row for. Files outside that layout
    /// are left alone.
    pub fn open(data_dir: &Path, store: &NodeStore) -> Result<ChunkDir> {
        let root = data_dir.join(CHUNK_DIR);
        for b in 0..=u8::MAX {
            fs::create_dir_all(root.join(HEXLOWER.encode(&[b])))?;
        }
        let dir = ChunkDir { root };
        dir.sweep(store)?;
        Ok(dir)
    }

    /// A new, empty temporary file for a chunk being received, and its
    /// path. It is renamed to `path_of` once the chunk's row commits;
    /// startup removes it otherwise.
    pub fn temp(&self) -> Result<(PathBuf, File)> {
        let name = format!(
            "{}{TEMP_SUFFIX}",
            HEXLOWER.encode(&rand::random::<[u8; 16]>())
        );
        let path = self.root.join(name);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok((path, file))
    }

    /// Where the bytes of chunk `id` live: `chunks/<2 hex>/<64 hex>`.
    pub fn path_of(&self, id: &[u8; 32]) -> PathBuf {
        let name = HEXLOWER.encode(id);
        self.root.join(&name[..2]).join(name)
    }

    /// Removes the temporary files, at the top and in the shards, and the
    /// chunk files of a shard that have no row (or a name that is not one
    /// of a chunk of that shard).
    fn sweep(&self, store: &NodeStore) -> Result<()> {
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let kind = entry.file_type()?;
            if kind.is_file() && name.ends_with(TEMP_SUFFIX) {
                fs::remove_file(entry.path())?;
            } else if kind.is_dir() && is_shard(name) {
                self.sweep_shard(&entry.path(), name, store)?;
            }
        }
        Ok(())
    }

    fn sweep_shard(&self, shard: &Path, prefix: &str, store: &NodeStore) -> Result<()> {
        for entry in fs::read_dir(shard)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let held = match entry.file_name().to_str().and_then(chunk_id) {
                Some(id) if HEXLOWER.encode(&id[..1]) == prefix => {
                    store.chunk_owner(&id)?.is_some()
                }
                _ => false,
            };
            if !held {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

/// A shard directory's name: two lowercase hex digits.
fn is_shard(name: &str) -> bool {
    name.len() == 2 && HEXLOWER.decode(name.as_bytes()).is_ok()
}

/// The chunk id a file is named after (64 lowercase hex digits).
fn chunk_id(name: &str) -> Option<[u8; 32]> {
    HEXLOWER.decode(name.as_bytes()).ok()?.try_into().ok()
}

/// A chunk id or deletion key read from the database; `None` if damaged.
fn key_of(bytes: &[u8]) -> Option<[u8; 32]> {
    bytes.try_into().ok()
}

impl NodeStore {
    /// Bytes of chunks held (`meta`, no scan).
    pub fn chunk_bytes(&self) -> Result<u64> {
        meta_value(self.conn(), "chunk_bytes")
    }

    /// Length and expiry of chunk `id`; `None` if not held or expired at
    /// `now` (`expires_at <= now`).
    pub fn chunk_get(&self, id: &[u8; 32], now: u64) -> Result<Option<(u32, u64)>> {
        let row: Option<(i64, i64)> = self
            .conn()
            .prepare_cached("SELECT len, expires_at FROM chunks WHERE id=?1 AND expires_at>?2")?
            .query_row(params![&id[..], sql(now)], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(row.map(|(len, exp)| {
            (
                u32::try_from(len).unwrap_or(0),
                u64::try_from(exp).unwrap_or(0),
            )
        }))
    }

    /// The deletion key chunk `id` is held under, expired or not.
    pub fn chunk_owner(&self, id: &[u8; 32]) -> Result<Option<[u8; 32]>> {
        let key: Option<Vec<u8>> = self
            .conn()
            .prepare_cached("SELECT delete_key FROM chunks WHERE id=?1")?
            .query_row(params![&id[..]], |r| r.get(0))
            .optional()?;
        Ok(key.as_deref().and_then(key_of))
    }

    /// Records chunk `id` of `len` bytes under `delete_key`, kept until
    /// `expires_at`. A chunk held under the same key is replaced: its
    /// length counts as freed, its expiry is the new one and `stored_at`
    /// becomes `now`, so that a deletion signed before this upload spares
    /// it. Refused, nothing written: `Malformed` if `id` is held under
    /// another key, `NodeFull` if the chunks held would then exceed
    /// `max_bytes`. The caller renames the chunk's file into place once
    /// this returns `Ok(Ok(()))`.
    pub fn chunk_put(
        &mut self,
        id: &[u8; 32],
        delete_key: &[u8; 32],
        len: u32,
        expires_at: u64,
        now: u64,
        max_bytes: u64,
    ) -> Result<std::result::Result<(), ErrorReason>> {
        let tx = self.conn_mut().savepoint()?;
        let held: Option<(Vec<u8>, i64)> = tx
            .prepare_cached("SELECT delete_key, len FROM chunks WHERE id=?1")?
            .query_row(params![&id[..]], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let freed = match &held {
            Some((key, _)) if key.as_slice() != delete_key => {
                return Ok(Err(ErrorReason::Malformed));
            }
            Some((_, len)) => u64::try_from(*len).unwrap_or(0),
            None => 0,
        };
        let total = meta_value(&tx, "chunk_bytes")?.saturating_sub(freed);
        if total.saturating_add(u64::from(len)) > max_bytes {
            return Ok(Err(ErrorReason::NodeFull));
        }
        tx.prepare_cached(
            "INSERT INTO chunks(id,delete_key,len,stored_at,expires_at) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(id) DO UPDATE SET len=excluded.len, stored_at=excluded.stored_at,
                 expires_at=excluded.expires_at",
        )?
        .execute(params![
            &id[..],
            &delete_key[..],
            i64::from(len),
            sql(now),
            sql(expires_at)
        ])?;
        add_meta(&tx, "chunk_bytes", i64::from(len) - sql(freed))?;
        tx.commit()?;
        Ok(Ok(()))
    }

    /// Deletes at most `limit` chunks held under `delete_key` stored at or
    /// before `stored_before` (a deletion's signed time): a chunk uploaded
    /// again after it is kept. Returns the ids deleted, whose files the
    /// caller removes after this returns; fewer than `limit` means none is
    /// left.
    pub fn chunks_delete(
        &mut self,
        delete_key: &[u8; 32],
        stored_before: u64,
        limit: usize,
    ) -> Result<Vec<[u8; 32]>> {
        self.drop_chunks(
            "DELETE FROM chunks WHERE id IN (SELECT id FROM chunks WHERE delete_key=?1
                 AND stored_at<=?2 ORDER BY id LIMIT ?3) RETURNING id, len",
            params![
                &delete_key[..],
                sql(stored_before),
                i64::try_from(limit).unwrap_or(i64::MAX)
            ],
        )
    }

    /// Deletes at most `limit` chunks expired at `now`, earliest expiry
    /// first. Returns the ids deleted, whose files the caller removes after
    /// this returns; fewer than `limit` means none is left.
    pub fn chunks_purge_expired(&mut self, now: u64, limit: usize) -> Result<Vec<[u8; 32]>> {
        self.drop_chunks(
            "DELETE FROM chunks WHERE id IN (SELECT id FROM chunks WHERE expires_at<=?1
                 ORDER BY expires_at, id LIMIT ?2) RETURNING id, len",
            params![sql(now), i64::try_from(limit).unwrap_or(i64::MAX)],
        )
    }

    /// Runs `delete` (a `DELETE … RETURNING id, len`) and takes the lengths
    /// off `chunk_bytes`, in one savepoint.
    fn drop_chunks(
        &mut self,
        delete: &str,
        args: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<[u8; 32]>> {
        let tx = self.conn_mut().savepoint()?;
        let mut ids = Vec::new();
        let mut freed: i64 = 0;
        {
            let mut st = tx.prepare_cached(delete)?;
            let mut rows = st.query(args)?;
            while let Some(row) = rows.next()? {
                let id: Vec<u8> = row.get(0)?;
                let len: i64 = row.get(1)?;
                freed = freed.saturating_add(len);
                if let Some(id) = key_of(&id) {
                    ids.push(id);
                }
            }
        }
        add_meta(&tx, "chunk_bytes", -freed)?;
        tx.commit()?;
        ids.sort_unstable();
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use barking_proto::chunk::MAX_CHUNK_BYTES;
    use barking_proto::msg::ErrorReason;

    const ID: [u8; 32] = [1; 32];
    const KEY: [u8; 32] = [2; 32];
    const OTHER_KEY: [u8; 32] = [3; 32];
    const T0: u64 = 1_800_000_000;

    #[test]
    fn chunk_put_counts_bytes_and_quota() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let max = 3 * (4 << 20);
        let exp = T0 + 86_400;
        assert_eq!(
            s.chunk_put(&[1; 32], &KEY, MAX_CHUNK_BYTES, exp, T0, max)
                .unwrap(),
            Ok(())
        );
        assert_eq!(
            s.chunk_put(&[2; 32], &KEY, MAX_CHUNK_BYTES, exp, T0, max)
                .unwrap(),
            Ok(())
        );
        assert_eq!(
            s.chunk_put(&[3; 32], &KEY, MAX_CHUNK_BYTES, exp, T0, max)
                .unwrap(),
            Err(ErrorReason::NodeFull)
        );
        assert_eq!(s.chunk_bytes().unwrap(), 2 * u64::from(MAX_CHUNK_BYTES));
        assert_eq!(s.chunk_get(&[3; 32], T0).unwrap(), None);
        // A chunk held may be replaced at the quota: its length is freed.
        assert_eq!(
            s.chunk_put(&[2; 32], &KEY, MAX_CHUNK_BYTES, exp, T0, max)
                .unwrap(),
            Ok(())
        );
        assert_eq!(s.chunk_bytes().unwrap(), 2 * u64::from(MAX_CHUNK_BYTES));
    }

    #[test]
    fn chunk_put_same_key_refreshes_other_key_refused() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let max = 1 << 30;
        s.chunk_put(&ID, &KEY, 2_000, T0 + 100, T0, max)
            .unwrap()
            .unwrap();
        assert_eq!(s.chunk_get(&ID, T0).unwrap(), Some((2_000, T0 + 100)));
        assert_eq!(s.chunk_owner(&ID).unwrap(), Some(KEY));
        s.chunk_put(&ID, &KEY, 2_000, T0 + 500, T0 + 50, max)
            .unwrap()
            .unwrap();
        assert_eq!(s.chunk_get(&ID, T0 + 50).unwrap(), Some((2_000, T0 + 500)));
        assert_eq!(s.chunk_bytes().unwrap(), 2_000);
        assert_eq!(
            s.chunk_put(&ID, &OTHER_KEY, 2_000, T0 + 600, T0 + 60, max)
                .unwrap(),
            Err(ErrorReason::Malformed)
        );
        assert_eq!(s.chunk_owner(&ID).unwrap(), Some(KEY));
        assert_eq!(s.chunk_get(&ID, T0 + 60).unwrap(), Some((2_000, T0 + 500)));
        assert_eq!(s.chunk_bytes().unwrap(), 2_000);
        assert_eq!(s.chunk_owner(&[9; 32]).unwrap(), None);
    }

    #[test]
    fn chunks_delete_keeps_later_uploads() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let max = 1 << 30;
        let exp = T0 + 86_400;
        s.chunk_put(&ID, &KEY, 2_000, exp, 100, max)
            .unwrap()
            .unwrap();
        s.chunk_put(&[4; 32], &KEY, 3_000, exp, 100, max)
            .unwrap()
            .unwrap();
        s.chunk_put(&[5; 32], &OTHER_KEY, 4_000, exp, 100, max)
            .unwrap()
            .unwrap();
        // Uploaded again at 300: `stored_at` follows.
        s.chunk_put(&ID, &KEY, 2_000, exp, 300, max)
            .unwrap()
            .unwrap();
        // A deletion signed at 200 erases only what was stored by then.
        assert_eq!(s.chunks_delete(&KEY, 200, 10).unwrap(), vec![[4; 32]]);
        assert_eq!(s.chunk_bytes().unwrap(), 6_000);
        assert!(s.chunk_get(&ID, 200).unwrap().is_some());
        assert_eq!(s.chunks_delete(&KEY, 300, 10).unwrap(), vec![ID]);
        assert_eq!(s.chunk_get(&ID, 300).unwrap(), None);
        assert_eq!(s.chunk_bytes().unwrap(), 4_000);
        // Another key's chunk stays.
        assert!(s.chunk_get(&[5; 32], 300).unwrap().is_some());
        assert!(s.chunks_delete(&KEY, 300, 10).unwrap().is_empty());
    }

    #[test]
    fn chunks_delete_goes_by_batches() {
        let mut s = NodeStore::open_in_memory().unwrap();
        for n in 0..5u8 {
            s.chunk_put(&[n; 32], &KEY, 1_100, T0 + 100, T0, 1 << 30)
                .unwrap()
                .unwrap();
        }
        assert_eq!(
            s.chunks_delete(&KEY, T0, 2).unwrap(),
            vec![[0; 32], [1; 32]]
        );
        assert_eq!(
            s.chunks_delete(&KEY, T0, 2).unwrap(),
            vec![[2; 32], [3; 32]]
        );
        assert_eq!(s.chunks_delete(&KEY, T0, 2).unwrap(), vec![[4; 32]]);
        assert!(s.chunks_delete(&KEY, T0, 2).unwrap().is_empty());
        assert_eq!(s.chunk_bytes().unwrap(), 0);
    }

    #[test]
    fn chunks_purge_expired_drops_rows() {
        let mut s = NodeStore::open_in_memory().unwrap();
        let max = 1 << 30;
        for (n, exp) in [(1u8, T0 + 10), (2, T0 + 20), (3, T0 + 30), (4, T0 + 1_000)] {
            s.chunk_put(&[n; 32], &KEY, 1_100, exp, T0, max)
                .unwrap()
                .unwrap();
        }
        // Expired at its expiry, not served any more.
        assert_eq!(s.chunk_get(&[1; 32], T0 + 10).unwrap(), None);
        // Bounded batches, oldest expiry first.
        assert_eq!(
            s.chunks_purge_expired(T0 + 30, 2).unwrap(),
            vec![[1; 32], [2; 32]]
        );
        assert_eq!(s.chunk_bytes().unwrap(), 2 * 1_100);
        assert_eq!(s.chunks_purge_expired(T0 + 30, 2).unwrap(), vec![[3; 32]]);
        assert!(s.chunks_purge_expired(T0 + 30, 2).unwrap().is_empty());
        assert_eq!(s.chunk_bytes().unwrap(), 1_100);
        assert_eq!(s.chunk_owner(&[3; 32]).unwrap(), None);
        assert_eq!(
            s.chunk_get(&[4; 32], T0 + 30).unwrap(),
            Some((1_100, T0 + 1_000))
        );
    }

    #[test]
    fn chunk_bytes_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.db");
        {
            let mut s = NodeStore::open(&path).unwrap();
            s.chunk_put(&ID, &KEY, 2_000, T0 + 10, T0, 1 << 30)
                .unwrap()
                .unwrap();
        }
        assert_eq!(
            NodeStore::open(&path).unwrap().chunk_bytes().unwrap(),
            2_000
        );
    }

    #[test]
    fn chunk_dir_sweeps_orphans() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = NodeStore::open_in_memory().unwrap();
        s.chunk_put(&ID, &KEY, 2_000, T0 + 10, T0, 1 << 30)
            .unwrap()
            .unwrap();
        let chunks = ChunkDir::open(dir.path(), &s).unwrap();
        let held = chunks.path_of(&ID);
        let orphan = chunks.path_of(&[7; 32]);
        assert_eq!(
            held.parent(),
            Some(dir.path().join("chunks").join("01").as_path())
        );
        assert_eq!(held.file_name().unwrap().to_str().unwrap(), "01".repeat(32));
        std::fs::write(&held, b"held").unwrap();
        std::fs::write(&orphan, b"orphan").unwrap();
        let (tmp, mut file) = chunks.temp().unwrap();
        std::io::Write::write_all(&mut file, b"partial").unwrap();
        drop(file);
        assert!(tmp.exists());
        // An operator's file outside the chunk layout is left alone.
        let other = dir.path().join("chunks").join("notes.txt");
        std::fs::write(&other, b"x").unwrap();
        drop(chunks);
        let chunks = ChunkDir::open(dir.path(), &s).unwrap();
        assert!(held.exists());
        assert!(!orphan.exists());
        assert!(!tmp.exists());
        assert!(other.exists());
        // Two temporary files never share a name.
        let (a, _) = chunks.temp().unwrap();
        let (b, _) = chunks.temp().unwrap();
        assert_ne!(a, b);
    }
}
