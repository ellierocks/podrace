//! Letting people watch the runs played here live, and watching someone else's.

use super::*;
use crate::live_net::{Phase, Viewed};
use podrace_proto::live;

/// How far behind people can be kept, in seconds.
const DELAYS: [(u32, &str); 5] = [
    (0, "No delay"),
    (30, "30 seconds behind"),
    (60, "1 minute behind"),
    (120, "2 minutes behind"),
    (300, "5 minutes behind"),
];

fn delay_name(delay: u32) -> &'static str {
    DELAYS.iter().find(|(seconds, _)| *seconds == delay).map_or("Delayed", |(_, name)| name)
}

fn text(ui: &mut egui::Ui, text: impl Into<String>, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
}

impl App {
    /// Under the cards to play, for someone who isn't in a room.
    pub(super) fn live_cards(&mut self, ui: &mut egui::Ui, named: bool) {
        play::even_cards(ui, egui::Id::unique("live cards"), [
            &mut |app: &mut Self, ui: &mut egui::Ui| {
                play::card_title(ui, "Watch a run live", &[]);
                app.watch_controls(ui, named);
            },
            &mut |app: &mut Self, ui: &mut egui::Ui| {
                play::card_title(ui, "Let people watch", &[]);
                app.sharing_controls(ui, named);
            },
        ], self);
    }

    /// The same two in a column of their own, where the page is wide enough.
    pub(super) fn live_column(&mut self, ui: &mut egui::Ui, named: bool) {
        for (title, controls) in [
            ("Watch a run live", Self::watch_controls as fn(&mut Self, &mut egui::Ui, bool)),
            ("Let people watch", Self::sharing_controls),
        ] {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                play::card_title(ui, title, &[]);
                controls(self, ui, named);
            });
        }
    }

    fn watch_controls(&mut self, ui: &mut egui::Ui, named: bool) {
        let can = named && !self.busy();
        text(ui, "Enter the player's watch code. Your game plays their run as they play it.", WEAK);
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 44.0), Layout::right_to_left(Align::Center), |ui| {
            let watch = ui.add_enabled(can, big_button("Watch", false).min_size(Vec2::new(80.0, 44.0)));
            // As wide as the button leaves it, whatever that takes.
            let width = ui.available_width();
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.watch_code)
                    .hint_text("Code")
                    .char_limit(9)
                    .font(display(22.0))
                    .align(Align2::CENTER_CENTER)
                    .margin(Margin::symmetric(8, 8))
                    .desired_width(width),
            );
            if edit.changed() {
                self.watch_code.make_ascii_uppercase();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if can && (watch.clicked() || enter) {
                match live::normalize_code(&self.watch_code).filter(|code| code.len() == live::CODE_LEN) {
                    Some(code) => self.watch(code),
                    None if normalize_code(&self.watch_code).is_some() => {
                        self.error = Some("That's a room's code, for a partner. A watch code has five letters.".into());
                    }
                    None => self.error = Some("A watch code has five letters.".into()),
                }
            }
        });
        small(ui, "Join before the run starts. You need the same version of Podrace.");
    }

    /// In a room, for its host, and beside the way to watch.
    pub(super) fn sharing_controls(&mut self, ui: &mut egui::Ui, named: bool) {
        let Some(sharing) = &self.sharing else {
            text(ui, "Give people a code to watch your runs live in their own game.", WEAK);
            let width = ui.available_width();
            egui::ComboBox::from_id_salt("watch delay").selected_text(delay_name(self.watch_delay)).width(width).show_ui(ui, |ui| {
                for (seconds, name) in DELAYS {
                    ui.selectable_value(&mut self.watch_delay, seconds, name);
                }
            });
            let running = self.run.is_some() || self.pc_game.is_some() || self.pc_starting;
            if wide_button(ui, "Get a watch code", false, named && !running) {
                self.start_sharing(self.watch_delay);
            }
            small(ui, "They see your name and your inputs, never your IP address.");
            return;
        };
        let state = sharing.share.state();
        let (running, delay) = (sharing.running, sharing.delay);
        let mut stop = false;
        let mut remove = None;
        if let Some(why) = &state.error {
            text(ui, why, BAD);
            stop = wide_button(ui, "Close", false, true);
        } else if state.code.is_empty() {
            text(ui, "Getting a code…", WEAK);
            stop = ui.link("Cancel").clicked();
        } else {
            ui.horizontal(|ui| {
                // The narrowest window's card has just enough room for this with both buttons.
                let (size, gap) = if ui.available_width() < 270.0 { (28.0, 3.0) } else { (40.0, 5.0) };
                game_text(ui, &state.code, size, gap, ACCENT);
                if ui.button("Copy").on_hover_text("Copy the watch code. It isn't the room's code.").clicked() {
                    ui.ctx().copy_text(state.code.clone());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| stop = ui.link("Stop").clicked());
            });
            let ready = state.watchers.iter().filter(|w| w.ready).count();
            let line = match (state.watchers.len(), running) {
                (0, false) => "Nobody has joined yet.".to_string(),
                (0, true) => "Nobody is watching this run.".to_string(),
                (1, true) => "1 person is watching.".to_string(),
                (n, true) => format!("{n} people are watching."),
                (n, false) => format!("{ready} of {n} ready. A run starts without those who aren't."),
            };
            text(ui, line, WEAK);
            egui::ScrollArea::vertical().id_salt("watchers").max_height(120.0).show(ui, |ui| {
                for watcher in &state.watchers {
                    ui.horizontal(|ui| {
                        dot(ui, if !watcher.here { BAD } else if watcher.ready { GOOD } else { WEAK });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.link("Remove").clicked() {
                                remove = Some(watcher.id);
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let away = if watcher.here { "" } else { " (reconnecting)" };
                                ui.add(egui::Label::new(format!("{}{away}", watcher.name)).truncate());
                            });
                        });
                    });
                }
            });
            if !state.open {
                small(ui, "Reconnecting to the room server. Your game isn't affected.");
            } else if delay > 0 {
                small(ui, &format!("They're {} you.", delay_name(delay)));
            }
        }
        if let Some(id) = remove {
            sharing.share.remove(id);
        }
        if stop {
            self.stop_sharing();
        }
    }

    /// In place of Play, while watching.
    pub(super) fn watching_page(&mut self, ui: &mut egui::Ui) {
        let Some(watching) = &self.watching else { return };
        let (state, code) = (watching.view.state(), watching.view.code.clone());
        let (playing, closed, mismatch) = (watching.playing(), watching.closed, watching.mismatch.clone());
        let blocker = state.about.clone().filter(|_| state.phase == Phase::Waiting).and_then(|about| self.watch_blocker(&about));
        let pc = state.about.as_ref().is_some_and(|about| crate::live_watch::mode_of(about) == RoomMode::Pc);
        let (mut leave, mut ready, mut open) = (false, None, false);
        egui::ScrollArea::vertical().id_salt("watching").auto_shrink([false, false]).show(ui, |ui| {
            page_body(ui, |ui| {
                band(ui, 58.0, |ui| {
                    game_text(ui, &code, 58.0, 6.0, ACCENT);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| leave = ui.button("Leave").clicked());
                });
                self.banners(ui);
                let (color, head, detail) = watching_text(&state, playing, closed, blocker.as_deref());
                card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.add(egui::Label::new(RichText::new(head).font(display(28.0)).color(TEXT)).wrap());
                    text(ui, detail, color);
                    if state.error.is_some() {
                        leave |= wide_button(ui, "Back", true, true);
                    } else if state.phase == Phase::Waiting {
                        let label = if state.ready { "Not ready" } else { "I'm ready" };
                        if wide_button(ui, label, !state.ready, blocker.is_none() || state.ready) {
                            ready = Some(!state.ready);
                        }
                    } else if closed {
                        open = wide_button(ui, "Open the game again", true, true);
                    }
                    if let Some(at) = &mismatch {
                        text(ui, format!("Your game stopped matching theirs ({at}). What you see can be wrong until {}.", if pc { "they reset" } else { "their next run" }), BAD);
                    }
                    if let Some(about) = state.about.as_ref().filter(|about| about.delay > 0) {
                        let are = if state.phase == Phase::Started { "You're" } else { "You'll be" };
                        small(ui, &format!("{are} {} them.", delay_name(about.delay)));
                    }
                });
            });
        });
        let Some(watching) = &mut self.watching else { return };
        if let Some(ready) = ready {
            watching.view.ready(ready);
        }
        watching.closed &= !open;
        if leave {
            self.stop_watching();
        }
    }
}

/// What the page says is going on.
fn watching_text(state: &Viewed, playing: bool, closed: bool, blocker: Option<&str>) -> (Color32, String, String) {
    let players = match state.about.as_ref().map(|about| &about.players[..]) {
        Some([one]) => one.clone(),
        Some([one, two, ..]) => format!("{one} and {two}"),
        _ => "The player".into(),
    };
    let say = |head: &str, detail: &str| (WEAK, head.to_string(), detail.to_string());
    if let Some(why) = &state.error {
        return (BAD, "You can't watch this run".into(), why.clone());
    }
    if let Some(why) = blocker {
        return (BAD, format!("{players} will play soon"), why.into());
    }
    match state.phase {
        Phase::Joining if state.about.is_some() => say("Waiting for the next run", "You join it as soon as there is one to get ready for."),
        Phase::Joining => say("Joining…", ""),
        Phase::Waiting if state.ready => say("Waiting for the run to start", "The game opens by itself once it does."),
        Phase::Waiting => say(&format!("{players} will play soon"), "Get ready before the run starts. After that it's too late to join."),
        _ if closed => say("You closed the game", "It starts this part of the run again and catches up unseen, which can take a while."),
        Phase::Started if !state.online => say(&format!("Watching {players}"), "Reconnecting to the room server. You get what you missed."),
        Phase::Started if !state.player => say(&format!("Watching {players}"), "Their connection to the room server dropped. The run goes on once it's back."),
        _ if playing && state.about.as_ref().is_some_and(|a| a.game != podrace_proto::PC_JP_1_0) => {
            say(&format!("Watching {players}"), "Their resets and new games play in the same window.")
        }
        _ if playing => say(&format!("Watching {players}"), "When they reset, the game closes and opens again by itself."),
        _ => say(&format!("Watching {players}"), "Waiting for their game."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use podrace_proto::live::About;

    #[test]
    fn a_watcher_is_told_what_to_wait_for() {
        let mut state = Viewed { online: true, player: true, ..Default::default() };
        let head = |state: &Viewed, playing, closed, blocker| watching_text(state, playing, closed, blocker).1;
        assert_eq!(head(&state, false, false, None), "Joining…");
        state.about = Some(About { players: vec!["Ada".into(), "Bo".into()], ..Default::default() });
        assert_eq!(head(&state, false, false, None), "Waiting for the next run");
        state.phase = Phase::Waiting;
        assert_eq!(watching_text(&state, false, false, Some("No game.")).2, "No game.");
        assert_eq!(head(&state, false, false, None), "Ada and Bo will play soon");
        state.ready = true;
        assert_eq!(head(&state, false, false, None), "Waiting for the run to start");
        state.phase = Phase::Started;
        assert_eq!(head(&state, true, false, None), "Watching Ada and Bo");
        assert_eq!(head(&state, false, true, None), "You closed the game");
        state.error = Some("It's too late to join.".into());
        assert_eq!(watching_text(&state, false, false, None).2, "It's too late to join.");
    }
}
