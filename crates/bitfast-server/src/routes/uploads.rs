//! Browser uploads: request approval, stream chunks, verify, finalize.

use axum::body::Body;
use axum::extract::{Extension, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use bitfast_core::session::DeviceAuth;
use bitfast_core::uploads::{UploadRequest, UploadView};
use bytes::Bytes;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct CreateRequest {
    /// Bare file name from the browser (`File.name`). Never a path.
    pub name: String,
    pub size_bytes: u64,
    /// Browser-generated key so a retry resumes instead of restarting.
    #[serde(default)]
    pub resume_key: Option<String>,
    /// Optional BLAKE3 hex digest the browser promises (scripted clients).
    #[serde(default)]
    pub checksum: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct UploadList {
    pub uploads: Vec<UploadView>,
}

#[derive(Debug, Deserialize, Default)]
pub struct CompleteRequest {
    #[serde(default)]
    pub checksum: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CompleteResponse {
    pub upload: UploadView,
    pub checksum: String,
    pub final_name: String,
    pub size_bytes: u64,
    pub duration_ms: u64,
    pub average_bytes_per_sec: f64,
}

/// `GET /api/v1/uploads` — this device's uploads, so a reload can resume.
pub async fn list(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
) -> Result<Json<UploadList>, ApiError> {
    let uploads = state
        .inner
        .uploads
        .list_for_device(&device.device_id)
        .map_err(ApiError::from)?;
    Ok(Json(UploadList { uploads }))
}

/// `POST /api/v1/uploads` — announce a file (or resume one).
pub async fn create(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
    Json(body): Json<CreateRequest>,
) -> Result<Json<UploadView>, ApiError> {
    if !device.can_upload {
        return Err(ApiError::forbidden(
            "upload_not_allowed",
            "the host did not allow this device to send files",
        ));
    }
    if let Some(checksum) = body.checksum.as_deref() {
        validate_checksum(Some(checksum))?;
    }

    let view = state
        .inner
        .uploads
        .request(UploadRequest {
            device_id: device.device_id.clone(),
            device_key: device.device_key.clone(),
            device_name: device.name.clone(),
            original_name: body.name,
            size_bytes: body.size_bytes,
            resume_key: body.resume_key,
            expected_checksum: body.checksum,
        })
        .await
        .map_err(ApiError::from)?;

    tracing::info!(
        upload = %view.id,
        size_bytes = view.size_bytes,
        status = view.status.as_str(),
        "upload announced"
    );
    Ok(Json(view))
}

/// `GET /api/v1/uploads/:upload_id`
pub async fn status(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
    Path(upload_id): Path<String>,
) -> Result<Json<UploadView>, ApiError> {
    let view = state
        .inner
        .uploads
        .view_for(&upload_id, &device.device_id)
        .map_err(ApiError::from)?;
    Ok(Json(view))
}

/// `PUT /api/v1/uploads/:upload_id/chunks/:index`
///
/// The body is read frame by frame into a buffer bounded by the *expected*
/// chunk length, so a client cannot make the host allocate more than one chunk
/// (8 MiB) per request.
pub async fn put_chunk(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
    Path((upload_id, index)): Path<(String, u32)>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<UploadView>, ApiError> {
    if !device.can_upload {
        return Err(ApiError::forbidden(
            "upload_not_allowed",
            "the host did not allow this device to send files",
        ));
    }
    let view = state
        .inner
        .uploads
        .view_for(&upload_id, &device.device_id)
        .map_err(ApiError::from)?;
    let expected = expected_chunk_len(&view, index)?;

    if let Some(declared) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if declared != expected {
            return Err(ApiError::bad_request(format!(
                "chunk {index} must be {expected} bytes, Content-Length says {declared}"
            )));
        }
    }

    let mut buffer: Vec<u8> = Vec::with_capacity(expected as usize);
    let mut stream = body.into_data_stream();
    while let Some(frame) = stream.next().await {
        let frame: Bytes = frame
            .map_err(|err| ApiError::bad_request(format!("could not read the chunk: {err}")))?;
        if buffer.len() as u64 + frame.len() as u64 > expected {
            return Err(ApiError::payload_too_large(format!(
                "chunk {index} is larger than the {expected} bytes the host expects"
            )));
        }
        buffer.extend_from_slice(&frame);
    }
    if buffer.len() as u64 != expected {
        return Err(ApiError::bad_request(format!(
            "chunk {index} must be {expected} bytes, received {}",
            buffer.len()
        )));
    }

    let updated = state
        .inner
        .uploads
        .write_chunk(&upload_id, &device.device_id, index, buffer)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(updated))
}

/// `POST /api/v1/uploads/:upload_id/complete`
pub async fn complete(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
    Path(upload_id): Path<String>,
    body: Bytes,
) -> Result<Json<CompleteResponse>, ApiError> {
    if !device.can_upload {
        return Err(ApiError::forbidden(
            "upload_not_allowed",
            "the host did not allow this device to send files",
        ));
    }
    state
        .inner
        .uploads
        .view_for(&upload_id, &device.device_id)
        .map_err(ApiError::from)?;

    let request: CompleteRequest = if body.is_empty() {
        CompleteRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|err| ApiError::bad_request(format!("invalid request body: {err}")))?
    };
    validate_checksum(request.checksum.as_deref())?;

    let completed = state
        .inner
        .uploads
        .complete(&upload_id, request.checksum)
        .await
        .map_err(ApiError::from)?;
    let view = state
        .inner
        .uploads
        .view(&upload_id)
        .map_err(ApiError::from)?;

    tracing::info!(
        upload = %upload_id,
        size_bytes = completed.size_bytes,
        "upload completed and verified"
    );

    Ok(Json(CompleteResponse {
        upload: view,
        checksum: completed.checksum,
        final_name: completed.final_name,
        size_bytes: completed.size_bytes,
        duration_ms: completed.duration.as_millis() as u64,
        average_bytes_per_sec: completed.average_bytes_per_sec,
    }))
}

/// `POST /api/v1/uploads/:upload_id/cancel`
pub async fn cancel(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
    Path(upload_id): Path<String>,
) -> Result<Json<UploadView>, ApiError> {
    state
        .inner
        .uploads
        .view_for(&upload_id, &device.device_id)
        .map_err(ApiError::from)?;
    let view = state
        .inner
        .uploads
        .cancel(&upload_id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(view))
}

fn expected_chunk_len(view: &UploadView, index: u32) -> Result<u64, ApiError> {
    if index >= view.total_chunks {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "chunk_out_of_range",
            format!(
                "chunk {index} does not exist (upload has {} chunks)",
                view.total_chunks
            ),
        ));
    }
    let offset = index as u64 * view.chunk_size;
    Ok((view.size_bytes - offset).min(view.chunk_size))
}

fn validate_checksum(checksum: Option<&str>) -> Result<(), ApiError> {
    let Some(checksum) = checksum else {
        return Ok(());
    };
    let checksum = checksum.trim();
    if checksum.is_empty() {
        return Ok(());
    }
    if checksum.len() != 64 || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ApiError::bad_request(
            "a BLAKE3 checksum must be 64 hexadecimal characters",
        ));
    }
    Ok(())
}
