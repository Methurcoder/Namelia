use crate::update::{self, UpdateInfo};
use eframe::egui;
use std::sync::{Arc, Mutex};

/// A release check and download run outside egui's event loop.
#[derive(Default)]
pub(super) struct UpdateSettings {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    busy: bool,
    available: Option<UpdateInfo>,
    message: Option<(String, bool)>,
}

impl UpdateSettings {
    pub(super) fn show(&self, ui: &mut egui::Ui, restart: impl FnOnce() + Send + 'static) {
        let mut state = self.state.lock().unwrap();
        ui.label(format!("現在のバージョン  {}", env!("CARGO_PKG_VERSION")));
        let check = ui.horizontal(|ui| {
            let check = ui.add_enabled(!state.busy, egui::Button::new("アップデートを確認")).clicked();
            if state.busy {
                ui.spinner();
            }
            check
        }).inner;

        let mut install = None;
        if let Some(info) = &state.available {
            ui.separator();
            ui.label(format!("新しいバージョン  {}", info.tag));
            if info.can_install
                && ui.add_enabled(!state.busy, egui::Button::new("アップデートして再起動")).clicked()
            {
                install = Some(info.tag.clone());
            }
            ui.hyperlink_to("更新内容とダウンロードを開く", &info.release_url);
        }
        if let Some((message, failed)) = &state.message {
            ui.colored_label(
                if *failed { ui.visuals().error_fg_color } else { ui.visuals().weak_text_color() },
                message,
            );
        }
        if check {
            state.available = None;
            state.busy = true;
            state.message = Some(("アップデートを確認しています…".into(), false));
            let state = self.state.clone();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let result = update::check();
                let mut state = state.lock().unwrap();
                state.busy = false;
                state.message = match result {
                    Ok(Some(info)) => {
                        state.available = Some(info);
                        None
                    }
                    Ok(None) => Some(("最新版を使用しています。".into(), false)),
                    Err(error) => Some((format!("{error:#}"), true)),
                };
                ctx.request_repaint();
            });
        }
        if let Some(tag) = install {
            state.busy = true;
            state.message = Some(("アップデートをダウンロードして検証しています…".into(), false));
            let state = self.state.clone();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let result = (|| {
                    let exe = std::env::current_exe()?;
                    let root = exe.parent().ok_or_else(|| anyhow::anyhow!("Nameliaの保存先が不明です"))?;
                    update::prepare(&tag, root, std::process::id())
                })();
                match result {
                    Ok(()) => restart(),
                    Err(error) => {
                        let mut state = state.lock().unwrap();
                        state.busy = false;
                        state.message = Some((format!("{error:#}"), true));
                    }
                }
                ctx.request_repaint();
            });
        }
    }
}
