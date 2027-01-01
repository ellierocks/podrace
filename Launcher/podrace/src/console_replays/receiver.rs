// SPDX-License-Identifier: GPL-2.0-or-later
//! Reading a recording as it comes, in pieces of any size. A file from a card is read the same way.

use super::{chapters, events, gci_count, half, word, Block, ConsoleSave, Run, ScanItem, Splitter};
use crate::codes;
use super::{CARD_FLAG_LOAD_TEST, CARD_FLAG_PROBED, LIMIT, MAX_CODE_SECTORS, MAX_SAVE_SECTORS, SECTOR};
use sha2::{Digest, Sha256};
use std::{io, path::Path};

/// Why a recording gives no more steps. Waiting for more of it is none of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    /// The player stopped it.
    Stopped,
    /// Its space on the card is used up.
    Full,
    /// It has the steps that were asked for.
    Enough,
    /// What came next isn't a block of this recording: unused space, a torn sector or damage.
    Damaged,
    /// A later block came, so at least one is missing.
    Gap,
    /// An earlier block came again, and not as it was.
    Conflict,
}

enum Stage {
    Header,
    Saves,
    /// The Gecko codes that were on, which only a recording from a Wii can have.
    Codes,
    Blocks,
    /// The header, the saves or the codes were wrong, so nothing after them counts.
    Failed(&'static str),
}

/// Takes the header, the starting saves, the codes and the blocks in order, and keeps only what is whole and
/// follows on. It never makes up a step: after a gap or damage it takes nothing more.
pub(super) struct Receiver {
    stage: Stage,
    /// The start of a sector, or of the saves, whose rest hasn't come.
    partial: Vec<u8>,
    run: Run,
    /// From the header: the sectors reserved, those with saves, and the saves' length.
    sectors: u32,
    save_sectors: u32,
    save_bytes: usize,
    /// And those with codes after the saves, and the codes' length.
    code_sectors: u32,
    code_bytes: usize,
    probed: bool,
    blocks: u32,
    hash: Sha256,
    splitter: Splitter,
    /// The step to stop at.
    until: u32,
    ended: Option<End>,
    /// Each block's checksum, if blocks may come again.
    sent: Option<Vec<u32>>,
    repeats: u32,
}

impl Receiver {
    /// Reads up to the step `until`.
    pub fn until(until: u32) -> Self {
        Self {
            stage: Stage::Header,
            partial: Vec::new(),
            run: Run { level: -1, ..Default::default() },
            sectors: 0,
            save_sectors: 0,
            save_bytes: 0,
            code_sectors: 0,
            code_bytes: 0,
            probed: false,
            blocks: 0,
            hash: Sha256::new(),
            splitter: Splitter::default(),
            until,
            ended: None,
            sent: None,
            repeats: 0,
        }
    }

    /// For a console that sends its recording. A block that comes again as it was is left out, so a
    /// sender may repeat what it isn't sure arrived. Nothing listens for a console yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn live() -> Self {
        Self { sent: Some(Vec::new()), ..Self::until(u32::MAX) }
    }

    /// The steps it has, all of them in order from the first.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn frames(&self) -> u32 {
        self.run.frames
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn blocks(&self) -> u32 {
        self.blocks
    }

    /// The blocks that came again and were left out.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn repeats(&self) -> u32 {
        self.repeats
    }

    /// None while more may come.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn ended(&self) -> Option<End> {
        self.ended
    }

    /// Takes the next bytes, however they were cut, and shows `visit` each part that they complete.
    /// An error means the header or the saves are wrong, or `visit` failed.
    pub fn push(
        &mut self,
        mut bytes: &[u8],
        visit: &mut impl FnMut(ScanItem<'_>) -> io::Result<()>,
    ) -> io::Result<Option<End>> {
        loop {
            let want = match self.stage {
                Stage::Failed(why) => return Err(io::Error::other(why)),
                Stage::Header => SECTOR,
                Stage::Saves => self.save_sectors as usize * SECTOR,
                Stage::Codes => self.code_sectors as usize * SECTOR,
                Stage::Blocks => {
                    if self.ended.is_none() && self.blocks >= self.sectors - 1 - self.save_sectors - self.code_sectors {
                        self.ended = Some(End::Full);
                    }
                    if self.ended.is_none() && self.run.frames >= self.until {
                        self.ended = Some(End::Enough);
                    }
                    if self.ended.is_some() {
                        return Ok(self.ended);
                    }
                    SECTOR
                }
            };
            let take = (want - self.partial.len()).min(bytes.len());
            self.partial.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.partial.len() < want {
                return Ok(None);
            }
            let mut whole = std::mem::take(&mut self.partial);
            let taken = match self.stage {
                Stage::Header => self.header(whole.as_slice().try_into().unwrap(), visit),
                Stage::Saves => self.saves(&whole, visit),
                Stage::Codes => self.codes(&whole, visit),
                _ => self.block(whole.as_slice().try_into().unwrap(), visit),
            };
            whole.clear();
            self.partial = whole;
            taken?;
        }
    }

    fn fail<T>(&mut self, why: &'static str) -> io::Result<T> {
        self.stage = Stage::Failed(why);
        Err(io::Error::new(io::ErrorKind::InvalidData, why))
    }

    fn header(&mut self, b: &Block, visit: &mut impl FnMut(ScanItem<'_>) -> io::Result<()>) -> io::Result<()> {
        let sectors = word(b, 12);
        if &b[..4] != b"PRG1"
            || !(2..=LIMIT).contains(&sectors)
            || word(b, 4) == 0
            || &b[32..40] != b"GL5E4F\0\0"
        {
            return self.fail("Unknown console replay header");
        }
        let card_mbits = half(b, 40);
        let save_sectors = u32::from(half(b, 42));
        let save_bytes = word(b, 44) as usize;
        if save_sectors > MAX_SAVE_SECTORS || 1 + save_sectors >= sectors {
            return self.fail("Invalid console save header");
        }
        if save_sectors == 0 {
            if save_bytes != 0 {
                return self.fail("Invalid console save length");
            }
        } else if card_mbits == 0 || save_bytes == 0 || save_bytes.div_ceil(SECTOR) != save_sectors as usize {
            return self.fail("Invalid console save header");
        }
        // Zero in every recording from before a console could run codes.
        let code_sectors = u32::from(half(b, 64));
        let code_bytes = word(b, 68) as usize;
        if code_sectors > MAX_CODE_SECTORS
            || 1 + save_sectors + code_sectors >= sectors
            || code_bytes.div_ceil(SECTOR) != code_sectors as usize
        {
            return self.fail("Invalid console codes header");
        }
        (self.sectors, self.save_sectors, self.save_bytes) = (sectors, save_sectors, save_bytes);
        (self.code_sectors, self.code_bytes) = (code_sectors, code_bytes);
        self.probed = word(b, 48) & CARD_FLAG_PROBED != 0;
        self.run.load_test = word(b, 48) & CARD_FLAG_LOAD_TEST != 0;
        self.run.started = word(b, 8).into();
        self.run.number = word(b, 4);
        self.run.card_mbits = card_mbits;
        self.hash.update(b);
        self.stage = Stage::Saves;
        visit(ScanItem::Header(b))
    }

    /// The sectors with the saves, which are none for a recording without any.
    fn saves(&mut self, raw: &[u8], visit: &mut impl FnMut(ScanItem<'_>) -> io::Result<()>) -> io::Result<()> {
        self.hash.update(raw);
        let gci = raw[..self.save_bytes].to_vec();
        let Some(count) = gci_count(&gci) else {
            return self.fail("Damaged console starting save data");
        };
        self.run.save_count = count;
        self.stage = Stage::Codes;
        if self.probed || self.run.card_mbits != 0 || self.save_sectors != 0 {
            visit(ScanItem::Save(&ConsoleSave { card_mbits: self.run.card_mbits, gci }))?;
        }
        Ok(())
    }

    /// The sectors with the codes that were on, as a codes.ini. None for most recordings.
    fn codes(&mut self, raw: &[u8], visit: &mut impl FnMut(ScanItem<'_>) -> io::Result<()>) -> io::Result<()> {
        self.stage = Stage::Blocks;
        if raw.is_empty() {
            return Ok(());
        }
        self.hash.update(raw);
        let Ok(text) = std::str::from_utf8(&raw[..self.code_bytes]) else {
            return self.fail("Damaged console codes");
        };
        self.run.codes = true;
        self.run.code_names = codes::parse(text).into_iter().filter(|c| c.enabled).map(|c| c.name).collect();
        visit(ScanItem::Codes(text))
    }

    fn block(&mut self, b: &Block, visit: &mut impl FnMut(ScanItem<'_>) -> io::Result<()>) -> io::Result<()> {
        let (seq, boot, length, crc) = (word(b, 8), word(b, 16), word(b, 496), word(b, 508));
        let ours = &b[..4] == b"PAD1" && word(b, 4) == self.run.number && crc32fast::hash(&b[..508]) == crc;
        if ours && seq < self.blocks {
            if self.sent.as_ref().is_some_and(|sent| sent[seq as usize] == crc) {
                self.repeats += 1;
            } else {
                self.ended = Some(End::Conflict);
            }
            return Ok(());
        }
        if ours && seq > self.blocks {
            self.ended = Some(End::Gap);
            return Ok(());
        }
        let follows = ours
            && b[47] & !5 == 2 // 1 ends the run, 4 is without title movies
            && word(b, 12) == self.run.frames
            && (1..=250).contains(&length)
            && (self.run.resets..=self.run.resets + 1).contains(&boot);
        let Some(events) = follows.then(|| events(b)).flatten() else {
            self.ended = Some(End::Damaged);
            return Ok(());
        };
        self.run.resets = boot;
        for event in &events {
            let level = i32::from(event.step[0] as i8);
            if chapters::name(level).is_some()
                || (chapters::name(self.run.level).is_none() && (level == 123 || self.run.level < 0))
            {
                self.run.level = level;
            }
        }
        self.splitter.add_events(b, &events);
        self.run.frames += length;
        self.hash.update(b);
        self.blocks += 1;
        if let Some(sent) = &mut self.sent {
            sent.push(crc);
        }
        visit(ScanItem::Block(b, &events))?;
        self.run.finished = b[47] & 1 != 0;
        if self.run.finished {
            self.ended = Some(End::Stopped);
        }
        Ok(())
    }

    /// What it has, when no more will come. The start of a sector that never came whole is left out.
    pub fn finish(mut self, path: &Path) -> io::Result<Run> {
        match self.stage {
            Stage::Failed(why) => return Err(io::Error::other(why)),
            Stage::Header | Stage::Saves | Stage::Codes => {
                // As when a file ends there.
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "failed to fill whole buffer"));
            }
            Stage::Blocks => {}
        }
        if self.run.frames == 0 {
            // Something is there, or the console was stopped before the game's first step.
            let kind = if self.ended.is_some() { io::ErrorKind::InvalidData } else { io::ErrorKind::UnexpectedEof };
            return Err(io::Error::new(kind, "No intact console frames"));
        }
        self.run.path = path.into();
        self.run.id = format!("{:x}", self.hash.finalize());
        self.run.length = self.splitter.time.ms(self.run.frames);
        self.run.attempts = if self.run.load_test { Vec::new() } else { self.splitter.finish() };
        Ok(self.run)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::*;
    use super::super::{read, scan, start_file, Chunks, Attempt};
    use super::*;
    use std::fs;

    /// Every part of a recording that a reader is shown, as bytes.
    fn part(item: ScanItem<'_>) -> Vec<u8> {
        match item {
            ScanItem::Header(b) => [b"H".as_slice(), b].concat(),
            ScanItem::Save(save) => [b"S".as_slice(), &save.card_mbits.to_be_bytes(), &save.gci].concat(),
            ScanItem::Codes(text) => [b"C".as_slice(), text.as_bytes()].concat(),
            ScanItem::Block(b, _) => [b"B".as_slice(), b].concat(),
        }
    }

    /// What reading gives, to compare: the run, its parts, and the replay made of them.
    #[derive(Debug, PartialEq)]
    struct Read {
        id: String,
        place: (u64, u32, u32, u32, i32, bool, u16, u8),
        attempts: Vec<Attempt>,
        parts: Vec<Vec<u8>>,
        replay: Vec<u8>,
    }

    fn result(run: Run, parts: Vec<Vec<u8>>, replay: Vec<u8>) -> Read {
        let place = (
            run.started,
            run.number,
            run.frames,
            run.resets,
            run.level,
            run.finished,
            run.card_mbits,
            run.save_count,
        );
        Read { id: run.id, place, attempts: run.attempts, parts, replay }
    }

    /// The file, read at once as a card's is.
    fn whole(bytes: &[u8]) -> io::Result<Read> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.podrace");
        fs::write(&path, bytes).unwrap();
        let mut parts = Vec::new();
        let mut chunks = Chunks::new(Vec::new())?;
        let run = scan(&path, u32::MAX, |item| {
            parts.push(part(item));
            chunks.add(item)
        })?;
        assert_eq!(run.id, read(&path)?.id);
        Ok(result(run, parts, chunks.finish()?))
    }

    /// The same bytes in `pieces`, with whatever `receiver` already has.
    fn fed<'a>(mut receiver: Receiver, pieces: impl IntoIterator<Item = &'a [u8]>) -> (io::Result<Read>, Option<End>) {
        let mut parts = Vec::new();
        let mut chunks = Chunks::new(Vec::new()).unwrap();
        for piece in pieces {
            let pushed = receiver.push(piece, &mut |item| {
                parts.push(part(item));
                chunks.add(item)
            });
            match pushed {
                Err(error) => return (Err(error), None),
                Ok(end) => assert_eq!(end, receiver.ended()),
            }
        }
        let end = receiver.ended();
        let run = receiver.finish(Path::new(""));
        (run.and_then(|run| Ok(result(run, parts, chunks.finish()?))), end)
    }

    fn cut(bytes: &[u8], mut sizes: impl FnMut() -> usize) -> Vec<&[u8]> {
        let mut rest = bytes;
        let mut pieces = Vec::new();
        while !rest.is_empty() {
            let (piece, after) = rest.split_at(sizes().clamp(1, rest.len()));
            pieces.push(piece);
            rest = after;
        }
        pieces
    }

    fn sign(bytes: &mut [u8], sector: usize) {
        let b = &mut bytes[sector * SECTOR..][..SECTOR];
        let crc = crc32fast::hash(&b[..508]);
        b[508..].copy_from_slice(&crc.to_be_bytes());
    }

    /// A session as `write_session` makes it, and the same after saves on a card of `mbits`.
    fn recording(scenes: &[Scene], mbits: u16, gci: &[u8]) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.podrace");
        write_session(&path, scenes);
        let mut bytes = fs::read(&path).unwrap();
        let sectors = gci.len().div_ceil(SECTOR);
        bytes[40..42].copy_from_slice(&mbits.to_be_bytes());
        bytes[42..44].copy_from_slice(&(sectors as u16).to_be_bytes());
        bytes[44..48].copy_from_slice(&(gci.len() as u32).to_be_bytes());
        bytes[48..52].copy_from_slice(&CARD_FLAG_PROBED.to_be_bytes());
        let mut padded = gci.to_vec();
        padded.resize(sectors * SECTOR, 0);
        bytes.splice(SECTOR..SECTOR, padded);
        bytes
    }

    /// Where the blocks start, after the header and the saves.
    pub(in super::super) fn start(bytes: &[u8]) -> usize {
        SECTOR * (1 + usize::from(u16::from_be_bytes([bytes[42], bytes[43]])))
    }

    /// Three attempts: one given up, one that saves and is reset and loaded, and one after it. 27 blocks
    /// of 100 steps.
    pub(in super::super) fn long_session() -> Vec<Scene> {
        let kamino: &[(i8, i8, u8)] = &[(123, -1, IDLE), (52, -1, IDLE)];
        session(&[&[&NEW_GAME, EARLY], &[&NEW_GAME, VADER], &[&LOAD_GAME, kamino], &[&NEW_GAME, EARLY]])
    }

    pub(in super::super) fn with_saves() -> Vec<u8> {
        let mut gci = make_gci(b"GL5E", "FILE_V6", 2, 0x5a);
        gci.extend(make_gci(b"GL5E", "FILE_V7", 1, 0x7a));
        recording(&long_session(), 16, &gci)
    }

    #[test]
    fn pieces_of_any_size_give_what_the_whole_file_does() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.podrace");
        fixture(&old);
        // One from before saves were kept, a blank card, no card, and a card with two saves.
        let recordings =
            [fs::read(&old).unwrap(), recording(&long_session(), 16, &[]), recording(&long_session(), 0, &[]), with_saves()];
        for bytes in &recordings {
            let card = whole(bytes).unwrap();
            // Its sectors are all there, as they were.
            let kept: Vec<_> = card.parts.iter().filter(|part| part[0] != b'S').map(|part| &part[1..]).collect();
            assert_eq!(kept.concat(), [&bytes[..SECTOR], &bytes[start(bytes)..]].concat());
            for size in [1, 7, 511, 512, 513, 4096, bytes.len()] {
                let (read, end) = fed(Receiver::live(), cut(bytes, || size));
                assert_eq!((read.unwrap(), end), (whole(bytes).unwrap(), Some(End::Stopped)), "{size}");
            }
            let mut rng = fastrand::Rng::with_seed(bytes.len() as u64);
            for _ in 0..20 {
                let (read, _) = fed(Receiver::live(), cut(bytes, || rng.usize(1..1500)));
                assert_eq!(read.unwrap(), card);
            }
        }
        // The saves, the save and reset, and the attempts are what they are from the card.
        let card = whole(&recordings[3]).unwrap();
        assert_eq!((card.place.2, card.place.3, card.place.6, card.place.7), (2700, 3, 16, 2));
        let attempts: Vec<_> = card.attempts.iter().map(|a| (a.start, a.end, a.resets, a.boot)).collect();
        assert_eq!(attempts, [(0, 600, 0, Some(0)), (600, 2100, 1, Some(600)), (2100, 2700, 0, None)]);
    }

    #[test]
    fn waiting_is_not_the_end_and_a_cut_off_tail_is_left_out() {
        let bytes = with_saves();
        let blocks = start(&bytes);
        let card = whole(&bytes).unwrap();
        // Ten blocks and most of the next. However long the rest takes, it is only waited for.
        let mut receiver = Receiver::live();
        let (first, rest) = bytes.split_at(blocks + 10 * SECTOR + 500);
        assert_eq!(receiver.push(first, &mut |_| Ok(())).unwrap(), None);
        assert_eq!((receiver.frames(), receiver.blocks(), receiver.ended()), (1000, 10, None));
        assert_eq!(receiver.push(&[], &mut |_| Ok(())).unwrap(), None);
        assert_eq!(fed(receiver, [rest]).0.unwrap().place, card.place);

        // If it never comes, the recording is what a card pulled out then would have.
        let (read, end) = fed(Receiver::live(), [first]);
        let read = read.unwrap();
        assert_eq!((&read, end), (&whole(&bytes[..blocks + 10 * SECTOR]).unwrap(), None));
        assert_eq!((read.place.2, read.place.5), (1000, false));
        assert_eq!(read.parts[..], card.parts[..12]);
        assert_eq!(read.attempts.last().unwrap().end, 1000);

        // Without all of the header and the saves there is nothing to play, as from a card.
        for size in [0, 100, SECTOR, blocks - 1] {
            let (read, _) = fed(Receiver::live(), [&bytes[..size]]);
            assert_eq!(read.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
            assert_eq!(whole(&bytes[..size]).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        }
        assert!(fed(Receiver::live(), [&bytes[..blocks]]).0.is_err());
    }

    #[test]
    fn a_gap_or_damage_ends_it_there_and_nothing_is_made_up() {
        let bytes = with_saves();
        let blocks = start(&bytes);
        let at = blocks + 10 * SECTOR;
        let before = whole(&bytes[..at]).unwrap();

        // A block is lost. Those after it are good, and none of them is taken.
        let gap = [&bytes[..at], &bytes[at + SECTOR..]].concat();
        let (read, end) = fed(Receiver::live(), cut(&gap, || 700));
        assert_eq!((read.unwrap(), end), (whole(&gap).unwrap(), Some(End::Gap)));
        assert_eq!(whole(&gap).unwrap(), before);
        // Nor does the lost one count once it has been passed over.
        let late = [&gap[..], &bytes[at..at + SECTOR]].concat();
        assert_eq!(fed(Receiver::live(), [&late[..]]).0.unwrap(), before);

        // One bit is wrong, or a sector was torn, or it is another recording's.
        let mut flipped = bytes.clone();
        flipped[at + 100] ^= 1;
        let mut torn = bytes.clone();
        torn[at + 256..at + SECTOR].fill(0);
        let mut other = bytes.clone();
        other[at + 7] ^= 1;
        sign(&mut other, at / SECTOR);
        // Its steps don't follow on, though it is in its place.
        let mut skipped = bytes.clone();
        skipped[at + 12..at + 16].copy_from_slice(&1001u32.to_be_bytes());
        sign(&mut skipped, at / SECTOR);
        for damaged in [flipped, torn, other, skipped] {
            let (read, end) = fed(Receiver::live(), cut(&damaged, || 300));
            assert_eq!((read.unwrap(), end), (whole(&damaged).unwrap(), Some(End::Damaged)));
            assert_eq!(whole(&damaged).unwrap(), before);
        }

        // Damage in the saves is an error, since the game would start from something else.
        let mut saves = bytes.clone();
        saves[SECTOR] = b'X';
        for mut receiver in [Receiver::live(), Receiver::until(u32::MAX)] {
            assert!(receiver.push(&saves[..blocks], &mut |_| Ok(())).is_err());
            assert!(receiver.push(&saves[blocks..], &mut |_| Ok(())).is_err());
            assert!(receiver.finish(Path::new("")).is_err());
        }
        assert!(whole(&saves).is_err());
    }

    #[test]
    fn a_block_sent_again_is_left_out_unless_it_changed() {
        let bytes = with_saves();
        let blocks = start(&bytes);
        let at = blocks + 10 * SECTOR;
        let card = whole(&bytes).unwrap();
        // The sender goes back three blocks, as after a connection it lost.
        let again = [&bytes[..at], &bytes[at - 3 * SECTOR..]].concat();
        let mut receiver = Receiver::live();
        receiver.push(&again[..at + 3 * SECTOR + 40], &mut |_| Ok(())).unwrap();
        assert_eq!((receiver.frames(), receiver.repeats(), receiver.ended()), (1000, 3, None));
        assert_eq!(fed(receiver, [&again[at + 3 * SECTOR + 40..]]).0.unwrap().place, card.place);
        let (read, end) = fed(Receiver::live(), cut(&again, || 33));
        assert_eq!((read.unwrap(), end), (whole(&bytes).unwrap(), Some(End::Stopped)));

        // A card never has a block twice, so there it is where the recording ends.
        let (read, end) = fed(Receiver::until(u32::MAX), [&again[..]]);
        assert_eq!((read.unwrap(), end), (whole(&again).unwrap(), Some(End::Conflict)));
        assert_eq!(whole(&again).unwrap(), whole(&bytes[..at]).unwrap());

        // The same block with other inputs can't be told from the first, so neither is trusted further.
        let mut changed = again.clone();
        changed[at + 60] ^= 1;
        sign(&mut changed, at / SECTOR);
        let (read, end) = fed(Receiver::live(), [&changed[..]]);
        assert_eq!((read.unwrap(), end), (whole(&bytes[..at]).unwrap(), Some(End::Conflict)));
    }

    #[test]
    fn stops_at_the_step_asked_for_and_when_the_space_is_used_up() {
        let mut bytes = with_saves();
        let (read, end) = fed(Receiver::until(950), [&bytes[..]]);
        assert_eq!((read.unwrap().place.2, end), (1000, Some(End::Enough)));
        // The last block doesn't say the player stopped, and the header has no room for more.
        let last = bytes.len() / SECTOR - 1;
        bytes[last * SECTOR + 47] = 2;
        sign(&mut bytes, last);
        bytes[12..16].copy_from_slice(&(last as u32 + 1).to_be_bytes());
        let (read, end) = fed(Receiver::live(), [&bytes[..], &bytes[last * SECTOR..]]);
        let read = read.unwrap();
        assert_eq!((read.place.2, read.place.5, end), (2700, false, Some(End::Full)));
        assert_eq!(read, whole(&bytes).unwrap());
    }

    #[test]
    fn writes_the_replay_that_a_copy_from_the_card_has() {
        // `convert` puts the run's details first, then the chunks that come from reading it.
        let bytes = with_saves();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.podrace");
        fs::write(&path, &bytes).unwrap();
        let run = read(&path).unwrap();
        let copy = dir.path().join("copy.podrace");
        super::super::convert(&run, &mut fs::File::create(&copy).unwrap()).unwrap();
        let mut start = Vec::new();
        start_file(&mut start, &run.meta()).unwrap();
        let (read, _) = fed(Receiver::live(), cut(&bytes, || 1000));
        assert_eq!(fs::read(&copy).unwrap(), [start, read.unwrap().replay].concat());
    }
}
