//! Tauri commands: the only surface the desktop UI can call.
//!
//! Every command takes ids, paths or settings and returns small JSON values.
//! No command accepts or returns file contents, and no command lets the UI ask
//! the server for an arbitrary path.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use bitfast_core::shared::SharedFileHostView;
use bitfast_server::net::LanAddress;
use bitfast_server::{paths, HostSnapshot, ServerConfig, SessionInfo};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::bridge;
use crate::host::HostState;

/// Session start parameters from the setup screen.
#[derive(Debug, Deserialize)]
pub struct StartRequest {
    pub bind_ip: String,
    pub port: u16,
    pub host_name: String,
    /// Folder for received files; `null` uses the default `~/Bit-Fast/Incoming`.
    pub incoming_dir: Option<String>,
    pub auto_accept_uploads: bool,
    /// Serve the session over TLS 1.3 for the native mobile app. Browser
    /// clients cannot pin a self-signed certificate, so they get a separate
    /// plain-HTTP session instead.
    #[serde(default)]
    pub native_tls: bool,
}

#[derive(Debug, Serialize)]
pub struct DefaultPaths {
    pub incoming_dir: String,
    pub db_path: String,
}

#[derive(Debug, Serialize)]
pub struct ShareReport {
    pub shared: Vec<SharedFileHostView>,
    pub errors: Vec<String>,
}

#[tauri::command]
pub fn list_network_addresses() -> Vec<LanAddress> {
    bitfast_server::list_lan_addresses()
}

#[tauri::command]
pub fn default_paths() -> DefaultPaths {
    DefaultPaths {
        incoming_dir: paths::default_incoming_dir().display().to_string(),
        db_path: paths::default_db_path().display().to_string(),
    }
}

#[tauri::command]
pub async fn start_session(
    app: AppHandle,
    state: State<'_, HostState>,
    request: StartRequest,
) -> Result<SessionInfo, String> {
    if state.server.lock().await.is_some() {
        return Err("A sharing session is already running.".to_string());
    }

    let ip: IpAddr = request
        .bind_ip
        .parse()
        .map_err(|_| "That is not a valid IPv4 address.".to_string())?;
    if ip.is_unspecified() {
        // Binding 0.0.0.0 would listen on every interface, including any public
        // one. The user must pick the private LAN address explicitly.
        return Err("Choose the specific local network address to share on.".to_string());
    }

    let incoming_dir = match request.incoming_dir.as_deref().map(str::trim) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => paths::default_incoming_dir(),
    };

    let mut config = ServerConfig::new(ip, incoming_dir, paths::default_db_path());
    config.port = request.port;
    config.auto_accept_uploads = request.auto_accept_uploads;
    config.transport = if request.native_tls {
        bitfast_server::server::TransportMode::Native
    } else {
        bitfast_server::server::TransportMode::Browser
    };
    if !request.host_name.trim().is_empty() {
        config.host_name = request.host_name.trim().chars().take(48).collect();
    }

    let server = bitfast_server::start_session(config)
        .await
        .map_err(|err| err.to_string())?;
    let app_state = server.state().clone();
    let info = server.info();

    *state.server.lock().await = Some(server);
    bridge::forward_events(app, app_state);

    Ok(info)
}

#[tauri::command]
pub async fn stop_session(state: State<'_, HostState>) -> Result<(), String> {
    let taken = state.server.lock().await.take();
    if let Some(server) = taken {
        server.stop().await;
    }
    Ok(())
}

#[tauri::command]
pub async fn session_info(state: State<'_, HostState>) -> Result<Option<SessionInfo>, String> {
    let guard = state.server.lock().await;
    Ok(guard.as_ref().map(|server| server.info()))
}

#[tauri::command]
pub async fn host_snapshot(state: State<'_, HostState>) -> Result<HostSnapshot, String> {
    let guard = state.server.lock().await;
    match guard.as_ref() {
        Some(server) => Ok(server.state().snapshot()),
        None => Ok(HostSnapshot {
            running: false,
            session_id: None,
            host_name: "Bit-Fast host".to_string(),
            pairing_expires_at_ms: None,
            auto_accept_uploads: false,
            incoming_dir: paths::default_incoming_dir().display().to_string(),
            devices: Vec::new(),
            pending_devices: Vec::new(),
            shared_files: Vec::new(),
            uploads: Vec::new(),
            staged_bytes: 0,
        }),
    }
}

#[tauri::command]
pub async fn refresh_pairing_code(state: State<'_, HostState>) -> Result<SessionInfo, String> {
    let guard = state.server.lock().await;
    let server = guard
        .as_ref()
        .ok_or_else(|| "Start a sharing session first.".to_string())?;
    server.refresh_pairing_code().map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn share_files(
    state: State<'_, HostState>,
    paths: Vec<String>,
) -> Result<ShareReport, String> {
    let app_state = state.require().await?;
    let mut shared = Vec::new();
    let mut errors = Vec::new();
    for path in paths {
        match app_state.add_shared_file(Path::new(&path)) {
            Ok(file) => shared.push(file),
            Err(err) => errors.push(format!("{path}: {err}")),
        }
    }
    Ok(ShareReport { shared, errors })
}

#[tauri::command]
pub async fn remove_shared_file(state: State<'_, HostState>, id: String) -> Result<(), String> {
    let app_state = state.require().await?;
    if app_state.remove_shared_file(&id) {
        Ok(())
    } else {
        Err("That file is no longer shared.".to_string())
    }
}

#[tauri::command]
pub async fn approve_device(
    state: State<'_, HostState>,
    id: String,
    can_upload: bool,
    can_download: bool,
) -> Result<(), String> {
    let app_state = state.require().await?;
    app_state
        .approve_device(&id, can_upload, can_download)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn deny_device(state: State<'_, HostState>, id: String) -> Result<(), String> {
    let app_state = state.require().await?;
    app_state
        .deny_device(&id)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn revoke_device(state: State<'_, HostState>, id: String) -> Result<(), String> {
    let app_state = state.require().await?;
    app_state
        .revoke_device(&id)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn set_device_permissions(
    state: State<'_, HostState>,
    id: String,
    can_upload: bool,
    can_download: bool,
) -> Result<(), String> {
    let app_state = state.require().await?;
    app_state
        .set_device_permissions(&id, can_upload, can_download)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn approve_upload(state: State<'_, HostState>, id: String) -> Result<(), String> {
    let app_state = state.require().await?;
    app_state
        .approve_upload(&id)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn decline_upload(state: State<'_, HostState>, id: String) -> Result<(), String> {
    let app_state = state.require().await?;
    app_state
        .decline_upload(&id)
        .await
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn cancel_upload(state: State<'_, HostState>, id: String) -> Result<(), String> {
    let app_state = state.require().await?;
    app_state
        .cancel_upload(&id)
        .await
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn set_auto_accept_uploads(
    state: State<'_, HostState>,
    enabled: bool,
) -> Result<(), String> {
    let app_state = state.require().await?;
    app_state.set_auto_accept_uploads(enabled);
    Ok(())
}

#[tauri::command]
pub async fn open_incoming_folder(state: State<'_, HostState>) -> Result<(), String> {
    let guard = state.server.lock().await;
    let dir = match guard.as_ref() {
        Some(server) => server.state().incoming_dir().to_path_buf(),
        None => paths::default_incoming_dir(),
    };
    drop(guard);
    open_path(&dir)
}

/// Reveal a folder in the platform file manager.
fn open_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        std::fs::create_dir_all(path)
            .map_err(|err| format!("could not create the folder: {err}"))?;
    }

    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        command
    };

    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer");
        command.arg(path);
        command
    };

    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };

    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("could not open the folder: {err}"))
}
