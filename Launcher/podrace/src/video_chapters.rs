// SPDX-License-Identifier: GPL-2.0-or-later
//! Where a run's chapters begin in its video, as YouTube reads them from the video's description.

use crate::chapters;
use crate::clock::Clock;

/// YouTube shows no chapters at all unless there are this many, the first at 0:00, each this many seconds long.
const FEWEST: usize = 3;
const SHORTEST: u64 = 10;

/// Where something is in a video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    Seconds(f64),
    /// This much of the way through one of the parts that it's made of, from 0 to 1.
    Part(usize, f64),
}

pub type Mark = (At, &'static str);

/// The frames from `first` to `last` at which a run goes into a chapter for the first time, by when it went into
/// each level. What comes before them is the chapter that it's in by then, or its start.
pub fn entered(mut levels: Vec<(u32, i32)>, first: u32, last: u32) -> Vec<(u32, &'static str)> {
    levels.sort_by_key(|&(frame, _)| frame);
    let before = levels.partition_point(|&(frame, _)| frame <= first);
    let begins = levels[..before].last().and_then(|&(_, level)| chapters::name(level)).unwrap_or("Start");
    let mut marks = vec![(first, begins)];
    for &(frame, level) in levels[before..].iter().take_while(|&&(frame, _)| frame <= last) {
        if let Some(name) = chapters::name(level).filter(|name| marks.iter().all(|(_, had)| had != name)) {
            marks.push((frame, name));
        }
    }
    marks
}

/// The chapters of a GameCube video, until it's known how the emulators share it.
pub struct Recorded {
    marks: Vec<(u32, &'static str)>,
    /// Each recording's first frame in the run, and its clock.
    recordings: Vec<(u32, Clock)>,
    /// The run's first frame and its last that the video has.
    pub range: (u32, u32),
}

impl Recorded {
    /// `recordings`: how many frames each has, the levels it went into, and its clock. `first` and `last`: the
    /// run's frames that the video has.
    pub fn new(recordings: Vec<(u32, Vec<(u32, i32)>, Clock)>, first: u32, last: u32) -> Self {
        let (mut base, mut all, mut clocks) = (0, Vec::new(), Vec::new());
        for (frames, levels, clock) in recordings {
            all.extend(levels.into_iter().map(|(frame, level)| (base + frame, level)));
            clocks.push((base, clock));
            base += frames;
        }
        Self { marks: entered(all, first, last), recordings: clocks, range: (first, last) }
    }

    /// The frames of each recording, where each is a part of its own.
    pub fn apart(&self) -> Vec<(u32, u32)> {
        let ends = self.recordings.iter().skip(1).map(|(base, _)| base - 1).chain([self.range.1]);
        self.recordings.iter().zip(ends).map(|((base, _), end)| (*base, end)).collect()
    }

    /// Where they are in the video's parts, each from one of the run's frames to another. An emulator can load
    /// faster or slower than the console that was recorded, so a time is only good within its part.
    pub fn in_parts(&self, parts: &[(u32, u32)]) -> Vec<Mark> {
        let place = |&(frame, name): &(u32, &'static str)| {
            let part = parts.iter().position(|&(first, last)| (first..=last).contains(&frame))?;
            let (first, last) = parts[part];
            let (base, clock) = self.recordings.iter().rfind(|(base, _)| *base <= first)?;
            let took = |to: u32| f64::from(clock.between(first - base, to - base));
            Some((At::Part(part, took(frame) / took(last + 1).max(1.0)), name))
        };
        self.marks.iter().filter_map(place).collect()
    }
}

/// What to paste into the description, or None if YouTube would show no chapters for it. `starts`: when each part
/// of the video begins, and `seconds`: how long it is, both in seconds.
pub fn text(marks: &[Mark], starts: &[f64], seconds: f64) -> Option<String> {
    let mut lines: Vec<(u64, &str)> = Vec::new();
    for &(at, name) in marks {
        let at = match at {
            At::Seconds(at) => at,
            At::Part(part, along) => {
                let start = *starts.get(part)?;
                start + along * (starts.get(part + 1).copied().unwrap_or(seconds) - start)
            }
        } as u64;
        match lines.last_mut() {
            // Too short for one of its own, so the next one has its time too.
            Some(before) if at < before.0 + SHORTEST => before.1 = name,
            None => lines.push((0, name)),
            _ => lines.push((at, name)),
        }
    }
    lines.retain(|&(at, _)| at + SHORTEST <= seconds as u64);
    let line = |&(at, name): &(u64, &str)| {
        let (hours, minutes, seconds) = (at / 3600, at / 60 % 60, at % 60);
        match hours {
            0 => format!("{minutes}:{seconds:02} {name}"),
            _ => format!("{hours}:{minutes:02}:{seconds:02} {name}"),
        }
    };
    (lines.len() >= FEWEST).then(|| lines.iter().map(line).collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Record;

    fn seconds(marks: &[(f64, &'static str)]) -> Vec<Mark> {
        marks.iter().map(|&(at, name)| (At::Seconds(at), name)).collect()
    }

    #[test]
    fn a_chapter_is_marked_where_the_run_first_goes_into_it() {
        // The title screen, Negotiations, a reset, the diner, and on from there.
        let levels = vec![(0, 124), (600, 0), (900, 2), (2000, 124), (2100, 123), (2200, 0), (4000, 7), (9000, 14)];
        let all = entered(levels.clone(), 0, 8000);
        assert_eq!(all, [(0, "Start"), (600, "Negotiations"), (4000, "Invasion of Naboo")]);
        // One that begins in the middle of a chapter says so once.
        assert_eq!(entered(levels, 1000, 9500)[..2], [(1000, "Negotiations"), (4000, "Invasion of Naboo")]);
        assert_eq!(entered(Vec::new(), 5, 10), [(5, "Start")]);
    }

    #[test]
    fn the_text_is_what_youtube_takes() {
        let marks = seconds(&[(0.0, "Start"), (12.9, "A"), (754.0, "B"), (3725.5, "C")]);
        assert_eq!(text(&marks, &[0.0], 4000.0).unwrap(), "0:00 Start\n0:12 A\n12:34 B\n1:02:05 C");
        // None is shorter than ten seconds: not the start, nor the one that the video ends in.
        let marks = seconds(&[(0.0, "Start"), (9.0, "A"), (60.0, "B"), (65.0, "C"), (100.0, "D"), (195.0, "E")]);
        assert_eq!(text(&marks, &[0.0], 200.0).unwrap(), "0:00 A\n1:00 C\n1:40 D");
        // Two aren't enough.
        assert_eq!(text(&seconds(&[(0.0, "Start"), (20.0, "A")]), &[0.0], 200.0), None);
        assert_eq!(text(&[], &[0.0], 200.0), None);
    }

    #[test]
    fn a_video_in_parts_has_them_at_the_time_that_each_part_has() {
        // A load of 50 seconds before frame 1200 that the emulator takes 10 for.
        let clock = Clock::from_records(vec![
            Record { frame: 0, ms: 0, refreshes: 1 },
            Record { frame: 1200, ms: 70_000, refreshes: 1 },
        ]);
        let levels = vec![(0, 124), (1800, 0), (4200, 7)];
        let recorded = Recorded::new(vec![(6000, levels, clock)], 0, 5999);
        let marks = recorded.in_parts(&[(0, 2999), (3000, 5999)]);
        let said = text(&marks, &[0.0, 60.0], 110.0).unwrap();
        // The second part is as it was recorded: 20 seconds in, whatever came before it.
        assert!(said.ends_with("\n1:20 Invasion of Naboo"), "{said}");
    }

    #[test]
    fn recordings_of_one_run_go_on_from_each_other() {
        let first = (3600, vec![(0, 124), (900, 0)], Clock::default());
        let second = (3600, vec![(0, 124), (600, 0), (1800, 7)], Clock::default());
        let recorded = Recorded::new(vec![first, second], 0, 7199);
        assert_eq!(recorded.apart(), [(0, 3599), (3600, 7199)]);
        let marks = recorded.in_parts(&recorded.apart());
        // Going on with a chapter in the second isn't another one.
        assert_eq!(text(&marks, &[0.0, 60.0], 120.0).unwrap(), "0:00 Start\n0:15 Negotiations\n1:30 Invasion of Naboo");
    }
    /// Prints the chapters that a video of all of each real recording gets: PODRACE_REPLAYS=a.podrace:b.podrace-pc
    #[test]
    #[ignore = "needs recordings"]
    fn chapters_of_real_recordings() {
        for path in std::env::split_paths(&std::env::var_os("PODRACE_REPLAYS").unwrap()) {
            let (marks, seconds) = if path.extension().is_some_and(|e| e == crate::replays::EXTENSION) {
                let frames = crate::replays::load(&path).unwrap().frames;
                let (rooms, clock) = crate::replays::timed_rooms(&path).unwrap();
                let seconds = f64::from(clock.between(0, frames)) / 1000.0;
                let levels = rooms.iter().map(|room| (room.start_frame, room.level)).collect();
                let recorded = Recorded::new(vec![(frames, levels, clock)], 0, frames - 1);
                (recorded.in_parts(&recorded.apart()), seconds)
            } else {
                let (run, _) = crate::pc_replays::RunTimeline::open_for_video(std::slice::from_ref(&path)).unwrap();
                (run.video_chapters(None), f64::from(run.length_ms) / 1000.0)
            };
            println!("{} ({seconds:.1} s)\n{}\n", path.display(), text(&marks, &[0.0], seconds).unwrap_or("none".into()));
        }
    }
}
