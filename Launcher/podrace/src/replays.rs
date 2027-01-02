//! Saved full-run replays, stored as a single self-contained `.podrace` file per run (like `.slp`).
//!
//! Format v2 (`PODR`):
//! - 8-byte header: `"PODR"` + `u16` version (2) + `u16` flags (0)
//! - Sequential chunks: `u8` tag + `u32` LE len + `payload[len]`
//!   - `0x01` META:   UTF-8 JSON of `Meta` (written by the launcher before starting the emulator)
//!   - `0x02` CODES:  optional UTF-8 Gecko `codes.ini` (written by the launcher)
//!   - `0x03` FRAMES: `u32` first_frame + `u16` frame_count + `u8` ports + `u8` checksum_count +
//!                    zstd-compressed pad/checksum block (appended by the emulator once per second)
//!   - `0x04` FOOTER: `u32` total_frames + `"ENDR"` (appended on clean close; optional on crash)
//!   - `0x44` CONSOLE_SAVE: the saves on the memory card that the run starts with, unless it's blank
//!   - `0x05` STATE:  optional compressed starting state for runs split mid-session

mod rooms;
mod times;

pub use rooms::*;
pub use times::*;

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};

use crate::attempts::{self, Attempt};
use crate::checks::{Check, Outcome};
use crate::clock::{Clock, Record};
use crate::console_replays;
use crate::gc_saves::Card;
use crate::kept;
use crate::memory_file::MemoryFile;
use crate::runs::{self, Point, Run, What};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const BUF_CAPACITY: usize = 64 << 10;

pub const EXTENSION: &str = "podrace";

const MAGIC: &[u8; 4] = b"PODR";
const V2_VERSION: u16 = 2;
/// v3 adds DISC_STATE (a starting state stored as disc references) and PROGRESS chunks.
const V3_VERSION: u16 = 3;
const HEADER_SIZE: u64 = 8;
pub(crate) const CHUNK_HEADER_SIZE: u64 = 5;
const FOOTER_MAGIC: &[u8; 4] = b"ENDR";

/// What `list` has read (index.rs).
pub const INDEX: &str = ".index.json";

pub(crate) const TAG_META: u8 = 0x01;
pub(crate) const TAG_CODES: u8 = 0x02;
pub(crate) const TAG_FRAMES: u8 = 0x03;
pub(crate) const TAG_FOOTER: u8 = 0x04;
const TAG_STATE: u8 = 0x05;
const TAG_DISC_STATE: u8 = 0x06;
const TAG_PROGRESS: u8 = 0x07;
/// Optional timeline markers (12-byte little-endian records: u32 frame, u8 kind, u8 flags,
/// u16 reserved, i32 value). Skipped by older Podrace versions.
pub const TAG_MARKERS: u8 = 0x08;
/// Optional per-room splits, New Game start, Continue and Run End records.
pub const TAG_ROOMS: u8 = 0x09;

/// The level of Negotiations' status screen: a file that never reaches it is a reset.
const FIRST_LEVEL_CLEARED: i32 = 6;

fn known_version(header: &[u8; 8]) -> bool {
    &header[0..4] == MAGIC
        && matches!(u16::from_le_bytes([header[4], header[5]]), V2_VERSION | V3_VERSION)
}

/// 1.0.0's `LINK_COMPAT`: replays from before it aren't supported. Raise it when a change to the emulator,
/// the patches or the codes makes older ones play differently.
pub const FIRST_PLAYABLE_COMPAT: u32 = 167;

/// The game runs at 60 frames a second (NTSC).
pub const FPS: u32 = 60;

/// Metadata stored inside a replay file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub console: Option<crate::console_replays::Info>,
    pub version: String,
    /// `podrace_proto::LINK_COMPAT` when the run was recorded.
    pub link_compat: Option<u32>,
    /// When the run started, in seconds since 1970 (UTC).
    pub started: u64,
    pub room: String,
    /// This player's port, from 0.
    pub seat: u8,
    pub me: String,
    pub partner: String,
    pub revision: Option<u8>,
    pub codes: bool,
    /// A solo run (Play solo): no partner or room.
    pub solo: bool,
    /// Recorded with next-gen deterministic dual core (YG_DUAL_CORE=1).
    pub dual_core: bool,
    /// Recorded with disc timing disabled (Fast loads).
    pub fast_loads: bool,
    /// The mods that were on.
    pub mods: Vec<crate::mods::Used>,
    /// The save that the run started from (`RunStart::save`). Empty for the player's own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start: String,
    /// The player had Practice on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub practice: bool,
}

impl Meta {
    /// When it started by the clock on the wall, in seconds as `civil` takes them.
    pub fn wall_time(&self) -> u64 {
        // A console's clock has no time zone.
        if self.console.is_some() { self.started } else { local(self.started) }
    }

    pub fn date(&self) -> String {
        if self.console.is_some() { console_date(self.started) } else { wall_date(self.wall_time()) }
    }

    pub fn mod_names(&self) -> Vec<String> {
        self.mods.iter().map(|used| used.label_in(self.solo)).collect()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Replay {
    pub path: PathBuf,
    pub meta: Meta,
    /// Total recorded frames (0 means empty; duration is `frames / FPS`).
    pub frames: u32,
    /// How long it is by the console's clock, in milliseconds, if it says.
    pub length: Option<u32>,
    /// File size on disk in bytes.
    pub size: u64,
    /// How far the run got, if the emulator recorded it (Podrace 0.5.9 and later).
    pub progress: Option<Progress>,
    /// The Gecko codes that were on, by name.
    pub code_names: Vec<String>,
    /// The attempts in it, oldest first. A file with a copy of one has only that.
    pub attempts: Vec<Attempt>,
    /// What playing it unseen has shown (checks.rs), and the first and last frame of that, if it wasn't all.
    pub check: Option<Outcome>,
    #[serde(default)]
    pub check_part: Option<(u32, u32)>,
    /// It's only on an SD card.
    #[serde(default)]
    pub on_card: bool,
}

/// The last PROGRESS chunk in a replay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// The file starts at a New Game (a split from the previous file).
    pub new_game: bool,
    /// The furthest level reached after the start, or -1.
    pub furthest: i32,
}

impl Replay {
    /// What has a row of its own on the Replays page, newest first. None stands for the whole file.
    pub fn rows(&self) -> Vec<Option<&Attempt>> {
        attempts::rows(&self.attempts, self.frames)
    }

    pub fn mark_deleted(&mut self, deleted: &attempts::Deleted) {
        deleted.mark(&mut self.attempts, |frame| (&self.path, frame));
    }

    /// The attempt that a check plays: of a console recording with several the one that got furthest, as all of
    /// them can take hours. None for the whole file.
    pub fn to_check(&self) -> Option<&Attempt> {
        let several = self.meta.console.is_some() && self.attempts.len() > 1;
        attempts::furthest(&self.attempts).filter(|a| several || (self.is_copy() && a.start > 0))
    }

    /// The runs that it can be compared with.
    pub fn best_of(&self) -> crate::BestOf {
        if self.meta.console.is_some() {
            return console_replays::BEST_OF;
        }
        crate::BestOf { platform: crate::Platform::Emulator, solo: self.meta.solo, fast_loads: self.meta.fast_loads }
    }

    /// What a check has shown of this attempt, or of the whole file.
    pub fn checked(&self, attempt: Option<&Attempt>) -> Option<Outcome> {
        let Some(attempt) = attempt else { return self.check };
        if self.check_part.is_some_and(|(first, last)| !(first..=last).contains(&attempt.chosen)) {
            return None;
        }
        // Where a later one went another way says nothing of it.
        self.check.map(|check| match check {
            Outcome::Differs(frame) if frame >= attempt.end => Outcome::Matched,
            check => check,
        })
    }

    /// The run in it, or the one that got furthest of several.
    pub fn run(&self) -> Option<&Run> {
        attempts::furthest(&self.attempts).map(|a| &a.run)
    }

    /// A Wii played it by itself to time loads. It isn't a run.
    pub fn is_load_test(&self) -> bool {
        self.meta.console.as_ref().is_some_and(|c| c.load_test)
    }

    /// Whether the file has a copy of one attempt.
    pub fn is_copy(&self) -> bool {
        self.meta.console.as_ref().is_some_and(|c| c.attempt.is_some())
    }

    /// Whether it was given up before anything was finished.
    pub fn is_reset(&self) -> bool {
        match attempts::furthest(&self.attempts) {
            _ if self.is_load_test() => false,
            // The first recordings with this only say how far they got.
            Some(attempt) => attempt.is_reset() && self.progress.is_none_or(|p| p.furthest < FIRST_LEVEL_CLEARED),
            None if self.meta.console.is_some() => self.frames < 5 * 60 * FPS,
            None => self.progress.is_some_and(|p| p.new_game && p.furthest < FIRST_LEVEL_CLEARED),
        }
    }

    /// Why this recording won't play the way it was played, if it's from before 1.0. One from a Wii has the
    /// `LINK_COMPAT` of the Podrace that copied it, which says nothing about the run.
    pub fn warning(&self) -> Option<String> {
        if self.meta.console.is_some() || self.meta.link_compat.is_some_and(|c| c >= FIRST_PLAYABLE_COMPAT) {
            return None;
        }
        let from = match self.meta.version.as_str() {
            "" => "an older Podrace".into(),
            version => format!("Podrace {version}"),
        };
        Some(format!(
            "Recorded with {from}. Replays from before 1.0 aren't supported here, so watch it in that \
             version."
        ))
    }

    pub fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }
}

/// What the emulator gets to play a recording. Only the recording itself is on the disk.
pub struct PlaybackFiles {
    /// Where the emulator finds the inputs.
    pub pads: PathBuf,
    pub codes: Option<String>,
    /// The frames that the file lacks from the start of the recording.
    pub skipped: u32,
    /// The part to show, if not all: the first frame, and the last.
    pub part: Option<(u32, u32)>,
    /// The recording has states to jump to, made here.
    pub states: bool,
    // The emulator has to have opened them before they go, so they stay until it has exited.
    _memory: Vec<MemoryFile>,
}

impl PlaybackFiles {
    /// `attempt`: only that one.
    pub fn open(path: &Path, attempt: Option<&Attempt>, key: &kept::Key) -> io::Result<Self> {
        if let Some((attempt, skipped)) = attempt.and_then(|a| Some((a, a.boot.filter(|at| *at > 0)?))) {
            let replay = load(path).ok_or_else(|| io::Error::other("The recording is damaged"))?;
            let mut bytes = Vec::new();
            console_replays::cut(&replay, attempt, &mut bytes)?;
            let mut states = kept::states(path, key, skipped);
            if let Some(states) = &mut states {
                // What the emulator gets begins at that boot.
                states[kept::BOOT].fill(0);
                write_chunk(&mut bytes, kept::TAG_STATES, states)?;
            }
            let part = (attempt.start > skipped).then(|| (attempt.start - skipped, attempt.end - 1 - skipped));
            return Self::in_memory(&bytes, skipped, part, states.is_some());
        }
        let mut files = Self::open_whole(path, key)?;
        files.part = attempt.map(|a| (a.start, a.end - 1));
        Ok(files)
    }

    /// Of one that is in a combined run.
    pub fn of_part(bytes: &[u8]) -> io::Result<Self> {
        Self::in_memory(bytes, 0, None, false)
    }

    fn in_memory(bytes: &[u8], skipped: u32, part: Option<(u32, u32)>, states: bool) -> io::Result<Self> {
        let pads = MemoryFile::with(bytes)?;
        let mut files =
            Self { pads: pads.place().into(), codes: None, skipped, part, states, _memory: vec![pads] };
        files.add_codes(Chunks::new(Cursor::new(bytes), bytes.len() as u64)?.map_or(Ok(None), codes_in)?)?;
        Ok(files)
    }

    fn add_codes(&mut self, codes: Option<String>) -> io::Result<()> {
        if let Some(codes) = codes {
            let codes = MemoryFile::with(codes.as_bytes())?;
            self.codes = Some(codes.place());
            self._memory.push(codes);
        }
        Ok(())
    }

    fn open_whole(path: &Path, key: &kept::Key) -> io::Result<Self> {
        if crate::console_replays::journal(path) {
            let mut bytes = Vec::new();
            crate::console_replays::convert(&crate::console_replays::read(path)?, &mut bytes)?;
            return Self::in_memory(&bytes, 0, None, false);
        }
        if is_pc_replay(path)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "this is a PC replay, not a GameCube replay",
            ));
        }
        if !is_v2(path)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a supported .podrace replay file",
            ));
        }
        // The emulator reads PODR v2 directly, and only needs the Gecko codes by themselves.
        let mut files = Self {
            pads: path.to_path_buf(),
            codes: None,
            skipped: 0,
            part: None,
            states: kept::states(path, key, 0).is_some(),
            _memory: Vec::new(),
        };
        files.add_codes(read_codes(path)?)?;
        Ok(files)
    }
}

pub fn root(data: &Path) -> PathBuf {
    data.join("Replays")
}

fn is_pc_replay(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 4];
    match file.read_exact(&mut magic) {
        Ok(()) => Ok(&magic == crate::pc_replays::MAGIC),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

fn is_v2(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 4];
    match file.read_exact(&mut magic) {
        Ok(()) => Ok(&magic == MAGIC),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

pub(crate) fn write_header(file: &mut impl Write) -> io::Result<()> {
    let mut header = [0u8; 8];
    header[0..4].copy_from_slice(MAGIC);
    header[4..6].copy_from_slice(&V2_VERSION.to_le_bytes());
    file.write_all(&header)
}

pub(crate) fn write_chunk(file: &mut impl Write, tag: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "replay chunk too large"))?;
    let mut header = [0u8; 5];
    header[0] = tag;
    header[1..5].copy_from_slice(&len.to_le_bytes());
    file.write_all(&header)?;
    file.write_all(payload)
}

pub(crate) struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> HashingReader<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    pub(crate) fn finalize_hex(self) -> String {
        format!("{:x}", self.hasher.finalize())
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

pub(crate) fn skip_buffered<R: BufRead>(reader: &mut R, mut len: u64) -> io::Result<()> {
    while len > 0 {
        let avail = reader.fill_buf()?.len();
        if avail == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected EOF"));
        }
        let take = avail.min(len as usize);
        reader.consume(take);
        len -= take as u64;
    }
    Ok(())
}

pub(crate) fn drain_to_eof<R: BufRead>(reader: &mut R) -> io::Result<()> {
    loop {
        let avail = reader.fill_buf()?.len();
        if avail == 0 {
            return Ok(());
        }
        reader.consume(avail);
    }
}

fn seek_skip(reader: &mut BufReader<File>, len: u64) -> io::Result<()> {
    let offset = i64::try_from(len)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chunk too large to seek"))?;
    reader.seek_relative(offset)
}

/// Goes through a replay's chunks in order. One cut off by a crash ends it, as if the file stopped before it.
struct Chunks<R> {
    reader: R,
    /// The file's size, and how far into it the next chunk starts.
    size: u64,
    pos: u64,
}

/// A chunk's tag, and how long it is.
#[derive(Clone, Copy)]
struct Chunk {
    tag: u8,
    len: u64,
}

impl<R: BufRead> Chunks<R> {
    /// None if this isn't a GameCube replay that this Podrace knows.
    fn new(mut reader: R, size: u64) -> io::Result<Option<Self>> {
        if size < HEADER_SIZE {
            return Ok(None);
        }
        let mut header = [0; HEADER_SIZE as usize];
        reader.read_exact(&mut header)?;
        Ok(known_version(&header).then_some(Self { reader, size, pos: HEADER_SIZE }))
    }

    /// The next chunk. `read`, `start` or `skip` has to take what is in it before the one after.
    fn next(&mut self) -> Option<Chunk> {
        if self.pos + CHUNK_HEADER_SIZE > self.size {
            return None;
        }
        let mut header = [0; CHUNK_HEADER_SIZE as usize];
        self.reader.read_exact(&mut header).ok()?;
        self.pos += CHUNK_HEADER_SIZE;
        let len = u64::from(u32::from_le_bytes(header[1..5].try_into().unwrap()));
        if len > self.size - self.pos {
            return None;
        }
        self.pos += len;
        Some(Chunk { tag: header[0], len })
    }

    fn read(&mut self, chunk: Chunk) -> Option<Vec<u8>> {
        let mut data = vec![0; chunk.len as usize];
        self.reader.read_exact(&mut data).ok()?;
        Some(data)
    }

    /// The first `N` bytes of a chunk that has at least as many. `skip` passes over the rest.
    fn start<const N: usize>(&mut self, chunk: Chunk, skip: Skip<R>) -> Option<[u8; N]> {
        let mut data = [0; N];
        self.reader.read_exact(&mut data).ok()?;
        skip(&mut self.reader, chunk.len - N as u64).ok()?;
        Some(data)
    }
}

/// `seek_skip`, or `skip_buffered` to have the bytes read on the way.
type Skip<R> = fn(&mut R, u64) -> io::Result<()>;

fn open_chunks(path: &Path) -> io::Result<Option<Chunks<BufReader<File>>>> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    Chunks::new(BufReader::with_capacity(BUF_CAPACITY, file), size)
}

/// What a GameCube replay holds, apart from its inputs and states.
#[derive(Default)]
struct Contents {
    meta: Option<Meta>,
    codes: Option<String>,
    /// By the footer, or without one by the inputs that are there.
    frames: u32,
    progress: Option<Progress>,
    /// Its MARKERS and ROOMS, whole.
    timeline: Vec<(u8, Vec<u8>)>,
    /// What the console's recorder wrote, block by block.
    console: Vec<console_replays::Block>,
    /// What a check found.
    check: Option<Check>,
}

impl Contents {
    fn read<R: BufRead>(chunks: &mut Chunks<R>, skip: Skip<R>) -> Self {
        let mut all = Self::default();
        let mut footer = None;
        while let Some(chunk) = chunks.next() {
            if all.add(chunks, chunk, skip, &mut footer).is_none() {
                break;
            }
        }
        all.frames = footer.unwrap_or(all.frames);
        all
    }

    /// None if the chunk couldn't be read.
    fn add<R: BufRead>(
        &mut self, chunks: &mut Chunks<R>, chunk: Chunk, skip: Skip<R>, footer: &mut Option<u32>,
    ) -> Option<()> {
        let int = |data: &[u8], at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        match chunk.tag {
            TAG_META => self.meta = serde_json::from_slice(&chunks.read(chunk)?).ok(),
            TAG_CODES if self.meta.as_ref().is_none_or(|m| m.codes) => {
                self.codes = String::from_utf8(chunks.read(chunk)?).ok();
            }
            TAG_PROGRESS if chunk.len >= 5 => {
                let data: [u8; 5] = chunks.start(chunk, skip)?;
                self.progress = Some(Progress { new_game: data[0] & 1 != 0, furthest: int(&data, 1) as i32 });
            }
            TAG_FRAMES if chunk.len >= 6 => {
                let data: [u8; 6] = chunks.start(chunk, skip)?;
                if int(&data, 0) == self.frames {
                    let count = u16::from_le_bytes([data[4], data[5]]);
                    self.frames = self.frames.saturating_add(u32::from(count));
                }
            }
            TAG_FOOTER if chunk.len == 8 => {
                let data: [u8; 8] = chunks.start(chunk, skip)?;
                if &data[4..] == FOOTER_MAGIC {
                    *footer = Some(int(&data, 0));
                }
            }
            console_replays::TAG_CONSOLE if chunk.len == 512 => self.console.push(chunks.start(chunk, skip)?),
            kept::TAG_CHECK => self.check = serde_json::from_slice(&chunks.read(chunk)?).ok(),
            TAG_ROOMS | TAG_MARKERS => self.timeline.push((chunk.tag, chunks.read(chunk)?)),
            _ => skip(&mut chunks.reader, chunk.len).ok()?,
        }
        Some(())
    }

    /// The names of the Gecko codes that were on.
    fn code_names(&self) -> Vec<String> {
        let on = self.meta.as_ref().is_some_and(|m| m.codes);
        let text = self.codes.as_deref().filter(|_| on).unwrap_or_default();
        crate::codes::parse(text).into_iter().filter(|c| c.enabled).map(|c| c.name).collect()
    }

    /// The markers, and the rooms. Older files have no rooms: the markers say which there were.
    fn markers_and_rooms(&self) -> (Vec<Marker>, Vec<RoomSplit>) {
        let (mut markers, mut rooms) = (Vec::new(), Vec::new());
        for (tag, data) in &self.timeline {
            match *tag {
                TAG_ROOMS => rooms.extend(decode_rooms(data)),
                _ => parse_markers_chunk(data, &mut markers),
            }
        }
        markers.sort_by_key(|m| (m.frame, m.kind));
        if rooms.is_empty() {
            rooms = derive_rooms_from_markers(&markers, self.frames);
        }
        (markers, rooms)
    }
}

fn read_codes(path: &Path) -> io::Result<Option<String>> {
    open_chunks(path)?.map_or(Ok(None), codes_in)
}

fn codes_in<R: BufRead + Seek>(mut chunks: Chunks<R>) -> io::Result<Option<String>> {
    while let Some(chunk) = chunks.next() {
        match chunk.tag {
            TAG_CODES => return Ok(chunks.read(chunk).and_then(|text| String::from_utf8(text).ok())),
            // It is always before these.
            TAG_FRAMES | TAG_STATE | TAG_DISC_STATE => break,
            _ => _ = chunks.reader.seek(io::SeekFrom::Current(chunk.len as i64))?,
        }
    }
    Ok(None)
}

/// What a GameCube replay's MARKERS and ROOMS say of its runs.
#[derive(Default)]
pub struct Timeline {
    levels: Vec<(u32, i32)>,
    table: Vec<(u32, What)>,
    /// When each level came into the picture.
    shown: Vec<(u32, What)>,
    rooms: Vec<RoomSplit>,
    clock: Vec<Record>,
}

impl Timeline {
    pub fn has_table(&self) -> bool {
        !self.table.is_empty()
    }

    pub fn has_shown(&self) -> bool {
        !self.shown.is_empty()
    }

    pub fn rooms(&mut self) -> &mut Vec<RoomSplit> {
        &mut self.rooms
    }

    pub fn clock(&mut self) -> &mut Vec<Record> {
        &mut self.clock
    }

    fn add(&mut self, tag: u8, chunk: &[u8]) {
        if tag == TAG_ROOMS {
            self.rooms.extend(decode_rooms(chunk));
            return;
        }
        for r in chunk.chunks_exact(12) {
            let int = |at: usize| u32::from_le_bytes(r[at..at + 4].try_into().unwrap());
            self.mark(int(0), r[4], r[5], int(8) as i32);
        }
    }

    /// A marker (PodraceReplay.h).
    pub fn mark(&mut self, frame: u32, kind: u8, flags: u8, value: i32) {
        match kind {
            1 => self.levels.push((frame, value)),
            2 if flags == 0 => self.shown.push((frame, What::Shown(value))),
            5 => self.table.push((frame, What::Table(flags, value as u16))),
            6 => self.table.push((frame, What::FreePlay(value != 0))),
            crate::checks::CLOCK => self.clock.push(Record { frame, ms: value.max(0) as u32, refreshes: flags }),
            _ => {}
        }
    }

    /// The attempts in these `frames`. `new_game`: the recording starts at one.
    fn attempts(self, new_game: bool, clock: &Clock, frames: u32) -> Vec<Attempt> {
        let time = |frame| clock.ms(frame).unwrap_or_else(|| frames_ms(frame, true));
        let mut events = runs::timeline_events(self.levels.into_iter(), &self.rooms, time);
        let ms = |frame| Point { frame, ms: time(frame) };
        // Recordings before the save table was in them don't say whether it was Free Play either.
        if let Some(first) = self.table.first() {
            events.push((ms(first.0), What::FreePlay(false)));
        }
        events.extend(self.table.into_iter().chain(self.shown).map(|(frame, what)| (ms(frame), what)));
        if new_game && !self.rooms.iter().any(|r| r.kind == RoomKind::NewGame) {
            events.push((Point::default(), What::NewGame));
        }
        let mut attempts = runs::from_events(events, false, frames);
        for attempt in &mut attempts {
            attempt.run.untimed = clock.is_empty();
            attempt.length = clock.ms(attempt.end).zip(clock.ms(attempt.start)).map(|(end, start)| end.saturating_sub(start));
        }
        attempts
    }
}

pub fn load(path: &Path) -> Option<Replay> {
    if !path.is_file() || path.extension()?.to_str()? != EXTENSION {
        return None;
    }
    if crate::console_replays::journal(path) {
        return crate::console_replays::read(path).ok().map(|run| run.replay());
    }
    let mut chunks = open_chunks(path).ok()??;
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    found_in(path, size, Contents::read(&mut chunks, seek_skip))
}

/// One that is in a combined run, by its name there.
pub fn load_part(name: &Path, bytes: &[u8]) -> Option<Replay> {
    let mut chunks = Chunks::new(Cursor::new(bytes), bytes.len() as u64).ok()??;
    found_in(name, bytes.len() as u64, Contents::read(&mut chunks, skip_buffered))
}

fn found_in(path: &Path, size: u64, held: Contents) -> Option<Replay> {
    if held.frames == 0 {
        return None;
    }
    let code_names = held.code_names();
    let check = held.check.clone().or_else(|| crate::checks::load_old(path));
    let mut splitter = console_replays::Splitter::with(check.as_ref().map(|c| c.table()).unwrap_or_default());
    held.console.iter().for_each(|block| splitter.add(block));
    let mut timeline = Timeline::default();
    held.timeline.iter().for_each(|(tag, data)| timeline.add(*tag, data));

    let meta = held.meta.unwrap_or_default();
    let console_time = splitter.time.clone();
    let mut attempts = splitter.finish();
    if meta.console.as_ref().is_some_and(|c| c.load_test) {
        attempts.clear();
    }
    if let Some(copy) = meta.console.as_ref().and_then(|c| c.attempt.as_ref()) {
        // Podrace 1.1 began one on the title screen with New Game itself.
        attempts.retain(|a| a.start == copy.start || a.chosen == copy.start);
        for attempt in &mut attempts {
            attempt.number = copy.number;
        }
    }
    let new_game = held.progress.is_some_and(|p| p.new_game);
    if let Some(check) = &check {
        check.add_to(&mut timeline);
    }
    let clock = Clock::from_records(std::mem::take(&mut timeline.clock));
    if meta.console.is_none() {
        attempts = timeline.attempts(new_game, &clock, held.frames);
    }
    attempts.iter_mut().for_each(|attempt| attempt.run.marked = meta.practice);
    Some(Replay {
        path: path.to_path_buf(),
        frames: held.frames,
        length: clock.ms(held.frames).or(console_time.ms(held.frames)),
        size,
        progress: held.progress,
        code_names,
        attempts,
        check: check.as_ref().map(|c| c.outcome()),
        check_part: check.and_then(|c| c.part()),
        meta,
        on_card: false,
    })
}

/// Reads both timeline markers (`TAG_MARKERS`) and per-room splits (`TAG_ROOMS`, falling back to
/// spans derived from `TAG_MARKERS` on older files) in a single buffered pass.
#[cfg(test)]
pub fn timeline_and_rooms(path: &Path) -> io::Result<(Vec<Marker>, Vec<RoomSplit>)> {
    read_timeline(path).map(|(markers, rooms, _)| (markers, rooms))
}

fn read_timeline(path: &Path) -> io::Result<(Vec<Marker>, Vec<RoomSplit>, Clock)> {
    let Some(mut chunks) = open_chunks(path)? else { return Ok(Default::default()) };
    Ok(timeline_of(&Contents::read(&mut chunks, seek_skip)))
}

/// The `timed_rooms` of one that is in a combined run.
pub fn timed_rooms_of_part(bytes: &[u8]) -> io::Result<(Vec<RoomSplit>, Clock)> {
    let Some(mut chunks) = Chunks::new(Cursor::new(bytes), bytes.len() as u64)? else { return Ok(Default::default()) };
    let (_, rooms, clock) = timeline_of(&Contents::read(&mut chunks, skip_buffered));
    Ok((rooms, clock))
}

fn timeline_of(held: &Contents) -> (Vec<Marker>, Vec<RoomSplit>, Clock) {
    let (markers, rooms) = held.markers_and_rooms();
    let mut said = Timeline::default();
    held.timeline.iter().for_each(|(tag, data)| said.add(*tag, data));
    let mut clock = Clock::from_records(said.clock);
    if clock.is_empty() {
        let mut console = console_replays::Splitter::default();
        held.console.iter().for_each(|block| console.add(block));
        clock = console.time;
    }
    (markers, rooms, clock)
}

/// Reads per-room splits (`TAG_ROOMS`) from a `.podrace` replay without decoding frames, falling
/// back to spans derived from `TAG_MARKERS` on older files.
pub fn rooms(path: &Path) -> io::Result<Vec<RoomSplit>> {
    Ok(timed_rooms(path)?.0)
}

/// `rooms`, and the clock that times them.
pub fn timed_rooms(path: &Path) -> io::Result<(Vec<RoomSplit>, Clock)> {
    let (_, rooms, clock) = read_timeline(path)?;
    // A console's recording has none. Playing it may have shown them.
    let split = rooms.iter().any(|r| r.kind != RoomKind::Split);
    let Some(check) = crate::checks::load(path) else { return Ok((rooms, clock)) };
    let rooms = if split || check.rooms().is_empty() { rooms } else { check.rooms().to_vec() };
    let clock = if clock.is_empty() { Clock::from_records(check.clock().clone()) } else { clock };
    Ok((rooms, clock))
}

/// Single-pass inspection for combined runs: loads metadata, codes, progress, rooms (with marker
/// fallback), and full-file SHA-256 in one sequential buffered pass.
pub(crate) fn inspect_for_combine(path: &Path) -> io::Result<Option<(Replay, Vec<RoomSplit>, String)>> {
    if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some(EXTENSION) {
        return Ok(None);
    }
    let size = fs::metadata(path)?.len();
    let Some(mut chunks) = open_chunks(path)? else { return Ok(None) };
    let held = Contents::read(&mut chunks, seek_skip);
    if held.frames == 0 {
        return Ok(None);
    }
    let sha256 = kept::sha256(path)?;
    let (_, rooms) = held.markers_and_rooms();
    let replay = Replay {
        check: None,
        check_part: None,
        path: path.to_path_buf(),
        frames: held.frames,
        length: None,
        size,
        progress: held.progress,
        code_names: held.code_names(),
        meta: held.meta.unwrap_or_default(),
        attempts: Vec::new(),
        on_card: false,
    };
    Ok(Some((replay, rooms, sha256)))
}

/// Every replay saved, newest first.
pub fn list(root: &Path) -> Vec<Replay> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(EXTENSION))
        .collect();
    let mut replays = crate::index::read_all(&root.join(INDEX), paths, crate::checks::path, load);
    replays.sort_by(|a, b| {
        (b.meta.started, b.path.file_stem()).cmp(&(a.meta.started, a.path.file_stem()))
    });
    sort(&mut replays);
    replays
}

/// Newest first, whatever clock each was recorded by.
pub fn sort(replays: &mut [Replay]) {
    replays.sort_by_cached_key(|r| {
        let number = r.meta.console.as_ref().map_or(0, |c| c.number);
        std::cmp::Reverse((placed(r), number))
    });
}

/// When a recording goes in the list. One from a Wii whose clock is ahead goes by when its file was written,
/// or it would stay above every later run.
fn placed(replay: &Replay) -> u64 {
    if !replay.meta.console.as_ref().is_some_and(|_| ahead(replay.meta.started)) {
        return replay.meta.wall_time();
    }
    let written = fs::metadata(&replay.path).and_then(|m| m.modified()).ok();
    let written = written.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |t| t.as_secs());
    // A card's own times are by the same clock.
    if ahead(written) { local(now()) } else { local(written) }
}

/// Whether a console's clock can't have been right, as that is still to come. A day is for time zones.
fn ahead(started: u64) -> bool {
    started > now() + 24 * 60 * 60
}

/// The date that a console gave a recording, and whose date it is if it can't be right.
pub fn console_date(started: u64) -> String {
    let date = wall_date(started);
    if ahead(started) { format!("Wii clock: {date}") } else { date }
}

/// Creates a new single-file `.podrace` replay, named for the time (UTC) it started, with its
/// header, metadata and optional Gecko codes already written so the emulator can append frames.
/// `card`: the memory card that the run starts with.
pub fn create(root: &Path, meta: &Meta, codes: Option<&Path>, card: &Card) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    let (y, mo, d, h, mi, s) = civil(meta.started);
    let base = format!("{y:04}-{mo:02}-{d:02}_{h:02}{mi:02}{s:02}");
    let mut path = root.join(format!("{base}.{EXTENSION}"));
    let mut n = 2;
    while path.exists() {
        path = root.join(format!("{base}-{n}.{EXTENSION}"));
        n += 1;
    }
    let mut file = File::create(&path)?;
    write_header(&mut file)?;
    let meta_bytes = serde_json::to_vec(meta)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_chunk(&mut file, TAG_META, &meta_bytes)?;
    if let Some(codes_path) = codes {
        let codes_bytes = fs::read(codes_path)?;
        if !codes_bytes.is_empty() {
            write_chunk(&mut file, TAG_CODES, &codes_bytes)?;
        }
    }
    if !card.is_blank() {
        write_chunk(&mut file, console_replays::TAG_CONSOLE_SAVE, &card.chunk())?;
    }
    file.sync_all()?;
    Ok(path)
}

/// Cleans up after the recorder exits: drops recordings shorter than one second (e.g. a failed
/// start or closing during shader compilation). Completed recordings are already valid on disk.
pub fn finish(path: &Path) -> io::Result<()> {
    let mut replay = load(path);
    if replay.is_none() && path.exists() {
        // A file that can't be read now, such as while an antivirus has it, may be a whole run.
        io::copy(&mut File::open(path)?, &mut io::sink())?;
        replay = load(path);
    }
    let keep = replay.is_some_and(|replay| replay.frames >= FPS);
    if !keep && path.exists() {
        delete(path)?;
    }
    Ok(())
}

/// Whether this is a GameCube replay as Podrace keeps them.
pub fn is_replay(path: &Path) -> bool {
    is_v2(path).unwrap_or(false)
}

/// Adds a replay that someone shared.
pub fn import(src: &Path, root: &Path) -> io::Result<PathBuf> {
    if load(src).is_none() {
        return Err(io::Error::other("The file is damaged or not a GameCube replay"));
    }
    fs::create_dir_all(root)?;
    let dest = root.join(src.file_name().ok_or_else(|| io::Error::other("The file has no name"))?);
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    kept::copy_recording(src, temp.as_file_mut())?;
    temp.as_file_mut().sync_all()?;
    temp.persist_noclobber(&dest).map_err(|e| e.error)?;
    Ok(dest)
}

/// Saves a copy to share, whole or not at all. What Podrace added for this computer stays here.
pub fn export(src: &Path, dst: &Path) -> io::Result<()> {
    if matches!((fs::canonicalize(src), fs::canonicalize(dst)), (Ok(a), Ok(b)) if a == b) {
        return Err(io::Error::other("That's the replay itself. Choose another place."));
    }
    let dir = dst.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    kept::copy_recording(src, temp.as_file_mut())?;
    temp.as_file_mut().sync_all()?;
    temp.persist(dst).map_err(|e| e.error)?;
    Ok(())
}

pub fn delete(path: &Path) -> io::Result<()> {
    let _ = fs::remove_file(crate::checks::path(path));
    fs::remove_file(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The recording that the emulator gets, from a disk.
    pub(crate) fn for_the_emulator(files: &PlaybackFiles) -> Replay {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.podrace");
        fs::copy(&files.pads, &path).unwrap();
        load(&path).unwrap()
    }
    use std::io::{Seek, SeekFrom};

    fn append_fake_frames_chunk(path: &Path, first: u32, count: u16) {
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        let mut payload = Vec::new();
        payload.extend_from_slice(&first.to_le_bytes());
        payload.extend_from_slice(&count.to_le_bytes());
        payload.push(2); // ports
        payload.push(0); // checksum_count
        payload.extend_from_slice(&[0xaa; 16]); // placeholder compressed payload
        write_chunk(&mut file, TAG_FRAMES, &payload).unwrap();
    }

    fn append_footer(path: &Path, total_frames: u32) {
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&total_frames.to_le_bytes());
        payload.extend_from_slice(FOOTER_MAGIC);
        write_chunk(&mut file, TAG_FOOTER, &payload).unwrap();
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil(1_796_481_845), (2026, 12, 5, 14, 44, 5));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(from_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(from_iso("2026-12-05T14:44:05Z"), Some(1_796_481_845));
        assert_eq!(from_iso("2000-02-29T00:00:00Z"), Some(951_782_400));
        for odd in ["", "2026-12-05", "2026-13-05T14:44:05Z", "2026-12-05T14:44Z", "1969-12-31T23:59:59Z"] {
            assert_eq!(from_iso(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_wii_clock_that_is_ahead_does_not_keep_a_run_on_top() {
        let dir = tempfile::tempdir().unwrap();
        let replay = |name: &str, started: u64, number: u32| {
            let path = dir.path().join(name);
            fs::write(&path, b"").unwrap();
            let run = crate::console_replays::Run { path, started, number, ..Default::default() };
            run.replay()
        };
        let today = now();
        let ahead = today + 8 * 365 * 24 * 60 * 60;
        let mut list = vec![
            replay("old", today - 9_000_000, 1),
            replay("ahead", ahead, 2),
            replay("ahead again", ahead + 60, 3),
            replay("later", today + 20 * 60 * 60, 4),
        ];
        sort(&mut list);
        let numbers: Vec<_> = list.iter().map(|r| r.meta.console.as_ref().unwrap().number).collect();
        assert_eq!(numbers, [4, 3, 2, 1]);
        assert!(list[1].meta.date().starts_with("Wii clock: "));
        assert_eq!(list[3].meta.date(), wall_date(list[3].meta.started));
    }

    #[test]
    fn a_check_counts_for_the_attempt_that_it_played() {
        let attempt = |number: u32, start: u32, end: u32| Attempt { number, start, chosen: start + 100, end, ..Attempt::default() };
        let all = [attempt(1, 0, 3000), attempt(2, 2900, 9000)];
        let mut replay = Replay { frames: 9000, attempts: all.to_vec(), ..Replay::default() };
        replay.meta.console = serde_json::from_str(r#"{"id": "a", "number": 1, "resets": 0, "level": -1, "finished": true}"#).unwrap();
        assert_eq!(replay.to_check().unwrap().number, 2);
        (replay.check, replay.check_part) = (Some(Outcome::Matched), Some((2900, 8999)));
        let checked = |replay: &Replay| all.each_ref().map(|a| replay.checked(Some(a)));
        assert_eq!(checked(&replay), [None, Some(Outcome::Matched)]);
        // Once that one is deleted, the other still has to be played.
        replay.attempts[1].deleted = true;
        assert_eq!(replay.to_check().unwrap().number, 1);
        assert_eq!(checked(&replay)[0], None);
        // All of the file was played. What differs in the second says nothing of the first.
        (replay.check, replay.check_part) = (Some(Outcome::Differs(4000)), None);
        assert_eq!(checked(&replay), [Some(Outcome::Matched), Some(Outcome::Differs(4000))]);
    }

    #[test]
    fn durations_and_sizes() {
        assert_eq!(duration(60 * 125), "2:05");
        assert_eq!(duration(60 * 3723), "1:02:03");
        assert_eq!(parse_time("45"), Some(45 * FPS));
        assert_eq!(parse_time("2:05"), Some(125 * FPS));
        assert_eq!(parse_time("1:02:03"), Some(3723 * FPS));
        assert_eq!(parse_time("1:60"), None);
        assert_eq!(parse_time(""), None);
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(184 * 1024), "184 KB");
        assert_eq!(format_size(1_572_864), "1.5 MB");
    }

    #[test]
    fn creates_loads_and_opens_v2_single_file_replay() {
        let root = tempfile::tempdir().unwrap();
        let codes = root.path().join("active.ini");
        let ini = "[Gecko]\n$Test [A]\n04000000 00000001\n$Off\n[Gecko_Enabled]\n$Test\n";
        fs::write(&codes, ini).unwrap();
        let meta = Meta {
            version: "0.5.0".into(),
            link_compat: Some(35),
            started: 1_796_481_845,
            solo: true,
            codes: true,
            dual_core: true,
            fast_loads: true,
            ..Meta::default()
        };
        let path = create(root.path(), &meta, Some(&codes), &Card::default()).unwrap();
        assert!(path.is_file());
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some(EXTENSION));

        // Before enough frames are recorded, finish removes the short file.
        append_fake_frames_chunk(&path, 0, 30);
        assert_eq!(load(&path).unwrap().frames, 30);

        // Append enough frames and a clean footer.
        append_fake_frames_chunk(&path, 30, 90);
        append_footer(&path, 120);
        finish(&path).unwrap();
        assert!(path.is_file());

        let mut loaded = list(root.path());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].path, path);
        assert_eq!(loaded[0].frames, 120);
        assert!(loaded[0].size > 0);
        assert_eq!(loaded[0].code_names, ["Test"]);
        assert_eq!(loaded[0].meta.link_compat, Some(35));
        assert!(loaded[0].warning().unwrap().contains("Podrace 0.5.0"));
        loaded[0].meta.link_compat = Some(podrace_proto::LINK_COMPAT);
        assert_eq!(loaded[0].warning(), None);
        loaded[0].meta.link_compat = Some(35);
        assert!(loaded[0].meta.fast_loads);
        assert!(loaded[0].meta.solo && loaded[0].meta.codes && loaded[0].meta.dual_core);

        let files = PlaybackFiles::open(&path, None, &[7; 32]).unwrap();
        // v2 passes the single .podrace file directly without copying frames.
        assert_eq!(files.pads, path);
        assert_eq!(fs::read_to_string(files.codes.as_ref().unwrap()).unwrap(), ini);
    }

    #[test]
    fn crashed_v2_replay_without_footer_or_with_truncated_tail_still_loads() {
        let root = tempfile::tempdir().unwrap();
        let meta = Meta {
            started: 100,
            solo: true,
            ..Meta::default()
        };
        let path = create(root.path(), &meta, None, &Card::default()).unwrap();
        append_fake_frames_chunk(&path, 0, 60);
        append_fake_frames_chunk(&path, 60, 60);
        // Simulate a half-written chunk from a crash mid-write.
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[TAG_FRAMES, 0xff, 0x00, 0x00, 0x00, 0x78, 0x00])
            .unwrap();

        let replay = load(&path).unwrap();
        assert_eq!(replay.frames, 120);
        assert_eq!(replay.meta.started, 100);
        assert!(PlaybackFiles::open(&path, None, &[7; 32]).unwrap().codes.is_none());
    }

    fn append_progress(path: &Path, new_game: bool, furthest: i32) {
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        let mut payload = vec![u8::from(new_game)];
        payload.extend_from_slice(&furthest.to_le_bytes());
        write_chunk(&mut file, TAG_PROGRESS, &payload).unwrap();
    }

    #[test]
    fn v3_progress_marks_resets_and_runs() {
        let root = tempfile::tempdir().unwrap();
        let meta = Meta {
            started: 1,
            solo: true,
            ..Meta::default()
        };
        let path = create(root.path(), &meta, None, &Card::default()).unwrap();
        // The emulator writes v3 when the starting state is stored as disc references.
        let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(4)).unwrap();
        file.write_all(&V3_VERSION.to_le_bytes()).unwrap();
        drop(file);
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write_chunk(&mut file, TAG_DISC_STATE, &[0; 32]).unwrap();
        drop(file);
        append_progress(&path, true, -1);
        append_fake_frames_chunk(&path, 0, 120);
        append_progress(&path, true, 3);
        append_footer(&path, 120);

        let replay = load(&path).unwrap();
        assert_eq!(replay.frames, 120);
        assert_eq!(
            replay.progress,
            Some(Progress {
                new_game: true,
                furthest: 3
            })
        );
        assert!(replay.is_reset());
        assert!(PlaybackFiles::open(&path, None, &[7; 32]).unwrap().codes.is_none());

        // Reaching Negotiations' status screen makes it a run; the last PROGRESS chunk counts.
        append_progress(&path, true, FIRST_LEVEL_CLEARED);
        assert!(!load(&path).unwrap().is_reset());
    }

    #[test]
    fn replays_without_a_new_game_are_never_resets() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &Meta { started: 1, ..Default::default() }, None, &Card::default()).unwrap();
        append_fake_frames_chunk(&path, 0, 120);
        append_footer(&path, 120);
        assert!(!load(&path).unwrap().is_reset());
        append_progress(&path, false, 0);
        assert!(!load(&path).unwrap().is_reset());
    }

    #[test]
    fn reads_optional_marker_chunks_and_skips_them_when_missing() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &Meta { started: 1, ..Default::default() }, None, &Card::default()).unwrap();
        append_fake_frames_chunk(&path, 0, 120);
        append_footer(&path, 120);
        assert!(timeline_and_rooms(&path).unwrap().0.is_empty());

        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        let mut payload = Vec::new();
        let mut push = |frame: u32, kind: u8, flags: u8, value: i32| {
            payload.extend_from_slice(&frame.to_le_bytes());
            payload.push(kind);
            payload.push(flags);
            payload.extend_from_slice(&0u16.to_le_bytes());
            payload.extend_from_slice(&value.to_le_bytes());
        };
        push(60, 1, 0, 123);
        push(120, 2, 1, 0);
        push(180, 1, 0, 2);
        push(240, 3, 1, 0);
        push(260, 3, 0, 0); // unpause: not a marker start
        write_chunk(&mut file, TAG_MARKERS, &payload).unwrap();

        let (markers, _) = timeline_and_rooms(&path).unwrap();
        assert_eq!(markers.len(), 4);
        assert_eq!((markers[0].frame, markers[0].kind, markers[0].level, markers[0].label.as_str()), (60, MarkerKind::Level, 123, "Dexter's Diner"));
        assert_eq!((markers[1].frame, markers[1].kind), (120, MarkerKind::Load));
        assert_eq!((markers[2].frame, markers[2].kind, markers[2].level, markers[2].label.as_str()), (180, MarkerKind::Level, 2, "Negotiations"));
        assert_eq!((markers[3].frame, markers[3].kind), (240, MarkerKind::Pause));

        // Without TAG_ROOMS, rooms() derives spans from markers.
        let fallback = rooms(&path).unwrap();
        assert_eq!(fallback.len(), 2);
        assert_eq!(fallback[0].name, "Dexter's Diner");
        assert_eq!((fallback[0].start_frame, fallback[0].end_frame), (60, 180));
        assert_eq!(fallback[1].name, "Negotiations");
        assert_eq!((fallback[1].start_frame, fallback[1].end_frame), (180, 180));
    }

    #[test]
    fn reads_room_splits_and_runs() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &Meta { started: 1, ..Default::default() }, None, &Card::default()).unwrap();
        append_fake_frames_chunk(&path, 0, 500);
        let mut payload = Vec::new();
        let mut push = |start: u32, end: u32, level: i32, kind: u8, flags: u8, name: &str| {
            payload.extend_from_slice(&start.to_le_bytes());
            payload.extend_from_slice(&end.to_le_bytes());
            payload.extend_from_slice(&level.to_le_bytes());
            payload.push(kind);
            payload.push(flags);
            payload.push(name.len() as u8);
            payload.push(0);
            payload.extend_from_slice(name.as_bytes());
        };
        push(10, 10, 124, 3, 1, "New Game");
        push(40, 220, 2, 1, 1, "Negotiations - Room 1");
        push(220, 400, 3, 2, 1, "Negotiations - Hangar");
        push(460, 460, 19, 4, 3, "Darth Maul (Any% End)");
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write_chunk(&mut file, TAG_ROOMS, &payload).unwrap();
        drop(file);
        append_footer(&path, 500);

        let splits = rooms(&path).unwrap();
        assert_eq!(splits.len(), 4);
        assert_eq!(splits[0].kind, RoomKind::NewGame);
        assert_eq!(splits[1].name, "Negotiations - Room 1");
        assert_eq!(splits[1].duration_frames(), 180);
        assert_eq!(format_split_time(splits[1].duration_frames(), false), "0:03.00");
        assert_eq!(splits[2].kind, RoomKind::ChapterEnd);
        assert_eq!(splits[3].kind, RoomKind::RunEnd);
        // Any% needs more than Darth Maul.
        let replay = load(&path).unwrap();
        let run = replay.run().unwrap();
        assert_eq!(run.start, Some(Point { frame: 10, ms: 10 * 1001 / 60 }));
        assert_eq!((run.cleared(), run.complete()), (1, vec![]));
        assert_eq!(run.segments()[0].split, frames_ms(400, true) - frames_ms(10, true));
        assert!(run.untimed);
        assert_eq!(load(&path).unwrap().length, None);

        // The same with the console's clock: five seconds of loading before the hangar.
        let mut clock = Vec::new();
        for (frame, ms) in [(0u32, 0i32), (220, 8_670)] {
            clock.extend_from_slice(&frame.to_le_bytes());
            clock.extend_from_slice(&[8, 1, 0, 0]);
            clock.extend_from_slice(&ms.to_le_bytes());
        }
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write_chunk(&mut file, TAG_MARKERS, &clock).unwrap();
        drop(file);
        let replay = load(&path).unwrap();
        let run = replay.run().unwrap();
        assert!(!run.untimed);
        assert_eq!(run.segments()[0].split, 8_670 + frames_ms(180, true) - frames_ms(10, true));
        assert_eq!(replay.length, Some(8_670 + frames_ms(280, true)));
        let (rooms, clock) = timed_rooms(&path).unwrap();
        assert_eq!(clock.between(rooms[1].start_frame, rooms[1].end_frame), 8_670 - frames_ms(40, true));
    }

    #[test]
    fn finish_keeps_what_it_cannot_read() {
        let root = tempfile::tempdir().unwrap();
        // Reading a folder fails on every system, even for an administrator.
        let path = root.path().join("run.podrace");
        fs::create_dir(&path).unwrap();
        assert!(finish(&path).is_err());
        assert!(path.exists());
    }

    #[test]
    fn finish_deletes_short_recordings() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &Meta { started: 1, ..Default::default() }, None, &Card::default()).unwrap();
        append_fake_frames_chunk(&path, 0, 30);
        append_footer(&path, 30);
        finish(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn timeline_and_rooms_match_rooms_with_and_without_their_own_chunk() {
        let root = tempfile::tempdir().unwrap();
        // 1. Replay with TAG_MARKERS and NO TAG_ROOMS (and NO footer: truncated fallback).
        let fallback_path = create(root.path(), &Meta { started: 10, solo: true, ..Default::default() }, None, &Card::default()).unwrap();
        append_fake_frames_chunk(&fallback_path, 0, 120);
        append_fake_frames_chunk(&fallback_path, 120, 180);
        let mut markers_payload = Vec::new();
        for &(frame, kind, flags, value) in &[(60u32, 1u8, 0u8, 123i32), (180, 1, 0, 2), (240, 2, 1, 0)] {
            markers_payload.extend_from_slice(&frame.to_le_bytes());
            markers_payload.push(kind);
            markers_payload.push(flags);
            markers_payload.extend_from_slice(&0u16.to_le_bytes());
            markers_payload.extend_from_slice(&value.to_le_bytes());
        }
        let mut file = fs::OpenOptions::new().append(true).open(&fallback_path).unwrap();
        write_chunk(&mut file, TAG_MARKERS, &markers_payload).unwrap();
        drop(file);

        let (m1, r1) = timeline_and_rooms(&fallback_path).unwrap();
        assert_eq!(m1.iter().map(|m| m.frame).collect::<Vec<_>>(), [60, 180, 240]);
        assert_eq!(r1, rooms(&fallback_path).unwrap());
        assert_eq!(r1.len(), 2);
        assert_eq!((r1[0].start_frame, r1[0].end_frame), (60, 180));
        assert_eq!((r1[1].start_frame, r1[1].end_frame), (180, 300));

        // 2. Replay with TAG_ROOMS + TAG_CODES + TAG_MARKERS + TAG_FOOTER.
        let codes_path = root.path().join("codes.ini");
        fs::write(&codes_path, "[Gecko]\n$Fast [A]\n04000000 00000001\n[Gecko_Enabled]\n$Fast\n").unwrap();
        let tagged_path = create(
            root.path(),
            &Meta { started: 20, solo: true, codes: true, ..Default::default() },
            Some(&codes_path),
            &crate::start_saves::free_play_card(),
        )
        .unwrap();
        let chunks = crate::live::tests::chunks(&tagged_path, 0);
        let card = chunks.iter().find(|(tag, _)| *tag == crate::console_replays::TAG_CONSOLE_SAVE).map(|(_, chunk)| chunk.clone());
        assert_eq!(card, Some(crate::start_saves::free_play_card().chunk()));
        append_fake_frames_chunk(&tagged_path, 0, 240);
        let mut rooms_payload = Vec::new();
        let name = b"Negotiations";
        rooms_payload.extend_from_slice(&30u32.to_le_bytes());
        rooms_payload.extend_from_slice(&200u32.to_le_bytes());
        rooms_payload.extend_from_slice(&2i32.to_le_bytes());
        rooms_payload.extend_from_slice(&[1, 1, name.len() as u8, 0]);
        rooms_payload.extend_from_slice(name);
        let mut file = fs::OpenOptions::new().append(true).open(&tagged_path).unwrap();
        write_chunk(&mut file, TAG_MARKERS, &markers_payload).unwrap();
        write_chunk(&mut file, TAG_ROOMS, &rooms_payload).unwrap();
        drop(file);
        append_footer(&tagged_path, 240);

        let loaded = load(&tagged_path).unwrap();
        assert_eq!(loaded.code_names, ["Fast"]);
        let (m2, r2) = timeline_and_rooms(&tagged_path).unwrap();
        assert_eq!(m2, m1);
        assert_eq!(r2, rooms(&tagged_path).unwrap());
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0].name, "Negotiations");
    }
}
