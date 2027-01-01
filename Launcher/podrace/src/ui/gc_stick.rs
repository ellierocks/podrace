//! The stick of the GameCube game's port 1 or 2, on its Controls page. A controller in the GameCube adapter plays a
//! port before its gamepad does, so the card is about that one while it's plugged in.

use super::stick_card::{done, feed, stick_card, DeadView, StickControl, StickView, TOO_WORN};
use super::*;
use crate::gc_sticks::{self, ADAPTER, USUAL_DEAD};
use crate::pc_stick::{Rolling, Shape, Step, GATE};
use crate::settings::GamepadStick;

/// What the card is about.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    Adapter,
    /// By its name.
    Gamepad(String),
}

impl App {
    pub(super) fn gc_stick(&mut self, ui: &mut egui::Ui) {
        self.gc_sticks_shown = true;
        // The game needs the adapter.
        if self.busy_for_update() || self.adapter_applying {
            (self.gc_sticks, self.gc_rolling) = (None, None);
        } else if self.gc_sticks.is_none() {
            let (emulator, user) = (game::find_emulator(&self.settings), self.dirs.user.clone());
            self.gc_sticks = Some(crate::pc_pads::Watcher::start(
                move || {
                    let emulator = emulator.ok_or("The emulator isn't beside Podrace.")?;
                    Ok(gc_sticks::command(&emulator, &user))
                },
                self.wake.clone(),
            ));
        }
        let Some(watcher) = &self.gc_sticks else { return };
        let (seen, moves) = (watcher.seen(), watcher.moves());
        let port = self.controls_port.clamp(1, 2);
        let slot = usize::from(port - 1);
        let gamepad = controls::port_bindings(&self.dirs.user, port).gamepad;
        let (source, now) = match (seen.adapter[slot], seen.gamepad(gamepad)) {
            (Some(place), _) => (Source::Adapter, Some(place)),
            (None, Some(name)) => (Source::Gamepad(name.to_owned()), seen.mapped[slot]),
            (None, None) => {
                self.gc_rolling = None;
                return;
            }
        };
        let on_adapter = source == Source::Adapter;
        let device = if on_adapter { port + ADAPTER } else { port };
        let name = match &source {
            Source::Adapter => None,
            Source::Gamepad(name) => Some(name.clone()),
        };
        let other = self.gc_rolling.as_ref().is_some_and(|r| r.device != device || r.gamepad != name);
        if now.is_none() || self.binding.is_some() || other {
            self.gc_rolling = None;
        }
        if let (Some(rolling), Some(now)) = (&mut self.gc_rolling, now) {
            feed(rolling, moves, now);
            if let Step::Done(found) = rolling.step() {
                self.gc_rolling = None;
                let dead = if on_adapter { found.dead_zone(USUAL_DEAD) } else { found.dolphin_dead_zone(USUAL_DEAD) };
                if let Some(dead) = dead {
                    self.notice = Some(done(dead, USUAL_DEAD));
                    self.set_gc_stick(port, &source, Some(Some(found.shape)), Some(dead));
                } else {
                    self.error = Some(TOO_WORN.into());
                }
            }
        }
        let (saved, another, percent) = match &source {
            Source::Adapter => (
                self.settings.gc_adapter_sticks.get(&port).copied(),
                false,
                self.settings.gc_adapter_dead_zones.get(&port).copied().unwrap_or(USUAL_DEAD),
            ),
            Source::Gamepad(name) => {
                let stick = controls::stick(&self.dirs.user, port);
                let kept = self.settings.gc_gamepad_sticks.get(&port);
                let another = kept.is_some_and(|kept| kept.gamepad != *name);
                let saved = kept.and_then(|kept| kept.shape).filter(|_| stick.calibrated);
                (saved, another, if another { USUAL_DEAD } else { stick.dead })
            }
        };
        let view = StickView {
            saved: saved.as_ref(),
            another,
            rolling: self.gc_rolling.as_ref(),
            now,
            dead: DeadView {
                percent,
                usual: USUAL_DEAD,
                least: USUAL_DEAD,
                full: GATE,
                about: "How far you push the stick before it counts. Make it bigger if you move by yourself. The game's \
                        own is 15%, so it can't be smaller.",
            },
            keeps: if on_adapter {
                "It stays with this port of the adapter, so calibrate again if you plug in another controller there."
            } else {
                "It stays with this type of controller on this port, so calibrate again if you change to another one of \
                 the same type."
            },
        };
        match stick_card(ui, &view) {
            Some(StickControl::Start) => {
                let mut rolling = Rolling::new(device, on_adapter);
                rolling.gamepad = name;
                self.gc_rolling = Some(rolling);
            }
            Some(StickControl::Cancel) => self.gc_rolling = None,
            Some(StickControl::Remove) => self.set_gc_stick(port, &source, Some(None), None),
            Some(StickControl::Dead(percent)) => {
                self.set_gc_stick(port, &source, None, Some(percent.unwrap_or(USUAL_DEAD)));
            }
            None => {}
        }
        if now.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    /// Sets a stick's calibration, its dead zone or both. None leaves that as it is.
    fn set_gc_stick(&mut self, port: u8, source: &Source, shape: Option<Option<Shape>>, dead: Option<u8>) {
        let Source::Gamepad(gamepad) = source else {
            match shape {
                Some(Some(shape)) => _ = self.settings.gc_adapter_sticks.insert(port, shape),
                Some(None) => _ = self.settings.gc_adapter_sticks.remove(&port),
                None => {}
            }
            match dead {
                Some(USUAL_DEAD) => _ = self.settings.gc_adapter_dead_zones.remove(&port),
                Some(dead) => _ = self.settings.gc_adapter_dead_zones.insert(port, dead),
                None => {}
            }
            return;
        };
        if let Err(e) = set_gamepad_stick(&mut self.settings, &self.dirs.user, port, gamepad, shape, dead) {
            self.error = Some(format!("Couldn't save the stick: {e}"));
        }
    }

    /// For a port that goes back to Podrace's defaults.
    pub(super) fn forget_gc_stick(&mut self, port: u8) {
        self.settings.gc_gamepad_sticks.remove(&port);
        self.settings.gc_adapter_sticks.remove(&port);
        self.settings.gc_adapter_dead_zones.remove(&port);
    }
}

/// A port has one gamepad's calibration and dead zone at a time, so setting either for another one replaces both.
pub(super) fn set_gamepad_stick(
    settings: &mut settings::Settings,
    user: &std::path::Path,
    port: u8,
    gamepad: &str,
    shape: Option<Option<Shape>>,
    dead: Option<u8>,
) -> std::io::Result<()> {
    let old = settings.gc_gamepad_sticks.get(&port).cloned();
    let another = old.as_ref().is_some_and(|old| old.gamepad != gamepad);
    let (shape, dead) = if another { (Some(shape.flatten()), Some(dead.unwrap_or(USUAL_DEAD))) } else { (shape, dead) };
    if let Some(shape) = &shape {
        controls::set_stick(user, port, shape.as_ref())?;
    }
    if let Some(dead) = dead {
        controls::set_dead_zone(user, port, Some(dead))?;
    }
    let now = controls::stick(user, port);
    if now.calibrated || now.dead != USUAL_DEAD {
        let shape = shape.unwrap_or_else(|| old.and_then(|old| old.shape));
        settings.gc_gamepad_sticks.insert(port, GamepadStick { gamepad: gamepad.to_owned(), shape });
    } else {
        settings.gc_gamepad_sticks.remove(&port);
    }
    Ok(())
}
