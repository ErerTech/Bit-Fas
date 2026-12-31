//! Shared-file listing and resumable, range-capable downloads.

use std::io::SeekFrom;
use std::time::Instant;

use axum::body::Body;
use axum::extract::{Extension, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bitfast_core::events::{self, EventBus};
use bitfast_core::progress::{
    Direction, ProgressSnapshot, ProgressThrottle, SpeedMeter, TransferStatus,
};
use bitfast_core::range::{parse_range_header, RangeSpec};
use bitfast_core::session::DeviceAuth;
use bitfast_core::PROGRESS_INTERVAL_MS;
use bytes::Bytes;
use futures_util::stream::unfold;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::error::ApiError;
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct FileItem {
    pub id: String,
    pub name: String,
    pub size_bytes: u64,
    pub mime: String,
}

#[derive(Debug, Serialize)]
pub struct FileList {
    pub files: Vec<FileItem>,
}

/// `GET /api/v1/files` — what the host chose to share, nothing else.
pub async fn list(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
) -> Result<Json<FileList>, ApiError> {
    if !device.can_download {
        return Err(ApiError::forbidden(
            "download_not_allowed",
            "the host did not allow this device to download files",
        ));
    }
    let files = state
        .inner
        .shared
        .list_public()
        .into_iter()
        .map(|file| FileItem {
            id: file.id,
            name: file.name,
            size_bytes: file.size_bytes,
            mime: file.mime,
        })
        .collect();
    Ok(Json(FileList { files }))
}

/// `HEAD /api/v1/files/:file_id` — size and range support without a body.
pub async fn head(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
    Path(file_id): Path<String>,
) -> Result<Response, ApiError> {
    if !device.can_download {
        return Err(ApiError::forbidden(
            "download_not_allowed",
            "the host did not allow this device to download files",
        ));
    }
    let (view, path) = resolve(&state, &file_id)?;
    let metadata = tokio::fs::metadata(&path).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found("unknown_file", "the host moved or deleted this file")
        } else {
            ApiError::from(bitfast_core::CoreError::Io(err))
        }
    })?;
    let size = metadata.len();

    Ok(build_response(
        StatusCode::OK,
        &view.name,
        &view.mime,
        size,
        Body::empty(),
        None,
    ))
}

/// `GET /api/v1/files/:file_id` — full file or a single byte range.
pub async fn download(
    State(state): State<AppState>,
    Extension(device): Extension<DeviceAuth>,
    Path(file_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if !device.can_download {
        return Err(ApiError::forbidden(
            "download_not_allowed",
            "the host did not allow this device to download files",
        ));
    }
    let (view, path) = resolve(&state, &file_id)?;

    let file = tokio::fs::File::open(&path).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found("unknown_file", "the host moved or deleted this file")
        } else {
            ApiError::from(bitfast_core::CoreError::Io(err))
        }
    })?;
    let size = file
        .metadata()
        .await
        .map_err(|err| ApiError::from(bitfast_core::CoreError::Io(err)))?
        .len();

    let range_header = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();

    match parse_range_header(&range_header, size) {
        RangeSpec::Single(range) => {
            let mut file = file;
            file.seek(SeekFrom::Start(range.start))
                .await
                .map_err(|err| ApiError::from(bitfast_core::CoreError::Io(err)))?;
            let length = range.len();
            let stream = file_stream(
                state.clone(),
                file,
                StreamInfo {
                    transfer_id: view.id.clone(),
                    name: view.name.clone(),
                    start_offset: range.start,
                    length,
                    size,
                },
            );
            let content_range = range.content_range(size);
            Ok(build_response(
                StatusCode::PARTIAL_CONTENT,
                &view.name,
                &view.mime,
                length,
                Body::from_stream(stream),
                Some(content_range),
            ))
        }
        RangeSpec::Unsatisfiable => {
            let mut response = ApiError::range_not_satisfiable().into_response();
            let value = format!("bytes */{size}");
            if let Ok(value) = HeaderValue::from_str(&value) {
                response.headers_mut().insert(header::CONTENT_RANGE, value);
            }
            response
                .headers_mut()
                .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            Ok(response)
        }
        // No header, an invalid header, or several ranges: send the whole file.
        RangeSpec::None | RangeSpec::Invalid | RangeSpec::Multiple => {
            let stream = file_stream(
                state.clone(),
                file,
                StreamInfo {
                    transfer_id: view.id.clone(),
                    name: view.name.clone(),
                    start_offset: 0,
                    length: size,
                    size,
                },
            );
            Ok(build_response(
                StatusCode::OK,
                &view.name,
                &view.mime,
                size,
                Body::from_stream(stream),
                None,
            ))
        }
    }
}

fn resolve(
    state: &AppState,
    file_id: &str,
) -> Result<(bitfast_core::shared::SharedFileView, std::path::PathBuf), ApiError> {
    state
        .inner
        .shared
        .resolve(file_id)
        .ok_or_else(|| ApiError::not_found("unknown_file", "that file is no longer shared"))
}

fn build_response(
    status: StatusCode,
    name: &str,
    mime: &str,
    content_length: u64,
    body: Body,
    content_range: Option<String>,
) -> Response {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, content_length.to_string())
        .header(header::CONTENT_DISPOSITION, content_disposition(name));
    if let Some(content_range) = content_range {
        builder = builder.header(header::CONTENT_RANGE, content_range);
    }

    builder.body(body).unwrap_or_else(|err| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response_error",
            format!("could not build the download response: {err}"),
        )
        .into_response()
    })
}

/// `Content-Disposition` with an ASCII fallback and an RFC 5987 UTF-8 name.
fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        ascii,
        percent_encode(name)
    )
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

struct StreamInfo {
    transfer_id: String,
    name: String,
    start_offset: u64,
    length: u64,
    size: u64,
}

struct ReadState {
    file: tokio::fs::File,
    buffer: Vec<u8>,
    sent: u64,
    info: StreamInfo,
    failed: bool,
    bus: EventBus,
    meter: SpeedMeter,
    throttle: ProgressThrottle,
    started: Instant,
}

/// Stream a file with a fixed 64 KiB buffer, emitting throttled progress.
///
/// Memory stays bounded no matter how large the file is, and nothing is copied
/// into an intermediate file.
fn file_stream(
    state: AppState,
    file: tokio::fs::File,
    info: StreamInfo,
) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> + Send + 'static {
    let read_state = ReadState {
        file,
        buffer: vec![0u8; bitfast_core::DOWNLOAD_FRAME_BYTES],
        sent: 0,
        info,
        failed: false,
        bus: state.inner.bus.clone(),
        meter: SpeedMeter::default(),
        throttle: ProgressThrottle::new(std::time::Duration::from_millis(PROGRESS_INTERVAL_MS)),
        started: Instant::now(),
    };

    unfold(read_state, |mut read_state| async move {
        if read_state.failed || read_state.sent >= read_state.info.length {
            return None;
        }
        let remaining = read_state.info.length - read_state.sent;
        let want = (remaining as usize).min(read_state.buffer.len());
        match read_state.file.read(&mut read_state.buffer[..want]).await {
            Ok(0) => {
                // The file shrank under us; stop and let the client retry.
                read_state.failed = true;
                None
            }
            Ok(read) => {
                read_state.sent += read as u64;
                let bytes = Bytes::copy_from_slice(&read_state.buffer[..read]);
                let transferred = read_state.info.start_offset + read_state.sent;
                read_state.meter.record(transferred);

                let finished = read_state.sent >= read_state.info.length;
                let speed = read_state.meter.bytes_per_sec();
                let eta = read_state
                    .meter
                    .eta_seconds(transferred, read_state.info.size);
                let should_emit = finished || read_state.throttle.should_emit();
                if should_emit {
                    let status = if finished {
                        TransferStatus::Completed
                    } else {
                        TransferStatus::Active
                    };
                    events::emit(
                        &read_state.bus,
                        events::progress_event(ProgressSnapshot::new(
                            read_state.info.transfer_id.clone(),
                            Direction::Download,
                            status,
                            read_state.info.name.clone(),
                            transferred,
                            read_state.info.size,
                            speed,
                            if finished { None } else { eta },
                        )),
                    );
                    if finished {
                        tracing::debug!(
                            transfer = %read_state.info.transfer_id,
                            bytes = read_state.info.length,
                            elapsed_ms = read_state.started.elapsed().as_millis() as u64,
                            "download finished"
                        );
                    }
                }
                Some((Ok(bytes), read_state))
            }
            Err(err) => {
                read_state.failed = true;
                events::emit(
                    &read_state.bus,
                    events::progress_event(ProgressSnapshot::new(
                        read_state.info.transfer_id.clone(),
                        Direction::Download,
                        TransferStatus::Failed,
                        read_state.info.name.clone(),
                        read_state.info.start_offset + read_state.sent,
                        read_state.info.size,
                        0.0,
                        None,
                    )),
                );
                Some((Err(err), read_state))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_utf8_names_are_both_provided() {
        let value = content_disposition("résumé final.pdf");
        assert!(value.starts_with("attachment;"));
        assert!(value.contains("filename=\"r_sum_ final.pdf\""));
        assert!(value.contains("filename*=UTF-8''r%C3%A9sum%C3%A9%20final.pdf"));
    }

    #[test]
    fn quotes_in_names_cannot_break_the_header() {
        let value = content_disposition("weird\"name.txt");
        assert!(value.contains("filename=\"weird_name.txt\""));
    }

    #[test]
    fn percent_encoding_keeps_unreserved_characters() {
        assert_eq!(percent_encode("aZ09-._~"), "aZ09-._~");
        assert_eq!(percent_encode("a b"), "a%20b");
        assert_eq!(percent_encode("ü"), "%C3%BC");
    }
}
