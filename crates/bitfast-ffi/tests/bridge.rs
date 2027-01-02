//! End-to-end tests for the mobile bridge.
//!
//! A real TLS session is started with `bitfast-server` and driven through
//! `MobileClient` exactly as the Flutter app drives it: pairing from a link,
//! polling phases and transfer structs, downloading and uploading real bytes,
//! and pause/cancel. Nothing is mocked: the same pinned TLS handshake, chunked
//! upload protocol and BLAKE3 verification the phone uses run here.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bitfast_core::pairing;
use bitfast_ffi::client::{ClientOptions, MobileClient, PairPhase, TransferStatus};
use bitfast_server::server::TransportMode;
use bitfast_server::{start_session, LanServer, ServerConfig};
use tempfile::TempDir;
use tokio::runtime::Runtime;

struct Host {
    runtime: Runtime,
    server: Option<LanServer>,
    root: TempDir,
}

impl Host {
    fn start(label: &str) -> Self {
        let root = tempfile::Builder::new()
            .prefix(&format!("bitfast-ffi-{label}-"))
            .tempdir()
            .expect("temp dir");
        std::fs::create_dir_all(root.path().join("Incoming")).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("server runtime");

        let mut config = ServerConfig::new(
            "127.0.0.1".parse().unwrap(),
            root.path().join("Incoming"),
            root.path().join("bitfast.db"),
        );
        config.port = 0;
        config.ephemeral_db = true;
        config.host_name = "Bridge test host".to_string();
        config.transport = TransportMode::Native;
        config.auto_accept_uploads = true;
        config.max_session_duration = Duration::from_secs(120);
        config.chunk_size = 256 * 1024;

        let server = runtime
            .block_on(start_session(config))
            .expect("native session starts");
        Self {
            runtime,
            server: Some(server),
            root,
        }
    }

    fn server(&self) -> &LanServer {
        self.server.as_ref().expect("server alive")
    }

    fn link(&self) -> String {
        self.server()
            .info()
            .native_pairing_link
            .clone()
            .expect("native sessions expose a pairing link")
    }

    fn incoming(&self) -> PathBuf {
        self.root.path().join("Incoming")
    }

    /// Approve whichever device is waiting, the way the host UI does.
    fn approve_pending(&self) -> bool {
        let session = &self.server().state().inner.session;
        let Some(device) = session.pending_devices().into_iter().next() else {
            return false;
        };
        session.approve(&device.id, true, true).expect("approval");
        true
    }

    fn share(&self, name: &str, contents: &[u8]) -> String {
        let path = self.root.path().join(name);
        std::fs::write(&path, contents).unwrap();
        let view = self.server().state().inner.shared.add_path(&path).unwrap();
        view.file.id
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            self.runtime.block_on(server.stop());
        }
    }
}

fn options() -> ClientOptions {
    ClientOptions {
        device_name: "Bridge test phone".to_string(),
        platform: "test".to_string(),
        pair_timeout: Duration::from_secs(20),
        request_timeout: Duration::from_secs(10),
    }
}

/// Pair a client, approving the device on the host as soon as it asks.
fn paired_client(host: &Host) -> MobileClient {
    let client = MobileClient::new(&host.link(), options()).expect("client builds");
    client.start_pairing();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if host.approve_pending() {
            break;
        }
        if client.phase() == PairPhase::Paired {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let phase = client.wait_for_pairing(Duration::from_secs(20));
    assert_eq!(
        phase,
        PairPhase::Paired,
        "pairing failed: {:?}",
        client.last_error()
    );
    client
}

fn blake3_of(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[test]
fn the_pairing_link_is_pinned_and_encrypted() {
    let host = Host::start("pin");
    let client = MobileClient::new(&host.link(), options()).expect("client builds");
    assert!(client.is_encrypted());
    let fingerprint = client.fingerprint();
    assert_eq!(fingerprint.len(), 64);
    assert_eq!(
        Some(fingerprint),
        host.server().info().certificate_fingerprint
    );
    assert_eq!(client.address(), host.server().info().manual_address);
}

#[test]
fn a_browser_link_is_rejected_before_any_connection() {
    let host = Host::start("browser-link");
    let info = host.server().info();
    let browser_link = format!("http://{}:{}/#p={}", info.ip, info.port, info.pairing_code);
    let error = MobileClient::new(&browser_link, options())
        .err()
        .expect("the plain HTTP link has no pin");
    assert!(
        error.message().contains("fingerprint"),
        "unexpected message: {}",
        error.message()
    );
}

#[test]
fn a_link_with_the_wrong_pin_never_pairs() {
    let host = Host::start("wrong-pin");
    let info = host.server().info();
    // A fingerprint that is well formed but belongs to nobody in this session.
    let impostor = "0".repeat(64);
    let link = pairing::native_link(&info.ip, info.port, &info.pairing_code, &impostor);
    let client = MobileClient::new(&link, options()).expect("the link still parses");
    client.start_pairing();
    let phase = client.wait_for_pairing(Duration::from_secs(15));
    assert_eq!(
        phase,
        PairPhase::Failed,
        "the pinned TLS handshake must fail"
    );
    let message = client.last_error().unwrap_or_default();
    assert!(
        message.to_lowercase().contains("tls") || message.to_lowercase().contains("handshake"),
        "unexpected message: {message}"
    );
}

#[test]
fn pairing_lists_the_hosts_files_and_downloads_them() {
    let host = Host::start("download");
    let payload = b"the quick brown fox jumps over the lazy dog".repeat(2048);
    let file_id = host.share("report.txt", &payload);

    let client = paired_client(&host);
    assert_eq!(client.host_name().as_deref(), Some("Bridge test host"));
    let files = client.files();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "report.txt");
    assert_eq!(files[0].size_bytes, payload.len() as u64);

    let destination = host.root.path().join("received").join("report.txt");
    let id = client
        .download(&file_id, destination.clone())
        .expect("download starts");
    let progress = client
        .wait_for_transfer(id, Duration::from_secs(30))
        .expect("progress is available");
    assert_eq!(
        progress.status,
        TransferStatus::Completed,
        "{:?}",
        progress.error
    );
    assert_eq!(progress.transferred_bytes, payload.len() as u64);
    assert_eq!(progress.total_bytes, payload.len() as u64);
    assert_eq!(progress.kind, bitfast_ffi::TransferKind::Download);

    let written = std::fs::read(&destination).unwrap();
    assert_eq!(written, payload);
    // A full download reports the BLAKE3 it computed while writing.
    assert_eq!(
        progress.checksum.as_deref(),
        Some(blake3_of(&payload).as_str())
    );
}

#[test]
fn a_second_download_resumes_from_the_partial_file() {
    let host = Host::start("resume");
    let payload = vec![7u8; 512 * 1024];
    let file_id = host.share("resume.bin", &payload);
    let client = paired_client(&host);

    let destination = host.root.path().join("received").join("resume.bin");
    std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
    // Pretend an earlier attempt wrote the first quarter and was killed.
    let quarter = payload.len() / 4;
    std::fs::write(&destination, &payload[..quarter]).unwrap();

    let id = client
        .download(&file_id, destination.clone())
        .expect("download starts");
    let progress = client
        .wait_for_transfer(id, Duration::from_secs(30))
        .expect("progress is available");
    assert_eq!(
        progress.status,
        TransferStatus::Completed,
        "{:?}",
        progress.error
    );
    assert_eq!(std::fs::read(&destination).unwrap(), payload);
    // Progress counts from the resumed offset, not from zero.
    assert_eq!(progress.transferred_bytes, payload.len() as u64);
}

#[test]
fn uploading_a_path_verifies_blake3_with_the_host() {
    let host = Host::start("upload");
    let client = paired_client(&host);

    let source = host.root.path().join("to-send.txt");
    let payload = b"bit-fast bridge upload".repeat(4096);
    std::fs::write(&source, &payload).unwrap();

    let id = client.send_path(&source).expect("upload starts");
    let progress = client
        .wait_for_transfer(id, Duration::from_secs(30))
        .expect("progress is available");
    assert_eq!(
        progress.status,
        TransferStatus::Completed,
        "{:?}",
        progress.error
    );
    assert_eq!(progress.kind, bitfast_ffi::TransferKind::Upload);
    assert_eq!(progress.transferred_bytes, payload.len() as u64);
    // Both sides computed BLAKE3 and they matched; the host's value is reported.
    assert_eq!(
        progress.checksum.as_deref(),
        Some(blake3_of(&payload).as_str())
    );
    assert_eq!(
        std::fs::read(host.incoming().join("to-send.txt")).unwrap(),
        payload
    );
}

#[cfg(unix)]
#[test]
fn uploading_a_file_descriptor_keeps_bytes_out_of_the_bridge() {
    use std::os::unix::io::{FromRawFd, IntoRawFd};

    let host = Host::start("fd");
    let client = paired_client(&host);

    let source = host.root.path().join("from-fd.bin");
    let payload = vec![3u8; 300 * 1024];
    std::fs::write(&source, &payload).unwrap();

    // This is what the Android side hands over: an open descriptor, not bytes.
    let file = std::fs::File::open(&source).unwrap();
    let fd = file.into_raw_fd();
    let reopened = unsafe { std::fs::File::from_raw_fd(fd) };
    let id = client
        .send_file(reopened, "from-fd.bin", payload.len() as u64)
        .expect("upload starts");

    let progress = client
        .wait_for_transfer(id, Duration::from_secs(30))
        .expect("progress is available");
    assert_eq!(
        progress.status,
        TransferStatus::Completed,
        "{:?}",
        progress.error
    );
    assert_eq!(
        std::fs::read(host.incoming().join("from-fd.bin")).unwrap(),
        payload
    );
}

#[test]
fn pause_and_cancel_are_bridged_to_the_transfer() {
    let host = Host::start("pause");
    let payload = vec![9u8; 16 * 1024 * 1024];
    let file_id = host.share("big.bin", &payload);
    let client = paired_client(&host);
    let destination = host.root.path().join("received").join("big.bin");

    let id = client
        .download(&file_id, destination)
        .expect("download starts");
    // Pause immediately: the paused flag is checked before the first byte moves,
    // so this cannot race with a fast loopback transfer.
    client.pause(id).expect("pause");
    let paused = wait_for_status(&client, id, TransferStatus::Paused, Duration::from_secs(10));
    assert!(paused, "the transfer never reported Paused");

    client.resume(id).expect("resume");
    client.cancel(id).expect("cancel");
    let progress = client
        .wait_for_transfer(id, Duration::from_secs(15))
        .expect("progress is available");
    assert_eq!(progress.status, TransferStatus::Cancelled);
    assert_eq!(progress.bytes_per_sec, 0.0);
    assert_eq!(progress.eta_seconds, None);
}

#[test]
fn an_unknown_transfer_id_is_reported_not_panicked() {
    let host = Host::start("unknown");
    let client = MobileClient::new(&host.link(), options()).expect("client builds");
    assert!(client.progress(4242).is_none());
    assert!(client.pause(4242).is_err());
    assert!(client.cancel(4242).is_err());
    assert_eq!(
        client.wait_for_pairing(Duration::from_millis(10)),
        PairPhase::Idle
    );
}

fn wait_for_status(
    client: &MobileClient,
    id: u64,
    status: TransferStatus,
    timeout: Duration,
) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        match client.progress(id) {
            Some(progress) if progress.status == status => return true,
            Some(progress) if progress.status == TransferStatus::Completed => return false,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Keep the helper honest: a path that does not exist is refused, not uploaded.
#[test]
fn a_missing_file_is_refused() {
    let host = Host::start("missing");
    let client = paired_client(&host);
    let missing = Path::new("definitely-not-here.bin");
    assert!(client.send_path(missing.to_path_buf()).is_err());
}
