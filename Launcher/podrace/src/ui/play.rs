//! The Play page outside a room.

use super::*;

/// The height of the line that names a room server of the player's own.
const SERVER_LINE: f32 = 20.0;
/// For a file that `disc::read_id` can't read, such as a GCZ.
const UNREADABLE: &str = "Podrace reads ISO, GCM, RVZ, WIA and CISO files. Dolphin can save a GCZ or another file as one of those.";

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

        if !self.busy() {
            // So that Replays opens with them, and new ones on a Wii's card are copied.
            self.read_replays();
        }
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
                    logo_band(ui, "Play", |ui| self.played_with(ui, &game));
                    self.banners(ui);
                    self.offer_shortcuts(ui);
                    self.bad_ending(ui);
                    self.now_playing(ui);
                    if let Some(report) = report.as_ref().filter(|r| pc::WINE && r.ready) {
                        if linux_setup_banners(ui, report) {
                            self.check_linux_again();
                        }
                    }
                    even_cards(ui, egui::Id::unique(("play cards", pc)), [
                        (
                            &mut |app: &mut Self, ui: &mut egui::Ui| app.co_op_card(ui, mode, named, busy),
                            "Only join people you trust. They can see your IP address, and the host's game can change yours.",
                        ),
                        (
                            &mut |app: &mut Self, ui: &mut egui::Ui| app.solo_card(ui, mode, solo),
                            if pc { "Ctrl+Shift+R restarts the game." } else { "A second player can join on port 2." },
                        ),
                    ], self);
                    self.live_cards(ui, named);
                    let own_server = self.settings.server() != DEFAULT_SERVER;
                    // Down to where it doesn't make the page scroll.
                    let under = PAGE_BOTTOM + if own_server { SERVER_LINE + PANEL_GAP } else { 0.0 };
                    self.news_card(ui, page + view - under);
                    if own_server {
                        ui.spacing_mut().interact_size.y = SERVER_LINE;
                        ui.horizontal(|ui| {
                            let text = format!("Room server: {}", self.settings.server());
                            ui.label(RichText::new(text).color(WEAK));
                            if ui.link("Change").clicked() {
                                self.open_settings(SettingsTab::Online);
                            }
                        });
                    }
                });
            });
    }

    /// What this player plays with, under the page's title, and the way back to the setup.
    fn played_with(&mut self, ui: &mut egui::Ui, game: &GameCheck) {
        const CHANGE: &str = "Change setup";
        let pc = self.settings.play_pc;
        let name = self.settings.name.trim();
        let parts = [
            (!name.is_empty()).then(|| format!("Hi, {name}!")),
            // The logo already names the game.
            crate::game_art::get(ui.ctx()).is_none().then(|| "LEGO Star Wars: The Video Game".into()),
            Some(if pc { "PC, Japanese 1.0" } else { "GameCube, USA" }.into()),
            // Until one is picked it's whatever is plugged in, as in the GameCube game.
            self.device_name().filter(|_| !self.settings.pc_players[0].automatic()),
        ];
        let text = parts.into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
        ui.horizontal(|ui| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let link = ui.painter().layout_no_wrap(CHANGE.into(), font, PINK).size().x;
            let width = ui.available_width() - link - ui.spacing().item_spacing.x;
            ui.scope(|ui| {
                ui.set_max_width(width);
                let hint = format!("{}\n{}", game.status, game.path);
                ui.add(egui::Label::new(RichText::new(text).color(SUBTEXT)).truncate()).on_hover_text(hint);
            });
            if ui.link(CHANGE).clicked() {
                self.setup[usize::from(pc)].editing = true;
            }
        });
    }

    fn co_op_card(&mut self, ui: &mut egui::Ui, mode: RoomMode, named: bool, busy: Option<&str>) {
        let can = named && busy.is_none();
        ui.horizontal(|ui| {
            card_title(ui, "Co-op", &[Face::QuiGon, Face::ObiWan]);
            more_menu(ui, HOST_HERE, &mut self.host_here, &host_hint(self.settings.host_port));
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
            setup::name_field(ui, &mut self.settings.name, width);
        }
        if wide_button(ui, "Open a room", true, can) {
            self.connect(mode, None);
        }
        if self.host_here {
            host_here(ui, &mut self.host_here, self.settings.host_port);
        }
        if code_row(ui, &mut self.join_code, "Partner's code", "Join", can) {
            match normalize_code(&self.join_code) {
                Some(code) => self.connect(mode, Some(code)),
                None => self.error = Some("A room code is four letters.".into()),
            }
        }
    }

    fn solo_card(&mut self, ui: &mut egui::Ui, mode: RoomMode, blocked: Option<&str>) {
        let pc = mode == RoomMode::Pc;
        let idle = self.solo.is_none()
            && !self.pc_starting
            && self.pc_game.is_none()
            && self.playback.is_none()
            && self.pc_playback.is_none();
        ui.horizontal(|ui| {
            card_title(ui, "Solo", &[Face::QuiGon]);
            if !pc && idle {
                more_menu(ui, run_options::DUAL_CORE, &mut self.settings.dual_core, run_options::DUAL_CORE_NOTE);
            }
        });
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
        ui.add_enabled_ui(idle, |ui| self.run_options(ui));
    }

    fn check_game(&mut self, report: Option<&pc_linux::SetupReport>) -> GameCheck {
        let pc = self.settings.play_pc;
        let path = if pc {
            &self.settings.pc_game
        } else {
            &self.settings.disc
        };
        let mut game = GameCheck {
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
                    game.error = Some(UNREADABLE.into());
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
    pub(super) path: String,
    /// The game itself is right, whatever else is missing.
    pub(super) file_ok: bool,
    pub(super) ready: bool,
    pub(super) status: String,
    pub(super) error: Option<String>,
}

/// What is in a card, and the fine print at its bottom.
type CardPart<'a> = (&'a mut dyn FnMut(&mut App, &mut egui::Ui), &'a str);

/// Two cards side by side, the shorter one as tall as the other, with their fine print level.
pub(super) fn even_cards(ui: &mut egui::Ui, id: egui::Id, parts: [CardPart<'_>; 2], app: &mut App) {
    // What each card needed in the last frame.
    let heights = ui.data(|d| d.get_temp::<[f32; 2]>(id)).unwrap_or_default();
    let tallest = heights[0].max(heights[1]);
    let mut now = [0.0; 2];
    panel_columns(ui, |cols| {
        for (i, ((part, fine_print), ui)) in parts.into_iter().zip(cols).enumerate() {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                let top = ui.cursor().top();
                part(app, ui);
                let mut spare = 0.0;
                if !fine_print.is_empty() {
                    spare = tallest - heights[i];
                    ui.add_space(spare);
                    small(ui, fine_print);
                }
                // Without the spare room, or a card could never get shorter again.
                now[i] = ui.min_rect().bottom() - top - spare;
                ui.expand_to_include_y(top + tallest);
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

/// "More…" at the right of a card's title, with a switch that few need. Once it's on, the card shows it instead.
fn more_menu(ui: &mut egui::Ui, text: &str, on: &mut bool, hint: &str) {
    if *on {
        return;
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let more = egui::Button::new(RichText::new("More…").color(WEAK)).frame(false);
        menu_button(ui, more, |ui| menu_switch(ui, text, on, hint));
    });
}

const HOST_HERE: &str = "Host on this computer";

fn host_hint(port: u16) -> String {
    format!(
        "Your partner enters your address as their room server. TCP port {port} must be open to them over the same network, a VPN like Tailscale or port forwarding."
    )
}

fn host_here(ui: &mut egui::Ui, enabled: &mut bool, port: u16) {
    checkbox(ui, enabled, HOST_HERE).on_hover_text(host_hint(port));
    if *enabled && port != podrace_proto::DEFAULT_PORT {
        ui.label(RichText::new(format!("Port {port}")).color(WEAK));
    }
}

pub(super) fn restart_tip(ui: &mut egui::Ui) {
    let tip = "Ctrl+Shift+R restarts the game for both of you.";
    ui.add(egui::Label::new(RichText::new(tip).color(WEAK)).wrap()).on_hover_text("It starts again from the host's saves.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{previews, tests::shape_texts};

    struct Window {
        ctx: egui::Context,
        size: Vec2,
    }

    impl Window {
        fn new(width: f32, height: f32) -> Self {
            let ctx = egui::Context::default();
            style(&ctx);
            Self { ctx, size: Vec2::new(width, height) }
        }

        /// What's on it once it has settled.
        fn show(&self, app: &mut App, mut events: Vec<egui::Event>) -> Vec<(String, Rect)> {
            let mut texts = Vec::new();
            for _ in 0..3 {
                let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, self.size));
                let raw = egui::RawInput { screen_rect, events: std::mem::take(&mut events), ..Default::default() };
                let mut out = self.ctx.run_ui(raw, |ui| app.draw(ui));
                out.textures_delta.clear();
                texts = shape_texts(&out.shapes);
            }
            texts
        }

        fn click(&self, app: &mut App, pos: Pos2) -> Vec<(String, Rect)> {
            let (button, modifiers) = (egui::PointerButton::Primary, Default::default());
            let press = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers };
            self.show(app, vec![egui::Event::PointerMoved(pos), press(true), press(false)])
        }
    }

    fn all(texts: &[(String, Rect)], text: &str) -> Vec<Rect> {
        texts.iter().filter(|(t, _)| t == text).map(|(_, rect)| *rect).collect()
    }

    fn at(texts: &[(String, Rect)], text: &str) -> Rect {
        all(texts, text).first().copied().unwrap_or_else(|| panic!("missing {text}"))
    }

    fn app(dir: &tempfile::TempDir, pc: bool) -> App {
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = pc;
        app.settings.emulator = std::env::current_exe().ok();
        app.news.found = Some(Ok(crate::news::releases(&crate::news::tests::sample(), VERSION, true)));
        app
    }

    #[test]
    fn the_cards_line_up_and_all_fit_a_new_window() {
        for pc in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = app(&dir, pc);
            let solo = if pc { "Ctrl+Shift+R restarts the game." } else { "A second player can join on port 2." };
            let trust = "Only join people you trust. They can see your IP address, and the host's game can change yours.";
            let (join, see) = (
                "Join before the run starts. You need the same version of Podrace.",
                "They see your name and your inputs, never your IP address.",
            );
            for (width, height) in [(820.0, 1100.0), (1000.0, 680.0), (1800.0, 1385.0)] {
                let shown = Window::new(width, height).show(&mut app, vec![]);
                let about = format!("pc={pc} {width}x{height}");
                for (left, right) in [("Co-op", "Solo"), ("Open a room", "Start a run"), ("Watch a run live", "Let people watch")] {
                    assert_eq!(at(&shown, left).top(), at(&shown, right).top(), "{about}: {left}");
                }
                for (left, right) in [(trust, solo), (join, see)] {
                    assert_eq!(at(&shown, left).bottom(), at(&shown, right).bottom(), "{about}: {left}");
                }
                for (above, below) in [("Co-op", "Watch a run live"), ("Solo", "Let people watch")] {
                    assert_eq!(at(&shown, above).left(), at(&shown, below).left(), "{about}: {below}");
                }
                // The news is last, in one line where there's no room for more.
                let link = at(&shown, if height < 700.0 { "Read more" } else { "All versions" });
                assert!(link.top() > at(&shown, see).bottom() && link.bottom() < height - PAGE_BOTTOM, "{about}: {link:?}");
            }
        }
    }

    #[test]
    fn the_line_under_the_title_leaves_room_for_changing_the_setup() {
        for pc in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = app(&dir, pc);
            app.settings.name = "A runner with a very long name".into();
            app.settings.pc_players[0].controller = Some(5);
            let window = Window::new(820.0, 560.0);
            let shown = window.show(&mut app, vec![]);
            let line = shown.iter().find(|(text, _)| text.starts_with("Hi, A runner")).expect("a line about the setup").1;
            let link = at(&shown, "Change setup");
            assert!(line.right() < link.left() && link.right() <= 780.0, "{line:?} {link:?}");
            assert!((line.center().y - link.center().y).abs() < 1.0, "{line:?} {link:?}");
            window.click(&mut app, link.center());
            assert!(app.setup[usize::from(pc)].editing);
        }
    }

    #[test]
    fn a_new_pc_player_can_have_the_menus_in_english() {
        const TICK: &str = "Menus in English";
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(&dir, true);
        (app.settings.setup_gc, app.settings.setup_pc) = (false, false);
        app.setup.iter_mut().for_each(|s| s.finish_controls());
        app.settings.pc_mods = vec!["nametags".into()];
        let window = Window::new(820.0, 680.0);
        for mods in [vec!["nametags", setup::ENGLISH], vec!["nametags"]] {
            let shown = window.show(&mut app, vec![]);
            window.click(&mut app, at(&shown, TICK).center());
            assert_eq!(app.settings.pc_mods, mods);
        }
        let ours = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../pc/mods");
        assert!(ours.join(setup::ENGLISH).is_dir(), "it comes with Podrace");
        app.settings.play_pc = false;
        let shown = window.show(&mut app, vec![]);
        assert!(!all(&shown, "Try it").is_empty() && all(&shown, TICK).is_empty(), "the GameCube game is in English");
    }

    #[test]
    fn dual_core_is_in_the_menu_until_it_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(&dir, false);
        let window = Window::new(1000.0, 680.0);
        let menus = all(&window.show(&mut app, vec![]), "More…");
        assert_eq!(menus.len(), 2, "co-op's and solo's");
        let open = window.click(&mut app, menus[1].center());
        let on = window.click(&mut app, at(&open, "Dual core").center());
        assert!(app.settings.dual_core);
        assert_eq!(all(&on, "More…").len(), 1, "it was all there was in it");
        let off = window.click(&mut app, at(&on, "Dual core").center());
        assert!(!app.settings.dual_core && all(&off, "Dual core").is_empty());
        app.settings.play_pc = true;
        assert_eq!(all(&window.show(&mut app, vec![]), "More…").len(), 1, "the PC game has none");
    }
}
