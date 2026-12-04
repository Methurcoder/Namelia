use super::{appearance, apply_d1_score, judge, Cand, Hit, SearchUpdate};
use crate::config::Config;
use crate::media::Kind;
use crate::model::ModelManager;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const IMAGE_BATCH: usize = 40;
const SAVED_SEARCHES: usize = 8;
const SEARCH_TTL: Duration = Duration::from_secs(30 * 60);

pub(super) enum VisualJudge {
    Appearance(appearance::Appearance),
    General { query: String, accept: f32 },
}

impl VisualJudge {
    fn hit(&self, cfg: &Config, model: &ModelManager, mut cand: Cand, cancel: &AtomicBool) -> Result<Option<Hit>> {
        cand.live = None;
        if !cand.is_live() {
            return Ok(None);
        }
        match self {
            Self::Appearance(appearance) => appearance.hit(cfg, model, cand, cancel),
            Self::General { query, accept } => {
                let Some(score) = judge(cfg, model, &cand, query, cancel)? else { return Ok(None); };
                let score = score.clamp(0.0, 1.0);
                if score < *accept {
                    return Ok(None);
                }
                apply_d1_score(&mut cand, Some(score));
                let score = if cand.exact > 0 {
                    0.88 + cand.exact as f32 * 0.045 + cand.score.clamp(0.0, 1.0) * 0.02
                } else {
                    cand.score
                };
                Ok(Some(cand.hit(score, false)))
            }
        }
    }
}

pub(crate) struct VisualPlan {
    candidates: Vec<Cand>,
    judge: VisualJudge,
}

impl VisualPlan {
    pub(super) fn capture(cands: &[Cand], checked: &[usize], judge: VisualJudge) -> Option<Self> {
        let mut used = vec![false; cands.len()];
        for &index in checked {
            used[index] = true;
        }
        let remaining: Vec<_> = cands.iter().zip(used)
            .filter(|(cand, used)| !used && cand.entry.kind == Kind::Image && cand.live != Some(false))
            .map(|(cand, _)| cand.clone())
            .collect();
        if remaining.is_empty() {
            return None;
        }
        let order = appearance::ordered_candidates(&remaining, IMAGE_BATCH / 3, remaining.len());
        let candidates = order.into_iter().map(|i| remaining[i].clone()).collect();
        Some(Self { candidates, judge })
    }

    fn run(&self, cfg: &Config, model: &ModelManager, candidates: &[Cand], cancel: &AtomicBool,
           mut on_update: impl FnMut(SearchUpdate)) -> Result<Vec<Hit>> {
        let total = candidates.len();
        let mut hits = Vec::new();
        let mut first_error = None;
        let mut update = |done| on_update(SearchUpdate {
            hits: Vec::new(),
            stage: format!("画像の内容を確認中… ({done}/{total})"),
            done,
            total,
        });
        update(0);
        let next = AtomicUsize::new(0);
        let workers = (cfg.model.parallel.max(1) as usize).min(total);
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            for _ in 0..workers {
                let tx = tx.clone();
                let next = &next;
                scope.spawn(move || {
                    while !cancel.load(Ordering::Relaxed) {
                        let Some(cand) = candidates.get(next.fetch_add(1, Ordering::Relaxed)) else { break; };
                        if tx.send(self.judge.hit(cfg, model, cand.clone(), cancel)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            let mut last_update = Instant::now();
            for (index, hit) in rx.into_iter().enumerate() {
                match hit {
                    Ok(hit) => hits.extend(hit),
                    Err(error) if first_error.is_none() => first_error = Some(error),
                    Err(_) => {}
                }
                if !cancel.load(Ordering::Relaxed) && last_update.elapsed() >= Duration::from_secs(1) {
                    update(index + 1);
                    last_update = Instant::now();
                }
            }
        });
        if let Some(error) = first_error {
            return Err(error);
        }
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
        Ok(hits)
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct VisualCursor {
    id: String,
    offset: usize,
    remaining: usize,
}

struct SavedSearch {
    id: String,
    touched: Instant,
    cfg: Arc<Config>,
    plan: Arc<VisualPlan>,
}

#[derive(Default)]
pub(crate) struct VisualSearches {
    saved: Mutex<VecDeque<SavedSearch>>,
    serial: AtomicUsize,
}

impl VisualSearches {
    pub(crate) fn start(&self, cfg: Arc<Config>, plan: VisualPlan) -> VisualCursor {
        let now = Instant::now();
        let serial = self.serial.fetch_add(1, Ordering::Relaxed);
        let id = format!("{}-{serial}-{:?}", std::process::id(), SystemTime::now());
        let cursor = VisualCursor { id: id.clone(), offset: 0, remaining: plan.candidates.len() };
        let mut saved = self.saved.lock().unwrap();
        saved.retain(|entry| now.duration_since(entry.touched) < SEARCH_TTL);
        while saved.len() >= SAVED_SEARCHES {
            saved.pop_front();
        }
        saved.push_back(SavedSearch { id, touched: now, cfg, plan: Arc::new(plan) });
        cursor
    }

    pub(crate) fn next(&self, cursor: VisualCursor, model: &ModelManager, cancel: &AtomicBool,
                       on_update: impl FnMut(SearchUpdate)) -> Result<(Vec<Hit>, Option<VisualCursor>)> {
        let (cfg, plan) = {
            let now = Instant::now();
            let mut saved = self.saved.lock().unwrap();
            saved.retain(|entry| now.duration_since(entry.touched) < SEARCH_TTL);
            let i = saved.iter().position(|entry| entry.id == cursor.id)
                .context("追加検索の有効期限が切れました。もう一度検索してください。")?;
            let mut entry = saved.remove(i).unwrap();
            entry.touched = now;
            let data = (Arc::clone(&entry.cfg), Arc::clone(&entry.plan));
            saved.push_back(entry);
            data
        };
        let total = plan.candidates.len();
        anyhow::ensure!(cursor.offset < total, "追加で確認する画像がありません");
        let end = cursor.offset.saturating_add(IMAGE_BATCH).min(total);
        let hits = plan.run(&cfg, model, &plan.candidates[cursor.offset..end], cancel, on_update)?;
        let next = (end < total).then(|| VisualCursor { id: cursor.id, offset: end, remaining: total - end });
        Ok((hits, next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{tests::image_row, IndexedRow};

    #[test]
    fn remaining_images_exclude_checked_candidates_and_split_into_disjoint_batches() {
        let folder = tempfile::tempdir().unwrap();
        let cands: Vec<_> = (1..=85).map(|id| Cand {
            entry: Arc::new(IndexedRow::from_row(
                image_row(folder.path(), id, &format!("IMG_{id:04}.png"), "", None),
            ).unwrap()),
            lex: 0.0,
            exact: 0,
            similarity: None,
            score: 0.0,
            model: None,
            visual: true,
            live: None,
        }).collect();
        let checked = appearance::candidates(&cands, IMAGE_BATCH);
        let checked_ids: std::collections::HashSet<_> = checked.iter().map(|&i| cands[i].entry.id).collect();
        let plan = VisualPlan::capture(&cands, &checked,
            VisualJudge::Appearance(appearance::Appearance::from_query("少女").unwrap())).unwrap();
        let remaining_ids: std::collections::HashSet<_> = plan.candidates.iter().map(|c| c.entry.id).collect();
        assert_eq!(checked_ids.len(), 40);
        assert_eq!(remaining_ids.len(), 45);
        assert!(remaining_ids.is_disjoint(&checked_ids));
        assert_eq!(plan.candidates.chunks(IMAGE_BATCH).map(<[_]>::len).collect::<Vec<_>>(), [40, 5]);
    }
}
