// SPDX-License-Identifier: GPL-2.0-or-later
//! What a console's recording says of the attempts at a run in it, for `runs::Tracker`.

use crate::attempts::Attempt;
use crate::chapters;
use crate::runs::{self, Point, Tracker, What};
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

/// Splits a recording into attempts, fed its blocks in order.
pub struct Splitter {
    attempts: Tracker,
    boot: u32,
    /// Where the game booted, and whether the card had been written since the recording began.
    boots: Vec<(u32, bool)>,
    written: bool,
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
        if first == 0 || boot != self.boot {
            self.boot = boot;
            self.boots.push((first, self.written));
            (self.loaded, self.leaving) = (false, false);
            self.attempts.add(Point { frame: first, ms: self.ms() }, What::Boot);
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
            let point = Point { frame, ms: self.ms() };
            if clock.is_some() {
                self.time.push(frame, point.ms);
            }
            let mut note = |at, what| self.attempts.add(at, what);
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
                note(point, if std::mem::take(&mut self.loaded) { What::Loaded } else { What::NewGame });
            }
            self.leaving = leaving;
        }
        self.frames = first + word(b, 496);
    }

    /// How long the recording has gone on for.
    fn ms(&self) -> u32 {
        u32::try_from(self.ticks / TICKS_PER_MS).unwrap_or(u32::MAX)
    }

    pub fn finish(self) -> Vec<Attempt> {
        let mut attempts = self.attempts.finish(self.frames);
        for attempt in &mut attempts {
            let boot = self.boots.iter().rfind(|(at, _)| *at <= attempt.start);
            attempt.boot = boot.and_then(|&(at, written)| (!written).then_some(at));
            if !self.time.is_empty() {
                attempt.length = Some(self.time.between(attempt.start, attempt.end));
            }
        }
        attempts
    }
}

impl Default for Splitter {
    fn default() -> Self {
        Self {
            attempts: Tracker::new(true),
            boot: 0,
            boots: Vec::new(),
            written: false,
            loaded: false,
            leaving: false,
            frames: 0,
            clock: None,
            ticks: 0,
            time: Default::default(),
            saving: false,
            target: 0,
            scene: false,
            outro: None,
            table: Vec::new(),
        }
    }
}
