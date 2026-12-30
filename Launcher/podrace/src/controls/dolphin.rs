// SPDX-License-Identifier: GPL-2.0-or-later
//! Copying the player's mapping from an installed Dolphin.

use std::path::{Path, PathBuf};

use super::{alternatives, body_bindings, change_device, config_dir, device, edit_port, ensure_defaults, keyboard_device, keyboard_key, platform_keys, rewrite_inputs, sdl_index, section, shared_keys, value, PAD_INPUTS, PortDevice};

/// Where an installed Dolphin keeps its Config folder, newest mapping first.
pub fn dolphin_config_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(base) = directories::BaseDirs::new() {
        if cfg!(windows) {
            dirs.push(base.config_dir().join("Dolphin Emulator").join("Config"));
            if let Some(user) = directories::UserDirs::new() {
                if let Some(docs) = user.document_dir() {
                    dirs.push(docs.join("Dolphin Emulator").join("Config"));
                }
            }
        } else if cfg!(target_os = "macos") {
            dirs.push(base.config_dir().join("Dolphin").join("Config"));
        } else {
            dirs.push(base.config_dir().join("dolphin-emu"));
            dirs.push(
                base.home_dir()
                    .join(".var/app/org.DolphinEmu.dolphin-emu/config/dolphin-emu"),
            );
            dirs.push(base.home_dir().join(".dolphin-emu").join("Config"));
        }
    }
    // Newest first: an old Dolphin's leftover folder shouldn't win over the one in use.
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = dirs
        .into_iter()
        .filter_map(|d| {
            let modified = std::fs::metadata(d.join("GCPadNew.ini")).ok()?.modified().ok()?;
            Some((modified, d))
        })
        .collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.0));
    dirs.into_iter().map(|(_, d)| d).collect()
}

/// Dolphin.ini's numbers for what's plugged into a port (SI_Device.h).
const SIDEVICE_GC_CONTROLLER: &str = "6";
const SIDEVICE_WIIU_ADAPTER: &str = "12";

/// What a Dolphin plugs into a port, by Dolphin.ini's number, with Dolphin's defaults (a
/// controller in port 1, nothing in the others). None when there's no Dolphin.ini to say.
fn dolphin_si_device(from: &Path, port: u8) -> Option<String> {
    let ini = std::fs::read_to_string(from.join("Dolphin.ini")).ok()?;
    let key = format!("SIDevice{}", port - 1);
    let default = if port == 1 { SIDEVICE_GC_CONTROLLER } else { "0" };
    Some(ini.lines().find_map(|l| value(l, &key)).unwrap_or(default).to_string())
}

/// An SDL gamepad named by its number alone: `` `SDL/0/Xbox Controller:Button S` `` is
/// `` `SDL/0/*:Button S` ``, so another make of gamepad plays it too and the Gamepad picker moves it.
fn any_sdl_gamepad(alternative: &str) -> String {
    let named = alternative
        .strip_prefix('`')
        .and_then(|a| a.strip_suffix('`'))
        .filter(|inner| !inner.contains('`'))
        .and_then(|inner| inner.rsplit_once(':'))
        .and_then(|(device, control)| Some((sdl_index(device)?, control)));
    match named {
        Some((n, control)) => format!("`SDL/{n}/*:{control}`"),
        None => alternative.to_string(),
    }
}

/// Podrace's default keys on a port that has none, so the keyboard plays it too.
fn add_default_keys(body: &mut Vec<String>) {
    for line in platform_keys(include_str!("../../assets/GCPad1.ini")).lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let keys: Vec<&str> = alternatives(v).into_iter().filter(|a| keyboard_key(a, true).is_some()).collect();
        if !keys.is_empty() {
            rewrite_inputs(body, k.trim(), |_, _| true, Some(keys.join(" | ")), true);
        }
    }
}

/// How a port came over from Dolphin, for the note.
fn adopt_port(body: &mut Vec<String>, port: u8) -> String {
    for line in body.iter_mut() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim().to_string();
        if k == "Device" {
            if let Some(n) = sdl_index(v.trim()) {
                *line = format!("Device = SDL/{n}/*");
            }
        } else if PAD_INPUTS.iter().any(|p| p.key == k) {
            let alts: Vec<String> = alternatives(v).into_iter().map(any_sdl_gamepad).collect();
            *line = format!("{k} = {}", alts.join(" | "));
        }
    }
    let before = body_bindings(body, port);
    let has_keys = before.keys.values().any(|k| !k.is_empty());
    let has_buttons = before.buttons.values().any(|b| !b.is_empty());
    let mut what = match (&before.device, has_keys, has_buttons) {
        (PortDevice::Other(name), _, _) => format!("Dolphin's {name}"),
        (_, true, true) => format!("Dolphin's keys and gamepad {}", before.gamepad + 1),
        (_, true, false) => "Dolphin's keys".to_string(),
        (_, false, true) => format!("Dolphin's gamepad {}", before.gamepad + 1),
        (_, false, false) => "Dolphin's mapping".to_string(),
    };
    // Port 1 is always the keyboard, so it's always plugged in.
    if port == 1 && before.device != PortDevice::Keyboard {
        change_device(body, Some(keyboard_device().to_string()));
    }
    if port == 1 && !has_keys {
        add_default_keys(body);
        what.push_str(", with Podrace's keys so the keyboard plays it too");
    }
    what
}

/// Copies Dolphin's GameCube controller mapping for ports 1 and 2 (and its hotkeys, keeping Reset
/// bound) into the Controls page's setup. A port Dolphin doesn't play (unplugged, on the GameCube
/// adapter, or with nothing mapped) keeps what it had here.
pub fn import_from_dolphin(user: &Path, from: &Path) -> std::io::Result<String> {
    let text = std::fs::read_to_string(from.join("GCPadNew.ini"))?;
    let dolphin: Vec<String> = text.lines().map(str::to_string).collect();
    ensure_defaults(user)?;
    let mut note = format!("Copied from {}.", from.display());
    for port in 1..=2u8 {
        let mut body = section(&dolphin, port).map(|r| dolphin[r].to_vec()).unwrap_or_default();
        let kept = match dolphin_si_device(from, port).as_deref() {
            Some(SIDEVICE_WIIU_ADAPTER) => Some("Dolphin plays it on the GameCube adapter, which Podrace uses on its own"),
            Some(d) if d != SIDEVICE_GC_CONTROLLER => Some("Dolphin's isn't plugged in"),
            _ if device(&body).is_none() => Some("Dolphin's has nothing mapped"),
            _ => None,
        };
        match kept {
            Some(why) => note.push_str(&format!(" Port {port} stays as it was: {why}.")),
            None => {
                let what = adopt_port(&mut body, port);
                edit_port(user, port, |b| *b = body)?;
                note.push_str(&format!(" Port {port}: {what}."));
            }
        }
    }
    let shared = shared_keys(user, 1);
    if !shared.is_empty() {
        note.push_str(&format!(
            " Both ports use {}: give each port its own keys below.",
            shared.join(", ")
        ));
    }
    if let Ok(hotkeys) = std::fs::read_to_string(from.join("Hotkeys.ini")) {
        let reset_bound = hotkeys
            .lines()
            .any(|l| l.trim_start().starts_with("General/Reset") && l.contains('='));
        if reset_bound {
            std::fs::write(config_dir(user).join("Hotkeys.ini"), hotkeys)?;
            note.push_str(" Your Dolphin Reset hotkey came along too.");
        } else {
            note.push_str(" Dolphin had no Reset hotkey, so Podrace's (Ctrl+Shift+R) stays.");
        }
    }
    Ok(note)
}
