//! The window: Nunito for body text and the game's own lettering for the menu, titles, headings and times.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, Vec2,
};
use podrace_proto::{normalize_code, ClientMsg};

use crate::art;
use crate::capture;
use crate::codes::{self, Code};
use crate::game_art::Face;
use crate::settings::{self, DEFAULT_SERVER};
use crate::{
    adapter, controls, describe_path, disc, game, open_path, open_url, pc, pc_linux, pc_replays,
    replays, update, App, Page, RoomMode, VERSION,
};

mod already_open;
mod backdrop;
mod controls_page;
mod dialogs;
mod input_window_card;
mod gecko_codes;
mod lead;
mod live;
mod mod_options_menu;
mod mods_page;
mod news_page;
mod pc_display;
mod play;
mod replays_page;
mod room;
mod run_options;
mod settings_page;
mod setup;
mod shell;
mod splits;
mod gc_stick;
mod stick_card;
mod theme;
mod widgets;
mod wii_guide;
#[cfg(test)]
pub(crate) mod previews;
#[cfg(test)]
mod tests;

use backdrop::{about_line, band, face, logo_band, FULL_UV};
#[cfg(test)]
use controls_page::*;
#[cfg(test)]
use replays_page::*;
use settings_page::*;
use theme::*;
use replays_page::RunCard;
use widgets::*;
pub(crate) use already_open::{already_open, ALREADY_OPEN_SIZE};
pub use controls_page::PcBinding;
pub(crate) use dialogs::Asked;
pub(crate) use news_page::News;
pub(crate) use settings_page::SettingsTab;
pub use theme::style;
pub(crate) use replays_page::{ReplayFilter, ReplaysShown};
pub(crate) use setup::Setup;

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.events_rx.try_recv() {
            self.handle(event);
        }
        self.follow_dialog();
        self.reconnect_room(ctx);
        self.time_partner(ctx);
        self.drive_live();
        self.run_checks();
        self.follow_video(ctx);
        self.prepare_pc_replays();
        self.maybe_fetch_shaders();
        self.prepare_shaders(ctx);
        if self.busy_for_update() {
            self.wine_sharing = None;
        }
        self.hold_wine(ctx);
        self.pack_old_pc_replays();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let games = (self.settings.pc_game.clone(), self.settings.disc.clone());
        crate::game_art::update(ui.ctx(), games);
        self.draw(ui);
        // A mod's options follow a slider or each letter of a text, which the room only needs the end of.
        let options = |s: &settings::Settings| (s.gc_mod_options.clone(), s.pc_mod_options.clone());
        let busy = ui.input(|i| i.pointer.any_down()) || ui.ctx().text_edit_focused();
        if self.settings != self.saved && !(busy && options(&self.settings) != options(&self.saved)) {
            self.save_settings();
            self.sync_host_room_settings();
            self.tell_mods();
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.check = None;
        self.video = None;
        self.shader_prep = None;
        // Only what changed here since it was last saved.
        self.save_settings();
        self.save_codes();
        if let Some(run) = &mut self.run {
            run.stop("the other player closed Podrace");
        }
        if let Some(playback) = &self.playback {
            playback.game.kill();
        }
        if let Some(playback) = &mut self.pc_playback {
            playback.stopping = true;
            if let Some(game) = &playback.game {
                game.stop("closed");
            }
        }
        if let Some(solo) = &self.solo {
            solo.game.kill();
        }
        self.sharing = None;
        if let Some(watching) = &self.watching {
            watching.stop();
        }
        crate::pc::registry::allow_saves();
        self.update_on_exit();
    }
}

impl App {
    /// The whole window: the sidebar, then the open page for the picked game.
    fn draw(&mut self, ui: &mut egui::Ui) {
        // A room is for one game, so the pages stay on it until you leave.
        if let Some(lobby) = &self.lobby {
            self.settings.play_pc = lobby.mode == RoomMode::Pc;
        }
        if self.mods(self.shown_game()).found.is_none() {
            self.load_mods(self.shown_game());
        }
        ui.painter().add(backdrop::starfield(ui.max_rect()));
        // A file dialog is open beside the window: wait for it, as a window does behind its own dialog.
        if self.asked.is_some() {
            ui.disable();
        }
        egui::Panel::left("nav")
            .exact_size(212.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(Margin {
                left: 14,
                right: 14,
                top: 14,
                bottom: PAGE_BOTTOM as i8,
            }))
            .show(ui, |ui| {
                let (before, game) = (self.page, self.shown_game());
                self.sidebar(ui);
                let opened = self.page == Page::Play && before != Page::Play;
                let (now, switched) = (self.shown_game(), self.shown_game() != game);
                if self.page == Page::Mods && (before != Page::Mods || switched) {
                    self.load_mods(now);
                    let list = self.mods_mut(now);
                    (list.adding, list.removing) = (None, None);
                }
                if before == Page::Mods && (self.page != Page::Mods || switched) {
                    self.notice = None;
                }
                if opened || ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
                    self.recheck_pc_install();
                }
            });
        self.pc_controls_shown = false;
        self.gc_sticks_shown = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                match self.page {
                    Page::Play => self.play_page(ui),
                    Page::Mods => self.mods_page(ui),
                    Page::Replays => self.replays_page(ui),
                    Page::Settings => self.settings_page(ui),
                    Page::Controls => self.controls_page(ui),
                    Page::News => self.news_page(ui),
                }
            });
        if let Some(inputs) = &self.inputs {
            inputs.set_volume(self.settings.pc_volume.filter(|_| self.settings.play_pc));
        }
        if !self.pc_controls_shown {
            self.pc_pads = None;
            self.pc_binding = None;
            self.pc_rolling = None;
        }
        if !self.gc_sticks_shown {
            self.gc_sticks = None;
            self.gc_rolling = None;
        }
    }
}
