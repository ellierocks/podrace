// SPDX-License-Identifier: GPL-2.0-or-later
//! Recordings that are over, packed. Nine tenths of one is the game's states, which are much alike. The game writes
//! and plays them as they are, so a recording is packed once the game has closed, and unpacked for it again.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, TryLockError};
use std::io::{self, BufRead, BufReader, BufWriter, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use sha2::{Digest, Sha256};
use tempfile::TempPath;
use zstd::stream::raw::CParameter;

use super::format::{
    is_complete_v4, word, CHECKSUM_SIZE, CHUNK_HEADER_SIZE, FOOTER_MAGIC, FORMAT_PACKED, FORMAT_VERSION, HEADER_SIZE,
    MAGIC, MAX_CHUNK,
};
use super::recorded::{has_end_file, is_unfinished, note_packed, unfinished_names};
use super::{root, PcReplay, EXTENSION};
use crate::update;

/// Half an hour of play takes half a second. The highest takes ten times that, for files a fourteenth smaller.
const LEVEL: i32 = 12;
/// It looks back this far for what is alike, 16 MB: over many states.
const WINDOW_LOG: u32 = 24;
/// How the name of a packed file begins until it takes its recording's place.
pub(super) const PACKING: &str = ".packing-";
/// Twenty hours of play. A file that has more in it was made to fill a disk.
const MOST: u64 = 1 << 30;
/// Compression slice between cancellation checks (~5-10 ms each).
const CHUNK: usize = 256 << 10;
/// Advisory lock in `data` so two Podraces don't pack the same library at once.
const PACK_LOCK: &str = "pc-packing.lock";

/// Keeps `ForGame::open` from seeing an unpacked file that is replaced in the next microsecond.
static RENAME_LOCK: RwLock<()> = RwLock::new(());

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
    as_recorded_read(file)
}

fn as_recorded_read<'a, R: Read + 'a>(read: R) -> io::Result<Box<dyn Read + 'a>> {
    let mut file = BufReader::with_capacity(64 << 10, read);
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

/// Opens `path` for reading only if nothing else has it open.
#[cfg(windows)]
fn open_if_unused(path: &Path) -> io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;
    match File::options().read(true).share_mode(0).open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.raw_os_error() == Some(update::SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "linux")]
fn open_if_unused(path: &Path) -> io::Result<Option<File>> {
    use std::os::fd::AsRawFd;
    // From <fcntl.h>. The libc crate lacks it.
    const F_SETSIG: libc::c_int = 10;
    let file = File::open(path)?;
    let fd = file.as_raw_fd();
    // A write lease succeeds only when nobody else has the file open, Wine included.
    // SIGURG is ignored by default, so an opener during this instant won't end Podrace.
    // SAFETY: plain calls on an open file descriptor.
    let leased = unsafe {
        libc::fcntl(fd, F_SETSIG, libc::SIGURG) == 0 && libc::fcntl(fd, libc::F_SETLEASE, libc::F_WRLCK) == 0
    };
    if leased {
        // SAFETY: as above.
        unsafe { libc::fcntl(fd, libc::F_SETLEASE, libc::F_UNLCK) };
        return Ok(Some(file));
    }
    if io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN) {
        return Ok(None);
    }
    // Filesystems without leases: drop our handle before scanning /proc/*/fd.
    drop(file);
    if super::recorded::in_use(path) {
        return Ok(None);
    }
    Ok(Some(File::open(path)?))
}

#[cfg(all(not(windows), not(target_os = "linux")))]
fn open_if_unused(path: &Path) -> io::Result<Option<File>> {
    if super::recorded::in_use(path) {
        return Ok(None);
    }
    Ok(Some(File::open(path)?))
}

pub(super) fn is_unused(path: &Path) -> io::Result<bool> {
    Ok(open_if_unused(path)?.is_some())
}

fn same_file(path: &Path, before: &fs::Metadata) -> io::Result<bool> {
    let now = fs::symlink_metadata(path)?;
    if !now.is_file() || now.len() != before.len() || now.modified().ok() != before.modified().ok() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (now.dev(), now.ino()) != (before.dev(), before.ino()) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_disk_full_or_readonly(e: &io::Error) -> bool {
    if matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::ReadOnlyFilesystem) {
        return true;
    }
    #[cfg(unix)]
    if matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT | libc::EROFS | libc::EFBIG)) {
        return true;
    }
    #[cfg(windows)]
    if matches!(e.raw_os_error(), Some(112 | 39 | 19)) {
        return true;
    }
    false
}

fn is_folder_unwritable(e: &io::Error) -> bool {
    is_disk_full_or_readonly(e) || e.kind() == io::ErrorKind::PermissionDenied
}

struct HashTap<'a> {
    file: &'a mut File,
    sum: &'a mut Sha256,
    read: u64,
}

impl Read for HashTap<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.sum.update(&buf[..n]);
        self.read += n as u64;
        Ok(n)
    }
}

/// Reads `part` back from disk, verifies that unpacking it matches `whole` byte for byte, and returns
/// its exact size and SHA-256 on disk without allocating a second copy of `whole`.
fn verify_part(part: &Path, whole: &[u8], expected_size: u64) -> io::Result<(u64, String)> {
    let mut file = File::open(part)?;
    let size = file.metadata()?.len();
    if size != expected_size {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "packed file size changed"));
    }
    let mut sum = Sha256::new();
    let hashed = {
        let mut tap = HashTap { file: &mut file, sum: &mut sum, read: 0 };
        let mut reader = as_recorded_read(&mut tap)?;
        let mut buf = [0u8; 64 << 10];
        let mut at = 0;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if whole.get(at..at + n) != Some(&buf[..n]) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "it came out different"));
            }
            at += n;
        }
        if at != whole.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "it came out different"));
        }
        drop(reader);
        tap.read
    };
    let mut extra = [0u8; 1];
    if hashed != expected_size || file.read(&mut extra)? != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "packed file was not read to its end"));
    }
    Ok((size, format!("{:x}", sum.finalize())))
}

enum PackErr {
    Cancelled,
    InUse,
    FolderUnwritable(io::Error),
    Io(io::Error),
}

impl From<io::Error> for PackErr {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Core packer shared by `pack` (new recordings) and `pack_old_one` (existing recordings).
/// Returns `Ok(Some((new_size, new_sha256)))` when `path` was replaced, or `Ok(None)` when left as is.
fn pack_core(
    path: &Path,
    whole: &[u8],
    before: &fs::Metadata,
    check_unused: bool,
    cancel: Option<&AtomicBool>,
    before_rename: impl FnOnce(&str, u64) -> io::Result<()>,
) -> Result<Option<(u64, String)>, PackErr> {
    let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Acquire));
    if cancelled() {
        return Err(PackErr::Cancelled);
    }
    let first = unpacked_part(&mut &whole[..])?;
    if first.len() >= whole.len() {
        return Ok(None);
    }
    // Create the temp file before compressing so an unwritable folder fails without burning CPU.
    let folder = path.parent().unwrap_or(Path::new("."));
    let new = |p: &Path| File::options().read(true).write(true).create_new(true).open(p);
    let mut part = tempfile::Builder::new()
        .prefix(PACKING)
        .suffix(".part")
        .make_in(folder, new)
        .map_err(|e| if is_folder_unwritable(&e) { PackErr::FolderUnwritable(e) } else { PackErr::Io(e) })?;
    let mut written = {
        let mut out = BufWriter::with_capacity(64 << 10, part.as_file_mut());
        out.write_all(&header(FORMAT_PACKED))?;
        out.write_all(&first[HEADER_SIZE..])?;
        let rest = &whole[first.len()..];
        let mut encoder = zstd::stream::write::Encoder::new(out, LEVEL)?;
        encoder.set_pledged_src_size(Some(rest.len() as u64))?;
        encoder.set_parameter(CParameter::WindowLog(WINDOW_LOG))?;
        encoder.set_parameter(CParameter::ChecksumFlag(true))?;
        for slice in rest.chunks(CHUNK) {
            if cancelled() {
                return Err(PackErr::Cancelled);
            }
            encoder.write_all(slice)?;
        }
        let mut out = encoder.finish()?;
        out.flush()?;
        out.into_inner().map_err(io::IntoInnerError::into_error)?.metadata()?.len()
    };
    if cancelled() {
        return Err(PackErr::Cancelled);
    }
    if written >= whole.len() as u64 {
        return Ok(None);
    }
    // The run is as old as this, not the packing.
    part.as_file().set_modified(before.modified()?)?;
    part.as_file().sync_all()?;
    written = part.as_file().metadata()?.len();
    // Closed, as Windows renames no open file.
    let part = part.into_temp_path();
    // The recording goes for good, so what is on the disk now has to have all of it.
    let (new_size, new_sha256) = verify_part(&part, whole, written)?;

    let _guard = RENAME_LOCK.write().unwrap_or_else(|e| e.into_inner());
    if cancelled() {
        return Err(PackErr::Cancelled);
    }
    if check_unused && !is_unused(path)? {
        return Err(PackErr::InUse);
    }
    if !same_file(path, before)? {
        return Err(PackErr::Io(io::Error::other("something changed it")));
    }
    before_rename(&new_sha256, new_size)?;
    update::rename(&part, path)?;
    // Before its new checksum is noted, or a power cut could leave the old file with that.
    update::sync_folder(folder);
    Ok(Some((new_size, new_sha256)))
}

/// Reads a version-4 recording into memory if it is a regular file within `MOST`. Returns `None` if it is
/// another version, a link, or too large.
fn read_v4(mut file: File, path: &Path) -> io::Result<Option<(Vec<u8>, fs::Metadata)>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Ok(None);
    }
    let meta = file.metadata()?;
    let len = meta.len();
    if len < HEADER_SIZE as u64 || len > MOST {
        return Ok(None);
    }
    let mut head = [0u8; HEADER_SIZE];
    file.read_exact(&mut head)?;
    if head != header(FORMAT_VERSION) {
        return Ok(None);
    }
    let mut whole = Vec::with_capacity(len as usize);
    whole.extend_from_slice(&head);
    file.read_to_end(&mut whole)?;
    if whole.len() as u64 != len {
        return Err(io::Error::other("something still writes to it"));
    }
    Ok(Some((whole, meta)))
}

/// Packs a recording that is over, in its place. One that is packed or that wouldn't get smaller stays as it is, and
/// so does one that couldn't be packed.
pub fn pack(path: &Path) -> io::Result<()> {
    let file = File::open(path)?;
    let Some((whole, meta)) = read_v4(file, path)? else {
        return Ok(());
    };
    match pack_core(path, &whole, &meta, false, None, |_, _| Ok(())) {
        Ok(_) => Ok(()),
        Err(PackErr::FolderUnwritable(e) | PackErr::Io(e)) => Err(e),
        Err(PackErr::Cancelled | PackErr::InUse) => Ok(()),
    }
}

/// Result of packing one older recording in the background.
#[derive(Debug, PartialEq, Eq)]
pub enum OldPackOutcome {
    Packed { size: u64, sha256: String },
    Skipped,
    Cancelled,
    Stop,
}

/// Finds complete version-4 recordings in `Replays/PC` that aren't unfinished, largest first, along with
/// segment hashes of existing combined runs (which stay as they are).
pub fn scan_old_to_pack(data: &Path) -> (Vec<PathBuf>, HashSet<String>) {
    let dir = root(data);
    let Ok(entries) = fs::read_dir(&dir) else {
        return (Vec::new(), HashSet::new());
    };
    let unfinished = unfinished_names(data);
    let mut candidates = Vec::new();
    let want = header(FORMAT_VERSION);
    let min_len = (HEADER_SIZE + FOOTER_MAGIC.len() + CHECKSUM_SIZE) as u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some(EXTENSION) {
            continue;
        }
        if unfinished.contains(&entry.file_name()) {
            continue;
        }
        // DirEntry::file_type doesn't follow symlinks.
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(mut file) = File::open(&path) else { continue };
        let Ok(len) = file.metadata().map(|m| m.len()) else { continue };
        if len < min_len || len > MOST {
            continue;
        }
        let mut head = [0u8; HEADER_SIZE];
        if file.read_exact(&mut head).is_err() || head != want {
            continue;
        }
        if !has_end_file(&mut file).unwrap_or(false) {
            continue;
        }
        candidates.push((len, path));
    }
    candidates.sort_by_key(|(len, _)| Reverse(*len));
    let paths = candidates.into_iter().map(|(_, path)| path).collect();
    let combined = crate::combined_runs::pc_segment_hashes(&dir);
    (paths, combined)
}

fn try_pack_lock(data: &Path) -> Result<Option<File>, TryLockError> {
    let file = match File::options().write(true).create(true).truncate(false).open(data.join(PACK_LOCK)) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Err(TryLockError::WouldBlock),
        Err(TryLockError::Error(_)) => Ok(None),
    }
}

/// Packs one existing complete version-4 recording in place, preserving its `pc-recorded.txt` and
/// `pc-recorded-saves.txt` trust/continuity notes before the rename and leaving damaged, cut-off,
/// unfinished, open, or combined-run files alone.
pub fn pack_old_one(
    data: &Path,
    path: &Path,
    combined_hashes: &HashSet<String>,
    cancel: &AtomicBool,
) -> OldPackOutcome {
    if cancel.load(Ordering::Acquire) {
        return OldPackOutcome::Cancelled;
    }
    let _lock = match try_pack_lock(data) {
        Ok(lock) => lock,
        Err(_) => return OldPackOutcome::Stop,
    };
    if is_unfinished(data, path) {
        return OldPackOutcome::Skipped;
    }
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return OldPackOutcome::Skipped;
    }
    let file = match open_if_unused(path) {
        Ok(Some(file)) => file,
        Ok(None) | Err(_) => return OldPackOutcome::Skipped,
    };
    let (whole, meta) = match read_v4(file, path) {
        Ok(Some(read)) => read,
        Ok(None) | Err(_) => return OldPackOutcome::Skipped,
    };
    if cancel.load(Ordering::Acquire) {
        return OldPackOutcome::Cancelled;
    }
    if !is_complete_v4(&whole) {
        return OldPackOutcome::Skipped;
    }
    let old_sha256 = format!("{:x}", Sha256::digest(&whole));
    if combined_hashes.contains(&old_sha256) {
        return OldPackOutcome::Skipped;
    }
    let old_size = meta.len();
    match pack_core(path, &whole, &meta, true, Some(cancel), |new_sha256, new_size| {
        if is_unfinished(data, path) {
            return Err(io::Error::other("recording is unfinished"));
        }
        note_packed(data, &old_sha256, old_size, new_sha256, new_size)
    }) {
        Ok(Some((size, sha256))) => OldPackOutcome::Packed { size, sha256 },
        Ok(None) | Err(PackErr::InUse) => OldPackOutcome::Skipped,
        Err(PackErr::Cancelled) => OldPackOutcome::Cancelled,
        Err(PackErr::FolderUnwritable(_)) => OldPackOutcome::Stop,
        Err(PackErr::Io(e)) if is_disk_full_or_readonly(&e) => OldPackOutcome::Stop,
        Err(PackErr::Io(_)) => OldPackOutcome::Skipped,
    }
}

/// Updates `.index.json` and `.index-chains.json` for recordings packed in place so the next list load
/// doesn't have to unpack and parse them again.
pub fn restamp_indexes(data: &Path, packed: &HashMap<PathBuf, (u64, String)>) {
    if packed.is_empty() {
        return;
    }
    let dir = root(data);
    crate::index::restamp::<PcReplay, _>(
        &dir.join(crate::replays::INDEX),
        crate::checks::path,
        packed,
        |(size, _), now, replay| {
            if now != *size {
                return false;
            }
            replay.size = *size;
            true
        },
    );
    crate::combined_runs::restamp_pc_chains(&dir, packed);
}

/// A recording's file as the game reads it: its own, or one with what is packed in it, which goes when this does.
#[derive(Clone)]
pub struct ForGame {
    path: PathBuf,
    _unpacked: Option<Arc<TempPath>>,
    /// Keeps an unpacked file open while a game uses it so background packing won't replace it underneath.
    _open: Option<Arc<File>>,
}

impl ForGame {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = {
            let _guard = RENAME_LOCK.read().unwrap_or_else(|e| e.into_inner());
            let file = File::open(path)?;
            if !is_packed(&file)? {
                return Ok(Self { path: path.to_owned(), _unpacked: None, _open: Some(Arc::new(file)) });
            }
            file
        };
        let mut unpacked = tempfile::Builder::new().prefix("podrace-").suffix(&format!(".{EXTENSION}")).tempfile()?;
        io::copy(&mut as_recorded(file)?, &mut unpacked)?;
        let unpacked = unpacked.into_temp_path();
        Ok(Self { path: unpacked.to_path_buf(), _unpacked: Some(Arc::new(unpacked)), _open: None })
    }
}

impl AsRef<Path> for ForGame {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}
