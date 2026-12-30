// SPDX-License-Identifier: GPL-2.0-or-later
//! Which recordings were made on this computer, and the saves they ended with.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::{pc, pc_saves};
use super::hash_saves;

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

/// Notes a finished recording as made on this PC.
pub fn remember(data: &Path, path: &Path) -> io::Result<()> {
    let line = format!("{} {}\n", pc::sha256_file(path)?, fs::metadata(path)?.len());
    let mut list = File::options().create(true).append(true).open(recorded_list(data))?;
    list.write_all(line.as_bytes())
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
pub fn recorded_here(data: &Path, path: &Path) -> bool {
    let Ok(size) = fs::metadata(path).map(|m| m.len()) else {
        return false;
    };
    let mut sums = recorded(data).into_iter().filter(|(_, s)| *s == size).peekable();
    sums.peek().is_some()
        && pc::sha256_file(path).is_ok_and(|found| sums.any(|(sum, _)| sum == found))
}
