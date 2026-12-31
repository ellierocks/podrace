// SPDX-License-Identifier: GPL-2.0-or-later
//! Wine for the PC game on Linux and macOS: its program, Podrace's prefix, and setting that up.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{own_wine, wayland};
use super::{drain_pipe, drain_until_exit, find_runner, finish_log, needs_wine, rotate_log, BoundedLog, Install};

/// True where the game runs through Wine.
pub const WINE: bool = !cfg!(windows);

/// The Wine for a prefix: `$PODRACE_WINE`, the one Podrace keeps if the prefix is that one's, or `wine`.
pub fn wine_program(prefix: &Path) -> OsString {
    std::env::var_os("PODRACE_WINE")
        .filter(|v| !v.is_empty())
        .or_else(|| own_wine::program_for(prefix).map(PathBuf::into_os_string))
        .unwrap_or_else(|| "wine".into())
}

/// The Wine prefix for the PC game: `$PODRACE_WINEPREFIX`, that of the Wine Podrace keeps, or `<data>/pc-wine` for
/// the system's.
pub fn prefix(data: &Path) -> PathBuf {
    std::env::var_os("PODRACE_WINEPREFIX")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| own_wine::current_prefix(data, own_wine::Kind::usual()))
        .unwrap_or_else(|| data.join("pc-wine"))
}

/// The prefix for a game that is shown like this: the one for Wayland if that was chosen, helps on this desktop
/// and is there.
pub fn game_prefix(data: &Path, display: &super::Display) -> PathBuf {
    Some(display)
        .filter(|d| d.wayland && !d.windowed)
        .and_then(|_| own_wine::current_prefix(data, own_wine::Kind::Wayland))
        .filter(|_| wayland::sharper())
        .unwrap_or_else(|| prefix(data))
}

pub(super) fn wine_command(program: &Path, prefix: &Path) -> Command {
    let mut command = Command::new(wine_program(prefix));
    command.arg(program).env("WINEPREFIX", prefix);
    if own_wine::on_wayland(prefix) {
        // Wine takes X11 where it finds one.
        command.env_remove("DISPLAY");
    }
    // Wine's SDL would take the GameCube adapter before Podrace's own reader (crate::gc_adapter), and number its
    // controllers in the order it finds them instead of by port.
    command.env("SDL_JOYSTICK_HIDAPI_GAMECUBE", "0");
    if std::env::var_os("WINEDEBUG").is_none() {
        // Keep Wine's err: channel (missing DLLs, X11/D3D failures, crashes) while silencing
        // noisy fixme/warn/trace output.
        command.env("WINEDEBUG", "-all,err+all");
    }
    if std::env::var_os("WINEDLLOVERRIDES").is_none() {
        // No menu entries or Mono/Gecko prompts in Podrace's prefix, and no USB driver, which
        // can hold the game's device enumeration for seconds.
        command.env(
            "WINEDLLOVERRIDES",
            "winemenubuilder.exe=d;mscoree,mshtml=;wineusb.sys=d",
        );
    }
    command
}

/// Why this computer can't start the game, if it can't: on Linux, no Wine, or a prefix that
/// holds the install.
pub fn blocker(prefix: &Path, install: &Install) -> Option<String> {
    if !WINE {
        return None;
    }
    if let Ok(runner) = find_runner() {
        if !needs_wine(&runner) {
            return None;
        }
    }
    crate::pc_linux::blocker(prefix, install)
}

/// Even a failed exec should leave a useful log for this attempt.
pub(super) fn launch_error(log: &Path, why: String) -> String {
    if !WINE {
        return why;
    }
    match BoundedLog::create(log) {
        Ok(mut file) => {
            file.write_footer(&format!("[Podrace] {why}"));
            format!("{why} Log: {}", log.display())
        }
        Err(e) => format!("{why} Couldn't write the log at {}: {e}", log.display()),
    }
}

pub fn launch_blocker(prefix: &Path, install: &Install, log: &Path) -> Option<String> {
    blocker(prefix, install)
        .or_else(|| WINE.then(find_runner).and_then(Result::err))
        .map(|why| launch_error(&rotate_log(log), why))
}

/// Makes the prefix on first use. It takes a while, so this runs off the UI thread.
pub(super) fn ensure_prefix(prefix: &Path, log: &Path) -> Result<(), String> {
    // The controls page and the game can both be the first to need it.
    static SETUP: Mutex<()> = Mutex::new(());
    let _setup = SETUP.lock().unwrap_or_else(|e| e.into_inner());
    if prefix_ready(prefix) {
        return Ok(());
    }
    std::fs::create_dir_all(prefix).map_err(|e| {
        launch_error(log, format!("Couldn't create the Wine folder {}: {e}", prefix.display()))
    })?;
    let mut command = wine_command(Path::new("wineboot"), prefix);
    command.arg("--init");
    init_wine(command, log, WINEBOOT_LIMIT).inspect_err(|_| {
        // A prefix the player named may be running something else.
        if std::env::var_os("PODRACE_WINEPREFIX").is_none_or(|v| v.is_empty()) {
            stop_wine(prefix);
        }
    })?;
    std::fs::write(prefix.join(".podrace-ready"), b"").map_err(|e| {
        launch_error(log, format!("Couldn't finish setting up Wine in {}: {e}", prefix.display()))
    })
}

/// A first setup takes seconds, or a minute or two on a slow disk. Past this it's stuck.
pub(super) const WINEBOOT_LIMIT: Duration = Duration::from_secs(5 * 60);

/// Ends whatever a failed setup left running in Podrace's prefix, so the next try starts fresh.
fn stop_wine(prefix: &Path) {
    let beside = Path::new(&wine_program(prefix)).with_file_name("wineserver");
    let server = if beside.is_file() { beside } else { "wineserver".into() };
    let _ = Command::new(server)
        .arg("-k")
        .env("WINEPREFIX", prefix)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub(super) fn init_wine(mut command: Command, log: &Path, limit: Duration) -> Result<(), String> {
    let mut file = BoundedLog::create(log)
        .map_err(|e| format!("Couldn't write {}: {e}", log.display()))?;
    file.write_line("[Podrace] wineboot --init");
    let file = Arc::new(Mutex::new(Some(file)));
    let mut boot = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| launch_error(log, format!("Couldn't start Wine: {e}")))?;
    // output() would wait for inherited pipe handles in Wine services
    // and buffer an unlimited amount of diagnostics in the meantime.
    let stdout = drain_pipe(boot.stdout.take().unwrap(), file.clone());
    let stderr = drain_pipe(boot.stderr.take().unwrap(), file.clone());
    let deadline = Instant::now() + limit;
    let status = loop {
        match boot.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = boot.kill();
                let _ = boot.wait();
                finish_log(&file, None);
                return Err(format!(
                    "Wine took too long to set up the PC game, so Podrace stopped it. Try again. Log: {}",
                    log.display()
                ));
            }
            Err(e) => return Err(launch_error(log, format!("Couldn't wait for Wine: {e}"))),
        }
    };
    drain_until_exit(&[stdout, stderr]);
    finish_log(&file, Some(&status));
    if !status.success() {
        return Err(format!("Wine couldn't set up the PC game. Log: {}", log.display()));
    }
    Ok(())
}

/// Whether the runner can start at once: on Linux, Wine's first setup is done.
pub fn prefix_ready(prefix: &Path) -> bool {
    !WINE || prefix.join(".podrace-ready").is_file()
}
