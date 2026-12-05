//! Resident loop: FSEvents watcher with debounce, idle model unloading, and a local
//! local IPC (Unix socket on macOS, token-guarded localhost TCP on Windows) so the CLI and the
//! desktop UI share one loaded model.
use crate::config::{self, Config};
use crate::core::Core;
use crate::db::{Db, IndexCandidate};
use crate::media::Kind;
use anyhow::{anyhow, Context, Result};
use notify::{EventKind, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(1500);
const WATCH_TICK: Duration = Duration::from_millis(300);
const INDEX_RETRY: Duration = Duration::from_secs(60);

enum WatchMessage {
    Changed(PathBuf),
    WorkerReady,
}

fn make_watcher(core: &Core, tx: mpsc::Sender<WatchMessage>) -> Result<notify::RecommendedWatcher> {
    let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            if matches!(ev.kind, EventKind::Access(_)) {
                return;
            }
            for p in ev.paths {
                let _ = tx.send(WatchMessage::Changed(p));
            }
        }
    })?;
    let cfg = core.cfg_snapshot();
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

fn parent_pid() -> Option<u32> {
    let pid: u32 = std::env::var("NAMELIA_PARENT_PID").ok()?.parse().ok()?;
    (pid > 0 && pid <= i32::MAX as u32).then_some(pid)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IndexWork {
    RecoverFull,
    ExtractContent,
}

fn classify_row_index_work(row: &IndexCandidate, cfg: &Config) -> Option<(u8, IndexWork)> {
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
    } else if !row.auto_named {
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

fn pending_index_item(
    row: &IndexCandidate, cfg: &Config, retries: &HashMap<i64, Instant>, now: Instant,
) -> Option<(u8, i64, IndexWork)> {
    if retries.get(&row.id).is_some_and(|retry| *retry > now) {
        return None;
    }
    classify_row_index_work(row, cfg).map(|(priority, work)| (priority, row.id, work))
}

fn collect_index_queue(
    db: &Mutex<Db>, cfg: &Config, retries: &HashMap<i64, Instant>, now: Instant,
) -> Result<Vec<(u8, i64, IndexWork)>> {
    let mut before = None;
    let mut queue = Vec::new();
    loop {
        let page = db.lock().unwrap().content_index_page(before)?;
        let Some(last) = page.last() else { break };
        before = Some(last.id);
        queue.extend(page.iter().filter_map(|row| pending_index_item(row, cfg, retries, now)));
    }
    queue.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    Ok(queue)
}

pub fn spawn_content_indexer(core: Arc<Core>) {
    let _ = std::thread::Builder::new().name("content-index".into()).spawn(move || {
        let mut retries: HashMap<i64, Instant> = HashMap::new();
        let mut next_retry: Option<Instant> = None;
        while !core.stopping.load(Ordering::Acquire) {
            let cfg = core.cfg_snapshot();
            if core.paused.load(Ordering::Relaxed) || !cfg.store_ocr_text {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            let now = Instant::now();
            if !core.index_wake.swap(false, Ordering::AcqRel) && next_retry.is_none_or(|t| now < t) {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            let Ok(queue) = collect_index_queue(&core.db, &cfg, &retries, now) else {
                core.trigger_content_index();
                std::thread::sleep(Duration::from_secs(2));
                continue;
            };
            retries.retain(|_, retry| *retry > now);
            for (_, id, _) in queue {
                if core.stopping.load(Ordering::Acquire) {
                    break;
                }
                let latest_cfg = core.cfg_snapshot();
                if core.paused.load(Ordering::Relaxed) || !latest_cfg.store_ocr_text {
                    core.trigger_content_index();
                    break;
                }
                let latest = core.db.lock().unwrap().by_id(id);
                let outcome = match latest {
                    Ok(Some(row)) => {
                        let row = IndexCandidate::from(row);
                        let Some((_, work)) = classify_row_index_work(&row, &latest_cfg) else { continue };
                        if !row.path.is_file() {
                            retries.insert(id, Instant::now() + INDEX_RETRY);
                            continue;
                        }
                        let result = match work {
                            IndexWork::RecoverFull => core.recover_file_analysis(&row.path),
                            IndexWork::ExtractContent => core.index_file_content(&row.path),
                        };
                        match &result {
                            Ok(true) if work == IndexWork::RecoverFull => {
                                core.log(format!("recovered content index for {}", crate::fsutil::name_of(&row.path)));
                            }
                            Ok(false) => core.log(format!("content index incomplete for {}", row.path.display())),
                            Err(error) => core.log(format!("content index failed for {}: {error:#}", row.path.display())),
                            Ok(true) => {}
                        }
                        result
                    }
                    Ok(None) => continue,
                    Err(error) => Err(error),
                };
                if !matches!(outcome, Ok(true)) {
                    retries.insert(id, Instant::now() + INDEX_RETRY);
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            next_retry = retries.values().copied().min();
        }
    });
}

/// Blocking watch loop (run on a background thread).
pub fn run_watch_loop(core: Arc<Core>) -> Result<()> {
    let n = core.scan_baseline()?;
    core.log(format!("baseline: {n} new existing file(s) recorded (not renamed)"));
    spawn_content_indexer(core.clone());
    crate::convert::cleanup_backups(core.cfg_snapshot().backup_keep_days);

    let (tx, rx) = mpsc::channel();
    let mut watcher = make_watcher(&core, tx.clone())?;
    // Model startup and conversion can take minutes. Process ready paths in order on a
    // separate worker so that notifications, settings and parent liveness are still serviced.
    let (work_tx, work_rx) = mpsc::sync_channel::<PathBuf>(0);
    let worker_core = core.clone();
    let worker_tx = tx.clone();
    std::thread::Builder::new().name("watch-path".into()).spawn(move || {
        while let Ok(path) = work_rx.recv() {
            if worker_core.stopping.load(Ordering::Acquire) {
                break;
            }
            worker_core.on_path_event(&path);
            let _ = worker_tx.send(WatchMessage::WorkerReady);
        }
    })?;

    // path -> (last event, last size)
    let mut pending: HashMap<PathBuf, (Instant, u64)> = HashMap::new();
    let parent = parent_pid();
    let mut last_reap = Instant::now();
    let mut next_tick = Instant::now() + WATCH_TICK;
    loop {
        let wait = next_tick.saturating_duration_since(Instant::now());
        let worker_ready = if wait.is_zero() {
            false
        } else {
            match rx.recv_timeout(wait) {
                Ok(WatchMessage::Changed(path)) => {
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    pending.insert(path, (Instant::now(), size));
                    false
                }
                Ok(WatchMessage::WorkerReady) => true,
                Err(mpsc::RecvTimeoutError::Timeout) => false,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(anyhow!("watcher stopped")),
            }
        };
        let now = Instant::now();
        if now >= next_tick {
            next_tick = now + WATCH_TICK;
            if core.stopping.load(Ordering::Acquire) {
                core.stop();
                return Ok(());
            }
            // Started by Namelia.app: exit together with it (even if it was force-quit).
            if parent.is_some_and(|pid| !crate::platform::process_alive(pid)) {
                core.log("parent app exited; stopping");
                core.stop();
                #[cfg(unix)]
                let _ = std::fs::remove_file(config::socket_path());
                std::process::exit(0);
            }
            if core.reload.swap(false, Ordering::SeqCst) {
                drop(watcher);
                watcher = make_watcher(&core, tx.clone())?;
                let _ = core.scan_baseline();
                core.trigger_content_index();
            }
            if last_reap.elapsed() >= Duration::from_secs(5) {
                let config = core.cfg_snapshot();
                core.model.reap_idle(&config);
                core.titles.reap_idle(&config);
                core.semantic.reap_idle(&config);
                core.model.prepare_search_adapter(&config);
                last_reap = Instant::now();
            }
        } else if !worker_ready {
            continue;
        }
        let ready: Vec<PathBuf> = pending
            .iter()
            .filter(|(_, (t, _))| now.duration_since(*t) >= QUIET)
            .map(|(p, _)| p.clone())
            .collect();
        for p in ready {
            let (time, size) = pending.remove(&p).unwrap();
            let cur = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            if cur != size {
                pending.insert(p, (Instant::now(), cur)); // still being written
                continue;
            }
            match work_tx.try_send(p) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(p)) => {
                    pending.insert(p, (time, size));
                    break;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => return Ok(()),
            }
        }
    }
}

// ---------------------------------------------------------------- IPC

pub fn handle(core: &Core, req: &Value) -> Value {
    let r = (|| -> Result<Value> {
        Ok(match req["cmd"].as_str().unwrap_or("") {
            "status" => {
                let c = core.cfg_snapshot();
                #[cfg(unix)]
                let socket = Some(crate::config::socket_path());
                #[cfg(not(unix))]
                let socket: Option<PathBuf> = None;
                json!({
                    "status": core.status(),
                    "pid": std::process::id(),
                    "paused": core.paused.load(Ordering::SeqCst),
                    "mode": c.mode,
                    "model_loaded": core.model.is_loaded() || core.titles.is_loaded() || core.semantic.is_loaded(),
                    "search_model_loaded": core.search_model_loaded(),
                    "search_model_loading": core.search_model_loading(),
                    "show_search_folders": c.show_search_folders,
                    "search_other_extensions": c.search_other_extensions,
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
                name_json(&core.cfg_snapshot(), &prop, new)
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

    pub fn listen() -> Result<(Listener, String)> {
        let sock = crate::config::socket_path();
        if Stream::connect(&sock).is_ok() {
            return Err(anyhow!("another namelia daemon is already running"));
        }
        let _ = std::fs::remove_file(&sock);
        Ok((Listener::bind(&sock)?, String::new()))
    }
    pub fn connect() -> Option<(Stream, String)> {
        Some((Stream::connect(crate::config::socket_path()).ok()?, String::new()))
    }
}

#[cfg(windows)]
mod transport {
    use anyhow::{anyhow, Result};
    use serde::{Deserialize, Serialize};
    use serde_json::json;
    use std::io::{BufRead, BufReader, Read, Write};
    pub use std::net::{TcpListener as Listener, TcpStream as Stream};
    use std::time::Duration;

    const PROBE_TIMEOUT: Duration = Duration::from_millis(400);

    #[derive(Deserialize, Serialize)]
    struct IpcInfo {
        port: u16,
        token: String,
        pid: u32,
    }

    impl IpcInfo {
        fn connect(&self) -> Option<Stream> {
            Stream::connect_timeout(&([127, 0, 0, 1], self.port).into(), PROBE_TIMEOUT).ok()
        }
    }

    fn info_path() -> std::path::PathBuf {
        crate::config::support_dir().join("ipc.json")
    }

    fn read_info() -> Option<IpcInfo> {
        let info: IpcInfo = serde_json::from_slice(&std::fs::read(info_path()).ok()?).ok()?;
        (info.port != 0 && !info.token.is_empty() && crate::platform::process_alive(info.pid))
            .then_some(info)
    }

    pub fn listen() -> Result<(Listener, String)> {
        if running() {
            return Err(anyhow!("another namelia engine is already running"));
        }
        let listener = Listener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let pid = std::process::id();
        let seed = format!("{:?}{pid}{port}", std::time::SystemTime::now());
        let token = blake3::hash(seed.as_bytes()).to_hex()[..32].to_string();
        let path = info_path();
        let mut info = tempfile::NamedTempFile::new_in(crate::config::support_dir())?;
        serde_json::to_writer(&mut info, &IpcInfo { port, pid, token: token.clone() })?;
        info.persist(path)?;
        Ok((listener, token))
    }

    pub fn connect() -> Option<(Stream, String)> {
        let info = read_info()?;
        let stream = info.connect()?;
        Some((stream, info.token))
    }

    pub fn running() -> bool {
        fn probe() -> Option<bool> {
            let info = read_info()?;
            let mut stream = info.connect()?;
            stream.set_read_timeout(Some(PROBE_TIMEOUT)).ok()?;
            stream.set_write_timeout(Some(PROBE_TIMEOUT)).ok()?;
            writeln!(stream, "{}", json!({"cmd": "status", "token": info.token})).ok()?;
            let mut line = String::new();
            BufReader::new(&stream).take(64 * 1024).read_line(&mut line).ok()?;
            let response: serde_json::Value = serde_json::from_str(&line).ok()?;
            let status = &response["result"];
            Some(response["ok"].as_bool() == Some(true)
                && status["status"].is_string()
                && status["watching"].is_array()
                // Older engines have the same authenticated status response without a PID field.
                && status.get("pid").is_none_or(|pid| pid.as_u64() == Some(u64::from(info.pid))))
        }
        probe().unwrap_or(false)
    }
}

/// One watcher per support directory, including an engine that has bound IPC but has
/// yet to accept its first request. Keep the file in place after releasing its OS lock.
struct IpcListener {
    listener: transport::Listener,
    token: Arc<str>,
    _lock: std::fs::File,
}

impl IpcListener {
    fn bind() -> Result<Self> {
        let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(config::support_dir().join("engine.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(anyhow!("another namelia engine is already running")),
            Err(std::fs::TryLockError::Error(error)) => return Err(error).context("lock engine"),
        }
        let (listener, token) = transport::listen()?;
        Ok(Self { listener, token: token.into(), _lock: lock })
    }
}

fn spawn_disconnect_watcher(
    mut reader: BufReader<transport::Stream>,
    cancel: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name("search-disconnect".into()).spawn(move || {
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
    let watcher = match spawn_disconnect_watcher(reader, cancel.clone()) {
        Ok(watcher) => watcher,
        Err(error) => {
            let _ = write_stream_line(&mut stream, &json!({"ok": false, "error": format!("could not monitor client connection: {error}")}));
            return;
        }
    };
    let result = (|| -> Result<_> {
        let mut on_update = |u: crate::search::SearchUpdate| {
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
        };
        if req["cmd"] == "search_more_images" {
            let cursor = serde_json::from_value(req["cursor"].clone())?;
            core.search_more_images(cursor, &cancel, &mut on_update)
        } else {
            let q = req["query"].as_str().unwrap_or("");
            let n = req["limit"].as_u64().unwrap_or(10) as usize;
            let scope = req.get("scope").map(|v| serde_json::from_value(v.clone())).transpose()?.unwrap_or_default();
            let continue_images = req["continue_images"].as_bool().unwrap_or(false);
            core.search_streaming(q, n, &scope, continue_images, &cancel, &mut on_update)
        }
    })();
    if !cancel.load(Ordering::Relaxed) {
        let msg = match result {
            Ok((hits, cursor)) => json!({ "ok": true, "partial": false, "hits": hits, "visual_cursor": cursor }),
            Err(error) => json!({ "ok": false, "error": format!("{error:#}") }),
        };
        let _ = write_stream_line(&mut stream, &msg);
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = watcher.join();
}

fn run_ipc(core: Arc<Core>, ipc: IpcListener) {
    for stream in ipc.listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let core = core.clone();
        let token = ipc.token.clone();
        let _ = std::thread::Builder::new().spawn(move || {
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).is_err() || line.is_empty() {
                return;
            }
            let req: Value = serde_json::from_str(&line).unwrap_or(json!({}));
            if !token.is_empty() && req["token"].as_str() != Some(token.as_ref()) {
                let _ = write_stream_line(&mut stream, &json!({"ok": false, "error": "unauthorized"}));
                return;
            }
            #[cfg(unix)]
            if req["cmd"].as_str() == Some("shutdown") {
                if parent_pid().is_some() && req["pid"].as_u64() == Some(u64::from(std::process::id())) {
                    let _ = write_stream_line(&mut stream, &json!({"ok": true, "result": {}}));
                    core.stopping.store(true, Ordering::Release);
                } else {
                    let _ = write_stream_line(&mut stream, &json!({"ok": false, "error": "not the app-owned engine"}));
                }
                return;
            }
            if matches!(req["cmd"].as_str(), Some("search_stream" | "search_more_images")) {
                match stream.try_clone() {
                    Ok(reader) => handle_search_stream(&core, &req, stream, BufReader::new(reader)),
                    Err(error) => {
                        let _ = write_stream_line(&mut stream, &json!({"ok": false, "error": format!("could not read client connection: {error}")}));
                    }
                }
            } else {
                let resp = handle(&core, &req);
                let _ = write_stream_line(&mut stream, &resp);
            }
        });
    }
}

/// Is a resident engine reachable?
pub fn running() -> bool {
    #[cfg(unix)]
    { transport::connect().is_some() }
    #[cfg(windows)]
    { transport::running() }
}

/// Send a request to a running daemon (None if no daemon is running).
pub fn client(req: &Value) -> Option<Result<Value>> {
    client_with_timeout(req, Duration::from_secs(900))
}

pub fn client_with_timeout(req: &Value, timeout: Duration) -> Option<Result<Value>> {
    let (mut s, token) = transport::connect()?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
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

fn spawn_ipc(core: Arc<Core>) -> Result<()> {
    let listener = IpcListener::bind()?;
    std::thread::Builder::new().name("ipc".into()).spawn(move || run_ipc(core, listener))?;
    Ok(())
}

/// Run a resident engine on the current thread after successfully binding IPC.
pub fn run_resident(core: Arc<Core>) -> Result<()> {
    spawn_ipc(core.clone())?;
    let result = run_watch_loop(core.clone());
    core.stop();
    #[cfg(unix)]
    let _ = std::fs::remove_file(config::socket_path());
    result
}

/// Start the background threads (watcher + IPC) for the resident app.
pub fn spawn_background(core: Arc<Core>) -> Result<()> {
    spawn_ipc(core.clone())?;
    std::thread::Builder::new().name("watch".into()).spawn(move || {
        if let Err(e) = run_watch_loop(core.clone()) {
            core.log(format!("watch loop stopped: {e:#}"));
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, path: PathBuf, kind: Option<&str>, auto_name: Option<&str>, ocr_text: Option<&str>, naming_ctx: Option<crate::namer::NamingCtx>, analyzed_at: Option<i64>) -> IndexCandidate {
        IndexCandidate {
            id,
            path,
            kind: kind.map(str::to_string),
            auto_named: auto_name.is_some(),
            ocr_text: ocr_text.map(str::to_string),
            naming_ctx: naming_ctx.map(|c| serde_json::to_string(&c).unwrap()),
            analyzed_at,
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

        let now = Instant::now();
        let retries = HashMap::from([(80, now + INDEX_RETRY)]);
        let rows = [failed_mov, generic_old, generic_new, named_doc, backfilled_auto, done_ok, protected_json, outside_watch, attempted_skip];
        let mut queue: Vec<_> = rows.iter().filter_map(|row| pending_index_item(row, &cfg, &retries, now)).collect();
        queue.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
        let ids: Vec<(i64, IndexWork)> = queue.into_iter().map(|(_, id, work)| (id, work)).collect();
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
        let retried = row(80, watch.join("IMG_0002.png"), None, None, None, None, None);
        assert!(pending_index_item(&retried, &cfg, &retries, now + INDEX_RETRY).is_some());
    }

    #[test]
    fn index_queue_pages_past_newer_protected_files() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("index.sqlite")).unwrap();
        let older = db.insert_seen(&dir.path().join("IMG_1001.png"), 1, 1, 1).unwrap();
        for i in 2..=205 {
            db.insert_seen(&dir.path().join(format!("protected-{i}.json")), 1, i, 1).unwrap();
        }
        let cfg = Config { watch_dirs: vec![dir.path().to_path_buf()], ..Config::default() };
        let queue = collect_index_queue(&Mutex::new(db), &cfg, &HashMap::new(), Instant::now()).unwrap();
        assert_eq!(queue, vec![(1, older, IndexWork::ExtractContent)]);
    }

    #[cfg(unix)]
    #[test]
    fn disconnect_watcher_cancels_on_eof_and_unblocks_on_shutdown() {
        use std::os::unix::net::UnixStream;
        let (server, client) = UnixStream::pair().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let h = spawn_disconnect_watcher(BufReader::new(server), cancel.clone()).unwrap();
        drop(client);
        h.join().unwrap();
        assert!(cancel.load(Ordering::SeqCst));

        let (server2, _client2) = UnixStream::pair().unwrap();
        let writer = server2.try_clone().unwrap();
        let cancel2 = Arc::new(AtomicBool::new(false));
        let h2 = spawn_disconnect_watcher(BufReader::new(server2), cancel2.clone()).unwrap();
        let _ = writer.shutdown(std::net::Shutdown::Both);
        h2.join().unwrap();
        assert!(cancel2.load(Ordering::SeqCst));
    }
}
