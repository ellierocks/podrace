// SPDX-License-Identifier: GPL-2.0-or-later
//! Splitting a recording into attempts at a run.

use crate::chapters;
use crate::runs::{self, Point, Run as Timed, Tracker, What};
use super::{events, word, Block, Event};

/// The memory card states in journal.h's `card` that matter here (NGCCARD_STATE_*).
pub(super) const CARD_LOAD: u8 = 12;
/// Creating, saving, formatting and deleting, from the call that starts one to the wait for it.
const CARD_WRITES: [std::ops::RangeInclusive<u8>; 2] = [9..=10, 13..=20];
/// Those that save the game.
const CARD_SAVE: std::ops::RangeInclusive<u8> = 13..=16;
/// The bit of journal.h's `music` that is on while a cutscene waits for its own music, with the game's
/// music off too. The outros of Darth Maul, Darth Vader and A New Hope have some and start in the room of
/// the last fight. Maul's room has no other. The others' may, so theirs is the last before the status
/// screen is asked for.
const SCENE_MUSIC: u8 = 1 << 7;
const MAUL_FIGHT: u8 = 49;
/// The chapters that end with a fight and its outro in one room, other than Maul's.
const LAST_FIGHTS: [usize; 2] = [16, 17];
/// The console's clock.
const TICKS_PER_MS: u64 = 40_500;
const DINER: u8 = 123;
const TITLE: u8 = 124;

/// One try at a run: from the reset before a New Game, through every save, reset and Load Game after
/// it, to the reset before the next New Game.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Attempt {
    /// Its place in the recording, from 1.
    pub number: u32,
    /// The first step, and the one after the last.
    pub start: u32,
    pub end: u32,
    /// How long it took by the console's clock, in milliseconds, if it says.
    #[serde(default)]
    pub length: Option<u32>,
    /// The step that chose New Game, or Load Game when a recording starts with that.
    pub chosen: u32,
    pub resets: u32,
    /// The last chapter it got to for the first time, as a level index, or -1.
    pub level: i32,
    /// It starts as the game boots, with the memory card as it was when the recording began. So it plays
    /// without what came before it.
    pub alone: bool,
    /// The chapters and levels it got to.
    pub entered: u32,
    pub levels: u128,
    /// What it finished and when, by the console's clock.
    pub run: Timed,
}

impl Attempt {
    pub fn frames(&self) -> u32 {
        self.end - self.start
    }

    /// The last chapter it got to for the first time.
    pub fn reached(&self) -> &'static str {
        chapters::name(self.level).unwrap_or("Dexter's Diner")
    }

    /// Whether it was given up in its first chapter.
    pub fn is_reset(&self) -> bool {
        self.cleared() == 0
    }

    /// How many chapters it finished.
    pub fn cleared(&self) -> usize {
        self.run.cleared()
    }

    /// How far it got, to compare.
    fn progress(&self) -> ((usize, u32, usize), u32, u32, u32) {
        (self.run.rank(), self.entered.count_ones(), self.levels.count_ones(), self.end - self.chosen)
    }
}

/// The attempt that got furthest, or the fastest of those that finished.
pub fn furthest(attempts: &[Attempt]) -> Option<&Attempt> {
    attempts.iter().max_by_key(|a| a.progress())
}

/// Splits a recording into attempts, fed its blocks in order.
#[derive(Default)]
pub struct Splitter {
    attempts: Vec<Attempt>,
    boot: u32,
    /// Where the game last booted, and whether the card was still untouched there.
    booted: u32,
    untouched: bool,
    written: bool,
    /// Where the game booted since the last attempt was played, if it did.
    left: Option<u32>,
    /// The title screen loaded a save, and whether it is on its way to the Diner.
    loaded: bool,
    leaving: bool,
    frames: u32,
    /// The console's clock when it was last noted, and its ticks since the recording began. It keeps
    /// going through a reset.
    clock: Option<u32>,
    ticks: u64,
    /// When each step was that it was noted for.
    pub time: crate::clock::Clock,
    /// A save is being written, and one that a chapter's end asks for.
    saving: bool,
    target: i8,
    /// A cutscene is starting its own music, and when the last one in this level did.
    scene: bool,
    outro: Option<(u8, Point)>,
    /// One run for each attempt.
    runs: Option<Tracker>,
    /// What a check saw of the save table, last one first.
    table: Vec<(u32, What)>,
}

impl Splitter {
    /// `table`: what a check saw of the save table, by frame (checks.rs).
    pub fn with(mut table: Vec<(u32, What)>) -> Self {
        table.sort_by_key(|(frame, _)| std::cmp::Reverse(*frame));
        Self { table, ..Default::default() }
    }

    pub fn add(&mut self, b: &Block) {
        if let Some(events) = events(b) {
            self.add_events(b, &events);
        }
    }

    pub(super) fn add_events(&mut self, b: &Block, events: &[Event]) {
        let (first, boot) = (word(b, 12), word(b, 16));
        if first == 0 {
            self.untouched = true;
        }
        if boot != self.boot {
            self.boot = boot;
            self.booted = first;
            self.untouched = !self.written;
            (self.loaded, self.leaving) = (false, false);
            self.left.get_or_insert(first);
        }
        for &Event { at, clock, ref step } in events {
            let (level, target, card) = (step[0], step[1], step[22]);
            if let Some(clock) = clock {
                // It wraps every 106 seconds, and a block is far shorter.
                self.ticks += u64::from(clock.wrapping_sub(self.clock.unwrap_or(clock)));
                self.clock = Some(clock);
            }
            self.written |= CARD_WRITES.iter().any(|states| states.contains(&card));
            self.loaded |= card == CARD_LOAD;
            // New Game asks for the Diner at once. Load Game does once the card has been read.
            let leaving = level == TITLE && target == DINER;
            let frame = first + at as u32;
            let point = Point { frame, ms: u32::try_from(self.ticks / TICKS_PER_MS).unwrap_or(u32::MAX) };
            if clock.is_some() {
                self.time.push(frame, point.ms);
            }
            let mut note = |at, what| self.runs.get_or_insert_with(|| Tracker::new(true)).add(at, what);
            while let Some((frame, what)) = self.table.pop_if(|(at, _)| *at <= frame) {
                note(Point { frame, ..point }, what);
            }
            // Once it's written.
            let saving = CARD_SAVE.contains(&card);
            if std::mem::replace(&mut self.saving, saving) && !saving {
                note(point, What::Saved);
            }
            note(point, What::Level((level as i8).into()));
            let scene = step[3] & SCENE_MUSIC != 0;
            if self.outro.is_some_and(|(room, _)| room != level) {
                self.outro = None;
            }
            if std::mem::replace(&mut self.scene, scene) != scene && scene {
                self.outro = Some((level, point));
                if level == MAUL_FIGHT {
                    note(point, What::End(chapters::index(level.into()).unwrap()));
                }
            }
            if std::mem::replace(&mut self.target, target as i8) != target as i8 {
                if target as i8 == -1 {
                    note(point, What::Shown((level as i8).into()));
                }
                if let Some(chapter) = runs::ends_chapter((target as i8).into()) {
                    let fight = self.outro.filter(|_| LAST_FIGHTS.contains(&chapter));
                    note(fight.map_or(point, |(_, at)| at), What::End(chapter));
                }
            }
            if leaving && !self.leaving {
                self.start(frame, point);
            }
            self.leaving = leaving;
            self.visit(i32::from(level as i8));
        }
        self.frames = first + word(b, 496);
    }

    /// The title screen starts a game at `frame`.
    fn start(&mut self, frame: u32, at: Point) {
        let left = self.left.take();
        let loaded = std::mem::take(&mut self.loaded);
        let what = if loaded { What::Loaded } else { What::NewGame };
        self.runs.get_or_insert_with(|| Tracker::new(true)).add(at, what);
        if loaded {
            if let Some(attempt) = self.attempts.last_mut() {
                attempt.resets += u32::from(left.is_some());
                return;
            }
        }
        if let Some(attempt) = self.attempts.last_mut() {
            attempt.end = left.unwrap_or(frame);
        }
        // After a reset it starts there, with the title screen. Otherwise the title is still the last
        // attempt's.
        let booted = left.is_some() || self.attempts.is_empty();
        self.attempts.push(Attempt {
            number: self.attempts.len() as u32 + 1,
            start: if booted { self.booted } else { frame },
            chosen: frame,
            level: -1,
            alone: booted && self.untouched,
            ..Default::default()
        });
    }

    fn visit(&mut self, level: i32) {
        let Some(attempt) = self.attempts.last_mut() else { return };
        let Some(chapter) = chapters::index(level) else { return };
        if attempt.entered >> chapter & 1 == 0 {
            attempt.entered |= 1 << chapter;
            attempt.level = level;
        }
        attempt.levels |= 1 << level;
    }

    pub fn finish(mut self) -> Vec<Attempt> {
        if let Some(attempt) = self.attempts.last_mut() {
            attempt.end = self.left.unwrap_or(self.frames);
        }
        if !self.time.is_empty() {
            for attempt in &mut self.attempts {
                attempt.length = Some(self.time.between(attempt.start, attempt.end));
            }
        }
        let runs = self.runs.map(Tracker::finish).unwrap_or_default();
        for (attempt, run) in self.attempts.iter_mut().zip(runs) {
            attempt.run = run;
        }
        self.attempts
    }
}
