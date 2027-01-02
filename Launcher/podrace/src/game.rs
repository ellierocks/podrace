//! The emulator process for one run (linked, or solo), or one replay: started with the link's
//! settings, its signalling relayed on stdio as "lk" lines (see Source/Core/Core/Rollback/LinkMatch.h and
//! LinkReplay.h).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::checks::{Check, Outcome};
use crate::attempts::Attempt;
use crate::kept;
use crate::memory_file::MemoryFile;
use crate::replays;
use crate::settings::Settings;
use crate::Event;

pub struct LinkPlan {
    /// The launcher's run generation; this game's events carry it so a late exit from an
    /// earlier run can't end a newer one.
    pub generation: u64,
    pub seat: u8,
    pub me: String,
    pub peer: String,
    pub run: String,
    pub delay: u8,
    /// Shared co-op rollback toggles for this run (host-controlled when synced).
    pub pause_rollback_on_dropout: bool,
    pub dual_core: bool,
    pub fast_loads: bool,
    /// The Gecko codes both players agreed on (codes.rs), if any are on.
    pub codes: Option<PathBuf>,
    /// The list of the mods that both players run (gc_mods.rs), if any are on.
    pub mods: Option<PathBuf>,
    /// The replay file to save the run in (replays.rs), with "Save replays" on.
    pub record: Option<PathBuf>,
    pub card: crate::gc_saves::Files,
}

/// A saved full-run replay to play back (replays.rs).
#[derive(Clone)]
pub struct ReplayPlan {
    pub path: PathBuf,
    pub seat_names: [String; 2],
    pub dual_core: bool,
    pub fast_loads: bool,
    /// The list of the mods it was recorded with (gc_mods.rs), if any were on.
    pub mods: Option<PathBuf>,
    /// The one attempt to play, of a console recording with several.
    pub attempt: Option<Attempt>,
    /// Optional starting frame of the recording (ORCA_LINK_REPLAY_FROM).
    pub from_frame: u32,
    /// Whether the window stays open on the last frame. Not when another part of the run follows.
    pub hold: bool,
    /// Someone else's run, which is still going: the file grows until its end.
    pub live: bool,
    /// What is found by playing it may be added to the file (kept.rs). Not to one on a card, or in a combined run.
    pub keep: bool,
    /// The states that the run was recorded with, if that was just now.
    pub recorded_with: Option<Arc<MemoryFile>>,
    /// The recording, if it is one in a combined run. Then `path` is only its name there.
    pub part: Option<Arc<Vec<u8>>>,
}

impl ReplayPlan {
    fn files(&self, settings: &Settings) -> std::io::Result<replays::PlaybackFiles> {
        match &self.part {
            Some(bytes) => replays::PlaybackFiles::of_part(bytes),
            None => replays::PlaybackFiles::open(&self.path, self.attempt.as_ref(), &kept::key(&settings.recordings_key)),
        }
    }
}

/// Where the emulators of one replay share its states, in memory: `ReplayPlaces` in ReplayCache.h.
struct States {
    /// The first emulator's, its helpers', and those to start from.
    stores: Vec<Arc<MemoryFile>>,
    numbers: MemoryFile,
    /// Where the ones for the recording itself go.
    made: MemoryFile,
}

impl States {
    fn new(recorded_with: Option<Arc<MemoryFile>>) -> std::io::Result<Arc<Self>> {
        let mut stores = (0..=HELPERS).map(|_| MemoryFile::new(STATES_MOST).map(Arc::new)).collect::<Result<Vec<_>, _>>()?;
        stores.push(recorded_with.map_or_else(|| MemoryFile::new(STATES_MOST).map(Arc::new), Ok)?);
        // SharedNumbers::kBytes.
        let (numbers, made) = (MemoryFile::new(64 << 10)?, MemoryFile::new(STATES_MOST)?);
        Ok(Arc::new(Self { stores, numbers, made }))
    }

    fn env(&self, command: &mut Command) {
        let places: Vec<String> = self.stores.iter().map(|s| s.place()).chain([self.numbers.place()]).collect();
        command.env("ORCA_LINK_REPLAY_STATES", places.join("|"));
    }
}

/// None of them gets larger than this (kSharedBudget and kRecordingBudget in ReplayCache.h).
const STATES_MOST: u64 = 512 << 20;

/// The most characters of a name the game shows, as the room servers cut them.
const NAME_CHARS: usize = 24;

/// A name as the rooms carry it: trimmed and cut to `NAME_CHARS` characters. This player's own
/// name never passes through a room, so it is cut here the same way.
fn room_name(name: &str) -> String {
    name.trim()
        .chars()
        .take(NAME_CHARS)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// The two seats' names, port 1 first, from this player's seat and name and their partner's.
pub fn seat_names(seat: u8, me: &str, partner: &str) -> [String; 2] {
    let (me, partner) = (room_name(me), room_name(partner));
    if seat == 1 {
        [partner, me]
    } else {
        [me, partner]
    }
}

pub enum Launch<'a> {
    Link(&'a LinkPlan),
    /// One player (or two on one adapter) with no link: these Gecko codes and mods, the replay file
    /// to record the run in, and whether to skip emulated disc timing.
    Solo {
        codes: Option<&'a Path>,
        mods: Option<&'a Path>,
        record: Option<&'a Path>,
        fast_loads: bool,
        card: &'a crate::gc_saves::Files,
    },
    Replay(&'a ReplayPlan),
}

/// Which game an event comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A room run, tagged with its run generation.
    Link(u64),
    Solo,
    Replay,
    /// Someone else's run, watched live.
    Live,
}

/// How the detail of a game that couldn't run its mods begins. What follows is why.
pub const MODS_FAILED: &str = "the emulator couldn't start the mods. ";

pub struct Game {
    child: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    pub log: PathBuf,
    /// Where it keeps states of a run while it records that (SoloRun.cpp).
    pub states: Option<Arc<MemoryFile>>,
}

/// Plays a replay ahead of the window that is watched, unseen and silent, and stores its states in
/// that window's reach, so jumps are quick on a first viewing too (LinkReplay.h).
struct PlayAhead {
    command: Command,
    /// More of the same, for a run that can be split. The first says how many it wants.
    helpers: Vec<Command>,
    _users: Vec<EmulatorFolder>,
    /// All that run. None once they were stopped, so none starts after that.
    children: Arc<Mutex<Option<Vec<Child>>>>,
    /// The part of the recording that it plays.
    part: Option<(u32, u32)>,
    skipped: u32,
    /// Told what it has seen, once it has played all of it, or why it couldn't.
    done: Option<Done>,
    states: Arc<States>,
    /// Where to add what it finds, and for which boot of the console. The recording may have states already, which
    /// are only made again if they are no longer right.
    keep: Option<(PathBuf, kept::Key, u32)>,
    had_states: bool,
    progress: Option<Box<dyn Fn(f32) + Send>>,
}

/// The most processes that help play a replay ahead, and while it is watched. The emulator takes fewer on
/// a computer with little memory or few cores.
const HELPERS: usize = 3;
const HELPERS_WATCHING: usize = 2;

type Done = Box<dyn FnOnce(Result<Check, String>) + Send>;

impl PlayAhead {
    fn new(
        emulator: &Path,
        settings: &Settings,
        states: &Arc<States>,
        disc: &Path,
        plan: &ReplayPlan,
        files: &replays::PlaybackFiles,
        user: &Path,
        helpers: usize,
        done: impl FnOnce(Result<Check, String>) + Send + 'static,
        env: impl Fn(&mut Command),
    ) -> Option<PlayAhead> {
        let settings = Settings {
            backend: "Null".into(),
            ..settings.clone()
        };
        let keep = plan.keep.then(|| (plan.path.clone(), kept::key(&settings.recordings_key), files.skipped));
        let users: Vec<_> = (0..=helpers).map(|_| EmulatorFolder::new().ok()).collect::<Option<_>>()?;
        let mut commands = users.iter().enumerate().map(|(i, folder)| {
            let mut command = emulator_command(emulator, &settings, folder.path(), false);
            EmulatorFolder::lend_disc_index(&mut command, user);
            command
                .args(["-p", "headless", "-C", "Dolphin.DSP.Backend=No Audio Output"])
                .args(["-C", "Dolphin.General.UseDiscordPresence=False", "-e"])
                .arg(disc)
                // It closes when this pipe does, so it never outlives the launcher.
                .stdin(Stdio::piped())
                .stdout(if i == 0 { Stdio::piped() } else { Stdio::null() })
                .stderr(Stdio::null());
            env(&mut command);
            command
                .env("ORCA_LINK_REPLAY_PREPARE", "1")
                // The adapter stays free for the Controls page and the next game.
                .env("ORCA_NO_LOCAL_INPUT", "1")
                .env_remove("ORCA_LINK_REPLAY_VIEW")
                .env_remove("ORCA_LINK_REPLAY_FOLLOW")
                .env_remove("ORCA_LINK_REPLAY_FROM")
                .env_remove("ORCA_LINK_REPLAY_HELPER")
                .env("ORCA_LINK_REPLAY_HELPERS", helpers.to_string());
            states.env(&mut command);
            if i > 0 {
                command.env("ORCA_LINK_REPLAY_HELPER", i.to_string());
            } else if keep.is_some() {
                command.env("ORCA_LINK_REPLAY_STATES_OUT", states.made.place());
            }
            no_console(&mut command);
            command
        });
        let command = commands.next()?;
        let helpers = commands.collect();
        Some(PlayAhead {
            command,
            helpers,
            _users: users,
            children: Arc::default(),
            part: files.part.map(|(first, last)| (first + files.skipped, last + files.skipped)),
            skipped: files.skipped,
            done: Some(Box::new(done)),
            states: states.clone(),
            keep,
            had_states: files.states,
            progress: None,
        })
    }

    /// Once the watched window plays, so starting this doesn't slow it down. Without it, jumps still
    /// work, only slower.
    fn start(&mut self) {
        let Some(done) = self.done.take() else { return };
        let mut child = match self.command.spawn() {
            Ok(child) => child,
            Err(e) => return done(Err(format!("Couldn't start the emulator: {e}"))),
        };
        let stdout = child.stdout.take().unwrap();
        *self.children.lock().unwrap() = Some(vec![child]);
        let (children, mut helpers) = (self.children.clone(), std::mem::take(&mut self.helpers).into_iter());
        let (skipped, progress) = (self.skipped, self.progress.take());
        let (states, keep, had_states) = (self.states.clone(), self.keep.take(), self.had_states);
        let mut made = false;
        let mut check = Check::of(self.part.or((skipped > 0).then_some((skipped, u32::MAX))));
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Some(line) = line.strip_prefix("lk ").and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok()) else {
                    continue;
                };
                check.add(&line, skipped);
                made |= line.get("recorded_states").and_then(|s| s.as_str()) == Some("made");
                if let Some(wanted) = line.get("helpers").and_then(|n| n.as_u64()) {
                    if let Some(children) = children.lock().unwrap().as_mut() {
                        // Without them it only takes longer.
                        children.extend(helpers.by_ref().take(wanted as usize).filter_map(|mut c| c.spawn().ok()));
                    }
                }
                let text = |name: &str| line.get(name).and_then(|v| v.as_str()).unwrap_or_default();
                match (text("status"), text("detail")) {
                    ("seeking", detail) => {
                        let part: Vec<f32> = detail.split('/').filter_map(|n| n.parse().ok()).collect();
                        if let (Some(progress), &[first, at, last]) = (&progress, &part[..]) {
                            progress((at - first) / (last - first).max(1.0));
                        }
                    }
                    ("ended", detail) => {
                        let whole = detail.starts_with("end of the ") || detail == "already prepared";
                        let differs = check.outcome() != Outcome::Matched;
                        if !whole && !differs {
                            return done(Err(detail.to_owned()));
                        }
                        // With its own states, it only fills in the rest, and nothing new was found.
                        if let Some((path, key, boot)) = keep.filter(|_| made || !had_states) {
                            let states = made.then(|| states.made.read()).transpose();
                            let kept = states.and_then(|made| check.keep(&path, &key, made.as_deref().map(|m| (boot, m))));
                            if let Err(e) = kept {
                                return done(Err(format!("Couldn't add to the recording: {e}")));
                            }
                        }
                        return done(Ok(check));
                    }
                    _ => {}
                }
            }
            done(Err("The emulator closed early.".into()));
        });
    }
}

/// Plays a replay unseen on its own, to find out what is in it (checks.rs). Dropping it stops that.
pub struct Checker {
    _ahead: PlayAhead,
    _files: replays::PlaybackFiles,
}

impl Checker {
    pub fn start(
        settings: &Settings,
        user: &Path,
        plan: &ReplayPlan,
        progress: impl Fn(f32) + Send + 'static,
        done: impl FnOnce(Result<Check, String>) + Send + 'static,
    ) -> Result<Checker, String> {
        let emulator = find_emulator(settings).ok_or("The emulator isn't beside Podrace.")?;
        let disc = settings.disc.as_ref().ok_or("Choose your game disc first.")?;
        let files = plan.files(settings)
            .map_err(|error| format!("Couldn't open the replay: {error}"))?;
        let states = States::new(plan.recorded_with.clone()).map_err(|e| format!("Couldn't get the memory for it: {e}"))?;
        let mut ahead = PlayAhead::new(&emulator, settings, &states, disc, plan, &files, user, HELPERS, done, |command| {
            replay_env(command, plan, &files, &plan.seat_names);
            // All of it is played, whatever is known already.
            command.env_remove("ORCA_LINK_REPLAY_USE_RECORDED");
        })
        .ok_or("Couldn't make a folder for the check.")?;
        ahead.progress = Some(Box::new(progress));
        ahead.start();
        Ok(Checker { _ahead: ahead, _files: files })
    }
}

/// Plays a replay out of sight for a video (video.rs). Each emulator plays one part of it and sends its
/// pictures and sound to the launcher. Dropping this stops them.
pub struct Filming {
    children: Vec<Child>,
    _users: Vec<EmulatorFolder>,
    _files: replays::PlaybackFiles,
    _states: Arc<States>,
}

/// How many times a console's 480 lines the game is drawn at for a video this tall, so that it is never
/// drawn smaller than it is shown.
pub fn video_scale(height: u32) -> u8 {
    height.div_ceil(480).clamp(1, 8) as u8
}

/// What draws a video's pictures. OpenGL needs a window on some systems, and nothing is shown here.
fn video_backend(chosen: &str) -> &str {
    if chosen == "OGL" { "Vulkan" } else { chosen }
}

/// How many emulators film a run of this many frames at once, each a part of it.
pub fn video_parts(frames: u32) -> usize {
    // Each takes a moment to start.
    const WORTH: u32 = 30 * 60;
    crate::video::games_here(crate::video::Maker::GameCube).min((frames / WORTH).max(1) as usize)
}

/// The frames that each of `parts` emulators plays of the `first` to `last` of a recording, both included.
pub fn split(first: u32, last: u32, parts: usize) -> Vec<(u32, u32)> {
    let (frames, parts) = (u64::from(last - first) + 1, parts as u64);
    let at = |part: u64| first + (frames * part / parts) as u32;
    (0..parts).map(|part| (at(part), at(part + 1) - 1)).collect()
}

impl Filming {
    /// `frames`: how many the run has. `range`: the first and the last of them that the video has, if not all.
    /// `to`: where each emulator sends to (`video::Job::env`). They share the run between them, in that order. One that doesn't start with the run first plays up to its part
    /// unseen, from the nearest state that the recording has, which takes
    /// a moment or a while. `said` is told as long as that lasts, with None, and when an emulator has gone,
    /// with what it said last.
    pub fn start(
        settings: &Settings,
        dirs: &crate::settings::Dirs,
        plan: &ReplayPlan,
        height: u32,
        (frames, range): (u32, Option<(u32, u32)>),
        to: &[String],
        said: impl Fn(usize, Option<String>) + Send + Clone + 'static,
    ) -> Result<Filming, String> {
        let emulator = find_emulator(settings).ok_or("The emulator isn't beside Podrace.")?;
        let disc = settings.disc.as_ref().ok_or("Choose your game disc first.")?;
        let files = plan.files(settings)
            .map_err(|error| format!("Couldn't open the replay: {error}"))?;
        let states = States::new(plan.recorded_with.clone()).map_err(|e| format!("Couldn't get the memory for it: {e}"))?;
        // Every picture has to be right, so nothing is drawn before its shader is ready.
        let settings = Settings {
            resolution: video_scale(height),
            // The player's choice may draw to a window only.
            backend: video_backend(&settings.backend).into(),
            shader_mode: "sync".into(),
            osd: false,
            ..settings.clone()
        };
        let mut filming = Filming {
            children: Vec::new(),
            _users: Vec::new(),
            _files: files,
            _states: states.clone(),
        };
        // The run may be one attempt in a longer recording, and the video one chapter of it.
        let skipped = filming._files.skipped;
        let range = range.map(|(first, last)| (first.saturating_sub(skipped), last.saturating_sub(skipped)));
        let part = range.or(filming._files.part);
        let whole = part.is_none();
        let (first, last) = part.unwrap_or((0, frames.saturating_sub(1)));
        let parts = split(first, last.max(first), to.len().max(1));
        for (index, (to, &(first, last))) in to.iter().zip(&parts).enumerate() {
            let own = EmulatorFolder::new().map_err(|e| format!("Couldn't make a folder for the video: {e}"))?;
            // Without them it only starts more slowly.
            let _ = crate::shader_prep::lend(&dirs.user, own.path());
            crate::shaders::merge(&dirs.data, own.path());
            let mut command = emulator_command(&emulator, &settings, own.path(), false);
            EmulatorFolder::lend_disc_index(&mut command, &dirs.user);
            command
                .args(["-p", "headless", "-C", "Dolphin.DSP.Backend=No Audio Output"])
                .args(["-C", "Dolphin.General.UseDiscordPresence=False", "-e"])
                .arg(disc)
                // It closes when this pipe does, so it never outlives the launcher.
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            replay_env(&mut command, plan, &filming._files, &plan.seat_names);
            let (to, ring) = crate::video::env_parts(to);
            command.env("PODRACE_VIDEO", to).env_remove("PODRACE_VIDEO_RING");
            // The adapter stays free for the Controls page and the next game.
            command.env("ORCA_NO_LOCAL_INPUT", "1");
            if let Some(ring) = ring {
                command.env("PODRACE_VIDEO_RING", ring);
            }
            states.env(&mut command);
            command
                .env_remove("ORCA_LINK_REPLAY_FOLLOW")
                .env_remove("ORCA_LINK_REPLAY_VIEW")
                .env_remove("ORCA_LINK_REPLAY_PREPARE")
                .env_remove("ORCA_LINK_REPLAY_FROM");
            if first > 0 {
                command.env("ORCA_LINK_REPLAY_FROM", first.to_string());
            }
            if !whole || index + 1 < parts.len() {
                command.env("ORCA_LINK_REPLAY_TO", last.to_string());
            }
            crate::background::gives_way(&mut command);
            let mut child = command.spawn().map_err(|e| format!("Couldn't start the emulator {}: {e}", emulator.display()))?;
            let stdout = child.stdout.take().unwrap();
            filming.children.push(child);
            filming._users.push(own);
            let said = said.clone();
            std::thread::spawn(move || {
                let mut last = String::new();
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let status = line.strip_prefix("lk ").and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok());
                    let text = |name: &str| status.as_ref().and_then(|s| s.get(name)?.as_str()).unwrap_or_default();
                    match text("status") {
                        "ended" => last = text("detail").to_owned(),
                        "seeking" => said(index, None),
                        _ => {}
                    }
                }
                said(index, Some(last));
            });
        }
        Ok(filming)
    }
}

impl Drop for Filming {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
        }
        for child in &mut self.children {
            let _ = child.wait();
        }
    }
}

impl Drop for PlayAhead {
    fn drop(&mut self) {
        let mut children = self.children.lock().unwrap().take().unwrap_or_default();
        for child in &mut children {
            let _ = child.kill();
        }
        for child in &mut children {
            let _ = child.wait();
        }
    }
}

fn no_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// A folder for the settings of an emulator that nobody sees, some 30 KB. It has nothing of the recording.
struct EmulatorFolder {
    /// Held for as long as it is used. The system lets go of it if Podrace is killed.
    _used: std::fs::File,
    folder: tempfile::TempDir,
}

const EMULATOR_FOLDER: &str = "podrace-emulator-";
const EMULATOR_FOLDER_USED: &str = "used";

impl EmulatorFolder {
    fn new() -> std::io::Result<Self> {
        let folder = tempfile::Builder::new().prefix(EMULATOR_FOLDER).tempdir()?;
        let used = std::fs::File::create(folder.path().join(EMULATOR_FOLDER_USED))?;
        used.try_lock()?;
        Ok(Self { _used: used, folder })
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    /// Has the emulator use the list of what is on the disc that there is one of for all of them, in `user`.
    fn lend_disc_index(command: &mut Command, user: &Path) {
        command.env("ORCA_DISC_INDEX", user.join("Cache/PodraceDiscIndex"));
    }
}

/// Deletes the folders of emulators that were ended along with a Podrace that couldn't do it any more.
pub fn clean_up_folders() {
    clean_up_folders_in(&std::env::temp_dir());
}

fn clean_up_folders_in(temp: &Path) {
    for entry in std::fs::read_dir(temp).into_iter().flatten().filter_map(Result::ok) {
        let ours = entry.file_name().to_str().is_some_and(|name| name.starts_with(EMULATOR_FOLDER));
        if ours && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            // One without that is just being made.
            let unused = std::fs::File::open(entry.path().join(EMULATOR_FOLDER_USED)).is_ok_and(|used| used.try_lock().is_ok());
            if unused {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// What a replay and the process playing it ahead must both have, or their states would differ.
fn replay_env(command: &mut Command, plan: &ReplayPlan, files: &replays::PlaybackFiles, names: &[String; 2]) {
    command
        .env("ORCA_SESSION", "1")
        .env("ORCA_NAME_P1", names[0].trim())
        .env("ORCA_NAME_P2", names[1].trim())
        .env("ORCA_LINK_REPLAY", &files.pads);
    for name in ["ORCA_LINK", "ORCA_LINK_GECKO", "PODRACE_FAST_LOADS", "YG_DUAL_CORE", "ORCA_LINK_REPLAY_USE_RECORDED", "ORCA_LINK_REPLAY_STATES_OUT"] {
        command.env_remove(name);
    }
    if let Some((start, last)) = files.part {
        command
            .env("ORCA_LINK_REPLAY_START", start.to_string())
            .env("ORCA_LINK_REPLAY_TO", last.to_string());
    }
    if let Some(list) = &plan.mods {
        command.env("ORCA_GAME_MODS", list);
    }
    if let Some(codes) = &files.codes {
        command.env("ORCA_LINK_GECKO", codes);
    }
    if files.states {
        command.env("ORCA_LINK_REPLAY_USE_RECORDED", "1");
    }
    if plan.fast_loads {
        command.env("PODRACE_FAST_LOADS", "1");
    }
    if plan.dual_core {
        command.env("YG_DUAL_CORE", "1");
    }
}

const EMULATOR_NAMES: &[&str] = &["podrace-emu", "dolphin-emu-nogui", "DolphinNoGUI"];

/// The emulator: the setting, $PODRACE_EMU, beside the launcher (as in the release zips), or in a
/// dev build, the checkout's own emulator build.
pub fn find_emulator(settings: &Settings) -> Option<PathBuf> {
    if let Some(path) = &settings.emulator {
        if path.is_file() {
            return Some(path.clone());
        }
    }
    if let Some(path) = std::env::var_os("PODRACE_EMU").map(PathBuf::from) {
        if path.is_file() {
            return Some(path);
        }
    }
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        dirs.push(dir);
    }
    if cfg!(debug_assertions) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        dirs.push(root.join("build/Binaries"));
        dirs.push(root.join("build/release/x64/Binaries"));
    }
    dirs.iter().find_map(|dir| {
        EMULATOR_NAMES.iter().find_map(|name| {
            let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            path.is_file().then_some(path)
        })
    })
}

/// Podrace Dolphin: the emulator's full window, for its options. It ships beside the emulator.
const DOLPHIN_NAMES: &[&str] = &["podrace-dolphin", "dolphin-emu", "Dolphin"];

pub fn find_dolphin(emulator: &Path) -> Option<PathBuf> {
    let dir = emulator.parent()?;
    DOLPHIN_NAMES.iter().find_map(|name| {
        let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        path.is_file().then_some(path)
    })
}

/// The debugging logs Settings → Debug logs turns on (Settings::debug_logs), off by default:
/// warnings and info lines (the log otherwise keeps notices and errors) from the JIT, the CPU,
/// the core and the boot, the JIT code log (Rollback/Diag.h) in a file beside the run's log, the
/// JIT warm-up's per-frame lines with what it found in RAM (Orca/JitWarm.cpp), and every ICE line
/// of the link (Orca/Session/DirectLink.cpp). Off, the variables are cleared so a shell's own can't leak in.
fn debug_logs(command: &mut Command, settings: &Settings, log: &Path) {
    const VARS: [&str; 3] = ["YG_JITCODE_LOG", "ORCA_JITWARM_LOG", "ORCA_DIRECT_ICE_LOG"];
    if !settings.debug_logs {
        for var in VARS {
            command.env_remove(var);
        }
        return;
    }
    command.arg("-C").arg("Logger.Options.Verbosity=4");
    for name in ["JIT", "PowerPC", "CORE", "BOOT", "OSREPORT", "OSREPORT_HLE"] {
        command.arg("-C").arg(format!("Logger.Logs.{name}=True"));
    }
    command
        .env(VARS[0], log.with_extension("jitcode.log"))
        .env(VARS[1], "2")
        .env(VARS[2], "1");
}

fn emulator_command(emulator: &Path, settings: &Settings, user: &Path, fullscreen: bool) -> Command {
    let mut command = Command::new(emulator);
    crate::gc_sticks::configure(&mut command, settings, user);
    command
        .env("PODRACE_LAUNCHER_CONFIG", "1")
        .env_remove("ORCA_GAME_MODS")
        .arg("-u")
        .arg(user)
        .arg("-v")
        .arg(&settings.backend)
        // Dolphin names GFX.ini's settings "Graphics" on its command line; it drops any
        // other system name without a word.
        .arg("-C")
        .arg(format!(
            "Graphics.Settings.InternalResolution={}",
            settings.resolution.clamp(1, 8)
        ))
        .arg("-C")
        .arg(format!(
            "Dolphin.Display.Fullscreen={}",
            if fullscreen { "True" } else { "False" }
        ))
        .arg("-C")
        .arg(format!(
            "Dolphin.Input.BackgroundInput={}",
            if settings.background_input { "True" } else { "False" }
        ))
        .arg("-C")
        .arg(format!(
            "Graphics.Settings.AspectRatio={}",
            settings.aspect.min(3)
        ))
        .arg("-C")
        .arg(format!(
            "Graphics.Settings.MSAA={}",
            settings.msaa.clamp(1, 8)
        ))
        .arg("-C")
        .arg("Graphics.Settings.SSAA=False")
        .arg("-C")
        .arg(format!(
            "Graphics.Enhancements.MaxAnisotropy={}",
            settings.anisotropy.clamp(-1, 4)
        ))
        .arg("-C")
        .arg(format!(
            "Graphics.Settings.ShaderCompilationMode={}",
            match settings.shader_mode.as_str() {
                "async_skip" => 3,
                // Only a video's emulator: the player has no such setting.
                "sync" => 0,
                _ => 2,
            }
        ))
        .arg("-C")
        .arg(format!(
            "Graphics.Settings.EnableGPUTextureDecoding={}",
            if settings.gpu_texture_decoding { "True" } else { "False" }
        ))
        .arg("-C")
        .arg(format!(
            "Graphics.Settings.CPUCull={}",
            if settings.cpu_cull { "True" } else { "False" }
        ))
        .arg("-C")
        .arg(format!(
            "Graphics.Settings.BackendMultithreading={}",
            if settings.backend_multithreading { "True" } else { "False" }
        ))
        .arg("-C")
        .arg(format!("Dolphin.DSP.Volume={}", settings.volume.min(100)))
        .arg("-C")
        .arg(format!(
            "Dolphin.Interface.OnScreenDisplayMessages={}",
            if settings.osd { "True" } else { "False" }
        ));
    command
}

/// Opens the settings window with the same launcher-owned options as a run.
pub fn open_dolphin(
    dolphin: &Path,
    settings: &Settings,
    user: &Path,
    dual_core: bool,
    fast_loads: bool,
) -> std::io::Result<Child> {
    std::fs::create_dir_all(user)?;
    emulator_command(dolphin, settings, user, settings.fullscreen)
        .arg("-C")
        .arg(format!("Dolphin.Core.CPUThread={dual_core}"))
        .arg("-C")
        .arg(format!("Dolphin.Core.FastDiscSpeed={fast_loads}"))
        .env_remove("ORCA_SESSION")
        .env_remove("PODRACE_FAST_LOADS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

impl Game {
    pub fn start(
        emulator: &Path,
        settings: &Settings,
        user: &Path,
        launch: Launch,
        names: &[String; 2],
        events: Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Game, String> {
        let disc = settings
            .disc
            .as_ref()
            .ok_or("Choose your game disc first.")?;
        let logs = user.join("Logs");
        let _ = std::fs::create_dir_all(&logs);
        let kind = match launch {
            Launch::Link(plan) => Kind::Link(plan.generation),
            Launch::Solo { .. } => Kind::Solo,
            Launch::Replay(plan) if plan.live => Kind::Live,
            Launch::Replay(_) => Kind::Replay,
        };
        let log = crate::pc::rotate_log(&logs.join(match kind {
            Kind::Link(_) => "podrace-run.log",
            Kind::Solo => "podrace-solo.log",
            Kind::Replay => "podrace-replay.log",
            Kind::Live => "podrace-live.log",
        }));

        let timer = match &launch {
            Launch::Solo { .. } => Some("gc"),
            Launch::Link(_) => Some("gc-coop"),
            Launch::Replay(_) => None,
        };
        let mut command = crate::capture::wrap(
            emulator_command(
                emulator,
                settings,
                user,
                settings.fullscreen && !matches!(kind, Kind::Replay | Kind::Live),
            ),
            settings.obs_capture,
            timer.filter(|_| settings.mangosplit),
        );
        crate::input_window::ask(&mut command);
        command
            .arg("-C")
            .arg("Logger.Logs.ROLLBACK=True")
            // The link's own lines (Orca direct link: the path picked, rebuilds and why, what each
            // link carried), without addresses.
            .arg("-C")
            .arg("Logger.Logs.NETPLAY=True")
            .arg("-e")
            .arg(disc)
            .env("ORCA_SESSION", "1")
            // The players' names, for the game's mods (Games/Lsw1/Nameplates.h).
            .env("ORCA_NAME_P1", names[0].trim())
            .env("ORCA_NAME_P2", names[1].trim())
            .env_remove("ORCA_LINK_PARK")
            .env_remove("YG_DUAL_CORE")
            .env_remove("PODRACE_FAST_LOADS")
            .env_remove("ORCA_LINK_WATCH")
            .env_remove("ORCA_LINK_WATCH_OUT")
            .env_remove("ORCA_LINK_RECORD")
            .env_remove("ORCA_LINK_CARD")
            .env_remove("ORCA_LINK_CARD_OUT")
            .env_remove("ORCA_LINK_REPLAY")
            .env_remove("ORCA_LINK_REPLAY_ART")
            .env_remove("ORCA_LINK_REPLAY_VIEW")
            .env_remove("ORCA_LINK_REPLAY_LIVE")
            .env_remove("ORCA_LINK_REPLAY_PREPARE")
            .env_remove("ORCA_LINK_REPLAY_FOLLOW")
            .env_remove("ORCA_LINK_REPLAY_STATES")
            .env_remove("ORCA_LINK_REPLAY_STATES_OUT")
            .env_remove("ORCA_LINK_REPLAY_USE_RECORDED")
            .env_remove("ORCA_LINK_RECORD_STATES")
            .env_remove("ORCA_LINK_REPLAY_FROM")
            .env_remove("ORCA_LINK_REPLAY_START")
            .env_remove("ORCA_LINK_REPLAY_TO")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        debug_logs(&mut command, settings, &log);
        let mods = match &launch {
            Launch::Link(plan) => plan.mods.as_deref(),
            Launch::Solo { mods, .. } => *mods,
            Launch::Replay(plan) => plan.mods.as_deref(),
        };
        if let Some(list) = mods {
            command.env("ORCA_GAME_MODS", list);
        }
        let card = match &launch {
            Launch::Link(plan) => Some(&plan.card),
            Launch::Solo { card, .. } => Some(*card),
            Launch::Replay(_) => None,
        };
        if let Some(path) = card.and_then(|card| card.start.as_ref()) {
            command.env("ORCA_LINK_CARD", path);
        }
        if let Some(path) = card.and_then(|card| card.keep.as_ref()) {
            command.env("ORCA_LINK_CARD_OUT", path);
        }
        let mut replay_files = None;
        let mut run_states = None;
        let mut play_ahead = None;
        match launch {
            Launch::Link(plan) => {
                command
                    .env("ORCA_LINK", "1")
                    .env("ORCA_LINK_SEAT", plan.seat.to_string())
                    .env("ORCA_LINK_ME", &plan.me)
                    .env("ORCA_LINK_PEER", &plan.peer)
                    .env("ORCA_LINK_ROOM", &plan.run)
                    .env("ORCA_LINK_DELAY", plan.delay.to_string());
                if plan.pause_rollback_on_dropout {
                    command.env("ORCA_LINK_PARK", "1");
                }
                if plan.fast_loads {
                    command.env("PODRACE_FAST_LOADS", "1");
                }
                if plan.dual_core {
                    command.env("YG_DUAL_CORE", "1");
                }
                if let Some(codes) = &plan.codes {
                    command.env("ORCA_LINK_GECKO", codes);
                }
                if let Some(path) = &plan.record {
                    command.env("ORCA_LINK_RECORD", path);
                }
                if !settings.stun.trim().is_empty() {
                    command.env("ORCA_LINK_STUN", settings.stun.trim());
                }
                if !settings.turn.trim().is_empty() {
                    command
                        .env("ORCA_LINK_TURN", settings.turn.trim())
                        .env("ORCA_LINK_TURN_USER", &settings.turn_user)
                        .env("ORCA_LINK_TURN_PASS", &settings.turn_pass);
                }
            }
            Launch::Solo {
                codes,
                record,
                fast_loads,
                ..
            } => {
                command.env("ORCA_SOLO", "1");
                if fast_loads {
                    command.env("PODRACE_FAST_LOADS", "1");
                }
                if settings.dual_core {
                    command.env("YG_DUAL_CORE", "1");
                }
                if let Some(codes) = codes {
                    command.env("ORCA_LINK_GECKO", codes);
                }
                if let Some(path) = record {
                    command.env("ORCA_LINK_RECORD", path);
                    // It keeps a state at each level, so that several emulators can prepare the replay after that.
                    run_states = MemoryFile::new(STATES_MOST).map(Arc::new).ok();
                    if let Some(states) = &run_states {
                        command.env("ORCA_LINK_RECORD_STATES", states.place());
                    }
                }
            }
            Launch::Replay(plan) if plan.live => {
                let files = replays::PlaybackFiles::open(&plan.path, None, &kept::key(&settings.recordings_key))
                    .map_err(|error| format!("Couldn't open the run: {error}"))?;
                command
                    .args(["-C", "Dolphin.Interface.CursorVisibility=1"])
                    .env("ORCA_LINK_REPLAY_ART", disc)
                    .env("ORCA_LINK_REPLAY_LIVE", "1");
                replay_env(&mut command, plan, &files, names);
                replay_files = Some((files, None));
            }
            Launch::Replay(plan) => {
                let files = plan.files(settings)
                    .map_err(|error| format!("Couldn't open the replay: {error}"))?;
                command
                    .args(["-C", "Dolphin.Interface.CursorVisibility=1"])
                    .env("ORCA_LINK_REPLAY_ART", disc)
                    .env("ORCA_LINK_REPLAY_VIEW", if plan.hold { "hold" } else { "close" });
                replay_env(&mut command, plan, &files, names);
                let first = files.part.map_or(0, |(start, _)| start);
                let from = plan.from_frame.saturating_sub(files.skipped).max(first);
                if from > 0 {
                    command.env("ORCA_LINK_REPLAY_FROM", from.to_string());
                }
                let states = States::new(plan.recorded_with.clone()).map_err(|e| format!("Couldn't get the memory for the replay: {e}"))?;
                let (replay, events, wake) = (plan.path.clone(), events.clone(), wake.clone());
                let seen = move |result: Result<Check, String>| {
                    // Closing the window stops it halfway, which is no matter.
                    if let Ok(check) = result {
                        let _ = events.send(Event::Checked(replay, Ok(check)));
                        wake();
                    }
                };
                play_ahead = PlayAhead::new(emulator, settings, &states, disc, plan, &files, user, HELPERS_WATCHING, seen, |command| {
                    replay_env(command, plan, &files, names)
                });
                states.env(&mut command);
                if play_ahead.is_some() {
                    command.env("ORCA_LINK_REPLAY_FOLLOW", "1");
                }
                replay_files = Some((files, Some(states)));
            }
        }
        no_console(&mut command);
        let mut child = command
            .spawn()
            .map_err(|e| format!("Couldn't start the emulator {}: {e}", emulator.display()))?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let stdin = Arc::new(Mutex::new(child.stdin.take()));
        let child = Arc::new(Mutex::new(child));
        let log_file = Arc::new(Mutex::new(std::fs::File::create(&log).ok()));

        {
            let log_file = log_file.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if let Some(file) = log_file.lock().unwrap().as_mut() {
                        let _ = writeln!(file, "{line}");
                    }
                }
            });
        }
        {
            let child = child.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let message = if let Some(json) = line.strip_prefix("lk ") {
                        let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
                            continue;
                        };
                        if let Some(signal) = value.get("signal") {
                            // ICE descriptions and candidates carry addresses and session keys.
                            if let Kind::Link(generation) = kind {
                                let _ = events.send(Event::GameSignal(generation, signal.clone()));
                                wake();
                            }
                            continue;
                        }
                        Some(value)
                    } else {
                        None
                    };
                    if let Some(file) = log_file.lock().unwrap().as_mut() {
                        let _ = writeln!(file, "{line}");
                    }
                    if let Some(progress) = line.strip_prefix("orca shaders ") {
                        let mut parts = progress.split_whitespace();
                        if let (Some(done), Some(total)) = (parts.next(), parts.next()) {
                            let _ = events.send(Event::GameStatus(
                                kind,
                                "preparing".into(),
                                format!("{done}/{total}"),
                            ));
                            wake();
                        }
                        continue;
                    }
                    // The emulator checks the mods before the game starts, and stops if it can't run one.
                    if let Some(why) = line.strip_prefix("orca error mods ") {
                        let detail = format!("{MODS_FAILED}{}", why.trim_end_matches('.'));
                        let _ = events.send(Event::GameStatus(kind, "ended".into(), detail));
                        wake();
                        continue;
                    }
                    let Some(value) = message else {
                        continue;
                    };
                    if let Some(status) = value.get("status").and_then(|s| s.as_str()) {
                        let detail = value
                            .get("detail")
                            .and_then(|d| d.as_str())
                            .unwrap_or_default()
                            .to_string();
                        if status == "ended" {
                            play_ahead = None;
                        } else if let Some(ahead) = &mut play_ahead {
                            ahead.start();
                        }
                        let _ = events.send(Event::GameStatus(kind, status.to_string(), detail));
                    }
                    if let Some(replay) = value.get("replay").and_then(|r| r.as_str()) {
                        let _ = events.send(Event::GameReplay(kind, PathBuf::from(replay)));
                    }
                    wake();
                }
                // EOF can arrive before the process exits. Leave the child available to Stop
                // and Kill while waiting for it to finish.
                let code = loop {
                    let status = child.lock().unwrap().try_wait();
                    match status {
                        Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                        Ok(Some(status)) => break status.code(),
                        Err(_) => break None,
                    }
                };
                drop(play_ahead);
                drop(replay_files);
                let _ = events.send(Event::GameExited(kind, code));
                wake();
            });
        }
        Ok(Game { child, stdin, log, states: run_states })
    }

    /// Hands the game a signal from the other player's game.
    pub fn signal(&self, data: &serde_json::Value) {
        let line = format!("lk {}\n", serde_json::json!({ "signal": data }));
        if let Some(stdin) = self.stdin.lock().unwrap().as_mut() {
            let _ = stdin.write_all(line.as_bytes());
            let _ = stdin.flush();
        }
    }

    /// Closes the game now: a replay has nothing to tell anyone first.
    pub fn kill(&self) {
        let _ = self.child.lock().unwrap().kill();
    }

    /// Asks the game to end the match and close, telling the other game why; kills it if it
    /// hasn't closed in a few seconds (still compiling shaders, or hung).
    pub fn stop(&self, reason: &str) {
        self.stop_with_sleep(reason, std::thread::sleep);
    }

    fn stop_with_sleep(&self, reason: &str, sleep: impl Fn(Duration) + Send + 'static) {
        let line = format!("lk {}\n", serde_json::json!({ "stop": reason }));
        if let Some(stdin) = self.stdin.lock().unwrap().as_mut() {
            let _ = stdin.write_all(line.as_bytes());
            let _ = stdin.flush();
        }
        let child = self.child.clone();
        std::thread::spawn(move || {
            for _ in 0..50 {
                sleep(Duration::from_millis(100));
                if !matches!(child.lock().unwrap().try_wait(), Ok(None)) {
                    return;
                }
            }
            let _ = child.lock().unwrap().kill();
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_parts_of_a_video_share_every_frame_once() {
        assert_eq!(super::split(0, 5909, 3), [(0, 1969), (1970, 3939), (3940, 5909)]);
        assert_eq!(super::split(100, 100, 1), [(100, 100)]);
        assert_eq!(super::split(10, 12, 3), [(10, 10), (11, 11), (12, 12)]);
        assert_eq!(super::video_parts(600), 1);
        assert!(super::video_parts(u32::MAX) <= crate::video::MOST_AT_ONCE);
    }

    use super::seat_names;
    use std::path::Path;

    #[test]
    fn seat_names_put_port_one_first() {
        assert_eq!(seat_names(0, " Ada ", "Bo"), ["Ada", "Bo"]);
        assert_eq!(seat_names(1, "Ada", "Bo"), ["Bo", "Ada"]);
        assert_eq!(seat_names(0, "Ada", ""), ["Ada", ""]);
        // Cut to 24 characters like the room servers, on both peers alike.
        let long = "\u{e9}".repeat(30);
        assert_eq!(seat_names(0, &long, "Bo")[0], "\u{e9}".repeat(24));
        assert_eq!(seat_names(0, &format!("{} x", "a".repeat(23)), "Bo")[0], "a".repeat(23));
    }

    #[test]
    fn folders_of_a_podrace_that_was_killed_go_and_no_others() {
        let temp = tempfile::tempdir().unwrap();
        let make = |name: &str, used: bool| {
            let folder = temp.path().join(name);
            std::fs::create_dir_all(folder.join("Config")).unwrap();
            let file = used.then(|| std::fs::File::create(folder.join(super::EMULATOR_FOLDER_USED)).unwrap());
            (folder, file)
        };
        let (left, file) = make("podrace-emulator-a", true);
        drop(file);
        let (in_use, file) = make("podrace-emulator-b", true);
        let _held = file.inspect(|file| file.try_lock().unwrap());
        let (being_made, _) = make("podrace-emulator-c", false);
        let (other, _) = make("something-else", true);
        super::clean_up_folders_in(temp.path());
        assert_eq!([&left, &in_use, &being_made, &other].map(|path| path.exists()), [false, true, true, true]);
    }

    /// Checks the replays in $PODRACE_REPLAYS, separated by colons, as the Replays page does, and says what
    /// their runs then are. Also needs $PODRACE_EMU and $PODRACE_DISC.
    #[test]
    #[ignore = "manual test with recordings and the game"]
    fn check_recordings() {
        use crate::{gc_mods, mods, replays, runs::Verdict};
        let var = |name| std::env::var_os(name).unwrap();
        let settings = crate::settings::Settings { disc: Some(var("PODRACE_DISC").into()), ..Default::default() };
        for path in std::env::split_paths(&var("PODRACE_REPLAYS")) {
            let dir = tempfile::tempdir().unwrap();
            let copy = dir.path().join(path.file_name().unwrap());
            std::fs::copy(&path, &copy).unwrap();
            let replay = replays::load(&copy).unwrap();
            let all = gc_mods::with_older(&settings, &gc_mods::list(&settings, dir.path()).0);
            let meta = &replay.meta;
            let game = crate::RoomMode::GameCube;
            let (mods, note) = mods::for_playback(game, Ok(&all), &meta.mods, meta.seat).unwrap();
            let plan = super::ReplayPlan {
                path: copy.clone(),
                mods: gc_mods::stage(dir.path(), &mods).unwrap(),
                seat_names: seat_names(meta.seat, &meta.me, &meta.partner),
                dual_core: meta.dual_core,
                fast_loads: meta.fast_loads,
                attempt: replay.to_check().cloned(),
                from_frame: 0,
                hold: false,
                live: false,
                keep: false,
                recorded_with: None,
                part: None,
            };
            let (tx, rx) = std::sync::mpsc::channel();
            let began = std::time::Instant::now();
            let done = move |result| tx.send(result).unwrap();
            let _checker = super::Checker::start(&settings, dir.path(), &plan, |_| (), done).unwrap();
            let check = rx.recv_timeout(std::time::Duration::from_secs(600)).unwrap();
            println!("{} ({:.0} s) {note:?}", path.display(), began.elapsed().as_secs_f32());
            match check {
                Ok(check) => {
                    check.keep(&copy, &[7; 32], None).unwrap();
                    if let Some(keep) = std::env::var_os("PODRACE_KEEP") {
                        std::fs::copy(&copy, Path::new(&keep).join(copy.file_name().unwrap())).unwrap();
                    }
                }
                Err(why) => {
                    println!("  no result: {why}");
                    continue;
                }
            }
            for (what, replay) in [("before", replay), ("after", replays::load(&copy).unwrap())] {
                let by_frames = replays::format_ms(replays::frames_ms(replay.frames, true));
                println!("  {what}: {:?} {by_frames} by frames, {:?} by clock", replay.check, replay.length.map(replays::format_ms));
                let Some(run) = replay.run() else { continue };
                if !matches!(run.verdict(), Verdict::Complete) {
                    println!("  {:?}", run.verdict());
                }
                run.evidence().iter().for_each(|line| println!("  {line}"));
                for s in run.segments() {
                    println!("    {:24} {} {}", s.name(), replays::format_ms(s.ms), replays::format_ms(s.split));
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn stop_reaps_emulator_that_closes_stdout_before_exiting() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::{mpsc, Arc};
        use std::time::Duration;

        use super::{Game, Kind, Launch};
        use crate::settings::Settings;
        use crate::Event;

        let root =
            std::env::temp_dir().join(format!("podrace-game-stop-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let fake_emu = root.join("fake-emu.sh");
        std::fs::write(
            &fake_emu,
            "#!/bin/sh\nexec 1>&-\nprintf 'stdout closed\\n' >&2\nexec sleep 9\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_emu, std::fs::Permissions::from_mode(0o755)).unwrap();
        let settings = Settings {
            disc: Some(root.join("game.rvz")),
            ..Settings::default()
        };
        let (tx, rx) = mpsc::channel();
        let game = Game::start(
            &fake_emu,
            &settings,
            &root,
            Launch::Solo {
                codes: None,
                mods: None,
                record: None,
                fast_loads: false,
                card: &Default::default(),
            },
            &["P1".into(), String::new()],
            tx,
            Arc::new(|| {}),
        )
        .unwrap();
        let start = std::time::Instant::now();
        while !std::fs::read_to_string(&game.log).unwrap().contains("stdout closed") {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(10));
        }
        // Check the full grace period without making the hung child wait it out.
        let (ticks, waits) = mpsc::channel();
        game.stop_with_sleep("stopped", move |duration| ticks.send(duration).unwrap());
        let result = rx.recv_timeout(Duration::from_secs(7));
        std::fs::remove_dir_all(root).unwrap();
        assert!(matches!(result, Ok(Event::GameExited(Kind::Solo, None))));
        assert!(waits.try_iter().eq([Duration::from_millis(100); 50]));
    }

    #[cfg(unix)]
    #[test]
    fn debug_logs_turn_on_only_when_set() {
        use super::debug_logs;
        use crate::settings::Settings;
        use std::path::Path;
        use std::process::Command;
        let log = Path::new("/u/Logs/podrace-run.log");
        let env = |command: &Command, key: &str| {
            command
                .get_envs()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        let mut settings = Settings::default();
        let mut off = Command::new("x");
        debug_logs(&mut off, &settings, log);
        assert_eq!(off.get_args().count(), 0);
        assert_eq!(
            env(&off, "YG_JITCODE_LOG"),
            Some(None),
            "a shell's own is cleared"
        );

        settings.debug_logs = true;
        let mut on = Command::new("x");
        debug_logs(&mut on, &settings, log);
        let args: Vec<_> = on
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"Logger.Options.Verbosity=4".into()));
        assert!(args.contains(&"Logger.Logs.JIT=True".into()));
        assert_eq!(
            env(&on, "YG_JITCODE_LOG"),
            Some(Some("/u/Logs/podrace-run.jitcode.log".into()))
        );
        assert_eq!(env(&on, "ORCA_JITWARM_LOG"), Some(Some("2".into())));
        assert_eq!(env(&on, "ORCA_DIRECT_ICE_LOG"), Some(Some("1".into())));
    }

    // The fake emulator is a shell script.
    #[cfg(unix)]
    #[test]
    fn game_start_passes_ux_env_and_forwards_signalling_without_logging_it() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::{mpsc, Arc};
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        use super::{open_dolphin, Game, Launch, LinkPlan, ReplayPlan};
        use crate::replays;
        use crate::settings::Settings;
        use crate::Event;

        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "podrace-game-env-test-{}-{uniq}",
            std::process::id()
        ));
        let user = root.join("User");
        std::fs::create_dir_all(&user).unwrap();
        let fake_emu = root.join("fake-emu.sh");
        std::fs::write(
            &fake_emu,
            "#!/bin/sh\nprintf '%s\\n' \"$PODRACE_LAUNCHER_CONFIG\" \"$@\" > \"$2/args\"\nprintf 'PARK=%s\\nDUAL=%s\\nFAST=%s\\nMODS=%s\\nPART=%s-%s from %s\\nCARD=%s %s\\n' \"${ORCA_LINK_PARK-unset}\" \"${YG_DUAL_CORE-unset}\" \"${PODRACE_FAST_LOADS-unset}\" \"${ORCA_GAME_MODS-unset}\" \"${ORCA_LINK_REPLAY_START-unset}\" \"${ORCA_LINK_REPLAY_TO-unset}\" \"${ORCA_LINK_REPLAY_FROM-unset}\" \"${ORCA_LINK_CARD-unset}\" \"${ORCA_LINK_CARD_OUT-unset}\"\nif [ \"$ORCA_LINK\" = 1 ]; then\nprintf '%s\\n' 'lk {\"signal\":{\"key\":\"test-key\"}}' 'lk {\"status\":\"playing\"}'\nfi\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_emu, std::fs::Permissions::from_mode(0o755)).unwrap();
        let fake_disc = root.join("game.rvz");
        std::fs::write(&fake_disc, b"").unwrap();

        let run = |settings: &Settings, launch: Launch| -> String {
            let is_link = matches!(launch, Launch::Link(_));
            let (tx, rx) = mpsc::channel();
            let game = Game::start(
                &fake_emu,
                settings,
                &user,
                launch,
                &["P1".into(), "P2".into()],
                tx,
                Arc::new(|| {}),
            )
            .unwrap();
            let mut signal = None;
            loop {
                match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                    Event::GameExited(_, _) => break,
                    Event::GameSignal(_, data) => signal = Some(data),
                    _ => {}
                }
            }
            let log = std::fs::read_to_string(&game.log).unwrap();
            if is_link {
                assert_eq!(signal, Some(serde_json::json!({"key": "test-key"})));
                assert!(log.contains(r#"lk {"status":"playing"}"#));
                assert!(!log.contains("test-key"));
            }
            log
        };

        let mut plan = LinkPlan {
            generation: 1,
            seat: 0,
            me: "p1".into(),
            peer: "p2".into(),
            run: "ABCD".into(),
            delay: 0,
            pause_rollback_on_dropout: true,
            dual_core: false,
            fast_loads: false,
            codes: None,
            mods: None,
            record: None,
            card: Default::default(),
        };

        let list = user.join("run mods.txt");
        let with_mods = format!("MODS={}\n", list.display());

        // Default: dropout parking on ("1").
        let mut settings = Settings::default();
        settings.disc = Some(fake_disc.clone());
        let out = run(&settings, Launch::Link(&plan));
        assert!(out.contains("PARK=1\n"), "got:\n{out}");
        assert!(out.contains("FAST=unset\n"), "got:\n{out}");
        assert!(out.contains("DUAL=unset\n"), "got:\n{out}");

        assert!(out.contains("MODS=unset\n"), "got:\n{out}");
        assert!(out.contains("CARD=unset unset\n"), "got:\n{out}");
        plan.card = crate::gc_saves::Files { start: Some("in.bin".into()), keep: Some("out.raw".into()) };
        assert!(run(&settings, Launch::Link(&plan)).contains("CARD=in.bin out.raw\n"));
        plan.card = Default::default();
        plan.mods = Some(list.clone());
        assert!(run(&settings, Launch::Link(&plan)).contains(&with_mods));
        plan.mods = None;

        // LinkPlan's room settings win over local Settings (e.g. guest running host's room settings).
        settings.pause_rollback_on_dropout = false;
        settings.dual_core = false;
        plan.pause_rollback_on_dropout = true;
        plan.dual_core = true;
        plan.fast_loads = true;
        let out = run(&settings, Launch::Link(&plan));
        assert!(out.contains("PARK=1\n"), "got:\n{out}");
        assert!(out.contains("FAST=1\n"), "got:\n{out}");
        assert!(out.contains("DUAL=1\n"), "got:\n{out}");

        // LinkPlan off removes PARK and DUAL even if local Settings are on.
        settings.pause_rollback_on_dropout = true;
        settings.dual_core = true;
        plan.pause_rollback_on_dropout = false;
        plan.dual_core = false;
        plan.fast_loads = false;
        let out = run(&settings, Launch::Link(&plan));
        assert!(out.contains("PARK=unset\n"), "got:\n{out}");
        assert!(out.contains("FAST=unset\n"), "got:\n{out}");
        assert!(out.contains("DUAL=unset\n"), "got:\n{out}");

        // Solo never sets ORCA_LINK_PARK even when it is enabled, and follows settings.dual_core and the solo
        // fast_loads toggle.
        settings.pause_rollback_on_dropout = true;
        settings.dual_core = true;
        let out = run(
            &settings,
            Launch::Solo {
                codes: None,
                mods: None,
                record: None,
                fast_loads: false,
                card: &Default::default(),
            },
        );
        assert!(out.contains("PARK=unset\n"), "got:\n{out}");
        assert!(out.contains("FAST=unset\n"), "got:\n{out}");
        assert!(out.contains("DUAL=1\n"), "got:\n{out}");

        let out = run(
            &settings,
            Launch::Solo {
                codes: None,
                mods: Some(&list),
                record: None,
                fast_loads: true,
                card: &Default::default(),
            },
        );
        assert!(out.contains("PARK=unset\n"), "got:\n{out}");
        assert!(out.contains("FAST=1\n"), "got:\n{out}");
        assert!(out.contains("DUAL=1\n"), "got:\n{out}");

        assert!(out.contains(&with_mods), "got:\n{out}");

        // Replay follows ReplayPlan::dual_core, not the user's current Settings::dual_core.
        let replay_path = replays::create(&root, &replays::Meta::default(), None, &Default::default()).unwrap();
        let replay_sc = ReplayPlan {
            path: replay_path.clone(),
            seat_names: ["P1".into(), "P2".into()],
            dual_core: false,
            fast_loads: false,
            mods: Some(list.clone()),
            attempt: None,
            from_frame: 0,
            hold: true,
            live: false,
            keep: false,
            recorded_with: None,
                part: None,
        };
        let out = run(&settings, Launch::Replay(&replay_sc));
        assert!(out.contains(&with_mods), "got:\n{out}");
        assert!(out.contains("PART=unset-unset from unset\n"), "got:\n{out}");

        // One attempt of a console recording plays from its start to its last step.
        let attempt = crate::attempts::Attempt { start: 600, end: 900, ..Default::default() };
        let mut replay_part = ReplayPlan { attempt: Some(attempt), ..replay_sc };
        let out = run(&settings, Launch::Replay(&replay_part));
        assert!(out.contains("PART=600-899 from 600\n"), "got:\n{out}");
        replay_part.from_frame = 700;
        let out = run(&settings, Launch::Replay(&replay_part));
        assert!(out.contains("PART=600-899 from 700\n"), "got:\n{out}");
        let replay_sc = ReplayPlan { attempt: None, from_frame: 0, ..replay_part };
        assert!(out.contains("FAST=unset\n"), "got:\n{out}");
        assert!(out.contains("DUAL=unset\n"), "got:\n{out}");

        settings.dual_core = false;
        let replay_dc = ReplayPlan {
            dual_core: true,
            fast_loads: true,
            ..replay_sc
        };
        let out = run(&settings, Launch::Replay(&replay_dc));
        assert!(out.contains("FAST=1\n"), "got:\n{out}");
        assert!(out.contains("DUAL=1\n"), "got:\n{out}");

        settings.resolution = 3;
        settings.volume = 61;
        settings.backend = "OGL".into();
        run(&settings, Launch::Link(&plan));
        let run_args = std::fs::read_to_string(user.join("args")).unwrap();
        assert!(open_dolphin(&fake_emu, &settings, &user, true, true)
            .unwrap()
            .wait()
            .unwrap()
            .success());
        let gui_args = std::fs::read_to_string(user.join("args")).unwrap();
        for args in [&run_args, &gui_args] {
            assert!(args.starts_with("1\n"), "got:\n{args}");
            assert!(args.contains("-v\nOGL\n"), "got:\n{args}");
            assert!(args.contains("Graphics.Settings.InternalResolution=3\n"), "got:\n{args}");
            assert!(args.contains("Dolphin.DSP.Volume=61\n"), "got:\n{args}");
        }
        assert!(gui_args.contains("Dolphin.Core.CPUThread=true\n"));
        assert!(gui_args.contains("Dolphin.Core.FastDiscSpeed=true\n"));
        assert!(!gui_args.contains("\n-e\n"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
