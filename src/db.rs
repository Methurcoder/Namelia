//! Local SQLite store: file identity (inode), original names, rename/convert history,
//! optional OCR and search embeddings, and user feedback for SFT.
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Db {
    conn: Connection,
    files_gen: AtomicU64,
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
             CREATE TABLE IF NOT EXISTS search_vectors(
               file_id INTEGER PRIMARY KEY, input_key BLOB NOT NULL, vector BLOB NOT NULL);
             CREATE TRIGGER IF NOT EXISTS clear_search_vector AFTER DELETE ON files
               BEGIN DELETE FROM search_vectors WHERE file_id=old.id; END;
             CREATE TABLE IF NOT EXISTS history(
               id INTEGER PRIMARY KEY, file_id INTEGER NOT NULL, action TEXT NOT NULL,
               from_path TEXT NOT NULL, to_path TEXT NOT NULL, backup_path TEXT,
               ts INTEGER NOT NULL, undone INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS feedback(
               id INTEGER PRIMARY KEY, task TEXT NOT NULL, payload TEXT NOT NULL, ts INTEGER NOT NULL);",
        )?;
        Ok(Self {
            conn,
            files_gen: AtomicU64::new(1),
        })
    }

    fn bump_files(&self) {
        self.files_gen.fetch_add(1, Ordering::Relaxed);
    }

    /// Generation stamp combining in-connection `files` mutations and SQLite `PRAGMA data_version`
    /// (which bumps on commits from any other connection/process).
    pub fn files_stamp(&self) -> Result<(u64, i64)> {
        let dv: i64 = self.conn.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        Ok((self.files_gen.load(Ordering::Relaxed), dv))
    }

    pub fn search_vectors(&self) -> Result<std::collections::HashMap<i64, ([u8; 32], Vec<f32>)>> {
        let mut statement = self.conn.prepare("SELECT file_id, input_key, vector FROM search_vectors")?;
        let mut rows = statement.query([])?;
        let mut vectors = std::collections::HashMap::new();
        while let Some(row) = rows.next()? {
            let key: Vec<u8> = row.get(1)?;
            let vector: Vec<u8> = row.get(2)?;
            if let Ok(key) = key.try_into() {
                if vector.len() == 384 * 4 {
                    let decoded: Vec<_> = vector.chunks_exact(4)
                        .map(|v| f32::from_le_bytes(v.try_into().unwrap())).collect();
                    if decoded.iter().all(|v| v.is_finite()) {
                        vectors.insert(row.get(0)?, (key, decoded));
                    }
                }
            }
        }
        Ok(vectors)
    }

    pub fn save_search_vectors(&mut self, entries: &[(i64, [u8; 32], Vec<f32>)]) -> Result<()> {
        let transaction = self.conn.transaction()?;
        {
            let mut statement = transaction.prepare(
                "INSERT OR REPLACE INTO search_vectors(file_id, input_key, vector)
                 SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM files WHERE id=?1)"
            )?;
            for (id, key, vector) in entries {
                let bytes: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
                statement.execute(params![id, key.as_slice(), bytes])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Record newly discovered baseline files in a single transaction. Returns count of newly inserted/relinked rows.
    pub fn record_baseline_batch(&mut self, entries: &[(PathBuf, u64, u64, i64)]) -> Result<usize> {
        if entries.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let mut count = 0;
        let ts = now();
        {
            let mut st_by_path = tx.prepare("SELECT 1 FROM files WHERE path=?1")?;
            let mut st_by_inode = tx.prepare("SELECT id, path FROM files WHERE dev=?1 AND inode=?2 AND btime=?3")?;
            let mut st_del_path = tx.prepare("DELETE FROM files WHERE path=?1 AND id<>?2")?;
            let mut st_set_path = tx.prepare("UPDATE files SET path=?1 WHERE id=?2")?;
            let mut st_insert = tx.prepare(
                "INSERT INTO files(path, dev, inode, btime, original_name, seen_at) VALUES(?1,?2,?3,?4,?5,?6)",
            )?;
            for (p, dev, ino, bt) in entries {
                let ps = s(p);
                if st_by_path.query_row([&ps], |_| Ok(())).optional()?.is_some() {
                    continue;
                }
                let existing_inode = st_by_inode
                    .query_row(params![*dev as i64, *ino as i64, *bt], |r| {
                        Ok((r.get::<_, i64>(0)?, PathBuf::from(r.get::<_, String>(1)?)))
                    })
                    .optional()?;
                match existing_inode {
                    Some((id, old_path)) if !old_path.exists() => {
                        st_del_path.execute(params![&ps, id])?;
                        st_set_path.execute(params![&ps, id])?;
                    }
                    _ => {
                        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        st_insert.execute(params![&ps, *dev as i64, *ino as i64, *bt, name, ts])?;
                    }
                }
                count += 1;
            }
        }
        tx.commit()?;
        if count > 0 {
            self.bump_files();
        }
        Ok(count)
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
        self.bump_files();
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_path(&self, id: i64, p: &Path) -> Result<()> {
        self.conn
            .execute("DELETE FROM files WHERE path=?1 AND id<>?2", params![s(p), id])?;
        self.conn
            .execute("UPDATE files SET path=?1 WHERE id=?2", params![s(p), id])?;
        self.bump_files();
        Ok(())
    }

    pub fn update_identity(&self, id: i64, dev: u64, inode: u64, btime: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET dev=?1, inode=?2, btime=?3 WHERE id=?4",
            params![dev as i64, inode as i64, btime, id],
        )?;
        self.bump_files();
        Ok(())
    }

    pub fn set_auto_name(&self, id: i64, name: Option<&str>) -> Result<()> {
        self.conn
            .execute("UPDATE files SET auto_name=?1 WHERE id=?2", params![name, id])?;
        self.bump_files();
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
        self.bump_files();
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

    /// Estimate per-folder activity from recent search opens (`feedback`) and non-undone file operations (`history`).
    pub fn folder_hotness(&self) -> Result<std::collections::HashMap<PathBuf, f64>> {
        let mut scores: std::collections::HashMap<PathBuf, f64> = std::collections::HashMap::new();
        let now_ts = now();
        let decay = |ts: i64| -> f64 {
            let age_days = (now_ts - ts).max(0) as f64 / 86_400.0;
            1.0 / (1.0 + age_days / 14.0)
        };

        let mut st_fb = self
            .conn
            .prepare("SELECT payload, ts FROM feedback WHERE task='search' ORDER BY id DESC LIMIT 500")?;
        let mut rows_fb = st_fb.query([])?;
        while let Some(r) = rows_fb.next()? {
            let payload: String = r.get(0)?;
            let ts: i64 = r.get(1)?;
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&payload) {
                if let Some(opened) = v.get("opened").and_then(|x| x.as_str()) {
                    if let Some(parent) = Path::new(opened).parent().filter(|p| !p.as_os_str().is_empty()) {
                        *scores.entry(parent.to_path_buf()).or_default() += 3.0 * decay(ts);
                    }
                }
            }
        }

        let mut st_hist = self
            .conn
            .prepare("SELECT to_path, ts FROM history WHERE undone=0 ORDER BY id DESC LIMIT 500")?;
        let mut rows_hist = st_hist.query([])?;
        while let Some(r) = rows_hist.next()? {
            let to_path: String = r.get(0)?;
            let ts: i64 = r.get(1)?;
            if let Some(parent) = Path::new(&to_path).parent().filter(|p| !p.as_os_str().is_empty()) {
                *scores.entry(parent.to_path_buf()).or_default() += 1.5 * decay(ts);
            }
        }

        Ok(scores)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_batch_inserts_skips_and_relinks() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Db::open(&dir.path().join("test.sqlite")).unwrap();
        let p1 = dir.path().join("a.png");
        let p2 = dir.path().join("b.png");
        std::fs::write(&p1, b"1").unwrap();
        let inserted = db
            .record_baseline_batch(&[(p1.clone(), 1, 100, 10), (p2.clone(), 1, 101, 10)])
            .unwrap();
        assert_eq!(inserted, 2);
        // Repeating the same paths skips them.
        assert_eq!(
            db.record_baseline_batch(&[(p1.clone(), 1, 100, 10), (p2.clone(), 1, 101, 10)])
                .unwrap(),
            0
        );
        // p2 did not exist on disk -> moving inode 101 to p2_moved relinks the row.
        let p2_moved = dir.path().join("b_moved.png");
        assert_eq!(db.record_baseline_batch(&[(p2_moved.clone(), 1, 101, 10)]).unwrap(), 1);
        assert!(db.by_path(&p2).unwrap().is_none());
        assert!(db.by_path(&p2_moved).unwrap().is_some());
        assert_eq!(db.counts().unwrap().0, 2);
    }

    #[test]
    fn folder_hotness_weights_recent_opens_and_history() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("hot.sqlite")).unwrap();
        let active_dir = dir.path().join("active");
        let work_dir = dir.path().join("work");
        let undone_dir = dir.path().join("undone");

        let opened = active_dir.join("invoice.pdf");
        db.add_feedback(
            "search",
            &serde_json::json!({"query": "請求書", "opened": opened, "skipped": []}),
        )
        .unwrap();

        let h_from = work_dir.join("IMG_0001.jpg");
        let h_to = work_dir.join("会議メモ.jpg");
        db.add_history(1, "rename", &h_from, &h_to, None).unwrap();

        let u_from = undone_dir.join("IMG_0002.jpg");
        let u_to = undone_dir.join("取り消し.jpg");
        let u_id = db.add_history(2, "rename", &u_from, &u_to, None).unwrap();
        db.mark_undone(u_id).unwrap();

        let hot = db.folder_hotness().unwrap();
        let active_score = hot.get(&active_dir).copied().unwrap_or(0.0);
        let work_score = hot.get(&work_dir).copied().unwrap_or(0.0);
        assert!(active_score > 2.9 && active_score <= 3.01, "active={active_score}");
        assert!(work_score > 1.4 && work_score <= 1.51, "work={work_score}");
        assert!(active_score > work_score);
        assert!(!hot.contains_key(&undone_dir));
    }
}
