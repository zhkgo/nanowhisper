use anyhow::Result;
use rusqlite::Connection;
use rusqlite_migration::{Migrations, M};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;

static MIGRATIONS: &[M] = &[
    M::up(
        "CREATE TABLE IF NOT EXISTS transcriptions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            text TEXT NOT NULL,
            model TEXT NOT NULL,
            timestamp INTEGER NOT NULL,
            duration_ms INTEGER
        );",
    ),
    M::up("ALTER TABLE transcriptions ADD COLUMN audio_path TEXT;"),
    // v0.1.32 added this nullable timestamp. Keep the migration number aligned
    // so databases previously opened by that version remain readable after an
    // upgrade or local rebuild.
    M::up("ALTER TABLE transcriptions ADD COLUMN started_at INTEGER;"),
];

#[derive(Debug, Clone, Serialize)]
pub struct HistoryEntry {
    pub id: i64,
    pub text: String,
    pub model: String,
    pub timestamp: i64,
    pub duration_ms: Option<i64>,
    pub audio_path: Option<String>,
}

pub struct HistoryManager {
    conn: Mutex<Connection>,
    data_dir: PathBuf,
}

impl HistoryManager {
    pub fn new() -> Result<Self> {
        let data_dir = crate::data_dir();
        std::fs::create_dir_all(&data_dir)?;

        // Also create audio dir
        let audio_dir = data_dir.join("audio");
        std::fs::create_dir_all(&audio_dir)?;

        let db_path = data_dir.join("history.db");

        let mut conn = Connection::open(&db_path)?;
        let migrations = Migrations::new(MIGRATIONS.to_vec());
        migrations.to_latest(&mut conn)?;

        Ok(Self {
            conn: Mutex::new(conn),
            data_dir,
        })
    }

    pub fn audio_dir(&self) -> PathBuf {
        self.data_dir.join("audio")
    }

    pub fn add_entry(
        &self,
        text: &str,
        model: &str,
        duration_ms: Option<i64>,
        audio_path: Option<&str>,
    ) -> Result<HistoryEntry> {
        let conn = self.conn.lock().unwrap();
        let timestamp = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO transcriptions (text, model, timestamp, duration_ms, audio_path) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![text, model, timestamp, duration_ms, audio_path],
        )?;
        let id = conn.last_insert_rowid();
        Ok(HistoryEntry {
            id,
            text: text.to_string(),
            model: model.to_string(),
            timestamp,
            duration_ms,
            audio_path: audio_path.map(|s| s.to_string()),
        })
    }

    pub fn get_entry_by_id(&self, id: i64) -> Result<Option<HistoryEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, text, model, timestamp, duration_ms, audio_path FROM transcriptions WHERE id = ?1",
        )?;
        let entry = stmt
            .query_row([id], |row| {
                Ok(HistoryEntry {
                    id: row.get(0)?,
                    text: row.get(1)?,
                    model: row.get(2)?,
                    timestamp: row.get(3)?,
                    duration_ms: row.get(4)?,
                    audio_path: row.get(5)?,
                })
            })
            .ok();
        Ok(entry)
    }

    pub fn update_entry(&self, id: i64, text: &str, model: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let timestamp = chrono::Utc::now().timestamp();
        conn.execute(
            "UPDATE transcriptions SET text = ?1, model = ?2, timestamp = ?3 WHERE id = ?4",
            rusqlite::params![text, model, timestamp, id],
        )?;
        Ok(())
    }

    pub fn get_entries(&self) -> Result<Vec<HistoryEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, text, model, timestamp, duration_ms, audio_path FROM transcriptions ORDER BY timestamp DESC",
        )?;
        let entries = stmt
            .query_map([], |row| {
                Ok(HistoryEntry {
                    id: row.get(0)?,
                    text: row.get(1)?,
                    model: row.get(2)?,
                    timestamp: row.get(3)?,
                    duration_ms: row.get(4)?,
                    audio_path: row.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(entries)
    }

    pub fn delete_entry(&self, id: i64) -> Result<()> {
        // Also delete audio file if exists
        let conn = self.conn.lock().unwrap();
        let audio_path: Option<String> = conn
            .query_row(
                "SELECT audio_path FROM transcriptions WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .ok()
            .flatten();
        if let Some(path) = audio_path {
            let _ = std::fs::remove_file(&path);
        }
        conn.execute("DELETE FROM transcriptions WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn clear_all(&self) -> Result<()> {
        // Delete all audio files
        let audio_dir = self.audio_dir();
        if audio_dir.exists() {
            let _ = std::fs::remove_dir_all(&audio_dir);
            let _ = std::fs::create_dir_all(&audio_dir);
        }
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM transcriptions", [])?;
        Ok(())
    }

    /// Enforce history limit by deleting oldest entries (FIFO)
    /// Returns the number of entries deleted
    pub fn enforce_limit(&self, limit: u32) -> Result<usize> {
        if limit == 0 {
            return Ok(0); // 0 means unlimited
        }
        
        let conn = self.conn.lock().unwrap();
        
        // Get count of entries
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM transcriptions",
            [],
            |row| row.get(0),
        )?;
        
        if count <= limit as i64 {
            return Ok(0);
        }
        
        let to_delete = count - limit as i64;
        
        // Get IDs and audio paths of oldest entries to delete
        let mut stmt = conn.prepare(
            "SELECT id, audio_path FROM transcriptions ORDER BY timestamp ASC LIMIT ?1",
        )?;
        let entries: Vec<(i64, Option<String>)> = stmt
            .query_map([to_delete], |row| Ok((row.get(0)?, row.get(1)?)))?
            .filter_map(|r| r.ok())
            .collect();
        
        // Delete audio files
        for (_, audio_path) in &entries {
            if let Some(path) = audio_path {
                let _ = std::fs::remove_file(path);
            }
        }
        
        // Delete from database
        let ids: Vec<i64> = entries.iter().map(|(id, _)| *id).collect();
        if !ids.is_empty() {
            let placeholders: String = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let sql = format!("DELETE FROM transcriptions WHERE id IN ({})", placeholders);
            let params: Vec<&dyn rusqlite::ToSql> = ids.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            conn.execute(&sql, params.as_slice())?;
        }
        
        Ok(entries.len())
    }
}
