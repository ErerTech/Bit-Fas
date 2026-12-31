//! Random tokens, pairing codes and constant-time comparison.
//!
//! * Pairing codes are short enough to type (12 characters, ~60 bits) and die
//!   with the session or after a few minutes.
//! * Device tokens are 32 random bytes and are only ever stored as a BLAKE3
//!   digest, so a leaked database file does not leak live credentials.

use std::time::{Duration, SystemTime};

use rand::RngCore;

/// Unambiguous alphabet for human-typed pairing codes (no I, L, O, U, 0, 1).
pub const PAIRING_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTVWXYZ23456789";

/// Length of a generated pairing code.
pub const PAIRING_CODE_LEN: usize = 12;

/// Bytes of entropy in a device token.
pub const DEVICE_TOKEN_BYTES: usize = 32;

fn fill_random(buf: &mut [u8]) {
    rand::rngs::OsRng.fill_bytes(buf);
}

/// Hex-encode `bytes` bytes of OS randomness.
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    fill_random(&mut buf);
    let mut out = String::with_capacity(bytes * 2);
    for byte in buf {
        out.push(hex_digit(byte >> 4));
        out.push(hex_digit(byte & 0x0f));
    }
    out
}

fn hex_digit(value: u8) -> char {
    match value {
        0..=9 => (b'0' + value) as char,
        _ => (b'a' + (value - 10)) as char,
    }
}

/// Generate a human-typeable pairing code using rejection sampling so every
/// character is uniformly distributed.
pub fn generate_pairing_code() -> String {
    let alphabet_len = PAIRING_ALPHABET.len() as u8;
    // Largest multiple of the alphabet length that fits in a byte, used to
    // reject the biased tail of the byte range.
    let limit = (256u16 / alphabet_len as u16 * alphabet_len as u16) as u8;

    let mut out = String::with_capacity(PAIRING_CODE_LEN);
    while out.len() < PAIRING_CODE_LEN {
        let mut buf = [0u8; 64];
        fill_random(&mut buf);
        for byte in buf {
            if byte < limit {
                let index = (byte % alphabet_len) as usize;
                out.push(PAIRING_ALPHABET[index] as char);
                if out.len() == PAIRING_CODE_LEN {
                    break;
                }
            }
        }
    }
    out
}

/// Generate a fresh device token (returned to the browser once, stored hashed).
pub fn generate_device_token() -> String {
    random_hex(DEVICE_TOKEN_BYTES)
}

/// Opaque identifier for files, devices, uploads and pairing requests.
pub fn generate_id(prefix: &str) -> String {
    format!("{prefix}_{}", random_hex(9))
}

/// BLAKE3 digest of a token, used as the stored form of the token.
pub fn token_fingerprint(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

/// Compare two strings without leaking their contents through timing.
pub fn constant_time_eq(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Normalize a code typed by a human: upper-case, strip separators.
pub fn normalize_pairing_code(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(|c| c.to_uppercase())
        .collect()
}

/// A value with an expiry time.
#[derive(Debug, Clone)]
pub struct Ticket {
    token: String,
    issued_at: SystemTime,
    expires_at: SystemTime,
}

impl Ticket {
    pub fn new(token: String, ttl: Duration) -> Self {
        let issued_at = SystemTime::now();
        Self {
            token,
            issued_at,
            expires_at: issued_at + ttl,
        }
    }

    /// A ticket with a fresh random pairing code.
    pub fn pairing(ttl: Duration) -> Self {
        Self::new(generate_pairing_code(), ttl)
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn issued_at(&self) -> SystemTime {
        self.issued_at
    }

    pub fn expires_at(&self) -> SystemTime {
        self.expires_at
    }

    pub fn is_expired(&self) -> bool {
        SystemTime::now() >= self.expires_at
    }

    pub fn remaining(&self) -> Duration {
        self.expires_at
            .duration_since(SystemTime::now())
            .unwrap_or(Duration::ZERO)
    }

    /// Check a candidate code in constant time. Returns `Err(expired)` for
    /// expired tickets even when the code matches, so nothing is reusable.
    pub fn verify(&self, candidate: &str) -> Result<(), bool> {
        if self.is_expired() {
            return Err(true);
        }
        if constant_time_eq(&persisted_code(&self.token), &persisted_code(candidate)) {
            Ok(())
        } else {
            Err(false)
        }
    }
}

fn persisted_code(code: &str) -> String {
    normalize_pairing_code(code)
}

/// Milliseconds since midnight 1970-01-01 UTC, for IPC and JSON.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis() as u64
}

/// Convert a `SystemTime` to epoch milliseconds.
pub fn to_ms(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_codes_are_unique_and_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let code = generate_pairing_code();
            assert_eq!(code.len(), PAIRING_CODE_LEN);
            assert!(code.chars().all(|c| PAIRING_ALPHABET.contains(&(c as u8))));
            assert!(seen.insert(code));
        }
    }

    #[test]
    fn codes_are_case_and_separator_insensitive() {
        let ticket = Ticket::new("ABCD-EFGH-JKMN".to_string(), Duration::from_secs(60));
        assert!(ticket.verify("abcd efgh jkmn").is_ok());
        assert!(ticket.verify("ABCDEFGHJKMN").is_ok());
        assert!(ticket.verify("ABCDEFGHJKMP").is_err());
    }

    #[test]
    fn expired_tickets_reject_the_right_code() {
        let ticket = Ticket::new("AAAA-BBBB-CCCC".to_string(), Duration::ZERO);
        assert!(ticket.is_expired());
        // Err(true) means "expired", which is distinguishable from "wrong code".
        assert_eq!(ticket.verify("AAAABBBBCCCC"), Err(true));
    }

    #[test]
    fn tickets_expire_after_their_ttl() {
        let ticket = Ticket::pairing(Duration::from_millis(30));
        assert!(!ticket.is_expired());
        std::thread::sleep(Duration::from_millis(60));
        assert!(ticket.is_expired());
        assert_eq!(ticket.remaining(), Duration::ZERO);
    }

    #[test]
    fn constant_time_eq_behaves_like_eq() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "ab"));
        assert!(constant_time_eq("", ""));
    }

    #[test]
    fn tokens_are_long_and_never_repeat() {
        let a = generate_device_token();
        let b = generate_device_token();
        assert_eq!(a.len(), DEVICE_TOKEN_BYTES * 2);
        assert_ne!(a, b);
        // The fingerprint is stable but does not contain the token.
        assert_eq!(token_fingerprint(&a), token_fingerprint(&a));
        assert!(!token_fingerprint(&a).contains(&a));
    }

    #[test]
    fn generated_ids_are_prefixed() {
        let id = generate_id("dev");
        assert!(id.starts_with("dev_"));
        assert_eq!(id.len(), 4 + 18);
    }
}
