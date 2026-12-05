//! File search combines literal matches and a local text index, with d1 for ambiguous results.
use crate::config::Config;
use crate::db::{Db, FileRow};
use crate::fsutil::nfc;
use crate::media::{self, Kind};
use crate::model::{request, ModelManager, Q};
use crate::namer;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use unicode_normalization::UnicodeNormalization;

mod extra;
mod appearance;
mod continuation;
mod personal;
mod scheduler;

pub(crate) use continuation::{VisualCursor, VisualPlan, VisualSearches};
use continuation::VisualJudge;

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub path: String,
    pub score: f32,
    pub model: f32,
    pub lexical: f32,
    pub kind: String,
    pub date: Option<String>,
    pub weak: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum SearchMedia {
    Image,
    Video,
    Document,
    Audio,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchUpdate {
    pub hits: Vec<Hit>,
    pub stage: String,
    pub done: usize,
    pub total: usize,
}

struct ProgressEmitter<F> {
    cb: F,
    last_emit: Option<Instant>,
    interval: Duration,
    folder_hits: Vec<Hit>,
    limit: usize,
    folder_intent: bool,
}

impl<F: FnMut(SearchUpdate)> ProgressEmitter<F> {
    fn new(cb: F) -> Self {
        Self {
            cb,
            last_emit: None,
            interval: Duration::from_secs(1),
            folder_hits: Vec::new(),
            limit: 0,
            folder_intent: false,
        }
    }

    fn with_folders(mut self, folder_hits: Vec<Hit>, limit: usize, folder_intent: bool) -> Self {
        self.folder_hits = folder_hits;
        self.limit = limit;
        self.folder_intent = folder_intent;
        self
    }

    fn is_due(&self) -> bool {
        self.last_emit.is_none_or(|t| t.elapsed() >= self.interval)
    }

    fn emit(&mut self, mut update: SearchUpdate, force: bool) {
        if force || self.is_due() {
            if !self.folder_hits.is_empty() && self.limit > 0 {
                update.hits = merge_folder_hits(update.hits, self.folder_hits.clone(), self.limit, self.folder_intent);
            }
            (self.cb)(update);
            self.last_emit = Some(Instant::now());
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct SearchScope {
    pub folder: Option<PathBuf>,
    pub media: Option<SearchMedia>,
    #[serde(default)]
    pub include_folders: bool,
    #[serde(default)]
    pub include_files: bool,
    #[serde(default)]
    pub include_other_extensions: bool,
}

#[cfg(any(feature = "gui", test))]
pub(crate) fn suggested_search_expansion(query: &str, media: Option<SearchMedia>) -> (bool, bool) {
    extra::expansion_intent(query, media.is_some())
}

#[cfg(any(feature = "gui", test))]
pub(crate) fn configured_other_extensions_apply(query: &str, media: Option<SearchMedia>, include_files: bool) -> bool {
    let normalized = match_text(query);
    let text_target = text_query(&normalized);
    let subject = if text_target.is_none() { folder_query_subject(&normalized) } else { None };
    default_extras_allowed(media, include_files, text_target, kind_hint(subject.unwrap_or(query)))
}

fn default_extras_allowed(media: Option<SearchMedia>, include_files: bool, text_target: Option<(&str, Option<Kind>)>, hint: Option<Kind>) -> bool {
    include_files || (media.is_none() && text_target.map_or(hint, |(_, kind)| kind).is_none())
}

fn norm(s: &str) -> String {
    nfc(s).to_lowercase()
}

fn sorted_bigrams(s: &str) -> Vec<(char, char)> {
    let mut out = Vec::new();
    let mut prev = None;
    for c in s.chars().filter(|c| c.is_alphanumeric()) {
        if let Some(p) = prev {
            out.push((p, c));
        }
        prev = Some(c);
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn is_hiragana(c: char) -> bool {
    ('\u{3041}'..='\u{309f}').contains(&c)
}

/// Query terms: split on spaces/punctuation and on hiragana runs (particles such as の・を・で),
/// so 「スターバックスのレシート」 -> [スターバックス, レシート]. All-hiragana queries are kept whole.
pub fn terms(q: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in q.split(|c: char| c.is_whitespace() || "、。,.!?！？・/".contains(c)) {
        if w.is_empty() {
            continue;
        }
        if w.chars().all(is_hiragana) || (w.chars().count() == 2 && w.chars().all(char::is_alphanumeric)) {
            out.push(w.to_string());
            continue;
        }
        let mut cur = String::new();
        for c in w.chars() {
            if is_hiragana(c) {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out.retain(|t| t.chars().count() >= 2);
    out
}

/// Precomputed query features so searching across thousands of rows allocates nothing per file.
pub struct LexicalQuery {
    terms: Vec<String>,
    bigrams: Vec<(char, char)>,
}

impl LexicalQuery {
    pub fn new(query: &str) -> Self {
        let q = norm(query);
        let terms = if q.chars().count() == 1 && q.starts_with(|c: char| !c.is_ascii() && c.is_alphanumeric()) {
            vec![q.clone()]
        } else {
            terms(&q)
        };
        Self {
            terms,
            bigrams: sorted_bigrams(&q),
        }
    }

    /// 0..1 lexical relevance (term hits + character-bigram overlap).
    pub fn score(&self, text: &str) -> f32 {
        let t = norm(text);
        self.score_norm(&t, "")
    }

    /// 0..1 lexical relevance on already-normalized (`norm`) metadata and OCR strings.
    pub fn score_norm(&self, meta: &str, ocr: &str) -> f32 {
        let term_hit = if self.terms.is_empty() {
            0.0
        } else {
            self.terms
                .iter()
                .filter(|w| meta.contains(w.as_str()) || (!ocr.is_empty() && ocr.contains(w.as_str())))
                .count() as f32
                / self.terms.len() as f32
        };
        if self.bigrams.is_empty() {
            return term_hit;
        }
        let n_bigrams = self.bigrams.len();
        let mut matched = 0usize;
        if n_bigrams <= 64 {
            let mut seen_bits = 0u64;
            let mut prev = None;
            for c in meta.chars().chain(ocr.chars()).filter(|c| c.is_alphanumeric()) {
                if let Some(p) = prev {
                    if let Ok(idx) = self.bigrams.binary_search(&(p, c)) {
                        let bit = 1u64 << idx;
                        if seen_bits & bit == 0 {
                            seen_bits |= bit;
                            matched += 1;
                        }
                    }
                }
                prev = Some(c);
            }
        } else {
            let mut seen = vec![false; n_bigrams];
            let mut prev = None;
            for c in meta.chars().chain(ocr.chars()).filter(|c| c.is_alphanumeric()) {
                if let Some(p) = prev {
                    if let Ok(idx) = self.bigrams.binary_search(&(p, c)) {
                        if !seen[idx] {
                            seen[idx] = true;
                            matched += 1;
                        }
                    }
                }
                prev = Some(c);
            }
        }
        let bg = matched as f32 / n_bigrams as f32;
        0.6 * term_hit + 0.4 * bg
    }
}

/// 0..1 lexical relevance (term hits + character-bigram overlap).
pub fn lexical(query: &str, text: &str) -> f32 {
    LexicalQuery::new(query).score(text)
}

/// Very small intent hints so "動画" / "video" / "スクショ" restrict the kind.
fn kind_hint(q: &str) -> Option<Kind> {
    let q = norm(q);
    if ["pdf", "書類", "資料", "文書", "ドキュメント", "document", "スプレッドシート", "word", "excel", "powerpoint"].iter().any(|k| q.contains(k)) {
        Some(Kind::Document)
    } else if ["音声", "音源", "録音", "ボイスメモ", "音楽", "audio", "recording", "voice memo", "podcast"].iter().any(|k| q.contains(k)) {
        Some(Kind::Audio)
    } else if ["動画", "ビデオ", "video", "movie", "録画", "画面収録", "clip"].iter().any(|k| q.contains(k)) {
        Some(Kind::Video)
    } else if ["写真", "画像", "スクショ", "スクリーンショット", "photo", "picture", "image", "screenshot"]
        .iter()
        .any(|k| q.contains(k))
    {
        Some(Kind::Image)
    } else {
        None
    }
}

fn text_query(query: &str) -> Option<(&str, Option<Kind>)> {
    let phrase = query.strip_prefix("ocr:").or_else(|| query.strip_prefix("text:"))
        .map(|phrase| (phrase, ""))
        .or_else(|| {
            ["と書いて", "と書かれ", "って書いて", "って書かれ", "と表示され",
                "と表示して", "と読め", "という文字", "というテキスト", "が書いて", "が書かれ",
                "が表示され"]
                .iter().find_map(|marker| query.split_once(marker))
        })
        .or_else(|| {
            ["containing the text ", "with the words ", "that says "]
                .iter().find_map(|marker| query.split_once(marker).map(|(scope, phrase)| (phrase, scope)))
        })?;
    let target = phrase.0.trim_matches(|c: char| c.is_whitespace() || r#"「」『』“”"'"#.contains(c));
    (!target.is_empty()).then(|| (target, kind_hint(phrase.1)))
}

fn visual_kind(kind: Kind) -> bool {
    matches!(kind, Kind::Image | Kind::Video)
}

fn visual_subject(query: &str) -> Option<&str> {
    ["の写真", "の画像", "の動画", "のビデオ"]
        .iter().find_map(|suffix| query.strip_suffix(suffix))
        .or_else(|| ["a photo of ", "photo of ", "a picture of ", "picture of ", "image of ", "video of "]
            .iter().find_map(|prefix| query.strip_prefix(prefix)))
        .filter(|subject| !subject.trim().is_empty())
}

/// Strip container suffixes such as `〜のファイル`, `〜のフォルダ`, `〜フォルダ`, `〜 folder`
/// so queries like `英語リスニングのファイル` don't literally match files named `ファイル…` and automatically surface folders.
fn folder_query_subject(query: &str) -> Option<&str> {
    const SUFFIXES: &[&str] = &[
        "のフォルダー",
        "のフォルダ",
        "のファイル",
        "のディレクトリ",
        " フォルダー",
        " フォルダ",
        " ファイル",
        " ディレクトリ",
        "フォルダー",
        "フォルダ",
        "ディレクトリ",
        " folders",
        " folder",
        " directories",
        " directory",
        " files",
    ];
    for suffix in SUFFIXES {
        if let Some(stem) = query.strip_suffix(suffix) {
            let trimmed = stem.trim().trim_end_matches('の').trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn meaningful_ancestors<'a>(
    path: &'a Path,
    scope_raw: Option<&Path>,
    scope_canon: Option<&Path>,
    watch_roots: &[PathBuf],
) -> Vec<&'a Path> {
    const SKIP_DIRS: &[&str] = &[
        "var", "private", "tmp", "folders", "T", "Users", "home",
        "Desktop", "Downloads", "Documents", "Pictures", "Movies", "Music",
    ];
    let mut out = Vec::new();
    for anc in path.ancestors().skip(1).take(5) {
        if anc.parent().is_none() || scope_raw == Some(anc) || scope_canon == Some(anc) {
            break;
        }
        if watch_roots.iter().any(|r| r.as_path() == anc) {
            break;
        }
        let Some(name) = anc.file_name().and_then(|n| n.to_str()) else { break };
        if name.starts_with('.') || SKIP_DIRS.contains(&name) {
            continue;
        }
        if !watch_roots.is_empty() && !watch_roots.iter().any(|r| anc.starts_with(r) && anc != r.as_path()) {
            continue;
        }
        out.push(anc);
    }
    out
}

fn watch_root_paths(cfg: &Config) -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(cfg.watch_dirs.len() * 2);
    for dir in &cfg.watch_dirs {
        if !roots.contains(dir) {
            roots.push(dir.clone());
        }
        if let Ok(c) = crate::fsutil::canon(dir) {
            if !roots.contains(&c) {
                roots.push(c);
            }
        }
    }
    roots
}

fn folder_hits(
    entries: &[&Arc<IndexedRow>],
    file_hits: &[Hit],
    effective_norm: &str,
    exact_min_ok: bool,
    lex_query: &LexicalQuery,
    scope_raw: Option<&Path>,
    scope_canon: Option<&Path>,
    watch_roots: &[PathBuf],
    allow_cluster_fallback: bool,
) -> Vec<Hit> {
    let mut dirs: HashMap<&Path, (usize, f32)> = HashMap::new();
    for entry in entries {
        for anc in meaningful_ancestors(&entry.path, scope_raw, scope_canon, watch_roots) {
            dirs.entry(anc).or_insert((0, 0.0));
        }
    }
    for hit in file_hits {
        if hit.kind == "folder" {
            continue;
        }
        for anc in meaningful_ancestors(Path::new(&hit.path), scope_raw, scope_canon, watch_roots) {
            if let Some(stats) = dirs.get_mut(anc) {
                stats.0 += 1;
                if hit.score > stats.1 {
                    stats.1 = hit.score;
                }
            }
        }
    }

    let mut out = Vec::new();
    for (dir, (hit_count, best_child_score)) in dirs {
        let Some(fname) = dir.file_name().and_then(|n| n.to_str()) else { continue };
        let norm_fname = match_text(fname);
        let lex = lex_query.score(fname);
        let score = if !effective_norm.is_empty() && norm_fname == effective_norm {
            Some(0.97)
        } else if exact_min_ok && contains_phrase(&norm_fname, effective_norm) {
            Some(0.90)
        } else if lex >= 0.55 {
            Some(0.72 + 0.20 * lex)
        } else if allow_cluster_fallback && hit_count >= 2 {
            Some((best_child_score + 0.04).min(0.94))
        } else {
            None
        };
        let Some(score) = score else { continue };
        if !dir.is_dir() {
            continue;
        }
        out.push(Hit {
            path: dir.display().to_string(),
            score,
            model: 0.0,
            lexical: lex,
            kind: "folder".into(),
            date: None,
            weak: false,
            snippet: None,
        });
    }
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.len().cmp(&b.path.len()))
            .then_with(|| a.path.cmp(&b.path))
    });
    out.truncate(5);
    out
}

fn merge_folder_hits(mut file_hits: Vec<Hit>, folders: Vec<Hit>, limit: usize, folder_intent: bool) -> Vec<Hit> {
    if folders.is_empty() || limit == 0 {
        return file_hits;
    }
    file_hits.retain(|h| h.kind != "folder");
    let mut combined = folders;
    combined.extend(file_hits);
    combined.sort_by(|a, b| {
        b.score.total_cmp(&a.score).then_with(|| {
            if folder_intent {
                (b.kind == "folder").cmp(&(a.kind == "folder"))
            } else {
                CmpOrdering::Equal
            }
        })
    });
    combined.truncate(limit);
    combined
}

fn parse_naming_meta(row: &FileRow) -> (Option<String>, Option<String>, String) {
    let Some(ctx) = row.naming_ctx.as_deref()
        .and_then(|raw| serde_json::from_str::<namer::NamingCtx>(raw).ok())
    else {
        return (None, None, String::new());
    };
    let key_ocr = ctx.ocr.join("\n");
    if ctx.blank || ctx.title_error.is_some() {
        return (None, None, key_ocr);
    }
    let chosen = ctx.chosen.trim();
    let has_meaningful_title = !chosen.is_empty()
        && (ctx.generated_title
            || (ctx.category == "product_intro"
                && ctx.version >= 4
                && chosen != namer::category_label("product_intro", ctx.japanese))
            || (ctx.category == "chat"
                && ctx.version >= 2
                && chosen != namer::category_label("chat", ctx.japanese))
            || (ctx.kind == "audio"
                && ctx.error.is_none()
                && chosen != namer::category_label("other", ctx.japanese))
            || (ctx.kind == "document"
                && ctx.error.is_none()
                && chosen != namer::category_label("document", ctx.japanese)));
    let title = has_meaningful_title.then(|| chosen.to_string());
    let category_tag = if title.as_deref().is_some_and(|t| {
        ctx.category == "product_intro" && ctx.version >= 4 && !t.contains(&namer::category_label("product_intro", ctx.japanese))
    }) {
        Some(namer::category_label("product_intro", ctx.japanese))
    } else {
        None
    };
    (title, category_tag, key_ocr)
}

struct IndexedRow {
    id: i64,
    btime: i64,
    path: PathBuf,
    kind: Kind,
    capture_date: Option<String>,
    ocr_text: Option<String>,
    title: Option<String>,
    key_ocr: String,
    generic_name: bool,
    lex_meta: String,
    lex_ocr: String,
    match_name: String,
    match_stem: String,
    match_original: String,
    match_title: String,
    match_ocr: String,
}

impl IndexedRow {
    fn from_row(row: FileRow) -> Option<Self> {
        let kind = match row.kind.as_deref() {
            Some("image") => Kind::Image,
            Some("video") => Kind::Video,
            Some("document") => Kind::Document,
            Some("audio") => Kind::Audio,
            Some(_) => Kind::Other,
            None => kind_from_ext(&row.path).unwrap_or_else(|| namer::kind_of(&row.path)),
        };
        let (title, category_tag, key_ocr) = parse_naming_meta(&row);
        let search_title = match (&title, &category_tag) {
            (Some(t), Some(tag)) => format!("{t} {tag}"),
            (Some(t), None) => t.clone(),
            _ => String::new(),
        };
        let stem = display_stem_path(&row.path);
        let orig_stem = Path::new(&row.original_name)
            .file_stem()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let generic_name = crate::fsutil::is_generic_name(&stem)
            && (orig_stem.is_empty() || crate::fsutil::is_generic_name(&orig_stem));
        let name = row.path.file_name().unwrap_or_default().to_string_lossy();
        let lex_meta = norm(&format!("{name}\n{}\n{search_title}\n", row.original_name));
        let ocr = row.ocr_text.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(&key_ocr);
        let lex_ocr = norm(ocr);
        let match_name = match_text(&name);
        let match_stem = match_text(&stem);
        let match_original = match_text(&row.original_name);
        let match_title = match_text(&search_title);
        let match_ocr = ocr.lines().map(match_text).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n");
        Some(Self {
            id: row.id,
            btime: row.btime,
            path: row.path,
            kind,
            capture_date: row.capture_date,
            ocr_text: row.ocr_text,
            title,
            key_ocr,
            generic_name,
            lex_meta,
            lex_ocr,
            match_name,
            match_stem,
            match_original,
            match_title,
            match_ocr,
        })
    }

    pub(super) fn sort_timestamp(&self) -> i64 {
        if self.btime > 0 {
            return self.btime;
        }
        self.capture_date
            .as_deref()
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map(|dt| dt.and_utc().timestamp())
            .unwrap_or(0)
    }
}

fn visual_content_ocr(entry: &IndexedRow) -> bool {
    entry.generic_name
        && (entry.kind == Kind::Video || (entry.kind == Kind::Image && entry.title.is_none()))
        && (!entry.key_ocr.is_empty() || entry.ocr_text.as_deref().is_some_and(|o| !o.trim().is_empty()))
}

fn has_semantic_text(cfg: &Config, entry: &IndexedRow) -> bool {
    !entry.generic_name
        || entry.title.is_some()
        || (cfg.store_ocr_text
            && (!visual_kind(entry.kind) || visual_content_ocr(entry))
            && (!entry.key_ocr.is_empty() || entry.ocr_text.as_deref().is_some_and(|o| !o.trim().is_empty())))
}

#[derive(Clone)]
struct Cand {
    entry: Arc<IndexedRow>,
    lex: f32,
    exact: u8,
    similarity: Option<f32>,
    score: f32,
    model: Option<f32>,
    visual: bool,
    live: Option<bool>,
}

impl Cand {
    fn is_live(&mut self) -> bool {
        *self.live.get_or_insert_with(|| self.entry.path.is_file())
    }

    fn hit(self, score: f32, weak: bool) -> Hit {
        Hit {
            path: self.entry.path.display().to_string(),
            score,
            model: self.model.unwrap_or_default(),
            lexical: self.lex,
            kind: self.entry.kind.as_str().into(),
            date: self.entry.capture_date.clone(),
            weak,
            snippet: None,
        }
    }
}

fn display_stem_path(path: &Path) -> String {
    let stem = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // Drop the "YYYY-MM-DD_" prefix; it carries no meaning for the model.
    let re_date = stem.get(..11).is_some_and(|p| {
        let bytes = p.as_bytes();
        bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => *b == b'_',
            _ => b.is_ascii_digit(),
        })
    });
    if re_date { stem[11..].to_string() } else { stem }
}

pub fn search(
    cfg: &Config,
    model: &ModelManager,
    semantic: &Arc<SemanticIndex>,
    db: &Mutex<Db>,
    rows: Vec<FileRow>,
    query: &str,
    limit: usize,
    scope: &SearchScope,
) -> Result<Vec<Hit>> {
    search_streaming(cfg, model, semantic, db, rows, query, limit, scope, &AtomicBool::new(false), |_| {})
}

pub fn search_cached(
    cfg: &Config,
    model: &ModelManager,
    semantic: &Arc<SemanticIndex>,
    db: &Mutex<Db>,
    query: &str,
    limit: usize,
    scope: &SearchScope,
) -> Result<Vec<Hit>> {
    search_cached_streaming(cfg, model, semantic, db, query, limit, scope, &AtomicBool::new(false), None, |_| {})
}

pub(crate) fn search_cached_streaming<F: FnMut(SearchUpdate)>(
    cfg: &Config,
    model: &ModelManager,
    semantic: &Arc<SemanticIndex>,
    db: &Mutex<Db>,
    query: &str,
    limit: usize,
    scope: &SearchScope,
    cancel: &AtomicBool,
    plan: Option<&mut Option<VisualPlan>>,
    on_update: F,
) -> Result<Vec<Hit>> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(vec![]);
    }
    let corpus = semantic.load_corpus(db)?;
    search_corpus_streaming(cfg, model, semantic, db, &corpus, query, limit, scope, cancel, plan, on_update)
}

fn prune_dead_head(cands: &mut Vec<Cand>, need: usize) {
    let mut live_found = 0usize;
    let mut dead = Vec::new();
    for (i, c) in cands.iter_mut().enumerate() {
        if c.is_live() {
            live_found += 1;
            if live_found >= need {
                break;
            }
        } else {
            dead.push(i);
        }
    }
    if dead.is_empty() {
        return;
    }
    let mut idx = 0usize;
    let mut dead_pos = 0usize;
    cands.retain(|_| {
        let drop_it = dead.get(dead_pos) == Some(&idx);
        if drop_it {
            dead_pos += 1;
        }
        idx += 1;
        !drop_it
    });
}

pub(crate) fn kind_from_ext(path: &Path) -> Option<Kind> {
    if crate::document::is_protected(path) {
        return Some(Kind::Other);
    }
    match crate::document::ext_lower(path).as_deref() {
        Some(e) if crate::document::DOCUMENT_EXTS.contains(&e) => Some(Kind::Document),
        Some(e) if crate::document::AUDIO_EXTS.contains(&e) => Some(Kind::Audio),
        Some("jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "avif" | "bmp" | "tif" | "tiff" | "ico" | "jxl") => Some(Kind::Image),
        Some("mov" | "mp4" | "m4v" | "mkv" | "avi" | "webm" | "wmv" | "flv" | "mpeg" | "mpg" | "3gp" | "ts" | "mts" | "m2ts") => Some(Kind::Video),
        Some(_) => Some(Kind::Other),
        None => None,
    }
}

pub fn search_streaming<F: FnMut(SearchUpdate)>(
    cfg: &Config,
    model: &ModelManager,
    semantic: &Arc<SemanticIndex>,
    db: &Mutex<Db>,
    rows: Vec<FileRow>,
    query: &str,
    limit: usize,
    scope: &SearchScope,
    cancel: &AtomicBool,
    on_update: F,
) -> Result<Vec<Hit>> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(vec![]);
    }
    let corpus: Vec<Arc<IndexedRow>> = rows.into_iter().filter_map(IndexedRow::from_row).map(Arc::new).collect();
    search_corpus_streaming(cfg, model, semantic, db, &corpus, query, limit, scope, cancel, None, on_update)
}

fn search_corpus_streaming<F: FnMut(SearchUpdate)>(
    cfg: &Config,
    model: &ModelManager,
    semantic: &Arc<SemanticIndex>,
    db: &Mutex<Db>,
    corpus: &[Arc<IndexedRow>],
    query: &str,
    limit: usize,
    scope: &SearchScope,
    cancel: &AtomicBool,
    plan: Option<&mut Option<VisualPlan>>,
    on_update: F,
) -> Result<Vec<Hit>> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(vec![]);
    }
    let raw_folder = scope.folder.as_deref();
    let folder = raw_folder.map(crate::fsutil::canon).transpose()?;
    if folder.as_ref().is_some_and(|path| !path.is_dir()) {
        anyhow::bail!("search scope must be a folder");
    }
    let scope_kind = match scope.media {
        Some(SearchMedia::Image) => Some(Kind::Image),
        Some(SearchMedia::Video) => Some(Kind::Video),
        Some(SearchMedia::Document) => Some(Kind::Document),
        Some(SearchMedia::Audio) => Some(Kind::Audio),
        None => None,
    };
    let normalized = match_text(query);
    let text_target = text_query(&normalized);
    let folder_subject = if text_target.is_none() { folder_query_subject(&normalized) } else { None };
    let folder_intent = folder_subject.is_some();
    let include_folders = scope.include_folders || folder_intent;
    let effective_norm = folder_subject.unwrap_or(&normalized);
    let effective_query = folder_subject.unwrap_or(query);
    let hint = kind_hint(effective_query);
    let hybrid = cfg.search_semantic;
    let exact_min_ok = !effective_norm.is_empty()
        && effective_norm.chars().count() >= if effective_norm.is_ascii() { 3 } else { 2 };
    let filter_kind = (!scope.include_files).then(|| scope_kind.or(match text_target {
        Some((_, kind)) => kind,
        None if !hybrid || hint.is_some_and(visual_kind) => hint,
        None => None,
    })).flatten();
    let include_extras = scope.include_other_extensions
        || (cfg.search_other_extensions && default_extras_allowed(scope.media, scope.include_files, text_target, hint));
    let codes = if hybrid && text_target.is_none() { reference_codes(effective_norm) } else { Vec::new() };
    let subject = hint.filter(|kind| visual_kind(*kind)).and_then(|_| visual_subject(effective_norm));
    let lex_query = LexicalQuery::new(text_target.map(|(phrase, _)| phrase).or(subject).unwrap_or(effective_query));
    let watch_roots = watch_root_paths(cfg);
    let mut parent_canon_cache: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    let in_scope: Vec<&Arc<IndexedRow>> = corpus
        .iter()
        .filter(|entry| if entry.kind == Kind::Other { include_extras } else { filter_kind.is_none_or(|h| h == entry.kind) })
        .filter(|entry| match &folder {
            Some(folder) => {
                if entry.path.starts_with(folder) || raw_folder.is_some_and(|rf| entry.path.starts_with(rf)) {
                    true
                } else if let Some(parent) = entry.path.parent() {
                    let canon_parent = parent_canon_cache
                        .entry(parent.to_path_buf())
                        .or_insert_with(|| crate::fsutil::canon(parent).ok());
                    canon_parent.as_ref().is_some_and(|p| p.starts_with(folder))
                } else {
                    false
                }
            }
            None => true,
        })
        .collect();
    let (in_scope, extra_entries): (Vec<_>, Vec<_>) = in_scope.into_iter()
        .partition(|entry| entry.kind != Kind::Other);
    let initial_folders = if include_folders && text_target.is_none() {
        folder_hits(
            &in_scope,
            &[],
            effective_norm,
            exact_min_ok,
            &lex_query,
            raw_folder,
            folder.as_deref(),
            &watch_roots,
            false,
        )
    } else {
        Vec::new()
    };
    let allow_folder_boost = text_target.is_none() && subject.is_none() && codes.is_empty();
    let mut cands: Vec<Cand> = in_scope
        .iter()
        .filter_map(|entry| {
            let mut cand = candidate_from_entry(
                cfg,
                Arc::clone(entry),
                &lex_query,
                effective_norm,
                exact_min_ok,
                &codes,
                text_target.is_some(),
                subject.is_none(),
            )?;
            if allow_folder_boost {
                let folder_lex = meaningful_ancestors(&entry.path, raw_folder, folder.as_deref(), &watch_roots)
                    .into_iter()
                    .filter_map(|anc| anc.file_name().and_then(|n| n.to_str()))
                    .map(|name| lex_query.score(name))
                    .fold(0.0f32, f32::max);
                if folder_lex >= 0.60 {
                    cand.lex = cand.lex.max(folder_lex * 0.85);
                    cand.score = cand.lex;
                }
            }
            Some(cand)
        })
        .collect();
    if limit == 0 || cancel.load(Ordering::Relaxed) || (cands.is_empty() && initial_folders.is_empty() && extra_entries.is_empty()) {
        return Ok(vec![]);
    }
    // Index likely matches first; ties use the same recency as the legacy path.
    cands.sort_by(|a, b| b.exact.cmp(&a.exact).then(b.lex.total_cmp(&a.lex)).then(b.entry.id.cmp(&a.entry.id)));
    let folders_first = folder_intent && !scope.include_files;
    let mut emitter = ProgressEmitter::new(on_update).with_folders(initial_folders, limit, folders_first);
    let had_candidates = !cands.is_empty();
    // Folders where this person's searches usually end get more of the visual search's first looks.
    let evidence = if had_candidates && cfg.search_use_images {
        personal::folder_evidence(cfg, &db.lock().unwrap(), effective_query, &cands)
    } else {
        HashMap::new()
    };
    let appearance_query = if cfg.search_use_images && text_target.is_none() && filter_kind.is_none_or(visual_kind) {
        appearance::Appearance::from_query(effective_norm)
    } else {
        None
    };
    let file_hits = if !had_candidates {
        vec![]
    } else if let Some(appearance) = appearance_query {
        let budget = cfg.search_rerank_top.clamp(10, 200);
        let scheduler = Mutex::new(scheduler::VisualScheduler::new(&cands, budget / 3).with_folder_evidence(&evidence));
        scheduler.lock().unwrap().begin_batch(budget);
        let hits = appearance.search(cfg, model, &cands, &scheduler, budget, limit, cancel, &mut emitter);
        if let Some(plan) = plan.filter(|_| !cancel.load(Ordering::Relaxed)) {
            *plan = VisualPlan::from_scheduler(cands, scheduler.into_inner().unwrap(), VisualJudge::Appearance(appearance));
        }
        hits
    } else if let Some((phrase, _)) = text_target {
        search_written_text(cfg, cands, phrase, limit, cancel, &mut emitter)
    } else if hybrid {
        hybrid_search(cfg, model, semantic, db, cands, effective_query, limit, hint, subject.is_some(), cancel, plan, &evidence, &mut emitter)
    } else {
        let cap = cfg.search_rerank_top.max(limit);
        prune_dead_head(&mut cands, cap);
        if let Some(plan) = plan.filter(|_| cfg.search_use_images && subject.is_some() && cands.len() > cap) {
            *plan = VisualPlan::capture(&cands[cap..], &[], VisualJudge::General {
                query: effective_query.to_owned(), accept: visual_accept(cfg, effective_query),
            }, &evidence);
        }
        cands.truncate(cap);
        if cands.is_empty() {
            vec![]
        } else {
            legacy_rerank(cfg, model, &cands, effective_query, limit, cancel, &mut emitter)?
        }
    };
    let file_hits = if extra_entries.is_empty() || cancel.load(Ordering::Relaxed) {
        file_hits
    } else {
        let extra_query = extra::ExtraQuery::new(text_target.map_or(query, |(phrase, _)| phrase));
        let mut started = false;
        let extra_hits = extra_query.search(extra_entries.into_iter().map(Arc::as_ref), &file_hits, limit, cancel, |hits, done, total| {
            if !started || emitter.is_due() {
                emitter.emit(SearchUpdate {
                    hits: extra::merge(file_hits.clone(), hits, limit),
                    stage: "追加ファイルを検索中…".into(),
                    done,
                    total,
                }, !started);
                started = true;
            }
        });
        extra::merge(file_hits, &extra_hits, limit)
    };
    if !had_candidates {
        return Ok(merge_folder_hits(file_hits, emitter.folder_hits, limit, folders_first));
    }
    if include_folders && text_target.is_none() && !cancel.load(Ordering::Relaxed) {
        let folders = folder_hits(
            &in_scope,
            &file_hits,
            effective_norm,
            exact_min_ok,
            &lex_query,
            raw_folder,
            folder.as_deref(),
            &watch_roots,
            scope.include_folders,
        );
        return Ok(merge_folder_hits(file_hits, folders, limit, folders_first));
    }
    Ok(file_hits)
}

fn exact_match_entry(query: &str, exact_min_ok: bool, entry: &IndexedRow, use_ocr: bool) -> u8 {
    if query.is_empty() {
        return 0;
    }
    if query == entry.match_name
        || query == entry.match_stem
        || query == entry.match_original
        || (!entry.match_title.is_empty() && query == entry.match_title)
    {
        2
    } else if exact_min_ok
        && (contains_phrase(&entry.match_name, query)
            || contains_phrase(&entry.match_original, query)
            || (!entry.match_title.is_empty() && contains_phrase(&entry.match_title, query))
            || (use_ocr && entry.match_ocr.lines().any(|line| contains_phrase(line, query))))
    {
        1
    } else {
        0
    }
}

fn candidate_from_entry(
    cfg: &Config,
    entry: Arc<IndexedRow>,
    lex_query: &LexicalQuery,
    query: &str,
    exact_min_ok: bool,
    codes: &[&str],
    written_text: bool,
    allow_video_ocr: bool,
) -> Option<Cand> {
    let visual = visual_kind(entry.kind) && codes.is_empty();
    let use_ocr = cfg.store_ocr_text && !written_text && (!visual || (allow_video_ocr && visual_content_ocr(&entry)));
    if !codes.is_empty() {
        let all_present = codes.iter().all(|code| {
            contains_phrase(&entry.match_name, code)
                || contains_phrase(&entry.match_original, code)
                || contains_phrase(&entry.match_title, code)
                || (use_ocr && entry.match_ocr.lines().any(|line| contains_phrase(line, code)))
        });
        if !all_present {
            return None;
        }
    }
    let lex = lex_query.score_norm(&entry.lex_meta, if use_ocr { &entry.lex_ocr } else { "" });
    let exact = if cfg.search_semantic && !written_text {
        exact_match_entry(query, exact_min_ok, &entry, use_ocr).max(u8::from(!codes.is_empty()))
    } else {
        0
    };
    Some(Cand { entry, lex, exact, similarity: None, score: lex, model: None, visual, live: None })
}

fn search_written_text<F: FnMut(SearchUpdate)>(
    cfg: &Config,
    cands: Vec<Cand>,
    phrase: &str,
    limit: usize,
    cancel: &AtomicBool,
    emitter: &mut ProgressEmitter<F>,
) -> Vec<Hit> {
    let mut matches = Vec::new();
    let mut unchecked = Vec::new();
    for mut cand in cands {
        if cancel.load(Ordering::Relaxed) {
            return matches;
        }
        if cfg.store_ocr_text && cand.entry.match_ocr.lines().any(|line| contains_phrase(line, phrase)) && cand.is_live() {
            matches.push(cand.hit(0.95, false));
        } else if (!cfg.store_ocr_text || cand.entry.ocr_text.as_ref().is_none_or(|text| text.trim().is_empty()))
            && unchecked.len() < 5 && cand.is_live() {
            unchecked.push(cand);
        }
        if matches.len() == limit {
            break;
        }
    }
    if matches.is_empty() && !unchecked.is_empty() && !cancel.load(Ordering::Relaxed) {
        let total = unchecked.len();
        emitter.emit(SearchUpdate { hits: matches.clone(), stage: format!("文字を読み取り中… (0/{total})"), done: 0, total }, true);
        let mut scan = cfg.clone();
        scan.video_frames = 2;
        scan.model.max_images = 2;
        for (i, cand) in unchecked.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if let Ok(visual) = namer::visual(&scan, &cand.entry.path, cand.entry.kind, 448, true) {
                if visual.ocr.iter().any(|line| contains_phrase(&match_text(&line.text), phrase)) {
                    matches.push(cand.hit(0.95, false));
                    if matches.len() == limit {
                        break;
                    }
                    emitter.emit(
                        SearchUpdate { hits: matches.clone(), stage: format!("文字を読み取り中… ({}/{total})", i + 1), done: i + 1, total },
                        false,
                    );
                    continue;
                }
            }
            if emitter.is_due() {
                emitter.emit(
                    SearchUpdate { hits: matches.clone(), stage: format!("文字を読み取り中… ({}/{total})", i + 1), done: i + 1, total },
                    false,
                );
            }
        }
    }
    matches
}

fn build_legacy_hits(
    cands: &[Cand],
    list_scores: &[f32],
    lmax: f32,
    point: &[Option<f32>],
    limit: usize,
    judged_only: bool,
) -> Vec<Hit> {
    let mut hits: Vec<Hit> = cands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            if judged_only && point[i].is_none() && c.lex < 0.6 {
                return None;
            }
            let point_score = point[i].unwrap_or_default();
            let m = if c.visual { point_score } else { 0.5 * list_scores[i] / lmax + 0.5 * point_score };
            let relevant = if c.visual { m >= 0.72 || c.lex >= 0.75 } else { m >= 0.3 || c.lex >= 0.6 };
            let score = 0.65 * m + 0.35 * c.lex;
            relevant.then(|| Hit {
                path: c.entry.path.display().to_string(),
                score,
                model: m,
                lexical: c.lex,
                kind: c.entry.kind.as_str().into(),
                date: c.entry.capture_date.clone(),
                weak: score < 0.50,
                snippet: None,
            })
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(limit);
    hits
}

fn legacy_rerank<F: FnMut(SearchUpdate)>(
    cfg: &Config,
    model: &ModelManager,
    cands: &[Cand],
    query: &str,
    limit: usize,
    cancel: &AtomicBool,
    emitter: &mut ProgressEmitter<F>,
) -> Result<Vec<Hit>> {
    emitter.emit(SearchUpdate { hits: vec![], stage: "AIで候補を絞り込み中…".into(), done: 0, total: cands.len() }, true);
    // (1) listwise: one choice question over all candidates, forward + reversed order
    //     (cancels the small model's position bias). Chunks of 40 options.
    let list_scores = std::thread::scope(|s| -> Result<Vec<f32>> {
        let fwd = s.spawn(|| listwise(cfg, model, cands, query, false, cancel));
        let rev = listwise(cfg, model, cands, query, true, cancel)?;
        let fwd = fwd.join().unwrap()?;
        Ok(fwd.iter().zip(rev.iter()).map(|(a, b)| (a + b) / 2.0).collect())
    })?;
    let lmax = list_scores.iter().cloned().fold(1e-6, f32::max);
    if cancel.load(Ordering::Relaxed) {
        return Ok(build_legacy_hits(cands, &list_scores, lmax, &vec![None; cands.len()], limit, true));
    }

    // (2) pointwise yes/no per file (looks at a fresh thumbnail when enabled), in parallel.
    let mut point = vec![None; cands.len()];
    let total = cands.len();
    let next = AtomicUsize::new(0);
    let workers = (cfg.model.parallel.max(1) as usize).min(total.max(1));
    let mut first_err: Option<anyhow::Error> = None;
    let mut done = 0usize;
    std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..workers {
            let tx = tx.clone();
            let next = &next;
            s.spawn(move || loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(c) = cands.get(i) else { break };
                let res = judge(cfg, model, c, query, cancel);
                let _ = tx.send((i, res));
            });
        }
        drop(tx);
        for (i, res) in rx {
            match res {
                Ok(m) => point[i] = m,
                Err(e) if first_err.is_none() => first_err = Some(e),
                Err(_) => {}
            }
            done += 1;
            if !cancel.load(Ordering::Relaxed) && emitter.is_due() && done < total {
                let hits = build_legacy_hits(cands, &list_scores, lmax, &point, limit, true);
                emitter.emit(SearchUpdate { hits, stage: format!("AIで確認中… ({done}/{total})"), done, total }, false);
            }
        }
    });
    if !cancel.load(Ordering::Relaxed) {
        if let Some(e) = first_err {
            if point.iter().all(Option::is_none) {
                return Err(e);
            }
        }
    }
    Ok(build_legacy_hits(cands, &list_scores, lmax, &point, limit, false))
}


// Compact dates and separators in filenames without turning part numbers into substring matches.
fn match_text(text: &str) -> String {
    normalize_match_text(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_match_text(text: &str) -> String {
    text.nfkc().flat_map(char::to_lowercase)
        .map(|c| match c {
            '_' => ' ',
            '‐' | '‑' | '–' | '−' => '-',
            _ => c,
        }).collect()
}

fn contains_phrase(text: &str, query: &str) -> bool {
    phrase_index(text, query, true, true).is_some()
}

fn phrase_index(text: &str, query: &str, left_end: bool, right_end: bool) -> Option<usize> {
    if query.is_empty() {
        return None;
    }
    let left_ascii = query.starts_with(|c: char| c.is_ascii_alphanumeric());
    let right_ascii = query.ends_with(|c: char| c.is_ascii_alphanumeric());
    text.match_indices(query).find_map(|(i, matched)| {
        let end = i + matched.len();
        let left = if i == 0 { left_end } else { !text[..i].ends_with(|c: char| c.is_ascii_alphanumeric()) };
        let right = if end == text.len() { right_end } else { !text[end..].starts_with(|c: char| c.is_ascii_alphanumeric()) };
        ((!left_ascii || left) && (!right_ascii || right)).then_some(i)
    })
}

fn reference_codes(query: &str) -> Vec<&str> {
    static CODE: OnceLock<regex::Regex> = OnceLock::new();
    CODE.get_or_init(|| regex::Regex::new(r"[a-z]{2,8}-[0-9]{3,}[a-z]?").unwrap())
        .find_iter(query)
        .filter(|m| !query[..m.start()].ends_with(|c: char| c.is_ascii_alphanumeric())
            && !query[m.end()..].starts_with(|c: char| c.is_ascii_alphanumeric()))
        .map(|m| m.as_str()).collect()
}

const INDEX_BATCH: usize = 16;
const FIRST_SEARCH_DOCUMENTS: usize = 96;

#[derive(Clone)]
struct Document {
    id: i64,
    key: [u8; 32],
    text: String,
}

struct CachedCorpus {
    stamp: (u64, i64),
    rows: Arc<Vec<Arc<IndexedRow>>>,
}

/// SQLite retains the original vectors. Quantization applies only to the in-memory search cache.
const EMBEDDING_DIM: usize = 384;
const VECTOR_BLOCK: usize = 16;

struct CachedVector {
    values: [i8; EMBEDDING_DIM],
    scales: [f32; EMBEDDING_DIM / VECTOR_BLOCK],
}

impl CachedVector {
    fn new(vector: &[f32]) -> Option<Box<Self>> {
        let vector: &[f32; EMBEDDING_DIM] = vector.try_into().ok()?;
        if vector.iter().any(|value| !value.is_finite()) {
            return None;
        }
        let mut result = Box::new(Self {
            values: [0; EMBEDDING_DIM],
            scales: [0.0; EMBEDDING_DIM / VECTOR_BLOCK],
        });
        for ((source, values), scale) in vector.chunks_exact(VECTOR_BLOCK)
            .zip(result.values.chunks_exact_mut(VECTOR_BLOCK)).zip(&mut result.scales)
        {
            let peak = source.iter().map(|value| value.abs()).fold(0.0, f32::max);
            if peak > 0.0 {
                *scale = peak / 127.0;
                for (value, source) in values.iter_mut().zip(source) {
                    *value = ((source / peak) * 127.0).round() as i8;
                }
            }
        }
        Some(result)
    }

    fn dot(&self, query: &[f32]) -> f32 {
        query.chunks(VECTOR_BLOCK).zip(self.values.chunks_exact(VECTOR_BLOCK))
            .zip(&self.scales)
            .map(|((query, values), scale)| {
                query.iter().zip(values).map(|(query, value)| query * f32::from(*value))
                    .sum::<f32>() * scale
            }).sum()
    }
}

pub struct SemanticIndex {
    model: ModelManager,
    cache: RwLock<Option<HashMap<i64, ([u8; 32], Box<CachedVector>)>>>,
    corpus: Mutex<Option<CachedCorpus>>,
    backfill_running: AtomicBool,
    model_generation: AtomicUsize,
    stopping: AtomicBool,
    last_failure: Mutex<Option<Instant>>,
}

impl SemanticIndex {
    pub fn new() -> Self {
        Self {
            model: ModelManager::for_embeddings(),
            cache: RwLock::new(None),
            corpus: Mutex::new(None),
            backfill_running: AtomicBool::new(false),
            model_generation: AtomicUsize::new(0),
            stopping: AtomicBool::new(false),
            last_failure: Mutex::new(None),
        }
    }

    fn load_corpus(&self, db: &Mutex<Db>) -> Result<Arc<Vec<Arc<IndexedRow>>>> {
        // Serialize publishers so a slow rebuild cannot replace a newer snapshot.
        let mut cache = self.corpus.lock().unwrap();
        let db_guard = db.lock().unwrap();
        let stamp = db_guard.files_stamp()?;
        if let Some(cached) = cache.as_ref() {
            if cached.stamp == stamp {
                return Ok(Arc::clone(&cached.rows));
            }
            if cached.stamp.1 == stamp.1 {
                if let Some(ids) = db_guard.changed_file_ids(cached.stamp.0) {
                    let changed = ids.into_iter().map(|id| Ok((id, db_guard.by_id(id)?)))
                        .collect::<Result<Vec<_>>>()?;
                    if db_guard.files_stamp()? == stamp {
                        drop(db_guard);
                        let mut rows = cached.rows.as_ref().clone();
                        for (id, raw) in changed {
                            let row = raw.and_then(IndexedRow::from_row).map(Arc::new);
                            match (rows.binary_search_by_key(&id, |entry| entry.id), row) {
                                (Ok(i), Some(row)) => rows[i] = row,
                                (Ok(i), None) => { rows.remove(i); }
                                (Err(i), Some(row)) => rows.insert(i, row),
                                (Err(_), None) => {}
                            }
                        }
                        let rows = Arc::new(rows);
                        *cache = Some(CachedCorpus { stamp, rows: Arc::clone(&rows) });
                        return Ok(rows);
                    }
                }
            }
        }

        let stamp = db_guard.files_stamp()?;
        let raw_rows = db_guard.all_files()?;
        drop(db_guard);
        let rows = Arc::new(raw_rows.into_iter().filter_map(IndexedRow::from_row).map(Arc::new).collect());
        *cache = Some(CachedCorpus { stamp, rows: Arc::clone(&rows) });
        Ok(rows)
    }

    fn ensure_cache(&self, db: &Mutex<Db>) -> Result<()> {
        if self.cache.read().unwrap().is_some() {
            return Ok(());
        }
        let mut vectors = HashMap::new();
        db.lock().unwrap().visit_search_vectors(|id, key, vector| {
            if let Some(vector) = CachedVector::new(&vector) {
                vectors.insert(id, (key, vector));
            }
        })?;
        let mut guard = self.cache.write().unwrap();
        if guard.is_none() {
            *guard = Some(vectors);
        }
        Ok(())
    }

    pub fn reap_idle(&self, cfg: &Config) {
        self.model.reap_idle(cfg);
    }

    pub fn is_loaded(&self) -> bool {
        self.model.is_loaded()
    }

    pub fn is_loading(&self) -> bool {
        self.model.is_loading()
    }

    pub fn reload_model(&self) {
        self.model_generation.fetch_add(1, Ordering::AcqRel);
        self.model.shutdown();
        *self.last_failure.lock().unwrap() = None;
    }

    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
        self.model.close();
    }

    fn embed(&self, cfg: &Config, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if self.stopping.load(Ordering::Relaxed) {
            anyhow::bail!("search engine is stopping");
        }
        self.model.embeddings(cfg, texts)
    }

    fn batch(&self, cfg: &Config, docs: &[Document]) -> Result<Vec<(i64, [u8; 32], Vec<f32>)>> {
        let texts: Vec<_> = docs.iter().map(|d| d.text.clone()).collect();
        let vectors = self.embed(cfg, &texts)?;
        Ok(docs.iter().zip(vectors).map(|(doc, v)| (doc.id, doc.key, v)).collect())
    }

    fn backfill(self: &Arc<Self>, cfg: &Config, pending: Vec<Document>, generation: usize) {
        if pending.is_empty() || self.backfill_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let index = self.clone();
        let cfg = cfg.clone();
        let started = std::thread::Builder::new().name("search-index".into()).spawn(move || {
            let result = (|| -> Result<()> {
                let mut db = Db::open(&crate::config::db_path())?;
                for docs in pending.chunks(INDEX_BATCH) {
                    if index.stopping.load(Ordering::Acquire) || index.model_generation.load(Ordering::Acquire) != generation {
                        break;
                    }
                    let updates = index.batch(&cfg, docs)?;
                    if index.model_generation.load(Ordering::Acquire) != generation {
                        break;
                    }
                    db.save_search_vectors(&updates)?;
                    if let Some(map) = index.cache.write().unwrap().as_mut() {
                        for (id, key, vector) in updates {
                            if let Some(vector) = CachedVector::new(&vector) {
                                map.insert(id, (key, vector));
                            }
                        }
                    }
                }
                Ok(())
            })();
            if let Err(error) = result {
                eprintln!("Search indexing paused: {error:#}");
            }
            index.backfill_running.store(false, Ordering::Release);
        });
        if let Err(error) = started {
            self.backfill_running.store(false, Ordering::Release);
            eprintln!("Could not start search indexing: {error}");
        }
    }

    fn score(
        self: &Arc<Self>,
        cfg: &Config,
        db: &Mutex<Db>,
        cands: &mut [Cand],
        query: &str,
        cancel: &AtomicBool,
        mut on_batch: impl FnMut(&[Cand], usize, usize),
    ) -> Result<usize> {
        let generation = self.model_generation.load(Ordering::Acquire);
        if self.last_failure.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            anyhow::bail!("embedding server is retrying after a recent failure");
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(0);
        }
        self.ensure_cache(db)?;
        let mut query_text = format!("query: {}", query.chars().take(240).collect::<String>());
        if query_text.trim_end() == "query:" {
            query_text.push_str(" file");
        }
        query_text.truncate(query_text.floor_char_boundary(480));
        if cancel.load(Ordering::Relaxed) {
            return Ok(0);
        }
        let query_vector = match self.embed(cfg, &[query_text]) {
            Ok(mut rows) => rows.remove(0),
            Err(error) => {
                let mut last_failure = self.last_failure.lock().unwrap();
                if self.model_generation.load(Ordering::Acquire) == generation {
                    *last_failure = Some(Instant::now());
                }
                return Err(error);
            }
        };

        let model_key = embedding_key(cfg);
        let prefetch_budget = if self.backfill_running.load(Ordering::Acquire) {
            0
        } else {
            FIRST_SEARCH_DOCUMENTS
        };
        let mut keys: Vec<Option<[u8; 32]>> = Vec::with_capacity(cands.len());
        let mut unindexed = Vec::new();
        {
            let guard = self.cache.read().unwrap();
            let vectors = guard.as_ref().unwrap();
            for (idx, cand) in cands.iter().enumerate() {
                if !has_semantic_text(cfg, &cand.entry) {
                    keys.push(None);
                    continue;
                }
                let text = passage(cfg, cand);
                let key = *blake3::Hasher::new().update(&model_key).update(text.as_bytes()).finalize().as_bytes();
                keys.push(Some(key));
                if !vectors.get(&cand.entry.id).is_some_and(|(existing, _)| *existing == key) {
                    unindexed.push((idx, Document { id: cand.entry.id, key, text }));
                }
            }
        }
        if unindexed.len() > prefetch_budget {
            let hotness = db.lock().unwrap().folder_hotness().unwrap_or_default();
            unindexed = prioritize_unindexed(unindexed, cands, &hotness);
        }
        let mut pending = Vec::with_capacity(unindexed.len().min(prefetch_budget));
        let mut deferred = Vec::new();
        for (idx, doc) in unindexed {
            if pending.len() < prefetch_budget {
                if cands[idx].is_live() {
                    pending.push(doc);
                }
            } else {
                deferred.push(doc);
            }
        }
        let mut indexed = 0;
        let prefetch = pending.len();
        for docs in pending.chunks(INDEX_BATCH) {
            if cancel.load(Ordering::Relaxed) || self.model_generation.load(Ordering::Acquire) != generation {
                break;
            }
            let updates = self.batch(cfg, docs)?;
            if self.model_generation.load(Ordering::Acquire) != generation {
                break;
            }
            db.lock().unwrap().save_search_vectors(&updates)?;
            indexed += updates.len();
            {
                let mut guard = self.cache.write().unwrap();
                if let Some(vectors) = guard.as_mut() {
                    for (id, key, vector) in updates {
                        if let Some(vector) = CachedVector::new(&vector) {
                            vectors.insert(id, (key, vector));
                        }
                    }
                }
            }
            if !cancel.load(Ordering::Relaxed) {
                let guard = self.cache.read().unwrap();
                apply_similarities(cands, &keys, guard.as_ref().unwrap(), &query_vector);
                drop(guard);
                on_batch(cands, indexed, prefetch);
            }
        }
        if !cancel.load(Ordering::Relaxed) && self.model_generation.load(Ordering::Acquire) == generation {
            self.backfill(cfg, deferred, generation);
        }

        let guard = self.cache.read().unwrap();
        apply_similarities(cands, &keys, guard.as_ref().unwrap(), &query_vector);
        Ok(indexed)
    }
}

fn apply_similarities(
    cands: &mut [Cand],
    keys: &[Option<[u8; 32]>],
    vectors: &HashMap<i64, ([u8; 32], Box<CachedVector>)>,
    query_vector: &[f32],
) {
    for (cand, key) in cands.iter_mut().zip(keys) {
        if cand.similarity.is_none() {
            if let Some(key) = key {
                if let Some((_, vector)) = vectors.get(&cand.entry.id).filter(|(k, _)| k == key) {
                    cand.similarity = Some(vector.dot(query_vector));
                }
            }
        }
    }
}

struct FolderSlot {
    score: f64,
    top_id: i64,
    folder_idx: usize,
}

impl PartialEq for FolderSlot {
    fn eq(&self, other: &Self) -> bool {
        self.folder_idx == other.folder_idx && self.top_id == other.top_id && self.score.total_cmp(&other.score) == CmpOrdering::Equal
    }
}

impl Eq for FolderSlot {}

impl PartialOrd for FolderSlot {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for FolderSlot {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.score
            .total_cmp(&other.score)
            .then_with(|| self.top_id.cmp(&other.top_id))
            .then_with(|| other.folder_idx.cmp(&self.folder_idx))
    }
}

/// Keep strong lexical matches first, and interleave unindexed ties across folders weighted by
/// recent activity (`folder_hotness`) and sub-linear folder size so bulk imports don't starve active/small folders.
fn prioritize_unindexed(
    items: Vec<(usize, Document)>,
    cands: &[Cand],
    hotness: &HashMap<PathBuf, f64>,
) -> Vec<(usize, Document)> {
    let mut priority = Vec::new();
    let mut tail = Vec::new();
    for item in items {
        let c = &cands[item.0];
        if c.exact > 0 || c.lex >= 0.25 {
            priority.push(item);
        } else {
            tail.push(item);
        }
    }
    if tail.len() <= 1 {
        priority.extend(tail);
        return priority;
    }

    let mut folder_ids: HashMap<PathBuf, usize> = HashMap::new();
    let mut buckets: Vec<(PathBuf, Vec<(usize, Document)>)> = Vec::new();
    for item in tail {
        let dir = cands[item.0].entry.path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        let fidx = match folder_ids.get(&dir) {
            Some(&idx) => idx,
            None => {
                let idx = buckets.len();
                folder_ids.insert(dir.clone(), idx);
                buckets.push((dir, Vec::new()));
                idx
            }
        };
        buckets[fidx].1.push(item);
    }

    let weights: Vec<f64> = buckets
        .iter()
        .map(|(dir, bucket)| {
            let h = hotness.get(dir).copied().unwrap_or(0.0);
            (1.0 + 6.0 * h) * ((bucket.len() as f64) + 2.0).log2() / 4.0
        })
        .collect();
    let mut cursors = vec![0usize; buckets.len()];
    let mut heap = BinaryHeap::with_capacity(buckets.len());
    for (folder_idx, (_, bucket)) in buckets.iter().enumerate() {
        heap.push(FolderSlot {
            score: weights[folder_idx],
            top_id: bucket[0].1.id,
            folder_idx,
        });
    }

    priority.reserve(buckets.iter().map(|(_, b)| b.len()).sum());
    let mut bucket_iters: Vec<std::vec::IntoIter<(usize, Document)>> =
        buckets.into_iter().map(|(_, b)| b.into_iter()).collect();
    while let Some(FolderSlot { folder_idx, .. }) = heap.pop() {
        if let Some(item) = bucket_iters[folder_idx].next() {
            priority.push(item);
            cursors[folder_idx] += 1;
            if let Some((_, next_doc)) = bucket_iters[folder_idx].as_slice().first() {
                heap.push(FolderSlot {
                    score: weights[folder_idx] / (cursors[folder_idx] as f64 + 1.0),
                    top_id: next_doc.id,
                    folder_idx,
                });
            }
        }
    }
    priority
}

fn embedding_key(cfg: &Config) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"namelia-e5-passage-1\0");
    hash.update(crate::model::SEARCH_EMBEDDING_URL.as_bytes());
    if let Some(p) = &cfg.search_embedding_gguf {
        hash.update(p.to_string_lossy().as_bytes());
        if let Ok(file) = p.metadata() {
            hash.update(&file.len().to_le_bytes());
            if let Ok(time) = file.modified().and_then(|t| t.duration_since(std::time::UNIX_EPOCH)
                .map_err(std::io::Error::other))
            {
                hash.update(&time.as_nanos().to_le_bytes());
            }
        }
    }
    *hash.finalize().as_bytes()
}

fn passage(cfg: &Config, cand: &Cand) -> String {
    let mut text = String::from("passage:");
    let body_start = text.len();
    let name = &cand.entry.match_stem;
    let original = &cand.entry.match_original;
    if !cand.entry.generic_name {
        text.push(' ');
        text.push_str(name);
    }
    if cand.entry.title.is_some() && !cand.entry.match_title.is_empty() && !name.contains(&cand.entry.match_title) {
        text.push(' ');
        text.extend(cand.entry.match_title.chars().take(100));
    }
    if !cand.entry.generic_name && !original.is_empty() && !original.contains(name) {
        text.push(' ');
        text.extend(original.chars().take(60));
    }
    if cfg.store_ocr_text && !visual_kind(cand.entry.kind) {
        let compact = cand.entry.ocr_text.as_deref().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
        if !compact.is_empty() {
            text.push(' ');
            text.extend(compact.chars().take(200));
        }
    } else if cfg.store_ocr_text && visual_content_ocr(&cand.entry) {
        let src = if !cand.entry.key_ocr.is_empty() {
            cand.entry.key_ocr.as_str()
        } else {
            cand.entry.ocr_text.as_deref().unwrap_or("")
        };
        let compact = src.split_whitespace().collect::<Vec<_>>().join(" ");
        if !compact.is_empty() {
            text.push(' ');
            text.extend(compact.chars().take(240));
        }
    }
    if text.len() == body_start {
        text.push(' ');
        text.push_str(name);
    }
    text.truncate(text.floor_char_boundary(480));
    text
}

fn sort_ranked(cands: &mut [Cand]) {
    cands.sort_by(|a, b| b.exact.cmp(&a.exact).then(b.score.total_cmp(&a.score)).then(b.entry.id.cmp(&a.entry.id)));
}

fn trace_search(backend: &str, indexed: usize, d1_checks: usize, n: usize) {
    if std::env::var_os("NAMELIA_SEARCH_TRACE").is_some() {
        eprintln!("search backend={backend} indexed={indexed} d1_checks={d1_checks} candidates={n}");
    }
}

fn score_hybrid_cands(cands: &mut [Cand], hint: Option<Kind>) {
    for cand in cands {
        let semantic = cand.similarity.map_or(0.0, |cosine| ((cosine - 0.70) / 0.28).clamp(0.0, 1.0));
        cand.score = 0.72 * semantic + 0.28 * cand.lex;
        if hint == Some(cand.entry.kind) {
            cand.score = (cand.score + 0.045).min(1.0);
        }
    }
}

fn apply_d1_score(cand: &mut Cand, model: Option<f32>, visual_weight: f32) {
    if let Some(m) = model {
        cand.model = Some(m);
        let weight = if cand.visual { visual_weight } else { 0.25 };
        cand.score = (1.0 - weight) * cand.score + weight * m;
    }
}

fn hybrid_search<F: FnMut(SearchUpdate)>(
    cfg: &Config,
    d1: &ModelManager,
    semantic: &Arc<SemanticIndex>,
    db: &Mutex<Db>,
    mut cands: Vec<Cand>,
    query: &str,
    limit: usize,
    hint: Option<Kind>,
    visual_subject: bool,
    cancel: &AtomicBool,
    plan: Option<&mut Option<VisualPlan>>,
    evidence: &HashMap<PathBuf, f32>,
    emitter: &mut ProgressEmitter<F>,
) -> Vec<Hit> {
    let require_visual = cfg.search_use_images && visual_subject;
    let visual_accept = require_visual.then(|| visual_accept(cfg, query));
    let visual_weight = visual_d1_weight(cfg, query);
    let make_plan = |slot: &mut Option<VisualPlan>, cands: &[Cand], checked: &[usize]| {
        if let Some(accept) = visual_accept.filter(|_| !cancel.load(Ordering::Relaxed)) {
            *slot = VisualPlan::capture(cands, checked, VisualJudge::General { query: query.to_owned(), accept }, evidence);
        }
    };
    prune_dead_head(&mut cands, 2);
    if cands.is_empty() {
        return vec![];
    }
    let count = cands.len();
    let exact = cands[0].exact;
    let unique_exact_name = exact == 2 && cands.get(1).is_none_or(|c| c.exact < 2);
    if unique_exact_name || (count == 1 && exact > 0) {
        trace_search("exact", 0, 0, count);
        if let Some(plan) = plan {
            make_plan(plan, &cands, &[]);
        }
        return hybrid_hits_at(cands, limit, hint, visual_accept);
    }

    let preview: Vec<Hit> = cands.iter_mut()
        .filter_map(|c| ((c.exact > 0 || c.lex >= 0.55) && c.is_live()).then_some(c))
        .take(limit)
        .map(|c| {
            let score = if c.exact > 0 {
                0.88 + c.exact as f32 * 0.045 + c.score.clamp(0.0, 1.0) * 0.02
            } else {
                c.lex
            };
            c.clone().hit(score, false)
        })
        .collect();
    emitter.emit(SearchUpdate { hits: preview, stage: "意味検索で照合中…".into(), done: 0, total: count }, true);

    let (backend, indexed) = match semantic.score(cfg, db, &mut cands, query, cancel, |cur, done, total| {
        if cancel.load(Ordering::Relaxed) || !emitter.is_due() {
            return;
        }
        let mut snap: Vec<Cand> = cur.iter()
            .filter(|c| c.exact > 0 || c.lex >= 0.55 || c.similarity.is_some_and(|s| s >= 0.80))
            .cloned()
            .collect();
        score_hybrid_cands(&mut snap, hint);
        sort_ranked(&mut snap);
        let hits = hybrid_hits_at(snap, limit, hint, visual_accept);
        emitter.emit(SearchUpdate { hits, stage: format!("検索インデックスを作成中… ({done}/{total})"), done, total }, false);
    }) {
        Ok(count) => ("hybrid", count),
        Err(error) => {
            if std::env::var_os("NAMELIA_SEARCH_TRACE").is_some() {
                eprintln!("Semantic search unavailable: {error:#}");
            }
            ("fallback", 0)
        }
    };

    score_hybrid_cands(&mut cands, hint);
    sort_ranked(&mut cands);
    if cancel.load(Ordering::Relaxed) {
        return hybrid_hits_at(cands, limit, hint, visual_accept);
    }
    prune_dead_head(&mut cands, 5);
    if cands.is_empty() {
        return vec![];
    }

    let first = &cands[0];
    let separation = first.score - cands.get(1).map_or(0.0, |c| c.score);
    let unique_phrase = first.exact > cands.get(1).map_or(0, |c| c.exact);
    let semantic_confident = first.similarity.unwrap_or(0.0) >= 0.83 && separation >= 0.08
        && (!first.visual || first.lex >= 0.75);
    let mut checks: Vec<usize> = Vec::new();
    let mut visual_scheduler: Option<scheduler::VisualScheduler> = None;
    let d1_checks = if unique_phrase || semantic_confident {
        0
    } else if require_visual && cands.iter().any(|cand| cand.visual) {
        // Unnamed photos can lack any searchable text. Use the configured visual budget with
        // adaptive folder/time-cluster feedback instead of locking a static batch order up front.
        let budget = cfg.search_rerank_top.clamp(10, 200);
        let mut scheduler = scheduler::VisualScheduler::new(&cands, budget / 3).with_folder_evidence(evidence);
        let d1_checks = budget.min(scheduler.remaining());
        scheduler.begin_batch(d1_checks);
        visual_scheduler = Some(scheduler);
        d1_checks
    } else {
        checks = (0..cands.len().min(5)).collect();
        checks.len()
    };

    if let Some(sched) = visual_scheduler.take().filter(|_| d1_checks > 0) {
        let preview_len = cands.len().min(limit.max(d1_checks) + 16);
        let snap = cands[..preview_len].to_vec();
        let pre_hits = hybrid_hits_at(snap, limit, hint, visual_accept);
        emitter.emit(SearchUpdate { hits: pre_hits, stage: format!("AIで候補を確認中… (0/{d1_checks})"), done: 0, total: d1_checks }, true);

        let sched = Mutex::new(sched);
        let mut checked_results: Vec<(usize, Option<f32>)> = Vec::with_capacity(d1_checks);
        let workers = (cfg.model.parallel.max(1) as usize).min(d1_checks);
        let mut done = 0usize;
        std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel();
            let cands = &cands;
            let sched = &sched;
            for _ in 0..workers {
                let tx = tx.clone();
                s.spawn(move || loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let Some(idx) = sched.lock().unwrap().next_candidate() else { break };
                    let score = judge(cfg, d1, &cands[idx], query, cancel).ok().flatten().map(|v| v.clamp(0.0, 1.0));
                    let is_hit = score.is_some_and(|m| visual_accept.is_none_or(|bar| m >= bar));
                    sched.lock().unwrap().record_outcome(idx, is_hit);
                    if tx.send((idx, score)).is_err() {
                        break;
                    }
                });
            }
            drop(tx);
            for (idx, score) in rx {
                checked_results.push((idx, score));
                done += 1;
                if !cancel.load(Ordering::Relaxed) && emitter.is_due() && done < d1_checks {
                    let mut snap = cands[..preview_len].to_vec();
                    for &(cidx, model) in &checked_results {
                        if cidx < preview_len {
                            apply_d1_score(&mut snap[cidx], model, visual_weight);
                        } else if model.is_some() {
                            let mut cand = cands[cidx].clone();
                            apply_d1_score(&mut cand, model, visual_weight);
                            snap.push(cand);
                        }
                    }
                    sort_ranked(&mut snap);
                    let hits = hybrid_hits_at(snap, limit, hint, visual_accept);
                    emitter.emit(SearchUpdate { hits, stage: format!("AIで候補を確認中… ({done}/{d1_checks})"), done, total: d1_checks }, false);
                }
            }
        });
        for (idx, model) in checked_results {
            checks.push(idx);
            apply_d1_score(&mut cands[idx], model, visual_weight);
        }
        visual_scheduler = Some(sched.into_inner().unwrap());
    } else if d1_checks > 0 {
        let preview_len = cands.len().min(limit.max(d1_checks) + 16);
        let snap = cands[..preview_len].to_vec();
        let pre_hits = hybrid_hits_at(snap, limit, hint, visual_accept);
        emitter.emit(SearchUpdate { hits: pre_hits, stage: format!("AIで候補を確認中… (0/{d1_checks})"), done: 0, total: d1_checks }, true);

        let mut models = vec![None; d1_checks];
        let next = AtomicUsize::new(0);
        let workers = (cfg.model.parallel.max(1) as usize).min(d1_checks);
        let mut done = 0usize;
        std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel();
            let cands = &cands;
            let checks = &checks;
            for _ in 0..workers {
                let tx = tx.clone();
                let next = &next;
                s.spawn(move || loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let slot = next.fetch_add(1, Ordering::SeqCst);
                    let Some(&idx) = checks.get(slot) else { break };
                    let score = judge(cfg, d1, &cands[idx], query, cancel).ok().flatten().map(|v| v.clamp(0.0, 1.0));
                    if tx.send((slot, score)).is_err() {
                        break;
                    }
                });
            }
            drop(tx);
            for (slot, score) in rx {
                models[slot] = score;
                done += 1;
                if !cancel.load(Ordering::Relaxed) && emitter.is_due() && done < d1_checks {
                    let mut snap = cands[..preview_len].to_vec();
                    for (&idx, &model) in checks.iter().zip(&models) {
                        if idx < preview_len {
                            apply_d1_score(&mut snap[idx], model, visual_weight);
                        } else if model.is_some() {
                            let mut cand = cands[idx].clone();
                            apply_d1_score(&mut cand, model, visual_weight);
                            snap.push(cand);
                        }
                    }
                    sort_ranked(&mut snap);
                    let hits = hybrid_hits_at(snap, limit, hint, visual_accept);
                    emitter.emit(SearchUpdate { hits, stage: format!("AIで候補を確認中… ({done}/{d1_checks})"), done, total: d1_checks }, false);
                }
            }
        });
        for (&idx, model) in checks.iter().zip(models) {
            apply_d1_score(&mut cands[idx], model, visual_weight);
        }
    }

    if let Some(plan) = plan {
        if let Some(sched) = visual_scheduler {
            if let Some(accept) = visual_accept.filter(|_| !cancel.load(Ordering::Relaxed)) {
                *plan = VisualPlan::from_scheduler(cands.clone(), sched, VisualJudge::General { query: query.to_owned(), accept });
            }
        } else {
            make_plan(plan, &cands, &checks);
        }
    }
    sort_ranked(&mut cands);
    trace_search(backend, indexed, d1_checks, count);
    hybrid_hits_at(cands, limit, hint, visual_accept)
}

const VISUAL_D1_ACCEPT: f32 = 0.93;
/// Namelia's Japanese visual adapter ranks Japanese image questions far better than base d1, but answers
/// them less emphatically, so its matches need a lower bar. With the adapter one question is enough (a second,
/// statement-form check did not help on held-out dev images). Chosen on those dev images, not the benchmark.
const VISUAL_D1_ACCEPT_ADAPTED: f32 = 0.48;

/// True when a Japanese visual query is judged by d1 with Namelia's Japanese visual adapter.
fn adapted_japanese_visual(cfg: &Config, query: &str) -> bool {
    match_text(query).chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}')) && cfg.decision_adapter().is_some()
}

/// d1 score a candidate needs to be shown for a query that asks for something visible.
/// Share of an accepted image's score that comes from d1 rather than the filename/OCR/semantic match. With the
/// adapter, d1's answer carries most of the signal for photos with machine-made names, so it gets more weight.
/// Chosen on held-out dev images searched through the app, not the benchmark.
const VISUAL_D1_WEIGHT: f32 = 0.65;
const VISUAL_D1_WEIGHT_ADAPTED: f32 = 0.90;

pub(super) fn visual_d1_weight(cfg: &Config, query: &str) -> f32 {
    if adapted_japanese_visual(cfg, query) { VISUAL_D1_WEIGHT_ADAPTED } else { VISUAL_D1_WEIGHT }
}

fn visual_accept(cfg: &Config, query: &str) -> f32 {
    if adapted_japanese_visual(cfg, query) {
        VISUAL_D1_ACCEPT_ADAPTED
    } else {
        VISUAL_D1_ACCEPT
    }
}

#[cfg(test)]
fn hybrid_hits(cands: Vec<Cand>, limit: usize, hint: Option<Kind>, require_visual: bool) -> Vec<Hit> {
    hybrid_hits_at(cands, limit, hint, require_visual.then_some(VISUAL_D1_ACCEPT))
}

/// `visual_accept` is set when the query asks for something visible: visual candidates then need that d1 score.
fn hybrid_hits_at(mut cands: Vec<Cand>, limit: usize, hint: Option<Kind>, visual_accept: Option<f32>) -> Vec<Hit> {
    let require_visual = visual_accept.is_some();
    prune_dead_head(&mut cands, 1);
    if cands.is_empty() {
        return vec![];
    }
    let distinct_best = if let Some((best, rest)) = cands.split_first_mut() {
        let cosine = best.similarity.unwrap_or_default();
        if hint.is_some_and(|h| h != best.entry.kind) || best.model.is_some_and(|m| m < 0.15) || cosine < 0.81 {
            false
        } else {
            let mut nearest = 0.0f32;
            let mut alternative = 0.0f32;
            for c in rest.iter_mut() {
                if c.similarity.is_some_and(|s| s > nearest) && c.is_live() {
                    nearest = c.similarity.unwrap_or_default();
                }
                if c.model.is_some_and(|m| m > alternative) && c.is_live() {
                    alternative = c.model.unwrap_or_default();
                }
            }
            (cosine >= 0.82 && cosine - nearest >= 0.03)
                || best.model.is_some_and(|model| cosine >= 0.81 && model >= 0.25 && model - alternative >= 0.20)
        }
    } else {
        false
    };
    cands.into_iter().enumerate()
        .filter_map(|(i, mut c)| {
            let d1_doubted = c.model.is_some_and(|m| m < 0.25);
            let corroborated = c.exact > 0 || c.lex >= 0.25 || c.similarity.is_some_and(|s| s >= 0.82);
            let visual_bar = visual_accept.filter(|_| c.visual);
            let model_direct = c.model.is_some_and(|score| {
                if let Some(bar) = visual_bar { score >= bar }
                else if corroborated { score >= 0.72 }
                else { score >= 0.88 }
            });
            let direct = c.exact > 0 || c.lex >= 0.75 || model_direct;
            let semantic = c.similarity.is_some_and(|s| s >= 0.835);
            let confident = visual_bar.unwrap_or(0.93);
            let strong = c.exact > 0
                || c.lex >= 0.75
                || (semantic && !d1_doubted)
                || (model_direct && (corroborated || c.model.is_some_and(|score| score >= confident)));
            let eligible_semantic = !(c.visual && (require_visual || c.model.is_some_and(|score| score < 0.45)));
            let keep = direct || (eligible_semantic && ((i == 0 && distinct_best) || semantic));
            if !keep || !c.is_live() {
                return None;
            }
            let score = if c.exact > 0 {
                0.88 + c.exact as f32 * 0.045 + c.score.clamp(0.0, 1.0) * 0.02
            } else {
                c.score
            };
            Some(c.hit(score, !strong))
        })
        .take(limit)
        .collect()
}

/// Probability mass the model puts on each candidate when asked to pick the best match.
fn listwise(cfg: &Config, model: &ModelManager, cands: &[Cand], query: &str, reverse: bool, cancel: &AtomicBool) -> Result<Vec<f32>> {
    let mut out = vec![0f32; cands.len()];
    let mut idx: Vec<usize> = (0..cands.len()).filter(|&i| !cands[i].visual).collect();
    if reverse {
        idx.reverse();
    }
    for chunk in idx.chunks(40) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut keys: Vec<String> = Vec::new();
        let opts: Vec<(String, Option<String>)> = chunk
            .iter()
            .map(|&i| {
                let c = &cands[i];
                let mut k = display_stem_path(&c.entry.path);
                while keys.contains(&k) {
                    k.push('′');
                }
                keys.push(k.clone());
                let evidence = c.entry.ocr_text.as_deref().filter(|_| cfg.store_ocr_text);
                let text: String = evidence.unwrap_or_default().replace('\n', " / ").chars().take(40).collect();
                let desc = if text.is_empty() { c.entry.kind.as_str().to_string() } else { text };
                (k, Some(desc))
            })
            .collect();
        let req = request(
            serde_json::Value::Null,
            &[],
            vec![(
                "m".into(),
                Q::Choice(
                    format!("Which file best matches the search \"{query}\"? / 検索「{query}」に最も合うファイルは？"),
                    opts,
                ),
            )],
        );
        let a = model.systemone(cfg, &req)?;
        let probs = a.choice("m").map(|x| x.2).unwrap_or_default();
        for (j, &i) in chunk.iter().enumerate() {
            out[i] = probs.iter().find(|(k, _)| *k == keys[j]).map(|x| x.1 as f32).unwrap_or(0.0);
        }
    }
    Ok(out)
}

/// Model relevance for one file, when evidence is available to check it.
fn judge(cfg: &Config, model: &ModelManager, cand: &Cand, query: &str, cancel: &AtomicBool) -> Result<Option<f32>> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let entry = &cand.entry;
    let kind = entry.kind;
    if cand.visual && !cfg.search_use_images {
        return Ok(None);
    }
    let name = entry.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut ocr = if cfg.store_ocr_text && (!cand.visual || visual_content_ocr(entry)) {
        entry.ocr_text.clone().unwrap_or_default()
    } else {
        String::new()
    };
    let mut files = Vec::new();
    let want_ocr = !cand.visual && ocr.trim().is_empty();
    if kind == Kind::Document && want_ocr {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if let Ok(dir) = tempfile::Builder::new().prefix("namelia-doc").tempdir() {
            if let Ok(info) = crate::document::document(&entry.path, dir.path()) {
                let mut parts: Vec<String> = Vec::new();
                if let Some(title) = info.title {
                    parts.push(title);
                }
                parts.extend(info.lines);
                if let Some(img) = info.image {
                    if let Ok(lines) = crate::ocr::recognize(&img) {
                        let ocr_txt = namer::ocr_join(&lines, 1200);
                        if !ocr_txt.is_empty() {
                            parts.push(ocr_txt);
                        }
                    }
                    if cfg.search_use_images {
                        let th = dir.path().join("page.jpg");
                        if media::thumbnail(&img, 448, &th).is_ok() {
                            if let Ok(url) = media::data_url_jpeg(&th) {
                                files.push(url);
                            }
                        }
                    }
                }
                ocr = parts.join("\n").chars().take(1200).collect();
            }
        }
    } else if cand.visual || (cfg.search_use_images && ocr.trim().is_empty()) || want_ocr {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let mut c = cfg.clone();
        c.video_frames = 2;
        c.model.max_images = 2;
        if let Ok(v) = namer::visual(&c, &entry.path, kind, 448, want_ocr) {
            if want_ocr {
                ocr = namer::ocr_join(&v.ocr, 1200);
            }
            if cfg.search_use_images {
                files = v.images.iter().filter_map(|p| media::data_url_jpeg(p).ok()).collect();
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    if !cand.visual && ocr.trim().is_empty() && files.is_empty() && entry.generic_name {
        return Ok(None);
    }
    let (state, question) = if cand.visual {
        if files.is_empty() {
            return Ok(None);
        }
        let normalized = match_text(query);
        if let Some(subject) = visual_subject(&normalized) {
            let japanese = normalized.chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}'));
            let state = json!(format!("Media type: {}", kind.as_str()));
            let ask = |question: String| -> Result<Option<f64>> {
                let req = request(state.clone(), &files, vec![("m".into(), Q::Noul(question))]);
                Ok(namer::with_image_fallback(cfg, model, &req)?.noul("m"))
            };
            if !japanese {
                return Ok(ask(format!("Does this image show {subject}?"))?.map(|p| p as f32));
            }
            let media = if kind == Kind::Video { "映像" } else { "画像" };
            let Some(first) = ask(format!("この{media}には「{subject}」が写っていますか？"))? else {
                return Ok(None);
            };
            if adapted_japanese_visual(cfg, query) {
                return Ok(Some(first as f32));
            }
            // A perfect confirmation could not lift this candidate over the acceptance
            // threshold. Keep both checks for candidates that can also surface by metadata.
            if cand.exact == 0 && cand.lex < 0.75 && (((first + 1.0) / 2.0) as f32) < visual_accept(cfg, query) {
                return Ok(None);
            }
            return Ok(ask(format!("この{media}には「{subject}」が写っている。"))?
                .map(|confirmation| ((first + confirmation) / 2.0) as f32));
        }
        (format!("Media type: {}", kind.as_str()), format!(
            "Does the attached media visually depict what the search asks for: \"{query}\"? Words that merely mention the subject do not count as a depiction. / 実際に写っている内容は検索「{query}」に合いますか？文字で触れているだけの場合は「いいえ」。"
        ))
    } else {
        let ocr: String = ocr.replace('\n', " / ").chars().take(600).collect();
        (format!("File name: {name}\nType: {}\nText in file: {ocr}", kind.as_str()), format!(
            "Is this the file the user is looking for with the search \"{query}\"? / 検索「{query}」で探しているファイルはこれですか？"
        ))
    };
    let req = request(
        json!(state),
        &files,
        vec![("m".into(), Q::Noul(question))],
    );
    let a = namer::with_image_fallback(cfg, model, &req)?;
    Ok(a.noul("m").map(|score| score as f32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    pub(super) fn image_row(dir: &Path, id: i64, name: &str, ocr: &str, title: Option<&str>) -> FileRow {
        let path = dir.join(name);
        std::fs::write(&path, []).unwrap();
        FileRow {
            id, path, dev: 0, inode: 0, btime: 0, hash: None, kind: Some("image".into()),
            original_name: name.into(), auto_name: None, ocr_text: Some(ocr.into()),
            naming_ctx: title.map(|chosen| serde_json::to_string(&namer::NamingCtx {
                generated_title: true, chosen: chosen.into(), ..Default::default()
            }).unwrap()),
            analyzed_at: None, capture_date: None,
        }
    }

    #[test]
    fn cached_vector_uses_local_scales_and_keeps_dot_product_close() {
        let mut source = [0.0_f32; EMBEDDING_DIM];
        source[0] = 0.6;
        source[1] = -0.401;
        source[VECTOR_BLOCK] = 0.0085;
        source[VECTOR_BLOCK + 1] = 0.002;
        let mut query = [0.0_f32; EMBEDDING_DIM];
        query[..2].copy_from_slice(&[0.4, -0.3]);
        query[VECTOR_BLOCK..VECTOR_BLOCK + 2].copy_from_slice(&[0.5, 0.125]);
        let exact = query.iter().zip(source).map(|(a, b)| a * b).sum::<f32>();
        let cached = CachedVector::new(&source).unwrap();
        assert!((cached.dot(&query) - exact).abs() < 0.001);
        assert_ne!(cached.values[VECTOR_BLOCK + 1], 0);
        assert_eq!(CachedVector::new(&[0.0; EMBEDDING_DIM]).unwrap().dot(&query), 0.0);
        assert!(CachedVector::new(&source[..EMBEDDING_DIM - 1]).is_none());
        source[1] = f32::NAN;
        assert!(CachedVector::new(&source).is_none());
    }

    #[test]
    fn photo_and_written_phrase_use_different_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let db = Mutex::new(Db::open(&dir.path().join("search.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config { search_semantic: true, store_ocr_text: true, ..Config::default() };
        let photo = image_row(dir.path(), 1, "海の写真.jpg", "", None);
        let screenshot = image_row(dir.path(), 2, "Namelia.png",
            "検索例：Amazonの請求書、海の写真、先週の会議メモ", None);
        let results = |query, rows| {
            search(&cfg, &model, &semantic, &db, rows, query, 10, &SearchScope::default()).unwrap()
        };
        let rows = vec![photo.clone(), screenshot.clone()];
        let hits = results("海の写真", rows.clone());
        assert_eq!(hits.len(), 1);
        assert_eq!(Path::new(&hits[0].path), photo.path);
        for query in ["『海の写真』と書いてある画像", "海の写真が書かれている画像", "OCR: 海の写真"] {
            let hits = results(query, rows.clone());
            assert_eq!(hits.len(), 1);
            assert_eq!(Path::new(&hits[0].path), screenshot.path);
        }
        assert_eq!(text_query("image containing the text \"sea photo\""), Some(("sea photo", Some(Kind::Image))));
        assert_eq!(text_query("ご飯の写真"), None);
        let lex = LexicalQuery::new(visual_subject("海の写真").unwrap());
        assert_eq!(lex.score("夜の写真"), 0.0);
        assert_eq!(lex.score("海辺で夕日を撮った"), 1.0);
        let screenshot_entry = Arc::new(IndexedRow::from_row(screenshot).unwrap());
        let mut weak = candidate_from_entry(&cfg, screenshot_entry, &lex, &match_text("海の写真"), true, &[], false, true).unwrap();
        weak.similarity = Some(0.89);
        assert!(hybrid_hits(vec![weak], 10, Some(Kind::Image), true).is_empty());
    }

    #[test]
    fn image_description_ranks_without_using_incidental_ocr() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config { search_semantic: true, store_ocr_text: true, ..Config::default() };
        let query = "ご飯";
        let lex = LexicalQuery::new(query);
        let photo = Arc::new(IndexedRow::from_row(image_row(dir.path(), 1, "IMG_1424.jpg", "", Some("炊きたてのご飯"))).unwrap());
        let screenshot = Arc::new(IndexedRow::from_row(image_row(dir.path(), 2, "用語集.png", "ご飯", None)).unwrap());
        let norm_q = match_text(query);
        let photo = candidate_from_entry(&cfg, photo, &lex, &norm_q, true, &[], false, true).unwrap();
        let mut screenshot = candidate_from_entry(&cfg, screenshot, &lex, &norm_q, true, &[], false, true).unwrap();
        assert!(passage(&cfg, &photo).contains(query));
        assert!(!passage(&cfg, &screenshot).contains(query));
        assert_eq!(screenshot.lex, 0.0);
        assert_eq!(screenshot.exact, 0);
        screenshot.similarity = Some(0.86);
        screenshot.model = Some(0.1);
        let mut cands = vec![screenshot, photo];
        sort_ranked(&mut cands);
        let hits = hybrid_hits(cands, 10, None, false);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("IMG_1424.jpg"));
    }

    fn dummy_cand(dir: &Path, id: i64, name: &str, kind: Kind) -> Cand {
        let path = dir.join(name);
        std::fs::write(&path, []).unwrap();
        let entry = Arc::new(IndexedRow::from_row(FileRow {
            id, path, dev: 0, inode: 0, btime: 0, hash: None,
            kind: Some(kind.as_str().into()),
            original_name: name.into(), auto_name: None, ocr_text: None,
            naming_ctx: None, analyzed_at: None, capture_date: None,
        }).unwrap());
        Cand {
            visual: visual_kind(kind),
            entry,
            lex: 0.0,
            exact: 0,
            similarity: None,
            score: 0.41,
            model: None,
            live: None,
        }
    }

    #[test]
    fn audio_hint_recognizes_ongen_and_blocks_video_rescue() {
        assert_eq!(kind_hint("英語のリスニング音源"), Some(Kind::Audio));
        let dir = tempfile::tempdir().unwrap();
        let mut video = dummy_cand(dir.path(), 1, "ScreenRecording_09-25-2026 18-11-03_1.mov", Kind::Video);
        video.similarity = Some(0.825);
        let hits = hybrid_hits(vec![video], 10, kind_hint("英語のリスニング音源"), false);
        assert!(hits.is_empty());
    }

    #[test]
    fn distinct_best_respects_d1_rejection_and_marks_weak_rescue() {
        let dir = tempfile::tempdir().unwrap();
        let mut rejected = dummy_cand(dir.path(), 1, "unrelated.pdf", Kind::Document);
        rejected.similarity = Some(0.825);
        rejected.model = Some(0.05);
        assert!(hybrid_hits(vec![rejected], 10, None, false).is_empty());

        let mut rescued = dummy_cand(dir.path(), 2, "maybe.pdf", Kind::Document);
        rescued.similarity = Some(0.825);
        rescued.model = Some(0.30);
        let hits = hybrid_hits(vec![rescued], 10, None, false);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].weak);

        let mut strong = dummy_cand(dir.path(), 3, "strong.pdf", Kind::Document);
        strong.similarity = Some(0.85);
        let hits = hybrid_hits(vec![strong], 10, None, false);
        assert_eq!(hits.len(), 1);
        assert!(!hits[0].weak);
    }

    #[test]
    fn explicit_visual_checks_require_a_high_model_score() {
        let dir = tempfile::tempdir().unwrap();
        let mut uncertain = dummy_cand(dir.path(), 1, "IMG_0001.png", Kind::Image);
        uncertain.model = Some(0.92);
        uncertain.similarity = Some(0.83);

        let mut confirmed = dummy_cand(dir.path(), 2, "IMG_0002.png", Kind::Image);
        confirmed.model = Some(0.96);
        let hits = hybrid_hits(vec![confirmed, uncertain], 10, Some(Kind::Image), true);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("IMG_0002.png"));
    }

    #[test]
    fn adapted_visual_bar_accepts_its_own_matches_as_strong_hits() {
        let dir = tempfile::tempdir().unwrap();
        let mut matched = dummy_cand(dir.path(), 1, "IMG_0001.png", Kind::Image);
        matched.model = Some(VISUAL_D1_ACCEPT_ADAPTED + 0.03);
        let mut doubtful = dummy_cand(dir.path(), 2, "IMG_0002.png", Kind::Image);
        doubtful.model = Some(VISUAL_D1_ACCEPT_ADAPTED - 0.03);
        doubtful.similarity = Some(0.83);
        let hits = hybrid_hits_at(vec![matched, doubtful], 10, Some(Kind::Image), Some(VISUAL_D1_ACCEPT_ADAPTED));
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("IMG_0001.png"));
        assert!(!hits[0].weak);
    }

    #[test]
    fn adapted_visual_weight_lets_d1_outrank_filename_noise() {
        let dir = tempfile::tempdir().unwrap();
        let rank = |weight: f32| {
            let mut right = dummy_cand(dir.path(), 1, "IMG_0001.png", Kind::Image);
            let mut noisy = dummy_cand(dir.path(), 2, "IMG_0002.png", Kind::Image);
            right.score = 0.05;
            noisy.score = 0.50;
            apply_d1_score(&mut right, Some(0.90), weight);
            apply_d1_score(&mut noisy, Some(0.70), weight);
            right.score > noisy.score
        };
        assert!(!rank(VISUAL_D1_WEIGHT));
        assert!(rank(VISUAL_D1_WEIGHT_ADAPTED));
    }

    #[test]
    fn uncorroborated_d1_score_below_88_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut fp = dummy_cand(dir.path(), 1, "7e6e0da6-d17d-476f-a0b9-19b11a392b9f.png", Kind::Image);
        fp.similarity = Some(0.804);
        fp.model = Some(0.73);
        assert!(hybrid_hits(vec![fp], 10, None, false).is_empty());

        let mut corroborated = dummy_cand(dir.path(), 2, "bear_candidate.png", Kind::Image);
        corroborated.similarity = Some(0.825);
        corroborated.model = Some(0.73);
        let hits = hybrid_hits(vec![corroborated], 10, None, false);
        assert_eq!(hits.len(), 1);
        assert!(!hits[0].weak);

        let mut strong_visual = dummy_cand(dir.path(), 3, "7e6e0da6-d17d-476f-a0b9-19b11a392b9e.png", Kind::Image);
        strong_visual.model = Some(0.90);
        let hits = hybrid_hits(vec![strong_visual], 10, None, false);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].weak);
    }

    #[test]
    fn unnamed_generic_video_matches_stored_ocr_for_brand_query() {
        let dir = tempfile::tempdir().unwrap();
        let db = Mutex::new(Db::open(&dir.path().join("video_ocr.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config {
            search_semantic: true,
            store_ocr_text: true,
            search_use_images: false,
            ..Config::default()
        };

        let uuid_png = FileRow {
            id: 1,
            path: {
                let p = dir.path().join("7e6e0da6-d17d-476f-a0b9-19b11a392b9f.png");
                std::fs::write(&p, []).unwrap();
                p
            },
            dev: 0, inode: 0, btime: 0, hash: None, kind: None,
            original_name: "7e6e0da6-d17d-476f-a0b9-19b11a392b9f.png".into(),
            auto_name: None, ocr_text: None, naming_ctx: None, analyzed_at: None, capture_date: None,
        };
        let uuid_pdf = FileRow {
            id: 2,
            path: {
                let p = dir.path().join("158dbb6d12f1f02a5a3924ae25ec4812(1).pdf");
                std::fs::write(&p, b"%PDF-1.4").unwrap();
                p
            },
            dev: 0, inode: 0, btime: 0, hash: None, kind: None,
            original_name: "158dbb6d12f1f02a5a3924ae25ec4812(1).pdf".into(),
            auto_name: None, ocr_text: None, naming_ctx: None, analyzed_at: None, capture_date: None,
        };
        let flect_video = FileRow {
            id: 3,
            path: {
                let p = dir.path().join("画面収録 2026-12-01 20.24.09.mov");
                std::fs::write(&p, []).unwrap();
                p
            },
            dev: 0, inode: 0, btime: 0, hash: None, kind: Some("video".into()),
            original_name: "画面収録 2026-12-01 20.24.09.mov".into(),
            auto_name: None,
            ocr_text: Some("右クリックで、ぜんぶ完結\nFlect\nFlect - 解析\nfLect.konayuki.xyz".into()),
            naming_ctx: Some(serde_json::to_string(&namer::NamingCtx {
                generated_title: false,
                chosen: "2026_11_18_8_47_12".into(),
                ocr: vec!["偽装ファイルを見抜く".into(), "右クリックで、ぜんぶ完結".into()],
                ..Default::default()
            }).unwrap()),
            analyzed_at: Some(1796124346),
            capture_date: None,
        };

        assert!(!has_semantic_text(&cfg, &IndexedRow::from_row(uuid_png.clone()).unwrap()));
        assert!(!has_semantic_text(&cfg, &IndexedRow::from_row(uuid_pdf.clone()).unwrap()));
        assert!(has_semantic_text(&cfg, &IndexedRow::from_row(flect_video.clone()).unwrap()));

        let hits = search(&cfg, &model, &semantic, &db, vec![uuid_png, uuid_pdf, flect_video.clone()], "Flect", 10, &SearchScope::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(Path::new(&hits[0].path), flect_video.path);
    }

    #[test]
    fn legacy_blank_video_keeps_context_ocr_searchable_without_fallback_title() {
        let dir = tempfile::tempdir().unwrap();
        let db = Mutex::new(Db::open(&dir.path().join("blank-video.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config { search_semantic: true, store_ocr_text: true, search_use_images: false, ..Config::default() };
        let mut video = image_row(dir.path(), 1, "7e6e0da6-d17d-476f-a0b9-19b11a392b9f.mov", "", None);
        video.kind = Some("video".into());
        video.ocr_text = None;
        video.naming_ctx = Some(serde_json::to_string(&namer::NamingCtx {
            blank: true,
            chosen: "Fallback title".into(),
            kind: "video".into(),
            ocr: vec!["Flect".into(), "右クリックで、ぜんぶ完結".into()],
            ..Default::default()
        }).unwrap());

        let indexed = IndexedRow::from_row(video.clone()).unwrap();
        assert!(indexed.title.is_none());
        assert!(has_semantic_text(&cfg, &indexed));
        for query in ["Flect", "text:Flect"] {
            let hits = search(&cfg, &model, &semantic, &db, vec![video.clone()], query, 10, &SearchScope::default()).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(Path::new(&hits[0].path), video.path);
        }
    }

    #[test]
    fn unrenamed_content_metadata_matches_flect_intro_ocr_and_generic_screenshot() {
        let dir = tempfile::tempdir().unwrap();
        let db = Mutex::new(Db::open(&dir.path().join("unrenamed.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config {
            search_semantic: true,
            store_ocr_text: true,
            search_use_images: false,
            ..Config::default()
        };

        let flect_video = FileRow {
            id: 1,
            path: {
                let p = dir.path().join("画面収録 2026-12-01 20.24.09.mov");
                std::fs::write(&p, []).unwrap();
                p
            },
            dev: 0, inode: 0, btime: 0, hash: None, kind: Some("video".into()),
            original_name: "画面収録 2026-12-01 20.24.09.mov".into(),
            auto_name: None,
            ocr_text: Some("偽装ファイルを見抜く\n右クリックで、ぜんぶ完結\nFlect".into()),
            naming_ctx: Some(serde_json::to_string(&namer::NamingCtx {
                version: 4,
                japanese: true,
                kind: "video".into(),
                category: "product_intro".into(),
                chosen: "Flectの右クリック機能紹介".into(),
                ocr: vec!["偽装ファイルを見抜く".into(), "右クリックで、ぜんぶ完結".into()],
                ..Default::default()
            }).unwrap()),
            analyzed_at: Some(1796135000),
            capture_date: None,
        };
        let legacy_generic_video = FileRow {
            id: 2,
            path: {
                let p = dir.path().join("画面収録 2026-11-29 14.33.17.mov");
                std::fs::write(&p, []).unwrap();
                p
            },
            dev: 0, inode: 0, btime: 0, hash: None, kind: Some("video".into()),
            original_name: "画面収録 2026-11-29 14.33.17.mov".into(),
            auto_name: None,
            ocr_text: Some("".into()),
            naming_ctx: Some(serde_json::to_string(&namer::NamingCtx {
                version: 0,
                japanese: true,
                kind: "video".into(),
                category: "product_intro".into(),
                chosen: "紹介動画".into(),
                ..Default::default()
            }).unwrap()),
            analyzed_at: Some(1796000000),
            capture_date: None,
        };
        let generic_screenshot = FileRow {
            id: 3,
            path: {
                let p = dir.path().join("7e6e0da6-d17d-476f-a0b9-19b11a392b9f.png");
                std::fs::write(&p, []).unwrap();
                p
            },
            dev: 0, inode: 0, btime: 0, hash: None, kind: Some("image".into()),
            original_name: "7e6e0da6-d17d-476f-a0b9-19b11a392b9f.png".into(),
            auto_name: None,
            ocr_text: Some("古文単語 覚えるべき重要語".into()),
            naming_ctx: None,
            analyzed_at: Some(1796135000),
            capture_date: None,
        };

        let flect_entry = IndexedRow::from_row(flect_video.clone()).unwrap();
        assert_eq!(flect_entry.title.as_deref(), Some("Flectの右クリック機能紹介"));
        assert!(flect_entry.match_title.contains("紹介動画"));
        let legacy_entry = IndexedRow::from_row(legacy_generic_video.clone()).unwrap();
        assert!(legacy_entry.title.is_none());

        let rows = vec![flect_video.clone(), legacy_generic_video, generic_screenshot.clone()];
        for q in ["Flect", "紹介動画", "偽装ファイル"] {
            let hits = search(&cfg, &model, &semantic, &db, rows.clone(), q, 10, &SearchScope::default()).unwrap();
            assert_eq!(hits.len(), 1, "query={q}");
            assert_eq!(Path::new(&hits[0].path), flect_video.path, "query={q}");
        }
        let kobun = search(&cfg, &model, &semantic, &db, rows.clone(), "古文単語", 10, &SearchScope::default()).unwrap();
        assert_eq!(kobun.len(), 1);
        assert_eq!(Path::new(&kobun[0].path), generic_screenshot.path);
        assert!(search(&cfg, &model, &semantic, &db, rows, "熊", 10, &SearchScope::default()).unwrap().is_empty());
    }

    #[test]
    fn streaming_search_emits_lexical_preview_and_respects_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let db = Mutex::new(Db::open(&dir.path().join("stream.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config {
            search_semantic: true,
            store_ocr_text: true,
            search_use_images: false,
            ..Config::default()
        };
        let row1 = image_row(dir.path(), 1, "英語のリスニング_part1.jpg", "", Some("英語リスニングテキスト"));
        let row2 = image_row(dir.path(), 2, "英語のリスニング_part2.jpg", "", Some("英語リスニングテキスト"));

        let cancelled = AtomicBool::new(true);
        let mut cancel_updates = Vec::new();
        let res = search_streaming(&cfg, &model, &semantic, &db, vec![row1.clone(), row2.clone()], "英語 リスニング", 10, &SearchScope::default(), &cancelled, |u| cancel_updates.push(u));
        assert!(res.unwrap().is_empty());
        assert!(cancel_updates.is_empty());

        let active = AtomicBool::new(false);
        let mut updates = Vec::new();
        let _ = search_streaming(&cfg, &model, &semantic, &db, vec![row1, row2], "『英語リスニングテキスト』", 10, &SearchScope::default(), &active, |_| {});
        let _ = search_streaming(&cfg, &model, &semantic, &db, vec![
            FileRow {
                id: 3, path: {
                    let p = dir.path().join("invoice_a.pdf");
                    std::fs::write(&p, []).unwrap();
                    p
                },
                dev: 0, inode: 0, btime: 0, hash: None, kind: Some("document".into()),
                original_name: "invoice_a.pdf".into(), auto_name: None, ocr_text: Some("Amazon 請求書".into()),
                naming_ctx: None, analyzed_at: None, capture_date: None,
            },
            FileRow {
                id: 4, path: {
                    let p = dir.path().join("invoice_b.pdf");
                    std::fs::write(&p, []).unwrap();
                    p
                },
                dev: 0, inode: 0, btime: 0, hash: None, kind: Some("document".into()),
                original_name: "invoice_b.pdf".into(), auto_name: None, ocr_text: Some("Amazon 請求書 2".into()),
                naming_ctx: None, analyzed_at: None, capture_date: None,
            },
        ], "Amazon 請求書", 10, &SearchScope::default(), &active, |u| updates.push(u));
        assert!(!updates.is_empty());
        assert!(updates.iter().any(|u| !u.hits.is_empty()));
    }

    #[test]
    fn literal_matches_honor_fullwidth_and_part_number_boundaries() {
        let part = match_text("ＡＸ－９０１２");
        assert!(contains_phrase("製品番号 ax-9012 部品票", &part));
        assert!(!contains_phrase("製品番号 ax-90120 部品票", &part));
        assert!(!contains_phrase("xax-9012", &part));
        assert!(contains_phrase("次回の歯医者の予約です", "歯医者の予約"));
        assert!(!contains_phrase("anything", ""));
        assert_eq!(reference_codes("発注書 trx-7319 を探す"), vec!["trx-7319"]);
        assert!(reference_codes("opus 5.5").is_empty());
    }

    #[test]
    fn lex() {
        assert!(lexical("請求書 amazon", "2026-11-29_請求書_Amazon.png") > 0.9);
        assert!(lexical("猫の写真", "2026-01-01_動物_ねこ.jpg") < 0.3);
        assert!(lexical("領収書", "ご領収書 株式会社") > 0.5);
        assert_eq!(terms("スターバックスのレシート"), vec!["スターバックス", "レシート"]);
        assert_eq!(terms("ランチの約束をしたチャット"), vec!["ランチ", "約束", "チャット"]);
        assert!(lexical("スターバックスのレシート", "スターバックス コーヒー 渋谷") > 0.5);
        let q = LexicalQuery::new("");
        assert_eq!(q.score("anything"), 0.0);
        let q2 = LexicalQuery::new("請求書 amazon");
        assert!((q2.score("2026-11-29_請求書_Amazon.png") - lexical("請求書 amazon", "2026-11-29_請求書_Amazon.png")).abs() < 1e-6);
    }

    #[test]
    fn opt_in_log_search_reads_current_content_within_scope() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let db = Mutex::new(Db::open(&dir.path().join("search.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let mut cfg = Config::default();
        let actual = dir.path().join("worker.log");
        let followup = dir.path().join("previous.log");
        let elsewhere = outside.path().join("worker.log");
        std::fs::write(&actual, "allocator: out of memory\n").unwrap();
        std::fs::write(&followup, "OOM prevention threshold\n").unwrap();
        std::fs::write(&elsewhere, "allocator: out of memory\n").unwrap();
        let rows: Vec<_> = [&actual, &followup, &elsewhere].into_iter().enumerate().map(|(id, path)| FileRow {
            id: id as i64, path: path.to_path_buf(), dev: 0, inode: id as u64, btime: 0, hash: None, kind: None,
            original_name: path.file_name().unwrap().to_string_lossy().into_owned(),
            auto_name: None, ocr_text: None, naming_ctx: None, analyzed_at: None, capture_date: None,
        }).collect();
        let folder = Some(dir.path().to_path_buf());
        let default_scope = SearchScope { folder: folder.clone(), ..SearchScope::default() };
        let expanded_scope = SearchScope { folder, include_other_extensions: true, ..SearchScope::default() };
        let lookup = |config: &Config, scope: &SearchScope| {
            search(config, &model, &semantic, &db, rows.clone(), "OOMのログ", 10, scope).unwrap()
        };

        assert!(lookup(&cfg, &default_scope).is_empty());
        let hits = lookup(&cfg, &expanded_scope);
        assert_eq!(hits.len(), 2);
        assert_eq!(Path::new(&hits[0].path), actual);
        assert_eq!(hits[0].snippet.as_deref(), Some("allocator: out of memory"));
        cfg.search_other_extensions = true;
        assert_eq!(lookup(&cfg, &default_scope).len(), 2);
        std::fs::write(&actual, "allocator: started\n").unwrap();
        assert_eq!(lookup(&cfg, &default_scope).len(), 1);
    }

    #[test]
    fn configured_extras_respect_media_intent_and_explicit_expansion_can_include_them() {
        let dir = tempfile::tempdir().unwrap();
        let db = Mutex::new(Db::open(&dir.path().join("search.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config { search_other_extensions: true, ..Config::default() };
        let mut log = image_row(dir.path(), 1, "worker.log", "", None);
        log.kind = None;
        std::fs::write(&log.path, "音源を保存しました\n写真を保存しました\n").unwrap();
        let lookup = |query: &str, scope: &SearchScope| {
            search(&cfg, &model, &semantic, &db, vec![log.clone()], query, 10, scope).unwrap()
        };

        for query in ["worker 音源", "worker 写真"] {
            assert!(lookup(query, &SearchScope::default()).is_empty());
            assert_eq!(lookup(query, &SearchScope { include_files: true, ..SearchScope::default() }).len(), 1);
            assert_eq!(lookup(query, &SearchScope { include_other_extensions: true, ..SearchScope::default() }).len(), 1);
        }
        let audio_scope = SearchScope { media: Some(SearchMedia::Audio), ..SearchScope::default() };
        assert!(lookup("worker", &audio_scope).is_empty());
        assert_eq!(lookup("text:音源", &SearchScope::default()).len(), 1);
        assert!(!configured_other_extensions_apply("worker 音源", None, false));
        assert!(configured_other_extensions_apply("worker 音源", None, true));
        assert_eq!(suggested_search_expansion("ＯＯＭのログ", Some(SearchMedia::Audio)), (true, true));
        assert_eq!(suggested_search_expansion("カタログとブログとログイン", None), (false, false));
        assert_eq!(suggested_search_expansion("invoice files", None), (true, false));
    }

    #[test]
    fn extra_top_k_skips_tied_later_bodies_and_still_checks_exact_names() {
        let dir = tempfile::tempdir().unwrap();
        let entries: Vec<_> = ["b.log", "a.log", "release finished.log"].into_iter().enumerate().map(|(i, name)| {
            let mut row = image_row(dir.path(), i as i64, name, "", None);
            std::fs::write(&row.path, "release finished\n").unwrap();
            row.kind = None;
            IndexedRow::from_row(row).unwrap()
        }).collect();
        let query = extra::ExtraQuery::new("release finished");
        let cancel = AtomicBool::new(false);
        let mut progress = Vec::new();

        let exact = query.search(&entries, &[], 1, &cancel, |_, done, total| progress.push((done, total)));
        assert_eq!(Path::new(&exact[0].path), entries[2].path);
        assert_eq!(progress, vec![(0, 3)]);

        progress.clear();
        let tied = query.search(&entries[..2], &[], 1, &cancel, |_, done, total| progress.push((done, total)));
        assert_eq!(Path::new(&tied[0].path), entries[1].path);
        assert_eq!(progress, vec![(0, 2), (0, 2)]);
    }

    #[test]
    fn deleted_files_are_excluded_lazily_across_search_paths() {
        let dir = tempfile::tempdir().unwrap();
        let db = Mutex::new(Db::open(&dir.path().join("lazy.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config { search_semantic: true, store_ocr_text: true, search_use_images: false, ..Config::default() };

        // 1. Exact-name match: deleted top row must not short-circuit or appear.
        let dead_exact = image_row(dir.path(), 10, "請求書.jpg", "", None);
        std::fs::remove_file(&dead_exact.path).unwrap();
        let live_match = image_row(dir.path(), 9, "Amazonの請求書.jpg", "", None);
        let hits = search(&cfg, &model, &semantic, &db, vec![dead_exact, live_match.clone()], "請求書", 10, &SearchScope::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(Path::new(&hits[0].path), live_match.path);

        // 2. Written-text search: deleted OCR match is skipped; live match is kept.
        let dead_ocr = image_row(dir.path(), 20, "screen_dead.png", "請求書 明細", None);
        std::fs::remove_file(&dead_ocr.path).unwrap();
        let live_ocr = image_row(dir.path(), 19, "screen_live.png", "請求書 合計", None);
        let hits = search(&cfg, &model, &semantic, &db, vec![dead_ocr, live_ocr.clone()], "『請求書』と書いてある画像", 10, &SearchScope::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(Path::new(&hits[0].path), live_ocr.path);

        // 3. hybrid_hits: deleted top & deleted runner-up are skipped, preserving distinct_best for live file.
        let mut dead_best = dummy_cand(dir.path(), 30, "dead_best.pdf", Kind::Document);
        std::fs::remove_file(&dead_best.entry.path).unwrap();
        dead_best.similarity = Some(0.95);
        dead_best.score = 0.90;
        let mut live_second = dummy_cand(dir.path(), 29, "live_second.pdf", Kind::Document);
        live_second.similarity = Some(0.825);
        live_second.score = 0.50;
        let mut dead_third = dummy_cand(dir.path(), 28, "dead_third.pdf", Kind::Document);
        std::fs::remove_file(&dead_third.entry.path).unwrap();
        dead_third.similarity = Some(0.82);
        dead_third.score = 0.48;
        let hits = hybrid_hits(vec![dead_best, live_second.clone(), dead_third], 10, None, false);
        assert_eq!(hits.len(), 1);
        assert_eq!(Path::new(&hits[0].path), live_second.entry.path);

        // 4. Unanalyzed rows (kind = None) resolve via extension without blocking on deleted rows.
        let live_unanalyzed = FileRow {
            id: 40,
            path: {
                let p = dir.path().join("レシート_unanalyzed.jpg");
                std::fs::write(&p, []).unwrap();
                p
            },
            dev: 0, inode: 0, btime: 0, hash: None, kind: None,
            original_name: "IMG_0001.jpg".into(), auto_name: None, ocr_text: None,
            naming_ctx: None, analyzed_at: None, capture_date: None,
        };
        let ignored_json = FileRow {
            id: 41,
            path: {
                let p = dir.path().join("レシート.json");
                std::fs::write(&p, []).unwrap();
                p
            },
            dev: 0, inode: 0, btime: 0, hash: None, kind: None,
            original_name: "レシート.json".into(), auto_name: None, ocr_text: None,
            naming_ctx: None, analyzed_at: None, capture_date: None,
        };
        let dead_unanalyzed = FileRow {
            id: 42,
            path: dir.path().join("レシート_missing.jpg"),
            dev: 0, inode: 0, btime: 0, hash: None, kind: None,
            original_name: "IMG_0002.jpg".into(), auto_name: None, ocr_text: None,
            naming_ctx: None, analyzed_at: None, capture_date: None,
        };
        let hits = search(&cfg, &model, &semantic, &db, vec![dead_unanalyzed, ignored_json, live_unanalyzed.clone()], "レシート", 10, &SearchScope::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(Path::new(&hits[0].path), live_unanalyzed.path);
    }

    #[test]
    fn ram_corpus_cache_reuses_and_invalidates_on_internal_and_external_writes() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("cache.sqlite");
        let db = Mutex::new(Db::open(&db_path).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config {
            search_semantic: true,
            store_ocr_text: true,
            search_use_images: false,
            ..Config::default()
        };

        let p1 = dir.path().join("2026-11-29_Amazonの請求書.pdf");
        std::fs::write(&p1, b"%PDF-1.4").unwrap();
        {
            let guard = db.lock().unwrap();
            let id1 = guard.insert_seen(&p1, 1, 100, 1).unwrap();
            guard.set_analysis(id1, "h1", "document", Some("発注番号 TRX-7319 合計 12,800円"), None, Some("2026-11-29")).unwrap();
        }

        // First cached load & repeat call should reuse identical Arc<[IndexedRow]>.
        let c1 = semantic.load_corpus(&db).unwrap();
        let c2 = semantic.load_corpus(&db).unwrap();
        assert!(Arc::ptr_eq(&c1, &c2));

        // Parity between search_cached and uncached search across exact / ref code / written text.
        for q in ["Amazonの請求書", "trx-7319", "『発注番号 TRX-7319』"] {
            let rows = db.lock().unwrap().all_files().unwrap();
            let uncached = search(&cfg, &model, &semantic, &db, rows, q, 10, &SearchScope::default()).unwrap();
            let cached = search_cached(&cfg, &model, &semantic, &db, q, 10, &SearchScope::default()).unwrap();
            assert_eq!(uncached.len(), cached.len(), "query={q}");
            assert_eq!(cached.len(), 1);
            assert_eq!(uncached[0].path, cached[0].path);
            assert!((uncached[0].lexical - cached[0].lexical).abs() < 1e-6);
            assert!((uncached[0].score - cached[0].score).abs() < 1e-6);
        }

        // Same-connection mutation invalidates cache immediately (set_path).
        let p1_renamed = dir.path().join("2026-11-29_楽天市場の領収書.pdf");
        std::fs::rename(&p1, &p1_renamed).unwrap();
        {
            let guard = db.lock().unwrap();
            let row = guard.by_path(&p1).unwrap().unwrap();
            guard.set_path(row.id, &p1_renamed).unwrap();
        }
        let c3 = semantic.load_corpus(&db).unwrap();
        assert!(!Arc::ptr_eq(&c2, &c3));
        let hits = search_cached(&cfg, &model, &semantic, &db, "楽天市場の領収書", 10, &SearchScope::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(Path::new(&hits[0].path), p1_renamed);

        // External DB connection write invalidates cache via PRAGMA data_version.
        let p2 = dir.path().join("航空券予約確認.pdf");
        std::fs::write(&p2, b"%PDF-1.4").unwrap();
        {
            let ext_db = Db::open(&db_path).unwrap();
            let id2 = ext_db.insert_seen(&p2, 1, 101, 2).unwrap();
            ext_db.set_analysis(id2, "h2", "document", Some("JAL 航空券 予約番号"), None, None).unwrap();
        }
        let c4 = semantic.load_corpus(&db).unwrap();
        assert!(!Arc::ptr_eq(&c3, &c4));
        let hits = search_cached(&cfg, &model, &semantic, &db, "航空券予約確認", 10, &SearchScope::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(Path::new(&hits[0].path), p2);
    }

    #[test]
    fn corpus_delta_removes_displaced_rows_and_reuses_untouched_rows() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.pdf");
        let destination = dir.path().join("destination.pdf");
        let db = Mutex::new(Db::open(&dir.path().join("delta.sqlite")).unwrap());
        let (moved, kept) = {
            let db = db.lock().unwrap();
            let moved = db.insert_seen(&original, 1, 10, 1).unwrap();
            db.insert_seen(&destination, 1, 11, 1).unwrap();
            let kept = db.insert_seen(&dir.path().join("kept.pdf"), 1, 12, 1).unwrap();
            (moved, kept)
        };
        let semantic = SemanticIndex::new();
        let old = semantic.load_corpus(&db).unwrap();
        db.lock().unwrap().set_path(moved, &destination).unwrap();
        let next = semantic.load_corpus(&db).unwrap();
        assert_eq!(next.iter().map(|row| row.id).collect::<Vec<_>>(), [moved, kept]);
        assert_eq!(next[0].path, destination);
        assert!(Arc::ptr_eq(&old[2], &next[1]));
    }

    #[test]
    fn adaptive_stratified_prioritizes_hot_and_small_folders_over_archive_dump() {
        let dir = tempfile::tempdir().unwrap();
        let active_dir = dir.path().join("active");
        let small_dir = dir.path().join("small_invoices");
        let archive_dir = dir.path().join("recent_archive");
        std::fs::create_dir_all(&active_dir).unwrap();
        std::fs::create_dir_all(&small_dir).unwrap();
        std::fs::create_dir_all(&archive_dir).unwrap();

        let make_cand = |folder: &Path, id: i64, name: &str, lex: f32| -> Cand {
            let path = folder.join(name);
            let entry = Arc::new(IndexedRow::from_row(FileRow {
                id,
                path,
                dev: 0,
                inode: 0,
                btime: 0,
                hash: None,
                kind: Some("document".into()),
                original_name: name.into(),
                auto_name: None,
                ocr_text: None,
                naming_ctx: None,
                analyzed_at: None,
                capture_date: None,
            }).unwrap());
            Cand {
                entry,
                lex,
                exact: 0,
                similarity: None,
                score: lex,
                model: None,
                visual: false,
                live: Some(true),
            }
        };

        let mut cands = Vec::new();
        cands.push(make_cand(&archive_dir, 999, "lex_hit.pdf", 0.80));
        for i in (26..=225).rev() {
            cands.push(make_cand(&archive_dir, i, &format!("arc_{i}.pdf"), 0.0));
        }
        for i in (21..=25).rev() {
            cands.push(make_cand(&small_dir, i, &format!("inv_{i}.pdf"), 0.0));
        }
        for i in (1..=20).rev() {
            cands.push(make_cand(&active_dir, i, &format!("act_{i}.pdf"), 0.0));
        }

        let items: Vec<(usize, Document)> = cands
            .iter()
            .enumerate()
            .map(|(idx, c)| {
                (
                    idx,
                    Document {
                        id: c.entry.id,
                        key: [0u8; 32],
                        text: format!("doc {}", c.entry.id),
                    },
                )
            })
            .collect();

        // 1. With hotness feedback/history: active & small folders must all enter FIRST_SEARCH_DOCUMENTS (96),
        // and the lexical match must stay at index 0.
        let mut hotness = HashMap::new();
        hotness.insert(active_dir.clone(), 12.0);
        hotness.insert(small_dir.clone(), 4.0);
        let ordered_hot = prioritize_unindexed(items.clone(), &cands, &hotness);
        assert_eq!(ordered_hot.len(), items.len());
        assert_eq!(ordered_hot[0].1.id, 999);
        let top96_ids: std::collections::HashSet<i64> = ordered_hot.iter().take(FIRST_SEARCH_DOCUMENTS).map(|(_, d)| d.id).collect();
        for id in 1..=25 {
            assert!(top96_ids.contains(&id), "missing hot/small id={id} in top {FIRST_SEARCH_DOCUMENTS}");
        }

        // 2. Without hotness (brand-new user): stratified round-robin still ensures archive doesn't starve active/small folders.
        let ordered_cold = prioritize_unindexed(items, &cands, &HashMap::new());
        assert_eq!(ordered_cold[0].1.id, 999);
        let cold96_folders: std::collections::HashSet<PathBuf> = ordered_cold
            .iter()
            .take(FIRST_SEARCH_DOCUMENTS)
            .skip(1)
            .map(|(idx, _)| cands[*idx].entry.path.parent().unwrap().to_path_buf())
            .collect();
        assert!(cold96_folders.contains(&active_dir));
        assert!(cold96_folders.contains(&small_dir));
        assert!(cold96_folders.contains(&archive_dir));
    }

    #[test]
    fn folder_query_subject_preserves_non_suffix_file_queries() {
        assert_eq!(folder_query_subject("ファイルの名前を付け直す"), None);
        assert_eq!(folder_query_subject("ファイル"), None);
        assert_eq!(folder_query_subject("のファイル"), None);
        assert_eq!(folder_query_subject("英語リスニングのファイル"), Some("英語リスニング"));
        assert_eq!(folder_query_subject("請求書フォルダ"), Some("請求書"));
        assert_eq!(folder_query_subject("tax receipts folder"), Some("tax receipts"));
    }

    #[test]
    fn folder_query_strips_file_suffix_and_returns_folder_hit() {
        let dir = tempfile::tempdir().unwrap();
        let desktop = dir.path().join("Desktop");
        let downloads = dir.path().join("Downloads");
        let week_dir = desktop.join("英語リスニング").join("J2_1st_Week17-20");
        let material_dir = downloads.join("素材-2");
        std::fs::create_dir_all(&week_dir).unwrap();
        std::fs::create_dir_all(&material_dir).unwrap();

        let mp3 = week_dir.join("10_Listening1st17.mp3");
        std::fs::write(&mp3, []).unwrap();
        let tiff = material_dir.join("2026-11-30_ファイルの名前を付け直す.tiff");
        std::fs::write(&tiff, []).unwrap();

        let rows = vec![
            FileRow {
                id: 1,
                path: mp3.clone(),
                dev: 0, inode: 0, btime: 0, hash: None, kind: Some("audio".into()),
                original_name: "10_Listening1st17.mp3".into(), auto_name: None, ocr_text: None,
                naming_ctx: None, analyzed_at: None, capture_date: None,
            },
            FileRow {
                id: 2,
                path: tiff.clone(),
                dev: 0, inode: 0, btime: 0, hash: None, kind: Some("image".into()),
                original_name: "2026-11-30_ファイルの名前を付け直す.tiff".into(), auto_name: None, ocr_text: None,
                naming_ctx: None, analyzed_at: None, capture_date: None,
            },
        ];

        let db = Mutex::new(Db::open(&dir.path().join("folder_q.sqlite")).unwrap());
        let semantic = Arc::new(SemanticIndex::new());
        let model = ModelManager::new();
        let cfg = Config {
            watch_dirs: vec![desktop.clone(), downloads.clone()],
            search_semantic: true,
            store_ocr_text: true,
            search_use_images: false,
            ..Config::default()
        };

        let hits = search(&cfg, &model, &semantic, &db, rows.clone(), "英語リスニングのファイル", 10, &SearchScope::default()).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].kind, "folder");
        assert_eq!(Path::new(&hits[0].path), desktop.join("英語リスニング"));
        assert!(hits.iter().any(|h| Path::new(&h.path) == mp3));
        assert!(!hits.iter().any(|h| Path::new(&h.path) == tiff));

        // Subfolder boost surfaces mp3 without folder hit when include_folders=false,
        // and surfaces folder hit when include_folders=true (never returning Desktop watch root).
        let hits_no_fld = search(&cfg, &model, &semantic, &db, rows.clone(), "英語リスニング", 10, &SearchScope::default()).unwrap();
        assert!(!hits_no_fld.iter().any(|h| h.kind == "folder"));
        assert!(hits_no_fld.iter().any(|h| Path::new(&h.path) == mp3));

        let scope_fld = SearchScope { include_folders: true, ..SearchScope::default() };
        let hits_with_fld = search(&cfg, &model, &semantic, &db, rows, "英語リスニング", 10, &scope_fld).unwrap();
        assert_eq!(hits_with_fld[0].kind, "folder");
        assert_eq!(Path::new(&hits_with_fld[0].path), desktop.join("英語リスニング"));
        assert!(!hits_with_fld.iter().any(|h| Path::new(&h.path) == desktop));
    }
}
