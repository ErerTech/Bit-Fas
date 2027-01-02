//! Certificate fingerprints for the native (TLS) transport.
//!
//! Native clients do not use a certificate authority: the host mints an
//! ephemeral self-signed certificate per session and puts its SHA-256
//! fingerprint in the QR pairing payload. The client pins that fingerprint, so
//! a host that presents any other certificate is rejected before a single byte
//! is exchanged.
//!
//! Fingerprints are compared in constant time and are case/separator
//! insensitive on input, so a fingerprint printed by the OS, by `openssl` or by
//! Bit-Fast itself all parse to the same value.

use crate::error::{CoreError, Result};
use crate::tokens::constant_time_eq;

/// Length of a SHA-256 fingerprint written as hex, without separators.
pub const FINGERPRINT_HEX_LEN: usize = 64;

/// A SHA-256 certificate fingerprint, normalized to lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint(String);

impl Fingerprint {
    /// Compute the fingerprint of a DER-encoded certificate.
    pub fn of_certificate(der: &[u8]) -> Self {
        let digest = sha256(der);
        let mut hex = String::with_capacity(FINGERPRINT_HEX_LEN);
        for byte in digest {
            hex.push(char::from_digit((byte >> 4) as u32, 16).unwrap_or('0'));
            hex.push(char::from_digit((byte & 0x0f) as u32, 16).unwrap_or('0'));
        }
        Self(hex)
    }

    /// Parse a fingerprint written by a human or by another tool.
    ///
    /// Accepts `aa:bb:...`, `AA-BB-...`, spaces and the bare hex form; rejects
    /// anything that is not exactly 32 bytes of hex once separators are removed.
    pub fn parse(value: &str) -> Result<Self> {
        let mut hex = String::with_capacity(FINGERPRINT_HEX_LEN);
        for ch in value.chars() {
            match ch {
                ':' | '-' | ' ' | '\t' => continue,
                _ => {
                    if !ch.is_ascii_hexdigit() {
                        return Err(CoreError::BadRequest(format!(
                            "certificate fingerprint contains {ch:?}, which is not hex"
                        )));
                    }
                    hex.push(ch.to_ascii_lowercase());
                }
            }
        }
        if hex.len() != FINGERPRINT_HEX_LEN {
            return Err(CoreError::BadRequest(format!(
                "a SHA-256 certificate fingerprint is {FINGERPRINT_HEX_LEN} hex characters, got {}",
                hex.len()
            )));
        }
        Ok(Self(hex))
    }

    /// Lowercase hex, no separators - the form that travels in QR codes.
    pub fn as_hex(&self) -> &str {
        &self.0
    }

    /// `AA:BB:...` - the form humans compare against `openssl x509 -fingerprint`.
    pub fn as_colon_hex(&self) -> String {
        let mut out = String::with_capacity(FINGERPRINT_HEX_LEN + FINGERPRINT_HEX_LEN / 2);
        for (index, chunk) in self.0.as_bytes().chunks(2).enumerate() {
            if index > 0 {
                out.push(':');
            }
            out.push(char::from(chunk[0]));
            out.push(char::from(chunk[1]));
        }
        out.to_ascii_uppercase()
    }

    /// Constant-time comparison: a pin must not leak how much of it matched.
    pub fn matches(&self, other: &Fingerprint) -> bool {
        constant_time_eq(&self.0, &other.0)
    }
}

/// SHA-256 of `bytes`.
fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic stand-in for a certificate: the fingerprint only has to
    /// be a stable function of the bytes handed to it.
    fn fake_cert(seed: u8) -> Vec<u8> {
        (0..64u8).map(|index| index.wrapping_add(seed)).collect()
    }

    #[test]
    fn a_matching_fingerprint_is_accepted() {
        let der = fake_cert(7);
        let pinned = Fingerprint::of_certificate(&der);
        let presented = Fingerprint::of_certificate(&der);
        assert!(pinned.matches(&presented));
        assert_eq!(pinned.as_hex().len(), FINGERPRINT_HEX_LEN);
    }

    #[test]
    fn a_different_certificate_is_rejected() {
        let pinned = Fingerprint::of_certificate(&fake_cert(7));
        let presented = Fingerprint::of_certificate(&fake_cert(8));
        assert!(!pinned.matches(&presented));
        assert_ne!(pinned.as_hex(), presented.as_hex());
    }

    #[test]
    fn fingerprints_are_stable_and_hex() {
        let der = fake_cert(1);
        let first = Fingerprint::of_certificate(&der);
        let second = Fingerprint::of_certificate(&der);
        assert_eq!(first.as_hex(), second.as_hex());
        assert!(first.as_hex().chars().all(|ch| ch.is_ascii_hexdigit()));
        assert!(first.as_hex().chars().all(|ch| !ch.is_ascii_uppercase()));
    }

    #[test]
    fn parsing_normalizes_separators_and_case() {
        let hex = Fingerprint::of_certificate(&fake_cert(3));
        let colon = hex.as_colon_hex();
        let lower = colon.to_ascii_lowercase();
        let parsed = Fingerprint::parse(&colon).unwrap();
        assert_eq!(parsed.as_hex(), hex.as_hex());
        assert!(parsed.matches(&hex));
        assert!(Fingerprint::parse(&lower).unwrap().matches(&hex));
        assert!(Fingerprint::parse(&hex.as_hex().to_ascii_uppercase())
            .unwrap()
            .matches(&hex));
    }

    #[test]
    fn malformed_fingerprints_are_rejected() {
        assert!(Fingerprint::parse("").is_err());
        assert!(Fingerprint::parse("abcd").is_err());
        // 63 characters: one byte short.
        assert!(Fingerprint::parse(&"a".repeat(63)).is_err());
        // Right length, wrong alphabet.
        assert!(Fingerprint::parse(&"z".repeat(64)).is_err());
        assert!(Fingerprint::parse("aa:bb:cc").is_err());
    }

    #[test]
    fn the_colon_form_is_for_humans_only() {
        let hex = Fingerprint::of_certificate(&fake_cert(9));
        let colon = hex.as_colon_hex();
        assert!(colon.contains(':'));
        assert_eq!(colon.to_ascii_lowercase().replace(':', ""), hex.as_hex());
        assert_eq!(Fingerprint::parse(&colon).unwrap(), hex);
    }
}
