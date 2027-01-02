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

use std::net::SocketAddr;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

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

/// Name the session certificate is issued for.
///
/// The client pins the fingerprint rather than the name, so this only matters
/// for tools that inspect the certificate (`openssl s_client` and friends).
pub const CERTIFICATE_NAME: &str = "bitfast.local";

/// The crypto provider used for every TLS connection: ring, TLS 1.3 only.
///
/// Choosing it explicitly (instead of relying on the process-wide default)
/// keeps the behaviour identical on Android, iOS and desktop, where several
/// libraries may otherwise race to install a default provider.
///
/// rustls marks the ring provider deprecated because it has no post-quantum key
/// exchange. Bit-Fast pins the certificate by fingerprint, so the key exchange
/// family never decides who is trusted; staying on ring also keeps the build
/// free of aws-lc-rs, which needs a C/nasm toolchain on Windows.
#[allow(deprecated)]
pub fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A rustls client that trusts exactly one certificate fingerprint.
///
/// Anything else - a different host, an expired certificate, a corporate
/// interception proxy - fails the handshake before any application data moves.
pub fn pinned_client_config(fingerprint: &Fingerprint) -> Result<Arc<ClientConfig>> {
    let verifier = Arc::new(PinnedVerifier {
        expected: fingerprint.clone(),
    });
    let config = ClientConfig::builder_with_provider(crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| CoreError::Other(format!("could not configure TLS: {err}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Open a pinned TLS 1.3 connection to `address`.
pub async fn connect_pinned(
    address: SocketAddr,
    fingerprint: &Fingerprint,
) -> Result<TlsStream<TcpStream>> {
    let connector = TlsConnector::from(pinned_client_config(fingerprint)?);
    let stream = TcpStream::connect(address).await.map_err(CoreError::Io)?;
    let server_name = ServerName::try_from(CERTIFICATE_NAME.to_string())
        .map_err(|err| CoreError::Other(format!("bad TLS server name: {err}")))?;
    connector
        .connect(server_name, stream)
        .await
        .map_err(|err| CoreError::Other(format!("TLS handshake failed: {err}")))
}

/// Verifier that accepts a certificate only if its SHA-256 fingerprint matches
/// the pin from the pairing payload.
#[derive(Debug)]
struct PinnedVerifier {
    expected: Fingerprint,
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let presented = Fingerprint::of_certificate(end_entity.as_ref());
        if self.expected.matches(&presented) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &crypto_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &crypto_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        crypto_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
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
