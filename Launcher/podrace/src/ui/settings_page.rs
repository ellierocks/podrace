//! The Settings page.

use super::pc_display::pc_display_options;
use super::controls_page::segments;
use super::*;
use crate::shortcuts::Place;
use settings::Settings;

const ISSUES_URL: &str = "https://github.com/ellierocks/podrace/issues";
const FIXES_URL: &str = "https://github.com/ellierocks/podrace/blob/main/docs/TROUBLESHOOTING.md";

/// The Settings page's parts, one shown at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    #[default]
    Game,
    Online,
    Podrace,
    /// The emulator's, so only for the GameCube game.
    Advanced,
}

impl SettingsTab {
    fn all(pc: bool) -> &'static [(Self, &'static str)] {
        const ALL: [(SettingsTab, &str); 4] = [
            (SettingsTab::Game, "Game"),
            (SettingsTab::Online, "Online"),
            (SettingsTab::Podrace, "Updates and help"),
            (SettingsTab::Advanced, "Advanced"),
        ];
        if pc { &ALL[..3] } else { &ALL }
    }
}

impl App {
    pub(super) fn open_settings(&mut self, tab: SettingsTab) {
        self.page = Page::Settings;
        self.settings_tab = tab;
    }

    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        let tabs = SettingsTab::all(pc);
        let at = tabs.iter().position(|(tab, _)| *tab == self.settings_tab).unwrap_or(0);
        let tab = tabs[at].0;
        egui::ScrollArea::vertical().id_salt(("settings", pc, at)).auto_shrink([false, false]).show(ui, |ui| {
            page_body(ui, |ui| {
                page_header(
                    ui,
                    "Settings",
                    "Changes apply from the next run.",
                    [Face::Anakin, Face::JarJar],
                );
                self.banners(ui);
                let labels: Vec<_> = tabs.iter().map(|(_, label)| label.to_string()).collect();
                let width = ui.available_width() / tabs.len() as f32;
                if let Some(i) = segments(ui, "settings-tabs", &labels, Some(at), width, true, None) {
                    self.settings_tab = tabs[i].0;
                }
                match tab {
                    SettingsTab::Game => panel(ui, |ui| {
                        if pc {
                            self.pc_display_section(ui);
                        } else {
                            gamecube_settings(ui, &mut self.settings);
                        }
                        streaming_settings(ui, &mut self.settings);
                    }),
                    SettingsTab::Online => panel(ui, |ui| network_settings(ui, &mut self.settings)),
                    SettingsTab::Podrace => {
                        panel(ui, |ui| {
                            let can_check = self.can_check_for_update() && !self.busy_for_update();
                            if updates_section(ui, &mut self.settings, &self.install, self.update.as_ref(), can_check) {
                                self.check_for_update(ui.ctx(), &[]);
                            }
                            self.shortcut_settings(ui);
                        });
                        self.help_card(ui);
                    }
                    SettingsTab::Advanced => self.advanced_settings(ui),
                }
            });
        });
    }

    fn shortcut_settings(&mut self, ui: &mut egui::Ui) {
        let Some(shortcuts) = &self.shortcuts else { return };
        let mut change = None;
        section(ui, |ui| {
            heading(ui, "Shortcuts");
            ui.columns(2, |cols| {
                for (ui, place, label, help) in [
                    (0, Place::Apps, "In the apps menu", "Open Podrace from the menu like your other programs."),
                    (1, Place::Desktop, "On the desktop", "Put a Podrace icon on the desktop."),
                ] {
                    let mut on = shortcuts.has(place);
                    if shortcuts.offers(place) && setting_switch(&mut cols[ui], label, &mut on, help).changed() {
                        change = Some((place, on));
                    }
                }
            });
        });
        if let Some((place, on)) = change {
            // They found it by themselves.
            self.settings.shortcuts_offered = true;
            if let Err(why) = shortcuts.set(place, on) {
                self.error = Some(format!("Couldn't change the shortcut: {why}."));
            }
        }
    }

    fn help_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                heading(ui, "Help");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    if ui.button("Save a report…").on_hover_text(
                        "Save a zip with recent logs, packet counts, versions and settings. Your TURN login is left out.",
                    ).clicked() {
                        self.export_logs();
                    }
                    for (label, url) in [("Report a problem", ISSUES_URL), ("Fix a problem", FIXES_URL)] {
                        if ui.link(label).on_hover_text(url).clicked() {
                            open_url(url);
                        }
                    }
                });
            });
            small(ui, "If something went wrong, save a report and attach it where you ask for help. Nothing is sent by itself.");
        });
    }

    fn advanced_settings(&mut self, ui: &mut egui::Ui) {
        let changed = advanced_changes(&self.settings);
        let note = match changed {
            0 => "Everything here is at its default.".to_string(),
            1 => "1 of these is changed from its default.".into(),
            n => format!("{n} of these are changed from their defaults."),
        };
        ui.label(RichText::new(note).color(if changed > 0 { SUBTEXT } else { WEAK }));
        panel(ui, |ui| {
            section(ui, |ui| advanced_graphics(ui, &mut self.settings));
            section(ui, |ui| advanced_network(ui, &mut self.settings));
            section(ui, |ui| self.emulator_settings(ui));
        });
    }

    fn pc_display_section(&mut self, ui: &mut egui::Ui) {
        let running = self.pc_running(ui.ctx())
            || self.pc_starting
            || self.pc_playback.is_some()
            || self.run.as_ref().is_some_and(|r| r.mode == RoomMode::Pc);
        let guest = self.lobby.as_ref().is_some_and(|l| l.seat != 0);
        let wayland = self.linux_report().is_some_and(|r| r.wayland);
        section(ui, |ui| {
            heading(ui, "Display");
            if running {
                banner_fixed(ui, "Close the game or replay to change these.", ACCENT);
            }
            ui.add_enabled_ui(!running, |ui| {
                let saved = if guest { "Same as the host's game" } else { "Game default" };
                let on = self.settings.pc_wayland;
                pc_display_options(ui, &mut self.settings, saved, wayland, self.wayland_wine.as_ref());
                if self.settings.pc_wayland != on {
                    // Off and on again is another try.
                    self.get_wayland_wine(true);
                }
            });
            pc_volume(ui, &mut self.settings);
            if pc::WINE && pc::prefix_ready(&pc::prefix(&self.dirs.data)) {
                let own = pc::own_wine::kept().then(|| pc::own_wine::current(&self.dirs.data, pc::own_wine::Kind::usual())).flatten();
                let text = match own {
                    Some((version, _)) => Some(format!("Podrace runs the game in a Wine it keeps up to date ({}).", pc::own_wine::name(&version))),
                    None => self.linux_report().and_then(|r| r.wine_version).map(|version| {
                        format!("Podrace runs the game in its own Wine prefix ({version}).")
                    }),
                };
                if let Some(text) = text {
                    ui.label(
                        RichText::new(text)
                            .small()
                            .color(WEAK),
                    );
                }
            }
        });
    }

    fn emulator_settings(&mut self, ui: &mut egui::Ui) {
        let open = self.dolphin_open(ui.ctx());
        // Dolphin shares the emulator data with a GameCube run.
        let busy = self.run.as_ref().is_some_and(|r| r.mode == RoomMode::GameCube)
            || self.solo.is_some()
            || self.playback.is_some()
            || self.lobby.as_ref().is_some_and(|l| l.mode == RoomMode::GameCube && l.ready);
        heading(ui, "Emulator");
        let (mut launch, mut choose) = (false, false);
        let s = &mut self.settings;
        let width = ui.available_width() - FORM_LABEL - FORM_GAP;
        form(ui, "emulator", |ui| {
            row_top(ui, "Emulator path", |ui| {
                ui.set_width(width);
                let found = game::find_emulator(s);
                let path =
                    found.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "Not found".into());
                ui.add(
                    egui::Label::new(RichText::new(path).color(if found.is_some() { TEXT } else { BAD }))
                        .wrap(),
                )
                .on_hover_text("Podrace looks beside the launcher unless you choose a different emulator.");
                ui.horizontal_wrapped(|ui| {
                    choose = ui.button("Choose…").clicked();
                    if s.emulator.is_some() && ui.button("Find automatically").clicked() {
                        s.emulator = None;
                    }
                });
            });
            row(ui, "Debug logs", |ui| {
                checkbox(ui, &mut s.debug_logs, "").on_hover_text(
                    "Log the JIT, warm-up, CPU and connection in detail from the next game. Leave off for runs.",
                );
            });
            row(ui, "Folders", |ui| {
                if ui
                    .button("Emulator data")
                    .on_hover_text("Open the folder with saves and emulator settings.")
                    .clicked()
                {
                    open_path(&self.dirs.user);
                }
                if ui.button("Logs").on_hover_text("Open the emulator logs folder.").clicked() {
                    open_path(&self.dirs.user.join("Logs"));
                }
            });
            row(ui, "Dolphin", |ui| {
                let text = if open { "Podrace Dolphin is open" } else { "Open Podrace Dolphin" };
                launch = ui.add_enabled(!open && !busy, egui::Button::new(text))
                    .on_hover_text("Open Dolphin with Podrace's settings and data. Use the launcher to change options it controls.")
                    .on_disabled_hover_text("Close Dolphin or finish your run and make sure you aren't ready in a room.")
                    .clicked();
            });
        });
        if launch {
            self.open_dolphin();
        }
        if choose {
            self.ask(|| rfd::FileDialog::new().pick_file(), |app, path| app.settings.emulator = Some(path));
        }
    }

    pub(super) fn export_logs(&mut self) {
        let dialog = rfd::FileDialog::new().set_file_name("podrace-report.zip").add_filter("Zip", &["zip"]);
        self.ask(move || dialog.save_file(), |app, path| app.save_logs(&path));
    }

    fn save_logs(&mut self, path: &std::path::Path) {
        match crate::export::write(path, &self.dirs, &self.settings, &self.log) {
            Ok(_) => {
                self.error = None;
                self.notice = Some(format!("Saved the report to {}. Attach it where you ask for help.", path.display()));
            }
            Err(e) => self.error = Some(format!("Couldn't save the report: {e}")),
        }
    }
}

/// Works while the game runs too, so it's never disabled.
pub(super) fn pc_volume(ui: &mut egui::Ui, s: &mut Settings) {
    let mut volume = s.pc_volume.unwrap_or(100);
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        ui.label(RichText::new("Volume").color(WEAK));
        ui.add_space(-6.0);
        ui.spacing_mut().slider_width = ui.available_width() - 88.0;
        let slider = ui.add(egui::Slider::new(&mut volume, 0..=100).suffix("%")).on_hover_text(
            "Effects, music and movies together, also while you play. It's the game's level in your system's \
             volume mixer.",
        );
        if slider.changed() {
            s.pc_volume = Some(volume);
        }
    });
}

pub(super) fn setting_switch(ui: &mut egui::Ui, label: &str, on: &mut bool, help: &str) -> egui::Response {
    checkbox(ui, on, label).on_hover_text(help)
}

/// How far down a checkbox sits to line up with the menu of a `choice` beside it.
pub(super) const CHOICE_LABEL: f32 = 25.0;

pub(super) fn choice<T: PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    options: impl IntoIterator<Item = (T, String)>,
    help: &str,
) {
    let options: Vec<_> = options.into_iter().collect();
    let name = options.iter().find(|(v, _)| v == value).map_or("Custom", |(_, name)| name);
    ui.label(RichText::new(label).color(WEAK)).on_hover_text(help);
    ui.add_space(-6.0);
    egui::ComboBox::from_id_salt(label)
        .selected_text(name)
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            for (v, text) in options {
                ui.selectable_value(value, v, text);
            }
        })
        .response
        .on_hover_text(help);
}

/// Starting the game for OBS's Game Capture and timer, on Linux. One choice of each for both games.
fn streaming_settings(ui: &mut egui::Ui, s: &mut Settings) {
    if !capture::SUPPORTED {
        return;
    }
    section(ui, |ui| {
        heading(ui, "Streaming");
        ui.columns(2, |cols| {
            // Without what it needs it can still be turned off.
            let installed = capture::find_capture().is_some();
            cols[0].add_enabled_ui(installed || s.obs_capture, |ui| {
                setting_switch(
                    ui,
                    "OBS game capture",
                    &mut s.obs_capture,
                    "Start the game and the input display with obs-gamecapture, then add a Game Capture source in OBS \
                     for each and choose its window. For both the GameCube and PC versions.",
                );
            });
            if !installed {
                small(&mut cols[0], "Needs obs-gamecapture. Install obs-vkcapture to use this.");
            }
            let installed = capture::find_mangosplit().is_some();
            cols[1].add_enabled_ui(installed || s.mangosplit, |ui| {
                setting_switch(
                    ui,
                    "MangoSplit timer",
                    &mut s.mangosplit,
                    "Show the LiveSplit One timer from OBS in the game, fullscreen too, and load the splits and \
                     autosplitter you saved for the game you start. For both the GameCube and PC versions.",
                );
            });
            if !installed {
                small(&mut cols[1], "Needs mangosplit-run. Install MangoSplit to use this.");
            } else if s.mangosplit && !s.play_pc && s.backend != "Vulkan" {
                small(&mut cols[1], "The timer shows only with the Vulkan graphics backend.");
            }
        });
    });
}

fn gamecube_settings(ui: &mut egui::Ui, s: &mut Settings) {
    section(ui, |ui| {
        heading(ui, "Display");
        ui.columns(2, |cols| {
            choice(
                &mut cols[0],
                "Graphics backend",
                &mut s.backend,
                settings::backends().iter().map(|(id, name)| (id.to_string(), name.to_string())),
                "Which graphics API the emulator uses. Try another if the picture glitches.",
            );
            choice(
                &mut cols[1],
                "Internal resolution",
                &mut s.resolution,
                (1..=6u8).map(|n| (n, format!("{n}×  ({}p)", 480 * u32::from(n)))),
                "1× is the original 640 × 480. Higher resolutions look sharper and use more GPU power.",
            );
            choice(
                &mut cols[0],
                "Aspect ratio",
                &mut s.aspect,
                [
                    (0, "Auto".into()),
                    (1, "Force 16:9".into()),
                    (2, "Force 4:3".into()),
                    (3, "Stretch to window".into()),
                ],
                "Keep the game's aspect ratio, force a shape or fill the window.",
            );
            choice(
                &mut cols[1],
                "Anti-aliasing",
                &mut s.msaa,
                [(1, "Off".into()), (2, "2× MSAA".into()), (4, "4× MSAA".into()), (8, "8× MSAA".into())],
                "Smooth jagged edges. More samples take more GPU power.",
            );
            choice(
                &mut cols[0],
                "Texture filtering",
                &mut s.anisotropy,
                [
                    (-1, "Game default".into()),
                    (1, "2× anisotropic".into()),
                    (2, "4× anisotropic".into()),
                    (3, "8× anisotropic".into()),
                    (4, "16× anisotropic".into()),
                ],
                "Anisotropic filtering keeps surfaces sharp when seen at an angle.",
            );
            cols[1].add_space(CHOICE_LABEL);
            setting_switch(
                &mut cols[1],
                "Fullscreen",
                &mut s.fullscreen,
                if cfg!(windows) {
                    "Start in fullscreen. Alt+Enter or F11 switches while playing."
                } else {
                    "Start in fullscreen. Alt+Enter switches while playing."
                },
            );
        });
    });
    section(ui, |ui| {
        heading(ui, "On screen");
        setting_switch(ui, "On-screen messages", &mut s.osd,
            "Show emulator messages over the game, including connection status.");
        small(ui, "To see your frame rate and ping, turn on Frame rate and ping on the Mods page.");
    });
    section(ui, |ui| {
        heading(ui, "Sound and input");
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.label(RichText::new("Volume").color(WEAK));
            ui.add_space(-6.0);
            ui.spacing_mut().slider_width = ui.available_width() - 88.0;
            ui.add(egui::Slider::new(&mut s.volume, 0..=100).suffix("%"))
                .on_hover_text("Slide to zero to mute.");
            setting_switch(
                &mut cols[1],
                "Background input",
                &mut s.background_input,
                "Keep reading the controller while another window, like your stream or chat, is in front.",
            );
            cols[1].add_space(-8.0);
            cols[1].horizontal(|ui| {
                // Under the checkbox's label.
                ui.spacing_mut().interact_size.y = 16.0;
                ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new("Keep playing when you switch windows.").small().color(WEAK));
            });
        });
    });
}

pub(super) fn network_settings(ui: &mut egui::Ui, s: &mut Settings) {
    section(ui, |ui| {
        heading(ui, "Rooms");
        let width = ui.available_width() - FORM_LABEL - FORM_GAP;
        form(ui, "rooms", |ui| {
            row(ui, "Room server", |ui| {
                ui.add(egui::TextEdit::singleline(&mut s.server).hint_text(DEFAULT_SERVER).desired_width(width - 12.0))
                    .on_hover_text("Leave blank for Podrace's free server or enter an address like podrace.example.org or 203.0.113.5.");
            });
            row(ui, "Hosting port", |ui| {
                ui.add(egui::DragValue::new(&mut s.host_port).range(1024..=65535))
                    .on_hover_text("The port for rooms hosted on this computer.");
            });
        });
    });
    if !s.play_pc {
        section(ui, |ui| {
            heading(ui, "Sharing");
            let mut on = s.share_shaders == Some(true);
            if setting_switch(ui, "Share shaders", &mut on,
                "You get the shared shaders before each run either way.",
            ).changed() {
                s.share_shaders = Some(on);
            }
            small(ui, "After a run, sends the list of shaders your game compiled, so other runners' games stutter less. It holds no names, saves or inputs.");
        });
    }
}

/// True when the player asks for a check now.
pub(super) fn updates_section(
    ui: &mut egui::Ui,
    s: &mut Settings,
    install: &update::Install,
    status: Option<&update::Status>,
    can_check: bool,
) -> bool {
    section(ui, |ui| {
        heading(ui, "Updates");
        ui.columns(2, |cols| {
            setting_switch(&mut cols[0], "Check for updates", &mut s.check_updates,
                "Check GitHub and download updates when Podrace opens. Install them when you restart or close Podrace.");
            cols[1].add_enabled_ui(s.check_updates, |ui| {
                setting_switch(ui, "Beta releases", &mut s.beta_updates,
                    "Get new builds before the stable release. Both players need the same co-op version. Turning this off keeps your beta until a newer stable release is out.");
            });
        });
        if let update::Install::Manual(why) = install {
            ui.label(RichText::new(format!("This copy only links new releases: {why}.")).small().color(WEAK));
        }
        ui.horizontal(|ui| {
            use update::Status;
            let failed = matches!(status, Some(Status::CheckFailed(_)));
            let label = if failed { "Try again" } else { "Check now" };
            let check = ui
                .add_enabled(can_check, egui::Button::new(label))
                .on_disabled_hover_text("Podrace is checking or updating already, or a game is open.")
                .clicked();
            let (text, color) = match status {
                None => return check,
                Some(Status::Checking) => ("Checking…".into(), WEAK),
                Some(Status::UpToDate) => (format!("Podrace {VERSION} is the newest version."), WEAK),
                Some(Status::CheckFailed(_)) => ("Couldn't check for updates.".into(), ACCENT),
                Some(Status::Downloading(version)) => (format!("Downloading Podrace {version}…"), WEAK),
                Some(Status::Ready(ready)) => {
                    (format!("Podrace {} installs when you close Podrace.", ready.version), GOOD)
                }
                Some(Status::Manual(release)) => (format!("Podrace {} is out.", release.version), GOOD),
                Some(Status::Failed(_)) => ("The update couldn't be installed.".into(), BAD),
            };
            let shown = ui.label(RichText::new(text).color(color));
            if let Some(Status::CheckFailed(why) | Status::Failed(why)) = status {
                shown.on_hover_text(why);
            }
            check
        })
        .inner
    })
}

fn advanced_changes(s: &Settings) -> usize {
    let d = Settings::default();
    [
        s.stun != d.stun,
        s.turn != d.turn,
        s.turn_user != d.turn_user,
        s.turn_pass != d.turn_pass,
        s.shader_mode != d.shader_mode,
        s.gpu_texture_decoding != d.gpu_texture_decoding,
        s.cpu_cull != d.cpu_cull,
        s.backend_multithreading != d.backend_multithreading,
        s.emulator != d.emulator,
        s.debug_logs != d.debug_logs,
    ]
    .into_iter()
    .filter(|&changed| changed)
    .count()
}

const FORM_LABEL: f32 = 180.0;
const FORM_GAP: f32 = 16.0;

fn form(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id).num_columns(2).min_col_width(FORM_LABEL).spacing([FORM_GAP, 10.0]).show(ui, add);
}

fn advanced_graphics(ui: &mut egui::Ui, s: &mut Settings) {
    heading(ui, "Graphics");
    form(ui, "graphics", |ui| {
        row(ui, "Shader mode", |ui| {
            combo(ui, "shader_mode", &mut s.shader_mode, vec![
                ("async_uber".into(), "Hybrid ubershaders".into()),
                ("async_skip".into(), "Skip drawing".into()),
            ]).on_hover_text("Hybrid ubershaders are recommended. Skip drawing is lighter on slow GPUs but can hide objects while shaders compile.");
        });
        row(ui, "GPU texture decoding", |ui| {
            checkbox(ui, &mut s.gpu_texture_decoding, "")
                .on_hover_text("Decode GameCube textures on the graphics card instead of the CPU.");
        });
        row(ui, "CPU culling", |ui| {
            checkbox(ui, &mut s.cpu_cull, "")
                .on_hover_text("Skip off-screen draws before sending them to the graphics card.");
        });
        row(ui, "Backend multithreading", |ui| {
            checkbox(ui, &mut s.backend_multithreading, "")
                .on_hover_text("Record graphics commands on a worker thread with Vulkan.");
        });
    });
}

fn advanced_network(ui: &mut egui::Ui, s: &mut Settings) {
    heading(ui, "Connection");
    let width = ui.available_width() - FORM_LABEL - FORM_GAP;
    form(ui, "connection", |ui| {
        for (label, value, help, password) in [
            ("STUN server", &mut s.stun, "The server that helps your partner reach you directly.", false),
            (
                "TURN relay",
                &mut s.turn,
                "Optional relay for connections that can't go direct. Enter host:port.",
                false,
            ),
            ("TURN user", &mut s.turn_user, "Username for your TURN relay.", false),
            ("TURN password", &mut s.turn_pass, "Password for your TURN relay.", true),
        ] {
            row(ui, label, |ui| {
                ui.add(egui::TextEdit::singleline(value).password(password).desired_width(width - 12.0))
                    .on_hover_text(help);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::rendered_text;

    #[test]
    fn advanced_counts_only_its_own_changes() {
        let mut s = Settings::default();
        assert_eq!(advanced_changes(&s), 0);
        s.server = "example.org".into();
        s.host_port += 1;
        s.debug_logs = true;
        s.cpu_cull = !s.cpu_cull;
        s.turn_pass = "example".into();
        assert_eq!(advanced_changes(&s), 3);
    }

    #[test]
    fn each_tab_has_its_games_settings() {
        use SettingsTab::*;
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            let mut shown = |tab| {
                app.settings_tab = tab;
                rendered_text(680.0, 1600.0, |ui| app.settings_page(ui))
            };
            let tabs = [shown(Game), shown(Online), shown(Podrace), shown(Advanced)];
            // Only the tab named has the setting, or none does.
            let only = |label: &str, tab: Option<SettingsTab>| {
                for (texts, at) in tabs.iter().zip([Game, Online, Podrace, Advanced]) {
                    // The PC game has no Advanced, so it shows Game.
                    let at = if pc && at == Advanced { Game } else { at };
                    assert_eq!(texts.iter().any(|(t, _)| t == label), Some(at) == tab, "{label} in {at:?}, PC={pc}");
                }
            };
            only("Display", Some(Game));
            only("Display mode", pc.then_some(Game));
            for label in ["On-screen messages", "Background input"] {
                only(label, (!pc).then_some(Game));
            }
            for label in ["OBS game capture", "MangoSplit timer"] {
                only(label, capture::SUPPORTED.then_some(Game));
            }
            only("Room server", Some(Online));
            only("Hosting port", Some(Online));
            only("Share shaders", (!pc).then_some(Online));
            only("Check for updates", Some(Podrace));
            only("Save a report…", Some(Podrace));
            for label in ["TURN relay", "Debug logs", "Shader mode"] {
                only(label, (!pc).then_some(Advanced));
            }
            for label in ["Save replays", "Player names", "Dual core", "Pause rollback on drop-out"] {
                only(label, None);
            }
        }
    }
}
