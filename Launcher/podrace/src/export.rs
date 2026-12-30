//! "Save a report": one zip a runner can send after a bad run, with the emulator's logs (which hold
//! the link's counters each way), the launcher's settings without the TURN login, the launcher's
//! own messages and the versions. Players post it in public, so what they typed in the room and its
//! code are left out, and the home folder is shortened except in the logs of the games.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::room_log::Log;
use crate::settings::{Dirs, Settings};

/// A log over this is cut to its last part: the end of a run is what explains how it ended.
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;

/// Dolphin's config files worth sending: the options a run used. Others can hold logins.
const CONFIG_FILES: [&str; 2] = ["Dolphin.ini", "GFX.ini"];

/// The settings as they'd be shared: the TURN login left out.
fn redacted(settings: &Settings) -> String {
    let mut s = settings.clone();
    if !s.turn_user.is_empty() {
        s.turn_user = "(set, not exported)".into();
    }
    if !s.turn_pass.is_empty() {
        s.turn_pass = "(set, not exported)".into();
    }
    serde_json::to_string_pretty(&s).unwrap_or_default()
}

const SEPARATORS: [char; 2] = ['/', '\\'];

/// What follows `home` in `text`, if `text` begins with it. Either separator will do, and any number of
/// them: JSON doubles a backslash, and Wine writes a Linux folder as `Z:\home\me`.
fn after_home<'a>(text: &'a str, home: &str, windows: bool) -> Option<&'a str> {
    let (mut text, mut home) = (text, home);
    while let Some(want) = home.chars().next() {
        let c = text.chars().next()?;
        if SEPARATORS.contains(&want) && SEPARATORS.contains(&c) {
            (text, home) = (text.trim_start_matches(SEPARATORS), home.trim_start_matches(SEPARATORS));
        } else if c == want || windows && c.to_lowercase().eq(want.to_lowercase()) {
            (text, home) = (&text[c.len_utf8()..], &home[want.len_utf8()..]);
        } else {
            return None;
        }
    }
    // Not the folder of someone whose name only begins the same.
    (!text.starts_with(char::is_alphanumeric)).then_some(text)
}

/// `text` with the player's home folder, which has their name in it, as `~` or `%USERPROFILE%`.
fn without_home(text: &str, home: &str, windows: bool) -> String {
    let home = home.trim_end_matches(SEPARATORS);
    // "/" and "C:\\" name nobody, and would be found everywhere.
    if home.is_empty() || home.ends_with(':') {
        return text.to_string();
    }
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(c) = rest.chars().next() {
        if let Some(after) = after_home(rest, home, windows) {
            out.push_str(if windows { "%USERPROFILE%" } else { "~" });
            rest = after;
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// A file's contents, or its last MAX_LOG_BYTES with a note at the top that the start was cut.
fn tail(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut out = Vec::new();
    if size > MAX_LOG_BYTES {
        out.extend_from_slice(
            format!(
                "[Podrace: the first {} bytes were cut]\n",
                size - MAX_LOG_BYTES
            )
            .as_bytes(),
        );
        file.seek(SeekFrom::Start(size - MAX_LOG_BYTES))?;
    }
    file.read_to_end(&mut out)?;
    Ok(out)
}

/// Writes the zip to `to`; returns how many files went in.
pub fn write(
    to: &Path,
    dirs: &Dirs,
    settings: &Settings,
    log: &Log,
) -> Result<usize, String> {
    let home = directories::BaseDirs::new().map(|dirs| dirs.home_dir().display().to_string());
    write_from(to, dirs, settings, log, &home.unwrap_or_default())
}

fn write_from(to: &Path, dirs: &Dirs, settings: &Settings, log: &Log, home: &str) -> Result<usize, String> {
    let shorten = |text: &str| without_home(text, home, cfg!(windows));
    let file =
        std::fs::File::create(to).map_err(|e| format!("couldn't create {}: {e}", to.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut count = 0;
    let mut add =
        |zip: &mut zip::ZipWriter<std::fs::File>, name: &str, data: &[u8]| -> Result<(), String> {
            zip.start_file(name, options)
                .and_then(|()| zip.write_all(data).map_err(Into::into))
                .map_err(|e| format!("couldn't write {name}: {e}"))?;
            count += 1;
            Ok(())
        };

    let mut about = format!(
        "Podrace {}\nOS: {} {}\nEmulator: {}\nUser folder: {}\n",
        crate::VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        crate::game::find_emulator(settings)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found".into()),
        dirs.user.display(),
    );
    if !log.runs().is_empty() {
        about.push_str("Runs in a room, by the id that both players' reports have:\n");
    }
    for (started, id) in log.runs() {
        let (y, mo, d, h, mi, s) = crate::replays::civil(*started);
        about.push_str(&format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC {id}\n"));
    }
    add(&mut zip, "about.txt", shorten(&about).as_bytes())?;
    add(&mut zip, "settings.json", shorten(&redacted(settings)).as_bytes())?;
    let mut messages = log.for_report().join("\n");
    messages.push('\n');
    add(&mut zip, "launcher.txt", shorten(&messages).as_bytes())?;

    if let Ok(entries) = std::fs::read_dir(dirs.user.join("Logs")) {
        let mut paths: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        paths.sort();
        for path in paths {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Ok(data) = tail(&path) {
                add(&mut zip, &format!("Logs/{name}"), &data)?;
            }
        }
    }
    // The PC game's, with earlier runs' and its minidumps (never over MAX_LOG_BYTES).
    for path in crate::pc::log_files(&dirs.data) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Ok(data) = tail(&path) {
            add(&mut zip, &format!("Logs/{name}"), &data)?;
        }
    }
    for name in CONFIG_FILES {
        if let Ok(data) = std::fs::read(dirs.user.join("Config").join(name)) {
            let text = shorten(&String::from_utf8_lossy(&data));
            add(&mut zip, &format!("Config/{name}"), text.as_bytes())?;
        }
    }
    zip.finish()
        .map_err(|e| format!("couldn't finish the zip: {e}"))?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zips_logs_and_settings_without_the_turn_login() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            config: dir.path().join("config"),
            data: dir.path().join("data"),
            user: dir.path().join("user"),
        };
        std::fs::create_dir_all(&dirs.data).unwrap();
        std::fs::create_dir_all(dirs.user.join("Logs")).unwrap();
        std::fs::create_dir_all(dirs.user.join("Config")).unwrap();
        std::fs::write(dirs.data.join("pc-run.log"), "Podrace PC: ok\n").unwrap();
        std::fs::write(dirs.data.join("pc-game.3.log"), "Podrace PC: crash: here\n").unwrap();
        std::fs::write(dirs.data.join("pc-game.3.dmp"), "MDMP").unwrap();
        std::fs::write(
            dirs.user.join("Logs/podrace-run.log"),
            "Link at the end: 3 links built",
        )
        .unwrap();
        std::fs::write(dirs.user.join("Config/GFX.ini"), "[Settings]").unwrap();
        std::fs::write(
            dirs.user.join("Config/RetroAchievements.ini"),
            "ApiToken = secret",
        )
        .unwrap();
        let settings = Settings {
            turn_user: "runner".into(),
            turn_pass: "hunter2".into(),
            ..Settings::default()
        };
        let out = dir.path().join("logs.zip");
        let mut log = Log::default();
        log.push("Linked.".into());
        let count = write(&out, &dirs, &settings, &log).unwrap();
        assert_eq!(count, 8);

        let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let mut read = |name: &str| {
            let mut text = String::new();
            zip.by_name(name)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            text
        };
        assert!(read("Logs/podrace-run.log").contains("3 links built"));
        assert!(read("Logs/pc-run.log").contains("Podrace PC: ok"));
        assert!(read("Logs/pc-game.3.log").contains("crash: here"));
        assert_eq!(read("Logs/pc-game.3.dmp"), "MDMP");
        assert_eq!(read("launcher.txt"), "Linked.\n");
        assert!(read("about.txt").contains(crate::VERSION));
        let json = read("settings.json");
        assert!(!json.contains("hunter2") && !json.contains("runner"));
        assert_eq!(read("Config/GFX.ini"), "[Settings]");
        assert!(zip.by_name("Config/RetroAchievements.ini").is_err());
    }

    #[test]
    fn leaves_out_the_chat_the_code_and_the_home_folder() {
        use podrace_proto::ServerMsg;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("Jane Doe");
        let mut app = crate::ui::previews::app(&home, true);
        app.dirs.user = home.join("podrace/User");
        app.settings.disc = Some(home.join("Games/lsw.iso"));
        // So that no game starts.
        app.settings.emulator = Some(home.join("missing/podrace-emu"));
        crate::ui::previews::enter_room(&mut app, crate::RoomMode::GameCube, 0, true);
        for seat in [0, 1] {
            app.on_server(ServerMsg::Joined {
                room: "WXYZ".into(),
                seat,
                id: "me".into(),
                player_ports: true,
                room_settings: true,
                fast_loads_supported: true,
                mod_options: true,
                resume: Some("token".into()),
            });
        }
        app.on_server(ServerMsg::Chat { text: "my number is 555".into() });
        std::fs::create_dir_all(app.dirs.user.join("Config")).unwrap();
        let ini = format!("ISOPath0 = {}", home.join("Games").display());
        std::fs::write(app.dirs.user.join("Config/Dolphin.ini"), ini).unwrap();
        app.log.push(format!("Couldn't save a replay of this run: {}", home.join("x").display()));
        app.on_server(ServerMsg::Start {
            delay: 0,
            run: "0123456789abcdef".into(),
            swapped: false,
            fast_loads: false,
        });
        // The room still shows all of it, and not the run's id.
        let shown = app.log.join("\n");
        assert!(shown.contains("Room WXYZ is open.") && shown.contains("Joined room WXYZ."), "{shown}");
        assert!(shown.contains("Partner: my number is 555") && !shown.contains("0123456789abcdef"), "{shown}");

        let out = dir.path().join("report.zip");
        let report = |app: &crate::App| {
            write_from(&out, &app.dirs, &app.settings, &app.log, &home.display().to_string()).unwrap();
            let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
            ["about.txt", "settings.json", "launcher.txt", "Config/Dolphin.ini"].map(|name| {
                let mut text = String::new();
                zip.by_name(name).unwrap().read_to_string(&mut text).unwrap();
                text
            })
        };
        let [about, settings, launcher, ini] = report(&app);
        for text in [&about, &settings, &launcher, &ini] {
            for private in ["WXYZ", "555", "Jane"] {
                assert!(!text.contains(private), "{private} is in: {text}");
            }
        }
        assert!(launcher.contains("The room is open.\nJoined the room.\nPartner: (chat message left out)\n"), "{launcher}");
        assert!(about.contains(" UTC 0123456789abcdef\n"), "{about}");
        assert!(serde_json::from_str::<Settings>(&settings).unwrap().disc.unwrap().ends_with("Games/lsw.iso"));

        // Another room empties the messages. The run is still named.
        app.log.clear();
        let [about, _, launcher, _] = report(&app);
        assert!(about.contains(" UTC 0123456789abcdef\n") && launcher == "\n");
    }

    #[test]
    fn shortens_the_home_folder_however_it_is_written() {
        for (text, short) in [
            (r"C:\Users\Jané\AppData\podrace-emu.exe", r"%USERPROFILE%\AppData\podrace-emu.exe"),
            (r"c:/users/JANÉ/lsw.iso and C:\Users\Jané.", r"%USERPROFILE%/lsw.iso and %USERPROFILE%."),
            (r#"{"disc": "C:\\Users\\Jané\\lsw.iso"}"#, r#"{"disc": "%USERPROFILE%\\lsw.iso"}"#),
            (r"\\?\C:\Users\Jané", r"\\?\%USERPROFILE%"),
            (r"C:\Users\Janéa\x, D:\Users\Jané\x", r"C:\Users\Janéa\x, D:\Users\Jané\x"),
        ] {
            assert_eq!(without_home(text, r"C:\Users\Jané\", true), short);
        }
        for (text, short) in [
            ("/home/jane/lsw.iso, /home/janet/x", "~/lsw.iso, /home/janet/x"),
            (r"Z:\home\jane\lsw.iso", r"Z:~\lsw.iso"),
            ("/home/Jane/x", "/home/Jane/x"),
        ] {
            assert_eq!(without_home(text, "/home/jane", false), short);
        }
        for home in ["", "/", r"C:\"] {
            assert_eq!(without_home(r"/a C:\b", home, true), r"/a C:\b");
        }
    }

    #[test]
    fn cuts_a_long_log_to_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.log");
        let mut data = vec![b'a'; (MAX_LOG_BYTES + 10) as usize];
        data.extend_from_slice(b"the end");
        std::fs::write(&path, &data).unwrap();
        let out = tail(&path).unwrap();
        assert!(out.starts_with(b"[Podrace: the first 17 bytes were cut]\n"));
        assert!(out.ends_with(b"the end"));
    }
}
