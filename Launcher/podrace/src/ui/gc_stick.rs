//! The stick of the GameCube game's port 1 or 2, on its Controls page. A controller in the GameCube adapter plays a
//! port before its gamepad does, so the card is about that one while it's plugged in.

use super::stick_card::{done, feed, stick_card, DeadView, StickControl, StickView};
use super::*;
use crate::gc_sticks::{self, ADAPTER, USUAL_DEAD};
use crate::pc_stick::{safe_dead_zone, Rolling, Shape, Step, GATE};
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
        for port in [1, 2] {
            self.follow_gamepad(port, &seen);
        }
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
        if now.is_none() || self.binding.is_some() || self.gc_rolling.as_ref().is_some_and(|r| r.device != device) {
            self.gc_rolling = None;
        }
        if let (Some(rolling), Some(now)) = (&mut self.gc_rolling, now) {
            feed(rolling, moves, now);
            if let Step::Done(found) = rolling.step() {
                self.gc_rolling = None;
                // Full tilt is nearer on a gamepad (Shape::gate).
                let least = |ways: [f32; 8]| ways.into_iter().fold(f32::MAX, f32::min);
                let nearer = if on_adapter { 1.0 } else { least(found.shape.gate()) / least(found.shape.reach()).min(1.0) };
                let dead = safe_dead_zone(found.off / nearer, USUAL_DEAD);
                self.notice = Some(done(dead, USUAL_DEAD));
                self.set_gc_stick(port, &source, Some(Some(found.shape)), Some(dead));
            }
        }
        let (saved, percent) = match &source {
            Source::Adapter => (
                self.settings.gc_adapter_sticks.get(&port).copied(),
                self.settings.gc_adapter_dead_zones.get(&port).copied().unwrap_or(USUAL_DEAD),
            ),
            Source::Gamepad(_) => {
                let stick = controls::stick(&self.dirs.user, port);
                let kept = self.settings.gc_gamepad_sticks.get(&port).and_then(|s| s.shape);
                (kept.filter(|_| stick.calibrated), stick.dead)
            }
        };
        let view = StickView {
            saved: saved.as_ref(),
            another: false,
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
            Some(StickControl::Start) => self.gc_rolling = Some(Rolling::new(device, on_adapter)),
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
        let user = &self.dirs.user;
        let saved = shape
            .map_or(Ok(()), |shape| controls::set_stick(user, port, shape.as_ref()))
            .and_then(|()| dead.map_or(Ok(()), |dead| controls::set_dead_zone(user, port, Some(dead))));
        if let Err(e) = saved {
            self.error = Some(format!("Couldn't save the stick: {e}"));
            return;
        }
        let stick = self.settings.gc_gamepad_sticks.entry(port).or_insert_with(|| GamepadStick {
            gamepad: gamepad.clone(),
            shape: None,
            dead: None,
            in_use: true,
        });
        if stick.gamepad != *gamepad {
            *stick = GamepadStick { gamepad: gamepad.clone(), shape: None, dead: None, in_use: true };
        }
        stick.shape = shape.unwrap_or(stick.shape);
        stick.dead = dead.or(stick.dead).filter(|&dead| dead != USUAL_DEAD);
        if stick.shape.is_none() && stick.dead.is_none() {
            self.settings.gc_gamepad_sticks.remove(&port);
        }
    }

    /// Takes what was set for a port's gamepad off while another type is connected in its place, and puts it back with
    /// the first one.
    fn follow_gamepad(&mut self, port: u8, seen: &gc_sticks::Seen) {
        let Some(stick) = self.settings.gc_gamepad_sticks.get_mut(&port) else { return };
        let n = controls::port_bindings(&self.dirs.user, port).gamepad;
        let Some(here) = seen.gamepad(n).map(|name| name == stick.gamepad).filter(|&here| here != stick.in_use) else {
            return;
        };
        let (shape, dead) = if here { (stick.shape, stick.dead) } else { (None, None) };
        let user = &self.dirs.user;
        let saved = controls::set_stick(user, port, shape.as_ref()).and_then(|()| controls::set_dead_zone(user, port, dead));
        if saved.is_ok() {
            stick.in_use = here;
        }
    }
}
