//! The options that affect a run, whether launched solo or from a room.

use super::*;

impl App {
    pub(super) fn run_options(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        let room = self.lobby.as_ref();
        let synced = if pc {
            room.is_some_and(|l| {
                l.room_settings_sync && l.peer.as_ref().is_none_or(|p| p.player.room_settings)
            })
        } else {
            self.uses_synced_room_settings()
        };
        let guest = synced && room.is_some_and(|l| l.seat != 0);
        let shared = room.filter(|_| guest).map(|l| &l.room_settings);
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.spacing_mut().interact_size.y = 24.0;
        if room.is_some() {
            let note = if !synced {
                if pc {
                    "Mods need a newer version of Podrace."
                } else {
                    "Match these settings with your partner."
                }
            } else if guest {
                "The host picks these for both players."
            } else {
                "You pick these for both players."
            };
            ui.horizontal_wrapped(|ui| {
                heading(ui, "Run options");
                ui.label(RichText::new(note).color(WEAK));
            });
        }

        let on = self.mods_on();
        // Play has half a page for them, so what each does is under the pointer.
        let notes = room.is_some();
        let option = if notes { option } else { short_option };
        let picked = if notes { picked_row } else { short_picked };
        if pc {
            if room.is_none() {
                option(
                    ui,
                    "Save a replay",
                    &mut self.settings.pc_record_solo,
                    None,
                    "Background loads finish at once, and Skip intro is off.",
                    "Saves each solo run on the Replays page. Loads that the game runs in the background finish at once, so the replay plays back reliably.",
                );
                option(
                    ui,
                    "Skip intro",
                    &mut self.settings.pc_skip_intro,
                    self.settings.pc_record_solo.then_some(false),
                    if self.settings.pc_record_solo {
                        "Off while recording, as a run's time has it."
                    } else {
                        "Skip the opening movies."
                    },
                    "Skips the Nvidia intro and the title screen movie. Leaves chapter cutscenes, loading and timing alone.",
                );
            }
            if picked(ui, &on, true) {
                self.page = Page::Mods;
            }
            return;
        }

        let s = &mut self.settings;
        option(
            ui,
            "Player names",
            &mut s.nametags,
            shared.map(|r| r.nametags),
            "Show each player's name over their character.",
            "The game draws each name in that player's color. Replays keep the choice made for the run.",
        );
        let fast_supported = room.is_none_or(|l| synced && l.fast_loads_supported);
        let host_fast = shared.map(|r| r.fast_loads);
        let host_spectator = shared.map(|r| r.spectator);
        let host_dual = shared.map(|r| r.dual_core);
        let host_pause = shared.map(|r| r.pause_rollback_on_dropout);
        if fast_supported {
            let fast = self
                .lobby
                .as_mut()
                .map_or(&mut self.solo_fast_loads, |l| &mut l.fast_loads);
            option(ui, "Fast loads", fast, host_fast,
                "Run loading screens at full speed.",
                "Turns off Emulate Disc Speed and the wait after each file loads. For NoCuts runs that allow unlocked load times.");
        }
        let mut watching = false;
        if let Some(lobby) = self.lobby.as_mut().filter(|_| synced) {
            option(ui, "Spectator mode", &mut lobby.spectator, host_spectator,
                "Host plays both ports. Guest watches.",
                "Port 2 uses the controller in adapter port 2, or your port 2 bindings. The guest watches a few frames behind, without rollback.");
            watching = host_spectator.unwrap_or(lobby.spectator);
        }
        if picked(ui, &on, !guest) {
            self.page = Page::Mods;
        }
        egui::CollapsingHeader::new("Advanced")
            .id_salt(("run_options", self.lobby.is_some()))
            .show(ui, |ui| {
                option(ui, "Dual core", &mut s.dual_core, host_dual,
                    "Run graphics on a separate thread. Experimental.",
                    "Can reduce latency during deep rollback. Windows frame pacing is still being tested.");
                if self.lobby.is_some() {
                    ui.add_enabled_ui(!watching, |ui| {
                        let note = if watching {
                            "Spectator mode has no rollback."
                        } else {
                            "Pause after a player drops out for 3 seconds."
                        };
                        option(ui, "Pause rollback on drop-out", &mut s.pause_rollback_on_dropout, host_pause,
                            note, "The dropped-out player watches live. Pressing Start to rejoin adds about one round trip of latency. The game can hitch on strats that automatically drop a player out for over 3 seconds and back in.");
                    });
                }
            });
    }
}

const COLUMN: f32 = 206.0;

/// The names of what's on, and a link to the page where they are picked. True when it was clicked.
fn picked_row(ui: &mut egui::Ui, names: &[String], manage: bool) -> bool {
    ui.horizontal(|ui| {
        ui.scope(|ui| {
            ui.set_width(COLUMN);
            ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
            ui.label("Mods");
        });
        let summary = if names.is_empty() { "None on".into() } else { names.join(", ") };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clicked = manage && ui.link("Manage").clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&summary).color(WEAK)).truncate())
                    .on_hover_text(summary);
            });
            clicked
        })
        .inner
    })
    .inner
}

fn short_picked(ui: &mut egui::Ui, names: &[String], _: bool) -> bool {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clicked = ui.link(if names.is_empty() { "Add mods" } else { "Change" }).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let summary = if names.is_empty() { "No mods".into() } else { names.join(", ") };
                ui.add(egui::Label::new(RichText::new(&summary).color(WEAK)).truncate()).on_hover_text(summary);
            });
            clicked
        })
        .inner
    })
    .inner
}

fn short_option(ui: &mut egui::Ui, label: &str, local: &mut bool, fixed: Option<bool>, note: &str, tip: &str) {
    let mut value = fixed.unwrap_or(*local);
    ui.scope(|ui| {
        ui.visuals_mut().disabled_alpha = 0.7;
        let check = ui.add_enabled(fixed.is_none(), egui::Checkbox::new(&mut value, label));
        if check.changed() {
            *local = value;
        }
        let tip = format!("{note}\n{tip}");
        check.on_hover_text(&tip).on_disabled_hover_text(tip);
    });
}

/// A host value is read-only and must never overwrite the guest's own preferences.
fn option(
    ui: &mut egui::Ui,
    label: &str,
    local: &mut bool,
    host: Option<bool>,
    note: &str,
    tip: &str,
) {
    ui.horizontal(|ui| {
        let mut value = host.unwrap_or(*local);
        ui.visuals_mut().disabled_alpha = 0.7;
        let check = ui
            .add_enabled_ui(host.is_none(), |ui| {
                ui.set_width(COLUMN);
                ui.checkbox(&mut value, label)
            })
            .inner;
        if check.changed() && host.is_none() {
            *local = value;
        }
        check.on_hover_text(tip).on_disabled_hover_text(tip);
        ui.add(egui::Label::new(RichText::new(note).color(WEAK)).wrap())
            .on_hover_text(tip)
            .on_disabled_hover_text(tip);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{previews, tests::shape_texts};

    fn render(app: &mut App, width: f32, advanced: bool) -> Vec<(String, Rect)> {
        let ctx = egui::Context::default();
        style(&ctx);
        ctx.memory_mut(|m| m.set_everything_is_visible(advanced));
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 1100.0))),
            ..Default::default()
        };
        let mut texts = vec![];
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
            out.textures_delta.clear();
            texts = shape_texts(&out.shapes);
        }
        for (text, rect) in &texts {
            assert!(rect.right() <= width + 1.0, "overflow: {text} {rect:?}");
            assert_ne!(text, "Save replays");
        }
        texts
    }

    fn rect(texts: &[(String, Rect)], label: &str) -> Rect {
        texts
            .iter()
            .find(|(s, _)| s == label)
            .unwrap_or_else(|| panic!("missing {label}"))
            .1
    }

    #[test]
    fn only_hosts_can_change_synchronized_options() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        for seat in [1, 0] {
            previews::enter_room(&mut app, RoomMode::GameCube, seat, true);
            let ctx = egui::Context::default();
            style(&ctx);
            let mut frame = |events| {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        app.run_options(ui);
                    },
                );
                out.textures_delta.clear();
                shape_texts(&out.shapes)
            };
            let pos = rect(&frame(vec![]), "Player names").center();
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            // On by default, so only the host's click turns it off.
            assert_eq!(app.settings.nametags, seat == 1);
            assert!(app.lobby.as_ref().unwrap().room_settings.nametags);
            if seat == 0 {
                app.sync_host_room_settings();
                assert!(!app.lobby.as_ref().unwrap().room_settings.nametags);
            }
        }
    }

    #[test]
    fn a_new_player_is_set_up_first_and_then_both_ways_to_play_are_side_by_side() {
        let dir = tempfile::tempdir().unwrap();
        for pc in [false, true] {
            let mut app = previews::app(dir.path(), false);
            app.settings.play_pc = pc;
            let new = render(&mut app, 820.0, false);
            for step in ["Find your game", "Your name", "Your controls", "Try it"] {
                rect(&new, step);
            }
            rect(&new, if pc { "Choose folder…" } else { "Choose file…" });
            assert!(!new.iter().any(|(s, _)| s == "Open a room" || s == "Next" || s == "Change"));

            let mut app = previews::app(dir.path(), true);
            app.settings.play_pc = pc;
            app.settings.emulator = std::env::current_exe().ok();
            let ready = render(&mut app, 820.0, false);
            let (room, solo) = (rect(&ready, "Open a room"), rect(&ready, "Start a run"));
            assert!(room.right() < solo.left() && (room.top() - solo.top()).abs() < 30.0);
            rect(&ready, "Change setup");
            assert!(!ready.iter().any(|(s, _)| s.contains("Room server") || s == "Find your game"));

            // Solo needs no name, and co-op asks for it where it's missing.
            app.settings.name.clear();
            let nameless = render(&mut app, 820.0, false);
            rect(&nameless, "Enter your name, then open a room.");
            rect(&nameless, "What your partner sees");

            // A setup that isn't finished goes on where it was.
            *app.settings.set_up_mut(pc) = false;
            let unnamed = render(&mut app, 820.0, false);
            rect(&unnamed, "Next");
            rect(&unnamed, "Skip");
            app.setup = Default::default();
            app.settings.name = "Runner".into();
            *app.settings.set_up_mut(pc) = false;
            let halfway = render(&mut app, 820.0, false);
            assert!(rect(&halfway, "Your controls").top() > rect(&halfway, "Your name").bottom());
            assert_eq!(halfway.iter().filter(|(s, _)| s == "Change").count(), 2);

            // A game that has gone brings the first step back.
            *app.settings.set_up_mut(pc) = true;
            app.settings.disc = None;
            app.disc_id = None;
            app.settings.pc_game = None;
            let gone = render(&mut app, 820.0, false);
            rect(&gone, "Your setup");
            rect(&gone, if pc { "Choose folder…" } else { "Choose file…" });
        }
    }

    #[test]
    fn run_options_follow_the_game_room_and_host() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.emulator = std::env::current_exe().ok();
        for width in [820.0, 1000.0] {
            let solo = render(&mut app, width, false);
            assert!(rect(&solo, "Start a run").bottom() < rect(&solo, "Fast loads").top());
            rect(&solo, "Player names");
            rect(&solo, "Add mods");
            assert!(!solo
                .iter()
                .any(|(s, _)| s == "Dual core" || s == "Spectator mode" || s == "Skip intro"));
            let advanced = render(&mut app, width, true);
            rect(&advanced, "Dual core");
            assert!(!advanced
                .iter()
                .any(|(s, _)| s == "Pause rollback on drop-out"));
        }

        previews::enter_room(&mut app, RoomMode::GameCube, 0, true);
        let host = render(&mut app, 1000.0, true);
        for label in [
            "Copy",
            "Runner",
            "Partner",
            "I'm ready",
            "Input delay",
            "Start the run",
        ] {
            assert!(rect(&host, label).bottom() < 680.0);
        }
        rect(&host, "Manage");
        assert!(rect(&host, "Spectator mode").bottom() < rect(&host, "Dual core").top());
        assert!(
            rect(&host, "Dual core").bottom() < rect(&host, "Pause rollback on drop-out").top()
        );

        previews::enter_room(&mut app, RoomMode::GameCube, 1, true);
        let lobby = app.lobby.as_mut().unwrap();
        lobby.room_settings.spectator = true;
        lobby.room_settings.code_names = vec!["Nocuts Noships 3.9".into()];
        lobby.room_settings.mods = vec![podrace_proto::RoomMod {
            id: "room-retry".into(),
            name: "Room retry".into(),
            ..Default::default()
        }];
        let guest = render(&mut app, 820.0, true);
        for label in [
            "Player names",
            "Fast loads",
            "Spectator mode",
            "Room retry, Nocuts Noships 3.9",
            "Spectator mode has no rollback.",
            "The host picks these for both players.",
        ] {
            rect(&guest, label);
        }
        assert!(!guest.iter().any(|(s, _)| s == "Manage"));
        app.lobby
            .as_mut()
            .unwrap()
            .peer
            .as_mut()
            .unwrap()
            .player
            .room_settings = false;
        let legacy = render(&mut app, 820.0, true);
        rect(&legacy, "Match these settings with your partner.");
        rect(&legacy, "Manage");
        assert!(!legacy
            .iter()
            .any(|(s, _)| s == "Fast loads" || s == "Spectator mode"));

        previews::enter_room(&mut app, RoomMode::Pc, 1, true);
        let pc = render(&mut app, 820.0, false);
        for label in ["Mods", "None on", "Manage", "Show ping", "Change"] {
            rect(&pc, label);
        }
        assert!(!pc
            .iter()
            .any(|(s, _)| s == "Player names" || s == "Windowed" || s == "Skip intro"));
    }

    #[test]
    fn pc_skip_intro_is_solo_opt_in_and_locked_off_while_recording() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        assert!(!app.settings.pc_skip_intro);

        let recorded = render(&mut app, 820.0, false);
        rect(&recorded, "Save a replay");

        // Unrecorded solo: checkbox is interactive and toggles pc_skip_intro.
        app.settings.pc_record_solo = false;
        let unrecorded = render(&mut app, 820.0, false);
        rect(&unrecorded, "Skip intro");

        let ctx = egui::Context::default();
        style(&ctx);
        let frame = |app: &mut App, events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.run_options(ui);
                },
            );
            out.textures_delta.clear();
            shape_texts(&out.shapes)
        };
        let pos = rect(&frame(&mut app, vec![]), "Skip intro").center();
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(app.settings.pc_skip_intro);

        // Recorded solo: shown locked off and clicks do not overwrite the unrecorded preference.
        app.settings.pc_skip_intro = false;
        app.settings.pc_record_solo = true;
        let recorded = render(&mut app, 820.0, false);
        rect(&recorded, "Skip intro");
        let pos = rect(&frame(&mut app, vec![]), "Skip intro").center();
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(!app.settings.pc_skip_intro);
    }
}
