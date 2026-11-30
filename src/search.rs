//! Natural-language search. Nothing semantic is pre-computed or stored:
//!   1. cheap lexical pre-filter over names + raw OCR text (bigram overlap, works for Japanese),
//!   2. the d1 model judges each candidate's relevance to the query *at query time*,
//!      optionally looking at a freshly made thumbnail / video frames.
use crate::config::Config;
use crate::db::FileRow;
use crate::fsutil::nfc;
use crate::media::{self, Kind};
use crate::model::{request, ModelManager, Q};
use crate::namer;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub path: String,
    pub score: f32,
    pub model: f32,
    pub lexical: f32,
    pub kind: String,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum SearchMedia {
    Image,
    Video,
    Document,
    Audio,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct SearchScope {
    pub folder: Option<PathBuf>,
    pub media: Option<SearchMedia>,
}

fn norm(s: &str) -> String {
    nfc(s).to_lowercase()
}

fn bigrams(s: &str) -> HashSet<(char, char)> {
    let c: Vec<char> = s.chars().filter(|c| c.is_alphanumeric()).collect();
    c.windows(2).map(|w| (w[0], w[1])).collect()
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
        if w.chars().all(is_hiragana) {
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

/// 0..1 lexical relevance (term hits + character-bigram overlap).
pub fn lexical(query: &str, text: &str) -> f32 {
    let q = norm(query);
    let t = norm(text);
    let terms = terms(&q);
    let term_hit = if terms.is_empty() {
        0.0
    } else {
        terms.iter().filter(|w| t.contains(w.as_str())).count() as f32 / terms.len() as f32
    };
    let qb = bigrams(&q);
    let bg = if qb.is_empty() {
        0.0
    } else {
        let tb = bigrams(&t);
        qb.iter().filter(|b| tb.contains(b)).count() as f32 / qb.len() as f32
    };
    0.6 * term_hit + 0.4 * bg
}

/// Very small intent hints so "動画" / "video" / "スクショ" restrict the kind.
fn kind_hint(q: &str) -> Option<Kind> {
    let q = norm(q);
    if ["pdf", "書類", "資料", "文書", "ドキュメント", "document", "スプレッドシート", "word", "excel", "powerpoint"].iter().any(|k| q.contains(k)) {
        Some(Kind::Document)
    } else if ["音声", "録音", "ボイスメモ", "音楽", "audio", "recording", "voice memo", "podcast"].iter().any(|k| q.contains(k)) {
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

fn row_text(r: &FileRow) -> String {
    let name = r.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    format!("{name}\n{}\n{}", r.original_name, r.ocr_text.as_deref().unwrap_or(""))
}

struct Cand {
    row: FileRow,
    kind: Kind,
    lex: f32,
}

fn display_stem(r: &FileRow) -> String {
    let stem = r.path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // Drop the "YYYY-MM-DD_" prefix; it carries no meaning for the model.
    let re_date = stem.len() > 11 && stem.as_bytes()[4] == b'-' && stem.as_bytes()[10] == b'_';
    if re_date { stem[11..].to_string() } else { stem }
}

pub fn search(
    cfg: &Config,
    model: &ModelManager,
    rows: Vec<FileRow>,
    query: &str,
    limit: usize,
    scope: &SearchScope,
) -> Result<Vec<Hit>> {
    let folder = scope.folder.as_deref().map(crate::fsutil::canon).transpose()?;
    if folder.as_ref().is_some_and(|path| !path.is_dir()) {
        anyhow::bail!("search scope must be a folder");
    }
    let hint = match scope.media {
        Some(SearchMedia::Image) => Some(Kind::Image),
        Some(SearchMedia::Video) => Some(Kind::Video),
        Some(SearchMedia::Document) => Some(Kind::Document),
        Some(SearchMedia::Audio) => Some(Kind::Audio),
        None => kind_hint(query),
    };
    let mut cands: Vec<Cand> = rows
        .into_iter()
        .filter(|r| r.path.is_file())
        .filter(|r| folder.as_ref().is_none_or(|folder| {
            r.path.starts_with(folder) || crate::fsutil::canon(&r.path).is_ok_and(|p| p.starts_with(folder))
        }))
        .filter_map(|r| {
            let kind = match r.kind.as_deref() {
                Some("image") => Kind::Image,
                Some("video") => Kind::Video,
                Some("document") => Kind::Document,
                Some("audio") => Kind::Audio,
                Some(_) => return None,
                None => namer::kind_of(&r.path),
            };
            if !matches!(kind, Kind::Image | Kind::Video | Kind::Document | Kind::Audio) || hint.is_some_and(|h| h != kind) {
                return None;
            }
            let lex = lexical(query, &row_text(&r)).clamp(0.0, 1.0);
            Some(Cand { row: r, kind, lex })
        })
        .collect();
    // Lexical order, ties broken by recency (newer first).
    cands.sort_by(|a, b| b.lex.total_cmp(&a.lex).then(b.row.id.cmp(&a.row.id)));
    cands.truncate(cfg.search_rerank_top.max(limit));
    if cands.is_empty() {
        return Ok(vec![]);
    }

    // (1) listwise: one choice question over all candidates, forward + reversed order
    //     (cancels the small model's position bias). Chunks of 40 options.
    let list_scores = std::thread::scope(|s| -> Result<Vec<f32>> {
        let fwd = s.spawn(|| listwise(cfg, model, &cands, query, false));
        let rev = listwise(cfg, model, &cands, query, true)?;
        let fwd = fwd.join().unwrap()?;
        Ok(fwd.iter().zip(rev.iter()).map(|(a, b)| (a + b) / 2.0).collect())
    })?;
    let lmax = list_scores.iter().cloned().fold(1e-6, f32::max);

    // (2) pointwise yes/no per file (looks at a fresh thumbnail when enabled), in parallel.
    let point = Mutex::new(vec![0f32; cands.len()]);
    let next = AtomicUsize::new(0);
    let workers = (cfg.model.parallel.max(1) as usize).min(cands.len());
    let first_err = Mutex::new(None::<anyhow::Error>);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(c) = cands.get(i) else { break };
                match judge(cfg, model, &c.row, c.kind, query) {
                    Ok(m) => point.lock().unwrap()[i] = m,
                    Err(e) => {
                        first_err.lock().unwrap().get_or_insert(e);
                    }
                }
            });
        }
    });
    if let Some(e) = first_err.into_inner().unwrap() {
        if point.lock().unwrap().iter().all(|x| *x == 0.0) {
            return Err(e);
        }
    }
    let point = point.into_inner().unwrap();

    let mut hits: Vec<Hit> = cands
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let m = 0.5 * list_scores[i] / lmax + 0.5 * point[i];
            Hit {
                path: c.row.path.display().to_string(),
                score: 0.65 * m + 0.35 * c.lex,
                model: m,
                lexical: c.lex,
                kind: c.kind.as_str().into(),
                date: c.row.capture_date.clone(),
            }
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.retain(|h| h.model >= 0.3 || h.lexical >= 0.6);
    hits.truncate(limit);
    Ok(hits)
}

/// Probability mass the model puts on each candidate when asked to pick the best match.
fn listwise(cfg: &Config, model: &ModelManager, cands: &[Cand], query: &str, reverse: bool) -> Result<Vec<f32>> {
    let mut out = vec![0f32; cands.len()];
    let mut idx: Vec<usize> = (0..cands.len()).collect();
    if reverse {
        idx.reverse();
    }
    for chunk in idx.chunks(40) {
        let mut keys: Vec<String> = Vec::new();
        let opts: Vec<(String, Option<String>)> = chunk
            .iter()
            .map(|&i| {
                let c = &cands[i];
                let mut k = display_stem(&c.row);
                while keys.contains(&k) {
                    k.push('′');
                }
                keys.push(k.clone());
                let text: String = c.row.ocr_text.as_deref().unwrap_or("").replace('\n', " / ").chars().take(40).collect();
                let desc = if text.is_empty() { c.kind.as_str().to_string() } else { text };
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

/// Model relevance 0..1 for one file, inferred now (no stored summary / embedding).
fn judge(cfg: &Config, model: &ModelManager, row: &FileRow, kind: Kind, query: &str) -> Result<f32> {
    let name = row.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut ocr: String = row.ocr_text.clone().unwrap_or_default();
    let mut files = Vec::new();
    let want_ocr = !cfg.store_ocr_text && ocr.is_empty();
    // Images only help where there is no text to go on.
    if (cfg.search_use_images && ocr.trim().is_empty()) || want_ocr {
        let mut c = cfg.clone();
        c.video_frames = 2;
        c.model.max_images = 2;
        if let Ok(v) = namer::visual(&c, &row.path, kind, 448, want_ocr) {
            if want_ocr {
                ocr = namer::ocr_join(&v.ocr, 1200);
            }
            if cfg.search_use_images {
                files = v.images.iter().filter_map(|p| media::data_url_jpeg(p).ok()).collect();
            }
        }
    }
    let ocr: String = ocr.replace('\n', " / ").chars().take(600).collect();
    let state = format!(
        "File name: {name}\nType: {}\nText in file: {}",
        kind.as_str(),
        if ocr.is_empty() { "(none)" } else { &ocr }
    );
    let req = request(
        json!(state),
        &files,
        vec![(
            "m".into(),
            Q::Noul(format!(
                "Is this the file the user is looking for with the search \"{query}\"? / 検索「{query}」で探しているファイルはこれですか？"
            )),
        )],
    );
    let a = namer::with_image_fallback(cfg, model, &req)?;
    Ok(a.noul("m").unwrap_or(0.0) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lex() {
        assert!(lexical("請求書 amazon", "2026-11-29_請求書_Amazon.png") > 0.9);
        assert!(lexical("猫の写真", "2026-01-01_動物_ねこ.jpg") < 0.3);
        assert!(lexical("領収書", "ご領収書 株式会社") > 0.5);
        assert_eq!(terms("スターバックスのレシート"), vec!["スターバックス", "レシート"]);
        assert_eq!(terms("ランチの約束をしたチャット"), vec!["ランチ", "約束", "チャット"]);
        assert!(lexical("スターバックスのレシート", "スターバックス コーヒー 渋谷") > 0.5);
    }
}
