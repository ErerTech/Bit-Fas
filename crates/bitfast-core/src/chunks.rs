//! Chunk bookkeeping for resumable uploads.
//!
//! The chunk map is the single source of truth for "what has landed on disk".
//! It is persisted as a compact run-length string (`"0-12,14-20"`) so a host
//! restart can rebuild the exact resume state without re-hashing the file.

use crate::error::{CoreError, Result};

/// Bitmap of completed chunks for one upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkTracker {
    size_bytes: u64,
    chunk_size: u64,
    total_chunks: u32,
    words: Vec<u64>,
}

impl ChunkTracker {
    /// Create an empty tracker for an upload of `size_bytes`.
    ///
    /// `chunk_size` must be greater than zero; zero-byte uploads have zero
    /// chunks and are immediately "finished".
    pub fn new(size_bytes: u64, chunk_size: u64) -> Result<Self> {
        if chunk_size == 0 {
            return Err(CoreError::BadRequest(
                "chunk size must be greater than zero".to_string(),
            ));
        }
        let total = if size_bytes == 0 {
            0
        } else {
            size_bytes.div_ceil(chunk_size)
        };
        if total > u32::MAX as u64 {
            return Err(CoreError::UploadTooLarge {
                size: size_bytes,
                limit: u32::MAX as u64 * chunk_size,
            });
        }
        let words = vec![0u64; (total as usize).div_ceil(64)];
        Ok(Self {
            size_bytes,
            chunk_size,
            total_chunks: total as u32,
            words,
        })
    }

    /// Rebuild a tracker from persisted state (used after a host restart).
    pub fn restore(size_bytes: u64, chunk_size: u64, encoded: &str) -> Result<Self> {
        let mut tracker = Self::new(size_bytes, chunk_size)?;
        tracker.apply_encoded(encoded)?;
        Ok(tracker)
    }

    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    pub fn chunk_size(&self) -> u64 {
        self.chunk_size
    }

    pub fn total_chunks(&self) -> u32 {
        self.total_chunks
    }

    /// Byte offset where `index` starts, if the index exists.
    pub fn offset(&self, index: u32) -> Option<u64> {
        if index >= self.total_chunks {
            return None;
        }
        Some(index as u64 * self.chunk_size)
    }

    /// Number of bytes chunk `index` must contain (the last chunk is shorter).
    pub fn chunk_len(&self, index: u32) -> Option<u64> {
        let offset = self.offset(index)?;
        Some((self.size_bytes - offset).min(self.chunk_size))
    }

    /// Index that owns `offset` (used to validate boundary conditions).
    pub fn index_of_offset(&self, offset: u64) -> Option<u32> {
        if offset >= self.size_bytes {
            return None;
        }
        Some((offset / self.chunk_size) as u32)
    }

    pub fn is_completed(&self, index: u32) -> bool {
        if index >= self.total_chunks {
            return false;
        }
        let word = self.words[index as usize / 64];
        let bit = index % 64;
        word & (1u64 << bit) != 0
    }

    /// Mark a chunk as written. Returns `true` when this was a new chunk, so
    /// callers can distinguish first-time writes from idempotent repeats.
    pub fn mark_completed(&mut self, index: u32) -> Result<bool> {
        if index >= self.total_chunks {
            return Err(CoreError::ChunkOutOfRange {
                index,
                total: self.total_chunks,
            });
        }
        let word = &mut self.words[index as usize / 64];
        let bit = 1u64 << (index % 64);
        let already = *word & bit != 0;
        *word |= bit;
        Ok(!already)
    }

    pub fn missing_chunks(&self) -> Vec<u32> {
        (0..self.total_chunks)
            .filter(|index| !self.is_completed(*index))
            .collect()
    }

    pub fn completed_chunks(&self) -> Vec<u32> {
        (0..self.total_chunks)
            .filter(|index| self.is_completed(*index))
            .collect()
    }

    pub fn missing_count(&self) -> u32 {
        (0..self.total_chunks)
            .filter(|index| !self.is_completed(*index))
            .count() as u32
    }

    pub fn is_finished(&self) -> bool {
        self.missing_count() == 0
    }

    /// Bytes covered by fully written chunks.
    pub fn completed_bytes(&self) -> u64 {
        (0..self.total_chunks)
            .filter(|index| self.is_completed(*index))
            .filter_map(|index| self.chunk_len(index))
            .sum()
    }

    /// Next chunk the client should send, if any.
    pub fn next_missing(&self) -> Option<u32> {
        (0..self.total_chunks).find(|index| !self.is_completed(*index))
    }

    /// Compact, persistent form: `"0-12,14,16-20"`.
    pub fn encode(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut run_start: Option<u32> = None;
        let mut run_end = 0u32;
        for index in self.completed_chunks() {
            match run_start {
                None => {
                    run_start = Some(index);
                    run_end = index;
                }
                Some(_) if index == run_end + 1 => run_end = index,
                Some(start) => {
                    parts.push(format_run(start, run_end));
                    run_start = Some(index);
                    run_end = index;
                }
            }
        }
        if let Some(start) = run_start {
            parts.push(format_run(start, run_end));
        }
        parts.join(",")
    }

    /// Load completed chunks from a persisted string. Rejects anything that
    /// points outside this upload, so a corrupt row cannot read past the file.
    pub fn apply_encoded(&mut self, encoded: &str) -> Result<()> {
        let encoded = encoded.trim();
        if encoded.is_empty() {
            return Ok(());
        }
        for part in encoded.split(',') {
            let part = part.trim();
            if part.is_empty() {
                return Err(corrupt_map(encoded));
            }
            let (start, end) = match part.split_once('-') {
                Some((start, end)) => (parse_index(start, encoded)?, parse_index(end, encoded)?),
                None => {
                    let only = parse_index(part, encoded)?;
                    (only, only)
                }
            };
            if start > end || end >= self.total_chunks {
                return Err(corrupt_map(encoded));
            }
            for index in start..=end {
                self.mark_completed(index)?;
            }
        }
        Ok(())
    }
}

fn format_run(start: u32, end: u32) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

fn parse_index(raw: &str, whole: &str) -> Result<u32> {
    raw.trim().parse::<u32>().map_err(|_| corrupt_map(whole))
}

fn corrupt_map(encoded: &str) -> CoreError {
    CoreError::Db(format!(
        "stored chunk map is not valid for this upload: {encoded}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn a_zero_byte_file_has_no_chunks_and_rejects_every_index() {
        let mut tracker = ChunkTracker::new(0, MIB).unwrap();

        assert_eq!(tracker.total_chunks(), 0);
        assert_eq!(tracker.missing_count(), 0);
        assert!(tracker.missing_chunks().is_empty());

        // Nothing can be addressed: no offset, no length, no completion bit.
        assert_eq!(tracker.offset(0), None);
        assert_eq!(tracker.chunk_len(0), None);
        assert!(!tracker.is_completed(0));
        assert!(matches!(
            tracker.mark_completed(0),
            Err(CoreError::ChunkOutOfRange { index: 0, total: 0 })
        ));
    }

    #[test]
    fn chunk_math_for_exact_multiple() {
        let tracker = ChunkTracker::new(24 * MIB, 8 * MIB).unwrap();
        assert_eq!(tracker.total_chunks(), 3);
        assert_eq!(tracker.chunk_len(0), Some(8 * MIB));
        assert_eq!(tracker.chunk_len(2), Some(8 * MIB));
        assert_eq!(tracker.offset(2), Some(16 * MIB));
        assert_eq!(tracker.chunk_len(3), None);
        assert_eq!(tracker.offset(3), None);
    }

    #[test]
    fn chunk_math_for_partial_last_chunk() {
        let tracker = ChunkTracker::new(20 * MIB + 123, 8 * MIB).unwrap();
        assert_eq!(tracker.total_chunks(), 3);
        assert_eq!(tracker.chunk_len(2), Some(4 * MIB + 123));
        assert_eq!(tracker.completed_bytes(), 0);
    }

    #[test]
    fn single_byte_upload_has_one_chunk() {
        let tracker = ChunkTracker::new(1, 8 * MIB).unwrap();
        assert_eq!(tracker.total_chunks(), 1);
        assert_eq!(tracker.chunk_len(0), Some(1));
    }

    #[test]
    fn empty_upload_is_finished_immediately() {
        let tracker = ChunkTracker::new(0, 8 * MIB).unwrap();
        assert_eq!(tracker.total_chunks(), 0);
        assert!(tracker.is_finished());
        assert_eq!(tracker.chunk_len(0), None);
        assert_eq!(tracker.encode(), "");
    }

    #[test]
    fn zero_chunk_size_is_rejected() {
        assert!(ChunkTracker::new(10, 0).is_err());
    }

    #[test]
    fn boundaries_map_to_the_expected_chunk() {
        let tracker = ChunkTracker::new(20 * MIB, 8 * MIB).unwrap();
        assert_eq!(tracker.index_of_offset(0), Some(0));
        assert_eq!(tracker.index_of_offset(8 * MIB - 1), Some(0));
        assert_eq!(tracker.index_of_offset(8 * MIB), Some(1));
        assert_eq!(tracker.index_of_offset(20 * MIB - 1), Some(2));
        assert_eq!(tracker.index_of_offset(20 * MIB), None);
    }

    #[test]
    fn marking_is_idempotent_and_reports_novelty() {
        let mut tracker = ChunkTracker::new(24 * MIB, 8 * MIB).unwrap();
        assert!(tracker.mark_completed(1).unwrap());
        assert!(!tracker.mark_completed(1).unwrap());
        assert!(tracker.is_completed(1));
        assert!(!tracker.is_completed(0));
        assert_eq!(tracker.completed_bytes(), 8 * MIB);
        assert_eq!(tracker.missing_chunks(), vec![0, 2]);
        assert_eq!(tracker.completed_chunks(), vec![1]);
        assert_eq!(tracker.next_missing(), Some(0));
    }

    #[test]
    fn out_of_range_marks_are_rejected() {
        let mut tracker = ChunkTracker::new(24 * MIB, 8 * MIB).unwrap();
        assert!(matches!(
            tracker.mark_completed(3),
            Err(CoreError::ChunkOutOfRange { index: 3, total: 3 })
        ));
        assert!(matches!(
            tracker.mark_completed(u32::MAX),
            Err(CoreError::ChunkOutOfRange { .. })
        ));
    }

    #[test]
    fn duplicates_do_not_change_completed_bytes() {
        let mut tracker = ChunkTracker::new(24 * MIB, 8 * MIB).unwrap();
        tracker.mark_completed(0).unwrap();
        let after_first = tracker.completed_bytes();
        tracker.mark_completed(0).unwrap();
        assert_eq!(tracker.completed_bytes(), after_first);
    }

    #[test]
    fn encoding_round_trips() {
        let mut tracker = ChunkTracker::new(20 * 8 * MIB, 8 * MIB).unwrap();
        for index in [0, 1, 2, 5, 9, 10, 11, 19] {
            tracker.mark_completed(index).unwrap();
        }
        assert_eq!(tracker.encode(), "0-2,5,9-11,19");

        let restored = ChunkTracker::restore(20 * 8 * MIB, 8 * MIB, &tracker.encode()).unwrap();
        assert_eq!(restored, tracker);
    }

    #[test]
    fn corrupt_maps_are_rejected() {
        // Out of range, inverted, garbage and empty entries.
        for bad in [
            "0-3",
            "5-2",
            "x",
            "0,,1",
            "-1",
            "0-",
            "99999999999999999999",
        ] {
            assert!(
                ChunkTracker::restore(24 * MIB, 8 * MIB, bad).is_err(),
                "{bad:?} should not load"
            );
        }
    }

    #[test]
    fn restore_rejects_boundary_index() {
        // 3 chunks exist (0,1,2); index 3 is not a chunk.
        assert!(ChunkTracker::restore(24 * MIB, 8 * MIB, "3").is_err());
        assert!(ChunkTracker::restore(24 * MIB, 8 * MIB, "2").is_ok());
    }

    #[test]
    fn wide_bitmaps_work() {
        // 1 TiB at 8 MiB chunks = 131072 chunks = 2048 bitmap words.
        let size = 1024 * 1024 * MIB;
        let mut tracker = ChunkTracker::new(size, 8 * MIB).unwrap();
        assert_eq!(tracker.total_chunks(), 131_072);
        tracker.mark_completed(70).unwrap();
        tracker.mark_completed(131_071).unwrap();
        assert!(tracker.is_completed(70));
        assert!(tracker.is_completed(131_071));
        assert!(!tracker.is_completed(131_070));
        let restored = ChunkTracker::restore(size, 8 * MIB, &tracker.encode()).unwrap();
        assert_eq!(restored.completed_chunks(), vec![70, 131_071]);
    }

    #[test]
    fn finished_only_when_every_chunk_landed() {
        let mut tracker = ChunkTracker::new(24 * MIB, 8 * MIB).unwrap();
        tracker.mark_completed(0).unwrap();
        tracker.mark_completed(2).unwrap();
        assert!(!tracker.is_finished());
        assert_eq!(tracker.missing_count(), 1);
        tracker.mark_completed(1).unwrap();
        assert!(tracker.is_finished());
        assert_eq!(tracker.next_missing(), None);
    }
}
