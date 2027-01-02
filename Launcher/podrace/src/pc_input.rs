// SPDX-License-Identifier: GPL-2.0-or-later
use serde::{Deserialize, Serialize};

/// New ones go at the end: settings and the game (Launcher/pc/input.h) count from the start.
pub const ACTIONS: [&str; 11] = [
    "Left",
    "Right",
    "Up",
    "Down",
    "Jump / Confirm",
    "Attack",
    "Force / Special",
    "Tag",
    "Start / Pause",
    "Switch left",
    "Switch right",
];

/// The last action settings had before Free Play's two switches.
pub const START: usize = 8;

type Codes = [u8; ACTIONS.len()];

// Local codes only. Keyboard uses Windows virtual keys, controllers use
// XInput button bit indices, then the sticks and triggers (Launcher/pc/pads.h).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Saved")]
pub struct Player {
    pub controller: Option<u8>,
    pub keys: Codes,
    pub buttons: Codes,
    /// Without a controller chosen, the game also takes the one they press a button on, unless this is set.
    pub keyboard_only: bool,
    /// Their Xbox controller is a GameCube one that gc2sdl presents that way (`Player::found`).
    pub gamecube: bool,
}

/// Bindings as the settings file has them. Before the two switches there were nine of each.
#[derive(Deserialize)]
struct Saved {
    controller: Option<u8>,
    keys: Vec<u8>,
    buttons: Vec<u8>,
    #[serde(default)]
    keyboard_only: bool,
    #[serde(default)]
    gamecube: bool,
}

/// What the game gets: the players, and each calibrated stick by its device number.
#[derive(Clone, Debug)]
pub struct Controls {
    pub players: [Player; 2],
    pub sticks: std::collections::BTreeMap<u8, crate::pc_stick::Shape>,
    /// Dead zones by the same numbers, in percent, where they aren't the usual one.
    pub dead_zones: std::collections::BTreeMap<u8, u8>,
}

/// The PC game's usual dead zone, in percent of full tilt (pad_dead_zone in Launcher/pc/pad-reports.h).
pub const USUAL_DEAD: u8 = 24;

impl TryFrom<Saved> for Player {
    type Error = String;
    fn try_from(saved: Saved) -> Result<Self, String> {
        let defaults = default_buttons(device(saved.controller).0);
        let buttons = [[defaults[9], defaults[10]], [20, 21], [22, 23], [24, 25], [2, 3], [0, 1]];
        let keys = [*b"QE", [100, 102], *b"12", *b"34", *b"56", *b"78", *b"90", *b"ZX", *b"CV", *b"BN"];
        Ok(Self {
            controller: saved.controller,
            keys: with_switches(&saved.keys, &keys)?,
            buttons: with_switches(&saved.buttons, &buttons)?,
            keyboard_only: saved.keyboard_only,
            gamecube: saved.gamecube,
        })
    }
}

/// Gives bindings from before the switches the first of `pairs` they don't use.
fn with_switches(saved: &[u8], pairs: &[[u8; 2]]) -> Result<Codes, String> {
    if saved.len() != START + 1 {
        return Codes::try_from(saved).map_err(|_| format!("{} bindings", saved.len()));
    }
    let free = pairs.iter().find(|pair| !pair.iter().any(|code| saved.contains(code)));
    let mut codes = Codes::default();
    codes[..=START].copy_from_slice(saved);
    codes[START + 1..].copy_from_slice(free.unwrap_or(&pairs[0]));
    Ok(codes)
}

/// What new players get. K jumps and J attacks, as in the game without Podrace and in its own hints.
pub fn defaults(port: usize) -> Player {
    Player {
        controller: None,
        keys: if port == 0 {
            [b'A', b'D', b'W', b'S', b'K', b'J', b'L', b'I', 27, b'Q', b'E']
        } else {
            [37, 39, 38, 40, 97, 98, 99, 101, 113, 100, 102]
        },
        buttons: default_buttons(Kind::Xbox),
        keyboard_only: false,
        gamecube: false,
    }
}

/// Jump, attack, the Force, tag and the switches, where the game puts them on each console's controller.
pub fn default_buttons(kind: Kind) -> Codes {
    match kind {
        Kind::GameCube => [16, 17, 18, 19, 12, 13, 14, 15, 4, 20, 21],
        _ => [16, 17, 18, 19, 12, 14, 13, 15, 4, 8, 9],
    }
}

/// What a player plays on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Keyboard,
    Xbox,
    GameCube,
    PlayStation,
}

/// Device numbers past the keyboard, four of each kind (Launcher/pc/devices.h).
pub const DEVICES: u8 = 12;

/// A controller's kind and its number among those.
pub fn device(controller: Option<u8>) -> (Kind, u8) {
    match controller {
        None | Some(0) => (Kind::Keyboard, 1),
        Some(n @ 1..=4) => (Kind::Xbox, n),
        Some(n @ 5..=8) => (Kind::GameCube, n - 4),
        Some(n) => (Kind::PlayStation, n - 8),
    }
}

const BUTTONS: [(u8, &str); 24] = [
    (16, "Stick left"),
    (17, "Stick right"),
    (18, "Stick up"),
    (19, "Stick down"),
    (0, "D-pad up"),
    (1, "D-pad down"),
    (2, "D-pad left"),
    (3, "D-pad right"),
    (12, "A"),
    (13, "B"),
    (14, "X"),
    (15, "Y"),
    (8, "LB"),
    (9, "RB"),
    (20, "LT"),
    (21, "RT"),
    (4, "Start"),
    (5, "Back"),
    (6, "LS"),
    (7, "RS"),
    (22, "Right stick left"),
    (23, "Right stick right"),
    (24, "Right stick up"),
    (25, "Right stick down"),
];

/// A button's name on this kind of controller, or None if it has no such button.
fn button(kind: Kind, code: u8, xbox: &'static str) -> Option<&'static str> {
    Some(match (kind, code) {
        (Kind::GameCube, 5..=8) => return None,
        (Kind::GameCube, 9) => "Z",
        (Kind::GameCube, 20) => "L",
        (Kind::GameCube, 21) => "R",
        (Kind::GameCube, 22) => "C-stick left",
        (Kind::GameCube, 23) => "C-stick right",
        (Kind::GameCube, 24) => "C-stick up",
        (Kind::GameCube, 25) => "C-stick down",
        (Kind::PlayStation, 12) => "Cross",
        (Kind::PlayStation, 13) => "Circle",
        (Kind::PlayStation, 14) => "Square",
        (Kind::PlayStation, 15) => "Triangle",
        (Kind::PlayStation, 8) => "L1",
        (Kind::PlayStation, 9) => "R1",
        (Kind::PlayStation, 20) => "L2",
        (Kind::PlayStation, 21) => "R2",
        (Kind::PlayStation, 4) => "Options",
        (Kind::PlayStation, 5) => "Share",
        (Kind::PlayStation, 6) => "L3",
        (Kind::PlayStation, 7) => "R3",
        _ => xbox,
    })
}

pub fn choices(kind: Kind) -> Vec<(u8, String)> {
    if kind != Kind::Keyboard {
        return BUTTONS
            .into_iter()
            .filter_map(|(code, xbox)| Some((code, button(kind, code, xbox)?.into())))
            .collect();
    }
    let mut keys: Vec<_> = [
        (13, "Enter"),
        (27, "Esc"),
        (32, "Space"),
        (9, "Tab"),
        (16, "Shift"),
        (17, "Ctrl"),
        (8, "Backspace"),
        (20, "Caps Lock"),
        (33, "Page Up"),
        (34, "Page Down"),
        (35, "End"),
        (36, "Home"),
        (45, "Insert"),
        (46, "Delete"),
        (106, "Num *"),
        (107, "Num +"),
        (109, "Num -"),
        (110, "Num ."),
        (111, "Num /"),
        (37, "Left"),
        (39, "Right"),
        (38, "Up"),
        (40, "Down"),
    ]
    .into_iter()
    .map(|(code, name)| (code, name.to_owned()))
    .collect();
    keys.extend(
        (b'A'..=b'Z')
            .chain(b'0'..=b'9')
            .map(|k| (k, char::from(k).to_string())),
    );
    keys.extend((0..10).map(|n| (96 + n, format!("Num {n}"))));
    keys.extend((1..=12).map(|n| (111 + n, format!("F{n}"))));
    keys.extend(SYMBOLS.map(|(code, us)| (code, symbol(code, us).to_string())));
    keys
}

/// Keys whose symbol depends on the keyboard layout, with a US keyboard's.
const SYMBOLS: [(u8, char); 11] = [
    (0xba, ';'),
    (0xbb, '='),
    (0xbc, ','),
    (0xbd, '-'),
    (0xbe, '.'),
    (0xbf, '/'),
    (0xc0, '`'),
    (0xdb, '['),
    (0xdc, '\\'),
    (0xdd, ']'),
    (0xde, '\''),
];

#[cfg(windows)]
fn symbol(code: u8, us: char) -> char {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_CHAR};
    // The high bit marks a dead key.
    let found = unsafe { MapVirtualKeyW(code.into(), MAPVK_VK_TO_CHAR) } & 0x7fff_ffff;
    char::from_u32(found)
        .filter(|c| !c.is_control())
        .unwrap_or(us)
}

#[cfg(not(windows))]
fn symbol(_code: u8, us: char) -> char {
    us
}

pub fn name(kind: Kind, code: u8) -> String {
    choices(kind)
        .into_iter()
        .find(|(c, _)| *c == code)
        .map_or_else(|| "None".into(), |(_, name)| name)
}

/// The keys or buttons held, a bit for each code.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held([u64; 4]);

impl Held {
    pub fn pad(bits: u32) -> Self {
        Self([bits.into(), 0, 0, 0])
    }

    pub fn add(&mut self, code: u8) {
        self.0[usize::from(code / 64)] |= 1 << (code % 64);
    }

    pub fn has(&self, code: u8) -> bool {
        self.0[usize::from(code / 64)] & 1 << (code % 64) != 0
    }

    /// The first code pressed since `self`, which forgets codes as they're let go. So a button
    /// that was already down has to be let go and pressed again.
    pub fn pressed(&mut self, now: &Held) -> Option<u8> {
        let new = (0..=255).find(|&code| now.has(code) && !self.has(code));
        for (before, now) in self.0.iter_mut().zip(now.0) {
            *before &= now;
        }
        new
    }
}

/// The bindable keys held now, by the codes the game reads them with.
#[cfg(windows)]
pub fn keys_held(ctx: &eframe::egui::Context) -> Held {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let mut held = Held::default();
    // egui can't tell the numpad's digits from the others.
    if ctx.input(|i| i.focused) {
        for (code, _) in choices(Kind::Keyboard) {
            if unsafe { GetAsyncKeyState(code.into()) } < 0 {
                held.add(code);
            }
        }
    }
    held
}

#[cfg(not(windows))]
pub fn keys_held(ctx: &eframe::egui::Context) -> Held {
    use eframe::egui::Event;
    ctx.input(|i| {
        let mut held = Held::default();
        // A tap can start and end within one frame.
        let taps = i.events.iter().filter_map(|e| match e {
            Event::Key {
                key, pressed: true, ..
            } => Some(*key),
            _ => None,
        });
        for code in i.keys_down.iter().copied().chain(taps).filter_map(key_code) {
            held.add(code);
        }
        if i.modifiers.shift {
            held.add(16);
        }
        if i.modifiers.ctrl {
            held.add(17);
        }
        held
    })
}

#[cfg(any(test, not(windows)))]
fn key_code(key: eframe::egui::Key) -> Option<u8> {
    use eframe::egui::Key;
    let name = match key {
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::Escape => "Esc",
        Key::PageUp => "Page Up",
        Key::PageDown => "Page Down",
        Key::Semicolon => ";",
        Key::Equals => "=",
        Key::Comma => ",",
        Key::Minus => "-",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backtick => "`",
        Key::OpenBracket => "[",
        Key::Backslash => "\\",
        Key::CloseBracket => "]",
        Key::Quote => "'",
        // Letters, digits, F keys, Enter, Space and the rest share their names.
        _ => key.name(),
    };
    choices(Kind::Keyboard)
        .into_iter()
        .find(|(_, n)| n == name)
        .map(|(code, _)| code)
}

impl Player {
    pub fn kind(&self) -> Kind {
        match device(self.controller).0 {
            Kind::Xbox if self.gamecube => Kind::GameCube,
            kind => kind,
        }
    }

    /// What their controller turned out to be, now that it's connected.
    pub fn found(&mut self, pads: &[Option<crate::pc_pads::Pad>]) {
        if let Some(n) = self.numbered().filter(|n| pads.get(usize::from(*n) - 1).is_none_or(Option::is_none)) {
            // Those numbers went by which controllers there were, in the order of their ports.
            let ports = (5..=8).filter(|port| pads.get(usize::from(*port) - 1).is_some_and(Option::is_some));
            if let Some(port) = ports.into_iter().nth(usize::from(n) - 1) {
                (self.controller, self.gamecube) = (Some(port), false);
            }
        }
        let pad = self.controller.and_then(|n| *pads.get(usize::from(n).checked_sub(1)?)?);
        let Some(gamecube) = pad.map(|p| p.gamecube).filter(|g| *g != self.gamecube) else { return };
        self.gamecube = gamecube;
        self.buttons = self.buttons_on(self.kind());
        // LB was the click of L, which is a GameCube controller's own button now.
        let [l, r] = [20, 21];
        if gamecube && !self.buttons.contains(&l) {
            let xbox = default_buttons(Kind::Xbox);
            if self.buttons[START + 1..] == xbox[START + 1..] && !self.buttons.contains(&r) {
                self.buttons[START + 1..].copy_from_slice(&[l, r]);
            } else if let Some(lb) = self.buttons.iter_mut().find(|code| **code == 8) {
                *lb = l;
            }
        }
    }

    /// The number of a GameCube controller that was found as an Xbox one, by gc2sdl or by Wine before Podrace kept
    /// Wine off the adapter.
    fn numbered(&self) -> Option<u8> {
        self.controller.filter(|n| self.gamecube && (1..=4).contains(n))
    }

    /// Who plays when the game starts: without gc2sdl, such a controller is on the adapter's port of that number.
    pub fn on_adapter(mut self, gc2sdl: bool) -> Self {
        if let Some(n) = self.numbered().filter(|_| !gc2sdl) {
            (self.controller, self.gamecube) = (Some(n + 4), false);
        }
        self
    }

    /// Changes device. Buttons left as they came become the new controller's own defaults.
    pub fn choose(&mut self, controller: Option<u8>) {
        let new = device(controller).0;
        if new != Kind::Keyboard {
            self.buttons = self.buttons_on(new);
        }
        self.controller = controller;
        self.keyboard_only = false;
        self.gamecube = false;
    }

    /// Their buttons on this kind of controller.
    fn buttons_on(&self, kind: Kind) -> Codes {
        let untouched = [Kind::Xbox, Kind::GameCube].iter().any(|kind| self.buttons == default_buttons(*kind));
        if untouched { default_buttons(kind) } else { self.buttons }
    }

    /// They haven't said what they play on, so it's the keyboard and the controller they press a button on.
    pub fn automatic(&self) -> bool {
        self.controller.is_none() && !self.keyboard_only
    }

    /// For PODRACE_PC_PADS: the buttons of the controller an automatic player takes.
    pub fn encode_automatic(self) -> String {
        if !self.automatic() {
            return "-".into();
        }
        let codes = [Kind::Xbox, Kind::GameCube].map(|kind| self.buttons_on(kind));
        codes.iter().flatten().map(|code| format!("{code:02x}")).collect()
    }

    /// The bindings for the device in use.
    pub fn codes(&self) -> &Codes {
        if self.controller.is_some() {
            &self.buttons
        } else {
            &self.keys
        }
    }

    pub fn codes_mut(&mut self) -> &mut Codes {
        if self.controller.is_some() {
            &mut self.buttons
        } else {
            &mut self.keys
        }
    }

    /// Binds an action. An action that had the code takes this one's old code, so every action
    /// stays bound.
    pub fn bind(&mut self, action: usize, code: u8) {
        let codes = self.codes_mut();
        if let Some(other) = codes.iter().position(|c| *c == code) {
            codes.swap(action, other);
        } else {
            codes[action] = code;
        }
    }

    pub fn encode(self) -> String {
        let mut output = format!("{:02x}", self.controller.unwrap_or(0));
        for code in self.codes() {
            use std::fmt::Write;
            write!(output, "{code:02x}").unwrap();
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bindings_survive_device_changes_and_reload() {
        let mut s: crate::settings::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.pc_players[0].encode(), "00414457534b4a4c491b5145");
        s.pc_players[1].keys[0] = b'Q';
        s.pc_players[1].controller = Some(2);
        s.pc_players[1].buttons.swap(4, 5);
        let mut loaded: crate::settings::Settings =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(loaded.pc_players[1].encode(), "02101112130e0c0d0f040809");
        loaded.pc_players[1].controller = None;
        assert_eq!(loaded.pc_players[1].keys[0], b'Q');
        assert_eq!(loaded.pc_players[0], defaults(0));
    }

    #[test]
    fn bindings_from_before_the_switches_keep_their_bindings() {
        let load = |keys: [u8; 9], buttons: [u8; 9]| -> Player {
            serde_json::from_value(serde_json::json!({"controller": 6, "keys": keys, "buttons": buttons})).unwrap()
        };
        // Podrace's first keys, where J jumped and K attacked. They stay for those who have them.
        let old = load([65, 68, 87, 83, 74, 75, 76, 73, 27], [16, 17, 18, 19, 12, 13, 14, 15, 4]);
        assert_eq!(old.keys, *b"ADWSJKLI\x1bQE");
        assert_eq!(old.buttons, default_buttons(Kind::GameCube));
        // Whoever already uses those keeps them, and gets the next free pair.
        let mine = load([65, 68, 87, 83, 74, 81, 76, 73, 27], [16, 17, 18, 19, 12, 9, 14, 21, 4]);
        assert_eq!((mine.keys[5], &mine.keys[9..]), (81, &[100, 102][..]));
        assert_eq!((mine.buttons[5], &mine.buttons[9..]), (9, &[22, 23][..]));
        let short = serde_json::json!({"controller": null, "keys": [1, 2], "buttons": [1, 2]});
        assert!(serde_json::from_value::<Player>(short).is_err());
    }

    #[test]
    fn binding_takes_new_presses_and_keeps_every_action_bound() {
        let mut before = Held::pad(1 << 12);
        assert_eq!(before.pressed(&Held::pad(1 << 12)), None);
        assert_eq!(before.pressed(&Held::default()), None);
        assert_eq!(before.pressed(&Held::pad(1 << 12 | 1 << 21)), Some(12));
        let mut quote = Held::default();
        quote.add(222);
        assert_eq!(Held::default().pressed(&quote), Some(222));

        let mut player = defaults(0);
        player.controller = Some(1);
        player.bind(4, 21);
        assert_eq!(player.buttons[4], 21);
        player.bind(4, 14);
        assert_eq!((player.buttons[4], player.buttons[5]), (14, 21));
        assert_eq!(player.keys, defaults(0).keys);
    }

    #[test]
    fn a_new_controller_brings_its_defaults_unless_the_buttons_were_changed() {
        let mut player = defaults(0);
        player.choose(Some(6));
        assert_eq!(player.kind(), Kind::GameCube);
        assert_eq!(player.buttons, default_buttons(Kind::GameCube));
        assert_eq!(name(player.kind(), player.buttons[5]), "B");
        player.choose(None);
        player.choose(Some(9));
        assert_eq!(player.buttons, default_buttons(Kind::PlayStation));
        assert_eq!(name(player.kind(), player.buttons[5]), "Square");
        player.bind(4, 9);
        let mine = player.buttons;
        player.choose(Some(5));
        assert_eq!(player.buttons, mine);
        assert_eq!(player.encode(), "05101112130" .to_owned() + "90e0d0f04080c");
        assert_eq!(device(Some(DEVICES)), (Kind::PlayStation, 4));
    }

    #[test]
    fn a_gamecube_controller_from_gc2sdl_gets_its_own_buttons() {
        let pad = |gamecube| [Some(crate::pc_pads::Pad { gamecube, ..Default::default() })];
        let mut player = defaults(0);
        player.found(&pad(true));
        assert_eq!(player, defaults(0), "they haven't chosen it");
        player.choose(Some(1));
        player.found(&[None]);
        assert_eq!(player.kind(), Kind::Xbox);
        player.found(&pad(true));
        assert_eq!((player.kind(), player.buttons), (Kind::GameCube, default_buttons(Kind::GameCube)));
        assert_eq!(player.encode(), "01101112130c0d0e0f041415");
        let saved = serde_json::to_string(&player).unwrap();
        assert_eq!(serde_json::from_str::<Player>(&saved).unwrap(), player);
        // An Xbox controller in its place.
        player.found(&pad(false));
        assert_eq!((player.kind(), player.buttons), (Kind::Xbox, default_buttons(Kind::Xbox)));

        // Buttons set by hand stay, but for LB, which no GameCube controller has.
        player.bind(5, 13);
        player.found(&pad(true));
        assert_eq!(player.buttons, default_buttons(Kind::GameCube));
        player.found(&pad(false));
        player.bind(4, 8);
        player.found(&pad(true));
        assert_eq!((player.buttons[4], player.buttons[10]), (20, 9));
    }

    #[test]
    fn a_controller_wine_numbered_goes_back_to_its_port() {
        let numbered = |n| {
            let mut player = defaults(0);
            player.choose(Some(n));
            player.gamecube = true;
            player.buttons = default_buttons(Kind::GameCube);
            player.bind(4, 9);
            player
        };
        let seen = |devices: &[usize]| {
            let mut pads = [None; DEVICES as usize];
            devices.iter().for_each(|n| pads[n - 1] = Some(crate::pc_pads::Pad::default()));
            pads
        };
        let found = |n, devices: &[usize]| {
            let mut player = numbered(n);
            player.found(&seen(devices));
            assert_eq!(player.buttons, numbered(n).buttons);
            player.controller
        };
        assert_eq!([found(1, &[5, 6]), found(2, &[5, 6])], [Some(5), Some(6)]);
        // The only one, in port 3.
        assert_eq!(found(1, &[7]), Some(7));
        // The second isn't there yet, or none is.
        assert_eq!([found(2, &[5]), found(1, &[]), found(1, &[9])], [Some(2), Some(1), Some(1)]);

        assert_eq!(numbered(2).on_adapter(false).encode()[..2], *"06");
        assert_eq!(numbered(2).on_adapter(true), numbered(2));
        let mut xbox = defaults(0);
        xbox.choose(Some(1));
        assert_eq!(xbox.on_adapter(false), xbox);
        xbox.found(&seen(&[5]));
        assert_eq!(xbox.controller, Some(1));
    }

    #[test]
    fn a_player_who_chose_nothing_can_pick_up_a_controller() {
        let old = serde_json::json!({"controller": null, "keys": defaults(0).keys, "buttons": defaults(0).buttons});
        let mut player: Player = serde_json::from_value(old).unwrap();
        assert!(player.automatic());
        assert_eq!(player.encode_automatic(), "101112130c0e0d0f040809101112130c0d0e0f041415");
        player.buttons.swap(4, 5);
        assert_eq!(player.encode_automatic(), "101112130e0c0d0f040809".repeat(2));
        player.keyboard_only = true;
        assert_eq!(player.encode_automatic(), "-");
        let saved = serde_json::to_string(&player).unwrap();
        assert_eq!(serde_json::from_str::<Player>(&saved).unwrap(), player);
        player.choose(None);
        assert!(player.automatic());
        player.choose(Some(5));
        assert_eq!(player.encode_automatic(), "-");
    }

    #[test]
    fn every_code_has_one_name() {
        for kind in [Kind::Keyboard, Kind::Xbox, Kind::GameCube, Kind::PlayStation] {
            let mut codes: Vec<u8> = choices(kind).into_iter().map(|(c, _)| c).collect();
            let count = codes.len();
            codes.sort();
            codes.dedup();
            assert_eq!(codes.len(), count);
        }
        use eframe::egui::Key;
        assert_eq!(key_code(Key::A), Some(b'A'));
        assert_eq!(key_code(Key::Num7), Some(b'7'));
        assert_eq!(key_code(Key::F12), Some(123));
        assert_eq!(key_code(Key::Enter), Some(13));
        assert_eq!(key_code(Key::ArrowUp), Some(38));
        for key in [
            Key::Backspace,
            Key::Delete,
            Key::Home,
            Key::End,
            Key::Insert,
            Key::Tab,
            Key::Space,
        ] {
            assert!(key_code(key).is_some(), "{key:?}");
        }
    }
}
