//! Bit-Fast mobile bridge.
//!
//! The Flutter app never touches sockets, chunking, hashing or file contents in
//! Dart. It sends a pairing string (from a QR code) plus paths or OS file
//! descriptors into this crate, and polls small progress structs back out.
//!
//! Two layers live here:
//!
//! * [`client`] - the safe Rust API ([`MobileClient`](client::MobileClient)),
//!   which is what the Rust tests drive directly.
//! * [`capi`] - the `extern "C"` surface Flutter binds to through `dart:ffi`.
//!   It is deliberately narrow: strings and scalars in, opaque handles out, and
//!   **no byte arrays ever cross the boundary** - file contents stay in Rust.
//!
//! `flutter_rust_bridge` can generate bindings over [`client`]; the C ABI is
//! kept stable and hand-written so the app also builds when codegen is not
//! available in the build environment (see `docs/MOBILE.md`).

pub mod capi;
pub mod client;
pub mod error;
pub mod http;

pub use client::{MobileClient, PairPhase, TransferKind, TransferProgress, TransferStatus};
pub use error::{FfiError, Result};

/// ABI version of the C surface. Bumped whenever a struct layout changes.
pub const FFI_ABI_VERSION: u32 = 1;
