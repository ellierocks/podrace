// SPDX-License-Identifier: GPL-2.0-or-later
//! Recordings that are over, packed. Nine tenths of one is the game's states, which are much alike. The game writes
//! and plays them as they are, so a recording is packed once the game has closed, and unpacked for it again.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tempfile::TempPath;
use zstd::stream::raw::CParameter;

use super::format::{word, CHECKSUM_SIZE, CHUNK_HEADER_SIZE, FORMAT_PACKED, FORMAT_VERSION, HEADER_SIZE, MAGIC, MAX_CHUNK};
use super::EXTENSION;
use crate::update;

/// Half an hour of play takes half a second. The highest takes ten times that, for files a fourteenth smaller.
const LEVEL: i32 = 12;
/// It looks back this far for what is alike, 16 MB: over many states.
const WINDOW_LOG: u32 = 24;
/// How the name of a packed file begins until it takes its recording's place.
pub(super) const PACKING: &str = ".packing-";
/// Twenty hours of play. A file that has more in it was made to fill a disk.
const MOST: u64 = 1 << 30;
/// What is packed before the next look at whether to go on. It takes some milliseconds.
const STEP: usize = 256 << 10;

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
pub fn as_recorded(file: File) -> io::Result<Box<dyn Read>> {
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

/// Opens a recording to read as the game writes it or wrote it. What that unpacks goes once it's closed.
pub fn open_unpacked(path: &Path) -> io::Result<File> {
    // Opened only once, as it may be packed at any moment after its game has closed.
    let file = File::open(path)?;
    if !is_version(&file, FORMAT_PACKED)? {
        return Ok(file);
    }
    let mut unpacked = tempfile::tempfile()?;
    io::copy(&mut as_recorded(file)?, &mut unpacked)?;
    unpacked.rewind()?;
    Ok(unpacked)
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
    match pack_beside(path, &whole, &AtomicBool::new(true))? {
        Some(part) => replace(path, part, |now| now.len() == whole.len() as u64),
        None => Ok(()),
    }
}

/// Packs this recording, all of which is `whole`, to a file beside it. None if that wouldn't be smaller. It gives up
/// once `go_on` is false, as interrupted.
pub(super) fn pack_beside(path: &Path, whole: &[u8], go_on: &AtomicBool) -> io::Result<Option<TempPath>> {
    let first = unpacked_part(&mut &whole[..])?;
    let rest = &whole[first.len()..];
    // A name of its own, so that nothing else can write to it before it takes the recording's place.
    let folder = path.parent().unwrap_or(Path::new("."));
    let new = |path: &Path| File::options().read(true).write(true).create_new(true).open(path);
    let mut part = tempfile::Builder::new().prefix(PACKING).suffix(".part").make_in(folder, new)?;
    part.write_all(&header(FORMAT_PACKED))?;
    part.write_all(&first[HEADER_SIZE..])?;
    let mut packer = zstd::stream::write::Encoder::new(part.as_file_mut(), LEVEL)?;
    packer.set_parameter(CParameter::WindowLog(WINDOW_LOG))?;
    packer.set_parameter(CParameter::ChecksumFlag(true))?;
    packer.set_pledged_src_size(Some(rest.len() as u64))?;
    for some in rest.chunks(STEP) {
        if !go_on.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        packer.write_all(some)?;
    }
    packer.finish()?;
    if part.as_file().metadata()?.len() >= whole.len() as u64 {
        return Ok(None);
    }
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
pub(super) fn replace(path: &Path, part: TempPath, same: impl FnOnce(&fs::Metadata) -> bool) -> io::Result<()> {
    let with_games = keep_still();
    if with_games.iter().any(|used| used == path) || !same(&fs::metadata(path)?) {
        return Err(io::Error::other("something still uses it"));
    }
    update::rename(&part, path)?;
    drop(with_games);
    // Before its new checksum is noted, or a power cut could leave the old file with that.
    update::sync_folder(path.parent().unwrap_or(Path::new(".")));
    Ok(())
}

/// A recording's file as the game reads it: its own, or one with what is packed in it, which goes when this does.
#[derive(Clone)]
pub struct ForGame {
    path: PathBuf,
    _until_over: Arc<UntilOver>,
}

enum UntilOver {
    Unpacked { _goes: TempPath },
    AsItIs(PathBuf),
}

impl ForGame {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut with_games = keep_still();
        let file = File::open(path)?;
        if !is_version(&file, FORMAT_PACKED)? {
            with_games.push(path.to_owned());
            return Ok(Self { path: path.to_owned(), _until_over: Arc::new(UntilOver::AsItIs(path.to_owned())) });
        }
        drop(with_games);
        let mut unpacked = tempfile::Builder::new().prefix("podrace-").suffix(&format!(".{EXTENSION}")).tempfile()?;
        io::copy(&mut as_recorded(file)?, &mut unpacked)?;
        let unpacked = unpacked.into_temp_path();
        Ok(Self { path: unpacked.to_path_buf(), _until_over: Arc::new(UntilOver::Unpacked { _goes: unpacked }) })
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

impl AsRef<Path> for ForGame {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}
