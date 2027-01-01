//! File-name sanitization and collision-free destination paths.
//!
//! A browser uploads a *name*, never a path. These functions make sure the name
//! cannot escape the destination directory, cannot collide with an existing
//! file, and stays valid on Windows, macOS and Linux.

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};

/// Maximum number of characters we keep from a user supplied name.
pub const MAX_FILENAME_CHARS: usize = 180;

/// Characters that are invalid on at least one supported filesystem.
const INVALID_CHARS: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// Windows reserved device names (compared case-insensitively).
const RESERVED_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Sanitize a bare file name received from a client.
///
/// Returns an error when the input tries to be a path (`/`, `\`, `.`, `..`) and
/// otherwise returns a cleaned-up name that is safe to place in a directory.
pub fn sanitize_filename(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidName("file name is empty".to_string()));
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        return Err(CoreError::InvalidName(
            "file name must not contain path separators".to_string(),
        ));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(CoreError::InvalidName(
            "file name must not be a relative path marker".to_string(),
        ));
    }

    let mut cleaned = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        let bad = ch.is_control() || INVALID_CHARS.contains(&ch);
        cleaned.push(if bad { '_' } else { ch });
    }

    // Leading/trailing whitespace and trailing dots are silently stripped by
    // some filesystems, which would let two names collide.
    let cleaned = cleaned.trim_matches(|c: char| c == ' ').to_string();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return Err(CoreError::InvalidName(
            "file name is empty after sanitizing".to_string(),
        ));
    }

    let mut cleaned = truncate_keep_extension(&cleaned, MAX_FILENAME_CHARS);

    // Reserved names are reserved with or without an extension on Windows
    // ("NUL.txt" is still a device), so look at the stem only.
    let stem = cleaned
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if RESERVED_NAMES.contains(&stem.as_str()) {
        cleaned = format!("file-{cleaned}");
    }

    Ok(cleaned)
}

/// Shorten `name` to `max_chars`, keeping the extension when possible.
fn truncate_keep_extension(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_string();
    }
    let path = Path::new(name);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_string())
        .filter(|e| e.chars().count() <= 16);
    match ext {
        Some(ext) => {
            let stem_budget = max_chars.saturating_sub(ext.chars().count() + 1);
            let stem: String = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .chars()
                .take(stem_budget)
                .collect();
            format!("{stem}.{ext}")
        }
        None => name.chars().take(max_chars).collect(),
    }
}

/// Pick a path in `dir` for `name` that does not overwrite an existing file.
///
/// Returns `Ok(path)` even if the name is unchanged. The check is a *best
/// effort* against concurrent creators; the atomic rename that follows still
/// uses `create_new` semantics where the platform allows it.
pub fn unique_destination(dir: &Path, name: &str) -> Result<PathBuf> {
    let name = sanitize_filename(name)?;
    let candidate = dir.join(&name);
    if !candidate.exists() {
        return Ok(candidate);
    }

    let path = Path::new(&name);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_string());

    for counter in 1..=9999u32 {
        let file_name = match &ext {
            Some(ext) => format!("{stem} ({counter}).{ext}"),
            None => format!("{stem} ({counter})"),
        };
        let candidate = dir.join(file_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(CoreError::Other(
        "too many files with the same name in the destination folder".to_string(),
    ))
}

/// Message used when every `name (n).ext` variant is taken.
pub const NO_FREE_NAME: &str = "too many files with the same name in the destination folder";

/// How many `name (n).ext` variants are tried before giving up.
const MAX_NAME_ATTEMPTS: u32 = 10_000;

/// Candidate destination paths for `name` inside `dir`, nearest first:
/// `note.txt`, `note (1).txt`, `note (2).txt`, ...
///
/// The candidates are only *names*; nothing is created and nothing is claimed.
/// Callers decide how to take one: [`reserve_destination`] creates it with
/// `create_new`, and `fsutil::install_completed` links or moves a finished file
/// onto it.
pub struct DestinationNames {
    dir: PathBuf,
    name: String,
    stem: String,
    ext: Option<String>,
    next: u32,
}

impl Iterator for DestinationNames {
    type Item = PathBuf;

    fn next(&mut self) -> Option<PathBuf> {
        if self.next >= MAX_NAME_ATTEMPTS {
            return None;
        }
        let counter = self.next;
        self.next += 1;
        if counter == 0 {
            return Some(self.dir.join(&self.name));
        }
        let file_name = match &self.ext {
            Some(ext) => format!("{} ({counter}).{ext}", self.stem),
            None => format!("{} ({counter})", self.stem),
        };
        Some(self.dir.join(file_name))
    }
}

/// Build the candidate list for `name`, sanitizing the name first.
pub fn destination_names(dir: &Path, name: &str) -> Result<DestinationNames> {
    let name = sanitize_filename(name)?;
    let path = Path::new(&name);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_string());
    Ok(DestinationNames {
        dir: dir.to_path_buf(),
        name,
        stem,
        ext,
        next: 0,
    })
}

/// Atomically reserve a fresh destination path in `dir` for `name`.
///
/// Unlike [`unique_destination`], this creates the file with `create_new`, so
/// two concurrent uploads of the same name can never pick the same path and
/// silently overwrite each other. The file it creates is an empty placeholder:
/// callers that want to install a finished file should use
/// `fsutil::install_completed`, which never leaves one behind.
pub fn reserve_destination(dir: &Path, name: &str) -> Result<PathBuf> {
    for candidate in destination_names(dir, name)? {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(CoreError::Io(err)),
        }
    }
    Err(CoreError::Other(NO_FREE_NAME.to_string()))
}

/// True when `candidate` is inside `base` after normalization.
///
/// Used as a defence in depth check before any rename/delete of a staging file.
pub fn is_within(base: &Path, candidate: &Path) -> bool {
    let base = normalize_lexically(base);
    let candidate = normalize_lexically(candidate);
    candidate.starts_with(&base) && candidate != base
}

/// Normalize `.`/`..` without touching the filesystem (we may not have the file yet).
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Cheap, human friendly MIME type for the download response.
pub fn mime_for_name(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "md" | "log" => "text/plain; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "csv" => "text/csv; charset=utf-8",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "apk" => "application/vnd.android.package-archive",
        "dmg" => "application/x-apple-diskimage",
        "exe" => "application/vnd.microsoft.portable-executable",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_normal_names() {
        assert_eq!(
            sanitize_filename("holiday-photo.jpg").unwrap(),
            "holiday-photo.jpg"
        );
        assert_eq!(sanitize_filename("  spaced.txt ").unwrap(), "spaced.txt");
        assert_eq!(sanitize_filename("résumé.pdf").unwrap(), "résumé.pdf");
    }

    #[test]
    fn rejects_paths_and_traversal() {
        for bad in [
            "../etc/passwd",
            "..\\windows\\system32\\config",
            "a/b",
            "..",
            ".",
            "",
            "   ",
            "/etc/passwd",
        ] {
            assert!(
                sanitize_filename(bad).is_err(),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn replaces_unsafe_characters() {
        assert_eq!(sanitize_filename("a:b*c?.txt").unwrap(), "a_b_c_.txt");
        assert_eq!(
            sanitize_filename("null\0byte.txt").unwrap(),
            "null_byte.txt"
        );
    }

    #[test]
    fn strips_trailing_dots_and_spaces() {
        assert_eq!(sanitize_filename("report.").unwrap(), "report");
        assert_eq!(sanitize_filename("report . .").unwrap(), "report");
    }

    #[test]
    fn escapes_windows_device_names() {
        assert_eq!(sanitize_filename("nul").unwrap(), "file-nul");
        assert_eq!(sanitize_filename("COM1.txt").unwrap(), "file-COM1.txt");
        // Not reserved: "console" merely starts with "con".
        assert_eq!(sanitize_filename("console.log").unwrap(), "console.log");
    }

    #[test]
    fn truncates_long_names_keeping_extension() {
        let long = format!("{}.zip", "a".repeat(400));
        let out = sanitize_filename(&long).unwrap();
        assert_eq!(out.chars().count(), MAX_FILENAME_CHARS);
        assert!(out.ends_with(".zip"));
    }

    #[test]
    fn unique_destination_avoids_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("photo.jpg"), b"one").unwrap();

        let first = unique_destination(dir.path(), "photo.jpg").unwrap();
        assert_eq!(first.file_name().unwrap(), "photo (1).jpg");
        std::fs::write(&first, b"two").unwrap();

        let second = unique_destination(dir.path(), "photo.jpg").unwrap();
        assert_eq!(second.file_name().unwrap(), "photo (2).jpg");

        let fresh = unique_destination(dir.path(), "other.jpg").unwrap();
        assert_eq!(fresh.file_name().unwrap(), "other.jpg");
    }

    #[test]
    fn reserve_destination_is_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let first = reserve_destination(dir.path(), "photo.jpg").unwrap();
        assert_eq!(first.file_name().unwrap(), "photo.jpg");
        assert!(first.exists());
        let second = reserve_destination(dir.path(), "photo.jpg").unwrap();
        assert_eq!(second.file_name().unwrap(), "photo (1).jpg");
        assert_ne!(first, second);
    }

    #[test]
    fn reserve_destination_rejects_paths() {
        let dir = tempfile::tempdir().unwrap();
        assert!(reserve_destination(dir.path(), "../../etc/cron.d/x").is_err());
    }

    #[test]
    fn unique_destination_sanitizes_first() {
        let dir = tempfile::tempdir().unwrap();
        assert!(unique_destination(dir.path(), "../escape.txt").is_err());
    }

    #[test]
    fn containment_check() {
        let base = Path::new("/home/me/Bit-Fast/Incoming");
        assert!(is_within(
            base,
            Path::new("/home/me/Bit-Fast/Incoming/a.part")
        ));
        assert!(is_within(
            base,
            Path::new("/home/me/Bit-Fast/Incoming/x/../a.part")
        ));
        assert!(!is_within(
            base,
            Path::new("/home/me/Bit-Fast/Incoming/../a.part")
        ));
        assert!(!is_within(base, Path::new("/etc/passwd")));
        assert!(!is_within(base, base));
    }

    #[test]
    fn mime_lookup() {
        assert_eq!(mime_for_name("a.PDF"), "application/pdf");
        assert_eq!(mime_for_name("noext"), "application/octet-stream");
    }
}
