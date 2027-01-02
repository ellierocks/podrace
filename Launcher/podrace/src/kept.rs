// SPDX-License-Identifier: GPL-2.0-or-later
//! What Podrace adds to the end of a GameCube recording after it was made, so that it stays one file: what a check
//! found (checks.rs), and the emulator's states to jump to (RecordedStates.h). Nothing before that ever changes, and
//! a recording without them, or whose end was cut off, is as good as it was. They can always be made again.
//!
//! A state goes straight into the emulator, so only those that this computer made are used. They are signed with a
//! number in the settings that nobody else has.

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::replays::{write_chunk, CHUNK_HEADER_SIZE};

/// Signature, `u32` frame of the recording at which the console was turned on, and what the emulator made.
pub const TAG_STATES: u8 = 0x0a;
/// A `checks::Check`, as JSON.
pub const TAG_CHECK: u8 = 0x0b;
const HEADER: u64 = 8;
const SIGNATURE: usize = 32;
/// The signature and the frame.
pub const STATES_HEAD: usize = SIGNATURE + 4;
pub const BOOT: std::ops::Range<usize> = SIGNATURE..STATES_HEAD;

pub type Key = [u8; 32];

pub fn new_key() -> String {
    (0..32).map(|_| format!("{:02x}", fastrand::u8(..))).collect()
}

/// Anything makes a key. One that was damaged only isn't the same any more.
pub fn key(saved: &str) -> Key {
    Sha256::digest(saved).into()
}

/// What is at the end of a recording.
#[derive(Default)]
pub struct Kept {
    /// Where the recording itself ends.
    end: u64,
    /// With their heads.
    states: Vec<Vec<u8>>,
    check: Option<Vec<u8>>,
}

impl Kept {
    fn read(file: &mut (impl Read + Seek)) -> io::Result<Self> {
        let size = file.seek(SeekFrom::End(0))?;
        let mut kept = Self { end: HEADER, ..Default::default() };
        let mut at = HEADER;
        while at + CHUNK_HEADER_SIZE <= size {
            file.seek(SeekFrom::Start(at))?;
            let mut head = [0; CHUNK_HEADER_SIZE as usize];
            file.read_exact(&mut head)?;
            let len = u64::from(u32::from_le_bytes(head[1..].try_into().unwrap()));
            at += CHUNK_HEADER_SIZE + len;
            if at > size {
                break;
            }
            let mut body = || {
                let mut body = vec![0; len as usize];
                file.read_exact(&mut body).map(|()| body)
            };
            match head[0] {
                TAG_STATES => kept.states.push(body()?),
                TAG_CHECK => kept.check = Some(body()?),
                // Something of the recording is after them, so they are part of it too.
                _ => kept = Self { end: at, ..Default::default() },
            }
        }
        Ok(kept)
    }
}

fn open(path: &Path) -> io::Result<BufReader<File>> {
    Ok(BufReader::with_capacity(64 << 10, File::open(path)?))
}

/// The same for the same recording, whatever was added to it since.
fn sum(file: &mut (impl Read + Seek), end: u64) -> io::Result<[u8; 32]> {
    file.seek(SeekFrom::Start(0))?;
    let mut sum = Sha256::new();
    if io::copy(&mut file.take(end), &mut sum)? != end {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(sum.finalize().into())
}

/// HMAC-SHA256.
fn sign(key: &Key, recording: &[u8; 32], states: &[u8]) -> [u8; SIGNATURE] {
    let pad = |with: u8| {
        let mut block = [with; 64];
        block.iter_mut().zip(key).for_each(|(byte, key)| *byte ^= key);
        block
    };
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(recording).chain_update(states).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

/// The states for what was played from `boot` on, as a chunk for the emulator, if this computer made them.
pub fn states(path: &Path, key: &Key, boot: u32) -> Option<Vec<u8>> {
    let mut file = open(path).ok()?;
    let kept = Kept::read(&mut file).ok()?;
    let mut mine = kept.states.into_iter().filter(|s| s.len() > STATES_HEAD && s[BOOT] == boot.to_le_bytes());
    let found = mine.next_back()?;
    let recording = sum(&mut file, kept.end).ok()?;
    // Comparing it takes as long whatever is in there: nobody learns anything from a file of their own.
    (sign(key, &recording, &found[SIGNATURE..]) == found[..SIGNATURE]).then_some(found)
}

/// What a check found, and nothing if there was none.
pub fn check(path: &Path) -> Option<Vec<u8>> {
    Kept::read(&mut open(path).ok()?).ok()?.check
}

/// Puts these at the end of a recording, in place of the ones from before.
pub fn keep(path: &Path, key: &Key, states: Option<(u32, &[u8])>, check: Option<&[u8]>) -> io::Result<()> {
    let mut file = File::options().read(true).write(true).open(path)?;
    let about = file.metadata()?;
    let mut kept = Kept::read(&mut BufReader::new(&file))?;
    if let Some((boot, made)) = states {
        let recording = sum(&mut BufReader::with_capacity(64 << 10, &file), kept.end)?;
        let body = [&boot.to_le_bytes()[..], made].concat();
        kept.states.retain(|s| s.len() > STATES_HEAD && s[BOOT] != boot.to_le_bytes());
        kept.states.push([&sign(key, &recording, &body)[..], &body].concat());
    }
    if let Some(check) = check {
        kept.check = Some(check.to_vec());
    }
    let mut end = Vec::new();
    if let Some(check) = &kept.check {
        write_chunk(&mut end, TAG_CHECK, check)?;
    }
    for states in &kept.states {
        write_chunk(&mut end, TAG_STATES, states)?;
    }
    // Whatever stops this on the way, the recording itself is whole.
    file.set_len(kept.end)?;
    file.seek(SeekFrom::Start(kept.end))?;
    file.write_all(&end)?;
    // The list goes by when a recording was made.
    if let Ok(made) = about.modified() {
        let _ = file.set_modified(made);
    }
    file.sync_all()
}

/// The SHA-256 of a recording as it was made, which it keeps whatever is added to it. `copy_recording`'s file has it.
pub fn sha256(path: &Path) -> io::Result<String> {
    let mut all = Hashing(Sha256::new());
    copy_recording(path, &mut all)?;
    Ok(format!("{:x}", all.0.finalize()))
}

struct Hashing(Sha256);

impl Write for Hashing {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Copies a recording as it was made, for somebody else. They can't use the states, and check it themselves.
pub fn copy_recording(from: &Path, to: &mut impl Write) -> io::Result<u64> {
    let mut file = open(from)?;
    let end = if crate::replays::is_replay(from) { Kept::read(&mut file)?.end } else { fs::metadata(from)?.len() };
    file.seek(SeekFrom::Start(0))?;
    io::copy(&mut file.take(end), to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recording(dir: &Path) -> (std::path::PathBuf, Vec<u8>) {
        let path = dir.join("run.podrace");
        let mut bytes = b"PODR\x02\0\0\0".to_vec();
        for (tag, body) in [(1, &b"{}"[..]), (3, &[7; 300]), (4, b"\x01\0\0\0ENDR")] {
            write_chunk(&mut bytes, tag, body).unwrap();
        }
        fs::write(&path, &bytes).unwrap();
        (path, bytes)
    }

    #[test]
    fn the_recording_stays_as_it_was_and_only_our_states_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let (path, before) = recording(dir.path());
        let (ours, theirs) = (key("a"), key("b"));
        assert!(states(&path, &ours, 0).is_none() && check(&path).is_none());

        keep(&path, &ours, Some((0, b"states")), None).unwrap();
        keep(&path, &ours, Some((500, b"of a later boot")), Some(b"found")).unwrap();
        keep(&path, &ours, Some((0, b"more states")), None).unwrap();
        let after = fs::read(&path).unwrap();
        assert!(after.starts_with(&before));
        assert_eq!(states(&path, &ours, 0).unwrap()[STATES_HEAD..], *b"more states");
        assert_eq!(states(&path, &ours, 500).unwrap()[STATES_HEAD..], *b"of a later boot");
        assert_eq!(check(&path).unwrap(), b"found");
        // Another computer has another key.
        assert!(states(&path, &theirs, 0).is_none());
        // Nor are they good for another recording.
        let other = dir.path().join("other.podrace");
        let mut changed = after.clone();
        changed[20] ^= 1;
        fs::write(&other, changed).unwrap();
        assert!(states(&other, &ours, 0).is_none());

        let mut shared = Vec::new();
        copy_recording(&path, &mut shared).unwrap();
        assert_eq!(shared, before);
    }

    #[test]
    fn an_end_that_was_cut_off_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let (path, before) = recording(dir.path());
        let ours = key("a");
        keep(&path, &ours, Some((0, b"states")), Some(b"found")).unwrap();
        let whole = fs::read(&path).unwrap();
        for len in before.len()..whole.len() {
            fs::write(&path, &whole[..len]).unwrap();
            assert!(states(&path, &ours, 0).is_none());
            keep(&path, &ours, Some((0, b"states")), Some(b"found")).unwrap();
            assert!(fs::read(&path).unwrap() == whole);
        }
    }
}
