use super::scheduler::VisualScheduler;
use super::{visual_subject, Cand, Hit, ProgressEmitter, SearchUpdate};
use crate::config::Config;
use crate::media;
use crate::model::{request, ModelManager, Q};
use crate::namer;
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const ACCEPT: f32 = 0.88;

#[derive(Clone, Copy)]
pub(super) struct Appearance {
    person: &'static str,
    white_hair: bool,
}

impl Appearance {
    /// Use the focused questions only when they express the entire query.
    /// Descriptions such as "girl holding a red umbrella" still use the general search.
    pub(super) fn from_query(query: &str) -> Option<Self> {
        let subject = visual_subject(query)
            .or_else(|| query.strip_suffix("のイラスト").or_else(|| query.strip_suffix("の絵")))
            .unwrap_or(query)
            .trim();
        let (person, white_hair) = match subject {
            "少女" | "女の子" | "girl" | "a girl" | "anime girl" => ("a girl", false),
            "女性" | "女の人" | "女性キャラクター" | "woman" | "a woman" | "female character" => ("a woman or girl", false),
            "少年" | "男の子" | "boy" | "a boy" | "anime boy" => ("a boy", false),
            "男性" | "男の人" | "man" | "a man" | "male character" => ("a man or boy", false),
            "人物" | "人物画" | "person" | "a person" => ("a person", false),
            "白髪の少女" | "銀髪の少女" | "白髪の女の子" | "銀髪の女の子"
            | "white-haired girl" | "silver-haired girl" | "white-haired anime girl" | "silver-haired anime girl" => ("a girl", true),
            "白髪の女性" | "銀髪の女性" | "白髪の女の人" | "銀髪の女の人"
            | "白髪の女性キャラクター" | "銀髪の女性キャラクター"
            | "white-haired woman" | "silver-haired woman" | "woman with white hair" | "woman with silver hair" => ("a woman or girl", true),
            _ => return None,
        };
        Some(Self { person, white_hair })
    }

    fn judge(&self, cfg: &Config, model: &ModelManager, cand: &Cand, cancel: &AtomicBool) -> Result<Option<f32>> {
        if cancel.load(Ordering::Relaxed) { return Ok(None); }
        let mut scan = cfg.clone();
        scan.video_frames = 2;
        scan.model.max_images = 2;
        let Ok(visual) = namer::visual(&scan, &cand.entry.path, cand.entry.kind, 448, false) else {
            return Ok(None);
        };
        let images: Vec<_> = visual.images.iter().filter_map(|p| media::data_url_jpeg(p).ok()).collect();
        if images.is_empty() || cancel.load(Ordering::Relaxed) { return Ok(None); }

        let ask = |question| -> Result<Option<f32>> {
            let req = request(serde_json::json!("Media type: image"), &images, vec![("m".into(), Q::Noul(question))]);
            Ok(namer::with_image_fallback(cfg, model, &req)?.noul("m").map(|p| p as f32))
        };
        let Some(presence) = ask(format!(
            "Does this image or illustration show {}? Ignore words that only mention the subject.",
            self.person
        ))? else { return Ok(None); };
        if !self.white_hair || presence < ACCEPT {
            return Ok(Some(presence));
        }
        if cancel.load(Ordering::Relaxed) { return Ok(None); }
        Ok(ask("Does the person or character in this image have white or silver hair?".into())?
            .map(|hair| presence.min(hair)))
    }

    pub(super) fn hit(&self, cfg: &Config, model: &ModelManager, cand: Cand, cancel: &AtomicBool) -> Result<Option<Hit>> {
        Ok(self.judge(cfg, model, &cand, cancel)?.filter(|score| *score >= ACCEPT)
            .map(|score| cand.hit(score, score < 0.93)))
    }

    pub(super) fn search<F: FnMut(SearchUpdate)>(
        &self,
        cfg: &Config,
        model: &ModelManager,
        cands: &[Cand],
        scheduler: &Mutex<VisualScheduler>,
        budget: usize,
        limit: usize,
        cancel: &AtomicBool,
        emitter: &mut ProgressEmitter<F>,
    ) -> Vec<Hit> {
        let total = budget.min(scheduler.lock().unwrap().remaining());
        if total == 0 || cancel.load(Ordering::Relaxed) { return vec![]; }
        super::trace_search("appearance", 0, total, cands.len());
        update(emitter, &[], 0, total, true);
        let workers = (cfg.model.parallel.max(1) as usize).min(total);
        let mut hits = Vec::new();

        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            for _ in 0..workers {
                let tx = tx.clone();
                scope.spawn(move || loop {
                    if cancel.load(Ordering::Relaxed) { break; }
                    let Some(idx) = scheduler.lock().unwrap().next_candidate() else { break };
                    let hit = self.hit(cfg, model, cands[idx].clone(), cancel).ok().flatten();
                    scheduler.lock().unwrap().record_outcome(idx, hit.is_some());
                    if tx.send(hit).is_err() { break; }
                });
            }
            drop(tx);
            for (done, hit) in rx.into_iter().enumerate() {
                let first_detection = hits.is_empty() && hit.is_some();
                if let Some(hit) = hit {
                    hits.push(hit);
                    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
                    hits.truncate(limit);
                }
                if !cancel.load(Ordering::Relaxed) && (first_detection || emitter.is_due()) {
                    update(emitter, &hits, done + 1, total, first_detection);
                }
            }
        });
        hits
    }
}

fn update<F: FnMut(SearchUpdate)>(emitter: &mut ProgressEmitter<F>, hits: &[Hit], done: usize, total: usize, force: bool) {
    emitter.emit(SearchUpdate {
        hits: hits.to_vec(),
        stage: format!("画像の内容を確認中… ({done}/{total})"),
        done,
        total,
    }, force);
}

#[cfg(test)]
pub(super) fn candidates(cands: &[Cand], budget: usize) -> Vec<usize> {
    ordered_candidates(cands, budget / 3, budget)
}

#[cfg(test)]
pub(super) fn ordered_candidates(cands: &[Cand], preferred: usize, budget: usize) -> Vec<usize> {
    use super::visual_kind;
    use std::collections::HashMap;
    use std::path::Path;
    let mut selected = Vec::new();
    let mut used = vec![false; cands.len()];
    for (idx, cand) in cands.iter().enumerate() {
        if selected.len() == preferred { break; }
        if visual_kind(cand.entry.kind)
            && (cand.exact > 0 || cand.lex >= 0.25 || cand.similarity.is_some_and(|s| s >= 0.82))
        {
            selected.push(idx);
            used[idx] = true;
        }
    }
    let mut by_folder: HashMap<Option<&Path>, Vec<usize>> = HashMap::new();
    for (idx, cand) in cands.iter().enumerate() {
        if visual_kind(cand.entry.kind) && !used[idx] {
            by_folder.entry(cand.entry.path.parent()).or_default().push(idx);
        }
    }
    // Sample from multiple folders and across their age range. Unnamed images
    // otherwise tie on metadata and the newest shots hide older matches.
    let mut folders: Vec<_> = by_folder.into_values().collect();
    folders.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a[0].cmp(&b[0])));
    let distribution = [(1, 2), (0, 1), (1, 1), (1, 4), (3, 4), (1, 8), (3, 8), (5, 8), (7, 8)];
    for (num, den) in distribution {
        for entries in &folders {
            if selected.len() == budget { return selected; }
            let idx = entries[(entries.len() - 1) * num / den];
            if !used[idx] {
                used[idx] = true;
                selected.push(idx);
            }
        }
    }
    for entries in folders.iter() {
        for &idx in entries {
            if selected.len() == budget { return selected; }
            if !used[idx] {
                used[idx] = true;
                selected.push(idx);
            }
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::tests::image_row;
    use std::path::Path;
    use std::sync::Arc;

    #[test]
    fn appearance_queries_keep_unrecognized_constraints() {
        assert_eq!(Appearance::from_query("少女").unwrap().person, "a girl");
        assert!(Appearance::from_query("白髪の女性のイラスト").unwrap().white_hair);
        assert!(Appearance::from_query("silver-haired anime girl").unwrap().white_hair);
        assert!(Appearance::from_query("傘を持った少女").is_none());
    }

    #[test]
    fn candidate_selection_does_not_exclude_older_images_or_small_folders() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let make = |idx: usize, folder: &Path| {
            let row = image_row(folder, idx as i64, &format!("IMG_{idx:04}.png"), "", None);
            Cand {
                entry: Arc::new(super::super::IndexedRow::from_row(row).unwrap()),
                lex: 0.0, exact: 0, similarity: None, score: 0.0, model: None, visual: true, live: None,
            }
        };
        let cands: Vec<_> = (0..80).map(|i| make(i, if i == 79 { &second } else { &first })).collect();
        let indexes = candidates(&cands, 10);
        assert_eq!(indexes.len(), 10);
        assert!(indexes.contains(&79));
        assert!(indexes.contains(&78));
        assert!(indexes.iter().any(|i| (30..50).contains(i)));
    }
}
