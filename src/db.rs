//! Local SQLite store: file identity (inode), original names, rename/convert history,
//! optional OCR and search embeddings, and user feedback for SFT.
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

const FILE_CHANGE_LIMIT: usize = 256;
const CONTENT_CANDIDATE_FILTER: &str =
    "analyzed_at IS NULL OR auto_name IS NULL OR ocr_text IS NULL";

#[derive(Default)]
struct FileChanges {
    generation: u64,
    entries: VecDeque<(u64, i64)>,
}

pub struct Db {
    conn: Connection,
    file_changes: RefCell<FileChanges>,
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

pub(crate) struct IndexCandidate {
    pub id: i64,
    pub path: PathBuf,
    pub kind: Option<String>,
    pub analyzed_at: Option<i64>,
    pub auto_named: bool,
    pub ocr_text: Option<String>,
    pub naming_ctx: Option<String>,
}

impl From<FileRow> for IndexCandidate {
    fn from(row: FileRow) -> Self {
        Self {
            id: row.id,
            path: row.path,
            kind: row.kind,
            analyzed_at: row.analyzed_at,
            auto_named: row.auto_name.is_some(),
            ocr_text: row.ocr_text,
            naming_ctx: row.naming_ctx,
        }
    }
}

/// A search that ended with the user opening a result (`Core::record_open`).
#[derive(Debug, Clone)]
pub struct SearchFind {
    pub query: String,
    pub opened: PathBuf,
    pub ts: i64,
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
        conn.execute_batch(&format!(
            "CREATE INDEX IF NOT EXISTS files_content_work ON files(id DESC)
             WHERE {CONTENT_CANDIDATE_FILTER};
             CREATE INDEX IF NOT EXISTS history_file_active ON history(file_id, id)
             WHERE undone=0;"
        ))?;
        #[cfg(windows)]
        conn.execute("UPDATE files SET btime=0 WHERE btime=-11644473600", [])?;
        Ok(Self {
            conn,
            file_changes: RefCell::default(),
        })
    }

    fn record_file_changes(&self, ids: impl IntoIterator<Item = i64>) {
        let mut changes = self.file_changes.borrow_mut();
        for id in ids {
            changes.generation += 1;
            let generation = changes.generation;
            changes.entries.push_back((generation, id));
            if changes.entries.len() > FILE_CHANGE_LIMIT {
                changes.entries.pop_front();
            }
        }
    }

    fn invalidate_file_changes(&self) {
        let mut changes = self.file_changes.borrow_mut();
        changes.generation += 1;
        changes.entries.clear();
    }

    /// The local generation covers this connection, and data_version covers other connections.
    pub fn files_stamp(&self) -> Result<(u64, i64)> {
        let dv: i64 = self.conn.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        Ok((self.file_changes.borrow().generation, dv))
    }

    /// Each cache keeps its own cursor. A gap in the bounded journal requires a full reload.
    pub(crate) fn changed_file_ids(&self, since: u64) -> Option<BTreeSet<i64>> {
        let changes = self.file_changes.borrow();
        if since > changes.generation
            || changes.generation - since > changes.entries.len() as u64
        {
            return None;
        }
        Some(changes.entries.iter().filter(|(generation, _)| *generation > since)
            .map(|(_, id)| *id).collect())
    }

    pub fn search_vectors(&self) -> Result<std::collections::HashMap<i64, ([u8; 32], Vec<f32>)>> {
        let mut vectors = std::collections::HashMap::new();
        self.visit_search_vectors(|id, key, vector| {
            vectors.insert(id, (key, vector.to_vec()));
        })?;
        Ok(vectors)
    }

    pub(crate) fn visit_search_vectors(
        &self, mut visit: impl FnMut(i64, [u8; 32], [f32; 384]),
    ) -> Result<()> {
        let mut statement = self.conn.prepare("SELECT file_id, input_key, vector FROM search_vectors")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let key: Vec<u8> = row.get(1)?;
            let vector: Vec<u8> = row.get(2)?;
            let Ok(key) = key.try_into() else { continue };
            if vector.len() != 384 * 4 {
                continue;
            }
            let mut decoded = [0.0; 384];
            for (value, bytes) in decoded.iter_mut().zip(vector.chunks_exact(4)) {
                *value = f32::from_le_bytes(bytes.try_into().unwrap());
            }
            if decoded.iter().all(|v| v.is_finite()) {
                visit(id, key, decoded);
            }
        }
        Ok(())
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
                    Some((id, old_path)) if !old_path.exists() || crate::fsutil::spelling_changed(&old_path, p) => {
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
            self.invalidate_file_changes();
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
        let tx = self.conn.unchecked_transaction()?;
        let removed: Option<i64> = tx.query_row(
            "DELETE FROM files WHERE path=?1 RETURNING id", [s(p)], |row| row.get(0),
        ).optional()?;
        tx.execute(
            "INSERT INTO files(path, dev, inode, btime, original_name, seen_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![s(p), dev as i64, inode as i64, btime, name, now()],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        self.record_file_changes(removed.into_iter().chain([id]));
        Ok(id)
    }

    pub fn set_path(&self, id: i64, p: &Path) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let removed: Option<i64> = tx.query_row(
            "DELETE FROM files WHERE path=?1 AND id<>?2 RETURNING id", params![s(p), id], |row| row.get(0),
        ).optional()?;
        tx.execute("UPDATE files SET path=?1 WHERE id=?2", params![s(p), id])?;
        tx.commit()?;
        self.record_file_changes(removed.into_iter().chain([id]));
        Ok(())
    }

    pub fn update_identity(&self, id: i64, dev: u64, inode: u64, btime: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET dev=?1, inode=?2, btime=?3 WHERE id=?4",
            params![dev as i64, inode as i64, btime, id],
        )?;
        self.record_file_changes([id]);
        Ok(())
    }

    /// An atomic save changed the inode at the same path. Keep the logical file's history.
    pub fn replace_identity(&self, id: i64, dev: u64, inode: u64, btime: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE files SET dev=?1, inode=?2, btime=?3, hash=NULL, ocr_text=NULL,
             naming_ctx=NULL, analyzed_at=NULL, capture_date=NULL WHERE id=?4",
            params![dev as i64, inode as i64, btime, id],
        )?;
        tx.execute("DELETE FROM search_vectors WHERE file_id=?1", [id])?;
        tx.commit()?;
        self.record_file_changes([id]);
        Ok(())
    }

    pub fn set_auto_name(&self, id: i64, name: Option<&str>) -> Result<()> {
        self.conn
            .execute("UPDATE files SET auto_name=?1 WHERE id=?2", params![name, id])?;
        self.record_file_changes([id]);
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
        self.record_file_changes([id]);
        Ok(())
    }

    pub fn all_files(&self) -> Result<Vec<FileRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {FILE_COLS} FROM files ORDER BY id"))?;
        let rows = st.query_map([], file_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn content_index_page(&self, before: Option<i64>) -> Result<Vec<IndexCandidate>> {
        let keyset = if before.is_some() { "AND id < ?1" } else { "" };
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT id, path, kind, analyzed_at, auto_name IS NOT NULL,
                    CASE WHEN kind='video' OR kind IS NULL THEN ocr_text
                         WHEN ocr_text IS NOT NULL THEN '' END,
                    CASE WHEN analyzed_at IS NOT NULL AND auto_name IS NULL THEN naming_ctx END
             FROM files WHERE ({CONTENT_CANDIDATE_FILTER}) {keyset} ORDER BY id DESC LIMIT 200"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(before), |row| {
            Ok(IndexCandidate {
                id: row.get(0)?,
                path: PathBuf::from(row.get::<_, String>(1)?),
                kind: row.get(2)?,
                analyzed_at: row.get(3)?,
                auto_named: row.get(4)?,
                ocr_text: row.get(5)?,
                naming_ctx: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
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

    #[cfg(feature = "gui")]
    pub(crate) fn history_entry(&self, id: i64) -> Result<Option<HistoryRow>> {
        Ok(self.conn.query_row(
            "SELECT id, file_id, action, from_path, to_path, backup_path, ts, undone FROM history WHERE id=?1",
            [id], hist_row,
        ).optional()?)
    }

    pub(crate) fn history_to_restore(&self, id: i64) -> Result<Vec<HistoryRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT h.id, h.file_id, h.action, h.from_path, h.to_path, h.backup_path, h.ts, h.undone
             FROM history AS target JOIN history AS h ON h.file_id=target.file_id
             WHERE target.id=?1 AND target.undone=0 AND h.id>=?1 AND h.undone=0 ORDER BY h.id DESC"
        )?;
        let rows = stmt.query_map([id], hist_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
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

    /// The most recent searches that ended with an opened result, newest first.
    pub fn search_finds(&self, limit: usize) -> Result<Vec<SearchFind>> {
        let mut st = self
            .conn
            .prepare("SELECT payload, ts FROM feedback WHERE task='search' ORDER BY id DESC LIMIT ?1")?;
        let rows = st
            .query_map([limit as i64], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .filter_map(|r| r.ok())
            .filter_map(|(payload, ts)| {
                let v: serde_json::Value = serde_json::from_str(&payload).ok()?;
                Some(SearchFind {
                    query: v.get("query")?.as_str()?.to_owned(),
                    opened: PathBuf::from(v.get("opened")?.as_str()?),
                    ts,
                })
            })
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
    fn atomic_replacement_keeps_history_and_resets_content_index() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Db::open(&dir.path().join("replaced.sqlite")).unwrap();
        let original = dir.path().join("IMG_0001.png");
        let renamed = dir.path().join("notes.png");
        let id = db.insert_seen(&original, 1, 10, 100).unwrap();
        db.set_path(id, &renamed).unwrap();
        db.set_auto_name(id, Some("notes.png")).unwrap();
        db.add_history(id, "rename", &original, &renamed, None).unwrap();
        db.set_analysis(id, "hash", "image", Some("old text"), Some("{}"), None).unwrap();
        db.save_search_vectors(&[(id, [0; 32], vec![0.5; 384])]).unwrap();
        db.replace_identity(id, 1, 11, 101).unwrap();

        let row = db.by_path(&renamed).unwrap().unwrap();
        assert_eq!((row.id, row.inode, row.btime), (id, 11, 101));
        assert_eq!(row.original_name, "IMG_0001.png");
        assert_eq!(row.auto_name.as_deref(), Some("notes.png"));
        assert!(row.ocr_text.is_none() && row.analyzed_at.is_none() && row.hash.is_none());
        assert!(!db.search_vectors().unwrap().contains_key(&id));
        assert_eq!(db.history(10, false).unwrap()[0].file_id, id);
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
