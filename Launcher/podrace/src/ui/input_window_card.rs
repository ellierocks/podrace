//! The input window's part of the Controls page: what it looks like, live, and its options.

use super::settings_page::choice;
use super::*;
use crate::input_window::{Look, Options, Players, LOOKS};
use crate::pad_art::Art;

impl App {
    pub(super) fn input_window_card(&mut self, ui: &mut egui::Ui) {
        let Some(inputs) = &self.inputs else { return };
        if let Some(place) = inputs.moved() {
            self.settings.input_window.place = Some(place);
        }
        let before = self.settings.input_window.clone();
        let capture = self.settings.obs_capture && crate::capture::find_capture().is_some();
        let options = &mut self.settings.input_window;
        let open = inputs.open();
        let mut press = false;
        let (art, moving) = self.input_preview.get_or_insert_with(|| (Art::new(ui.ctx()), Default::default()));
        let now = std::time::Instant::now();
        moving.set(inputs.held(), now);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            heading(ui, "Input display");
            small(ui, "A small window that shows what each player holds, in play, in replays and while you watch live.");
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 96.0), Sense::hover());
            let [r, g, b] = options.back;
            ui.painter().rect_filled(rect, ROUND, Color32::from_rgb(r, g, b));
            moving.draw(ui, rect.shrink(4.0), options, art, now);
            if ui.is_rect_visible(rect) {
                // A game sends it 60 times a second. A page has time for half of those.
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            }
            choices(ui, options);
            press = ui
                .button(if open { "Close window" } else { "Open window" })
                .on_hover_text(if capture {
                    "Drag the window anywhere. In OBS, add a Game Capture and choose podrace-input-display in it."
                } else {
                    "Drag the window anywhere. In OBS, add it as a Window Capture."
                })
                .clicked();
        });
        let options = self.settings.input_window.clone();
        if press && open {
            inputs.close();
        } else if press {
            if let Err(e) = inputs.show(&options, capture, self.wake.clone()) {
                self.error = Some(format!("Couldn't open the input display: {e}"));
            }
        } else if options != before {
            inputs.tell(&options);
        }
    }
}

fn choices(ui: &mut egui::Ui, options: &mut Options) {
    ui.columns(2, |cols| {
        choice(
            &mut cols[0],
            "Style",
            &mut options.look,
            LOOKS.map(|(look, name)| (look, name.to_owned())),
            "Podrace's is the Input display mod's. The others show the same buttons as they are on that controller, \
             whatever you play on.",
        );
        let players = [(Players::One, "Player 1"), (Players::Two, "Player 2"), (Players::Both, "Both")];
        choice(
            &mut cols[1],
            "Players",
            &mut options.players,
            players.map(|(who, name)| (who, name.to_owned())),
            "In a room, Player 1 is the host.",
        );
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Size").color(WEAK));
        ui.spacing_mut().slider_width = 130.0;
        ui.add(egui::Slider::new(&mut options.size, Options::SIZES).step_by(10.0).suffix("%"));
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Background").color(WEAK));
        ui.spacing_mut().interact_size.y = 24.0;
        ui.color_edit_button_srgb(&mut options.back)
            .on_hover_text("To see the game behind it in OBS, pick a colour that isn't in it and add a Color Key filter.");
    });
    let shoulders = if options.look == Look::Keyboard { "Free Play keys" } else { "L and R" };
    checkbox(ui, &mut options.shoulders, shoulders).on_hover_text("They change character in Free Play.");
    if matches!(options.look, Look::Podrace | Look::Xbox | Look::PlayStation) {
        checkbox(ui, &mut options.labels, "Button labels");
    }
    let top = checkbox(ui, &mut options.on_top, "Always on top");
    if cfg!(target_os = "linux") {
        top.on_hover_text("Wayland desktops leave this to you: use their own window menu or rules.");
    }
}
