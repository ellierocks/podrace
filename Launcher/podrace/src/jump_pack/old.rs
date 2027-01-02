// SPDX-License-Identifier: GPL-2.0-or-later
//! Reads the file of moments that the game writes (pc/replay-cache.c), from its start to its end.
//!
//! Half of a player's pauses are over within a second or two, and the picture behind each menu takes as much as ten
//! moments. So those pauses are left out: a jump into one starts before it, and the game draws that picture again.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io;
use std::path::Path;

use super::blocks::{bad, hash, long, read_at, unpack, word, xor, PAGE};

pub const UNIT: usize = 16;
pub const HEADER: usize = 64;
pub const MAGIC: &[u8; 8] = b"PODRSEEK";
const VERSION: u32 = 7;
/// A page that is all zeros has this place.
pub const ZERO: u32 = 1;
const PART: u32 = 0x5452_4150;
/// A State's words, and which three of them count what follows it.
const STATE: usize = 47;
const COUNTS: std::ops::Range<usize> = 2..5;
/// Without the counts.
pub const WORDS: usize = STATE - 3;
/// Where the contents of the last reflection, the exposures and the sound are in those.
pub const PLACES: [usize; 3] = [3, 4, 5];
pub const FRAME: usize = 0;
pub const EXPOSURES: usize = 4;
/// Why the moment is there.
pub const WHY: usize = 6;
pub const NEEDED: u32 = 1;
pub const FROZEN: u32 = 2;
/// The longest pause that is left out, in steps, and how far a jump may have to start before its place.
const SHORT: u32 = 120;
const FAR: u32 = 360;
/// The most that one content has, and that one moment adds to the file.
const MOST_CONTENT: usize = 128 << 20;
const MOST_PART: u64 = 1 << 30;
/// Pages that were unpacked last, as the same ones are needed for every moment.
const KEPT: usize = 2048;

pub type Page = [u8; PAGE];

pub struct Blob {
    pub page: Box<Page>,
    pub hash: u64,
    /// It's the difference from another one.
    pub changed: bool,
}

pub struct Content {
    pub key: u64,
    pub about: [u32; 5],
    pub hash: u64,
    pub data: Vec<u8>,
}

/// Places in it are in units of 16 bytes.
#[derive(Default)]
pub struct Moment {
    pub state: Vec<u32>,
    /// Pages, and the place of what each has become.
    pub pages: Vec<(u32, u32)>,
    pub assets: Vec<(u32, u32)>,
    /// The steps at which the game froze the screen. One without a place is drawn again.
    pub pictures: Vec<(u32, u32)>,
}

/// What of a file isn't packed.
#[derive(Default)]
pub struct LeftOut {
    /// The frames of moments.
    pub moments: HashSet<u32>,
    /// The steps of pictures, and the places that no other picture has.
    pub pictures: HashSet<u32>,
    pub places: HashSet<u32>,
}

pub struct Old {
    file: File,
    pub header: [u8; HEADER],
    pub pages: u32,
    end: u32,
    next: u32,
    part: Vec<u8>,
    part_at: u32,
    kept: Vec<Option<(u32, Box<Page>)>>,
    left_out: LeftOut,
}

impl LeftOut {
    pub fn find(all: &[Moment]) -> Self {
        let frame = |m: usize| all[m].state[FRAME];
        let has = |m: usize, why: u32| all[m].state[WHY] & why != 0;
        // In a room with HDR, each picture comes from all before it.
        let adapts = |m: usize| all[m].state[EXPOSURES] != all[m - 1].state[EXPOSURES];
        let mut froze: Vec<(u32, u32)> = all.iter().flat_map(|moment| moment.pictures.iter().copied()).collect();
        froze.sort();
        let mut out = Self::default();
        for (i, (step, _)) in froze.iter().enumerate() {
            // A moment is from before its step.
            let up_to = |step: u32| all.partition_point(|moment| moment.state[FRAME] <= step);
            let (first, next) = (up_to(*step), froze.get(i + 1).map_or(all.len(), |(next, _)| up_to(*next)));
            let Some(before) = (0..first).rev().find(|m| !out.moments.contains(&frame(*m))) else { continue };
            let shown: Vec<usize> = (first..next).filter(|m| has(*m, FROZEN)).collect();
            let end = shown.last().map_or(*step, |m| frame(*m));
            let short = end - step <= SHORT && end - frame(before) <= FAR;
            let stays = |m: usize| has(m, NEEDED) || adapts(m) || m + 1 == all.len();
            if short && first < all.len() && !adapts(first) && !shown.iter().any(|m| stays(*m)) {
                out.moments.extend(shown.iter().map(|m| frame(*m)));
                out.pictures.insert(*step);
            }
        }
        let stays: HashSet<u32> = froze.iter().filter(|(step, _)| !out.pictures.contains(step)).map(|(_, at)| *at).collect();
        out.places = froze.iter().map(|(_, at)| *at).filter(|at| !stays.contains(at)).collect();
        out
    }
}

impl Old {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut header = [0; HEADER];
        read_at(&file, &mut header, 0)?;
        let (version, pages, end, complete) = (word(&header, 8), word(&header, 24), word(&header, 32), word(&header, 36));
        if !header.starts_with(MAGIC) || version != VERSION || complete == 0 || pages > 65536 {
            return Err(bad("it isn't a complete file of moments"));
        }
        if file.metadata()?.len() < u64::from(end) * UNIT as u64 {
            return Err(bad("it is cut off"));
        }
        let (kept, next) = ((0..KEPT).map(|_| None).collect(), (HEADER / UNIT) as u32);
        Ok(Self { file, header, pages, end, next, part: Vec::new(), part_at: 0, kept, left_out: LeftOut::default() })
    }

    /// With what of it isn't packed left out, which takes a look at all moments.
    pub fn to_pack(path: &Path) -> io::Result<Self> {
        let mut old = Self::open(path)?;
        old.left_out = LeftOut::find(&old.briefly()?);
        Ok(old)
    }

    pub fn rewind(&mut self) {
        self.next = (HEADER / UNIT) as u32;
    }

    pub fn len(&self) -> u64 {
        u64::from(self.end) * UNIT as u64
    }

    fn read(&self, at: u32, out: &mut [u8]) -> io::Result<()> {
        if at < (HEADER / UNIT) as u32 || u64::from(at) * UNIT as u64 + out.len() as u64 > self.len() {
            return Err(bad("it points outside itself"));
        }
        // Most of what a moment needs is its own.
        let here = at.checked_sub(self.part_at).map(|units| units as usize * UNIT);
        if let Some(from) = here.and_then(|from| self.part.get(from..from + out.len())) {
            out.copy_from_slice(from);
            return Ok(());
        }
        read_at(&self.file, out, u64::from(at) * UNIT as u64)
    }

    /// The next one that is packed, with all that has changed since the one before it.
    pub fn moment(&mut self) -> io::Result<Option<Moment>> {
        let mut pages = BTreeMap::new();
        let (mut assets, mut pictures) = (Vec::new(), Vec::new());
        while let Some(moment) = self.next()? {
            let left_out = &self.left_out;
            pages.extend(moment.pages);
            assets.extend(moment.assets.into_iter().filter(|(_, at)| !left_out.places.contains(at)));
            pictures.extend(moment.pictures.into_iter().map(|(step, at)| (step, if left_out.pictures.contains(&step) { 0 } else { at })));
            if !left_out.moments.contains(&moment.state[FRAME]) {
                return Ok(Some(Moment { state: moment.state, pages: pages.into_iter().collect(), assets, pictures }));
            }
        }
        Ok(None)
    }

    /// How many units the next one has, and where its state is and how long.
    fn head(&self) -> io::Result<(u32, u32, usize)> {
        let mut head = [0; UNIT];
        self.read(self.next, &mut head)?;
        let (units, state, size) = (word(&head, 4), word(&head, 8), word(&head, 12) as usize);
        let fits = units != 0 && units <= self.end - self.next && u64::from(units) * UNIT as u64 <= MOST_PART && state < units;
        if word(&head, 0) != PART || !fits || size < STATE * 4 || size > (units - state) as usize * UNIT {
            return Err(bad("a moment is damaged"));
        }
        Ok((units, state, size))
    }

    /// All of them without the pages.
    fn briefly(&mut self) -> io::Result<Vec<Moment>> {
        let mut all = Vec::new();
        while self.next < self.end {
            let (units, state, size) = self.head()?;
            let mut bytes = vec![0; size];
            self.read(self.next + state, &mut bytes)?;
            all.push(Moment { pages: Vec::new(), ..self.listed(&bytes)? });
            self.next += units;
        }
        self.rewind();
        Ok(all)
    }

    fn next(&mut self) -> io::Result<Option<Moment>> {
        if self.next >= self.end {
            return Ok(None);
        }
        self.part.clear();
        let (units, state, size) = self.head()?;
        let mut part = vec![0; units as usize * UNIT];
        self.read(self.next, &mut part)?;
        let from = state as usize * UNIT;
        let moment = self.listed(&part[from..from + size])?;
        (self.part, self.part_at) = (part, self.next);
        self.next += units;
        Ok(Some(moment))
    }

    fn listed(&self, state: &[u8]) -> io::Result<Moment> {
        let words: Vec<u32> = (0..STATE).map(|i| word(state, i * 4)).collect();
        let mut changes = state[STATE * 4..].chunks_exact(8).map(|change| (word(change, 0), word(change, 4)));
        let mut take = |count: u32| -> io::Result<Vec<_>> {
            let taken: Vec<_> = changes.by_ref().take(count as usize).collect();
            if taken.len() == count as usize { Ok(taken) } else { Err(bad("a moment is cut off")) }
        };
        let (pages, assets, pictures) = (take(words[2])?, take(words[3])?, take(words[4])?);
        let in_order = pages.is_sorted_by(|a, b| a.0 < b.0) && pages.last().is_none_or(|last| last.0 < self.pages);
        if !in_order {
            return Err(bad("a moment's pages are out of order"));
        }
        let state = words.iter().enumerate().filter(|(i, _)| !COUNTS.contains(i)).map(|(_, word)| *word).collect();
        Ok(Moment { state, pages, assets, pictures })
    }

    /// One that isn't zeros.
    pub fn blob(&mut self, at: u32) -> io::Result<Blob> {
        let mut head = [0; UNIT];
        self.read(at, &mut head)?;
        let (base, packed) = (word(&head, 0), usize::from(head[4]) | usize::from(head[5]) << 8);
        let (size, sum) = (usize::from(head[6]) | usize::from(head[7]) << 8, long(&head, 8));
        let mut from = [0; PAGE + 64];
        if size > PAGE || packed > from.len() {
            return Err(bad("a page is damaged"));
        }
        self.read(at + 1, &mut from[..packed])?;
        let mut page = Box::new([0; PAGE]);
        unpack(&from[..packed], &mut page[..size]).ok_or(bad("a page is damaged"))?;
        if base != 0 {
            let whole = self.whole(base)?;
            xor(&mut page[..size], &whole[..size]);
        }
        if hash(&page[..size]) != sum {
            return Err(bad("a page is damaged"));
        }
        Ok(Blob { page, hash: sum, changed: base != 0 })
    }

    /// The contents of one that isn't the difference from another.
    pub fn whole(&mut self, at: u32) -> io::Result<Box<Page>> {
        let place = at as usize % KEPT;
        if let Some((_, page)) = self.kept[place].as_ref().filter(|(kept, _)| *kept == at) {
            return Ok(page.clone());
        }
        let mut base = [0; 4];
        self.read(at, &mut base)?;
        if base != [0; 4] {
            return Err(bad("a page differs from one that does too"));
        }
        let page = self.blob(at)?.page;
        self.kept[place] = Some((at, page.clone()));
        Ok(page)
    }

    pub fn content(&self, at: u32) -> io::Result<Content> {
        let mut head = [0; 48];
        self.read(at, &mut head)?;
        let (packed, size) = (word(&head, 8) as usize, word(&head, 12) as usize);
        if size > MOST_CONTENT || packed > size + size / 255 + 16 {
            return Err(bad("a content is damaged"));
        }
        let mut from = vec![0; packed];
        self.read(at + 3, &mut from)?;
        let mut data = vec![0; size];
        unpack(&from, &mut data).ok_or(bad("a content is damaged"))?;
        let content = Content { key: long(&head, 0), about: std::array::from_fn(|i| word(&head, 16 + i * 4)), hash: long(&head, 40), data };
        if hash(&content.data) != content.hash {
            return Err(bad("a content is damaged"));
        }
        Ok(content)
    }
}
