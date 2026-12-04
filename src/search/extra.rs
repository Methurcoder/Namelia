use super::{match_text, normalize_match_text, phrase_index, terms, Hit, IndexedRow};
use crate::document::ext_lower;
use regex::Regex;
use std::borrow::Cow;
use std::cmp::Ordering as CmpOrdering;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use unicode_normalization::char::canonical_combining_class;

const LOG_EXTS: &[&str] = &["log", "out", "err", "trace", "jsonl", "ndjson"];
const TEXT_EXTS: &[&str] = &["txt", "md", "csv", "tsv"];
const CHUNK_BYTES: u64 = 32 * 1024;
const SNIPPET_CHARS: usize = 240;
const EXACT_SCORE: f32 = 0.99;
const TYPE_SCORE: f32 = 0.78;
const WORD_SCORE: f32 = 0.89;
const NUMERICAL_SCORE: f32 = 0.95;
const OOM_SCORE: f32 = 0.96;
const OOM_ALIASES: &[&str] = &["out of memory", "cannot allocate memory", "memoryerror"];
const NUMERICAL_ALIASES: &[&str] = &[
    "expected vs actual", "max abs error", "tolerance exceeded", "exceeded tolerance",
    "numerical mismatch", "numeric mismatch", "数値不一致",
];

pub(super) struct ExtraQuery {
    phrase: String,
    words: Vec<String>,
    extension: Option<String>,
    log: bool,
    numerical: bool,
    oom: bool,
    overlap: usize,
}

struct Evidence {
    words: Vec<bool>,
    oom_alias: bool,
    numerical_alias: bool,
}

struct Candidate<'a> {
    entry: &'a IndexedRow,
    path: Cow<'a, str>,
    ceiling: f32,
    scan_body: bool,
}

impl ExtraQuery {
    pub(super) fn new(query: &str) -> Self {
        let phrase = match_text(query);
        let extension = query_extension(&phrase).map(str::to_owned);
        let tokens = terms(&phrase);
        let log = tokens.iter().any(|s| matches!(s.as_str(), "log" | "logs" | "ログ" | "ログファイル" | "stdout" | "stderr"))
            || mentions_japanese_log(&phrase);
        let numerical = numerical_intent(&phrase);
        let words: Vec<_> = tokens.into_iter().filter(|word| {
            word.chars().count() >= 2
                && extension.as_ref() != Some(word)
                && !matches!(word.as_str(), "log" | "logs" | "ログ" | "ログファイル" | "ファイル" | "file" | "files")
        }).collect();
        let oom = words.iter().any(|word| word == "oom");
        let overlap = words.iter().map(String::len)
            .chain(OOM_ALIASES.iter().chain(NUMERICAL_ALIASES).map(|alias| alias.len()))
            .max().unwrap_or_default() + SNIPPET_CHARS * 4;
        Self { phrase, words, extension, log, numerical, oom, overlap }
    }

    fn candidate<'a>(&self, entry: &'a IndexedRow) -> Option<Candidate<'a>> {
        let ext = ext_lower(&entry.path).unwrap_or_default();
        let log_file = LOG_EXTS.contains(&ext.as_str());
        let exact = !self.phrase.is_empty()
            && [&entry.match_name, &entry.match_stem, &entry.match_original].contains(&&self.phrase);
        if self.extension.as_ref().is_some_and(|e| *e != ext) && !exact {
            return None;
        }
        let scan_body = !exact && !self.words.is_empty() && (log_file || TEXT_EXTS.contains(&ext.as_str()));
        let ceiling = if exact {
            EXACT_SCORE
        } else if scan_body {
            self.body_score_ceiling()
        } else if self.words.is_empty() && (self.extension.is_some() || (self.log && log_file)) {
            TYPE_SCORE
        } else {
            self.score(&entry.match_name, &mut self.evidence(), true, true).0
        };
        (ceiling > 0.0).then(|| Candidate { entry, path: entry.path.to_string_lossy(), ceiling, scan_body })
    }

    fn evidence(&self) -> Evidence {
        Evidence { words: vec![false; self.words.len()], oom_alias: false, numerical_alias: false }
    }

    fn hit(&self, cand: Candidate<'_>, cancel: &AtomicBool, progress: &mut impl FnMut()) -> Option<Hit> {
        let entry = cand.entry;
        if cancel.load(Ordering::Relaxed) || !std::fs::symlink_metadata(&entry.path).ok()?.is_file() {
            return None;
        }
        let mut score = cand.ceiling;
        let mut snippet = None;
        if cand.scan_body {
            let mut evidence = self.evidence();
            score = self.score(&entry.match_name, &mut evidence, true, true).0;
            if score < cand.ceiling {
                let hit = File::open(&entry.path).ok().and_then(|file| {
                    self.search_body(&mut BufReader::new(file), evidence, score, cancel, progress)
                });
                if let Some((body_score, text)) = hit {
                    score = body_score;
                    snippet = Some(text);
                }
            }
        }
        (score > 0.0).then(|| Hit {
            path: cand.path.into_owned(), score, model: 0.0, lexical: score,
            kind: "other".into(), date: entry.capture_date.clone(), weak: false, snippet,
        })
    }

    pub(super) fn search<'a>(
        &self,
        entries: impl IntoIterator<Item = &'a IndexedRow>,
        ordinary: &[Hit],
        limit: usize,
        cancel: &AtomicBool,
        mut progress: impl FnMut(&[Hit], usize, usize),
    ) -> Vec<Hit> {
        let mut candidates: Vec<_> = entries.into_iter().take_while(|_| !cancel.load(Ordering::Relaxed))
            .filter_map(|entry| self.candidate(entry)).collect();
        candidates.sort_by(|a, b| compare_rank(a.ceiling, &a.path, b.ceiling, &b.path));
        let total = candidates.len();
        let ordinary_floor = (ordinary.len() >= limit)
            .then(|| ordinary.iter().map(|hit| hit.score).fold(f32::INFINITY, f32::min));
        let mut hits: Vec<Hit> = Vec::new();
        if total > 0 {
            progress(&hits, 0, total);
        }
        for (done, cand) in candidates.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) || ordinary_floor.is_some_and(|floor| cand.ceiling <= floor)
                || (hits.len() == limit && hits.last().is_some_and(|last| {
                    !compare_rank(cand.ceiling, &cand.path, last.score, &last.path).is_lt()
                }))
            {
                break;
            }
            let Some(hit) = self.hit(cand, cancel, &mut || progress(&hits, done, total)) else {
                continue;
            };
            let pos = hits.partition_point(|earlier| !compare_rank(earlier.score, &earlier.path, hit.score, &hit.path).is_gt());
            if pos < limit {
                hits.insert(pos, hit);
                hits.truncate(limit);
            }
        }
        hits
    }

    fn score(&self, text: &str, evidence: &mut Evidence, left_end: bool, right_end: bool) -> (f32, Option<usize>) {
        let oom_at = self.oom.then(|| OOM_ALIASES.iter().find_map(|alias| text.find(alias))).flatten();
        let numerical_at = self.numerical.then(|| NUMERICAL_ALIASES.iter().find_map(|alias| text.find(alias))).flatten();
        evidence.oom_alias |= oom_at.is_some();
        evidence.numerical_alias |= numerical_at.is_some();
        let mut word_at = None;
        for (word, seen) in self.words.iter().zip(&mut evidence.words).filter(|(_, seen)| !**seen) {
            if let Some(at) = phrase_index(text, word, left_end, right_end) {
                *seen = true;
                word_at = Some(at);
            }
        }
        let words_match = !self.words.is_empty() && self.words.iter().zip(&evidence.words)
            .all(|(word, seen)| *seen || (word == "oom" && evidence.oom_alias));
        if evidence.oom_alias && words_match {
            (OOM_SCORE, oom_at.or(word_at))
        } else if evidence.numerical_alias {
            (NUMERICAL_SCORE, numerical_at)
        } else if words_match {
            (WORD_SCORE, word_at)
        } else {
            (0.0, None)
        }
    }

    fn body_score_ceiling(&self) -> f32 {
        if self.oom { OOM_SCORE } else if self.numerical { NUMERICAL_SCORE } else { WORD_SCORE }
    }

    fn search_body(
        &self,
        reader: &mut impl BufRead,
        mut evidence: Evidence,
        mut best_score: f32,
        cancel: &AtomicBool,
        progress: &mut impl FnMut(),
    ) -> Option<(f32, String)> {
        let ceiling = self.body_score_ceiling();
        let mut bytes = Vec::new();
        let mut window = String::new();
        let mut at_line_start = true;
        let mut gap = false;
        let mut best = None;
        while best_score < ceiling && !cancel.load(Ordering::Relaxed) {
            progress();
            if cancel.load(Ordering::Relaxed) { break; }
            let read = reader.by_ref().take(CHUNK_BYTES).read_until(b'\n', &mut bytes).ok()?;
            if bytes.is_empty() { break; }
            if bytes.contains(&0) { return None; }
            let complete = (read as u64) < CHUNK_BYTES || bytes.ends_with(b"\n");
            let end = if complete { bytes.len() } else { stable_utf8_prefix(&bytes) };
            let raw = String::from_utf8_lossy(&bytes[..end]);
            let fragment = normalize_match_text(&raw);
            let separator = gap || fragment.starts_with(char::is_whitespace);
            let compact = fragment.split_whitespace().collect::<Vec<_>>().join(" ");
            let clean_start = window.is_empty() && at_line_start;
            if separator && !window.is_empty() && !compact.is_empty() {
                window.push(' ');
            }
            let previous = window.len();
            window.push_str(&compact);
            gap = fragment.ends_with(char::is_whitespace) || (compact.is_empty() && separator);
            let (score, offset) = self.score(&window, &mut evidence, at_line_start, complete || gap);
            if let Some(offset) = offset.filter(|_| score > best_score) {
                let raw = raw.trim();
                let snippet = if (clean_start || offset >= previous) && raw.chars().take(SNIPPET_CHARS + 1).count() <= SNIPPET_CHARS {
                    raw.to_owned()
                } else {
                    let start = window.floor_char_boundary(offset.saturating_sub(60));
                    window[start..].trim_start().chars().take(SNIPPET_CHARS).collect()
                };
                best = Some((score, snippet));
                best_score = score;
            }
            bytes.drain(..end);
            if complete {
                window.clear();
                at_line_start = true;
                gap = false;
            } else if window.len() > self.overlap {
                let keep = window.floor_char_boundary(window.len() - self.overlap);
                window.drain(..keep);
                at_line_start = false;
            }
        }
        best
    }
}

fn compare_rank(score: f32, path: &str, other_score: f32, other_path: &str) -> CmpOrdering {
    other_score.total_cmp(&score).then_with(|| path.cmp(other_path))
}

fn stable_utf8_prefix(bytes: &[u8]) -> usize {
    let last_start = bytes.iter().rposition(|byte| byte & 0b1100_0000 != 0b1000_0000).unwrap_or(0);
    let valid_end = match std::str::from_utf8(&bytes[last_start..]) {
        Err(error) if error.error_len().is_none() => last_start,
        _ => bytes.len(),
    };
    // Keep the UTF-8 tail, plus its normalization context, for the next fragment.
    if let Cow::Borrowed(text) = String::from_utf8_lossy(&bytes[..valid_end]) {
        return text.char_indices().rev().skip(2)
            .find(|&(offset, ch)| offset > 0 && canonical_combining_class(ch) == 0)
            .map_or(valid_end, |(offset, _)| offset);
    }
    valid_end
}

fn query_extension(query: &str) -> Option<&str> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| Regex::new(r"(?:^|[\s「(])\.([a-z0-9]{1,12})(?:$|[^a-z0-9])").unwrap());
    pattern.captures(query)?.get(1).map(|m| m.as_str())
}

fn mentions_japanese_log(query: &str) -> bool {
    query.match_indices("ログ").any(|(i, word)| {
        let left = &query[..i];
        let right = &query[i + word.len()..];
        !left.ends_with("カタ") && !left.ends_with('ブ') && !right.starts_with("イン") && !right.starts_with("アウト")
    })
}

fn numerical_intent(query: &str) -> bool {
    query.contains("計算") && ["ズレ", "ずれ", "不一致", "誤差"].iter().any(|word| query.contains(word))
}

#[cfg(any(feature = "gui", test))]
pub(super) fn expansion_intent(query: &str, media_selected: bool) -> (bool, bool) {
    static FILES: OnceLock<Regex> = OnceLock::new();
    static EXTRAS: OnceLock<Regex> = OnceLock::new();
    let query = match_text(query);
    let files = FILES.get_or_init(|| Regex::new(r"\bfiles?\b").unwrap());
    let extras = EXTRAS.get_or_init(|| Regex::new(r"\b(?:logs?|stdout|stderr|oom|trace|jsonl|ndjson|csv)\b").unwrap());
    let include_other_extensions = mentions_japanese_log(&query) || extras.is_match(&query)
        || query_extension(&query).is_some() || numerical_intent(&query);
    let include_files = query.contains("ファイル") || files.is_match(&query) || (media_selected && include_other_extensions);
    (include_files, include_other_extensions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn scan(query: &ExtraQuery, reader: &mut impl BufRead, cancel: &AtomicBool) -> Option<(f32, String)> {
        query.search_body(reader, query.evidence(), 0.0, cancel, &mut || {})
    }

    #[test]
    fn ordinary_log_match_stops_before_large_tail_and_still_finds_late_match() {
        let noise = "worker still running\n".repeat(200_000);
        let contents = format!("release finished\n{noise}");
        let mut early = Cursor::new(contents.as_bytes());
        let cancel = AtomicBool::new(false);
        let query = ExtraQuery::new("release finished");
        assert_eq!(scan(&query, &mut early, &cancel), Some((WORD_SCORE, "release finished".into())));
        assert_eq!(early.position(), "release finished\n".len() as u64);
        let mut buffered = BufReader::new(Cursor::new(contents.as_bytes()));
        assert_eq!(scan(&query, &mut buffered, &cancel), Some((WORD_SCORE, "release finished".into())));
        assert_eq!(buffered.get_ref().position(), buffered.capacity() as u64);

        let contents = format!("{noise}release finished\n");
        let mut late = Cursor::new(contents.as_bytes());
        assert_eq!(scan(&query, &mut late, &cancel), Some((WORD_SCORE, "release finished".into())));
        assert_eq!(late.position(), contents.len() as u64);
    }

    #[test]
    fn higher_scoring_error_aliases_can_replace_ordinary_and_numerical_matches() {
        let cancel = AtomicBool::new(false);
        let query = ExtraQuery::new("OOM 計算 不一致");
        let mut log = Cursor::new("OOM 計算 不一致\nmax abs error\n計算 不一致: out of memory\nunread\n");
        assert_eq!(scan(&query, &mut log, &cancel), Some((OOM_SCORE, "計算 不一致: out of memory".into())));
        assert!(log.position() < log.get_ref().len() as u64);
    }

    #[test]
    fn terms_cross_lines_and_utf8_chunk_edges_without_inventing_ascii_boundaries() {
        let cancel = AtomicBool::new(false);
        let query = ExtraQuery::new("worker 再起動");
        let text = format!("worker started\n{} 再起動に成功\n", "x".repeat(CHUNK_BYTES as usize - 2));
        let (_, snippet) = scan(&query, &mut Cursor::new(text), &cancel).unwrap();
        assert!(snippet.contains("再起動に成功"));
        assert!(!snippet.contains('\u{fffd}'));

        let query = ExtraQuery::new("router");
        let text = format!("{} router42\n", "x".repeat(CHUNK_BYTES as usize - 7));
        assert_eq!(scan(&query, &mut Cursor::new(text), &cancel), None);
        let text = format!("{} router\n", "x".repeat(CHUNK_BYTES as usize - 4));
        assert!(scan(&query, &mut Cursor::new(text), &cancel).unwrap().1.contains("router"));
    }

    #[test]
    fn cancellation_is_checked_between_fragments_of_a_long_line() {
        let cancel = AtomicBool::new(false);
        let query = ExtraQuery::new("release finished");
        let mut log = Cursor::new(format!("{} release finished", "x".repeat(CHUNK_BYTES as usize * 8)));
        let mut fragments = 0;
        let mut progress = || {
            fragments += 1;
            if fragments == 2 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        assert_eq!(query.search_body(&mut log, query.evidence(), 0.0, &cancel, &mut progress), None);
        assert_eq!(log.position(), CHUNK_BYTES);
    }
}

pub(super) fn merge(mut ordinary: Vec<Hit>, extras: &[Hit], limit: usize) -> Vec<Hit> {
    if !extras.is_empty() {
        ordinary.extend_from_slice(extras);
        ordinary.sort_by(|a, b| b.score.total_cmp(&a.score));
        ordinary.truncate(limit);
    }
    ordinary
}
