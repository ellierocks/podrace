//! Gecko codes: kept in Podrace's config, handed to the emulator as an INI for each run
//! (ORCA_LINK_GECKO, see Source/Core/Core/Orca/Profile.h LinkCodesFile). In a room both players
//! run the host's.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::disc::LSW1;
use crate::settings::{write_whole, Dirs};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Code {
    pub name: String,
    pub creator: String,
    pub notes: String,
    /// The code itself, one "XXXXXXXX YYYYYYYY" pair per line.
    pub lines: String,
    pub enabled: bool,
}

impl Code {
    /// The code's words, normalized ("04001234 00000063"), or why it can't run.
    pub fn words(&self) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for (i, line) in self.lines.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            let ok = parts.len() == 2
                && parts
                    .iter()
                    .all(|p| p.len() == 8 && p.chars().all(|c| c.is_ascii_hexdigit()));
            if !ok {
                return Err(format!(
                    "Line {} isn't two 8-digit hex words: {line}",
                    i + 1
                ));
            }
            out.push(format!(
                "{} {}",
                parts[0].to_ascii_uppercase(),
                parts[1].to_ascii_uppercase()
            ));
        }
        if out.is_empty() {
            return Err("The code has no lines.".into());
        }
        Ok(out)
    }

    pub fn problem(&self, all: &[Code]) -> Option<String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Some("Give the code a name.".into());
        }
        if name.contains(['[', ']']) {
            return Some("A name can't contain [ or ].".into());
        }
        if all.iter().filter(|c| c.name.trim() == name).count() > 1 {
            return Some(format!("Two codes are called {name}."));
        }
        self.words().err()
    }
}

/// Codes bundled with Podrace, in Dolphin's GameSettings format.
const BUNDLED: &str = include_str!("../assets/codes.ini");

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Codes {
    pub list: Vec<Code>,
    /// Bundled codes from `ADDED_LATER` this list has already been given, so one a player deleted
    /// stays deleted.
    pub offered: Vec<String>,
}

/// Bundled codes that came after players already had a saved list. Each is added once, turned off.
const ADDED_LATER: [&str; 2] = ["No Title Movie", "Skip Status Screens"];

/// Where a codes.json that can't be read goes.
const DAMAGED: &str = "codes.damaged.json";

impl Codes {
    /// The saved codes, or on first launch (no codes.json yet) the bundled ones, all off. A file that
    /// can't be read is set aside, so that the next `save` doesn't replace codes the player added.
    pub fn load(dirs: &Dirs) -> Self {
        let path = dirs.config.join("codes.json");
        let read = std::fs::read_to_string(&path).and_then(|text| Ok(serde_json::from_str::<Self>(&text)?));
        match read {
            Ok(mut saved) => {
                saved.upgrade_nocuts();
                saved.add_new_bundled();
                saved
            }
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("Podrace: couldn't read {}, so it's now {DAMAGED}: {e}", path.display());
                    let _ = std::fs::rename(&path, dirs.config.join(DAMAGED));
                }
                Self::bundled()
            }
        }
    }

    /// Adds each bundled code in `ADDED_LATER` this list hasn't been given yet, turned off. One the
    /// player already has (by name) is left as it is.
    fn add_new_bundled(&mut self) {
        let bundled = Self::bundled();
        for name in ADDED_LATER {
            if self.offered.iter().any(|n| n == name) {
                continue;
            }
            self.offered.push(name.to_string());
            if self.list.iter().any(|c| c.name.trim() == name) {
                continue;
            }
            if let Some(code) = bundled.list.iter().find(|c| c.name == name) {
                self.list.push(code.clone());
            }
        }
    }

    /// Replaces an unmodified Nocuts Noships 3.9, which 0.8.0 to 0.9.0 came with, or 4.0, which 1.0.0 to 1.2.1 came
    /// with, with the bundled one, keeping the user's enabled toggle and notes intact. 3.9 always skipped Story's status
    /// screens, and 4.0 sped them up.
    fn upgrade_nocuts(&mut self) {
        const NOCUTS: &str = "Nocuts Noships 4.1";
        const OLD: [(&str, &str); 2] = [
            ("Nocuts Noships 3.9", "5cdda122bf2cd617d9a698ce47c0c6b98604bf57c8f9990668adb3a5c7f94d48"),
            ("Nocuts Noships 4.0", "b8990344caed2b27c852725d3109afe6260e0d864ad90a3225060d0c4b8e1f7f"),
        ];
        if self.list.iter().any(|code| code.name == NOCUTS) {
            return;
        }
        let bundled = Self::bundled();
        let Some(new) = bundled.list.iter().find(|code| code.name == NOCUTS) else { return };
        for saved in &mut self.list {
            let Some((_, hash)) = OLD.iter().find(|(name, _)| *name == saved.name) else { continue };
            if saved.creator == new.creator
                && saved.words().is_ok_and(|words| format!("{:x}", Sha256::digest(words.join("\n"))) == *hash)
            {
                saved.name.clone_from(&new.name);
                saved.lines.clone_from(&new.lines);
            }
        }
    }

    /// The codes Podrace ships with (assets/codes.ini), none turned on.
    pub fn bundled() -> Self {
        let mut list = parse(BUNDLED);
        for code in &mut list {
            code.enabled = false;
        }
        Self {
            list,
            offered: ADDED_LATER.iter().map(|n| n.to_string()).collect(),
        }
    }

    /// Whether codes.json was written.
    pub fn save(&self, dirs: &Dirs) -> bool {
        let _ = std::fs::create_dir_all(&dirs.config);
        serde_json::to_string_pretty(self)
            .is_ok_and(|text| write_whole(&dirs.config.join("codes.json"), text.as_bytes()).is_ok())
    }

    /// The enabled codes that can run. An enabled code with a problem is left out (and shown as
    /// such), so what both players compare is exactly what the games run.
    pub fn active(&self) -> Vec<(&Code, Vec<String>)> {
        self.list
            .iter()
            .filter(|c| c.enabled && c.problem(&self.list).is_none())
            .filter_map(|c| c.words().ok().map(|w| (c, w)))
            .collect()
    }

    /// Formats the active codes in Dolphin's INI format (`[Gecko]` + `[Gecko_Enabled]`); None when
    /// no code is on.
    pub fn active_ini(&self) -> Option<String> {
        let active = self.active();
        if active.is_empty() {
            return None;
        }
        let mut gecko = String::from("[Gecko]\n");
        let mut enabled = String::from("[Gecko_Enabled]\n");
        for (code, words) in &active {
            let name = code.name.trim();
            gecko.push('$');
            gecko.push_str(name);
            if !code.creator.trim().is_empty() {
                gecko.push_str(&format!(
                    " [{}]",
                    code.creator.trim().replace(['[', ']'], "")
                ));
            }
            gecko.push('\n');
            for word in words {
                gecko.push_str(word);
                gecko.push('\n');
            }
            enabled.push('$');
            enabled.push_str(name);
            enabled.push('\n');
        }
        Some(format!("{gecko}{enabled}"))
    }

    /// Names of the active codes, in order.
    pub fn active_names(&self) -> Vec<String> {
        self.active()
            .into_iter()
            .map(|(code, _)| code.name.trim().to_string())
            .collect()
    }

    /// Writes the active codes for the emulator; None when no code is on.
    pub fn write_run_file(&self, user: &Path) -> Result<Option<PathBuf>, String> {
        let Some(ini) = self.active_ini() else {
            return Ok(None);
        };
        let dir = user.join("Podrace");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{LSW1}-run-codes.ini"));
        std::fs::write(&path, ini).map_err(|e| e.to_string())?;
        Ok(Some(path))
    }

    /// Parses and sanitizes a remote host's Gecko INI (keeping only valid `[Gecko]` /
    /// `[Gecko_Enabled]` codes) and writes it for the emulator without touching local `codes.json`.
    pub fn write_sanitized_ini(ini: &str, user: &Path) -> Result<Option<PathBuf>, String> {
        let parsed = Self {
            list: parse(ini),
            ..Self::default()
        };
        parsed.write_run_file(user)
    }

    /// Adds codes, renaming any whose name is taken. Returns how many were added.
    pub fn add(&mut self, codes: Vec<Code>) -> usize {
        let n = codes.len();
        for mut code in codes {
            let base = code.name.trim().to_string();
            let mut k = 2;
            while self.list.iter().any(|c| c.name.trim() == code.name.trim()) {
                code.name = format!("{base} ({k})");
                k += 1;
            }
            self.list.push(code);
        }
        n
    }
}

/// Codes in Dolphin's format: a GameSettings INI ([Gecko] and [Gecko_Enabled]) or pasted text
/// ("$Name [creator]", "*notes", code lines). Pasted codes, with no [Gecko_Enabled] to say,
/// come in turned on.
pub fn parse(text: &str) -> Vec<Code> {
    let has_sections = text.lines().any(|l| l.trim_start().starts_with('['));
    let mut section = if has_sections { "" } else { "gecko" }.to_string();
    let mut codes: Vec<Code> = Vec::new();
    let mut enabled_names: Vec<String> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_ascii_lowercase();
            continue;
        }
        match section.as_str() {
            "gecko" => {
                if let Some(head) = line.strip_prefix('$') {
                    let (name, creator) = match head.split_once('[') {
                        Some((n, rest)) => (n, rest.split(']').next().unwrap_or("")),
                        None => (head, ""),
                    };
                    codes.push(Code {
                        name: name.trim().to_string(),
                        creator: creator.trim().to_string(),
                        enabled: !has_sections,
                        ..Code::default()
                    });
                } else if let Some(note) = line.strip_prefix('*') {
                    if let Some(code) = codes.last_mut() {
                        if !code.notes.is_empty() {
                            code.notes.push('\n');
                        }
                        code.notes.push_str(note.trim());
                    }
                } else if let Some(code) = codes.last_mut() {
                    code.lines.push_str(line);
                    code.lines.push('\n');
                }
            }
            "gecko_enabled" => {
                if let Some(name) = line.strip_prefix('$') {
                    enabled_names.push(name.trim().to_string());
                }
            }
            _ => {}
        }
    }
    for code in &mut codes {
        if enabled_names.contains(&code.name) {
            code.enabled = true;
        }
        code.lines = code.lines.trim_end().to_string();
    }
    codes.retain(|c| !c.name.is_empty());
    codes
}

/// Dolphin's own codes for the game, where a Dolphin install keeps them.
pub fn dolphin_game_inis() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(base) = directories::BaseDirs::new() {
        if cfg!(windows) {
            dirs.push(base.config_dir().join("Dolphin Emulator"));
            if let Some(user) = directories::UserDirs::new() {
                if let Some(docs) = user.document_dir() {
                    dirs.push(docs.join("Dolphin Emulator"));
                }
            }
        } else {
            dirs.push(base.data_dir().join("dolphin-emu"));
            dirs.push(
                base.home_dir()
                    .join(".var/app/org.DolphinEmu.dolphin-emu/data/dolphin-emu"),
            );
            dirs.push(base.home_dir().join(".dolphin-emu"));
        }
    }
    dirs.into_iter()
        .map(|d| d.join("GameSettings").join(format!("{LSW1}.ini")))
        .filter(|p| p.is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "[Gecko]\n$Infinite studs [someone]\n*Keeps your studs at max.\n\
                       04001234 05F5E0FF\n$Off code\n04005678 00000001\n\
                       [Gecko_Enabled]\n$Infinite studs\n";

    #[test]
    fn parses_dolphin_ini() {
        let codes = parse(INI);
        assert_eq!(codes.len(), 2);
        assert_eq!(codes[0].name, "Infinite studs");
        assert_eq!(codes[0].creator, "someone");
        assert_eq!(codes[0].notes, "Keeps your studs at max.");
        assert_eq!(codes[0].lines, "04001234 05F5E0FF");
        assert!(codes[0].enabled);
        assert!(!codes[1].enabled);
    }

    #[test]
    fn damaged_codes_are_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_path_buf();
        let dirs = Dirs { config: folder.clone(), data: folder.clone(), user: folder.clone() };
        let damaged = br#"{"list":[{"name":"Mine","lines":"0400"#;
        std::fs::write(folder.join("codes.json"), damaged).unwrap();
        let codes = Codes::load(&dirs);
        assert_eq!(codes.list, Codes::bundled().list);
        codes.save(&dirs);
        assert_eq!(std::fs::read(folder.join(DAMAGED)).unwrap(), damaged);
    }

    #[test]
    fn bundled_codes_are_valid_and_off() {
        let codes = Codes::bundled();
        let names: Vec<&str> = codes.list.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Baby Menu",
                "Cutscene Pausing",
                "No Title Movie",
                "Nocuts Noships 4.1",
                "Only Barrel",
                "Skip Status Screens"
            ]
        );
        for code in &codes.list {
            assert!(!code.enabled);
            assert_eq!(code.problem(&codes.list), None);
        }
        // Dolphin's Gecko codelist holds 3,256 bytes (407 8-byte records).
        let total_bytes: usize = codes
            .list
            .iter()
            .map(|c| c.words().unwrap().len() * 8)
            .sum();
        assert!(total_bytes <= 1800, "bundled codes grew to {total_bytes} bytes");
    }

    fn saved_nocuts(lines: &str) -> Codes {
        Codes {
            list: vec![Code {
                name: "Nocuts Noships 3.9".into(),
                creator: "coolestto".into(),
                notes: "keep me".into(),
                lines: lines.into(),
                enabled: true,
            }],
            ..Codes::default()
        }
    }

    #[test]
    fn saved_lists_get_new_bundled_codes_once() {
        let mut codes = saved_nocuts("0440911B 00000000");
        codes.add_new_bundled();
        let added: Vec<&Code> = codes
            .list
            .iter()
            .filter(|c| c.name == "No Title Movie")
            .collect();
        assert_eq!(added.len(), 1);
        assert!(!added[0].enabled);
        assert_eq!(added[0].lines, "044090EC 7F7FFFFF");
        // Deleted by the player: it stays deleted.
        codes.list.retain(|c| c.name != "No Title Movie");
        codes.add_new_bundled();
        assert!(codes.list.iter().all(|c| c.name != "No Title Movie"));
        // A fresh list already has it, and isn't given a second copy.
        let mut fresh = Codes::bundled();
        fresh.add_new_bundled();
        assert_eq!(
            fresh
                .list
                .iter()
                .filter(|c| c.name == "No Title Movie")
                .count(),
            1
        );
    }

    #[test]
    fn upgrade_nocuts_waits_if_4_1_is_already_saved() {
        let mut codes = saved_nocuts(include_str!("testdata/nocuts-3.9.txt"));
        codes.list.push(Code {
            name: "Nocuts Noships 4.1".into(),
            ..Code::default()
        });
        codes.upgrade_nocuts();
        assert_eq!(codes.list[0].name, "Nocuts Noships 3.9");
    }

    #[test]
    fn upgrade_nocuts_takes_3_9() {
        let mut codes = saved_nocuts(include_str!("testdata/nocuts-3.9.txt"));
        codes.upgrade_nocuts();
        let bundled = Codes::bundled();
        let expected = bundled
            .list
            .iter()
            .find(|c| c.name == "Nocuts Noships 4.1")
            .unwrap();
        assert_eq!(codes.list[0].name, "Nocuts Noships 4.1");
        assert_eq!(codes.list[0].lines, expected.lines);
        assert!(codes.list[0].enabled);
        assert_eq!(codes.list[0].notes, "keep me");
    }

    #[test]
    fn upgrade_nocuts_takes_4_0() {
        let mut codes = saved_nocuts(include_str!("testdata/nocuts-4.0.txt"));
        codes.list[0].name = "Nocuts Noships 4.0".into();
        codes.upgrade_nocuts();
        let bundled = Codes::bundled();
        let new = bundled.list.iter().find(|c| c.name == "Nocuts Noships 4.1").unwrap();
        assert_eq!((&codes.list[0].name, &codes.list[0].lines), (&new.name, &new.lines));
        assert!(codes.list[0].enabled);
        // Without the lines that sped up status screens.
        assert!(!new.lines.contains("040DA6") && !new.lines.contains("040DBBD8"));
    }

    #[test]
    fn upgrade_nocuts_leaves_modified_copy_alone() {
        let mut codes = saved_nocuts("0440911B 00000000");
        codes.upgrade_nocuts();
        assert_eq!(codes.list[0].name, "Nocuts Noships 3.9");
        assert_eq!(codes.list[0].lines, "0440911B 00000000");
        assert!(codes.list[0].enabled);
        assert_eq!(codes.list[0].notes, "keep me");
    }

    #[test]
    fn pasted_codes_are_on() {
        let codes = parse("$A\n04001234 00000001\n04001238 00000002\n");
        assert_eq!(codes.len(), 1);
        assert!(codes[0].enabled);
        assert_eq!(codes[0].words().unwrap().len(), 2);
    }

    #[test]
    fn rejects_bad_lines() {
        let code = Code {
            name: "x".into(),
            lines: "0400123 1".into(),
            enabled: true,
            ..Code::default()
        };
        assert!(code.words().is_err());
        let codes = Codes {
            list: vec![code],
            ..Codes::default()
        };
        assert!(codes.active().is_empty());
    }

    #[test]
    fn run_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("podrace-codes-{}", std::process::id()));
        let codes = Codes {
            list: parse(INI),
            ..Codes::default()
        };
        let path = codes.write_run_file(&dir).unwrap().unwrap();
        let back = parse(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "Infinite studs");
        assert!(back[0].enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_sanitized_ini_strips_non_gecko_sections() {
        let dir = tempfile::tempdir().unwrap();
        let hostile = "[Core]\nCPUThread = True\n[Gecko]\n$Safe [host]\n04001234 00000001\n\
                       [Gecko_Enabled]\n$Safe\n";
        let path = Codes::write_sanitized_ini(hostile, dir.path())
            .unwrap()
            .unwrap();
        let written = std::fs::read_to_string(path).unwrap();
        assert!(!written.contains("[Core]"));
        assert!(!written.contains("CPUThread"));
        assert!(written.contains("$Safe [host]\n04001234 00000001\n"));
        assert!(written.contains("[Gecko_Enabled]\n$Safe\n"));
    }
}
