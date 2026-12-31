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
/// Plain Wine changes its Wayland driver often, so this is the version the game was tried with: scaled desktops,
/// and more than one screen (docs/pc-measurements.md). Try those again before changing it.
const FOR_WAYLAND: &str = "11.23";
/// A version is taken this many days after it came out, so that one that is withdrawn never gets here.
const SETTLED_DAYS: u64 = 7;
const CURRENT: &str = "current";
/// Names the last version that didn't work on this computer, which isn't tried again.
const REFUSED: &str = "refused";
const DOWNLOADS: &str = ".download";
const UNPACKING: &str = ".unpack-";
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

/// Looks for a newer version and downloads it. Gives `Downloaded` or `Current`. Off the UI thread.
pub fn look(data: &Path, kind: Kind, waits: &[Duration], step: impl Fn(Status)) -> Result<Status, String> {
    step(Status::Checking);
    let get = |url: &str| update::retry(waits, std::thread::sleep, || update::get(url));
    let have = current(data, kind).map(|(version, _)| version);
    let build = match kind {
        Kind::Proton => {
            let releases = get(&format!("{RELEASES}?per_page=100"))?;
            newest(releases.as_array().map(Vec::as_slice).unwrap_or_default(), &days_ago(SETTLED_DAYS))
        }
        Kind::Wayland => {
            if let Some(version) = have.filter(|v| v == FOR_WAYLAND) {
                return Ok(Status::Current(version));
            }
            build_of(&get(&format!("{RELEASES}/tags/{FOR_WAYLAND}"))?, "")
        }
    };
    let build = build.ok_or("GitHub lists no Wine for this system")?;
    let have = current(data, kind).map(|(version, _)| version);
    if let Some(version) = have.filter(|v| kind == Kind::Proton && number(v) >= number(&build.version)) {
        return Ok(Status::Current(version));
    }
    let root = kind.folder(data);
    if std::fs::read_to_string(root.join(REFUSED)).is_ok_and(|refused| refused.trim() == build.version) {
        return match current(data, kind) {
            Some((version, _)) => Ok(Status::Current(version)),
            None => Err(format!("{} didn't work on this computer", name(&build.version))),
        };
    }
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

/// The newest Proton in GitHub's list that came out before `settled`, a time as GitHub writes it.
fn newest(releases: &[serde_json::Value], settled: &str) -> Option<Build> {
    releases
        .iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false) && !r["prerelease"].as_bool().unwrap_or(false))
        .filter(|r| r["published_at"].as_str().is_some_and(|at| at < settled))
        .filter_map(|r| build_of(r, "proton-"))
        .max_by_key(|build| number(&build.version))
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

/// The time this many days ago, as GitHub writes it.
fn days_ago(days: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    timestamp(now.as_secs().saturating_sub(days * 24 * 60 * 60))
}

fn timestamp(seconds: u64) -> String {
    // Howard Hinnant's civil_from_days, for days since 1970.
    let days = seconds / 86400 + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    let (h, m, s) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z")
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
    fn the_newest_settled_proton_is_taken() {
        let of = |v: &str| format!("wine-proton-{v}-amd64-wow64.tar.xz");
        let (a, b, c) = (of("11.0-3"), of("11.0-10"), of("11.0-11"));
        let releases = [
            release("12.0-rc2", "2026-12-01T00:00:00Z", &["wine-12.0-rc2-amd64-wow64.tar.xz", "sha256sums.txt"]),
            release("proton-11.0-11", "2026-12-20T00:00:00Z", &[&c, "sha256sums.txt"]),
            release("proton-11.0-3", "2026-11-25T12:01:28Z", &[&a, "sha256sums.txt"]),
            release("proton-11.0-10", "2026-12-02T00:00:00Z", &[&b, "sha256sums.txt"]),
            // Still being uploaded.
            release("proton-12.0-1", "2026-12-03T00:00:00Z", &["sha256sums.txt"]),
        ];
        let build = newest(&releases, "2026-12-14T00:00:00Z").unwrap();
        assert_eq!((build.version.as_str(), build.url), ("11.0-10", format!("https://x/{b}")));
        assert_eq!(newest(&releases, "2026-12-21T00:00:00Z").unwrap().version, "11.0-11");
        assert_eq!(newest(&releases, "2026-11-01T00:00:00Z"), None);
    }

    #[test]
    fn times_are_written_as_github_does() {
        assert_eq!(timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(timestamp(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(timestamp(1_798_675_200), "2026-12-31T00:00:00Z");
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
        assert_eq!(newest(&[wine], "2026-12-14T00:00:00Z"), None);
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

    /// PODRACE_WINE_KIND: wayland, for that one. PODRACE_WINE_DATA: a data folder to fill. PODRACE_PC_RUNNER: podrace-pc.exe.
    #[test]
    #[ignore = "manual test that downloads Wine"]
    fn gets_the_newest_wine() {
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
