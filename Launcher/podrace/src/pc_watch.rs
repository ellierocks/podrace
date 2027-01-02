//! Watching PC recordings. All the files of a run play on one timeline, in one game. Others play them through unseen
//! meanwhile and keep moments of the game (Launcher/pc/replay-cache.c), so that the one being watched can go anywhere at
//! once. Those, and whatever else is made for it, are in memory and go when the replay is closed.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

use crate::memory_file::MemoryFile;
use crate::mods::{self, Mod};
use crate::pc_replays::{self, ForGame, RunTimeline, Trust};
use crate::{combined_runs, game, pc, pc_saves, Event, RoomMode};

/// What it takes to start the game, on any thread.
#[derive(Clone)]
pub struct Setup {
    pub data: PathBuf,
    pub install: pc::Install,
    pub display: pc::Display,
    /// Those that this Podrace has, or why it can't say.
    pub mods: Result<Vec<Mod>, String>,
}

/// What to watch.
pub enum Source {
    /// These recordings, one after the other.
    Files(Vec<PathBuf>),
    /// A `.podrace-run` archive.
    Archive(PathBuf),
}

/// Where to start.
#[derive(Clone, Copy)]
pub enum Place {
    Run(u32),
    Part(usize, u32),
}

/// A recording, and how its game has to start.
struct Part {
    /// Or the archive's, and its name there.
    path: PathBuf,
    file: ForGame,
    names: [String; 2],
    mods: Vec<Mod>,
    trust: Trust,
    saves: pc_saves::Saves,
    /// What the unseen game keeps, which the others go by.
    moments: MemoryFile,
    /// How much that may be, in MiB.
    memory: u32,
    /// An unseen game has started on it, which happens once.
    begun: AtomicBool,
}

/// A computer's memory is for more than this, and a game takes about 600 MB itself.
const MOST_MEMORY: u64 = 2 << 30;
const FOR_GAMES: u64 = 1400 << 20;
/// With less than this only the one that is watched keeps anything.
const LEAST_MEMORY: u32 = 64;

/// How many MiB the moments of a whole run may take, by what the computer has free.
fn memory_for_moments(free: u64) -> u32 {
    (free.saturating_sub(FOR_GAMES) / 2).min(MOST_MEMORY).wrapping_shr(20) as u32
}

impl Part {
    /// `trusted`: the game may load the states saved in the file, though this PC may not have made it.
    fn open(
        setup: &Setup,
        (path, file): (PathBuf, ForGame),
        trusted: bool,
        opened: pc_replays::PcPlaybackData,
        memory: u32,
    ) -> Result<(Self, Option<String>), String> {
        let all = setup.mods.as_deref().map_err(Clone::clone);
        let (mods, note) = mods::for_playback(RoomMode::Pc, all, &opened.mods, opened.meta.seat)?;
        let names = game::seat_names(opened.meta.seat, &opened.meta.me, &opened.meta.partner);
        let trust = if trusted { Trust::Yes(Vec::new()) } else { file.trust(&setup.data) };
        // On Windows it can't grow past this.
        let moments = MemoryFile::new(u64::from(memory.max(LEAST_MEMORY)) << 20).map_err(|e| e.to_string())?;
        let begun = AtomicBool::new(false);
        Ok((Self { path, file, names, mods, trust, saves: opened.saves, moments, memory, begun }, note))
    }

    fn states(&self) -> bool {
        matches!(self.trust, Trust::Yes(_))
    }

    /// Whether a game that started as `self` did can go on with `other`.
    fn like(&self, other: &Self) -> bool {
        let of = |p: &Self| p.mods.iter().map(|m| (m.id.clone(), m.hash.clone(), m.set.clone())).collect::<Vec<_>>();
        self.names == other.names && self.states() == other.states() && of(self) == of(other)
    }

    /// As the game has to name it.
    fn place(&self) -> Result<String, String> {
        pc::game_path(&self.file.place())
    }

    fn unfit(&self) -> &[u32] {
        match &self.trust {
            Trust::Yes(unfit) => unfit,
            Trust::No => &[],
        }
    }

    fn plan(&self, shown: pc::Shown) -> pc::ReplayPlan {
        let (path, names, mods) = (self.file.place(), self.names.clone(), self.mods.clone());
        pc::ReplayPlan { path, names, mods, states: self.states(), memory: self.memory.max(LEAST_MEMORY), shown }
    }
}

/// A clip resolved against the same clock that the hidden games will read.
pub struct Video {
    pub run: Box<Run>,
    pub range: Option<(u32, u32)>,
}

/// A run being watched.
pub struct Run {
    parts: Vec<Arc<Part>>,
    timeline: RunTimeline,
    /// The first frame and the last of what to show, if not all of it.
    view: Option<(u32, u32)>,
    /// The timelines that its games read as they start.
    timelines: Mutex<Vec<MemoryFile>>,
    /// The part that is playing, and where to start in it.
    current: usize,
    from: u32,
    speed: Option<u32>,
    paused: bool,
    /// Whether the viewer put the controls away, which lasts until they bring them back.
    hidden: bool,
    /// What Podrace has to say about its mods.
    pub note: Option<String>,
    /// The saves in an archive don't fit together.
    pub mismatch: bool,
    /// It played as recorded from its first frame until now.
    pub exact: bool,
}

impl Run {
    /// `view`: the first and the last of the run's frames to show, for one attempt of several.
    pub fn open(
        setup: &Setup,
        source: &Source,
        trusted: bool,
        from: Place,
        view: Option<(u32, u32)>,
    ) -> Result<Self, String> {
        Self::open_as(setup, source, trusted, from, view, false)
    }

    /// The run on a video's timeline (`RunTimeline::open_for_video`), from its beginning.
    pub fn open_for_video(setup: &Setup, source: &Source, clip: pc_replays::Clip) -> Result<Video, String> {
        let run = Box::new(Self::open_as(setup, source, false, Place::Run(0), None, true)?);
        let range = run.timeline.clip(clip)?;
        Ok(Video { run, range })
    }

    fn open_as(
        setup: &Setup,
        source: &Source,
        trusted: bool,
        from: Place,
        view: Option<(u32, u32)>,
        video: bool,
    ) -> Result<Self, String> {
        let (files, mismatch) = match source {
            Source::Files(paths) => {
                let open = |path: &PathBuf| Ok((path.clone(), ForGame::open(path).map_err(|e| e.to_string())?));
                (paths.iter().map(open).collect::<Result<Vec<_>, String>>()?, false)
            }
            Source::Archive(path) => {
                let mut files = Vec::new();
                let manifest = combined_runs::read_segments(path, |name, bytes| {
                    files.push((path.join(name), ForGame::from_bytes(bytes)?));
                    Ok(())
                })
                .map_err(|e| format!("Couldn't open the combined run: {e}"))?;
                let saves = combined_runs::overall_continuity(&manifest.segments);
                (files, saves == combined_runs::Continuity::Mismatch)
            }
        };
        let mut note = None;
        let mut parts = Vec::new();
        let only: Vec<_> = files.iter().map(|(_, file)| file.clone()).collect();
        let (timeline, recordings) = if video { RunTimeline::open_for_video(&only)? } else { RunTimeline::open(&only)? };
        let memory = memory_for_moments(crate::memory_file::free());
        for (i, (file, recording)) in files.into_iter().zip(recordings).enumerate() {
            let frames = timeline.starts.get(i + 1).unwrap_or(&timeline.total) - timeline.starts[i];
            let memory = u64::from(memory) * u64::from(frames) / u64::from(timeline.total.max(1));
            let (part, about) = Part::open(setup, file, trusted, recording, memory as u32)?;
            note = note.or(about);
            parts.push(Arc::new(part));
        }
        if view.is_some_and(|(first, last)| first == 0 || first > last || last > timeline.total) {
            return Err("That attempt isn't in the run.".into());
        }
        let (current, from) = match from {
            Place::Part(part, frame) => (part, frame),
            // What starts with a part starts before its first frame.
            Place::Run(frame) => {
                let frame = view.map_or(frame, |(first, last)| {
                    let starts = timeline.starts.binary_search(&(first - 1)).is_ok();
                    frame.clamp(first - u32::from(starts), last)
                });
                match timeline.starts.binary_search(&frame) {
                    Ok(part) => (part, 0),
                    Err(_) => timeline.locate(frame).ok_or("The recording ends before that.")?,
                }
            }
        };
        if current >= parts.len() {
            return Err("That part isn't in the run.".into());
        }
        let current = (current..parts.len()).find(|&part| from > 0 || !timeline.empty[part]).unwrap_or(current);
        let exact = current == 0 && from == 0;
        let (speed, paused, hidden) = (None, false, false);
        let timelines = Mutex::default();
        Ok(Self { parts, timeline, view, timelines, current, from, speed, paused, hidden, note, mismatch, exact })
    }

    /// Starts the game that shows it.
    pub fn start(
        &self,
        setup: &Setup,
        events: Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<pc::ReplayGame, String> {
        let part = &self.parts[self.current];
        // One that needs other mods gets a game of its own.
        let timeline = self.timeline_for(|_, other| part.like(other))?;
        let (from, speed, paused, hidden) = (self.from, self.speed, self.paused, self.hidden);
        let plan = part.plan(pc::Shown::Run { timeline, part: self.current, from, speed, paused, hidden });
        let data = &setup.data;
        pc::launch_replay(
            &setup.install,
            &pc_saves::playback_dir(data),
            &part.saves,
            &pc::prefix(data),
            &data.join("pc-replay.log"),
            pc::Display { windowed: true, ..setup.display },
            &plan,
            events,
            wake,
        )
    }

    /// What a game of it reads as it starts. `goes`: whether that one can go to the moments of this part.
    fn timeline_for(&self, goes: impl Fn(usize, &Part) -> bool) -> Result<PathBuf, String> {
        let mut files = Vec::new();
        let mut unfit = Vec::new();
        for (i, part) in self.parts.iter().enumerate() {
            let moments = if goes(i, part) { pc::game_path(part.moments.place().as_ref())? } else { String::new() };
            files.push((part.place()?, moments));
            unfit.extend(part.unfit().iter().map(|frame| self.timeline.starts[i] + frame));
        }
        let timeline = self.timeline.for_game(&files, &unfit, self.view);
        let timeline = timeline.map_err(|e| format!("Couldn't make the run's timeline: {e}"))?;
        let place = timeline.place().into();
        self.timelines.lock().unwrap_or_else(PoisonError::into_inner).push(timeline);
        Ok(place)
    }

    /// How many recordings it is made of.
    pub fn recordings(&self) -> usize {
        self.parts.len()
    }

    /// Where in the run this frame of one of its recordings is, as the run's frames count.
    pub fn run_frame(&self, recording: usize, frame: u32) -> u32 {
        self.timeline.starts.get(recording).copied().unwrap_or(0) + frame
    }

    /// What each game of a video plays when `games` run at once: every recording, the short ones too, as a
    /// video leaves nothing out, and the long ones shared between them. `range`: the first and the last of the
    /// run's frames that the video has, if not all.
    pub fn pieces(&self, games: usize, range: Option<(u32, u32)>) -> Vec<Piece> {
        // A game gets to its piece at once by the recording's own states.
        let stored: Vec<bool> = self.parts.iter().map(|part| part.states()).collect();
        pieces(&spans(&self.timeline.starts, self.timeline.total, range), &stored, games)
    }

    /// How long a video of it is, in milliseconds.
    pub fn length_ms(&self, range: Option<(u32, u32)>) -> u32 {
        range.map_or(self.timeline.length_ms, |(first, last)| {
            self.timeline.video_ms(last).saturating_sub(self.timeline.video_ms(first.max(1))).saturating_add(17)
        })
    }

    /// The chapters of a video of it.
    pub fn video_chapters(&self, range: Option<(u32, u32)>) -> Vec<crate::video_chapters::Mark> {
        self.timeline.video_chapters(range)
    }

    pub fn work_order(&self, pieces: &[Piece]) -> VecDeque<usize> {
        crate::video::work_order(pieces.iter().map(|piece| {
            if let Some((first, end)) = piece.frames {
                // The game plays up to its piece without rendering, which is that much faster.
                end - first + if piece.stored { 0 } else { first / SEEK_SPEED }
            } else {
                let starts = &self.timeline.starts;
                starts.get(piece.recording + 1).copied().unwrap_or(self.timeline.total) - starts[piece.recording]
            }
        }))
    }

    /// Starts the game that plays one piece of it unseen for a video, and sends its pictures and sound `to`
    /// the launcher at this `size`. `part`: which of the video's games it is. The folder it runs in is
    /// `video_folder`'s.
    pub fn film(
        &self,
        setup: &Setup,
        (part, piece): (usize, Piece),
        (to, size): (String, (u16, u16)),
        number: u64,
        events: Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<pc::ReplayGame, String> {
        let recording = self.parts.get(piece.recording).ok_or("That part isn't in the run.")?;
        // It goes nowhere but to the start of its piece, by the recording's own states.
        let timeline = self.timeline_for(|_, _| false)?;
        let data = &setup.data;
        let dir = video_folder(data, number, part);
        let display = pc::Display {
            windowed: true,
            resolution: Some(size),
            vsync: false,
            obs_capture: false,
            mangosplit: false,
            ..setup.display
        };
        pc::launch_video(
            &setup.install,
            &dir,
            &recording.saves,
            &pc::prefix(data),
            &dir.with_extension("log"),
            display,
            &recording.plan(pc::Shown::Video { timeline, part: piece.recording, frames: piece.frames, to }),
            (number, part),
            events,
            wake,
        )
    }

    pub fn trusted(&self) -> bool {
        self.parts[self.current].states()
    }

    /// The game went on to this part by itself.
    pub fn entered(&mut self, part: usize) {
        self.current = part.min(self.parts.len() - 1);
    }

    pub fn set_speed(&mut self, speed: Option<u32>) {
        self.speed = speed;
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    /// Where the game asks to go, which takes another one: "frame/speed/paused".
    pub fn jump(&mut self, detail: &str) -> Option<()> {
        let mut words = detail.split('/').map(str::parse::<u32>);
        let mut next = || words.next()?.ok();
        let (frame, speed, paused) = (next()?, next()?, next()?);
        (self.current, self.from) = self.timeline.locate(frame)?;
        (self.speed, self.paused, self.exact) = (Some(speed), paused != 0, false);
        Some(())
    }

    /// Goes on to the next part, if there is one to show.
    pub fn next(&mut self) -> bool {
        let shown = |part: &usize| self.view.is_none_or(|(_, last)| self.timeline.starts[*part] < last);
        let next = (self.current + 1..self.parts.len()).find(|&part| !self.timeline.empty[part]).filter(shown);
        if let Some(part) = next {
            (self.current, self.from, self.paused) = (part, 0, false);
        }
        next.is_some()
    }

    /// What to play unseen for it, the most wanted first.
    pub fn jobs(&self) -> Vec<Job> {
        let order = (self.current..self.parts.len()).chain((0..self.current).rev());
        order.filter(|&i| !self.timeline.empty[i]).map(|i| Job(self.parts[i].clone())).collect()
    }

    pub fn has(&self, path: &Path) -> bool {
        self.parts.iter().any(|part| part.path == path)
    }
}

/// Plays the recording of a run that someone else is still playing. Nothing in it is trusted with more than
/// a replay from a stranger is.
pub fn play_live(
    setup: &Setup,
    path: &Path,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<pc::ReplayGame, String> {
    let opened = pc_replays::open_for_playback(path).map_err(|e| e.to_string())?;
    let all = setup.mods.as_deref().map_err(Clone::clone);
    let (mods, _) = mods::for_playback(RoomMode::Pc, all, &opened.mods, opened.meta.seat)?;
    let names = game::seat_names(opened.meta.seat, &opened.meta.me, &opened.meta.partner);
    let plan = pc::ReplayPlan { path: path.into(), names, mods, states: false, memory: LEAST_MEMORY, shown: pc::Shown::Live };
    let data = &setup.data;
    pc::launch_replay(
        &setup.install,
        &pc_saves::playback_dir(data),
        &opened.saves,
        &pc::prefix(data),
        &data.join("pc-replay.log"),
        pc::Display { windowed: true, ..setup.display },
        &plan,
        events,
        wake,
    )
}

/// A recording to play unseen, for the one who is watching it.
#[derive(Clone)]
pub struct Job(Arc<Part>);

impl PartialEq for Job {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

struct Running {
    id: u64,
    job: Job,
    /// The folder it runs in, `pc-prepare-0` and so on.
    slot: usize,
    /// None until it has started.
    game: Option<Unseen>,
    stopping: bool,
    /// How it ended, in the game's words.
    ended: String,
    corrected: bool,
    /// The steps whose states in the recording weren't what the game had.
    unfit: Vec<u32>,
}

/// Plays the recordings of the run that is being watched through unseen, one or two at a time.
#[derive(Default)]
pub struct Preparer {
    waiting: VecDeque<Job>,
    running: Vec<Running>,
    last_id: u64,
    /// Whether each one that it played matched the recording from start to end.
    exact: HashMap<PathBuf, bool>,
}

/// What one game of a video plays: a recording, or its `frames` from the first of them to before the second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub recording: usize,
    pub frames: Option<(u32, u32)>,
    /// All the recording's moments are stored, so its game starts there. Without them it plays up to there first.
    pub stored: bool,
}

/// A game takes seconds to start, and may have to play to its piece before it films it. A piece of fewer frames
/// isn't worth that.
const SHORTEST_PIECE: u32 = 60 * 60;
const SHORTEST_STORED: u32 = 30 * 60;

/// What a video has of one recording: its frames from `first` to before `end`, which may be the `whole` of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    first: u32,
    end: u32,
    whole: bool,
}

/// What a video has of each recording of a run. `starts`: how many of the run's frames come before each, of
/// `total`. `range`: the first and the last of the run's frames that the video has, if not all.
fn spans(starts: &[u32], total: u32, range: Option<(u32, u32)>) -> Vec<Span> {
    let one = |(part, &base): (usize, &u32)| {
        let frames = starts.get(part + 1).unwrap_or(&total) - base;
        let (first, end) = match range {
            Some((from, to)) => (from.saturating_sub(base).max(1), to.saturating_sub(base).saturating_add(1).min(frames + 1)),
            None => (1, frames + 1),
        };
        // Without a range a recording with nothing in it is in the video all the same: its game shows that.
        Span { first, end, whole: range.is_none() || (first == 1 && end == frames + 1 && frames > 0) }
    };
    starts.iter().enumerate().map(one).collect()
}

/// How many times sooner a game gets to a frame in the middle of a recording than it films up to there, roughly.
const SEEK_SPEED: u32 = 10;

/// Where a recording's pieces begin and end, as fractions of what the video has of it. A game plays up to its
/// piece before it films it, so a later piece is that much shorter: each is nine tenths of the one before, and
/// all the games finish together. With equal pieces the last game of eight would still be filming when the
/// first had been done for a fifth of the time. Equal all the same if the last would be shorter than `least`.
fn edges(count: u64, least: f64) -> Vec<f64> {
    let (mut sizes, mut size) = (Vec::new(), 1.0);
    for _ in 0..count {
        sizes.push(size);
        size *= 1.0 - 1.0 / f64::from(SEEK_SPEED);
    }
    let all: f64 = sizes.iter().sum();
    if sizes.last().is_some_and(|last| last / all < least) {
        return (0..=count).map(|piece| piece as f64 / count as f64).collect();
    }
    let mut edges = vec![0.0];
    edges.extend(sizes.iter().scan(0.0, |so_far, size| {
        *so_far += size;
        Some(*so_far / all)
    }));
    edges[count as usize] = 1.0;
    edges
}

/// A run's recordings as pieces of about what each of `games` at once can have. A game gets to the middle of
/// a recording some ten times sooner than it films there, so a recording that is most of a run is filmed by
/// several. `stored`: whether each has its moments, with which it gets there at once.
fn pieces(spans: &[Span], stored: &[bool], games: usize) -> Vec<Piece> {
    let length = |span: &Span| u64::from(span.end.saturating_sub(span.first));
    let share = spans.iter().map(length).sum::<u64>() / games.max(1) as u64;
    let mut all = Vec::new();
    for (recording, (span, &stored)) in spans.iter().zip(stored).enumerate() {
        let (whole, frames) = (span.whole, length(span));
        if frames == 0 && !whole {
            continue;
        }
        let shortest = u64::from(if stored { SHORTEST_STORED } else { SHORTEST_PIECE });
        let share = share.max(shortest);
        let count = ((frames + share / 2) / share).min(frames / shortest).max(1);
        // Equal ones for games that start where they film.
        let least = if stored { 1.0 } else { shortest as f64 / frames.max(1) as f64 };
        let edges = edges(count, least);
        let edge = |piece: u64| span.first + (frames as f64 * edges[piece as usize]).round() as u32;
        all.extend((0..count).map(|piece| Piece {
            recording,
            frames: (count > 1 || !whole).then(|| (edge(piece), edge(piece + 1))),
            stored,
        }));
    }
    all
}

fn most_at_once() -> usize {
    1 + usize::from(std::thread::available_parallelism().is_ok_and(|cores| cores.get() >= 8))
}

/// A game that plays a recording unseen, and the timeline it reads.
pub struct Unseen {
    game: pc::ReplayGame,
    _timeline: MemoryFile,
}

/// `Preparer::start`'s answer.
pub type Started = Result<Unseen, String>;

impl Preparer {
    /// These and nothing else, in this order. Each is played once for as long as its run is open.
    pub fn now(&mut self, jobs: Vec<Job>) {
        self.stop_if(|running| !jobs.contains(&running.job));
        let waits = |job: &Job| job.0.memory >= LEAST_MEMORY && !job.0.begun.load(Ordering::Relaxed);
        self.waiting = jobs.into_iter().filter(waits).collect();
    }

    /// Whether these all matched their recordings, if that is known.
    pub fn exact(&self, run: &Run) -> Option<bool> {
        let parts = run.parts.iter().zip(&run.timeline.empty).filter(|(_, empty)| !**empty);
        parts.map(|(part, _)| self.exact.get(&part.path)).try_fold(true, |all, one| Some(all && *one?))
    }

    /// The run was closed. What was kept of it goes with the last of its games.
    pub fn stop(&mut self) {
        self.waiting.clear();
        self.stop_if(|_| true);
    }

    fn stop_if(&mut self, which: impl Fn(&Running) -> bool) {
        for running in self.running.iter_mut().filter(|r| !r.stopping && which(r)) {
            running.stopping = true;
            if let Some(unseen) = &running.game {
                unseen.game.stop("stopped");
            }
        }
    }

    pub fn busy(&self) -> bool {
        !self.running.is_empty()
    }

    pub fn has_room(&self) -> bool {
        !self.waiting.is_empty() && self.running.len() < most_at_once()
    }

    /// Starts what there is room for.
    pub fn start(&mut self, setup: &Setup, events: &Sender<Event>, wake: &Arc<dyn Fn() + Send + Sync>) {
        let most = most_at_once();
        while self.running.len() < most {
            let Some(job) = self.waiting.pop_front() else { return };
            job.0.begun.store(true, Ordering::Relaxed);
            let slot = (0..most).find(|slot| self.running.iter().all(|r| r.slot != *slot)).unwrap_or(0);
            self.last_id += 1;
            let id = self.last_id;
            self.running.push(Running {
                id,
                job: job.clone(),
                slot,
                game: None,
                stopping: false,
                ended: String::new(),
                corrected: false,
                unfit: Vec::new(),
            });
            let (setup, events, wake) = (setup.clone(), events.clone(), wake.clone());
            std::thread::spawn(move || {
                let started = launch(&setup, &job.0, slot, id, &events, &wake);
                let _ = events.send(Event::PcPrepareStarted(id, started));
                wake();
            });
        }
    }

    pub fn started(&mut self, id: u64, result: Started) {
        let Some(at) = self.running.iter().position(|r| r.id == id) else { return };
        match result {
            Ok(unseen) => {
                if self.running[at].stopping {
                    unseen.game.stop("stopped");
                }
                self.running[at].game = Some(unseen);
            }
            Err(_) => _ = self.running.remove(at),
        }
    }

    /// Gives back the recording it's about, if it doesn't play as recorded.
    pub fn status(&mut self, id: u64, status: &str, detail: String) -> Option<PathBuf> {
        let running = self.running.iter_mut().find(|r| r.id == id)?;
        match status {
            "ended" => running.ended = detail,
            "corrected" => running.corrected = true,
            "unfit" => running.unfit.extend(detail.parse::<u32>()),
            "mismatch" => return Some(running.job.0.path.clone()),
            _ => {}
        }
        None
    }

    pub fn exited(&mut self, id: u64, data: &Path) {
        let Some(at) = self.running.iter().position(|r| r.id == id) else { return };
        let running = self.running.remove(at);
        pc_saves::cleanup(&run_folder(data, running.slot));
        if running.stopping {
            return;
        }
        let part = running.job.0;
        let exact = running.ended == "Verified" && !running.corrected;
        self.exact.insert(part.path.clone(), exact);
        // Its states are what the game has at those steps, so the next time it can go by them.
        if exact && !part.states() {
            let data = data.to_owned();
            std::thread::spawn(move || {
                if let Err(e) = part.file.remember_checked(&data, &running.unfit) {
                    eprintln!("Podrace: couldn't note that a recording was checked: {e}");
                }
            });
        }
    }

    /// As Podrace closes.
    pub fn close(&mut self, data: &Path) {
        self.stop();
        for running in self.running.drain(..) {
            if running.game.is_some_and(|unseen| unseen.game.wait_for_exit()) {
                pc_saves::cleanup(&run_folder(data, running.slot));
            }
        }
    }
}

fn run_folder(data: &Path, slot: usize) -> PathBuf {
    data.join(format!("pc-prepare-{slot}"))
}

/// Where the game runs that plays this recording of a run for the video with this number. It is removed
/// when the game has closed (`pc_saves::cleanup`).
pub fn video_folder(data: &Path, number: u64, part: usize) -> PathBuf {
    data.join(format!("pc-video-{number}-{part}"))
}

fn launch(
    setup: &Setup,
    part: &Part,
    slot: usize,
    id: u64,
    events: &Sender<Event>,
    wake: &Arc<dyn Fn() + Send + Sync>,
) -> Started {
    let data = &setup.data;
    let (clock, _) = RunTimeline::open(std::slice::from_ref(&part.file))?;
    let dir = run_folder(data, slot);
    let file = (part.place()?, pc::game_path(part.moments.place().as_ref())?);
    let timeline = clock.for_game(&[file], part.unfit(), None).map_err(|e| format!("Couldn't make the recording's timeline: {e}"))?;
    let display = pc::Display { windowed: true, obs_capture: false, mangosplit: false, vsync: false, ..setup.display };
    pc::launch_unseen(
        &setup.install,
        &dir,
        &part.saves,
        &pc::prefix(data),
        &dir.with_extension("log"),
        display,
        &part.plan(pc::Shown::Unseen(timeline.place().into())),
        id,
        events.clone(),
        wake.clone(),
    )
    .map(|game| Unseen { game, _timeline: timeline })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long recording is shared between the games that run at once. Short ones keep a game each.
    #[test]
    fn a_long_recording_is_filmed_by_several_games() {
        let whole = |recording| Piece { recording, frames: None, stored: false };
        let part = |recording, first, end| Piece { recording, frames: Some((first, end)), stored: false };
        let starts = |lengths: &[u32]| lengths.iter().scan(0, |at, frames| Some(std::mem::replace(at, *at + frames))).collect::<Vec<_>>();
        let with = |stored: &[bool], lengths: &[u32], games, range| pieces(&spans(&starts(lengths), lengths.iter().sum(), range), stored, games);
        let of = |lengths: &[u32], games, range| with(&vec![false; lengths.len()], lengths, games, range);
        let pieces = |lengths: &[u32], games| of(lengths, games, None);
        // An hour in one recording: three games, which together play every frame once. The later ones have
        // less of it, as they play up to it first: with that each has as much to do as the others.
        assert_eq!(pieces(&[216_000], 3), [part(0, 1, 79_706), part(0, 79_706, 151_440), part(0, 151_440, 216_001)]);
        let eight = pieces(&[216_000], 8);
        let work = |piece: &Piece| piece.frames.map(|(first, end)| end - first + first / SEEK_SPEED).unwrap();
        assert_eq!((eight.len(), eight[0].frames.unwrap().0, eight[7].frames.unwrap().1), (8, 1, 216_001));
        assert!(eight.windows(2).all(|two| two[0].frames.unwrap().1 == two[1].frames.unwrap().0));
        assert!(eight.iter().all(|piece| work(piece).abs_diff(37_926) <= 1), "{eight:?}");
        // Three recordings of a run have a game each as it is.
        assert_eq!(pieces(&[70_000, 80_000, 66_000], 3), [whole(0), whole(1), whole(2)]);
        // Logos before a reset, then the run.
        assert_eq!(pieces(&[500, 100_000], 2), [whole(0), part(1, 1, 52_633), part(1, 52_633, 100_001)]);
        // Nothing is shared by one game, and nothing short is.
        assert_eq!(pieces(&[216_000], 1), [whole(0)]);
        assert_eq!(pieces(&[7_000], 3), [whole(0)]);
        assert_eq!(pieces(&[7_200], 3), [part(0, 1, 3_601), part(0, 3_601, 7_201)]);
        assert_eq!(pieces(&[0], 3), [whole(0)]);
        // A chapter: only the recordings it is in, and of those only its frames.
        assert_eq!(of(&[500, 100_000, 9_000], 3, Some((601, 4_000))), [part(1, 101, 3_501)]);
        assert_eq!(of(&[500, 100_000, 9_000], 3, Some((100_001, 101_000))), [part(1, 99_501, 100_001), part(2, 1, 501)]);
        assert_eq!(of(&[500, 100_000], 3, Some((1, 500))), [whole(0)]);
        assert_eq!(of(&[0, 500, 0, 9_000], 3, Some((1, 500))), [whole(1)]);
        assert_eq!(of(&[90_000], 3, Some((30_001, 60_000))), [part(0, 30_001, 41_071), part(0, 41_071, 51_034), part(0, 51_034, 60_001)]);
        // With its moments stored each game starts at its piece, so they are equal and can be shorter.
        let stored = |recording, first, end| Piece { stored: true, ..part(recording, first, end) };
        assert_eq!(with(&[true], &[216_000], 3, None), [stored(0, 1, 72_001), stored(0, 72_001, 144_001), stored(0, 144_001, 216_001)]);
        assert_eq!(with(&[true], &[90_000], 3, Some((30_001, 36_000))), [stored(0, 30_001, 32_001), stored(0, 32_001, 34_001), stored(0, 34_001, 36_001)]);
        assert_eq!(with(&[true], &[90_000], 8, Some((30_001, 33_700))), [stored(0, 30_001, 31_851), stored(0, 31_851, 33_701)]);
        assert_eq!(with(&[true], &[90_000], 8, Some((30_001, 33_000))), [stored(0, 30_001, 33_001)]);
        assert_eq!(with(&[false, true], &[3_000, 6_000], 3, None), [whole(0), stored(1, 1, 3_001), stored(1, 3_001, 6_001)]);
    }

    fn part(name: &str) -> Arc<Part> {
        Arc::new(Part {
            path: name.into(),
            file: ForGame::from_bytes(name.into()).unwrap(),
            names: Default::default(),
            mods: Vec::new(),
            trust: Trust::No,
            saves: Default::default(),
            moments: MemoryFile::new(1 << 20).unwrap(),
            memory: 100,
            begun: AtomicBool::new(false),
        })
    }

    fn running(id: u64, job: &Job) -> Running {
        job.0.begun.store(true, Ordering::Relaxed);
        let (ended, unfit) = (String::new(), Vec::new());
        Running { id, job: job.clone(), slot: id as usize, game: None, stopping: false, ended, corrected: false, unfit }
    }

    /// Only the run that is open is played unseen, each part of it once, and nothing is left of it after that.
    #[test]
    fn what_is_kept_goes_with_the_run() {
        let data = tempfile::tempdir().unwrap();
        let [a, b, c, other] = ["a", "b", "c", "other"].map(|name| Job(part(name)));
        let mut preparer = Preparer { running: vec![running(1, &other), running(2, &b)], ..Default::default() };
        preparer.now(vec![a.clone(), b.clone(), c.clone()]);
        let waiting = |preparer: &Preparer| preparer.waiting.iter().map(|job| job.0.path.clone()).collect::<Vec<_>>();
        assert_eq!(waiting(&preparer), [Path::new("a"), Path::new("c")]);
        assert_eq!(preparer.running.iter().map(|r| r.stopping).collect::<Vec<_>>(), [true, false]);
        // It was stopped, so nothing is known about it.
        preparer.exited(1, data.path());
        assert!(preparer.exact.is_empty());
        assert_eq!(preparer.status(2, "mismatch", String::new()), Some("b".into()));
        preparer.status(2, "ended", "Verified".into());
        preparer.exited(2, data.path());
        assert_eq!(preparer.exact.get(Path::new("b")), Some(&true));
        // The viewer goes on in another game, which has all of what was kept.
        preparer.now(vec![c.clone(), b.clone(), a.clone()]);
        assert_eq!(waiting(&preparer), [Path::new("c"), Path::new("a")]);
        preparer.stop();
        assert!(!preparer.busy() && !preparer.has_room());
        let memory = Arc::downgrade(&a.0);
        drop(a);
        assert!(memory.upgrade().is_none());
    }

    #[test]
    fn moments_leave_memory_for_everything_else() {
        assert_eq!([0, 1, 2, 4, 8, 64].map(|gb| memory_for_moments(gb << 30)), [0, 0, 324, 1348, 2048, 2048]);
    }
}
