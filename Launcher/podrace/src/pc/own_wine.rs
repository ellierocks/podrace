// SPDX-License-Identifier: GPL-2.0-or-later
//! The Wine that Podrace keeps for the PC game on Linux, so that nobody has to install one or wait for their
//! distribution to update it: Valve's Proton, in Kron4ek's builds of it. They run on older systems than Proton's
//! own, without Steam, need no 32-bit libraries, and are a tenth of the size.
//!
//! Each version has a folder in `<data>/wine` with a Wine prefix of its own in it, and the link `current` says which
//! one the game gets. A new version is downloaded, set up and tried beside the one in use. Only when that worked
//! does the link change, so a version that doesn't work here is never played with, and a game that is open keeps the
//! files it has.
//!
//! Proton 11 can't show the game on Wayland: its window goes away as soon as DXVK has a picture for it. So for that
//! there is another one, plain Wine, in `<data>/wine-wayland`. It's fetched only when the player turns Wayland on, or
//! where the desktop has no X11 (wayland.rs).
//!
//! `$PODRACE_WINE` or `$PODRACE_WINEPREFIX` turns all this off. Without one, or before the first download, the
//! system's Wine is used.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use super::{ensure_prefix, find_runner, needs_wine, prefix, prefix_ready, wayland, wine_command};
use crate::update;

const RELEASES: &str = "https://api.github.com/repos/Kron4ek/Wine-Builds/releases";
/// The version each release of Podrace was tested with, so that no player gets one that nobody tried: replays didn't
/// open in this one at first. Before changing it, run pc/checks.py on it and compare its pacing (docs/pc-measurements.md).
const PROTON: &str = "11.0-3";
/// The same for Wayland. Plain Wine changes that driver often, so try scaled desktops and more than one screen too.
const FOR_WAYLAND: &str = "11.23";
const CURRENT: &str = "current";
/// Names the last version that didn't work on this computer, which isn't tried again.
const REFUSED: &str = "refused";
const DOWNLOADS: &str = ".download";
const UNPACKING: &str = ".unpack-";
/// Written in a prefix once its copies of `lib` files have been replaced with read-only hard links.
#[cfg(target_os = "linux")]
const LINKED: &str = ".podrace-linked";
#[cfg(target_os = "linux")]
const LINK_TEMP: &str = ".podrace-link";
/// Wine's first start sets itself up before the check runs, and a slow disk makes that long.
const TRIAL_LIMIT: Duration = Duration::from_secs(90);

/// Which of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Proton,
    Wayland,
}

impl Kind {
    /// The one for everything here, other than a game that was asked to use Wayland.
    pub fn usual() -> Self {
        if wayland::alone() { Self::Wayland } else { Self::Proton }
    }

    /// What the releases' tags and files have before the version, and the version to use.
    fn wanted(self) -> (&'static str, &'static str) {
        match self {
            Self::Proton => ("proton-", PROTON),
            Self::Wayland => ("", FOR_WAYLAND),
        }
    }

    fn folder(self, data: &Path) -> PathBuf {
        data.join(match self {
            Self::Proton => "wine",
            Self::Wayland => "wine-wayland",
        })
    }
}

/// A version to download.
#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    /// `11.0-3`, or `11.23` for plain Wine.
    pub version: String,
    name: String,
    url: String,
    sums: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Checking,
    Downloading(String),
    /// It's here, and is set up once no game is open.
    Downloaded(Build),
    SettingUp(String),
    /// Nothing to do: this version is in use.
    Current(String),
    Failed(String),
}

impl Status {
    /// What it's doing, while the game may have to wait for it.
    pub fn doing(&self) -> Option<String> {
        match self {
            Status::Checking => Some("Looking for the newest Wine…".into()),
            Status::Downloading(version) => Some(format!("Downloading {}, about 75 MB…", name(version))),
            Status::Downloaded(build) => Some(format!("{} is set up when no game is open.", name(&build.version))),
            Status::SettingUp(version) => Some(format!("Setting up {}…", name(version))),
            Status::Current(_) | Status::Failed(_) => None,
        }
    }
}

/// What to call a version. Proton's have a dash.
pub fn name(version: &str) -> String {
    format!("{} {version}", if version.contains('-') { "Proton" } else { "Wine" })
}

fn set(var: &str) -> bool {
    std::env::var_os(var).is_some_and(|v| !v.is_empty())
}

/// Whether Podrace keeps a Wine on this computer. The builds are only for x86-64, and tests don't go online.
pub fn kept() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64", not(test)))
        && !set("PODRACE_WINE")
        && !set("PODRACE_WINEPREFIX")
}

/// The version in use, if there is one: its number and its folder.
pub fn current(data: &Path, kind: Kind) -> Option<(String, PathBuf)> {
    let root = kind.folder(data);
    let version = std::fs::read_link(root.join(CURRENT)).ok()?;
    let build = root.join(&version);
    program(&build).is_file().then(|| (version.to_string_lossy().into_owned(), build))
}

fn program(build: &Path) -> PathBuf {
    build.join("bin/wine")
}

fn prefix_of(build: &Path) -> PathBuf {
    build.join("prefix")
}

/// The prefix of the version in use.
pub(super) fn current_prefix(data: &Path, kind: Kind) -> Option<PathBuf> {
    kept().then(|| current(data, kind)).flatten().map(|(_, build)| prefix_of(&build))
}

/// Whether what runs in this prefix goes on Wayland.
pub(super) fn on_wayland(prefix: &Path) -> bool {
    let root = prefix.parent().and_then(Path::parent);
    root.is_some_and(|root| root.parent().is_some_and(|data| Kind::Wayland.folder(data) == root))
        && program_for(prefix).is_some()
}

/// The Wine that a prefix belongs to, if it's in one of these folders. Asking the prefix rather than `current` keeps
/// the two together when the link changes between two steps of a start.
pub(super) fn program_for(prefix: &Path) -> Option<PathBuf> {
    let build = prefix.parent()?;
    let wine = program(build);
    (prefix == prefix_of(build) && wine.is_file()).then_some(wine)
}

/// Downloads the version this Podrace wants, if it isn't here. Gives `Downloaded` or `Current`. Off the UI thread.
pub fn look(data: &Path, kind: Kind, waits: &[Duration], step: impl Fn(Status)) -> Result<Status, String> {
    let (prefix, wanted) = kind.wanted();
    let have = current(data, kind).map(|(version, _)| version);
    if let Some(version) = have.clone().filter(|v| v == wanted) {
        return Ok(Status::Current(version));
    }
    let root = kind.folder(data);
    if std::fs::read_to_string(root.join(REFUSED)).is_ok_and(|refused| refused.trim() == wanted) {
        return have.map(Status::Current).ok_or_else(|| format!("{} didn't work on this computer", name(wanted)));
    }
    step(Status::Checking);
    let release = update::retry(waits, std::thread::sleep, || update::get(&format!("{RELEASES}/tags/{prefix}{wanted}")))?;
    let build = build_of(&release, prefix).ok_or("GitHub lists no Wine for this system")?;
    step(Status::Downloading(build.version.clone()));
    let downloads = root.join(DOWNLOADS);
    std::fs::create_dir_all(&downloads).map_err(|e| format!("couldn't make {}: {e}", downloads.display()))?;
    update::fetch_listed(&build.sums, &build.name, &build.url, &downloads)?;
    Ok(Status::Downloaded(build))
}

/// Unpacks a downloaded version, sets it up and tries it, and has the next game use it if that worked.
/// Off the UI thread.
pub fn set_up(data: &Path, kind: Kind, build: &Build, log: &Path) -> Result<Status, String> {
    let root = kind.folder(data);
    let file = root.join(DOWNLOADS).join(&build.name);
    let to = root.join(&build.version);
    unpack(&file, &to)?;
    let _ = std::fs::remove_file(&file);
    if let Err(why) = try_out(data, kind, &to, log) {
        let _ = std::fs::write(root.join(REFUSED), &build.version);
        remove(&to);
        return Err(format!("{} doesn't work here: {why}", name(&build.version)));
    }
    switch(&root, &build.version).map_err(|e| format!("couldn't switch to {}: {e}", name(&build.version)))?;
    Ok(Status::Current(build.version.clone()))
}

fn try_out(data: &Path, kind: Kind, build: &Path, log: &Path) -> Result<(), String> {
    let new = prefix_of(build);
    ensure_prefix(&new, log)?;
    share_prefix_files(build, &|| false);
    let runner = find_runner()?;
    if !needs_wine(&runner) {
        return Ok(());
    }
    match draws(&runner, &new) {
        Some(true) => Ok(()),
        None => Err("the PC game's runner doesn't start in it.".into()),
        Some(false) if kind != Kind::usual() => Err("DXVK doesn't draw in it.".into()),
        // A computer without Vulkan draws without DXVK in every version.
        Some(false) => {
            let old = prefix(data);
            if prefix_ready(&old) && draws(&runner, &old) == Some(true) {
                return Err("DXVK draws in the Wine from before, but not in this one.".into());
            }
            Ok(())
        }
    }
}

/// Whether DXVK works in this prefix, by the runner's own check. None if the runner didn't get that far.
fn draws(runner: &Path, prefix: &Path) -> Option<bool> {
    let mut check = wine_command(runner, prefix)
        .arg("--dxvk-probe")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let until = Instant::now() + TRIAL_LIMIT;
    loop {
        match check.try_wait() {
            Ok(Some(status)) => return outcome(status.code()),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = check.kill();
                let _ = check.wait();
                return None;
            }
        }
    }
}

/// The exit codes of `dxvk_probe` in Launcher/pc/runner.c.
fn outcome(code: Option<i32>) -> Option<bool> {
    match code {
        Some(0) => Some(true),
        Some(10 | 11) => Some(false),
        _ => None,
    }
}

/// Points `current` at this version, in one step.
fn switch(root: &Path, version: &str) -> std::io::Result<()> {
    let new = root.join(".current-new");
    let _ = std::fs::remove_file(&new);
    link(version, &new)?;
    std::fs::rename(&new, root.join(CURRENT))
}

#[cfg(unix)]
fn link(to: &str, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

#[cfg(not(unix))]
fn link(_: &str, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Deletes what a set-up that was cut off left, and the versions from before, except one that a game from an earlier
/// Podrace still runs in.
///
/// Without `wanted`, the Wine for Wayland goes too, unless it's the only one that works here.
pub fn clean_up(data: &Path, wanted: bool) {
    clean_up_kind(data, Kind::Proton, true);
    clean_up_kind(data, Kind::Wayland, wanted || Kind::usual() == Kind::Wayland);
}

fn clean_up_kind(data: &Path, kind: Kind, wanted: bool) {
    let version = current(data, kind).map(|(version, _)| version);
    for entry in std::fs::read_dir(kind.folder(data)).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let old = number(&name).is_some() && version.as_ref().is_some_and(|v| *v != name || !wanted);
        if (old && !in_use(&entry.path())) || name.starts_with(UNPACKING) {
            remove(&entry.path());
        }
    }
}

/// Whether a program from this folder is running.
fn in_use(build: &Path) -> bool {
    let build = build.canonicalize().unwrap_or_else(|_| build.to_path_buf());
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|process| std::fs::read_link(process.path().join("exe")).is_ok_and(|exe| exe.starts_with(&build)))
}

fn remove(build: &Path) {
    if let Err(e) = std::fs::remove_dir_all(build) {
        eprintln!("Podrace: couldn't delete {}: {e}", build.display());
    }
}

/// `11.0-3` as numbers that compare.
fn number(version: &str) -> Option<[u32; 3]> {
    let (wine, patch) = version.split_once('-').unwrap_or((version, "0"));
    let (major, minor) = wine.split_once('.')?;
    Some([major.parse().ok()?, minor.parse().ok()?, patch.parse().ok()?])
}

/// What to download of a release whose tag is `prefix` and the version.
fn build_of(release: &serde_json::Value, prefix: &str) -> Option<Build> {
    let version = release["tag_name"].as_str()?.strip_prefix(prefix)?;
    number(version)?;
    // Its 32-bit half runs on 64-bit libraries.
    let name = format!("wine-{prefix}{version}-amd64-wow64.tar.xz");
    let asset = |name: &str| {
        let found = release["assets"].as_array()?.iter().find(|a| a["name"] == name)?;
        found["browser_download_url"].as_str().map(str::to_string)
    };
    Some(Build { version: version.into(), url: asset(&name)?, sums: asset("sha256sums.txt")?, name })
}

/// What only building programs against Wine needs, a seventh of it all.
#[cfg(target_os = "linux")]
fn needed(path: &Path) -> bool {
    path.extension().is_none_or(|e| e != "a") && !path.components().skip(1).any(|c| c.as_os_str() == "include")
}

/// Unpacks the archive's one folder as `to`, replacing what an earlier try left there.
#[cfg(target_os = "linux")]
fn unpack(file: &Path, to: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("couldn't unpack {}: {e}", file.display());
    let root = to.parent().unwrap_or(to);
    let staged = tempfile::Builder::new().prefix(UNPACKING).tempdir_in(root).map_err(failed)?;
    let packed = std::io::BufReader::new(std::fs::File::open(file).map_err(failed)?);
    let mut archive = tar::Archive::new(liblzma::read::XzDecoder::new(packed));
    for entry in archive.entries().map_err(failed)? {
        let mut entry = entry.map_err(failed)?;
        if needed(&entry.path().map_err(failed)?) {
            entry.unpack_in(staged.path()).map_err(failed)?;
        }
    }
    let inside: Vec<_> = std::fs::read_dir(staged.path()).map_err(failed)?.flatten().collect();
    let [build] = inside.as_slice() else {
        return Err(format!("{} isn't one folder", file.display()));
    };
    if to.exists() {
        std::fs::remove_dir_all(to).map_err(failed)?;
    }
    std::fs::rename(build.path(), to).map_err(failed)
}

#[cfg(not(target_os = "linux"))]
fn unpack(_: &Path, _: &Path) -> Result<(), String> {
    Err("Podrace keeps a Wine only on Linux".into())
}

#[cfg(target_os = "linux")]
const SHARE_RUNNING: u8 = 0;
#[cfg(target_os = "linux")]
const SHARE_DONE: u8 = 1;
#[cfg(target_os = "linux")]
const SHARE_PAUSED: u8 = 2;
#[cfg(target_os = "linux")]
const SHARE_SETTLE: Duration = Duration::from_millis(500);
#[cfg(target_os = "linux")]
const SHARE_RETRY: Duration = Duration::from_secs(15);

/// One-time background pass that hard-links duplicate DLLs in already-installed Podrace Wine folders.
#[cfg(target_os = "linux")]
#[derive(Default)]
pub struct SharePass {
    state: ShareState,
}

#[cfg(target_os = "linux")]
#[derive(Default)]
enum ShareState {
    #[default]
    Unchecked,
    Pending { after: Option<Instant> },
    Running {
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        outcome: std::sync::Arc<std::sync::atomic::AtomicU8>,
    },
    Done,
}

#[cfg(target_os = "linux")]
impl SharePass {
    /// Starts, stops or checks the background pass. Returns how long to wait before polling again, if anything waits.
    pub fn poll(
        &mut self,
        data: &Path,
        opened: Instant,
        busy: bool,
        wake: &std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Duration> {
        self.poll_with(data, opened, busy, wake, kept())
    }

    fn poll_with(
        &mut self,
        data: &Path,
        opened: Instant,
        busy: bool,
        wake: &std::sync::Arc<dyn Fn() + Send + Sync>,
        enabled: bool,
    ) -> Option<Duration> {
        use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
        use std::sync::Arc;

        if matches!(self.state, ShareState::Unchecked) {
            if !enabled || !any_needs_linking(data) {
                self.state = ShareState::Done;
                return None;
            }
            self.state = ShareState::Pending { after: None };
        }

        match &mut self.state {
            ShareState::Unchecked | ShareState::Done => None,
            ShareState::Pending { after } => {
                if busy {
                    return None;
                }
                let settle_left = SHARE_SETTLE.checked_sub(opened.elapsed()).filter(|d| !d.is_zero());
                let retry_left = after.and_then(|t| t.checked_duration_since(Instant::now())).filter(|d| !d.is_zero());
                if let Some(wait) = settle_left.into_iter().chain(retry_left).max() {
                    return Some(wait);
                }
                if !any_needs_linking(data) {
                    self.state = ShareState::Done;
                    return None;
                }
                let stop = Arc::new(AtomicBool::new(false));
                let outcome = Arc::new(AtomicU8::new(SHARE_RUNNING));
                let (s, o, d, w) = (stop.clone(), outcome.clone(), data.to_path_buf(), wake.clone());
                std::thread::spawn(move || {
                    // On Linux, PRIO_PROCESS with pid 0 lowers only this thread's priority.
                    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
                    let finished = share_existing(&d, &|| s.load(Ordering::Relaxed));
                    o.store(if finished { SHARE_DONE } else { SHARE_PAUSED }, Ordering::Release);
                    if !finished {
                        w();
                    }
                });
                self.state = ShareState::Running { stop, outcome };
                None
            }
            ShareState::Running { stop, outcome } => match outcome.load(Ordering::Acquire) {
                SHARE_DONE => {
                    self.state = ShareState::Done;
                    None
                }
                SHARE_PAUSED => {
                    let paused_by_busy = stop.load(Ordering::Relaxed);
                    let after = (!paused_by_busy).then(|| Instant::now() + SHARE_RETRY);
                    self.state = ShareState::Pending { after };
                    if !paused_by_busy {
                        Some(SHARE_RETRY)
                    } else if !busy {
                        Some(Duration::ZERO)
                    } else {
                        None
                    }
                }
                _ => {
                    if busy {
                        stop.store(true, Ordering::Relaxed);
                    }
                    None
                }
            },
        }
    }

    pub fn stop(&self) {
        if let ShareState::Running { stop, .. } = &self.state {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for SharePass {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(target_os = "linux"))]
#[derive(Default)]
pub struct SharePass;

#[cfg(not(target_os = "linux"))]
impl SharePass {
    pub fn poll(
        &mut self,
        _: &Path,
        _: Instant,
        _: bool,
        _: &std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Duration> {
        None
    }

    pub fn stop(&self) {}
}

#[cfg(target_os = "linux")]
fn needs_linking(build: &Path) -> bool {
    let prefix = prefix_of(build);
    prefix_ready(&prefix) && !prefix.join(LINKED).is_file()
}

#[cfg(target_os = "linux")]
fn any_needs_linking(data: &Path) -> bool {
    [Kind::Proton, Kind::Wayland]
        .into_iter()
        .filter_map(|kind| current(data, kind))
        .any(|(_, build)| needs_linking(&build))
}

#[cfg(target_os = "linux")]
fn share_existing(data: &Path, stop: &dyn Fn() -> bool) -> bool {
    let mut all_done = true;
    for kind in [Kind::Proton, Kind::Wayland] {
        if stop() {
            return false;
        }
        let Some((_, build)) = current(data, kind) else { continue };
        if !needs_linking(&build) {
            continue;
        }
        if in_use(&build) {
            all_done = false;
            continue;
        }
        let checked = std::cell::Cell::new(Instant::now());
        let halted = || {
            if stop() {
                return true;
            }
            if checked.get().elapsed() >= Duration::from_millis(250) {
                checked.set(Instant::now());
                if in_use(&build) {
                    return true;
                }
            }
            false
        };
        if !share_prefix_files(&build, &halted) {
            all_done = false;
        }
    }
    all_done
}

#[cfg(target_os = "linux")]
struct LibFile {
    path: PathBuf,
    dev: u64,
    ino: u64,
    mode: u32,
}

#[cfg(target_os = "linux")]
enum LinkOutcome {
    Linked,
    Skip,
    Stop,
}

/// Replaces regular files in `build/prefix/drive_c/windows` that match a file of the same name, size and bytes in
/// `build/lib` with read-only hard links to `build/lib`. Returns false if `stop` cut the pass short.
#[cfg(target_os = "linux")]
fn share_prefix_files(build: &Path, stop: &dyn Fn() -> bool) -> bool {
    use std::collections::HashMap;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let prefix = prefix_of(build);
    let lib = build.join("lib");
    let windows = prefix.join("drive_c/windows");
    if !prefix_ready(&prefix) || !lib.is_dir() || !windows.is_dir() {
        return true;
    }

    let mut lib_files: HashMap<(Vec<u8>, u64), Vec<LibFile>> = HashMap::new();
    let mut dirs = vec![lib];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if stop() {
                return false;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                dirs.push(path);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if !meta.file_type().is_file() || meta.len() == 0 {
                continue;
            }
            let key = (entry.file_name().as_bytes().to_ascii_lowercase(), meta.len());
            lib_files.entry(key).or_default().push(LibFile {
                path,
                dev: meta.dev(),
                ino: meta.ino(),
                mode: meta.mode(),
            });
        }
    }

    let mut buf_a = vec![0u8; 64 * 1024];
    let mut buf_b = vec![0u8; 64 * 1024];
    let mut dirs = vec![windows];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if stop() {
                return false;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                dirs.push(path);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let file_name = entry.file_name();
            if file_name.as_bytes().ends_with(LINK_TEMP.as_bytes()) {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if !meta.file_type().is_file() || meta.len() == 0 {
                continue;
            }
            let key = (file_name.as_bytes().to_ascii_lowercase(), meta.len());
            let Some(candidates) = lib_files.get_mut(&key) else { continue };

            // Already linked to one of the `lib` files: skip rename (POSIX rename on the same inode is a no-op
            // that would leave the temporary link behind) and make sure it is read-only.
            if let Some(lib) = candidates.iter_mut().find(|c| c.dev == meta.dev() && c.ino == meta.ino()) {
                if meta.mode() & 0o222 != 0 && make_read_only(&lib.path, meta.mode()).is_ok() {
                    lib.mode = meta.mode() & !0o222;
                }
                continue;
            }

            for lib in candidates.iter_mut() {
                if lib.dev != meta.dev() {
                    return true;
                }
                if !same_bytes(&path, &lib.path, &mut buf_a, &mut buf_b).unwrap_or(false) {
                    continue;
                }
                match replace_with_link(&path, lib) {
                    LinkOutcome::Linked | LinkOutcome::Skip => break,
                    LinkOutcome::Stop => return true,
                }
            }
        }
    }

    let _ = std::fs::write(prefix.join(LINKED), b"");
    true
}

#[cfg(not(target_os = "linux"))]
fn share_prefix_files(_: &Path, _: &dyn Fn() -> bool) -> bool {
    true
}

#[cfg(target_os = "linux")]
fn replace_with_link(prefix_file: &Path, lib: &mut LibFile) -> LinkOutcome {
    // Strip write bits on the `lib` inode before creating any link so no writable hard link ever exists:
    // Wine's automatic prefix update truncates writable files in place, which would empty `lib`.
    if lib.mode & 0o222 != 0 {
        if let Err(e) = make_read_only(&lib.path, lib.mode) {
            return if fatal_link_error(&e) { LinkOutcome::Stop } else { LinkOutcome::Skip };
        }
        lib.mode &= !0o222;
    }
    let Some(name) = prefix_file.file_name() else {
        return LinkOutcome::Skip;
    };
    let mut tmp_name = name.to_os_string();
    tmp_name.push(LINK_TEMP);
    let tmp = prefix_file.with_file_name(tmp_name);
    let _ = std::fs::remove_file(&tmp);
    if let Err(e) = std::fs::hard_link(&lib.path, &tmp) {
        return if fatal_link_error(&e) { LinkOutcome::Stop } else { LinkOutcome::Skip };
    }
    if let Err(e) = std::fs::rename(&tmp, prefix_file) {
        let _ = std::fs::remove_file(&tmp);
        return if fatal_link_error(&e) { LinkOutcome::Stop } else { LinkOutcome::Skip };
    }
    LinkOutcome::Linked
}

#[cfg(target_os = "linux")]
fn make_read_only(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o555))
}

#[cfg(target_os = "linux")]
fn fatal_link_error(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(
            libc::EXDEV
                | libc::EROFS
                | libc::EPERM
                | libc::EACCES
                | libc::EOPNOTSUPP
                | libc::ENOSYS
                | libc::ENOSPC
                | libc::EDQUOT
        )
    )
}

#[cfg(target_os = "linux")]
fn same_bytes(a: &Path, b: &Path, buf_a: &mut [u8], buf_b: &mut [u8]) -> std::io::Result<bool> {
    let mut fa = std::fs::File::open(a)?;
    let mut fb = std::fs::File::open(b)?;
    loop {
        let na = read_full(&mut fa, buf_a)?;
        let nb = read_full(&mut fb, buf_b)?;
        if na != nb || buf_a[..na] != buf_b[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

#[cfg(target_os = "linux")]
fn read_full(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::io::Read;
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn release(tag: &str, at: &str, names: &[&str]) -> serde_json::Value {
        let assets: Vec<_> = names
            .iter()
            .map(|n| serde_json::json!({"name": n, "browser_download_url": format!("https://x/{n}")}))
            .collect();
        serde_json::json!({"tag_name": tag, "published_at": at, "prerelease": false, "assets": assets})
    }

    /// A version as the tests need it: a Wine that only says it ran.
    fn fake(root: &Path, version: &str) -> PathBuf {
        let build = root.join(version);
        std::fs::create_dir_all(build.join("bin")).unwrap();
        std::fs::write(program(&build), "#!/bin/sh\n").unwrap();
        build
    }

    #[test]
    fn the_version_this_podrace_wants_is_used() {
        let data = tempfile::tempdir().unwrap();
        let look = || look(data.path(), Kind::Proton, &[], |_| panic!("went online"));
        let root = Kind::Proton.folder(data.path());
        // One that doesn't work here isn't downloaded again, and the one from before stays.
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(REFUSED), PROTON).unwrap();
        assert!(look().unwrap_err().contains(PROTON));
        fake(&root, "10.0-9");
        switch(&root, "10.0-9").unwrap();
        assert_eq!(look(), Ok(Status::Current("10.0-9".into())));
        fake(&root, PROTON);
        switch(&root, PROTON).unwrap();
        assert_eq!(look(), Ok(Status::Current(PROTON.into())));
    }

    #[test]
    fn a_prefix_keeps_its_own_wine_when_the_version_changes() {
        let data = tempfile::tempdir().unwrap();
        let root = Kind::Proton.folder(data.path());
        assert_eq!(current(data.path(), Kind::Proton), None);
        let old = fake(&root, "11.0-3");
        switch(&root, "11.0-3").unwrap();
        assert_eq!(current(data.path(), Kind::Proton), Some(("11.0-3".into(), old.clone())));
        let started_with = prefix_of(&old);
        let new = fake(&root, "11.0-4");
        switch(&root, "11.0-4").unwrap();
        assert_eq!(current(data.path(), Kind::Proton).unwrap().0, "11.0-4");
        assert_eq!(program_for(&started_with), Some(program(&old)));
        assert_eq!(program_for(&prefix_of(&new)), Some(program(&new)));
        assert_eq!(program_for(&data.path().join("pc-wine")), None);
        clean_up(data.path(), false);
        assert!(new.is_dir() && !old.exists());
        // A version that has gone missing isn't used.
        std::fs::remove_dir_all(&new).unwrap();
        assert_eq!(current(data.path(), Kind::Proton), None);
    }

    #[test]
    fn a_version_that_runs_is_not_deleted() {
        let data = tempfile::tempdir().unwrap();
        let root = Kind::Proton.folder(data.path());
        let old = fake(&root, "11.0-3");
        fake(&root, "11.0-4");
        switch(&root, "11.0-4").unwrap();
        std::fs::copy("/bin/sleep", old.join("bin/server")).unwrap();
        let mut game = std::process::Command::new(old.join("bin/server")).arg("30").spawn().unwrap();
        // It can return just before /proc shows the new program.
        let exe = format!("/proc/{}/exe", game.id());
        for _ in 0..1000 {
            if std::fs::read_link(&exe).is_ok_and(|exe| exe.ends_with("bin/server")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        clean_up(data.path(), false);
        assert!(old.is_dir());
        game.kill().unwrap();
        game.wait().unwrap();
        clean_up(data.path(), false);
        assert!(!old.exists());
    }

    #[test]
    fn unpacks_the_one_folder_without_what_only_compilers_need() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("wine.tar.xz");
        let mut tar = tar::Builder::new(liblzma::write::XzEncoder::new(std::fs::File::create(&file).unwrap(), 0));
        for name in ["bin/wine", "lib/wine/i386-windows/libd3d9.a", "include/wine/windows.h"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(2);
            header.set_mode(0o755);
            tar.append_data(&mut header, format!("wine-proton-11.0-3/{name}"), &b"hi"[..]).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        let to = data.path().join("11.0-3");
        std::fs::create_dir(&to).unwrap();
        std::fs::write(to.join("left over"), "").unwrap();
        unpack(&file, &to).unwrap();
        assert!(program(&to).is_file());
        assert!(!to.join("lib").exists() && !to.join("include").exists() && !to.join("left over").exists());
        std::fs::write(&file, "cut off").unwrap();
        assert!(unpack(&file, &to).is_err());
        assert!(program(&to).is_file());
    }

    #[test]
    fn the_wine_for_wayland_is_one_version_with_a_folder_of_its_own() {
        let wine = release("11.23", "2026-11-29T18:23:06Z", &["wine-11.23-amd64-wow64.tar.xz", "sha256sums.txt"]);
        assert_eq!(build_of(&wine, "").unwrap().url, "https://x/wine-11.23-amd64-wow64.tar.xz");
        let file = "wine-proton-11.0-3-amd64-wow64.tar.xz";
        let proton = release("proton-11.0-3", "2026-11-25T12:01:28Z", &[file, "sha256sums.txt"]);
        assert_eq!(build_of(&proton, "proton-").unwrap().url, format!("https://x/{file}"));
        assert_eq!((name("11.23"), name("11.0-3")), ("Wine 11.23".into(), "Proton 11.0-3".into()));

        let data = tempfile::tempdir().unwrap();
        let (proton, wayland) = (Kind::Proton.folder(data.path()), Kind::Wayland.folder(data.path()));
        let (a, b) = (fake(&proton, "11.0-3"), fake(&wayland, "11.23"));
        switch(&proton, "11.0-3").unwrap();
        switch(&wayland, "11.23").unwrap();
        assert!(!on_wayland(&prefix_of(&a)) && on_wayland(&prefix_of(&b)));
        assert!(!on_wayland(&data.path().join("pc-wine")));
        clean_up(data.path(), true);
        assert!(a.is_dir() && b.is_dir());
        clean_up(data.path(), false);
        assert!(a.is_dir() && !b.exists());
        assert_eq!(current(data.path(), Kind::Wayland), None);
    }

    #[test]
    fn links_duplicate_windows_files_read_only_and_leaves_others_alone() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let data = tempfile::tempdir().unwrap();
        let build = fake(&Kind::Proton.folder(data.path()), "11.0-3");
        let lib32 = build.join("lib/wine/i386-windows");
        let lib64 = build.join("lib/wine/x86_64-windows");
        let sys32 = prefix_of(&build).join("drive_c/windows/system32");
        let wow64 = prefix_of(&build).join("drive_c/windows/syswow64");
        let prog = prefix_of(&build).join("drive_c/Program Files");
        for dir in [&lib32, &lib64, &sys32, &wow64, &prog] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(prefix_of(&build).join(".podrace-ready"), b"").unwrap();

        // Exact match (0o644 -> 0o444) and executable match (0o755 -> 0o555).
        std::fs::write(lib64.join("same.dll"), b"same-dll-bytes").unwrap();
        std::fs::set_permissions(lib64.join("same.dll"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(sys32.join("same.dll"), b"same-dll-bytes").unwrap();

        std::fs::write(lib64.join("tool.exe"), b"exe-bytes").unwrap();
        std::fs::set_permissions(lib64.join("tool.exe"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(sys32.join("tool.exe"), b"exe-bytes").unwrap();

        // Same name and size in i386 and x86_64 lib dirs with different bytes: each links to its own match.
        std::fs::write(lib32.join("arch.dll"), b"32-bit!").unwrap();
        std::fs::write(lib64.join("arch.dll"), b"64-bit!").unwrap();
        std::fs::write(wow64.join("arch.dll"), b"32-bit!").unwrap();
        std::fs::write(sys32.join("arch.dll"), b"64-bit!").unwrap();

        // Different case in prefix vs lib, plus two files differing only in case in the same directory.
        std::fs::write(lib32.join("case.dll"), b"case-bytes").unwrap();
        std::fs::write(sys32.join("Case.DLL"), b"case-bytes").unwrap();
        std::fs::write(sys32.join("case.dll"), b"case-bytes").unwrap();

        // Same name, different bytes: stays separate and writable.
        std::fs::write(lib64.join("changed.dll"), b"from-lib").unwrap();
        std::fs::write(sys32.join("changed.dll"), b"modified").unwrap();

        // Outside drive_c/windows: untouched.
        std::fs::write(prog.join("same.dll"), b"same-dll-bytes").unwrap();

        // Symlink inside drive_c/windows: untouched.
        std::os::unix::fs::symlink(sys32.join("changed.dll"), sys32.join("same-link.dll")).unwrap();

        // Leftover temp link from a killed pass: cleaned up.
        std::fs::write(sys32.join(format!("old.dll{LINK_TEMP}")), b"stale").unwrap();

        assert!(share_prefix_files(&build, &|| false));
        assert!(prefix_of(&build).join(LINKED).is_file());
        assert!(!sys32.join(format!("old.dll{LINK_TEMP}")).exists());

        let linked = |a: PathBuf, b: PathBuf| {
            let (ma, mb) = (std::fs::symlink_metadata(&a).unwrap(), std::fs::symlink_metadata(&b).unwrap());
            ma.dev() == mb.dev() && ma.ino() == mb.ino() && ma.mode() & 0o222 == 0
        };
        assert!(linked(sys32.join("same.dll"), lib64.join("same.dll")));
        assert_eq!(std::fs::symlink_metadata(lib64.join("same.dll")).unwrap().mode() & 0o777, 0o444);
        assert!(linked(sys32.join("tool.exe"), lib64.join("tool.exe")));
        assert_eq!(std::fs::symlink_metadata(lib64.join("tool.exe")).unwrap().mode() & 0o777, 0o555);
        assert!(linked(wow64.join("arch.dll"), lib32.join("arch.dll")));
        assert!(linked(sys32.join("arch.dll"), lib64.join("arch.dll")));
        assert!(linked(sys32.join("Case.DLL"), lib32.join("case.dll")));
        assert!(linked(sys32.join("case.dll"), lib32.join("case.dll")));

        // Unmatched, outside windows, and symlink stay untouched.
        assert_eq!(std::fs::symlink_metadata(sys32.join("changed.dll")).unwrap().nlink(), 1);
        assert_ne!(std::fs::symlink_metadata(sys32.join("changed.dll")).unwrap().mode() & 0o200, 0);
        assert_eq!(std::fs::symlink_metadata(prog.join("same.dll")).unwrap().nlink(), 1);
        assert!(std::fs::symlink_metadata(sys32.join("same-link.dll")).unwrap().file_type().is_symlink());

        // Deleting a version with read-only linked files still works.
        std::fs::remove_dir_all(&build).unwrap();
        assert!(!build.exists());
    }

    #[test]
    fn linking_is_idempotent_and_handles_read_only_folder_quietly() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let data = tempfile::tempdir().unwrap();
        let build = fake(&Kind::Proton.folder(data.path()), "11.0-3");
        let lib = build.join("lib/wine/x86_64-windows");
        let sys32 = prefix_of(&build).join("drive_c/windows/system32");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&sys32).unwrap();
        std::fs::write(prefix_of(&build).join(".podrace-ready"), b"").unwrap();

        // Pre-existing writable hard link (e.g. partial pass): made read-only with no leftover temp file.
        std::fs::write(lib.join("a.dll"), b"alpha").unwrap();
        std::fs::hard_link(lib.join("a.dll"), sys32.join("a.dll")).unwrap();
        std::fs::write(lib.join("b.dll"), b"beta").unwrap();
        std::fs::write(sys32.join("b.dll"), b"beta").unwrap();

        // Stopped halfway: returns false and does not write the marker.
        assert!(!share_prefix_files(&build, &|| true));
        assert!(!prefix_of(&build).join(LINKED).exists());

        // Full run finishes, fixes the already-linked file's permissions, and leaves no temp file.
        assert!(share_prefix_files(&build, &|| false));
        assert!(prefix_of(&build).join(LINKED).is_file());
        assert!(!sys32.join(format!("a.dll{LINK_TEMP}")).exists());
        assert_eq!(std::fs::symlink_metadata(lib.join("a.dll")).unwrap().mode() & 0o222, 0);
        assert_eq!(
            std::fs::symlink_metadata(sys32.join("b.dll")).unwrap().ino(),
            std::fs::symlink_metadata(lib.join("b.dll")).unwrap().ino()
        );

        // Read-only windows directory: stops quietly without corrupting files or writing the marker.
        let ro_build = fake(&Kind::Proton.folder(data.path()), "11.0-4");
        let ro_lib = ro_build.join("lib/wine/x86_64-windows");
        let ro_sys32 = prefix_of(&ro_build).join("drive_c/windows/system32");
        std::fs::create_dir_all(&ro_lib).unwrap();
        std::fs::create_dir_all(&ro_sys32).unwrap();
        std::fs::write(prefix_of(&ro_build).join(".podrace-ready"), b"").unwrap();
        std::fs::write(ro_lib.join("c.dll"), b"gamma").unwrap();
        std::fs::write(ro_sys32.join("c.dll"), b"gamma").unwrap();
        std::fs::set_permissions(&ro_sys32, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(share_prefix_files(&ro_build, &|| false));
        std::fs::set_permissions(&ro_sys32, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!prefix_of(&ro_build).join(LINKED).exists());
        assert_eq!(std::fs::read(ro_sys32.join("c.dll")).unwrap(), b"gamma");
        assert_eq!(std::fs::symlink_metadata(ro_sys32.join("c.dll")).unwrap().nlink(), 1);
    }

    #[test]
    fn background_share_pass_waits_for_idle_and_skips_in_use_wine() {
        use std::os::unix::fs::MetadataExt;
        use std::sync::Arc;

        let data = tempfile::tempdir().unwrap();
        let root = Kind::Proton.folder(data.path());
        let build = fake(&root, "11.0-3");
        switch(&root, "11.0-3").unwrap();
        let lib = build.join("lib/wine/x86_64-windows");
        let sys32 = prefix_of(&build).join("drive_c/windows/system32");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&sys32).unwrap();
        std::fs::write(prefix_of(&build).join(".podrace-ready"), b"").unwrap();
        std::fs::write(lib.join("d.dll"), b"delta").unwrap();
        std::fs::write(sys32.join("d.dll"), b"delta").unwrap();

        // System Wine's pc-wine is never touched.
        let pc_wine = data.path().join("pc-wine/drive_c/windows/system32");
        std::fs::create_dir_all(&pc_wine).unwrap();
        std::fs::write(data.path().join("pc-wine/.podrace-ready"), b"").unwrap();
        std::fs::write(pc_wine.join("d.dll"), b"delta").unwrap();

        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let settled = Instant::now() - Duration::from_secs(5);
        let mut pass = SharePass::default();

        // Busy: does not start.
        assert_eq!(pass.poll_with(data.path(), settled, true, &wake, true), None);
        assert!(matches!(pass.state, ShareState::Pending { .. }));
        assert!(!prefix_of(&build).join(LINKED).exists());

        // A process running from this Wine: pauses and asks to retry later without linking.
        std::fs::copy("/bin/sleep", build.join("bin/server")).unwrap();
        let mut running = std::process::Command::new(build.join("bin/server")).arg("30").spawn().unwrap();
        let exe = format!("/proc/{}/exe", running.id());
        for _ in 0..1000 {
            if std::fs::read_link(&exe).is_ok_and(|p| p.ends_with("bin/server")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(pass.poll_with(data.path(), settled, false, &wake, true), None);
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if let Some(wait) = pass.poll_with(data.path(), settled, false, &wake, true) {
                assert_eq!(wait, SHARE_RETRY);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(pass.state, ShareState::Pending { after: Some(_) }));
        assert!(!prefix_of(&build).join(LINKED).exists());
        running.kill().unwrap();
        running.wait().unwrap();

        // Idle and unused: links in the background and finishes.
        let mut pass = SharePass::default();
        assert_eq!(pass.poll_with(data.path(), settled, false, &wake, true), None);
        let until = Instant::now() + Duration::from_secs(5);
        while !matches!(pass.state, ShareState::Done) && Instant::now() < until {
            pass.poll_with(data.path(), settled, false, &wake, true);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(pass.state, ShareState::Done));
        assert!(prefix_of(&build).join(LINKED).is_file());
        assert_eq!(
            std::fs::symlink_metadata(sys32.join("d.dll")).unwrap().ino(),
            std::fs::symlink_metadata(lib.join("d.dll")).unwrap().ino()
        );
        assert_eq!(std::fs::symlink_metadata(pc_wine.join("d.dll")).unwrap().nlink(), 1);
        assert!(!data.path().join("pc-wine").join(LINKED).exists());

        // Later starts see the marker and finish immediately without spawning anything.
        let mut next_start = SharePass::default();
        assert_eq!(next_start.poll_with(data.path(), Instant::now(), false, &wake, true), None);
        assert!(matches!(next_start.state, ShareState::Done));
    }

    /// PODRACE_WINE_KIND: wayland, for that one. PODRACE_WINE_DATA: a data folder to fill. PODRACE_PC_RUNNER: podrace-pc.exe.
    #[test]
    #[ignore = "manual test that downloads Wine"]
    fn gets_the_wanted_wine() {
        let data = PathBuf::from(std::env::var_os("PODRACE_WINE_DATA").unwrap());
        let kind = if std::env::var_os("PODRACE_WINE_KIND").is_some() { Kind::Wayland } else { Kind::Proton };
        let started = Instant::now();
        let step = |status: Status| eprintln!("{:6.1} s  {}", started.elapsed().as_secs_f32(), status.doing().unwrap());
        let mut status = look(&data, kind, &[], step).unwrap();
        if let Status::Downloaded(build) = &status {
            step(Status::SettingUp(build.version.clone()));
            status = set_up(&data, kind, build, &data.join("pc-wineboot.log")).unwrap();
        }
        let (version, build) = current(&data, kind).unwrap();
        eprintln!("{:6.1} s  {}", started.elapsed().as_secs_f32(), build.display());
        assert_eq!(status, Status::Current(version));
        assert_eq!(draws(&find_runner().unwrap(), &prefix_of(&build)), Some(true));
    }
}
