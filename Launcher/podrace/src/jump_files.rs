//! The files that make a jump in a replay instant: `pc-seek` has PC's and the emulator's `Cache/ReplaySeek` has
//! GameCube's. A build opens only its own, so each keeps them in a folder named after it, and the others' go when
//! Podrace starts. What is deleted here can always be made again. Everything else in these folders stays.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::settings::Dirs;
use crate::{jump_pack, pc, pc_replays, replays};

/// What the files of one version of the game are like.
struct Kind {
    extensions: &'static [&'static str],
    magic: &'static [u8],
}

pub const PC_EXTENSION: &str = "seek";
/// `Launcher/pc/replay-cache.c` writes them, and `jump_pack` packs them, with the same beginning.
const PC: Kind = Kind { extensions: &[PC_EXTENSION, jump_pack::EXTENSION], magic: b"PODRSEEK" };
const GC_EXTENSION: &str = "seekcache";
/// `StateStore.cpp` writes them.
const GC: Kind = Kind { extensions: &[GC_EXTENSION], magic: b"PRSC" };
/// The emulator leaves an empty file with this at the end of its name beside one that it no longer trusts.
const DISTRUSTED: &str = ".seekcache.distrusted";

fn pc_root(data: &Path) -> PathBuf {
    data.join("pc-seek")
}

fn gc_root(user: &Path) -> PathBuf {
    user.join("Cache/ReplaySeek")
}

/// The first 16 digits of a sum, which are enough for a name.
pub fn name(sum: Sha256) -> String {
    sum.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Of what this has and then how much that is, as what follows in the sum mustn't pass for more of it.
fn sum_of(mut of: impl Read) -> io::Result<Sha256> {
    let mut sum = Sha256::new();
    let len = io::copy(&mut of, &mut sum)?;
    sum.update(len.to_le_bytes());
    Ok(sum)
}

/// Where the PC game that is installed keeps its files. Its DLL has all the code that they depend on.
pub fn pc_folder(data: &Path) -> Result<PathBuf, String> {
    let runner = pc::find_runner()?;
    let code = File::open(runner.with_extension("dll")).or_else(|_| File::open(&runner));
    let sum = code.and_then(sum_of).map_err(|e| e.to_string())?;
    Ok(pc_root(data).join(name(sum)))
}

/// Where this emulator keeps its files. One that can't be read gets the folder that they were all in before.
pub fn gc_folder(user: &Path, emulator: &Path) -> PathBuf {
    let root = gc_root(user);
    gc_build(emulator).map_or(root.clone(), |build| root.join(build))
}

fn gc_build(emulator: &Path) -> io::Result<String> {
    type Known = (PathBuf, u64, SystemTime, String);
    // It is large, and a game's start shouldn't wait for it again. A checksum does, which costs an old processor
    // nothing either: what the emulator finds in a file says too which build that is for.
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = File::open(emulator)?;
    let about = file.metadata()?;
    let (size, time) = (about.len(), about.modified()?);
    if let Some((_, _, _, build)) = known.as_ref().filter(|k| (k.0.as_path(), k.1, k.2) == (emulator, size, time)) {
        return Ok(build.clone());
    }
    let mut sum = crc32fast::Hasher::new();
    let mut part = vec![0; 256 << 10];
    loop {
        match file.read(&mut part)? {
            0 => break,
            read => sum.update(&part[..read]),
        }
    }
    let build = format!("{:08x}{:08x}", size as u32, sum.finalize());
    *known = Some((emulator.into(), size, time, build.clone()));
    Ok(build)
}

/// What a PC recording's files begin with, and the sum to go on from. Reads all of it, as its game wrote it: it is
/// the same once the recording is packed.
pub fn pc_recording(file: File) -> io::Result<(String, Sha256)> {
    let (same, before) = (file.try_clone()?, file.metadata()?.len());
    let sum = sum_of(pc_replays::as_recorded(file)?)?;
    if same.metadata()?.len() != before {
        return Err(io::Error::other("The recording changed while it was opening."));
    }
    Ok((name(sum.clone()), sum))
}

/// Deletes what the installed builds can't open, unseen. With a build missing nothing is known about its files.
pub fn clean_up(dirs: &Dirs, emulator: Option<PathBuf>) -> std::thread::JoinHandle<()> {
    let (data, user) = (dirs.data.clone(), dirs.user.clone());
    std::thread::spawn(move || {
        if let Ok(folder) = pc_folder(&data) {
            keep_build(&pc_root(&data), &PC, &folder);
        }
        let gc = gc_root(&user);
        // Most players have nothing in there, so the emulator needn't be read.
        if fs::read_dir(&gc).is_ok_and(|mut found| found.next().is_some()) {
            if let Some(Ok(build)) = emulator.map(|emulator| gc_build(&emulator)) {
                keep_build(&gc, &GC, &gc.join(build));
            }
        }
    })
}

fn entries(folder: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(folder).into_iter().flatten().filter_map(Result::ok)
}

/// The folders of builds. A link isn't one, wherever it goes.
fn builds(root: &Path) -> impl Iterator<Item = PathBuf> {
    let named = |name: &str| name.len() == 16 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    entries(root)
        .filter(move |e| e.file_name().to_str().is_some_and(named) && e.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|e| e.path())
}

/// Deletes the files of every build but the one in the folder `keep`, and those from before builds had folders.
fn keep_build(root: &Path, kind: &Kind, keep: &Path) {
    for entry in entries(root) {
        remove(&entry.path(), kind);
    }
    for build in builds(root).filter(|build| build != keep) {
        jump_pack::clean(&build);
        for entry in entries(&build) {
            remove(&entry.path(), kind);
        }
        // Not if anything is left in it.
        let _ = fs::remove_dir(build);
    }
}

/// Deletes this file if it is one of ours and no game has it open. Says whether it is gone.
fn remove(path: &Path, kind: &Kind) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else { return false };
    let gc = kind.extensions == GC.extensions;
    let marker = gc && name.ends_with(DISTRUSTED);
    if !marker && path.extension().is_none_or(|ext| !kind.extensions.iter().any(|ours| ext == *ours)) {
        return false;
    }
    // Of a link this is about the link itself.
    match fs::symlink_metadata(path) {
        Ok(about) if about.is_file() => {}
        Ok(_) => return false,
        Err(e) => return e.kind() == io::ErrorKind::NotFound,
    }
    let Some(file) = unused(path) else { return false };
    let mut head = Vec::new();
    let read = file.take(kind.magic.len() as u64).read_to_end(&mut head).is_ok();
    let gone = read && (head.is_empty() || (!marker && head == kind.magic)) && fs::remove_file(path).is_ok();
    if gone && !marker && gc {
        remove(&path.with_file_name(format!("{name}.distrusted")), kind);
    }
    gone
}

/// The file, if nothing else has it open.
fn unused(path: &Path) -> Option<File> {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        // It only opens if it can be had alone.
        File::options().read(true).share_mode(0).open(path)
    };
    #[cfg(not(windows))]
    let file = File::open(path);
    let file = file.ok()?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // From <fcntl.h>. The libc crate lacks it.
        const F_SETSIG: libc::c_int = 10;
        let fd = file.as_raw_fd();
        // The system gives a lease for writing only on a file that nobody else has open, Wine included. Someone who
        // opens it while this has one sends a signal, and the usual one would end Podrace.
        // SAFETY: plain calls on a file that is open.
        let leased = unsafe {
            libc::fcntl(fd, F_SETSIG, libc::SIGURG) == 0 && libc::fcntl(fd, libc::F_SETLEASE, libc::F_WRLCK) == 0
        };
        // Some file systems have no leases. Deleting a file there takes nothing from a game that has it open.
        if !leased && io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN) {
            return None;
        }
        // SAFETY: as above.
        unsafe { libc::fcntl(fd, libc::F_SETLEASE, libc::F_UNLCK) };
    }
    Some(file)
}

/// Deletes those that `which` picks, from every build. A game that was told to stop gets a few seconds to do so.
fn remove_soon(root: &Path, kind: &Kind, which: impl Fn(&Path) -> bool) {
    for wait in [0, 250, 1000, 4000] {
        std::thread::sleep(Duration::from_millis(wait));
        let found = builds(root).flat_map(|build| entries(&build).collect::<Vec<_>>()).map(|e| e.path());
        if found.filter(|path| which(path)).filter(|path| !remove(path, kind)).count() == 0 {
            return;
        }
    }
}

/// Deletes the other files of this one's recording, which were made with other mods or at another resolution. Nobody
/// goes back and forth between those, and a file is large. What was recorded with the game's own states has one with
/// them and one without, as the player is asked about that each time.
pub fn keep_only(moments: &Path) {
    let group = |path: &Path| Some(path.file_name()?.to_str()?.rsplit_once('-')?.0.to_owned());
    let (Some(own), Some(folder)) = (group(moments), moments.parent()) else { return };
    for path in entries(folder).map(|e| e.path()) {
        if path.file_stem() != moments.file_stem() && group(&path).as_ref() == Some(&own) {
            remove(&path, &PC);
        }
    }
}

/// Deletes this PC file, whose recording is gone.
pub fn forget(data: &Path, moments: &Path) {
    let (root, moments) = (pc_root(data), moments.to_owned());
    std::thread::spawn(move || remove_soon(&root, &PC, |path| path == moments));
}

/// What a recording's files are known by. To be had before it is deleted, and `delete`d after.
pub struct Jumps {
    root: PathBuf,
    by: By,
}

enum By {
    /// The recording, still open.
    Pc(File),
    /// The sizes of what the emulator played of it, and its name.
    Gc(Vec<u64>, String),
}

impl Jumps {
    pub fn pc(data: &Path, recording: &Path) -> Option<Self> {
        Some(Self { root: pc_root(data), by: By::Pc(File::open(recording).ok()?) })
    }

    pub fn gc(user: &Path, recording: &Path) -> Option<Self> {
        let root = gc_root(user);
        // Only when there is anything to look for, as what follows can take a moment.
        builds(&root).find(|build| entries(build).next().is_some())?;
        // One on a console's card is played from a copy of another size, which would have to be made again to know it.
        if crate::console_replays::journal(recording) {
            return None;
        }
        let mut sizes = vec![fs::metadata(recording).ok()?.len()];
        // The emulator gets an attempt from a console as a recording of its own.
        let replay = replays::load(recording).filter(|replay| replay.meta.console.is_some());
        for attempt in replay.iter().flat_map(|r| &r.attempts).filter(|a| a.boot.is_some_and(|at| at > 0)) {
            let cut = replays::PlaybackFiles::open(recording, Some(attempt)).ok();
            sizes.extend(cut.and_then(|cut| fs::metadata(&cut.pads).ok()).map(|about| about.len()));
        }
        Some(Self { root, by: By::Gc(sizes, recording.file_stem()?.to_str()?.into()) })
    }

    /// Unseen, as it reads a PC recording again.
    pub fn delete(self) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || match self.by {
            By::Pc(file) => {
                let Ok((recording, _)) = pc_recording(file) else { return };
                let starts = format!("{recording}-");
                let named = |path: &Path| path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&starts));
                remove_soon(&self.root, &PC, named);
            }
            By::Gc(sizes, stem) => {
                let recorded = format!("recorded-{stem}.seekcache");
                remove_soon(&self.root, &GC, |path| {
                    path.file_name().is_some_and(|name| *name == *recorded) || made_for(path).is_some_and(|size| sizes.contains(&size))
                });
            }
        })
    }
}

/// The size of the recording that a GameCube file was made for. Two that are equal to the byte are so rare that it does
/// for this: the other one's file would be made again.
fn made_for(path: &Path) -> Option<u64> {
    let mut head = [0; 32];
    fs::symlink_metadata(path).ok().filter(|about| about.is_file())?;
    File::open(path).ok()?.read_exact(&mut head).ok()?;
    head.starts_with(GC.magic).then(|| u64::from_le_bytes(head[24..].try_into().unwrap())).filter(|size| *size > 0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const OWN: &str = "00112233445566ff";
    const OTHER: &str = "ffeeddccbbaa9988";

    /// The two folders of a player, and the files that a test puts in them.
    struct Folders {
        _temp: tempfile::TempDir,
        data: PathBuf,
        user: PathBuf,
    }

    impl Folders {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let data = temp.path().join("data");
            let user = data.join("User");
            fs::create_dir_all(pc_root(&data)).unwrap();
            fs::create_dir_all(gc_root(&user)).unwrap();
            Self { _temp: temp, data, user }
        }

        fn pc(&self, name: &str) -> PathBuf {
            put(&pc_root(&self.data).join(name), b"PODRSEEK and the rest")
        }

        /// For a recording of this many bytes.
        fn gc(&self, name: &str, size: u64) -> PathBuf {
            put(&gc_root(&self.user).join(name), &header(size))
        }
    }

    fn header(size: u64) -> Vec<u8> {
        [b"PRSC\x03\0\0\0".as_slice(), &[7; 16], &size.to_le_bytes(), b"states"].concat()
    }

    fn put(path: &Path, data: &[u8]) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
        path.into()
    }

    /// A file for this recording, and one for another.
    pub(crate) fn some(dirs: &Dirs, recording: &Path, pc: bool) -> (PathBuf, PathBuf) {
        let size = fs::metadata(recording).unwrap().len();
        let at = |id: &str, size: u64| match pc {
            true => put(&pc_root(&dirs.data).join(OWN).join(format!("{id}-1-{OTHER}.seek")), b"PODRSEEK"),
            false => put(&gc_root(&dirs.user).join(OWN).join(format!("{id}.seekcache")), &header(size)),
        };
        (at(&pc_recording(File::open(recording).unwrap()).unwrap().0, size), at(OTHER, size + 1))
    }

    fn there(paths: &[&PathBuf]) -> Vec<bool> {
        paths.iter().map(|path| fs::symlink_metadata(path).is_ok()).collect()
    }

    fn keep_own(folders: &Folders) {
        keep_build(&pc_root(&folders.data), &PC, &pc_root(&folders.data).join(OWN));
        keep_build(&gc_root(&folders.user), &GC, &gc_root(&folders.user).join(OWN));
    }

    #[test]
    fn only_this_builds_files_stay() {
        let f = Folders::new();
        let own = [f.pc(&format!("{OWN}/a-1-b.seek")), f.gc(&format!("{OWN}/a.seekcache"), 1), f.gc(&format!("{OWN}/recorded-b.seekcache"), 0)];
        let old = [
            f.pc("0123.seek"),
            f.pc(&format!("{OTHER}/a-1-b.seek")),
            f.pc(&format!("{OTHER}/a-1-c.packed")),
            put(&pc_root(&f.data).join(OTHER).join(".packing-123.part"), &[0; 9]),
            f.gc("0123.seekcache", 1),
            f.gc("0123.part1.seekcache", 1),
            f.gc("recorded-a.seekcache", 0),
            f.gc(&format!("{OTHER}/a.seekcache"), 1),
            // What is left when a game stops before it wrote anything, and the marker of one that isn't trusted.
            put(&pc_root(&f.data).join("empty.seek"), b""),
            put(&gc_root(&f.user).join("empty.seekcache"), b""),
            put(&gc_root(&f.user).join("0123.seekcache.distrusted"), b""),
        ];
        keep_own(&f);
        assert_eq!(there(&own.each_ref()), [true; 3]);
        assert_eq!(there(&old.each_ref()), [false; 11]);
        // The other build's folders were empty after that.
        assert!(!pc_root(&f.data).join(OTHER).exists() && !gc_root(&f.user).join(OTHER).exists());
        // One that was stopped halfway is done by the next, and a folder that isn't there is fine.
        keep_own(&f);
        fs::remove_dir_all(&f.data).unwrap();
        keep_own(&f);
    }

    /// Whatever the name or the place, it stays if it isn't what Podrace's games write there.
    #[test]
    fn everything_else_stays() {
        let f = Folders::new();
        let (pc, gc) = (pc_root(&f.data), gc_root(&f.user));
        let mut foreign = Vec::new();
        for root in [pc.clone(), pc.join(OTHER), gc.clone(), gc.join(OTHER)] {
            for name in ["run.podrace", "run.podrace-pc", "run.podrace-run", ".index.json", "notes.txt", "seek", "x.seek.bak"] {
                foreign.push(put(&root.join(name), b"PODRSEEK"));
            }
            // The right name on something else, and the other version's.
            foreign.push(put(&root.join("recording.seek"), b"PODRPC\0\0 a recording"));
            foreign.push(put(&root.join("recording.seekcache"), b"PODR a recording"));
            foreign.push(put(&root.join("short.seek"), b"PODRSEE"));
            foreign.push(put(&root.join("full.seekcache.distrusted"), b"PRSC"));
            foreign.push(put(&root.join("zeros.seek"), &[0; 64]));
            fs::create_dir_all(root.join("folder.seek")).unwrap();
            foreign.push(root.join("folder.seek"));
        }
        foreign.push(put(&pc.join("other.seekcache"), b"PRSC"));
        foreign.push(put(&gc.join("other.seek"), b"PODRSEEK"));
        // Folders that don't have a build's name, and what is further down.
        foreign.push(f.pc("backup/a.seek"));
        foreign.push(f.pc("AABBCCDDEEFF0011/a.seek"));
        foreign.push(f.pc(&format!("{OTHER}/{OTHER}/a.seek")));
        keep_own(&f);
        let missing: Vec<_> = foreign.iter().filter(|path| !path.exists()).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        use std::os::unix::fs::symlink;
        let f = Folders::new();
        let outside = tempfile::tempdir().unwrap();
        let real = put(&outside.path().join("a.seek"), b"PODRSEEK");
        let root = pc_root(&f.data);
        symlink(&real, root.join("link.seek")).unwrap();
        symlink(outside.path(), root.join(OTHER)).unwrap();
        symlink("nowhere", root.join("broken.seek")).unwrap();
        keep_own(&f);
        assert_eq!(there(&[&real, &root.join("link.seek"), &root.join(OTHER), &root.join("broken.seek")]), [true; 4]);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_file_in_use_is_left_for_next_time() {
        let f = Folders::new();
        let files = [f.pc("a.seek"), f.pc(&format!("{OTHER}/a-1-b.seek")), f.gc("a.seekcache", 1)];
        let read = File::open(&files[0]).unwrap();
        let write = File::options().append(true).open(&files[1]).unwrap();
        keep_own(&f);
        assert_eq!(there(&files.each_ref()), [true, true, false]);
        drop((read, write));
        keep_own(&f);
        assert_eq!(there(&files.each_ref()), [false; 3]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_written_is_left() {
        use std::os::unix::fs::PermissionsExt;
        let f = Folders::new();
        let file = f.pc("a.seek");
        let allow = |mode| fs::set_permissions(pc_root(&f.data), fs::Permissions::from_mode(mode)).unwrap();
        allow(0o500);
        // Root may write anywhere.
        let writable = File::create(pc_root(&f.data).join("try")).is_ok();
        keep_own(&f);
        allow(0o700);
        assert!(writable || file.exists());
        keep_own(&f);
        assert!(!file.exists());
    }

    #[test]
    fn a_build_that_is_missing_deletes_nothing() {
        let f = Folders::new();
        let files = [f.gc("a.seekcache", 1), f.gc(&format!("{OTHER}/a.seekcache"), 1)];
        let dirs = Dirs { config: f.data.clone(), data: f.data.clone(), user: f.user.clone() };
        clean_up(&dirs, None).join().unwrap();
        clean_up(&dirs, Some(f.data.join("no emulator"))).join().unwrap();
        assert_eq!(there(&files.each_ref()), [true; 2]);
        assert_eq!(gc_folder(&f.user, &f.data.join("no emulator")), gc_root(&f.user));
        // With one, its own folder is the only one that stays.
        let emulator = put(&f.data.join("emulator"), b"one build");
        let own = put(&gc_folder(&f.user, &emulator).join("a.seekcache"), &header(1));
        clean_up(&dirs, Some(emulator.clone())).join().unwrap();
        assert_eq!(there(&files.each_ref()), [false; 2]);
        assert!(own.exists());
        put(&emulator, b"another build");
        assert_ne!(gc_folder(&f.user, &emulator), own.parent().unwrap());
    }

    #[test]
    fn a_recordings_files_go_with_it() {
        let f = Folders::new();
        let recording = put(&f.data.join("Replays/PC/a.podrace-pc"), b"a recording");
        let other = put(&f.data.join("Replays/PC/b.podrace-pc"), b"another one");
        let id = |path: &Path| pc_recording(File::open(path).unwrap()).unwrap().0;
        let (a, b) = (id(&recording), id(&other));
        let files = [
            f.pc(&format!("{OWN}/{a}-1-{OTHER}.seek")),
            f.pc(&format!("{OWN}/{a}-0-{OTHER}.packed")),
            f.pc(&format!("{OWN}/{b}-1-{OTHER}.seek")),
        ];
        let jumps = Jumps::pc(&f.data, &recording).unwrap();
        fs::remove_file(&recording).unwrap();
        jumps.delete().join().unwrap();
        assert_eq!(there(&files.each_ref()), [false, false, true]);
        assert!(other.exists());
    }

    /// Every recording is packed once its game has closed, so that is what there is to delete.
    #[test]
    fn a_packed_recordings_files_go_with_it() {
        let f = Folders::new();
        let meta = pc_replays::PcMeta { game: podrace_proto::PC_JP_1_0.into(), ..Default::default() };
        let parts = [700, 800].map(|frames| {
            let path = pc_replays::create(&pc_replays::root(&f.data), &meta, &[], &Default::default()).unwrap();
            pc_replays::tests::append_frames_chunk(&path, 1, &vec![(0, 0); frames], &[]);
            path
        });
        let id = |path: &Path| pc_recording(File::open(path).unwrap()).unwrap().0;
        let files = parts.each_ref().map(|path| f.pc(&format!("{OWN}/{}-1-{OTHER}.seek", id(path))));
        assert_ne!(files[0], files[1]);
        for path in &parts {
            let (raw, before) = (fs::read(path).unwrap(), id(path));
            pc_replays::pack(path).unwrap();
            assert_ne!(fs::read(path).unwrap(), raw);
            assert_eq!(id(path), before);
            // That's how its game gets it.
            assert_eq!(id(pc_replays::ForGame::open(path).unwrap().as_ref()), before);
        }
        // One part of the run, and then the other.
        for (i, path) in parts.iter().enumerate() {
            let jumps = Jumps::pc(&f.data, path).unwrap();
            fs::remove_file(path).unwrap();
            jumps.delete().join().unwrap();
            assert_eq!(there(&files.each_ref()), [false, i == 0]);
        }
    }

    #[test]
    fn a_gamecube_recordings_files_go_with_it() {
        let f = Folders::new();
        let recording = put(&f.data.join("Replays/2027-01-01_100547.podrace"), &[1; 500]);
        let files = [
            f.gc(&format!("{OWN}/0a.seekcache"), 500),
            f.gc(&format!("{OWN}/0a.part2.seekcache"), 500),
            put(&gc_root(&f.user).join(OWN).join("0a.part2.seekcache.distrusted"), b""),
            f.gc(&format!("{OWN}/recorded-2027-01-01_100547.seekcache"), 0),
            f.gc(&format!("{OWN}/0b.seekcache"), 501),
            f.gc(&format!("{OWN}/recorded-2027-01-01_100620.seekcache"), 0),
        ];
        let jumps = Jumps::gc(&f.user, &recording).unwrap();
        fs::remove_file(&recording).unwrap();
        jumps.delete().join().unwrap();
        assert_eq!(there(&files.each_ref()), [false, false, false, false, true, true]);
    }

    /// The emulator plays a copy of it, so what was made for this size is another recording's.
    #[test]
    fn a_recording_on_a_consoles_card_takes_no_files_with_it() {
        let f = Folders::new();
        let journal = put(&f.data.join("card/run"), &[b"PRG1".as_slice(), &[1; 496]].concat());
        f.gc(&format!("{OWN}/0a.seekcache"), 500);
        assert!(Jumps::gc(&f.user, &journal).is_none());
    }

    #[test]
    fn one_file_stays_for_each_recording() {
        let f = Folders::new();
        let names = ["a-1-new.seek", "a-1-old.seek", "a-1-older.packed", "a-0-old.packed", "b-1-old.seek", "a-1-new.packed"];
        let files = names.map(|name| f.pc(&format!("{OWN}/{name}")));
        let foreign = put(&pc_root(&f.data).join(OWN).join("a-1-notes.seek"), b"notes");
        keep_only(&files[0]);
        assert_eq!(there(&files.each_ref()), [true, false, false, true, true, true]);
        assert!(foreign.exists());
    }

    /// The same bytes give the same name, so a file is found again and only in the build that made it.
    #[test]
    fn names_follow_the_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let id = |data: &[u8]| pc_recording(File::open(put(&dir.path().join("a"), data)).unwrap()).unwrap().0;
        assert_eq!(id(b"one"), id(b"one"));
        assert_ne!(id(b"one"), id(b"two"));
        assert_eq!(id(b"").len(), 16);
    }
}
