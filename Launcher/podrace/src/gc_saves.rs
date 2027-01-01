// SPDX-License-Identifier: GPL-2.0-or-later
//! The GameCube game's saves. Every run has a memory card in slot A that lives in the emulator's memory. It starts
//! blank or with the saves given here, and both games of a room start with the host's: the host sends them over the
//! room's signal relay just before Start, as on PC (pc_saves.rs).
//!
//! The player's own card is `<data>/gc-saves/card.gci`. The emulator writes the whole card to `playing.raw` once the
//! game has saved (ORCA_LINK_CARD_OUT), and `keep` takes the saves out of that. `run.gci` and `playing-run.raw` are the same
//! for a run from the Free Play save (start_saves.rs).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::console_replays::{gci_count, DENTRY_SIZE, GC_BLOCK_SIZE};
use crate::pc_saves::write_file;
use crate::start_saves::Kept;

/// The blocks that saves can have on the smallest card, which every run has: 4 Mbit.
const MAX_BLOCKS: usize = 59;
const CARD_MBITS: u16 = 4;
/// The blocks at the start of a card: its header, and two each of the directory and the block map.
const SYSTEM_BLOCKS: usize = 5;
/// The signal that carries them.
const MESSAGE: &str = "gc_saves";
const ID: &[u8; 4] = b"GL5E";

/// LEGO Star Wars' saves on a memory card, as GCI files one after another. Empty is a blank card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Card(Vec<u8>);

impl Card {
    /// None for anything that isn't whole saves of this game that fit on a run's card.
    pub fn new(gci: Vec<u8>) -> Option<Self> {
        gci_count(&gci)?;
        let (mut at, mut blocks, mut names) = (0, 0, HashSet::new());
        while at < gci.len() {
            let entry = &gci[at..at + DENTRY_SIZE];
            let size = usize::from(half(entry, 0x38));
            // The maker and the name. A card can't have two of the same.
            if !names.insert((&entry[4..6], &entry[8..0x28])) {
                return None;
            }
            blocks += size;
            at += DENTRY_SIZE + size * GC_BLOCK_SIZE;
        }
        (blocks <= MAX_BLOCKS).then_some(Self(gci))
    }

    pub fn is_blank(&self) -> bool {
        self.0.is_empty()
    }

    pub fn gci(&self) -> &[u8] {
        &self.0
    }

    /// As the emulator and a replay's CONSOLE_SAVE chunk have it.
    pub fn chunk(&self) -> Vec<u8> {
        [&CARD_MBITS.to_le_bytes()[..], &[0, 0], &self.0].concat()
    }

    /// Only what `chunk` makes.
    pub fn from_chunk(chunk: &[u8]) -> Option<Self> {
        let gci = chunk.strip_prefix(&[CARD_MBITS as u8, 0, 0, 0])?;
        Self::new(gci.to_vec())
    }

    /// This game's saves on a whole memory card, as Dolphin and card readers save one. None if it isn't a card, or
    /// more than fits.
    pub fn from_raw(raw: &[u8]) -> Option<Self> {
        let blocks: Vec<_> = raw.chunks_exact(GC_BLOCK_SIZE).collect();
        if raw.len() % GC_BLOCK_SIZE != 0 || blocks.len() <= SYSTEM_BLOCKS {
            return None;
        }
        // The game writes the two in turn, so the newest that is whole counts.
        let directory = newest(&blocks[1..3], 0..0x1ffc, 0x1ffc, 0x1ffa)?;
        let map = newest(&blocks[3..5], 4..GC_BLOCK_SIZE, 0, 4)?;
        let mut gci = Vec::new();
        for entry in directory[..127 * DENTRY_SIZE].chunks_exact(DENTRY_SIZE).filter(|entry| entry.starts_with(ID)) {
            gci.extend_from_slice(entry);
            let mut block = usize::from(half(entry, 0x36));
            for _ in 0..half(entry, 0x38) {
                if block < SYSTEM_BLOCKS {
                    return None;
                }
                gci.extend_from_slice(blocks.get(block)?);
                block = usize::from(u16::from_be_bytes(map.get(block * 2..block * 2 + 2)?.try_into().unwrap()));
            }
        }
        Self::new(gci)
    }

    /// The signal the host sends before Start.
    pub fn to_message(&self) -> Result<serde_json::Value, String> {
        let packed = zstd::bulk::compress(&self.0, 19).map_err(|e| e.to_string())?;
        let hex: String = packed.iter().map(|b| format!("{b:02x}")).collect();
        // The room server drops a longer message.
        if hex.len() > podrace_proto::MAX_MESSAGE - 1024 {
            return Err("They're too big to send to your partner.".into());
        }
        Ok(serde_json::json!({ MESSAGE: hex }))
    }

    /// The saves in a signal: None when it isn't one, Some(Err) when it is and doesn't hold saves.
    pub fn from_message(data: &serde_json::Value) -> Option<Result<Self, String>> {
        let parse = |hex: &str| {
            if hex.len() % 2 != 0 || !hex.is_ascii() {
                return None;
            }
            let packed: Vec<u8> =
                (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect::<Option<_>>()?;
            Self::new(zstd::bulk::decompress(&packed, MAX_BLOCKS * (GC_BLOCK_SIZE + DENTRY_SIZE)).ok()?)
        };
        let hex = data.get(MESSAGE)?;
        Some(hex.as_str().and_then(parse).ok_or_else(|| "The host's saves didn't arrive whole.".to_string()))
    }
}

fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

/// The newer of two copies of a block, of those whose checksums fit.
fn newest<'a>(copies: &[&'a [u8]], summed: std::ops::Range<usize>, sums: usize, counter: usize) -> Option<&'a [u8]> {
    let whole = |block: &&&[u8]| {
        let words = || block[summed.clone()].chunks_exact(2).map(|w| half(w, 0));
        let sum = |words: &mut dyn Iterator<Item = u16>| match words.fold(0, u16::wrapping_add) {
            0xffff => 0,
            sum => sum,
        };
        half(block, sums) == sum(&mut words()) && half(block, sums + 2) == sum(&mut words().map(|w| !w))
    };
    copies.iter().filter(whole).copied().reduce(|a, b| {
        let newer = half(b, counter).wrapping_sub(half(a, counter)) as i16;
        if newer > 0 { b } else { a }
    })
}

/// The files a run's memory card comes from and goes to, for the emulator.
#[derive(Clone, Debug, Default)]
pub struct Files {
    pub start: Option<PathBuf>,
    /// Where it keeps what the game saves, if that's kept.
    pub keep: Option<PathBuf>,
}

fn dir(data: &Path) -> PathBuf {
    data.join("gc-saves")
}

/// The card with what's kept there, and what the emulator writes it from.
fn files(kept: Kept) -> (&'static str, &'static str) {
    match kept {
        Kept::Own => ("card.gci", "playing.raw"),
        Kept::Run => ("run.gci", "playing-run.raw"),
    }
}

/// Writes `card` for the emulator to start with. `kept`: where what the game saves goes, if anywhere.
pub fn stage(data: &Path, card: &Card, kept: Option<Kept>) -> std::io::Result<Files> {
    let dir = dir(data);
    std::fs::create_dir_all(&dir)?;
    let start = (!card.is_blank()).then(|| dir.join("start.bin"));
    if let Some(path) = &start {
        write_file(path, &card.chunk())?;
    }
    Ok(Files { start, keep: kept.map(|kept| dir.join(files(kept).1)) })
}

/// What My saves starts from, and where its saves go: the last run from the Free Play save, or else the player's own
/// memory card.
pub fn mine(data: &Path) -> std::io::Result<(Card, Kept)> {
    keep(data)?; // From a run that Podrace didn't see the end of.
    for kept in [Kept::Run, Kept::Own] {
        let name = files(kept).0;
        match std::fs::read(dir(data).join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            read => {
                let card = Card::new(read?).ok_or_else(|| std::io::Error::other(format!("gc-saves/{name} is damaged")))?;
                return Ok((card, kept));
            }
        }
    }
    Ok((Card::default(), Kept::Own))
}

/// After a run: what the game saved goes where it's kept.
pub fn keep(data: &Path) -> std::io::Result<()> {
    keep_in(data, Kept::Run).and(keep_in(data, Kept::Own))
}

fn keep_in(data: &Path, kept: Kept) -> std::io::Result<()> {
    let (card, playing) = files(kept);
    let playing = dir(data).join(playing);
    let raw = match std::fs::read(&playing) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        read => read?,
    };
    match Card::from_raw(&raw) {
        Some(saved) if !saved.is_blank() => write_file(&dir(data).join(card), saved.gci())?,
        Some(_) => {}
        None => {
            std::fs::rename(&playing, playing.with_file_name("unreadable.raw"))?;
            return Err(std::io::Error::other("the game left the memory card damaged"));
        }
    }
    std::fs::remove_file(playing)
}

/// A run from the Free Play save has saves that My saves goes on from.
pub fn has_run(data: &Path) -> bool {
    let (card, playing) = files(Kept::Run);
    dir(data).join(card).exists() || dir(data).join(playing).exists()
}

/// My saves is the player's own memory card again. The run's stays as `run-old.gci`.
pub fn leave_run(data: &Path) -> std::io::Result<()> {
    keep_in(data, Kept::Run)?;
    let run = dir(data).join(files(Kept::Run).0);
    if run.try_exists()? { std::fs::rename(&run, run.with_file_name("run-old.gci")) } else { Ok(()) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A save of `blocks` blocks filled with `fill`.
    pub(crate) fn gci(name: &str, blocks: u16, fill: u8) -> Vec<u8> {
        let mut file = vec![0; DENTRY_SIZE];
        file[..6].copy_from_slice(b"GL5E4F");
        file[8..8 + name.len()].copy_from_slice(name.as_bytes());
        file[0x36..0x38].copy_from_slice(&5u16.to_be_bytes());
        file[0x38..0x3a].copy_from_slice(&blocks.to_be_bytes());
        file.resize(DENTRY_SIZE + usize::from(blocks) * GC_BLOCK_SIZE, fill);
        file
    }

    fn sum(block: &mut [u8], summed: std::ops::Range<usize>, sums: usize) {
        let words: Vec<u16> = block[summed].chunks_exact(2).map(|w| half(w, 0)).collect();
        let add = |words: &mut dyn Iterator<Item = u16>| words.fold(0, u16::wrapping_add) % 0xffff;
        let (a, b) = (add(&mut words.iter().copied()), add(&mut words.iter().map(|w| !w)));
        block[sums..sums + 2].copy_from_slice(&a.to_be_bytes());
        block[sums + 2..sums + 4].copy_from_slice(&b.to_be_bytes());
    }

    /// A 59-block card whose save is in blocks 7, 5 and 9, with an older directory that has none.
    pub(crate) fn raw(save: &[u8]) -> Vec<u8> {
        let mut raw = vec![0; 64 * GC_BLOCK_SIZE];
        let places = [7usize, 5, 9];
        for (i, place) in places.iter().enumerate() {
            let data = &save[DENTRY_SIZE + i * GC_BLOCK_SIZE..][..GC_BLOCK_SIZE];
            raw[place * GC_BLOCK_SIZE..][..GC_BLOCK_SIZE].copy_from_slice(data);
        }
        let mut block = |n: usize, edit: &dyn Fn(&mut [u8])| edit(&mut raw[n * GC_BLOCK_SIZE..][..GC_BLOCK_SIZE]);
        for (n, counter) in [(1, 3u16), (2, 2)] {
            block(n, &|b| {
                b.fill(0xff);
                if n == 1 {
                    b[..DENTRY_SIZE].copy_from_slice(&save[..DENTRY_SIZE]);
                    b[0x36..0x38].copy_from_slice(&7u16.to_be_bytes());
                }
                b[0x1ffa..0x1ffc].copy_from_slice(&counter.to_be_bytes());
                sum(b, 0..0x1ffc, 0x1ffc);
            });
        }
        block(3, &|b| b.fill(0x11)); // Cut off while it was written.
        block(4, &|b| {
            for (from, to) in [(7, 5u16), (5, 9), (9, 0xffff)] {
                b[from * 2..from * 2 + 2].copy_from_slice(&to.to_be_bytes());
            }
            sum(b, 4..GC_BLOCK_SIZE, 0);
        });
        raw
    }

    pub(crate) fn save() -> Vec<u8> {
        let mut save = gci("FILE_V6", 3, 1);
        save[DENTRY_SIZE + GC_BLOCK_SIZE..][..GC_BLOCK_SIZE].fill(2);
        save
    }

    #[test]
    fn a_card_holds_only_whole_saves_of_this_game() {
        assert!(Card::new(Vec::new()).unwrap().is_blank());
        assert!(Card::new(gci("FILE_V6", 59, 0)).is_some());
        assert!(Card::new(gci("FILE_V6", 60, 0)).is_none());
        assert!(Card::new([gci("A", 1, 0), gci("B", 1, 0)].concat()).is_some());
        assert!(Card::new([gci("A", 1, 0), gci("A", 1, 0)].concat()).is_none());
        let mut other = save();
        assert!(Card::new(other[..other.len() - 1].to_vec()).is_none());
        other[3] = b'P';
        assert!(Card::new(other).is_none());
    }

    #[test]
    fn saves_come_off_a_whole_card_in_order() {
        let card = Card::from_raw(&raw(&save())).unwrap();
        assert_eq!(card.gci()[DENTRY_SIZE..], save()[DENTRY_SIZE..]);
        let mut damaged = raw(&save());
        damaged[2 * GC_BLOCK_SIZE - 20] ^= 1; // The newer directory, so the older one counts.
        assert!(Card::from_raw(&damaged).unwrap().is_blank());
        damaged[3 * GC_BLOCK_SIZE - 20] ^= 1;
        assert!(Card::from_raw(&damaged).is_none());
        assert!(Card::from_raw(b"nothing").is_none());
    }

    #[test]
    fn the_host_sends_its_card_and_a_blank_one_too() {
        for card in [Card::default(), Card::new(save()).unwrap()] {
            let message = card.to_message().unwrap();
            assert_eq!(Card::from_message(&message), Some(Ok(card.clone())));
            assert_eq!(Card::from_chunk(&card.chunk()), Some(card));
        }
        assert!(Card::from_message(&serde_json::json!({ "pc_saves": {} })).is_none());
        for bad in [serde_json::json!({ MESSAGE: "zz" }), serde_json::json!({ MESSAGE: "é1" }), serde_json::json!({ MESSAGE: 1 })] {
            assert!(Card::from_message(&bad).unwrap().is_err());
        }
        assert!(Card::from_chunk(b"state").is_none());
    }

    #[test]
    fn a_run_goes_on_from_the_last_one() {
        let data = tempfile::tempdir().unwrap();
        let own = |data: &Path| mine(data).map(|(card, kept)| { assert_eq!(kept, Kept::Own); card });
        assert!(own(data.path()).unwrap().is_blank());
        let files = stage(data.path(), &Card::default(), Some(Kept::Own)).unwrap();
        assert!(files.start.is_none());
        let playing = files.keep.unwrap();
        std::fs::write(&playing, raw(&save())).unwrap();
        let card = own(data.path()).unwrap();
        assert!(!card.is_blank() && !playing.exists());

        // A card that can't be read, or has no save yet, leaves the one before.
        std::fs::write(&playing, b"half").unwrap();
        assert!(keep(data.path()).is_err());
        assert_eq!(own(data.path()).unwrap(), card);

        let files = stage(data.path(), &card, None).unwrap();
        assert!(files.keep.is_none());
        assert_eq!(std::fs::read(files.start.unwrap()).unwrap(), card.chunk());
    }

    #[test]
    fn my_saves_goes_on_from_a_free_play_run_until_it_is_left() {
        let data = tempfile::tempdir().unwrap();
        let data = data.path();
        let own = Card::new(gci("FILE_V6", 1, 9)).unwrap();
        std::fs::create_dir_all(dir(data)).unwrap();
        std::fs::write(dir(data).join("card.gci"), own.gci()).unwrap();

        // One that didn't save leaves nothing to go on from.
        let template = crate::start_saves::free_play_card();
        let files = stage(data, &template, Some(Kept::Run)).unwrap();
        assert!(!has_run(data));
        assert_eq!(mine(data).unwrap(), (own.clone(), Kept::Own));

        // This one did, and then Podrace closed.
        std::fs::write(files.keep.unwrap(), raw(&save())).unwrap();
        assert!(has_run(data));
        let (run, kept) = mine(data).unwrap();
        assert_eq!((kept, &run.gci()[DENTRY_SIZE..]), (Kept::Run, &save()[DENTRY_SIZE..]));
        assert_eq!(std::fs::read(dir(data).join("card.gci")).unwrap(), own.gci());

        leave_run(data).unwrap();
        assert!(!has_run(data));
        assert_eq!(mine(data).unwrap(), (own, Kept::Own));
        leave_run(data).unwrap();
    }
}
