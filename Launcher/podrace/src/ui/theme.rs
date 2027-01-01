//! Colours, fonts and the egui style.

use super::*;

/// The neon sign in Dexter's Diner: links, focus and what's picked out.
pub const PINK: Color32 = Color32::from_rgb(0xff, 0x82, 0x96);
/// The red of the diner's booths: what to press.
pub(super) const BOOTH: Color32 = Color32::from_rgb(0xc0, 0x00, 0x0c);
/// The gold of the game's captions: titles, room codes, counts and warnings.
pub const ACCENT: Color32 = Color32::from_rgb(0xfc, 0xb4, 0x00);
pub const GOOD: Color32 = Color32::from_rgb(0x66, 0xdd, 0x72);
pub const BAD: Color32 = Color32::from_rgb(0xff, 0x6a, 0x4d);
/// Behind everything: the title screen's black, which `backdrop::starfield` puts stars on.
pub(super) const BG: Color32 = Color32::BLACK;
/// Panels: the steel of Dexter's Diner.
pub(super) const SURFACE: Color32 = Color32::from_rgb(0x2a, 0x2e, 0x30);
/// Buttons and interactive surfaces on a card.
pub(super) const RAISED: Color32 = Color32::from_rgb(0x3c, 0x44, 0x46);
pub(super) const HOVER: Color32 = Color32::from_rgb(0x4a, 0x54, 0x57);
/// Recessed wells: text inputs, segmented tracks, slider rails.
pub(super) const WELL: Color32 = Color32::from_rgb(0x11, 0x13, 0x14);
/// Lines between rows.
pub(super) const EDGE: Color32 = Color32::from_rgb(0x3c, 0x43, 0x45);
/// Control borders at rest (high enough contrast for unchecked checkboxes and inputs).
pub(super) const EDGE_CTRL: Color32 = Color32::from_rgb(0x68, 0x74, 0x76);
pub(super) const EDGE_HOVER: Color32 = Color32::from_rgb(0x93, 0xa1, 0xa3);
pub(super) const TEXT: Color32 = Color32::from_rgb(0xfc, 0xf8, 0xf0);
pub(super) const SUBTEXT: Color32 = Color32::from_rgb(0xd9, 0xd6, 0xcf);
pub(super) const WEAK: Color32 = Color32::from_rgb(0xaf, 0xb1, 0xae);
pub(super) const FAINT: Color32 = Color32::from_rgb(0x7f, 0x85, 0x84);
/// Text on a red fill.
pub(super) const INK: Color32 = Color32::from_rgb(0xff, 0xf8, 0xee);
/// The game's player colors: P1 blue, P2 green.
pub(super) const SEAT: [Color32; 2] = [
    Color32::from_rgb(0x4b, 0x8d, 0xff),
    Color32::from_rgb(0x45, 0xd1, 0x58),
];

/// The game's pause menu: an item, and the two colours the chosen one flashes between.
pub(super) const MENU_ITEM: Color32 = Color32::from_rgb(0x00, 0x7f, 0xff);
pub(super) const MENU_CHOSEN: Color32 = Color32::from_rgb(0x00, 0xff, 0xff);
pub(super) const MENU_FLASH: Color32 = Color32::from_rgb(0x7f, 0x00, 0xff);
/// An item under the pointer, which the game has no need for.
pub(super) const MENU_HOVER: Color32 = Color32::from_rgb(0x66, 0xb8, 0xff);

/// How far the corners of buttons, fields and other controls are rounded.
pub(super) const ROUND: u8 = 6;
/// Panels are bigger, so their corners are rounder.
pub(super) const ROUND_PANEL: u8 = 10;
/// A checkbox is small, so its corners are tighter than `ROUND`.
pub(super) const ROUND_CHECK: u8 = 4;
/// The chosen part of a segmented control, inside its track's 3 points of padding.
pub(super) const ROUND_SEGMENT: u8 = 4;

/// Below the last thing on a page, and in the sidebar.
pub(super) const PAGE_BOTTOM: f32 = 24.0;
/// Between two panels, side by side or stacked.
pub(super) const PANEL_GAP: f32 = 12.0;
/// Inside every panel.
pub(super) const PANEL_PAD: Margin = Margin { left: 18, right: 18, top: 14, bottom: 14 };

/// Around the rows of a menu.
pub(super) const MENU_PAD: i8 = 6;

/// The heading font: the game's own lettering.
pub(super) fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(art::MENU.into()))
}

/// How menus and drop-down lists look: close rows, as wide as the menu, with room beside their words.
pub(super) fn menu_style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.menu_margin = Margin::same(MENU_PAD);
    style.spacing.button_padding = egui::vec2(10.0, 0.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.item_spacing.y = 1.0;
}

pub fn style(ctx: &egui::Context) {
    art::fonts(ctx);
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.window_stroke = Stroke::new(1.0, EDGE_CTRL);
    v.extreme_bg_color = WELL;
    v.text_edit_bg_color = Some(WELL);
    v.faint_bg_color = SURFACE;
    v.weak_text_color = Some(WEAK);
    v.hyperlink_color = PINK;
    v.warn_fg_color = ACCENT;
    v.error_fg_color = BAD;
    v.selection.bg_fill = PINK.gamma_multiply(0.28);
    v.selection.stroke = Stroke::new(1.5, PINK);
    v.text_cursor.stroke = Stroke::new(2.0, PINK);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.window_corner_radius = CornerRadius::same(ROUND_PANEL);
    v.menu_corner_radius = CornerRadius::same(ROUND + 2);
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(150),
    };
    let w = &mut v.widgets;
    for state in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        state.corner_radius = CornerRadius::same(ROUND);
        state.expansion = 0.0;
    }
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.weak_bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0, EDGE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);

    // `bg_fill` paints checkboxes and slider rails; `weak_bg_fill` paints buttons and combos.
    // Keep `bg_stroke` clearly visible against `SURFACE` so unchecked checkboxes stand out.
    w.inactive.bg_fill = WELL;
    w.inactive.weak_bg_fill = RAISED;
    w.inactive.fg_stroke = Stroke::new(1.6, TEXT);
    w.inactive.bg_stroke = Stroke::new(1.0, EDGE_CTRL);

    w.hovered.bg_fill = HOVER;
    w.hovered.weak_bg_fill = HOVER;
    w.hovered.fg_stroke = Stroke::new(1.8, TEXT);
    w.hovered.bg_stroke = Stroke::new(1.0, EDGE_HOVER);

    // Active also renders keyboard focus on built-in widgets, so keep the pink border crisp.
    w.active.bg_fill = Color32::from_rgb(0x57, 0x63, 0x66);
    w.active.weak_bg_fill = Color32::from_rgb(0x57, 0x63, 0x66);
    w.active.fg_stroke = Stroke::new(2.0, TEXT);
    w.active.bg_stroke = Stroke::new(1.5, PINK);

    w.open.bg_fill = HOVER;
    w.open.weak_bg_fill = HOVER;
    w.open.fg_stroke = Stroke::new(1.6, TEXT);
    w.open.bg_stroke = Stroke::new(1.0, PINK.gamma_multiply(0.75));
    ctx.set_visuals(v);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(14.0, 7.0);
        style.spacing.interact_size.y = 32.0;
        style.spacing.icon_width = 18.0;
        style.spacing.icon_width_inner = 10.0;
        style.spacing.icon_spacing = 8.0;
        // Of hints. Menus have their own.
        style.spacing.menu_margin = Margin::symmetric(10, 8);
        for (text_style, size) in [
            (egui::TextStyle::Body, 15.0),
            (egui::TextStyle::Button, 15.0),
            (egui::TextStyle::Heading, 24.0),
            (egui::TextStyle::Small, 12.5),
            (egui::TextStyle::Monospace, 14.0),
        ] {
            if let Some(font) = style.text_styles.get_mut(&text_style) {
                font.size = size;
            }
        }
    });
}
