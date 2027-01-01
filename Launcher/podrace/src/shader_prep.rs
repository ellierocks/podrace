//! Builds the GameCube game's shaders before the first run needs them.
//!
//! The emulator compiles every shader it knows of before the game's first picture and keeps the results.
//! After installing Podrace, a graphics driver update or a change of graphics settings, that takes many
//! seconds of the first start. So while nothing else runs, the launcher starts the emulator once, unseen
//! and silent, and closes it when its shaders are done, before the game matters. With nothing new to
//! compile that takes about a second, so it runs each time Podrace opens rather than guessing at what has
//! changed.
//!
//! It works in a folder of its own. The player's cache only gets whole files, and only while no game has
//! been started since.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::settings::Settings;
use crate::shaders;

/// The compiled shaders, in the emulator's user directory.
const COMPILED: &str = "Cache/Shaders";
/// The emulator's line once every shader is compiled (Orca/BootPhase.h).
const DONE: &str = "orca boot phase shaders ";
/// How long the emulator may take to close after that.
const CLOSING: Duration = Duration::from_secs(20);

/// What the compiled shaders depend on, of what the launcher decides.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    emulator: PathBuf,
    disc: PathBuf,
    backend: String,
    graphics: Vec<String>,
}

impl Key {
    pub fn new(emulator: PathBuf, settings: &Settings) -> Option<Key> {
        // Windows has no OpenGL without a window.
        if cfg!(windows) && settings.backend == "OGL" {
            return None;
        }
        Some(Key {
            emulator,
            disc: settings.disc.clone()?,
            backend: settings.backend.clone(),
            graphics: graphics(settings),
        })
    }
}

/// The graphics settings a game starts with (`game::emulator_command`).
fn graphics(settings: &Settings) -> Vec<String> {
    let on = |on: bool| if on { "True" } else { "False" };
    vec![
        format!("Graphics.Settings.InternalResolution={}", settings.resolution.clamp(1, 8)),
        format!("Graphics.Settings.AspectRatio={}", settings.aspect.min(3)),
        format!("Graphics.Settings.MSAA={}", settings.msaa.clamp(1, 8)),
        "Graphics.Settings.SSAA=False".into(),
        format!("Graphics.Enhancements.MaxAnisotropy={}", settings.anisotropy.clamp(-1, 4)),
        format!(
            "Graphics.Settings.ShaderCompilationMode={}",
            if settings.shader_mode == "async_skip" { 3 } else { 2 }
        ),
        format!("Graphics.Settings.EnableGPUTextureDecoding={}", on(settings.gpu_texture_decoding)),
        format!("Graphics.Settings.CPUCull={}", on(settings.cpu_cull)),
        format!("Graphics.Settings.BackendMultithreading={}", on(settings.backend_multithreading)),
    ]
}

#[derive(Default)]
struct Shared {
    child: Option<Child>,
    stopped: bool,
}

/// The emulator compiling, until it's dropped. Dropping it stops that at once.
pub struct Prep {
    pub key: Key,
    shared: Arc<Mutex<Shared>>,
}

impl Prep {
    /// Calls `done` once there is nothing more to do, unless this was dropped first.
    pub fn start(key: Key, data: &Path, user: &Path, done: impl FnOnce() + Send + 'static) -> Prep {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (thread, of) = (shared.clone(), key.clone());
        let (data, user) = (data.to_path_buf(), user.to_path_buf());
        std::thread::spawn(move || {
            let result = compile(&of, &data, &user, &thread);
            if thread.lock().unwrap().stopped {
                return;
            }
            if let Err(why) = &result {
                eprintln!("podrace: couldn't build the shaders ahead: {why}");
            }
            done();
        });
        Prep { key, shared }
    }
}

impl Drop for Prep {
    fn drop(&mut self) {
        let mut shared = self.shared.lock().unwrap();
        shared.stopped = true;
        if let Some(mut child) = shared.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn compile(key: &Key, data: &Path, user: &Path, shared: &Mutex<Shared>) -> std::io::Result<()> {
    let own = tempfile::Builder::new().prefix("podrace-shaders").tempdir()?;
    lend(user, own.path())?;
    shaders::merge(data, own.path());

    let mut child = {
        let mut shared = shared.lock().unwrap();
        if shared.stopped {
            return Ok(());
        }
        let mut child = command(key, own.path()).spawn()?;
        let pipes = (child.stdin.take(), child.stdout.take().unwrap());
        shared.child = Some(child);
        pipes
    };
    let mut lines = BufReader::new(&mut child.1).lines().map_while(Result::ok);
    let compiled = lines.any(|line| line.starts_with(DONE));
    // It closes by itself when this pipe does, which is when it saves the last of them.
    child.0 = None;
    for _ in lines {}
    let until = Instant::now() + CLOSING;
    loop {
        let mut shared = shared.lock().unwrap();
        let Some(running) = shared.child.as_mut() else { return Ok(()) };
        if running.try_wait()?.is_some() {
            shared.child = None;
            if !compiled {
                return Err(std::io::Error::other("the emulator closed early"));
            }
            // Under the lock, so that a game never starts while its cache changes.
            return copy_files(&own.path().join(COMPILED), &user.join(COMPILED), |_| true);
        }
        if Instant::now() >= until {
            let mut running = shared.child.take().unwrap();
            let _ = running.kill();
            let _ = running.wait();
            return Err(std::io::Error::other("the emulator didn't close"));
        }
        drop(shared);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn command(key: &Key, user: &Path) -> Command {
    // Behind everything else on the PC, the launcher too.
    let mut command = if cfg!(unix) {
        let mut nice = Command::new("nice");
        nice.args(["-n", "10"]).arg(&key.emulator);
        nice
    } else {
        Command::new(&key.emulator)
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW);
    }
    for (var, _) in std::env::vars_os() {
        if var.to_str().is_some_and(|var| var.starts_with("ORCA_LINK")) {
            command.env_remove(var);
        }
    }
    command.args(["-p", "headless", "-v"]).arg(&key.backend).arg("-u").arg(user);
    for setting in key.graphics.iter().map(String::as_str).chain([
        "Dolphin.DSP.Backend=No Audio Output",
        "Dolphin.General.UseDiscordPresence=False",
    ]) {
        command.args(["-C", setting]);
    }
    command
        .arg("-e")
        .arg(&key.disc)
        .env("PODRACE_LAUNCHER_CONFIG", "1")
        .env("ORCA_SESSION", "1")
        .env("ORCA_SOLO", "1")
        // The adapter stays free for the Controls page and the next game.
        .env("ORCA_NO_LOCAL_INPUT", "1")
        // Close when the input does, on every system.
        .env("ORCA_TEST_COMMANDS", "1")
        // A game stops waiting after a minute. Nobody waits for this one.
        .env("ORCA_SHADER_WAIT_S", "900")
        .env_remove("ORCA_GAME_MODS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Gives an emulator that works in a folder of its own the player's compiled shaders, so that it starts as
/// quickly as theirs: the settings from Podrace Dolphin that change what is compiled, and what is known already.
pub fn lend(user: &Path, own: &Path) -> std::io::Result<()> {
    copy_files(&user.join("GameSettings"), &own.join("GameSettings"), |_| true)?;
    copy_files(&user.join("Config"), &own.join("Config"), |name| name == "GFX.ini")?;
    copy_files(&user.join("Cache"), &own.join("Cache"), |name| name.ends_with(".uidcache"))?;
    copy_files(&user.join(COMPILED), &own.join(COMPILED), |_| true)
}

/// Copies the files in `from` that `which` picks, each one whole or not at all.
fn copy_files(from: &Path, to: &Path, which: impl Fn(&str) -> bool) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    let Ok(entries) = std::fs::read_dir(from) else { return Ok(()) };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if !entry.file_type()?.is_file() || !name.to_str().is_some_and(&which) {
            continue;
        }
        let part = to.join(".podrace-part");
        std::fs::copy(entry.path(), &part)?;
        std::fs::rename(&part, to.join(name))?;
    }
    Ok(())
}

// The fake emulator is a shell script.
#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    use super::{graphics, Key, Prep};
    use crate::game::{Game, Launch};
    use crate::settings::Settings;
    use crate::Event;

    const LONG: Duration = Duration::from_secs(10);

    fn emulator(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("fake-emu.sh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn settings(dir: &Path) -> Settings {
        let disc = dir.join("game.rvz");
        std::fs::write(&disc, b"").unwrap();
        Settings { disc: Some(disc), ..Settings::default() }
    }

    /// `game::emulator_command` has the originals. Shaders built with others would never be used.
    #[test]
    fn builds_with_the_graphics_settings_a_game_starts_with() {
        let dir = tempfile::tempdir().unwrap();
        let args = dir.path().join("args");
        let emulator = emulator(dir.path(), &format!("printf '%s\\n' \"$@\" > '{}'", args.display()));
        let mut settings = settings(dir.path());
        for changed in [false, true] {
            if changed {
                settings.resolution = 3;
                settings.aspect = 1;
                settings.msaa = 4;
                settings.anisotropy = 2;
                settings.shader_mode = "async_skip".into();
                settings.gpu_texture_decoding = !settings.gpu_texture_decoding;
                settings.cpu_cull = !settings.cpu_cull;
                settings.backend_multithreading = !settings.backend_multithreading;
            }
            let (tx, rx) = mpsc::channel();
            let solo = Launch::Solo { codes: None, mods: None, record: None, fast_loads: false, card: &Default::default() };
            let names = ["P1".into(), "P2".into()];
            let user = dir.path().join("User");
            let _game = Game::start(&emulator, &settings, &user, solo, &names, tx, Arc::new(|| {})).unwrap();
            while !matches!(rx.recv_timeout(LONG).unwrap(), Event::GameExited(..)) {}
            let started = std::fs::read_to_string(&args).unwrap();
            let started: Vec<_> = started.lines().filter(|arg| arg.starts_with("Graphics.")).collect();
            assert_eq!(started, graphics(&settings));
        }
    }

    #[test]
    fn keeps_what_was_compiled_for_the_next_game() {
        let dir = tempfile::tempdir().unwrap();
        let (data, user) = (dir.path().join("data"), dir.path().join("User"));
        std::fs::create_dir_all(user.join("Cache/Shaders")).unwrap();
        std::fs::write(user.join("Cache/GL5E4F.uidcache"), "known").unwrap();
        std::fs::write(user.join("Cache/Shaders/old.cache"), "old").unwrap();
        // The user directory is the sixth argument. It saves only once its input closes.
        let emulator = emulator(
            dir.path(),
            "cd \"$6/Cache\" || exit 1\n\
             echo 'orca boot phase shaders 10 5'\n\
             cat > /dev/null\n\
             cat GL5E4F.uidcache Shaders/old.cache > Shaders/new.cache",
        );
        let key = Key::new(emulator, &settings(dir.path())).unwrap();
        let (tx, rx) = mpsc::channel();
        let _prep = Prep::start(key, &data, &user, move || tx.send(()).unwrap());
        rx.recv_timeout(LONG).unwrap();
        let mut files: Vec<_> = std::fs::read_dir(user.join("Cache/Shaders"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        assert_eq!(files, ["new.cache", "old.cache"]);
        assert_eq!(std::fs::read_to_string(user.join("Cache/Shaders/new.cache")).unwrap(), "knownold");
    }

    #[test]
    fn a_starting_game_stops_it_and_keeps_its_own_cache() {
        let dir = tempfile::tempdir().unwrap();
        let (data, user) = (dir.path().join("data"), dir.path().join("User"));
        let pid = dir.path().join("pid");
        let emulator = emulator(
            dir.path(),
            &format!("echo half > \"$6/Cache/Shaders/new.cache\" || exit 1\necho $$ > '{}'\nexec sleep 60", pid.display()),
        );
        let key = Key::new(emulator, &settings(dir.path())).unwrap();
        let (tx, rx) = mpsc::channel();
        let prep = Prep::start(key, &data, &user, move || tx.send(()).unwrap());
        let until = Instant::now() + LONG;
        let pid = loop {
            match std::fs::read_to_string(&pid).ok().and_then(|pid| pid.trim().parse::<u32>().ok()) {
                Some(pid) => break pid,
                None => assert!(Instant::now() < until, "it never started"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        drop(prep);
        assert!(!Path::new(&format!("/proc/{pid}")).exists() || !cfg!(target_os = "linux"));
        // Its thread ends without a word.
        assert_eq!(rx.recv_timeout(LONG), Err(mpsc::RecvTimeoutError::Disconnected));
        assert!(!user.join("Cache/Shaders/new.cache").exists());
    }
}
