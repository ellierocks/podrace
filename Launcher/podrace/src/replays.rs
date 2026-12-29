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
//!   - `0x05` STATE:  optional compressed starting state for runs split mid-session

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use crate::clock::{Clock, Record};
use crate::console_replays;
use crate::runs::{self, Point, Run, What};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const BUF_CAPACITY: usize = 64 << 10;

pub const CODES: &str = "codes.ini";
pub const EXTENSION: &str = "podrace";

const MAGIC: &[u8; 4] = b"PODR";
const V2_VERSION: u16 = 2;
/// v3 adds DISC_STATE (a starting state stored as disc references) and PROGRESS chunks.
const V3_VERSION: u16 = 3;
const HEADER_SIZE: u64 = 8;
const CHUNK_HEADER_SIZE: u64 = 5;
const FOOTER_MAGIC: &[u8; 4] = b"ENDR";
const MIGRATION_MARKER: &str = ".format-v2";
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RoomKind {
    Split = 1,
    ChapterEnd = 2,
    NewGame = 3,
    RunEnd = 4,
    Continue = 5,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSplit {
    pub start_frame: u32,
    pub end_frame: u32,
    pub level: i32,
    pub kind: RoomKind,
    pub flags: u8,
    pub name: String,
}

impl RoomSplit {
    pub fn duration_frames(&self) -> u32 {
        self.end_frame.saturating_sub(self.start_frame)
    }

    /// The same room in a run that has this much before it.
    pub fn later(self, frames: u32) -> Self {
        let end_frame = if self.end_frame == 0 { 0 } else { self.end_frame + frames };
        Self { start_frame: self.start_frame + frames, end_frame, ..self }
    }

    pub fn is_room(&self) -> bool {
        matches!(self.kind, RoomKind::Split | RoomKind::ChapterEnd)
    }
}

/// Decodes the shared binary ROOMS chunk layout used by both `.podrace` (`0x09`) and
/// `.podrace-pc` (`0x0b`).
pub fn decode_rooms(payload: &[u8]) -> Vec<RoomSplit> {
    let mut out = Vec::new();
    let mut off = 0;
    while off + 16 <= payload.len() {
        let start_frame = u32::from_le_bytes([
            payload[off],
            payload[off + 1],
            payload[off + 2],
            payload[off + 3],
        ]);
        let end_frame = u32::from_le_bytes([
            payload[off + 4],
            payload[off + 5],
            payload[off + 6],
            payload[off + 7],
        ]);
        let level = i32::from_le_bytes([
            payload[off + 8],
            payload[off + 9],
            payload[off + 10],
            payload[off + 11],
        ]);
        let kind = match payload[off + 12] {
            1 => RoomKind::Split,
            2 => RoomKind::ChapterEnd,
            3 => RoomKind::NewGame,
            4 => RoomKind::RunEnd,
            5 => RoomKind::Continue,
            _ => {
                let nlen = payload[off + 14] as usize;
                off = off.saturating_add(16 + nlen);
                continue;
            }
        };
        let flags = payload[off + 13];
        let nlen = payload[off + 14] as usize;
        off += 16;
        if off + nlen > payload.len() {
            break;
        }
        let name = String::from_utf8_lossy(&payload[off..off + nlen]).into_owned();
        off += nlen;
        out.push(RoomSplit {
            start_frame,
            end_frame,
            level,
            kind,
            flags,
            name,
        });
    }
    out
}

/// Fallback room spans derived from timeline `Level` markers for older replays that lack a ROOMS
/// chunk.
pub fn derive_rooms_from_markers(markers: &[Marker], total_frames: u32) -> Vec<RoomSplit> {
    let levels: Vec<&Marker> = markers
        .iter()
        .filter(|m| m.kind == MarkerKind::Level && m.level >= 0)
        .collect();
    let mut out = Vec::new();
    for (i, m) in levels.iter().enumerate() {
        let end = levels
            .get(i + 1)
            .map(|next| next.frame)
            .unwrap_or(total_frames)
            .max(m.frame);
        out.push(RoomSplit {
            start_frame: m.frame,
            end_frame: end,
            level: m.level,
            kind: RoomKind::Split,
            flags: 0,
            name: m.label.clone(),
        });
    }
    out
}

/// How long frames take, in milliseconds. The GameCube shows 59.94 a second and the PC game 60.
pub fn frames_ms(frames: u32, gc: bool) -> u32 {
    (u64::from(frames) * if gc { 1001 } else { 1000 } / 60) as u32
}

/// Frames of the GameCube or PC game as `format_ms` writes them.
pub fn format_split_time(frames: u32, gc: bool) -> String {
    format_ms(frames_ms(frames, gc))
}

/// Milliseconds as "1:02:03.45" or "2:03.45".
pub fn format_ms(ms: u32) -> String {
    let cs = ms % 1000 / 10;
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{cs:02}")
    } else {
        format!("{m}:{s:02}.{cs:02}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MarkerKind {
    Level,
    Load,
    Pause,
    Desync,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub frame: u32,
    pub kind: MarkerKind,
    /// Level index for `Level` markers, or `-1` otherwise.
    pub level: i32,
    pub label: String,
}

pub fn format_level(level: i32) -> String {
    crate::chapters::level_label(level)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Level {level}"))
}

/// The level of Negotiations' status screen: a file that never reaches it is a reset.
const FIRST_LEVEL_CLEARED: i32 = 6;

fn known_version(header: &[u8; 8]) -> bool {
    &header[0..4] == MAGIC
        && matches!(u16::from_le_bytes([header[4], header[5]]), V2_VERSION | V3_VERSION)
}

/// The first `LINK_COMPAT` whose GameCube replays play the same in this version. The patches every
/// run loads changed then, so older recordings go their own way within seconds.
/// Raise it when a change to the emulator, the patches or the codes does that again.
pub const FIRST_PLAYABLE_COMPAT: u32 = 65;

/// The first `LINK_COMPAT` whose Fast loads answer disc reads at once. A replay with Fast loads from
/// before that plays with the old ones, or its loads would end sooner than they did in the run.
pub const QUICK_LOADS_COMPAT: u32 = 112;

/// The first `LINK_COMPAT` whose normal loads were fitted to videos of real Wiis.
pub const FITTED_LOADS_COMPAT: u32 = 117;

/// The first `LINK_COMPAT` whose normal loads use the drive measured on real Wiis.
pub const WII_LOADS_COMPAT: u32 = 120;

/// The first `LINK_COMPAT` whose nametags are a mod. A replay from before that gets the ones every run had
/// in the game's memory then, on or off, or its checksums wouldn't match.
pub const NAMETAGS_MOD_COMPAT: u32 = 161;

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
    /// Spectator mode: the host played ports 1 and 2 and the guest watched.
    pub spectator: bool,
    /// The names over the players showed, in a run from before `NAMETAGS_MOD_COMPAT` (on unless the run turned
    /// them off). Now `mods` has them.
    #[serde(default = "yes")]
    pub nametags: bool,
    /// The mods that were on.
    pub mods: Vec<crate::mods::Used>,
}

impl Meta {
    pub fn quick_loads(&self) -> bool {
        self.link_compat.is_some_and(|compat| compat >= QUICK_LOADS_COMPAT)
    }

    /// `PODRACE_OLD_DISC_TIMING` for a replay whose normal loads aren't the ones runs have now, so
    /// that they take as long as they did in the run.
    pub fn old_disc_timing(&self) -> Option<&'static str> {
        match self.link_compat {
            Some(compat) if compat >= WII_LOADS_COMPAT => None,
            Some(compat) if compat >= FITTED_LOADS_COMPAT => Some("2"),
            _ => Some("1"),
        }
    }

    /// Whether the names showed, for a replay from before they were a mod.
    pub fn old_nametags(&self) -> Option<bool> {
        let old = self.link_compat.is_none_or(|compat| compat < NAMETAGS_MOD_COMPAT);
        old.then_some(self.nametags)
    }

    /// When it started by the clock on the wall, in seconds as `civil` takes them.
    pub fn wall_time(&self) -> u64 {
        // A console's clock has no time zone.
        if self.console.is_some() { self.started } else { local(self.started) }
    }

    pub fn date(&self) -> String {
        wall_date(self.wall_time())
    }

    pub fn mod_names(&self) -> Vec<String> {
        self.mods.iter().map(|used| used.label_in(self.solo)).collect()
    }
}

fn yes() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Replay {
    pub path: PathBuf,
    pub meta: Meta,
    /// Total recorded frames (0 means empty; duration is `frames / FPS`).
    pub frames: u32,
    /// How long it is by the console's clock, in milliseconds, if it says.
    pub length: Option<u32>,
    /// File size on disk in bytes (0 for legacy folders).
    pub size: u64,
    /// How far the run got, if the emulator recorded it (Podrace 0.5.9 and later).
    pub progress: Option<Progress>,
    /// The Gecko codes that were on, by name.
    pub code_names: Vec<String>,
    /// The attempts in a console recording, oldest first. A file with a copy of one has only that.
    pub attempts: Vec<console_replays::Attempt>,
    /// What playing it unseen has shown (checks.rs).
    pub check: Option<crate::checks::Outcome>,
    /// The run in an emulator recording, or the one that got furthest of several.
    pub run: Option<Run>,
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
    /// The attempt to show and play: the one that got furthest. None when the whole file is to be
    /// played, as most are.
    pub fn attempt(&self) -> Option<&console_replays::Attempt> {
        let several = self.attempts.len() > 1;
        console_replays::furthest(&self.attempts).filter(|a| several || (self.is_copy() && a.start > 0))
    }

    /// The runs that it can be compared with.
    pub fn best_of(&self) -> crate::BestOf {
        if self.meta.console.is_some() {
            return console_replays::BEST_OF;
        }
        crate::BestOf { platform: crate::Platform::Emulator, solo: self.meta.solo, fast_loads: self.meta.fast_loads }
    }

    /// The run it shows.
    pub fn run(&self) -> Option<&Run> {
        console_replays::furthest(&self.attempts).map_or(self.run.as_ref(), |a| Some(&a.run))
    }

    /// Whether the file has a copy of one attempt.
    pub fn is_copy(&self) -> bool {
        self.meta.console.as_ref().is_some_and(|c| c.attempt.is_some())
    }

    /// It has nothing past the first level: a New Game that was given up, or on a console a short recording
    /// without a finished chapter.
    pub fn is_reset(&self) -> bool {
        if self.meta.console.is_some() {
            // One recording can have a whole evening of them, which isn't one to fold away.
            const SHORT: u32 = 5 * 60 * FPS;
            return self.frames < SHORT
                && console_replays::furthest(&self.attempts).is_none_or(console_replays::Attempt::is_reset);
        }
        self.progress
            .is_some_and(|p| p.new_game && p.furthest < FIRST_LEVEL_CLEARED)
    }

    /// Why this recording won't play the way it was played, if it's from before the last change.
    pub fn warning(&self) -> Option<String> {
        if self.meta.link_compat.is_some_and(|c| c >= FIRST_PLAYABLE_COMPAT) {
            return None;
        }
        let from = match self.meta.version.as_str() {
            "" => "an older Podrace".into(),
            version => format!("Podrace {version}"),
        };
        Some(format!(
            "Recorded with {from}, before a change to the game's patches. It stops matching within \
             seconds here, so watch it in that version."
        ))
    }

    pub fn folder(&self) -> &Path {
        if self.path.is_dir() {
            &self.path
        } else {
            self.path.parent().unwrap_or(&self.path)
        }
    }
}

pub struct PlaybackFiles {
    pub pads: PathBuf,
    pub codes: Option<PathBuf>,
    /// The frames that the file lacks from the start of the recording.
    pub skipped: u32,
    /// The part to show, if not all: the first frame, and the last.
    pub part: Option<(u32, u32)>,
    // Keep any extracted files alive until the emulator process has exited.
    _temp: Option<tempfile::TempDir>,
}

impl PlaybackFiles {
    /// `attempt`: only that one, of a console recording.
    pub fn open(path: &Path, attempt: Option<&console_replays::Attempt>) -> io::Result<Self> {
        if let Some(attempt) = attempt.filter(|a| a.alone && a.start > 0) {
            let replay = load(path).ok_or_else(|| io::Error::other("The recording is damaged"))?;
            let temp = tempfile::tempdir()?;
            let pads = temp.path().join("attempt.podrace");
            console_replays::cut(&replay, attempt, &mut File::create(&pads)?)?;
            let skipped = attempt.start;
            return Ok(Self { pads, codes: None, skipped, part: None, _temp: Some(temp) });
        }
        let mut files = Self::open_whole(path)?;
        files.part = attempt.map(|a| (a.start, a.end - 1));
        Ok(files)
    }

    fn open_whole(path: &Path) -> io::Result<Self> {
        if crate::console_replays::journal(path) {
            let run = crate::console_replays::read(path)?;
            let temp = tempfile::tempdir()?;
            let pads = temp.path().join("console.podrace");
            crate::console_replays::convert(&run, &mut File::create(&pads)?)?;
            return Ok(Self { pads, codes: None, skipped: 0, part: None, _temp: Some(temp) });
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
        // The emulator reads PODR v2 directly; only extract Gecko codes if present.
        let codes_text = read_v2_codes(path)?;
        let (codes, temp) = match codes_text {
            Some(text) => {
                let temp = tempfile::tempdir()?;
                let codes_path = temp.path().join(CODES);
                fs::write(&codes_path, text)?;
                (Some(codes_path), Some(temp))
            }
            None => (None, None),
        };
        Ok(Self {
            pads: path.to_path_buf(),
            codes,
            skipped: 0,
            part: None,
            _temp: temp,
        })
    }
}

/// One-time cleanup on upgrading to the v2 single-file `.podrace` format: removes the v1 archives,
/// run folders and `.removed-golds`, and nothing it doesn't know.
pub fn migrate(root: &Path) {
    let marker = root.join(MIGRATION_MARKER);
    if marker.exists() || fs::create_dir_all(root).is_err() {
        return;
    }
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if is_v1(&path) {
                let _ = delete(&path);
            }
        }
    }
    let _ = File::create(marker);
}

/// A v1 replay (a zip, or a folder with the run's pads) or the old list of removed golds.
fn is_v1(path: &Path) -> bool {
    if path.is_dir() {
        return path.join("run.pads").is_file()
            || path.file_name().is_some_and(|name| name == ".removed-golds");
    }
    let mut magic = [0u8; 4];
    path.extension().is_some_and(|e| e == EXTENSION)
        && File::open(path).and_then(|mut file| file.read_exact(&mut magic)).is_ok()
        && magic == *b"PK\x03\x04"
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

fn read_v2_codes(path: &Path) -> io::Result<Option<String>> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < HEADER_SIZE {
        return Ok(None);
    }
    let mut reader = BufReader::with_capacity(BUF_CAPACITY, file);
    let mut header = [0u8; 8];
    reader.read_exact(&mut header)?;
    if !known_version(&header) {
        return Ok(None);
    }
    let mut pos = HEADER_SIZE;
    while pos + CHUNK_HEADER_SIZE <= file_len {
        let mut ch = [0u8; 5];
        reader.read_exact(&mut ch)?;
        let tag = ch[0];
        let len = u32::from_le_bytes([ch[1], ch[2], ch[3], ch[4]]) as u64;
        pos += CHUNK_HEADER_SIZE;
        if len > file_len - pos {
            break;
        }
        if tag == TAG_CODES {
            let mut buf = vec![0u8; len as usize];
            reader.read_exact(&mut buf)?;
            return Ok(String::from_utf8(buf).ok());
        }
        if matches!(tag, TAG_FRAMES | TAG_STATE | TAG_DISC_STATE) {
            // CODES is always written before STATE and FRAMES.
            break;
        }
        pos += len;
        seek_skip(&mut reader, len)?;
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

    /// The run that got furthest. `new_game`: the recording starts at one.
    fn run(self, new_game: bool, clock: &Clock) -> Option<Run> {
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
        let run = runs::from_events(events, false).into_iter().max_by_key(Run::rank)?;
        Some(Run { untimed: clock.is_empty(), ..run })
    }
}

struct LoadedV2 {
    meta: Meta,
    frames: u32,
    length: Option<u32>,
    size: u64,
    progress: Option<Progress>,
    codes: Option<String>,
    attempts: Vec<console_replays::Attempt>,
    run: Option<Run>,
    check: Option<crate::checks::Outcome>,
}

fn load_v2(path: &Path) -> Option<LoadedV2> {
    let file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len < HEADER_SIZE {
        return None;
    }
    let mut reader = BufReader::with_capacity(BUF_CAPACITY, file);
    let mut header = [0u8; 8];
    reader.read_exact(&mut header).ok()?;
    if !known_version(&header) {
        return None;
    }

    let mut pos = HEADER_SIZE;
    let mut meta: Option<Meta> = None;
    let mut codes_text: Option<String> = None;
    let mut footer_frames: Option<u32> = None;
    let mut scanned_frames: u32 = 0;
    let mut progress: Option<Progress> = None;
    let check = crate::checks::load(path);
    let mut splitter = console_replays::Splitter::with(check.as_ref().map(|c| c.table()).unwrap_or_default());
    let mut timeline = Timeline::default();

    while pos + CHUNK_HEADER_SIZE <= file_len {
        let mut ch = [0u8; 5];
        if reader.read_exact(&mut ch).is_err() {
            break;
        }
        let tag = ch[0];
        let len = u32::from_le_bytes([ch[1], ch[2], ch[3], ch[4]]) as u64;
        pos += CHUNK_HEADER_SIZE;
        if len > file_len - pos {
            break;
        }
        match tag {
            TAG_META => {
                let mut buf = vec![0u8; len as usize];
                if reader.read_exact(&mut buf).is_err() {
                    break;
                }
                meta = serde_json::from_slice(&buf).ok();
                // PROGRESS chunks sit between the frame chunks, so keep walking (headers only).
                pos += len;
            }
            TAG_CODES if meta.as_ref().is_none_or(|m| m.codes) => {
                let mut buf = vec![0u8; len as usize];
                if reader.read_exact(&mut buf).is_err() {
                    break;
                }
                codes_text = String::from_utf8(buf).ok();
                pos += len;
            }
            TAG_PROGRESS if len >= 5 => {
                let mut body = [0u8; 5];
                if reader.read_exact(&mut body).is_err() {
                    break;
                }
                progress = Some(Progress {
                    new_game: body[0] & 1 != 0,
                    furthest: i32::from_le_bytes([body[1], body[2], body[3], body[4]]),
                });
                if len > 5 && seek_skip(&mut reader, len - 5).is_err() {
                    break;
                }
                pos += len;
            }
            TAG_FRAMES if len >= 6 => {
                let mut prefix = [0u8; 6];
                if reader.read_exact(&mut prefix).is_err() {
                    break;
                }
                let first = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
                let count = u16::from_le_bytes([prefix[4], prefix[5]]) as u32;
                if first == scanned_frames {
                    scanned_frames = scanned_frames.saturating_add(count);
                }
                if len > 6 && seek_skip(&mut reader, len - 6).is_err() {
                    break;
                }
                pos += len;
            }
            TAG_FOOTER if len == 8 => {
                let mut body = [0u8; 8];
                if reader.read_exact(&mut body).is_err() {
                    break;
                }
                if &body[4..8] == FOOTER_MAGIC {
                    footer_frames = Some(u32::from_le_bytes([body[0], body[1], body[2], body[3]]));
                }
                pos += len;
            }
            console_replays::TAG_CONSOLE if len == 512 => {
                let mut block: console_replays::Block = [0; 512];
                if reader.read_exact(&mut block).is_err() {
                    break;
                }
                splitter.add(&block);
                pos += len;
            }
            TAG_ROOMS | TAG_MARKERS => {
                let mut buf = vec![0u8; len as usize];
                if reader.read_exact(&mut buf).is_err() {
                    break;
                }
                timeline.add(tag, &buf);
                pos += len;
            }
            _ => {
                pos += len;
                if seek_skip(&mut reader, len).is_err() {
                    break;
                }
            }
        }
    }

    let frames = footer_frames.unwrap_or(scanned_frames);
    if frames == 0 {
        return None;
    }
    let meta = meta.unwrap_or_default();
    let codes = if meta.codes { codes_text } else { None };
    let console_time = std::mem::take(&mut splitter.time);
    let mut attempts = splitter.finish();
    if let Some(copy) = meta.console.as_ref().and_then(|c| c.attempt.as_ref()) {
        attempts.retain(|a| a.start == copy.start);
        for attempt in &mut attempts {
            attempt.number = copy.number;
        }
    }
    let new_game = progress.is_some_and(|p| p.new_game);
    if let Some(check) = &check {
        check.add_to(&mut timeline);
    }
    let clock = Clock::from_records(std::mem::take(&mut timeline.clock));
    let length = clock.ms(frames).or(console_time.ms(frames));
    let run = if meta.console.is_some() { None } else { timeline.run(new_game, &clock) };
    Some(LoadedV2 { meta, frames, length, size: file_len, progress, codes, attempts, run, check: check.map(|c| c.outcome()) })
}

pub fn load(path: &Path) -> Option<Replay> {
    if !path.is_file() || path.extension()?.to_str()? != EXTENSION {
        return None;
    }
    if crate::console_replays::journal(path) {
        return crate::console_replays::read(path).ok().map(|run| run.replay());
    }
    let LoadedV2 { meta, frames, length, size, progress, codes, attempts, run, check } = load_v2(path)?;
    let codes = crate::codes::parse(&codes.unwrap_or_default());
    Some(Replay {
        path: path.to_path_buf(),
        meta,
        frames,
        length,
        size,
        progress,
        code_names: codes.into_iter().filter(|c| c.enabled).map(|c| c.name).collect(),
        attempts,
        check,
        run,
        on_card: false,
    })
}

fn parse_markers_chunk(body: &[u8], markers: &mut Vec<Marker>) {
    for rec in body.chunks_exact(12) {
        let frame = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
        let kind_byte = rec[4];
        let flags = rec[5];
        let value = i32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
        let marker = match kind_byte {
            1 => Marker {
                frame,
                kind: MarkerKind::Level,
                level: value,
                label: format_level(value),
            },
            2 if flags & 1 != 0 => Marker {
                frame,
                kind: MarkerKind::Load,
                level: -1,
                label: "Load".into(),
            },
            3 if flags & 1 != 0 => Marker {
                frame,
                kind: MarkerKind::Pause,
                level: -1,
                label: "Paused".into(),
            },
            4 => Marker {
                frame,
                kind: MarkerKind::Desync,
                level: -1,
                label: "Desync".into(),
            },
            _ => continue,
        };
        markers.push(marker);
    }
}

/// Reads optional timeline markers (`TAG_MARKERS`) from a `.podrace` replay without decoding
/// frame chunks. Older replays without marker chunks return an empty list.
pub fn timeline(path: &Path) -> io::Result<Vec<Marker>> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < HEADER_SIZE {
        return Ok(Vec::new());
    }
    let mut reader = BufReader::with_capacity(BUF_CAPACITY, file);
    let mut header = [0u8; 8];
    reader.read_exact(&mut header)?;
    if !known_version(&header) {
        return Ok(Vec::new());
    }
    let mut pos = HEADER_SIZE;
    let mut markers = Vec::new();
    let mut scratch = Vec::new();
    while pos + CHUNK_HEADER_SIZE <= file_len {
        let mut ch = [0u8; 5];
        if reader.read_exact(&mut ch).is_err() {
            break;
        }
        let tag = ch[0];
        let len = u32::from_le_bytes([ch[1], ch[2], ch[3], ch[4]]) as u64;
        pos += CHUNK_HEADER_SIZE;
        if len > file_len - pos {
            break;
        }
        if tag == TAG_MARKERS {
            scratch.resize(len as usize, 0);
            if reader.read_exact(&mut scratch).is_err() {
                break;
            }
            parse_markers_chunk(&scratch, &mut markers);
            pos += len;
        } else {
            pos += len;
            if seek_skip(&mut reader, len).is_err() {
                break;
            }
        }
    }
    markers.sort_by_key(|m| (m.frame, m.kind));
    Ok(markers)
}

/// Reads both timeline markers (`TAG_MARKERS`) and per-room splits (`TAG_ROOMS`, falling back to
/// spans derived from `TAG_MARKERS` on older files) in a single buffered pass.
#[cfg(test)]
pub fn timeline_and_rooms(path: &Path) -> io::Result<(Vec<Marker>, Vec<RoomSplit>)> {
    read_timeline(path).map(|(markers, rooms, _)| (markers, rooms))
}

fn read_timeline(path: &Path) -> io::Result<(Vec<Marker>, Vec<RoomSplit>, Clock)> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < HEADER_SIZE {
        return Ok(Default::default());
    }
    let mut reader = BufReader::with_capacity(BUF_CAPACITY, file);
    let mut header = [0u8; 8];
    reader.read_exact(&mut header)?;
    if !known_version(&header) {
        return Ok(Default::default());
    }
    let mut pos = HEADER_SIZE;
    let mut markers = Vec::new();
    let mut rooms = Vec::new();
    let mut said = Timeline::default();
    let mut console = console_replays::Splitter::default();
    let mut footer_frames: Option<u32> = None;
    let mut scanned_frames = 0u32;
    let mut scratch = Vec::new();
    while pos + CHUNK_HEADER_SIZE <= file_len {
        let mut ch = [0u8; 5];
        if reader.read_exact(&mut ch).is_err() {
            break;
        }
        let tag = ch[0];
        let len = u32::from_le_bytes([ch[1], ch[2], ch[3], ch[4]]) as u64;
        pos += CHUNK_HEADER_SIZE;
        if len > file_len - pos {
            break;
        }
        match tag {
            TAG_MARKERS => {
                scratch.resize(len as usize, 0);
                if reader.read_exact(&mut scratch).is_err() {
                    break;
                }
                parse_markers_chunk(&scratch, &mut markers);
                said.add(tag, &scratch);
                pos += len;
            }
            TAG_ROOMS => {
                scratch.resize(len as usize, 0);
                if reader.read_exact(&mut scratch).is_err() {
                    break;
                }
                rooms.extend(decode_rooms(&scratch));
                pos += len;
            }
            TAG_FRAMES if len >= 6 => {
                let mut prefix = [0u8; 6];
                if reader.read_exact(&mut prefix).is_err() {
                    break;
                }
                let first = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
                let count = u16::from_le_bytes([prefix[4], prefix[5]]) as u32;
                if first == scanned_frames {
                    scanned_frames = scanned_frames.saturating_add(count);
                }
                if len > 6 && seek_skip(&mut reader, len - 6).is_err() {
                    break;
                }
                pos += len;
            }
            console_replays::TAG_CONSOLE if len == 512 => {
                let mut block: console_replays::Block = [0; 512];
                if reader.read_exact(&mut block).is_err() {
                    break;
                }
                console.add(&block);
                pos += len;
            }
            TAG_FOOTER if len == 8 => {
                let mut body = [0u8; 8];
                if reader.read_exact(&mut body).is_err() {
                    break;
                }
                if &body[4..8] == FOOTER_MAGIC {
                    footer_frames = Some(u32::from_le_bytes([body[0], body[1], body[2], body[3]]));
                }
                pos += len;
            }
            _ => {
                pos += len;
                if seek_skip(&mut reader, len).is_err() {
                    break;
                }
            }
        }
    }
    markers.sort_by_key(|m| (m.frame, m.kind));
    if rooms.is_empty() {
        rooms = derive_rooms_from_markers(&markers, footer_frames.unwrap_or(scanned_frames));
    }
    let mut clock = Clock::from_records(said.clock);
    if clock.is_empty() {
        clock = console.time;
    }
    Ok((markers, rooms, clock))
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
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < HEADER_SIZE {
        return Ok(None);
    }
    let mut reader = BufReader::with_capacity(BUF_CAPACITY, HashingReader::new(file));
    let mut header = [0u8; 8];
    reader.read_exact(&mut header)?;
    if !known_version(&header) {
        return Ok(None);
    }

    let mut pos = HEADER_SIZE;
    let mut meta: Option<Meta> = None;
    let mut codes_text: Option<String> = None;
    let mut footer_frames: Option<u32> = None;
    let mut scanned_frames: u32 = 0;
    let mut progress: Option<Progress> = None;
    let mut markers = Vec::new();
    let mut rooms = Vec::new();
    let mut scratch = Vec::new();

    while pos + CHUNK_HEADER_SIZE <= file_len {
        let mut ch = [0u8; 5];
        if reader.read_exact(&mut ch).is_err() {
            break;
        }
        let tag = ch[0];
        let len = u32::from_le_bytes([ch[1], ch[2], ch[3], ch[4]]) as u64;
        pos += CHUNK_HEADER_SIZE;
        if len > file_len - pos {
            break;
        }
        match tag {
            TAG_META => {
                scratch.resize(len as usize, 0);
                if reader.read_exact(&mut scratch).is_err() {
                    break;
                }
                meta = serde_json::from_slice(&scratch).ok();
                pos += len;
            }
            TAG_CODES if meta.as_ref().is_none_or(|m| m.codes) => {
                let mut buf = vec![0u8; len as usize];
                if reader.read_exact(&mut buf).is_err() {
                    break;
                }
                codes_text = String::from_utf8(buf).ok();
                pos += len;
            }
            TAG_PROGRESS if len >= 5 => {
                let mut body = [0u8; 5];
                if reader.read_exact(&mut body).is_err() {
                    break;
                }
                progress = Some(Progress {
                    new_game: body[0] & 1 != 0,
                    furthest: i32::from_le_bytes([body[1], body[2], body[3], body[4]]),
                });
                if len > 5 && skip_buffered(&mut reader, len - 5).is_err() {
                    break;
                }
                pos += len;
            }
            TAG_FRAMES if len >= 6 => {
                let mut prefix = [0u8; 6];
                if reader.read_exact(&mut prefix).is_err() {
                    break;
                }
                let first = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
                let count = u16::from_le_bytes([prefix[4], prefix[5]]) as u32;
                if first == scanned_frames {
                    scanned_frames = scanned_frames.saturating_add(count);
                }
                if len > 6 && skip_buffered(&mut reader, len - 6).is_err() {
                    break;
                }
                pos += len;
            }
            TAG_MARKERS => {
                scratch.resize(len as usize, 0);
                if reader.read_exact(&mut scratch).is_err() {
                    break;
                }
                parse_markers_chunk(&scratch, &mut markers);
                pos += len;
            }
            TAG_ROOMS => {
                scratch.resize(len as usize, 0);
                if reader.read_exact(&mut scratch).is_err() {
                    break;
                }
                rooms.extend(decode_rooms(&scratch));
                pos += len;
            }
            TAG_FOOTER if len == 8 => {
                let mut body = [0u8; 8];
                if reader.read_exact(&mut body).is_err() {
                    break;
                }
                if &body[4..8] == FOOTER_MAGIC {
                    footer_frames = Some(u32::from_le_bytes([body[0], body[1], body[2], body[3]]));
                }
                pos += len;
            }
            _ => {
                pos += len;
                if skip_buffered(&mut reader, len).is_err() {
                    break;
                }
            }
        }
    }

    let frames = footer_frames.unwrap_or(scanned_frames);
    if frames == 0 {
        return Ok(None);
    }
    drain_to_eof(&mut reader)?;
    let sha256 = reader.into_inner().finalize_hex();
    let meta = meta.unwrap_or_default();
    let codes = if meta.codes { codes_text } else { None };
    let codes = crate::codes::parse(&codes.unwrap_or_default());
    if rooms.is_empty() {
        markers.sort_by_key(|m| (m.frame, m.kind));
        rooms = derive_rooms_from_markers(&markers, frames);
    }
    let replay = Replay {
        check: None,
        run: None,
        path: path.to_path_buf(),
        meta,
        frames,
        length: None,
        size: file_len,
        progress,
        code_names: codes.into_iter().filter(|c| c.enabled).map(|c| c.name).collect(),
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
    replays.sort_by_cached_key(|r| std::cmp::Reverse(r.meta.wall_time()));
}

/// Creates a new single-file `.podrace` replay, named for the time (UTC) it started, with its
/// header, metadata and optional Gecko codes already written so the emulator can append frames.
pub fn create(root: &Path, meta: &Meta, codes: Option<&Path>) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    let (y, mo, d, h, mi, s) = civil(meta.started);
    let base = format!("{y:04}-{mo:02}-{d:02}_{h:02}{mi:02}{s:02}");
    let mut path = root.join(format!("{base}.{EXTENSION}"));
    let mut n = 2;
    while path.exists() || path.with_extension("").exists() {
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
    file.sync_all()?;
    Ok(path)
}

/// Cleans up after the recorder exits: drops recordings shorter than one second (e.g. a failed
/// start or closing during shader compilation). Completed recordings are already valid on disk.
pub fn finish(path: &Path) -> io::Result<()> {
    let keep = load(path).is_some_and(|replay| replay.frames >= FPS);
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
    io::copy(&mut File::open(src)?, temp.as_file_mut())?;
    temp.as_file_mut().sync_all()?;
    temp.persist_noclobber(&dest).map_err(|e| e.error)?;
    Ok(dest)
}

/// Saves a copy to share, whole or not at all.
pub fn export(src: &Path, dst: &Path) -> io::Result<()> {
    if matches!((fs::canonicalize(src), fs::canonicalize(dst)), (Ok(a), Ok(b)) if a == b) {
        return Err(io::Error::other("That's the replay itself. Choose another place."));
    }
    let dir = dst.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    io::copy(&mut File::open(src)?, temp.as_file_mut())?;
    temp.as_file_mut().sync_all()?;
    temp.persist(dst).map_err(|e| e.error)?;
    Ok(())
}

pub fn delete(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        let _ = fs::remove_file(crate::checks::path(path));
        fs::remove_file(path)
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Seconds since 1970 as a UTC date and time (Howard Hinnant's civil_from_days).
pub fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        (rem / 60 % 60) as u32,
        (rem % 60) as u32,
    )
}

/// Seconds since 1970 as a clock on the wall here shows them then, for `civil`.
#[cfg(unix)]
pub fn local(secs: u64) -> u64 {
    let Ok(time) = libc::time_t::try_from(secs) else { return secs };
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both outlive the call, and `tm` is only read once the call has filled it in.
    let ahead = unsafe {
        if libc::localtime_r(&time, tm.as_mut_ptr()).is_null() {
            return secs;
        }
        tm.assume_init().tm_gmtoff
    };
    #[allow(clippy::useless_conversion)]
    secs.saturating_add_signed(ahead.into())
}

#[cfg(windows)]
pub fn local(secs: u64) -> u64 {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::Time::SystemTimeToTzSpecificLocalTime};
    let (y, m, d, h, i, s) = civil(secs);
    let utc = SYSTEMTIME {
        wYear: y as u16,
        wMonth: m as u16,
        wDayOfWeek: 0,
        wDay: d as u16,
        wHour: h as u16,
        wMinute: i as u16,
        wSecond: s as u16,
        wMilliseconds: 0,
    };
    let mut here = utc;
    // SAFETY: both outlive the call, and null means this PC's time zone.
    if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut here) } == 0 {
        return secs;
    }
    let day = |t: &SYSTEMTIME| (t.wYear, t.wMonth, t.wDay);
    let minutes = |t: &SYSTEMTIME| i64::from(t.wHour) * 60 + i64::from(t.wMinute);
    let days = day(&here).cmp(&day(&utc)) as i64;
    secs.saturating_add_signed((days * 24 * 60 + minutes(&here) - minutes(&utc)) * 60)
}

/// "5 Dec 2026, 14:03", in this PC's time zone.
pub fn date(secs: u64) -> String {
    wall_date(local(secs))
}

/// The same for a time that's already the wall clock's.
pub fn wall_date(secs: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (y, m, d, h, mi, _) = civil(secs);
    format!("{d} {} {y}, {h:02}:{mi:02}", MONTHS[(m - 1) as usize])
}

/// Frames as "1:02:03" or "2:03".
pub fn duration(frames: u32) -> String {
    let secs = frames / FPS;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Parses "ss", "m:ss" or "h:mm:ss" into frames at 60 fps.
pub fn parse_time(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    let secs: u32 = match parts.as_slice() {
        [s] => s.parse().ok()?,
        [m, s] => {
            let m: u32 = m.parse().ok()?;
            let s: u32 = s.parse().ok()?;
            if s >= 60 {
                return None;
            }
            m.checked_mul(60)?.checked_add(s)?
        }
        [h, m, s] => {
            let h: u32 = h.parse().ok()?;
            let m: u32 = m.parse().ok()?;
            let s: u32 = s.parse().ok()?;
            if m >= 60 || s >= 60 {
                return None;
            }
            h.checked_mul(3600)?
                .checked_add(m.checked_mul(60)?)?
                .checked_add(s)?
        }
        _ => return None,
    };
    secs.checked_mul(FPS)
}

/// File size as "184 KB" or "1.4 MB".
pub fn format_size(bytes: u64) -> String {
    if bytes >= 10 << 30 {
        format!("{} GB", bytes >> 30)
    } else if bytes >= 1 << 30 {
        format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let path = create(root.path(), &meta, Some(&codes)).unwrap();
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
        // Its loads play as slowly as they did then.
        assert!(!loaded[0].meta.quick_loads());
        for (compat, quick) in [(None, false), (Some(QUICK_LOADS_COMPAT - 1), false), (Some(QUICK_LOADS_COMPAT), true)] {
            assert_eq!(Meta { link_compat: compat, ..Meta::default() }.quick_loads(), quick);
        }
        for (compat, old) in [
            (None, Some("1")),
            (Some(FITTED_LOADS_COMPAT - 1), Some("1")),
            (Some(FITTED_LOADS_COMPAT), Some("2")),
            (Some(WII_LOADS_COMPAT - 1), Some("2")),
            (Some(WII_LOADS_COMPAT), None),
        ] {
            assert_eq!(Meta { link_compat: compat, ..Meta::default() }.old_disc_timing(), old);
        }
        assert!(loaded[0].meta.solo && loaded[0].meta.codes && loaded[0].meta.dual_core);

        let files = PlaybackFiles::open(&path, None).unwrap();
        // v2 passes the single .podrace file directly without copying frames.
        assert_eq!(files.pads, path);
        let extracted_codes = files.codes.as_ref().unwrap().clone();
        assert_eq!(fs::read_to_string(&extracted_codes).unwrap(), ini);
        drop(files);
        assert!(!extracted_codes.exists());
    }

    #[test]
    fn crashed_v2_replay_without_footer_or_with_truncated_tail_still_loads() {
        let root = tempfile::tempdir().unwrap();
        let meta = Meta {
            started: 100,
            solo: true,
            ..Meta::default()
        };
        let path = create(root.path(), &meta, None).unwrap();
        append_fake_frames_chunk(&path, 0, 60);
        append_fake_frames_chunk(&path, 60, 60);
        // Simulate a half-written chunk from a crash mid-write.
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[TAG_FRAMES, 0xff, 0x00, 0x00, 0x00, 0x78, 0x00])
            .unwrap();

        let replay = load(&path).unwrap();
        assert_eq!(replay.frames, 120);
        assert_eq!(replay.meta.started, 100);
        assert!(PlaybackFiles::open(&path, None).unwrap().codes.is_none());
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
        let path = create(root.path(), &meta, None).unwrap();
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
        assert!(PlaybackFiles::open(&path, None).unwrap().codes.is_none());

        // Reaching Negotiations' status screen makes it a run; the last PROGRESS chunk counts.
        append_progress(&path, true, FIRST_LEVEL_CLEARED);
        assert!(!load(&path).unwrap().is_reset());
    }

    #[test]
    fn replays_without_a_new_game_are_never_resets() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &Meta { started: 1, ..Default::default() }, None).unwrap();
        append_fake_frames_chunk(&path, 0, 120);
        append_footer(&path, 120);
        assert!(!load(&path).unwrap().is_reset());
        append_progress(&path, false, 0);
        assert!(!load(&path).unwrap().is_reset());
    }

    #[test]
    fn reads_optional_marker_chunks_and_skips_them_when_missing() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &Meta { started: 1, ..Default::default() }, None).unwrap();
        append_fake_frames_chunk(&path, 0, 120);
        append_footer(&path, 120);
        assert!(timeline(&path).unwrap().is_empty());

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

        let markers = timeline(&path).unwrap();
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
        let path = create(root.path(), &Meta { started: 1, ..Default::default() }, None).unwrap();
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
        let run = load(&path).unwrap().run.unwrap();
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
        let run = replay.run.unwrap();
        assert!(!run.untimed);
        assert_eq!(run.segments()[0].split, 8_670 + frames_ms(180, true) - frames_ms(10, true));
        assert_eq!(replay.length, Some(8_670 + frames_ms(280, true)));
        let (rooms, clock) = timed_rooms(&path).unwrap();
        assert_eq!(clock.between(rooms[1].start_frame, rooms[1].end_frame), 8_670 - frames_ms(40, true));
    }

    #[test]
    fn finish_deletes_short_recordings() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &Meta { started: 1, ..Default::default() }, None).unwrap();
        append_fake_frames_chunk(&path, 0, 30);
        append_footer(&path, 30);
        finish(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn migrate_wipes_legacy_replays_and_golds_but_keeps_v2_files() {
        let root = tempfile::tempdir().unwrap();

        // Legacy folder, legacy v1 ZIP, and old .removed-golds cache.
        let folder = root.path().join("2026-12-05_120000");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("run.pads"), "0 0 0 0 0 0\n").unwrap();

        let legacy_zip = root.path().join("2026-12-05_130000.podrace");
        fs::write(&legacy_zip, b"PK\x03\x04legacy-zip-bytes").unwrap();

        let removed_golds = root.path().join(".removed-golds");
        fs::create_dir_all(&removed_golds).unwrap();
        fs::write(removed_golds.join("deadbeef"), b"").unwrap();

        // A valid v2 replay already present must be preserved.
        let v2 = create(
            root.path(),
            &Meta {
                started: 1_796_606_400,
                solo: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        append_fake_frames_chunk(&v2, 0, 120);
        append_footer(&v2, 120);

        // Things the player put there themselves.
        let friend = root.path().join("from a friend");
        fs::create_dir_all(&friend).unwrap();
        fs::write(friend.join("run.podrace"), MAGIC).unwrap();
        let zip = root.path().join("runs.zip");
        fs::write(&zip, b"PK\x03\x04").unwrap();

        migrate(root.path());

        assert!(friend.is_dir() && zip.is_file());

        assert!(!folder.exists());
        assert!(!legacy_zip.exists());
        assert!(!removed_golds.exists());
        assert!(v2.is_file());
        assert!(root.path().join(MIGRATION_MARKER).is_file());

        let listed = list(root.path());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].path, v2);

        // A new install is marked at once, so it never runs the cleanup later.
        let fresh = root.path().join("fresh");
        migrate(&fresh);
        assert!(fresh.join(MIGRATION_MARKER).is_file());
    }

    #[test]
    fn single_pass_timeline_and_rooms_matches_separate_calls_including_fallback() {
        let root = tempfile::tempdir().unwrap();
        // 1. Replay with TAG_MARKERS and NO TAG_ROOMS (and NO footer: truncated fallback).
        let fallback_path = create(root.path(), &Meta { started: 10, solo: true, ..Default::default() }, None).unwrap();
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
        assert_eq!(m1, timeline(&fallback_path).unwrap());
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
        )
        .unwrap();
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
        assert_eq!(m2, timeline(&tagged_path).unwrap());
        assert_eq!(r2, rooms(&tagged_path).unwrap());
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0].name, "Negotiations");
    }
}
