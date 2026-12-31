//! Static phone-client routes.

use axum::extract::OriginalUri;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::assets;
use crate::error::ApiError;

const HTML: &str = "text/html; charset=utf-8";

/// Content-Security-Policy for the phone client.
///
/// The page is served by the laptop and must not talk to any other origin: no
/// CDN, no font host, no analytics. `style-src` needs `'unsafe-inline'` only
/// because progress bars set their width through a style attribute.
const CSP: &str = "default-src 'self'; \
script-src 'self'; \
style-src 'self' 'unsafe-inline'; \
img-src 'self' data:; \
font-src 'self'; \
connect-src 'self'; \
object-src 'none'; \
base-uri 'none'; \
form-action 'none'; \
frame-ancestors 'none'";

/// Headers every response from the phone client carries.
fn document_headers() -> [(header::HeaderName, &'static str); 5] {
    [
        (header::CONTENT_TYPE, HTML),
        (header::CACHE_CONTROL, "no-store"),
        (
            header::CONTENT_SECURITY_POLICY,
            CSP,
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ]
}

/// `GET /` — the phone client.
pub async fn index() -> Response {
    match assets::index_html() {
        Some(body) => (document_headers(), body).into_response(),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The phone client was not built into this server binary. Run `npm run build:mobile` in apps/desktop.",
        )
            .into_response(),
    }
}

/// Fallback for everything that is not an API route.
///
/// Serves embedded assets (Vite emits `assets/<name>-<hash>.js`), keeps the
/// single-page client reachable for unknown non-API paths, and returns a JSON
/// 404 for everything else so a phone never sees a raw directory listing.
pub async fn fallback(method: Method, OriginalUri(uri): OriginalUri) -> Response {
    let path = uri.path();

    if method == Method::GET || method == Method::HEAD {
        if path == "/index.html" || path == "/" {
            return index().await;
        }
        if let Some((mime, body)) = assets::lookup(path) {
            let cache = if path.starts_with("/assets/") {
                // Vite fingerprints these names, so they never change content.
                "public, max-age=31536000, immutable"
            } else {
                "no-store"
            };
            return (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, cache),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
                body,
            )
                .into_response();
        }
    }

    ApiError::not_found("not_found", format!("no route for {path}")).into_response()
}
