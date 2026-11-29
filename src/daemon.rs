//! Resident loop: FSEvents watcher with debounce, idle model unloading, and a local
//! local IPC (Unix socket on macOS, token-guarded localhost TCP on Windows) so the CLI and the
//! desktop UI share one loaded model.
use crate::core::Core;
use anyhow::{anyhow, Result};
use notify::{EventKind, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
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

/// Blocking watch loop (run on a background thread).
pub fn run_watch_loop(core: Arc<Core>) -> Result<()> {
    let n = core.scan_baseline()?;
    core.log(format!("baseline: {n} new existing file(s) recorded (not renamed)"));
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
                core.model.shutdown();
                core.titles.shutdown();
                std::process::exit(0);
            }
        }
        if last_reap.elapsed() > Duration::from_secs(5) {
            let config = core.cfg();
            core.model.reap_idle(&config);
            core.titles.reap_idle(&config);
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
                json!({
                    "status": core.status(),
                    "paused": core.paused.load(Ordering::SeqCst),
                    "mode": c.mode,
                    "model_loaded": core.model.is_loaded() || core.titles.is_loaded(),
                    "watching": c.watch_dirs,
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
        "options": prop.options(cfg.name_max_chars),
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
                let resp = if transport::authorized(&req) {
                    handle(&core, &req)
                } else {
                    json!({"ok": false, "error": "unauthorized"})
                };
                let mut s = stream;
                let _ = writeln!(s, "{resp}");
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
