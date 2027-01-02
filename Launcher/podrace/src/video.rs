//! Saving a run as a video file.
//!
//! One or more games play the replay out of sight, each a part of it, and send their pictures and sound here
//! (video_stream.rs). Each part's pictures go straight into an encoder of its own while the game plays, so
//! parts are encoded side by side. At the end the parts are joined without encoding them again, and the sound
//! is added. Where the game was closed between two parts, as between the PC game's recordings of a run, the
//! video is black and silent for as long as that took.
//!
//! Everything is written beside the finished file, never in the system's temporary folder: an hour of a run
//! is gigabytes, and that folder is often memory.

use std::io::{BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::video_ring::Ring;
use crate::video_stream::{self as stream, Frames, Header, Mixer, Place, Record};

/// How long a game may take to start sending.
const STARTING: Duration = Duration::from_secs(180);
/// Why there is no video of a replay that plays differently here than when it was recorded.
pub const NOT_AS_RECORDED: &str = "The replay stopped matching its recording, so the video would be wrong from there on.";

/// Why there is no video on a drive that ran full.
pub const FULL: &str = "The drive ran full.";

/// Why there is no video of a PC replay whose game said `detail` ("Different at frame 123 (p1-y)") when it
/// stopped matching, in a recording that begins `start` frames into the run. What comes before is as it was
/// played, so it says up to when a video can still be had.
pub fn stopped_matching(detail: &str, start: u32) -> String {
    let frame = detail.strip_prefix("Different at frame ").and_then(|rest| rest.split(' ').next()).and_then(|n| n.parse::<u32>().ok());
    let Some(frame) = frame else { return NOT_AS_RECORDED.into() };
    // The second before, so that a video up to it ends while the replay still matches.
    let seconds = (start + frame) / 60;
    let seconds = seconds.saturating_sub(1);
    let time = match seconds / 3600 {
        0 => format!("{}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    };
    format!(
        "The replay stops matching its recording after {time} in this version of Podrace, so the video would be wrong \
         from there on. To save what comes before, choose From a time and end at {time}."
    )
}

/// What the player asked for.
#[derive(Clone, Debug)]
pub struct Wish {
    pub out: PathBuf,
    pub width: u32,
    pub height: u32,
}

/// The heights to choose from, and what each is called.
pub const HEIGHTS: [(u16, &str); 5] = [(480, "480p"), (720, "720p"), (1080, "1080p"), (1440, "1440p"), (2160, "4K")];

/// How wide a video this tall is: as the game is shown, and even, as the encoders want.
pub fn width(height: u32, wide: bool) -> u32 {
    let (across, down) = if wide { (16, 9) } else { (4, 3) };
    (height * across / down + 1) & !1
}

/// About how many bytes a second of a video this large takes. Every encoder keeps the same quality, so the run decides.
/// These are what the busier ones took (docs/pc-measurements.md#how-large-a-video-gets).
pub fn bytes_a_second(pc: bool, width: u32, height: u32) -> f64 {
    let pixels = f64::from(width * height) / f64::from(1920 * 1080);
    let at_1080p = if pc { 2.5e6 } else { 1.5e6 };
    at_1080p * pixels.powf(0.58)
}

/// How many times its own size a video takes on the drive until it's done: its parts stay until they are joined.
pub const NEEDS: u64 = 2;

/// Why there is no video without the encoder program.
pub const NO_FFMPEG: &str = "FFmpeg isn't beside Podrace or installed on this computer.";

/// A way to encode the pictures: a graphics card's own encoder where there is one, as that is several times
/// faster than the processor and leaves it to the games.
#[derive(Clone, Debug, PartialEq)]
pub struct Encoder {
    pub name: &'static str,
    /// Whether the graphics card does the work.
    pub hardware: bool,
    args: Vec<String>,
    reads: Reads,
}

/// How an encoder gets the pictures that a game left in shared memory (video_ring.rs).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Reads {
    /// Through its pipe, as any FFmpeg can: each picture is copied in and out of it.
    #[default]
    Pipe,
    /// From the memory itself, as the FFmpeg that comes with Podrace can (Tools/podrace/ffmpeg/podrace_ring.c):
    /// it is only told which slot to read. `copies`: it makes a copy of each picture first, for an encoder
    /// that keeps pictures for longer than a game has slots to spare.
    Memory { copies: bool },
    /// From the memory too, but an NVIDIA card fetches the pictures from there itself. Its encoder otherwise
    /// has the processor copy each one, into memory that is slow to write.
    Card,
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

/// Every encoder worth trying, the fastest first. All make H.264, which everything plays.
pub fn encoders() -> Vec<Encoder> {
    // Two seconds between pictures that stand by themselves, so the file is quick to skip around in.
    const COMMON: &str = "-g 120";
    let hardware = |name, args: &str| Encoder {
        name,
        hardware: true,
        args: words(&format!("{args} {COMMON} {COLOUR}")),
        reads: Reads::Pipe,
    };
    let all = vec![
        hardware("NVIDIA", "-c:v h264_nvenc -preset p1 -rc constqp -qp 20"),
        hardware("AMD", "-c:v h264_amf -quality speed -rc cqp -qp_i 20 -qp_p 20 -qp_b 22"),
        hardware("Intel", "-c:v h264_qsv -preset veryfast -global_quality 20"),
        Encoder {
            name: "the processor",
            hardware: false,
            args: words(&format!("-c:v libx264 -preset superfast -crf 18 {COMMON} {COLOUR}")),
            reads: Reads::Pipe,
        },
    ];
    // For measuring one against another: only the encoder of this name, with these words after its own.
    if cfg!(test) {
        let (only, more) = (std::env::var("PODRACE_TEST_VIDEO_ENCODER").ok(), std::env::var("PODRACE_TEST_VIDEO_ENCODER_ARGS").unwrap_or_default());
        let chosen = all.into_iter().filter(|encoder| only.as_ref().is_none_or(|only| only == encoder.name));
        return chosen.map(|encoder| Encoder { args: [encoder.args, words(&more)].concat(), ..encoder }).collect();
    }
    all
}

impl Encoder {
    /// The same encoder for a video that this many games play for at once. A graphics card encodes only so
    /// many pictures a second however many games send them, and NVIDIA's take up to a quarter more of them in the
    /// plainer kind of H.264, for files an eighth larger that look the same. With fewer games the card isn't
    /// what they wait for.
    pub fn for_games(mut self, games: usize, wish: &Wish, maker: Maker) -> Encoder {
        if self.name == "NVIDIA" && games >= enough_for_a_card(wish, maker).min(3) {
            self.args.extend(words("-profile:v baseline"));
        }
        self
    }
}

/// The encoder program: beside Podrace, or the system's.
pub fn find_ffmpeg() -> Option<PathBuf> {
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(name)));
    beside.filter(|path| path.is_file()).or_else(|| {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
    })
}

fn quiet(ffmpeg: &Path) -> Command {
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    crate::background::gives_way(&mut command);
    command
}

/// The games' pictures: NV12 (video_stream.rs), which none of the encoders has to change first.
/// What the games' pictures are, said to FFmpeg about both what it reads and what it writes. Said about the
/// output alone, FFmpeg takes the input for something else and converts every picture, by way of RGB.
const COLOUR: &str = "-color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709";

fn picture_input(command: &mut Command, wish: &Wish, rate: (u32, u32)) {
    command
        .args(["-f", "rawvideo", "-pixel_format", "nv12"])
        .args(words(COLOUR))
        .args(["-video_size", &format!("{}x{}", wish.width, wish.height)])
        .args(["-framerate", &format!("{}/{}", rate.0, rate.1), "-i", "pipe:0"]);
}

/// The same pictures read from the shared memory at `ring`, by an FFmpeg that can (`Reads::Memory` and `Reads::Card`).
fn memory_input(command: &mut Command, wish: &Wish, rate: (u32, u32), ring: &Path, reads: Reads) {
    command
        // It would read pictures ahead to learn what it is told here, and a picture read ahead is a slot kept.
        .args(["-nofind_stream_info", "-f", "podrace_ring"])
        .args(words(COLOUR))
        .args(["-video_size", &format!("{}x{}", wish.width, wish.height)])
        .args(["-framerate", &format!("{}/{}", rate.0, rate.1)])
        .args(match reads {
            Reads::Memory { copies: true } => &["-ring_copy", "1"][..],
            Reads::Card => &["-ring_card", "1"],
            _ => &[],
        })
        .arg("-ring")
        .arg(ring)
        .args(["-i", "pipe:0"]);
}

/// What an encoder that reads from the memory is told: the picture in this slot, for this many frames.
const PICTURE_FOLLOWS: u32 = u32::MAX;

fn tell(mut pipe: &ChildStdin, slot: u32, frames: u32) -> std::io::Result<()> {
    let mut said = [0u8; 8];
    said[..4].copy_from_slice(&slot.to_le_bytes());
    said[4..].copy_from_slice(&frames.to_le_bytes());
    pipe.write_all(&said)
}

/// Whether this FFmpeg reads pictures from shared memory at all.
fn reads_memory(ffmpeg: &Path) -> bool {
    let mut command = quiet(ffmpeg);
    command.arg("-demuxers").stdin(Stdio::null()).stderr(Stdio::null());
    command.output().is_ok_and(|said| String::from_utf8_lossy(&said.stdout).split_whitespace().any(|word| word == "podrace_ring"))
}

/// How long an encoder has to be done with the first of three pictures before it is taken for one that keeps them.
const KEEPS_AFTER: Duration = Duration::from_secs(3);

/// Tries the encoder on a few pictures in shared memory, which says whether it works here at all and how it
/// is to read: None if it doesn't that way. It is told of three and has to give the first back before it
/// hears that no more come. One that doesn't would leave a game without a slot to write in, so it gets copies.
/// `reads`: how it is tried. What a card fetches is a copy already.
fn try_memory(ffmpeg: &Path, encoder: &Encoder, wish: &Wish, reads: Reads) -> Option<Reads> {
    static TRIES: AtomicU64 = AtomicU64::new(0);
    let ring = Ring::create(&format!("try-{}", TRIES.fetch_add(1, Ordering::Relaxed)), wish.width, wish.height)?;
    let mut command = quiet(ffmpeg);
    memory_input(&mut command, wish, (60, 1), ring.path(), reads);
    command.args(&encoder.args).args(["-f", "null", "-"]);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let (stdin, mut stdout) = (child.stdin.take()?, child.stdout.take()?);
    let (freed, frees) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut slot = [0u8; 1];
        while stdout.read_exact(&mut slot).is_ok() && freed.send(slot[0]).is_ok() {}
    });
    let told = (0..3).all(|slot| tell(&stdin, slot, 1).is_ok());
    // If it couldn't start, its output closes and this doesn't wait.
    let soon = told && frees.recv_timeout(KEEPS_AFTER).is_ok();
    drop(stdin);
    let worked = child.wait().is_ok_and(|status| status.success());
    let _ = reader.join();
    let all = usize::from(soon) + frees.try_iter().count() == 3;
    (told && worked && all).then_some(if soon || reads == Reads::Card { reads } else { Reads::Memory { copies: true } })
}

/// The first encoder that works on this computer at this size. It encodes a few black pictures with each.
pub fn choose_encoder(ffmpeg: &Path, wish: &Wish) -> Result<Encoder, String> {
    let black = stream::black(wish.width, wish.height);
    let mut last = String::new();
    // For comparing the ways in a test: "pipe", "memory", or "copy" for the memory with a copy of each picture.
    let only = if cfg!(test) { std::env::var("PODRACE_TEST_VIDEO_READS").ok() } else { None };
    let memory = only.as_deref() != Some("pipe") && reads_memory(ffmpeg);
    for encoder in encoders() {
        // From the memory where that works: it is the quicker way, and shows that the encoder works too.
        let card = only.is_none() && encoder.name == "NVIDIA";
        let ways = [card.then_some(Reads::Card), Some(Reads::Memory { copies: false })].into_iter().flatten();
        if let Some(reads) = ways.filter(|_| memory).find_map(|reads| try_memory(ffmpeg, &encoder, wish, reads)) {
            let reads = if only.as_deref() == Some("copy") { Reads::Memory { copies: true } } else { reads };
            return Ok(Encoder { reads, ..encoder });
        }
        let mut command = quiet(ffmpeg);
        picture_input(&mut command, wish, (60, 1));
        command.args(&encoder.args).args(["-f", "null", "-"]);
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("Couldn't start {}: {e}", ffmpeg.display()))?;
        let mut stdin = child.stdin.take().unwrap();
        let wrote = (0..3).all(|_| stdin.write_all(&black).is_ok());
        drop(stdin);
        let output = child.wait_with_output().map_err(|e| e.to_string())?;
        if wrote && output.status.success() {
            return Ok(encoder);
        }
        last = String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or_default().to_owned();
    }
    Err(format!("No video encoder works here. {last}"))
}

/// The most games that play for one video at once.
pub const MOST_AT_ONCE: usize = 8;

/// How many games play for one video at once on a computer with this many processor threads. A game with its
/// encoder and what carries its pictures keeps about two of them busy, and a third is left for the rest.
pub fn games_at_once(threads: usize) -> usize {
    (threads / 3).clamp(1, MOST_AT_ONCE)
}

/// The same with this much memory free, if that is known: no more games than fit in it, and always one.
pub fn games_that_fit(threads: usize, free: Option<u64>, maker: Maker) -> usize {
    let fit = free.map_or(MOST_AT_ONCE, |free| (free / maker.memory()).min(MOST_AT_ONCE as u64) as usize);
    games_at_once(threads).min(fit.max(1))
}

/// The same for this computer.
pub fn games_here(maker: Maker) -> usize {
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get());
    games_that_fit(threads, free_memory(), maker)
}

/// The memory that programs can still take without pushing others out, in bytes, where the system says.
#[cfg(target_os = "linux")]
fn free_memory() -> Option<u64> {
    available_in(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

#[cfg(windows)]
fn free_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..unsafe { std::mem::zeroed() } };
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullAvailPhys)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn free_memory() -> Option<u64> {
    None
}

/// `MemAvailable` of /proc/meminfo, which is in kB.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn available_in(meminfo: &str) -> Option<u64> {
    let kb = meminfo.lines().find_map(|line| line.strip_prefix("MemAvailable:"))?;
    Some(kb.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()? << 10)
}

/// Start the longest jobs first so a long last recording doesn't leave other workers idle.
/// Only reorder the work queue. Parts are still named and joined in timeline order.
pub fn work_order(costs: impl Iterator<Item = u32>) -> std::collections::VecDeque<usize> {
    let mut jobs: Vec<_> = costs.enumerate().collect();
    jobs.sort_by_key(|&(_, cost)| std::cmp::Reverse(cost));
    jobs.into_iter().map(|(index, _)| index).collect()
}

/// What plays a run for a video, and about how many pictures a second one of it makes where nothing holds it up
/// (docs/pc-measurements.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maker {
    Pc = 500,
    GameCube = 250,
}

impl Maker {
    /// About what one of it takes in memory while it plays for a video: a PC game 380 to 480 MB
    /// (docs/pc-measurements.md), an emulator that draws with Vulkan just under 1 GB.
    fn memory(self) -> u64 {
        match self {
            Maker::Pc => 512 << 20,
            Maker::GameCube => 1 << 30,
        }
    }
}

/// How many games keep a graphics card's encoder busy with pictures of this size, and one more for when another loads.
/// Any after that would only wait for the encoder, each with a game's memory.
fn enough_for_a_card(wish: &Wish, maker: Maker) -> usize {
    // What NVIDIA's takes a second, however large the pictures are.
    const PIXELS: u32 = 1_750_000_000;
    (PIXELS / (wish.width * wish.height)).div_ceil(maker as u32) as usize + 1
}

/// How many videos this encoder makes at the same time here, as far as `wanted` and as far as it helps. A graphics
/// card's driver may allow two or three, and something else may be using them.
pub fn at_once(ffmpeg: &Path, encoder: &Encoder, wish: &Wish, maker: Maker, wanted: usize) -> usize {
    // choose_encoder already proved that one session works.
    let wanted = wanted.clamp(1, MOST_AT_ONCE);
    if wanted == 1 || !encoder.hardware {
        return wanted;
    }
    let wanted = wanted.min(enough_for_a_card(wish, maker));
    let black = stream::black(wish.width, wish.height);
    let started = (0..wanted).filter_map(|_| {
        let mut command = quiet(ffmpeg);
        picture_input(&mut command, wish, (60, 1));
        command.args(&encoder.args).args(["-f", "null", "-"]);
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = command.spawn().ok()?;
        let stdin = child.stdin.take()?;
        Some((child, stdin))
    });
    let mut started: Vec<(Child, ChildStdin)> = started.collect();
    // Each is open before any of them closes.
    let wrote: Vec<bool> = started.iter_mut().map(|(_, stdin)| (0..3).all(|_| stdin.write_all(&black).is_ok())).collect();
    let children: Vec<Child> = started.into_iter().map(|(child, _)| child).collect();
    let worked = children.into_iter().zip(wrote).map(|(mut child, wrote)| child.wait().is_ok_and(|status| status.success()) && wrote);
    worked.filter(|&worked| worked).count().max(1)
}

/// How it went.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Frames written by all parts together.
    Playing(u64),
    /// The parts are being joined.
    Joining,
    Done(Summary),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub out: PathBuf,
    pub frames: u64,
    pub seconds: f64,
    /// How long it took.
    pub took: Duration,
    pub joining: Duration,
    /// A picture stayed for these frames because the game had no new one, and these pictures had no frame.
    pub held: u64,
    pub left: u64,
    /// What it waited for, added up over the parts: the games' next pictures, and the encoders taking them.
    /// Whichever is larger is what a faster computer would have to be faster at.
    pub for_games: Duration,
    pub for_encoders: Duration,
    /// When each part begins in it, in seconds.
    pub starts: Vec<f64>,
}

struct Shared {
    wish: Wish,
    ffmpeg: PathBuf,
    encoder: Encoder,
    dir: PathBuf,
    /// Each part is a recording of its own, timed from its own start. They follow each other with nothing between.
    apart: bool,
    /// Where each part's game leaves its pictures, where the system has shared memory.
    rings: Vec<Option<Ring>>,
    /// The fewest samples of sound that get an encoder of their own when the parts are joined.
    sound_share: u64,
    stop: AtomicBool,
    frames: AtomicU64,
    /// To stop: the encoders, and the games' connections.
    children: Mutex<Vec<Child>>,
    connections: Mutex<Vec<TcpStream>>,
    /// When each part's game was started, and what it said last once it has closed.
    started: Mutex<Vec<Option<Instant>>>,
    gone: Mutex<Vec<Option<String>>>,
    state: Mutex<State>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn fail(&self, why: String) {
        let mut state = self.state.lock().unwrap();
        if !matches!(*state, State::Failed(_) | State::Done(_)) {
            *state = State::Failed(why);
        }
        drop(state);
        self.halt();
        (self.wake)();
    }

    fn halt(&self) {
        self.stop.store(true, Ordering::Release);
        for connection in self.connections.lock().unwrap().drain(..) {
            let _ = connection.shutdown(Shutdown::Both);
        }
        for child in self.children.lock().unwrap().iter_mut() {
            let _ = child.kill();
        }
    }

    fn part(&self, index: usize, ending: &str) -> PathBuf {
        self.dir.join(format!("part-{index}.{ending}"))
    }

    /// Starts an encoder and keeps it where `halt` finds it. `answers`: what it writes is wanted, which is
    /// the slots it has done with when it reads pictures from the shared memory.
    fn encoder(&self, mut command: Command, log: &Path, answers: bool) -> Result<(usize, ChildStdin, Option<ChildStdout>), String> {
        let errors = std::fs::File::create(log).map_err(|e| format!("Couldn't write {}: {e}", log.display()))?;
        command.stdin(Stdio::piped()).stdout(if answers { Stdio::piped() } else { Stdio::null() }).stderr(errors);
        let mut child = command.spawn().map_err(|e| format!("Couldn't start the encoder: {e}"))?;
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take());
        roomy(&stdin);
        let mut children = self.children.lock().unwrap();
        children.push(child);
        Ok((children.len() - 1, stdin, stdout))
    }

    /// Waits for an encoder whose input is closed.
    fn finish_encoder(&self, at: usize, log: &Path) -> Result<(), String> {
        loop {
            match self.children.lock().unwrap()[at].try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {}
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(stopped(log))
    }
}

/// Why a file of the video couldn't be written.
fn unwritten(path: &Path, why: &std::io::Error) -> String {
    match why.kind() {
        std::io::ErrorKind::StorageFull => FULL.into(),
        _ => format!("Couldn't write {}: {why}", path.display()),
    }
}

/// That an encoder stopped by itself, with the last thing it said. Its log is on the video's drive, so a full one
/// may not have taken that.
fn stopped(log: &Path) -> String {
    // More than an encoder writes at once.
    const LITTLE: u64 = 4 << 20;
    let said = std::fs::read_to_string(log).unwrap_or_default();
    let free = log.parent().and_then(crate::sd_cards::space).map(|(_, free)| free);
    if said.contains("No space left on device") || free.is_some_and(|free| free < LITTLE) {
        return FULL.into();
    }
    format!("The encoder stopped. {}", said.lines().last().unwrap_or_default()).trim_end().to_owned()
}

/// Makes the pipe to an encoder hold a megabyte where the system lets a program say so. A picture is several,
/// and through the usual 64 KB the encoder took a fifth fewer of them.
fn roomy(pipe: &ChildStdin) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // Without it the pipe stays as it was.
        unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, 1 << 20) };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pipe;
}

/// Whether pictures of this many bytes that are in shared memory are lent to the encoder's pipe (`lend`): where
/// that can be done, and for pictures large enough to be worth it.
fn lends(pipe: &ChildStdin, picture: u64) -> bool {
    // For comparing the two ways in a test.
    let copies = cfg!(test) && std::env::var_os("PODRACE_TEST_VIDEO_COPY").is_some();
    cfg!(target_os = "linux") && picture >= 1 << 16 && !copies && unread(pipe) == Some(0)
}

/// How many bytes the encoder hasn't read from its pipe yet, where that can be asked.
fn unread(pipe: &ChildStdin) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let mut bytes: libc::c_int = 0;
        (unsafe { libc::ioctl(pipe.as_raw_fd(), libc::FIONREAD, &mut bytes) } == 0).then(|| bytes.max(0) as u64)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pipe;
        None
    }
}

/// Puts a picture that is in shared memory in the pipe to an encoder without copying it: the pipe gets the
/// memory's own pages, and the encoder reads from those. A picture is megabytes, and copying each one in
/// took as long as the encoder took to read it. Until the encoder has read them (`unread`), the game mustn't
/// write there.
#[cfg(target_os = "linux")]
fn lend(pipe: &ChildStdin, mut bytes: &[u8]) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    while !bytes.is_empty() {
        let part = libc::iovec { iov_base: bytes.as_ptr().cast_mut().cast(), iov_len: bytes.len() };
        match unsafe { libc::vmsplice(pipe.as_raw_fd(), &part, 1, 0) } {
            gave if gave > 0 => bytes = &bytes[gave as usize..],
            0 => return Err(std::io::ErrorKind::WriteZero.into()),
            _ => {
                let why = std::io::Error::last_os_error();
                if why.kind() != std::io::ErrorKind::Interrupted {
                    return Err(why);
                }
            }
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn lend(mut pipe: &ChildStdin, bytes: &[u8]) -> std::io::Result<()> {
    pipe.write_all(bytes)
}

/// What one part came to.
struct Part {
    header: Header,
    frames: u64,
    ends_ns: u64,
    held: u64,
    left: u64,
    for_game: Duration,
    for_encoder: Duration,
}

/// A picture on its way to the encoder: read from the socket, or left in a slot of the shared memory.
enum Pixels {
    Read(Vec<u8>),
    Slot(u32),
}

/// What the thread that writes to a part's encoder is told, in the pictures' order.
enum Step {
    /// The picture before it this many times more, then this one.
    Show { pixels: Pixels, repeat_last: u64 },
    /// It has no frame of its own. What it is in is given back in its turn.
    Leave(Pixels),
    /// The last picture this many times more. Nothing comes after it.
    Finish(u64),
    /// The game stopped before the part's end, and so does this.
    Stop,
    /// From an encoder that reads pictures from the shared memory: it has done with a slot, once for each
    /// time it was told of it.
    Freed(u32),
    /// And that it has closed, which before the part's end it did by itself.
    Closed,
}

/// What `write_pictures` did: which encoder it started, if any, and for how long the game had no slot to
/// write in because an encoder that reads from the shared memory hadn't done with any.
struct Wrote {
    encoder: Option<usize>,
    waited: Duration,
}

/// How a part's encoder is given its pictures.
enum Gives {
    /// Written into its pipe. `lends`: those in shared memory are lent to it instead (`lend`).
    Pipe { lends: bool },
    /// Told which slot to read (`Reads::Memory`).
    Slots,
}

/// A picture that is to be written: read from the socket, or in the part's shared memory.
fn pixels<'a>(ring: Option<&'a Ring>, pixels: &'a Pixels) -> std::io::Result<&'a [u8]> {
    match pixels {
        Pixels::Read(bytes) => Ok(bytes),
        // The reader has looked: the slot is one that there is.
        Pixels::Slot(slot) => {
            ring.and_then(|ring| ring.slot(*slot)).ok_or_else(|| std::io::Error::other("the game named a picture that isn't there"))
        }
    }
}

/// Gives an encoder a picture for this many frames. Says how many bytes went into its pipe, and counts in
/// `told` each time it is told of a slot instead.
fn give(gives: &Gives, mut pipe: &ChildStdin, ring: Option<&Ring>, told: &mut [u32], picture: &Pixels, frames: u64) -> std::io::Result<u64> {
    if frames == 0 {
        return Ok(0);
    }
    match (gives, picture) {
        (Gives::Slots, Pixels::Slot(slot)) => {
            told[*slot as usize] += 1;
            tell(pipe, *slot, u32::try_from(frames).unwrap_or(u32::MAX))?;
            Ok(0)
        }
        // One that isn't in the memory follows what says so.
        (Gives::Slots, Pixels::Read(bytes)) => {
            tell(pipe, PICTURE_FOLLOWS, u32::try_from(frames).unwrap_or(u32::MAX)).and_then(|()| pipe.write_all(bytes))?;
            Ok(0)
        }
        (Gives::Pipe { lends }, _) => {
            let bytes = pixels(ring, picture)?;
            for _ in 0..frames {
                match picture {
                    Pixels::Slot(_) if *lends => lend(pipe, bytes),
                    _ => pipe.write_all(bytes),
                }?;
            }
            Ok(bytes.len() as u64 * frames)
        }
    }
}

/// Passes on what an encoder that reads from the shared memory writes: a byte for each slot it has done with.
fn hear(index: usize, mut said: ChildStdout, to: std::sync::mpsc::SyncSender<Step>) -> Result<(), String> {
    let pass = move || {
        let mut slots = [0u8; 16];
        // To its end, also once nobody listens: the encoder is never left writing to nothing.
        while let Ok(count @ 1..) = said.read(&mut slots) {
            for &slot in &slots[..count] {
                let _ = to.send(Step::Freed(u32::from(slot)));
            }
        }
        let _ = to.send(Step::Closed);
    };
    let started = std::thread::Builder::new().name(format!("video-free-{index}")).spawn(pass);
    started.map(|_| ()).map_err(|e| format!("Couldn't start writing the video: {e}"))
}

/// Writes one part's pictures to its encoder, which it starts with the first of them. It runs beside the thread
/// that reads them from the game, so that neither the game nor the encoder waits while the other is served.
/// `heard` leads to `steps` too: what the encoder answers comes that way.
fn write_pictures(
    shared: &Shared,
    index: usize,
    header: Header,
    steps: std::sync::mpsc::Receiver<Step>,
    heard: std::sync::mpsc::SyncSender<Step>,
    spare: std::sync::mpsc::Sender<Vec<u8>>,
    mut game: Option<TcpStream>,
) -> Result<Wrote, String> {
    let ring = shared.rings[index].as_ref();
    // What a picture was in may be written again: by the reader, or by the game once it hears so.
    let mut done = |pixels: Pixels| match pixels {
        // For the reader's next, where it reads them: with shared memory it has no use for one.
        Pixels::Read(bytes) if ring.is_none() => _ = spare.send(bytes),
        Pixels::Read(_) => {}
        Pixels::Slot(slot) => {
            // A game that has sent everything and closed needs no answer.
            if game.as_mut().is_some_and(|game| game.write_all(&[slot as u8]).is_err()) {
                game = None;
            }
        }
    };
    let log = shared.part(index, "log");
    let mut encoder: Option<(usize, ChildStdin)> = None;
    // Its pipe only says that it's gone. Why it stopped is in its log, once it has ended.
    let ungiven = |at: usize, e: std::io::Error| {
        let gone = e.kind() == std::io::ErrorKind::BrokenPipe;
        gone.then(|| shared.finish_encoder(at, &log).err()).flatten().unwrap_or_else(|| format!("Couldn't write the video: {e}"))
    };
    let mut last: Option<Pixels> = None;
    let mut gives = Gives::Pipe { lends: false };
    // `read`: the pictures to give back, in the order they came, which is the order the game counts on. What
    // each waits for depends on how the encoder got it. One that was lent to its pipe has how many bytes the
    // encoder had been `given` when it got that one for the last time, and goes back once the encoder has read
    // that far. One it was told to read from the memory goes back when it has answered as often as it was `told`.
    let mut given = 0u64;
    let mut told = [0u32; crate::video_ring::SLOTS as usize];
    let mut read: std::collections::VecDeque<(Pixels, Option<u64>)> = Default::default();
    let mut waited = Duration::ZERO;
    loop {
        let step = match read.front() {
            // While the encoder still has one to read from its pipe, look again soon: the game may be waiting
            // for that slot, and then nothing else comes.
            Some((_, Some(_))) => match steps.recv_timeout(Duration::from_millis(1)) {
                Ok(step) => Some(step),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            },
            _ => {
                // With every slot here or with the encoder, the game has none to write in until it answers.
                let slots = read.iter().map(|(pixels, _)| pixels).chain(&last).filter(|pixels| matches!(pixels, Pixels::Slot(_))).count();
                let asked = (slots == told.len()).then(Instant::now);
                let Ok(step) = steps.recv() else {
                    break;
                };
                waited += asked.map_or(Duration::ZERO, |asked| asked.elapsed());
                Some(step)
            }
        };
        match step {
            Some(Step::Show { pixels, repeat_last }) => {
                if encoder.is_none() {
                    let mut command = quiet(&shared.ffmpeg);
                    let memory = ring.filter(|_| shared.encoder.reads != Reads::Pipe);
                    match memory {
                        Some(ring) => memory_input(&mut command, &shared.wish, header.rate, ring.path(), shared.encoder.reads),
                        None => picture_input(&mut command, &shared.wish, header.rate),
                    }
                    command
                        .args(&shared.encoder.args)
                        .args(["-video_track_timescale", &header.rate.0.to_string(), "-f", "mp4"])
                        .arg(shared.part(index, "mp4"));
                    let (at, stdin, said) = shared.encoder(command, &log, memory.is_some())?;
                    gives = match said {
                        Some(said) => {
                            hear(index, said, heard.clone())?;
                            Gives::Slots
                        }
                        None => Gives::Pipe { lends: lends(&stdin, stream::picture_bytes(shared.wish.width, shared.wish.height).unwrap_or(0)) },
                    };
                    encoder = Some((at, stdin));
                }
                let (at, stdin) = encoder.as_ref().unwrap();
                // The part's first frames show its first picture, if that one came late.
                given += give(&gives, stdin, ring, &mut told, last.as_ref().unwrap_or(&pixels), repeat_last)
                    .map_err(|e| ungiven(*at, e))?;
                // The one before it has been given for the last time.
                let before_it = given;
                given += give(&gives, stdin, ring, &mut told, &pixels, 1).map_err(|e| ungiven(*at, e))?;
                shared.frames.fetch_add(repeat_last + 1, Ordering::Relaxed);
                if let Some(before) = last.replace(pixels) {
                    let lent = matches!(gives, Gives::Pipe { lends: true }) && matches!(before, Pixels::Slot(_));
                    read.push_back((before, lent.then_some(before_it)));
                }
            }
            // It has no frame of its own, and its slot goes back in its turn: after the one before it, which
            // may be shown again. That one is kept here from now on, so that its slot can go first.
            Some(Step::Leave(left)) => {
                if let Some(Pixels::Slot(slot)) = last {
                    let bytes = pixels(ring, &Pixels::Slot(slot)).map(<[u8]>::to_vec);
                    last = Some(Pixels::Read(bytes.map_err(|e| format!("Couldn't write the video: {e}"))?));
                    read.push_back((Pixels::Slot(slot), matches!(gives, Gives::Pipe { lends: true }).then_some(given)));
                }
                read.push_back((left, None));
            }
            Some(Step::Finish(more)) => {
                if let (Some((at, stdin)), Some(last)) = (&encoder, &last) {
                    give(&gives, stdin, ring, &mut told, last, more).map_err(|e| ungiven(*at, e))?;
                    shared.frames.fetch_add(more, Ordering::Relaxed);
                }
                break;
            }
            Some(Step::Stop) => break,
            Some(Step::Freed(slot)) => {
                if let Some(told) = told.get_mut(slot as usize) {
                    *told = told.saturating_sub(1);
                }
            }
            Some(Step::Closed) => return Err(stopped(&log)),
            None => {}
        }
        while let Some((pixels, at)) = read.front() {
            // If the pipe can't say, all of it may be unread.
            let unread = || encoder.as_ref().and_then(|(_, stdin)| unread(stdin)).unwrap_or(u64::MAX);
            let kept = match pixels {
                Pixels::Slot(slot) if matches!(gives, Gives::Slots) => told[*slot as usize] > 0,
                _ => at.is_some_and(|at| given.saturating_sub(unread()) < at),
            };
            if kept {
                break;
            }
            done(read.pop_front().unwrap().0);
        }
    }
    // Its input closes here, and it writes what it still has.
    Ok(Wrote { encoder: encoder.map(|(at, _)| at), waited })
}

/// Takes one game's pictures and sound until it says the part is over.
fn take_part(shared: &Shared, index: usize, from: TcpStream) -> Result<Part, String> {
    let closed = |e: std::io::Error| format!("The game stopped sending: {e}");
    let answers = from.try_clone().ok();
    let mut from = BufReader::with_capacity(1 << 16, from);
    let header = stream::read_header(&mut from).map_err(closed)?;
    let (mut frames, mut mixer) = (Frames::new(header), Mixer::new(header));
    let sound_path = shared.part(index, "pcm");
    let mut sound = std::fs::File::create(&sound_path).map_err(|e| unwritten(&sound_path, &e))?;
    let log = shared.part(index, "log");
    let full = |e: std::io::Error| unwritten(&sound_path, &e);
    let (mut for_game, mut for_encoder) = (Duration::ZERO, Duration::ZERO);
    // A picture or two wait here for the encoder while the next is read.
    let (steps, taken) = std::sync::mpsc::sync_channel::<Step>(2);
    let (spare, spares) = std::sync::mpsc::channel::<Vec<u8>>();
    let heard = steps.clone();
    let (ends_ns, wrote) = std::thread::scope(|scope| {
        let writer = std::thread::Builder::new()
            .name(format!("video-write-{index}"))
            .spawn_scoped(scope, move || write_pictures(shared, index, header, taken, heard, spare, answers))
            .map_err(|e| format!("Couldn't start writing the video: {e}"))?;
        let mut payload = Vec::new();
        let mut read = || -> Result<u64, String> {
            loop {
                let asked = Instant::now();
                let record = stream::read_record(&mut from, &mut payload).map_err(closed)?;
                for_game += asked.elapsed();
                match record {
                    Record::Picture { ns, width, height, slot } => {
                        if (width, height) != (shared.wish.width, shared.wish.height) {
                            return Err(format!("The game sent pictures of {width} by {height}."));
                        }
                        let pixels = match slot {
                            Some(slot) if shared.rings[index].as_ref().is_some_and(|ring| ring.slot(slot).is_some()) => Pixels::Slot(slot),
                            Some(_) => return Err("The game named a picture that isn't there.".into()),
                            None => Pixels::Read(std::mem::replace(&mut payload, spares.try_recv().unwrap_or_default())),
                        };
                        let placed = frames.place(ns);
                        let step = match placed {
                            Place::Show { repeat_last } => Step::Show { pixels, repeat_last },
                            Place::Leave => Step::Leave(pixels),
                        };
                        let gave = Instant::now();
                        // The writer has stopped, and says why below.
                        if steps.send(step).is_err() {
                            return Ok(ns);
                        }
                        for_encoder += gave.elapsed();
                        if placed != Place::Leave {
                            sound.write_all(&mixer.take(ns)).map_err(full)?;
                        }
                    }
                    Record::Sound { ns, stream, rate } => mixer.sound(stream, ns, rate, &payload),
                    Record::End { ns, whole: true } => {
                        // The game waits to hear that everything arrived before it closes, and the next may wait for it.
                        let _ = from.get_ref().shutdown(std::net::Shutdown::Both);
                        return Ok(ns);
                    }
                    Record::End { .. } => return Err(NOT_AS_RECORDED.into()),
                }
            }
        };
        let ends_ns = read();
        // The part's end, or that it has none. The writer is told either way: what its encoder answers comes
        // to it as these do, so this closing isn't the end of them.
        let _ = steps.send(match ends_ns {
            Ok(ends_ns) => Step::Finish(frames.finish(ends_ns)),
            Err(_) => Step::Stop,
        });
        drop(steps);
        let wrote = writer.join().unwrap_or_else(|_| Err("The video stopped unexpectedly.".into()));
        // What went wrong first: the encoder's reason, if the reader only stopped because of it.
        wrote.and_then(|wrote| Ok::<_, String>((ends_ns?, wrote)))
    })?;
    let Some(at) = wrote.encoder else {
        return Err("The game sent no pictures.".into());
    };
    // While the game had no slot to write in, it was the encoder that was waited for.
    let (for_game, for_encoder) = (for_game.saturating_sub(wrote.waited), for_encoder + wrote.waited);
    sound.write_all(&mixer.finish(ends_ns)).map_err(full)?;
    sound.flush().map_err(full)?;
    shared.finish_encoder(at, &log)?;
    debug_assert_eq!(mixer.count(), stream::sample_at(ends_ns) - stream::sample_at(header.begins_ns));
    Ok(Part {
        header,
        frames: frames.count_from(header),
        ends_ns,
        held: frames.held,
        left: frames.left,
        for_game,
        for_encoder,
    })
}

/// A game's connection, unless the video is stopped first or the game never comes.
fn accept(shared: &Shared, index: usize, listener: &TcpListener) -> Result<TcpStream, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return Err("Stopped.".into());
        }
        match listener.accept() {
            Ok((connection, _)) => {
                connection.set_nonblocking(false).map_err(|e| e.to_string())?;
                // Each slot given back is a byte, and the game may be waiting for it: none waits to be sent with more.
                let _ = connection.set_nodelay(true);
                if let Ok(copy) = connection.try_clone() {
                    shared.connections.lock().unwrap().push(copy);
                }
                return Ok(connection);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(format!("The game couldn't connect: {e}")),
        }
        // Only now: a game that connected and closed at once is still waiting above.
        if let Some(said) = &shared.gone.lock().unwrap()[index] {
            return Err(format!("The game closed before it showed anything. {said}").trim_end().to_owned());
        }
        if shared.started.lock().unwrap()[index].is_some_and(|began| began.elapsed() > STARTING) {
            return Err("The game didn't start.".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A path as the encoder's list of files wants it.
fn listed(path: &Path) -> String {
    format!("file '{}'\n", path.display().to_string().replace('\'', "'\\''"))
}

/// The frames and the samples between two parts, while the game was closed. None for parts of one game's
/// playing, which go on exactly where the one before ended.
fn gap(before: &Part, after: &Part) -> Result<(u64, u64), String> {
    let (ends, begins, rate) = (before.ends_ns, after.header.begins_ns, after.header.rate);
    if begins < ends || rate != before.header.rate {
        return Err(format!("Two parts of the run don't fit: one ends at {ends} and the next begins at {begins}."));
    }
    Ok((stream::frame_at(begins, rate) - stream::frame_at(ends, rate), stream::sample_at(begins) - stream::sample_at(ends)))
}

/// Encodes black pictures as a part of their own, the same way as the games' pictures so that they join.
fn black(shared: &Shared, index: usize, frames: u64, rate: (u32, u32)) -> Result<PathBuf, String> {
    let (path, log) = (shared.dir.join(format!("gap-{index}.mp4")), shared.dir.join(format!("gap-{index}.log")));
    let mut command = quiet(&shared.ffmpeg);
    picture_input(&mut command, &shared.wish, rate);
    command.args(&shared.encoder.args).args(["-video_track_timescale", &rate.0.to_string(), "-f", "mp4"]).arg(&path);
    let (at, mut stdin, _) = shared.encoder(command, &log, false)?;
    let picture = stream::black(shared.wish.width, shared.wish.height);
    for _ in 0..frames {
        if stdin.write_all(&picture).is_err() {
            break;
        }
    }
    drop(stdin);
    shared.finish_encoder(at, &log)?;
    Ok(path)
}

/// The samples in one of the encoded sound's frames.
const SOUND_FRAME: u64 = 1024;
/// The fewest samples of sound that get an encoder of their own when the parts are joined: half a minute.
const SOUND_SHARE: u64 = 30 * stream::SOUND_RATE;
/// How many frames of the sound around its share an encoder is given too, before it and after it. Its frames
/// overlap, and it listens ahead and remembers, so that its first and last frames come out as those of an
/// encoder that had been given everything.
const SOUND_LEAD: u64 = 8;
const SOUND_TAIL: u64 = 4;

/// A run's sound in order: silence for as long as the game was closed before a part, then that part's.
struct Sound {
    /// Each with its samples, and its file if it isn't silence.
    pieces: Vec<(u64, Option<PathBuf>)>,
}

impl Sound {
    fn samples(&self) -> u64 {
        self.pieces.iter().map(|(samples, _)| samples).sum()
    }

    /// Writes the samples from `from` to before `to`, as 16-bit stereo. Before the run and after it there is
    /// silence. Gives up quietly when `out` closes: its encoder says why.
    fn write(&self, from: u64, to: u64, out: &mut impl Write) -> Result<(), String> {
        let quiet = vec![0u8; 1 << 16];
        let silence = |samples: u64, out: &mut dyn Write| {
            let mut left = samples as usize * 4;
            while left > 0 && out.write_all(&quiet[..left.min(quiet.len())]).is_ok() {
                left -= left.min(quiet.len());
            }
        };
        let mut block = vec![0u8; 1 << 20];
        let mut begins = 0;
        for (samples, path) in &self.pieces {
            let (first, end) = (from.max(begins), to.min(begins + samples));
            begins += samples;
            if first >= end {
                continue;
            }
            let Some(path) = path else {
                silence(end - first, out);
                continue;
            };
            let unread = |e: std::io::Error| format!("Couldn't read {}: {e}", path.display());
            let mut file = std::fs::File::open(path).map_err(unread)?;
            std::io::Seek::seek(&mut file, std::io::SeekFrom::Start((first - (begins - samples)) * 4)).map_err(unread)?;
            let mut left = (end - first) as usize * 4;
            while left > 0 {
                let got = file.read(&mut block[..left.min(1 << 20)]).map_err(unread)?;
                if got == 0 || out.write_all(&block[..got]).is_err() {
                    break;
                }
                left -= got;
            }
            // A file that is short of what its part counted is silent from there.
            silence(left as u64 / 4, out);
        }
        silence(to.saturating_sub(begins.max(from)), out);
        Ok(())
    }
}

/// The frames of encoded sound in a file of them, each with its seven or nine bytes of header.
fn sound_frames(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    let (mut frames, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        let head = bytes.get(at..at + 7)?;
        let length = (usize::from(head[3] & 3) << 11) | (usize::from(head[4]) << 3) | usize::from(head[5] >> 5);
        if head[0] != 0xff || head[1] & 0xf0 != 0xf0 || length < 7 {
            return None;
        }
        frames.push(bytes.get(at..at + length)?);
        at += length;
    }
    Some(frames)
}

/// How many sounds were encoded in shares, for a test to tell that from one encoder taking it all.
#[cfg(test)]
static SOUNDS_IN_SHARES: AtomicU64 = AtomicU64::new(0);

/// Encodes a long run's sound with several encoders at once, each a share of it, and puts their frames in one
/// file. One encoder takes a second for every minute or so of sound, which for an hour is as long as everything
/// else. Gives back that file, or None for sound that one encoder is to take.
fn encode_sound(shared: &Shared, sound: &Sound) -> Result<Option<PathBuf>, String> {
    let frames = sound.samples().div_ceil(SOUND_FRAME);
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get()) as u64;
    let shares = threads.min(sound.samples() / shared.sound_share.max(SOUND_FRAME));
    if shares < 2 {
        return Ok(None);
    }
    let edge = |share: u64| frames * share / shares;
    let encoded: Vec<Result<Vec<u8>, String>> = std::thread::scope(|scope| {
        let encoders: Vec<_> = (0..shares)
            .map(|share| {
                scope.spawn(move || {
                    let (path, log) = (shared.dir.join(format!("sound-{share}.aac")), shared.dir.join(format!("sound-{share}.log")));
                    let mut command = quiet(&shared.ffmpeg);
                    command
                        .args(["-f", "s16le", "-ar", &stream::SOUND_RATE.to_string(), "-ac", "2", "-i", "pipe:0"])
                        .args(["-c:a", "aac", "-b:a", "192k", "-f", "adts"])
                        .arg(&path);
                    let (at, mut stdin, _) = shared.encoder(command, &log, false)?;
                    // The first has nothing before it, and begins as one encoder of everything would.
                    let lead = SOUND_LEAD.min(edge(share));
                    sound.write((edge(share) - lead) * SOUND_FRAME, (edge(share + 1) + SOUND_TAIL) * SOUND_FRAME, &mut stdin)?;
                    drop(stdin);
                    shared.finish_encoder(at, &log)?;
                    let bytes = std::fs::read(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
                    let _ = std::fs::remove_file(&path);
                    // An encoder's first frame is what it starts up with, before any of the sound.
                    let (skip, take) = if share == 0 { (0, edge(1) + 1) } else { (lead + 1, edge(share + 1) - edge(share)) };
                    let all = sound_frames(&bytes).filter(|all| all.len() as u64 >= skip + take);
                    let all = all.ok_or("The sound's encoder wrote too little.")?;
                    Ok(all[skip as usize..(skip + take) as usize].concat())
                })
            })
            .collect();
        encoders.into_iter().map(|encoder| encoder.join().unwrap_or_else(|_| Err("The sound stopped unexpectedly.".into()))).collect()
    });
    let path = shared.dir.join("sound.aac");
    let mut file = std::fs::File::create(&path).map_err(|e| unwritten(&path, &e))?;
    for share in encoded {
        file.write_all(&share?).map_err(|e| unwritten(&path, &e))?;
    }
    Ok(Some(path))
}

/// Joins the parts' pictures as they are and encodes the sound beside them. Gives back the frames it added
/// between parts.
/// How many black pictures that took, and the picture that each part begins with.
fn join(shared: &Shared, parts: &[Part]) -> Result<(u64, Vec<u64>), String> {
    let list = shared.dir.join("parts.txt");
    let (mut names, mut sound, mut added) = (String::new(), Sound { pieces: Vec::new() }, 0);
    let (mut starts, mut pictures) = (Vec::new(), 0);
    for (index, part) in parts.iter().enumerate() {
        if part.header.rate != parts[0].header.rate {
            return Err("Two parts of the run don't fit: they have different numbers of pictures a second.".into());
        }
        let (frames, samples) = if index > 0 && !shared.apart { gap(&parts[index - 1], part)? } else { (0, 0) };
        if frames > 0 {
            names += &listed(&black(shared, index, frames, part.header.rate)?);
            added += frames;
        }
        starts.push(pictures + frames);
        pictures += frames + part.frames;
        sound.pieces.push((samples, None));
        let path = shared.part(index, "pcm");
        let length = std::fs::metadata(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?.len();
        sound.pieces.push((length / 4, Some(path)));
        names += &listed(&shared.part(index, "mp4"));
    }
    std::fs::write(&list, names).map_err(|e| unwritten(&list, &e))?;
    let whole = shared.dir.join("whole.mp4");
    let log = shared.dir.join("join.log");
    // The file's index goes at its front, so that a player can begin before it has all of it. It takes at most 41
    // bytes for a picture and 24 for a frame of the sound, of which there are fewer, and a few thousand for the rest.
    let room = (parts.iter().map(|part| part.frames).sum::<u64>() + added + 1024) * 64;
    let mux = |encoded: Option<&Path>| -> Result<(), String> {
        let mut command = quiet(&shared.ffmpeg);
        command.args(["-f", "concat", "-safe", "0", "-i"]).arg(&list);
        match encoded {
            Some(encoded) => {
                // Its first frame is the encoder starting up, which a player leaves out when it is told that
                // the sound begins that much before the pictures.
                let before = format!("-{:.6}", SOUND_FRAME as f64 / stream::SOUND_RATE as f64);
                command.args(["-itsoffset", &before, "-f", "aac", "-i"]).arg(encoded);
                command.args(["-map", "0:v", "-map", "1:a", "-c", "copy", "-moov_size", &room.to_string()]);
            }
            None => {
                command.args(["-f", "s16le", "-ar", &stream::SOUND_RATE.to_string(), "-ac", "2", "-i", "pipe:0"]);
                command.args(["-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k"]);
                // It's moved there afterwards, which writes the whole file once more.
                command.args(["-movflags", "+faststart"]);
            }
        }
        command.args(["-f", "mp4"]).arg(&whole);
        let (at, mut stdin, _) = shared.encoder(command, &log, false)?;
        if encoded.is_none() {
            sound.write(0, sound.samples(), &mut stdin)?;
        }
        drop(stdin);
        shared.finish_encoder(at, &log)
    };
    // If the encoders can't share it, or this FFmpeg can't write their frames or read them back, one takes
    // it all, as it did before there were shares.
    let stopped = || shared.stop.load(Ordering::Acquire);
    let encoded = encode_sound(shared, &sound).unwrap_or(None).filter(|_| !stopped());
    let shared_sound = encoded.as_deref().is_some_and(|encoded| mux(Some(encoded)).is_ok());
    #[cfg(test)]
    SOUNDS_IN_SHARES.fetch_add(u64::from(shared_sound), Ordering::Relaxed);
    if !shared_sound {
        if stopped() {
            return Err("Stopped.".into());
        }
        mux(None)?;
    }
    std::fs::rename(&whole, &shared.wish.out).map_err(|e| unwritten(&shared.wish.out, &e))?;
    Ok((added, starts))
}

/// Prefix of the temporary working folder created beside an exported video.
const WORK_PREFIX: &str = ".podrace-video-";
/// Subfolder in Podrace's data directory where active export working folders are remembered.
const WORK_DIR: &str = "video-work";

#[derive(serde::Serialize, serde::Deserialize)]
struct Remembered {
    path: PathBuf,
    /// On Unix, the device ID of the folder's filesystem when created, so an unmounted mountpoint
    /// is told apart from a folder that was already deleted.
    #[serde(default)]
    #[cfg_attr(not(unix), allow(dead_code))]
    dev: Option<u64>,
}

/// Record of an active export's working folder in Podrace's data directory. The lock on `record`
/// stays held until the export finishes or the process ends, so another Podrace won't delete it.
struct WorkRecord {
    record: PathBuf,
    folder: PathBuf,
    lock: Option<std::fs::File>,
}

fn remember_work(data: &Path, dir: &Path) -> Option<WorkRecord> {
    let folder = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let work = data.join(WORK_DIR);
    std::fs::create_dir_all(&work).ok()?;
    let (record, mut file) = (0..16).find_map(|_| {
        let path = work.join(format!("{:016x}.json", fastrand::u64(..)));
        let file = std::fs::File::options().read(true).write(true).create_new(true).open(&path).ok()?;
        Some((path, file))
    })?;
    if file.try_lock().is_err() {
        drop(file);
        let _ = std::fs::remove_file(&record);
        return None;
    }
    #[cfg(unix)]
    let dev = {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(&folder).ok().map(|meta| meta.dev())
    };
    #[cfg(not(unix))]
    let dev = None;
    let Ok(bytes) = serde_json::to_vec(&Remembered { path: folder.clone(), dev }) else {
        drop(file);
        let _ = std::fs::remove_file(&record);
        return None;
    };
    if file.write_all(&bytes).is_err() {
        drop(file);
        let _ = std::fs::remove_file(&record);
        return None;
    }
    let _ = file.flush();
    Some(WorkRecord { record, folder, lock: Some(file) })
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Whether the drive and parent folder of a remembered export are present, so a missing working
/// folder means it was already deleted rather than on an unplugged drive.
fn drive_present(remembered: &Remembered) -> bool {
    let Some(parent) = remembered.path.parent() else {
        return false;
    };
    let Ok(meta) = std::fs::metadata(parent) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    #[cfg(unix)]
    if let Some(dev) = remembered.dev {
        use std::os::unix::fs::MetadataExt;
        if meta.dev() != dev {
            return false;
        }
    }
    true
}

fn clean_up_record(record_path: &Path) {
    if record_path.extension().and_then(|e| e.to_str()) != Some("json") {
        return;
    }
    let Ok(mut file) = std::fs::File::options().read(true).write(true).open(record_path) else {
        return;
    };
    // Still held by a running export (or lockable state couldn't be confirmed): leave alone.
    if file.try_lock().is_err() {
        return;
    }
    let mut text = String::new();
    let remembered: Remembered = match file.read_to_string(&mut text).ok().and_then(|_| serde_json::from_str(&text).ok()) {
        Some(remembered) => remembered,
        None => {
            drop(file);
            let _ = std::fs::remove_file(record_path);
            return;
        }
    };
    let valid_name = remembered
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(WORK_PREFIX));
    if !valid_name {
        drop(file);
        let _ = std::fs::remove_file(record_path);
        return;
    }
    match std::fs::symlink_metadata(&remembered.path) {
        Ok(meta) => {
            if is_link(&meta) || !meta.file_type().is_dir() {
                drop(file);
                let _ = std::fs::remove_file(record_path);
                return;
            }
            match std::fs::remove_dir_all(&remembered.path) {
                Ok(()) => {
                    drop(file);
                    let _ = std::fs::remove_file(record_path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    drop(file);
                    let _ = std::fs::remove_file(record_path);
                }
                Err(_) => {}
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if drive_present(&remembered) {
                drop(file);
                let _ = std::fs::remove_file(record_path);
            }
        }
        Err(_) => {}
    }
}

/// Removes working folders left beside videos by exports that were cut off. Only remembered
/// folders in `data` with `.podrace-video-` names, that aren't links and aren't running in another
/// Podrace, are removed. Folders on drives that aren't plugged in are tried again at a later start.
pub fn clean_up(data: &Path) {
    let Ok(entries) = std::fs::read_dir(data.join(WORK_DIR)) else {
        return;
    };
    for entry in entries.flatten() {
        clean_up_record(&entry.path());
    }
}

/// A video being made. Dropping it stops the work and removes what was written so far.
pub struct Job {
    shared: Arc<Shared>,
    ports: Vec<u16>,
    dir: Option<tempfile::TempDir>,
    record: Option<WorkRecord>,
}

impl Job {
    /// Waits for `parts` games, which are to be started with `ports` after this. `wake` is called when
    /// `state` has something new.
    pub fn start(
        data: &Path,
        ffmpeg: PathBuf,
        encoder: Encoder,
        wish: Wish,
        parts: usize,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Job, String> {
        Self::begin(data, ffmpeg, encoder, wish, parts, false, SOUND_SHARE, wake)
    }

    /// The same for a run whose parts are recordings of their own, such as a combined GameCube run: each is
    /// timed from its own start, and the video has them one after the other with nothing between.
    pub fn start_apart(
        data: &Path,
        ffmpeg: PathBuf,
        encoder: Encoder,
        wish: Wish,
        parts: usize,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Job, String> {
        Self::begin(data, ffmpeg, encoder, wish, parts, true, SOUND_SHARE, wake)
    }

    fn begin(
        data: &Path,
        ffmpeg: PathBuf,
        encoder: Encoder,
        wish: Wish,
        parts: usize,
        apart: bool,
        sound_share: u64,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Job, String> {
        let folder = wish.out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let dir = tempfile::Builder::new()
            .prefix(WORK_PREFIX)
            .tempdir_in(folder)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::StorageFull => FULL.into(),
                _ => format!("Couldn't write in {}: {e}", folder.display()),
            })?;
        let listeners: Vec<TcpListener> = (0..parts.max(1))
            .map(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
            .collect::<Result<_, _>>()
            .map_err(|e| format!("Couldn't listen for the game: {e}"))?;
        let ports = listeners
            .iter()
            .map(|l| l.local_addr().map(|a| a.port()))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        let record = remember_work(data, dir.path());
        static VIDEOS: AtomicU64 = AtomicU64::new(0);
        let video = VIDEOS.fetch_add(1, Ordering::Relaxed);
        let rings = (0..listeners.len()).map(|part| Ring::create(&format!("{video}-{part}"), wish.width, wish.height)).collect();
        let shared = Arc::new(Shared {
            wish,
            ffmpeg,
            encoder,
            dir: dir.path().to_owned(),
            apart,
            rings,
            sound_share,
            stop: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            children: Mutex::default(),
            connections: Mutex::default(),
            started: Mutex::new(vec![None; listeners.len()]),
            gone: Mutex::new(vec![None; listeners.len()]),
            state: Mutex::new(State::Playing(0)),
            wake: Box::new(wake),
        });
        let work = shared.clone();
        std::thread::spawn(move || {
            let began = Instant::now();
            let takers: Vec<_> = listeners
                .into_iter()
                .enumerate()
                .map(|(index, listener)| {
                    let shared = work.clone();
                    let take = move || {
                        let part = accept(&shared, index, &listener).and_then(|from| take_part(&shared, index, from));
                        if let Err(why) = &part {
                            shared.fail(why.clone());
                        }
                        part
                    };
                    std::thread::Builder::new().name(format!("video-read-{index}")).spawn(take).expect("a thread")
                })
                .collect();
            let parts: Result<Vec<Part>, String> = takers
                .into_iter()
                .map(|taker| taker.join().unwrap_or_else(|_| Err("The video stopped unexpectedly.".into())))
                .collect();
            let result = parts.and_then(|parts| {
                *work.state.lock().unwrap() = State::Joining;
                (work.wake)();
                let rate = parts[0].header.rate;
                let joining = Instant::now();
                let (added, starts) = join(&work, &parts)?;
                let frames = parts.iter().map(|p| p.frames).sum::<u64>() + added;
                let seconds = |frames: u64| frames as f64 * f64::from(rate.1) / f64::from(rate.0);
                Ok(Summary {
                    out: work.wish.out.clone(),
                    frames,
                    seconds: seconds(frames),
                    starts: starts.into_iter().map(seconds).collect(),
                    took: began.elapsed(),
                    joining: joining.elapsed(),
                    held: parts.iter().map(|p| p.held).sum(),
                    left: parts.iter().map(|p| p.left).sum(),
                    for_games: parts.iter().map(|p| p.for_game).sum(),
                    for_encoders: parts.iter().map(|p| p.for_encoder).sum(),
                })
            });
            match result {
                Ok(summary) => {
                    *work.state.lock().unwrap() = State::Done(summary);
                    (work.wake)();
                }
                Err(why) => work.fail(why),
            }
        });
        Ok(Job { shared, ports, dir: Some(dir), record })
    }

    /// Where each part's game sends to (`PODRACE_VIDEO`).
    #[cfg(test)]
    pub fn ports(&self) -> &[u16] {
        &self.ports
    }

    /// What a game needs to be told: where to send, at which size, and after an `@` the memory to leave its
    /// pictures in, if there is such (`env_parts`).
    pub fn env(&self, part: usize) -> String {
        let to = format!("{}:{}x{}", self.ports[part], self.shared.wish.width, self.shared.wish.height);
        match self.shared.rings[part].as_ref().and_then(|ring| ring.path().to_str()) {
            Some(ring) => format!("{to}@{ring}"),
            None => to,
        }
    }

    pub fn encoder_name(&self) -> &'static str {
        self.shared.encoder.name
    }

    pub fn state(&self) -> State {
        match &*self.shared.state.lock().unwrap() {
            State::Playing(_) => State::Playing(self.shared.frames.load(Ordering::Relaxed)),
            other => other.clone(),
        }
    }

    /// For whoever starts the games, to say how they are doing.
    pub fn games(&self) -> Games {
        Games(self.shared.clone())
    }
}

/// `Job::env`'s answer as what a game's `PODRACE_VIDEO` is, and its `PODRACE_VIDEO_RING` if it gets one.
pub fn env_parts(to: &str) -> (&str, Option<&Path>) {
    match to.split_once('@') {
        Some((to, ring)) => (to, Some(Path::new(ring))),
        None => (to, None),
    }
}

/// Tells a video about its parts' games, so that it doesn't wait for one that never connects. One that did
/// connect is known by its connection.
#[derive(Clone)]
pub struct Games(Arc<Shared>);

impl Games {
    /// The part's game was started. It has `STARTING` to connect.
    pub fn started(&self, part: usize) {
        if let Some(started) = self.0.started.lock().unwrap().get_mut(part) {
            *started = Some(Instant::now());
        }
    }

    /// It has closed. `said`: the last thing the game reported, if anything.
    pub fn closed(&self, part: usize, said: &str) {
        if let Some(gone) = self.0.gone.lock().unwrap().get_mut(part) {
            *gone = Some(said.to_owned());
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.shared.halt();
        for child in self.shared.children.lock().unwrap().iter_mut() {
            let _ = child.wait();
        }
        let removed = self.dir.take().is_none_or(|dir| dir.close().is_ok());
        if let Some(mut record) = self.record.take() {
            record.lock.take();
            if removed || !record.folder.exists() {
                let _ = std::fs::remove_file(&record.record);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game: `frames` pictures at 60 a second from `begins_ns`, each of one colour, and a tone.
    fn play(port: u16, wish: &Wish, begins_ns: u64, frames: u64, whole: bool) {
        let mut to = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let mut bytes = b"PODV".to_vec();
        for n in [stream::VERSION, 60, 1] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        bytes.extend_from_slice(&begins_ns.to_le_bytes());
        let record = |kind: u8, tag: u8, ns: u64, lead: [u32; 2], rest: &[u8]| {
            let mut bytes = vec![kind, tag, 0, 0];
            let size = if kind == 3 { 0 } else { 8 + rest.len() as u32 };
            bytes.extend_from_slice(&size.to_le_bytes());
            bytes.extend_from_slice(&ns.to_le_bytes());
            if kind != 3 {
                bytes.extend_from_slice(&lead[0].to_le_bytes());
                bytes.extend_from_slice(&lead[1].to_le_bytes());
                bytes.extend_from_slice(rest);
            }
            bytes
        };
        let first = stream::frame_at(begins_ns, (60, 1));
        for n in 0..frames {
            let ns = begins_ns + n * 1_000_000_000 / 60;
            let shade = ((first + n) % 200) as u8 + 20;
            // That grey, in the range that video has.
            let mut picture = stream::black(wish.width, wish.height);
            picture[..(wish.width * wish.height) as usize].fill(16 + ((u32::from(shade) * 219 + 127) / 255) as u8);
            bytes.extend(record(1, 2, ns, [wish.width, wish.height], &picture));
            let tone: Vec<u8> = (0..800u64)
                .flat_map(|i| {
                    let at = (stream::sample_at(ns) + i) as f64 / 48_000.0;
                    let v = (6000.0 * (at * 440.0 * std::f64::consts::TAU).sin()) as i16;
                    [v.to_le_bytes(), v.to_le_bytes()].concat()
                })
                .collect();
            bytes.extend(record(2, 0, ns, [48_000, 1], &tone));
        }
        bytes.extend(record(3, u8::from(!whole), begins_ns + frames * 1_000_000_000 / 60, [0; 2], &[]));
        to.write_all(&bytes).unwrap();
    }

    /// The same game with its pictures left in the shared memory, as `PODRACE_VIDEO_RING` asks: it writes each
    /// one in the next slot, names the slot, and waits for one to be given back when all are in use.
    fn play_shared(job: &Job, part: usize, wish: &Wish, begins_ns: u64, frames: u64) {
        let to = job.env(part);
        let (to, ring) = env_parts(&to);
        let ring = ring.expect("shared memory").to_owned();
        let port: u16 = to.split(':').next().unwrap().parse().unwrap();
        let mut to = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let mut ring = std::fs::OpenOptions::new().write(true).open(ring).unwrap();
        let bytes = stream::picture_bytes(wish.width, wish.height).unwrap();
        let slots = ring.metadata().unwrap().len() / bytes;
        assert_eq!(slots, u64::from(crate::video_ring::SLOTS));
        let mut hello = b"PODV".to_vec();
        for n in [stream::VERSION, 60, 1] {
            hello.extend_from_slice(&n.to_le_bytes());
        }
        hello.extend_from_slice(&begins_ns.to_le_bytes());
        to.write_all(&hello).unwrap();
        let first = stream::frame_at(begins_ns, (60, 1));
        let (mut sent, mut back) = (0u64, 0u64);
        let mut send = |ns: u64, shade: u8| {
            while sent - back >= slots {
                let mut given = [0u8; 1];
                to.read_exact(&mut given).unwrap();
                back += 1;
            }
            let mut picture = stream::black(wish.width, wish.height);
            picture[..(wish.width * wish.height) as usize].fill(16 + ((u32::from(shade) * 219 + 127) / 255) as u8);
            std::io::Seek::seek(&mut ring, std::io::SeekFrom::Start(sent % slots * bytes)).unwrap();
            ring.write_all(&picture).unwrap();
            let mut record = vec![1u8, 3, 0, 0];
            record.extend_from_slice(&12u32.to_le_bytes());
            record.extend_from_slice(&ns.to_le_bytes());
            for n in [wish.width, wish.height, (sent % slots) as u32] {
                record.extend_from_slice(&n.to_le_bytes());
            }
            to.write_all(&record).unwrap();
            sent += 1;
        };
        for n in 0..frames {
            let ns = begins_ns + n * 1_000_000_000 / 60;
            // Every tenth frame has no picture, and shows the one before it again.
            if n % 10 == 5 {
                continue;
            }
            send(ns, ((first + n) % 200) as u8 + 20);
            // And some pictures come twice in a frame. The second, all white, is left out.
            if n % 10 == 4 || n % 10 == 8 {
                send(ns, 255);
            }
        }
        let mut end = vec![3u8, 0, 0, 0];
        end.extend_from_slice(&0u32.to_le_bytes());
        end.extend_from_slice(&(begins_ns + frames * 1_000_000_000 / 60).to_le_bytes());
        to.write_all(&end).unwrap();
        // As the games do: closing with slots given back and unread could take the end away with them.
        let _ = to.shutdown(std::net::Shutdown::Write);
        let _ = to.read_to_end(&mut Vec::new());
    }

    /// Pictures that a game leaves in the shared memory come out as the ones it sends: every frame, in order,
    /// with the frames that show a picture again and without the pictures that have no frame. The game gets
    /// every slot back, or it would stop after the first few, and none while its picture may still be shown.
    #[test]
    fn pictures_left_in_shared_memory_become_the_video() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let sizes = [(64, 48), (854, 480)];
        for ((width, height), encoder) in sizes.into_iter().flat_map(|size| ways(&maker(&ffmpeg), size).into_iter().map(move |way| (size, way))) {
            let reads = encoder.reads;
            let dir = tempfile::tempdir().unwrap();
            let data = tempfile::tempdir().unwrap();
            let wish = Wish { out: dir.path().join("run.mp4"), width, height };
            let job = Job::start(data.path(), maker(&ffmpeg), encoder, wish.clone(), 2, || {}).unwrap();
            if env_parts(&job.env(0)).1.is_none() {
                eprintln!("no shared memory here: skipped");
                return;
            }
            // One part through the memory and one through the socket, as a game that couldn't open it sends.
            play_shared(&job, 0, &wish, 0, 90);
            play(job.ports()[1], &wish, 90 * 1_000_000_000 / 60, 30, true);
            let State::Done(summary) = wait(&job) else {
                panic!("{:?}", job.state());
            };
            assert_eq!((summary.frames, summary.held, summary.left), (120, 9, 18));
            let mut command = quiet(&ffmpeg);
            // A corner of each, not the whole scaled down: FFmpeg widens the range twice on that way from this size.
            command.arg("-i").arg(&wish.out).args(["-map", "0:v", "-vf", "crop=2:2:0:0", "-pix_fmt", "gray", "-f", "rawvideo", "-"]);
            let shades = command.stdin(Stdio::null()).output().unwrap().stdout;
            assert_eq!(shades.len(), 120 * 4);
            // The game's first 90 frames: each its own picture, or the one before it where it had none.
            let shown = |n: usize| if n < 90 && n % 10 == 5 { n - 1 } else { n };
            let off = shades.chunks(4).enumerate().map(|(n, s)| (i32::from(s[0]) - (shown(n) as i32 % 200 + 20)).abs()).max();
            assert!(off <= Some(2), "{width} by {height}, {reads:?}: pictures off by {off:?}");
        }
    }

    /// The FFmpeg that comes with Podrace is found to read pictures from the shared memory, with an encoder
    /// that gives each back in time. Any other is given them through its pipe.
    #[test]
    fn an_encoder_reads_from_the_memory_where_its_program_can() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let wish = Wish { out: dir.path().join("run.mp4"), width: 64, height: 48 };
        let can = reads_memory(&maker(&ffmpeg)) && Ring::create("test-can", 64, 48).is_some();
        // Where the test is run to see that way work, it mustn't pass for not having tried.
        assert!(can || std::env::var_os("PODRACE_TEST_VIDEO_MEMORY").is_none(), "this FFmpeg doesn't read from shared memory");
        let memory = Reads::Memory { copies: false };
        assert_eq!(try_memory(&maker(&ffmpeg), &software(), &wish, memory), can.then_some(memory));
        if std::env::var_os("PODRACE_TEST_VIDEO_READS").is_none() {
            let chosen = choose_encoder(&maker(&ffmpeg), &wish).unwrap();
            assert_eq!(chosen.reads != Reads::Pipe, can, "{chosen:?}");
        }
        // One that doesn't work isn't taken for one that keeps its pictures.
        let none = Encoder { args: words("-c:v no_such_encoder"), ..software() };
        let began = Instant::now();
        assert_eq!(try_memory(&maker(&ffmpeg), &none, &wish, memory), None);
        assert!(began.elapsed() < KEEPS_AFTER);
    }

    fn wait(job: &Job) -> State {
        let began = Instant::now();
        loop {
            match job.state() {
                State::Playing(_) | State::Joining if began.elapsed() < Duration::from_secs(120) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                state => return state,
            }
        }
    }

    /// The software encoder, which every build of the program has.
    fn software() -> Encoder {
        encoders().pop().unwrap()
    }

    /// The FFmpeg that makes the tests' videos: the one named, or the one that also checks them. The FFmpeg
    /// that comes with Podrace only makes them, and it alone reads pictures from the shared memory.
    fn maker(checks: &Path) -> PathBuf {
        std::env::var_os("PODRACE_TEST_VIDEO_FFMPEG").map_or_else(|| checks.to_owned(), PathBuf::from)
    }

    /// An encoder for every way that this FFmpeg can be given pictures of this size here. For the one in which an
    /// NVIDIA card fetches them itself, it's that card's.
    fn ways(ffmpeg: &Path, (width, height): (u32, u32)) -> Vec<Encoder> {
        let wish = Wish { out: PathBuf::new(), width, height };
        let card = encoders().into_iter().find(|encoder| encoder.name == "NVIDIA").map(|encoder| Encoder { reads: Reads::Card, ..encoder });
        let card = card.filter(|encoder| reads_memory(ffmpeg) && try_memory(ffmpeg, encoder, &wish, Reads::Card).is_some());
        let memory = [false, true].map(|copies| Encoder { reads: Reads::Memory { copies }, ..software() });
        let memory = memory.into_iter().filter(|_| reads_memory(ffmpeg));
        std::iter::once(software()).chain(memory).chain(card).collect()
    }

    fn probe(ffmpeg: &Path, out: &Path, entries: &str) -> String {
        let probe = ffmpeg.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
        let output = Command::new(probe)
            .args(["-v", "error", "-count_frames", "-show_entries", entries, "-of", "csv=p=0"])
            .arg(out)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).trim().replace('\n', " ")
    }

    /// Two parts of a run, sent by two games at once, become one file with every frame and all the sound.
    /// Needs the encoder program, so it is skipped where there is none.
    #[test]
    fn two_parts_become_one_file() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(data.path(), maker(&ffmpeg), software(), wish.clone(), 2, || {}).unwrap();
        let cut = 90 * 1_000_000_000 / 60;
        let games: Vec<_> = [(0, 0, 90), (1, cut, 150)]
            .into_iter()
            .map(|(part, begins, frames)| {
                let (port, wish) = (job.ports()[part], wish.clone());
                std::thread::spawn(move || play(port, &wish, begins, frames, true))
            })
            .collect();
        for game in games {
            game.join().unwrap();
        }
        let State::Done(summary) = wait(&job) else {
            panic!("{:?}", job.state());
        };
        assert_eq!((summary.frames, summary.held, summary.left), (240, 0, 0));
        assert_eq!(summary.seconds, 4.0);
        let counts = probe(&ffmpeg, &wish.out, "stream=codec_name,nb_read_frames");
        let (pictures, sound) = counts.split_once(' ').unwrap();
        assert_eq!(pictures, "h264,240");
        // Four seconds of sound in frames of 1,024 samples, and what an encoder puts before them.
        let sound: u32 = sound.strip_prefix("aac,").unwrap().parse().unwrap();
        assert!((188..=190).contains(&sound), "{sound} frames of sound");
        // A player has to be told what the colours are, or it guesses, and some guess wrong.
        let colours = probe(&ffmpeg, &wish.out, "stream=color_range,color_space,color_transfer,color_primaries");
        assert!(colours.starts_with("tv,bt709,bt709,bt709"), "{colours}");
        // Every frame is the game's, in order, across the join.
        let decoded = |args: &[&str]| {
            let mut command = quiet(&ffmpeg);
            command.arg("-i").arg(&wish.out).args(args).arg("-");
            command.stdin(Stdio::null()).output().unwrap().stdout
        };
        let shades = decoded(&["-map", "0:v", "-vf", "scale=1:1", "-pix_fmt", "gray", "-f", "rawvideo"]);
        assert_eq!(shades.len(), 240);
        let off = shades.iter().enumerate().map(|(n, s)| (i32::from(*s) - (n as i32 % 200 + 20)).abs()).max();
        assert!(off <= Some(2), "pictures off by {off:?}");
        // And the tone goes through the join unbroken.
        let sound = decoded(&["-map", "0:a", "-f", "s16le"]);
        let heard: Vec<f64> = sound.chunks_exact(4).map(|s| f64::from(i16::from_le_bytes([s[0], s[1]]))).collect();
        assert!(heard.len() >= 191_000, "{} samples", heard.len());
        let worst = (70_000..74_000)
            .map(|i| (heard[i] - 6000.0 * (i as f64 / 48_000.0 * 440.0 * std::f64::consts::TAU).sin()).abs())
            .fold(0.0, f64::max);
        assert!(worst < 300.0, "sound off by {worst} at the join");
        // Nothing is left beside the file.
        drop(job);
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["run.mp4"]);
    }

    /// A long run's sound is encoded a share at a time, by several encoders at once. It comes out as one
    /// encoder's would: every sample at its place, and nothing to hear where two shares meet.
    #[test]
    fn sound_encoded_in_shares_has_no_seams() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        // Shares of a second and a bit, which don't end where the parts do.
        let job = Job::begin(data.path(), maker(&ffmpeg), software(), wish.clone(), 2, false, 50_000, || {}).unwrap();
        let cut = 250 * 1_000_000_000 / 60;
        play(job.ports()[0], &wish, 0, 250, true);
        play(job.ports()[1], &wish, cut, 230, true);
        let State::Done(summary) = wait(&job) else {
            panic!("{:?}", job.state());
        };
        assert_eq!(summary.frames, 480);
        if std::thread::available_parallelism().map_or(1, |threads| threads.get()) < 2 {
            return;
        }
        // An FFmpeg that can write and read the encoders' frames, as the one that comes with Podrace can, did
        // it in shares. Another leaves it to one encoder, which the rest of this passes with as well.
        let formats = |list: &str| String::from_utf8_lossy(&Command::new(maker(&ffmpeg)).args(["-hide_banner", list]).output().unwrap().stdout).into_owned();
        let can = formats("-muxers").lines().any(|line| line.contains(" adts ")) && formats("-demuxers").lines().any(|line| line.contains(" aac "));
        assert_eq!(SOUNDS_IN_SHARES.load(Ordering::Relaxed) > 0, can);
        let counts = probe(&ffmpeg, &wish.out, "stream=codec_name,nb_read_frames");
        // Eight seconds in frames of 1,024 samples. The one before them, which an encoder starts up with, is
        // marked to be left out, as it is in a file that one encoder made.
        assert_eq!(counts, "h264,480 aac,375");
        let mut command = quiet(&ffmpeg);
        command.arg("-i").arg(&wish.out).args(["-map", "0:a", "-f", "s16le", "-"]);
        let sound = command.stdin(Stdio::null()).output().unwrap().stdout;
        let heard: Vec<f64> = sound.chunks_exact(4).map(|s| f64::from(i16::from_le_bytes([s[0], s[1]]))).collect();
        assert!((384_000..=385_024).contains(&heard.len()), "{} samples", heard.len());
        // The tone is where it was sent, to the sample, all the way through.
        let worst = (2_000..382_000)
            .map(|i| (heard[i] - 6000.0 * (i as f64 / 48_000.0 * 440.0 * std::f64::consts::TAU).sin()).abs())
            .fold(0.0, f64::max);
        assert!(worst < 300.0, "sound off by {worst}");
        drop(job);
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["run.mp4"]);
    }

    #[test]
    fn frames_of_sound_are_found_by_their_headers() {
        // Two frames of 9 and 8 bytes, the first with a check after its header.
        let one = [0xff, 0xf0, 0x4c, 0x80, 0x01, 0x3f, 0xfc, 1, 2];
        let two = [0xff, 0xf1, 0x4c, 0x80, 0x01, 0x1f, 0xfc, 3];
        let both = [&one[..], &two[..]].concat();
        assert_eq!(sound_frames(&both), Some(vec![&one[..], &two[..]]));
        assert_eq!(sound_frames(&both[..12]), None);
        assert_eq!(sound_frames(&[0u8; 16]), None);
        assert_eq!(sound_frames(&[]), Some(Vec::new()));
    }

    #[test]
    fn more_processor_threads_get_more_games() {
        assert_eq!([2, 4, 6, 8, 12, 16, 24, 64].map(games_at_once), [1, 1, 2, 2, 4, 5, 8, 8]);
        // No more than fit in the free memory, always one, and as before where the system doesn't say.
        const GB: u64 = 1 << 30;
        let fit = |free, maker| games_that_fit(24, free, maker);
        assert_eq!([None, Some(64 * GB), Some(2 * GB), Some(GB / 4)].map(|free| fit(free, Maker::Pc)), [8, 8, 4, 1]);
        assert_eq!([Some(64 * GB), Some(3 * GB), Some(0)].map(|free| fit(free, Maker::GameCube)), [8, 3, 1]);
        assert_eq!(games_that_fit(6, Some(64 * GB), Maker::Pc), 2);
        assert_eq!(available_in("MemTotal:       32 kB\nMemAvailable:    2048 kB\nCached: 1 kB\n"), Some(2 << 20));
        assert_eq!(available_in("MemTotal: 32 kB\n"), None);
    }

    #[test]
    fn larger_pictures_need_fewer_games_for_a_graphics_card() {
        let sizes = [(960, 720), (1440, 1080), (1920, 1080), (1920, 1440), (2560, 1440), (3840, 2160)];
        let enough = |maker| sizes.map(|(width, height)| enough_for_a_card(&Wish { out: PathBuf::new(), width, height }, maker));
        assert_eq!(enough(Maker::Pc), [7, 4, 3, 3, 2, 2]);
        assert_eq!(enough(Maker::GameCube), [12, 6, 5, 4, 3, 2]);
    }

    #[test]
    fn a_games_place_and_its_shared_memory_are_told_apart() {
        assert_eq!(env_parts("5000:1920x1080"), ("5000:1920x1080", None));
        assert_eq!(env_parts("5000:64x48@/dev/shm/x-1"), ("5000:64x48", Some(Path::new("/dev/shm/x-1"))));
    }

    /// The PC game is closed and started again between the recordings of a run. The video keeps that time.
    #[test]
    fn the_time_between_two_recordings_is_black_and_silent() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(data.path(), maker(&ffmpeg), software(), wish.clone(), 2, || {}).unwrap();
        // The first ends at half a second, and the second begins a tenth of one later.
        play(job.ports()[0], &wish, 0, 30, true);
        play(job.ports()[1], &wish, 600_000_000, 30, true);
        let State::Done(summary) = wait(&job) else {
            panic!("{:?}", job.state());
        };
        assert_eq!((summary.frames, summary.seconds), (66, 1.1));
        let decoded = |args: &[&str]| {
            let mut command = quiet(&ffmpeg);
            command.arg("-i").arg(&wish.out).args(args).arg("-");
            command.stdin(Stdio::null()).output().unwrap().stdout
        };
        let shades = decoded(&["-map", "0:v", "-vf", "scale=1:1", "-pix_fmt", "gray", "-f", "rawvideo"]);
        assert_eq!(shades.len(), 66);
        assert!(shades[30..36].iter().all(|shade| *shade <= 2), "{:?}", &shades[28..38]);
        assert!(shades[29] >= 40 && shades[36] >= 40, "{:?}", &shades[28..38]);
        let sound = decoded(&["-map", "0:a", "-f", "s16le"]);
        let heard: Vec<i32> = sound.chunks_exact(4).map(|s| i32::from(i16::from_le_bytes([s[0], s[1]]))).collect();
        let loudest = |from: usize, to: usize| heard[from..to].iter().map(|s| s.abs()).max().unwrap();
        assert!(loudest(24_500, 28_300) < 300, "the gap has sound: {}", loudest(24_500, 28_300));
        assert!(loudest(20_000, 23_000) > 4000 && loudest(30_000, 33_000) > 4000);
    }

    #[test]
    fn work_starts_with_the_longest_recording_and_keeps_ties_in_order() {
        assert_eq!(work_order([100, 500, 200, 500].into_iter()), [1, 3, 2, 0]);
    }

    #[test]
    fn the_processor_encodes_as_many_videos_at_once_as_asked() {
        let Some(ffmpeg) = find_ffmpeg() else { return };
        let wish = Wish { out: PathBuf::new(), width: 64, height: 48 };
        assert_eq!(at_once(&maker(&ffmpeg), &encoders().pop().unwrap(), &wish, Maker::Pc, 2), 2);
    }

    /// A combined run's recordings each count from their own start. The video has one after the other.
    #[test]
    fn a_replay_that_stops_matching_says_what_can_still_be_saved() {
        // Frame 80,953 is 22:29 in, and a second earlier is still as it was played.
        let said = stopped_matching("Different at frame 80953 (p1-y)", 0);
        assert!(said.contains("after 22:28 in this version") && said.ends_with("end at 22:28."), "{said}");
        // In a later recording of the run, times count from the run's start.
        assert!(stopped_matching("Different at frame 600 (rng)", 216_000).contains("after 1:00:09 "));
        assert!(stopped_matching("Different at frame 30 (rng)", 0).contains("after 0:00 "));
        assert_eq!(stopped_matching("something else", 0), NOT_AS_RECORDED);
    }

    #[test]
    fn recordings_of_their_own_follow_each_other() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start_apart(data.path(), maker(&ffmpeg), software(), wish.clone(), 2, || {}).unwrap();
        for (part, frames) in [(0, 90), (1, 150)] {
            let (port, wish) = (job.ports()[part], wish.clone());
            std::thread::spawn(move || play(port, &wish, 0, frames, true)).join().unwrap();
        }
        let State::Done(summary) = wait(&job) else {
            panic!("{:?}", job.state());
        };
        assert_eq!((summary.frames, summary.seconds, summary.starts), (240, 4.0, vec![0.0, 1.5]));
        assert_eq!(probe(&ffmpeg, &wish.out, "stream=codec_name,nb_read_frames").split_once(' ').unwrap().0, "h264,240");
    }

    #[test]
    fn parts_that_overlap_are_refused() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(data.path(), maker(&ffmpeg), software(), wish.clone(), 2, || {}).unwrap();
        play(job.ports()[0], &wish, 0, 30, true);
        play(job.ports()[1], &wish, 400_000_000, 30, true);
        assert!(matches!(wait(&job), State::Failed(why) if why.contains("don't fit")));
        assert!(!wish.out.exists());
    }

    #[test]
    fn a_replay_that_stopped_matching_gets_no_video() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(data.path(), maker(&ffmpeg), software(), wish.clone(), 1, || {}).unwrap();
        play(job.ports()[0], &wish, 0, 30, false);
        assert_eq!(wait(&job), State::Failed(NOT_AS_RECORDED.into()));
        assert!(!wish.out.exists());
    }

    #[test]
    fn a_game_that_closes_early_fails_the_video() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(data.path(), maker(&ffmpeg), software(), wish.clone(), 1, || {}).unwrap();
        drop(TcpStream::connect((Ipv4Addr::LOCALHOST, job.ports()[0])).unwrap());
        assert!(matches!(wait(&job), State::Failed(why) if why.contains("stopped sending")));
        assert!(!wish.out.exists());
    }

    /// It doesn't wait three minutes for a game that will never come.
    #[test]
    fn a_game_that_closes_before_it_connects_fails_the_video() {
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(data.path(), "ffmpeg".into(), software(), wish.clone(), 2, || {}).unwrap();
        job.games().closed(1, "couldn't find the disc");
        assert_eq!(wait(&job), State::Failed("The game closed before it showed anything. couldn't find the disc".into()));
        assert!(!wish.out.exists());
    }

    /// Its pipe closes first. On a full drive a player read "Broken pipe (os error 32)".
    #[cfg(unix)]
    #[test]
    fn an_encoder_that_stops_says_why_itself() {
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        // More than the pipe holds.
        let wish = Wish { out: dir.path().join("run.mp4"), width: 640, height: 480 };
        let job = Job::start(data.path(), "false".into(), software(), wish.clone(), 1, || {}).unwrap();
        let (port, game) = (job.ports()[0], wish.clone());
        let game = std::thread::spawn(move || play(port, &game, 0, 60, true));
        assert_eq!(wait(&job), State::Failed("The encoder stopped.".into()));
        drop(job);
        // What the game sends after that goes nowhere.
        let _ = game.join();
        assert!(!wish.out.exists());
    }

    #[test]
    fn a_full_drive_is_said_in_words() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("0.log");
        std::fs::write(&log, "[mp4 @ 0x1] Error writing: No space left on device\nConversion failed!\n").unwrap();
        assert_eq!(stopped(&log), FULL);
        std::fs::write(&log, "Unknown encoder 'h264_x'\n").unwrap();
        assert_eq!(stopped(&log), "The encoder stopped. Unknown encoder 'h264_x'");
        assert_eq!(unwritten(&log, &std::io::ErrorKind::StorageFull.into()), FULL);
        assert!(unwritten(&log, &std::io::ErrorKind::PermissionDenied.into()).starts_with("Couldn't write "));
    }

    #[test]
    fn a_video_is_as_wide_as_the_game_and_even() {
        assert_eq!(HEIGHTS.map(|(h, _)| width(h.into(), false)), [640, 960, 1440, 1920, 2880]);
        assert_eq!(HEIGHTS.map(|(h, _)| width(h.into(), true)), [854, 1280, 1920, 2560, 3840]);
    }

    #[test]
    fn the_software_encoder_is_always_offered_last() {
        let all = encoders();
        assert!(!all.last().unwrap().hardware);
        assert!(all[..all.len() - 1].iter().all(|e| e.hardware));
    }

    #[test]
    fn clean_up_removes_only_remembered_stopped_work_folders() {
        let data = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();

        // A running export's working folder is remembered and locked, so clean_up leaves it alone.
        let wish = Wish { out: out.path().join("run.mp4"), width: 64, height: 48 };
        let running = Job::start(data.path(), "ffmpeg".into(), software(), wish, 1, || {}).unwrap();
        let running_dir = running.shared.dir.clone();
        assert!(running_dir.is_dir());

        // A cut-off export: remembered folder exists, lock was released when its process died.
        let leftover = out.path().join(format!("{WORK_PREFIX}leftover"));
        std::fs::create_dir(&leftover).unwrap();
        std::fs::write(leftover.join("0.pcm"), b"big").unwrap();
        let record = remember_work(data.path(), &leftover).unwrap();
        drop(record); // Lock released, folder stays (like a crash or power cut).

        // An unremembered folder with the same prefix beside the video is never searched or touched.
        let stranger = out.path().join(format!("{WORK_PREFIX}unremembered"));
        std::fs::create_dir(&stranger).unwrap();

        // A remembered path without the prefix is refused and its folder is left alone.
        let wrong_name = out.path().join("not-our-folder");
        std::fs::create_dir(&wrong_name).unwrap();
        let wrong_record = remember_work(data.path(), &wrong_name).unwrap();
        drop(wrong_record);

        // A remembered folder on a drive that isn't plugged in stays remembered for a later start.
        let drive = out.path().join("removable");
        let on_drive = drive.join(format!("{WORK_PREFIX}drive"));
        std::fs::create_dir_all(&on_drive).unwrap();
        let drive_record = remember_work(data.path(), &on_drive).unwrap();
        let drive_record_path = drive_record.record.clone();
        drop(drive_record);
        // Simulate unplugging the drive by moving its mount point away.
        let unplugged = out.path().join("unplugged");
        std::fs::rename(&drive, &unplugged).unwrap();

        clean_up(data.path());

        assert!(running_dir.is_dir(), "running export must stay");
        assert!(!leftover.exists(), "cut-off export's folder must be removed");
        assert!(stranger.is_dir(), "unremembered folder must never be touched");
        assert!(wrong_name.is_dir(), "folder without prefix must never be deleted");
        assert!(drive_record_path.is_file(), "unplugged drive must stay remembered");

        // Plug the drive back in and start Podrace again: now the leftover goes.
        std::fs::rename(&unplugged, &drive).unwrap();
        clean_up(data.path());
        assert!(!on_drive.exists(), "replugged drive's leftover must be removed");
        assert!(!drive_record_path.exists(), "record goes once folder is removed");

        // Stopping the running job cleanly removes its folder and its record too.
        drop(running);
        assert!(!running_dir.exists());
        assert_eq!(std::fs::read_dir(data.path().join(WORK_DIR)).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn clean_up_never_deletes_a_symlink_or_its_target() {
        let data = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("keep-me");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("important.txt"), b"keep").unwrap();

        let link = out.path().join(format!("{WORK_PREFIX}link"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let record = remember_work(data.path(), &link).unwrap();
        let record_path = record.record.clone();
        drop(record);

        clean_up(data.path());

        assert!(link.is_symlink(), "symlink itself must not be removed");
        assert!(target.join("important.txt").is_file(), "symlink target must stay intact");
        assert!(!record_path.exists(), "bad record is forgotten");
    }

    #[cfg(unix)]
    #[test]
    fn clean_up_keeps_record_when_mountpoint_has_different_device() {
        let data = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let mountpoint = out.path().join("mnt");
        std::fs::create_dir(&mountpoint).unwrap();
        let missing = mountpoint.join(format!("{WORK_PREFIX}unmounted"));
        let work = data.path().join(WORK_DIR);
        std::fs::create_dir_all(&work).unwrap();
        let record_path = work.join("unmounted.json");
        use std::os::unix::fs::MetadataExt;
        let other_dev = std::fs::metadata(&mountpoint).unwrap().dev().wrapping_add(1);
        let bytes = serde_json::to_vec(&Remembered { path: missing.clone(), dev: Some(other_dev) }).unwrap();
        std::fs::write(&record_path, bytes).unwrap();

        // Mountpoint exists on root fs, not the export's device: keep the record.
        clean_up(data.path());
        assert!(record_path.is_file());

        // Once the folder reappears (drive mounted again), clean_up deletes it.
        std::fs::create_dir(&missing).unwrap();
        clean_up(data.path());
        assert!(!missing.exists());
        assert!(!record_path.exists());
    }
}
