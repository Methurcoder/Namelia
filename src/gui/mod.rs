//! Desktop app (Windows; also runs on macOS for development): tray icon + one window with the
//! guide, search, rename and settings pages. The engine (watcher, model, IPC) runs in-process.
//! A second launch (Explorer menu, namelia:// URL) forwards its request to the running app.
mod app;

use crate::core::Core;
use crate::{config, daemon};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What the app should do when it starts (or what a second launch asks the running app to do).
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Action {
    #[default]
    Guide,
    Search(Option<String>),
    Rename(Vec<PathBuf>),
    Restore(Vec<PathBuf>),
    Settings,
    /// Start hidden in the tray (sign-in item).
    Background,
}

#[derive(Debug, Clone, Default)]
pub struct Launch {
    pub action: Action,
}

impl Launch {
    pub fn from_args(args: impl Iterator<Item = String>) -> Self {
        let args: Vec<String> = args.collect();
        let paths = |from: usize| -> Vec<PathBuf> {
            args[from..].iter().filter(|a| !a.starts_with("--")).map(PathBuf::from).collect()
        };
        let action = match args.first().map(String::as_str) {
            Some("--background") => Action::Background,
            Some("--rename") => Action::Rename(paths(1)),
            Some("--restore") => Action::Restore(paths(1)),
            Some("--settings") => Action::Settings,
            Some("--search") => Action::Search(args.get(1).cloned()),
            Some("--url") => args.get(1).map(|u| parse_url(u)).unwrap_or_default(),
            Some(a) if a.starts_with("namelia:") => parse_url(a),
            _ => Action::Guide,
        };
        Launch { action }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// namelia://search?q=…  ·  namelia://rename?path=…  ·  namelia://settings
pub fn parse_url(url: &str) -> Action {
    let rest = url.trim_start_matches("namelia:").trim_start_matches("//");
    let (host, query) = rest.split_once('?').unwrap_or((rest, ""));
    let params: Vec<(String, String)> = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), percent_decode(v)))
        .collect();
    let get = |k: &'static str| params.iter().filter(move |(n, _)| n == k).map(|(_, v)| v.clone());
    match host.trim_end_matches('/') {
        "search" => Action::Search(get("q").next()),
        "rename" => Action::Rename(get("path").map(PathBuf::from).collect()),
        "restore" => Action::Restore(get("path").map(PathBuf::from).collect()),
        "settings" => Action::Settings,
        _ => Action::Guide,
    }
}

fn action_json(a: &Action) -> Value {
    match a {
        Action::Guide => json!({"cmd": "ui", "action": "guide"}),
        Action::Background => json!({"cmd": "ui", "action": "none"}),
        Action::Settings => json!({"cmd": "ui", "action": "settings"}),
        Action::Search(q) => json!({"cmd": "ui", "action": "search", "q": q}),
        Action::Rename(p) => json!({"cmd": "ui", "action": "rename", "paths": p}),
        Action::Restore(p) => json!({"cmd": "ui", "action": "restore", "paths": p}),
    }
}

pub fn action_from_json(v: &Value) -> Action {
    let paths = || -> Vec<PathBuf> {
        v["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(PathBuf::from).collect()
    };
    match v["action"].as_str().unwrap_or("") {
        "search" => Action::Search(v["q"].as_str().map(String::from)),
        "rename" => Action::Rename(paths()),
        "restore" => Action::Restore(paths()),
        "settings" => Action::Settings,
        "none" => Action::Background,
        _ => Action::Guide,
    }
}

/// Lock so that several processes started at once (multi-select in Explorer) elect one app.
struct InstanceLock(PathBuf);

impl InstanceLock {
    fn try_acquire() -> Option<Self> {
        let p = config::support_dir().join("app.lock");
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(mut f) => {
                    use std::io::Write;
                    let _ = write!(f, "{}", std::process::id());
                    return Some(InstanceLock(p));
                }
                Err(_) => {
                    let pid: Option<u32> = std::fs::read_to_string(&p).ok().and_then(|s| s.trim().parse().ok());
                    if pid.is_none_or(|pid| !crate::platform::process_alive(pid)) {
                        let _ = std::fs::remove_file(&p);
                        continue;
                    }
                    return None;
                }
            }
        }
        None
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn forward(action: &Action) -> bool {
    matches!(daemon::client(&action_json(action)), Some(Ok(_)))
}

pub fn launch(launch: Launch) -> Result<()> {
    // Already running: hand the request over.
    if forward(&launch.action) {
        return Ok(());
    }
    // An engine without a desktop UI (e.g. Namelia.app's on macOS) owns the folders: never start a
    // second watcher next to it.
    if daemon::running() {
        anyhow::bail!("another Namelia engine is already running (quit it first)");
    }
    let lock = match InstanceLock::try_acquire() {
        Some(l) => l,
        None => {
            // Another process is starting the app right now: wait for it, then forward.
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(250));
                if forward(&launch.action) {
                    return Ok(());
                }
            }
            anyhow::bail!("Namelia is starting in another process");
        }
    };

    let core = Arc::new(Core::new()?);
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        // Explorer menu + namelia:// always point at this copy (HKCU, no admin rights).
        if let Err(e) = crate::platform::register_shell(&exe) {
            core.log(format!("shell registration failed: {e:#}"));
        }
    }
    daemon::spawn_background(core.clone());
    let res = app::run(core.clone(), launch.action).context("desktop UI");
    core.model.shutdown();
    drop(lock);
    res
}

/// Japanese-capable system font for egui (Yu Gothic / Meiryo on Windows, Hiragino on macOS).
pub fn japanese_font() -> Option<Vec<u8>> {
    let candidates: &[&str] = if cfg!(windows) {
        &[
            r"C:\Windows\Fonts\YuGothM.ttc",
            r"C:\Windows\Fonts\meiryo.ttc",
            r"C:\Windows\Fonts\msgothic.ttc",
            r"C:\Windows\Fonts\YuGothR.ttc",
        ]
    } else {
        &[
            "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/Library/Fonts/Arial Unicode.ttf",
        ]
    };
    candidates.iter().find_map(|p| std::fs::read(p).ok())
}

/// App icon (RGBA, `size`²): a rounded blue tile with a photo and a name tag.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut px = vec![0u8; (size * size * 4) as usize];
    let r = s * 0.22;
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // rounded square mask
            let dx = (fx - s / 2.0).abs() - (s / 2.0 - r);
            let dy = (fy - s / 2.0).abs() - (s / 2.0 - r);
            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() - r;
            if d > 0.5 {
                continue;
            }
            let a = (0.5 - d).clamp(0.0, 1.0);
            let t = fy / s;
            let mut c = [(40.0 + 30.0 * t) as u8, (110.0 + 30.0 * t) as u8, (230.0 - 20.0 * t) as u8];
            // photo frame
            let (u, v) = (fx / s, fy / s);
            if (0.2..0.8).contains(&u) && (0.22..0.66).contains(&v) {
                c = [245, 248, 255];
                let mountain = v > 0.66 - (0.3 - (u - 0.42).abs()).max(0.0) * 1.1;
                let sun = ((u - 0.66).powi(2) + (v - 0.34).powi(2)).sqrt() < 0.06;
                if mountain {
                    c = [70, 170, 120];
                } else if sun {
                    c = [255, 196, 60];
                }
            }
            // name tag
            if (0.2..0.8).contains(&u) && (0.72..0.8).contains(&v) {
                c = [255, 255, 255];
            }
            let i = ((y * size + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], (a * 255.0) as u8]);
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls_and_args() {
        assert_eq!(parse_url("namelia://search?q=%E6%B5%B7%E3%81%AE%E5%86%99%E7%9C%9F"), Action::Search(Some("海の写真".into())));
        assert_eq!(parse_url("namelia://search?q=sales+report"), Action::Search(Some("sales report".into())));
        assert_eq!(parse_url("namelia://settings"), Action::Settings);
        assert_eq!(
            parse_url("namelia://rename?path=C%3A%5Ca.png&path=C%3A%5Cb.png"),
            Action::Rename(vec![PathBuf::from(r"C:\a.png"), PathBuf::from(r"C:\b.png")])
        );
        let l = Launch::from_args(["--rename".to_string(), "x.png".into()].into_iter());
        assert_eq!(l.action, Action::Rename(vec![PathBuf::from("x.png")]));
        assert_eq!(Launch::from_args(std::iter::empty()).action, Action::Guide);
        assert_eq!(action_from_json(&action_json(&Action::Search(Some("q".into())))), Action::Search(Some("q".into())));
        assert_eq!(icon_rgba(32).len(), 32 * 32 * 4);
    }
}
