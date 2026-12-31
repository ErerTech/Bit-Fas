//! Positional file writes and directory helpers.
//!
//! Upload chunks are written at an absolute offset so a retried or duplicate
//! chunk can never shift the bytes that follow it. On Unix this uses `pwrite`
//! through [`std::os::unix::fs::FileExt::write_all_at`]; elsewhere the caller's
//! per-upload lock plus an explicit seek gives the same result.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Write `buf` at `offset`, handling partial writes.
///
/// Callers must serialize writes to the same file (Bit-Fast keeps one in-flight
/// upload stream per file, guarded by a per-upload mutex).
pub fn write_all_at(file: &File, offset: u64, mut buf: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        while !buf.is_empty() {
            match file.write_at(buf, offset) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write whole chunk at offset",
                    ))
                }
                Ok(written) => buf = &buf[written..],
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    #[cfg(not(unix))]
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = file.try_clone()?;
        file.seek(SeekFrom::Start(offset))?;
        while !buf.is_empty() {
            match file.write(buf) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write whole chunk at offset",
                    ))
                }
                Ok(written) => buf = &buf[written..],
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }
}

/// Create a new staging file, failing if it already exists.
pub fn create_staging_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
}

/// Open an existing staging file for positioned writes.
pub fn open_staging_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open(path)
}

/// Flush a file's data and metadata to disk.
pub fn sync_file(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Best-effort directory fsync so a rename survives a power cut on Unix.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let handle = File::open(dir)?;
        handle.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Create a directory (and parents) if missing.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn writes_at_offsets_without_shifting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.bin");
        let file = create_staging_file(&path).unwrap();

        write_all_at(&file, 8, b"world").unwrap();
        write_all_at(&file, 0, b"hello!!!").unwrap();
        sync_file(&file).unwrap();

        let mut contents = Vec::new();
        File::open(&path)
            .unwrap()
            .read_to_end(&mut contents)
            .unwrap();
        assert_eq!(contents, b"hello!!!world");
    }

    #[test]
    fn duplicate_writes_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.bin");
        let file = create_staging_file(&path).unwrap();
        write_all_at(&file, 4, b"0123").unwrap();
        write_all_at(&file, 4, b"0123").unwrap();
        sync_file(&file).unwrap();

        let mut contents = Vec::new();
        File::open(&path)
            .unwrap()
            .read_to_end(&mut contents)
            .unwrap();
        assert_eq!(contents.len(), 8);
        assert_eq!(&contents[..4], &[0u8, 0, 0, 0]);
        assert_eq!(&contents[4..], b"0123");
    }

    #[test]
    fn staging_file_is_not_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.part");
        create_staging_file(&path).unwrap();
        assert!(create_staging_file(&path).is_err());
    }

    #[test]
    fn creates_parent_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/c/file.part");
        create_staging_file(&path).unwrap();
        assert!(path.exists());
    }
}
