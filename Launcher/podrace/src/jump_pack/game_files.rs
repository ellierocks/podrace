// SPDX-License-Identifier: GPL-2.0-or-later
//! Finds what the game's own files already have. Most of a room is there as it is in memory, so a file of moments
//! only needs to say where.
//!
//! Samples of what there is to find are noted first, in little memory. Then each game file is read once, and only the
//! places that have one of those samples are remembered.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::blocks::{long, read_at, xor};

/// What a run counts in.
pub const BLOCK: usize = 256;
/// Each stretch of this many bytes looks for its own places.
const WINDOW: usize = 64 * BLOCK;
const SAMPLE: usize = 16;
/// Places for one window, and how many of those with the most samples are compared.
const MOST_PLACES: usize = 64;
const COMPARED: usize = 8;
/// Larger ones have sound or film.
const LARGEST: u64 = 64 << 20;
const OPEN: usize = 64;
const NOTED_BITS: u32 = 27;
/// So much of a game file has to be used in one place, without a gap of more than the other.
const TOGETHER: u32 = if cfg!(test) { 4 << 10 } else { 128 << 10 };
const NEAR: u32 = 32 << 10;
const FOLDER: &str = "lego_data";

/// Blocks of something that are in a game file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    pub start: u32,
    pub length: u32,
    pub file: u32,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameFile {
    /// From the game's folder, with `/` between its parts.
    pub name: String,
    pub size: u32,
    pub time: u64,
}

pub fn time(about: &fs::Metadata) -> u64 {
    let since = about.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |since| since.as_millis() as u64)
}

impl GameFile {
    pub fn path(&self, game: &Path) -> PathBuf {
        game.join(&self.name)
    }

    /// Nobody has written to it since.
    pub fn unchanged(&self, game: &Path) -> bool {
        fs::metadata(self.path(game)).is_ok_and(|about| about.len() == u64::from(self.size) && time(&about) == self.time)
    }
}

/// The game's files, and a few of them open.
pub struct GameFiles {
    game: PathBuf,
    pub files: Vec<GameFile>,
    open: RefCell<VecDeque<(u32, File)>>,
}

impl GameFiles {
    pub fn new(game: &Path, files: Vec<GameFile>) -> Self {
        Self { game: game.into(), files, open: RefCell::default() }
    }

    /// All that can have a part of a room in them.
    pub fn list(game: &Path) -> Self {
        let mut files = Vec::new();
        // In upper case it has the disc's names.
        let folder = crate::pc::entry(game, FOLDER).and_then(|path| Some(path.file_name()?.to_str()?.to_owned()));
        let mut folders = Vec::from_iter(folder);
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(game.join(&folder)).into_iter().flatten().filter_map(Result::ok) {
                let Some(name) = entry.file_name().to_str().map(|name| format!("{folder}/{name}")) else { continue };
                let Ok(about) = fs::metadata(entry.path()) else { continue };
                let sound = Path::new(&name).extension().is_some_and(|ext| ["wgt", "bik", "bsa"].iter().any(|e| ext.eq_ignore_ascii_case(e)));
                if about.is_dir() {
                    folders.push(name);
                } else if !sound && about.len() <= LARGEST && about.len() >= BLOCK as u64 {
                    files.push(GameFile { name, size: about.len() as u32, time: time(&about) });
                }
            }
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Self::new(game, files)
    }

    fn read(&self, file: u32, offset: u64, out: &mut [u8]) -> io::Result<()> {
        let mut open = self.open.borrow_mut();
        let found = match open.iter().position(|(which, _)| *which == file) {
            Some(at) => open.remove(at).unwrap(),
            None => (file, File::open(self.files[file as usize].path(&self.game))?),
        };
        open.truncate(OPEN - 1);
        open.push_front(found);
        read_at(&open[0].1, out, offset)
    }

    /// Takes what the files have from `data`, or puts it back.
    pub fn refer(&self, data: &mut [u8], runs: &[Run]) -> io::Result<()> {
        let mut there = Vec::new();
        for run in runs {
            let from = run.start as usize * BLOCK;
            let to = (from + run.length as usize * BLOCK).min(data.len());
            there.resize(to - from, 0);
            self.read(run.file, run.offset.into(), &mut there)?;
            xor(&mut data[from..to], &there);
        }
        Ok(())
    }
}

/// Calls back for the same one in 64 places wherever the same bytes are, except where they hardly change.
fn samples(data: &[u8], mut found: impl FnMut(usize, u64)) {
    for (at, window) in data.windows(SAMPLE).enumerate() {
        let (a, b) = (long(window, 0), long(window, 8));
        let mut v = (a ^ b.rotate_left(29)).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ b.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        v = (v ^ v >> 32).wrapping_mul(0xff51_afd7_ed55_8ccd);
        v ^= v >> 33;
        if v >> 58 == 0 && window.array_windows().filter(|[a, b]| a != b).count() >= 5 {
            found(at, v);
        }
    }
}

/// What there is to find.
pub struct Noted {
    bits: Vec<u64>,
    count: usize,
}

impl Noted {
    pub fn new() -> Self {
        Self { bits: vec![0; 1 << (NOTED_BITS - 6)], count: 0 }
    }

    fn place(sample: u64) -> (usize, u64) {
        let bit = sample & ((1 << NOTED_BITS) - 1);
        ((bit >> 6) as usize, 1 << (bit & 63))
    }

    pub fn note(&mut self, data: &[u8]) {
        samples(data, |_, sample| {
            let (at, bit) = Self::place(sample);
            self.count += usize::from(self.bits[at] & bit == 0);
            self.bits[at] |= bit;
        });
    }
}

/// Where the game's files have what was noted.
pub struct Index {
    pub game: GameFiles,
    /// Where each file begins, if they were one after the other.
    starts: Vec<u64>,
    /// One past a place, and above that some of the sample's bits.
    places: Vec<u64>,
}

const PLACE_BITS: u32 = 40;

impl Index {
    pub fn new(game: GameFiles, noted: &Noted) -> Self {
        // Each has two places at most, and a third of the table stays free.
        let mut places = vec![0u64; (noted.count * 3).next_power_of_two().clamp(1 << 10, 1 << 24)];
        let (mask, mut left) = (places.len() - 1, places.len() / 4 * 3);
        let (mut starts, mut start, mut data) = (Vec::new(), 0, Vec::new());
        for file in &game.files {
            starts.push(start);
            data.clear();
            let whole = File::open(file.path(&game.game)).and_then(|f| f.take(LARGEST).read_to_end(&mut data));
            if whole.is_ok() && data.len() == file.size as usize {
                samples(&data, |at, sample| {
                    let (word, bit) = Noted::place(sample);
                    if noted.bits[word] & bit == 0 || left == 0 {
                        return;
                    }
                    let (tag, mut slot, mut same) = (sample >> PLACE_BITS, sample as usize & mask, 0);
                    while places[slot] != 0 && same < 2 {
                        same += usize::from(places[slot] >> PLACE_BITS == tag);
                        slot = (slot + 1) & mask;
                    }
                    if same < 2 {
                        places[slot] = tag << PLACE_BITS | (start + at as u64 + 1);
                        left -= 1;
                    }
                });
            }
            start += u64::from(file.size);
        }
        Self { game, starts, places }
    }

    /// Finds the runs of `data` that game files have.
    pub fn find(&self, data: &[u8]) -> io::Result<Vec<Run>> {
        let mut runs: Vec<Run> = Vec::new();
        // The place of a file that the last block was from: which, and where `data` would begin in it.
        let mut last: Option<(u32, i64)> = None;
        let mut there = Vec::new();
        for from in (0..data.len()).step_by(WINDOW) {
            let window = from..(from + WINDOW).min(data.len());
            let mut found: Vec<((u32, i64), u32)> = last.map(|last| (last, u32::MAX)).into_iter().collect();
            samples(&data[window.clone()], |at, sample| {
                let (tag, mask) = (sample >> PLACE_BITS, self.places.len() - 1);
                let mut slot = sample as usize & mask;
                while self.places[slot] != 0 {
                    if self.places[slot] >> PLACE_BITS == tag {
                        let place = (self.places[slot] & ((1 << PLACE_BITS) - 1)) - 1;
                        let file = self.starts.partition_point(|start| *start <= place) - 1;
                        let place = (file as u32, (place - self.starts[file]) as i64 - (from + at) as i64);
                        match found.iter().position(|(known, _)| *known == place) {
                            Some(at) => found[at].1 = found[at].1.saturating_add(1),
                            None if found.len() < MOST_PLACES => found.push((place, 1)),
                            None => {}
                        }
                    }
                    slot = (slot + 1) & mask;
                }
            });
            found.sort_by_key(|(_, votes)| std::cmp::Reverse(*votes));
            found.truncate(COMPARED);
            let blocks = window.len().div_ceil(BLOCK);
            // How much of each block is the same there, for each place.
            let mut same = Vec::new();
            for ((file, place), _) in &found {
                let size = i64::from(self.game.files[*file as usize].size);
                let (first, end) = ((place + window.start as i64).max(0), (place + window.end as i64).min(size));
                there.clear();
                there.resize(window.len(), 0);
                let mut counts = vec![0; blocks];
                if first < end {
                    let skip = (first - place) as usize - window.start;
                    let length = (end - first) as usize;
                    self.game.read(*file, first as u64, &mut there[skip..skip + length])?;
                    for (block, count) in counts.iter_mut().enumerate() {
                        let part = block * BLOCK..((block + 1) * BLOCK).min(window.len());
                        if part.start >= skip && part.end <= skip + length {
                            let own = &data[window.start + part.start..window.start + part.end];
                            *count = own.iter().zip(&there[part]).map(|(a, b)| u32::from(a == b)).sum();
                        }
                    }
                }
                same.push(counts);
            }
            for block in 0..blocks {
                let start = from + block * BLOCK;
                let own = &data[start..(start + BLOCK).min(window.end)];
                // Zeros need nobody, and staying with one place costs less than going to another.
                let zeros = own.iter().filter(|byte| **byte == 0).count() as u32;
                let score = |i: usize| same[i][block] + if Some(found[i].0) == last { 8 } else { 0 };
                let Some(best) = (0..found.len()).max_by_key(|i| (score(*i), std::cmp::Reverse(*i))) else { continue };
                if same[best][block] <= zeros + 16 {
                    continue;
                }
                let (file, place) = found[best].0;
                let (start, offset) = ((start / BLOCK) as u32, (place + start as i64) as u32);
                last = Some(found[best].0);
                match runs.last_mut().filter(|run| {
                    run.file == file && run.start + run.length == start && run.offset + run.length * BLOCK as u32 == offset
                }) {
                    Some(run) => run.length += 1,
                    None => runs.push(Run { start, length: 1, file, offset }),
                }
            }
        }
        Ok(runs)
    }
}

/// Leaves out what is on its own in a game file. A hard disk needs as long to get to a place as to read a megabyte, and
/// a jump would go to hundreds of them. This way it's about as many as in the file that isn't packed.
pub fn keep_together(all: &mut [Vec<Run>]) {
    let end = |run: &Run| run.offset + run.length * BLOCK as u32;
    let mut runs: Vec<(&Run, usize)> = all.iter().enumerate().flat_map(|(i, runs)| runs.iter().map(move |run| (run, i))).collect();
    runs.sort_by_key(|(run, _)| (run.file, run.offset));
    let near = |to: u32, run: &Run| run.offset <= to.saturating_add(NEAR);
    let mut alone = HashSet::new();
    let mut from = 0;
    while from < runs.len() {
        let (mut next, mut to, mut covers) = (from, runs[from].0.offset, 0);
        while let Some((run, _)) = runs.get(next).filter(|(run, _)| run.file == runs[from].0.file && near(to, run)) {
            covers += end(run).saturating_sub(run.offset.max(to));
            to = to.max(end(run));
            next += 1;
        }
        if covers < TOGETHER {
            alone.extend(runs[from..next].iter().map(|(run, _)| (run.file, run.offset)));
        }
        from = next;
    }
    all.iter_mut().for_each(|runs| runs.retain(|run| !alone.contains(&(run.file, run.offset))));
}
