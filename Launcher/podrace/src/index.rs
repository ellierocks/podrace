//! What was read from a folder of recordings, kept in a file, so that only new and changed ones are read
//! again.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::UNIX_EPOCH,
};

/// Raise it when what is read from a recording changes.
const VERSION: u32 = 10;

/// A file's size and when it last changed, and the same of what lies beside it. Recordings are written once.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp((u64, u64), Option<(u64, u64)>);

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    let changed = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), changed.as_nanos() as u64))
}

#[derive(Serialize, Deserialize)]
struct Stored<T> {
    version: u32,
    files: HashMap<PathBuf, (Stamp, T)>,
}

/// What `read` makes of each file, in no order, without those it can't read. `index` is the file that
/// remembers them. Losing it only costs time. `beside` is another file that `read` goes by, if it's there.
pub fn read_all<T>(index: &Path, paths: Vec<PathBuf>, beside: fn(&Path) -> PathBuf, read: impl Fn(&Path) -> Option<T> + Sync) -> Vec<T>
where
    T: Serialize + DeserializeOwned + Clone + Send + Sync,
{
    let mut known = fs::read(index)
        .ok()
        .and_then(|data| serde_json::from_slice::<Stored<T>>(&data).ok())
        .filter(|stored| stored.version == VERSION)
        .map_or_else(HashMap::new, |stored| stored.files);
    let before = known.len();
    let (mut files, mut unread) = (HashMap::new(), Vec::new());
    for path in paths {
        // The time is from before the file is read, so a change meanwhile is noticed the next time.
        let Some(stamp) = stamp(&path).map(|own| Stamp(own, stamp(&beside(&path)))) else { continue };
        match known.remove(&path) {
            Some((s, value)) if s == stamp => {
                files.insert(path, (stamp, value));
            }
            _ => unread.push((path, stamp)),
        }
    }
    let read = in_parallel(&unread, |(path, _)| read(path));
    let changed = read.iter().any(Option::is_some) || files.len() != before;
    files.extend(unread.into_iter().zip(read).filter_map(|((path, stamp), v)| Some((path, (stamp, v?)))));
    let stored = Stored { version: VERSION, files };
    if changed {
        store(index, &stored);
    }
    stored.files.into_values().map(|(_, value)| value).collect()
}

/// Updates entries for `changes` whose files were rewritten in place with the same logical contents, so the
/// next list doesn't have to read them again. `update` receives each change, the file's current size on disk,
/// and the stored entry, and returns whether the entry was updated.
pub fn restamp<T, V>(
    index: &Path,
    beside: fn(&Path) -> PathBuf,
    changes: &HashMap<PathBuf, V>,
    mut update: impl FnMut(&V, u64, &mut T) -> bool,
) where
    T: Serialize + DeserializeOwned,
{
    if changes.is_empty() {
        return;
    }
    let Ok(data) = fs::read(index) else { return };
    let Ok(mut stored) = serde_json::from_slice::<Stored<T>>(&data) else { return };
    if stored.version != VERSION {
        return;
    }
    let mut changed = false;
    for (path, change) in changes {
        let Some((old_stamp, value)) = stored.files.get_mut(path) else { continue };
        let Some(own) = stamp(path) else { continue };
        if update(change, own.0, value) {
            *old_stamp = Stamp(own, stamp(&beside(path)));
            changed = true;
        }
    }
    if changed {
        store(index, &stored);
    }
}

fn store<T: Serialize>(index: &Path, stored: &Stored<T>) {
    let Some(dir) = index.parent().filter(|dir| dir.is_dir()) else { return };
    let Ok(data) = serde_json::to_vec(stored) else { return };
    // Whole or not at all.
    if let Ok(mut temp) = tempfile::NamedTempFile::new_in(dir) {
        if std::io::Write::write_all(&mut temp, &data).is_ok() {
            let _ = temp.persist(index);
        }
    }
}

/// Does the work for each item on up to eight threads. The results are in the items' order.
pub fn in_parallel<I: Sync, O: Send>(items: &[I], work: impl Fn(&I) -> O + Sync) -> Vec<O> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let workers = cores.min(8).min(items.len().div_ceil(2));
    if workers <= 1 {
        return items.iter().map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let mut done: Vec<(usize, O)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut local = Vec::new();
                    while let Some((i, item)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, items.get(i)?))) {
                        local.push((i, work(item)));
                    }
                    local
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, out)| out).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_and_changed_files_are_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join(".index.json");
        let paths: Vec<_> = (0..20).map(|i| dir.path().join(format!("{i}.podrace"))).collect();
        for path in &paths {
            fs::write(path, "one").unwrap();
        }
        let reads = AtomicUsize::new(0);
        let list = |paths: &[PathBuf]| {
            reads.store(0, Ordering::Relaxed);
            let mut found = read_all(&index, paths.to_vec(), |p| p.with_extension("check"), |p| {
                reads.fetch_add(1, Ordering::Relaxed);
                fs::read_to_string(p).ok().filter(|t| t != "damaged")
            });
            found.sort();
            (reads.load(Ordering::Relaxed), found)
        };
        assert_eq!(list(&paths), (20, vec!["one".to_string(); 20]));
        assert_eq!(list(&paths).0, 0);
        fs::write(&paths[3], "three").unwrap();
        let (count, found) = list(&paths);
        assert_eq!((count, found.len(), found[19].as_str()), (1, 20, "three"));
        fs::write(paths[5].with_extension("check"), "new").unwrap();
        assert_eq!((list(&paths).0, list(&paths).0), (1, 0));
        fs::write(&paths[4], "damaged").unwrap();
        assert_eq!(list(&paths).1.len(), 19);
        // One that's gone is forgotten, and a broken index is made anew.
        fs::remove_file(&paths[3]).unwrap();
        assert!(!list(&paths).1.contains(&"three".into()));
        fs::write(&index, "{").unwrap();
        assert_eq!(list(&paths), (19, vec!["one".to_string(); 18]));
        assert_eq!(list(&[]), (0, vec![]));
    }

    #[test]
    fn restamp_updates_rewritten_entries_without_rereading() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join(".index.json");
        let paths: Vec<_> = (0..4).map(|i| dir.path().join(format!("{i}.podrace-pc"))).collect();
        for path in &paths {
            fs::write(path, "unpacked-bytes").unwrap();
        }
        let reads = AtomicUsize::new(0);
        let list = || {
            reads.store(0, Ordering::Relaxed);
            let mut found = read_all(&index, paths.clone(), |p| p.with_extension("check"), |p| {
                reads.fetch_add(1, Ordering::Relaxed);
                Some((p.file_name()?.to_string_lossy().into_owned(), fs::metadata(p).ok()?.len()))
            });
            found.sort();
            (reads.load(Ordering::Relaxed), found)
        };
        assert_eq!(list().0, 4);
        assert_eq!(list().0, 0);

        // Rewrite two files in place to smaller sizes; restamp only the matching size.
        fs::write(&paths[0], "small").unwrap();
        fs::write(&paths[1], "tiny").unwrap();
        let changes = HashMap::from([
            (paths[0].clone(), 5u64),
            // Wrong expected size: must not be restamped so next read notices the real file.
            (paths[1].clone(), 999u64),
        ]);
        restamp::<(String, u64), _>(&index, |p| p.with_extension("check"), &changes, |&expected, now, entry| {
            if now != expected {
                return false;
            }
            entry.1 = now;
            true
        });
        let (count, found) = list();
        assert_eq!(count, 1);
        assert_eq!(found[0], ("0.podrace-pc".into(), 5));
        assert_eq!(found[1], ("1.podrace-pc".into(), 4));
        assert_eq!(list().0, 0);
    }
}
