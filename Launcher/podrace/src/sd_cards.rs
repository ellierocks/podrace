//! The SD cards in this computer, and Podrace's recorders on them.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const RECORDER: &str = "podrace.dol";
/// Podrace for Wii's folder on a card, where the Homebrew Channel looks for it.
pub const WII_APP: &str = "apps/podrace";
/// Its files: the program, then what the Homebrew Channel shows of it.
const WII_FILES: [&str; 3] = ["boot.dol", "meta.xml", "icon.png"];
/// Where it is published, for a Podrace that came without it.
pub const WII_RELEASES: &str = "https://github.com/ellierocks/Nintendont/releases";
/// What a full-length recording reserves, and a little for the folders (dol/card.c).
const NEEDS: u64 = 17 << 20;
/// Cards up to 2 GB are addressed in another way, which the recorder can't write.
const SMALLEST: u64 = 2 << 30;
/// Before the recorder's version in the file (dol/main.c). Those without it are version 0.
const VERSION_MARK: &[u8] = b"podrace.dol version ";
/// Before Podrace for Wii's version in its meta.xml.
const WII_VERSION_MARK: &[u8] = b"<version>";

/// How a Wii records a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Way {
    /// Podrace for Wii, from the Homebrew Channel, onto the card in the Wii's own slot.
    #[default]
    Wii,
    /// podrace.dol, from Swiss, onto a card in memory card slot B.
    Swiss,
}

impl Way {
    /// What goes on the card.
    pub fn name(self) -> &'static str {
        match self {
            Self::Wii => "Podrace for Wii",
            Self::Swiss => "podrace.dol",
        }
    }
}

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
    /// What stops either way of recording on it.
    pub problem: Option<Problem>,
    /// Too small for podrace.dol, which can only write to SDHC cards.
    pub small: bool,
    /// podrace.dol on it.
    pub recorder: Recorder,
    /// Podrace for Wii on it.
    pub wii_app: Recorder,
    /// A recorder has been on it, or recorded to it.
    pub used: bool,
}

impl Card {
    pub fn has(&self, way: Way) -> Recorder {
        match way {
            Way::Wii => self.wii_app,
            Way::Swiss => self.recorder,
        }
    }

    /// Why it can't record this way as it is.
    pub fn problem_for(&self, way: Way) -> Option<Problem> {
        match self.problem {
            Some(Problem::NotFat32) => self.problem,
            _ if self.small && way == Way::Swiss => Some(Problem::TooSmall),
            problem => problem,
        }
    }

    /// The way it was set up for. Podrace for Wii when it wasn't.
    pub fn way(&self) -> Way {
        if self.wii_app == Recorder::Missing && self.recorder != Recorder::Missing { Way::Swiss } else { Way::Wii }
    }

    pub fn label(&self) -> String {
        match self.free {
            Some(free) => format!("{} · {} free", self.name, crate::replays::format_size(free)),
            None => self.name.clone(),
        }
    }
}

/// The recorder that came with Podrace: podrace.dol, or the folder of Podrace for Wii's files.
pub fn bundled(way: Way) -> Option<PathBuf> {
    let beside = std::env::current_exe().ok()?.parent()?.to_path_buf();
    match way {
        Way::Swiss => Some(beside.join(RECORDER)).filter(|path| path.is_file()),
        Way::Wii => Some(beside.join("wii")).filter(|dir| WII_FILES.iter().all(|name| dir.join(name).is_file())),
    }
}

/// What came with Podrace, to tell an older one on a card by: podrace.dol, and Podrace for Wii's
/// program and meta.xml.
#[derive(Default)]
struct Ours {
    dol: Option<Vec<u8>>,
    wii: Option<[Vec<u8>; 2]>,
}

/// The number that follows `mark`. Files without one are version 0.
fn version(file: &[u8], mark: &[u8]) -> u32 {
    let Some(at) = file.windows(mark.len()).position(|w| w == mark) else { return 0 };
    let digits = file[at + mark.len()..].iter().take_while(|c| c.is_ascii_digit()).take(9);
    digits.fold(0, |n, c| n * 10 + u32::from(c - b'0'))
}

fn recorder(root: &Path, bundled: Option<&[u8]>) -> Recorder {
    let Ok(on_card) = fs::read(root.join(RECORDER)) else { return Recorder::Missing };
    match bundled {
        Some(ours) if on_card != ours && version(&on_card, VERSION_MARK) <= version(ours, VERSION_MARK) => Recorder::Old,
        _ => Recorder::Ready,
    }
}

fn wii_app(root: &Path, bundled: Option<&[Vec<u8>; 2]>) -> Recorder {
    let dir = root.join(WII_APP);
    let Ok(program) = fs::read(dir.join(WII_FILES[0])) else { return Recorder::Missing };
    let meta = fs::read(dir.join(WII_FILES[1])).unwrap_or_default();
    match bundled {
        Some([ours, ours_meta])
            if (&program != ours || &meta != ours_meta)
                && version(&meta, WII_VERSION_MARK) <= version(ours_meta, WII_VERSION_MARK) =>
        {
            Recorder::Old
        }
        _ => Recorder::Ready,
    }
}

/// The cards among `mounts`, those that have been used for this first.
pub fn cards(mounts: &[Mount]) -> Vec<Card> {
    let wii = bundled(Way::Wii).and_then(|dir| Some([fs::read(dir.join(WII_FILES[0])).ok()?, fs::read(dir.join(WII_FILES[1])).ok()?]));
    let ours = Ours { dol: bundled(Way::Swiss).and_then(|path| fs::read(path).ok()), wii };
    find(mounts, &ours, space)
}

fn find(mounts: &[Mount], ours: &Ours, space: impl Fn(&Path) -> Option<(u64, u64)>) -> Vec<Card> {
    let mut cards: Vec<Card> = mounts
        .iter()
        .filter_map(|mount| {
            let root = &mount.root;
            let recorder = recorder(root, ours.dol.as_deref());
            let wii_app = wii_app(root, ours.wii.as_ref());
            let used = [recorder, wii_app] != [Recorder::Missing; 2] || root.join("podrace/replays").is_dir();
            if !used && !mount.removable {
                return None;
            }
            let space = space(root);
            let problem = if !mount.fat {
                Some(Problem::NotFat32)
            } else if mount.locked {
                Some(Problem::Locked)
            } else {
                space.is_some_and(|(_, free)| free < NEEDS).then_some(Problem::Full)
            };
            let small = space.is_some_and(|(size, _)| size <= SMALLEST);
            let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy();
            let name = name.trim_end_matches('\\').to_string();
            let free = space.map(|(_, free)| free);
            Some(Card { root: root.clone(), name, free, problem, small, recorder, wii_app, used })
        })
        .collect();
    cards.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.root.cmp(&b.root)));
    cards
}

/// Changes when a card is put in, taken out or locked, or a recorder on it changes.
pub fn sign(mounts: &[Mount], hash: &mut Sha256) {
    let mut mounts: Vec<_> = mounts.iter().filter(|m| m.removable).collect();
    mounts.sort_by(|a, b| a.root.cmp(&b.root));
    for mount in mounts {
        hash.update(mount.root.as_os_str().as_encoded_bytes());
        hash.update([0, mount.fat.into(), mount.locked.into()]);
        let wii = Path::new(WII_APP);
        for (which, file) in [RECORDER.into(), wii.join(WII_FILES[0]), wii.join(WII_FILES[1])].iter().enumerate() {
            if let Ok(meta) = fs::metadata(mount.root.join(file)) {
                let changed = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                hash.update([which as u8]);
                hash.update(meta.len().to_le_bytes());
                hash.update(changed.map_or(0, |t| t.as_secs()).to_le_bytes());
            }
        }
    }
}

/// Puts a recorder on a card. `src` is what `bundled` gave for this way.
pub fn install(way: Way, src: &Path, root: &Path) -> io::Result<()> {
    // A card that was taken out leaves no folder to make others in.
    if !root.is_dir() {
        return Err(io::ErrorKind::NotFound.into());
    }
    match way {
        Way::Swiss => put(&fs::read(src)?, &root.join(RECORDER)),
        Way::Wii => {
            // All read first, so a card is left as it was when Podrace's own copy is short of a file.
            let files = WII_FILES.iter().map(|name| fs::read(src.join(name))).collect::<io::Result<Vec<_>>>()?;
            let dir = root.join(WII_APP);
            fs::create_dir_all(&dir)?;
            // The program last: it is what says which version the card has.
            WII_FILES.iter().zip(&files).rev().try_for_each(|(name, data)| put(data, &dir.join(name)))
        }
    }
}

/// Writes a file on a card, whole or not at all.
fn put(data: &[u8], to: &Path) -> io::Result<()> {
    let mut temp = to.as_os_str().to_owned();
    temp.push(".new");
    let temp = PathBuf::from(temp);
    let written = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, to)?;
        // The new name is only in the folder. Windows can't open one, and doesn't hold it back.
        #[cfg(unix)]
        if let Some(folder) = to.parent() {
            fs::File::open(folder)?.sync_all()?;
        }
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
        // Podrace for Wii, by the version in its meta.xml.
        let app = |name: &str, program: &[u8], version: &str| {
            let dir = at(name).join(WII_APP);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("boot.dol"), program).unwrap();
            fs::write(dir.join("meta.xml"), format!("<app version=\"1\"><version>{version}</version></app>")).unwrap();
        };
        app("used", b"an early one", "0.1");
        app("same", b"program", "3");
        app("later", b"another", "12");
        let ours_wii = [b"program".to_vec(), b"<app version=\"1\"><version>3</version></app>".to_vec()];
        let ours = Ours { dol: Some(ours.to_vec()), wii: Some(ours_wii) };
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
        let cards = find(&mounts, &ours, space);
        let found: Vec<_> = cards.iter().map(|c| (c.name.as_str(), c.problem_for(Way::Swiss), c.recorder)).collect();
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
        let apps: Vec<_> = cards.iter().take(4).map(|c| (c.wii_app, c.way())).collect();
        let ready = (Recorder::Ready, Way::Wii);
        assert_eq!(apps, [ready, ready, (Recorder::Old, Way::Wii), (Recorder::Missing, Way::Wii)]);
        // Only podrace.dol needs an SDHC card.
        let small = cards.iter().find(|c| c.name == "small").unwrap();
        assert_eq!((small.problem_for(Way::Wii), small.problem), (None, None));
        // A card that only has podrace.dol was set up for Swiss.
        fs::remove_dir_all(at("same").join("apps")).unwrap();
        assert_eq!(find(&mounts, &ours, space)[1].way(), Way::Swiss);
        // A Podrace that came without a recorder can't tell.
        let none = find(&mounts, &Ours::default(), space);
        assert!(none.iter().all(|c| c.recorder != Recorder::Old && c.wii_app != Recorder::Old));
    }

    #[test]
    fn the_recorder_replaces_an_old_one_and_leaves_nothing_else() {
        let (from, card) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let src = from.path().join("ours.dol");
        fs::write(&src, b"new").unwrap();
        fs::write(card.path().join(RECORDER), b"an old one").unwrap();
        install(Way::Swiss, &src, card.path()).unwrap();
        assert_eq!(fs::read(card.path().join(RECORDER)).unwrap(), b"new");
        assert_eq!(fs::read_dir(card.path()).unwrap().count(), 1);
        assert!(install(Way::Swiss, &src, &card.path().join("gone")).is_err());
    }

    #[test]
    fn podrace_for_wii_goes_where_the_homebrew_channel_looks() {
        let (from, card) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        // Podrace's own copy is short of a file: the card stays as it was.
        fs::write(from.path().join("boot.dol"), b"program").unwrap();
        fs::write(from.path().join("meta.xml"), b"<version>2</version>").unwrap();
        assert!(install(Way::Wii, from.path(), card.path()).is_err());
        assert_eq!(fs::read_dir(card.path()).unwrap().count(), 0);
        fs::write(from.path().join("icon.png"), b"picture").unwrap();
        // Over an older one, and beside another app.
        let app = card.path().join(WII_APP);
        fs::create_dir_all(card.path().join("apps/other")).unwrap();
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("boot.dol"), b"an old one").unwrap();
        install(Way::Wii, from.path(), card.path()).unwrap();
        let mut names: Vec<_> = fs::read_dir(&app).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["boot.dol", "icon.png", "meta.xml"]);
        assert_eq!(fs::read(app.join("boot.dol")).unwrap(), b"program");
        assert!(card.path().join("apps/other").is_dir());
        // A card that was taken out gets no folders made in its place.
        assert!(install(Way::Wii, from.path(), &card.path().join("gone")).is_err());
        assert!(!card.path().join("gone").exists());
    }
}
