// SPDX-License-Identifier: GPL-2.0-or-later
//! Which recordings were made on this computer, the saves they ended with, and those that Podrace has yet to finish.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::format::{CHECKSUM_SIZE, FOOTER_MAGIC};
use super::packed::{as_recorded, is_unused, PACKING};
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

pub(super) fn recorded(data: &Path) -> Vec<(String, u64)> {
    let list = fs::read_to_string(recorded_list(data)).unwrap_or_default();
    list.lines()
        .filter_map(|line| line.split_once(' '))
        .filter_map(|(sum, size)| Some((sum.to_string(), size.parse().ok()?)))
        .collect()
}

/// A file's SHA-256 and size.
fn line(path: &Path) -> io::Result<String> {
    Ok(format!("{} {}\n", pc::sha256_file(path)?, fs::metadata(path)?.len()))
}

/// Notes a finished recording as made on this PC.
pub fn remember(data: &Path, path: &Path) -> io::Result<()> {
    let line = line(path)?;
    let mut list = File::options().create(true).append(true).open(recorded_list(data))?;
    list.write_all(line.as_bytes())
}

/// The recordings that aren't finished yet: for each, a file of its name with the `line` of what it began with. It is
/// outside the replays for the same reason.
fn unfinished(data: &Path) -> PathBuf {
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
        if file.file_name().is_some_and(|name| name.to_string_lossy().starts_with(PACKING))
            && is_unused(&file).unwrap_or(false)
        {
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

pub(super) fn unfinished_names(data: &Path) -> HashSet<OsString> {
    fs::read_dir(unfinished(data))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name())
        .collect()
}

pub(super) fn is_unfinished(data: &Path, path: &Path) -> bool {
    path.file_name().is_some_and(|name| unfinished(data).join(name).exists())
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

pub(super) fn has_end(path: &Path) -> io::Result<bool> {
    has_end_file(&mut File::open(path)?)
}

pub(super) fn has_end_file(file: &mut File) -> io::Result<bool> {
    let mut end = *FOOTER_MAGIC;
    file.seek(SeekFrom::End(-((end.len() + CHECKSUM_SIZE) as i64)))?;
    file.read_exact(&mut end)?;
    Ok(&end == FOOTER_MAGIC)
}

/// Whether a game has it open.
#[cfg(windows)]
pub(super) fn in_use(path: &Path) -> bool {
    // It lets others only read.
    let opened = File::options().append(true).open(path);
    opened.is_err_and(|e| e.raw_os_error() == Some(crate::update::SHARING_VIOLATION))
}

#[cfg(not(windows))]
pub(super) fn in_use(path: &Path) -> bool {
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

/// Notes a packed copy of an existing recording in `pc-recorded.txt` and `pc-recorded-saves.txt` before it
/// replaces the original, keeping the old lines so a power cut before the rename loses nothing.
pub(super) fn note_packed(
    data: &Path,
    old_sha256: &str,
    old_size: u64,
    new_sha256: &str,
    new_size: u64,
) -> io::Result<()> {
    let list = recorded(data);
    if list.iter().any(|(sum, size)| sum == old_sha256 && *size == old_size)
        && !list.iter().any(|(sum, size)| sum == new_sha256 && *size == new_size)
    {
        let mut file = File::options().create(true).append(true).open(recorded_list(data))?;
        file.write_all(format!("{new_sha256} {new_size}\n").as_bytes())?;
        file.sync_all()?;
        crate::update::sync_folder(data);
    }
    if let Ok(noted) = fs::read_to_string(saves_after(data)) {
        let old_prefix = format!("{old_sha256} ");
        if let Some(slots) = noted.lines().rev().find_map(|line| line.strip_prefix(&old_prefix)) {
            let entry = format!("{new_sha256} {slots}");
            if !noted.lines().any(|existing| existing == entry) {
                let mut file = File::options().create(true).append(true).open(saves_after(data))?;
                file.write_all(format!("{entry}\n").as_bytes())?;
                file.sync_all()?;
                crate::update::sync_folder(data);
            }
        }
    }
    Ok(())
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
pub fn recorded_here(data: &Path, path: &Path) -> bool {
    let Ok(size) = fs::metadata(path).map(|m| m.len()) else {
        return false;
    };
    let mut sums = recorded(data).into_iter().filter(|(_, s)| *s == size).peekable();
    sums.peek().is_some()
        && pc::sha256_file(path).is_ok_and(|found| sums.any(|(sum, _)| sum == found))
}
