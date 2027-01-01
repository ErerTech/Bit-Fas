//! Sharing session state: pairing codes, device approval and revocation.
//!
//! A session owns everything that is allowed to talk to the host. Stopping the
//! session drops the pairing code, every device token and every approval, so a
//! stopped host cannot be reached by a phone that was connected a second ago.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::events::{self, EventBus, HostEvent};
use crate::tokens::{self, Ticket};

/// Hard cap on devices per session, approved or not.
pub const MAX_DEVICES: usize = 32;
/// Cap on devices waiting for approval at the same time.
pub const MAX_PENDING_DEVICES: usize = 8;

/// Approval state of a paired device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    /// Waiting for the host to press "Approve".
    Pending,
    Approved,
    Denied,
    /// Was approved, access withdrawn by the host.
    Revoked,
}

impl DeviceState {
    pub fn as_str(self) -> &'static str {
        match self {
            DeviceState::Pending => "pending",
            DeviceState::Approved => "approved",
            DeviceState::Denied => "denied",
            DeviceState::Revoked => "revoked",
        }
    }
}

/// What the host UI sees about a device.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub state: DeviceState,
    pub can_upload: bool,
    pub can_download: bool,
    /// Id the phone polls with while waiting for approval.
    pub request_id: String,
    pub requested_at_ms: u64,
    pub approved_at_ms: Option<u64>,
}

/// Authenticated device attached to an incoming request.
#[derive(Debug, Clone)]
pub struct DeviceAuth {
    pub device_id: String,
    pub name: String,
    pub can_upload: bool,
    pub can_download: bool,
    /// Browser-side key, used to match a resumed upload to its original device.
    pub device_key: String,
}

/// Settings for a new session.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub host_name: String,
    /// How long a pairing code stays valid.
    pub pairing_ttl: Duration,
    /// Skip per-upload approval for approved devices.
    pub auto_accept_uploads: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            host_name: default_host_name(),
            pairing_ttl: Duration::from_secs(300),
            auto_accept_uploads: false,
        }
    }
}

/// Host name shown to phones. Kept boring on purpose: no machine name by
/// default, so a phone does not learn the laptop's identity beyond what the
/// user typed.
pub fn default_host_name() -> String {
    "Bit-Fast host".to_string()
}

/// Result of starting a session.
#[derive(Debug, Clone, Serialize)]
pub struct SessionStarted {
    pub session_id: String,
    pub pairing_code: String,
    pub pairing_expires_at_ms: u64,
    pub pairing_expires_in_secs: u64,
}

/// Result of a pairing attempt.
#[derive(Debug, Clone, Serialize)]
pub struct PairOutcome {
    pub request_id: String,
    pub device_id: String,
    pub state: DeviceState,
    /// Present only when the device is already approved (token re-issued).
    pub token: Option<String>,
    pub host_name: String,
    pub auto_accept_uploads: bool,
}

/// Result of polling a pairing request.
#[derive(Debug, Clone, Serialize)]
pub struct RequestPoll {
    pub request_id: String,
    pub device_id: String,
    pub state: DeviceState,
    pub name: String,
    pub can_upload: bool,
    pub can_download: bool,
    /// Present once approved, so a reloaded page can pick the cookie back up.
    pub token: Option<String>,
}

#[derive(Debug)]
struct DeviceRecord {
    view: DeviceView,
    device_key: String,
    /// Raw session token. Kept in memory only; the database never sees it.
    token: Option<String>,
}

#[derive(Debug)]
struct RunningSession {
    id: String,
    started_at: SystemTime,
    pairing: Ticket,
    host_name: String,
    auto_accept_uploads: bool,
    devices: HashMap<String, DeviceRecord>,
    /// token fingerprint -> device id
    tokens: HashMap<String, String>,
    /// client device key -> device id
    by_key: HashMap<String, String>,
    /// request id -> device id
    by_request: HashMap<String, String>,
}

impl RunningSession {
    fn device(&self, device_id: &str) -> Result<&DeviceRecord> {
        self.devices
            .get(device_id)
            .ok_or(CoreError::DeviceNotApproved)
    }

    fn device_mut(&mut self, device_id: &str) -> Result<&mut DeviceRecord> {
        self.devices
            .get_mut(device_id)
            .ok_or(CoreError::DeviceNotApproved)
    }
}

/// Owns the current session (at most one at a time).
pub struct SessionManager {
    inner: Mutex<Option<RunningSession>>,
    bus: EventBus,
}

impl SessionManager {
    pub fn new(bus: EventBus) -> Self {
        Self {
            inner: Mutex::new(None),
            bus,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<RunningSession>> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Start a session. Fails if one is already running.
    pub fn start(&self, config: SessionConfig) -> Result<SessionStarted> {
        let mut guard = self.lock();
        if guard.is_some() {
            return Err(CoreError::BadRequest(
                "a sharing session is already running".to_string(),
            ));
        }
        let pairing = Ticket::pairing(config.pairing_ttl);
        let session = RunningSession {
            id: tokens::generate_id("session"),
            started_at: SystemTime::now(),
            pairing,
            host_name: config.host_name,
            auto_accept_uploads: config.auto_accept_uploads,
            devices: HashMap::new(),
            tokens: HashMap::new(),
            by_key: HashMap::new(),
            by_request: HashMap::new(),
        };
        let started = SessionStarted {
            session_id: session.id.clone(),
            pairing_code: session.pairing.token().to_string(),
            pairing_expires_at_ms: tokens::to_ms(session.pairing.expires_at()),
            pairing_expires_in_secs: session.pairing.remaining().as_secs(),
        };
        *guard = Some(session);
        drop(guard);

        events::emit(
            &self.bus,
            HostEvent::SessionStarted {
                session_id: started.session_id.clone(),
                started_at_ms: tokens::now_ms(),
            },
        );
        Ok(started)
    }

    /// Stop the session: every code, token and approval becomes invalid.
    pub fn stop(&self) -> Option<String> {
        let mut guard = self.lock();
        let session = guard.take()?;
        let session_id = session.id.clone();
        drop(guard);

        events::emit(
            &self.bus,
            HostEvent::SessionStopped {
                session_id: session_id.clone(),
            },
        );
        Some(session_id)
    }

    pub fn is_running(&self) -> bool {
        self.lock().is_some()
    }

    pub fn session_id(&self) -> Option<String> {
        self.lock().as_ref().map(|session| session.id.clone())
    }

    pub fn host_name(&self) -> String {
        match self.lock().as_ref() {
            Some(session) => session.host_name.clone(),
            None => default_host_name(),
        }
    }

    pub fn auto_accept_uploads(&self) -> bool {
        self.lock()
            .as_ref()
            .map(|session| session.auto_accept_uploads)
            .unwrap_or(false)
    }

    pub fn started_at(&self) -> Option<SystemTime> {
        self.lock().as_ref().map(|session| session.started_at)
    }

    /// Current pairing code, if the session is running.
    pub fn pairing_code(&self) -> Option<String> {
        self.lock()
            .as_ref()
            .map(|session| session.pairing.token().to_string())
    }

    pub fn pairing_expires_at_ms(&self) -> Option<u64> {
        self.lock()
            .as_ref()
            .map(|session| tokens::to_ms(session.pairing.expires_at()))
    }

    pub fn pairing_expired(&self) -> bool {
        match self.lock().as_ref() {
            Some(session) => session.pairing.is_expired(),
            None => true,
        }
    }

    /// Replace the pairing code, invalidating the old one immediately.
    pub fn refresh_pairing_code(&self, ttl: Duration) -> Result<SessionStarted> {
        let mut guard = self.lock();
        let session = guard.as_mut().ok_or(CoreError::SessionStopped)?;
        session.pairing = Ticket::pairing(ttl);
        let refreshed = SessionStarted {
            session_id: session.id.clone(),
            pairing_code: session.pairing.token().to_string(),
            pairing_expires_at_ms: tokens::to_ms(session.pairing.expires_at()),
            pairing_expires_in_secs: session.pairing.remaining().as_secs(),
        };
        drop(guard);

        events::emit(
            &self.bus,
            HostEvent::PairingCodeChanged {
                expires_at_ms: refreshed.pairing_expires_at_ms,
                expired: false,
            },
        );
        Ok(refreshed)
    }

    /// A phone presents a pairing code and asks to be let in.
    pub fn request_device(
        &self,
        pairing_code: &str,
        device_key: &str,
        device_name: &str,
        platform: &str,
    ) -> Result<PairOutcome> {
        let mut guard = self.lock();
        let session = guard.as_mut().ok_or(CoreError::SessionStopped)?;

        match session.pairing.verify(pairing_code) {
            Ok(()) => {}
            Err(true) => {
                let expired_at_ms = tokens::to_ms(session.pairing.expires_at());
                drop(guard);
                events::emit(
                    &self.bus,
                    HostEvent::PairingCodeChanged {
                        expires_at_ms: expired_at_ms,
                        expired: true,
                    },
                );
                return Err(CoreError::PairingExpired);
            }
            Err(false) => return Err(CoreError::PairingInvalid),
        }

        let device_key = normalize_key(device_key);
        if device_key.is_empty() {
            return Err(CoreError::BadRequest(
                "missing device key; refresh the page".to_string(),
            ));
        }

        // A device that already holds a valid approval in this session gets a
        // fresh token instead of a second approval prompt.
        if let Some(device_id) = session.by_key.get(&device_key).cloned() {
            let state = session.device(&device_id)?.view.state;
            match state {
                DeviceState::Approved => {
                    let token = rotate_token(session, &device_id)?;
                    let record = session.device(&device_id)?;
                    return Ok(PairOutcome {
                        request_id: record.view.request_id.clone(),
                        device_id: device_id.clone(),
                        state,
                        token: Some(token),
                        host_name: session.host_name.clone(),
                        auto_accept_uploads: session.auto_accept_uploads,
                    });
                }
                DeviceState::Denied | DeviceState::Revoked => {
                    return Err(CoreError::DeviceDenied);
                }
                DeviceState::Pending => {
                    let record = session.device(&device_id)?;
                    return Ok(PairOutcome {
                        request_id: record.view.request_id.clone(),
                        device_id: device_id.clone(),
                        state,
                        token: None,
                        host_name: session.host_name.clone(),
                        auto_accept_uploads: session.auto_accept_uploads,
                    });
                }
            }
        }

        let pending = session
            .devices
            .values()
            .filter(|record| record.view.state == DeviceState::Pending)
            .count();
        if pending >= MAX_PENDING_DEVICES {
            return Err(CoreError::TooManyDevices);
        }
        if session.devices.len() >= MAX_DEVICES {
            return Err(CoreError::TooManyDevices);
        }

        let device_id = tokens::generate_id("dev");
        let request_id = tokens::generate_id("req");
        let view = DeviceView {
            id: device_id.clone(),
            name: clean_device_name(device_name),
            platform: clean_platform(platform),
            state: DeviceState::Pending,
            can_upload: true,
            can_download: true,
            request_id: request_id.clone(),
            requested_at_ms: tokens::now_ms(),
            approved_at_ms: None,
        };
        session.devices.insert(
            device_id.clone(),
            DeviceRecord {
                view: view.clone(),
                device_key: device_key.clone(),
                token: None,
            },
        );
        session.by_key.insert(device_key, device_id.clone());
        session
            .by_request
            .insert(request_id.clone(), device_id.clone());
        let host_name = session.host_name.clone();
        let auto_accept_uploads = session.auto_accept_uploads;
        drop(guard);

        events::emit(
            &self.bus,
            HostEvent::DeviceRequested {
                device_id: device_id.clone(),
                request_id: request_id.clone(),
                name: view.name.clone(),
                platform: view.platform.clone(),
            },
        );

        Ok(PairOutcome {
            request_id,
            device_id,
            state: DeviceState::Pending,
            token: None,
            host_name,
            auto_accept_uploads,
        })
    }

    /// Poll the state of a pending pairing request.
    pub fn poll_request(&self, request_id: &str) -> Result<RequestPoll> {
        let guard = self.lock();
        let session = guard.as_ref().ok_or(CoreError::SessionStopped)?;
        let device_id = session
            .by_request
            .get(request_id)
            .cloned()
            .ok_or(CoreError::PairingInvalid)?;
        let record = session.device(&device_id)?;
        Ok(RequestPoll {
            request_id: request_id.to_string(),
            device_id,
            state: record.view.state,
            name: record.view.name.clone(),
            can_upload: record.view.can_upload,
            can_download: record.view.can_download,
            token: match record.view.state {
                DeviceState::Approved => record.token.clone(),
                _ => None,
            },
        })
    }

    /// Approve a waiting device. Returns the view and the raw device token.
    pub fn approve(
        &self,
        device_id: &str,
        can_upload: bool,
        can_download: bool,
    ) -> Result<(DeviceView, String)> {
        let mut guard = self.lock();
        let session = guard.as_mut().ok_or(CoreError::SessionStopped)?;
        {
            let record = session.device(device_id)?;
            if record.view.state == DeviceState::Revoked {
                return Err(CoreError::DeviceDenied);
            }
        }
        let token = rotate_token(session, device_id)?;
        let record = session.device_mut(device_id)?;
        record.view.state = DeviceState::Approved;
        record.view.can_upload = can_upload;
        record.view.can_download = can_download;
        record.view.approved_at_ms = Some(tokens::now_ms());
        let view = record.view.clone();
        drop(guard);

        events::emit(
            &self.bus,
            HostEvent::DeviceApproved {
                device_id: view.id.clone(),
                name: view.name.clone(),
                can_upload,
                can_download,
            },
        );
        Ok((view, token))
    }

    /// Deny a waiting device.
    pub fn deny(&self, device_id: &str) -> Result<DeviceView> {
        let mut guard = self.lock();
        let session = guard.as_mut().ok_or(CoreError::SessionStopped)?;
        let (view, fingerprint) = {
            let record = session.device_mut(device_id)?;
            let fingerprint = record
                .token
                .take()
                .map(|token| tokens::token_fingerprint(&token));
            record.view.state = DeviceState::Denied;
            (record.view.clone(), fingerprint)
        };
        if let Some(fingerprint) = fingerprint {
            session.tokens.remove(&fingerprint);
        }
        drop(guard);

        events::emit(
            &self.bus,
            HostEvent::DeviceDenied {
                device_id: view.id.clone(),
                name: view.name.clone(),
            },
        );
        Ok(view)
    }

    /// Withdraw access from an approved device, killing its token immediately.
    pub fn revoke(&self, device_id: &str) -> Result<DeviceView> {
        let mut guard = self.lock();
        let session = guard.as_mut().ok_or(CoreError::SessionStopped)?;
        let (view, fingerprint) = {
            let record = session.device_mut(device_id)?;
            let fingerprint = record
                .token
                .take()
                .map(|token| tokens::token_fingerprint(&token));
            record.view.state = DeviceState::Revoked;
            record.view.can_upload = false;
            record.view.can_download = false;
            (record.view.clone(), fingerprint)
        };
        if let Some(fingerprint) = fingerprint {
            session.tokens.remove(&fingerprint);
        }
        drop(guard);

        events::emit(
            &self.bus,
            HostEvent::DeviceRevoked {
                device_id: view.id.clone(),
                name: view.name.clone(),
            },
        );
        Ok(view)
    }

    /// Update the permission flags of an approved device.
    pub fn set_permissions(
        &self,
        device_id: &str,
        can_upload: bool,
        can_download: bool,
    ) -> Result<DeviceView> {
        let mut guard = self.lock();
        let session = guard.as_mut().ok_or(CoreError::SessionStopped)?;
        let record = session.device_mut(device_id)?;
        if record.view.state == DeviceState::Approved {
            record.view.can_upload = can_upload;
            record.view.can_download = can_download;
        }
        Ok(record.view.clone())
    }

    /// Resolve an incoming bearer token / cookie value to a device.
    pub fn device_by_token(&self, raw_token: &str) -> Option<DeviceAuth> {
        if raw_token.is_empty() {
            return None;
        }
        let fingerprint = tokens::token_fingerprint(raw_token);
        let guard = self.lock();
        let session = guard.as_ref()?;
        let device_id = session.tokens.get(&fingerprint)?;
        let record = session.devices.get(device_id)?;
        if record.view.state != DeviceState::Approved {
            return None;
        }
        Some(DeviceAuth {
            device_id: record.view.id.clone(),
            name: record.view.name.clone(),
            can_upload: record.view.can_upload,
            can_download: record.view.can_download,
            device_key: record.device_key.clone(),
        })
    }

    pub fn devices(&self) -> Vec<DeviceView> {
        let guard = self.lock();
        let Some(session) = guard.as_ref() else {
            return Vec::new();
        };
        let mut devices: Vec<DeviceView> = session
            .devices
            .values()
            .map(|record| record.view.clone())
            .collect();
        devices.sort_by_key(|view| view.requested_at_ms);
        devices
    }

    pub fn pending_devices(&self) -> Vec<DeviceView> {
        self.devices()
            .into_iter()
            .filter(|view| view.state == DeviceState::Pending)
            .collect()
    }

    pub fn approved_count(&self) -> usize {
        self.devices()
            .into_iter()
            .filter(|view| view.state == DeviceState::Approved)
            .count()
    }

    /// Drop expired pending requests so the host UI does not keep stale rows.
    pub fn prune_denied(&self) {
        let mut guard = self.lock();
        if let Some(session) = guard.as_mut() {
            let stale: Vec<String> = session
                .devices
                .values()
                .filter(|record| {
                    matches!(
                        record.view.state,
                        DeviceState::Denied | DeviceState::Revoked
                    ) && tokens::now_ms().saturating_sub(record.view.requested_at_ms) > 600_000
                })
                .map(|record| record.view.id.clone())
                .collect();
            for device_id in stale {
                if let Some(record) = session.devices.remove(&device_id) {
                    session.by_key.remove(&record.device_key);
                    session.by_request.remove(&record.view.request_id);
                }
            }
        }
    }
}

/// Set the device's token, invalidating any previous one.
fn rotate_token(session: &mut RunningSession, device_id: &str) -> Result<String> {
    let token = tokens::generate_device_token();
    let fingerprint = tokens::token_fingerprint(&token);
    let previous = {
        let record = session.device_mut(device_id)?;
        record
            .token
            .replace(token.clone())
            .map(|old| tokens::token_fingerprint(&old))
    };
    if let Some(previous) = previous {
        session.tokens.remove(&previous);
    }
    session.tokens.insert(fingerprint, device_id.to_string());
    Ok(token)
}

fn normalize_key(key: &str) -> String {
    let trimmed = key.trim();
    // Device keys come from the browser (localStorage) and must look like an
    // opaque id: hex/letters/dashes only, bounded length.
    if trimmed.len() < 8 || trimmed.len() > 128 {
        return String::new();
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return String::new();
    }
    trimmed.to_string()
}

fn clean_device_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        "This device".to_string()
    } else {
        cleaned
    }
}

fn clean_platform(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '<' && *c != '>')
        .take(48)
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> SessionManager {
        SessionManager::new(events::new_bus())
    }

    fn start(manager: &SessionManager, ttl_secs: u64) -> SessionStarted {
        manager
            .start(SessionConfig {
                pairing_ttl: Duration::from_secs(ttl_secs),
                ..Default::default()
            })
            .unwrap()
    }

    #[test]
    fn pairing_requires_a_valid_code() {
        let manager = manager();
        let started = start(&manager, 60);
        let wrong = manager.request_device("WRONG-CODE-XX", "device-key-1234", "Pixel", "android");
        assert!(matches!(wrong, Err(CoreError::PairingInvalid)));

        let ok = manager
            .request_device(&started.pairing_code, "device-key-1234", "Pixel", "android")
            .unwrap();
        assert_eq!(ok.state, DeviceState::Pending);
        assert!(ok.token.is_none());
    }

    #[test]
    fn expired_code_cannot_pair() {
        let manager = manager();
        let started = start(&manager, 0);
        std::thread::sleep(Duration::from_millis(5));
        let outcome =
            manager.request_device(&started.pairing_code, "device-key-1234", "Pixel", "android");
        assert!(matches!(outcome, Err(CoreError::PairingExpired)));
        assert!(manager.pairing_expired());
    }

    #[test]
    fn pending_device_gets_no_access() {
        let manager = manager();
        let started = start(&manager, 60);
        let pair = manager
            .request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android")
            .unwrap();
        assert!(manager.device_by_token("any-token").is_none());
        assert_eq!(manager.approved_count(), 0);
        assert_eq!(manager.pending_devices().len(), 1);
        assert_eq!(
            manager.poll_request(&pair.request_id).unwrap().state,
            DeviceState::Pending
        );
    }

    #[test]
    fn approval_issues_a_working_token() {
        let manager = manager();
        let started = start(&manager, 60);
        let pair = manager
            .request_device(
                &started.pairing_code,
                "device-key-abcd",
                "Pixel 8",
                "android",
            )
            .unwrap();
        let (view, token) = manager.approve(&pair.device_id, true, false).unwrap();
        assert_eq!(view.state, DeviceState::Approved);
        assert!(view.approved_at_ms.is_some());

        let auth = manager.device_by_token(&token).unwrap();
        assert_eq!(auth.device_id, pair.device_id);
        assert!(auth.can_upload);
        assert!(!auth.can_download);

        let polled = manager.poll_request(&pair.request_id).unwrap();
        assert_eq!(polled.state, DeviceState::Approved);
        assert_eq!(polled.token.as_deref(), Some(token.as_str()));
    }

    #[test]
    fn revocation_kills_the_token() {
        let manager = manager();
        let started = start(&manager, 60);
        let pair = manager
            .request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android")
            .unwrap();
        let (_, token) = manager.approve(&pair.device_id, true, true).unwrap();
        assert!(manager.device_by_token(&token).is_some());

        manager.revoke(&pair.device_id).unwrap();
        assert!(manager.device_by_token(&token).is_none());
        // A revoked device cannot pair again in this session.
        let retry =
            manager.request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android");
        assert!(matches!(retry, Err(CoreError::DeviceDenied)));
    }

    #[test]
    fn denial_blocks_the_device() {
        let manager = manager();
        let started = start(&manager, 60);
        let pair = manager
            .request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android")
            .unwrap();
        manager.deny(&pair.device_id).unwrap();
        assert_eq!(
            manager.poll_request(&pair.request_id).unwrap().state,
            DeviceState::Denied
        );
        let retry =
            manager.request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android");
        assert!(matches!(retry, Err(CoreError::DeviceDenied)));
    }

    #[test]
    fn stopping_invalidates_everything() {
        let manager = manager();
        let started = start(&manager, 60);
        let pair = manager
            .request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android")
            .unwrap();
        let (_, token) = manager.approve(&pair.device_id, true, true).unwrap();

        let stopped = manager.stop();
        assert_eq!(stopped.as_deref(), Some(started.session_id.as_str()));
        assert!(!manager.is_running());
        assert!(manager.device_by_token(&token).is_none());
        assert!(manager.pairing_code().is_none());
        assert!(manager.poll_request(&pair.request_id).is_err());
        assert!(manager.devices().is_empty());
    }

    #[test]
    fn refreshing_the_code_invalidates_the_old_one() {
        let manager = manager();
        let first = start(&manager, 60);
        let second = manager
            .refresh_pairing_code(Duration::from_secs(60))
            .unwrap();
        assert_ne!(first.pairing_code, second.pairing_code);
        let old =
            manager.request_device(&first.pairing_code, "device-key-abcd", "Pixel", "android");
        assert!(matches!(old, Err(CoreError::PairingInvalid)));
        assert!(manager
            .request_device(&second.pairing_code, "device-key-abcd", "Pixel", "android")
            .is_ok());
    }

    #[test]
    fn an_approved_device_receives_a_rotated_token_on_repair() {
        let manager = manager();
        let started = start(&manager, 60);
        let pair = manager
            .request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android")
            .unwrap();
        let (_, first_token) = manager.approve(&pair.device_id, true, true).unwrap();

        let again = manager
            .request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android")
            .unwrap();
        assert_eq!(again.state, DeviceState::Approved);
        let second_token = again.token.unwrap();
        assert_ne!(first_token, second_token);
        // The superseded token stops working; the new one works.
        assert!(manager.device_by_token(&first_token).is_none());
        assert!(manager.device_by_token(&second_token).is_some());
    }

    #[test]
    fn sessions_are_single_instance() {
        let manager = manager();
        start(&manager, 60);
        let second = manager.start(SessionConfig::default());
        assert!(second.is_err());
    }

    #[test]
    fn device_keys_are_validated() {
        let manager = manager();
        let started = start(&manager, 60);
        assert!(manager
            .request_device(&started.pairing_code, "short", "Pixel", "android")
            .is_err());
        assert!(manager
            .request_device(
                &started.pairing_code,
                "bad key with spaces",
                "Pixel",
                "android"
            )
            .is_err());
    }

    #[test]
    fn device_names_are_cleaned() {
        let manager = manager();
        let started = start(&manager, 60);
        let pair = manager
            .request_device(&started.pairing_code, "device-key-abcd", "  ", "  ")
            .unwrap();
        let view = manager
            .devices()
            .into_iter()
            .find(|view| view.id == pair.device_id)
            .unwrap();
        assert_eq!(view.name, "This device");
        assert_eq!(view.platform, "unknown");
    }

    #[test]
    fn pending_queue_is_bounded() {
        let manager = manager();
        let started = start(&manager, 60);
        for index in 0..MAX_PENDING_DEVICES {
            manager
                .request_device(
                    &started.pairing_code,
                    &format!("device-key-{index:04}"),
                    "Phone",
                    "android",
                )
                .unwrap();
        }
        let overflow = manager.request_device(
            &started.pairing_code,
            "device-key-overflow",
            "Phone",
            "android",
        );
        assert!(matches!(overflow, Err(CoreError::TooManyDevices)));
    }

    #[test]
    fn tokens_are_not_stored_in_plaintext_in_views() {
        let manager = manager();
        let started = start(&manager, 60);
        let pair = manager
            .request_device(&started.pairing_code, "device-key-abcd", "Pixel", "android")
            .unwrap();
        let (_, token) = manager.approve(&pair.device_id, true, true).unwrap();
        let json = serde_json::to_string(&manager.devices()).unwrap();
        assert!(!json.contains(&token));
        assert!(!json.contains(&started.pairing_code));
    }
}
