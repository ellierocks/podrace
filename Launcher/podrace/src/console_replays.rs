//! Read-only SD journal reader. All writes go to a private tempfile or the local library.

mod receiver;
mod splitter;
#[cfg(test)]
mod stream;

use receiver::Receiver;
pub use splitter::*;

use crate::{
    attempts::Attempt,
    chapters,
    replays::{self, Meta, Replay},
    sd_cards,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const SECTOR: usize = 512;
const LIMIT: u32 = 32768;
const MAX_SAVE_SECTORS: u32 = 1024;
/// Far more than the game has room for.
const MAX_CODE_SECTORS: u32 = 64;
const CARD_FLAG_PROBED: u32 = 1;
/// The recorder played it by itself to time loads (Tools/podrace/dol/load-test.h).
const CARD_FLAG_LOAD_TEST: u32 = 64;
pub(crate) const DENTRY_SIZE: usize = 64;
pub(crate) const GC_BLOCK_SIZE: usize = 8192;
const MAX_DIR_ENTRIES: usize = 127;
pub const TAG_CONSOLE: u8 = 0x43;
pub(crate) const TAG_CONSOLE_SAVE: u8 = 0x44;
/// The recording's first sector as it is on the card, with the disc, the drive and the console it came
/// from. With the save and the blocks, it's all that the card has of the run.
const TAG_CONSOLE_HEADER: u8 = 0x45;
/// `Meta::version` of a recording from a console.
pub const VERSION: &str = "podrace.dol";
/// What `list` has read from the cards (index.rs).
const SD_INDEX: &str = ".index-sd.json";
/// The recordings that have been copied from a card, by `Run::id`. Podrace doesn't copy one by itself
/// again once its copy is deleted.
const COPIED: &str = ".copied.json";
pub type Block = [u8; SECTOR];
fn word(data: &Block, at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}
fn half(data: &Block, at: usize) -> u16 {
    u16::from_be_bytes(data[at..at + 2].try_into().unwrap())
}

/// Starting Slot A memory card state extracted from a PRG1 journal (when probed).
struct ConsoleSave {
    /// 0 = no card in Slot A; otherwise card size in Mbits (4, 8, 16, 32, 64, 128).
    card_mbits: u16,
    /// Packed GCI records: each is a 64-byte big-endian DEntry (`GL5E`) + `block_count * 8192` bytes.
    gci: Vec<u8>,
}

pub(crate) fn gci_count(data: &[u8]) -> Option<u8> {
    let mut off = 0usize;
    let mut count = 0usize;
    while off < data.len() {
        if count >= MAX_DIR_ENTRIES || data.len() - off < DENTRY_SIZE {
            return None;
        }
        let dentry = &data[off..off + DENTRY_SIZE];
        if &dentry[..4] != b"GL5E" {
            return None;
        }
        let blocks = u16::from_be_bytes([dentry[0x38], dentry[0x39]]) as usize;
        if blocks == 0 || blocks > 2043 {
            return None;
        }
        let rec_len = blocks
            .checked_mul(GC_BLOCK_SIZE)
            .and_then(|n| n.checked_add(DENTRY_SIZE))?;
        if data.len() - off < rec_len {
            return None;
        }
        off += rec_len;
        count += 1;
    }
    Some(count as u8)
}

/// What the game had at one step, as in Tools/podrace/dol/journal.h: the level, three more bytes, two
/// pads of eight, and three more.
type Step = [u8; 31];

/// A change in what the game had.
struct Event {
    /// Steps since the block's first.
    at: usize,
    /// The console's clock, which every change of the level or the music comes with.
    clock: Option<u32>,
    step: Step,
}

/// A block's events. None if they don't add up.
fn events(b: &Block) -> Option<Vec<Event>> {
    let mut events: Vec<Event> = Vec::new();
    let mut step = [0; 31];
    let mut rest = &b[48..496];
    for i in 0..b[44] {
        let (head, tail) = rest.split_at_checked(5)?;
        let mask = u32::from_be_bytes([head[1], head[2], head[3], head[4]]);
        rest = tail;
        let mut clock = None;
        if mask >> 31 != 0 {
            let (time, tail) = rest.split_first_chunk()?;
            (clock, rest) = (Some(u32::from_be_bytes(*time)), tail);
        }
        for (lane, value) in step.iter_mut().enumerate() {
            if mask >> lane & 1 != 0 {
                (*value, rest) = rest.split_first().map(|(v, r)| (*v, r))?;
            }
        }
        let at = usize::from(head[0]);
        let in_order = match events.last() {
            Some(before) => at > before.at,
            None => at == 0 && mask == u32::MAX,
        };
        if !in_order || at >= word(b, 496) as usize {
            return None;
        }
        debug_assert_eq!(events.len(), usize::from(i));
        events.push(Event { at, clock, step });
    }
    (!events.is_empty()).then_some(events)
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Info {
    pub id: String,
    pub number: u32,
    pub resets: u32,
    pub level: i32,
    pub finished: bool,
    #[serde(default)]
    pub card_mbits: u16,
    #[serde(default)]
    pub save_count: u8,
    /// The file is a copy of one attempt: the one that starts here. Any steps before it are only there
    /// because the game needs them to get to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<AttemptCopy>,
    /// Nobody played it: the recorder went through the level loads by itself to time them. It is never a run,
    /// so it has no attempts, and it can't be played back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub load_test: bool,
}

/// The runs that a console's can be compared with.
pub const BEST_OF: crate::BestOf =
    crate::BestOf { platform: crate::Platform::Console, solo: true, fast_loads: false };

/// Which attempt of which recording a file has.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct AttemptCopy {
    /// The recording's `Info::id`.
    pub of: String,
    pub number: u32,
    pub start: u32,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Run {
    pub path: PathBuf,
    pub started: u64,
    pub number: u32,
    pub frames: u32,
    /// How long it is by the console's clock, in milliseconds, if it says.
    #[serde(default)]
    pub length: Option<u32>,
    pub resets: u32,
    pub level: i32,
    pub finished: bool,
    pub card_mbits: u16,
    pub save_count: u8,
    pub copied: bool,
    /// It has been copied before, whether or not the copy is still there.
    #[serde(default)]
    pub copied_before: bool,
    pub id: String,
    pub attempts: Vec<Attempt>,
    /// Gecko codes were on, which a recording from a Wii says, and their names.
    #[serde(default)]
    pub codes: bool,
    #[serde(default)]
    pub code_names: Vec<String>,
    /// As in `Info`.
    #[serde(default)]
    pub load_test: bool,
}

pub fn save_badge(card_mbits: u16, save_count: u8) -> Option<String> {
    match save_count {
        0 if card_mbits == 0 => None,
        0 => Some(format!("{}-block blank", u32::from(card_mbits) * 16 - 5)),
        1 => Some("1 starting save".into()),
        n => Some(format!("{n} starting saves")),
    }
}

impl Run {
    fn meta(&self) -> Meta {
        Meta {
            version: VERSION.into(),
            console: Some(Info {
                id: self.id.clone(),
                number: self.number,
                resets: self.resets,
                level: self.level,
                finished: self.finished,
                card_mbits: self.card_mbits,
                save_count: self.save_count,
                attempt: None,
                load_test: self.load_test,
            }),
            link_compat: Some(podrace_proto::LINK_COMPAT),
            started: self.started,
            codes: self.codes,
            solo: true,
            me: "Console".into(),
            revision: Some(0),
            ..Default::default()
        }
    }

    pub fn replay(&self) -> Replay {
        Replay {
            path: self.path.clone(),
            meta: self.meta(),
            frames: self.frames,
            length: self.length,
            size: fs::metadata(&self.path).map_or(0, |m| m.len()),
            progress: None,
            code_names: self.code_names.clone(),
            attempts: self.attempts.clone(),
            check: None,
            check_part: None,
            on_card: true,
        }
    }

    fn filename(&self) -> String {
        let (y, m, d, h, i, s) = replays::civil(self.started);
        format!(
            "Console {y:04}-{m:02}-{d:02} {h:02}-{i:02}-{s:02} Run {} {}.podrace",
            self.number,
            &self.id[..16]
        )
    }
}

pub fn journal(path: &Path) -> bool {
    let mut magic = [0; 4];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"PRG1"
}

#[derive(Clone, Copy)]
enum ScanItem<'a> {
    Header(&'a Block),
    Save(&'a ConsoleSave),
    /// The codes that were on, as a codes.ini.
    Codes(&'a str),
    Block(&'a Block, &'a [Event]),
}

// Stop at the first uncommitted sector. Never seek past damage to join unrelated inputs.
fn scan(path: &Path, end: u32, mut visit: impl FnMut(ScanItem<'_>) -> io::Result<()>) -> io::Result<Run> {
    let mut file = File::open(path)?;
    let mut receiver = Receiver::until(end);
    let mut piece = vec![0; 64 << 10];
    loop {
        let size = match file.read(&mut piece) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            size => size?,
        };
        if size == 0 || receiver.push(&piece[..size], &mut visit)?.is_some() {
            break;
        }
    }
    receiver.finish(path)
}

pub fn read(path: &Path) -> io::Result<Run> {
    scan(path, u32::MAX, |_| Ok(()))
}

fn start_file(file: &mut impl Write, meta: &Meta) -> io::Result<()> {
    file.write_all(b"PODR\x02\0\0\0")?;
    replays::write_chunk(file, 1, &serde_json::to_vec(meta)?)
}

fn write_console_save(file: &mut impl Write, save: &ConsoleSave) -> io::Result<()> {
    replays::write_chunk(file, TAG_CONSOLE_SAVE, &save_chunk(save))
}

fn save_chunk(save: &ConsoleSave) -> Vec<u8> {
    let mut payload = Vec::with_capacity(4 + save.gci.len());
    payload.extend_from_slice(&save.card_mbits.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.extend_from_slice(&save.gci);
    payload
}

// Match PodraceReplay::Writer's per-block XOR and lane transpose. Preserve the
// original sectors (including time-base samples) in a skippable extension.
fn frames(file: &mut impl Write, compressor: &mut zstd::bulk::Compressor<'_>, b: &Block, events: &[Event]) -> io::Result<()> {
    let count = word(b, 496) as usize;
    if !(1..=250).contains(&count) {
        return Err(io::Error::other(CHANGED));
    }
    let mut raw = [0; 250 * 16];
    let mut prev = [0; 16];
    for &Event { at, ref step, .. } in events {
        for lane in 0..16 {
            let value = step[4 + lane];
            raw[lane * count + at] = value ^ prev[lane];
            prev[lane] = value;
        }
    }
    let mut payload = [0; 8 + 8192];
    payload[..4].copy_from_slice(&word(b, 12).to_le_bytes());
    payload[4..6].copy_from_slice(&(count as u16).to_le_bytes());
    payload[6] = 2;
    let size = compressor.compress_to_buffer(&raw[..count * 16], &mut payload[8..])?;
    replays::write_chunk(file, 3, &payload[..8 + size])?;
    replays::write_chunk(file, TAG_CONSOLE, b)
}

/// The markers for each level the run gets to, and the end of the file.
#[derive(Default)]
struct Timeline {
    markers: Vec<u8>,
    last_level: Option<i32>,
    frames: u32,
}

impl Timeline {
    fn add(&mut self, b: &Block, events: &[Event]) {
        let first = word(b, 12);
        self.frames = first + word(b, 496);
        for &Event { at, ref step, .. } in events {
            let level = i32::from(step[0] as i8);
            // Skip startup noise until the first named level. Keep later transitions,
            // including a return to startup on reset, across PAD1 block boundaries.
            if self.last_level == Some(level)
                || (self.last_level.is_none() && chapters::level_label(level).is_none())
            {
                continue;
            }
            self.last_level = Some(level);
            self.markers.extend_from_slice(&(first + at as u32).to_le_bytes());
            self.markers.extend_from_slice(&[1, 0, 0, 0]); // Level, flags, reserved
            self.markers.extend_from_slice(&level.to_le_bytes());
        }
    }

    fn finish(self, file: &mut impl Write) -> io::Result<()> {
        if !self.markers.is_empty() {
            replays::write_chunk(file, replays::TAG_MARKERS, &self.markers)?;
        }
        let mut end = self.frames.to_le_bytes().to_vec();
        end.extend_from_slice(b"ENDR");
        replays::write_chunk(file, 4, &end)
    }
}

const CHANGED: &str = "The console replay changed. Refresh and try again.";

/// Writes a recording's parts as a replay's chunks, as they come.
struct Chunks<W: Write> {
    file: W,
    compressor: zstd::bulk::Compressor<'static>,
    timeline: Timeline,
}

impl<W: Write> Chunks<W> {
    fn new(file: W) -> io::Result<Self> {
        Ok(Self { file, compressor: zstd::bulk::Compressor::new(1)?, timeline: Timeline::default() })
    }

    fn add(&mut self, item: ScanItem<'_>) -> io::Result<()> {
        match item {
            ScanItem::Header(b) => replays::write_chunk(&mut self.file, TAG_CONSOLE_HEADER, b),
            ScanItem::Save(save) => write_console_save(&mut self.file, save),
            ScanItem::Codes(text) => replays::write_chunk(&mut self.file, replays::TAG_CODES, text.as_bytes()),
            ScanItem::Block(b, events) => {
                self.timeline.add(b, events);
                frames(&mut self.file, &mut self.compressor, b, events)
            }
        }
    }

    /// The markers and the end, once no more blocks come.
    fn finish(mut self) -> io::Result<W> {
        self.timeline.finish(&mut self.file)?;
        Ok(self.file)
    }
}

pub fn convert(run: &Run, file: &mut impl Write) -> io::Result<()> {
    let mut file = BufWriter::with_capacity(64 << 10, file);
    start_file(&mut file, &run.meta())?;
    let mut chunks = Chunks::new(file)?;
    let current = scan(&run.path, u32::MAX, |item| chunks.add(item))?;
    if current.id != run.id {
        return Err(io::Error::other(CHANGED));
    }
    chunks.finish()?.flush()
}

/// What a console recording is made of. Older copies lack the header.
#[derive(Default)]
struct Contents {
    header: Option<Block>,
    save: Option<Vec<u8>>,
    codes: Option<String>,
    blocks: Vec<Block>,
}

/// Reads one from the SD card or converted, up to the frame `end`.
fn contents(path: &Path, end: u32) -> io::Result<Contents> {
    let mut found = Contents::default();
    if journal(path) {
        scan(path, end, |item| {
            match item {
                ScanItem::Header(b) => found.header = Some(*b),
                ScanItem::Save(s) => found.save = Some(save_chunk(s)),
                ScanItem::Codes(text) => found.codes = Some(text.into()),
                ScanItem::Block(b, _) => found.blocks.push(*b),
            }
            Ok(())
        })?;
        return Ok(found);
    }
    let mut reader = BufReader::with_capacity(64 << 10, File::open(path)?);
    let size = reader.get_ref().metadata()?.len();
    let mut at = reader.seek(SeekFrom::Start(8))?;
    let mut head = [0; 5];
    while at + 5 <= size {
        reader.read_exact(&mut head)?;
        let len = u32::from_le_bytes(head[1..].try_into().unwrap());
        at += 5 + u64::from(len);
        if at > size {
            break;
        }
        match head[0] {
            TAG_CONSOLE if len as usize == SECTOR => {
                let mut b = [0; SECTOR];
                reader.read_exact(&mut b)?;
                found.blocks.push(b);
            }
            TAG_CONSOLE_HEADER if len as usize == SECTOR => {
                reader.read_exact(found.header.insert([0; SECTOR]))?;
            }
            TAG_CONSOLE_SAVE if found.save.is_none() => {
                let mut payload = vec![0; len as usize];
                reader.read_exact(&mut payload)?;
                found.save = Some(payload);
            }
            replays::TAG_CODES if found.codes.is_none() => {
                let mut payload = vec![0; len as usize];
                reader.read_exact(&mut payload)?;
                found.codes = String::from_utf8(payload).ok();
            }
            _ => reader.seek_relative(len.into())?,
        }
    }
    Ok(found)
}

/// Leaves out a block's steps from `end` on.
fn shorten(b: &mut Block, end: u32) -> Option<()> {
    let count = word(b, 496).min(end.checked_sub(word(b, 12))?);
    b[44] = events(b)?.iter().filter(|event| event.at < count as usize).count() as u8;
    b[496..500].copy_from_slice(&count.to_be_bytes());
    Some(())
}

/// Writes a replay of one attempt. If it needs what came before it to play, that is in there too, and
/// the attempt's start is noted.
pub fn cut(replay: &Replay, attempt: &Attempt, file: &mut impl Write) -> io::Result<()> {
    let mut meta = replay.meta.clone();
    let info = meta.console.as_mut().ok_or_else(|| io::Error::other("Not a console replay"))?;
    let skipped = attempt.boot.unwrap_or(0);
    // The console's clock doesn't run in the file. Steps are close enough to sort by.
    meta.started += u64::from(skipped / replays::FPS);
    info.attempt = Some(AttemptCopy {
        of: info.id.clone(),
        number: attempt.number,
        start: attempt.start - skipped,
    });
    info.id = format!("{:x}", Sha256::digest(format!("{} {}", info.id, attempt.start)));
    info.resets = attempt.resets;
    info.level = attempt.level;
    info.finished |= attempt.end < replay.frames;
    let mut file = BufWriter::with_capacity(64 << 10, file);
    let mut compressor = zstd::bulk::Compressor::new(1)?;
    start_file(&mut file, &meta)?;

    let Contents { header, save, codes, blocks } = contents(&replay.path, attempt.end)?;
    if let Some(header) = &header {
        replays::write_chunk(&mut file, TAG_CONSOLE_HEADER, header)?;
    }
    if let Some(save) = &save {
        replays::write_chunk(&mut file, TAG_CONSOLE_SAVE, save)?;
    }
    if let Some(codes) = &codes {
        replays::write_chunk(&mut file, replays::TAG_CODES, codes.as_bytes())?;
    }
    let mut timeline = Timeline::default();
    let mut kept = blocks.into_iter().filter(|b| (skipped..attempt.end).contains(&word(b, 12))).peekable();
    let Some((seq, boot)) = kept.peek().map(|b| (word(b, 8), word(b, 16))) else {
        return Err(io::Error::other(CHANGED));
    };
    for mut b in kept {
        // The last one goes on after the attempt's end.
        shorten(&mut b, attempt.end).ok_or_else(|| io::Error::other(CHANGED))?;
        for (at, base) in [(8, seq), (12, skipped), (16, boot)] {
            let value = word(&b, at).checked_sub(base).ok_or_else(|| io::Error::other(CHANGED))?;
            b[at..at + 4].copy_from_slice(&value.to_be_bytes());
        }
        let crc = crc32fast::hash(&b[..508]);
        b[508..].copy_from_slice(&crc.to_be_bytes());
        let events = events(&b).ok_or_else(|| io::Error::other(CHANGED))?;
        timeline.add(&b, &events);
        frames(&mut file, &mut compressor, &b, &events)?;
    }
    timeline.finish(&mut file)?;
    file.flush()
}

/// What to call a file with one attempt.
pub fn attempt_filename(replay: &Replay, attempt: &Attempt) -> String {
    let (y, m, d, h, i, s) = replays::civil(replay.meta.started);
    let (run, id) = replay.meta.console.as_ref().map_or((0, ""), |c| (c.number, &c.id[..c.id.len().min(8)]));
    format!(
        "Console {y:04}-{m:02}-{d:02} {h:02}-{i:02}-{s:02} Run {run} Attempt {} {id}.podrace",
        attempt.number
    )
}

/// Has `fill` write a file, which appears whole or not at all. `replace`: it may take another's place.
fn write_whole(dest: &Path, replace: bool, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    if journal(dest) {
        return Err(io::Error::other("That file is a recording from a card. Choose another name."));
    }
    let dir = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    fill(temp.as_file_mut())?;
    temp.as_file_mut().sync_all()?;
    if replace {
        temp.persist(dest).map_err(|e| e.error)?;
    } else {
        temp.persist_noclobber(dest).map_err(|e| e.error)?;
    }
    Ok(())
}

/// Saves one attempt as a file to share.
pub fn save_attempt(replay: &Replay, attempt: &Attempt, dest: &Path) -> io::Result<()> {
    if matches!((fs::canonicalize(dest), fs::canonicalize(&replay.path)), (Ok(a), Ok(b)) if a == b) {
        return Err(io::Error::other("That file is the whole recording. Choose another name."));
    }
    write_whole(dest, true, |file| cut(replay, attempt, file))
}

/// Saves a whole recording from a card as a file to share.
pub fn save(run: &Run, dest: &Path) -> io::Result<()> {
    write_whole(dest, true, |file| convert(run, file))
}

/// Copies several recordings into `root`, listing the library once and writing `.copied.json` once.
pub struct Importer<'a> {
    root: &'a Path,
    existing: HashMap<String, PathBuf>,
    copied: Vec<String>,
    dir_ready: bool,
}

impl<'a> Importer<'a> {
    pub fn new(root: &'a Path) -> Self {
        let mut existing = HashMap::new();
        for replay in replays::list(root) {
            if let Some(console) = replay.meta.console {
                existing.entry(console.id).or_insert(replay.path);
            }
        }
        Self { root, existing, copied: Vec::new(), dir_ready: false }
    }

    pub fn import(&mut self, run: &Run) -> io::Result<PathBuf> {
        if let Some(existing) = self.existing.get(&run.id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("Already copied to {}", existing.display()),
            ));
        }
        if !self.dir_ready {
            fs::create_dir_all(self.root)?;
            self.dir_ready = true;
        }
        let dest = self.root.join(run.filename());
        write_whole(&dest, false, |file| convert(run, file))?;
        self.existing.insert(run.id.clone(), dest.clone());
        self.copied.push(run.id.clone());
        Ok(dest)
    }

    pub fn finish(mut self) {
        self.flush();
    }

    fn flush(&mut self) {
        if !self.copied.is_empty() {
            remember(self.root, std::mem::take(&mut self.copied));
        }
    }
}

impl Drop for Importer<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Adds one recording to the replays in `root`.
#[cfg(test)]
pub fn import(run: &Run, root: &Path) -> io::Result<PathBuf> {
    let mut batch = Importer::new(root);
    let dest = batch.import(run)?;
    batch.finish();
    Ok(dest)
}

fn copied_before(root: &Path) -> HashSet<String> {
    fs::read(root.join(COPIED)).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
}

/// Notes that these have been copied. Losing the file only means that a deleted copy comes back.
fn remember(root: &Path, ids: impl IntoIterator<Item = String>) {
    let mut known = copied_before(root);
    let before = known.len();
    known.extend(ids);
    if known.len() == before {
        return;
    }
    let Ok(data) = serde_json::to_vec(&known) else { return };
    if let Ok(mut temp) = tempfile::NamedTempFile::new_in(root) {
        if temp.write_all(&data).is_ok() {
            let _ = temp.persist(root.join(COPIED));
        }
    }
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let kind = e.file_type().ok()?;
            (kind.is_file() || kind.is_dir()).then(|| e.path())
        })
}

fn card_files(card: &Path) -> Vec<PathBuf> {
    let mut dir = card.to_owned();
    for component in ["podrace", "replays"] {
        dir.push(component);
        if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return Vec::new();
        }
    }
    entries(&dir)
        .filter(|p| p.is_dir())
        .flat_map(|month| entries(&month))
        .filter(|p| p.extension().is_some_and(|e| e == "podrace") && p.is_file())
        .collect()
}

fn on_cards_paths(paths: Vec<PathBuf>, root: &Path) -> Vec<Run> {
    // The index stays on this computer. A card can come back in another place, and is read again then.
    if paths.is_empty() {
        return Vec::new();
    }
    crate::index::read_all(&root.join(SD_INDEX), paths, crate::checks::path, |file| read(file).ok())
        .into_iter()
        .map(|mut run| {
            run.copied = root.join(run.filename()).is_file();
            run
        })
        .collect()
}

#[cfg(test)]
fn on_cards(cards: &[PathBuf], root: &Path) -> Vec<Run> {
    let paths: Vec<_> = cards.iter().flat_map(|card| card_files(card)).collect();
    on_cards_paths(paths, root)
}

fn count_unreadable(paths: &[PathBuf], runs: &[Run]) -> usize {
    let known: HashSet<&Path> = runs.iter().map(|run| run.path.as_path()).collect();
    paths
        .iter()
        .filter(|file| !known.contains(file.as_path()))
        .filter(|file| read(file).is_err_and(|e| e.kind() == io::ErrorKind::InvalidData))
        .count()
}

/// Poll mounted cards without opening journals or reading their reserved sectors.
pub fn sd_signature() -> u64 {
    let mounts = sd_cards::mounts();
    let roots: Vec<_> = mounts.iter().map(|m| m.root.clone()).collect();
    let mut hash = Sha256::new();
    hash.update(signature_for(&roots).to_le_bytes());
    sd_cards::sign(&mounts, &mut hash);
    u64::from_le_bytes(hash.finalize()[..8].try_into().unwrap())
}

fn signature_for(cards: &[PathBuf]) -> u64 {
    let mut files: Vec<_> = cards.iter().flat_map(|p| card_files(p)).collect();
    if files.is_empty() {
        return 0;
    }
    // Full paths include the mount point. Neither mount nor directory order is stable.
    files.sort_unstable();
    let mut hash = Sha256::new();
    for path in files {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |t| t.as_secs());
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(meta.len().to_le_bytes());
        hash.update(mtime.to_le_bytes());
    }
    u64::from_le_bytes(hash.finalize()[..8].try_into().unwrap())
}

/// How many recordings on these cards `list` left out because they're damaged or the recorder is newer than
/// this Podrace. One with nothing in it, as the Wii was stopped before the game ran, isn't missed.
#[cfg(test)]
pub fn unreadable(cards: &[PathBuf], root: &Path) -> usize {
    let paths: Vec<_> = cards.iter().flat_map(|card| card_files(card)).collect();
    let runs = on_cards_paths(paths.clone(), root);
    count_unreadable(&paths, &runs)
}

/// The recordings on these cards, which of them are among the `local` ones already, and how many
/// files on the cards couldn't be read because they're damaged or from a newer recorder.
pub fn list_with_unreadable(cards: &[PathBuf], root: &Path, local: &[Replay]) -> (Vec<Run>, usize) {
    let paths: Vec<_> = cards.iter().flat_map(|card| card_files(card)).collect();
    let mut runs = on_cards_paths(paths.clone(), root);
    let unreadable = count_unreadable(&paths, &runs);
    let ids: HashSet<_> = local.iter().filter_map(|r| Some(&r.meta.console.as_ref()?.id)).collect();
    for run in &mut runs {
        run.copied |= ids.contains(&run.id);
    }
    // Those from before Podrace kept a list of them.
    remember(root, runs.iter().filter(|r| r.copied).map(|r| r.id.clone()));
    let known = copied_before(root);
    for run in &mut runs {
        run.copied_before = known.contains(&run.id);
    }
    // The same recording can be on two cards.
    runs.sort_by(|a, b| (a.started, a.number, &a.path).cmp(&(b.started, b.number, &b.path)).reverse());
    runs.dedup_by(|a, b| a.id == b.id);
    (runs, unreadable)
}

/// The recordings on these cards, and which of them are among the `local` ones already.
#[cfg(test)]
pub fn list(cards: &[PathBuf], root: &Path, local: &[Replay]) -> Vec<Run> {
    list_with_unreadable(cards, root, local).0
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::runs;

    pub(crate) fn fixture(path: &Path) {
        let mut h = [0; 512];
        h[..4].copy_from_slice(b"PRG1");
        h[32..38].copy_from_slice(b"GL5E4F");
        h[4..8].copy_from_slice(&3u32.to_be_bytes());
        h[12..16].copy_from_slice(&LIMIT.to_be_bytes());
        let mut file = File::create(path).unwrap();
        file.write_all(&h).unwrap();
        for i in 0..2u32 {
            let mut b = [0; 512];
            b[..4].copy_from_slice(b"PAD1");
            for (offset, value) in [
                (4, 3),
                (8, i),
                (12, i * 90),
                (16, i),
                (48, 0x00ff_ffff),
                (52, 0xff00_0000),
                (88, 0x0400_0000),
                (92, 0x1000_0000),
                (496, 90),
            ] {
                b[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
            }
            b[44] = 2;
            b[47] = 6 | i as u8;
            b[57] = 123;
            b[61] = 1;
            let crc = crc32fast::hash(&b[..508]);
            b[508..].copy_from_slice(&crc.to_be_bytes());
            file.write_all(&b).unwrap();
        }
    }

    #[test]
    fn a_load_test_is_not_a_run() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("test.podrace");
        let write = |flags: u32| {
            write_session(&file, &session(&[&[&NEW_GAME, &[(0, -1, IDLE), (6, -1, IDLE)]]]));
            let mut bytes = fs::read(&file).unwrap();
            bytes[48..52].copy_from_slice(&flags.to_be_bytes());
            fs::write(&file, bytes).unwrap();
            read(&file).unwrap()
        };
        let run = write(CARD_FLAG_PROBED);
        assert!(!run.load_test && !run.attempts.is_empty() && !run.replay().is_load_test());

        let test = write(CARD_FLAG_PROBED | CARD_FLAG_LOAD_TEST);
        assert!(test.load_test && test.attempts.is_empty());
        // The copy says so too.
        let library = root.path().join("replays");
        let copy = replays::load(&import(&test, &library).unwrap()).unwrap();
        for replay in [test.replay(), copy] {
            assert!(replay.is_load_test() && !replay.is_reset());
            assert!(replay.attempts.is_empty() && replay.run().is_none() && replay.to_check().is_none());
        }
    }

    /// What a session does, a block of 100 steps each: the boot, then the level, the one asked for, and
    /// the memory card's state from step 10 on. SCENE on top of that starts a cutscene with music.
    pub(super) type Scene = (u32, i8, i8, u8);
    pub(super) const IDLE: u8 = 11;
    const SCENE: u8 = 0x80;
    const TITLE_LEVEL: u8 = 124;
    pub(super) const NEW_GAME: [(i8, i8, u8); 3] = [(-1, -1, 1), (124, -1, IDLE), (124, 123, IDLE)];
    pub(super) const LOAD_GAME: [(i8, i8, u8); 4] =
        [(-1, -1, 1), (124, -1, IDLE), (124, -1, CARD_LOAD), (124, 123, IDLE)];

    pub(super) fn session(boots: &[&[&[(i8, i8, u8)]]]) -> Vec<Scene> {
        let scenes = |(boot, parts): (usize, &&[&[(i8, i8, u8)]])| {
            let boot = boot as u32;
            parts.concat().into_iter().map(move |(level, target, card)| (boot, level, target, card))
        };
        boots.iter().enumerate().flat_map(scenes).collect()
    }

    pub(super) fn write_session(path: &Path, scenes: &[Scene]) {
        fixture(path);
        let bytes = fs::read(path).unwrap();
        let mut file = File::create(path).unwrap();
        file.write_all(&bytes[..SECTOR]).unwrap();
        let (mut before, mut booted) = ((-1, -1, 1), 0);
        for (seq, &(boot, level, target, card)) in (0u32..).zip(scenes) {
            if std::mem::replace(&mut booted, boot) != boot {
                before = (-1, -1, 1);
            }
            let mut b: Block = bytes[SECTOR..2 * SECTOR].try_into().unwrap();
            let last = seq as usize + 1 == scenes.len();
            for (at, value) in [(8, seq), (12, seq * 100), (16, boot), (496, 100)] {
                b[at..at + 4].copy_from_slice(&value.to_be_bytes());
            }
            b[44] = 2;
            b[47] = 2 | u8::from(last);
            b[48..496].fill(0);
            b[49..53].fill(0xff);
            for (at, (level, target, card)) in [(57, before), (97, (level, target, card))] {
                (b[at], b[at + 1]) = (level as u8, target as u8);
                (b[at + 3], b[if at == 57 { at + 22 } else { at + 4 }]) = (card & SCENE, card & !SCENE);
            }
            b[88] = 10;
            b[89..93].copy_from_slice(&0x8040_000fu32.to_be_bytes());
            // A step is 20 ms here, unlike the 16.7 it would be from counting them.
            for (at, step) in [(53, seq * 100), (93, seq * 100 + 10)] {
                b[at..at + 4].copy_from_slice(&step.wrapping_mul(810_000).wrapping_sub(5).to_be_bytes());
            }
            before = (level, target, card);
            let crc = crc32fast::hash(&b[..508]);
            b[508..].copy_from_slice(&crc.to_be_bytes());
            file.write_all(&b).unwrap();
        }
    }

    fn attempts_of(scenes: &[Scene]) -> Vec<Attempt> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.podrace");
        write_session(&path, scenes);
        let run = read(&path).unwrap();
        assert_eq!(run.frames as usize, scenes.len() * 100);
        run.attempts
    }

    pub(super) const EARLY: &[(i8, i8, u8)] = &[(123, -1, IDLE), (0, -1, IDLE), (2, -1, IDLE)];
    /// Negotiations, then Darth Vader, and a save.
    pub(super) const VADER: &[(i8, i8, u8)] = &[
        (0, -1, IDLE),
        (6, -1, IDLE),
        (111, -1, IDLE),
        (115, -1, IDLE),
        (115, -1, 13),
        (115, -1, IDLE),
    ];

    #[test]
    fn a_save_and_reset_stays_in_its_attempt_and_a_new_game_starts_one() {
        let kamino: &[(i8, i8, u8)] = &[(123, -1, IDLE), (52, -1, IDLE)];
        let dooku_only: &[(i8, i8, u8)] = &[(79, -1, IDLE)];
        let scenes = session(&[
            &[&NEW_GAME, EARLY],
            &[&NEW_GAME, VADER],
            &[&LOAD_GAME, kamino],
            &[&NEW_GAME, dooku_only],
        ]);
        let attempts = attempts_of(&scenes);
        let parts: Vec<_> = attempts.iter().map(|a| (a.start, a.end, a.resets, a.run.cleared())).collect();
        assert_eq!(parts, [(0, 600, 0, 0), (600, 2100, 1, 2), (2100, 2500, 0, 0)]);
        assert_eq!(attempts[1].chosen, 810);
        assert_eq!(attempts[1].reached(), "Discovery on Kamino");
        // The save was after the second one started.
        assert_eq!(attempts.iter().map(|a| a.boot).collect::<Vec<_>>(), [Some(0), Some(600), None]);
        assert_eq!(crate::attempts::furthest(&attempts).unwrap().number, 2);
    }

    #[test]
    fn attempts_start_and_end_at_the_right_resets() {
        // Resets on the title screen belong to no attempt, and neither does the last one.
        let title = &NEW_GAME[..2];
        let attempts =
            attempts_of(&session(&[&[title], &[&NEW_GAME, EARLY], &[title], &[&NEW_GAME, EARLY], &[title]]));
        let parts: Vec<_> = attempts.iter().map(|a| (a.start, a.end)).collect();
        assert_eq!(parts, [(200, 800), (1000, 1600)]);
        // By the clock, which has 20 ms for each of these steps and not a frame's 16.7.
        assert_eq!(attempts[0].length, Some(600 * 20));
        // A recording can start by loading a save. Going back to the title without a reset is no boot, and both
        // attempts show it.
        let attempts = attempts_of(&session(&[&[&LOAD_GAME, EARLY, &NEW_GAME[1..], EARLY]]));
        let parts: Vec<_> = attempts.iter().map(|a| (a.start, a.chosen, a.end, a.boot)).collect();
        assert_eq!(parts, [(0, 310, 810, Some(0)), (710, 810, 1200, Some(0))]);
        // Nor does a recording need a game in it.
        assert!(attempts_of(&session(&[&[title]])).is_empty());
    }

    #[test]
    fn any_percent_ends_at_mauls_outro_and_the_recording_goes_on() {
        // His intro has music too, and so does Negotiations'.
        let maul: &[(i8, i8, u8)] = &[
            (0, -1, IDLE | SCENE),
            (44, -1, IDLE | SCENE),
            (49, -1, IDLE),
            (49, -1, IDLE | SCENE),
            (49, 50, IDLE),
            (50, -1, IDLE),
            (123, -1, IDLE),
        ];
        // Vader's scenes are on the way too, and the last one before the status screen is his outro.
        let vader: &[(i8, i8, u8)] = &[
            (111, -1, IDLE),
            (114, -1, IDLE | SCENE),
            (114, -1, IDLE),
            (114, -1, IDLE | SCENE),
            (114, -1, IDLE),
            (114, 115, IDLE),
            (115, -1, IDLE),
        ];
        let others: Vec<_> = [(0, 6), (7, 13), (14, 22), (23, 32), (33, 43), (52, 61), (62, 71), (72, 75), (76, 78), (79, 83),
            (86, 87), (88, 97), (98, 99), (100, 104), (105, 110)]
            .into_iter()
            .flat_map(|(first, status)| {
                // A vehicle chapter that takes under 1800 frames was skipped. A step is 100.
                let steps = if [23, 76, 86].contains(&first) { 20 } else { 1 };
                std::iter::repeat_n((first, -1, IDLE), steps).chain([(first, status, IDLE)])
            })
            .collect();
        let saved = &[(110, -1, 13), (110, -1, IDLE)];
        let attempts = attempts_of(&session(&[
            &[&NEW_GAME, vader, &others, saved],
            &[&LOAD_GAME, maul, maul],
            &[&NEW_GAME, &others, maul, vader],
            &[&NEW_GAME, maul],
        ]));
        let any = |a: &Attempt| a.run.time(runs::Category::AnyPercent);
        // From the New Game at 210 to the outro, over a reset. The clock wraps on the way.
        let outro = (3 + 7 + 87 + 2 + 4 + 3) * 100 + 10;
        assert_eq!(any(&attempts[0]), Some((outro - 210) * 20));
        // Here Vader is last.
        assert_eq!(any(&attempts[1]), Some((1 + 87 + 7 + 3) * 100 * 20));
        assert_eq!(attempts[1].run.segments().len(), 17);
        assert_eq!((any(&attempts[2]), attempts[2].run.cleared()), (None, 1));
        assert_eq!(crate::attempts::furthest(&attempts).unwrap().number, 2);

        // A save from before the attempt is another's, and has no New Game to count from.
        let other = attempts_of(&session(&[&[&NEW_GAME, EARLY], &[&LOAD_GAME, &others, maul, vader]]));
        assert_eq!(other.iter().map(|a| (a.run.start.is_some(), a.run.cleared())).collect::<Vec<_>>(), [(true, 0), (false, 17)]);
        assert!(other.iter().all(|a| any(a).is_none()));
        let resumed = attempts_of(&session(&[&[&LOAD_GAME, &others, maul, vader]]));
        assert_eq!((resumed.len(), any(&resumed[0]), resumed[0].run.start), (1, None, None));
    }

    #[test]
    fn cuts_attempts_out_and_leaves_the_recording_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.podrace");
        write_session(&path, &session(&[&[&NEW_GAME, EARLY], &[&NEW_GAME, VADER], &[&NEW_GAME, EARLY]]));
        let original = fs::read(&path).unwrap();
        let run = read(&path).unwrap();
        let root = dir.path().join("Replays");
        let whole = replays::load(&import(&run, &root).unwrap()).unwrap();
        assert_eq!(whole.attempts, run.attempts);
        assert_eq!(whole.to_check().unwrap().number, 2);
        assert_eq!(whole.rows().iter().map(|a| a.unwrap().number).collect::<Vec<_>>(), [3, 2, 1]);

        // From the card or from the copy of all of it, an attempt is the same but for when it was made.
        for replay in [&run.replay(), &whole] {
            let second = dir.path().join("second.podrace");
            save_attempt(replay, &run.attempts[1], &second).unwrap();
            let copy = replays::load(&second).unwrap();
            assert_eq!((copy.frames, copy.attempts.len(), copy.attempts[0].number), (900, 1, 2));
            assert!(copy.is_copy() && copy.rows() == [None] && copy.to_check().is_none() && copy.attempts[0].boot == Some(0));
            let info = copy.meta.console.as_ref().unwrap();
            assert_eq!((info.resets, info.level, info.finished), (0, 111, true));
            assert_eq!(copy.meta.started, run.started + 10);
            let blocks = contents(&second, u32::MAX).unwrap().blocks;
            let place = |b: &Block| (word(b, 8), word(b, 12), word(b, 16));
            assert_eq!((place(&blocks[0]), place(&blocks[8])), ((0, 0, 0), (8, 800, 0)));
            assert!(blocks.iter().all(|b| crc32fast::hash(&b[..508]) == word(b, 508)));

            // The third one follows a save, so what came before it stays, and isn't shown.
            let third = dir.path().join("third.podrace");
            save_attempt(replay, &run.attempts[2], &third).unwrap();
            let copy = replays::load(&third).unwrap();
            assert_eq!((copy.frames, copy.attempts.len()), (2100, 1));
            let [Some(shown)] = copy.rows()[..] else { panic!("one attempt") };
            assert_eq!(copy.to_check(), Some(shown));
            assert_eq!((shown.number, shown.start, shown.end), (3, 1500, 2100));
            let files = replays::PlaybackFiles::open(&third, Some(shown), &[7; 32]).unwrap();
            assert_eq!((files.skipped, files.part), (0, Some((1500, 2099))));
        }
        let files = replays::PlaybackFiles::open(&path, Some(&run.attempts[1]), &[7; 32]).unwrap();
        assert_eq!((files.skipped, files.part), (600, None));
        assert_eq!(replays::tests::for_the_emulator(&files).frames, 900);

        // A whole recording is never written over.
        assert!(save_attempt(&run.replay(), &run.attempts[1], &path).is_err());
        assert!(save_attempt(&whole, &run.attempts[1], &whole.path).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(replays::load(&whole.path).unwrap().frames, 2100);
    }

    #[test]
    fn an_attempt_is_cut_at_its_last_step_and_not_before_that_ones_block() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.podrace");
        // The second goes back to the title screen and the third starts there, without a reset.
        write_session(&path, &session(&[&[&NEW_GAME, EARLY], &[&NEW_GAME, EARLY, &NEW_GAME[1..], EARLY]]));
        let run = read(&path).unwrap();
        let whole = replays::load(&import(&run, &dir.path().join("Replays")).unwrap()).unwrap();
        let places: Vec<_> = run.attempts.iter().map(|a| (a.start, a.chosen, a.end, a.boot)).collect();
        assert_eq!(places, [(0, 210, 600, Some(0)), (600, 810, 1310, Some(600)), (1210, 1310, 1700, Some(600))]);
        for (from, replay) in [("card", &run.replay()), ("copy", &whole)] {
            let file = dir.path().join(format!("{from}.podrace"));
            save_attempt(replay, &run.attempts[1], &file).unwrap();
            let copy = replays::load(&file).unwrap();
            let [second] = &copy.attempts[..] else { panic!("{:?}", copy.attempts) };
            assert_eq!((copy.frames, second.start, second.chosen, second.end), (710, 0, 210, 710));
            // It has the way back to the title screen.
            let steps: Vec<_> = contents(&file, u32::MAX).unwrap().blocks.iter().flat_map(|b| {
                assert_eq!(crc32fast::hash(&b[..508]), word(b, 508));
                events(b).unwrap().into_iter().map(|e| (word(b, 12) + e.at as u32, e.step[0], e.step[1])).collect::<Vec<_>>()
            }).collect();
            assert_eq!(steps.last(), Some(&(700, TITLE_LEVEL, 0xff)));
            assert!(!steps.iter().any(|&(at, _, target)| at > 210 + 100 && target == 123), "{steps:?}");
            // Watching and filming it play the same.
            let files = replays::PlaybackFiles::open(&replay.path, Some(&run.attempts[1]), &[7; 32]).unwrap();
            assert_eq!((files.part, replays::tests::for_the_emulator(&files).frames), (None, 710));
            let files = replays::PlaybackFiles::open(&replay.path, Some(&run.attempts[2]), &[7; 32]).unwrap();
            assert_eq!((files.part, replays::tests::for_the_emulator(&files).frames), (Some((610, 1099)), 1100));
        }
    }

    #[test]
    fn recovers_torn_sector_and_copies_once() {
        let card = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let dir = card.path().join("podrace/replays/2000-01");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("20000101_000000_000003.podrace");
        fixture(&path);
        let original = fs::read(&path).unwrap();
        let run = on_cards(&[card.path().into()], root.path()).pop().unwrap();
        assert_eq!(
            (run.resets, run.frames, run.finished, run.copied),
            (1, 180, true, false)
        );
        let dest = import(&run, root.path()).unwrap();
        assert!(import(&run, root.path()).is_err());
        assert!(on_cards(&[card.path().into()], root.path())[0].copied);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(replays::list(root.path()).len(), 1);
        assert_eq!(replays::load(&path).unwrap().warning(), None);
        let mut imported = replays::load(&dest).unwrap();
        assert_eq!(imported.frames, 180);
        assert_eq!(imported.warning(), None);
        imported.meta.link_compat = Some(replays::FIRST_PLAYABLE_COMPAT - 1);
        assert_eq!(imported.warning(), None, "it says when it was copied, not when it was played");
        let playback = replays::PlaybackFiles::open(&path, None, &[7; 32]).unwrap();
        assert_eq!(fs::read(playback.pads).unwrap(), fs::read(&dest).unwrap());
        // Nothing the card has of the run is lost: the copy can be put together as it was.
        for file in [&path, &dest] {
            let Contents { header, save, blocks, .. } = contents(file, u32::MAX).unwrap();
            assert_eq!(save, None);
            assert_eq!([&[header.unwrap()], blocks.as_slice()].concat().concat(), original);
        }
        for n in [1024, 1025, 1280, 1535] {
            fs::write(&path, &original[..n]).unwrap();
            let r = read(&path).unwrap();
            assert_eq!((r.frames, r.resets, r.finished), (90, 0, false));
        }
        let renamed = root.path().join("renamed.podrace");
        fs::rename(dest, &renamed).unwrap();
        assert_eq!(
            import(&run, root.path()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            replays::load(&renamed)
                .unwrap()
                .meta
                .console
                .unwrap()
                .resets,
            1
        );
        let mut bad = original.clone();
        bad[35] = b'P';
        fs::write(&path, bad).unwrap();
        assert!(read(&path).is_err());
        let mut bad = original.clone();
        bad[512 + 47] = 0;
        let crc = crc32fast::hash(&bad[512..1020]);
        bad[1020..1024].copy_from_slice(&crc.to_be_bytes());
        fs::write(&path, bad).unwrap();
        assert!(read(&path).is_err());
        let mut bad = original;
        bad[1100] ^= 1;
        fs::write(&path, bad).unwrap();
        assert_eq!(read(&path).unwrap().frames, 90);
        fs::write(&path, [0; 512]).unwrap();
        assert!(on_cards(&[card.path().into()], root.path()).is_empty());
    }

    #[test]
    fn a_refresh_keeps_journals_from_both_cards_indexed() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let cards = [first.path().to_owned(), second.path().to_owned(), empty.path().to_owned()];
        for card in &cards[..2] {
            let dir = card.join("podrace/replays/2000-01");
            fs::create_dir_all(&dir).unwrap();
            fixture(&dir.join("run.podrace"));
        }
        assert_eq!(on_cards(&cards, root.path()).len(), 2);
        let index = fs::read_to_string(root.path().join(SD_INDEX)).unwrap();
        let stored: serde_json::Value = serde_json::from_str(&index).unwrap();
        assert_eq!(stored["files"].as_object().unwrap().len(), 2);
        assert_eq!(on_cards(&cards, root.path()).len(), 2);
        assert_eq!(fs::read_to_string(root.path().join(SD_INDEX)).unwrap(), index);
    }

    #[test]
    fn only_a_recording_with_something_in_it_is_unreadable() {
        let (card, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folder = card.path().join("podrace/replays/2026-12");
        fs::create_dir_all(&folder).unwrap();
        fixture(&folder.join("good.podrace"));
        let whole = fs::read(folder.join("good.podrace")).unwrap();
        let first = whole.chunks(SECTOR).position(|sector| &sector[..4] == b"PAD1").unwrap() * SECTOR;
        // Stopped before the game ran.
        fs::write(folder.join("empty.podrace"), &whole[..first]).unwrap();
        let cards = [card.path().to_path_buf()];
        assert_eq!((on_cards(&cards, root.path()).len(), unreadable(&cards, root.path())), (1, 0));
        // Something that this Podrace doesn't know comes before the steps.
        let newer = [&whole[..first], &[7; SECTOR], &whole[first..]].concat();
        fs::write(folder.join("newer.podrace"), newer).unwrap();
        assert_eq!((on_cards(&cards, root.path()).len(), unreadable(&cards, root.path())), (1, 1));
    }

    #[test]
    fn converts_level_changes_to_timeline_markers_and_room_spans() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.podrace");
        fixture(&path);
        let mut bytes = fs::read(&path).unwrap();
        for (i, block) in bytes[SECTOR..].chunks_exact_mut(SECTOR).enumerate() {
            // -1 at startup, then the Diner on step 4 and still there at the next block.
            if i == 0 {
                block[57] = 0xff;
                block[88..94].copy_from_slice(&[4, 0, 0, 0, 1, 123]);
            } else {
                block[44] = 3;
                block[88..100].copy_from_slice(&[4, 0, 0, 0, 1, 2, 8, 0, 0, 0, 1, 0xff]);
            }
            let crc = crc32fast::hash(&block[..508]);
            block[508..].copy_from_slice(&crc.to_be_bytes());
        }
        fs::write(&path, bytes).unwrap();
        let dest = dir.path().join("converted.podrace");
        convert(&read(&path).unwrap(), &mut File::create(&dest).unwrap()).unwrap();
        let (markers, rooms) = replays::timeline_and_rooms(&dest).unwrap();
        assert!(markers.iter().all(|m| m.kind == replays::MarkerKind::Level));
        assert_eq!(
            markers
                .iter()
                .map(|m| (m.frame, m.level))
                .collect::<Vec<_>>(),
            [(4, 123), (94, 2), (98, -1)]
        );
        assert_eq!(rooms.len(), 2);
        assert_eq!((rooms[0].start_frame, rooms[0].end_frame), (4, 94));
        assert_eq!(rooms[1].name, "Negotiations");
        assert_eq!((rooms[1].start_frame, rooms[1].end_frame), (94, 180));
    }

    #[test]
    fn sd_signature_tracks_replay_paths_sizes_and_modification_times() {
        let card = tempfile::tempdir().unwrap();
        let cards = [card.path().to_owned()];
        let dir = card.path().join("podrace/replays/2000-01");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("notes.txt"), b"ignored").unwrap();
        assert_eq!(signature_for(&[]), 0);
        assert_eq!(signature_for(&cards), 0);

        let path = dir.join("run.podrace");
        let mut file = File::create(&path).unwrap();
        let added = signature_for(&cards);
        assert_ne!(added, 0);
        file.write_all(b"PRG1").unwrap();
        let written = signature_for(&cards);
        assert_ne!(written, added);
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(946684800))
            .unwrap();
        drop(file);
        let touched = signature_for(&cards);
        assert_ne!(touched, written);
        assert_eq!(signature_for(&cards), touched);
        let renamed = dir.join("renamed.podrace");
        fs::rename(path, &renamed).unwrap();
        assert_ne!(signature_for(&cards), touched);
        fs::remove_file(renamed).unwrap();
        assert_eq!(signature_for(&cards), 0);
    }

    #[test]
    fn reads_smaller_reservation_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quick.podrace");
        fixture(&path);
        let mut bytes = fs::read(&path).unwrap();
        bytes[12..16].copy_from_slice(&4096u32.to_be_bytes());
        fs::write(&path, &bytes).unwrap();
        let run = read(&path).unwrap();
        assert_eq!((run.frames, run.resets, run.finished), (180, 1, true));
        bytes[12..16].copy_from_slice(&1u32.to_be_bytes());
        fs::write(&path, &bytes).unwrap();
        assert!(read(&path).is_err());
    }

    pub(super) fn make_gci(gamecode: &[u8; 4], filename: &str, blocks: u16, fill: u8) -> Vec<u8> {
        let mut out = vec![0u8; DENTRY_SIZE + usize::from(blocks) * GC_BLOCK_SIZE];
        out[0..4].copy_from_slice(gamecode);
        out[4..6].copy_from_slice(b"4F");
        out[6] = 0xff;
        let name = filename.as_bytes();
        out[8..8 + name.len()].copy_from_slice(name);
        out[0x38..0x3a].copy_from_slice(&blocks.to_be_bytes());
        out[0x3a..0x3c].copy_from_slice(&[0xff, 0xff]);
        out[DENTRY_SIZE..].fill(fill);
        out
    }

    fn find_chunk(podr: &[u8], want_tag: u8) -> Option<Vec<u8>> {
        let mut pos = 8usize;
        while pos + 5 <= podr.len() {
            let tag = podr[pos];
            let len = u32::from_le_bytes(podr[pos + 1..pos + 5].try_into().unwrap()) as usize;
            pos += 5;
            if pos + len > podr.len() {
                return None;
            }
            if tag == want_tag {
                return Some(podr[pos..pos + len].to_vec());
            }
            pos += len;
        }
        None
    }

    #[test]
    fn older_metadata_and_blank_cards_show_the_right_badge() {
        let info: Info = serde_json::from_str(
            r#"{"id":"old","number":1,"resets":0,"level":123,"finished":true}"#,
        )
        .unwrap();
        assert_eq!((info.card_mbits, info.save_count), (0, 0));
        assert_eq!(save_badge(0, 0), None);
        assert_eq!(save_badge(4, 1).as_deref(), Some("1 starting save"));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blank.podrace");
        fixture(&path);
        let mut bytes = fs::read(&path).unwrap();
        bytes[40..42].copy_from_slice(&16u16.to_be_bytes());
        fs::write(&path, bytes).unwrap();
        let run = read(&path).unwrap();
        assert_eq!((run.card_mbits, run.save_count), (16, 0));
        assert_eq!(
            save_badge(run.card_mbits, run.save_count).as_deref(),
            Some("251-block blank")
        );
    }

    #[test]
    fn converts_starting_slot_a_saves_and_preserves_legacy_compatibility() {
        let dir = tempfile::tempdir().unwrap();
        // 1. Legacy file (save_sectors == 0, card_flags == 0): emits no 0x44 chunk.
        let legacy_path = dir.path().join("legacy.podrace");
        fixture(&legacy_path);
        let legacy_run = read(&legacy_path).unwrap();
        assert_eq!((legacy_run.card_mbits, legacy_run.save_count), (0, 0));
        let legacy_dest = dir.path().join("legacy.converted.podrace");
        convert(&legacy_run, &mut File::create(&legacy_dest).unwrap()).unwrap();
        let legacy_podr = fs::read(&legacy_dest).unwrap();
        assert!(find_chunk(&legacy_podr, TAG_CONSOLE_SAVE).is_none());

        // 2. Two saves spanning three blocks on a 16-Mbit (251-block) card.
        let mut gci = make_gci(b"GL5E", "FILE_V6", 2, 0x5a);
        gci.extend(make_gci(b"GL5E", "FILE_V7", 1, 0x7a));
        let save_sectors = gci.len().div_ceil(SECTOR);
        let base_bytes = fs::read(&legacy_path).unwrap();
        let mut with_save = Vec::new();
        let mut hdr = base_bytes[..SECTOR].to_vec();
        hdr[40..42].copy_from_slice(&16u16.to_be_bytes());
        hdr[42..44].copy_from_slice(&(save_sectors as u16).to_be_bytes());
        hdr[44..48].copy_from_slice(&(gci.len() as u32).to_be_bytes());
        hdr[48..52].copy_from_slice(&CARD_FLAG_PROBED.to_be_bytes());
        with_save.extend_from_slice(&hdr);
        let mut padded = vec![0u8; save_sectors * SECTOR];
        padded[..gci.len()].copy_from_slice(&gci);
        with_save.extend_from_slice(&padded);
        with_save.extend_from_slice(&base_bytes[SECTOR..]);

        let save_path = dir.path().join("with_save.podrace");
        fs::write(&save_path, &with_save).unwrap();
        let save_run = read(&save_path).unwrap();
        assert_eq!((save_run.card_mbits, save_run.save_count), (16, 2));
        assert_eq!(
            (save_run.frames, save_run.resets, save_run.finished),
            (180, 1, true)
        );
        assert_ne!(save_run.id, legacy_run.id);

        let save_dest = dir.path().join("with_save.converted.podrace");
        convert(&save_run, &mut File::create(&save_dest).unwrap()).unwrap();
        let replay = replays::load(&save_dest).unwrap();
        assert_eq!(replay.frames, 180);
        let info = replay.meta.console.unwrap();
        assert_eq!((info.card_mbits, info.save_count), (16, 2));
        assert_eq!(
            save_badge(info.card_mbits, info.save_count).as_deref(),
            Some("2 starting saves")
        );
        let save_podr = fs::read(&save_dest).unwrap();
        let chunk = find_chunk(&save_podr, TAG_CONSOLE_SAVE).unwrap();
        assert_eq!(u16::from_le_bytes([chunk[0], chunk[1]]), 16);
        assert_eq!(u16::from_le_bytes([chunk[2], chunk[3]]), 0);
        assert_eq!(&chunk[4..], gci.as_slice());

        // 3. No card in Slot A (card_flags = PROBED, card_mbits = 0, save_sectors = 0).
        let mut no_card = base_bytes.clone();
        no_card[48..52].copy_from_slice(&CARD_FLAG_PROBED.to_be_bytes());
        let no_card_path = dir.path().join("no_card.podrace");
        fs::write(&no_card_path, &no_card).unwrap();
        let no_card_run = read(&no_card_path).unwrap();
        let no_card_dest = dir.path().join("no_card.converted.podrace");
        convert(&no_card_run, &mut File::create(&no_card_dest).unwrap()).unwrap();
        let no_card_chunk =
            find_chunk(&fs::read(&no_card_dest).unwrap(), TAG_CONSOLE_SAVE).unwrap();
        assert_eq!(no_card_chunk, [0, 0, 0, 0]);

        // 4. Rejects non-GL5E save records.
        let mut bad_save = with_save.clone();
        bad_save[SECTOR] = b'G';
        bad_save[SECTOR + 1] = b'Z';
        let bad_path = dir.path().join("bad_save.podrace");
        fs::write(&bad_path, &bad_save).unwrap();
        assert!(read(&bad_path).is_err());
    }

    /// `fixture`, as a Wii writes it with a code on: the codes.ini in a sector of its own after the header.
    fn fixture_with_codes(path: &Path, ini: &str) {
        fixture(path);
        let mut bytes = fs::read(path).unwrap();
        bytes[64..66].copy_from_slice(&1u16.to_be_bytes());
        bytes[68..72].copy_from_slice(&(ini.len() as u32).to_be_bytes());
        let mut sector = [0; SECTOR];
        sector[..ini.len()].copy_from_slice(ini.as_bytes());
        fs::write(path, [&bytes[..SECTOR], &sector[..], &bytes[SECTOR..]].concat()).unwrap();
    }

    #[test]
    fn a_recording_keeps_the_codes_that_were_on() {
        const INI: &str = "[Gecko]\n$Fast [A]\n04000000 00000001\n[Gecko_Enabled]\n$Fast\n";
        let dir = tempfile::tempdir().unwrap();
        let (plain, path) = (dir.path().join("plain.podrace"), dir.path().join("codes.podrace"));
        fixture(&plain);
        fixture_with_codes(&path, INI);
        let (without, run) = (read(&plain).unwrap(), read(&path).unwrap());
        assert!(!without.codes && without.code_names.is_empty());
        assert!(run.codes);
        assert_eq!(run.code_names, ["Fast"]);
        assert_eq!((run.frames, run.finished), (without.frames, without.finished));
        assert_ne!(run.id, without.id);
        assert_eq!(run.replay().code_names, ["Fast"]);

        let converted = dir.path().join("converted.podrace");
        convert(&run, &mut File::create(&converted).unwrap()).unwrap();
        assert_eq!(find_chunk(&fs::read(&converted).unwrap(), replays::TAG_CODES).unwrap(), INI.as_bytes());
        let copy = replays::load(&converted).unwrap();
        assert!(copy.meta.codes);
        assert_eq!(copy.code_names, ["Fast"]);
        // From the card and from the copy, the emulator gets the codes as a file.
        for from in [&path, &converted] {
            let files = replays::PlaybackFiles::open(from, None, &[7; 32]).unwrap();
            assert_eq!(fs::read_to_string(files.codes.as_ref().unwrap()).unwrap(), INI);
        }
        assert!(replays::PlaybackFiles::open(&plain, None, &[7; 32]).unwrap().codes.is_none());

        // A length that doesn't fit its sectors, and text that isn't text.
        let mut bytes = fs::read(&path).unwrap();
        bytes[68..72].copy_from_slice(&600u32.to_be_bytes());
        fs::write(&path, &bytes).unwrap();
        assert!(read(&path).is_err());
        bytes[68..72].copy_from_slice(&(INI.len() as u32).to_be_bytes());
        bytes[SECTOR] = 0xff;
        fs::write(&path, &bytes).unwrap();
        assert!(read(&path).is_err());
    }

    fn fixture_numbered(path: &Path, number: u32) {
        fixture(path);
        let mut bytes = fs::read(path).unwrap();
        bytes[4..8].copy_from_slice(&number.to_be_bytes());
        for sector in bytes[SECTOR..].chunks_exact_mut(SECTOR) {
            sector[4..8].copy_from_slice(&number.to_be_bytes());
            let crc = crc32fast::hash(&sector[..508]);
            sector[508..].copy_from_slice(&crc.to_be_bytes());
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn batch_import_lists_the_library_once() {
        let (card, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let seed_path = card.path().join("seed.podrace");
        fixture_numbered(&seed_path, 1);
        import(&read(&seed_path).unwrap(), root.path()).unwrap();
        let index = root.path().join(".index.json");
        let _ = fs::remove_file(&index);

        let runs: Vec<_> = (2..=5u32)
            .map(|n| {
                let p = card.path().join(format!("run{n}.podrace"));
                fixture_numbered(&p, n);
                read(&p).unwrap()
            })
            .collect();

        let mut batch = Importer::new(root.path());
        let copied: Vec<_> = runs.iter().map(|run| batch.import(run).unwrap()).collect();
        batch.finish();

        // `Importer::new` listed the library once before any copy was written, so `.index.json` has
        // only the pre-existing replay; listing again per file would add the newly copied ones.
        let stored: serde_json::Value = serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
        assert_eq!(stored["files"].as_object().unwrap().len(), 1);
        assert!(copied.iter().all(|path| path.is_file()));
        let known = copied_before(root.path());
        assert!(runs.iter().all(|run| known.contains(&run.id)));
    }

    #[test]
    fn batch_import_copies_duplicate_recordings_on_a_card_once() {
        let (card, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, b) = (card.path().join("a.podrace"), card.path().join("b.podrace"));
        fixture_numbered(&a, 7);
        fixture_numbered(&b, 7);
        let (run_a, run_b) = (read(&a).unwrap(), read(&b).unwrap());
        assert_eq!(run_a.id, run_b.id);

        let mut batch = Importer::new(root.path());
        let first = batch.import(&run_a).unwrap();
        let err = batch.import(&run_b).unwrap_err();
        batch.finish();

        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(err.to_string(), format!("Already copied to {}", first.display()));
        assert_eq!(replays::list(root.path()).len(), 1);
        assert!(copied_before(root.path()).contains(&run_a.id));
    }

    #[test]
    fn batch_import_keeps_and_notes_earlier_recordings_after_an_error() {
        let (card, root_early, root_mid) =
            (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let make = |n: u32| {
            let p = card.path().join(format!("r{n}.podrace"));
            fixture_numbered(&p, n);
            (p.clone(), read(&p).unwrap())
        };
        let (_, run1) = make(10);
        let (p2, run2) = make(11);
        let (_, run3) = make(12);
        fs::remove_file(&p2).unwrap();

        // Stopping early (dropping the batch without calling `finish`) still writes `.copied.json`.
        let first = {
            let mut batch = Importer::new(root_early.path());
            let dest = batch.import(&run1).unwrap();
            assert_eq!(batch.import(&run2).unwrap_err().kind(), io::ErrorKind::NotFound);
            dest
        };
        assert!(first.is_file());
        let known = copied_before(root_early.path());
        assert!(known.contains(&run1.id) && !known.contains(&run2.id));

        // Continuing past an error in the middle keeps and notes all successful copies.
        let mut batch = Importer::new(root_mid.path());
        let d1 = batch.import(&run1).unwrap();
        assert_eq!(batch.import(&run2).unwrap_err().kind(), io::ErrorKind::NotFound);
        let d3 = batch.import(&run3).unwrap();
        batch.finish();
        assert!(d1.is_file() && d3.is_file());
        let known = copied_before(root_mid.path());
        assert!(known.contains(&run1.id) && !known.contains(&run2.id) && known.contains(&run3.id));
    }

    #[test]
    fn list_with_unreadable_matches_list_and_unreadable() {
        let (card1, card2, root) =
            (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (dir1, dir2) = (card1.path().join("podrace/replays/2026-12"), card2.path().join("podrace/replays/2026-12"));
        fs::create_dir_all(&dir1).unwrap();
        fs::create_dir_all(&dir2).unwrap();
        fixture(&dir1.join("good.podrace"));
        fixture(&dir2.join("good.podrace"));
        let whole = fs::read(dir1.join("good.podrace")).unwrap();
        let first = whole.chunks(SECTOR).position(|sector| &sector[..4] == b"PAD1").unwrap() * SECTOR;
        fs::write(dir1.join("empty.podrace"), &whole[..first]).unwrap();
        fs::write(dir1.join("damaged.podrace"), [&whole[..first], &[7; SECTOR], &whole[first..]].concat()).unwrap();

        let cards = [card1.path().to_path_buf(), card2.path().to_path_buf()];
        let (runs, bad) = list_with_unreadable(&cards, root.path(), &[]);
        assert_eq!((runs.len(), bad), (1, 1));
        assert_eq!((list(&cards, root.path(), &[]).len(), unreadable(&cards, root.path())), (1, 1));
    }

    #[test]
    #[ignore = "manual test with a console recording"]
    fn import_console_capture() {
        let path = PathBuf::from(std::env::var_os("PODRACE_CAPTURE").unwrap());
        let run = read(&path).unwrap();
        let dest = path.with_extension("converted.podrace");
        convert(&run, &mut File::create_new(&dest).unwrap()).unwrap();
        assert_eq!(replays::load(&dest).unwrap().frames, run.frames);
        println!("{} {} frames, {} resets", dest.display(), run.frames, run.resets);
        let replay = replays::load(&dest).unwrap();
        assert_eq!(replay.attempts, run.attempts);
        for attempt in &run.attempts {
            let dest = path.with_extension(format!("attempt{}.podrace", attempt.number));
            save_attempt(&replay, attempt, &dest).unwrap();
            let copy = replays::load(&dest).unwrap();
            println!("{} {} frames, shows {:?}, from {attempt:?}", dest.display(), copy.frames, copy.rows());
        }
    }
}
