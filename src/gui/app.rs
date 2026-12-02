//! Desktop window (Home / Search / Rename / History / Settings) and tray menu.
//! Visual hierarchy and interaction model align with the macOS SwiftUI app.
use super::{action_from_json, icon_rgba, japanese_font, Action};
use crate::config::{Config, Mode, NameLang};
use crate::core::Core;
use crate::media::Kind;
use crate::search::{Hit, SearchMedia, SearchScope, SearchUpdate};
use eframe::egui;
use egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
            .with_inner_size([880.0, 620.0])
            .with_min_inner_size([640.0, 460.0])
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

// ------------------------------------------------------------------ theme

#[derive(Clone, Copy)]
struct Palette {
    accent: Color32,
    gold: Color32,
    ok: Color32,
    err: Color32,
    card_bg: Color32,
    card_border: Color32,
    pill_bg: Color32,
    row_selected: Color32,
    drop_tint: Color32,
    weak: Color32,
}

fn palette(ui: &egui::Ui) -> Palette {
    if ui.visuals().dark_mode {
        Palette {
            accent: Color32::from_rgb(218, 42, 70),
            gold: Color32::from_rgb(233, 185, 73),
            ok: Color32::from_rgb(62, 198, 120),
            err: Color32::from_rgb(238, 96, 85),
            card_bg: Color32::from_rgb(33, 29, 34),
            card_border: Color32::from_rgba_unmultiplied(255, 240, 235, 22),
            pill_bg: Color32::from_rgb(44, 38, 46),
            row_selected: Color32::from_rgba_unmultiplied(218, 42, 70, 44),
            drop_tint: Color32::from_rgba_unmultiplied(218, 42, 70, 24),
            weak: Color32::from_rgb(176, 168, 166),
        }
    } else {
        Palette {
            accent: Color32::from_rgb(200, 16, 46),
            gold: Color32::from_rgb(184, 125, 20),
            ok: Color32::from_rgb(30, 152, 82),
            err: Color32::from_rgb(200, 46, 38),
            card_bg: Color32::from_rgb(255, 255, 255),
            card_border: Color32::from_rgba_unmultiplied(40, 20, 25, 24),
            pill_bg: Color32::from_rgb(236, 232, 230),
            row_selected: Color32::from_rgba_unmultiplied(200, 16, 46, 28),
            drop_tint: Color32::from_rgba_unmultiplied(200, 16, 46, 18),
            weak: Color32::from_rgb(104, 95, 98),
        }
    }
}

fn apply_theme(ctx: &egui::Context) {
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.style_mut_of(theme, |s| {
            s.spacing.item_spacing = Vec2::new(10.0, 8.0);
            s.spacing.button_padding = Vec2::new(12.0, 6.0);
            s.spacing.window_margin = Margin::same(16);
            s.spacing.interact_size.y = 26.0;
        });

        let mut v = if theme == egui::Theme::Dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };

        if theme == egui::Theme::Dark {
            let text = Color32::from_rgb(244, 239, 236);
            let weak = Color32::from_rgb(176, 168, 166);
            let accent = Color32::from_rgb(218, 42, 70);
            v.panel_fill = Color32::from_rgb(22, 19, 23);
            v.window_fill = Color32::from_rgb(30, 26, 31);
            v.faint_bg_color = Color32::from_rgb(36, 31, 37);
            v.extreme_bg_color = Color32::from_rgb(16, 14, 17);
            v.weak_text_color = Some(weak);
            v.hyperlink_color = Color32::from_rgb(233, 185, 73);
            v.selection.bg_fill = Color32::from_rgba_unmultiplied(218, 42, 70, 90);
            v.selection.stroke = Stroke::new(1.0, accent);

            v.widgets.noninteractive.bg_fill = Color32::from_rgb(33, 29, 34);
            v.widgets.noninteractive.weak_bg_fill = Color32::from_rgb(33, 29, 34);
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 240, 235, 22));
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, text);
            v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

            v.widgets.inactive.bg_fill = Color32::from_rgb(46, 40, 48);
            v.widgets.inactive.weak_bg_fill = Color32::from_rgb(46, 40, 48);
            v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 240, 235, 28));
            v.widgets.inactive.fg_stroke = Stroke::new(1.0, text);
            v.widgets.inactive.corner_radius = CornerRadius::same(7);

            v.widgets.hovered.bg_fill = Color32::from_rgb(58, 50, 60);
            v.widgets.hovered.weak_bg_fill = Color32::from_rgb(58, 50, 60);
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 240, 235, 55));
            v.widgets.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
            v.widgets.hovered.corner_radius = CornerRadius::same(7);

            v.widgets.active.bg_fill = accent;
            v.widgets.active.weak_bg_fill = accent;
            v.widgets.active.bg_stroke = Stroke::new(1.0, accent);
            v.widgets.active.fg_stroke = Stroke::new(2.0, Color32::WHITE);
            v.widgets.active.corner_radius = CornerRadius::same(7);

            v.widgets.open.bg_fill = Color32::from_rgb(54, 47, 56);
            v.widgets.open.weak_bg_fill = Color32::from_rgb(54, 47, 56);
            v.widgets.open.bg_stroke = Stroke::new(1.0, accent);
            v.widgets.open.fg_stroke = Stroke::new(1.0, Color32::WHITE);
            v.widgets.open.corner_radius = CornerRadius::same(7);
        } else {
            let text = Color32::from_rgb(31, 27, 29);
            let weak = Color32::from_rgb(104, 95, 98);
            let accent = Color32::from_rgb(200, 16, 46);
            v.panel_fill = Color32::from_rgb(245, 243, 241);
            v.window_fill = Color32::from_rgb(252, 251, 250);
            v.faint_bg_color = Color32::from_rgb(238, 235, 232);
            v.extreme_bg_color = Color32::from_rgb(255, 255, 255);
            v.weak_text_color = Some(weak);
            v.hyperlink_color = accent;
            v.selection.bg_fill = Color32::from_rgba_unmultiplied(200, 16, 46, 36);
            v.selection.stroke = Stroke::new(1.0, accent);

            v.widgets.noninteractive.bg_fill = Color32::WHITE;
            v.widgets.noninteractive.weak_bg_fill = Color32::WHITE;
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(40, 20, 25, 24));
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, text);
            v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

            v.widgets.inactive.bg_fill = Color32::from_rgb(236, 232, 230);
            v.widgets.inactive.weak_bg_fill = Color32::from_rgb(236, 232, 230);
            v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(40, 20, 25, 24));
            v.widgets.inactive.fg_stroke = Stroke::new(1.0, text);
            v.widgets.inactive.corner_radius = CornerRadius::same(7);

            v.widgets.hovered.bg_fill = Color32::from_rgb(225, 220, 218);
            v.widgets.hovered.weak_bg_fill = Color32::from_rgb(225, 220, 218);
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(40, 20, 25, 45));
            v.widgets.hovered.fg_stroke = Stroke::new(1.5, text);
            v.widgets.hovered.corner_radius = CornerRadius::same(7);

            v.widgets.active.bg_fill = accent;
            v.widgets.active.weak_bg_fill = accent;
            v.widgets.active.bg_stroke = Stroke::new(1.0, accent);
            v.widgets.active.fg_stroke = Stroke::new(2.0, Color32::WHITE);
            v.widgets.active.corner_radius = CornerRadius::same(7);

            v.widgets.open.bg_fill = Color32::from_rgb(230, 225, 222);
            v.widgets.open.weak_bg_fill = Color32::from_rgb(230, 225, 222);
            v.widgets.open.bg_stroke = Stroke::new(1.0, accent);
            v.widgets.open.fg_stroke = Stroke::new(1.0, text);
            v.widgets.open.corner_radius = CornerRadius::same(7);
        }

        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        ctx.set_visuals_of(theme, v);
    }
}

fn card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let p = palette(ui);
    egui::Frame::new()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0, p.card_border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, add_contents);
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let p = palette(ui);
    ui.add(
        egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
            .fill(p.accent)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(7)),
    )
}

fn scope_chip(ui: &mut egui::Ui, p: Palette, label: &str, active: bool) -> egui::Response {
    let text = RichText::new(label).small().color(if active { Color32::WHITE } else { ui.visuals().text_color() });
    ui.add(
        egui::Button::new(if active { text.strong() } else { text })
            .fill(if active { p.accent } else { p.pill_bg })
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(12)),
    )
}

fn weak_match_badge(ui: &mut egui::Ui, p: Palette) {
    egui::Frame::new()
        .fill(p.gold.gamma_multiply(0.16))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new("弱い一致").small().color(p.gold).strong());
        });
}

fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let desired_size = egui::vec2(34.0, 19.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let p = palette(ui);
        let off_bg = if ui.visuals().dark_mode { Color32::from_rgb(64, 58, 66) } else { Color32::from_rgb(204, 199, 196) };
        let bg = off_bg.lerp_to_gamma(p.accent, how_on);
        let radius = rect.height() * 0.5;
        ui.painter().rect_filled(rect, radius, bg);
        let circle_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        ui.painter().circle_filled(egui::pos2(circle_x, rect.center().y), radius - 2.5, Color32::WHITE);
    }
    response
}

fn toggle_row(ui: &mut egui::Ui, value: &mut bool, label: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            changed = toggle_switch(ui, value).changed();
        });
    });
    changed
}

// ------------------------------------------------------------------ thumbnails

type Pixels = Option<(u32, u32, Vec<u8>)>;

struct Thumbs {
    tex: HashMap<PathBuf, Option<egui::TextureHandle>>,
    order: std::collections::VecDeque<PathBuf>,
    queue: Sender<PathBuf>,
    done: Arc<Mutex<Vec<(PathBuf, Pixels)>>>,
}

impl Thumbs {
    fn new(ctx: &egui::Context) -> Self {
        let (queue, rx) = channel::<PathBuf>();
        let rx = Arc::new(Mutex::new(rx));
        let done = Arc::new(Mutex::new(Vec::new()));
        for _ in 0..3 {
            let (rx, done, ctx) = (rx.clone(), done.clone(), ctx.clone());
            std::thread::spawn(move || loop {
                let Ok(path) = rx.lock().unwrap().recv() else { break };
                let px = make_thumb(&path);
                done.lock().unwrap().push((path, px));
                ctx.request_repaint();
            });
        }
        Thumbs { tex: HashMap::new(), order: std::collections::VecDeque::new(), queue, done }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        for (path, px) in self.done.lock().unwrap().drain(..) {
            let t = px.map(|(w, h, rgba)| {
                let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                ctx.load_texture(path.display().to_string(), img, egui::TextureOptions::LINEAR)
            });
            self.tex.insert(path, t);
        }
        while self.tex.len() > 400 {
            if let Some(old) = self.order.pop_front() {
                self.tex.remove(&old);
            } else {
                break;
            }
        }
    }

    fn get(&mut self, path: &Path) -> Option<&egui::TextureHandle> {
        if !self.tex.contains_key(path) {
            self.tex.insert(path.to_path_buf(), None);
            self.order.push_back(path.to_path_buf());
            let _ = self.queue.send(path.to_path_buf());
            return None;
        }
        self.tex.get(path).and_then(|t| t.as_ref())
    }
}

fn make_thumb(path: &Path) -> Pixels {
    let kind = crate::namer::kind_of(path);
    if kind == Kind::Audio {
        return None;
    }
    let ext = crate::fsutil::ext_of(path).map(|e| e.to_lowercase());
    let direct_image = kind == Kind::Image
        && !matches!(ext.as_deref(), Some("heic" | "heif" | "avif"));
    if direct_image {
        if let Some(px) = crate::imaging::rgba_thumbnail(path, 240) {
            return Some(px);
        }
    }
    let dir = tempfile::tempdir().ok()?;
    let jpg = if matches!(kind, Kind::Video | Kind::Document) {
        crate::platform::poster_frame(path, 240, dir.path()).ok().flatten()?
    } else {
        let out = dir.path().join("t.jpg");
        crate::platform::thumbnail(path, 240, &out).ok()?;
        out
    };
    crate::imaging::rgba_thumbnail(&jpg, 240)
}

fn kind_badge(kind: Kind) -> (&'static str, Color32) {
    match kind {
        Kind::Image => ("画像", Color32::from_rgb(78, 152, 232)),
        Kind::Video => ("動画", Color32::from_rgb(168, 92, 224)),
        Kind::Document => ("書類", Color32::from_rgb(218, 42, 70)),
        Kind::Audio => ("音声", Color32::from_rgb(224, 152, 42)),
        Kind::Other => ("ファイル", Color32::GRAY),
    }
}

fn hit_kind_badge(kind: &str) -> (&'static str, Color32) {
    if kind == "folder" {
        ("フォルダ", Color32::from_rgb(200, 152, 62))
    } else {
        kind_badge(kind_from_str(kind))
    }
}

fn draw_folder_thumb(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    let gold = Color32::from_rgb(200, 152, 62);
    ui.painter().rect_filled(rect, 7.0, gold.gamma_multiply(0.16));
    ui.painter().rect_stroke(rect, 7.0, Stroke::new(1.0, gold.gamma_multiply(0.35)), egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "📁",
        egui::FontId::proportional((size * 0.42).clamp(14.0, 42.0)),
        gold,
    );
    resp
}

fn kind_from_str(s: &str) -> Kind {
    match s {
        "image" => Kind::Image,
        "video" => Kind::Video,
        "document" => Kind::Document,
        "audio" => Kind::Audio,
        _ => Kind::Other,
    }
}

fn thumb_clickable(ui: &mut egui::Ui, thumbs: &mut Thumbs, path: &Path, size: f32, hint_kind: Option<Kind>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    match thumbs.get(path) {
        Some(t) => {
            let ts = t.size_vec2();
            let k = (size / ts.x).min(size / ts.y);
            let r = egui::Rect::from_center_size(rect.center(), ts * k);
            egui::Image::new(t).corner_radius(CornerRadius::same(6)).paint_at(ui, r);
        }
        None => {
            let k = hint_kind.unwrap_or_else(|| crate::namer::kind_of(path));
            let (tag, col) = kind_badge(k);
            ui.painter().rect_filled(rect, 7.0, col.gamma_multiply(0.16));
            ui.painter().rect_stroke(rect, 7.0, Stroke::new(1.0, col.gamma_multiply(0.35)), egui::StrokeKind::Inside);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                tag,
                egui::FontId::proportional((size * 0.25).clamp(10.0, 18.0)),
                col,
            );
        }
    }
    resp
}

// ------------------------------------------------------------------ page state

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Relevance,
    NameAsc,
    NameDesc,
}

enum SearchMsg {
    Progress(SearchUpdate),
    Done(Result<Vec<Hit>, String>),
}

struct SearchState {
    query: String,
    folder: Option<PathBuf>,
    media: Option<SearchMedia>,
    include_folders: bool,
    order: Order,
    hits: Vec<Hit>,
    sorted_hits: Vec<Hit>,
    selected: Option<usize>,
    submitted: String,
    busy: bool,
    stage: Option<String>,
    message: Option<String>,
    req: u64,
    cancel: Arc<AtomicBool>,
    tx: Sender<(u64, SearchMsg)>,
    rx: Receiver<(u64, SearchMsg)>,
    focus: bool,
}

impl SearchState {
    fn rebuild_sorted(&mut self) {
        let prev_path = self.selected.and_then(|idx| self.sorted_hits.get(idx)).map(|h| h.path.clone());
        let mut out = self.hits.clone();
        match self.order {
            Order::Relevance => {}
            Order::NameAsc => out.sort_by_key(|h| file_name(&h.path).to_lowercase()),
            Order::NameDesc => {
                out.sort_by_key(|h| file_name(&h.path).to_lowercase());
                out.reverse();
            }
        }
        self.sorted_hits = out;
        self.selected = prev_path
            .and_then(|p| self.sorted_hits.iter().position(|h| h.path == p))
            .or_else(|| if self.sorted_hits.is_empty() { None } else { Some(0) });
    }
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
    expanded: bool,
}

impl RenameItem {
    fn selected_name(&self) -> String {
        if self.choice >= self.options.len() {
            self.custom.trim().to_string()
        } else {
            self.options.get(self.choice).cloned().unwrap_or_default()
        }
    }
}

#[derive(Clone)]
struct HistoryItem {
    id: i64,
    from_name: String,
    to_name: String,
    when: String,
    kind_label: &'static str,
    is_convert: bool,
    dir: String,
    current_path: PathBuf,
    exists: bool,
    undone: bool,
    search_haystack: String,
}

struct SettingsState {
    cfg: Config,
    saved_cfg: Config,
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
    status_paused: bool,
    status_mode: Mode,
    status_loaded: bool,
    status: String,
    status_at: Instant,
    watch_dirs: Vec<PathBuf>,
    show_search_folders: bool,
    app_icon: egui::TextureHandle,
    thumbs: Thumbs,
    search: SearchState,
    rename: Arc<Mutex<Vec<RenameItem>>>,
    renaming: bool,
    rename_selectable: bool,
    rename_title: Option<String>,
    rename_applied: usize,
    preview_path: Option<PathBuf>,
    history: Vec<HistoryItem>,
    recent_history: Vec<HistoryItem>,
    history_filter: String,
    history_only_restorable: bool,
    history_note: Option<String>,
    guide_show_tips: bool,
    settings: SettingsState,
    #[cfg(windows)]
    updates: super::update::UpdateSettings,
    _tray: Option<TrayIcon>,
    status_item: MenuItem,
    pause_item: CheckMenuItem,
    _hotkeys: Option<global_hotkey::GlobalHotKeyManager>,
    start_hidden: bool,
}

impl NameliaApp {
    fn new(cc: &eframe::CreationContext<'_>, core: Arc<Core>, tx: Sender<Msg>, rx: Receiver<Msg>, first: Action) -> Self {
        let ctx = cc.egui_ctx.clone();
        if let Some(bytes) = japanese_font() {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert("jp".into(), Arc::new(egui::FontData::from_owned(bytes)));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().insert(0, "jp".into());
            }
            ctx.set_fonts(fonts);
        }
        apply_theme(&ctx);

        let icon_img = egui::ColorImage::from_rgba_unmultiplied([64, 64], &icon_rgba(64));
        let app_icon = ctx.load_texture("namelia-app-icon", icon_img, egui::TextureOptions::LINEAR);

        {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            let tx = Mutex::new(tx);
            core.set_ui_sink(Box::new(move |v| {
                let _ = tx.lock().unwrap().send(Msg::Do(action_from_json(&v)));
                ctx.request_repaint();
            }));
        }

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
            &MenuItem::with_id("guide", "ホーム・使い方…", true, None),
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
        let (search_tx, search_rx) = channel();
        let mut app = NameliaApp {
            page: Page::Guide,
            rx,
            tx,
            visible: first != Action::Background,
            quitting: false,
            status_paused: false,
            status_mode: cfg.mode,
            status_loaded: false,
            status: String::new(),
            status_at: Instant::now() - Duration::from_secs(10),
            watch_dirs: cfg.watch_dirs.clone(),
            show_search_folders: cfg.show_search_folders,
            app_icon,
            thumbs: Thumbs::new(&ctx),
            search: SearchState {
                query: String::new(),
                folder: None,
                media: None,
                include_folders: false,
                order: Order::Relevance,
                hits: vec![],
                sorted_hits: vec![],
                selected: None,
                submitted: String::new(),
                busy: false,
                stage: None,
                message: None,
                req: 0,
                cancel: Arc::new(AtomicBool::new(false)),
                tx: search_tx,
                rx: search_rx,
                focus: true,
            },
            rename: Arc::new(Mutex::new(vec![])),
            renaming: false,
            rename_selectable: false,
            rename_title: None,
            rename_applied: 0,
            preview_path: None,
            history: vec![],
            recent_history: vec![],
            history_filter: String::new(),
            history_only_restorable: false,
            history_note: None,
            guide_show_tips: false,
            settings: SettingsState {
                saved_cfg: cfg.clone(),
                cfg,
                changed_at: None,
                note: None,
                tab: 0,
                warming: Arc::new(Mutex::new(None)),
            },
            #[cfg(windows)]
            updates: super::update::UpdateSettings::default(),
            _tray: tray,
            status_item,
            pause_item,
            _hotkeys: hotkeys,
            start_hidden: first == Action::Background,
            core,
        };
        app.reload_recent_history();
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
            Action::Guide => {
                self.reload_recent_history();
                self.page = Page::Guide;
            }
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
        self.watch_dirs = cfg.watch_dirs.clone();
        self.show_search_folders = cfg.show_search_folders;
        self.settings.saved_cfg = cfg.clone();
        self.settings.cfg = cfg;
        self.settings.changed_at = None;
    }

    fn build_history_items(&self, limit: usize, include_undone: bool) -> Vec<HistoryItem> {
        let db = self.core.db.lock().unwrap();
        let rows = db.history(limit, include_undone).unwrap_or_default();
        rows.into_iter()
            .map(|h| {
                let from_name = crate::fsutil::name_of(&h.from_path);
                let to_name = crate::fsutil::name_of(&h.to_path);
                let when = chrono::DateTime::from_timestamp(h.ts, 0)
                    .map(|d| d.with_timezone(&chrono::Local).format("%m/%d %H:%M").to_string())
                    .unwrap_or_default();
                let is_convert = h.action == "convert";
                let kind_label = if is_convert { "形式変換" } else { "名前変更" };
                let dir = parent_display(&h.to_path);
                let current_path = db.by_id(h.file_id).ok().flatten().map(|r| r.path).unwrap_or_else(|| h.to_path.clone());
                let exists = current_path.exists();
                let search_haystack = format!("{from_name} {to_name} {dir}").to_lowercase();
                HistoryItem {
                    id: h.id,
                    from_name,
                    to_name,
                    when,
                    kind_label,
                    is_convert,
                    dir,
                    current_path,
                    exists,
                    undone: h.undone,
                    search_haystack,
                }
            })
            .collect()
    }

    fn reload_history(&mut self) {
        self.history = self.build_history_items(500, true);
        self.recent_history = self.history.iter().filter(|h| !h.undone).take(3).cloned().collect();
    }

    fn reload_recent_history(&mut self) {
        self.recent_history = self.build_history_items(12, false).into_iter().take(3).collect();
    }

    // ---------------------------------------------------------------- search

    fn stop_search(&mut self, keep_hits: bool) {
        self.search.cancel.store(true, Ordering::SeqCst);
        self.search.req += 1;
        self.search.busy = false;
        self.search.stage = None;
        if !keep_hits {
            self.search.hits.clear();
            self.search.sorted_hits.clear();
            self.search.selected = None;
        }
    }

    fn start_search(&mut self, ctx: &egui::Context) {
        let q = self.search.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.search.cancel.store(true, Ordering::SeqCst);
        let cancel = Arc::new(AtomicBool::new(false));
        self.search.cancel = cancel.clone();
        self.search.req += 1;
        let id = self.search.req;
        self.search.busy = true;
        self.search.stage = None;
        self.search.message = None;
        self.search.hits.clear();
        self.search.sorted_hits.clear();
        self.search.selected = None;
        self.search.submitted = q.clone();
        let (core, tx, ctx) = (self.core.clone(), self.search.tx.clone(), ctx.clone());
        let scope = SearchScope {
            folder: self.search.folder.clone(),
            media: self.search.media,
            include_folders: self.search.include_folders,
        };
        std::thread::spawn(move || {
            let r = core
                .search_streaming(&q, 30, &scope, &cancel, |u| {
                    let _ = tx.send((id, SearchMsg::Progress(u)));
                    ctx.request_repaint();
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send((id, SearchMsg::Done(r)));
            ctx.request_repaint();
        });
    }

    fn poll_search(&mut self) {
        while let Ok((id, msg)) = self.search.rx.try_recv() {
            if id != self.search.req {
                continue;
            }
            match msg {
                SearchMsg::Progress(u) => {
                    self.search.stage = if u.stage.is_empty() { None } else { Some(u.stage) };
                    self.search.hits = u.hits;
                    self.search.rebuild_sorted();
                }
                SearchMsg::Done(r) => {
                    self.search.busy = false;
                    self.search.stage = None;
                    match r {
                        Ok(h) => {
                            if h.is_empty() {
                                self.search.message = Some(format!("この範囲で「{}」に一致するファイルはありません", self.search.submitted));
                            }
                            self.search.hits = h;
                            self.search.rebuild_sorted();
                        }
                        Err(e) => self.search.message = Some(e),
                    }
                }
            }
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

    fn open_hit(&mut self, hit: &Hit) {
        if self.search.busy {
            self.stop_search(true);
        }
        self.opened(hit);
        crate::platform::open(Path::new(&hit.path));
    }

    fn reveal_hit(&mut self, hit: &Hit) {
        if self.search.busy {
            self.stop_search(true);
        }
        self.opened(hit);
        crate::platform::reveal(Path::new(&hit.path));
    }

    fn clustered_folder(&self) -> Option<(PathBuf, usize)> {
        let hits = &self.search.sorted_hits;
        if self.search.include_folders || hits.len() < 3 || hits.iter().any(|h| h.kind == "folder") {
            return None;
        }
        let mut excluded: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        if let Some(home) = dirs::home_dir() {
            excluded.insert(home.clone());
            for sub in ["Desktop", "Downloads", "Documents", "Pictures", "Movies", "Music"] {
                excluded.insert(home.join(sub));
            }
        }
        for dir in &self.watch_dirs {
            excluded.insert(dir.clone());
        }
        if let Some(scope_dir) = &self.search.folder {
            excluded.insert(scope_dir.clone());
        }

        let mut counts: HashMap<PathBuf, usize> = HashMap::new();
        for hit in hits {
            let mut cur = Path::new(&hit.path).parent();
            for _ in 0..5 {
                let Some(dir) = cur else { break };
                if dir.parent().is_none() || excluded.contains(dir) {
                    break;
                }
                if !crate::fsutil::name_of(dir).starts_with('.') {
                    *counts.entry(dir.to_path_buf()).or_default() += 1;
                }
                cur = dir.parent();
            }
        }
        counts
            .into_iter()
            .filter(|(_, count)| *count >= 3 && (*count as f64) / (hits.len() as f64) >= 0.30)
            .max_by(|(pa, ca), (pb, cb)| ca.cmp(cb).then_with(|| pa.as_os_str().len().cmp(&pb.as_os_str().len())))
    }

    fn search_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = palette(ui);
        if !self.show_search_folders && self.search.folder.is_some() {
            self.search.folder = None;
        }
        let watch_dirs = self.watch_dirs.clone();
        let show_folders = self.show_search_folders;
        let mut trigger_search = false;
        let mut clear_clicked = false;
        let mut stop_clicked = false;
        let mut open_folder_settings = false;

        // Search input + scope strip + filter bar
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("🔍").size(16.0).color(p.accent));
                let avail = (ui.available_width() - if self.search.query.is_empty() && !self.search.busy { 78.0 } else { 112.0 }).max(120.0);
                let te = egui::TextEdit::singleline(&mut self.search.query)
                    .hint_text("例：Amazonの請求書、海の写真、先週の会議メモ")
                    .desired_width(avail)
                    .frame(egui::Frame::NONE)
                    .font(egui::TextStyle::Heading);
                let r = ui.add(te);
                if self.search.focus {
                    r.request_focus();
                    self.search.focus = false;
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if !self.search.busy && !self.search.query.is_empty() && ui.small_button("✕").on_hover_text("クリア").clicked() {
                    clear_clicked = true;
                }
                if self.search.busy {
                    if ui.button("停止").on_hover_text("検索を停止").clicked() {
                        stop_clicked = true;
                    }
                } else if ui.add(egui::Button::new("検索").fill(p.accent)).clicked() || enter {
                    trigger_search = true;
                }
            });
            if show_folders {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("検索対象:").small().color(p.weak));
                    if scope_chip(ui, p, "登録済みすべて", self.search.folder.is_none()).clicked() && self.search.folder.is_some() {
                        self.search.folder = None;
                        trigger_search = true;
                    }
                    if watch_dirs.is_empty() {
                        ui.weak("登録済みフォルダなし");
                    } else {
                        for dir in &watch_dirs {
                            let active = self.search.folder.as_deref() == Some(dir.as_path());
                            let label = format!("📁 {}", crate::fsutil::name_of(dir));
                            if scope_chip(ui, p, &label, active).on_hover_text(parent_display_full(dir)).clicked() {
                                self.search.folder = if active { None } else { Some(dir.clone()) };
                                trigger_search = true;
                            }
                        }
                    }
                    if let Some(custom) = self.search.folder.clone().filter(|f| !watch_dirs.contains(f)) {
                        let label = format!("📁 {} ✕", crate::fsutil::name_of(&custom));
                        if scope_chip(ui, p, &label, true).on_hover_text(parent_display_full(&custom)).clicked() {
                            self.search.folder = None;
                            trigger_search = true;
                        }
                    }
                    if ui.small_button("別フォルダ…").on_hover_text("別のフォルダに絞り込む").clicked() {
                        if let Some(d) = rfd::FileDialog::new().set_title("検索するフォルダ").pick_folder() {
                            self.search.folder = Some(d);
                            trigger_search = true;
                        }
                    }
                    if ui.small_button("変更…").on_hover_text("監視・検索対象フォルダを変更").clicked() {
                        open_folder_settings = true;
                    }
                });
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let prev_media = self.search.media;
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
                if self.search.media != prev_media {
                    trigger_search = true;
                }

                if self.search.include_folders
                    && scope_chip(ui, p, "📁 フォルダ含む ✕", true)
                        .on_hover_text("検索結果にフォルダを含めるのを解除")
                        .clicked()
                {
                    self.search.include_folders = false;
                    trigger_search = true;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let prev_order = self.search.order;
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
                    if self.search.order != prev_order {
                        self.search.rebuild_sorted();
                    }
                    if !self.search.sorted_hits.is_empty() {
                        ui.weak(format!("{}件", self.search.sorted_hits.len()));
                    }
                    if self.search.busy {
                        let preparing = self.core.search_model_loading() || !self.core.search_model_loaded();
                        let label = self.search.stage.as_deref().unwrap_or(if preparing { "AIモデル準備中…" } else { "検索中…" });
                        ui.weak(label);
                        ui.spinner();
                    }
                });
            });
        });

        if clear_clicked {
            self.stop_search(false);
            self.search.query.clear();
            self.search.include_folders = false;
            self.search.message = None;
            self.search.focus = true;
            return;
        }
        if stop_clicked {
            let had_hits = !self.search.sorted_hits.is_empty();
            self.stop_search(true);
            if !had_hits {
                self.search.message = Some("検索を停止しました".into());
            }
            return;
        }
        if open_folder_settings {
            self.reload_settings();
            self.settings.tab = 0;
            self.page = Page::Settings;
            return;
        }
        if trigger_search && !self.search.query.trim().is_empty() {
            self.start_search(&ctx);
        }

        ui.add_space(6.0);

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && (!self.search.query.is_empty() || self.search.busy) {
            self.stop_search(false);
            self.search.query.clear();
            self.search.include_folders = false;
            self.search.message = None;
            self.search.focus = true;
        }

        if let Some(m) = self.search.message.clone() {
            let mut open_settings = false;
            let mut search_all = false;
            ui.add_space(36.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(m).color(p.weak));
                ui.add_space(4.0);
                ui.label(RichText::new("登録済みフォルダ外のファイルは検索対象に含まれません").small().color(p.weak));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let has_folder = self.search.folder.is_some();
                    let w = ui.available_width();
                    let est = if has_folder { 330.0 } else { 180.0 };
                    ui.add_space(((w - est) * 0.5).max(0.0));
                    if ui.button("検索対象フォルダを変更…").clicked() {
                        open_settings = true;
                    }
                    if has_folder && ui.button("登録済みすべてで探す").clicked() {
                        search_all = true;
                    }
                });
            });
            if open_settings {
                self.reload_settings();
                self.settings.tab = 0;
                self.page = Page::Settings;
            } else if search_all {
                self.search.folder = None;
                if !self.search.query.trim().is_empty() {
                    self.start_search(&ctx);
                }
            }
            return;
        }
        if self.search.busy && self.search.sorted_hits.is_empty() {
            let preparing = self.core.search_model_loading() || !self.core.search_model_loaded();
            let label = self.search.stage.clone().unwrap_or_else(|| {
                if preparing { "AIモデルを準備して検索中…" } else { "検索中…" }.into()
            });
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                ui.weak(label);
                ui.add_space(8.0);
                if ui.button("停止").clicked() {
                    self.stop_search(true);
                    self.search.message = Some("検索を停止しました".into());
                }
            });
            return;
        }
        if self.search.sorted_hits.is_empty() {
            ui.add_space(44.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("自然な言葉で画像・動画・書類・音声を探せます（日本語 / English）").color(p.weak));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let w = ui.available_width();
                    ui.add_space(((w - 360.0) * 0.5).max(0.0));
                    for sample in ["請求書", "スクリーンショット", "会議メモ", "海の写真"] {
                        if ui.button(sample).clicked() {
                            self.search.query = sample.into();
                            self.start_search(&ctx);
                        }
                    }
                });
            });
            return;
        }

        // Keyboard navigation across hits when search input doesn't own arrow keys
        if !self.search.sorted_hits.is_empty() {
            let len = self.search.sorted_hits.len();
            if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                self.search.selected = Some(self.search.selected.map_or(0, |s| (s + 1).min(len - 1)));
            } else if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                self.search.selected = Some(self.search.selected.map_or(0, |s| s.saturating_sub(1)));
            }
        }

        // Live streaming banner while search continues, or weak-match banner after completion
        if self.search.busy {
            let mut stop_now = false;
            let stage_text = self.search.stage.clone().unwrap_or_else(|| "検索中…".into());
            egui::Frame::new()
                .fill(p.accent.gamma_multiply(0.10))
                .stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.35)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(stage_text).small().color(p.weak));
                        ui.weak("· ファイルを開くと検索を止めます");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("停止").clicked() {
                                stop_now = true;
                            }
                        });
                    });
                });
            ui.add_space(6.0);
            if stop_now {
                self.stop_search(true);
            }
        } else if self.search.sorted_hits.iter().all(|h| h.weak) {
            let mut open_settings = false;
            egui::Frame::new()
                .fill(p.gold.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0, p.gold.gamma_multiply(0.45)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("ℹ 強い一致は見つかりませんでした — もしかしてこれらですか？（弱い一致）").small().color(p.weak));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("対象フォルダを変更…").clicked() {
                                open_settings = true;
                            }
                        });
                    });
                });
            ui.add_space(6.0);
            if open_settings {
                self.reload_settings();
                self.settings.tab = 0;
                self.page = Page::Settings;
                return;
            }
        }

        // 2-Pane layout: Inspector on right, List on left
        let mut action: Option<(Hit, &'static str)> = None;
        let selected_hit = self.search.selected.and_then(|idx| self.search.sorted_hits.get(idx).cloned());

        if let Some(hit) = selected_hit {
            let inspector_frame = egui::Frame::new()
                .fill(p.card_bg)
                .stroke(Stroke::new(1.0, p.card_border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(14));
            egui::Panel::right("search_inspector")
                .exact_size(252.0)
                .frame(inspector_frame)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        let hp = PathBuf::from(&hit.path);
                        let hk = kind_from_str(&hit.kind);
                        let is_folder = hit.kind == "folder";
                        ui.vertical_centered(|ui| {
                            if is_folder {
                                if draw_folder_thumb(ui, 148.0).clicked() {
                                    action = Some((hit.clone(), "open"));
                                }
                            } else if thumb_clickable(ui, &mut self.thumbs, &hp, 148.0, Some(hk)).clicked() {
                                self.preview_path = Some(hp.clone());
                            }
                        });
                        ui.add_space(10.0);
                        ui.label(RichText::new(file_name(&hit.path)).strong().size(14.5));
                        ui.label(RichText::new(parent_display(&hp)).small().color(p.weak));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let (badge, bcol) = hit_kind_badge(&hit.kind);
                            egui::Frame::new()
                                .fill(bcol.gamma_multiply(0.16))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::symmetric(7, 2))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(badge).small().color(bcol).strong());
                                });
                            if hit.weak {
                                weak_match_badge(ui, p);
                            }
                            if let Some(d) = &hit.date {
                                ui.weak(d);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(format!("{}%", (hit.score * 100.0).round())).small().strong().color(p.weak));
                            });
                        });
                        ui.add(egui::ProgressBar::new(hit.score.clamp(0.0, 1.0)).fill(if hit.weak { p.gold } else { p.accent }).desired_height(5.0));
                        ui.separator();
                        ui.vertical_centered_justified(|ui| {
                            if is_folder {
                                if primary_button(ui, "フォルダを開く").clicked() {
                                    action = Some((hit.clone(), "open"));
                                }
                                if ui.button("このフォルダ内で検索").clicked() {
                                    action = Some((hit.clone(), "scope_folder"));
                                }
                            } else {
                                if primary_button(ui, "開く").clicked() {
                                    action = Some((hit.clone(), "open"));
                                }
                                if ui.button(if cfg!(windows) { "エクスプローラーで表示" } else { "Finderで表示" }).clicked() {
                                    action = Some((hit.clone(), "reveal"));
                                }
                                ui.horizontal(|ui| {
                                    if ui.button("名前を付け直す").clicked() {
                                        action = Some((hit.clone(), "rename"));
                                    }
                                    if ui.button("元に戻す").clicked() {
                                        action = Some((hit.clone(), "restore"));
                                    }
                                });
                            }
                        });
                    });
                });
        }

        if let Some((cluster_dir, cluster_count)) = self.clustered_folder() {
            let mut open_cluster = false;
            let mut enable_folders = false;
            egui::Panel::bottom("search_cluster_bar")
                .show_separator_line(false)
                .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(0, 6)))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        egui::Frame::new()
                            .fill(p.card_bg)
                            .stroke(Stroke::new(1.0, p.card_border))
                            .corner_radius(CornerRadius::same(16))
                            .inner_margin(Margin::symmetric(14, 7))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("📁").color(p.gold));
                                    ui.label(RichText::new(format!("{} に{}件集中", crate::fsutil::name_of(&cluster_dir), cluster_count)).small());
                                    if ui.add(egui::Button::new(RichText::new("フォルダを含めて検索").color(Color32::WHITE).small()).fill(p.accent)).clicked() {
                                        enable_folders = true;
                                    }
                                    if ui.small_button("開く").clicked() {
                                        open_cluster = true;
                                    }
                                });
                            });
                    });
                });
            if enable_folders {
                self.search.include_folders = true;
                self.start_search(&ctx);
            } else if open_cluster {
                crate::platform::open(&cluster_dir);
            }
        }

        let hits = &self.search.sorted_hits;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, h) in hits.iter().enumerate() {
                let path = PathBuf::from(&h.path);
                let hk = kind_from_str(&h.kind);
                let is_folder = h.kind == "folder";
                let is_sel = self.search.selected == Some(i);
                let row_frame = egui::Frame::new()
                    .fill(if is_sel { p.row_selected } else { p.card_bg })
                    .stroke(Stroke::new(1.0, if is_sel { p.accent } else { p.card_border }))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(10, 7));
                let resp = row_frame
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if is_folder {
                                let _ = draw_folder_thumb(ui, 42.0);
                            } else {
                                let _ = thumb_clickable(ui, &mut self.thumbs, &path, 42.0, Some(hk));
                            }
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(RichText::new(file_name(&h.path)).strong()).truncate());
                                ui.add(egui::Label::new(RichText::new(parent_display(&path)).small().color(p.weak)).truncate());
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.weak(format!("{}%", (h.score * 100.0).round()));
                                if h.weak {
                                    weak_match_badge(ui, p);
                                }
                            });
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                if resp.clicked() {
                    self.search.selected = Some(i);
                }
                if resp.double_clicked() {
                    action = Some((h.clone(), "open"));
                }
                resp.context_menu(|ui| {
                    if is_folder {
                        if ui.button("フォルダを開く").clicked() {
                            action = Some((h.clone(), "open"));
                        }
                        if ui.button("このフォルダ内で検索").clicked() {
                            action = Some((h.clone(), "scope_folder"));
                        }
                    } else {
                        if ui.button("開く").clicked() {
                            action = Some((h.clone(), "open"));
                        }
                        if ui.button(if cfg!(windows) { "エクスプローラーで表示" } else { "Finderで表示" }).clicked() {
                            action = Some((h.clone(), "reveal"));
                        }
                        ui.separator();
                        if ui.button("名前を付け直す…").clicked() {
                            action = Some((h.clone(), "rename"));
                        }
                        if ui.button("元の名前に戻す").clicked() {
                            action = Some((h.clone(), "restore"));
                        }
                    }
                });
                ui.add_space(4.0);
            }
        });

        if let Some((h, what)) = action {
            let path = PathBuf::from(&h.path);
            match what {
                "open" => self.open_hit(&h),
                "reveal" => self.reveal_hit(&h),
                "scope_folder" => {
                    self.search.include_folders = false;
                    self.search.folder = Some(path);
                    self.start_search(&ctx);
                }
                "rename" => self.start_rename(&ctx, vec![path]),
                _ => match self.core.restore_file(&path) {
                    Ok(_) => {
                        self.reload_recent_history();
                        self.start_search(&ctx);
                    }
                    Err(e) => self.search.message = Some(format!("{e:#}")),
                },
            }
        }
    }

    // ---------------------------------------------------------------- rename

    fn start_rename(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        self.start_rename_with(ctx, paths, false, None);
    }

    fn tidy_folder(&mut self, ctx: &egui::Context) {
        let Some(dir) = rfd::FileDialog::new()
            .set_title("整理するフォルダを選択（まだ何も変更しません）")
            .set_directory(dirs::desktop_dir().unwrap_or_default())
            .pick_folder()
        else {
            return;
        };
        self.tidy_folder_path(ctx, dir);
    }

    fn tidy_folder_path(&mut self, ctx: &egui::Context, dir: PathBuf) {
        match self.core.scan_folder(&dir, true) {
            Ok(files) if files.is_empty() => {
                crate::platform::notify("名前を付け直すファイルは見つかりませんでした", "「IMG_1234」「スクリーンショット…」のような機械的な名前の画像・動画・書類・音声が見つかりませんでした。");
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
        self.reload_history();
        self.page = Page::History;
        self.show(ctx);
    }

    fn start_rename_with(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, selectable: bool, title: Option<String>) {
        let mut items = self.rename.lock().unwrap();
        if selectable || self.rename_selectable || self.page != Page::Rename || self.renaming || items.iter().all(|i| i.result.is_some()) {
            items.clear();
            self.rename_selectable = selectable;
            self.rename_title = title;
            self.rename_applied = 0;
        }
        let start = items.len();
        for p in paths {
            if items.iter().any(|i| i.path == p) {
                continue;
            }
            items.push(RenameItem {
                path: p,
                options: vec![],
                choice: 0,
                custom: String::new(),
                loading: true,
                error: None,
                result: None,
                include: true,
                expanded: !selectable,
            });
        }
        let todo: Vec<(usize, PathBuf)> = items.iter().enumerate().skip(start).map(|(i, it)| (i, it.path.clone())).collect();
        drop(items);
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
        let selectable = self.rename_selectable;
        let (core, list, ctx) = (self.core.clone(), self.rename.clone(), ctx.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let jobs: Vec<(usize, PathBuf, String)> = list
                .lock()
                .unwrap()
                .iter()
                .enumerate()
                .filter(|(_, it)| it.result.is_none() && !it.loading && it.include)
                .map(|(i, it)| (i, it.path.clone(), it.selected_name()))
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
            if !selectable && all {
                std::thread::sleep(Duration::from_millis(700));
                let _ = tx.send(Msg::Do(Action::Background));
            }
            ctx.request_repaint();
        });
    }

    fn rename_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = palette(ui);
        let selectable = self.rename_selectable;

        let (n, done, checked, applied, pending_cnt) = {
            let l = self.rename.lock().unwrap();
            let n = l.len();
            let done = l.iter().filter(|i| !i.loading).count();
            let checked = l.iter().filter(|i| i.include && i.result.is_none()).count();
            let applied = l.iter().filter(|i| i.result.is_some()).count();
            let pending = l.iter().filter(|i| i.include && i.result.is_none() && !i.loading && !i.selected_name().is_empty()).count();
            (n, done, checked, applied, pending)
        };
        if applied > self.rename_applied {
            self.rename_applied = applied;
            self.reload_recent_history();
        }
        let finished_batch = selectable && applied > 0 && pending_cnt == 0 && !self.renaming;

        ui.horizontal(|ui| {
            ui.heading(self.rename_title.clone().unwrap_or_else(|| if n == 1 { "名前を付ける".to_string() } else { format!("{n}個のファイルに名前を付ける") }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if selectable {
                    if ui.link("すべて解除").clicked() {
                        self.rename.lock().unwrap().iter_mut().for_each(|i| if i.result.is_none() { i.include = false; });
                    }
                    if ui.link("すべて選択").clicked() {
                        self.rename.lock().unwrap().iter_mut().for_each(|i| if i.result.is_none() { i.include = true; });
                    }
                    ui.weak(format!("選択中: {checked} / {n}件"));
                }
            });
        });
        if selectable {
            ui.weak("変更前と提案名を確認して、変えたいものだけチェックしてください。");
        }
        if finished_batch {
            egui::Frame::new()
                .fill(p.ok.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0, p.ok.gamma_multiply(0.45)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("✓ {applied}件の名前を変更しました。履歴からいつでも元に戻せます。")).color(p.ok).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("変更の履歴を見る").clicked() {
                                self.open_history(&ctx);
                            }
                        });
                    });
                });
        }

        ui.add_space(4.0);
        let ready = pending_cnt > 0;
        let busy = self.renaming && self.rename.lock().unwrap().iter().any(|i| i.result.is_none() && i.error.is_none());
        if !busy {
            self.renaming = false;
        }

        let mut clicked_preview: Option<PathBuf> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - 52.0).show(ui, |ui| {
            let mut items = self.rename.lock().unwrap();
            for it in items.iter_mut() {
                let row_alpha = if selectable && !it.include && it.result.is_none() { 0.55 } else { 1.0 };
                let row_frame = egui::Frame::new()
                    .fill(p.card_bg.gamma_multiply(row_alpha))
                    .stroke(Stroke::new(1.0, p.card_border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(12, 10));
                row_frame.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if selectable && it.result.is_none() {
                            ui.checkbox(&mut it.include, "");
                        }
                        let thumb_sz = if selectable { 48.0 } else { 72.0 };
                        if thumb_clickable(ui, &mut self.thumbs, &it.path, thumb_sz, None)
                            .on_hover_text("クリックして拡大プレビュー")
                            .clicked()
                        {
                            clicked_preview = Some(it.path.clone());
                        }
                        ui.vertical(|ui| {
                            let old_name = crate::fsutil::name_of(&it.path);
                            if selectable {
                                ui.horizontal(|ui| {
                                    let mut old_rt = RichText::new(&old_name).color(p.weak);
                                    if it.include && it.result.is_none() {
                                        old_rt = old_rt.strikethrough();
                                    }
                                    ui.add(egui::Label::new(old_rt).truncate());
                                    if !it.loading && it.result.is_none() {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            let lbl = if it.expanded { "閉じる ▲" } else { "候補を変更 ▼" };
                                            if ui.small_button(lbl).clicked() {
                                                it.expanded = !it.expanded;
                                            }
                                        });
                                    }
                                });
                                if it.loading {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.weak("解析中…");
                                    });
                                } else if let Some(r) = &it.result {
                                    ui.colored_label(p.ok, format!("✓ {r}"));
                                } else {
                                    let chosen = it.selected_name();
                                    if !chosen.is_empty() {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("→").color(p.accent).strong());
                                            ui.add(egui::Label::new(RichText::new(chosen).strong()).truncate());
                                        });
                                    }
                                }
                            } else {
                                ui.label(RichText::new(&old_name).strong());
                            }

                            if (!selectable || it.expanded) && it.result.is_none() && !it.loading {
                                ui.add_space(4.0);
                                for (k, o) in it.options.iter().enumerate() {
                                    ui.radio_value(&mut it.choice, k, o);
                                }
                                let custom = it.options.len();
                                ui.radio_value(&mut it.choice, custom, "自分で入力");
                                if it.choice == custom || it.options.is_empty() {
                                    it.choice = custom;
                                    ui.add(egui::TextEdit::singleline(&mut it.custom).hint_text("新しい名前（拡張子は自動）").desired_width(360.0));
                                }
                            } else if !selectable && it.loading {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.weak("解析中…");
                                });
                            } else if !selectable {
                                if let Some(r) = &it.result {
                                    ui.colored_label(p.ok, format!("✓ 変更しました: {r}"));
                                }
                            }
                            if let Some(e) = &it.error {
                                ui.colored_label(p.err, e);
                            }
                        });
                    });
                });
                ui.add_space(6.0);
            }
        });
        if let Some(pv) = clicked_preview {
            self.preview_path = Some(pv);
        }

        ui.separator();
        ui.horizontal(|ui| {
            if selectable && done < n {
                ui.add(egui::ProgressBar::new(done as f32 / n.max(1) as f32).fill(p.accent).desired_width(120.0).desired_height(6.0));
                ui.weak(format!("{done} / {n} 件を解析"));
            } else {
                ui.weak("AI の候補から選ぶか、自分で入力できます。あとから「履歴」で取り消せます。");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !finished_batch {
                    let label = if selectable { format!("{checked}件の名前を変更") } else { "名前を変更".into() };
                    let go = egui::Button::new(RichText::new(label).color(Color32::WHITE).strong()).fill(p.accent);
                    if ui.add_enabled(ready && !busy, go).clicked() || (ready && !busy && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command)) {
                        self.apply_rename(&ctx);
                    }
                }
                let cancel_label = if finished_batch { "閉じる" } else { "キャンセル" };
                if ui.button(cancel_label).clicked() {
                    self.rename.lock().unwrap().clear();
                    self.rename_applied = 0;
                    self.page = Page::Guide;
                    if !selectable {
                        self.hide(&ctx);
                    }
                }
            });
        });
    }

    // ---------------------------------------------------------------- history

    fn history_page(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            VStack_header(ui, "変更の履歴", "Nameliaが変えた名前や形式は、すべてここから元に戻せます。ファイルを上書きすることはありません。", p.weak);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("↻ 再読み込み").clicked() {
                    self.reload_history();
                }
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.history_filter).hint_text("履歴を絞り込み…").desired_width(240.0));
            if !self.history_filter.is_empty() && ui.small_button("✕").clicked() {
                self.history_filter.clear();
            }
            ui.checkbox(&mut self.history_only_restorable, "復元可能のみ");
        });
        if let Some(n) = &self.history_note {
            ui.colored_label(p.err, n);
        }
        ui.add_space(6.0);

        let filter = self.history_filter.trim().to_lowercase();
        let visible_rows: Vec<HistoryItem> = self
            .history
            .iter()
            .filter(|h| {
                if self.history_only_restorable && (h.undone || !h.exists) {
                    return false;
                }
                filter.is_empty() || h.search_haystack.contains(&filter)
            })
            .cloned()
            .collect();

        if visible_rows.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| ui.weak(if self.history.is_empty() { "まだ変更はありません" } else { "条件に一致する履歴はありません" }));
            return;
        }

        let mut restore = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for h in &visible_rows {
                let alpha = if h.undone { 0.65 } else { 1.0 };
                egui::Frame::new()
                    .fill(p.card_bg.gamma_multiply(alpha))
                    .stroke(Stroke::new(1.0, p.card_border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let mut from_rt = RichText::new(&h.from_name).color(p.weak);
                                    if !h.undone {
                                        from_rt = from_rt.strikethrough();
                                    }
                                    ui.label(from_rt);
                                    ui.label(RichText::new("→").color(if h.undone { p.weak } else { p.accent }));
                                    let mut to_rt = RichText::new(&h.to_name);
                                    if h.undone {
                                        to_rt = to_rt.strikethrough().color(p.weak);
                                    } else {
                                        to_rt = to_rt.strong();
                                    }
                                    ui.label(to_rt);
                                });
                                ui.horizontal(|ui| {
                                    let bcol = if h.is_convert { p.gold } else { p.accent };
                                    egui::Frame::new()
                                        .fill(bcol.gamma_multiply(0.15))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(6, 1))
                                        .show(ui, |ui| {
                                            ui.label(RichText::new(h.kind_label).small().color(bcol));
                                        });
                                    ui.weak(format!("{} · {}", h.when, h.dir));
                                });
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if h.undone {
                                    ui.weak("元に戻しました");
                                } else {
                                    if ui.add_enabled(h.exists, egui::Button::new("元に戻す")).clicked() {
                                        restore = Some(h.id);
                                    }
                                    if h.exists && ui.button("場所を開く").clicked() {
                                        crate::platform::reveal(&h.current_path);
                                    }
                                }
                            });
                        });
                    });
                ui.add_space(4.0);
            }
        });
        if let Some(id) = restore {
            self.history_note = self.core.restore_entry(id).err().map(|e| format!("{e:#}"));
            self.reload_history();
        }
    }

    // ---------------------------------------------------------------- settings

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            let tabs = ["一般", "命名", "モデル", "形式変換", "検索と学習",
                #[cfg(windows)]
                "アップデート",
            ];
            for (i, t) in tabs.iter().enumerate() {
                let active = self.settings.tab == i;
                let btn = egui::Button::new(RichText::new(*t).color(if active { Color32::WHITE } else { ui.visuals().text_color() }))
                    .fill(if active { p.accent } else { p.pill_bg })
                    .corner_radius(CornerRadius::same(14));
                if ui.add(btn).clicked() {
                    self.settings.tab = i;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((m, ok)) = &self.settings.note {
                    ui.colored_label(if *ok { p.ok } else { p.err }, m);
                }
            });
        });
        ui.add_space(6.0);
        #[cfg(windows)]
        if self.settings.tab == 5 {
            let tx = self.tx.clone();
            egui::ScrollArea::vertical().show(ui, |ui| {
                section(ui, "Nameliaのバージョン");
                card(ui, |ui| self.updates.show(ui, move || { let _ = tx.send(Msg::Quit); }));
            });
            return;
        }
        let before = self.settings.cfg.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let c = &mut self.settings.cfg;
            match self.settings.tab {
                0 => {
                    section(ui, "監視・検索するフォルダ");
                    card(ui, |ui| {
                        let mut remove = None;
                        for (i, d) in c.watch_dirs.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(format!("📁 {}", parent_display_full(d))).truncate());
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("削除").on_hover_text("監視をやめる").clicked() {
                                        remove = Some(i);
                                    }
                                });
                            });
                            if i + 1 < c.watch_dirs.len() {
                                ui.separator();
                            }
                        }
                        if let Some(i) = remove {
                            c.watch_dirs.remove(i);
                        }
                        ui.add_space(4.0);
                        if ui.button("フォルダを追加…").clicked() {
                            if let Some(ds) = rfd::FileDialog::new().set_title("監視するフォルダ").pick_folders() {
                                for d in ds {
                                    if !c.watch_dirs.contains(&d) {
                                        c.watch_dirs.push(d);
                                    }
                                }
                            }
                        }
                        ui.separator();
                        toggle_row(ui, &mut c.recursive, "サブフォルダも監視する");
                    });
                    section(ui, "自動命名");
                    card(ui, |ui| {
                        toggle_row(ui, &mut c.auto_rename, "新しい画像・動画・書類・音声に自動で名前を付ける");
                        ui.separator();
                        ui.add_enabled_ui(c.auto_rename, |ui| {
                            toggle_row(ui, &mut c.rename_only_generic_names, "「IMG_1234」「スクリーンショット…」など機械的な名前だけ変更する");
                        });
                        ui.separator();
                        toggle_row(ui, &mut c.notify, "名前を変えたら通知する");
                    });
                    section(ui, "起動");
                    card(ui, |ui| {
                        #[cfg(windows)]
                        {
                            let mut on = crate::platform::login_item_enabled();
                            if toggle_row(ui, &mut on, "サインイン時にNameliaを開く") {
                                let exe = std::env::current_exe().ok();
                                let _ = crate::platform::set_login_item(if on { exe.as_deref() } else { None });
                            }
                            ui.separator();
                            ui.weak("エクスプローラーの右クリック（Windows 11 では「その他のオプションを確認」）に「Nameliaで名前を付ける…」が追加されています。");
                        }
                        #[cfg(not(windows))]
                        ui.weak("macOS では Namelia.app の設定からログイン項目を設定できます。");
                    });
                }
                1 => {
                    let is_en = match c.name_language {
                        NameLang::En => true,
                        NameLang::Ja => false,
                        NameLang::Auto => !crate::platform::system_is_japanese(),
                    };
                    let sample = |t: &str, sep: &str, words: &[&str], ext: &str| {
                        let name = words.join(sep);
                        format!("{}.{ext}", t.replace("{date}", "2026-11-29").replace("{ymd}", "20261129").replace("{name}", &name))
                    };
                    let previews: Vec<(&str, String)> = if is_en {
                        vec![
                            ("IMG_5501.jpg", sample(&c.name_template, &c.word_separator, &["Starbucks", "Coffee"], "jpg")),
                            ("download (1).pdf", sample(&c.name_template, &c.word_separator, &["Invoice", "Yamada", "Oct"], "pdf")),
                            ("New Recording 3.m4a", sample(&c.name_template, &c.word_separator, &["Launch", "Prep", "Memo"], "m4a")),
                        ]
                    } else {
                        vec![
                            ("IMG_5501.jpg", sample(&c.name_template, &c.word_separator, &["スターバックス", "コーヒー"], "jpg")),
                            ("download (1).pdf", sample(&c.name_template, &c.word_separator, &["請求書", "山田商店", "10月分"], "pdf")),
                            ("新規録音 3.m4a", sample(&c.name_template, &c.word_separator, &["新製品", "発売日", "準備メモ"], "m4a")),
                        ]
                    };

                    section(ui, "仕上がりプレビュー");
                    card(ui, |ui| {
                        for (idx, (old, new)) in previews.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(*old).monospace().small().color(p.weak).strikethrough());
                                ui.label(RichText::new("→").color(p.accent));
                                ui.add(egui::Label::new(RichText::new(new).monospace().small().strong()).truncate());
                            });
                            if idx + 1 < previews.len() {
                                ui.separator();
                            }
                        }
                    });

                    section(ui, "ファイル名");
                    card(ui, |ui| {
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
                        let presets = ["{date}_{name}", "{ymd}_{name}", "{name}_{date}", "{name}"];
                        let before_tpl = c.name_template.clone();
                        egui::ComboBox::from_label("形式")
                            .selected_text(sample(&c.name_template, &c.word_separator, &["請求書", "山田商店", "10月分"], "pdf"))
                            .show_ui(ui, |ui| {
                                for t in presets {
                                    ui.selectable_value(
                                        &mut c.name_template,
                                        t.to_string(),
                                        sample(t, &c.word_separator, &["請求書", "山田商店", "10月分"], "pdf"),
                                    );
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
                        if c.name_template != before_tpl {
                            c.date_prefix = crate::fsutil::template_has_date(&c.name_template);
                        }
                        ui.add(egui::Slider::new(&mut c.name_max_chars, 20..=120).text("最大文字数"));
                    });
                    section(ui, "動画");
                    card(ui, |ui| {
                        ui.add(egui::Slider::new(&mut c.video_frames, 1..=16).text("解析するフレーム数"));
                        ui.add(egui::Slider::new(&mut c.model.max_images, 1..=8).text("モデルに見せる画像の上限"));
                    });
                }
                2 => {
                    section(ui, "命名モデル");
                    card(ui, |ui| {
                        ui.radio_value(&mut c.naming_mode, Mode::Advanced, "LFM3-Omni-2B（画像・動画・音声）");
                        ui.radio_value(&mut c.naming_mode, Mode::Standard, "LFM2.5-VL-450M（軽量・画像と動画フレーム）");
                    });
                    section(ui, "検索モデル");
                    card(ui, |ui| {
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
                    });
                    section(ui, "メモリと処理");
                    card(ui, |ui| {
                        ui.add(egui::Slider::new(&mut c.model.idle_unload_secs, 15..=3600).text("使っていない時、この秒数でモデルを解放"));
                        ui.add(egui::Slider::new(&mut c.model.parallel, 1..=8).text("並列処理数"));
                        let mut gpu = c.model.gpu_layers != 0;
                        if toggle_row(ui, &mut gpu, "GPU を使う（VRAM が 4 GB 以下ならオフのまま、RAM だけで動かします）") {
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
                    });
                }
                3 => {
                    section(ui, "形式変換");
                    card(ui, |ui| {
                        toggle_row(ui, &mut c.convert_on_extension_change, "拡張子を変更したら、ファイルの形式も変換する");
                        ui.weak("例：「写真.png」を「写真.jpg」に変えると中身もJPEGに変換します。変換前のファイルはバックアップされ、失敗した場合は元の形式と拡張子に戻します。");
                        if cfg!(windows) {
                            ui.weak("動画の音声解析と形式変換には ffmpeg が必要です（winget install ffmpeg）。");
                        }
                    });
                    section(ui, "バックアップ");
                    card(ui, |ui| {
                        ui.add(egui::Slider::new(&mut c.backup_keep_days, 1..=365).text("変換前のファイルを保管する日数"));
                        if ui.button("バックアップフォルダを開く").clicked() {
                            crate::platform::open(&crate::config::backup_dir());
                        }
                    });
                }
                _ => {
                    section(ui, "検索");
                    card(ui, |ui| {
                        toggle_row(ui, &mut c.show_search_folders, "検索画面に対象フォルダを表示");
                        ui.separator();
                        toggle_row(ui, &mut c.search_semantic, "意味検索を使う（検索用データをこのPCに保存）");
                        ui.separator();
                        toggle_row(ui, &mut c.search_use_images, "検索時に画像も見て判断する（文字のない写真に有効）");
                        ui.separator();
                        toggle_row(ui, &mut c.store_ocr_text, "OCRの文字列を保存して検索を速くする");
                        ui.separator();
                        ui.add_enabled(!c.search_semantic, egui::Slider::new(&mut c.search_rerank_top, 10..=200).text("従来の検索でAIが比較する候補数"));
                    });
                    section(ui, "学習");
                    card(ui, |ui| {
                        toggle_row(ui, &mut c.collect_feedback, "名前の修正や検索結果の選択を学習データとして記録する");
                        ui.add_space(4.0);
                        if ui.button("学習データを書き出す…").clicked() {
                            if let Some(out) = rfd::FileDialog::new().set_file_name("namelia-sft.jsonl").save_file() {
                                let r = crate::sft::export(&self.core.db.lock().unwrap(), &out);
                                self.settings.note = Some(match r {
                                    Ok(n) => (format!("{n}件を書き出しました"), true),
                                    Err(e) => (format!("{e:#}"), false),
                                });
                            }
                        }
                        ui.weak("データはこのPC内に保存されます。意味検索ではファイル名とOCRの埋め込みを使います。");
                    });
                }
            }
        });
        if self.settings.cfg != before {
            self.settings.changed_at = Some(Instant::now());
        }
    }

    fn save_settings_if_due(&mut self) {
        let Some(t) = self.settings.changed_at else { return };
        if t.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.settings.changed_at = None;
        if self.settings.cfg == self.settings.saved_cfg {
            return;
        }
        let old_mode = self.core.cfg().mode;
        let old_gpu = self.core.cfg().model.gpu_layers;
        match self.core.set_cfg(self.settings.cfg.clone()) {
            Ok(()) => {
                if old_mode != self.settings.cfg.mode || old_gpu != self.settings.cfg.model.gpu_layers {
                    self.core.model.shutdown();
                }
                self.settings.saved_cfg = self.settings.cfg.clone();
                self.watch_dirs = self.settings.cfg.watch_dirs.clone();
                self.show_search_folders = self.settings.cfg.show_search_folders;
                self.settings.note = Some(("保存しました".into(), true));
            }
            Err(e) => self.settings.note = Some((format!("{e:#}"), false)),
        }
    }

    // ---------------------------------------------------------------- guide (home)

    fn guide_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = palette(ui);

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Hero Drop Zone + Primary Actions
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let icon_r = ui.allocate_exact_size(Vec2::splat(40.0), egui::Sense::hover()).0;
                    egui::Image::new(&self.app_icon)
                        .fit_to_exact_size(Vec2::splat(40.0))
                        .paint_at(ui, icon_r);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("まずは、散らかったフォルダから").strong().size(15.5));
                        ui.label(RichText::new("「IMG_1234」「スクリーンショット…」などのファイルを探し、AIが提案する名前を一覧で見せます。ここにファイルやフォルダをドロップしても始められます。").color(p.weak));
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "✨ フォルダを整理してみる…").clicked() {
                        self.tidy_folder(&ctx);
                    }
                    if ui.button("ファイルを選ぶ…").clicked() {
                        self.handle(&ctx, Action::Rename(vec![]));
                    }
                });
            });

            ui.add_space(10.0);

            // Recent changes (quick undo)
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("最近の変更").strong().size(14.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.link("すべて見る →").clicked() {
                            self.open_history(&ctx);
                        }
                    });
                });
                ui.add_space(4.0);
                if self.recent_history.is_empty() {
                    ui.weak("まだ変更の履歴はありません。フォルダ整理や自動命名を使うとここに表示されます。");
                } else {
                    let mut undo_id = None;
                    let recent = self.recent_history.clone();
                    for (idx, h) in recent.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&h.from_name).color(p.weak).strikethrough());
                                    ui.label(RichText::new("→").color(p.accent));
                                    ui.label(RichText::new(&h.to_name).strong());
                                });
                                ui.weak(&h.dir);
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add_enabled(h.exists, egui::Button::new("元に戻す")).clicked() {
                                    undo_id = Some(h.id);
                                }
                            });
                        });
                        if idx + 1 < recent.len() {
                            ui.separator();
                        }
                    }
                    if let Some(id) = undo_id {
                        let _ = self.core.restore_entry(id);
                        self.reload_recent_history();
                    }
                }
            });

            ui.add_space(10.0);

            // Usage tips (collapsible, matching macOS)
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let toggle_lbl = if self.guide_show_tips { "▼ 使い方のヒント" } else { "▶ 使い方のヒント" };
                    if ui.add(egui::Button::new(RichText::new(toggle_lbl).strong()).frame(false)).clicked() {
                        self.guide_show_tips = !self.guide_show_tips;
                    }
                });
                if self.guide_show_tips {
                    ui.separator();
                    let tip = |ui: &mut egui::Ui, title: &str, body: &str| {
                        ui.label(RichText::new(title).strong());
                        ui.label(RichText::new(body).small().color(p.weak));
                        ui.add_space(4.0);
                    };
                    tip(ui, if cfg!(windows) { "タスクバーの通知領域" } else { "メニューバー" },
                        "通知領域のNameliaアイコンを右クリックすると、検索、直前の変更の取り消し、監視の一時停止、設定ができます。ウィンドウを閉じてもNameliaは常駐し続けます。");
                    tip(ui, "ファイルの名前を付け直す",
                        if cfg!(windows) { "画像・動画・書類・音声を右クリックして「Nameliaで名前を付ける…」を選ぶと、AIの候補から選ぶか自分で名前を入力できます（Windows 11 では「その他のオプションを確認」の中にあります）。" } else { "画像・動画・書類・音声を選び、AIの候補を使うか、自分で名前を入力できます。" });
                    tip(ui, "どこからでも検索",
                        "Ctrl + Alt + N で検索画面を開きます。PowerToys Run や Flow Launcher からは namelia://search?q=海の写真 のように呼び出せます。");
                    tip(ui, "最初の検索・解析とメモリ",
                        "最初はAIモデルのダウンロードと準備に時間がかかります。しばらく使わないとメモリを解放します。標準ではCPUとRAMだけで動きます（使用中は約2 GB）。");
                }
            });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("🔍 検索…").clicked() {
                    self.handle(&ctx, Action::Search(None));
                }
                if ui.button("履歴…").clicked() {
                    self.open_history(&ctx);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("設定…").clicked() {
                        self.handle(&ctx, Action::Settings);
                    }
                });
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
                    if self.page == Page::Rename && !self.rename_selectable {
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

#[allow(non_snake_case)]
fn VStack_header(ui: &mut egui::Ui, title: &str, subtitle: &str, weak: Color32) {
    ui.vertical(|ui| {
        ui.heading(title);
        ui.label(RichText::new(subtitle).small().color(weak));
    });
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).strong().size(13.5));
    ui.add_space(2.0);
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

fn parent_display_full(p: &Path) -> String {
    let s = p.display().to_string();
    match dirs::home_dir() {
        Some(h) => s.replacen(&h.display().to_string(), "~", 1),
        None => s,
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
            let loaded = self.core.model.is_loaded() || self.core.titles.is_loaded() || self.core.semantic.is_loaded();
            self.status_paused = paused;
            self.status_mode = c.mode;
            self.status_loaded = loaded;
            self.watch_dirs = c.watch_dirs;
            self.show_search_folders = c.show_search_folders;
            self.status = format!(
                "{} · {} · {}",
                if paused { "一時停止中" } else { "監視中" },
                if c.mode == Mode::Advanced { "d1-2B" } else { "d1-omni-600M" },
                if loaded { "モデル使用中" } else { "待機" }
            );
            self.status_item.set_text(&self.status);
            self.pause_item.set_checked(paused);
            self.status_at = Instant::now();
        }
        ctx.request_repaint_after(Duration::from_millis(if self.visible { 500 } else { 1500 }));

        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let p = palette(ui);

        // Handle window-wide drag & drop
        let (hovered_drop, dropped_paths): (bool, Vec<PathBuf>) = ctx.input(|i| {
            let hov = !i.raw.hovered_files.is_empty();
            let paths = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
            (hov, paths)
        });
        if !dropped_paths.is_empty() {
            if dropped_paths.len() == 1 && dropped_paths[0].is_dir() {
                self.tidy_folder_path(&ctx, dropped_paths[0].clone());
            } else {
                let files: Vec<PathBuf> = dropped_paths.into_iter().filter(|f| f.is_file()).collect();
                if !files.is_empty() {
                    self.start_rename(&ctx, files);
                }
            }
        }

        // Top Navigation Bar (Mac-style segmented header + live clickable status pill)
        egui::Panel::top("nav").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let icon_rect = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::hover()).0;
                egui::Image::new(&self.app_icon).paint_at(ui, icon_rect);
                ui.label(RichText::new("Namelia").strong().size(16.0));
                ui.add_space(6.0);

                egui::Frame::new()
                    .fill(p.pill_bg)
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::symmetric(4, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (pg, label) in [
                                (Page::Guide, "ホーム"),
                                (Page::Search, "検索"),
                                (Page::Rename, "名前を付ける"),
                                (Page::History, "履歴"),
                                (Page::Settings, "設定"),
                            ] {
                                let active = self.page == pg;
                                let btn = egui::Button::new(
                                    RichText::new(label).color(if active { Color32::WHITE } else { ui.visuals().text_color() }),
                                )
                                .fill(if active { p.accent } else { Color32::TRANSPARENT })
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(13));
                                if ui.add(btn).clicked() {
                                    match pg {
                                        Page::Guide => self.reload_recent_history(),
                                        Page::History => self.reload_history(),
                                        Page::Settings => self.reload_settings(),
                                        Page::Search => self.search.focus = true,
                                        Page::Rename => {}
                                    }
                                    self.page = pg;
                                }
                            }
                        });
                    });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let dot_col = if self.status_paused { p.gold } else { p.ok };
                    let model_str = if self.status_mode == Mode::Advanced { "d1-2B" } else { "d1-omni-600M" };
                    let text = if self.status_paused {
                        "一時停止中".to_string()
                    } else {
                        format!("監視中 · {model_str}")
                    };
                    let pill = egui::Frame::new()
                        .fill(p.pill_bg)
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                                ui.painter().circle_filled(dot_r.center(), 4.0, dot_col);
                                ui.label(RichText::new(text).small());
                            });
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_text(if self.status_paused { "クリックして監視を再開" } else { "クリックして監視を一時停止" });
                    if pill.clicked() {
                        let next = !self.core.paused.load(Ordering::SeqCst);
                        self.core.paused.store(next, Ordering::SeqCst);
                        self.status_paused = next;
                        self.pause_item.set_checked(next);
                        self.status_at = Instant::now() - Duration::from_secs(10);
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ui, |ui| {
            if hovered_drop {
                egui::Frame::new()
                    .fill(p.drop_tint)
                    .stroke(Stroke::new(2.0, p.accent))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("ファイル／フォルダをドロップして名前を付ける").color(p.accent).strong());
                        });
                    });
                ui.add_space(6.0);
            }

            match self.page {
                Page::Guide => self.guide_page(ui),
                Page::History => self.history_page(ui),
                Page::Search => self.search_page(ui),
                Page::Rename => {
                    if self.rename.lock().unwrap().is_empty() {
                        ui.add_space(48.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("名前を付ける画像・動画・書類・音声を選ぶか、ここにドロップしてください").color(p.weak));
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                let w = ui.available_width();
                                ui.add_space(((w - 280.0) * 0.5).max(0.0));
                                if primary_button(ui, "フォルダを整理…").clicked() {
                                    self.tidy_folder(&ctx);
                                }
                                if ui.button("ファイルを選ぶ…").clicked() {
                                    let files = pick_media_files();
                                    if !files.is_empty() {
                                        self.start_rename(&ctx, files);
                                    }
                                }
                            });
                        });
                    } else {
                        self.rename_page(ui);
                    }
                }
                Page::Settings => self.settings_page(ui),
            }
        });

        // Quick thumbnail zoom preview window
        if let Some(preview) = self.preview_path.clone() {
            let mut open = true;
            egui::Window::new("プレビュー")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(&ctx, |ui| {
                    ui.vertical_centered(|ui| {
                        let _ = thumb_clickable(ui, &mut self.thumbs, &preview, 280.0, None);
                        ui.add_space(6.0);
                        ui.label(RichText::new(crate::fsutil::name_of(&preview)).small().color(p.weak));
                    });
                });
            if !open {
                self.preview_path = None;
            }
        }
    }
}
