// SPDX-License-Identifier: GPL-2.0-or-later
//! Saved PC replays, solo and co-op, stored as single self-contained `.podrace-pc` files under
//! `<data>/Replays/PC`.
//!
//! `docs/pc-replay-format.md` is the format's specification, and `Launcher/pc/replay-format.h` the
//! game's side of it. This file writes the header, META, SAVES and MODS before the game
//! starts, `podrace-pc.dll` appends the rest while it runs, and either can read the whole file. Once the run is
//! over it is packed (`packed.rs`), which only this side reads. The magic
//! differs from GameCube's `PODR` (`replays.rs`), so neither kind can be opened as the other.

mod format;
mod packed;
mod recorded;
mod timeline;

pub use format::*;
pub use packed::{as_recorded, open_unpacked, pack, pack_old_one, restamp_indexes, scan_old_to_pack, ForGame, OldPackOutcome};
pub use recorded::*;
pub use timeline::*;

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::attempts::{self, Attempt, Deleted};
use crate::combined_runs::MAX_AUTO_CHAIN_GAP_SECS;
use crate::mods::Used;
use crate::replays::RoomKind;
use crate::runs::{self, Point, Run, What};
use crate::{pc, pc_saves, replays};

pub const EXTENSION: &str = "podrace-pc";
pub const FPS: u32 = replays::FPS;

/// 1.0.0's `LINK_COMPAT`: replays from before it aren't supported. Raising `LINK_COMPAT` for a
/// GameCube-only change does not invalidate PC recordings; raise this only when PC simulation changes.
pub const FIRST_PLAYABLE_COMPAT: u32 = 167;

fn yes() -> bool {
    true
}

/// Metadata stored inside a PC replay file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PcMeta {
    /// Game identifier (`podrace_proto::PC_JP_1_0`).
    pub game: String,
    /// Podrace launcher version when recorded.
    pub version: String,
    /// The commit that build came from. Empty for a build made by hand.
    pub commit: String,
    /// `podrace_proto::LINK_COMPAT` when recorded.
    pub link_compat: Option<u32>,
    /// When the run started, in seconds since 1970 (UTC).
    pub started: u64,
    pub room: String,
    /// This player's seat (0 = host / P1, 1 = guest / P2).
    pub seat: u8,
    pub me: String,
    pub partner: String,
    pub solo: bool,
    /// The settings that change what the game does, the same for both players in a room. The game's
    /// own options are in SAVES, and mods in MODS.
    #[serde(default = "yes")]
    pub all_effects: bool,
    /// Requested input delay (0 = adaptive, 1..=6 = fixed).
    pub delay: u8,
    /// SHA-256 of the executable that recorded this run.
    pub exe_sha256: String,
    /// Restarting the game (Ctrl+Shift+R) makes a new recording. This is when the first of them started, so they
    /// can be shown as one, or 0 in those from before 0.9.2.
    pub session: u64,
    /// The save that the run started from (`RunStart::save`). Empty for the player's own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start: String,
    /// The player had Practice on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub practice: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Compatibility {
    Compatible,
    DifferentVersion {
        recorded_version: String,
        recorded_compat: Option<u32>,
        current_compat: u32,
    },
    UnsupportedGame(String),
    UnsupportedFormat(u16),
}

impl Compatibility {
    pub fn is_compatible(&self) -> bool {
        matches!(self, Self::Compatible)
    }

    pub fn message(&self) -> Option<String> {
        match self {
            Self::Compatible => None,
            Self::UnsupportedFormat(v) => Some(format!(
                "Made by a newer Podrace PC replay format (v{v}). Update Podrace to watch it."
            )),
            Self::UnsupportedGame(game) => Some(format!(
                "Made for a different PC game build ({game}) than Japanese 1.0."
            )),
            Self::DifferentVersion {
                recorded_version,
                recorded_compat: Some(old),
                current_compat,
            } => {
                let ver = if recorded_version.is_empty() {
                    "another version".to_string()
                } else {
                    format!("Podrace {recorded_version}")
                };
                if *old < *current_compat {
                    Some(format!(
                        "Made by an older version ({ver}, link {old}; this Podrace is link \
                         {current_compat}). Replays from before 1.0 aren't supported here, so watch it in \
                         that version."
                    ))
                } else {
                    Some(format!(
                        "Made by a newer version ({ver}, link {old}; this Podrace is link \
                         {current_compat}). Update Podrace for accurate playback."
                    ))
                }
            }
            Self::DifferentVersion {
                recorded_version,
                recorded_compat: None,
                current_compat,
            } => {
                let ver = if recorded_version.is_empty() {
                    "an unknown version".to_string()
                } else {
                    format!("Podrace {recorded_version}")
                };
                Some(format!(
                    "Made by {ver} without compatibility info (this Podrace is link \
                     {current_compat}). Playback may differ. To play it \
                         exactly, use the Podrace that made it, from the releases page."
                ))
            }
        }
    }
}

/// One file of a run that the game was restarted in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub path: PathBuf,
    pub frames: u32,
}

/// What puts recordings together, and shows the run that they have between them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Seen {
    events: Vec<(Point, What)>,
    /// How long it is by its clock, and milliseconds since 1970 when that began, if the recording says.
    length: u32,
    began: Option<u64>,
    /// It loads a save, and starts no New Game before that.
    continues: bool,
    start_saves: BTreeMap<String, String>,
    end_saves: BTreeMap<String, String>,
    /// When its first frame was, and when it loaded (`Clock::loading`).
    first: u32,
    loading: Option<Vec<(u32, u32)>>,
}

/// A recording, or several that the game was restarted between (`together`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PcReplay {
    /// The first one's.
    pub path: PathBuf,
    pub meta: PcMeta,
    /// Every mod either player had on.
    pub mods: Vec<Used>,
    pub frames: u32,
    pub hashes: u32,
    pub size: u64,
    pub format_version: u16,
    /// True when the file has no clean footer (e.g. the game crashed or was killed), yet still
    /// contains readable frames.
    pub truncated: bool,
    /// The games stopped matching during play.
    pub desynced: bool,
    /// Desyncs that Podrace repaired during play. See `desync_label`.
    pub repairs: u32,
    /// This PC probably recorded it, going by its size. `recorded_here` makes sure.
    pub own: bool,
    pub seen: Seen,
    /// Its files, in order. Empty while it's only one.
    #[serde(skip)]
    pub parts: Vec<Part>,
    /// The attempts in it, oldest first. Their frames count from 0, over all of its files.
    #[serde(skip)]
    pub attempts: Vec<Attempt>,
}

/// The commit this Podrace was built from, where the build knows it.
pub fn commit() -> String {
    option_env!("GITHUB_SHA").unwrap_or_default().to_string()
}

impl PcReplay {
    /// What to call a run whose games stopped matching. None for a clean one.
    pub fn desync_label(&self) -> Option<String> {
        if !self.desynced {
            return None;
        }
        Some(match self.repairs {
            0 => "Desynced".into(),
            1 => "Desynced, repaired once".into(),
            n => format!("Desynced, repaired {n} times"),
        })
    }

    /// The runs that it can be compared with.
    pub fn best_of(&self) -> crate::BestOf {
        crate::BestOf { platform: crate::Platform::Pc, solo: self.meta.solo, fast_loads: false }
    }

    pub fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    /// Its files, in the order they were recorded.
    pub fn paths(&self) -> Vec<PathBuf> {
        if self.parts.is_empty() {
            return vec![self.path.clone()];
        }
        self.parts.iter().map(|part| part.path.clone()).collect()
    }

    /// Those of its files that have frames of this attempt.
    pub fn paths_of(&self, attempt: &Attempt) -> Vec<PathBuf> {
        let mut at = 0;
        let mut found = Vec::new();
        for part in &self.parts {
            if at < attempt.end && at + part.frames > attempt.start {
                found.push(part.path.clone());
            }
            at += part.frames;
        }
        if found.is_empty() { vec![self.path.clone()] } else { found }
    }

    /// How long it is, in milliseconds. Frames don't count while the game loads.
    pub fn length(&self) -> Option<u32> {
        Some(self.seen.length).filter(|ms| *ms > 0)
    }

    /// Whether a run can go on from it in another recording. Those start with New Game, or from a save in Free Play.
    /// The rest is practice, and each sitting of that is a replay of its own.
    pub fn has_run(&self) -> bool {
        let said = |what: What| self.seen.events.iter().any(|&(_, w)| w == what);
        // Older ones don't say whether it was Free Play.
        let story = said(What::FreePlay(false)) && !said(What::FreePlay(true)) && self.meta.start.is_empty();
        !self.meta.practice && (said(What::NewGame) || !story)
    }

    /// What has a row of its own on the Replays page, newest first. None stands for the whole run.
    pub fn rows(&self) -> Vec<Option<&Attempt>> {
        attempts::rows(&self.attempts, self.frames)
    }

    /// The run in it, or the one that got furthest of several.
    pub fn run(&self) -> Option<&Run> {
        attempts::furthest(&self.attempts).map(|a| &a.run)
    }

    pub fn mark_deleted(&mut self, deleted: &Deleted) {
        let mut attempts = std::mem::take(&mut self.attempts);
        deleted.mark(&mut attempts, |frame| self.place(frame));
        self.attempts = attempts;
    }

    /// The file that has this frame of it, and that frame in the file. Both count from 0.
    pub fn place(&self, mut frame: u32) -> (&Path, u32) {
        for part in &self.parts {
            if frame < part.frames {
                return (&part.path, frame);
            }
            frame -= part.frames;
        }
        (&self.path, frame)
    }

    pub fn compatibility(&self) -> Compatibility {
        if !readable(self.format_version) {
            return Compatibility::UnsupportedFormat(self.format_version);
        }
        if !self.meta.game.is_empty() && self.meta.game != podrace_proto::PC_JP_1_0 {
            return Compatibility::UnsupportedGame(self.meta.game.clone());
        }
        if !self.meta.exe_sha256.is_empty()
            && !self.meta.exe_sha256.eq_ignore_ascii_case(pc::JP_SHA256)
        {
            return Compatibility::UnsupportedGame(self.meta.exe_sha256.clone());
        }
        if !self.meta.link_compat.is_some_and(|c| {
            (FIRST_PLAYABLE_COMPAT..=podrace_proto::LINK_COMPAT).contains(&c)
        }) {
            return Compatibility::DifferentVersion {
                recorded_version: self.meta.version.clone(),
                recorded_compat: self.meta.link_compat,
                current_compat: podrace_proto::LINK_COMPAT,
            };
        }
        Compatibility::Compatible
    }

    pub fn can_play(&self) -> bool {
        readable(self.format_version)
            && self.frames > 0
            && !matches!(self.compatibility(), Compatibility::UnsupportedGame(_))
    }
}

#[derive(Clone, Debug)]
pub struct PcPlaybackData {
    pub meta: PcMeta,
    pub mods: Vec<Used>,
    pub saves: pc_saves::Saves,
}

pub fn root(data: &Path) -> PathBuf {
    replays::root(data).join("PC")
}

/// When each frame was, in milliseconds since the recording began. Frames don't count while the PC game
/// loads, but runs are timed in real time.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    /// Frames whose time the recording has, and the times themselves.
    frames: Vec<(u32, u32)>,
    /// Times from after a frame and before the next one, such as when a load ended.
    after: Vec<(u32, u32)>,
    /// The level of the last entry, and the first frames of the levels after the first. A chapter's intro
    /// text and the legal screens count as one.
    level: Option<u32>,
    levels: Vec<u32>,
    /// A load behind the current room is going on.
    behind: bool,
    /// The frames that such loads ended in, and when.
    loaded: Vec<(u32, u32)>,
    /// The frames after which the game stopped to build a room.
    built: Vec<u32>,
}

impl Clock {
    fn summary(&mut self, payload: &[u8]) {
        for entry in payload.chunks_exact(SUMMARY_BYTES) {
            if self.level.replace(word(entry, 8)).is_some_and(|before| before != word(entry, 8)) {
                self.levels.push(word(entry, 0));
            }
        }
        self.frames.extend(payload.chunks_exact(SUMMARY_BYTES).map(|entry| (word(entry, 0), word(entry, 4))));
    }

    fn event(&mut self, payload: &[u8]) {
        if payload.len() >= 12 {
            let frame = word(payload, 4);
            self.after.push((frame, word(payload, 8)));
            match word(payload, 0) {
                EVENT_LOAD => self.behind = true,
                EVENT_LOADED => {
                    self.behind = false;
                    self.loaded.push((frame, word(payload, 8)));
                }
                EVENT_ROOM_BUILT if !self.behind => self.built.push(frame),
                _ => {}
            }
        }
    }

    /// When the game loaded, from and to, by the rules of the PC autosplitter's load remover
    /// (github.com/ellierocks/autosplitters, lsw1): from the last step of a level to the end of the first of the next. The
    /// intro text has steps of its own once START can end it, and so do the legal screens, so neither is a load.
    /// Loads in the middle of a level don't stop the game, so they count as play. None without times.
    fn loading(&self, frames: u32) -> Option<Vec<(u32, u32)>> {
        if self.frames.is_empty() {
            return None;
        }
        let mut first: Vec<u32> = self.levels.iter().copied().chain(self.built.iter().map(|f| f.saturating_add(1))).collect();
        first.sort_unstable();
        first.dedup();
        let load = |&frame: &u32| {
            // The game counts the first step once it's done, with what that loads.
            let at = self.loaded.partition_point(|&(f, _)| f <= frame);
            let loaded = self.loaded[..at].last().filter(|&&(f, _)| f == frame).map_or(0, |&(_, ms)| ms);
            (self.stopped(frame - 1), self.ms(frame).max(loaded))
        };
        Some(first.iter().filter(|&&frame| (2..=frames).contains(&frame)).map(load).collect())
    }

    /// The first event of this frame.
    fn noted(&self, frame: u32) -> Option<u32> {
        let at = self.after.partition_point(|&(f, _)| f < frame);
        self.after.get(at).filter(|&&(f, _)| f == frame).map(|&(_, ms)| ms)
    }

    /// When the last step before a load was. It goes by the nearest time before it, and is no later than what
    /// happened after it.
    fn stopped(&self, frame: u32) -> u32 {
        let entry = self.frames[..self.frames.partition_point(|&(f, _)| f <= frame)].last();
        let event = self.after[..self.after.partition_point(|&(f, _)| f < frame)].last();
        let near = entry.into_iter().chain(event).max_by_key(|&&(f, _)| f);
        let ms = near.map_or_else(|| self.ms(frame), |&(f, ms)| ms.saturating_add(replays::frames_ms(frame - f, false)));
        let next = self.frames.get(self.frames.partition_point(|&(f, _)| f <= frame)).map(|&(_, ms)| ms);
        ms.min(self.noted(frame).unwrap_or(u32::MAX)).min(next.unwrap_or(u32::MAX))
    }

    /// Exact where the recording has the time, which it does twice a second and wherever the level or a menu
    /// changes. In between, the game ran at its own speed from the last time before.
    pub fn ms(&self, frame: u32) -> u32 {
        if self.frames.is_empty() {
            // From before they had times.
            return replays::frames_ms(frame, false);
        }
        let next = self.frames.partition_point(|&(f, _)| f < frame);
        let after = self.after.partition_point(|&(f, _)| f < frame);
        self.ms_at(frame, next, after)
    }

    fn ms_at(&self, frame: u32, next: usize, after: usize) -> u32 {
        let known = self.frames.get(next);
        if let Some(&(f, ms)) = known.filter(|(f, _)| *f == frame) {
            debug_assert_eq!(f, frame);
            return ms;
        }
        let after = self.after[..after].last();
        let before = next.checked_sub(1).map(|i| &self.frames[i]);
        // From the nearest of them, and the event if both are of one frame, as it came later. A load's event is
        // some milliseconds into its step. Were it to count for longer than until the next entry, every frame
        // after it would be that much late but for those with an entry, and a video would stop and jump at each.
        let guess = before
            .into_iter()
            .chain(after)
            .max_by_key(|&&(f, _)| f)
            .map_or_else(|| replays::frames_ms(frame, false), |&(f, ms)| ms.saturating_add(replays::frames_ms(frame - f, false)));
        known.map_or(guess, |&(_, ms)| guess.min(ms))
    }

    /// Walk the clock once when building the playback timeline.
    fn times(&self, frames: u32) -> impl Iterator<Item = u32> + '_ {
        let ordered = self.frames.is_sorted_by_key(|&(f, _)| f) && self.after.is_sorted_by_key(|&(f, _)| f);
        let (mut next, mut after) = (0, 0);
        (1..=frames).map(move |frame| {
            if !ordered || self.frames.is_empty() {
                return self.ms(frame);
            }
            while self.frames.get(next).is_some_and(|&(f, _)| f < frame) {
                next += 1;
            }
            while self.after.get(after).is_some_and(|&(f, _)| f < frame) {
                after += 1;
            }
            self.ms_at(frame, next, after)
        })
    }
}

#[cfg(test)]
#[test]
fn playback_clock_matches_random_access_at_every_frame() {
    let clock = Clock {
        frames: vec![(0, 20), (20, 400), (21, 405), (21, 410), (50, 1200)],
        after: vec![(0, 50), (15, 350), (15, 360), (21, 490), (55, u32::MAX)],
        ..Clock::default()
    };
    for clock in [Clock { after: clock.after.clone(), ..Clock::default() }, clock] {
        assert!(clock.times(60).eq((1..=60).map(|frame| clock.ms(frame))));
    }
}

#[cfg(test)]
#[test]
fn a_load_does_not_shift_the_frames_after_the_next_known_time() {
    // The load ended 41 ms after its frame would have been, which the game then caught up on.
    let clock = Clock {
        frames: vec![(1, 800), (30, 1283), (60, 1783), (90, 2283)],
        after: vec![(40, 1490)],
        ..Clock::default()
    };
    assert_eq!((clock.ms(40), clock.ms(41), clock.ms(59), clock.ms(60)), (1449, 1506, 1783, 1783));
    for frame in 61..=120 {
        let (from, ms) = if frame < 90 { (60, 1783) } else { (90, 2283) };
        assert_eq!(clock.ms(frame), ms + replays::frames_ms(frame - from, false), "frame {frame}");
    }
}

/// Creates a new single-file `.podrace-pc` replay with its header, metadata, starting saves and mods
/// already synced on disk so `podrace-pc.dll` can append frames asynchronously.
pub fn create(
    root: &Path,
    meta: &PcMeta,
    mods: &[Used],
    saves: &pc_saves::Saves,
) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    let (y, mo, d, h, mi, s) = replays::civil(meta.started);
    let base = format!("{y:04}-{mo:02}-{d:02}_{h:02}{mi:02}{s:02}");
    let mut path = root.join(format!("{base}.{EXTENSION}"));
    let mut n = 2;
    while path.exists() {
        path = root.join(format!("{base}-{n}.{EXTENSION}"));
        n += 1;
    }
    let mut writer = Writer::new(File::create(&path)?)?;
    let meta = PcMeta {
        ..meta.clone()
    };
    writer.chunk(TAG_META, &serde_json::to_vec(&meta)?)?;
    writer.chunk(TAG_SAVES, &encode_saves(saves)?)?;
    writer.chunk(TAG_MODS, &serde_json::to_vec(&ModList { mods: mods.to_vec() })?)?;
    writer.file.sync_all()?;
    Ok(path)
}

/// Drop clean immediate closes. Preserve every readable frame after a crash.
pub fn finish(path: &Path) -> io::Result<Option<PcReplay>> {
    // A sharing violation or read error says nothing about the length of a run.
    match load_checked(path) {
        Ok(replay) if replay.frames >= FPS || replay.truncated => Ok(Some(replay)),
        Ok(_) | Err(OpenError::NoFrames) => fs::remove_file(path).map(|()| None),
        Err(OpenError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(OpenError::Io(e)) => Err(e),
        Err(e) => Err(io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
    }
}

pub struct Finalized {
    pub frames: u32,
    pub truncated: bool,
    pub saves_error: Option<io::Error>,
    /// It is as large as it was.
    pub pack_error: Option<io::Error>,
}

/// Validates a stopped recording, packs it, notes who made it, and recovers its final saves if needed.
pub(crate) fn finalize(
    data: &Path,
    path: &Path,
    saves: Option<io::Result<pc_saves::Saves>>,
) -> io::Result<Option<Finalized>> {
    let Some(replay) = finish(path)? else {
        drop_note(data, path);
        return Ok(None);
    };
    let pack_error = pack(path).err();
    remember(data, path)?;
    drop_note(data, path);
    let saves_error = if replay.truncated {
        saves.and_then(|result| result.and_then(|saves| remember_saves(data, path, &saves)).err())
    } else {
        None
    };
    Ok(Some(Finalized { frames: replay.frames, truncated: replay.truncated, saves_error, pack_error }))
}

pub fn delete(path: &Path) -> io::Result<()> {
    fs::remove_file(path)
}

/// What a file says happened, by its clock.
fn events(found: &Contents) -> Vec<(Point, What)> {
    let ms = |frame| found.clock.ms(frame);
    let levels = found.markers.iter().filter(|m| m.kind == replays::MarkerKind::Level).map(|m| (m.frame, m.level));
    let rooms = if found.derived { &[] } else { &found.rooms[..] };
    let mut events = runs::timeline_events(levels, rooms, ms);
    events.extend(found.table.iter().map(|&(frame, what)| (Point { frame, ms: ms(frame) }, what)));
    events
}

/// The most that closing the game and starting it again counts as a load, as in the autosplitter. Without a
/// limit it would be a break that isn't timed.
const MOST_RESTART_MS: u32 = 10_000;

/// The attempts at a run in all of these events. The recording has this many frames and milliseconds.
fn attempts_in(
    events: Vec<(Point, What)>,
    (frames, length): (u32, u32),
    loading: Option<&[(u32, u32)]>,
    meta: &PcMeta,
) -> Vec<Attempt> {
    let times: Vec<Point> = events.iter().map(|&(at, _)| at).collect();
    let when = |on: bool| -> Vec<u32> {
        events.iter().filter(|(_, what)| *what == What::FreePlay(on)).map(|(at, _)| at.frame).collect()
    };
    let (free_play, known) = (when(true), !when(false).is_empty() && meta.start.is_empty());
    // The events number the steps from one.
    let mut found = runs::from_events(events, false, frames.saturating_add(1));
    for attempt in &mut found {
        // The game loads nothing between the last that happened in an attempt and its end.
        let last = times.iter().filter(|at| at.frame <= attempt.end).max_by_key(|at| at.frame);
        let ended = match last {
            Some(at) if attempt.end <= frames => at.ms.saturating_add(replays::frames_ms(attempt.end - at.frame, false)),
            _ => length,
        };
        attempt.length = Some(ended.saturating_sub(attempt.began));
        // One that never left the diner was given up, and not practice.
        let story = known && attempt.entered != 0 && !free_play.iter().any(|at| (attempt.start..attempt.end).contains(at));
        attempt.run.from_save = story && attempt.run.start.is_none() && attempt.chosen > 0;
        attempt.run.marked = meta.practice;
        for frame in [&mut attempt.start, &mut attempt.end, &mut attempt.chosen] {
            *frame = frame.saturating_sub(1);
        }
        attempt.run.loading = loading.map(<[_]>::to_vec);
    }
    found
}

/// Whether `next` goes on with what was being played in `group`: the game was restarted, or the run was saved and
/// loaded again soon after. Later it's another sitting, and the break would count in the run's time.
fn goes_on(group: &[PcReplay], next: &PcReplay) -> bool {
    let before = group.last().unwrap();
    let (a, b) = (&before.meta, &next.meta);
    let who = |m: &PcMeta| (m.solo, m.seat, m.me.clone(), m.partner.clone(), m.game.clone(), m.practice);
    // Another look partway through is still the same run.
    let mods = |replay: &PcReplay| {
        let mut mods = replay.mods.clone();
        for m in mods.iter_mut().filter(|m| !m.changes_game) {
            (m.options, m.changed) = Default::default();
        }
        mods
    };
    if who(a) != who(b) || mods(before) != mods(next) {
        return false;
    }
    if b.session != 0 && b.session == if a.session != 0 { a.session } else { a.started } {
        return true;
    }
    let (was, is) = (&before.seen, &next.seen);
    let saved = |(name, sum): (&String, &String)| name.ends_with("/LSW.BIN") && was.start_saves.get(name) != Some(sum);
    let closed = a.started + u64::from(was.length / 1000);
    let soon = b.started <= closed + MAX_AUTO_CHAIN_GAP_SECS && group.iter().any(PcReplay::has_run);
    // What comes after a whole run isn't part of it. An episode's end isn't that, as runs take them in any order.
    let over = || merge(group.to_vec()).attempts.last().is_some_and(|attempt| attempt.run.is_over());
    if soon && is.continues && was.end_saves == is.start_saves && was.end_saves.iter().any(saved) && !over() {
        return true;
    }
    // Those from before 0.9.2 don't say, but nothing else starts the game again that soon.
    b.session == 0 && !before.truncated && (closed.saturating_sub(2)..=closed + 12).contains(&b.started)
}

/// Puts the recordings together that belong to one run or one sitting. Takes and gives the newest first.
pub fn together(list: Vec<PcReplay>) -> Vec<PcReplay> {
    let mut groups = Vec::<Vec<PcReplay>>::new();
    for replay in list.into_iter().rev() {
        match groups.last_mut() {
            Some(group) if goes_on(group, &replay) => group.push(replay),
            _ => groups.push(vec![replay]),
        }
    }
    groups.into_iter().rev().map(merge).collect()
}

fn merge(group: Vec<PcReplay>) -> PcReplay {
    let (mut frames, mut length) = (0u32, 0u32);
    let mut events = Vec::new();
    let began = group[0].seen.began;
    let mut loading = Some(Vec::new());
    for replay in &group {
        let at = goes_on_at(began, replay.seen.began, length);
        if let (Some(all), Some(own)) = (&mut loading, &replay.seen.loading) {
            if frames > 0 {
                let shown = at.saturating_add(replay.seen.first);
                all.push((length, shown.min(length.saturating_add(MOST_RESTART_MS))));
            }
            all.extend(own.iter().map(|&(from, to)| (from.saturating_add(at), to.saturating_add(at))));
        } else {
            loading = None;
        }
        events.push((Point { frame: frames.saturating_add(1), ms: at }, What::Boot));
        let shift = |p: Point| Point { frame: p.frame.saturating_add(frames), ms: p.ms.saturating_add(at) };
        events.extend(replay.seen.events.iter().map(|&(p, what)| (shift(p), what)));
        frames = frames.saturating_add(replay.frames);
        length = at.saturating_add(replay.seen.length);
    }
    let attempts = attempts_in(events, (frames, length), loading.as_deref(), &group[0].meta);
    let several = group.len() > 1;
    let sum = |of: fn(&PcReplay) -> u32| group.iter().map(of).fold(0, u32::saturating_add);
    let (hashes, repairs, size) = (sum(|r| r.hashes), sum(|r| r.repairs), group.iter().map(|r| r.size).sum());
    let parts = group.iter().filter(|_| several).map(|r| Part { path: r.path.clone(), frames: r.frames }).collect();
    let mut run = PcReplay {
        frames,
        hashes,
        size,
        repairs,
        parts,
        attempts,
        truncated: group.last().unwrap().truncated,
        desynced: group.iter().any(|r| r.desynced),
        own: group.iter().all(|r| r.own),
        ..group.into_iter().next().unwrap()
    };
    run.seen.length = length;
    run
}

/// Lists a PC replay file: its metadata, length and desyncs. Reads one cut short by a crash up to
/// there, or damaged. The list remembers what this finds, so a file is read once.
pub fn load_checked(path: &Path) -> Result<PcReplay, OpenError> {
    load_whole(path).map(|(replay, _)| replay)
}

fn load_whole(path: &Path) -> Result<(PcReplay, Contents), OpenError> {
    let mut reader = Reader::open(path)?;
    let known = readable(reader.version);
    let mut found = if known {
        reader.contents()?
    } else {
        Contents { meta: reader.meta()?, ..Default::default() }
    };
    if known && found.frames == 0 {
        return Err(OpenError::NoFrames);
    }
    let events = events(&found);
    let first = found.rooms.iter().map(|r| r.kind).find(|k| matches!(k, RoomKind::NewGame | RoomKind::Continue));
    let seen = Seen {
        length: found.clock.ms(found.frames),
        began: found.began,
        continues: first == Some(RoomKind::Continue),
        start_saves: found.start_saves.clone(),
        end_saves: found.end_saves.clone(),
        first: found.clock.ms(1),
        loading: found.clock.loading(found.frames),
        events,
    };
    let meta = found.meta.take().unwrap_or_default();
    let replay = PcReplay {
        attempts: attempts_in(seen.events.clone(), (found.frames, seen.length), seen.loading.as_deref(), &meta),
        seen,
        parts: Vec::new(),
        path: path.to_path_buf(),
        mods: found.mods(),
        meta,
        frames: found.frames,
        hashes: found.hashes,
        size: reader.len,
        format_version: reader.version,
        truncated: known && !found.complete,
        desynced: found.desynced,
        repairs: found.repairs,
        own: false,
    };
    Ok((replay, found))
}

pub fn load(path: &Path) -> Option<PcReplay> {
    if !path.is_file() || path.extension()?.to_str()? != EXTENSION {
        return None;
    }
    load_checked(path).ok()
}

/// Every saved PC recording, newest first, with the ones this PC made marked.
pub fn recordings(data: &Path) -> Vec<PcReplay> {
    let recorded_sizes: HashSet<u64> = recorded(data).into_iter().map(|(_, size)| size).collect();
    let mut replays = list(&root(data));
    for replay in &mut replays {
        replay.own = recorded_sizes.contains(&replay.size);
        if replay.truncated && replay.own {
            noted_saves(data, &replay.path, &mut replay.seen.end_saves);
        }
    }
    replays
}

fn list(root: &Path) -> Vec<PcReplay> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(EXTENSION))
        .collect();
    let mut replays = crate::index::read_all(&root.join(replays::INDEX), paths, crate::checks::path, load);
    replays.sort_by(|a, b| {
        (b.meta.started, b.path.file_stem()).cmp(&(a.meta.started, a.path.file_stem()))
    });
    replays
}

/// The timeline's markers (levels, loads, pauses and desyncs), up to the first damage.
#[cfg(test)]
pub fn timeline(path: &Path) -> Result<Vec<replays::Marker>, OpenError> {
    Ok(open_contents(path)?.markers)
}

/// The timeline's markers and the rooms, which older files only have the levels for.
#[cfg(test)]
pub fn timeline_and_rooms(
    path: &Path,
) -> Result<(Vec<replays::Marker>, Vec<replays::RoomSplit>), OpenError> {
    let found = open_contents(path)?;
    Ok((found.markers, found.rooms))
}

/// The rooms of a run in these files.
pub fn rooms(paths: &[PathBuf]) -> Result<Vec<replays::RoomSplit>, OpenError> {
    let mut rooms = Vec::new();
    let mut base = 0;
    for path in paths {
        let found = open_contents(path)?;
        rooms.extend(found.rooms.into_iter().map(|room| room.later(base)));
        base += found.frames;
    }
    Ok(rooms)
}

pub(crate) struct PcChainDetails {
    pub rooms: Vec<replays::RoomSplit>,
    pub start_saves: BTreeMap<String, String>,
    pub end_saves: BTreeMap<String, String>,
}

/// What tells whether a recording carries on from another. Reads up to the first damage.
pub(crate) fn chain_details(path: &Path) -> Result<PcChainDetails, OpenError> {
    Ok(open_contents(path)?.chain_details())
}

/// For combined runs: what the list shows of a file, what tells whether it carries on from another, and the
/// SHA-256 of all of it.
pub(crate) fn inspect_for_combine(path: &Path) -> Result<(PcReplay, PcChainDetails, String), OpenError> {
    let (replay, mut found) = load_whole(path)?;
    if !readable(replay.format_version) {
        return Err(OpenError::UnsupportedFormat(replay.format_version));
    }
    let mut file = BufReader::new(replays::HashingReader::new(File::open(path)?));
    replays::drain_to_eof(&mut file)?;
    Ok((replay, found.chain_details(), file.into_inner().finalize_hex()))
}

/// Opens a PC replay for playback, checking every byte. A damaged file opens up to the damage.
/// Refuses GameCube (`PODR`) files and unsupported format versions.
pub fn open_for_playback(path: &Path) -> Result<PcPlaybackData, OpenError> {
    playback_data(&mut open_contents(path)?)
}

fn playback_data(found: &mut Contents) -> Result<PcPlaybackData, OpenError> {
    let saves = found.saves.take().transpose()?;
    if found.frames == 0 {
        return Err(OpenError::NoFrames);
    }
    Ok(PcPlaybackData {
        mods: found.mods(),
        meta: found.meta.take().unwrap_or_default(),
        saves: saves.unwrap_or_default(),
    })
}

/// Validates and copies an external `.podrace-pc` file into Podrace's PC replays folder.
pub fn import(src: &Path, root: &Path) -> Result<PathBuf, OpenError> {
    let data = open_for_playback(src)?;
    fs::create_dir_all(root)?;
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let (y, mo, d, h, mi, s) = replays::civil(data.meta.started);
            format!("{y:04}-{mo:02}-{d:02}_{h:02}{mi:02}{s:02}")
        });
    let mut dst = root.join(format!("{stem}.{EXTENSION}"));
    let mut n = 2;
    while dst.exists() {
        dst = root.join(format!("{stem}-{n}.{EXTENSION}"));
        n += 1;
    }
    copy_whole(src, &dst)?;
    Ok(dst)
}

/// Copies a saved PC replay to `dst` to share with another runner.
pub fn export(src: &Path, dst: &Path) -> io::Result<()> {
    if fs::canonicalize(src)? == fs::canonicalize(dst).unwrap_or_default() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "that's the replay itself. Choose another name or folder",
        ));
    }
    copy_whole(src, dst)
}

/// Copies beside `dst` first, so a full disk doesn't leave half a replay or lose an older one.
pub(crate) fn copy_whole(src: &Path, dst: &Path) -> io::Result<()> {
    let mut part = dst.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    fs::copy(src, &part)
        .and_then(|_| fs::rename(&part, dst))
        .inspect_err(|_| {
            let _ = fs::remove_file(&part);
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Seek, SeekFrom, Write};

    fn sample_meta() -> PcMeta {
        PcMeta {
            game: podrace_proto::PC_JP_1_0.into(),
            version: "0.7.29".into(),
            commit: "0123abcd".into(),
            link_compat: Some(podrace_proto::LINK_COMPAT),
            started: 1_796_481_845,
            room: "ABCD".into(),
            seat: 0,
            me: "Alice".into(),
            partner: "Bob".into(),
            solo: false,
            all_effects: true,
            delay: 2,
            exe_sha256: pc::JP_SHA256.into(),
            session: 0,
            start: String::new(),
            practice: false,
        }
    }

    fn sample_mods() -> Vec<Used> {
        vec![Used {
            id: crate::mods::BABY_MENU.into(),
            name: "Baby menu".into(),
            author: "Someone".into(),
            version: "1.0".into(),
            hash: "0123456789abcdef".into(),
            changes_game: true,
            added: false,
            seats: vec![0, 1],
            ..Used::default()
        }]
    }

    fn sample_saves() -> pc_saves::Saves {
        pc_saves::Saves::from([
            (pc_saves::OPTIONS.to_string(), vec![1; 512]),
            ("lsw_0/LSW.BIN".to_string(), vec![2; 532]),
            ("lsw_0/CODE.BIN".to_string(), vec![3; 4]),
        ])
    }

    /// Carries on from the last chunk's checksum, as podrace-pc.dll does.
    fn append(path: &Path, tag: u8, payload: &[u8]) {
        let mut file = fs::OpenOptions::new().read(true).append(true).open(path).unwrap();
        file.seek(SeekFrom::End(-4)).unwrap();
        let mut last = [0u8; 4];
        file.read_exact(&mut last).unwrap();
        let sum = crc32fast::Hasher::new_with_initial(u32::from_le_bytes(last));
        Writer { file, sum }.chunk(tag, payload).unwrap();
    }

    /// The file as an older Podrace wrote it: another version, and no checksums.
    fn as_version(path: &Path, version: u16) -> PathBuf {
        let bytes = fs::read(path).unwrap();
        let mut old = bytes[..8].to_vec();
        old[4..6].copy_from_slice(&version.to_le_bytes());
        let mut at = 8;
        while at < bytes.len() {
            let end = at + 5 + word(&bytes, at + 1) as usize;
            old.extend_from_slice(&bytes[at..end]);
            at = end + 4;
        }
        let out = path.with_file_name(format!("v{version}.{EXTENSION}"));
        fs::write(&out, old).unwrap();
        out
    }

    pub(crate) fn append_frames_chunk(path: &Path, first: u32, pads: &[(u16, u16)], hashes: &[(u32, u32)]) {
        let mut payload = Vec::new();
        payload.extend_from_slice(&first.to_le_bytes());
        payload.extend_from_slice(&(pads.len() as u16).to_le_bytes());
        payload.extend_from_slice(&(hashes.len() as u16).to_le_bytes());
        for &(p0, p1) in pads {
            payload.extend_from_slice(&p0.to_le_bytes());
            payload.extend_from_slice(&p1.to_le_bytes());
        }
        for &(frame, hash) in hashes {
            payload.extend_from_slice(&frame.to_le_bytes());
            payload.extend_from_slice(&hash.to_le_bytes());
        }
        append(path, TAG_FRAMES, &payload);
    }

    fn append_footer(path: &Path, total_frames: u32, total_hashes: u32) {
        let mut payload = Vec::with_capacity(12);
        payload.extend_from_slice(&total_frames.to_le_bytes());
        payload.extend_from_slice(&total_hashes.to_le_bytes());
        payload.extend_from_slice(FOOTER_MAGIC);
        append(path, TAG_FOOTER, &payload);
    }

    /// How many frames of a recording can be watched.
    fn playable(path: &Path) -> u32 {
        open_for_playback(path).map_or(0, |_| open_contents(path).unwrap().frames)
    }

    #[test]
    fn creates_loads_and_opens_pc_replay_with_saves_and_metadata() {
        let root = tempfile::tempdir().unwrap();
        let meta = sample_meta();
        let saves = sample_saves();
        let path = create(root.path(), &meta, &sample_mods(), &saves).unwrap();
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some(EXTENSION));

        let pads = vec![(0x0010, 0x0002); 90];
        append_frames_chunk(&path, 1, &pads, &[(1, 0x11223344), (60, 0x55667788)]);
        append_footer(&path, 90, 2);
        finish(&path).unwrap();
        assert!(path.is_file());

        let listed = list(root.path());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].frames, 90);
        assert_eq!(listed[0].hashes, 2);
        assert!(!listed[0].truncated);
        assert_eq!(listed[0].meta, meta);
        assert_eq!(listed[0].mods, sample_mods());
        assert_eq!(listed[0].compatibility(), Compatibility::Compatible);
        assert!(listed[0].can_play());

        let opened = open_for_playback(&path).unwrap();
        assert_eq!(load(&path).unwrap().frames, 90);
        assert_eq!(opened.meta, meta);
        assert_eq!(opened.mods, sample_mods());
        assert_eq!(opened.saves, saves);
    }

    /// A SUMMARY entry: a frame, when it was, and the level.
    fn summary(frame: u32, ms: u32, level: i32) -> [u8; SUMMARY_BYTES] {
        let mut entry = [0; SUMMARY_BYTES];
        entry[..4].copy_from_slice(&frame.to_le_bytes());
        entry[4..8].copy_from_slice(&ms.to_le_bytes());
        entry[8..12].copy_from_slice(&level.to_le_bytes());
        entry
    }

    /// The game asks for a chapter's outro at `end`.
    fn room(start: u32, end: u32, level: i32, kind: u8) -> Vec<u8> {
        let mut out = Vec::new();
        for n in [start, end, level as u32] {
            out.extend(n.to_le_bytes());
        }
        out.extend([kind, 1, 1, 0, b'x']);
        out
    }

    #[test]
    fn a_run_is_timed_in_real_time_through_its_loads() {
        let mut clock = Clock::default();
        // Half a second of play, a load of two seconds, and play again.
        clock.summary(&[summary(1, 16, 124), summary(30, 500, 124), summary(41, 2700, 2), summary(60, 3017, 2)].concat());
        clock.event(&[1u32, 40, 667].map(u32::to_le_bytes).concat());
        clock.event(&[2u32, 40, 2667].map(u32::to_le_bytes).concat());
        assert_eq!([1, 30, 41, 60].map(|f| clock.ms(f)), [16, 500, 2700, 3017]);
        assert_eq!(clock.ms(36), 600);
        assert_eq!(clock.ms(42), 2716);
        assert_eq!(clock.ms(90), 3517);
        // Never past the next time it knows, and in order throughout.
        assert!((1..120).all(|f| clock.ms(f) <= clock.ms(f + 1)));
        // Files from before they had times go by frames.
        assert_eq!(Clock::default().ms(90), 1500);
    }

    #[test]
    fn loads_are_left_out_as_the_autosplitter_does() {
        let mut clock = Clock::default();
        let event = |clock: &mut Clock, kind: u32, frame: u32, ms: u32| {
            clock.event(&[kind, frame, ms].map(u32::to_le_bytes).concat());
        };
        // The first of the diner's own loads and the way into Negotiations, as a real recording has them.
        clock.summary(&[summary(1, 838, -1), summary(510, 9350, -1), summary(513, 10_434, 124), summary(960, 17_937, 124)].concat());
        event(&mut clock, EVENT_ROOM_BUILT, 512, 10_406);
        event(&mut clock, EVENT_ROOM_BUILT, 968, 19_087);
        event(&mut clock, EVENT_LOAD, 969, 20_123);
        event(&mut clock, EVENT_LOADED, 969, 20_124);
        clock.summary(&[summary(969, 20_123, 123), summary(6720, 116_004, 123)].concat());
        event(&mut clock, EVENT_LOAD, 6745, 116_445);
        event(&mut clock, EVENT_LOADED, 6745, 116_469);
        clock.summary(&[summary(6746, 116_469, -1), summary(6810, 117_507, -1)].concat());
        event(&mut clock, EVENT_ROOM_BUILT, 6812, 117_587);
        // The room behind the first one loads during its first step.
        event(&mut clock, EVENT_LOAD, 6813, 117_629);
        event(&mut clock, EVENT_ROOM_BUILT, 6813, 117_630);
        event(&mut clock, EVENT_LOADED, 6813, 117_645);
        clock.summary(&[summary(6813, 117_629, 2), summary(6840, 118_079, 2)].concat());
        // The same level again, which has no entry of its own.
        event(&mut clock, EVENT_ROOM_BUILT, 6850, 118_300);
        event(&mut clock, EVENT_LOAD, 6851, 118_900);
        event(&mut clock, EVENT_LOADED, 6851, 118_910);
        clock.summary(&summary(6870, 119_217, 2));
        let expected = [(9383, 10_434), (18_070, 20_124), (116_421, 116_469), (117_540, 117_645), (118_246, 118_910)];
        let found = clock.loading(6870).unwrap();
        assert_eq!(found.len(), expected.len());
        for (found, expected) in found.iter().zip(expected) {
            assert!(found.0.abs_diff(expected.0) <= 1 && found.1 == expected.1, "{found:?} {expected:?}");
        }
        // Nothing past where the file was cut short, and nothing to go by in one without times.
        assert_eq!(clock.loading(6812).unwrap().len(), 3);
        assert_eq!(Clock::default().loading(600), None);
    }

    #[test]
    fn an_attempt_is_as_long_as_it_took_with_its_loads() {
        // The Diner loads for two seconds each time, without a frame.
        let at = |frame: u32, loads: u32| Point { frame, ms: frame * 1000 / 60 + loads * 2000 };
        let events = vec![
            (at(1, 0), What::Level(124)), (at(600, 0), What::NewGame), (at(630, 1), What::Level(123)), (at(1200, 1), What::Level(124)),
            (at(1800, 1), What::NewGame), (at(1830, 2), What::Level(123)),
        ];
        let found = attempts_in(events, (3000, 54_000), None, &PcMeta::default());
        // The first shows five seconds of the title screen after it, and the second all of that before it.
        let times: Vec<_> = found.iter().map(|a| (a.start, a.end, a.began, a.length)).collect();
        assert_eq!(times, [(0, 1499, 0, Some(27_000)), (1199, 3000, 22_000, Some(32_000))]);
    }

    #[test]
    fn closing_the_game_is_a_load_of_up_to_ten_seconds() {
        let part = |began: u64, events: Vec<(Point, What)>| PcReplay {
            frames: 6000,
            seen: Seen { events, length: 100_000, began: Some(began), first: 800, loading: Some(vec![(5_000, 7_000)]), ..Seen::default() },
            ..PcReplay::default()
        };
        let at = |frame: u32| Point { frame, ms: frame * 1000 / 60 };
        for (closed, counted) in [(4_000, 4_800), (60_000, 10_000)] {
            let first = part(1_000_000, vec![(at(60), What::NewGame), (at(120), What::Level(2))]);
            let next = part(1_100_000 + closed, vec![(at(500), What::Loaded)]);
            let whole = merge(vec![first.clone(), next.clone()]);
            let [Attempt { start: 0, end: 12_000, run, length, .. }] = &whole.attempts[..] else { panic!("{whole:?}") };
            let again = 100_000 + closed as u32;
            assert_eq!((*length, whole.length()), (Some(again + 100_000), Some(again + 100_000)));
            let loads = vec![(5_000, 7_000), (100_000, 100_000 + counted), (again + 5_000, again + 7_000)];
            assert_eq!(run.loading.as_ref(), Some(&loads));
            // One that doesn't say leaves the whole run without a loadless time.
            let old = PcReplay { seen: Seen { loading: None, ..next.seen.clone() }, ..next };
            assert_eq!(merge(vec![first, old]).run().unwrap().loading, None);
        }
    }

    /// Prints the loads of real recordings: PODRACE_PC_REPLAYS=a.podrace-pc:b.podrace-pc
    #[test]
    #[ignore = "needs recordings"]
    fn loads_of_real_recordings() {
        for path in std::env::split_paths(&std::env::var_os("PODRACE_PC_REPLAYS").unwrap()) {
            let replay = load_checked(&path).unwrap();
            let loads = replay.seen.loading.unwrap_or_default();
            let sum: u32 = loads.iter().map(|(from, to)| to - from).sum();
            println!("{}: {} ms, {sum} of them loading: {loads:?}", path.display(), replay.seen.length);
        }
    }

    #[test]
    fn the_save_table_and_free_play_are_read_from_the_recording() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &[], &sample_saves()).unwrap();
        let old = path.with_file_name("old.podrace-pc");
        for (path, knows) in [(&path, true), (&old, false)] {
            if !knows {
                fs::copy(create(root.path(), &sample_meta(), &[], &sample_saves()).unwrap(), path).unwrap();
            }
            append_frames_chunk(path, 1, &vec![(0, 0); 600], &[(1, 1)]);
            let levels = [summary(1, 0, 124), summary(60, 1000, 123), summary(120, 2000, 2), summary(500, 12_000, 5)];
            append(path, TAG_SUMMARY, &levels.concat());
            if knows {
                let entry = |frame: u32, kind: u8, place: u8, value: u16| {
                    [&frame.to_le_bytes()[..], &[kind, place], &value.to_le_bytes()].concat()
                };
                append(path, TAG_PROGRESS, &[entry(1, 1, 0, 1), entry(1, 2, 0, 0), entry(220, 3, 0, 2), entry(520, 1, 0, 0x0a0f)].concat());
                append(path, TAG_BEGAN, &1_796_481_848_250u64.to_le_bytes());
            }
            // Written as the run goes, so in more than one part.
            append(path, TAG_ROOMS, &room(50, 0, 124, 3));
            append(path, TAG_ROOMS, &room(120, 490, 2, 2));
            append_footer(path, 600, 1);
            let replay = load_checked(path).unwrap();
            let run = replay.run().unwrap();
            assert_eq!(run.ends.len(), 1);
            assert_eq!(run.ends[0].free_play, knows.then_some(false));
            assert_eq!(run.ends[0].shown.map(|at| at.frame), knows.then_some(220));
            assert_eq!(run.table.map(|t| t[0].bits), knows.then_some(0x0a0f));
            assert_eq!(run.evidence().iter().any(|l| l == runs::NOT_IN_IT), !knows);
            // A combined run gets the real times and the moment they count from (`RunTimeline`).
            let (replay, details, _) = inspect_for_combine(path).unwrap();
            assert_eq!((replay.frames, details.rooms.len()), (600, 2));
            let found = open_contents(path).unwrap();
            assert_eq!(found.began, knows.then_some(1_796_481_848_250));
            assert_eq!(found.clock.ms(120), 2000);
            assert!(!details.start_saves.is_empty());
        }
    }

    #[test]
    fn a_list_notices_damage() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &[], &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(1, 2); 60], &[(1, 1)]);
        append_frames_chunk(&path, 61, &vec![(1, 2); 60], &[(61, 1)]);
        append_footer(&path, 120, 2);
        assert!(!load_checked(&path).unwrap().truncated);
        // A changed pad in the second half, which leaves every length as it was.
        let mut bytes = fs::read(&path).unwrap();
        let at = bytes.len() - 60;
        bytes[at] ^= 1;
        fs::write(&path, bytes).unwrap();
        let replay = load_checked(&path).unwrap();
        assert!(replay.truncated);
        assert_eq!(replay.frames, 60);
    }

    #[test]
    fn only_a_recording_finished_here_counts_as_this_pcs() {
        let data = tempfile::tempdir().unwrap();
        let root = root(data.path());
        let path = create(&root, &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &[(0x0010, 0x0002); 90], &[(1, 0x11223344)]);
        append_footer(&path, 90, 1);
        assert!(!recorded_here(data.path(), &path));
        finish(&path).unwrap();
        remember(data.path(), &path).unwrap();
        assert!(recorded_here(data.path(), &path));
        assert!(recordings(data.path())[0].own);

        // The same size, but one byte differs.
        let mut bytes = fs::read(&path).unwrap();
        let at = bytes.len() / 2;
        bytes[at] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(!recorded_here(data.path(), &path));
    }

    #[test]
    fn exporting_onto_itself_keeps_the_replay() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(export(&path, &path).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);

        let copy = root.path().join("copy.podrace-pc");
        fs::write(&copy, b"an older export").unwrap();
        export(&path, &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), before);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn crashed_pc_replay_without_footer_and_with_truncated_tail_still_loads() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(1, 2); 60], &[(1, 0xaaaa), (30, 0xbbbb)]);
        append_frames_chunk(&path, 61, &vec![(3, 4); 60], &[(61, 0xcccc), (90, 0xdddd)]);
        // Simulate a crash mid-write on a third chunk.
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[TAG_FRAMES, 0xff, 0x00, 0x00, 0x00, 0x79, 0x00, 0x00, 0x00])
            .unwrap();

        drop(file);
        finish(&path).unwrap();
        let replay = load(&path).unwrap();
        assert_eq!(replay.frames, 120);
        assert_eq!(replay.hashes, 4);
        assert!(replay.truncated);
        assert!(replay.can_play());

        let opened = open_for_playback(&path).unwrap();
        assert_eq!(load(&path).unwrap().frames, 120);
        assert_eq!(opened.saves, sample_saves());
    }

    #[test]
    fn finish_preserves_a_recording_it_cannot_inspect() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("broken.podrace-pc");
        fs::write(&path, b"bad header").unwrap();
        assert!(finish(&path).is_err());
        assert_eq!(fs::read(path).unwrap(), b"bad header");
    }

    #[test]
    fn joined_timeline_keeps_menus_and_maps_both_sides_of_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = create(dir.path(), &sample_meta(), &[], &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &[(0, 0); 30], &[(1, 1)]);
        assert!(finish(&path).unwrap().unwrap().truncated);
        append_footer(&path, 30, 1);
        let (run, _) = RunTimeline::open(&[path.clone(), path]).unwrap();
        assert_eq!(run.locate(0), None);
        assert_eq!(run.locate(30), Some((0, 30)));
        assert_eq!(run.locate(31), Some((1, 1)));
        assert_eq!(run.locate(60), Some((1, 30)));
        assert_eq!(run.locate(61), None);
        let file = dir.path().join("timeline.txt");
        let parts = [("a".into(), "b".into()), ("c d".into(), String::new())];
        for (view, line) in [(None, ""), (Some((21, 45)), "view 21 45\n")] {
            run.write(&file, &parts, view).unwrap();
            assert_eq!(
                fs::read_to_string(&file).unwrap(),
                format!("part 0 30\ta\tb\npart 30 30\tc d\t\n{line}clock 1 16\n1 5 -1\nclock 31 516\n31 5 -1\n")
            );
        }
        assert!(run.write(&file, &[("a\nb".into(), String::new())], None).is_err());
    }

    #[test]
    fn a_restart_keeps_its_boot_movie_and_the_time_between_games() {
        let dir = tempfile::tempdir().unwrap();
        let event = |kind: u32, frame: u32, ms: u32| [kind, frame, ms].map(u32::to_le_bytes).concat();
        let made = |name: &str, began: u64, movie: &[Vec<u8>]| {
            let path = dir.path().join(name);
            fs::copy(create(dir.path(), &sample_meta(), &[], &sample_saves()).unwrap(), &path).unwrap();
            append_frames_chunk(&path, 1, &[(0, 0); 120], &[(1, 1)]);
            append(&path, TAG_SUMMARY, &[summary(1, 800, 124), summary(60, 5000, 124)].concat());
            movie.iter().for_each(|movie| append(&path, TAG_EVENT, movie));
            append(&path, TAG_BEGAN, &began.to_le_bytes());
            append_footer(&path, 120, 1);
            path
        };
        let skipped = [event(EVENT_MOVIE, 60, 5000), event(EVENT_MOVIE_ENDED, 90, 5500)];
        // The second game was closed during its movie, and the third is from before replays had it.
        let paths = [made("a", 1_000_000, &skipped), made("b", 1_010_000, &skipped[..1]), made("c", 1_020_000, &[])];
        let (run, _) = RunTimeline::open(&paths).unwrap();
        let file = dir.path().join("timeline.txt");
        run.write(&file, &[("a".into(), String::new()), ("b".into(), String::new()), ("c".into(), String::new())], None).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let lines = |of: &str| text.lines().filter_map(|l| l.strip_prefix(of)).map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(lines("movie "), ["60 90", "180 241"]);
        assert_eq!(lines("clock "), ["1 800", "60 5000", "121 10800", "180 15000", "241 20800", "300 25000"]);
    }

    #[test]
    fn a_video_has_the_time_between_games_of_a_sitting_and_little_of_a_night() {
        let dir = tempfile::tempdir().unwrap();
        let made = |name: &str, began: u64, session: u64| {
            let path = dir.path().join(name);
            let meta = PcMeta { session, ..sample_meta() };
            fs::copy(create(dir.path(), &meta, &[], &sample_saves()).unwrap(), &path).unwrap();
            append_frames_chunk(&path, 1, &[(0, 0); 120], &[(1, 1)]);
            append(&path, TAG_SUMMARY, &summary(1, 800, 124));
            append(&path, TAG_BEGAN, &began.to_le_bytes());
            append_footer(&path, 120, 1);
            path
        };
        // Restarted after a minute, carried on an hour later, and restarted again.
        let paths = [made("a", 1_000_000, 7), made("b", 1_060_000, 7), made("c", 4_660_000, 9), made("d", 4_700_000, 9)];
        let clocks = |run: RunTimeline| {
            let file = dir.path().join("timeline.txt");
            run.write(&file, &["a", "b", "c", "d"].map(|name| (name.to_owned(), String::new())), None).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            text.lines().filter_map(|l| l.strip_prefix("clock ")).map(str::to_owned).collect::<Vec<_>>()
        };
        let (watched, _) = RunTimeline::open(&paths).unwrap();
        assert_eq!(watched.length_ms, 3_702_783);
        assert_eq!(clocks(watched), ["1 800", "121 60800", "241 3660800", "361 3700800"]);
        let (video, _) = RunTimeline::open_for_video(&paths).unwrap();
        assert_eq!(video.length_ms, 120_566);
        assert_eq!(clocks(video), ["1 800", "121 60800", "241 78583", "361 118583"]);
    }

    #[test]
    fn finish_deletes_short_pc_recordings() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 30], &[(1, 0x1234)]);
        append_footer(&path, 30, 1);
        finish(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn refuses_gamecube_replays_as_pc_replays_and_pc_replays_as_gamecube() {
        let root = tempfile::tempdir().unwrap();
        // Create a real GameCube replay.
        let gc_meta = replays::Meta {
            started: 100,
            solo: true,
            ..Default::default()
        };
        let gc_path = replays::create(root.path(), &gc_meta, None, &Default::default()).unwrap();
        // Opening it as a PC replay must fail with GameCubeReplay.
        assert!(matches!(
            open_for_playback(&gc_path),
            Err(OpenError::GameCubeReplay)
        ));
        // Even if renamed to .podrace-pc, PC loader must reject it.
        let renamed_gc = root.path().join("sneaky.podrace-pc");
        fs::copy(&gc_path, &renamed_gc).unwrap();
        assert!(load(&renamed_gc).is_none());
        assert!(matches!(
            import(&renamed_gc, root.path()),
            Err(OpenError::GameCubeReplay)
        ));

        // Create a real PC replay.
        let pc_path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&pc_path, 1, &vec![(0, 0); 60], &[(1, 0x1234)]);
        append_footer(&pc_path, 60, 1);
        // Opening it as a GameCube replay must fail, even if renamed to .podrace.
        let renamed_pc = root.path().join("sneaky.podrace");
        fs::copy(&pc_path, &renamed_pc).unwrap();
        assert!(replays::load(&renamed_pc).is_none());
        let err = replays::PlaybackFiles::open(&renamed_pc, None).err().unwrap();
        assert!(
            err.to_string().contains("PC replay"),
            "expected clear wrong-kind error, got: {err}"
        );
    }

    #[test]
    fn rejects_invalid_saves_and_future_format_versions() {
        let root = tempfile::tempdir().unwrap();
        // Corrupt SAVES chunk with path traversal.
        let bad_saves = root.path().join("bad_saves.podrace-pc");
        {
            let bad = pc_saves::Saves::from([("../evil".into(), vec![0; 4])]);
            let mut writer = Writer::new(File::create(&bad_saves).unwrap()).unwrap();
            writer.chunk(TAG_SAVES, &encode_saves(&bad).unwrap()).unwrap();
        }
        append_frames_chunk(&bad_saves, 1, &vec![(0, 0); 60], &[(1, 1)]);
        assert!(matches!(
            open_for_playback(&bad_saves),
            Err(OpenError::InvalidSaves)
        ));

        // A future format version.
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &[(0, 0); 60], &[(1, 1)]);
        let future = as_version(&path, FORMAT_PACKED + 1);
        assert!(matches!(
            open_for_playback(&future),
            Err(OpenError::UnsupportedFormat(6))
        ));
        let summary = load(&future).unwrap();
        assert_eq!(summary.compatibility(), Compatibility::UnsupportedFormat(6));
        assert!(!summary.can_play());
        assert!(summary.compatibility().message().unwrap().contains("v6"));
    }

    #[test]
    fn a_desynced_run_never_looks_clean() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 60], &[(1, 1)]);
        assert_eq!(load(&path).unwrap().desync_label(), None);

        let event = |kind: u32| {
            let words = [kind, 0, 40, 45, 60, 1];
            let payload: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            append(&path, TAG_DESYNC, &payload);
        };
        event(1);
        let crashed = load(&path).unwrap();
        assert_eq!(crashed.desync_label().as_deref(), Some("Desynced"));
        event(2);
        append_frames_chunk(&path, 61, &vec![(0, 0); 60], &[]);
        append_footer(&path, 120, 1);
        let replay = load(&path).unwrap();
        assert_eq!(replay.desync_label().as_deref(), Some("Desynced, repaired once"));
        assert_eq!((replay.frames, replay.truncated), (120, false));
        assert!(replay.can_play() && replay.compatibility().is_compatible());
        assert_eq!(playable(&path), 120);
        // Version 3 said so in its header, and may have stopped before saying more.
        assert!(load(&as_version(&path, FORMAT_DESYNCED)).unwrap().desynced);
        // A copy to share says the same.
        let copy = import(&path, root.path()).unwrap();
        assert_eq!(load(&copy).unwrap().repairs, 1);
    }

    /// The same bytes as pc/replay-test.c holds: what a 1.0 file is, for good.
    #[test]
    fn writes_the_bytes_the_format_promises() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixed.podrace-pc");
        let mut writer = Writer::new(File::create(&path).unwrap()).unwrap();
        writer.chunk(TAG_META, b"{}").unwrap();
        writer.chunk(TAG_FOOTER, b"").unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            [
                b'P', b'O', b'D', b'P', 4, 0, 0, 0, // header
                1, 2, 0, 0, 0, b'{', b'}', 0x62, 0x71, 0x31, 0xb6, // META
                4, 0, 0, 0, 0, 0x90, 0x34, 0xe5, 0x94, // FOOTER
            ]
        );
    }

    #[test]
    fn every_older_version_still_opens() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &[(1, 2); 60], &[(1, 1)]);
        append_footer(&path, 60, 1);
        for version in 1..FORMAT_VERSION {
            let old = as_version(&path, version);
            let listed = load(&old).unwrap();
            assert_eq!((listed.frames, listed.truncated), (60, false), "v{version}");
            assert_eq!(listed.desynced, version == FORMAT_DESYNCED);
            assert!(listed.can_play());
            let opened = open_for_playback(&old).unwrap();
            assert_eq!((load(&path).unwrap().frames, opened.saves), (60, sample_saves()));
        }
        // A file without a list of mods.
        let path = root.path().join(format!("no-list.{EXTENSION}"));
        let mut writer = Writer::new(File::create(&path).unwrap()).unwrap();
        writer.chunk(TAG_META, &serde_json::to_vec(&sample_meta()).unwrap()).unwrap();
        append_frames_chunk(&path, 1, &[(1, 2); 60], &[(1, 1)]);
        assert_eq!(load(&path).unwrap().mods, []);
        // A list this Podrace can't read isn't the same as no mods.
        append(&path, TAG_MODS, b"[]");
        assert_eq!(load(&path).unwrap().mods[0].name, "unknown");
        append(&path, TAG_MODS, br#"{"mods":[],"later":1}"#);
        assert_eq!(open_for_playback(&path).unwrap().mods, []);
        // Metadata from before a field existed reads too.
        let old: PcMeta = serde_json::from_str(r#"{"version":"0.7.29","delay":3}"#).unwrap();
        assert_eq!((old.delay, old.all_effects, old.commit.as_str()), (3, true, ""));
    }

    /// A recording with states in it that are much alike, as the game's are.
    pub(crate) fn with_states(root: &Path, footer: bool) -> PathBuf {
        with_states_for(root, footer, sample_meta(), 4)
    }

    pub(crate) fn with_states_for(root: &Path, footer: bool, meta: PcMeta, parts: u32) -> PathBuf {
        let path = create(root, &meta, &sample_mods(), &sample_saves()).unwrap();
        for part in 0..parts {
            let values = part * 5_000..part * 5_000 + 25_000;
            let state: Vec<u8> = values.flat_map(|n| n.wrapping_mul(0x9e37_79b9).to_le_bytes()).collect();
            append_frames_chunk(&path, 1 + part * 60, &[(1, 2); 60], &[(1 + part * 60, part)]);
            append(&path, 6, &[&part.to_le_bytes()[..], &state].concat());
        }
        if footer {
            append_footer(&path, parts * 60, parts);
        }
        path
    }

    #[test]
    fn a_packed_recording_is_the_same_recording() {
        let data = tempfile::tempdir().unwrap();
        let root = root(data.path());
        for footer in [true, false] {
            let path = with_states(&root, footer);
            if !footer {
                // The game crashed in the middle of a chunk.
                File::options().append(true).open(&path).unwrap().write_all(&[6, 0xff, 0, 0, 0, 1, 2, 3]).unwrap();
            }
            let (before, listed) = (fs::read(&path).unwrap(), load(&path).unwrap());
            let (opened, changed) = (open_for_playback(&path).unwrap(), fs::metadata(&path).unwrap().modified().unwrap());
            assert_eq!(ForGame::open(&path).unwrap().as_ref(), path);

            let done = finalize(data.path(), &path, None).unwrap().unwrap();
            assert_eq!((done.frames, done.truncated, done.pack_error.is_none()), (240, !footer, true));
            let packed = fs::read(&path).unwrap();
            assert!(packed.len() * 2 < before.len(), "{} of {}", packed.len(), before.len());
            assert!(recorded_here(data.path(), &path));
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), changed);
            assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
            // Whose it is can be read without unpacking it, which is how a later format is listed.
            let meta = serde_json::to_vec(&sample_meta()).unwrap();
            assert_eq!(packed[..4], before[..4]);
            assert_eq!(packed[4..8], [5, 0, 0, 0]);
            assert_eq!(packed[8..17 + meta.len()], before[8..17 + meta.len()]);

            let game = ForGame::open(&path).unwrap();
            assert_eq!(fs::read(&game).unwrap(), before);
            let unpacked = game.as_ref().to_owned();
            assert_ne!(unpacked, path);
            drop(game);
            assert!(!unpacked.exists());
            let again = load(&path).unwrap();
            assert_eq!((again.frames, again.hashes, again.truncated), (listed.frames, listed.hashes, listed.truncated));
            assert_eq!((again.meta, again.mods, again.seen.length), (listed.meta, listed.mods, listed.seen.length));
            assert!(again.size == packed.len() as u64 && again.format_version == FORMAT_VERSION);
            assert_eq!(open_for_playback(&path).unwrap().saves, opened.saves);
            // One that is packed stays as it is.
            pack(&path).unwrap();
            assert_eq!(fs::read(&path).unwrap(), packed);
            fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn a_recording_is_noted_until_it_is_finished() {
        let data = tempfile::tempdir().unwrap();
        let begin = || begin(data.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        let left = || left(data.path());
        let path = begin();
        assert_eq!(left(), [path.clone()]);
        append_frames_chunk(&path, 1, &[(1, 2); 600], &[(1, 1)]);
        assert_eq!(left(), [path.clone()]);
        append_footer(&path, 600, 1);
        // Podrace or the computer stopped while this was packed, or right after.
        let part = path.with_file_name(format!("{}a.part", packed::PACKING));
        fs::write(&part, [0; 9]).unwrap();
        pack(&path).unwrap();
        assert_eq!(left(), [path.clone()]);
        assert!(!part.exists() && !recorded_here(data.path(), &path));
        assert_eq!(finalize(data.path(), &path, None).unwrap().unwrap().frames, 600);
        assert!(left().is_empty() && recorded_here(data.path(), &path));

        // Too short to keep.
        let short = begin();
        append_footer(&short, 0, 0);
        assert!(finalize(data.path(), &short, None).unwrap().is_none() && left().is_empty() && !short.exists());
        // Another file with its name can't pass for it, and nor can what is left of it after damage.
        let elsewhere = tempfile::tempdir().unwrap();
        let theirs = PcMeta { me: "Somebody".into(), ..sample_meta() };
        let theirs = create(elsewhere.path(), &theirs, &sample_mods(), &sample_saves()).unwrap();
        for other in [fs::read(theirs).unwrap(), b"PODP".to_vec()] {
            let replaced = begin();
            fs::write(&replaced, other).unwrap();
            assert!(left().is_empty());
            fs::remove_file(&replaced).unwrap();
        }
        fs::remove_file(begin()).unwrap();
        assert!(left().is_empty());
        assert_eq!(fs::read_dir(data.path().join("pc-recording")).unwrap().count(), 0);
    }

    #[test]
    fn a_damaged_packed_file_opens_up_to_there() {
        let root = tempfile::tempdir().unwrap();
        let path = with_states(root.path(), true);
        let before = fs::read(&path).unwrap();
        pack(&path).unwrap();
        let packed = fs::read(&path).unwrap();
        let first = 8 + 5 + word(&packed, 9) as usize + 4;
        let check = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            let frames = playable(&path);
            // Not every bit matters.
            let whole = fs::read(ForGame::open(&path).unwrap()).unwrap() == before;
            assert!(load(&path).is_none_or(|replay| replay.truncated != whole && replay.frames == frames));
            frames
        };
        let damaged = |at: usize| {
            let mut bytes = packed.clone();
            bytes[at] ^= 0x10;
            check(&bytes)
        };
        let cut = |at: usize| {
            let frames = check(&packed[..at]);
            assert!(before.starts_with(&fs::read(ForGame::open(&path).unwrap()).unwrap()), "{at}");
            frames
        };
        // Its first state takes the most room, and sixty frames come before that.
        assert_eq!((damaged(first), damaged(packed.len() / 2)), (0, 60));
        assert!((60..240).contains(&cut(packed.len() * 3 / 4)));
        for at in (first..first + 20).chain(packed.len() - 20..packed.len()) {
            damaged(at);
            cut(at);
        }
        cut(first - 1);
        cut(9);
        // A later Podrace may pack it in several pieces, and what isn't one ends it.
        let pieces = before[first..].chunks(before.len() / 3).map(|piece| zstd::bulk::compress(piece, 3).unwrap());
        fs::write(&path, [packed[..first].to_vec(), pieces.collect::<Vec<_>>().concat(), b"PODP".to_vec()].concat()).unwrap();
        assert_eq!(fs::read(ForGame::open(&path).unwrap()).unwrap(), before);
    }

    #[test]
    fn only_what_this_podrace_records_is_packed() {
        let root = tempfile::tempdir().unwrap();
        let path = with_states(root.path(), true);
        for version in 1..FORMAT_VERSION {
            let old = as_version(&path, version);
            let before = fs::read(&old).unwrap();
            pack(&old).unwrap();
            assert_eq!(fs::read(&old).unwrap(), before);
        }
        // Nor is one that wouldn't get smaller.
        let small = root.path().join("small.podrace-pc");
        let mut writer = Writer::new(File::create(&small).unwrap()).unwrap();
        writer.chunk(TAG_META, b"{}").unwrap();
        writer.chunk(TAG_FOOTER, b"").unwrap();
        let before = fs::read(&small).unwrap();
        pack(&small).unwrap();
        assert_eq!(fs::read(&small).unwrap(), before);
    }

    #[test]
    fn old_recordings_pack_safely_and_keep_trust_saves_chains_index_and_seek_ids() {
        use std::collections::HashMap;
        use std::sync::atomic::AtomicBool;

        let data = tempfile::tempdir().unwrap();
        let dir = root(data.path());

        let owned = with_states(&dir, true);
        let owned_raw = fs::read(&owned).unwrap();
        let owned_mtime = fs::metadata(&owned).unwrap().modified().unwrap();
        remember(data.path(), &owned).unwrap();
        remember_saves(data.path(), &owned, &sample_saves()).unwrap();
        let owned_seek_before = crate::jump_files::pc_recording(File::open(&owned).unwrap()).unwrap().0;

        let imported = with_states_for(
            &dir,
            true,
            PcMeta { me: "Stranger".into(), started: sample_meta().started + 60, ..sample_meta() },
            5,
        );
        let imported_raw = fs::read(&imported).unwrap();

        let already_packed = with_states(&dir, true);
        pack(&already_packed).unwrap();
        let already_packed_raw = fs::read(&already_packed).unwrap();

        let old_v3 = as_version(&owned, FORMAT_DESYNCED);
        let old_v3_raw = fs::read(&old_v3).unwrap();

        let truncated = with_states(&dir, false);
        let truncated_raw = fs::read(&truncated).unwrap();

        // Damaged in the middle even though its ENDP footer is still at the end.
        let damaged = with_states(&dir, true);
        let mut damaged_raw = fs::read(&damaged).unwrap();
        let mid = damaged_raw.len() / 2;
        damaged_raw[mid] ^= 0x40;
        fs::write(&damaged, &damaged_raw).unwrap();

        // Complete v4 with trailing garbage after FOOTER.
        let trailing = with_states(&dir, true);
        File::options().append(true).open(&trailing).unwrap().write_all(b"junk").unwrap();
        let trailing_raw = fs::read(&trailing).unwrap();

        // Unfinished recording (still has its note under pc-recording/).
        let unfinished = begin(data.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&unfinished, 1, &[(1, 2); 60], &[(1, 1)]);
        append_footer(&unfinished, 60, 1);
        let unfinished_raw = fs::read(&unfinished).unwrap();

        // Two recordings already bundled into a combined run must stay as they are so they aren't suggested again.
        let seg_a = with_states_for(
            &dir,
            true,
            PcMeta { started: sample_meta().started + 120, ..sample_meta() },
            3,
        );
        let seg_b = with_states_for(
            &dir,
            true,
            PcMeta { started: sample_meta().started + 180, ..sample_meta() },
            3,
        );
        let seg_a_raw = fs::read(&seg_a).unwrap();
        let seg_b_raw = fs::read(&seg_b).unwrap();
        let combined = crate::combined_runs::create(
            &dir,
            crate::combined_runs::Platform::Pc,
            &[seg_a.clone(), seg_b.clone()],
            Some("Combined"),
        )
        .unwrap();

        #[cfg(unix)]
        let link = {
            let outside = tempfile::tempdir().unwrap();
            let target = with_states(outside.path(), true);
            let link = dir.join("linked.podrace-pc");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            (outside, target, link)
        };

        // Warm both `.index.json` and `.index-chains.json` before packing.
        let before_list = recordings(data.path());
        assert!(before_list.iter().find(|r| r.path == owned).unwrap().own);
        assert!(!before_list.iter().find(|r| r.path == imported).unwrap().own);
        let _ = crate::combined_runs::detect_chains_from_pc(&dir, &before_list, &[combined]);

        let (candidates, combined_hashes) = scan_old_to_pack(data.path());
        assert!(candidates.contains(&owned));
        assert!(candidates.contains(&imported));
        assert!(!candidates.contains(&already_packed));
        assert!(!candidates.contains(&old_v3));
        assert!(!candidates.contains(&truncated));
        assert!(!candidates.contains(&unfinished));
        assert!(!candidates.contains(&trailing));
        #[cfg(unix)]
        assert!(!candidates.contains(&link.2));

        let cancel = AtomicBool::new(false);
        let mut packed = HashMap::new();
        for path in &candidates {
            if let OldPackOutcome::Packed { size, sha256 } = pack_old_one(data.path(), path, &combined_hashes, &cancel) {
                packed.insert(path.clone(), (size, sha256));
            }
        }
        assert!(packed.contains_key(&owned));
        assert!(packed.contains_key(&imported));
        assert!(!packed.contains_key(&damaged));
        assert!(!packed.contains_key(&seg_a));
        assert!(!packed.contains_key(&seg_b));

        // Packed recordings shrink, unpack identically, keep mtime, trust, noted saves, and pc-seek ID.
        assert!(fs::metadata(&owned).unwrap().len() * 2 < owned_raw.len() as u64);
        assert_eq!(fs::metadata(&owned).unwrap().modified().unwrap(), owned_mtime);
        assert_eq!(fs::read(ForGame::open(&owned).unwrap()).unwrap(), owned_raw);
        assert_eq!(fs::read(ForGame::open(&imported).unwrap()).unwrap(), imported_raw);
        assert!(recorded_here(data.path(), &owned));
        assert!(!recorded_here(data.path(), &imported));
        let mut saves = BTreeMap::new();
        recorded::noted_saves(data.path(), &owned, &mut saves);
        assert_eq!(saves, hash_saves(&sample_saves()));
        assert_eq!(crate::jump_files::pc_recording(File::open(&owned).unwrap()).unwrap().0, owned_seek_before);

        // Untouched files are byte-for-byte unchanged.
        assert_eq!(fs::read(&already_packed).unwrap(), already_packed_raw);
        assert_eq!(fs::read(&old_v3).unwrap(), old_v3_raw);
        assert_eq!(fs::read(&truncated).unwrap(), truncated_raw);
        assert_eq!(fs::read(&damaged).unwrap(), damaged_raw);
        assert_eq!(fs::read(&trailing).unwrap(), trailing_raw);
        assert_eq!(fs::read(&unfinished).unwrap(), unfinished_raw);
        assert_eq!(fs::read(&seg_a).unwrap(), seg_a_raw);
        assert_eq!(fs::read(&seg_b).unwrap(), seg_b_raw);
        #[cfg(unix)]
        assert!(fs::symlink_metadata(&link.2).unwrap().file_type().is_symlink());

        // Restamping updates `.index.json` so the next load re-reads 0 files and sees the new sizes and `own`.
        restamp_indexes(data.path(), &packed);
        let paths: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(EXTENSION))
            .collect();
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let cached = crate::index::read_all(&dir.join(replays::INDEX), paths, crate::checks::path, |p| {
            reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            load(p)
        });
        assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(cached.iter().find(|r| r.path == owned).unwrap().size, fs::metadata(&owned).unwrap().len());
        let after_list = recordings(data.path());
        assert!(after_list.iter().find(|r| r.path == owned).unwrap().own);
        assert!(!after_list.iter().find(|r| r.path == imported).unwrap().own);
    }

    #[test]
    fn old_pack_handles_open_files_cancel_crash_before_rename_and_two_packers() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;

        let data = tempfile::tempdir().unwrap();
        let dir = root(data.path());
        let empty = HashSet::new();
        let cancel = AtomicBool::new(false);

        // 1. Open file (either raw File::open or ForGame::open) is skipped on Linux and Windows.
        let open_path = with_states(&dir, true);
        let open_raw = fs::read(&open_path).unwrap();
        {
            let _held = File::open(&open_path).unwrap();
            assert_eq!(pack_old_one(data.path(), &open_path, &empty, &cancel), OldPackOutcome::Skipped);
            assert_eq!(fs::read(&open_path).unwrap(), open_raw);
        }
        {
            let _game = ForGame::open(&open_path).unwrap();
            assert_eq!(pack_old_one(data.path(), &open_path, &empty, &cancel), OldPackOutcome::Skipped);
            assert_eq!(fs::read(&open_path).unwrap(), open_raw);
        }
        // Cancelled before starting leaves the file untouched and asks to retry later.
        cancel.store(true, std::sync::atomic::Ordering::Release);
        assert_eq!(pack_old_one(data.path(), &open_path, &empty, &cancel), OldPackOutcome::Cancelled);
        assert_eq!(fs::read(&open_path).unwrap(), open_raw);
        cancel.store(false, std::sync::atomic::Ordering::Release);

        // 2. Power cut after noting the packed hash in pc-recorded.txt / pc-recorded-saves.txt and before rename:
        //    old file is still trusted, and retrying packs cleanly without duplicate lines.
        remember(data.path(), &open_path).unwrap();
        remember_saves(data.path(), &open_path, &sample_saves()).unwrap();
        let old_sha = pc::sha256_file(&open_path).unwrap();
        let old_size = open_raw.len() as u64;
        recorded::note_packed(data.path(), &old_sha, old_size, "deadbeef", 1234).unwrap();
        assert!(recorded_here(data.path(), &open_path));
        assert!(matches!(pack_old_one(data.path(), &open_path, &empty, &cancel), OldPackOutcome::Packed { .. }));
        assert!(recorded_here(data.path(), &open_path));
        let recorded_lines = fs::read_to_string(data.path().join("pc-recorded.txt")).unwrap();
        assert_eq!(recorded_lines.lines().count(), 3);
        // Active `.packing-*` file held open is not deleted by `left()`.
        let active_part = dir.join(format!("{}active.part", packed::PACKING));
        let active_file = File::create(&active_part).unwrap();
        assert!(left(data.path()).is_empty());
        assert!(active_part.exists());
        drop(active_file);
        assert!(left(data.path()).is_empty());
        assert!(!active_part.exists());

        // 3. Two packers running at once on the same folder keep every recording intact and trusted.
        let shared: Vec<_> = (0..6)
            .map(|_| {
                let p = with_states(&dir, true);
                remember(data.path(), &p).unwrap();
                let raw = fs::read(&p).unwrap();
                (p, raw)
            })
            .collect();
        let paths: Arc<Vec<PathBuf>> = Arc::new(shared.iter().map(|(p, _)| p.clone()).collect());
        let data_path = Arc::new(data.path().to_path_buf());
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let (paths, data_path) = (paths.clone(), data_path.clone());
                std::thread::spawn(move || {
                    let cancel = AtomicBool::new(false);
                    let empty = HashSet::new();
                    for p in paths.iter() {
                        let _ = pack_old_one(&data_path, p, &empty, &cancel);
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        for (p, raw) in &shared {
            assert_eq!(fs::read(ForGame::open(p).unwrap()).unwrap(), *raw);
            assert!(recorded_here(data.path(), p));
        }
        let leftover = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(packed::PACKING));
        assert!(!leftover);

        // 4. Unwritable folder stops without damaging any recording.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro_data = tempfile::tempdir().unwrap();
            let ro_dir = root(ro_data.path());
            let file = with_states(&ro_dir, true);
            let before = fs::read(&file).unwrap();
            let set_mode = |mode| fs::set_permissions(&ro_dir, fs::Permissions::from_mode(mode)).unwrap();
            set_mode(0o500);
            let writable = File::create(ro_dir.join("probe")).is_ok();
            let outcome = pack_old_one(ro_data.path(), &file, &empty, &cancel);
            set_mode(0o700);
            if !writable {
                assert_eq!(outcome, OldPackOutcome::Stop);
                assert_eq!(fs::read(&file).unwrap(), before);
            }
        }
    }

    /// Measures packing existing recordings in a copy of a data folder:
    /// PODRACE_MEASURE_DATA=<dir> PODRACE_MEASURE_MODE=pack_all|left_then_pack|list|verify
    #[test]
    #[ignore]
    fn packs_old_recordings_measure() {
        use std::collections::HashMap;
        use std::sync::atomic::AtomicBool;
        use std::time::Instant;

        let mode = std::env::var("PODRACE_MEASURE_MODE").expect("PODRACE_MEASURE_MODE");
        let data = PathBuf::from(std::env::var_os("PODRACE_MEASURE_DATA").expect("PODRACE_MEASURE_DATA"));
        match mode.as_str() {
            "list" => {
                let began = Instant::now();
                let found = recordings(&data);
                let ms = began.elapsed().as_secs_f64() * 1000.0;
                println!("MEASURE_JSON:{}", serde_json::json!({ "list_ms": ms, "count": found.len() }));
            }
            "pack_all" | "left_then_pack" => {
                if mode == "left_then_pack" {
                    let _ = left(&data);
                }
                let scan_t0 = Instant::now();
                let (paths, combined) = scan_old_to_pack(&data);
                let scan_ms = scan_t0.elapsed().as_secs_f64() * 1000.0;
                let cancel = AtomicBool::new(false);
                let mut restamp = HashMap::new();
                let mut files = Vec::new();
                for path in &paths {
                    let before = fs::metadata(path).map_or(0, |m| m.len());
                    let t0 = Instant::now();
                    let outcome = pack_old_one(&data, path, &combined, &cancel);
                    let pack_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let after = fs::metadata(path).map_or(0, |m| m.len());
                    let label = match outcome {
                        OldPackOutcome::Packed { size, sha256 } => {
                            restamp.insert(path.clone(), (size, sha256));
                            "Packed"
                        }
                        OldPackOutcome::Skipped => "Skipped",
                        OldPackOutcome::Cancelled => "Cancelled",
                        OldPackOutcome::Stop => "Stop",
                    };
                    files.push(serde_json::json!({
                        "before": before,
                        "after": after,
                        "pack_ms": pack_ms,
                        "outcome": label,
                    }));
                    if label == "Stop" {
                        break;
                    }
                }
                let restamp_t0 = Instant::now();
                restamp_indexes(&data, &restamp);
                let restamp_ms = restamp_t0.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "MEASURE_JSON:{}",
                    serde_json::json!({ "scan_ms": scan_ms, "restamp_ms": restamp_ms, "files": files })
                );
            }
            "verify" => {
                use sha2::{Digest, Sha256};
                let mut unpacked_sha256 = BTreeMap::new();
                let mut own_map = BTreeMap::new();
                let mut seek_map = BTreeMap::new();
                for entry in fs::read_dir(root(&data)).unwrap().flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) != Some(EXTENSION) {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let mut sum = Sha256::new();
                    io::copy(&mut as_recorded(File::open(&path).unwrap()).unwrap(), &mut sum).unwrap();
                    unpacked_sha256.insert(name.clone(), format!("{:x}", sum.finalize()));
                    own_map.insert(name.clone(), recorded_here(&data, &path));
                    let seek_id = crate::jump_files::pc_recording(File::open(&path).unwrap()).unwrap().0;
                    seek_map.insert(name, seek_id);
                }
                println!(
                    "MEASURE_JSON:{}",
                    serde_json::json!({
                        "unpacked_sha256": unpacked_sha256,
                        "recorded_here": own_map,
                        "seek_id": seek_map,
                    })
                );
            }
            other => panic!("unknown mode {other}"),
        }
    }

    /// How small real recordings get, and what that takes: PODRACE_PC_REPLAYS=a.podrace-pc:b.podrace-pc
    #[test]
    #[ignore]
    fn packs_real_recordings() {
        fn timed<T>(work: impl FnOnce() -> T) -> (T, std::time::Duration) {
            let began = std::time::Instant::now();
            (work(), began.elapsed())
        }
        let root = tempfile::tempdir().unwrap();
        for path in std::env::split_paths(&std::env::var_os("PODRACE_PC_REPLAYS").expect("recordings")) {
            let copy = root.path().join("copy.podrace-pc");
            fs::copy(ForGame::open(&path).unwrap(), &copy).unwrap();
            let (whole, (before, read)) = (fs::read(&copy).unwrap(), timed(|| load(&copy).unwrap()));
            let ((), packing) = timed(|| pack(&copy).unwrap());
            let (game, unpacking) = timed(|| ForGame::open(&copy).unwrap());
            let (after, read_packed) = timed(|| load(&copy).unwrap());
            assert!(fs::read(game).unwrap() == whole);
            assert_eq!((after.frames, after.seen.length), (before.frames, before.seen.length));
            let (was, is) = (before.size as f64 / 1e6, after.size as f64 / 1e6);
            println!(
                "{}: {was:.2} MB, packed {is:.2} MB, {:.1} MB an hour. Packing {packing:.1?}, unpacking {unpacking:.1?}, listing {read:.1?}, packed {read_packed:.1?}",
                path.display(), is / f64::from(before.seen.length) * 3_600_000.0,
            );
        }
    }

    #[test]
    fn a_cut_or_damaged_file_opens_up_to_there() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        let start = fs::metadata(&path).unwrap().len() as usize;
        append_frames_chunk(&path, 1, &[(1, 2); 60], &[(1, 1)]);
        let second = fs::metadata(&path).unwrap().len() as usize;
        // A chunk from a later Podrace is skipped.
        append(&path, 0xee, b"later");
        append_frames_chunk(&path, 61, &[(3, 4); 60], &[(61, 1)]);
        append_footer(&path, 120, 2);
        assert_eq!(playable(&path), 120);

        let whole = fs::read(&path).unwrap();
        let bad = root.path().join("bad.podrace-pc");
        for at in start..whole.len() {
            fs::write(&bad, &whole[..at]).unwrap();
            let cut = playable(&bad);
            assert_eq!(cut >= 60, at >= second, "cut at {at}");
            assert!(load(&bad).is_none_or(|r| r.truncated), "cut at {at}");
            let mut flipped = whole.clone();
            flipped[at] ^= 0x10;
            fs::write(&bad, &flipped).unwrap();
            let damaged = playable(&bad);
            assert_eq!(damaged >= 60, at >= second, "damaged at {at}");
        }
    }

    #[test]
    fn reports_incompatible_link_compat_clearly() {
        let root = tempfile::tempdir().unwrap();
        let mut old_meta = sample_meta();
        old_meta.version = "0.7.10".into();
        old_meta.link_compat = Some(FIRST_PLAYABLE_COMPAT - 1);
        let path = create(root.path(), &old_meta, &[], &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 60], &[(1, 1)]);
        append_footer(&path, 60, 1);

        let replay = load(&path).unwrap();
        assert!(!replay.compatibility().is_compatible());
        let msg = replay.compatibility().message().unwrap();
        assert!(
            msg.contains("older version") && msg.contains("0.7.10"),
            "{msg}"
        );
        assert!(replay.can_play());

        // Recordings from FIRST_PLAYABLE_COMPAT up to current LINK_COMPAT stay compatible even when
        // LINK_COMPAT rises for GameCube-only changes.
        let mut compat_meta = sample_meta();
        compat_meta.version = "1.0.0".into();
        compat_meta.link_compat = Some(FIRST_PLAYABLE_COMPAT);
        let compat_path = create(root.path(), &compat_meta, &[], &sample_saves()).unwrap();
        append_frames_chunk(&compat_path, 1, &vec![(0, 0); 60], &[(1, 1)]);
        append_footer(&compat_path, 60, 1);
        assert_eq!(load(&compat_path).unwrap().compatibility(), Compatibility::Compatible);

        // Recordings from a newer Podrace still warn.
        let mut newer_meta = sample_meta();
        newer_meta.version = "9.9.9".into();
        newer_meta.link_compat = Some(podrace_proto::LINK_COMPAT + 1);
        let newer_path = create(root.path(), &newer_meta, &[], &sample_saves()).unwrap();
        append_frames_chunk(&newer_path, 1, &vec![(0, 0); 60], &[(1, 1)]);
        append_footer(&newer_path, 60, 1);
        let newer = load(&newer_path).unwrap();
        assert!(!newer.compatibility().is_compatible());
        assert!(newer.compatibility().message().unwrap().contains("newer version"));
    }

    #[test]
    fn extracts_timeline_markers_from_summary_event_and_desync_chunks() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 120], &[(1, 1)]);

        let summary_entry = |frame: u32, level: u32, paused: u32| {
            let mut words = [0u32; 20];
            words[0] = frame;
            words[2] = level;
            words[5] = paused;
            words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<u8>>()
        };
        let mut summary = Vec::new();
        summary.extend_from_slice(&summary_entry(1, 123, 0));
        summary.extend_from_slice(&summary_entry(30, 123, 1));
        summary.extend_from_slice(&summary_entry(60, 123, 1)); // still paused: no duplicate
        summary.extend_from_slice(&summary_entry(90, 2, 0));
        append(&path, TAG_SUMMARY, &summary);

        let load_event: Vec<u8> = [EVENT_LOAD, 80, 1300].into_iter().flat_map(u32::to_le_bytes).collect();
        append(&path, TAG_EVENT, &load_event);

        let found: Vec<u8> = [DESYNC_FOUND, 0, 100, 100, 0, 0].into_iter().flat_map(u32::to_le_bytes).collect();
        let repaired: Vec<u8> = [DESYNC_REPAIRED, 0, 100, 105, 110, 1].into_iter().flat_map(u32::to_le_bytes).collect();
        append(&path, TAG_DESYNC, &found);
        append(&path, TAG_DESYNC, &repaired);
        append_footer(&path, 120, 1);

        let markers = timeline(&path).unwrap();
        assert_eq!(markers.len(), 5);
        assert_eq!((markers[0].frame, markers[0].kind, markers[0].label.as_str()), (1, replays::MarkerKind::Level, "Dexter's Diner"));
        assert_eq!((markers[1].frame, markers[1].kind), (30, replays::MarkerKind::Pause));
        assert_eq!((markers[2].frame, markers[2].kind), (80, replays::MarkerKind::Load));
        assert_eq!((markers[3].frame, markers[3].kind, markers[3].label.as_str()), (90, replays::MarkerKind::Level, "Negotiations"));
        assert_eq!((markers[4].frame, markers[4].kind, markers[4].label.as_str()), (100, replays::MarkerKind::Desync, "Desync (repaired)"));

        // Older files without TAG_ROOMS derive room spans from SUMMARY markers.
        let fallback = rooms(std::slice::from_ref(&path)).unwrap();
        assert_eq!(fallback.len(), 2);
        assert_eq!(fallback[0].name, "Dexter's Diner");
        assert_eq!((fallback[0].start_frame, fallback[0].end_frame), (1, 90));
        assert_eq!(fallback[1].name, "Negotiations");
        assert_eq!((fallback[1].start_frame, fallback[1].end_frame), (90, 120));
    }

    #[test]
    fn reads_pc_room_splits_and_save_continuity_hashes() {
        let root = tempfile::tempdir().unwrap();
        let saves = sample_saves();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &saves).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 200], &[(1, 1)]);

        let mut payload = Vec::new();
        let mut push = |start: u32, end: u32, level: i32, kind: u8, flags: u8, name: &str| {
            payload.extend_from_slice(&start.to_le_bytes());
            payload.extend_from_slice(&end.to_le_bytes());
            payload.extend_from_slice(&level.to_le_bytes());
            payload.push(kind);
            payload.push(flags);
            payload.push(name.len() as u8);
            payload.push(0);
            payload.extend_from_slice(name.as_bytes());
        };
        push(5, 5, 124, 3, 1, "New Game");
        push(30, 150, 2, 1, 1, "Negotiations - Room 1");
        push(190, 190, 19, 4, 3, "Darth Maul (Any% End)");
        append(&path, TAG_ROOMS, &payload);

        let expected_start = chain_details(&path).unwrap().start_saves;
        assert_eq!(expected_start.len(), 2);
        assert!(expected_start.contains_key("lsw_0/LSW.BIN"));
        assert!(expected_start.contains_key("lsw_0/CODE.BIN"));

        let end_json = serde_json::json!({ "slots": expected_start }).to_string();
        append(&path, TAG_END_SAVES, end_json.as_bytes());
        append_footer(&path, 200, 1);

        let replay = load(&path).unwrap();
        let run = replay.run().unwrap();
        assert_eq!((run.start.unwrap().frame, run.current.map(|c| c.0)), (5, Some(0)));
        let splits = rooms(std::slice::from_ref(&path)).unwrap();
        assert_eq!(splits.len(), 3);
        assert_eq!(splits[0].kind, replays::RoomKind::NewGame);
        assert_eq!(splits[1].name, "Negotiations - Room 1");
        assert_eq!(splits[1].duration_frames(), 120);
        assert_eq!(chain_details(&path).unwrap().end_saves, expected_start);
    }

    #[test]
    fn import_and_export_round_trip() {
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();
        let path = create(src_dir.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(1, 2); 60], &[(1, 0xdeadbeef)]);
        append_footer(&path, 60, 1);

        let imported = import(&path, dst_dir.path()).unwrap();
        assert!(imported.is_file());
        assert_eq!(list(dst_dir.path()).len(), 1);
        // Importing the same file again creates a unique name rather than overwriting.
        let second = import(&path, dst_dir.path()).unwrap();
        assert_ne!(imported, second);
        assert_eq!(list(dst_dir.path()).len(), 2);

        let exported = src_dir.path().join("shared.podrace-pc");
        export(&imported, &exported).unwrap();
        assert_eq!(fs::read(&imported).unwrap(), fs::read(&exported).unwrap());
    }

    #[test]
    fn an_older_recording_has_its_rooms_from_the_levels() {
        let root = tempfile::tempdir().unwrap();
        // 1. Truncated PC replay without TAG_ROOMS or footer, with a large skipped TAG_STATE chunk.
        let fallback_path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&fallback_path, 1, &vec![(0, 0); 120], &[(1, 1)]);
        append(&fallback_path, 0x06, &vec![0x55; 96 * 1024]); // TAG_STATE
        let summary_entry = |frame: u32, level: u32| {
            let mut words = [0u32; 20];
            words[0] = frame;
            words[2] = level;
            words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<u8>>()
        };
        let mut summary = Vec::new();
        summary.extend_from_slice(&summary_entry(1, 123));
        summary.extend_from_slice(&summary_entry(60, 2));
        append(&fallback_path, TAG_SUMMARY, &summary);

        let loaded = load_checked(&fallback_path).unwrap();
        assert_eq!(loaded.frames, 120);
        assert!(loaded.truncated);
        let (m1, r1) = timeline_and_rooms(&fallback_path).unwrap();
        assert_eq!(m1.len(), 2);
        assert_eq!(r1.len(), 2);
        assert_eq!((r1[0].start_frame, r1[0].end_frame), (1, 60));
        assert_eq!((r1[1].start_frame, r1[1].end_frame), (60, 120));

        let details = chain_details(&fallback_path).unwrap();
        assert_eq!(details.rooms, r1);
        assert!(!details.start_saves.is_empty() && details.end_saves.is_empty());
    }

    #[test]
    fn an_older_recording_tells_a_loaded_save_from_a_new_game() {
        let root = tempfile::tempdir().unwrap();
        // The menus of two real recordings: one loads a save, and one looks at the saves and starts a New Game.
        let real = [(412, 1), (661, 2), (761, 3), (1084, 2), (1151, 1)];
        for (start, kind) in [(1152, replays::RoomKind::Continue), (1200, replays::RoomKind::NewGame)] {
            let path = create(root.path(), &sample_meta(), &[], &sample_saves()).unwrap();
            append_frames_chunk(&path, 1, &vec![(0, 0); 1300], &[(1, 1)]);
            let menus: Vec<u8> = real.iter().flat_map(|&(frame, menu)| {
                let mut words = [frame, 0, 124, 0, menu].to_vec();
                words.resize(20, 0);
                words.into_iter().flat_map(u32::to_le_bytes)
            }).collect();
            append(&path, TAG_SUMMARY, &menus);
            append(&path, TAG_ROOMS, &room(start, 0, 124, 3));
            assert_eq!(rooms(std::slice::from_ref(&path)).unwrap()[0].kind, kind);
            assert_eq!(load_checked(&path).unwrap().run().is_some_and(|r| r.start.is_some()), start == 1200);
        }
    }
}
