//! Shared application state for the LAN server.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bitfast_core::db::Db;
use bitfast_core::events::{self, EventBus, HostEvent};
use bitfast_core::session::{DeviceView, SessionManager};
use bitfast_core::shared::{SharedFileHostView, SharedRegistry};
use bitfast_core::uploads::{UploadManager, UploadManagerConfig, UploadView};
use bitfast_core::Result;
use serde::Serialize;

/// Everything the server needs to come up.
pub struct StateSetup {
    pub db: Arc<Db>,
    pub host_name: String,
    pub incoming_dir: PathBuf,
    pub chunk_size: u64,
    pub auto_accept_uploads: bool,
    pub pairing_ttl: Duration,
    /// True when this state serves a TLS 1.3 session instead of plain HTTP.
    pub transport_encrypted: bool,
}

/// Cheap-to-clone handle to the running server state.
#[derive(Clone)]
pub struct AppState {
    pub inner: Arc<Inner>,
}

pub struct Inner {
    pub session: SessionManager,
    pub shared: SharedRegistry,
    pub uploads: UploadManager,
    pub db: Arc<Db>,
    pub bus: EventBus,
    pub host_name: String,
    pub incoming_dir: PathBuf,
    pub pairing_ttl: Duration,
    pub transport_encrypted: bool,
    pub rate_limiter: RateLimiter,
}

impl AppState {
    pub fn new(setup: StateSetup) -> Result<Self> {
        let db = setup.db;
        let bus = events::new_bus();
        let uploads = UploadManager::new(
            db.clone(),
            UploadManagerConfig {
                incoming_dir: setup.incoming_dir.clone(),
                chunk_size: setup.chunk_size,
                auto_accept: setup.auto_accept_uploads,
            },
            bus.clone(),
        )?;
        let session = SessionManager::new(bus.clone());
        Ok(Self {
            inner: Arc::new(Inner {
                session,
                shared: SharedRegistry::new(),
                uploads,
                db,
                bus,
                host_name: setup.host_name,
                incoming_dir: setup.incoming_dir,
                pairing_ttl: setup.pairing_ttl,
                transport_encrypted: setup.transport_encrypted,
                rate_limiter: RateLimiter::new(10, Duration::from_secs(60)),
            }),
        })
    }

    /// Subscribe to host events (used by the Tauri bridge and the dev host).
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<HostEvent> {
        self.inner.bus.subscribe()
    }

    /// One-shot description of everything the desktop UI renders.
    pub fn snapshot(&self) -> HostSnapshot {
        let devices = self.inner.session.devices();
        let pending: Vec<DeviceView> = devices
            .iter()
            .filter(|device| device.state == bitfast_core::session::DeviceState::Pending)
            .cloned()
            .collect();
        HostSnapshot {
            running: self.inner.session.is_running(),
            session_id: self.inner.session.session_id(),
            host_name: self.inner.session.host_name(),
            pairing_expires_at_ms: self.inner.session.pairing_expires_at_ms(),
            auto_accept_uploads: self.inner.uploads.auto_accept(),
            incoming_dir: self.inner.incoming_dir.display().to_string(),
            devices,
            pending_devices: pending,
            shared_files: self.inner.shared.list(),
            uploads: self.inner.uploads.list().unwrap_or_default(),
            staged_bytes: self.inner.uploads.staging_bytes(),
        }
    }

    // ---- host control surface (used by Tauri commands and the dev CLI) ----

    pub fn approve_device(
        &self,
        device_id: &str,
        can_upload: bool,
        can_download: bool,
    ) -> Result<DeviceView> {
        let (view, _token) = self
            .inner
            .session
            .approve(device_id, can_upload, can_download)?;
        Ok(view)
    }

    pub fn deny_device(&self, device_id: &str) -> Result<DeviceView> {
        self.inner.session.deny(device_id)
    }

    pub fn revoke_device(&self, device_id: &str) -> Result<DeviceView> {
        self.inner.session.revoke(device_id)
    }

    pub fn set_device_permissions(
        &self,
        device_id: &str,
        can_upload: bool,
        can_download: bool,
    ) -> Result<DeviceView> {
        self.inner
            .session
            .set_permissions(device_id, can_upload, can_download)
    }

    pub fn approve_upload(&self, upload_id: &str) -> Result<UploadView> {
        self.inner.uploads.approve(upload_id)
    }

    pub async fn decline_upload(&self, upload_id: &str) -> Result<UploadView> {
        self.inner.uploads.decline(upload_id).await
    }

    pub async fn cancel_upload(&self, upload_id: &str) -> Result<UploadView> {
        self.inner.uploads.cancel(upload_id).await
    }

    pub fn add_shared_file(&self, path: &std::path::Path) -> Result<SharedFileHostView> {
        let file = self.inner.shared.add_path(path)?;
        events::emit(&self.inner.bus, HostEvent::SharedFilesChanged);
        Ok(file)
    }

    pub fn remove_shared_file(&self, id: &str) -> bool {
        let removed = self.inner.shared.remove(id);
        if removed {
            events::emit(&self.inner.bus, HostEvent::SharedFilesChanged);
        }
        removed
    }

    pub fn clear_shared_files(&self) {
        self.inner.shared.clear();
        events::emit(&self.inner.bus, HostEvent::SharedFilesChanged);
    }

    pub fn set_auto_accept_uploads(&self, enabled: bool) {
        self.inner.uploads.set_auto_accept(enabled);
    }

    pub fn incoming_dir(&self) -> &std::path::Path {
        &self.inner.incoming_dir
    }
}

/// Full host-side view of the session (desktop UI only, contains local paths).
#[derive(Debug, Clone, Serialize)]
pub struct HostSnapshot {
    pub running: bool,
    pub session_id: Option<String>,
    pub host_name: String,
    pub pairing_expires_at_ms: Option<u64>,
    pub auto_accept_uploads: bool,
    pub incoming_dir: String,
    pub devices: Vec<DeviceView>,
    pub pending_devices: Vec<DeviceView>,
    pub shared_files: Vec<SharedFileHostView>,
    pub uploads: Vec<UploadView>,
    pub staged_bytes: u64,
}

/// Simple per-IP attempt limiter for the pairing endpoint.
#[derive(Debug)]
pub struct RateLimiter {
    max_attempts: u32,
    window: Duration,
    entries: Mutex<HashMap<IpAddr, Attempts>>,
}

#[derive(Debug)]
struct Attempts {
    started: Instant,
    count: u32,
}

impl RateLimiter {
    pub fn new(max_attempts: u32, window: Duration) -> Self {
        Self {
            max_attempts,
            window,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Record an attempt. Returns false when the caller is over the limit.
    pub fn check(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(|err| err.into_inner());
        // Keep the map from growing without bound on a busy LAN.
        if entries.len() > 256 {
            entries.retain(|_, attempts| now.duration_since(attempts.started) < self.window);
        }
        let entry = entries.entry(ip).or_insert(Attempts {
            started: now,
            count: 0,
        });
        if now.duration_since(entry.started) >= self.window {
            entry.started = now;
            entry.count = 0;
        }
        entry.count += 1;
        entry.count <= self.max_attempts
    }

    /// Forget a peer's failures (called after a successful pairing).
    pub fn reset(&self, ip: IpAddr) {
        let mut entries = self.entries.lock().unwrap_or_else(|err| err.into_inner());
        entries.remove(&ip);
    }

    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_allows_then_blocks() {
        let limiter = RateLimiter::new(3, Duration::from_secs(60));
        let ip: IpAddr = "192.168.1.50".parse().unwrap();
        assert!(limiter.check(ip));
        assert!(limiter.check(ip));
        assert!(limiter.check(ip));
        assert!(!limiter.check(ip));
        // Other peers are unaffected.
        assert!(limiter.check("192.168.1.51".parse().unwrap()));
        limiter.reset(ip);
        assert!(limiter.check(ip));
    }

    #[test]
    fn limiter_window_expires() {
        let limiter = RateLimiter::new(1, Duration::from_millis(20));
        let ip: IpAddr = "10.0.0.9".parse().unwrap();
        assert!(limiter.check(ip));
        assert!(!limiter.check(ip));
        std::thread::sleep(Duration::from_millis(40));
        assert!(limiter.check(ip));
    }
}
