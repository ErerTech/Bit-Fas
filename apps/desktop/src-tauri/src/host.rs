//! Desktop-side handle to the running LAN server.

use bitfast_server::{AppState, LanServer, SessionInfo};
use tokio::sync::Mutex;

/// Tauri managed state: at most one running session.
#[derive(Default)]
pub struct HostState {
    pub server: Mutex<Option<LanServer>>,
}

impl HostState {
    /// A clone of the running state, if a session is up.
    pub async fn app_state(&self) -> Option<AppState> {
        self.server
            .lock()
            .await
            .as_ref()
            .map(|server| server.state().clone())
    }

    pub async fn require(&self) -> Result<AppState, String> {
        self.app_state()
            .await
            .ok_or_else(|| "Start a sharing session first.".to_string())
    }
}
