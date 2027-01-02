// SPDX-License-Identifier: GPL-2.0-or-later
//! Recordings that are over, packed. Nine tenths of one is the game's states, which are much alike. The game writes
//! and plays them as they are, so a recording is packed once the game has closed, and unpacked for it again.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use sha2::{Digest, Sha256};
use tempfile::TempPath;
use zstd::stream::raw::CParameter;

use super::format::{word, CHECKSUM_SIZE, CHUNK_HEADER_SIZE, FORMAT_PACKED, FORMAT_VERSION, HEADER_SIZE, MAGIC, MAX_CHUNK};
use super::format::{OpenError, Reader, Source};
use super::recorded::{self, Trust};
use crate::memory_file::MemoryFile;
use crate::{pc, update};

/// Half an hour of play takes half a second. The highest takes ten times that, for files a fourteenth smaller.
const LEVEL: i32 = 12;
/// It looks back this far for what is alike, 16 MB: over many states.
const WINDOW_LOG: u32 = 24;
/// How the name of a packed file begins until it takes its recording's place.
pub(super) const PACKING: &str = ".packing-";
/// Twenty hours of play. A file that has more in it was made to fill a disk.
const MOST: u64 = 1 << 30;

fn header(version: u16) -> [u8; HEADER_SIZE] {
    let mut header = [0; HEADER_SIZE];
    header[..4].copy_from_slice(MAGIC);
    header[4..6].copy_from_slice(&version.to_le_bytes());
    header
}

/// Ends where what is packed is damaged or cut off, as a recording that isn't packed does.
struct UpToDamage<R>(R);

impl<R: Read> Read for UpToDamage<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            Err(e) if e.raw_os_error().is_none() && e.kind() != io::ErrorKind::Interrupted => Ok(0),
            read => read,
        }
    }
}

/// What stays as it was: the header and the first chunk, META, which says whose it is to a Podrace that can't open it.
fn unpacked_part(file: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take((HEADER_SIZE + CHUNK_HEADER_SIZE) as u64).read_to_end(&mut bytes)?;
    if bytes.len() == HEADER_SIZE + CHUNK_HEADER_SIZE {
        let rest = u64::from(word(&bytes, HEADER_SIZE + 1).min(MAX_CHUNK)) + CHECKSUM_SIZE as u64;
        file.take(rest).read_to_end(&mut bytes)?;
    }
    Ok(bytes)
}

/// A recording as the game wrote it, whether it's packed or not.
pub fn as_recorded(file: impl Read + 'static) -> io::Result<Box<dyn Read>> {
    let mut file = BufReader::with_capacity(64 << 10, file);
    if !file.fill_buf()?.starts_with(&header(FORMAT_PACKED)) {
        return Ok(Box::new(file));
    }
    let mut first = unpacked_part(&mut file)?;
    first[..HEADER_SIZE].copy_from_slice(&header(FORMAT_VERSION));
    let rest = zstd::stream::read::Decoder::with_buffer(file)?;
    Ok(Box::new(BufReader::with_capacity(64 << 10, Cursor::new(first).chain(UpToDamage(rest)).take(MOST))))
}

fn is_version(mut file: &File, version: u16) -> io::Result<bool> {
    let mut first = Vec::new();
    file.take(HEADER_SIZE as u64).read_to_end(&mut first)?;
    file.rewind()?;
    Ok(first == header(version))
}

/// A recording as the game writes it or wrote it, to read from any place. What had to be unpacked is in memory.
pub enum Recorded {
    File(File),
    Memory(Cursor<Vec<u8>>),
}

impl Recorded {
    pub fn open(path: &Path) -> io::Result<Self> {
        // Opened only once, as it may be packed at any moment after its game has closed.
        let file = File::open(path)?;
        if !is_version(&file, FORMAT_PACKED)? {
            return Ok(Self::File(file));
        }
        Ok(Self::Memory(Cursor::new(unpack(file)?)))
    }

    pub fn len(&self) -> io::Result<u64> {
        match self {
            Self::File(file) => Ok(file.metadata()?.len()),
            Self::Memory(bytes) => Ok(bytes.get_ref().len() as u64),
        }
    }
}

impl Read for Recorded {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.read(to),
            Self::Memory(bytes) => bytes.read(to),
        }
    }
}

impl Seek for Recorded {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        match self {
            Self::File(file) => file.seek(to),
            Self::Memory(bytes) => bytes.seek(to),
        }
    }
}

fn unpack(from: impl Read + 'static) -> io::Result<Vec<u8>> {
    let mut whole = Vec::new();
    as_recorded(from)?.read_to_end(&mut whole)?;
    Ok(whole)
}

/// The recordings that games have as they are, and not a copy of.
static WITH_GAMES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// No recording is replaced by a packed one for as long as this is held. It's for whoever opens one twice.
pub fn keep_still() -> MutexGuard<'static, Vec<PathBuf>> {
    WITH_GAMES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the recording is as the game writes it, and so could be packed.
pub(super) fn is_unpacked(path: &Path) -> io::Result<bool> {
    let file = File::open(path)?;
    Ok(is_version(&file, FORMAT_VERSION)? && file.metadata()?.len() <= MOST)
}

/// Packs a recording that is over, in its place. One that is packed or that wouldn't get smaller stays as it is, and
/// so does one that couldn't be packed.
pub fn pack(path: &Path) -> io::Result<()> {
    if !is_unpacked(path)? {
        return Ok(());
    }
    let whole = fs::read(path)?;
    match pack_beside(path, &whole)? {
        Some(part) => replace(path, part, |now| now.len() == whole.len() as u64),
        None => Ok(()),
    }
}

/// Packs this recording, all of which is `whole`, to a file beside it. None if that wouldn't be smaller.
pub(super) fn pack_beside(path: &Path, whole: &[u8]) -> io::Result<Option<TempPath>> {
    let first = unpacked_part(&mut &whole[..])?;
    let mut packer = zstd::bulk::Compressor::new(LEVEL)?;
    packer.set_parameter(CParameter::WindowLog(WINDOW_LOG))?;
    packer.set_parameter(CParameter::ChecksumFlag(true))?;
    let packed = packer.compress(&whole[first.len()..])?;
    if first.len() + packed.len() >= whole.len() {
        return Ok(None);
    }
    // A name of its own, so that nothing else can write to it before it takes the recording's place.
    let folder = path.parent().unwrap_or(Path::new("."));
    let new = |path: &Path| File::options().read(true).write(true).create_new(true).open(path);
    let mut part = tempfile::Builder::new().prefix(PACKING).suffix(".part").make_in(folder, new)?;
    part.write_all(&header(FORMAT_PACKED))?;
    part.write_all(&first[HEADER_SIZE..])?;
    part.write_all(&packed)?;
    // The run is as old as this, not the packing.
    let about = fs::metadata(path)?;
    part.as_file().set_permissions(about.permissions())?;
    part.as_file().set_modified(about.modified()?)?;
    part.as_file().sync_all()?;
    // Closed, as Windows renames no open file.
    let part = part.into_temp_path();
    // The recording goes for good, so what is on the disk now has to have all of it.
    if !is_all_of(as_recorded(File::open(&part)?)?, whole)? {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "it came out different"));
    }
    Ok(Some(part))
}

fn is_all_of(mut read: impl Read, mut whole: &[u8]) -> io::Result<bool> {
    let mut some = [0; 64 << 10];
    loop {
        let found = match read.read(&mut some)? {
            0 => return Ok(whole.is_empty()),
            size => &some[..size],
        };
        match whole.strip_prefix(found) {
            Some(rest) => whole = rest,
            None => return Ok(false),
        }
    }
}

/// Puts a packed file in the place of its recording, if that is still the `same`.
pub(super) fn replace(path: &Path, part: TempPath, same: impl Fn(&fs::Metadata) -> bool) -> io::Result<()> {
    update::once_free(|| {
        let with_games = keep_still();
        if with_games.iter().any(|used| used == path) || !same(&fs::metadata(path)?) {
            return Err(io::Error::other("something still uses it"));
        }
        fs::rename(&part, path)
    })?;
    // Before its new checksum is noted, or a power cut could leave the old file with that.
    update::sync_folder(path.parent().unwrap_or(Path::new(".")));
    Ok(())
}

/// A recording as the game reads it: its own file, or memory with what is packed in that, which goes when this does.
#[derive(Clone)]
pub struct ForGame {
    holds: Arc<UntilOver>,
    /// The SHA-256 and the size of what it's from, as it's stored.
    stored: Arc<Stored>,
}

struct Stored {
    path: Option<PathBuf>,
    size: u64,
    sum: OnceLock<String>,
}

enum UntilOver {
    Memory(MemoryFile),
    AsItIs(PathBuf),
}

impl ForGame {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut with_games = keep_still();
        let file = File::open(path)?;
        let stored = Stored { path: Some(path.to_owned()), size: file.metadata()?.len(), sum: OnceLock::new() };
        if !is_version(&file, FORMAT_PACKED)? {
            with_games.push(path.to_owned());
            return Ok(Self { holds: Arc::new(UntilOver::AsItIs(path.to_owned())), stored: Arc::new(stored) });
        }
        drop(with_games);
        Ok(Self { holds: Arc::new(UntilOver::Memory(MemoryFile::with(&unpack(file)?)?)), stored: Arc::new(stored) })
    }

    /// One that isn't in a file of its own.
    pub fn from_bytes(bytes: Vec<u8>) -> io::Result<Self> {
        let sum = format!("{:x}", Sha256::digest(&bytes)).into();
        let stored = Stored { path: None, size: bytes.len() as u64, sum };
        let whole = if bytes.starts_with(&header(FORMAT_PACKED)) { unpack(Cursor::new(bytes))? } else { bytes };
        Ok(Self { holds: Arc::new(UntilOver::Memory(MemoryFile::with(&whole)?)), stored: Arc::new(stored) })
    }

    fn sum(&self) -> io::Result<String> {
        if let Some(sum) = self.stored.sum.get() {
            return Ok(sum.clone());
        }
        let sum = pc::sha256_file(self.stored.path.as_deref().unwrap_or(Path::new("")))?;
        Ok(self.stored.sum.get_or_init(|| sum).clone())
    }

    pub fn trust(&self, data: &Path) -> Trust {
        recorded::trust(data, self.stored.size, || self.sum()).unwrap_or(Trust::No)
    }

    pub fn remember_checked(&self, data: &Path, unfit: &[u32]) -> io::Result<()> {
        recorded::remember_checked(data, &self.sum()?, self.stored.size, unfit)
    }

    /// What a game opens (`pc::game_path`).
    pub fn place(&self) -> PathBuf {
        match &*self.holds {
            UntilOver::Memory(memory) => memory.place().into(),
            UntilOver::AsItIs(path) => path.clone(),
        }
    }

    #[cfg(test)]
    pub fn read(&self) -> Vec<u8> {
        match &*self.holds {
            UntilOver::Memory(memory) => memory.read().unwrap(),
            UntilOver::AsItIs(path) => fs::read(path).unwrap(),
        }
    }
}

impl Source for ForGame {
    #[allow(private_interfaces)]
    fn reader(&self) -> Result<Reader, OpenError> {
        match &*self.holds {
            UntilOver::Memory(memory) => Reader::of(Cursor::new(memory.read()?), memory.len()?),
            UntilOver::AsItIs(path) => Reader::open(path),
        }
    }
}

impl Drop for UntilOver {
    fn drop(&mut self) {
        if let Self::AsItIs(path) = self {
            let mut with_games = keep_still();
            if let Some(at) = with_games.iter().position(|used| used == path) {
                with_games.swap_remove(at);
            }
        }
    }
}
