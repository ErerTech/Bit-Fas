//! Unauthenticated health probe.
//!
//! Useful for firewall troubleshooting ("does the phone reach the host at all?")
//! and it deliberately reveals nothing about the session or its files.

use axum::Json;
use serde::Serialize;

#[derive(Serialize)]
pub struct Health {
    pub ok: bool,
    pub app: &'static str,
    pub version: &'static str,
    pub protocol: u32,
}

pub async fn health() -> Json<Health> {
    Json(Health {
        ok: true,
        app: "bit-fast",
        version: env!("CARGO_PKG_VERSION"),
        protocol: bitfast_core::PROTOCOL_VERSION,
    })
}
