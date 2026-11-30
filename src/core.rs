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
use std::sync::{Mutex, RwLock};

pub struct Core {
    cfg: RwLock<Config>,
    pub db: Mutex<Db>,
    pub model: ModelManager,
    pub titles: ModelManager,
    pub paused: AtomicBool,
    pub reload: AtomicBool,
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
            paused: AtomicBool::new(false),
            reload: AtomicBool::new(false),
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
        let title_model = namer::title_model_id(&cfg);
        let dup = {
            let db = self.db.lock().unwrap();
            db.by_hash(&hash)?
                .into_iter()
                .filter(|r| r.path != path && r.auto_name.is_some())
                .find_map(|r| {
                    let ctx = serde_json::from_str::<NamingCtx>(r.naming_ctx.as_deref()?).ok()?;
                    (ctx.version == namer::naming_version(&ctx.kind)
                        && ctx.japanese == japanese
                        && ctx.title_model.as_deref() == Some(title_model.as_str())
                        && (ctx.model_used || matches!(ctx.category.as_str(), "chat" | "product_intro")))
                        .then_some((r, ctx))
                })
        };
        if let Some((d, ctx)) = dup {
            let date = if cfg.wants_date() {
                d.capture_date.or_else(|| media::capture_date(path))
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
                    ocr_text: d.ocr_text.unwrap_or_default(),
                    ctx,
                },
                hash,
            ));
        }
        let p = namer::analyze(&cfg, &self.model, &self.titles, path)?;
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
        {
            let db = self.db.lock().unwrap();
            db.set_analysis(
                row.id,
                &hash,
                prop.kind.as_str(),
                cfg.store_ocr_text.then_some(prop.ocr_text.as_str()),
                Some(&serde_json::to_string(&prop.ctx)?),
                prop.date.as_deref(),
            )?;
        }
        if auto && prop.ctx.title_error.is_some() {
            self.log(format!("AI title generation unavailable: {}", prop.ctx.title_error.as_deref().unwrap_or_default()));
        }
        if !apply || (auto && (prop.ctx.blank || prop.ctx.title_error.is_some())) {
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
        let is_model = model_choice.as_deref().map(|c| stem.contains(&fsutil::sanitize_sep(c, 200, &cfg.word_separator))).unwrap_or(false);
        db.set_auto_name(row.id, is_model.then(|| name_of(&target)).as_deref())?;
        if cfg.collect_feedback && !is_model && row.naming_ctx.is_some() {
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
        let cfg = self.cfg();
        let mut n = 0;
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
                    let db = self.db.lock().unwrap();
                    if db.by_path(&p)?.is_some() {
                        continue;
                    }
                    let (dev, ino, bt) = identity(&p)?;
                    match db.by_inode(dev, ino, bt)? {
                        Some(r) if !r.path.exists() => db.set_path(r.id, &p)?,
                        _ => {
                            db.insert_seen(&p, dev, ino, bt)?;
                        }
                    }
                    n += 1;
                }
            }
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
        if !cfg.auto_rename || self.paused.load(Ordering::SeqCst) {
            return Ok(());
        }
        let kind = namer::kind_of(path);
        if !matches!(kind, Kind::Image | Kind::Video | Kind::Document | Kind::Audio) {
            return Ok(());
        }
        if cfg.rename_only_generic_names && !fsutil::is_generic_name(&stem_of(path)) {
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
        let rows = self.db.lock().unwrap().all_files()?;
        search::search(&cfg, &self.model, rows, query, limit, scope)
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

    pub fn status(&self) -> String {
        let cfg = self.cfg();
        let (files, hist, fb) = self.db.lock().unwrap().counts().unwrap_or((0, 0, 0));
        format!(
            "{} | mode: {:?} | model: {} | watching {} folder(s) | files {files}, operations {hist}, feedback {fb} | convert-on-ext-change: {}",
            if self.paused.load(Ordering::SeqCst) { "paused" } else { "running" },
            cfg.mode,
            if self.model.is_loaded() || self.titles.is_loaded() { "loaded" } else { "unloaded" },
            cfg.watch_dirs.len(),
            if cfg.convert_on_extension_change { "on" } else { "off" },
        )
    }
}
