//! Bit-Fast LAN server library.
//!
//! The server is started *only* when the user starts a sharing session. It
//! serves three things and nothing else:
//!
//! 1. the phone web client (embedded at compile time from `mobile-web/`),
//! 2. the JSON API used by that client,
//! 3. the shared files the host explicitly selected.
//!
//! There is no endpoint that touches an arbitrary path, no directory listing,
//! no port forwarding/UPnP code and no cloud calls.

pub mod assets;
pub mod auth;
pub mod error;
pub mod paths;
pub mod qr;
pub mod routes;
pub mod server;
pub mod state;
pub mod tls;

pub use error::ApiError;
pub use routes::router;
pub use server::{start_session, LanServer, ServerConfig, SessionInfo};
pub use state::{AppState, HostSnapshot, StateSetup};

/// Interface lists are platform specific; the desktop host asks the server for
/// candidate addresses before starting a session.
pub mod net;

pub use net::list_lan_addresses;
pub use tls::{connect_pinned, pinned_client_config, TlsIdentity};
