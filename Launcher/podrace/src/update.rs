//! Updates. When Podrace opens it asks GitHub for the latest release (or, with beta releases on,
//! the newest prerelease or release that has this system's package). If that's newer, it
//! downloads this platform's package in the background and checks it against the release's
//! SHA256SUMS. The new version goes in when the player restarts Podrace from the sidebar, or
//! otherwise when Podrace closes.
//!
//! Two kinds of install update themselves:
//! - a zip unpacked anywhere the player can write: each file is swapped in place. The new ones are
//!   first written beside them as `*.new`. A running program can be renamed on Windows and Linux, so
//!   the old files move aside as `*.old`, and one still in use is deleted the next time Podrace opens.
//!   If it's cut off halfway, the next start puts the old files back (`.podrace-update` lists them).
//! - the Windows installer's (it leaves `installer.txt` beside podrace.exe): the new .msi runs
//!   once Podrace has closed. It installs per user, so it needs no administrator.
//!
//! Anywhere else (a dev build, a folder Podrace can't write) the sidebar only links the release.
//!
//! A zip install takes the small update zip (`podrace-X.Y.Z-<platform>-update.zip`) when it can:
//! the package without its emulator part (the emulator, Podrace Dolphin, their libraries), which
//! only changes when the emulator does. The update zip's `emulator.sha256` lists that part's files;
//! if this install's copies all match, the update zip is all it needs. Otherwise it downloads the
//! whole package too.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::profile::RESTARTED;

pub const REPO: &str = "ellierocks/podrace";
pub const TAG_PREFIX: &str = "podrace-v";
/// Left beside podrace.exe by the Windows installer (Tools/podrace/podrace.wxs).
pub const MSI_MARKER: &str = "installer.txt";
/// The files a zip update moved aside, one path per line, for the next start to delete.
const OLD_LIST: &str = ".podrace-old";
/// What a zip update that is under way changes, until it's done.
const JOURNAL: &str = ".podrace-update";
/// A release's packages are well under this; it bounds a download from a bad response.
const MAX_DOWNLOAD: u64 = if cfg!(test) { 1 << 10 } else { 1 << 30 };
/// Give up on a connection when nothing has come for this long. A slow one that still sends goes on.
const IDLE: Duration = Duration::from_secs(10);
/// The waits before asking for the rest of a download that was cut off. They start over whenever more of it has come.
const CUT_OFF_WAITS: [Duration; 3] = if cfg!(test) {
    [Duration::from_millis(1); 3]
} else {
    [Duration::from_secs(1), Duration::from_secs(4), Duration::from_secs(15)]
};
/// What a package's name ends in until all of it is there and checked.
const PART: &str = ".part";
/// A part that hasn't grown for this long goes, so that no server can hold an update up for good by refusing the rest.
const PART_KEPT: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// Where GitHub's last answers are kept.
static ANSWERS: OnceLock<PathBuf> = OnceLock::new();
/// In each package: the emulator part's files and their SHA-256s, in `sha256sum`'s format.
const EMULATOR_SUMS: &str = "emulator.sha256";
/// In each package: each game's number in co-op (podrace-proto), so that an update that changes neither can apply on
/// close without asking players to restart. Launchers up to 1.2.3 read link-compat.txt instead, which has the
/// higher of the two: theirs is the same only when neither has gone up.
const LINK_COMPAT_FILE: &str = "link-compat-games.txt";

#[derive(Clone, Debug, PartialEq)]
pub enum Install {
    /// Unpacked from a zip into this folder, which Podrace can write.
    Zip(PathBuf),
    /// Installed by the Windows installer into this folder.
    Msi(PathBuf),
    /// Can't update itself (why, for the log).
    Manual(String),
}

/// The folder this copy of Podrace runs from.
fn folder() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.parent().map(Path::to_path_buf)
}

/// How this copy of Podrace was installed, from where it runs.
pub fn install() -> Install {
    if cfg!(debug_assertions) {
        return Install::Manual("a development build".into());
    }
    let Some(dir) = folder() else {
        return Install::Manual("Podrace couldn't find its own folder".into());
    };
    let emulator = dir.join(format!("podrace-emu{}", std::env::consts::EXE_SUFFIX));
    if !emulator.is_file() || !dir.join("Sys").is_dir() {
        return Install::Manual("not a release install (no podrace-emu and Sys beside it)".into());
    }
    if cfg!(windows) && dir.join(MSI_MARKER).is_file() {
        return Install::Msi(dir);
    }
    let probe = dir.join(".podrace-write-test");
    match fs::write(&probe, b"") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            Install::Zip(dir)
        }
        Err(e) => Install::Manual(format!("Podrace can't write its folder: {e}")),
    }
}

/// Deletes what the last update moved aside, and old downloads. One that was cut off stays, as the rest of it may still
/// be wanted. Run once at start.
pub fn clean_up(install: &Install, downloads: &Path) {
    if let Install::Zip(dir) | Install::Msi(dir) = install {
        let list = dir.join(OLD_LIST);
        if let Ok(text) = fs::read_to_string(&list) {
            let mut kept = String::new();
            for line in text.lines().filter(|l| !l.is_empty()) {
                let path = dir.join(line);
                if path.exists() && fs::remove_file(&path).is_err() {
                    kept.push_str(line);
                    kept.push('\n');
                }
            }
            let _ = if kept.is_empty() {
                fs::remove_file(&list)
            } else {
                fs::write(&list, kept)
            };
        }
    }
    clear(downloads, |_| true);
}

/// Deletes what is in `downloads`, other than packages that were cut off and that `wanted` picks by name.
fn clear(downloads: &Path, wanted: impl Fn(&str) -> bool) {
    if downloads.is_symlink() {
        // Only the link goes, as the folder it leads to may have other things in it.
        let _ = fs::remove_dir_all(downloads);
        return;
    }
    for path in fs::read_dir(downloads).into_iter().flatten().flatten().map(|entry| entry.path()) {
        let package = path.file_name().and_then(|name| name.to_str()?.strip_suffix(PART));
        let recent = |at: std::time::SystemTime| at.elapsed().is_ok_and(|ago| ago < PART_KEPT);
        let usable = fs::symlink_metadata(&path).is_ok_and(|part| part.is_file() && part.modified().is_ok_and(recent));
        if !(usable && package.is_some_and(&wanted)) {
            let _ = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        }
    }
}

pub type Version = (u32, u32, u32);

pub fn parse_version(text: &str) -> Option<Version> {
    let mut parts = text.trim().split('.').map(|p| p.parse::<u32>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

fn platform() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("windows-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x64")
    } else {
        None
    }
}

/// The package this platform installs from a release, by name.
fn package_name(install: &Install, version: &str) -> Option<String> {
    let ext = match install {
        Install::Msi(_) => "msi",
        _ => "zip",
    };
    Some(format!("podrace-{version}-{}.{ext}", platform()?))
}

/// The update zip, the package without its emulator part, for a writable install (zip or per-user
/// Windows MSI).
fn update_name(install: &Install, version: &str) -> Option<String> {
    match install {
        Install::Zip(_) | Install::Msi(_) => {
            Some(format!("podrace-{version}-{}-update.zip", platform()?))
        }
        Install::Manual(_) => None,
    }
}

fn dir_writable(dir: &Path) -> bool {
    let probe = dir.join(".podrace-write-test");
    if fs::write(&probe, b"").is_ok() {
        let _ = fs::remove_file(&probe);
        true
    } else {
        false
    }
}

/// What a package's `LINK_COMPAT_FILE` says.
fn link_compat_lines(gc: u32, pc: u32) -> [String; 2] {
    [format!("gc {gc}"), format!("pc {pc}")]
}

fn same_link_compat(staged: &Path) -> bool {
    fs::read_to_string(staged.join(LINK_COMPAT_FILE))
        .is_ok_and(|text| text.lines().eq(link_compat_lines(podrace_proto::GC_LINK_COMPAT, podrace_proto::PC_LINK_COMPAT)))
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    /// The release's page, for a player to download it by hand.
    pub page: String,
    package: Option<(String, String)>,
    /// The update zip, when the release has one (from 0.2.3 on).
    update: Option<(String, String)>,
    sums: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Status {
    /// Asking GitHub for releases.
    Checking,
    /// GitHub had nothing newer.
    UpToDate,
    /// GitHub couldn't be asked, however often this check tried.
    CheckFailed(String),
    /// Downloading this version.
    Downloading(String),
    /// Downloaded and checked: installs on restart or close.
    Ready(Ready),
    /// A newer release this install can't take by itself.
    Manual(Release),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Ready {
    pub version: String,
    /// The unpacked zip (its `podrace` folder's contents), or the .msi.
    pub staged: PathBuf,
    /// Swap files directly into the install folder (true for zip updates and fast MSI hotfixes).
    pub in_place: bool,
    /// Both games' numbers in co-op and the emulator are unchanged: apply quietly on close with no restart prompt.
    pub silent: bool,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_resolve(Some(IDLE))
        .timeout_connect(Some(IDLE))
        .timeout_recv_response(Some(IDLE))
        .timeout_per_read(Some(IDLE))
        .user_agent(concat!("podrace/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Keeps GitHub's answers in this folder, so that it only sends what has changed. Call it once, at start.
pub fn keep_answers(folder: PathBuf) {
    let _ = fs::create_dir_all(&folder);
    let _ = ANSWERS.set(folder);
}

/// Where the answer to this address is kept.
fn kept_at(folder: &Path, url: &str) -> PathBuf {
    folder.join(url.replace(|c: char| !c.is_ascii_alphanumeric(), "_"))
}

/// An answer that was kept, and the tag GitHub gave it, which is the file's first line. None if either is damaged.
fn kept(file: &Path) -> Option<(String, serde_json::Value)> {
    let text = fs::read_to_string(file).ok()?;
    let (tag, json) = text.split_once('\n')?;
    let sendable = !tag.is_empty() && tag.bytes().all(|b| b == b' ' || b.is_ascii_graphic());
    Some((sendable.then(|| tag.to_owned())?, serde_json::from_str(json).ok()?))
}

/// Both the check with betas on and the news read this one.
fn recent_url() -> String {
    format!("https://api.github.com/repos/{REPO}/releases?per_page=50")
}

/// What `recent` gave the last time, if it was kept.
pub fn kept_recent() -> Option<serde_json::Value> {
    Some(kept(&kept_at(ANSWERS.get()?, &recent_url()))?.1)
}

/// The newest release to update to, if it's newer than `current`: the latest stable release, or
/// with `beta`, the newest release or prerelease (main's builds go out as prereleases until one is
/// promoted).
pub fn check(install: &Install, current: &str, beta: bool) -> Result<Option<Release>, String> {
    if !beta {
        let json = get_kept(
            &format!("https://api.github.com/repos/{REPO}/releases/latest"),
            ANSWERS.get().map(PathBuf::as_path),
        )?;
        return Ok(release_from(install, current, &json));
    }
    let json = recent()?;
    Ok(newest(
        install,
        current,
        json.as_array().map(Vec::as_slice).unwrap_or_default(),
    ))
}

/// Calls `check` until it answers, sleeping for each of `waits` between tries. The last error if none did.
pub fn retry<T>(
    waits: &[Duration],
    sleep: impl Fn(Duration),
    mut check: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    for &wait in waits {
        match check() {
            Err(e) => eprintln!("Podrace: {e}; trying again in {} s", wait.as_secs()),
            answer => return answer,
        }
        sleep(wait);
    }
    check()
}

/// The recent releases, which the check with betas on and the news (news.rs) both read.
pub fn recent() -> Result<serde_json::Value, String> {
    // One at a time, as the second then gets what the first one kept.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    get_kept(&recent_url(), ANSWERS.get().map(PathBuf::as_path))
}

pub(crate) fn get(url: &str) -> Result<serde_json::Value, String> {
    get_kept(url, None)
}

/// `folder`: where the last answer is, and this one goes.
fn get_kept(url: &str, folder: Option<&Path>) -> Result<serde_json::Value, String> {
    let file = folder.map(|folder| kept_at(folder, url));
    let before = file.as_deref().and_then(kept);
    let mut request = agent()
        .get(url)
        .header("Accept", "application/vnd.github+json");
    if let Some((tag, _)) = &before {
        request = request.header("If-None-Match", tag);
    }
    let mut answer = request
        .call()
        .map_err(|e| format!("couldn't ask GitHub for releases: {e}"))?;
    if let (304, Some((_, json))) = (answer.status().as_u16(), before) {
        return Ok(json);
    }
    let whole = answer.status().as_u16() == 200;
    let tag = answer.headers().get("etag").filter(|_| whole).and_then(|tag| tag.to_str().ok()).map(str::to_owned);
    let text = answer
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("couldn't read GitHub's answer: {e}"))?;
    let json = serde_json::from_str(&text).map_err(|e| format!("GitHub's answer isn't JSON: {e}"))?;
    if let (Some(file), Some(tag)) = (file, tag) {
        let _ = fs::write(file, format!("{tag}\n{text}"));
    }
    Ok(json)
}

/// The highest version in `releases` that's newer than `current` and ready for this system. One
/// still waiting for this system's package gives way to the next one down.
fn newest(install: &Install, current: &str, releases: &[serde_json::Value]) -> Option<Release> {
    let mut found: Vec<Release> = releases
        .iter()
        .filter(|json| !json["draft"].as_bool().unwrap_or(false))
        .filter_map(|json| release_from(install, current, json))
        .collect();
    found.sort_by_key(|release| parse_version(&release.version));
    found.pop()
}

/// One release from GitHub's JSON, if it's newer than `current` and has this system's package.
fn release_from(install: &Install, current: &str, json: &serde_json::Value) -> Option<Release> {
    let tag = json["tag_name"].as_str().unwrap_or_default();
    let version = tag.strip_prefix(TAG_PREFIX)?;
    match (parse_version(version), parse_version(current)) {
        (Some(latest), Some(current)) if latest > current => {}
        _ => return None,
    }
    let assets: Vec<(String, String)> = json["assets"]
        .as_array()
        .map(|assets| {
            assets
                .iter()
                .filter_map(|a| {
                    Some((
                        a["name"].as_str()?.to_string(),
                        a["browser_download_url"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let find = |name: &str| assets.iter().find(|(n, _)| n == name).cloned();
    let name = package_name(install, version);
    let package = name.as_deref().and_then(find);
    let update = update_name(install, version).as_deref().and_then(find);
    let sums = find("SHA256SUMS").map(|(_, url)| url);
    // A release goes out with Linux's package and gets Windows' when that build finishes (SHA256SUMS
    // first, then the package): until this system's package is up, there's nothing to update to.
    if name.is_some() && (package.is_none() || sums.is_none()) {
        return None;
    }
    Some(Release {
        version: version.to_string(),
        page: json["html_url"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("https://github.com/{REPO}/releases/tag/{tag}")),
        package,
        update,
        sums,
    })
}

/// Downloads what `install` needs of the release, checks it, and unpacks a zip: the update zip
/// alone when this install's emulator part matches the release's and the folder is writable,
/// otherwise calls `on_full_download` and fetches the whole package.
pub fn download(
    install: &Install,
    release: &Release,
    downloads: &Path,
    on_full_download: impl FnOnce(),
) -> Result<Ready, String> {
    let (Some((name, url)), Some(sums_url)) = (&release.package, &release.sums) else {
        return Err(format!(
            "Podrace {} has no package for this system",
            release.version
        ));
    };
    let agent = agent();
    let sums = agent
        .get(sums_url)
        .call()
        .map_err(|e| format!("couldn't download SHA256SUMS: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("couldn't read SHA256SUMS: {e}"))?;

    // What an earlier try unpacked may be half of it, and what it downloaded another version's.
    clear(downloads, |have| [&release.package, &release.update].into_iter().flatten().any(|(name, _)| name == have));
    fs::create_dir_all(downloads)
        .map_err(|e| format!("couldn't make {}: {e}", downloads.display()))?;
    let staged = downloads.join(format!("podrace-{}", release.version));

    let in_place_dir = match install {
        Install::Zip(dir) => Some(dir.as_path()),
        Install::Msi(dir) if dir_writable(dir) => Some(dir.as_path()),
        _ => None,
    };
    if let (Some(dir), Some((update, update_url))) = (in_place_dir, &release.update) {
        let small = match fetch(&agent, &sums, update, update_url, downloads) {
            // The whole package would have to come through the same connection, and it's larger than the rest of this.
            Err(stopped) if stopped.cut_off => return Err(stopped.why),
            fetched => fetched.map_err(|stopped| stopped.why),
        };
        // Any other trouble with the update zip only costs the whole package.
        let small = small.and_then(|file| {
            unpack(&file, &staged, false)?;
            let _ = fs::remove_file(&file);
            let list = fs::read_to_string(staged.join(EMULATOR_SUMS))
                .map_err(|e| format!("{update} has no {EMULATOR_SUMS}: {e}"))?;
            emulator_matches(&list, dir)
        });
        match small {
            Ok(true) => {
                let silent = same_link_compat(&staged);
                return Ok(Ready {
                    version: release.version.clone(),
                    staged,
                    in_place: true,
                    silent,
                });
            }
            Ok(false) => eprintln!(
                "podrace: Podrace {}'s emulator is new: downloading the whole package",
                release.version
            ),
            Err(e) => eprintln!("podrace: {e}; downloading the whole package"),
        }
        let _ = fs::remove_dir_all(&staged);
    }

    on_full_download();
    let file = fetch(&agent, &sums, name, url, downloads).map_err(|stopped| stopped.why)?;
    let (staged, in_place) = match install {
        Install::Msi(_) => (file, false),
        _ => {
            unpack(&file, &staged, true)?;
            let _ = fs::remove_file(&file);
            (staged, true)
        }
    };
    Ok(Ready {
        version: release.version.clone(),
        staged,
        in_place,
        silent: false,
    })
}

/// Downloads `name` as `fetch` does, with the list of sums from `sums_url`. A copy from an earlier try that matches
/// is kept as it is.
pub(crate) fn fetch_listed(sums_url: &str, name: &str, url: &str, downloads: &Path) -> Result<PathBuf, String> {
    let agent = agent();
    let sums = agent
        .get(sums_url)
        .call()
        .and_then(|mut answer| answer.body_mut().read_to_string())
        .map_err(|e| format!("couldn't download the sums of {name}: {e}"))?;
    let file = downloads.join(name);
    if sha256(&file).is_ok_and(|have| listed(&sums, name).as_ref() == Some(&have)) {
        return Ok(file);
    }
    clear(downloads, |have| have == name);
    fetch(&agent, &sums, name, url, downloads).map_err(|stopped| stopped.why)
}

fn sha256(file: &Path) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut fs::File::open(file)?, &mut hasher)?;
    Ok(hex(hasher.finalize().as_slice()))
}

/// The SHA-256 that `sums` has for `name`.
fn listed(sums: &str, name: &str) -> Option<String> {
    sums.lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, file)| file.trim().trim_start_matches('*') == name)
        .map(|(hash, _)| hash.to_ascii_lowercase())
}

/// Why there is no package.
#[derive(Debug)]
struct Stopped {
    why: String,
    /// The connection was the reason, so the rest may still come.
    cut_off: bool,
    /// Another try may do better.
    again: bool,
}

impl Stopped {
    fn cut_off(why: String) -> Self {
        Stopped { why, cut_off: true, again: true }
    }

    fn for_good(why: String) -> Self {
        Stopped { why, cut_off: false, again: false }
    }
}

/// Downloads `name` into `downloads` and checks it against its line in `sums`. What had come of one that was cut off
/// stays, and this asks only for the rest, also after another start.
fn fetch(
    agent: &ureq::Agent,
    sums: &str,
    name: &str,
    url: &str,
    downloads: &Path,
) -> Result<PathBuf, Stopped> {
    let expected = listed(sums, name).ok_or_else(|| Stopped::for_good(format!("SHA256SUMS doesn't list {name}")))?;
    let (file, part) = (downloads.join(name), downloads.join(format!("{name}{PART}")));
    let (mut waits, mut most) = (CUT_OFF_WAITS.iter(), 0);
    while let Err(stopped) = fetch_rest(agent, name, url, &part) {
        let have = fs::metadata(&part).map_or(0, |about| about.len());
        if have > most {
            (waits, most) = (CUT_OFF_WAITS.iter(), have);
        }
        let Some(wait) = waits.next().filter(|_| stopped.again) else {
            if !stopped.cut_off {
                // A server that refuses the rest may still send all of it. And a full disk needs its room back.
                let _ = fs::remove_file(&part);
            }
            return Err(stopped);
        };
        std::thread::sleep(*wait);
    }
    if sha256(&part).ok().as_ref() != Some(&expected) {
        let _ = fs::remove_file(&part);
        return Err(Stopped::for_good(format!("{name} doesn't match its SHA-256 in SHA256SUMS")));
    }
    fs::rename(&part, &file).map_err(|e| Stopped::for_good(format!("couldn't save {name}: {e}")))?;
    Ok(file)
}

/// Adds to `part` what it lacks of a package.
fn fetch_rest(agent: &ureq::Agent, name: &str, url: &str, part: &Path) -> Result<(), Stopped> {
    let have = fs::metadata(part).map_or(0, |about| about.len());
    // The zips are packed already.
    let mut request = agent.get(url).header("Accept-Encoding", "identity");
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let mut answer = match request.call() {
        Ok(answer) => answer,
        // There is no more of it. Its sum says whether that's right.
        Err(ureq::Error::StatusCode(416)) => return Ok(()),
        Err(e) => {
            let why = format!("couldn't download {name}: {e}");
            return Err(match e {
                ureq::Error::StatusCode(status) => Stopped { why, cut_off: false, again: status >= 500 },
                _ => Stopped::cut_off(why),
            });
        }
    };
    // Any other answer than 206 is the package from its start.
    let rest = answer.status().as_u16() == 206;
    let save = |e: std::io::Error| Stopped::for_good(format!("couldn't save {name}: {e}"));
    let mut out =
        fs::OpenOptions::new().create(true).write(true).append(rest).truncate(!rest).open(part).map_err(save)?;
    let mut size = if rest { have } else { 0 };
    let mut reader = answer.body_mut().as_reader();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = reader
            .read(&mut buffer)
            .map_err(|e| Stopped::cut_off(format!("the download of {name} broke off: {e}")))?;
        size += n as u64;
        if n == 0 {
            return Ok(());
        } else if size > MAX_DOWNLOAD {
            return Err(Stopped::for_good(format!("{name} is too large to be a package")));
        }
        out.write_all(&buffer[..n]).map_err(save)?;
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether each file `list` names (`sha256sum` lines, paths relative to the package) is in `dir`
/// with that SHA-256. An empty list or an unsafe path never matches.
fn emulator_matches(list: &str, dir: &Path) -> Result<bool, String> {
    let mut any = false;
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let Some((hash, path)) = line.split_once(char::is_whitespace) else {
            return Err(format!("{EMULATOR_SUMS} has a bad line: {line}"));
        };
        let path = Path::new(path.trim().trim_start_matches('*'));
        if !path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(format!(
                "{EMULATOR_SUMS} has an unsafe path: {}",
                path.display()
            ));
        }
        let Ok(mut file) = fs::File::open(dir.join(path)) else {
            return Ok(false);
        };
        let mut hasher = Sha256::new();
        if std::io::copy(&mut file, &mut hasher).is_err() {
            return Ok(false);
        }
        if hex(hasher.finalize().as_slice()) != hash.to_ascii_lowercase() {
            return Ok(false);
        }
        any = true;
    }
    Ok(any)
}

/// Unpacks a release zip's `podrace` folder into `dir`. `whole`: the whole package, which must
/// have the emulator (an update zip has none).
fn unpack(zip: &Path, dir: &Path, whole: bool) -> Result<(), String> {
    // All that is in there goes in, so nothing from before may be left.
    fs::create_dir(dir).map_err(|e| format!("couldn't unpack into {}: {e}", dir.display()))?;
    let file = fs::File::open(zip).map_err(|e| format!("couldn't open the download: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("the download isn't a zip: {e}"))?;
    let mut emulator = false;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("the zip is damaged: {e}"))?;
        // Only paths inside the zip's folder: enclosed_name refuses `..` and absolute paths.
        let Some(path) = entry.enclosed_name() else {
            return Err(format!(
                "the zip has an unsafe path: {:?}",
                entry.name_raw()
            ));
        };
        let Ok(relative) = path.strip_prefix("podrace") else {
            continue;
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        let target = dir.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("couldn't unpack: {e}"))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("couldn't unpack: {e}"))?;
        }
        let mut out = fs::File::create(&target).map_err(|e| format!("couldn't unpack: {e}"))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("couldn't unpack: {e}"))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o777));
        }
        emulator |= relative == Path::new(&format!("podrace-emu{}", std::env::consts::EXE_SUFFIX));
    }
    if (whole && !emulator)
        || !dir
            .join(format!("podrace{}", std::env::consts::EXE_SUFFIX))
            .is_file()
    {
        return Err("the zip isn't a Podrace release (no podrace, or no podrace-emu)".into());
    }
    Ok(())
}

/// Puts the staged version in. `relaunch`: start Podrace again once it's in (a zip's is in when
/// this returns; the installer's runs after Podrace closes, so call this just before closing).
pub fn apply(install: &Install, ready: &Ready, exe: &Path, relaunch: bool) -> Result<(), String> {
    match install {
        Install::Zip(dir) | Install::Msi(dir) if ready.in_place => {
            swap_in(&ready.staged, dir)?;
            let _ = fs::remove_dir_all(&ready.staged);
            if relaunch {
                std::process::Command::new(exe)
                    .arg(RESTARTED)
                    .current_dir(dir)
                    .spawn()
                    .map_err(|e| {
                        format!("the update is in, but Podrace couldn't start again: {e}")
                    })?;
            }
            Ok(())
        }
        Install::Msi(_) => run_installer(&ready.staged, exe, relaunch),
        Install::Zip(_) => Err("zip update wasn't staged in place".into()),
        Install::Manual(why) => Err(format!("Podrace can't update itself here: {why}")),
    }
}

/// One file that an update changes.
#[derive(Clone, Debug, PartialEq)]
struct Change {
    path: PathBuf,
    /// It wasn't there before.
    added: bool,
}

/// Puts the files of `staged` that differ into `dir`, or leaves `dir` as it was.
fn swap_in(staged: &Path, dir: &Path) -> Result<(), String> {
    swap(staged, dir, crate::VERSION, &|| {})
}

/// Each new file is written beside its place and checked, and only then do they change places. The journal
/// comes before all of that and says what to undo. The launcher goes last: while it's still the old one, the next
/// start undoes the rest, and once it's the new one, so is everything else. `step` comes before each change
/// to the disk, for the tests to stop at.
fn swap(staged: &Path, dir: &Path, running: &str, step: &dyn Fn()) -> Result<(), String> {
    recover(dir, running, step)?;
    let unchanged = |e: std::io::Error| format!("couldn't put the update in, so Podrace is unchanged: {e}");
    let changes = changes(staged, dir).map_err(unchanged)?;
    for change in &changes {
        // From an update before this one. What is there from now on is this one's.
        step();
        remove(&beside(dir, change, "old")).map_err(unchanged)?;
    }
    step();
    write_journal(dir, running, &changes).map_err(unchanged)?;
    if let Err(e) = put_in(staged, dir, &changes, step) {
        return Err(match roll_back(dir, &changes, step) {
            Ok(()) => unchanged(e),
            Err(why) => format!("couldn't put the update in: {e}. {why}"),
        });
    }
    finish(dir, &changes, step);
    Ok(())
}

/// What `staged` has that `dir` hasn't, the launcher last.
fn changes(staged: &Path, dir: &Path) -> std::io::Result<Vec<Change>> {
    let mut files = Vec::new();
    collect(staged, Path::new(""), &mut files)?;
    let mut changes = Vec::new();
    for path in files {
        let (new, target) = (staged.join(&path), dir.join(&path));
        let added = !target.try_exists()?;
        if added || new.metadata()?.permissions() != target.metadata()?.permissions() || !same(&new, &target)? {
            changes.push(Change { path, added });
        }
    }
    let launcher = format!("podrace{}", std::env::consts::EXE_SUFFIX);
    changes.sort_by_key(|change| change.path == Path::new(&launcher));
    Ok(changes)
}

pub(crate) fn same(a: &Path, b: &Path) -> std::io::Result<bool> {
    Ok(a.metadata()?.len() == b.metadata()?.len() && fs::read(a)? == fs::read(b)?)
}

fn put_in(staged: &Path, dir: &Path, changes: &[Change], step: &dyn Fn()) -> std::io::Result<()> {
    for change in changes {
        step();
        let (from, new) = (staged.join(&change.path), beside(dir, change, "new"));
        fs::create_dir_all(new.parent().unwrap_or(dir))?;
        remove(&new)?;
        let mut file = fs::File::create(&new)?;
        std::io::copy(&mut fs::File::open(&from)?, &mut file)?;
        file.sync_all()?;
        drop(file);
        fs::set_permissions(&new, from.metadata()?.permissions())?;
        if !same(&from, &new)? {
            return Err(std::io::Error::other(format!("{} wasn't written right", new.display())));
        }
    }
    for (i, change) in changes.iter().enumerate() {
        if i + 1 == changes.len() {
            sync_folders(dir, changes);
        }
        let target = dir.join(&change.path);
        if !change.added {
            step();
            set_aside(&target, &beside(dir, change, "old"))?;
        }
        step();
        rename(&beside(dir, change, "new"), &target)?;
    }
    sync_folders(dir, changes);
    Ok(())
}

/// Keeps the old file under another name. On Linux it also stays where it is until the new one replaces it, so
/// that there's always a Podrace to start. Windows can't replace a program that runs, only rename it.
fn set_aside(target: &Path, old: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if fs::hard_link(target, old).is_ok() {
        return Ok(());
    }
    rename(target, old)
}

/// Puts everything back as it was before the update. What can't be stays in the journal for the next start.
fn roll_back(dir: &Path, changes: &[Change], step: &dyn Fn()) -> Result<(), String> {
    let mut failed = None;
    // The launcher first.
    for change in changes.iter().rev() {
        step();
        if let Err(e) = put_back(dir, change, step) {
            failed.get_or_insert(format!("{}: {e}", change.path.display()));
        }
    }
    sync_folders(dir, changes);
    step();
    if failed.is_none() {
        failed = remove(&dir.join(JOURNAL)).err().map(|e| e.to_string());
    }
    match failed {
        None => Ok(()),
        Some(why) => Err(format!(
            "Podrace couldn't put all its old files back ({why}). It tries again the next time it opens. If that \
             doesn't help, install Podrace again; your settings and replays stay"
        )),
    }
}

fn put_back(dir: &Path, change: &Change, step: &dyn Fn()) -> std::io::Result<()> {
    let target = dir.join(&change.path);
    let (old, new) = (beside(dir, change, "old"), beside(dir, change, "new"));
    if !change.added && old.try_exists()? {
        rename(&old, &target)?;
        step();
        // Still there if both names were the same file.
        remove(&old)?;
    } else if change.added && !new.try_exists()? {
        remove(&target)?;
    }
    step();
    remove(&new)
}

/// The update is in: deletes what it moved aside, and the journal.
fn finish(dir: &Path, changes: &[Change], step: &dyn Fn()) {
    let mut list = fs::read_to_string(dir.join(OLD_LIST)).unwrap_or_default();
    let before = list.len();
    for change in changes {
        for left in [beside(dir, change, "old"), beside(dir, change, "new")] {
            step();
            if remove(&left).is_err() {
                // In use (this launcher): the next start deletes it.
                if let Ok(relative) = left.strip_prefix(dir) {
                    list.push_str(&relative.to_string_lossy());
                    list.push('\n');
                }
            }
        }
    }
    if list.len() != before {
        let _ = fs::write(dir.join(OLD_LIST), list);
    }
    step();
    let _ = remove(&dir.join(JOURNAL));
}

/// Undoes an update that was cut off in `dir`, and says whether there was one. If the launcher that runs isn't
/// the one that began it, then the update got to its end, or a whole Podrace was installed since.
fn recover(dir: &Path, running: &str, step: &dyn Fn()) -> Result<bool, String> {
    let text = match fs::read_to_string(dir.join(JOURNAL)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Podrace couldn't read {JOURNAL}: {e}")),
    };
    let mut lines = text.lines();
    let version = lines.next().unwrap_or_default();
    let changes: Vec<Change> = lines
        .filter_map(|line| {
            let added = line.starts_with('+');
            let path = line.strip_prefix(['+', '='])?.into();
            Some(Change { path, added })
        })
        .collect();
    if version != running {
        finish(dir, &changes, step);
        return Ok(false);
    }
    roll_back(dir, &changes, step)?;
    Ok(true)
}

/// Undoes an update that was cut off, before anything needs its files. True if there was one.
pub fn recover_cut_off() -> Result<bool, String> {
    folder().map_or(Ok(false), |dir| recover(&dir, crate::VERSION, &|| {}))
}

/// The version that runs, then each file: `+` for one that the update adds, `=` for one that it replaces.
fn write_journal(dir: &Path, running: &str, changes: &[Change]) -> std::io::Result<()> {
    let mut text = format!("{running}\n");
    for change in changes {
        text.push(if change.added { '+' } else { '=' });
        text.push_str(&change.path.to_string_lossy());
        text.push('\n');
    }
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(dir.join(JOURNAL)).map_err(|e| e.error)?;
    sync_folder(dir);
    Ok(())
}

/// Windows orders these changes itself.
pub(crate) fn sync_folder(_dir: &Path) {
    #[cfg(unix)]
    let _ = fs::File::open(_dir).and_then(|dir| dir.sync_all());
}

fn sync_folders(dir: &Path, changes: &[Change]) {
    let folders: std::collections::BTreeSet<_> =
        changes.iter().filter_map(|change| Some(dir.join(change.path.parent()?))).collect();
    folders.iter().for_each(|folder| sync_folder(folder));
}

/// Windows: another program has the file open and doesn't allow this.
pub(crate) const SHARING_VIOLATION: i32 = 32;

/// A virus scanner may hold a file that was just written for a moment.
pub(crate) fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    once_free(|| fs::rename(from, to))
}

/// On Windows, tries again for up to a second while something else holds a file.
pub(crate) fn once_free(work: impl Fn() -> std::io::Result<()>) -> std::io::Result<()> {
    let held = |e: &std::io::Error| {
        e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(SHARING_VIOLATION)
    };
    let mut tries = if cfg!(windows) { 20 } else { 0 };
    loop {
        match work() {
            Err(e) if tries > 0 && held(&e) => tries -= 1,
            done => return done,
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn remove(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The name in the same folder for the old or the new copy of a file.
fn beside(dir: &Path, change: &Change, which: &str) -> PathBuf {
    let mut name = change.path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(which);
    dir.join(&change.path).with_file_name(name)
}

pub(crate) fn collect(root: &Path, relative: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let path = relative.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            collect(root, &path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn run_installer(msi: &Path, exe: &Path, relaunch: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // A moment for Podrace to close, then the installer (its progress bar, no questions), then
    // Podrace again. cmd keeps the quotes since the line doesn't start with one.
    let mut line = format!(
        "/d /c ping -n 3 127.0.0.1 >nul & msiexec /i \"{}\" {} /norestart",
        msi.display(),
        if relaunch { "/passive" } else { "/quiet" }
    );
    if relaunch {
        line.push_str(&format!(" && start \"\" \"{}\" {RESTARTED}", exe.display()));
    }
    std::process::Command::new("cmd")
        .raw_arg(line)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("couldn't start the installer: {e}"))
}

#[cfg(not(windows))]
fn run_installer(_: &Path, _: &Path, _: bool) -> Result<(), String> {
    Err("the installer is for Windows".into())
}

/// Where to get the Podrace of this version, for a recording that only plays as it was played in the one
/// that made it. None for this version, and for a version that the recording doesn't name properly.
pub fn release_page(version: &str) -> Option<String> {
    let named = !version.is_empty() && version.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    (named && version != crate::VERSION).then(|| format!("https://github.com/{REPO}/releases/tag/podrace-v{version}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_recording_is_offered_the_release_that_made_it() {
        assert_eq!(release_page("0.9.4").as_deref(), Some("https://github.com/ellierocks/podrace/releases/tag/podrace-v0.9.4"));
        assert_eq!(release_page(crate::VERSION), None);
        assert_eq!(release_page(""), None);
        assert_eq!(release_page("0.9.4/../.."), None);
    }

    fn github_release(
        version: &str,
        prerelease: bool,
        draft: bool,
        ready: bool,
    ) -> serde_json::Value {
        let platform = platform().unwrap_or("linux-x64");
        let mut assets = vec![serde_json::json!({
            "name": "SHA256SUMS",
            "browser_download_url": format!("https://example.invalid/{version}/SHA256SUMS"),
        })];
        if ready {
            assets.push(serde_json::json!({
                "name": format!("podrace-{version}-{platform}.zip"),
                "browser_download_url": format!("https://example.invalid/{version}/zip"),
            }));
        }
        serde_json::json!({
            "tag_name": format!("podrace-v{version}"),
            "prerelease": prerelease,
            "draft": draft,
            "html_url": format!("https://example.invalid/{version}"),
            "assets": assets,
        })
    }

    #[test]
    fn beta_takes_the_newest_ready_release() {
        if platform().is_none() {
            return;
        }
        let install = Install::Zip(PathBuf::from("/nowhere"));
        let releases = [
            github_release("0.7.0", false, true, true),  // a draft
            github_release("0.6.4", true, false, false), // still waiting for this system's package
            github_release("0.6.3", true, false, true),
            github_release("0.6.2", false, false, true),
        ];
        let found = newest(&install, "0.6.1", &releases).map(|r| r.version);
        assert_eq!(found.as_deref(), Some("0.6.3"));
        assert!(newest(&install, "0.6.3", &releases).is_none());
        // A stable release newer than the beta this install runs.
        let stable = [github_release("0.6.5", false, false, true)];
        let found = newest(&install, "0.6.3", &stable).map(|r| r.version);
        assert_eq!(found.as_deref(), Some("0.6.5"));
    }

    #[test]
    fn a_check_tries_again_after_an_error() {
        let waits = [Duration::from_secs(5), Duration::from_secs(20)];
        for (failures, answer, slept) in [
            (0, Ok(()), 0),
            (1, Ok(()), 5),
            (2, Ok(()), 25),
            (3, Err("504".to_string()), 25),
        ] {
            let (mut tries, total) = (0, std::cell::Cell::new(0));
            let got = retry(&waits, |wait| total.set(total.get() + wait.as_secs()), || {
                tries += 1;
                if tries <= failures { Err("504".to_string()) } else { Ok(()) }
            });
            assert_eq!((got, total.get()), (answer, slept));
        }
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("0.1.6"), Some((0, 1, 6)));
        assert!(parse_version("0.1.10") > parse_version("0.1.9"));
        assert_eq!(parse_version("0.1"), None);
        assert_eq!(parse_version("0.1.6.1"), None);
        assert_eq!(parse_version("0.1.x"), None);
    }

    #[test]
    fn emulator_matching() {
        let dir = std::env::temp_dir().join(format!("podrace-emu-sums-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("lib")).unwrap();
        fs::write(dir.join("podrace-emu"), "emu").unwrap();
        fs::write(dir.join("lib/libQt6Core.so.6"), "qt").unwrap();
        let sum = |text: &str| hex(Sha256::digest(text.as_bytes()).as_slice());
        let list = format!(
            "{}  podrace-emu\n{}  lib/libQt6Core.so.6\n",
            sum("emu"),
            sum("qt")
        );
        assert_eq!(emulator_matches(&list, &dir), Ok(true));
        // A changed file, a missing one, an empty list.
        fs::write(dir.join("lib/libQt6Core.so.6"), "qt 6.9").unwrap();
        assert_eq!(emulator_matches(&list, &dir), Ok(false));
        let missing = format!("{}  podrace-dolphin\n", sum("emu"));
        assert_eq!(emulator_matches(&missing, &dir), Ok(false));
        assert_eq!(emulator_matches("", &dir), Ok(false));
        assert!(emulator_matches(&format!("{}  ../podrace-emu\n", sum("emu")), &dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn swap_in_replaces_and_adds() {
        let root = std::env::temp_dir().join(format!("podrace-swap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (staged, dir) = (root.join("staged"), root.join("install"));
        fs::create_dir_all(staged.join("Sys")).unwrap();
        fs::create_dir_all(dir.join("Sys")).unwrap();
        fs::write(staged.join("podrace"), "new").unwrap();
        fs::write(staged.join("Sys/new.ini"), "added").unwrap();
        fs::write(dir.join("podrace"), "old").unwrap();
        fs::write(dir.join("keep.txt"), "kept").unwrap();
        swap_in(&staged, &dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join("podrace")).unwrap(), "new");
        assert_eq!(
            fs::read_to_string(dir.join("Sys/new.ini")).unwrap(),
            "added"
        );
        assert_eq!(fs::read_to_string(dir.join("keep.txt")).unwrap(), "kept");
        // Nothing held the old file open, so it's gone already.
        assert!(!dir.join("podrace.old").exists());
        let _ = fs::remove_dir_all(&root);
    }

    /// An install of the old version and an update to the new one, which has a file that didn't change.
    fn old_and_new() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let (staged, dir) = (root.path().join("staged"), root.path().join("install"));
        let launcher = format!("podrace{}", std::env::consts::EXE_SUFFIX);
        for (folder, text) in [(&staged, "new"), (&dir, "old")] {
            fs::create_dir_all(folder.join("Sys")).unwrap();
            fs::write(folder.join(&launcher), text).unwrap();
            fs::write(folder.join("a-server"), text).unwrap();
            fs::write(folder.join("Sys/z.ini"), text).unwrap();
            fs::write(folder.join("Sys/same.ini"), "same").unwrap();
        }
        fs::create_dir_all(staged.join("mods")).unwrap();
        fs::write(staged.join("mods/added.zip"), "new").unwrap();
        fs::write(dir.join("keep.txt"), "kept").unwrap();
        (root, staged, dir)
    }

    /// Every file in a folder with its text.
    fn contents(dir: &Path) -> std::collections::BTreeMap<PathBuf, String> {
        let mut files = Vec::new();
        collect(dir, Path::new(""), &mut files).unwrap();
        files.into_iter().map(|path| (path.clone(), fs::read_to_string(dir.join(path)).unwrap())).collect()
    }

    /// Runs `work` and stops it dead before its change number `at`. True if it got to its end.
    fn cut_off(at: usize, work: impl FnOnce(&dyn Fn())) -> bool {
        struct PowerCut;
        let count = std::cell::Cell::new(0);
        let step = || {
            count.set(count.get() + 1);
            if count.get() > at {
                // Without the message of a panic.
                std::panic::resume_unwind(Box::new(PowerCut));
            }
        };
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&step))) {
            Ok(()) => true,
            Err(why) if why.is::<PowerCut>() => false,
            Err(why) => std::panic::resume_unwind(why),
        }
    }

    #[test]
    fn an_update_that_is_cut_off_anywhere_leaves_one_whole_version() {
        let launcher = format!("podrace{}", std::env::consts::EXE_SUFFIX);
        let (_root, staged, dir) = old_and_new();
        let old = contents(&dir);
        swap(&staged, &dir, "1", &|| {}).unwrap();
        let new = contents(&dir);
        assert_eq!(new[Path::new("keep.txt")], "kept");
        assert_eq!(new.len(), old.len() + 1);

        let (mut undone, mut done) = (0, 0);
        for at in 0.. {
            let (_root, staged, dir) = old_and_new();
            if cut_off(at, |step| swap(&staged, &dir, "1", step).unwrap()) {
                break;
            }
            // On Windows there's a moment without the launcher, between two renames. The player gives either
            // of the copies beside it its name back.
            let whole = dir.join(&launcher);
            if !whole.exists() {
                assert!(cfg!(windows));
                fs::rename(dir.join(format!("{launcher}.new")), &whole).unwrap();
            }
            // The launcher that is there decides which version it is.
            let is_new = fs::read_to_string(&whole).unwrap() == "new";
            let running = if is_new { "2" } else { "1" };
            // The recovery may be cut off too.
            for at in 0.. {
                if cut_off(at, |step| _ = recover(&dir, running, step).unwrap()) {
                    break;
                }
            }
            assert_eq!(contents(&dir), if is_new { new.clone() } else { old.clone() }, "cut off at {at}");
            if is_new { done += 1 } else { undone += 1 }
        }
        assert!(undone > 10 && done > 3, "{undone} {done}");
    }

    #[test]
    fn an_update_that_fails_is_undone() {
        let (_root, staged, dir) = old_and_new();
        let old = contents(&dir);
        // One of the new files goes away just before it's put in.
        let gone = dir.join("Sys/z.ini.new");
        let step = || {
            if dir.join("a-server.old").exists() {
                let _ = fs::remove_file(&gone);
            }
        };
        let why = swap(&staged, &dir, "1", &step).unwrap_err();
        assert!(why.contains("Podrace is unchanged"), "{why}");
        assert_eq!(contents(&dir), old);
        // Trying again works.
        swap(&staged, &dir, "1", &|| {}).unwrap();
        assert_eq!(fs::read_to_string(dir.join("Sys/z.ini")).unwrap(), "new");
    }

    #[test]
    fn files_that_cannot_be_put_back_are_reported_and_tried_again() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let change = |path: &str| Change { path: path.into(), added: false };
        write_journal(dir, "1", &[change("stuck"), change("fine")]).unwrap();
        for name in ["stuck", "fine"] {
            fs::write(dir.join(format!("{name}.old")), "old").unwrap();
        }
        fs::write(dir.join("fine"), "new").unwrap();
        // A folder with something in it can't be replaced by a file.
        fs::create_dir_all(dir.join("stuck/inside")).unwrap();
        let why = recover(dir, "1", &|| {}).unwrap_err();
        assert!(why.contains("stuck"), "{why}");
        assert_eq!(fs::read_to_string(dir.join("fine")).unwrap(), "old");
        fs::remove_dir_all(dir.join("stuck")).unwrap();
        assert_eq!(recover(dir, "1", &|| {}), Ok(true));
        assert_eq!(fs::read_to_string(dir.join("stuck")).unwrap(), "old");
        assert_eq!(recover(dir, "1", &|| {}), Ok(false));
    }

    #[test]
    fn silent_hotfix_detects_matching_link_compat_and_preserves_msi_marker() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged");
        let install = dir.path().join("install");
        fs::create_dir_all(&staged).unwrap();
        fs::create_dir_all(&install).unwrap();

        assert!(!same_link_compat(&staged));
        // Either game's number going up asks for a restart, and so does a package without the file.
        let (gc, pc) = (podrace_proto::GC_LINK_COMPAT, podrace_proto::PC_LINK_COMPAT);
        for (gc_up, pc_up) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let text = link_compat_lines(gc + gc_up, pc + pc_up).join("\n") + "\n";
            fs::write(staged.join(LINK_COMPAT_FILE), text).unwrap();
            assert_eq!(same_link_compat(&staged), gc_up + pc_up == 0);
        }

        // Fast in-place MSI swap replaces podrace and keeps installer.txt intact.
        fs::write(install.join(MSI_MARKER), "Installed by Podrace").unwrap();
        fs::write(install.join("podrace"), "old").unwrap();
        fs::write(staged.join("podrace"), "new").unwrap();
        let ready = Ready {
            version: "0.4.5".into(),
            staged: staged.clone(),
            in_place: true,
            silent: true,
        };
        apply(
            &Install::Msi(install.clone()),
            &ready,
            &install.join("podrace"),
            false,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(install.join("podrace")).unwrap(), "new");
        assert!(install.join(MSI_MARKER).is_file());
    }

    const PACKAGE: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

    const PARTIAL: &str = "206 Partial Content";

    /// Serves `body`, and cuts the first answer off after `cut` bytes, if that's set. `to_range`: the answer to who asks
    /// for a part. Gives its address, and what it was asked in lower case.
    fn serve(
        body: &'static [u8],
        to_range: &'static str,
        cut: Option<usize>,
    ) -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
        use std::io::BufRead;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/pack.zip", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            let mut cut = cut;
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let lines = std::io::BufReader::new(&stream).lines().map_while(Result::ok);
                let request = lines.take_while(|line| !line.is_empty()).collect::<Vec<_>>().join("\n").to_lowercase();
                let after = |start: &str| request.lines().find_map(|line| line.strip_prefix(start).map(str::to_owned));
                let from = after("range: bytes=").and_then(|from| from.trim_end_matches('-').parse().ok());
                let (status, rest) = match from {
                    _ if after("if-none-match: ").is_some_and(|tag| tag == "\"tag\"") => ("304 Not Modified", &b""[..]),
                    Some(_) if to_range != PARTIAL => (to_range, body),
                    Some(from) if from >= body.len() => ("416 Range Not Satisfiable", &b""[..]),
                    Some(from) => (PARTIAL, &body[from..]),
                    None => ("200 OK", body),
                };
                log.lock().unwrap().push(request);
                let length = rest.len();
                let _ = write!(stream, "HTTP/1.1 {status}\r\nETag: \"tag\"\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(&rest[..cut.take().unwrap_or(length)]);
            }
        });
        (url, asked)
    }

    /// Fetches it into a folder that has `part` of it from before. Gives what is there after that, and how it went.
    fn fetched(url: &str, part: Option<&[u8]>) -> (std::collections::BTreeMap<PathBuf, String>, Result<(), Stopped>) {
        let dir = tempfile::tempdir().unwrap();
        if let Some(part) = part {
            fs::write(dir.path().join("pack.zip.part"), part).unwrap();
        }
        let sums = format!("{}  pack.zip\n", hex(Sha256::digest(PACKAGE).as_slice()));
        let done = fetch(&agent(), &sums, "pack.zip", url, dir.path()).map(|file| assert_eq!(file, dir.path().join("pack.zip")));
        (contents(dir.path()), done)
    }

    #[test]
    fn a_download_that_is_cut_off_goes_on_where_it_stopped() {
        let whole = std::collections::BTreeMap::from([("pack.zip".into(), String::from_utf8(PACKAGE.into()).unwrap())]);
        let ranges = |asked: &Mutex<Vec<String>>| -> Vec<Option<String>> {
            let range = |request: &String| request.lines().find_map(|line| line.strip_prefix("range: ").map(str::to_owned));
            asked.lock().unwrap().iter().map(range).collect()
        };
        // In the same start, and after another one.
        let (url, asked) = serve(PACKAGE, PARTIAL, Some(10));
        let (there, done) = fetched(&url, None);
        assert!(done.is_ok() && there == whole, "{done:?} {there:?}");
        assert_eq!(ranges(&asked), [None, Some("bytes=10-".into())]);
        let (url, asked) = serve(PACKAGE, PARTIAL, None);
        let (there, done) = fetched(&url, Some(&PACKAGE[..20]));
        assert!(done.is_ok() && there == whole, "{done:?} {there:?}");
        assert_eq!(ranges(&asked), [Some("bytes=20-".into())]);
        // All of it had come, but Podrace was closed before it could check that.
        let (there, done) = fetched(&url, Some(PACKAGE));
        assert!(done.is_ok() && there == whole, "{done:?} {there:?}");
        // From a server that only sends whole files.
        let (url, _) = serve(PACKAGE, "200 OK", Some(10));
        let (there, done) = fetched(&url, None);
        assert!(done.is_ok() && there == whole, "{done:?} {there:?}");
    }

    #[test]
    fn a_server_that_refuses_the_rest_is_asked_for_all_of_it_the_next_time() {
        for (answer, tries) in [("403 Forbidden", 1), ("503 Service Unavailable", 1 + CUT_OFF_WAITS.len())] {
            let (url, asked) = serve(PACKAGE, answer, None);
            let (there, done) = fetched(&url, Some(&PACKAGE[..20]));
            assert!(!done.unwrap_err().cut_off, "{answer}");
            assert!(there.is_empty(), "{answer} {there:?}");
            assert_eq!(asked.lock().unwrap().len(), tries, "{answer}");
        }
    }

    #[test]
    fn a_download_without_an_end_stops_and_is_deleted() {
        // Neither half is too much by itself.
        let (url, _) = serve(&[b'x'; 3 * MAX_DOWNLOAD as usize / 2], PARTIAL, Some(3 * MAX_DOWNLOAD as usize / 4));
        let (there, done) = fetched(&url, None);
        assert!(done.unwrap_err().why.contains("too large"));
        assert!(there.is_empty(), "{there:?}");
    }

    #[test]
    fn a_download_that_turns_out_wrong_is_deleted() {
        let (url, _) = serve(PACKAGE, PARTIAL, None);
        for part in [&b"other"[..], &[b'x'; 60]] {
            let (there, done) = fetched(&url, Some(part));
            let stopped = done.unwrap_err();
            assert!(!stopped.cut_off && stopped.why.contains("SHA-256"), "{stopped:?}");
            assert!(there.is_empty(), "{there:?}");
        }
    }

    #[test]
    fn what_had_come_stays_when_the_connection_is_gone() {
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let (there, done) = fetched(&format!("http://{gone}/pack.zip"), Some(b"abc"));
        assert!(done.unwrap_err().cut_off);
        assert_eq!(there, std::collections::BTreeMap::from([("pack.zip.part".into(), "abc".into())]));
    }

    #[test]
    fn only_a_wanted_part_stays_of_old_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let files = ["old.zip.part", "new.zip.part", "new.msi", "podrace-1.2.3/podrace-emu", "podrace-1.2.3.part/Sys/a"];
        for file in files {
            fs::create_dir_all(dir.path().join(file).parent().unwrap()).unwrap();
            fs::write(dir.path().join(file), "").unwrap();
        }
        let there = || contents(dir.path()).into_keys().collect::<Vec<_>>();
        clean_up(&Install::Manual("".into()), dir.path());
        assert_eq!(there(), [Path::new("new.zip.part"), Path::new("old.zip.part")]);
        clear(dir.path(), |name| name == "new.zip");
        assert_eq!(there(), [Path::new("new.zip.part")]);
        // Its rest doesn't seem to come.
        let part = fs::File::options().write(true).open(dir.path().join("new.zip.part")).unwrap();
        part.set_modified(std::time::SystemTime::now() - PART_KEPT).unwrap();
        clear(dir.path(), |name| name == "new.zip");
        assert!(there().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_downloads_loses_nothing_of_where_it_leads() {
        let dir = tempfile::tempdir().unwrap();
        let (link, other) = (dir.path().join("Updates"), dir.path().join("other"));
        fs::create_dir(&other).unwrap();
        fs::write(other.join("holiday.jpg"), "").unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        clean_up(&Install::Manual("".into()), &link);
        assert!(other.join("holiday.jpg").exists() && !link.is_symlink());
        // Nor does one in place of a part.
        fs::create_dir(&link).unwrap();
        std::os::unix::fs::symlink(other.join("holiday.jpg"), link.join("new.zip.part")).unwrap();
        clean_up(&Install::Manual("".into()), &link);
        assert!(other.join("holiday.jpg").exists() && !link.join("new.zip.part").is_symlink());
    }

    #[test]
    fn a_zip_is_not_unpacked_over_what_is_left_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let (file, to) = (dir.path().join("pack.zip"), dir.path().join("podrace-1.2.3"));
        let mut zip = zip::ZipWriter::new(fs::File::create(&file).unwrap());
        for name in [format!("podrace{}", std::env::consts::EXE_SUFFIX), "Sys/a".into()] {
            zip.start_file(format!("podrace/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
        }
        zip.finish().unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(to.join("left"), "").unwrap();
        assert!(unpack(&file, &to, false).is_err());
        assert_eq!(contents(&to).into_keys().collect::<Vec<_>>(), [Path::new("left")]);
        fs::remove_dir_all(&to).unwrap();
        unpack(&file, &to, false).unwrap();
        assert_eq!(contents(&to).len(), 2);
    }

    #[test]
    fn github_sends_an_answer_again_only_if_it_changed() {
        let (url, asked) = serve(br#"[{"tag_name": "podrace-v1.2.1"}]"#, PARTIAL, None);
        let dir = tempfile::tempdir().unwrap();
        let file = kept_at(dir.path(), &url);
        let first = get_kept(&url, Some(dir.path())).unwrap();
        assert_eq!(first[0]["tag_name"], "podrace-v1.2.1");
        assert_eq!(get_kept(&url, Some(dir.path())).unwrap(), first);
        // One that was damaged is asked for in full, whatever the damage.
        for damaged in ["", "\"tag\"\n[{", "\"tag\"", "\u{1}\n[]"] {
            fs::write(&file, damaged).unwrap();
            assert_eq!(get_kept(&url, Some(dir.path())).unwrap(), first);
        }
        let asked = asked.lock().unwrap();
        let tagged: Vec<_> = asked.iter().map(|request| request.contains("if-none-match: \"tag\"")).collect();
        assert_eq!(tagged, [false, true, false, false, false, false]);
        assert!(asked.iter().all(|request| request.contains("accept-encoding: gzip")), "{asked:?}");
    }
}
