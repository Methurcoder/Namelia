use super::scheduler::VisualScheduler;
use super::{appearance, apply_d1_score, judge, Cand, Hit, SearchUpdate};
use crate::config::Config;
use crate::model::ModelManager;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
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
                apply_d1_score(&mut cand, Some(score), super::visual_d1_weight(cfg, query));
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
    cands: Vec<Cand>,
    scheduler: Mutex<VisualScheduler>,
    judge: VisualJudge,
}

impl VisualPlan {
    pub(super) fn capture(cands: &[Cand], checked: &[usize], judge: VisualJudge, evidence: &HashMap<PathBuf, f32>) -> Option<Self> {
        let mut scheduler = VisualScheduler::new_images_only(cands, IMAGE_BATCH / 3).with_folder_evidence(evidence);
        scheduler.mark_checked(checked);
        Self::from_scheduler(cands.to_vec(), scheduler, judge)
    }

    pub(super) fn from_scheduler(cands: Vec<Cand>, scheduler: VisualScheduler, judge: VisualJudge) -> Option<Self> {
        (scheduler.remaining() > 0).then(|| Self {
            cands,
            scheduler: Mutex::new(scheduler),
            judge,
        })
    }

    fn run_next_batch(&self, cfg: &Config, model: &ModelManager, batch_size: usize, cancel: &AtomicBool,
                      mut on_update: impl FnMut(SearchUpdate)) -> Result<(Vec<Hit>, usize, usize)> {
        let total = {
            let mut scheduler = self.scheduler.lock().unwrap();
            let total = batch_size.min(scheduler.remaining());
            if total == 0 {
                return Ok((vec![], scheduler.checked_count(), 0));
            }
            scheduler.begin_batch(total);
            total
        };
        let mut hits = Vec::new();
        let mut first_error = None;
        let mut update = |done| on_update(SearchUpdate {
            hits: Vec::new(),
            stage: format!("画像の内容を確認中… ({done}/{total})"),
            done,
            total,
        });
        update(0);
        let workers = (cfg.model.parallel.max(1) as usize).min(total);
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            for _ in 0..workers {
                let tx = tx.clone();
                scope.spawn(move || {
                    while !cancel.load(Ordering::Relaxed) {
                        let Some(idx) = self.scheduler.lock().unwrap().next_candidate() else { break; };
                        let res = self.judge.hit(cfg, model, self.cands[idx].clone(), cancel);
                        let is_hit = matches!(res, Ok(Some(_)));
                        self.scheduler.lock().unwrap().record_outcome(idx, is_hit);
                        if tx.send(res).is_err() {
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
        let (checked, remaining) = {
            let scheduler = self.scheduler.lock().unwrap();
            (scheduler.checked_count(), scheduler.remaining())
        };
        Ok((hits, checked, remaining))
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
        let remaining = plan.scheduler.lock().unwrap().remaining();
        let cursor = VisualCursor { id: id.clone(), offset: 0, remaining };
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
        let remaining = plan.scheduler.lock().unwrap().remaining();
        anyhow::ensure!(remaining > 0, "追加で確認する画像がありません");
        let (hits, checked, next_remaining) = plan.run_next_batch(&cfg, model, IMAGE_BATCH, cancel, on_update)?;
        let next = (next_remaining > 0).then(|| VisualCursor {
            id: cursor.id,
            offset: checked,
            remaining: next_remaining,
        });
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
        let mut initial = VisualScheduler::new(&cands, IMAGE_BATCH / 3);
        initial.begin_batch(IMAGE_BATCH);
        let mut checked_ids = std::collections::HashSet::new();
        while let Some(idx) = initial.next_candidate() {
            checked_ids.insert(cands[idx].entry.id);
            initial.record_outcome(idx, false);
        }
        assert_eq!(checked_ids.len(), 40);

        let plan = VisualPlan::from_scheduler(
            cands.clone(),
            initial,
            VisualJudge::Appearance(appearance::Appearance::from_query("少女").unwrap()),
        ).unwrap();
        let mut batch_sizes = Vec::new();
        let mut remaining_ids = std::collections::HashSet::new();
        loop {
            let mut sched = plan.scheduler.lock().unwrap();
            let batch = IMAGE_BATCH.min(sched.remaining());
            if batch == 0 { break; }
            sched.begin_batch(batch);
            let mut count = 0;
            while let Some(idx) = sched.next_candidate() {
                assert!(remaining_ids.insert(cands[idx].entry.id));
                sched.record_outcome(idx, false);
                count += 1;
            }
            batch_sizes.push(count);
        }
        assert_eq!(remaining_ids.len(), 45);
        assert!(remaining_ids.is_disjoint(&checked_ids));
        assert_eq!(batch_sizes, vec![40, 5]);
    }
}
