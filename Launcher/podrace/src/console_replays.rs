//! Read-only SD journal reader. All writes go to a private tempfile or the local library.
use crate::{
    chapters,
    replays::{self, Meta, Replay},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
};

const SECTOR: usize = 512;
const LIMIT: u32 = 32768;
const MAX_SAVE_SECTORS: u32 = 1024;
const CARD_FLAG_PROBED: u32 = 1;
const DENTRY_SIZE: usize = 64;
const GC_BLOCK_SIZE: usize = 8192;
const MAX_DIR_ENTRIES: usize = 127;
const TAG_CONSOLE: u8 = 0x43;
const TAG_CONSOLE_SAVE: u8 = 0x44;
type Block = [u8; SECTOR];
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

fn validate_gci_stream(data: &[u8]) -> bool {
    let mut off = 0usize;
    let mut count = 0usize;
    while off < data.len() {
        if count >= MAX_DIR_ENTRIES || data.len() - off < DENTRY_SIZE {
            return false;
        }
        let dentry = &data[off..off + DENTRY_SIZE];
        if &dentry[..4] != b"GL5E" {
            return false;
        }
        let blocks = u16::from_be_bytes([dentry[0x38], dentry[0x39]]) as usize;
        if blocks == 0 || blocks > 2043 {
            return false;
        }
        let Some(rec_len) = blocks
            .checked_mul(GC_BLOCK_SIZE)
            .and_then(|n| n.checked_add(DENTRY_SIZE))
        else {
            return false;
        };
        if data.len() - off < rec_len {
            return false;
        }
        off += rec_len;
        count += 1;
    }
    true
}

/// What the game had at one step, as in Tools/podrace/dol/journal.h: the level, three more bytes, two
/// pads of eight, and three more.
type Step = [u8; 31];

/// A block's events, each with the steps since the block's first. None if they don't add up.
fn events(b: &Block) -> Option<Vec<(usize, Step)>> {
    let mut events: Vec<(usize, Step)> = Vec::new();
    let mut step = [0; 31];
    let mut rest = &b[48..496];
    for i in 0..b[44] {
        let (head, tail) = rest.split_at_checked(5)?;
        let mask = u32::from_be_bytes([head[1], head[2], head[3], head[4]]);
        rest = tail.get(if mask >> 31 != 0 { 4 } else { 0 }..)?;
        for (lane, value) in step.iter_mut().enumerate() {
            if mask >> lane & 1 != 0 {
                (*value, rest) = rest.split_first().map(|(v, r)| (*v, r))?;
            }
        }
        let at = usize::from(head[0]);
        let in_order = match events.last() {
            Some((before, _)) => at > *before,
            None => at == 0 && mask == u32::MAX,
        };
        if !in_order || at >= word(b, 496) as usize {
            return None;
        }
        debug_assert_eq!(events.len(), usize::from(i));
        events.push((at, step));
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
}

pub struct Run {
    pub path: PathBuf,
    pub started: u64,
    pub number: u32,
    pub frames: u32,
    pub resets: u32,
    pub level: i32,
    pub finished: bool,
    pub copied: bool,
    pub id: String,
}

impl Run {
    pub fn detail(&self) -> String {
        let status = if self.finished { "Finished" } else { "Partial" };
        let level = chapters::level_label(self.level).unwrap_or("Startup");
        let suffix = if self.resets == 1 { "" } else { "s" };
        format!(
            "{} · {level} · {} reset{suffix} · {status}",
            replays::duration(self.frames),
            self.resets
        )
    }

    fn meta(&self) -> Meta {
        Meta {
            version: "podrace.dol".into(),
            console: Some(Info {
                id: self.id.clone(),
                number: self.number,
                resets: self.resets,
                level: self.level,
                finished: self.finished,
            }),
            link_compat: Some(podrace_proto::LINK_COMPAT),
            started: self.started,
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
            size: fs::metadata(&self.path).map_or(0, |m| m.len()),
            progress: None,
            code_names: vec![],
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

enum ScanItem<'a> {
    Save(&'a ConsoleSave),
    Block(&'a Block),
}

// Stop at the first uncommitted sector. Never seek past damage to join unrelated inputs.
fn scan(path: &Path, mut visit: impl FnMut(ScanItem<'_>) -> io::Result<()>) -> io::Result<Run> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut b = [0; SECTOR];
    reader.read_exact(&mut b)?;
    let sectors = word(&b, 12);
    if &b[..4] != b"PRG1"
        || !(2..=LIMIT).contains(&sectors)
        || word(&b, 4) == 0
        || &b[32..40] != b"GL5E4F\0\0"
    {
        return Err(io::Error::other("Unknown console replay header"));
    }
    let card_mbits = half(&b, 40);
    let save_sectors = u32::from(half(&b, 42));
    let save_bytes = word(&b, 44) as usize;
    let card_flags = word(&b, 48);
    if save_sectors > MAX_SAVE_SECTORS || 1 + save_sectors >= sectors {
        return Err(io::Error::other("Invalid console save header"));
    }
    if save_sectors == 0 {
        if save_bytes != 0 {
            return Err(io::Error::other("Invalid console save length"));
        }
    } else if card_mbits == 0 || save_bytes == 0 || save_bytes.div_ceil(SECTOR) != save_sectors as usize
    {
        return Err(io::Error::other("Invalid console save header"));
    }

    let mut hash = Sha256::new();
    hash.update(b);

    let mut gci = Vec::new();
    if save_sectors > 0 {
        let mut raw = vec![0u8; save_sectors as usize * SECTOR];
        reader.read_exact(&mut raw)?;
        hash.update(&raw);
        gci.extend_from_slice(&raw[..save_bytes]);
        if !validate_gci_stream(&gci) {
            return Err(io::Error::other("Damaged console starting save data"));
        }
    }
    let has_console_save = (card_flags & CARD_FLAG_PROBED) != 0 || card_mbits != 0 || save_sectors != 0;
    if has_console_save {
        visit(ScanItem::Save(&ConsoleSave { card_mbits, gci }))?;
    }

    let mut run = Run {
        path: path.into(),
        started: word(&b, 8).into(),
        number: word(&b, 4),
        frames: 0,
        resets: 0,
        level: -1,
        finished: false,
        copied: false,
        id: String::new(),
    };
    for seq in 0..sectors - 1 - save_sectors {
        match reader.read_exact(&mut b) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            err => err?,
        }
        if &b[..4] != b"PAD1"
            || !matches!(b[47], 2 | 3)
            || word(&b, 4) != run.number
            || word(&b, 8) != seq
            || word(&b, 12) != run.frames
            || !(1..=250).contains(&word(&b, 496))
            || crc32fast::hash(&b[..508]) != word(&b, 508)
        {
            break;
        }
        let boot = word(&b, 16);
        if boot < run.resets || boot > run.resets + 1 {
            break;
        }
        let length = word(&b, 496);
        let Some(events) = events(&b) else { break };
        run.resets = boot;
        for (_, step) in events {
            let level = i32::from(step[0] as i8);
            if chapters::name(level).is_some()
                || (chapters::name(run.level).is_none() && (level == 123 || run.level < 0))
            {
                run.level = level;
            }
        }
        run.frames += length;
        hash.update(b);
        visit(ScanItem::Block(&b))?;
        run.finished = b[47] & 1 != 0;
        if run.finished {
            break;
        }
    }
    if run.frames == 0 {
        return Err(io::Error::other("No intact console frames"));
    }
    run.id = format!("{:x}", hash.finalize());
    Ok(run)
}

pub fn read(path: &Path) -> io::Result<Run> {
    scan(path, |_| Ok(()))
}

fn write_console_save(file: &mut File, save: &ConsoleSave) -> io::Result<()> {
    let mut payload = Vec::with_capacity(4 + save.gci.len());
    payload.extend_from_slice(&save.card_mbits.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.extend_from_slice(&save.gci);
    replays::write_chunk(file, TAG_CONSOLE_SAVE, &payload)
}

// Match PodraceReplay::Writer's per-block XOR and lane transpose. Preserve the
// original sectors (including time-base samples) in a skippable extension.
fn frames(file: &mut File, b: &Block) -> io::Result<()> {
    let count = word(b, 496) as usize;
    let mut raw = vec![0; count * 16];
    let mut prev = [0; 16];
    for (at, step) in events(b).ok_or_else(|| io::Error::other("Damaged console block"))? {
        for lane in 0..16 {
            let value = step[4 + lane];
            raw[lane * count + at] = value ^ prev[lane];
            prev[lane] = value;
        }
    }
    let mut payload = word(b, 12).to_le_bytes().to_vec();
    payload.extend_from_slice(&(count as u16).to_le_bytes());
    payload.extend_from_slice(&[2, 0]);
    payload.extend(zstd::bulk::compress(&raw, 1)?);
    replays::write_chunk(file, 3, &payload)?;
    replays::write_chunk(file, TAG_CONSOLE, b)
}

pub fn convert(run: &Run, file: &mut File) -> io::Result<()> {
    file.write_all(b"PODR\x02\0\0\0")?;
    replays::write_chunk(file, 1, &serde_json::to_vec(&run.meta())?)?;
    let current = scan(&run.path, |item| match item {
        ScanItem::Save(save) => write_console_save(file, save),
        ScanItem::Block(b) => frames(file, b),
    })?;
    if current.id != run.id {
        return Err(io::Error::other(
            "The console replay changed. Refresh and try again.",
        ));
    }
    let mut end = run.frames.to_le_bytes().to_vec();
    end.extend_from_slice(b"ENDR");
    replays::write_chunk(file, 4, &end)
}

pub fn import(run: &Run, root: &Path) -> io::Result<PathBuf> {
    if let Some(existing) = replays::list(root)
        .into_iter()
        .find(|r| r.meta.console.as_ref().is_some_and(|c| c.id == run.id))
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("Already copied to {}", existing.path.display()),
        ));
    }
    fs::create_dir_all(root)?;
    let dest = root.join(run.filename());
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    convert(run, temp.as_file_mut())?;
    temp.as_file_mut().sync_all()?;
    temp.persist_noclobber(&dest).map_err(|e| e.error)?;
    Ok(dest)
}

fn mounts() -> Vec<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let table = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        return table
            .lines()
            .filter_map(|line| {
                let (fields, kind) = line.split_once(" - ")?;
                if !matches!(
                    kind.split_whitespace().next()?,
                    "vfat" | "exfat" | "fuseblk" | "msdos"
                ) {
                    return None;
                }
                Some(PathBuf::from(
                    fields
                        .split_whitespace()
                        .nth(4)?
                        .replace("\\040", " ")
                        .replace("\\134", "\\"),
                ))
            })
            .collect();
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        return (b'A'..=b'Z')
            .filter_map(|letter| {
                let root = format!("{}:\\", letter as char);
                let wide: Vec<_> = root.encode_utf16().chain([0]).collect();
                // DRIVE_REMOVABLE or a USB adapter exposed as a local disk.
                matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3)
                    .then(|| PathBuf::from(root))
            })
            .collect();
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        entries(Path::new("/Volumes")).collect()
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

fn on_card(card: &Path, root: &Path) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut dir = card.to_owned();
    for component in ["podrace", "replays"] {
        dir.push(component);
        if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return runs;
        }
    }
    for month in entries(&dir).filter(|p| p.is_dir()) {
        for file in
            entries(&month).filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "podrace"))
        {
            if let Ok(mut run) = read(&file) {
                run.copied = root.join(run.filename()).is_file();
                runs.push(run);
            }
        }
    }
    runs
}

pub fn list(root: &Path, local: &[Replay]) -> Vec<Run> {
    let mut runs: Vec<_> = mounts().iter().flat_map(|p| on_card(p, root)).collect();
    for run in &mut runs {
        run.copied |= local
            .iter()
            .any(|r| r.meta.console.as_ref().is_some_and(|c| c.id == run.id));
    }
    runs.sort_by_key(|r| std::cmp::Reverse((r.started, r.number)));
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(path: &Path) {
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
            b[47] = 2 | i as u8;
            b[57] = 123;
            b[61] = 1;
            let crc = crc32fast::hash(&b[..508]);
            b[508..].copy_from_slice(&crc.to_be_bytes());
            file.write_all(&b).unwrap();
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
        let run = on_card(card.path(), root.path()).pop().unwrap();
        assert_eq!(
            (run.resets, run.frames, run.finished, run.copied),
            (1, 180, true, false)
        );
        let dest = import(&run, root.path()).unwrap();
        assert!(import(&run, root.path()).is_err());
        assert!(on_card(card.path(), root.path())[0].copied);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(replays::list(root.path()).len(), 1);
        assert_eq!(replays::load(&dest).unwrap().frames, 180);
        assert!(replays::load(&path).unwrap().warning().is_some());
        let playback = replays::PlaybackFiles::open(&path).unwrap();
        assert_eq!(fs::read(playback.pads).unwrap(), fs::read(&dest).unwrap());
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
        assert!(on_card(card.path(), root.path()).is_empty());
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

    fn make_gci(gamecode: &[u8; 4], filename: &str, blocks: u16, fill: u8) -> Vec<u8> {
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
    fn converts_starting_slot_a_saves_and_preserves_legacy_compatibility() {
        let dir = tempfile::tempdir().unwrap();
        // 1. Legacy file (save_sectors == 0, card_flags == 0): emits no 0x44 chunk.
        let legacy_path = dir.path().join("legacy.podrace");
        fixture(&legacy_path);
        let legacy_run = read(&legacy_path).unwrap();
        let legacy_dest = dir.path().join("legacy.converted.podrace");
        convert(&legacy_run, &mut File::create(&legacy_dest).unwrap()).unwrap();
        let legacy_podr = fs::read(&legacy_dest).unwrap();
        assert!(find_chunk(&legacy_podr, TAG_CONSOLE_SAVE).is_none());

        // 2. Journal with a 16-Mbit (251-block) card and one 2-block GL5E save.
        let gci = make_gci(b"GL5E", "FILE_V6", 2, 0x5a);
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
        assert_eq!((save_run.frames, save_run.resets, save_run.finished), (180, 1, true));
        assert_ne!(save_run.id, legacy_run.id);

        let save_dest = dir.path().join("with_save.converted.podrace");
        convert(&save_run, &mut File::create(&save_dest).unwrap()).unwrap();
        assert_eq!(replays::load(&save_dest).unwrap().frames, 180);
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
        let no_card_chunk = find_chunk(&fs::read(&no_card_dest).unwrap(), TAG_CONSOLE_SAVE).unwrap();
        assert_eq!(no_card_chunk, [0, 0, 0, 0]);

        // 4. Rejects non-GL5E save records.
        let mut bad_save = with_save.clone();
        bad_save[SECTOR] = b'G';
        bad_save[SECTOR + 1] = b'Z';
        let bad_path = dir.path().join("bad_save.podrace");
        fs::write(&bad_path, &bad_save).unwrap();
        assert!(read(&bad_path).is_err());
    }

    #[test]
    #[ignore = "manual test with a console recording"]
    fn import_console_capture() {
        let path = PathBuf::from(std::env::var_os("PODRACE_CAPTURE").unwrap());
        let run = read(&path).unwrap();
        let dest = path.with_extension("converted.podrace");
        convert(&run, &mut File::create_new(&dest).unwrap()).unwrap();
        assert_eq!(replays::load(&dest).unwrap().frames, run.frames);
        println!("{} {}", dest.display(), run.detail());
    }
}
