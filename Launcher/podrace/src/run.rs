//! A run in progress, in a room or alone, and what is said about how it goes.

use crate::*;

pub(crate) enum RunningGame {
    Emulator(Game),
    Pc(pc::LinkedGame),
}

impl RunningGame {
    pub(crate) fn signal(&self, data: &serde_json::Value) {
        match self {
            Self::Emulator(game) => game.signal(data),
            Self::Pc(game) => game.signal(data),
        }
    }

    pub(crate) fn stop(&self, reason: &str) {
        match self {
            Self::Emulator(game) => game.stop(reason),
            Self::Pc(game) => game.stop(reason),
        }
    }

    pub(crate) fn log(&self) -> &std::path::Path {
        match self {
            Self::Emulator(game) => &game.log,
            Self::Pc(game) => &game.log,
        }
    }
}

pub(crate) struct Run {
    pub(crate) generation: u64,
    pub(crate) mode: RoomMode,
    /// None while a linked PC game is still starting off the UI thread (Wine prefix setup).
    pub(crate) game: Option<RunningGame>,
    pub(crate) swapped: bool,
    pub(crate) status: String,
    pub(crate) detail: String,
    /// Podrace asked the game to stop.
    pub(crate) stopping: bool,
    /// Pending stop reason if stop was requested before `game` finished spawning.
    pub(crate) stop_reason: Option<String>,
    /// Both games have exchanged inputs.
    pub(crate) playing: bool,
    /// The two games stopped matching during this run; play carries on in lockstep.
    pub(crate) desync: Option<String>,
    /// Where the two games stopped matching and Podrace repaired it ("frame 1200").
    pub(crate) repairs: Vec<String>,
    /// The other player's game ended first.
    pub(crate) peer_ended: bool,
    /// And nobody ended it: it crashed or lost the link. A reset here at the same moment still counts.
    pub(crate) peer_failed: bool,
    /// How the link reaches the other player ("direct host/host 23 ms").
    pub(crate) path: String,
    /// The replay file the run is saved in.
    pub(crate) replay: Option<std::path::PathBuf>,
}

impl Run {
    pub(crate) fn stop(&mut self, reason: &str) {
        self.stopping = true;
        self.stop_reason = Some(reason.to_string());
        if let Some(game) = &self.game {
            game.stop(reason);
        }
    }

    /// How this game ended. The PC runner says only "Game closed" when Podrace stops it.
    pub(crate) fn ended_detail(&self, detail: String) -> String {
        match &self.stop_reason {
            Some(why) if self.mode == RoomMode::Pc && detail == "Game closed" => why.clone(),
            _ => detail,
        }
    }

    /// Why this game hadn't linked when the other player's gave up first.
    pub(crate) fn never_linked(&self) -> Option<String> {
        let why = self.detail.strip_prefix(NO_LINK_YET)?;
        (self.status == "connecting" && !self.playing).then(|| format!("{NEVER_LINKED}{why}"))
    }

    /// Applies a `lk` status update to this run. Returns true the first time a run desyncs.
    pub(crate) fn on_status(&mut self, status: String, detail: String) -> bool {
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

/// A solo run: the game for one player, with no room or link.
pub(crate) struct Solo {
    pub(crate) game: Game,
    pub(crate) status: String,
    pub(crate) detail: String,
    /// Podrace closed the game (the Stop button).
    pub(crate) stopping: bool,
    /// The replay file this run is recorded in.
    pub(crate) replay: Option<std::path::PathBuf>,
}

/// How the PC game's details begin while the games haven't linked, and when they never did. What
/// follows is why, from that player's side (`Launcher/pc/connect.h`).
pub(crate) const NO_LINK_YET: &str = "No link yet. ";

pub(crate) const NEVER_LINKED: &str = "couldn't connect. ";

/// What the other player hears about how this game ended. Why it couldn't connect speaks of "your
/// partner", so it stays here: their own game gives them their side of it.
pub(crate) fn reason_for_partner(detail: &str) -> &str {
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
pub(crate) fn repair_notice(repairs: &[String]) -> String {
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

pub(crate) fn desync_notice(detail: &str) -> String {
    let detail = detail.trim().trim_end_matches('.');
    if detail.is_empty() {
        "The games no longer match. Press Ctrl+Shift+R to restart together.".to_string()
    } else {
        format!("The games no longer match ({detail}). Press Ctrl+Shift+R to restart together.")
    }
}

/// The link's path ("direct host/srflx 23 ms", "relay ...") in words.
pub(crate) fn describe_path(path: &str) -> String {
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
