// SPDX-License-Identifier: GPL-2.0-or-later
//! The PC game's saves in co-op. Both games boot from the host's saves, as in Cantina: the host
//! sends them over the room's signal relay just before Start, and each launcher runs the linked
//! game from a folder of its own (`run_dir`) holding a copy of the executable, the install's data
//! linked in and those saves.
//!
//! The host's story slots live in `<data>/pc-host-saves`, apart from solo play, seeded the first
//! time from what the game reads in solo play. Its options (`SWLEGO.BIN`: graphics effects, sound) come from the
//! install each run and go back to it afterwards, so a setting changed in either place carries.

mod run_folder;

pub use run_folder::*;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::start_saves::Kept;

/// The options file, in the game's folder.
pub const OPTIONS: &str = "SWLEGO.BIN";
const OPTIONS_SIZE: usize = 512;
/// The files in each slot folder (`lsw_0`) and their sizes.
const SLOT_FILES: [(&str, usize); 2] = [("LSW.BIN", 532), ("CODE.BIN", 4)];
/// More slot folders than the game makes; a message with more is refused.
const MAX_SLOTS: usize = 16;
/// The signal that carries them.
const MESSAGE: &str = "pc_saves";

/// Save files by name: `SWLEGO.BIN`, or `lsw_<n>/LSW.BIN` and `lsw_<n>/CODE.BIN`.
pub type Saves = BTreeMap<String, Vec<u8>>;

/// The size of the save file `name`, or None for a name that isn't one.
fn size_of(name: &str) -> Option<usize> {
    if name == OPTIONS {
        return Some(OPTIONS_SIZE);
    }
    let (slot, file) = name.split_once('/')?;
    let digits = slot.strip_prefix("lsw_")?;
    if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    SLOT_FILES
        .iter()
        .find(|(n, _)| *n == file)
        .map(|(_, size)| *size)
}

fn slots(saves: &Saves) -> usize {
    let mut slots: Vec<&str> = saves
        .keys()
        .filter_map(|n| n.split_once('/'))
        .map(|(s, _)| s)
        .collect();
    slots.dedup();
    slots.len()
}

/// Every file is a save file of its size, in no more slots than the game makes.
pub fn valid(saves: &Saves) -> bool {
    saves
        .iter()
        .all(|(name, bytes)| size_of(name) == Some(bytes.len()))
        && slots(saves) <= MAX_SLOTS
}

fn add(saves: &mut Saves, name: String, path: &Path) -> std::io::Result<()> {
    let Some(size) = size_of(&name) else { return Ok(()) };
    // A file of another size is one the game was still writing, or not the game's.
    let bytes = std::fs::read(path)?;
    if bytes.len() == size {
        saves.insert(name, bytes);
    }
    Ok(())
}

/// The saves in the game folder `dir`, matched in any case: Wine keeps the case the game asked
/// for, and Linux is strict.
pub fn read(dir: &Path) -> std::io::Result<Saves> {
    let mut saves = Saves::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let path = entry.path();
        if name.eq_ignore_ascii_case(OPTIONS) {
            add(&mut saves, OPTIONS.into(), &path)?;
        } else if path.is_dir() {
            let slot = name.to_ascii_lowercase();
            if size_of(&format!("{slot}/{}", SLOT_FILES[0].0)).is_none() {
                continue;
            }
            for file in std::fs::read_dir(&path)? {
                let file = file?;
                if let Some(file_name) = file.file_name().to_str() {
                    let name = format!("{slot}/{}", file_name.to_ascii_uppercase());
                    add(&mut saves, name, &file.path())?;
                }
            }
        }
    }
    Ok(saves)
}

/// The saves a solo game started from `install` will read, for its replay.
pub fn solo(install: &Path) -> std::io::Result<Saves> {
    let mut saves = read(install)?;
    if let Some(dir) = virtual_store(install) {
        saves.extend(read(&dir)?);
    }
    if !valid(&saves) {
        return Err(std::io::Error::other("the game folder has more saves than the game makes"));
    }
    Ok(saves)
}

/// Where Windows puts what the game writes when its own folder is read-only, as in Program Files.
/// The game reads files there before the ones in its folder.
fn virtual_store(install: &Path) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let dir = virtual_path(&PathBuf::from(std::env::var_os("LOCALAPPDATA")?), install)?;
    dir.is_dir().then_some(dir)
}

fn virtual_path(local: &Path, install: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut dir = local.join("VirtualStore");
    for part in install.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => {}
            Component::Normal(name) => dir.push(name),
            _ => return None,
        }
    }
    Some(dir)
}

/// Writes through a temporary file, so a crash never leaves half a save.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension("tmp");
    let write = || {
        let mut file = std::fs::File::create(&temp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        // On the disk before it takes the old save's place, or a power cut can leave it empty.
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    };
    if let Err(err) = write() {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

/// Writes `saves` into the game folder `dir`.
pub fn write(dir: &Path, saves: &Saves) -> std::io::Result<()> {
    write_in(dir, saves, true)
}

/// Writes `saves` into a throwaway run folder (`run_folder::prepare`) without flushing each file
/// to disk. Real saves (`pc-host-saves`, `pc-free-play`, and the install's `SWLEGO.BIN`) always
/// go through `write` / `write_file` with `sync_all`.
pub(super) fn write_throwaway(dir: &Path, saves: &Saves) -> std::io::Result<()> {
    write_in(dir, saves, false)
}

fn write_in(dir: &Path, saves: &Saves, sync: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, bytes) in saves {
        if size_of(name).is_none() {
            continue;
        }
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if sync {
            write_file(&path, bytes)?;
        } else {
            std::fs::write(&path, bytes)?;
        }
    }
    Ok(())
}

/// The signal the host sends before Start, with its saves as hex.
pub fn to_message(saves: &Saves) -> serde_json::Value {
    let files: serde_json::Map<String, serde_json::Value> = saves
        .iter()
        .map(|(name, bytes)| {
            (
                name.clone(),
                bytes
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
                    .into(),
            )
        })
        .collect();
    serde_json::json!({ MESSAGE: files })
}

/// The saves in a signal: None when it isn't one, Some(Err) when it is and doesn't hold saves.
pub fn from_message(data: &serde_json::Value) -> Option<Result<Saves, String>> {
    let files = data.get(MESSAGE)?;
    let parse = || {
        let mut saves = Saves::new();
        for (name, hex) in files.as_object()? {
            let hex = hex.as_str()?;
            if hex.len() % 2 != 0 || !hex.is_ascii() {
                return None;
            }
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
                .collect::<Option<Vec<u8>>>()?;
            saves.insert(name.clone(), bytes);
        }
        valid(&saves).then_some(saves)
    };
    Some(parse().ok_or_else(|| "The host's saves didn't arrive whole.".to_string()))
}

/// The host's co-op saves.
pub fn host_dir(data: &Path) -> PathBuf {
    data.join("pc-host-saves")
}

// Only a host run leaves this marker. The launcher can disappear before GameExited,
// even on an ordinary window close. Recover before either seat reuses pc-link.
const PENDING: &str = ".host-pending";
/// The same for a run whose saves are kept apart (start_saves.rs).
const RUN_PENDING: &str = ".run-pending";

pub fn open_room(data: &Path) -> std::io::Result<std::fs::File> {
    std::fs::create_dir_all(data)?;
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(data.join("pc-link.lock"))?;
    // On Linux a process that's just starting holds a copy of a lock the last room has let go.
    let mut tries = 10;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if tries > 0 => {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(std::io::Error::other("another PC room is open"))
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    recover(data)?;
    Ok(lock)
}

fn recover(data: &Path) -> std::io::Result<()> {
    let dir = run_dir(data);
    keep_run(&dir, data)?;
    let marker = dir.join(PENDING);
    if plain_dir(&dir)? && marker.try_exists()? {
        // The player may now have chosen another install. Keep the options in
        // the same fallback location as for a read-only install.
        write(&host_dir(data), &read(&dir)?)?;
        std::fs::remove_file(marker)?;
    }
    Ok(())
}

/// Before the game starts in `dir`: where what it saves is kept.
pub fn mark(dir: &Path, kept: Kept) -> std::io::Result<()> {
    std::fs::File::create_new(dir.join(if kept == Kept::Run { RUN_PENDING } else { PENDING }))?;
    Ok(())
}

/// The story slots from the last run that started from the Free Play save.
fn free_play_dir(data: &Path) -> PathBuf {
    data.join("pc-free-play")
}

/// After a run in `dir` whose saves are kept apart. One that never saved leaves the last one's.
pub fn keep_run(dir: &Path, data: &Path) -> std::io::Result<()> {
    let marker = dir.join(RUN_PENDING);
    if !plain_dir(dir)? || !marker.try_exists()? {
        return Ok(());
    }
    if let Some(slots) = saved_since_start(dir)? {
        let to = free_play_dir(data);
        clear(&to)?;
        write(&to, &slots)?;
    }
    std::fs::remove_file(marker)
}

fn saved_since_start(dir: &Path) -> std::io::Result<Option<Saves>> {
    let mut slots = read(dir)?;
    slots.remove(OPTIONS);
    Ok((!slots.is_empty() && slots != crate::start_saves::free_play_slots()).then_some(slots))
}

/// What the game saved in the last run from the Free Play save, if it did.
pub fn last_run(data: &Path) -> std::io::Result<Option<Saves>> {
    keep_run(&solo_dir(data), data)?; // From one that Podrace didn't see the end of.
    let dir = free_play_dir(data);
    if !dir.try_exists()? {
        return Ok(None);
    }
    Ok(Some(read(&dir)?).filter(|slots| !slots.is_empty()))
}

/// There is such a run to continue.
pub fn has_last_run(data: &Path) -> bool {
    let solo = solo_dir(data);
    free_play_dir(data).exists() || (solo.join(RUN_PENDING).exists() && matches!(saved_since_start(&solo), Ok(Some(_))))
}

/// Where a launcher runs a solo game that doesn't start from the install's own saves.
pub fn solo_dir(data: &Path) -> PathBuf {
    data.join("pc-solo")
}

/// `slots` with the game's options from `saves`.
pub fn with_slots(mut saves: Saves, slots: Saves) -> Saves {
    saves.retain(|name, _| name == OPTIONS);
    saves.extend(slots);
    saves
}

/// The saves the host's run starts from: its co-op story slots and the install's options.
pub fn host(data: &Path, install: &Path) -> std::io::Result<Saves> {
    host_from(data, install, virtual_store(install).as_deref())
}

fn host_from(data: &Path, install: &Path, virtual_dir: Option<&Path>) -> std::io::Result<Saves> {
    recover(data)?; // Retry a failed write-back before another Start in the same room.
    let dir = host_dir(data);
    let virtual_saves = virtual_dir.map(read).transpose()?.unwrap_or_default();
    if !dir.try_exists()? {
        // The folder itself marks seeding complete. Never publish a partial copy.
        let mut slots = read(install)?;
        slots.extend(virtual_saves.clone());
        slots.remove(OPTIONS);
        std::fs::create_dir_all(data)?;
        let seed = tempfile::tempdir_in(data)?;
        write(seed.path(), &slots)?;
        std::fs::rename(seed.path(), &dir)?;
    }
    let mut saves = read(&dir)?;
    // Keep a fallback copy of SWLEGO.BIN in pc-host-saves only when the install folder isn't
    // writable (such as Program Files (x86)). Otherwise the install's copy stays authoritative.
    if !saves.contains_key(OPTIONS) {
        if let Some(options) = virtual_saves.get(OPTIONS) {
            saves.insert(OPTIONS.into(), options.clone());
        } else if let Some(path) = crate::pc::entry(install, OPTIONS) {
            add(&mut saves, OPTIONS.into(), &path)?;
        }
    }
    Ok(saves)
}

/// After the host's run: its story slots back to the co-op saves, its options to the install. `mark` says
/// if the slots go elsewhere.
pub fn keep(run_dir: &Path, data: &Path, install: &Path) -> std::io::Result<()> {
    keep_in(run_dir, data, install, virtual_store(install).as_deref())
}

fn keep_in(
    run_dir: &Path,
    data: &Path,
    install: &Path,
    virtual_dir: Option<&Path>,
) -> std::io::Result<()> {
    keep_run(run_dir, data)?;
    let mut saves = read(run_dir)?;
    let options = saves.remove(OPTIONS);
    let host_saves = host_dir(data);
    // Always keep the story slots first so a read-only install folder (Program Files (x86))
    // never drops the host's co-op progress.
    let marker = run_dir.join(PENDING);
    let keeps_slots = marker.try_exists()?;
    if keeps_slots {
        write(&host_saves, &saves)?;
    }
    if let Some(options) = options {
        // Where solo play reads them: Windows' own copy comes before the install's.
        let path = virtual_dir
            .and_then(|dir| crate::pc::entry(dir, OPTIONS))
            .or_else(|| crate::pc::entry(install, OPTIONS))
            .unwrap_or_else(|| install.join(OPTIONS));
        match write_file(&path, &options) {
            Ok(()) => {
                let _ = std::fs::remove_file(host_saves.join(OPTIONS));
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
                ) =>
            {
                write_file(&host_saves.join(OPTIONS), &options)?;
            }
            Err(err) => return Err(err),
        }
    }
    if keeps_slots {
        std::fs::remove_file(marker)?;
    }
    Ok(())
}

impl AsciiLowerU16 for u16 {
    fn to_ascii_lowercase_u16(self) -> u16 {
        if (b'A' as u16..=b'Z' as u16).contains(&self) {
            self + 32
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pc::Install;

    fn sample() -> Saves {
        Saves::from([
            (OPTIONS.to_string(), vec![1; 512]),
            ("lsw_0/LSW.BIN".to_string(), vec![2; 532]),
            ("lsw_0/CODE.BIN".to_string(), vec![3; 4]),
            ("lsw_5/LSW.BIN".to_string(), vec![4; 532]),
        ])
    }

    #[test]
    fn solo_saves_come_from_the_game_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("LSW_0")).unwrap();
        std::fs::write(dir.path().join("LSW_0/lsw.bin"), [1; 532]).unwrap();
        std::fs::write(dir.path().join("swlego.bin"), [2; OPTIONS_SIZE]).unwrap();
        let saves = solo(dir.path()).unwrap();
        assert_eq!(saves.keys().collect::<Vec<_>>(), [OPTIONS, "lsw_0/LSW.BIN"]);
    }

    #[cfg(windows)]
    #[test]
    fn the_virtual_store_mirrors_the_path_without_its_drive() {
        assert_eq!(
            virtual_path(Path::new(r"C:\Local"), Path::new(r"C:\Program Files (x86)\Game")),
            Some(PathBuf::from(r"C:\Local\VirtualStore\Program Files (x86)\Game"))
        );
    }

    #[test]
    fn only_the_games_files_at_their_sizes_are_saves() {
        assert!(valid(&sample()));
        for bad in [
            "lsw_0/../x",
            "lsw_/LSW.BIN",
            "lsw_123/LSW.BIN",
            "LSW_0/LSW.BIN",
            "x/LSW.BIN",
            "a.bin",
        ] {
            assert!(
                !valid(&Saves::from([(bad.to_string(), vec![0; 532])])),
                "{bad}"
            );
        }
        assert!(!valid(&Saves::from([(OPTIONS.to_string(), vec![0; 511])])));
        let many: Saves = (0..17)
            .map(|i| (format!("lsw_{i}/CODE.BIN"), vec![0; 4]))
            .collect();
        assert!(!valid(&many));
    }

    #[test]
    fn reads_any_case_and_skips_what_isnt_a_save() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("swlego.bin"), [1; 512]).unwrap();
        std::fs::create_dir(dir.path().join("LSW_0")).unwrap();
        std::fs::write(dir.path().join("LSW_0/lsw.bin"), [2; 532]).unwrap();
        std::fs::write(dir.path().join("LSW_0/CODE.BIN"), [3; 3]).unwrap();
        std::fs::write(dir.path().join("LSW_0/other.txt"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("lego_data")).unwrap();
        std::fs::write(dir.path().join("poo.txt"), b"").unwrap();
        let saves = read(dir.path()).unwrap();
        assert_eq!(saves.keys().collect::<Vec<_>>(), [OPTIONS, "lsw_0/LSW.BIN"]);
    }

    #[test]
    fn writes_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &sample()).unwrap();
        assert_eq!(read(dir.path()).unwrap(), sample());
    }

    #[test]
    fn the_message_round_trips_and_refuses_bad_saves() {
        let message = to_message(&sample());
        assert_eq!(from_message(&message), Some(Ok(sample())));
        assert_eq!(
            from_message(&to_message(&Saves::new())),
            Some(Ok(Saves::new()))
        );
        assert_eq!(from_message(&serde_json::json!({"sdp": "x"})), None);
        let bad = serde_json::json!({ "pc_saves": { "lsw_0/CODE.BIN": "0102030" } });
        assert!(matches!(from_message(&bad), Some(Err(_))));
        let bad = serde_json::json!({ "pc_saves": { "../evil": "01020304" } });
        assert!(matches!(from_message(&bad), Some(Err(_))));
    }

    #[test]
    fn interrupted_host_is_recovered_once_before_a_guest_reuses_the_folder() {
        let data = tempfile::tempdir().unwrap();
        let data = data.path();
        let dir = run_dir(data);
        let room = open_room(data).unwrap();
        write(&dir, &sample()).unwrap();
        mark(&dir, Kept::Own).unwrap();
        assert!(open_room(data).is_err());
        assert!(!host_dir(data).exists());
        drop(room);

        let room = open_room(data).unwrap();
        assert_eq!(read(&host_dir(data)).unwrap(), sample());
        let mut guest = sample();
        guest.insert("lsw_0/LSW.BIN".into(), vec![7; 532]);
        write(&dir, &guest).unwrap();
        drop(room);
        let _room = open_room(data).unwrap();
        assert_eq!(read(&host_dir(data)).unwrap(), sample());
    }

    #[test]
    fn a_failed_first_read_does_not_mark_the_host_slots_seeded() {
        let data = tempfile::tempdir().unwrap();
        let install = data.path().join("missing");
        assert!(host(data.path(), &install).is_err());
        assert!(!host_dir(data.path()).exists());
        write(&install, &sample()).unwrap();
        assert_eq!(host(data.path(), &install).unwrap(), sample());
    }

    #[test]
    fn the_host_starts_from_its_install_then_keeps_its_own_slots() {
        let install = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        write(install.path(), &sample()).unwrap();
        assert_eq!(host(data.path(), install.path()).unwrap(), sample());

        // A co-op run changes a slot and the options.
        let run = tempfile::tempdir().unwrap();
        let mut played = sample();
        played.insert("lsw_0/LSW.BIN".into(), vec![9; 532]);
        played.insert(OPTIONS.into(), vec![8; 512]);
        write(run.path(), &played).unwrap();
        mark(run.path(), Kept::Own).unwrap();
        keep(run.path(), data.path(), install.path()).unwrap();

        // Solo play goes on separately; the options are shared.
        std::fs::write(install.path().join("lsw_0/LSW.BIN"), [7; 532]).unwrap();
        let next = host(data.path(), install.path()).unwrap();
        assert_eq!(next["lsw_0/LSW.BIN"], vec![9; 532]);
        assert_eq!(next[OPTIONS], vec![8; 512]);
        assert_eq!(read(install.path()).unwrap()[OPTIONS], vec![8; 512]);
    }

    #[test]
    fn a_free_play_runs_saves_are_kept_apart() {
        let install = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let (install, data) = (install.path(), data.path());
        write(install, &sample()).unwrap();
        let template = with_slots(solo(install).unwrap(), crate::start_saves::free_play_slots());
        assert_eq!(template.keys().collect::<Vec<_>>(), [OPTIONS, "lsw_5/CODE.BIN", "lsw_5/LSW.BIN"]);
        let play = |dir: &Path, saves: &Saves| {
            clear(dir).unwrap();
            write(dir, saves).unwrap();
            mark(dir, Kept::Run).unwrap();
        };
        let dir = solo_dir(data);

        // One that didn't save leaves nothing to continue.
        play(&dir, &template);
        assert!(!has_last_run(data));
        assert_eq!(last_run(data).unwrap(), None);

        // The player's own saves stay, and only the options go back.
        let mut played = template.clone();
        played.insert(OPTIONS.into(), vec![8; 512]);
        played.insert("lsw_5/LSW.BIN".into(), vec![9; 532]);
        played.insert("lsw_0/LSW.BIN".into(), vec![9; 532]);
        play(&dir, &played);
        keep(&dir, data, install).unwrap();
        let mut own = sample();
        own.insert(OPTIONS.into(), vec![8; 512]);
        assert_eq!(read(install).unwrap(), own);
        assert!(!host_dir(data).exists());
        played.remove(OPTIONS);
        assert_eq!(last_run(data).unwrap(), Some(played.clone()));

        // The next one that saves takes its place, here with Podrace closed before the game. So does one in a room.
        for (dir, in_room) in [(dir, false), (run_dir(data), true)] {
            played.remove("lsw_0/LSW.BIN");
            played.insert("lsw_5/LSW.BIN".into(), vec![if in_room { 11 } else { 10 }; 532]);
            play(&dir, &played);
            assert!(has_last_run(data));
            if in_room {
                assert_eq!(host(data, install).unwrap(), own);
            }
            assert_eq!(last_run(data).unwrap(), Some(played.clone()));
        }
    }

    #[test]
    fn cleanup_rejects_a_link_at_the_root_and_prepare_rejects_the_install_itself() {
        let data = tempfile::tempdir().unwrap();
        let root = data.path().join("レゴ Star Wars");
        std::fs::create_dir(&root).unwrap();
        let exe = root.join(crate::pc::EXE_NAME);
        std::fs::write(&exe, b"original").unwrap();
        let link = run_dir(data.path());
        link_dir(&root, &link).unwrap();
        assert!(clear(&link).is_err());
        assert!(open_room(data.path()).is_err());
        let install = Install { root, exe };
        assert!(prepare(&install.root, &install, &Saves::new()).is_err());
        assert_eq!(std::fs::read(&install.exe).unwrap(), b"original");
    }

    #[test]
    fn prepares_a_fresh_folder_without_touching_the_install() {
        let install_dir = tempfile::tempdir().unwrap();
        let root = install_dir.path();
        std::fs::write(root.join(crate::pc::EXE_NAME), b"exe").unwrap();
        std::fs::write(root.join("binkw32.dll"), b"bink").unwrap();
        std::fs::create_dir(root.join("LEGO_DATA")).unwrap();
        std::fs::write(root.join("LEGO_DATA/a.dat"), b"data").unwrap();
        let install = Install {
            root: root.to_path_buf(),
            exe: root.join(crate::pc::EXE_NAME),
        };
        let data = tempfile::tempdir().unwrap();
        let dir = run_dir(data.path());
        prepare(&dir, &install, &sample()).unwrap();
        assert_eq!(read(&dir).unwrap(), sample());
        prepare(&dir, &install, &Saves::new()).unwrap();
        assert_eq!(std::fs::read(dir.join("LEGO_DATA/a.dat")).unwrap(), b"data");
        assert_eq!(std::fs::read(dir.join("binkw32.dll")).unwrap(), b"bink");
        assert!(read(&dir).unwrap().is_empty());
        assert!(root.join("LEGO_DATA/a.dat").exists());
    }

    #[test]
    fn prepare_clears_readonly_on_copied_files_and_does_not_delete_through_nested_links() {
        let install_dir = tempfile::tempdir().unwrap();
        let root = install_dir.path();
        std::fs::write(root.join(crate::pc::EXE_NAME), b"exe").unwrap();
        std::fs::write(root.join("binkw32.dll"), b"bink").unwrap();
        for name in [crate::pc::EXE_NAME, "binkw32.dll"] {
            let path = root.join(name);
            let mut perms = std::fs::metadata(&path).unwrap().permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(&path, perms).unwrap();
        }
        std::fs::create_dir(root.join("lego_data")).unwrap();
        std::fs::write(root.join("lego_data/a.dat"), b"data").unwrap();

        let install = Install {
            root: root.to_path_buf(),
            exe: root.join(crate::pc::EXE_NAME),
        };
        let data = tempfile::tempdir().unwrap();
        let dir = run_dir(data.path());
        prepare(&dir, &install, &Saves::new()).unwrap();
        assert!(!std::fs::metadata(dir.join(crate::pc::EXE_NAME))
            .unwrap()
            .permissions()
            .readonly());
        assert!(!std::fs::metadata(dir.join("binkw32.dll"))
            .unwrap()
            .permissions()
            .readonly());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("binkw32.dll")).unwrap().permissions().mode();
            assert_eq!(mode & 0o022, 0, "only its owner can write to it");
        }

        // Even a symlink inside a subdirectory must never be traversed during clear().
        let external = tempfile::tempdir().unwrap();
        std::fs::write(external.path().join("precious.bin"), b"keep").unwrap();
        let nested = dir.join("lsw_0");
        std::fs::create_dir_all(&nested).unwrap();
        link_dir(external.path(), &nested.join("escape")).unwrap();

        prepare(&dir, &install, &Saves::new()).unwrap();
        assert!(external.path().join("precious.bin").exists());
        assert!(root.join("lego_data/a.dat").exists());

        // Restore write bit so tempdir cleanup succeeds everywhere.
        for name in [crate::pc::EXE_NAME, "binkw32.dll"] {
            clear_readonly(&root.join(name));
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_host_uses_the_copies_windows_keeps_for_a_game_in_program_files() {
        let install = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let from = |data: &Path| host_from(data, install.path(), Some(store.path())).unwrap();
        // The install has the options it shipped with, Windows' copy what solo play last wrote.
        std::fs::write(install.path().join(OPTIONS), vec![1; OPTIONS_SIZE]).unwrap();
        write(store.path(), &sample()).unwrap();
        assert_eq!(from(data.path()), sample());

        // Options changed in the room go back to the copy the game reads.
        let run = tempfile::tempdir().unwrap();
        let mut changed = sample();
        changed.insert(OPTIONS.into(), vec![5; OPTIONS_SIZE]);
        write(run.path(), &changed).unwrap();
        mark(run.path(), Kept::Own).unwrap();
        keep_in(run.path(), data.path(), install.path(), Some(store.path())).unwrap();
        assert_eq!(std::fs::read(store.path().join(OPTIONS)).unwrap(), vec![5; OPTIONS_SIZE]);
        assert_eq!(std::fs::read(install.path().join(OPTIONS)).unwrap(), vec![1; OPTIONS_SIZE]);
        assert_eq!(from(data.path()), changed);
    }

    #[test]
    #[cfg(unix)]
    fn keep_preserves_story_slots_and_options_when_install_dir_is_read_only() {
        use std::os::unix::fs::PermissionsExt;

        let install = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        write(install.path(), &sample()).unwrap();
        let _ = host(data.path(), install.path()).unwrap();

        // Simulate Program Files (x86): install directory cannot be written to.
        std::fs::set_permissions(install.path(), std::fs::Permissions::from_mode(0o555)).unwrap();

        let run = tempfile::tempdir().unwrap();
        let mut played = sample();
        played.insert("lsw_0/LSW.BIN".into(), vec![9; 532]);
        played.insert(OPTIONS.into(), vec![8; 512]);
        write(run.path(), &played).unwrap();
        mark(run.path(), Kept::Own).unwrap();

        let res = keep(run.path(), data.path(), install.path());
        std::fs::set_permissions(install.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        res.unwrap();

        let next = host(data.path(), install.path()).unwrap();
        assert_eq!(next["lsw_0/LSW.BIN"], vec![9; 532]);
        assert_eq!(next[OPTIONS], vec![8; 512]);
        // Install's original options were untouched because the folder was read-only.
        assert_eq!(read(install.path()).unwrap()[OPTIONS], vec![1; 512]);
    }

    #[test]
    fn mount_point_reparse_buffer_handles_spaces_parens_cross_drive_and_non_ascii() {
        let decode_u16 = |bytes: &[u8]| -> String {
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).unwrap()
        };

        for (raw, expected_print) in [
            (
                r"C:\Program Files (x86)\LEGO Star Wars\lego_data",
                r"C:\Program Files (x86)\LEGO Star Wars\lego_data",
            ),
            (
                r"D:\Games\レゴ スター・ウォーズ & (JP) %100%\lego_data\",
                r"D:\Games\レゴ スター・ウォーズ & (JP) %100%\lego_data",
            ),
            (
                r"\\?\D:/Games/LEGO Star Wars/lego_data",
                r"D:\Games\LEGO Star Wars\lego_data",
            ),
        ] {
            let wide: Vec<u16> = raw.encode_utf16().collect();
            let buf = mount_point_reparse_data(&wide).unwrap();
            assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 0xA000_0003);
            let reparse_len = u16::from_le_bytes(buf[4..6].try_into().unwrap()) as usize;
            assert_eq!(buf.len(), 8 + reparse_len);
            let sub_off = u16::from_le_bytes(buf[8..10].try_into().unwrap()) as usize;
            let sub_len = u16::from_le_bytes(buf[10..12].try_into().unwrap()) as usize;
            let print_off = u16::from_le_bytes(buf[12..14].try_into().unwrap()) as usize;
            let print_len = u16::from_le_bytes(buf[14..16].try_into().unwrap()) as usize;
            assert_eq!(sub_off, 0);
            assert_eq!(print_off, sub_len + 2);
            let path_buf = &buf[16..];
            assert_eq!(
                decode_u16(&path_buf[sub_off..sub_off + sub_len]),
                format!(r"\??\{expected_print}")
            );
            assert_eq!(&path_buf[sub_off + sub_len..sub_off + sub_len + 2], &[0, 0]);
            assert_eq!(
                decode_u16(&path_buf[print_off..print_off + print_len]),
                expected_print
            );
            assert_eq!(
                &path_buf[print_off + print_len..print_off + print_len + 2],
                &[0, 0]
            );
        }

        for bad in [r"\\server\share\lego_data", r"\\?\UNC\server\share\lego_data", "relative\\path"] {
            let wide: Vec<u16> = bad.encode_utf16().collect();
            assert!(mount_point_reparse_data(&wide).is_err(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn saves_and_prepare_work_with_spaces_and_symlinks_on_linux() {
        let tmp = tempfile::tempdir().unwrap();
        let real_root = tmp.path().join("Games/LEGO Star Wars (JP 1.0)");
        let real_data = tmp.path().join("shared data/LEGO_DATA");
        let real_slot = tmp.path().join("synced saves/LSW_0");
        std::fs::create_dir_all(&real_root).unwrap();
        std::fs::create_dir_all(&real_data).unwrap();
        std::fs::create_dir_all(&real_slot).unwrap();

        std::fs::write(real_root.join(crate::pc::EXE_NAME), b"exe").unwrap();
        std::fs::write(real_root.join("binkw32.dll"), b"bink").unwrap();
        std::fs::write(real_root.join("SWLEGO.BIN"), [1; OPTIONS_SIZE]).unwrap();
        std::fs::write(real_data.join("a.dat"), b"game-data").unwrap();
        std::fs::write(real_slot.join("LSW.BIN"), [2; 532]).unwrap();
        std::fs::write(real_slot.join("CODE.BIN"), [3; 4]).unwrap();

        // Symlinked lego_data and symlinked save slot inside the install folder.
        std::os::unix::fs::symlink(&real_data, real_root.join("lego_data")).unwrap();
        std::os::unix::fs::symlink(&real_slot, real_root.join("lsw_0")).unwrap();

        // Symlinked install root and symlinked Podrace data dir, both with spaces.
        let install_link = tmp.path().join("My Links/LSW Install");
        std::fs::create_dir_all(install_link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&real_root, &install_link).unwrap();

        let real_podrace_data = tmp.path().join("podrace data dir");
        std::fs::create_dir_all(&real_podrace_data).unwrap();
        let data_link = tmp.path().join("podrace data link");
        std::os::unix::fs::symlink(&real_podrace_data, &data_link).unwrap();

        let solo_saves = solo(&install_link).unwrap();
        assert_eq!(
            solo_saves.keys().collect::<Vec<_>>(),
            [OPTIONS, "lsw_0/CODE.BIN", "lsw_0/LSW.BIN"]
        );

        let host_saves = host(&data_link, &install_link).unwrap();
        assert_eq!(host_saves, solo_saves);

        let install = Install {
            root: install_link.clone(),
            exe: install_link.join(crate::pc::EXE_NAME),
        };
        let dir = run_dir(&data_link);
        prepare(&dir, &install, &host_saves).unwrap();
        assert_eq!(std::fs::read(dir.join("lego_data/a.dat")).unwrap(), b"game-data");
        assert_eq!(read(&dir).unwrap(), host_saves);

        // Update saves in run_dir and write them back via keep().
        let mut played = host_saves;
        played.insert("lsw_0/LSW.BIN".into(), vec![9; 532]);
        played.insert(OPTIONS.into(), vec![8; OPTIONS_SIZE]);
        write(&dir, &played).unwrap();
        mark(&dir, Kept::Own).unwrap();
        keep(&dir, &data_link, &install_link).unwrap();

        assert_eq!(read(&install_link).unwrap()[OPTIONS], vec![8; OPTIONS_SIZE]);
        assert_eq!(host(&data_link, &install_link).unwrap()["lsw_0/LSW.BIN"], vec![9; 532]);
        assert!(real_data.join("a.dat").exists());
    }

    #[test]
    fn prepare_writes_all_slots_without_temp_files_and_skips_invalid_names() {
        let install_dir = tempfile::tempdir().unwrap();
        let root = install_dir.path();
        std::fs::write(root.join(crate::pc::EXE_NAME), b"exe").unwrap();
        std::fs::write(root.join("binkw32.dll"), b"bink").unwrap();
        std::fs::create_dir(root.join("LEGO_DATA")).unwrap();
        let install = Install {
            root: root.to_path_buf(),
            exe: root.join(crate::pc::EXE_NAME),
        };
        let mut saves = Saves::new();
        saves.insert(OPTIONS.to_string(), vec![1u8; OPTIONS_SIZE]);
        for i in 0..MAX_SLOTS {
            saves.insert(format!("lsw_{i}/LSW.BIN"), vec![(i + 2) as u8; 532]);
            saves.insert(format!("lsw_{i}/CODE.BIN"), vec![(i + 3) as u8; 4]);
        }
        let mut with_invalid = saves.clone();
        with_invalid.insert("../escape.bin".into(), vec![9; 4]);

        let data = tempfile::tempdir().unwrap();
        let dir = run_dir(data.path());
        prepare(&dir, &install, &with_invalid).unwrap();
        assert_eq!(read(&dir).unwrap(), saves);
        assert!(!dir.join("SWLEGO.tmp").exists());
        assert!(!data.path().join("escape.bin").exists());
    }

    #[test]
    #[ignore = "measurement harness for pc_saves::prepare run folder creation"]
    fn measure_prepare_run_folder() {
        let root = std::env::var_os("PODRACE_BENCH_DIR")
            .map(PathBuf::from)
            .expect("set PODRACE_BENCH_DIR on a real filesystem (not /tmp)");
        let install_root = root.join("install");
        let run = root.join("run");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(install_root.join("LEGO_DATA")).unwrap();
        // Realistic sizes for the game exe and Bink DLL.
        std::fs::write(install_root.join(crate::pc::EXE_NAME), vec![0x5Au8; 6 * 1024 * 1024]).unwrap();
        std::fs::write(install_root.join("binkw32.dll"), vec![0xA5u8; 350 * 1024]).unwrap();
        std::fs::write(install_root.join("LEGO_DATA/a.dat"), b"data").unwrap();
        let install = Install {
            root: install_root.clone(),
            exe: install_root.join(crate::pc::EXE_NAME),
        };
        let filter_slots: Option<usize> = std::env::var("PODRACE_BENCH_SLOTS").ok().and_then(|s| s.parse().ok());
        let runs: usize = std::env::var("PODRACE_BENCH_RUNS").ok().and_then(|s| s.parse().ok()).unwrap_or(5);
        for slot_count in [1usize, 6, 16] {
            if filter_slots.is_some_and(|want| want != slot_count) {
                continue;
            }
            let mut saves = Saves::new();
            saves.insert(OPTIONS.to_string(), vec![1u8; OPTIONS_SIZE]);
            for i in 0..slot_count {
                saves.insert(format!("lsw_{i}/LSW.BIN"), vec![(i + 2) as u8; 532]);
                saves.insert(format!("lsw_{i}/CODE.BIN"), vec![(i + 3) as u8; 4]);
            }
            // Warm up once so directory setup is steady across runs.
            prepare(&run, &install, &saves).unwrap();
            let mut times = Vec::with_capacity(runs);
            for _ in 0..runs {
                let t0 = std::time::Instant::now();
                prepare(&run, &install, &saves).unwrap();
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            assert_eq!(read(&run).unwrap(), saves);
            let mut sorted = times.clone();
            sorted.sort_by(f64::total_cmp);
            let median = sorted[sorted.len() / 2];
            let min = sorted[0];
            let max = sorted[sorted.len() - 1];
            println!(
                "B | {slot_count:2} slots ({:2} files): median {median:.2} ms (range {min:.2}..{max:.2} ms; runs: {times:.2?})",
                1 + 2 * slot_count
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
