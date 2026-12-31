//! The small window of a second Podrace.

use super::*;

pub(crate) const ALREADY_OPEN_SIZE: [f32; 2] = [440.0, 190.0];

/// True when the player closes it.
pub(crate) fn already_open(ui: &mut egui::Ui) -> bool {
    ui.painter().rect_filled(ui.max_rect(), 0.0, BG);
    egui::Frame::new().inner_margin(24.0).show(ui, |ui| {
        ui.label(RichText::new("Podrace is already open").font(display(24.0)).color(TEXT));
        ui.add_space(4.0);
        ui.label("Use the window that's open. If you just closed it, Podrace opens again by itself in a moment.");
        ui.add_space(10.0);
        wide_button(ui, "OK", true, true)
    }).inner || ui.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter))
}
