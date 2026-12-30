//! How a run ended, for the player: what happened, and whether anything went wrong.

use crate::{game, pc, RoomMode, Run, NEVER_LINKED};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Somebody ended it.
    Closed,
    /// The other player's side of it went away.
    Lost,
    /// The two games never reached each other.
    NoLink,
    /// The game crashed, didn't start or can't be trusted any more.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ending {
    pub kind: Kind,
    /// A few words, for a heading.
    pub what: String,
    /// One or more sentences on why, or nothing if there is no more to say.
    pub why: String,
    /// It ended while it was played, so when it did is worth showing.
    pub midway: bool,
    pub replay: Option<PathBuf>,
    pub log: PathBuf,
    pub pc: bool,
}

struct Told {
    kind: Kind,
    what: String,
    why: String,
    midway: bool,
}

fn told(kind: Kind, what: impl Into<String>, why: impl Into<String>) -> Told {
    Told { kind, what: what.into(), why: why.into(), midway: false }
}

/// What a PC game's crash is called in the chat and to the other player.
pub const CRASHED: &str = "the game crashed";

/// The reason that a game gave, for the chat. The PC runner's own words name a log file, which the
/// panel above the chat already offers to open.
pub fn for_chat(reason: &str) -> &str {
    if reason.starts_with("PC game failed") { CRASHED } else { reason }
}

/// "the game was closed" as "The game was closed."
pub fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut chars = text.chars();
    let Some(first) = chars.next() else { return String::new() };
    let end = if text.ends_with(['.', '!', '?']) { "" } else { "." };
    format!("{}{}{end}", first.to_uppercase(), chars.as_str())
}

/// From the reason that a game gives (`Launcher/pc/link.c` and the emulator's `lk` lines).
fn from_reason(reason: &str) -> Told {
    if let Some(why) = reason.strip_prefix(game::MODS_FAILED) {
        return told(Kind::Failed, "The game didn't start", sentence(why));
    }
    if let Some(why) = reason.strip_prefix(NEVER_LINKED) {
        return told(Kind::NoLink, "Couldn't connect", sentence(why));
    }
    if reason.starts_with("PC game failed") {
        return Told { midway: true, ..told(Kind::Failed, "The game crashed", "") };
    }
    if reason.starts_with("Desync at frame") {
        let why = format!("{} A Gecko code or a mod you added can cause it.", sentence(reason));
        return told(Kind::Failed, "The games stopped matching", why);
    }
    if let Some((name, theirs)) = reason.split_once("'s game ended: ") {
        return match theirs {
            "the game was closed" | "Game closed" | "closed" => {
                told(Kind::Closed, "Run over", format!("{name} closed the game."))
            }
            // Up to 0.9.25 a PC player's Podrace sent its own words, which name a log on that PC.
            _ if theirs.starts_with("PC game failed") || matches!(theirs, CRASHED | "the emulator crashed") => {
                told(Kind::Lost, format!("{name}'s game crashed"), "")
            }
            "couldn't connect" => told(Kind::NoLink, "Couldn't connect", format!("{name}'s game gave up first.")),
            _ => told(Kind::Lost, format!("{name}'s game ended"), sentence(theirs)),
        };
    }
    match reason {
        "stopped" => told(Kind::Closed, "Run over", "You stopped the run."),
        "Game closed" => told(Kind::Closed, "Run over", "The game was closed."),
        "the other player stopped answering" => told(
            Kind::Lost,
            "Lost your partner",
            "Their game stopped answering. It closed, or their connection was down for too long.",
        ),
        "the other player's game didn't start" => told(
            Kind::NoLink,
            "Your partner's game didn't start",
            "Check that you can both start a solo run, then try again.",
        ),
        _ => told(Kind::Closed, "Run over", sentence(reason)),
    }
}

/// From the exit code of a game that didn't say why it ended.
fn from_code(code: Option<i32>, pc: bool) -> Told {
    if pc && code == Some(pc::START_FAILED) {
        let check = if pc::WINE { "Check the game folder and Wine." } else { "Check the game folder." };
        return told(Kind::Failed, "The game couldn't start", check);
    }
    let told = match code {
        Some(0) => return told(Kind::Closed, "Run over", "The game was closed."),
        Some(code) if !(pc && code == pc::CRASH_CODE) => {
            told(Kind::Failed, "The game stopped by itself", format!("It gave the code {code}."))
        }
        _ => told(Kind::Failed, "The game crashed", ""),
    };
    Told { midway: true, ..told }
}

impl Ending {
    fn new(told: Told, replay: Option<PathBuf>, log: PathBuf, pc: bool) -> Self {
        let Told { kind, what, why, midway } = told;
        Self { kind, what, why, midway, replay, log, pc }
    }

    /// A room's run, once its game has closed with this code.
    pub fn of_room(run: &Run, code: Option<i32>, log: PathBuf) -> Self {
        let pc = run.mode == RoomMode::Pc;
        let ended = run.status == "ended";
        let said = from_reason(&run.detail);
        let told = if run.stopping {
            from_reason(if ended { &run.detail } else { run.stop_reason.as_deref().unwrap_or("stopped") })
        } else if pc && code == Some(pc::CRASH_CODE) {
            from_code(code, pc)
        } else if !ended {
            from_code(code, pc)
        } else if pc && code == Some(pc::START_FAILED) && said.kind == Kind::Closed {
            told(Kind::Failed, "The game couldn't start", sentence(&run.detail))
        } else {
            said
        };
        Self::new(told, run.replay.clone(), log, pc)
    }

    /// A solo run. `said` is the reason that the game gave, if it did.
    pub fn of_solo(code: Option<i32>, said: Option<&str>, stopping: bool, replay: Option<PathBuf>, log: PathBuf, pc: bool) -> Self {
        let told = match said {
            _ if stopping => from_reason("stopped"),
            _ if code == Some(0) => from_code(code, pc),
            Some(why) if why.starts_with(game::MODS_FAILED) => from_reason(why),
            Some(why)
                if pc && code != Some(pc::CRASH_CODE) && why != "Game closed" && !why.starts_with("PC game failed") =>
            {
                told(Kind::Failed, "The game couldn't start", sentence(why))
            }
            _ => from_code(code, pc),
        };
        Self::new(told, replay, log, pc)
    }

    /// Something went wrong, so Play says so too.
    pub fn bad(&self) -> bool {
        self.kind != Kind::Closed
    }
}

/// How a finished run's time compares to the best of the others, both in milliseconds.
pub fn compared(category: &str, ms: u32, best: Option<u32>) -> String {
    let by = |ms| crate::replays::format_ms(ms);
    match best {
        None => format!("It's your first finished {category} here."),
        Some(best) if ms < best => format!("That's {} faster than your best.", by(best - ms)),
        Some(best) if ms > best => format!("That's {} slower than your best.", by(ms - best)),
        Some(_) => "That's the same as your best.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solo(code: Option<i32>, said: Option<&str>, pc: bool) -> Ending {
        Ending::of_solo(code, said, false, None, "/run.log".into(), pc)
    }

    #[test]
    fn a_game_that_was_closed_is_no_failure_and_a_crash_is() {
        for pc in [false, true] {
            assert!(!solo(Some(0), None, pc).bad());
            let crash = solo(if pc { Some(pc::CRASH_CODE) } else { None }, None, pc);
            assert_eq!((crash.kind, crash.what.as_str(), crash.midway), (Kind::Failed, "The game crashed", true));
            assert!(!Ending::of_solo(Some(9), None, true, None, "/run.log".into(), pc).bad());
        }
        assert_eq!(solo(Some(pc::START_FAILED), None, true).what, "The game couldn't start");
        let moon = solo(Some(1), Some("the mod Moon doesn't fit"), true);
        assert_eq!((moon.kind, moon.why.as_str()), (Kind::Failed, "The mod Moon doesn't fit."));
        let moon = solo(Some(1), Some(&format!("{}Moon is damaged", game::MODS_FAILED)), false);
        assert_eq!((moon.kind, moon.why.as_str()), (Kind::Failed, "Moon is damaged."));
    }

    #[test]
    fn a_rooms_run_says_who_ended_it_and_what_went_wrong() {
        let mut run = crate::tests::pc_run();
        run.status = "ended".into();
        for (detail, kind, why) in [
            ("stopped", Kind::Closed, "You stopped the run."),
            ("Partner stopped the run", Kind::Closed, "Partner stopped the run."),
            ("Partner's game ended: Game closed", Kind::Closed, "Partner closed the game."),
            ("Partner's game ended: the emulator crashed", Kind::Lost, ""),
            ("Partner's game ended: the game crashed", Kind::Lost, ""),
            ("Partner's game ended: PC game failed. See pc-run.log", Kind::Lost, ""),
            ("Partner's game ended: the emulator stopped (code 3)", Kind::Lost, "The emulator stopped (code 3)."),
            ("couldn't connect. Your partner's game didn't start.", Kind::NoLink, "Your partner's game didn't start."),
            ("PC game failed. See pc-run.log", Kind::Failed, ""),
        ] {
            run.detail = detail.into();
            let ending = Ending::of_room(&run, Some(0), "/run.log".into());
            assert_eq!((ending.kind, ending.why.as_str()), (kind, why), "{detail}");
        }
        run.detail = "Partner's game ended: PC game failed. See pc-run.log".into();
        assert_eq!(Ending::of_room(&run, Some(0), "/l".into()).what, "Partner's game crashed");
        run.detail = "Game closed".into();
        assert_eq!(Ending::of_room(&run, Some(pc::CRASH_CODE), "/l".into()).what, "The game crashed");
        run.status = "playing".into();
        assert!(Ending::of_room(&run, Some(3), "/l".into()).bad());
        run.stopping = true;
        run.stop_reason = Some("Partner stopped the run".into());
        assert_eq!(Ending::of_room(&run, Some(3), "/l".into()).why, "Partner stopped the run.");
    }

    #[test]
    fn a_time_is_compared_with_the_best_of_the_others() {
        assert!(compared("Any%", 100_000, None).contains("first"));
        assert!(compared("Any%", 100_000, Some(101_000)).contains("faster"));
        assert!(compared("Any%", 102_000, Some(101_000)).contains("slower"));
    }
}
