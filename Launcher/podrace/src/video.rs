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
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::video_stream::{self as stream, Frames, Header, Mixer, Place, Record};

/// How long a game may take to start sending.
const STARTING: Duration = Duration::from_secs(180);
/// Why there is no video of a replay that plays differently here than when it was recorded.
pub const NOT_AS_RECORDED: &str = "The replay stopped matching its recording, so the video would be wrong from there on.";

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
    };
    let mut all = vec![
        hardware("NVIDIA", "-c:v h264_nvenc -preset p1 -rc constqp -qp 20"),
        hardware("AMD", "-c:v h264_amf -quality speed -rc cqp -qp_i 20 -qp_p 20 -qp_b 22"),
        hardware("Intel", "-c:v h264_qsv -preset veryfast -global_quality 20"),
    ];
    if cfg!(target_os = "macos") {
        all.push(hardware("Apple", "-c:v h264_videotoolbox -q:v 65 -realtime 0"));
    }
    all.push(Encoder {
        name: "the processor",
        hardware: false,
        args: words(&format!("-c:v libx264 -preset superfast -crf 18 {COMMON} {COLOUR}")),
    });
    all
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
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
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

/// The first encoder that works on this computer at this size. It encodes a few black pictures with each.
pub fn choose_encoder(ffmpeg: &Path, wish: &Wish) -> Result<Encoder, String> {
    let black = stream::black(wish.width, wish.height);
    let mut last = String::new();
    for encoder in encoders() {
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
pub const MOST_AT_ONCE: usize = 3;

/// Start the longest jobs first so a long last recording doesn't leave other workers idle.
/// Only reorder the work queue. Parts are still named and joined in timeline order.
pub fn work_order(costs: impl Iterator<Item = u32>) -> std::collections::VecDeque<usize> {
    let mut jobs: Vec<_> = costs.enumerate().collect();
    jobs.sort_by_key(|&(_, cost)| std::cmp::Reverse(cost));
    jobs.into_iter().map(|(index, _)| index).collect()
}

/// How many videos this encoder makes at the same time here, up to `MOST_AT_ONCE`. A graphics card's driver
/// may allow two or three, and something else may be using them.
pub fn at_once(ffmpeg: &Path, encoder: &Encoder, wish: &Wish, wanted: usize) -> usize {
    // choose_encoder already proved that one session works.
    let wanted = wanted.clamp(1, MOST_AT_ONCE);
    if wanted == 1 || !encoder.hardware {
        return wanted;
    }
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
}

struct Shared {
    wish: Wish,
    ffmpeg: PathBuf,
    encoder: Encoder,
    dir: PathBuf,
    /// Each part is a recording of its own, timed from its own start. They follow each other with nothing between.
    apart: bool,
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

    /// Starts an encoder and keeps it where `halt` finds it.
    fn encoder(&self, mut command: Command, log: &Path) -> Result<(usize, ChildStdin), String> {
        let errors = std::fs::File::create(log).map_err(|e| format!("Couldn't write {}: {e}", log.display()))?;
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(errors);
        let mut child = command.spawn().map_err(|e| format!("Couldn't start the encoder: {e}"))?;
        let stdin = child.stdin.take().unwrap();
        roomy(&stdin);
        let mut children = self.children.lock().unwrap();
        children.push(child);
        Ok((children.len() - 1, stdin))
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
        let said = std::fs::read_to_string(log).unwrap_or_default();
        Err(format!("The encoder stopped. {}", said.lines().last().unwrap_or_default()))
    }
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

/// Takes one game's pictures and sound until it says the part is over.
fn take_part(shared: &Shared, index: usize, from: TcpStream) -> Result<Part, String> {
    let closed = |e: std::io::Error| format!("The game stopped sending: {e}");
    let mut from = BufReader::with_capacity(1 << 16, from);
    let header = stream::read_header(&mut from).map_err(closed)?;
    let (mut frames, mut mixer) = (Frames::new(header), Mixer::new(header));
    let sound_path = shared.part(index, "pcm");
    let mut sound = std::fs::File::create(&sound_path).map_err(|e| format!("Couldn't write {}: {e}", sound_path.display()))?;
    let log = shared.part(index, "log");
    let mut encoder: Option<(usize, ChildStdin)> = None;
    let (mut payload, mut last) = (Vec::new(), Vec::new());
    let full = |e: std::io::Error| format!("Couldn't write the video: {e}");
    let (mut for_game, mut for_encoder) = (Duration::ZERO, Duration::ZERO);
    let ends_ns = loop {
        let asked = Instant::now();
        let record = stream::read_record(&mut from, &mut payload).map_err(closed)?;
        for_game += asked.elapsed();
        match record {
            Record::Picture { ns, width, height } => {
                if (width, height) != (shared.wish.width, shared.wish.height) {
                    return Err(format!("The game sent pictures of {width} by {height}."));
                }
                let Place::Show { repeat_last } = frames.place(ns) else { continue };
                if encoder.is_none() {
                    let mut command = quiet(&shared.ffmpeg);
                    picture_input(&mut command, &shared.wish, header.rate);
                    command
                        .args(&shared.encoder.args)
                        .args(["-video_track_timescale", &header.rate.0.to_string(), "-f", "mp4"])
                        .arg(shared.part(index, "mp4"));
                    let (at, stdin) = shared.encoder(command, &log)?;
                    encoder = Some((at, stdin));
                }
                let stdin = &mut encoder.as_mut().unwrap().1;
                // The part's first frames show its first picture, if that one came late.
                let again = if last.is_empty() { &payload } else { &last };
                let gave = Instant::now();
                for _ in 0..repeat_last {
                    stdin.write_all(again).map_err(full)?;
                }
                stdin.write_all(&payload).map_err(full)?;
                for_encoder += gave.elapsed();
                shared.frames.fetch_add(repeat_last + 1, Ordering::Relaxed);
                std::mem::swap(&mut payload, &mut last);
                sound.write_all(&mixer.take(ns)).map_err(full)?;
            }
            Record::Sound { ns, stream, rate } => mixer.sound(stream, ns, rate, &payload),
            Record::End { ns, whole: true } => {
                // The game waits to hear that everything arrived before it closes, and the next may wait for it.
                let _ = from.get_ref().shutdown(std::net::Shutdown::Both);
                break ns;
            }
            Record::End { .. } => return Err(NOT_AS_RECORDED.into()),
        }
    };
    let Some((at, mut stdin)) = encoder else {
        return Err("The game sent no pictures.".into());
    };
    let more = frames.finish(ends_ns);
    for _ in 0..more {
        stdin.write_all(&last).map_err(full)?;
    }
    shared.frames.fetch_add(more, Ordering::Relaxed);
    drop(stdin);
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
    let (at, mut stdin) = shared.encoder(command, &log)?;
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

/// Joins the parts' pictures as they are and encodes the sound beside them. Gives back the frames it added
/// between parts.
fn join(shared: &Shared, parts: &[Part]) -> Result<u64, String> {
    let list = shared.dir.join("parts.txt");
    let (mut names, mut silences, mut added) = (String::new(), Vec::new(), 0);
    for (index, part) in parts.iter().enumerate() {
        if part.header.rate != parts[0].header.rate {
            return Err("Two parts of the run don't fit: they have different numbers of pictures a second.".into());
        }
        let (frames, samples) = if index > 0 && !shared.apart { gap(&parts[index - 1], part)? } else { (0, 0) };
        if frames > 0 {
            names += &listed(&black(shared, index, frames, part.header.rate)?);
            added += frames;
        }
        silences.push(samples);
        names += &listed(&shared.part(index, "mp4"));
    }
    std::fs::write(&list, names).map_err(|e| format!("Couldn't write {}: {e}", list.display()))?;
    let whole = shared.dir.join("whole.mp4");
    let mut command = quiet(&shared.ffmpeg);
    command
        .args(["-f", "concat", "-safe", "0", "-i"])
        .arg(&list)
        .args(["-f", "s16le", "-ar", &stream::SOUND_RATE.to_string(), "-ac", "2", "-i", "pipe:0"])
        .args(["-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k"])
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(&whole);
    let log = shared.dir.join("join.log");
    let (at, mut stdin) = shared.encoder(command, &log)?;
    let mut block = vec![0u8; 1 << 20];
    for (index, silence) in silences.into_iter().enumerate() {
        let quiet = vec![0u8; 1 << 16];
        let mut left = silence as usize * 4;
        while left > 0 && stdin.write_all(&quiet[..left.min(quiet.len())]).is_ok() {
            left -= left.min(quiet.len());
        }
        let path = shared.part(index, "pcm");
        let mut sound = std::fs::File::open(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        loop {
            let got = sound.read(&mut block).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
            if got == 0 || stdin.write_all(&block[..got]).is_err() {
                break;
            }
        }
    }
    drop(stdin);
    shared.finish_encoder(at, &log)?;
    std::fs::rename(&whole, &shared.wish.out).map_err(|e| format!("Couldn't write {}: {e}", shared.wish.out.display()))?;
    Ok(added)
}

/// A video being made. Dropping it stops the work and removes what was written so far.
pub struct Job {
    shared: Arc<Shared>,
    ports: Vec<u16>,
    _dir: tempfile::TempDir,
}

impl Job {
    /// Waits for `parts` games, which are to be started with `ports` after this. `wake` is called when
    /// `state` has something new.
    pub fn start(
        ffmpeg: PathBuf,
        encoder: Encoder,
        wish: Wish,
        parts: usize,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Job, String> {
        Self::begin(ffmpeg, encoder, wish, parts, false, wake)
    }

    /// The same for a run whose parts are recordings of their own, such as a combined GameCube run: each is
    /// timed from its own start, and the video has them one after the other with nothing between.
    pub fn start_apart(
        ffmpeg: PathBuf,
        encoder: Encoder,
        wish: Wish,
        parts: usize,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Job, String> {
        Self::begin(ffmpeg, encoder, wish, parts, true, wake)
    }

    fn begin(
        ffmpeg: PathBuf,
        encoder: Encoder,
        wish: Wish,
        parts: usize,
        apart: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Job, String> {
        let folder = wish.out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let dir = tempfile::Builder::new()
            .prefix(".podrace-video-")
            .tempdir_in(folder)
            .map_err(|e| format!("Couldn't write in {}: {e}", folder.display()))?;
        let listeners: Vec<TcpListener> = (0..parts.max(1))
            .map(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
            .collect::<Result<_, _>>()
            .map_err(|e| format!("Couldn't listen for the game: {e}"))?;
        let ports = listeners
            .iter()
            .map(|l| l.local_addr().map(|a| a.port()))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            wish,
            ffmpeg,
            encoder,
            dir: dir.path().to_owned(),
            apart,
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
                    std::thread::spawn(move || {
                        let part = accept(&shared, index, &listener).and_then(|from| take_part(&shared, index, from));
                        if let Err(why) = &part {
                            shared.fail(why.clone());
                        }
                        part
                    })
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
                let frames = parts.iter().map(|p| p.frames).sum::<u64>() + join(&work, &parts)?;
                Ok(Summary {
                    out: work.wish.out.clone(),
                    frames,
                    seconds: frames as f64 * f64::from(rate.1) / f64::from(rate.0),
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
        Ok(Job { shared, ports, _dir: dir })
    }

    /// Where each part's game sends to (`PODRACE_VIDEO`).
    #[cfg(test)]
    pub fn ports(&self) -> &[u16] {
        &self.ports
    }

    /// What a game needs to be told: where to send, and at which size.
    pub fn env(&self, part: usize) -> String {
        format!("{}:{}x{}", self.ports[part], self.shared.wish.width, self.shared.wish.height)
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
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(ffmpeg.clone(), software(), wish.clone(), 2, || {}).unwrap();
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

    /// The PC game is closed and started again between the recordings of a run. The video keeps that time.
    #[test]
    fn the_time_between_two_recordings_is_black_and_silent() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(ffmpeg.clone(), software(), wish.clone(), 2, || {}).unwrap();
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
        assert_eq!(at_once(&ffmpeg, &encoders().pop().unwrap(), &wish, 2), 2);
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
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start_apart(ffmpeg.clone(), software(), wish.clone(), 2, || {}).unwrap();
        for (part, frames) in [(0, 90), (1, 150)] {
            let (port, wish) = (job.ports()[part], wish.clone());
            std::thread::spawn(move || play(port, &wish, 0, frames, true)).join().unwrap();
        }
        let State::Done(summary) = wait(&job) else {
            panic!("{:?}", job.state());
        };
        assert_eq!((summary.frames, summary.seconds), (240, 4.0));
        assert_eq!(probe(&ffmpeg, &wish.out, "stream=codec_name,nb_read_frames").split_once(' ').unwrap().0, "h264,240");
    }

    #[test]
    fn parts_that_overlap_are_refused() {
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(ffmpeg, software(), wish.clone(), 2, || {}).unwrap();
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
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(ffmpeg, software(), wish.clone(), 1, || {}).unwrap();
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
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start(ffmpeg, software(), wish.clone(), 1, || {}).unwrap();
        drop(TcpStream::connect((Ipv4Addr::LOCALHOST, job.ports()[0])).unwrap());
        assert!(matches!(wait(&job), State::Failed(why) if why.contains("stopped sending")));
        assert!(!wish.out.exists());
    }

    /// It doesn't wait three minutes for a game that will never come.
    #[test]
    fn a_game_that_closes_before_it_connects_fails_the_video() {
        let dir = tempfile::tempdir().unwrap();
        let wish = Wish {
            out: dir.path().join("run.mp4"),
            width: 64,
            height: 48,
        };
        let job = Job::start("ffmpeg".into(), software(), wish.clone(), 2, || {}).unwrap();
        job.games().closed(1, "couldn't find the disc");
        assert_eq!(wait(&job), State::Failed("The game closed before it showed anything. couldn't find the disc".into()));
        assert!(!wish.out.exists());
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
}
