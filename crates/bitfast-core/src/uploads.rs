//! Resumable, chunked uploads (phone -> host).
//!
//! Lifecycle:
//!
//! ```text
//! request()  -> PendingApproval --approve()--> Accepted --write_chunk()--> InProgress
//!                     |                            |                          |
//!                 decline()                     cancel()                 complete()
//!                     v                            v                          v
//!                 Declined                     Cancelled                   Completed
//! ```
//!
//! Guarantees:
//!
//! * A chunk index maps to a fixed byte offset, so a duplicate or retried chunk
//!   overwrites the same bytes and can never shift the file.
//! * Writes are serialized per upload and issued as positioned writes, with the
//!   expected length checked before anything touches disk.
//! * The staging file is renamed into the incoming folder only after the size
//!   and the BLAKE3 checksum have been verified.
//! * The chunk map is persisted after every accepted chunk, so a host restart
//!   resumes from exactly the chunks that landed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::checksum::{checksum_file, FileChecksum};
use crate::chunks::ChunkTracker;
use crate::db::{Db, UploadRow};
use crate::error::{CoreError, Result};
use crate::events::{self, EventBus, HostEvent};
use crate::fsutil;
use crate::progress::{Direction, ProgressSnapshot, ProgressThrottle, SpeedMeter, TransferStatus};
use crate::sanitize;
use crate::tokens::{generate_id, now_ms};
use crate::PROGRESS_INTERVAL_MS;

/// Sub-folder of the incoming folder that holds `.part` files.
pub const STAGING_DIR_NAME: &str = ".bitfast-partial";

/// State machine for one upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadStatus {
    /// Waiting for the host to accept the file.
    PendingApproval,
    /// Host accepted the file; chunks may be sent.
    Accepted,
    /// At least one chunk has landed.
    InProgress,
    /// The host restarted (or the phone vanished); chunks can be resumed.
    Interrupted,
    Completed,
    /// Stopped by the phone.
    Cancelled,
    /// Refused by the host.
    Declined,
    Failed,
}

impl UploadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            UploadStatus::PendingApproval => "pending_approval",
            UploadStatus::Accepted => "accepted",
            UploadStatus::InProgress => "in_progress",
            UploadStatus::Interrupted => "interrupted",
            UploadStatus::Completed => "completed",
            UploadStatus::Cancelled => "cancelled",
            UploadStatus::Declined => "declined",
            UploadStatus::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "accepted" => UploadStatus::Accepted,
            "in_progress" => UploadStatus::InProgress,
            "interrupted" => UploadStatus::Interrupted,
            "completed" => UploadStatus::Completed,
            "cancelled" => UploadStatus::Cancelled,
            "declined" => UploadStatus::Declined,
            "failed" => UploadStatus::Failed,
            _ => UploadStatus::PendingApproval,
        }
    }

    /// True when chunks may be written in this state.
    pub fn accepts_chunks(self) -> bool {
        matches!(
            self,
            UploadStatus::Accepted | UploadStatus::InProgress | UploadStatus::Interrupted
        )
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            UploadStatus::Completed
                | UploadStatus::Cancelled
                | UploadStatus::Declined
                | UploadStatus::Failed
        )
    }
}

/// Public, path-free description of an upload.
#[derive(Debug, Clone, Serialize)]
pub struct UploadView {
    pub id: String,
    /// Display name only.
    pub name: String,
    pub size_bytes: u64,
    pub chunk_size: u64,
    pub total_chunks: u32,
    pub completed_chunks: Vec<u32>,
    pub missing_chunks: Vec<u32>,
    pub received_bytes: u64,
    pub status: UploadStatus,
    /// Device that owns this upload (its own id, never a token).
    pub device_id: String,
    pub device_name: String,
    pub checksum: Option<String>,
    pub final_name: Option<String>,
    pub error: Option<String>,
    pub created_at_ms: u64,
}

/// What a client asks for when it starts (or resumes) an upload.
#[derive(Debug, Clone, Default)]
pub struct UploadRequest {
    pub device_id: String,
    pub device_key: String,
    pub device_name: String,
    pub original_name: String,
    pub size_bytes: u64,
    /// Client-side key that lets a later attempt find this upload again.
    pub resume_key: Option<String>,
    /// Optional BLAKE3 hex digest the client promises for the whole file.
    pub expected_checksum: Option<String>,
}

/// Configuration for the upload manager.
#[derive(Debug, Clone)]
pub struct UploadManagerConfig {
    pub incoming_dir: PathBuf,
    pub chunk_size: u64,
    pub auto_accept: bool,
}

/// Result of a completed upload.
#[derive(Debug, Clone)]
pub struct CompletedUpload {
    pub upload_id: String,
    pub name: String,
    pub final_name: String,
    /// Real destination path, for the host only. Never sent to a browser.
    pub final_path: PathBuf,
    pub size_bytes: u64,
    pub checksum: String,
    pub duration: Duration,
    pub average_bytes_per_sec: f64,
}

/// Outcome of the startup recovery pass.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct RecoverReport {
    /// Rows flipped from in-flight to `interrupted`.
    pub interrupted: usize,
    /// Rows dropped because their staging file disappeared.
    pub dropped: usize,
}

/// Live state for one upload in flight.
#[derive(Debug)]
struct UploadSession {
    row: Mutex<UploadRow>,
    tracker: Mutex<ChunkTracker>,
    /// Serializes chunk writes so two writers can never interleave.
    write_lock: tokio::sync::Mutex<()>,
    meter: Mutex<SpeedMeter>,
    throttle: Mutex<ProgressThrottle>,
    started: Mutex<Option<Instant>>,
}

impl UploadSession {
    fn row(&self) -> MutexGuard<'_, UploadRow> {
        self.row.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn tracker(&self) -> MutexGuard<'_, ChunkTracker> {
        self.tracker.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn meter(&self) -> MutexGuard<'_, SpeedMeter> {
        self.meter.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn throttle(&self) -> MutexGuard<'_, ProgressThrottle> {
        self.throttle.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn mark_started(&self) -> Instant {
        let mut guard = self.started.lock().unwrap_or_else(|err| err.into_inner());
        *guard.get_or_insert_with(Instant::now)
    }
}

/// Owns upload state and the staging area.
pub struct UploadManager {
    db: Arc<Db>,
    incoming_dir: PathBuf,
    staging_dir: PathBuf,
    chunk_size: u64,
    bus: EventBus,
    auto_accept: AtomicBool,
    sessions: Mutex<HashMap<String, Arc<UploadSession>>>,
}

impl UploadManager {
    pub fn new(db: Arc<Db>, config: UploadManagerConfig, bus: EventBus) -> Result<Self> {
        if config.chunk_size == 0 {
            return Err(CoreError::BadRequest(
                "chunk size must be greater than zero".to_string(),
            ));
        }
        fsutil::ensure_dir(&config.incoming_dir)?;
        let staging_dir = config.incoming_dir.join(STAGING_DIR_NAME);
        fsutil::ensure_dir(&staging_dir)?;
        Ok(Self {
            db,
            incoming_dir: config.incoming_dir,
            staging_dir,
            chunk_size: config.chunk_size,
            bus,
            auto_accept: AtomicBool::new(config.auto_accept),
            sessions: Mutex::new(HashMap::new()),
        })
    }

    pub fn incoming_dir(&self) -> &Path {
        &self.incoming_dir
    }

    pub fn staging_dir(&self) -> &Path {
        &self.staging_dir
    }

    pub fn chunk_size(&self) -> u64 {
        self.chunk_size
    }

    pub fn auto_accept(&self) -> bool {
        self.auto_accept.load(Ordering::Relaxed)
    }

    pub fn set_auto_accept(&self, enabled: bool) {
        self.auto_accept.store(enabled, Ordering::Relaxed);
    }

    pub fn db(&self) -> &Arc<Db> {
        &self.db
    }

    /// Called once when the host starts: in-flight uploads become resumable and
    /// rows without a staging file are discarded.
    pub fn recover(&self) -> Result<RecoverReport> {
        let interrupted = self.db.mark_interrupted()?;
        let mut dropped = 0;
        for row in self.db.list_incomplete()? {
            if !Path::new(&row.part_path).exists() {
                self.db.delete_upload(&row.id)?;
                dropped += 1;
            }
        }
        Ok(RecoverReport {
            interrupted,
            dropped,
        })
    }

    /// Start a new upload, or pick up an existing one for the same device.
    pub async fn request(&self, request: UploadRequest) -> Result<UploadView> {
        if request.size_bytes > crate::MAX_UPLOAD_BYTES {
            return Err(CoreError::UploadTooLarge {
                size: request.size_bytes,
                limit: crate::MAX_UPLOAD_BYTES,
            });
        }
        let display_name = sanitize::sanitize_filename(&request.original_name)?;
        let device_key = request.device_key.trim().to_string();
        if device_key.len() < 8 {
            return Err(CoreError::BadRequest(
                "missing device key; refresh the page".to_string(),
            ));
        }

        // Resume path: same device, same size, same client resume key.
        if let Some(resume_key) = request.resume_key.as_deref().filter(|key| !key.is_empty()) {
            if let Some(mut row) =
                self.db
                    .find_resumable(&device_key, request.size_bytes, resume_key)?
            {
                if Path::new(&row.part_path).exists() {
                    let previous = UploadStatus::parse(&row.status);
                    row.device_id = request.device_id.clone();
                    row.device_name = request.device_name.clone();
                    // The host already accepted this file once; re-approval is
                    // not required to finish it after a restart.
                    if previous != UploadStatus::PendingApproval {
                        row.status = UploadStatus::Accepted.as_str().to_string();
                    }
                    row.updated_at_ms = now_ms() as i64;
                    self.db.update_upload(&row)?;
                    let session = self.session_for(&row)?;
                    return Ok(view_of(&session));
                }
                // Staging file is gone: fall through and start over.
                self.db.delete_upload(&row.id)?;
            }
        }

        let id = generate_id("up");
        let part_path = self.staging_dir.join(format!("{id}.part"));
        fsutil::create_staging_file(&part_path)?;

        let status = if self.auto_accept() {
            UploadStatus::Accepted
        } else {
            UploadStatus::PendingApproval
        };
        let timestamp = now_ms() as i64;
        let row = UploadRow {
            id: id.clone(),
            device_id: request.device_id.clone(),
            device_key,
            device_name: request.device_name.clone(),
            original_name: display_name,
            chunk_size: self.chunk_size,
            size_bytes: request.size_bytes,
            part_path: part_path.display().to_string(),
            incoming_dir: self.incoming_dir.display().to_string(),
            status: status.as_str().to_string(),
            chunk_map: String::new(),
            final_name: None,
            checksum: None,
            resume_key: request.resume_key.clone(),
            expected_checksum: request.expected_checksum.clone(),
            error: None,
            created_at_ms: timestamp,
            updated_at_ms: timestamp,
        };
        self.db.insert_upload(&row)?;
        let session = self.session_for(&row)?;

        if status == UploadStatus::PendingApproval {
            events::emit(
                &self.bus,
                HostEvent::UploadRequested {
                    upload_id: id,
                    name: row.original_name.clone(),
                    size_bytes: row.size_bytes,
                    device_name: row.device_name.clone(),
                },
            );
        } else {
            events::emit(&self.bus, HostEvent::UploadApproved { upload_id: id });
        }
        Ok(view_of(&session))
    }

    /// Host accepts the file. Clients poll for the state change.
    pub fn approve(&self, upload_id: &str) -> Result<UploadView> {
        let session = self.session(upload_id)?;
        {
            let mut row = session.row();
            let status = UploadStatus::parse(&row.status);
            if !matches!(
                status,
                UploadStatus::PendingApproval | UploadStatus::Accepted | UploadStatus::Interrupted
            ) {
                return Err(CoreError::UploadState(status.as_str().to_string()));
            }
            row.status = UploadStatus::Accepted.as_str().to_string();
            row.error = None;
            self.db.update_upload(&row)?;
        }
        events::emit(
            &self.bus,
            HostEvent::UploadApproved {
                upload_id: upload_id.to_string(),
            },
        );
        Ok(view_of(&session))
    }

    /// Host refuses the file.
    pub async fn decline(&self, upload_id: &str) -> Result<UploadView> {
        let session = self.session(upload_id)?;
        let part_path = {
            let mut row = session.row();
            let status = UploadStatus::parse(&row.status);
            if status.is_terminal() {
                return Err(CoreError::UploadState(status.as_str().to_string()));
            }
            row.status = UploadStatus::Declined.as_str().to_string();
            self.db.update_upload(&row)?;
            PathBuf::from(&row.part_path)
        };
        self.remove_staging(&part_path).await;
        events::emit(
            &self.bus,
            HostEvent::UploadDeclined {
                upload_id: upload_id.to_string(),
            },
        );
        Ok(view_of(&session))
    }

    /// Phone (or host) cancels. The staging file is dropped.
    pub async fn cancel(&self, upload_id: &str) -> Result<UploadView> {
        let session = self.session(upload_id)?;
        let part_path = {
            let mut row = session.row();
            let status = UploadStatus::parse(&row.status);
            if status == UploadStatus::Completed {
                return Err(CoreError::UploadState(status.as_str().to_string()));
            }
            row.status = UploadStatus::Cancelled.as_str().to_string();
            self.db.update_upload(&row)?;
            PathBuf::from(&row.part_path)
        };
        self.remove_staging(&part_path).await;
        {
            let mut tracker = session.tracker();
            *tracker = ChunkTracker::new(tracker.size_bytes(), tracker.chunk_size())?;
        }
        events::emit(
            &self.bus,
            HostEvent::UploadCancelled {
                upload_id: upload_id.to_string(),
            },
        );
        Ok(view_of(&session))
    }

    /// Write one chunk at its fixed offset.
    pub async fn write_chunk(
        &self,
        upload_id: &str,
        device_id: &str,
        index: u32,
        body: Vec<u8>,
    ) -> Result<UploadView> {
        let session = self.session(upload_id)?;

        let (expected_len, offset, part_path, status, owner) = {
            let tracker = session.tracker();
            let row = session.row();
            let total_chunks = tracker.total_chunks();
            let (Some(expected_len), Some(offset)) =
                (tracker.chunk_len(index), tracker.offset(index))
            else {
                return Err(CoreError::ChunkOutOfRange {
                    index,
                    total: total_chunks,
                });
            };
            (
                expected_len,
                offset,
                PathBuf::from(&row.part_path),
                UploadStatus::parse(&row.status),
                row.device_id.clone(),
            )
        };

        if owner != device_id {
            // Only the device that created the upload may write to it.
            return Err(CoreError::DeviceNotApproved);
        }
        if !status.accepts_chunks() {
            return Err(CoreError::UploadState(status.as_str().to_string()));
        }
        if body.len() as u64 != expected_len {
            return Err(CoreError::ChunkLengthMismatch {
                index,
                expected: expected_len,
                actual: body.len() as u64,
            });
        }

        session.mark_started();
        let _guard = session.write_lock.lock().await;
        let write_result = tokio::task::spawn_blocking(move || -> Result<()> {
            let file = fsutil::open_staging_file(&part_path)?;
            fsutil::write_all_at(&file, offset, &body)?;
            Ok(())
        })
        .await
        .map_err(|err| CoreError::Other(format!("upload worker failed: {err}")))?;

        if let Err(err) = write_result {
            let mut row = session.row();
            row.status = UploadStatus::Failed.as_str().to_string();
            row.error = Some(err.public_message());
            let _ = self.db.update_upload(&row);
            events::emit(
                &self.bus,
                HostEvent::UploadFailed {
                    upload_id: upload_id.to_string(),
                    name: row.original_name.clone(),
                    error: err.public_message(),
                },
            );
            return Err(err);
        }

        let (received, completed_map, total_bytes) = {
            let mut tracker = session.tracker();
            tracker.mark_completed(index)?;
            (
                tracker.completed_bytes(),
                tracker.encode(),
                tracker.size_bytes(),
            )
        };
        {
            let mut row = session.row();
            if UploadStatus::parse(&row.status) == UploadStatus::Accepted {
                row.status = UploadStatus::InProgress.as_str().to_string();
            }
            row.chunk_map = completed_map.clone();
            row.updated_at_ms = now_ms() as i64;
            self.db.update_upload(&row)?;
        }

        {
            let mut meter = session.meter();
            meter.record(received);
            let speed = meter.bytes_per_sec();
            let eta = meter.eta_seconds(received, total_bytes);
            let should_emit = session.throttle().should_emit();
            if should_emit {
                let name = session.row().original_name.clone();
                events::emit(
                    &self.bus,
                    events::progress_event(ProgressSnapshot::new(
                        upload_id,
                        Direction::Upload,
                        TransferStatus::Active,
                        name,
                        received,
                        total_bytes,
                        speed,
                        eta,
                    )),
                );
            }
        }

        Ok(view_of(&session))
    }

    /// Verify and finalize an upload. Renames the staging file into place.
    pub async fn complete(
        &self,
        upload_id: &str,
        expected: Option<String>,
    ) -> Result<CompletedUpload> {
        let session = self.session(upload_id)?;

        let (missing, size_bytes, part_path, display_name, stored_expected, status) = {
            let tracker = session.tracker();
            let row = session.row();
            (
                tracker.missing_count(),
                row.size_bytes,
                PathBuf::from(&row.part_path),
                row.original_name.clone(),
                row.expected_checksum.clone(),
                UploadStatus::parse(&row.status),
            )
        };

        if status == UploadStatus::Completed {
            return Err(CoreError::UploadState(status.as_str().to_string()));
        }
        if !status.accepts_chunks() {
            // A file the host never accepted must not be finalized.
            return Err(CoreError::UploadState(status.as_str().to_string()));
        }
        if missing > 0 {
            return Err(CoreError::ChunksMissing { missing });
        }

        // Make sure no chunk write is in flight while we hash and rename.
        let _guard = session.write_lock.lock().await;

        let actual_size = tokio::fs::metadata(&part_path)
            .await
            .map_err(CoreError::Io)?
            .len();
        if actual_size != size_bytes {
            let error = CoreError::SizeMismatch {
                expected: size_bytes,
                actual: actual_size,
            };
            self.fail(&session, &error.to_string());
            return Err(error);
        }

        {
            let file = fsutil::open_staging_file(&part_path)?;
            fsutil::sync_file(&file)?;
        }

        let checksum: FileChecksum = checksum_file(&part_path).await?;
        let promised = expected.or(stored_expected);
        if let Some(promised) = promised {
            let promised = promised.trim().to_ascii_lowercase();
            if !promised.is_empty() && promised != checksum.hex {
                let error = CoreError::ChecksumMismatch {
                    expected: promised,
                    actual: checksum.hex.clone(),
                };
                self.fail(&session, &error.to_string());
                return Err(error);
            }
        }

        // Install the verified staging file under a free name. `install_completed`
        // never replaces a file the user already has and works on Windows as
        // well as on Unix (see its documentation for why a plain rename does
        // not).
        let destination =
            match fsutil::install_completed(&part_path, &self.incoming_dir, &display_name) {
                Ok(path) => path,
                Err(error) => {
                    self.fail(&session, &error.to_string());
                    return Err(error);
                }
            };
        let final_name = destination
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&display_name)
            .to_string();

        let created_at_ms = {
            let row = session.row();
            row.created_at_ms
        };
        let duration =
            Duration::from_millis((now_ms() as i64).saturating_sub(created_at_ms).max(0) as u64);
        let average = if duration.as_secs_f64() > 0.0 {
            size_bytes as f64 / duration.as_secs_f64()
        } else {
            0.0
        };

        {
            let mut row = session.row();
            row.status = UploadStatus::Completed.as_str().to_string();
            row.final_name = Some(final_name.clone());
            row.checksum = Some(checksum.hex.clone());
            row.error = None;
            self.db.update_upload(&row)?;
        }

        events::emit(
            &self.bus,
            HostEvent::UploadCompleted {
                upload_id: upload_id.to_string(),
                name: display_name.clone(),
                final_name: final_name.clone(),
                size_bytes,
                checksum: checksum.hex.clone(),
                duration_ms: duration.as_millis() as u64,
                average_bytes_per_sec: average,
            },
        );

        let snapshot = ProgressSnapshot::new(
            upload_id,
            Direction::Upload,
            TransferStatus::Completed,
            display_name.clone(),
            size_bytes,
            size_bytes,
            average,
            None,
        );
        events::emit(&self.bus, events::progress_event(snapshot));

        Ok(CompletedUpload {
            upload_id: upload_id.to_string(),
            name: display_name,
            final_name,
            final_path: destination,
            size_bytes,
            checksum: checksum.hex,
            duration,
            average_bytes_per_sec: average,
        })
    }

    fn fail(&self, session: &Arc<UploadSession>, reason: &str) {
        let mut row = session.row();
        row.status = UploadStatus::Failed.as_str().to_string();
        row.error = Some(reason.to_string());
        let _ = self.db.update_upload(&row);
        let _ = self.bus.send(HostEvent::UploadFailed {
            upload_id: row.id.clone(),
            name: row.original_name.clone(),
            error: reason.to_string(),
        });
    }

    async fn remove_staging(&self, path: &Path) {
        if path.exists() {
            let _ = tokio::fs::remove_file(path).await;
        }
    }

    /// View of one upload, restricted to the device that owns it.
    pub fn view_for(&self, upload_id: &str, device_id: &str) -> Result<UploadView> {
        let view = self.view(upload_id)?;
        if view.device_id != device_id {
            return Err(CoreError::DeviceNotApproved);
        }
        Ok(view)
    }

    /// All uploads belonging to one device, newest first.
    pub fn list_for_device(&self, device_id: &str) -> Result<Vec<UploadView>> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|view| view.device_id == device_id)
            .collect())
    }

    /// Current view of one upload.
    pub fn view(&self, upload_id: &str) -> Result<UploadView> {
        Ok(view_of(&self.session(upload_id)?))
    }

    /// All uploads, newest first.
    pub fn list(&self) -> Result<Vec<UploadView>> {
        let rows = self.db.list_uploads(500)?;
        let mut views = Vec::with_capacity(rows.len());
        for row in rows {
            match self.session_for(&row) {
                Ok(session) => views.push(view_of(&session)),
                Err(err) => {
                    tracing::warn!(upload = %row.id, error = %err, "skipping unreadable upload row");
                }
            }
        }
        Ok(views)
    }

    /// Bytes of staging data currently on disk (host UI total).
    pub fn staging_bytes(&self) -> u64 {
        let mut total = 0;
        if let Ok(entries) = std::fs::read_dir(&self.staging_dir) {
            for entry in entries.flatten() {
                if let Ok(metadata) = entry.metadata() {
                    total += metadata.len();
                }
            }
        }
        total
    }

    fn session(&self, upload_id: &str) -> Result<Arc<UploadSession>> {
        {
            let sessions = self.sessions.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(session) = sessions.get(upload_id) {
                return Ok(session.clone());
            }
        }
        let row = self
            .db
            .get_upload(upload_id)?
            .ok_or(CoreError::UnknownUpload)?;
        self.session_for(&row)
    }

    fn session_for(&self, row: &UploadRow) -> Result<Arc<UploadSession>> {
        let mut sessions = self.sessions.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(existing) = sessions.get(&row.id) {
            return Ok(existing.clone());
        }
        let tracker = ChunkTracker::restore(row.size_bytes, row.chunk_size, &row.chunk_map)?;
        if row.chunk_size != self.chunk_size {
            // Chunk size is part of the protocol: refuse to guess.
            tracing::warn!(
                upload = %row.id,
                stored = row.chunk_size,
                current = self.chunk_size,
                "upload uses a different chunk size than this build"
            );
        }
        let session = Arc::new(UploadSession {
            row: Mutex::new(row.clone()),
            tracker: Mutex::new(tracker),
            write_lock: tokio::sync::Mutex::new(()),
            meter: Mutex::new(SpeedMeter::default()),
            throttle: Mutex::new(ProgressThrottle::new(Duration::from_millis(
                PROGRESS_INTERVAL_MS,
            ))),
            started: Mutex::new(None),
        });
        sessions.insert(row.id.clone(), session.clone());
        Ok(session)
    }
}

/// Build the public view from live state.
fn view_of(session: &Arc<UploadSession>) -> UploadView {
    let row = session.row();
    let tracker = session.tracker();
    UploadView {
        id: row.id.clone(),
        name: row.original_name.clone(),
        size_bytes: row.size_bytes,
        chunk_size: row.chunk_size,
        total_chunks: tracker.total_chunks(),
        completed_chunks: tracker.completed_chunks(),
        missing_chunks: tracker.missing_chunks(),
        received_bytes: tracker.completed_bytes(),
        status: UploadStatus::parse(&row.status),
        device_id: row.device_id.clone(),
        device_name: row.device_name.clone(),
        checksum: row.checksum.clone(),
        final_name: row.final_name.clone(),
        error: row.error.clone(),
        created_at_ms: row.created_at_ms.max(0) as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;
    /// Every test upload is created by (and written by) this device.
    const DEVICE: &str = "dev_1";

    fn setup() -> (tempfile::TempDir, UploadManager) {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::open_in_memory().unwrap());
        let manager = UploadManager::new(
            db,
            UploadManagerConfig {
                incoming_dir: dir.path().join("Incoming"),
                chunk_size: MIB,
                auto_accept: false,
            },
            events::new_bus(),
        )
        .unwrap();
        (dir, manager)
    }

    fn request(name: &str, size: u64) -> UploadRequest {
        UploadRequest {
            device_id: "dev_1".to_string(),
            device_key: "device-key-1234".to_string(),
            device_name: "Pixel".to_string(),
            original_name: name.to_string(),
            size_bytes: size,
            resume_key: Some("resume-1".to_string()),
            expected_checksum: None,
        }
    }

    fn chunk_payload(index: u32, len: usize) -> Vec<u8> {
        (0..len)
            .map(|offset| ((index as usize + offset) % 251) as u8)
            .collect()
    }

    #[tokio::test]
    async fn upload_requires_approval_before_chunks() {
        let (_dir, manager) = setup();
        let view = manager.request(request("photo.jpg", MIB)).await.unwrap();
        assert_eq!(view.status, UploadStatus::PendingApproval);
        assert_eq!(view.total_chunks, 1);

        let blocked = manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await;
        assert!(matches!(blocked, Err(CoreError::UploadState(_))));

        manager.approve(&view.id).unwrap();
        let accepted = manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await
            .unwrap();
        assert_eq!(accepted.status, UploadStatus::InProgress);
        assert_eq!(accepted.received_bytes, MIB);
    }

    #[tokio::test]
    async fn auto_accept_skips_the_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let manager = UploadManager::new(
            Arc::new(Db::open_in_memory().unwrap()),
            UploadManagerConfig {
                incoming_dir: dir.path().join("Incoming"),
                chunk_size: MIB,
                auto_accept: true,
            },
            events::new_bus(),
        )
        .unwrap();
        let view = manager.request(request("photo.jpg", 10)).await.unwrap();
        assert_eq!(view.status, UploadStatus::Accepted);
    }

    /// BLAKE3 of an empty input, quoted so a dependency change cannot hide it.
    const EMPTY_BLAKE3: &str = "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262";

    #[tokio::test]
    async fn a_zero_byte_upload_completes_without_any_chunk() {
        let (dir, manager) = setup();
        let view = manager.request(request("empty.bin", 0)).await.unwrap();

        assert_eq!(view.total_chunks, 0);
        assert!(view.missing_chunks.is_empty());
        assert_eq!(view.received_bytes, 0);
        assert_eq!(view.status, UploadStatus::PendingApproval);

        manager.approve(&view.id).unwrap();
        let completed = manager.complete(&view.id, None).await.unwrap();

        assert_eq!(completed.size_bytes, 0);
        assert_eq!(completed.final_name, "empty.bin");
        assert_eq!(completed.checksum, EMPTY_BLAKE3);
        assert_eq!(completed.checksum, blake3::hash(b"").to_hex().to_string());

        let path = dir.path().join("Incoming").join("empty.bin");
        let metadata = std::fs::metadata(&path).unwrap();
        assert!(metadata.is_file());
        assert_eq!(metadata.len(), 0);

        // The staging file is gone: the empty file was moved into place.
        let staging = dir.path().join("Incoming").join(STAGING_DIR_NAME);
        let leftovers: Vec<_> = std::fs::read_dir(&staging)
            .map(|entries| entries.flatten().collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "staging folder should be empty");
    }

    #[tokio::test]
    async fn complete_writes_the_file_and_reports_a_checksum() {
        let (_dir, manager) = setup();
        let size = 2 * MIB;
        let view = manager.request(request("clip.bin", size)).await.unwrap();
        manager.approve(&view.id).unwrap();

        manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await
            .unwrap();
        manager
            .write_chunk(&view.id, DEVICE, 1, chunk_payload(1, MIB as usize))
            .await
            .unwrap();

        let done = manager.complete(&view.id, None).await.unwrap();
        assert_eq!(done.size_bytes, size);
        assert_eq!(done.final_name, "clip.bin");
        assert!(done.final_path.exists());

        let on_disk = std::fs::read(&done.final_path).unwrap();
        assert_eq!(on_disk.len() as u64, size);
        assert_eq!(&on_disk[..4], &chunk_payload(0, MIB as usize)[..4]);
        assert_eq!(on_disk, {
            let mut expected = chunk_payload(0, MIB as usize);
            expected.extend(chunk_payload(1, MIB as usize));
            expected
        });
        assert_eq!(done.checksum, crate::checksum::checksum_bytes(&on_disk));
    }

    /// The final file must land next to - never on top of - a file the user
    /// already has, and the staging file has to be gone afterwards. This is the
    /// Windows regression: renaming over a `create_new` placeholder fails there.
    #[tokio::test]
    async fn completion_keeps_an_existing_file_and_cleans_the_staging_area() {
        let (_dir, manager) = setup();
        let incoming = manager.incoming_dir().to_path_buf();

        let user_file = incoming.join("photo.jpg");
        std::fs::write(&user_file, b"the user's own photo").unwrap();

        let view = manager.request(request("photo.jpg", MIB)).await.unwrap();
        manager.approve(&view.id).unwrap();
        manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await
            .unwrap();

        let done = manager.complete(&view.id, None).await.unwrap();
        assert_eq!(done.final_name, "photo (1).jpg");
        assert_eq!(done.final_path, incoming.join("photo (1).jpg"));
        assert_eq!(
            done.checksum,
            crate::checksum::checksum_bytes(&chunk_payload(0, MIB as usize))
        );

        // The user's file is untouched and complete.
        assert_eq!(std::fs::read(&user_file).unwrap(), b"the user's own photo");
        // The upload is complete to the last byte, not truncated.
        let installed = std::fs::read(&done.final_path).unwrap();
        assert_eq!(installed, chunk_payload(0, MIB as usize));
        assert_eq!(done.checksum, crate::checksum::checksum_bytes(&installed));

        // Nothing of ours is left behind: no `.part`, no empty placeholder.
        let staging_dir = incoming.join(STAGING_DIR_NAME);
        let staged: Vec<String> = std::fs::read_dir(&staging_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert!(staged.is_empty(), "staging leftovers: {staged:?}");

        let names: Vec<String> = std::fs::read_dir(&incoming)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .filter(|name| !name.starts_with('.'))
            .collect();
        assert_eq!(
            names.len(),
            2,
            "expected the user's file plus the upload: {names:?}"
        );
        // A directory reports a length of zero on Windows, so only regular
        // files can be treated as a zero-byte leftover here.
        let empty_files: Vec<String> = std::fs::read_dir(&incoming)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| {
                entry
                    .file_type()
                    .map(|kind| kind.is_file())
                    .unwrap_or(false)
            })
            .filter(|entry| entry.metadata().unwrap().len() == 0)
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            empty_files.is_empty(),
            "zero-byte leftovers: {empty_files:?}"
        );
    }

    #[tokio::test]
    async fn completing_with_missing_chunks_fails() {
        let (_dir, manager) = setup();
        let view = manager.request(request("clip.bin", 2 * MIB)).await.unwrap();
        manager.approve(&view.id).unwrap();
        let err = manager.complete(&view.id, None).await.unwrap_err();
        assert!(matches!(err, CoreError::ChunksMissing { missing: 2 }));
    }

    #[tokio::test]
    async fn wrong_chunk_length_is_rejected_without_touching_disk() {
        let (_dir, manager) = setup();
        let view = manager.request(request("clip.bin", 2 * MIB)).await.unwrap();
        manager.approve(&view.id).unwrap();

        let err = manager
            .write_chunk(&view.id, DEVICE, 0, vec![0u8; 1024])
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::ChunkLengthMismatch { .. }));
        assert_eq!(manager.view(&view.id).unwrap().received_bytes, 0);

        // Out-of-range indices are refused too.
        let err = manager
            .write_chunk(&view.id, DEVICE, 2, vec![0u8; 1024])
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::ChunkOutOfRange { index: 2, .. }));
    }

    #[tokio::test]
    async fn duplicate_chunks_are_idempotent() {
        let (_dir, manager) = setup();
        let view = manager.request(request("clip.bin", 2 * MIB)).await.unwrap();
        manager.approve(&view.id).unwrap();

        let first = manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await
            .unwrap();
        let second = manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await
            .unwrap();
        assert_eq!(first.received_bytes, second.received_bytes);
        assert_eq!(second.completed_chunks, vec![0]);
    }

    #[tokio::test]
    async fn checksum_mismatch_is_reported() {
        let (_dir, manager) = setup();
        let view = manager.request(request("clip.bin", MIB)).await.unwrap();
        manager.approve(&view.id).unwrap();
        manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await
            .unwrap();

        let err = manager
            .complete(&view.id, Some("deadbeef".to_string()))
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::ChecksumMismatch { .. }));
        assert_eq!(manager.view(&view.id).unwrap().status, UploadStatus::Failed);
    }

    #[tokio::test]
    async fn resume_after_recovery_reports_missing_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("state.sqlite");
        let incoming = dir.path().join("Incoming");

        let upload_id = {
            let manager = UploadManager::new(
                Arc::new(Db::open(&db_path).unwrap()),
                UploadManagerConfig {
                    incoming_dir: incoming.clone(),
                    chunk_size: MIB,
                    auto_accept: false,
                },
                events::new_bus(),
            )
            .unwrap();
            let view = manager.request(request("big.bin", 4 * MIB)).await.unwrap();
            manager.approve(&view.id).unwrap();
            manager
                .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
                .await
                .unwrap();
            manager
                .write_chunk(&view.id, DEVICE, 2, chunk_payload(2, MIB as usize))
                .await
                .unwrap();
            view.id
        };

        // Simulate a host restart: new manager on the same database folder.
        let manager = UploadManager::new(
            Arc::new(Db::open(&db_path).unwrap()),
            UploadManagerConfig {
                incoming_dir: incoming,
                chunk_size: MIB,
                auto_accept: false,
            },
            events::new_bus(),
        )
        .unwrap();
        let report = manager.recover().unwrap();
        assert_eq!(report.interrupted, 1);
        assert_eq!(report.dropped, 0);

        let resumed = manager.request(request("big.bin", 4 * MIB)).await.unwrap();
        assert_eq!(resumed.id, upload_id);
        assert_eq!(resumed.completed_chunks, vec![0, 2]);
        assert_eq!(resumed.missing_chunks, vec![1, 3]);
        assert_eq!(resumed.status, UploadStatus::Accepted);
        assert_eq!(resumed.received_bytes, 2 * MIB);

        manager
            .write_chunk(&resumed.id, DEVICE, 1, chunk_payload(1, MIB as usize))
            .await
            .unwrap();
        manager
            .write_chunk(&resumed.id, DEVICE, 3, chunk_payload(3, MIB as usize))
            .await
            .unwrap();
        let done = manager.complete(&resumed.id, None).await.unwrap();
        assert_eq!(done.size_bytes, 4 * MIB);
    }

    #[tokio::test]
    async fn recovery_drops_rows_whose_staging_file_vanished() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("state.sqlite");
        let incoming = dir.path().join("Incoming");

        let manager = UploadManager::new(
            Arc::new(Db::open(&db_path).unwrap()),
            UploadManagerConfig {
                incoming_dir: incoming.clone(),
                chunk_size: MIB,
                auto_accept: false,
            },
            events::new_bus(),
        )
        .unwrap();
        let _view = manager.request(request("gone.bin", MIB)).await.unwrap();
        // Remove the staging file behind the manager's back.
        std::fs::remove_dir_all(incoming.join(STAGING_DIR_NAME)).unwrap();

        let report = manager.recover().unwrap();
        assert_eq!(report.dropped, 1);
        assert!(manager.list().unwrap().is_empty());
    }

    #[tokio::test]
    async fn rejects_path_traversal_names() {
        let (_dir, manager) = setup();
        for bad in ["../evil.sh", "..", "a/b"] {
            let err = manager.request(request(bad, 1)).await.unwrap_err();
            assert!(matches!(err, CoreError::InvalidName(_)), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn sanitizes_but_keeps_usable_names() {
        let (_dir, manager) = setup();
        let view = manager
            .request(request("report:final?.pdf", 1))
            .await
            .unwrap();
        assert_eq!(view.name, "report_final_.pdf");
    }

    #[tokio::test]
    async fn oversized_uploads_are_refused_early() {
        let (_dir, manager) = setup();
        let err = manager
            .request(request("huge.bin", crate::MAX_UPLOAD_BYTES + 1))
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::UploadTooLarge { .. }));
    }

    #[tokio::test]
    async fn empty_files_complete_without_chunks() {
        let (_dir, manager) = setup();
        let view = manager.request(request("empty.txt", 0)).await.unwrap();
        manager.approve(&view.id).unwrap();
        let done = manager.complete(&view.id, None).await.unwrap();
        assert_eq!(done.size_bytes, 0);
        assert_eq!(done.checksum, crate::checksum::checksum_bytes(b""));
        assert_eq!(std::fs::read(&done.final_path).unwrap().len(), 0);
    }

    #[tokio::test]
    async fn name_collisions_get_a_suffix() {
        let (_dir, manager) = setup();
        for expected in ["note.txt", "note (1).txt", "note (2).txt"] {
            let view = manager.request(request("note.txt", 1)).await.unwrap();
            manager.approve(&view.id).unwrap();
            manager
                .write_chunk(&view.id, DEVICE, 0, vec![7u8])
                .await
                .unwrap();
            let done = manager.complete(&view.id, None).await.unwrap();
            assert_eq!(done.final_name, expected);
        }
    }

    #[tokio::test]
    async fn decline_removes_the_staging_file() {
        let (_dir, manager) = setup();
        let view = manager.request(request("nope.bin", MIB)).await.unwrap();
        let part = manager.view(&view.id).unwrap();
        assert_eq!(part.status, UploadStatus::PendingApproval);
        let declined = manager.decline(&view.id).await.unwrap();
        assert_eq!(declined.status, UploadStatus::Declined);
        let staging = manager.staging_dir().to_path_buf();
        let entries: Vec<_> = std::fs::read_dir(&staging)
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .map(|e| e == "part")
                    .unwrap_or(false)
            })
            .collect();
        assert!(entries.is_empty());
        // Declined uploads cannot receive chunks.
        assert!(manager
            .write_chunk(&view.id, DEVICE, 0, vec![0u8; MIB as usize])
            .await
            .is_err());
    }

    #[tokio::test]
    async fn cancel_removes_the_staging_file() {
        let (_dir, manager) = setup();
        let view = manager.request(request("stop.bin", MIB)).await.unwrap();
        manager.approve(&view.id).unwrap();
        manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await
            .unwrap();
        let cancelled = manager.cancel(&view.id).await.unwrap();
        assert_eq!(cancelled.status, UploadStatus::Cancelled);
        assert_eq!(cancelled.received_bytes, 0);
    }

    #[tokio::test]
    async fn partial_last_chunk_must_match_its_short_length() {
        let (_dir, manager) = setup();
        let size = MIB + 512;
        let view = manager.request(request("odd.bin", size)).await.unwrap();
        manager.approve(&view.id).unwrap();
        manager
            .write_chunk(&view.id, DEVICE, 0, chunk_payload(0, MIB as usize))
            .await
            .unwrap();

        // The final chunk is 512 bytes; a full chunk is refused.
        assert!(manager
            .write_chunk(&view.id, DEVICE, 1, chunk_payload(1, MIB as usize))
            .await
            .is_err());
        manager
            .write_chunk(&view.id, DEVICE, 1, chunk_payload(1, 512))
            .await
            .unwrap();
        let done = manager.complete(&view.id, None).await.unwrap();
        assert_eq!(done.size_bytes, size);
        assert_eq!(std::fs::metadata(&done.final_path).unwrap().len(), size);
    }
}
