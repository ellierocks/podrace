// SPDX-License-Identifier: GPL-2.0-or-later
//! Where the control sticks are for the GameCube game, for its Controls page. The emulator reports them
//! (`--sticks`, Source/Core/DolphinNoGUI/StickReport.h), so they're what the game would get of each controller.

use std::path::Path;
use std::process::Command;

use crate::pc_pads::Reports;
use crate::pc_stick::Place;

/// The game's own dead zone, in percent of full tilt. Nothing makes it smaller.
pub const USUAL_DEAD: u8 = 15;

/// A port's number in `Seen::read`'s moves when it's the adapter's.
pub const ADAPTER: u8 = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    /// The adapter has been looked for.
    pub ready: bool,
    /// Every gamepad's number and name.
    pub gamepads: Vec<(u8, String)>,
    /// What port 1's and 2's own mappings say.
    pub mapped: [Option<Place>; 2],
    /// Ports 1 and 2 of the adapter.
    pub adapter: [Option<Place>; 2],
    pub error: Option<String>,
}

impl Seen {
    pub fn gamepad(&self, n: u8) -> Option<&str> {
        self.gamepads.iter().find(|(number, _)| *number == n).map(|(_, name)| name.as_str())
    }
}

impl Reports for Seen {
    fn read(&mut self, line: &str) -> Option<(u8, Place)> {
        let line = line.trim_end();
        if let Some(names) = line.strip_prefix("gamepads") {
            self.gamepads = names
                .split('\t')
                .filter_map(|name| {
                    let (n, name) = name.strip_prefix("SDL/")?.split_once('/')?;
                    Some((n.parse().ok()?, name.to_owned()))
                })
                .collect();
            return None;
        }
        let words: Vec<&str> = line.split(' ').collect();
        let slot = |port: &str| match port {
            "1" => Some(0),
            "2" => Some(1),
            _ => None,
        };
        match words[..] {
            ["ready"] => self.ready = true,
            ["gone", port] => {
                if let Some(slot) = slot(port) {
                    self.adapter[slot] = None;
                }
            }
            [what @ ("port" | "adapter"), port, x, y] => {
                if let (Some(slot), Ok(x), Ok(y)) = (slot(port), x.parse(), y.parse()) {
                    let on_adapter = what == "adapter";
                    let places = if on_adapter { &mut self.adapter } else { &mut self.mapped };
                    places[slot] = Some([x, y]);
                    return Some((slot as u8 + 1 + if on_adapter { ADAPTER } else { 0 }, [x, y]));
                }
            }
            _ => {}
        }
        None
    }

    fn stopped(why: String) -> Self {
        Self { error: Some(why), ..Self::default() }
    }
}

pub fn command(emulator: &Path, user: &Path) -> Command {
    let mut command = Command::new(emulator);
    command.arg("--sticks").arg("-u").arg(user);
    for var in ["ORCA_SESSION", STICKS, DEAD_ZONES, GAMEPADS] {
        command.env_remove(var);
    }
    command
}

const STICKS: &str = "PODRACE_GC_STICKS";
const DEAD_ZONES: &str = "PODRACE_GC_DEAD_ZONES";
const GAMEPADS: &str = "PODRACE_GC_GAMEPADS";

/// Gives the emulator what was set for the adapter's ports (InputCommon/StickShape.h). A gamepad's is in
/// GCPadNew.ini (controls::set_stick), so for those it gets the gamepad that was for.
pub fn configure(command: &mut Command, settings: &crate::settings::Settings, user: &Path) {
    let sticks: Vec<_> = settings.gc_adapter_sticks.iter().map(|(port, shape)| shape.encode(*port)).collect();
    let dead_zones = crate::pc_stick::encode_dead_zones(&settings.gc_adapter_dead_zones);
    let gamepads: Vec<_> = settings
        .gc_gamepad_sticks
        .iter()
        .map(|(port, stick)| {
            format!("{port}:SDL/{}/{}", crate::controls::port_bindings(user, *port).gamepad, stick.gamepad)
        })
        .collect();
    for (var, text) in [(STICKS, sticks.join(";")), (DEAD_ZONES, dead_zones), (GAMEPADS, gamepads.join("\t"))] {
        if text.is_empty() {
            command.env_remove(var);
        } else {
            command.env(var, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::GamepadStick;

    #[test]
    fn the_emulators_lines_become_sticks() {
        let mut seen = Seen::default();
        assert_eq!(seen.read("gamepads\tSDL/0/Xbox Series X/S\tSDL/1/DualSense\r"), None);
        assert_eq!(seen.gamepad(0), Some("Xbox Series X/S"));
        assert_eq!(seen.gamepad(1), Some("DualSense"));
        assert_eq!(seen.read("port 2 -32767 12\r"), Some((2, [-32767, 12])));
        assert_eq!(seen.read("adapter 1 2560 -256"), Some((5, [2560, -256])));
        for line in ["ready", "port 3 1 1", "port 1 x 1", "", "gone 7", "adapter 1"] {
            assert_eq!(seen.read(line), None);
        }
        assert!(seen.ready);
        assert_eq!((seen.mapped, seen.adapter), ([None, Some([-32767, 12])], [Some([2560, -256]), None]));
        seen.read("gone 1");
        seen.read("gamepads");
        assert!(seen.adapter[0].is_none() && seen.gamepads.is_empty());
    }

    #[test]
    fn the_emulator_gets_what_was_set_for_the_adapter() {
        let mut settings = crate::settings::Settings::default();
        let env = |settings: &_| {
            let mut command = Command::new("x");
            configure(&mut command, settings, Path::new("no such folder"));
            [STICKS, DEAD_ZONES, GAMEPADS].map(|var| {
                let value = command.get_envs().find(|(k, _)| *k == var).and_then(|(_, v)| v);
                value.map(|v| v.to_string_lossy().into_owned())
            })
        };
        assert_eq!(env(&settings), [None, None, None]);
        let shape = crate::pc_stick::Shape { rest: [3, 4], ways: [[5, 6]; 8] };
        settings.gc_adapter_sticks.insert(2, shape);
        settings.gc_adapter_dead_zones.extend([(1, 20), (2, 35)]);
        for (port, name) in [(1, "DualSense"), (2, "Xbox 360 Controller")] {
            settings.gc_gamepad_sticks.insert(port, GamepadStick { gamepad: name.into(), shape: None });
        }
        let gamepads = "1:SDL/0/DualSense\t2:SDL/1/Xbox 360 Controller";
        assert_eq!(env(&settings), [Some(shape.encode(2)), Some("1:20,2:35".into()), Some(gamepads.into())]);
    }
}
