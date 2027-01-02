use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::mod_options::Values;
use crate::start_saves::RunStart;
use crate::RoomMode;

/// A dead zone, and the type of controller it was set on (pc_pads::Pad::model), where that's known.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeadZone {
    pub percent: u8,
    pub model: Option<[u16; 2]>,
}

/// The gamepad that a port's calibration and dead zone in GCPadNew.ini were made on. The emulator leaves them out
/// for another one (gc_sticks::configure).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GamepadStick {
    pub gamepad: String,
    /// As it was measured, for the Controls page.
    pub shape: Option<crate::pc_stick::Shape>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Signs what Podrace adds to recordings on this computer (kept.rs). Made when it first starts.
    pub recordings_key: String,
    pub name: String,
    pub disc: Option<PathBuf>,
    /// The room server, ws:// or wss://.
    pub server: String,
    /// Input delay in frames when hosting: 0 is Auto (each game adapts it to the link). A new key, so
    /// the fixed 2 saved by earlier releases doesn't hold over Auto.
    #[serde(rename = "input_delay")]
    pub delay: u8,
    /// Dolphin's video backend name ("Vulkan", "OGL", "D3D11", "D3D12").
    pub backend: String,
    /// Internal resolution multiplier (1 = native 640x480).
    pub resolution: u8,
    pub fullscreen: bool,
    /// Start either game and the input window through obs-gamecapture, for OBS's Game Capture on Linux (capture.rs).
    pub obs_capture: bool,
    /// Start either game through mangosplit-run, for OBS's timer in the game on Linux (capture.rs).
    pub mangosplit: bool,
    /// Dolphin's BackgroundInput: the game reads the controller while its window is behind another,
    /// such as a stream or a chat. On, as runners asked.
    pub background_input: bool,
    /// The emulator, when not beside the launcher.
    pub emulator: Option<PathBuf>,
    pub stun: String,
    pub turn: String,
    pub turn_user: String,
    pub turn_pass: String,
    /// Port of the room server this launcher can host itself.
    pub host_port: u16,
    /// Dolphin's AspectRatio: 0 auto, 1 16:9, 2 4:3, 3 stretch to the window.
    pub aspect: u8,
    /// Multisampling: 1 (off), 2, 4 or 8 samples.
    pub msaa: u8,
    /// Anisotropic filtering as Dolphin's MaxAnisotropy: -1 the game's, 0..=4 for 1x..16x.
    pub anisotropy: i8,
    /// 0..=100.
    pub volume: u8,
    /// Dolphin's on-screen messages (the link's status).
    pub osd: bool,
    /// The players' names over their characters, from before they were a mod: `load` moves the choice to
    /// `gc_mods`.
    #[serde(skip_serializing)]
    pub nametags: Option<bool>,
    /// Save each co-op run, of either game, to watch again (replays.rs).
    pub save_replays: bool,
    /// Save solo GameCube runs too. Unset follows `save_replays`, which used to cover both.
    pub gc_record_solo: Option<bool>,
    /// What runs of each game start from (start_saves.rs). In a room the host's counts.
    pub gc_start: RunStart,
    pub pc_start: RunStart,
    /// Copy what podrace.dol recorded on a Wii as soon as its SD card is in (console_replays.rs).
    pub copy_from_cards: bool,
    /// Look for a newer release when Podrace opens, and install it (update.rs).
    pub check_updates: bool,
    /// Take beta releases too: every change as soon as it's built, before it's promoted to the
    /// stable release everyone else gets (update.rs).
    pub beta_updates: bool,
    /// The last version whose notes the player opened (ui/news_page.rs).
    pub news_read: String,
    /// Shader compilation mode: "async_uber" (Hybrid Ubershaders) or "async_skip" (Skip Drawing).
    pub shader_mode: String,
    /// Decode GameCube textures on the GPU instead of the CPU.
    pub gpu_texture_decoding: bool,
    /// Cull off-screen draws on the CPU before handing them to the graphics backend.
    pub cpu_cull: bool,
    /// Let the graphics backend record commands on a worker thread.
    pub backend_multithreading: bool,
    /// Pause rollback snapshots/stalls while one LSW1 player is dropped out (ORCA_LINK_PARK).
    pub pause_rollback_on_dropout: bool,
    /// Run the GPU thread separately during rollback (YG_DUAL_CORE=1). Both players must match.
    pub dual_core: bool,
    /// Send the shaders this player's game compiled to the shared lists (shaders.rs). None until
    /// asked, after the first run.
    pub share_shaders: Option<bool>,
    /// Podrace offered to add itself to the apps menu and desktop (shortcuts.rs), or didn't need to.
    pub shortcuts_offered: bool,
    /// Turn on the emulator's debugging logs (game.rs debug_logs): more log categories at info
    /// level, the JIT code and JIT warm-up logs, and every ICE line of the link. Off by default.
    pub debug_logs: bool,
    /// The PC version's install (pc.rs): its folder, or LegoStarwars.exe itself.
    pub pc_game: Option<PathBuf>,
    pub pc_windowed: bool,
    /// On Windows, fullscreen is a window over the whole screen (pc::Display::borderless).
    pub pc_borderless: bool,
    /// How the PC game's window looks, and where it opens (pc::Display).
    pub pc_window_title_bar: bool,
    pub pc_window_fill: bool,
    pub pc_window_place: Option<u8>,
    /// Ids of the PC game's mods that are on (mods.rs), also ones this Podrace doesn't have. In a
    /// room the host's decide what changes the game.
    pub pc_mods: Vec<String>,
    /// The same for the GameCube game, where the host's decide all of them. Nametags starts on.
    pub gc_mods: Vec<String>,
    /// What the options of the PC game's mods are set to, by the mod's id and then the option's: only those
    /// that aren't at their defaults (mod_options.rs).
    pub pc_mod_options: BTreeMap<String, Values>,
    pub gc_mod_options: BTreeMap<String, Values>,
    /// Save solo PC runs as replays. On by default, though background loads finish at once while
    /// recording. It was off by default as `pc_record_solo`, so `with_solo_recording` decides for
    /// settings saved then.
    #[serde(rename = "pc_save_solo")]
    pub pc_record_solo: bool,
    /// The guided setup is finished, for each version (ui/setup.rs). `with_finished_setup` decides
    /// for settings saved before there was one.
    pub setup_gc: bool,
    pub setup_pc: bool,
    /// The game every page is about: the PC version, not the GameCube one.
    pub play_pc: bool,
    pub pc_players: [crate::pc_input::Player; 2],
    /// Each calibrated controller's stick, by its device number (pc_input::device).
    pub pc_sticks: std::collections::BTreeMap<u8, crate::pc_stick::Shape>,
    /// The type of controller each of those was measured on (pc_pads::Pad::model). Older ones have none.
    pub pc_stick_models: std::collections::BTreeMap<u8, [u16; 2]>,
    /// The type last seen at each device number.
    pub pc_pad_models: std::collections::BTreeMap<u8, [u16; 2]>,
    /// The dead zones players chose, or calibrations did, by the same numbers. The others have the usual one.
    pub pc_dead_zones: std::collections::BTreeMap<u8, DeadZone>,
    /// The sticks calibrated on the GameCube adapter, by its port.
    pub gc_adapter_sticks: std::collections::BTreeMap<u8, crate::pc_stick::Shape>,
    /// Dead zones there, in percent of full tilt with the game's own in it.
    pub gc_adapter_dead_zones: std::collections::BTreeMap<u8, u8>,
    /// What was set for the gamepad on port 1 and 2 of the GameCube game.
    pub gc_gamepad_sticks: std::collections::BTreeMap<u8, GamepadStick>,
    pub pc_resolution: Option<(u16, u16)>,
    /// The PC game's refresh rate in fullscreen on Windows (pc::Display::refresh).
    pub pc_refresh: Option<u16>,
    /// Fullscreen never tears (pc::Display::vsync). On by default on Windows only. Linux had no
    /// such choice while it saved this as true, so there it has its own name.
    #[cfg_attr(not(windows), serde(rename = "pc_vsync_linux"))]
    pub pc_vsync: bool,
    /// The PC game on Wayland (pc::Display::wayland).
    pub pc_wayland: bool,
    /// Wine stays up on Linux for the next start or reset (pc/held.rs). Off at first, as it takes memory and battery.
    pub pc_hold_wine: bool,
    /// None until the player chooses one, so that a level set in the system's mixer stays.
    pub pc_volume: Option<u8>,
    /// The window that shows what each player holds (input_window.rs).
    pub input_window: crate::input_window::Options,
    /// How many lines a run saved as a video has (video.rs).
    pub video_height: u16,
    /// What a newer Podrace saved that this one doesn't know, for `save` to leave in the file.
    #[serde(skip)]
    pub unknown: Map<String, Value>,
}

/// The room server Podrace uses when none is set: a free Cloudflare Worker (Launcher/cloudflare).
pub const DEFAULT_SERVER: &str = "podrace.podrace-room-server.workers.dev";

impl Default for Settings {
    fn default() -> Self {
        Self {
            recordings_key: String::new(),
            name: String::new(),
            disc: None,
            server: String::new(),
            delay: 0,
            backend: default_backend().into(),
            resolution: 1,
            fullscreen: false,
            obs_capture: false,
            mangosplit: false,
            background_input: true,
            emulator: None,
            stun: "stun.cloudflare.com:3478".into(),
            turn: String::new(),
            turn_user: String::new(),
            turn_pass: String::new(),
            host_port: podrace_proto::DEFAULT_PORT,
            aspect: 0,
            msaa: 1,
            anisotropy: -1,
            volume: 100,
            osd: true,
            nametags: None,
            save_replays: true,
            gc_record_solo: None,
            gc_start: RunStart::Own,
            pc_start: RunStart::Own,
            copy_from_cards: true,
            check_updates: true,
            beta_updates: false,
            news_read: crate::VERSION.into(),
            shader_mode: "async_uber".into(),
            gpu_texture_decoding: false,
            cpu_cull: false,
            backend_multithreading: true,
            pause_rollback_on_dropout: true,
            dual_core: false,
            share_shaders: None,
            shortcuts_offered: false,
            debug_logs: false,
            pc_game: None,
            pc_windowed: false,
            pc_borderless: false,
            pc_window_title_bar: true,
            pc_window_fill: false,
            pc_window_place: None,
            pc_mods: Vec::new(),
            gc_mods: vec![crate::mods::NAMETAGS.into()],
            pc_mod_options: BTreeMap::new(),
            gc_mod_options: BTreeMap::new(),
            pc_record_solo: true,
            setup_gc: false,
            setup_pc: false,
            play_pc: false,
            pc_players: std::array::from_fn(crate::pc_input::defaults),
            pc_sticks: Default::default(),
            pc_stick_models: Default::default(),
            pc_dead_zones: Default::default(),
            gc_adapter_sticks: Default::default(),
            gc_adapter_dead_zones: Default::default(),
            gc_gamepad_sticks: Default::default(),
            pc_pad_models: Default::default(),
            pc_resolution: None,
            pc_refresh: None,
            pc_vsync: !crate::pc::WINE,
            pc_wayland: false,
            pc_hold_wine: false,
            pc_volume: None,
            input_window: Default::default(),
            video_height: 1080,
            unknown: Map::new(),
        }
    }
}

pub fn default_backend() -> &'static str {
    if cfg!(windows) {
        "D3D11"
    } else {
        "Vulkan"
    }
}

pub fn backends() -> &'static [(&'static str, &'static str)] {
    if cfg!(windows) {
        &[
            ("D3D11", "Direct3D 11"),
            ("D3D12", "Direct3D 12"),
            ("Vulkan", "Vulkan"),
            ("OGL", "OpenGL"),
        ]
    } else {
        &[("Vulkan", "Vulkan"), ("OGL", "OpenGL")]
    }
}

#[derive(Clone)]
pub struct Dirs {
    pub config: PathBuf,
    /// Podrace's data: the emulator's user directory and the replays.
    pub data: PathBuf,
    /// The emulator's user directory (-u): its config, controller mappings and logs.
    pub user: PathBuf,
}

pub fn dirs() -> Dirs {
    let project = directories::ProjectDirs::from("", "", "Podrace");
    let (config, data) = match &project {
        Some(p) => (p.config_dir().to_path_buf(), p.data_dir().to_path_buf()),
        None => (PathBuf::from("podrace"), PathBuf::from("podrace")),
    };
    Dirs {
        config,
        user: data.join("User"),
        data,
    }
}

impl Settings {
    /// The room server to use: the setting, or Podrace's own.
    pub fn server(&self) -> &str {
        match self.server.trim() {
            "" => DEFAULT_SERVER,
            s => s,
        }
    }

    pub fn load(dirs: &Dirs) -> Self {
        Self::saved(dirs)
            .map(|text| {
                let mut settings = Self::parse(&with_unread_news(&with_finished_setup(&with_solo_recording(&text))));
                settings.unknown = unknown(&text);
                settings
            })
            .unwrap_or_default()
            .with_nametags_as_a_mod()
    }

    /// The text of settings.json, or of its copy if that is damaged. None if the player has no
    /// settings.json, or both are damaged.
    fn saved(dirs: &Dirs) -> Option<String> {
        let text = match std::fs::read_to_string(dirs.config.join("settings.json")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            read => read.ok().filter(|text| object(text).is_some()),
        };
        let copy = std::fs::read_to_string(dirs.config.join(COPY)).ok().filter(|text| object(text).is_some());
        match (text, copy) {
            (Some(text), Some(copy)) => Some(with_dropped(&text, &copy)),
            (text, copy) => text.or(copy),
        }
    }

    /// The saved settings. One this version can't read goes back to its default and leaves the
    /// others alone.
    fn parse(text: &str) -> Self {
        if let Ok(settings) = serde_json::from_str(text) {
            return settings;
        }
        let Ok(serde_json::Value::Object(saved)) = serde_json::from_str(text) else {
            return Self::default();
        };
        let mut good = serde_json::Map::new();
        for (key, value) in saved {
            good.insert(key.clone(), value);
            if serde_json::from_value::<Self>(good.clone().into()).is_err() {
                good.remove(&key);
            }
        }
        serde_json::from_value(good.into()).unwrap_or_default()
    }

    fn with_nametags_as_a_mod(mut self) -> Self {
        let id = crate::mods::NAMETAGS;
        if let Some(on) = self.nametags.take() {
            self.gc_mods.retain(|m| m != id);
            if on {
                self.gc_mods.push(id.into());
            }
        }
        self
    }

    /// The ids of this version's mods that are on.
    pub fn mods(&self, game: RoomMode) -> &Vec<String> {
        match game {
            RoomMode::GameCube => &self.gc_mods,
            RoomMode::Pc => &self.pc_mods,
        }
    }

    pub fn mods_mut(&mut self, game: RoomMode) -> &mut Vec<String> {
        match game {
            RoomMode::GameCube => &mut self.gc_mods,
            RoomMode::Pc => &mut self.pc_mods,
        }
    }

    pub fn mod_options(&self, game: RoomMode) -> &BTreeMap<String, Values> {
        match game {
            RoomMode::GameCube => &self.gc_mod_options,
            RoomMode::Pc => &self.pc_mod_options,
        }
    }

    pub fn mod_options_mut(&mut self, game: RoomMode) -> &mut BTreeMap<String, Values> {
        match game {
            RoomMode::GameCube => &mut self.gc_mod_options,
            RoomMode::Pc => &mut self.pc_mod_options,
        }
    }

    pub fn gc_records_solo(&self) -> bool {
        self.gc_record_solo.unwrap_or(self.save_replays)
    }

    pub fn set_up(&self, pc: bool) -> &bool {
        if pc { &self.setup_pc } else { &self.setup_gc }
    }

    pub fn set_up_mut(&mut self, pc: bool) -> &mut bool {
        if pc { &mut self.setup_pc } else { &mut self.setup_gc }
    }

    /// The setup is for Player 1, and a guest is Player 2. They play with what they have alone until they change
    /// something of Player 2's.
    pub fn guest_plays_player_1(&self) -> bool {
        self.pc_players[1] == crate::pc_input::defaults(1)
    }

    /// The controls for a room's PC run, where the host plays the first and the guest the second.
    pub fn pc_link_players(&self) -> [crate::pc_input::Player; 2] {
        let [first, second] = self.pc_players;
        [first, if self.guest_plays_player_1() { first } else { second }]
    }

    /// Remembers which types of controller are connected.
    pub fn saw_pads(&mut self, pads: &[Option<crate::pc_pads::Pad>]) {
        for (n, pad) in (1..).zip(pads) {
            if let Some(model) = pad.and_then(|pad| pad.model()) {
                self.pc_pad_models.insert(n, model);
            }
        }
    }

    pub fn calibrate(&mut self, n: u8, shape: crate::pc_stick::Shape) {
        self.pc_sticks.insert(n, shape);
        match self.pc_pad_models.get(&n) {
            Some(model) => _ = self.pc_stick_models.insert(n, *model),
            None => _ = self.pc_stick_models.remove(&n),
        }
    }

    pub fn remove_calibration(&mut self, n: u8) {
        self.pc_sticks.remove(&n);
        self.pc_stick_models.remove(&n);
    }

    /// Whether this number's calibration is for another type of controller than the one last seen there. If either
    /// type isn't known, the calibration counts.
    pub fn calibrated_another(&self, n: u8) -> bool {
        let models = (self.pc_stick_models.get(&n), self.pc_pad_models.get(&n));
        self.pc_sticks.contains_key(&n) && matches!(models, (Some(measured), Some(seen)) if measured != seen)
    }

    /// The dead zone set for this number, in percent of full tilt. One for another type of controller doesn't count.
    pub fn pc_dead_zone(&self, n: u8) -> Option<u8> {
        let zone = self.pc_dead_zones.get(&n)?;
        let another = matches!((zone.model, self.pc_pad_models.get(&n)), (Some(a), Some(b)) if a != *b);
        (!another).then_some(zone.percent)
    }

    pub fn set_pc_dead_zone(&mut self, n: u8, percent: Option<u8>) {
        match percent {
            Some(percent) => {
                let model = self.pc_pad_models.get(&n).copied();
                self.pc_dead_zones.insert(n, DeadZone { percent, model });
            }
            None => _ = self.pc_dead_zones.remove(&n),
        }
    }

    /// What the game gets of these players' controls.
    pub fn pc_controls(&self, players: [crate::pc_input::Player; 2]) -> crate::pc_input::Controls {
        let gc2sdl = !crate::pc::WINE || crate::gc_adapter::gc2sdl_runs();
        let mut sticks = self.pc_sticks.clone();
        sticks.retain(|n, _| !self.calibrated_another(*n));
        let dead_zones = self.pc_dead_zones.keys().filter_map(|n| Some((*n, self.pc_dead_zone(*n)?))).collect();
        crate::pc_input::Controls { players: players.map(|p| p.on_adapter(gc2sdl)), sticks, dead_zones }
    }

    pub fn pc_display(&self) -> crate::pc::Display {
        crate::pc::Display {
            windowed: self.pc_windowed,
            borderless: self.pc_borderless && !crate::pc::WINE,
            frameless: !self.pc_window_title_bar,
            fill: self.pc_window_fill,
            place: self.pc_window_place,
            resolution: self.pc_resolution,
            refresh: self.pc_refresh,
            vsync: self.pc_vsync,
            wayland: self.pc_wayland,
            volume: self.pc_volume,
            obs_capture: self.obs_capture,
            mangosplit: self.mangosplit,
        }
    }

    /// Whether settings.json was written.
    pub fn save(&self, dirs: &Dirs) -> bool {
        let _ = std::fs::create_dir_all(&dirs.config);
        let Ok(Value::Object(mut all)) = serde_json::to_value(self) else { return false };
        for (key, value) in &self.unknown {
            all.entry(key).or_insert_with(|| value.clone());
        }
        let Ok(text) = serde_json::to_string_pretty(&all) else { return false };
        let written = write_whole(&dirs.config.join("settings.json"), text.as_bytes()).is_ok();
        let _ = write_whole(&dirs.config.join(COPY), text.as_bytes());
        written
    }
}

/// An older Podrace, opened to watch an old replay, saves settings.json without the settings it
/// doesn't know. They come back from this copy.
const COPY: &str = "settings.copy.json";

fn object(text: &str) -> Option<Map<String, Value>> {
    serde_json::from_str(text).ok()
}

/// The settings in `text` that this version has no field for.
fn unknown(text: &str) -> Map<String, Value> {
    /// Only read, to move it to where it is now.
    const MOVED: &str = "nametags";
    let mut saved = object(text).unwrap_or_default();
    if let Ok(Value::Object(known)) = serde_json::to_value(Settings::default()) {
        saved.retain(|key, _| !known.contains_key(key) && key != MOVED);
    }
    saved
}

/// `text` with the settings that only `copy` has.
fn with_dropped(text: &str, copy: &str) -> String {
    let (Some(mut saved), Some(copy)) = (object(text), object(copy)) else {
        return text.to_string();
    };
    for (key, value) in copy {
        saved.entry(key).or_insert(value);
    }
    Value::Object(saved).to_string()
}

/// `text` with a choice for saving PC solo runs, if it's from before that was on by default. A `false`
/// from then says nothing, as everyone had it. It stays off for a player who doesn't save co-op runs
/// either.
fn with_solo_recording(text: &str) -> String {
    let Ok(mut saved) = serde_json::from_str::<Map<String, Value>>(text) else {
        return text.to_string();
    };
    if saved.contains_key("pc_save_solo") {
        return text.to_string();
    }
    let is = |key: &str, value: bool| saved.get(key) == Some(&Value::Bool(value));
    let on = is("pc_record_solo", true) || !is("save_replays", false);
    saved.insert("pc_save_solo".into(), on.into());
    Value::Object(saved).to_string()
}

/// Whoever has chosen a game already isn't sent through its setup.
fn with_finished_setup(text: &str) -> String {
    let Ok(mut saved) = serde_json::from_str::<Map<String, Value>>(text) else {
        return text.to_string();
    };
    for (key, game) in [("setup_gc", "disc"), ("setup_pc", "pc_game")] {
        let chosen = saved.get(game).is_some_and(|path| !path.is_null());
        saved.entry(key).or_insert(chosen.into());
    }
    Value::Object(saved).to_string()
}

/// What's new came in 0.9.21. Whoever has settings from before it hasn't read any notes since, so the page
/// is marked for them. A new player has nothing to catch up on.
fn with_unread_news(text: &str) -> String {
    let Ok(mut saved) = serde_json::from_str::<Map<String, Value>>(text) else {
        return text.to_string();
    };
    saved.entry("news_read").or_insert("0.9.20".into());
    Value::Object(saved).to_string()
}

/// Replaces a settings file in one step, so a crash never leaves half of one. A link stays a link.
/// It doesn't wait for the disk: settings are saved while a slider moves.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let temp = path.with_extension("tmp");
    let written = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::write_whole;
    use super::{with_finished_setup, with_solo_recording, with_unread_news, Dirs, Settings};

    #[test]
    fn settings_an_older_podrace_dropped_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            config: dir.path().to_path_buf(),
            data: dir.path().to_path_buf(),
            user: dir.path().to_path_buf(),
        };
        let mine = Settings { name: "Ada".into(), pc_game: Some("/games/lsw".into()), ..Default::default() };
        mine.save(&dirs);
        std::fs::write(dir.path().join("settings.json"), r#"{"name":"Bea"}"#).unwrap();
        assert_eq!(Settings::load(&dirs), Settings { name: "Bea".into(), ..mine });
        // Deleting the settings still resets them.
        std::fs::remove_file(dir.path().join("settings.json")).unwrap();
        assert_eq!(Settings::load(&dirs).pc_game, None);
    }

    #[test]
    fn a_damaged_settings_file_gives_way_to_its_copy() {
        for damaged in [&b""[..], b"{\"name\":", b"\0\0\0\0", b"\xff\xfe"] {
            let dir = tempfile::tempdir().unwrap();
            let dirs = Dirs {
                config: dir.path().to_path_buf(),
                data: dir.path().to_path_buf(),
                user: dir.path().to_path_buf(),
            };
            let mine = Settings { name: "Ada".into(), pc_game: Some("/games/lsw".into()), setup_pc: true, ..Default::default() };
            mine.save(&dirs);
            std::fs::write(dir.path().join("settings.json"), damaged).unwrap();
            assert_eq!(Settings::load(&dirs), mine);
        }
    }

    #[test]
    fn settings_of_a_newer_podrace_stay_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            config: dir.path().to_path_buf(),
            data: dir.path().to_path_buf(),
            user: dir.path().to_path_buf(),
        };
        let newer = r#"{"name":"Ada","nametags":false,"from_1_1":{"on":true}}"#;
        std::fs::write(dir.path().join("settings.json"), newer).unwrap();
        let mut settings = Settings::load(&dirs);
        settings.name = "Bea".into();
        settings.save(&dirs);
        for file in ["settings.json", "settings.copy.json"] {
            let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.path().join(file)).unwrap()).unwrap();
            assert_eq!(saved["name"], "Bea");
            assert_eq!(saved["from_1_1"]["on"], true);
            assert!(saved.get("nametags").is_none());
        }
        assert_eq!(Settings::load(&dirs), settings);
    }

    #[test]
    fn nametags_become_a_mod_that_starts_on() {
        assert_eq!(Settings::default().gc_mods, ["nametags"]);
        for (old, now) in [
            (r#"{"name":"Ada"}"#, vec!["nametags"]),
            (r#"{"nametags":true}"#, vec!["nametags"]),
            (r#"{"nametags":false}"#, vec![]),
            (r#"{"nametags":true,"gc_mods":["room-timer"]}"#, vec!["room-timer", "nametags"]),
            (r#"{"nametags":false,"gc_mods":["room-timer"]}"#, vec!["room-timer"]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let dirs = Dirs {
                config: dir.path().to_path_buf(),
                data: dir.path().to_path_buf(),
                user: dir.path().to_path_buf(),
            };
            std::fs::write(dir.path().join("settings.json"), old).unwrap();
            std::fs::write(dir.path().join("settings.copy.json"), old).unwrap();
            let mut settings = Settings::load(&dirs);
            assert_eq!(settings.gc_mods, now, "{old}");
            settings.gc_mods.clear();
            settings.save(&dirs);
            assert_eq!(Settings::load(&dirs), settings, "turned off, it stays off");
        }
    }

    #[test]
    fn one_unreadable_setting_leaves_the_others() {
        let s = Settings::parse(r#"{"name":"ellie","pc_refresh":"fast","dual_core":true,"new":[1]}"#);
        assert_eq!(s, Settings { name: "ellie".into(), dual_core: true, ..Default::default() });
        assert_eq!(Settings::parse("{\"name\":"), Settings::default());
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_link_keeps_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.json"), dir.path().join("settings.json"));
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_whole(&link, b"new").unwrap();
        assert!(link.is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
    }

    #[test]
    fn pc_display_settings_are_independent_of_dolphin() {
        let mut s: Settings = serde_json::from_str(r#"{"resolution":3,"fullscreen":true}"#).unwrap();
        assert_eq!(s.pc_resolution, None);
        s.pc_resolution = Some((1024, 768));
        s.pc_windowed = true;
        s.pc_window_title_bar = false;
        s.pc_window_place = Some(9);
        let saved = serde_json::to_string(&s).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded, s);
        assert_eq!(loaded.resolution, 3);
        assert!(loaded.fullscreen);
    }

    #[test]
    fn pc_vsync_defaults_by_system_and_a_dropped_dxvk_choice_still_loads() {
        let old: Settings =
            serde_json::from_str(r#"{"name":"ellie","pc_dxvk":true,"pc_refresh":165}"#).unwrap();
        assert_eq!(old.name, "ellie");
        assert_eq!(old.pc_refresh, Some(165));
        assert_eq!(old.pc_vsync, !crate::pc::WINE);
        assert!(!serde_json::to_string(&old).unwrap().contains("dxvk"));
        // Linux saved a choice it never offered. Only Windows keeps it.
        let saved: Settings = serde_json::from_str(r#"{"pc_vsync":true}"#).unwrap();
        assert_eq!(saved.pc_vsync, !crate::pc::WINE);
        for choice in [true, false] {
            let chosen = Settings { pc_vsync: choice, ..Settings::default() };
            let text = serde_json::to_string(&chosen).unwrap();
            assert_eq!(serde_json::from_str::<Settings>(&text).unwrap().pc_vsync, choice);
        }
    }

    #[test]
    fn wine_only_stays_up_for_players_who_chose_it() {
        assert!(!Settings::default().pc_hold_wine);
        let old: Settings = serde_json::from_str(r#"{"name":"ellie","play_pc":true}"#).unwrap();
        assert!(!old.pc_hold_wine);
        let text = serde_json::to_string(&Settings { pc_hold_wine: true, ..old }).unwrap();
        assert!(serde_json::from_str::<Settings>(&text).unwrap().pc_hold_wine);
    }

    #[test]
    fn gamecube_solo_recording_keeps_the_old_shared_choice() {
        for old in [true, false] {
            let text = format!(r#"{{"save_replays":{old}}}"#);
            let mut s: Settings = serde_json::from_str(&text).unwrap();
            assert_eq!(s.gc_records_solo(), old);
            s.gc_record_solo = Some(!old);
            assert_eq!((s.save_replays, s.gc_records_solo()), (old, !old));
        }
    }

    #[test]
    fn pc_solo_recording_is_on_unless_older_settings_say_otherwise() {
        assert!(Settings::default().pc_record_solo);
        for (saved, on) in [
            (r#"{"name":"ellie"}"#, true),
            (r#"{"pc_record_solo":false}"#, true),
            (r#"{"pc_record_solo":false,"save_replays":false}"#, false),
            (r#"{"pc_record_solo":true,"save_replays":false}"#, true),
            // Chosen since, whatever an older Podrace wrote beside it.
            (r#"{"pc_save_solo":false,"pc_record_solo":false}"#, false),
            (r#"{"pc_save_solo":true,"save_replays":false}"#, true),
        ] {
            assert_eq!(Settings::parse(&with_solo_recording(saved)).pc_record_solo, on, "{saved}");
        }
        assert_eq!(with_solo_recording("{\"name\":"), "{\"name\":");
    }

    #[test]
    fn whats_new_is_unread_for_settings_from_before_it() {
        let load = |text| Settings::parse(&with_unread_news(text));
        let from_0_9_0 = load(r#"{"name":"Runner"}"#);
        assert_eq!(from_0_9_0.news_read, "0.9.20");
        assert_ne!(from_0_9_0.news_read, crate::VERSION);
        assert_eq!(load(r#"{"name":"Runner","news_read":"0.9.25"}"#).news_read, "0.9.25");
        assert_eq!(Settings::default().news_read, crate::VERSION, "a new player has nothing to catch up on");
        assert_eq!(with_unread_news("{\"name\":"), "{\"name\":");
    }

    #[test]
    fn only_new_players_are_sent_through_the_setup() {
        let load = |text| Settings::parse(&with_finished_setup(text));
        let old = load(r#"{"name":"Runner","disc":"/a.iso","pc_game":null}"#);
        assert!(old.setup_gc && !old.setup_pc);
        let halfway = load(r#"{"disc":"/a.iso","setup_gc":false}"#);
        assert!(!halfway.setup_gc);
        let new = Settings::default();
        assert!(!new.setup_gc && !new.setup_pc);
    }

    #[test]
    fn a_guest_plays_with_player_1_until_they_change_player_2() {
        let mut s = Settings::default();
        assert_eq!(s.pc_link_players(), [s.pc_players[0]; 2]);
        s.pc_players[0].choose(Some(1));
        assert_eq!(s.pc_link_players(), [s.pc_players[0]; 2]);
        s.pc_players[1].choose(Some(5));
        assert_eq!(s.pc_link_players(), s.pc_players);
    }

    #[test]
    fn a_choice_not_to_save_pc_solo_runs_stays() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            config: dir.path().join("config"),
            data: dir.path().join("data"),
            user: dir.path().join("data/User"),
        };
        Settings { pc_record_solo: false, ..Settings::default() }.save(&dirs);
        assert!(!Settings::load(&dirs).pc_record_solo);
        // An older Podrace saves its own name for it and drops this one.
        std::fs::write(dirs.config.join("settings.json"), r#"{"pc_record_solo":false}"#).unwrap();
        assert!(!Settings::load(&dirs).pc_record_solo);
    }

    #[test]
    fn settings_from_before_the_frame_rate_and_ping_mod_still_load() {
        let old = r#"{"name":"ellie","perf":"detailed","link_stats":"full","pc_show_ping":false}"#;
        assert_eq!(serde_json::from_str::<Settings>(old).unwrap().name, "ellie");
    }

    #[test]
    fn pause_rollback_on_dropout_defaults_on() {
        assert!(Settings::default().pause_rollback_on_dropout);
        let s: Settings = serde_json::from_str(r#"{"name":"ellie"}"#).unwrap();
        assert!(s.pause_rollback_on_dropout);
    }

    #[test]
    fn saved_dropout_pause_opt_out_is_preserved() {
        let s: Settings = serde_json::from_str(r#"{"pause_rollback_on_dropout":false}"#).unwrap();
        assert!(!s.pause_rollback_on_dropout);
    }

    #[test]
    fn dual_core_defaults_off_and_preserves_opt_in() {
        assert!(!Settings::default().dual_core);
        let old: Settings = serde_json::from_str(r#"{"name":"ellie"}"#).unwrap();
        assert!(!old.dual_core);
        let on: Settings = serde_json::from_str(r#"{"dual_core":true}"#).unwrap();
        assert!(on.dual_core);
    }
}
