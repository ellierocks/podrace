// SPDX-License-Identifier: GPL-2.0-or-later
//! Which recordings were made on this computer, the saves they ended with, and those that Podrace has yet to finish.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::format::{CHECKSUM_SIZE, FOOTER_MAGIC};
use super::packed::{as_recorded, PACKING};
use super::{create, hash_saves, root, PcMeta};
use crate::mods::Used;
use crate::{pc, pc_saves};

/// A game that was only just started may not have its recording open yet.
const QUIET: Duration = Duration::from_secs(30);

/// The recordings this PC made: a SHA-256 and a size on each line. It is kept outside the replays, so
/// a file can't claim to be one. Playback may load the game states saved in these without asking.
fn recorded_list(data: &Path) -> PathBuf {
    data.join("pc-recorded.txt")
}

pub(super) fn recorded(data: &Path) -> io::Result<Vec<(String, u64)>> {
    let list = match fs::read_to_string(recorded_list(data)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        list => list?,
    };
    let lines = list.lines().filter_map(|line| line.split_once(' '));
    Ok(lines.filter_map(|(sum, size)| Some((sum.to_string(), size.parse().ok()?))).collect())
}

/// Whether a game may load the states saved in a recording, which go straight into its memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    /// This PC recorded it, or played it through and its states were what the game had then. But for those of these
    /// frames, which aren't to be used.
    Yes(Vec<u32>),
    No,
}

/// How the lines in that list go on for recordings of other PCs that were played through on this one. An older Podrace
/// takes no notice of them.
const CHECKED: &str = " checked";

/// `sum` is only asked for if there is one of that size.
pub(super) fn trust(data: &Path, size: u64, sum: impl FnOnce() -> io::Result<String>) -> io::Result<Trust> {
    let list = fs::read_to_string(recorded_list(data)).unwrap_or_default();
    let noted = |line: &'_ str| -> Option<(String, Vec<u32>)> {
        let (sum, rest) = line.split_once(' ')?;
        let (noted, unfit) = rest.split_once(CHECKED).unwrap_or((rest, ""));
        let unfit = unfit.split_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?;
        (noted.parse() == Ok(size)).then(|| (sum.to_owned(), unfit))
    };
    let all: Vec<_> = list.lines().filter_map(noted).collect();
    if all.is_empty() {
        return Ok(Trust::No);
    }
    let sum = sum()?;
    // One that this PC recorded has no frames that can't be used.
    let found = all.into_iter().filter(|(noted, _)| *noted == sum).map(|(_, unfit)| unfit).min_by_key(Vec::len);
    Ok(found.map_or(Trust::No, Trust::Yes))
}

/// Notes that a recording of another PC played as recorded, with its states as the game had them but for these frames.
pub(super) fn remember_checked(data: &Path, sum: &str, size: u64, unfit: &[u32]) -> io::Result<()> {
    let unfit: String = unfit.iter().map(|frame| format!(" {frame}")).collect();
    add_line(data, format!("{sum} {size}{CHECKED}{unfit}\n"))
}

/// A file's SHA-256 and size.
fn line(path: &Path) -> io::Result<String> {
    Ok(format!("{} {}\n", pc::sha256_file(path)?, fs::metadata(path)?.len()))
}

/// Notes a finished recording as made on this PC.
pub fn remember(data: &Path, path: &Path) -> io::Result<()> {
    add_line(data, line(path)?)
}

fn add_line(data: &Path, mut line: String) -> io::Result<()> {
    let list = recorded_list(data);
    // A power cut may have left the last one without its end.
    if fs::read(&list).is_ok_and(|noted| noted.last().is_some_and(|end| *end != b'\n')) {
        line.insert(0, '\n');
    }
    let mut list = File::options().create(true).append(true).open(list)?;
    list.write_all(line.as_bytes())?;
    list.sync_all()
}

/// The recordings that aren't finished yet: for each, a file of its name with the `line` of what it began with. It is
/// outside the replays for the same reason.
pub(super) fn unfinished(data: &Path) -> PathBuf {
    data.join("pc-recording")
}

/// Creates a recording for a game that is about to start. `finalize` is for when it's over, and the next Podrace
/// finds it with `left` if this one doesn't see that.
pub fn begin(data: &Path, meta: &PcMeta, mods: &[Used], saves: &pc_saves::Saves) -> io::Result<PathBuf> {
    let path = create(&root(data), meta, mods, saves)?;
    let note = || {
        fs::create_dir_all(unfinished(data))?;
        fs::write(unfinished(data).join(path.file_name().unwrap_or_default()), line(&path)?)
    };
    // The run is worth recording without it.
    if let Err(e) = note() {
        eprintln!("Podrace: couldn't note a recording: {e}");
    }
    Ok(path)
}

/// It's finished, so the next Podrace has nothing to do with it.
pub(super) fn drop_note(data: &Path, path: &Path) {
    let _ = fs::remove_file(unfinished(data).join(path.file_name().unwrap_or_default()));
}

/// The recordings that an earlier Podrace began and didn't finish. Their games may still run.
pub fn left(data: &Path) -> Vec<PathBuf> {
    let files = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten().map(|file| file.path());
    for file in files(&root(data)) {
        if file.file_name().is_some_and(|name| name.to_string_lossy().starts_with(PACKING)) {
            let _ = fs::remove_file(file);
        }
    }
    files(&unfinished(data))
        .filter_map(|note| {
            let path = root(data).join(note.file_name()?);
            if begins_as_noted(&path, &note).unwrap_or(false) {
                return Some(path);
            }
            // It was deleted, or another file has its name now.
            let _ = fs::remove_file(note);
            None
        })
        .collect()
}

fn begins_as_noted(path: &Path, note: &Path) -> io::Result<bool> {
    let note = fs::read_to_string(note)?;
    let Some((sum, size)) = note.trim_end().split_once(' ') else { return Ok(false) };
    let mut began = Sha256::new();
    let size = size.parse().unwrap_or(0);
    Ok(io::copy(&mut as_recorded(File::open(path)?)?.take(size), &mut began)? == size && format!("{:x}", began.finalize()) == sum)
}

/// Waits until the game that writes this recording is done with it: it wrote the end, or it is gone.
pub fn wait_until_over(path: &Path) {
    let quiet = || {
        let changed = fs::metadata(path).and_then(|file| file.modified());
        !changed.is_ok_and(|at| at.elapsed().is_ok_and(|ago| ago < QUIET))
    };
    while path.exists() && !has_end(path).unwrap_or(false) && !(quiet() && !in_use(path)) {
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn has_end(path: &Path) -> io::Result<bool> {
    let (mut file, mut end) = (File::open(path)?, *FOOTER_MAGIC);
    file.seek(SeekFrom::End(-((end.len() + CHECKSUM_SIZE) as i64)))?;
    file.read_exact(&mut end)?;
    Ok(&end == FOOTER_MAGIC)
}

/// Whether a game has it open.
#[cfg(windows)]
fn in_use(path: &Path) -> bool {
    // It lets others only read.
    let opened = File::options().append(true).open(path);
    opened.is_err_and(|e| e.raw_os_error() == Some(crate::update::SHARING_VIOLATION))
}

#[cfg(not(windows))]
fn in_use(path: &Path) -> bool {
    let Ok(path) = path.canonicalize() else { return false };
    let files = |folder: PathBuf| fs::read_dir(folder).into_iter().flatten().flatten().map(|file| file.path());
    files("/proc".into())
        .flat_map(|process| files(process.join("fd")))
        .any(|open| fs::read_link(open).is_ok_and(|file| file == path))
}

fn saves_after(data: &Path) -> PathBuf {
    data.join("pc-recorded-saves.txt")
}

/// Notes the saves that a run left behind when its game stopped without writing the end of its recording,
/// so that the next one can still be seen to carry on from it.
pub fn remember_saves(data: &Path, path: &Path, saves: &pc_saves::Saves) -> io::Result<()> {
    let slots = serde_json::to_string(&hash_saves(saves))?;
    let line = format!("{} {slots}\n", pc::sha256_file(path)?);
    File::options().create(true).append(true).open(saves_after(data))?.write_all(line.as_bytes())
}

/// The saves as a recording's game closed or stopped, by the file itself or by what this PC noted.
pub(super) fn noted_saves(data: &Path, path: &Path, end_saves: &mut BTreeMap<String, String>) {
    if !end_saves.is_empty() {
        return;
    }
    let (Ok(noted), Ok(sum)) = (fs::read_to_string(saves_after(data)), pc::sha256_file(path)) else { return };
    let found = noted.lines().rev().find_map(|line| line.strip_prefix(&sum));
    *end_saves = found.and_then(|slots| serde_json::from_str(slots).ok()).unwrap_or_default();
}

/// Whether this PC recorded this file and it hasn't changed since.
#[cfg(test)]
pub fn recorded_here(data: &Path, path: &Path) -> bool {
    is_noted(data, path).unwrap_or(false)
}

pub(super) fn is_noted(data: &Path, path: &Path) -> io::Result<bool> {
    // Opened once, and before the list, as a packed file is noted before it takes its recording's place.
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut sums = recorded(data)?.into_iter().filter(|(_, s)| *s == size).peekable();
    if sums.peek().is_none() {
        return Ok(false);
    }
    let found = pc::sha256_of(file)?;
    Ok(sums.any(|(sum, _)| sum == found))
}
