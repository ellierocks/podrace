//! Podrace: finds your co-op partner, then starts both games together over a rollback link; or
//! starts the game for one player on their own (a solo run).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adapter;
mod app;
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
        ending::for_chat(detail)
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
                    // A solo game says nothing after its last shader, so that one ends the wait.
                    (solo.status, solo.detail) =
                        if shaders_done(&status, &detail) { ("starting".into(), String::new()) } else { (status, detail) };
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
                        format!("Run over: {}.", ending::for_chat(&detail))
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
}

/// Whether a game's status says that its last shader is ready ("599/599").
fn shaders_done(status: &str, detail: &str) -> bool {
    status == "preparing" && detail.split_once('/').is_some_and(|(done, total)| done == total)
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
    fn the_last_shader_ends_the_wait() {
        assert!(super::shaders_done("preparing", "599/599"));
        assert!(!super::shaders_done("preparing", "437/599"));
        assert!(!super::shaders_done("connecting", ""));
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
