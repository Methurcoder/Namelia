//! Menu-bar app (no Dock icon). Dialogs use AppleScript, so no UI toolkit is bundled.
use crate::config::{config_path, Mode};
use crate::core::Core;
use crate::daemon;
use crate::fsutil::notify;
use crate::platform::{as_str, osascript};
use anyhow::Result;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::TrayIconBuilder;

fn search_dialog(core: Arc<Core>) {
    let Some(q) = osascript(
        "text returned of (display dialog \"自然文で検索 / Search in natural language\" default answer \"\" with title \"Namelia\")",
    ) else {
        return;
    };
    let q = q.trim().to_string();
    if q.is_empty() {
        return;
    }
    notify("Namelia", &format!("検索中… 「{q}」"));
    let hits = match core.search(&q, 15, &crate::search::SearchScope::default()) {
        Ok(h) => h,
        Err(e) => {
            notify("Namelia: search failed", &format!("{e:#}"));
            return;
        }
    };
    if hits.is_empty() {
        osascript(&format!("display dialog {} buttons {{\"OK\"}} with title \"Namelia\"", as_str(&format!("「{q}」に一致するファイルはありません / No matches"))));
        return;
    }
    let items: Vec<String> = hits
        .iter()
        .enumerate()
        .map(|(i, h)| format!("{:>2}. {}  ({:.0}%)", i + 1, std::path::Path::new(&h.path).file_name().unwrap().to_string_lossy(), h.score * 100.0))
        .collect();
    let list = items.iter().map(|s| as_str(s)).collect::<Vec<_>>().join(", ");
    let Some(sel) = osascript(&format!(
        "set r to choose from list {{{list}}} with title \"Namelia\" with prompt {} OK button name \"Finderで表示\"\nif r is false then return \"\"\nreturn item 1 of r",
        as_str(&format!("「{q}」の検索結果"))
    )) else {
        return;
    };
    if let Some(idx) = items.iter().position(|s| *s == sel) {
        let path = &hits[idx].path;
        let _ = std::process::Command::new("/usr/bin/open").args(["-R", path]).spawn();
        let shown: Vec<String> = hits.iter().map(|h| h.path.clone()).collect();
        core.record_open(&q, path, &shown);
    }
}

pub fn run(core: Arc<Core>) -> Result<()> {
    daemon::spawn_background(core.clone());

    let mut event_loop = EventLoopBuilder::new().build();
    event_loop.set_activation_policy(ActivationPolicy::Accessory);

    let cfg = core.cfg();
    let menu = Menu::new();
    let status = MenuItem::new("Namelia", false, None);
    let search = MenuItem::new("検索… / Search…", true, None);
    let undo = MenuItem::new("直前の変更を元に戻す / Undo last change", true, None);
    let pause = CheckMenuItem::new("一時停止 / Pause watching", true, false, None);
    let adv = CheckMenuItem::new("Advancedモード (d1-2B, 高精度)", true, cfg.mode == Mode::Advanced, None);
    let conv = CheckMenuItem::new("拡張子変更で形式も変換 / Convert on extension change", true, cfg.convert_on_extension_change, None);
    let settings = MenuItem::new("設定ファイルを開く / Open settings…", true, None);
    let quit = MenuItem::new("終了 / Quit", true, None);
    menu.append_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &search,
        &undo,
        &PredefinedMenuItem::separator(),
        &pause,
        &adv,
        &conv,
        &settings,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;

    let mut tray = None;
    let rx = MenuEvent::receiver();
    let mut last_status = Instant::now() - Duration::from_secs(10);
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(400));
        if let Event::NewEvents(StartCause::Init) = event {
            tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu.clone()))
                .with_title("名")
                .with_tooltip("Namelia — AI naming & search")
                .build()
                .ok();
        }
        if last_status.elapsed() > Duration::from_secs(2) {
            let c = core.cfg();
            status.set_text(format!(
                "{} · {} · {}",
                if core.paused.load(Ordering::SeqCst) { "一時停止中" } else { "監視中" },
                if c.mode == Mode::Advanced { "d1-2B" } else { "d1-omni-600M" },
                if core.model.is_loaded() { "model loaded" } else { "model idle" }
            ));
            last_status = Instant::now();
        }
        while let Ok(ev) = rx.try_recv() {
            let id = ev.id;
            if id == *search.id() {
                let c = core.clone();
                std::thread::spawn(move || search_dialog(c));
            } else if id == *undo.id() {
                let c = core.clone();
                std::thread::spawn(move || match c.undo_last(1) {
                    Ok(v) if !v.is_empty() => notify("Namelia", &format!("元に戻しました: {}", v[0].1.file_name().unwrap().to_string_lossy())),
                    Ok(_) => notify("Namelia", "元に戻す操作はありません / nothing to undo"),
                    Err(e) => notify("Namelia: undo failed", &format!("{e:#}")),
                });
            } else if id == *pause.id() {
                core.paused.store(pause.is_checked(), Ordering::SeqCst);
            } else if id == *adv.id() {
                let mut c = core.cfg();
                c.mode = if adv.is_checked() { Mode::Advanced } else { Mode::Standard };
                core.model.shutdown();
                if let Err(e) = core.set_cfg(c) {
                    notify("Namelia", &format!("{e:#}"));
                }
            } else if id == *conv.id() {
                let mut c = core.cfg();
                c.convert_on_extension_change = conv.is_checked();
                if let Err(e) = core.set_cfg(c) {
                    notify("Namelia", &format!("{e:#}"));
                }
            } else if id == *settings.id() {
                let _ = std::process::Command::new("/usr/bin/open").args(["-t"]).arg(config_path()).spawn();
            } else if id == *quit.id() {
                core.model.shutdown();
                let _ = std::fs::remove_file(crate::config::socket_path());
                tray.take();
                *control_flow = ControlFlow::Exit;
            }
        }
    });
}
