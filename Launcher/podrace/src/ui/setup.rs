//! The guided setup: the game, a name, the controls and a try, for each version of the game.

use super::controls_page::AdapterSeen;
use super::play::GameCheck;
use super::*;
use crate::pc_input::{self, Kind};

const PC_RELEASES: &str = "https://github.com/ellierocks/podrace/blob/main/docs/PC-GUIDE.md#you-need";
const BUTTON: f32 = 44.0;
pub(super) const ENGLISH: &str = "english-menus";

const GAME: usize = 0;
const NAME: usize = 1;
const CONTROLS: usize = 2;
const TRY: usize = 3;

/// Where a player is in the setup of one version. What it sets is in Settings.
#[derive(Default)]
pub(crate) struct Setup {
    /// Opened again from Play.
    pub(super) editing: bool,
    /// The step that is open whatever is done.
    open: Option<usize>,
    /// They play without a name.
    nameless: bool,
    controls: bool,
    /// The controller that a button was last pressed on, and which button.
    pad: Option<(u8, u8)>,
    /// The game was started from here.
    tried: bool,
}

impl Setup {
    /// The step to do now. None when all are done.
    fn step(&self, ready: bool, named: bool, finished: bool) -> Option<usize> {
        let done = [ready, named || self.nameless, finished || self.controls, finished];
        let next = done.iter().position(|done| !done);
        // Without a game there is nothing to try and maybe no controller to look for.
        self.open.filter(|step| ready || *step <= NAME).or(next)
    }

    fn close(&mut self) {
        self.open = None;
    }

    #[cfg(test)]
    pub(super) fn finish_controls(&mut self) {
        self.controls = true;
    }

    #[cfg(test)]
    pub(super) fn finish_try(&mut self) {
        (self.controls, self.tried) = (true, true);
    }
}

enum State {
    Done,
    Now,
    Later,
}

impl App {
    pub(super) fn setup_page(&mut self, ui: &mut egui::Ui, game: &GameCheck, report: Option<&pc_linux::SetupReport>) {
        let pc = self.settings.play_pc;
        let which = usize::from(pc);
        let finished = *self.settings.set_up(pc);
        let named = !self.settings.name.trim().is_empty();
        let now = self.setup[which].step(game.ready, named, finished);
        if now == Some(NAME) {
            // Typing the first letter doesn't finish the step.
            self.setup[which].open = now;
        }
        let state = |step: usize| match now {
            Some(now) if now == step => State::Now,
            Some(now) if now < step && !finished => State::Later,
            _ => State::Done,
        };
        let subtitle = match (finished, pc) {
            (true, true) => "For the PC version, Japanese 1.0.",
            (true, false) => "For the GameCube version, USA.",
            _ => "Four quick steps and you can play.",
        };
        logo_band(ui, if finished { "Your setup" } else { "Set up" }, |ui| about_line(ui, subtitle));
        self.banners(ui);
        self.offer_shortcuts(ui);
        if let Some(report) = report.filter(|r| pc::WINE && r.ready) {
            if linux_setup_banners(ui, report) {
                self.check_linux_again();
            }
        }
        ui.spacing_mut().item_spacing.y = 6.0;
        let mut change = None;
        let mut row = |ui: &mut egui::Ui, step: usize, name: &str, value: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
            if step_row(ui, step + 1, state(step), name, value, add) {
                change = Some(step);
            }
        };
        let value = if game.ready { game.status.as_str() } else { "" };
        row(ui, GAME, "Find your game", value, &mut |ui| self.find_game(ui, game, report));
        let name = self.settings.name.trim().to_owned();
        let value = if now == Some(NAME) {
            ""
        } else if named {
            name.as_str()
        } else if self.setup[which].nameless || finished {
            "None. You need one for co-op."
        } else {
            "What your partner sees"
        };
        row(ui, NAME, "Your name", value, &mut |ui| self.pick_name(ui));
        let device = self.device_name();
        let value = match (&device, state(CONTROLS)) {
            (_, State::Now) => "",
            (Some(device), State::Done) => device,
            _ => "Keyboard or controller",
        };
        row(ui, CONTROLS, "Your controls", value, &mut |ui| self.pick_controls(ui, report));
        if !finished {
            let value = if now == Some(TRY) { "" } else { "Check the picture, sound and controls" };
            row(ui, TRY, "Try it", value, &mut |ui| self.try_game(ui));
        }
        if let Some(step) = change {
            self.setup[which].open = Some(step);
        }
        if finished && game.ready && now.is_none() {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(STEP_PAD);
                if ui.add_sized([180.0, BUTTON], big_button("Back to Play", true)).clicked() {
                    self.setup[which] = Setup::default();
                }
            });
        }
    }

    /// What Player 1 plays the PC game with. The GameCube game takes whatever is plugged in.
    pub(super) fn device_name(&self) -> Option<String> {
        self.settings.play_pc.then(|| played_on(&self.settings.pc_players[0]))
    }

    fn find_game(&mut self, ui: &mut egui::Ui, game: &GameCheck, report: Option<&pc_linux::SetupReport>) {
        let pc = self.settings.play_pc;
        note(ui, if pc {
            "Podrace runs your own copy. The PC version needs the Japanese 1.0 release. A copied game folder works too, without installing it."
        } else {
            "Podrace runs your own copy. The GameCube version needs the USA disc as an ISO, RVZ, GCM, WIA or CISO file."
        });
        let found = report.map(|r| r.installs.as_slice()).unwrap_or(&[]);
        let mut found = found.iter().filter(|_| pc && game.path.is_empty());
        let first = found.next();
        let mut pick = None;
        if !game.path.is_empty() {
            let color = if game.file_ok { GOOD } else { BAD };
            well(ui, color, &game.status, &game.path);
        }
        if let Some(why) = &game.error {
            ui.add(egui::Label::new(RichText::new(why).color(BAD)).wrap());
        }
        if let Some(path) = first {
            well(ui, GOOD, "Found on this computer", &pc_linux::shorten_home(path));
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(path) = first {
                if ui.add(step_button("Use this game", true)).clicked() {
                    pick = Some(path.clone());
                }
            } else if game.ready && ui.add(step_button("Keep this game", true)).clicked() {
                self.setup[usize::from(pc)].close();
            }
            let label = if pc { "Choose folder…" } else { "Choose file…" };
            if ui.add(step_button(label, first.is_none() && !game.file_ok)).clicked() {
                self.browse_game(ui.ctx(), report);
            }
            let other = if pc { "I have GameCube" } else { "I have the PC version" };
            if ui.add(step_button(other, false)).clicked() {
                self.settings.play_pc = !pc;
                self.error = None;
            }
        });
        for path in found {
            ui.horizontal(|ui| {
                if ui.button("Use").clicked() {
                    pick = Some(path.clone());
                }
                ui.add(egui::Label::new(pc_linux::shorten_home(path)).truncate())
                    .on_hover_text(path.display().to_string());
            });
        }
        if let Some(path) = pick {
            self.settings.pc_game = Some(path);
            self.pc_check = None;
            self.setup[1].close();
        }
        if pc && ui.link("Which release do I have?").on_hover_text(PC_RELEASES).clicked() {
            open_url(PC_RELEASES);
        }
    }

    fn browse_game(&mut self, ctx: &egui::Context, report: Option<&pc_linux::SetupReport>) {
        if self.settings.play_pc {
            let mut dialog = rfd::FileDialog::new().set_title(format!("The folder with {}", pc::EXE_NAME));
            if pc::WINE {
                let found = report.map(|r| r.installs.as_slice()).unwrap_or(&[]);
                if let Some(dir) = pc_linux::browse_start_dir(self.settings.pc_game.as_deref(), found) {
                    dialog = dialog.set_directory(dir);
                }
            }
            let ctx = ctx.clone();
            self.ask(move || dialog.pick_folder(), move |app, dir| {
                app.settings.pc_game = Some(dir);
                app.pc_check = None;
                app.game_chosen(&ctx, true);
            });
        } else {
            let dialog = rfd::FileDialog::new().add_filter("GameCube disc", &["iso", "gcm", "rvz", "wia", "ciso"]);
            let ctx = ctx.clone();
            self.ask(move || dialog.pick_file(), move |app, path| {
                app.disc_id = disc::read_id(&path);
                app.settings.disc = Some(path);
                app.game_chosen(&ctx, false);
            });
        }
    }

    /// The player picked their copy of the PC game, or of the GameCube one.
    fn game_chosen(&mut self, ctx: &egui::Context, pc: bool) {
        crate::game_art::reload(ctx);
        self.setup[usize::from(pc)].close();
    }

    fn pick_name(&mut self, ui: &mut egui::Ui) {
        let which = usize::from(self.settings.play_pc);
        note(ui, "Your partner sees it in the room, and replays keep it.");
        let named = !self.settings.name.trim().is_empty();
        let mut next = false;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 2.0 * (90.0 + 10.0) - 20.0).min(260.0);
            let field = name_field(ui, &mut self.settings.name, width);
            let step_button = |text, primary| big_button(text, primary).min_size(Vec2::new(90.0, BUTTON));
            next = named && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            next |= ui.add_enabled(named, step_button("Next", named)).clicked();
            if ui.add_enabled(!named, step_button("Skip", false)).on_hover_text("Solo runs don't need a name.").clicked() {
                self.setup[which].nameless = true;
                next = true;
            }
        });
        if next {
            self.setup[which].close();
        }
    }

    fn pick_controls(&mut self, ui: &mut egui::Ui, report: Option<&pc_linux::SetupReport>) {
        if self.settings.play_pc {
            self.pick_pc_controls(ui, report);
            return;
        }
        self.read_adapter();
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(3));
        note(ui, "A GameCube controller, a gamepad and the keyboard all work already. Plug in the one you want.");
        let (color, text, more) = match AdapterSeen::of(self.adapter.as_ref()) {
            AdapterSeen::Found => (GOOD, "GameCube adapter connected", "Yours is port 1."),
            _ => (FAINT, "No GameCube adapter found", "A gamepad or the keyboard works."),
        };
        well(ui, color, text, more);
        ui.horizontal(|ui| {
            if ui.add(step_button("Looks good", true)).clicked() {
                self.controls_done();
            }
            self.change_buttons(ui);
        });
    }

    fn controls_done(&mut self) {
        let setup = &mut self.setup[usize::from(self.settings.play_pc)];
        setup.controls = true;
        setup.close();
    }

    fn change_buttons(&mut self, ui: &mut egui::Ui) {
        if ui.link("See or change the buttons").clicked() {
            self.controls_port = 1;
            self.page = Page::Controls;
        }
    }

    fn pick_pc_controls(&mut self, ui: &mut egui::Ui, report: Option<&pc_linux::SetupReport>) {
        let busy = self.pc_starting || self.pc_game.is_some();
        let blocked = report.is_some_and(|r| r.blocker.is_some());
        self.pc_controls_shown = true;
        if busy {
            self.pc_pads = None;
        } else if !blocked
            && !self.adapter_applying
            && self.pc_pads.is_none()
            && pc::prefix_ready(&pc::prefix(&self.dirs.data))
        {
            self.look_for_pads();
        }
        let seen = self.pc_pads.as_ref().map(|w| w.seen());
        if let Some(seen) = &seen {
            if let Some(pressed) = pressed_pad(seen) {
                self.setup[1].pad = Some(pressed);
            }
        }
        // Unplugged since.
        let there = |device: u8| seen.as_ref().is_some_and(|s| s.pads[usize::from(device) - 1].is_some());
        let pad = self.setup[1].pad.filter(|(device, _)| there(*device));
        note(ui, "Press a button on the controller you want to use. You can also press one in the game later, or play with the keyboard.");
        if let Some(seen) = &seen {
            self.settings.saw_pads(&seen.pads);
        }
        let error = seen.as_ref().and_then(|s| s.error.as_deref());
        let connected: Vec<String> = seen.iter().flat_map(|s| {
            (1..).zip(&s.pads).filter(|(_, pad)| pad.is_some()).map(|(n, pad)| device_name(Some(n), is_gamecube(pad)))
        }).collect();
        let mut look = false;
        match (&seen, pad) {
            (_, Some((device, button))) => {
                let gamecube = seen.as_ref().is_some_and(|s| is_gamecube(&s.pads[usize::from(device) - 1]));
                well(ui, GOOD, &device_name(Some(device), gamecube), &pressed_text(device, gamecube, button));
            }
            (None, _) if !busy && !blocked => {
                ui.horizontal_wrapped(|ui| {
                    look = ui.button("Look for controllers").clicked();
                    ui.label(RichText::new("Sets up Wine the first time.").color(WEAK));
                });
            }
            (None, _) => {}
            _ if error.is_some() => {
                well(ui, BAD, "Couldn't look for controllers", error.unwrap_or_default());
                look = ui.button("Try again").clicked();
            }
            (Some(seen), _) if !seen.ready => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Looking for controllers…").color(WEAK));
                });
            }
            _ if !connected.is_empty() => well(ui, ACCENT, &connected.join(", "), "Press any button on it."),
            (Some(seen), _) if seen.adapter == crate::pc_pads::Adapter::NoDriver => {
                well(ui, ACCENT, "Your GameCube adapter needs its driver", "Set it up on the Controls page.");
            }
            (Some(seen), _) if seen.adapter == crate::pc_pads::Adapter::Busy => {
                well(ui, ACCENT, "Another program has your GameCube adapter", "Close Dolphin to use it here.");
            }
            (Some(seen), _) if seen.adapter == crate::pc_pads::Adapter::Denied => {
                well(ui, ACCENT, "Linux doesn't let Podrace open your GameCube adapter", "Troubleshooting says how to allow it.");
            }
            (Some(seen), _) if !seen.others.is_empty() => {
                well(ui, ACCENT, &seen.others.join(", "), "The PC game can't read this one.");
            }
            _ => well(ui, FAINT, "No controller found", "Plug one in and it shows up here."),
        }
        if look {
            self.look_for_pads();
        }
        let player = &mut self.settings.pc_players[0];
        let mut done = false;
        ui.horizontal_wrapped(|ui| {
            if let Some((device, _)) = pad {
                if ui.add(step_button("Use this controller", true)).clicked() {
                    player.choose(Some(device));
                    if let Some(seen) = &seen {
                        player.found(&seen.pads);
                    }
                    done = true;
                }
            } else if player.controller.is_some() {
                let keep = format!("Keep {}", device_name(player.controller, player.gamecube));
                done |= ui.add(step_button(&keep, true)).clicked();
            }
            let keyboard = pad.is_none() && player.controller.is_none();
            if ui.add(step_button("Use the keyboard for now", keyboard)).clicked() {
                player.choose(None);
                done = true;
            }
        });
        if keys_shown(pad, player) {
            note(ui, &format!("Keyboard: {}.", keys_text(player)));
        }
        self.change_buttons(ui);
        if done {
            self.controls_done();
        }
    }

    fn try_game(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        let which = usize::from(pc);
        let open = if pc { self.pc_starting || self.pc_game.is_some() } else { self.solo.is_some() };
        if open {
            ui.horizontal(|ui| {
                ui.spinner();
                note(ui, "Check the picture, the sound and your controls, then close the game.");
            });
            return;
        }
        let tried = self.setup[which].tried;
        let ended = self.ended.as_ref().filter(|e| tried && e.pc == pc && e.bad());
        let failed = tried && (self.error.is_some() || ended.is_some());
        if let Some(ended) = ended {
            let why = format!("{} {}", crate::ending::sentence(&ended.what), ended.why);
            ui.add(egui::Label::new(RichText::new(why.trim()).color(BAD)).wrap());
        }
        note(ui, match (tried, failed) {
            (false, _) if pc && pc::WINE && !pc::prefix_ready(&pc::prefix(&self.dirs.data)) => {
                "Start the game once. Check the picture, the sound and your controls, then close it. The first start \
                 takes longer, as Podrace sets up its own Wine folder."
            }
            (false, _) => "Start the game once. Check the picture, the sound and your controls, then close it.",
            (true, true) => "The game didn't start or close as it should. Try again, or save a report to send with a question.",
            (true, false) => "Did the picture, the sound and your controls all work?",
        });
        if pc {
            self.offer_english(ui);
        }
        ui.horizontal_wrapped(|ui| {
            let mut start = false;
            let mut finish = false;
            if tried && !failed {
                finish = ui.add(step_button("Yes, I'm ready", true)).clicked();
                start = ui.add(step_button("Try again", false)).clicked();
            } else {
                start |= ui.add(step_button(if failed { "Try again" } else { "Start the game" }, true)).clicked();
                if failed && ui.add(step_button("Save a report…", false)).clicked() {
                    self.export_logs();
                }
                finish |= ui.add(step_button("Skip", false)).on_hover_text("Go to Play without trying it.").clicked();
            }
            if start {
                self.setup[which].tried = true;
                if pc {
                    self.start_pc(false, false);
                } else {
                    self.start_solo();
                }
            }
            if finish {
                *self.settings.set_up_mut(pc) = true;
                self.setup[which] = Setup::default();
            }
        });
        if tried && !failed {
            ui.horizontal(|ui| {
                ui.label(RichText::new("If not:").color(WEAK));
                if ui.link("Picture and sound").clicked() {
                    self.open_settings(SettingsTab::Game);
                }
                if ui.link("Controls").clicked() {
                    self.page = Page::Controls;
                }
                if ui.link("Save a report…").clicked() {
                    self.export_logs();
                }
            });
        }
    }

    /// The PC game is in Japanese, which its new players would only find out on its screen. It's the mod's own switch.
    fn offer_english(&mut self, ui: &mut egui::Ui) {
        let mods = &mut self.settings.pc_mods;
        let mut on = mods.iter().any(|id| id == ENGLISH);
        ui.horizontal_wrapped(|ui| {
            let tick = checkbox(ui, &mut on, "Menus in English");
            if tick.on_hover_text("You can change it later on Mods.").changed() {
                mods.retain(|id| id != ENGLISH);
                mods.extend(on.then(|| ENGLISH.into()));
            }
            ui.label(RichText::new("The game is in Japanese. Its story text and hints stay that way.").color(WEAK));
        });
    }
}

/// The first controller with a button held, and the button. Sticks and triggers can rest off centre.
fn pressed_pad(seen: &crate::pc_pads::Seen) -> Option<(u8, u8)> {
    (1..).zip(&seen.pads).find_map(|(device, pad)| {
        let held = pad.as_ref()?.held & 0xffff;
        (held != 0).then(|| (device, held.trailing_zeros() as u8))
    })
}

/// What a player has chosen to play on.
pub(super) fn played_on(player: &pc_input::Player) -> String {
    if player.automatic() { "Controller or keyboard".into() } else { device_name(player.controller, player.gamecube) }
}

fn is_gamecube(pad: &Option<crate::pc_pads::Pad>) -> bool {
    pad.is_some_and(|p| p.gamecube)
}

/// "Xbox controller", and which one past the first. `gamecube` if gc2sdl presents a GameCube one that way.
pub(super) fn device_name(controller: Option<u8>, gamecube: bool) -> String {
    let (kind, n) = pc_input::device(controller);
    let name = match kind {
        Kind::Keyboard => return "Keyboard".into(),
        Kind::Xbox if gamecube => "GameCube controller",
        Kind::Xbox => "Xbox controller",
        Kind::GameCube => return format!("GameCube port {n}"),
        Kind::PlayStation => "PlayStation controller",
    };
    if n > 1 { format!("{name} {n}") } else { name.into() }
}

fn pressed_text(device: u8, gamecube: bool, button: u8) -> String {
    let kind = if gamecube { Kind::GameCube } else { pc_input::device(Some(device)).0 };
    let name = pc_input::name(kind, button);
    let action = pc_input::default_buttons(kind).iter().position(|code| *code == button);
    match action {
        Some(action) => format!("You pressed {name}: {}.", pc_input::ACTIONS[action]),
        None => format!("You pressed {name}."),
    }
}

fn keys_shown(pad: Option<(u8, u8)>, player: &pc_input::Player) -> bool {
    pad.is_none() && player.controller.is_none()
}

fn keys_text(player: &pc_input::Player) -> String {
    let key = |action: usize| pc_input::name(Kind::Keyboard, player.keys[action]);
    format!(
        "{} {} {} {} move, {} jumps, {} attacks, {} uses the Force, {} tags, {} pauses",
        key(2), key(0), key(3), key(1), key(4), key(5), key(6), key(7), key(8)
    )
}

/// The name is asked for here and on Play.
pub(super) fn player_name_id() -> egui::Id {
    egui::Id::unique("player name")
}

pub(super) fn name_field(ui: &mut egui::Ui, name: &mut String, width: f32) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(name)
            .id(player_name_id())
            .hint_text("What your partner sees")
            .char_limit(24)
            .margin(Margin::symmetric(10, 7))
            .min_size(Vec2::new(0.0, BUTTON))
            .align(Align2::LEFT_CENTER)
            .desired_width(width),
    )
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(SUBTEXT)).wrap());
}

fn step_button(text: &str, primary: bool) -> egui::Button<'static> {
    big_button(text, primary).min_size(Vec2::new(150.0, BUTTON))
}

/// What was found, in a recessed box.
fn well(ui: &mut egui::Ui, color: Color32, what: &str, more: &str) {
    egui::Frame::new().fill(WELL).corner_radius(ROUND).inner_margin(Margin::symmetric(14, 11)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            dot(ui, color);
            ui.label(RichText::new(what).strong());
            ui.add(egui::Label::new(RichText::new(more).color(WEAK)).truncate()).on_hover_text(more);
        });
    });
}

const STEP_PAD: f32 = 18.0;

/// One step: its number or tick, its name, and when it's open what to do. True when Change was clicked.
fn step_row(
    ui: &mut egui::Ui,
    n: usize,
    state: State,
    name: &str,
    value: &str,
    add: &mut dyn FnMut(&mut egui::Ui),
) -> bool {
    let now = matches!(state, State::Now);
    let mut change = false;
    let frame = if now {
        egui::Frame::new().fill(SURFACE).corner_radius(ROUND_PANEL).inner_margin(Margin::symmetric(STEP_PAD as i8, 14))
    } else {
        egui::Frame::new().inner_margin(Margin::symmetric(STEP_PAD as i8, 4))
    };
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 14.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
            step_mark(ui, rect.center(), n, &state);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(gap, 10.0);
                // The title's line is as tall as its number.
                let control = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 28.0);
                ui.horizontal(|ui| {
                    let (size, color) = match state {
                        State::Now => (24.0, TEXT),
                        State::Done => (20.0, TEXT),
                        State::Later => (20.0, WEAK),
                    };
                    ui.label(RichText::new(name).font(display(size)).color(color));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        change = matches!(state, State::Done) && ui.link("Change").clicked();
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(value).color(WEAK)).truncate());
                        });
                    });
                });
                if now {
                    ui.spacing_mut().interact_size.y = control;
                    add(ui);
                }
            });
        });
    });
    change
}

fn step_mark(ui: &egui::Ui, center: Pos2, n: usize, state: &State) {
    let p = ui.painter();
    if let State::Done = state {
        p.circle_filled(center, 13.0, GOOD.gamma_multiply(0.22));
        let at = |x: f32, y: f32| center + Vec2::new(x, y);
        let tick = vec![at(-5.0, 0.0), at(-1.5, 4.0), at(5.5, -4.0)];
        p.add(egui::Shape::line(tick, Stroke::new(2.2, GOOD)));
        return;
    }
    let ink = if let State::Now = state {
        p.circle_filled(center, 14.0, BOOTH);
        INK
    } else {
        p.circle_stroke(center, 13.0, Stroke::new(1.5, FAINT));
        FAINT
    };
    p.text(center, Align2::CENTER_CENTER, n, display(17.0), ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_goes_on_from_the_first_step_that_is_not_done() {
        let mut setup = Setup::default();
        assert_eq!(setup.step(false, false, false), Some(GAME));
        assert_eq!(setup.step(true, false, false), Some(NAME));
        assert_eq!(setup.step(true, true, false), Some(CONTROLS));
        setup.controls = true;
        assert_eq!(setup.step(true, true, false), Some(TRY));
        // A game that went missing comes first, whatever was open.
        setup.open = Some(CONTROLS);
        assert_eq!(setup.step(false, true, true), Some(GAME));
        assert_eq!(setup.step(true, true, true), Some(CONTROLS));
        setup.close();
        assert_eq!(setup.step(true, true, true), None);
        // Solo runs need no name.
        assert_eq!(Setup { nameless: true, ..Default::default() }.step(true, false, false), Some(CONTROLS));
    }

    #[test]
    fn the_controller_is_the_one_with_a_button_down() {
        let mut seen = crate::pc_pads::Seen::default();
        let pad = |held| Some(crate::pc_pads::Pad { held, ..Default::default() });
        // A stick that rests off centre isn't a press.
        seen.pads[0] = pad(1 << 16);
        assert_eq!(pressed_pad(&seen), None);
        seen.pads[4] = pad(1 << 12);
        assert_eq!(pressed_pad(&seen), Some((5, 12)));
        assert_eq!(device_name(Some(5), false), "GameCube port 1");
        assert_eq!(device_name(Some(2), true), "GameCube controller 2");
        assert_eq!(pressed_text(1, true, 13), "You pressed B: Attack.");
        assert!(pressed_text(5, false, 12).ends_with(": Jump / Confirm."));
    }
}
