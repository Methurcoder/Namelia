//! Resident loop: FSEvents watcher with debounce, idle model unloading, and a local
//! local IPC (Unix socket on macOS, token-guarded localhost TCP on Windows) so the CLI and the
//! desktop UI share one loaded model.
use crate::config::{self, Config};
use crate::core::Core;
use crate::db::FileRow;
use crate::media::Kind;
use anyhow::{anyhow, Result};
use notify::{EventKind, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(1500);

fn make_watcher(core: &Core, tx: mpsc::Sender<PathBuf>) -> Result<notify::RecommendedWatcher> {
    let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            if matches!(ev.kind, EventKind::Access(_)) {
                return;
            }
            for p in ev.paths {
                let _ = tx.send(p);
            }
        }
    })?;
    let cfg = core.cfg();
    for d in &cfg.watch_dirs {
        if d.is_dir() {
            let mode = if cfg.recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
            if let Err(e) = w.watch(d, mode) {
                core.log(format!("cannot watch {}: {e}", d.display()));
            } else {
                core.log(format!("watching {}", d.display()));
            }
        }
    }
    Ok(w)
}

fn parent_pid() -> Option<i32> {
    std::env::var("NAMELIA_PARENT_PID").ok()?.parse().ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IndexWork {
    RecoverFull,
    ExtractContent,
}

fn classify_row_index_work(row: &FileRow, cfg: &Config) -> Option<(u8, IndexWork)> {
    if !config::is_under_watch(cfg, &row.path) || crate::document::is_protected(&row.path) {
        return None;
    }
    let kind = match row.kind.as_deref() {
        Some("image") => Kind::Image,
        Some("video") => Kind::Video,
        Some("document") => Kind::Document,
        Some("audio") => Kind::Audio,
        Some(_) => return None,
        None => match crate::search::kind_from_ext(&row.path) {
            Some(k) if matches!(k, Kind::Image | Kind::Video | Kind::Document | Kind::Audio) => k,
            _ => return None,
        },
    };
    let work = if row.analyzed_at.is_none() {
        Some(IndexWork::ExtractContent)
    } else if row.auto_name.is_none() {
        let ctx = row
            .naming_ctx
            .as_deref()
            .and_then(|s| serde_json::from_str::<crate::namer::NamingCtx>(s).ok());
        if ctx.as_ref().is_some_and(|c| c.title_error.is_some()) {
            Some(IndexWork::RecoverFull)
        } else if row.ocr_text.is_none()
            || (kind == Kind::Video
                && row.ocr_text.as_deref().unwrap_or("").trim().is_empty()
                && ctx.as_ref().is_some_and(|c| {
                    !c.blank && !c.generated_title && c.version < crate::namer::naming_version("video")
                }))
        {
            Some(IndexWork::ExtractContent)
        } else {
            None
        }
    } else if row.ocr_text.is_none() {
        Some(IndexWork::ExtractContent)
    } else {
        None
    }?;
    let prio = match work {
        IndexWork::RecoverFull => 0,
        IndexWork::ExtractContent
            if crate::fsutil::is_generic_name(&crate::fsutil::stem_of(&row.path)) =>
        {
            1
        }
        IndexWork::ExtractContent => 2,
    };
    Some((prio, work))
}

fn classify_content_index_candidates(
    rows: &[FileRow],
    cfg: &Config,
    attempted: &HashSet<i64>,
) -> Vec<(i64, PathBuf, IndexWork)> {
    let mut items: Vec<(u8, i64, PathBuf, IndexWork)> = rows
        .iter()
        .filter(|row| !attempted.contains(&row.id))
        .filter_map(|row| {
            classify_row_index_work(row, cfg).map(|(prio, work)| (prio, row.id, row.path.clone(), work))
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    items.into_iter().map(|(_, id, path, work)| (id, path, work)).collect()
}

pub fn spawn_content_indexer(core: Arc<Core>) {
    let _ = std::thread::Builder::new().name("content-index".into()).spawn(move || {
        let mut attempted: HashSet<i64> = HashSet::new();
        while !core.stopping.load(Ordering::Relaxed) {
            if core.paused.load(Ordering::Relaxed) || !core.cfg().store_ocr_text {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            if !core.index_wake.swap(false, Ordering::AcqRel) {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            let cfg = core.cfg();
            let Ok(rows) = core.db.lock().unwrap().all_files() else {
                std::thread::sleep(Duration::from_secs(2));
                continue;
            };
            let queue = classify_content_index_candidates(&rows, &cfg, &attempted);
            for (id, path, work) in queue {
                if core.stopping.load(Ordering::Relaxed)
                    || core.paused.load(Ordering::Relaxed)
                    || !core.cfg().store_ocr_text
                {
                    break;
                }
                attempted.insert(id);
                if !path.is_file() {
                    continue;
                }
                let latest_cfg = core.cfg();
                let still_pending = core
                    .db
                    .lock()
                    .unwrap()
                    .by_id(id)
                    .ok()
                    .flatten()
                    .is_some_and(|r| classify_row_index_work(&r, &latest_cfg).is_some());
                if !still_pending {
                    continue;
                }
                match work {
                    IndexWork::RecoverFull => match core.recover_file_analysis(&path) {
                        Ok(true) => {
                            core.log(format!("recovered content index for {}", crate::fsutil::name_of(&path)));
                        }
                        Ok(false) => {
                            core.log(format!("content recovery incomplete for {}", crate::fsutil::name_of(&path)));
                        }
                        Err(e) => {
                            core.log(format!("content recovery failed for {}: {e:#}", path.display()));
                        }
                    },
                    IndexWork::ExtractContent => {
                        if let Err(e) = core.index_file_content(&path) {
                            core.log(format!("content index skipped for {}: {e:#}", path.display()));
                        }
                    }
                }
                if core.stopping.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    });
}

/// Blocking watch loop (run on a background thread).
pub fn run_watch_loop(core: Arc<Core>) -> Result<()> {
    let n = core.scan_baseline()?;
    core.log(format!("baseline: {n} new existing file(s) recorded (not renamed)"));
    spawn_content_indexer(core.clone());
    crate::convert::cleanup_backups(core.cfg().backup_keep_days);

    let (tx, rx) = mpsc::channel::<PathBuf>();
    let mut watcher = make_watcher(&core, tx.clone())?;
    // path -> (last event, last size)
    let mut pending: HashMap<PathBuf, (Instant, u64)> = HashMap::new();
    let mut last_reap = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(300)) {
            Ok(p) => {
                let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                pending.insert(p, (Instant::now(), size));
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(anyhow!("watcher stopped")),
        }
        if core.reload.swap(false, Ordering::SeqCst) {
            drop(watcher);
            watcher = make_watcher(&core, tx.clone())?;
            let _ = core.scan_baseline();
            core.trigger_content_index();
        }
        let now = Instant::now();
        let ready: Vec<PathBuf> = pending
            .iter()
            .filter(|(_, (t, _))| now.duration_since(*t) >= QUIET)
            .map(|(p, _)| p.clone())
            .collect();
        for p in ready {
            let (_, size) = pending.remove(&p).unwrap();
            let cur = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            if cur != size {
                pending.insert(p, (Instant::now(), cur)); // still being written
                continue;
            }
            core.on_path_event(&p);
        }
        // Started by Namelia.app: exit together with it (even if it was force-quit).
        if let Some(ppid) = parent_pid() {
            if !crate::platform::process_alive(ppid as u32) {
                core.log("parent app exited; stopping");
                core.stopping.store(true, Ordering::SeqCst);
                core.model.shutdown();
                core.titles.shutdown();
                core.semantic.shutdown();
                std::process::exit(0);
            }
        }
        if last_reap.elapsed() > Duration::from_secs(5) {
            let config = core.cfg();
            core.model.reap_idle(&config);
            core.titles.reap_idle(&config);
            core.semantic.reap_idle(&config);
            last_reap = Instant::now();
        }
    }
}

// ---------------------------------------------------------------- IPC

pub fn handle(core: &Core, req: &Value) -> Value {
    let r = (|| -> Result<Value> {
        Ok(match req["cmd"].as_str().unwrap_or("") {
            "status" => {
                let c = core.cfg();
                #[cfg(unix)]
                let socket = Some(crate::config::socket_path());
                #[cfg(not(unix))]
                let socket: Option<PathBuf> = None;
                json!({
                    "status": core.status(),
                    "paused": core.paused.load(Ordering::SeqCst),
                    "mode": c.mode,
                    "model_loaded": core.model.is_loaded() || core.titles.is_loaded() || core.semantic.is_loaded(),
                    "search_model_loaded": core.search_model_loaded(),
                    "search_model_loading": core.search_model_loading(),
                    "show_search_folders": c.show_search_folders,
                    "watching": c.watch_dirs,
                    "socket": socket,
                })
            }
            "search" => {
                let q = req["query"].as_str().unwrap_or("");
                let n = req["limit"].as_u64().unwrap_or(10) as usize;
                let scope = req.get("scope").map(|v| serde_json::from_value(v.clone()))
                    .transpose()?.unwrap_or_default();
                json!({"hits": core.search(q, n, &scope)?})
            }
            "name" => {
                let p = PathBuf::from(req["path"].as_str().unwrap_or(""));
                let apply = req["apply"].as_bool().unwrap_or(false);
                let (prop, new) = core.name_file(&p, apply)?;
                name_json(&core.cfg(), &prop, new)
            }
            "opened" => {
                let shown: Vec<String> = req["shown"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                core.record_open(req["query"].as_str().unwrap_or(""), req["path"].as_str().unwrap_or(""), &shown);
                json!({})
            }
            "pause" => {
                core.paused.store(true, Ordering::SeqCst);
                json!({})
            }
            "resume" => {
                core.paused.store(false, Ordering::SeqCst);
                json!({})
            }
            "reload" => {
                core.reload_cfg()?;
                core.model.shutdown();
                json!({})
            }
            "log" => json!({"log": *core.log.lock().unwrap()}),
            "ui" => {
                if !core.send_ui(req.clone()) {
                    return Err(anyhow!("no desktop UI in this engine"));
                }
                json!({})
            }
            other => return Err(anyhow!("unknown command {other}")),
        })
    })();
    match r {
        Ok(v) => json!({"ok": true, "result": v}),
        Err(e) => json!({"ok": false, "error": format!("{e:#}")}),
    }
}

/// JSON for a naming proposal: chosen file name, ranked options (full file names), context.
pub fn name_json(cfg: &crate::config::Config, prop: &crate::namer::Proposal, new: Option<PathBuf>) -> Value {
    json!({
        "name": prop.file_name(),
        "new_path": new,
        "options": prop.options(&cfg),
        "ctx": prop.ctx,
    })
}

#[cfg(unix)]
mod transport {
    use anyhow::{anyhow, Result};
    pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};

    pub fn listen() -> Result<Listener> {
        let sock = crate::config::socket_path();
        if Stream::connect(&sock).is_ok() {
            return Err(anyhow!("another namelia daemon is already running"));
        }
        let _ = std::fs::remove_file(&sock);
        Ok(Listener::bind(&sock)?)
    }
    pub fn connect() -> Option<(Stream, String)> {
        Some((Stream::connect(crate::config::socket_path()).ok()?, String::new()))
    }
    pub fn authorized(_req: &serde_json::Value) -> bool {
        true // the socket lives in the user's private temp dir
    }
}

#[cfg(windows)]
mod transport {
    use anyhow::{anyhow, Result};
    pub use std::net::{TcpListener as Listener, TcpStream as Stream};
    use std::sync::OnceLock;
    use std::time::Duration;

    static TOKEN: OnceLock<String> = OnceLock::new();

    fn info_path() -> std::path::PathBuf {
        crate::config::support_dir().join("ipc.json")
    }
    fn read_info() -> Option<(u16, String)> {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(info_path()).ok()?).ok()?;
        Some((v["port"].as_u64()? as u16, v["token"].as_str()?.to_string()))
    }
    pub fn listen() -> Result<Listener> {
        if connect().is_some() {
            return Err(anyhow!("another namelia engine is already running"));
        }
        let l = Listener::bind("127.0.0.1:0")?;
        let port = l.local_addr()?.port();
        let seed = format!("{:?}{}{port}", std::time::SystemTime::now(), std::process::id());
        let token = blake3::hash(seed.as_bytes()).to_hex()[..32].to_string();
        std::fs::write(info_path(), serde_json::json!({"port": port, "token": token, "pid": std::process::id()}).to_string())?;
        let _ = TOKEN.set(token);
        Ok(l)
    }
    pub fn connect() -> Option<(Stream, String)> {
        let (port, token) = read_info()?;
        let s = Stream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(400)).ok()?;
        Some((s, token))
    }
    pub fn authorized(req: &serde_json::Value) -> bool {
        TOKEN.get().is_some_and(|t| req["token"].as_str() == Some(t.as_str()))
    }
}

fn spawn_disconnect_watcher(
    mut reader: BufReader<transport::Stream>,
    cancel: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 16];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => {
                    cancel.store(true, Ordering::SeqCst);
                    break;
                }
                Ok(_) => {}
            }
        }
    })
}

fn write_stream_line(stream: &mut transport::Stream, val: &Value) -> bool {
    let Ok(line) = serde_json::to_string(val) else { return false };
    writeln!(stream, "{line}").is_ok() && stream.flush().is_ok()
}

fn handle_search_stream(
    core: &Core,
    req: &Value,
    mut stream: transport::Stream,
    reader: BufReader<transport::Stream>,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    let watcher = spawn_disconnect_watcher(reader, cancel.clone());
    let parsed = (|| -> Result<(&str, usize, crate::search::SearchScope)> {
        let q = req["query"].as_str().unwrap_or("");
        let n = req["limit"].as_u64().unwrap_or(10) as usize;
        let scope = req.get("scope").map(|v| serde_json::from_value(v.clone())).transpose()?.unwrap_or_default();
        Ok((q, n, scope))
    })();
    match parsed {
        Ok((q, n, scope)) => {
            let res = core.search_streaming(q, n, &scope, &cancel, |u| {
                let msg = json!({
                    "ok": true,
                    "partial": true,
                    "hits": u.hits,
                    "stage": u.stage,
                    "done": u.done,
                    "total": u.total,
                });
                if !write_stream_line(&mut stream, &msg) {
                    cancel.store(true, Ordering::SeqCst);
                }
            });
            if !cancel.load(Ordering::Relaxed) {
                match res {
                    Ok(hits) => {
                        let _ = write_stream_line(&mut stream, &json!({"ok": true, "partial": false, "hits": hits}));
                    }
                    Err(e) => {
                        let _ = write_stream_line(&mut stream, &json!({"ok": false, "error": format!("{e:#}")}));
                    }
                }
            }
        }
        Err(e) => {
            let _ = write_stream_line(&mut stream, &json!({"ok": false, "error": format!("{e:#}")}));
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = watcher.join();
}

pub fn run_ipc(core: Arc<Core>) -> Result<()> {
    let listener = transport::listen()?;
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let core = core.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let req: Value = serde_json::from_str(&line).unwrap_or(json!({}));
                if !transport::authorized(&req) {
                    let mut s = stream;
                    let _ = writeln!(s, "{}", json!({"ok": false, "error": "unauthorized"}));
                    return;
                }
                if req["cmd"].as_str() == Some("search_stream") {
                    handle_search_stream(&core, &req, stream, reader);
                } else {
                    let resp = handle(&core, &req);
                    let mut s = stream;
                    let _ = writeln!(s, "{resp}");
                }
            }
        });
    }
    Ok(())
}

/// Is a resident engine reachable?
pub fn running() -> bool {
    transport::connect().is_some()
}

/// Send a request to a running daemon (None if no daemon is running).
pub fn client(req: &Value) -> Option<Result<Value>> {
    let (mut s, token) = transport::connect()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(900)));
    let mut req = req.clone();
    if !token.is_empty() {
        req["token"] = json!(token);
    }
    if writeln!(s, "{req}").is_err() {
        return None;
    }
    let mut line = String::new();
    if BufReader::new(&s).read_line(&mut line).is_err() {
        return Some(Err(anyhow!("daemon did not answer")));
    }
    let v: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(e) => return Some(Err(e.into())),
    };
    if v["ok"].as_bool() == Some(true) {
        Some(Ok(v["result"].clone()))
    } else {
        Some(Err(anyhow!("{}", v["error"].as_str().unwrap_or("error"))))
    }
}

/// Start the background threads (watcher + IPC) for the resident app.
pub fn spawn_background(core: Arc<Core>) {
    let c1 = core.clone();
    std::thread::Builder::new()
        .name("watch".into())
        .spawn(move || {
            if let Err(e) = run_watch_loop(c1.clone()) {
                c1.log(format!("watch loop stopped: {e:#}"));
            }
        })
        .unwrap();
    let c2 = core;
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            if let Err(e) = run_ipc(c2.clone()) {
                c2.log(format!("ipc stopped: {e:#}"));
            }
        })
        .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, path: PathBuf, kind: Option<&str>, auto_name: Option<&str>, ocr_text: Option<&str>, naming_ctx: Option<crate::namer::NamingCtx>, analyzed_at: Option<i64>) -> FileRow {
        FileRow {
            id,
            original_name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            path,
            dev: 0,
            inode: 0,
            btime: 0,
            hash: None,
            kind: kind.map(str::to_string),
            auto_name: auto_name.map(str::to_string),
            ocr_text: ocr_text.map(str::to_string),
            naming_ctx: naming_ctx.map(|c| serde_json::to_string(&c).unwrap()),
            analyzed_at,
            capture_date: None,
        }
    }

    #[test]
    fn content_index_candidates_prioritize_recovery_then_generic_then_named_and_filter() {
        let dir = tempfile::tempdir().unwrap();
        let watch = dir.path().join("Desktop");
        let other = dir.path().join("Other");
        std::fs::create_dir_all(&watch).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let cfg = Config {
            watch_dirs: vec![watch.clone()],
            recursive: false,
            ..Config::default()
        };

        let failed_mov = row(
            430,
            watch.join("画面収録 2026-12-01 20.24.09.mov"),
            Some("video"),
            None,
            Some(""),
            Some(crate::namer::NamingCtx {
                title_error: Some("exceed_context_size_error".into()),
                ..Default::default()
            }),
            Some(100),
        );
        let generic_old = row(10, watch.join("IMG_0001.png"), None, None, None, None, None);
        let generic_new = row(20, watch.join("7e6e0da6-d17d-476f-a0b9-19b11a392b9f.png"), None, None, None, None, None);
        let named_doc = row(30, watch.join("請求書_Amazon.pdf"), None, None, None, None, None);
        let backfilled_auto = row(40, watch.join("2026-11-30_請求書.png"), Some("image"), Some("2026-11-30_請求書.png"), None, None, Some(100));
        let done_ok = row(50, watch.join("already.png"), Some("image"), None, Some("ok"), None, Some(100));
        let protected_json = row(60, watch.join("config.json"), None, None, None, None, None);
        let outside_watch = row(70, other.join("outside.png"), None, None, None, None, None);
        let attempted_skip = row(80, watch.join("IMG_0002.png"), None, None, None, None, None);

        let attempted: HashSet<i64> = [80].into_iter().collect();
        let queue = classify_content_index_candidates(
            &[failed_mov, generic_old, generic_new, named_doc, backfilled_auto, done_ok, protected_json, outside_watch, attempted_skip],
            &cfg,
            &attempted,
        );
        let ids: Vec<(i64, IndexWork)> = queue.into_iter().map(|(id, _, w)| (id, w)).collect();
        assert_eq!(
            ids,
            vec![
                (430, IndexWork::RecoverFull),
                (20, IndexWork::ExtractContent),
                (10, IndexWork::ExtractContent),
                (40, IndexWork::ExtractContent),
                (30, IndexWork::ExtractContent),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn disconnect_watcher_cancels_on_eof_and_unblocks_on_shutdown() {
        use std::os::unix::net::UnixStream;
        let (server, client) = UnixStream::pair().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let h = spawn_disconnect_watcher(BufReader::new(server), cancel.clone());
        drop(client);
        h.join().unwrap();
        assert!(cancel.load(Ordering::SeqCst));

        let (server2, _client2) = UnixStream::pair().unwrap();
        let writer = server2.try_clone().unwrap();
        let cancel2 = Arc::new(AtomicBool::new(false));
        let h2 = spawn_disconnect_watcher(BufReader::new(server2), cancel2.clone());
        let _ = writer.shutdown(std::net::Shutdown::Both);
        h2.join().unwrap();
        assert!(cancel2.load(Ordering::SeqCst));
    }
}
