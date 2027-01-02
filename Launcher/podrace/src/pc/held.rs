// SPDX-License-Identifier: GPL-2.0-or-later
//! Wine kept running while the launcher is open, so that the PC game starts in one that is up. Starting Wine is half of
//! the wait for the first picture (docs/pc-measurements.md).
//!
//! `podrace-pc.exe --hold` (Launcher/pc/runner.c) waits in the prefix of the next game, and checks meanwhile whether
//! DXVK works there. It ends with its input, so it can't outlive the launcher. Wine's own services end after it.
//! Without it a game starts Wine itself and makes that check itself, as it does when this one isn't done yet.
//!
//! Wine looks around when it starts. It numbers the controllers by the system's order then, and after that as they're
//! connected, so two players could get each other's. And a game keeps the size that the main screen had then. So when the
//! controllers or the screens change, this starts over.
//!
//! Only in the Wine that Podrace keeps: in one of the player's, other programs may run or be about to.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{find_runner, needs_wine, own_wine, prefix_ready, wayland, wine_command, wine_program};
use crate::pc_pads::{Reports, Watcher};
use crate::pc_stick::Place;

/// How long after the last sign of the player. Wine's controller driver wakes a thousand times a second for as long as
/// this runs, which a laptop shouldn't pay for a launcher that nobody uses.
const PATIENCE: Duration = Duration::from_secs(5 * 60);
/// The same with another window in front.
const PATIENCE_BEHIND: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, PartialEq)]
struct Said {
    dxvk_passed: bool,
}

impl Reports for Said {
    fn read(&mut self, line: &str) -> Option<(u8, Place)> {
        self.dxvk_passed |= line.trim_end() == "dxvk passed";
        None
    }

    fn stopped(_: String) -> Self {
        Self::default()
    }
}

/// It runs until this is dropped. One that ended by itself isn't started again, as another would end too.
pub struct Held {
    prefix: PathBuf,
    program: Watcher<Said>,
    /// When Wine started.
    around: Around,
    looked: Instant,
    /// A game started before the check was done, so there will be no answer.
    unchecked: bool,
}

impl Held {
    /// Nothing else may run in the prefix.
    pub fn start(prefix: &Path) -> Self {
        let at = prefix.to_path_buf();
        let command = move || {
            let runner = find_runner()?;
            wait_until_over(&at);
            Ok(hold_command(&runner, &at))
        };
        Self {
            prefix: prefix.to_path_buf(),
            around: Around::now(),
            looked: Instant::now(),
            unchecked: false,
            program: Watcher::start(command, Arc::new(|| {})),
        }
    }

    /// Whether DXVK worked in this prefix, in the Wine that is still running there.
    pub fn dxvk_passed(&self, prefix: &Path) -> bool {
        self.prefix == prefix && self.program.seen().dxvk_passed
    }

    /// A game starts in this prefix. Whether DXVK worked there: if that isn't known yet, the game finds out itself,
    /// and this stops asking, as on a slow computer the two would hold each other up.
    pub fn game_starts(&mut self, prefix: &Path) -> bool {
        let passed = self.dxvk_passed(prefix);
        self.unchecked |= !passed && self.prefix == prefix;
        if self.unchecked {
            self.program.tell("game\n");
        }
        passed
    }

    /// Whether this is what the next game in the prefix needs.
    pub fn fits(&self, prefix: &Path) -> bool {
        self.prefix == prefix && !self.unchecked
    }

    /// Whether Wine may find something else if it started now.
    pub fn stale(&self) -> bool {
        self.around != Around::now()
    }

    /// The same, looking only now and then.
    pub fn stale_by(&mut self, now: Instant) -> bool {
        let look = now.saturating_duration_since(self.looked) >= Duration::from_secs(2);
        if look {
            self.looked = now;
        }
        look && self.stale()
    }

    #[cfg(test)]
    fn forget(&mut self) {
        self.around = Around::default();
    }
}

/// What a game that starts now has of it.
#[derive(Clone, Copy)]
pub struct ForGame {
    /// It was ended for this game, which starts a Wine of its own.
    pub stale: bool,
    pub dxvk_passed: bool,
}

/// What Wine looks at only when it starts.
#[derive(Default, PartialEq)]
struct Around {
    controllers: Controllers,
    screens: String,
}

impl Around {
    fn now() -> Self {
        Self { controllers: controllers(Path::new("/dev/input")), screens: wayland::layout() }
    }
}

/// The system's input devices. One that is connected again is another one, even if it gets the same name.
type Controllers = Vec<(std::ffi::OsString, u64)>;

fn controllers(folder: &Path) -> Controllers {
    #[cfg(unix)]
    let id = |entry: &std::fs::DirEntry| std::os::unix::fs::DirEntryExt::ino(entry);
    #[cfg(not(unix))]
    let id = |_: &std::fs::DirEntry| 0;
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut found: Controllers = entries
        .map(|entry| (entry.file_name(), id(&entry)))
        .filter(|(name, _)| name.to_string_lossy().starts_with("event"))
        .collect();
    found.sort();
    found
}

/// Waits for the Wine in this prefix to end, which takes a fifth of a second once its last program has. Not for long:
/// another program of Podrace's may be running there.
pub fn wait_until_over(prefix: &Path) {
    let server = Path::new(&wine_program(prefix)).with_file_name("wineserver");
    let quiet = Stdio::null;
    let waiting = Command::new(server).arg("-w").env("WINEPREFIX", prefix).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn();
    let Ok(mut waiting) = waiting else { return };
    let until = Instant::now() + Duration::from_secs(2);
    while matches!(waiting.try_wait(), Ok(None)) {
        if Instant::now() > until {
            let _ = waiting.kill();
            let _ = waiting.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn hold_command(runner: &Path, prefix: &Path) -> Command {
    let mut command = wine_command(runner, prefix);
    // Not in a folder that the player may want to unmount.
    command.arg("--hold").current_dir(prefix);
    command
}

/// Whether Wine can be held in this prefix.
pub fn can_hold(prefix: &Path) -> bool {
    own_wine::program_for(prefix).is_some() && prefix_ready(prefix) && find_runner().is_ok_and(|runner| needs_wine(&runner))
}

/// How much longer to hold Wine, if at all, when the player last did something at `seen`.
pub fn time_left(seen: Instant, now: Instant, in_front: bool) -> Option<Duration> {
    let patience = if in_front { PATIENCE } else { PATIENCE_BEHIND };
    patience.checked_sub(now.saturating_duration_since(seen)).filter(|left| !left.is_zero())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pc, pc_saves, App, Event, RoomMode};

    #[test]
    fn what_it_says_and_how_long_it_stays() {
        let mut said = Said::default();
        said.read("dxvk failed");
        assert!(!said.dxvk_passed);
        said.read("dxvk passed\r");
        assert!(said.dxvk_passed);
        assert!(!Said::stopped("the check stopped.".into()).dxvk_passed);

        let seen = Instant::now();
        let second = Duration::from_secs(1);
        assert_eq!(time_left(seen, seen, true), Some(PATIENCE));
        assert_eq!(time_left(seen, seen + PATIENCE - second, true), Some(second));
        assert_eq!(time_left(seen, seen + PATIENCE, true), None);
        assert_eq!(time_left(seen, seen + PATIENCE_BEHIND - second, false), Some(second));
        assert_eq!(time_left(seen, seen + PATIENCE_BEHIND, false), None);
    }

    #[test]
    #[cfg(unix)]
    fn a_controller_that_was_away_is_noticed() {
        let folder = tempfile::tempdir().unwrap();
        let event = |n: u8| folder.path().join(format!("event{n}"));
        std::fs::write(event(1), "").unwrap();
        std::fs::write(event(2), "").unwrap();
        std::fs::write(folder.path().join("mice"), "").unwrap();
        let before = controllers(folder.path());
        assert_eq!(before.len(), 2);
        assert_eq!(controllers(folder.path()), before);
        // The new one is made first, so that it can't get the old one's number.
        std::fs::write(event(3), "").unwrap();
        std::fs::rename(event(3), event(1)).unwrap();
        assert_ne!(controllers(folder.path()), before);
        std::fs::remove_file(event(1)).unwrap();
        assert_eq!(controllers(folder.path()).len(), 1);
        assert_eq!(controllers(&folder.path().join("none")), []);
    }

    /// Wine as a script that says what it was asked. Dropping it ends it.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_program_waits_in_the_prefix_until_it_is_dropped() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().unwrap();
        let build = data.path().join("wine/11.0-3");
        let prefix = build.join("prefix");
        std::fs::create_dir_all(build.join("bin")).unwrap();
        std::fs::create_dir_all(&prefix).unwrap();
        let (wine, runner) = (build.join("bin/wine"), data.path().join("podrace-pc.exe"));
        std::fs::write(&wine, "#!/bin/sh\necho \"$2\" $$ > asked\necho 'dxvk passed'\nexec cat\n").unwrap();
        std::fs::set_permissions(&wine, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(&runner, "").unwrap();
        let command = {
            let (prefix, runner) = (prefix.clone(), runner.clone());
            move || Ok(hold_command(&runner, &prefix))
        };
        let program = Watcher::start(command, Arc::new(|| {}));
        let mut held = Held { prefix: prefix.clone(), program, around: Around::default(), looked: Instant::now(), unchecked: false };
        let until = Instant::now() + Duration::from_secs(20);
        while !held.dxvk_passed(&prefix) {
            assert!(Instant::now() < until, "it said nothing");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(held.game_starts(&prefix) && held.fits(&prefix));
        assert!(!held.dxvk_passed(data.path()) && !held.fits(data.path()));
        let asked = std::fs::read_to_string(prefix.join("asked")).unwrap();
        let (option, id) = asked.trim().split_once(' ').unwrap();
        assert_eq!(option, "--hold");
        let process = Path::new("/proc").join(id);
        assert!(process.exists());
        drop(held);
        assert!(!process.exists());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_game_that_starts_first_is_told() {
        let prefix = tempfile::tempdir().unwrap();
        let heard = prefix.path().join("heard");
        let mut command = Command::new("sh");
        command.args(["-c", "read line; echo \"$line\" > heard; exec cat"]).current_dir(prefix.path());
        let program = Watcher::start(move || Ok(command), Arc::new(|| {}));
        let mut held =
            Held { prefix: prefix.path().into(), program, around: Around::default(), looked: Instant::now(), unchecked: false };
        assert!(!held.game_starts(Path::new("/another")) && held.fits(prefix.path()));
        let until = Instant::now() + Duration::from_secs(20);
        // None is started if it wasn't there yet.
        while !std::fs::read_to_string(&heard).is_ok_and(|line| line == "game\n") {
            assert!(Instant::now() < until, "it heard nothing");
            if held.program.running() {
                assert!(!held.game_starts(prefix.path()));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!held.fits(prefix.path()));
    }

    /// What a start of the launcher's takes, to the first line of the game's log with PODRACE_TEST_START_MARK in it.
    ///
    /// PODRACE_TEST_START_GAME: the install. PODRACE_TEST_START_DATA: a data folder whose Wine is set up, and
    /// PODRACE_WINEPREFIX: the prefix in it. PODRACE_PC_RUNNER: podrace-pc.exe. PODRACE_TEST_START: what to start, in
    /// turn: `gone` without Wine, `held`, `stale` when the controllers or screens changed since, or `N` for N ms after
    /// the launcher began to hold it. With `room-` in front, both games of a room, and with `-reset` after it, a quick
    /// reset of one that was started so. PODRACE_TEST_START_BEFORE: a command to run before each.
    #[test]
    #[ignore = "starts the real game"]
    fn starts_the_game() {
        let var = |name: &str| std::env::var(format!("PODRACE_TEST_START{name}")).ok();
        let mark = var("_MARK").unwrap_or_else(|| "startup build=".into());
        let data = PathBuf::from(var("_DATA").expect("a data folder"));
        let prefix = pc::prefix(&data);
        assert!(can_hold(&prefix), "{} isn't set up", prefix.display());
        let wine_server = |argument: &str| {
            let server = Path::new(&pc::wine_program(&prefix)).with_file_name("wineserver");
            std::process::Command::new(server).arg(argument).env("WINEPREFIX", &prefix).status().unwrap();
        };
        let open = |seat: u8| {
            let home = data.join(format!("seat{seat}"));
            let mut app = crate::ui::previews::app(&home, true);
            app.pc_runner = pc::find_runner;
            app.settings.pc_game = Some(var("_GAME").expect("an install").into());
            app.settings.play_pc = true;
            app.pc_check = None;
            app.own_wine = Some(own_wine::Status::Current("held".into()));
            app
        };
        let ctx = eframe::egui::Context::default();
        for what in var("").expect("what to start").split(',') {
            let (room, how) = what.strip_prefix("room-").map_or((false, what), |how| (true, how));
            let (reset, how) = how.strip_suffix("-reset").map_or((false, how), |how| (true, how));
            wine_server("-w");
            if let Some(before) = var("_BEFORE") {
                assert!(std::process::Command::new("sh").args(["-c", &before]).status().unwrap().success());
            }
            let mut apps: Vec<App> = (0..if room { 2 } else { 1 }).map(open).collect();
            let wait = match how {
                "gone" => None,
                "held" | "stale" => Some(5000),
                ms => Some(ms.parse().expect("gone, held, stale or a number of ms")),
            };
            if let Some(ms) = wait {
                for app in &mut apps {
                    app.hold_wine(&ctx);
                    assert!(app.held_wine.is_some());
                }
                std::thread::sleep(Duration::from_millis(ms));
            }
            if how == "stale" {
                apps.iter_mut().for_each(|app| app.held_wine.as_mut().unwrap().forget());
            }
            for again in (0..=usize::from(reset)).map(|turn| turn == 1) {
                let passed = (again && pc::dxvk_passed(&apps[0].dirs.data.join("pc-game.log"))) || how == "held";
                let began = Instant::now();
                start(&mut apps, room, again, passed);
                let took = until(&mut apps, room, &mark, began);
                if again == reset {
                    println!("{what} {} passed={passed}", took.as_millis());
                }
                for app in &mut apps {
                    if let Some(game) = app.pc_game.take() {
                        game.kill();
                    }
                    if let Some(crate::RunningGame::Pc(game)) = app.run.take().and_then(|run| run.game) {
                        game.kill();
                    }
                }
            }
            drop(apps);
        }
        wine_server("-w");
    }

    fn start(apps: &mut [App], room: bool, again: bool, passed: bool) {
        if !room {
            apps[0].start_pc(again, passed);
            assert_eq!(apps[0].error, None);
            return;
        }
        for (seat, app) in apps.iter_mut().enumerate() {
            crate::ui::previews::enter_room(app, RoomMode::Pc, seat as u8, true);
            let Some(Ok(install)) = app.pc_install().cloned() else { panic!("no install") };
            let lobby = app.lobby.as_mut().unwrap();
            let id = |seat| format!("{seat:016x}");
            lobby.id = id(seat);
            lobby.peer.as_mut().unwrap().id = id(1 - seat);
            lobby.host_saves = Some(pc_saves::solo(&install.root).unwrap());
            app.start_pc_run(0, "0123456789abcdef".into());
            assert_eq!(app.error, None);
        }
    }

    /// Until every game's log has the mark. Passes the signals of a room's games to each other.
    fn until(apps: &mut [App], room: bool, mark: &str, began: Instant) -> Duration {
        let log = if room { "pc-run.log" } else { "pc-game.log" };
        loop {
            let mut signals = [Vec::new(), Vec::new()];
            for (seat, app) in apps.iter_mut().enumerate() {
                while let Ok(event) = app.events_rx.try_recv() {
                    match event {
                        Event::GameSignal(_, signal) => signals[1 - seat].push(signal),
                        event => app.handle(event),
                    }
                }
                assert_eq!(app.error, None);
            }
            for (app, signals) in apps.iter_mut().zip(signals) {
                for signal in signals {
                    match app.run.as_ref().and_then(|run| run.game.as_ref()) {
                        Some(crate::RunningGame::Pc(game)) => game.signal(&signal),
                        _ => app.pending_signals.push(signal),
                    }
                }
            }
            let there = |app: &App| {
                let started = app.pc_game.is_some() || app.run.as_ref().is_some_and(|run| run.game.is_some());
                started && std::fs::read_to_string(app.dirs.data.join(log)).is_ok_and(|text| text.contains(mark))
            };
            if apps.iter().all(there) {
                return began.elapsed();
            }
            assert!(began.elapsed() < Duration::from_secs(60), "the game didn't start");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
