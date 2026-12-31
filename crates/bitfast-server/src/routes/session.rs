//! Session description for the phone client.

use axum::extract::{Extension, State};
use axum::Json;
use bitfast_core::session::DeviceAuth;
use bitfast_core::tokens::now_ms;
use serde::Serialize;

use crate::error::ApiError;
use crate::state::AppState;

/// How the phone is talking to the host, and what that means for privacy.
#[derive(Debug, Serialize)]
pub struct TransportInfo {
    /// Always `"http"` in this release.
    pub mode: &'static str,
    /// HTTP on a LAN is not encrypted; say so instead of pretending.
    pub encrypted: bool,
    pub warning: &'static str,
}

#[derive(Debug, Serialize)]
pub struct DeviceInfo {
    pub name: String,
    pub can_upload: bool,
    pub can_download: bool,
}

#[derive(Debug, Serialize)]
pub struct SessionDescription {
    pub protocol: u32,
    pub app_version: &'static str,
    pub host_name: String,
    pub session_id: Option<String>,
    pub device: DeviceInfo,
    pub transport: TransportInfo,
    pub chunk_size: u64,
    pub max_upload_bytes: u64,
    pub auto_accept_uploads: bool,
    pub server_time_ms: u64,
}

const HTTP_WARNING: &str = "This page is served over plain HTTP on your local network. \
Traffic is not encrypted. Use it only on a network you trust, and avoid sensitive files \
on public or shared Wi-Fi.";

pub async fn describe(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
) -> Result<Json<SessionDescription>, ApiError> {
    if !state.inner.session.is_running() {
        return Err(ApiError::session_stopped());
    }
    Ok(Json(SessionDescription {
        protocol: bitfast_core::PROTOCOL_VERSION,
        app_version: env!("CARGO_PKG_VERSION"),
        host_name: state.inner.session.host_name(),
        session_id: state.inner.session.session_id(),
        device: DeviceInfo {
            name: device.name,
            can_upload: device.can_upload,
            can_download: device.can_download,
        },
        transport: TransportInfo {
            mode: "http",
            encrypted: false,
            warning: HTTP_WARNING,
        },
        chunk_size: state.inner.uploads.chunk_size(),
        max_upload_bytes: bitfast_core::MAX_UPLOAD_BYTES,
        auto_accept_uploads: state.inner.uploads.auto_accept(),
        server_time_ms: now_ms(),
    }))
}
