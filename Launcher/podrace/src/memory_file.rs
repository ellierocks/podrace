// SPDX-License-Identifier: GPL-2.0-or-later
//! What Podrace gives a game or an emulator to read or to fill that is never on the disk. The system drops it when the
//! last program that has it open is gone, however those end.
//!
//! On Linux it is a file without a name that only memory holds. Others open it by the launcher's own number for it,
//! under `/proc`, and then use it as any file, in Wine too. Windows has nothing like that, so there it is a piece of
//! shared memory with a name: [`DATA_AT`] bytes that begin with how many follow, and then those.
//! `Launcher/pc/memory-file.h` and `Core/Rollback/MemoryFile.h` open both kinds.

use std::io;

/// How the place of one begins on Windows.
#[cfg(windows)]
const PREFIX: &str = "memory:";
/// Views of shared memory begin at a multiple of this.
#[cfg(windows)]
const DATA_AT: usize = 64 << 10;

pub use system::{free, MemoryFile};

impl MemoryFile {
    pub fn with(bytes: &[u8]) -> io::Result<Self> {
        let file = Self::new(bytes.len() as u64)?;
        file.append(bytes)?;
        Ok(file)
    }

    /// All of it.
    pub fn read(&self) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; usize::try_from(self.len()?).map_err(io::Error::other)?];
        self.read_at(0, &mut bytes)?;
        Ok(bytes)
    }
}

impl io::Write for &MemoryFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.append(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(unix)]
mod system {
    use std::fs::File;
    use std::io::{self, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::FileExt;

    /// How much of the computer's memory programs can still get without others losing theirs.
    pub fn free() -> u64 {
        let about = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let free = about.lines().find_map(|line| line.strip_prefix("MemAvailable:")?.trim().strip_suffix(" kB")?.parse::<u64>().ok());
        free.unwrap_or(0) << 10
    }

    #[derive(Debug)]
    pub struct MemoryFile(File);

    impl MemoryFile {
        /// An empty one. `most`: what it may grow to, which costs nothing until it's there.
        pub fn new(_most: u64) -> io::Result<Self> {
            #[cfg(target_os = "linux")]
            let fd = unsafe { libc::memfd_create(c"podrace".as_ptr(), libc::MFD_CLOEXEC) };
            // Podrace isn't made for macOS, where the tests can still run.
            #[cfg(not(target_os = "linux"))]
            let fd = -1;
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: it was just made, and nothing else has it.
            Ok(Self(unsafe { File::from_raw_fd(fd) }))
        }

        /// What a program that this one starts opens. It has to be open there before this one lets go of it.
        pub fn place(&self) -> String {
            format!("/proc/{}/fd/{}", std::process::id(), self.0.as_raw_fd())
        }

        pub fn len(&self) -> io::Result<u64> {
            Ok(self.0.metadata()?.len())
        }

        pub fn read_at(&self, at: u64, bytes: &mut [u8]) -> io::Result<()> {
            self.0.read_exact_at(bytes, at)
        }

        pub(super) fn append(&self, bytes: &[u8]) -> io::Result<()> {
            (&self.0).write_all(bytes)
        }
    }
}

#[cfg(windows)]
mod system {
    use std::io;
    use std::sync::atomic::{AtomicU64, Ordering};

    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, VirtualAlloc, FILE_MAP_READ, FILE_MAP_WRITE, MEM_COMMIT,
        MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE, SEC_RESERVE,
    };

    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    use super::{DATA_AT, PREFIX};

    pub fn free() -> u64 {
        let mut about = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: it's as long as it says.
        if unsafe { GlobalMemoryStatusEx(&mut about) } == 0 {
            return 0;
        }
        about.ullAvailPhys
    }

    pub struct MemoryFile {
        mapping: HANDLE,
        /// Where its length is.
        start: MEMORY_MAPPED_VIEW_ADDRESS,
        name: String,
        most: u64,
    }

    impl std::fmt::Debug for MemoryFile {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str(&self.name)
        }
    }

    // SAFETY: the system's handle and the address are good on every thread, and the length is atomic.
    unsafe impl Send for MemoryFile {}
    unsafe impl Sync for MemoryFile {}

    /// Part of one.
    struct View {
        at: MEMORY_MAPPED_VIEW_ADDRESS,
        skip: usize,
    }

    impl Drop for View {
        fn drop(&mut self) {
            // SAFETY: it was mapped below.
            unsafe { UnmapViewOfFile(self.at) };
        }
    }

    impl MemoryFile {
        pub fn new(most: u64) -> io::Result<Self> {
            static MADE: AtomicU64 = AtomicU64::new(0);
            let name =
                format!("Local\\podrace-{:032x}-{}", fastrand::u128(..), MADE.fetch_add(1, Ordering::Relaxed));
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let size = most + DATA_AT as u64;
            // SAFETY: the name ends with 0, and the results are checked. Reserved memory counts only once it's committed.
            unsafe {
                let mapping = CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    std::ptr::null(),
                    PAGE_READWRITE | SEC_RESERVE,
                    (size >> 32) as u32,
                    size as u32,
                    wide.as_ptr(),
                );
                if mapping.is_null() {
                    return Err(io::Error::last_os_error());
                }
                // Somebody else's with this name isn't to be trusted.
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    CloseHandle(mapping);
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                let start = MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, DATA_AT);
                if start.Value.is_null() || VirtualAlloc(start.Value, DATA_AT, MEM_COMMIT, PAGE_READWRITE).is_null() {
                    let error = io::Error::last_os_error();
                    CloseHandle(mapping);
                    return Err(error);
                }
                Ok(Self { mapping, start, name, most })
            }
        }

        pub fn place(&self) -> String {
            format!("{PREFIX}{}", self.name)
        }

        fn length(&self) -> &AtomicU64 {
            // SAFETY: the view begins with it, is aligned, and lasts as long as this does.
            unsafe { AtomicU64::from_ptr(self.start.Value.cast()) }
        }

        pub fn len(&self) -> io::Result<u64> {
            // Another program may have written there.
            Ok(self.length().load(Ordering::Acquire).min(self.most))
        }

        fn view(&self, at: u64, size: usize) -> io::Result<View> {
            let from = DATA_AT as u64 + at;
            let skip = (from % DATA_AT as u64) as usize;
            let begin = from - skip as u64;
            // SAFETY: the caller stays inside what it asks for here.
            let view = unsafe {
                MapViewOfFile(self.mapping, FILE_MAP_READ | FILE_MAP_WRITE, (begin >> 32) as u32, begin as u32, skip + size)
            };
            if view.Value.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(View { at: view, skip })
        }

        pub fn read_at(&self, at: u64, bytes: &mut [u8]) -> io::Result<()> {
            if at.checked_add(bytes.len() as u64).is_none_or(|end| self.len().is_ok_and(|len| end > len)) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if bytes.is_empty() {
                return Ok(());
            }
            let view = self.view(at, bytes.len())?;
            // SAFETY: that much is mapped, and committed as it is before the length.
            unsafe {
                std::ptr::copy_nonoverlapping(view.at.Value.cast::<u8>().add(view.skip), bytes.as_mut_ptr(), bytes.len())
            };
            Ok(())
        }

        pub(super) fn append(&self, bytes: &[u8]) -> io::Result<()> {
            let at = self.len()?;
            if bytes.len() as u64 > self.most - at {
                return Err(io::ErrorKind::StorageFull.into());
            }
            if bytes.is_empty() {
                return Ok(());
            }
            let view = self.view(at, bytes.len())?;
            // SAFETY: that much is mapped, and committed here.
            unsafe {
                let to = view.at.Value.cast::<u8>().add(view.skip);
                if VirtualAlloc(to.cast(), bytes.len(), MEM_COMMIT, PAGE_READWRITE).is_null() {
                    return Err(io::Error::last_os_error());
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
            }
            self.length().store(at + bytes.len() as u64, Ordering::Release);
            Ok(())
        }
    }

    impl Drop for MemoryFile {
        fn drop(&mut self) {
            // SAFETY: both are this one's. What other programs have open stays until they close it.
            unsafe {
                UnmapViewOfFile(self.start);
                CloseHandle(self.mapping);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn grows_and_gives_back_what_was_put_in() {
        let file = MemoryFile::new(1 << 32).unwrap();
        assert_eq!(file.len().unwrap(), 0);
        let part: Vec<u8> = (0..200_000u32).map(|i| (i * 7) as u8).collect();
        (&file).write_all(&part).unwrap();
        (&file).write_all(b"and more").unwrap();
        assert_eq!(file.len().unwrap(), 200_008);
        assert_eq!(file.read().unwrap(), [&part[..], b"and more"].concat());
        let mut some = [0; 10];
        file.read_at(70_000, &mut some).unwrap();
        assert_eq!(some, part[70_000..70_010]);
        assert!(file.read_at(200_000, &mut some).is_err());
    }

    /// As a game does.
    #[cfg(target_os = "linux")]
    #[test]
    fn another_program_opens_it_and_it_is_nowhere_on_the_disk() {
        let file = MemoryFile::with(b"a run").unwrap();
        let read = std::process::Command::new("cat").arg(file.place()).output().unwrap();
        assert_eq!(read.stdout, b"a run");
        let real = std::fs::read_link(file.place()).unwrap();
        assert!(!real.exists(), "{real:?}");
    }
}
