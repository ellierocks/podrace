//! A run as it's being recorded, for people who watch it live. The launcher reads the replay file while the
//! game writes it. The game isn't told, so nothing here can hold it up. `Source` is the player's end and
//! `Sink` a watcher's, which writes the same recording to play from.
//!
//! What goes between them is one compressed stream of the replay's own chunks, `tag, u32 length, payload`,
//! without the parts a watcher shouldn't have: the game's saved states, which can run code, and the room's
//! code. A place in it is a count of its bytes, so a watcher whose connection dropped can ask for the rest.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use zstd::stream::raw::{CParameter, DParameter, Decoder, Encoder, InBuffer, Operation, OutBuffer};

use crate::console_replays::TAG_CONSOLE_SAVE;
use crate::gc_saves::Card;
use crate::pc_replays::{self, ForGame};
use crate::replays;

/// A new recording starts. Its payload is `Game`'s number. No replay has this tag.
const TAG_PART: u8 = 0xf0;
const HEADER: u64 = 8;
const CHUNK_HEAD: u64 = 5;
/// The largest chunk passed on. A second of a run has a few hundred bytes, and the codes and saves fit too.
const MAX_CHUNK: u32 = 1 << 20;
/// The most read at once, so that a launcher that was busy doesn't stay so.
const MAX_READ: usize = 1 << 20;
/// Memory for looking back in the stream, 1 MB for both ends.
const WINDOW_LOG: u32 = 20;
/// Watchers stop here, about a hundred hours in, so a stranger can't fill their disk.
const MAX_WRITTEN: u64 = 512 << 20;

const PC_SUM: u64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Game {
    GameCube = 0,
    Pc = 1,
}

impl Game {
    /// What a watcher gets and takes. Anything new has to be added here on purpose.
    fn passes(self, tag: u8) -> bool {
        match self {
            // All but STATE and DISC_STATE (5, 6), and what only a console's recording has. Sink looks into the
            // memory card.
            Self::GameCube => matches!(tag, 1..=4 | 7..=9 | TAG_CONSOLE_SAVE),
            // All but STATE (6).
            Self::Pc => matches!(tag, 1..=5 | 7..=16),
        }
    }

    fn sum(self) -> u64 {
        if self == Self::Pc { PC_SUM } else { 0 }
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn add(bytes: &mut [u8], at: usize, more: u32) {
    let sum = word(bytes, at).saturating_add(more);
    bytes[at..at + 4].copy_from_slice(&sum.to_le_bytes());
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

fn put(out: &mut Vec<u8>, tag: u8, payload: &[u8]) {
    out.push(tag);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
}

fn next_began(next: &[PathBuf]) -> bool {
    next.first().is_some_and(|path| fs::metadata(path).is_ok_and(|m| m.len() >= HEADER))
}

/// The recordings of a run, read as they grow.
struct Tail {
    game: Game,
    /// Those the game will write next, or has begun to.
    next: Vec<PathBuf>,
    file: Option<File>,
    at: u64,
    /// GameCube: a New Game starts another file in the same game. Watchers play on through it, so its
    /// frames and times go on from these.
    lead_in: u32,
    frames_before: u32,
    ms_before: u32,
    frames: u32,
    ms: u32,
    first: bool,
}

impl Tail {
    /// The next whole chunk to pass on, if the game has written it.
    fn next_chunk(&mut self) -> io::Result<Option<(u8, Vec<u8>)>> {
        loop {
            let Some(file) = &mut self.file else {
                if !self.open_next()? {
                    return Ok(None);
                }
                if self.game == Game::Pc || self.first {
                    self.first = false;
                    return Ok(Some((TAG_PART, vec![self.game as u8])));
                }
                continue;
            };
            let left = file.metadata()?.len().saturating_sub(self.at);
            let mut head = [0; CHUNK_HEAD as usize];
            if left >= CHUNK_HEAD {
                file.seek(SeekFrom::Start(self.at))?;
                file.read_exact(&mut head)?;
            }
            let (tag, len) = (head[0], word(&head, 1));
            let size = CHUNK_HEAD + u64::from(len) + self.game.sum();
            if left < CHUNK_HEAD || left < size {
                // The game has only gone on to another file once it was done with this one, so look at
                // this one again after seeing that.
                let began = next_began(&self.next);
                if began && file.metadata()?.len().saturating_sub(self.at) == left {
                    self.file = None;
                    continue;
                }
                return Ok(None);
            }
            self.at += size;
            if !self.game.passes(tag) {
                continue; // Not even read: a state can take megabytes.
            }
            if len > MAX_CHUNK {
                return Err(invalid("a chunk of the recording is too large"));
            }
            let mut payload = vec![0; len as usize];
            file.read_exact(&mut payload)?;
            if self.adjust(tag, &mut payload)? {
                return Ok(Some((tag, payload)));
            }
        }
    }

    fn open_next(&mut self) -> io::Result<bool> {
        if !next_began(&self.next) {
            return Ok(false);
        }
        // A PC recording that was over before this got to it may be packed.
        let mut file = File::open(ForGame::open(&self.next.remove(0))?)?;
        let mut magic = [0; 4];
        file.read_exact(&mut magic)?;
        let expected = if self.game == Game::Pc { b"PODP" } else { b"PODR" };
        if &magic != expected {
            return Err(invalid("not a recording of this game"));
        }
        if self.game == Game::GameCube && !self.first {
            self.lead_in = 0;
            self.frames_before += std::mem::take(&mut self.frames);
            self.ms_before = std::mem::take(&mut self.ms);
        }
        (self.file, self.at) = (Some(file), HEADER);
        Ok(true)
    }

    /// Makes a chunk fit the watchers' recording. False if it has no place there.
    fn adjust(&mut self, tag: u8, payload: &mut Vec<u8>) -> io::Result<bool> {
        let later = self.frames_before > 0;
        if tag == replays::TAG_META {
            if later {
                // The old file already sent the title screen. The new one starts back there.
                let meta: serde_json::Value = serde_json::from_slice(payload)?;
                if let Some(n) = meta["lead_in"].as_u64() {
                    self.lead_in = u32::try_from(n).map_err(|_| invalid("bad title length"))?;
                    self.frames_before = self.frames_before.checked_sub(self.lead_in)
                        .ok_or_else(|| invalid("title longer than the run"))?;
                    self.frames = self.lead_in;
                    self.ms_before = meta["session_ms"].as_u64()
                        .and_then(|ms| u32::try_from(ms).ok()).ok_or_else(|| invalid("bad title time"))?;
                }
                return Ok(false);
            }
            // Whoever has the code could join the room.
            let mut meta: serde_json::Value = serde_json::from_slice(payload)?;
            if let Some(fields) = meta.as_object_mut() {
                fields.remove("room");
            }
            *payload = serde_json::to_vec(&meta)?;
        }
        if self.game == Game::Pc {
            return Ok(true);
        }
        match tag {
            replays::TAG_CODES | TAG_CONSOLE_SAVE => return Ok(!later),
            // Watchers go on, so only the last file's would be true. `end` writes one.
            replays::TAG_FOOTER => return Ok(false),
            replays::TAG_FRAMES if payload.len() >= 6 => {
                let start = word(payload, 0);
                let end = start.saturating_add(u32::from(u16::from_le_bytes([payload[4], payload[5]])));
                if end <= self.lead_in {
                    return Ok(false);
                }
                if start < self.lead_in {
                    return Err(invalid("a block crosses New Game"));
                }
                self.frames = end;
                add(payload, 0, self.frames_before);
            }
            replays::TAG_MARKERS => {
                skip_title(payload, self.lead_in, false)?;
                for marker in payload.chunks_exact_mut(12) {
                    add(marker, 0, self.frames_before);
                    if marker[4] == crate::checks::CLOCK {
                        self.ms = word(marker, 8).saturating_add(self.ms_before);
                        add(marker, 8, self.ms_before);
                    }
                }
            }
            replays::TAG_ROOMS => {
                skip_title(payload, self.lead_in, true)?;
                let mut at = 0;
                while at + 16 <= payload.len() {
                    add(payload, at, self.frames_before);
                    if word(payload, at + 4) != 0 {
                        add(payload, at + 4, self.frames_before);
                    }
                    at += 16 + usize::from(payload[at + 14]);
                }
            }
            _ => {}
        }
        Ok(!payload.is_empty())
    }
}

// A chunk can hold records from both sides of the press.
fn skip_title(bytes: &mut Vec<u8>, lead_in: u32, rooms: bool) -> io::Result<()> {
    if lead_in == 0 {
        return Ok(());
    }
    let (mut at, mut kept) = (0, 0);
    while at < bytes.len() {
        let size = if rooms {
            16 + usize::from(*bytes.get(at + 14).ok_or_else(|| invalid("short room"))?)
        } else {
            12
        };
        if at + size > bytes.len() {
            return Err(invalid("short replay record"));
        }
        if word(bytes, at) >= lead_in {
            bytes.copy_within(at..at + size, kept);
            kept += size;
        }
        at += size;
    }
    bytes.truncate(kept);
    Ok(())
}

/// A run to send to watchers.
pub struct Source {
    tail: Tail,
    encoder: Encoder<'static>,
    /// All of it since the run began, for those who missed a part: about half a megabyte an hour.
    sent: Vec<u8>,
    /// How much of it there was at each moment that some was added, for the delay.
    grew: Vec<(Instant, usize)>,
    delay: Duration,
    ended: bool,
}

impl Source {
    pub fn new(game: Game, recording: PathBuf, delay: Duration) -> io::Result<Self> {
        let mut encoder = Encoder::new(9)?;
        encoder.set_parameter(CParameter::WindowLog(WINDOW_LOG))?;
        let (next, file) = (vec![recording], None);
        let tail = Tail { game, next, file, at: 0, lead_in: 0, frames_before: 0, ms_before: 0, frames: 0, ms: 0, first: true };
        Ok(Self { tail, encoder, sent: Vec::new(), grew: Vec::new(), delay, ended: false })
    }

    /// The run goes on in this file: a New Game on GameCube, or the PC game after a reset.
    pub fn goes_on(&mut self, recording: PathBuf) {
        self.tail.next.push(recording);
    }

    /// Takes in what the game has written since the last time.
    pub fn poll(&mut self, now: Instant) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        let mut found = Vec::new();
        while found.len() < MAX_READ {
            let Some((tag, payload)) = self.tail.next_chunk()? else { break };
            put(&mut found, tag, &payload);
        }
        self.add(&found, now)
    }

    /// The run is over, and its game has closed its file.
    pub fn end(&mut self, now: Instant) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        while !self.ended {
            let before = self.sent.len();
            self.poll(now)?;
            if self.sent.len() == before {
                self.ended = true;
            }
        }
        if self.tail.game == Game::GameCube {
            let mut footer = Vec::new();
            let frames = self.tail.frames_before + self.tail.frames;
            put(&mut footer, replays::TAG_FOOTER, &[&frames.to_le_bytes()[..], b"ENDR"].concat());
            self.add(&footer, now)?;
        }
        Ok(())
    }

    /// Nothing more can be read.
    pub fn give_up(&mut self) {
        self.ended = true;
    }

    fn add(&mut self, chunks: &[u8], now: Instant) -> io::Result<()> {
        if chunks.is_empty() {
            return Ok(());
        }
        let mut buffer = [0; 16 << 10];
        let mut input = InBuffer::around(chunks);
        while input.pos() < chunks.len() {
            let mut out = OutBuffer::around(&mut buffer[..]);
            self.encoder.run(&mut input, &mut out)?;
            self.sent.extend_from_slice(out.as_slice());
        }
        loop {
            let mut out = OutBuffer::around(&mut buffer[..]);
            let left = self.encoder.flush(&mut out)?;
            self.sent.extend_from_slice(out.as_slice());
            if left == 0 {
                break;
            }
        }
        self.grew.push((now, self.sent.len()));
        Ok(())
    }

    /// The stream from `from` on, as far as the delay lets watchers have it.
    pub fn since(&self, from: usize, now: Instant) -> &[u8] {
        let old_enough = self.grew.partition_point(|(at, _)| now.saturating_duration_since(*at) >= self.delay);
        let to = old_enough.checked_sub(1).map_or(0, |i| self.grew[i].1);
        self.sent.get(from..to).unwrap_or_default()
    }

    /// How much of the stream watchers can have.
    pub fn ready(&self, now: Instant) -> usize {
        self.since(0, now).len()
    }

    /// Everybody can have all of it.
    pub fn done(&self, now: Instant) -> bool {
        self.ended && self.ready(now) == self.sent.len()
    }
}

enum Writing {
    GameCube(File),
    Pc(pc_replays::Writer),
}

/// Writes the recordings of a run that someone else is playing.
pub struct Sink {
    folder: PathBuf,
    decoder: Decoder<'static>,
    game: Game,
    /// How much of the stream it has.
    at: usize,
    pending: Vec<u8>,
    file: Option<Writing>,
    written: u64,
    /// Its recordings so far. Each is a game that started, so the first of them is on the way.
    pub parts: Vec<PathBuf>,
    /// How many of them have a frame to play.
    pub playable: usize,
}

impl Sink {
    pub fn new(game: Game, folder: &Path) -> io::Result<Self> {
        let mut decoder = Decoder::new()?;
        decoder.set_parameter(DParameter::WindowLogMax(WINDOW_LOG))?;
        let (file, written) = (None, 0);
        Ok(Self { folder: folder.into(), decoder, game, at: 0, pending: Vec::new(), file, written, parts: Vec::new(), playable: 0 })
    }

    /// Where to ask for the stream from.
    pub fn at(&self) -> usize {
        self.at
    }

    /// A piece of the stream that begins at `from`. What it has already is skipped, and it doesn't take one
    /// that comes too early: false, and `at` says what it needs.
    pub fn take(&mut self, from: usize, piece: &[u8]) -> io::Result<bool> {
        let Some(known) = self.at.checked_sub(from) else { return Ok(false) };
        // The decoder takes nothing new, several times over, for a broken stream.
        let Some(piece) = piece.get(known..).filter(|piece| !piece.is_empty()) else { return Ok(true) };
        self.at += piece.len();
        let mut buffer = [0; 16 << 10];
        let mut input = InBuffer::around(piece);
        loop {
            let mut out = OutBuffer::around(&mut buffer[..]);
            self.decoder.run(&mut input, &mut out)?;
            let got = out.as_slice();
            self.pending.extend_from_slice(got);
            let full = got.len() == buffer.len();
            self.write_whole()?;
            if input.pos() == piece.len() && !full {
                return Ok(true);
            }
        }
    }

    fn write_whole(&mut self) -> io::Result<()> {
        let pending = std::mem::take(&mut self.pending);
        let mut rest = &pending[..];
        while rest.len() >= CHUNK_HEAD as usize {
            let (tag, len) = (rest[0], word(rest, 1));
            if len > MAX_CHUNK {
                return Err(invalid("a chunk of the run is too large"));
            }
            let end = CHUNK_HEAD as usize + len as usize;
            let Some(chunk) = rest.get(CHUNK_HEAD as usize..end) else { break };
            self.write(tag, chunk)?;
            rest = &rest[end..];
        }
        self.pending = rest.to_vec();
        Ok(())
    }

    fn write(&mut self, tag: u8, payload: &[u8]) -> io::Result<()> {
        self.written += CHUNK_HEAD + payload.len() as u64;
        if self.written > MAX_WRITTEN || self.parts.len() > 10_000 {
            return Err(invalid("the run is too long to watch"));
        }
        if tag == TAG_PART {
            if payload != [self.game as u8] {
                return Err(invalid("the run is of another game"));
            }
            let extension = if self.game == Game::Pc { pc_replays::EXTENSION } else { replays::EXTENSION };
            let path = self.folder.join(format!("{}.{extension}", self.parts.len() + 1));
            let mut file = File::create(&path)?;
            self.file = Some(match self.game {
                Game::Pc => Writing::Pc(pc_replays::Writer::new(file)?),
                Game::GameCube => {
                    replays::write_header(&mut file)?;
                    Writing::GameCube(file)
                }
            });
            self.parts.push(path);
            return Ok(());
        }
        // It comes from a stranger, whatever the other end is meant to leave out.
        if !self.game.passes(tag) {
            return Err(invalid("the run has something in it that watchers don't take"));
        }
        // The game starts with it, so it's only good before the first frame.
        let begun = self.playable == self.parts.len();
        if self.game == Game::GameCube && tag == TAG_CONSOLE_SAVE && (begun || Card::from_chunk(payload).is_none()) {
            return Err(invalid("the run has a memory card that watchers don't take"));
        }
        if tag == replays::TAG_FRAMES {
            self.playable = self.parts.len();
        }
        match &mut self.file {
            Some(Writing::Pc(file)) => file.chunk(tag, payload),
            Some(Writing::GameCube(file)) => replays::write_chunk(file, tag, payload),
            None => Err(invalid("the run doesn't begin with a recording")),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use super::*;

    const NOW: Duration = Duration::ZERO;

    pub(crate) fn chunks(path: &Path, sum: usize) -> Vec<(u8, Vec<u8>)> {
        let bytes = fs::read(path).unwrap();
        let mut rest = &bytes[HEADER as usize..];
        let mut found = Vec::new();
        while rest.len() > CHUNK_HEAD as usize {
            let end = 5 + word(rest, 1) as usize;
            found.push((rest[0], rest[5..end].to_vec()));
            rest = &rest[end + sum..];
        }
        found
    }

    /// A PC recording of `seconds`, with a state in it.
    pub(crate) fn pc_recording(folder: &Path, name: &str, seconds: u32) -> PathBuf {
        let path = folder.join(name);
        let mut file = pc_replays::Writer::new(File::create(&path).unwrap()).unwrap();
        file.chunk(pc_replays::TAG_META, br#"{"game":"pc-jp-1.0","room":"KDRT","me":"Ada"}"#).unwrap();
        for second in 0..seconds {
            let mut frames = (second * 60 + 1).to_le_bytes().to_vec();
            frames.extend([60, 0, 0, 0]);
            frames.extend((0..240).map(|i| (i * second) as u8));
            file.chunk(pc_replays::TAG_FRAMES, &frames).unwrap();
            if second == 1 {
                file.chunk(6, &vec![7; 3 << 20]).unwrap();
            }
        }
        file.chunk(pc_replays::TAG_FOOTER, b"footer").unwrap();
        path
    }

    fn pads(path: &Path, sum: usize) -> Vec<Vec<u8>> {
        chunks(path, sum).into_iter().filter(|(tag, _)| *tag == 3).map(|(_, data)| data).collect()
    }

    #[test]
    fn a_pc_run_arrives_as_it_is_written_through_drops_and_a_reset() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let whole = [pc_recording(folder, "a", 20), pc_recording(folder, "b", 5)];
        let growing = [folder.join("1"), folder.join("2")];
        let now = Instant::now();
        let mut source = Source::new(Game::Pc, growing[0].clone(), NOW).unwrap();
        source.goes_on(growing[1].clone());
        fs::create_dir(folder.join("watcher")).unwrap();
        let mut sink = Sink::new(Game::Pc, &folder.join("watcher")).unwrap();
        for (from, to) in whole.iter().zip(&growing) {
            let bytes = fs::read(from).unwrap();
            let mut file = File::create(to).unwrap();
            // Pieces that end anywhere, as a reader sees a file that's being written.
            for (i, piece) in bytes.chunks(1_237).enumerate() {
                file.write_all(piece).unwrap();
                source.poll(now).unwrap();
                match i % 5 {
                    // Lost, so the next one comes too early and is asked for again.
                    0 => {
                        let end = source.since(0, now).len();
                        assert!(sink.at() == end || !sink.take(end, b"later").unwrap());
                    }
                    // Comes twice in part.
                    1 => {
                        let from = sink.at() / 2;
                        assert!(sink.take(from, source.since(from, now)).unwrap());
                    }
                    _ => assert!(sink.take(sink.at(), source.since(sink.at(), now)).unwrap()),
                }
            }
        }
        source.end(now).unwrap();
        assert!(source.done(now));
        assert!(sink.take(sink.at(), source.since(sink.at(), now)).unwrap());
        assert_eq!(sink.parts.len(), 2);
        for (whole, part) in whole.iter().zip(&sink.parts) {
            let expected: Vec<_> = chunks(whole, 4).into_iter().filter(|(tag, _)| *tag != 6).collect();
            let got = chunks(part, 4);
            assert_eq!(got[1..], expected[1..]);
            let meta = String::from_utf8(got[0].1.clone()).unwrap();
            assert!(meta.contains("Ada") && !meta.contains("KDRT"), "{meta}");
        }
        // Without the states it is small.
        assert!(source.sent.len() < 50_000, "{}", source.sent.len());
    }

    #[test]
    fn a_recording_that_was_packed_before_it_was_read_arrives_whole() {
        let temp = tempfile::tempdir().unwrap();
        let recordings = [pc_recording(temp.path(), "a", 20), pc_recording(temp.path(), "b", 5)];
        let expected = recordings.each_ref().map(|path| pads(path, 4));
        let now = Instant::now();
        let mut source = Source::new(Game::Pc, recordings[0].clone(), NOW).unwrap();
        // The first is open when its game closes, and the next one isn't yet.
        source.poll(now).unwrap();
        source.goes_on(recordings[1].clone());
        recordings.iter().for_each(|path| pc_replays::pack(path).unwrap());
        assert_eq!(fs::read(&recordings[1]).unwrap()[4], 5);
        source.end(now).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let mut sink = Sink::new(Game::Pc, folder.path()).unwrap();
        assert!(sink.take(0, source.since(0, now)).unwrap());
        assert_eq!(sink.parts.iter().map(|path| pads(path, 4)).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_gamecube_run_goes_on_through_a_new_game() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let record = |name: &str, seconds: u32| {
            let path = folder.join(name);
            let mut file = File::create(&path).unwrap();
            replays::write_header(&mut file).unwrap();
            replays::write_chunk(&mut file, replays::TAG_META, br#"{"room":"KDRT"}"#).unwrap();
            replays::write_chunk(&mut file, 6, &[7; 9000]).unwrap();
            for second in 0..seconds {
                let frames = [&(second * 60).to_le_bytes()[..], &[60, 0, 2, 0, second as u8]].concat();
                replays::write_chunk(&mut file, replays::TAG_FRAMES, &frames).unwrap();
            }
            let clock = [&(seconds * 60 - 1).to_le_bytes()[..], &[crate::checks::CLOCK, 1, 0, 0], &(seconds * 1000).to_le_bytes()];
            replays::write_chunk(&mut file, replays::TAG_MARKERS, &clock.concat()).unwrap();
            let room = |end: u32| [&60u32.to_le_bytes()[..], &end.to_le_bytes(), &[0; 4], &[1, 0, 2, 0], b"ab"].concat();
            replays::write_chunk(&mut file, replays::TAG_ROOMS, &[room(100), room(0)].concat()).unwrap();
            replays::write_chunk(&mut file, replays::TAG_FOOTER, b"\0\0\0\0ENDR").unwrap();
            path
        };
        let now = Instant::now();
        let mut source = Source::new(Game::GameCube, record("1", 3), NOW).unwrap();
        source.poll(now).unwrap();
        source.goes_on(record("2", 2));
        source.goes_on(record("3", 1));
        source.end(now).unwrap();
        let mut sink = Sink::new(Game::GameCube, folder).unwrap();
        assert!(sink.take(0, source.since(0, now)).unwrap());
        let [path] = &sink.parts[..] else { panic!("{:?}", sink.parts) };
        let firsts: Vec<_> = pads(path, 0).iter().map(|data| word(data, 0)).collect();
        assert_eq!(firsts, [0, 60, 120, 180, 240, 300]);
        let found = chunks(path, 0);
        let of = |tag: u8| found.iter().filter(|(t, _)| *t == tag).map(|(_, data)| &data[..]).collect::<Vec<_>>();
        assert_eq!(of(replays::TAG_META), [b"{}"]);
        assert_eq!(of(6), [b""; 0]);
        let clocks: Vec<_> = of(replays::TAG_MARKERS).iter().map(|m| (word(m, 0), word(m, 8))).collect();
        assert_eq!(clocks, [(179, 3000), (299, 5000), (359, 6000)]);
        let rooms: Vec<_> = of(replays::TAG_ROOMS).iter().map(|r| (word(r, 0), word(r, 4), word(r, 18), word(r, 22))).collect();
        assert_eq!(rooms, [(60, 100, 60, 0), (240, 280, 240, 0), (360, 400, 360, 0)]);
        assert_eq!(of(replays::TAG_FOOTER), [[&360u32.to_le_bytes()[..], b"ENDR"].concat()]);
    }

    #[test]
    fn repeating_the_title_screen_does_not_change_the_live_run() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let record = |name: &str, start: u32, end: u32| {
            let path = folder.join(name);
            let mut file = File::create(&path).unwrap();
            replays::write_header(&mut file).unwrap();
            let meta = if start == 0 { "{}" } else { r#"{"lead_in":60,"session_ms":1017}"# };
            replays::write_chunk(&mut file, replays::TAG_META, meta.as_bytes()).unwrap();
            let mut markers = Vec::new();
            let mut rooms = Vec::new();
            for n in start..end {
                let frame = (n - start) * 60;
                let frames = [&frame.to_le_bytes()[..], &[60, 0, 2, 0, n as u8]].concat();
                replays::write_chunk(&mut file, replays::TAG_FRAMES, &frames).unwrap();
                let ms = (n - start) * 1017;
                markers.extend_from_slice(&[&frame.to_le_bytes()[..], &[crate::checks::CLOCK, 1, 0, 0], &ms.to_le_bytes()].concat());
                markers.extend_from_slice(&[&frame.to_le_bytes()[..], &[1, 0, 0, 0], &n.to_le_bytes()].concat());
                rooms.extend_from_slice(&[&frame.to_le_bytes()[..], &(frame + 10).to_le_bytes(), &[0; 4], &[1, 0, 1, 0, b'a']].concat());
            }
            replays::write_chunk(&mut file, replays::TAG_MARKERS, &markers).unwrap();
            replays::write_chunk(&mut file, replays::TAG_ROOMS, &rooms).unwrap();
            path
        };
        let watch = |first, second: Option<PathBuf>| {
            let now = Instant::now();
            let mut source = Source::new(Game::GameCube, first, NOW).unwrap();
            if let Some(path) = second {
                source.goes_on(path);
            }
            source.end(now).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let mut sink = Sink::new(Game::GameCube, dir.path()).unwrap();
            assert!(sink.take(0, source.since(0, now)).unwrap());
            let got = chunks(&sink.parts[0], 0);
            [replays::TAG_FRAMES, replays::TAG_MARKERS, replays::TAG_ROOMS, replays::TAG_FOOTER]
                .map(|tag| got.iter().filter(|(t, _)| *t == tag).flat_map(|(_, data)| data.iter().copied()).collect::<Vec<_>>())
        };
        assert_eq!(watch(record("whole", 0, 4), None),
                   watch(record("first", 0, 2), Some(record("second", 1, 4))));
    }

    #[test]
    fn the_delay_holds_the_run_back() {
        let temp = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut source = Source::new(Game::Pc, pc_recording(temp.path(), "a", 2), Duration::from_secs(60)).unwrap();
        source.poll(start).unwrap();
        source.end(after(30)).unwrap();
        assert!(source.since(0, after(59)).is_empty());
        assert!(!source.done(after(59)));
        assert!(!source.since(0, after(60)).is_empty());
        assert!(source.done(after(90)));
        assert!(source.since(usize::MAX, after(90)).is_empty());
    }

    #[test]
    fn a_watcher_takes_no_state_from_a_stranger() {
        for (game, bad) in [(Game::Pc, vec![6]), (Game::GameCube, vec![5, 6, 0x43, 0x44])] {
            for tag in bad {
                let temp = tempfile::tempdir().unwrap();
                let mut source = Source::new(game, temp.path().join("none"), NOW).unwrap();
                let mut stream = Vec::new();
                put(&mut stream, TAG_PART, &[game as u8]);
                put(&mut stream, tag, b"state");
                source.add(&stream, Instant::now()).unwrap();
                let mut sink = Sink::new(game, temp.path()).unwrap();
                assert!(sink.take(0, &source.sent).is_err(), "{game:?} {tag}");
            }
        }
        let temp = tempfile::tempdir().unwrap();
        assert!(Sink::new(Game::Pc, temp.path()).unwrap().take(0, b"not a stream at all").is_err());

        // A memory card is fine, but only before the game has started.
        let card = crate::start_saves::free_play_card().chunk();
        for late in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let mut source = Source::new(Game::GameCube, temp.path().join("none"), NOW).unwrap();
            let mut stream = Vec::new();
            put(&mut stream, TAG_PART, &[0]);
            if late {
                put(&mut stream, replays::TAG_FRAMES, &[0; 8]);
            }
            put(&mut stream, TAG_CONSOLE_SAVE, &card);
            source.add(&stream, Instant::now()).unwrap();
            assert_eq!(Sink::new(Game::GameCube, temp.path()).unwrap().take(0, &source.sent).is_err(), late);
        }
    }
}
