//! Bit-Fast core library.
//!
//! Everything that touches bytes on disk or on the wire lives here so that the
//! desktop host (`apps/desktop/src-tauri`), the LAN server (`bitfast-server`)
//! and the headless dev host (`bitfast-dev`) share exactly one implementation.
//!
//! Design rules enforced by this crate:
//!
//! * Files are streamed with bounded buffers; nothing loads a whole file into
//!   memory. The only in-memory buffer in the transfer path is one 8 MiB upload
//!   chunk (the protocol's resume granularity) and 64 KiB download read frames.
//! * The browser never learns a filesystem path. It only ever sees opaque IDs,
//!   display names, sizes and checksums.
//! * Every token is random, short-lived and compared in constant time.

pub mod checksum;
pub mod chunks;
pub mod db;
pub mod error;
pub mod events;
pub mod fsutil;
pub mod pairing;
pub mod progress;
pub mod range;
pub mod sanitize;
pub mod session;
pub mod shared;
pub mod tls;
pub mod tokens;
pub mod uploads;

pub use error::{CoreError, Result};

/// Protocol version reported to clients. Bump on breaking API changes.
pub const PROTOCOL_VERSION: u32 = 1;

/// Resume granularity for browser uploads, as required by the release scope.
pub const DEFAULT_CHUNK_SIZE: u64 = 8 * 1024 * 1024;

/// Upper bound for a single upload. Guards against absurd requests before any
/// disk space is reserved. 512 GiB is well beyond any phone we support today.
pub const MAX_UPLOAD_BYTES: u64 = 512 * 1024 * 1024 * 1024;

/// Upper bound for the number of shared files kept in one session.
pub const MAX_SHARED_FILES: usize = 500;

/// Name of the cookie that carries the per-session device token.
pub const DEVICE_COOKIE: &str = "bitfast_device";

/// Download read-frame size. Bounded memory, decent syscall amortization.
pub const DOWNLOAD_FRAME_BYTES: usize = 64 * 1024;

/// Progress events are throttled to this interval (release scope: 100-250 ms).
pub const PROGRESS_INTERVAL_MS: u64 = 150;
