//! The options that affect a run, whether launched solo or from a room.

use super::*;
use crate::start_saves::RunStart;

impl App {
    pub(super) fn run_options(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        let room = self.lobby.as_ref();
        let guest = room.is_some_and(|l| l.seat != 0);
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.spacing_mut().interact_size.y = 24.0;
        if room.is_some() {
            let note = if guest {
                "The host picks these for both players."
            } else {
                "You pick these for both players."
            };
            small(ui, note);
        }

        self.start_choice(ui, guest);
        let on = self.mods_on();
        if pc {
            if self.lobby.is_none() {
                // What others watch is the recording.
                let shares = self.sharing.is_some();
                let recorded = shares || self.settings.pc_record_solo;
                option(
                    ui,
                    "Save a replay",
                    &mut self.settings.pc_record_solo,
                    shares.then_some(true),
                    "Background loads finish at once, and Skip intro is off.",
                    "Saves each solo run on the Replays page. Loads that the game runs in the background finish at once, so the replay plays back reliably.",
                );
                practice_option(ui, &mut self.practice, recorded);
                option(
                    ui,
                    "Skip intro",
                    &mut self.settings.pc_skip_intro,
                    recorded.then_some(false),
                    if recorded {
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

        let room = self.lobby.as_ref();
        let shared = room.filter(|_| guest).map(|l| &l.room_settings);
        let s = &mut self.settings;
        if room.is_none() {
            let gc_solo = s.gc_record_solo.get_or_insert(s.save_replays);
            // What others watch is the recording.
            let shares = self.sharing.is_some().then_some(true);
            option(ui, "Save a replay", gc_solo, shares, "Saves each solo run on the Replays page.", "It doesn't change how the game plays.");
            let recorded = shares.unwrap_or(*gc_solo);
            practice_option(ui, &mut self.practice, recorded);
        }
        let host_dual = shared.map(|r| r.dual_core);
        let host_pause = shared.map(|r| r.pause_rollback_on_dropout);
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
                    option(ui, "Pause rollback on drop-out", &mut s.pause_rollback_on_dropout, host_pause,
                        "Pause after a player drops out for 3 seconds.",
                        "The dropped-out player watches live. Pressing Start to rejoin adds about one round trip of latency. The game can hitch on strats that automatically drop a player out for over 3 seconds and back in.");
                }
            });
    }
}

impl App {
    /// What runs start from. A guest only sees what the host picked.
    fn start_choice(&mut self, ui: &mut egui::Ui, guest: bool) {
        let game = self.shown_game();
        let start = self.next_start(game);
        if guest {
            if start != RunStart::Own {
                ui.add(egui::Label::new(format!("Starts from: {}", start.label())).wrap());
            }
            return;
        }
        let pick = if game == RoomMode::Pc { &mut self.settings.pc_start } else { &mut self.settings.gc_start };
        let height = ui.spacing().interact_size.y;
        ui.spacing_mut().interact_size.y = 34.0; // The box's, so the label is level with it.
        ui.horizontal(|ui| {
            ui.label("Start from");
            let shown = drop_down("start from")
                .selected_text(pick.label())
                .width(ui.available_width())
                .truncate()
                .show_ui(ui, |ui| {
                    for start in RunStart::all(game) {
                        ui.selectable_value(pick, *start, start.label());
                    }
                });
            shown.response.on_hover_text(match (*pick, game) {
                (RunStart::Blank, _) => "Every run starts with a new memory card. What you save in the game isn't kept.",
                (RunStart::Own, RoomMode::GameCube) => "What you save in the game is there in your next run, alone or in a room you host.",
                (RunStart::Own, RoomMode::Pc) => "What you save in the game is there in your next run. Rooms you host have saves of their own.",
                _ => "Every run starts from speedrun.com's save for these categories. Your own saves aren't changed.",
            });
        });
        ui.spacing_mut().interact_size.y = height;
        let free_play = *pick == RunStart::FreePlay;
        self.continues &= free_play;
        let playing = self.run.is_some() || self.solo.is_some() || self.pc_game.is_some() || self.pc_starting;
        if free_play && !playing && self.has_last_run(game) {
            option(ui, "Continue my last run", &mut self.continues, None,
                "If the game closed, go on from what you last saved in that run.",
                "This is for one run. The next starts from speedrun.com's save again.");
        }
    }
}

/// Marks the next replays as practice. Without one there is nothing to mark.
pub(super) fn practice_option(ui: &mut egui::Ui, on: &mut bool, recorded: bool) {
    option(
        ui,
        "Practice",
        on,
        (!recorded).then_some(false),
        if recorded { "Marks the replay as practice, so it isn't taken for a run." } else { "Only for a replay that is saved." },
        "Its times don't count as your best. A run that you finish still shows as complete. This stays on until you turn it off or close Podrace.",
    );
}

/// The names of what's on, and a link to the page where they are picked. True when it was clicked.
fn picked(ui: &mut egui::Ui, names: &[String], manage: bool) -> bool {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clicked = manage && ui.link(if names.is_empty() { "Add mods" } else { "Change" }).clicked();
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

/// What it does is under the pointer. A fixed value is read-only, such as the host's, and must never
/// overwrite the player's own.
fn option(ui: &mut egui::Ui, label: &str, local: &mut bool, fixed: Option<bool>, note: &str, tip: &str) {
    let mut value = fixed.unwrap_or(*local);
    ui.scope(|ui| {
        ui.visuals_mut().disabled_alpha = 0.7;
        let check = ui.add_enabled_ui(fixed.is_none(), |ui| checkbox(ui, &mut value, label)).inner;
        if check.changed() {
            *local = value;
        }
        let tip = format!("{note}\n{tip}");
        check.on_hover_text(&tip).on_disabled_hover_text(tip);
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
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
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
            for label in ["Advanced", "Dual core"] {
                let pos = rect(&frame(vec![]), label).center();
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
            }
            // Off by default, so only the host's click turns it on.
            assert_eq!(app.settings.dual_core, seat == 0);
            app.sync_host_room_settings();
            assert_eq!(app.lobby.as_ref().unwrap().room_settings.dual_core, seat == 0);
        }
    }

    #[test]
    fn practice_is_for_a_replay_that_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.emulator = std::env::current_exe().ok();
        let ctx = egui::Context::default();
        style(&ctx);
        let click = |app: &mut App| {
            let mut frame = |events| {
                let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| app.run_options(ui));
                out.textures_delta.clear();
                shape_texts(&out.shapes)
            };
            frame(vec![]);
            let pos = rect(&frame(vec![]), "Practice").center();
            let button = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
            for events in [vec![egui::Event::PointerMoved(pos), button(true)], vec![button(false)]] {
                frame(events);
            }
        };
        for pc in [false, true] {
            app.settings.play_pc = pc;
            for (recorded, practice) in [(true, true), (false, true), (true, false)] {
                (app.settings.pc_record_solo, app.settings.gc_record_solo) = (recorded, Some(recorded));
                click(&mut app);
                assert_eq!(app.practice, practice, "pc={pc} recorded={recorded}");
            }
            // In a room it's each player's own, and it shows without opening the options.
            let game = if pc { RoomMode::Pc } else { RoomMode::GameCube };
            previews::enter_room(&mut app, game, 1, true);
            for (saves, practice, says) in [(true, true, "saving a practice replay"), (true, false, "saving a replay"), (false, true, "no replay")] {
                (app.settings.save_replays, app.practice) = (saves, practice);
                let shown = render(&mut app, 820.0, false);
                assert!(shown.iter().any(|(s, _)| s.to_lowercase().contains(says)), "{says}: {shown:?}");
            }
            app.room_options = true;
            rect(&render(&mut app, 820.0, false), "Practice");
            (app.room_options, app.practice, app.lobby) = (false, false, None);
        }
    }

    #[test]
    fn a_free_play_run_can_be_continued_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.emulator = std::env::current_exe().ok();
        let label = "Continue my last run";
        for pc in [false, true] {
            let game = if pc { RoomMode::Pc } else { RoomMode::GameCube };
            app.settings.play_pc = pc;
            let offered = |app: &mut App| render(app, 820.0, false).iter().any(|(s, _)| s == label);
            (app.settings.gc_start, app.settings.pc_start) = (RunStart::FreePlay, RunStart::FreePlay);
            app.continues = true;
            assert!(!offered(&mut app), "nothing was saved yet");
            assert_eq!(app.my_start(game), RunStart::FreePlay);

            let saved = app.dirs.data.join(if pc { "pc-free-play/lsw_5" } else { "gc-saves" });
            std::fs::create_dir_all(&saved).unwrap();
            std::fs::write(saved.join(if pc { "LSW.BIN" } else { "run.gci" }), b"saves").unwrap();
            assert!(offered(&mut app));
            assert_eq!(app.my_start(game), RunStart::LastRun);
            app.start_used();
            assert_eq!(app.my_start(game), RunStart::FreePlay);

            // Another pick takes the tick off.
            app.continues = true;
            (app.settings.gc_start, app.settings.pc_start) = (RunStart::Own, RunStart::Own);
            assert!(!offered(&mut app) && !app.continues);
            assert_eq!(app.my_start(game), RunStart::Own);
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
            // Nametags starts on, and Fast loads is with the mods.
            assert!(rect(&solo, "Start a run").bottom() < rect(&solo, "Nametags").top());
            rect(&solo, "Change");
            assert!(!solo.iter().any(|(s, _)| s == "Fast loads" || s == "Player names"));
            assert!(!solo
                .iter()
                .any(|(s, _)| s == "Dual core" || s == "Skip intro"));
            let advanced = render(&mut app, width, true);
            rect(&advanced, "Dual core");
            assert!(!advanced
                .iter()
                .any(|(s, _)| s == "Pause rollback on drop-out"));
        }

        previews::enter_room(&mut app, RoomMode::GameCube, 0, true);
        // Closed, it's what the run has on.
        let summary = render(&mut app, 1000.0, false);
        assert!(summary.iter().any(|(s, _)| s.contains("Auto input delay")));
        assert!(!summary.iter().any(|(s, _)| s == "Input delay"));
        app.room_options = true;
        let host = render(&mut app, 1000.0, true);
        for label in [
            "Copy code",
            "Runner",
            "Partner",
            "I'm ready",
            "This run",
        ] {
            assert!(rect(&host, label).bottom() < 680.0);
        }
        rect(&host, "Nametags");
        rect(&host, "Input delay");
        assert!(
            rect(&host, "Dual core").bottom() < rect(&host, "Pause rollback on drop-out").top()
        );

        previews::enter_room(&mut app, RoomMode::GameCube, 1, true);
        let lobby = app.lobby.as_mut().unwrap();
        lobby.room_settings.fast_loads = true;
        lobby.room_settings.code_names = vec!["Nocuts Noships 4.0".into()];
        lobby.room_settings.mods = vec![podrace_proto::RoomMod {
            id: "room-retry".into(),
            name: "Room retry".into(),
            ..Default::default()
        }];
        let guest = render(&mut app, 820.0, true);
        for label in [
            "Fast loads, Room retry, Nocuts Noships 4.0",
            "The host picks these for both players.",
        ] {
            rect(&guest, label);
        }
        assert!(!guest.iter().any(|(s, _)| s == "Change" || s == "Add mods"));
        previews::enter_room(&mut app, RoomMode::Pc, 1, true);
        let pc = render(&mut app, 820.0, false);
        for label in ["No mods", "Add mods", "Settings", "Save a replay"] {
            rect(&pc, label);
        }
        assert!(!pc
            .iter()
            .any(|(s, _)| s == "Player names" || s == "Display mode" || s == "Skip intro"));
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
