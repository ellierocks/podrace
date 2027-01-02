// SPDX-License-Identifier: GPL-2.0-or-later
//! Playing a run's recordings one after the other, on one timeline.

use std::io;

use crate::memory_file::MemoryFile;
use crate::replays::RoomSplit;
use crate::{replays, video_chapters};
use super::format::{contents_of, Source};
use super::{playback_data, PcPlaybackData};

/// The most of the time between two sittings that a video of a run shows.
const MOST_CLOSED_MS: u32 = 15_000;

/// When in a run a recording of it began, by when the first of them and this one did, after `length` so far. The time
/// between them counts, if both say when they began.
pub(super) fn goes_on_at(first: Option<u64>, this: Option<u64>, length: u32) -> u32 {
    let since = first.zip(this).and_then(|(first, this)| u32::try_from(this.checked_sub(first)?).ok());
    since.filter(|&ms| ms >= length).unwrap_or(length)
}

/// A run to watch: its recordings one after the other, on one timeline. It counts every input, including title
/// screens before New Game, while the times of a run have another origin.
#[derive(Debug, Default)]
pub struct RunTimeline {
    pub starts: Vec<u32>,
    pub total: u32,
    /// The game was restarted before it had shown more than its logos in these.
    pub empty: Vec<bool>,
    /// How long it took from the first recording's start to the last one's end, in milliseconds.
    pub length_ms: u32,
    marks: Vec<u8>,
    // The same sparse clock sent to replay_time in replay-run.h, only needed for video cuts.
    video_ticks: Vec<(u32, u32)>,
    /// When it went into each level, for a video's chapters.
    levels: Vec<(u32, i32)>,
}

impl RunTimeline {
    /// Reads each part once for both the shared timeline and the data needed to launch it.
    pub fn open(paths: &[impl Source]) -> Result<(Self, Vec<PcPlaybackData>), String> {
        Self::open_with(paths, None)
    }

    /// The same for a video, which has the time the game was closed in it. Between two games of one sitting
    /// (Ctrl+Shift+R) that is all of it. A run that was saved and carried on later has `MOST_CLOSED_MS` of it,
    /// as it has when it's watched (Launcher/pc/replay.c).
    pub fn open_for_video(paths: &[impl Source]) -> Result<(Self, Vec<PcPlaybackData>), String> {
        Self::open_with(paths, Some(MOST_CLOSED_MS))
    }

    fn open_with(paths: &[impl Source], most_closed: Option<u32>) -> Result<(Self, Vec<PcPlaybackData>), String> {
        let mut run = Self::default();
        let mut recordings = Vec::with_capacity(paths.len());
        let (mut began, mut length) = (None, 0);
        // The sitting of the part before, and how much time between parts was left out so far.
        let (mut sitting, mut cut) = (0, 0u64);
        for (part, path) in paths.iter().enumerate() {
            let mut found = path.reader().and_then(contents_of).map_err(|e| e.to_string())?;
            let (session, started) = found.meta.as_ref().map_or((0, 0), |meta| (meta.session, meta.started));
            recordings.push(playback_data(&mut found).map_err(|e| e.to_string())?);
            let base = run.total;
            if part == 0 {
                began = found.began;
            }
            let mut at = goes_on_at(began, found.began.map(|at| at.saturating_sub(cut)), length);
            let latest = most_closed.filter(|_| part > 0 && (session == 0 || session != sitting));
            if let Some(latest) = latest.map(|most| length.saturating_add(most)).filter(|&latest| at > latest) {
                cut += u64::from(at - latest);
                at = latest;
            }
            sitting = if session != 0 { session } else { started };
            // Never rely on the lengths that an archive gives.
            run.total = base.checked_add(found.frames).filter(|&n| n <= i32::MAX as u32).ok_or("The run is too long.")?;
            run.starts.push(base);
            let shown = |m: &replays::Marker| m.kind == replays::MarkerKind::Level && m.frame + 2 <= found.frames;
            run.empty.push(found.frames < 1000 && !found.markers.iter().any(shown));
            let mut add = |line: String| run.marks.extend(line.bytes().chain([b'\n']));
            // Where its frames stop following each other at 60 a second, such as over a load.
            let mut told = None;
            let clock_frames = if found.clock.frames.is_empty() && u64::from(found.frames) * 1000 / 60 <= u64::from(u32::MAX) {
                1
            } else {
                found.frames
            };
            for (frame, ms) in (1..).zip(found.clock.times(clock_frames)) {
                let ms = at.saturating_add(ms);
                let next = told.map(|(from, start)| replays::frames_ms(frame - from, false).saturating_add(start));
                if next.is_none_or(|next| next.abs_diff(ms) > 8) {
                    add(format!("clock {} {ms}", base + frame));
                    if most_closed.is_some() {
                        run.video_ticks.push((base + frame, ms));
                    }
                    told = Some((frame, ms));
                }
            }
            length = at.saturating_add(found.clock.ms(found.frames));
            run.length_ms = length;
            if let Some((start, end)) = found.movie.filter(|&(start, _)| (1..=found.frames).contains(&start)) {
                // The game was closed during it if it has no end.
                let end = end.unwrap_or(found.frames + 1).clamp(start, found.frames + 1);
                add(format!("movie {} {}", base + start, base + end));
            }
            if paths.len() > 1 {
                add(format!("{} 5 -1", base + 1));
            }
            if most_closed.is_some() {
                run.levels.extend(found.rooms.iter().map(|room| (base + room.start_frame, room.level)));
            }
            for marker in found.markers.iter().filter(|m| (1..=found.frames).contains(&m.frame)) {
                let kind = match marker.kind {
                    replays::MarkerKind::Level => 1,
                    replays::MarkerKind::Load => 2,
                    replays::MarkerKind::Pause => 3,
                    replays::MarkerKind::Desync => 4,
                };
                add(format!("{} {kind} {}", base + marker.frame, marker.level));
            }
            for room in found.rooms.iter().filter(|_| !found.derived) {
                let RoomSplit { start_frame: start, end_frame: end, level, kind, flags, ref name, .. } = room.clone().later(base);
                let name: String = name.chars().filter(|c| !c.is_control()).collect();
                add(format!("room {start} {end} {level} {} {flags} {name}", kind as u8));
            }
        }
        Ok((run, recordings))
    }

    /// Match replay_time, including its rounding and the cap at the next clock entry.
    pub fn video_ms(&self, frame: u32) -> u32 {
        let next = self.video_ticks.partition_point(|&(at, _)| at <= frame);
        let (at, ms) = self.video_ticks[..next].last().copied().unwrap_or_default();
        let time = ms.saturating_add(replays::frames_ms(frame - at, false));
        self.video_ticks.get(next).map_or(time, |&(_, limit)| time.min(limit))
    }

    /// The chapters of a video with these frames, or with all of them.
    pub fn video_chapters(&self, range: Option<(u32, u32)>) -> Vec<video_chapters::Mark> {
        let (first, last) = range.unwrap_or((0, self.total));
        let begins = range.map_or(0, |_| self.video_ms(first));
        let seconds = |frame| f64::from(self.video_ms(frame).saturating_sub(begins)) / 1000.0;
        let marks = video_chapters::entered(self.levels.clone(), first, last);
        marks.into_iter().map(|(frame, name)| (video_chapters::At::Seconds(seconds(frame)), name)).collect()
    }

    /// First game step at or after the cut. A load or a closed game may span many video frames
    /// without a single game step. Never cut into the previous recording to fill that gap.
    fn video_frame(&self, ms: u32, mut lo: u32, mut hi: u32) -> u32 {
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.video_ms(mid) < ms {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    pub fn clip(&self, clip: Clip) -> Result<Option<(u32, u32)>, String> {
        let (first, last, from, to) = match clip {
            Clip::Frames(range) => return Ok(range),
            Clip::Times { bounds: (first, last), from, to } => {
                let origin = self.video_ms(first);
                (first, last, origin.saturating_add(from), origin.saturating_add(to))
            }
            Clip::Chapter { bounds: (first, last), entered, end } => (
                first, last, self.video_ms(entered).saturating_sub(2000), self.video_ms(end).saturating_add(3000),
            ),
        };
        let limit = last.min(self.total) + 1;
        let start = self.video_frame(from, first, limit);
        let end = self.video_frame(to, start, limit);
        if start >= end {
            return Err("There are no game frames between those times. Choose a longer stretch of the run.".into());
        }
        Ok(Some((start, end - 1)))
    }

    /// What the game reads (Launcher/pc/replay-run.h). `parts`: each recording, and the place its moments are
    /// kept in, both as the game has to name them. `view`: the first frame and the last that it shows, if not all.
    /// `unfit`: the run's frames whose states aren't what the game had there.
    pub fn for_game(&self, parts: &[(String, String)], unfit: &[u32], view: Option<(u32, u32)>) -> io::Result<MemoryFile> {
        let mut out = String::new();
        for (i, (recording, moments)) in parts.iter().enumerate() {
            if [recording, moments].iter().any(|name| name.contains(['\t', '\n', '\r'])) {
                return Err(io::Error::other("the game can't open a file with that name"));
            }
            let base = self.starts[i];
            let end = self.starts.get(i + 1).unwrap_or(&self.total);
            out.push_str(&format!("part {base} {}\t{recording}\t{moments}\n", end - base));
        }
        unfit.iter().for_each(|frame| out.push_str(&format!("unfit {frame}\n")));
        if let Some((first, last)) = view {
            out.push_str(&format!("view {first} {last}\n"));
        }
        MemoryFile::with(&[out.as_bytes(), &self.marks].concat())
    }

    pub fn locate(&self, frame: u32) -> Option<(usize, u32)> {
        if frame == 0 || frame > self.total {
            return None;
        }
        let index = self.starts.partition_point(|&base| base < frame).checked_sub(1)?;
        Some((index, frame - self.starts[index]))
    }
}


/// Times in milliseconds from the selected attempt. Frame bounds are inclusive and one-based.
#[derive(Clone, Copy, Debug)]
pub enum Clip {
    Frames(Option<(u32, u32)>),
    Times { bounds: (u32, u32), from: u32, to: u32 },
    Chapter { bounds: (u32, u32), entered: u32, end: u32 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_cuts_follow_loads_and_restarts_and_stay_in_the_attempt() {
        let run = RunTimeline {
            total: 600,
            video_ticks: vec![(1, 800), (61, 5800), (301, 20000)],
            ..Default::default()
        };
        let times = |bounds, from, to| run.clip(Clip::Times { bounds, from, to });
        assert_eq!(times((1, 600), 5000, 6000).unwrap(), Some((61, 120)));
        assert_eq!(times((301, 400), 1000, 5000).unwrap(), Some((361, 400)));
        assert!(times((1, 600), 2000, 3000).is_err());
        assert!(times((1, 600), 30000, 31000).is_err());
        let chapter = Clip::Chapter { bounds: (301, 600), entered: 361, end: 401 };
        assert_eq!(run.clip(chapter).unwrap(), Some((301, 580)));
    }

    #[test]
    fn a_videos_chapters_count_loads_and_start_where_it_does() {
        let run = RunTimeline {
            total: 3600,
            // Frame 601 comes after a wait of 30 seconds.
            video_ticks: vec![(1, 0), (601, 40_000)],
            levels: vec![(1, 124), (301, 0), (601, 7), (1801, 14), (2401, 23)],
            ..Default::default()
        };
        let said = |range, seconds| video_chapters::text(&run.video_chapters(range), &[0.0], seconds);
        let all = "0:00 Negotiations\n0:40 Invasion of Naboo\n1:00 Escape from Naboo\n1:10 Mos Espa Podrace";
        assert_eq!(said(None, 90.0).unwrap(), all);
        let part = "0:00 Invasion of Naboo\n0:20 Escape from Naboo\n0:30 Mos Espa Podrace";
        assert_eq!(said(Some((601, 3600)), 50.0).unwrap(), part);
    }
}
