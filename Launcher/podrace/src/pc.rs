//! The PC version: the Japanese release of LEGO Star Wars: The Video Game, the one PC build
//! without SecuROM. The PC page checks the player's install, plays it solo, or runs it linked in
//! a Podrace room over the `lk` stdin/stdout protocol (Launcher/pc/README.md).
//!
//! On Windows the runner starts natively. On Linux it starts through the Wine that Podrace keeps (own_wine.rs), or
//! the system's in `<data>/pc-wine`, never in a prefix the game is installed in, as Cantina does for The Complete
//! Saga. Nothing here writes into the install.

mod install;
mod logs;
pub mod own_wine;
pub mod wayland;
mod wine;

pub use install::*;
pub use logs::*;
pub use wine::*;

use std::ffi::OsString;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::mods::Mod;
use crate::{game, mod_files, Event};

/// The sizes the game itself has, offered by the launcher. None keeps the one saved in its options.
pub const RESOLUTIONS: &[(u16, u16)] = &[
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 1024),
    (1600, 1200),
];

/// How the game shows itself, and how loud it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Display {
    pub windowed: bool,
    /// A window over the whole screen in place of fullscreen, on Windows. Wine's fullscreen is one already.
    pub borderless: bool,
    /// A window without its title bar and border.
    pub frameless: bool,
    /// A window as big as fits on the screen, whatever the resolution.
    pub fill: bool,
    /// Where a window opens: 1 to 9, in rows from the top left. None is near the top left, or the middle with `fill`.
    pub place: Option<u8>,
    pub resolution: Option<(u16, u16)>,
    /// The refresh rate in fullscreen on Windows. None lets the game pick one that suits 60 fps.
    pub refresh: Option<u16>,
    /// Never tear in fullscreen. Off, a frame goes to the screen as soon as it's drawn.
    pub vsync: bool,
    /// On Wine's Wayland driver, on Linux (wayland.rs).
    pub wayland: bool,
    /// The level in the system's mixer, from 0 to 100. None leaves it as it is there.
    pub volume: Option<u8>,
    /// Start through obs-gamecapture (crate::capture).
    pub obs_capture: bool,
    /// Show OBS's timer in the game, through mangosplit-run (crate::capture).
    pub mangosplit: bool,
}

impl Display {
    pub fn mode(&self) -> &'static str {
        match (self.windowed, self.borderless) {
            (true, _) => "windowed",
            (false, true) => "borderless",
            _ => "fullscreen",
        }
    }
}

/// The exit code of the game's fast reset (Ctrl+Shift+R in hooks.c) when solo.
pub const RESET_CODE: i32 = 4;

/// The runner's codes for a game that crashed and one that couldn't start (see runner.c).
pub const CRASH_CODE: i32 = 125;
pub const START_FAILED: i32 = 126;

#[derive(Default)]
struct SoloExit {
    exiting: bool,
    done: Option<Result<ExitStatus, std::io::ErrorKind>>,
    notify: Option<(Sender<Event>, Arc<dyn Fn() + Send + Sync>)>,
}

/// A solo PC game process whose stdout/stderr and exit status go to a bounded per-run log.
pub struct SoloGame {
    pub log: PathBuf,
    /// The replay file it's writing, for the launcher to finish once it closes.
    pub replay: Option<PathBuf>,
    /// The folder it runs in, if that isn't the install.
    pub dir: Option<PathBuf>,
    exit: Arc<(Mutex<SoloExit>, Condvar)>,
    ended: Arc<Mutex<Option<String>>>,
}

impl SoloGame {
    /// What the game gave as its reason to end, such as a mod that doesn't fit.
    pub fn ended(&self) -> Option<String> {
        self.ended.lock().unwrap().clone()
    }

    /// Finish the replay even when the user has left the PC page.
    pub fn notify_on_exit(&self, events: Sender<Event>, wake: Arc<dyn Fn() + Send + Sync>) {
        let mut state = self.exit.0.lock().unwrap();
        if state.done.is_some() {
            drop(state);
            let _ = events.send(Event::PcSoloExited);
            wake();
        } else {
            state.notify = Some((events, wake));
        }
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        match self.exit.0.lock().unwrap().done {
            None => Ok(None),
            Some(Ok(status)) => Ok(Some(status)),
            Some(Err(kind)) => Err(std::io::Error::from(kind)),
        }
    }

    /// At launcher shutdown: if the game has already exited and its log is still draining, wait
    /// for that to finish so nothing is lost. A game that is still playing is left alone.
    pub fn wait_if_exited(&self) -> Option<std::io::Result<ExitStatus>> {
        let (lock, ready) = &*self.exit;
        let mut state = lock.lock().unwrap();
        if !state.exiting && state.done.is_none() {
            return None;
        }
        let deadline = std::time::Instant::now() + DRAIN_GRACE + Duration::from_secs(2);
        while state.done.is_none() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let (guard, timeout) = ready.wait_timeout(state, left).unwrap();
            state = guard;
            if timeout.timed_out() {
                break;
            }
        }
        state.done.map(|status| status.map_err(std::io::Error::from))
    }
}

/// Co-op link settings passed to `podrace-pc.exe` on room Start (Launcher/pc/README.md).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkPlan {
    pub seat: u8,
    pub run: String,
    pub me: String,
    pub peer: String,
    pub delay: u8,
    /// What a mod can call the players, Player 1 first (game::seat_names).
    pub names: [String; 2],
    /// The mods to turn on.
    pub mods: Vec<Mod>,
    /// The `.podrace-pc` file to record this run in, when saving that kind of run is on.
    pub record: Option<PathBuf>,
    /// Where the host keeps what the game saves.
    pub kept: crate::start_saves::Kept,
    /// See `dxvk_passed`.
    pub dxvk_passed: bool,
}

/// Settings for playing back a saved PC replay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayPlan {
    pub path: PathBuf,
    /// As in LinkPlan, from when it was recorded.
    pub names: [String; 2],
    /// The mods to turn on.
    pub mods: Vec<Mod>,
    /// Let the game load the states saved in the file. They write to its memory, so only for a file
    /// the player trusts.
    pub states: bool,
    pub shown: Shown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// In a window, as one part of the run that this file describes (`pc_replays::RunTimeline`).
    Run {
        timeline: PathBuf,
        part: usize,
        /// The frame of that part to start at, or 0.
        from: u32,
        /// As they were before a jump that needed another game.
        speed: Option<u32>,
        paused: bool,
        /// The viewer put the controls away.
        hidden: bool,
    },
    /// In a window, as someone else plays it: its launcher still adds to the file (`live_watch.rs`).
    Live,
    /// Unseen and as fast as it can, to keep its moments for others to go to, in the file that this timeline of
    /// its recording says.
    Unseen(PathBuf),
    /// Unseen, as one part of the run in `timeline`, with its pictures and sound sent to the launcher for a
    /// video (`video::Job::env`). With `frames`, only from the first of them to before the second: other games
    /// film the rest of the recording.
    Video { timeline: PathBuf, part: usize, frames: Option<(u32, u32)>, to: String },
}

/// Both use the same command pipe, bounded log and exit handling.
pub type ReplayGame = LinkedGame;

/// What a game that's told what to do through its pipe is for.
#[derive(Clone, Copy)]
enum Purpose {
    /// A room's run, of this generation.
    Link(u64),
    Watch,
    /// Someone else's run, as they play it.
    Live,
    /// `pc_watch::Preparer`'s, by its number.
    Prepare(u64),
    /// One recording of the run that this video is of, by the video's number and the recording's place.
    Video(u64, usize),
}

/// A linked PC game process: relays `lk` signalling and status lines on stdin/stdout as
/// `game::Game` does for the emulator.
pub struct LinkedGame {
    child: Arc<Mutex<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    exited: Receiver<()>,
    pub log: PathBuf,
}

impl LinkedGame {
    /// Hands the PC runner a signal from the other player's game.
    pub fn signal(&self, data: &serde_json::Value) {
        let line = format!("lk {}\n", serde_json::json!({ "signal": data }));
        if let Some(stdin) = self.stdin.lock().unwrap().as_mut() {
            let _ = stdin.write_all(line.as_bytes());
            let _ = stdin.flush();
        }
    }

    /// A live run: nothing more is added to its file.
    pub fn over(&self) {
        if let Some(stdin) = self.stdin.lock().unwrap().as_mut() {
            let _ = stdin.write_all(b"lk {\"over\":true}\n");
            let _ = stdin.flush();
        }
    }

    /// Leave the child available to the exit reporter throughout Stop.
    pub fn stop(&self, reason: &str) {
        self.stop_with_sleep(reason, std::thread::sleep);
    }

    fn stop_with_sleep(&self, reason: &str, sleep: impl Fn(Duration) + Send + 'static) {
        let line = format!("lk {}\n", serde_json::json!({ "stop": reason }));
        let mut input = self.stdin.lock().unwrap();
        if let Some(stdin) = input.as_mut() {
            let _ = stdin.write_all(line.as_bytes());
            let _ = stdin.flush();
        }
        if WINE {
            input.take(); // EOF backs up Stop even if the command wasn't delivered.
        }
        let child = self.child.clone();
        std::thread::spawn(move || wait_for_stop(&child, sleep));
    }

    /// At launcher shutdown the background threads are about to go away.
    pub fn wait_for_exit(&self) -> bool {
        self.exited.recv_timeout(Duration::from_secs(6)).is_ok()
    }
}

fn wait_for_runner(child: &Mutex<Child>) -> Option<ExitStatus> {
    loop {
        match child.lock().unwrap().try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => return Some(status),
            Err(_) => return None,
        }
        // A reset starts the game again after this.
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_stop(child: &Mutex<Child>, sleep: impl Fn(Duration)) {
    for _ in 0..50 {
        if !matches!(child.lock().unwrap().try_wait(), Ok(None)) {
            return;
        }
        sleep(Duration::from_millis(100));
    }
    let mut child = child.lock().unwrap();
    let _ = child.kill();
    let _ = child.wait();
}

const LINK_VARS: [&str; 26] = [
    "PODRACE_PC_LINK",
    "PODRACE_PC_SEAT",
    "PODRACE_PC_RUN",
    "PODRACE_PC_ME",
    "PODRACE_PC_PEER",
    "PODRACE_PC_DELAY",
    "PODRACE_PC_NAME_P1",
    "PODRACE_PC_NAME_P2",
    "PODRACE_PC_RECORD",
    // Nothing sets this one any more, but the runner still reads it.
    "PODRACE_PC_SKIP_INTRO",
    "PODRACE_PC_REPLAY",
    "PODRACE_PC_REPLAY_STATES",
    "PODRACE_PC_REPLAY_TIMELINE",
    "PODRACE_PC_REPLAY_LIVE",
    "PODRACE_PC_REPLAY_PART",
    "PODRACE_PC_REPLAY_PREPARE",
    "PODRACE_PC_REPLAY_FROM",
    "PODRACE_PC_REPLAY_SPEED",
    "PODRACE_PC_REPLAY_PAUSED",
    "PODRACE_PC_REPLAY_HIDDEN",
    "PODRACE_PC_REPLAY_SEEKED",
    "PODRACE_PC_DXVK_PASSED",
    "PODRACE_VIDEO",
    "PODRACE_VIDEO_RING",
    "PODRACE_PC_VIDEO_FROM",
    "PODRACE_PC_VIDEO_TO",
];

/// Switches that only `Launcher/pc/pair.py` uses, for scripted runs and faults made on purpose. One
/// left set on a player's PC must not reach their game.
fn test_only(var: &str) -> bool {
    var.starts_with("PODRACE_PC_TEST_")
        || matches!(
            var,
            "PODRACE_PC_REPLAY_CACHE"
                | "PODRACE_PC_SCRIPT"
                | "PODRACE_PC_TOUR"
                | "PODRACE_PC_ROOMS"
                | "PODRACE_PC_ROOM_FRAMES"
                | "PODRACE_PC_SYNCTEST"
        )
}

/// Whether the game that wrote this log could use DXVK. Asking takes a third of a second, so a reset doesn't ask again.
pub fn dxvk_passed(log: &Path) -> bool {
    std::fs::read(log).is_ok_and(|text| String::from_utf8_lossy(&text).contains("DXVK check passed"))
}

/// What to call a file for the game, which may be running in Wine.
pub fn game_path(path: &Path) -> Result<String, String> {
    let name = env_path(path, needs_wine(&find_runner()?));
    name.into_string().map_err(|name| format!("The game can't open {}.", name.to_string_lossy()))
}

fn env_path(path: &Path, wine: bool) -> OsString {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if wine {
        if let Some(text) = abs.to_str() {
            if text.starts_with('/') {
                return OsString::from(format!("Z:{}", text.replace('/', "\\")));
            }
        }
    }
    abs.into_os_string()
}

/// The PC runner executable: `$PODRACE_PC_RUNNER`, or `podrace-pc.exe` beside the launcher.
pub fn find_runner() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("PODRACE_PC_RUNNER").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!("PC runner {} doesn't exist.", path.display()));
    }
    let runner = std::env::current_exe()
        .map_err(|e| format!("Couldn't locate Podrace: {e}"))?
        .with_file_name("podrace-pc.exe");
    if !runner.is_file() || !runner.with_extension("dll").is_file() {
        return Err("Missing PC runner or DLL. Reinstall Podrace with its PC components.".into());
    }
    Ok(runner)
}

fn needs_wine(runner: &Path) -> bool {
    WINE && runner
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

fn configure_env(
    command: &mut Command,
    wine: bool,
    display: Display,
    controls: Option<&crate::pc_input::Controls>,
    mods: &[Mod],
    // What mod_files::stage made for those that the player added.
    mod_files: Option<&Path>,
    link: Option<&LinkPlan>,
    replay: Option<&ReplayPlan>,
) {
    if display.windowed || replay.is_some() {
        command.env("PODRACE_WINDOWED", "1");
    } else {
        command.env_remove("PODRACE_WINDOWED");
    }
    if display.borderless && !display.windowed && replay.is_none() {
        command.env("PODRACE_PC_BORDERLESS", "1");
    } else {
        command.env_remove("PODRACE_PC_BORDERLESS");
    }
    // A replay's window has controls in it, and stays as it is.
    let window = display.windowed && replay.is_none();
    let options = [
        ("PODRACE_PC_WINDOW_FRAMELESS", display.frameless.then_some(1)),
        ("PODRACE_PC_WINDOW_FILL", display.fill.then_some(1)),
        ("PODRACE_PC_WINDOW_PLACE", display.place),
    ];
    for (var, value) in options {
        match value.filter(|_| window) {
            Some(value) => command.env(var, value.to_string()),
            None => command.env_remove(var),
        };
    }
    match display.volume {
        Some(volume) => command.env("PODRACE_PC_VOLUME", volume.min(100).to_string()),
        None => command.env_remove("PODRACE_PC_VOLUME"),
    };
    command.env_remove("PODRACE_PC_RESOLUTION");
    for var in ["PODRACE_PC_INPUT", "PODRACE_PC_PADS", "PODRACE_PC_STICKS", "PODRACE_PC_DEAD_ZONES"] {
        command.env_remove(var);
    }
    if let Some(controls) = controls {
        command.env("PODRACE_PC_INPUT", controls.players.map(crate::pc_input::Player::encode).concat());
        command.env("PODRACE_PC_PADS", controls.players.map(crate::pc_input::Player::encode_automatic).join(","));
        if !controls.sticks.is_empty() {
            let sticks: Vec<_> = controls.sticks.iter().map(|(device, shape)| shape.encode(*device)).collect();
            command.env("PODRACE_PC_STICKS", sticks.join(";"));
        }
        if !controls.dead_zones.is_empty() {
            command.env("PODRACE_PC_DEAD_ZONES", crate::pc_stick::encode_dead_zones(&controls.dead_zones));
        }
    }
    if !WINE {
        // Left alone otherwise, so either variable still works from a command prompt.
        if let Some(hz) = display.refresh {
            command.env("PODRACE_PC_REFRESH", hz.to_string());
        }
        if !display.vsync {
            command.env("PODRACE_PC_VSYNC", "0");
        }
    } else {
        command.env("PODRACE_PC_VSYNC", if display.vsync { "1" } else { "0" });
    }
    if let Some((w, h)) = display.resolution.filter(|size| RESOLUTIONS.contains(size)) {
        command.env("PODRACE_PC_RESOLUTION", format!("{w}x{h}"));
    }
    let name = |m: &Mod| if m.added() { mod_files::staged_name(m) } else { m.id.clone() };
    if mods.is_empty() {
        command.env_remove("PODRACE_PC_MODS");
    } else {
        command.env("PODRACE_PC_MODS", mods.iter().map(name).collect::<Vec<_>>().join(","));
    }
    let options: Vec<_> =
        mods.iter().filter_map(|m| Some(format!("{}={}", name(m), m.options.encode(&m.set, crate::RoomMode::Pc)?))).collect();
    if options.is_empty() {
        command.env_remove("PODRACE_PC_MOD_OPTIONS");
    } else {
        command.env("PODRACE_PC_MOD_OPTIONS", options.join(","));
    }
    match mod_files {
        Some(folder) => command.env("PODRACE_PC_MOD_FILES", env_path(folder, wine)),
        None => command.env_remove("PODRACE_PC_MOD_FILES"),
    };
    for var in LINK_VARS {
        command.env_remove(var);
    }
    for (var, _) in std::env::vars_os() {
        if var.to_str().is_some_and(test_only) {
            command.env_remove(var);
        }
    }
    crate::input_window::ask(command);
    if let Some(names) = link.map(|p| &p.names).or(replay.map(|p| &p.names)) {
        command
            .env("PODRACE_PC_NAME_P1", &names[0])
            .env("PODRACE_PC_NAME_P2", &names[1]);
    }
    if let Some(plan) = link {
        command
            .env("PODRACE_PC_LINK", "1")
            .env("PODRACE_PC_SEAT", plan.seat.to_string())
            .env("PODRACE_PC_RUN", &plan.run)
            .env("PODRACE_PC_ME", &plan.me)
            .env("PODRACE_PC_PEER", &plan.peer)
            .env("PODRACE_PC_DELAY", plan.delay.to_string());
        if let Some(record) = &plan.record {
            command.env("PODRACE_PC_RECORD", env_path(record, wine));
        }
        if plan.dxvk_passed {
            command.env("PODRACE_PC_DXVK_PASSED", "1");
        }
    } else if let Some(plan) = replay {
        command.env("PODRACE_PC_REPLAY", env_path(&plan.path, wine));
        if plan.states {
            command.env("PODRACE_PC_REPLAY_STATES", "1");
        }
        match &plan.shown {
            Shown::Run { timeline, part, from, speed, paused, hidden } => {
                command
                    .env("PODRACE_PC_REPLAY_TIMELINE", env_path(timeline, wine))
                    .env("PODRACE_PC_REPLAY_PART", part.to_string());
                if *paused {
                    command.env("PODRACE_PC_REPLAY_PAUSED", "1");
                }
                if *hidden {
                    command.env("PODRACE_PC_REPLAY_HIDDEN", "1");
                }
                if let Some(speed) = speed {
                    command.env("PODRACE_PC_REPLAY_SPEED", speed.to_string());
                }
                if *from > 0 {
                    command
                        .env("PODRACE_PC_REPLAY_FROM", from.to_string())
                        .env("PODRACE_PC_REPLAY_SEEKED", "1");
                }
            }
            Shown::Live => _ = command.env("PODRACE_PC_REPLAY_LIVE", "1"),
            Shown::Unseen(timeline) => {
                command
                    .env("PODRACE_PC_REPLAY_PREPARE", "1")
                    .env("PODRACE_PC_REPLAY_TIMELINE", env_path(timeline, wine));
            }
            Shown::Video { timeline, part, frames, to } => {
                let (to, ring) = crate::video::env_parts(to);
                if let Some(ring) = ring {
                    command.env("PODRACE_VIDEO_RING", env_path(ring, wine));
                }
                command
                    .env("PODRACE_PC_REPLAY_TIMELINE", env_path(timeline, wine))
                    .env("PODRACE_PC_REPLAY_PART", part.to_string())
                    .env("PODRACE_VIDEO", to)
                    .env_remove("PODRACE_PC_VOLUME")
                    .env_remove(crate::input_window::PORT_VAR);
                if let Some((first, end)) = frames {
                    command.env("PODRACE_PC_VIDEO_FROM", first.to_string()).env("PODRACE_PC_VIDEO_TO", end.to_string());
                }
            }
        }
    }
}

/// The runner, reporting the controllers the game can read (crate::pc_pads).
pub fn pads_command(prefix: &Path, log: &Path) -> Result<Command, String> {
    let runner = find_runner()?;
    let mut command = if needs_wine(&runner) {
        // Looking for pads must not overwrite a previous game log.
        ensure_prefix(prefix, &log.with_file_name("pc-wineboot.log"))?;
        let mut command = wine_command(&runner, prefix);
        crate::gc_adapter::attach(&mut command);
        command
    } else {
        Command::new(&runner)
    };
    command.arg("--pads");
    Ok(command)
}

fn prepare_command(
    install: &Install,
    dir: &Path,
    prefix: &Path,
    log: &Path,
    display: Display,
    controls: Option<&crate::pc_input::Controls>,
    mods: &[Mod],
    link: Option<&LinkPlan>,
    replay: Option<&ReplayPlan>,
) -> Result<Command, String> {
    let runner = find_runner().map_err(|why| launch_error(log, why))?;
    check(&install.root).map_err(|e| launch_error(log, e.to_string()))?;
    let wine = needs_wine(&runner);
    let mut command = if wine {
        ensure_prefix(prefix, log)?;
        wine_command(&runner, prefix)
    } else {
        Command::new(&runner)
    };
    let added: Vec<&Mod> = mods.iter().filter(|m| m.added()).collect();
    let mod_files = mod_files::stage(&added).map_err(|why| launch_error(log, why))?;
    configure_env(
        &mut command,
        wine,
        display,
        controls,
        mods,
        mod_files.as_deref(),
        link,
        replay,
    );
    // A run being watched live hears more than Stop.
    if wine && replay.is_some_and(|plan| !matches!(plan.shown, Shown::Live)) {
        command.env("PODRACE_PC_LOCAL_PIPE", "1");
    } else {
        command.env_remove("PODRACE_PC_LOCAL_PIPE");
    }
    // Co-op loads the host's options so the two games stay the same. Music is output only, so each
    // PC still reads its own Music setting from the install.
    if link.is_some() {
        if let Some(path) = entry(&install.root, crate::pc_saves::OPTIONS) {
            command.env("PODRACE_PC_OPTIONS", env_path(&path, wine));
        } else {
            command.env_remove("PODRACE_PC_OPTIONS");
        }
    } else {
        command.env_remove("PODRACE_PC_OPTIONS");
    }
    // The runner writes the end of the run here itself if Podrace has closed by then. On Windows it
    // also puts a small minidump beside it when the game crashes or freezes.
    command.env("PODRACE_PC_LOG", env_path(log, wine));
    command.current_dir(dir);
    let timer = match (link, replay) {
        (_, Some(_)) => None,
        (Some(_), None) => Some("pc-coop"),
        (None, None) => Some("pc"),
    };
    Ok(crate::capture::wrap(command, display.obs_capture, timer.filter(|_| display.mangosplit)))
}

/// Starts the game solo from its own folder, as its shortcut does, or from a folder made for it with the saves in
/// `start`. `log` gets bounded output and
/// the process exit status. `record` is a replay file already holding its META and SAVES.
pub fn launch(
    install: &Install,
    start: Option<(PathBuf, crate::pc_saves::Saves)>,
    prefix: &Path,
    log: &Path,
    display: Display,
    controls: &crate::pc_input::Controls,
    mods: &[Mod],
    record: Option<PathBuf>,
    dxvk_passed: bool,
) -> Result<SoloGame, String> {
    if let Some((dir, saves)) = &start {
        crate::pc_saves::prepare(dir, install, saves)?;
        crate::pc_saves::mark(dir, crate::start_saves::Kept::Run).map_err(|e| format!("Couldn't mark your saves for recovery: {e}"))?;
    }
    let dir = start.map(|(dir, _)| dir);
    let log = &rotate_log(log);
    let mut command = prepare_command(
        install,
        dir.as_deref().unwrap_or(&install.root),
        prefix,
        log,
        display,
        Some(controls),
        mods,
        None,
        None,
    )?;
    if let Some(record) = &record {
        let wine = find_runner().map(|r| needs_wine(&r)).map_err(|why| launch_error(log, why))?;
        command.env("PODRACE_PC_RECORD", env_path(record, wine));
    }
    if dxvk_passed {
        command.env("PODRACE_PC_DXVK_PASSED", "1");
    }
    if WINE {
        crate::gc_adapter::attach(&mut command);
    }
    let mut game = spawn_solo(command, log)?;
    game.replay = record;
    game.dir = dir;
    Ok(game)
}

fn spawn_runner(command: &mut Command, log: &Path) -> Result<Child, String> {
    command.spawn().map_err(|e| {
        if !WINE {
            return format!("Couldn't start {EXE_NAME}: {e}");
        }
        let program = command.get_program().to_string_lossy();
        launch_error(log, format!("Couldn't start the PC runner with {program}: {e}"))
    })
}

pub(crate) fn spawn_solo(mut command: Command, log: &Path) -> Result<SoloGame, String> {
    let log_file = BoundedLog::create(log)
        .map_err(|e| format!("Couldn't write {}: {e}", log.display()))?;
    let log_file = Arc::new(Mutex::new(Some(log_file)));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_runner(&mut command, log)?;
    let mut pipes_done = Vec::new();
    let ended = Arc::new(Mutex::new(None));
    if let Some(stdout) = child.stdout.take() {
        pipes_done.push(drain_lines(stdout, log_file.clone(), {
            let ended = ended.clone();
            move |line| {
                if let Some(why) = ended_because(line) {
                    *ended.lock().unwrap() = Some(why);
                }
            }
        }));
    }
    if let Some(stderr) = child.stderr.take() {
        pipes_done.push(drain_pipe(stderr, log_file.clone()));
    }
    let exit = Arc::new((Mutex::new(SoloExit::default()), Condvar::new()));
    {
        let exit = exit.clone();
        std::thread::spawn(move || {
            let status = child.wait().map_err(|e| e.kind());
            exit.0.lock().unwrap().exiting = true;
            // Wine's services can hold the pipes open past exit, and a reset doesn't wait for that.
            // Drain here so the window's thread never stalls on try_wait.
            let grace = match status {
                Ok(status) if status.code() == Some(RESET_CODE) => RESET_GRACE,
                _ => DRAIN_GRACE,
            };
            drain_until(&pipes_done, grace);
            finish_log(&log_file, status.ok().as_ref());
            let notify = {
                let mut state = exit.0.lock().unwrap();
                state.done = Some(status);
                exit.1.notify_all();
                state.notify.take()
            };
            if let Some((events, wake)) = notify {
                let _ = events.send(Event::PcSoloExited);
                wake();
            }
        });
    }
    Ok(SoloGame {
        log: log.to_path_buf(),
        replay: None,
        dir: None,
        exit,
        ended,
    })
}

/// Starts the game in link mode for a room run from `run_dir` with `saves`, the host's
/// (crate::pc_saves), piping stdin/stdout to relay `lk` lines.
pub fn launch_link(
    install: &Install,
    run_dir: &Path,
    saves: &crate::pc_saves::Saves,
    prefix: &Path,
    log: &Path,
    display: Display,
    controls: &crate::pc_input::Controls,
    plan: &LinkPlan,
    generation: u64,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<LinkedGame, String> {
    crate::pc_saves::prepare(run_dir, install, saves)?;
    let log = &rotate_log(log);
    let mut command = prepare_command(
        install,
        run_dir,
        prefix,
        log,
        display,
        Some(controls),
        &plan.mods,
        Some(plan),
        None,
    )?;
    if plan.seat == 0 {
        crate::pc_saves::mark(run_dir, plan.kept)
            .map_err(|e| format!("Couldn't mark your co-op saves for recovery: {e}"))?;
    }
    if WINE {
        crate::gc_adapter::attach(&mut command);
    }
    spawn_link(command, log, generation, events, wake)
}

/// Starts the PC game in replay playback mode from an isolated `playback_dir` holding only the
/// replay's recorded saves, never touching the player's install or co-op saves.
pub fn launch_replay(
    install: &Install,
    playback_dir: &Path,
    saves: &crate::pc_saves::Saves,
    prefix: &Path,
    log: &Path,
    display: Display,
    plan: &ReplayPlan,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<ReplayGame, String> {
    let log = &rotate_log(log);
    replay_command(install, playback_dir, saves, prefix, log, display, plan)
        .and_then(|command| {
            let purpose = if plan.shown == Shown::Live { Purpose::Live } else { Purpose::Watch };
            spawn_protocol(command, log, purpose, events, wake)
        })
        .inspect_err(|_| crate::pc_saves::cleanup(playback_dir))
}

/// The same for a game that nobody sees (`pc_watch::Preparer`).
pub fn launch_unseen(
    install: &Install,
    dir: &Path,
    saves: &crate::pc_saves::Saves,
    prefix: &Path,
    log: &Path,
    display: Display,
    plan: &ReplayPlan,
    id: u64,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<ReplayGame, String> {
    replay_command(install, dir, saves, prefix, log, display, plan)
        .and_then(|command| spawn_protocol(command, log, Purpose::Prepare(id), events, wake))
        .inspect_err(|_| crate::pc_saves::cleanup(dir))
}

/// The same for one that plays a recording for a video (`pc_watch::Run::film`).
pub fn launch_video(
    install: &Install,
    dir: &Path,
    saves: &crate::pc_saves::Saves,
    prefix: &Path,
    log: &Path,
    display: Display,
    plan: &ReplayPlan,
    (number, part): (u64, usize),
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<ReplayGame, String> {
    let game = replay_command(install, dir, saves, prefix, log, display, plan)
        .and_then(|command| spawn_protocol(command, log, Purpose::Video(number, part), events, wake))
        .inspect_err(|_| crate::pc_saves::cleanup(dir))?;
    #[cfg(target_os = "linux")]
    if let Shown::Video { to, .. } = &plan.shown {
        let to = crate::video::env_parts(to).0.to_owned();
        std::thread::spawn(move || {
            // It is there a moment after its runner, or longer if Wine has to start first.
            for _ in 0..600 {
                if crate::background::game_gives_way(EXE_NAME, "PODRACE_VIDEO", &to) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
    }
    Ok(game)
}

fn replay_command(
    install: &Install,
    playback_dir: &Path,
    saves: &crate::pc_saves::Saves,
    prefix: &Path,
    log: &Path,
    display: Display,
    plan: &ReplayPlan,
) -> Result<Command, String> {
    crate::pc_saves::prepare(playback_dir, install, saves)?;
    prepare_command(
        install,
        playback_dir,
        prefix,
        log,
        display,
        None,
        &plan.mods,
        None,
        Some(plan),
    )
}

#[cfg(test)]
pub(crate) fn spawn_replay(
    command: Command,
    log: &Path,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<ReplayGame, String> {
    spawn_protocol(command, log, Purpose::Watch, events, wake)
}

pub(crate) fn spawn_link(
    command: Command,
    log: &Path,
    generation: u64,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<LinkedGame, String> {
    spawn_protocol(command, log, Purpose::Link(generation), events, wake)
}

/// Only room signals carry a generation. Replay and room statuses use separate events.
fn spawn_protocol(
    mut command: Command,
    log: &Path,
    purpose: Purpose,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<LinkedGame, String> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        // The game is as its runner is.
        if matches!(purpose, Purpose::Video(..)) {
            crate::background::gives_way(&mut command);
        }
    }
    let file = match BoundedLog::create(log) {
        Ok(file) => Some(file),
        Err(e) if WINE => return Err(format!("Couldn't write {}: {e}", log.display())),
        Err(_) => None,
    };
    let log_file = Arc::new(Mutex::new(file));
    let mut child = spawn_runner(&mut command, log)?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let stdin = Mutex::new(child.stdin.take());
    let child = Arc::new(Mutex::new(child));
    let stderr_done = drain_pipe(stderr, log_file.clone());
    let (done, stdout_done) = mpsc::channel();
    let (finished, exited) = mpsc::channel();
    {
        let events = events.clone();
        let wake = wake.clone();
        let log_file = log_file.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            while let Ok(Some(line)) = read_lossy_line(&mut reader, &mut buf) {
                let message = line.strip_prefix("lk ").map(serde_json::from_str::<serde_json::Value>);
                let mut log = log_file.lock().unwrap();
                // Never forward a late status from a retired replay to a newer one.
                if WINE && log.is_none() {
                    break;
                }
                let value = match message {
                    Some(Ok(value)) => value,
                    Some(Err(_)) if matches!(purpose, Purpose::Link(_)) => continue,
                    _ => serde_json::Value::Null,
                };
                if let (Purpose::Link(id), Some(signal)) = (purpose, value.get("signal")) {
                    // Signalling can carry addresses and session keys; keep it out of logs.
                    let _ = events.send(Event::GameSignal(id, signal.clone()));
                    drop(log);
                    wake();
                    continue;
                }
                if let Some(file) = log.as_mut() {
                    file.write_line(&line);
                }
                if let Some(status) = value.get("status").and_then(|s| s.as_str()) {
                    let detail = value
                        .get("detail")
                        .and_then(|d| d.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let event = match purpose {
                        Purpose::Link(id) => Event::GameStatus(game::Kind::Link(id), status.to_string(), detail),
                        Purpose::Watch => Event::PcReplayStatus(status.to_string(), detail),
                        Purpose::Live => Event::LiveStatus(status.to_string(), detail),
                        Purpose::Prepare(id) => Event::PcPrepareStatus(id, status.to_string(), detail),
                        Purpose::Video(number, part) => Event::PcVideoStatus(number, part, status.to_string(), detail),
                    };
                    let _ = events.send(event);
                    drop(log);
                    wake();
                }
            }
            let _ = done.send(());
        });
    }
    {
        let child = child.clone();
        std::thread::spawn(move || {
            // EOF can precede exit, or Wine services can hold both pipes open
            // long after exit. Wait on the child independently of either pipe.
            let status = wait_for_runner(&child);
            if WINE {
                drain_until_exit(&[stdout_done, stderr_done]);
            } else {
                let _ = stdout_done.recv();
                let _ = stderr_done.recv_timeout(DRAIN_GRACE);
            }
            finish_log(&log_file, status.as_ref());
            let _ = finished.send(());
            let code = status.and_then(|s| s.code());
            let event = match purpose {
                Purpose::Link(id) => Event::GameExited(game::Kind::Link(id), code),
                Purpose::Watch => Event::PcReplayExited(code),
                Purpose::Live => Event::LiveExited(code),
                Purpose::Prepare(id) => Event::PcPrepareExited(id),
                Purpose::Video(number, part) => Event::PcVideoExited(number, part, code),
            };
            let _ = events.send(event);
            wake();
        });
    }
    Ok(LinkedGame {
        child,
        stdin,
        exited,
        log: log.to_path_buf(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::fs::File;

    const WINDOWED_768P: Display = Display {
        volume: None,
        wayland: false,
        borderless: false,
        frameless: false,
        fill: false,
        place: None,
        windowed: true,
        resolution: Some((1024, 768)),
        refresh: None,
        vsync: true,
        obs_capture: false,
        mangosplit: false,
    };

    fn fixture(exe: &[u8], data: bool) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("LEGOSTARWARS.EXE"), exe).unwrap();
        if data {
            std::fs::create_dir(dir.path().join("LEGO_DATA")).unwrap();
            std::fs::write(dir.path().join("binkw32.dll"), b"").unwrap();
        }
        let sha = format!("{:x}", Sha256::digest(exe));
        (dir, sha)
    }

    #[test]
    fn finds_the_exe_in_any_case_from_the_folder_or_the_file() {
        let (dir, sha) = fixture(b"jp", true);
        let install = check_against(dir.path(), &sha).unwrap();
        assert_eq!(install.root, dir.path());
        assert!(named(&install.exe, EXE_NAME));
        assert_eq!(check_against(&install.exe, &sha).unwrap(), install);
    }

    #[test]
    fn another_build_is_unsupported() {
        let (dir, _) = fixture(b"securom", true);
        assert!(matches!(
            check_against(dir.path(), JP_SHA256),
            Err(InstallError::Unsupported(_))
        ));
    }

    #[test]
    fn missing_data_is_named() {
        let (dir, sha) = fixture(b"jp", false);
        assert_eq!(
            check_against(dir.path(), &sha),
            Err(InstallError::Incomplete(vec![
                "lego_data".into(),
                "binkw32.dll".into()
            ]))
        );
    }

    #[test]
    fn a_folder_without_the_game_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            check_against(dir.path(), JP_SHA256),
            Err(InstallError::NotFound(_))
        ));
    }

    fn shipped(id: &str) -> Mod {
        Mod { id: id.into(), ..Default::default() }
    }

    #[test]
    fn solo_env_clears_link_vars_and_keeps_display_and_input() {
        let players = std::array::from_fn(crate::pc_input::defaults);
        let controls = crate::pc_input::Controls { players, sticks: Default::default(), dead_zones: Default::default() };
        let mut command = Command::new("podrace-pc.exe");
        let mut mods = [shipped("baby-menu"), shipped("moon")];
        mods[1].file = Some("moon.zip".into());
        mods[1].hash = "0011223344556677".into();
        let options = r#"[{"id":"n","name":"N","type":"number","min":0,"max":999,"default":5}]"#;
        for (module, n) in mods.iter_mut().zip([5, 258]) {
            module.options = serde_json::from_str(options).unwrap();
            module.set = [("n".to_string(), crate::mod_options::Value::Number(n))].into();
        }
        configure_env(&mut command, false, WINDOWED_768P, Some(&controls), &mods, Some(Path::new("staged")), None, None);
        let env = |command: &Command, key: &str| {
            command
                .get_envs()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        assert_eq!(env(&command, "PODRACE_WINDOWED"), Some(Some("1".into())));
        assert_eq!(env(&command, "PODRACE_PC_RESOLUTION"), Some(Some("1024x768".into())));
        assert_eq!(
            env(&command, "PODRACE_PC_INPUT"),
            Some(Some(players.map(crate::pc_input::Player::encode).concat()))
        );
        assert_eq!(
            env(&command, "PODRACE_PC_MODS"),
            Some(Some("baby-menu,moon@0011223344556677".into()))
        );
        assert_eq!(
            env(&command, "PODRACE_PC_MOD_OPTIONS"),
            Some(Some("moon@0011223344556677=02010000".into())),
            "only of the one that isn't at its defaults"
        );
        let files = env(&command, "PODRACE_PC_MOD_FILES").flatten().unwrap();
        assert!(Path::new(&files).is_absolute() && files.ends_with("staged"), "{files}");
        for var in LINK_VARS {
            assert_eq!(env(&command, var), Some(None), "{var} should be cleared for solo");
        }
        assert!(test_only("PODRACE_PC_TEST_DESYNC") && test_only("PODRACE_PC_SCRIPT"));
        assert!(!test_only("PODRACE_PC_STOCK") && !test_only("PODRACE_PC_REFRESH"));
        configure_env(&mut command, false, Display::default(), Some(&controls), &[], None, None, None);
        assert_eq!(env(&command, "PODRACE_PC_MODS"), Some(None));
        assert_eq!(env(&command, "PODRACE_PC_MOD_OPTIONS"), Some(None));
        assert_eq!(env(&command, "PODRACE_PC_MOD_FILES"), Some(None));
    }

    // The fake PC runner is a shell script.
    #[cfg(unix)]
    #[test]
    fn link_runner_receives_env_relays_lk_lines_without_logging_signals_and_stops() {
        use std::sync::mpsc;

        let dir = tempfile::tempdir().unwrap();
        let fake_runner = dir.path().join("fake-pc-runner.sh");
        let inbox_file = dir.path().join("stdin.txt");
        let log = dir.path().join("pc-run.log");
        std::fs::write(
            &fake_runner,
            format!(
                "#!/bin/sh\n\
                 printf 'LINK=%s SEAT=%s RUN=%s ME=%s PEER=%s DELAY=%s WIN=%s RES=%s IN=%s MODS=%s NAMES=%s,%s\\n' \\\n\
                   \"$PODRACE_PC_LINK\" \"$PODRACE_PC_SEAT\" \"$PODRACE_PC_RUN\" \\\n\
                   \"$PODRACE_PC_ME\" \"$PODRACE_PC_PEER\" \"$PODRACE_PC_DELAY\" \\\n\
                   \"$PODRACE_WINDOWED\" \"$PODRACE_PC_RESOLUTION\" \"$PODRACE_PC_INPUT\" \\\n\
                   \"$PODRACE_PC_MODS\" \"$PODRACE_PC_NAME_P1\" \"$PODRACE_PC_NAME_P2\"\n\
                 printf 'lk {{\"status\":\"connecting\",\"detail\":\"udp\"}}\\n'\n\
                 printf 'lk {{\"signal\":{{\"addr\":\"198.51.100.1:5000\",\"secret\":\"top-secret\"}}}}\\n'\n\
                 printf 'lk {{\"status\":\"playing\"}}\\n'\n\
                 while IFS= read -r line; do\n\
                   printf '%s\\n' \"$line\" >> \"{}\"\n\
                   case \"$line\" in\n\
                     *'\"stop\"'*) printf 'lk {{\"status\":\"ended\",\"detail\":\"stopped\"}}\\n'; exit 0 ;;\n\
                   esac\n\
                 done\n",
                inbox_file.display()
            ),
        )
        .unwrap();

        let players = std::array::from_fn(crate::pc_input::defaults);
        let controls = crate::pc_input::Controls { players, sticks: Default::default(), dead_zones: Default::default() };
        let plan = LinkPlan {
            seat: 1,
            run: "run-42".into(),
            me: "me-1111".into(),
            peer: "peer-2222".into(),
            delay: 3,
            names: ["Ada".into(), "Bo".into()],
            mods: vec![shipped("baby-menu"), shipped("other")],
            dxvk_passed: false,
            kept: crate::start_saves::Kept::Own,
            record: None,
        };
        let mut command = Command::new("/bin/sh");
        command.arg(&fake_runner);
        configure_env(
            &mut command,
            false,
            WINDOWED_768P,
            Some(&controls),
            &plan.mods,
            None,
            Some(&plan),
            None,
        );

        let (tx, rx) = mpsc::channel();
        let game = spawn_link(command, &log, 7, tx, Arc::new(|| {})).unwrap();

        let mut statuses = Vec::new();
        let mut signals = Vec::new();
        let mut sent_peer_signal = false;
        let mut exited = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while exited.is_none() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left).unwrap() {
                Event::GameSignal(7, data) => signals.push(data),
                Event::GameStatus(game::Kind::Link(7), status, detail) => {
                    if status == "playing" && !sent_peer_signal {
                        sent_peer_signal = true;
                        game.signal(&serde_json::json!({"addr": "203.0.113.2:6000"}));
                        game.stop("stopped");
                    }
                    statuses.push((status, detail));
                }
                Event::GameExited(game::Kind::Link(7), code) => exited = Some(code),
                _ => {}
            }
        }

        assert_eq!(exited, Some(Some(0)));
        assert_eq!(
            signals,
            vec![serde_json::json!({"addr": "198.51.100.1:5000", "secret": "top-secret"})]
        );
        assert_eq!(
            statuses,
            vec![
                ("connecting".into(), "udp".into()),
                ("playing".into(), String::new()),
                ("ended".into(), "stopped".into()),
            ]
        );

        let log_text = std::fs::read_to_string(&log).unwrap();
        let expected_in = players.map(crate::pc_input::Player::encode).concat();
        assert!(
            log_text.contains(&format!(
                "LINK=1 SEAT=1 RUN=run-42 ME=me-1111 PEER=peer-2222 DELAY=3 WIN=1 RES=1024x768 IN={expected_in} MODS=baby-menu,other NAMES=Ada,Bo\n"
            )),
            "unexpected log:\n{log_text}"
        );
        assert!(log_text.contains(r#"lk {"status":"playing"}"#));
        assert!(
            !log_text.contains("top-secret") && !log_text.contains("198.51.100.1"),
            "signal leaked into log:\n{log_text}"
        );

        let received = std::fs::read_to_string(&inbox_file).unwrap();
        let lines: Vec<&str> = received.lines().collect();
        assert_eq!(lines.len(), 2, "expected signal and stop lines: {received:?}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(lines[0].strip_prefix("lk ").unwrap())
                .unwrap(),
            serde_json::json!({"signal": {"addr": "203.0.113.2:6000"}})
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(lines[1].strip_prefix("lk ").unwrap())
                .unwrap(),
            serde_json::json!({"stop": "stopped"})
        );
    }

    #[cfg(unix)]
    #[test]
    fn stop_kills_pc_runner_that_closes_stdout_before_exiting() {
        use std::sync::mpsc;

        let dir = tempfile::tempdir().unwrap();
        let fake_runner = dir.path().join("hang-runner.sh");
        let log = dir.path().join("pc-hang.log");
        std::fs::write(
            &fake_runner,
            "#!/bin/sh\nexec 1>&-\nprintf 'stdout closed\\n' >&2\nexec sleep 9\n",
        )
        .unwrap();

        let (tx, rx) = mpsc::channel();
        let mut command = Command::new("/bin/sh");
        command.arg(&fake_runner);
        let game = spawn_link(command, &log, 3, tx, Arc::new(|| {})).unwrap();
        let start = std::time::Instant::now();
        while !std::fs::read_to_string(&game.log)
            .unwrap_or_default()
            .contains("stdout closed")
        {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(10));
        }
        // Check the full grace period without making the hung child wait it out.
        let (ticks, waits) = mpsc::channel();
        game.stop_with_sleep("stopped", move |duration| ticks.send(duration).unwrap());
        let result = rx.recv_timeout(Duration::from_secs(7));
        assert!(matches!(result, Ok(Event::GameExited(game::Kind::Link(3), None))));
        assert!(waits.try_iter().eq([Duration::from_millis(100); 50]));
    }

    // The path is one only Linux has.
    #[cfg(unix)]
    #[test]
    fn replay_env_sets_podrace_pc_replay_clears_link_and_input_and_maps_wine_paths() {
        let mut command = Command::new("podrace-pc.exe");
        let mut plan = ReplayPlan {
            path: PathBuf::from("/tmp/example.podrace-pc"),
            names: ["Ada".into(), "Bo".into()],
            mods: vec![shipped("baby-menu"), shipped("other")],
            states: false,
            shown: Shown::Unseen("/tmp/a.txt".into()),
        };
        let configure = |command: &mut Command, plan: &ReplayPlan| {
            configure_env(command, true, WINDOWED_768P, None, &plan.mods, None, None, Some(plan));
        };
        configure(&mut command, &plan);
        let env = |command: &Command, key: &str| {
            command
                .get_envs()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        assert_eq!(
            env(&command, "PODRACE_PC_REPLAY"),
            Some(Some("Z:\\tmp\\example.podrace-pc".into()))
        );
        assert_eq!(
            env(&command, "PODRACE_PC_MODS"),
            Some(Some("baby-menu,other".into()))
        );
        assert_eq!(env(&command, "PODRACE_PC_NAME_P1"), Some(Some("Ada".into())));
        assert_eq!(env(&command, "PODRACE_PC_NAME_P2"), Some(Some("Bo".into())));
        assert_eq!(env(&command, "PODRACE_PC_INPUT"), Some(None));
        assert_eq!(env(&command, "PODRACE_PC_LINK"), Some(None));
        assert_eq!(env(&command, "PODRACE_PC_RECORD"), Some(None));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_STATES"), Some(None));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_PREPARE"), Some(Some("1".into())));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_TIMELINE"), Some(Some("Z:\\tmp\\a.txt".into())));
        plan.states = true;
        let run = |from| Shown::Run { timeline: "/tmp/timeline.txt".into(), part: 1, from, speed: Some(3), paused: true, hidden: true };
        plan.shown = run(1800);
        configure(&mut command, &plan);
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_STATES"), Some(Some("1".into())));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_FROM"), Some(Some("1800".into())));
        // Even a jump to the first frame of a different segment must stay unverified.
        plan.shown = run(1);
        configure(&mut command, &plan);
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_SEEKED"), Some(Some("1".into())));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_PREPARE"), Some(None));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_TIMELINE"), Some(Some("Z:\\tmp\\timeline.txt".into())));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_PART"), Some(Some("1".into())));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_SPEED"), Some(Some("3".into())));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_PAUSED"), Some(Some("1".into())));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_HIDDEN"), Some(Some("1".into())));
        // A video's game may have only a share of its recording to film. It is told nothing of the above.
        let (timeline, to) = ("/tmp/timeline.txt".into(), "5000:1920x1080".to_owned());
        plan.shown = Shown::Video { timeline, part: 1, frames: Some((3601, 7201)), to };
        configure(&mut command, &plan);
        assert_eq!(env(&command, "PODRACE_VIDEO"), Some(Some("5000:1920x1080".into())));
        assert_eq!(env(&command, "PODRACE_PC_VIDEO_FROM"), Some(Some("3601".into())));
        assert_eq!(env(&command, "PODRACE_PC_VIDEO_TO"), Some(Some("7201".into())));
        assert_eq!(env(&command, "PODRACE_PC_REPLAY_FROM"), Some(None));
    }

    #[cfg(unix)]
    #[test]
    fn replay_runner_relays_progress_mismatch_and_end_events() {
        use std::sync::mpsc;

        let dir = tempfile::tempdir().unwrap();
        let fake_runner = dir.path().join("fake-replay.sh");
        let log = dir.path().join("pc-replay.log");
        std::fs::write(
            &fake_runner,
            "#!/bin/sh\n\
             printf 'lk {\"status\":\"playing\",\"detail\":\"60/120\"}\\n'\n\
             printf 'lk {\"status\":\"mismatch\",\"detail\":\"Frame 90 differed (expected 11111111, got 22222222)\"}\\n'\n\
             printf 'lk {\"status\":\"ended\",\"detail\":\"hash mismatch at frame 90\"}\\n'\n\
             exit 5\n",
        )
        .unwrap();

        let (tx, rx) = mpsc::channel();
        let mut command = Command::new("/bin/sh");
        command.arg(&fake_runner);
        let _game = spawn_replay(command, &log, tx, Arc::new(|| {})).unwrap();
        let mut statuses = Vec::new();
        let mut exit_code = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while exit_code.is_none() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left).unwrap() {
                Event::PcReplayStatus(status, detail) => statuses.push((status, detail)),
                Event::PcReplayExited(code) => exit_code = Some(code),
                _ => {}
            }
        }
        assert_eq!(exit_code, Some(Some(5)));
        assert_eq!(
            statuses,
            vec![
                ("playing".into(), "60/120".into()),
                (
                    "mismatch".into(),
                    "Frame 90 differed (expected 11111111, got 22222222)".into()
                ),
                ("ended".into(), "hash mismatch at frame 90".into()),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn wine_log_counts_repeats_before_the_next_line_and_exit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pc-game.log");
        let mut log = BoundedLog::with_limit(File::create(&path).unwrap(), 240);
        for _ in 0..5000 {
            log.write_line("err:   Presenter: VK_ERROR_SURFACE_LOST_KHR");
        }
        log.write_line("useful detail");
        log.write_line("useful detail");
        log.write_footer("exit");
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "err:   Presenter: VK_ERROR_SURFACE_LOST_KHR\n[Podrace] repeated 4999 more times\n\
             useful detail\n[Podrace] repeated 1 more time\nexit\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn wineboot_failure_and_unwritable_prefix_leave_a_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("pc-game.log");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo missing-component >&2; exit 1"]);
        let why = init_wine(command, &log, WINEBOOT_LIMIT).unwrap_err();
        assert!(why.contains(log.to_str().unwrap()));
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("missing-component") && text.contains("exited with code 1"));
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo stuck >&2; exec sleep 30"]);
        let started = std::time::Instant::now();
        let why = init_wine(command, &log, Duration::from_millis(300)).unwrap_err();
        assert!(why.contains("too long") && why.contains(log.to_str().unwrap()));
        assert!(started.elapsed() < Duration::from_secs(10));
        let prefix = dir.path().join("not-a-folder");
        std::fs::write(&prefix, "").unwrap();
        let why = ensure_prefix(&prefix, &log).unwrap_err();
        assert!(why.contains(log.to_str().unwrap()));
        assert!(std::fs::read_to_string(&log).unwrap().contains("Couldn't create the Wine folder"));
    }

    #[cfg(unix)]
    #[test]
    fn solo_exit_is_reported_and_finishes_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pc-game.log");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo finished >&2"]);
        let mut game = spawn_solo(command, &path).unwrap();
        let (tx, rx) = mpsc::channel();
        game.notify_on_exit(tx, Arc::new(|| {}));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Event::PcSoloExited)));
        assert!(game.try_wait().unwrap().unwrap().success());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("finished\n[Podrace] process exited with code 0"));
    }

    #[cfg(unix)]
    #[test]
    fn wine_spawn_error_has_a_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pc-game.log");
        let error = spawn_solo(Command::new(dir.path().join("missing-wine")), &path)
            .err()
            .unwrap();
        assert!(error.contains(path.to_str().unwrap()), "{error}");
        assert!(std::fs::read_to_string(path).unwrap().contains("missing-wine"));
    }

    #[cfg(unix)]
    #[test]
    fn wine_replay_stop_also_closes_the_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("pc-replay.log");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "read -r line && ! read -r more && echo finished >&2"]);
        let (tx, rx) = mpsc::channel();
        let game = spawn_replay(command, &log, tx, Arc::new(|| {})).unwrap();
        game.stop("closed");
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(Event::PcReplayExited(Some(0)))
        ));
        assert!(std::fs::read_to_string(log).unwrap().contains("finished"));
    }

    #[cfg(unix)]
    #[test]
    fn wine_service_holding_stdout_does_not_delay_exiting() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("pc-run.log");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 3 & exit 7"]);
        let (tx, rx) = mpsc::channel();
        let game = spawn_link(command, &log, 9, tx, Arc::new(|| {})).unwrap();
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(Event::GameExited(game::Kind::Link(9), Some(7)))
        ));
        assert!(game.wait_for_exit());
    }

    #[test]
    fn bounded_log_caps_body_and_keeps_exit_footer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bounded.log");
        let mut log = BoundedLog::with_limit(File::create(&path).unwrap(), 40);
        log.write_line("first line");
        log.write_line("second line");
        log.write_line("this line pushes past the cap and must be suppressed");
        log.write_line("also suppressed");
        log.write_footer("[Podrace] process exited with code 42");
        drop(log);

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("first line\nsecond line\n"));
        assert!(!text.contains("also suppressed"));
        assert!(text.contains("log limit reached (40 bytes)"));
        assert!(text.ends_with("[Podrace] process exited with code 42\n"));
    }

    #[test]
    fn a_full_log_still_says_how_the_game_crashed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bounded.log");
        let mut log = BoundedLog::with_limit(File::create(&path).unwrap(), 1000);
        log.write_line(&"x".repeat(2000));
        log.write_line("Podrace PC: stats");
        for _ in 0..100 {
            log.write_line("Podrace PC: crash: access violation");
        }
        log.write_line("Podrace PC: summary (window closed)");
        drop(log);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.contains("summary"), WINE);
        assert!(!text.contains("stats"));
        assert_eq!(text.matches("crash: access violation").count(), if WINE { 1 } else { 3 });
    }

    #[test]
    fn keeps_the_logs_of_earlier_runs_and_prunes_the_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("pc-game.log");
        std::fs::write(dir.path().join("pc-game.notes.log"), "mine").unwrap();
        std::fs::write(dir.path().join("pc-run.1.log"), "co-op").unwrap();
        for run in 1..=14 {
            assert_eq!(rotate_log(&log), log);
            assert!(!log.exists() && !log.with_extension("dmp").exists());
            std::fs::write(&log, format!("run {run}")).unwrap();
            if run % 2 == 1 {
                std::fs::write(log.with_extension("dmp"), "dump").unwrap();
            }
        }
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).ok();
        assert_eq!(read("pc-game.log").as_deref(), Some("run 14"));
        assert_eq!(read("pc-game.13.log").as_deref(), Some("run 13"));
        assert_eq!(read("pc-game.13.dmp").as_deref(), Some("dump"));
        assert_eq!(read("pc-game.4.log").as_deref(), Some("run 4"));
        assert_eq!(read("pc-game.3.log"), None);
        assert_eq!(read("pc-game.3.dmp"), None);
        assert_eq!(read("pc-game.notes.log").as_deref(), Some("mine"));
        assert_eq!(read("pc-run.1.log").as_deref(), Some("co-op"));
        // This run's, ten earlier, their five dumps and the co-op one.
        assert_eq!(log_files(dir.path()).len(), 17);
    }

    #[cfg(windows)]
    #[test]
    fn a_log_held_open_costs_nothing() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("pc-game.log");
        std::fs::write(&log, "run 1").unwrap();
        // Shared for reading only: it can be copied, not renamed or written.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&log).unwrap();
        let this_run = rotate_log(&log);
        assert_eq!(this_run, dir.path().join("pc-game.2.log"));
        drop(BoundedLog::create(&this_run).unwrap());
        assert_eq!(std::fs::read_to_string(dir.path().join("pc-game.1.log")).unwrap(), "run 1");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "run 1");
        drop(held);
        // Podrace's own handles let it move.
        let live = BoundedLog::create(&log).unwrap();
        assert_eq!(rotate_log(&log), log);
        assert!(dir.path().join("pc-game.3.log").is_file());
        drop(live);
    }

    #[cfg(windows)]
    #[test]
    fn display_env_only_says_what_differs_from_the_default() {
        let env = |display: Display, key: &str| {
            let mut command = Command::new("podrace-pc.exe");
            configure_env(&mut command, false, display, None, &[], None, None, None);
            let value = command.get_envs().find(|(k, _)| *k == key);
            value.and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        let automatic = crate::settings::Settings::default().pc_display();
        assert_eq!(env(automatic, "PODRACE_PC_VSYNC"), None);
        assert_eq!(env(automatic, "PODRACE_PC_REFRESH"), None);
        assert_eq!(env(automatic, "PODRACE_PC_DXVK"), None);
        let chosen = Display { vsync: false, refresh: Some(120), ..automatic };
        assert_eq!(env(chosen, "PODRACE_PC_VSYNC").as_deref(), Some("0"));
        assert_eq!(env(chosen, "PODRACE_PC_REFRESH").as_deref(), Some("120"));
    }

    #[test]
    fn replay_always_opens_windowed() {
        let mut command = Command::new("podrace-pc.exe");
        let fullscreen = Display {
            borderless: true,
            frameless: true,
            fill: true,
            place: Some(3),
            windowed: false,
            obs_capture: false,
            mangosplit: false,
            resolution: Some((1280, 720)),
            refresh: None,
            vsync: true,
            volume: None,
            wayland: false,
        };
        let plan = ReplayPlan {
            path: PathBuf::from("run.podrace-pc"),
            names: Default::default(),
            mods: Vec::new(),
            states: false,
            shown: Shown::Unseen("run.txt".into()),
        };
        configure_env(&mut command, false, fullscreen, None, &[], None, None, Some(&plan));
        let windowed = command
            .get_envs()
            .find(|(k, _)| *k == "PODRACE_WINDOWED")
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        assert_eq!(windowed.as_deref(), Some("1"));

        let borderless = |display: Display, replay: Option<&ReplayPlan>| {
            let mut command = Command::new("podrace-pc.exe");
            configure_env(&mut command, false, display, None, &[], None, None, replay);
            let value = command.get_envs().find(|(k, _)| *k == "PODRACE_PC_BORDERLESS").and_then(|(_, v)| v);
            value.is_some()
        };
        assert!(borderless(fullscreen, None));
        assert!(!borderless(fullscreen, Some(&plan)));
        assert!(!borderless(Display { windowed: true, ..fullscreen }, None));

        let window = |display: Display, replay: Option<&ReplayPlan>| {
            let mut command = Command::new("podrace-pc.exe");
            configure_env(&mut command, false, display, None, &[], None, None, replay);
            ["FRAMELESS", "FILL", "PLACE"].map(|name| {
                let name = format!("PODRACE_PC_WINDOW_{name}");
                let value = command.get_envs().find(|(k, _)| *k == name.as_str()).and_then(|(_, v)| v);
                value.map(|v| v.to_string_lossy().into_owned())
            })
        };
        let windowed = Display { windowed: true, ..fullscreen };
        assert_eq!(window(windowed, None), ["1", "1", "3"].map(|v| Some(v.to_owned())));
        assert_eq!(window(fullscreen, None), [None, None, None]);
        assert_eq!(window(windowed, Some(&plan)), [None, None, None]);
    }

    #[test]
    fn the_game_gets_every_calibration() {
        let mut settings = crate::settings::Settings::default();
        let shape = crate::pc_stick::Shape { rest: [3, 4], ways: [[5, 6]; 8] };
        let env = |settings: &crate::settings::Settings| {
            let mut command = Command::new("podrace-pc.exe");
            let controls = settings.pc_controls(settings.pc_players);
            configure_env(&mut command, false, settings.pc_display(), Some(&controls), &[], None, None, None);
            let value = command.get_envs().find(|(k, _)| *k == "PODRACE_PC_STICKS").and_then(|(_, v)| v);
            value.map(|v| v.to_string_lossy().into_owned())
        };
        assert_eq!(env(&settings), None);
        // Whichever controller an automatic player picks up.
        settings.pc_sticks.insert(5, shape);
        settings.pc_sticks.insert(6, shape);
        assert_eq!(env(&settings), Some([shape.encode(5), shape.encode(6)].join(";")));
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(serde_json::from_str::<crate::settings::Settings>(&text).unwrap().pc_sticks, settings.pc_sticks);

        // Another type of controller at that number doesn't get it, and the first one back does.
        let pad = |product| Some(crate::pc_pads::Pad { vendor: 0x045e, product, ..Default::default() });
        settings.pc_sticks.clear();
        settings.saw_pads(&[pad(1)]);
        settings.pc_sticks.insert(1, shape);
        settings.saw_pads(&[pad(2)]);
        assert_eq!(env(&settings), Some(shape.encode(1)), "one from before the types were kept");
        settings.calibrate(1, shape);
        assert_eq!(env(&settings), Some(shape.encode(1)));
        settings.saw_pads(&[None]);
        settings.saw_pads(&[Some(Default::default())]);
        assert_eq!(env(&settings), Some(shape.encode(1)), "unplugged, or a type nobody knows");
        settings.saw_pads(&[pad(1)]);
        assert!(settings.calibrated_another(1));
        assert_eq!(env(&settings), None);
        settings.saw_pads(&[pad(2)]);
        assert_eq!(env(&settings), Some(shape.encode(1)));
        settings.remove_calibration(1);
        assert!(settings.pc_stick_models.is_empty() && env(&settings).is_none());

        // Nor does a dead zone follow another type of controller.
        settings.set_pc_dead_zone(1, Some(35));
        settings.set_pc_dead_zone(5, Some(12));
        let zones = |settings: &crate::settings::Settings| {
            crate::pc_stick::encode_dead_zones(&settings.pc_controls(settings.pc_players).dead_zones)
        };
        assert_eq!(zones(&settings), "1:35,5:12");
        settings.saw_pads(&[pad(1)]);
        assert_eq!((settings.pc_dead_zone(1), zones(&settings)), (None, "5:12".into()));
        settings.set_pc_dead_zone(5, None);
        assert_eq!(zones(&settings), "");
    }

    #[cfg(unix)]
    #[test]
    fn wine_is_told_whether_to_sync() {
        let env = |display: Display| {
            let mut command = Command::new("podrace-pc.exe");
            configure_env(&mut command, true, display, None, &[], None, None, None);
            let value = command.get_envs().find(|(k, _)| *k == "PODRACE_PC_VSYNC");
            value.and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        let automatic = crate::settings::Settings::default().pc_display();
        assert_eq!(env(automatic).as_deref(), Some("0"));
        assert_eq!(env(Display { vsync: true, ..automatic }).as_deref(), Some("1"));
    }

    #[cfg(unix)]
    #[test]
    fn a_solo_game_that_refuses_to_start_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", r#"echo 'lk {"status":"linked"}'; echo 'lk {"status":"ended","detail":"The mods A and B change the same place"}'; exit 2"#]);
        let mut game = spawn_solo(command, &dir.path().join("pc-game.log")).unwrap();
        while game.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(game.ended().as_deref(), Some("The mods A and B change the same place"));
    }

    #[cfg(unix)]
    #[test]
    fn inherited_stderr_cannot_overwrite_the_next_run() {
        use std::os::unix::net::UnixStream;
        use std::os::unix::process::ExitStatusExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pc-run.log");
        let file = Arc::new(Mutex::new(Some(BoundedLog::create(&path).unwrap())));
        let (reader, mut service) = UnixStream::pair().unwrap();
        let done = drain_pipe(reader, file.clone());
        finish_log(&file, Some(&ExitStatus::from_raw(0)));
        std::fs::write(&path, b"second run").unwrap();
        writeln!(service, "late output").unwrap();
        drop(service);
        done.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second run");
    }

    #[cfg(unix)]
    #[test]
    fn link_runner_keeps_stderr_non_utf8_and_exit_code_in_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("pc-crash.log");
        // Emit invalid UTF-8 (Shift-JIS bytes) on both stdout and stderr, followed by valid lines
        // and a non-zero exit code.
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "printf '\\202\\240 bad stdout\\n'; \
             printf 'lk {\"status\":\"desync\",\"detail\":\"frame 99\"}\\n'; \
             printf '\\202\\240 Xlib: BadWindow\\n' >&2; \
             printf 'err:winediag:nodrv_CreateWindow no display\\n' >&2; \
             exit 7",
        ]);

        let (tx, rx) = mpsc::channel();
        let _game = spawn_link(command, &log, 9, tx, Arc::new(|| {})).unwrap();

        let mut statuses = Vec::new();
        let mut exited = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while exited.is_none() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left).unwrap() {
                Event::GameStatus(game::Kind::Link(9), s, d) => statuses.push((s, d)),
                Event::GameExited(game::Kind::Link(9), code) => exited = Some(code),
                _ => {}
            }
        }
        assert_eq!(exited, Some(Some(7)));
        assert_eq!(statuses, vec![("desync".into(), "frame 99".into())]);

        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("bad stdout"), "missing lossy stdout:\n{text}");
        assert!(text.contains("Xlib: BadWindow"), "missing lossy stderr:\n{text}");
        assert!(
            text.contains("err:winediag:nodrv_CreateWindow no display"),
            "missing stderr after non-UTF-8:\n{text}"
        );
        assert!(
            text.contains("[Podrace] process exited with code 7"),
            "missing exit code footer:\n{text}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn solo_runner_captures_stderr_and_exit_code_in_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("pc-game.log");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf 'err:d3d:device failed\\n' >&2; exit 2"]);

        let mut game = spawn_solo(command, &log).unwrap();
        let start = std::time::Instant::now();
        let status = loop {
            if let Some(status) = game.try_wait().unwrap() {
                break status;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(2));
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("err:d3d:device failed"), "got:\n{text}");
        assert!(
            text.contains("[Podrace] process exited with code 2"),
            "got:\n{text}"
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn only_the_wine_for_wayland_starts_without_x11() {
        let data = tempfile::tempdir().unwrap();
        let removed = |folder: &str| {
            let build = data.path().join(folder).join("11.23");
            std::fs::create_dir_all(build.join("bin")).unwrap();
            std::fs::write(build.join("bin/wine"), "").unwrap();
            let command = wine_command(Path::new("podrace-pc.exe"), &build.join("prefix"));
            command.get_envs().any(|(k, v)| k == "DISPLAY" && v.is_none())
        };
        assert!(removed("wine-wayland"));
        assert!(!removed("wine"));
    }

    #[test]
    fn wine_command_keeps_err_channel_by_default() {
        if std::env::var_os("WINEDEBUG").is_some() {
            return;
        }
        let command = wine_command(Path::new("podrace-pc.exe"), Path::new("/tmp/prefix"));
        let debug = command
            .get_envs()
            .find(|(k, _)| *k == "WINEDEBUG")
            .and_then(|(_, v)| v.and_then(|s| s.to_str()));
        assert_eq!(debug, Some("-all,err+all"));
    }

    #[cfg(unix)]
    #[test]
    fn solo_exit_drains_pipes_off_the_window_thread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pc-game.log");
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "echo 'lk {\"status\":\"ended\",\"detail\":\"mod mismatch\"}'; \
             echo 'last stderr line' >&2; \
             sleep 0.35 & \
             echo 'Podrace PC: game exited'; \
             exit 2",
        ]);
        let mut game = spawn_solo(command, &path).unwrap();
        let (tx, rx) = mpsc::channel();
        game.notify_on_exit(tx, Arc::new(|| {}));

        // While the child has exited and the background sleep still holds the pipes open,
        // try_wait must return immediately instead of stalling the window's thread.
        std::thread::sleep(Duration::from_millis(50));
        let t0 = std::time::Instant::now();
        let polled = game.try_wait().unwrap();
        assert!(t0.elapsed() < Duration::from_millis(50), "try_wait stalled: {:?}", t0.elapsed());
        assert!(polled.is_none());

        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Event::PcSoloExited)));
        let t1 = std::time::Instant::now();
        let status = game.try_wait().unwrap().unwrap();
        assert!(t1.elapsed() < Duration::from_millis(50), "try_wait stalled after event: {:?}", t1.elapsed());
        assert_eq!(status.code(), Some(2));
        assert_eq!(game.ended().as_deref(), Some("mod mismatch"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("last stderr line"), "missing stderr:\n{text}");
        assert!(text.contains("Podrace PC: game exited"), "missing stdout:\n{text}");
        assert!(text.contains("[Podrace] process exited with code 2"), "missing footer:\n{text}");
    }

    #[cfg(unix)]
    #[test]
    fn solo_notify_on_exit_fires_even_after_process_already_finished() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pc-game.log");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 0"]);
        let mut game = spawn_solo(command, &path).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while game.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let woke_flag = woke.clone();
        let (tx, rx) = mpsc::channel();
        game.notify_on_exit(tx, Arc::new(move || woke_flag.store(true, std::sync::atomic::Ordering::SeqCst)));
        assert!(matches!(rx.recv_timeout(Duration::from_millis(200)), Ok(Event::PcSoloExited)));
        assert!(woke.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[cfg(unix)]
    #[test]
    fn solo_wait_if_exited_leaves_running_game_alone_and_finishes_draining_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut running_cmd = Command::new("/bin/sh");
        running_cmd.args(["-c", "sleep 1"]);
        let running = spawn_solo(running_cmd, &dir.path().join("running.log")).unwrap();
        let t0 = std::time::Instant::now();
        assert!(running.wait_if_exited().is_none());
        assert!(t0.elapsed() < Duration::from_millis(100));

        let path = dir.path().join("draining.log");
        let mut draining_cmd = Command::new("/bin/sh");
        draining_cmd.args(["-c", "echo final-line >&2; sleep 0.25 & exit 0"]);
        let draining = spawn_solo(draining_cmd, &path).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let status = draining.wait_if_exited().unwrap().unwrap();
        assert!(status.success());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("final-line"), "missing line:\n{text}");
        assert!(text.contains("[Podrace] process exited with code 0"), "missing footer:\n{text}");
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "measurement harness for solo exit stall on the window thread"]
    fn measure_solo_exit_window_stall() {
        let root = std::env::var_os("PODRACE_BENCH_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("podrace-bench-a"));
        let _ = std::fs::create_dir_all(&root);
        let runs = 5usize;
        for (label, hold, code) in [
            ("normal exit, 250ms pipe hold", "0.25", 0),
            ("normal exit, 600ms pipe hold (hits DRAIN_GRACE)", "0.60", 0),
            ("fast reset, 600ms pipe hold (hits RESET_GRACE)", "0.60", RESET_CODE),
        ] {
            let mut stalls = Vec::with_capacity(runs);
            let mut totals = Vec::with_capacity(runs);
            for i in 0..runs {
                let log = root.join(format!("solo-{code}-{hold}-{i}.log"));
                let mut command = Command::new("/bin/sh");
                command.args([
                    "-c",
                    &format!(
                        "echo 'Podrace PC: summary (closed)'; \
                         echo 'lk {{\"status\":\"ended\",\"detail\":\"closed\"}}'; \
                         sleep {hold} & \
                         echo 'Podrace PC: game exited'; \
                         exit {code}"
                    ),
                ]);
                let started = std::time::Instant::now();
                let mut game = spawn_solo(command, &log).unwrap();
                let (tx, rx) = mpsc::channel();
                game.notify_on_exit(tx, Arc::new(|| {}));
                assert!(matches!(
                    rx.recv_timeout(Duration::from_secs(5)),
                    Ok(Event::PcSoloExited)
                ));
                let t0 = std::time::Instant::now();
                let status = game.try_wait().unwrap().unwrap();
                let stall_ms = t0.elapsed().as_secs_f64() * 1000.0;
                let total_ms = started.elapsed().as_secs_f64() * 1000.0;
                assert_eq!(status.code(), Some(code));
                assert_eq!(game.ended().as_deref(), Some("closed"));
                let text = std::fs::read_to_string(&log).unwrap();
                assert!(text.contains("Podrace PC: game exited"));
                assert!(text.contains(&format!("[Podrace] process exited with code {code}")));
                let _ = std::fs::remove_file(&log);
                stalls.push(stall_ms);
                totals.push(total_ms);
            }
            let mut sorted = stalls.clone();
            sorted.sort_by(f64::total_cmp);
            let median = sorted[sorted.len() / 2];
            let min = sorted[0];
            let max = sorted[sorted.len() - 1];
            let mut tsorted = totals.clone();
            tsorted.sort_by(f64::total_cmp);
            println!(
                "A | {label}: window stall median {median:.3} ms (range {min:.3}..{max:.3} ms; runs: {stalls:.2?}) | total median {:.1} ms",
                tsorted[tsorted.len() / 2]
            );
        }
    }
}
