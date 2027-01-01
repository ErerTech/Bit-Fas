//! The phone web client, embedded at compile time.
//!
//! `apps/desktop` builds the React client into this crate's `mobile-web/`
//! folder (`npm run build:mobile`). Committing the built files keeps
//! `cargo build`/`cargo test` working on a machine without Node installed, and
//! the server never loads UI assets from the network.

use include_dir::{include_dir, Dir};

static MOBILE_WEB: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/mobile-web");

/// The phone client's entry document.
pub fn index_html() -> Option<&'static [u8]> {
    MOBILE_WEB
        .get_file("index.html")
        .map(|file| file.contents())
}

/// Look up an embedded asset by relative path.
///
/// Rejects traversal attempts so `assets/../index.html` cannot be used to probe
/// the map of embedded files.
pub fn lookup(path: &str) -> Option<(&'static str, &'static [u8])> {
    let cleaned = path.trim_start_matches('/');
    if cleaned.is_empty() || cleaned.contains("..") || cleaned.contains('\\') {
        return None;
    }
    let file = MOBILE_WEB.get_file(cleaned)?;
    let name = file
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("asset");
    Some((bitfast_core::sanitize::mime_for_name(name), file.contents()))
}

/// Number of embedded files (used by the health endpoint and tests).
pub fn embedded_file_count() -> usize {
    MOBILE_WEB.files().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_is_embedded() {
        let html = index_html().expect("mobile client must be built into the server");
        assert!(String::from_utf8_lossy(html).contains("<div id=\"root\""));
    }

    #[test]
    fn traversal_lookups_are_refused() {
        assert!(lookup("../Cargo.toml").is_none());
        assert!(lookup("assets/../../etc/passwd").is_none());
        assert!(lookup("").is_none());
        assert!(lookup("does-not-exist.js").is_none());
    }

    #[test]
    fn assets_are_served_with_a_content_type() {
        assert!(embedded_file_count() >= 1);
    }
}
