//! HTTP error type with stable, log-safe codes.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use bitfast_core::CoreError;
use serde::Serialize;

/// An API error rendered as `{"error": {"code": ..., "message": ...}}`.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "not_paired", message)
    }

    pub fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, code, message)
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message)
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    pub fn payload_too_large(message: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", message)
    }

    pub fn range_not_satisfiable() -> Self {
        Self::new(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "range_not_satisfiable",
            "the requested byte range is outside this file",
        )
    }

    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "too_many_attempts", message)
    }

    pub fn session_stopped() -> Self {
        Self::new(
            StatusCode::GONE,
            "session_stopped",
            "the host stopped sharing. Ask the host to start a new session and scan the new QR code.",
        )
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorBody {
            error: ErrorDetail {
                code: self.code,
                message: self.message,
            },
        };
        (self.status, Json(body)).into_response()
    }
}

impl From<CoreError> for ApiError {
    fn from(err: CoreError) -> Self {
        let message = err.public_message();
        let code = err.code();
        match err {
            CoreError::Io(_) | CoreError::Db(_) => {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, code, message)
            }
            CoreError::InvalidName(_) | CoreError::PathTraversal => {
                ApiError::new(StatusCode::BAD_REQUEST, code, message)
            }
            CoreError::UnknownFile => {
                ApiError::not_found("unknown_file", "that file is no longer shared by the host")
            }
            CoreError::UnknownUpload => ApiError::not_found(
                "unknown_upload",
                "that upload is unknown to the host (it may have been cancelled)",
            ),
            CoreError::SessionStopped => ApiError::session_stopped(),
            CoreError::PairingExpired => ApiError::forbidden(
                "pairing_expired",
                "the pairing code expired. Ask the host for a new QR code.",
            ),
            CoreError::PairingInvalid => {
                ApiError::forbidden("pairing_invalid", "that pairing code is not valid")
            }
            CoreError::TooManyAttempts => ApiError::too_many_requests(
                "too many pairing attempts, wait a minute and try again",
            ),
            CoreError::TooManyDevices => {
                ApiError::too_many_requests("too many devices are waiting for approval on the host")
            }
            CoreError::DeviceNotApproved => ApiError::unauthorized(
                "this device is not approved yet. Wait for the host to approve it.",
            ),
            CoreError::DeviceDenied => ApiError::forbidden(
                "device_denied",
                "the host refused this device. Ask the host for a new QR code.",
            ),
            CoreError::ChunkOutOfRange { index, total } => ApiError::bad_request(format!(
                "chunk {index} does not exist (upload has {total} chunks)"
            )),
            CoreError::ChunkLengthMismatch {
                index,
                expected,
                actual,
            } => ApiError::bad_request(format!(
                "chunk {index} must be exactly {expected} bytes, got {actual}"
            )),
            CoreError::ChunksMissing { missing } => ApiError::conflict(
                "chunks_missing",
                format!("{missing} chunk(s) are still missing"),
            ),
            CoreError::SizeMismatch { expected, actual } => ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "size_mismatch",
                format!("expected {expected} bytes on disk, found {actual}"),
            ),
            CoreError::ChecksumMismatch { expected, actual } => ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "checksum_mismatch",
                format!("BLAKE3 mismatch: expected {expected}, computed {actual}"),
            ),
            CoreError::UploadState(state) => ApiError::conflict(
                "upload_state",
                format!("this upload is '{state}' and cannot be changed"),
            ),
            CoreError::UploadTooLarge { size, limit } => ApiError::payload_too_large(format!(
                "this file is {size} bytes; the host accepts at most {limit} bytes"
            )),
            CoreError::BadRequest(message) => ApiError::bad_request(message),
            CoreError::Other(message) => {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "error", message)
            }
        }
    }
}
