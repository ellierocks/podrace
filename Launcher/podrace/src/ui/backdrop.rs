//! The sky behind the whole window, and the top of every page: its title beside the game's own art
//! (game_art.rs). The menu, the titles and the panels all sit on the one sky, as the game's menus do on
//! its scenes, so nothing frames the page.

use eframe::egui::epaint::Shape;

use super::*;
use crate::game_art::{self, Face};

/// The space above the first thing on a page.
pub(super) const PAGE_TOP: f32 = 18.0;

/// The logo's place in its texture, which is squashed sideways to fit a power of two.
const LOGO_UV: Rect = Rect {
    min: Pos2::new(0.024, 0.045),
    max: Pos2::new(0.968, 0.915),
};
const LOGO_ASPECT: f32 = 2.63;
/// All of a texture.
pub(super) const FULL_UV: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

/// The top of a page, `height` tall. Must come first on it.
pub(super) fn band<R>(ui: &mut egui::Ui, height: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let size = Vec2::new(ui.available_width(), height);
    let inner = ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        add(ui)
    });
    ui.add_space(6.0);
    inner.inner
}

/// Play's band, with the game's logo at the right. `about` is the line under the title.
pub(super) fn logo_band(ui: &mut egui::Ui, title: &str, about: impl FnOnce(&mut egui::Ui)) {
    let height = if ui.available_width() < 600.0 { 58.0 } else { 80.0 };
    let logo = Vec2::new(height * LOGO_ASPECT, height);
    let game = game_art::get(ui.ctx());
    band(ui, height, |ui| {
        let art = if game.is_some() { logo.x } else { 0.0 };
        titles(ui, title, art, about);
        if let Some(game) = game {
            let right = ui.max_rect().right_center();
            let at = Rect::from_center_size(right - Vec2::new(logo.x / 2.0, 0.0), logo);
            ui.painter().image(game.logo.id(), at, LOGO_UV, Color32::WHITE);
        }
    });
}

/// Every other page's band, with two of the game's characters at the right.
pub(super) fn faces_band(ui: &mut egui::Ui, title: &str, subtitle: &str, players: [Face; 2]) {
    let size = 56.0;
    let gap = 10.0;
    let shown = game_art::get(ui.ctx()).is_some();
    band(ui, size, |ui| {
        titles(ui, title, if shown { size * 2.0 + gap } else { 0.0 }, |ui| about_line(ui, subtitle));
        let right = ui.max_rect().right_center();
        for (i, player) in players.into_iter().enumerate() {
            let from_right = size / 2.0 + (1 - i) as f32 * (size + gap);
            face(ui, right - Vec2::new(from_right, 0.0), size, player, SEAT[i]);
        }
    });
}

/// A character's portrait in a player's ring, as in the game's status bar. False without the art.
pub(super) fn face(ui: &egui::Ui, center: Pos2, size: f32, face: Face, color: Color32) -> bool {
    let Some(game) = game_art::get(ui.ctx()) else {
        return false;
    };
    let p = ui.painter();
    p.circle_filled(center, size / 2.0, BG.lerp_to_gamma(color, 0.25));
    let at = Rect::from_center_size(center, Vec2::splat(size - 5.0));
    p.image(game.face(face), at, FULL_UV, Color32::WHITE);
    p.circle_stroke(center, size / 2.0 - 1.0, Stroke::new(2.5, color));
    true
}

/// What a page is for, under its title.
pub(super) fn about_line(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(SUBTEXT)).wrap());
}

/// The page's title over one line about it, clear of `art` points at the right.
fn titles(ui: &mut egui::Ui, title: &str, art: f32, about: impl FnOnce(&mut egui::Ui)) {
    const LINE: f32 = 18.0;
    let width = ui.available_width() - if art > 0.0 { art + 20.0 } else { 0.0 };
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = LINE;
        // Centre the two lines on the art.
        ui.add_space(((ui.max_rect().height() - 40.0 - LINE) / 2.0).max(0.0));
        game_text(ui, title, 40.0, 0.0, ACCENT);
        about(ui);
    });
}

/// The title screen's sky: black, with small dim stars, the same ones however big `rect` is. They stay
/// dim enough not to pass for full stops beside the text over them.
pub(super) fn starfield(rect: Rect) -> Shape {
    const CELL: f32 = 20.0;
    let mut shapes = vec![Shape::rect_filled(rect, 0, BG)];
    let (cols, rows) = ((rect.width() / CELL) as i32, (rect.height() / CELL) as i32);
    for (x, y) in (0..=rows).flat_map(|y| (0..=cols).map(move |x| (x, y))) {
        let n = |k: i32| hash(x * 8 + k, y);
        let at = rect.min + Vec2::new(x as f32 + n(0), y as f32 + n(1)) * CELL;
        let light = Color32::from_white_alpha((36.0 + 90.0 * n(2).powi(3)) as u8);
        shapes.push(Shape::circle_filled(at, 0.7, light));
    }
    Shape::Vec(shapes)
}

/// A fixed random number for a pair, 0 to 1.
fn hash(x: i32, y: i32) -> f32 {
    let mut n = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77);
    n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
    n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
    (n ^ (n >> 15)) as f32 / u32::MAX as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::shape_texts;

    #[test]
    fn a_pages_title_stays_inside_its_band() {
        let ctx = egui::Context::default();
        style(&ctx);
        for width in [820.0_f32, 608.0] {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 400.0))),
                ..Default::default()
            };
            let mut shapes = Vec::new();
            for _ in 0..2 {
                let mut out = ctx.run_ui(raw.clone(), |ui| {
                    egui::CentralPanel::no_frame().show(ui, |ui| {
                        page_body(ui, |ui| {
                            logo_band(ui, "Play", |ui| about_line(ui, "LEGO Star Wars: The Video Game  ·  PC, Japanese 1.0"))
                        });
                    });
                });
                out.textures_delta.clear();
                shapes = out.shapes;
            }
            let band = Rect::from_min_max(Pos2::ZERO, Pos2::new(width, 110.0));
            let texts = shape_texts(&shapes);
            assert!(!texts.is_empty());
            for (text, rect) in texts {
                assert!(band.shrink(4.0).contains_rect(rect), "{text} {rect:?} outside {band:?}");
            }
        }
    }
}
