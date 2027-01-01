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
        let note = self.sharing_note();
        play::even_cards(ui, egui::Id::unique("live cards"), [
            (
                &mut |app: &mut Self, ui: &mut egui::Ui| {
                    heading(ui, "Watch a run live");
                    app.watch_controls(ui, named);
                },
                "Join before the run starts. You need the same version of Podrace.",
            ),
            (&mut |app: &mut Self, ui: &mut egui::Ui| app.sharing_controls(ui, named), &note),
        ], self);
    }

    fn watch_controls(&mut self, ui: &mut egui::Ui, named: bool) {
        let can = named && !self.busy();
        text(ui, "Your game plays their run as they play it.", WEAK);
        if code_row(ui, &mut self.watch_code, "Watch code", "Watch", can) {
            match live::normalize_code(&self.watch_code).filter(|code| code.len() == live::CODE_LEN) {
                Some(code) => self.watch(code),
                None if normalize_code(&self.watch_code).is_some() => {
                    self.error = Some("That's a room's code, for a partner. A watch code has five letters.".into());
                }
                None => self.error = Some("A watch code has five letters.".into()),
            }
        }
    }

    /// The fine print under `sharing_controls`.
    pub(super) fn sharing_note(&self) -> String {
        let Some(sharing) = &self.sharing else {
            return "They see your name and your inputs, never your IP address.".into();
        };
        let state = sharing.share.state();
        if state.error.is_some() || state.code.is_empty() {
            String::new()
        } else if !state.open {
            "Reconnecting to the room server. Your game isn't affected.".into()
        } else if sharing.delay > 0 {
            format!("They're {} you.", delay_name(sharing.delay))
        } else {
            String::new()
        }
    }

    /// On Play, and in a room for its host.
    pub(super) fn sharing_controls(&mut self, ui: &mut egui::Ui, named: bool) {
        heading(ui, "Let people watch");
        let Some(sharing) = &self.sharing else {
            text(ui, "Their game plays your runs as you play them.", WEAK);
            let running = self.run.is_some() || self.pc_game.is_some() || self.pc_starting;
            if self.delay_and_code(ui, named && !running) {
                self.start_sharing(self.watch_delay);
            }
            return;
        };
        let state = sharing.share.state();
        let running = sharing.running;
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
            // Without a least height it gets squeezed near the bottom of the window.
            let list = egui::ScrollArea::vertical().id_salt("watchers").max_height(120.0).min_scrolled_height(120.0);
            list.show(ui, |ui| {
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
        }
        if let Some(id) = remove {
            sharing.share.remove(id);
        }
        if stop {
            self.stop_sharing();
        }
    }

    /// How far behind people are kept, and the button for a code: side by side where there's room.
    fn delay_and_code(&mut self, ui: &mut egui::Ui, enabled: bool) -> bool {
        const GET: &str = "Get a code";
        const SIZE: Vec2 = Vec2::new(118.0, 44.0);
        let delay = |ui: &mut egui::Ui, width: f32, picked: &mut u32| {
            drop_down("watch delay").selected_text(delay_name(*picked)).width(width).show_ui(ui, |ui| {
                for (seconds, name) in DELAYS {
                    ui.selectable_value(picked, seconds, name);
                }
            });
        };
        let width = ui.available_width();
        if width < 280.0 {
            delay(ui, width, &mut self.watch_delay);
            return wide_button(ui, GET, false, enabled);
        }
        // Before the row, whose height it is. The list beside the button is as tall.
        let height = std::mem::replace(&mut ui.spacing_mut().interact_size.y, SIZE.y);
        let clicked = ui.horizontal(|ui| {
            delay(ui, width - SIZE.x - ui.spacing().item_spacing.x, &mut self.watch_delay);
            ui.add_enabled(enabled, big_button(GET, false).min_size(SIZE)).clicked()
        });
        ui.spacing_mut().interact_size.y = height;
        clicked.inner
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
