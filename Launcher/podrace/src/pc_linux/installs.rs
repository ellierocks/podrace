// SPDX-License-Identifier: GPL-2.0-or-later
//! The usual places a Linux player has the PC game in.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::pc;
use super::resolve_with_symlinks;

/// Parses `"path"` entries from Steam's `libraryfolders.vdf`.
pub fn parse_steam_library_folders(vdf: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in vdf.lines() {
        let mut quoted = Vec::new();
        let mut rest = line;
        while let Some(start) = rest.find('"') {
            rest = &rest[start + 1..];
            let Some(end) = rest.find('"') else { break };
            quoted.push(&rest[..end]);
            rest = &rest[end + 1..];
        }
        if quoted.len() >= 2 && quoted[0].eq_ignore_ascii_case("path") && !quoted[1].is_empty() {
            let unescaped = quoted[1].replace("\\\\", "\\");
            paths.push(PathBuf::from(unescaped));
        }
    }
    paths
}

/// Extracts `prefix:` and `exe:` paths from a Lutris game `.yml` config.
fn parse_lutris_yaml(text: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    let mut prefix = None;
    let mut exe = None;
    for line in text.lines() {
        let trimmed = line.trim();
        let parse_val = |v: &str| {
            let v = v.trim().trim_matches('"').trim_matches('\'');
            (!v.is_empty()).then(|| PathBuf::from(v))
        };
        if let Some(rest) = trimmed.strip_prefix("prefix:") {
            prefix = parse_val(rest);
        } else if let Some(rest) = trimmed.strip_prefix("exe:") {
            exe = parse_val(rest);
        }
    }
    (prefix, exe)
}

/// Candidate game folders inside a single Wine prefix (`<pfx>/drive_c/...`).
fn candidates_in_prefix(prefix: &Path, out: &mut Vec<PathBuf>) {
    let Some(drive_c) = pc::entry(prefix, "drive_c") else {
        return;
    };
    for pf in ["Program Files (x86)", "Program Files"] {
        if let Some(pf_dir) = pc::entry(&drive_c, pf) {
            if let Some(giant) = pc::entry(&pf_dir, "Giant") {
                if let Some(game) = pc::entry(&giant, "LEGO Star Wars Game") {
                    out.push(game);
                }
                if let Ok(entries) = std::fs::read_dir(&giant) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_dir() {
                            out.push(p);
                        }
                    }
                }
            }
            if let Some(game) = pc::entry(&pf_dir, "LEGO Star Wars Game") {
                out.push(game);
            }
        }
    }
    if let Some(giant) = pc::entry(&drive_c, "Giant") {
        if let Some(game) = pc::entry(&giant, "LEGO Star Wars Game") {
            out.push(game);
        }
    }
    if let Some(game) = pc::entry(&drive_c, "LEGO Star Wars Game") {
        out.push(game);
    }
}

/// Scans common Linux locations (Wine, Lutris, Bottles, Steam/Proton) for a valid PC install
/// matching `sha256`. Skips anything inside `excluded` (such as Podrace's own data/prefix dirs)
/// and deduplicates symlinked paths.
pub fn find_installs_in(
    home: &Path,
    config_home: &Path,
    data_home: &Path,
    wineprefix_env: Option<&Path>,
    excluded: &[&Path],
    sha256: &str,
) -> Vec<PathBuf> {
    let mut prefixes: Vec<PathBuf> = Vec::new();
    let mut direct: Vec<PathBuf> = Vec::new();

    if let Some(pfx) = wineprefix_env {
        prefixes.push(pfx.to_path_buf());
    }
    prefixes.push(home.join(".wine"));

    // Lutris default prefixes and direct folders under ~/Games.
    let games_dir = home.join("Games");
    if let Ok(entries) = std::fs::read_dir(&games_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                prefixes.push(p.clone());
                direct.push(p);
            }
        }
    }
    // Lutris YAML game configs (~/.config/lutris/games/*.yml).
    let lutris_games = config_home.join("lutris/games");
    if let Ok(entries) = std::fs::read_dir(&lutris_games) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension()
                .is_some_and(|e| e == "yml" || e == "yaml")
            {
                if let Ok(text) = std::fs::read_to_string(&p) {
                    let (pfx, exe) = parse_lutris_yaml(&text);
                    if let Some(pfx) = pfx {
                        prefixes.push(pfx);
                    }
                    if let Some(exe) = exe {
                        if let Some(parent) = exe.parent() {
                            direct.push(parent.to_path_buf());
                        }
                    }
                }
            }
        }
    }

    // Bottles (native and Flatpak).
    for bottles_dir in [
        data_home.join("bottles/bottles"),
        home.join(".var/app/com.usebottles.bottles/data/bottles/bottles"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&bottles_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    prefixes.push(p);
                }
            }
        }
    }

    // Steam / Proton (native, ~/.steam/steam symlink, Flatpak, and extra library folders).
    let mut steam_roots = vec![
        data_home.join("Steam"),
        home.join(".steam/steam"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
    ];
    let mut extra_libs = Vec::new();
    for root in &steam_roots {
        let vdf = root.join("steamapps/libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            extra_libs.extend(parse_steam_library_folders(&text));
        }
    }
    steam_roots.extend(extra_libs);
    for steam_root in steam_roots {
        let compat = steam_root.join("steamapps/compatdata");
        if let Ok(entries) = std::fs::read_dir(&compat) {
            for entry in entries.flatten() {
                let pfx = entry.path().join("pfx");
                if pfx.is_dir() {
                    prefixes.push(pfx);
                }
            }
        }
    }

    let mut candidates = direct;
    let mut seen_prefixes = BTreeSet::new();
    for pfx in prefixes {
        if !pfx.is_dir() {
            continue;
        }
        let canon = pfx.canonicalize().unwrap_or_else(|_| pfx.clone());
        if seen_prefixes.insert(canon) {
            candidates_in_prefix(&pfx, &mut candidates);
        }
    }

    let excluded_resolved: Vec<PathBuf> = excluded
        .iter()
        .map(|p| resolve_with_symlinks(p))
        .collect();
    let mut seen_installs = BTreeSet::new();
    let mut found = Vec::new();
    for dir in candidates {
        if !dir.is_dir() {
            continue;
        }
        let Ok(canon) = dir.canonicalize() else {
            continue;
        };
        if excluded_resolved.iter().any(|ex| canon.starts_with(ex)) {
            continue;
        }
        if !seen_installs.insert(canon) {
            continue;
        }
        // Only hash LegoStarwars.exe if it's actually present here.
        if pc::entry(&dir, pc::EXE_NAME).is_none_or(|p| !p.is_file()) {
            continue;
        }
        if let Ok(install) = pc::check_against(&dir, sha256) {
            found.push(install.root);
        }
    }
    found.sort();
    found
}

/// Scans standard Linux locations using the current user's environment.
pub fn find_installs_system(data_dir: &Path) -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        return Vec::new();
    };
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let wineprefix_env = std::env::var_os("WINEPREFIX")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let own_prefix = pc::prefix(data_dir);
    let run_dir = crate::pc_saves::run_dir(data_dir);
    let playback_dir = crate::pc_saves::playback_dir(data_dir);
    find_installs_in(
        &home,
        &config_home,
        &data_home,
        wineprefix_env.as_deref(),
        &[&own_prefix, &run_dir, &playback_dir],
        pc::JP_SHA256,
    )
}
