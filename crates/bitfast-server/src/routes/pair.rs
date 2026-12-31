//! Pairing: a phone presents the short-lived code, the host approves it.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::extract::{ConnectInfo, Extension, Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bitfast_core::session::{DeviceState, PairOutcome};
use bitfast_core::tokens::now_ms;
use serde::{Deserialize, Serialize};

use crate::auth;
use crate::error::ApiError;
use crate::state::AppState;

/// Device tokens live as long as the session; 12 h is a backstop for a phone
/// that never comes back.
const COOKIE_MAX_AGE_SECS: u64 = 12 * 60 * 60;

#[derive(Debug, Deserialize)]
pub struct PairRequest {
    /// The 12-character code from the QR link (fragment) or typed by hand.
    pub code: String,
    /// Random per-browser key so a resume can be matched to its device.
    pub device_key: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub platform: String,
}

#[derive(Debug, Serialize)]
pub struct PairResponse {
    pub protocol: u32,
    pub request_id: String,
    pub device_id: String,
    pub state: DeviceState,
    pub approved: bool,
    pub host_name: String,
    pub auto_accept_uploads: bool,
    pub server_time_ms: u64,
}

/// `POST /api/v1/pair`
pub async fn create(
    State(state): State<AppState>,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    Json(body): Json<PairRequest>,
) -> Result<Response, ApiError> {
    let peer = connect_info
        .map(|ConnectInfo(addr)| addr.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));

    if body.code.trim().is_empty() {
        return Err(ApiError::bad_request("missing pairing code"));
    }
    if !state.inner.rate_limiter.check(peer) {
        return Err(ApiError::too_many_requests(
            "too many pairing attempts. Wait a minute, then scan the QR code again.",
        ));
    }

    let outcome = state.inner.session.request_device(
        &body.code,
        &body.device_key,
        &body.device_name,
        &body.platform,
    )?;
    state.inner.rate_limiter.reset(peer);

    Ok(pair_response(outcome))
}

/// `GET /api/v1/pair/:request_id` — poll while the host decides.
pub async fn status(
    State(state): State<AppState>,
    Path(request_id): Path<String>,
) -> Result<Response, ApiError> {
    let poll = state.inner.session.poll_request(&request_id)?;
    let mut response = Json(PairResponse {
        protocol: bitfast_core::PROTOCOL_VERSION,
        request_id: poll.request_id.clone(),
        device_id: poll.device_id.clone(),
        state: poll.state,
        approved: poll.state == DeviceState::Approved,
        host_name: state.inner.session.host_name(),
        auto_accept_uploads: state.inner.uploads.auto_accept(),
        server_time_ms: now_ms(),
    })
    .into_response();

    if poll.state == DeviceState::Approved {
        if let Some(token) = poll.token {
            if let Some(cookie) = auth::device_cookie(&token, COOKIE_MAX_AGE_SECS) {
                response.headers_mut().insert(header::SET_COOKIE, cookie);
            }
        }
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    }
    Ok(response)
}

/// `POST /api/v1/unpair` — forget this device on the phone side.
pub async fn unpair(
    State(state): State<AppState>,
    Extension(device): Extension<bitfast_core::session::DeviceAuth>,
) -> Response {
    // Revoking is the host's call: a phone can leave, but the host decides when
    // access is withdrawn. We only clear the local cookie.
    tracing::info!(device = %device.name, "device left the session");
    state.inner.session.prune_denied();

    let mut response = Json(serde_json::json!({ "ok": true })).into_response();
    if let Some(cookie) = auth::clear_device_cookie() {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

fn pair_response(outcome: PairOutcome) -> Response {
    let status = if outcome.state == DeviceState::Approved {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    let mut response = (
        status,
        Json(PairResponse {
            protocol: bitfast_core::PROTOCOL_VERSION,
            request_id: outcome.request_id,
            device_id: outcome.device_id,
            state: outcome.state,
            approved: outcome.state == DeviceState::Approved,
            host_name: outcome.host_name,
            auto_accept_uploads: outcome.auto_accept_uploads,
            server_time_ms: now_ms(),
        }),
    )
        .into_response();

    if let Some(token) = outcome.token {
        if let Some(cookie) = auth::device_cookie(&token, COOKIE_MAX_AGE_SECS) {
            response.headers_mut().insert(header::SET_COOKIE, cookie);
        }
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}
