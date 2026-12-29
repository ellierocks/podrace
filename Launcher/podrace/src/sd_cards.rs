//! The SD cards in this computer, and podrace.dol on them.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const RECORDER: &str = "podrace.dol";
/// What a full-length recording reserves, and a little for the folders (dol/card.c).
const NEEDS: u64 = 17 << 20;
/// Cards up to 2 GB are addressed in another way, which the recorder can't write.
const SMALLEST: u64 = 2 << 30;
/// Before the recorder's version in the file (dol/main.c). Those without it are version 0.
const VERSION_MARK: &[u8] = b"podrace.dol version ";

/// A mounted FAT, exFAT or NTFS file system.
#[derive(Clone, Debug, Default)]
pub struct Mount {
    pub root: PathBuf,
    /// One that the Wii can read.
    pub fat: bool,
    /// Nothing can be written to it.
    pub locked: bool,
    /// It's on a card, a stick or in a reader.
    pub removable: bool,
}

/// Why a card can't be used in the Wii as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    NotFat32,
    TooSmall,
    Locked,
    Full,
}

impl Problem {
    pub fn text(self) -> &'static str {
        match self {
            Self::NotFat32 => "This card isn't FAT32, so the Wii can't read it. Format it as FAT32 first, which erases it.",
            Self::TooSmall => "This card is too small. Use an SDHC card, which has at least 4 GB.",
            Self::Locked => {
                "This card can't be written to. Slide the switch on its side away from Lock and put it back in. If that \
                 doesn't help, check it for errors."
            }
            Self::Full => "This card is full. A recording needs 17 MB.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recorder {
    Missing,
    /// Not the one that came with this Podrace, nor a later one.
    Old,
    Ready,
}

#[derive(Clone, Debug)]
pub struct Card {
    pub root: PathBuf,
    pub name: String,
    pub free: Option<u64>,
    pub problem: Option<Problem>,
    pub recorder: Recorder,
    /// The recorder has been on it, or recorded to it.
    pub used: bool,
}

impl Card {
    pub fn label(&self) -> String {
        match self.free {
            Some(free) => format!("{} · {} free", self.name, crate::replays::format_size(free)),
            None => self.name.clone(),
        }
    }
}

/// The recorder that came with Podrace.
pub fn bundled() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.parent()?.join(RECORDER);
    path.is_file().then_some(path)
}

fn version(dol: &[u8]) -> u32 {
    let Some(at) = dol.windows(VERSION_MARK.len()).position(|w| w == VERSION_MARK) else { return 0 };
    let digits = dol[at + VERSION_MARK.len()..].iter().take_while(|c| c.is_ascii_digit()).take(9);
    digits.fold(0, |n, c| n * 10 + u32::from(c - b'0'))
}

fn recorder(root: &Path, bundled: Option<&[u8]>) -> Recorder {
    let Ok(on_card) = fs::read(root.join(RECORDER)) else { return Recorder::Missing };
    match bundled {
        Some(ours) if on_card != ours && version(&on_card) <= version(ours) => Recorder::Old,
        _ => Recorder::Ready,
    }
}

/// The cards among `mounts`, those that have been used for this first.
pub fn cards(mounts: &[Mount]) -> Vec<Card> {
    let ours = bundled().and_then(|path| fs::read(path).ok());
    find(mounts, ours.as_deref(), space)
}

fn find(mounts: &[Mount], ours: Option<&[u8]>, space: impl Fn(&Path) -> Option<(u64, u64)>) -> Vec<Card> {
    let mut cards: Vec<Card> = mounts
        .iter()
        .filter_map(|mount| {
            let root = &mount.root;
            let used = root.join(RECORDER).is_file() || root.join("podrace/replays").is_dir();
            if !used && !mount.removable {
                return None;
            }
            let space = space(root);
            let recorder = recorder(root, ours);
            let problem = if !mount.fat {
                Some(Problem::NotFat32)
            } else if space.is_some_and(|(size, _)| size <= SMALLEST) {
                Some(Problem::TooSmall)
            } else if mount.locked {
                Some(Problem::Locked)
            } else {
                space.is_some_and(|(_, free)| free < NEEDS).then_some(Problem::Full)
            };
            let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy();
            let name = name.trim_end_matches('\\').to_string();
            Some(Card { root: root.clone(), name, free: space.map(|(_, free)| free), problem, recorder, used })
        })
        .collect();
    cards.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.root.cmp(&b.root)));
    cards
}

/// Changes when a card is put in, taken out or locked, or its podrace.dol changes.
pub fn sign(mounts: &[Mount], hash: &mut Sha256) {
    let mut mounts: Vec<_> = mounts.iter().filter(|m| m.removable).collect();
    mounts.sort_by(|a, b| a.root.cmp(&b.root));
    for mount in mounts {
        hash.update(mount.root.as_os_str().as_encoded_bytes());
        hash.update([0, mount.fat.into(), mount.locked.into()]);
        if let Ok(meta) = fs::metadata(mount.root.join(RECORDER)) {
            let changed = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            hash.update(meta.len().to_le_bytes());
            hash.update(changed.map_or(0, |t| t.as_secs()).to_le_bytes());
        }
    }
}

/// Puts the recorder on a card, whole or not at all.
pub fn install(src: &Path, root: &Path) -> io::Result<()> {
    let data = fs::read(src)?;
    let temp = root.join("podrace.dol.new");
    let written = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(&data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, root.join(RECORDER))?;
        // The new name is only in the folder. Windows can't open one, and doesn't hold it back.
        #[cfg(unix)]
        fs::File::open(root)?.sync_all()?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

/// What to tell a player whose card couldn't be written.
pub fn why(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::ReadOnlyFilesystem | io::ErrorKind::PermissionDenied => Problem::Locked.text().into(),
        io::ErrorKind::StorageFull => Problem::Full.text().into(),
        _ => error.to_string(),
    }
}

/// A file system's size and what's free, in bytes.
#[cfg(unix)]
fn space(root: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(root.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path ends in a zero, and `stat` is only read once the call has filled it in.
    let stat = unsafe {
        if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    // Their types differ between systems.
    #[allow(clippy::unnecessary_cast)]
    let (block, all, free) = (stat.f_frsize as u64, stat.f_blocks as u64, stat.f_bavail as u64);
    Some((all * block, free * block))
}

#[cfg(windows)]
fn space(root: &Path) -> Option<(u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let (mut free, mut all) = (0, 0);
    // SAFETY: the path ends in a zero, and the numbers outlive the call.
    let ok = unsafe { GetDiskFreeSpaceExW(wide(root).as_ptr(), &mut free, &mut all, std::ptr::null_mut()) };
    (ok != 0).then_some((all, free))
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[cfg(target_os = "linux")]
pub fn mounts() -> Vec<Mount> {
    let table = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    // Whether a drive, by its numbers, comes out: a card slot's own controller doesn't call it removable.
    let removable = |device: &str| {
        let Ok(path) = fs::canonicalize(Path::new("/sys/dev/block").join(device)) else { return false };
        let on_bus = path.to_string_lossy().split('/').any(|part| part.starts_with("usb") || part.starts_with("mmcblk"));
        let flag = |dir: &Path| fs::read_to_string(dir.join("removable")).is_ok_and(|s| s.trim() == "1");
        on_bus || flag(&path) || path.parent().is_some_and(flag)
    };
    table.lines().filter_map(|line| parse_mount(line, removable)).collect()
}

/// One line of /proc/self/mountinfo.
#[cfg(target_os = "linux")]
fn parse_mount(line: &str, removable: impl Fn(&str) -> bool) -> Option<Mount> {
    let (fields, kind) = line.split_once(" - ")?;
    let mut kind = kind.split_whitespace();
    let system = kind.next()?;
    if !matches!(system, "vfat" | "exfat" | "fuseblk" | "ntfs" | "ntfs3" | "msdos") {
        return None;
    }
    let read_only = |options: Option<&str>| options.is_some_and(|o| o.split(',').any(|o| o == "ro"));
    let mut fields = fields.split_whitespace().skip(2);
    let device = fields.next()?;
    let root = PathBuf::from(fields.nth(1)?.replace("\\040", " ").replace("\\134", "\\"));
    let locked = read_only(fields.next()) || read_only(kind.nth(1));
    let removable = removable(device) && !["/boot", "/efi"].iter().any(|boot| root.starts_with(boot));
    Some(Mount { root, fat: matches!(system, "vfat" | "msdos"), locked, removable })
}

#[cfg(windows)]
pub fn mounts() -> Vec<Mount> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    const READ_ONLY_VOLUME: u32 = 0x0008_0000;
    (b'A'..=b'Z')
        .filter_map(|letter| {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            let name = wide(&root);
            // SAFETY: the path ends in a zero, and each buffer is as long as the call is told.
            let kind = unsafe { GetDriveTypeW(name.as_ptr()) };
            // A USB adapter can look like a disk of the PC.
            if !matches!(kind, REMOVABLE | FIXED) {
                return None;
            }
            let (mut flags, mut system) = (0, [0u16; 32]);
            let none = std::ptr::null_mut();
            let ok = unsafe {
                GetVolumeInformationW(name.as_ptr(), none, 0, none.cast(), none.cast(), &mut flags, system.as_mut_ptr(), 32)
            };
            // A reader without a card in it.
            if ok == 0 {
                return None;
            }
            let system = String::from_utf16_lossy(&system);
            Some(Mount {
                root,
                fat: system.starts_with("FAT"),
                locked: flags & READ_ONLY_VOLUME != 0,
                removable: kind == REMOVABLE,
            })
        })
        .collect()
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn mounts() -> Vec<Mount> {
    let dirs = fs::read_dir("/Volumes").into_iter().flatten().flatten();
    dirs.map(|e| Mount { root: e.path(), fat: true, locked: false, removable: true }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn mounts_are_read_from_the_table() {
        let any = |_: &str| true;
        let card = "644 32 8:17 / /run/media/me/MY\\040CARD rw,nosuid,nodev,relatime shared:348 - vfat /dev/sdb1 ro,uid=1000";
        let mount = parse_mount(card, any).unwrap();
        assert_eq!(mount.root, Path::new("/run/media/me/MY CARD"));
        assert!(mount.fat && mount.locked && mount.removable);
        let writable = parse_mount(&card.replace(" ro,", " rw,").replace("vfat", "exfat"), any).unwrap();
        assert!(!writable.fat && !writable.locked);
        assert!(!parse_mount(card, |_| false).unwrap().removable);
        assert!(!parse_mount(&card.replace("/run/media/me/MY\\040CARD", "/boot/efi"), any).unwrap().removable);
        assert!(parse_mount(&card.replace("vfat", "ext4"), any).is_none());
    }

    #[test]
    fn a_card_says_what_is_wrong_with_it_and_which_recorder_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| {
            let root = dir.path().join(name);
            fs::create_dir_all(&root).unwrap();
            root
        };
        let mount = |name: &str| Mount { root: at(name), fat: true, locked: false, removable: true };
        let ours = b"..podrace.dol version 2\0..".as_slice();
        fs::write(at("used").join(RECORDER), b"made before versions").unwrap();
        fs::write(at("same").join(RECORDER), ours).unwrap();
        fs::write(at("later").join(RECORDER), b"podrace.dol version 10").unwrap();
        let mounts = [
            mount("blank"),
            Mount { fat: false, locked: true, ..mount("exfat") },
            Mount { locked: true, ..mount("locked") },
            mount("small"),
            mount("full"),
            Mount { removable: false, ..mount("disk") },
            mount("used"),
            mount("same"),
            mount("later"),
        ];
        let space = |root: &Path| match root.file_name().unwrap().to_str().unwrap() {
            "small" => Some((1 << 30, 1 << 30)),
            "full" => Some((32 << 30, 1 << 20)),
            _ => Some((32 << 30, 8 << 30)),
        };
        let cards = find(&mounts, Some(ours), space);
        let found: Vec<_> = cards.iter().map(|c| (c.name.as_str(), c.problem, c.recorder)).collect();
        let missing = |name, problem| (name, Some(problem), Recorder::Missing);
        assert_eq!(found, [
            ("later", None, Recorder::Ready),
            ("same", None, Recorder::Ready),
            ("used", None, Recorder::Old),
            ("blank", None, Recorder::Missing),
            missing("exfat", Problem::NotFat32),
            missing("full", Problem::Full),
            missing("locked", Problem::Locked),
            missing("small", Problem::TooSmall),
        ]);
        // A Podrace that came without a recorder can't tell.
        assert!(find(&mounts, None, space).iter().all(|c| c.recorder != Recorder::Old));
    }

    #[test]
    fn the_recorder_replaces_an_old_one_and_leaves_nothing_else() {
        let (from, card) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let src = from.path().join("ours.dol");
        fs::write(&src, b"new").unwrap();
        fs::write(card.path().join(RECORDER), b"an old one").unwrap();
        install(&src, card.path()).unwrap();
        assert_eq!(fs::read(card.path().join(RECORDER)).unwrap(), b"new");
        assert_eq!(fs::read_dir(card.path()).unwrap().count(), 1);
        assert!(install(&src, &card.path().join("gone")).is_err());
    }
}
