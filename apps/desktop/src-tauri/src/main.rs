// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Bit-Fast desktop host.
//!
//! The window is a thin shell: it sends paths, ids and settings to Rust and
//! receives progress snapshots. File bytes never cross the Tauri IPC boundary —
//! `bitfast-server` reads and writes them directly.

mod bridge;
mod commands;
mod host;

use host::HostState;
use tracing_subscriber::EnvFilter;

fn main() {
    let filter = EnvFilter::try_from_env("BITFAST_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(HostState::default())
        .invoke_handler(tauri::generate_handler![
            commands::list_network_addresses,
            commands::default_paths,
            commands::start_session,
            commands::stop_session,
            commands::session_info,
            commands::host_snapshot,
            commands::refresh_pairing_code,
            commands::share_files,
            commands::remove_shared_file,
            commands::approve_device,
            commands::deny_device,
            commands::revoke_device,
            commands::set_device_permissions,
            commands::approve_upload,
            commands::decline_upload,
            commands::cancel_upload,
            commands::set_auto_accept_uploads,
            commands::open_incoming_folder,
        ])
        .run(tauri::generate_context!())
        .expect("Bit-Fast failed to start");
}
