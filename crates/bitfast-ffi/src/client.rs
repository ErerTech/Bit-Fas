//! The safe client API behind the FFI surface.
//!
//! Everything that touches the network, the disk or a hash lives here. The
//! Flutter side only sees:
//!
//! * a pairing string it obtained from a QR code,
//! * opaque transfer ids,
//! * [`TransferProgress`] structs it polls every 100-250 ms.
//!
//! File contents never cross the boundary: uploads read from a path or an OS
//! file descriptor, downloads write to a path chosen by the user.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use bitfast_core::pairing::{self, PairingPayload, Transport};
use bitfast_core::progress::{ProgressThrottle, SpeedMeter};
use bitfast_core::tls::Fingerprint;
use bitfast_core::tokens::random_hex;
use bitfast_core::PROGRESS_INTERVAL_MS;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Notify;

use crate::error::{FfiError, Result};
use crate::http::{Connection, HttpClient};

/// Header the host requires on state-changing requests (CSRF guard).
const REQUEST_HEADER: &str = "x-bitfast-request";
/// How often the pairing poll asks the host whether the device was approved.
const PAIR_POLL_INTERVAL: Duration = Duration::from_millis(700);
/// Name of the cookie that carries the device token.
const DEVICE_COOKIE: &str = "bitfast_device";

/// Where the client is in the pairing handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairPhase {
    /// Not started.
    Idle,
    /// The TLS connection is being established.
    Connecting,
    /// The code was accepted; the host owner has to approve this device.
    WaitingForApproval,
    /// Approved: uploads and downloads are possible.
    Paired,
    /// The host owner said no.
    Denied,
    /// Something went wrong; see the last error.
    Failed,
    /// The client was closed.
    Stopped,
}

impl PairPhase {
    /// Stable integer for the FFI layer.
    pub fn code(self) -> i32 {
        match self {
            PairPhase::Idle => 0,
            PairPhase::Connecting => 1,
            PairPhase::WaitingForApproval => 2,
            PairPhase::Paired => 3,
            PairPhase::Denied => 4,
            PairPhase::Failed => 5,
            PairPhase::Stopped => 6,
        }
    }

    fn is_finished(self) -> bool {
        matches!(
            self,
            PairPhase::Paired | PairPhase::Denied | PairPhase::Failed | PairPhase::Stopped
        )
    }
}

/// Direction of a transfer, from the phone's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferKind {
    /// Host -> phone.
    Download,
    /// Phone -> host.
    Upload,
}

impl TransferKind {
    /// Stable integer for the FFI layer.
    pub fn code(self) -> i32 {
        match self {
            TransferKind::Download => 0,
            TransferKind::Upload => 1,
        }
    }
}

/// State of a single transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferStatus {
    /// Accepted, not started yet.
    Queued,
    /// Moving bytes.
    Running,
    /// Paused by the user; the partial file is kept.
    Paused,
    /// Finished and verified as far as the host allows.
    Completed,
    /// Stopped by an error. Resumable unless the error says otherwise.
    Failed,
    /// Cancelled by the user.
    Cancelled,
}

impl TransferStatus {
    /// Stable integer for the FFI layer.
    pub fn code(self) -> i32 {
        match self {
            TransferStatus::Queued => 0,
            TransferStatus::Running => 1,
            TransferStatus::Paused => 2,
            TransferStatus::Completed => 3,
            TransferStatus::Failed => 4,
            TransferStatus::Cancelled => 5,
        }
    }

    fn is_terminal(self) -> bool {
        matches!(
            self,
            TransferStatus::Completed | TransferStatus::Failed | TransferStatus::Cancelled
        )
    }
}

/// The progress record the UI polls. Small, flat and free of paths.
#[derive(Debug, Clone)]
pub struct TransferProgress {
    /// Opaque id handed back when the transfer started.
    pub transfer_id: u64,
    /// Display name only.
    pub name: String,
    /// Upload or download.
    pub kind: TransferKind,
    /// Current state.
    pub status: TransferStatus,
    /// Bytes moved so far.
    pub transferred_bytes: u64,
    /// Expected total. `0` when the host did not say.
    pub total_bytes: u64,
    /// Measured throughput.
    pub bytes_per_sec: f64,
    /// Seconds remaining, when the speed is known.
    pub eta_seconds: Option<f64>,
    /// BLAKE3 of the payload, when it could be computed and trusted.
    pub checksum: Option<String>,
    /// Terminal error, if any.
    pub error: Option<String>,
}

/// A file the host is sharing.
#[derive(Debug, Clone)]
pub struct RemoteFile {
    /// Opaque id used to start a download.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Size in bytes.
    pub size_bytes: u64,
    /// MIME type reported by the host.
    pub mime: String,
}

/// Options for one client.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Name shown on the host while the device waits for approval.
    pub device_name: String,
    /// Platform label, e.g. `android` or `ios`.
    pub platform: String,
    /// How long to wait for approval before giving up.
    pub pair_timeout: Duration,
    /// Per-request socket timeout.
    pub request_timeout: Duration,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            device_name: "Bit-Fast phone".to_string(),
            platform: std::env::consts::OS.to_string(),
            pair_timeout: Duration::from_secs(120),
            request_timeout: Duration::from_secs(30),
        }
    }
}

/// One in-flight (or finished) transfer.
struct Transfer {
    id: u64,
    total_bytes: u64,
    transferred: AtomicU64,
    pause: AtomicBool,
    cancel: AtomicBool,
    notify: Notify,
    meter: Mutex<SpeedMeter>,
    throttle: Mutex<ProgressThrottle>,
    snapshot: Mutex<TransferProgress>,
}

impl Transfer {
    fn new(id: u64, name: String, kind: TransferKind, total_bytes: u64) -> Self {
        Self {
            id,
            total_bytes,
            transferred: AtomicU64::new(0),
            pause: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            notify: Notify::new(),
            meter: Mutex::new(SpeedMeter::default()),
            throttle: Mutex::new(ProgressThrottle::new(Duration::from_millis(
                PROGRESS_INTERVAL_MS,
            ))),
            snapshot: Mutex::new(TransferProgress {
                transfer_id: id,
                name,
                kind,
                status: TransferStatus::Queued,
                transferred_bytes: 0,
                total_bytes,
                bytes_per_sec: 0.0,
                eta_seconds: None,
                checksum: None,
                error: None,
            }),
        }
    }

    /// Start counting from a non-zero offset (a resumed download).
    fn set_offset(&self, offset: u64) {
        self.transferred.store(offset, Ordering::Relaxed);
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
        snapshot.transferred_bytes = offset;
    }

    /// Record `bytes` more bytes and refresh the snapshot at most every
    /// [`PROGRESS_INTERVAL_MS`] - the throttle the UI relies on.
    fn on_bytes(&self, bytes: u64) {
        let done = self.transferred.fetch_add(bytes, Ordering::Relaxed) + bytes;
        let (speed, eta) = {
            let mut meter = self.meter.lock().unwrap_or_else(|err| err.into_inner());
            meter.record(done);
            if !self
                .throttle
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .should_emit()
            {
                return;
            }
            (
                meter.bytes_per_sec(),
                meter.eta_seconds(done, self.total_bytes),
            )
        };
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
        snapshot.transferred_bytes = done;
        snapshot.bytes_per_sec = speed;
        snapshot.eta_seconds = eta;
        if snapshot.status == TransferStatus::Queued {
            snapshot.status = TransferStatus::Running;
        }
    }

    fn mark_running(&self) {
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
        if snapshot.status == TransferStatus::Queued || snapshot.status == TransferStatus::Paused {
            snapshot.status = TransferStatus::Running;
        }
    }

    fn finish(&self, status: TransferStatus, checksum: Option<String>, error: Option<String>) {
        let transferred = self.transferred.load(Ordering::Relaxed);
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
        snapshot.status = status;
        snapshot.transferred_bytes = transferred;
        snapshot.bytes_per_sec = 0.0;
        snapshot.eta_seconds = None;
        if checksum.is_some() {
            snapshot.checksum = checksum;
        }
        if error.is_some() {
            snapshot.error = error;
        }
    }

    fn progress(&self) -> TransferProgress {
        self.snapshot
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn pause(&self) {
        self.pause.store(true, Ordering::Relaxed);
        self.notify.notify_waiters();
    }

    fn resume(&self) {
        self.pause.store(false, Ordering::Relaxed);
        self.notify.notify_waiters();
    }

    fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.pause.store(false, Ordering::Relaxed);
        self.notify.notify_waiters();
    }

    /// Block (asynchronously) while the user has the transfer paused.
    ///
    /// This is the whole "handle background suspension gracefully" story on the
    /// Rust side: a transfer can sit here for minutes and resume from the exact
    /// byte it stopped at. It does *not* promise the socket survives the OS
    /// suspending the app - the next attempt reconnects and resumes by range.
    async fn wait_while_paused(&self) -> Result<()> {
        loop {
            if self.is_cancelled() {
                return Err(FfiError::Cancelled);
            }
            if !self.pause.load(Ordering::Relaxed) {
                return Ok(());
            }
            {
                let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
                if snapshot.status == TransferStatus::Running
                    || snapshot.status == TransferStatus::Queued
                {
                    snapshot.status = TransferStatus::Paused;
                    snapshot.bytes_per_sec = 0.0;
                    snapshot.eta_seconds = None;
                }
            }
            tokio::select! {
                _ = self.notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(150)) => {}
            }
        }
    }
}

struct Inner {
    http: HttpClient,
    target: PairingPayload,
    token: RwLock<Option<String>>,
    phase: Mutex<PairPhase>,
    host_name: Mutex<Option<String>>,
    files: Mutex<Vec<RemoteFile>>,
    transfers: Mutex<HashMap<u64, Arc<Transfer>>>,
    next_transfer: AtomicU64,
    last_error: Mutex<Option<String>>,
}

impl Inner {
    fn set_phase(&self, phase: PairPhase) {
        *self.phase.lock().unwrap_or_else(|err| err.into_inner()) = phase;
    }

    fn phase(&self) -> PairPhase {
        *self.phase.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn set_error(&self, message: impl Into<String>) {
        let message = message.into();
        *self
            .last_error
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(message);
    }

    fn token(&self) -> Result<String> {
        self.token
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
            .ok_or_else(|| {
                FfiError::NotPaired("this device is not paired with the host".to_string())
            })
    }

    fn auth_headers(&self) -> Result<Vec<(&'static str, String)>> {
        Ok(vec![("Authorization", format!("Bearer {}", self.token()?))])
    }

    fn insert(&self, transfer: Arc<Transfer>) {
        self.transfers
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(transfer.id, transfer);
    }

    fn transfer(&self, id: u64) -> Option<Arc<Transfer>> {
        self.transfers
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(&id)
            .cloned()
    }
}

/// A paired (or pairing) mobile client.
///
/// Construction validates the pairing payload; network work happens on the
/// client's own runtime so no FFI call ever blocks the UI thread.
pub struct MobileClient {
    inner: Arc<Inner>,
    options: ClientOptions,
    runtime: Option<tokio::runtime::Runtime>,
}

impl MobileClient {
    /// Validate a pairing link and build a client. Does not connect yet.
    pub fn new(link: &str, options: ClientOptions) -> Result<Self> {
        let target =
            pairing::parse(link).map_err(|err| FfiError::InvalidPairing(err.to_string()))?;
        if target.transport != Transport::NativeTls {
            return Err(FfiError::InvalidPairing(
                "this is a browser pairing link (plain HTTP); the app needs the encrypted \
                 bitfast:// link, which carries the certificate fingerprint"
                    .to_string(),
            ));
        }
        let fingerprint = target
            .fingerprint
            .clone()
            .ok_or_else(|| FfiError::InvalidPairing("the pairing link has no pin".to_string()))?;
        let address: SocketAddr =
            format!("{}:{}", target.ip, target.port)
                .parse()
                .map_err(|_| {
                    FfiError::InvalidPairing("the pairing link has a bad address".to_string())
                })?;
        let http = HttpClient::new(address, fingerprint, options.request_timeout);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("bitfast-ffi")
            .build()
            .map_err(|err| {
                FfiError::Other(format!("could not start the network runtime: {err}"))
            })?;

        Ok(Self {
            inner: Arc::new(Inner {
                http,
                target,
                token: RwLock::new(None),
                phase: Mutex::new(PairPhase::Idle),
                host_name: Mutex::new(None),
                files: Mutex::new(Vec::new()),
                transfers: Mutex::new(HashMap::new()),
                next_transfer: AtomicU64::new(0),
                last_error: Mutex::new(None),
            }),
            options,
            runtime: Some(runtime),
        })
    }

    /// The host address this client was built for.
    pub fn address(&self) -> String {
        self.inner.target.address()
    }

    /// The pinned fingerprint, hex.
    pub fn fingerprint(&self) -> String {
        self.inner
            .target
            .fingerprint
            .as_ref()
            .map(Fingerprint::as_hex)
            .unwrap_or_default()
            .to_string()
    }

    /// Where the very first pairing link came from: always TLS for this client.
    pub fn is_encrypted(&self) -> bool {
        true
    }

    /// Current pairing phase.
    pub fn phase(&self) -> PairPhase {
        self.inner.phase()
    }

    /// Host name, once known.
    pub fn host_name(&self) -> Option<String> {
        self.inner
            .host_name
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Last error message, if any.
    pub fn last_error(&self) -> Option<String> {
        self.inner
            .last_error
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Files the host shared. Filled after pairing and by [`Self::refresh_files`].
    pub fn files(&self) -> Vec<RemoteFile> {
        self.inner
            .files
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Start the pairing handshake on the background runtime.
    pub fn start_pairing(&self) {
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        let inner = self.inner.clone();
        let options = self.options.clone();
        inner.set_phase(PairPhase::Connecting);
        runtime.spawn(async move {
            if let Err(err) = pair_task(inner.clone(), options).await {
                inner.set_error(err.message());
                inner.set_phase(match err {
                    FfiError::NotPaired(_) => PairPhase::Denied,
                    _ => PairPhase::Failed,
                });
            }
        });
    }

    /// Block the calling thread until pairing finishes or `timeout` passes.
    ///
    /// Only for tests and for the CLI harness; the app polls [`Self::phase`].
    pub fn wait_for_pairing(&self, timeout: Duration) -> PairPhase {
        wait_until(timeout, || {
            let phase = self.phase();
            phase.is_finished().then_some(phase)
        })
        .unwrap_or_else(|| self.phase())
    }

    /// Re-read the host's shared-file list.
    pub fn refresh_files(&self) {
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        let inner = self.inner.clone();
        runtime.spawn(async move {
            if let Err(err) = fetch_files(&inner).await {
                inner.set_error(err.message());
            }
        });
    }

    /// Queue a download of a shared file into `destination`.
    ///
    /// The file is written by Rust, chunk by chunk; an existing partial file is
    /// resumed with a range request.
    pub fn download(&self, file_id: &str, destination: impl Into<PathBuf>) -> Result<u64> {
        let Some(runtime) = self.runtime.as_ref() else {
            return Err(FfiError::Other("this client was closed".to_string()));
        };
        if self.phase() != PairPhase::Paired {
            return Err(FfiError::NotPaired(
                "pair with the host before downloading files".to_string(),
            ));
        }
        let (name, size_bytes) = self
            .files()
            .into_iter()
            .find(|file| file.id == file_id)
            .map(|file| (file.name, file.size_bytes))
            .ok_or_else(|| FfiError::Host("the host is not sharing that file".to_string()))?;

        let transfer = Arc::new(Transfer::new(
            self.inner.next_transfer.fetch_add(1, Ordering::Relaxed) + 1,
            name,
            TransferKind::Download,
            size_bytes,
        ));
        self.inner.insert(transfer.clone());
        let id = transfer.id;
        let inner = self.inner.clone();
        let file_id = file_id.to_string();
        let destination = destination.into();
        runtime.spawn(async move {
            let outcome =
                download_task(inner.clone(), transfer.clone(), &file_id, &destination).await;
            settle(&transfer, outcome);
        });
        Ok(id)
    }

    /// Queue an upload of a local file, read by Rust from `path`.
    pub fn send_path(&self, path: impl Into<PathBuf>) -> Result<u64> {
        let path = path.into();
        let metadata = std::fs::metadata(&path)
            .map_err(|err| FfiError::Io(format!("could not read {}: {err}", path.display())))?;
        if !metadata.is_file() {
            return Err(FfiError::Io("only regular files can be sent".to_string()));
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "unnamed".to_string());
        self.start_upload(SourceFile::Path(path), name, metadata.len(), metadata.len())
    }

    /// Queue an upload of an OS file descriptor (Android SAF, iOS file handle).
    ///
    /// The descriptor is read by Rust; nothing is copied through Dart. A
    /// seekable descriptor resumes chunk by chunk, a pipe-like one is streamed
    /// in a single pass and restarts from the beginning if it breaks.
    pub fn send_file(&self, file: std::fs::File, name: &str, size_bytes: u64) -> Result<u64> {
        let mut probe = file
            .try_clone()
            .map_err(|err| FfiError::Io(format!("could not inspect the file handle: {err}")))?;
        let seekable = std::io::Seek::seek(&mut probe, std::io::SeekFrom::Current(0)).is_ok();
        self.start_upload(
            SourceFile::Descriptor(file, seekable),
            name.to_string(),
            size_bytes,
            size_bytes,
        )
    }

    fn start_upload(
        &self,
        source: SourceFile,
        name: String,
        size_bytes: u64,
        total_bytes: u64,
    ) -> Result<u64> {
        let Some(runtime) = self.runtime.as_ref() else {
            return Err(FfiError::Other("this client was closed".to_string()));
        };
        if self.phase() != PairPhase::Paired {
            return Err(FfiError::NotPaired(
                "pair with the host before sending files".to_string(),
            ));
        }
        let transfer = Arc::new(Transfer::new(
            self.inner.next_transfer.fetch_add(1, Ordering::Relaxed) + 1,
            name.clone(),
            TransferKind::Upload,
            total_bytes,
        ));
        self.inner.insert(transfer.clone());
        let id = transfer.id;
        let inner = self.inner.clone();
        runtime.spawn(async move {
            let outcome =
                upload_task(inner.clone(), transfer.clone(), source, name, size_bytes).await;
            settle(&transfer, outcome);
        });
        Ok(id)
    }

    /// Poll a transfer. Cheap: it clones one small struct.
    pub fn progress(&self, transfer_id: u64) -> Option<TransferProgress> {
        self.inner.transfer(transfer_id).map(|t| t.progress())
    }

    /// Ids of every transfer this client knows about.
    pub fn transfers(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .inner
            .transfers
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .keys()
            .copied()
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Pause a transfer. Bytes already on disk are kept.
    pub fn pause(&self, transfer_id: u64) -> Result<()> {
        self.inner
            .transfer(transfer_id)
            .map(|transfer| transfer.pause())
            .ok_or_else(|| FfiError::Other("unknown transfer".to_string()))
    }

    /// Resume a paused transfer.
    pub fn resume(&self, transfer_id: u64) -> Result<()> {
        self.inner
            .transfer(transfer_id)
            .map(|transfer| transfer.resume())
            .ok_or_else(|| FfiError::Other("unknown transfer".to_string()))
    }

    /// Cancel a transfer. A partial download stays on disk for a later resume.
    pub fn cancel(&self, transfer_id: u64) -> Result<()> {
        self.inner
            .transfer(transfer_id)
            .map(|transfer| transfer.cancel())
            .ok_or_else(|| FfiError::Other("unknown transfer".to_string()))
    }

    /// Wait for a transfer to reach a terminal state. Tests and tooling only.
    pub fn wait_for_transfer(
        &self,
        transfer_id: u64,
        timeout: Duration,
    ) -> Option<TransferProgress> {
        wait_until(timeout, || {
            self.progress(transfer_id)
                .filter(|progress| progress.status.is_terminal())
        })
        .or_else(|| self.progress(transfer_id))
    }

    /// Stop everything: cancel transfers and shut the runtime down.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        for id in self.transfers() {
            if let Some(transfer) = self.inner.transfer(id) {
                transfer.cancel();
            }
        }
        self.inner.set_phase(PairPhase::Stopped);
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_millis(300));
        }
    }
}

impl Drop for MobileClient {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Where an upload's bytes come from.
enum SourceFile {
    /// A path Rust opens itself (the common case on both platforms).
    Path(PathBuf),
    /// An OS descriptor handed over by Dart (SAF `content://`, iOS file handle)
    /// and whether it can seek, which decides if the upload is resumable.
    Descriptor(std::fs::File, bool),
}

fn settle(transfer: &Transfer, outcome: Result<Option<String>>) {
    match outcome {
        Ok(checksum) => transfer.finish(TransferStatus::Completed, checksum, None),
        Err(FfiError::Cancelled) => transfer.finish(TransferStatus::Cancelled, None, None),
        Err(err) => transfer.finish(TransferStatus::Failed, None, Some(err.message())),
    }
}

fn wait_until<T>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

async fn pair_task(inner: Arc<Inner>, options: ClientOptions) -> Result<()> {
    let device_key = random_hex(16);
    let body = json!({
        "code": inner.target.pairing_code.clone(),
        "device_key": device_key,
        "device_name": options.device_name.clone(),
        "platform": options.platform.clone(),
    });
    let payload = serde_json::to_vec(&body)
        .map_err(|err| FfiError::Other(format!("could not encode the pairing request: {err}")))?;

    let (status, value, cookie) = inner
        .http
        .request_json(
            "POST",
            "/api/v1/pair",
            &[(REQUEST_HEADER, "1".to_string())],
            Some(&payload),
        )
        .await?;

    match status {
        200 => {
            store_host(&inner, &value);
            if let Some(token) = cookie_token(cookie.as_deref()) {
                *inner.token.write().unwrap_or_else(|err| err.into_inner()) = Some(token);
            }
            // Files first: "paired" must mean "ready", otherwise the UI can see
            // the paired state with a list that is still empty.
            fetch_files(&inner).await?;
            inner.set_phase(PairPhase::Paired);
            Ok(())
        }
        202 => {
            store_host(&inner, &value);
            inner.set_phase(PairPhase::WaitingForApproval);
            let request_id = value
                .get("request_id")
                .and_then(Value::as_str)
                .ok_or_else(|| FfiError::Host("the host did not say what to wait for".to_string()))?
                .to_string();
            poll_approval(inner, &request_id, options.pair_timeout).await
        }
        429 => Err(FfiError::Host(
            "too many pairing attempts; wait a moment, then scan the code again".to_string(),
        )),
        401 | 403 | 404 | 410 => Err(FfiError::NotPaired(host_message(&value))),
        other => Err(FfiError::Host(format!(
            "the host answered with status {other}: {}",
            host_message(&value)
        ))),
    }
}

async fn poll_approval(inner: Arc<Inner>, request_id: &str, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let path = format!("/api/v1/pair/{request_id}");
    loop {
        if Instant::now() >= deadline {
            return Err(FfiError::NotPaired(
                "the host did not approve this device in time".to_string(),
            ));
        }
        tokio::time::sleep(PAIR_POLL_INTERVAL).await;

        let (status, value, cookie) = inner.http.request_json("GET", &path, &[], None).await?;
        store_host(&inner, &value);
        match status {
            200 => {
                if let Some(token) = cookie_token(cookie.as_deref()) {
                    *inner.token.write().unwrap_or_else(|err| err.into_inner()) = Some(token);
                } else {
                    return Err(FfiError::Host(
                        "the host approved this device without issuing a token".to_string(),
                    ));
                }
                fetch_files(&inner).await?;
                inner.set_phase(PairPhase::Paired);
                return Ok(());
            }
            202 => continue,
            401 | 403 | 404 | 410 => return Err(FfiError::NotPaired(host_message(&value))),
            other => {
                return Err(FfiError::Host(format!(
                    "the host answered with status {other} while approving"
                )))
            }
        }
    }
}

fn store_host(inner: &Inner, value: &Value) {
    if let Some(name) = value.get("host_name").and_then(Value::as_str) {
        *inner
            .host_name
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(name.to_string());
    }
}

fn host_message(value: &Value) -> String {
    value
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| value.get("error").and_then(Value::as_str))
        .unwrap_or("the host rejected the request")
        .to_string()
}

fn cookie_token(set_cookie: Option<&str>) -> Option<String> {
    let header = set_cookie?;
    for part in header.split(';') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix(&format!("{DEVICE_COOKIE}=")) {
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

async fn fetch_files(inner: &Arc<Inner>) -> Result<()> {
    let mut headers: Vec<(&str, String)> = Vec::new();
    let token = inner
        .token
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .clone();
    if let Some(token) = token {
        headers.push(("Authorization", format!("Bearer {token}")));
    }
    let (status, value, _) = inner
        .http
        .request_json("GET", "/api/v1/files", &headers, None)
        .await?;
    if status != 200 {
        return Err(if status == 403 {
            FfiError::Host("the host did not allow this device to download files".to_string())
        } else {
            FfiError::Host(format!("could not list files: {}", host_message(&value)))
        });
    }
    let mut files = Vec::new();
    if let Some(items) = value.get("files").and_then(Value::as_array) {
        for item in items {
            let (Some(id), Some(name)) = (
                item.get("id").and_then(Value::as_str),
                item.get("name").and_then(Value::as_str),
            ) else {
                continue;
            };
            files.push(RemoteFile {
                id: id.to_string(),
                name: name.to_string(),
                size_bytes: item.get("size_bytes").and_then(Value::as_u64).unwrap_or(0),
                mime: item
                    .get("mime")
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream")
                    .to_string(),
            });
        }
    }
    *inner.files.lock().unwrap_or_else(|err| err.into_inner()) = files;
    Ok(())
}

async fn download_task(
    inner: Arc<Inner>,
    transfer: Arc<Transfer>,
    file_id: &str,
    destination: &Path,
) -> Result<Option<String>> {
    transfer.mark_running();
    let total = transfer.total_bytes;

    // Resume: a partial file of the same name is continued by byte range.
    let existing = tokio::fs::metadata(destination)
        .await
        .map(|metadata| metadata.len())
        .unwrap_or(0)
        .min(total);
    let start = if existing > 0 && existing < total {
        existing
    } else {
        0
    };

    let mut headers = inner.auth_headers()?;
    if start > 0 {
        headers.push(("Range", format!("bytes={start}-")));
    }
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }

    let mut connection: Connection = inner
        .http
        .send("GET", &format!("/api/v1/files/{file_id}"), &headers, None)
        .await?;
    let status = connection.status();
    if status == 401 || status == 403 {
        return Err(FfiError::NotPaired(
            "the host withdrew this device's access".to_string(),
        ));
    }
    if status == 404 || status == 410 {
        return Err(FfiError::Host(
            "the host is no longer sharing that file".to_string(),
        ));
    }
    if status != 200 && status != 206 {
        return Err(FfiError::Host(format!(
            "the host answered with status {status}"
        )));
    }
    let resuming = status == 206;
    if start > 0 && !resuming {
        // The host ignored the range; start over rather than corrupt the file.
        transfer.set_offset(0);
    }

    let mut file = if resuming {
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(destination)
            .await?;
        file.seek(std::io::SeekFrom::End(0)).await?;
        file
    } else {
        tokio::fs::File::create(destination).await?
    };
    if resuming {
        transfer.set_offset(start);
    }

    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        transfer.wait_while_paused().await?;
        let read = connection.next_chunk(&mut buffer).await?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read]).await?;
        hasher.update(&buffer[..read]);
        transfer.on_bytes(read as u64);
    }
    file.flush().await?;

    let transferred = transfer.transferred.load(Ordering::Relaxed);
    if total > 0 && transferred < total {
        return Err(FfiError::Host(format!(
            "the transfer stopped at {transferred} of {total} bytes; it can be resumed"
        )));
    }
    // A resumed file was assembled from two passes, so only a full download
    // produces a checksum this client is willing to show.
    let checksum = if resuming {
        None
    } else {
        Some(hasher.finalize().to_hex().to_string())
    };
    Ok(checksum)
}

async fn upload_task(
    inner: Arc<Inner>,
    transfer: Arc<Transfer>,
    source: SourceFile,
    name: String,
    size_bytes: u64,
) -> Result<Option<String>> {
    transfer.mark_running();

    // Open the source first: whether it can seek decides if this upload may be
    // resumed at all, and that has to be part of the announcement.
    let mut source = match source {
        SourceFile::Path(path) => UploadSource::File {
            file: tokio::fs::File::open(&path).await?,
            seekable: true,
        },
        SourceFile::Descriptor(file, seekable) => UploadSource::File {
            file: tokio::fs::File::from_std(file),
            seekable,
        },
    };
    let seekable = source.seekable();

    let mut headers = inner.auth_headers()?;
    headers.push((REQUEST_HEADER, "1".to_string()));

    let announce = json!({
        "name": name.clone(),
        "size_bytes": size_bytes,
        // A non-seekable descriptor is streamed once: asking the host to resume
        // would point at bytes this client can no longer reach.
        "resume_key": if seekable {
            Value::String(format!("{}-{}", transfer.id, name))
        } else {
            Value::Null
        },
    });
    let payload = serde_json::to_vec(&announce)
        .map_err(|err| FfiError::Other(format!("could not encode the upload: {err}")))?;
    let (status, view, _) = inner
        .http
        .request_json("POST", "/api/v1/uploads", &headers, Some(&payload))
        .await?;
    if status == 403 {
        return Err(FfiError::Host(
            "the host did not allow this device to send files".to_string(),
        ));
    }
    if status != 200 && status != 201 && status != 202 {
        return Err(FfiError::Host(format!(
            "the host refused the upload: {}",
            host_message(&view)
        )));
    }

    let upload_id = view
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| FfiError::Host("the host did not return an upload id".to_string()))?
        .to_string();
    let chunk_size = view.get("chunk_size").and_then(Value::as_u64).unwrap_or(0);
    let total_chunks = view
        .get("total_chunks")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let completed: Vec<u64> = view
        .get("completed_chunks")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    if chunk_size == 0 || total_chunks == 0 {
        return Err(FfiError::Host(
            "the host sent an unusable upload plan".to_string(),
        ));
    }
    if !seekable && !completed.is_empty() {
        return Err(FfiError::Io(
            "this file handle cannot seek, so a partial upload cannot be resumed from it"
                .to_string(),
        ));
    }
    // Bytes the host already has, so progress starts where the session resumes.
    let mut resumed_bytes: u64 = 0;
    for index in &completed {
        let offset = *index * chunk_size;
        let len = chunk_size.min(size_bytes.saturating_sub(offset));
        resumed_bytes += len;
    }
    transfer.set_offset(resumed_bytes);

    // Our own BLAKE3 is only comparable when this pass reads the whole file in
    // order, which is the case for a first attempt with nothing completed.
    let hash_here = completed.is_empty();
    let mut hasher = blake3::Hasher::new();

    let mut buffer = vec![0u8; chunk_size as usize];
    for index in 0..total_chunks {
        if completed.contains(&(index as u64)) {
            continue;
        }
        transfer.wait_while_paused().await?;
        let offset = index as u64 * chunk_size;
        let len = chunk_size.min(size_bytes.saturating_sub(offset)) as usize;
        source.read_at(offset, &mut buffer[..len]).await?;
        if hash_here {
            hasher.update(&buffer[..len]);
        }
        let (status, body, _) = inner
            .http
            .request_json(
                "PUT",
                &format!("/api/v1/uploads/{upload_id}/chunks/{index}"),
                &headers,
                Some(&buffer[..len]),
            )
            .await?;
        if status != 200 {
            return Err(FfiError::Host(format!(
                "chunk {index} was rejected: {}",
                host_message(&body)
            )));
        }
        transfer.on_bytes(len as u64);
    }

    let our_checksum = if hash_here {
        Some(hasher.finalize().to_hex().to_string())
    } else {
        None
    };
    let complete_body = json!({ "checksum": our_checksum });
    let payload = serde_json::to_vec(&complete_body)
        .map_err(|err| FfiError::Other(format!("could not encode the completion: {err}")))?;
    let mut headers = inner.auth_headers()?;
    headers.push((REQUEST_HEADER, "1".to_string()));
    let (status, body, _) = inner
        .http
        .request_json(
            "POST",
            &format!("/api/v1/uploads/{upload_id}/complete"),
            &headers,
            Some(&payload),
        )
        .await?;
    if status != 200 {
        return Err(FfiError::Host(format!(
            "the host could not finish the upload: {}",
            host_message(&body)
        )));
    }
    let host_checksum = body
        .get("checksum")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let (Some(ours), Some(theirs)) = (our_checksum.as_deref(), host_checksum.as_deref()) {
        if !ours.eq_ignore_ascii_case(theirs) {
            return Err(FfiError::Host(
                "the host's BLAKE3 does not match the file we sent".to_string(),
            ));
        }
    }
    Ok(host_checksum.or(our_checksum))
}

enum UploadSource {
    File {
        file: tokio::fs::File,
        seekable: bool,
    },
}

impl UploadSource {
    fn seekable(&self) -> bool {
        match self {
            UploadSource::File { seekable, .. } => *seekable,
        }
    }

    async fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<()> {
        match self {
            UploadSource::File { file, seekable } => {
                if *seekable {
                    file.seek(std::io::SeekFrom::Start(offset)).await?;
                }
                file.read_exact(out).await.map_err(|err| {
                    FfiError::Io(format!("could not read the file being sent: {err}"))
                })?;
                Ok(())
            }
        }
    }
}
