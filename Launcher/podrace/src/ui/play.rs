//! The Play page outside a room.

use super::*;

/// The height of the line that says what this player plays with.
const SETUP_LINE: f32 = 18.0;

impl App {
    /// What Linux needs for the PC game: checked once, and again when `pc_linux` is cleared.
    pub(super) fn linux_report(&mut self) -> Option<pc_linux::SetupReport> {
        if pc::WINE && self.pc_linux.is_none() {
            self.pc_linux = Some(pc_linux::Monitor::start(
                self.dirs.data.clone(),
                self.settings.pc_game.is_none(),
                self.wake.clone(),
            ));
        }
        if self.own_wine.is_none() {
            self.update_own_wine(false);
        }
        self.get_wayland_wine(false);
        self.set_up_own_wine();
        let mut report = self.pc_linux.as_ref().map(|m| m.report())?;
        // With a Wine that works, an update of Podrace's own is nothing to wait for.
        if report.blocker.is_some() || !report.warnings.is_empty() {
            report.getting_wine = self.own_wine.as_ref().and_then(|s| s.doing());
        }
        if let (Some(blocker), Some(pc::own_wine::Status::Failed(why))) = (&mut report.blocker, &self.own_wine) {
            *blocker = format!("Podrace couldn't get a Wine of its own: {why}. Click Check again to have it try once more. {blocker}");
        }
        Some(report)
    }

    /// What the player asked for after a setup check found something: another one, and another try to get Wine.
    pub(super) fn check_linux_again(&mut self) {
        self.pc_linux = None;
        if matches!(self.own_wine, Some(pc::own_wine::Status::Failed(_))) {
            self.update_own_wine(true);
        }
    }

    pub(super) fn play_page(&mut self, ui: &mut egui::Ui) {
        if self.lobby.is_some() {
            self.lobby_view(ui);
            return;
        }
        if self.watching.is_some() {
            self.watching_page(ui);
            return;
        }

        let pc = self.settings.play_pc;
        let mode = if pc { RoomMode::Pc } else { RoomMode::GameCube };
        let report = if pc { self.linux_report() } else { None };
        let pc_running = self.pc_running(ui.ctx());
        let busy = if self.playback.is_some() || self.pc_playback.is_some() {
            Some("Close the replay first.")
        } else if self.solo.is_some() {
            Some("Stop your solo run first.")
        } else if self.pc_starting || pc_running {
            Some("Close the PC game first.")
        } else {
            None
        };
        let game = self.check_game(report.as_ref());
        let named = !self.settings.name.trim().is_empty();
        let setting_up = !*self.settings.set_up(pc) || !game.ready || self.setup[usize::from(pc)].editing;
        let solo = busy.or_else(|| {
            (!pc && self.dolphin_open(ui.ctx())).then_some("Close Podrace Dolphin first.")
        });

        let view = ui.available_height();
        egui::ScrollArea::vertical()
            .id_salt(("play", setting_up))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let page = ui.cursor().top();
                page_body(ui, |ui| {
                    if setting_up {
                        self.setup_page(ui, &game, report.as_ref());
                        return;
                    }
                    let copy = if pc { "PC, Japanese 1.0" } else { "GameCube, USA" };
                    // The logo already names the game.
                    let subtitle = if crate::game_art::get(ui.ctx()).is_some() {
                        copy.to_owned()
                    } else {
                        format!("LEGO Star Wars: The Video Game  ·  {copy}")
                    };
                    let subtitle = match self.settings.name.trim() {
                        "" => subtitle,
                        name => format!("Hi, {name}!  ·  {subtitle}"),
                    };
                    logo_band(ui, "Play", &subtitle);
                    self.banners(ui);
                    self.offer_shortcuts(ui);
                    self.bad_ending(ui);
                    if let Some(report) = report.as_ref().filter(|r| pc::WINE && r.ready) {
                        if linux_setup_banners(ui, report) {
                            self.check_linux_again();
                        }
                    }
                    let play = |app: &mut Self, ui: &mut egui::Ui| {
                        even_cards(ui, egui::Id::unique(("play cards", pc)), [
                            &mut |app: &mut Self, ui: &mut egui::Ui| app.co_op_card(ui, mode, named, busy),
                            &mut |app: &mut Self, ui: &mut egui::Ui| app.solo_card(ui, mode, solo),
                        ], app);
                    };
                    let own_server = self.settings.server() != DEFAULT_SERVER;
                    // Down to where the last runs can go without making the page scroll.
                    let under = PAGE_BOTTOM + SETUP_LINE + PANEL_GAP + if own_server { 32.0 } else { 0.0 };
                    let bottom = page + view - under;
                    self.refresh_news();
                    if has_side(ui) {
                        let main = |app: &mut Self, ui: &mut egui::Ui| {
                            play(app, ui);
                            let news = if app.has_news() { news_page::NEWS_LEAST + PANEL_GAP } else { 0.0 };
                            app.last_runs(ui, bottom - news, true);
                        };
                        side_column(ui, self, main, |app, ui| app.live_column(ui, named));
                        self.news_box(ui, bottom);
                    } else {
                        play(self, ui);
                        // Before the rest, which a small window scrolls to.
                        self.news_brief(ui);
                        self.live_cards(ui, named);
                        self.last_runs(ui, bottom, false);
                    }
                    if own_server {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("Room server: {}", self.settings.server()))
                                    .color(WEAK),
                            );
                            if ui.link("Change").clicked() {
                                self.open_settings(SettingsTab::Online);
                            }
                        });
                    }
                    self.setup_line(ui, &game);
                });
            });
    }

    /// What this player plays with, and the way back to the setup: at the bottom right of the window, or
    /// under the rest of the page if that fills it.
    fn setup_line(&mut self, ui: &mut egui::Ui, game: &GameCheck) {
        const LINE: f32 = SETUP_LINE;
        let bottom = ui.clip_rect().bottom() - PAGE_BOTTOM;
        ui.add_space((bottom - LINE - ui.cursor().top()).floor().max(0.0));
        let size = Vec2::new(ui.available_width(), LINE);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().interact_size.y = LINE;
            if ui.link("Change setup").clicked() {
                self.setup[usize::from(self.settings.play_pc)].editing = true;
            }
            let device = self.device_name();
            let parts = [self.settings.name.trim(), &game.file, &game.status, device.as_deref().unwrap_or("")];
            let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
            // Leaves room for the dot at its left.
            let width = ui.available_width() - 24.0;
            ui.allocate_ui_with_layout(Vec2::new(width, LINE), Layout::right_to_left(Align::Center), |ui| {
                ui.set_max_width(width);
                ui.add(egui::Label::new(RichText::new(parts.join("  ·  ")).color(WEAK)).truncate())
                    .on_hover_text(&game.path);
            });
            dot(ui, GOOD);
        });
    }

    fn co_op_card(&mut self, ui: &mut egui::Ui, mode: RoomMode, named: bool, busy: Option<&str>) {
        let can = named && busy.is_none();
        ui.horizontal(|ui| {
            card_title(ui, "Co-op", &[Face::QuiGon, Face::ObiWan]);
            if !self.host_here {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let more = egui::Button::new(RichText::new("More…").color(WEAK)).frame(false);
                    egui::containers::menu::MenuButton::from_button(more).ui(ui, |ui| {
                        host_here(ui, &mut self.host_here, self.settings.host_port);
                    });
                });
            }
        });
        let text = busy.unwrap_or(if named {
            "Share a code with a friend."
        } else {
            "Enter your name, then open a room."
        });
        ui.add(egui::Label::new(RichText::new(text).color(WEAK)).wrap());
        // Stays while it's typed in.
        let typing = ui.memory(|m| m.has_focus(setup::player_name_id()));
        if !named || typing {
            let width = ui.available_width();
            setup::name_field(ui, &mut self.settings.name, width - 20.0);
        }
        if wide_button(ui, "Open a room", true, can) {
            self.connect(mode, None);
        }
        if self.host_here {
            host_here(ui, &mut self.host_here, self.settings.host_port);
        }
        ui.horizontal(|ui| {
            let width = ui.available_width() - 90.0;
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.join_code)
                    .hint_text("Partner's code")
                    .char_limit(9)
                    .font(display(22.0))
                    .align(Align2::CENTER_CENTER)
                    .margin(Margin::symmetric(8, 8))
                    .desired_width(width),
            );
            if edit.changed() {
                self.join_code.make_ascii_uppercase();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let join = ui.add_enabled(can, big_button("Join", false).min_size(Vec2::new(80.0, 44.0)));
            if can && (join.clicked() || enter) {
                match normalize_code(&self.join_code) {
                    Some(code) => self.connect(mode, Some(code)),
                    None => self.error = Some("A room code is four letters.".into()),
                }
            }
        });
        small(ui, "Only join people you trust. They can see your IP address, and the host's game can change yours.");
    }

    fn solo_card(&mut self, ui: &mut egui::Ui, mode: RoomMode, blocked: Option<&str>) {
        let pc = mode == RoomMode::Pc;
        ui.horizontal(|ui| card_title(ui, "Solo", &[Face::QuiGon]));
        let text = if let Some(solo) = self.solo.as_ref().filter(|_| !pc) {
            match solo.status.as_str() {
                "preparing" => format!("Preparing shaders {}", solo.detail),
                _ => "Close the game or press Stop to end the run.".into(),
            }
        } else if pc && self.pc_starting {
            "Starting the PC game…".into()
        } else if pc && self.pc_game.is_some() {
            "Close the game to end the run.".into()
        } else if let Some(why) = blocked {
            why.into()
        } else if pc && self.settings.pc_start != Default::default() {
            if self.continues { "Continue your last Free Play run." } else { "Play from the Free Play save." }.into()
        } else if pc {
            "Play on your own saves.".into()
        } else {
            "No added input delay.".into()
        };
        ui.add(egui::Label::new(RichText::new(text).color(WEAK)).wrap());
        if let Some(run) = self.solo.as_ref().filter(|_| !pc) {
            let stopping = run.stopping;
            if wide_button(ui, "Stop", false, !stopping) {
                self.stop_solo();
            }
        } else {
            let label = if pc && self.pc_starting {
                "Starting…"
            } else if pc && self.pc_game.is_some() {
                "Playing"
            } else {
                "Start a run"
            };
            if wide_button(ui, label, true, blocked.is_none()) {
                if pc {
                    self.start_pc(false, false)
                } else {
                    self.start_solo()
                }
            }
        }
        let idle = self.solo.is_none()
            && !self.pc_starting
            && self.pc_game.is_none()
            && self.playback.is_none()
            && self.pc_playback.is_none();
        ui.add_enabled_ui(idle, |ui| self.run_options(ui));
        small(ui, if pc { "Ctrl+Shift+R restarts the game." } else { "A second player can join on port 2." });
    }

    fn check_game(&mut self, report: Option<&pc_linux::SetupReport>) -> GameCheck {
        let pc = self.settings.play_pc;
        let path = if pc {
            &self.settings.pc_game
        } else {
            &self.settings.disc
        };
        let mut game = GameCheck {
            file: path
                .as_deref()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            file_ok: false,
            ready: false,
            status: String::new(),
            error: None,
        };
        if pc {
            let prefix = pc::prefix(&self.dirs.data);
            let find_runner = self.pc_runner;
            match self.pc_install() {
                None => return game,
                Some(Err(why)) => {
                    game.status = if matches!(why, pc::InstallError::Unsupported(_)) {
                        "Not the Japanese release".into()
                    } else {
                        "Can't use this folder".into()
                    };
                    game.error = Some(why.to_string());
                    return game;
                }
                Some(Ok(install)) => {
                    game.file_ok = true;
                    game.status = "Japanese 1.0".into();
                    // launch_blocker also runs Wine and rotates logs. Keep those for launch.
                    let runner = match find_runner() {
                        Ok(path) => path,
                        Err(why) => {
                            game.error = Some(why);
                            return game;
                        }
                    };
                    if pc::WINE
                        && runner
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                        && (report.is_some_and(|r| r.blocker.is_some())
                            || pc_linux::prefix_holds_install(&prefix, &install.root))
                    {
                        if report.is_none_or(|r| r.blocker.is_none()) {
                            game.error = Some("The game is inside Podrace's Wine prefix. Choose a separate folder or set PODRACE_WINEPREFIX.".into());
                        }
                        return game;
                    }
                }
            }
        } else {
            match &self.disc_id {
                None if self.settings.disc.is_none() => return game,
                None => {
                    game.status = "Can't read this disc".into();
                    return game;
                }
                Some(id) if id.game != disc::LSW1 => {
                    game.status = format!("{} isn't LSW1 (USA)", id.game);
                    return game;
                }
                Some(id) => game.status = format!("USA, revision {}", id.revision),
            }
            game.file_ok = true;
            if let Err(why) = self.ready_to_play() {
                game.error = Some(why);
                return game;
            }
        }
        game.ready = true;
        game
    }
}

pub(super) struct GameCheck {
    pub(super) file: String,
    pub(super) path: String,
    /// The game itself is right, whatever else is missing.
    pub(super) file_ok: bool,
    pub(super) ready: bool,
    pub(super) status: String,
    pub(super) error: Option<String>,
}

type CardPart<'a> = &'a mut dyn FnMut(&mut App, &mut egui::Ui);

/// Two cards side by side, the shorter one as tall as the other.
pub(super) fn even_cards(ui: &mut egui::Ui, id: egui::Id, parts: [CardPart<'_>; 2], app: &mut App) {
    let heights = ui.data(|d| d.get_temp::<[f32; 2]>(id)).unwrap_or_default();
    let mut now = [0.0; 2];
    panel_columns(ui, |cols| {
        for ((part, ui), height) in parts.into_iter().zip(cols).zip(&mut now) {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                part(app, ui);
                *height = ui.min_rect().height();
                // The heights without this, or they would never shrink again.
                let short = heights[0].max(heights[1]) - *height;
                if short > ui.spacing().item_spacing.y {
                    ui.allocate_space(Vec2::new(1.0, short - ui.spacing().item_spacing.y));
                }
            });
        }
    });
    if now != heights {
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_repaint();
    }
}

/// A card's title in the big heading font, after portraits from the player's own game, with its health
/// bar's heart between two of them.
pub(super) fn card_title(ui: &mut egui::Ui, text: &str, players: &[Face]) {
    // The smallest window leaves little room beside the title.
    let (size, title) = if ui.available_width() < 260.0 { (34.0, 24.0) } else { (44.0, 28.0) };
    ui.set_min_height(size);
    if let Some(game) = crate::game_art::get(ui.ctx()) {
        for (seat, player) in players.iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
            face(ui, rect.center(), size, *player, SEAT[seat]);
            if seat > 0 {
                let between = rect.left_center() + Vec2::new(-ui.spacing().item_spacing.x / 2.0, size * 0.25);
                ui.painter().image(
                    game.heart.id(),
                    Rect::from_center_size(between, Vec2::splat(22.0)),
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
    }
    ui.label(RichText::new(text).font(display(title)).color(TEXT));
}

fn host_here(ui: &mut egui::Ui, enabled: &mut bool, port: u16) {
    checkbox(ui, enabled, "Host on this computer").on_hover_text(format!(
        "Your partner enters your address as their room server. TCP port {port} must be open to them over the same network, a VPN like Tailscale or port forwarding."
    ));
    if *enabled && port != podrace_proto::DEFAULT_PORT {
        ui.label(RichText::new(format!("Port {port}")).color(WEAK));
    }
}

pub(super) fn restart_tip(ui: &mut egui::Ui) {
    let tip = "Ctrl+Shift+R restarts the game for both of you.";
    ui.add(egui::Label::new(RichText::new(tip).color(WEAK)).wrap()).on_hover_text("It starts again from the host's saves.");
}
