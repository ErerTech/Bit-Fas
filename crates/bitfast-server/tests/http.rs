//! End-to-end HTTP tests against the real router (no sockets, no mocks).
//!
//! These cover the acceptance criteria that can be checked without a phone:
//! pairing/approval, token expiry, unauthorized access, chunked upload with
//! resume after a host restart, and byte-range downloads.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::http::{HeaderMap, Request, StatusCode};
use bitfast_core::db::Db;
use bitfast_core::session::SessionConfig;
use bitfast_server::{router, AppState, StateSetup};
use tower::ServiceExt;

const DEVICE_KEY: &str = "device-key-1234"; // 8+ chars, as the browser sends
const XHR_HEADER: &str = "x-bitfast-request";

struct Host {
    state: AppState,
    root: PathBuf,
    /// Kept alive so the temporary folders outlive the test body.
    _dir: Option<tempfile::TempDir>,
}

impl Host {
    fn code(&self) -> String {
        self.state
            .inner
            .session
            .pairing_code()
            .unwrap_or_else(|| panic!("the test session is not running"))
    }

    fn incoming_dir(&self) -> PathBuf {
        self.root.join("Incoming")
    }

    fn shared_dir(&self) -> PathBuf {
        self.root.join("shared")
    }
}

/// Build a host on an existing folder (used to simulate a restart).
fn host_in(root: &Path, db: Db, pairing_ttl: Duration) -> Host {
    std::fs::create_dir_all(root.join("Incoming")).unwrap();
    std::fs::create_dir_all(root.join("shared")).unwrap();

    let state = AppState::new(StateSetup {
        db: Arc::new(db),
        host_name: "Test host".to_string(),
        incoming_dir: root.join("Incoming"),
        chunk_size: s_mib(1),
        auto_accept_uploads: false,
        pairing_ttl,
    })
    .unwrap();

    state.inner.uploads.recover().unwrap();
    state
        .inner
        .session
        .start(SessionConfig {
            host_name: "Test host".to_string(),
            pairing_ttl,
            auto_accept_uploads: false,
        })
        .unwrap();

    Host {
        state,
        root: root.to_path_buf(),
        _dir: None,
    }
}

async fn make_host(db_path: Option<&Path>, pairing_ttl: Duration) -> Host {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let db = match db_path {
        Some(path) => Db::open(path).unwrap(),
        None => Db::open_in_memory().unwrap(),
    };
    let mut host = host_in(&root, db, pairing_ttl);
    host._dir = Some(dir);
    host
}

fn s_mib(count: u64) -> u64 {
    count * 1024 * 1024
}

/// One HTTP round trip against the router.
async fn call(state: &AppState, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = router(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, body)
}

fn json_request(method: &str, uri: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header(XHR_HEADER, "1")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn authed(method: &str, uri: &str, cookie: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .body(Body::empty())
        .unwrap()
}

fn cookie_from(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("set-cookie")?.to_str().ok()?;
    let first = raw.split(';').next()?;
    let (name, value) = first.split_once('=')?;
    if name == "bitfast_device" && !value.is_empty() {
        Some(value.to_string())
    } else {
        None
    }
}

/// Pair and approve, returning the device cookie.
async fn pair_and_approve(host: &Host, device_key: &str) -> String {
    assert_can_pair(host, device_key).await
}

/// Pair, wait for the host to approve, and return the device cookie.
async fn assert_can_pair(host: &Host, device_key: &str) -> String {
    let body = format!(
        r#"{{"code":"{}","device_key":"{}","device_name":"Test Phone","platform":"test"}}"#,
        host.code(), device_key
    );
    let (status, headers, body) =
        call(&host.state, json_request("POST", "/api/v1/pair", &body)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{}", String::from_utf8_lossy(&body));

    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let request_id = parsed["request_id"].as_str().unwrap().to_string();
    let device_id = parsed["device_id"].as_str().unwrap().to_string();

    host.state.approve_device(&device_id, true, true).unwrap();

    let (status, headers, _) = call(
        &host.state,
        authed("GET", &format!("/api/v1/pair/{request_id}"), ""),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    cookie_from(&headers).expect("approval must set a device cookie")
}

#[tokio::test]
async fn pairing_requires_approval_before_any_api_access() {
    let host = make_host(None, Duration::from_secs(300)).await;

    // No cookie at all.
    let (status, _, body) = call(&host.state, authed("GET", "/api/v1/session", "")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(String::from_utf8_lossy(&body).contains("not_paired"));

    // A pending pairing request still cannot read the file list.
    let body = format!(
        r#"{{"code":"{}","device_key":"{}","device_name":"Phone","platform":"test"}}"#,
        host.code(), DEVICE_KEY
    );
    let (status, _, body) = call(&host.state, json_request("POST", "/api/v1/pair", &body)).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let device_id = parsed["device_id"].as_str().unwrap().to_string();
    let request_id = parsed["request_id"].as_str().unwrap().to_string();

    let (status, _, _) = call(&host.state, authed("GET", "/api/v1/files", "")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Approve, then poll for the cookie.
    host.state.approve_device(&device_id, true, true).unwrap();
    let (status, headers, _) = call(
        &host.state,
        authed("GET", &format!("/api/v1/pair/{request_id}"), ""),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie_from(&headers).expect("cookie after approval");

    let (status, _, body) = call(&host.state, authed("GET", "/api/v1/session", &cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["transport"]["encrypted"], false);
    assert_eq!(parsed["device"]["can_upload"], true);
}

#[tokio::test]
async fn a_wrong_pairing_code_is_rejected() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let body = format!(
        r#"{{"code":"ZZZZ-ZZZZ-ZZZZ","device_key":"{}","device_name":"Phone","platform":"test"}}"#,
        DEVICE_KEY
    );
    let (status, _, body) = call(&host.state, json_request("POST", "/api/v1/pair", &body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(String::from_utf8_lossy(&body).contains("pairing_invalid"));
}

#[tokio::test]
async fn an_expired_pairing_code_is_rejected() {
    let host = make_host(None, Duration::from_millis(1)).await;
    tokio::time::sleep(Duration::from_millis(20)).await;

    let body = format!(
        r#"{{"code":"{}","device_key":"{}","device_name":"Phone","platform":"test"}}"#,
        host.code(), DEVICE_KEY
    );
    let (status, _, body) = call(&host.state, json_request("POST", "/api/v1/pair", &body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(String::from_utf8_lossy(&body).contains("pairing_expired"));
}

#[tokio::test]
async fn a_guessed_device_cookie_is_rejected() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let (status, _, _) = call(
        &host.state,
        authed("GET", "/api/v1/files", "deadbeefdeadbeef"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn state_changing_requests_need_the_request_header() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let cookie = pair_and_approve(&host, DEVICE_KEY).await;

    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header("cookie", format!("bitfast_device={cookie}"))
        .header("content-type", "application/json")
        .body(Body::from(r#"{"name":"a.txt","size_bytes":1}"#))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(String::from_utf8_lossy(&body).contains("missing_request_header"));
}

#[tokio::test]
async fn cross_origin_state_changes_are_rejected() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let cookie = pair_and_approve(&host, DEVICE_KEY).await;

    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header("host", "192.168.1.5:47823")
        .header("origin", "http://evil.example")
        .header("cookie", format!("bitfast_device={cookie}"))
        .header("content-type", "application/json")
        .header(XHR_HEADER, "1")
        .body(Body::from(r#"{"name":"a.txt","size_bytes":1}"#))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(String::from_utf8_lossy(&body).contains("cross_origin"));
}

#[tokio::test]
async fn uploads_can_be_refused_per_device() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let body = format!(
        r#"{{"code":"{}","device_key":"{}","device_name":"Phone","platform":"test"}}"#,
        host.code(), DEVICE_KEY
    );
    let (_, _, body) = call(&host.state, json_request("POST", "/api/v1/pair", &body)).await;
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let device_id = parsed["device_id"].as_str().unwrap().to_string();
    let request_id = parsed["request_id"].as_str().unwrap().to_string();

    // Approved for downloads only.
    host.state.approve_device(&device_id, false, true).unwrap();
    let (_, headers, _) = call(
        &host.state,
        authed("GET", &format!("/api/v1/pair/{request_id}"), ""),
    )
    .await;
    let cookie = cookie_from(&headers).unwrap();

    let (status, _, body) = call(
        &host.state,
        json_request("POST", "/api/v1/uploads", r#"{"name":"a.txt","size_bytes":1}"#),
    )
    .await;
    // No cookie at all: unauthenticated first.
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!body.is_empty());

    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header("cookie", format!("bitfast_device={cookie}"))
        .header("content-type", "application/json")
        .header(XHR_HEADER, "1")
        .body(Body::from(r#"{"name":"a.txt","size_bytes":1}"#))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(String::from_utf8_lossy(&body).contains("upload_not_allowed"));
}

#[tokio::test]
async fn shared_files_download_with_ranges() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let cookie = pair_and_approve(&host, DEVICE_KEY).await;

    let payload: Vec<u8> = (0..5000u32).map(|value| (value % 251) as u8).collect();
    let path = host.shared_dir().join("video.bin");
    std::fs::write(&path, &payload).unwrap();
    let file = host.state.add_shared_file(&path).unwrap();

    // Listing shows the file but no local path.
    let (status, _, body) = call(&host.state, authed("GET", "/api/v1/files", &cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let json = String::from_utf8_lossy(&body);
    assert!(json.contains("video.bin"));
    assert!(!json.contains(host.root.to_str().unwrap()));

    // HEAD reports the size.
    let (status, headers, body) = call(
        &host.state,
        authed("HEAD", &format!("/api/v1/files/{}", file.file.id), &cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-length"], "5000");
    assert_eq!(headers["accept-ranges"], "bytes");
    assert!(body.is_empty());

    // Full download.
    let (status, _, body) = call(
        &host.state,
        authed("GET", &format!("/api/v1/files/{}", file.file.id), &cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, payload);

    // A resumable range.
    let mut request = authed("GET", &format!("/api/v1/files/{}", file.file.id), &cookie);
    request
        .headers_mut()
        .insert("range", "bytes=100-199".parse().unwrap());
    let (status, headers, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(headers["content-range"], "bytes 100-199/5000");
    assert_eq!(headers["content-length"], "100");
    assert_eq!(body, &payload[100..200]);

    // Suffix range.
    let mut request = authed("GET", &format!("/api/v1/files/{}", file.file.id), &cookie);
    request
        .headers_mut()
        .insert("range", "bytes=-10".parse().unwrap());
    let (status, headers, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(headers["content-range"], "bytes 4990-4999/5000");
    assert_eq!(body, &payload[4990..]);

    // An unsatisfiable range answers 416 with the file size.
    let mut request = authed("GET", &format!("/api/v1/files/{}", file.file.id), &cookie);
    request
        .headers_mut()
        .insert("range", "bytes=9000-9100".parse().unwrap());
    let (status, headers, _) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(headers["content-range"], "bytes */5000");

    // A malformed range is ignored (RFC 7233) and the whole file is sent.
    let mut request = authed("GET", &format!("/api/v1/files/{}", file.file.id), &cookie);
    request
        .headers_mut()
        .insert("range", "bytes=abc".parse().unwrap());
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.len(), payload.len());

    // Unknown ids are refused.
    let (status, _, _) = call(
        &host.state,
        authed("GET", "/api/v1/files/file_unknown", &cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn upload_round_trip_verifies_the_checksum() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let cookie = pair_and_approve(&host, DEVICE_KEY).await;

    let chunk_size = s_mib(1) as usize;
    let total_chunks = 3u32;
    let total = (chunk_size * 2 + 1024) as u64;

    let body = format!(
        r#"{{"name":"holiday.jpg","size_bytes":{},"resume_key":"resume-abc"}}"#,
        total
    );
    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header("cookie", format!("bitfast_device={cookie}"))
        .header("content-type", "application/json")
        .header(XHR_HEADER, "1")
        .body(Body::from(body))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::OK);
    let view: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let upload_id = view["id"].as_str().unwrap().to_string();
    assert_eq!(view["status"], "pending_approval");
    assert_eq!(view["total_chunks"], total_chunks);

    // Chunks are refused until the host approves the file.
    let early = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/uploads/{upload_id}/chunks/0"))
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .body(Body::from(vec![0u8; chunk_size]))
        .unwrap();
    let (status, _, _) = call(&host.state, early).await;
    assert_eq!(status, StatusCode::CONFLICT);

    host.state.approve_upload(&upload_id).unwrap();

    let mut expected: Vec<u8> = Vec::new();
    for index in 0..total_chunks {
        let len = if index == total_chunks - 1 {
            1024
        } else {
            chunk_size
        };
        let payload: Vec<u8> = (0..len).map(|offset| ((index as usize * 7 + offset) % 251) as u8).collect();
        expected.extend_from_slice(&payload);
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/uploads/{upload_id}/chunks/{index}"))
            .header("cookie", format!("bitfast_device={cookie}"))
            .header(XHR_HEADER, "1")
            .header("content-length", payload.len().to_string())
            .body(Body::from(payload))
            .unwrap();
        let (status, _, body) = call(&host.state, request).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    }

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/uploads/{upload_id}/complete"))
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let done: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(done["final_name"], "holiday.jpg");
    assert_eq!(done["size_bytes"], total);

    // The reported checksum is the BLAKE3 of the bytes we sent.
    let expected_checksum = blake3::hash(&expected).to_hex().to_string();
    assert_eq!(done["checksum"], expected_checksum);

    // The file really landed in the incoming folder.
    let received = std::fs::read(host.incoming_dir().join("holiday.jpg")).unwrap();
    assert_eq!(received, expected);
}

#[tokio::test]
async fn wrong_chunk_sizes_and_indices_are_rejected() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let cookie = pair_and_approve(&host, DEVICE_KEY).await;

    let body = r#"{"name":"odd.bin","size_bytes":1049600,"resume_key":"r1"}"#;
    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header("cookie", format!("bitfast_device={cookie}"))
        .header("content-type", "application/json")
        .header(XHR_HEADER, "1")
        .body(Body::from(body))
        .unwrap();
    let (_, _, body) = call(&host.state, request).await;
    let view: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let upload_id = view["id"].as_str().unwrap().to_string();
    assert_eq!(view["total_chunks"], 2);
    host.state.approve_upload(&upload_id).unwrap();

    // Short chunk for the first (full) chunk.
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/uploads/{upload_id}/chunks/0"))
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .body(Body::from(vec![0u8; 100]))
        .unwrap();
    let (status, _, _) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Index past the end.
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/uploads/{upload_id}/chunks/5"))
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .body(Body::from(vec![0u8; 10]))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(String::from_utf8_lossy(&body).contains("chunk_out_of_range"));

    // Completing early reports the missing chunks.
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/uploads/{upload_id}/complete"))
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .body(Body::from(""))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(String::from_utf8_lossy(&body).contains("chunks_missing"));
}

#[tokio::test]
async fn interrupted_uploads_resume_after_a_host_restart() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("state.sqlite");
    let incoming = root.path().join("Incoming");

    let (upload_id, cookie_1, first_chunk) = {
        let host = host_in(
            root.path(),
            Db::open(&db_path).unwrap(),
            Duration::from_secs(300),
        );
        let cookie = pair_and_approve(&host, DEVICE_KEY).await;
        let chunk_size = s_mib(1) as usize;
        let total = (chunk_size * 4) as u64;
        let body = format!(
            r#"{{"name":"big.iso","size_bytes":{},"resume_key":"resume-big"}}"#,
            total
        );
        let request = Request::builder()
            .method("POST")
            .uri("/api/v1/uploads")
            .header("cookie", format!("bitfast_device={cookie}"))
            .header("content-type", "application/json")
            .header(XHR_HEADER, "1")
            .body(Body::from(body))
            .unwrap();
        let (_, _, body) = call(&host.state, request).await;
        let view: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let upload_id = view["id"].as_str().unwrap().to_string();
        host.state.approve_upload(&upload_id).unwrap();

        let payload: Vec<u8> = (0..chunk_size).map(|offset| (offset % 251) as u8).collect();
        for index in [0u32, 2u32] {
            let request = Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/uploads/{upload_id}/chunks/{index}"))
                .header("cookie", format!("bitfast_device={cookie}"))
                .header(XHR_HEADER, "1")
                .body(Body::from(payload.clone()))
                .unwrap();
            let (status, _, _) = call(&host.state, request).await;
            assert_eq!(status, StatusCode::OK);
        }
        (upload_id, cookie, payload)
    };

    // ---- host process restarts here: fresh state on the same database ----
    let host = host_in(
        root.path(),
        Db::open(&db_path).unwrap(),
        Duration::from_secs(300),
    );
    assert_eq!(
        incoming.display().to_string(),
        host.incoming_dir().display().to_string(),
        "the restarted host must use the same incoming folder"
    );

    // The phone must be approved again (tokens die with the session)…
    let cookie = pair_and_approve(&host, DEVICE_KEY).await;
    assert_ne!(cookie_1, cookie);

    // …and the upload resumes with the chunks that already landed.
    let body = format!(
        r#"{{"name":"big.iso","size_bytes":{},"resume_key":"resume-big"}}"#,
        s_mib(4)
    );
    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header("cookie", format!("bitfast_device={cookie}"))
        .header("content-type", "application/json")
        .header(XHR_HEADER, "1")
        .body(Body::from(body))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let view: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(view["id"], upload_id);
    assert_eq!(view["completed_chunks"], serde_json::json!([0, 2]));
    assert_eq!(view["missing_chunks"], serde_json::json!([1, 3]));
    assert_eq!(view["status"], "accepted");

    // Send only the missing chunks, then finalize.
    for index in [1u32, 3u32] {
        let payload: Vec<u8> = (0..s_mib(1) as usize).map(|offset| (offset % 251) as u8).collect();
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/uploads/{upload_id}/chunks/{index}"))
            .header("cookie", format!("bitfast_device={cookie}"))
            .header(XHR_HEADER, "1")
            .body(Body::from(payload))
            .unwrap();
        let (status, _, _) = call(&host.state, request).await;
        assert_eq!(status, StatusCode::OK);
    }

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/uploads/{upload_id}/complete"))
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .body(Body::from(""))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));

    let received = std::fs::read(host.incoming_dir().join("big.iso")).unwrap();
    assert_eq!(received.len() as u64, s_mib(4));
    // Chunk 0 and 2 came from before the restart, so the bytes must line up.
    assert_eq!(&received[..first_chunk.len()], &first_chunk[..]);
    assert_eq!(
        &received[s_mib(2) as usize..s_mib(2) as usize + first_chunk.len()],
        &first_chunk[..]
    );
}

#[tokio::test]
async fn stopping_the_session_invalidates_every_token() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let cookie = pair_and_approve(&host, DEVICE_KEY).await;
    let path = host.shared_dir().join("note.txt");
    std::fs::write(&path, b"hello").unwrap();
    let file = host.state.add_shared_file(&path).unwrap();

    let (status, _, _) = call(
        &host.state,
        authed("GET", &format!("/api/v1/files/{}", file.file.id), &cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    host.state.inner.session.stop();
    host.state.clear_shared_files();

    let (status, _, body) = call(
        &host.state,
        authed("GET", &format!("/api/v1/files/{}", file.file.id), &cookie),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);
    assert!(String::from_utf8_lossy(&body).contains("session_stopped"));

    // The old cookie stays dead even after a brand new session starts.
    host.state
        .inner
        .session
        .start(SessionConfig {
            host_name: "Test host".to_string(),
            pairing_ttl: Duration::from_secs(300),
            auto_accept_uploads: false,
        })
        .unwrap();
    let (status, _, _) = call(
        &host.state,
        authed("GET", "/api/v1/files", &cookie),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // A device that pairs with the new session cannot see the old shares.
    let cookie2 = pair_and_approve(&host, DEVICE_KEY).await;
    let (status, _, _) = call(
        &host.state,
        authed("GET", &format!("/api/v1/files/{}", file.file.id), &cookie2),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn health_and_index_need_no_pairing() {
    let host = make_host(None, Duration::from_secs(300)).await;

    let (status, _, body) = call(
        &host.state,
        Request::builder()
            .uri("/health")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("bit-fast"));

    let (status, headers, body) = call(
        &host.state,
        Request::builder().uri("/").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers["content-type"].to_str().unwrap().contains("text/html"));
    assert!(String::from_utf8_lossy(&body).contains("Bit-Fast"));

    // Unknown API paths are JSON 404s, not the SPA.
    let (status, _, body) = call(
        &host.state,
        Request::builder()
            .uri("/api/v1/nope")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(String::from_utf8_lossy(&body).contains("not_found"));
}

#[tokio::test]
async fn uploads_of_other_devices_are_invisible() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let alice = pair_and_approve(&host, "device-key-alice1").await;
    let bob = pair_and_approve(&host, "device-key-bob-11").await;

    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header("cookie", format!("bitfast_device={alice}"))
        .header("content-type", "application/json")
        .header(XHR_HEADER, "1")
        .body(Body::from(r#"{"name":"secret.txt","size_bytes":10,"resume_key":"a"}"#))
        .unwrap();
    let (_, _, body) = call(&host.state, request).await;
    let view: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let upload_id = view["id"].as_str().unwrap().to_string();

    let (status, _, _) = call(
        &host.state,
        authed("GET", &format!("/api/v1/uploads/{upload_id}"), &bob),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, body) = call(&host.state, authed("GET", "/api/v1/uploads", &bob)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["uploads"],
        serde_json::json!([]),
        "bob must not see alice's uploads"
    );
}

/// The QR code carries a short-lived pairing code, not a transfer credential.
///
/// Presenting the pairing code as a cookie or as a bearer token must not grant
/// access to any transfer route: the device still has to be approved by the
/// host, and only the token issued by that approval works.
#[tokio::test]
async fn the_pairing_code_is_not_a_transfer_credential() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let code = host.code();
    assert!(!code.is_empty(), "the session must publish a pairing code");

    let attempts = [
        ("cookie", format!("bitfast_device={code}")),
        ("authorization", format!("Bearer {code}")),
    ];

    for (name, value) in attempts {
        // Upload announcement.
        let request = Request::builder()
            .method("POST")
            .uri("/api/v1/uploads")
            .header(name, value.clone())
            .header("content-type", "application/json")
            .header(XHR_HEADER, "1")
            .body(Body::from(r#"{"name":"sneaky.bin","size_bytes":64}"#))
            .unwrap();
        let (status, _, body) = call(&host.state, request).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a pairing code must not authorize uploads ({name}): {}",
            String::from_utf8_lossy(&body)
        );

        // Shared file listing.
        let request = Request::builder()
            .method("GET")
            .uri("/api/v1/files")
            .header(name, value)
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = call(&host.state, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    // Nothing was created on disk by the rejected attempts.
    let staging = host.incoming_dir().join(".bitfast-partial");
    let staged = std::fs::read_dir(&staging)
        .map(|entries| entries.flatten().count())
        .unwrap_or(0);
    assert_eq!(staged, 0, "a rejected request must not create a staging file");
}

/// An in-flight upload exists only as a staging file that grows chunk by chunk.
///
/// This is the evidence for "stream to a staging file with bounded memory":
/// after one 1 MiB chunk the staging file is exactly 1 MiB (nothing is
/// preallocated, nothing is buffered whole), the incoming folder shows no final
/// file, and the final name only appears after size and checksum verification.
#[tokio::test]
async fn partial_uploads_stream_into_a_staging_file() {
    let host = make_host(None, Duration::from_secs(300)).await;
    let cookie = pair_and_approve(&host, DEVICE_KEY).await;

    let chunk_size = s_mib(1) as usize;
    let tail = 512usize;
    let total = (chunk_size * 2 + tail) as u64;

    let request = Request::builder()
        .method("POST")
        .uri("/api/v1/uploads")
        .header("cookie", format!("bitfast_device={cookie}"))
        .header("content-type", "application/json")
        .header(XHR_HEADER, "1")
        .body(Body::from(format!(
            r#"{{"name":"staged.bin","size_bytes":{total}}}"#
        )))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let view: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let upload_id = view["id"].as_str().unwrap().to_string();
    assert_eq!(view["status"], "pending_approval");
    assert_eq!(view["total_chunks"], 3);

    // Announcing reserves a zero-length placeholder: no bytes are written and
    // no space is preallocated before the host approves the file.
    assert_eq!(staged_bytes(&host), 0);

    host.state.approve_upload(&upload_id).unwrap();

    let first: Vec<u8> = (0..chunk_size).map(|offset| (offset % 251) as u8).collect();
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/uploads/{upload_id}/chunks/0"))
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .header("content-length", first.len().to_string())
        .body(Body::from(first.clone()))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));

    // One staging file, exactly as long as what has been streamed so far.
    let staging = host.incoming_dir().join(".bitfast-partial");
    let entries: Vec<PathBuf> = std::fs::read_dir(&staging)
        .expect("the staging folder must exist for an in-flight upload")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(entries.len(), 1, "exactly one staging file per upload");
    assert_eq!(
        std::fs::metadata(&entries[0]).unwrap().len(),
        chunk_size as u64,
        "the staging file grows by the bytes actually received"
    );
    assert_eq!(host.state.snapshot().staged_bytes, chunk_size as u64);

    // The incoming folder still shows nothing but hidden entries.
    let visible: Vec<String> = std::fs::read_dir(host.incoming_dir())
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| !name.starts_with('.'))
        .collect();
    assert!(
        visible.is_empty(),
        "an unfinished upload must not appear in the incoming folder: {visible:?}"
    );

    let snapshot = host.state.snapshot();
    let upload = snapshot
        .uploads
        .iter()
        .find(|candidate| candidate.id == upload_id)
        .expect("the upload is listed for the host");
    assert_eq!(upload.received_bytes, chunk_size as u64);
    assert_eq!(upload.completed_chunks, vec![0]);
    assert_eq!(upload.missing_chunks, vec![1, 2]);

    // Send the rest, then finish.
    let second: Vec<u8> = (0..chunk_size).map(|offset| ((offset + 3) % 251) as u8).collect();
    let last: Vec<u8> = (0..tail).map(|offset| ((offset + 5) % 251) as u8).collect();
    for (index, payload) in [(1u32, second.clone()), (2u32, last.clone())] {
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/uploads/{upload_id}/chunks/{index}"))
            .header("cookie", format!("bitfast_device={cookie}"))
            .header(XHR_HEADER, "1")
            .header("content-length", payload.len().to_string())
            .body(Body::from(payload))
            .unwrap();
        let (status, _, body) = call(&host.state, request).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    }

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/uploads/{upload_id}/complete"))
        .header("cookie", format!("bitfast_device={cookie}"))
        .header(XHR_HEADER, "1")
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let (status, _, body) = call(&host.state, request).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));

    let mut expected = first;
    expected.extend_from_slice(&second);
    expected.extend_from_slice(&last);
    let received = std::fs::read(host.incoming_dir().join("staged.bin")).unwrap();
    assert_eq!(received.len() as u64, total);
    assert_eq!(received, expected);
    assert_eq!(
        staged_files(&host),
        0,
        "the staging file must be gone once the file is moved into place"
    );
}

/// Bytes currently sitting in the staging folder.
fn staged_bytes(host: &Host) -> u64 {
    let staging = host.incoming_dir().join(".bitfast-partial");
    std::fs::read_dir(&staging)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.metadata().ok())
                .filter(|metadata| metadata.is_file())
                .map(|metadata| metadata.len())
                .sum()
        })
        .unwrap_or(0)
}

/// Number of regular files currently sitting in the staging folder.
fn staged_files(host: &Host) -> usize {
    let staging = host.incoming_dir().join(".bitfast-partial");
    std::fs::read_dir(&staging)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_file())
                .count()
        })
        .unwrap_or(0)
}
