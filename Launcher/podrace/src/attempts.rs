// SPDX-License-Identifier: GPL-2.0-or-later
//! The attempts at a run in one recording. Each has a row of its own on the Replays page, and is watched,
//! exported as a video and deleted as if it had a recording to itself.
//!
//! `runs::Tracker` tells them apart by the autosplitter's rules (github.com/ellierocks/autosplitters, lsw1): going back
//! to the title screen ends an attempt, and New Game starts the next. speedrun.com starts the clock as New
//! Game is chosen, so an attempt begins on the title screen before that, without anything of the one before.

use crate::chapters;
use crate::replays::FPS;
use crate::runs::Run;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::{fs, io, path::{Path, PathBuf}};

/// The most frames of the title screen that an attempt shows: before New Game, and after going back to it.
pub const LEAD_IN: u32 = 10 * FPS;
pub const LEAD_OUT: u32 = 5 * FPS;
/// One that starts as the game does shows all of that, if New Game comes this soon.
pub const BOOT_IN: u32 = 60 * FPS;

/// One try at a run: from the title screen before New Game, through every save, reset and Load Game of its own
/// save, to the title screen after it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    /// Its place in the recording, from 1.
    pub number: u32,
    /// The first frame, and the one after the last. The next attempt can start before this one's end, as both
    /// show the title screen between them.
    pub start: u32,
    pub end: u32,
    /// When it began, in milliseconds since the recording did.
    pub began: u32,
    /// How long it took in real time, in milliseconds, if the recording says.
    pub length: Option<u32>,
    /// The frame that chose New Game, or Load Game when it starts with that.
    pub chosen: u32,
    /// How often it went on from its save after the title screen or a restart.
    pub resets: u32,
    /// The last chapter it got to for the first time, as a level index, or -1.
    pub level: i32,
    /// Where the game booted before it, if the memory card was still as it was when the recording began. So it
    /// plays from there without what came before.
    pub boot: Option<u32>,
    /// The chapters and levels it got to.
    pub entered: u32,
    pub levels: u128,
    /// What it finished and when.
    pub run: Run,
    /// The player deleted it, and its recording is still there for the others in it.
    #[serde(skip)]
    pub deleted: bool,
}

impl Attempt {
    pub fn frames(&self) -> u32 {
        self.end - self.start
    }

    /// The last chapter it got to for the first time.
    pub fn reached(&self) -> &'static str {
        chapters::name(self.level).unwrap_or("Dexter's Diner")
    }

    /// Whether it was given up before it finished anything. Practice that took longer isn't one to fold away.
    pub fn is_reset(&self) -> bool {
        self.run.ends.is_empty() && self.frames() < 5 * 60 * FPS
    }

    /// The game went into this level.
    pub(crate) fn visit(&mut self, level: i32) {
        let Some(chapter) = chapters::index(level) else { return };
        if self.entered >> chapter & 1 == 0 {
            self.entered |= 1 << chapter;
            self.level = level;
        }
        self.levels |= 1 << level;
    }

    /// How far it got, to compare.
    fn progress(&self) -> ((usize, u32, usize), u32, u32, u32) {
        (self.run.rank(), self.entered.count_ones(), self.levels.count_ones(), self.end - self.chosen.min(self.end))
    }
}

/// The attempt that got furthest, or the fastest of those that finished. Not one that was deleted.
pub fn furthest(attempts: &[Attempt]) -> Option<&Attempt> {
    attempts.iter().filter(|a| !a.deleted).max_by_key(|a| a.progress())
}

/// A row on the Replays page: a recording by its first file, or the attempt in it with this number. 0 is all of it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RunKey {
    pub path: PathBuf,
    pub attempt: u32,
}

impl RunKey {
    /// The row that this attempt has among a recording's.
    pub fn of(path: &Path, rows: &[Option<&Attempt>], attempt: Option<&Attempt>) -> Self {
        Self { path: path.into(), attempt: attempt.filter(|a| rows.contains(&Some(a))).map_or(0, |a| a.number) }
    }
}

impl From<PathBuf> for RunKey {
    fn from(path: PathBuf) -> Self {
        Self { path, attempt: 0 }
    }
}

/// Whether all of a recording with these attempts is practice.
pub fn practice(attempts: &[Attempt]) -> bool {
    !attempts.is_empty() && attempts.iter().all(|a| !a.deleted && a.run.practice().is_some())
}

/// The rows of a recording this long with these attempts, newest first. None stands for all of it, as when it has
/// one attempt and little else, or is practice.
pub fn rows(attempts: &[Attempt], frames: u32) -> Vec<Option<&Attempt>> {
    match attempts {
        [] => vec![None],
        [only] if only.start == 0 && frames.saturating_sub(only.end) <= BOOT_IN => vec![None],
        _ if practice(attempts) => vec![None],
        _ => attempts.iter().rev().filter(|a| !a.deleted).map(Some).collect(),
    }
}

/// The attempts that were deleted from recordings that others are still in: the frame that chose each, by the
/// name of its file. A recording is the inputs from the game's start on, so one can't be taken out of it.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deleted(BTreeMap<String, BTreeSet<u32>>);

const DELETED: &str = ".deleted.json";

impl Deleted {
    /// Those of the recordings in this folder.
    pub fn load(folder: &Path) -> Self {
        fs::read(folder.join(DELETED)).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    /// Forgets the recordings that are gone.
    pub fn save(mut self, folder: &Path) -> io::Result<()> {
        self.0.retain(|name, _| folder.join(name).is_file());
        let path = folder.join(DELETED);
        if self.0.is_empty() {
            return match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(&mut file, &self)?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    fn name(file: &Path) -> String {
        file.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub fn add(&mut self, file: &Path, chosen: u32) {
        self.0.entry(Self::name(file)).or_default().insert(chosen);
    }

    fn has(&self, file: &Path, chosen: u32) -> bool {
        self.0.get(&Self::name(file)).is_some_and(|frames| frames.contains(&chosen))
    }

    /// Marks those of a recording's attempts that are among them. `place`: the file that has a frame, and where.
    pub fn mark<'a>(&self, attempts: &mut [Attempt], place: impl Fn(u32) -> (&'a Path, u32)) {
        for attempt in attempts {
            let (file, chosen) = place(attempt.chosen);
            attempt.deleted = self.has(file, chosen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pc_replays, replays};

    #[test]
    fn a_recording_is_one_row_only_if_little_of_it_is_outside_its_one_attempt() {
        let attempt = |number: u32, start: u32, end: u32| Attempt { number, start, end, ..Attempt::default() };
        let shown = |attempts: &[Attempt], frames: u32| {
            rows(attempts, frames).into_iter().map(|a| a.map_or(0, |a| a.number)).collect::<Vec<_>>()
        };
        assert_eq!(shown(&[], 9000), [0]);
        assert_eq!(shown(&[attempt(1, 0, 9000)], 9000), [0]);
        // The title screen went on for up to a minute after it, then for longer.
        assert_eq!(shown(&[attempt(1, 0, 9000)], 9000 + BOOT_IN), [0]);
        assert_eq!(shown(&[attempt(1, 0, 9000)], 9001 + BOOT_IN), [1]);
        // It was left on the title screen before New Game.
        assert_eq!(shown(&[attempt(1, 20_000, 29_000)], 29_000), [1]);
        let mut two = [attempt(1, 0, 900), attempt(2, 700, 9000)];
        assert_eq!(shown(&two, 9000), [2, 1]);
        // Deleting one never brings the other's recording back as a whole.
        two[1].deleted = true;
        assert_eq!(shown(&two, 9000), [1]);
        let key = |attempt: Option<&Attempt>| RunKey::of(Path::new("a"), &rows(&two, 9000), attempt).attempt;
        assert_eq!((key(Some(&two[0])), key(Some(&two[1])), key(None)), (1, 0, 0));
    }

    #[test]
    fn practice_has_one_row_if_it_is_all_there_is() {
        let marked = Run { marked: true, ..Run::default() };
        let attempt = |number: u32| Attempt { number, start: number * 1000, end: number * 1000 + 900, run: marked.clone(), ..Attempt::default() };
        let mut two = [attempt(1), attempt(2)];
        assert_eq!(rows(&two, 9000), [None]);
        assert_eq!(rows(&two[..1], 90_000), [None]);
        two[1].run.marked = false;
        assert_eq!(rows(&two, 9000), [Some(&two[1]), Some(&two[0])]);
        // What was deleted stays so.
        two[1] = Attempt { deleted: true, ..attempt(2) };
        assert_eq!(rows(&two, 9000), [Some(&two[0])]);
    }

    /// Prints the attempts in real recordings, with those of PC put together as on the Replays page:
    /// PODRACE_REPLAYS=a.podrace:b.podrace-pc
    #[test]
    #[ignore = "needs recordings"]
    fn attempts_of_real_recordings() {
        let paths: Vec<_> = std::env::split_paths(&std::env::var_os("PODRACE_REPLAYS").unwrap()).collect();
        let mut pc: Vec<_> = paths.iter().filter_map(|path| pc_replays::load(path)).collect();
        pc.sort_by_key(|run| std::cmp::Reverse(run.meta.started));
        let gc = paths.iter().filter_map(|path| replays::load(path)).map(|run| (run.path, 1, run.frames, run.length, run.attempts));
        let pc = pc_replays::together(pc).into_iter().map(|run| (run.path.clone(), run.paths().len(), run.frames, run.length(), run.attempts));
        for (path, files, frames, length, attempts) in pc.chain(gc) {
            println!("{}: {files} files, {frames} frames, {length:?} ms", path.display());
            for a in attempts {
                let (start, ends) = (a.run.start.map(|at| at.frame), a.run.ends.iter().map(|e| e.chapter).collect::<Vec<_>>());
                println!(
                    "  {}: {}..{} chose {} ({start:?}) at {} s, {:?} ms, {} resets, {} loads, boot {:?}, reset {}, {} {ends:?} {:?}",
                    a.number, a.start, a.end, a.chosen, a.began / 1000, a.length, a.resets, a.run.loads, a.boot, a.is_reset(), a.reached(), a.run.verdict(),
                );
            }
        }
    }
}
