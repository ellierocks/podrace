//! Memory that a game and the launcher share for a video's pictures.
//!
//! A picture is megabytes, and a game makes hundreds a second. Sent through the socket, each one is copied into
//! the system and out of it again. Here the game writes it once, into one of a few slots of a file that both have
//! mapped, and only says in the socket which slot (video_stream.rs). The launcher answers with a byte when a slot
//! may be written again, in the order they were used.
//!
//! The file is in memory where the system has such a place (`/dev/shm`), and in the temporary folder on Windows.
//! Without it, or if a game can't open it, pictures come through the socket as before.

use std::path::{Path, PathBuf};

/// How many pictures a game may be ahead of the encoder. The launcher holds two until the next is written.
pub const SLOTS: u32 = 6;

pub struct Ring {
    path: PathBuf,
    start: *const u8,
    /// One picture's bytes, and all the slots'.
    bytes: usize,
    length: usize,
    #[cfg(windows)]
    mapping: windows_sys::Win32::Foundation::HANDLE,
}

// Only ever read, and the game keeps to the slots it was given back.
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

fn folder() -> Option<PathBuf> {
    if cfg!(windows) {
        return Some(std::env::temp_dir());
    }
    let shared = Path::new("/dev/shm");
    shared.is_dir().then(|| shared.to_owned())
}

const NAME: &str = "podrace-video-";

/// Removes shared memory left by launchers that were killed.
pub fn clean_up() {
    if let Some(folder) = folder() {
        sweep(&folder);
    }
}

/// Removes what a launcher that was killed left there: its memory stays taken until then. A launcher that is
/// still running keeps its own. On Windows that is one whose file is still open, which can't be removed.
fn sweep(folder: &Path) {
    let Ok(files) = std::fs::read_dir(folder) else {
        return;
    };
    for file in files.flatten() {
        let name = file.file_name();
        let Some(owner) = name.to_str().and_then(|name| name.strip_prefix(NAME)?.split('-').next()?.parse::<u32>().ok()) else {
            continue;
        };
        let running = owner == std::process::id() || (cfg!(unix) && Path::new("/proc").join(owner.to_string()).exists());
        if !running {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

impl Ring {
    /// None where there is no such memory. `name` is this video's and this part's alone.
    pub fn create(name: &str, width: u32, height: u32) -> Option<Ring> {
        let bytes = usize::try_from(crate::video_stream::picture_bytes(width, height)?).ok()?;
        let length = bytes.checked_mul(SLOTS as usize)?;
        let folder = folder()?;
        sweep(&folder);
        let path = folder.join(format!("{NAME}{}-{name}", std::process::id()));
        let file = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).ok()?;
        let made = file.set_len(length as u64).ok().and_then(|()| Self::map(&file, length));
        let Some(ring) = made.map(|made| made(path.clone(), bytes, length)) else {
            let _ = std::fs::remove_file(&path);
            return None;
        };
        Some(ring)
    }

    #[cfg(unix)]
    fn map(file: &std::fs::File, length: usize) -> Option<impl FnOnce(PathBuf, usize, usize) -> Ring> {
        use std::os::fd::AsRawFd;
        // Shared, so that what the game writes is what is read here.
        let start = unsafe { libc::mmap(std::ptr::null_mut(), length, libc::PROT_READ, libc::MAP_SHARED, file.as_raw_fd(), 0) };
        (start != libc::MAP_FAILED).then(|| move |path, bytes, length| Ring { path, start: start.cast(), bytes, length })
    }

    #[cfg(windows)]
    fn map(file: &std::fs::File, _length: usize) -> Option<impl FnOnce(PathBuf, usize, usize) -> Ring> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, PAGE_READONLY};
        let mapping = unsafe { CreateFileMappingW(file.as_raw_handle() as _, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null()) };
        if mapping.is_null() {
            return None;
        }
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
        if view.Value.is_null() {
            unsafe { CloseHandle(mapping) };
            return None;
        }
        Some(move |path, bytes, length| Ring { path, start: view.Value.cast(), bytes, length, mapping })
    }

    #[cfg(not(any(unix, windows)))]
    fn map(_: &std::fs::File, _: usize) -> Option<fn(PathBuf, usize, usize) -> Ring> {
        None
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The picture in a slot, if the game named one that there is.
    pub fn slot(&self, index: u32) -> Option<&[u8]> {
        let at = (index < SLOTS).then(|| index as usize * self.bytes)?;
        debug_assert!(at + self.bytes <= self.length);
        // The game doesn't write a slot between naming it and getting it back.
        Some(unsafe { std::slice::from_raw_parts(self.start.add(at), self.bytes) })
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.start.cast_mut().cast(), self.length);
        }
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::{UnmapViewOfFile, MEMORY_MAPPED_VIEW_ADDRESS};
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.start.cast_mut().cast() });
            windows_sys::Win32::Foundation::CloseHandle(self.mapping);
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_game_writes_in_a_slot_is_read_here() {
        let Some(ring) = Ring::create("test-slots", 4, 2) else {
            eprintln!("no shared memory here: skipped");
            return;
        };
        use std::io::{Seek, Write};
        let mut game = std::fs::OpenOptions::new().write(true).open(ring.path()).unwrap();
        game.seek(std::io::SeekFrom::Start(12 * 2)).unwrap();
        game.write_all(&[7u8; 12]).unwrap();
        assert_eq!(ring.slot(2), Some(&[7u8; 12][..]));
        assert_eq!(ring.slot(1), Some(&[0u8; 12][..]));
        assert_eq!(ring.slot(SLOTS), None);
        let path = ring.path().to_owned();
        drop(ring);
        assert!(!path.exists());
    }

    #[test]
    fn what_a_killed_launcher_left_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        // No process has this number, and this one is running.
        let (left, ours, other) = (format!("{NAME}4294967294-0"), format!("{NAME}{}-0", std::process::id()), "podrace-other".to_owned());
        for name in [&left, &ours, &other] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        sweep(dir.path());
        let mut there: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        there.sort();
        let mut kept = vec![ours, other];
        kept.sort();
        assert_eq!(there, kept);
    }

    #[test]
    fn clean_up_removes_a_killed_launchers_shared_memory() {
        let Some(dir) = folder() else {
            eprintln!("no shared memory here: skipped");
            return;
        };
        let suffix = format!("test-cleanup-{}", std::process::id());
        let left = dir.join(format!("{NAME}4294967294-{suffix}"));
        let ours = dir.join(format!("{NAME}{}-{suffix}", std::process::id()));
        std::fs::write(&left, b"x").unwrap();
        std::fs::write(&ours, b"x").unwrap();
        clean_up();
        assert!(!left.exists());
        assert!(ours.exists());
        let _ = std::fs::remove_file(&ours);
    }

    #[test]
    fn a_picture_without_a_size_gets_no_ring() {
        assert!(Ring::create("test-odd", 3, 2).is_none());
    }
}
