use std::io;

/// Errors returned by Bit-Fast core.
///
/// Every variant maps to a stable machine-readable code so the HTTP layer and
/// the desktop UI can show useful messages without leaking paths.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),

    #[error("storage error: {0}")]
    Db(String),

    #[error("invalid file name: {0}")]
    InvalidName(String),

    #[error("file name escapes the destination directory")]
    PathTraversal,

    #[error("unknown shared file")]
    UnknownFile,

    #[error("unknown upload")]
    UnknownUpload,

    #[error("no sharing session is running")]
    SessionStopped,

    #[error("the pairing code has expired")]
    PairingExpired,

    #[error("the pairing code is not valid")]
    PairingInvalid,

    #[error("too many pairing attempts, try again later")]
    TooManyAttempts,

    #[error("too many devices are waiting for approval")]
    TooManyDevices,

    #[error("device is not approved")]
    DeviceNotApproved,

    #[error("device request was denied")]
    DeviceDenied,

    #[error("chunk index {index} is out of range (upload has {total} chunks)")]
    ChunkOutOfRange { index: u32, total: u32 },

    #[error("chunk {index} has {actual} bytes but {expected} were expected")]
    ChunkLengthMismatch {
        index: u32,
        expected: u64,
        actual: u64,
    },

    #[error("upload needs {missing} more chunk(s) before it can complete")]
    ChunksMissing { missing: u32 },

    #[error("size mismatch: expected {expected} bytes on disk, found {actual}")]
    SizeMismatch { expected: u64, actual: u64 },

    #[error("checksum mismatch: expected {expected}, computed {actual}")]
    ChecksumMismatch { expected: String, actual: String },

    #[error("upload is in state '{0}' and cannot be modified")]
    UploadState(String),

    #[error("upload size {size} exceeds the {limit} byte limit")]
    UploadTooLarge { size: u64, limit: u64 },

    #[error("request rejected: {0}")]
    BadRequest(String),

    #[error("{0}")]
    Other(String),
}

impl CoreError {
    /// Stable, log-safe code for this error. Never contains paths or tokens.
    pub fn code(&self) -> &'static str {
        match self {
            CoreError::Io(_) => "io_error",
            CoreError::Db(_) => "storage_error",
            CoreError::InvalidName(_) => "invalid_name",
            CoreError::PathTraversal => "path_traversal",
            CoreError::UnknownFile => "unknown_file",
            CoreError::UnknownUpload => "unknown_upload",
            CoreError::SessionStopped => "session_stopped",
            CoreError::PairingExpired => "pairing_expired",
            CoreError::PairingInvalid => "pairing_invalid",
            CoreError::TooManyAttempts => "too_many_attempts",
            CoreError::TooManyDevices => "too_many_devices",
            CoreError::DeviceNotApproved => "device_not_approved",
            CoreError::DeviceDenied => "device_denied",
            CoreError::ChunkOutOfRange { .. } => "chunk_out_of_range",
            CoreError::ChunkLengthMismatch { .. } => "chunk_length_mismatch",
            CoreError::ChunksMissing { .. } => "chunks_missing",
            CoreError::SizeMismatch { .. } => "size_mismatch",
            CoreError::ChecksumMismatch { .. } => "checksum_mismatch",
            CoreError::UploadState(_) => "upload_state",
            CoreError::UploadTooLarge { .. } => "upload_too_large",
            CoreError::BadRequest(_) => "bad_request",
            CoreError::Other(_) => "error",
        }
    }

    /// User-facing message shown in the browser/desktop UI.
    pub fn public_message(&self) -> String {
        match self {
            CoreError::Io(err) => format!("local storage problem: {err}"),
            CoreError::Db(_) => "the transfer database reported an error".to_string(),
            other => other.to_string(),
        }
    }
}

impl From<rusqlite::Error> for CoreError {
    fn from(err: rusqlite::Error) -> Self {
        CoreError::Db(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;
