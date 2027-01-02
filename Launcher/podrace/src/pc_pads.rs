// SPDX-License-Identifier: GPL-2.0-or-later
//! The controllers the PC game can read, for its controls page. The game's own runner reports them
//! (`podrace-pc.exe --pads`, Launcher/pc/pads.c), so on Linux they're the ones Wine gives the game,
//! in the same slots.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::pc_input::DEVICES;
use crate::pc_stick::Place;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub vendor: u16,
    pub product: u16,
    /// A GameCube controller that gc2sdl presents as an Xbox one.
    pub gamecube: bool,
    /// The button codes held now, a bit each (Launcher/pc/pads.h).
    pub held: u32,
}

impl Pad {
    /// The type of controller, where the system can say.
    pub fn model(&self) -> Option<[u16; 2]> {
        (self.vendor != 0).then_some([self.vendor, self.product])
    }

    /// What to call an XInput controller.
    pub fn maker(&self) -> &'static str {
        match self.vendor {
            _ if self.gamecube => "GameCube controller",
            0x045e => "Xbox controller",
            0x054c => "PlayStation controller",
            0x057e => "Nintendo controller",
            0x28de => "Steam controller",
            0x2dc8 => "8BitDo controller",
            _ => "Controller",
        }
    }
}

/// The GameCube adapter, for when its ports can't be read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Adapter {
    #[default]
    None,
    Ready,
    /// It isn't on WinUSB.
    NoDriver,
    /// Another program has it.
    Busy,
    /// On Linux: this user may not open it.
    Denied,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    /// Every device has been looked for.
    pub ready: bool,
    /// By device number, less one (crate::pc_input::device).
    pub pads: [Option<Pad>; DEVICES as usize],
    /// Where each one's left stick is, before any calibration.
    pub sticks: [Option<Place>; DEVICES as usize],
    pub adapter: Adapter,
    /// Controllers the system has that the game can't read.
    pub others: Vec<String>,
    pub error: Option<String>,
}

/// What a program says about the controllers, a line at a time.
pub trait Reports: Clone + Default + Send + 'static {
    /// Returns a stick's move, with its device.
    fn read(&mut self, line: &str) -> Option<(u8, Place)>;
    /// The program ended.
    fn stopped(why: String) -> Self;
}

impl Seen {
    /// Another program has the adapter, and it isn't gc2sdl, whose controllers work here too.
    pub fn adapter_taken(&self) -> bool {
        self.adapter == Adapter::Busy && !self.pads.iter().flatten().any(|pad| pad.gamecube)
    }
}

impl Reports for Seen {
    fn read(&mut self, line: &str) -> Option<(u8, Place)> {
        let line = line.trim_end();
        if let Some(names) = line.strip_prefix("others") {
            self.others = names
                .split('\t')
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .collect();
            return None;
        }
        let words: Vec<&str> = line.split(' ').collect();
        let slot = |n: &str| {
            n.parse::<usize>()
                .ok()
                .filter(|n| (1..=DEVICES.into()).contains(n))
                .map(|n| n - 1)
        };
        match words[..] {
            ["ready"] => self.ready = true,
            ["adapter", state] => {
                self.adapter = match state {
                    "ready" => Adapter::Ready,
                    "driver" => Adapter::NoDriver,
                    "busy" => Adapter::Busy,
                    "denied" => Adapter::Denied,
                    _ => Adapter::None,
                }
            }
            ["gone", n] => {
                if let Some(slot) = slot(n) {
                    self.pads[slot] = None;
                    self.sticks[slot] = None;
                }
            }
            ["pad", n, vendor, product, held] => {
                if let (Some(slot), Ok(vendor), Ok(product), Ok(held)) = (
                    slot(n),
                    u16::from_str_radix(vendor, 16),
                    u16::from_str_radix(product, 16),
                    u32::from_str_radix(held, 16),
                ) {
                    self.pads[slot] = Some(Pad { vendor, product, gamecube: [vendor, product] == [0x057e, 0x0337], held });
                }
            }
            ["stick", n, x, y] => {
                if let (Some(slot), Ok(x), Ok(y)) = (slot(n), x.parse(), y.parse()) {
                    self.sticks[slot] = Some([x, y]);
                    return Some((slot as u8 + 1, [x, y]));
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

/// More moves than this without anyone taking them aren't wanted.
const MOVES: usize = 1000;

#[derive(Default)]
struct Shared<S> {
    seen: S,
    moves: Vec<(u8, Place)>,
    child: Option<Child>,
    stopped: bool,
}

/// Watches the controllers until it's dropped.
pub struct Watcher<S: Reports = Seen>(Arc<Mutex<Shared<S>>>);

impl<S: Reports> Watcher<S> {
    /// `command` makes the runner's command. It runs off the UI thread, since Wine's first setup
    /// is slow.
    pub fn start(
        command: impl FnOnce() -> Result<Command, String> + Send + 'static,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let thread = shared.clone();
        std::thread::spawn(move || {
            let result = command().and_then(|command| watch(command, &thread, &wake));
            thread.lock().unwrap().seen = S::stopped(result.err().unwrap_or_else(|| "the check stopped.".into()));
            wake();
        });
        Self(shared)
    }

    pub fn seen(&self) -> S {
        self.0.lock().unwrap().seen.clone()
    }

    #[cfg(all(test, target_os = "linux"))]
    pub fn running(&self) -> bool {
        self.0.lock().unwrap().child.is_some()
    }

    /// Writes to the program. Without one yet, none is started any more, and this is false.
    pub fn tell(&self, line: &str) -> bool {
        let mut shared = self.0.lock().unwrap();
        let Some(child) = &mut shared.child else {
            shared.stopped = true;
            return false;
        };
        child.stdin.as_mut().is_some_and(|stdin| stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).is_ok())
    }

    /// Every place the sticks have been since this was last asked, so that none is missed between two frames.
    pub fn moves(&self) -> Vec<(u8, Place)> {
        std::mem::take(&mut self.0.lock().unwrap().moves)
    }
}

impl<S: Reports> Drop for Watcher<S> {
    fn drop(&mut self) {
        let mut shared = self.0.lock().unwrap();
        shared.stopped = true;
        // Wait too: an update can't replace the runner while it's open.
        if let Some(mut child) = shared.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn watch<S: Reports>(
    mut command: Command,
    shared: &Mutex<Shared<S>>,
    wake: &Arc<dyn Fn() + Send + Sync>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = {
        let mut shared = shared.lock().unwrap();
        if shared.stopped {
            return Ok(());
        }
        // The runner closes when stdin does, so it can't outlive the launcher.
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let output = child.stdout.take();
        shared.child = Some(child);
        output
    };
    for line in output.into_iter().flat_map(|o| BufReader::new(o).lines()) {
        let Ok(line) = line else { break };
        let mut shared = shared.lock().unwrap();
        if let Some(moved) = shared.seen.read(&line) {
            // Many of these come each second, so whoever wants them looks for them.
            if shared.moves.len() >= MOVES {
                shared.moves.clear();
            }
            shared.moves.push(moved);
            continue;
        }
        drop(shared);
        wake();
    }
    // Taken first, so a drop never waits on this thread's wait.
    let child = shared.lock().unwrap().child.take();
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_lines_become_controllers() {
        let mut seen = Seen::default();
        for line in [
            "pad 1 045e 0b13 00000000\r",
            "pad 3 0000 0000 00201000",
            "pad 12 0000 0000 00000010",
            "adapter busy",
            "others\tDualSense",
            "stick 3 -32768 12\r",
            "ready",
        ] {
            seen.read(line);
        }
        assert!(seen.ready);
        assert_eq!(seen.pads[0].unwrap().maker(), "Xbox controller");
        assert_eq!(seen.pads[0].unwrap().model(), Some([0x045e, 0x0b13]));
        assert_eq!(seen.pads[2].unwrap().model(), None);
        assert_eq!(seen.pads[2].unwrap().held, 1 << 21 | 1 << 12);
        assert_eq!(seen.pads[11].unwrap().held, 1 << 4);
        assert_eq!(seen.adapter, Adapter::Busy);
        assert_eq!(seen.others, ["DualSense"]);
        assert_eq!(seen.sticks[2], Some([-32768, 12]));
        assert!(seen.adapter_taken());
        seen.read("pad 2 057e 0337 00001000");
        assert!(!seen.adapter_taken());
        assert_eq!(seen.pads[1].unwrap().maker(), "GameCube controller");
        seen.read("gone 2");
        assert_eq!(seen.read("stick 1 5 6"), Some((1, [5, 6])));
        for line in ["gone 1", "others", "gone 12", "pad 13 0 0 0", "adapter none", "gone 0", "pad 2 x y z", ""] {
            seen.read(line);
        }
        assert_eq!(seen.pads.iter().flatten().count(), 1);
        assert_eq!(seen.adapter, Adapter::None);
        assert!(seen.others.is_empty());
    }
}
