// SPDX-License-Identifier: GPL-2.0-or-later
//! Recordings that are over, packed. Nine tenths of one is the game's states, which are much alike. The game writes
//! and plays them as they are, so a recording is packed once the game has closed, and unpacked for it again.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
pub(super) fn as_recorded(file: File) -> io::Result<Box<dyn Read>> {
    let mut file = BufReader::with_capacity(64 << 10, file);
    if !file.fill_buf()?.starts_with(&header(FORMAT_PACKED)) {
        return Ok(Box::new(file));
    }
    let mut first = unpacked_part(&mut file)?;
    first[..HEADER_SIZE].copy_from_slice(&header(FORMAT_VERSION));
    let rest = zstd::stream::read::Decoder::with_buffer(file)?;
    Ok(Box::new(BufReader::with_capacity(64 << 10, Cursor::new(first).chain(UpToDamage(rest)).take(MOST))))
}

fn is_packed(mut file: &File) -> io::Result<bool> {
    let mut first = Vec::new();
    file.take(HEADER_SIZE as u64).read_to_end(&mut first)?;
    file.rewind()?;
    Ok(first == header(FORMAT_PACKED))
}

/// Opens a recording to read as the game writes it or wrote it. What that unpacks goes once it's closed.
pub fn open_unpacked(path: &Path) -> io::Result<File> {
    // Opened only once, as it may be packed at any moment after its game has closed.
    let file = File::open(path)?;
    if !is_packed(&file)? {
        return Ok(file);
    }
    let mut unpacked = tempfile::tempfile()?;
    io::copy(&mut as_recorded(file)?, &mut unpacked)?;
    unpacked.rewind()?;
    Ok(unpacked)
}

/// Packs a recording that is over, in its place. One that is packed or that wouldn't get smaller stays as it is, and
/// so does one that couldn't be packed.
pub fn pack(path: &Path) -> io::Result<()> {
    let whole = fs::read(path)?;
    if !whole.starts_with(&header(FORMAT_VERSION)) || whole.len() as u64 > MOST {
        return Ok(());
    }
    let first = unpacked_part(&mut &whole[..])?;
    let mut packer = zstd::bulk::Compressor::new(LEVEL)?;
    packer.set_parameter(CParameter::WindowLog(WINDOW_LOG))?;
    packer.set_parameter(CParameter::ChecksumFlag(true))?;
    let packed = packer.compress(&whole[first.len()..])?;
    if first.len() + packed.len() >= whole.len() {
        return Ok(());
    }
    // A name of its own, so that nothing else can write to it before it takes the recording's place.
    let folder = path.parent().unwrap_or(Path::new("."));
    let new = |path: &Path| File::options().read(true).write(true).create_new(true).open(path);
    let mut part = tempfile::Builder::new().prefix(PACKING).suffix(".part").make_in(folder, new)?;
    part.write_all(&header(FORMAT_PACKED))?;
    part.write_all(&first[HEADER_SIZE..])?;
    part.write_all(&packed)?;
    // The run is as old as this, not the packing.
    part.as_file().set_modified(fs::metadata(path)?.modified()?)?;
    part.as_file().sync_all()?;
    // Closed, as Windows renames no open file.
    let part = part.into_temp_path();
    // The recording goes for good, so what is on the disk now has to have all of it.
    let mut again = Vec::with_capacity(whole.len());
    as_recorded(File::open(&part)?)?.read_to_end(&mut again)?;
    if again != whole {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "it came out different"));
    }
    if fs::metadata(path)?.len() != whole.len() as u64 {
        return Err(io::Error::other("something still writes to it"));
    }
    update::rename(&part, path)?;
    // Before its new checksum is noted, or a power cut could leave the old file with that.
    update::sync_folder(folder);
    Ok(())
}

/// A recording's file as the game reads it: its own, or one with what is packed in it, which goes when this does.
#[derive(Clone)]
pub struct ForGame {
    path: PathBuf,
    _unpacked: Option<Arc<TempPath>>,
}

impl ForGame {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        if !is_packed(&file)? {
            return Ok(Self { path: path.to_owned(), _unpacked: None });
        }
        let mut unpacked = tempfile::Builder::new().prefix("podrace-").suffix(&format!(".{EXTENSION}")).tempfile()?;
        io::copy(&mut as_recorded(file)?, &mut unpacked)?;
        let unpacked = unpacked.into_temp_path();
        Ok(Self { path: unpacked.to_path_buf(), _unpacked: Some(Arc::new(unpacked)) })
    }
}

impl AsRef<Path> for ForGame {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}
