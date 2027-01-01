//! Recording on a Wii: getting the card ready, and what is on it.

use super::*;
use crate::sd_cards::{Recorder, Way};

impl App {
    /// Things to do about the cards in this computer, if there are any.
    pub(super) fn card_notes(&mut self, ui: &mut egui::Ui) {
        let old = self.cards.iter().find_map(|card| {
            let old = |way: &Way| card.has(*way) == Recorder::Old && card.problem_for(*way).is_none();
            [Way::Wii, Way::Swiss].into_iter().find(old).map(|way| (card.root.clone(), way))
        });
        let old = old.filter(|_| !self.wii_guide && !self.installing_recorder);
        let waiting = self.only_on_cards.iter().filter(|r| !r.copied_before).count();
        let waiting = if self.console_copy.is_some() { 0 } else { waiting };
        if waiting == 0 && old.is_none() {
            return;
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            self.show_card_notes(ui, waiting, old);
        });
    }

    fn show_card_notes(&mut self, ui: &mut egui::Ui, waiting: usize, old: Option<(std::path::PathBuf, Way)>) {
        if waiting > 0 {
            let text = match waiting {
                1 => "1 recording is only on the SD card.".into(),
                n => format!("{n} recordings are only on the SD card."),
            };
            if note(ui, &text, if waiting == 1 { "Copy it here" } else { "Copy them here" }) {
                let new = self.only_on_cards.iter().filter(|r| !r.copied_before);
                self.copy_recordings(new.cloned().collect());
            }
        }
        if let Some((root, way)) = old {
            if note(ui, &format!("The SD card has an older {}.", way.name()), "Update it") {
                self.install_recorder(root, way);
            }
        }
    }

    pub(super) fn wii_guide(&mut self, ui: &mut egui::Ui) {
        if !self.wii_guide {
            return;
        }
        let picked = self.cards.iter().position(|c| Some(&c.root) == self.card_picked.as_ref());
        let card = self.cards.get(picked.unwrap_or(0)).cloned();
        // The way the card was set up for, until the player picks one.
        let way = self.wii_way.unwrap_or_else(|| card.as_ref().map_or(Way::Wii, |card| card.way()));
        let problem = card.as_ref().and_then(|card| card.problem_for(way));
        let (mut close, mut install, mut elsewhere) = (false, false, false);
        card_frame(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| heading(ui, "Record on a Wii"));
                });
            });
            ui.horizontal(|ui| {
                let ways = [
                    (Way::Wii, "With the Homebrew Channel", "Podrace for Wii starts the disc itself. The SD card goes in the Wii's own slot."),
                    (Way::Swiss, "With Swiss", "podrace.dol, for a Wii with Swiss and an SD card adapter in memory card slot B."),
                ];
                for (this, label, hint) in ways {
                    if ui.selectable_label(way == this, label).on_hover_text(hint).clicked() {
                        self.wii_way = Some(this);
                    }
                }
            });
            small(ui, match way {
                Way::Wii => {
                    "You need the USA disc, a Wii with the Homebrew Channel and a GameCube controller. This way is new, \
                     and its loading times are still being checked against the Wii's own."
                }
                Way::Swiss => "You need the USA disc, Swiss, and an adapter that holds an SD card in memory card slot B.",
            });
            ui.add_space(4.0);
            step(ui, 1, |ui| match &card {
                None => _ = ui.label("Put the SD card in this computer."),
                Some(card) => {
                    if self.cards.len() > 1 {
                        let mut root = card.root.clone();
                        let options = self.cards.iter().map(|c| (c.root.clone(), c.label())).collect();
                        if combo(ui, "sd card", &mut root, options).changed() || root != card.root {
                            self.card_picked = Some(root);
                        }
                    } else {
                        ui.label(format!("SD card {}", card.label()));
                    }
                    if let Some(problem) = problem {
                        ui.add(egui::Label::new(RichText::new(problem.text()).color(ACCENT)).wrap());
                    }
                }
            });
            step(ui, 2, |ui| {
                let state = card.as_ref().map(|c| c.has(way));
                let name = way.name();
                if state == Some(Recorder::Ready) {
                    ui.label(RichText::new(format!("{name} is on the card.")).color(GOOD));
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    let label = match state {
                        _ if self.installing_recorder => String::from("Copying…"),
                        Some(Recorder::Old) => format!("Update {name}"),
                        _ => format!("Copy {name} to the card"),
                    };
                    let can = !self.installing_recorder && card.is_some() && problem.is_none();
                    install = ui.add_enabled(can, egui::Button::new(label)).clicked();
                    if card.is_none() {
                        elsewhere = ui.link("Save it somewhere else…").clicked();
                    }
                });
            });
            step(ui, 3, |ui| {
                line(ui, match way {
                    Way::Wii => {
                        "Put the card in the Wii's SD slot and the disc in. Open Podrace in the Homebrew Channel, and \
                         press Start on its menu."
                    }
                    Way::Swiss => "On the Wii, open podrace.dol in Swiss, with the disc in. Press A to record.",
                });
            });
            step(ui, 4, |ui| {
                line(ui, "Play. Resets and Load Game stay in the recording.");
            });
            step(ui, 5, |ui| {
                line(ui, "To stop, hold L + R + Z + Down until the bar in the corner is green. Then turn the Wii off.");
            });
            step(ui, 6, |ui| {
                let copies = self.settings.copy_from_cards;
                line(ui, if copies {
                    "Put the card back in this computer. Your runs are copied to this page."
                } else {
                    "Put the card back in this computer. Your runs show up on this page."
                });
            });
        });
        if close {
            self.wii_guide = false;
        }
        if let Some(card) = card.filter(|_| install) {
            self.install_recorder(card.root, way);
        }
        if elsewhere {
            self.save_recorder(way);
        }
    }
}

fn card_frame(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

fn line(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(text).wrap());
}

fn step(ui: &mut egui::Ui, number: u32, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(24.0, 22.0), Sense::hover());
        let at = rect.left_center() + Vec2::new(0.0, 1.0);
        ui.painter().text(at, Align2::LEFT_CENTER, number, display(21.0), ACCENT);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.spacing_mut().interact_size.y = 22.0;
            add(ui);
        });
    });
}

/// A line with a link that does something about it. True when that's clicked.
pub(super) fn note(ui: &mut egui::Ui, text: &str, link: &str) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 20.0;
        dot(ui, ACCENT);
        ui.label(RichText::new(text).color(WEAK));
        ui.link(link).clicked()
    })
    .inner
}
