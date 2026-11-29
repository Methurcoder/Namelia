//! Supervised fine-tuning data. Collected locally from user behaviour:
//!   * a user renames an auto-named file      -> correct name label (+ OCR-line importance labels)
//!   * a user restores an auto-name           -> rejected candidate
//!   * a user opens a search hit              -> relevant; hits ranked above it -> weak negatives
//! Exported as JSONL in the d1 `/v1/systemone` question format (state, files, questions, answers).
//! No training is run automatically.
use crate::db::Db;
use crate::fsutil::nfc;
use anyhow::Result;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

fn key(s: &str) -> String {
    nfc(s).to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Number of meaningful character bigrams shared by two keys (ignores long-vowel marks and kana-only pairs).
fn shared_bigrams(a: &str, b: &str) -> usize {
    let hira = |c: char| ('\u{3040}'..='\u{309f}').contains(&c);
    let bg = |s: &str| -> std::collections::HashSet<(char, char)> {
        let c: Vec<char> = s.chars().collect();
        c.windows(2)
            .map(|w| (w[0], w[1]))
            .filter(|(x, y)| *x != 'ー' && *y != 'ー' && !(hira(*x) && hira(*y)))
            .collect()
    };
    bg(a).intersection(&bg(b)).count()
}

pub fn export(db: &Db, out: &Path) -> Result<usize> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(out)?);
    let mut n = 0;
    for (task, p) in db.feedback()? {
        match task.as_str() {
            "naming" => {
                let ctx = &p["ctx"];
                let ocr: Vec<String> = ctx["ocr"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                let mut cands: Vec<String> = ctx["candidates"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                let file = p["file"].clone();
                if let Some(user) = p["user_name"].as_str() {
                    // Strip a leading date the user kept.
                    let label = regex::Regex::new(r"^\d{4}-\d{2}-\d{2}_").unwrap().replace(user, "").to_string();
                    let label = cands.iter().find(|c| key(c) == key(&label)).cloned()
                        .unwrap_or_else(|| {
                            cands.push(label.clone());
                            label
                        });
                    let criteria: serde_json::Map<String, Value> = cands.iter().map(|c| (c.clone(), Value::Null)).collect();
                    writeln!(
                        f,
                        "{}",
                        json!({
                            "task": "naming/choose",
                            "file": file,
                            "state": format!("Category / 種類: {}\n", ctx["category"].as_str().unwrap_or("")),
                            "questions": {"name": {"type": "choice", "instructions": "Which is the best, most specific filename for this file? / このファイルに最も適した具体的なファイル名はどれですか？", "criteria": criteria}},
                            "answers": {"name": label},
                        })
                    )?;
                    n += 1;
                    // A conversation title describes the screen as a whole.
                    if ctx["category"] != "chat" && !ocr.is_empty() {
                        let lk = key(&label);
                        let mut qs = serde_json::Map::new();
                        let mut ans = serde_json::Map::new();
                        for (i, l) in ocr.iter().enumerate() {
                            let k = key(l);
                            let level = if !k.is_empty() && (lk.contains(&k) || (k.chars().count() >= 4 && k.contains(&lk))) {
                                3
                            } else if shared_bigrams(&k, &lk) >= 1 {
                                2 // shares a word with the user's name (e.g. 渋谷)
                            } else {
                                0
                            };
                            qs.insert(format!("l{i}"), json!({"type": "score", "instructions": format!("How important is line [{}] \"{l}\" for naming this file?", i + 1), "criteria": ["noise", "minor detail", "useful keyword", "main title or subject"]}));
                            ans.insert(format!("l{i}"), json!(level));
                        }
                        // A new title with no matching lines does not establish their importance.
                        if !ans.values().any(|level| level.as_u64().unwrap_or(0) > 0) {
                            continue;
                        }
                        let state: String = std::iter::once("Text found in the file by OCR:".to_string())
                            .chain(ocr.iter().enumerate().map(|(i, l)| format!("[{}] {l}", i + 1)))
                            .collect::<Vec<_>>()
                            .join("\n");
                        writeln!(f, "{}", json!({"task": "naming/ocr_importance", "state": state, "questions": qs, "answers": ans}))?;
                        n += 1;
                    }
                } else if let Some(rej) = p["rejected"].as_str() {
                    writeln!(f, "{}", json!({"task": "naming/rejected", "file": file, "candidates": cands, "rejected": rej}))?;
                    n += 1;
                }
            }
            "search" => {
                let q = p["query"].as_str().unwrap_or("");
                let mk = |path: &str, level: u8| {
                    json!({
                        "task": "search/relevance",
                        "file": path,
                        "query": q,
                        "questions": {"relevance": {"type": "score", "instructions": format!("How well does this file match the search \"{q}\"?"), "criteria": ["unrelated", "loosely related", "relevant", "exactly what the user is looking for"]}},
                        "answers": {"relevance": level},
                    })
                };
                if let Some(o) = p["opened"].as_str() {
                    writeln!(f, "{}", mk(o, 3))?;
                    n += 1;
                }
                for s in p["skipped"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
                    writeln!(f, "{}", mk(s, 1))?;
                    n += 1;
                }
            }
            _ => {}
        }
    }
    f.flush()?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_semantic_names_without_false_ocr_labels() -> Result<()> {
        let db = Db::open(Path::new(":memory:"))?;
        db.add_feedback("naming", &json!({
            "ctx": {"category": "chat", "ocr": ["ユイ チャット起動"], "candidates": ["チャット", "ユイとのチャット"]},
            "user_name": "2026-11-23_ユイとの チャット",
        }))?;
        db.add_feedback("naming", &json!({
            "ctx": {"category": "screenshot", "ocr": ["おはよう"], "candidates": ["スクショ", "おはよう"]},
            "user_name": "チャット",
        }))?;
        let out = tempfile::NamedTempFile::new()?;
        assert_eq!(export(&db, out.path())?, 2);
        for line in std::fs::read_to_string(out.path())?.lines() {
            let v: Value = serde_json::from_str(line)?;
            assert_eq!(v["task"], "naming/choose");
            let answer = v["answers"]["name"].as_str().unwrap();
            assert!(v["questions"]["name"]["criteria"].get(answer).is_some());
        }
        Ok(())
    }
}
