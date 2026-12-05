use super::{visual_kind, Cand};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

const SESSION_GAP_SECS: i64 = 6 * 3600;
/// Looks per folder in the old sampling's first round (middle, oldest, newest).
const BREADTH_LOOKS: usize = 3;
/// When at most this many of those looks are left, they come before following a lone hit.
const BREADTH_FIRST_CHECKS: usize = 40;
/// Pseudo-count each folder gets when a person's search history weights the folder order
/// (Dirichlet smoothing). With little history every folder keeps close to an even share of looks;
/// the more history points at a folder, the larger its share.
const PRIOR_PSEUDO_COUNT: f32 = 4.0;
/// Part of the folder order that follows history; the rest stays even, because the file being
/// looked for may be somewhere this person has never searched before.
const PRIOR_SHARE: f32 = 0.5;
const PROBE_DISTRIBUTION: &[(usize, usize)] = &[
    (1, 2),
    (0, 1),
    (1, 1),
    (1, 4),
    (3, 4),
    (1, 8),
    (3, 8),
    (5, 8),
    (7, 8),
];

#[derive(Clone, Copy)]
struct CandidateLoc {
    folder_id: usize,
    cluster_id: usize,
    pos: usize,
}

struct TimeCluster {
    folder_id: usize,
    probe_rank: usize,
    items: Vec<usize>,
    probe_order: Vec<usize>,
    probe_cursor: usize,
    remaining: usize,
    allocated: usize,
    checked: usize,
    hits: usize,
    consec_misses: usize,
    neighbor_queue: VecDeque<usize>,
}

struct FolderStats {
    dir: Option<PathBuf>,
    cluster_ids: Vec<usize>,
    remaining: usize,
    allocated: usize,
    checked: usize,
    hits: usize,
    /// Share of exploring looks relative to an average folder (1.0 without personal history).
    weight: f32,
}

/// Adaptive visual-candidate scheduler that interleaves cross-folder/chronological
/// exploration with dynamic exploitation of hit clusters and their temporal neighbors.
pub(super) struct VisualScheduler {
    preferred_queue: VecDeque<usize>,
    folders: Vec<FolderStats>,
    clusters: Vec<TimeCluster>,
    loc_of: Vec<Option<CandidateLoc>>,
    dispatched: Vec<bool>,
    total_hits: usize,
    checked_total: usize,
    next_batch_index: usize,
    current_batch: usize,
    batch_budget: usize,
    batch_dispatched: usize,
    non_pref_taken: usize,
    exploit_taken: usize,
}

fn balanced_positions(len: usize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let mut order = Vec::with_capacity(len);
    let mut seen = vec![false; len];
    for &(num, den) in PROBE_DISTRIBUTION {
        let pos = (len - 1) * num / den;
        if !seen[pos] {
            seen[pos] = true;
            order.push(pos);
        }
    }
    for pos in 0..len {
        if !seen[pos] {
            order.push(pos);
        }
    }
    order
}

/// Look order inside one time cluster. Shots of one subject come in runs, and a run covers the
/// middle of a session far more often than its first or last shot, so keep halving the gaps between
/// looks and reach the ends last. A run that d1 missed once is then met again on the next look,
/// not after the whole cluster. (Which session to open first still follows the old sampling.)
fn session_positions(len: usize) -> Vec<usize> {
    let mut order = Vec::with_capacity(len);
    // Gaps between looks, as open intervals; -1 and `len` stand for the session's edges.
    let mut gaps = VecDeque::from([(-1isize, len as isize)]);
    while let Some((a, b)) = gaps.pop_front() {
        if b - a < 2 {
            continue;
        }
        let mid = a + (b - a) / 2;
        order.push(mid as usize);
        gaps.push_back((a, mid));
        gaps.push_back((mid, b));
    }
    order
}

fn should_split_session(prev_ts: i64, next_ts: i64) -> bool {
    if (prev_ts <= 0) != (next_ts <= 0) {
        return true;
    }
    prev_ts > 0 && next_ts - prev_ts > SESSION_GAP_SECS
}

impl VisualScheduler {
    pub(super) fn new(cands: &[Cand], preferred_cap: usize) -> Self {
        Self::new_with_filter(cands, preferred_cap, false)
    }

    pub(super) fn new_images_only(cands: &[Cand], preferred_cap: usize) -> Self {
        Self::new_with_filter(cands, preferred_cap, true)
    }

    /// Weight the exploring looks by where this person's searches usually end. `evidence` counts,
    /// per folder, past finds there (see `personal::folder_evidence`). Folders without evidence keep
    /// getting looks, only less often; with no evidence the order is exactly the unweighted one.
    pub(super) fn with_folder_evidence(self, evidence: &HashMap<PathBuf, f32>) -> Self {
        self.with_folder_evidence_smoothed(evidence, PRIOR_PSEUDO_COUNT, PRIOR_SHARE)
    }

    fn with_folder_evidence_smoothed(mut self, evidence: &HashMap<PathBuf, f32>, pseudo: f32, share: f32) -> Self {
        let count = |f: &FolderStats| f.dir.as_ref().and_then(|d| evidence.get(d)).copied().unwrap_or(0.0).max(0.0);
        let total: f32 = self.folders.iter().map(count).sum();
        if total <= 0.0 || self.folders.len() < 2 {
            return self;
        }
        let n = self.folders.len() as f32;
        // Posterior share of the folder (Dirichlet), relative to an even 1/n, mixed with the even
        // order. The weights still average 1, so a batch keeps its size and splits differently.
        let scale = n / (total + pseudo * n);
        for f in &mut self.folders {
            f.weight = (1.0 - share) + share * (count(f) + pseudo) * scale;
        }
        self
    }

    fn new_with_filter(cands: &[Cand], preferred_cap: usize, only_images: bool) -> Self {
        let eligible = |cand: &Cand| {
            let kind_ok = if only_images {
                cand.entry.kind == crate::media::Kind::Image
            } else {
                visual_kind(cand.entry.kind)
            };
            kind_ok && cand.live != Some(false)
        };

        let mut preferred_queue = VecDeque::new();
        let mut in_preferred = vec![false; cands.len()];
        for (idx, cand) in cands.iter().enumerate() {
            if preferred_queue.len() == preferred_cap {
                break;
            }
            if eligible(cand)
                && (cand.exact > 0 || cand.lex >= 0.25 || cand.similarity.is_some_and(|s| s >= 0.82))
            {
                in_preferred[idx] = true;
                preferred_queue.push_back(idx);
            }
        }

        let mut by_folder: HashMap<Option<&Path>, Vec<usize>> = HashMap::new();
        for (idx, cand) in cands.iter().enumerate() {
            if eligible(cand) {
                by_folder.entry(cand.entry.path.parent()).or_default().push(idx);
            }
        }

        let mut raw_folders: Vec<(Option<&Path>, Vec<usize>)> = by_folder.into_iter().collect();
        // Keep the same deterministic folder tie-breaker as `ordered_candidates`.
        raw_folders.sort_by(|(_, a), (_, b)| b.len().cmp(&a.len()).then_with(|| a[0].cmp(&b[0])));

        let mut folders = Vec::with_capacity(raw_folders.len());
        let mut clusters = Vec::new();
        let mut loc_of = vec![None; cands.len()];

        for (folder_id, (dir, mut indices)) in raw_folders.into_iter().enumerate() {
            indices.sort_by_key(|&idx| (cands[idx].entry.sort_timestamp(), cands[idx].entry.id, idx));

            // Partition sorted folder items into chronological sessions.
            let mut spans: Vec<(usize, usize)> = Vec::new();
            let mut start = 0usize;
            for i in 1..indices.len() {
                let prev_ts = cands[indices[i - 1]].entry.sort_timestamp();
                let next_ts = cands[indices[i]].entry.sort_timestamp();
                if should_split_session(prev_ts, next_ts) {
                    spans.push((start, i));
                    start = i;
                }
            }
            spans.push((start, indices.len()));

            let probe_ranks = {
                let order = balanced_positions(spans.len());
                let mut ranks = vec![0usize; spans.len()];
                for (rank, &span_idx) in order.iter().enumerate() {
                    ranks[span_idx] = rank;
                }
                ranks
            };

            let mut cluster_ids = Vec::with_capacity(spans.len());
            let mut folder_remaining = 0usize;

            for (span_idx, (s, e)) in spans.into_iter().enumerate() {
                let items = indices[s..e].to_vec();
                let cluster_id = clusters.len();
                for (pos, &cand_idx) in items.iter().enumerate() {
                    loc_of[cand_idx] = Some(CandidateLoc {
                        folder_id,
                        cluster_id,
                        pos,
                    });
                }
                let probe_order: Vec<usize> = session_positions(items.len())
                    .into_iter()
                    .filter(|&pos| !in_preferred[items[pos]])
                    .collect();
                let remaining = probe_order.len();
                folder_remaining += remaining;
                cluster_ids.push(cluster_id);
                clusters.push(TimeCluster {
                    folder_id,
                    probe_rank: probe_ranks[span_idx],
                    items,
                    probe_order,
                    probe_cursor: 0,
                    remaining,
                    allocated: 0,
                    checked: 0,
                    hits: 0,
                    consec_misses: 0,
                    neighbor_queue: VecDeque::new(),
                });
            }

            folders.push(FolderStats {
                dir: dir.map(Path::to_path_buf),
                cluster_ids,
                remaining: folder_remaining,
                allocated: 0,
                checked: 0,
                hits: 0,
                weight: 1.0,
            });
        }

        Self {
            preferred_queue,
            folders,
            clusters,
            loc_of,
            dispatched: vec![false; cands.len()],
            total_hits: 0,
            checked_total: 0,
            next_batch_index: 0,
            current_batch: 0,
            batch_budget: 0,
            batch_dispatched: 0,
            non_pref_taken: 0,
            exploit_taken: 0,
        }
    }

    pub(super) fn mark_checked(&mut self, checked: &[usize]) {
        for &cand_idx in checked {
            if cand_idx >= self.dispatched.len() || self.dispatched[cand_idx] {
                continue;
            }
            self.dispatched[cand_idx] = true;
            self.checked_total += 1;
            if let Some(loc) = self.loc_of[cand_idx] {
                let cluster = &mut self.clusters[loc.cluster_id];
                let folder = &mut self.folders[loc.folder_id];
                cluster.allocated += 1;
                cluster.checked += 1;
                folder.allocated += 1;
                folder.checked += 1;
                if cluster.probe_order.contains(&loc.pos) {
                    cluster.remaining = cluster.remaining.saturating_sub(1);
                    folder.remaining = folder.remaining.saturating_sub(1);
                }
            }
        }
        self.preferred_queue.retain(|&idx| !self.dispatched[idx]);
    }

    pub(super) fn begin_batch(&mut self, budget: usize) {
        self.current_batch = self.next_batch_index;
        self.next_batch_index += 1;
        self.batch_budget = budget;
        self.batch_dispatched = 0;
        self.non_pref_taken = 0;
        self.exploit_taken = 0;
    }

    pub(super) fn remaining(&self) -> usize {
        self.preferred_queue
            .iter()
            .filter(|&&idx| !self.dispatched[idx])
            .count()
            + self.folders.iter().map(|f| f.remaining).sum::<usize>()
    }

    pub(super) fn checked_count(&self) -> usize {
        self.checked_total
    }

    fn target_exploit_pct(&self) -> usize {
        match self.current_batch {
            0 => 50,
            1 => 70,
            2 => 50,
            _ => 20,
        }
    }

    pub(super) fn next_candidate(&mut self) -> Option<usize> {
        if self.batch_dispatched >= self.batch_budget {
            return None;
        }
        while let Some(idx) = self.preferred_queue.pop_front() {
            if !self.dispatched[idx] {
                self.dispatched[idx] = true;
                if let Some(loc) = self.loc_of[idx] {
                    self.clusters[loc.cluster_id].allocated += 1;
                    self.folders[loc.folder_id].allocated += 1;
                }
                self.batch_dispatched += 1;
                return Some(idx);
            }
        }

        let breadth_first = self.total_hits > 0 && self.breadth_first();
        let want_exploit = self.total_hits > 0
            && !breadth_first
            && self.exploit_taken * 100 < self.target_exploit_pct() * self.non_pref_taken;

        let picked = if breadth_first {
            self.pick_neighbor_test()
                .map(|idx| (idx, true))
                .or_else(|| self.pick_explore_candidate().map(|idx| (idx, false)))
                .or_else(|| self.pick_exploit_candidate().map(|idx| (idx, true)))
        } else if want_exploit {
            self.pick_exploit_candidate()
                .map(|idx| (idx, true))
                .or_else(|| self.pick_explore_candidate().map(|idx| (idx, false)))
        } else {
            self.pick_explore_candidate()
                .map(|idx| (idx, false))
                .or_else(|| self.pick_exploit_candidate().map(|idx| (idx, true)))
        };

        if let Some((idx, is_exploit)) = picked {
            self.batch_dispatched += 1;
            self.non_pref_taken += 1;
            if is_exploit {
                self.exploit_taken += 1;
            }
            Some(idx)
        } else {
            None
        }
    }

    /// The old sampling first looks at every folder's middle, oldest and newest image. When only a
    /// few of those looks are left (few or small folders), finishing them is cheap, so until some
    /// time cluster has a second hit, a lone hit (often a d1 false positive) gets only its neighbour
    /// test and then waits for that round.
    fn breadth_first(&self) -> bool {
        let owed: usize = self
            .folders
            .iter()
            .filter(|f| f.remaining > 0)
            .map(|f| BREADTH_LOOKS.saturating_sub(f.allocated).min(f.remaining))
            .sum();
        owed > 0 && owed <= BREADTH_FIRST_CHECKS && !self.clusters.iter().any(|c| c.hits >= 2)
    }

    /// The two images next to a lone hit: a second hit there confirms it, two misses send the
    /// checks back to the unfinished round.
    fn pick_neighbor_test(&mut self) -> Option<usize> {
        let cid = self
            .clusters
            .iter()
            .position(|c| c.hits == 1 && c.consec_misses < 2 && !c.neighbor_queue.is_empty())?;
        self.pop_from_cluster(cid, true)
    }

    fn pick_explore_candidate(&mut self) -> Option<usize> {
        let folder_id = self
            .folders
            .iter()
            .enumerate()
            .filter(|(_, f)| f.remaining > 0)
            .min_by(|(a_id, a), (b_id, b)| {
                // Weighted round robin: a folder with twice the weight gets twice the looks.
                let a_turn = (a.allocated + 1) as f32 / a.weight;
                let b_turn = (b.allocated + 1) as f32 / b.weight;
                a_turn.total_cmp(&b_turn).then(a_id.cmp(b_id))
            })
            .map(|(fid, _)| fid)?;

        let cluster_id = self.folders[folder_id]
            .cluster_ids
            .iter()
            .copied()
            .filter(|&cid| self.clusters[cid].remaining > 0)
            .min_by_key(|&cid| (self.clusters[cid].allocated, self.clusters[cid].probe_rank, cid))?;

        self.pop_from_cluster(cluster_id, false)
    }

    fn pick_exploit_candidate(&mut self) -> Option<usize> {
        let mut best: Option<(f32, usize)> = None;
        for (cid, c) in self.clusters.iter().enumerate() {
            if c.remaining == 0 {
                continue;
            }
            let f = &self.folders[c.folder_id];
            if c.hits == 0 && f.hits == 0 {
                continue;
            }
            let cluster_rate = (c.hits as f32 + 0.5) / (c.checked as f32 + 2.0);
            let folder_rate = (f.hits as f32 + 0.5) / (f.checked as f32 + 2.0);
            let mut score = 0.7 * cluster_rate + 0.3 * folder_rate;
            if c.consec_misses >= 3 {
                let exp = (c.consec_misses - 2).min(12) as i32;
                score *= 0.5_f32.powi(exp);
            }
            if !c.neighbor_queue.is_empty() && c.consec_misses < 3 {
                score += 0.15;
            }
            if best.is_none_or(|(best_score, _)| score > best_score) {
                best = Some((score, cid));
            }
        }
        let (_, cid) = best?;
        self.pop_from_cluster(cid, true)
    }

    fn pop_from_cluster(&mut self, cluster_id: usize, prefer_neighbor: bool) -> Option<usize> {
        let cluster = &mut self.clusters[cluster_id];
        let mut chosen = None;
        if prefer_neighbor {
            while let Some(pos) = cluster.neighbor_queue.pop_front() {
                let cand_idx = cluster.items[pos];
                if !self.dispatched[cand_idx] {
                    chosen = Some(cand_idx);
                    break;
                }
            }
        }
        if chosen.is_none() {
            while cluster.probe_cursor < cluster.probe_order.len() {
                let pos = cluster.probe_order[cluster.probe_cursor];
                cluster.probe_cursor += 1;
                let cand_idx = cluster.items[pos];
                if !self.dispatched[cand_idx] {
                    chosen = Some(cand_idx);
                    break;
                }
            }
        }
        if let Some(cand_idx) = chosen {
            self.dispatched[cand_idx] = true;
            cluster.allocated += 1;
            cluster.remaining = cluster.remaining.saturating_sub(1);
            let folder = &mut self.folders[cluster.folder_id];
            folder.allocated += 1;
            folder.remaining = folder.remaining.saturating_sub(1);
            Some(cand_idx)
        } else {
            let leftover = cluster.remaining;
            cluster.remaining = 0;
            self.folders[cluster.folder_id].remaining =
                self.folders[cluster.folder_id].remaining.saturating_sub(leftover);
            None
        }
    }

    pub(super) fn record_outcome(&mut self, cand_idx: usize, is_hit: bool) {
        self.checked_total += 1;
        let Some(loc) = self.loc_of.get(cand_idx).copied().flatten() else {
            return;
        };
        let folder = &mut self.folders[loc.folder_id];
        let cluster = &mut self.clusters[loc.cluster_id];
        folder.checked += 1;
        cluster.checked += 1;
        if is_hit {
            self.total_hits += 1;
            folder.hits += 1;
            cluster.hits += 1;
            cluster.consec_misses = 0;
            for delta in [1isize, -1, 2, -2, 3, -3] {
                let npos = loc.pos as isize + delta;
                if npos >= 0 && (npos as usize) < cluster.items.len() {
                    let npos = npos as usize;
                    let neighbor_idx = cluster.items[npos];
                    if !self.dispatched[neighbor_idx] && !cluster.neighbor_queue.contains(&npos) {
                        cluster.neighbor_queue.push_back(npos);
                    }
                }
            }
        } else {
            cluster.consec_misses += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::FileRow;
    use crate::search::{appearance, IndexedRow};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Instant;

    struct Rng(u64);
    impl Rng {
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn gen_range(&mut self, bound: usize) -> usize {
            (self.next_u64() as usize) % bound
        }
    }

    fn synthetic_cand(id: i64, folder: &str, name: &str, btime: i64) -> Cand {
        let path = PathBuf::from(folder).join(name);
        let row = FileRow {
            id,
            path,
            dev: 0,
            inode: 0,
            btime,
            hash: None,
            kind: Some("image".into()),
            original_name: name.into(),
            auto_name: None,
            ocr_text: None,
            naming_ctx: None,
            analyzed_at: None,
            capture_date: None,
        };
        Cand {
            entry: Arc::new(IndexedRow::from_row(row).unwrap()),
            lex: 0.0,
            exact: 0,
            similarity: None,
            score: 0.0,
            model: None,
            visual: true,
            live: Some(true),
        }
    }

    #[test]
    fn session_looks_halve_gaps_and_reach_the_ends_last() {
        assert_eq!(session_positions(10), vec![4, 1, 7, 0, 2, 5, 8, 3, 6, 9]);
        for len in [0, 1, 2, 7, 20, 333] {
            let mut order = session_positions(len);
            assert_eq!(order[..len.min(1)], [(len.max(1) - 1) / 2][..len.min(1)]);
            order.sort_unstable();
            assert_eq!(order, (0..len).collect::<Vec<_>>(), "every position once for len {len}");
        }
    }

    #[test]
    fn time_clusters_split_single_folder_by_session_gap() {
        let base = 1_700_000_000i64;
        let mut cands = Vec::new();
        for day in 0..4 {
            for k in 0..5 {
                let id = (day * 5 + k + 1) as i64;
                let ts = base + day * 86_400 + k * 30;
                cands.push(synthetic_cand(id, "/photos/screenshots", &format!("IMG_{id:04}.png"), ts));
            }
        }
        let sched = VisualScheduler::new(&cands, 0);
        assert_eq!(sched.folders.len(), 1);
        assert_eq!(sched.clusters.len(), 4);
        assert_eq!(sched.remaining(), 20);
    }

    #[test]
    fn neighbor_expansion_prioritizes_adjacent_photos_immediately() {
        let base = 1_700_000_000i64;
        let mut cands = Vec::new();
        for f in 0..2 {
            let dir = format!("/photos/f{f}");
            for k in 0..30 {
                let id = (f * 30 + k + 1) as i64;
                cands.push(synthetic_cand(id, &dir, &format!("IMG_{id:04}.jpg"), base + k * 15));
            }
        }
        let mut sched = VisualScheduler::new(&cands, 0);
        sched.begin_batch(40);
        let first = sched.next_candidate().unwrap();
        let loc = sched.loc_of[first].unwrap();
        sched.record_outcome(first, true);

        let mut next_few = Vec::new();
        for _ in 0..6 {
            let idx = sched.next_candidate().unwrap();
            sched.record_outcome(idx, false);
            next_few.push(idx);
        }
        let cluster = &sched.clusters[loc.cluster_id];
        let right = cluster.items[loc.pos + 1];
        let left = cluster.items[loc.pos - 1];
        assert!(next_few.contains(&right), "expected right neighbor {right} in {next_few:?}");
        assert!(next_few.contains(&left), "expected left neighbor {left} in {next_few:?}");
    }

    #[test]
    fn explore_ratio_decays_across_load_more_batches() {
        let base = 1_700_000_000i64;
        let mut cands = Vec::new();
        let mut id = 1i64;
        for f in 0..5 {
            let n = if f == 0 { 200 } else { 100 };
            let dir = format!("/photos/f{f}");
            for k in 0..n {
                cands.push(synthetic_cand(id, &dir, &format!("IMG_{id:04}.jpg"), base + k * 20));
                id += 1;
            }
        }
        let mut sched = VisualScheduler::new(&cands, 0);
        sched.begin_batch(40);
        while let Some(idx) = sched.next_candidate() {
            let in_f0 = cands[idx].entry.path.starts_with("/photos/f0");
            sched.record_outcome(idx, in_f0);
        }

        let mut f0_counts = Vec::new();
        for _batch in 1..=3 {
            sched.begin_batch(40);
            let mut from_f0 = 0usize;
            while let Some(idx) = sched.next_candidate() {
                let in_f0 = cands[idx].entry.path.starts_with("/photos/f0");
                if in_f0 {
                    from_f0 += 1;
                }
                sched.record_outcome(idx, in_f0);
            }
            f0_counts.push(from_f0);
        }
        assert!(f0_counts[0] > f0_counts[1], "batch1 ({}) > batch2 ({})", f0_counts[0], f0_counts[1]);
        assert!(f0_counts[1] > f0_counts[2], "batch2 ({}) > batch3 ({})", f0_counts[1], f0_counts[2]);
    }

    #[test]
    fn small_folders_still_receive_early_probes() {
        let base = 1_700_000_000i64;
        let mut cands = Vec::new();
        let mut id = 1i64;
        for k in 0..200 {
            cands.push(synthetic_cand(id, "/photos/huge", &format!("IMG_{id:04}.jpg"), base + k * 20));
            id += 1;
        }
        for s in 0..5 {
            let dir = format!("/photos/small_{s}");
            for k in 0..3 {
                cands.push(synthetic_cand(id, &dir, &format!("IMG_{id:04}.jpg"), base + k * 20));
                id += 1;
            }
        }
        let mut sched = VisualScheduler::new(&cands, 0);
        sched.begin_batch(40);
        let mut seen_small = std::collections::HashSet::new();
        while let Some(idx) = sched.next_candidate() {
            let parent = cands[idx].entry.path.parent().unwrap().to_string_lossy().to_string();
            if parent.contains("small_") {
                seen_small.insert(parent);
            }
            sched.record_outcome(idx, false);
        }
        assert_eq!(seen_small.len(), 5, "all 5 small folders must be probed in batch 0");
    }

    #[derive(Default, Clone)]
    struct EvalMetrics {
        ttfh: f64,
        r50: f64,
        r80: f64,
        hit40: f64,
        hit80: f64,
        hit120: f64,
    }

    impl EvalMetrics {
        fn add(&mut self, other: &EvalMetrics) {
            self.ttfh += other.ttfh;
            self.r50 += other.r50;
            self.r80 += other.r80;
            self.hit40 += other.hit40;
            self.hit80 += other.hit80;
            self.hit120 += other.hit120;
        }
        fn div(&mut self, n: f64) {
            self.ttfh /= n;
            self.r50 /= n;
            self.r80 /= n;
            self.hit40 /= n;
            self.hit80 /= n;
            self.hit120 /= n;
        }
    }

    fn score_order(order: &[usize], is_hit: &[bool], total_hits: usize) -> EvalMetrics {
        let target50 = (total_hits + 1) / 2;
        let target80 = ((total_hits * 8) + 9) / 10;
        let mut found = 0usize;
        let mut ttfh = order.len();
        let mut r50 = order.len();
        let mut r80 = order.len();
        let mut hit40 = 0usize;
        let mut hit80 = 0usize;
        let mut hit120 = 0usize;

        for (step, &idx) in order.iter().enumerate() {
            let checks = step + 1;
            if is_hit[idx] {
                found += 1;
                if found == 1 {
                    ttfh = checks;
                }
                if found == target50 {
                    r50 = checks;
                }
                if found == target80 {
                    r80 = checks;
                }
                if checks <= 40 {
                    hit40 += 1;
                }
                if checks <= 80 {
                    hit80 += 1;
                }
                if checks <= 120 {
                    hit120 += 1;
                }
            }
        }
        EvalMetrics {
            ttfh: ttfh as f64,
            r50: r50 as f64,
            r80: r80 as f64,
            hit40: hit40 as f64,
            hit80: hit80 as f64,
            hit120: hit120 as f64,
        }
    }

    /// The order the old fixed sampling (`ordered_candidates`) checks images in, batch by batch.
    fn static_order(cands: &[Cand]) -> Vec<usize> {
        const BATCH: usize = 40;
        let first = appearance::ordered_candidates(cands, BATCH / 3, BATCH.min(cands.len()));
        let mut used = vec![false; cands.len()];
        for &idx in &first {
            used[idx] = true;
        }
        let rem_indices: Vec<usize> = (0..cands.len()).filter(|&i| !used[i]).collect();
        let rem_cands: Vec<Cand> = rem_indices.iter().map(|&i| cands[i].clone()).collect();
        let rem_order = appearance::ordered_candidates(&rem_cands, BATCH / 3, rem_cands.len());
        let mut full_order = first;
        full_order.extend(rem_order.into_iter().map(|i| rem_indices[i]));
        full_order
    }

    /// The order the scheduler checks images in when d1 answers `observed_hit`.
    fn adaptive_order(cands: &[Cand], observed_hit: &[bool]) -> Vec<usize> {
        const BATCH: usize = 40;
        let mut sched = VisualScheduler::new(cands, BATCH / 3);
        let mut order = Vec::with_capacity(cands.len());
        while sched.remaining() > 0 {
            let b = BATCH.min(sched.remaining());
            sched.begin_batch(b);
            while let Some(idx) = sched.next_candidate() {
                order.push(idx);
                sched.record_outcome(idx, observed_hit[idx]);
            }
        }
        assert_eq!(order.len(), cands.len());
        order
    }

    fn run_static_pipeline(cands: &[Cand], is_hit: &[bool], total_hits: usize) -> EvalMetrics {
        score_order(&static_order(cands), is_hit, total_hits)
    }

    fn run_adaptive_pipeline(cands: &[Cand], is_hit: &[bool], total_hits: usize) -> EvalMetrics {
        score_order(&adaptive_order(cands, is_hit), is_hit, total_hits)
    }

    fn p90(values: &[f64]) -> f64 {
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let idx = ((sorted.len() * 90).saturating_add(99) / 100)
            .saturating_sub(1)
            .min(sorted.len() - 1);
        sorted[idx]
    }

    fn make_dataset(folders: &[(usize, usize, usize)]) -> (Vec<Cand>, Vec<Vec<Vec<usize>>>) {
        const BASE_TS: i64 = 1_700_000_000;
        let mut cands = Vec::new();
        let mut layout: Vec<Vec<Vec<usize>>> = Vec::new();
        let mut id = 1i64;
        for (fi, &(sessions, per_session, gap_days)) in folders.iter().enumerate() {
            let dir = format!("/photos/folder_{fi:02}");
            let mut f_sessions = Vec::new();
            for si in 0..sessions {
                let mut s_idxs = Vec::new();
                let session_ts = BASE_TS + (si as i64) * (gap_days as i64) * 86_400;
                for pi in 0..per_session {
                    let idx = cands.len();
                    let ts = session_ts + (pi as i64) * 15;
                    cands.push(synthetic_cand(id, &dir, &format!("IMG_{id:05}.jpg"), ts));
                    s_idxs.push(idx);
                    id += 1;
                }
                f_sessions.push(s_idxs);
            }
            layout.push(f_sessions);
        }
        // Simulate default recency-descending order (`id` desc) as produced by search.rs.
        let n = cands.len();
        cands.reverse();
        for f in &mut layout {
            for s in f {
                for idx in s {
                    *idx = n - 1 - *idx;
                }
            }
        }
        (cands, layout)
    }

    #[test]
    fn benchmark_static_vs_adaptive_visual_search() {
        const SEEDS: usize = 15;

        type ScenarioFn = Box<dyn Fn(&mut Rng) -> (Vec<Cand>, Vec<bool>, usize)>;
        let scenarios: Vec<(&str, ScenarioFn)> = vec![
            (
                "1. 旅行フォルダ集中 (10 folders, 1000 imgs, 12 burst hits)",
                Box::new(|rng| {
                    let spec = vec![(5, 20, 2); 10];
                    let (cands, layout) = make_dataset(&spec);
                    let mut is_hit = vec![false; cands.len()];
                    let f = rng.gen_range(10);
                    let s = rng.gen_range(5);
                    let start = rng.gen_range(20 - 12 + 1);
                    for k in 0..12 {
                        is_hit[layout[f][s][start + k]] = true;
                    }
                    (cands, is_hit, 12)
                }),
            ),
            (
                "2. 単一フォルダ・スクショ山盛り (1 folder, 800 imgs / 40 days, 10 hits in 1 day)",
                Box::new(|rng| {
                    let spec = vec![(40, 20, 1)];
                    let (cands, layout) = make_dataset(&spec);
                    let mut is_hit = vec![false; cands.len()];
                    let s = rng.gen_range(40);
                    let start = rng.gen_range(20 - 10 + 1);
                    for k in 0..10 {
                        is_hit[layout[0][s][start + k]] = true;
                    }
                    (cands, is_hit, 10)
                }),
            ),
            (
                "3. 単一フォルダ・2時間帯分散 (1 folder, 600 imgs / 30 days, 6+6 hits on 2 days)",
                Box::new(|rng| {
                    let spec = vec![(30, 20, 1)];
                    let (cands, layout) = make_dataset(&spec);
                    let mut is_hit = vec![false; cands.len()];
                    let s1 = rng.gen_range(10);
                    let s2 = 15 + rng.gen_range(15);
                    for s in [s1, s2] {
                        let start = rng.gen_range(20 - 6 + 1);
                        for k in 0..6 {
                            is_hit[layout[0][s][start + k]] = true;
                        }
                    }
                    (cands, is_hit, 12)
                }),
            ),
            (
                "4. 小フォルダに隠れた当たり (1x900 + 10x10 = 1000 imgs, 5 hits in 1 small folder)",
                Box::new(|rng| {
                    let mut spec = vec![(45, 20, 1)];
                    spec.extend(vec![(1, 10, 1); 10]);
                    let (cands, layout) = make_dataset(&spec);
                    let mut is_hit = vec![false; cands.len()];
                    let f = 1 + rng.gen_range(10);
                    let start = rng.gen_range(10 - 5 + 1);
                    for k in 0..5 {
                        is_hit[layout[f][0][start + k]] = true;
                    }
                    (cands, is_hit, 5)
                }),
            ),
            (
                "5. 孤立した1枚だけ・ワースト確認 (10 folders, 800 imgs, 1 random hit)",
                Box::new(|rng| {
                    let spec = vec![(4, 20, 2); 10];
                    let (cands, layout) = make_dataset(&spec);
                    let mut is_hit = vec![false; cands.len()];
                    let f = rng.gen_range(10);
                    let s = rng.gen_range(4);
                    let p = rng.gen_range(20);
                    is_hit[layout[f][s][p]] = true;
                    (cands, is_hit, 1)
                }),
            ),
            (
                "6. 2フォルダ分散・別日探し (10 folders, 800 imgs, 3 hits in fA + 5 hits in fB)",
                Box::new(|rng| {
                    let spec = vec![(4, 20, 2); 10];
                    let (cands, layout) = make_dataset(&spec);
                    let mut is_hit = vec![false; cands.len()];
                    let fa = rng.gen_range(10);
                    let mut fb = rng.gen_range(9);
                    if fb >= fa {
                        fb += 1;
                    }
                    let sa = rng.gen_range(4);
                    let sb = rng.gen_range(4);
                    let pa = rng.gen_range(20 - 3 + 1);
                    let pb = rng.gen_range(20 - 5 + 1);
                    for k in 0..3 {
                        is_hit[layout[fa][sa][pa + k]] = true;
                    }
                    for k in 0..5 {
                        is_hit[layout[fb][sb][pb + k]] = true;
                    }
                    (cands, is_hit, 8)
                }),
            ),
        ];

        println!("\n=== Static vs Adaptive Visual Search Benchmark ({SEEDS} seeds avg, batch=40) ===");
        let mut results = Vec::new();
        for (idx, (name, build_fn)) in scenarios.iter().enumerate() {
            let mut old_sum = EvalMetrics::default();
            let mut new_sum = EvalMetrics::default();
            let mut rng = Rng(0x9E37_79B9_7F4A_7C15u64.wrapping_add((idx as u64 + 1) * 1337));
            for _ in 0..SEEDS {
                let (cands, is_hit, total_hits) = build_fn(&mut rng);
                old_sum.add(&run_static_pipeline(&cands, &is_hit, total_hits));
                new_sum.add(&run_adaptive_pipeline(&cands, &is_hit, total_hits));
            }
            old_sum.div(SEEDS as f64);
            new_sum.div(SEEDS as f64);
            println!("\n[{name}]");
            println!(
                "  OLD (static)  : TTFH={:6.1} | R@50%={:6.1} | R@80%={:6.1} | Hit@40={:4.2} | Hit@80={:4.2} | Hit@120={:4.2}",
                old_sum.ttfh, old_sum.r50, old_sum.r80, old_sum.hit40, old_sum.hit80, old_sum.hit120
            );
            println!(
                "  NEW (adaptive): TTFH={:6.1} | R@50%={:6.1} | R@80%={:6.1} | Hit@40={:4.2} | Hit@80={:4.2} | Hit@120={:4.2}",
                new_sum.ttfh, new_sum.r50, new_sum.r80, new_sum.hit40, new_sum.hit80, new_sum.hit120
            );
            results.push((old_sum, new_sum));
        }

        let mut bench_rng = Rng(42);
        let (cands, is_hit, _) = scenarios[0].1(&mut bench_rng);
        let t0 = Instant::now();
        let runs = 20;
        for _ in 0..runs {
            let _ = run_adaptive_pipeline(&cands, &is_hit, 12);
        }
        let per_run_us = t0.elapsed().as_micros() as f64 / runs as f64;
        println!("\nScheduler CPU overhead (1,000 images full traversal): {:.1} us ({:.3} ms)", per_run_us, per_run_us / 1000.0);

        assert!(results[0].1.r50 < results[0].0.r50 * 0.5, "travel burst R@50% should drop by >50%");
        assert!(results[1].1.r50 < results[1].0.r50 * 0.5, "single-folder screenshot R@50% should drop by >50%");
        assert!(results[2].1.r50 < results[2].0.r50 * 0.6, "single-folder split R@50% should drop significantly");
        assert!(results[3].1.r50 < results[3].0.r50 * 0.5, "hidden small folder R@50% should drop by >50%");
        // Any order that checks every image once averages (n+1)/2 = 400.5 over evenly placed
        // needles; over 15 seeds the sample mean wanders by about ±60 (one sd), so this only
        // catches an order that skips or repeats images.
        assert!(
            results[4].1.ttfh <= 550.0,
            "isolated needle TTFH should stay near uniform expectation (~400.5): new={}",
            results[4].1.ttfh
        );
    }

    /// d1 is wrong in both directions: it calls some unrelated images hits (FP) and misses some real
    /// ones (FN). The scheduler only sees d1's answers; the score counts the real hits d1 recognised,
    /// since those are the only ones a user can see. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn stress_test_noisy_d1_and_p90() {
        const SEEDS: usize = 200;
        // label, false-positive %, false-negative %
        const CONDITIONS: &[(&str, usize, usize)] =
            &[("clean", 0, 0), ("FP10", 10, 0), ("FN30", 0, 30), ("FP5+FN30", 5, 30)];
        // Inside the trap session of scenario 7, d1 calls this share of images a hit whenever FP is on.
        const TRAP_FP: usize = 40;

        fn mark(hit: &mut [bool], session: &[usize], start: usize, len: usize) {
            for &idx in &session[start..start + len] {
                hit[idx] = true;
            }
        }
        fn two_folders(rng: &mut Rng, n: usize) -> (usize, usize) {
            let a = rng.gen_range(n);
            let b = rng.gen_range(n - 1);
            (a, if b >= a { b + 1 } else { b })
        }

        // candidates, real hits, trap session
        type Scenario = (Vec<Cand>, Vec<bool>, Vec<bool>);
        type ScenarioFn = fn(&mut Rng) -> Scenario;
        let scenarios: &[(&str, ScenarioFn)] = &[
            ("1. 旅行フォルダ集中 (10x100=1000, 12 burst)", |rng| {
                let (cands, layout) = make_dataset(&[(5, 20, 2); 10]);
                let mut hit = vec![false; cands.len()];
                let (f, s) = (rng.gen_range(10), rng.gen_range(5));
                mark(&mut hit, &layout[f][s], rng.gen_range(9), 12);
                let trap = vec![false; cands.len()];
                (cands, hit, trap)
            }),
            ("2. 単一フォルダ・スクショ (1x800 / 40 days, 10 burst)", |rng| {
                let (cands, layout) = make_dataset(&[(40, 20, 1)]);
                let mut hit = vec![false; cands.len()];
                let s = rng.gen_range(40);
                mark(&mut hit, &layout[0][s], rng.gen_range(11), 10);
                let trap = vec![false; cands.len()];
                (cands, hit, trap)
            }),
            ("3. 単一フォルダ・2時間帯分散 (1x600 / 30 days, 6+6)", |rng| {
                let (cands, layout) = make_dataset(&[(30, 20, 1)]);
                let mut hit = vec![false; cands.len()];
                for s in [rng.gen_range(10), 15 + rng.gen_range(15)] {
                    mark(&mut hit, &layout[0][s], rng.gen_range(15), 6);
                }
                let trap = vec![false; cands.len()];
                (cands, hit, trap)
            }),
            ("4. 小フォルダに隠れた当たり (1x900 + 10x10, 5 burst)", |rng| {
                let mut spec = vec![(45, 20, 1)];
                spec.extend([(1, 10, 1); 10]);
                let (cands, layout) = make_dataset(&spec);
                let mut hit = vec![false; cands.len()];
                let f = 1 + rng.gen_range(10);
                mark(&mut hit, &layout[f][0], rng.gen_range(6), 5);
                let trap = vec![false; cands.len()];
                (cands, hit, trap)
            }),
            ("5. 孤立した1枚だけ (10x80=800, 1 hit)", |rng| {
                let (cands, layout) = make_dataset(&[(4, 20, 2); 10]);
                let mut hit = vec![false; cands.len()];
                let (f, s) = (rng.gen_range(10), rng.gen_range(4));
                mark(&mut hit, &layout[f][s], rng.gen_range(20), 1);
                let trap = vec![false; cands.len()];
                (cands, hit, trap)
            }),
            ("6. 2フォルダ分散 (10x80=800, 3 in fA + 5 in fB)", |rng| {
                let (cands, layout) = make_dataset(&[(4, 20, 2); 10]);
                let mut hit = vec![false; cands.len()];
                let (fa, fb) = two_folders(rng, 10);
                let (sa, sb) = (rng.gen_range(4), rng.gen_range(4));
                mark(&mut hit, &layout[fa][sa], rng.gen_range(18), 3);
                mark(&mut hit, &layout[fb][sb], rng.gen_range(16), 5);
                let trap = vec![false; cands.len()];
                (cands, hit, trap)
            }),
            ("7. 相関罠クラスタ (10x100=1000, 10 burst in fA, 40% FP session in fB)", |rng| {
                let (cands, layout) = make_dataset(&[(5, 20, 2); 10]);
                let mut hit = vec![false; cands.len()];
                let (fa, fb) = two_folders(rng, 10);
                let (sa, sb) = (rng.gen_range(5), rng.gen_range(5));
                mark(&mut hit, &layout[fa][sa], rng.gen_range(11), 10);
                let mut trap = vec![false; cands.len()];
                mark(&mut trap, &layout[fb][sb], 0, 20);
                (cands, hit, trap)
            }),
        ];

        #[derive(Default)]
        struct Series {
            ttfh: Vec<f64>,
            r50: Vec<f64>,
            r80: Vec<f64>,
            hit40: Vec<f64>,
        }
        impl Series {
            fn push(&mut self, m: &EvalMetrics) {
                self.ttfh.push(m.ttfh);
                self.r50.push(m.r50);
                self.r80.push(m.r80);
                self.hit40.push(m.hit40);
            }
        }
        fn mean(v: &[f64]) -> f64 {
            v.iter().sum::<f64>() / v.len().max(1) as f64
        }
        fn pair(old: &[f64], new: &[f64]) -> String {
            format!("{:5.1}→{:5.1} (p90 {:3.0}→{:3.0})", mean(old), mean(new), p90(old), p90(new))
        }

        println!("\n=== Noisy d1: OLD→NEW, mean (p90), {SEEDS} seeds, batch=40 ===");
        for (si, (name, build)) in scenarios.iter().enumerate() {
            let mut rng = Rng(0xA5A5_5A5A_1234_5678u64.wrapping_add((si as u64 + 1) * 7919));
            let mut old: Vec<Series> = CONDITIONS.iter().map(|_| Series::default()).collect();
            let mut new: Vec<Series> = CONDITIONS.iter().map(|_| Series::default()).collect();
            for _ in 0..SEEDS {
                let (cands, truth, trap) = build(&mut rng);
                let old_order = static_order(&cands);
                // One roll per image, shared by every condition, so conditions differ only in thresholds.
                let rolls: Vec<(usize, usize)> =
                    (0..cands.len()).map(|_| (rng.gen_range(100), rng.gen_range(100))).collect();
                for (ci, &(_, fp, fneg)) in CONDITIONS.iter().enumerate() {
                    let observed: Vec<bool> = (0..cands.len())
                        .map(|i| {
                            let (r_fp, r_fn) = rolls[i];
                            if truth[i] {
                                r_fn >= fneg
                            } else {
                                r_fp < if trap[i] && fp > 0 { TRAP_FP } else { fp }
                            }
                        })
                        .collect();
                    let visible: Vec<bool> = truth.iter().zip(&observed).map(|(&t, &o)| t && o).collect();
                    let n = visible.iter().filter(|&&v| v).count();
                    if n == 0 {
                        continue;
                    }
                    old[ci].push(&score_order(&old_order, &visible, n));
                    new[ci].push(&score_order(&adaptive_order(&cands, &observed), &visible, n));
                }
            }
            println!("\n[{name}]");
            for (ci, &(label, _, _)) in CONDITIONS.iter().enumerate() {
                let (o, n) = (&old[ci], &new[ci]);
                println!(
                    "  {label:<9} TTFH {} | R50 {} | R80 {} | H@40 {:4.2}→{:4.2} (n={})",
                    pair(&o.ttfh, &n.ttfh),
                    pair(&o.r50, &n.r50),
                    pair(&o.r80, &n.r80),
                    mean(&o.hit40),
                    mean(&n.hit40),
                    n.ttfh.len()
                );
            }
        }
    }

    /// The order with personal folder weights (`pseudo` as in `with_folder_evidence_smoothed`), up to `cap` checks.
    fn personal_order(cands: &[Cand], observed_hit: &[bool], prior: Option<(&HashMap<PathBuf, f32>, f32, f32)>, cap: usize) -> Vec<usize> {
        const BATCH: usize = 40;
        let mut sched = VisualScheduler::new(cands, BATCH / 3);
        if let Some((evidence, pseudo, share)) = prior {
            sched = sched.with_folder_evidence_smoothed(evidence, pseudo, share);
        }
        let mut order = Vec::new();
        while sched.remaining() > 0 && order.len() < cap {
            sched.begin_batch(BATCH.min(sched.remaining()));
            while let Some(idx) = sched.next_candidate() {
                order.push(idx);
                sched.record_outcome(idx, observed_hit[idx]);
            }
        }
        order
    }

    #[test]
    fn folder_evidence_without_history_keeps_the_even_order() {
        let (cands, _) = make_dataset(&[(6, 20, 3), (2, 5, 1), (4, 8, 2), (1, 3, 1)]);
        let none = vec![false; cands.len()];
        let even = personal_order(&cands, &none, None, usize::MAX);
        let empty = personal_order(&cands, &none, Some((&HashMap::new(), PRIOR_PSEUDO_COUNT, PRIOR_SHARE)), usize::MAX);
        assert_eq!(even, empty);
        // Evidence for a folder that has no candidates changes nothing either.
        let elsewhere = HashMap::from([(PathBuf::from("/nowhere"), 30.0)]);
        assert_eq!(even, personal_order(&cands, &none, Some((&elsewhere, PRIOR_PSEUDO_COUNT, PRIOR_SHARE)), usize::MAX));
    }

    #[test]
    fn folder_evidence_gives_the_usual_folder_more_looks_but_every_folder_a_first_look() {
        let (cands, layout) = make_dataset(&[(20, 30, 2), (20, 30, 2), (20, 30, 2), (20, 30, 2), (20, 30, 2), (20, 30, 2)]);
        let dir = |f: usize| cands[layout[f][0][0]].entry.path.parent().unwrap().to_path_buf();
        let evidence = HashMap::from([(dir(4), 30.0)]);
        let order = personal_order(&cands, &vec![false; cands.len()], Some((&evidence, PRIOR_PSEUDO_COUNT, PRIOR_SHARE)), 40);
        let folder_of = |idx: usize| layout.iter().position(|f| f.iter().any(|s| s.contains(&idx))).unwrap();
        let looks: Vec<usize> = (0..6).map(|f| order.iter().filter(|&&i| folder_of(i) == f).count()).collect();
        assert!(looks[4] >= 3 * looks.iter().enumerate().filter(|&(f, _)| f != 4).map(|(_, &n)| n).max().unwrap(), "{looks:?}");
        assert!(looks.iter().all(|&n| n >= 1), "{looks:?}");
        assert_eq!(folder_of(order[0]), 4);
    }

    /// A person's searches usually end in a few folders. Weighting the exploring looks by that history
    /// should find a target there sooner and cost little when the target is where history never pointed.
    /// Rule written before choosing PRIOR_PSEUDO_COUNT / PRIOR_SHARE: the highest "found in the first
    /// 40" for mixed targets (10 and 50 finds, clean and FN30) among settings that, for targets
    /// elsewhere, keep at least 2/3 of the even order's "found in the first 40" and at most 1.25x its
    /// mean first hit. Only b4 s.5 passed (2026-12-05).
    /// `NAMELIA_HOME=<scratch> cargo test --release --no-default-features --lib stress_test_personal_folder_prior -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn stress_test_personal_folder_prior() {
        const SEEDS: u64 = 300;
        const CAP: usize = 1000;
        const BASE_TS: i64 = 1_700_000_000;
        const HABIT: [f64; 6] = [0.55, 0.15, 0.10, 0.08, 0.07, 0.05];
        // (label, pseudo-count, share of the order that follows history)
        const SETTINGS: [(&str, Option<(f32, f32)>); 7] = [
            ("even", None),
            ("b1 s.5", Some((1.0, 0.5))),
            ("b2 s.5", Some((2.0, 0.5))),
            ("b4 s.5", Some((4.0, 0.5))),
            ("b1 s.7", Some((1.0, 0.7))),
            ("b2 s.7", Some((2.0, 0.7))),
            ("b2 s1", Some((2.0, 1.0))),
        ];
        // Where the target is: in a folder drawn from the habit, 70% habit / 30% any folder, or never in a habit folder.
        const TARGETS: [&str; 3] = ["habit", "mixed", "elsewhere"];
        const CONDITIONS: [(&str, usize, usize); 3] = [("clean", 0, 0), ("FN30", 0, 30), ("FP10", 10, 0)];
        const HISTORY: [usize; 3] = [3, 10, 50];

        fn pick(rng: &mut Rng, weights: &[f64]) -> usize {
            let total: f64 = weights.iter().sum();
            let mut x = (rng.next_u64() % 1_000_000) as f64 / 1_000_000.0 * total;
            for (i, &w) in weights.iter().enumerate() {
                if x < w {
                    return i;
                }
                x -= w;
            }
            weights.len() - 1
        }

        #[derive(Default)]
        struct Acc {
            ttfh: Vec<f64>,
            in40: usize,
            in120: usize,
        }
        let mut acc: Vec<Acc> = (0..HISTORY.len() * TARGETS.len() * CONDITIONS.len() * SETTINGS.len())
            .map(|_| Acc::default())
            .collect();
        let slot = |h: usize, t: usize, c: usize, s: usize| ((h * TARGETS.len() + t) * CONDITIONS.len() + c) * SETTINGS.len() + s;

        let t0 = Instant::now();
        for seed in 0..SEEDS {
            let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (seed + 1).wrapping_mul(0x1000_0000_01B3));
            // A library like a real one: a few big folders (screenshots, camera roll), some mid, many small.
            let mut sizes = vec![900usize, 500, 300, 200, 150];
            sizes.extend((0..10).map(|_| 40 + rng.gen_range(81)));
            sizes.extend((0..25).map(|_| 5 + rng.gen_range(26)));
            let mut cands = Vec::new();
            let mut layout: Vec<Vec<Vec<usize>>> = Vec::new();
            for (fi, &size) in sizes.iter().enumerate() {
                let dir = format!("/library/folder_{fi:02}");
                let mut ts = BASE_TS + fi as i64 * 3_600;
                let mut left = size;
                let mut sessions = Vec::new();
                while left > 0 {
                    let len = (3 + rng.gen_range(38)).min(left);
                    let session: Vec<usize> = (0..len)
                        .map(|k| {
                            let id = cands.len() as i64 + 1;
                            cands.push(synthetic_cand(id, &dir, &format!("IMG_{id:05}.jpg"), ts + k as i64 * 15));
                            cands.len() - 1
                        })
                        .collect();
                    sessions.push(session);
                    left -= len;
                    ts += (1 + rng.gen_range(10)) as i64 * 86_400;
                }
                layout.push(sessions);
            }
            let folders = sizes.len();
            let dir_of = |f: usize| PathBuf::from(format!("/library/folder_{f:02}"));
            // The habit: the most searched folder is one of the three biggest, five others anywhere.
            let mut habit = vec![rng.gen_range(3)];
            while habit.len() < HABIT.len() {
                let f = rng.gen_range(folders);
                if !habit.contains(&f) {
                    habit.push(f);
                }
            }
            let evidence: Vec<HashMap<PathBuf, f32>> = HISTORY
                .iter()
                .map(|&opens| {
                    let mut ev = HashMap::new();
                    for _ in 0..opens {
                        *ev.entry(dir_of(habit[pick(&mut rng, &HABIT)])).or_insert(0.0) += 1.0;
                    }
                    ev
                })
                .collect();
            let others: Vec<usize> = (0..folders).filter(|f| !habit.contains(f)).collect();

            for ti in 0..TARGETS.len() {
                let folder = match ti {
                    0 => habit[pick(&mut rng, &HABIT)],
                    1 if rng.gen_range(10) < 7 => habit[pick(&mut rng, &HABIT)],
                    1 => rng.gen_range(folders),
                    _ => others[rng.gen_range(others.len())],
                };
                let session = &layout[folder][rng.gen_range(layout[folder].len())];
                let len = (2 + rng.gen_range(7)).min(session.len());
                let start = rng.gen_range(session.len() - len + 1);
                let mut truth = vec![false; cands.len()];
                for &idx in &session[start..start + len] {
                    truth[idx] = true;
                }
                let rolls: Vec<usize> = (0..cands.len()).map(|_| rng.gen_range(100)).collect();
                for (ci, &(_, fp, fneg)) in CONDITIONS.iter().enumerate() {
                    let observed: Vec<bool> =
                        (0..cands.len()).map(|i| if truth[i] { rolls[i] >= fneg } else { rolls[i] < fp }).collect();
                    let visible: Vec<bool> = truth.iter().zip(&observed).map(|(&t, &o)| t && o).collect();
                    let n = visible.iter().filter(|&&v| v).count();
                    if n == 0 {
                        continue;
                    }
                    for (hi, ev) in evidence.iter().enumerate() {
                        for (si, &(_, prior)) in SETTINGS.iter().enumerate() {
                            let order = personal_order(&cands, &observed, prior.map(|(p, s)| (ev, p, s)), CAP);
                            let ttfh = order.iter().position(|&i| visible[i]).map_or(CAP + 1, |p| p + 1);
                            let a = &mut acc[slot(hi, ti, ci, si)];
                            a.ttfh.push(ttfh as f64);
                            a.in40 += usize::from(ttfh <= 40);
                            a.in120 += usize::from(ttfh <= 120);
                        }
                    }
                }
            }
        }

        println!("\nPersonal folder weights: {SEEDS} libraries of ~3,300 images in 40 folders; first hit within {CAP} checks (else {})", CAP + 1);
        println!("cell = mean first hit (p90) / found in the first 40 / within 120");
        for (hi, &opens) in HISTORY.iter().enumerate() {
            for (ti, target) in TARGETS.iter().enumerate() {
                println!("\n[{opens} past finds, target {target}]");
                print!("  {:<6}", "");
                for (label, _) in SETTINGS {
                    print!(" | {label:^22}");
                }
                println!();
                for (ci, &(cond, _, _)) in CONDITIONS.iter().enumerate() {
                    print!("  {cond:<6}");
                    for si in 0..SETTINGS.len() {
                        let a = &acc[slot(hi, ti, ci, si)];
                        let n = a.ttfh.len().max(1) as f64;
                        let mean = a.ttfh.iter().sum::<f64>() / n;
                        print!(
                            " | {:>5.1} ({:>4.0}) {:>3.0}%/{:>3.0}%",
                            mean,
                            p90(&a.ttfh),
                            100.0 * a.in40 as f64 / n,
                            100.0 * a.in120 as f64 / n
                        );
                    }
                    println!();
                }
            }
        }
        println!("\n({:.1} s)", t0.elapsed().as_secs_f64());
    }
}
