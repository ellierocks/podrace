//! Podrace: finds your co-op partner, then starts both games together over a rollback link; or
//! starts the game for one player on their own (a solo run).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adapter;
mod art;
mod capture;
mod chapters;
mod checks;
mod clock;
mod codes;
mod combined_runs;
mod controls;
mod disc;
mod ending;
mod export;
mod game;
mod game_art;
mod gc_adapter;
mod gc_mods;
mod mod_files;
mod mod_options;
mod mods;
mod net;
mod pad_art;
mod pc;
mod pc_input;
mod pc_linux;
mod pc_pads;
mod pc_stick;
mod pc_replays;
mod pc_saves;
mod pc_watch;
mod index;
mod input_window;
mod live;
mod live_net;
mod live_watch;
mod replays;
mod runs;
mod sd_cards;
mod console_replays;
mod settings;
mod shader_prep;
mod shaders;
mod ui;
mod news;
mod update;
mod video;
mod video_stream;

use std::net::SocketAddr;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use eframe::egui;
use podrace_proto::{ClientMsg, PlayerInfo, RoomSettings, ServerMsg};

use codes::Codes;
use disc::DiscId;
use ending::Ending;
use game::{Game, LinkPlan};
use settings::{Dirs, Settings};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The GameCube replays, and what SD cards have of them.
#[derive(Default)]
pub struct ReplayList {
    /// Those on this computer, and those that are only on a card.
    replays: Vec<replays::Replay>,
    cards: Vec<sd_cards::Card>,
    only_on_cards: Vec<console_replays::Run>,
    combined: Vec<combined_runs::CombinedRun>,
    suggestions: Vec<combined_runs::SuggestedChain>,
    /// The cards' signature from just before they were read.
    signature: u64,
}

/// What came of copying console recordings: the new files, and why the others weren't copied.
#[derive(Default)]
pub struct Copied {
    paths: Vec<std::path::PathBuf>,
    error: Option<String>,
}

pub enum Event {
    Server(u64, ServerMsg),
    Disconnected(u64, Option<String>),
    /// Signalling from a run's game, tagged with its run generation.
    GameSignal(u64, serde_json::Value),
    /// From a run's, a solo run's or a replay's game: its status and detail.
    GameStatus(game::Kind, String, String),
    /// The emulator rolled over to a fresh `.podrace` file on a new run mid-session.
    GameReplay(game::Kind, std::path::PathBuf),
    GameExited(game::Kind, Option<i32>),
    Update(update::Status),
    News(Result<serde_json::Value, String>),
    /// Tagged with the list's generation.
    ReplaysListed(u64, ReplayList),
    /// The SD cards' signature now, tagged with the replay list's generation when it was asked for.
    SdSignature(u64, u64),
    ConsoleCopied(Copied),
    /// podrace.dol was put on a card, or why not.
    RecorderInstalled(Result<(), String>),
    PcReplayFinalized(
        std::path::PathBuf,
        bool,
        std::io::Result<Option<pc_replays::Finalized>>,
    ),
    PcReplaysListed(
        u64,
        Vec<pc_replays::PcReplay>,
        Vec<combined_runs::CombinedRun>,
        Vec<combined_runs::SuggestedChain>,
    ),
    /// The GameCube adapter's state, read off the UI thread.
    Adapter(adapter::Status),
    /// A change to the adapter's rate finished.
    AdapterApplied(adapter::Change, Result<adapter::Applied, String>),
    /// The PC game started solo, or why it couldn't.
    PcStarted(Result<pc::SoloGame, String>),
    PcSoloExited,
    /// A linked PC game finished starting off the UI thread, or why it couldn't.
    PcLinkStarted(u64, Result<pc::LinkedGame, String>),
    /// A PC replay finished starting off the UI thread, or why it couldn't.
    PcReplayStarted(Result<(Box<pc_watch::Run>, pc::ReplayGame), String>),
    /// Status or mismatch report from a running PC replay.
    PcReplayStatus(String, String),
    /// A running PC replay exited.
    PcReplayExited(Option<i32>),
    /// The same for a game that plays someone else's run live (live_watch.rs).
    LiveStarted(Result<live_watch::Player, String>),
    LiveStatus(String, String),
    LiveExited(Option<i32>),
    /// The same for a game that plays a recording unseen (pc_watch.rs).
    PcPrepareStarted(u64, pc_watch::Started),
    PcPrepareStatus(u64, String, String),
    PcPrepareExited(u64, Option<i32>),
    /// How far the check of a replay is, from 0 to 1.
    CheckProgress(std::path::PathBuf, f32),
    /// A GameCube replay was played unseen to its end, or why it couldn't be.
    Checked(std::path::PathBuf, Result<checks::Check, String>),
    /// Runners have shared shaders that this PC didn't know.
    ShadersFetched,
    /// The shaders are built for games started with these settings, or can't be.
    ShadersBuilt(shader_prep::Key),
    /// What the video with this number needs before its games start, or why there is none: the encoder that
    /// works here, its program, and a PC run's recordings.
    /// The encoder, how many of it work at once, FFmpeg, and a PC run.
    VideoReady(u64, Result<(video::Encoder, usize, std::path::PathBuf, Option<Box<pc_watch::Run>>), String>),
    /// The PC game that plays this recording of a run for the video with this number started, or why not.
    PcVideoStarted(u64, usize, Result<pc::ReplayGame, String>),
    PcVideoStatus(u64, usize, String, String),
    PcVideoExited(u64, usize, Option<i32>),
    /// The emulator that filmed this recording of a combined run, for the video with this number, has closed.
    GcVideoGone(u64, usize),
}

/// The two versions of the game. A room is for one of them, and so are its mods.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RoomMode {
    GameCube,
    Pc,
}

enum RunningGame {
    Emulator(Game),
    Pc(pc::LinkedGame),
}

impl RunningGame {
    fn signal(&self, data: &serde_json::Value) {
        match self {
            Self::Emulator(game) => game.signal(data),
            Self::Pc(game) => game.signal(data),
        }
    }

    fn stop(&self, reason: &str) {
        match self {
            Self::Emulator(game) => game.stop(reason),
            Self::Pc(game) => game.stop(reason),
        }
    }

    fn log(&self) -> &std::path::Path {
        match self {
            Self::Emulator(game) => &game.log,
            Self::Pc(game) => &game.log,
        }
    }
}

struct Peer {
    seat: u8,
    id: String,
    player: PlayerInfo,
    ready: bool,
    /// PC: the mods that change only what this player sees. A GameCube room has none.
    looks: Vec<mods::Used>,
}

struct Lobby {
    mode: RoomMode,
    room: net::Room,
    code: Option<String>,
    seat: u8,
    id: String,
    peer: Option<Peer>,
    ready: bool,
    player_ports: bool,
    swapped: bool,
    room_settings_sync: bool,
    fast_loads_supported: bool,
    /// The server passes on what the host set in its mods' options.
    mod_options_supported: bool,
    room_settings: RoomSettings,
    fast_loads: bool,
    chat: String,
    /// The room server went away mid-run: the run carries on over its own link.
    offline: bool,
    /// The room server's addresses, to come back to.
    urls: Vec<String>,
    /// The server's token for this seat (`Hello::resume`); None from servers before 0.7.
    resume: Option<String>,
    /// Offline mid-run: when to try the room server again, and until when it holds the seat.
    reconnect: Option<Reconnect>,
    /// The game's signals while offline, sent once back (the link may need them to rebuild).
    held_signals: Vec<serde_json::Value>,
    /// The host's seat was given up mid-run: leave the room once the run ends.
    host_gone: bool,
    /// PC: both seats use the exact snapshot sent just before Start.
    host_saves: Option<pc_saves::Saves>,
    /// Protect pc-link from another launcher until we leave the room.
    _pc_lock: Option<std::fs::File>,
    /// PC: a player reset the run (Ctrl+Shift+R), so both launchers ready up again once their
    /// game has closed and the host starts the next run.
    restart: bool,
    /// PC: when the last run began, and whether the next one goes on from its reset.
    session: u64,
    same_session: bool,
    /// The host has asked the server to start and it hasn't answered yet.
    starting: bool,
    /// PC: what the partner was last told about our mods (`tell_mods`).
    told_mods: Option<serde_json::Value>,
}

struct Reconnect {
    attempt: u32,
    at: std::time::Instant,
    until: std::time::Instant,
}

/// Signals kept while offline; the link offers again on its own after that.
const MAX_HELD_SIGNALS: usize = 64;

impl Reconnect {
    fn first() -> Self {
        let now = std::time::Instant::now();
        Self {
            attempt: 0,
            at: now + std::time::Duration::from_secs(1),
            until: now + std::time::Duration::from_secs(podrace_proto::SEAT_HOLD_SECS),
        }
    }

    /// The next try after a failed one: 2 seconds on, then 4, then every 5 while the seat is held.
    fn next(&self) -> Option<Self> {
        let attempt = self.attempt + 1;
        let wait = std::time::Duration::from_secs(match attempt {
            1 => 2,
            2 => 4,
            _ => 5,
        });
        let at = std::time::Instant::now() + wait;
        (at < self.until).then_some(Self {
            attempt,
            at,
            until: self.until,
        })
    }
}

struct Run {
    generation: u64,
    mode: RoomMode,
    /// None while a linked PC game is still starting off the UI thread (Wine prefix setup).
    game: Option<RunningGame>,
    swapped: bool,
    status: String,
    detail: String,
    /// Podrace asked the game to stop.
    stopping: bool,
    /// Pending stop reason if stop was requested before `game` finished spawning.
    stop_reason: Option<String>,
    /// Both games have exchanged inputs.
    playing: bool,
    /// The two games stopped matching during this run; play carries on in lockstep.
    desync: Option<String>,
    /// Where the two games stopped matching and Podrace repaired it ("frame 1200").
    repairs: Vec<String>,
    /// The other player's game ended first.
    peer_ended: bool,
    /// How the link reaches the other player ("direct host/host 23 ms").
    path: String,
    /// The replay file the run is saved in.
    replay: Option<std::path::PathBuf>,
}

impl Run {
    fn stop(&mut self, reason: &str) {
        self.stopping = true;
        self.stop_reason = Some(reason.to_string());
        if let Some(game) = &self.game {
            game.stop(reason);
        }
    }

    /// How this game ended. The PC runner says only "Game closed" when Podrace stops it.
    fn ended_detail(&self, detail: String) -> String {
        match &self.stop_reason {
            Some(why) if self.mode == RoomMode::Pc && detail == "Game closed" => why.clone(),
            _ => detail,
        }
    }

    /// Why this game hadn't linked when the other player's gave up first.
    fn never_linked(&self) -> Option<String> {
        let why = self.detail.strip_prefix(NO_LINK_YET)?;
        (self.status == "connecting" && !self.playing).then(|| format!("{NEVER_LINKED}{why}"))
    }

    /// Applies a `lk` status update to this run. Returns true the first time a run desyncs.
    fn on_status(&mut self, status: String, detail: String) -> bool {
        if status == "desync" {
            if self.status == "ended" {
                return false;
            }
            self.playing = true;
            if matches!(self.status.as_str(), "starting" | "preparing" | "linked") {
                self.status = "playing".into();
                self.detail.clear();
            }
            if self.desync.is_none() {
                self.desync = Some(detail);
                return true;
            }
            return false;
        }
        if status == "repaired" {
            self.repairs.push(detail);
            return false;
        }
        match status.as_str() {
            "playing" => self.playing = true,
            "linked" => self.path = detail.clone(),
            _ => {}
        }
        // The link reports its path whenever it changes; once both games are
        // playing, that doesn't change what the run is doing.
        if !(self.playing && status == "linked") {
            self.status = status;
            self.detail = detail;
        }
        false
    }
}

/// How the PC game's details begin while the games haven't linked, and when they never did. What
/// follows is why, from that player's side (`Launcher/pc/connect.h`).
const NO_LINK_YET: &str = "No link yet. ";
const NEVER_LINKED: &str = "couldn't connect. ";

/// What the other player hears about how this game ended. Why it couldn't connect speaks of "your
/// partner", so it stays here: their own game gives them their side of it.
fn reason_for_partner(detail: &str) -> &str {
    if detail.starts_with(NEVER_LINKED) {
        "couldn't connect"
    } else if detail.starts_with(game::MODS_FAILED) {
        // The rest is about a file on this PC.
        "the emulator couldn't start the mods"
    } else {
        detail
    }
}

/// Shown until the run ends, and written in the lobby's log after it.
fn repair_notice(repairs: &[String]) -> String {
    let times = match repairs.len() {
        1 => "once".to_string(),
        n => format!("{n} times"),
    };
    format!(
        "The games stopped matching and Podrace repaired it {times} ({}). You can play on, and \
         the run still counts. Its log and replay show the repair.",
        repairs.join(", ")
    )
}

/// How playing a PC replay back ended.
#[derive(Debug, PartialEq, Eq)]
enum PlaybackResult {
    /// The whole recording played exactly as recorded, and the run itself never desynced.
    Verified,
    /// It played to the end, but the file doesn't prove the run by itself.
    Unclear(String),
    /// It played differently, or the game stopped.
    Failed(String),
    /// The game was closed before the end.
    Closed,
}

fn verified_replay(title: &str) -> String {
    format!("Verified: {title} played from start to end just as it was recorded.")
}

fn pc_failure(code: Option<i32>, log: &std::path::Path) -> String {
    let why = match code {
        Some(pc::CRASH_CODE) => "The PC game crashed.".into(),
        Some(pc::START_FAILED) if pc::WINE => {
            "The PC game couldn't start. Check the game folder and Wine installation.".into()
        }
        Some(pc::START_FAILED) => "The PC game couldn't start. Check the game folder.".into(),
        Some(code) => format!("The PC game stopped unexpectedly (code {code})."),
        None => "The PC game stopped unexpectedly.".to_string(),
    };
    format!("{why} Log: {}", log.display())
}

fn playback_result(playback: &PcPlayback, code: Option<i32>) -> PlaybackResult {
    use PlaybackResult::*;
    if playback.status != "ended" {
        return match (&playback.mismatch, code) {
            (Some(mismatch), _) => {
                Failed(format!("The PC replay played differently from the recording. {mismatch}."))
            }
            (None, Some(0)) => Closed,
            (None, Some(code)) => {
                Failed(format!("The PC replay ended unexpectedly (code {code})."))
            }
            (None, None) => Failed("The PC replay crashed.".into()),
        };
    }
    let (result, notes) = playback
        .detail
        .split_once("; ")
        .map_or((playback.detail.as_str(), None), |(result, notes)| (result, Some(notes)));
    if matches!(result, "closed" | "stopped") {
        return Closed;
    }
    if let Some(reason) = result.strip_prefix("Could not play: ") {
        return Failed(format!("{reason}."));
    }
    if result == "Verified" && notes.is_none() && playback.corrections.is_empty() {
        return Verified;
    }
    let mut why = if result == "Verified" {
        "It played exactly as recorded".to_string()
    } else {
        result.to_string()
    };
    if !playback.corrections.is_empty() {
        const SHOWN: usize = 6;
        let mut places: Vec<String> = playback
            .corrections
            .iter()
            .take(SHOWN)
            .map(|place| correction_time(place))
            .collect();
        if playback.corrections.len() > SHOWN {
            places.push(format!("{} more", playback.corrections.len() - SHOWN));
        }
        why.push_str(&format!(", at {}", places.join(", ")));
    }
    why.push('.');
    if result.starts_with("Played with") {
        why.push_str(" The game was put back to the recording there, so this isn't verified.");
    }
    if let Some(notes) = notes {
        why.push_str(&format!(" Also: {notes}."));
    }
    if result == "Verified" || result.starts_with("Played") {
        Unclear(why)
    } else if !playback.trusted {
        // An older recording, or one a guest made in a run that was repaired, can need its states.
        Failed(format!(
            "The PC replay didn't play as recorded. {why} Podrace has no record of making this file on \
             this PC, so it didn't load the game states saved in it. If you trust who made it, choose \
             Watch with corrections."
        ))
    } else {
        Failed(format!("The PC replay didn't play as recorded. {why}"))
    }
}

/// "Put right at frame 2822" as the time in the replay it names.
fn correction_time(place: &str) -> String {
    place
        .rsplit(' ')
        .next()
        .and_then(|frame| frame.parse().ok())
        .map_or_else(|| place.to_string(), replays::duration)
}

fn desync_notice(detail: &str) -> String {
    let detail = detail.trim().trim_end_matches('.');
    if detail.is_empty() {
        "The games no longer match. Press Ctrl+Shift+R to restart together.".to_string()
    } else {
        format!("The games no longer match ({detail}). Press Ctrl+Shift+R to restart together.")
    }
}

/// A solo run: the game for one player, with no room or link.
struct Solo {
    game: Game,
    status: String,
    detail: String,
    /// Podrace closed the game (the Stop button).
    stopping: bool,
    /// The replay file this run is recorded in.
    replay: Option<std::path::PathBuf>,
}

/// A replay playing in the emulator.
struct Playback {
    game: Game,
    plan: game::ReplayPlan,
    stopping: bool,
    /// What's playing ("Negotiations, 5 Dec 2026").
    title: String,
    watched: Watched,
}

/// What the emulator reported about a replay it plays.
#[derive(Default)]
struct Watched {
    status: String,
    detail: String,
    /// It played from start to end just as it was recorded.
    verified: bool,
    /// How it ended, once it was watched to the end, whatever was looked at after that.
    end: Option<String>,
    /// Where and how it stopped matching the recording.
    mismatch: Option<String>,
}

impl Watched {
    fn note(&mut self, status: String, detail: String) {
        self.verified |= matches!(status.as_str(), "finished" | "ended") && detail == "end of the replay";
        match status.as_str() {
            "failed" => self.mismatch = Some(detail.clone()),
            "finished" if self.verified => self.end = Some("end of the replay".to_string()),
            "finished" => self.end = Some(detail.clone()),
            _ => {}
        }
        self.status = status;
        self.detail = detail;
    }

    /// Why it closed, given the emulator's exit code.
    fn reason(&self, code: Option<i32>) -> String {
        if self.status == "ended" {
            return self.detail.clone();
        }
        match code {
            Some(0) => {
                let known = self.mismatch.as_ref().or(self.end.as_ref());
                known.cloned().unwrap_or_else(|| "closed".to_string())
            }
            Some(code) => format!("the emulator stopped (code {code})"),
            None => "the emulator crashed".to_string(),
        }
    }
}

/// The emulator's reasons for closing a replay that mean nothing went wrong. A viewing with jumps
/// adds why it proves nothing.
fn ended_well(reason: &str) -> bool {
    matches!(reason, "closed" | "stopped")
        || reason.starts_with("end of the replay")
        || reason.starts_with("end of the clip")
}

/// PC recordings playing in the PC game.
#[derive(Default)]
struct PcPlayback {
    /// None while Wine prefix setup and process launch finish off the UI thread.
    game: Option<pc::ReplayGame>,
    /// The first file of the run, or its archive.
    path: std::path::PathBuf,
    title: String,
    /// None until it has been read.
    run: Option<Box<pc_watch::Run>>,
    /// The game may load the states saved in the files.
    trusted: bool,
    stopping: bool,
    status: String,
    detail: String,
    /// Where the game first ran differently from the recording and couldn't be put right.
    mismatch: Option<String>,
    /// The places where playback put the game back to the recording.
    corrections: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Play,
    Mods,
    Replays,
    Settings,
    Controls,
    /// The release notes. Not in the menu: the version in the sidebar opens it.
    News,
}

/// The replay whose splits are open.
struct StartFrom {
    path: std::path::PathBuf,
    /// The chapter whose rooms are open.
    chapter: Option<usize>,
    rooms: Vec<replays::RoomSplit>,
    /// How long each room took, in milliseconds.
    room_times: Vec<u32>,
    time_text: String,
}

/// A run being saved as a video (video.rs).
struct Filming {
    /// The run's recording.
    path: std::path::PathBuf,
    wish: video::Wish,
    /// How many pictures a second it has, and how long it will be, in seconds.
    rate: f64,
    seconds: f64,
    began: std::time::Instant,
    /// How many frames a GameCube run has, and how many emulators film it at once.
    frames: u32,
    parts: usize,
    /// The first and the last of the run's frames that the video has, if not all.
    range: Option<(u32, u32)>,
    /// The fewest frames of a PC recording that get a game of their own.
    shortest: u32,
    /// How to play the run, until the games start.
    plan: Option<FilmPlan>,
    /// The video, and the games that play the run for it, once the encoder is chosen. Dropping them stops it.
    made: Option<(video::Job, FilmGames)>,
}

/// How far a video is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VideoStage {
    /// No game has shown a picture yet.
    Starting,
    /// How much of it is made, from 0 to 1, and how many times as fast as the run was played.
    Playing(f32, f32),
}

enum FilmPlan {
    Gc(game::ReplayPlan),
    /// A combined GameCube run: each of its recordings with how many frames it has, and the folder they were
    /// taken out to.
    GcRun(Vec<(game::ReplayPlan, u32)>, tempfile::TempDir),
    Pc(pc_watch::Setup),
}

enum FilmGames {
    /// Kept only to be dropped, which stops them.
    Gc(#[allow(dead_code)] game::Filming),
    GcRun(GcRunFilm),
    Pc(PcFilm),
}

/// The emulators that play a combined GameCube run for a video: one for each of its recordings, a few at a time.
struct GcRunFilm {
    plans: Vec<(game::ReplayPlan, u32)>,
    games: video::Games,
    /// Where each recording's emulator sends to.
    to: Vec<String>,
    height: u32,
    /// The video's number.
    number: u64,
    most: usize,
    waiting: std::collections::VecDeque<usize>,
    /// The recordings whose emulators run. Dropping one stops it.
    running: Vec<(usize, game::Filming)>,
    _files: tempfile::TempDir,
}

/// The PC games that play a run for a video: one for each of its recordings, or several for a long one, a
/// few at a time.
struct PcFilm {
    run: Arc<pc_watch::Run>,
    setup: pc_watch::Setup,
    games: video::Games,
    /// What each game plays.
    pieces: Vec<pc_watch::Piece>,
    /// Where each game sends to, and the size of its pictures.
    to: Vec<String>,
    size: (u16, u16),
    /// The video's number.
    number: u64,
    /// The most games at once that the computer and the encoder have room for.
    most: usize,
    waiting: std::collections::VecDeque<usize>,
    /// The pieces whose games run, each with its game once that has started.
    running: Vec<(usize, Option<pc::ReplayGame>)>,
    /// How each piece ended, in its game's words.
    said: std::collections::HashMap<usize, String>,
}

impl Drop for PcFilm {
    fn drop(&mut self) {
        for (_, game) in &self.running {
            if let Some(game) = game {
                game.stop("stopped");
            }
        }
    }
}

/// What of a run its video is to have.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum VideoPart {
    #[default]
    All,
    /// One row of its splits.
    Chapter(usize),
    /// From one time to another, as they are typed.
    Times(String, String),
}

/// A video that was saved.
struct SavedVideo {
    /// The run's recording.
    path: std::path::PathBuf,
    out: std::path::PathBuf,
    /// How long the video is and how long it took, in seconds.
    seconds: f64,
    took: f64,
}

/// A replay being played unseen (checks.rs).
struct RunningCheck {
    path: std::path::PathBuf,
    fraction: f32,
    /// Stops when it's dropped.
    _checker: game::Checker,
}

/// The runs whose chapters can be compared: one platform's, alone or in co-op, with the same loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BestOf {
    pub platform: Platform,
    pub solo: bool,
    pub fast_loads: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    Console,
    Emulator,
    Pc,
}

struct CombinePicker {
    platform: combined_runs::Platform,
    selected: Vec<std::path::PathBuf>,
    title: String,
    preview: Option<Result<combined_runs::Manifest, String>>,
}

/// A `.podrace-run` of GameCube replays, which play one after the other.
struct CombinedPlayback {
    run_path: std::path::PathBuf,
    title: String,
    _temp: tempfile::TempDir,
    segment_paths: Vec<std::path::PathBuf>,
    current: usize,
    single_segment: bool,
    all_verified: bool,
    continuity_mismatch: bool,
}

/// The mods for one version of the game, and what the player is doing with them on the Mods page.
#[derive(Default)]
struct ModList {
    /// Those in this Podrace and those the player added. None until something needs them (`load_mods`).
    found: Option<Result<Vec<mods::Mod>, String>>,
    /// Files among them that can't be used.
    broken: Vec<mod_files::Broken>,
    /// A mod's file that the player picked, until they say whether to add it.
    adding: Option<mod_files::Package>,
    /// The added mod whose Remove button was clicked, until they say whether to.
    removing: Option<std::path::PathBuf>,
    /// The ids of those whose options are open.
    open: std::collections::BTreeSet<String>,
}

struct App {
    dirs: Dirs,
    settings: Settings,
    /// The settings as last saved, to save again when they change.
    saved: Settings,
    codes: Codes,
    page: Page,
    /// The guided setup of the GameCube version and the PC version.
    setup: [ui::Setup; 2],
    gc_mods: ModList,
    pc_mods: ModList,
    /// The code open in the editor.
    code_open: Option<usize>,
    /// Codes being pasted in, while that box is open.
    paste: Option<String>,
    events_tx: Sender<Event>,
    events_rx: Receiver<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The file dialog that's open, on Linux.
    asked: Option<ui::Asked>,
    disc_id: Option<DiscId>,
    join_code: String,
    host_here: bool,
    hosted: Option<tokio::runtime::Runtime>,
    lobby: Option<Lobby>,
    room_generation: u64,
    run_generation: u64,
    run: Option<Run>,
    pending_signals: Vec<serde_json::Value>,
    log: Vec<String>,
    error: Option<String>,
    notice: Option<String>,
    /// How the last run ended, until the next one starts.
    ended: Option<Ending>,
    /// The options of a room's run are open.
    room_options: bool,
    /// Podrace Dolphin, while its window is open.
    dolphin: Option<std::process::Child>,
    /// The saved replays, newest first, once the Replays page has read them.
    replays: Option<Vec<replays::Replay>>,
    /// The recordings that are only on an SD card. They're in `replays` too.
    only_on_cards: Vec<console_replays::Run>,
    cards: Vec<sd_cards::Card>,
    /// The guide to recording on a Wii is open, and the card picked in it.
    wii_guide: bool,
    card_picked: Option<std::path::PathBuf>,
    /// The recordings that Podrace has tried to copy by itself since it opened, by id.
    copy_tried: std::collections::HashSet<String>,
    installing_recorder: bool,
    gc_combined: Vec<combined_runs::CombinedRun>,
    gc_suggestions: Vec<combined_runs::SuggestedChain>,
    replays_loading: bool,
    replays_generation: u64,
    /// The SD cards as `cards` was read from them, to notice a card put in or taken out.
    last_sd_signature: Option<u64>,
    sd_checked_at: Option<std::time::Instant>,
    sd_checking: bool,
    console_copy: Option<std::thread::JoinHandle<()>>,
    playback: Option<Playback>,
    /// Saved PC replays, newest first, once the PC Replays tab has read them.
    pc_replays: Option<Vec<pc_replays::PcReplay>>,
    pc_combined: Vec<combined_runs::CombinedRun>,
    pc_suggestions: Vec<combined_runs::SuggestedChain>,
    pc_replays_loading: bool,
    pc_replays_generation: u64,
    /// Stopped games whose recordings are still being validated and registered.
    pc_replay_finalizers: std::collections::HashMap<std::path::PathBuf, std::thread::JoinHandle<()>>,
    pc_playback: Option<PcPlayback>,
    /// Active multi-segment `.podrace-run` playback sequence.
    combined_playback: Option<CombinedPlayback>,
    /// Plays PC recordings unseen, for jumps.
    pc_preparer: pc_watch::Preparer,
    /// When the solo PC run being played was started, across its resets.
    pc_session: u64,
    /// Auto-detected save-and-reset chains dismissed by the player this session.
    dismissed_suggestions: std::collections::HashSet<Vec<String>>,
    /// Inline combiner panel for manually assembling a `.podrace-run`.
    combine_picker: Option<CombinePicker>,
    /// Combined run whose unified Rooms list is expanded.
    open_combined_rooms: Option<std::path::PathBuf>,
    /// The runs played here are for others to watch live.
    sharing: Option<live_watch::Sharing>,
    /// Someone else's run, being watched live.
    watching: Option<live_watch::Watching>,
    /// The code typed to watch one, and how many seconds behind others are kept here.
    watch_code: String,
    watch_delay: u32,
    solo: Option<Solo>,
    /// Skip disc timing for solo runs (off by default, not saved).
    solo_fast_loads: bool,
    /// The replay path waiting on a second click of Delete.
    confirm_delete: Option<std::path::PathBuf>,
    /// The PC replay whose own game states the player is asked to trust.
    confirm_states: Option<std::path::PathBuf>,
    start_from: Option<StartFrom>,
    /// The run to go to on the Replays page.
    show_replay: Option<std::path::PathBuf>,
    /// The best time of each chapter in the saved replays.
    best: std::collections::HashMap<BestOf, runs::Best>,
    check: Option<RunningCheck>,
    /// The replays to check once nothing else runs, next one first.
    to_check: std::collections::VecDeque<std::path::PathBuf>,
    /// The ones among them nobody asked for: they play unseen so that jumps are quick from the start.
    unasked: std::collections::HashSet<std::path::PathBuf>,
    /// The run whose card asks how sharp its video should be.
    confirm_video: Option<std::path::PathBuf>,
    /// What of that run the video is to have.
    video_part: VideoPart,
    video: Option<Filming>,
    /// Counts the videos, so that an answer for one that was stopped isn't taken for the next.
    video_number: u64,
    video_saved: Option<SavedVideo>,
    /// The recordings whose list of attempts is open.
    open_attempts: std::collections::HashSet<std::path::PathBuf>,
    /// Folded runs of resets the player opened, by their newest replay's path.
    replay_filters: [ui::ReplayFilter; 2],
    open_resets: std::collections::HashSet<std::path::PathBuf>,
    /// How this copy was installed, so how it updates.
    install: update::Install,
    /// This program, as it was started (an update moves the running file aside).
    exe: Option<std::path::PathBuf>,
    /// A newer release: downloading, ready, or to download by hand.
    update: Option<update::Status>,
    news: ui::News,
    settings_tab: ui::SettingsTab,
    /// The GameCube adapter, as last read (the Controls page reads it every few seconds).
    adapter: Option<adapter::Status>,
    adapter_read_at: Option<std::time::Instant>,
    adapter_reading: bool,
    /// A rate change is waiting on Windows.
    adapter_applying: bool,
    /// The rate picked on the Controls page, until it's applied.
    adapter_choice: Option<u32>,
    /// Ask whether to share shaders: set after a run while the setting has never been chosen.
    ask_share_shaders: bool,
    /// The GameCube input waiting for a key press on the Controls page (its GCPadNew.ini key).
    binding: Option<&'static str>,
    /// The port the Controls page shows.
    controls_port: u8,
    /// The PC install as last checked, and the path it was checked at.
    pc_check: Option<(std::path::PathBuf, Result<pc::Install, pc::InstallError>)>,
    /// Finds what runs the PC game. Previews have one that isn't there.
    pc_runner: fn() -> Result<std::path::PathBuf, String>,
    /// Setting up Wine and starting the PC game.
    pc_starting: bool,
    /// The PC game, while it runs.
    pc_game: Option<pc::SoloGame>,
    /// Reads the controllers while the PC page shows its controls.
    pc_pads: Option<pc_pads::Watcher>,
    /// What the games say each player holds, and the window that shows it.
    inputs: Option<input_window::Inputs>,
    /// The Controls page's drawings of it, made when first shown, and how they move.
    input_preview: Option<(pad_art::Art, input_window::Moving)>,
    /// The PC action waiting for a key or button.
    pc_binding: Option<ui::PcBinding>,
    /// The stick calibration under way.
    pc_rolling: Option<pc_stick::Rolling>,
    /// The PC controls were drawn this frame.
    pc_controls_shown: bool,
    /// Linux setup checks and common-prefix game folder discovery for the PC tab.
    pc_linux: Option<pc_linux::Monitor>,
    /// Builds the GameCube game's shaders ahead of the first run.
    shader_prep: Option<shader_prep::Prep>,
    /// What they were last built for since Podrace opened.
    shaders_built: Option<shader_prep::Key>,
    opened: std::time::Instant,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        ui::style(&cc.egui_ctx);
        let dirs = settings::dirs();
        let settings = Settings::load(&dirs);
        let codes = Codes::load(&dirs);
        let _ = controls::ensure_defaults(&dirs.user);
        replays::migrate(&replays::root(&dirs.data));
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let disc_id = settings.disc.as_deref().and_then(disc::read_id);
        let install = update::install();
        update::clean_up(&install, &update_downloads(&dirs));
        let (data, events, wake) = (dirs.data.clone(), events_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            if shaders::fetch(&data) {
                let _ = events.send(Event::ShadersFetched);
                wake.request_repaint();
            }
        });
        let mut app =
            Self::assemble(dirs, settings, codes, disc_id, install, (events_tx, events_rx), ctx);
        if app.settings.check_updates {
            app.check_for_update(&cc.egui_ctx, UPDATE_RETRIES);
        }
        app
    }

    /// Whether asking GitHub again makes sense: no check, download or finished download would be lost.
    fn can_check_for_update(&self) -> bool {
        use update::Status::{Checking, Downloading, Ready};
        !matches!(self.update, Some(Checking | Downloading(_) | Ready(_)))
    }

    /// Looks for a newer release, trying again after each of `waits` while GitHub doesn't answer.
    fn check_for_update(&mut self, ctx: &egui::Context, waits: &'static [std::time::Duration]) {
        self.update = Some(update::Status::Checking);
        let (beta, events) = (self.settings.beta_updates, self.events_tx.clone());
        check_for_update(&self.install, &self.dirs, beta, waits, events, ctx.clone());
    }

    /// Reads the release notes from GitHub, on a thread of its own.
    fn load_news(&mut self) {
        if std::mem::replace(&mut self.news.loading, true) {
            return;
        }
        let (events, wake) = (self.events_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let _ = events.send(Event::News(update::recent()));
            wake();
        });
    }

    /// The app at rest on the Play page, with nothing started: `new` and the page previews.
    fn assemble(
        dirs: Dirs,
        settings: Settings,
        codes: Codes,
        disc_id: Option<DiscId>,
        install: update::Install,
        (events_tx, events_rx): (Sender<Event>, Receiver<Event>),
        ctx: egui::Context,
    ) -> Self {
        Self {
            dirs,
            saved: settings.clone(),
            settings,
            codes,
            page: Page::Play,
            setup: Default::default(),
            gc_mods: ModList::default(),
            pc_mods: ModList::default(),
            code_open: None,
            paste: None,
            events_tx,
            events_rx,
            wake: Arc::new(move || ctx.request_repaint()),
            asked: None,
            disc_id,
            join_code: String::new(),
            host_here: false,
            hosted: None,
            lobby: None,
            room_generation: 0,
            run_generation: 0,
            run: None,
            pending_signals: Vec::new(),
            log: Vec::new(),
            error: None,
            notice: None,
            ended: None,
            room_options: false,
            dolphin: None,
            replays: None,
            only_on_cards: Vec::new(),
            cards: Vec::new(),
            wii_guide: false,
            card_picked: None,
            copy_tried: Default::default(),
            installing_recorder: false,
            gc_combined: Vec::new(),
            gc_suggestions: Vec::new(),
            replays_loading: false,
            replays_generation: 0,
            last_sd_signature: None,
            sd_checked_at: None,
            sd_checking: false,
            console_copy: None,
            playback: None,
            pc_replays: None,
            pc_combined: Vec::new(),
            pc_suggestions: Vec::new(),
            pc_replays_loading: false,
            pc_replays_generation: 0,
            pc_replay_finalizers: Default::default(),
            pc_playback: None,
            combined_playback: None,
            pc_preparer: Default::default(),
            pc_session: 0,
            dismissed_suggestions: Default::default(),
            combine_picker: None,
            open_combined_rooms: None,
            sharing: None,
            watching: None,
            watch_code: String::new(),
            watch_delay: 0,
            solo: None,
            solo_fast_loads: false,
            confirm_delete: None,
            confirm_states: None,
            start_from: None,
            show_replay: None,
            best: Default::default(),
            check: None,
            to_check: Default::default(),
            unasked: Default::default(),
            confirm_video: None,
            video_part: VideoPart::All,
            video: None,
            video_number: 0,
            video_saved: None,
            open_attempts: Default::default(),
            replay_filters: Default::default(),
            open_resets: Default::default(),
            install,
            exe: std::env::current_exe().ok(),
            update: None,
            news: Default::default(),
            settings_tab: Default::default(),
            adapter: None,
            adapter_read_at: None,
            adapter_reading: false,
            adapter_applying: false,
            adapter_choice: None,
            ask_share_shaders: false,
            binding: None,
            controls_port: 1,
            pc_check: None,
            pc_runner: pc::find_runner,
            pc_starting: false,
            pc_game: None,
            pc_pads: None,
            inputs: input_window::Inputs::listen(),
            input_preview: Default::default(),
            pc_binding: None,
            pc_rolling: None,
            pc_controls_shown: false,
            pc_linux: None,
            shader_prep: None,
            shaders_built: None,
            opened: std::time::Instant::now(),
        }
    }

    /// Something that an update's restart would end.
    pub fn busy_for_update(&self) -> bool {
        self.run.is_some()
            || self.solo.is_some()
            || self.playback.is_some()
            || self.pc_playback.is_some()
            || self.dolphin.is_some()
            || self.pc_starting
            || self.pc_game.is_some()
            || self.video.is_some()
    }

    /// Installs the downloaded update and starts the new version. The window closes after.
    fn restart_to_update(&mut self, ctx: &egui::Context) {
        let Some(update::Status::Ready(ready)) = self.update.clone() else {
            return;
        };
        if self.busy_for_update() {
            self.error = Some("Close the game first, then restart to update.".into());
            return;
        }
        let Some(exe) = self.exe.clone() else {
            return;
        };
        // They run programs that the update replaces.
        self.pc_pads = None;
        self.shader_prep = None;
        match update::apply(&self.install, &ready, &exe, true) {
            Ok(()) => {
                self.update = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => self.update = Some(update::Status::Failed(e)),
        }
    }

    /// On closing: installs an update that's ready, for the next start.
    fn update_on_exit(&mut self) {
        self.pc_pads = None;
        self.finish_pc_games();
        for (_, worker) in self.pc_replay_finalizers.drain() {
            let _ = worker.join();
        }
        self.leave_on_exit();
        if let Some(copy) = self.console_copy.take() {
            let _ = copy.join();
        }
        let (Some(update::Status::Ready(ready)), Some(exe)) = (self.update.take(), &self.exe)
        else {
            return;
        };
        let _ = update::apply(&self.install, &ready, exe, false);
    }

    /// Tells the room server that the run is over, or it holds our seat for a while and the room is
    /// full if we come back.
    fn leave_on_exit(&mut self) {
        let in_run = self.run.as_ref().is_some_and(|run| !run.peer_ended);
        let Some(lobby) = self.lobby.take().filter(|l| in_run && !l.offline) else {
            return;
        };
        lobby.room.send(ClientMsg::Ended {
            reason: "closed Podrace".into(),
        });
        // The connection sends what's queued, then closes.
        drop(lobby);
        let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while let Ok(event) = self
            .events_rx
            .recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
        {
            if matches!(event, Event::Disconnected(g, _) if g == self.room_generation) {
                break;
            }
        }
    }

    // on_exit already requested Stop for linked games and replays. Keep
    // their pipes and the host's room lock alive until the game is done,
    // then keep the host's saves and finish the replay. A solo game plays
    // on without Podrace.
    fn finish_pc_games(&mut self) {
        if let Some(RunningGame::Pc(game)) = self.run.as_ref().and_then(|r| r.game.as_ref()) {
            if !game.wait_for_exit() {
                return; // Leave the host recovery marker for the next room.
            }
            if self.lobby.as_ref().is_some_and(|l| l.seat == 0) {
                self.keep_host_saves();
            }
            if let Some(path) = self.run.as_mut().and_then(|r| r.replay.take()) {
                self.finish_pc_replay(path, false, false);
            }
        }
        self.pc_preparer.close(&self.dirs.data);
        if self.watching.take().is_some_and(|watching| watching.playing() && watching.wait_for_exit()) {
            pc_saves::cleanup(&pc_saves::playback_dir(&self.dirs.data));
        }
        if let Some(game) = self.pc_playback.as_ref().and_then(|p| p.game.as_ref()) {
            if game.wait_for_exit() {
                pc_saves::cleanup(&pc_saves::playback_dir(&self.dirs.data));
            }
        }
    }

    /// Whether Podrace Dolphin's window is still open. It shares the runs' emulator data, so the
    /// lobby holds back I'm ready until it closes.
    fn dolphin_open(&mut self, ctx: &egui::Context) -> bool {
        let open = self
            .dolphin
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)));
        if open {
            // Notice it closing without waiting for input.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        } else {
            self.dolphin = None;
        }
        open
    }

    /// The PC install as checked at the chosen path, checking it again when the path changed.
    fn pc_install(&mut self) -> Option<&Result<pc::Install, pc::InstallError>> {
        let path = self.settings.pc_game.clone()?;
        if self.pc_check.as_ref().is_none_or(|(at, _)| *at != path) {
            let checked = pc::check(&path);
            self.pc_check = Some((path, checked));
        }
        self.pc_check.as_ref().map(|(_, checked)| checked)
    }

    /// Forgets a failed check, so a folder that has been fixed or plugged back in is looked at again.
    fn recheck_pc_install(&mut self) {
        if matches!(self.pc_check, Some((_, Err(_)))) {
            self.pc_check = None;
        }
    }

    /// Whether the PC game is still running.
    fn pc_running(&mut self, ctx: &egui::Context) -> bool {
        if pc::WINE || self.pc_game.is_none() {
            return self.pc_game.is_some();
        }
        let running = self.poll_pc_game();
        if running {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        } else if self.pc_starting || self.error.is_some() {
            ctx.request_repaint();
        }
        running
    }

    fn poll_pc_game(&mut self) -> bool {
        let Some(game) = self.pc_game.as_mut() else {
            return false;
        };
        match game.try_wait() {
            Ok(None) => return true,
            Ok(Some(status)) => {
                let log = game.log.clone();
                let code = status.code();
                let replay = game.replay.take();
                let recording = replay.clone();
                let ended = game.ended().filter(|_| code != Some(pc::CRASH_CODE));
                self.pc_game = None;
                if let Some(path) = replay {
                    self.finish_pc_replay(path, matches!(code, Some(0 | pc::RESET_CODE)), true);
                }
                // The game's fast reset (Ctrl+Shift+R) closes it with code 4.
                if code == Some(pc::RESET_CODE) {
                    self.start_pc(true, pc::dxvk_passed(&log));
                    return false;
                }
                self.share_over();
                self.ended = Some(Ending::of_solo(code, ended.as_deref(), false, recording, log, true));
            }
            Err(_) => {
                let replay = game.replay.take();
                self.ended = Some(Ending::of_solo(None, None, false, replay.clone(), game.log.clone(), true));
                self.pc_game = None;
                self.share_over();
                if let Some(path) = replay {
                    self.finish_pc_replay(path, false, true);
                }
            }
        }
        false
    }

    /// Starts the PC game solo, off the UI thread: Wine's first run sets up its prefix. `again`: it was just
    /// reset, so this goes on with the same run.
    fn start_pc(&mut self, again: bool, dxvk_passed: bool) {
        (self.error, self.ended) = (None, None);
        if self.lobby.is_some() || self.run.is_some() {
            self.error = Some("Leave the room first.".into());
            return;
        }
        if self.solo.is_some() {
            self.error = Some("Close your solo run first.".into());
            return;
        }
        if self.playback.is_some() || self.pc_playback.is_some() {
            self.error = Some("Close the replay first.".into());
            return;
        }
        if self.watching.is_some() {
            self.error = Some("Stop watching first.".into());
            return;
        }
        let Some(Ok(install)) = self.pc_install().cloned() else {
            return;
        };
        let prefix = pc::prefix(&self.dirs.data);
        if let Some(why) = pc::launch_blocker(&prefix, &install, &self.dirs.data.join("pc-game.log")) {
            self.error = Some(why);
            return;
        }
        self.load_mods(RoomMode::Pc);
        let mods = match self.picked_mods(RoomMode::Pc) {
            Ok(mods) => mods,
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        let used: Vec<_> = mods.iter().map(|m| mods::Used::new(RoomMode::Pc, m, &[0])).collect();
        self.pc_starting = true;
        self.settings.save(&self.dirs);
        let display = self.settings.pc_display();
        let controls = self.settings.pc_controls(self.settings.pc_players);
        let skip_intro = self.settings.pc_skip_intro;
        let started = replays::now();
        if !again {
            self.pc_session = started;
        }
        let record = (self.settings.pc_record_solo || self.shares(RoomMode::Pc)).then(|| {
            let meta = pc_replays::PcMeta {
                game: podrace_proto::PC_JP_1_0.to_string(),
                version: VERSION.to_string(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started,
                session: self.pc_session,
                room: String::new(),
                seat: 0,
                me: self.settings.name.trim().to_string(),
                partner: String::new(),
                solo: true,
                baby_menu: false,
                all_effects: true,
                delay: 0,
                exe_sha256: pc::JP_SHA256.to_string(),
                commit: pc_replays::commit(),
            };
            (pc_replays::root(&self.dirs.data), meta)
        });
        let log = self.dirs.data.join("pc-game.log");
        let tx = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(log.parent().unwrap_or(&log));
            let start = || {
                // Asked to record, so it doesn't start a run that wouldn't be.
                let replay = match record {
                    Some((root, meta)) => Some(
                        pc_saves::solo(&install.root)
                            .and_then(|saves| pc_replays::create(&root, &meta, &used, &saves))
                            .map_err(|e| format!("Couldn't start recording: {e}. To play without a replay, turn off Save a replay on Play."))?,
                    ),
                    None => None,
                };
                pc::launch(
                    &install, &prefix, &log, display, &controls, &mods, replay.clone(), skip_intro, dxvk_passed,
                )
                .inspect_err(|_| {
                    if let Some(path) = &replay {
                        let _ = pc_replays::delete(path);
                    }
                })
            };
            let _ = tx.send(Event::PcStarted(start()));
            wake();
        });
    }

    fn open_dolphin(&mut self) {
        let Some(emulator) = game::find_emulator(&self.settings) else {
            self.error = Some("The emulator isn't beside Podrace.".into());
            return;
        };
        let Some(dolphin) = game::find_dolphin(&emulator) else {
            self.error = Some("Podrace Dolphin isn't beside the emulator.".into());
            return;
        };
        let room = self.lobby.as_ref().filter(|_| self.uses_synced_room_settings());
        let dual_core = room.map_or(self.settings.dual_core, |lobby| lobby.room_settings.dual_core);
        let fast_loads = room.map_or(self.solo_fast_loads, |lobby| lobby.room_settings.fast_loads);
        // The graphics settings may change there, which changes what a game compiles.
        self.shader_prep = None;
        self.shaders_built = None;
        match game::open_dolphin(&dolphin, &self.settings, &self.dirs.user, dual_core, fast_loads) {
            Ok(child) => self.dolphin = Some(child),
            Err(e) => self.error = Some(format!("Couldn't open Podrace Dolphin: {e}")),
        }
    }

    fn player_for(&self, mode: RoomMode) -> PlayerInfo {
        match mode {
            RoomMode::GameCube => PlayerInfo {
                name: self.settings.name.trim().to_string(),
                version: VERSION.to_string(),
                game: self.disc_id.as_ref().map(|d| d.game.clone()),
                revision: self.disc_id.as_ref().map(|d| d.revision),
                codes: self.codes.hash(),
                link: Some(podrace_proto::LINK_COMPAT),
                player_ports: true,
                room_settings: true,
                mods: Some(mods::game_keys(mode, self.mod_list(mode))),
            },
            RoomMode::Pc => PlayerInfo {
                name: self.settings.name.trim().to_string(),
                version: VERSION.to_string(),
                game: Some(podrace_proto::PC_JP_1_0.to_string()),
                revision: None,
                codes: None,
                link: Some(podrace_proto::LINK_COMPAT),
                player_ports: false,
                room_settings: true,
                mods: Some(mods::game_keys(mode, self.mod_list(mode))),
            },
        }
    }

    fn mods(&self, game: RoomMode) -> &ModList {
        match game {
            RoomMode::GameCube => &self.gc_mods,
            RoomMode::Pc => &self.pc_mods,
        }
    }

    fn mods_mut(&mut self, game: RoomMode) -> &mut ModList {
        match game {
            RoomMode::GameCube => &mut self.gc_mods,
            RoomMode::Pc => &mut self.pc_mods,
        }
    }

    /// Reads this game's mods again: someone writing one rebuilds them while Podrace is open.
    fn load_mods(&mut self, game: RoomMode) {
        let (found, broken) = match game {
            RoomMode::GameCube => {
                let (all, broken) = gc_mods::list(&self.settings, &self.dirs.data);
                (Ok(all), broken)
            }
            RoomMode::Pc => {
                let (added, broken) = mod_files::list(game, &self.dirs.data);
                (mods::all(added), broken)
            }
        };
        let list = self.mods_mut(game);
        (list.found, list.broken) = (Some(found), broken);
    }

    fn mod_list(&self, game: RoomMode) -> &[mods::Mod] {
        match &self.mods(game).found {
            Some(Ok(mods)) => mods,
            _ => &[],
        }
    }

    /// This mod with its options as this player set them.
    fn with_options(&self, game: RoomMode, module: &mods::Mod) -> mods::Mod {
        let set = self.settings.mod_options(game).get(&module.id);
        mods::Mod { set: set.map(|set| module.options.changed(set)).unwrap_or_default(), ..module.clone() }
    }

    /// The mods this player turned on. With none on, it doesn't matter whether the list can be read.
    fn picked_mods(&self, game: RoomMode) -> Result<Vec<mods::Mod>, String> {
        let on = self.settings.mods(game);
        match &self.mods(game).found {
            Some(Err(why)) if !on.is_empty() => Err(why.clone()),
            _ => {
                let mods: Vec<_> = mods::pick(self.mod_list(game), on)?
                    .iter()
                    .map(|m| self.with_options(game, m))
                    .collect();
                mods::options_fit(game, &mods)?;
                Ok(mods)
            }
        }
    }

    /// The mods a room runs in both games and those only this player sees, or why it can't start.
    fn room_mods(
        &self,
        peer: &PlayerInfo,
    ) -> Result<(Vec<mods::Mod>, Vec<mods::Mod>), String> {
        let Some(lobby) = &self.lobby else { return Ok(Default::default()) };
        let game = lobby.mode;
        // None of what a GameCube guest has on runs here, so it doesn't matter if they have it.
        let picked = match game {
            RoomMode::GameCube if lobby.seat != 0 => Vec::new(),
            _ => self.picked_mods(game)?,
        };
        let (mine, looks): (Vec<_>, Vec<_>) = picked.into_iter().partition(|m| m.shared(game));
        if !lobby.room_settings_sync {
            return match mine.first().filter(|_| lobby.seat == 0) {
                Some(m) => Err(format!(
                    "This room server is too old for mods. Turn off {} to play here.",
                    m.name
                )),
                None => Ok((Vec::new(), looks)),
            };
        }
        if lobby.seat == 0 && !lobby.mod_options_supported {
            if let Some(m) = mine.iter().find(|m| !m.set.is_empty()) {
                return Err(format!(
                    "This room server is too old to pass on a mod's options. Reset those of {} to their defaults to play here.",
                    m.name
                ));
            }
        }
        let shared = mods::for_room(game, self.mod_list(game), &lobby.room_settings, peer)?;
        Ok((shared, looks))
    }

    /// Tells the partner which mods change only what we see and which others we have, once they are
    /// here and whenever it changes. Both ready up after that, so both replays have the same list.
    fn tell_mods(&mut self) {
        let Some(game) = self.lobby.as_ref().map(|l| l.mode) else { return };
        let looks: Vec<_> = self
            .picked_mods(game)
            .unwrap_or_default()
            .into_iter()
            .filter(|m| !m.shared(game))
            .collect();
        let message = mods::to_message(game, &looks, self.mod_list(game));
        let Some(lobby) = &mut self.lobby else { return };
        // An older Podrace would hand the message to its game.
        let knows = lobby.peer.as_ref().is_some_and(|p| p.player.mods.is_some());
        let told = lobby.told_mods.as_ref() == Some(&message);
        if self.run.is_some() || !knows || told {
            return;
        }
        if lobby.ready {
            lobby.ready = false;
            lobby.room.send(ClientMsg::Ready { ready: false, swapped: lobby.swapped });
        }
        lobby.room.send(ClientMsg::Signal { data: message.clone() });
        lobby.told_mods = Some(message);
    }

    fn local_room_settings(&self, game: RoomMode) -> RoomSettings {
        // A mod this Podrace doesn't have stops the run before it starts (room_mods).
        let mut mods: Vec<_> = self
            .mod_list(game)
            .iter()
            .filter(|m| m.shared(game) && self.settings.mods(game).contains(&m.id))
            .map(|m| self.with_options(game, m))
            .collect();
        if mods::options_fit(game, &mods).is_err() {
            // More than a message to the server holds, which stops the run too.
            mods.iter_mut().for_each(|m| m.set.clear());
        }
        let mods: Vec<_> = mods.iter().map(mods::Mod::room_mod).collect();
        if game == RoomMode::Pc {
            // A PC room only carries the PC game's own options.
            return RoomSettings {
                baby_menu: mods.iter().any(|m| m.id == mods::BABY_MENU),
                mods,
                ..RoomSettings::default()
            };
        }
        RoomSettings {
            pause_rollback_on_dropout: self.settings.pause_rollback_on_dropout,
            dual_core: self.settings.dual_core,
            fast_loads: self.lobby.as_ref().is_some_and(|lobby| {
                lobby.seat == 0 && lobby.fast_loads_supported && lobby.fast_loads
            }),
            nametags: mods.iter().any(|m| m.id == mods::NAMETAGS),
            codes_ini: self.codes.active_ini(),
            code_names: self.codes.active_names(),
            spectator: false,
            baby_menu: false,
            mods,
        }
    }

    fn sync_host_room_settings(&mut self) {
        let Some(game) = self.lobby.as_ref().map(|l| l.mode) else { return };
        if self.run.is_some() {
            return;
        }
        let next = self.local_room_settings(game);
        if let Some(lobby) = &mut self.lobby {
            if lobby.seat == 0 && lobby.room_settings_sync && lobby.room_settings != next {
                lobby.ready = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = false;
                }
                lobby.room_settings = next.clone();
                lobby.room.send(ClientMsg::SetRoomSettings { settings: next });
            }
        }
    }

    fn uses_synced_room_settings(&self) -> bool {
        self.lobby.as_ref().is_some_and(|lobby| {
            lobby.mode == RoomMode::GameCube
                && lobby.room_settings_sync
                && lobby
                    .peer
                    .as_ref()
                    .map_or(true, |peer| peer.player.room_settings)
        })
    }

    fn ready_to_connect(&mut self, mode: RoomMode) -> Result<(), String> {
        if self.settings.name.trim().is_empty() {
            return Err("Enter your name.".into());
        }
        match mode {
            RoomMode::GameCube => self.ready_to_play(),
            RoomMode::Pc => {
                let install = match self.pc_install().cloned() {
                    Some(Ok(install)) => install,
                    Some(Err(why)) => return Err(why.to_string()),
                    None => return Err("Choose your PC game folder first.".into()),
                };
                if !pc::WINE {
                    pc::find_runner()?;
                }
                let prefix = pc::prefix(&self.dirs.data);
                if let Some(why) = pc::launch_blocker(&prefix, &install, &self.dirs.data.join("pc-run.log")) {
                    return Err(why);
                }
                Ok(())
            }
        }
    }

    /// The disc and the emulator are there to start the game.
    fn ready_to_play(&self) -> Result<(), String> {
        match &self.disc_id {
            None => return Err("Choose your LEGO Star Wars disc image.".into()),
            Some(id) if id.game != disc::LSW1 => {
                return Err(format!(
                    "That disc is {}, not LEGO Star Wars: The Video Game (USA, {}).",
                    id.game,
                    disc::LSW1
                ))
            }
            _ => {}
        }
        if game::find_emulator(&self.settings).is_none() {
            return Err(
                "The emulator (podrace-emu) isn't beside Podrace. Set it in Settings.".into(),
            );
        }
        Ok(())
    }

    fn connect(&mut self, mode: RoomMode, room: Option<String>) {
        (self.error, self.ended) = (None, None);
        if self.lobby.is_some() {
            self.error = Some("Leave your current room first.".into());
            return;
        }
        if self.playback.is_some() || self.pc_playback.is_some() {
            self.error = Some("Close the replay first.".into());
            return;
        }
        if self.watching.is_some() {
            self.error = Some("Stop watching first.".into());
            return;
        }
        if self.solo.is_some() {
            self.error = Some("Close your solo run first.".into());
            return;
        }
        if self.pc_starting || self.pc_game.is_some() {
            self.error = Some("Close the PC game first.".into());
            return;
        }
        if let Err(e) = self.ready_to_connect(mode) {
            self.error = Some(e);
            return;
        }
        let pc_lock = if mode == RoomMode::Pc {
            match pc_saves::open_room(&self.dirs.data) {
                Ok(lock) => Some(lock),
                Err(e) => {
                    self.error = Some(format!("Couldn't open the PC co-op folder: {e}"));
                    return;
                }
            }
        } else {
            None
        };
        if room.is_some() || self.sharing.as_ref().is_some_and(|s| s.mode != mode) {
            self.sharing = None; // Only a room's host can.
        }
        self.load_mods(mode);
        self.settings.save(&self.dirs);
        let url = if self.host_here && room.is_none() {
            if let Err(e) = self.start_hosting() {
                self.error = Some(e);
                return;
            }
            vec![format!("ws://127.0.0.1:{}", self.settings.host_port)]
        } else {
            net::server_urls(self.settings.server())
        };
        let wake = self.wake.clone();
        self.room_generation += 1;
        let room_conn = net::connect(
            url.clone(),
            room,
            self.player_for(mode),
            None,
            self.room_generation,
            self.events_tx.clone(),
            move || wake(),
        );
        self.log.clear();
        let initial_settings = self.local_room_settings(mode);
        self.lobby = Some(Lobby {
            mode,
            room: room_conn,
            code: None,
            seat: 0,
            id: String::new(),
            peer: None,
            ready: false,
            player_ports: false,
            swapped: false,
            room_settings_sync: false,
            fast_loads_supported: false,
            mod_options_supported: false,
            room_settings: initial_settings,
            fast_loads: false,
            chat: String::new(),
            offline: false,
            urls: url,
            resume: None,
            reconnect: None,
            held_signals: Vec::new(),
            host_gone: false,
            host_saves: None,
            _pc_lock: pc_lock,
            restart: false,
            session: 0,
            same_session: false,
            starting: false,
            told_mods: None,
        });
    }

    /// Offline mid-run with a seat the server holds: try to take it back when it's time.
    fn reconnect_room(&mut self, ctx: &egui::Context) {
        let mode = self.lobby.as_ref().map_or(RoomMode::GameCube, |l| l.mode);
        let player = self.player_for(mode);
        let Some(lobby) = &mut self.lobby else { return };
        let Some(reconnect) = &lobby.reconnect else {
            return;
        };
        let now = std::time::Instant::now();
        if now < reconnect.at {
            ctx.request_repaint_after(reconnect.at - now);
            return;
        }
        let (Some(code), Some(token)) = (lobby.code.clone(), lobby.resume.clone()) else {
            lobby.reconnect = None;
            return;
        };
        // Due again only once this attempt fails (Event::Disconnected).
        lobby.reconnect.as_mut().unwrap().at = reconnect.until;
        let wake = self.wake.clone();
        self.room_generation += 1;
        lobby.room = net::connect(
            lobby.urls.clone(),
            Some(code),
            player,
            Some(token),
            self.room_generation,
            self.events_tx.clone(),
            move || wake(),
        );
    }

    fn start_hosting(&mut self) -> Result<(), String> {
        if self.hosted.is_some() {
            return Ok(());
        }
        let addr = SocketAddr::from(([0, 0, 0, 0], self.settings.host_port));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind(addr))
            .map_err(|e| format!("Couldn't open port {}: {e}", self.settings.host_port))?;
        runtime.spawn(podrace_server::serve(listener));
        self.hosted = Some(runtime);
        Ok(())
    }

    fn leave(&mut self) {
        if let Some(run) = &mut self.run {
            run.stop("the other player left the room");
        }
        self.lobby = None;
        self.share_over();
        self.pending_signals.clear();
        if let Some(runtime) = self.hosted.take() {
            runtime.shutdown_background();
        }
    }

    /// Leaves a room that went away during the run. True if it had.
    fn leave_gone_room(&mut self) -> bool {
        let Some(lobby) = &self.lobby else { return false };
        if lobby.offline {
            self.leave();
            self.error = Some("Lost the room server.".into());
        } else if lobby.host_gone {
            self.leave();
            self.notice = Some("The host closed the room.".into());
        } else {
            return false;
        }
        true
    }

    fn compatible(&self, peer: &PlayerInfo) -> Result<(), String> {
        let mode = self.lobby.as_ref().map_or(RoomMode::GameCube, |l| l.mode);
        let mine = self.player_for(mode);
        let sync = self.lobby.as_ref().is_some_and(|l| l.room_settings_sync);
        compatible_players(&mine, peer, sync)?;
        self.room_mods(peer).map(|_| ())
    }

    fn load_pc_replays(&mut self) {
        if self.pc_replays.is_some() || self.pc_replays_loading || !self.pc_replay_finalizers.is_empty() {
            return;
        }
        self.pc_replays_loading = true;
        let generation = self.pc_replays_generation;
        let data = self.dirs.data.clone();
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let recordings = pc_replays::recordings(&data);
            let combined = combined_runs::list(&pc_replays::root(&data), combined_runs::Platform::Pc);
            let mut suggestions = combined_runs::detect_chains_from_pc(&recordings, &combined);
            let list = pc_replays::together(recordings);
            // Those that are one run already need nothing.
            suggestions.retain(|chain| {
                let whole = |run: &pc_replays::PcReplay| {
                    let paths = run.paths();
                    chain.paths.iter().all(|path| paths.contains(path))
                };
                !list.iter().any(whole)
            });
            if events
                .send(Event::PcReplaysListed(generation, list, combined, suggestions))
                .is_ok()
            {
                wake();
            }
        });
    }

    fn invalidate_pc_replays(&mut self) {
        self.pc_replays = None;
        self.pc_replays_generation += 1;
    }

    /// `closed`: the game ended by itself, so its replay should be whole.
    fn finish_pc_replay(&mut self, path: std::path::PathBuf, closed: bool, solo: bool) {
        if self.pc_replay_finalizers.contains_key(&path) {
            return;
        }
        // A crashed recording may need these for reset continuity. Read them before
        // another game can change them, while the worker validates the recording itself.
        let saves = if solo {
            self.pc_install().and_then(|install| install.as_ref().ok())
                .map(|install| pc_saves::solo(&install.root))
        } else {
            Some(pc_saves::read(&pc_saves::run_dir(&self.dirs.data)))
        };
        self.invalidate_pc_replays();
        let (data, events, wake) = (self.dirs.data.clone(), self.events_tx.clone(), self.wake.clone());
        let recording = path.clone();
        let worker = std::thread::spawn(move || {
            let result = pc_replays::finalize(&data, &recording, saves);
            if events.send(Event::PcReplayFinalized(recording, closed, result)).is_ok() {
                wake();
            }
        });
        self.pc_replay_finalizers.insert(path, worker);
    }

    fn load_replays(&mut self) {
        if self.replays.is_some() || self.replays_loading {
            return;
        }
        self.replays_loading = true;
        let generation = self.replays_generation;
        let root = replays::root(&self.dirs.data);
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            // First, so a card that changes while it's read is read again.
            let signature = console_replays::sd_signature();
            let mounts = sd_cards::mounts();
            let mut replays = replays::list(&root);
            let roots: Vec<_> = mounts.iter().map(|m| m.root.clone()).collect();
            let mut only_on_cards = console_replays::list(&roots, &root, &replays);
            only_on_cards.retain(|run| !run.copied);
            let combined = combined_runs::list(&root, combined_runs::Platform::Gc);
            let suggestions = combined_runs::detect_chains_from_gc(&replays, &combined);
            replays.extend(only_on_cards.iter().map(console_replays::Run::replay));
            replays::sort(&mut replays);
            let cards = sd_cards::cards(&mounts);
            let list = ReplayList { replays, cards, only_on_cards, combined, suggestions, signature };
            if events.send(Event::ReplaysListed(generation, list)).is_ok() {
                wake();
            }
        });
    }

    /// Finds the best chapters, after a list was read.
    fn replays_changed(&mut self) {
        self.find_best();
        let gone = |s: &StartFrom| !s.path.is_file();
        if self.start_from.as_ref().is_some_and(gone) {
            self.start_from = None;
        }
    }

    fn open_splits(&mut self, path: std::path::PathBuf) {
        let took = |r: &replays::RoomSplit| replays::frames_ms(r.duration_frames(), false);
        let (rooms, room_times) = if self.settings.play_pc {
            let run = self.pc_replays.iter().flatten().find(|r| r.path == path);
            let paths = run.map_or_else(|| vec![path.clone()], pc_replays::PcReplay::paths);
            let rooms = pc_replays::rooms(&paths).unwrap_or_default();
            let times = rooms.iter().map(took).collect();
            (rooms, times)
        } else {
            let (rooms, clock) = replays::timed_rooms(&path).unwrap_or_default();
            let times = rooms.iter().map(|r| clock.between(r.start_frame, r.end_frame)).collect();
            (rooms, times)
        };
        self.start_from = Some(StartFrom { path, chapter: None, rooms, room_times, time_text: String::new() });
    }

    fn find_best(&mut self) {
        self.best.clear();
        let mut add = |of: BestOf, runs: &mut dyn Iterator<Item = &runs::Run>| {
            let best = self.best.entry(of).or_default();
            runs.for_each(|run| best.add(run));
        };
        for replay in self.replays.iter().flatten() {
            add(replay.best_of(), &mut replay.attempts.iter().map(|a| &a.run).chain(&replay.run));
        }
        for replay in self.pc_replays.iter().flatten() {
            add(replay.best_of(), &mut replay.attempts.iter().map(|a| &a.run).chain(&replay.run));
        }
    }

    /// Whether anything runs that a check would slow down.
    fn busy(&mut self) -> bool {
        self.lobby.is_some() || self.video.is_some() || self.in_game()
    }

    fn in_game(&mut self) -> bool {
        let dolphin = self.dolphin.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)));
        dolphin
            || self.run.is_some()
            || self.solo.is_some()
            || self.playback.is_some()
            || self.pc_playback.is_some()
            || self.watching.is_some()
            || self.pc_game.is_some()
            || self.pc_starting
    }

    /// Builds the GameCube game's shaders before a start would wait for them, while no game runs.
    fn prepare_shaders(&mut self, ctx: &egui::Context) {
        if self.settings.play_pc || self.in_game() {
            self.shader_prep = None;
            return;
        }
        // The window first.
        let settle = std::time::Duration::from_millis(500);
        if let Some(left) = settle.checked_sub(self.opened.elapsed()).filter(|left| !left.is_zero()) {
            ctx.request_repaint_after(left);
            return;
        }
        let emulator = game::find_emulator(&self.settings);
        let Some(key) = emulator.and_then(|emulator| shader_prep::Key::new(emulator, &self.settings)) else { return };
        if self.shaders_built.as_ref() == Some(&key) || self.shader_prep.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        // The old one goes first, as both write to the same cache.
        self.shader_prep = None;
        let (events, wake, of) = (self.events_tx.clone(), self.wake.clone(), key.clone());
        self.shader_prep = Some(shader_prep::Prep::start(key, &self.dirs.data, &self.dirs.user, move || {
            let _ = events.send(Event::ShadersBuilt(of));
            wake();
        }));
    }

    /// Starts the next check when nothing else runs, and stops one when something does. It goes on from
    /// there later.
    fn run_checks(&mut self) {
        if self.busy() {
            if let Some(check) = self.check.take() {
                self.to_check.push_front(check.path);
            }
            return;
        }
        if self.check.is_some() || self.to_check.is_empty() || self.settings.disc.is_none() {
            return;
        }
        let path = self.to_check.pop_front().unwrap();
        let Some(replay) = replays::load(&path) else { return };
        let attempt = replay.attempt().cloned();
        let started = self.replay_plan(&replay, attempt, 0, false).and_then(|(plan, _)| {
            let (events, wake, of) = (self.events_tx.clone(), self.wake.clone(), path.clone());
            let progress = move |fraction| {
                let _ = events.send(Event::CheckProgress(of.clone(), fraction));
                wake();
            };
            let (events, wake, of) = (self.events_tx.clone(), self.wake.clone(), path.clone());
            let done = move |result| {
                let _ = events.send(Event::Checked(of, result));
                wake();
            };
            game::Checker::start(&self.settings, &self.dirs.user, &plan, progress, done)
        });
        match started {
            Ok(checker) => self.check = Some(RunningCheck { path, fraction: 0.0, _checker: checker }),
            Err(why) if self.unasked.remove(&path) => self.log.push(format!("Couldn't prepare that replay: {why}")),
            Err(why) => self.error = Some(format!("Couldn't check that replay: {why}")),
        }
    }

    fn check_replay(&mut self, path: std::path::PathBuf) {
        self.unasked.remove(&path);
        let checking = self.check.as_ref().is_some_and(|c| c.path == path);
        if !checking && !self.to_check.contains(&path) {
            self.to_check.push_back(path);
        }
    }

    /// Stores the moments of a new recording to jump to, once nothing else runs.
    fn prepare_replay(&mut self, path: std::path::PathBuf) {
        let worth = replays::load(&path).is_some_and(|r| r.frames > 600);
        if worth && !self.to_check.contains(&path) {
            self.unasked.insert(path.clone());
            self.to_check.push_back(path);
        }
    }

    fn cancel_check(&mut self, path: &std::path::Path) {
        self.unasked.remove(path);
        self.to_check.retain(|p| p != path);
        if self.check.as_ref().is_some_and(|c| c.path == path) {
            self.check = None;
        }
    }

    /// Whether a video can start now, and why not if so.
    fn video_blocked(&mut self) -> Option<&'static str> {
        if self.video.is_some() {
            Some("Another video is still being saved.")
        } else if self.in_game() || self.lobby.is_some() {
            Some("Close the game first to save a video.")
        } else {
            None
        }
    }

    /// Finds the encoder that works here and whatever else `ready` has to find, off this thread: it encodes
    /// a few pictures with each encoder until one works. The games start once that is known.
    fn begin_video(
        &mut self,
        filming: Filming,
        ready: impl FnOnce() -> Result<Option<Box<pc_watch::Run>>, String> + Send + 'static,
    ) {
        self.video_number += 1;
        let (events, wake, number, wanted) = (self.events_tx.clone(), self.wake.clone(), self.video_number, filming.wish.clone());
        std::thread::spawn(move || {
            let found = video::find_ffmpeg()
                .ok_or_else(|| video::NO_FFMPEG.to_owned())
                .and_then(|ffmpeg| {
                    let encoder = video::choose_encoder(&ffmpeg, &wanted)?;
                    let at_once = video::at_once(&ffmpeg, &encoder, &wanted);
                    Ok((encoder, at_once, ffmpeg, ready()?))
                });
            let _ = events.send(Event::VideoReady(number, found));
            wake();
        });
        self.video = Some(filming);
    }

    /// Saves a GameCube run, or one attempt in its recording, as a video file. `range`: the first and the last
    /// of the recording's frames that it has, if not all.
    fn save_video(
        &mut self,
        path: std::path::PathBuf,
        attempt: Option<console_replays::Attempt>,
        range: Option<(u32, u32)>,
        out: std::path::PathBuf,
    ) {
        self.error = None;
        self.confirm_video = None;
        self.video_saved = None;
        if let Some(why) = self.video_blocked() {
            self.error = Some(why.into());
            return;
        }
        let Some(replay) = replays::load(&path) else {
            self.error = Some("Couldn't open that GameCube replay file.".into());
            return;
        };
        let all = attempt.as_ref().map_or((0, replay.frames.saturating_sub(1)), |a| (a.start, a.end.saturating_sub(1)));
        let range = range.map(|(first, last)| (first.max(all.0), last.min(all.1)));
        let (first, last) = range.unwrap_or(all);
        if first > last {
            self.error = Some("That part isn't in the run.".into());
            return;
        }
        let frames = last - first + 1;
        let plan = match self.replay_plan(&replay, attempt, 0, false) {
            Ok((plan, note)) => {
                self.notice = note;
                plan
            }
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        let height = u32::from(self.settings.video_height);
        let wish = video::Wish { out, width: video::width(height, self.settings.aspect == 1), height };
        // A GameCube shows 59.94 pictures a second.
        let rate = 60.0 / 1.001;
        let filming = Filming {
            path,
            wish,
            rate,
            seconds: f64::from(frames) / rate,
            began: std::time::Instant::now(),
            frames,
            parts: game::video_parts(frames),
            range,
            shortest: pc_watch::SHORTEST_PIECE,
            plan: Some(FilmPlan::Gc(plan)),
            made: None,
        };
        self.begin_video(filming, || Ok(None));
    }

    /// Saves a combined GameCube run as a video file: its recordings, one after the other, with nothing between.
    fn save_gc_run_video(&mut self, run: std::path::PathBuf, out: std::path::PathBuf) {
        self.error = None;
        self.confirm_video = None;
        self.video_saved = None;
        if let Some(why) = self.video_blocked() {
            self.error = Some(why.into());
            return;
        }
        let (files, paths) = match combined_runs::extract_for_playback(&run) {
            Ok((_, files, paths)) => (files, paths),
            Err(e) => {
                self.error = Some(format!("Couldn't open combined run: {e}"));
                return;
            }
        };
        let mut plans = Vec::new();
        for path in &paths {
            let Some(replay) = replays::load(path) else {
                self.error = Some("Couldn't open a recording of that run.".into());
                return;
            };
            match self.replay_plan(&replay, None, 0, false) {
                Ok((plan, note)) => {
                    self.notice = note;
                    plans.push((plan, replay.frames));
                }
                Err(why) => {
                    self.error = Some(why);
                    return;
                }
            }
        }
        let frames: u32 = plans.iter().map(|(_, frames)| frames).sum();
        let height = u32::from(self.settings.video_height);
        let wish = video::Wish { out, width: video::width(height, self.settings.aspect == 1), height };
        let rate = 60.0 / 1.001;
        let filming = Filming {
            path: run,
            wish,
            rate,
            seconds: f64::from(frames) / rate,
            began: std::time::Instant::now(),
            frames,
            // Each takes two or three cores with its encoder.
            parts: std::thread::available_parallelism().map_or(1, |cores| cores.get() / 4).clamp(1, video::MOST_AT_ONCE),
            range: None,
            shortest: pc_watch::SHORTEST_PIECE,
            plan: Some(FilmPlan::GcRun(plans, files)),
            made: None,
        };
        self.begin_video(filming, || Ok(None));
    }

    /// Saves a PC run as a video file: its recordings, one after the other.
    fn save_pc_video(&mut self, source: pc_watch::Source, range: Option<(u32, u32)>, out: std::path::PathBuf) {
        self.error = None;
        self.confirm_video = None;
        self.video_saved = None;
        if let Some(why) = self.video_blocked() {
            self.error = Some(why.into());
            return;
        }
        self.load_mods(RoomMode::Pc);
        let setup = match self.pc_setup() {
            Some(Ok(setup)) => setup,
            Some(Err(why)) => {
                self.error = Some(why);
                return;
            }
            None => {
                self.error = Some("Choose your PC game folder on Play first.".into());
                return;
            }
        };
        let log = self.dirs.data.join("pc-video.log");
        if let Some(why) = pc::launch_blocker(&pc::prefix(&self.dirs.data), &setup.install, &log) {
            self.error = Some(why);
            return;
        }
        // The PC game is as wide as the player has it, which without a choice is as wide as their screen.
        let wide = setup.display.resolution.is_none_or(|(across, down)| u32::from(across) * 3 > u32::from(down) * 4);
        let height = u32::from(self.settings.video_height);
        let wish = video::Wish { out, width: video::width(height, wide), height };
        let filming = Filming {
            path: match &source {
                pc_watch::Source::Files(paths) => paths.first().cloned().unwrap_or_default(),
                pc_watch::Source::Archive(path) => path.clone(),
            },
            wish,
            rate: 60.0,
            // Until the recordings have been read.
            seconds: 0.0,
            began: std::time::Instant::now(),
            frames: 0,
            // Each takes a core or two and an encoder.
            parts: std::thread::available_parallelism().map_or(1, |cores| cores.get() / 4).clamp(1, video::MOST_AT_ONCE),
            range,
            shortest: pc_watch::SHORTEST_PIECE,
            plan: Some(FilmPlan::Pc(setup.clone())),
            made: None,
        };
        self.begin_video(filming, move || pc_watch::Run::open_for_video(&setup, &source).map(|run| Some(Box::new(run))));
    }

    /// Starts the video's games, now that there is an encoder for their pictures. `at_once`: how many videos
    /// it makes at the same time.
    fn film(&mut self, encoder: video::Encoder, at_once: usize, ffmpeg: std::path::PathBuf, run: Option<Box<pc_watch::Run>>) {
        let Some(filming) = self.video.as_mut() else { return };
        let by = if encoder.hardware { "the graphics card" } else { "the processor" };
        self.log.push(format!("Video: {} by {}, encoded by {by} ({}).", filming.wish.width, filming.wish.height, encoder.name));
        let parts = filming.parts.min(at_once);
        let wake = self.wake.clone();
        let (wish, number) = (filming.wish.clone(), self.video_number);
        let started = match (filming.plan.take(), run) {
            (Some(FilmPlan::Gc(plan)), _) => video::Job::start(ffmpeg, encoder, wish, parts, move || wake()).and_then(|job| {
                let games = job.games();
                let to: Vec<String> = (0..parts).map(|part| job.env(part)).collect();
                let said = {
                    let games = games.clone();
                    move |part, gone: Option<String>| match gone {
                        Some(last) => games.closed(part, &last),
                        // Still on its way to its part, so it isn't late.
                        None => games.started(part),
                    }
                };
                let (height, frames) = (filming.wish.height, (filming.frames, filming.range));
                let emulators = game::Filming::start(&self.settings, &self.dirs, &plan, height, frames, &to, said)?;
                (0..parts).for_each(|part| games.started(part));
                if parts > 1 {
                    self.log.push(format!("Video: {parts} emulators film it at once."));
                }
                Ok((job, FilmGames::Gc(emulators)))
            }),
            (Some(FilmPlan::GcRun(plans, files)), _) => {
                video::Job::start_apart(ffmpeg, encoder, wish, plans.len(), move || wake()).map(|job| {
                    let film = GcRunFilm {
                        to: (0..plans.len()).map(|part| job.env(part)).collect(),
                        waiting: (0..plans.len()).collect(),
                        plans,
                        games: job.games(),
                        height: filming.wish.height,
                        number,
                        most: parts,
                        running: Vec::new(),
                        _files: files,
                    };
                    (job, FilmGames::GcRun(film))
                })
            }
            (Some(FilmPlan::Pc(_)), Some(run)) if run.pieces(parts, filming.shortest, filming.range).is_empty() => {
                Err("That part isn't in the run.".into())
            }
            (Some(FilmPlan::Pc(setup)), Some(run)) => {
                let pieces = run.pieces(parts, filming.shortest, filming.range);
                if pieces.len() > run.recordings() {
                    self.log.push(format!("Video: {} games film it, {parts} at once.", pieces.len()));
                }
                // A part's length isn't known to the millisecond before it is played, and this is only for how far it is.
                filming.seconds = match filming.range {
                    Some((first, last)) => f64::from(last.saturating_sub(first) + 1) / 60.0,
                    None => f64::from(run.length_ms()) / 1000.0,
                };
                video::Job::start(ffmpeg, encoder, wish, pieces.len(), move || wake()).map(|job| {
                    let to = (0..pieces.len()).map(|part| job.env(part)).collect();
                    let size = (filming.wish.width as u16, filming.wish.height as u16);
                    let games = PcFilm {
                        run: Arc::from(run),
                        setup,
                        games: job.games(),
                        waiting: (0..pieces.len()).collect(),
                        pieces,
                        to,
                        size,
                        number,
                        most: parts,
                        running: Vec::new(),
                        said: Default::default(),
                    };
                    (job, FilmGames::Pc(games))
                })
            }
            _ => Err("The run couldn't be read.".into()),
        };
        match started {
            Ok(made) => {
                filming.made = Some(made);
                self.film_more();
            }
            Err(why) => self.video_failed(&why),
        }
    }

    /// Starts the emulators that there is room for, each for one recording of a combined GameCube run.
    fn film_more_recordings(&mut self) -> Result<(), String> {
        let Some((_, FilmGames::GcRun(film))) = self.video.as_mut().and_then(|filming| filming.made.as_mut()) else { return Ok(()) };
        while film.running.len() < film.most {
            let Some(part) = film.waiting.pop_front() else { break };
            let (plan, frames) = &film.plans[part];
            let said = {
                let (games, events, wake, number) = (film.games.clone(), self.events_tx.clone(), self.wake.clone(), film.number);
                move |_, gone: Option<String>| match gone {
                    Some(last) => {
                        games.closed(part, &last);
                        let _ = events.send(Event::GcVideoGone(number, part));
                        wake();
                    }
                    None => games.started(part),
                }
            };
            let to = std::slice::from_ref(&film.to[part]);
            let emulator = game::Filming::start(&self.settings, &self.dirs, plan, film.height, (*frames, None), to, said)?;
            film.games.started(part);
            film.running.push((part, emulator));
        }
        Ok(())
    }

    /// Starts the PC games that there is room for, each for one piece of the run.
    fn film_more(&mut self) {
        if let Err(why) = self.film_more_recordings() {
            self.video_failed(&why);
            return;
        }
        let Some((_, FilmGames::Pc(film))) = self.video.as_mut().and_then(|filming| filming.made.as_mut()) else { return };
        while film.running.len() < film.most {
            let Some(part) = film.waiting.pop_front() else { return };
            film.running.push((part, None));
            film.games.started(part);
            let (run, setup, to, size, number) = (film.run.clone(), film.setup.clone(), film.to[part].clone(), film.size, film.number);
            let piece = film.pieces[part];
            let (events, wake) = (self.events_tx.clone(), self.wake.clone());
            // Off this thread: it copies the saves, and Wine may have to start.
            std::thread::spawn(move || {
                let started = run.film(&setup, (part, piece), (to, size), number, events.clone(), wake.clone());
                let _ = events.send(Event::PcVideoStarted(number, part, started));
                wake();
            });
        }
    }

    /// The PC games of the video with this number, if it is still being made.
    fn pc_film(&mut self, number: u64) -> Option<&mut PcFilm> {
        match self.video.as_mut()?.made.as_mut()? {
            (_, FilmGames::Pc(film)) if film.number == number => Some(film),
            _ => None,
        }
    }

    fn pc_video_started(&mut self, number: u64, part: usize, started: Result<pc::ReplayGame, String>) {
        match started {
            Ok(game) => match self.pc_film(number).and_then(|film| film.running.iter_mut().find(|(of, _)| *of == part)) {
                Some(running) => running.1 = Some(game),
                // The video was stopped while it started.
                None => game.stop("stopped"),
            },
            Err(why) if self.pc_film(number).is_some() => self.video_failed(&why),
            Err(_) => {}
        }
    }

    fn pc_video_exited(&mut self, number: u64, part: usize, code: Option<i32>) {
        let dir = pc_watch::video_folder(&self.dirs.data, number, part);
        let log = dir.with_extension("log");
        pc_saves::cleanup(&dir);
        let _ = std::fs::remove_dir(&dir);
        let kept = self.dirs.data.join("pc-video.log");
        let Some(film) = self.pc_film(number) else {
            let _ = std::fs::remove_file(&log);
            return;
        };
        film.running.retain(|(of, _)| *of != part);
        let said = film.said.get(&part).cloned();
        film.games.closed(part, said.as_deref().unwrap_or_default());
        if said.is_none() {
            // It closed without getting to the end of its recording. Its log says why.
            let _ = std::fs::rename(&log, &kept);
            self.video_failed(&pc_failure(code, &kept));
            return;
        }
        let _ = std::fs::remove_file(&log);
        self.film_more();
    }

    fn video_failed(&mut self, why: &str) {
        self.video = None;
        self.error = Some(format!("Couldn't save the video. {why}"));
    }

    /// Notes when the video is finished, or why it couldn't be.
    fn follow_video(&mut self, ctx: &egui::Context) {
        let Some((job, _)) = self.video.as_ref().and_then(|filming| filming.made.as_ref()) else { return };
        match job.state() {
            video::State::Done(summary) => {
                let filming = self.video.take().unwrap();
                let took = filming.began.elapsed().as_secs_f64();
                self.log.push(format!(
                    "Video: {} frames ({:.1} s) in {took:.1} s, {:.1} times as fast as played. Held {}, left out {}. Waited {:.1} s for the game and {:.1} s for the encoder.",
                    summary.frames,
                    summary.seconds,
                    summary.seconds / took.max(0.001),
                    summary.held,
                    summary.left,
                    summary.for_games.as_secs_f64(),
                    summary.for_encoders.as_secs_f64(),
                ));
                self.video_saved = Some(SavedVideo { path: filming.path, out: summary.out, seconds: summary.seconds, took });
            }
            video::State::Failed(why) => self.video_failed(&why),
            // The card says how far it is.
            video::State::Playing(_) | video::State::Joining => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
        }
    }

    /// How far the video of this run is, if one is being made.
    fn video_progress(&self, path: &std::path::Path) -> Option<VideoStage> {
        let filming = self.video.as_ref().filter(|filming| filming.path == path)?;
        let seconds = match filming.made.as_ref().map(|(job, _)| job.state()) {
            Some(video::State::Playing(frames)) => frames as f64 / filming.rate,
            Some(video::State::Joining) => filming.seconds,
            _ => 0.0,
        };
        if seconds <= 0.0 {
            return Some(VideoStage::Starting);
        }
        let fraction = (seconds / filming.seconds.max(0.001)).min(1.0);
        Some(VideoStage::Playing(fraction as f32, (seconds / filming.began.elapsed().as_secs_f64().max(0.001)) as f32))
    }

    /// Whether the open page lists the replays on SD cards.
    fn shows_sd_replays(&self) -> bool {
        self.page == Page::Replays && !self.settings.play_pc
    }

    /// Looks for a changed SD card in the background, at most every two seconds, while the GameCube
    /// Replays page is open and its list has been read.
    fn poll_sd_cards(&mut self, ctx: &egui::Context) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(2);
        if !self.shows_sd_replays() || self.last_sd_signature.is_none() {
            return;
        }
        // Wakes an idle window for the next look.
        ctx.request_repaint_after(EVERY);
        let fresh = self.sd_checked_at.is_some_and(|at| at.elapsed() < EVERY);
        if self.sd_checking || self.replays_loading || fresh {
            return;
        }
        self.sd_checking = true;
        let generation = self.replays_generation;
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let signature = console_replays::sd_signature();
            if events.send(Event::SdSignature(generation, signature)).is_ok() {
                wake();
            }
        });
    }

    fn invalidate_replays(&mut self) {
        self.replays = None;
        self.replays_generation += 1;
    }

    fn finish_replay(&mut self, path: std::path::PathBuf) {
        if let Err(error) = replays::finish(&path) {
            self.log
                .push(format!("Couldn't finalize the replay: {error}"));
        }
        self.invalidate_replays();
        self.prepare_replay(path);
    }

    /// Reads the adapter's state in the background when it's a few seconds old.
    fn read_adapter(&mut self) {
        let fresh = self
            .adapter_read_at
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(3));
        if self.adapter_reading || self.adapter_applying || fresh {
            return;
        }
        self.adapter_reading = true;
        let tx = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            if tx.send(Event::Adapter(adapter::status())).is_ok() {
                wake();
            }
        });
    }

    /// Changes the adapter's rate or hidusbf, through Windows' permission prompt.
    fn apply_adapter(&mut self, change: adapter::Change) {
        if self.adapter_applying {
            return;
        }
        self.adapter_applying = true;
        // The controllers' watcher holds the adapter open.
        self.pc_pads = None;
        self.pc_binding = None;
        self.pc_rolling = None;
        let tx = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let result = adapter::apply(change);
            if tx.send(Event::AdapterApplied(change, result)).is_ok() {
                wake();
            }
        });
    }

    fn handle(&mut self, event: Event) {
        // A game from an earlier run (stopped while a newer one started) can still report its
        // status or exit; that must not end or relabel the current run.
        if link_generation(&event).is_some_and(|generation| generation != self.run_generation) {
            return;
        }
        match event {
            Event::Server(generation, msg) if generation == self.room_generation => {
                self.on_server(msg);
            }
            Event::Disconnected(generation, reason)
                if generation == self.room_generation && self.lobby.is_some() =>
            {
                if let (Some(lobby), Some(_)) = (&mut self.lobby, &self.run) {
                    let first = !lobby.offline;
                    lobby.offline = true;
                    // A refusal (the seat is no longer held) ends the tries.
                    let refused = reason
                        .as_deref()
                        .is_some_and(|r| r.contains("no longer holds"));
                    lobby.reconnect = match &lobby.reconnect {
                        _ if lobby.resume.is_none() || refused => None,
                        None => Some(Reconnect::first()),
                        Some(r) => r.next(),
                    };
                    if first {
                        self.log.push(if lobby.reconnect.is_some() {
                            "Lost the room server; reconnecting. The run carries on over its own link."
                                .into()
                        } else {
                            "Lost the room server. The run carries on; you'll leave the room when it ends."
                                .into()
                        });
                    } else if lobby.reconnect.is_none() {
                        self.log.push(
                            "Couldn't get back into the room. The run carries on; you'll leave the room when it ends."
                                .into(),
                        );
                    }
                    return;
                }
                if let Some(reason) = reason {
                    self.error = Some(reason);
                }
                self.leave();
            }
            Event::Server(..) | Event::Disconnected(..) => {}
            Event::Update(status) => self.update = Some(status),
            Event::News(answer) => {
                self.news.loading = false;
                let beta = self.settings.beta_updates;
                match answer {
                    Ok(json) => {
                        self.news.read_at = Some(std::time::Instant::now());
                        self.news.found = Some(Ok(news::releases(&json, VERSION, beta)));
                    }
                    // What was read before is still true.
                    Err(e) if !matches!(self.news.found, Some(Ok(_))) => self.news.found = Some(Err(e)),
                    Err(_) => {}
                }
            }
            Event::PcStarted(started) => {
                self.pc_starting = false;
                match started {
                    Ok(child) => {
                        // The page only looks while it's drawn: a minimised window isn't.
                        child.notify_on_exit(self.events_tx.clone(), self.wake.clone());
                        self.share_run(RoomMode::Pc, child.replay.as_deref(), true);
                        self.pc_game = Some(child);
                    }
                    Err(why) => {
                        self.share_over();
                        self.error = Some(why);
                    }
                }
            }
            Event::PcSoloExited => {
                self.poll_pc_game();
            }
            Event::PcLinkStarted(generation, started) => match started {
                Ok(game) => match &mut self.run {
                    Some(run) if run.generation == generation => {
                        if run.stopping {
                            game.stop(run.stop_reason.as_deref().unwrap_or("stopped"));
                        } else {
                            for data in self.pending_signals.drain(..) {
                                game.signal(&data);
                            }
                        }
                        run.game = Some(RunningGame::Pc(game));
                    }
                    _ => game.stop("stopped"),
                },
                Err(why) => {
                    if self.run.as_ref().is_some_and(|r| r.generation == generation) {
                        if let Some(run) = self.run.take() {
                            if let Some(path) = run.replay {
                                let _ = pc_replays::delete(&path);
                                self.invalidate_pc_replays();
                            }
                            self.share_over();
                            if !run.peer_ended {
                                if let Some(lobby) = &self.lobby {
                                    lobby.room.send(ClientMsg::Ended {
                                        reason: "couldn't start the PC game".into(),
                                    });
                                }
                            }
                        }
                        self.pending_signals.clear();
                        self.leave_gone_room();
                        self.error = Some(why);
                    }
                }
            }
            Event::PcReplayStarted(started) => match started {
                Ok((run, game)) => {
                    if let Some(playback) = &mut self.pc_playback {
                        if playback.stopping {
                            game.stop("stopped");
                        } else {
                            self.pc_preparer.now(run.jobs());
                        }
                        self.notice = self.notice.take().or_else(|| run.note.clone());
                        playback.trusted = run.trusted();
                        playback.run = Some(run);
                        playback.game = Some(game);
                    } else {
                        game.stop("stopped");
                    }
                }
                Err(why) => {
                    self.pc_playback = None;
                    self.error = Some(why);
                }
            }
            Event::PcReplayStatus(status, detail) => {
                if let Some(playback) = &mut self.pc_playback {
                    let run = playback.run.as_mut();
                    match status.as_str() {
                        "transport" => _ = run.map(|run| run.set_speed(detail.parse().ok())),
                        "controls" => _ = run.map(|run| run.set_hidden(detail == "hidden")),
                        "part" => _ = run.map(|run| run.entered(detail.parse().unwrap_or(0))),
                        "mismatch" => _ = playback.mismatch.get_or_insert(detail),
                        "corrected" => playback.corrections.push(detail),
                        _ => (playback.status, playback.detail) = (status, detail),
                    }
                }
            }
            Event::PcReplayExited(code) => {
                pc_saves::cleanup(&pc_saves::playback_dir(&self.dirs.data));
                self.pc_replay_exited(code);
            }
            Event::LiveStarted(started) => self.live_started(started),
            Event::LiveStatus(status, detail) => self.live_status(status, detail),
            Event::LiveExited(code) => self.live_exited(code),
            Event::PcPrepareStarted(id, started) => {
                if let Err(why) = &started {
                    self.log.push(format!("Couldn't prepare a PC replay for jumps: {why}"));
                }
                self.pc_preparer.started(id, started);
            }
            Event::PcPrepareStatus(id, status, detail) => {
                if let Some(path) = self.pc_preparer.status(id, &status, detail.clone()) {
                    let watched = |p: &&mut PcPlayback| p.run.as_ref().is_some_and(|run| run.has(&path));
                    if let Some(playback) = self.pc_playback.as_mut().filter(watched) {
                        playback.mismatch.get_or_insert(detail);
                    }
                }
            }
            Event::PcPrepareExited(id, _) => self.pc_preparer.exited(id, &self.dirs.data),
            Event::PcReplayFinalized(path, closed, result) => {
                self.pc_replay_finalizers.remove(&path);
                match result {
                    Ok(Some(replay)) => {
                        if let Some(error) = replay.saves_error {
                            self.log.push(format!("Couldn't note the saves after the PC game stopped: {error}"));
                        }
                        if pc_watch::worth_preparing(replay.frames) {
                            self.pc_preparer.later(path);
                        }
                        if closed && replay.truncated {
                            self.notice = Some(format!(
                                "The replay of that run stops at {}, as Podrace couldn't write the rest. Check \
                                 that the disk isn't full.",
                                replays::duration(replay.frames)
                            ));
                        }
                    }
                    Ok(None) => {}
                    Err(error) => self.log.push(format!("Couldn't finalize the PC replay: {error}")),
                }
            }
            Event::PcReplaysListed(generation, list, combined, suggestions) => {
                self.pc_replays_loading = false;
                if generation == self.pc_replays_generation {
                    self.pc_replays = Some(list);
                    self.pc_combined = combined;
                    self.pc_suggestions = suggestions;
                    self.replays_changed();
                }
            }
            Event::Adapter(status) => {
                self.adapter_reading = false;
                self.adapter_read_at = Some(std::time::Instant::now());
                self.adapter = Some(status);
            }
            Event::AdapterApplied(change, result) => {
                self.adapter_applying = false;
                self.adapter_choice = None;
                self.adapter_read_at = None;
                match (change, result) {
                    (adapter::Change::Rate(hz), Ok(applied)) => {
                        let done = if hz == adapter::STOCK_HZ {
                            "The adapter is back to its own 125 Hz.".to_string()
                        } else {
                            format!("The adapter now polls at {hz} Hz.")
                        };
                        self.notice = Some(match applied {
                            adapter::Applied::Done => done,
                            adapter::Applied::NeedsRestart => {
                                format!("{done} Restart Windows to finish.")
                            }
                        });
                    }
                    (adapter::Change::UpdateDriver, Ok(applied)) => {
                        self.notice = Some(match applied {
                            adapter::Applied::Done => {
                                format!("hidusbf is updated to {}.", adapter::BUNDLED_VERSION)
                            }
                            adapter::Applied::NeedsRestart => format!(
                                "hidusbf {} is copied in. Restart Windows to finish.",
                                adapter::BUNDLED_VERSION
                            ),
                        });
                    }
                    (adapter::Change::InstallWinUsb, Ok(applied)) => {
                        self.notice = Some(match applied {
                            adapter::Applied::Done => "WinUSB setup finished.".into(),
                            adapter::Applied::NeedsRestart => {
                                "Restart Windows to finish installing WinUSB.".into()
                            }
                        });
                    }
                    (_, Err(e)) => self.error = Some(e),
                }
            }
            Event::ReplaysListed(generation, list) => {
                self.replays_loading = false;
                if generation == self.replays_generation {
                    self.replays = Some(list.replays);
                    self.only_on_cards = list.only_on_cards;
                    self.cards = list.cards;
                    self.gc_combined = list.combined;
                    self.gc_suggestions = list.suggestions;
                    self.last_sd_signature = Some(list.signature);
                    self.sd_checked_at = Some(std::time::Instant::now());
                    self.replays_changed();
                    if self.settings.copy_from_cards {
                        self.copy_new_from_cards();
                    }
                }
            }
            Event::CheckProgress(path, fraction) => {
                if let Some(check) = self.check.as_mut().filter(|c| c.path == path) {
                    check.fraction = fraction;
                }
            }
            Event::Checked(path, result) => {
                let ours = self.check.as_ref().is_some_and(|c| c.path == path);
                if ours {
                    self.check = None;
                }
                let asked = !self.unasked.remove(&path);
                // Not for a recording on a card, or part of a combined run.
                if path.parent() != Some(&replays::root(&self.dirs.data)) || !path.is_file() {
                    return;
                }
                match result.and_then(|check| check.save(&path).map_err(|e| e.to_string())) {
                    Ok(()) => {
                        self.invalidate_replays();
                        if self.shows_sd_replays() {
                            self.load_replays();
                        }
                    }
                    Err(why) if ours && asked => self.error = Some(format!("Couldn't check that replay: {why}")),
                    Err(_) => {}
                }
            }
            Event::ShadersFetched => {
                self.shaders_built = None;
                self.shader_prep = None;
            }
            Event::VideoReady(number, found) => {
                if number != self.video_number || self.video.is_none() {
                    return;
                }
                match found {
                    Ok((encoder, at_once, ffmpeg, run)) => self.film(encoder, at_once, ffmpeg, run),
                    Err(why) => self.video_failed(&why),
                }
            }
            Event::PcVideoStarted(number, part, started) => self.pc_video_started(number, part, started),
            Event::PcVideoStatus(number, part, status, detail) => {
                let Some(film) = self.pc_film(number) else { return };
                match status.as_str() {
                    "ended" => _ = film.said.insert(part, detail),
                    // The rest would be filmed for nothing: a video shows a run as it was played.
                    "mismatch" => {
                        let start = film.run.run_frame(film.pieces[part].recording, 0);
                        self.video_failed(&video::stopped_matching(&detail, start));
                    }
                    _ => {}
                }
            }
            Event::PcVideoExited(number, part, code) => self.pc_video_exited(number, part, code),
            Event::GcVideoGone(number, part) => {
                if let Some((_, FilmGames::GcRun(film))) = self.video.as_mut().and_then(|filming| filming.made.as_mut()) {
                    if film.number == number {
                        film.running.retain(|(of, _)| *of != part);
                    }
                }
                self.film_more();
            }
            Event::ShadersBuilt(key) => {
                // One that was replaced meanwhile says nothing about the settings now.
                if self.shader_prep.as_ref().is_some_and(|prep| prep.key == key) {
                    self.shader_prep = None;
                    self.shaders_built = Some(key);
                }
            }
            Event::ConsoleCopied(result) => {
                self.console_copy = None;
                let Copied { paths, error } = result;
                if !paths.is_empty() {
                    let what = if paths.len() == 1 { "a recording".into() } else { format!("{} recordings", paths.len()) };
                    self.notice = Some(format!("Copied {what} from the Wii."));
                    self.invalidate_replays();
                    self.load_replays();
                }
                for path in paths {
                    self.prepare_replay(path);
                }
                if error.is_some() {
                    self.error = error;
                }
            }
            Event::RecorderInstalled(result) => {
                self.installing_recorder = false;
                match result {
                    Ok(()) => {
                        self.invalidate_replays();
                        self.load_replays();
                    }
                    Err(why) => self.error = Some(why),
                }
            }
            Event::SdSignature(generation, signature) => {
                self.sd_checking = false;
                self.sd_checked_at = Some(std::time::Instant::now());
                // An answer from before the list was last read says nothing about it.
                if generation == self.replays_generation
                    && !self.replays_loading
                    && self.shows_sd_replays()
                    && self.last_sd_signature.is_some_and(|last| last != signature)
                {
                    self.invalidate_replays();
                    self.load_replays();
                }
            }
            Event::GameSignal(_, data) => {
                if let Some(lobby) = &mut self.lobby {
                    if !lobby.offline {
                        lobby.room.send(ClientMsg::Signal { data });
                    } else if lobby.held_signals.len() < MAX_HELD_SIGNALS {
                        lobby.held_signals.push(data);
                    }
                }
            }
            Event::GameReplay(kind, path) => {
                if !matches!(kind, game::Kind::Replay | game::Kind::Live) {
                    self.share_run(RoomMode::GameCube, Some(&path), true);
                }
                match kind {
                    game::Kind::Link(_) => {
                        if let Some(run) = &mut self.run {
                            run.replay = Some(path);
                        }
                    }
                    game::Kind::Solo => {
                        if let Some(solo) = &mut self.solo {
                            solo.replay = Some(path);
                        }
                    }
                    game::Kind::Replay | game::Kind::Live => {}
                }
                self.invalidate_replays();
            }
            Event::GameStatus(game::Kind::Solo, status, detail) => {
                if let Some(solo) = &mut self.solo {
                    solo.status = status;
                    solo.detail = detail;
                }
            }
            Event::GameExited(game::Kind::Solo, code) => {
                self.share_over();
                if self.solo.is_some() {
                    self.after_run();
                }
                if let Some(solo) = self.solo.take() {
                    self.ended = Some(Ending::of_solo(
                        code,
                        Some(&solo.detail),
                        solo.stopping,
                        solo.replay.clone(),
                        solo.game.log.clone(),
                        false,
                    ));
                    if let Some(path) = solo.replay {
                        self.finish_replay(path);
                    }
                }
            }
            Event::GameStatus(game::Kind::Live, status, detail) => self.live_status(status, detail),
            Event::GameExited(game::Kind::Live, code) => self.live_exited(code),
            Event::GameStatus(game::Kind::Replay, status, detail) => {
                if let Some(playback) = &mut self.playback {
                    playback.watched.note(status, detail);
                }
            }
            Event::GameExited(game::Kind::Replay, code) => {
                if let Some(playback) = self.playback.take() {
                    let finished = playback.watched.verified && playback.watched.status != "ended";
                    if playback.stopping {
                        self.combined_playback = None;
                        if finished {
                            self.notice = Some(verified_replay(&playback.title));
                        }
                        return;
                    }
                    let reason = playback.watched.reason(code);
                    let damaged = !ended_well(&reason);
                    if self.advance_combined_gc_playback(&reason, damaged, &playback.game.log) {
                        return;
                    }
                    if damaged {
                        self.error = Some(format!(
                            "The replay stopped: {reason}. Log: {}",
                            playback.game.log.display()
                        ));
                    } else if playback.watched.verified {
                        self.notice = Some(verified_replay(&playback.title));
                    }
                }
            }
            Event::GameStatus(game::Kind::Link(_), status, detail) => {
                let detail = match &self.run {
                    Some(run) if status == "ended" => run.ended_detail(detail),
                    _ => detail,
                };
                if status == "ended" {
                    let peer_ended = self.run.as_ref().is_some_and(|r| r.peer_ended);
                    if !peer_ended {
                        if let Some(lobby) = &self.lobby {
                            lobby.room.send(ClientMsg::Ended {
                                reason: reason_for_partner(&detail).to_string(),
                            });
                        }
                    }
                    let reset = detail == "reset"
                        && self.run.as_ref().is_some_and(|r| r.mode == RoomMode::Pc && !r.peer_ended);
                    if reset {
                        if let Some(lobby) = &mut self.lobby {
                            lobby.restart = true;
                            lobby.same_session = true;
                        }
                    }
                    self.log.push(if reset {
                        "You reset the run.".to_string()
                    } else if detail == "stopped" {
                        "You stopped the run.".to_string()
                    } else {
                        format!("Run over: {detail}.")
                    });
                }
                if let Some(run) = &mut self.run {
                    let repairs = run.repairs.len();
                    if run.on_status(status, detail) {
                        self.log
                            .push(desync_notice(run.desync.as_deref().unwrap_or("")));
                    } else if run.repairs.len() > repairs {
                        self.log.push(repair_notice(&run.repairs));
                    }
                }
            }
            Event::GameExited(game::Kind::Link(_), code) => {
                if self
                    .run
                    .as_ref()
                    .is_some_and(|run| run.mode == RoomMode::GameCube)
                {
                    self.after_run();
                }
                let pc_run = self.run.as_ref().is_some_and(|run| run.mode == RoomMode::Pc);
                if pc_run && self.lobby.as_ref().is_some_and(|l| l.seat == 0) {
                    self.keep_host_saves();
                }
                if let Some(run) = self.run.take() {
                    let log = run.game.as_ref().map(|game| game.log().to_path_buf());
                    let ending = Ending::of_room(&run, code, log.unwrap_or_else(|| {
                        self.dirs.data.join(if pc_run { "pc-run.log" } else { "podrace-run.log" })
                    }));
                    // After a reset it goes on by itself.
                    let restarting = pc_run && self.lobby.as_ref().is_some_and(|l| l.restart);
                    if !restarting {
                        self.share_over();
                    }
                    if ending.bad() || !restarting {
                        self.ended = Some(ending);
                    }
                    if let Some(path) = run.replay {
                        match run.mode {
                            RoomMode::GameCube => self.finish_replay(path),
                            RoomMode::Pc => self.finish_pc_replay(path, code == Some(0), false),
                        }
                    }
                    if run.status != "ended" {
                        let what = match run.mode {
                            RoomMode::GameCube => "the emulator",
                            RoomMode::Pc => "the game",
                        };
                        let reason = match code {
                            _ if run.stopping => "stopped".to_string(),
                            Some(0) => "the game was closed".to_string(),
                            Some(code) => format!("{what} stopped (code {code})"),
                            None => format!("{what} crashed"),
                        };
                        if !run.peer_ended {
                            if let Some(lobby) = &self.lobby {
                                lobby.room.send(ClientMsg::Ended {
                                    reason: reason.clone(),
                                });
                            }
                        }
                        self.log.push(format!("Run over: {reason}."));
                    }
                }
                if !self.leave_gone_room() {
                    // Player names can change on the Settings page during a GameCube run. The server
                    // takes it only now, after Ended.
                    if !pc_run {
                        self.sync_host_room_settings();
                    }
                    // Someone who joined while the game was closing hasn't heard it.
                    self.tell_mods();
                    if pc_run && self.lobby.as_ref().is_some_and(|l| l.restart) {
                        self.ready_to_restart();
                    }
                }
            }
        }
    }

    fn on_server(&mut self, msg: ServerMsg) {
        let Some(game) = self.lobby.as_ref().map(|l| l.mode) else { return };
        let local_settings = self.local_room_settings(game);
        let Some(lobby) = &mut self.lobby else { return };
        match msg {
            ServerMsg::Joined {
                room,
                seat,
                id,
                player_ports,
                room_settings,
                fast_loads_supported,
                mod_options,
                resume,
            } => {
                if lobby.offline && lobby.code.as_deref() == Some(room.as_str()) {
                    // Back in the room mid-run.
                    lobby.offline = false;
                    lobby.reconnect = None;
                    for data in lobby.held_signals.drain(..) {
                        lobby.room.send(ClientMsg::Signal { data });
                    }
                    self.log.push("Back in the room.".into());
                    return;
                }
                lobby.resume = resume;
                self.log.push(if seat == 0 {
                    format!("Room {room} is open. Send your partner the code.")
                } else {
                    format!("Joined room {room}.")
                });
                lobby.code = Some(room);
                lobby.seat = seat;
                lobby.id = id;
                lobby.player_ports = player_ports;
                lobby.room_settings_sync = room_settings;
                lobby.fast_loads_supported = fast_loads_supported;
                lobby.mod_options_supported = mod_options;
                if seat == 0 && room_settings {
                    lobby.room_settings = local_settings.clone();
                    lobby.room.send(ClientMsg::SetRoomSettings {
                        settings: local_settings,
                    });
                }
            }
            ServerMsg::Peer { seat, id, player } => {
                // Coming back into the room repeats who's there.
                if lobby.peer.as_ref().is_some_and(|p| p.id == id) {
                    return;
                }
                self.log.push(format!("{} is here.", player.name));
                lobby.peer = Some(Peer {
                    seat,
                    id,
                    player,
                    ready: false,
                    looks: Vec::new(),
                });
                lobby.told_mods = None;
                if lobby.seat == 0 && lobby.room_settings_sync {
                    lobby.room_settings = local_settings.clone();
                    lobby.room.send(ClientMsg::SetRoomSettings {
                        settings: local_settings,
                    });
                }
                self.tell_mods();
            }
            ServerMsg::PeerAway => {
                if let Some(peer) = &lobby.peer {
                    self.log.push(format!(
                        "{} lost the room server; the run carries on over the link.",
                        peer.player.name
                    ));
                }
            }
            ServerMsg::PeerBack => {
                if let Some(peer) = &lobby.peer {
                    self.log
                        .push(format!("{} is back in the room.", peer.player.name));
                }
            }
            ServerMsg::PeerLeft if self.run.is_some() => {
                // Mid-run the game's own link decides: it ends the run if the other game is gone.
                let name = lobby
                    .peer
                    .as_ref()
                    .map(|p| p.player.name.clone())
                    .unwrap_or_default();
                self.log.push(format!(
                    "{name} left the room; the run carries on over the link."
                ));
                if lobby.seat != 0 {
                    lobby.host_gone = true;
                } else {
                    // The seat is free for the next to join once the run ends.
                    lobby.peer = None;
                    lobby.ready = false;
                    lobby.swapped = false;
                }
            }
            ServerMsg::PeerLeft => {
                lobby.starting = false;
                if lobby.seat != 0 {
                    self.leave();
                    self.notice = Some("The host closed the room.".into());
                    return;
                }
                if let Some(peer) = lobby.peer.take() {
                    self.log.push(format!("{} left.", peer.player.name));
                }
                lobby.ready = false;
                lobby.swapped = false;
                // They left after a reset, so the next run is a new one, with whoever comes next.
                (lobby.restart, lobby.same_session) = (false, false);
                self.share_over();
            }
            ServerMsg::PeerReady { ready } => {
                lobby.starting = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = ready;
                }
                self.restart_if_ready();
            }
            ServerMsg::PlayerPorts { swapped } => {
                if lobby.mode != RoomMode::GameCube {
                    return;
                }
                lobby.swapped = swapped;
                lobby.starting = false;
                lobby.ready = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = false;
                }
            }
            ServerMsg::RoomSettings { mut settings } => {
                // A room server from before 0.9.0 leaves the mods out of what it sends back. Keep the
                // host's, so the room still says that it can't run them.
                if lobby.seat == 0 && settings.mods.is_empty() {
                    settings.mods = std::mem::take(&mut lobby.room_settings.mods);
                }
                lobby.room_settings = settings;
                lobby.starting = false;
                lobby.ready = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = false;
                }
            }
            ServerMsg::Start {
                delay,
                run,
                swapped,
                fast_loads,
            } => {
                // Any here are left from the last run: the server sends Start before this run's. An old
                // offer would keep the new link from opening for 10 seconds or more.
                self.pending_signals.clear();
                lobby.ready = false;
                lobby.restart = false;
                lobby.starting = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = false;
                }
                self.start_run(delay, run, swapped, fast_loads);
            }
            ServerMsg::PeerEnded { reason } => {
                let name = lobby
                    .peer
                    .as_ref()
                    .map(|p| p.player.name.clone())
                    .unwrap_or_default();
                let reset = reason == "reset" && lobby.mode == RoomMode::Pc;
                if reset {
                    lobby.restart = true;
                    lobby.same_session = true;
                }
                let why = if reset {
                    format!("{name} reset the run")
                } else if reason == "stopped" {
                    format!("{name} stopped the run")
                } else {
                    format!("{name}'s game ended: {reason}")
                };
                match &mut self.run {
                    // Ours ends too, saying why: the games can't go on apart.
                    Some(run) if run.status != "ended" && !run.stopping => {
                        run.peer_ended = true;
                        let why = run.never_linked().unwrap_or(why);
                        run.stop(&why);
                    }
                    Some(_) => {}
                    None => {
                        self.log.push(format!("{why}."));
                        if reset {
                            self.ready_to_restart();
                        }
                    }
                }
            }
            ServerMsg::Signal { data } => {
                if let Some(told) = mods::from_message(&data) {
                    if let Some(peer) = &mut lobby.peer {
                        peer.looks = told.looks;
                        // They can add one while in the room.
                        peer.player.mods = told.have.or(peer.player.mods.take());
                    }
                    return;
                }
                if let Some(saves) = pc_saves::from_message(&data) {
                    if lobby.seat != 0 {
                        // Without them the games would start apart; the run refuses to start.
                        lobby.host_saves = saves.inspect_err(|why| self.log.push(why.clone())).ok();
                    }
                    return;
                }
                match self.run.as_ref().and_then(|r| r.game.as_ref()) {
                    Some(game) => game.signal(&data),
                    None => self.pending_signals.push(data),
                }
            }
            ServerMsg::Chat { text } => {
                let name = lobby
                    .peer
                    .as_ref()
                    .map(|p| p.player.name.clone())
                    .unwrap_or_default();
                self.log.push(format!("{name}: {text}"));
            }
            ServerMsg::Error { message } => {
                lobby.starting = false;
                self.error = Some(message);
            }
        }
    }

    fn start_run(&mut self, delay: u8, run: String, swapped: bool, fast_loads: bool) {
        let Some((mode, peer_player)) = self
            .lobby
            .as_ref()
            .and_then(|l| l.peer.as_ref().map(|p| (l.mode, p.player.clone())))
        else {
            return;
        };
        if self.run.is_some() {
            return;
        }
        (self.error, self.ended) = (None, None);
        self.load_mods(mode);
        if let Err(why) = self.compatible(&peer_player) {
            if let Some(lobby) = &self.lobby {
                lobby.room.send(ClientMsg::Ended {
                    reason: "incompatible game".into(),
                });
            }
            self.error = Some(why);
            return;
        }
        if mode == RoomMode::Pc {
            self.start_pc_run(delay, run);
            return;
        }
        let Some(lobby) = &self.lobby else { return };
        let Some(peer) = &lobby.peer else { return };
        let synced = self.uses_synced_room_settings();
        let port = lobby.seat ^ u8::from(swapped);
        let Some(emulator) = game::find_emulator(&self.settings) else {
            lobby.room.send(ClientMsg::Ended {
                reason: "couldn't find the emulator".into(),
            });
            self.error = Some("The emulator isn't beside Podrace.".into());
            return;
        };
        let staged = self.room_mods(&peer_player).and_then(|(mods, _)| {
            let used = mods::used_in_room(RoomMode::GameCube, &mods, &[], lobby.seat, &[]);
            Ok((gc_mods::stage(&self.dirs.data, &mods)?, used))
        });
        let (mods, used_mods) = match staged {
            Ok(staged) => staged,
            Err(why) => {
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't turn on the mods".into(),
                });
                self.error = Some(why);
                return;
            }
        };
        let pause_rollback_on_dropout = if synced {
            lobby.room_settings.pause_rollback_on_dropout
        } else {
            self.settings.pause_rollback_on_dropout
        };
        let dual_core = if synced {
            lobby.room_settings.dual_core
        } else {
            self.settings.dual_core
        };
        let codes_result = if synced && lobby.seat != 0 {
            match lobby.room_settings.codes_ini.as_deref() {
                Some(ini) => Codes::write_sanitized_ini(ini, &self.dirs.user),
                None => Ok(None),
            }
        } else {
            self.codes.write_run_file(&self.dirs.user)
        };
        let codes = match codes_result {
            Ok(codes) => codes,
            Err(e) => {
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't write the Gecko codes".into(),
                });
                self.error = Some(format!("Couldn't write the Gecko codes: {e}"));
                return;
            }
        };
        let record = if self.settings.save_replays || self.shares(RoomMode::GameCube) {
            let meta = replays::Meta {
                version: VERSION.to_string(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: replays::now(),
                room: lobby.code.clone().unwrap_or_default(),
                seat: port,
                me: self.settings.name.trim().to_string(),
                partner: peer.player.name.clone(),
                revision: self.disc_id.as_ref().map(|d| d.revision),
                codes: codes.is_some(),
                solo: false,
                console: None,
                dual_core,
                fast_loads,
                spectator: false,
                nametags: false,
                mods: used_mods,
            };
            match replays::create(&replays::root(&self.dirs.data), &meta, codes.as_deref()) {
                Ok(path) => Some(path),
                Err(e) => {
                    self.log
                        .push(format!("Couldn't save a replay of this run: {e}"));
                    None
                }
            }
        } else {
            None
        };
        let plan = LinkPlan {
            // run_generation moves to this once the emulator starts.
            generation: self.run_generation + 1,
            seat: port,
            me: lobby.id.clone(),
            peer: peer.id.clone(),
            run,
            delay,
            pause_rollback_on_dropout,
            dual_core,
            fast_loads,
            codes,
            mods,
            record: record.clone(),
        };
        let names = game::seat_names(port, &self.settings.name, &peer.player.name);
        let _ = controls::ensure_defaults(&self.dirs.user);
        // It writes to the same cache.
        self.shader_prep = None;
        shaders::merge(&self.dirs.data, &self.dirs.user);
        match Game::start(
            &emulator,
            &self.settings,
            &self.dirs.user,
            game::Launch::Link(&plan),
            &names,
            self.events_tx.clone(),
            self.wake.clone(),
        ) {
            Ok(game) => {
                for data in self.pending_signals.drain(..) {
                    game.signal(&data);
                }
                self.log.push(match delay {
                    0 => "Run started with adaptive input delay.".to_string(),
                    _ => format!("Run started with input delay {delay}."),
                });
                self.run_generation += 1;
                self.share_run(RoomMode::GameCube, record.as_deref(), false);
                self.run = Some(Run {
                    generation: self.run_generation,
                    mode: RoomMode::GameCube,
                    game: Some(RunningGame::Emulator(game)),
                    swapped,
                    status: "starting".into(),
                    detail: String::new(),
                    stopping: false,
                    stop_reason: None,
                    playing: false,
                    desync: None,
                    repairs: Vec::new(),
                    peer_ended: false,
                    path: String::new(),
                    replay: record,
                });
            }
            Err(e) => {
                if let Some(path) = &record {
                    let _ = replays::delete(path);
                }
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't start the emulator".into(),
                });
                self.error = Some(e);
            }
        }
        self.pending_signals.clear();
    }

    /// The host, starting a PC run: the guest's game boots from the host's saves (pc_saves), so
    /// they go just before Start, over the relay that keeps them in order.
    fn start_room_run(&mut self) {
        let Some(lobby) = &self.lobby else { return };
        if lobby.starting {
            return;
        }
        if lobby.mode == RoomMode::Pc {
            let Some(Ok(install)) = self.pc_install().cloned() else {
                self.error = Some("Choose your PC game folder first.".into());
                return;
            };
            let saves = match pc_saves::host(&self.dirs.data, &install.root) {
                Ok(saves) => saves,
                Err(e) => {
                    self.error = Some(format!("Couldn't prepare your co-op saves: {e}"));
                    return;
                }
            };
            let Some(lobby) = &mut self.lobby else { return };
            lobby.room.send(ClientMsg::Signal {
                data: pc_saves::to_message(&saves),
            });
            lobby.host_saves = Some(saves);
        }
        let Some(lobby) = &mut self.lobby else { return };
        lobby.starting = true;
        lobby.room.send(ClientMsg::Start {
            delay: self.settings.delay,
            swapped: if lobby.mode == RoomMode::Pc { false } else { lobby.swapped },
        });
    }

    /// After the host's PC run, its saves go back where its next run starts from.
    fn keep_host_saves(&mut self) {
        let Some(Ok(install)) = self.pc_install().cloned() else { return };
        let run_dir = pc_saves::run_dir(&self.dirs.data);
        if let Err(e) = pc_saves::keep(&run_dir, &self.dirs.data, &install.root) {
            self.log.push(format!("Couldn't keep your co-op saves: {e}"));
        }
    }

    /// A reset's game has closed: ready up again, and the host starts once both are.
    fn ready_to_restart(&mut self) {
        let Some(lobby) = &mut self.lobby else { return };
        if lobby.peer.is_none() {
            (lobby.restart, lobby.same_session) = (false, false);
            return self.share_over();
        }
        lobby.ready = true;
        lobby.room.send(ClientMsg::Ready {
            ready: true,
            swapped: false,
        });
        self.restart_if_ready();
    }

    fn restart_if_ready(&mut self) {
        let Some(lobby) = &mut self.lobby else { return };
        let both = lobby.ready && lobby.peer.as_ref().is_some_and(|p| p.ready);
        if lobby.restart && lobby.seat == 0 && both && self.run.is_none() {
            lobby.restart = false;
            self.start_room_run();
        }
    }

    fn start_pc_run(&mut self, delay: u8, run: String) {
        // The game needs the adapter, and a minimised window doesn't draw the page that frees it.
        self.pc_pads = None;
        self.pc_binding = None;
        self.pc_rolling = None;
        let install = match self.pc_install().cloned() {
            Some(Ok(install)) => install,
            Some(Err(why)) => {
                if let Some(lobby) = &self.lobby {
                    lobby.room.send(ClientMsg::Ended {
                        reason: "PC game install isn't ready".into(),
                    });
                }
                self.error = Some(why.to_string());
                return;
            }
            None => {
                if let Some(lobby) = &self.lobby {
                    lobby.room.send(ClientMsg::Ended {
                        reason: "PC game folder isn't chosen".into(),
                    });
                }
                self.error = Some("Choose your PC game folder first.".into());
                return;
            }
        };
        let prefix = pc::prefix(&self.dirs.data);
        if let Some(why) = pc::launch_blocker(&prefix, &install, &self.dirs.data.join("pc-run.log")) {
            if let Some(lobby) = &self.lobby {
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't start the PC game".into(),
                });
            }
            self.error = Some(why);
            return;
        }
        let saves = self.lobby.as_mut().and_then(|l| l.host_saves.take());
        let Some(saves) = saves else {
            if let Some(lobby) = &self.lobby {
                lobby.room.send(ClientMsg::Ended {
                    reason: "the host's saves didn't arrive".into(),
                });
            }
            self.error = Some("The host's saves didn't arrive. Try starting again.".into());
            return;
        };
        let Some(lobby) = &mut self.lobby else { return };
        let started = replays::now();
        let again = std::mem::take(&mut lobby.same_session);
        if !again {
            self.share_over();
        }
        let Some(lobby) = &mut self.lobby else { return };
        let session = if again { lobby.session } else { started };
        lobby.session = session;
        let dxvk_passed = again && pc::dxvk_passed(&self.dirs.data.join("pc-run.log"));
        let Some(lobby) = &self.lobby else { return };
        let Some(peer) = &lobby.peer else { return };
        let (mods, used) = match self.room_mods(&peer.player) {
            Ok((shared, looks)) => (
                shared.iter().chain(&looks).cloned().collect(),
                mods::used_in_room(RoomMode::Pc, &shared, &looks, lobby.seat, &peer.looks),
            ),
            Err(why) => {
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't turn on the mods".into(),
                });
                self.error = Some(why);
                return;
            }
        };
        let record = if self.settings.save_replays || self.shares(RoomMode::Pc) {
            let meta = pc_replays::PcMeta {
                game: podrace_proto::PC_JP_1_0.to_string(),
                version: VERSION.to_string(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started,
                session,
                room: lobby.code.clone().unwrap_or_default(),
                seat: lobby.seat,
                me: self.settings.name.trim().to_string(),
                partner: peer.player.name.clone(),
                solo: false,
                baby_menu: false,
                all_effects: true,
                delay,
                exe_sha256: pc::JP_SHA256.to_string(),
                commit: pc_replays::commit(),
            };
            match pc_replays::create(&pc_replays::root(&self.dirs.data), &meta, &used, &saves) {
                Ok(path) => Some(path),
                Err(e) => {
                    self.log
                        .push(format!("Couldn't save a replay of this run: {e}"));
                    None
                }
            }
        } else {
            None
        };
        let plan = pc::LinkPlan {
            seat: lobby.seat,
            run,
            me: lobby.id.clone(),
            peer: peer.id.clone(),
            delay,
            names: game::seat_names(lobby.seat, &self.settings.name, &peer.player.name),
            mods,
            show_ping: self.settings.pc_show_ping,
            record: record.clone(),
            dxvk_passed,
        };
        self.settings.save(&self.dirs);
        self.run_generation += 1;
        let generation = self.run_generation;
        self.log.push(if delay == 0 {
            "Run started with automatic input delay.".to_string()
        } else {
            format!("Run started with input delay {delay}.")
        });
        self.run = Some(Run {
            generation,
            mode: RoomMode::Pc,
            game: None,
            swapped: false,
            status: "starting".into(),
            detail: String::new(),
            stopping: false,
            stop_reason: None,
            playing: false,
            desync: None,
            repairs: Vec::new(),
            peer_ended: false,
            path: String::new(),
            replay: record,
        });
        let recording = self.run.as_ref().and_then(|run| run.replay.clone());
        self.share_run(RoomMode::Pc, recording.as_deref(), again);
        let display = self.settings.pc_display();
        let controls = self.settings.pc_controls(self.settings.pc_link_players());
        let log = self.dirs.data.join("pc-run.log");
        let run_dir = pc_saves::run_dir(&self.dirs.data);
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let started = pc::launch_link(
                &install,
                &run_dir,
                &saves,
                &prefix,
                &log,
                display,
                &controls,
                &plan,
                generation,
                events.clone(),
                wake.clone(),
            );
            let _ = events.send(Event::PcLinkStarted(generation, started));
            wake();
        });
    }
}

/// The run generation a room run's game event belongs to, if it is one.
fn link_generation(event: &Event) -> Option<u64> {
    match event {
        Event::GameSignal(generation, _)
        | Event::GameStatus(game::Kind::Link(generation), ..)
        | Event::GameReplay(game::Kind::Link(generation), _)
        | Event::GameExited(game::Kind::Link(generation), _) => Some(*generation),
        _ => None,
    }
}

fn compatible_players(
    mine: &PlayerInfo,
    peer: &PlayerInfo,
    room_settings_sync: bool,
) -> Result<(), String> {
    if !peer.same_co_op(mine) {
        return Err(format!(
            "{} runs Podrace {}, you run {}: the two can't run together. Update to the newest release.",
            peer.name, peer.version, mine.version
        ));
    }
    if mine.is_pc() {
        if peer.game.as_deref() != Some(podrace_proto::PC_JP_1_0) {
            return Err(if peer.is_pc() {
                format!(
                    "{} is running a different PC build ({}) than yours ({}).",
                    peer.name,
                    peer.game.as_deref().unwrap_or("unknown"),
                    podrace_proto::PC_JP_1_0
                )
            } else {
                format!(
                    "{} is playing the GameCube version, not the PC version. Both players must use the same version.",
                    peer.name
                )
            });
        }
        return Ok(());
    }
    if peer.is_pc() {
        return Err(format!(
            "{} is playing the PC version, not the GameCube version. Both players must use the same version.",
            peer.name
        ));
    }
    if peer.game.as_deref() != Some(disc::LSW1) {
        return Err(format!("{}'s disc isn't LEGO Star Wars (USA).", peer.name));
    }
    if peer.revision != mine.revision {
        return Err(format!(
            "{} has disc revision {}, you have {}.",
            peer.name,
            peer.revision.unwrap_or(0),
            mine.revision.unwrap_or(0)
        ));
    }
    // When the room server and both launchers support host-authoritative room settings, the
    // host's Gecko codes apply automatically for the guest.
    if !(room_settings_sync && peer.room_settings) && peer.codes != mine.codes {
        let count = |c: &Option<String>| match c {
            None => "no codes".to_string(),
            Some(c) => match c.split(':').next() {
                Some("1") => "1 code".to_string(),
                Some(n) => format!("{n} codes"),
                None => "codes".to_string(),
            },
        };
        return Err(format!(
            "Your Gecko codes differ: {} has {} on, you have {}. Turn on the same codes \
             on the Mods page, or the games would play differently.",
            peer.name,
            count(&peer.codes),
            count(&mine.codes)
        ));
    }
    Ok(())
}

impl App {
    /// Plays a saved full-run replay from the beginning (or `from_frame`), or one attempt in it.
    fn play_replay(
        &mut self,
        index: usize,
        title: String,
        from_frame: u32,
        attempt: Option<console_replays::Attempt>,
    ) {
        let Some(path) = self
            .replays
            .as_ref()
            .and_then(|replays| replays.get(index))
            .map(|r| r.path.clone())
        else {
            return;
        };
        self.combined_playback = None;
        self.play_gc_file(&path, title, from_frame, true, attempt);
    }

    fn play_gc_file(
        &mut self,
        path: &std::path::Path,
        title: String,
        from_frame: u32,
        hold: bool,
        attempt: Option<console_replays::Attempt>,
    ) -> bool {
        self.error = None;
        self.notice = None;
        if self.run.is_some() || self.lobby.is_some() {
            self.error = Some("Leave the room to watch a replay.".into());
            return false;
        }
        if self.solo.is_some() {
            self.error = Some("Close your solo run to watch a replay.".into());
            return false;
        }
        if self.playback.is_some() || self.pc_playback.is_some() {
            return false;
        }
        let Some(replay) = replays::load(path) else {
            self.error = Some("Couldn't open that GameCube replay file.".into());
            return false;
        };
        match self.replay_plan(&replay, attempt, from_frame, hold) {
            Ok((plan, note)) => {
                self.notice = note;
                self.start_playback(plan, title);
                self.playback.is_some()
            }
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }

    /// How to play a GameCube replay, and what to tell the player about its mods.
    fn replay_plan(
        &mut self,
        replay: &replays::Replay,
        attempt: Option<console_replays::Attempt>,
        from_frame: u32,
        hold: bool,
    ) -> Result<(game::ReplayPlan, Option<String>), String> {
        let game = RoomMode::GameCube;
        self.load_mods(game);
        let (mods, note) = mods::for_playback(game, Ok(self.mod_list(game)), &replay.meta.mods, replay.meta.seat)
            .and_then(|(mods, note)| Ok((gc_mods::stage(&self.dirs.data, &mods)?, note)))?;
        let plan = game::ReplayPlan {
            path: replay.path.clone(),
            mods,
            seat_names: if replay.meta.spectator {
                let host = if replay.meta.seat == 0 { &replay.meta.me } else { &replay.meta.partner };
                game::spectate_names(host)
            } else {
                game::seat_names(replay.meta.seat, &replay.meta.me, &replay.meta.partner)
            },
            dual_core: replay.meta.dual_core,
            old_nametags: replay.meta.old_nametags(),
            fast_loads: replay.meta.fast_loads,
            quick_loads: replay.meta.quick_loads(),
            quiet_loads: replay.meta.quick_loads()
                && replay.meta.link_compat.is_some_and(|compat| compat >= 155),
            old_disc_timing: replay.meta.old_disc_timing(),
            attempt,
            from_frame: from_frame.min(replay.frames.saturating_sub(1)),
            hold,
            live: false,
        };
        Ok((plan, note))
    }

    fn start_playback(&mut self, plan: game::ReplayPlan, title: String) {
        let Some(emulator) = game::find_emulator(&self.settings) else {
            self.error = Some("The emulator isn't beside Podrace.".into());
            return;
        };
        // It writes to the same cache.
        self.shader_prep = None;
        shaders::merge(&self.dirs.data, &self.dirs.user);
        match Game::start(
            &emulator,
            &self.settings,
            &self.dirs.user,
            game::Launch::Replay(&plan),
            &plan.seat_names,
            self.events_tx.clone(),
            self.wake.clone(),
        ) {
            Ok(game) => {
                self.playback = Some(Playback {
                    game,
                    plan,
                    stopping: false,
                    title,
                    watched: Watched { status: "starting".into(), ..Default::default() },
                })
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Plays PC recordings from their saves in a folder of their own. `trusted`: the player lets the files' own
    /// game states in, though this PC may not have made them.
    fn watch_pc(&mut self, source: pc_watch::Source, title: String, trusted: bool, from: pc_watch::Place) {
        self.error = None;
        self.notice = None;
        if self.run.is_some() || self.lobby.is_some() {
            self.error = Some("Leave the room to watch a replay.".into());
            return;
        }
        if self.solo.is_some() || self.pc_starting || self.pc_game.is_some() {
            self.error = Some("Close the game first to watch a replay.".into());
            return;
        }
        if self.playback.is_some() || self.pc_playback.is_some() {
            return;
        }
        if self.watching.is_some() {
            self.error = Some("Stop watching the live run first.".into());
            return;
        }
        self.load_mods(RoomMode::Pc);
        let setup = match self.pc_setup() {
            Some(Ok(setup)) => setup,
            Some(Err(why)) => {
                self.error = Some(why);
                return;
            }
            None => {
                self.error = Some("Choose your PC game folder on Play first.".into());
                return;
            }
        };
        let log = self.dirs.data.join("pc-replay.log");
        if let Some(why) = pc::launch_blocker(&pc::prefix(&self.dirs.data), &setup.install, &log) {
            self.error = Some(why);
            return;
        }
        let path = match &source {
            pc_watch::Source::Files(paths) => paths.first().cloned().unwrap_or_default(),
            pc_watch::Source::Archive(path) => path.clone(),
        };
        self.pc_playback = Some(PcPlayback { path, title, trusted, status: "starting".into(), ..Default::default() });
        self.start_watching(setup, move |setup| pc_watch::Run::open(setup, &source, trusted, from).map(Box::new));
    }

    fn start_watching(
        &self,
        setup: pc_watch::Setup,
        open: impl FnOnce(&pc_watch::Setup) -> Result<Box<pc_watch::Run>, String> + Send + 'static,
    ) {
        let (events, wake) = (self.events_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let started = open(&setup)
                .and_then(|run| run.start(&setup, events.clone(), wake.clone()).map(|game| (run, game)));
            let _ = events.send(Event::PcReplayStarted(started));
            wake();
        });
    }

    /// None without a game folder.
    fn pc_setup(&mut self) -> Option<Result<pc_watch::Setup, String>> {
        let install = match self.pc_install().cloned()? {
            Ok(install) => install,
            Err(why) => return Some(Err(why.to_string())),
        };
        let mods = match &self.pc_mods.found {
            Some(Err(why)) => Err(why.clone()),
            _ => Ok(self.mod_list(RoomMode::Pc).to_vec()),
        };
        let display = self.settings.pc_display();
        Some(Ok(pc_watch::Setup { data: self.dirs.data.clone(), install, display, mods }))
    }

    fn pc_replay_exited(&mut self, code: Option<i32>) {
        let Some(mut playback) = self.pc_playback.take().filter(|p| !p.stopping) else { return };
        let Some(mut run) = playback.run.take() else { return };
        let log = playback.game.take().map_or_else(|| self.dirs.data.join("pc-replay.log"), |game| game.log);
        let jumps = playback.status == "jump" && code == Some(0) && run.jump(&playback.detail).is_some();
        let result = playback_result(&playback, code);
        if !jumps {
            if playback.status != "ended" && code != Some(0) && playback.mismatch.is_none() {
                self.error = Some(pc_failure(code, &log));
                return;
            }
            run.exact &= result == PlaybackResult::Verified;
        }
        // The next part goes on in the same game, unless that couldn't take it.
        let goes_on = matches!(result, PlaybackResult::Verified | PlaybackResult::Unclear(_));
        if jumps || (goes_on && run.next()) {
            if let Some(Ok(setup)) = self.pc_setup() {
                playback.status = "starting".into();
                self.pc_playback = Some(playback);
                self.start_watching(setup, move |_| Ok(run));
            }
            return;
        }
        let title = &playback.title;
        let seeked = matches!(&result, PlaybackResult::Unclear(why) if why.starts_with("Played (seeked"));
        // Wherever this one went, another may have played all of it.
        let exact = (run.exact && result == PlaybackResult::Verified)
            || (seeked && self.pc_preparer.exact(&run) == Some(true) && playback.mismatch.is_none());
        match result {
            PlaybackResult::Closed => {}
            PlaybackResult::Failed(why) => self.error = Some(format!("{why} Log: {}", log.display())),
            _ if exact && run.mismatch => {
                self.error = Some(format!(
                    "Every recording of {title} played back exactly, but the saves of one don't fit those before it."
                ));
            }
            _ if exact => self.notice = Some(format!("Verified: {title} played back exactly as it was recorded.")),
            PlaybackResult::Unclear(why) if !seeked => self.error = Some(format!("Watched {title}. {why}")),
            _ => {}
        }
    }

    /// Plays recordings unseen while nothing else runs, or alongside the one being watched.
    fn prepare_pc_replays(&mut self) {
        if self.pc_playback.is_none() && self.busy() {
            self.pc_preparer.pause();
            return;
        }
        if !self.pc_preparer.has_room() {
            return;
        }
        if self.pc_mods.found.is_none() {
            self.load_mods(RoomMode::Pc);
        }
        if let Some(Ok(setup)) = self.pc_setup() {
            self.pc_preparer.start(&setup, &self.events_tx, &self.wake);
        }
    }

    /// Plays a GameCube `.podrace-run` archive from segment 0 (playing each segment back-to-back) or jumps
    /// straight into a chosen segment & frame (e.g. clicking a room in the unified Rooms table).
    fn play_combined_run(
        &mut self,
        run_path: &std::path::Path,
        segment_index: Option<usize>,
        from_frame: u32,
    ) {
        self.error = None;
        self.notice = None;
        let (manifest, temp, segment_paths) = match combined_runs::extract_for_playback(run_path) {
            Ok(extracted) => extracted,
            Err(e) => {
                self.error = Some(format!("Couldn't open combined run: {e}"));
                return;
            }
        };
        let start_seg = segment_index.unwrap_or(0);
        let Some(seg_path) = segment_paths.get(start_seg).cloned() else {
            self.error = Some("That segment wasn't found in the combined run.".into());
            return;
        };
        let total_segs = segment_paths.len();
        let single_segment = segment_index.is_some();
        let continuity_mismatch =
            combined_runs::overall_continuity(&manifest.segments) == combined_runs::Continuity::Mismatch;
        let seg_title = format!("{} (Segment {}/{})", manifest.title, start_seg + 1, total_segs);
        let hold = single_segment || start_seg + 1 == total_segs;
        if self.play_gc_file(&seg_path, seg_title, from_frame, hold, None) {
            self.combined_playback = Some(CombinedPlayback {
                run_path: run_path.to_path_buf(),
                title: manifest.title,
                _temp: temp,
                segment_paths,
                current: start_seg,
                single_segment,
                all_verified: segment_index.is_none() && from_frame == 0,
                continuity_mismatch,
            });
        }
    }

    fn advance_combined_gc_playback(
        &mut self,
        reason: &str,
        damaged: bool,
        log_path: &std::path::Path,
    ) -> bool {
        let Some(mut cp) = self.combined_playback.take() else {
            return false;
        };
        if cp.single_segment {
            return false;
        }
        if damaged {
            self.error = Some(format!(
                "{} (Segment {}/{}) stopped: {reason}. Log: {}",
                cp.title,
                cp.current + 1,
                cp.segment_paths.len(),
                log_path.display()
            ));
            return true;
        }
        if !reason.starts_with("end of the") {
            return true;
        }
        cp.all_verified &= reason == "end of the replay";
        let next = cp.current + 1;
        if next < cp.segment_paths.len() {
            let next_path = cp.segment_paths[next].clone();
            let seg_title = format!("{} (Segment {}/{})", cp.title, next + 1, cp.segment_paths.len());
            cp.current = next;
            let hold = next + 1 == cp.segment_paths.len();
            if self.play_gc_file(&next_path, seg_title, 0, hold, None) {
                self.combined_playback = Some(cp);
            }
            return true;
        }
        let n = cp.segment_paths.len();
        if cp.continuity_mismatch {
            self.error = Some(format!(
                "Watched {} ({n} segments). Continuity check flagged a mismatch between segments.",
                cp.title
            ));
        } else if cp.all_verified {
            self.notice = Some(format!(
                "Verified: each of the {n} parts of {} played from start to end just as it was recorded.",
                cp.title
            ));
        } else {
            self.notice = Some(format!("Finished watching {} ({n} segments).", cp.title));
        }
        true
    }

    /// Everything that there is of a recorded run.
    fn delete_pc_run(&mut self, paths: &[std::path::PathBuf]) -> std::io::Result<()> {
        paths.iter().try_for_each(|path| {
            self.pc_preparer.forget(path);
            pc_replays::delete(path)
        })
    }

    fn stop_pc_replay(&mut self) {
        if let Some(playback) = &mut self.pc_playback {
            playback.stopping = true;
            if let Some(game) = &playback.game {
                game.stop("stopped");
            }
        }
    }

    fn save_combined_run(
        &mut self,
        platform: combined_runs::Platform,
        paths: &[std::path::PathBuf],
        title: Option<&str>,
    ) {
        self.error = None;
        let root = match platform {
            combined_runs::Platform::Gc => replays::root(&self.dirs.data),
            combined_runs::Platform::Pc => pc_replays::root(&self.dirs.data),
        };
        match combined_runs::create(&root, platform, paths, title) {
            Ok(run) => {
                let extra = run
                    .manifest
                    .any_percent
                    .as_ref()
                    .map(|ap| format!(" · Any% {}", replays::format_split_time(ap.gameplay_frames, platform == combined_runs::Platform::Gc)))
                    .unwrap_or_default();
                self.notice = Some(format!(
                    "Saved combined run \"{}\" ({} segments{extra}).",
                    run.manifest.title,
                    run.manifest.segments.len()
                ));
                self.combine_picker = None;
                self.open_combined_rooms = Some(run.path);
                match platform {
                    combined_runs::Platform::Gc => {
                        self.invalidate_replays();
                        self.load_replays();
                    }
                    combined_runs::Platform::Pc => {
                        self.invalidate_pc_replays();
                        self.load_pc_replays();
                    }
                }
            }
            Err(e) => self.error = Some(format!("Couldn't combine replays: {e}")),
        }
    }

    /// Adds the picked files, and says what didn't work of them.
    fn import_replays(&mut self, files: &[std::path::PathBuf]) {
        let (journals, others): (Vec<_>, Vec<_>) = files.iter().partition(|file| console_replays::journal(file));
        let mut failed = Vec::new();
        let name = |file: &std::path::Path| file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        for file in others {
            self.import_any_replay(file);
            failed.extend(self.error.take().map(|why| (name(file), why)));
        }
        let mut runs = Vec::new();
        for file in journals {
            match console_replays::read(file) {
                Ok(run) => runs.push(run),
                Err(e) => failed.push((name(file), format!("Couldn't read that recording: {e}"))),
            }
        }
        self.copy_recordings(runs);
        self.error = match failed.as_slice() {
            [] => self.error.take(),
            [(_, why)] if files.len() == 1 => Some(why.clone()),
            [(file, why)] => Some(format!("{file}: {why}")),
            [(file, why), more @ ..] => Some(format!("{} files weren't added. {file}: {why}", more.len() + 1)),
        };
        if files.len() > failed.len() + 1 && self.notice.is_some() {
            self.notice = Some(format!("Added {} files.", files.len() - failed.len()));
        }
    }

    fn import_any_replay(&mut self, src: &std::path::Path) {
        self.error = None;
        if src.extension().and_then(|e| e.to_str()) == Some(combined_runs::EXTENSION) {
            match combined_runs::import(
                src,
                &replays::root(&self.dirs.data),
                &pc_replays::root(&self.dirs.data),
            ) {
                Ok((run, temp, paths)) => {
                    self.notice = Some(format!(
                        "Imported combined run \"{}\" ({} segments).",
                        run.manifest.title,
                        run.manifest.segments.len()
                    ));
                    match run.manifest.platform {
                        combined_runs::Platform::Gc => {
                            self.invalidate_replays();
                            self.load_replays();
                        }
                        combined_runs::Platform::Pc => {
                            self.pc_preparer.imported_run(&self.dirs.data, temp, paths);
                            self.invalidate_pc_replays();
                            self.load_pc_replays();
                        }
                    }
                }
                Err(e) => self.error = Some(format!("Couldn't import combined run: {e}")),
            }
            return;
        }
        if console_replays::journal(src) {
            match console_replays::read(src) {
                Ok(run) => self.copy_recordings(vec![run]),
                Err(e) => self.error = Some(format!("Couldn't read that recording: {e}")),
            }
            return;
        }
        if replays::is_replay(src) {
            match replays::import(src, &replays::root(&self.dirs.data)) {
                Ok(path) => {
                    self.prepare_replay(path);
                    self.notice = Some("Added the replay to GameCube Replays.".into());
                    self.invalidate_replays();
                    self.load_replays();
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    self.error = Some("There's already a replay with that name in GameCube Replays.".into())
                }
                Err(e) => self.error = Some(format!("Couldn't import the replay: {e}")),
            }
            return;
        }
        self.import_pc_replay(src);
    }

    /// Copies console recordings to this computer in the background.
    fn copy_recordings(&mut self, runs: Vec<console_replays::Run>) {
        if runs.is_empty() {
            return;
        }
        if self.console_copy.is_some() {
            self.error = Some("Podrace is still copying recordings. Try again when it's done.".into());
            return;
        }
        let root = replays::root(&self.dirs.data);
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        self.console_copy = Some(std::thread::spawn(move || {
            let mut copied = Copied::default();
            for run in &runs {
                match console_replays::import(run, &root) {
                    Ok(path) => copied.paths.push(path),
                    // The card may be gone, which goes for all of them.
                    Err(e) => copied.error = Some(format!("Couldn't copy recording {}: {e}", run.number)),
                }
            }
            if events.send(Event::ConsoleCopied(copied)).is_ok() {
                wake();
            }
        }));
    }

    /// Copies what is new on a card. A copy that was deleted stays deleted, and one that failed isn't
    /// tried again and again.
    fn copy_new_from_cards(&mut self) {
        if self.console_copy.is_some() {
            return;
        }
        let new = |run: &&console_replays::Run| !run.copied_before && !self.copy_tried.contains(&run.id);
        let runs: Vec<_> = self.only_on_cards.iter().filter(new).cloned().collect();
        self.copy_tried.extend(runs.iter().map(|run| run.id.clone()));
        self.copy_recordings(runs);
    }

    /// Puts the recorder on this card in the background.
    fn install_recorder(&mut self, card: std::path::PathBuf) {
        let Some(src) = sd_cards::bundled() else {
            self.save_console_dol();
            return;
        };
        if std::mem::replace(&mut self.installing_recorder, true) {
            return;
        }
        self.error = None;
        let (events, wake) = (self.events_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let result = sd_cards::install(&src, &card)
                .map_err(|e| format!("Couldn't copy podrace.dol. {}", sd_cards::why(&e)));
            if events.send(Event::RecorderInstalled(result)).is_ok() {
                wake();
            }
        });
    }

    /// Saves a GameCube replay as a file to share.
    fn export_gc_replay(&mut self, src: &std::path::Path, dst: &std::path::Path) {
        self.error = None;
        let result = if console_replays::journal(src) {
            console_replays::read(src).and_then(|run| console_replays::save(&run, dst))
        } else {
            replays::export(src, dst)
        };
        match result {
            Ok(()) => self.notice = Some(format!("Exported the replay to {}.", dst.display())),
            Err(e) => self.error = Some(format!("Couldn't export the replay: {e}")),
        }
    }

    /// Saves one attempt of a console recording as a file to share.
    fn export_attempt(
        &mut self,
        replay: &replays::Replay,
        attempt: &console_replays::Attempt,
        dst: &std::path::Path,
    ) {
        self.error = None;
        match console_replays::save_attempt(replay, attempt, dst) {
            Ok(()) => {
                self.notice = Some(format!("Exported attempt {} to {}.", attempt.number, dst.display()));
                // It may have been saved among them.
                self.invalidate_replays();
                self.load_replays();
            }
            Err(e) => self.error = Some(format!("Couldn't export attempt {}: {e}", attempt.number)),
        }
    }

    fn import_pc_replay(&mut self, src: &std::path::Path) {
        self.error = None;
        match pc_replays::import(src, &pc_replays::root(&self.dirs.data)) {
            Ok(dst) => {
                let name = dst
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("the replay");
                self.notice = Some(format!("Imported {name}."));
                self.pc_preparer.imported(&self.dirs.data, dst);
                self.invalidate_pc_replays();
                self.load_pc_replays();
            }
            Err(why) => self.error = Some(format!("Couldn't import replay: {why}")),
        }
    }

    /// One recording is a file of its own, and several make an archive.
    fn export_pc_replay(&mut self, paths: &[std::path::PathBuf], dst: &std::path::Path) {
        self.error = None;
        let result = match paths {
            [one] => pc_replays::export(one, dst),
            _ => combined_runs::export_paths(combined_runs::Platform::Pc, paths, dst),
        };
        match result {
            Ok(()) => self.notice = Some(format!("Exported replay to {}.", dst.display())),
            Err(e) => self.error = Some(format!("Couldn't export replay: {e}")),
        }
    }

    /// Saves the console recorder where the player picks, or opens the download page if this copy of
    /// Podrace came without it.
    fn save_console_dol(&mut self) {
        self.error = None;
        let Some(src) = sd_cards::bundled() else {
            open_url(&format!("https://github.com/{}/releases", update::REPO));
            self.notice = Some("Get podrace.dol from the releases page that opened.".into());
            return;
        };
        let dialog = rfd::FileDialog::new()
            .set_title("Save podrace.dol to your SD card")
            .set_file_name("podrace.dol")
            .add_filter("GameCube DOL", &["dol"]);
        self.ask(move || dialog.save_file(), move |app, dst| match copy_to_card(&src, &dst) {
            Ok(()) => {
                app.notice = Some(format!(
                    "Saved podrace.dol to {}. Eject the card before you take it out.",
                    dst.display()
                ))
            }
            Err(e) => app.error = Some(format!("Couldn't save podrace.dol: {e}")),
        });
    }

    fn export_combined_run(&mut self, src: &std::path::Path, dst: &std::path::Path) {
        self.error = None;
        match combined_runs::export(src, dst) {
            Ok(()) => {
                self.notice = Some(format!("Exported combined run to {}.", dst.display()));
            }
            Err(e) => self.error = Some(format!("Couldn't export combined run: {e}")),
        }
    }
}

impl App {
    /// Starts the game for one player on their own, with their settings, controls and Gecko codes.
    /// After a run's or a solo run's game closes: share its shaders, or ask the first time.
    fn after_run(&mut self) {
        match self.settings.share_shaders {
            Some(true) => self.share_shaders_now(),
            Some(false) => {}
            None => self.ask_share_shaders = shaders::has_cache(&self.dirs.user),
        }
    }

    /// Sends this player's new shaders, off the UI thread.
    pub fn share_shaders_now(&self) {
        let data = self.dirs.data.clone();
        let user = self.dirs.user.clone();
        let sys = game::find_emulator(&self.settings).and_then(|e| shaders::sys_dir(&e));
        std::thread::spawn(move || shaders::share(&data, &user, sys.as_deref()));
    }

    fn start_solo(&mut self) {
        (self.error, self.ended) = (None, None);
        if self.solo.is_some() || self.lobby.is_some() {
            return;
        }
        if self.playback.is_some() || self.pc_playback.is_some() {
            self.error = Some("Close the replay first.".into());
            return;
        }
        if self.watching.is_some() {
            self.error = Some("Stop watching first.".into());
            return;
        }
        if self
            .dolphin
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
        {
            self.error =
                Some("Close Podrace Dolphin first: the run uses the same emulator data.".into());
            return;
        }
        if let Err(e) = self.ready_to_play() {
            self.error = Some(e);
            return;
        }
        let Some(emulator) = game::find_emulator(&self.settings) else {
            return;
        };
        self.settings.save(&self.dirs);
        let codes = match self.codes.write_run_file(&self.dirs.user) {
            Ok(codes) => codes,
            Err(e) => {
                self.error = Some(format!("Couldn't write the Gecko codes: {e}"));
                return;
            }
        };
        self.load_mods(RoomMode::GameCube);
        let staged = self.picked_mods(RoomMode::GameCube).and_then(|mods| {
            let used = mods.iter().map(|m| mods::Used::new(RoomMode::GameCube, m, &[0])).collect();
            Ok((gc_mods::stage(&self.dirs.data, &mods)?, used))
        });
        let (mods, used_mods): (_, Vec<_>) = match staged {
            Ok(staged) => staged,
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        let record = if self.settings.gc_records_solo() || self.shares(RoomMode::GameCube) {
            let meta = replays::Meta {
                version: VERSION.to_string(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: replays::now(),
                me: self.settings.name.trim().to_string(),
                solo: true,
                revision: self.disc_id.as_ref().map(|d| d.revision),
                codes: codes.is_some(),
                dual_core: self.settings.dual_core,
                fast_loads: self.solo_fast_loads,
                mods: used_mods,
                ..Default::default()
            };
            match replays::create(&replays::root(&self.dirs.data), &meta, codes.as_deref()) {
                Ok(path) => Some(path),
                Err(e) => {
                    self.log
                        .push(format!("Couldn't save a replay of this run: {e}"));
                    None
                }
            }
        } else {
            None
        };
        let _ = controls::ensure_defaults(&self.dirs.user);
        // It writes to the same cache.
        self.shader_prep = None;
        shaders::merge(&self.dirs.data, &self.dirs.user);
        match Game::start(
            &emulator,
            &self.settings,
            &self.dirs.user,
            game::Launch::Solo {
                codes: codes.as_deref(),
                mods: mods.as_deref(),
                record: record.as_deref(),
                fast_loads: self.solo_fast_loads,
            },
            &game::seat_names(0, &self.settings.name, ""),
            self.events_tx.clone(),
            self.wake.clone(),
        ) {
            Ok(game) => {
                self.share_run(RoomMode::GameCube, record.as_deref(), false);
                self.solo = Some(Solo {
                    game,
                    status: "starting".into(),
                    detail: String::new(),
                    stopping: false,
                    replay: record,
                })
            }
            Err(e) => {
                if let Some(path) = &record {
                    let _ = replays::delete(path);
                }
                self.error = Some(e)
            }
        }
    }

    /// Closes the solo run's game.
    fn stop_solo(&mut self) {
        if let Some(solo) = &mut self.solo {
            solo.stopping = true;
            solo.game.kill();
        }
    }
}

/// The link's path ("direct host/srflx 23 ms", "relay ...") in words.
fn describe_path(path: &str) -> String {
    let rtt = path
        .split_whitespace()
        .rev()
        .nth(1)
        .filter(|_| path.ends_with(" ms"))
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|&ms| ms >= 0);
    let how = if path.starts_with("relay") {
        "Connected through a relay"
    } else {
        "Connected directly"
    };
    match rtt {
        Some(ms) => format!("{how}, {ms} ms round trip."),
        None => format!("{how}."),
    }
}

fn update_downloads(dirs: &Dirs) -> std::path::PathBuf {
    dirs.data.join("Updates")
}

/// The waits between the tries of the check at startup. They end soon, so that a download never
/// starts in the middle of a run.
const UPDATE_RETRIES: &[std::time::Duration] =
    &[std::time::Duration::from_secs(5), std::time::Duration::from_secs(20)];

/// Asks GitHub for a newer release on a thread of its own, and downloads it if this install can
/// take it. Reports each step as an Event::Update.
fn check_for_update(
    install: &update::Install,
    dirs: &Dirs,
    beta: bool,
    waits: &'static [std::time::Duration],
    events: Sender<Event>,
    ctx: egui::Context,
) {
    let install = install.clone();
    let downloads = update_downloads(dirs);
    std::thread::spawn(move || {
        let send = |status| {
            let _ = events.send(Event::Update(status));
            ctx.request_repaint();
        };
        // PODRACE_UPDATE_TEST_FROM=0.1.0: check as that version, to test an update.
        let current = std::env::var("PODRACE_UPDATE_TEST_FROM").unwrap_or_else(|_| VERSION.into());
        let release = match update::retry(waits, std::thread::sleep, || update::check(&install, &current, beta)) {
            Ok(Some(release)) => release,
            Ok(None) => return send(update::Status::UpToDate),
            Err(e) => {
                eprintln!("Podrace: {e}");
                return send(update::Status::CheckFailed(e));
            }
        };
        if let update::Install::Manual(why) = &install {
            eprintln!(
                "Podrace {} is out; this copy can't update itself: {why}",
                release.version
            );
            send(update::Status::Manual(release));
            return;
        }
        match update::download(&install, &release, &downloads, || {
            send(update::Status::Downloading(release.version.clone()));
        }) {
            Ok(ready) => send(update::Status::Ready(ready)),
            Err(e) => {
                eprintln!("Podrace: {e}");
                send(update::Status::Manual(release));
            }
        }
    });
}

/// Copies a file and waits until it's on the card. Not `fs::copy`: it empties a file copied onto
/// itself, and FAT cards can refuse the permissions it copies.
fn copy_to_card(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    if dst.exists() && src.canonicalize()? == dst.canonicalize()? {
        return Err(std::io::Error::other("that's Podrace's own copy. Pick another folder."));
    }
    let mut from = std::fs::File::open(src)?;
    let mut to = std::fs::File::create(dst)?;
    std::io::copy(&mut from, &mut to)?;
    to.sync_all()
}

/// Opens a web page in the player's browser.
fn open_url(url: &str) {
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("explorer");
        c.arg(url);
        c
    } else {
        let mut c = std::process::Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        });
        c.arg(url);
        c
    };
    let _ = command.spawn();
}

fn open_path(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(path).spawn();
}

fn main() -> eframe::Result<()> {
    // `podrace --hidusbf ...`: Podrace, elevated, changing the adapter's rate.
    if let Some(code) = adapter::helper_main() {
        std::process::exit(code);
    }
    // `podrace --gc-adapter`: only reads the GameCube adapter for the PC game on Linux.
    if let Some(code) = gc_adapter::main() {
        std::process::exit(code);
    }
    // rustls needs one crypto backend for the whole process: the room server's wss:// connection and
    // the update check both take it from here, and rustls panics if none is chosen.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    #[cfg(windows)]
    if let Some(code) = adapter::installer_main() {
        std::process::exit(code);
    }
    // `podrace --input-window`: only what each player holds, for OBS.
    if let Some(done) = input_window::main() {
        return done;
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Podrace")
            .with_inner_size([1000.0, 680.0])
            .with_min_inner_size([820.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Podrace",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}

#[cfg(test)]
mod tests {
    /// Saves a real run as a video the way the Replays page does, with the real game. It needs that game, so
    /// it is for a person or an agent to run: the recordings in PODRACE_TEST_VIDEO, the file to write in
    /// PODRACE_TEST_VIDEO_OUT, and the disc in PODRACE_TEST_DISC or the PC game's folder in
    /// PODRACE_TEST_PC_GAME. PODRACE_TEST_VIDEO_HEIGHT is how sharp, if not 1080.
    #[test]
    #[ignore]
    fn saves_a_real_run_as_a_video() {
        let Some(recordings) = std::env::var_os("PODRACE_TEST_VIDEO") else { return };
        let paths: Vec<std::path::PathBuf> = std::env::split_paths(&recordings).collect();
        let out = std::path::PathBuf::from(std::env::var_os("PODRACE_TEST_VIDEO_OUT").expect("where to save it"));
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::ui::previews::app(dir.path(), true);
        if let Some(height) = std::env::var("PODRACE_TEST_VIDEO_HEIGHT").ok().and_then(|h| h.parse().ok()) {
            app.settings.video_height = height;
        }
        // "first-last": only those frames of the run.
        let range = std::env::var("PODRACE_TEST_VIDEO_RANGE").ok().and_then(|range| {
            let (first, last) = range.split_once('-')?;
            Some((first.parse().ok()?, last.parse().ok()?))
        });
        // A combined run, or several recordings to make one of: GameCube ones always, PC ones when asked,
        // as those are a run by themselves too.
        use super::combined_runs::Platform;
        let is = |path: &std::path::Path, ending: &str| path.extension().is_some_and(|has| has == ending);
        let platform = if is(&paths[0], super::replays::EXTENSION) { Platform::Gc } else { Platform::Pc };
        let combine = platform == Platform::Gc || std::env::var_os("PODRACE_TEST_VIDEO_COMBINE").is_some();
        let combined = match paths.as_slice() {
            [run] if is(run, super::combined_runs::EXTENSION) => Some(super::combined_runs::load(run).expect("a combined run")),
            [_, _, ..] if combine => Some(super::combined_runs::create(dir.path(), platform, &paths, Some("test")).unwrap()),
            _ => None,
        };
        let pc = match &combined {
            Some(run) => run.manifest.platform == super::combined_runs::Platform::Pc,
            None => paths[0].extension().is_some_and(|ending| ending == super::pc_replays::EXTENSION),
        };
        if pc {
            app.settings.pc_game = std::env::var_os("PODRACE_TEST_PC_GAME").map(Into::into);
            app.pc_check = None;
            let source = match combined {
                Some(run) => super::pc_watch::Source::Archive(run.path),
                None => super::pc_watch::Source::Files(paths),
            };
            app.save_pc_video(source, range, out);
        } else {
            app.settings.disc = std::env::var_os("PODRACE_TEST_DISC").map(Into::into);
            match combined {
                Some(run) => app.save_gc_run_video(run.path, out),
                None => app.save_video(paths[0].clone(), None, range, out),
            }
        }
        // A test may have fewer cores to itself than the computer has, and a short recording to share out.
        let number = |name| std::env::var(name).ok().and_then(|n| n.parse::<u32>().ok());
        if let (Some(video), Some(parts)) = (app.video.as_mut(), number("PODRACE_TEST_VIDEO_PARTS")) {
            video.parts = parts as usize;
        }
        if let (Some(video), Some(frames)) = (app.video.as_mut(), number("PODRACE_TEST_VIDEO_SHORTEST")) {
            video.shortest = frames;
        }
        assert_eq!(app.error, None);
        let ctx = super::egui::Context::default();
        let began = std::time::Instant::now();
        let mut told = began;
        while app.video.is_some() {
            while let Ok(event) = app.events_rx.try_recv() {
                app.handle(event);
            }
            app.follow_video(&ctx);
            if told.elapsed().as_secs() >= 5 {
                told = std::time::Instant::now();
                let path = app.video.as_ref().map(|video| video.path.clone()).unwrap_or_default();
                println!("{:.0} s: {:?}", began.elapsed().as_secs_f64(), app.video_progress(&path));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(began.elapsed().as_secs() < 3600, "it never finished");
        }
        println!("{}", app.log.join("\n"));
        assert_eq!(app.error, None);
        let saved = app.video_saved.expect("no video was saved");
        println!("saved {} in {:.1} s: {:.1} s of video", saved.out.display(), saved.took, saved.seconds);
        assert!(saved.out.is_file());
    }

    use std::time::{Duration, Instant};

    #[test]
    fn a_replay_watched_to_the_end_ends_there_whatever_came_after() {
        let watch = |reports: &[(&str, &str)]| {
            let mut watched = super::Watched::default();
            for (status, detail) in reports {
                watched.note(status.to_string(), detail.to_string());
            }
            watched
        };
        let jumped = "end of the replay (seeked, not verified)";
        let whole = "end of the replay";
        for (reports, reason, verified) in [
            (&[("playing", "")][..], "closed", false),
            (&[("finished", jumped)], jumped, false),
            (&[("finished", jumped), ("paused", "")], jumped, false),
            (&[("finished", whole), ("seeking", "0/1/2"), ("finished", jumped)], whole, true),
            (&[("ended", whole)], whole, true),
            (&[("failed", "it no longer matches"), ("paused", "")], "it no longer matches", false),
        ] {
            let watched = watch(reports);
            assert_eq!(watched.reason(Some(0)), reason);
            assert_eq!(watched.verified, verified);
        }
        assert_eq!(watch(&[("finished", whole)]).reason(None), "the emulator crashed");
    }

    #[test]
    fn pc_failures_distinguish_kills_from_startup_and_crashes() {
        use super::{pc, pc_failure};
        let log = std::path::Path::new("/data/pc-game.log");
        for (code, reason) in [
            (Some(pc::START_FAILED), "couldn't start"),
            (Some(pc::CRASH_CODE), "crashed"),
            (Some(1), "stopped unexpectedly"),
            (None, "stopped unexpectedly"),
        ] {
            let message = pc_failure(code, log);
            assert!(message.contains(reason) && message.ends_with("/data/pc-game.log"));
        }
    }

    #[test]
    fn only_an_exact_whole_clean_playback_reads_as_verified() {
        use super::PlaybackResult::*;
        let play = |status: &str, detail: &str, corrections: &[&str], code, states| {
            let playback = super::PcPlayback {
                title: "a run".into(),
                status: status.into(),
                detail: detail.into(),
                corrections: corrections.iter().map(|c| c.to_string()).collect(),
                trusted: states,
                ..Default::default()
            };
            super::playback_result(&playback, code)
        };
        let result = |status: &str, detail: &str, corrections: &[&str], code| {
            play(status, detail, corrections, code, true)
        };
        assert_eq!(result("ended", "Verified", &[], Some(0)), Verified);
        assert!(matches!(result("ended", "Played (seeked, not verified)", &[], Some(6)), Unclear(_)));
        assert_eq!(
            play("ended", "Could not play: This replay needs a newer Podrace", &[], Some(2), false),
            Failed("This replay needs a newer Podrace.".into())
        );
        assert_eq!(
            result("ended", "Verified; the recording stops early", &[], Some(0)),
            Unclear("It played exactly as recorded. Also: the recording stops early.".into())
        );
        let damage = "the file is damaged, so nothing after 0:27 could be checked";
        assert_eq!(
            result("ended", &format!("Verified; {damage}"), &[], Some(0)),
            Unclear(format!("It played exactly as recorded. Also: {damage}."))
        );
        let corrected = result(
            "ended",
            "Played with 1 correction",
            &["Put right at frame 3600"],
            Some(6),
        );
        assert_eq!(
            corrected,
            Unclear(
                "Played with 1 correction, at 1:00. The game was put back to the recording there, \
                 so this isn't verified."
                    .into()
            )
        );
        let failed = result("ended", "Failed: different from frame 60 on (hash)", &[], Some(5));
        assert!(matches!(failed, Failed(why) if why.contains("different from frame 60")
            && !why.contains("Watch with corrections")));
        let untrusted = play("ended", "Failed: different from frame 60 on (hash)", &[], Some(5), false);
        assert!(matches!(untrusted, Failed(why) if why.contains("Watch with corrections")));
        assert_eq!(
            result("ended", "Played, but the file has nothing to check it with", &[], Some(6)),
            Unclear("Played, but the file has nothing to check it with.".into())
        );
        assert_eq!(result("playing", "60/6000", &[], Some(0)), Closed);
        assert!(matches!(result("playing", "60/6000", &[], None), Failed(_)));
    }

    #[test]
    fn link_events_carry_their_run_generation() {
        use super::{game::Kind, link_generation, Event};
        assert_eq!(link_generation(&Event::GameExited(Kind::Link(4), Some(0))), Some(4));
        assert_eq!(
            link_generation(&Event::GameStatus(Kind::Link(5), "ended".into(), String::new())),
            Some(5)
        );
        assert_eq!(link_generation(&Event::GameSignal(6, serde_json::Value::Null)), Some(6));
        assert_eq!(link_generation(&Event::GameExited(Kind::Solo, Some(0))), None);
        assert_eq!(link_generation(&Event::GameExited(Kind::Replay, None)), None);
    }

    // The fake emulator is a shell script.
    #[cfg(unix)]
    #[test]
    fn a_new_run_does_not_get_the_last_runs_signals() {
        use std::os::unix::fs::PermissionsExt;

        use podrace_proto::ServerMsg;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let mut app = super::ui::previews::app(dir.path(), true);
        let (emulator, heard) = (dir.path().join("emu.sh"), dir.path().join("heard"));
        std::fs::write(&emulator, format!("#!/bin/sh\nexec cat > '{}'\n", heard.display())).unwrap();
        std::fs::set_permissions(&emulator, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.settings.emulator = Some(emulator);
        super::ui::previews::enter_room(&mut app, super::RoomMode::GameCube, 1, true);

        app.on_server(ServerMsg::Signal { data: json!({"k": "old offer"}) });
        assert_eq!(app.pending_signals.len(), 1);
        app.on_server(ServerMsg::Start { delay: 0, run: "run".into(), swapped: false, fast_loads: false });
        assert!(app.run.is_some(), "{:?}", app.error);
        app.on_server(ServerMsg::Signal { data: json!({"k": "new offer"}) });

        let until = Instant::now() + Duration::from_secs(5);
        let mut text = String::new();
        while !text.contains("new offer") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
            text = std::fs::read_to_string(&heard).unwrap_or_default();
        }
        app.run.as_ref().unwrap().game.as_ref().unwrap().stop("stopped");
        assert!(text.contains("new offer") && !text.contains("old offer"), "{text}");
    }

    #[test]
    fn reconnecting_backs_off_until_the_seat_is_given_up() {
        let waits = |r: &super::Reconnect| r.at.saturating_duration_since(Instant::now());
        let first = super::Reconnect::first();
        assert!(waits(&first) <= Duration::from_secs(1));
        let second = first.next().unwrap();
        assert!(waits(&second) > Duration::from_secs(1));
        let third = second.next().unwrap();
        assert!(waits(&third) > Duration::from_secs(3));
        let fourth = third.next().unwrap();
        assert!(waits(&fourth) > Duration::from_secs(4));
        assert_eq!(fourth.until, first.until);
        let late = super::Reconnect {
            attempt: 9,
            at: Instant::now(),
            until: Instant::now() + Duration::from_secs(3),
        };
        assert!(late.next().is_none());
    }

    #[test]
    fn lobby_compatibility_refuses_gamecube_vs_pc_and_ignores_gc_settings_on_pc() {
        use podrace_proto::{PlayerInfo, LINK_COMPAT, PC_JP_1_0};

        let gc = |name: &str, rev: Option<u8>, codes: Option<&str>| PlayerInfo {
            name: name.into(),
            version: "0.7.0".into(),
            game: Some(crate::disc::LSW1.into()),
            revision: rev,
            codes: codes.map(str::to_string),
            link: Some(LINK_COMPAT),
            player_ports: true,
            room_settings: true,
            mods: None,
        };
        let pc = |name: &str| PlayerInfo {
            name: name.into(),
            version: "0.7.0".into(),
            game: Some(PC_JP_1_0.into()),
            revision: None,
            codes: None,
            link: Some(LINK_COMPAT),
            player_ports: false,
            room_settings: false,
            mods: None,
        };
        let old_gc = PlayerInfo {
            name: "Legacy".into(),
            version: "0.7.0".into(),
            game: None,
            revision: None,
            codes: None,
            link: Some(LINK_COMPAT),
            player_ports: false,
            room_settings: false,
            mods: None,
        };

        assert!(super::compatible_players(&pc("Host"), &pc("Guest"), false).is_ok());
        assert!(super::compatible_players(&gc("Host", Some(0), None), &gc("Guest", Some(0), None), true).is_ok());

        let gc_sees_pc =
            super::compatible_players(&gc("Host", Some(0), None), &pc("Guest"), true).unwrap_err();
        assert!(gc_sees_pc.contains("PC version"), "got: {gc_sees_pc}");

        let pc_sees_gc =
            super::compatible_players(&pc("Host"), &gc("Guest", Some(0), Some("1:abc")), false)
                .unwrap_err();
        assert!(pc_sees_gc.contains("GameCube version"), "got: {pc_sees_gc}");

        let pc_sees_old = super::compatible_players(&pc("Host"), &old_gc, false).unwrap_err();
        assert!(pc_sees_old.contains("GameCube version"), "got: {pc_sees_old}");

        let mut old_pc = pc("OldPC");
        old_pc.link = Some(LINK_COMPAT - 1);
        assert!(super::compatible_players(&pc("Host"), &old_pc, false).is_err());
    }

    pub(crate) fn pc_run() -> super::Run {
        super::Run {
            generation: 1,
            mode: super::RoomMode::Pc,
            game: None,
            swapped: false,
            status: "starting".into(),
            detail: String::new(),
            stopping: false,
            stop_reason: None,
            playing: false,
            desync: None,
            repairs: Vec::new(),
            peer_ended: false,
            path: String::new(),
            replay: None,
        }
    }

    #[test]
    fn each_player_reads_their_own_reason_for_no_link() {
        let mut run = pc_run();
        run.on_status("connecting".into(), "Starting PC link".into());
        assert_eq!(run.never_linked(), None);
        run.on_status("connecting".into(), "No link yet. Your network blocks it".into());
        let why = run.never_linked().unwrap();
        assert_eq!(why, "couldn't connect. Your network blocks it");
        assert_eq!(super::reason_for_partner(&why), "couldn't connect");
        assert_eq!(super::reason_for_partner("stopped"), "stopped");
        let why = format!("{}The mod moon is damaged", super::game::MODS_FAILED);
        assert_eq!(super::reason_for_partner(&why), "the emulator couldn't start the mods");

        // The runner doesn't repeat why Podrace stopped it.
        assert_eq!(run.ended_detail("Game closed".into()), "Game closed");
        run.stop(&why);
        assert_eq!(run.ended_detail("Game closed".into()), why);
        assert_eq!(run.ended_detail("PC game failed. See pc-run.log".into()), "PC game failed. See pc-run.log");

        run.on_status("playing".into(), String::new());
        assert_eq!(run.never_linked(), None);
    }

    #[test]
    fn desync_keeps_run_playing_persists_across_link_updates_and_preserves_end() {
        let mut run = pc_run();

        assert!(!run.on_status("playing".into(), "1 frame delay, 32 ms RTT".into()));
        assert!(run.playing);
        assert_eq!(run.status, "playing");

        // First desync sets the notice without clobbering playing status/detail.
        assert!(run.on_status("desync".into(), "frame 1200".into()));
        assert!(run.playing);
        assert_eq!(run.status, "playing");
        assert_eq!(run.detail, "1 frame delay, 32 ms RTT");
        assert_eq!(run.desync.as_deref(), Some("frame 1200"));

        // Duplicate desync does not re-notify.
        assert!(!run.on_status("desync".into(), "frame 1205".into()));
        assert_eq!(run.desync.as_deref(), Some("frame 1200"));

        // Subsequent linked / reconnect / playing lines keep the desync notice alive.
        assert!(!run.on_status("linked".into(), "direct host/srflx 30 ms".into()));
        assert_eq!(run.status, "playing");
        assert_eq!(run.path, "direct host/srflx 30 ms");
        assert_eq!(run.desync.as_deref(), Some("frame 1200"));

        assert!(!run.on_status("connecting".into(), "Reconnecting to peer".into()));
        assert!(run.playing);
        assert_eq!(run.status, "connecting");
        assert_eq!(run.desync.as_deref(), Some("frame 1200"));

        assert!(!run.on_status("playing".into(), "Reconnected (28 ms RTT)".into()));
        assert_eq!(run.status, "playing");
        assert_eq!(run.detail, "Reconnected (28 ms RTT)");
        assert_eq!(run.desync.as_deref(), Some("frame 1200"));

        // A repair is kept for the whole run and doesn't end it.
        assert!(!run.on_status("repaired".into(), "frame 900".into()));
        assert!(!run.on_status("repaired".into(), "frame 1100".into()));
        assert_eq!(run.status, "playing");
        let notice = super::repair_notice(&run.repairs);
        assert!(notice.contains("2 times (frame 900, frame 1100)") && notice.contains("still counts"));

        // "ended" still transitions cleanly so GameExited sees run.status == "ended".
        assert!(!run.on_status("ended".into(), "reset".into()));
        assert_eq!(run.status, "ended");
        assert_eq!(run.detail, "reset");

        // Late desync after ended does not overwrite "ended".
        assert!(!run.on_status("desync".into(), "late".into()));
        assert_eq!(run.status, "ended");

        assert!(super::desync_notice("frame 1200").contains("Ctrl+Shift+R"));
        assert!(super::desync_notice("frame 1200").contains("no longer match"));
        assert!(super::desync_notice("").contains("Ctrl+Shift+R"));
    }

    /// Podrace with a GameCube mod from a file, called moon.
    fn with_gc_mod(dir: &std::path::Path) -> super::App {
        use super::{mod_files, RoomMode};
        let mut app = super::ui::previews::app(dir, true);
        let folder = mod_files::root(RoomMode::GameCube, &app.dirs.data);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("moon.zip"), mod_files::tests::gc_mod("moon", false)).unwrap();
        // A file that can't run, so no test finds and starts a real emulator.
        let emulator = dir.join("emulator");
        std::fs::write(&emulator, b"").unwrap();
        app.settings.emulator = Some(emulator);
        app.load_mods(RoomMode::GameCube);
        app
    }

    #[test]
    fn a_gamecube_room_runs_what_the_host_has_on() {
        use super::RoomMode::GameCube;
        let enter = super::ui::previews::enter_room;
        let dir = tempfile::tempdir().unwrap();
        let mut app = with_gc_mod(dir.path());
        app.settings.gc_mods = vec!["moon".into()];
        enter(&mut app, GameCube, 0, true);
        let picked = app.local_room_settings(GameCube);
        assert_eq!(picked.mods.len(), 1, "though it only changes how the game looks");
        let mut peer = app.lobby.as_ref().unwrap().peer.as_ref().unwrap().player.clone();
        assert_eq!(app.player_for(GameCube).mods, peer.mods);

        let run = |app: &super::App, peer: &super::PlayerInfo| {
            app.room_mods(peer).map(|(shared, looks)| (shared.len(), looks.len()))
        };
        app.lobby.as_mut().unwrap().room_settings = picked.clone();
        assert_eq!(run(&app, &peer), Ok((1, 0)));
        let key = peer.mods.replace(Vec::new()).unwrap().remove(0);
        assert!(run(&app, &peer).unwrap_err().contains("Partner doesn't have the mod"));
        peer.mods = Some(vec!["moon:ffff".into()]);
        assert!(run(&app, &peer).unwrap_err().contains("Partner has another build"));
        peer.mods = None;
        assert!(run(&app, &peer).unwrap_err().contains("needs a newer Podrace"));

        // So it is with a server that leaves the mods out when it sends the settings back.
        app.on_server(super::ServerMsg::RoomSettings {
            settings: super::RoomSettings { mods: Vec::new(), ..picked.clone() },
        });
        assert!(run(&app, &peer).unwrap_err().contains("newer room server"));

        // A server from before the room's settings can't tell the guest.
        app.lobby.as_mut().unwrap().room_settings_sync = false;
        assert!(run(&app, &peer).unwrap_err().contains("room server is too old for mods"));

        // The guest runs the host's mods, whatever their own page says.
        peer.mods = Some(vec![key]);
        enter(&mut app, GameCube, 1, true);
        app.settings.gc_mods = vec!["gone".into()];
        assert_eq!(run(&app, &peer), Ok((0, 0)));
        app.lobby.as_mut().unwrap().room_settings = picked;
        assert_eq!(run(&app, &peer), Ok((1, 0)));
        app.lobby.as_mut().unwrap().room_settings.mods[0].hash = "ffff".into();
        assert!(run(&app, &peer).unwrap_err().contains("You have another build"));
        app.gc_mods.found = Some(Ok(Vec::new()));
        assert!(run(&app, &peer).unwrap_err().contains("which you don't have"));
    }

    #[test]
    fn a_changed_sd_card_reads_the_list_again_only_on_its_page() {
        use super::{Event, Page};
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::ui::previews::app(dir.path(), true);
        app.page = Page::Replays;
        app.settings.play_pc = false;
        app.last_sd_signature = Some(1);
        let generation = app.replays_generation;
        let ctx = super::egui::Context::default();

        // The same card, an answer from before the list was read, and one after leaving the page.
        app.handle(Event::SdSignature(generation, 1));
        app.handle(Event::SdSignature(generation + 1, 2));
        app.settings.play_pc = true;
        app.handle(Event::SdSignature(generation, 2));
        assert!(app.replays.is_some() && !app.replays_loading);
        app.sd_checked_at = None;
        app.poll_sd_cards(&ctx);
        assert!(!app.sd_checking);

        // Just checked, then due.
        app.settings.play_pc = false;
        app.sd_checked_at = Some(std::time::Instant::now());
        app.poll_sd_cards(&ctx);
        assert!(!app.sd_checking);
        app.sd_checked_at = None;
        app.poll_sd_cards(&ctx);
        assert!(app.sd_checking);

        app.handle(Event::SdSignature(generation, 2));
        assert!(!app.sd_checking && app.replays.is_none() && app.replays_loading);
        app.handle(Event::ReplaysListed(generation + 1, super::ReplayList { signature: 2, ..Default::default() }));
        assert_eq!(app.last_sd_signature, Some(2));
    }

    #[test]
    fn saving_the_recorder_replaces_an_old_one_but_never_empties_itself() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("podrace.dol"), dir.path().join("card.dol"));
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&dst, b"an older one").unwrap();
        super::copy_to_card(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"new");
        assert!(super::copy_to_card(&src, &src).is_err());
        assert_eq!(std::fs::read(&src).unwrap(), b"new");
    }

    #[test]
    fn a_gamecube_run_does_not_start_when_the_players_mods_differ() {
        use super::{mod_files, App, ClientMsg, RoomMode::GameCube};
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let mut apps = dirs.each_ref().map(|dir| with_gc_mod(dir.path()));
        apps[0].settings.gc_mods = vec!["moon".into()];
        // Both seats learn what the room server passes on, then the server starts the run.
        let start = |apps: &mut [App; 2]| {
            let picked = {
                super::ui::previews::enter_room(&mut apps[0], GameCube, 0, true);
                apps[0].local_room_settings(GameCube)
            };
            let players = apps.each_ref().map(|app| app.player_for(GameCube));
            [0, 1].map(|seat| {
                let app = &mut apps[seat];
                let staged = mod_files::root(GameCube, &app.dirs.data).join("run-mods.txt");
                let _ = std::fs::remove_file(&staged);
                super::ui::previews::enter_room(app, GameCube, seat as u8, true);
                let (tx, sent) = std::sync::mpsc::channel();
                let lobby = app.lobby.as_mut().unwrap();
                lobby.room = super::net::Room { tx };
                lobby.room_settings = picked.clone();
                lobby.peer.as_mut().unwrap().player = players[1 - seat].clone();
                let ready = app.compatible(&players[1 - seat]);
                app.start_run(2, "run".into(), false, false);
                assert!(app.run.is_none(), "the test's emulator can't run");
                let refused = sent.try_iter().any(
                    |m| matches!(m, ClientMsg::Ended { reason } if reason == "incompatible game"),
                );
                assert_eq!(staged.exists(), !refused && !picked.mods.is_empty());
                assert_eq!(refused, ready.is_err());
                let why = app.error.take();
                refused.then(|| {
                    assert_eq!(ready.err(), why);
                    why.unwrap()
                })
            })
        };
        let add = |app: &mut App, id: &str, zip: &[u8]| {
            let folder = mod_files::root(GameCube, &app.dirs.data);
            let _ = std::fs::remove_file(folder.join("moon.zip"));
            std::fs::write(folder.join(format!("{id}.zip")), zip).unwrap();
            app.load_mods(GameCube);
            assert_eq!(app.mod_list(GameCube).len(), 1, "{:?}", app.gc_mods.broken);
        };
        assert_eq!(start(&mut apps), [None, None], "the same file");

        // The same id, version and text, with one other byte in its mod.gcm.
        let mut gcm = super::gc_mods::tests::gcm();
        gcm[0x44] ^= 1;
        add(&mut apps[1], "moon", &mod_files::tests::gc_mod_with("moon", false, &gcm));
        let [host, guest] = start(&mut apps).map(Option::unwrap);
        assert!(host.contains("has another build of the mod"), "{host}");
        assert!(guest.contains("You have another build of the mod"), "{guest}");

        // Another id.
        add(&mut apps[1], "sun", &mod_files::tests::gc_mod("sun", false));
        let [host, guest] = start(&mut apps).map(Option::unwrap);
        assert!(host.contains("doesn't have the mod"), "{host}");
        assert!(guest.contains("which you don't have"), "{guest}");

        // What only the guest has on doesn't run, so it isn't in the way.
        apps[0].settings.gc_mods.clear();
        apps[1].settings.gc_mods = vec!["sun".into()];
        assert_eq!(start(&mut apps), [None, None]);
    }

    #[test]
    fn both_players_run_a_mod_with_the_options_that_the_host_set() {
        use super::mod_options::Value;
        use super::RoomMode::GameCube;
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::ui::previews::app(dir.path(), true);
        super::ui::previews::add_options(&mut app, GameCube);
        app.settings.gc_mods = vec!["room-timer".into()];
        // One that an update took away stays saved, and nothing gets to see it.
        app.settings.gc_mod_options.get_mut("room-timer").unwrap().insert("gone".into(), Value::Number(3));
        super::ui::previews::enter_room(&mut app, GameCube, 0, true);
        let picked = app.local_room_settings(GameCube);
        let set = picked.mods[0].options.clone();
        assert_eq!(set, [("size".to_string(), Value::Number(120)), ("previous".into(), Value::Switch(false))].into());
        app.lobby.as_mut().unwrap().room_settings = picked.clone();
        let peer = app.lobby.as_ref().unwrap().peer.as_ref().unwrap().player.clone();
        assert_eq!(app.room_mods(&peer).unwrap().0[0].set, set);
        app.lobby.as_mut().unwrap().mod_options_supported = false;
        assert!(app.room_mods(&peer).unwrap_err().contains("too old to pass on a mod's options"));

        // A guest gets the host's, whatever their own are.
        super::ui::previews::enter_room(&mut app, GameCube, 1, true);
        app.settings.gc_mod_options.get_mut("room-timer").unwrap().insert("size".into(), Value::Number(60));
        app.lobby.as_mut().unwrap().room_settings = picked;
        assert_eq!(app.room_mods(&peer).unwrap().0[0].set, set);
        for (id, value) in [("size", Value::Number(121)), ("size", Value::Text("120".into())), ("other", Value::Switch(true))] {
            app.lobby.as_mut().unwrap().room_settings.mods[0].options = [(id.to_string(), value)].into();
            assert!(app.room_mods(&peer).unwrap_err().contains("something it doesn't have"));
        }
    }

    #[test]
    fn rooms_for_the_two_games_keep_their_mods_apart() {
        use super::RoomMode::{GameCube, Pc};
        let dir = tempfile::tempdir().unwrap();
        let mut app = with_gc_mod(dir.path());
        app.settings.gc_mods = vec!["moon".into()];
        app.settings.pc_mods = vec!["baby-menu".into()];
        for (game, id) in [(GameCube, "moon"), (Pc, "baby-menu"), (GameCube, "moon")] {
            super::ui::previews::enter_room(&mut app, game, 0, true);
            let settings = app.local_room_settings(game);
            assert_eq!(settings.mods.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), [id]);
            assert_eq!(settings.baby_menu, game == Pc);
            assert!(app.player_for(game).mods.unwrap()[0].starts_with(&format!("{id}:")));
            app.tell_mods();
            let told = app.lobby.as_ref().unwrap().told_mods.as_ref().unwrap();
            let told = super::mods::from_message(told).unwrap();
            assert!(told.have.unwrap()[0].starts_with(id));
        }
    }

    #[test]
    fn a_replay_needs_the_gamecube_mods_it_was_recorded_with() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = with_gc_mod(dir.path());
        let used = |app: &super::App, hash: Option<&str>| {
            let mut used = super::mods::Used::new(super::RoomMode::GameCube, &app.mod_list(super::RoomMode::GameCube)[0], &[0]);
            if let Some(hash) = hash {
                (used.id, used.hash) = ("gone".into(), hash.into());
            }
            used
        };
        let play = |app: &mut super::App, used| {
            let meta = super::replays::Meta { solo: true, mods: vec![used], ..Default::default() };
            let path = super::replays::create(dir.path(), &meta, None).unwrap();
            // Its frames: a chunk (3) of 8 bytes, from frame 0, with 60 of them.
            let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            std::io::Write::write_all(&mut file, &[3, 8, 0, 0, 0, 0, 0, 0, 0, 60, 0, 1, 0]).unwrap();
            assert_eq!(super::replays::load(&path).unwrap().meta.mods, meta.mods);
            app.play_gc_file(&path, "a run".into(), 0, true, None);
            app.error.take().unwrap()
        };
        let gone = used(&app, Some("ffff"));
        let why = play(&mut app, gone);
        assert!(why.contains("Café mod") && why.contains("ffff"), "{why}");
        // With the mod, it gets as far as the emulator.
        let here = used(&app, None);
        let why = play(&mut app, here);
        assert!(!why.contains("Café mod"), "{why}");
        let list = super::mod_files::root(super::RoomMode::GameCube, &app.dirs.data).join("run-mods.txt");
        assert!(std::fs::read_to_string(list).unwrap().starts_with("moon "));
    }

    #[test]
    fn what_is_new_on_a_card_is_copied_once() {
        let (dir, card) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut app = super::ui::previews::app(dir.path(), true);
        let folder = card.path().join("podrace/replays/2026-12");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("20261227_140058_000003.podrace");
        super::console_replays::tests::fixture(&file);
        let root = super::replays::root(&app.dirs.data);
        let list = |app: &mut super::App| {
            let replays = super::replays::list(&root);
            let mut found = super::console_replays::list(&[card.path().into()], &root, &replays);
            found.retain(|run| !run.copied);
            let count = found.len();
            app.replays_generation += 1;
            app.console_copy = None;
            let list = super::ReplayList { replays, only_on_cards: found, ..Default::default() };
            app.handle(super::Event::ReplaysListed(app.replays_generation, list));
            count
        };
        app.settings.copy_from_cards = false;
        assert_eq!(list(&mut app), 1);
        assert!(app.console_copy.is_none());

        app.settings.copy_from_cards = true;
        list(&mut app);
        app.console_copy.take().unwrap().join().unwrap();
        let copy = super::replays::list(&root).pop().unwrap();
        assert!(!copy.on_card);
        assert_eq!(list(&mut app), 0);
        // Deleting the copy leaves the one on the card, and doesn't bring it back.
        super::replays::delete(&copy.path).unwrap();
        app.copy_tried.clear();
        assert_eq!(list(&mut app), 1);
        assert!(app.console_copy.is_none());
        assert!(file.is_file());
        // But it can still be asked for.
        app.copy_recordings(app.only_on_cards.clone());
        app.console_copy.take().unwrap().join().unwrap();
        assert_eq!(super::replays::list(&root).len(), 1);
    }

    #[test]
    fn a_copy_that_fails_says_so_and_is_not_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::ui::previews::app(dir.path(), true);
        app.only_on_cards = super::ui::previews::console_runs();
        app.copy_new_from_cards();
        app.console_copy.take().unwrap().join().unwrap();
        let event = app.events_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        app.handle(event);
        assert!(app.error.take().is_some_and(|why| why.starts_with("Couldn't copy recording ")));
        app.copy_new_from_cards();
        assert!(app.console_copy.is_none());
    }

    #[test]
    fn an_imported_pc_replay_is_prepared_before_anyone_watches_it() {
        let (dir, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut app = super::ui::previews::app(dir.path(), true);
        let meta = super::pc_replays::PcMeta { game: podrace_proto::PC_JP_1_0.into(), ..Default::default() };
        let path = super::pc_replays::create(from.path(), &meta, &[], &Default::default()).unwrap();
        super::pc_replays::tests::append_frames_chunk(&path, 1, &[(0, 0); 601], &[]);
        assert!(!app.pc_preparer.has_room());
        app.import_any_replay(&path);
        assert!(app.error.is_none());
        assert!(app.pc_preparer.has_room());
    }

    #[test]
    fn pc_replays_are_listed_after_finalization_with_saves_from_game_exit() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::ui::previews::app(dir.path(), true);
        let path = super::pc_replays::create(
            &super::pc_replays::root(&app.dirs.data),
            &super::pc_replays::PcMeta::default(),
            &[],
            &Default::default(),
        )
        .unwrap();
        super::pc_replays::tests::append_frames_chunk(&path, 1, &[(0, 0); 601], &[]);
        let slot = super::pc_saves::run_dir(&app.dirs.data).join("lsw_0");
        std::fs::create_dir_all(&slot).unwrap();
        let save = slot.join("LSW.BIN");
        let exit_saves = [1u8; 532];
        std::fs::write(&save, exit_saves).unwrap();

        app.finish_pc_replay(path.clone(), true, false);
        std::fs::write(&save, [2u8; 532]).unwrap();
        app.load_pc_replays();
        assert!(!app.pc_replays_loading);
        let timeout = std::time::Duration::from_secs(2);
        let event = app.events_rx.recv_timeout(timeout).unwrap();
        assert!(matches!(event, super::Event::PcReplayFinalized(..)));
        app.handle(event);
        assert!(app.pc_replay_finalizers.is_empty());
        assert!(app.notice.as_deref().unwrap().contains("stops at"));

        app.load_pc_replays();
        let event = app.events_rx.recv_timeout(timeout).unwrap();
        app.handle(event);
        let list = app.pc_replays.as_ref().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].own && list[0].truncated);
        use sha2::{Digest, Sha256};
        let sum = format!("{:x}", Sha256::digest(exit_saves));
        let seen = serde_json::to_value(&list[0].seen).unwrap();
        assert_eq!(seen["end_saves"]["lsw_0/LSW.BIN"].as_str(), Some(sum.as_str()));
    }

    #[test]
    fn closing_podrace_finishes_pc_coop_saves_replay_and_playback_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::ui::previews::app(dir.path(), true);
        let install_dir = dir.path().join("install");
        std::fs::create_dir_all(&install_dir).unwrap();
        app.settings.pc_game = Some(install_dir.clone());
        app.pc_check = Some((
            install_dir.clone(),
            Ok(super::pc::Install {
                root: install_dir.clone(),
                exe: install_dir.join(super::pc::EXE_NAME),
            }),
        ));

        // Seed host co-op saves in run_dir as a running PC co-op session leaves them.
        let run_dir = super::pc_saves::run_dir(&app.dirs.data);
        let slot_bytes = vec![0x5a; 532];
        let code_bytes = vec![0x3c; 4];
        let opts_bytes = vec![0xa5; 512];
        std::fs::create_dir_all(run_dir.join("lsw_0")).unwrap();
        std::fs::write(run_dir.join("lsw_0/LSW.BIN"), &slot_bytes).unwrap();
        std::fs::write(run_dir.join("lsw_0/CODE.BIN"), &code_bytes).unwrap();
        std::fs::write(run_dir.join(super::pc_saves::OPTIONS), &opts_bytes).unwrap();
        super::pc_saves::mark_host(&run_dir).unwrap();

        // Create an in-progress PC replay file with recorded frames but no footer yet.
        let replay_root = super::pc_replays::root(&app.dirs.data);
        let meta = super::pc_replays::PcMeta {
            game: podrace_proto::PC_JP_1_0.into(),
            version: super::VERSION.into(),
            link_compat: Some(podrace_proto::LINK_COMPAT),
            started: 1_796_481_845,
            room: "ABCD".into(),
            seat: 0,
            me: "Alice".into(),
            partner: "Bob".into(),
            solo: false,
            exe_sha256: super::pc::JP_SHA256.into(),
            ..Default::default()
        };
        let replay_path = super::pc_replays::create(
            &replay_root,
            &meta,
            &[],
            &super::pc_saves::Saves::new(),
        )
        .unwrap();
        super::pc_replays::tests::append_frames_chunk(
            &replay_path,
            1,
            &[(0, 0); 60],
            &[(1, 0x1234)],
        );

        let fake_runner = || {
            #[cfg(unix)]
            {
                let mut cmd = std::process::Command::new("/bin/sh");
                cmd.args(["-c", "read -r _"]);
                cmd
            }
            #[cfg(windows)]
            {
                let mut cmd = std::process::Command::new("cmd");
                cmd.args(["/C", "set /p _="]);
                cmd
            }
        };

        super::ui::previews::enter_room(&mut app, super::RoomMode::Pc, 0, true);
        let game = super::pc::spawn_link(
            fake_runner(),
            &app.dirs.data.join("pc-run.log"),
            1,
            app.events_tx.clone(),
            app.wake.clone(),
        )
        .unwrap();
        let mut run = pc_run();
        run.game = Some(super::RunningGame::Pc(game));
        run.replay = Some(replay_path.clone());
        app.run = Some(run);

        // Mirror eframe::App::on_exit: request stop, then finish and clean up.
        app.run.as_mut().unwrap().stop("the other player closed Podrace");
        app.update_on_exit();

        assert!(app.run.as_ref().unwrap().replay.is_none());
        assert_eq!(
            std::fs::read(super::pc_saves::host_dir(&app.dirs.data).join("lsw_0/LSW.BIN"))
                .unwrap(),
            slot_bytes
        );
        assert_eq!(
            std::fs::read(install_dir.join(super::pc_saves::OPTIONS)).unwrap(),
            opts_bytes
        );
        assert!(super::pc_replays::recorded_here(&app.dirs.data, &replay_path));
        assert!(super::pc_replays::recordings(&app.dirs.data)[0].own);

        // Closing during PC replay playback waits for exit and cleans up playback_dir.
        app.run = None;
        let playback_dir = super::pc_saves::playback_dir(&app.dirs.data);
        std::fs::create_dir_all(&playback_dir).unwrap();
        std::fs::write(playback_dir.join("marker.tmp"), b"temp").unwrap();
        let replay_game = super::pc::spawn_replay(
            fake_runner(),
            &app.dirs.data.join("pc-replay.log"),
            app.events_tx.clone(),
            app.wake.clone(),
        )
        .unwrap();
        replay_game.stop("closed");
        app.pc_playback = Some(super::PcPlayback {
            game: Some(replay_game),
            path: replay_path,
            stopping: true,
            ..Default::default()
        });
        app.update_on_exit();
        assert!(!playback_dir.join("marker.tmp").exists());
    }
}
