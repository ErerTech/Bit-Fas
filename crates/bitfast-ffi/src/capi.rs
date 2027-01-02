//! The `extern "C"` surface the Flutter app binds to.
//!
//! Design rules, in the order they matter:
//!
//! 1. **No byte arrays cross the boundary.** Files are named by path or by OS
//!    file descriptor; the bytes are read and written by Rust.
//! 2. **No FFI call blocks for long.** Pairing, uploads and downloads run on the
//!    client's own tokio runtime; the app starts them and then polls small
//!    structs every 100-250 ms.
//! 3. **The UI thread owns no Rust memory.** Every pointer handed out here is
//!    freed with the matching `*_free` function, and only by the caller.
//!
//! Every fallible function returns an `int32_t`: `0` on success, a negative
//! [`BfError`](crate::error::FfiError) code otherwise, with the message available
//! from `bf_last_error`.

use std::ffi::{c_char, c_int, CStr, CString};
use std::path::PathBuf;

use crate::client::{ClientOptions, MobileClient, PairPhase};
use crate::error::FfiError;

/// A paired (or pairing) host session. Opaque to Dart.
pub struct BfClient {
    client: MobileClient,
}

/// One shared file on the host.
#[repr(C)]
pub struct BfFile {
    /// Opaque id; free with [`bf_file_list_free`].
    pub id: *mut c_char,
    /// Display name.
    pub name: *mut c_char,
    /// Size in bytes.
    pub size_bytes: u64,
    /// MIME type.
    pub mime: *mut c_char,
}

/// The host's shared-file list.
#[repr(C)]
pub struct BfFileList {
    /// Pointer to `count` [`BfFile`] entries.
    pub files: *mut BfFile,
    /// Number of entries.
    pub count: usize,
}

/// A transfer progress sample. Free with [`bf_progress_free`].
#[repr(C)]
pub struct BfProgress {
    /// Opaque transfer id.
    pub transfer_id: u64,
    /// Display name; free with [`bf_progress_free`].
    pub name: *mut c_char,
    /// `0` download, `1` upload.
    pub kind: c_int,
    /// `0` queued, `1` running, `2` paused, `3` completed, `4` failed, `5` cancelled.
    pub status: c_int,
    /// Bytes moved so far.
    pub transferred_bytes: u64,
    /// Expected total, `0` when unknown.
    pub total_bytes: u64,
    /// Measured throughput in bytes per second.
    pub bytes_per_sec: f64,
    /// Seconds remaining, negative when unknown.
    pub eta_seconds: f64,
    /// BLAKE3 hex, or null.
    pub checksum: *mut c_char,
    /// Error message, or null.
    pub error: *mut c_char,
}

fn to_c_string(value: &str) -> *mut c_char {
    match CString::new(value) {
        Ok(text) => text.into_raw(),
        // Interior NULs cannot survive; fall back to an empty string rather than
        // handing Dart a dangling pointer.
        Err(_) => CString::new("")
            .map(CString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
    }
}

fn to_c_string_opt(value: Option<&str>) -> *mut c_char {
    match value {
        Some(text) => to_c_string(text),
        None => std::ptr::null_mut(),
    }
}

/// Copy a C string into a Rust string. Null becomes `None`.
///
/// # Safety
/// `value` must be null or a valid NUL-terminated UTF-8 string.
unsafe fn from_c_string(value: *const c_char) -> Option<String> {
    if value.is_null() {
        return None;
    }
    Some(
        unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .to_string(),
    )
}

/// Free a string returned by this library.
///
/// # Safety
/// `value` must come from this library and must not be freed twice.
#[no_mangle]
pub unsafe extern "C" fn bf_string_free(value: *mut c_char) {
    if value.is_null() {
        return;
    }
    drop(unsafe { CString::from_raw(value) });
}

/// ABI version of this library, so the app can refuse a mismatched build.
#[no_mangle]
pub extern "C" fn bf_abi_version() -> u32 {
    crate::FFI_ABI_VERSION
}

/// Build a client from a pairing link.
///
/// The link must be the `bitfast://pair?...` form: the plain `http://` browser
/// link carries no certificate fingerprint and is rejected here on purpose.
///
/// # Safety
/// `link` must be a valid NUL-terminated UTF-8 string; `error` may be null.
#[no_mangle]
pub unsafe extern "C" fn bf_client_new(
    link: *const c_char,
    device_name: *const c_char,
    platform: *const c_char,
    error: *mut *mut c_char,
) -> *mut BfClient {
    let outcome = (|| {
        let link = unsafe { from_c_string(link) }
            .ok_or_else(|| FfiError::InvalidPairing("no pairing link was given".to_string()))?;
        let options = ClientOptions {
            device_name: unsafe { from_c_string(device_name) }
                .unwrap_or_else(|| "Bit-Fast phone".to_string()),
            platform: unsafe { from_c_string(platform) }
                .unwrap_or_else(|| std::env::consts::OS.to_string()),
            ..ClientOptions::default()
        };
        MobileClient::new(&link, options)
    })();

    match outcome {
        Ok(client) => Box::into_raw(Box::new(BfClient { client })),
        Err(err) => {
            write_error(error, &err);
            std::ptr::null_mut()
        }
    }
}

/// Start the pairing handshake. Returns immediately; poll [`bf_client_phase`].
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_start_pairing(client: *mut BfClient) -> c_int {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return -1;
    };
    client.client.start_pairing();
    0
}

/// Current pairing phase: `0` idle, `1` connecting, `2` waiting for approval,
/// `3` paired, `4` denied, `5` failed, `6` stopped.
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_phase(client: *mut BfClient) -> c_int {
    match unsafe { client.as_ref() } {
        Some(client) => client.client.phase().code(),
        None => PairPhase::Failed.code(),
    }
}

/// Host name once known, or null. Free with [`bf_string_free`].
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_host_name(client: *mut BfClient) -> *mut c_char {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return std::ptr::null_mut();
    };
    to_c_string_opt(client.client.host_name().as_deref())
}

/// Address the client is talking to (`ip:port`). Free with [`bf_string_free`].
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_address(client: *mut BfClient) -> *mut c_char {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return std::ptr::null_mut();
    };
    to_c_string(&client.client.address())
}

/// Pinned certificate fingerprint, hex. Free with [`bf_string_free`].
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_fingerprint(client: *mut BfClient) -> *mut c_char {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return std::ptr::null_mut();
    };
    to_c_string(&client.client.fingerprint())
}

/// Ask the host for its shared-file list again (non-blocking).
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_refresh_files(client: *mut BfClient) -> c_int {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return -1;
    };
    client.client.refresh_files();
    0
}

/// Snapshot of the shared-file list. Free with [`bf_file_list_free`].
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_files(client: *mut BfClient) -> *mut BfFileList {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let files = client.client.files();
    let mut entries: Vec<BfFile> = files
        .iter()
        .map(|file| BfFile {
            id: to_c_string(&file.id),
            name: to_c_string(&file.name),
            size_bytes: file.size_bytes,
            mime: to_c_string(&file.mime),
        })
        .collect();
    let list = BfFileList {
        files: entries.as_mut_ptr(),
        count: entries.len(),
    };
    std::mem::forget(entries);
    Box::into_raw(Box::new(list))
}

/// Free a list returned by [`bf_client_files`].
///
/// # Safety
/// `list` must come from [`bf_client_files`] and must not be freed twice.
#[no_mangle]
pub unsafe extern "C" fn bf_file_list_free(list: *mut BfFileList) {
    if list.is_null() {
        return;
    }
    let list = unsafe { Box::from_raw(list) };
    if !list.files.is_null() {
        let entries = unsafe { Vec::from_raw_parts(list.files, list.count, list.count) };
        for entry in entries {
            unsafe {
                bf_string_free(entry.id);
                bf_string_free(entry.name);
                bf_string_free(entry.mime);
            }
        }
    }
}

/// Queue a download of a shared file into `destination_path`.
///
/// Returns the transfer id, or `0` with the message in `error`.
///
/// # Safety
/// `client` must be alive; `file_id` and `destination_path` must be valid
/// NUL-terminated strings; `error` may be null.
#[no_mangle]
pub unsafe extern "C" fn bf_client_download(
    client: *mut BfClient,
    file_id: *const c_char,
    destination_path: *const c_char,
    error: *mut *mut c_char,
) -> u64 {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return 0;
    };
    let outcome = (|| {
        let file_id = unsafe { from_c_string(file_id) }
            .ok_or_else(|| FfiError::Other("no file was chosen".to_string()))?;
        let destination = unsafe { from_c_string(destination_path) }
            .ok_or_else(|| FfiError::Io("no destination folder was chosen".to_string()))?;
        client.client.download(&file_id, PathBuf::from(destination))
    })();
    match outcome {
        Ok(id) => id,
        Err(err) => {
            write_error(error, &err);
            0
        }
    }
}

/// Queue an upload of a local path.
///
/// # Safety
/// `client` must be alive; `path` must be a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn bf_client_send_path(
    client: *mut BfClient,
    path: *const c_char,
    error: *mut *mut c_char,
) -> u64 {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return 0;
    };
    let outcome = (|| {
        let path = unsafe { from_c_string(path) }
            .ok_or_else(|| FfiError::Io("no file was chosen".to_string()))?;
        client.client.send_path(PathBuf::from(path))
    })();
    match outcome {
        Ok(id) => id,
        Err(err) => {
            write_error(error, &err);
            0
        }
    }
}

/// Queue an upload of an OS file descriptor.
///
/// On Android this is the descriptor behind a SAF `content://` URI, on iOS the
/// descriptor of a security-scoped file. Rust takes ownership of the descriptor
/// and closes it when the transfer ends - the caller must not use it again.
///
/// # Safety
/// `fd` must be an open, readable descriptor owned by the caller; `name` must be
/// a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn bf_client_send_fd(
    client: *mut BfClient,
    fd: c_int,
    name: *const c_char,
    size_bytes: u64,
    error: *mut *mut c_char,
) -> u64 {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return 0;
    };
    if fd < 0 {
        write_error(
            error,
            &FfiError::Io("the file handle was already closed".to_string()),
        );
        return 0;
    }
    #[cfg(unix)]
    {
        use std::os::unix::io::FromRawFd;
        let name = unsafe { from_c_string(name) }.unwrap_or_else(|| "file".to_string());
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        match client.client.send_file(file, &name, size_bytes) {
            Ok(id) => id,
            Err(err) => {
                write_error(error, &err);
                0
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (fd, name, size_bytes);
        write_error(
            error,
            &FfiError::Other(
                "file descriptors are not supported on this platform; send the path instead"
                    .to_string(),
            ),
        );
        0
    }
}

/// Poll a transfer. Returns null for an unknown id.
///
/// # Safety
/// `client` must be alive; the result must be freed with [`bf_progress_free`].
#[no_mangle]
pub unsafe extern "C" fn bf_client_progress(client: *mut BfClient, id: u64) -> *mut BfProgress {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let Some(progress) = client.client.progress(id) else {
        return std::ptr::null_mut();
    };
    let kind = progress.kind.code();
    let status = progress.status.code();
    Box::into_raw(Box::new(BfProgress {
        transfer_id: progress.transfer_id,
        name: to_c_string(&progress.name),
        kind,
        status,
        transferred_bytes: progress.transferred_bytes,
        total_bytes: progress.total_bytes,
        bytes_per_sec: progress.bytes_per_sec,
        eta_seconds: progress.eta_seconds.unwrap_or(-1.0),
        checksum: to_c_string_opt(progress.checksum.as_deref()),
        error: to_c_string_opt(progress.error.as_deref()),
    }))
}

/// Free a progress struct returned by [`bf_client_progress`].
///
/// # Safety
/// `progress` must come from [`bf_client_progress`] and must not be freed twice.
#[no_mangle]
pub unsafe extern "C" fn bf_progress_free(progress: *mut BfProgress) {
    if progress.is_null() {
        return;
    }
    let progress = unsafe { Box::from_raw(progress) };
    unsafe {
        bf_string_free(progress.name);
        bf_string_free(progress.checksum);
        bf_string_free(progress.error);
    }
}

/// Pause a transfer (`1`), resume it (`2`) or cancel it (`3`).
///
/// Returns `0` on success, `-1` for an unknown client, `-2` for an unknown
/// transfer.
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_control(client: *mut BfClient, id: u64, action: c_int) -> c_int {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return -1;
    };
    let outcome = match action {
        1 => client.client.pause(id),
        2 => client.client.resume(id),
        3 => client.client.cancel(id),
        _ => return -3,
    };
    match outcome {
        Ok(()) => 0,
        Err(_) => -2,
    }
}

/// Last error message for this client, or null. Free with [`bf_string_free`].
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and still alive.
#[no_mangle]
pub unsafe extern "C" fn bf_client_last_error(client: *mut BfClient) -> *mut c_char {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return std::ptr::null_mut();
    };
    let message = client.client.last_error();
    to_c_string_opt(message.as_deref())
}

/// Close the client, cancelling its transfers. The pointer is invalid after this.
///
/// # Safety
/// `client` must be a pointer returned by [`bf_client_new`] and must not be used
/// again.
#[no_mangle]
pub unsafe extern "C" fn bf_client_free(client: *mut BfClient) {
    if client.is_null() {
        return;
    }
    let boxed = unsafe { Box::from_raw(client) };
    boxed.client.shutdown();
}

fn write_error(slot: *mut *mut c_char, err: &FfiError) {
    if slot.is_null() {
        return;
    }
    unsafe {
        *slot = to_c_string(&err.message());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_round_trip_and_free() {
        let text = to_c_string("bitfast");
        assert!(!text.is_null());
        let back = unsafe { from_c_string(text) }.unwrap();
        assert_eq!(back, "bitfast");
        unsafe { bf_string_free(text) };
    }

    #[test]
    fn a_browser_link_is_refused_with_a_code() {
        let link = CString::new("http://192.168.1.20:47823/#p=ABCD-EFGH-JKMN").unwrap();
        let mut error: *mut c_char = std::ptr::null_mut();
        let client = unsafe {
            bf_client_new(
                link.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                &mut error,
            )
        };
        assert!(client.is_null());
        let message = unsafe { from_c_string(error) }.unwrap_or_default();
        assert!(
            message.contains("fingerprint"),
            "unexpected message: {message}"
        );
        unsafe { bf_string_free(error) };
    }

    #[test]
    fn abi_version_is_stable() {
        assert_eq!(bf_abi_version(), 1);
    }

    /// The Dart mirrors in `apps/mobile/lib/src/bridge/bindings.dart` hard-code
    /// the same sizes (`BfFile` 32, `BfFileList` 16, `BfProgress` 80 on 64-bit).
    /// A field added on either side breaks one of the two tests.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn the_c_structs_have_the_layout_dart_mirrors() {
        use std::mem::{offset_of, size_of};

        assert_eq!(size_of::<BfFile>(), 32);
        assert_eq!(offset_of!(BfFile, id), 0);
        assert_eq!(offset_of!(BfFile, name), 8);
        assert_eq!(offset_of!(BfFile, size_bytes), 16);
        assert_eq!(offset_of!(BfFile, mime), 24);

        assert_eq!(size_of::<BfFileList>(), 16);
        assert_eq!(offset_of!(BfFileList, files), 0);
        assert_eq!(offset_of!(BfFileList, count), 8);

        assert_eq!(size_of::<BfProgress>(), 80);
        assert_eq!(offset_of!(BfProgress, transfer_id), 0);
        assert_eq!(offset_of!(BfProgress, name), 8);
        assert_eq!(offset_of!(BfProgress, kind), 16);
        assert_eq!(offset_of!(BfProgress, status), 20);
        assert_eq!(offset_of!(BfProgress, transferred_bytes), 24);
        assert_eq!(offset_of!(BfProgress, total_bytes), 32);
        assert_eq!(offset_of!(BfProgress, bytes_per_sec), 40);
        assert_eq!(offset_of!(BfProgress, eta_seconds), 48);
        assert_eq!(offset_of!(BfProgress, checksum), 56);
        assert_eq!(offset_of!(BfProgress, error), 64);
    }

    #[test]
    fn unknown_transfers_report_minus_two() {
        let link = CString::new("bitfast://pair?ip=192.168.1.20&port=47823&code=ABCDEFGHJKMN&fp=9f2c4a0b8d6e5c3f1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f7081").unwrap();
        let client = unsafe {
            bf_client_new(
                link.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
            )
        };
        assert!(!client.is_null());
        assert_eq!(unsafe { bf_client_control(client, 999, 1) }, -2);
        let progress = unsafe { bf_client_progress(client, 999) };
        assert!(progress.is_null());
        assert_eq!(unsafe { bf_client_phase(client) }, PairPhase::Idle.code());
        unsafe { bf_client_free(client) };
    }
}
