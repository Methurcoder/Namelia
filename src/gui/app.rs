//! The window (guide / search / rename / settings) and the tray menu.
use super::{action_from_json, icon_rgba, japanese_font, Action};
use crate::config::{Config, Mode, NameLang};
use crate::core::Core;
use crate::search::{Hit, SearchMedia, SearchScope};
use eframe::egui;
use egui::{Color32, RichText, Vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Page {
    Guide,
    Search,
    Rename,
    History,
    Settings,
}

enum Msg {
    Do(Action),
    Tidy,
    History,
    Show,
    Undo,
    TogglePause,
    Quit,
}

pub fn run(core: Arc<Core>, first: Action) -> anyhow::Result<()> {
    let visible = first != Action::Background;
    let icon = egui::IconData { rgba: icon_rgba(64), width: 64, height: 64 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Namelia")
            .with_inner_size([780.0, 580.0])
            .with_min_inner_size([560.0, 420.0])
            .with_visible(visible)
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };
    let (tx, rx) = channel();
    eframe::run_native(
        "Namelia",
        options,
        Box::new(move |cc| Ok(Box::new(NameliaApp::new(cc, core, tx, rx, first)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

// ------------------------------------------------------------------ thumbnails

type Pixels = Option<(u32, u32, Vec<u8>)>;

struct Thumbs {
    tex: HashMap<PathBuf, Option<egui::TextureHandle>>,
    queue: Sender<PathBuf>,
    done: Arc<Mutex<Vec<(PathBuf, Pixels)>>>,
}

impl Thumbs {
    fn new(ctx: &egui::Context) -> Self {
        let (queue, rx) = channel::<PathBuf>();
        let rx = Arc::new(Mutex::new(rx));
        let done = Arc::new(Mutex::new(Vec::new()));
        for _ in 0..2 {
            let (rx, done, ctx) = (rx.clone(), done.clone(), ctx.clone());
            std::thread::spawn(move || loop {
                let Ok(path) = rx.lock().unwrap().recv() else { break };
                let px = make_thumb(&path);
                done.lock().unwrap().push((path, px));
                ctx.request_repaint();
            });
        }
        Thumbs { tex: HashMap::new(), queue, done }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        for (path, px) in self.done.lock().unwrap().drain(..) {
            let t = px.map(|(w, h, rgba)| {
                let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                ctx.load_texture(path.display().to_string(), img, egui::TextureOptions::LINEAR)
            });
            self.tex.insert(path, t);
        }
    }

    fn get(&mut self, path: &Path) -> Option<&egui::TextureHandle> {
        if !self.tex.contains_key(path) {
            self.tex.insert(path.to_path_buf(), None);
            let _ = self.queue.send(path.to_path_buf());
            return None;
        }
        self.tex.get(path).and_then(|t| t.as_ref())
    }
}

fn make_thumb(path: &Path) -> Pixels {
    if let Some(px) = crate::imaging::rgba_thumbnail(path, 192) {
        return Some(px);
    }
    let dir = tempfile::tempdir().ok()?;
    let kind = crate::namer::kind_of(path);
    if kind == crate::media::Kind::Audio {
        return None;
    }
    let jpg = if matches!(kind, crate::media::Kind::Video | crate::media::Kind::Document) {
        crate::platform::poster_frame(path, 192, dir.path()).ok().flatten()?
    } else {
        let out = dir.path().join("t.jpg");
        crate::platform::thumbnail(path, 192, &out).ok()?;
        out
    };
    crate::imaging::rgba_thumbnail(&jpg, 192)
}

fn thumb(ui: &mut egui::Ui, thumbs: &mut Thumbs, path: &Path, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    match thumbs.get(path) {
        Some(t) => {
            let ts = t.size_vec2();
            let k = (size / ts.x).min(size / ts.y);
            let r = egui::Rect::from_center_size(rect.center(), ts * k);
            egui::Image::new(t).paint_at(ui, r);
        }
        None => {
            ui.painter().rect_filled(rect, 6.0, ui.visuals().faint_bg_color);
        }
    }
}

// ------------------------------------------------------------------ page state

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Relevance,
    NameAsc,
    NameDesc,
}

struct SearchState {
    query: String,
    folder: Option<PathBuf>,
    media: Option<SearchMedia>,
    order: Order,
    hits: Vec<Hit>,
    submitted: String,
    busy: bool,
    message: Option<String>,
    req: u64,
    result: Arc<Mutex<Option<(u64, Result<Vec<Hit>, String>)>>>,
    focus: bool,
}

struct RenameItem {
    path: PathBuf,
    options: Vec<String>,
    /// index into options; == options.len() means "custom"
    choice: usize,
    custom: String,
    loading: bool,
    error: Option<String>,
    result: Option<String>,
    /// Bulk folder tidy: only checked files are renamed.
    include: bool,
}

struct SettingsState {
    cfg: Config,
    saved_json: String,
    changed_at: Option<Instant>,
    note: Option<(String, bool)>,
    tab: usize,
    warming: Arc<Mutex<Option<String>>>,
}

pub struct NameliaApp {
    core: Arc<Core>,
    page: Page,
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    visible: bool,
    quitting: bool,
    status: String,
    status_at: Instant,
    thumbs: Thumbs,
    search: SearchState,
    rename: Arc<Mutex<Vec<RenameItem>>>,
    renaming: bool,
    /// The rename page is a bulk dry run of a folder (checkboxes, "N件の名前を変更").
    rename_selectable: bool,
    rename_title: Option<String>,
    history: Vec<crate::db::HistoryRow>,
    history_note: Option<String>,
    settings: SettingsState,
    _tray: Option<TrayIcon>,
    status_item: MenuItem,
    pause_item: CheckMenuItem,
    _hotkeys: Option<global_hotkey::GlobalHotKeyManager>,
    /// Started at sign-in: hide the window as soon as it exists.
    start_hidden: bool,
}

const ACCENT: Color32 = Color32::from_rgb(52, 120, 246);

impl NameliaApp {
    fn new(cc: &eframe::CreationContext<'_>, core: Arc<Core>, tx: Sender<Msg>, rx: Receiver<Msg>, first: Action) -> Self {
        let ctx = cc.egui_ctx.clone();
        // Fonts: system Japanese font as fallback for every family.
        if let Some(bytes) = japanese_font() {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert("jp".into(), Arc::new(egui::FontData::from_owned(bytes)));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                // First, so Latin and Japanese share one baseline.
                fonts.families.entry(fam).or_default().insert(0, "jp".into());
            }
            ctx.set_fonts(fonts);
        }
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            ctx.style_mut_of(theme, |s| {
                s.spacing.item_spacing = Vec2::new(8.0, 8.0);
                s.spacing.button_padding = Vec2::new(10.0, 5.0);
            });
        }

        // Requests from other processes (Explorer menu, URLs) -> this window.
        {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            let tx = Mutex::new(tx);
            core.set_ui_sink(Box::new(move |v| {
                let _ = tx.lock().unwrap().send(Msg::Do(action_from_json(&v)));
                ctx.request_repaint();
            }));
        }

        // Tray icon + menu.
        let status_item = MenuItem::with_id("status", "Namelia", false, None);
        let pause_item = CheckMenuItem::with_id("pause", "一時停止", true, false, None);
        let menu = Menu::new();
        let _ = menu.append_items(&[
            &status_item,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("search", "検索…\tCtrl+Alt+N", true, None),
            &MenuItem::with_id("rename", "ファイルの名前を付け直す…", true, None),
            &MenuItem::with_id("tidy", "フォルダをまとめて整理…", true, None),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("history", "変更の履歴…", true, None),
            &MenuItem::with_id("undo", "直前の変更を元に戻す", true, None),
            &pause_item,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("guide", "使い方…", true, None),
            &MenuItem::with_id("settings", "設定…", true, None),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quit", "Nameliaを終了", true, None),
        ]);
        {
            let (tx, ctx) = (Mutex::new(tx.clone()), ctx.clone());
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                let msg = match e.id().0.as_str() {
                    "search" => Msg::Do(Action::Search(None)),
                    "rename" => Msg::Do(Action::Rename(vec![])),
                    "tidy" => Msg::Tidy,
                    "history" => Msg::History,
                    "undo" => Msg::Undo,
                    "pause" => Msg::TogglePause,
                    "guide" => Msg::Do(Action::Guide),
                    "settings" => Msg::Do(Action::Settings),
                    "quit" => Msg::Quit,
                    _ => return,
                };
                let _ = tx.lock().unwrap().send(msg);
                ctx.request_repaint();
            }));
        }
        {
            let (tx, ctx) = (Mutex::new(tx.clone()), ctx.clone());
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    let _ = tx.lock().unwrap().send(Msg::Show);
                    ctx.request_repaint();
                }
            }));
        }
        let tray = tray_icon::Icon::from_rgba(icon_rgba(32), 32, 32).ok().and_then(|icon| {
            TrayIconBuilder::new()
                .with_icon(icon)
                .with_tooltip("Namelia — AIで名前付け・検索")
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()
                .ok()
        });

        // Ctrl+Alt+N anywhere: open search (Spotlight-like).
        let hotkeys = global_hotkey::GlobalHotKeyManager::new().ok().and_then(|m| {
            use global_hotkey::hotkey::{Code, HotKey, Modifiers};
            m.register(HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyN)).ok()?;
            let (tx, ctx) = (Mutex::new(tx.clone()), ctx.clone());
            global_hotkey::GlobalHotKeyEvent::set_event_handler(Some(move |e: global_hotkey::GlobalHotKeyEvent| {
                if e.state == global_hotkey::HotKeyState::Pressed {
                    let _ = tx.lock().unwrap().send(Msg::Do(Action::Search(None)));
                    ctx.request_repaint();
                }
            }));
            Some(m)
        });

        let cfg = core.cfg();
        let mut app = NameliaApp {
            page: Page::Guide,
            rx,
            tx,
            visible: first != Action::Background,
            quitting: false,
            status: String::new(),
            status_at: Instant::now() - Duration::from_secs(10),
            thumbs: Thumbs::new(&ctx),
            search: SearchState {
                query: String::new(),
                folder: None,
                media: None,
                order: Order::Relevance,
                hits: vec![],
                submitted: String::new(),
                busy: false,
                message: None,
                req: 0,
                result: Arc::new(Mutex::new(None)),
                focus: true,
            },
            rename: Arc::new(Mutex::new(vec![])),
            renaming: false,
            rename_selectable: false,
            rename_title: None,
            history: vec![],
            history_note: None,
            settings: SettingsState {
                saved_json: serde_json::to_string(&cfg).unwrap_or_default(),
                cfg,
                changed_at: None,
                note: None,
                tab: 0,
                warming: Arc::new(Mutex::new(None)),
            },
            _tray: tray,
            status_item,
            pause_item,
            _hotkeys: hotkeys,
            start_hidden: first == Action::Background,
            core,
        };
        app.handle(&ctx, first);
        app
    }

    fn show(&mut self, ctx: &egui::Context) {
        self.visible = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn handle(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Background => return,
            Action::Guide => self.page = Page::Guide,
            Action::Settings => {
                self.reload_settings();
                self.page = Page::Settings;
            }
            Action::Search(q) => {
                self.page = Page::Search;
                self.search.focus = true;
                if let Some(q) = q.filter(|q| !q.trim().is_empty()) {
                    self.search.query = q;
                    self.start_search(ctx);
                }
            }
            Action::Rename(paths) => {
                let paths = if paths.is_empty() { pick_media_files() } else { paths };
                if paths.is_empty() {
                    return;
                }
                self.start_rename(ctx, paths);
            }
            Action::Restore(paths) => {
                let core = self.core.clone();
                std::thread::spawn(move || {
                    let (mut ok, mut bad) = (vec![], vec![]);
                    for p in paths {
                        match core.restore_file(&p) {
                            Ok(to) => ok.push(crate::fsutil::name_of(&to)),
                            Err(e) => bad.push(format!("{}: {e:#}", crate::fsutil::name_of(&p))),
                        }
                    }
                    if !ok.is_empty() {
                        crate::platform::notify("元の名前に戻しました", &ok.join("\n"));
                    }
                    if !bad.is_empty() {
                        crate::platform::notify("戻せませんでした", &bad.join("\n"));
                    }
                });
                return;
            }
        }
        self.show(ctx);
    }

    fn reload_settings(&mut self) {
        let cfg = self.core.cfg();
        self.settings.saved_json = serde_json::to_string(&cfg).unwrap_or_default();
        self.settings.cfg = cfg;
        self.settings.changed_at = None;
    }

    // ---------------------------------------------------------------- search

    fn start_search(&mut self, ctx: &egui::Context) {
        let q = self.search.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.search.req += 1;
        let id = self.search.req;
        self.search.busy = true;
        self.search.message = None;
        self.search.hits.clear();
        self.search.submitted = q.clone();
        let (core, slot, ctx) = (self.core.clone(), self.search.result.clone(), ctx.clone());
        let scope = SearchScope { folder: self.search.folder.clone(), media: self.search.media };
        std::thread::spawn(move || {
            let r = core.search(&q, 30, &scope).map_err(|e| format!("{e:#}"));
            *slot.lock().unwrap() = Some((id, r));
            ctx.request_repaint();
        });
    }

    fn poll_search(&mut self) {
        let Some((id, r)) = self.search.result.lock().unwrap().take() else { return };
        if id != self.search.req {
            return;
        }
        self.search.busy = false;
        match r {
            Ok(h) => {
                if h.is_empty() {
                    self.search.message = Some(format!("この範囲で「{}」に一致するファイルはありません", self.search.submitted));
                }
                self.search.hits = h;
            }
            Err(e) => self.search.message = Some(e),
        }
    }

    fn opened(&self, hit: &Hit) {
        let shown: Vec<String> = if self.search.order == Order::Relevance {
            self.search.hits.iter().map(|h| h.path.clone()).collect()
        } else {
            vec![]
        };
        self.core.record_open(&self.search.submitted, &hit.path, &shown);
    }

    fn search_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            let te = egui::TextEdit::singleline(&mut self.search.query)
                .hint_text("例：Amazonの請求書、海の写真、先週の会議メモ")
                .desired_width(ui.available_width() - 90.0)
                .font(egui::TextStyle::Heading);
            let r = ui.add(te);
            if self.search.focus {
                r.request_focus();
                self.search.focus = false;
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add_enabled(!self.search.busy, egui::Button::new("検索")).clicked() || enter {
                self.start_search(&ctx);
            }
        });
        ui.horizontal_wrapped(|ui| {
            let folder_label = match &self.search.folder {
                Some(f) => format!("フォルダ: {}", f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
                None => "すべてのフォルダ".into(),
            };
            if ui.button(folder_label).on_hover_text("このフォルダ（サブフォルダを含む）に絞り込む").clicked() {
                if let Some(d) = rfd::FileDialog::new().set_title("検索するフォルダ").pick_folder() {
                    self.search.folder = Some(d);
                }
            }
            if self.search.folder.is_some() && ui.small_button("解除").clicked() {
                self.search.folder = None;
            }
            egui::ComboBox::from_id_salt("media")
                .selected_text(match self.search.media {
                    None => "すべての種類",
                    Some(SearchMedia::Image) => "画像のみ",
                    Some(SearchMedia::Video) => "動画のみ",
                    Some(SearchMedia::Document) => "書類のみ",
                    Some(SearchMedia::Audio) => "音声のみ",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.search.media, None, "すべての種類");
                    ui.selectable_value(&mut self.search.media, Some(SearchMedia::Image), "画像のみ");
                    ui.selectable_value(&mut self.search.media, Some(SearchMedia::Video), "動画のみ");
                    ui.selectable_value(&mut self.search.media, Some(SearchMedia::Document), "書類のみ");
                    ui.selectable_value(&mut self.search.media, Some(SearchMedia::Audio), "音声のみ");
                });
            egui::ComboBox::from_id_salt("order")
                .selected_text(match self.search.order {
                    Order::Relevance => "関連度順",
                    Order::NameAsc => "名前順（昇順）",
                    Order::NameDesc => "名前順（降順）",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.search.order, Order::Relevance, "関連度順");
                    ui.selectable_value(&mut self.search.order, Order::NameAsc, "名前順（昇順）");
                    ui.selectable_value(&mut self.search.order, Order::NameDesc, "名前順（降順）");
                });
            if self.search.busy {
                ui.spinner();
                ui.weak("検索中…（初回はAIの準備に時間がかかります）");
            }
        });
        ui.separator();
        if let Some(m) = &self.search.message {
            ui.label(RichText::new(m).color(ui.visuals().weak_text_color()));
            return;
        }
        if self.search.hits.is_empty() && !self.search.busy {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                
                ui.weak("自然な言葉で画像・動画を探せます（日本語 / English）");
            });
            return;
        }
        let mut hits = self.search.hits.clone();
        match self.search.order {
            Order::Relevance => {}
            Order::NameAsc => hits.sort_by_key(|h| file_name(&h.path).to_lowercase()),
            Order::NameDesc => {
                hits.sort_by_key(|h| file_name(&h.path).to_lowercase());
                hits.reverse();
            }
        }
        let mut action: Option<(usize, &'static str)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, h) in hits.iter().enumerate() {
                let path = PathBuf::from(&h.path);
                let row = ui
                    .horizontal(|ui| {
                        thumb(ui, &mut self.thumbs, &path, 44.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(file_name(&h.path)).strong());
                            ui.weak(parent_display(&path));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.weak(format!("{}%", (h.score * 100.0).round()));
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                if row.double_clicked() {
                    action = Some((i, "open"));
                }
                row.context_menu(|ui| {
                    if ui.button("開く").clicked() {
                        action = Some((i, "open"));
                    }
                    if ui.button(if cfg!(windows) { "エクスプローラーで表示" } else { "Finderで表示" }).clicked() {
                        action = Some((i, "reveal"));
                    }
                    ui.separator();
                    if ui.button("名前を付け直す…").clicked() {
                        action = Some((i, "rename"));
                    }
                    if ui.button("元の名前に戻す").clicked() {
                        action = Some((i, "restore"));
                    }
                });
                ui.separator();
            }
        });
        if let Some((i, what)) = action {
            let h = hits[i].clone();
            let p = PathBuf::from(&h.path);
            match what {
                "open" => {
                    self.opened(&h);
                    crate::platform::open(&p);
                }
                "reveal" => {
                    self.opened(&h);
                    crate::platform::reveal(&p);
                }
                "rename" => self.start_rename(&ctx, vec![p]),
                _ => {
                    match self.core.restore_file(&p) {
                        Ok(_) => self.start_search(&ctx),
                        Err(e) => self.search.message = Some(format!("{e:#}")),
                    }
                }
            }
        }
    }

    // ---------------------------------------------------------------- rename

    fn start_rename(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        self.start_rename_with(ctx, paths, false, None);
    }

    /// Bulk dry run: list a folder's machine-named files with proposals and checkboxes.
    fn tidy_folder(&mut self, ctx: &egui::Context) {
        let Some(dir) = rfd::FileDialog::new()
            .set_title("整理するフォルダを選択（まだ何も変更しません）")
            .set_directory(dirs::desktop_dir().unwrap_or_default())
            .pick_folder()
        else {
            return;
        };
        match self.core.scan_folder(&dir, true) {
            Ok(files) if files.is_empty() => {
                crate::platform::notify("名前を付け直すファイルは見つかりませんでした", "「IMG_1234」「スクリーンショット…」のような機械的な名前のファイルだけを対象にします。");
            }
            Ok(mut files) => {
                files.truncate(200);
                let title = format!("「{}」を整理 — {}件", crate::fsutil::name_of(&dir), files.len());
                self.start_rename_with(ctx, files, true, Some(title));
            }
            Err(e) => crate::platform::notify("フォルダを読めませんでした", &format!("{e:#}")),
        }
    }

    fn open_history(&mut self, ctx: &egui::Context) {
        self.history = self.core.db.lock().unwrap().history(500, true).unwrap_or_default();
        self.page = Page::History;
        self.show(ctx);
    }

    fn start_rename_with(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, selectable: bool, title: Option<String>) {
        let mut items = self.rename.lock().unwrap();
        // Requests arriving while a batch is open (Explorer multi-select) are appended.
        if selectable || self.rename_selectable || self.page != Page::Rename || self.renaming || items.iter().all(|i| i.result.is_some()) {
            items.clear();
            self.rename_selectable = selectable;
            self.rename_title = title;
        }
        let start = items.len();
        for p in paths {
            if items.iter().any(|i| i.path == p) {
                continue;
            }
            items.push(RenameItem { path: p, options: vec![], choice: 0, custom: String::new(), loading: true, error: None, result: None, include: true });
        }
        let todo: Vec<(usize, PathBuf)> = items.iter().enumerate().skip(start).map(|(i, it)| (i, it.path.clone())).collect();
        drop(items);
        // Two workers: the model runs locally, so a big folder must not start dozens of analyses.
        let queue = Arc::new(Mutex::new(std::collections::VecDeque::from(todo)));
        for _ in 0..2 {
            let (core, list, ctx, queue) = (self.core.clone(), self.rename.clone(), ctx.clone(), queue.clone());
            std::thread::spawn(move || loop {
                let Some((i, p)) = queue.lock().unwrap().pop_front() else { break };
                let r = core.name_file(&p, false);
                let cfg = core.cfg();
                let mut l = list.lock().unwrap();
                if let Some(it) = l.get_mut(i).filter(|it| it.path == p) {
                    match r {
                        Ok((prop, _)) => {
                            it.options = prop.options(&cfg);
                            it.custom = it.options.first().map(|o| crate::fsutil::stem_of(Path::new(o))).unwrap_or_default();
                            if prop.ctx.title_error.is_some() {
                                it.error = Some("生成AIで命名できなかったため、手動確認用の候補を表示しています。".into());
                            } else if prop.ctx.blank {
                                it.error = Some("映像が真っ暗なため、元の種類だけで名前を提案しています".into());
                            }
                        }
                        Err(e) => {
                            it.error = Some(format!("{e:#}"));
                            it.custom = crate::fsutil::stem_of(&p);
                        }
                    }
                    it.loading = false;
                }
                drop(l);
                ctx.request_repaint();
            });
        }
        self.page = Page::Rename;
        self.show(ctx);
    }

    fn apply_rename(&mut self, ctx: &egui::Context) {
        self.renaming = true;
        let (core, list, ctx) = (self.core.clone(), self.rename.clone(), ctx.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let jobs: Vec<(usize, PathBuf, String)> = list
                .lock()
                .unwrap()
                .iter()
                .enumerate()
                .filter(|(_, it)| it.result.is_none() && !it.loading && it.include)
                .map(|(i, it)| {
                    let name = if it.choice >= it.options.len() { it.custom.trim().to_string() } else { it.options[it.choice].clone() };
                    (i, it.path.clone(), name)
                })
                .filter(|(_, _, n)| !n.is_empty())
                .collect();
            for (i, p, name) in jobs {
                let r = core.rename_to(&p, &name);
                let mut l = list.lock().unwrap();
                match r {
                    Ok(new) => l[i].result = Some(crate::fsutil::name_of(&new)),
                    Err(e) => l[i].error = Some(format!("{e:#}")),
                }
            }
            let all = list.lock().unwrap().iter().all(|i| i.result.is_some() || !i.include);
            if all {
                std::thread::sleep(Duration::from_millis(700));
                let _ = tx.send(Msg::Do(Action::Background));
            }
            ctx.request_repaint();
        });
    }

    fn rename_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let n = self.rename.lock().unwrap().len();
        let selectable = self.rename_selectable;
        ui.heading(self.rename_title.clone().unwrap_or_else(|| if n == 1 { "名前を付ける".to_string() } else { format!("{n}個のファイルに名前を付ける") }));
        if selectable {
            ui.horizontal(|ui| {
                ui.label("名前の付け方を確認して、変えたいものだけチェックしてください。");
                if ui.link("すべて選択").clicked() {
                    self.rename.lock().unwrap().iter_mut().for_each(|i| i.include = true);
                }
                if ui.link("すべて解除").clicked() {
                    self.rename.lock().unwrap().iter_mut().for_each(|i| i.include = false);
                }
            });
        }
        let mut ready = false;
        let busy = self.renaming && self.rename.lock().unwrap().iter().any(|i| i.result.is_none() && i.error.is_none());
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - 52.0).show(ui, |ui| {
            let mut items = self.rename.lock().unwrap();
            for it in items.iter_mut() {
                ui.horizontal(|ui| {
                    if selectable && it.result.is_none() {
                        ui.checkbox(&mut it.include, "");
                    }
                    thumb(ui, &mut self.thumbs, &it.path, if selectable { 64.0 } else { 84.0 });
                    ui.vertical(|ui| {
                        if selectable && !it.include && it.result.is_none() {
                            ui.weak(crate::fsutil::name_of(&it.path));
                            return;
                        }
                        ui.label(RichText::new(crate::fsutil::name_of(&it.path)).strong());
                        if it.loading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.weak("解析中…");
                            });
                        } else if let Some(r) = &it.result {
                            ui.colored_label(Color32::from_rgb(40, 170, 90), format!("変更しました: {r}"));
                        } else {
                            for (k, o) in it.options.iter().enumerate() {
                                ui.radio_value(&mut it.choice, k, o);
                            }
                            let custom = it.options.len();
                            ui.radio_value(&mut it.choice, custom, "自分で入力");
                            if it.choice == custom || it.options.is_empty() {
                                it.choice = custom;
                                ui.add(egui::TextEdit::singleline(&mut it.custom).hint_text("新しい名前（拡張子は自動）").desired_width(360.0));
                            }
                            ready |= it.include;
                        }
                        if let Some(e) = &it.error {
                            ui.colored_label(Color32::from_rgb(220, 80, 60), e);
                        }
                    });
                });
                ui.separator();
            }
        });
        ui.horizontal(|ui| {
            let (done, checked) = {
                let l = self.rename.lock().unwrap();
                (l.iter().filter(|i| !i.loading).count(), l.iter().filter(|i| i.include && i.result.is_none()).count())
            };
            if selectable && done < n {
                ui.spinner();
                ui.weak(format!("{done} / {n} 件を解析"));
            } else {
                ui.weak("AI の候補から選ぶか、自分で入力できます。あとから「履歴」で取り消せます。");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if selectable { format!("{checked}件の名前を変更") } else { "名前を変更".into() };
                let go = egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(ACCENT);
                if ui.add_enabled(ready && !busy, go).clicked() || (ready && !busy && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command)) {
                    self.apply_rename(&ctx);
                }
                if ui.button("キャンセル").clicked() {
                    self.rename.lock().unwrap().clear();
                    self.page = Page::Guide;
                    self.hide(&ctx);
                }
            });
        });
    }

    // ---------------------------------------------------------------- history

    fn history_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("変更の履歴");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("再読み込み").clicked() {
                    self.history = self.core.db.lock().unwrap().history(500, true).unwrap_or_default();
                }
            });
        });
        ui.weak("Nameliaが変えた名前や形式は、すべてここから元に戻せます。ファイルを上書きすることはありません。");
        if let Some(n) = &self.history_note {
            ui.colored_label(Color32::from_rgb(220, 80, 60), n);
        }
        ui.separator();
        if self.history.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| ui.weak("まだ変更はありません"));
            return;
        }
        let mut restore = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for h in &self.history {
                ui.horizontal(|ui| {
                    let from = crate::fsutil::name_of(&h.from_path);
                    let to = crate::fsutil::name_of(&h.to_path);
                    ui.vertical(|ui| {
                        let line = format!("{from}  →  {to}");
                        if h.undone { ui.weak(line) } else { ui.label(RichText::new(line).strong()) };
                        let when = chrono::DateTime::from_timestamp(h.ts, 0)
                            .map(|d| d.with_timezone(&chrono::Local).format("%m/%d %H:%M").to_string())
                            .unwrap_or_default();
                        let kind = if h.action == "convert" { "形式を変換" } else { "名前を変更" };
                        ui.weak(format!("{when} · {kind} · {}", parent_display(&h.to_path)));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if h.undone {
                            ui.weak("元に戻しました");
                        } else {
                            if ui.button("元に戻す").clicked() {
                                restore = Some(h.id);
                            }
                            if ui.button("場所を開く").clicked() {
                                let cur = self.core.db.lock().unwrap().by_id(h.file_id).ok().flatten().map(|r| r.path).unwrap_or(h.to_path.clone());
                                crate::platform::reveal(&cur);
                            }
                        }
                    });
                });
                ui.separator();
            }
        });
        if let Some(id) = restore {
            self.history_note = self.core.restore_entry(id).err().map(|e| format!("{e:#}"));
            self.history = self.core.db.lock().unwrap().history(500, true).unwrap_or_default();
        }
    }

    // ---------------------------------------------------------------- settings

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (i, t) in ["一般", "命名", "モデル", "形式変換", "検索と学習"].iter().enumerate() {
                ui.selectable_value(&mut self.settings.tab, i, *t);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((m, ok)) = &self.settings.note {
                    let c = if *ok { Color32::from_rgb(40, 170, 90) } else { Color32::from_rgb(220, 80, 60) };
                    ui.colored_label(c, m);
                }
            });
        });
        ui.separator();
        let before = serde_json::to_string(&self.settings.cfg).unwrap_or_default();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let c = &mut self.settings.cfg;
            match self.settings.tab {
                0 => {
                    section(ui, "監視するフォルダ");
                    let mut remove = None;
                    for (i, d) in c.watch_dirs.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.small_button("削除").on_hover_text("監視をやめる").clicked() {
                                remove = Some(i);
                            }
                            ui.add(egui::Label::new(d.display().to_string()).truncate());
                        });
                    }
                    if let Some(i) = remove {
                        c.watch_dirs.remove(i);
                    }
                    if ui.button("フォルダを追加…").clicked() {
                        if let Some(ds) = rfd::FileDialog::new().set_title("監視するフォルダ").pick_folders() {
                            for d in ds {
                                if !c.watch_dirs.contains(&d) {
                                    c.watch_dirs.push(d);
                                }
                            }
                        }
                    }
                    ui.checkbox(&mut c.recursive, "サブフォルダも監視する");
                    section(ui, "自動命名");
                    ui.checkbox(&mut c.auto_rename, "新しい画像・動画に自動で名前を付ける");
                    ui.add_enabled(c.auto_rename, egui::Checkbox::new(&mut c.rename_only_generic_names, "「IMG_1234」「スクリーンショット…」など機械的な名前だけ変更する"));
                    ui.checkbox(&mut c.notify, "名前を変えたら通知する");
                    section(ui, "起動");
                    #[cfg(windows)]
                    {
                        let mut on = crate::platform::login_item_enabled();
                        if ui.checkbox(&mut on, "サインイン時にNameliaを開く").changed() {
                            let exe = std::env::current_exe().ok();
                            let _ = crate::platform::set_login_item(if on { exe.as_deref() } else { None });
                        }
                        ui.weak("エクスプローラーの右クリック（Windows 11 では「その他のオプションを確認」）に「Nameliaで名前を付ける…」が追加されています。");
                    }
                    #[cfg(not(windows))]
                    ui.weak("macOS では Namelia.app の設定からログイン項目を設定できます。");
                }
                1 => {
                    section(ui, "ファイル名");
                    egui::ComboBox::from_label("名前の言語")
                        .selected_text(match c.name_language {
                            NameLang::Auto => "システムに合わせる",
                            NameLang::Ja => "日本語",
                            NameLang::En => "English",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut c.name_language, NameLang::Auto, "システムに合わせる");
                            ui.selectable_value(&mut c.name_language, NameLang::Ja, "日本語");
                            ui.selectable_value(&mut c.name_language, NameLang::En, "English");
                        });
                    let sample = |t: &str, sep: &str| {
                        let name = ["請求書", "山田商店", "10月分"].join(sep);
                        format!("{}.pdf", t.replace("{date}", "2026-11-29").replace("{ymd}", "20261129").replace("{name}", &name))
                    };
                    let presets = ["{date}_{name}", "{ymd}_{name}", "{name}_{date}", "{name}"];
                    let before = c.name_template.clone();
                    egui::ComboBox::from_label("形式")
                        .selected_text(sample(&c.name_template, &c.word_separator))
                        .show_ui(ui, |ui| {
                            for t in presets {
                                ui.selectable_value(&mut c.name_template, t.to_string(), sample(t, &c.word_separator));
                            }
                        });
                    ui.horizontal(|ui| {
                        ui.label("単語の区切り");
                        for (v, l) in [("_", "_ アンダースコア"), ("-", "- ハイフン"), (" ", "空白")] {
                            ui.selectable_value(&mut c.word_separator, v.to_string(), l);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("カスタム形式");
                        ui.add(egui::TextEdit::singleline(&mut c.name_template).font(egui::TextStyle::Monospace).desired_width(220.0));
                    });
                    ui.weak("{date} = 2026-11-29、{ymd} = 20261129、{name} = AIが付けた名前");
                    if c.name_template != before {
                        c.date_prefix = crate::fsutil::template_has_date(&c.name_template);
                    }
                    ui.add(egui::Slider::new(&mut c.name_max_chars, 20..=120).text("最大文字数"));
                    section(ui, "動画");
                    ui.add(egui::Slider::new(&mut c.video_frames, 1..=16).text("解析するフレーム数"));
                    ui.add(egui::Slider::new(&mut c.model.max_images, 1..=8).text("モデルに見せる画像の上限"));
                }
                2 => {
                    section(ui, "命名モデル");
                    ui.radio_value(&mut c.naming_mode, Mode::Advanced, "LFM3-Omni-2B（画像・動画・音声）");
                    ui.radio_value(&mut c.naming_mode, Mode::Standard, "LFM2.5-VL-450M（軽量・画像と動画フレーム）");
                    section(ui, "検索モデル");
                    ui.radio_value(&mut c.mode, Mode::Advanced, "高精度（推奨）— d1-2B（約1.8 GB）");
                    ui.radio_value(&mut c.mode, Mode::Standard, "軽量 — d1-omni-600M（速い・約0.9 GB、1枚だけを探す検索は苦手）");
                    ui.weak("初めて使うモデルは自動でダウンロードされます。以降は完全にローカルで動作します。");
                    let warming = self.settings.warming.lock().unwrap().clone();
                    ui.horizontal(|ui| {
                        if ui.add_enabled(warming.as_deref() != Some("準備中…"), egui::Button::new("命名モデルを準備する")).clicked() {
                            let (core, slot) = (self.core.clone(), self.settings.warming.clone());
                            *slot.lock().unwrap() = Some("準備中…".into());
                            let ctx = ui.ctx().clone();
                            let config = c.clone();
                            std::thread::spawn(move || {
                                let r = core.titles.warm(&config);
                                *slot.lock().unwrap() = Some(match r {
                                    Ok(()) => "準備できました".into(),
                                    Err(e) => format!("失敗しました: {e:#}"),
                                });
                                ctx.request_repaint();
                            });
                        }
                        if let Some(w) = warming {
                            ui.weak(w);
                        }
                    });
                    section(ui, "メモリと処理");
                    ui.add(egui::Slider::new(&mut c.model.idle_unload_secs, 15..=3600).text("使っていない時、この秒数でモデルを解放"));
                    ui.add(egui::Slider::new(&mut c.model.parallel, 1..=8).text("並列処理数"));
                    let mut gpu = c.model.gpu_layers != 0;
                    if ui.checkbox(&mut gpu, "GPU を使う（VRAM が 4 GB 以下ならオフのまま、RAM だけで動かします）").changed() {
                        c.model.gpu_layers = if gpu { 99 } else { 0 };
                    }
                    egui::CollapsingHeader::new("詳細").show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("高精度モデル");
                            ui.text_edit_singleline(&mut c.model.advanced.hf);
                        });
                        ui.horizontal(|ui| {
                            ui.label("軽量モデル");
                            ui.text_edit_singleline(&mut c.model.standard.hf);
                        });
                        ui.horizontal(|ui| {
                            ui.label("llama-server");
                            ui.text_edit_singleline(&mut c.model.llama_server);
                        });
                    });
                }
                3 => {
                    section(ui, "形式変換");
                    ui.checkbox(&mut c.convert_on_extension_change, "拡張子を変更したら、ファイルの形式も変換する");
                    ui.weak("例：「写真.png」を「写真.jpg」に変えると中身もJPEGに変換します。変換前のファイルはバックアップされ、失敗した場合は元の形式と拡張子に戻します。");
                    if cfg!(windows) {
                        ui.weak("動画の音声解析と形式変換には ffmpeg が必要です（winget install ffmpeg）。");
                    }
                    section(ui, "バックアップ");
                    ui.add(egui::Slider::new(&mut c.backup_keep_days, 1..=365).text("変換前のファイルを保管する日数"));
                    if ui.button("バックアップフォルダを開く").clicked() {
                        crate::platform::open(&crate::config::backup_dir());
                    }
                }
                _ => {
                    section(ui, "検索");
                    ui.checkbox(&mut c.search_use_images, "検索時に画像も見て判断する（文字のない写真に有効）");
                    ui.checkbox(&mut c.store_ocr_text, "OCRの文字列を保存して検索を速くする");
                    ui.add(egui::Slider::new(&mut c.search_rerank_top, 10..=200).text("AIが比較する候補数"));
                    section(ui, "学習");
                    ui.checkbox(&mut c.collect_feedback, "名前の修正や検索結果の選択を学習データとして記録する");
                    if ui.button("学習データを書き出す…").clicked() {
                        if let Some(out) = rfd::FileDialog::new().set_file_name("namelia-sft.jsonl").save_file() {
                            let r = crate::sft::export(&self.core.db.lock().unwrap(), &out);
                            self.settings.note = Some(match r {
                                Ok(n) => (format!("{n}件を書き出しました"), true),
                                Err(e) => (format!("{e:#}"), false),
                            });
                        }
                    }
                    ui.weak("データはこのPCの中だけに保存されます。要約や埋め込みは保存しません。");
                }
            }
        });
        if serde_json::to_string(&self.settings.cfg).unwrap_or_default() != before {
            self.settings.changed_at = Some(Instant::now());
        }
    }

    fn save_settings_if_due(&mut self) {
        let Some(t) = self.settings.changed_at else { return };
        if t.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.settings.changed_at = None;
        let json = serde_json::to_string(&self.settings.cfg).unwrap_or_default();
        if json == self.settings.saved_json {
            return;
        }
        let old_mode = self.core.cfg().mode;
        let old_gpu = self.core.cfg().model.gpu_layers;
        match self.core.set_cfg(self.settings.cfg.clone()) {
            Ok(()) => {
                if old_mode != self.settings.cfg.mode || old_gpu != self.settings.cfg.model.gpu_layers {
                    self.core.model.shutdown();
                }
                self.settings.saved_json = json;
                self.settings.note = Some(("保存しました".into(), true));
            }
            Err(e) => self.settings.note = Some((format!("{e:#}"), false)),
        }
    }

    // ---------------------------------------------------------------- guide

    fn guide_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.heading("Nameliaの使い方");
        ui.add_space(6.0);
        let item = |ui: &mut egui::Ui, title: &str, body: &str| {
            ui.label(RichText::new(title).strong());
            ui.weak(body);
            ui.add_space(6.0);
        };
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(RichText::new("まずは、散らかったフォルダから").strong().size(15.0));
            ui.weak("デスクトップやダウンロードから「IMG_1234」「スクリーンショット…」のようなファイルを探し、AIが付ける名前を一覧で見せます。チェックしたものだけ変更され、あとから「履歴」でいつでも戻せます。");
            if ui.add(egui::Button::new(RichText::new("フォルダを整理してみる…").color(Color32::WHITE).size(15.0)).fill(ACCENT)).clicked() {
                self.tidy_folder(&ctx);
            }
        });
        ui.add_space(6.0);
        item(ui, if cfg!(windows) { "タスクバーの通知領域" } else { "メニューバー" },
            "通知領域のNameliaアイコンを右クリックすると、検索、直前の変更の取り消し、監視の一時停止、設定ができます。左クリックでこの画面を開きます。ウィンドウを閉じてもNameliaは通知領域で動き続けます。");
        item(ui, "ファイルの名前を付け直す",
            if cfg!(windows) { "画像や動画を右クリックして「Nameliaで名前を付ける…」を選ぶと、AIの候補から選ぶか自分で名前を入力できます（Windows 11 では「その他のオプションを確認」の中にあります）。" } else { "画像や動画を選び、AIの候補を使うか、自分で名前を入力できます。" });
        item(ui, "どこからでも検索", "Ctrl + Alt + N で検索画面を開きます。PowerToys Run や Flow Launcher からは namelia://search?q=海の写真 のように呼び出せます。");
        item(ui, "最初の検索・解析",
            "最初はAIモデルのダウンロード（約1.3 GB）と準備に時間がかかります。続けて使うと速くなります。しばらく使っていないとメモリを空けるためにモデルを解放するので、次の操作で準備が入ることがあります。");
        if cfg!(windows) {
            item(ui, "RAMだけで動作", "標準ではGPUを使わずCPUとRAMで動きます（モデル使用中は約2 GB）。設定の「モデル」でGPUを使うようにもできます。");
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("検索…").clicked() {
                self.handle(&ctx, Action::Search(None));
            }
            if ui.button("設定…").clicked() {
                self.handle(&ctx, Action::Settings);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("ファイルを選ぶ…").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                    self.handle(&ctx, Action::Rename(vec![]));
                }
            });
        });
    }

    fn hide(&mut self, ctx: &egui::Context) {
        self.visible = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn process_messages(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Do(Action::Background) => {
                    // used by the rename page when it is done
                    if self.page == Page::Rename {
                        self.rename.lock().unwrap().clear();
                        self.renaming = false;
                        self.page = Page::Guide;
                        self.hide(ctx);
                    }
                }
                Msg::Do(a) => self.handle(ctx, a),
                Msg::Tidy => {
                    self.show(ctx);
                    self.tidy_folder(ctx);
                }
                Msg::History => self.open_history(ctx),
                Msg::Show => self.show(ctx),
                Msg::Undo => {
                    let core = self.core.clone();
                    std::thread::spawn(move || match core.undo_last(1) {
                        Ok(v) if !v.is_empty() => crate::platform::notify("元に戻しました", &crate::fsutil::name_of(&v[0].1)),
                        Ok(_) => crate::platform::notify("Namelia", "元に戻す操作はありません"),
                        Err(e) => crate::platform::notify("元に戻せませんでした", &format!("{e:#}")),
                    });
                }
                Msg::TogglePause => {
                    let p = !self.core.paused.load(Ordering::SeqCst);
                    self.core.paused.store(p, Ordering::SeqCst);
                    self.pause_item.set_checked(p);
                }
                Msg::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).strong().size(15.0));
}

fn file_name(p: &str) -> String {
    Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn parent_display(p: &Path) -> String {
    let parent = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
    match dirs::home_dir() {
        Some(h) => parent.replacen(&h.display().to_string(), "~", 1),
        None => parent,
    }
}

fn pick_media_files() -> Vec<PathBuf> {
    rfd::FileDialog::new()
        .set_title("名前を付けるファイル")
        .add_filter("画像・動画・書類・音声", &["jpg", "jpeg", "png", "heic", "heif", "webp", "gif", "bmp", "tif", "tiff", "avif", "mp4", "mov", "m4v", "webm", "mkv", "avi", "wmv",
            "pdf", "docx", "pptx", "xlsx", "mp3", "m4a", "wav", "aac", "flac", "ogg", "opus", "aiff", "wma"])
        .pick_files()
        .unwrap_or_default()
}

impl eframe::App for NameliaApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.start_hidden) {
            self.hide(ctx);
        }
        self.process_messages(ctx);
        self.thumbs.poll(ctx);
        self.poll_search();
        self.save_settings_if_due();
        if self.status_at.elapsed() > Duration::from_secs(2) {
            let c = self.core.cfg();
            let paused = self.core.paused.load(Ordering::SeqCst);
            self.status = format!(
                "{} · {} · {}",
                if paused { "一時停止中" } else { "監視中" },
                if c.mode == Mode::Advanced { "d1-2B" } else { "d1-omni-600M" },
                if self.core.model.is_loaded() { "モデル使用中" } else { "待機" }
            );
            self.status_item.set_text(&self.status);
            self.pause_item.set_checked(paused);
            self.status_at = Instant::now();
        }
        // Keep polling the tray / status even while hidden.
        ctx.request_repaint_after(Duration::from_millis(if self.visible { 500 } else { 1500 }));

        // Closing the window keeps Namelia running in the tray.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("nav").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Namelia").strong().size(16.0));
                ui.separator();
                for (p, t) in [(Page::Guide, "使い方"), (Page::Search, "検索"), (Page::Rename, "名前を付ける"), (Page::History, "履歴"), (Page::Settings, "設定")] {
                    if ui.selectable_label(self.page == p, t).clicked() {
                        if p == Page::History {
                            self.history = self.core.db.lock().unwrap().history(500, true).unwrap_or_default();
                        }
                        if p == Page::Settings {
                            self.reload_settings();
                        }
                        if p == Page::Search {
                            self.search.focus = true;
                        }
                        self.page = p;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(&self.status);
                });
            });
            ui.add_space(2.0);
        });
        egui::CentralPanel::default().show(ui, |ui| match self.page {
            Page::Guide => self.guide_page(ui),
            Page::History => self.history_page(ui),
            Page::Search => self.search_page(ui),
            Page::Rename => {
                if self.rename.lock().unwrap().is_empty() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| {
                        ui.weak("名前を付ける画像・動画を選んでください");
                        if ui.button("ファイルを選ぶ…").clicked() {
                            let files = pick_media_files();
                            if !files.is_empty() {
                                let ctx = ui.ctx().clone();
                                self.start_rename(&ctx, files);
                            }
                        }
                    });
                } else {
                    self.rename_page(ui);
                }
            }
            Page::Settings => self.settings_page(ui),
        });
    }
}
