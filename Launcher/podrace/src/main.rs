//! Podrace: finds your co-op partner, then starts both games together over a rollback link; or
//! starts the game for one player on their own (a solo run).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adapter;
mod app;
mod art;
mod attempts;
mod background;
mod capture;
mod chapters;
mod checks;
mod clock;
mod codes;
mod combined_runs;
mod controls;
mod disc;
mod ending;
mod events;
mod export;
mod game;
mod game_art;
mod gc_adapter;
mod gc_mods;
mod gc_saves;
mod mod_files;
mod mod_options;
mod mods;
mod net;
mod pad_art;
mod pc;
mod pc_input;
mod pc_linux;
mod gc_sticks;
mod pc_pads;
mod pc_stick;
mod pc_replays;
mod pc_saves;
mod pc_watch;
mod index;
mod input_window;
mod jump_files;
mod jump_pack;
mod live;
mod live_net;
mod live_watch;
mod lobby;
mod profile;
mod replays;
mod room_log;
mod run;
mod runs;
mod sd_cards;
mod console_replays;
mod settings;
mod shader_prep;
mod shaders;
mod shortcuts;
mod start_saves;
mod system;
#[cfg(test)]
mod tests;
mod ui;
mod news;
mod update;
mod video;
mod video_chapters;
mod video_ring;
mod video_stream;
mod watched;

use std::net::SocketAddr;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use eframe::egui;
use podrace_proto::{ClientMsg, PlayerInfo, RoomSettings, ServerMsg};

use codes::Codes;
use disc::DiscId;
use ending::Ending;
use game::{Game, LinkPlan};
use settings::{Dirs, Settings};

use app::*;
use events::*;
use lobby::*;
use run::*;
use system::*;
use watched::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The two versions of the game. A room is for one of them, and so are its mods.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RoomMode {
    GameCube,
    Pc,
}

impl RoomMode {
    /// What this game sends as `PlayerInfo::link`.
    pub fn link_compat(self) -> u32 {
        match self {
            Self::GameCube => podrace_proto::GC_LINK_COMPAT,
            Self::Pc => podrace_proto::PC_LINK_COMPAT,
        }
    }
}

/// The runs whose chapters can be compared: one platform's, alone or in co-op, with the same loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BestOf {
    pub platform: Platform,
    pub solo: bool,
    pub fast_loads: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    Console,
    Emulator,
    Pc,
}

/// The windows' icon. On Wayland the desktop takes it from the shortcut with the window's app id instead.
pub(crate) fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(shortcuts::ICON).expect("assets/podrace.png is a PNG")
}

fn main() -> eframe::Result<()> {
    // `podrace --hidusbf ...`: Podrace, elevated, changing the adapter's rate.
    if let Some(code) = adapter::helper_main() {
        std::process::exit(code);
    }
    // `podrace --gc-adapter`: only reads the GameCube adapter for the PC game on Linux.
    if let Some(code) = gc_adapter::main() {
        std::process::exit(code);
    }
    // rustls needs one crypto backend for the whole process: the room server's wss:// connection and
    // the update check both take it from here, and rustls panics if none is chosen.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    #[cfg(windows)]
    if let Some(code) = adapter::installer_main() {
        std::process::exit(code);
    }
    // `podrace --input-window`: only what each player holds, for OBS.
    if let Some(done) = input_window::main() {
        return done;
    }
    // `podrace --pack-jumps`: what the launcher has done beside everything else.
    if let Some(done) = jump_pack::main() {
        std::process::exit(i32::from(!done));
    }
    let dirs = settings::dirs();
    let Some(_lock) = profile::take(&dirs) else {
        return Ok(());
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Podrace")
            .with_app_id(shortcuts::APP_ID)
            .with_icon(icon())
            .with_inner_size([1000.0, 680.0])
            .with_min_inner_size([820.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Podrace",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc, dirs)))),
    )
}
