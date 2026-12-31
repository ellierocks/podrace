// SPDX-License-Identifier: GPL-2.0-or-later
//! Calibrates a controller's stick for the PC game: where it rests, and how far it goes each way. The game
//! (Launcher/pc/devices.c) then has it rest in the middle and reach as far as a stick without wear, no further.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Right and up are positive, and ±32767 is as far as a controller can say.
pub type Place = [i16; 2];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub rest: Place,
    /// The furthest it goes to the right, then on every 45° counterclockwise.
    pub ways: [Place; 8],
}

const FULL: f32 = 32767.0;

fn unit(place: Place) -> [f32; 2] {
    place.map(|v| f32::from(v) / FULL)
}

/// How far `place` is from `rest`, and its angle in degrees.
fn polar(rest: [f32; 2], place: [f32; 2]) -> (f32, f32) {
    let (x, y) = (place[0] - rest[0], place[1] - rest[1]);
    (x.hypot(y), y.atan2(x).to_degrees())
}

/// From -180 to 180.
fn turn(degrees: f32) -> f32 {
    degrees - (degrees / 360.0).round() * 360.0
}

impl Shape {
    /// For PODRACE_PC_STICKS. The game takes each way as the edge of a circle, but many controllers and tools go to
    /// 100% of both axes in a corner. The edge there is where the circle is: with the corner itself, one that's
    /// only nearly as far would walk.
    pub fn encode(&self, device: u8) -> String {
        let ways = self.ways.map(|way| {
            let from = [0, 1].map(|i| f32::from(way[i]) - f32::from(self.rest[i]));
            let past = (from[0].hypot(from[1]) / FULL).max(1.0);
            [0, 1].map(|i| (f32::from(self.rest[i]) + from[i] / past).round() as i16)
        });
        let numbers = std::iter::once(&self.rest).chain(&ways).flatten();
        format!("{device}:{}", numbers.map(i16::to_string).collect::<Vec<_>>().join(","))
    }
}

/// How long the stick has to stay where it rests.
const STILL: Duration = Duration::from_millis(500);
const TURNS: f32 = 2.0;

/// A calibration under way.
#[derive(Debug)]
pub struct Rolling {
    pub device: u8,
    /// A GameCube stick, whose edge has a notch each way.
    notches: bool,
    recent: VecDeque<(Instant, [f32; 2])>,
    pub rest: Option<Place>,
    ways: [Option<(f32, Place)>; 8],
    last: Option<f32>,
    turned: f32,
}

#[derive(Debug, PartialEq)]
pub enum Step {
    /// Let go of it.
    Rest,
    /// Roll it around, this much of it done.
    Roll(f32),
    Done(Shape),
    /// It never got far enough to be the edge.
    Short,
}

impl Rolling {
    pub fn new(device: u8, notches: bool) -> Self {
        Self { device, notches, recent: VecDeque::new(), rest: None, ways: [None; 8], last: None, turned: 0.0 }
    }

    /// Where it went, oldest first. Without a move it's still where it was, so say that place again.
    pub fn feed(&mut self, place: Place, now: Instant) {
        match self.rest {
            None => self.settle(unit(place), now),
            Some(rest) => self.roll(unit(rest), place),
        }
    }

    fn settle(&mut self, place: [f32; 2], now: Instant) {
        self.recent.push_back((now, place));
        while self.recent.get(1).is_some_and(|(at, _)| now.duration_since(*at) >= STILL) {
            self.recent.pop_front();
        }
        if now.duration_since(self.recent[0].0) < STILL {
            return;
        }
        let middle: [f32; 2] = std::array::from_fn(|i| {
            self.recent.iter().map(|(_, p)| p[i]).sum::<f32>() / self.recent.len() as f32
        });
        let still = self.recent.iter().all(|(_, p)| polar(middle, *p).0 < 0.04);
        if still && polar([0.0; 2], middle).0 < 0.3 {
            self.rest = Some(middle.map(|v| (v * FULL).round() as i16));
        }
    }

    fn roll(&mut self, rest: [f32; 2], place: Place) {
        let (far, angle) = polar(rest, unit(place));
        if far < 0.35 {
            self.last = None;
            return;
        }
        for (i, way) in self.ways.iter_mut().enumerate() {
            let off = turn(angle - i as f32 * 45.0);
            // A notch is the point that is furthest that way, wherever it really is. A round edge has no such
            // point, so there only how far it goes counts.
            let (near, reach) = if self.notches {
                (off.abs() < 20.0, far * off.to_radians().cos())
            } else {
                (off.abs() < 10.0, far)
            };
            if near && way.is_none_or(|(best, _)| reach > best) {
                *way = Some((reach, place));
            }
        }
        if let Some(last) = self.last {
            self.turned += turn(angle - last);
        }
        self.last = Some(angle);
    }

    /// The furthest it went each way so far.
    pub fn ways(&self) -> [Option<Place>; 8] {
        let rest = self.rest.unwrap_or_default();
        std::array::from_fn(|i| {
            let (reach, place) = self.ways[i]?;
            if self.notches {
                return Some(place);
            }
            let (y, x) = (i as f32 * 45.0).to_radians().sin_cos();
            let from = unit(rest);
            Some([from[0] + x * reach, from[1] + y * reach].map(|v| (v * FULL).clamp(-FULL, FULL).round() as i16))
        })
    }

    pub fn step(&self) -> Step {
        let Some(rest) = self.rest else { return Step::Rest };
        let done = self.turned.abs() / 360.0 / TURNS;
        let ways = self.ways();
        if done < 1.0 || ways.iter().any(Option::is_none) {
            return Step::Roll(done.min(0.99));
        }
        let ways = ways.map(Option::unwrap);
        let reach = ways.map(|way| polar(unit(rest), unit(way)).0);
        // A GameCube adapter's sticks go about 0.7 of what its numbers could say.
        let most = reach.iter().copied().fold(0.0, f32::max);
        let least = reach.iter().copied().fold(f32::MAX, f32::min);
        if most < if self.notches { 0.5 } else { 0.7 } || least < most * 0.6 {
            return Step::Short;
        }
        Step::Done(Shape { rest, ways })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Place {
        [x, y].map(|v| (v * FULL) as i16)
    }

    /// Rests at `rest`, then goes around twice, as far as `edge` says for each angle.
    fn rolled(notches: bool, rest: [f32; 2], edge: impl Fn(f32) -> f32) -> Rolling {
        let mut rolling = Rolling::new(5, notches);
        let began = Instant::now();
        // Held to one side first, which isn't resting.
        for (from, place) in [(0, at(0.6, 0.0)), (2000, at(rest[0], rest[1]))] {
            assert_eq!(rolling.step(), Step::Rest);
            for ms in (0..700).step_by(16) {
                rolling.feed(place, began + Duration::from_millis(from + ms));
            }
        }
        for degrees in 0..=725 {
            let (y, x) = (degrees as f32).to_radians().sin_cos();
            let far = edge(degrees as f32);
            rolling.feed(at(rest[0] + x * far, rest[1] + y * far), began);
        }
        rolling
    }

    #[test]
    fn notches_are_found_where_they_are() {
        // An octagon, turned by 4 degrees.
        let edge = |degrees: f32| {
            let off = (degrees - 4.0).rem_euclid(45.0) - 22.5;
            0.7 * 22.5f32.to_radians().cos() / off.to_radians().cos()
        };
        let Step::Done(shape) = rolled(true, [0.05, -0.04], edge).step() else { panic!() };
        for (i, way) in shape.ways.into_iter().enumerate() {
            let (far, angle) = polar(unit(shape.rest), unit(way));
            assert!((far - 0.7).abs() < 0.01, "{i}: {far}");
            assert!(turn(angle - 4.0 - i as f32 * 45.0).abs() < 1.5, "{i}: {angle}");
        }
    }

    #[test]
    fn a_round_stick_keeps_its_angles() {
        // Worn to the left.
        let edge = |degrees: f32| 0.9 + 0.1 * degrees.to_radians().cos();
        let Step::Done(shape) = rolled(false, [0.02, 0.0], edge).step() else { panic!() };
        for (i, way) in shape.ways.into_iter().enumerate() {
            let (far, angle) = polar(unit(shape.rest), unit(way));
            assert!((far - edge(i as f32 * 45.0)).abs() < 0.02, "{i}: {far}");
            assert!(turn(angle - i as f32 * 45.0).abs() < 0.1, "{i}: {angle}");
        }
    }

    #[test]
    fn half_way_is_not_the_edge() {
        assert_eq!(rolled(false, [0.0; 2], |_| 0.6).step(), Step::Short);
        assert_eq!(rolled(true, [0.0; 2], |_| 0.4).step(), Step::Short);
        assert!(matches!(rolled(true, [0.0; 2], |_| 0.3).step(), Step::Roll(_)));
    }

    #[test]
    fn the_game_gets_the_device_then_eighteen_numbers() {
        let shape = Shape { rest: [1, -2], ways: std::array::from_fn(|i| [i as i16, 9]) };
        assert_eq!(shape.encode(6), "6:1,-2,0,9,1,9,2,9,3,9,4,9,5,9,6,9,7,9");
        // Corners at 100% of both axes, as from gc2sdl's --stick-range 64. The game's own test (test_calibration in
        // Launcher/pc/input-test.c) plays with these numbers.
        let (far, low) = (32767, -512);
        let square = [[far, low], [far, far], [low, far], [-far, far], [-far, low], [-far, -far], [low, -far], [far, -far]];
        let shape = Shape { rest: [low, low], ways: square };
        assert_eq!(
            shape.encode(1),
            "1:-512,-512,32255,-512,22658,22658,-512,32255,-23317,23017,-32767,-512,-23682,-23682,-512,-32767,23017,-23317"
        );
    }
}
