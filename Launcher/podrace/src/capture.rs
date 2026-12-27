//! Starting a game through obs-gamecapture, from obs-vkcapture, so OBS on Linux can capture it with
//! its Game Capture source.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const SUPPORTED: bool = cfg!(target_os = "linux");

const PROGRAM: &str = "obs-gamecapture";

/// The installed obs-gamecapture.
pub fn find() -> Option<PathBuf> {
    if !SUPPORTED {
        return None;
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(PROGRAM))
        .find(|path| path.is_file())
}

/// `command` through obs-gamecapture when `on`, or as it was where that isn't installed, so a
/// missing capture tool never costs a run. Call it before setting stdio, which can't be carried over.
pub fn wrap(command: Command, on: bool) -> Command {
    match find().filter(|_| on) {
        Some(program) => through(&program, command),
        None => command,
    }
}

/// obs-gamecapture replaces itself with the game, so the child stays the game's own process.
fn through(program: &Path, command: Command) -> Command {
    let mut wrapped = Command::new(program);
    wrapped.arg(command.get_program()).args(command.get_args());
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => wrapped.env(key, value),
            None => wrapped.env_remove(key),
        };
    }
    if let Some(dir) = command.get_current_dir() {
        wrapped.current_dir(dir);
    }
    wrapped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_game_keeps_its_arguments_environment_and_folder() {
        let mut game = Command::new("wine");
        game.args(["podrace-pc.exe", "a b"]).env("SET", "1").env_remove("CLEARED").current_dir("/games");
        let wrapped = through(Path::new("/usr/bin/obs-gamecapture"), game);
        assert_eq!(wrapped.get_program(), "/usr/bin/obs-gamecapture");
        assert!(wrapped.get_args().eq(["wine", "podrace-pc.exe", "a b"]));
        let envs: Vec<_> = wrapped.get_envs().collect();
        assert_eq!(envs, [("CLEARED".as_ref(), None), ("SET".as_ref(), Some("1".as_ref()))]);
        assert_eq!(wrapped.get_current_dir(), Some(Path::new("/games")));
    }

    #[test]
    fn off_leaves_the_command_alone() {
        assert_eq!(wrap(Command::new("wine"), false).get_program(), "wine");
    }
}
