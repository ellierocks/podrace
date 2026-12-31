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
use crate::chapters;
use serde::{Deserialize, Serialize};

/// The episodes' chapters, as places in `chapters`. The one after them is A New Hope.
const EPISODES: [std::ops::Range<usize>; 3] = [0..6, 6..11, 11..17];
const STORY: usize = 17;
const NEW_HOPE: usize = 17;
const CHAPTERS: usize = 18;
/// The podrace, the gunships and Coruscant aren't in the Free Play category.
const NOT_IN_FREE_PLAY: [usize; 3] = [3, 9, 11];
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
            What::Table(..) => 0,
            What::FreePlay(_) => 1,
            What::End(_) => 2,
            What::NewGame | What::Loaded | What::Saved => 3,
            What::Level(_) => 4,
            What::Shown(_) => 5,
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

/// Everything between one New Game and the next.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// None if the recording doesn't start with a New Game.
    pub start: Option<Point>,
    /// The chapters it finished, in order. Those lost by loading an older save aren't in it.
    pub ends: Vec<End>,
    /// The last chapter it went into, if it didn't finish that one.
    pub current: Option<(usize, Point)>,
    /// How often it loaded a save.
    pub loads: u32,
    /// It loaded a save that it hadn't made.
    pub foreign: bool,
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
        let free = |e: &End| e.free_play == Some(true) && e.chapter < STORY && !NOT_IN_FREE_PLAY.contains(&e.chapter);
        let (mut best, all) = (None::<&[End]>, (1u32 << STORY) - 1 - NOT_IN_FREE_PLAY.iter().map(|c| 1 << c).sum::<u32>());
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
        if let (Some(start), false) = (self.start, self.foreign) {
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
        if !self.seen {
            return Verdict::CantTell("This recording doesn't say which levels it played.".into());
        }
        if self.foreign {
            return Verdict::CantTell("It loaded a save that this run didn't make.".into());
        }
        if self.start.is_none() {
            return Verdict::CantTell("The recording doesn't start with a New Game.".into());
        }
        Verdict::NotComplete(self.missing())
    }

    /// What it lacks for Any%.
    fn missing(&self) -> String {
        let mut done = [false; CHAPTERS];
        for end in self.story() {
            done[end.chapter] = true;
        }
        let count = done[..STORY].iter().filter(|d| **d).count();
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
        let last = left.pop().unwrap_or_default();
        let left = if left.is_empty() { last } else { format!("{} and {last}", left.join(", ")) };
        format!("{count} of {STORY} chapters. Left: {left}.")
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

/// Follows a recording from its first step to its last.
#[derive(Default)]
pub struct Tracker {
    runs: Vec<Run>,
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
    table: Option<[Saved; CHAPTERS]>,
}

impl Tracker {
    /// `knows_saves`: Saved events will come for every save.
    pub fn new(knows_saves: bool) -> Self {
        Self { knows_saves, ..Default::default() }
    }

    pub fn add(&mut self, at: Point, what: What) {
        match what {
            What::NewGame => {
                self.chosen = true;
                self.begin(Some(at));
            }
            What::Loaded => {
                self.chosen = true;
                self.load();
            }
            What::Saved => self.saved = self.runs.last().map(|r| r.ends.clone()),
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

    fn begin(&mut self, start: Option<Point>) {
        self.runs.push(Run { start, ..Default::default() });
        (self.visit, self.saved, self.loaded) = (None, None, false);
        self.table = self.table.map(|_| Default::default());
    }

    fn load(&mut self) {
        self.visit = None;
        let Some(run) = self.runs.last_mut() else { return self.begin(None) };
        run.loads += 1;
        self.loaded = true;
        if self.knows_saves {
            match &self.saved {
                Some(ends) => run.ends.clone_from(ends),
                // Without a save of its own, it goes on from some other run's.
                None => run.foreign |= run.start.is_some(),
            }
        }
    }

    fn enter(&mut self, level: i32, at: Point) {
        let before = self.level.replace(level);
        if before == Some(level) {
            return;
        }
        if level == TITLE {
            self.chosen = false;
        }
        if level == DINER && before == Some(TITLE) && !self.chosen {
            self.load();
        }
        if let Some(run) = self.runs.last_mut() {
            run.seen = true;
        }
        let Some(chapter) = chapters::index(level) else {
            self.visit = None;
            return;
        };
        if let Some(ended) = ends_chapter(level) {
            self.end(ended, at);
            return;
        }
        if self.runs.is_empty() {
            self.begin(None);
        }
        if std::mem::take(&mut self.loaded) {
            self.compare_with_save();
        }
        if self.visit.is_none_or(|(c, _, ended)| c != chapter || ended) {
            self.visit = Some((chapter, at, false));
            self.shown = None;
            if let Some(run) = self.runs.last_mut() {
                run.current = Some((chapter, at));
                run.seen = true;
                run.table = self.table;
            }
        }
    }

    /// The save table is the loaded save's now, so it says what the run still has.
    fn compare_with_save(&mut self) {
        let (Some(run), Some(table)) = (self.runs.last_mut(), &self.table) else { return };
        let complete = |c: usize| table[c].bits & COMPLETE != 0;
        run.foreign |= run.start.is_some() && (0..CHAPTERS).any(|c| complete(c) && run.ends.iter().all(|e| e.chapter != c));
        run.ends.retain(|e| complete(e.chapter));
    }

    fn end(&mut self, chapter: usize, at: Point) {
        let free_play = self.free_play;
        let Some((playing, entered, ended)) = &mut self.visit else { return };
        if *playing != chapter || std::mem::replace(ended, true) {
            return;
        }
        let entered = *entered;
        if let Some(run) = self.runs.last_mut() {
            run.ends.push(End { chapter, entered, shown: self.shown, at, free_play });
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
            if let Some(run) = self.runs.last_mut() {
                run.table = self.table;
            }
        }
    }

    fn table(&mut self, chapter: usize, bits: u16, at: Point) {
        let saved = &mut self.table.get_or_insert_default()[chapter];
        let new = bits & !std::mem::replace(&mut saved.bits, bits);
        // Loading a save puts back what was there.
        let on_title = self.level.is_none_or(|l| l == TITLE || l < 0) || self.loaded;
        if on_title {
            return;
        }
        let ended = self.visit.filter(|(c, _, ended)| *c == chapter && *ended);
        let run = self.runs.last();
        let at = ended.and_then(|_| run?.ends.last()).map_or(at, |e| e.at);
        for (bit, point) in [(TRUE_JEDI, &mut saved.jedi), (MINIKIT, &mut saved.minikit)] {
            if new & bit != 0 {
                *point = at;
            }
        }
        if let Some(run) = self.runs.last_mut() {
            run.table = self.table;
        }
    }

    /// The runs, oldest first.
    pub fn finish(self) -> Vec<Run> {
        self.runs
    }
}

/// Runs from what a file says happened, in any order.
pub fn from_events(mut events: Vec<(Point, What)>, knows_saves: bool) -> Vec<Run> {
    events.sort_by_key(|(at, what)| (at.frame, what.order()));
    let mut tracker = Tracker::new(knows_saves);
    for (at, what) in events {
        tracker.add(at, what);
    }
    tracker.finish()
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
        if run.untimed {
            return;
        }
        // Without a New Game the first chapter's time isn't one to compare with.
        for segment in run.segments().iter().filter(|s| s.end.is_some() && run.start.is_some()) {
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
                self.now += 7;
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
        pub fn runs(&self, knows_saves: bool) -> Vec<Run> {
            from_events(self.events.clone(), knows_saves)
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
            assert_eq!(run.complete(), [(Category::AnyPercent, 17 * 10_000)]);
            assert_eq!(run.verdict(), Verdict::Complete);
            let segments = run.segments();
            assert_eq!(segments.len(), 17);
            assert_eq!(segments.iter().map(|s| s.ms).sum::<u32>(), segments[16].split);
            assert_eq!(segments[16].split, 170_000);
        }
        let run = Script::default().new_game().play((0..17).filter(|c| ![8, 14].contains(c))).run();
        let Verdict::NotComplete(why) = run.verdict() else { panic!("{run:?}") };
        assert_eq!(why, "15 of 17 chapters. Left: Jedi Battle and Defense of Kashyyyk.");
    }

    #[test]
    fn a_new_hope_makes_it_all_levels() {
        let run = Script::default().new_game().play(0..18).run();
        assert_eq!(run.complete(), [(Category::AllLevels, 180_000), (Category::AnyPercent, 170_000)]);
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
        let levels = || (0..17).filter(|c| !NOT_IN_FREE_PLAY.contains(c));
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
        assert_eq!(script.run().verdict(), Verdict::CantTell("The recording doesn't start with a New Game.".into()));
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

        // A save from before this run isn't part of it.
        let foreign = Script::default().new_game().load().play(0..17).run();
        assert!(matches!(foreign.verdict(), Verdict::CantTell(_)), "{foreign:?}");
        // A recording that doesn't say when it saved can't tell the two apart, unless it has the table.
        let mut script = Script::default();
        script.new_game().play([0]).load().play(1..17);
        assert_eq!(script.runs(false)[0].verdict(), Verdict::Complete);
        let mut script = Script::default();
        script.add(What::Table(0, 1)).new_game().play_and_note([0], 1 | COMPLETE);
        script.add(What::Level(TITLE));
        for place in 0..19 {
            script.add(What::Table(place, 1 | COMPLETE));
        }
        script.add(What::Level(DINER)).play(1..17);
        assert!(matches!(script.runs(false)[0].verdict(), Verdict::CantTell(_)));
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
    fn times_by_frames_are_never_the_best() {
        let run = Script::default().new_game().play(0..17).run();
        let untimed = Run { untimed: true, ..run.clone() };
        let mut best = Best::default();
        best.add(&untimed);
        assert_eq!(best, Best::default());
        best.add(&run);
        assert_eq!(best.any_percent(), Some(170_000));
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
        assert!(from_events(Vec::new(), false).is_empty());
    }
}
