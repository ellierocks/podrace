//! What a game sends while it plays a replay for a video (`PODRACE_VIDEO`), and where each picture and sound
//! belongs in the file.
//!
//! The game plays out of sight as fast as it can, so nothing here goes by the clock on the wall. Every picture
//! and every block of sound carries the run's own time. Pictures are put on a steady grid of frames, and sound
//! on a grid of samples, both counted from the run's time zero. Two games that play neighbouring parts of one
//! run therefore meet exactly: neither a frame nor a sample is missing or there twice.
//!
//! The stream, little endian: `PODV`, version, the pictures' rate as two numbers, the time the part begins at.
//! Then records of `kind, stream, 0, 0`, the payload's size and a time in nanoseconds, followed by the payload.
//! A picture's payload is its width and its height, both even, and the picture as NV12: a byte of light for
//! every pixel, then two of colour for every four, for BT.709 video in video's range. That is what an encoder
//! takes as it is. Its stream is 2. With stream 3 the picture itself is in the memory that the game shares with
//! the launcher (video_ring.rs), and the payload ends with the number of its slot instead. A sound's payload is
//! its rate as two numbers and 16-bit stereo samples. The last record says when the part ends, and whether the
//! replay played to there as it was recorded.

use std::collections::VecDeque;
use std::io::{self, Read};

pub const VERSION: u32 = 4;
/// The file's sound.
pub const SOUND_RATE: u64 = 48_000;
const SECOND: u128 = 1_000_000_000;
const PICTURE: u8 = 1;
const SOUND: u8 = 2;
const END: u8 = 3;
/// How a picture is sent.
const NV12: u8 = 2;
/// The same picture, left in a slot of the shared memory.
const IN_RING: u8 = 3;
/// Nothing a game sends is larger: a picture of 16384 by 16384.
const MOST: u32 = 1 << 30;
/// Sound blocks of one stream follow each other if their times agree this well.
const FOLLOWS_NS: f64 = 2_000_000.0;
/// A sound is built from this many samples on each side of it.
const SIDE: usize = 12;

/// How many bytes a picture of this size is, if it is one that NV12 has.
pub fn picture_bytes(width: u32, height: u32) -> Option<u64> {
    (width > 0 && height > 0 && (width | height) & 1 == 0).then(|| u64::from(width) * u64::from(height) * 3 / 2)
}

/// A picture of this size with nothing in it.
pub fn black(width: u32, height: u32) -> Vec<u8> {
    let pixels = width as usize * height as usize;
    let mut picture = vec![16u8; pixels * 3 / 2];
    picture[pixels..].fill(128);
    picture
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// How a part begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    /// Pictures a second, as a fraction.
    pub rate: (u32, u32),
    pub begins_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Record {
    /// It is in the payload as NV12, or in this slot of the shared memory.
    Picture { ns: u64, width: u32, height: u32, slot: Option<u32> },
    /// Its samples are in the payload.
    Sound { ns: u64, stream: u8, rate: (u32, u32) },
    /// `whole`: the replay played to its end as it was recorded.
    End { ns: u64, whole: bool },
}

pub fn read_header(from: &mut impl Read) -> io::Result<Header> {
    let mut head = [0u8; 24];
    from.read_exact(&mut head)?;
    let number = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
    if &head[..4] != b"PODV" || number(4) != VERSION {
        return Err(invalid("The game sent something other than a video"));
    }
    let rate = (number(8), number(12));
    if rate.0 == 0 || rate.1 == 0 {
        return Err(invalid("The video has no frame rate"));
    }
    // A console gives its clock's ticks: 972,000,000 over 16,216,200 is 60,000 over 1001.
    let mut common = rate;
    while common.1 != 0 {
        common = (common.1, common.0 % common.1);
    }
    let rate = (rate.0 / common.0, rate.1 / common.0);
    Ok(Header {
        rate,
        begins_ns: u64::from_le_bytes(head[16..24].try_into().unwrap()),
    })
}

/// The next record. `payload` is left holding a picture's rows or a sound's samples.
pub fn read_record(from: &mut impl Read, payload: &mut Vec<u8>) -> io::Result<Record> {
    let mut head = [0u8; 16];
    from.read_exact(&mut head)?;
    let size = u32::from_le_bytes(head[4..8].try_into().unwrap());
    let ns = u64::from_le_bytes(head[8..16].try_into().unwrap());
    if size > MOST {
        return Err(invalid("The game sent a record that is too large"));
    }
    let mut first = [0u8; 8];
    let lead = if head[0] == END { 0 } else { 8 };
    if (size as usize) < lead {
        return Err(invalid("The game sent a record that is too small"));
    }
    from.read_exact(&mut first[..lead])?;
    let pair = (
        u32::from_le_bytes(first[..4].try_into().unwrap()),
        u32::from_le_bytes(first[4..].try_into().unwrap()),
    );
    payload.resize(size as usize - lead, 0);
    from.read_exact(payload)?;
    match head[0] {
        PICTURE if head[1] == NV12 && picture_bytes(pair.0, pair.1) == Some(payload.len() as u64) => Ok(Record::Picture {
            ns,
            width: pair.0,
            height: pair.1,
            slot: None,
        }),
        PICTURE if head[1] == IN_RING && picture_bytes(pair.0, pair.1).is_some() && payload.len() == 4 => Ok(Record::Picture {
            ns,
            width: pair.0,
            height: pair.1,
            slot: Some(u32::from_le_bytes(payload[..4].try_into().unwrap())),
        }),
        SOUND if pair.0 > 0 && pair.1 > 0 && payload.len() % 4 == 0 => Ok(Record::Sound {
            ns,
            stream: head[1],
            rate: pair,
        }),
        END => Ok(Record::End { ns, whole: head[1] == 0 }),
        _ => Err(invalid("The game sent a record that can't be read")),
    }
}

/// The frame a time belongs to, counted from the run's time zero.
pub fn frame_at(ns: u64, rate: (u32, u32)) -> u64 {
    let per = u128::from(rate.1) * SECOND;
    ((u128::from(ns) * u128::from(rate.0) + per / 2) / per) as u64
}

/// The same for a sample of the file's sound.
pub fn sample_at(ns: u64) -> u64 {
    ((u128::from(ns) * u128::from(SOUND_RATE) + SECOND / 2) / SECOND) as u64
}

/// What to do with a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// Write the one before it this many times more, then this one.
    Show { repeat_last: u64 },
    /// The frame it belongs to already has a picture.
    Leave,
}

/// Puts pictures on the grid of frames. A game's pictures seldom fall exactly on it: after a load they are
/// all a part of a frame late. So a picture takes the frame after the last one's as long as that is within
/// most of a frame of its time, which keeps a steady stream steady instead of rounding each picture by itself.
pub struct Frames {
    rate: (u32, u32),
    /// The next frame to write, and the one after the part's last.
    next: u64,
    end: Option<u64>,
    written: bool,
    pub held: u64,
    pub left: u64,
}

impl Frames {
    pub fn new(header: Header) -> Frames {
        Frames {
            rate: header.rate,
            next: frame_at(header.begins_ns, header.rate),
            end: None,
            written: false,
            held: 0,
            left: 0,
        }
    }

    pub fn place(&mut self, ns: u64) -> Place {
        let exact = ns as f64 * f64::from(self.rate.0) / (f64::from(self.rate.1) * 1e9);
        let ahead = exact - self.next as f64;
        if ahead < -0.75 {
            self.left += 1;
            return Place::Leave;
        }
        // The part's first frames show its first picture if that comes late.
        let repeat_last = if ahead > 0.75 { exact.round() as u64 - self.next } else { 0 };
        if self.written {
            self.held += repeat_last;
        }
        self.next += repeat_last + 1;
        self.written = true;
        Place::Show { repeat_last }
    }

    /// How many more times the last picture is written, for the part to end at `ns`.
    pub fn finish(&mut self, ns: u64) -> u64 {
        let end = frame_at(ns, self.rate).max(self.next);
        let more = if self.written { end - self.next } else { 0 };
        self.next = end;
        self.end = Some(end);
        more
    }

    /// The frames written, with `finish`'s.
    pub fn count_from(&self, header: Header) -> u64 {
        self.next - frame_at(header.begins_ns, header.rate)
    }
}

/// One of a game's sounds, being brought to the file's rate.
struct Voice {
    rate: f64,
    kind: (u32, u32),
    /// The time of its sample 0, in seconds.
    begins: f64,
    /// Samples since then, and the last few of them. `kept[0]` is sample `count - kept.len()`.
    count: u64,
    kept: VecDeque<[f32; 2]>,
    /// The next sample of the file that it hasn't reached.
    next: u64,
    /// For each sample a point is built from, the furthest first: what turns the two angles of the point's own
    /// place into that sample's, so that a point costs four sines and not two for each of its samples.
    turns: Vec<[f64; 4]>,
}

/// How much narrower than the file's a sound's band is made, and how many samples a point reaches each way.
fn reach(rate: f64) -> (f64, i64) {
    // Going down in rate, sounds above the new limit have to go.
    let narrow = (SOUND_RATE as f64 / rate).min(1.0);
    (narrow, (SIDE as f64 / narrow).ceil() as i64)
}

fn turns(rate: f64) -> Vec<[f64; 4]> {
    let (narrow, reach) = reach(rate);
    let (wave, window) = (std::f64::consts::PI * narrow, std::f64::consts::PI * narrow / SIDE as f64);
    let one = |k: i64| [(k as f64 * wave).cos(), (k as f64 * wave).sin(), (k as f64 * window).cos(), (k as f64 * window).sin()];
    (-reach..reach).rev().map(one).collect()
}

impl Voice {
    fn expected_ns(&self) -> f64 {
        (self.begins + self.count as f64 / self.rate) * 1e9
    }
}

/// Mixes a game's sounds into the file's: 48 kHz stereo, each sample at its place counted from the run's time
/// zero. The game's own rates aren't whole numbers (a GameCube's is 32029.47 Hz), so each is resampled here
/// against the times in the stream and nothing drifts over a long run.
pub struct Mixer {
    voices: Vec<(u8, Voice)>,
    /// Sums that aren't written yet. `sums[0]` is sample `base`.
    sums: VecDeque<[f32; 2]>,
    base: u64,
    first: u64,
    out: Vec<u8>,
}

/// A point between samples, from those around it: a windowed sinc.
#[cfg(test)]
fn weight(distance: f64, narrow: f64) -> f64 {
    let x = distance * narrow;
    if x.abs() < 1e-9 {
        return narrow;
    }
    let reach = SIDE as f64;
    let window = 0.5 + 0.5 * (std::f64::consts::PI * distance / reach).cos();
    narrow * (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) * window
}

impl Mixer {
    pub fn new(header: Header) -> Mixer {
        let first = sample_at(header.begins_ns);
        Mixer {
            voices: Vec::new(),
            sums: VecDeque::new(),
            base: first,
            first,
            out: Vec::new(),
        }
    }

    fn add(sums: &mut VecDeque<[f32; 2]>, base: u64, at: u64, value: [f32; 2]) {
        if at < base {
            return;
        }
        let i = (at - base) as usize;
        if sums.len() <= i {
            sums.resize(i + 1, [0.0; 2]);
        }
        sums[i][0] += value[0];
        sums[i][1] += value[1];
    }

    /// Writes what `voice` can give with the samples it has. With `all`, to its end.
    fn pour(voice: &mut Voice, sums: &mut VecDeque<[f32; 2]>, base: u64, all: bool) {
        let whole = voice.rate == SOUND_RATE as f64;
        let (narrow, reach) = if whole { (1.0, 0) } else { reach(voice.rate) };
        let kept_from = voice.count as i64 - voice.kept.len() as i64;
        loop {
            let position = (voice.next as f64 / SOUND_RATE as f64 - voice.begins) * voice.rate;
            let middle = position.floor() as i64;
            if position < -1.0 {
                voice.next += 1;
                continue;
            }
            let last_needed = if whole { position.round() as i64 } else { middle + reach };
            if last_needed >= voice.count as i64 && !(all && (position.round() as i64) < voice.count as i64) {
                break;
            }
            let sample = |n: i64| -> [f32; 2] {
                usize::try_from(n - kept_from)
                    .ok()
                    .and_then(|i| voice.kept.get(i))
                    .copied()
                    .unwrap_or([0.0; 2])
            };
            let value = if whole {
                sample(position.round() as i64)
            } else {
                // `weight` for every sample around the point, from the sines of the point's own two angles.
                let pi = std::f64::consts::PI;
                let (wave, window) = ((position - middle as f64) * narrow * pi).sin_cos();
                let (edge, flat) = ((position - middle as f64) * narrow * pi / SIDE as f64).sin_cos();
                let mut sum = [0.0f64; 2];
                for (n, turn) in (middle - reach + 1..=middle + reach).zip(&voice.turns) {
                    let x = (position - n as f64) * narrow;
                    let w = if x.abs() < 1e-9 {
                        narrow
                    } else {
                        let sine = wave * turn[0] + window * turn[1];
                        narrow * sine / (pi * x) * (0.5 + 0.5 * (flat * turn[2] - edge * turn[3]))
                    };
                    let s = sample(n);
                    sum[0] += f64::from(s[0]) * w;
                    sum[1] += f64::from(s[1]) * w;
                }
                [sum[0] as f32, sum[1] as f32]
            };
            Self::add(sums, base, voice.next, value);
            voice.next += 1;
        }
        let keep = if whole { 2 } else { 2 * reach as usize + 2 };
        while voice.kept.len() > keep {
            voice.kept.pop_front();
        }
    }

    /// A block of sound: 16-bit stereo samples that begin at `ns`.
    pub fn sound(&mut self, stream: u8, ns: u64, rate: (u32, u32), samples: &[u8]) {
        let at = self.voices.iter().position(|(id, _)| *id == stream);
        let follows = at.is_some_and(|i| {
            let voice = &self.voices[i].1;
            voice.kind == rate && (ns as f64 - voice.expected_ns()).abs() < FOLLOWS_NS
        });
        if !follows {
            if let Some(i) = at {
                let (_, mut old) = self.voices.swap_remove(i);
                Self::pour(&mut old, &mut self.sums, self.base, true);
            }
            let hz = f64::from(rate.0) / f64::from(rate.1);
            let mut begins = ns as f64 / 1e9;
            let mut next = (begins * SOUND_RATE as f64).ceil() as u64;
            if hz == SOUND_RATE as f64 {
                // Nothing to work out: its samples are the file's, from the nearest one on.
                next = sample_at(ns);
                begins = next as f64 / SOUND_RATE as f64;
            }
            self.voices.push((
                stream,
                Voice {
                    rate: hz,
                    kind: rate,
                    begins,
                    count: 0,
                    kept: VecDeque::new(),
                    next: next.max(self.base),
                    turns: if hz == SOUND_RATE as f64 { Vec::new() } else { turns(hz) },
                },
            ));
        }
        let voice = &mut self.voices.iter_mut().find(|(id, _)| *id == stream).unwrap().1;
        for s in samples.chunks_exact(4) {
            voice.kept.push_back([
                f32::from(i16::from_le_bytes([s[0], s[1]])),
                f32::from(i16::from_le_bytes([s[2], s[3]])),
            ]);
        }
        voice.count += samples.len() as u64 / 4;
        Self::pour(voice, &mut self.sums, self.base, false);
    }

    fn write(&mut self, until: u64) {
        while self.base < until {
            let sum = self.sums.pop_front().unwrap_or([0.0; 2]);
            for side in sum {
                self.out.extend_from_slice(&(side.round().clamp(-32768.0, 32767.0) as i16).to_le_bytes());
            }
            self.base += 1;
        }
    }

    /// The finished sound up to a second before `ns`, which no later block can change. 16-bit stereo.
    pub fn take(&mut self, ns: u64) -> Vec<u8> {
        self.write(sample_at(ns.saturating_sub(SECOND as u64)));
        std::mem::take(&mut self.out)
    }

    /// The rest, up to the part's end at `ns`.
    pub fn finish(&mut self, ns: u64) -> Vec<u8> {
        for (_, mut voice) in std::mem::take(&mut self.voices) {
            Self::pour(&mut voice, &mut self.sums, self.base, true);
        }
        let end = sample_at(ns).max(self.base);
        self.sums.truncate((end - self.base) as usize);
        self.write(end);
        std::mem::take(&mut self.out)
    }

    /// The samples written, with `finish`'s.
    pub fn count(&self) -> u64 {
        self.base - self.first
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NTSC: (u32, u32) = (60_000, 1001);

    fn record(kind: u8, stream: u8, ns: u64, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![kind, stream, 0, 0];
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&ns.to_le_bytes());
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn reads_what_a_game_sends() {
        let mut bytes = b"PODV".to_vec();
        for n in [VERSION, 60_000, 1001] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        bytes.extend_from_slice(&5_000u64.to_le_bytes());
        let mut picture = Vec::new();
        for n in [2u32, 2] {
            picture.extend_from_slice(&n.to_le_bytes());
        }
        picture.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        bytes.extend(record(PICTURE, NV12, 7_000, &picture));
        let mut sound = Vec::new();
        for n in [54_000_000u32, 1686] {
            sound.extend_from_slice(&n.to_le_bytes());
        }
        sound.extend_from_slice(&[9, 0, 10, 0]);
        bytes.extend(record(SOUND, 1, 8_000, &sound));
        bytes.extend(record(END, 0, 9_000, &[]));

        let mut from = bytes.as_slice();
        let mut payload = Vec::new();
        assert_eq!(read_header(&mut from).unwrap(), Header { rate: NTSC, begins_ns: 5_000 });
        assert_eq!(
            read_record(&mut from, &mut payload).unwrap(),
            Record::Picture { ns: 7_000, width: 2, height: 2, slot: None }
        );
        assert_eq!(payload, [1, 2, 3, 4, 5, 6]);
        // The same picture left in the shared memory: its size and its slot.
        let shared = [&picture[..8], &5u32.to_le_bytes()[..]].concat();
        assert_eq!(
            read_record(&mut record(PICTURE, IN_RING, 7_000, &shared).as_slice(), &mut payload).unwrap(),
            Record::Picture { ns: 7_000, width: 2, height: 2, slot: Some(5) }
        );
        assert!(read_record(&mut record(PICTURE, IN_RING, 7_000, &picture).as_slice(), &mut payload).is_err());
        assert_eq!(
            read_record(&mut from, &mut payload).unwrap(),
            Record::Sound { ns: 8_000, stream: 1, rate: (54_000_000, 1686) }
        );
        assert_eq!(payload, [9, 0, 10, 0]);
        assert_eq!(read_record(&mut from, &mut payload).unwrap(), Record::End { ns: 9_000, whole: true });
        assert!(read_record(&mut from, &mut payload).is_err());
    }

    #[test]
    fn a_consoles_rate_is_brought_to_its_lowest_terms() {
        let mut bytes = b"PODV".to_vec();
        for n in [VERSION, 972_000_000, 16_216_200, 0, 0] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        assert_eq!(read_header(&mut bytes.as_slice()).unwrap().rate, NTSC);
    }

    #[test]
    fn refuses_a_picture_of_the_wrong_size() {
        let mut picture = Vec::new();
        for n in [2u32, 2] {
            picture.extend_from_slice(&n.to_le_bytes());
        }
        // Four bytes a pixel, as it was once sent, and a size that NV12 doesn't have.
        let old = [picture.as_slice(), &[0; 16]].concat();
        assert!(read_record(&mut record(PICTURE, 1, 0, &old).as_slice(), &mut Vec::new()).is_err());
        assert!(read_record(&mut record(PICTURE, NV12, 0, &old).as_slice(), &mut Vec::new()).is_err());
        assert_eq!(picture_bytes(3, 2), None);
        picture.extend_from_slice(&black(2, 2));
        assert!(read_record(&mut record(PICTURE, NV12, 0, &picture).as_slice(), &mut Vec::new()).is_ok());
        assert_eq!(black(2, 2), [16, 16, 16, 16, 128, 128]);
    }

    /// The time of a console's field `n`, which doesn't begin on a whole frame of the grid.
    fn field(n: u64) -> u64 {
        7_000_000 + n * 1_001_000_000 / 60
    }

    #[test]
    fn a_steady_stream_gets_a_frame_each() {
        let header = Header { rate: NTSC, begins_ns: field(0) };
        let mut frames = Frames::new(header);
        for n in 0..10_000 {
            assert_eq!(frames.place(field(n)), Place::Show { repeat_last: 0 }, "field {n}");
        }
        assert_eq!(frames.finish(field(10_000)), 0);
        assert_eq!((frames.count_from(header), frames.held, frames.left), (10_000, 0, 0));
    }

    #[test]
    fn a_picture_that_stays_is_held() {
        let header = Header { rate: (60, 1), begins_ns: 0 };
        let mut frames = Frames::new(header);
        let ms = |n: u64| n * 1_000_000;
        assert_eq!(frames.place(ms(0)), Place::Show { repeat_last: 0 });
        assert_eq!(frames.place(ms(17)), Place::Show { repeat_last: 0 });
        // A load of 2.325 s: every later picture is half a frame off the grid, and a millisecond unsure.
        let after = ms(17) + ms(2325);
        assert_eq!(frames.place(after), Place::Show { repeat_last: 139 });
        for n in 1..600u64 {
            assert_eq!(frames.place(after + ms(n * 1000 / 60)), Place::Show { repeat_last: 0 }, "picture {n}");
        }
        assert_eq!((frames.held, frames.left), (139, 0));
    }

    #[test]
    fn two_pictures_for_one_frame_leave_one() {
        let mut frames = Frames::new(Header { rate: (60, 1), begins_ns: 0 });
        assert_eq!(frames.place(0), Place::Show { repeat_last: 0 });
        assert_eq!(frames.place(1_000_000), Place::Leave);
        assert_eq!(frames.place(16_000_000), Place::Show { repeat_last: 0 });
        assert_eq!(frames.left, 1);
    }

    #[test]
    fn parts_of_a_run_meet() {
        // Three parts cut at times that aren't on the grid. Together they have every frame once.
        let cuts = [field(0), field(1000) + 3_000_000, field(2500) + 9_000_000, field(4000)];
        let mut total = 0;
        for part in cuts.windows(2) {
            let header = Header { rate: NTSC, begins_ns: part[0] };
            let mut frames = Frames::new(header);
            let mut written = 0;
            for n in (0..4000).filter(|n| (part[0]..part[1]).contains(&field(*n))) {
                match frames.place(field(n)) {
                    Place::Show { repeat_last } => written += repeat_last + 1,
                    Place::Leave => {}
                }
            }
            written += frames.finish(part[1]);
            assert_eq!(written, frames.count_from(header));
            total += written;
        }
        assert_eq!(total, frame_at(cuts[3], NTSC) - frame_at(cuts[0], NTSC));
        assert_eq!(total, 4000);
    }

    fn samples(values: impl Iterator<Item = i16>) -> Vec<u8> {
        values.flat_map(|v| [v.to_le_bytes(), v.to_le_bytes()].concat()).collect()
    }

    fn levels(bytes: &[u8]) -> Vec<i16> {
        bytes.chunks_exact(4).map(|s| i16::from_le_bytes([s[0], s[1]])).collect()
    }

    #[test]
    fn sound_at_the_files_rate_is_copied() {
        let header = Header { rate: (60, 1), begins_ns: 0 };
        let mut mixer = Mixer::new(header);
        let mut out = Vec::new();
        // Blocks of 800 samples, a frame each.
        for block in 0..120u64 {
            let ns = block * 1_000_000_000 / 60;
            mixer.sound(0, ns, (48_000, 1), &samples((0..800).map(|i| ((block * 800 + i) % 30_000) as i16)));
            out.extend(mixer.take(ns));
        }
        out.extend(mixer.finish(2_000_000_000));
        assert_eq!(mixer.count(), 96_000);
        let heard = levels(&out);
        assert_eq!(heard.len(), 96_000);
        assert!(heard.iter().enumerate().all(|(i, v)| *v == (i % 30_000) as i16));
    }

    /// A tone at a GameCube's rate comes out as the same tone at the file's, where its time says.
    #[test]
    fn a_consoles_sound_keeps_its_pitch_and_its_time() {
        let rate = (54_000_000u32, 1686u32);
        let hz = f64::from(rate.0) / f64::from(rate.1);
        let begins = 250_000_000u64;
        let tone = |seconds: f64| (8000.0 * (2.0 * std::f64::consts::PI * 1000.0 * seconds).sin()).round();
        let mut mixer = Mixer::new(Header { rate: NTSC, begins_ns: 0 });
        let mut out = Vec::new();
        let mut sent = 0u64;
        while sent < 2 * 32_029 {
            let ns = begins + (sent as f64 / hz * 1e9).round() as u64;
            mixer.sound(0, ns, rate, &samples((sent..sent + 160).map(|i| tone(i as f64 / hz) as i16)));
            sent += 160;
            out.extend(mixer.take(ns));
        }
        out.extend(mixer.finish(3_000_000_000));
        let heard = levels(&out);
        assert_eq!(heard.len(), 144_000);
        // Silence until it begins.
        assert!(heard[..11_990].iter().all(|v| v.abs() <= 1), "sound before its time");
        // Then the tone, at the times the stream gave. The first and last samples have no neighbours.
        let worst = (12_100..100_000)
            .map(|i| (f64::from(heard[i]) - tone(i as f64 / 48_000.0 - 0.25)).abs())
            .fold(0.0, f64::max);
        assert!(worst < 40.0, "off by {worst}");
    }

    /// A point's weights come from four sines. They are the ones that `weight` gives for each sample by itself.
    #[test]
    fn the_quick_weights_are_the_plain_ones() {
        for rate in [32_029.47, 44_100.0, 54_000_000.0 / 1124.0, 96_000.0] {
            let (narrow, reach) = reach(rate);
            let turns = turns(rate);
            assert_eq!(turns.len() as i64, 2 * reach);
            for position in [0.0, 0.25, 17.5, 1234.999_999, 99_999.000_001] {
                let middle = (position as f64).floor() as i64;
                let pi = std::f64::consts::PI;
                let (wave, window) = ((position - middle as f64) * narrow * pi).sin_cos();
                let (edge, flat) = ((position - middle as f64) * narrow * pi / SIDE as f64).sin_cos();
                for (n, turn) in (middle - reach + 1..=middle + reach).zip(&turns) {
                    let x = (position - n as f64) * narrow;
                    let plain = weight(x, 1.0) * narrow;
                    let quick = if x.abs() < 1e-9 {
                        narrow
                    } else {
                        narrow * (wave * turn[0] + window * turn[1]) / (pi * x) * (0.5 + 0.5 * (flat * turn[2] - edge * turn[3]))
                    };
                    assert!((plain - quick).abs() < 1e-9, "{rate} {position} {n}: {plain} {quick}");
                }
            }
        }
    }

    #[test]
    fn two_sounds_are_added_and_a_gap_is_silent() {
        let mut mixer = Mixer::new(Header { rate: (60, 1), begins_ns: 0 });
        mixer.sound(0, 0, (48_000, 1), &samples(std::iter::repeat_n(1000, 480)));
        mixer.sound(1, 0, (48_000, 1), &samples(std::iter::repeat_n(30_000, 240)));
        // The first goes on after a gap of 10 ms.
        mixer.sound(0, 20_000_000, (48_000, 1), &samples(std::iter::repeat_n(-500, 480)));
        let heard = levels(&mixer.finish(40_000_000));
        assert_eq!(heard.len(), 1920);
        assert!(heard[..240].iter().all(|v| *v == 31_000));
        assert!(heard[240..480].iter().all(|v| *v == 1000));
        assert!(heard[480..960].iter().all(|v| *v == 0));
        assert!(heard[960..1440].iter().all(|v| *v == -500));
        assert!(heard[1440..].iter().all(|v| *v == 0));
    }

    #[test]
    fn a_sound_between_two_samples_starts_at_the_nearer() {
        let mut mixer = Mixer::new(Header { rate: (60, 1), begins_ns: 0 });
        // 100.3 samples in.
        mixer.sound(0, 2_089_583, (48_000, 1), &samples([7, 8, 9].into_iter()));
        let heard = levels(&mixer.finish(3_000_000));
        assert_eq!(heard[99..104], [0, 7, 8, 9, 0]);
    }

    #[test]
    fn loud_sounds_stop_at_the_limit() {
        let mut mixer = Mixer::new(Header { rate: (60, 1), begins_ns: 0 });
        mixer.sound(0, 0, (48_000, 1), &samples(std::iter::repeat_n(30_000, 48)));
        mixer.sound(1, 0, (48_000, 1), &samples(std::iter::repeat_n(30_000, 48)));
        assert!(levels(&mixer.finish(1_000_000)).iter().all(|v| *v == 32_767));
    }

    #[test]
    fn sound_parts_of_a_run_meet() {
        let cuts = [0u64, 333_333_333, 1_000_000_007, 2_000_000_000];
        let mut total = 0;
        for part in cuts.windows(2) {
            let mut mixer = Mixer::new(Header { rate: NTSC, begins_ns: part[0] });
            total += mixer.finish(part[1]).len() as u64 / 4;
        }
        assert_eq!(total, 96_000);
    }
}
