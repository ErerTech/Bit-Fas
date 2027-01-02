//! End-to-end TLS tests for the native transport.
//!
//! These actually speak TLS to a running session: the handshake either succeeds
//! against the certificate whose fingerprint is in the pairing payload, or fails
//! when the client pins something else. No mocks and no loopback shortcuts.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bitfast_core::pairing::{self, Transport};
use bitfast_core::tls::Fingerprint;
use bitfast_server::server::TransportMode;
use bitfast_server::tls::{connect_pinned, TlsIdentity};
use bitfast_server::{start_session, LanServer, ServerConfig};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

fn temp_home(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("bitfast-tls-{label}-{nanos}"));
    std::fs::create_dir_all(dir.join("Incoming")).unwrap();
    dir
}

async fn native_session(label: &str) -> (LanServer, PathBuf) {
    let root = temp_home(label);
    let mut config = ServerConfig::new(
        "127.0.0.1".parse().unwrap(),
        root.join("Incoming"),
        root.join("bitfast.db"),
    );
    config.port = 0; // let the OS pick a free port
    config.ephemeral_db = true;
    config.host_name = "Test host".to_string();
    config.transport = TransportMode::Native;
    config.max_session_duration = Duration::from_secs(30);
    let server = start_session(config).await.expect("session starts");
    (server, root)
}

/// Send one HTTP/1.1 request over an established stream and return the first
/// chunk of the response, which always contains the status line.
async fn http_get<IO>(stream: &mut IO, path: &str, host: &str) -> String
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buffer = vec![0u8; 8192];
    let read = stream.read(&mut buffer).await.unwrap();
    String::from_utf8_lossy(&buffer[..read]).to_string()
}

#[tokio::test]
async fn a_native_session_advertises_a_pinned_tls_transport() {
    let (server, root) = native_session("advertise").await;
    let info = server.info();

    assert!(info.encrypted, "native sessions must report encryption");
    assert_eq!(info.url, format!("https://{}:{}", info.ip, info.port));

    let fingerprint = info
        .certificate_fingerprint
        .clone()
        .expect("native sessions expose a fingerprint");
    assert_eq!(fingerprint.len(), 64);

    let link = info
        .native_pairing_link
        .clone()
        .expect("native sessions expose a native pairing link");
    // The QR itself encodes the native link, not the browser URL.
    assert_eq!(info.pairing_link, link);

    let payload = pairing::parse(&link).expect("native link parses");
    assert_eq!(payload.transport, Transport::NativeTls);
    assert!(payload.transport.is_encrypted());
    assert_eq!(payload.ip, info.ip);
    assert_eq!(payload.port, info.port);
    assert_eq!(payload.pairing_code, info.pairing_code);
    // Crucially: the fingerprint in the QR is the one the server presents.
    assert_eq!(payload.fingerprint.unwrap().as_hex(), fingerprint);

    server.stop().await;
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test]
async fn a_client_pinning_the_qr_fingerprint_completes_the_handshake() {
    let (server, root) = native_session("handshake").await;
    let info = server.info();
    let pin = Fingerprint::parse(info.certificate_fingerprint.as_deref().unwrap()).unwrap();
    let address: std::net::SocketAddr = format!("{}:{}", info.ip, info.port).parse().unwrap();

    let mut stream = connect_pinned(address, &pin)
        .await
        .expect("handshake succeeds with the pinned certificate");
    let response = http_get(&mut stream, "/api/v1/session", &info.manual_address).await;
    // The request reached the router: it is rejected for the missing device
    // cookie, not by the TLS layer.
    assert!(
        response.starts_with("HTTP/1.1 401"),
        "unexpected response: {response}"
    );

    server.stop().await;
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test]
async fn a_client_pinning_a_different_certificate_is_rejected() {
    let (server, root) = native_session("mismatch").await;
    let info = server.info();
    let address: std::net::SocketAddr = format!("{}:{}", info.ip, info.port).parse().unwrap();

    // A host that mints a different certificate: exactly what an attacker on the
    // LAN would present.
    let impostor = TlsIdentity::generate("Test host", &info.ip).unwrap();
    assert_ne!(
        impostor.fingerprint().as_hex(),
        info.certificate_fingerprint.as_deref().unwrap()
    );

    let error = connect_pinned(address, impostor.fingerprint())
        .await
        .expect_err("a mismatched pin must fail the handshake");
    let message = error.to_string();
    assert!(
        message.contains("TLS handshake failed"),
        "unexpected error: {message}"
    );

    server.stop().await;
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test]
async fn the_browser_transport_stays_plain_http_and_unpinned() {
    let root = temp_home("browser");
    let mut config = ServerConfig::new(
        "127.0.0.1".parse().unwrap(),
        root.join("Incoming"),
        root.join("bitfast.db"),
    );
    config.port = 0;
    config.ephemeral_db = true;
    config.transport = TransportMode::Browser;
    let server = start_session(config).await.expect("session starts");

    let info = server.info();
    assert!(!info.encrypted);
    assert!(info.certificate_fingerprint.is_none());
    assert!(info.native_pairing_link.is_none());
    assert!(info.pairing_link.starts_with("http://"));

    // Plain HTTP still answers on the same port, and no TLS is spoken there.
    let address: std::net::SocketAddr = format!("{}:{}", info.ip, info.port).parse().unwrap();
    let mut plain = TcpStream::connect(address).await.unwrap();
    let response = http_get(&mut plain, "/api/v1/session", &info.manual_address).await;
    assert!(
        response.starts_with("HTTP/1.1 401"),
        "unexpected response: {response}"
    );

    server.stop().await;
    std::fs::remove_dir_all(root).ok();
}
