//! What playing a recording unseen has shown of the run in it. A Wii recording only has the levels it was
//! in, and the game's save table and rooms come from playing it. The findings are kept at the end of the
//! recording (kept.rs).
use crate::clock::Record;
use crate::kept;
use crate::replays::{RoomKind, RoomSplit, Timeline};
use crate::runs::What;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const LOAD: u8 = 2;
const DESYNC: u8 = 4;
const CHAPTER: u8 = 5;
const FREE_PLAY: u8 = 6;
pub const CLOCK: u8 = 8;

/// A marker (PodraceReplay.h).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Marker {
    frame: u32,
    kind: u8,
    flags: u8,
    value: i32,
}

/// What a check found in the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    /// It played to the end as it was recorded.
    Matched,
    /// It went another way from this frame on.
    Differs(u32),
}

/// What the emulator has said so far of a recording that it plays ahead (LinkReplay.h).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// The first frame it played and the last.
    part: Option<(u32, u32)>,
    markers: Vec<Marker>,
    rooms: Vec<RoomSplit>,
    /// The console's clock, if the recording doesn't have it.
    #[serde(default)]
    clock: Vec<Record>,
}

impl Check {
    pub fn of(part: Option<(u32, u32)>) -> Self {
        Self { part, ..Default::default() }
    }

    pub fn part(&self) -> Option<(u32, u32)> {
        self.part
    }

    /// Takes in what a line from the emulator says. `skipped`: the frames of the recording before the
    /// part that is played.
    pub fn add(&mut self, line: &serde_json::Value, skipped: u32) {
        if let Some(mut marker) = line.get("seen").and_then(|m| Marker::deserialize(m).ok()) {
            marker.frame += skipped;
            if marker.kind == CLOCK {
                self.clock.push(Record { frame: marker.frame, ms: marker.value.max(0) as u32, refreshes: marker.flags });
                return;
            }
            let shown = marker.kind == LOAD && marker.flags == 0;
            if (shown || [DESYNC, CHAPTER, FREE_PLAY].contains(&marker.kind)) && !self.markers.contains(&marker) {
                self.markers.push(marker);
            }
        }
        if let Some(room) = line.get("room").and_then(|room| read_room(room, skipped)) {
            if !self.rooms.contains(&room) {
                self.rooms.push(room);
            }
        }
    }

    pub fn outcome(&self) -> Outcome {
        self.markers.iter().filter(|m| m.kind == DESYNC).map(|m| m.frame).min().map_or(Outcome::Matched, Outcome::Differs)
    }

    /// The markers from before it went another way.
    fn good(&self) -> impl Iterator<Item = &Marker> {
        let end = match self.outcome() {
            Outcome::Matched => u32::MAX,
            Outcome::Differs(frame) => frame,
        };
        self.markers.iter().filter(move |m| m.frame < end && m.kind != DESYNC)
    }

    /// The changes of the save table, whether the game was in Free Play, and when each level came up.
    pub fn table(&self) -> Vec<(u32, What)> {
        let what = |m: &Marker| match m.kind {
            CHAPTER => What::Table(m.flags, m.value as u16),
            LOAD => What::Shown(m.value),
            _ => What::FreePlay(m.value != 0),
        };
        let first = self.part.map_or(0, |(first, _)| first);
        std::iter::once((first, What::FreePlay(false))).chain(self.good().map(|m| (m.frame, what(m)))).collect()
    }

    /// Gives a replay what its own file lacks.
    pub fn add_to(&self, timeline: &mut Timeline) {
        let (table, shown) = (timeline.has_table(), timeline.has_shown());
        for m in self.good().filter(|m| if m.kind == LOAD { !shown } else { !table }) {
            timeline.mark(m.frame, m.kind, m.flags, m.value);
        }
        if timeline.rooms().is_empty() {
            timeline.rooms().clone_from(&self.rooms);
        }
        if timeline.clock().is_empty() {
            timeline.clock().clone_from(self.clock());
        }
    }

    /// The console's clock over the whole recording. After a difference it isn't that of the run.
    pub fn clock(&self) -> &Vec<Record> {
        static NONE: Vec<Record> = Vec::new();
        if self.outcome() == Outcome::Matched { &self.clock } else { &NONE }
    }

    pub fn rooms(&self) -> &[RoomSplit] {
        &self.rooms
    }

    /// Puts it in the recording, with the emulator's states for what was played from the frame `boot` on.
    pub fn keep(&self, replay: &Path, key: &kept::Key, states: Option<(u32, &[u8])>) -> io::Result<()> {
        kept::keep(replay, key, states, Some(&serde_json::to_vec(self)?))?;
        let _ = fs::remove_file(path(replay));
        Ok(())
    }
}

fn read_room(room: &serde_json::Value, skipped: u32) -> Option<RoomSplit> {
    let int = |name: &str| room.get(name)?.as_i64();
    let kind = match int("kind")? {
        1 => RoomKind::Split,
        2 => RoomKind::ChapterEnd,
        3 => RoomKind::NewGame,
        4 => RoomKind::RunEnd,
        5 => RoomKind::Continue,
        _ => return None,
    };
    let end = u32::try_from(int("end_frame")?).ok()?;
    Some(RoomSplit {
        start_frame: u32::try_from(int("start_frame")?).ok()?.checked_add(skipped)?,
        // 0 for what happens in a moment.
        end_frame: if end == 0 { 0 } else { end.checked_add(skipped)? },
        level: i32::try_from(int("level")?).ok()?,
        kind,
        flags: int("flags")? as u8,
        name: room.get("name")?.as_str()?.to_owned(),
    })
}

/// Where Podrace 1.2 and older kept the check of a replay, beside it.
pub fn path(replay: &Path) -> PathBuf {
    let mut name = replay.file_name().unwrap_or_default().to_owned();
    name.push(".json");
    replay.parent().unwrap_or(Path::new("")).join(".checks").join(name)
}

pub fn load(replay: &Path) -> Option<Check> {
    kept::check(replay).and_then(|check| serde_json::from_slice(&check).ok()).or_else(|| load_old(replay))
}

pub fn load_old(replay: &Path) -> Option<Check> {
    serde_json::from_slice(&fs::read(path(replay)).ok()?).ok()
}

/// Puts the checks that are still beside recordings into them.
pub fn take_in_old(root: &Path, key: &kept::Key) {
    let folder = root.join(".checks");
    for entry in fs::read_dir(&folder).into_iter().flatten().filter_map(Result::ok) {
        let beside = entry.path();
        let replay = root.join(beside.file_stem().unwrap_or_default());
        if beside.extension().is_none_or(|ext| ext != "json") || path(&replay) != beside {
            continue;
        }
        match load_old(&replay) {
            // A recording that has one has a newer one.
            Some(check) if crate::replays::is_replay(&replay) && kept::check(&replay).is_none() => {
                let _ = check.keep(&replay, key, None);
            }
            _ => {
                let _ = fs::remove_file(&beside);
            }
        }
    }
    // Only if nothing is left in there.
    let _ = fs::remove_dir(folder);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_the_emulator_saw_in_the_replay() {
        let dir = tempfile::tempdir().unwrap();
        let replay = dir.path().join("run.podrace");
        assert_eq!(load(&replay), None);
        let mut check = Check::of(Some((100, 900)));
        for line in [
            r#"{"seen":{"frame":5,"kind":5,"flags":7,"value":2571}}"#,
            // Said again when a check goes on from an earlier one.
            r#"{"seen":{"frame":5,"kind":5,"flags":7,"value":2571}}"#,
            r#"{"seen":{"frame":9,"kind":1,"flags":0,"value":124}}"#,
            r#"{"seen":{"frame":9,"kind":8,"flags":1,"value":4000}}"#,
            r#"{"room":{"start_frame":10,"end_frame":0,"level":124,"kind":3,"flags":1,"name":"New Game"}}"#,
            r#"{"status":"seeking","detail":"0/5/800"}"#,
        ] {
            check.add(&serde_json::from_str(line).unwrap(), 100);
        }
        assert_eq!((check.markers.len(), check.rooms.len()), (1, 1));
        assert_eq!((check.rooms[0].start_frame, check.rooms[0].end_frame), (110, 0));
        assert_eq!(check.table(), [(100, What::FreePlay(false)), (105, What::Table(7, 2571))]);
        assert_eq!(check.outcome(), Outcome::Matched);
        assert_eq!(check.clock(), &[Record { frame: 109, ms: 4000, refreshes: 1 }]);
        fs::write(&replay, b"PODR\x02\0\0\0").unwrap();
        check.keep(&replay, &[7; 32], None).unwrap();
        assert_eq!(load(&replay), Some(check.clone()));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        // Nothing after a difference counts.
        check.add(&serde_json::from_str(r#"{"seen":{"frame":3,"kind":4,"flags":0,"value":0}}"#).unwrap(), 100);
        assert_eq!(check.outcome(), Outcome::Differs(103));
        assert!(check.clock().is_empty());
        assert_eq!(check.table().len(), 1);
    }
}
