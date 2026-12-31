//! Calibrating a PC controller's stick, on the Controls page.

use super::controls_page::GAP;
use super::*;
use crate::pc_input::{device, Kind};
use crate::pc_stick::{Place, Rolling, Shape, Step};

pub(super) enum StickControl {
    Start,
    Cancel,
    Remove,
}

/// What the card shows.
pub(super) struct StickView<'a> {
    /// Saved for this controller.
    pub(super) saved: Option<&'a Shape>,
    /// That one is for another type of controller, so it isn't used.
    pub(super) another: bool,
    pub(super) rolling: Option<&'a Rolling>,
    /// Where the stick is, while the controller is connected.
    pub(super) now: Option<Place>,
}

impl App {
    /// For the controller of the player shown, if they have one.
    pub(super) fn stick_calibration(&mut self, ui: &mut egui::Ui) {
        let port = usize::from(self.controls_port.clamp(1, 2) - 1);
        let moves = self.pc_pads.as_ref().map(|w| w.moves()).unwrap_or_default();
        let Some(n) = self.settings.pc_players[port].controller else {
            self.pc_rolling = None;
            return;
        };
        let now = self.pc_pads.as_ref().and_then(|w| *w.seen().sticks.get(usize::from(n).checked_sub(1)?)?);
        if now.is_none() || self.pc_binding.is_some() || self.pc_rolling.as_ref().is_some_and(|r| r.device != n) {
            self.pc_rolling = None;
        }
        if let (Some(rolling), Some(now)) = (&mut self.pc_rolling, now) {
            let at = std::time::Instant::now();
            for (_, place) in moves.into_iter().filter(|(device, _)| *device == n) {
                rolling.feed(place, at);
            }
            rolling.feed(now, at);
            if let Step::Done(shape) = rolling.step() {
                self.settings.calibrate(n, shape);
                self.pc_rolling = None;
                self.notice = Some("The stick is calibrated. It counts from the next start of the game.".into());
            }
        }
        let view = StickView {
            saved: self.settings.pc_sticks.get(&n),
            another: self.settings.calibrated_another(n),
            rolling: self.pc_rolling.as_ref(),
            now,
        };
        match stick_card(ui, &view) {
            Some(StickControl::Start) => {
                self.pc_rolling = Some(Rolling::new(n, device(Some(n)).0 == Kind::GameCube));
            }
            Some(StickControl::Cancel) => self.pc_rolling = None,
            Some(StickControl::Remove) => self.settings.remove_calibration(n),
            None => {}
        }
        if self.pc_rolling.is_some() || (now.is_some() && self.settings.pc_sticks.contains_key(&n)) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

pub(super) fn stick_card(ui: &mut egui::Ui, view: &StickView) -> Option<StickControl> {
    let mut action = None;
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        heading(ui, "Stick calibration");
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            if view.rolling.is_some() || view.saved.is_some() {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(132.0), Sense::hover());
                picture(ui, rect, view);
            }
            ui.vertical(|ui| {
                let say = |ui: &mut egui::Ui, text: &str| _ = ui.add(egui::Label::new(text).wrap());
                match (view.rolling.map(Rolling::step), view.saved) {
                    (Some(Step::Rest), _) => say(ui, "Let go of the stick."),
                    (Some(Step::Roll(done)), _) => {
                        say(ui, "Push the stick all the way to the edge and roll it around twice, slowly.");
                        ui.add(egui::ProgressBar::new(done).desired_width(220.0).fill(GOOD));
                    }
                    (Some(Step::Short | Step::Done(_)), _) => {
                        say(ui, "It didn't get to the edge everywhere. Start over, and keep it pushed all the way.");
                    }
                    (None, Some(_)) if view.another => {
                        say(ui, "This calibration was made on another type of controller, so it isn't used.");
                    }
                    (None, Some(_)) => say(ui, "This controller's stick is calibrated."),
                    (None, None) => {
                        say(ui, "For a stick that doesn't rest in the middle, or no longer goes all the way on one side.");
                    }
                }
                small(
                    ui,
                    "It then reaches as far as a good stick, no further. It stays with this controller's number or \
                     port, so calibrate again if you plug in another one of the same type there.",
                );
                ui.horizontal_wrapped(|ui| {
                    if view.rolling.is_some() {
                        if ui.button("Start over").clicked() {
                            action = Some(StickControl::Start);
                        }
                        if ui.button("Cancel").clicked() {
                            action = Some(StickControl::Cancel);
                        }
                        return;
                    }
                    let text = if view.saved.is_some() { "Calibrate again" } else { "Calibrate" };
                    if ui
                        .add_enabled(view.now.is_some(), egui::Button::new(text))
                        .on_disabled_hover_text("Connect the controller first.")
                        .clicked()
                    {
                        action = Some(StickControl::Start);
                    }
                    if view.saved.is_some() && ui.button("Remove calibration").clicked() {
                        action = Some(StickControl::Remove);
                    }
                });
            });
        });
    });
    action
}

/// The edge as it was measured, with where the stick is now.
fn picture(ui: &egui::Ui, rect: Rect, view: &StickView) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, ROUND, WELL);
    let at = |place: Place| {
        let [x, y] = place.map(|v| f32::from(v) / 32767.0);
        rect.center() + Vec2::new(x, -y) * (rect.width() / 2.0 - 8.0)
    };
    painter.circle_stroke(rect.center(), rect.width() / 2.0 - 8.0, Stroke::new(1.0, EDGE));
    let (rest, ways) = match (view.rolling, view.saved) {
        (Some(rolling), _) => (rolling.rest, rolling.ways()),
        (None, Some(shape)) => (Some(shape.rest), shape.ways.map(Some)),
        (None, None) => return,
    };
    for i in 0..8 {
        if let (Some(a), Some(b)) = (ways[i], ways[(i + 1) % 8]) {
            painter.line_segment([at(a), at(b)], Stroke::new(1.5, GOOD));
        }
    }
    for way in ways.into_iter().flatten() {
        painter.circle_filled(at(way), 3.0, GOOD);
    }
    if let Some(rest) = rest {
        painter.circle_stroke(at(rest), 4.0, Stroke::new(1.5, WEAK));
    }
    if let Some(now) = view.now {
        painter.circle_filled(at(now), 4.0, PINK);
    }
}
