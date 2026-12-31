//! Podrace in the apps menu and on the desktop, on Linux, where it comes as a zip. The Windows installer
//! makes these itself (Tools/podrace/podrace.wxs).

use std::io::Write;
use std::path::{Path, PathBuf};

/// The entries' file name without `.desktop`. Desktops find the window's icon through it.
pub const APP_ID: &str = "podrace";
pub const ICON: &[u8] = include_bytes!("../assets/podrace.png");
/// In the entries Podrace wrote, so that it never changes one that somebody made.
const MARK: &str = "X-Podrace-Shortcut=true";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Apps,
    Desktop,
}

pub struct Shortcuts {
    exe: PathBuf,
    data: PathBuf,
    /// None where there is no desktop folder.
    desktop: Option<PathBuf>,
}

impl Shortcuts {
    pub fn find(exe: &Path) -> Option<Self> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let desktop = directories::UserDirs::new()
            .and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
            .filter(|dir| dir.is_dir());
        Some(Self::at(exe, directories::BaseDirs::new()?.data_dir(), desktop))
    }

    pub fn at(exe: &Path, data: &Path, desktop: Option<PathBuf>) -> Self {
        Self { exe: exe.into(), data: data.into(), desktop }
    }

    pub fn offers(&self, place: Place) -> bool {
        self.file(place).is_some()
    }

    pub fn has(&self, place: Place) -> bool {
        self.file(place).is_some_and(|file| file.exists())
    }

    pub fn set(&self, place: Place, on: bool) -> Result<(), String> {
        let Some(file) = self.file(place) else {
            return Err("there is no desktop folder".into());
        };
        let failed = |e: std::io::Error| format!("{}: {e}", file.display());
        if !on {
            std::fs::remove_file(&file).map_err(failed)?;
            if !self.has(Place::Apps) && !self.has(Place::Desktop) {
                let _ = std::fs::remove_file(self.icon());
            }
            return Ok(());
        }
        if file.exists() {
            return Ok(());
        }
        write(&self.icon(), ICON, false).map_err(|e| format!("{}: {e}", self.icon().display()))?;
        write(&file, self.entry()?.as_bytes(), true).map_err(failed)?;
        if place == Place::Desktop {
            trust(file);
        }
        Ok(())
    }

    /// Points Podrace's own entries here if the Podrace they opened is gone: its folder was moved or
    /// renamed. Two copies of Podrace don't take them from each other.
    pub fn follow(&self) {
        let Ok(entry) = self.entry() else { return };
        for place in [Place::Apps, Place::Desktop] {
            let Some(file) = self.file(place) else { continue };
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            if !text.lines().any(|line| line == MARK) || text == entry {
                continue;
            }
            let opens = text.lines().find_map(|line| line.strip_prefix("TryExec=")).unwrap_or_default();
            if opens != escape(&self.exe.to_string_lossy()) && Path::new(&unescape(opens)).exists() {
                continue;
            }
            if write(&self.icon(), ICON, false).and_then(|()| write(&file, entry.as_bytes(), true)).is_ok()
                && place == Place::Desktop
            {
                trust(file);
            }
        }
    }

    fn file(&self, place: Place) -> Option<PathBuf> {
        let folder = match place {
            Place::Apps => self.data.join("applications"),
            Place::Desktop => self.desktop.clone()?,
        };
        Some(folder.join(format!("{APP_ID}.desktop")))
    }

    fn icon(&self) -> PathBuf {
        self.data.join(format!("icons/hicolor/256x256/apps/{APP_ID}.png"))
    }

    /// TryExec hides the entry once Podrace's folder is deleted.
    fn entry(&self) -> Result<String, String> {
        let exe = self.exe.to_str().ok_or("Podrace's folder has a name that shortcuts can't hold")?;
        let mut quoted = String::new();
        for c in exe.chars() {
            match c {
                '"' | '`' | '$' | '\\' => quoted.extend(['\\', c]),
                '%' => quoted.push_str("%%"),
                c => quoted.push(c),
            }
        }
        let (command, exe) = (escape(&format!("\"{quoted}\"")), escape(exe));
        let icon = escape(&self.icon().to_string_lossy());
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName=Podrace\nComment=Rollback co-op for LEGO Star Wars: The Video Game\n\
             Exec={command}\nTryExec={exe}\nIcon={icon}\nTerminal=false\nCategories=Game;\n\
             StartupWMClass={APP_ID}\n{MARK}\n"
        ))
    }
}

/// A value in a desktop entry.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some(c) => c,
                None => '\\',
            },
            c => c,
        });
    }
    out
}

fn write(path: &Path, bytes: &[u8], _executable: bool) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(bytes)?;
    // Desktops only start an icon that is executable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if _executable { 0o755 } else { 0o644 };
        file.as_file().set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// GNOME's desktop icons and Xfce ask before they start an icon that isn't marked as trusted. The others
/// don't need it, and without `gio` the player is asked once.
fn trust(file: PathBuf) {
    if cfg!(test) {
        return;
    }
    std::thread::spawn(move || {
        use sha2::{Digest, Sha256};
        let sum = std::fs::read(&file).map(|bytes| format!("{:x}", Sha256::digest(bytes))).unwrap_or_default();
        for (key, value) in [("metadata::trusted", "true"), ("metadata::xfce-exe-checksum", &sum)] {
            let _ = std::process::Command::new("gio")
                .args(["set", "-t", "string"])
                .arg(&file)
                .args([key, value])
                .stderr(std::process::Stdio::null())
                .status();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(shortcuts: &Shortcuts, place: Place) -> String {
        std::fs::read_to_string(shortcuts.file(place).unwrap()).unwrap()
    }

    #[test]
    fn puts_both_in_and_takes_them_out() {
        let dir = tempfile::tempdir().unwrap();
        let desktop = dir.path().join("Desktop");
        let exe = dir.path().join("podrace");
        let shortcuts = Shortcuts::at(&exe, &dir.path().join("share"), Some(desktop));
        for place in [Place::Apps, Place::Desktop] {
            assert!(!shortcuts.has(place));
            shortcuts.set(place, true).unwrap();
            assert!(shortcuts.has(place));
        }
        assert_eq!(std::fs::read(shortcuts.icon()).unwrap(), ICON);
        shortcuts.set(Place::Desktop, false).unwrap();
        assert!(shortcuts.icon().exists(), "the apps menu still shows it");
        shortcuts.set(Place::Apps, false).unwrap();
        assert!(!shortcuts.icon().exists());
        let none = Shortcuts::at(&exe, dir.path(), None);
        assert!(!none.offers(Place::Desktop) && none.set(Place::Desktop, true).is_err());
    }

    #[test]
    fn a_folder_with_odd_characters_still_opens() {
        let shortcuts = Shortcuts::at(Path::new("/a b/100% $x\\y/podrace"), Path::new("/data"), None);
        let entry = shortcuts.entry().unwrap();
        assert!(entry.contains("\nExec=\"/a b/100%% \\\\$x\\\\\\\\y/podrace\"\n"), "{entry}");
        assert!(entry.contains("\nTryExec=/a b/100% $x\\\\y/podrace\n"), "{entry}");
        assert_eq!(unescape(&escape("a\\n\nb")), "a\\n\nb");
    }

    #[test]
    fn follows_a_moved_folder_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        std::fs::write(&old, "").unwrap();
        std::fs::write(&new, "").unwrap();
        let at = |exe: &Path| Shortcuts::at(exe, dir.path(), None);
        at(&old).set(Place::Apps, true).unwrap();
        let before = read(&at(&old), Place::Apps);
        at(&new).follow();
        assert_eq!(read(&at(&new), Place::Apps), before, "the other copy is still there");
        std::fs::remove_file(&old).unwrap();
        at(&new).follow();
        assert_eq!(read(&at(&new), Place::Apps), at(&new).entry().unwrap());

        // One that somebody made.
        let own = "[Desktop Entry]\nExec=/gone\n";
        std::fs::write(at(&new).file(Place::Apps).unwrap(), own).unwrap();
        at(&new).follow();
        at(&new).set(Place::Apps, true).unwrap();
        assert_eq!(read(&at(&new), Place::Apps), own);
    }
}
