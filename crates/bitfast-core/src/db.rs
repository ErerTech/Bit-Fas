//! SQLite persistence for upload / resume metadata.
//!
//! Only metadata lives here: names, sizes, chunk maps, staging paths and
//! checksums. Never file contents, never device tokens.
//!
//! The connection is guarded by a `std::sync::Mutex` and every statement is
//! short, so blocking the async runtime for a few microseconds is acceptable
//! and much simpler than a thread-pool-per-query design.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::Result;
use crate::tokens::now_ms;

/// One upload record. `status` holds a value from the upload state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadRow {
    pub id: String,
    pub device_id: String,
    pub device_key: String,
    pub device_name: String,
    pub original_name: String,
    pub chunk_size: u64,
    /// Declared size, in bytes.
    pub size_bytes: u64,
    pub part_path: String,
    pub incoming_dir: String,
    pub status: String,
    /// Compact completed-chunk map (`"0-12,14"`).
    pub chunk_map: String,
    /// Name the file received once it completed.
    pub final_name: Option<String>,
    pub checksum: Option<String>,
    /// Client-generated key that lets a resume find this upload again.
    pub resume_key: Option<String>,
    /// Optional checksum the client promised before sending.
    pub expected_checksum: Option<String>,
    pub error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA busy_timeout = 5000;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS uploads (
    id                TEXT PRIMARY KEY NOT NULL,
    device_id         TEXT NOT NULL,
    device_key        TEXT NOT NULL,
    device_name       TEXT NOT NULL DEFAULT '',
    original_name     TEXT NOT NULL,
    chunk_size        INTEGER NOT NULL,
    size_bytes        INTEGER NOT NULL,
    part_path         TEXT NOT NULL,
    incoming_dir      TEXT NOT NULL,
    status            TEXT NOT NULL,
    chunk_map         TEXT NOT NULL DEFAULT '',
    final_name        TEXT,
    checksum          TEXT,
    resume_key        TEXT,
    expected_checksum TEXT,
    error             TEXT,
    created_at_ms     INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_uploads_status ON uploads(status);
CREATE INDEX IF NOT EXISTS idx_uploads_resume ON uploads(device_key, size_bytes, resume_key);

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
"#;

/// Handle to the metadata database.
#[derive(Debug)]
pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    /// Open (or create) the database at `path`, creating parent folders.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// In-memory database, used by tests and by `--ephemeral` dev runs.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub fn insert_upload(&self, row: &UploadRow) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            r#"INSERT INTO uploads (
                   id, device_id, device_key, device_name, original_name, chunk_size, size_bytes,
                   part_path, incoming_dir, status, chunk_map, final_name, checksum, resume_key,
                   expected_checksum, error, created_at_ms, updated_at_ms
               ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)"#,
            params![
                row.id,
                row.device_id,
                row.device_key,
                row.device_name,
                row.original_name,
                to_i64(row.chunk_size),
                to_i64(row.size_bytes),
                row.part_path,
                row.incoming_dir,
                row.status,
                row.chunk_map,
                row.final_name,
                row.checksum,
                row.resume_key,
                row.expected_checksum,
                row.error,
                row.created_at_ms,
                row.updated_at_ms,
            ],
        )?;
        Ok(())
    }

    pub fn update_upload(&self, row: &UploadRow) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            r#"UPDATE uploads SET
                   device_id = ?2, device_key = ?3, device_name = ?4, original_name = ?5,
                   chunk_size = ?6, size_bytes = ?7, part_path = ?8, incoming_dir = ?9,
                   status = ?10, chunk_map = ?11, final_name = ?12, checksum = ?13,
                   resume_key = ?14, expected_checksum = ?15, error = ?16, updated_at_ms = ?17
               WHERE id = ?1"#,
            params![
                row.id,
                row.device_id,
                row.device_key,
                row.device_name,
                row.original_name,
                to_i64(row.chunk_size),
                to_i64(row.size_bytes),
                row.part_path,
                row.incoming_dir,
                row.status,
                row.chunk_map,
                row.final_name,
                row.checksum,
                row.resume_key,
                row.expected_checksum,
                row.error,
                now_ms() as i64,
            ],
        )?;
        Ok(())
    }

    /// Persist just the chunk map (called after every accepted chunk).
    pub fn update_chunk_map(&self, id: &str, chunk_map: &str, status: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE uploads SET chunk_map = ?2, status = ?3, updated_at_ms = ?4 WHERE id = ?1",
            params![id, chunk_map, status, now_ms() as i64],
        )?;
        Ok(())
    }

    pub fn update_status(&self, id: &str, status: &str, error: Option<&str>) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE uploads SET status = ?2, error = ?3, updated_at_ms = ?4 WHERE id = ?1",
            params![id, status, error, now_ms() as i64],
        )?;
        Ok(())
    }

    pub fn get_upload(&self, id: &str) -> Result<Option<UploadRow>> {
        let conn = self.lock();
        let row = conn
            .query_row("SELECT * FROM uploads WHERE id = ?1", params![id], map_row)
            .optional()?;
        Ok(row)
    }

    /// Find an unfinished upload from the same device for a resumed transfer.
    pub fn find_resumable(
        &self,
        device_key: &str,
        size_bytes: u64,
        resume_key: &str,
    ) -> Result<Option<UploadRow>> {
        let conn = self.lock();
        let row = conn
            .query_row(
                r#"SELECT * FROM uploads
                   WHERE device_key = ?1
                     AND size_bytes = ?2
                     AND resume_key = ?3
                     AND status IN ('pending_approval', 'accepted', 'in_progress', 'interrupted')
                   ORDER BY updated_at_ms DESC
                   LIMIT 1"#,
                params![device_key, to_i64(size_bytes), resume_key],
                map_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Uploads that were still in flight, e.g. right before a host crash.
    pub fn list_incomplete(&self) -> Result<Vec<UploadRow>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            r#"SELECT * FROM uploads
               WHERE status IN ('pending_approval', 'accepted', 'in_progress', 'interrupted')
               ORDER BY updated_at_ms DESC"#,
        )?;
        let rows = statement
            .query_map([], map_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// All uploads, newest first (used by the host transfer list).
    pub fn list_uploads(&self, limit: usize) -> Result<Vec<UploadRow>> {
        let conn = self.lock();
        let mut statement =
            conn.prepare("SELECT * FROM uploads ORDER BY created_at_ms DESC, rowid DESC LIMIT ?1")?;
        let rows = statement
            .query_map(params![to_i64(limit as u64)], map_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Reset in-flight uploads to `interrupted` after a restart, so their chunk
    /// maps survive and the phone can resume instead of starting over.
    pub fn mark_interrupted(&self) -> Result<usize> {
        let conn = self.lock();
        let changed = conn.execute(
            r#"UPDATE uploads SET status = 'interrupted', updated_at_ms = ?1
               WHERE status IN ('accepted', 'in_progress')"#,
            params![now_ms() as i64],
        )?;
        Ok(changed)
    }

    pub fn delete_upload(&self, id: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute("DELETE FROM uploads WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Remove rows whose staging file is already gone and which never completed.
    pub fn drop_orphaned_incomplete(&self, choose: impl Fn(&UploadRow) -> bool) -> Result<usize> {
        let candidates = self.list_incomplete()?;
        let mut removed = 0;
        for row in candidates {
            if choose(&row) {
                self.delete_upload(&row.id)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock();
        let value = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(value)
    }
}

fn map_row(row: &Row<'_>) -> rusqlite::Result<UploadRow> {
    Ok(UploadRow {
        id: row.get("id")?,
        device_id: row.get("device_id")?,
        device_key: row.get("device_key")?,
        device_name: row.get("device_name")?,
        original_name: row.get("original_name")?,
        chunk_size: from_i64(row.get("chunk_size")?),
        size_bytes: from_i64(row.get("size_bytes")?),
        part_path: row.get("part_path")?,
        incoming_dir: row.get("incoming_dir")?,
        status: row.get("status")?,
        chunk_map: row.get("chunk_map")?,
        final_name: row.get("final_name")?,
        checksum: row.get("checksum")?,
        resume_key: row.get("resume_key")?,
        expected_checksum: row.get("expected_checksum")?,
        error: row.get("error")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn to_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

fn from_i64(value: i64) -> u64 {
    value.max(0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_row(id: &str, status: &str) -> UploadRow {
        UploadRow {
            id: id.to_string(),
            device_id: "dev_1".to_string(),
            device_key: "device-key-1234".to_string(),
            device_name: "Pixel".to_string(),
            original_name: "movie.mp4".to_string(),
            chunk_size: 8 * 1024 * 1024,
            size_bytes: 42 * 1024 * 1024,
            part_path: "/tmp/x.part".to_string(),
            incoming_dir: "/tmp/Incoming".to_string(),
            status: status.to_string(),
            chunk_map: "0-1".to_string(),
            final_name: None,
            checksum: None,
            resume_key: Some("resume-abc".to_string()),
            expected_checksum: None,
            error: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn insert_and_read_back() {
        let db = Db::open_in_memory().unwrap();
        let row = sample_row("up_1", "accepted");
        db.insert_upload(&row).unwrap();
        let loaded = db.get_upload("up_1").unwrap().unwrap();
        assert_eq!(loaded, row);
        assert!(db.get_upload("up_missing").unwrap().is_none());
    }

    #[test]
    fn chunk_map_updates_persist() {
        let db = Db::open_in_memory().unwrap();
        db.insert_upload(&sample_row("up_1", "accepted")).unwrap();
        db.update_chunk_map("up_1", "0-2", "in_progress").unwrap();
        let loaded = db.get_upload("up_1").unwrap().unwrap();
        assert_eq!(loaded.chunk_map, "0-2");
        assert_eq!(loaded.status, "in_progress");
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let db = Db::open_in_memory().unwrap();
        let row = sample_row("up_1", "accepted");
        db.insert_upload(&row).unwrap();
        assert!(db.insert_upload(&row).is_err());
    }

    #[test]
    fn resumable_lookup_matches_device_size_and_key() {
        let db = Db::open_in_memory().unwrap();
        db.insert_upload(&sample_row("up_1", "interrupted"))
            .unwrap();

        let found = db
            .find_resumable("device-key-1234", 42 * 1024 * 1024, "resume-abc")
            .unwrap()
            .unwrap();
        assert_eq!(found.id, "up_1");

        assert!(db
            .find_resumable("other-key-9999", 42 * 1024 * 1024, "resume-abc")
            .unwrap()
            .is_none());
        assert!(db
            .find_resumable("device-key-1234", 7, "resume-abc")
            .unwrap()
            .is_none());
        assert!(db
            .find_resumable("device-key-1234", 42 * 1024 * 1024, "other-key")
            .unwrap()
            .is_none());
    }

    #[test]
    fn completed_uploads_are_not_resumable() {
        let db = Db::open_in_memory().unwrap();
        db.insert_upload(&sample_row("up_1", "completed")).unwrap();
        assert!(db
            .find_resumable("device-key-1234", 42 * 1024 * 1024, "resume-abc")
            .unwrap()
            .is_none());
    }

    #[test]
    fn restart_marks_in_flight_uploads_interrupted() {
        let db = Db::open_in_memory().unwrap();
        db.insert_upload(&sample_row("up_1", "in_progress"))
            .unwrap();
        db.insert_upload(&sample_row("up_2", "pending_approval"))
            .unwrap();
        db.insert_upload(&sample_row("up_3", "completed")).unwrap();

        let changed = db.mark_interrupted().unwrap();
        assert_eq!(changed, 1);
        assert_eq!(
            db.get_upload("up_1").unwrap().unwrap().status,
            "interrupted"
        );
        assert_eq!(
            db.get_upload("up_2").unwrap().unwrap().status,
            "pending_approval"
        );
        assert_eq!(db.get_upload("up_3").unwrap().unwrap().status, "completed");
        assert_eq!(db.list_incomplete().unwrap().len(), 2);
    }

    #[test]
    fn settings_round_trip() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.get_setting("incoming_dir").unwrap().is_none());
        db.set_setting("incoming_dir", "/home/me/Bit-Fast/Incoming")
            .unwrap();
        db.set_setting("incoming_dir", "/tmp/Incoming").unwrap();
        assert_eq!(
            db.get_setting("incoming_dir").unwrap().as_deref(),
            Some("/tmp/Incoming")
        );
    }

    #[test]
    fn file_backed_database_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bitfast.sqlite");
        {
            let db = Db::open(&path).unwrap();
            db.insert_upload(&sample_row("up_1", "in_progress"))
                .unwrap();
        }
        let db = Db::open(&path).unwrap();
        db.mark_interrupted().unwrap();
        let row = db.get_upload("up_1").unwrap().unwrap();
        assert_eq!(row.status, "interrupted");
        assert_eq!(row.chunk_map, "0-1");
    }
}
