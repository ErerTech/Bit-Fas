//! The set of local files the host explicitly chose to share.
//!
//! Shared entries keep their path server-side only. Browsers receive opaque
//! ids and display metadata, so there is no way to ask for an arbitrary path.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::sanitize::mime_for_name;
use crate::tokens::{generate_id, now_ms};

/// What a browser is allowed to know about a shared file.
#[derive(Debug, Clone, Serialize)]
pub struct SharedFileView {
    pub id: String,
    /// Display name only (never a path).
    pub name: String,
    pub size_bytes: u64,
    pub mime: String,
    pub added_at_ms: u64,
}

/// What the host UI can see: same data plus the local path it picked.
#[derive(Debug, Clone, Serialize)]
pub struct SharedFileHostView {
    #[serde(flatten)]
    pub file: SharedFileView,
    pub path: String,
}

#[derive(Debug, Clone)]
struct SharedEntry {
    view: SharedFileView,
    path: PathBuf,
}

/// Thread-safe registry of shared files.
#[derive(Debug, Default)]
pub struct SharedRegistry {
    entries: RwLock<HashMap<String, SharedEntry>>,
    order: RwLock<Vec<String>>,
}

impl SharedRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Share one file the host picked in the file dialog.
    ///
    /// Directories are refused: folder sharing is future work, and silently
    /// recursing would expose files the host never selected.
    pub fn add_path(&self, path: &Path) -> Result<SharedFileHostView> {
        if self.len() >= crate::MAX_SHARED_FILES {
            return Err(CoreError::BadRequest(format!(
                "at most {} files can be shared in one session",
                crate::MAX_SHARED_FILES
            )));
        }
        let metadata = std::fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(CoreError::BadRequest(format!(
                "{} is not a regular file",
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("selection")
            )));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| CoreError::InvalidName("file has no usable name".to_string()))?
            .to_string();

        let view = SharedFileView {
            id: generate_id("file"),
            name: name.clone(),
            size_bytes: metadata.len(),
            mime: mime_for_name(&name).to_string(),
            added_at_ms: now_ms(),
        };

        let entry = SharedEntry {
            view: view.clone(),
            path: path.to_path_buf(),
        };
        let id = view.id.clone();
        {
            let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
            entries.insert(id.clone(), entry);
        }
        {
            let mut order = self.order.write().unwrap_or_else(|e| e.into_inner());
            order.push(id.clone());
        }

        Ok(SharedFileHostView {
            file: view,
            path: path.display().to_string(),
        })
    }

    /// All shared files, in the order the host added them.
    pub fn list(&self) -> Vec<SharedFileHostView> {
        let order = self.order.read().unwrap_or_else(|e| e.into_inner()).clone();
        let entries = self.entries.read().unwrap_or_else(|e| e.into_inner());
        order
            .iter()
            .filter_map(|id| entries.get(id))
            .map(|entry| SharedFileHostView {
                file: entry.view.clone(),
                path: entry.path.display().to_string(),
            })
            .collect()
    }

    /// Browser-safe listing.
    pub fn list_public(&self) -> Vec<SharedFileView> {
        self.list().into_iter().map(|entry| entry.file).collect()
    }

    /// Resolve an id for a download. Returns the display view and the real path.
    pub fn resolve(&self, id: &str) -> Option<(SharedFileView, PathBuf)> {
        let entries = self.entries.read().unwrap_or_else(|e| e.into_inner());
        entries
            .get(id)
            .map(|entry| (entry.view.clone(), entry.path.clone()))
    }

    pub fn remove(&self, id: &str) -> bool {
        let removed = {
            let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
            entries.remove(id).is_some()
        };
        if removed {
            let mut order = self.order.write().unwrap_or_else(|e| e.into_inner());
            order.retain(|existing| existing != id);
        }
        removed
    }

    pub fn clear(&self) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.order
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn len(&self) -> usize {
        self.entries.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn shares_and_lists_files() {
        let dir = tempfile::tempdir().unwrap();
        let registry = SharedRegistry::new();
        let path = temp_file(dir.path(), "report.pdf", b"hello");

        let added = registry.add_path(&path).unwrap();
        assert_eq!(added.file.name, "report.pdf");
        assert_eq!(added.file.size_bytes, 5);
        assert_eq!(added.file.mime, "application/pdf");
        assert_eq!(added.path, path.display().to_string());

        let listed = registry.list_public();
        assert_eq!(listed.len(), 1);
        // The public listing has no path field at all.
        let json = serde_json::to_string(&listed).unwrap();
        assert!(!json.contains(dir.path().to_str().unwrap()));
    }

    #[test]
    fn ids_resolve_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let registry = SharedRegistry::new();
        let file = registry
            .add_path(&temp_file(dir.path(), "a.txt", b"123"))
            .unwrap();

        let (view, path) = registry.resolve(&file.file.id).unwrap();
        assert_eq!(view.name, "a.txt");
        assert!(path.exists());
        assert!(registry.resolve("file_does_not_exist").is_none());

        assert!(registry.remove(&file.file.id));
        assert!(!registry.remove(&file.file.id));
        assert!(registry.is_empty());
    }

    #[test]
    fn directories_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let registry = SharedRegistry::new();
        assert!(registry.add_path(dir.path()).is_err());
    }

    #[test]
    fn missing_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let registry = SharedRegistry::new();
        assert!(registry.add_path(&dir.path().join("nope.bin")).is_err());
        assert!(registry.is_empty());
    }

    #[test]
    fn clear_drops_everything() {
        let dir = tempfile::tempdir().unwrap();
        let registry = SharedRegistry::new();
        registry
            .add_path(&temp_file(dir.path(), "a.txt", b"1"))
            .unwrap();
        registry
            .add_path(&temp_file(dir.path(), "b.txt", b"2"))
            .unwrap();
        assert_eq!(registry.len(), 2);
        registry.clear();
        assert!(registry.is_empty());
        assert!(registry.list().is_empty());
    }
}
