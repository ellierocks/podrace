// SPDX-License-Identifier: GPL-2.0-or-later
//! Finding replays that carry on from each other, to suggest as a combined run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{pc, pc_replays, replays};
use super::{compute_any_percent, evaluate_continuity, overall_continuity, CombinedRun, Continuity, Platform, SegmentInfo};

/// The longest break that a run goes on after in another recording (20 minutes). Podrace suggests combining
/// those, and on PC it joins them by itself (`pc_replays::together`).
pub const MAX_AUTO_CHAIN_GAP_SECS: u64 = 20 * 60;

/// The `index` of what tells whether recordings carry on from each other, in their folder.
const INDEX: &str = ".index-chains.json";

#[derive(Clone, Debug)]
pub struct SuggestedChain {
    pub platform: Platform,
    pub paths: Vec<PathBuf>,
    pub sha256s: Vec<String>,
    pub title: String,
    pub summary: String,
}

/// What tells whether a recording carries on from another, and the SHA-256 that a combined run knows it by.
#[derive(Clone, Serialize, Deserialize)]
struct Details {
    path: PathBuf,
    rooms: Vec<replays::RoomSplit>,
    start_saves: BTreeMap<String, String>,
    end_saves: BTreeMap<String, String>,
    sha256: String,
}

impl Details {
    fn read(platform: Platform, path: &Path) -> Option<Self> {
        let (rooms, start_saves, end_saves) = match platform {
            Platform::Gc => (replays::rooms(path).ok()?, BTreeMap::new(), BTreeMap::new()),
            Platform::Pc => {
                let found = pc_replays::chain_details(path).ok()?;
                (found.rooms, found.start_saves, found.end_saves)
            }
        };
        Some(Self { path: path.into(), rooms, start_saves, end_saves, sha256: pc::sha256_file(path).ok()? })
    }
}

/// SHA-256 digests of every segment in existing PC `.podrace-run` archives in `root`.
pub fn pc_segment_hashes(root: &Path) -> HashSet<String> {
    super::list(root, Platform::Pc)
        .into_iter()
        .flat_map(|run| run.manifest.segments.into_iter().map(|seg| seg.sha256))
        .collect()
}

/// Updates `.index-chains.json` for PC recordings packed in place, keeping their new size and SHA-256.
pub fn restamp_pc_chains(root: &Path, packed: &HashMap<PathBuf, (u64, String)>) {
    crate::index::restamp::<Details, _>(
        &root.join(INDEX),
        crate::checks::path,
        packed,
        |(size, sha256), now, details| {
            if now != *size {
                return false;
            }
            details.sha256.clone_from(sha256);
            true
        },
    );
}

/// Lightweight metadata extracted from an already-loaded replay (or fast header/chunk scan) used
/// to pre-filter auto-chain candidates before doing any room/save I/O or SHA-256 hashing.
struct ChainCandidate {
    path: PathBuf,
    started: u64,
    frames: u32,
    size: u64,
    solo: bool,
    me: String,
    partner: String,
    version: String,
    link_compat: Option<u32>,
    extras: Vec<String>,
    /// The player had Practice on.
    practice: bool,
    /// A chain can start with it.
    starts: bool,
}

impl ChainCandidate {
    fn from_gc(replay: &replays::Replay) -> Self {
        let mut extras = replay.meta.mod_names();
        extras.extend(replay.code_names.iter().cloned());
        Self {
            practice: replay.meta.practice,
            starts: true,
            path: replay.path.clone(),
            started: replay.meta.started,
            frames: replay.frames,
            size: replay.size,
            solo: replay.meta.solo,
            me: replay.meta.me.clone(),
            partner: replay.meta.partner.clone(),
            version: replay.meta.version.clone(),
            link_compat: replay.meta.link_compat,
            extras,
        }
    }

    fn from_pc(replay: &pc_replays::PcReplay) -> Self {
        let extras = replay
            .mods
            .iter()
            .map(|m| m.label_in(replay.meta.solo))
            .collect();
        Self {
            practice: replay.meta.practice,
            starts: replay.has_run(),
            path: replay.path.clone(),
            started: replay.meta.started,
            frames: replay.frames,
            size: replay.size,
            solo: replay.meta.solo,
            me: replay.meta.me.clone(),
            partner: replay.meta.partner.clone(),
            version: replay.meta.version.clone(),
            link_compat: replay.meta.link_compat,
            extras,
        }
    }

    fn into_segment(self, details: Details) -> SegmentInfo {
        SegmentInfo {
            index: 0,
            entry: String::new(),
            original_name: String::new(),
            sha256: details.sha256,
            started: self.started,
            frames: self.frames,
            size: self.size,
            solo: self.solo,
            me: self.me,
            partner: self.partner,
            version: self.version,
            link_compat: self.link_compat,
            extras: self.extras,
            rooms: details.rooms,
            start_saves: details.start_saves,
            end_saves: details.end_saves,
            continuity: Continuity::Start,
            continuity_note: "First segment".into(),
        }
    }
}

#[cfg(test)]
fn load_candidate(platform: Platform, path: &Path) -> Option<ChainCandidate> {
    match platform {
        Platform::Gc => replays::load(path).map(|r| ChainCandidate::from_gc(&r)),
        Platform::Pc => pc_replays::load_checked(path).ok().map(|r| ChainCandidate::from_pc(&r)),
    }
}

fn can_auto_chain_meta(prev: &ChainCandidate, cur: &ChainCandidate) -> bool {
    if prev.practice || cur.practice || prev.solo != cur.solo || prev.extras != cur.extras {
        return false;
    }
    if !prev.solo
        && !prev.partner.is_empty()
        && !cur.partner.is_empty()
        && prev.partner != cur.partner
    {
        return false;
    }
    if prev.started == 0 || cur.started < prev.started {
        return false;
    }
    let prev_end = prev.started.saturating_add((prev.frames / replays::FPS) as u64);
    cur.started <= prev_end.saturating_add(MAX_AUTO_CHAIN_GAP_SECS)
}

/// Fast auto-chain detection using already-loaded GameCube replays (skips extra I/O and SHA-256
/// for replays without a time-adjacent compatible neighbor). `root` is their folder.
pub fn detect_chains_from_gc(
    root: &Path,
    replays: &[replays::Replay],
    existing: &[CombinedRun],
) -> Vec<SuggestedChain> {
    let candidates: Vec<ChainCandidate> =
        // A copy of one attempt overlaps the recording it's from.
        replays.iter().filter(|r| !r.is_copy() && !r.is_load_test()).map(ChainCandidate::from_gc).collect();
    detect_chains_from_candidates(Platform::Gc, root, candidates, existing)
}

/// Fast auto-chain detection using already-loaded PC replays (skips extra I/O and SHA-256 for
/// replays without a time-adjacent compatible neighbor). `root` is their folder.
pub fn detect_chains_from_pc(
    root: &Path,
    replays: &[pc_replays::PcReplay],
    existing: &[CombinedRun],
) -> Vec<SuggestedChain> {
    let candidates: Vec<ChainCandidate> = replays.iter().map(ChainCandidate::from_pc).collect();
    detect_chains_from_candidates(Platform::Pc, root, candidates, existing)
}

/// Scans chronological replays and suggests uncombined save-and-reset chains.
#[cfg(test)]
pub fn detect_chains(
    platform: Platform,
    replay_paths: &[PathBuf],
    existing: &[CombinedRun],
) -> Vec<SuggestedChain> {
    let candidates = replay_paths.iter().filter_map(|p| load_candidate(platform, p)).collect();
    detect_chains_from_candidates(platform, replay_paths[0].parent().unwrap(), candidates, existing)
}

fn detect_chains_from_candidates(
    platform: Platform,
    root: &Path,
    mut candidates: Vec<ChainCandidate>,
    existing: &[CombinedRun],
) -> Vec<SuggestedChain> {
    if candidates.len() < 2 {
        return Vec::new();
    }
    candidates.sort_by_key(|c| c.started);

    let n = candidates.len();
    let starts: Vec<bool> = candidates.iter().map(|c| c.starts).collect();
    let mut adj_ok = vec![false; n - 1];
    let mut need_inspect = vec![false; n];
    for k in 0..n - 1 {
        if can_auto_chain_meta(&candidates[k], &candidates[k + 1]) {
            adj_ok[k] = true;
            need_inspect[k] = true;
            need_inspect[k + 1] = true;
        }
    }

    // Only read those that have a time-adjacent compatible neighbor, and each of them once.
    let paths = (0..n).filter(|&k| need_inspect[k]).map(|k| candidates[k].path.clone()).collect();
    let details = crate::index::read_all(&root.join(INDEX), paths, crate::checks::path, |p| Details::read(platform, p));
    let mut details: HashMap<PathBuf, Details> = details.into_iter().map(|d| (d.path.clone(), d)).collect();
    let inspected: Vec<Option<(PathBuf, SegmentInfo)>> = candidates
        .into_iter()
        .map(|cand| details.remove(&cand.path).map(|found| (cand.path.clone(), cand.into_segment(found))))
        .collect();

    let existing_sets: HashSet<Vec<String>> =
        existing.iter().map(CombinedRun::segment_hashes).collect();

    let build_suggestion = |chain_paths: Vec<PathBuf>,
                            chain_segs: &[SegmentInfo],
                            hashes: Vec<String>|
     -> SuggestedChain {
        let total_frames = chain_segs
            .iter()
            .fold(0u32, |acc, s| acc.saturating_add(s.frames));
        let any_percent = compute_any_percent(chain_segs);
        let overall = overall_continuity(chain_segs);
        let title = if any_percent.is_some() {
            format!("Any% Run ({} segments)", chain_segs.len())
        } else {
            format!("Save & Reset Run ({} segments)", chain_segs.len())
        };
        let summary = match (&any_percent, overall) {
            (Some(ap), Continuity::SaveVerified) => format!(
                "{} segments · Any% {} · Save verified",
                chain_segs.len(),
                replays::format_split_time(ap.gameplay_frames, platform == Platform::Gc)
            ),
            (Some(ap), _) => format!(
                "{} segments · Any% {} · {}",
                chain_segs.len(),
                replays::format_split_time(ap.gameplay_frames, platform == Platform::Gc),
                overall.label()
            ),
            (None, _) => format!(
                "{} segments · {} · {}",
                chain_segs.len(),
                replays::duration(total_frames),
                overall.label()
            ),
        };
        SuggestedChain {
            platform,
            paths: chain_paths,
            sha256s: hashes,
            title,
            summary,
        }
    };

    let mut chains = Vec::new();
    let mut i = 0;
    while i < n {
        if i + 1 >= n || !adj_ok[i] || !starts[i] {
            i += 1;
            continue;
        }
        let Some((first_path, first_seg)) = &inspected[i] else {
            i += 1;
            continue;
        };
        let mut chain_paths = vec![first_path.clone()];
        let mut chain_segs = vec![first_seg.clone()];
        let mut j = i + 1;
        while j < n && adj_ok[j - 1] {
            let Some((cand_path, cand)) = &inspected[j] else {
                break;
            };
            let prev = chain_segs.last().unwrap();
            if !can_auto_chain(prev, cand) {
                break;
            }
            let (status, note) = evaluate_continuity(prev, cand);
            if matches!(status, Continuity::Mismatch) {
                break;
            }
            // If PC ending/starting save hashes exist on both sides, only auto-suggest verified matches.
            if !prev.end_saves.is_empty()
                && !cand.start_saves.is_empty()
                && status != Continuity::SaveVerified
            {
                break;
            }
            let mut next = cand.clone();
            next.index = chain_segs.len();
            next.continuity = status;
            next.continuity_note = note;
            chain_paths.push(cand_path.clone());
            chain_segs.push(next);
            j += 1;
            // Stop extending a chain once the run in it is complete.
            if compute_any_percent(&chain_segs).is_some() {
                break;
            }
        }
        if chain_segs.len() >= 2 {
            let has_save_verified = chain_segs[1..]
                .iter()
                .all(|s| s.continuity == Continuity::SaveVerified);
            let has_continue_or_end = chain_segs[1..].iter().any(|s| {
                s.rooms.iter().any(|r| {
                    matches!(r.kind, replays::RoomKind::Continue | replays::RoomKind::RunEnd)
                })
            });
            let first_has_story = chain_segs[0].rooms.iter().any(|r| {
                r.kind == replays::RoomKind::NewGame || (r.is_room() && r.level >= 0 && r.level < 123)
            });
            if has_save_verified || (first_has_story && has_continue_or_end) {
                let hashes: Vec<String> = chain_segs.iter().map(|s| s.sha256.clone()).collect();
                if !existing_sets.contains(&hashes) {
                    chains.push(build_suggestion(chain_paths, &chain_segs, hashes));
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }
    chains
}

fn can_auto_chain(prev: &SegmentInfo, cur: &SegmentInfo) -> bool {
    if prev.solo != cur.solo || prev.extras != cur.extras {
        return false;
    }
    if !prev.solo && !prev.partner.is_empty() && !cur.partner.is_empty() && prev.partner != cur.partner {
        return false;
    }
    // A fresh New Game starts a new run rather than continuing the previous one.
    if cur.rooms.iter().any(|r| r.kind == replays::RoomKind::NewGame) {
        return false;
    }
    if prev.started == 0 || cur.started < prev.started {
        return false;
    }
    let prev_end = prev.started.saturating_add((prev.frames / replays::FPS) as u64);
    cur.started <= prev_end.saturating_add(MAX_AUTO_CHAIN_GAP_SECS)
}
