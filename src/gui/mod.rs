//! Desktop app (Windows; also runs on macOS for development). The home and tray open
//! separate search, settings, and history windows. The engine runs in-process.
//! A second launch (Explorer menu, namelia:// URL) forwards its request to the running app.
mod app;
#[cfg(windows)]
mod update;

use crate::core::Core;
use crate::{config, daemon};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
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
struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    fn try_acquire(path: &Path) -> Result<Option<Self>> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
            options.share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0);
        }
        let file = options.open(path).context("opening the app instance lock")?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(err)) => Err(err).context("locking the app instance"),
        }
    }
}

fn forward(action: &Action) -> bool {
    matches!(daemon::client_with_timeout(&action_json(action), Duration::from_secs(1)), Some(Ok(_)))
}

pub fn launch(launch: Launch) -> Result<()> {
    let lock_path = config::support_dir().join("app.lock");
    let started = Instant::now();
    let _lock = loop {
        if forward(&launch.action) {
            return Ok(());
        }
        if let Some(lock) = InstanceLock::try_acquire(&lock_path)? {
            break lock;
        }
        if started.elapsed() >= Duration::from_secs(20) {
            anyhow::bail!("Namelia is starting in another process");
        }
        std::thread::sleep(Duration::from_millis(250));
    };

    // A CLI engine without a GUI can own the folders too. Check once we know that no other GUI
    // is bringing up its IPC endpoint, then let daemon startup reserve the endpoint atomically.
    if daemon::running() {
        if forward(&launch.action) {
            return Ok(());
        }
        anyhow::bail!("another Namelia engine is already running (quit it first)");
    }
    let core = Arc::new(Core::new()?);
    #[cfg(windows)]
    if std::env::var_os("NAMELIA_SKIP_SHELL_REGISTRATION").as_deref() != Some(std::ffi::OsStr::new("1")) {
        if let Ok(exe) = std::env::current_exe() {
            // Explorer menu + namelia:// point at the most recently launched normal copy.
            if let Err(e) = crate::platform::register_shell(&exe) {
                core.log(format!("shell registration failed: {e:#}"));
            }
        }
    }
    let res = app::run(core.clone(), launch.action).context("desktop UI");
    core.stop();
    res
}

#[cfg(windows)]
fn offer_vc_runtime_download() {
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

    let download = "ダウンロード";
    let answer = MessageDialog::new()
        .set_title("Namelia — AI推論の準備")
        .set_description("AIで命名・検索するには Microsoft Visual C++ 再頒布可能パッケージ（x64）が必要です。Microsoft からダウンロードしますか？

ダウンロード後にインストーラーを実行してください。「後で」を選ぶと、そのままNameliaを開きます。")
        .set_level(MessageLevel::Info)
        .set_buttons(MessageButtons::OkCancelCustom(download.into(), "後で".into()))
        .show();
    if answer == MessageDialogResult::Custom(download.into()) {
        if crate::platform::open_vc_runtime_download().is_err() {
            MessageDialog::new()
                .set_title("Microsoftのダウンロードを開けませんでした")
                .set_description(crate::platform::VC_RUNTIME_DOWNLOAD)
                .set_level(MessageLevel::Warning)
                .show();
        }
    }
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

/// App icon (RGBA, `size`²) from the shipped artwork (assets/namelia-icon.svg).
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let src: &[u8] = if size <= 32 {
        include_bytes!("../../assets/png/namelia-32.png")
    } else if size <= 64 {
        include_bytes!("../../assets/png/namelia-64.png")
    } else {
        include_bytes!("../../assets/png/namelia-256.png")
    };
    image::load_from_memory(src)
        .map(|i| i.resize_exact(size, size, image::imageops::FilterType::Lanczos3).to_rgba8().into_raw())
        .unwrap_or_else(|_| vec![0; (size * size * 4) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_lock_survives_empty_file_and_releases_with_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.lock");
        let owner = InstanceLock::try_acquire(&path).unwrap().unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        assert!(InstanceLock::try_acquire(&path).unwrap().is_none());
        drop(owner);
        assert!(InstanceLock::try_acquire(&path).unwrap().is_some());
    }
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
