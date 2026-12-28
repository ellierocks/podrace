//! When each frame of a recording began. A frame is a step of the game, which takes none for its movies
//! and parts of a reset: a reset is 5 seconds longer than its frames, and the opening movie 64.
use crate::replays::frames_ms;
use serde::{Deserialize, Serialize};

/// Frames and when they began, in milliseconds since the recording did. The time between two goes evenly.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clock(Vec<(u32, u32)>);

/// kMarkerClock (PodraceReplay.h): from this frame on, which began at `ms`, frames take this many
/// refreshes each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Record {
    pub frame: u32,
    pub ms: u32,
    pub refreshes: u8,
}

impl Record {
    fn at(&self, frame: u32) -> u32 {
        self.ms.saturating_add(frames_ms((frame - self.frame).saturating_mul(self.refreshes.into()), true))
    }
}

impl Clock {
    /// From an emulator recording. The records can come in any order, and more than once.
    pub fn from_records(mut records: Vec<Record>) -> Self {
        records.sort_unstable();
        let mut clock = Clock::default();
        let mut before = None::<Record>;
        for record in records {
            // A load is between the frame before it and this one.
            if let Some(last) = before.filter(|b| record.frame > b.frame + 1) {
                clock.push(record.frame - 1, last.at(record.frame - 1).min(record.ms));
            }
            clock.push(record.frame, record.ms);
            before = Some(record);
        }
        if let Some(last) = before.filter(|last| last.refreshes > 1) {
            clock.push(last.frame + 1, last.at(last.frame + 1));
        }
        clock
    }

    /// Adds a frame after the others. One that isn't after them, or goes back in time, is left out.
    pub fn push(&mut self, frame: u32, ms: u32) {
        if self.0.last().is_none_or(|&(f, m)| frame > f && ms >= m) {
            self.0.push((frame, ms));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// When a frame began, or None if the recording doesn't say.
    pub fn ms(&self, frame: u32) -> Option<u32> {
        let after = self.0.partition_point(|(f, _)| *f <= frame);
        let Some(&(from, start)) = self.0[..after].last() else {
            // Before the first that is known.
            return self.0.first().map(|&(f, ms)| ms.saturating_sub(frames_ms(f - frame, true)));
        };
        let Some(&(to, end)) = self.0.get(after) else {
            return Some(start.saturating_add(frames_ms(frame - from, true)));
        };
        Some(start + (u64::from(end - start) * u64::from(frame - from) / u64::from(to - from)) as u32)
    }

    /// How long these frames took, by the clock or else by their number.
    pub fn between(&self, from: u32, to: u32) -> u32 {
        match (self.ms(from), self.ms(to)) {
            (Some(from), Some(to)) => to.saturating_sub(from),
            _ => frames_ms(to.saturating_sub(from), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_time_that_frames_leave_out() {
        let records = |list: &[(u32, u32, u8)]| {
            list.iter().map(|&(frame, ms, refreshes)| Record { frame, ms, refreshes }).collect()
        };
        // Ten seconds, a load of six, and then steps of two refreshes. A check says some of it twice.
        let clock = Clock::from_records(records(&[(601, 16_010, 2), (0, 0, 1), (601, 16_010, 2), (661, 18_012, 1)]));
        assert_eq!(clock.ms(0), Some(0));
        assert_eq!(clock.ms(600), Some(10_010));
        assert_eq!(clock.ms(601), Some(16_010));
        assert_eq!(clock.ms(631), Some(17_010));
        assert_eq!(clock.ms(721), Some(19_013));
        assert_eq!(clock.between(0, 721), 19_013);
        // Steps of two refreshes up to a load.
        let clock = Clock::from_records(records(&[(0, 0, 2), (60, 9_000, 1)]));
        assert_eq!((clock.ms(59), clock.ms(60)), (Some(1968), Some(9_000)));

        assert_eq!(Clock::default().ms(5), None);
        assert_eq!(Clock::default().between(60, 120), 1001);
        // Damaged records don't make time go back.
        let clock = Clock::from_records(records(&[(0, 0, 1), (60, 5_000, 1), (120, 100, 1)]));
        assert!(clock.ms(120) >= clock.ms(60));
    }
}
