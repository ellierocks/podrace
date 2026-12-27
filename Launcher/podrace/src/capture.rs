//! Starting a game through OBS tools on Linux: obs-gamecapture, from obs-vkcapture, so OBS can
//! capture it with its Game Capture source, and mangosplit-run, so OBS's LiveSplit One timer shows
//! in the game.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const SUPPORTED: bool = cfg!(target_os = "linux");

/// The installed obs-gamecapture.
pub fn find_capture() -> Option<PathBuf> {
    find("obs-gamecapture")
}

/// The installed mangosplit-run, from the PATH or the folder its instructions install it in.
pub fn find_mangosplit() -> Option<PathBuf> {
    find("mangosplit-run").or_else(|| {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
        Some(data.join("mangosplit/bin/mangosplit-run")).filter(|path| SUPPORTED && path.is_file())
    })
}

fn find(program: &str) -> Option<PathBuf> {
    if !SUPPORTED {
        return None;
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|path| path.is_file())
}

/// `command` through obs-gamecapture when `capture`, and through mangosplit-run when there is a
/// `timer`, the game whose splits OBS loads. A tool that isn't installed is left out, so it never
/// costs a run. Call it before setting stdio, which can't be carried over.
pub fn wrap(mut command: Command, capture: bool, timer: Option<&str>) -> Command {
    if let Some(program) = find_capture().filter(|_| capture) {
        command = through(&program, &[], command);
    }
    if let Some((game, program)) = timer.zip(find_mangosplit()) {
        command = through(&program, &["--game", game], command);
    }
    command
}

/// Both programs replace themselves with the game, so the child stays the game's own process.
fn through(program: &Path, args: &[&str], command: Command) -> Command {
    let mut wrapped = Command::new(program);
    wrapped.args(args).arg(command.get_program()).args(command.get_args());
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
        let captured = through(Path::new("/usr/bin/obs-gamecapture"), &[], game);
        let wrapped = through(Path::new("/opt/mangosplit-run"), &["--game", "pc"], captured);
        assert_eq!(wrapped.get_program(), "/opt/mangosplit-run");
        assert!(wrapped.get_args().eq([
            "--game",
            "pc",
            "/usr/bin/obs-gamecapture",
            "wine",
            "podrace-pc.exe",
            "a b"
        ]));
        let envs: Vec<_> = wrapped.get_envs().collect();
        assert_eq!(envs, [("CLEARED".as_ref(), None), ("SET".as_ref(), Some("1".as_ref()))]);
        assert_eq!(wrapped.get_current_dir(), Some(Path::new("/games")));
    }

    #[test]
    fn off_leaves_the_command_alone() {
        assert_eq!(wrap(Command::new("wine"), false, None).get_program(), "wine");
    }
}
