//! Shared application core: config, DB, model, and the file operations
//! (auto-naming, rename tracking, extension-change conversion, restore, feedback).
use crate::config::{self, Config};
use crate::convert::{self, Outcome};
use crate::db::{Db, FileRow, HistoryRow};
use crate::fsutil::{self, ext_of, name_of, rename_excl, stem_of, unique_path};
use crate::media::{self, Kind};
use crate::model::ModelManager;
use crate::namer::{self, NamingCtx, Proposal};
use crate::search::{self, Hit};
use anyhow::{bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

pub struct Core {
    cfg: RwLock<Config>,
    pub db: Mutex<Db>,
    pub model: ModelManager,
    pub titles: ModelManager,
    pub semantic: Arc<search::SemanticIndex>,
    pub paused: AtomicBool,
    pub reload: AtomicBool,
    pub stopping: AtomicBool,
    pub index_wake: AtomicBool,
    pub log: Mutex<Vec<String>>,
    /// Desktop UI hook: requests from other processes (Explorer menu, URLs) are delivered here.
    ui_sink: Mutex<Option<Box<dyn Fn(serde_json::Value) + Send>>>,
}

pub fn identity(p: &Path) -> Result<(u64, u64, i64)> {
    Ok(crate::platform::file_identity(p)?)
}

impl Core {
    pub fn new() -> Result<Self> {
        let cfg = Config::load()?;
        let db = Db::open(&config::db_path())?;
        Ok(Self {
            cfg: RwLock::new(cfg),
            db: Mutex::new(db),
            model: ModelManager::new(),
            titles: ModelManager::for_titles(),
            semantic: Arc::new(search::SemanticIndex::new()),
            paused: AtomicBool::new(false),
            reload: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            index_wake: AtomicBool::new(true),
            log: Mutex::new(Vec::new()),
            ui_sink: Mutex::new(None),
        })
    }

    pub fn set_ui_sink(&self, f: Box<dyn Fn(serde_json::Value) + Send>) {
        *self.ui_sink.lock().unwrap() = Some(f);
    }

    /// Forward a UI request to the desktop app in this process. False if there is none.
    pub fn send_ui(&self, req: serde_json::Value) -> bool {
        match self.ui_sink.lock().unwrap().as_ref() {
            Some(f) => {
                f(req);
                true
            }
            None => false,
        }
    }

    pub fn cfg(&self) -> Config {
        self.cfg.read().unwrap().clone()
    }

    pub fn set_cfg(&self, c: Config) -> Result<()> {
        c.save()?;
        *self.cfg.write().unwrap() = c;
        self.reload.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn trigger_content_index(&self) {
        self.index_wake.store(true, Ordering::Release);
    }

    pub fn reload_cfg(&self) -> Result<()> {
        *self.cfg.write().unwrap() = Config::load()?;
        self.reload.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn log(&self, msg: impl Into<String>) {
        let m = format!("{} {}", chrono::Local::now().format("%H:%M:%S"), msg.into());
        eprintln!("{m}");
        let mut l = self.log.lock().unwrap();
        l.push(m);
        let n = l.len();
        if n > 200 {
            l.drain(..n - 200);
        }
    }

    fn row_for(&self, path: &Path) -> Result<FileRow> {
        let db = self.db.lock().unwrap();
        if let Some(r) = db.by_path(path)? {
            return Ok(r);
        }
        let (dev, ino, bt) = identity(path)?;
        if let Some(r) = db.by_inode(dev, ino, bt)? {
            db.set_path(r.id, path)?;
            return Ok(db.by_id(r.id)?.unwrap());
        }
        let id = db.insert_seen(path, dev, ino, bt)?;
        Ok(db.by_id(id)?.unwrap())
    }

    // ------------------------------------------------------------------ naming

    /// Analyse a file and propose a name. Identical content already named => reuse that decision.
    pub fn propose(&self, path: &Path) -> Result<(Proposal, String)> {
        let cfg = self.cfg();
        let hash = media::hash_file(path)?;
        let japanese = cfg.japanese();
        let same_content = self.db.lock().unwrap().by_hash(&hash)?;
        let dup = same_content.iter()
            .filter(|r| r.path != path && r.auto_name.is_some())
            .find_map(|r| {
                let ctx = serde_json::from_str::<NamingCtx>(r.naming_ctx.as_deref()?).ok()?;
                let title_model = namer::title_model_id_for_kind(&cfg, &ctx.kind);
                (ctx.version == namer::naming_version(&ctx.kind)
                    && ctx.japanese == japanese
                    && ctx.title_model.as_deref() == Some(title_model.as_str())
                    && (ctx.model_used || matches!(ctx.category.as_str(), "chat" | "product_intro")))
                    .then_some((r, ctx))
            });
        if let Some((d, ctx)) = dup {
            let date = if cfg.wants_date() {
                d.capture_date.clone().or_else(|| media::capture_date(path))
            } else {
                None
            };
            let stem = cfg.stem_for(date.as_deref(), &ctx.chosen);
            return Ok((
                Proposal {
                    stem,
                    ext: ext_of(path).map(|e| e.to_lowercase()),
                    kind: namer::kind_of(path),
                    date,
                    ocr_text: d.ocr_text.clone().unwrap_or_default(),
                    ocr_failed: false,
                    ctx,
                },
                hash,
            ));
        }
        let cached_ocr = if cfg.store_ocr_text && namer::kind_of(path) == Kind::Image {
            same_content.into_iter()
                .filter(|r| r.ocr_text.as_deref().is_some_and(|s| !s.trim().is_empty()))
                .max_by_key(|r| (r.path == path, r.analyzed_at, r.id))
                .and_then(|r| r.ocr_text)
        } else {
            None
        };
        let p = namer::analyze(&cfg, &self.model, &self.titles, path, cached_ocr)?;
        Ok((p, hash))
    }

    /// Propose (and with `apply`, perform) a rename. Returns the proposal and the new path.
    pub fn name_file(&self, path: &Path, apply: bool) -> Result<(Proposal, Option<PathBuf>)> {
        self.name_file_opts(path, apply, false)
    }

    /// `auto`: called by the watcher — content-less files (black videos) keep their name.
    pub fn name_file_opts(&self, path: &Path, apply: bool, auto: bool) -> Result<(Proposal, Option<PathBuf>)> {
        let cfg = self.cfg();
        let path = fsutil::canon(path).with_context(|| format!("{}", path.display()))?;
        let row = self.row_for(&path)?;
        let (prop, hash) = self.propose(&path)?;
        let same_hash = row.hash.as_deref() == Some(hash.as_str());
        let ocr_to_store = resolve_ocr_to_store(
            cfg.store_ocr_text,
            &prop.ocr_text,
            prop.ocr_failed,
            row.ocr_text.as_deref(),
            same_hash,
        );
        {
            let db = self.db.lock().unwrap();
            db.set_analysis(
                row.id,
                &hash,
                prop.kind.as_str(),
                ocr_to_store,
                Some(&serde_json::to_string(&prop.ctx)?),
                prop.date.as_deref(),
            )?;
        }
        if auto && prop.ctx.title_error.is_some() {
            self.log(format!("AI title generation unavailable: {}", prop.ctx.title_error.as_deref().unwrap_or_default()));
        }
        let incomplete_image = cfg!(target_os = "macos") && prop.kind == Kind::Image && prop.ocr_failed;
        if incomplete_image && cfg.store_ocr_text {
            self.trigger_content_index();
        }
        // A visual-only suggestion is useful for review, but an automatic rename needs OCR to finish.
        if !apply || (auto && (prop.ctx.blank || prop.ctx.title_error.is_some()
            || incomplete_image))
        {
            return Ok((prop, None));
        }
        let dir = path.parent().context("no parent dir")?;
        let target = unique_path(dir, &prop.stem, prop.ext.as_deref(), Some(&path));
        if target == path {
            return Ok((prop, Some(path)));
        }
        rename_excl(&path, &target)?;
        let db = self.db.lock().unwrap();
        db.set_path(row.id, &target)?;
        db.set_auto_name(row.id, Some(&name_of(&target)))?;
        db.add_history(row.id, "rename", &path, &target, None)?;
        Ok((prop, Some(target)))
    }

    /// Extract searchable text/title metadata for `path` without calling an LLM or renaming it.
    pub fn index_file_content(&self, path: &Path) -> Result<bool> {
        let cfg = self.cfg();
        let path = fsutil::canon(path).with_context(|| format!("{}", path.display()))?;
        let row = self.row_for(&path)?;
        let hash = media::hash_file(&path)?;
        let extracted = namer::inspect_for_search(&cfg, &path)?;
        let same_hash = row.hash.as_deref() == Some(hash.as_str());
        let ocr_to_store = resolve_ocr_to_store(
            cfg.store_ocr_text,
            &extracted.ocr_text,
            extracted.ocr_failed,
            row.ocr_text.as_deref(),
            same_hash,
        );
        let preserve_ctx = (row.auto_name.is_some() && row.naming_ctx.is_some())
            || row
                .naming_ctx
                .as_deref()
                .and_then(|s| serde_json::from_str::<NamingCtx>(s).ok())
                .is_some_and(|c| c.generated_title);
        let ctx_json = if preserve_ctx {
            row.naming_ctx.clone()
        } else {
            Some(serde_json::to_string(&extracted.ctx)?)
        };
        let capture_date = extracted.date.or(row.capture_date);
        {
            let db = self.db.lock().unwrap();
            db.set_analysis(
                row.id,
                &hash,
                extracted.kind.as_str(),
                ocr_to_store,
                ctx_json.as_deref(),
                capture_date.as_deref(),
            )?;
        }
        Ok(!extracted.ocr_failed)
    }

    /// Re-run full analysis (with AI title fallback when needed) without renaming the file on disk.
    pub fn recover_file_analysis(&self, path: &Path) -> Result<bool> {
        let (prop, _) = self.name_file_opts(path, false, true)?;
        Ok(prop.ctx.title_error.is_none() && !prop.ocr_failed)
    }

    /// Rename to a name the user picked (from the candidates or typed). Keeps history; a name that
    /// differs from the model's choice is recorded as a naming correction (SFT signal).
    pub fn rename_to(&self, path: &Path, name: &str) -> Result<PathBuf> {
        let cfg = self.cfg();
        let path = fsutil::canon(path).with_context(|| format!("{}", path.display()))?;
        let row = self.row_for(&path)?;
        let given = Path::new(name.trim());
        let cur_ext = ext_of(&path);
        // Keep the current extension unless the user typed the same one (case-insensitive).
        let (stem, ext) = match (ext_of(given), &cur_ext) {
            (Some(g), Some(c)) if g.eq_ignore_ascii_case(c) => (stem_of(given), Some(c.clone())),
            _ => (name.trim().to_string(), cur_ext.clone()),
        };
        let stem = fsutil::sanitize_sep(&stem, cfg.name_max_chars.max(8) + 20, &cfg.word_separator);
        if stem.is_empty() {
            bail!("empty name");
        }
        let dir = path.parent().context("no parent dir")?;
        let target = unique_path(dir, &stem, ext.as_deref(), Some(&path));
        if target == path {
            return Ok(path);
        }
        rename_excl(&path, &target)?;
        let db = self.db.lock().unwrap();
        db.set_path(row.id, &target)?;
        db.add_history(row.id, "rename", &path, &target, None)?;
        let model_choice = row
            .naming_ctx
            .as_deref()
            .and_then(|c| serde_json::from_str::<NamingCtx>(c).ok())
            .map(|c| c.chosen);
        let is_model = model_choice
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .map(|c| stem.contains(&fsutil::sanitize_sep(c, 200, &cfg.word_separator)))
            .unwrap_or(false);
        db.set_auto_name(row.id, is_model.then(|| name_of(&target)).as_deref())?;
        if cfg.collect_feedback && !is_model && model_choice.as_deref().is_some_and(|c| !c.trim().is_empty()) {
            let _ = db.add_feedback(
                "naming",
                &json!({
                    "ctx": row.naming_ctx.as_deref().and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok()),
                    "auto_name": model_choice,
                    "user_name": stem,
                    "file": target,
                }),
            );
        }
        Ok(target)
    }

    // ------------------------------------------------------------------ restore

    fn undo_entry(&self, h: &HistoryRow) -> Result<PathBuf> {
        let db_row = self.db.lock().unwrap().by_id(h.file_id)?;
        let current = db_row.as_ref().map(|r| r.path.clone()).unwrap_or(h.to_path.clone());
        if !current.exists() {
            bail!("{} no longer exists", current.display());
        }
        let dir = current.parent().unwrap_or(Path::new("/")).to_path_buf();
        let out = match h.action.as_str() {
            "rename" => {
                let target = unique_path(&dir, &stem_of(&h.from_path), ext_of(&h.from_path).as_deref(), Some(&current));
                rename_excl(&current, &target)?;
                target
            }
            "convert" => {
                let backup = h.backup_path.as_ref().context("no backup recorded")?;
                if !backup.exists() {
                    bail!("backup {} is gone", backup.display());
                }
                let target = unique_path(&dir, &stem_of(&h.from_path), ext_of(&h.from_path).as_deref(), None);
                std::fs::copy(backup, &target)?;
                // Keep the converted version in backups too, never delete user data.
                convert::backup_copy(&current, &name_of(&current))?;
                std::fs::remove_file(&current)?;
                target
            }
            other => bail!("cannot undo action {other}"),
        };
        let db = self.db.lock().unwrap();
        if let Some(r) = db_row {
            db.set_path(r.id, &out)?;
            if let Ok((dev, ino, bt)) = identity(&out) {
                let _ = db.update_identity(r.id, dev, ino, bt);
            }
            if h.action == "rename" {
                db.set_auto_name(r.id, None)?;
            }
            if self.cfg().collect_feedback {
                if let (Some(ctx), true) = (r.naming_ctx.as_ref(), h.action == "rename") {
                    let _ = db.add_feedback(
                        "naming",
                        &json!({"ctx": serde_json::from_str::<serde_json::Value>(ctx).ok(), "rejected": stem_of(&h.to_path), "file": out}),
                    );
                }
            }
        }
        db.mark_undone(h.id)?;
        Ok(out)
    }

    /// Restore the original name (and original bytes if converted) of `path`.
    pub fn restore_file(&self, path: &Path) -> Result<PathBuf> {
        let path = fsutil::canon(path)?;
        let row = self.row_for(&path)?;
        let hist = self.db.lock().unwrap().history_for_file(row.id)?;
        let mut cur = path.clone();
        for h in &hist {
            cur = self.undo_entry(h)?;
        }
        if hist.is_empty() && name_of(&cur) != row.original_name {
            let p = Path::new(&row.original_name);
            let target = unique_path(cur.parent().unwrap(), &stem_of(p), ext_of(p).as_deref(), Some(&cur));
            rename_excl(&cur, &target)?;
            self.db.lock().unwrap().set_path(row.id, &target)?;
            cur = target;
        }
        Ok(cur)
    }

    /// Undo one history entry and everything done to the same file after it.
    pub fn restore_entry(&self, hid: i64) -> Result<PathBuf> {
        let all = self.db.lock().unwrap().history(100_000, false)?;
        let h = all.iter().find(|h| h.id == hid).context("this change was already undone or is unknown")?;
        let mut out = h.to_path.clone();
        for later in all.iter().filter(|x| x.file_id == h.file_id && x.id >= hid) {
            out = self.undo_entry(later)?;
        }
        Ok(out)
    }

    /// Files in `dir` (not its subfolders) that Namelia can name, for a bulk dry run.
    /// With `only_generic`, files that already have a human-made name are skipped.
    pub fn scan_folder(&self, dir: &Path, only_generic: bool) -> Result<Vec<PathBuf>> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir)?.flatten() {
            let p = e.path();
            if fsutil::is_hidden_or_partial(&p) || !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            if !matches!(namer::kind_of(&p), Kind::Image | Kind::Video | Kind::Document | Kind::Audio) {
                continue;
            }
            if only_generic && !fsutil::is_generic_name(&stem_of(&p)) {
                continue;
            }
            out.push(p);
        }
        // Newest first: what the user just made is what they recognise.
        out.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
        Ok(out)
    }

    /// Undo the most recent `n` operations.
    pub fn undo_last(&self, n: usize) -> Result<Vec<(PathBuf, PathBuf)>> {
        let hist = self.db.lock().unwrap().history(n, false)?;
        let mut out = vec![];
        for h in hist {
            let to = self.undo_entry(&h)?;
            out.push((h.to_path.clone(), to));
        }
        Ok(out)
    }

    // ------------------------------------------------------------------ watching

    /// Record everything already in the watched folders (these are NOT auto-renamed).
    pub fn scan_baseline(&self) -> Result<usize> {
        const BATCH: usize = 500;
        let cfg = self.cfg();
        let mut n = 0;
        let mut batch = Vec::with_capacity(BATCH);
        for d in &cfg.watch_dirs {
            let mut stack = vec![d.clone()];
            while let Some(dir) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten() {
                    let p = e.path();
                    if fsutil::is_hidden_or_partial(&p) {
                        continue;
                    }
                    let Ok(ft) = e.file_type() else { continue };
                    if ft.is_dir() {
                        if cfg.recursive {
                            stack.push(p);
                        }
                        continue;
                    }
                    if !ft.is_file() {
                        continue;
                    }
                    let Ok((dev, ino, bt)) = identity(&p) else { continue };
                    batch.push((p, dev, ino, bt));
                    if batch.len() >= BATCH {
                        n += self.db.lock().unwrap().record_baseline_batch(&batch)?;
                        batch.clear();
                    }
                }
            }
        }
        if !batch.is_empty() {
            n += self.db.lock().unwrap().record_baseline_batch(&batch)?;
        }
        Ok(n)
    }

    /// A path changed in a watched folder (debounced). Decides: new file → auto-name,
    /// moved/renamed → track (+ extension-change conversion, + correction feedback).
    pub fn on_path_event(&self, path: &Path) {
        if let Err(e) = self.on_path_event_inner(path) {
            self.log(format!("error {}: {e:#}", path.display()));
        }
    }

    fn on_path_event_inner(&self, path: &Path) -> Result<()> {
        if fsutil::is_hidden_or_partial(path) {
            return Ok(());
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else { return Ok(()) };
        if !meta.is_file() || meta.len() == 0 {
            return Ok(());
        }
        let cfg = self.cfg();
        if !config::is_under_watch(&cfg, path) {
            return Ok(());
        }
        let (dev, ino, bt) = identity(path)?;
        let (by_path, by_inode) = {
            let db = self.db.lock().unwrap();
            (db.by_path(path)?, db.by_inode(dev, ino, bt)?)
        };
        if let Some(r) = &by_path {
            if r.dev == dev && r.inode == ino {
                return Ok(()); // known file, content change only
            }
        }
        match by_inode {
            Some(row) if row.path != path && !row.path.exists() => {
                let old = row.path.clone();
                self.db.lock().unwrap().set_path(row.id, path)?;
                self.on_renamed(&row, &old, path, &cfg);
                Ok(())
            }
            _ => {
                let id = self.db.lock().unwrap().insert_seen(path, dev, ino, bt)?;
                let _ = id;
                self.maybe_auto_name(path, &cfg)
            }
        }
    }

    fn on_renamed(&self, row: &FileRow, old: &Path, new: &Path, cfg: &Config) {
        let same_dir = old.parent() == new.parent();
        let ext_only = same_dir
            && stem_of(old) == stem_of(new)
            && ext_of(old).map(|e| e.to_lowercase()) != ext_of(new).map(|e| e.to_lowercase());
        if ext_only {
            if !cfg.convert_on_extension_change || self.paused.load(Ordering::SeqCst) {
                return;
            }
            self.log(format!("extension change detected: {} -> {}", name_of(old), name_of(new)));
            match convert::convert_after_ext_change(new, old) {
                Outcome::Converted { from, to, backup } => {
                    let db = self.db.lock().unwrap();
                    if let Ok((dev, ino, bt)) = identity(new) {
                        let _ = db.update_identity(row.id, dev, ino, bt);
                    }
                    let _ = db.add_history(row.id, "convert", old, new, Some(&backup));
                    drop(db);
                    self.log(format!("converted {} {} -> {}", name_of(new), from.ext(), to.ext()));
                    if cfg.notify {
                        fsutil::notify("Namelia", &format!("{} を {} → {} に変換しました", name_of(new), from.ext(), to.ext()));
                    }
                }
                Outcome::Reverted { to, reason } => {
                    let _ = self.db.lock().unwrap().set_path(row.id, &to);
                    self.log(format!("conversion failed, file protected as {}: {reason}", to.display()));
                    if cfg.notify {
                        fsutil::notify(
                            "Namelia: 変換失敗 / conversion failed",
                            &format!("{} は元の形式のまま保護しました。{reason}", name_of(&to)),
                        );
                    }
                }
                Outcome::Skipped(_) => {}
            }
            return;
        }
        // The user renamed one of our auto-named files: that's a naming correction (SFT signal).
        if cfg.collect_feedback && row.auto_name.as_deref() == Some(name_of(old).as_str()) && stem_of(old) != stem_of(new) {
            let db = self.db.lock().unwrap();
            let _ = db.add_feedback(
                "naming",
                &json!({
                    "ctx": row.naming_ctx.as_deref().and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok()),
                    "auto_name": stem_of(old),
                    "user_name": stem_of(new),
                    "file": new,
                }),
            );
            let _ = db.set_auto_name(row.id, None);
        }
    }

    fn maybe_auto_name(&self, path: &Path, cfg: &Config) -> Result<()> {
        if self.paused.load(Ordering::SeqCst) {
            return Ok(());
        }
        let kind = namer::kind_of(path);
        if !matches!(kind, Kind::Image | Kind::Video | Kind::Document | Kind::Audio) {
            return Ok(());
        }
        if !cfg.auto_rename || (cfg.rename_only_generic_names && !fsutil::is_generic_name(&stem_of(path))) {
            if cfg.store_ocr_text {
                let _ = self.index_file_content(path);
            }
            return Ok(());
        }
        let t = std::time::Instant::now();
        let (prop, new) = self.name_file_opts(path, true, true)?;
        if prop.ctx.blank {
            self.log(format!("{}: no visible content, name kept", name_of(path)));
        }
        if let Some(new) = new {
            if new != path {
                self.log(format!("renamed {} -> {} ({:.1}s)", name_of(path), name_of(&new), t.elapsed().as_secs_f32()));
                if cfg.notify {
                    fsutil::notify("Namelia", &format!("{} → {}", name_of(path), name_of(&new)));
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ search

    pub fn search(&self, query: &str, limit: usize, scope: &search::SearchScope) -> Result<Vec<Hit>> {
        let cfg = self.cfg();
        search::search_cached(&cfg, &self.model, &self.semantic, &self.db, query, limit, scope)
    }

    pub fn search_streaming<F: FnMut(search::SearchUpdate)>(
        &self,
        query: &str,
        limit: usize,
        scope: &search::SearchScope,
        cancel: &std::sync::atomic::AtomicBool,
        on_update: F,
    ) -> Result<Vec<Hit>> {
        let cfg = self.cfg();
        search::search_cached_streaming(&cfg, &self.model, &self.semantic, &self.db, query, limit, scope, cancel, on_update)
    }

    /// User opened a search hit: positive example (hits ranked above it: weak negatives).
    pub fn record_open(&self, query: &str, opened: &str, shown: &[String]) {
        if !self.cfg().collect_feedback {
            return;
        }
        let above: Vec<&str> = shown.iter().take_while(|h| h.as_str() != opened).map(|h| h.as_str()).collect();
        let _ = self
            .db
            .lock()
            .unwrap()
            .add_feedback("search", &json!({"query": query, "opened": opened, "skipped": above}));
    }

    pub fn search_model_loaded(&self) -> bool {
        let c = self.cfg();
        if c.search_semantic {
            self.semantic.is_loaded()
        } else {
            self.model.is_loaded()
        }
    }

    pub fn search_model_loading(&self) -> bool {
        let c = self.cfg();
        if c.search_semantic {
            self.semantic.is_loading() || self.model.is_loading()
        } else {
            self.model.is_loading()
        }
    }

    pub fn status(&self) -> String {
        let cfg = self.cfg();
        let (files, hist, fb) = self.db.lock().unwrap().counts().unwrap_or((0, 0, 0));
        format!(
            "{} | mode: {:?} | model: {} | watching {} folder(s) | files {files}, operations {hist}, feedback {fb} | convert-on-ext-change: {}",
            if self.paused.load(Ordering::SeqCst) { "paused" } else { "running" },
            cfg.mode,
            if self.model.is_loaded() || self.titles.is_loaded() || self.semantic.is_loaded() { "loaded" } else { "unloaded" },
            cfg.watch_dirs.len(),
            if cfg.convert_on_extension_change { "on" } else { "off" },
        )
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.semantic.shutdown();
    }
}

fn resolve_ocr_to_store<'a>(
    store_ocr: bool,
    new_ocr: &'a str,
    ocr_failed: bool,
    existing_ocr: Option<&'a str>,
    same_hash: bool,
) -> Option<&'a str> {
    if !store_ocr {
        return None;
    }
    if !new_ocr.trim().is_empty() {
        return Some(new_ocr);
    }
    let prev = existing_ocr.filter(|s| !s.trim().is_empty());
    if ocr_failed {
        // The new hash and saved OCR must describe the same bytes.
        return prev.filter(|_| same_hash);
    }
    if same_hash && prev.is_some() {
        return prev;
    }
    Some("")
}

#[cfg(test)]
mod tests {
    use super::resolve_ocr_to_store;

    #[test]
    fn ocr_preservation_handles_failures_and_same_hash() {
        assert_eq!(resolve_ocr_to_store(false, "hello", false, Some("old"), true), None);
        assert_eq!(resolve_ocr_to_store(true, "new text", false, Some("old"), true), Some("new text"));
        // Failed recognition can preserve text only for the same content.
        assert_eq!(resolve_ocr_to_store(true, "", true, Some("old"), true), Some("old"));
        assert_eq!(resolve_ocr_to_store(true, "", true, Some("old"), false), None);
        assert_eq!(resolve_ocr_to_store(true, "", true, Some(""), false), None);
        assert_eq!(resolve_ocr_to_store(true, "", true, None, false), None);
        // Same hash never wipes valid existing OCR even when a pass yields empty.
        assert_eq!(resolve_ocr_to_store(true, "", false, Some("old"), true), Some("old"));
        // Different/unseen file with clean empty OCR stores Some("").
        assert_eq!(resolve_ocr_to_store(true, "", false, Some("old"), false), Some(""));
        assert_eq!(resolve_ocr_to_store(true, "", false, None, false), Some(""));
    }
}
