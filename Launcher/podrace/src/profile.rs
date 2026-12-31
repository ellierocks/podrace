//! One Podrace at a time for each player's settings and data. A second one would save its own settings and
//! codes over the first one's, and clear away the update that one has downloaded.

use std::fs::{File, TryLockError};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::settings::Dirs;
use crate::ui;

/// Podrace started this one itself, so the one before it is on its way out.
pub const RESTARTED: &str = "--restarted";
const LOCK: &str = "podrace.lock";
/// How long one that was just closed gets before the player is told anything.
const CLOSING: Duration = Duration::from_secs(2);
const RESTARTING: Duration = Duration::from_secs(10);
/// How long the message still opens Podrace once the other one is gone. Later the player has moved on.
const FOLLOWS: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_millis(100);

/// Held for as long as Podrace is open. The system lets go of it when the process ends, however it ends.
pub struct Lock {
    _files: Vec<File>,
}

/// The profile, or None if another Podrace has it. A folder that can't be locked stops nobody.
fn lock(dirs: &Dirs) -> Option<Lock> {
    let mut folders = vec![&dirs.config, &dirs.data];
    folders.dedup();
    let mut files = Vec::new();
    for folder in folders {
        match lock_folder(folder) {
            Ok(file) => files.push(file),
            Err(TryLockError::WouldBlock) => return None,
            Err(TryLockError::Error(e)) => eprintln!("Podrace: couldn't lock {}: {e}", folder.display()),
        }
    }
    Some(Lock { _files: files })
}

fn lock_folder(folder: &Path) -> Result<File, TryLockError> {
    std::fs::create_dir_all(folder).map_err(TryLockError::Error)?;
    let file = File::options().write(true).create(true).truncate(false).open(folder.join(LOCK));
    let file = file.map_err(TryLockError::Error)?;
    file.try_lock()?;
    Ok(file)
}

/// The profile, and whether another Podrace had it until now. None if that one still has it after `limit`.
fn wait(dirs: &Dirs, limit: Duration) -> Option<(Lock, bool)> {
    let since = Instant::now();
    let mut waited = false;
    loop {
        if let Some(lock) = lock(dirs) {
            return Some((lock, waited));
        }
        if since.elapsed() >= limit {
            return None;
        }
        waited = true;
        std::thread::sleep(EVERY);
    }
}

/// Takes the profile for this Podrace. None if it shouldn't open: another one is, and the player was told.
pub fn take(dirs: &Dirs) -> Option<Lock> {
    let restarted = std::env::args_os().nth(1).is_some_and(|arg| arg == RESTARTED);
    // Before an update can move this file aside.
    let exe = std::env::current_exe();
    let (lock, waited) = match wait(dirs, if restarted { RESTARTING } else { CLOSING }) {
        Some(taken) => taken,
        None => (say_already_open(dirs)?, true),
    };
    // The one before may have put an update in as it closed, and this is still the old version.
    if waited && !restarted {
        match exe.and_then(|exe| Command::new(exe).arg(RESTARTED).spawn()) {
            Ok(_) => return None,
            Err(e) => eprintln!("Podrace: couldn't start again: {e}"),
        }
    }
    Some(lock)
}

/// Says that Podrace is open already. The profile, if it came free while the message was up.
fn say_already_open(dirs: &Dirs) -> Option<Lock> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Podrace")
            .with_inner_size(ui::ALREADY_OPEN_SIZE)
            .with_resizable(false),
        centered: true,
        ..Default::default()
    };
    let (send, taken) = std::sync::mpsc::channel();
    let dirs = dirs.clone();
    let shown = eframe::run_native(
        "Podrace",
        options,
        Box::new(move |cc| {
            ui::style(&cc.egui_ctx);
            Ok(Box::new(Message { dirs, since: Instant::now(), taken: send }))
        }),
    );
    if let Err(e) = shown {
        eprintln!("Podrace is already open ({e})");
    }
    taken.try_recv().ok()
}

struct Message {
    dirs: Dirs,
    since: Instant,
    taken: std::sync::mpsc::Sender<Lock>,
}

impl eframe::App for Message {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut close = ui::already_open(ui);
        if !close && self.since.elapsed() < FOLLOWS {
            if let Some(lock) = lock(&self.dirs) {
                let _ = self.taken.send(lock);
                close = true;
            }
            ui.ctx().request_repaint_after(EVERY);
        }
        if close {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn dirs(config: PathBuf, data: PathBuf) -> Dirs {
        Dirs { config, user: data.join("User"), data }
    }

    #[test]
    fn a_profile_is_for_one_podrace_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let at = |config: &str, data: &str| dirs(dir.path().join(config), dir.path().join(data));
        let first = lock(&at("config", "data")).unwrap();
        // Also when only the settings or only the data are the same ones.
        assert!(lock(&at("config", "data")).is_none());
        assert!(lock(&at("config", "other-data")).is_none());
        assert!(lock(&at("other-config", "data")).is_none());
        assert!(lock(&at("other-config", "other-data")).is_some());
        assert!(wait(&at("config", "data"), Duration::ZERO).is_none());
        // The file that stays behind keeps nobody out.
        drop(first);
        assert!(dir.path().join("config").join(LOCK).is_file());
        assert!(matches!(wait(&at("config", "data"), CLOSING), Some((_, _))));
        // Without a home folder both are the same folder.
        assert!(lock(&at("one", "one")).is_some());
    }

    #[test]
    fn a_podrace_that_is_closing_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = dirs(dir.path().join("config"), dir.path().join("data"));
        let first = lock(&dirs).unwrap();
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(first);
        });
        let (_lock, waited) = wait(&dirs, Duration::from_secs(10)).unwrap();
        assert!(waited);
        closing.join().unwrap();
    }

    #[test]
    fn a_folder_that_cannot_be_locked_stops_nobody() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the folder should be, and a folder where the lock should be.
        std::fs::write(dir.path().join("config"), "").unwrap();
        std::fs::create_dir_all(dir.path().join("data").join(LOCK)).unwrap();
        let dirs = dirs(dir.path().join("config"), dir.path().join("data"));
        assert!(lock(&dirs).is_some());
    }
}
