//! Local SQLite store: file identity (inode), original names, rename/convert history,
//! raw OCR text (optional) and user feedback for SFT. No summaries or embeddings are stored.
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};

pub struct Db {
    conn: Connection,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct FileRow {
    pub id: i64,
    pub path: PathBuf,
    pub dev: u64,
    pub inode: u64,
    pub btime: i64,
    pub hash: Option<String>,
    pub kind: Option<String>,
    pub original_name: String,
    pub auto_name: Option<String>,
    pub ocr_text: Option<String>,
    pub naming_ctx: Option<String>,
    pub analyzed_at: Option<i64>,
    pub capture_date: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HistoryRow {
    pub id: i64,
    pub file_id: i64,
    pub action: String,
    pub from_path: PathBuf,
    pub to_path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub ts: i64,
    pub undone: bool,
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

const FILE_COLS: &str = "id, path, dev, inode, btime, hash, kind, original_name, auto_name, ocr_text, naming_ctx, analyzed_at, capture_date";

fn file_row(r: &Row) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        dev: r.get::<_, i64>(2)? as u64,
        inode: r.get::<_, i64>(3)? as u64,
        btime: r.get(4)?,
        hash: r.get(5)?,
        kind: r.get(6)?,
        original_name: r.get(7)?,
        auto_name: r.get(8)?,
        ocr_text: r.get(9)?,
        naming_ctx: r.get(10)?,
        analyzed_at: r.get(11)?,
        capture_date: r.get(12)?,
    })
}

fn hist_row(r: &Row) -> rusqlite::Result<HistoryRow> {
    Ok(HistoryRow {
        id: r.get(0)?,
        file_id: r.get(1)?,
        action: r.get(2)?,
        from_path: PathBuf::from(r.get::<_, String>(3)?),
        to_path: PathBuf::from(r.get::<_, String>(4)?),
        backup_path: r.get::<_, Option<String>>(5)?.map(PathBuf::from),
        ts: r.get(6)?,
        undone: r.get::<_, i64>(7)? != 0,
    })
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;
             CREATE TABLE IF NOT EXISTS files(
               id INTEGER PRIMARY KEY,
               path TEXT UNIQUE NOT NULL,
               dev INTEGER NOT NULL, inode INTEGER NOT NULL, btime INTEGER NOT NULL DEFAULT 0,
               hash TEXT, kind TEXT,
               original_name TEXT NOT NULL,
               auto_name TEXT, ocr_text TEXT, naming_ctx TEXT,
               analyzed_at INTEGER, capture_date TEXT,
               seen_at INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS files_inode ON files(dev, inode);
             CREATE INDEX IF NOT EXISTS files_hash ON files(hash);
             CREATE TABLE IF NOT EXISTS history(
               id INTEGER PRIMARY KEY, file_id INTEGER NOT NULL, action TEXT NOT NULL,
               from_path TEXT NOT NULL, to_path TEXT NOT NULL, backup_path TEXT,
               ts INTEGER NOT NULL, undone INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS feedback(
               id INTEGER PRIMARY KEY, task TEXT NOT NULL, payload TEXT NOT NULL, ts INTEGER NOT NULL);",
        )?;
        Ok(Self { conn })
    }

    pub fn by_path(&self, p: &Path) -> Result<Option<FileRow>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {FILE_COLS} FROM files WHERE path=?1"), [s(p)], file_row)
            .optional()?)
    }

    pub fn by_id(&self, id: i64) -> Result<Option<FileRow>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {FILE_COLS} FROM files WHERE id=?1"), [id], file_row)
            .optional()?)
    }

    pub fn by_inode(&self, dev: u64, inode: u64, btime: i64) -> Result<Option<FileRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FILE_COLS} FROM files WHERE dev=?1 AND inode=?2 AND btime=?3"),
                params![dev as i64, inode as i64, btime],
                file_row,
            )
            .optional()?)
    }

    pub fn by_hash(&self, hash: &str) -> Result<Vec<FileRow>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {FILE_COLS} FROM files WHERE hash=?1"))?;
        let rows = st.query_map([hash], file_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Record a file we have seen. Returns its row id.
    pub fn insert_seen(&self, p: &Path, dev: u64, inode: u64, btime: i64) -> Result<i64> {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.conn.execute("DELETE FROM files WHERE path=?1", [s(p)])?;
        self.conn.execute(
            "INSERT INTO files(path, dev, inode, btime, original_name, seen_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![s(p), dev as i64, inode as i64, btime, name, now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_path(&self, id: i64, p: &Path) -> Result<()> {
        self.conn
            .execute("DELETE FROM files WHERE path=?1 AND id<>?2", params![s(p), id])?;
        self.conn
            .execute("UPDATE files SET path=?1 WHERE id=?2", params![s(p), id])?;
        Ok(())
    }

    pub fn update_identity(&self, id: i64, dev: u64, inode: u64, btime: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET dev=?1, inode=?2, btime=?3 WHERE id=?4",
            params![dev as i64, inode as i64, btime, id],
        )?;
        Ok(())
    }

    pub fn set_auto_name(&self, id: i64, name: Option<&str>) -> Result<()> {
        self.conn
            .execute("UPDATE files SET auto_name=?1 WHERE id=?2", params![name, id])?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_analysis(
        &self,
        id: i64,
        hash: &str,
        kind: &str,
        ocr_text: Option<&str>,
        naming_ctx: Option<&str>,
        capture_date: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET hash=?1, kind=?2, ocr_text=?3, naming_ctx=?4, capture_date=?5, analyzed_at=?6 WHERE id=?7",
            params![hash, kind, ocr_text, naming_ctx, capture_date, now(), id],
        )?;
        Ok(())
    }

    pub fn all_files(&self) -> Result<Vec<FileRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {FILE_COLS} FROM files"))?;
        let rows = st.query_map([], file_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn add_history(
        &self,
        file_id: i64,
        action: &str,
        from: &Path,
        to: &Path,
        backup: Option<&Path>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO history(file_id, action, from_path, to_path, backup_path, ts) VALUES(?1,?2,?3,?4,?5,?6)",
            params![file_id, action, s(from), s(to), backup.map(s), now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn history(&self, limit: usize, include_undone: bool) -> Result<Vec<HistoryRow>> {
        let q = format!(
            "SELECT id, file_id, action, from_path, to_path, backup_path, ts, undone FROM history {} ORDER BY id DESC LIMIT ?1",
            if include_undone { "" } else { "WHERE undone=0" }
        );
        let mut st = self.conn.prepare(&q)?;
        let rows = st
            .query_map([limit as i64], hist_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn history_for_file(&self, file_id: i64) -> Result<Vec<HistoryRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, file_id, action, from_path, to_path, backup_path, ts, undone FROM history WHERE file_id=?1 AND undone=0 ORDER BY id DESC",
        )?;
        let rows = st
            .query_map([file_id], hist_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn mark_undone(&self, hid: i64) -> Result<()> {
        self.conn.execute("UPDATE history SET undone=1 WHERE id=?1", [hid])?;
        Ok(())
    }

    pub fn add_feedback(&self, task: &str, payload: &serde_json::Value) -> Result<()> {
        self.conn.execute(
            "INSERT INTO feedback(task, payload, ts) VALUES(?1,?2,?3)",
            params![task, payload.to_string(), now()],
        )?;
        Ok(())
    }

    pub fn feedback(&self) -> Result<Vec<(String, serde_json::Value)>> {
        let mut st = self.conn.prepare("SELECT task, payload FROM feedback ORDER BY id")?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .filter_map(|r| r.ok())
            .filter_map(|(t, p)| serde_json::from_str(&p).ok().map(|v| (t, v)))
            .collect();
        Ok(rows)
    }

    pub fn counts(&self) -> Result<(i64, i64, i64)> {
        let f = self.conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
        let h = self.conn.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))?;
        let b = self.conn.query_row("SELECT COUNT(*) FROM feedback", [], |r| r.get(0))?;
        Ok((f, h, b))
    }
}
