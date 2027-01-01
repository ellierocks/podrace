//! A controller's stick, on the Controls page: its calibration and its dead zone.

use super::controls_page::GAP;
use super::*;
use crate::pc_input::{device, Kind};
use crate::pc_stick::{Place, Rolling, Shape, Step, MOST_DEAD, RETURNS};

pub(super) enum StickControl {
    Start,
    Cancel,
    Remove,
    /// A dead zone in percent, or the usual one.
    Dead(Option<u8>),
}

pub(super) struct DeadView {
    pub(super) percent: u8,
    pub(super) usual: u8,
    pub(super) least: u8,
    /// How far full tilt is on the picture, without a calibration.
    pub(super) full: f32,
    /// What to say about it.
    pub(super) about: &'static str,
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
    pub(super) dead: DeadView,
    /// What "calibrate again" is about.
    pub(super) keeps: &'static str,
}

/// What a player calls each of `Shape::ways`.
const WAYS: [&str; 8] = ["right", "top right", "top", "top left", "left", "bottom left", "bottom", "bottom right"];

/// Feeds a calibration what the stick did since the last frame, `now` being where it is.
pub(super) fn feed(rolling: &mut Rolling, moves: Vec<(u8, Place)>, now: Place) {
    let at = std::time::Instant::now();
    let its = rolling.device;
    for (_, place) in moves.into_iter().filter(|(device, _)| *device == its) {
        rolling.feed(place, at);
    }
    rolling.feed(now, at);
}

pub(super) const TOO_WORN: &str = "This stick comes to rest so far from the middle that no dead zone can hide it, so \
                                  nothing was changed. It needs a repair.";

pub(super) fn done(dead: u8, usual: u8) -> String {
    let zone = if dead > usual {
        format!("Its dead zone is {dead}%, which hides where it comes to rest.")
    } else {
        format!("It comes back to the middle well, so the usual dead zone of {usual}% is safe.")
    };
    format!("The stick is calibrated. {zone} It counts from the next start of the game.")
}

impl App {
    /// For the controller of the player shown, if they have one.
    pub(super) fn stick_calibration(&mut self, ui: &mut egui::Ui) {
        use crate::pc_input::USUAL_DEAD;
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
            feed(rolling, moves, now);
            if let Step::Done(found) = rolling.step() {
                self.pc_rolling = None;
                if let Some(dead) = found.dead_zone(USUAL_DEAD) {
                    self.settings.calibrate(n, found.shape);
                    self.settings.set_pc_dead_zone(n, Some(dead).filter(|&dead| dead != USUAL_DEAD));
                    self.notice = Some(done(dead, USUAL_DEAD));
                } else {
                    self.error = Some(TOO_WORN.into());
                }
            }
        }
        let on_adapter = device(Some(n)).0 == Kind::GameCube;
        let view = StickView {
            saved: self.settings.pc_sticks.get(&n),
            another: self.settings.calibrated_another(n),
            rolling: self.pc_rolling.as_ref(),
            now,
            dead: DeadView {
                percent: self.settings.pc_dead_zone(n).unwrap_or(USUAL_DEAD),
                usual: USUAL_DEAD,
                least: 5,
                // decode_adapter_origin in Launcher/pc/pad-reports.h.
                full: if on_adapter { 89.0 / 128.0 } else { 1.0 },
                about: "How far you push the stick before it counts. Make it bigger if you move by yourself, smaller \
                        to start walking sooner. Running takes the same push.",
            },
            keeps: "It stays with this controller's number or port, so calibrate again if you plug in another one of \
                    the same type there.",
        };
        match stick_card(ui, &view) {
            Some(StickControl::Start) => self.pc_rolling = Some(Rolling::new(n, on_adapter)),
            Some(StickControl::Cancel) => self.pc_rolling = None,
            Some(StickControl::Remove) => self.settings.remove_calibration(n),
            Some(StickControl::Dead(percent)) => self.settings.set_pc_dead_zone(n, percent),
            None => {}
        }
        if now.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

pub(super) fn stick_card(ui: &mut egui::Ui, view: &StickView) -> Option<StickControl> {
    let mut action = None;
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        heading(ui, "Stick");
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(132.0), Sense::hover());
            picture(ui, rect, view);
            ui.vertical(|ui| {
                let say = |ui: &mut egui::Ui, text: &str| _ = ui.add(egui::Label::new(text).wrap());
                let bar = |ui: &mut egui::Ui, done: f32| {
                    ui.add(egui::ProgressBar::new(done).desired_width(220.0).fill(GOOD));
                };
                match (view.rolling.map(Rolling::step), view.saved) {
                    (Some(Step::Rest), _) => say(ui, "Let go of the stick."),
                    (Some(Step::Roll(done)), _) => {
                        say(ui, "Push the stick all the way to the edge and roll it around twice, slowly.");
                        bar(ui, done);
                    }
                    (Some(Step::Return(times)), _) => {
                        say(ui, "Let go of the stick. Then push it and let go again, another way each time.");
                        bar(ui, times as f32 / RETURNS as f32);
                    }
                    (Some(Step::Notch { way, held, done }), _) => {
                        if held {
                            say(ui, "Good. Now let go of the stick.");
                        } else {
                            let way = WAYS[way];
                            say(ui, &format!("Push the stick into the notch at the {way} and hold it there."));
                        }
                        bar(ui, (done as f32 + if held { 0.5 } else { 0.0 }) / 8.0);
                    }
                    (Some(Step::Short | Step::Done(_)), _) => {
                        say(ui, "It didn't get to the edge everywhere. Start over, and keep it pushed all the way.");
                    }
                    (None, Some(_)) if view.another => {
                        say(ui, "This calibration was made on another type of controller, so it isn't used.");
                    }
                    (None, Some(_)) => say(ui, "This controller's stick is calibrated."),
                    (None, None) => {
                        say(
                            ui,
                            "Calibrate a stick that doesn't rest in the middle, or no longer goes all the way on one \
                             side. That also sets a dead zone that is safe for it.",
                        );
                    }
                }
                if view.rolling.is_some_and(|rolling| rolling.restless) {
                    say(
                        ui,
                        "It should have come to rest by now. If you aren't touching it, it's too worn to calibrate: \
                         cancel, and choose a larger dead zone.",
                    );
                }
                if view.rolling.is_some() || view.saved.is_some() {
                    small(ui, &format!("It reaches as far as a good stick, no further. {}", view.keeps));
                }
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
                if view.rolling.is_none() {
                    ui.add_space(4.0);
                    action = dead_zone(ui, &view.dead).or(action.take());
                }
            });
        });
    });
    action
}

fn dead_zone(ui: &mut egui::Ui, view: &DeadView) -> Option<StickControl> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        let label = ui.label("Dead zone");
        let mut percent = view.percent;
        let slider = egui::Slider::new(&mut percent, view.least..=MOST_DEAD).suffix("%");
        if ui.add(slider).labelled_by(label.id).changed() {
            action = Some(StickControl::Dead(Some(percent).filter(|&percent| percent != view.usual)));
        }
        if view.percent != view.usual && ui.button(format!("Back to {}%", view.usual)).clicked() {
            action = Some(StickControl::Dead(None));
        }
    });
    small(ui, view.about);
    action
}

/// The edge as it was measured and the dead zone, with where the stick is now.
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
        (None, None) => (None, [None; 8]),
    };
    if view.rolling.is_none() {
        // The dead zone follows a calibration's shape.
        let shape = view.saved.filter(|_| !view.another);
        let (middle, full) = match shape {
            Some(shape) => (shape.rest, shape.reach().map(|r| r.min(1.0)).iter().sum::<f32>() / 8.0),
            None => ([0, 0], view.dead.full),
        };
        let radius = (rect.width() / 2.0 - 8.0) * full * f32::from(view.dead.percent) / 100.0;
        painter.circle(at(middle), radius, WEAK.gamma_multiply(0.25), Stroke::new(1.0, WEAK));
    }
    for i in 0..8 {
        if let (Some(a), Some(b)) = (ways[i], ways[(i + 1) % 8]) {
            painter.line_segment([at(a), at(b)], Stroke::new(1.5, GOOD));
        }
    }
    for way in ways.into_iter().flatten() {
        painter.circle_filled(at(way), 3.0, GOOD);
    }
    if let Some(Step::Notch { way, held: false, .. }) = view.rolling.map(Rolling::step) {
        if let Some(place) = ways[way] {
            painter.circle_stroke(at(place), 8.0, Stroke::new(2.0, PINK));
        }
    }
    if let Some(rest) = rest {
        painter.circle_stroke(at(rest), 4.0, Stroke::new(1.5, WEAK));
    }
    if let Some(now) = view.now {
        painter.circle_filled(at(now), 4.0, PINK);
    }
}
