//! Local attachment files (spec partie B, plan "local files"): one
//! directory per attachment row under the device's `attachments_dir`,
//! named by its `LocalId` in lowercase hex, holding `file`, the plaintext.
//!
//! The directory is per row, not per wire id: anyone holding a reference
//! can send it again (same file key, same wire id), so two received rows,
//! or a received copy of my own attachment, may share a wire id; each
//! keeps its own file, and erasing one leaves the others.
//!
//! The sender keeps the prepared file it was given and encrypts each chunk
//! as it uploads; the recipient decrypts each chunk into the same layout,
//! at its offset. A path is only ever built from a `LocalId`, never from a
//! name received in a reference. The sender's file never changes once
//! imported (a re-upload encrypts it again under the same key and nonces):
//! it is made read-only, its BLAKE3 hash (`plain_hash`) is recorded on the
//! attachment row (`attachments.plain_hash`), and `verify_plain` checks the
//! file against it before any re-encryption; `read_plain` refuses a file
//! whose length is not the one recorded, and a chunk whose BLAKE3 hash is
//! not the one recorded at import (`record_chunk_hashes`, the sidecar
//! `file.chunks`): the runner reads the file once per chunk and holder, so
//! a file changed in place between two reads would otherwise seal two
//! plaintexts under one key and nonce. Errors name the operation, never
//! the path.
//!
//! Nothing here follows a symbolic link: a source that is one (or no
//! regular file) is refused before it moves, the moved entry is checked
//! again, and every file is opened with `O_NOFOLLOW`, so that a link
//! planted in a shared folder never makes the core read, upload or erase
//! what it points to (the database, the keys).

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::CHUNK_BYTES;
use super::crypto::{chunk_count, chunk_plain_len, padded_size};
use crate::crypto::labels;
use crate::identity::root::Fingerprint;
use crate::store::Direction;
use crate::{CoreError, Result};

/// Name of the plaintext file inside an attachment's directory.
const FILE_NAME: &str = "file";
/// Name of a copy in progress (`import` across volumes).
const TMP_NAME: &str = "file.tmp";
/// Name of a queued share's raw source (`core::share_queue`), until the
/// app prepares it.
const SOURCE_NAME: &str = "source";
/// Suffix of the sidecar holding the chunk hashes of a prepared file
/// (`record_chunk_hashes`): `file.chunks`.
const CHUNKS_SUFFIX: &str = ".chunks";

/// The hashes of a prepared file (`AttachmentFiles::hashes`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainHashes {
    /// BLAKE3 of the file (`attachments.plain_hash`, the reference's
    /// `plain_hash`).
    pub whole: [u8; 32],
    /// BLAKE3 of each chunk's plaintext as `read_plain` gives it (padding
    /// included), in order: `chunk_count(padded_size(size))` of them.
    pub chunks: Vec<[u8; 32]>,
}

/// Local name of an attachment row's directory: BLAKE3 `derive_key`
/// (`ATTACHMENT_LOCAL`) over `direction (u8) ‖ sender fingerprint (32 zero
/// bytes for mine) ‖ wire id`, the row's identity
/// (`UNIQUE(direction, sender_fp, wire_id)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalId([u8; 32]);

impl LocalId {
    /// The id of the row `(direction, sender_fp, wire_id)`; `sender_fp` is
    /// `None` for an attachment I send.
    pub fn of(
        direction: Direction,
        sender_fp: Option<&Fingerprint>,
        wire_id: &[u8; 16],
    ) -> LocalId {
        let mut input = [0u8; 1 + 32 + 16];
        input[0] = direction as u8;
        if let Some(fp) = sender_fp {
            input[1..33].copy_from_slice(&fp.0);
        }
        input[33..].copy_from_slice(wire_id);
        LocalId(blake3::derive_key(labels::ATTACHMENT_LOCAL, &input))
    }
}

/// The attachment directory of a device (`DeviceConfig.attachments_dir`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentFiles {
    root: PathBuf,
}

impl AttachmentFiles {
    pub fn new(root: PathBuf) -> AttachmentFiles {
        AttachmentFiles { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The only place a path under `root` is built.
    fn dir(&self, id: &LocalId) -> PathBuf {
        self.root.join(data_encoding::HEXLOWER.encode(&id.0))
    }

    /// Moves the prepared file `src` to `<hex local id>/file`: a rename,
    /// else (another volume) a copy to `file.tmp`, synced, renamed, then
    /// the source removed. The file is then read-only. A file already there
    /// is refused and kept; a source that is a symbolic link or no regular
    /// file is refused (`File("not a file")`), left where it is; on any
    /// other error the directory is erased.
    pub fn import(&self, id: &LocalId, src: &Path) -> Result<PathBuf> {
        let dir = self.dir(id);
        let path = dir.join(FILE_NAME);
        if fs::symlink_metadata(&path).is_ok() {
            return Err(CoreError::File("file exists"));
        }
        regular_file(src)?;
        match move_in(&dir, &path, src) {
            Ok(()) => Ok(path),
            Err(e) => {
                // `file` was not there before: the directory holds only
                // what this import left.
                let _ = fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    /// Moves the shared source `src` to `<hex local id>/source`
    /// (`core::share_queue`): a rename only (the extension stages it on
    /// the same volume), then read-only. An existing directory is refused
    /// and kept; a source that is a symbolic link or no regular file is
    /// refused (`File("not a file")`), checked again once moved (a link
    /// swapped in meanwhile is moved back); on any other error nothing is
    /// left behind and `src` stays where it was.
    pub fn import_source(&self, id: &LocalId, src: &Path) -> Result<PathBuf> {
        let dir = self.dir(id);
        if fs::symlink_metadata(&dir).is_ok() {
            return Err(CoreError::File("file exists"));
        }
        regular_file(src)?;
        fs::create_dir_all(&dir).map_err(|_| CoreError::File("create directory"))?;
        let path = dir.join(SOURCE_NAME);
        if fs::rename(src, &path).is_err() {
            let _ = fs::remove_dir_all(&dir);
            return Err(CoreError::File("move"));
        }
        if let Err(e) = regular_file(&path) {
            let _ = self.give_back_source(id, src);
            return Err(e);
        }
        let made_read_only = fs::metadata(&path).and_then(|m| {
            let mut perms = m.permissions();
            perms.set_readonly(true);
            fs::set_permissions(&path, perms)
        });
        if made_read_only.is_err() {
            let _ = self.give_back_source(id, src);
            return Err(CoreError::File("move"));
        }
        Ok(path)
    }

    /// Undoes `import_source` after a later failure: the source renamed
    /// back to `to` (read-only still), the directory erased.
    pub fn give_back_source(&self, id: &LocalId, to: &Path) -> Result<()> {
        self.give_back(id, SOURCE_NAME, to)
    }

    /// Undoes `import` after a later failure: the file renamed back to `to`
    /// (read-only still), the directory erased. A file that cannot be
    /// renamed back is erased with it.
    pub fn give_back_file(&self, id: &LocalId, to: &Path) -> Result<()> {
        self.give_back(id, FILE_NAME, to)
    }

    fn give_back(&self, id: &LocalId, name: &str, to: &Path) -> Result<()> {
        let dir = self.dir(id);
        let moved = fs::rename(dir.join(name), to).map_err(|_| CoreError::File("move"));
        self.remove(id)?;
        moved
    }

    /// Creates `<hex local id>/file` for a download, empty: each chunk is
    /// written at its offset (`write_plain`), the file growing sparse. An
    /// existing file is kept as is (a download resumed).
    pub fn create(&self, id: &LocalId) -> Result<PathBuf> {
        let dir = self.dir(id);
        fs::create_dir_all(&dir).map_err(|_| CoreError::File("create directory"))?;
        let path = dir.join(FILE_NAME);
        no_follow(OpenOptions::new().write(true).create(true).truncate(false))
            .open(&path)
            .map_err(|_| CoreError::File("create"))?;
        Ok(path)
    }

    /// Plaintext of chunk `index` of a file of `size` bytes padded to
    /// `padded`: the file bytes at its offset, then zeros past `size`.
    /// `File("no such chunk")` past the last chunk; `File("file changed")`
    /// if the file is no longer `size` bytes long, or the chunk does not
    /// hash to the one recorded at import (`record_chunk_hashes`; none
    /// recorded, or another count: changed too). Only bytes that hash to
    /// the recorded chunk are ever sealed, so one key and nonce never seal
    /// two plaintexts. Never follows a symbolic link.
    pub fn read_plain(path: &Path, size: u64, padded: u64, index: u16) -> Result<Vec<u8>> {
        let len = chunk_plain_len(padded, index);
        if len == 0 || size > padded {
            return Err(CoreError::File("no such chunk"));
        }
        let mut file = open_read(path).map_err(open_error)?;
        let actual = file.metadata().map_err(|_| CoreError::File("read"))?.len();
        if actual != size {
            return Err(CoreError::File("file changed"));
        }
        let start = u64::from(index) * CHUNK_BYTES;
        let in_file = size.saturating_sub(start).min(len);
        let mut plain = vec![0u8; to_usize(len)?];
        if in_file > 0 {
            file.seek(SeekFrom::Start(start))
                .map_err(|_| CoreError::File("read"))?;
            file.read_exact(&mut plain[..to_usize(in_file)?])
                .map_err(|_| CoreError::File("read"))?;
        }
        let recorded = chunk_hashes(path, chunk_count(padded))?;
        // Not a secret: a plain comparison is enough.
        if recorded.get(usize::from(index)) != Some(blake3::hash(&plain).as_bytes()) {
            return Err(CoreError::File("file changed"));
        }
        Ok(plain)
    }

    /// Records the chunk hashes `chunks` of the prepared file at `path`
    /// (`hashes`) in its sidecar, read-only, for `read_plain` to check each
    /// chunk against before it is sealed. One already there is refused
    /// (`File("file exists")`): the hashes of an imported file never change.
    pub fn record_chunk_hashes(path: &Path, chunks: &[[u8; 32]]) -> Result<()> {
        let sidecar = sidecar(path);
        let mut file = open_new(&sidecar).map_err(|e| {
            CoreError::File(if e.kind() == ErrorKind::AlreadyExists {
                "file exists"
            } else {
                "import"
            })
        })?;
        let bytes: Vec<u8> = chunks.iter().flatten().copied().collect();
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| CoreError::File("import"))?;
        drop(file);
        let mut perms = fs::metadata(&sidecar)
            .map_err(|_| CoreError::File("import"))?
            .permissions();
        perms.set_readonly(true);
        fs::set_permissions(&sidecar, perms).map_err(|_| CoreError::File("import"))
    }

    /// The BLAKE3 hashes of the file at `path`, whole and per chunk of its
    /// padded layout (`PlainHashes`), read once in 64 KiB pieces (never
    /// whole in memory). Never follows a symbolic link.
    pub fn hashes(path: &Path) -> Result<PlainHashes> {
        let mut file = open_read(path).map_err(open_error)?;
        let mut whole = blake3::Hasher::new();
        let mut chunk = blake3::Hasher::new();
        let mut chunks = Vec::new();
        let mut in_chunk = 0u64;
        let mut size = 0u64;
        let mut buf = vec![0u8; 64 << 10];
        loop {
            let n = match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err(CoreError::File("read")),
            };
            whole.update(&buf[..n]);
            size = size.saturating_add(n as u64);
            let mut rest = &buf[..n];
            while !rest.is_empty() {
                let room = to_usize(CHUNK_BYTES - in_chunk)?.min(rest.len());
                chunk.update(&rest[..room]);
                in_chunk += room as u64;
                rest = &rest[room..];
                if in_chunk == CHUNK_BYTES {
                    chunks.push(*chunk.finalize().as_bytes());
                    chunk.reset();
                    in_chunk = 0;
                }
            }
        }
        // The padding: zeros up to each chunk's plaintext length.
        let padded = padded_size(size);
        let zeros = vec![0u8; 64 << 10];
        let count = chunk_count(padded);
        while chunks.len() < usize::from(count) {
            let index = u16::try_from(chunks.len()).map_err(|_| CoreError::File("too large"))?;
            let mut missing = chunk_plain_len(padded, index) - in_chunk;
            while missing > 0 {
                let n = to_usize(missing)?.min(zeros.len());
                chunk.update(&zeros[..n]);
                missing -= n as u64;
            }
            chunks.push(*chunk.finalize().as_bytes());
            chunk.reset();
            in_chunk = 0;
        }
        Ok(PlainHashes {
            whole: *whole.finalize().as_bytes(),
            chunks,
        })
    }

    /// Writes the decrypted chunk `index` of a file of `size` bytes at its
    /// offset, dropping the bytes past `size` (the padding). Never creates
    /// the file: one erased while a download runs stays gone
    /// (`File("missing file")`).
    pub fn write_plain(path: &Path, size: u64, index: u16, plain: &[u8]) -> Result<()> {
        let mut file = no_follow(OpenOptions::new().write(true))
            .open(path)
            .map_err(open_error)?;
        let start = u64::from(index) * CHUNK_BYTES;
        let keep = size
            .saturating_sub(start)
            .min(u64::try_from(plain.len()).unwrap_or(u64::MAX));
        if keep == 0 {
            return Ok(());
        }
        file.seek(SeekFrom::Start(start))
            .map_err(|_| CoreError::File("write"))?;
        file.write_all(&plain[..to_usize(keep)?])
            .map_err(|_| CoreError::File("write"))?;
        // On disk before the chunk is recorded as downloaded.
        file.sync_data().map_err(|_| CoreError::File("write"))
    }

    /// BLAKE3 hash of the file at `path`, read in 64 KiB pieces (never
    /// whole in memory). Recorded at import (`attachments.plain_hash`), and
    /// checked by a recipient once a download is complete (the reference's
    /// `plain_hash`). Never follows a symbolic link.
    pub fn plain_hash(path: &Path) -> Result<[u8; 32]> {
        let mut file = open_read(path).map_err(open_error)?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 64 << 10];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    hasher.update(&buf[..n]);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Err(CoreError::File("read")),
            }
        }
        Ok(*hasher.finalize().as_bytes())
    }

    /// Checks that the prepared file at `path` is still the one imported:
    /// `size` bytes long and hashing to `hash` (`plain_hash`). Called before
    /// any re-encryption (same key, same nonces): a changed plaintext would
    /// reuse a nonce. `File("file changed")` otherwise.
    pub fn verify_plain(path: &Path, size: u64, hash: &[u8; 32]) -> Result<()> {
        let actual = fs::symlink_metadata(path).map_err(open_error)?.len();
        if actual != size {
            return Err(CoreError::File("file changed"));
        }
        let found = Self::plain_hash(path)?;
        // Not a secret: a plain comparison is enough.
        if &found != hash {
            return Err(CoreError::File("file changed"));
        }
        Ok(())
    }

    /// Erases the attachment row's directory and what it holds. Nothing
    /// there is not an error.
    pub fn remove(&self, id: &LocalId) -> Result<()> {
        match fs::remove_dir_all(self.dir(id)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(CoreError::File("remove")),
            _ => Ok(()),
        }
    }

    /// The local ids of the directories under `root` (entries named
    /// otherwise are not ours: left alone; an entry that cannot be read is
    /// skipped). None without `root`.
    pub fn stored(&self) -> Result<Vec<LocalId>> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(CoreError::File("list")),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if let Ok(bytes) = data_encoding::HEXLOWER.decode(name.as_bytes())
                && let Ok(id) = <[u8; 32]>::try_from(bytes)
            {
                ids.push(LocalId(id));
            }
        }
        Ok(ids)
    }
}

/// `import` without its cleanup: `src` renamed to `path`, or copied to
/// `file.tmp` (read without following a link), synced and renamed, then
/// removed; `path` checked to be a regular file (a link swapped in after
/// the first check is refused), then made read-only.
fn move_in(dir: &Path, path: &Path, src: &Path) -> Result<()> {
    fs::create_dir_all(dir).map_err(|_| CoreError::File("create directory"))?;
    if fs::rename(src, path).is_err() {
        let tmp = dir.join(TMP_NAME);
        let mut from = open_read(src).map_err(open_error)?;
        let mut to = open_new(&tmp).map_err(|_| CoreError::File("import"))?;
        std::io::copy(&mut from, &mut to)
            .and_then(|_| to.sync_all())
            .map_err(|_| CoreError::File("import"))?;
        drop(to);
        fs::rename(&tmp, path).map_err(|_| CoreError::File("import"))?;
        fs::remove_file(src).map_err(|_| CoreError::File("import"))?;
    }
    regular_file(path)?;
    let mut perms = fs::metadata(path)
        .map_err(|_| CoreError::File("import"))?
        .permissions();
    perms.set_readonly(true);
    fs::set_permissions(path, perms).map_err(|_| CoreError::File("import"))
}

fn open_error(e: std::io::Error) -> CoreError {
    CoreError::File(if e.kind() == ErrorKind::NotFound {
        "missing file"
    } else {
        "open"
    })
}

/// `Ok` when `path` itself (not what a link names) is a regular file;
/// `File("missing file")` when nothing is there, `File("not a file")` for
/// a symbolic link, a directory or anything else.
pub(crate) fn regular_file(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_file() => Ok(()),
        Ok(_) => Err(CoreError::File("not a file")),
        Err(e) => Err(open_error(e)),
    }
}

/// `options` refusing to open a symbolic link (`O_NOFOLLOW`): the open
/// fails (`ELOOP`) rather than reach what the link names.
fn no_follow(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options
}

/// `path` opened for reading, never through a symbolic link.
fn open_read(path: &Path) -> std::io::Result<File> {
    no_follow(OpenOptions::new().read(true)).open(path)
}

/// A new file at `path`, for writing; one already there (a link too) is
/// refused.
fn open_new(path: &Path) -> std::io::Result<File> {
    no_follow(OpenOptions::new().write(true).create_new(true)).open(path)
}

/// The sidecar of the prepared file at `path`: `<path>.chunks`.
fn sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(CHUNKS_SUFFIX);
    PathBuf::from(name)
}

/// The `count` chunk hashes recorded for the prepared file at `path`
/// (`record_chunk_hashes`); `File("file changed")` when none are, or not
/// that many.
fn chunk_hashes(path: &Path, count: u16) -> Result<Vec<[u8; 32]>> {
    let mut bytes = Vec::with_capacity(usize::from(count) * 32);
    open_read(&sidecar(path))
        .and_then(|mut f| f.read_to_end(&mut bytes))
        .map_err(|_| CoreError::File("file changed"))?;
    if bytes.len() != usize::from(count) * 32 {
        return Err(CoreError::File("file changed"));
    }
    Ok(bytes.as_chunks::<32>().0.to_vec())
}

fn to_usize(n: u64) -> Result<usize> {
    usize::try_from(n).map_err(|_| CoreError::File("too large"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreError;
    use crate::attachment::CHUNK_BYTES;
    use crate::attachment::crypto::{chunk_count, padded_size};

    /// The local id of an attachment I send with this wire id.
    fn mine(wire_id: u8) -> LocalId {
        LocalId::of(Direction::Out, None, &[wire_id; 16])
    }

    fn content(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8 + 1).collect()
    }

    /// The prepared file is moved under its local id and made read-only; a
    /// chunk read past the file end is padded with zeros up to the padded
    /// size.
    #[test]
    fn import_moves_and_reads_padded() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().join("attachments"));
        let src = dir.path().join("prepared.jpg");
        let data = content(5_000);
        std::fs::write(&src, &data).unwrap();
        let id = mine(0xab);
        let path = files.import(&id, &src).unwrap();
        assert!(!src.exists());
        let mut input = vec![Direction::Out as u8];
        input.extend_from_slice(&[0u8; 32]);
        input.extend_from_slice(&[0xab; 16]);
        let name =
            data_encoding::HEXLOWER.encode(&blake3::derive_key(labels::ATTACHMENT_LOCAL, &input));
        assert_eq!(path, dir.path().join("attachments").join(name).join("file"));
        assert!(std::fs::metadata(&path).unwrap().permissions().readonly());
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        // A second import under the same id is refused, the first kept.
        let again = dir.path().join("again.jpg");
        std::fs::write(&again, b"other").unwrap();
        assert_eq!(
            files.import(&id, &again),
            Err(CoreError::File("file exists"))
        );
        assert!(again.exists());
        assert!(std::fs::read(&path).unwrap() == data);
        let padded = padded_size(5_000);
        // No chunk hashes recorded yet: nothing is read to be sealed.
        assert_eq!(
            AttachmentFiles::read_plain(&path, 5_000, padded, 0),
            Err(CoreError::File("file changed"))
        );
        let hashes = AttachmentFiles::hashes(&path).unwrap();
        assert_eq!(hashes.whole, AttachmentFiles::plain_hash(&path).unwrap());
        AttachmentFiles::record_chunk_hashes(&path, &hashes.chunks).unwrap();
        assert_eq!(
            AttachmentFiles::record_chunk_hashes(&path, &hashes.chunks),
            Err(CoreError::File("file exists"))
        );
        let chunk = AttachmentFiles::read_plain(&path, 5_000, padded, 0).unwrap();
        assert_eq!(chunk.len() as u64, padded);
        assert_eq!(&chunk[..5_000], data.as_slice());
        assert!(chunk[5_000..].iter().all(|b| *b == 0));
        // No chunk past the last one.
        assert_eq!(
            AttachmentFiles::read_plain(&path, 5_000, padded, 1),
            Err(CoreError::File("no such chunk"))
        );
    }

    /// The hash recorded at import tells an intact prepared file from one
    /// edited in place, even at the same length.
    #[test]
    fn verify_plain_detects_a_same_length_edit() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().join("attachments"));
        let src = dir.path().join("prepared.bin");
        // Past one 64 KiB read piece.
        let data = content(200_000);
        std::fs::write(&src, &data).unwrap();
        let path = files.import(&mine(3), &src).unwrap();
        let hash = AttachmentFiles::plain_hash(&path).unwrap();
        assert_eq!(hash, *blake3::hash(&data).as_bytes());
        AttachmentFiles::verify_plain(&path, 200_000, &hash).unwrap();
        // The same length, one byte changed past the first piece.
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
        let mut edited = data.clone();
        edited[150_000] ^= 1;
        std::fs::write(&path, &edited).unwrap();
        assert_eq!(
            AttachmentFiles::verify_plain(&path, 200_000, &hash),
            Err(CoreError::File("file changed"))
        );
        // A wrong length is caught before hashing.
        assert_eq!(
            AttachmentFiles::verify_plain(&path, 199_999, &hash),
            Err(CoreError::File("file changed"))
        );
        files.remove(&mine(3)).unwrap();
        assert_eq!(
            AttachmentFiles::verify_plain(&path, 200_000, &hash),
            Err(CoreError::File("missing file"))
        );
    }

    /// A download writes each chunk at its offset, in any order; the
    /// padding past the file end is dropped.
    #[test]
    fn write_plain_then_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().to_path_buf());
        let size = 2 * CHUNK_BYTES + 1_000;
        let data = content(usize::try_from(size).unwrap());
        let padded = padded_size(size);
        assert_eq!(chunk_count(padded), 3);
        let chunk = |i: u16| {
            let start = usize::from(i) * usize::try_from(CHUNK_BYTES).unwrap();
            let end = (start + usize::try_from(CHUNK_BYTES).unwrap()).min(data.len());
            let mut plain = data[start..end].to_vec();
            if i == 2 {
                // The last chunk as decrypted: padded with zeros.
                plain.resize(usize::try_from(padded - 2 * CHUNK_BYTES).unwrap(), 0);
            }
            plain
        };
        let path = files.create(&mine(1)).unwrap();
        for i in [2u16, 0, 1] {
            AttachmentFiles::write_plain(&path, size, i, &chunk(i)).unwrap();
        }
        let written = std::fs::read(&path).unwrap();
        assert_eq!(written.len() as u64, size);
        assert!(written == data);
        // Read back as the sender would encrypt it, its chunk hashes those
        // of the chunks as decrypted (padding included).
        let hashes = AttachmentFiles::hashes(&path).unwrap();
        assert_eq!(hashes.whole, *blake3::hash(&data).as_bytes());
        let want: Vec<[u8; 32]> = (0..3)
            .map(|i| *blake3::hash(&chunk(i)).as_bytes())
            .collect();
        assert_eq!(hashes.chunks, want);
        AttachmentFiles::record_chunk_hashes(&path, &hashes.chunks).unwrap();
        for i in 0..3u16 {
            assert!(AttachmentFiles::read_plain(&path, size, padded, i).unwrap() == chunk(i));
        }
        // A file whose length is not the recorded one is never encrypted.
        assert_eq!(
            AttachmentFiles::read_plain(&path, size - 1, padded, 0),
            Err(CoreError::File("file changed"))
        );
    }

    /// Erasing removes the directory; a download still running cannot
    /// bring the file back.
    #[test]
    fn remove_erases_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().to_path_buf());
        let id = mine(7);
        let path = files.create(&id).unwrap();
        assert!(path.exists());
        files.remove(&id).unwrap();
        assert!(!path.parent().unwrap().exists());
        // Removing again is not an error.
        files.remove(&id).unwrap();
        assert_eq!(
            AttachmentFiles::write_plain(&path, 10, 0, &[1u8; 10]),
            Err(CoreError::File("missing file"))
        );
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }

    /// The directories listed are those named by a local id; anything else
    /// under the root is not ours.
    #[test]
    fn stored_lists_local_ids_only() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().join("attachments"));
        assert_eq!(files.stored().unwrap(), Vec::new(), "no root yet");
        files.create(&mine(1)).unwrap();
        files.create(&mine(2)).unwrap();
        std::fs::write(dir.path().join("attachments").join("notes.txt"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("attachments").join("ab")).unwrap();
        let mut found = files.stored().unwrap();
        found.sort_by_key(|id| id.0);
        let mut want = vec![mine(1), mine(2)];
        want.sort_by_key(|id| id.0);
        assert_eq!(found, want);
    }

    /// One wire id, three rows (mine, and two senders of the same
    /// reference): three directories, and erasing one keeps the others.
    #[test]
    fn rows_sharing_a_wire_id_keep_their_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().to_path_buf());
        let wire_id = [9u8; 16];
        let alice = Fingerprint([1; 32]);
        let bob = Fingerprint([2; 32]);
        let out = LocalId::of(Direction::Out, None, &wire_id);
        let from_alice = LocalId::of(Direction::In, Some(&alice), &wire_id);
        let from_bob = LocalId::of(Direction::In, Some(&bob), &wire_id);
        // Mine is not a received row with an all-zero sender either.
        let zero_in = LocalId::of(Direction::In, Some(&Fingerprint([0; 32])), &wire_id);
        assert!(out != from_alice && from_alice != from_bob && out != zero_in);
        let src = dir.path().join("prepared");
        std::fs::write(&src, b"prepared").unwrap();
        let prepared = files.import(&out, &src).unwrap();
        let a = files.create(&from_alice).unwrap();
        let b = files.create(&from_bob).unwrap();
        assert!(prepared != a && a != b && prepared != b);
        AttachmentFiles::write_plain(&a, 3, 0, b"abc").unwrap();
        files.remove(&from_alice).unwrap();
        assert!(!a.exists());
        assert!(b.exists());
        assert_eq!(std::fs::read(&prepared).unwrap(), b"prepared");
        files.remove(&from_bob).unwrap();
        assert_eq!(std::fs::read(&prepared).unwrap(), b"prepared");
    }

    /// The prepared file changed in place between two chunks, at the same
    /// length: the chunk read after is refused, never sealed under the key
    /// and nonce the first plaintext used.
    #[test]
    fn chunk_changed_between_reads_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().join("attachments"));
        let size = CHUNK_BYTES + 5_000;
        let src = dir.path().join("prepared");
        std::fs::write(&src, content(usize::try_from(size).unwrap())).unwrap();
        let path = files.import(&mine(5), &src).unwrap();
        let hashes = AttachmentFiles::hashes(&path).unwrap();
        AttachmentFiles::record_chunk_hashes(&path, &hashes.chunks).unwrap();
        let padded = padded_size(size);
        AttachmentFiles::read_plain(&path, size, padded, 0).unwrap();
        AttachmentFiles::read_plain(&path, size, padded, 1).unwrap();
        // Edited in place (made writable first), length kept.
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
        let mut f = OpenOptions::new().write(true).open(&path).unwrap();
        f.seek(SeekFrom::Start(CHUNK_BYTES + 10)).unwrap();
        f.write_all(b"X").unwrap();
        drop(f);
        assert!(AttachmentFiles::read_plain(&path, size, padded, 0).is_ok());
        assert_eq!(
            AttachmentFiles::read_plain(&path, size, padded, 1),
            Err(CoreError::File("file changed"))
        );
    }

    /// The chunk hashes cover the padding: an empty file and one of
    /// exactly one chunk.
    #[test]
    fn hashes_cover_the_padding() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        std::fs::write(&empty, b"").unwrap();
        let h = AttachmentFiles::hashes(&empty).unwrap();
        assert_eq!(h.whole, *blake3::hash(b"").as_bytes());
        assert_eq!(h.chunks, vec![*blake3::hash(&[0u8; 1024]).as_bytes()]);
        let full = dir.path().join("full");
        let data = content(usize::try_from(CHUNK_BYTES).unwrap());
        std::fs::write(&full, &data).unwrap();
        let h = AttachmentFiles::hashes(&full).unwrap();
        assert_eq!(h.chunks, vec![*blake3::hash(&data).as_bytes()]);
    }

    /// A symbolic link is never imported, moved in as a source, read,
    /// hashed nor written through.
    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().join("attachments"));
        let secret = dir.path().join("barking.db");
        std::fs::write(&secret, b"keys").unwrap();
        let link = dir.path().join("staged");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert_eq!(
            files.import(&mine(6), &link),
            Err(CoreError::File("not a file"))
        );
        assert_eq!(
            files.import_source(&mine(6), &link),
            Err(CoreError::File("not a file"))
        );
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "left where it was"
        );
        assert!(!files.dir(&mine(6)).exists());
        assert!(AttachmentFiles::plain_hash(&link).is_err());
        assert!(AttachmentFiles::hashes(&link).is_err());
        assert!(AttachmentFiles::read_plain(&link, 4, 1024, 0).is_err());
        assert!(AttachmentFiles::write_plain(&link, 4, 0, b"evil").is_err());
        assert_eq!(std::fs::read(&secret).unwrap(), b"keys");
        // A directory is no file either.
        assert_eq!(
            files.import(&mine(7), dir.path()),
            Err(CoreError::File("not a file"))
        );
    }

    /// A failed import leaves no directory behind.
    #[test]
    fn failed_import_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().join("attachments"));
        let id = mine(4);
        assert_eq!(
            files.import(&id, &dir.path().join("absent")),
            Err(CoreError::File("missing file"))
        );
        assert!(!files.dir(&id).exists());
    }
}
