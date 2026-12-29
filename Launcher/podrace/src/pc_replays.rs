// SPDX-License-Identifier: GPL-2.0-or-later
//! Saved PC replays, solo and co-op, stored as single self-contained `.podrace-pc` files under
//! `<data>/Replays/PC`.
//!
//! `docs/pc-replay-format.md` is the format's specification, and `Launcher/pc/replay-format.h` the
//! game's side of it. This file writes the header, META, SAVES and MODS before the game
//! starts, `podrace-pc.dll` appends the rest while it runs, and either can read the whole file. The magic
//! differs from GameCube's `PODR` (`replays.rs`), so neither kind can be opened as the other.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::mods::{self, Used};
use crate::runs::{self, Point, Run, What};
use crate::console_replays::{self, Attempt};
use crate::replays::{RoomKind, RoomSplit};
use crate::{chapters, pc, pc_saves, replays};

pub const EXTENSION: &str = "podrace-pc";
pub const FPS: u32 = replays::FPS;

pub const MAGIC: &[u8; 4] = b"PODP";
const GAMECUBE_MAGIC: &[u8; 4] = b"PODR";
/// What this Podrace records: every chunk ends in a checksum, and the game's own state is in the
/// file. Versions 1 to 3 still play. Rises only when the framing changes, never for a new chunk.
pub const FORMAT_VERSION: u16 = 4;
/// Version 2 of a run whose games desynced. From version 4 the DESYNC chunks alone say so.
const FORMAT_DESYNCED: u16 = 3;
const FORMAT_CHECKSUMS: u16 = 4;
const HEADER_SIZE: u64 = 8;
const CHUNK_HEADER_SIZE: u64 = 5;
const CHECKSUM_SIZE: u64 = 4;
const FOOTER_MAGIC: &[u8; 4] = b"ENDP";

pub const TAG_META: u8 = 0x01;
pub const TAG_SAVES: u8 = 0x02;
pub const TAG_FRAMES: u8 = 0x03;
pub const TAG_FOOTER: u8 = 0x04;
pub const TAG_DESYNC: u8 = 0x05;
pub const TAG_SUMMARY: u8 = 0x08;
pub const TAG_EVENT: u8 = 0x09;
pub const TAG_MODS: u8 = 0x0a;
pub const TAG_ROOMS: u8 = 0x0b;
pub const TAG_END_SAVES: u8 = 0x0c;
const TAG_PROGRESS: u8 = 0x0e;
const TAG_BEGAN: u8 = 0x0f;
const DESYNC_FOUND: u32 = 1;
const DESYNC_REPAIRED: u32 = 2;
const DESYNC_GAVE_UP: u32 = 3;
const EVENT_LOAD: u32 = 1;
const EVENT_MOVIE: u32 = 6;
const EVENT_MOVIE_ENDED: u32 = 7;
const SUMMARY_BYTES: usize = 80;

/// The first `LINK_COMPAT` whose PC replays play the same in this version. Raising `LINK_COMPAT`
/// for a GameCube-only change does not invalidate PC recordings; raise this only when PC
/// simulation changes.
pub const FIRST_PLAYABLE_COMPAT: u32 = 94;

fn readable(format_version: u16) -> bool {
    (1..=FORMAT_VERSION).contains(&format_version)
}

fn yes() -> bool {
    true
}

/// Metadata stored inside a PC replay file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PcMeta {
    /// Game identifier (`podrace_proto::PC_JP_1_0`).
    pub game: String,
    /// Podrace launcher version when recorded.
    pub version: String,
    /// The commit that build came from. Empty for a build made by hand.
    pub commit: String,
    /// `podrace_proto::LINK_COMPAT` when recorded.
    pub link_compat: Option<u32>,
    /// When the run started, in seconds since 1970 (UTC).
    pub started: u64,
    pub room: String,
    /// This player's seat (0 = host / P1, 1 = guest / P2).
    pub seat: u8,
    pub me: String,
    pub partner: String,
    pub solo: bool,
    /// The settings that change what the game does, the same for both players in a room. The game's
    /// own options are in SAVES, and mods in MODS. `baby_menu` is that mod, for a Podrace from before
    /// there was a list of them.
    pub baby_menu: bool,
    #[serde(default = "yes")]
    pub all_effects: bool,
    /// Requested input delay (0 = adaptive, 1..=6 = fixed).
    pub delay: u8,
    /// SHA-256 of the executable that recorded this run.
    pub exe_sha256: String,
    /// Restarting the game (Ctrl+Shift+R) makes a new recording. This is when the first of them started, so they
    /// can be shown as one, or 0 in those from before 0.9.2.
    pub session: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Compatibility {
    Compatible,
    DifferentVersion {
        recorded_version: String,
        recorded_compat: Option<u32>,
        current_compat: u32,
    },
    UnsupportedGame(String),
    UnsupportedFormat(u16),
}

impl Compatibility {
    pub fn is_compatible(&self) -> bool {
        matches!(self, Self::Compatible)
    }

    pub fn message(&self) -> Option<String> {
        match self {
            Self::Compatible => None,
            Self::UnsupportedFormat(v) => Some(format!(
                "Made by a newer Podrace PC replay format (v{v}). Update Podrace to watch it."
            )),
            Self::UnsupportedGame(game) => Some(format!(
                "Made for a different PC game build ({game}) than Japanese 1.0."
            )),
            Self::DifferentVersion {
                recorded_version,
                recorded_compat: Some(old),
                current_compat,
            } => {
                let ver = if recorded_version.is_empty() {
                    "another version".to_string()
                } else {
                    format!("Podrace {recorded_version}")
                };
                if *old < *current_compat {
                    Some(format!(
                        "Made by an older version ({ver}, link {old}; this Podrace is link \
                         {current_compat}). Playback may differ. To play it \
                         exactly, use the Podrace that made it, from the releases page."
                    ))
                } else {
                    Some(format!(
                        "Made by a newer version ({ver}, link {old}; this Podrace is link \
                         {current_compat}). Update Podrace for accurate playback."
                    ))
                }
            }
            Self::DifferentVersion {
                recorded_version,
                recorded_compat: None,
                current_compat,
            } => {
                let ver = if recorded_version.is_empty() {
                    "an unknown version".to_string()
                } else {
                    format!("Podrace {recorded_version}")
                };
                Some(format!(
                    "Made by {ver} without compatibility info (this Podrace is link \
                     {current_compat}). Playback may differ. To play it \
                         exactly, use the Podrace that made it, from the releases page."
                ))
            }
        }
    }
}

/// One file of a run that the game was restarted in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub path: PathBuf,
    pub frames: u32,
}

/// What puts recordings together, and shows the run that they have between them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Seen {
    events: Vec<(Point, What)>,
    /// How long it is by its clock, and milliseconds since 1970 when that began, if the recording says.
    length: u32,
    began: Option<u64>,
    /// It loads a save, and starts no New Game before that.
    continues: bool,
    /// A run ends in it.
    ended: bool,
    start_saves: BTreeMap<String, String>,
    end_saves: BTreeMap<String, String>,
}

/// A recording, or several that the game was restarted between (`together`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PcReplay {
    /// The first one's.
    pub path: PathBuf,
    pub meta: PcMeta,
    /// Every mod either player had on.
    pub mods: Vec<Used>,
    pub frames: u32,
    pub hashes: u32,
    pub size: u64,
    pub format_version: u16,
    /// True when the file has no clean footer (e.g. the game crashed or was killed), yet still
    /// contains readable frames.
    pub truncated: bool,
    /// The games stopped matching during play.
    pub desynced: bool,
    /// Desyncs that Podrace repaired during play. See `desync_label`.
    pub repairs: u32,
    /// The run in it, or the one that got furthest of several.
    pub run: Option<Run>,
    /// This PC probably recorded it, going by its size. `recorded_here` makes sure.
    pub own: bool,
    pub seen: Seen,
    /// Its files, in order. Empty while it's only one.
    #[serde(skip)]
    pub parts: Vec<Part>,
    /// Each New Game and all that belongs to it, if there are several.
    #[serde(skip)]
    pub attempts: Vec<Attempt>,
}

/// The commit this Podrace was built from, where the build knows it.
pub fn commit() -> String {
    option_env!("GITHUB_SHA").unwrap_or_default().to_string()
}

impl PcReplay {
    /// What to call a run whose games stopped matching. None for a clean one.
    pub fn desync_label(&self) -> Option<String> {
        if !self.desynced {
            return None;
        }
        Some(match self.repairs {
            0 => "Desynced".into(),
            1 => "Desynced, repaired once".into(),
            n => format!("Desynced, repaired {n} times"),
        })
    }

    /// The runs that it can be compared with.
    pub fn best_of(&self) -> crate::BestOf {
        crate::BestOf { platform: crate::Platform::Pc, solo: self.meta.solo, fast_loads: false }
    }

    pub fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    /// Its files, in the order they were recorded.
    pub fn paths(&self) -> Vec<PathBuf> {
        if self.parts.is_empty() {
            return vec![self.path.clone()];
        }
        self.parts.iter().map(|part| part.path.clone()).collect()
    }

    /// Those of its files that have frames of this attempt.
    pub fn paths_of(&self, attempt: &Attempt) -> Vec<PathBuf> {
        let mut at = 0;
        let mut found = Vec::new();
        for part in &self.parts {
            if at < attempt.end && at + part.frames > attempt.start {
                found.push(part.path.clone());
            }
            at += part.frames;
        }
        if found.is_empty() { vec![self.path.clone()] } else { found }
    }

    /// The attempt that got furthest.
    pub fn attempt(&self) -> Option<&Attempt> {
        console_replays::furthest(&self.attempts)
    }

    pub fn compatibility(&self) -> Compatibility {
        if !readable(self.format_version) {
            return Compatibility::UnsupportedFormat(self.format_version);
        }
        if !self.meta.game.is_empty() && self.meta.game != podrace_proto::PC_JP_1_0 {
            return Compatibility::UnsupportedGame(self.meta.game.clone());
        }
        if !self.meta.exe_sha256.is_empty()
            && !self.meta.exe_sha256.eq_ignore_ascii_case(pc::JP_SHA256)
        {
            return Compatibility::UnsupportedGame(self.meta.exe_sha256.clone());
        }
        if !self.meta.link_compat.is_some_and(|c| {
            (FIRST_PLAYABLE_COMPAT..=podrace_proto::LINK_COMPAT).contains(&c)
        }) {
            return Compatibility::DifferentVersion {
                recorded_version: self.meta.version.clone(),
                recorded_compat: self.meta.link_compat,
                current_compat: podrace_proto::LINK_COMPAT,
            };
        }
        Compatibility::Compatible
    }

    pub fn can_play(&self) -> bool {
        readable(self.format_version)
            && self.frames > 0
            && !matches!(self.compatibility(), Compatibility::UnsupportedGame(_))
    }
}

#[derive(Debug)]
pub enum OpenError {
    Io(io::Error),
    GameCubeReplay,
    InvalidFormat,
    UnsupportedFormat(u16),
    InvalidSaves,
    NoFrames,
}

impl std::error::Error for OpenError {}

impl From<io::Error> for OpenError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::GameCubeReplay => {
                write!(f, "That's a GameCube replay (.podrace), not a PC replay.")
            }
            Self::InvalidFormat => write!(f, "That isn't a valid Podrace PC replay file."),
            Self::UnsupportedFormat(v) => write!(
                f,
                "This PC replay uses format v{v}, which this version of Podrace can't open. \
                 Update Podrace to watch it."
            ),
            Self::InvalidSaves => {
                write!(
                    f,
                    "The starting saves inside this replay are damaged or invalid."
                )
            }
            Self::NoFrames => write!(f, "This replay has no recorded frames."),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PcPlaybackData {
    pub meta: PcMeta,
    pub mods: Vec<Used>,
    pub saves: pc_saves::Saves,
}

pub fn root(data: &Path) -> PathBuf {
    replays::root(data).join("PC")
}

/// Writes chunks in the current format, each with a checksum of it and everything before it.
pub(crate) struct Writer {
    file: File,
    sum: crc32fast::Hasher,
}

impl Writer {
    pub(crate) fn new(mut file: File) -> io::Result<Self> {
        let mut header = [0u8; HEADER_SIZE as usize];
        header[0..4].copy_from_slice(MAGIC);
        header[4..6].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        file.write_all(&header)?;
        let mut sum = crc32fast::Hasher::new();
        sum.update(&header);
        Ok(Self { file, sum })
    }

    pub(crate) fn chunk(&mut self, tag: u8, payload: &[u8]) -> io::Result<()> {
        let len = u32::try_from(payload.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "replay chunk too large"))?;
        let mut header = [0u8; CHUNK_HEADER_SIZE as usize];
        header[0] = tag;
        header[1..5].copy_from_slice(&len.to_le_bytes());
        self.sum.update(&header);
        self.sum.update(payload);
        let sum = self.sum.clone().finalize();
        self.file.write_all(&header)?;
        self.file.write_all(payload)?;
        self.file.write_all(&sum.to_le_bytes())?;
        self.sum = crc32fast::Hasher::new_with_initial(sum);
        Ok(())
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[derive(Serialize, Deserialize)]
struct ModList {
    mods: Vec<Used>,
}

/// Everything in a file up to its footer, or to where it was cut short or damaged.
#[derive(Default)]
struct Contents {
    meta: Option<PcMeta>,
    /// None in a file from before replays listed them.
    mods: Option<Vec<Used>>,
    /// None when the file has none, an error when they can't be used.
    saves: Option<Result<pc_saves::Saves, OpenError>>,
    frames: u32,
    hashes: u32,
    desynced: bool,
    repairs: u32,
    rooms: Vec<replays::RoomSplit>,
    /// The rooms are only from the levels.
    derived: bool,
    markers: Vec<replays::Marker>,
    menus: Menus,
    /// The frame that the Nvidia movie started at, and the one after it.
    movie: Option<(u32, Option<u32>)>,
    /// The save table and Free Play. Empty in a file from before 0.9.0.
    table: Vec<(u32, What)>,
    clock: Clock,
    /// Milliseconds since 1970 as the clock began. None in a file from before 0.9.0.
    began: Option<u64>,
    /// SHA-256 of each save file, as the run began and as it closed.
    start_saves: BTreeMap<String, String>,
    end_saves: BTreeMap<String, String>,
    /// The file has its footer, so it holds the whole run.
    complete: bool,
}

struct Reader {
    file: BufReader<File>,
    version: u16,
    len: u64,
    /// Bytes not read yet.
    left: u64,
    sum: u32,
}

impl Reader {
    fn open(path: &Path) -> Result<Self, OpenError> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        if len < HEADER_SIZE {
            return Err(OpenError::InvalidFormat);
        }
        let mut file = BufReader::with_capacity(64 << 10, file);
        let mut header = [0u8; HEADER_SIZE as usize];
        file.read_exact(&mut header)?;
        if &header[0..4] == GAMECUBE_MAGIC {
            return Err(OpenError::GameCubeReplay);
        }
        if &header[0..4] != MAGIC {
            return Err(OpenError::InvalidFormat);
        }
        Ok(Self {
            file,
            version: u16::from_le_bytes([header[4], header[5]]),
            len,
            left: len - HEADER_SIZE,
            sum: crc32fast::hash(&header),
        })
    }

    /// Reads the next chunk header without allocating or reading the payload.
    /// Returns `(tag, payload_len, checksum_len)` or `None` at EOF or truncation.
    fn next_header(&mut self) -> io::Result<Option<(u8, u64, u64)>> {
        if self.left < CHUNK_HEADER_SIZE {
            return Ok(None);
        }
        let mut header = [0u8; CHUNK_HEADER_SIZE as usize];
        self.file.read_exact(&mut header)?;
        self.left -= CHUNK_HEADER_SIZE;
        let tag = header[0];
        let len = u64::from(word(&header, 1));
        let sum_size = if self.version >= FORMAT_CHECKSUMS { CHECKSUM_SIZE } else { 0 };
        if len + sum_size > self.left {
            return Ok(None);
        }
        self.left -= len + sum_size;
        Ok(Some((tag, len, sum_size)))
    }

    /// Reads the next chunk in full while verifying its running CRC-32 checksum.
    fn next_checked(&mut self, payload: &mut Vec<u8>) -> io::Result<Option<u8>> {
        if self.left < CHUNK_HEADER_SIZE {
            return Ok(None);
        }
        let mut header = [0u8; CHUNK_HEADER_SIZE as usize];
        self.file.read_exact(&mut header)?;
        self.left -= CHUNK_HEADER_SIZE;
        let tag = header[0];
        let len = u64::from(word(&header, 1));
        let sum_size = if self.version >= FORMAT_CHECKSUMS { CHECKSUM_SIZE } else { 0 };
        if len + sum_size > self.left {
            return Ok(None);
        }
        self.left -= len + sum_size;
        payload.resize(len as usize, 0);
        self.file.read_exact(payload)?;
        if sum_size != 0 {
            let mut stored = [0u8; CHECKSUM_SIZE as usize];
            self.file.read_exact(&mut stored)?;
            let mut sum = crc32fast::Hasher::new_with_initial(self.sum);
            sum.update(&header);
            sum.update(payload);
            self.sum = sum.finalize();
            if self.sum != u32::from_le_bytes(stored) {
                return Ok(None);
            }
        }
        Ok(Some(tag))
    }

    /// Reads the file through, up to its end or the first damage.
    fn contents(&mut self) -> io::Result<Contents> {
        let mut found = Contents { desynced: self.version == FORMAT_DESYNCED, ..Default::default() };
        let (mut last_level, mut last_paused) = (None, false);
        let mut payload = Vec::new();
        while let Some(tag) = self.next_checked(&mut payload)? {
            let len = payload.len();
            match tag {
                TAG_META => found.meta = serde_json::from_slice(&payload).ok(),
                TAG_MODS => {
                    // One that can't be read must not look like a run without mods.
                    found.mods = Some(serde_json::from_slice::<ModList>(&payload).map_or_else(
                        |_| vec![Used { name: "unknown".into(), changes_game: true, ..Used::default() }],
                        |list| list.mods,
                    ));
                }
                TAG_SAVES => {
                    let saves = decode_saves(&payload);
                    found.start_saves = saves.as_ref().map(hash_saves).unwrap_or_default();
                    found.saves = Some(saves.ok_or(OpenError::InvalidSaves));
                }
                TAG_FRAMES => {
                    if len < 8 {
                        break;
                    }
                    let frames = usize::from(u16::from_le_bytes([payload[4], payload[5]]));
                    let hashes = usize::from(u16::from_le_bytes([payload[6], payload[7]]));
                    if len != 8 + frames * 4 + hashes * 8
                        || u64::from(word(&payload, 0)) != u64::from(found.frames) + 1
                    {
                        break;
                    }
                    found.frames = found.frames.saturating_add(frames as u32);
                    found.hashes = found.hashes.saturating_add(hashes as u32);
                }
                TAG_DESYNC if len >= 4 => {
                    parse_desync_marker(&payload, &mut found.markers);
                    found.desynced = true;
                    found.repairs += u32::from(word(&payload, 0) == DESYNC_REPAIRED);
                }
                TAG_ROOMS => found.rooms.extend(replays::decode_rooms(&payload)),
                TAG_SUMMARY => {
                    parse_summary_markers(&payload, &mut last_level, &mut last_paused, &mut found.markers);
                    found.menus.summary(&payload);
                    found.clock.summary(&payload);
                }
                TAG_EVENT => {
                    parse_event_marker(&payload, &mut found.markers);
                    if payload.len() >= 12 {
                        match (word(&payload, 0), &mut found.movie) {
                            (EVENT_MOVIE, movie) => *movie = Some((word(&payload, 4), None)),
                            (EVENT_MOVIE_ENDED, Some((_, end))) => *end = Some(word(&payload, 4)),
                            _ => {}
                        }
                    }
                    found.clock.event(&payload);
                }
                TAG_PROGRESS => found.table.extend(payload.chunks_exact(8).filter_map(read_progress)),
                TAG_BEGAN if len >= 8 => {
                    found.began = Some(u64::from(word(&payload, 0)) | u64::from(word(&payload, 4)) << 32);
                }
                TAG_END_SAVES => {
                    if let Ok(parsed) = serde_json::from_slice::<EndSavesChunk>(&payload) {
                        found.end_saves = parsed.slots;
                    }
                }
                TAG_FOOTER => {
                    found.complete = len == 12
                        && &payload[8..12] == FOOTER_MAGIC
                        && word(&payload, 0) == found.frames;
                    break;
                }
                _ => {}
            }
        }
        if found.began.is_none() {
            found.menus.fix_loads(&mut found.rooms);
        }
        found.markers.sort_by_key(|m| (m.frame, m.kind));
        if found.rooms.is_empty() {
            let levels: Vec<_> = found.markers.iter().filter(|m| m.kind == replays::MarkerKind::Level).cloned().collect();
            found.rooms = replays::derive_rooms_from_markers(&levels, found.frames);
            found.derived = true;
        }
        Ok(found)
    }
}

/// When the title screen came back to its first menu. Before 0.9.0 the recorder took loading a save for a New
/// Game, but there the game goes back to that menu by itself, right before it leaves the title screen.
#[derive(Default)]
struct Menus {
    last: u32,
    back: HashSet<u32>,
}

impl Menus {
    fn summary(&mut self, payload: &[u8]) {
        for entry in payload.chunks_exact(SUMMARY_BYTES) {
            let menu = word(entry, 16);
            if menu == 1 && self.last > 1 {
                self.back.insert(word(entry, 0));
            }
            self.last = menu;
        }
    }

    fn fix_loads(&self, rooms: &mut [replays::RoomSplit]) {
        for room in rooms.iter_mut().filter(|r| r.kind == replays::RoomKind::NewGame) {
            if (0..3).any(|before| self.back.contains(&room.start_frame.saturating_sub(before))) {
                room.kind = replays::RoomKind::Continue;
                room.name = "Continue".into();
            }
        }
    }
}

/// An entry of PROGRESS: the save table, Free Play or the wipe to a level.
fn read_progress(entry: &[u8]) -> Option<(u32, What)> {
    let value = u16::from_le_bytes([entry[6], entry[7]]);
    let what = match entry[4] {
        1 => What::Table(entry[5], value),
        2 => What::FreePlay(value != 0),
        3 if value < 123 => What::Shown(i32::from(value)),
        _ => return None,
    };
    Some((word(entry, 0), what))
}

/// When each frame was, in milliseconds since the recording began. Frames don't count while the PC game
/// loads, but runs are timed in real time.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    /// Frames whose time the recording has, and the times themselves.
    frames: Vec<(u32, u32)>,
    /// Times from after a frame and before the next one, such as when a load ended.
    after: Vec<(u32, u32)>,
}

impl Clock {
    fn summary(&mut self, payload: &[u8]) {
        self.frames.extend(payload.chunks_exact(SUMMARY_BYTES).map(|entry| (word(entry, 0), word(entry, 4))));
    }

    fn event(&mut self, payload: &[u8]) {
        if payload.len() >= 12 {
            self.after.push((word(payload, 4), word(payload, 8)));
        }
    }

    /// Exact where the recording has the time, which it does twice a second and wherever the level or a menu
    /// changes. In between, the game ran at its own speed from the last time before.
    pub fn ms(&self, frame: u32) -> u32 {
        if self.frames.is_empty() {
            // From before they had times.
            return replays::frames_ms(frame, false);
        }
        let next = self.frames.partition_point(|&(f, _)| f < frame);
        let after = self.after.partition_point(|&(f, _)| f < frame);
        self.ms_at(frame, next, after)
    }

    fn ms_at(&self, frame: u32, next: usize, after: usize) -> u32 {
        let known = self.frames.get(next);
        if let Some(&(f, ms)) = known.filter(|(f, _)| *f == frame) {
            debug_assert_eq!(f, frame);
            return ms;
        }
        let after = self.after[..after].last();
        let before = next.checked_sub(1).map(|i| self.frames[i]);
        let guess = [before, after.copied()]
            .into_iter()
            .flatten()
            .map(|(f, ms)| ms.saturating_add(replays::frames_ms(frame - f, false)))
            .max()
            .unwrap_or_else(|| replays::frames_ms(frame, false));
        known.map_or(guess, |&(_, ms)| guess.min(ms))
    }

    /// Walk the clock once when building the playback timeline.
    fn times(&self, frames: u32) -> impl Iterator<Item = u32> + '_ {
        let ordered = self.frames.is_sorted_by_key(|&(f, _)| f) && self.after.is_sorted_by_key(|&(f, _)| f);
        let (mut next, mut after) = (0, 0);
        (1..=frames).map(move |frame| {
            if !ordered || self.frames.is_empty() {
                return self.ms(frame);
            }
            while self.frames.get(next).is_some_and(|&(f, _)| f < frame) {
                next += 1;
            }
            while self.after.get(after).is_some_and(|&(f, _)| f < frame) {
                after += 1;
            }
            self.ms_at(frame, next, after)
        })
    }
}

#[cfg(test)]
#[test]
fn playback_clock_matches_random_access_at_every_frame() {
    let clock = Clock {
        frames: vec![(0, 20), (20, 400), (21, 405), (21, 410), (50, 1200)],
        after: vec![(0, 50), (15, 350), (15, 360), (21, 490), (55, u32::MAX)],
    };
    for clock in [Clock { frames: vec![], after: clock.after.clone() }, clock] {
        assert!(clock.times(60).eq((1..=60).map(|frame| clock.ms(frame))));
    }
}

impl Contents {
    fn mods(&mut self) -> Vec<Used> {
        self.mods.take().unwrap_or_else(|| match &self.meta {
            Some(meta) if meta.baby_menu => vec![Used::old_baby_menu(meta.solo)],
            _ => Vec::new(),
        })
    }
}

fn encode_saves(saves: &pc_saves::Saves) -> io::Result<Vec<u8>> {
    let count = u16::try_from(saves.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many save files"))?;
    let mut out = Vec::new();
    out.extend_from_slice(&count.to_le_bytes());
    for (name, bytes) in saves {
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "save name too long"))?;
        let data_len = u32::try_from(bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "save file too large"))?;
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(bytes);
    }
    Ok(out)
}

fn decode_saves(mut data: &[u8]) -> Option<pc_saves::Saves> {
    if data.len() < 2 {
        return None;
    }
    let count = u16::from_le_bytes([data[0], data[1]]) as usize;
    data = &data[2..];
    let mut saves = pc_saves::Saves::new();
    for _ in 0..count {
        if data.len() < 2 {
            return None;
        }
        let name_len = u16::from_le_bytes([data[0], data[1]]) as usize;
        data = &data[2..];
        if data.len() < name_len + 4 {
            return None;
        }
        let name = std::str::from_utf8(&data[..name_len]).ok()?.to_string();
        data = &data[name_len..];
        let data_len = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
        data = &data[4..];
        if data.len() < data_len {
            return None;
        }
        let bytes = data[..data_len].to_vec();
        data = &data[data_len..];
        saves.insert(name, bytes);
    }
    if !data.is_empty() || !pc_saves::valid(&saves) {
        return None;
    }
    Some(saves)
}

/// Creates a new single-file `.podrace-pc` replay with its header, metadata, starting saves and mods
/// already synced on disk so `podrace-pc.dll` can append frames asynchronously.
pub fn create(
    root: &Path,
    meta: &PcMeta,
    mods: &[Used],
    saves: &pc_saves::Saves,
) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    let (y, mo, d, h, mi, s) = replays::civil(meta.started);
    let base = format!("{y:04}-{mo:02}-{d:02}_{h:02}{mi:02}{s:02}");
    let mut path = root.join(format!("{base}.{EXTENSION}"));
    let mut n = 2;
    while path.exists() {
        path = root.join(format!("{base}-{n}.{EXTENSION}"));
        n += 1;
    }
    let mut writer = Writer::new(File::create(&path)?)?;
    let meta = PcMeta {
        baby_menu: mods.iter().any(|m| m.id == mods::BABY_MENU),
        ..meta.clone()
    };
    writer.chunk(TAG_META, &serde_json::to_vec(&meta)?)?;
    writer.chunk(TAG_SAVES, &encode_saves(saves)?)?;
    writer.chunk(TAG_MODS, &serde_json::to_vec(&ModList { mods: mods.to_vec() })?)?;
    writer.file.sync_all()?;
    Ok(path)
}

/// The recordings this PC made: a SHA-256 and a size on each line. It is kept outside the replays, so
/// a file can't claim to be one. Playback may load the game states saved in these without asking.
fn recorded_list(data: &Path) -> PathBuf {
    data.join("pc-recorded.txt")
}

fn recorded(data: &Path) -> Vec<(String, u64)> {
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
fn noted_saves(data: &Path, path: &Path, end_saves: &mut BTreeMap<String, String>) {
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

/// Drop clean immediate closes. Preserve every readable frame after a crash.
pub fn finish(path: &Path) -> io::Result<Option<PcReplay>> {
    // A sharing violation or read error says nothing about the length of a run.
    match load_checked(path) {
        Ok(replay) if replay.frames >= FPS || replay.truncated => Ok(Some(replay)),
        Ok(_) | Err(OpenError::NoFrames) => fs::remove_file(path).map(|()| None),
        Err(OpenError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(OpenError::Io(e)) => Err(e),
        Err(e) => Err(io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
    }
}

pub struct Finalized {
    pub frames: u32,
    pub truncated: bool,
    pub saves_error: Option<io::Error>,
}

/// Validates a stopped recording, notes who made it, and recovers its final saves if needed.
pub(crate) fn finalize(
    data: &Path,
    path: &Path,
    saves: Option<io::Result<pc_saves::Saves>>,
) -> io::Result<Option<Finalized>> {
    let Some(replay) = finish(path)? else { return Ok(None) };
    remember(data, path)?;
    let saves_error = if replay.truncated {
        saves.and_then(|result| result.and_then(|saves| remember_saves(data, path, &saves)).err())
    } else {
        None
    };
    Ok(Some(Finalized { frames: replay.frames, truncated: replay.truncated, saves_error }))
}

pub fn delete(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// What a file says happened, by its clock.
fn events(found: &Contents) -> Vec<(Point, What)> {
    let ms = |frame| found.clock.ms(frame);
    let levels = found.markers.iter().filter(|m| m.kind == replays::MarkerKind::Level).map(|m| (m.frame, m.level));
    let rooms = if found.derived { &[] } else { &found.rooms[..] };
    let mut events = runs::timeline_events(levels, rooms, ms);
    events.extend(found.table.iter().map(|&(frame, what)| (Point { frame, ms: ms(frame) }, what)));
    events
}

/// The attempts at a run in all of these events, where the game started at each of `boots`.
fn attempts(events: &[(Point, What)], boots: &[u32], frames: u32) -> Vec<Attempt> {
    let mut found = Vec::<Attempt>::new();
    for run in runs::from_events(events.to_vec(), false) {
        let chosen = run.start.map_or(0, |at| at.frame);
        // After a restart it begins there, with the title screen.
        let boot = boots.iter().copied().filter(|&boot| boot <= chosen).max().unwrap_or(0);
        let start = found.last().map_or(0, |before| if boot > before.chosen { boot } else { chosen });
        if let Some(before) = found.last_mut() {
            before.end = start;
        }
        let number = found.len() as u32 + 1;
        found.push(Attempt { number, start, end: frames, chosen, level: -1, run, ..Default::default() });
    }
    for attempt in &mut found {
        let within = |frame: u32| attempt.start < frame && frame < attempt.end;
        attempt.resets = boots.iter().filter(|&&boot| within(boot)).count() as u32;
        let levels = events.iter().filter(|(at, _)| (attempt.start..attempt.end).contains(&at.frame));
        for level in levels.filter_map(|(_, what)| if let What::Level(level) = what { Some(*level) } else { None }) {
            let Some(chapter) = chapters::index(level) else { continue };
            if attempt.entered >> chapter & 1 == 0 {
                attempt.entered |= 1 << chapter;
                attempt.level = level;
            }
            attempt.levels |= 1 << level;
        }
    }
    found
}

/// Whether `next` goes on with what was being played in `before`: the game was restarted, or the run was saved
/// and loaded again later.
fn goes_on(before: &PcReplay, next: &PcReplay) -> bool {
    let (a, b) = (&before.meta, &next.meta);
    let who = |m: &PcMeta| (m.solo, m.seat, m.me.clone(), m.partner.clone(), m.game.clone());
    // Another look partway through is still the same run.
    let mods = |replay: &PcReplay| {
        let mut mods = replay.mods.clone();
        for m in mods.iter_mut().filter(|m| !m.changes_game) {
            (m.options, m.changed) = Default::default();
        }
        mods
    };
    if who(a) != who(b) || mods(before) != mods(next) {
        return false;
    }
    if b.session != 0 && b.session == if a.session != 0 { a.session } else { a.started } {
        return true;
    }
    let (was, is) = (&before.seen, &next.seen);
    let saved = |(name, sum): (&String, &String)| name.ends_with("/LSW.BIN") && was.start_saves.get(name) != Some(sum);
    if is.continues && !was.ended && was.end_saves == is.start_saves && was.end_saves.iter().any(saved) {
        return true;
    }
    // Those from before 0.9.2 don't say, but nothing else starts the game again that soon.
    let closed = a.started + u64::from(was.length / 1000);
    b.session == 0 && !before.truncated && (closed.saturating_sub(2)..=closed + 12).contains(&b.started)
}

/// Puts the recordings together that belong to one run or one sitting. Takes and gives the newest first.
pub fn together(list: Vec<PcReplay>) -> Vec<PcReplay> {
    let mut groups = Vec::<Vec<PcReplay>>::new();
    for replay in list.into_iter().rev() {
        match groups.last_mut() {
            Some(group) if goes_on(group.last().unwrap(), &replay) => group.push(replay),
            _ => groups.push(vec![replay]),
        }
    }
    groups.into_iter().rev().map(merge).collect()
}

/// The most of the time between two sittings that a video of a run shows.
const MOST_CLOSED_MS: u32 = 15_000;

/// When in a run a recording of it began, by when the first of them and this one did, after `length` so far. The time
/// between them counts, if both say when they began.
fn goes_on_at(first: Option<u64>, this: Option<u64>, length: u32) -> u32 {
    let since = first.zip(this).and_then(|(first, this)| u32::try_from(this.checked_sub(first)?).ok());
    since.filter(|&ms| ms >= length).unwrap_or(length)
}

fn merge(group: Vec<PcReplay>) -> PcReplay {
    let (mut frames, mut length) = (0u32, 0u32);
    let (mut events, mut boots) = (Vec::new(), Vec::new());
    let began = group[0].seen.began;
    for replay in &group {
        let at = goes_on_at(began, replay.seen.began, length);
        boots.push(frames);
        let shift = |p: Point| Point { frame: p.frame.saturating_add(frames), ms: p.ms.saturating_add(at) };
        events.extend(replay.seen.events.iter().map(|&(p, what)| (shift(p), what)));
        frames = frames.saturating_add(replay.frames);
        length = at.saturating_add(replay.seen.length);
    }
    let mut attempts = attempts(&events, &boots, frames);
    let several = group.len() > 1;
    let sum = |of: fn(&PcReplay) -> u32| group.iter().map(of).fold(0, u32::saturating_add);
    let (hashes, repairs, size) = (sum(|r| r.hashes), sum(|r| r.repairs), group.iter().map(|r| r.size).sum());
    let parts = group.iter().filter(|_| several).map(|r| Part { path: r.path.clone(), frames: r.frames }).collect();
    let run = console_replays::furthest(&attempts).map(|attempt| attempt.run.clone());
    if attempts.len() == 1 && !several {
        attempts.clear();
    }
    PcReplay {
        frames,
        hashes,
        size,
        repairs,
        parts,
        attempts,
        truncated: group.last().unwrap().truncated,
        desynced: group.iter().any(|r| r.desynced),
        own: group.iter().all(|r| r.own),
        run,
        ..group.into_iter().next().unwrap()
    }
}

/// Lists a PC replay file: its metadata, length and desyncs. Reads one cut short by a crash up to
/// there, or damaged. The list remembers what this finds, so a file is read once.
pub fn load_checked(path: &Path) -> Result<PcReplay, OpenError> {
    load_whole(path).map(|(replay, _)| replay)
}

fn load_whole(path: &Path) -> Result<(PcReplay, Contents), OpenError> {
    let mut reader = Reader::open(path)?;
    let known = readable(reader.version);
    let mut found = if known {
        reader.contents()?
    } else {
        // Only META, which later formats are meant to keep first, to say what the file is.
        let meta = match reader.next_header()? {
            Some((TAG_META, len, _)) => {
                let mut payload = vec![0u8; len as usize];
                reader.file.read_exact(&mut payload)?;
                serde_json::from_slice(&payload).ok()
            }
            _ => None,
        };
        Contents { meta, ..Default::default() }
    };
    if known && found.frames == 0 {
        return Err(OpenError::NoFrames);
    }
    let events = events(&found);
    let first = found.rooms.iter().map(|r| r.kind).find(|k| matches!(k, RoomKind::NewGame | RoomKind::Continue));
    let seen = Seen {
        length: found.clock.ms(found.frames),
        began: found.began,
        continues: first == Some(RoomKind::Continue),
        ended: found.rooms.iter().any(|r| r.kind == RoomKind::RunEnd),
        start_saves: found.start_saves.clone(),
        end_saves: found.end_saves.clone(),
        events,
    };
    let replay = PcReplay {
        run: runs::from_events(seen.events.clone(), false).into_iter().max_by_key(Run::rank),
        seen,
        parts: Vec::new(),
        attempts: Vec::new(),
        path: path.to_path_buf(),
        mods: found.mods(),
        meta: found.meta.take().unwrap_or_default(),
        frames: found.frames,
        hashes: found.hashes,
        size: reader.len,
        format_version: reader.version,
        truncated: known && !found.complete,
        desynced: found.desynced,
        repairs: found.repairs,
        own: false,
    };
    Ok((replay, found))
}

pub fn load(path: &Path) -> Option<PcReplay> {
    if !path.is_file() || path.extension()?.to_str()? != EXTENSION {
        return None;
    }
    load_checked(path).ok()
}

/// Every saved PC recording, newest first, with the ones this PC made marked.
pub fn recordings(data: &Path) -> Vec<PcReplay> {
    let recorded_sizes: HashSet<u64> = recorded(data).into_iter().map(|(_, size)| size).collect();
    let mut replays = list(&root(data));
    for replay in &mut replays {
        replay.own = recorded_sizes.contains(&replay.size);
        if replay.truncated && replay.own {
            noted_saves(data, &replay.path, &mut replay.seen.end_saves);
        }
    }
    replays
}

fn list(root: &Path) -> Vec<PcReplay> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(EXTENSION))
        .collect();
    let mut replays = crate::index::read_all(&root.join(replays::INDEX), paths, crate::checks::path, load);
    replays.sort_by(|a, b| {
        (b.meta.started, b.path.file_stem()).cmp(&(a.meta.started, a.path.file_stem()))
    });
    replays
}

fn parse_summary_markers(
    payload: &[u8],
    last_level: &mut Option<u32>,
    last_paused: &mut bool,
    markers: &mut Vec<replays::Marker>,
) {
    for entry in payload.chunks_exact(SUMMARY_BYTES) {
        let frame = word(entry, 0);
        let level = word(entry, 8);
        if level != u32::MAX && *last_level != Some(level) {
            *last_level = Some(level);
            markers.push(replays::Marker {
                frame,
                kind: replays::MarkerKind::Level,
                level: level as i32,
                label: replays::format_level(level as i32),
            });
        }
        let paused = word(entry, 20) != 0;
        if paused && !*last_paused {
            markers.push(replays::Marker {
                frame,
                kind: replays::MarkerKind::Pause,
                level: -1,
                label: "Paused".into(),
            });
        }
        *last_paused = paused;
    }
}

fn parse_event_marker(payload: &[u8], markers: &mut Vec<replays::Marker>) {
    if payload.len() >= 12 {
        let kind = word(payload, 0);
        let frame = word(payload, 4);
        if kind == EVENT_LOAD {
            markers.push(replays::Marker {
                frame,
                kind: replays::MarkerKind::Load,
                level: -1,
                label: "Load".into(),
            });
        }
    }
}

fn parse_desync_marker(payload: &[u8], markers: &mut Vec<replays::Marker>) {
    if payload.len() < 24 {
        return;
    }
    let kind = word(payload, 0);
    let first = word(payload, 8);
    match kind {
        DESYNC_FOUND => {
            if !markers
                .iter()
                .any(|m| m.kind == replays::MarkerKind::Desync && m.frame == first)
            {
                markers.push(replays::Marker {
                    frame: first,
                    kind: replays::MarkerKind::Desync,
                    level: -1,
                    label: "Desync".into(),
                });
            }
        }
        DESYNC_REPAIRED => {
            if let Some(existing) = markers
                .iter_mut()
                .find(|m| m.kind == replays::MarkerKind::Desync && m.frame == first)
            {
                existing.label = "Desync (repaired)".into();
            } else {
                markers.push(replays::Marker {
                    frame: first,
                    kind: replays::MarkerKind::Desync,
                    level: -1,
                    label: "Desync (repaired)".into(),
                });
            }
        }
        DESYNC_GAVE_UP => {
            if let Some(existing) = markers
                .iter_mut()
                .find(|m| m.kind == replays::MarkerKind::Desync && m.frame == first)
            {
                existing.label = "Desync (gave up)".into();
            } else {
                markers.push(replays::Marker {
                    frame: first,
                    kind: replays::MarkerKind::Desync,
                    level: -1,
                    label: "Desync (gave up)".into(),
                });
            }
        }
        _ => {}
    }
}

/// SHA-256 of each file of the save slots.
fn hash_saves(saves: &pc_saves::Saves) -> BTreeMap<String, String> {
    let slots = saves.iter().filter(|(name, _)| name.starts_with("lsw_"));
    slots.map(|(name, bytes)| (name.clone(), format!("{:x}", Sha256::digest(bytes)))).collect()
}

fn open_contents(path: &Path) -> Result<Contents, OpenError> {
    let mut reader = Reader::open(path)?;
    if !readable(reader.version) {
        return Err(OpenError::UnsupportedFormat(reader.version));
    }
    Ok(reader.contents()?)
}

/// The timeline's markers (levels, loads, pauses and desyncs), up to the first damage.
#[cfg(test)]
pub fn timeline(path: &Path) -> Result<Vec<replays::Marker>, OpenError> {
    Ok(open_contents(path)?.markers)
}

#[derive(Deserialize)]
struct EndSavesChunk {
    slots: BTreeMap<String, String>,
}

/// The timeline's markers and the rooms, which older files only have the levels for.
#[cfg(test)]
pub fn timeline_and_rooms(
    path: &Path,
) -> Result<(Vec<replays::Marker>, Vec<replays::RoomSplit>), OpenError> {
    let found = open_contents(path)?;
    Ok((found.markers, found.rooms))
}

/// The rooms of a run in these files.
pub fn rooms(paths: &[PathBuf]) -> Result<Vec<replays::RoomSplit>, OpenError> {
    let mut rooms = Vec::new();
    let mut base = 0;
    for path in paths {
        let found = open_contents(path)?;
        rooms.extend(found.rooms.into_iter().map(|room| room.later(base)));
        base += found.frames;
    }
    Ok(rooms)
}

pub(crate) struct PcChainDetails {
    pub rooms: Vec<replays::RoomSplit>,
    pub start_saves: BTreeMap<String, String>,
    pub end_saves: BTreeMap<String, String>,
    /// When each frame was, from the recording's beginning. For a combined run's time across its files.
    #[allow(dead_code)]
    pub clock: Clock,
    /// Milliseconds since 1970 when that was. Files from before 0.9.0 only have the second the launcher started
    /// the game (`PcMeta::started`), some seconds before.
    #[allow(dead_code)]
    pub began: Option<u64>,
}

impl Contents {
    /// Its rooms (from the levels in older files), clock and saves.
    fn chain_details(&mut self) -> PcChainDetails {
        PcChainDetails {
            rooms: std::mem::take(&mut self.rooms),
            start_saves: std::mem::take(&mut self.start_saves),
            end_saves: std::mem::take(&mut self.end_saves),
            clock: std::mem::take(&mut self.clock),
            began: self.began,
        }
    }
}

/// What tells whether a recording carries on from another. Reads up to the first damage.
pub(crate) fn chain_details(path: &Path) -> Result<PcChainDetails, OpenError> {
    Ok(open_contents(path)?.chain_details())
}

/// For combined runs: what the list shows of a file, what tells whether it carries on from another, and the
/// SHA-256 of all of it.
pub(crate) fn inspect_for_combine(path: &Path) -> Result<(PcReplay, PcChainDetails, String), OpenError> {
    let (replay, mut found) = load_whole(path)?;
    if !readable(replay.format_version) {
        return Err(OpenError::UnsupportedFormat(replay.format_version));
    }
    let mut file = BufReader::new(replays::HashingReader::new(File::open(path)?));
    replays::drain_to_eof(&mut file)?;
    Ok((replay, found.chain_details(), file.into_inner().finalize_hex()))
}

/// Opens a PC replay for playback, checking every byte. A damaged file opens up to the damage.
/// Refuses GameCube (`PODR`) files and unsupported format versions.
pub fn open_for_playback(path: &Path) -> Result<PcPlaybackData, OpenError> {
    playback_data(&mut open_contents(path)?)
}

fn playback_data(found: &mut Contents) -> Result<PcPlaybackData, OpenError> {
    let saves = found.saves.take().transpose()?;
    if found.frames == 0 {
        return Err(OpenError::NoFrames);
    }
    Ok(PcPlaybackData {
        mods: found.mods(),
        meta: found.meta.take().unwrap_or_default(),
        saves: saves.unwrap_or_default(),
    })
}

/// A run to watch: its recordings one after the other, on one timeline. It counts every input, including title
/// screens before New Game, while the times of a run have another origin.
#[derive(Debug, Default)]
pub struct RunTimeline {
    pub starts: Vec<u32>,
    pub total: u32,
    /// The game was restarted before it had shown more than its logos in these.
    pub empty: Vec<bool>,
    /// How long it took from the first recording's start to the last one's end, in milliseconds.
    pub length_ms: u32,
    marks: Vec<u8>,
}

impl RunTimeline {
    /// Reads each part once for both the shared timeline and the data needed to launch it.
    pub fn open(paths: &[PathBuf]) -> Result<(Self, Vec<PcPlaybackData>), String> {
        Self::open_with(paths, None)
    }

    /// The same for a video, which has the time the game was closed in it. Between two games of one sitting
    /// (Ctrl+Shift+R) that is all of it. A run that was saved and carried on later has `MOST_CLOSED_MS` of it,
    /// as it has when it's watched (Launcher/pc/replay.c).
    pub fn open_for_video(paths: &[PathBuf]) -> Result<(Self, Vec<PcPlaybackData>), String> {
        Self::open_with(paths, Some(MOST_CLOSED_MS))
    }

    fn open_with(paths: &[PathBuf], most_closed: Option<u32>) -> Result<(Self, Vec<PcPlaybackData>), String> {
        let mut run = Self::default();
        let mut recordings = Vec::with_capacity(paths.len());
        let (mut began, mut length) = (None, 0);
        // The sitting of the part before, and how much time between parts was left out so far.
        let (mut sitting, mut cut) = (0, 0u64);
        for (part, path) in paths.iter().enumerate() {
            let mut found = open_contents(path).map_err(|e| e.to_string())?;
            let (session, started) = found.meta.as_ref().map_or((0, 0), |meta| (meta.session, meta.started));
            recordings.push(playback_data(&mut found).map_err(|e| e.to_string())?);
            let base = run.total;
            if part == 0 {
                began = found.began;
            }
            let mut at = goes_on_at(began, found.began.map(|at| at.saturating_sub(cut)), length);
            let latest = most_closed.filter(|_| part > 0 && (session == 0 || session != sitting));
            if let Some(latest) = latest.map(|most| length.saturating_add(most)).filter(|&latest| at > latest) {
                cut += u64::from(at - latest);
                at = latest;
            }
            sitting = if session != 0 { session } else { started };
            // Never rely on the lengths that an archive gives.
            run.total = base.checked_add(found.frames).filter(|&n| n <= i32::MAX as u32).ok_or("The run is too long.")?;
            run.starts.push(base);
            let shown = |m: &replays::Marker| m.kind == replays::MarkerKind::Level && m.frame + 2 <= found.frames;
            run.empty.push(found.frames < 1000 && !found.markers.iter().any(shown));
            let mut add = |line: String| run.marks.extend(line.bytes().chain([b'\n']));
            // Where its frames stop following each other at 60 a second, such as over a load.
            let mut told = None;
            let clock_frames = if found.clock.frames.is_empty() && u64::from(found.frames) * 1000 / 60 <= u64::from(u32::MAX) {
                1
            } else {
                found.frames
            };
            for (frame, ms) in (1..).zip(found.clock.times(clock_frames)) {
                let ms = at.saturating_add(ms);
                let next = told.map(|(from, start)| replays::frames_ms(frame - from, false).saturating_add(start));
                if next.is_none_or(|next| next.abs_diff(ms) > 8) {
                    add(format!("clock {} {ms}", base + frame));
                    told = Some((frame, ms));
                }
            }
            length = at.saturating_add(found.clock.ms(found.frames));
            run.length_ms = length;
            if let Some((start, end)) = found.movie.filter(|&(start, _)| (1..=found.frames).contains(&start)) {
                // The game was closed during it if it has no end.
                let end = end.unwrap_or(found.frames + 1).clamp(start, found.frames + 1);
                add(format!("movie {} {}", base + start, base + end));
            }
            if paths.len() > 1 {
                add(format!("{} 5 -1", base + 1));
            }
            for marker in found.markers.iter().filter(|m| (1..=found.frames).contains(&m.frame)) {
                let kind = match marker.kind {
                    replays::MarkerKind::Level => 1,
                    replays::MarkerKind::Load => 2,
                    replays::MarkerKind::Pause => 3,
                    replays::MarkerKind::Desync => 4,
                };
                add(format!("{} {kind} {}", base + marker.frame, marker.level));
            }
            for room in found.rooms.iter().filter(|_| !found.derived) {
                let RoomSplit { start_frame: start, end_frame: end, level, kind, flags, ref name, .. } = room.clone().later(base);
                let name: String = name.chars().filter(|c| !c.is_control()).collect();
                add(format!("room {start} {end} {level} {} {flags} {name}", kind as u8));
            }
        }
        Ok((run, recordings))
    }

    /// Writes what the game reads (Launcher/pc/replay.c). `parts`: each recording, and the file its moments are
    /// kept in, both as the game has to name them.
    pub fn write(&self, file: &Path, parts: &[(String, String)]) -> io::Result<()> {
        let mut out = String::new();
        for (i, (recording, moments)) in parts.iter().enumerate() {
            if [recording, moments].iter().any(|name| name.contains(['\t', '\n', '\r'])) {
                return Err(io::Error::other("the game can't open a file with that name"));
            }
            let base = self.starts[i];
            let end = self.starts.get(i + 1).unwrap_or(&self.total);
            out.push_str(&format!("part {base} {}\t{recording}\t{moments}\n", end - base));
        }
        fs::write(file, [out.as_bytes(), &self.marks].concat())
    }

    pub fn locate(&self, frame: u32) -> Option<(usize, u32)> {
        if frame == 0 || frame > self.total {
            return None;
        }
        let index = self.starts.partition_point(|&base| base < frame).checked_sub(1)?;
        Some((index, frame - self.starts[index]))
    }
}

/// Validates and copies an external `.podrace-pc` file into Podrace's PC replays folder.
pub fn import(src: &Path, root: &Path) -> Result<PathBuf, OpenError> {
    let data = open_for_playback(src)?;
    fs::create_dir_all(root)?;
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let (y, mo, d, h, mi, s) = replays::civil(data.meta.started);
            format!("{y:04}-{mo:02}-{d:02}_{h:02}{mi:02}{s:02}")
        });
    let mut dst = root.join(format!("{stem}.{EXTENSION}"));
    let mut n = 2;
    while dst.exists() {
        dst = root.join(format!("{stem}-{n}.{EXTENSION}"));
        n += 1;
    }
    copy_whole(src, &dst)?;
    Ok(dst)
}

/// Copies a saved PC replay to `dst` to share with another runner.
pub fn export(src: &Path, dst: &Path) -> io::Result<()> {
    if fs::canonicalize(src)? == fs::canonicalize(dst).unwrap_or_default() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "that's the replay itself. Choose another name or folder",
        ));
    }
    copy_whole(src, dst)
}

/// Copies beside `dst` first, so a full disk doesn't leave half a replay or lose an older one.
fn copy_whole(src: &Path, dst: &Path) -> io::Result<()> {
    let mut part = dst.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    fs::copy(src, &part)
        .and_then(|_| fs::rename(&part, dst))
        .inspect_err(|_| {
            let _ = fs::remove_file(&part);
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom};

    fn sample_meta() -> PcMeta {
        PcMeta {
            game: podrace_proto::PC_JP_1_0.into(),
            version: "0.7.29".into(),
            commit: "0123abcd".into(),
            link_compat: Some(podrace_proto::LINK_COMPAT),
            started: 1_796_481_845,
            room: "ABCD".into(),
            seat: 0,
            me: "Alice".into(),
            partner: "Bob".into(),
            solo: false,
            baby_menu: true,
            all_effects: true,
            delay: 2,
            exe_sha256: pc::JP_SHA256.into(),
            session: 0,
        }
    }

    fn sample_mods() -> Vec<Used> {
        vec![Used {
            id: mods::BABY_MENU.into(),
            name: "Baby menu".into(),
            author: "Someone".into(),
            version: "1.0".into(),
            hash: "0123456789abcdef".into(),
            changes_game: true,
            added: false,
            seats: vec![0, 1],
            ..Used::default()
        }]
    }

    fn sample_saves() -> pc_saves::Saves {
        pc_saves::Saves::from([
            (pc_saves::OPTIONS.to_string(), vec![1; 512]),
            ("lsw_0/LSW.BIN".to_string(), vec![2; 532]),
            ("lsw_0/CODE.BIN".to_string(), vec![3; 4]),
        ])
    }

    /// Carries on from the last chunk's checksum, as podrace-pc.dll does.
    fn append(path: &Path, tag: u8, payload: &[u8]) {
        let mut file = fs::OpenOptions::new().read(true).append(true).open(path).unwrap();
        file.seek(SeekFrom::End(-4)).unwrap();
        let mut last = [0u8; 4];
        file.read_exact(&mut last).unwrap();
        let sum = crc32fast::Hasher::new_with_initial(u32::from_le_bytes(last));
        Writer { file, sum }.chunk(tag, payload).unwrap();
    }

    /// The file as an older Podrace wrote it: another version, and no checksums.
    fn as_version(path: &Path, version: u16) -> PathBuf {
        let bytes = fs::read(path).unwrap();
        let mut old = bytes[..8].to_vec();
        old[4..6].copy_from_slice(&version.to_le_bytes());
        let mut at = 8;
        while at < bytes.len() {
            let end = at + 5 + word(&bytes, at + 1) as usize;
            old.extend_from_slice(&bytes[at..end]);
            at = end + 4;
        }
        let out = path.with_file_name(format!("v{version}.{EXTENSION}"));
        fs::write(&out, old).unwrap();
        out
    }

    pub(crate) fn append_frames_chunk(path: &Path, first: u32, pads: &[(u16, u16)], hashes: &[(u32, u32)]) {
        let mut payload = Vec::new();
        payload.extend_from_slice(&first.to_le_bytes());
        payload.extend_from_slice(&(pads.len() as u16).to_le_bytes());
        payload.extend_from_slice(&(hashes.len() as u16).to_le_bytes());
        for &(p0, p1) in pads {
            payload.extend_from_slice(&p0.to_le_bytes());
            payload.extend_from_slice(&p1.to_le_bytes());
        }
        for &(frame, hash) in hashes {
            payload.extend_from_slice(&frame.to_le_bytes());
            payload.extend_from_slice(&hash.to_le_bytes());
        }
        append(path, TAG_FRAMES, &payload);
    }

    fn append_footer(path: &Path, total_frames: u32, total_hashes: u32) {
        let mut payload = Vec::with_capacity(12);
        payload.extend_from_slice(&total_frames.to_le_bytes());
        payload.extend_from_slice(&total_hashes.to_le_bytes());
        payload.extend_from_slice(FOOTER_MAGIC);
        append(path, TAG_FOOTER, &payload);
    }

    /// How many frames of a recording can be watched.
    fn playable(path: &Path) -> u32 {
        open_for_playback(path).map_or(0, |_| open_contents(path).unwrap().frames)
    }

    #[test]
    fn creates_loads_and_opens_pc_replay_with_saves_and_metadata() {
        let root = tempfile::tempdir().unwrap();
        let meta = sample_meta();
        let saves = sample_saves();
        let path = create(root.path(), &meta, &sample_mods(), &saves).unwrap();
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some(EXTENSION));

        let pads = vec![(0x0010, 0x0002); 90];
        append_frames_chunk(&path, 1, &pads, &[(1, 0x11223344), (60, 0x55667788)]);
        append_footer(&path, 90, 2);
        finish(&path).unwrap();
        assert!(path.is_file());

        let listed = list(root.path());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].frames, 90);
        assert_eq!(listed[0].hashes, 2);
        assert!(!listed[0].truncated);
        assert_eq!(listed[0].meta, meta);
        assert_eq!(listed[0].mods, sample_mods());
        assert_eq!(listed[0].compatibility(), Compatibility::Compatible);
        assert!(listed[0].can_play());

        let opened = open_for_playback(&path).unwrap();
        assert_eq!(load(&path).unwrap().frames, 90);
        assert_eq!(opened.meta, meta);
        assert_eq!(opened.mods, sample_mods());
        assert_eq!(opened.saves, saves);
    }

    /// A SUMMARY entry: a frame, when it was, and the level.
    fn summary(frame: u32, ms: u32, level: i32) -> [u8; SUMMARY_BYTES] {
        let mut entry = [0; SUMMARY_BYTES];
        entry[..4].copy_from_slice(&frame.to_le_bytes());
        entry[4..8].copy_from_slice(&ms.to_le_bytes());
        entry[8..12].copy_from_slice(&level.to_le_bytes());
        entry
    }

    /// The game asks for a chapter's outro at `end`.
    fn room(start: u32, end: u32, level: i32, kind: u8) -> Vec<u8> {
        let mut out = Vec::new();
        for n in [start, end, level as u32] {
            out.extend(n.to_le_bytes());
        }
        out.extend([kind, 1, 1, 0, b'x']);
        out
    }

    #[test]
    fn a_run_is_timed_in_real_time_through_its_loads() {
        let mut clock = Clock::default();
        // Half a second of play, a load of two seconds, and play again.
        clock.summary(&[summary(1, 16, 124), summary(30, 500, 124), summary(41, 2700, 2), summary(60, 3017, 2)].concat());
        clock.event(&[1u32, 40, 667].map(u32::to_le_bytes).concat());
        clock.event(&[2u32, 40, 2667].map(u32::to_le_bytes).concat());
        assert_eq!([1, 30, 41, 60].map(|f| clock.ms(f)), [16, 500, 2700, 3017]);
        assert_eq!(clock.ms(36), 600);
        assert_eq!(clock.ms(42), 2716);
        assert_eq!(clock.ms(90), 3517);
        // Never past the next time it knows, and in order throughout.
        assert!((1..120).all(|f| clock.ms(f) <= clock.ms(f + 1)));
        // Files from before they had times go by frames.
        assert_eq!(Clock::default().ms(90), 1500);
    }

    #[test]
    fn the_save_table_and_free_play_are_read_from_the_recording() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &[], &sample_saves()).unwrap();
        let old = path.with_file_name("old.podrace-pc");
        for (path, knows) in [(&path, true), (&old, false)] {
            if !knows {
                fs::copy(create(root.path(), &sample_meta(), &[], &sample_saves()).unwrap(), path).unwrap();
            }
            append_frames_chunk(path, 1, &vec![(0, 0); 600], &[(1, 1)]);
            let levels = [summary(1, 0, 124), summary(60, 1000, 123), summary(120, 2000, 2), summary(500, 12_000, 5)];
            append(path, TAG_SUMMARY, &levels.concat());
            if knows {
                let entry = |frame: u32, kind: u8, place: u8, value: u16| {
                    [&frame.to_le_bytes()[..], &[kind, place], &value.to_le_bytes()].concat()
                };
                append(path, TAG_PROGRESS, &[entry(1, 1, 0, 1), entry(1, 2, 0, 0), entry(220, 3, 0, 2), entry(520, 1, 0, 0x0a0f)].concat());
                append(path, TAG_BEGAN, &1_796_481_848_250u64.to_le_bytes());
            }
            // Written as the run goes, so in more than one part.
            append(path, TAG_ROOMS, &room(50, 0, 124, 3));
            append(path, TAG_ROOMS, &room(120, 490, 2, 2));
            append_footer(path, 600, 1);
            let run = load_checked(path).unwrap().run.unwrap();
            assert_eq!(run.ends.len(), 1);
            assert_eq!(run.ends[0].free_play, knows.then_some(false));
            assert_eq!(run.ends[0].shown.map(|at| at.frame), knows.then_some(220));
            assert_eq!(run.table.map(|t| t[0].bits), knows.then_some(0x0a0f));
            assert_eq!(run.evidence().iter().any(|l| l == runs::NOT_IN_IT), !knows);
            // A combined run gets the real times and the moment they count from.
            let (replay, details, _) = inspect_for_combine(path).unwrap();
            assert_eq!((replay.frames, details.rooms.len()), (600, 2));
            assert_eq!(details.began, knows.then_some(1_796_481_848_250));
            assert_eq!(details.clock.ms(120), 2000);
            assert!(!details.start_saves.is_empty());
        }
    }

    #[test]
    fn a_list_notices_damage() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &[], &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(1, 2); 60], &[(1, 1)]);
        append_frames_chunk(&path, 61, &vec![(1, 2); 60], &[(61, 1)]);
        append_footer(&path, 120, 2);
        assert!(!load_checked(&path).unwrap().truncated);
        // A changed pad in the second half, which leaves every length as it was.
        let mut bytes = fs::read(&path).unwrap();
        let at = bytes.len() - 60;
        bytes[at] ^= 1;
        fs::write(&path, bytes).unwrap();
        let replay = load_checked(&path).unwrap();
        assert!(replay.truncated);
        assert_eq!(replay.frames, 60);
    }

    #[test]
    fn only_a_recording_finished_here_counts_as_this_pcs() {
        let data = tempfile::tempdir().unwrap();
        let root = root(data.path());
        let path = create(&root, &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &[(0x0010, 0x0002); 90], &[(1, 0x11223344)]);
        append_footer(&path, 90, 1);
        assert!(!recorded_here(data.path(), &path));
        finish(&path).unwrap();
        remember(data.path(), &path).unwrap();
        assert!(recorded_here(data.path(), &path));
        assert!(recordings(data.path())[0].own);

        // The same size, but one byte differs.
        let mut bytes = fs::read(&path).unwrap();
        let at = bytes.len() / 2;
        bytes[at] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(!recorded_here(data.path(), &path));
    }

    #[test]
    fn exporting_onto_itself_keeps_the_replay() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(export(&path, &path).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);

        let copy = root.path().join("copy.podrace-pc");
        fs::write(&copy, b"an older export").unwrap();
        export(&path, &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), before);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn crashed_pc_replay_without_footer_and_with_truncated_tail_still_loads() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(1, 2); 60], &[(1, 0xaaaa), (30, 0xbbbb)]);
        append_frames_chunk(&path, 61, &vec![(3, 4); 60], &[(61, 0xcccc), (90, 0xdddd)]);
        // Simulate a crash mid-write on a third chunk.
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[TAG_FRAMES, 0xff, 0x00, 0x00, 0x00, 0x79, 0x00, 0x00, 0x00])
            .unwrap();

        drop(file);
        finish(&path).unwrap();
        let replay = load(&path).unwrap();
        assert_eq!(replay.frames, 120);
        assert_eq!(replay.hashes, 4);
        assert!(replay.truncated);
        assert!(replay.can_play());

        let opened = open_for_playback(&path).unwrap();
        assert_eq!(load(&path).unwrap().frames, 120);
        assert_eq!(opened.saves, sample_saves());
    }

    #[test]
    fn finish_preserves_a_recording_it_cannot_inspect() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("broken.podrace-pc");
        fs::write(&path, b"bad header").unwrap();
        assert!(finish(&path).is_err());
        assert_eq!(fs::read(path).unwrap(), b"bad header");
    }

    #[test]
    fn joined_timeline_keeps_menus_and_maps_both_sides_of_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = create(dir.path(), &sample_meta(), &[], &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &[(0, 0); 30], &[(1, 1)]);
        assert!(finish(&path).unwrap().unwrap().truncated);
        append_footer(&path, 30, 1);
        let (run, _) = RunTimeline::open(&[path.clone(), path]).unwrap();
        assert_eq!(run.locate(0), None);
        assert_eq!(run.locate(30), Some((0, 30)));
        assert_eq!(run.locate(31), Some((1, 1)));
        assert_eq!(run.locate(60), Some((1, 30)));
        assert_eq!(run.locate(61), None);
        let file = dir.path().join("timeline.txt");
        run.write(&file, &[("a".into(), "b".into()), ("c d".into(), String::new())]).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "part 0 30\ta\tb\npart 30 30\tc d\t\nclock 1 16\n1 5 -1\nclock 31 516\n31 5 -1\n"
        );
        assert!(run.write(&file, &[("a\nb".into(), String::new())]).is_err());
    }

    #[test]
    fn a_restart_keeps_its_boot_movie_and_the_time_between_games() {
        let dir = tempfile::tempdir().unwrap();
        let event = |kind: u32, frame: u32, ms: u32| [kind, frame, ms].map(u32::to_le_bytes).concat();
        let made = |name: &str, began: u64, movie: &[Vec<u8>]| {
            let path = dir.path().join(name);
            fs::copy(create(dir.path(), &sample_meta(), &[], &sample_saves()).unwrap(), &path).unwrap();
            append_frames_chunk(&path, 1, &[(0, 0); 120], &[(1, 1)]);
            append(&path, TAG_SUMMARY, &[summary(1, 800, 124), summary(60, 5000, 124)].concat());
            movie.iter().for_each(|movie| append(&path, TAG_EVENT, movie));
            append(&path, TAG_BEGAN, &began.to_le_bytes());
            append_footer(&path, 120, 1);
            path
        };
        let skipped = [event(EVENT_MOVIE, 60, 5000), event(EVENT_MOVIE_ENDED, 90, 5500)];
        // The second game was closed during its movie, and the third is from before replays had it.
        let paths = [made("a", 1_000_000, &skipped), made("b", 1_010_000, &skipped[..1]), made("c", 1_020_000, &[])];
        let (run, _) = RunTimeline::open(&paths).unwrap();
        let file = dir.path().join("timeline.txt");
        run.write(&file, &[("a".into(), String::new()), ("b".into(), String::new()), ("c".into(), String::new())]).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let lines = |of: &str| text.lines().filter_map(|l| l.strip_prefix(of)).map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(lines("movie "), ["60 90", "180 241"]);
        assert_eq!(lines("clock "), ["1 800", "60 5000", "121 10800", "180 15000", "241 20800", "300 25000"]);
    }

    #[test]
    fn a_video_has_the_time_between_games_of_a_sitting_and_little_of_a_night() {
        let dir = tempfile::tempdir().unwrap();
        let made = |name: &str, began: u64, session: u64| {
            let path = dir.path().join(name);
            let meta = PcMeta { session, ..sample_meta() };
            fs::copy(create(dir.path(), &meta, &[], &sample_saves()).unwrap(), &path).unwrap();
            append_frames_chunk(&path, 1, &[(0, 0); 120], &[(1, 1)]);
            append(&path, TAG_SUMMARY, &summary(1, 800, 124));
            append(&path, TAG_BEGAN, &began.to_le_bytes());
            append_footer(&path, 120, 1);
            path
        };
        // Restarted after a minute, carried on an hour later, and restarted again.
        let paths = [made("a", 1_000_000, 7), made("b", 1_060_000, 7), made("c", 4_660_000, 9), made("d", 4_700_000, 9)];
        let clocks = |run: RunTimeline| {
            let file = dir.path().join("timeline.txt");
            run.write(&file, &["a", "b", "c", "d"].map(|name| (name.to_owned(), String::new()))).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            text.lines().filter_map(|l| l.strip_prefix("clock ")).map(str::to_owned).collect::<Vec<_>>()
        };
        let (watched, _) = RunTimeline::open(&paths).unwrap();
        assert_eq!(watched.length_ms, 3_702_783);
        assert_eq!(clocks(watched), ["1 800", "121 60800", "241 3660800", "361 3700800"]);
        let (video, _) = RunTimeline::open_for_video(&paths).unwrap();
        assert_eq!(video.length_ms, 120_566);
        assert_eq!(clocks(video), ["1 800", "121 60800", "241 78583", "361 118583"]);
    }

    #[test]
    fn finish_deletes_short_pc_recordings() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 30], &[(1, 0x1234)]);
        append_footer(&path, 30, 1);
        finish(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn refuses_gamecube_replays_as_pc_replays_and_pc_replays_as_gamecube() {
        let root = tempfile::tempdir().unwrap();
        // Create a real GameCube replay.
        let gc_meta = replays::Meta {
            started: 100,
            solo: true,
            ..Default::default()
        };
        let gc_path = replays::create(root.path(), &gc_meta, None).unwrap();
        // Opening it as a PC replay must fail with GameCubeReplay.
        assert!(matches!(
            open_for_playback(&gc_path),
            Err(OpenError::GameCubeReplay)
        ));
        // Even if renamed to .podrace-pc, PC loader must reject it.
        let renamed_gc = root.path().join("sneaky.podrace-pc");
        fs::copy(&gc_path, &renamed_gc).unwrap();
        assert!(load(&renamed_gc).is_none());
        assert!(matches!(
            import(&renamed_gc, root.path()),
            Err(OpenError::GameCubeReplay)
        ));

        // Create a real PC replay.
        let pc_path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&pc_path, 1, &vec![(0, 0); 60], &[(1, 0x1234)]);
        append_footer(&pc_path, 60, 1);
        // Opening it as a GameCube replay must fail, even if renamed to .podrace.
        let renamed_pc = root.path().join("sneaky.podrace");
        fs::copy(&pc_path, &renamed_pc).unwrap();
        assert!(replays::load(&renamed_pc).is_none());
        let err = replays::PlaybackFiles::open(&renamed_pc, None).err().unwrap();
        assert!(
            err.to_string().contains("PC replay"),
            "expected clear wrong-kind error, got: {err}"
        );
    }

    #[test]
    fn rejects_invalid_saves_and_future_format_versions() {
        let root = tempfile::tempdir().unwrap();
        // Corrupt SAVES chunk with path traversal.
        let bad_saves = root.path().join("bad_saves.podrace-pc");
        {
            let bad = pc_saves::Saves::from([("../evil".into(), vec![0; 4])]);
            let mut writer = Writer::new(File::create(&bad_saves).unwrap()).unwrap();
            writer.chunk(TAG_SAVES, &encode_saves(&bad).unwrap()).unwrap();
        }
        append_frames_chunk(&bad_saves, 1, &vec![(0, 0); 60], &[(1, 1)]);
        assert!(matches!(
            open_for_playback(&bad_saves),
            Err(OpenError::InvalidSaves)
        ));

        // A future format version.
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &[(0, 0); 60], &[(1, 1)]);
        let future = as_version(&path, FORMAT_VERSION + 1);
        assert!(matches!(
            open_for_playback(&future),
            Err(OpenError::UnsupportedFormat(5))
        ));
        let summary = load(&future).unwrap();
        assert_eq!(summary.compatibility(), Compatibility::UnsupportedFormat(5));
        assert!(!summary.can_play());
        assert!(summary.compatibility().message().unwrap().contains("v5"));
    }

    #[test]
    fn a_desynced_run_never_looks_clean() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 60], &[(1, 1)]);
        assert_eq!(load(&path).unwrap().desync_label(), None);

        let event = |kind: u32| {
            let words = [kind, 0, 40, 45, 60, 1];
            let payload: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            append(&path, TAG_DESYNC, &payload);
        };
        event(1);
        let crashed = load(&path).unwrap();
        assert_eq!(crashed.desync_label().as_deref(), Some("Desynced"));
        event(2);
        append_frames_chunk(&path, 61, &vec![(0, 0); 60], &[]);
        append_footer(&path, 120, 1);
        let replay = load(&path).unwrap();
        assert_eq!(replay.desync_label().as_deref(), Some("Desynced, repaired once"));
        assert_eq!((replay.frames, replay.truncated), (120, false));
        assert!(replay.can_play() && replay.compatibility().is_compatible());
        assert_eq!(playable(&path), 120);
        // Version 3 said so in its header, and may have stopped before saying more.
        assert!(load(&as_version(&path, FORMAT_DESYNCED)).unwrap().desynced);
        // A copy to share says the same.
        let copy = import(&path, root.path()).unwrap();
        assert_eq!(load(&copy).unwrap().repairs, 1);
    }

    /// The same bytes as pc/replay-test.c holds: what a 1.0 file is, for good.
    #[test]
    fn writes_the_bytes_the_format_promises() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixed.podrace-pc");
        let mut writer = Writer::new(File::create(&path).unwrap()).unwrap();
        writer.chunk(TAG_META, b"{}").unwrap();
        writer.chunk(TAG_FOOTER, b"").unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            [
                b'P', b'O', b'D', b'P', 4, 0, 0, 0, // header
                1, 2, 0, 0, 0, b'{', b'}', 0x62, 0x71, 0x31, 0xb6, // META
                4, 0, 0, 0, 0, 0x90, 0x34, 0xe5, 0x94, // FOOTER
            ]
        );
    }

    #[test]
    fn every_older_version_still_opens() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &[(1, 2); 60], &[(1, 1)]);
        append_footer(&path, 60, 1);
        for version in 1..FORMAT_VERSION {
            let old = as_version(&path, version);
            let listed = load(&old).unwrap();
            assert_eq!((listed.frames, listed.truncated), (60, false), "v{version}");
            assert_eq!(listed.desynced, version == FORMAT_DESYNCED);
            assert!(listed.can_play());
            let opened = open_for_playback(&old).unwrap();
            assert_eq!((load(&path).unwrap().frames, opened.saves), (60, sample_saves()));
        }
        // Before the list of mods, META said whether the baby menu was on.
        let path = root.path().join(format!("no-list.{EXTENSION}"));
        let mut writer = Writer::new(File::create(&path).unwrap()).unwrap();
        writer.chunk(TAG_META, &serde_json::to_vec(&sample_meta()).unwrap()).unwrap();
        append_frames_chunk(&path, 1, &[(1, 2); 60], &[(1, 1)]);
        assert_eq!(load(&path).unwrap().mods, [Used::old_baby_menu(false)]);
        // A list this Podrace can't read isn't the same as no mods.
        append(&path, TAG_MODS, b"[]");
        assert_eq!(load(&path).unwrap().mods[0].name, "unknown");
        append(&path, TAG_MODS, br#"{"mods":[],"later":1}"#);
        assert_eq!(open_for_playback(&path).unwrap().mods, []);
        // Metadata from before a field existed reads too.
        let old: PcMeta = serde_json::from_str(r#"{"version":"0.7.29","delay":3}"#).unwrap();
        assert_eq!((old.delay, old.all_effects, old.commit.as_str()), (3, true, ""));
    }

    #[test]
    fn a_cut_or_damaged_file_opens_up_to_there() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        let start = fs::metadata(&path).unwrap().len() as usize;
        append_frames_chunk(&path, 1, &[(1, 2); 60], &[(1, 1)]);
        let second = fs::metadata(&path).unwrap().len() as usize;
        // A chunk from a later Podrace is skipped.
        append(&path, 0xee, b"later");
        append_frames_chunk(&path, 61, &[(3, 4); 60], &[(61, 1)]);
        append_footer(&path, 120, 2);
        assert_eq!(playable(&path), 120);

        let whole = fs::read(&path).unwrap();
        let bad = root.path().join("bad.podrace-pc");
        for at in start..whole.len() {
            fs::write(&bad, &whole[..at]).unwrap();
            let cut = playable(&bad);
            assert_eq!(cut >= 60, at >= second, "cut at {at}");
            assert!(load(&bad).is_none_or(|r| r.truncated), "cut at {at}");
            let mut flipped = whole.clone();
            flipped[at] ^= 0x10;
            fs::write(&bad, &flipped).unwrap();
            let damaged = playable(&bad);
            assert_eq!(damaged >= 60, at >= second, "damaged at {at}");
        }
    }

    #[test]
    fn reports_incompatible_link_compat_clearly() {
        let root = tempfile::tempdir().unwrap();
        let mut old_meta = sample_meta();
        old_meta.version = "0.7.10".into();
        old_meta.link_compat = Some(FIRST_PLAYABLE_COMPAT - 1);
        let path = create(root.path(), &old_meta, &[], &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 60], &[(1, 1)]);
        append_footer(&path, 60, 1);

        let replay = load(&path).unwrap();
        assert!(!replay.compatibility().is_compatible());
        let msg = replay.compatibility().message().unwrap();
        assert!(
            msg.contains("older version") && msg.contains("0.7.10"),
            "{msg}"
        );
        assert!(replay.can_play());

        // Recordings from FIRST_PLAYABLE_COMPAT up to current LINK_COMPAT stay compatible even when
        // LINK_COMPAT rises for GameCube-only changes (e.g. 0.8.0 link 96 in 0.8.1 link 97).
        let mut compat_meta = sample_meta();
        compat_meta.version = "0.8.0".into();
        compat_meta.link_compat = Some(FIRST_PLAYABLE_COMPAT);
        let compat_path = create(root.path(), &compat_meta, &[], &sample_saves()).unwrap();
        append_frames_chunk(&compat_path, 1, &vec![(0, 0); 60], &[(1, 1)]);
        append_footer(&compat_path, 60, 1);
        assert_eq!(load(&compat_path).unwrap().compatibility(), Compatibility::Compatible);

        // Recordings from a newer Podrace still warn.
        let mut newer_meta = sample_meta();
        newer_meta.version = "9.9.9".into();
        newer_meta.link_compat = Some(podrace_proto::LINK_COMPAT + 1);
        let newer_path = create(root.path(), &newer_meta, &[], &sample_saves()).unwrap();
        append_frames_chunk(&newer_path, 1, &vec![(0, 0); 60], &[(1, 1)]);
        append_footer(&newer_path, 60, 1);
        let newer = load(&newer_path).unwrap();
        assert!(!newer.compatibility().is_compatible());
        assert!(newer.compatibility().message().unwrap().contains("newer version"));
    }

    #[test]
    fn extracts_timeline_markers_from_summary_event_and_desync_chunks() {
        let root = tempfile::tempdir().unwrap();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 120], &[(1, 1)]);

        let summary_entry = |frame: u32, level: u32, paused: u32| {
            let mut words = [0u32; 20];
            words[0] = frame;
            words[2] = level;
            words[5] = paused;
            words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<u8>>()
        };
        let mut summary = Vec::new();
        summary.extend_from_slice(&summary_entry(1, 123, 0));
        summary.extend_from_slice(&summary_entry(30, 123, 1));
        summary.extend_from_slice(&summary_entry(60, 123, 1)); // still paused: no duplicate
        summary.extend_from_slice(&summary_entry(90, 2, 0));
        append(&path, TAG_SUMMARY, &summary);

        let load_event: Vec<u8> = [EVENT_LOAD, 80, 1300].into_iter().flat_map(u32::to_le_bytes).collect();
        append(&path, TAG_EVENT, &load_event);

        let found: Vec<u8> = [DESYNC_FOUND, 0, 100, 100, 0, 0].into_iter().flat_map(u32::to_le_bytes).collect();
        let repaired: Vec<u8> = [DESYNC_REPAIRED, 0, 100, 105, 110, 1].into_iter().flat_map(u32::to_le_bytes).collect();
        append(&path, TAG_DESYNC, &found);
        append(&path, TAG_DESYNC, &repaired);
        append_footer(&path, 120, 1);

        let markers = timeline(&path).unwrap();
        assert_eq!(markers.len(), 5);
        assert_eq!((markers[0].frame, markers[0].kind, markers[0].label.as_str()), (1, replays::MarkerKind::Level, "Dexter's Diner"));
        assert_eq!((markers[1].frame, markers[1].kind), (30, replays::MarkerKind::Pause));
        assert_eq!((markers[2].frame, markers[2].kind), (80, replays::MarkerKind::Load));
        assert_eq!((markers[3].frame, markers[3].kind, markers[3].label.as_str()), (90, replays::MarkerKind::Level, "Negotiations"));
        assert_eq!((markers[4].frame, markers[4].kind, markers[4].label.as_str()), (100, replays::MarkerKind::Desync, "Desync (repaired)"));

        // Older files without TAG_ROOMS derive room spans from SUMMARY markers.
        let fallback = rooms(std::slice::from_ref(&path)).unwrap();
        assert_eq!(fallback.len(), 2);
        assert_eq!(fallback[0].name, "Dexter's Diner");
        assert_eq!((fallback[0].start_frame, fallback[0].end_frame), (1, 90));
        assert_eq!(fallback[1].name, "Negotiations");
        assert_eq!((fallback[1].start_frame, fallback[1].end_frame), (90, 120));
    }

    #[test]
    fn reads_pc_room_splits_and_save_continuity_hashes() {
        let root = tempfile::tempdir().unwrap();
        let saves = sample_saves();
        let path = create(root.path(), &sample_meta(), &sample_mods(), &saves).unwrap();
        append_frames_chunk(&path, 1, &vec![(0, 0); 200], &[(1, 1)]);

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
        push(5, 5, 124, 3, 1, "New Game");
        push(30, 150, 2, 1, 1, "Negotiations - Room 1");
        push(190, 190, 19, 4, 3, "Darth Maul (Any% End)");
        append(&path, TAG_ROOMS, &payload);

        let expected_start = chain_details(&path).unwrap().start_saves;
        assert_eq!(expected_start.len(), 2);
        assert!(expected_start.contains_key("lsw_0/LSW.BIN"));
        assert!(expected_start.contains_key("lsw_0/CODE.BIN"));

        let end_json = serde_json::json!({ "slots": expected_start }).to_string();
        append(&path, TAG_END_SAVES, end_json.as_bytes());
        append_footer(&path, 200, 1);

        let run = load(&path).unwrap().run.unwrap();
        assert_eq!((run.start.unwrap().frame, run.current.map(|c| c.0)), (5, Some(0)));
        let splits = rooms(std::slice::from_ref(&path)).unwrap();
        assert_eq!(splits.len(), 3);
        assert_eq!(splits[0].kind, replays::RoomKind::NewGame);
        assert_eq!(splits[1].name, "Negotiations - Room 1");
        assert_eq!(splits[1].duration_frames(), 120);
        assert_eq!(chain_details(&path).unwrap().end_saves, expected_start);
    }

    #[test]
    fn import_and_export_round_trip() {
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();
        let path = create(src_dir.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&path, 1, &vec![(1, 2); 60], &[(1, 0xdeadbeef)]);
        append_footer(&path, 60, 1);

        let imported = import(&path, dst_dir.path()).unwrap();
        assert!(imported.is_file());
        assert_eq!(list(dst_dir.path()).len(), 1);
        // Importing the same file again creates a unique name rather than overwriting.
        let second = import(&path, dst_dir.path()).unwrap();
        assert_ne!(imported, second);
        assert_eq!(list(dst_dir.path()).len(), 2);

        let exported = src_dir.path().join("shared.podrace-pc");
        export(&imported, &exported).unwrap();
        assert_eq!(fs::read(&imported).unwrap(), fs::read(&exported).unwrap());
    }

    #[test]
    fn an_older_recording_has_its_rooms_from_the_levels() {
        let root = tempfile::tempdir().unwrap();
        // 1. Truncated PC replay without TAG_ROOMS or footer, with a large skipped TAG_STATE chunk.
        let fallback_path = create(root.path(), &sample_meta(), &sample_mods(), &sample_saves()).unwrap();
        append_frames_chunk(&fallback_path, 1, &vec![(0, 0); 120], &[(1, 1)]);
        append(&fallback_path, 0x06, &vec![0x55; 96 * 1024]); // TAG_STATE
        let summary_entry = |frame: u32, level: u32| {
            let mut words = [0u32; 20];
            words[0] = frame;
            words[2] = level;
            words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<u8>>()
        };
        let mut summary = Vec::new();
        summary.extend_from_slice(&summary_entry(1, 123));
        summary.extend_from_slice(&summary_entry(60, 2));
        append(&fallback_path, TAG_SUMMARY, &summary);

        let loaded = load_checked(&fallback_path).unwrap();
        assert_eq!(loaded.frames, 120);
        assert!(loaded.truncated);
        let (m1, r1) = timeline_and_rooms(&fallback_path).unwrap();
        assert_eq!(m1.len(), 2);
        assert_eq!(r1.len(), 2);
        assert_eq!((r1[0].start_frame, r1[0].end_frame), (1, 60));
        assert_eq!((r1[1].start_frame, r1[1].end_frame), (60, 120));

        let details = chain_details(&fallback_path).unwrap();
        assert_eq!(details.rooms, r1);
        assert!(!details.start_saves.is_empty() && details.end_saves.is_empty());
    }

    #[test]
    fn an_older_recording_tells_a_loaded_save_from_a_new_game() {
        let root = tempfile::tempdir().unwrap();
        // The menus of two real recordings: one loads a save, and one looks at the saves and starts a New Game.
        let real = [(412, 1), (661, 2), (761, 3), (1084, 2), (1151, 1)];
        for (start, kind) in [(1152, replays::RoomKind::Continue), (1200, replays::RoomKind::NewGame)] {
            let path = create(root.path(), &sample_meta(), &[], &sample_saves()).unwrap();
            append_frames_chunk(&path, 1, &vec![(0, 0); 1300], &[(1, 1)]);
            let menus: Vec<u8> = real.iter().flat_map(|&(frame, menu)| {
                let mut words = [frame, 0, 124, 0, menu].to_vec();
                words.resize(20, 0);
                words.into_iter().flat_map(u32::to_le_bytes)
            }).collect();
            append(&path, TAG_SUMMARY, &menus);
            append(&path, TAG_ROOMS, &room(start, 0, 124, 3));
            assert_eq!(rooms(std::slice::from_ref(&path)).unwrap()[0].kind, kind);
            assert_eq!(load_checked(&path).unwrap().run.is_some_and(|r| r.start.is_some()), start == 1200);
        }
    }
}
