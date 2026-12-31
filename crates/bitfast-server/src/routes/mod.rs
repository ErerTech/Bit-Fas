//! HTTP routing table.
//!
//! Every `/api/v1/*` route below requires an approved device except the two
//! pairing endpoints, which require a valid short-lived pairing code.

pub mod client;
pub mod files;
pub mod health;
pub mod pair;
pub mod session;
pub mod uploads;

use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post, put};
use axum::{middleware, Router};

use crate::auth;
use crate::state::AppState;

/// Build the full router. Kept separate from [`crate::start_session`] so tests
/// can drive it without binding a socket.
pub fn router(state: AppState) -> Router {
    // One request body never needs to be larger than a chunk plus framing.
    let body_limit = (state.inner.uploads.chunk_size() + 1024 * 1024) as usize;

    let device_api = Router::new()
        .route("/session", get(session::describe))
        .route("/files", get(files::list))
        .route("/files/:file_id", get(files::download).head(files::head))
        .route("/uploads", get(uploads::list).post(uploads::create))
        .route("/uploads/:upload_id", get(uploads::status))
        .route("/uploads/:upload_id/chunks/:index", put(uploads::put_chunk))
        .route("/uploads/:upload_id/complete", post(uploads::complete))
        .route("/uploads/:upload_id/cancel", post(uploads::cancel))
        .route("/unpair", post(pair::unpair))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_device,
        ));

    Router::new()
        .route("/", get(client::index))
        .route("/health", get(health::health))
        .route("/api/v1/pair", post(pair::create))
        .route("/api/v1/pair/:request_id", get(pair::status))
        .nest("/api/v1", device_api)
        .fallback(client::fallback)
        .layer(middleware::from_fn(auth::csrf_guard))
        .layer(DefaultBodyLimit::max(body_limit))
        .with_state(state)
}
