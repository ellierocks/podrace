// SPDX-License-Identifier: GPL-2.0-or-later
//! Calibrates a controller's stick: where it rests, and how far it goes each way. The PC game
//! (Launcher/pc/devices.c) and the emulator (InputCommon/StickShape.cpp for the GameCube adapter, and Dolphin's own
//! calibration for gamepads) then have it rest in the middle and reach as far as a stick without wear, no further.
//! It also finds the smallest dead zone that hides where the stick comes to rest.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Right and up are positive, and ±32767 is as far as a controller can say.
pub type Place = [i16; 2];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Saved", into = "Saved")]
pub struct Shape {
    pub rest: Place,
    /// The furthest it goes to the right, then on every 45° counterclockwise.
    pub ways: [Place; 8],
}

/// A `Shape` in the settings file.
#[derive(Serialize, Deserialize)]
struct Saved {
    rest: Place,
    ways: [Place; 8],
    /// Its notches are where the stick stays when it's held in them. 1.1.10 and older didn't say.
    #[serde(default)]
    held: bool,
}

impl From<Shape> for Saved {
    fn from(Shape { rest, ways }: Shape) -> Self {
        Self { rest, ways, held: true }
    }
}

impl From<Saved> for Shape {
    /// Before 1.1.7 a notch was the furthest point around there, so a stick held straight came out at an angle. How
    /// far it goes is still right, so only the angles are left out. Those were whole steps of the adapter, which
    /// the middle of a hold hardly ever is all eight times.
    fn from(Saved { rest, ways, held }: Saved) -> Self {
        let whole = |v: i16| {
            let steps = (f32::from(v) / 256.0).round();
            // As the PC game's reader says a step, then as the emulator does.
            [FULL / 128.0, 256.0].into_iter().any(|step| (steps * step).round() == f32::from(v))
        };
        let rolled = !held && ways.iter().flatten().all(|&v| whole(v));
        Self { rest, ways: if rolled { around(unit(rest), unit(rest), ways) } else { ways } }
    }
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

fn cross(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

impl Shape {
    /// For PODRACE_PC_STICKS. The game takes each way as the edge of a circle, but many controllers and tools go to
    /// 100% of both axes in a corner. The edge there is where the circle is: with the corner itself, one that's
    /// only nearly as far would walk.
    pub fn encode(&self, device: u8) -> String {
        let ways = self.edge().map(|from| [0, 1].map(|i| (f32::from(self.rest[i]) + from[i]).round() as i16));
        let numbers = std::iter::once(&self.rest).chain(&ways).flatten();
        format!("{device}:{}", numbers.map(i16::to_string).collect::<Vec<_>>().join(","))
    }

    /// How far each way goes from where it rests, and no further than a circle.
    fn edge(&self) -> [[f32; 2]; 8] {
        self.ways.map(|way| {
            let from = [0, 1].map(|i| f32::from(way[i]) - f32::from(self.rest[i]));
            let past = (from[0].hypot(from[1]) / FULL).max(1.0);
            from.map(|v| v / past)
        })
    }

    /// Whether the game and the emulator take it. They leave out every calibration if one is wrong
    /// (stick_shape_valid in Launcher/pc/devices.c and IsValid in StickShape.cpp).
    fn valid(&self) -> bool {
        let edge = self.edge();
        (0..8).all(|i| {
            let (a, b) = (edge[i], edge[(i + 1) % 8]);
            let long = [a, b].map(|v| v[0].hypot(v[1]));
            // A little more than they ask for, as the numbers are rounded.
            long[0] > 0.255 * FULL && cross(a, b) > 0.255 * long[0] * long[1] && a[0] * b[0] + a[1] * b[1] > 0.0
        })
    }

    /// The edge that Dolphin has of a gamepad it's calibrated for: as far as the real one each way, but on exactly
    /// every 45°, wherever it was measured.
    fn dolphin_edge(&self) -> [[f32; 2]; 8] {
        let gate = self.gate();
        std::array::from_fn(|i| {
            let (y, x) = (i as f32 * 45.0).to_radians().sin_cos();
            [x, y].map(|v| v * gate[i] * FULL)
        })
    }

    /// How far a stick at `place` is tilted, where 1 is full tilt, if it reaches as far as `edge`. This is what
    /// stick_calibrate (Launcher/pc/devices.c), StickShape.cpp and Dolphin's Reshape make of it.
    fn tilt(&self, edge: [[f32; 2]; 8], place: [f32; 2]) -> f32 {
        let at = [0, 1].map(|i| place[i] * FULL - f32::from(self.rest[i]));
        for i in 0..8 {
            let (a, b) = (edge[i], edge[(i + 1) % 8]);
            // As so much of the one way and so much of the next.
            let whole = cross(a, b);
            let (one, two) = (cross(at, b) / whole, cross(a, at) / whole);
            if one >= 0.0 && two >= 0.0 {
                // Dolphin takes both together, the others a little less between two ways.
                return one + two;
            }
        }
        f32::INFINITY
    }

    /// How far it goes each way, where 1 is a whole axis.
    pub fn reach(&self) -> [f32; 8] {
        self.ways.map(|way| polar(unit(self.rest), unit(way)).0)
    }

    /// For Dolphin's calibration: how far each way counts as the edge, in the numbers it uses for a gamepad that
    /// isn't calibrated. There a round stick's edge is past the GameCube's, and one without wear keeps that.
    pub fn gate(&self) -> [f32; 8] {
        let reach = self.reach().map(|r| r.min(1.0));
        // A GameCube controller's stick only goes that far to begin with.
        let round = reach.iter().any(|&r| r > 0.87);
        reach.map(|r| if round { r * GATE } else { r })
    }

    /// Where it rests, in percent of an axis.
    pub fn center(&self) -> [f32; 2] {
        unit(self.rest).map(|v| v * 100.0)
    }
}

/// How far a GameCube controller's stick goes, of what its numbers could say (MAIN_STICK_GATE_RADIUS in Dolphin).
pub const GATE: f32 = 0.7937125;

/// The largest dead zone a player can choose, in percent of full tilt.
pub const MOST_DEAD: u8 = 60;

/// A dead zone that hides where a stick comes to rest, `off` being how far from the middle that is at the most, of
/// full tilt. It leaves room for more wear, and is never below the `usual` one. None if the largest can't hide it.
fn safe_dead_zone(off: f32, usual: u8) -> Option<u8> {
    let most = f32::from(MOST_DEAD);
    (off * 100.0 <= most - 2.0).then(|| ((off * 1.25 + 0.04) * 100.0).ceil().clamp(f32::from(usual), most) as u8)
}

/// For PODRACE_PC_DEAD_ZONES and PODRACE_GC_DEAD_ZONES: a device or port, then percent.
pub fn encode_dead_zones(zones: &std::collections::BTreeMap<u8, u8>) -> String {
    zones.iter().map(|(n, percent)| format!("{n}:{percent}")).collect::<Vec<_>>().join(",")
}

/// How long the stick has to stay where it rests.
const STILL: Duration = Duration::from_millis(500);
/// The same each time it's let go after that.
const STILL_AGAIN: Duration = Duration::from_millis(250);
/// Longer than this to come to rest, and it may never do so.
const LONG: Duration = Duration::from_secs(5);
/// Further than this isn't at rest.
const PUSHED: f32 = 0.35;
const TURNS: f32 = 2.0;
/// How often it has to come back. A worn one rests somewhere else each time.
pub const RETURNS: usize = 5;
/// The notches in the order they're asked for, as indexes of `Shape::ways`: up, right, down, left, then the corners.
const NOTCHES: [usize; 8] = [2, 0, 6, 4, 1, 7, 5, 3];

/// A round edge that was measured from where the stick rested `first`, seen from `middle`. It has no notches to say
/// where a way is, so straight up has to be straight above the middle, or a worn stick would lean.
fn around(middle: [f32; 2], first: [f32; 2], ways: [Place; 8]) -> [Place; 8] {
    std::array::from_fn(|i| {
        let (y, x) = (i as f32 * 45.0).to_radians().sin_cos();
        let far = polar(first, unit(ways[i])).0 + (first[0] - middle[0]) * x + (first[1] - middle[1]) * y;
        [middle[0] + x * far, middle[1] + y * far].map(|v| (v * FULL).clamp(-FULL, FULL).round() as i16)
    })
}

/// A calibration under way.
#[derive(Debug)]
pub struct Rolling {
    pub device: u8,
    /// The gamepad's name, where that isn't in `device`.
    pub gamepad: Option<String>,
    /// A GameCube stick, whose edge has a notch each way.
    notches: bool,
    recent: VecDeque<(Instant, [f32; 2])>,
    pub rest: Option<Place>,
    ways: [Option<(f32, Place)>; 8],
    last: Option<f32>,
    turned: f32,
    /// It went around, and these ways were found.
    edge: Option<[Place; 8]>,
    /// The middle of where it came to rest each time, and how far it got from there while it did.
    spots: Vec<([f32; 2], f32)>,
    /// It was pushed since it last came to rest.
    away: bool,
    /// Where it stays in the notch that is asked for, since it last came to rest.
    held: Option<Place>,
    /// When it began to come to rest, until it has.
    settling: Option<Instant>,
    /// That takes too long.
    pub restless: bool,
}

/// What a calibration found.
#[derive(Debug, PartialEq)]
pub struct Found {
    pub shape: Shape,
    /// Where it came to rest each time, and how far it got from there while it did.
    spots: Vec<([f32; 2], f32)>,
}

impl Found {
    /// The furthest tilt it came to rest at, once it's calibrated. 1 is full tilt.
    fn off(&self, edge: [[f32; 2]; 8]) -> f32 {
        let least = edge.map(|v| v[0].hypot(v[1]) / FULL).into_iter().fold(1.0, f32::min);
        self.spots.iter().map(|(spot, off)| self.shape.tilt(edge, *spot) + off / least).fold(0.0, f32::max)
    }

    /// The smallest dead zone that is safe with this calibration, or None if the stick is too worn for any.
    pub fn dead_zone(&self, usual: u8) -> Option<u8> {
        self.shape.valid().then(|| safe_dead_zone(self.off(self.shape.edge()), usual))?
    }

    /// The same for a gamepad that Dolphin calibrates.
    pub fn dolphin_dead_zone(&self, usual: u8) -> Option<u8> {
        self.shape.valid().then(|| safe_dead_zone(self.off(self.shape.dolphin_edge()), usual))?
    }
}

#[derive(Debug, PartialEq)]
pub enum Step {
    /// Let go of it.
    Rest,
    /// Roll it around, this much of it done.
    Roll(f32),
    /// Push it and let go of it, this many times done.
    Return(usize),
    /// Hold it in this one of `Shape::ways`, this many done. Once `held`, let go of it.
    Notch { way: usize, held: bool, done: usize },
    Done(Found),
    /// It never got far enough to be the edge.
    Short,
}

impl Rolling {
    pub fn new(device: u8, notches: bool) -> Self {
        Self {
            device,
            gamepad: None,
            notches,
            recent: VecDeque::new(),
            rest: None,
            ways: [None; 8],
            last: None,
            turned: 0.0,
            edge: None,
            spots: Vec::new(),
            away: false,
            held: None,
            settling: None,
            restless: false,
        }
    }

    /// Where it went, oldest first. Without a move it's still where it was, so say that place again.
    pub fn feed(&mut self, place: Place, now: Instant) {
        // From the middle of its numbers, as where it comes to rest can be off to either side.
        let pushed = polar([0.0; 2], unit(place)).0 > PUSHED;
        match (self.rest, self.edge) {
            (None, _) => {
                if let Some((middle, off)) = self.settle(unit(place), now, STILL) {
                    self.rest = Some(middle.map(|v| (v * FULL).round() as i16));
                    self.spots.push((middle, off));
                }
            }
            (Some(rest), None) => {
                self.roll(unit(rest), place);
                if let Some(Ok(ways)) = self.rolled() {
                    self.edge = Some(ways);
                    self.recent.clear();
                    // It's at the edge now.
                    self.away = true;
                }
            }
            (Some(rest), Some(ways)) if self.spots.len() <= self.returns() => {
                if pushed {
                    if !self.away {
                        self.recent.clear();
                    }
                    self.away = true;
                    if self.notches {
                        self.hold(unit(rest), ways, place, now);
                    } else {
                        self.recent.clear();
                    }
                } else if self.away {
                    if self.recent.back().is_some_and(|(_, last)| polar([0.0; 2], *last).0 > PUSHED) {
                        self.recent.clear();
                    }
                    if let Some(spot) = self.settle(unit(place), now, STILL_AGAIN) {
                        self.away = false;
                        // One that wasn't held in its notch is asked for again.
                        let held = self.held.take();
                        if let (Some(held), Some(edge)) = (held, &mut self.edge) {
                            edge[NOTCHES[self.spots.len() - 1]] = held;
                        }
                        if held.is_some() || !self.notches {
                            self.spots.push(spot);
                        }
                    }
                }
            }
            _ => {}
        }
        // One that is let go of can still go past PUSHED now and then.
        let held = polar([0.0; 2], unit(place)).0 > 0.5;
        let waits = self.rest.is_none() || (self.edge.is_some() && self.away && !held);
        self.settling = waits.then(|| self.settling.unwrap_or(now));
        self.restless = self.settling.is_some_and(|since| now.duration_since(since) > LONG);
    }

    /// How often it has to come back.
    fn returns(&self) -> usize {
        if self.notches { NOTCHES.len() } else { RETURNS }
    }

    /// Finds where it stays in the notch that is asked for. Rolling only finds the furthest point around there, which
    /// can be degrees away from where a worn stick sits when it's held, and then a straight push isn't straight.
    fn hold(&mut self, rest: [f32; 2], ways: [Place; 8], place: Place, now: Instant) {
        let way = NOTCHES[self.spots.len() - 1];
        let (far, angle) = polar(rest, unit(place));
        let edge = polar(rest, unit(ways[way])).0;
        if far < edge * 0.85 || turn(angle - way as f32 * 45.0).abs() > 20.0 {
            self.recent.clear();
        } else if let Some((middle, _)) = self.settle_within(unit(place), now, STILL, 1.5) {
            // The last place counts, as it may slide into the notch first.
            self.held = Some(middle.map(|v| (v * FULL).round() as i16));
        }
    }

    /// Where it came to rest, if it stayed there for `long`, and how far it got from there meanwhile.
    fn settle(&mut self, place: [f32; 2], now: Instant, long: Duration) -> Option<([f32; 2], f32)> {
        self.settle_within(place, now, long, 0.3)
    }

    /// The same for anywhere up to `most` from the middle of its numbers.
    fn settle_within(
        &mut self,
        place: [f32; 2],
        now: Instant,
        long: Duration,
        most: f32,
    ) -> Option<([f32; 2], f32)> {
        self.recent.push_back((now, place));
        while self.recent.get(1).is_some_and(|(at, _)| now.duration_since(*at) >= long) {
            self.recent.pop_front();
        }
        if now.duration_since(self.recent[0].0) < long {
            return None;
        }
        let middle: [f32; 2] = std::array::from_fn(|i| {
            self.recent.iter().map(|(_, p)| p[i]).sum::<f32>() / self.recent.len() as f32
        });
        let off = self.recent.iter().map(|(_, p)| polar(middle, *p).0).fold(0.0, f32::max);
        (off < 0.04 && polar([0.0; 2], middle).0 < most).then_some((middle, off))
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

    /// The edge so far: the furthest it went each way, or where it stays in a notch that was held.
    pub fn ways(&self) -> [Option<Place>; 8] {
        if let Some(edge) = self.edge {
            return edge.map(Some);
        }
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

    /// The edge once it went around, or an error if that can't be the edge.
    fn rolled(&self) -> Option<Result<[Place; 8], ()>> {
        let ways = self.ways();
        if self.turned.abs() / 360.0 < TURNS || ways.iter().any(Option::is_none) {
            return None;
        }
        let ways = ways.map(Option::unwrap);
        let reach = Shape { rest: self.rest?, ways }.reach();
        // A GameCube adapter's sticks go about 0.7 of what its numbers could say.
        let most = reach.iter().copied().fold(0.0, f32::max);
        let least = reach.iter().copied().fold(f32::MAX, f32::min);
        let short = most < if self.notches { 0.5 } else { 0.7 } || least < most * 0.6;
        Some(if short { Err(()) } else { Ok(ways) })
    }

    pub fn step(&self) -> Step {
        if self.rest.is_none() {
            return Step::Rest;
        }
        let Some(ways) = self.edge else {
            return match self.rolled() {
                Some(_) => Step::Short,
                None => Step::Roll((self.turned.abs() / 360.0 / TURNS).min(0.99)),
            };
        };
        // The first one was before the roll.
        let done = self.spots.len() - 1;
        if done < self.returns() {
            return if self.notches {
                Step::Notch { way: NOTCHES[done], held: self.held.is_some(), done }
            } else {
                Step::Return(done)
            };
        }
        // In the middle of them all, so that the one furthest off is as near as it can be.
        let middle: [f32; 2] = std::array::from_fn(|i| {
            let along = self.spots.iter().map(|(spot, _)| spot[i]);
            (along.clone().fold(f32::MAX, f32::min) + along.fold(f32::MIN, f32::max)) / 2.0
        });
        let first = unit(self.rest.unwrap_or_default());
        let ways = if self.notches { ways } else { around(middle, first, ways) };
        let shape = Shape { rest: middle.map(|v| (v * FULL).round() as i16), ways };
        Step::Done(Found { shape, spots: self.spots.clone() })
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

    /// Then comes back to each of `spots`, and it's done. One with notches is held where it went furthest.
    fn returned(rolling: Rolling, spots: &[[f32; 2]]) -> Found {
        let edge = rolling.ways().map(Option::unwrap);
        held(rolling, edge, spots)
    }

    /// The same, held at `places` in the notches. Once `spots` run out it comes back to the last one.
    fn held(mut rolling: Rolling, places: [Place; 8], spots: &[[f32; 2]]) -> Found {
        let mut now = Instant::now() + Duration::from_secs(10);
        for n in 0..rolling.returns() {
            let spot = spots[n.min(spots.len() - 1)];
            let (place, pushed) = if rolling.notches {
                assert_eq!(rolling.step(), Step::Notch { way: NOTCHES[n], held: false, done: n });
                (places[NOTCHES[n]], 40)
            } else {
                assert_eq!(rolling.step(), Step::Return(n));
                (at(0.65, 0.0), 1)
            };
            for place in std::iter::repeat_n(place, pushed).chain([at(0.2, 0.1)]) {
                rolling.feed(place, now);
                now += Duration::from_millis(16);
            }
            for _ in 0..40 {
                rolling.feed(at(spot[0], spot[1]), now);
                now += Duration::from_millis(16);
            }
        }
        let Step::Done(found) = rolling.step() else { panic!("{:?}", rolling.step()) };
        found
    }

    #[test]
    fn notches_are_found_where_they_are() {
        // An octagon, turned by 4 degrees.
        let edge = |degrees: f32| {
            let off = (degrees - 4.0).rem_euclid(45.0) - 22.5;
            0.7 * 22.5f32.to_radians().cos() / off.to_radians().cos()
        };
        let found = returned(rolled(true, [0.05, -0.04], edge), &[[0.05, -0.04]; RETURNS]);
        assert_eq!(found.dead_zone(15), Some(15));
        let shape = found.shape;
        for (i, way) in shape.ways.into_iter().enumerate() {
            let (far, angle) = polar(unit(shape.rest), unit(way));
            assert!((far - 0.7).abs() < 0.01, "{i}: {far}");
            assert!(turn(angle - 4.0 - i as f32 * 45.0).abs() < 1.5, "{i}: {angle}");
        }
    }

    #[test]
    fn a_notch_is_where_the_stick_stays_in_it() {
        // Ellie's: the furthest up is 9 to the left, but held up it sits straight above the middle.
        let adapter = |x: f32, y: f32| at(x / 128.0, y / 128.0);
        let rolling = rolled(true, [0.0; 2], |degrees| {
            let off = (degrees - 5.0).rem_euclid(45.0) - 22.5;
            0.76 * 22.5f32.to_radians().cos() / off.to_radians().cos()
        });
        let mut places = rolling.ways().map(Option::unwrap);
        assert!(places[2][0] < -1500, "{places:?}");
        places[2] = adapter(0.0, 94.0);
        let shape = held(rolling, places, &[[0.0; 2]]).shape;
        assert!(shape.ways[2][0].abs() < 10, "{shape:?}");
        assert_eq!(shape.ways[0], places[0]);
    }

    #[test]
    fn a_calibration_from_before_the_holds_is_straightened_once() {
        let load = |text: &str| serde_json::from_str::<Shape>(text).unwrap();
        // Ellie's, in the PC game and the emulator. Held straight up, it sits straight above where it rests.
        for old in [
            "[25599,-2560],[17151,18175],[-2304,24575],[-19199,17663],\
             [-26367,-256],[-20991,-18943],[-256,-26879],[21247,-20223]",
            "[26112,-2048],[17408,18432],[-2560,24576],[-19968,17664],\
             [-26368,-256],[-20992,-18688],[2816,-26112],[22016,-19968]",
        ] {
            let text = format!(r#"{{"rest":[-256,-256],"ways":[{old}]}}"#);
            let was: Saved = serde_json::from_str(&text).unwrap();
            let shape = load(&text);
            assert!(shape.valid());
            for (i, (way, was)) in shape.ways.into_iter().zip(was.ways).enumerate() {
                let (far, angle) = polar(unit(shape.rest), unit(way));
                assert!(turn(angle - i as f32 * 45.0).abs() < 0.01, "{i}: {angle}");
                assert!((far - polar(unit(shape.rest), unit(was)).0).abs() < 0.001, "{i}: {far}");
            }
            assert_eq!(load(&serde_json::to_string(&shape).unwrap()), shape);
        }
        // One whose notches were held keeps them, whether or not it says so.
        let mut ways = [[100, -10], [67, 71], [-9, 96], [-75, 69], [-103, -1], [-82, -74], [-1, -105], [83, -79]]
            .map(|way: Place| way.map(|v| v * 256));
        let shape = Shape { rest: [-256, -256], ways };
        assert_eq!(load(&serde_json::to_string(&shape).unwrap()), shape);
        ways[3][0] += 40;
        assert_eq!(load(&format!(r#"{{"rest":[-256,-256],"ways":{ways:?}}}"#)).ways, ways);
    }

    #[test]
    fn only_a_hold_in_the_notch_asked_for_counts() {
        let mut rolling = rolled(true, [0.0; 2], |_| 0.75);
        let mut now = Instant::now() + Duration::from_secs(10);
        let mut stay = |rolling: &mut Rolling, place: Place, ms: u64| {
            for _ in 0..ms / 16 {
                rolling.feed(place, now);
                now += Duration::from_millis(16);
            }
        };
        let up = |held| Step::Notch { way: 2, held, done: 0 };
        // Let go after the roll, then the wrong notch, not far enough, and too short.
        for (place, ms) in [(at(0.0, 0.0), 400), (at(0.75, 0.0), 800), (at(0.0, 0.5), 800), (at(0.0, 0.75), 200)] {
            stay(&mut rolling, place, ms);
            assert_eq!(rolling.step(), up(false), "{place:?}");
            stay(&mut rolling, at(0.0, 0.0), 400);
            assert_eq!(rolling.step(), up(false), "{place:?}");
        }
        stay(&mut rolling, at(0.0, 0.0), 6000);
        assert!(!rolling.restless);
        // It slides into the notch.
        stay(&mut rolling, at(0.1, 0.74), 600);
        stay(&mut rolling, at(0.0, 0.75), 600);
        assert_eq!(rolling.step(), up(true));
        stay(&mut rolling, at(0.0, 0.0), 400);
        assert_eq!(rolling.step(), Step::Notch { way: 0, held: false, done: 1 });
        assert!(rolling.ways()[2].unwrap()[0].abs() < 10, "{:?}", rolling.ways());
    }

    #[test]
    fn a_round_stick_keeps_its_angles() {
        // Worn to the left.
        let edge = |degrees: f32| 0.9 + 0.1 * degrees.to_radians().cos();
        let Found { shape, .. } = returned(rolled(false, [0.02, 0.0], edge), &[[0.02, 0.0]; RETURNS]);
        for (i, way) in shape.ways.into_iter().enumerate() {
            let (far, angle) = polar(unit(shape.rest), unit(way));
            assert!((far - edge(i as f32 * 45.0)).abs() < 0.02, "{i}: {far}");
            assert!(turn(angle - i as f32 * 45.0).abs() < 0.1, "{i}: {angle}");
        }
    }

    #[test]
    fn a_dead_zone_hides_every_place_a_worn_stick_comes_back_to() {
        let spots = [[0.25, 0.0], [-0.1, 0.05], [0.0, 0.1], [0.05, -0.1], [0.0, 0.0]];
        let found = returned(rolled(false, [0.0; 2], |_| 1.0), &spots);
        let shape = found.shape;
        let [x, y] = unit(shape.rest);
        assert!((x - 0.075).abs() < 0.001 && y.abs() < 0.001, "{x} {y}");
        let dead = found.dead_zone(24).unwrap();
        for spot in spots {
            assert!(polar([x, y], spot).0 * 100.0 < f32::from(dead) - 4.0, "{spot:?} {dead}");
        }
        assert!(dead > 24 && dead < 30, "{dead}");
        assert_eq!(safe_dead_zone(0.0, 24), Some(24));
        assert_eq!(safe_dead_zone(0.55, 24), Some(MOST_DEAD));
        assert_eq!(safe_dead_zone(0.9, 24), None);
    }

    #[test]
    fn a_dead_zone_is_measured_from_the_middle_it_ends_up_with() {
        // On the adapter, worn to the right: 54 one way and 89 the other, and it comes back up to 36 to the right.
        let edge = |degrees: f32| if degrees.to_radians().cos() > 0.9 { 54.0 / 128.0 } else { 89.0 / 128.0 };
        let spots = [[36.0 / 128.0, 0.0], [0.0; 2], [0.0; 2], [0.0; 2], [0.0; 2]];
        let found = returned(rolled(true, [0.0; 2], edge), &spots);
        // 18 of the 36 left on that side.
        assert!(found.dead_zone(15).unwrap() > 51, "{found:?}");
        // The game wouldn't take one with less than a quarter left.
        let shorter = |degrees: f32| if degrees.to_radians().cos() > 0.9 { 46.0 / 128.0 } else { 76.0 / 128.0 };
        let found = returned(rolled(true, [0.0; 2], shorter), &spots.map(|[x, y]| [x * 32.0 / 36.0, y]));
        assert_eq!(found.dead_zone(15), None, "{found:?}");
    }

    #[test]
    fn dolphin_has_every_way_at_its_own_angle() {
        // Measured around a place low down, so the ways are at other angles around the middle it ends up with.
        let edge = |degrees: f32| match degrees.rem_euclid(360.0) {
            d if !(22.5..337.5).contains(&d) => 0.5,
            d if (247.5..292.5).contains(&d) => 0.75,
            _ => 0.82,
        };
        let spots = [[0.269, 0.12], [-0.269, 0.0], [0.0, 0.25], [0.0; 2], [0.0; 2]];
        let found = returned(rolled(false, [0.0, -0.25], edge), &spots);
        let shape = found.shape;
        // Dolphin's own way: how far it is, of how far it goes at that angle.
        for (spot, _) in &found.spots {
            let (far, angle) = polar(unit(shape.rest), *spot);
            if far < 0.01 {
                continue;
            }
            let (i, past) = ((angle.rem_euclid(360.0) / 45.0) as usize, (angle.rem_euclid(45.0)).to_radians());
            let (a, b) = (shape.gate()[i % 8], shape.gate()[(i + 1) % 8]);
            let eighth = 45f32.to_radians();
            let edge = a * b * eighth.sin() / (b * (eighth - past).sin() + a * past.sin());
            assert!((shape.tilt(shape.dolphin_edge(), *spot) - far / edge).abs() < 0.001, "{spot:?}");
        }
        assert!(found.off(shape.dolphin_edge()) > found.off(shape.edge()));
        assert_eq!(found.dolphin_dead_zone(15), None);
    }

    #[test]
    fn straight_is_straight_on_a_round_stick_that_rests_in_other_places() {
        // At rest to the right when it began, and to the left after that.
        let spots = [[-0.08, 0.02], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0]];
        let shape = returned(rolled(false, [0.08, -0.02], |_| 0.9), &spots).shape;
        for (i, way) in shape.ways.into_iter().enumerate() {
            let (far, angle) = polar(unit(shape.rest), unit(way));
            assert!(turn(angle - i as f32 * 45.0).abs() < 0.1, "{i}: {angle}");
            // The edge itself stays where it was: 0.9 around the first place.
            assert!((far - 0.9).abs() < 0.09, "{i}: {far}");
        }
        assert!((unit(shape.ways[0])[0] - 0.98).abs() < 0.001 && (unit(shape.ways[4])[0] + 0.82).abs() < 0.001);
    }

    #[test]
    fn it_can_come_back_to_the_other_side_of_the_middle() {
        let spots = [[-0.2, 0.0], [0.2, 0.0], [-0.2, 0.0], [0.2, 0.0], [0.0, 0.0]];
        let found = returned(rolled(false, [0.2, 0.0], |_| 0.79), &spots);
        assert!(found.shape.rest[0].abs() < 10 && found.dead_zone(24) > Some(24), "{found:?}");
    }

    #[test]
    fn a_stick_that_never_holds_still_is_restless() {
        let mut rolling = Rolling::new(5, false);
        let began = Instant::now();
        for ms in (0..8000).step_by(16) {
            rolling.feed(at(if ms / 16 % 2 == 0 { 0.1 } else { -0.1 }, 0.0), began + Duration::from_millis(ms));
            assert_eq!(rolling.restless, ms > 5000, "{ms}");
        }
        assert_eq!(rolling.step(), Step::Rest);
        // Nor one that goes past where it counts as pushed.
        let mut rolling = rolled(false, [0.0; 2], |_| 1.0);
        let began = Instant::now() + Duration::from_secs(10);
        for ms in (0..6000).step_by(16) {
            rolling.feed(at(if ms / 16 % 2 == 0 { 0.28 } else { 0.36 }, 0.0), began + Duration::from_millis(ms));
        }
        assert!(rolling.restless);
    }

    #[test]
    fn touching_it_is_not_coming_back() {
        let mut rolling = rolled(false, [0.0; 2], |_| 1.0);
        let now = Instant::now() + Duration::from_secs(10);
        for ms in 0..5000 {
            rolling.feed(at(0.02, 0.0), now + Duration::from_millis(ms));
        }
        assert_eq!(rolling.step(), Step::Return(1));
    }

    #[test]
    fn dolphin_keeps_how_a_good_gamepad_feels() {
        let shape = |far: f32| Shape {
            rest: [0, 0],
            ways: std::array::from_fn(|i| {
                let (y, x) = (i as f32 * 45.0).to_radians().sin_cos();
                at(x * far, y * far)
            }),
        };
        for (far, gate) in [(1.0, GATE), (0.9, 0.9 * GATE), (GATE, GATE)] {
            for way in shape(far).gate() {
                assert!((way - gate).abs() < 0.001, "{far}: {way}");
            }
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
