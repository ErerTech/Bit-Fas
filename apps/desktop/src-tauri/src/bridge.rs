//! Forwards host events to the webview as Tauri events.
//!
//! Only lightweight JSON snapshots travel (ids, names, sizes, measured speeds).
//! File contents never pass through here.

use bitfast_core::events::HostEvent;
use bitfast_server::AppState;
use tauri::{AppHandle, Emitter};

/// Event name the React app listens on.
pub const EVENT_NAME: &str = "bitfast://event";

/// Start forwarding events for one session. Ends when the session stops.
pub fn forward_events(app: AppHandle, state: AppState) {
    tauri::async_runtime::spawn(async move {
        let mut receiver = state.subscribe();
        loop {
            match receiver.recv().await {
                Ok(event) => {
                    let stopped = matches!(event, HostEvent::SessionStopped { .. });
                    if let Err(err) = app.emit(EVENT_NAME, &event) {
                        tracing::warn!(error = %err, "could not forward a host event");
                    }
                    if stopped {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    // Progress events are intentionally lossy; the UI also polls.
                    tracing::debug!(skipped, "host event stream lagged");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}
