//! HTTP `Range` header parsing for resumable downloads (RFC 7233, single range).
//!
//! The release supports one byte range per request. Multi-range requests are
//! legal but rare for file transfer; per the RFC we answer them with a normal
//! `200 OK` and the full body instead of building a multipart response.

/// Inclusive byte range: `[start, end]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    pub fn len(&self) -> u64 {
        self.end - self.start + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// `Content-Range` value for a `206 Partial Content` response.
    pub fn content_range(&self, size: u64) -> String {
        format!("bytes {}-{}/{}", self.start, self.end, size)
    }
}

/// Outcome of parsing a `Range` header for a known resource size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeSpec {
    /// No `Range` header: serve the whole file.
    None,
    /// A single satisfiable range: serve `206`.
    Single(ByteRange),
    /// Several ranges requested; we serve the whole file instead.
    Multiple,
    /// Header present but syntactically invalid: ignore it (serve `200`).
    Invalid,
    /// Syntactically fine but nothing is left to send: `416`.
    Unsatisfiable,
}

/// Parse a `Range` header value against a resource of `size` bytes.
pub fn parse_range_header(value: &str, size: u64) -> RangeSpec {
    let value = value.trim();
    if value.is_empty() {
        return RangeSpec::None;
    }
    let Some(rest) = value.strip_prefix("bytes=") else {
        return RangeSpec::Invalid;
    };
    let specs: Vec<&str> = rest
        .split(',')
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect();
    if specs.is_empty() {
        return RangeSpec::Invalid;
    }
    if specs.len() > 1 {
        // Check the parts so a nonsense header is still reported as invalid,
        // but we deliberately do not serve multipart responses.
        for spec in &specs {
            if parse_single(spec, size).is_none() {
                return RangeSpec::Invalid;
            }
        }
        return RangeSpec::Multiple;
    }

    match parse_single(specs[0], size) {
        Some(Some(range)) => RangeSpec::Single(range),
        Some(None) => RangeSpec::Unsatisfiable,
        None => RangeSpec::Invalid,
    }
}

/// `None` = syntactically invalid, `Some(None)` = unsatisfiable,
/// `Some(Some(range))` = usable range.
fn parse_single(spec: &str, size: u64) -> Option<Option<ByteRange>> {
    if spec.is_empty() {
        return None;
    }
    let (first, last) = spec.split_once('-')?;
    let first = first.trim();
    let last = last.trim();

    if first.is_empty() {
        // Suffix form: "-500" means the final 500 bytes.
        let suffix = parse_u64(last)?;
        if suffix == 0 || size == 0 {
            return Some(None);
        }
        let start = size.saturating_sub(suffix);
        return Some(Some(ByteRange {
            start,
            end: size - 1,
        }));
    }

    let start = parse_u64(first)?;
    if size == 0 || start >= size {
        return Some(None);
    }

    let end = if last.is_empty() {
        size - 1
    } else {
        let requested_end = parse_u64(last)?;
        if requested_end < start {
            // "bytes=10-5": syntactically invalid per RFC 7233.
            return None;
        }
        requested_end.min(size - 1)
    };

    Some(Some(ByteRange { start, end }))
}

fn parse_u64(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_header_means_full_file() {
        assert_eq!(parse_range_header("", 1000), RangeSpec::None);
        assert_eq!(parse_range_header("   ", 1000), RangeSpec::None);
    }

    #[test]
    fn explicit_ranges() {
        assert_eq!(
            parse_range_header("bytes=0-99", 1000),
            RangeSpec::Single(ByteRange { start: 0, end: 99 })
        );
        assert_eq!(
            parse_range_header("bytes=100-", 1000),
            RangeSpec::Single(ByteRange {
                start: 100,
                end: 999
            })
        );
        assert_eq!(
            parse_range_header("bytes=-100", 1000),
            RangeSpec::Single(ByteRange {
                start: 900,
                end: 999
            })
        );
    }

    #[test]
    fn end_is_clamped_to_the_file_size() {
        assert_eq!(
            parse_range_header("bytes=100-5000", 1000),
            RangeSpec::Single(ByteRange {
                start: 100,
                end: 999
            })
        );
    }

    #[test]
    fn whole_file_range() {
        assert_eq!(
            parse_range_header("bytes=0-999", 1000),
            RangeSpec::Single(ByteRange { start: 0, end: 999 })
        );
        // A single byte file.
        assert_eq!(
            parse_range_header("bytes=0-0", 1),
            RangeSpec::Single(ByteRange { start: 0, end: 0 })
        );
    }

    #[test]
    fn unsatisfiable_ranges() {
        assert_eq!(
            parse_range_header("bytes=1000-", 1000),
            RangeSpec::Unsatisfiable
        );
        assert_eq!(
            parse_range_header("bytes=5000-6000", 1000),
            RangeSpec::Unsatisfiable
        );
        assert_eq!(
            parse_range_header("bytes=-0", 1000),
            RangeSpec::Unsatisfiable
        );
        // An empty file has no satisfiable range at all.
        assert_eq!(parse_range_header("bytes=0-", 0), RangeSpec::Unsatisfiable);
        assert_eq!(parse_range_header("bytes=-10", 0), RangeSpec::Unsatisfiable);
    }

    #[test]
    fn invalid_ranges_are_ignored_not_fatal() {
        assert_eq!(
            parse_range_header("bytes=abc-def", 1000),
            RangeSpec::Invalid
        );
        assert_eq!(parse_range_header("items=0-10", 1000), RangeSpec::Invalid);
        assert_eq!(parse_range_header("bytes=5-1", 1000), RangeSpec::Invalid);
        assert_eq!(parse_range_header("bytes=", 1000), RangeSpec::Invalid);
        assert_eq!(parse_range_header("bytes=-", 1000), RangeSpec::Invalid);
        assert_eq!(parse_range_header("bytes=1-2-3", 1000), RangeSpec::Invalid);
        assert_eq!(parse_range_header("bytes=+1-2", 1000), RangeSpec::Invalid);
    }

    #[test]
    fn multiple_ranges_serve_the_whole_file() {
        assert_eq!(
            parse_range_header("bytes=0-99,200-299", 1000),
            RangeSpec::Multiple
        );
        // Even when one part is unsatisfiable we answer with the full file.
        assert_eq!(
            parse_range_header("bytes=0-99,5000-6000", 1000),
            RangeSpec::Multiple
        );
    }

    #[test]
    fn suffix_longer_than_file_returns_everything() {
        assert_eq!(
            parse_range_header("bytes=-5000", 1000),
            RangeSpec::Single(ByteRange { start: 0, end: 999 })
        );
    }

    #[test]
    fn content_range_formatting() {
        let range = ByteRange { start: 10, end: 19 };
        assert_eq!(range.len(), 10);
        assert_eq!(range.content_range(100), "bytes 10-19/100");
    }

    #[test]
    fn whitespace_is_tolerated() {
        assert_eq!(
            parse_range_header("  bytes = 0-9 ", 100),
            RangeSpec::Invalid
        );
        assert_eq!(
            parse_range_header("bytes= 0 - 9 ", 100),
            RangeSpec::Single(ByteRange { start: 0, end: 9 })
        );
    }
}
