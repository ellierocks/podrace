// SPDX-License-Identifier: GPL-2.0-or-later
//! Keeps Wine from saving its registry while somebody plays.
//!
//! `wineserver` is one thread that answers every program in the prefix. Every 30 s it writes the whole registry out if
//! anything in it changed, and until that is done the game gets no answer about its keys or window: about 22 ms with
//! Wine 11.23 (docs/pc-measurements.md). Each start changes something, such as the list of sound devices, so there is
//! such a save in every game. Wine can't be asked for it at a better time.
//!
//! It writes a new file beside the old one. While the prefix takes no new files it gives up at once and tries again
//! 30 s later, or as it ends. So the save comes after the game. If the PC crashes before that, Wine has the registry
//! from before the game, and makes those lists again at the next start.
//!
//! Only in the Wine that Podrace keeps: in one of the player's, other programs may run.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::own_wine;

/// The prefixes that are kept from saving, and for how many games.
static HELD: Mutex<BTreeMap<PathBuf, usize>> = Mutex::new(BTreeMap::new());

fn held() -> MutexGuard<'static, BTreeMap<PathBuf, usize>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// A start that has to update the prefix writes into it, and no player is in a level by now.
const STARTED: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 10 });

/// For as long as a game runs: no saves from soon after its start. Wine saves again once this is dropped.
pub(super) struct NoSaves {
    /// None if it isn't in a Wine that Podrace keeps.
    prefix: Option<PathBuf>,
    from: Instant,
    on: bool,
}

impl NoSaves {
    /// For the game that this command starts now.
    pub fn during(game: &Command) -> Self {
        let prefix = game.get_envs().find(|(key, _)| *key == OsStr::new("WINEPREFIX")).and_then(|(_, value)| value);
        let prefix = prefix.map(PathBuf::from).filter(|prefix| own_wine::program_for(prefix).is_some());
        Self { prefix, from: Instant::now() + STARTED, on: false }
    }

    /// To call while the game runs.
    pub fn keep(&mut self) {
        let Some(prefix) = self.prefix.as_ref().filter(|_| !self.on && Instant::now() >= self.from) else { return };
        self.on = true;
        let mut held = held();
        *held.entry(prefix.clone()).or_default() += 1;
        takes_files(prefix, false);
    }
}

impl Drop for NoSaves {
    fn drop(&mut self) {
        let Some(prefix) = self.prefix.as_ref().filter(|_| self.on) else { return };
        let mut held = held();
        let Some(games) = held.get_mut(prefix) else { return };
        *games -= 1;
        if *games == 0 {
            held.remove(prefix);
            takes_files(prefix, true);
        }
    }
}

/// As Podrace closes: a game can go on after it, and nobody would do this then.
pub fn allow_saves() {
    for prefix in held().keys() {
        takes_files(prefix, true);
    }
}

/// For a prefix that a Podrace which was killed left like that.
pub(super) fn mend(prefix: &Path) {
    let held = held();
    if !held.contains_key(prefix) {
        takes_files(prefix, true);
    }
}

#[cfg(unix)]
fn takes_files(prefix: &Path, yes: bool) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(now) = std::fs::metadata(prefix) else { return };
    let mode = now.permissions().mode();
    let wanted = if yes { mode | 0o200 } else { mode & !0o200 };
    if mode != wanted {
        if let Err(e) = std::fs::set_permissions(prefix, PermissionsExt::from_mode(wanted)) {
            eprintln!("Podrace: couldn't change the rights of {}: {e}", prefix.display());
        }
    }
}

#[cfg(not(unix))]
fn takes_files(_: &Path, _: bool) {}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::pc::{spawn_link, spawn_solo};
    use std::sync::{mpsc, Arc};

    /// Does what `wineserver` does to save: a new file in the prefix, once the game has run for a moment.
    const SAVES: &str = r#"
        sleep 0.3
        if true 2>/dev/null > "$WINEPREFIX/reg1.tmp"; then echo saved; else echo not now; fi
        mkdir "$WINEPREFIX/drive_c/made by the game""#;

    fn prefix(build: &Path) -> PathBuf {
        std::fs::create_dir_all(build.join("bin")).unwrap();
        std::fs::write(build.join("bin/wine"), "").unwrap();
        std::fs::create_dir_all(build.join("prefix/drive_c")).unwrap();
        build.join("prefix")
    }

    fn game(prefix: &Path) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", SAVES]).env("WINEPREFIX", prefix);
        command
    }

    fn can_save(prefix: &Path) -> bool {
        let file = prefix.join("reg2.tmp");
        std::fs::write(&file, "").and_then(|()| std::fs::remove_file(file)).is_ok()
    }

    /// What a solo and a co-op game in this prefix found.
    fn play(prefix: &Path) -> [String; 2] {
        let logs = tempfile::tempdir().unwrap();
        let (solo, link) = (logs.path().join("solo.log"), logs.path().join("link.log"));
        let game_ = spawn_solo(game(prefix), &solo).unwrap();
        while game_.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(can_save(prefix), "after a solo game");
        std::fs::remove_dir(prefix.join("drive_c/made by the game")).unwrap();
        let (events, _events) = mpsc::channel();
        let game_ = spawn_link(game(prefix), &link, 1, events, Arc::new(|| {})).unwrap();
        assert!(game_.wait_for_exit());
        assert!(can_save(prefix), "after a co-op game");
        assert!(prefix.join("drive_c/made by the game").exists());
        [solo, link].map(|log| std::fs::read_to_string(log).unwrap())
    }

    #[test]
    fn wine_saves_its_registry_after_the_game_and_not_during_it() {
        let data = tempfile::tempdir().unwrap();
        for log in play(&prefix(&data.path().join("wine/11.0-3"))) {
            assert!(log.contains("not now"), "{log}");
        }
    }

    #[test]
    fn a_wine_of_the_players_own_is_left_alone() {
        let data = tempfile::tempdir().unwrap();
        let prefix = data.path().join("pc-wine");
        std::fs::create_dir_all(prefix.join("drive_c")).unwrap();
        for log in play(&prefix) {
            assert!(log.contains("saved"), "{log}");
        }
    }

    #[test]
    fn wine_can_save_again_after_the_last_game_or_when_podrace_closes_or_was_killed() {
        let data = tempfile::tempdir().unwrap();
        let prefix = prefix(&data.path().join("wine/11.0-3"));
        let start = || {
            let mut game = NoSaves::during(&game(&prefix));
            game.keep();
            game.keep();
            game
        };
        let (one, two) = (start(), start());
        drop(one);
        assert!(!can_save(&prefix));
        mend(&prefix);
        assert!(!can_save(&prefix), "a game still runs");
        allow_saves();
        assert!(can_save(&prefix));
        drop(two);
        takes_files(&prefix, false);
        mend(&prefix);
        assert!(can_save(&prefix));
    }
}
