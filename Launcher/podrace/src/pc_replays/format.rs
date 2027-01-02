// SPDX-License-Identifier: GPL-2.0-or-later
//! The .podrace-pc file: writing one, and reading what is in it.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::mods::Used;
use crate::runs::What;
use crate::{pc_saves, replays};
use super::packed::as_recorded;
use super::{Clock, PcChainDetails, PcMeta};

pub const MAGIC: &[u8; 4] = b"PODP";
const GAMECUBE_MAGIC: &[u8; 4] = b"PODR";
/// What the game records: every chunk ends in a checksum, and the game's own state is in the
/// file. Versions 1 to 3 still play. Rises only when the framing changes, never for a new chunk.
pub const FORMAT_VERSION: u16 = 4;
/// The same, packed once the recording was over (packed.rs).
pub(super) const FORMAT_PACKED: u16 = 5;
/// Version 2 of a run whose games desynced. From version 4 the DESYNC chunks alone say so.
pub(super) const FORMAT_DESYNCED: u16 = 3;
const FORMAT_CHECKSUMS: u16 = 4;
pub(super) const HEADER_SIZE: usize = 8;
pub(super) const CHUNK_HEADER_SIZE: usize = 5;
pub(super) const CHECKSUM_SIZE: usize = 4;
/// The most that a chunk has in it.
pub(super) const MAX_CHUNK: u32 = 64 << 20;
pub(super) const FOOTER_MAGIC: &[u8; 4] = b"ENDP";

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
pub(super) const TAG_PROGRESS: u8 = 0x0e;
pub(super) const TAG_BEGAN: u8 = 0x0f;
pub(super) const DESYNC_FOUND: u32 = 1;
pub(super) const DESYNC_REPAIRED: u32 = 2;
const DESYNC_GAVE_UP: u32 = 3;
pub(super) const EVENT_LOAD: u32 = 1;
pub(super) const EVENT_LOADED: u32 = 2;
pub(super) const EVENT_ROOM_BUILT: u32 = 5;
pub(super) const EVENT_MOVIE: u32 = 6;
pub(super) const EVENT_MOVIE_ENDED: u32 = 7;
pub(super) const SUMMARY_BYTES: usize = 80;

pub(super) fn readable(format_version: u16) -> bool {
    (1..=FORMAT_VERSION).contains(&format_version)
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

/// Writes chunks in the current format, each with a checksum of it and everything before it.
pub(crate) struct Writer {
    pub(super) file: File,
    pub(super) sum: crc32fast::Hasher,
}

impl Writer {
    pub(crate) fn new(mut file: File) -> io::Result<Self> {
        let mut header = [0; HEADER_SIZE];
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
        let mut header = [0; CHUNK_HEADER_SIZE];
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

pub(super) fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[derive(Serialize, Deserialize)]
pub(super) struct ModList {
    pub(super) mods: Vec<Used>,
}

/// Everything in a file up to its footer, or to where it was cut short or damaged.
#[derive(Default)]
pub(super) struct Contents {
    pub(super) meta: Option<PcMeta>,
    /// None in a file from before replays listed them.
    pub(super) mods: Option<Vec<Used>>,
    /// None when the file has none, an error when they can't be used.
    pub(super) saves: Option<Result<pc_saves::Saves, OpenError>>,
    pub(super) frames: u32,
    pub(super) hashes: u32,
    pub(super) desynced: bool,
    pub(super) repairs: u32,
    pub(super) rooms: Vec<replays::RoomSplit>,
    /// The rooms are only from the levels.
    pub(super) derived: bool,
    pub(super) markers: Vec<replays::Marker>,
    pub(super) menus: Menus,
    /// The frame that the Nvidia movie started at, and the one after it.
    pub(super) movie: Option<(u32, Option<u32>)>,
    /// The save table and Free Play. Empty in a file from before 0.9.0.
    pub(super) table: Vec<(u32, What)>,
    pub(super) clock: Clock,
    /// Milliseconds since 1970 as the clock began. None in a file from before 0.9.0.
    pub(super) began: Option<u64>,
    /// SHA-256 of each save file, as the run began and as it closed.
    pub(super) start_saves: BTreeMap<String, String>,
    pub(super) end_saves: BTreeMap<String, String>,
    /// The file has its footer, so it holds the whole run.
    pub(super) complete: bool,
}

pub(super) struct Reader<'a> {
    pub(super) file: Box<dyn Read + 'a>,
    /// That of what is in it, if it's packed.
    pub(super) version: u16,
    /// The file's size.
    pub(super) len: u64,
    pub(super) sum: u32,
}

impl Reader<'static> {
    pub(super) fn open(path: &Path) -> Result<Self, OpenError> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Self::from_reader(as_recorded(file)?, len)
    }
}

impl<'a> Reader<'a> {
    fn from_reader(file: Box<dyn Read + 'a>, len: u64) -> Result<Self, OpenError> {
        let mut header = [0; HEADER_SIZE];
        let mut reader = Self { file, version: 0, len, sum: 0 };
        let whole = reader.fill(&mut header)?;
        if whole && &header[0..4] == GAMECUBE_MAGIC {
            return Err(OpenError::GameCubeReplay);
        }
        if !whole || &header[0..4] != MAGIC {
            return Err(OpenError::InvalidFormat);
        }
        (reader.version, reader.sum) = (u16::from_le_bytes([header[4], header[5]]), crc32fast::hash(&header));
        Ok(reader)
    }

    pub(super) fn from_slice(bytes: &'a [u8]) -> Result<Self, OpenError> {
        Self::from_reader(Box::new(bytes), bytes.len() as u64)
    }

    /// False if the file ends before that.
    fn fill(&mut self, bytes: &mut [u8]) -> io::Result<bool> {
        match self.file.read_exact(bytes) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
            read => read.map(|()| true),
        }
    }

    /// Reads the next chunk in full. None where the file ends.
    fn next_chunk(&mut self, payload: &mut Vec<u8>) -> io::Result<Option<[u8; CHUNK_HEADER_SIZE]>> {
        let mut header = [0; CHUNK_HEADER_SIZE];
        if !self.fill(&mut header)? || word(&header, 1) > MAX_CHUNK {
            return Ok(None);
        }
        payload.resize(word(&header, 1) as usize, 0);
        Ok(self.fill(payload)?.then_some(header))
    }

    /// Only META, which later formats are meant to keep first, to say what the file is.
    pub(super) fn meta(&mut self) -> io::Result<Option<PcMeta>> {
        let mut payload = Vec::new();
        let first = self.next_chunk(&mut payload)?;
        Ok(first.filter(|header| header[0] == TAG_META).and_then(|_| serde_json::from_slice(&payload).ok()))
    }

    /// The next chunk's tag, once its running CRC-32 checksum has been verified.
    fn next_checked(&mut self, payload: &mut Vec<u8>) -> io::Result<Option<u8>> {
        let Some(header) = self.next_chunk(payload)? else { return Ok(None) };
        if self.version >= FORMAT_CHECKSUMS {
            let mut stored = [0; CHECKSUM_SIZE];
            if !self.fill(&mut stored)? {
                return Ok(None);
            }
            let mut sum = crc32fast::Hasher::new_with_initial(self.sum);
            sum.update(&header);
            sum.update(payload);
            self.sum = sum.finalize();
            if self.sum != u32::from_le_bytes(stored) {
                return Ok(None);
            }
        }
        Ok(Some(header[0]))
    }

    /// Reads the file through, up to its end or the first damage.
    pub(super) fn contents(&mut self) -> io::Result<Contents> {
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
pub(super) struct Menus {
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

impl Contents {
    pub(super) fn mods(&mut self) -> Vec<Used> {
        self.mods.take().unwrap_or_default()
    }
}

pub(super) fn encode_saves(saves: &pc_saves::Saves) -> io::Result<Vec<u8>> {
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
pub(super) fn hash_saves(saves: &pc_saves::Saves) -> BTreeMap<String, String> {
    let slots = saves.iter().filter(|(name, _)| name.starts_with("lsw_"));
    slots.map(|(name, bytes)| (name.clone(), format!("{:x}", Sha256::digest(bytes)))).collect()
}

pub(super) fn open_contents(path: &Path) -> Result<Contents, OpenError> {
    let mut reader = Reader::open(path)?;
    if !readable(reader.version) {
        return Err(OpenError::UnsupportedFormat(reader.version));
    }
    Ok(reader.contents()?)
}

/// Whether `bytes` is a complete, undamaged version-4 recording with no trailing bytes.
pub(super) fn is_complete_v4(bytes: &[u8]) -> bool {
    let Ok(mut reader) = Reader::from_slice(bytes) else {
        return false;
    };
    if reader.version != FORMAT_VERSION {
        return false;
    }
    let Ok(found) = reader.contents() else {
        return false;
    };
    found.complete
        && found.frames > 0
        && !matches!(found.saves, Some(Err(_)))
        && matches!(reader.fill(&mut [0u8; 1]), Ok(false))
}

#[derive(Deserialize)]
struct EndSavesChunk {
    slots: BTreeMap<String, String>,
}

impl Contents {
    /// Its rooms (from the levels in older files) and saves.
    pub(super) fn chain_details(&mut self) -> PcChainDetails {
        PcChainDetails {
            rooms: std::mem::take(&mut self.rooms),
            start_saves: std::mem::take(&mut self.start_saves),
            end_saves: std::mem::take(&mut self.end_saves),
        }
    }
}
