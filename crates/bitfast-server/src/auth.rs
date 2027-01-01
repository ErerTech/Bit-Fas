//! Request authentication.
//!
//! Two independent gates protect the LAN API:
//!
//! * **Device token** — a 32-byte random token handed out only after the host
//!   approved the device. It arrives either as the `bitfast_device` cookie
//!   (so plain `<a href>` downloads work on iOS) or as
//!   `Authorization: Bearer <token>` for scripted clients.
//! * **CSRF guard** — state-changing requests must carry `x-bitfast-request: 1`
//!   and, when the browser sends `Origin`, it must match the `Host` header.
//!   A random local page therefore cannot drive the API even if the cookie is
//!   sent along.

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bitfast_core::session::DeviceAuth;
use bitfast_core::DEVICE_COOKIE;

use crate::error::ApiError;
use crate::state::AppState;

/// Header required on every state-changing request.
pub const REQUEST_HEADER: &str = "x-bitfast-request";

/// Extract the device token from `Authorization: Bearer` or the cookie.
pub fn device_token(headers: &HeaderMap) -> Option<String> {
    if let Some(value) = headers.get(header::AUTHORIZATION) {
        if let Ok(value) = value.to_str() {
            if let Some(token) = value.strip_prefix("Bearer ") {
                let token = token.trim();
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            }
        }
    }
    read_cookie(headers, DEVICE_COOKIE)
}

fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(value) = value.to_str() else { continue };
        for pair in value.split(';') {
            let pair = pair.trim();
            if let Some((key, raw)) = pair.split_once('=') {
                if key.trim() == name {
                    let raw = raw.trim().trim_matches('"');
                    if !raw.is_empty() {
                        return Some(raw.to_string());
                    }
                }
            }
        }
    }
    None
}

/// `Set-Cookie` value for a freshly issued device token.
pub fn device_cookie(token: &str, max_age_secs: u64) -> Option<HeaderValue> {
    let value = format!(
        "{DEVICE_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age_secs}"
    );
    HeaderValue::from_str(&value).ok()
}

/// `Set-Cookie` value that removes the device cookie.
pub fn clear_device_cookie() -> Option<HeaderValue> {
    HeaderValue::from_str(&format!(
        "{DEVICE_COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0"
    ))
    .ok()
}

/// Middleware: require an approved device on every nested API route.
pub async fn require_device(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let authenticated = device_token(request.headers())
        .and_then(|token| state.inner.session.device_by_token(&token));

    match authenticated {
        Some(device) => {
            request.extensions_mut().insert(device);
            next.run(request).await
        }
        None => {
            if !state.inner.session.is_running() {
                ApiError::session_stopped().into_response()
            } else {
                ApiError::unauthorized(
                    "This device is not approved. Open the QR code link from the host and wait for approval.",
                )
                .into_response()
            }
        }
    }
}

/// Middleware: reject cross-origin and header-less state-changing requests.
pub async fn csrf_guard(request: Request, next: Next) -> Response {
    if is_state_changing(request.method()) {
        if request.headers().get(REQUEST_HEADER).is_none() {
            return ApiError::forbidden(
                "missing_request_header",
                "this request is missing the Bit-Fast request header",
            )
            .into_response();
        }
        if let Some(origin) = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
        {
            let host = request
                .headers()
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            if !origin_matches_host(origin, host) {
                return ApiError::forbidden(
                    "cross_origin",
                    "cross-origin requests are not allowed",
                )
                .into_response();
            }
        }
    }
    next.run(request).await
}

fn is_state_changing(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Compare `Origin` with the request `Host` header (scheme is ignored because
/// the LAN server is HTTP only, and some browsers omit the default port).
fn origin_matches_host(origin: &str, host: &str) -> bool {
    let Some((_scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    let authority = authority.trim_end_matches('/');
    authority.eq_ignore_ascii_case(host.trim())
}

/// Convenience for handlers that need the authenticated device.
pub fn device_from_request(request: &Request) -> Option<&DeviceAuth> {
    request.extensions().get::<DeviceAuth>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (key, value) in pairs {
            map.append(
                header::HeaderName::from_bytes(key.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn bearer_token_is_preferred() {
        let map = headers(&[
            ("authorization", "Bearer abc123"),
            ("cookie", "bitfast_device=cookie-value"),
        ]);
        assert_eq!(device_token(&map).as_deref(), Some("abc123"));
    }

    #[test]
    fn cookie_fallback_works() {
        let map = headers(&[("cookie", "other=1; bitfast_device=tok123; more=2")]);
        assert_eq!(device_token(&map).as_deref(), Some("tok123"));
    }

    #[test]
    fn missing_or_empty_tokens_are_ignored() {
        assert!(device_token(&HeaderMap::new()).is_none());
        let map = headers(&[("cookie", "bitfast_device=")]);
        assert!(device_token(&map).is_none());
        let map = headers(&[("authorization", "Bearer   ")]);
        assert!(device_token(&map).is_none());
        let map = headers(&[("authorization", "Basic abc")]);
        assert!(device_token(&map).is_none());
    }

    #[test]
    fn state_changing_methods_are_flagged() {
        assert!(is_state_changing(&Method::POST));
        assert!(is_state_changing(&Method::PUT));
        assert!(is_state_changing(&Method::DELETE));
        assert!(!is_state_changing(&Method::GET));
        assert!(!is_state_changing(&Method::HEAD));
    }

    #[test]
    fn origins_must_match_the_host_header() {
        assert!(origin_matches_host(
            "http://192.168.1.5:47823",
            "192.168.1.5:47823"
        ));
        assert!(origin_matches_host(
            "http://192.168.1.5:47823/",
            "192.168.1.5:47823"
        ));
        assert!(origin_matches_host(
            "HTTP://Bit-Fast.local:47823",
            "bit-fast.local:47823"
        ));
        assert!(!origin_matches_host(
            "http://evil.example:47823",
            "192.168.1.5:47823"
        ));
        assert!(!origin_matches_host(
            "http://192.168.1.5:4000",
            "192.168.1.5:47823"
        ));
        assert!(!origin_matches_host("null", "192.168.1.5:47823"));
    }

    #[test]
    fn cookie_header_has_the_safety_flags() {
        let value = device_cookie("deadbeef", 3600).unwrap();
        let text = value.to_str().unwrap();
        assert!(text.contains("HttpOnly"));
        assert!(text.contains("SameSite=Strict"));
        assert!(text.contains("Path=/"));
        assert!(text.contains("Max-Age=3600"));
        // LAN HTTP: the Secure flag would stop the cookie from being sent.
        assert!(!text.contains("Secure"));
    }
}
