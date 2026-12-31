//! BLAKE3 checksums of completed files, streamed with a bounded buffer.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::error::{CoreError, Result};

/// Read buffer for hashing. 1 MiB keeps syscall overhead low without holding
/// any meaningful amount of the file in memory.
const HASH_BUFFER_BYTES: usize = 1024 * 1024;

/// Result of hashing a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChecksum {
    /// Lowercase hex BLAKE3 digest.
    pub hex: String,
    /// Number of bytes hashed.
    pub bytes: u64,
}

/// Hash a file synchronously, streaming through a 1 MiB buffer.
pub fn checksum_file_blocking(path: &Path) -> Result<FileChecksum> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; HASH_BUFFER_BYTES];
    let mut total = 0u64;
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                hasher.update(&buffer[..read]);
                total += read as u64;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(CoreError::Io(err)),
        }
    }
    Ok(FileChecksum {
        hex: hasher.finalize().to_hex().to_string(),
        bytes: total,
    })
}

/// Hash a file on the blocking pool so the async runtime stays responsive.
pub async fn checksum_file(path: &Path) -> Result<FileChecksum> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || checksum_file_blocking(&path))
        .await
        .map_err(|err| CoreError::Other(format!("checksum task failed: {err}")))?
}

/// Hash an in-memory buffer (used in tests and for small protocol payloads).
pub fn checksum_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_the_blake3_reference_vectors() {
        // BLAKE3 official test vectors (empty input and "abc").
        assert_eq!(
            checksum_bytes(b""),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
        assert_eq!(
            checksum_bytes(b"abc"),
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
    }

    #[test]
    fn file_and_memory_hashes_agree() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.bin");
        let payload: Vec<u8> = (0..2_500_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &payload).unwrap();

        let checksum = checksum_file_blocking(&path).unwrap();
        assert_eq!(checksum.bytes, payload.len() as u64);
        assert_eq!(checksum.hex, checksum_bytes(&payload));
    }

    #[test]
    fn empty_file_hashes_to_the_empty_digest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.bin");
        std::fs::write(&path, b"").unwrap();
        let checksum = checksum_file_blocking(&path).unwrap();
        assert_eq!(checksum.bytes, 0);
        assert_eq!(checksum.hex, checksum_bytes(b""));
    }

    #[test]
    fn missing_files_report_io_errors() {
        let dir = tempfile::tempdir().unwrap();
        assert!(checksum_file_blocking(&dir.path().join("nope.bin")).is_err());
    }

    #[tokio::test]
    async fn async_wrapper_hashes_on_the_blocking_pool() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.bin");
        std::fs::write(&path, b"bit-fast").unwrap();
        let checksum = checksum_file(&path).await.unwrap();
        assert_eq!(checksum.hex, checksum_bytes(b"bit-fast"));
    }
}
