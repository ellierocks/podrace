//! What a recording shows of a run: the chapters it finished and when, and which of the leaderboard's
//! categories that completes. A replay is evidence for a moderator, not a ruling.
//!
//! The categories are those of the LEGO Star Wars board on speedrun.com (read 27 Dec 2026):
//! - Any%: Episodes I, II and III in any order, from New Game to losing control in the last chapter.
//! - All Levels: Any% and A New Hope.
//! - All Minikits: from New Game to the end of the level that completes the last minikit.
//! - 100%: every level, minikit and True Jedi. With all that Dexter's Diner sells it's "Normal", which
//!   nothing here can see, and without it "NSR" (No Shop Requirement).
//! - Free Play: the 14 levels of the episodes other than the podrace, the gunships and Coruscant, from
//!   any save. It starts as the picture wipes from the first one's intro text to the level.
//!
//! No OoB and Glitchless end where Any% does, and only a person can tell them apart.
use crate::attempts::{Attempt, BOOT_IN, LEAD_IN, LEAD_OUT};
use crate::{chapters, replays};
use serde::{Deserialize, Serialize};

/// The episodes' chapters, as places in `chapters`. The one after them is A New Hope.
const EPISODES: [std::ops::Range<usize>; 3] = [0..6, 6..11, 11..17];
const STORY: usize = 17;
const NEW_HOPE: usize = 17;
const CHAPTERS: usize = 18;
/// The podrace, the gunships and Coruscant. They aren't in the Free Play category, and Nocuts Noships skips them.
const VEHICLES: [usize; 3] = [3, 9, 11];
/// A vehicle chapter that ends sooner, in 30 seconds, was skipped, as in the autosplitter. Playing one takes
/// minutes. In frames, as a combined run's times are in those too.
const VEHICLE_MIN_FRAMES: u32 = 30 * crate::replays::FPS;
/// The levels that only play a chapter's outro. Asking for one ends the chapter.
const OUTROS: [i32; 12] = [5, 12, 21, 30, 31, 42, 59, 60, 74, 82, 95, 96];
const DINER: i32 = 123;
const TITLE: i32 = 124;

const COMPLETE: u16 = 2;
const TRUE_JEDI: u16 = 4;
const MINIKIT: u16 = 8;

/// The chapter that asking for this level ends, if it does.
pub fn ends_chapter(level: i32) -> Option<usize> {
    chapters::index(level).filter(|_| chapters::is_status(level) || OUTROS.contains(&level))
}

/// A chapter's place in `chapters`, from its place in the game's save table. That one has a place for
/// each episode's ending too.
fn from_save_table(index: u8) -> Option<usize> {
    match index {
        0..=5 => Some(index.into()),
        7..=11 => Some(usize::from(index) - 1),
        13..=18 => Some(usize::from(index) - 2),
        20 => Some(NEW_HOPE),
        _ => None,
    }
}

/// A moment in a recording, on the console's clock or by the game's frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Point {
    pub frame: u32,
    pub ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum What {
    /// The game started, or started again.
    Boot,
    /// The game's save table: a place in it, and the emulator's kChapter* bits.
    Table(u8, u16),
    FreePlay(bool),
    /// A chapter's last fight is over, or its outro was asked for.
    End(usize),
    NewGame,
    /// Load Game leaves the title screen.
    Loaded,
    Saved,
    /// The game is in this level.
    Level(i32),
    /// The picture wipes to this level, after any intro text.
    Shown(i32),
}

impl What {
    /// Which goes first of what happened at once.
    fn order(self) -> u8 {
        match self {
            What::Boot => 0,
            What::Table(..) => 1,
            What::FreePlay(_) => 2,
            What::End(_) => 3,
            What::NewGame | What::Loaded | What::Saved => 4,
            What::Level(_) => 5,
            What::Shown(_) => 6,
        }
    }
}

/// A chapter that was finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct End {
    pub chapter: usize,
    pub entered: Point,
    /// When the picture wiped to it, if the recording says.
    #[serde(default)]
    pub shown: Option<Point>,
    pub at: Point,
    /// None when the recording doesn't say.
    pub free_play: Option<bool>,
}

impl End {
    /// When a Free Play run that starts with this chapter does.
    fn begins(&self) -> Point {
        self.shown.unwrap_or(self.entered)
    }
}

/// What the save table says of a chapter, and when the last of it came to be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub bits: u16,
    jedi: Point,
    minikit: Point,
}

/// The game went from the middle of one chapter to another that the story doesn't go on to, as Baby menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jump {
    pub from: usize,
    pub to: usize,
    pub at: Point,
}

impl Jump {
    fn told(&self) -> String {
        format!("It jumped from {} to {}, as Baby menu does.", chapters::NAMES[self.from], chapters::NAMES[self.to])
    }
}

/// What an attempt did, and when.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// When New Game was chosen. None if it starts from a save, or the recording doesn't have that.
    pub start: Option<Point>,
    /// The chapters it finished, in order. Those lost by loading an older save aren't in it.
    pub ends: Vec<End>,
    /// The vehicle chapters that a mod or code completed without playing them.
    #[serde(default)]
    pub skipped: Vec<usize>,
    /// The player had Practice on.
    #[serde(default)]
    pub marked: bool,
    /// The first jump to another chapter.
    #[serde(default)]
    pub jumped: Option<Jump>,
    /// It starts from a save, outside Free Play, and there is nothing that it goes on from. Only PC's can say so.
    #[serde(default)]
    pub from_save: bool,
    /// The last chapter it went into, if it didn't finish that one.
    pub current: Option<(usize, Point)>,
    /// How often it loaded a save.
    pub loads: u32,
    /// The recording says which levels the game was in.
    pub seen: bool,
    /// The recording lacks the console's clock, so its times are those of its frames (clock.rs).
    #[serde(default)]
    pub untimed: bool,
    /// When the game loaded, from and to in ms, in order. None if the recording doesn't say, as on GameCube.
    #[serde(default)]
    pub loading: Option<Vec<(u32, u32)>>,
    pub table: Option<[Saved; CHAPTERS]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    AnyPercent,
    AllLevels,
    AllMinikits,
    Hundred,
    FreePlay,
}

impl Category {
    pub fn name(self) -> &'static str {
        match self {
            Category::AnyPercent => "Any%",
            Category::AllLevels => "All Levels",
            Category::AllMinikits => "All Minikits",
            Category::Hundred => "100% NSR",
            Category::FreePlay => "Free Play",
        }
    }
}

/// Whether a run is complete, and if not, or if that can't be told, why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Complete,
    NotComplete(String),
    /// No attempt at a run, and why.
    Practice(String),
    CantTell(String),
}

/// One row of a run's splits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub chapter: usize,
    pub entered: Point,
    /// None for the chapter it stopped in.
    pub end: Option<Point>,
    /// From the start of the run to the end of this chapter, and from the end of the one before it.
    pub split: u32,
    pub ms: u32,
    /// `split` without loads, if the recording has them.
    pub loadless: Option<u32>,
}

impl Segment {
    pub fn name(&self) -> &'static str {
        chapters::NAMES[self.chapter]
    }
}

impl Run {
    /// Chapters finished in the story, each once, the first time.
    fn story(&self) -> Vec<&End> {
        let mut found: Vec<&End> = Vec::new();
        for end in self.ends.iter().filter(|e| e.free_play != Some(true)) {
            if found.iter().all(|f| f.chapter != end.chapter) {
                found.push(end);
            }
        }
        found
    }

    /// How many chapters it finished.
    pub fn cleared(&self) -> usize {
        self.story().len()
    }

    /// The shortest stretch of Free Play that finishes all 14 levels.
    fn free_play(&self) -> Option<&[End]> {
        let free = |e: &End| e.free_play == Some(true) && e.chapter < STORY && !VEHICLES.contains(&e.chapter);
        let (mut best, all) = (None::<&[End]>, (1u32 << STORY) - 1 - VEHICLES.iter().map(|c| 1 << c).sum::<u32>());
        for first in (0..self.ends.len()).filter(|&i| free(&self.ends[i])) {
            let mut seen = 0;
            let last = (first..self.ends.len()).find(|&i| {
                seen |= if free(&self.ends[i]) { 1 << self.ends[i].chapter } else { 0 };
                seen == all
            });
            let Some(last) = last else { break };
            let part = &self.ends[first..=last];
            let took = |p: &[End]| p[p.len() - 1].at.ms.saturating_sub(p[0].begins().ms);
            if best.is_none_or(|b| took(part) < took(b)) {
                best = Some(part);
            }
        }
        best
    }

    /// The categories it completes and how long each took, in milliseconds, the longest one first.
    pub fn complete(&self) -> Vec<(Category, u32)> {
        self.spans().into_iter().map(|(category, from, to)| (category, to.saturating_sub(from))).collect()
    }

    /// The categories it completes, and when each began and ended.
    fn spans(&self) -> Vec<(Category, u32, u32)> {
        let mut found = Vec::new();
        if let Some(start) = self.start {
            let story = self.story();
            let last_of = |count: usize| {
                let ends = || story.iter().filter(|e| e.chapter < count);
                (ends().count() == count).then(|| ends().map(|e| e.at.ms).max().unwrap())
            };
            let saved = |bit: u16, at: fn(&Saved) -> Point| {
                let chapters = &self.table.as_ref()?[..STORY];
                chapters.iter().all(|c| c.bits & bit != 0).then(|| chapters.iter().map(|c| at(c).ms).max().unwrap())
            };
            let (any, all) = (last_of(STORY), last_of(CHAPTERS));
            let (minikits, jedi) = (saved(MINIKIT, |c| c.minikit), saved(TRUE_JEDI, |c| c.jedi));
            let hundred = all.zip(minikits).zip(jedi).map(|((a, b), c)| a.max(b).max(c));
            for (category, end) in [
                (Category::Hundred, hundred),
                (Category::AllMinikits, minikits),
                (Category::AllLevels, all),
                (Category::AnyPercent, any),
            ] {
                found.extend(end.map(|end| (category, start.ms, end)));
            }
        }
        if let Some(part) = self.free_play() {
            found.push((Category::FreePlay, part[0].begins().ms, part[part.len() - 1].at.ms));
        }
        found
    }

    pub fn time(&self, category: Category) -> Option<u32> {
        self.complete().into_iter().find(|(c, _)| *c == category).map(|(_, ms)| ms)
    }

    /// The time of a category it completes without loads, as LiveSplit's Game Time has it.
    pub fn loadless(&self, category: Category) -> Option<u32> {
        let (_, from, to) = self.spans().into_iter().find(|(c, ..)| *c == category)?;
        self.without_loads(from, to)
    }

    fn without_loads(&self, from: u32, to: u32) -> Option<u32> {
        let within = |&(start, end): &(u32, u32)| end.min(to).saturating_sub(start.max(from));
        let loads = self.loading.as_ref()?.iter().map(within).fold(0, u32::saturating_add);
        Some(to.saturating_sub(from).saturating_sub(loads))
    }

    pub fn verdict(&self) -> Verdict {
        if !self.complete().is_empty() {
            return Verdict::Complete;
        }
        if let Some(why) = self.practice() {
            return Verdict::Practice(why);
        }
        if !self.seen {
            return Verdict::CantTell("This recording doesn't say which levels it played.".into());
        }
        if self.start.is_none() {
            return Verdict::CantTell(NO_NEW_GAME.into());
        }
        Verdict::NotComplete(self.missing())
    }

    /// Nothing of it is left to play: it completes a category, or all of the story but what a mod skips.
    pub fn is_over(&self) -> bool {
        let done = |chapter: usize| self.skipped.contains(&chapter) || self.story().iter().any(|end| end.chapter == chapter);
        !self.complete().is_empty() || self.start.is_some() && (0..STORY).all(done)
    }

    /// How it's known to be practice, if it is. A run that was finished never is.
    pub fn practice(&self) -> Option<String> {
        let why = match self.jumped {
            _ if self.marked => MARKED.into(),
            Some(jump) => jump.told(),
            None if self.from_save => FROM_SAVE.into(),
            None => return None,
        };
        self.complete().is_empty().then_some(why)
    }

    /// What it lacks for Any%.
    fn missing(&self) -> String {
        let skipped: Vec<usize> = self.skipped.iter().copied().filter(|&c| self.ends.iter().all(|e| e.chapter != c)).collect();
        let were = if skipped.len() == 1 { "was" } else { "were" };
        let names = listed(skipped.iter().map(|&c| chapters::NAMES[c].to_string()).collect());
        let skip = format!("{names} {were} skipped, as Nocuts Noships does.");
        let mut done = [false; CHAPTERS];
        for end in self.story() {
            done[end.chapter] = true;
        }
        let count = done[..STORY].iter().filter(|d| **d).count();
        skipped.iter().for_each(|&c| done[c] = true);
        if count == 0 {
            return "No chapter finished.".into();
        }
        let mut left = Vec::new();
        for (episode, name) in EPISODES.into_iter().zip(["I", "II", "III"]) {
            let missing: Vec<_> = episode.clone().filter(|&c| !done[c]).collect();
            if missing.len() == episode.len() {
                left.push(format!("Episode {name}"));
            } else if missing.len() > 2 {
                left.push(format!("{} chapters of Episode {name}", missing.len()));
            } else {
                left.extend(missing.into_iter().map(|c| chapters::NAMES[c].to_string()));
            }
        }
        if left.is_empty() {
            return format!("All {count} chapters that it played are finished. {skip}");
        }
        let left = format!("{count} of {STORY} chapters. Left: {}.", listed(left));
        if skipped.is_empty() { left } else { format!("{left} {skip}") }
    }

    /// What the verdict rests on, and what it can't say.
    pub fn evidence(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (category, ms) in self.complete() {
            let why = match category {
                Category::AnyPercent => "all 17 chapters of Episodes I, II and III ended after its New Game",
                Category::AllLevels => "all 17 chapters and A New Hope ended after its New Game",
                Category::AllMinikits => "the game's save table has all 17 minikits",
                Category::Hundred => {
                    "every level ended, and the game's save table has every minikit and True Jedi. \
                     What was bought isn't recorded, so it can't tell whether this is 100% Normal"
                }
                Category::FreePlay => "the 14 levels of that category ended in Free Play",
            };
            let time = crate::replays::format_ms(ms);
            let about = if self.untimed { "about " } else { "" };
            let loadless = self.loadless(category);
            let loadless = loadless.map(|ms| format!(", {} loadless", crate::replays::format_ms(ms))).unwrap_or_default();
            lines.push(format!("{} in {about}{time}{loadless}: {why}.", category.name()));
        }
        if self.free_play().is_some_and(|part| part[0].shown.is_none()) {
            lines.push(EARLY_START.into());
        }
        // The verdict says so of practice.
        if !lines.is_empty() {
            lines.extend(self.marked.then(|| MARKED.into()));
            lines.extend(self.jumped.map(|jump| jump.told()));
        }
        if self.untimed && !self.ends.is_empty() {
            lines.push(UNTIMED.into());
        }
        if self.table.is_none() && self.seen {
            lines.push(NOT_IN_IT.into());
        }
        if self.loads > 0 {
            let times = if self.loads == 1 { "once".into() } else { format!("{} times", self.loads) };
            lines.push(format!("It loaded a save {times}."));
        }
        lines
    }

    /// The run's chapters with their times. In Free Play, those of the stretch that counts.
    pub fn segments(&self) -> Vec<Segment> {
        let complete = self.complete();
        let free = complete.first().is_some_and(|(c, _)| *c == Category::FreePlay);
        let ends: Vec<End> = match self.free_play() {
            Some(part) if free => part.to_vec(),
            _ => self.story().into_iter().copied().collect(),
        };
        let first = self.start.filter(|_| !free).or(ends.first().map(End::begins));
        let Some(first) = first.or(self.current.map(|(_, entered)| entered)) else { return Vec::new() };
        let mut before = first;
        let mut rows = Vec::new();
        for End { chapter, entered, at, .. } in ends {
            let (split, ms) = (at.ms.saturating_sub(first.ms), at.ms.saturating_sub(before.ms));
            rows.push(Segment { chapter, entered, end: Some(at), split, ms, loadless: self.without_loads(first.ms, at.ms) });
            before = at;
        }
        // The chapter it stopped in, unless that's one it had finished before.
        if let Some((chapter, entered)) = self.current.filter(|_| complete.is_empty()) {
            if rows.iter().all(|r| r.chapter != chapter) {
                rows.push(Segment { chapter, entered, end: None, split: 0, ms: 0, loadless: None });
            }
        }
        rows
    }

    /// To compare two runs: a complete one beats any other and a faster one a slower one, then the one
    /// with more chapters. A later chapter doesn't count for more, as runs don't take them in order.
    pub fn rank(&self) -> (usize, u32, usize) {
        let any = self.time(Category::AnyPercent).or(self.complete().first().map(|(_, ms)| *ms));
        (usize::from(any.is_some()), any.map_or(0, |ms| u32::MAX - ms), self.cleared())
    }
}

/// "A, B and C".
fn listed(mut names: Vec<String>) -> String {
    let last = names.pop().unwrap_or_default();
    if names.is_empty() { last } else { format!("{} and {last}", names.join(", ")) }
}

/// Where the game stopped being played.
#[derive(Clone, Copy, Debug)]
struct Away {
    at: Point,
    /// It started again. Otherwise the title screen came up.
    boot: bool,
}

/// A save that was loaded. The first chapter after it tells whether the attempt goes on from it.
#[derive(Debug)]
struct Load {
    at: Point,
    left: Option<Away>,
    waiting: Option<Away>,
    /// The attempt as it was.
    before: Attempt,
}

/// Follows a recording from its first step to its last, and tells its attempts apart.
///
/// - New Game starts one, and so does Load Game on a save that the one before didn't make.
/// - An attempt goes on through a reset when it loads its own save after it.
/// - One that began with Load Game starts again with the next one if it had finished nothing, if it was in Free
///   Play, or if it plays a chapter again that it had finished.
pub struct Tracker {
    attempts: Vec<Attempt>,
    level: Option<i32>,
    free_play: Option<bool>,
    /// The chapter being played, when it was entered, and whether it has ended.
    visit: Option<(usize, Point, bool)>,
    /// When its first level came into the picture.
    shown: Option<Point>,
    /// What the run had finished at its last save. None if it hasn't saved.
    saved: Option<Vec<End>>,
    /// The recording says when the game saves.
    knows_saves: bool,
    /// New Game was chosen on this title screen.
    chosen: bool,
    /// A save was loaded, and no level played since.
    loaded: bool,
    load: Option<Load>,
    /// The game went further than the title screen since that last came up or the game started.
    played: bool,
    /// Where what was played last was left, and the title screen or start of the game that the next attempt
    /// begins at.
    left: Option<Away>,
    waiting: Option<Away>,
    table: Option<[Saved; CHAPTERS]>,
}

impl Tracker {
    /// `knows_saves`: Saved events will come for every save.
    pub fn new(knows_saves: bool) -> Self {
        Self {
            attempts: Vec::new(),
            level: None,
            free_play: None,
            visit: None,
            shown: None,
            saved: None,
            knows_saves,
            chosen: false,
            loaded: false,
            load: None,
            played: false,
            left: None,
            waiting: Some(Away { at: Point::default(), boot: true }),
            table: None,
        }
    }

    pub fn add(&mut self, at: Point, what: What) {
        match what {
            What::Boot => {
                (self.level, self.visit, self.chosen) = (None, None, false);
                self.leave(Away { at, boot: true });
            }
            What::NewGame => {
                self.chosen = true;
                self.table = self.table.map(|_| Default::default());
                self.begin(Some(at), at);
            }
            What::Loaded => {
                self.chosen = true;
                self.load(at);
            }
            What::Saved => self.saved = self.run().map(|run| run.ends.clone()),
            What::FreePlay(on) => self.free_play = Some(on),
            What::End(chapter) => self.end(chapter, at),
            What::Table(index, bits) => {
                if let Some(chapter) = from_save_table(index) {
                    self.table(chapter, bits, at);
                }
            }
            What::Level(level) => self.enter(level, at),
            What::Shown(level) => {
                if self.visit.is_some_and(|(c, _, ended)| chapters::index(level) == Some(c) && !ended) {
                    self.shown.get_or_insert(at);
                }
            }
        }
    }

    fn run(&mut self) -> Option<&mut Run> {
        self.attempts.last_mut().map(|attempt| &mut attempt.run)
    }

    /// The title screen or a restart ends what was being played.
    fn leave(&mut self, away: Away) {
        let played = std::mem::take(&mut self.played);
        if played {
            self.left = Some(away);
        }
        // The title screen that a game starts with is part of that start.
        if played || away.boot {
            self.waiting = Some(away);
        }
    }

    /// An attempt starts with what was chosen on the title screen at `at`.
    fn begin(&mut self, start: Option<Point>, at: Point) {
        let (left, waiting) = (self.left.take(), self.waiting.take());
        let most = if waiting.is_some_and(|away| away.boot) { BOOT_IN } else { LEAD_IN };
        let from = match waiting {
            Some(away) if at.frame.saturating_sub(away.at.frame) <= most => away.at,
            Some(_) => Point { frame: at.frame - LEAD_IN, ms: at.ms.saturating_sub(replays::frames_ms(LEAD_IN, false)) },
            None => at,
        };
        if let Some(before) = self.attempts.last_mut() {
            before.end = left_by(left, waiting, at.frame);
        }
        self.attempts.push(Attempt {
            number: self.attempts.len() as u32 + 1,
            start: from.frame,
            began: from.ms,
            chosen: at.frame,
            level: -1,
            run: Run { start, ..Default::default() },
            ..Default::default()
        });
        (self.visit, self.saved, self.loaded, self.load) = (None, None, false, None);
        self.played = true;
    }

    fn load(&mut self, at: Point) {
        self.visit = None;
        let restarted = self.waiting.is_some_and(|away| away.boot);
        let goes_on = self.attempts.last().is_some_and(|Attempt { run, .. }| match run.start {
            // Without a save of its own, this is some other run's.
            Some(_) => !self.knows_saves || self.saved.is_some(),
            None => !run.ends.is_empty() && (restarted || run.ends.iter().any(|e| e.free_play != Some(true))),
        });
        if !goes_on {
            self.begin(None, at);
            self.loaded = true;
            return;
        }
        let (left, waiting) = (self.left.take(), self.waiting.take());
        let attempt = self.attempts.last_mut().unwrap();
        let before = attempt.clone();
        attempt.resets += u32::from(left.is_some());
        attempt.run.loads += 1;
        if let Some(ends) = &self.saved {
            attempt.run.ends.clone_from(ends);
        }
        self.load = Some(Load { at, left, waiting, before });
        (self.loaded, self.played) = (true, true);
    }

    /// The first chapter after a save was loaded.
    fn settle(&mut self, chapter: usize) {
        let Some(Load { at, left, waiting, before }) = self.load.take() else { return };
        let complete = |table: &Option<[Saved; CHAPTERS]>, c: usize| table.as_ref().is_some_and(|t| t[c].bits & COMPLETE != 0);
        let finished = |c: usize| before.run.ends.iter().any(|e| e.chapter == c);
        let another = match before.run.start {
            // The save table is the loaded save's now. What this run hasn't finished is another's.
            Some(_) => (0..CHAPTERS).any(|c| complete(&self.table, c) && !finished(c) && !complete(&before.run.table, c)),
            None => finished(chapter),
        };
        if another {
            *self.attempts.last_mut().unwrap() = before;
            (self.left, self.waiting) = (left, waiting);
            self.begin(None, at);
        } else if let (Some(table), Some(attempt)) = (&self.table, self.attempts.last_mut()) {
            attempt.run.ends.retain(|e| table[e.chapter].bits & COMPLETE != 0);
            attempt.run.skipped.retain(|&c| table[c].bits & COMPLETE != 0);
        }
    }

    fn enter(&mut self, level: i32, at: Point) {
        let before = self.level.replace(level);
        if before == Some(level) {
            return;
        }
        if level == TITLE {
            // A recording can begin there just after New Game was chosen.
            if before.is_some() || !self.chosen {
                self.chosen = false;
                self.leave(Away { at, boot: false });
            }
        } else if level >= 0 {
            if level == DINER && before == Some(TITLE) && !self.chosen {
                self.load(at);
            }
            self.played = true;
        }
        if let Some(run) = self.run() {
            run.seen = true;
        }
        let Some(chapter) = chapters::index(level) else {
            self.visit = None;
            return;
        };
        if let Some((from, _, false)) = self.visit {
            self.left_for(from, chapter, at);
        }
        if let Some(ended) = ends_chapter(level) {
            self.visited(level);
            self.end(ended, at);
            return;
        }
        if self.attempts.is_empty() {
            // Nothing says how it began.
            self.begin(None, Point::default());
        }
        if std::mem::take(&mut self.loaded) {
            self.settle(chapter);
        }
        self.visited(level);
        if self.visit.is_none_or(|(c, _, ended)| c != chapter || ended) {
            self.visit = Some((chapter, at, false));
            self.shown = None;
            let table = self.table;
            if let Some(run) = self.run() {
                run.current = Some((chapter, at));
                run.seen = true;
                run.table = table;
            }
        }
    }

    /// The story goes from a chapter to the next, or over a vehicle chapter that a mod skips. Anything else takes the
    /// diner or the title screen, or Baby menu.
    fn left_for(&mut self, from: usize, to: usize, at: Point) {
        let skips = to == from + 2 && VEHICLES.contains(&(from + 1));
        if to == from || to == from + 1 || skips {
            return;
        }
        if let Some(run) = self.run() {
            run.jumped.get_or_insert(Jump { from, to, at });
        }
    }

    fn visited(&mut self, level: i32) {
        if let Some(attempt) = self.attempts.last_mut() {
            attempt.visit(level);
        }
    }

    fn end(&mut self, chapter: usize, at: Point) {
        let (free_play, shown) = (self.free_play, self.shown);
        let Some((playing, entered, ended)) = &mut self.visit else { return };
        if *playing != chapter || std::mem::replace(ended, true) {
            return;
        }
        let entered = *entered;
        if VEHICLES.contains(&chapter) && at.frame.saturating_sub(entered.frame) < VEHICLE_MIN_FRAMES {
            self.skip(chapter);
            return;
        }
        if let Some(run) = self.run() {
            run.ends.push(End { chapter, entered, shown, at, free_play });
            run.current = None;
        }
        // What the table already had by now only counts from here.
        if let Some(table) = &mut self.table {
            let saved = &mut table[chapter];
            for point in [&mut saved.jedi, &mut saved.minikit] {
                if *point >= entered {
                    *point = at;
                }
            }
            let table = self.table;
            if let Some(run) = self.run() {
                run.table = table;
            }
        }
    }

    /// A mod or code completed this vehicle chapter.
    fn skip(&mut self, chapter: usize) {
        if let Some(run) = self.run() {
            run.current = run.current.filter(|&(c, _)| c != chapter);
            if !run.skipped.contains(&chapter) {
                run.skipped.push(chapter);
            }
        }
    }

    fn table(&mut self, chapter: usize, bits: u16, at: Point) {
        // Nothing but playing it completes a chapter in the stock game, or loading a save that has it.
        let completed = bits & COMPLETE != 0 && self.table.is_none_or(|t| t[chapter].bits & COMPLETE == 0);
        let playing = self.visit.is_some_and(|(c, ..)| c == chapter);
        let loading = self.loaded || !self.played || self.level.is_none_or(|l| l == TITLE);
        let finished = self.run().is_some_and(|run| run.ends.iter().any(|e| e.chapter == chapter));
        if completed && VEHICLES.contains(&chapter) && !playing && !loading && !finished {
            self.skip(chapter);
        }
        let ended = self.visit.filter(|(c, _, ended)| *c == chapter && *ended);
        let ended = ended.and_then(|_| self.run()?.ends.last().map(|e| e.at));
        let saved = &mut self.table.get_or_insert_default()[chapter];
        let new = bits & !std::mem::replace(&mut saved.bits, bits);
        // Loading a save puts back what was there.
        let on_title = self.level.is_none_or(|l| l == TITLE || l < 0) || self.loaded;
        if on_title {
            return;
        }
        for (bit, point) in [(TRUE_JEDI, &mut saved.jedi), (MINIKIT, &mut saved.minikit)] {
            if new & bit != 0 {
                *point = ended.unwrap_or(at);
            }
        }
        let table = self.table;
        if let Some(run) = self.run() {
            run.table = table;
        }
    }

    /// The attempts, oldest first. `end` is the frame after the recording's last.
    pub fn finish(mut self, end: u32) -> Vec<Attempt> {
        if let Some(last) = self.attempts.last_mut() {
            last.end = left_by(self.left, self.waiting, end);
        }
        self.attempts
    }
}

/// The end of an attempt that was left there: it shows the title screen that it went back to, until the game
/// starts again or `next`.
fn left_by(left: Option<Away>, waiting: Option<Away>, next: u32) -> u32 {
    let shown = left.map_or(next, |away| away.at.frame.saturating_add(if away.boot { 0 } else { LEAD_OUT }));
    let started = waiting.filter(|away| away.boot).map_or(next, |away| away.at.frame);
    shown.min(started).min(next)
}

/// Attempts from what a file says happened, in any order. `end` is the frame after the last.
pub fn from_events(mut events: Vec<(Point, What)>, knows_saves: bool, end: u32) -> Vec<Attempt> {
    events.sort_by_key(|(at, what)| (at.frame, what.order()));
    let mut tracker = Tracker::new(knows_saves);
    for (at, what) in events {
        tracker.add(at, what);
    }
    tracker.finish(end)
}

/// What a replay's timeline has to say: its levels and its rooms. `ms` is when a frame was.
pub fn timeline_events(
    levels: impl Iterator<Item = (u32, i32)>,
    rooms: &[crate::replays::RoomSplit],
    ms: impl Fn(u32) -> u32,
) -> Vec<(Point, What)> {
    use crate::replays::RoomKind;
    let at = |frame| Point { frame, ms: ms(frame) };
    let mut events: Vec<_> = levels.map(|(frame, level)| (at(frame), What::Level(level))).collect();
    let mut outro = None::<(i32, u32)>;
    for room in rooms {
        let (start, end) = (at(room.start_frame), at(room.end_frame));
        let chapter = chapters::index(room.level);
        match room.kind {
            RoomKind::NewGame => events.push((start, What::NewGame)),
            RoomKind::RunEnd => {
                // Recordings before LINK_COMPAT 140 repeat it for as long as the outro plays.
                let again = outro.replace((room.level, room.start_frame));
                if again != room.start_frame.checked_sub(1).map(|before| (room.level, before)) {
                    events.extend(chapter.map(|c| (start, What::End(c))));
                }
            }
            RoomKind::ChapterEnd => events.extend(chapter.map(|c| (end, What::End(c)))),
            RoomKind::Split => {}
            RoomKind::Continue => {}
        }
        if room.is_room() {
            events.push((start, What::Level(room.level)));
        }
    }
    events
}

/// Said of an attempt that started from a save, or whose start isn't in the recording.
pub const NO_NEW_GAME: &str = "It doesn't start with a New Game.";

/// Said of practice: that the player had it on, or that it started from a save.
const MARKED: &str = "The Practice option was on.";
const FROM_SAVE: &str = "It starts from a save, not with New Game.";

/// Said of a recording without the save table.
pub const NOT_IN_IT: &str = "Minikits, True Jedi and Free Play aren't in this recording.";

/// Said of a Free Play run in a recording that lacks it.
const EARLY_START: &str = "It doesn't say when the first level's intro text went away, which is when a Free Play run starts, so that text is in the time.";

/// Said of a recording without the console's clock.
pub const UNTIMED: &str = "It's from an older Podrace that didn't record the console's clock, so its times leave out movies and parts of each reset.";

/// The best time of each chapter in a set of runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Best {
    times: [Option<u32>; CHAPTERS],
    /// There was another time to beat. A copy of the same run has the same times.
    beaten: [bool; CHAPTERS],
}

impl Best {
    pub fn add(&mut self, run: &Run) {
        if run.untimed || (run.marked && run.practice().is_some()) {
            return;
        }
        // Without a New Game the first chapter's time isn't one to compare with. Baby menu can go to the last room of a
        // chapter, so nothing after that counts either.
        let counts = |end: Point| run.start.is_some() && run.jumped.is_none_or(|jump| end.frame < jump.at.frame);
        for segment in run.segments().iter().filter(|s| s.end.is_some_and(counts)) {
            let best = &mut self.times[segment.chapter];
            self.beaten[segment.chapter] |= best.is_some_and(|b| b != segment.ms);
            *best = Some(best.map_or(segment.ms, |b| b.min(segment.ms)));
        }
    }

    /// The best time of a chapter, if more than one run has finished it.
    pub fn of(&self, chapter: usize) -> Option<u32> {
        self.times[chapter].filter(|_| self.beaten[chapter])
    }

    /// The sum of the best time of each of these, if there is one for them all.
    pub fn sum(&self, chapters: impl Iterator<Item = usize>) -> Option<u32> {
        chapters.map(|c| self.times[c]).sum()
    }

    pub fn any_percent(&self) -> Option<u32> {
        self.sum(0..STORY)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The first level of each chapter, and its status screen.
    const LEVELS: [(i32, i32); CHAPTERS] = [
        (0, 6), (7, 13), (14, 22), (23, 32), (33, 43), (44, 50), (52, 61), (62, 71), (72, 75), (76, 78), (79, 83),
        (86, 87), (88, 97), (98, 99), (100, 104), (105, 110), (111, 115), (119, 122),
    ];

    /// Something happens every second, and a chapter takes ten.
    #[derive(Default)]
    pub struct Script {
        now: u32,
        pub events: Vec<(Point, What)>,
    }

    impl Script {
        pub fn add(&mut self, what: What) -> &mut Self {
            self.now += 1;
            self.events.push((Point { frame: self.now * 60, ms: self.now * 1000 }, what));
            self
        }
        pub fn new_game(&mut self) -> &mut Self {
            self.add(What::Level(TITLE)).add(What::NewGame).add(What::Level(DINER))
        }
        pub fn load(&mut self) -> &mut Self {
            self.add(What::Level(-1)).add(What::Level(TITLE)).add(What::Level(DINER))
        }
        pub fn play(&mut self, chapters: impl IntoIterator<Item = usize>) -> &mut Self {
            for c in chapters {
                self.add(What::Level(LEVELS[c].0));
                self.now += if VEHICLES.contains(&c) { 37 } else { 7 };
                self.add(What::End(c)).add(What::Level(LEVELS[c].1));
            }
            self
        }
        /// Finishes chapters whose place in the save table then gets these bits.
        fn play_and_note(&mut self, chapters: impl IntoIterator<Item = usize>, bits: u16) -> &mut Self {
            for c in chapters {
                self.play([c]);
                let place = (0..22).find(|&i| from_save_table(i) == Some(c)).unwrap();
                self.add(What::Table(place, bits));
            }
            self
        }
        fn attempts(&self, knows_saves: bool) -> Vec<Attempt> {
            from_events(self.events.clone(), knows_saves, (self.now + 1) * 60)
        }
        pub fn runs(&self, knows_saves: bool) -> Vec<Run> {
            self.attempts(knows_saves).into_iter().map(|attempt| attempt.run).collect()
        }
        fn run(&self) -> Run {
            self.runs(true).pop().unwrap()
        }
    }

    #[test]
    fn any_percent_needs_every_episode_in_any_order() {
        // Darth Maul alone isn't a run, though he's the usual end of one.
        let run = Script::default().new_game().play(0..6).run();
        assert_eq!(run.verdict(), Verdict::NotComplete("6 of 17 chapters. Left: Episode II and Episode III.".into()));
        assert!(run.complete().is_empty());

        for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
            let run = Script::default().new_game().play(order.into_iter().flat_map(|e| EPISODES[e].clone())).run();
            // From New Game, at the second second, to the end of the last chapter.
            assert_eq!(run.complete(), [(Category::AnyPercent, 260_000)]);
            assert_eq!(run.verdict(), Verdict::Complete);
            let segments = run.segments();
            assert_eq!(segments.len(), 17);
            assert_eq!(segments.iter().map(|s| s.ms).sum::<u32>(), segments[16].split);
            assert_eq!(segments[16].split, 260_000);
        }
        let run = Script::default().new_game().play((0..17).filter(|c| ![8, 14].contains(c))).run();
        let Verdict::NotComplete(why) = run.verdict() else { panic!("{run:?}") };
        assert_eq!(why, "15 of 17 chapters. Left: Jedi Battle and Defense of Kashyyyk.");
    }

    /// Nocuts Noships loads a room of a vehicle chapter for a moment and completes it. For the podrace that's an outro,
    /// and with Skip status screens no room loads at all.
    fn without_ships(chapters: impl IntoIterator<Item = usize>, rooms: bool) -> Script {
        let mut script = Script::default();
        script.new_game();
        for c in chapters {
            let place = (0..22).find(|&i| from_save_table(i) == Some(c)).unwrap();
            if !VEHICLES.contains(&c) {
                script.play_and_note([c], COMPLETE);
                continue;
            }
            if rooms {
                script.add(What::Level(if c == 3 { 31 } else { LEVELS[c].0 }));
            }
            script.add(What::Table(place, COMPLETE | TRUE_JEDI | MINIKIT));
            if rooms {
                script.add(What::End(c)).add(What::Level(LEVELS[c].1));
            }
        }
        script
    }

    #[test]
    fn a_vehicle_chapter_that_a_mod_completed_was_not_played() {
        for rooms in [true, false] {
            let run = without_ships(0..17, rooms).run();
            assert_eq!((run.cleared(), run.skipped.clone()), (14, VEHICLES.to_vec()), "{rooms}");
            let Verdict::NotComplete(why) = run.verdict() else { panic!("{run:?}") };
            assert_eq!(
                why,
                "All 14 chapters that it played are finished. Mos Espa Podrace, Gunship Cavalry and Battle over \
                 Coruscant were skipped, as Nocuts Noships does."
            );
            // They have no split, and no best time of a second for other runs to be compared with.
            assert!(run.segments().iter().all(|s| !VEHICLES.contains(&s.chapter)));
            let mut best = Best::default();
            best.add(&run);
            assert_eq!(VEHICLES.map(|c| best.times[c]), [None; 3]);

            let run = without_ships(0..5, rooms).run();
            assert_eq!(
                run.verdict(),
                Verdict::NotComplete(
                    "4 of 17 chapters. Left: Darth Maul, Episode II and Episode III. Mos Espa Podrace was skipped, as \
                     Nocuts Noships does."
                        .into()
                )
            );
        }
        // Really played, its place in the table fills in as it ends.
        let run = Script::default().new_game().play_and_note(0..17, COMPLETE).run();
        assert_eq!((run.verdict(), run.skipped), (Verdict::Complete, vec![]));
    }

    #[test]
    fn a_skipped_chapter_is_lost_with_the_save_it_was_in() {
        let mut script = without_ships([2, 3], true);
        script.load().add(What::Table(3, 0)).add(What::Level(LEVELS[2].0));
        assert!(script.run().skipped.is_empty());
        // A save that has it is no sign of a skip.
        let mut script = Script::default();
        script.add(What::Level(TITLE)).add(What::Table(3, COMPLETE)).add(What::Level(DINER)).play([4]);
        assert!(script.run().skipped.is_empty());
    }

    #[test]
    fn a_new_hope_makes_it_all_levels() {
        let run = Script::default().new_game().play(0..18).run();
        assert_eq!(run.complete(), [(Category::AllLevels, 270_000), (Category::AnyPercent, 260_000)]);
        assert!(run.evidence().iter().any(|l| l.contains("Minikits") && l.contains("aren't in this recording")));
    }

    #[test]
    fn minikits_and_true_jedi_come_from_the_save_table() {
        let mut script = Script::default();
        script.add(What::Table(0, 1)).new_game().play_and_note(0..17, 1 | COMPLETE | MINIKIT);
        let run = script.run();
        // The table is written just after the level ends, which is where the time stops.
        let any = run.time(Category::AnyPercent).unwrap();
        assert_eq!(run.complete(), [(Category::AllMinikits, any), (Category::AnyPercent, any)]);

        script.play_and_note([17], COMPLETE);
        assert_eq!(script.run().time(Category::Hundred), None);
        script.add(What::FreePlay(true)).play_and_note(0..17, 1 | COMPLETE | MINIKIT | TRUE_JEDI);
        let run = script.run();
        assert_eq!(run.complete()[0], (Category::Hundred, run.ends.last().unwrap().at.ms - run.start.unwrap().ms));
        assert_eq!(run.time(Category::AllMinikits), Some(any));
        // Free Play leaves the story's splits alone.
        assert_eq!(run.segments().len(), 18);
    }

    #[test]
    fn a_minikit_built_in_the_level_counts_when_the_level_ends() {
        let mut script = Script::default();
        script.new_game().play_and_note(0..16, COMPLETE | MINIKIT);
        script.add(What::Level(111)).add(What::Table(18, 1 | MINIKIT)).add(What::End(16));
        let run = script.run();
        assert_eq!(run.time(Category::AllMinikits), run.time(Category::AnyPercent));
        assert!(run.time(Category::AllMinikits).is_some());
    }

    #[test]
    fn free_play_counts_from_any_save() {
        let mut script = Script::default();
        let levels = || (0..17).filter(|c| !VEHICLES.contains(c));
        script.load().add(What::FreePlay(true)).play([4, 0]).play(levels());
        let run = script.run();
        // The two before it were practice.
        assert_eq!(run.complete(), [(Category::FreePlay, 138_000)]);
        assert_eq!(run.segments().len(), 14);
        assert!(run.evidence().iter().any(|l| l == EARLY_START));
        // The intro text of the first level stays up for as long as the player likes. Only it is left out.
        let shown: Vec<_> = script.events.iter().filter_map(|&(at, what)| match what {
            What::Level(l) if l < DINER && !chapters::is_status(l) => Some((Point { frame: at.frame + 90, ms: at.ms + 1_500 }, What::Shown(l))),
            _ => None,
        }).collect();
        script.events.extend(shown);
        let run = script.run();
        assert_eq!(run.complete(), [(Category::FreePlay, 136_500)]);
        assert_eq!(run.segments()[0].ms, 6_500);
        assert_eq!(run.segments().iter().map(|s| s.ms).sum::<u32>(), 136_500);
        assert!(run.evidence().iter().all(|l| l != EARLY_START));
        // Without knowing that it was Free Play, nothing can be said.
        script.events.retain(|(_, what)| !matches!(what, What::FreePlay(_)));
        assert_eq!(script.run().verdict(), Verdict::CantTell(NO_NEW_GAME.into()));
    }

    #[test]
    fn loading_goes_back_to_what_was_saved() {
        // The sixth chapter was finished, but not saved before the reset.
        let mut script = Script::default();
        script.new_game().play(0..5).add(What::Saved).play([5]).load();
        let lost = script.runs(true).pop().unwrap();
        assert_eq!((lost.cleared(), lost.loads), (5, 1));
        script.play([5]).add(What::Saved).load().play(6..17);
        let run = script.run();
        assert!(run.time(Category::AnyPercent).is_some());
        // The time doesn't stop for a reset.
        assert_eq!(run.segments().iter().map(|s| s.ms).sum::<u32>(), run.time(Category::AnyPercent).unwrap());

        // A save from before this run is another's.
        let runs = Script::default().new_game().load().play(0..17).runs(true);
        assert_eq!(runs.iter().map(Run::cleared).collect::<Vec<_>>(), [0, 17]);
        assert_eq!(runs[1].verdict(), Verdict::CantTell(NO_NEW_GAME.into()));
        // A recording that doesn't say when it saved can't tell the two apart, unless it has the table.
        let mut script = Script::default();
        script.new_game().play([0]).load().play(1..17);
        let [run] = &script.runs(false)[..] else { panic!("one run") };
        assert_eq!((run.verdict(), run.loads), (Verdict::Complete, 1));
        let loaded = |chapters: std::ops::Range<usize>| {
            let mut script = Script::default();
            script.add(What::Table(0, 1)).new_game().play_and_note([0], 1 | COMPLETE);
            script.add(What::Level(TITLE));
            for place in (0..22).filter(|&i| from_save_table(i).is_some_and(|c| chapters.contains(&c))) {
                script.add(What::Table(place, 1 | COMPLETE));
            }
            script.add(What::Level(DINER)).play(1..17).runs(false)
        };
        assert_eq!(loaded(0..1).iter().map(Run::cleared).collect::<Vec<_>>(), [17]);
        assert_eq!(loaded(0..4).iter().map(Run::cleared).collect::<Vec<_>>(), [1, 16]);
    }

    /// The attempts in a recording of this many frames, by what happened at some of them.
    fn attempts(events: &[(u32, What)], end: u32) -> Vec<Attempt> {
        let at = |&(frame, what): &(u32, What)| (Point { frame, ms: replays::frames_ms(frame, false) }, what);
        from_events(events.iter().map(at).collect(), false, end)
    }

    /// The first frame of each, the one that chose New Game or Load Game, and the one after its last.
    fn frames(attempts: &[Attempt]) -> Vec<(u32, u32, u32)> {
        assert!(attempts.iter().map(|a| a.number).eq(1..=attempts.len() as u32));
        attempts.iter().map(|a| (a.start, a.chosen, a.end)).collect()
    }

    const AT_TITLE: What = What::Level(TITLE);
    const AT_DINER: What = What::Level(DINER);

    #[test]
    fn every_new_game_has_an_attempt_from_the_title_screen_to_the_title_screen() {
        // Two real recordings, of someone who starts over soon after each New Game.
        let pc = [
            (1, What::Boot), (419, AT_TITLE), (628, What::NewGame), (662, AT_DINER), (1302, AT_TITLE),
            (1499, What::NewGame), (1533, AT_DINER), (1887, AT_TITLE), (2283, What::NewGame), (2317, AT_DINER),
            (2570, AT_TITLE), (2796, What::NewGame), (2830, AT_DINER), (3274, What::Level(2)),
        ];
        let found = attempts(&pc, 3581);
        // Each shows the quit to the title screen that ended it, and nothing of the one before it.
        assert_eq!(frames(&found), [(1, 628, 1499), (1302, 1499, 2187), (1887, 2283, 2796), (2570, 2796, 3581)]);
        assert!(found.iter().all(|a| a.is_reset() && a.resets == 0));
        assert_eq!(found[1].began, replays::frames_ms(1302, false));

        let emulator = [
            (652, AT_TITLE), (905, What::NewGame), (941, AT_DINER), (1542, AT_TITLE), (1776, What::NewGame),
            (1812, AT_DINER), (2433, AT_TITLE), (2810, What::NewGame), (2846, AT_DINER),
        ];
        assert_eq!(frames(&attempts(&emulator, 3654)), [(0, 905, 1776), (1542, 1776, 2733), (2433, 2810, 3654)]);

        // Someone who leaves the title screen on for a while doesn't have to sit through it again.
        let long = [
            (400, AT_TITLE), (5000, What::NewGame), (5034, AT_DINER), (9000, AT_TITLE), (20_000, What::NewGame),
            (20_034, AT_DINER), (21_000, AT_TITLE),
        ];
        assert_eq!(frames(&attempts(&long, 30_000)), [(4400, 5000, 9300), (19_400, 20_000, 21_300)]);
        // The same as the game starts.
        let boots = [
            (1, What::Boot), (400, AT_TITLE), (1000, What::NewGame), (1034, AT_DINER), (5001, What::Boot),
            (5400, AT_TITLE), (20_000, What::NewGame), (20_034, AT_DINER),
        ];
        assert_eq!(frames(&attempts(&boots, 30_000)), [(1, 1000, 5001), (19_400, 20_000, 30_000)]);
    }

    #[test]
    fn a_new_game_without_the_title_screen_before_it_starts_there() {
        // A recording from before 1.2 that a New Game split from the one before it.
        let events = [(0, What::NewGame), (1, AT_TITLE), (34, AT_DINER), (900, AT_TITLE), (1000, What::NewGame), (1034, AT_DINER)];
        assert_eq!(frames(&attempts(&events, 2000)), [(0, 0, 1000), (900, 1000, 2000)]);
        // One without any level from before it was chosen.
        let events = [(500, What::NewGame), (534, AT_DINER), (700, What::NewGame), (734, AT_DINER)];
        assert_eq!(frames(&attempts(&events, 2000)), [(0, 500, 700), (700, 700, 2000)]);
        // The title screen alone is no attempt, and neither is the demo's picture of it.
        assert!(attempts(&[(1, What::Boot), (400, AT_TITLE)], 2000).is_empty());
    }

    #[test]
    fn a_run_goes_on_when_its_own_save_is_loaded() {
        // Saved, quit, loaded and played on. Then a restart (Ctrl+Shift+R), the same again, and a New Game.
        let events = [
            (1, What::Boot), (400, AT_TITLE), (600, What::NewGame), (634, AT_DINER), (700, What::Level(0)),
            (4000, What::End(0)), (4000, What::Level(6)), (4300, AT_DINER), (4500, AT_TITLE), (4800, AT_DINER),
            (4900, What::Level(7)), (8000, What::End(1)), (8000, What::Level(13)), (8300, AT_DINER),
            (8401, What::Boot), (8800, AT_TITLE), (9000, AT_DINER), (9100, What::Level(14)),
            (9501, What::Boot), (9900, AT_TITLE), (10_000, What::NewGame), (10_034, AT_DINER),
        ];
        let found = attempts(&events, 11_000);
        // What starts with the game is there from its first step, and what the game was closed in until its last.
        assert_eq!(frames(&found), [(1, 600, 9501), (9501, 10_000, 11_000)]);
        assert_eq!((found[0].resets, found[0].run.loads, found[0].run.cleared()), (2, 2, 2));
        assert!(!found[0].is_reset() && found[1].is_reset());
    }

    #[test]
    fn closed_games_that_did_nothing_belong_to_no_attempt() {
        let events = [
            (1, What::Boot), (400, AT_TITLE), (600, What::NewGame), (634, AT_DINER), (1001, What::Boot), (1400, AT_TITLE),
            (1501, What::Boot), (1900, AT_TITLE), (2000, What::NewGame), (2034, AT_DINER),
        ];
        // The second one has only the last of those starts, so it's over soon.
        assert_eq!(frames(&attempts(&events, 3000)), [(1, 600, 1001), (1501, 2000, 3000)]);
    }

    #[test]
    fn free_play_starts_again_with_each_save_that_is_loaded() {
        let free = (0, What::FreePlay(true));
        let level = |at: u32, first: i32, chapter: usize, status: i32| {
            [(at, What::Level(first)), (at + 900, What::End(chapter)), (at + 900, What::Level(status)), (at + 950, AT_DINER)]
        };
        let mut events = vec![free, (400, AT_TITLE), (600, AT_DINER)];
        events.extend(level(700, 0, 0, 6));
        events.extend([(2000, AT_TITLE), (2200, AT_DINER)]);
        events.extend(level(2300, 0, 0, 6));
        events.extend(level(3300, 7, 1, 13));
        let found = attempts(&events, 5000);
        assert_eq!(frames(&found), [(0, 600, 2200), (2000, 2200, 5000)]);
        assert_eq!(found.iter().map(|a| a.run.cleared()).collect::<Vec<_>>(), [0, 0]);
        assert_eq!(found.iter().map(|a| a.run.ends.len()).collect::<Vec<_>>(), [1, 2]);
        assert!(found.iter().all(|a| a.run.verdict() == Verdict::CantTell(NO_NEW_GAME.into())));
        // One that the game was restarted in goes on, as long as it plays something else.
        let restarted = |first: i32, chapter: usize, status: i32| {
            let mut events = vec![free, (400, AT_TITLE), (600, AT_DINER)];
            events.extend(level(700, 0, 0, 6));
            events.extend([(2001, What::Boot), (2400, AT_TITLE), (2600, AT_DINER)]);
            events.extend(level(2700, first, chapter, status));
            frames(&attempts(&events, 5000))
        };
        assert_eq!(restarted(7, 1, 13), [(0, 600, 5000)]);
        assert_eq!(restarted(0, 0, 6), [(0, 600, 2001), (2001, 2600, 5000)]);
    }

    #[test]
    fn each_new_game_is_a_run_and_the_best_counts() {
        let mut script = Script::default();
        script.new_game().add(What::Level(0)).new_game().play(0..2).new_game().play([0]).add(What::Level(7));
        let runs = script.runs(true);
        assert_eq!(runs.iter().map(Run::cleared).collect::<Vec<_>>(), [0, 2, 1]);
        assert_eq!(runs[0].current.map(|(c, _)| c), Some(0));
        assert_eq!(runs[0].verdict(), Verdict::NotComplete("No chapter finished.".into()));
        assert_eq!(runs.iter().max_by_key(|r| r.rank()), Some(&runs[1]));
        let last = runs[2].segments();
        assert_eq!((last.len(), last[1].end, last[1].name()), (2, None, "Invasion of Naboo"));

        let mut best = Best::default();
        runs.iter().for_each(|r| best.add(r));
        assert_eq!(best.times[..3], [Some(10_000), Some(10_000), None]);
        assert_eq!((best.sum(0..2), best.any_percent()), (Some(20_000), None));
    }

    #[test]
    fn a_jump_out_of_a_chapter_makes_it_practice() {
        let level = |c: usize| What::Level(LEVELS[c].0);
        // The story goes to the next chapter, or over a vehicle chapter that a mod skips. The diner has a door to any.
        for (from, between, to) in [(1, None, 1), (1, None, 2), (2, None, 4), (8, None, 10), (10, None, 12), (1, Some(DINER), 8), (8, Some(TITLE), 1)] {
            let mut script = Script::default();
            script.new_game().add(level(from));
            if let Some(between) = between {
                script.add(What::Level(between));
            }
            assert_eq!(script.add(level(to)).run().jumped, None, "{from} to {to}");
        }

        let mut script = Script::default();
        script.new_game().play([0]).add(level(1)).add(level(8)).add(level(3)).play([4]);
        let why = format!("It jumped from {} to {}, as Baby menu does.", chapters::NAMES[1], chapters::NAMES[8]);
        assert_eq!(script.run().verdict(), Verdict::Practice(why.clone()));
        // It can go to the last room of a chapter, so only what was finished before it can be the best.
        let mut best = Best::default();
        best.add(&script.run());
        assert_eq!(best.times.iter().flatten().count(), 1);
        assert_eq!(best.times[0], Some(10_000));
        // One that finishes is judged as any other, with that said.
        let run = script.play(0..STORY).run();
        assert_eq!((run.verdict(), run.practice()), (Verdict::Complete, None));
        assert!(run.evidence().contains(&why));
    }

    #[test]
    fn what_the_player_marked_is_practice_unless_it_was_finished() {
        let mut run = Script::default().new_game().play(0..3).run();
        assert!(matches!(run.verdict(), Verdict::NotComplete(_)));
        run.marked = true;
        let marked = Verdict::Practice(MARKED.into());
        assert_eq!(run.verdict(), marked);
        assert_eq!(Run { marked: true, ..Run::default() }.verdict(), marked);
        let mut best = Best::default();
        best.add(&run);
        assert_eq!(best, Best::default());
        let run = Run { marked: true, ..Script::default().new_game().play(0..STORY).run() };
        assert_eq!(run.verdict(), Verdict::Complete);
        assert!(run.evidence().contains(&MARKED.into()));
        best.add(&run);
        assert!(best.any_percent().is_some());
    }

    #[test]
    fn times_by_frames_are_never_the_best() {
        let run = Script::default().new_game().play(0..17).run();
        let untimed = Run { untimed: true, ..run.clone() };
        let mut best = Best::default();
        best.add(&untimed);
        assert_eq!(best, Best::default());
        best.add(&run);
        assert_eq!(best.any_percent(), Some(260_000));
        assert!(untimed.evidence().iter().any(|l| l == UNTIMED) && untimed.evidence()[0].contains("in about "));
        assert!(run.evidence().iter().all(|l| !l.contains("about")));
    }

    #[test]
    fn a_loadless_time_counts_only_the_loads_within_it() {
        let mut run = Script::default().new_game().play(0..STORY).run();
        assert_eq!(run.loadless(Category::AnyPercent), None);
        let (start, end) = (run.start.unwrap().ms, run.ends.last().unwrap().at.ms);
        let first = run.ends[0].at.ms;
        // Before the run, halfway into its start, in the first and second chapter, and after its end.
        run.loading = Some(vec![(0, 500), (start - 500, start + 500), (first - 2_000, first - 1_000), (first, first + 3_000), (end, end + 9_000)]);
        let time = run.time(Category::AnyPercent).unwrap();
        assert_eq!(run.loadless(Category::AnyPercent), Some(time - 4_500));
        assert_eq!(run.loadless(Category::AllLevels), None);
        let rows = run.segments();
        assert_eq!(rows[0].loadless, Some(rows[0].split - 1_500));
        assert_eq!(rows[16].loadless, run.loadless(Category::AnyPercent));
        assert!(run.evidence()[0].contains(" loadless: "));
    }

    #[test]
    fn nothing_known_is_not_the_same_as_not_complete() {
        assert!(matches!(Run::default().verdict(), Verdict::CantTell(_)));
        assert!(from_events(Vec::new(), false, 0).is_empty());
    }
}
