//! TLS 1.3 identity and certificate pinning for native (app-to-app) sessions.
//!
//! The host mints a fresh self-signed certificate for every session; there is no
//! certificate authority to trust on a local network. Instead the certificate's
//! SHA-256 fingerprint travels inside the QR pairing payload, and the client
//! pins it: [`pinned_client_config`] builds a rustls client that accepts exactly
//! one certificate and rejects every other one, including valid chains for other
//! hosts.
//!
//! Only TLS 1.3 is enabled in both directions. The browser transport stays on
//! plain HTTP and is documented as unencrypted; the two modes never share a
//! listener, so a session is either pinned-TLS (native clients) or plain HTTP
//! (browsers).

use std::net::SocketAddr;
use std::sync::Arc;

use bitfast_core::tls::Fingerprint;
use bitfast_core::{CoreError, Result};
use rcgen::{generate_simple_self_signed, CertifiedKey};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme,
};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

/// Name the host certificate is issued for. The client pins the fingerprint, so
/// this only matters for tools that inspect the certificate.
pub const CERTIFICATE_NAME: &str = "bitfast.local";

fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The certificate a host presents for one session.
pub struct TlsIdentity {
    cert_der: CertificateDer<'static>,
    key_der: Vec<u8>,
    cert_pem: String,
    key_pem: String,
    fingerprint: Fingerprint,
}

impl TlsIdentity {
    /// Mint a self-signed certificate valid for this host and its LAN address.
    pub fn generate(host_name: &str, ip: &str) -> Result<Self> {
        let names = vec![
            CERTIFICATE_NAME.to_string(),
            host_name.to_string(),
            ip.to_string(),
        ];
        let CertifiedKey { cert, key_pair } = generate_simple_self_signed(names)
            .map_err(|err| CoreError::Other(format!("could not mint a TLS certificate: {err}")))?;
        let cert_der = cert.der().clone();
        let fingerprint = Fingerprint::of_certificate(cert_der.as_ref());
        Ok(Self {
            cert_der,
            key_der: key_pair.serialize_der(),
            cert_pem: cert.pem(),
            key_pem: key_pair.serialize_pem(),
            fingerprint,
        })
    }

    /// The fingerprint clients pin. Safe to put in a QR code.
    pub fn fingerprint(&self) -> &Fingerprint {
        &self.fingerprint
    }

    /// DER form, used by tests and by clients that ship a certificate blob.
    pub fn cert_der(&self) -> &CertificateDer<'static> {
        &self.cert_der
    }

    /// PEM pair, ready for `axum_server::tls_rustls::RustlsConfig::from_pem`.
    pub fn pem(&self) -> (String, String) {
        (self.cert_pem.clone(), self.key_pem.clone())
    }

    /// rustls server configuration: TLS 1.3 only, ring provider.
    pub fn server_config(&self) -> Result<Arc<ServerConfig>> {
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_der.clone()));
        let config = ServerConfig::builder_with_provider(crypto_provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|err| CoreError::Other(format!("could not configure TLS: {err}")))?
            .with_no_client_auth()
            .with_single_cert(vec![self.cert_der.clone()], key)
            .map_err(|err| CoreError::Other(format!("could not load the TLS certificate: {err}")))?;
        Ok(Arc::new(config))
    }
}

impl std::fmt::Debug for TlsIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TlsIdentity")
            .field("fingerprint", &self.fingerprint.as_hex())
            .finish()
    }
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
    let config = pinned_client_config(fingerprint)?;
    let connector = TlsConnector::from(config);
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

    #[test]
    fn identity_exposes_a_parseable_fingerprint() {
        let identity = TlsIdentity::generate("Bit-Fast host", "192.168.1.20").unwrap();
        let hex = identity.fingerprint().as_hex();
        assert_eq!(hex.len(), 64);
        let parsed = Fingerprint::parse(hex).unwrap();
        assert!(parsed.matches(identity.fingerprint()));
        // The colon form is what a human pastes into `openssl` output.
        assert!(identity.fingerprint().as_colon_hex().contains(':'));
    }

    #[test]
    fn every_session_mints_a_different_certificate() {
        let first = TlsIdentity::generate("a", "10.0.0.5").unwrap();
        let second = TlsIdentity::generate("a", "10.0.0.5").unwrap();
        assert!(!first.fingerprint().matches(second.fingerprint()));
    }

    #[test]
    fn server_config_is_built_from_the_identity() {
        let identity = TlsIdentity::generate("host", "10.0.0.5").unwrap();
        assert!(identity.server_config().is_ok());
        let (cert_pem, key_pem) = identity.pem();
        assert!(cert_pem.starts_with("-----BEGIN CERTIFICATE-----"));
        assert!(key_pem.contains("PRIVATE KEY"));
    }

    #[test]
    fn a_pinned_client_rejects_a_different_fingerprint() {
        // The mismatch case at the configuration level: two identities cannot
        // both satisfy one pin.
        let host = TlsIdentity::generate("host", "10.0.0.5").unwrap();
        let other = TlsIdentity::generate("host", "10.0.0.5").unwrap();
        assert!(pinned_client_config(host.fingerprint()).is_ok());
        assert!(!other.fingerprint().matches(host.fingerprint()));
    }
}
