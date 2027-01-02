//! Errors that can cross the FFI boundary.
//!
//! Every variant maps to a stable [`FfiError::code`] so the Dart side can branch
//! on a small integer instead of parsing English messages. The message is for
//! humans and is never used for control flow.

use bitfast_core::CoreError;

/// Result type used throughout the bridge.
pub type Result<T> = std::result::Result<T, FfiError>;

/// Something went wrong on the Rust side of the bridge.
#[derive(Debug)]
pub enum FfiError {
    /// The pairing link did not parse, or was not a native (TLS) link.
    InvalidPairing(String),
    /// The host denied the device, or the session ended.
    NotPaired(String),
    /// The connection failed, timed out, or the TLS pin did not match.
    Transport(String),
    /// The host answered with an unexpected status or body.
    Host(String),
    /// A local file could not be read or written.
    Io(String),
    /// The transfer was cancelled by the user.
    Cancelled,
    /// Anything else, with a message worth showing.
    Other(String),
}

impl FfiError {
    /// Stable integer code for the Dart/Kotlin side.
    pub fn code(&self) -> i32 {
        match self {
            FfiError::InvalidPairing(_) => 1,
            FfiError::NotPaired(_) => 2,
            FfiError::Transport(_) => 3,
            FfiError::Host(_) => 4,
            FfiError::Io(_) => 5,
            FfiError::Cancelled => 6,
            FfiError::Other(_) => 7,
        }
    }

    /// Human readable message. No tokens, paths or file contents.
    pub fn message(&self) -> String {
        match self {
            FfiError::InvalidPairing(message)
            | FfiError::NotPaired(message)
            | FfiError::Transport(message)
            | FfiError::Host(message)
            | FfiError::Io(message)
            | FfiError::Other(message) => message.clone(),
            FfiError::Cancelled => "the transfer was cancelled".to_string(),
        }
    }
}

impl std::fmt::Display for FfiError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message())
    }
}

impl std::error::Error for FfiError {}

impl From<CoreError> for FfiError {
    fn from(err: CoreError) -> Self {
        match err {
            CoreError::PairingInvalid => FfiError::InvalidPairing(err.to_string()),
            CoreError::SessionStopped => FfiError::NotPaired(err.to_string()),
            CoreError::Io(io) => FfiError::Io(io.to_string()),
            other => FfiError::Other(other.to_string()),
        }
    }
}

impl From<std::io::Error> for FfiError {
    fn from(err: std::io::Error) -> Self {
        FfiError::Io(err.to_string())
    }
}
