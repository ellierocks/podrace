//! The sidebar and the banners every page shows.

use super::*;
use crate::shortcuts::Place;

const SPEEDRUN_URL: &str = "https://www.speedrun.com/lsw";
const GUIDES_URL: &str = "https://www.speedrun.com/lsw/guides";
const KOFI_URL: &str = "https://ko-fi.com/elletrees";
/// Who has given the most on Ko-fi, in order.
const SUPPORTERS: [&str; 3] = ["V V", "Zulice", "Oddball"];

impl App {
    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| game_text(ui, "Podrace", 42.0, 0.0, ACCENT));
        ui.add_space(4.0);
        self.game_switch(ui);
        ui.add_space(14.0);

        let play = if self.pc_starting || self.pc_game.is_some() || self.run.is_some() {
            Some("playing".to_string())
        } else {
            // The room's code, to read out from any page.
            self.lobby.as_ref().map(|l| l.code.clone().unwrap_or_else(|| "connecting".into()))
        };
        let replays = (self.playback.is_some() || self.pc_playback.is_some())
            .then(|| "playing".to_string());
        let mods = self.mods_on().len();
        let on = |n: usize| (n > 0).then(|| format!("{n} on"));
        let pages = [
            (Page::Play, "Play", play),
            (Page::Replays, "Replays", replays),
            (Page::Mods, "Mods", on(mods)),
            (Page::Controls, "Controls", None),
            (Page::Settings, "Settings", None),
        ];
        ui.spacing_mut().item_spacing.y = 0.0;
        for (page, label, badge) in pages {
            if nav_item(ui, label, self.page == page, badge.as_deref()).clicked() {
                self.page = page;
            }
        }

        ui.add_space(14.0);
        let links = [("Leaderboards", SPEEDRUN_URL), ("Rules and guides", GUIDES_URL), ("Donate on Ko-fi", KOFI_URL)];
        for (label, url) in links {
            if sidebar_link(ui, label).on_hover_text(url).clicked() {
                open_url(url);
            }
        }

        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.spacing_mut().interact_size.y = 18.0;
            if version_line(ui, self.news_unread(), self.page == Page::News).clicked() {
                self.open_news();
            }
            self.update_line(ui);
            ui.add_space(3.0);
            if let Some(l) = self.lobby.as_ref().filter(|l| l.offline) {
                let text = if l.reconnect.is_some() { "Reconnecting…" } else { "Room server lost" };
                status_line(ui, false, text);
            }
            // Play says what's ready. This is for the other pages, when something isn't.
            if let (false, text) = self.game_status() {
                status_line(ui, false, &text);
            }
            // Last, so that it gives way to the lines above in a small window. The studs rest while a game
            // runs, which needs the machine, and while another window is in use.
            ui.add_space(8.0);
            let turning = ui.input(|i| i.focused) && self.video.is_none() && !self.in_game();
            supporters(ui, &SUPPORTERS, turning);
        });
    }

    /// Whether the picked game's files are ready, in a few words.
    pub(super) fn game_status(&mut self) -> (bool, String) {
        if self.settings.play_pc {
            return match self.pc_install() {
                Some(Ok(_)) => (true, "PC folder ready".into()),
                Some(Err(_)) => (false, "Can't use this PC game".into()),
                None => (false, "No PC game chosen".into()),
            };
        }
        match &self.disc_id {
            Some(id) if id.game == disc::LSW1 => (true, format!("Disc ready, rev {}", id.revision)),
            Some(_) => (false, "Wrong disc".into()),
            None => (false, "No disc chosen".into()),
        }
    }

    /// Which game every page is about. A room holds it to the room's game.
    pub(super) fn game_switch(&mut self, ui: &mut egui::Ui) {
        let enabled = self.lobby.is_none();
        if segmented_switch(
            ui,
            "sidebar_game_switch",
            &mut self.settings.play_pc,
            "GameCube",
            "PC",
            enabled,
            "Leave the room to switch games.",
        ) {
            self.confirm_delete = None;
            self.confirm_states = None;
            self.start_from = None;
        }
    }

    /// A newer release, above the version: its download, or a button to put it in. Compatible
    /// launcher-only hotfixes (`ready.silent`) stay quiet here and apply automatically on close.
    pub(super) fn update_line(&mut self, ui: &mut egui::Ui) {
        let Some(status) = self.update.clone() else {
            return;
        };
        if matches!(&status, update::Status::Ready(ready) if ready.silent) {
            return;
        }
        match status {
            // Settings shows these.
            update::Status::Checking | update::Status::UpToDate => {}
            update::Status::CheckFailed(error) => {
                let busy = self.busy_for_update();
                let again = egui::Button::new(RichText::new("Try again").size(13.0))
                    .min_size(Vec2::new(ui.available_width(), 30.0));
                if ui
                    .add_enabled(!busy, again)
                    .on_disabled_hover_text("Close the game first.")
                    .clicked()
                {
                    self.check_for_update(ui.ctx(), &[]);
                }
                status_line(ui, false, "Couldn't check for updates").on_hover_text(error);
            }
            update::Status::Downloading(version) => {
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.spinner();
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Downloading {version}"))
                                .small()
                                .color(WEAK),
                        )
                        .truncate(),
                    );
                });
            }
            update::Status::Ready(ready) => {
                let busy = self.busy_for_update();
                let btn = egui::Button::new(
                    RichText::new(format!("Restart for {}", ready.version))
                        .size(13.0)
                        .color(if busy { WEAK } else { ACCENT }),
                )
                .stroke(Stroke::new(1.0, ACCENT))
                .min_size(Vec2::new(ui.available_width(), 30.0));
                let clicked = ui
                    .add_enabled(!busy, btn)
                    .on_hover_text(format!("Install Podrace {} and open it again.", ready.version))
                    .on_disabled_hover_text(format!(
                        "Podrace {} installs when you close Podrace, or here once the game is closed.",
                        ready.version
                    ))
                    .clicked();
                if clicked {
                    self.restart_to_update(ui.ctx());
                }
            }
            update::Status::Manual(release) => {
                let btn = egui::Button::new(
                    RichText::new(format!("Get Podrace {}", release.version))
                        .size(13.0)
                        .color(ACCENT),
                )
                .stroke(Stroke::new(1.0, ACCENT))
                .min_size(Vec2::new(ui.available_width(), 30.0));
                let clicked = ui
                    .add(btn)
                    .on_hover_text("Open the release's page to download it.")
                    .clicked();
                if clicked {
                    open_url(&release.page);
                }
            }
            update::Status::Failed(error) => {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Update failed").small().color(BAD))
                        .on_hover_text(error);
                });
            }
        }
    }

    /// The error and notice above a page's content, each dismissible.
    pub(super) fn banners(&mut self, ui: &mut egui::Ui) {
        if let Some(error) = &self.error {
            if banner(ui, error, BAD) {
                self.error = None;
            }
        }
        if let Some(notice) = &self.notice {
            if banner(ui, notice, GOOD) {
                self.notice = None;
            }
        }
        if self.ask_share_shaders && self.settings.share_shaders.is_none() {
            let mut choice = None;
            banner_frame(ACCENT).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    egui::Label::new(RichText::new("Share your shaders?").strong().color(TEXT)).wrap(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Podrace can send the list of shaders your game compiled, so other \
                             runners' games compile them before a run instead of stuttering \
                             mid-run. It holds no names, saves or inputs. You can change this in \
                             Settings.",
                        )
                        .color(WEAK),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let share = egui::Button::new(RichText::new("Share").color(INK))
                        .fill(BOOTH)
                        .stroke(Stroke::NONE);
                    if ui.add(share).clicked() {
                        choice = Some(true);
                    }
                    if ui.button("Don't share").clicked() {
                        choice = Some(false);
                    }
                });
            });
            if let Some(share) = choice {
                self.settings.share_shaders = Some(share);
                self.ask_share_shaders = false;
                if share {
                    self.share_shaders_now();
                }
            }
        }
    }

    /// Asks once, while they set up, whether to add Podrace to the apps menu and the desktop.
    pub(super) fn offer_shortcuts(&mut self, ui: &mut egui::Ui) {
        let Some(shortcuts) = &self.shortcuts else { return };
        if self.settings.shortcuts_offered || shortcuts.has(Place::Apps) {
            return;
        }
        let mut choice = None;
        banner_frame(ACCENT).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Add Podrace to your apps?").strong().color(TEXT));
            let text = "Then you can open it from the menu like your other programs. You can change this in Settings.";
            ui.add(egui::Label::new(RichText::new(text).color(WEAK)).wrap());
            if shortcuts.offers(Place::Desktop) {
                checkbox(ui, &mut self.desktop_too, "Also put an icon on the desktop");
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let add = egui::Button::new(RichText::new("Add").color(INK)).fill(BOOTH).stroke(Stroke::NONE);
                if ui.add(add).clicked() {
                    choice = Some(true);
                }
                if ui.button("Not now").clicked() {
                    choice = Some(false);
                }
            });
        });
        let Some(add) = choice else { return };
        self.settings.shortcuts_offered = true;
        if !add {
            return;
        }
        let mut done = shortcuts.set(Place::Apps, true);
        if self.desktop_too && shortcuts.offers(Place::Desktop) {
            done = done.and(shortcuts.set(Place::Desktop, true));
        }
        if let Err(why) = done {
            self.error = Some(format!("Couldn't add the shortcut: {why}."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_fits_at_minimum_height_with_update_and_badges() {
        let dir = std::env::temp_dir().join(format!("podrace-sidebar-test-{}", std::process::id()));
        let dirs = settings::Dirs {
            config: dir.join("config"),
            data: dir.join("data"),
            user: dir.join("data/User"),
        };
        let mut codes = codes::Codes::default();
        codes.add(vec![
            Code {
                name: "A".into(),
                lines: "04123456 00000063".into(),
                enabled: true,
                ..Code::default()
            },
            Code {
                name: "B".into(),
                lines: "04123458 00000063".into(),
                enabled: true,
                ..Code::default()
            },
        ]);
        let mut app = App::assemble(
            dirs,
            settings::Settings::default(),
            codes,
            Some(disc::DiscId { game: disc::LSW1.into(), revision: 1 }),
            update::Install::Zip("/nowhere".into()),
            std::sync::mpsc::channel(),
            egui::Context::default(),
        );
        app.update = Some(update::Status::Ready(update::Ready {
            version: "0.8.1".into(),
            staged: std::path::PathBuf::from("/tmp/stage"),
            in_place: true,
            silent: false,
        }));
        let ctx = egui::Context::default();
        style(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(820.0, 560.0))),
            ..Default::default()
        };
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        let mut texts = Vec::new();
        fn collect(shape: &egui::epaint::Shape, texts: &mut Vec<(String, Rect)>) {
            match shape {
                egui::epaint::Shape::Text(t) => texts.push((
                    // Text that was cut short isn't found below.
                    format!("{}{}", t.galley.text(), if t.galley.elided { "…" } else { "" }),
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| collect(s, texts)),
                _ => {}
            }
        }
        for clipped in &shapes {
            collect(&clipped.shape, &mut texts);
        }
        let find = |label: &str| {
            texts
                .iter()
                .find(|(t, r)| t == label && r.left() < 212.0)
                .unwrap_or_else(|| panic!("missing sidebar label {label:?}"))
                .1
        };
        let play = find("Play");
        let replays = find("Replays");
        let mods = find("Mods");
        assert!(!texts.iter().any(|(t, _)| t == "Gecko codes"), "they are on the Mods page");
        let code_badge = find("3 on");
        let controls = find("Controls");
        let settings = find("Settings");
        let donate = find("Donate on Ko-fi");
        assert!(!texts.iter().any(|(t, r)| t.starts_with("Disc ready") && r.left() < 212.0));
        let update_btn = find("Restart for 0.8.1");
        // In one line, since a list doesn't fit here.
        let supporters = find("Thanks to V V, Zulice, Oddball");
        let version = find(&format!("Podrace {VERSION}"));

        // Required nav order: Play, Replays, Mods, Controls, Settings.
        assert!(play.top() < replays.top());
        assert!(replays.top() < mods.top());
        assert!(mods.top() < controls.top());
        assert!(controls.top() < settings.top());
        // What a page has going on is under its name.
        assert!(code_badge.center().y > mods.center().y && code_badge.bottom() <= controls.top() + 4.0);
        assert!((code_badge.center().x - mods.center().x).abs() < 1.5);

        // The links, the supporters and the update block must not collide at 820x560.
        assert!(donate.bottom() + 6.0 < supporters.top(), "donate={donate:?} supporters={supporters:?}");
        assert!(supporters.bottom() + 6.0 < update_btn.top(), "supporters={supporters:?} update={update_btn:?}");
        assert!(update_btn.bottom() < version.top());
        assert!(version.bottom() <= 560.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_studs_rest_while_a_game_runs_or_another_window_is_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::ui::previews::app(dir.path(), true);
        let ctx = egui::Context::default();
        style(&ctx);
        crate::game_art::load_blank(&ctx);
        let mut now = 0.0;
        // How long the window goes without drawing, once it has settled.
        let mut waits = |app: &mut App, focused: bool| {
            let mut wait = std::time::Duration::ZERO;
            for _ in 0..6 {
                now += 1.2;
                let raw = egui::RawInput {
                    time: Some(now),
                    focused,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 680.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| app.draw(ui));
                out.textures_delta.clear();
                wait = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            }
            wait.as_secs_f64()
        };
        assert!(waits(&mut app, true) < 0.04);
        assert!(waits(&mut app, false) > 0.5);
        assert!(waits(&mut app, true) < 0.04);
        app.pc_starting = true;
        assert!(waits(&mut app, true) > 0.5);
    }
}
