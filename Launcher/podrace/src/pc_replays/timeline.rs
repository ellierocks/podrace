// SPDX-License-Identifier: GPL-2.0-or-later
//! Playing a run's recordings one after the other, on one timeline.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::replays::RoomSplit;
use crate::replays;
use super::{open_contents, playback_data, PcPlaybackData};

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
}

impl RunTimeline {
    /// Reads each part once for both the shared timeline and the data needed to launch it.
    pub fn open(paths: &[PathBuf]) -> Result<(Self, Vec<PcPlaybackData>), String> {
        Self::open_with(paths, None)
    }

    /// The same for a video, which has the time the game was closed in it. Between two games of one sitting
    /// (Ctrl+Shift+R) that is all of it. A run that was saved and carried on later has `MOST_CLOSED_MS` of it,
    /// as it has when it's watched (Launcher/pc/replay.c).
    pub fn open_for_video(paths: &[PathBuf]) -> Result<(Self, Vec<PcPlaybackData>), String> {
        Self::open_with(paths, Some(MOST_CLOSED_MS))
    }

    fn open_with(paths: &[PathBuf], most_closed: Option<u32>) -> Result<(Self, Vec<PcPlaybackData>), String> {
        let mut run = Self::default();
        let mut recordings = Vec::with_capacity(paths.len());
        let (mut began, mut length) = (None, 0);
        // The sitting of the part before, and how much time between parts was left out so far.
        let (mut sitting, mut cut) = (0, 0u64);
        for (part, path) in paths.iter().enumerate() {
            let mut found = open_contents(path).map_err(|e| e.to_string())?;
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

    /// Writes what the game reads (Launcher/pc/replay.c). `parts`: each recording, and the file its moments are
    /// kept in, both as the game has to name them.
    pub fn write(&self, file: &Path, parts: &[(String, String)]) -> io::Result<()> {
        let mut out = String::new();
        for (i, (recording, moments)) in parts.iter().enumerate() {
            if [recording, moments].iter().any(|name| name.contains(['\t', '\n', '\r'])) {
                return Err(io::Error::other("the game can't open a file with that name"));
            }
            let base = self.starts[i];
            let end = self.starts.get(i + 1).unwrap_or(&self.total);
            out.push_str(&format!("part {base} {}\t{recording}\t{moments}\n", end - base));
        }
        fs::write(file, [out.as_bytes(), &self.marks].concat())
    }

    pub fn locate(&self, frame: u32) -> Option<(usize, u32)> {
        if frame == 0 || frame > self.total {
            return None;
        }
        let index = self.starts.partition_point(|&base| base < frame).checked_sub(1)?;
        Some((index, frame - self.starts[index]))
    }
}
