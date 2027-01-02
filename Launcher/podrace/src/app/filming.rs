//! Saving a run as a video.

use crate::*;

/// A run being saved as a video (video.rs).
pub(crate) struct Filming {
    /// Its row on the Replays page.
    pub(crate) key: attempts::RunKey,
    pub(crate) wish: video::Wish,
    /// How many pictures a second it has, and how long it will be, in seconds.
    pub(crate) rate: f64,
    pub(crate) seconds: f64,
    pub(crate) began: std::time::Instant,
    /// How many frames a GameCube run has, and how many emulators film it at once.
    pub(crate) frames: u32,
    pub(crate) parts: usize,
    /// The first and the last of the run's frames that the video has, if not all.
    pub(crate) range: Option<(u32, u32)>,
    /// How to play the run, until the games start.
    pub(crate) plan: Option<FilmPlan>,
    /// The chapters of a GameCube run, until the emulators start.
    pub(crate) recorded: Option<video_chapters::Recorded>,
    /// Where its chapters begin.
    pub(crate) chapters: Vec<video_chapters::Mark>,
    /// The video, and the games that play the run for it, once the encoder is chosen. Dropping them stops it.
    pub(crate) made: Option<(video::Job, FilmGames)>,
}

/// How far a video is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VideoStage {
    /// No game has shown a picture yet.
    Starting,
    /// How much of it is made, from 0 to 1, and how many times as fast as the run was played.
    Playing { fraction: f32, speed: f32, remaining: Option<f64>, encoder: &'static str },
    Joining,
}

pub(crate) enum FilmPlan {
    Gc(game::ReplayPlan),
    /// A combined GameCube run: each of its recordings with how many frames it has, and the folder they were
    /// taken out to.
    GcRun(Vec<(game::ReplayPlan, u32)>, tempfile::TempDir),
    Pc(pc_watch::Setup),
}

pub(crate) enum FilmGames {
    /// Kept only to be dropped, which stops them.
    Gc(#[allow(dead_code)] game::Filming),
    GcRun(GcRunFilm),
    Pc(PcFilm),
}

/// The emulators that play a combined GameCube run for a video: one for each of its recordings, a few at a time.
pub(crate) struct GcRunFilm {
    pub(crate) plans: Vec<(game::ReplayPlan, u32)>,
    pub(crate) games: video::Games,
    /// Where each recording's emulator sends to.
    pub(crate) to: Vec<String>,
    pub(crate) height: u32,
    /// The video's number.
    pub(crate) number: u64,
    pub(crate) most: usize,
    pub(crate) waiting: std::collections::VecDeque<usize>,
    /// The recordings whose emulators run. Dropping one stops it.
    pub(crate) running: Vec<(usize, game::Filming)>,
    pub(crate) _files: tempfile::TempDir,
}

/// The PC games that play a run for a video: one for each of its recordings, or several for a long one, a
/// few at a time.
pub(crate) struct PcFilm {
    pub(crate) run: Arc<pc_watch::Run>,
    pub(crate) setup: pc_watch::Setup,
    pub(crate) games: video::Games,
    /// What each game plays.
    pub(crate) pieces: Vec<pc_watch::Piece>,
    /// Where each game sends to, and the size of its pictures.
    pub(crate) to: Vec<String>,
    pub(crate) size: (u16, u16),
    /// The video's number.
    pub(crate) number: u64,
    /// The most games at once that the computer and the encoder have room for.
    pub(crate) most: usize,
    pub(crate) waiting: std::collections::VecDeque<usize>,
    /// The pieces whose games run, each with its game once that has started.
    pub(crate) running: Vec<(usize, Option<pc::ReplayGame>)>,
    /// How each piece ended, in its game's words.
    pub(crate) said: std::collections::HashMap<usize, String>,
}

impl Drop for PcFilm {
    fn drop(&mut self) {
        for (_, game) in &self.running {
            if let Some(game) = game {
                game.stop("stopped");
            }
        }
    }
}

/// What of a run its video is to have.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum VideoPart {
    #[default]
    All,
    /// One row of its splits.
    Chapter(usize),
    /// From one time to another, as they are typed.
    Times(String, String),
}

/// How many frames a GameCube recording has, when it went into each level, and its clock. A video is as good without
/// its chapters, so one that can't be read has none.
fn recorded_levels(path: &std::path::Path, frames: u32) -> (u32, Vec<(u32, i32)>, clock::Clock) {
    let (rooms, clock) = replays::timed_rooms(path).unwrap_or_default();
    (frames, rooms.iter().map(|room| (room.start_frame, room.level)).collect(), clock)
}

/// A video for a drive that may not have room for it. The player says whether to save it there.
pub(crate) struct TightVideo {
    /// Its run's row on the Replays page.
    pub(crate) key: attempts::RunKey,
    /// What the drive has free, and what it needs until it's done, in bytes.
    pub(crate) free: u64,
    pub(crate) needs: u64,
    pub(crate) save: Box<dyn FnOnce(&mut App)>,
}

/// A video that was saved.
pub(crate) struct SavedVideo {
    /// Its run's row on the Replays page.
    pub(crate) key: attempts::RunKey,
    pub(crate) out: std::path::PathBuf,
    /// How long the video is and how long it took, in seconds.
    pub(crate) seconds: f64,
    pub(crate) took: f64,
    /// Its chapters for YouTube, if it has enough of them, and whether they were copied.
    pub(crate) chapters: Option<String>,
    pub(crate) copied: bool,
}

impl App {
    /// Whether a video can start now, and why not if so.
    pub(crate) fn video_blocked(&mut self) -> Option<&'static str> {
        if self.video.is_some() {
            Some("Another video is still being saved.")
        } else if self.in_game() || self.lobby.is_some() {
            Some("Close the game first to save a video.")
        } else {
            None
        }
    }

    /// How wide and tall a video's pictures are: as wide as the player has the game, which on PC without a choice is
    /// as wide as their screen.
    pub(crate) fn video_size(&self, pc: bool) -> (u32, u32) {
        let wide = match self.settings.pc_resolution {
            _ if !pc => self.settings.aspect == 1,
            Some((across, down)) => u32::from(across) * 3 > u32::from(down) * 4,
            None => true,
        };
        let height = u32::from(self.settings.video_height);
        (video::width(height, wide), height)
    }

    /// About how large a video of this many seconds gets, in bytes.
    pub(crate) fn video_bytes(&self, pc: bool, seconds: f64) -> u64 {
        let (width, height) = self.video_size(pc);
        (video::bytes_a_second(pc, width, height) * seconds) as u64
    }

    /// Saves a video of this many seconds with `save`, or asks first if its drive may not have room for it.
    pub(crate) fn save_if_it_fits(
        &mut self,
        key: attempts::RunKey,
        (pc, seconds): (bool, f64),
        out: std::path::PathBuf,
        save: impl FnOnce(&mut App, std::path::PathBuf) + 'static,
    ) {
        let needs = video::NEEDS * self.video_bytes(pc, seconds);
        let free = out.parent().and_then(sd_cards::space).map(|(_, free)| free);
        self.video_tight = None;
        match free {
            Some(free) if free < needs => {
                self.video_tight = Some(TightVideo { key, free, needs, save: Box::new(move |app| save(app, out)) });
            }
            _ => save(self, out),
        }
    }

    /// Finds the encoder that works here and whatever else `ready` has to find, off this thread: it encodes
    /// a few pictures with each encoder until one works. The games start once that is known.
    pub(crate) fn begin_video(
        &mut self,
        filming: Filming,
        ready: impl FnOnce() -> Result<Option<pc_watch::Video>, String> + Send + 'static,
    ) {
        #[cfg(test)]
        let filming = {
            // The real-export test can request different worker limits before probing the encoder.
            let mut filming = filming;
            if let Ok(value) = std::env::var("PODRACE_TEST_VIDEO_PARTS") {
                filming.parts = value.parse::<usize>().unwrap().clamp(1, video::MOST_AT_ONCE);
            }
            filming
        };
        self.video_number += 1;
        let (events, wake, number, wanted) = (self.events_tx.clone(), self.wake.clone(), self.video_number, filming.wish.clone());
        let parts = filming.parts;
        std::thread::spawn(move || {
            let found = video::find_ffmpeg()
                .ok_or_else(|| video::NO_FFMPEG.to_owned())
                .and_then(|ffmpeg| {
                    let run = ready()?;
                    let jobs = run.as_ref().map_or(parts, |pc| pc.run.pieces(parts, pc.range).len());
                    if jobs == 0 {
                        return Err("That part isn't in the run.".into());
                    }
                    let encoder = video::choose_encoder(&ffmpeg, &wanted)?;
                    let maker = if run.is_some() { video::Maker::Pc } else { video::Maker::GameCube };
                    let at_once = video::at_once(&ffmpeg, &encoder, &wanted, maker, jobs.min(parts));
                    Ok((encoder.for_games(at_once, &wanted, maker), at_once, ffmpeg, run))
                });
            let _ = events.send(Event::VideoReady(number, found));
            wake();
        });
        self.video = Some(filming);
    }

    /// Saves a GameCube run, or one attempt in its recording, as a video file. `range`: the first and the last
    /// of the recording's frames that it has, if not all.
    pub(crate) fn save_video(
        &mut self,
        key: attempts::RunKey,
        attempt: Option<attempts::Attempt>,
        range: Option<(u32, u32)>,
        out: std::path::PathBuf,
    ) {
        self.error = None;
        self.confirm_video = None;
        self.video_saved = None;
        if let Some(why) = self.video_blocked() {
            self.error = Some(why.into());
            return;
        }
        let Some(replay) = replays::load(&key.path) else {
            self.error = Some("Couldn't open that GameCube replay file.".into());
            return;
        };
        let all = attempt.as_ref().map_or((0, replay.frames.saturating_sub(1)), |a| (a.start, a.end.saturating_sub(1)));
        let range = range.map(|(first, last)| (first.max(all.0), last.min(all.1)));
        let (first, last) = range.unwrap_or(all);
        if first > last {
            self.error = Some("That part isn't in the run.".into());
            return;
        }
        let frames = last - first + 1;
        let plan = match self.replay_plan(&replay, attempt, 0, false) {
            Ok((plan, note)) => {
                self.notice = note;
                plan
            }
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        let (width, height) = self.video_size(false);
        let wish = video::Wish { out, width, height };
        // A GameCube shows 59.94 pictures a second.
        let rate = 60.0 / 1.001;
        let recorded = video_chapters::Recorded::new(vec![recorded_levels(&key.path, replay.frames)], first, last);
        let filming = Filming {
            key,
            wish,
            rate,
            seconds: f64::from(frames) / rate,
            began: std::time::Instant::now(),
            frames,
            parts: game::video_parts(frames),
            range,
            plan: Some(FilmPlan::Gc(plan)),
            recorded: Some(recorded),
            chapters: Vec::new(),
            made: None,
        };
        self.begin_video(filming, || Ok(None));
    }

    /// Saves a combined GameCube run as a video file: its recordings, one after the other, with nothing between.
    pub(crate) fn save_gc_run_video(&mut self, run: std::path::PathBuf, out: std::path::PathBuf) {
        self.error = None;
        self.confirm_video = None;
        self.video_saved = None;
        if let Some(why) = self.video_blocked() {
            self.error = Some(why.into());
            return;
        }
        let (files, paths) = match combined_runs::extract_for_playback(&run) {
            Ok((_, files, paths)) => (files, paths),
            Err(e) => {
                self.error = Some(format!("Couldn't open combined run: {e}"));
                return;
            }
        };
        let (mut plans, mut recorded) = (Vec::new(), Vec::new());
        for path in &paths {
            let Some(replay) = replays::load(path) else {
                self.error = Some("Couldn't open a recording of that run.".into());
                return;
            };
            match self.replay_plan(&replay, None, 0, false) {
                Ok((plan, note)) => {
                    self.notice = note;
                    plans.push((plan, replay.frames));
                    recorded.push(recorded_levels(path, replay.frames));
                }
                Err(why) => {
                    self.error = Some(why);
                    return;
                }
            }
        }
        let frames: u32 = plans.iter().map(|(_, frames)| frames).sum();
        let (width, height) = self.video_size(false);
        let wish = video::Wish { out, width, height };
        let rate = 60.0 / 1.001;
        let filming = Filming {
            key: run.into(),
            wish,
            rate,
            seconds: f64::from(frames) / rate,
            began: std::time::Instant::now(),
            frames,
            parts: video::games_here(video::Maker::GameCube).min(plans.len()),
            range: None,
            plan: Some(FilmPlan::GcRun(plans, files)),
            recorded: Some(video_chapters::Recorded::new(recorded, 0, frames.saturating_sub(1))),
            chapters: Vec::new(),
            made: None,
        };
        self.begin_video(filming, || Ok(None));
    }

    /// Saves a PC run as a video file: its recordings, one after the other.
    pub(crate) fn save_pc_video(
        &mut self,
        key: attempts::RunKey,
        source: pc_watch::Source,
        clip: pc_replays::Clip,
        out: std::path::PathBuf,
    ) {
        self.error = None;
        self.confirm_video = None;
        self.video_saved = None;
        if let Some(why) = self.video_blocked() {
            self.error = Some(why.into());
            return;
        }
        self.load_mods(RoomMode::Pc);
        let setup = match self.pc_setup() {
            Some(Ok(setup)) => setup,
            Some(Err(why)) => {
                self.error = Some(why);
                return;
            }
            None => {
                self.error = Some("Choose your PC game folder on Play first.".into());
                return;
            }
        };
        let log = self.dirs.data.join("pc-video.log");
        if let Some(why) = pc::launch_blocker(&pc::prefix(&self.dirs.data), &setup.install, &log) {
            self.error = Some(why);
            return;
        }
        let (width, height) = self.video_size(true);
        let wish = video::Wish { out, width, height };
        let filming = Filming {
            key,
            wish,
            rate: 60.0,
            // Until the recordings have been read.
            seconds: 0.0,
            began: std::time::Instant::now(),
            frames: 0,
            parts: video::games_here(video::Maker::Pc),
            range: None,
            plan: Some(FilmPlan::Pc(setup.clone())),
            recorded: None,
            chapters: Vec::new(),
            made: None,
        };
        self.begin_video(filming, move || pc_watch::Run::open_for_video(&setup, &source, clip).map(Some));
    }

    /// Starts the video's games, now that there is an encoder for their pictures. `at_once`: how many videos
    /// it makes at the same time.
    pub(crate) fn film(&mut self, encoder: video::Encoder, at_once: usize, ffmpeg: std::path::PathBuf, run: Option<pc_watch::Video>) {
        let Some(filming) = self.video.as_mut() else { return };
        let by = if encoder.hardware { "the graphics card" } else { "the processor" };
        self.log.push(format!("Video: {} by {}, encoded by {by} ({}).", filming.wish.width, filming.wish.height, encoder.name));
        let parts = filming.parts.min(at_once);
        let wake = self.wake.clone();
        let (wish, number) = (filming.wish.clone(), self.video_number);
        if let Some(recorded) = filming.recorded.take() {
            let parts = match &filming.plan {
                Some(FilmPlan::GcRun(..)) => recorded.apart(),
                _ => game::split(recorded.range.0, recorded.range.1, parts),
            };
            filming.chapters = recorded.in_parts(&parts);
        }
        let started = match (filming.plan.take(), run) {
            (Some(FilmPlan::Gc(plan)), _) => video::Job::start(&self.dirs.data, ffmpeg, encoder, wish, parts, move || wake()).and_then(|job| {
                let games = job.games();
                let to: Vec<String> = (0..parts).map(|part| job.env(part)).collect();
                let said = {
                    let games = games.clone();
                    move |part, gone: Option<String>| match gone {
                        Some(last) => games.closed(part, &last),
                        // Still on its way to its part, so it isn't late.
                        None => games.started(part),
                    }
                };
                let (height, frames) = (filming.wish.height, (filming.frames, filming.range));
                let emulators = game::Filming::start(&self.settings, &self.dirs, &plan, height, frames, &to, said)?;
                (0..parts).for_each(|part| games.started(part));
                if parts > 1 {
                    self.log.push(format!("Video: {parts} emulators film it at once."));
                }
                Ok((job, FilmGames::Gc(emulators)))
            }),
            (Some(FilmPlan::GcRun(plans, files)), _) => {
                video::Job::start_apart(&self.dirs.data, ffmpeg, encoder, wish, plans.len(), move || wake()).map(|job| {
                    let film = GcRunFilm {
                        to: (0..plans.len()).map(|part| job.env(part)).collect(),
                        waiting: video::work_order(plans.iter().map(|(_, frames)| *frames)),
                        plans,
                        games: job.games(),
                        height: filming.wish.height,
                        number,
                        most: parts,
                        running: Vec::new(),
                        _files: files,
                    };
                    (job, FilmGames::GcRun(film))
                })
            }
            (Some(FilmPlan::Pc(setup)), Some(pc_watch::Video { run, range })) => {
                let pieces = run.pieces(parts, range);
                if pieces.len() > run.recordings() {
                    self.log.push(format!("Video: {} games film it, {parts} at once.", pieces.len()));
                }
                // A part's length isn't known to the millisecond before it is played, and this is only for how far it is.
                filming.seconds = f64::from(run.length_ms(range)) / 1000.0;
                filming.chapters = run.video_chapters(range);
                video::Job::start(&self.dirs.data, ffmpeg, encoder, wish, pieces.len(), move || wake()).map(|job| {
                    let to = (0..pieces.len()).map(|part| job.env(part)).collect();
                    let size = (filming.wish.width as u16, filming.wish.height as u16);
                    let games = PcFilm {
                        waiting: run.work_order(&pieces),
                        run: Arc::from(run),
                        setup,
                        games: job.games(),
                        pieces,
                        to,
                        size,
                        number,
                        most: parts,
                        running: Vec::new(),
                        said: Default::default(),
                    };
                    (job, FilmGames::Pc(games))
                })
            }
            _ => Err("The run couldn't be read.".into()),
        };
        match started {
            Ok(made) => {
                filming.made = Some(made);
                self.film_more();
            }
            Err(why) => self.video_failed(&why),
        }
    }

    /// Starts the emulators that there is room for, each for one recording of a combined GameCube run.
    pub(crate) fn film_more_recordings(&mut self) -> Result<(), String> {
        let Some((_, FilmGames::GcRun(film))) = self.video.as_mut().and_then(|filming| filming.made.as_mut()) else { return Ok(()) };
        while film.running.len() < film.most {
            let Some(part) = film.waiting.pop_front() else { break };
            let (plan, frames) = &film.plans[part];
            let said = {
                let (games, events, wake, number) = (film.games.clone(), self.events_tx.clone(), self.wake.clone(), film.number);
                move |_, gone: Option<String>| match gone {
                    Some(last) => {
                        games.closed(part, &last);
                        let _ = events.send(Event::GcVideoGone(number, part));
                        wake();
                    }
                    None => games.started(part),
                }
            };
            let to = std::slice::from_ref(&film.to[part]);
            let emulator = game::Filming::start(&self.settings, &self.dirs, plan, film.height, (*frames, None), to, said)?;
            film.games.started(part);
            film.running.push((part, emulator));
        }
        Ok(())
    }

    /// Starts the PC games that there is room for, each for one piece of the run.
    pub(crate) fn film_more(&mut self) {
        if let Err(why) = self.film_more_recordings() {
            self.video_failed(&why);
            return;
        }
        let Some((_, FilmGames::Pc(film))) = self.video.as_mut().and_then(|filming| filming.made.as_mut()) else { return };
        while film.running.len() < film.most {
            let Some(part) = film.waiting.pop_front() else { return };
            film.running.push((part, None));
            film.games.started(part);
            let (run, setup, to, size, number) = (film.run.clone(), film.setup.clone(), film.to[part].clone(), film.size, film.number);
            let piece = film.pieces[part];
            let (events, wake) = (self.events_tx.clone(), self.wake.clone());
            // Off this thread: it copies the saves, and Wine may have to start.
            std::thread::spawn(move || {
                let started = run.film(&setup, (part, piece), (to, size), number, events.clone(), wake.clone());
                let _ = events.send(Event::PcVideoStarted(number, part, started));
                wake();
            });
        }
    }

    /// The PC games of the video with this number, if it is still being made.
    pub(crate) fn pc_film(&mut self, number: u64) -> Option<&mut PcFilm> {
        match self.video.as_mut()?.made.as_mut()? {
            (_, FilmGames::Pc(film)) if film.number == number => Some(film),
            _ => None,
        }
    }

    pub(crate) fn pc_video_started(&mut self, number: u64, part: usize, started: Result<pc::ReplayGame, String>) {
        match started {
            Ok(game) => match self.pc_film(number).and_then(|film| film.running.iter_mut().find(|(of, _)| *of == part)) {
                Some(running) => running.1 = Some(game),
                // The video was stopped while it started.
                None => game.stop("stopped"),
            },
            Err(why) if self.pc_film(number).is_some() => self.video_failed(&why),
            Err(_) => {}
        }
    }

    pub(crate) fn pc_video_exited(&mut self, number: u64, part: usize, code: Option<i32>) {
        let dir = pc_watch::video_folder(&self.dirs.data, number, part);
        let log = dir.with_extension("log");
        pc_saves::cleanup(&dir);
        let _ = std::fs::remove_dir(&dir);
        let kept = self.dirs.data.join("pc-video.log");
        let Some(film) = self.pc_film(number) else {
            let _ = std::fs::remove_file(&log);
            return;
        };
        film.running.retain(|(of, _)| *of != part);
        let said = film.said.get(&part).cloned();
        film.games.closed(part, said.as_deref().unwrap_or_default());
        if said.is_none() {
            // It closed without getting to the end of its recording. Its log says why.
            let _ = std::fs::rename(&log, &kept);
            self.video_failed(&pc_failure(code, &kept));
            return;
        }
        let _ = std::fs::remove_file(&log);
        self.film_more();
    }

    pub(crate) fn video_failed(&mut self, why: &str) {
        let pc = self.video.take().map(|filming| (matches!(filming.made, Some((_, FilmGames::Pc(_)))), filming.seconds));
        let needs = pc.filter(|(_, seconds)| why == video::FULL && *seconds > 0.0);
        let needs = needs.map(|(pc, seconds)| {
            let needs = replays::format_size(video::NEEDS * self.video_bytes(pc, seconds));
            format!(" This video takes about {needs} until it's done.")
        });
        self.error = Some(format!("Couldn't save the video. {why}{}", needs.unwrap_or_default()));
    }

    /// Notes when the video is finished, or why it couldn't be.
    pub(crate) fn follow_video(&mut self, ctx: &egui::Context) {
        let Some((job, _)) = self.video.as_ref().and_then(|filming| filming.made.as_ref()) else { return };
        match job.state() {
            video::State::Done(summary) => {
                let filming = self.video.take().unwrap();
                let took = filming.began.elapsed().as_secs_f64();
                self.log.push(format!(
                    "Video: {} frames ({:.1} s) in {took:.1} s, {:.1} times as fast as played. Held {}, left out {}. Waited {:.1} s for the game and {:.1} s for the encoder.",
                    summary.frames,
                    summary.seconds,
                    summary.seconds / took.max(0.001),
                    summary.held,
                    summary.left,
                    summary.for_games.as_secs_f64(),
                    summary.for_encoders.as_secs_f64(),
                ));
                self.log.push(format!(
                    "Video: setup {:.2} s, rendering {:.2} s, joining {:.2} s.",
                    (took - summary.took.as_secs_f64()).max(0.0),
                    summary.took.saturating_sub(summary.joining).as_secs_f64(),
                    summary.joining.as_secs_f64(),
                ));
                self.video_saved = Some(SavedVideo {
                    key: filming.key,
                    out: summary.out,
                    seconds: summary.seconds,
                    took,
                    chapters: video_chapters::text(&filming.chapters, &summary.starts, summary.seconds),
                    copied: false,
                });
            }
            video::State::Failed(why) => self.video_failed(&why),
            // The card says how far it is.
            video::State::Playing(_) | video::State::Joining => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
        }
    }

    /// How far the video of this run is, if one is being made.
    pub(crate) fn video_progress(&self, key: &attempts::RunKey) -> Option<VideoStage> {
        let filming = self.video.as_ref().filter(|filming| filming.key == *key)?;
        let Some((job, _)) = &filming.made else { return Some(VideoStage::Starting) };
        match job.state() {
            video::State::Joining | video::State::Done(_) => Some(VideoStage::Joining),
            video::State::Playing(frames) if frames > 0 => {
                let seconds = frames as f64 / filming.rate;
                let elapsed = filming.began.elapsed().as_secs_f64().max(0.001);
                let speed = seconds / elapsed;
                // The game frame count excludes black frames added in the join. Only the job knows when rendering ends.
                let left = (filming.seconds - seconds) / speed;
                Some(VideoStage::Playing {
                    fraction: (seconds / filming.seconds.max(0.001)).min(0.99) as f32,
                    speed: speed as f32,
                    remaining: (elapsed >= 5.0 && left >= 1.0).then_some(left),
                    encoder: job.encoder_name(),
                })
            }
            _ => Some(VideoStage::Starting),
        }
    }

    pub(crate) fn pc_video_status(&mut self, number: u64, part: usize, status: String, detail: String) {
        let Some(film) = self.pc_film(number) else { return };
        match status.as_str() {
            "ended" => _ = film.said.insert(part, detail),
            // Where Wine may choose its threads' priorities, it has raised them since the game was found.
            #[cfg(target_os = "linux")]
            "playing" => {
                let to = video::env_parts(&film.to[part]).0.to_owned();
                std::thread::spawn(move || crate::background::game_gives_way(pc::EXE_NAME, "PODRACE_VIDEO", &to));
            }
            // The rest would be filmed for nothing: a video shows a run as it was played.
            "mismatch" => {
                let start = film.run.run_frame(film.pieces[part].recording, 0);
                self.video_failed(&video::stopped_matching(&detail, start));
            }
            _ => {}
        }
    }

    pub(crate) fn gc_video_gone(&mut self, number: u64, part: usize) {
        if let Some((_, FilmGames::GcRun(film))) = self.video.as_mut().and_then(|filming| filming.made.as_mut()) {
            if film.number == number {
                film.running.retain(|(of, _)| *of != part);
            }
        }
        self.film_more();
    }
}
