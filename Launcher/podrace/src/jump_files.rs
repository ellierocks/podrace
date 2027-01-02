// SPDX-License-Identifier: GPL-2.0-or-later
//! Deletes the files that Podrace 1.2 and earlier made for jumps in replays: `pc-seek` has PC's and the emulator's
//! `Cache/ReplaySeek` has GameCube's. A recording is now all that there is of a replay. Whatever isn't one of those
//! files stays.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::settings::Dirs;

/// What the files of one version of the game are like.
struct Kind {
    extensions: &'static [&'static str],
    magic: &'static [u8],
}

const PC: Kind = Kind { extensions: &["seek", "packed"], magic: b"PODRSEEK" };
const GC: Kind = Kind { extensions: &["seekcache"], magic: b"PRSC" };
/// The emulator left an empty file with this at the end of its name beside one that it no longer trusts.
const DISTRUSTED: &str = ".seekcache.distrusted";

fn pc_root(data: &Path) -> PathBuf {
    data.join("pc-seek")
}

fn gc_root(user: &Path) -> PathBuf {
    user.join("Cache/ReplaySeek")
}

/// Deletes them, unseen. A game that is still open keeps its own until the next time.
pub fn clean_up(dirs: &Dirs) -> std::thread::JoinHandle<()> {
    let roots = [(pc_root(&dirs.data), &PC), (gc_root(&dirs.user), &GC)];
    std::thread::spawn(move || roots.iter().for_each(|(root, kind)| delete_all(root, kind)))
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

/// Each build had a folder of its own there, and the first ones had none.
fn delete_all(root: &Path, kind: &Kind) {
    for entry in entries(root) {
        remove(&entry.path(), kind);
    }
    for build in builds(root) {
        for entry in entries(&build) {
            if kind.magic == PC.magic && entry.file_name().to_string_lossy().starts_with(".packing-") {
                // One that wasn't finished. A folder or a link with that name stays.
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    let _ = fs::remove_file(entry.path());
                }
            } else {
                remove(&entry.path(), kind);
            }
        }
        // Not if anything is left in it.
        let _ = fs::remove_dir(build);
    }
    let _ = fs::remove_dir(root);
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

#[cfg(test)]
mod tests {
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

        fn gc(&self, name: &str) -> PathBuf {
            put(&gc_root(&self.user).join(name), b"PRSC and the rest")
        }
    }

    fn put(path: &Path, data: &[u8]) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
        path.into()
    }

    fn there(paths: &[&PathBuf]) -> Vec<bool> {
        paths.iter().map(|path| fs::symlink_metadata(path).is_ok()).collect()
    }

    fn clean(folders: &Folders) {
        let dirs = Dirs { config: folders.data.clone(), data: folders.data.clone(), user: folders.user.clone() };
        clean_up(&dirs).join().unwrap();
    }

    #[test]
    fn every_builds_files_go() {
        let f = Folders::new();
        let old = [
            f.pc("0123.seek"),
            f.pc(&format!("{OWN}/a-1-b.seek")),
            f.pc(&format!("{OTHER}/a-1-b.seek")),
            f.pc(&format!("{OTHER}/a-1-c.packed")),
            put(&pc_root(&f.data).join(OTHER).join(".packing-123.part"), &[0; 9]),
            f.gc("0123.seekcache"),
            f.gc("0123.part1.seekcache"),
            f.gc("recorded-a.seekcache"),
            f.gc(&format!("{OWN}/recorded-b.seekcache")),
            f.gc(&format!("{OTHER}/a.seekcache")),
            // What is left when a game stops before it wrote anything, and the marker of one that wasn't trusted.
            put(&pc_root(&f.data).join("empty.seek"), b""),
            put(&gc_root(&f.user).join("empty.seekcache"), b""),
            put(&gc_root(&f.user).join("0123.seekcache.distrusted"), b""),
        ];
        let recordings = [put(&f.data.join("Replays/a.podrace"), b"PODR"), put(&f.data.join("Replays/PC/a.podrace-pc"), b"PODRPC")];
        clean(&f);
        assert_eq!(there(&old.each_ref()), [false; 13]);
        assert_eq!(there(&recordings.each_ref()), [true; 2]);
        // The folders were empty after that.
        assert!(!pc_root(&f.data).exists() && !gc_root(&f.user).exists());
        clean(&f);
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
        clean(&f);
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
        clean(&f);
        assert_eq!(there(&[&real, &root.join("link.seek"), &root.join(OTHER), &root.join("broken.seek")]), [true; 4]);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_file_in_use_is_left_for_next_time() {
        let f = Folders::new();
        let files = [f.pc("a.seek"), f.pc(&format!("{OTHER}/a-1-b.seek")), f.gc("a.seekcache")];
        let read = File::open(&files[0]).unwrap();
        let write = File::options().append(true).open(&files[1]).unwrap();
        clean(&f);
        assert_eq!(there(&files.each_ref()), [true, true, false]);
        drop((read, write));
        clean(&f);
        assert_eq!(there(&files.each_ref()), [false; 3]);
    }

}
