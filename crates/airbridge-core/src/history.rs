//! Persistent SQLite transfer history (`~/.local/share/airbridge/history.db`).

use crate::config::AppConfig;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryDirection {
    Incoming,
    Outgoing,
}

impl HistoryDirection {
    fn as_str(self) -> &'static str {
        match self {
            Self::Incoming => "incoming",
            Self::Outgoing => "outgoing",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "outgoing" => Self::Outgoing,
            _ => Self::Incoming,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryStatus {
    Completed,
    Failed,
    Declined,
    Cancelled,
}

impl HistoryStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "completed" => Self::Completed,
            "declined" => Self::Declined,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: i64,
    pub direction: HistoryDirection,
    pub peer_name: String,
    pub peer_model: String,
    pub summary_name: String,
    pub file_type: String,
    pub file_count: u32,
    pub total_bytes: u64,
    pub avg_speed_bps: u64,
    pub status: HistoryStatus,
    pub saved_paths: Vec<PathBuf>,
    pub error_message: Option<String>,
    pub transport: String,
    pub timestamp: DateTime<Utc>,
}

pub struct TransferHistory {
    conn: Connection,
}

impl TransferHistory {
    pub fn open_default() -> rusqlite::Result<Self> {
        let dir = AppConfig::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        Self::open(&dir.join("history.db"))
    }

    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS transfers (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                direction     TEXT NOT NULL,
                peer_name     TEXT NOT NULL,
                peer_model    TEXT NOT NULL,
                summary_name  TEXT NOT NULL,
                file_type     TEXT NOT NULL,
                file_count    INTEGER NOT NULL,
                total_bytes   INTEGER NOT NULL,
                avg_speed_bps INTEGER NOT NULL,
                status        TEXT NOT NULL,
                saved_paths   TEXT NOT NULL,
                error_message TEXT,
                transport     TEXT NOT NULL,
                timestamp     TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_transfers_ts ON transfers(timestamp DESC);",
        )?;
        Ok(Self { conn })
    }

    pub fn insert(&self, entry: &HistoryEntry) -> rusqlite::Result<i64> {
        let paths_json = serde_json::to_string(&entry.saved_paths).unwrap_or_else(|_| "[]".into());
        self.conn.execute(
            "INSERT INTO transfers (
                direction, peer_name, peer_model, summary_name, file_type,
                file_count, total_bytes, avg_speed_bps, status, saved_paths,
                error_message, transport, timestamp
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                entry.direction.as_str(),
                entry.peer_name,
                entry.peer_model,
                entry.summary_name,
                entry.file_type,
                entry.file_count as i64,
                entry.total_bytes as i64,
                entry.avg_speed_bps as i64,
                entry.status.as_str(),
                paths_json,
                entry.error_message,
                entry.transport,
                entry.timestamp.to_rfc3339(),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_recent(&self, limit: usize) -> rusqlite::Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, direction, peer_name, peer_model, summary_name, file_type,
                    file_count, total_bytes, avg_speed_bps, status, saved_paths,
                    error_message, transport, timestamp
             FROM transfers
             ORDER BY id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            let dir_s: String = row.get(1)?;
            let status_s: String = row.get(9)?;
            let paths_s: String = row.get(10)?;
            let ts_s: String = row.get(13)?;
            let saved_paths: Vec<PathBuf> = serde_json::from_str(&paths_s).unwrap_or_default();
            let timestamp = DateTime::parse_from_rfc3339(&ts_s)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            Ok(HistoryEntry {
                id: row.get(0)?,
                direction: HistoryDirection::parse(&dir_s),
                peer_name: row.get(2)?,
                peer_model: row.get(3)?,
                summary_name: row.get(4)?,
                file_type: row.get(5)?,
                file_count: row.get::<_, i64>(6)?.max(0) as u32,
                total_bytes: row.get::<_, i64>(7)?.max(0) as u64,
                avg_speed_bps: row.get::<_, i64>(8)?.max(0) as u64,
                status: HistoryStatus::parse(&status_s),
                saved_paths,
                error_message: row.get(11)?,
                transport: row.get(12)?,
                timestamp,
            })
        })?;
        rows.collect()
    }

    pub fn clear(&self) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM transfers", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_list_and_clear_history() {
        let dir = tempfile::tempdir().unwrap();
        let db = TransferHistory::open(&dir.path().join("history.db")).unwrap();
        let entry = HistoryEntry {
            id: 0,
            direction: HistoryDirection::Incoming,
            peer_name: "iPhone 13 mini".into(),
            peer_model: "iPhone14,4".into(),
            summary_name: "IMG_0042.HEIC".into(),
            file_type: "HEIC Image".into(),
            file_count: 1,
            total_bytes: 3_400_000,
            avg_speed_bps: 12_500_000,
            status: HistoryStatus::Completed,
            saved_paths: vec![PathBuf::from("/tmp/IMG_0042.HEIC")],
            error_message: None,
            transport: "Native AirDrop (AWDL)".into(),
            timestamp: Utc::now(),
        };
        let id = db.insert(&entry).unwrap();
        assert!(id > 0);
        let list = db.list_recent(10).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].summary_name, "IMG_0042.HEIC");
        assert_eq!(list[0].status, HistoryStatus::Completed);
        db.clear().unwrap();
        assert!(db.list_recent(10).unwrap().is_empty());
    }
}
