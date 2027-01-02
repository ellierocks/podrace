//! The panel at the top of a room, and on Play after a run that went wrong: what is going on, and the
//! one thing to do next.

use super::*;
use crate::attempts::{Attempt, RunKey};
use crate::ending::{self, Ending, Kind};
use crate::Run;

/// What a button or link in the panel does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Do {
    CopyCode,
    CopyMessage(String),
    CheckForUpdate,
    RestartToUpdate,
    Open(Page),
    OpenSettings(SettingsTab),
    OpenUrl(String),
    Ready(bool),
    Start,
    Stop,
    CancelRestart,
    /// Done with the result, and ready for another run.
    Again,
    Dismiss,
    Report,
    ShowReplay,
    OpenLog,
}

#[derive(Debug)]
pub(super) struct Button {
    pub(super) text: String,
    pub(super) does: Do,
    primary: bool,
    enabled: bool,
}

#[derive(Debug)]
pub(super) struct Lead {
    color: Color32,
    pub(super) head: String,
    pub(super) detail: String,
    busy: bool,
    pub(super) buttons: Vec<Button>,
    pub(super) links: Vec<(&'static str, Do)>,
}

impl Lead {
    fn new(color: Color32, head: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { color, head: head.into(), detail: detail.into(), busy: false, buttons: Vec::new(), links: Vec::new() }
    }

    /// Waits for something that nobody has to do.
    fn busy(mut self) -> Self {
        self.busy = true;
        self
    }

    fn button(mut self, text: impl Into<String>, does: Do) -> Self {
        // The first is the one to press.
        let primary = self.buttons.is_empty();
        self.buttons.push(Button { text: text.into(), does, primary, enabled: true });
        self
    }

    fn quiet(mut self, text: impl Into<String>, does: Do) -> Self {
        self.buttons.push(Button { text: text.into(), does, primary: false, enabled: true });
        self
    }

    fn enabled(mut self, enabled: bool) -> Self {
        if let Some(button) = self.buttons.last_mut() {
            button.enabled = enabled;
        }
        self
    }

    fn link(mut self, text: &'static str, does: Do) -> Self {
        self.links.push((text, does));
        self
    }

    /// Draws it, and says what was clicked.
    pub(super) fn show(&self, ui: &mut egui::Ui) -> Option<Do> {
        let mut clicked = None;
        egui::Frame::new().fill(tint(self.color)).stroke(tint_edge(self.color)).corner_radius(ROUND_PANEL).inner_margin(PANEL_PAD).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.add(egui::Label::new(RichText::new(&self.head).font(display(28.0)).color(TEXT)).wrap());
            if !self.detail.is_empty() || self.busy {
                ui.horizontal_top(|ui| {
                    if self.busy {
                        ui.add(egui::Spinner::new().size(16.0).color(WEAK));
                    }
                    ui.add(egui::Label::new(RichText::new(&self.detail).color(SUBTEXT)).wrap());
                });
            }
            let mut press = |ui: &mut egui::Ui, button: &Button| {
                if wide_button(ui, &button.text, button.primary, button.enabled) {
                    clicked = Some(button.does.clone());
                }
            };
            match self.buttons.as_slice() {
                [] => {}
                [one] => press(ui, one),
                more => ui.columns(more.len(), |cols| more.iter().zip(cols).for_each(|(button, ui)| press(ui, button))),
            }
            if !self.links.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    ui.spacing_mut().interact_size.y = 24.0;
                    for (text, does) in &self.links {
                        if ui.link(*text).clicked() {
                            clicked = Some(does.clone());
                        }
                    }
                });
            }
        });
        clicked
    }
}

/// The attempt that the last run is told by: one that finished, or else the last. None for practice, which is told as
/// a whole.
fn told(attempts: &[Attempt]) -> Option<&Attempt> {
    if crate::attempts::practice(attempts) {
        return None;
    }
    let last = || attempts.iter().rfind(|a| !a.deleted);
    crate::attempts::furthest(attempts).filter(|a| !a.run.complete().is_empty()).or_else(last)
}

/// What a replay in the list says of the run that just ended.
struct Recorded {
    key: RunKey,
    /// The category, its time and whether that is only about right.
    complete: Option<(crate::runs::Category, u32, bool)>,
    /// That time without loads, if the replay has them.
    loadless: Option<u32>,
    best: Option<u32>,
    /// How long it was.
    time: String,
    level: Option<&'static str>,
    practice: bool,
}

enum Replay {
    None,
    Reading,
    Here(Recorded),
}

const GUIDE: &str = "https://github.com/ellierocks/podrace/blob/main/";

impl App {
    /// Reads the replays once the last run's is written, for its time.
    pub(super) fn read_ended_replay(&mut self) {
        let Some(ended) = &self.ended else { return };
        if ended.replay.is_none() || self.run.is_some() {
            return;
        }
        if ended.pc {
            self.load_pc_replays();
        } else {
            self.load_replays();
        }
    }

    fn ended_replay(&self, ended: &Ending) -> Replay {
        let Some(path) = &ended.replay else { return Replay::None };
        let complete = |run: Option<&crate::runs::Run>| {
            let run = run?;
            run.complete().first().map(|&(category, ms)| (category, ms, run.untimed))
        };
        // The best of the player's other runs of the same kind.
        let best = |times: &mut dyn Iterator<Item = u32>| times.min();
        if ended.pc {
            let Some(list) = &self.pc_replays else { return Replay::Reading };
            let Some(replay) = list.iter().find(|r| r.paths().contains(path)) else { return Replay::None };
            let attempt = told(&replay.attempts);
            let run = attempt.map(|a| &a.run);
            let done = complete(run);
            Replay::Here(Recorded {
                key: RunKey::of(&replay.path, &replay.rows(), attempt),
                complete: done,
                loadless: done.and_then(|(category, ..)| run?.loadless(category)),
                best: done.and_then(|(category, ..)| {
                    let same = list.iter().filter(|r| r.own && r.best_of() == replay.best_of());
                    let others = same.flat_map(|r| &r.attempts).filter(|a| attempt.is_none_or(|b| !std::ptr::eq(*a, b)));
                    best(&mut others.filter_map(|a| a.run.time(category)))
                }),
                time: RunCard::pc(replay, attempt, None).length(),
                level: RunCard::pc(replay, attempt, None).level,
                practice: crate::attempts::practice(&replay.attempts),
            })
        } else {
            let Some(list) = &self.replays else { return Replay::Reading };
            let Some(replay) = list.iter().find(|r| r.path == *path) else { return Replay::None };
            let attempt = told(&replay.attempts);
            let done = complete(attempt.map(|a| &a.run));
            Replay::Here(Recorded {
                key: RunKey::of(&replay.path, &replay.rows(), attempt),
                complete: done,
                loadless: None,
                best: done.and_then(|(category, ..)| {
                    let same = list.iter().filter(|r| r.best_of() == replay.best_of());
                    let others = same.flat_map(|r| &r.attempts).filter(|a| attempt.is_none_or(|b| !std::ptr::eq(*a, b)));
                    best(&mut others.filter_map(|a| a.run.time(category)))
                }),
                time: RunCard::gc(replay, attempt, None).length(),
                level: RunCard::gc(replay, attempt, None).level,
                practice: crate::attempts::practice(&replay.attempts),
            })
        }
    }

    /// How the last run ended.
    pub(super) fn result_lead(&self, ended: &Ending) -> Lead {
        let replay = self.ended_replay(ended);
        let in_room = self.lobby.is_some();
        let mut parts = Vec::new();
        let mut head = ended.what.clone();
        let mut color = match ended.kind {
            Kind::Closed => TEXT,
            Kind::Lost | Kind::NoLink => ACCENT,
            Kind::Failed => BAD,
        };
        let has_replay = matches!(replay, Replay::Here(_));
        match &replay {
            Replay::Here(Recorded { complete: Some((category, ms, about)), loadless, best, .. }) if !ended.bad() => {
                color = GOOD;
                let about = if *about { "about " } else { "" };
                head = format!("{} in {about}{}", category.name(), replays::format_ms(*ms));
                parts.extend(loadless.map(|ms| format!("{} loadless.", replays::format_ms(ms))));
                parts.push(ending::compared(category.name(), *ms, *best));
                parts.push("The replay is saved.".into());
            }
            Replay::Here(run) => {
                let time = &run.time;
                if ended.midway {
                    head.push_str(&format!(" at {time}"));
                }
                parts.push(ended.why.clone());
                if ended.midway {
                    parts.push("Your replay is saved up to there.".into());
                } else {
                    parts.push(match run.level {
                        _ if run.practice => format!("That was {time} of practice. The replay is saved."),
                        Some(level) => format!("You reached {level} in {time}. The replay is saved."),
                        None => format!("It took {time}. The replay is saved."),
                    });
                }
            }
            Replay::Reading => {
                parts.push(ended.why.clone());
                parts.push("Saving the replay…".into());
            }
            Replay::None => parts.push(ended.why.clone()),
        }
        if ended.kind == Kind::Failed {
            parts.push("A report helps us fix this, and nothing is sent by itself.".into());
        }
        if let Some(peer) = self.lobby.as_ref().and_then(|l| l.peer.as_ref()).filter(|p| p.ready) {
            parts.push(format!("{} is ready for another.", peer.player.name));
        }
        parts.retain(|part| !part.is_empty());
        let detail = parts.join(" ");
        let lead = Lead::new(color, head, detail);
        let again = |lead: Lead, text| if in_room { lead.link(text, Do::Again) } else { lead };
        let show = |lead: Lead| if has_replay { lead.link("Show replay", Do::ShowReplay) } else { lead };
        let lead = match ended.kind {
            Kind::Closed => {
                let lead = if in_room { lead.button("Play again", Do::Again) } else { lead };
                if has_replay { lead.quiet("Show replay", Do::ShowReplay) } else { lead }
            }
            Kind::Failed => {
                let lead = again(lead.button("Save a report…", Do::Report), "Play again");
                show(lead).link("Open the log", Do::OpenLog)
            }
            Kind::NoLink => {
                let page = if ended.pc {
                    "docs/PC-GUIDE.md#if-you-cant-connect"
                } else {
                    "docs/CO-OP.md#when-the-direct-link-wont-connect"
                };
                let help = Do::OpenUrl(format!("{GUIDE}{page}"));
                let lead = if in_room {
                    lead.button("Try again", Do::Again).link("What to try", help)
                } else {
                    lead.button("What to try", help)
                };
                lead.link("Save a report…", Do::Report)
            }
            Kind::Lost => {
                let lead = if in_room { lead.button("Play again", Do::Again) } else { lead };
                show(lead).link("Save a report…", Do::Report)
            }
        };
        if in_room { lead } else { lead.link("Dismiss", Do::Dismiss) }
    }

    /// Says on Play that the last run went wrong. One that ended well needs no more than its replay.
    pub(super) fn bad_ending(&mut self, ui: &mut egui::Ui) {
        self.read_ended_replay();
        let pc = self.settings.play_pc;
        let Some(ended) = self.ended.as_ref().filter(|e| e.bad() && e.pc == pc) else { return };
        if let Some(does) = self.result_lead(ended).show(ui) {
            self.act(ui.ctx(), does);
        }
    }

    /// What keeps this room's players from getting ready, and what to do about it.
    fn room_problem(&self, dolphin_open: bool) -> Option<Lead> {
        let lobby = self.lobby.as_ref()?;
        if let Some(peer) = &lobby.peer {
            let (mine, theirs) = (self.player_for(lobby.mode), &peer.player);
            if theirs.is_pc() == mine.is_pc() && !theirs.same_co_op(&mine) {
                return Some(self.version_problem(&mine.version, &theirs.version, &theirs.name));
            }
            if let Err(why) = crate::compatible_players(&mine, theirs) {
                return Some(Lead::new(ACCENT, "You can't play together yet", why));
            }
            if let Err(why) = self.room_mods(theirs) {
                return Some(Lead::new(ACCENT, "Check the mods", why).button("Open Mods", Do::Open(Page::Mods)));
            }
        }
        dolphin_open.then(|| {
            Lead::new(ACCENT, "Close Podrace Dolphin", "It's open, and your run uses the same emulator data.")
        })
    }

    /// The two run different co-op versions: who has to update, and how.
    fn version_problem(&self, mine: &str, theirs: &str, name: &str) -> Lead {
        let versions = format!("They have {theirs} and you have {mine}, which can't play together.");
        let (Some(my), Some(their)) = (update::parse_version(mine), update::parse_version(theirs)) else {
            return Lead::new(ACCENT, "You need the same Podrace", format!("{versions} Both of you restart Podrace to update."));
        };
        let code = self.lobby.as_ref().and_then(|l| l.code.as_deref()).unwrap_or_default();
        if their < my {
            // A beta only reaches those who asked for them.
            let beta = if self.settings.beta_updates {
                " If it finds nothing, turn on Beta releases in Settings."
            } else {
                ""
            };
            let message = format!(
                "Restart Podrace to update it: you have {theirs} and I have {mine}, which can't play together.{beta} Then join {code} again."
            );
            return Lead::new(
                ACCENT,
                format!("{name} needs a newer Podrace"),
                format!("{versions} Ask them to restart Podrace to update, then join again."),
            )
            .button("Copy a message for them", Do::CopyMessage(message));
        }
        let lead = |detail: &str| Lead::new(ACCENT, "You need a newer Podrace", format!("{versions} {detail}"));
        match &self.update {
            Some(update::Status::Ready(_)) => {
                lead("Yours is downloaded. Join the room again after it.").button("Restart to update", Do::RestartToUpdate)
            }
            Some(update::Status::Manual(release)) => {
                lead("Get it from the releases page.").button("Get it", Do::OpenUrl(release.page.clone()))
            }
            Some(update::Status::Checking) => lead("Looking for it…").busy(),
            Some(update::Status::Downloading(_)) => lead("Downloading it…").busy(),
            Some(update::Status::UpToDate) if !self.settings.beta_updates => lead(
                "Theirs is a beta. Turn on Beta releases in Settings, or ask them to turn theirs off and wait for the next release.",
            )
            .button("Open Settings", Do::OpenSettings(SettingsTab::Podrace)),
            _ => lead("Then join the room again.").button("Check for updates", Do::CheckForUpdate),
        }
    }

    fn running_lead(&self, run: &Run) -> Lead {
        let lobby = self.lobby.as_ref();
        let name = lobby.and_then(|l| l.peer.as_ref()).map_or("your partner", |p| p.player.name.as_str());
        let path = |path: &str| if path.is_empty() { String::new() } else { describe_path(path) };
        let lead = match run.status.as_str() {
            "ended" if run.detail.is_empty() => Lead::new(TEXT, "Run over", "Closing the game…").busy(),
            "ended" => Lead::new(TEXT, "Run over", ending::sentence(&run.detail)).busy(),
            _ if run.desync.is_some() => {
                let why = crate::desync_notice(run.desync.as_deref().unwrap_or_default());
                Lead::new(BAD, "Start the run again", why)
            }
            "starting" => Lead::new(TEXT, "Starting the game…", "").busy(),
            "preparing" => {
                Lead::new(TEXT, "Preparing shaders…", format!("{}. This is only slow the first time.", run.detail)).busy()
            }
            "connecting" | "linking" if run.playing => Lead::new(
                BAD,
                "Lost the link, reconnecting…",
                "Both games wait. The run goes on by itself if the link comes back.",
            ),
            "connecting" if !run.detail.is_empty() => {
                Lead::new(ACCENT, format!("Connecting to {name}…"), run.detail.clone()).busy()
            }
            "connecting" => Lead::new(TEXT, format!("Connecting to {name}…"), "").busy(),
            "linking" => Lead::new(TEXT, format!("Finding a path to {name}…"), "").busy(),
            "linked" => {
                Lead::new(TEXT, "Connected", format!("{} Waiting for {name}'s game…", path(&run.detail))).busy()
            }
            "playing" if run.path.is_empty() => Lead::new(GOOD, "Playing", run.detail.clone()),
            "playing" => Lead::new(GOOD, "Playing", path(&run.path)),
            other => Lead::new(TEXT, other, "").busy(),
        };
        lead.quiet(if run.stopping { "Stopping…" } else { "Stop the game" }, Do::Stop).enabled(!run.stopping)
    }

    /// What the room is at, and what to do next.
    pub(super) fn room_lead(&self, dolphin_open: bool) -> Lead {
        if let Some(run) = &self.run {
            return self.running_lead(run);
        }
        let Some(lobby) = &self.lobby else { return Lead::new(TEXT, "", "") };
        if lobby.offline {
            return Lead::new(TEXT, "Getting back into the room…", "The room server is out of reach. Your seat is held for two minutes.").busy();
        }
        if let (Some(ended), false) = (&self.ended, lobby.ready) {
            return self.result_lead(ended);
        }
        if lobby.code.is_none() {
            return Lead::new(TEXT, "Connecting…", "Reaching the room server…").busy();
        }
        if let Some(problem) = self.room_problem(dolphin_open) {
            return problem;
        }
        let Some(peer) = &lobby.peer else {
            let detail = if self.hosted.is_some() {
                "They need your address as their room server, in Settings. Then they type the code on their Play page."
            } else {
                "They type it on their Play page and press Join. This page changes when they're here."
            };
            return Lead::new(TEXT, "Send your partner the code", detail).button("Copy the code", Do::CopyCode);
        };
        let name = &peer.player.name;
        let host = lobby.seat == 0;
        if lobby.restart && lobby.ready {
            return Lead::new(TEXT, "Restarting the run…", format!("It starts again once {name} is ready too."))
                .busy()
                .link("Don't restart", Do::CancelRestart);
        }
        if lobby.starting {
            return Lead::new(GOOD, "Starting the run…", "").busy();
        }
        // The guest's choice has to reach the room first.
        let settled = lobby.mode == RoomMode::Pc || !host || lobby.fast_loads == lobby.room_settings.fast_loads;
        match (lobby.ready, peer.ready) {
            (false, theirs) => {
                let detail = match (theirs, host) {
                    (true, _) => format!("{name} is ready and waiting for you."),
                    (false, true) => format!("You start the run once {name} is ready too."),
                    (false, false) => format!("{name} starts the run once you're both ready."),
                };
                Lead::new(TEXT, "Are you ready?", detail).button("I'm ready", Do::Ready(true)).enabled(settled)
            }
            (true, false) => Lead::new(TEXT, format!("Waiting for {name}"), format!("You're ready, and they aren't yet."))
                .link("I'm not ready", Do::Ready(false)),
            (true, true) if host => {
                Lead::new(GOOD, "You're both ready", format!("This starts the game on both computers."))
                    .button("Start the run", Do::Start)
                    .enabled(settled)
                    .link("I'm not ready", Do::Ready(false))
            }
            (true, true) => Lead::new(GOOD, "You're both ready", format!("Waiting for {name} to start the run."))
                .link("I'm not ready", Do::Ready(false)),
        }
    }

    pub(super) fn act(&mut self, ctx: &egui::Context, does: Do) {
        match does {
            Do::CopyCode => {
                if let Some(code) = self.lobby.as_ref().and_then(|l| l.code.clone()) {
                    self.notice = Some(format!("Copied {code}."));
                    ctx.copy_text(code);
                }
            }
            Do::CopyMessage(text) => {
                ctx.copy_text(text);
                self.notice = Some("Copied. Paste it where you talk to your partner.".into());
            }
            Do::CheckForUpdate if self.can_check_for_update() => self.check_for_update(ctx, &[]),
            Do::CheckForUpdate => {}
            Do::RestartToUpdate => self.restart_to_update(ctx),
            Do::Open(page) => self.page = page,
            Do::OpenSettings(tab) => self.open_settings(tab),
            Do::OpenUrl(url) => open_url(&url),
            Do::Ready(ready) => {
                if let Some(lobby) = &mut self.lobby {
                    lobby.ready = ready;
                    let swapped = lobby.mode == RoomMode::GameCube && lobby.swapped;
                    lobby.room.send(ClientMsg::Ready { ready, swapped });
                }
            }
            Do::Start => self.start_room_run(),
            Do::CancelRestart => self.cancel_restart("You aren't restarting the run.".into()),
            Do::Stop => {
                if let Some(run) = &mut self.run {
                    run.stop("stopped");
                }
            }
            Do::Again => {
                self.ended = None;
                // Ready at once, unless something has to be seen to first.
                let dolphin_open = !self.settings.play_pc && self.dolphin_open(ctx);
                if self.room_lead(dolphin_open).buttons.iter().any(|b| b.enabled && b.does == Do::Ready(true)) {
                    self.act(ctx, Do::Ready(true));
                }
            }
            Do::Dismiss => self.ended = None,
            Do::Report => self.export_logs(),
            Do::ShowReplay => {
                self.page = Page::Replays;
                let Some(ended) = &self.ended else { return };
                let key = match self.ended_replay(ended) {
                    Replay::Here(recorded) => Some(recorded.key),
                    _ => ended.replay.clone().map(RunKey::from),
                };
                if let Some(key) = key {
                    self.show_replay(key);
                }
            }
            Do::OpenLog => {
                if let Some(ended) = &self.ended {
                    open_path(&ended.log);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::previews::{app, end_run, enter_room, finish_any_percent, running};

    fn does(lead: &Lead) -> Vec<Do> {
        lead.buttons.iter().map(|b| b.does.clone()).chain(lead.links.iter().map(|(_, does)| does.clone())).collect()
    }

    #[test]
    fn the_last_run_is_told_by_an_attempt_that_is_still_there() {
        let mut attempts: Vec<_> = (1..=3).map(|number| Attempt { number, ..Attempt::default() }).collect();
        assert_eq!(told(&attempts).unwrap().number, 3);
        attempts[2].deleted = true;
        assert_eq!(told(&attempts).unwrap().number, 2);
        attempts.iter_mut().for_each(|a| a.deleted = true);
        assert_eq!(told(&attempts), None);
    }

    #[test]
    fn a_room_always_says_the_next_step() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path(), true);
        for mode in [RoomMode::GameCube, RoomMode::Pc] {
            enter_room(&mut app, mode, 0, false);
            assert_eq!(does(&app.room_lead(false)), [Do::CopyCode]);
            app.lobby.as_mut().unwrap().code = None;
            assert_eq!(app.room_lead(false).detail, "Reaching the room server…");

            for seat in [0, 1] {
                enter_room(&mut app, mode, seat, true);
                assert_eq!(does(&app.room_lead(false)), [Do::Ready(true)]);
                assert_eq!(app.room_lead(true).head, "Close Podrace Dolphin");
                let lobby = app.lobby.as_mut().unwrap();
                lobby.ready = true;
                let both = app.room_lead(false);
                assert_eq!(both.head, "You're both ready");
                assert_eq!(does(&both).contains(&Do::Start), seat == 0);
                app.lobby.as_mut().unwrap().peer.as_mut().unwrap().ready = false;
                assert_eq!(app.room_lead(false).head, "Waiting for Partner");
            }
        }
    }

    #[test]
    fn an_old_version_says_who_has_to_update() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path(), true);
        enter_room(&mut app, RoomMode::Pc, 0, true);
        let mut lead = |theirs: &str, update| {
            let them = &mut app.lobby.as_mut().unwrap().peer.as_mut().unwrap().player;
            (them.version, them.link) = (theirs.into(), 1);
            app.update = update;
            app.room_lead(false)
        };
        let old = lead("0.0.1", None);
        assert_eq!(old.head, "Partner needs a newer Podrace");
        assert!(matches!(&does(&old)[..], [Do::CopyMessage(text)] if text.contains("0.0.1") && text.contains("KDRT")));
        let new = lead("99.0.0", None);
        assert_eq!((new.head.as_str(), does(&new)), ("You need a newer Podrace", vec![Do::CheckForUpdate]));
        // Nothing newer for this player, so theirs is a beta.
        assert_eq!(does(&lead("99.0.0", Some(update::Status::UpToDate))), [Do::OpenSettings(SettingsTab::Podrace)]);
        assert!(does(&lead("99.0.0", Some(update::Status::Checking))).is_empty());
    }

    #[test]
    fn the_result_says_how_it_went_and_playing_again_gets_ready() {
        let dir = tempfile::tempdir().unwrap();
        for mode in [RoomMode::GameCube, RoomMode::Pc] {
            let mut app = app(dir.path(), true);
            app.settings.play_pc = mode == RoomMode::Pc;
            enter_room(&mut app, mode, 0, true);
            finish_any_percent(&mut app);
            let finished = if mode == RoomMode::Pc { 0 } else { 1 };
            end_run(&mut app, mode, finished, 0, "stopped");
            let done = app.room_lead(false);
            assert!(done.head.contains(" in ") && done.detail.contains("first"), "{done:?}");
            assert_eq!(does(&done), [Do::Again, Do::ShowReplay]);

            // Without a replay there's nothing to show, and until the list is read it says so.
            end_run(&mut app, mode, 99, 0, "stopped");
            assert_eq!(does(&app.room_lead(false)), [Do::Again]);
            end_run(&mut app, mode, 2, 0, "Partner stopped the run");
            assert!(app.room_lead(false).detail.starts_with("Partner stopped the run."));
            (app.replays, app.pc_replays) = (None, None);
            assert!(app.room_lead(false).detail.contains("Saving the replay…"));

            app.act(&egui::Context::default(), Do::Again);
            assert!(app.ended.is_none() && app.lobby.as_ref().unwrap().ready);
            assert_eq!(app.room_lead(false).head, "You're both ready");
        }
    }

    #[test]
    fn a_failure_offers_a_report_first_in_a_room_and_on_play() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path(), true);
        enter_room(&mut app, RoomMode::Pc, 0, true);
        end_run(&mut app, RoomMode::Pc, 0, pc::CRASH_CODE, "");
        let lead = app.room_lead(false);
        assert_eq!(lead.head, "The game crashed at 41:00");
        assert_eq!(does(&lead), [Do::Report, Do::Again, Do::ShowReplay, Do::OpenLog]);
        app.lobby = None;
        let lead = app.result_lead(app.ended.as_ref().unwrap());
        assert_eq!(does(&lead), [Do::Report, Do::ShowReplay, Do::OpenLog, Do::Dismiss]);
    }

    #[test]
    fn a_running_game_can_always_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path(), true);
        enter_room(&mut app, RoomMode::Pc, 0, true);
        for (status, playing, head) in [
            ("starting", false, "Starting the game…"),
            ("connecting", false, "Connecting to Partner…"),
            ("connecting", true, "Lost the link, reconnecting…"),
            ("linking", false, "Finding a path to Partner…"),
            ("playing", true, "Playing"),
        ] {
            app.run = Some(Run { status: status.into(), playing, ..running(RoomMode::Pc) });
            let lead = app.room_lead(false);
            assert_eq!((lead.head.as_str(), does(&lead)), (head, vec![Do::Stop]));
        }
        app.run.as_mut().unwrap().desync = Some("frame 3000".into());
        assert!(app.room_lead(false).detail.contains("Ctrl+Shift+R"));
    }
}
