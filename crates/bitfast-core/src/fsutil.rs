//! Positional file writes and directory helpers.
//!
//! Upload chunks are written at an absolute offset so a retried or duplicate
//! chunk can never shift the bytes that follow it. On Unix this uses `pwrite`
//! through [`std::os::unix::fs::FileExt::write_all_at`]; elsewhere the caller's
//! per-upload lock plus an explicit seek gives the same result.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};
use crate::sanitize;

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

/// Install a fully written staging file in `dir` under `display_name`.
///
/// Returns the path the file ended up at; the name can differ from
/// `display_name` when it is already taken (`note.txt` -> `note (1).txt`).
///
/// ## Why not just rename
///
/// `std::fs::rename` replaces the destination on Unix, so it would destroy a
/// file the user already has; on Windows the same call fails with
/// `ERROR_ALREADY_EXISTS` when the name exists. Reserving the name first with
/// `create_new` and then renaming the staging file *over that placeholder* works
/// on Unix but fails on Windows for exactly that reason - completed uploads were
/// unrecoverable there.
///
/// ## What this does instead
///
/// The finished file is hard-linked into a free name and the staging file is
/// unlinked afterwards. Both names share one inode in between, so the final name
/// never shows a partially written file: it appears with its complete content or
/// not at all. `hard_link` creates the destination only when the name is free
/// and does so atomically, on NTFS as well as on POSIX filesystems, so an
/// existing user file is never replaced.
///
/// Filesystems without hard links (exFAT/FAT32 sticks, some SMB shares) fall
/// back to claiming the name with `create_new` and then moving the staging file
/// onto that empty placeholder: Unix replaces the placeholder in one atomic
/// step, Windows first removes the placeholder because a Windows rename refuses
/// to replace anything. If another process takes the name in that window the
/// rename fails with `AlreadyExists` and the next candidate is tried - it can
/// never overwrite that other file.
///
/// Only files this function created are removed by it: the caller's staging file
/// and (in the fallback) its own empty placeholder. The staging file is deleted
/// once the destination exists; if that unlink fails the upload still succeeded
/// and the leftover `.part` is simply swept up by the next recovery.
pub fn install_completed(staging: &Path, dir: &Path, display_name: &str) -> Result<PathBuf> {
    for candidate in sanitize::destination_names(dir, display_name)? {
        match std::fs::hard_link(staging, &candidate) {
            Ok(()) => {
                drop_staging(staging);
                sync_parent(&candidate);
                return Ok(candidate);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            // Anything else means this filesystem cannot make hard links (or
            // this user may not): the fallback has its own error handling.
            Err(_) => return claim_and_move(staging, dir, display_name),
        }
    }
    Err(CoreError::Other(sanitize::NO_FREE_NAME.to_string()))
}

/// Fallback for filesystems without hard links: claim a free name with an empty
/// placeholder and move the finished staging file onto it.
fn claim_and_move(staging: &Path, dir: &Path, display_name: &str) -> Result<PathBuf> {
    for candidate in sanitize::destination_names(dir, display_name)? {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(placeholder) => drop(placeholder),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(CoreError::Io(err)),
        }

        // Windows: a rename onto an existing file is refused, so the empty
        // placeholder created above is removed first. Unix: the rename replaces
        // it atomically, so it stays until then.
        #[cfg(windows)]
        match std::fs::remove_file(&candidate) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(CoreError::Io(err)),
        }

        match std::fs::rename(staging, &candidate) {
            Ok(()) => {
                sync_parent(&candidate);
                return Ok(candidate);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                // Drop our own placeholder so a failed install leaves no
                // zero-byte file behind next to the user's real ones.
                let _ = std::fs::remove_file(&candidate);
                return Err(CoreError::Io(err));
            }
        }
    }
    Err(CoreError::Other(sanitize::NO_FREE_NAME.to_string()))
}

/// Remove the staging file after its content has been installed.
///
/// A failure here must not fail the upload: the destination is already complete
/// and correct, and the leftover `.part` is cleaned up by recovery.
fn drop_staging(staging: &Path) {
    let _ = std::fs::remove_file(staging);
}

fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = sync_dir(parent);
    }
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

    /// A finished staging file ends up at its final name with its exact bytes,
    /// and the staging file itself is gone.
    #[test]
    fn installs_a_completed_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let incoming = dir.path().join("Incoming");
        let staging_dir = incoming.join(".bitfast-partial");
        ensure_dir(&staging_dir).unwrap();

        let staging = staging_dir.join("upload.part");
        std::fs::write(&staging, b"holiday photos").unwrap();

        let installed = install_completed(&staging, &incoming, "trip.jpg").unwrap();
        assert_eq!(installed, incoming.join("trip.jpg"));
        assert_eq!(std::fs::read(&installed).unwrap(), b"holiday photos");
        assert!(
            !staging.exists(),
            "the staging file must not survive the install"
        );

        // Exactly one file in the destination folder: no placeholder, no copy.
        let names: Vec<String> = std::fs::read_dir(&incoming)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .filter(|name| !name.starts_with('.'))
            .collect();
        assert_eq!(names, vec!["trip.jpg".to_string()]);
    }

    /// An existing user file is never replaced: the upload takes the next free
    /// name and the original bytes stay untouched.
    #[test]
    fn never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let incoming = dir.path().join("Incoming");
        let staging_dir = incoming.join(".bitfast-partial");
        ensure_dir(&staging_dir).unwrap();

        let user_file = incoming.join("report.pdf");
        std::fs::write(&user_file, b"the user's own file").unwrap();

        let staging = staging_dir.join("upload.part");
        std::fs::write(&staging, b"a new upload").unwrap();

        let installed = install_completed(&staging, &incoming, "report.pdf").unwrap();
        assert_eq!(installed, incoming.join("report (1).pdf"));
        assert_eq!(std::fs::read(&user_file).unwrap(), b"the user's own file");
        assert_eq!(std::fs::read(&installed).unwrap(), b"a new upload");
        assert!(!staging.exists());
    }

    /// The install must not leave a zero-byte placeholder behind when the caller
    /// later discards the transfer.
    #[test]
    fn a_failed_install_leaves_no_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let incoming = dir.path().join("Incoming");
        ensure_dir(&incoming).unwrap();

        // The staging file does not exist, so every attempt fails.
        let missing = dir.path().join("gone.part");
        let result = install_completed(&missing, &incoming, "photo.jpg");
        assert!(result.is_err());

        let leftovers: Vec<String> = std::fs::read_dir(&incoming)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
    }
}
