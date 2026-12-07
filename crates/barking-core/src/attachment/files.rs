//! Local attachment files (spec partie B, plan "local files"): one
//! directory per attachment under the device's `attachments_dir`, named by
//! the wire id in lowercase hex, holding `file`, the plaintext.
//!
//! The sender keeps the prepared file it was given and encrypts each chunk
//! as it uploads; the recipient decrypts each chunk into the same layout,
//! at its offset. A path is only ever built from a wire id, never from a
//! name received in a reference. The sender's file never changes once
//! imported (a re-upload encrypts it again under the same key and nonces):
//! it is made read-only, and `read_plain` refuses a file whose length is
//! not the one recorded. Errors name the operation, never the path.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::CHUNK_BYTES;
use super::crypto::chunk_plain_len;
use crate::{CoreError, Result};

/// Name of the plaintext file inside an attachment's directory.
const FILE_NAME: &str = "file";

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

    fn dir(&self, wire_id: &[u8; 16]) -> PathBuf {
        self.root.join(data_encoding::HEXLOWER.encode(wire_id))
    }

    /// Moves the prepared file `src` to `<hex wire id>/file`: a rename, else
    /// (another volume) a copy then the source removed. The file is then
    /// read-only. A file already there under this wire id is refused.
    pub fn import(&self, wire_id: &[u8; 16], src: &Path) -> Result<PathBuf> {
        let dir = self.dir(wire_id);
        fs::create_dir_all(&dir).map_err(|_| CoreError::File("create directory"))?;
        let path = dir.join(FILE_NAME);
        if fs::symlink_metadata(&path).is_ok() {
            return Err(CoreError::File("file exists"));
        }
        if fs::rename(src, &path).is_err() {
            if let Err(e) = fs::copy(src, &path) {
                let _ = fs::remove_file(&path);
                return Err(open_error(e));
            }
            if fs::remove_file(src).is_err() {
                let _ = fs::remove_file(&path);
                return Err(CoreError::File("import"));
            }
        }
        let mut perms = fs::metadata(&path)
            .map_err(|_| CoreError::File("import"))?
            .permissions();
        perms.set_readonly(true);
        fs::set_permissions(&path, perms).map_err(|_| CoreError::File("import"))?;
        Ok(path)
    }

    /// Creates `<hex wire id>/file` for a download, empty: each chunk is
    /// written at its offset (`write_plain`), the file growing sparse. An
    /// existing file is kept as is (a download resumed).
    pub fn create(&self, wire_id: &[u8; 16]) -> Result<PathBuf> {
        let dir = self.dir(wire_id);
        fs::create_dir_all(&dir).map_err(|_| CoreError::File("create directory"))?;
        let path = dir.join(FILE_NAME);
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|_| CoreError::File("create"))?;
        Ok(path)
    }

    /// Plaintext of chunk `index` of a file of `size` bytes padded to
    /// `padded`: the file bytes at its offset, then zeros past `size`.
    /// `File("no such chunk")` past the last chunk; `File("file changed")`
    /// if the file is no longer `size` bytes long.
    pub fn read_plain(path: &Path, size: u64, padded: u64, index: u16) -> Result<Vec<u8>> {
        let len = chunk_plain_len(padded, index);
        if len == 0 || size > padded {
            return Err(CoreError::File("no such chunk"));
        }
        let mut file = File::open(path).map_err(open_error)?;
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
        Ok(plain)
    }

    /// Writes the decrypted chunk `index` of a file of `size` bytes at its
    /// offset, dropping the bytes past `size` (the padding). Never creates
    /// the file: one erased while a download runs stays gone
    /// (`File("missing file")`).
    pub fn write_plain(path: &Path, size: u64, index: u16, plain: &[u8]) -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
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
        Ok(())
    }

    /// Erases the attachment's directory and what it holds. Nothing there
    /// is not an error.
    pub fn remove(&self, wire_id: &[u8; 16]) -> Result<()> {
        match fs::remove_dir_all(self.dir(wire_id)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(CoreError::File("remove")),
            _ => Ok(()),
        }
    }
}

fn open_error(e: std::io::Error) -> CoreError {
    CoreError::File(if e.kind() == ErrorKind::NotFound {
        "missing file"
    } else {
        "open"
    })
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

    fn content(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8 + 1).collect()
    }

    /// The prepared file is moved under its wire id; a chunk read past the
    /// file end is padded with zeros up to the padded size.
    #[test]
    fn import_moves_and_reads_padded() {
        let dir = tempfile::tempdir().unwrap();
        let files = AttachmentFiles::new(dir.path().join("attachments"));
        let src = dir.path().join("prepared.jpg");
        let data = content(5_000);
        std::fs::write(&src, &data).unwrap();
        let wire_id = [0xabu8; 16];
        let path = files.import(&wire_id, &src).unwrap();
        assert!(!src.exists());
        assert_eq!(
            path,
            dir.path()
                .join("attachments")
                .join("abababababababababababababababab")
                .join("file")
        );
        let padded = padded_size(5_000);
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
        let path = files.create(&[1u8; 16]).unwrap();
        for i in [2u16, 0, 1] {
            AttachmentFiles::write_plain(&path, size, i, &chunk(i)).unwrap();
        }
        let written = std::fs::read(&path).unwrap();
        assert_eq!(written.len() as u64, size);
        assert!(written == data);
        // Read back as the sender would encrypt it.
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
        let wire_id = [7u8; 16];
        let path = files.create(&wire_id).unwrap();
        assert!(path.exists());
        files.remove(&wire_id).unwrap();
        assert!(!path.parent().unwrap().exists());
        // Removing again is not an error.
        files.remove(&wire_id).unwrap();
        assert_eq!(
            AttachmentFiles::write_plain(&path, 10, 0, &[1u8; 10]),
            Err(CoreError::File("missing file"))
        );
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }
}
