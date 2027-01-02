// SPDX-License-Identifier: GPL-2.0-or-later
//! Packs the recordings from before Podrace packed each one itself, while nothing else runs.

use std::cmp::Reverse;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, Thread};

use sha2::{Digest, Sha256};

use super::recorded::{is_noted, recorded, remember, unfinished};
use super::{load_checked, packed, recordings, root, OpenError, EXTENSION};

pub struct OldOnes {
    idle: Arc<AtomicBool>,
    worker: Thread,
}

impl OldOnes {
    /// Packs them one after another once it may.
    pub fn pack(data: &Path) -> Self {
        let idle = Arc::new(AtomicBool::new(false));
        let (data, may) = (data.to_owned(), idle.clone());
        let worker = thread::spawn(move || work(&data, &may));
        Self { idle, worker: worker.thread().clone() }
    }

    /// `idle`: nothing else runs. It finishes the one it's at, which takes a second for an hour of play.
    pub fn may_work(&self, idle: bool) {
        if !self.idle.swap(idle, Ordering::Relaxed) && idle {
            self.worker.unpark();
        }
    }
}

/// Is there once all of them are packed, so that no later start has to look at each recording.
fn done(data: &Path) -> PathBuf {
    data.join("pc-old-recordings-packed")
}

pub(super) fn work(data: &Path, idle: &AtomicBool) {
    let wait = || {
        while !idle.load(Ordering::Relaxed) {
            thread::park();
        }
    };
    wait();
    if done(data).exists() || tempfile::tempfile_in(root(data)).is_err() {
        return;
    }
    let Ok(found) = find(data) else { return };
    let (mut all, mut any) = (true, false);
    for path in found {
        wait();
        match pack(data, &path) {
            Ok(packed) => any |= packed,
            // The disk may be too full for this one and not for a smaller one, which makes room.
            Err(e) => {
                eprintln!("Podrace: couldn't pack an old recording: {e}");
                all = false;
            }
        }
    }
    if all {
        let _ = fs::write(done(data), "");
    }
    // Or the list would have to read them again when someone wants to see it.
    if any {
        wait();
        recordings(data);
    }
}

/// Recordings that are over, the largest first. One that the player has made read-only stays as it is, and so does one
/// with another name somewhere, which would only take more space.
fn find(data: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found: Vec<(u64, PathBuf)> = Vec::new();
    for entry in fs::read_dir(root(data))? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|e| e != EXTENSION) {
            continue;
        }
        // This says what a link is, and not what it leads to.
        let about = entry.metadata()?;
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&about) > 1 {
            continue;
        }
        if about.is_file() && !about.permissions().readonly() && !unfinished(data).join(entry.file_name()).exists() {
            found.push((about.len(), path));
        }
    }
    found.sort_by_key(|(size, _)| Reverse(*size));
    Ok(found.into_iter().map(|(_, path)| path).collect())
}

/// False if it stays as it is.
fn pack(data: &Path, path: &Path) -> io::Result<bool> {
    if !packed::is_unpacked(path)? {
        return Ok(false);
    }
    let (about, whole) = (fs::metadata(path)?, fs::read(path)?);
    match load_checked(path) {
        // One from before 1.0 only plays in the Podrace that made it, which can't read a packed one.
        Ok(replay) if !replay.truncated && replay.compatibility().is_compatible() => {}
        Err(OpenError::Io(e)) => return Err(e),
        // What can still be read of a damaged one isn't worth a risk.
        _ => return Ok(false),
    }
    let Some(part) = packed::pack_beside(path, &whole)? else { return Ok(false) };
    // The packed one is as much this PC's. It's noted first, as a note of one that isn't there harms nobody.
    if recorded(data)?.contains(&(format!("{:x}", Sha256::digest(&whole)), about.len())) {
        remember(data, &part)?;
        if !is_noted(data, &part)? {
            return Err(io::Error::other("it couldn't be noted"));
        }
    }
    let written = about.modified()?;
    packed::replace(path, part, |now| now.len() == about.len() && now.modified().is_ok_and(|at| at == written))?;
    Ok(true)
}
