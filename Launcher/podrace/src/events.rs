//! What the games, the network and the threads tell the window. `App::handle` (app/events.rs) takes each one.

use crate::*;

/// The GameCube replays, and what SD cards have of them.
#[derive(Default)]
pub struct ReplayList {
    /// Those on this computer, and those that are only on a card.
    pub(crate) replays: Vec<replays::Replay>,
    pub(crate) cards: Vec<sd_cards::Card>,
    pub(crate) only_on_cards: Vec<console_replays::Run>,
    /// How many recordings on the cards couldn't be read.
    pub(crate) unreadable: usize,
    pub(crate) combined: Vec<combined_runs::CombinedRun>,
    pub(crate) suggestions: Vec<combined_runs::SuggestedChain>,
    /// The cards' signature from just before they were read.
    pub(crate) signature: u64,
}

/// What came of copying console recordings: the new files (and whether each is worth preparing),
/// and why the others weren't copied.
#[derive(Default)]
pub struct Copied {
    pub(crate) paths: Vec<(std::path::PathBuf, bool)>,
    pub(crate) error: Option<String>,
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
    /// A Wine that Podrace keeps for the PC game.
    OwnWine(pc::own_wine::Kind, pc::own_wine::Status),
    News(Result<serde_json::Value, String>),
    KeptNews(serde_json::Value),
    /// Tagged with the list's generation.
    ReplaysListed(u64, ReplayList),
    /// The SD cards' signature now, tagged with the replay list's generation when it was asked for.
    SdSignature(u64, u64),
    ConsoleCopied(Copied),
    /// A recorder was put on a card, or why not.
    RecorderInstalled(Result<(), String>),
    /// The game of a recording that an earlier Podrace began has closed.
    PcReplayLeft(std::path::PathBuf),
    PcReplayFinalized(
        std::path::PathBuf,
        bool,
        std::io::Result<Option<pc_replays::Finalized>>,
    ),
    /// Older unpacked PC recordings found in Replays/PC, and segment hashes of existing combined runs.
    OldPcReplaysScanned(Vec<std::path::PathBuf>, std::collections::HashSet<String>),
    /// One older PC recording finished its background packing step.
    OldPcReplayPacked(std::path::PathBuf, pc_replays::OldPackOutcome),
    /// `.index.json` and `.index-chains.json` caught up with packed recordings.
    OldPcReplaysRestamped,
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
    PcPrepareExited(u64),
    /// What someone may open next (pc_watch::worth_preparing_ahead).
    PcPrepareAhead(Vec<pc_watch::Job>),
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
    VideoReady(u64, Result<(video::Encoder, usize, std::path::PathBuf, Option<pc_watch::Video>), String>),
    /// The PC game that plays this recording of a run for the video with this number started, or why not.
    PcVideoStarted(u64, usize, Result<pc::ReplayGame, String>),
    PcVideoStatus(u64, usize, String, String),
    PcVideoExited(u64, usize, Option<i32>),
    /// The emulator that filmed this recording of a combined run, for the video with this number, has closed.
    GcVideoGone(u64, usize),
}

/// The run generation a room run's game event belongs to, if it is one.
pub(crate) fn link_generation(event: &Event) -> Option<u64> {
    match event {
        Event::GameSignal(generation, _)
        | Event::GameStatus(game::Kind::Link(generation), ..)
        | Event::GameReplay(game::Kind::Link(generation), _)
        | Event::GameExited(game::Kind::Link(generation), _) => Some(*generation),
        _ => None,
    }
}

/// Whether a game's status says that its last shader is ready ("599/599").
pub(crate) fn shaders_done(status: &str, detail: &str) -> bool {
    status == "preparing" && detail.split_once('/').is_some_and(|(done, total)| done == total)
}
