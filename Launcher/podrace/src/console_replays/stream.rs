// SPDX-License-Identifier: GPL-2.0-or-later
//! A recording sent again as its console could have sent it: to try the receiver, and to see how far
//! apart the blocks come before choosing how much a viewer holds back. Only tests use it so far.
//!
//! A recording has the console's clock at the first step of every block, so it says when each block
//! began and that it was whole by the time the next one began. It doesn't say when the card finished
//! writing a block, or when one would arrive over a network. Those are what `Delivery` assumes.

use super::receiver::{End, Receiver};
use super::{word, Run, ScanItem, SECTOR};
use std::{fmt, io, ops::Range, path::Path, time};

/// A block by the console's clock, in milliseconds since the first block began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timed {
    pub first: u32,
    pub steps: u32,
    /// Its first step.
    pub opened: u64,
    /// The next block's first step, by which this one was whole. The last block has no next, so this is
    /// the last change in it.
    pub closed: u64,
}

impl Timed {
    /// The time it took beyond its steps at 60 a second, as in a load, when the game takes none.
    fn waited(&self) -> u64 {
        (self.closed - self.opened).saturating_sub(u64::from(self.steps) * 1000 / 60)
    }
}

/// When the console had each block of a recording, and where the blocks start in its bytes.
pub fn timing(bytes: &[u8]) -> io::Result<(Run, usize, Vec<Timed>)> {
    let (mut per_ms, mut ticks, mut clock) = (40_500, 0u64, None);
    let mut blocks: Vec<Timed> = Vec::new();
    let mut receiver = Receiver::until(u32::MAX);
    receiver.push(bytes, &mut |item| {
        match item {
            ScanItem::Header(b) if word(b, 16) >= 1000 => per_ms = u64::from(word(b, 16) / 1000),
            ScanItem::Block(b, events) => {
                for (i, now) in events.iter().filter_map(|event| event.clock).enumerate() {
                    // It wraps every 106 seconds.
                    ticks += u64::from(now.wrapping_sub(clock.unwrap_or(now)));
                    clock = Some(now);
                    let ms = ticks / per_ms;
                    if i == 0 {
                        if let Some(before) = blocks.last_mut() {
                            before.closed = ms;
                        }
                        blocks.push(Timed { first: word(b, 12), steps: word(b, 496), opened: ms, closed: ms });
                    }
                    blocks.last_mut().unwrap().closed = ms;
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    let run = receiver.finish(Path::new(""))?;
    let before = |at: usize| usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
    Ok((run, SECTOR * (1 + before(42) + before(64)), blocks))
}

/// What is assumed of the way from the console, which no recording has.
#[derive(Clone, Debug, Default)]
pub struct Delivery {
    /// Milliseconds from the console having a block whole to its last byte arriving.
    pub latency: u64,
    /// Nothing arrives in these spans. What was due in one comes at its end.
    pub outages: Vec<Range<u64>>,
    /// The sizes that what arrives together is cut into, in turn. None: all of it at once.
    pub pieces: Vec<usize>,
}

/// When each piece of the recording arrives, in milliseconds since its first block began. The header and
/// the saves are there before the game starts.
pub fn schedule(start: usize, blocks: &[Timed], delivery: &Delivery) -> Vec<(u64, Range<usize>)> {
    let arrives = |due: u64| delivery.outages.iter().fold(due, |at, outage| if outage.contains(&at) { outage.end } else { at });
    let mut together: Vec<(u64, Range<usize>)> = vec![(arrives(0), 0..start)];
    for (i, block) in blocks.iter().enumerate() {
        let at = arrives(block.closed + delivery.latency);
        let end = start + (i + 1) * SECTOR;
        match together.last_mut() {
            Some((last, bytes)) if *last == at => bytes.end = end,
            _ => together.push((at, end - SECTOR..end)),
        }
    }
    let mut sizes = delivery.pieces.iter().copied().cycle();
    let mut pieces = Vec::new();
    for (at, mut bytes) in together {
        while !bytes.is_empty() {
            let size = sizes.next().unwrap_or(usize::MAX).clamp(1, bytes.len());
            pieces.push((at, bytes.start..bytes.start + size));
            bytes.start += size;
        }
    }
    pieces
}

pub trait Clock {
    fn wait_until(&mut self, ms: u64);
}

/// Time that passes at once, for a run that is the same every time.
pub struct Virtual;

impl Clock for Virtual {
    fn wait_until(&mut self, _: u64) {}
}

/// Real time, `speed` times as fast as the console's.
pub struct Paced {
    began: time::Instant,
    speed: u32,
}

impl Paced {
    pub fn new(speed: u32) -> Self {
        Self { began: time::Instant::now(), speed }
    }
}

impl Clock for Paced {
    fn wait_until(&mut self, ms: u64) {
        let due = self.began + time::Duration::from_micros(ms * 1000 / u64::from(self.speed));
        std::thread::sleep(due.saturating_duration_since(time::Instant::now()));
    }
}

/// Sends `bytes` to a receiver as scheduled. Gives what it made of them, why it stopped taking them if it
/// did, and when each block it took was whole there.
pub fn play(
    bytes: &[u8],
    schedule: &[(u64, Range<usize>)],
    clock: &mut impl Clock,
    mut receiver: Receiver,
    visit: &mut impl FnMut(ScanItem<'_>) -> io::Result<()>,
) -> io::Result<(Run, Option<End>, Vec<u64>)> {
    let mut arrived = Vec::new();
    for (at, piece) in schedule {
        clock.wait_until(*at);
        receiver.push(&bytes[piece.clone()], visit)?;
        arrived.resize(receiver.blocks() as usize, *at);
    }
    let end = receiver.ended();
    Ok((receiver.finish(Path::new(""))?, end, arrived))
}

/// The least, the middle, 99 in 100 and the most.
fn spread(mut values: Vec<u64>) -> [u64; 4] {
    values.sort_unstable();
    let at = |part: usize| values.get((values.len().max(1) - 1) * part / 100).copied().unwrap_or(0);
    [at(0), at(50), at(99), at(100)]
}

/// How a recording's blocks came. Recorded and assumed times are kept apart.
#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub blocks: usize,
    pub steps: u32,
    /// Recorded: the steps in a block, and the milliseconds from one block's first step to the next's.
    pub block_steps: [u64; 4],
    pub block_ms: [u64; 4],
    /// Recorded: the blocks that took over half a second longer than their steps, longest first.
    pub stalls: Vec<Timed>,
    /// Assumed: the milliseconds between one block arriving and the next.
    pub between_ms: [u64; 4],
    /// Assumed: how long after a block's first step the block was there. A viewer this far behind the
    /// console always has the next step.
    pub behind_ms: [u64; 4],
    /// Assumed: for a viewer held back this many milliseconds, the blocks that weren't there when their
    /// first step was due, and the longest it waited for one.
    pub late: [(u64, usize, u64); 4],
}

pub fn report(blocks: &[Timed], arrived: &[u64]) -> Report {
    let mut stalls: Vec<_> = blocks.iter().copied().filter(|block| block.waited() > 500).collect();
    stalls.sort_by_key(|block| std::cmp::Reverse(block.closed - block.opened));
    let behind: Vec<_> = arrived.iter().zip(blocks).map(|(at, block)| at.saturating_sub(block.opened)).collect();
    let late = [2000, 3000, 5000, 10000].map(|held| {
        let waits = behind.iter().filter(|ms| **ms > held);
        (held, waits.clone().count(), waits.max().map_or(0, |ms| ms - held))
    });
    Report {
        blocks: blocks.len(),
        steps: blocks.iter().map(|block| block.steps).sum(),
        block_steps: spread(blocks.iter().map(|block| block.steps.into()).collect()),
        // The last block has no next.
        block_ms: spread(blocks.iter().rev().skip(1).map(|block| block.closed - block.opened).collect()),
        stalls,
        between_ms: spread(arrived.windows(2).map(|pair| pair[1] - pair[0]).collect()),
        behind_ms: spread(behind),
        late,
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let row = |f: &mut fmt::Formatter<'_>, what: &str, [least, middle, most_of, most]: [u64; 4]| {
            writeln!(f, "  {what}: {least} least, {middle} typical, {most_of} for 99 in 100, {most} most")
        };
        writeln!(f, "{} blocks, {} steps", self.blocks, self.steps)?;
        writeln!(f, "Recorded by the console's clock")?;
        row(f, "steps in a block", self.block_steps)?;
        row(f, "ms from a block's first step to the next block's", self.block_ms)?;
        writeln!(f, "  {} blocks took over half a second longer than their steps", self.stalls.len())?;
        for block in self.stalls.iter().take(8) {
            let ms = block.closed - block.opened;
            writeln!(f, "    step {}: {} steps in {ms} ms", block.first, block.steps)?;
        }
        writeln!(f, "Assumed of the way from the console")?;
        row(f, "ms between blocks arriving", self.between_ms)?;
        row(f, "ms from a block's first step to having the block", self.behind_ms)?;
        for (held, blocks, longest) in self.late {
            writeln!(f, "  held back {held} ms: {blocks} blocks late, by {longest} ms at most")?;
        }
        writeln!(f, "A viewer {} ms behind the console always has the next step", self.behind_ms[3])
    }
}

#[cfg(test)]
mod tests {
    use super::super::receiver::tests::{start, with_saves};
    use super::super::read;
    use super::*;
    use std::fs;

    fn same(a: &Run, b: &Run) -> bool {
        (&a.id, a.frames, a.resets, a.finished, &a.attempts) == (&b.id, b.frames, b.resets, b.finished, &b.attempts)
    }

    /// 27 blocks of 100 steps at 20 ms a step, but for a load of five seconds in the twelfth.
    fn stalled() -> (Vec<u8>, Run) {
        let mut bytes = with_saves();
        let first = start(&bytes);
        for block in bytes[first + 12 * SECTOR..].chunks_exact_mut(SECTOR) {
            for at in [53, 93] {
                let tick = u32::from_be_bytes(block[at..at + 4].try_into().unwrap()).wrapping_add(5000 * 40_500);
                block[at..at + 4].copy_from_slice(&tick.to_be_bytes());
            }
            let crc = crc32fast::hash(&block[..508]);
            block[508..].copy_from_slice(&crc.to_be_bytes());
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.podrace");
        fs::write(&path, &bytes).unwrap();
        (bytes, read(&path).unwrap())
    }

    #[test]
    fn blocks_come_when_the_console_had_them_whole() {
        let (bytes, card) = stalled();
        let (run, first, blocks) = timing(&bytes).unwrap();
        assert!(same(&run, &card) && first == start(&bytes));
        assert_eq!(blocks[1], Timed { first: 100, steps: 100, opened: 2000, closed: 4000 });
        assert_eq!(blocks[11], Timed { first: 1100, steps: 100, opened: 22000, closed: 29000 });
        // Nothing says when the last one closed, only when it last changed.
        assert_eq!(blocks[26], Timed { first: 2600, steps: 100, opened: 57000, closed: 57200 });

        let delivery = Delivery { latency: 50, pieces: vec![1, 700, 33, 5000], ..Default::default() };
        let plan = schedule(first, &blocks, &delivery);
        assert_eq!((plan[0].clone(), plan[1].0, plan.last().unwrap().0), ((0, 0..1), 0, 57250));
        let (run, end, arrived) = play(&bytes, &plan, &mut Virtual, Receiver::live(), &mut |_| Ok(())).unwrap();
        assert!(same(&run, &card) && end == Some(End::Stopped));
        assert!(arrived.iter().zip(&blocks).all(|(at, block)| *at == block.closed + 50));

        let report = report(&blocks, &arrived);
        assert_eq!((report.blocks, report.steps, report.block_steps), (27, 2700, [100; 4]));
        assert_eq!(report.block_ms, [2000, 2000, 2000, 7000]);
        assert_eq!(report.stalls, [blocks[11]]);
        assert_eq!((report.between_ms[3], report.behind_ms[1], report.behind_ms[3]), (7000, 2050, 7050));
        // Held back by two seconds every block is late, and by more only the one with the load in it.
        assert_eq!(report.late, [(2000, 26, 5050), (3000, 1, 4050), (5000, 1, 2050), (10000, 0, 0)]);
        let text = report.to_string();
        assert!(text.contains("step 1100: 100 steps in 7000 ms"), "{text}");
        assert!(text.ends_with("A viewer 7050 ms behind the console always has the next step\n"), "{text}");
    }

    #[test]
    fn an_outage_holds_blocks_back_and_loses_none() {
        let (bytes, card) = stalled();
        let (_, first, blocks) = timing(&bytes).unwrap();
        let delivery = Delivery { latency: 50, outages: vec![3000..9000], pieces: vec![900] };
        let plan = schedule(first, &blocks, &delivery);
        let mut frames = Vec::new();
        let mut receiver = Receiver::live();
        for (at, piece) in &plan {
            receiver.push(&bytes[piece.clone()], &mut |_| Ok(())).unwrap();
            // What has come is all there is to play, and waiting for more doesn't end it.
            frames.push((*at, receiver.frames(), receiver.ended()));
        }
        assert!(frames.contains(&(2050, 100, None)) && frames.contains(&(9000, 400, None)));
        assert!(!frames.iter().any(|(at, ..)| (3000..9000).contains(at)));
        let (run, end, arrived) = play(&bytes, &plan, &mut Virtual, Receiver::live(), &mut |_| Ok(())).unwrap();
        assert!(same(&run, &card) && end == Some(End::Stopped));
        assert_eq!(arrived[..5], [2050, 9000, 9000, 9000, 10050]);
        let report = report(&blocks, &arrived);
        assert_eq!((report.between_ms[3], report.behind_ms[3]), (7000, 7050));
        assert_eq!(report.block_ms, [2000, 2000, 2000, 7000], "what was recorded doesn't change");

        // One that outlasts the load is what a viewer would have to be behind by.
        let long = Delivery { outages: vec![20000..40000], ..delivery };
        let (_, _, arrived) =
            play(&bytes, &schedule(first, &blocks, &long), &mut Virtual, Receiver::live(), &mut |_| Ok(())).unwrap();
        assert_eq!(super::report(&blocks, &arrived).behind_ms[3], 40000 - 18000);
    }

    #[test]
    fn paced_delivery_takes_its_time() {
        let (bytes, card) = stalled();
        let (_, first, blocks) = timing(&bytes).unwrap();
        let plan = schedule(first, &blocks, &Delivery::default());
        let began = time::Instant::now();
        let (run, end, arrived) = play(&bytes, &plan, &mut Paced::new(400), Receiver::live(), &mut |_| Ok(())).unwrap();
        assert!(began.elapsed() >= time::Duration::from_micros(57200 * 1000 / 400));
        assert!(same(&run, &card) && end == Some(End::Stopped));
        assert_eq!(arrived.last(), Some(&57200));
    }

    #[test]
    #[ignore = "manual test with a console recording"]
    fn console_capture_as_a_stream() {
        let path = std::path::PathBuf::from(std::env::var_os("PODRACE_CAPTURE").unwrap());
        let bytes = fs::read(&path).unwrap();
        let card = read(&path).unwrap();
        let (_, first, blocks) = timing(&bytes).unwrap();
        let mut rng = fastrand::Rng::with_seed(1);
        let sizes = (0..997).map(|_| rng.usize(1..3000)).collect();
        for (latency, pieces) in [(0, vec![]), (100, sizes)] {
            let plan = schedule(first, &blocks, &Delivery { latency, pieces, ..Default::default() });
            let (run, end, arrived) = play(&bytes, &plan, &mut Virtual, Receiver::live(), &mut |_| Ok(())).unwrap();
            assert!(same(&run, &card), "pieces give what the file does");
            println!("{}: {end:?}, with {latency} ms from the console\n{}", path.display(), report(&blocks, &arrived));
        }
    }
}
