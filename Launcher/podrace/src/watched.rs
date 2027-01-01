//! A replay being watched, and how that ended.

use crate::*;

/// A replay playing in the emulator.
pub(crate) struct Playback {
    pub(crate) game: Game,
    pub(crate) plan: game::ReplayPlan,
    pub(crate) stopping: bool,
    /// What's playing ("Negotiations, 5 Dec 2026").
    pub(crate) title: String,
    pub(crate) watched: Watched,
}

/// What the emulator reported about a replay it plays.
#[derive(Default)]
pub(crate) struct Watched {
    pub(crate) status: String,
    pub(crate) detail: String,
    /// It played from start to end just as it was recorded.
    pub(crate) verified: bool,
    /// How it ended, once it was watched to the end, whatever was looked at after that.
    pub(crate) end: Option<String>,
    /// Where and how it stopped matching the recording.
    pub(crate) mismatch: Option<String>,
}

impl Watched {
    pub(crate) fn note(&mut self, status: String, detail: String) {
        self.verified |= matches!(status.as_str(), "finished" | "ended") && whole(&detail);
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
    pub(crate) fn reason(&self, code: Option<i32>) -> String {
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

/// It matched from its first frame to the end of the recording, or of the attempt that starts it.
pub(crate) fn whole(reason: &str) -> bool {
    matches!(reason, "end of the replay" | "end of the clip")
}

/// The emulator's reasons for closing a replay that mean nothing went wrong. A viewing with jumps
/// adds why it proves nothing.
pub(crate) fn ended_well(reason: &str) -> bool {
    matches!(reason, "closed" | "stopped")
        || reason.starts_with("end of the replay")
        || reason.starts_with("end of the clip")
}

pub(crate) fn verified_replay(title: &str) -> String {
    format!("Verified: {title} played from start to end just as it was recorded.")
}

/// PC recordings playing in the PC game.
#[derive(Default)]
pub(crate) struct PcPlayback {
    /// None while Wine prefix setup and process launch finish off the UI thread.
    pub(crate) game: Option<pc::ReplayGame>,
    /// The first file of the run, or its archive.
    pub(crate) path: std::path::PathBuf,
    pub(crate) title: String,
    /// None until it has been read.
    pub(crate) run: Option<Box<pc_watch::Run>>,
    /// The game may load the states saved in the files.
    pub(crate) trusted: bool,
    pub(crate) stopping: bool,
    pub(crate) status: String,
    pub(crate) detail: String,
    /// Where the game first ran differently from the recording and couldn't be put right.
    pub(crate) mismatch: Option<String>,
    /// The places where playback put the game back to the recording.
    pub(crate) corrections: Vec<String>,
}

/// How playing a PC replay back ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PlaybackResult {
    /// The whole recording played exactly as recorded, and the run itself never desynced.
    Verified,
    /// It played to the end, but the file doesn't prove the run by itself.
    Unclear(String),
    /// It played differently, or the game stopped.
    Failed(String),
    /// The game was closed before the end.
    Closed,
}

pub(crate) fn playback_result(playback: &PcPlayback, code: Option<i32>) -> PlaybackResult {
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

pub(crate) fn pc_failure(code: Option<i32>, log: &std::path::Path) -> String {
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

/// "Put right at frame 2822" as the time in the replay it names.
pub(crate) fn correction_time(place: &str) -> String {
    place
        .rsplit(' ')
        .next()
        .and_then(|frame| frame.parse().ok())
        .map_or_else(|| place.to_string(), replays::duration)
}

/// A `.podrace-run` of GameCube replays, which play one after the other.
pub(crate) struct CombinedPlayback {
    pub(crate) run_path: std::path::PathBuf,
    pub(crate) title: String,
    pub(crate) _temp: tempfile::TempDir,
    pub(crate) segment_paths: Vec<std::path::PathBuf>,
    pub(crate) current: usize,
    pub(crate) single_segment: bool,
    pub(crate) all_verified: bool,
    pub(crate) continuity_mismatch: bool,
}
