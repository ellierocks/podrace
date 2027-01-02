// SPDX-License-Identifier: GPL-2.0-or-later
//! The folder a run plays in, made of links to the install with saves of its own.

use std::path::{Path, PathBuf};

use crate::pc::Install;
use super::{write_by, write_file, Saves};

/// Where a launcher runs the linked game from.
pub fn run_dir(data: &Path) -> PathBuf {
    data.join("pc-link")
}

/// Where a launcher plays back a PC replay from, isolated from the install and co-op saves.
pub fn playback_dir(data: &Path) -> PathBuf {
    data.join("pc-replay")
}

/// Removes temporary playback files without following the data link into the install.
pub fn cleanup(dir: &Path) {
    let _ = clear(dir);
}

/// True when `meta` (from `symlink_metadata`) is a symlink or a Windows reparse point such as an
/// NTFS junction. Rust's `FileType::is_symlink` is false for Windows junctions, so check the
/// reparse-point attribute explicitly to ensure cleanup never recurses into the real install.
fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

pub(super) fn clear_readonly(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            // For its owner only: set_readonly(false) would let everyone write to it here.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                perms.set_mode(perms.mode() | 0o200);
            }
            #[cfg(not(unix))]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

pub(super) fn plain_dir(dir: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
        Ok(meta) if is_link(&meta) => Err(std::io::Error::other("the run folder itself is a link")),
        Ok(_) => Ok(true),
    }
}

/// Empties `dir` without ever following a symlink or Windows junction into the install.
pub(super) fn clear(dir: &Path) -> std::io::Result<()> {
    if !plain_dir(dir)? {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if is_link(&meta) {
            // A Unix symlink is removed with remove_file; a Windows junction is a directory
            // reparse point and must be removed with remove_dir (never remove_dir_all).
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;
                if (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0 {
                    std::fs::remove_dir(&path)?;
                } else {
                    std::fs::remove_file(&path)?;
                }
            }
            #[cfg(not(windows))]
            {
                std::fs::remove_file(&path)?;
            }
        } else if meta.is_dir() {
            clear(&path)?;
            clear_readonly(&path);
            std::fs::remove_dir(&path)?;
        } else {
            clear_readonly(&path);
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Builds a Win32 `REPARSE_DATA_BUFFER` for an NTFS mount point (junction) targeting `target_wide`.
/// Works with spaces, `Program Files (x86)`, cmd metacharacters, non-ASCII UTF-16 paths and
/// cross-drive targets without invoking `cmd.exe` or needing administrator/Developer Mode rights.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn mount_point_reparse_data(target_wide: &[u16]) -> std::io::Result<Vec<u8>> {
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const MAX_REPARSE_DATA_BUFFER_SIZE: usize = 16 * 1024;
    const BACKSLASH: u16 = b'\\' as u16;
    const SLASH: u16 = b'/' as u16;
    const QUESTION: u16 = b'?' as u16;
    const COLON: u16 = b':' as u16;

    let mut normalized: Vec<u16> = target_wide
        .iter()
        .map(|&ch| if ch == SLASH { BACKSLASH } else { ch })
        .collect();
    let verbatim: &[u16] = &[BACKSLASH, BACKSLASH, QUESTION, BACKSLASH];
    let mut print = if let Some(rest) = normalized.strip_prefix(verbatim) {
        let is_unc = rest.len() >= 4
            && rest[0].to_ascii_lowercase_u16() == b'u' as u16
            && rest[1].to_ascii_lowercase_u16() == b'n' as u16
            && rest[2].to_ascii_lowercase_u16() == b'c' as u16
            && rest[3] == BACKSLASH;
        if is_unc {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Windows junctions require a local drive, not a network share",
            ));
        }
        rest.to_vec()
    } else if normalized.starts_with(&[BACKSLASH, BACKSLASH]) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Windows junctions require a local drive, not a network share",
        ));
    } else {
        std::mem::take(&mut normalized)
    };

    let has_drive = print.len() >= 3
        && u8::try_from(print[0]).is_ok_and(|b| b.is_ascii_alphabetic())
        && print[1] == COLON
        && print[2] == BACKSLASH;
    if !has_drive {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Windows junction target must be an absolute local drive path",
        ));
    }
    while print.len() > 3 && print.last() == Some(&BACKSLASH) {
        print.pop();
    }

    let mut substitute = Vec::with_capacity(4 + print.len());
    substitute.extend_from_slice(&[BACKSLASH, QUESTION, QUESTION, BACKSLASH]);
    substitute.extend_from_slice(&print);

    let sub_bytes = substitute.len() * 2;
    let print_bytes = print.len() * 2;
    let reparse_data_len = 8 + sub_bytes + 2 + print_bytes + 2;
    let total_len = 8 + reparse_data_len;
    if total_len > MAX_REPARSE_DATA_BUFFER_SIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Windows junction target path is too long",
        ));
    }

    let mut buf = Vec::with_capacity(total_len);
    buf.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buf.extend_from_slice(&(reparse_data_len as u16).to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&(sub_bytes as u16).to_le_bytes());
    buf.extend_from_slice(&((sub_bytes + 2) as u16).to_le_bytes());
    buf.extend_from_slice(&(print_bytes as u16).to_le_bytes());
    for unit in substitute {
        buf.extend_from_slice(&unit.to_le_bytes());
    }
    buf.extend_from_slice(&0u16.to_le_bytes());
    for unit in print {
        buf.extend_from_slice(&unit.to_le_bytes());
    }
    buf.extend_from_slice(&0u16.to_le_bytes());
    Ok(buf)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) trait AsciiLowerU16 {
    fn to_ascii_lowercase_u16(self) -> u16;
}

#[cfg(unix)]
pub(super) fn link_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Creates an NTFS junction directly via `FSCTL_SET_REPARSE_POINT`, needing no admin or Developer
/// Mode rights and avoiding `cmd.exe` quoting and codepage hazards.
#[cfg(windows)]
pub(super) fn link_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const FILE_SHARE_DELETE: u32 = 0x0000_0004;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *const c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: *mut c_void,
        ) -> *mut c_void;
        fn DeviceIoControl(
            device: *mut c_void,
            io_control_code: u32,
            in_buffer: *const c_void,
            in_buffer_size: u32,
            out_buffer: *mut c_void,
            out_buffer_size: u32,
            bytes_returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(object: *mut c_void) -> i32;
    }

    let abs = std::path::absolute(target)?;
    let target_wide: Vec<u16> = abs.as_os_str().encode_wide().collect();
    let buffer = mount_point_reparse_data(&target_wide)?;
    std::fs::create_dir(link)?;

    let abs_link = std::path::absolute(link).unwrap_or_else(|_| link.to_path_buf());
    let mut link_wide: Vec<u16> = abs_link.as_os_str().encode_wide().collect();
    link_wide.push(0);

    let result = unsafe {
        let handle = CreateFileW(
            link_wide.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            Err(std::io::Error::last_os_error())
        } else {
            let mut returned: u32 = 0;
            let ok = DeviceIoControl(
                handle,
                FSCTL_SET_REPARSE_POINT,
                buffer.as_ptr().cast(),
                buffer.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            );
            let err = if ok == 0 {
                Some(std::io::Error::last_os_error())
            } else {
                None
            };
            CloseHandle(handle);
            match err {
                None => Ok(()),
                Some(e) => Err(e),
            }
        }
    };
    if result.is_err() {
        let _ = std::fs::remove_dir(link);
    }
    result
}

/// Sets `dir` up to run the game with `saves`: its own executable and Bink, the install's data
/// linked in, and nothing left from the last run.
///
/// `kept`: the saves in it go back to the player's own afterwards, also after a power cut. So they are on the disk
/// before the game starts, or half of them could take the place of the whole. That's slow, so others don't wait for it.
pub fn prepare(dir: &Path, install: &Install, saves: &Saves, kept: bool) -> Result<(), String> {
    let fail = |what: &str, e: std::io::Error| format!("Couldn't {what} in {}: {e}", dir.display());
    if dir.try_exists().map_err(|e| fail("check the run folder", e))? {
        let run = dir.canonicalize().map_err(|e| fail("find the run folder", e))?;
        let root = install.root.canonicalize().map_err(|e| fail("find the game folder", e))?;
        if root.starts_with(&run) {
            return Err("Choose the original game folder outside Podrace's run folder.".into());
        }
    }
    clear(dir).map_err(|e| fail("clear the last run", e))?;
    std::fs::create_dir_all(dir).map_err(|e| fail("make the run folder", e))?;
    let root = std::path::absolute(&install.root).unwrap_or_else(|_| install.root.clone());
    let exe_dst = dir.join(crate::pc::EXE_NAME);
    std::fs::copy(&install.exe, &exe_dst).map_err(|e| fail("copy the game", e))?;
    clear_readonly(&exe_dst);
    for name in ["binkw32.dll", "lego_data"] {
        let Some(source) = crate::pc::entry(&root, name) else {
            return Err(format!("{name} is missing from {}", root.display()));
        };
        let target = dir.join(source.file_name().unwrap_or(name.as_ref()));
        if source.is_dir() {
            link_dir(&source, &target).map_err(|e| fail("link the game's data", e))?;
        } else {
            std::fs::copy(&source, &target).map_err(|e| fail("copy Bink", e))?;
            clear_readonly(&target);
        }
    }
    let write: fn(&Path, &[u8]) -> std::io::Result<()> =
        if kept { write_file } else { |path, bytes| std::fs::write(path, bytes) };
    write_by(write, dir, saves).map_err(|e| fail("write the saves", e))
}
