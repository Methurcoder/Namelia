//! Personal search: the visual search opens first the folders where this person's searches usually
//! end, and folders named after what the query asks for. It reads only the local search history
//! (`feedback`, kept while 「名前の修正や検索結果の選択を学習データとして記録する」 is on); nothing is
//! trained or sent anywhere. `NAMELIA_NO_PERSONAL_SEARCH=1` turns it off.

use super::{norm, terms, visual_subject, Cand};
use crate::config::Config;
use crate::db::{now, Db, SearchFind};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Past searches read, newest first.
const RECENT_FINDS: usize = 500;
/// A find this many days old counts half.
const FIND_HALF_WEIGHT_DAYS: f64 = 30.0;
/// A past find whose query asked for the same thing counts this many times more.
const SAME_SUBJECT_BOOST: f32 = 3.0;
/// A folder (or its parent or grandparent) named with every word of the subject counts as this many finds.
const FOLDER_NAME_FINDS: f32 = 4.0;
/// Words that say what kind of file is wanted, not what is in it.
const KIND_WORDS: &[&str] = &[
    "写真", "画像", "動画", "ビデオ", "スクショ", "スクリーンショット", "ファイル", "フォルダ", "photo", "photos",
    "picture", "pictures", "image", "images", "screenshot", "screenshots", "video", "videos", "file", "files", "folder",
];

/// Per folder of `cands`, how many past finds point there (see `VisualScheduler::with_folder_evidence`).
pub(super) fn folder_evidence(cfg: &Config, db: &Db, query: &str, cands: &[Cand]) -> HashMap<PathBuf, f32> {
    if !cfg.collect_feedback || std::env::var_os("NAMELIA_NO_PERSONAL_SEARCH").is_some() {
        return HashMap::new();
    }
    let finds = db.search_finds(RECENT_FINDS).unwrap_or_default();
    evidence(&finds, query, cands.iter().filter_map(|c| c.entry.path.parent()), now())
}

fn evidence<'a>(finds: &[SearchFind], query: &str, folders: impl Iterator<Item = &'a Path>, now: i64) -> HashMap<PathBuf, f32> {
    let folders: HashSet<&Path> = folders.collect();
    let words = subject_words(query);
    let mut out: HashMap<PathBuf, f32> = HashMap::new();
    for find in finds {
        let Some(dir) = find.opened.parent().filter(|dir| folders.contains(dir)) else {
            continue;
        };
        let age_days = (now - find.ts).max(0) as f64 / 86_400.0;
        let recency = (1.0 / (1.0 + age_days / FIND_HALF_WEIGHT_DAYS)) as f32;
        let shared = if words.is_empty() {
            0.0
        } else {
            let past = subject_words(&find.query);
            words.iter().filter(|w| past.contains(w)).count() as f32 / words.len() as f32
        };
        *out.entry(dir.to_path_buf()).or_insert(0.0) += recency * (1.0 + SAME_SUBJECT_BOOST * shared);
    }
    if !words.is_empty() {
        for dir in folders {
            let named = dir
                .ancestors()
                .take(3)
                .filter_map(|a| a.file_name()?.to_str())
                .map(norm)
                .any(|name| words.iter().all(|w| name.contains(w.as_str())));
            if named {
                *out.entry(dir.to_path_buf()).or_insert(0.0) += FOLDER_NAME_FINDS;
            }
        }
    }
    out
}

/// What the query asks for, without words for the kind of file: 「沖縄の夕日の写真」 -> [沖縄, 夕日].
fn subject_words(query: &str) -> Vec<String> {
    let query = query.trim();
    let subject = norm(visual_subject(query).unwrap_or(query));
    let mut words: Vec<String> = Vec::new();
    for word in terms(&subject) {
        if !KIND_WORDS.contains(&word.as_str()) && !words.contains(&word) {
            words.push(word);
        }
    }
    // `terms` drops one-character words, but 「猫」 or 「海」 alone is a real subject.
    let short = subject.trim();
    if words.is_empty() && (1..=3).contains(&short.chars().count()) && !KIND_WORDS.contains(&short) {
        words.push(short.to_owned());
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_800_000_000;

    fn find(query: &str, opened: &str, days_ago: i64) -> SearchFind {
        SearchFind { query: query.into(), opened: PathBuf::from(opened), ts: NOW - days_ago * DAY }
    }

    #[test]
    fn subject_words_drop_kind_words_and_keep_one_character_subjects() {
        assert_eq!(subject_words("沖縄の夕日の写真"), vec!["沖縄", "夕日"]);
        assert_eq!(subject_words("猫の写真"), vec!["猫"]);
        assert_eq!(subject_words("スクショ"), Vec::<String>::new());
        assert_eq!(subject_words("Error dialog screenshot"), vec!["error", "dialog"]);
    }

    #[test]
    fn finds_count_by_recency_and_more_for_the_same_subject() {
        let shots = Path::new("/u/Desktop/Screenshots");
        let camera = Path::new("/u/Pictures/Camera");
        let finds = [
            find("猫の写真", "/u/Pictures/Camera/IMG_1.jpg", 0),
            find("請求書", "/u/Desktop/Screenshots/a.png", 0),
            find("請求書", "/u/Desktop/Screenshots/b.png", 30),
            find("地図", "/u/Elsewhere/c.png", 0),
        ];
        let ev = evidence(&finds, "猫の写真", [shots, camera].into_iter(), NOW);
        assert!((ev[camera] - 4.0).abs() < 1e-4, "same subject today: 1 + 3");
        assert!((ev[shots] - 1.5).abs() < 1e-4, "today 1 + a month ago 0.5");
        assert_eq!(ev.len(), 2, "folders outside the candidates are ignored");
    }

    #[test]
    fn folders_named_after_the_subject_count_without_history() {
        let trip = Path::new("/u/Pictures/2025 沖縄旅行/Day1");
        let other = Path::new("/u/Pictures/Camera");
        let ev = evidence(&[], "沖縄の写真", [trip, other].into_iter(), NOW);
        assert_eq!(ev.get(trip), Some(&FOLDER_NAME_FINDS));
        assert_eq!(ev.get(other), None);
        assert!(evidence(&[], "写真", [trip, other].into_iter(), NOW).is_empty());
    }

    /// Replays real searches from a copy of a Namelia database. For each search that ended on an
    /// image, counts the images the visual search would check before reaching it (d1 finding only
    /// that one), in the even order and with the folder evidence from the searches before it.
    /// Prints numbers only.
    /// `NAMELIA_REPLAY_DB=<copy of namelia.sqlite> NAMELIA_HOME=<scratch> cargo test --release --no-default-features --lib replay_real_searches -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn replay_real_searches() {
        use super::super::{scheduler::VisualScheduler, IndexedRow};
        use std::sync::Arc;
        let Some(path) = std::env::var_os("NAMELIA_REPLAY_DB") else {
            return;
        };
        let db = Db::open(Path::new(&path)).unwrap();
        let mut cands: Vec<Cand> = db
            .all_files()
            .unwrap()
            .into_iter()
            .filter_map(IndexedRow::from_row)
            .filter(|row| row.kind == crate::media::Kind::Image)
            .map(|row| Cand {
                entry: Arc::new(row),
                lex: 0.0,
                exact: 0,
                similarity: None,
                score: 0.0,
                model: None,
                visual: true,
                live: Some(true),
            })
            .collect();
        cands.sort_by(|a, b| b.entry.id.cmp(&a.entry.id));
        let index: HashMap<&Path, usize> = cands.iter().enumerate().map(|(i, c)| (c.entry.path.as_path(), i)).collect();
        let checks_until = |target: usize, ev: &HashMap<PathBuf, f32>| -> usize {
            let mut sched = VisualScheduler::new(&cands, 13).with_folder_evidence(ev);
            let mut n = 0;
            while sched.remaining() > 0 {
                sched.begin_batch(40.min(sched.remaining()));
                while let Some(idx) = sched.next_candidate() {
                    n += 1;
                    if idx == target {
                        return n;
                    }
                    sched.record_outcome(idx, false);
                }
            }
            usize::MAX
        };
        let mut finds = db.search_finds(100_000).unwrap();
        finds.reverse();
        let folders: Vec<&Path> = cands.iter().filter_map(|c| c.entry.path.parent()).collect();
        let (mut even, mut personal, mut missing) = (Vec::new(), Vec::new(), 0);
        for (i, f) in finds.iter().enumerate() {
            let Some(&target) = index.get(f.opened.as_path()) else {
                missing += 1;
                continue;
            };
            let ev = evidence(&finds[..i], &f.query, folders.iter().copied(), f.ts);
            even.push(checks_until(target, &HashMap::new()));
            personal.push(checks_until(target, &ev));
        }
        let folder_count = folders.iter().collect::<HashSet<_>>().len();
        println!("\n{} images in {} folders; {} searches ended on an image still at its path ({} others skipped)", cands.len(), folder_count, even.len(), missing);
        let summary = |v: &[usize]| {
            let mut s = v.to_vec();
            s.sort_unstable();
            let n = s.len().max(1) as f64;
            format!(
                "median {:>5} | mean {:>7.1} | in first 40 {:>2} | within 120 {:>2} | within 400 {:>2}",
                s.get(s.len() / 2).copied().unwrap_or(0),
                s.iter().map(|&x| x as f64).sum::<f64>() / n,
                s.iter().filter(|&&x| x <= 40).count(),
                s.iter().filter(|&&x| x <= 120).count(),
                s.iter().filter(|&&x| x <= 400).count()
            )
        };
        println!("even     {}", summary(&even));
        println!("personal {}", summary(&personal));
        let better = even.iter().zip(&personal).filter(|(e, p)| p < e).count();
        let worse = even.iter().zip(&personal).filter(|(e, p)| p > e).count();
        println!("personal earlier in {better}, later in {worse}, same in {}", even.len() - better - worse);
        for (e, p) in even.iter().zip(&personal) {
            print!("{e}->{p}  ");
        }
        println!();
    }
}
