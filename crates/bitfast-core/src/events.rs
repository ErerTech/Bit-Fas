//! Host-facing events, published on a Tokio broadcast channel.
//!
//! The desktop host subscribes and forwards these to the UI through Tauri
//! events. Only lightweight snapshots travel: ids, display names, sizes,
//! speeds. Never file contents, never absolute paths, never tokens.

use serde::Serialize;

use crate::progress::{Direction, ProgressSnapshot, TransferStatus};

/// Everything the host UI needs to react to.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostEvent {
    /// A phone presented a valid pairing code and waits for approval.
    DeviceRequested {
        device_id: String,
        request_id: String,
        name: String,
        platform: String,
    },
    DeviceApproved {
        device_id: String,
        name: String,
        can_upload: bool,
        can_download: bool,
    },
    DeviceDenied {
        device_id: String,
        name: String,
    },
    DeviceRevoked {
        device_id: String,
        name: String,
    },
    /// The pairing code changed (refreshed) or expired.
    PairingCodeChanged {
        expires_at_ms: u64,
        expired: bool,
    },
    /// A phone asked to send a file and waits for approval.
    UploadRequested {
        upload_id: String,
        name: String,
        size_bytes: u64,
        device_name: String,
    },
    UploadApproved {
        upload_id: String,
    },
    UploadDeclined {
        upload_id: String,
    },
    UploadCancelled {
        upload_id: String,
    },
    /// Throttled progress tick (uploads and downloads).
    Progress {
        snapshot: ProgressSnapshot,
    },
    UploadCompleted {
        upload_id: String,
        name: String,
        final_name: String,
        size_bytes: u64,
        checksum: String,
        duration_ms: u64,
        average_bytes_per_sec: f64,
    },
    UploadFailed {
        upload_id: String,
        name: String,
        error: String,
    },
    SessionStarted {
        session_id: String,
        started_at_ms: u64,
    },
    SessionStopped {
        session_id: String,
    },
    SharedFilesChanged,
}

/// Broadcast bus shared by the server, the upload manager and the host UI.
pub type EventBus = tokio::sync::broadcast::Sender<HostEvent>;

/// Create a bus with room for bursts of progress events.
pub fn new_bus() -> EventBus {
    let (tx, _rx) = tokio::sync::broadcast::channel(1024);
    tx
}

/// Convenience wrapper that ignores "no subscribers" errors.
pub fn emit(bus: &EventBus, event: HostEvent) {
    // `send` only fails when nobody is listening, which is normal in tests and
    // in the headless dev host.
    let _ = bus.send(event);
}

/// Helper to build a progress event.
pub fn progress_event(snapshot: ProgressSnapshot) -> HostEvent {
    HostEvent::Progress { snapshot }
}

/// Helper to build a terminal progress event for a finished transfer.
pub fn finished_progress(
    transfer_id: &str,
    direction: Direction,
    name: &str,
    total_bytes: u64,
    average_bytes_per_sec: f64,
) -> ProgressSnapshot {
    ProgressSnapshot::new(
        transfer_id,
        direction,
        TransferStatus::Completed,
        name,
        total_bytes,
        total_bytes,
        average_bytes_per_sec,
        None,
    )
}
