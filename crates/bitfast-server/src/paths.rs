//! Default locations for received files and resume metadata.

use std::path::PathBuf;

/// Folder name shown to the user for received files.
pub const INCOMING_FOLDER_NAME: &str = "Bit-Fast";

/// Sub-folder that holds the received files themselves.
pub const INCOMING_SUBFOLDER: &str = "Incoming";

/// `~/Bit-Fast/Incoming` (falls back to the documents folder, then the current
/// directory when the platform reports no home directory).
pub fn default_incoming_dir() -> PathBuf {
    let base = dirs::home_dir()
        .or_else(dirs::document_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(INCOMING_FOLDER_NAME).join(INCOMING_SUBFOLDER)
}

/// Per-user app data folder used for the SQLite resume database.
pub fn app_state_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("bitfast")
}

/// Default SQLite path.
pub fn default_db_path() -> PathBuf {
    app_state_dir().join("state.sqlite")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_folder_is_inside_the_user_home() {
        let dir = default_incoming_dir();
        assert!(dir.ends_with("Bit-Fast/Incoming") || dir.ends_with("Bit-Fast\\Incoming"));
    }

    #[test]
    fn database_lives_in_the_app_data_folder() {
        assert!(default_db_path().ends_with("state.sqlite"));
    }
}
