//! The menu of a mod's options, under its line on the Mods page.

use super::*;
use crate::mod_options::{button_names, buttons_text, colour_text, suffix, Item, Kind, Opt, Options, Value, Values};

/// Colours that the game's own displays use, to pick from.
const HUD: [(u32, &str); 6] = [
    (0xffd200, "Gold"),
    (0xffffff, "White"),
    (0x3f7fff, "Player 1's blue"),
    (0x00ff00, "Player 2's green"),
    (0x007fff, "Menu blue"),
    (0x00ffff, "Menu cyan"),
];
const LABEL: f32 = 170.0;
/// More steps than this can't be hit with a slider.
const SLIDER_STEPS: i32 = 200;

/// Changes `values`, which holds only those that aren't at their defaults.
pub(super) fn options_menu(ui: &mut egui::Ui, game: RoomMode, options: &Options, values: &mut Values, locked: bool) {
    let on = |id: &String, values: &Values| {
        options.iter().find(|o| o.id == *id).is_none_or(|o| options.value(o, values) == Value::Switch(true))
    };
    // A heading waits for an option under it: all of them can be hidden.
    let mut section = None;
    for item in options.items() {
        let option = match item {
            Item::Section(name) => {
                section = Some(name);
                continue;
            }
            Item::Option(option) => option,
        };
        if option.when.as_ref().is_some_and(|id| !on(id, values)) {
            continue;
        }
        if let Some(name) = section.take() {
            ui.add_space(4.0);
            ui.label(RichText::new(name).font(display(16.0)).color(TEXT));
        }
        let mut value = options.value(option, values);
        ui.push_id(&option.id, |ui| line(ui, game, option, &mut value, locked));
        if value == option.kind.default() {
            values.remove(&option.id);
        } else if option.kind.accepts(&value) {
            values.insert(option.id.clone(), value);
        }
    }
    if !locked && !options.changed(values).is_empty() {
        let reset = egui::Button::new(RichText::new("Reset to defaults").small().color(WEAK)).frame(false);
        if ui.add(reset).clicked() {
            values.retain(|id, _| !options.iter().any(|o| o.id == *id));
        }
    }
}

fn line(ui: &mut egui::Ui, game: RoomMode, option: &Opt, value: &mut Value, locked: bool) {
    ui.horizontal_top(|ui| {
        let label = Vec2::new(LABEL, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(label, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(label);
            ui.add(egui::Label::new(RichText::new(&option.name).color(SUBTEXT)).wrap());
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_enabled_ui(!locked, |ui| control(ui, game, option, value));
            if !option.about.is_empty() {
                small(ui, &option.about);
            }
        });
    });
}

fn control(ui: &mut egui::Ui, game: RoomMode, option: &Opt, value: &mut Value) {
    match (&option.kind, value) {
        (Kind::Switch { .. }, Value::Switch(on)) => {
            let label = checkbox(ui, on, "");
            label.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, &option.name));
        }
        (Kind::Choice { choices, .. }, Value::Text(id)) => {
            combo(ui, &option.id, id, choices.iter().map(|c| (c.id.clone(), c.name.clone())).collect());
        }
        (Kind::Number { min, max, step, unit, .. }, Value::Number(n)) => {
            if (max - min) / step > SLIDER_STEPS {
                ui.add(egui::DragValue::new(n).range(*min..=*max).speed(*step).suffix(suffix(unit)));
                // Typed in between two steps.
                *n = min + (*n - min) / step * step;
            } else {
                ui.spacing_mut().slider_width = 180.0;
                ui.add(egui::Slider::new(n, *min..=*max).step_by(f64::from(*step)).suffix(suffix(unit)));
            }
        }
        (Kind::Colour { .. }, Value::Text(text)) => {
            let now = u32::from_str_radix(text.trim_start_matches('#'), 16).unwrap_or(0);
            let [_, r, g, b] = now.to_be_bytes();
            ui.horizontal(|ui| {
                ui.set_min_height(ui.spacing().interact_size.y);
                ui.spacing_mut().interact_size.y = 24.0;
                let mut rgb = [r, g, b];
                ui.color_edit_button_srgb(&mut rgb).on_hover_text("Any colour");
                let mut picked = u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                for (colour, name) in HUD {
                    if swatch(ui, colour, name, colour == now) {
                        picked = colour;
                    }
                }
                *text = colour_text(picked);
            });
        }
        (Kind::Buttons { from, default }, Value::Text(text)) => {
            let held = |bit: u32, text: &str| buttons_text(bit).split('+').all(|b| text.split('+').any(|t| t == b));
            let mut bits = button_names(game, *from).filter(|(bit, _)| held(*bit, text)).fold(0, |all, (bit, _)| all | bit);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(6.0);
                ui.spacing_mut().button_padding = Vec2::new(10.0, 4.0);
                for (bit, name) in button_names(game, *from) {
                    let on = bits & bit != 0;
                    let last = on && bits == bit && *default != 0;
                    let button = egui::Button::new(RichText::new(name).color(if on { INK } else { WEAK }))
                        .fill(if on { BOOTH } else { WELL })
                        .min_size(Vec2::new(32.0, 0.0));
                    let clicked = ui.add(button).on_hover_text(if last { "It needs at least one button." } else { name });
                    clicked.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
                    if clicked.clicked() && !last {
                        bits ^= bit;
                    }
                }
            });
            *text = buttons_text(bits);
        }
        (Kind::Text { max, .. }, Value::Text(text)) => {
            ui.add(egui::TextEdit::singleline(text).char_limit(*max).desired_width(240.0));
            text.retain(|c| !crate::mod_files::hidden(c));
        }
        _ => {}
    }
}

/// One of the game's colours. True when it was clicked.
fn swatch(ui: &mut egui::Ui, colour: u32, name: &str, chosen: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, name));
    let [_, r, g, b] = colour.to_be_bytes();
    let fill = Color32::from_rgb(r, g, b);
    let fill = if ui.is_enabled() { fill } else { fill.gamma_multiply(0.5) };
    ui.painter().rect_filled(rect.shrink(3.0), 2, fill);
    if response.has_focus() {
        paint_focus_ring(ui, rect, ROUND_CHECK);
    } else if chosen || response.hovered() {
        let edge = Stroke::new(1.5, if chosen { TEXT } else { EDGE_HOVER });
        ui.painter().rect_stroke(rect, ROUND_CHECK, edge, egui::StrokeKind::Inside);
    }
    response.on_hover_text(name).clicked()
}
