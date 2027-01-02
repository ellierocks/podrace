// SPDX-License-Identifier: GPL-2.0-or-later
//! Packs the recordings from before Podrace packed each one itself, while nothing else runs.

use std::cmp::Reverse;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, Thread};

use super::format::open_contents;
use super::recorded::{has_end, is_noted, remember, unfinished};
use super::{packed, recordings, root, EXTENSION};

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

    /// `idle`: nothing else runs. It stops as soon as something does, and begins that one again later.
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
    let mut all = true;
    for path in find(data) {
        let packed = loop {
            match pack(data, &path, idle) {
                Err(e) if e.kind() == ErrorKind::Interrupted => wait(),
                packed => break packed,
            }
        };
        // The disk may be too full for this one and not for a smaller one, which makes room.
        if let Err(e) = packed {
            eprintln!("Podrace: couldn't pack an old recording: {e}");
            all = false;
        }
    }
    if all {
        let _ = fs::write(done(data), "");
    }
    // Or the list would have to read them all again when someone wants to see it.
    wait();
    recordings(data);
}

/// Those that aren't packed, the largest first. One that the player has made read-only stays as it is, and so does one
/// with another name somewhere, which would only take more space.
fn find(data: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(u64, PathBuf)> = Vec::new();
    for entry in fs::read_dir(root(data)).into_iter().flatten().flatten() {
        let path = entry.path();
        // This says what a link is, and not what it leads to.
        let Ok(about) = entry.metadata() else { continue };
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&about) > 1 {
            continue;
        }
        let whole = path.extension().is_some_and(|e| e == EXTENSION)
            && about.is_file()
            && !about.permissions().readonly()
            && !unfinished(data).join(entry.file_name()).exists()
            && packed::is_unpacked(&path).unwrap_or(false)
            && has_end(&path).unwrap_or(false);
        if whole {
            found.push((about.len(), path));
        }
    }
    found.sort_by_key(|(size, _)| Reverse(*size));
    found.into_iter().map(|(_, path)| path).collect()
}

fn pack(data: &Path, path: &Path, idle: &AtomicBool) -> io::Result<()> {
    // What can still be read of a damaged one isn't worth a risk.
    if !open_contents(path).is_ok_and(|found| found.complete) {
        return Ok(());
    }
    let about = fs::metadata(path)?;
    let (own, whole) = (is_noted(data, path)?, fs::read(path)?);
    let Some(part) = packed::pack_beside(path, &whole, idle)? else { return Ok(()) };
    // The packed one is as much this PC's. It's noted first, as a note of one that isn't there harms nobody.
    if own {
        remember(data, &part)?;
        if !is_noted(data, &part)? {
            return Err(io::Error::other("it couldn't be noted"));
        }
    }
    let written = about.modified()?;
    packed::replace(path, part, |now| now.len() == about.len() && now.modified().is_ok_and(|at| at == written))
}
