//! Podrace Menu, the game's own lettering, for display text and Nunito for the rest of the launcher.

use std::sync::Arc;

use eframe::egui::{self, Color32, FontFamily, FontId, Galley, Painter, Pos2, Vec2};

/// The family of the game's lettering.
pub const MENU: &str = "podrace-menu";

pub fn menu_layout(painter: &Painter, text: &str, height: f32, spacing: f32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.into(),
        FontId::new(height, FontFamily::Name(MENU.into())),
        Color32::WHITE,
    );
    job.sections[0].format.extra_letter_spacing = spacing;
    painter.layout_job(job)
}

pub fn paint_menu(painter: &Painter, pos: Pos2, galley: Arc<Galley>, color: Color32) {
    let radius = galley.job.sections[0].format.font_id.size * 0.034;
    // Soft drop shadow keeps display lettering legible over bright horizon art.
    painter.galley_with_override_text_color(
        pos + Vec2::new(0.0, radius * 1.6),
        galley.clone(),
        Color32::from_black_alpha(120),
    );
    for step in 0..8 {
        let angle = step as f32 * std::f32::consts::FRAC_PI_4;
        let offset = radius * Vec2::angled(angle);
        painter.galley_with_override_text_color(pos + offset, galley.clone(), Color32::BLACK);
    }
    painter.galley_with_override_text_color(pos, galley, color);
}

/// Nunito for text (SIL OFL, assets/fonts/OFL.txt) and the game's lettering for headings, with egui's
/// own fonts behind them for the symbols they lack. Nunito's digits are all as wide as each other, so
/// times line up.
pub fn fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        (
            MENU,
            &include_bytes!("../../../Data/Sys/Orca/Fonts/PodraceMenu-Regular.ttf")[..],
        ),
        (
            "nunito",
            &include_bytes!("../assets/fonts/Nunito-SemiBold.ttf")[..],
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes).into());
    }
    let text = fonts.families.get_mut(&FontFamily::Proportional).unwrap();
    text.insert(0, "nunito".into());
    let mut menu = vec![MENU.to_string()];
    menu.extend(text.iter().cloned());
    fonts.families.insert(FontFamily::Name(MENU.into()), menu);
    ctx.set_fonts(fonts);
}
