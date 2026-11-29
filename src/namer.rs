//! Automatic naming.
//!
//! d1 is a *decision* model (it scores options, it does not write text), so naming is:
//!   1. extract OCR lines (Vision) from the image / several video frames,
//!   2. model: score each OCR line's importance (text-only request)   ┐ run
//!      model: classify the visual category (image request)           ┘ concurrently
//!   3. build bilingual name candidates from important lines + category labels,
//!   4. model: choose the best candidate while looking at the image(s).
use crate::config::Config;
use crate::fsutil::{nfc, sanitize};
use crate::media::{self, Kind};
use crate::model::{request, ModelManager, Q};
use crate::ocr::{self, OcrLine};
use anyhow::{bail, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// (id, English label, Japanese label, description for the model)
pub const CATEGORIES: &[(&str, &str, &str, &str)] = &[
    ("screenshot", "screenshot", "スクショ", "screenshot of an app, website or desktop / アプリやWebの画面"),
    ("document", "document", "書類", "document, form, letter or printed page / 書類・文書"),
    ("receipt", "receipt", "領収書", "receipt, invoice, bill or ticket / レシート・請求書・チケット"),
    ("slide", "slide", "スライド", "presentation slide or lecture material / スライド・講義資料"),
    ("chat", "chat", "チャット", "chat or messaging conversation / チャット・メッセージ"),
    ("code", "code", "コード", "source code or terminal / ソースコード・ターミナル"),
    ("chart", "chart", "グラフ", "chart, graph, table or diagram / グラフ・表・図"),
    ("map", "map", "地図", "map or directions / 地図・経路"),
    ("portrait", "portrait", "人物", "photo of one or a few people / 人物写真"),
    ("group", "group-photo", "集合写真", "group photo of many people / 集合写真"),
    ("food", "food", "料理", "food or drink / 料理・飲み物"),
    ("landscape", "landscape", "風景", "nature, landscape, sky or sea / 自然・風景"),
    ("city", "cityscape", "街並み", "city, street, building or interior / 街・建物・室内"),
    ("animal", "animal", "動物", "pet or animal / ペット・動物"),
    ("product", "product", "商品", "product, object or item / 商品・物"),
    ("vehicle", "vehicle", "乗り物", "car, train, plane or other vehicle / 乗り物"),
    ("illustration", "illustration", "イラスト", "illustration, artwork, meme or logo / イラスト・ロゴ"),
    ("screen_recording", "screen-recording", "画面収録", "screen recording of a computer or phone / 画面収録"),
    ("game", "game", "ゲーム", "video game / ゲーム画面"),
    ("event", "event", "イベント", "event, concert, sports or party / イベント・ライブ・スポーツ"),
    ("other", "photo", "写真", "something else / その他"),
];

pub fn category_label(id: &str, ja: bool) -> String {
    CATEGORIES
        .iter()
        .find(|c| c.0 == id)
        .map(|c| if ja { c.2 } else { c.1 })
        .unwrap_or(if ja { "ファイル" } else { "file" })
        .to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NamingCtx {
    pub kind: String,
    pub ocr: Vec<String>,
    pub ocr_importance: Vec<f32>,
    pub category: String,
    pub category_p: f32,
    pub candidates: Vec<String>,
    pub candidate_p: Vec<f32>,
    pub chosen: String,
    pub model: String,
    pub model_used: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Proposal {
    pub stem: String,
    pub ext: Option<String>,
    pub kind: Kind,
    pub date: Option<String>,
    pub ocr_text: String,
    pub ctx: NamingCtx,
}

impl Proposal {
    /// Candidate file names, best first (the chosen one first).
    pub fn options(&self, max_chars: usize) -> Vec<String> {
        let mut idx: Vec<usize> = (0..self.ctx.candidates.len()).collect();
        idx.sort_by(|&a, &b| {
            let pa = self.ctx.candidate_p.get(a).copied().unwrap_or(0.0);
            let pb = self.ctx.candidate_p.get(b).copied().unwrap_or(0.0);
            pb.total_cmp(&pa)
        });
        let budget = max_chars.saturating_sub(if self.date.is_some() { 11 } else { 0 }).max(8);
        let mut out = vec![self.file_name()];
        for i in idx {
            let body = sanitize(&self.ctx.candidates[i], budget);
            if body.is_empty() {
                continue;
            }
            let stem = match &self.date {
                Some(d) if self.stem.starts_with(d.as_str()) => format!("{d}_{body}"),
                _ => body,
            };
            let name = match &self.ext {
                Some(e) => format!("{stem}.{e}"),
                None => stem,
            };
            if !out.contains(&name) {
                out.push(name);
            }
        }
        out
    }

    pub fn file_name(&self) -> String {
        match &self.ext {
            Some(e) => format!("{}.{}", self.stem, e),
            None => self.stem.clone(),
        }
    }
}

pub fn kind_of(path: &Path) -> Kind {
    let det = media::detect(path).map(|d| d.kind).unwrap_or(Kind::Other);
    if det != Kind::Other {
        return det;
    }
    match crate::fsutil::ext_of(path).map(|e| e.to_lowercase()).as_deref() {
        Some("heic" | "heif" | "avif" | "webp" | "jpg" | "jpeg" | "png") => Kind::Image,
        Some("mov" | "mp4" | "m4v") => Kind::Video,
        _ => Kind::Other,
    }
}

/// Visual inputs: JPEG paths for the model plus all OCR lines.
pub struct Visual {
    pub _dir: tempfile::TempDir,
    pub images: Vec<PathBuf>,
    pub ocr: Vec<OcrLine>,
}

pub fn visual(cfg: &Config, path: &Path, kind: Kind, thumb_max: u32, want_ocr: bool) -> Result<Visual> {
    let dir = tempfile::Builder::new().prefix("namelia").tempdir()?;
    let mut ocr_lines = Vec::new();
    let images = match kind {
        Kind::Image => {
            let th = dir.path().join("thumb.jpg");
            media::thumbnail(path, thumb_max, &th)?;
            if want_ocr {
                ocr_lines = ocr::recognize(path).or_else(|_| ocr::recognize(&th)).unwrap_or_default();
            }
            vec![th]
        }
        Kind::Video => {
            let frames = media::video_frames(path, cfg.video_frames.max(1), thumb_max, dir.path())?;
            if want_ocr {
                for f in &frames {
                    ocr_lines.extend(ocr::recognize(f).unwrap_or_default());
                }
            }
            pick_even(&frames, cfg.model.max_images.max(1))
        }
        _ => bail!("not an image or video"),
    };
    Ok(Visual { _dir: dir, images, ocr: ocr_lines })
}

pub fn pick_even<T: Clone>(v: &[T], k: usize) -> Vec<T> {
    if v.len() <= k {
        return v.to_vec();
    }
    (0..k).map(|i| v[i * v.len() / k + v.len() / (2 * k)].clone()).collect()
}

fn norm_key(s: &str) -> String {
    nfc(s).to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

const UI_WORDS: &[&str] = &[
    "file", "edit", "view", "window", "help", "go", "tools", "history", "bookmarks", "format", "insert",
    "ファイル", "編集", "表示", "ウインドウ", "ウィンドウ", "ヘルプ", "移動", "履歴", "ブックマーク", "ツール",
    "フォーマット", "挿入", "検索", "search", "ok", "cancel", "キャンセル", "閉じる", "close", "share", "共有",
    "menu", "メニュー", "設定", "settings", "戻る", "back",
];

/// Heuristic pre-filter: drop noise, rank by confidence × font size, keep `k`.
/// Returns (line, heuristic weight in 0..1) sorted best first.
pub fn select_ocr(lines: &[OcrLine], k: usize) -> Vec<(String, f32)> {
    static NOISE: OnceLock<Vec<Regex>> = OnceLock::new();
    let noise = NOISE.get_or_init(|| {
        [
            r"^\d{1,2}:\d{2}(:\d{2})?( ?[AP]M)?$",
            r"^[\d\s.,:;/%+\-()¥$€]+$",
            r"(?i)^(lte|5g|4g|wi-?fi|\d+%)$",
            r"(?i)^(tel|fax|電話|〒)[\s:：.]*[\d\-()]+",
            r"(?i)^https?://\S+$",
        ]
        .iter()
        .map(|r| Regex::new(r).unwrap())
        .collect()
    });
    let mut best: HashMap<String, (String, f32)> = HashMap::new();
    for l in lines {
        let t = clean_line(&l.text);
        let n = t.chars().count();
        if n < 2 || l.conf < 0.3 || noise.iter().any(|r| r.is_match(&t)) {
            continue;
        }
        // Menu bars / toolbars: (almost) every token is a UI word.
        let toks: Vec<String> = t.split_whitespace().map(|w| w.to_lowercase()).collect();
        let ui = toks
            .iter()
            .filter(|w| UI_WORDS.iter().any(|u| w.as_str() == *u || (w.chars().count() > 4 && UI_WORDS.iter().filter(|u| w.contains(*u)).count() >= 2)))
            .count();
        if ui * 2 >= toks.len().max(1) && (ui >= 1) {
            continue;
        }
        let letters = t.chars().filter(|c| c.is_alphabetic()).count();
        if (letters as f32) / (n as f32) < 0.4 {
            continue;
        }
        let digits = t.chars().filter(|c| c.is_ascii_digit()).count() as f32 / n as f32;
        let digit_f = if digits > 0.25 { 0.6 } else { 1.0 };
        let len_f = if (3..=40).contains(&n) { 1.0 } else { 0.6 };
        let menu_bar = if l.top < 0.04 && l.height < 0.03 { 0.5 } else { 1.0 };
        let h = l.conf * (0.5 + (l.height * 25.0).min(2.5)) * len_f * menu_bar * digit_f;
        let key = norm_key(&t);
        let e = best.entry(key).or_insert((t.clone(), 0.0));
        if h > e.1 {
            *e = (t, h);
        }
    }
    let mut v: Vec<(String, f32)> = best.into_values().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(k);
    let max = v.first().map(|x| x.1).unwrap_or(1.0).max(1e-6);
    v.into_iter().map(|(t, h)| (t, h / max)).collect()
}

fn clean_line(s: &str) -> String {
    let s = nfc(s);
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches(|c: char| {
        c.is_ascii_punctuation() || "「」『』【】（）・、。：；！？　…—–|".contains(c)
    });
    // Cap at 32 chars, cutting at a word boundary for spaced scripts.
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 32 {
        return s.to_string();
    }
    let cut: String = chars[..32].iter().collect();
    match cut.rfind(' ') {
        Some(i) if i > 12 => cut[..i].to_string(),
        _ => cut,
    }
}

pub fn ocr_join(lines: &[OcrLine], max_chars: usize) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = String::new();
    for l in lines {
        let t = l.text.trim();
        if t.is_empty() || !seen.insert(norm_key(t)) {
            continue;
        }
        if out.chars().count() + t.chars().count() > max_chars {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(t);
    }
    out
}

pub fn analyze(cfg: &Config, model: &ModelManager, path: &Path) -> Result<Proposal> {
    let kind = kind_of(path);
    if !matches!(kind, Kind::Image | Kind::Video) {
        bail!("unsupported file type: {}", path.display());
    }
    let ja = cfg.japanese();
    let vis = visual(cfg, path, kind, 768, true)?;
    let scored_lines = select_ocr(&vis.ocr, 8);
    let lines: Vec<String> = scored_lines.iter().map(|x| x.0.clone()).collect();
    let files: Vec<String> = vis.images.iter().filter_map(|p| media::data_url_jpeg(p).ok()).collect();
    let date = if cfg.date_prefix { media::capture_date(path) } else { None };
    let ext = crate::fsutil::ext_of(path).map(|e| e.to_lowercase());

    let mut ctx = NamingCtx {
        kind: kind.as_str().into(),
        ocr: lines.clone(),
        model: cfg.active_model().gguf.as_ref().map(|p| p.display().to_string()).unwrap_or(cfg.active_model().hf.clone()),
        ..Default::default()
    };

    let res = decide(cfg, model, kind, &scored_lines, &files, ja, &mut ctx);
    if let Err(e) = res {
        // Model unavailable: heuristic fallback (only when there is text to go on).
        ctx.error = Some(format!("{e:#}"));
        ctx.model_used = false;
        let Some(first) = lines.first() else {
            return Err(e.context("model unavailable and no OCR text for a fallback name"));
        };
        ctx.category = if kind == Kind::Video { "screen_recording".into() } else { "screenshot".into() };
        ctx.chosen = first.clone();
        ctx.candidates = vec![first.clone()];
    }

    let budget = cfg.name_max_chars.saturating_sub(if date.is_some() { 11 } else { 0 }).max(8);
    let body = sanitize(&ctx.chosen, budget);
    let body = if body.is_empty() { category_label(&ctx.category, ja) } else { body };
    let stem = match &date {
        Some(d) => format!("{d}_{body}"),
        None => body,
    };
    Ok(Proposal {
        stem,
        ext,
        kind,
        date,
        ocr_text: ocr_join(&vis.ocr, 4000),
        ctx,
    })
}

/// Category ids whose images are mostly text: when we have key text, the text itself names them better.
const TEXTUAL: &[&str] = &["screenshot", "document", "receipt", "slide", "chat", "code", "chart"];

/// Weight of the model vs. the heuristic prior. d1-omni-600M (untuned) ranks text lines poorly,
/// so it is a tie-breaker there; it is strong on visual categories, which are used as-is.
const W_MODEL: f32 = 0.4;
/// Same for the final candidate choice.
const W_NAME_MODEL: f32 = 0.3;

fn decide(
    cfg: &Config,
    model: &ModelManager,
    kind: Kind,
    lines: &[(String, f32)],
    files: &[String],
    ja: bool,
    ctx: &mut NamingCtx,
) -> Result<()> {
    // --- step 2: OCR importance (text) and category (vision), concurrently.
    // Lots of OCR text => the image is a screen / document: ask among text-type categories only
    // (fewer options = much better accuracy for the small model).
    let text_chars: usize = lines.iter().filter(|x| x.1 >= 0.3).map(|x| x.0.chars().count()).sum();
    let text_heavy = text_chars >= 16 && lines.len() >= 2;
    let cats: Vec<(String, Option<String>)> = CATEGORIES
        .iter()
        .filter(|c| kind == Kind::Video || c.0 != "screen_recording")
        .filter(|c| !text_heavy || TEXTUAL.contains(&c.0))
        .map(|c| (c.0.to_string(), Some(c.3.to_string())))
        .collect();
    let cat_req = request(
        serde_json::Value::Null,
        files,
        vec![(
            "category".into(),
            Q::Choice("What does this image mainly show? / この画像は主に何を写していますか？".into(), cats),
        )],
    );
    let ocr_req = (lines.len() >= 2).then(|| {
        request(
            json!("Texts found in a screenshot, photo or document. / 画像内の文字。"),
            &[],
            vec![(
                "title".into(),
                Q::Choice(
                    "Which of these texts is the title or main subject (not a detail like a date, number, price, address or UI label)? / タイトル・主題はどれですか（日付・番号・金額・住所・UI表示などの細部ではなく）？".into(),
                    lines.iter().map(|(l, _)| (l.clone(), None)).collect(),
                ),
            )],
        )
    });

    let (cat_ans, ocr_ans) = std::thread::scope(|s| {
        let h = ocr_req.as_ref().map(|r| s.spawn(move || model.systemone(cfg, r)));
        let c = with_image_fallback(cfg, model, &cat_req);
        (c, h.map(|h| h.join().unwrap()))
    });
    let cat_ans = cat_ans?;
    let (cat, cat_p, cat_probs) = cat_ans.choice("category").unwrap_or(("other".into(), 0.0, vec![]));
    ctx.category = cat.clone();
    ctx.category_p = cat_p as f32;
    ctx.model_used = true;

    // Fuse heuristic (font size, position) with the model's title probabilities.
    let mut fused: Vec<(String, f32)> = lines.to_vec();
    if let Some(a) = ocr_ans {
        let a = a?;
        if let Some((_, _, probs)) = a.choice("title") {
            let pmax = probs.first().map(|x| x.1 as f32).unwrap_or(1.0).max(1e-6);
            for (l, h) in fused.iter_mut() {
                let p = probs.iter().find(|(k, _)| k == l).map(|x| x.1 as f32).unwrap_or(0.0) / pmax;
                *h = (1.0 - W_MODEL) * *h + W_MODEL * p;
            }
        }
    }
    ctx.ocr_importance = fused.iter().map(|x| x.1).collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1));
    let key: Vec<(&str, f32)> = fused
        .iter()
        .enumerate()
        .filter(|(i, x)| x.1 >= 0.6 || (*i == 0 && x.1 >= 0.45))
        .take(2)
        .map(|(_, x)| (x.0.as_str(), x.1))
        .collect();

    // --- step 3: candidates with a prior.
    let cat_l = category_label(&cat, ja);
    let textual = TEXTUAL.contains(&cat.as_str());
    let max = cfg.name_max_chars.saturating_sub(11).max(8);
    let mut cands: Vec<(String, f32)> = Vec::new();
    let mut push = |s: String, prior: f32| {
        let s = sanitize(&s, max);
        if s.is_empty() {
            return;
        }
        if let Some(c) = cands.iter_mut().find(|c| norm_key(&c.0) == norm_key(&s)) {
            c.1 = c.1.max(prior);
        } else {
            cands.push((s, prior));
        }
    };
    let cat_conf = cat_p as f32;
    // A category prefix only helps for confident, visual categories ("料理_…", "地図_…").
    let prefix_ok = !textual && cat != "other" && cat_conf >= 0.6;
    if let Some((k1, s1)) = key.first() {
        push(k1.to_string(), *s1);
        if let Some((k2, s2)) = key.get(1) {
            push(format!("{k1} {k2}"), 0.7 * s1.min(*s2));
        }
        if prefix_ok {
            push(format!("{cat_l} {k1}"), (0.7 + 0.3 * cat_conf) * s1);
        } else {
            push(format!("{cat_l} {k1}"), 0.35 * s1);
        }
        push(cat_l.clone(), if prefix_ok { 0.5 + 0.3 * cat_conf } else { 0.2 });
    } else {
        push(cat_l.clone(), 0.6 + 0.4 * cat_conf);
        if let Some((c2, p2)) = cat_probs.get(1) {
            if *p2 > 0.2 {
                push(category_label(c2, ja), 0.3 + 0.4 * *p2 as f32);
            }
        }
    }
    // Shorter names are preferred.
    for c in cands.iter_mut() {
        if c.0.chars().count() > 28 {
            c.1 *= 0.7;
        }
    }
    cands.sort_by(|a, b| b.1.total_cmp(&a.1));
    cands.truncate(6);
    ctx.candidates = cands.iter().map(|c| c.0.clone()).collect();

    if cands.len() == 1 {
        ctx.chosen = cands[0].0.clone();
        ctx.candidate_p = vec![1.0];
        return Ok(());
    }

    // --- step 4: the model judges the candidates looking at the image(s); fused with the prior.
    let mut state = format!("Category / 種類: {cat_l}\n");
    if !key.is_empty() {
        state.push_str(&format!(
            "Key text / 主要な文字: {}\n",
            key.iter().map(|k| k.0).collect::<Vec<_>>().join(" | ")
        ));
    }
    let req = request(
        json!(state),
        files,
        vec![(
            "name".into(),
            Q::Choice(
                "Which is the best, most specific filename for this file? / このファイルに最も適した具体的なファイル名はどれですか？".into(),
                cands.iter().map(|c| (c.0.clone(), None)).collect(),
            ),
        )],
    );
    let probs = with_image_fallback(cfg, model, &req)?
        .choice("name")
        .map(|x| x.2)
        .unwrap_or_default();
    let pmax = probs.first().map(|x| x.1 as f32).unwrap_or(1.0).max(1e-6);
    let pmax_prior = cands.iter().map(|c| c.1).fold(1e-6, f32::max);
    let finals: Vec<f32> = cands
        .iter()
        .map(|(c, prior)| {
            let p = probs.iter().find(|(k, _)| k == c).map(|x| x.1 as f32).unwrap_or(0.0) / pmax;
            (1.0 - W_NAME_MODEL) * prior / pmax_prior + W_NAME_MODEL * p
        })
        .collect();
    let best = finals
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|x| x.0)
        .unwrap_or(0);
    ctx.candidate_p = finals;
    ctx.chosen = cands[best].0.clone();
    Ok(())
}

/// If a multi-image request is rejected (model image limit), retry with the first image only.
pub fn with_image_fallback(
    cfg: &Config,
    model: &ModelManager,
    req: &serde_json::Value,
) -> Result<crate::model::Answers> {
    match model.systemone(cfg, req) {
        Ok(a) => Ok(a),
        Err(e) => {
            let n = req.get("files").and_then(|f| f.as_array()).map(|a| a.len()).unwrap_or(0);
            if n > 1 {
                let mut r = req.clone();
                r["files"] = json!([req["files"][0].clone()]);
                model.systemone(cfg, &r)
            } else {
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn l(t: &str, h: f32) -> OcrLine {
        OcrLine { text: t.into(), conf: 0.9, height: h, top: 0.5 }
    }
    #[test]
    fn select() {
        let v = select_ocr(
            &[l("12:34", 0.05), l("ご請求書", 0.08), l("ファイル", 0.02), l("Amazon.co.jp 注文番号", 0.03), l("ご請求書", 0.02), l("100%", 0.02)],
            5,
        );
        let t: Vec<&str> = v.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(t[0], "ご請求書");
        assert!(t.contains(&"Amazon.co.jp 注文番号"));
        assert!(!t.iter().any(|x| *x == "12:34" || *x == "ファイル" || *x == "100%"));
        let m = select_ocr(&[l("ファイル 編集 表示 ウインドウ ヘルプ", 0.02), l("会議メモ", 0.06)], 5);
        assert_eq!(m.len(), 1);
    }
    #[test]
    fn even() {
        assert_eq!(pick_even(&[0, 1, 2, 3, 4, 5, 6, 7], 4), vec![1, 3, 5, 7]);
        assert_eq!(pick_even(&[0, 1], 4), vec![0, 1]);
    }
}
