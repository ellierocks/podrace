// SPDX-License-Identifier: GPL-2.0-or-later
//! What each player holds, in a window of its own for OBS.
//!
//! The games tell the launcher what they got in the step on screen (Launcher/pc/show-input.c and
//! Source/Core/Core/Rollback/ShowInput.cpp), to a port that is open for as long as the launcher is. So
//! it shows a partner, a replay and a run watched live too. The window is a process of its own,
//! `podrace --input-window`, so that a game in front of the launcher never slows it down. It reads
//! lines: `S` and the settings, or `H` and what is held. It writes where it was moved to.

use std::io::{BufRead, BufReader, Write};
use std::net::UdpSocket;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::pad_art::{self, Art};

pub const ARGUMENT: &str = "--input-window";
/// After it when the window runs through obs-gamecapture.
const CAPTURED: &str = "--captured";
/// What OBS's Game Capture lists the window as.
const CAPTURE_NAME: &str = "podrace-input-display";
/// OBS hears from a captured window only when it draws, and drops one that is quiet for 5 seconds.
const CAPTURED_REDRAW: Duration = Duration::from_millis(250);
/// Where the games send it.
pub const PORT_VAR: &str = "PODRACE_INPUT_PORT";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// As the Input display mod is in the game.
    #[default]
    Podrace,
    GameCube,
    Xbox,
    PlayStation,
    Keyboard,
}

pub const LOOKS: [(Look, &str); 5] = [
    (Look::Podrace, "Podrace"),
    (Look::GameCube, "GameCube"),
    (Look::Xbox, "Xbox"),
    (Look::PlayStation, "PlayStation"),
    (Look::Keyboard, "Keyboard"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Players {
    #[default]
    One,
    Two,
    Both,
}

impl Players {
    fn shown(self) -> &'static [usize] {
        match self {
            Self::One => &[0],
            Self::Two => &[1],
            Self::Both => &[0, 1],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub look: Look,
    pub players: Players,
    /// L and R, which only Free Play uses.
    pub shoulders: bool,
    /// What is written on the buttons, in the looks where they can do without.
    pub labels: bool,
    /// In percent.
    pub size: u16,
    pub on_top: bool,
    pub back: [u8; 3],
    /// Where the window was, on systems that say.
    pub place: Option<[i32; 2]>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            look: Look::default(),
            players: Players::default(),
            shoulders: false,
            labels: true,
            size: 100,
            on_top: false,
            back: [0; 3],
            place: None,
        }
    }
}

impl Options {
    pub const SIZES: std::ops::RangeInclusive<u16> = 50..=300;

    /// The picture's own size, without the player's `size`.
    pub fn space(&self) -> egui::Vec2 {
        let one = pad_art::space(self.look, self.shoulders);
        let count = self.players.shown().len() as f32;
        egui::vec2(one.x * count + BETWEEN * (count - 1.0), one.y) + egui::Vec2::splat(2.0 * AROUND)
    }

    fn window(&self) -> egui::Vec2 {
        let size = self.size.clamp(*Self::SIZES.start(), *Self::SIZES.end());
        (self.space() * f32::from(size) / 100.0).round()
    }
}

/// Between two players, and around everything.
const BETWEEN: f32 = 28.0;
const AROUND: f32 = 10.0;

/// What one player holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held {
    /// 1 jump, 2 attack, 4 special, 8 tag, 16 Start, 32 L, 64 R.
    pub buttons: u8,
    /// 0 to 255 with 128 in the middle, right and down positive.
    pub stick: [u8; 2],
}

impl Default for Held {
    fn default() -> Self {
        Self { buttons: 0, stick: [128; 2] }
    }
}

impl Held {
    pub fn has(&self, button: usize) -> bool {
        self.buttons & 1 << button != 0
    }

    /// Where the stick is, -1 to 1 each way.
    pub fn tilt(&self) -> egui::Vec2 {
        let push = |byte: u8| ((f32::from(byte) - 128.0) / 127.0).max(-1.0);
        egui::vec2(push(self.stick[0]), push(self.stick[1]))
    }
}

/// A game's datagram.
fn read(data: &[u8]) -> Option<[Held; 2]> {
    let pads = data.strip_prefix(b"PIN1")?;
    let [a, b, c, d, e, f] = *<&[u8; 6]>::try_from(pads).ok()?;
    Some([Held { buttons: a, stick: [b, c] }, Held { buttons: d, stick: [e, f] }])
}

/// A window's line of what is held, and back.
fn line(held: &[Held; 2]) -> String {
    let bytes = held.iter().flat_map(|h| [h.buttons, h.stick[0], h.stick[1]]);
    std::iter::once("H".into()).chain(bytes.map(|b| format!("{b:02x}"))).chain(["\n".into()]).collect::<String>()
}

fn read_line(text: &str) -> Option<[Held; 2]> {
    let number = u64::from_str_radix(text, 16).ok().filter(|_| text.len() == 12)?;
    let bytes = number.to_be_bytes();
    read(&[b"PIN1", &bytes[2..]].concat())
}

/// How each button looked and when that changed, for the looks that move.
#[derive(Clone, Copy, Debug, Default)]
pub struct Moving {
    held: [Held; 2],
    changed: [[Option<Instant>; pad_art::PARTS]; 2],
}

impl Moving {
    pub fn set(&mut self, held: [Held; 2], now: Instant) {
        for (player, changed) in self.changed.iter_mut().enumerate() {
            let (before, after) = (self.held[player], held[player]);
            for (part, at) in changed.iter_mut().enumerate() {
                let was = |h: &Held| if part == pad_art::STICK { h.stick != [128; 2] } else { h.has(part) };
                if was(&before) != was(&after) {
                    *at = Some(now);
                }
            }
        }
        self.held = held;
    }

    /// Draws it in the middle of `rect`, as big as fits. True while something still moves.
    pub fn draw(&self, ui: &egui::Ui, rect: egui::Rect, options: &Options, art: &Art, now: Instant) -> bool {
        let space = options.space();
        let scale = (rect.width() / space.x).min(rect.height() / space.y);
        let mut at = rect.center() + (egui::Vec2::splat(AROUND) - space / 2.0) * scale;
        let mut moves = false;
        for &player in options.players.shown() {
            let steps = self.changed[player].map(|at| {
                let steps = at.map_or(f32::INFINITY, |at| now.saturating_duration_since(at).as_secs_f32() * 60.0);
                moves |= options.look == Look::Podrace && steps < pad_art::MOVES;
                steps
            });
            let view = pad_art::View { at, scale, back: options.back, shoulders: options.shoulders, labels: options.labels, player };
            pad_art::draw(ui, art, options.look, &view, &self.held[player], &steps);
            at.x += (pad_art::space(options.look, options.shoulders).x + BETWEEN) * scale;
        }
        moves
    }
}

// --- The launcher's side

#[derive(Default)]
struct Shared {
    held: [Held; 2],
    window: Option<ChildStdin>,
    /// Goes up with each window, so that one that closes doesn't take the next with it.
    number: u32,
    place: Option<[i32; 2]>,
}

impl Shared {
    fn tell(&mut self, line: &str) {
        if self.window.as_mut().is_some_and(|w| w.write_all(line.as_bytes()).and_then(|()| w.flush()).is_err()) {
            self.window = None;
        }
    }

    fn hold(&mut self, held: [Held; 2]) {
        if self.held != held {
            self.held = held;
            self.tell(&line(&held));
        }
    }
}

/// Hears the games, for as long as the launcher is open.
pub struct Inputs {
    #[cfg(test)]
    port: u16,
    shared: Arc<Mutex<Shared>>,
    volume: Arc<AtomicU8>,
}

/// No volume chosen, so the games keep the one they have.
const NO_VOLUME: u8 = u8::MAX;

static PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

/// Has a game that somebody plays or watches say what is held.
pub fn ask(command: &mut Command) {
    match PORT.get() {
        Some(port) => command.env(PORT_VAR, port.to_string()),
        None => command.env_remove(PORT_VAR),
    };
}

/// A game that says nothing for this long isn't playing, so nothing is held.
const SILENCE: Duration = Duration::from_millis(700);

impl Inputs {
    /// None without a port, which leaves the window out.
    pub fn listen() -> Option<Self> {
        let socket = UdpSocket::bind(("127.0.0.1", 0)).ok()?;
        let port = socket.local_addr().ok()?.port();
        let _ = PORT.set(port);
        socket.set_read_timeout(Some(SILENCE)).ok()?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let volume = Arc::new(AtomicU8::new(NO_VOLUME));
        let (weak, level) = (Arc::downgrade(&shared), volume.clone());
        std::thread::spawn(move || {
            let mut data = [0; 64];
            loop {
                let heard = socket.recv_from(&mut data);
                let Some(shared) = weak.upgrade() else { return };
                match heard {
                    Ok((size, game)) => {
                        if let Some(held) = read(&data[..size]) {
                            let level = level.load(Ordering::Relaxed);
                            if level != NO_VOLUME {
                                // Launcher/pc/show-input.c reads it. Dolphin doesn't listen.
                                let _ = socket.send_to(&[b'P', b'V', b'O', b'L', level], game);
                            }
                            shared.lock().unwrap().hold(held);
                        }
                    }
                    Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                        shared.lock().unwrap().hold(Default::default());
                    }
                    // Windows says so when something else on this computer went away.
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        });
        Some(Self {
            #[cfg(test)]
            port,
            shared,
            volume,
        })
    }

    /// How loud a PC game that is open plays, from 0 to 100.
    pub fn set_volume(&self, volume: Option<u8>) {
        self.volume.store(volume.map_or(NO_VOLUME, |v| v.min(100)), Ordering::Relaxed);
    }

    pub fn held(&self) -> [Held; 2] {
        self.shared.lock().unwrap().held
    }

    pub fn open(&self) -> bool {
        self.shared.lock().unwrap().window.is_some()
    }

    /// Where the window was moved to, once.
    pub fn moved(&self) -> Option<[i32; 2]> {
        self.shared.lock().unwrap().place.take()
    }

    /// Through obs-gamecapture when `capture`, if that is installed.
    pub fn show(&self, options: &Options, capture: bool, wake: Arc<dyn Fn() + Send + Sync>) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut command = Command::new(exe);
        command.arg(ARGUMENT);
        if capture && crate::capture::find_capture().is_some() {
            command.arg(CAPTURED).env("OBS_VKCAPTURE_NAME", CAPTURE_NAME);
            // A Wayland window behind a fullscreen game isn't asked to draw, so OBS would get nothing new.
            // An X11 one draws whenever it likes.
            if std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty()) {
                command.env_remove("WAYLAND_DISPLAY").env_remove("WAYLAND_SOCKET");
            }
            command = crate::capture::wrap(command, true, None);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let out = child.stdout.take().unwrap();
        let mut shared = self.shared.lock().unwrap();
        shared.window = child.stdin.take();
        shared.number += 1;
        let (number, held) = (shared.number, shared.held);
        shared.tell(&settings_line(options));
        shared.tell(&line(&held));
        let shared = Arc::downgrade(&self.shared);
        std::thread::spawn(move || {
            follow(child, out, |place| {
                let Some(shared) = shared.upgrade() else { return };
                let mut shared = shared.lock().unwrap();
                if shared.number == number {
                    match place {
                        Some(place) => shared.place = Some(place),
                        None => shared.window = None,
                    }
                    wake();
                }
            });
        });
        Ok(())
    }

    /// New options, for the window that is open.
    pub fn tell(&self, options: &Options) {
        self.shared.lock().unwrap().tell(&settings_line(options));
    }

    /// The window goes when nothing talks to it anymore, so also when the launcher ends.
    pub fn close(&self) {
        self.shared.lock().unwrap().window = None;
    }
}

fn settings_line(options: &Options) -> String {
    format!("S{}\n", serde_json::to_string(options).unwrap())
}

/// Says each place that the window writes, then None once it is gone.
fn follow(mut child: Child, out: impl std::io::Read, say: impl Fn(Option<[i32; 2]>)) {
    for line in BufReader::new(out).lines().map_while(Result::ok) {
        let numbers: Vec<i32> = line.split(' ').filter_map(|n| n.parse().ok()).collect();
        if let Ok(place) = numbers.try_into() {
            say(Some(place));
        }
    }
    let _ = child.wait();
    say(None);
}

// --- The window's side

struct Window {
    told: Arc<Mutex<Told>>,
    options: Options,
    moving: Moving,
    art: Art,
    place: Option<[i32; 2]>,
    captured: bool,
}

struct Told {
    options: Options,
    held: Vec<([Held; 2], Instant)>,
}

/// `podrace --input-window`: runs the window until it is closed, or the launcher is.
pub fn main() -> Option<eframe::Result<()>> {
    if std::env::args_os().nth(1)? != ARGUMENT {
        return None;
    }
    let captured = std::env::args_os().nth(2).is_some_and(|arg| arg == CAPTURED);
    let mut lines = BufReader::new(std::io::stdin()).lines().map_while(Result::ok);
    let options: Options = serde_json::from_str(lines.next()?.strip_prefix('S')?).ok()?;
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Podrace input display")
        .with_app_id("podrace-input-display")
        .with_icon(crate::icon())
        .with_inner_size(options.window())
        .with_decorations(false)
        // One size also keeps it floating on a tiling desktop.
        .with_resizable(false)
        .with_window_level(level(&options));
    if let Some([x, y]) = options.place {
        viewport = viewport.with_position([x as f32, y as f32]);
    }
    let mut native = eframe::NativeOptions { viewport, ..Default::default() };
    // Nor may waiting for the screen hold up what OBS gets.
    native.glow_options.vsync = !captured;
    let run = move |cc: &eframe::CreationContext<'_>| -> Box<dyn eframe::App> {
        crate::ui::style(&cc.egui_ctx);
        let told = Arc::new(Mutex::new(Told { options: options.clone(), held: Vec::new() }));
        let (heard, ctx) = (told.clone(), cc.egui_ctx.clone());
        std::thread::spawn(move || {
            for line in lines {
                let mut told = heard.lock().unwrap();
                if let Some(held) = line.strip_prefix('H').and_then(read_line) {
                    told.held.push((held, Instant::now()));
                } else if let Some(options) = line.strip_prefix('S').and_then(|s| serde_json::from_str(s).ok()) {
                    told.options = options;
                }
                drop(told);
                ctx.request_repaint();
            }
            std::process::exit(0);
        });
        let art = Art::new(&cc.egui_ctx);
        Box::new(Window { told, options, moving: Moving::default(), art, place: None, captured })
    };
    Some(eframe::run_native("podrace-input-display", native, Box::new(|cc| Ok(run(cc)))))
}

fn level(options: &Options) -> egui::WindowLevel {
    if options.on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    }
}

impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.captured {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint_after(CAPTURED_REDRAW);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let (options, held) = {
            let mut told = self.told.lock().unwrap();
            (told.options.clone(), std::mem::take(&mut told.held))
        };
        for (held, at) in held {
            self.moving.set(held, at);
        }
        if options != self.options {
            if options.window() != self.options.window() {
                // A window of one size takes another only between those of the limits.
                let size = options.window();
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(size));
                ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(size));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                ctx.request_repaint();
            }
            if options.on_top != self.options.on_top {
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level(&options)));
            }
            self.options = options;
        }
        let rect = ctx.content_rect();
        let [r, g, b] = self.options.back;
        ui.painter().rect_filled(rect, 0.0, egui::Color32::from_rgb(r, g, b));
        if self.moving.draw(ui, rect, &self.options, &self.art, Instant::now()) {
            ctx.request_repaint();
        }
        let drag = ui.interact(rect, ui.scope_id().with("window"), egui::Sense::click_and_drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let place = ctx.input(|i| i.viewport().outer_rect).map(|r| [r.min.x as i32, r.min.y as i32]);
        if place.is_some() && place != self.place {
            self.place = place;
            let [x, y] = place.unwrap();
            let mut out = std::io::stdout();
            let _ = writeln!(out, "{x} {y}").and_then(|()| out.flush());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_what_a_game_sends_and_passes_it_on() {
        let inputs = Inputs::listen().unwrap();
        let game = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sent = [Held { buttons: 0x41, stick: [0, 255] }, Held { buttons: 2, stick: [128, 7] }];
        for data in [&b"PIN1\x7f"[..], b"nothing like it", b"PIN1\x41\x00\xff\x02\x80\x07"] {
            game.send_to(data, ("127.0.0.1", inputs.port)).unwrap();
        }
        let began = Instant::now();
        while inputs.held() != sent {
            assert!(began.elapsed() < Duration::from_secs(5), "heard {:?}", inputs.held());
            std::thread::sleep(Duration::from_millis(2));
        }
        // It answers with the volume, once there is one.
        let mut answer = [0; 8];
        game.set_nonblocking(true).unwrap();
        assert!(game.recv(&mut answer).is_err());
        game.set_nonblocking(false).unwrap();
        inputs.set_volume(Some(35));
        game.send_to(b"PIN1\x41\x00\xff\x02\x80\x07", ("127.0.0.1", inputs.port)).unwrap();
        game.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let size = game.recv(&mut answer).unwrap();
        assert_eq!(&answer[..size], b"PVOL\x23");
        // A game that closed holds nothing.
        while inputs.held() != <[Held; 2]>::default() {
            assert!(began.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(read_line(line(&sent).strip_prefix('H').unwrap().trim_end()), Some(sent));
        assert_eq!(read_line("41"), None);
    }

    #[test]
    fn a_stick_reaches_the_edge_both_ways() {
        let tilt = |x, y| Held { buttons: 0, stick: [x, y] }.tilt();
        assert_eq!(tilt(128, 128), egui::Vec2::ZERO);
        assert_eq!(tilt(0, 255), egui::vec2(-1.0, 1.0));
    }

    #[test]
    fn the_window_is_as_wide_as_what_it_shows() {
        let one = Options::default();
        let both = Options { players: Players::Both, ..one.clone() };
        let large = Options { size: 200, ..one.clone() };
        assert!(both.window().x > one.window().x * 1.8 && both.window().y == one.window().y);
        assert_eq!(large.window(), one.space() * 2.0);
    }
}
