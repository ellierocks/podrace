//! Whole-window previews of every page for both games, without a window, a game or a network.
//!
//! `Tools/podrace/preview-launcher-ui.sh OUT` writes them. They hold made-up players and files only.

use super::tests::{rasterize_egui, rasterize_pointed, Point};
use super::*;
use crate::attempts::{Attempt, RunKey};
use crate::mod_options::Value;
use crate::{Lobby, Peer};
use podrace_proto::{PlayerInfo, RoomSettings};

/// The launcher's default and smallest window sizes.
const SIZES: [(u32, u32); 2] = [(1000, 680), (820, 560)];

/// An app over an empty folder of its own, with the slow checks already answered.
pub(crate) fn app(dir: &std::path::Path, ready: bool) -> App {
    let dirs = settings::Dirs {
        config: dir.join("config"),
        data: dir.join("data"),
        user: dir.join("data/User"),
    };
    let _ = controls::ensure_defaults(&dirs.user);
    let mut settings = settings::Settings::default();
    let mut disc_id = None;
    if ready {
        settings.name = "Runner".into();
        (settings.setup_gc, settings.setup_pc) = (true, true);
        settings.disc = Some("/games/LEGO Star Wars (USA).rvz".into());
        settings.pc_game = Some("/games/LEGO Star Wars".into());
        disc_id = Some(disc::DiscId { game: disc::LSW1.into(), revision: 1 });
    }
    let mut app = App::assemble(
        dirs,
        settings,
        codes::Codes::default(),
        disc_id,
        update::Install::Zip("/nowhere".into()),
        std::sync::mpsc::channel(),
        egui::Context::default(),
    );
    app.pc_runner = || Ok("podrace-pc".into());
    app.adapter = Some(adapter::Status::Windows(adapter::Windows::default()));
    app.adapter_read_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
    app.pc_linux = Some(pc_linux::Monitor::fixed(pc_linux::SetupReport {
        ready: true,
        wine_version: Some("wine-10.0".into()),
        ..Default::default()
    }));
    if ready {
        let path = std::path::PathBuf::from("/games/LEGO Star Wars");
        app.pc_check = Some((
            path.clone(),
            Ok(pc::Install { exe: path.join(pc::EXE_NAME), root: path }),
        ));
    }
    let module = |id: &str, name: &str, about: &str, changes_game| crate::mods::Mod {
        id: id.into(),
        name: name.into(),
        author: "ellierocks".into(),
        version: "1.0".into(),
        about: about.into(),
        changes_game,
        hash: "0011223344556677".into(),
        ..Default::default()
    };
    app.gc_mods.found = Some(Ok(vec![
        module("nametags", "Nametags", "Shows each player's name over their character, in that player's color.", false),
        module("room-timer", "Room timer", "Shows how long the room took, and the time of the room before it.", false),
        module("room-retry", "Room retry", "Press Z and Start to go back to the start of the room.", true),
    ]));
    app.pc_mods.found = Some(Ok(vec![
        module("baby-menu", "Baby menu", "Lists the developers' LEGO Options menu in the pause menu, and lets you pause during cutscenes.", true),
        module("test-hud", "Test HUD", "Draws the frame number and both players' inputs.", false),
    ]));
    app.replays = Some(replay_list());
    app.pc_replays = Some(pc_replay_list());
    app
}

/// Two mods from files, next to those that are part of Podrace.
fn add_mods(app: &mut App, game: RoomMode) {
    std::fs::create_dir_all(&app.dirs.data).unwrap();
    let Some(Ok(mods)) = &mut app.mods_mut(game).found else { return };
    for (id, name, about, changes_game) in [
        ("moon-gravity", "Moon gravity", "Everyone falls more slowly, so jumps go higher and further.", true),
        ("test-card", "Test card", "Replaces two of the floors with a checkerboard.", false),
    ] {
        mods.push(crate::mods::Mod {
            id: id.into(),
            name: name.into(),
            author: "Another runner".into(),
            version: "1.0".into(),
            about: about.into(),
            changes_game,
            hash: "8899aabbccddeeff".into(),
            file: Some(format!("/data/mods/{id}.zip").into()),
            ships: false,
            code: changes_game,
            ..Default::default()
        });
    }
    *app.settings.mods_mut(game) = vec!["moon-gravity".into()];
}

/// The room timer with its real options, some of them changed, and its menu open.
pub(crate) fn add_options(app: &mut App, game: RoomMode) {
    let text = match game {
        RoomMode::GameCube => include_str!("../../../gc/mods/room-timer/mod.json"),
        RoomMode::Pc => include_str!("../../../pc/mods/room-timer/mod.json"),
    };
    let mut timer: crate::mods::Mod = serde_json::from_value({
        let mut fields: serde_json::Value = serde_json::from_str(text).unwrap();
        fields["id"] = "room-timer".into();
        fields["hash"] = "0011223344556677".into();
        fields
    })
    .unwrap();
    timer.code = true;
    let Some(Ok(mods)) = &mut app.mods_mut(game).found else { return };
    mods[1] = timer;
    let id = "room-timer".to_string();
    app.mods_mut(game).open.insert(id.clone());
    app.settings.mods_mut(game).push(id.clone());
    let set = [("size".to_string(), Value::Number(120)), ("previous".into(), Value::Switch(false))];
    app.settings.mod_options_mut(game).insert(id, set.into());
}

/// The kinds of options that the room timer doesn't have.
fn add_more_options(app: &mut App, game: RoomMode) {
    add_options(app, game);
    let (tags, retry) = match game {
        RoomMode::GameCube => (include_str!("../../../gc/mods/nametags/mod.json"), include_str!("../../../gc/mods/room-retry/mod.json")),
        RoomMode::Pc => (include_str!("../../../pc/mods/nametags/mod.json"), include_str!("../../../pc/mods/room-retry/mod.json")),
    };
    let mut mods = Vec::new();
    for (id, text) in [("nametags", tags), ("room-retry", retry)] {
        let mut fields: serde_json::Value = serde_json::from_str(text).unwrap();
        fields["id"] = id.into();
        fields["hash"] = "0011223344556677".into();
        mods.push(serde_json::from_value(fields).unwrap());
        app.mods_mut(game).open.insert(id.into());
    }
    app.mods_mut(game).found = Some(Ok(mods));
    *app.settings.mods_mut(game) = vec!["nametags".into(), "room-retry".into()];
}

/// The codes that come with Podrace, and one of the player's own that doesn't run.
fn add_codes(app: &mut App) {
    app.codes = codes::Codes::bundled();
    app.codes.list[0].enabled = true;
    app.codes.add(vec![Code {
        name: "Infinite studs".into(),
        creator: "Another runner".into(),
        notes: "Keeps your studs at max.".into(),
        lines: "04001234".into(),
        enabled: true,
    }]);
}

fn replay_list() -> Vec<replays::Replay> {
    (0..4u32)
        .map(|i| replays::Replay {
            path: format!("/replays/{i}.podrace").into(),
            meta: replays::Meta {
                version: VERSION.into(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: 1_790_000_000 - u64::from(i) * 90_000,
                room: if i % 2 == 0 { "KDRT".into() } else { String::new() },
                me: "Runner".into(),
                partner: if i % 2 == 0 { "Partner".into() } else { String::new() },
                solo: i % 2 == 1,
                revision: Some(1),
                fast_loads: i == 0,
                codes: i == 0,
                mods: if i < 2 {
                    let used = |id: &str, name: &str| crate::mods::Used {
                        id: id.into(),
                        name: name.into(),
                        version: "1.0".into(),
                        ..Default::default()
                    };
                    vec![used("room-timer", "Room timer"), used("room-retry", "Room retry")]
                } else {
                    Vec::new()
                },
                ..Default::default()
            },
            frames: if i == 2 { 60 * 73 } else { 60 * 60 * (41 + 7 * i) },
            length: None,
            size: 3_400_000,
            progress: Some(replays::Progress { new_game: true, furthest: [114, 44, 2, 39][i as usize] }),
            code_names: if i == 0 { vec!["Nocuts Noships 4.1".into()] } else { Vec::new() },
            attempts: Vec::new(),
            check: None,
            check_part: None,
            on_card: false,
        })
        .collect()
}

/// A run that finished these chapters, from a New Game at `start`. `seed` varies their times.
pub(crate) fn run(start: u32, chapters: impl IntoIterator<Item = usize>, seed: u32, stopped: Option<usize>) -> crate::runs::Run {
    use crate::runs::{End, Point, Run};
    let at = |ms: u32| Point { frame: (u64::from(ms) * 60 / 1001) as u32, ms };
    let start = start * 1001 / 60;
    let mut now = start;
    let mut ends = Vec::new();
    for chapter in chapters {
        let c = chapter as u32;
        let entered = at(now + 9_000);
        now += 95_000 + (c * 37 + 11) % 17 * 9_130 + (c * 7 + seed * 3) % 5 * 1_870;
        ends.push(End { chapter, entered, shown: Some(entered), at: at(now), free_play: None });
    }
    Run { start: Some(at(start)), ends, current: stopped.map(|c| (c, at(now + 9_000))), seen: true, ..Default::default() }
}

/// The attempts of a recording of this many frames that has one run in it.
pub(crate) fn only(run: crate::runs::Run, frames: u32) -> Vec<Attempt> {
    vec![Attempt { number: 1, end: frames, run, ..Default::default() }]
}

/// A session of attempts, of which the third got furthest. Each shows the title screen before it and after.
pub(crate) fn attempts() -> Vec<Attempt> {
    const TITLE: u32 = 4 * 60;
    let episode_three = || 11..17;
    let made: [(u32, u32, i32, u32, Vec<usize>, Option<usize>); 4] = [
        (9, 0x1_0001, 112, 0, vec![0], Some(1)),
        (2, 1, 2, 0, vec![], Some(0)),
        (50, 0x1_f801, 115, 1, episode_three().chain(0..4).collect(), Some(4)),
        (13, 3, 8, 0, vec![0, 1], None),
    ];
    made.into_iter()
        .zip(1..)
        .scan(0, |at, ((minutes, entered, level, resets, chapters, stopped), number)| {
            let start = std::mem::replace(at, *at + minutes * 60 * 60);
            let chosen = start + if number == 1 { 1100 } else { TITLE };
            Some(Attempt {
                number,
                start,
                end: *at + if number < 4 { TITLE } else { 0 },
                began: replays::frames_ms(start, true),
                length: None,
                chosen,
                resets,
                level,
                boot: (number == 1).then_some(0),
                entered,
                levels: entered.into(),
                run: run(chosen, chapters, number, stopped),
                deleted: false,
            })
        })
        .collect()
}

/// Makes the newest replay a console recording with several attempts.
pub(crate) fn add_attempts(app: &mut App) {
    let run = &console_runs()[0];
    let replay = &mut app.replays.as_mut().unwrap()[0];
    let path = std::mem::take(&mut replay.path);
    *replay = replays::Replay { path, on_card: false, ..run.replay() };
}

/// Gives the first PC run the same attempts. The game was restarted in the third.
pub(crate) fn add_pc_attempts(app: &mut App) {
    let attempts = attempts();
    let replay = &mut app.pc_replays.as_mut().unwrap()[0];
    replay.frames = attempts.last().unwrap().end;
    let first = attempts[2].start + attempts[2].frames() / 2;
    let part = |path: std::path::PathBuf, frames| pc_replays::Part { path, frames };
    let second = replay.path.with_file_name("0-restarted.podrace-pc");
    replay.parts = vec![part(replay.path.clone(), first), part(second, replay.frames - first)];
    replay.attempts = attempts;
}

/// Makes the newest PC run one sitting of practice, and the newest three on GameCube another.
pub(crate) fn add_practice(app: &mut App) {
    add_pc_attempts(app);
    app.pc_replays.as_mut().unwrap()[0].attempts.iter_mut().for_each(|attempt| attempt.run.marked = true);
    let mut started = 1_790_000_000;
    for (replay, minutes) in app.replays.as_mut().unwrap().iter_mut().zip([12, 7, 25]) {
        started -= u64::from(minutes) * 60;
        replay.frames = minutes * 60 * 60;
        replay.meta = replays::Meta { room: String::new(), partner: String::new(), solo: true, practice: true, started, ..replay.meta.clone() };
        replay.attempts = only(crate::runs::Run { marked: true, ..run(638, 0..1, minutes, Some(1)) }, replay.frames);
    }
}

/// Finishes Any% in the first of the runs shown for each game, and in the second for the GameCube.
pub(crate) fn finish_any_percent(app: &mut App) {
    let replays = app.replays.as_mut().unwrap();
    if let Some(attempt) = replays[0].attempts.get_mut(2) {
        attempt.run = run(attempt.chosen, 0..17, 1, None);
    }
    replays[1].attempts = only(run(638, (6..11).chain(0..6).chain(11..18), 2, None), replays[1].frames);
    let mut done = run(638, 0..17, 3, None);
    done.loading = Some(done.ends.iter().map(|end| (end.at.ms + 2_000, end.entered.ms.max(end.at.ms + 5_310))).collect());
    let replay = &mut app.pc_replays.as_mut().unwrap()[0];
    match replay.attempts.get_mut(2) {
        Some(attempt) => attempt.run = done,
        None => replay.attempts = only(done, replay.frames),
    }
}

/// Rooms for the first chapter of a run.
pub(crate) fn rooms(run: &crate::runs::Run) -> Vec<replays::RoomSplit> {
    let end = run.ends[0];
    let level = [0, 7, 14, 23, 33, 44, 52, 62, 72, 76, 79, 86][end.chapter];
    let middle = (end.entered.frame + end.at.frame) / 2;
    [(end.entered.frame, middle, "Room 1"), (middle, end.at.frame, "Hangar")]
        .map(|(start_frame, end_frame, name)| replays::RoomSplit {
            start_frame,
            end_frame,
            level,
            kind: replays::RoomKind::Split,
            flags: 1,
            name: format!("{} · {name}", crate::chapters::NAMES[end.chapter]),
        })
        .into()
}

/// Opens the splits of the first run for a game.
pub(crate) fn open_splits(app: &mut App, pc: bool) {
    app.find_best();
    let (path, attempts, rows) = if pc {
        let replay = &app.pc_replays.as_ref().unwrap()[0];
        (&replay.path, &replay.attempts, replay.rows())
    } else {
        let replay = &app.replays.as_ref().unwrap()[0];
        (&replay.path, &replay.attempts, replay.rows())
    };
    let furthest = crate::attempts::furthest(attempts).unwrap();
    let (key, run) = (RunKey::of(path, &rows, Some(furthest)), furthest.run.clone());
    let rooms = rooms(&run);
    let room_times = rooms.iter().map(|r| replays::frames_ms(r.duration_frames(), !pc)).collect();
    let chapter = Some(run.ends[0].chapter);
    app.start_from = Some(crate::StartFrom { key, chapter, rooms, room_times, time_text: "0:46".into() });
}

/// An SD card with Podrace for Wii on it, or without.
pub(crate) fn sd_card(wii_app: crate::sd_cards::Recorder) -> crate::sd_cards::Card {
    crate::sd_cards::Card {
        root: "/run/media/runner/3645-21BE".into(),
        name: "3645-21BE".into(),
        free: Some(22 << 30),
        problem: None,
        small: false,
        recorder: crate::sd_cards::Recorder::Missing,
        wii_app,
        used: wii_app != crate::sd_cards::Recorder::Missing,
    }
}

/// Puts in an SD card with runs on it, which may have been copied.
pub(crate) fn add_card(app: &mut App, copied: bool) {
    let runs = match std::env::var_os("PODRACE_CARD") {
        Some(card) => {
            let empty = tempfile::tempdir().unwrap();
            crate::console_replays::list(&[card.into()], empty.path(), &[])
        }
        None => console_runs(),
    };
    let list = app.replays.as_mut().unwrap();
    list.extend(runs.iter().map(|run| replays::Replay { on_card: !copied, ..run.replay() }));
    replays::sort(list);
    app.only_on_cards = if copied { Vec::new() } else { runs };
    app.cards = vec![sd_card(crate::sd_cards::Recorder::Ready)];
}

/// A whole run and one cut short, as read from an SD card.
pub(crate) fn console_runs() -> Vec<crate::console_replays::Run> {
    [(7, 60 * 60 * 74, 2, 44, true, 64, 1), (6, 60 * 95, 0, -1, false, 64, 0)]
        .into_iter()
        .map(|(number, frames, resets, level, finished, card_mbits, save_count)| {
            crate::console_replays::Run {
                path: format!("/sd/podrace/replays/2026-12/{number}.podrace").into(),
                started: 1_797_800_000 + u64::from(number) * 7_000,
                number,
                frames,
                length: None,
                resets,
                level,
                finished,
                copied: false,
                copied_before: false,
                id: format!("{number:064}"),
                card_mbits,
                save_count,
                attempts: if finished { attempts() } else { Vec::new() },
                codes: false,
                code_names: Vec::new(),
                load_test: false,
            }
        })
        .collect()
}

fn pc_replay_list() -> Vec<pc_replays::PcReplay> {
    (0..4u32)
        .map(|i| pc_replays::PcReplay {
            path: format!("/replays/{i}.podrace-pc").into(),
            meta: pc_replays::PcMeta {
                game: podrace_proto::PC_JP_1_0.into(),
                version: VERSION.into(),
                link_compat: Some(podrace_proto::LINK_COMPAT - u32::from(i == 2)),
                started: 1_790_000_000 - u64::from(i) * 90_000,
                room: if i == 1 { String::new() } else { "KDRT".into() },
                me: "Runner".into(),
                partner: if i == 2 { "A runner with a very long display name".into() } else { "Partner".into() },
                solo: i == 1,
                ..Default::default()
            },
            mods: if i == 1 { vec![crate::mods::Used { id: crate::mods::BABY_MENU.into(), name: "Baby menu".into(), version: "1.0".into(), changes_game: true, seats: vec![0], ..Default::default() }] } else { Vec::new() },
            frames: 60 * 60 * (41 + 7 * i),
            hashes: 200,
            size: 1_420_000,
            format_version: pc_replays::FORMAT_VERSION,
            truncated: i == 2,
            desynced: i == 2,
            repairs: 1,
            own: i < 2,
            ..Default::default()
        })
        .collect()
}

pub(crate) fn player(name: &str) -> PlayerInfo {
    PlayerInfo {
        name: name.into(),
        version: VERSION.into(),
        game: Some(disc::LSW1.into()),
        revision: Some(1),
        link: podrace_proto::LINK_COMPAT,
        player_ports: true,
        mods: None,
    }
}

pub(crate) fn enter_room(app: &mut App, mode: RoomMode, seat: u8, partner: bool) {
    let (tx, _) = std::sync::mpsc::channel();
    let mut them = player("Partner");
    them.mods = Some(crate::mods::game_keys(mode, app.mod_list(mode)));
    if mode == RoomMode::Pc {
        them.game = Some(podrace_proto::PC_JP_1_0.into());
    }
    app.lobby = Some(Lobby {
        mode,
        room: crate::net::Room { tx },
        code: Some("KDRT".into()),
        seat,
        id: "me".into(),
        peer: partner.then(|| Peer { seat: 1 - seat, id: "them".into(), player: them, ready: true, looks: Vec::new() }),
        ready: false,
        swapped: false,
        room_settings: RoomSettings::default(),
        fast_loads: false,
        chat: String::new(),
        offline: false,
        urls: Vec::new(),
        resume: None,
        reconnect: None,
        held_signals: Vec::new(),
        held_end: None,
        host_gone: false,
        host_saves: None,
        host_card: None,
        card_kept: None,
        host_start: Default::default(),
        _pc_lock: None,
        session: 0,
        same_session: false,
        peer_away: false,
        peer_by: None,
        restart: false,
        restart_until: None,
        run_over: None,
        run_with: None,
        starting: false,
        told_mods: None,
    });
    app.log.clear();
    app.log.push("Partner joined the room.".into());
    app.log.push_chat("Partner", "gl hf");
}

/// The room's last run ended like this, and is the `nth` replay in the list. An empty `why` is a game
/// that didn't say.
pub(crate) fn end_run(app: &mut App, mode: RoomMode, nth: usize, code: i32, why: &str) {
    let mut run = running(mode);
    if !why.is_empty() {
        (run.status, run.detail) = ("ended".into(), why.into());
    }
    run.replay = match mode {
        RoomMode::Pc => app.pc_replays.as_ref().unwrap().get(nth).map(|r| r.path.clone()),
        RoomMode::GameCube => app.replays.as_ref().unwrap().get(nth).map(|r| r.path.clone()),
    };
    app.ended = Some(crate::ending::Ending::of_room(&run, Some(code), "/logs/run.log".into()));
}

pub(crate) fn running(mode: RoomMode) -> crate::Run {
    crate::Run {
        generation: 1,
        mode,
        game: None,
        swapped: false,
        status: "playing".into(),
        detail: String::new(),
        stopping: false,
        stop_reason: None,
        playing: true,
        desync: None,
        repairs: Vec::new(),
        peer_ended: false,
        peer_failed: false,
        path: String::new(),
        replay: None,
    }
}

/// People watch the runs played here.
pub(crate) fn share(app: &mut App) {
    let watcher = |id: u32, name: &str| podrace_proto::live::Watcher { id, name: name.into(), ready: id != 2, here: id != 3 };
    app.sharing = Some(crate::live_watch::Sharing::shown(crate::live_net::Shared {
        code: "KDRTW".into(),
        open: true,
        watchers: vec![watcher(1, "Bo"), watcher(2, "A viewer with a very long name"), watcher(3, "Cy")],
        error: None,
    }));
}

/// Release notes, as read from GitHub. PODRACE_RELEASES: its own answer, saved to a file.
fn add_news(app: &mut App) {
    let json = match std::env::var_os("PODRACE_RELEASES") {
        Some(path) => serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap(),
        None => crate::news::tests::sample(),
    };
    app.news.found = Some(Ok(crate::news::releases(&json, crate::VERSION, true)));
}

/// Someone else's run is watched here.
pub(crate) fn watch(app: &mut App, phase: crate::live_net::Phase) {
    let about = podrace_proto::live::About {
        players: vec!["Ada".into(), "Bo".into()],
        game: podrace_proto::PC_JP_1_0.into(),
        link: podrace_proto::LINK_COMPAT,
        version: VERSION.into(),
        delay: 60,
        ..Default::default()
    };
    let (online, player) = (true, true);
    let state = crate::live_net::Viewed { phase, about: Some(about), online, player, ..Default::default() };
    app.watching = Some(crate::live_watch::Watching::shown(state));
}

#[test]
#[ignore]
fn render_page_previews() {
    let out = std::env::var("PODRACE_UI_SNAPSHOT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("podrace-ui-preview"));
    std::fs::create_dir_all(&out).unwrap();
    // Some pages only: PODRACE_UI_PAGE=play,mods.
    let only = std::env::var("PODRACE_UI_PAGE").ok();
    let dir = std::env::temp_dir().join(format!("podrace-ui-pages-{}", std::process::id()));
    let shots: &[(&str, fn(&mut App, RoomMode))] = &[
        ("play-shared", |a, _| {
            a.settings.emulator = std::env::current_exe().ok();
            share(a);
        }),
        ("room-shared", |a, mode| {
            enter_room(a, mode, 0, true);
            share(a);
        }),
        ("watch-ready", |a, _| watch(a, crate::live_net::Phase::Waiting)),
        ("watch-live", |a, _| watch(a, crate::live_net::Phase::Started)),
        ("play", |a, _| {
            a.settings.emulator = std::env::current_exe().ok();
            add_news(a);
        }),
        ("play-continue", |a, mode| {
            a.settings.emulator = std::env::current_exe().ok();
            let free_play = crate::start_saves::RunStart::FreePlay;
            (a.settings.gc_start, a.settings.pc_start) = (free_play, free_play);
            let run = a.dirs.data.join(if mode == RoomMode::Pc { "pc-free-play" } else { "gc-saves/run.gci" });
            std::fs::create_dir_all(run).unwrap();
        }),
        ("play-watching", |a, _| {
            a.settings.emulator = std::env::current_exe().ok();
            a.pc_playback = Some(crate::PcPlayback {
                title: "the PC run with Partner".into(),
                status: "playing".into(),
                ..Default::default()
            });
            add_news(a);
        }),
        ("first-run", |a, _| {
            a.pc_linux = Some(pc_linux::Monitor::fixed(pc_linux::SetupReport {
                ready: true,
                installs: vec!["/games/LEGO Star Wars".into()],
                ..Default::default()
            }));
        }),
        ("getting-wine", |a, _| {
            a.settings.play_pc = true;
            a.own_wine = Some(pc::own_wine::Status::Downloading("11.0-3".into()));
            a.pc_linux = Some(pc_linux::Monitor::fixed(pc_linux::SetupReport {
                ready: true,
                blocker: Some("Wine isn't installed.".into()),
                ..Default::default()
            }));
        }),
        ("first-run-linux", |a, _| {
            let (exe, data) = (std::path::Path::new("/games/podrace/podrace"), a.dirs.data.clone());
            a.shortcuts = Some(crate::shortcuts::Shortcuts::at(exe, &data, Some(data.join("Desktop"))));
        }),
        ("settings-podrace", |a, _| {
            let (exe, data) = (std::path::Path::new("/games/podrace/podrace"), a.dirs.data.clone());
            a.shortcuts = Some(crate::shortcuts::Shortcuts::at(exe, &data, Some(data.join("Desktop"))));
            a.open_settings(SettingsTab::Podrace);
        }),
        ("setup-name", |a, _| {
            (a.settings.setup_gc, a.settings.setup_pc) = (false, false);
            a.settings.name.clear();
            a.settings.emulator = std::env::current_exe().ok();
        }),
        ("setup-controls", |a, _| {
            (a.settings.setup_gc, a.settings.setup_pc) = (false, false);
            a.settings.emulator = std::env::current_exe().ok();
        }),
        ("setup-try", |a, _| {
            (a.settings.setup_gc, a.settings.setup_pc) = (false, false);
            a.settings.emulator = std::env::current_exe().ok();
            a.setup.iter_mut().for_each(|s| s.finish_controls());
        }),
        ("setup-tried", |a, _| {
            (a.settings.setup_gc, a.settings.setup_pc) = (false, false);
            a.settings.emulator = std::env::current_exe().ok();
            a.settings.pc_mods = vec![setup::ENGLISH.into()];
            a.setup.iter_mut().for_each(|s| s.finish_try());
        }),
        ("setup-change", |a, _| {
            a.settings.emulator = std::env::current_exe().ok();
            a.setup.iter_mut().for_each(|s| s.editing = true);
        }),
        ("codes-edit", |a, _| {
            a.page = Page::Mods;
            add_codes(a);
            a.code_open = Some(1);
        }),
        ("codes-paste", |a, _| {
            a.page = Page::Mods;
            add_codes(a);
            a.paste = Some("$Infinite studs [someone]\n04001234 05F5E0FF".into());
        }),
        ("codes-guest", |a, mode| {
            add_codes(a);
            enter_room(a, mode, 1, true);
            a.page = Page::Mods;
            a.lobby.as_mut().unwrap().room_settings.code_names = vec!["Only Barrel".into(), "Big feet".into()];
        }),
        ("mods-empty", |a, mode| {
            a.page = Page::Mods;
            a.mods_mut(mode).found = Some(Ok(Vec::new()));
        }),
        ("mods", |a, mode| {
            a.page = Page::Mods;
            if mode == RoomMode::GameCube {
                add_codes(a);
            }
            let mut on: Vec<_> = a.mod_list(mode).iter().map(|m| m.id.clone()).collect();
            on.push("old-mod".into());
            *a.settings.mods_mut(mode) = on;
        }),
        ("mods-options", |a, mode| {
            add_options(a, mode);
            a.page = Page::Mods;
        }),
        ("mods-options-more", |a, mode| {
            add_more_options(a, mode);
            a.page = Page::Mods;
        }),
        ("mods-options-guest", |a, mode| {
            add_options(a, mode);
            enter_room(a, mode, 1, true);
            a.page = Page::Mods;
            let mut picked = a.mod_list(mode)[1].room_mod();
            picked.options = [("size".to_string(), Value::Number(80))].into();
            a.lobby.as_mut().unwrap().room_settings.mods = vec![picked];
        }),
        ("mods-guest", |a, mode| {
            enter_room(a, mode, 1, true);
            a.page = Page::Mods;
            let picked = a.mod_list(mode)[0].room_mod();
            a.lobby.as_mut().unwrap().room_settings.mods = vec![picked];
        }),
        ("mods-adding", |a, mode| {
            add_mods(a, mode);
            a.page = Page::Mods;
            let file = a.dirs.data.join("moon-gravity.zip");
            let zip = match mode {
                RoomMode::GameCube => crate::mod_files::tests::gc_mod("moon-gravity", true),
                RoomMode::Pc => crate::mod_files::tests::code_mod("moon-gravity", true),
            };
            std::fs::write(&file, zip).unwrap();
            a.mods_mut(mode).adding = Some(crate::mod_files::open(mode, &file, &[]).unwrap());
        }),
        ("mods-added", |a, mode| {
            add_mods(a, mode);
            a.page = Page::Mods;
            a.notice = Some("Added Test card 1.0. It's off until you turn it on.".into());
        }),
        ("mods-removing", |a, mode| {
            add_mods(a, mode);
            enter_room(a, mode, 1, true);
            a.page = Page::Mods;
            a.lobby.as_mut().unwrap().room_settings.mods = vec![podrace_proto::RoomMod {
                id: "big-heads".into(),
                name: "Big heads".into(),
                version: "0.3".into(),
                hash: "ffff".into(),
                ..Default::default()
            }];
            let removing = a.mod_list(mode)[2].file.clone();
            let list = a.mods_mut(mode);
            list.removing = removing;
            list.broken = vec![crate::mod_files::Broken {
                path: "/data/mods/old-mod.zip".into(),
                why: "The .zip is damaged. Get it again.".into(),
                ships: false,
            }];
        }),
        ("replays", |a, _| {
            a.page = Page::Replays;
            add_card(a, true);
        }),
        ("replays-card", |a, _| {
            a.page = Page::Replays;
            a.settings.copy_from_cards = false;
            add_card(a, false);
            a.cards[0].wii_app = crate::sd_cards::Recorder::Old;
            a.open_folds = a.replays.iter().flatten().map(|r| r.path.clone().into()).collect();
        }),
        ("replays-wii", |a, _| {
            a.page = Page::Replays;
            a.wii_guide = true;
            a.cards = vec![sd_card(crate::sd_cards::Recorder::Missing)];
        }),
        ("replays-wii-locked", |a, _| {
            a.page = Page::Replays;
            a.wii_guide = true;
            a.cards = vec![sd_card(crate::sd_cards::Recorder::Old)];
            a.cards[0].problem = Some(crate::sd_cards::Problem::Locked);
        }),
        ("replays-wii-none", |a, _| {
            a.page = Page::Replays;
            a.wii_guide = true;
        }),
        ("replays-attempts", |a, _| {
            a.page = Page::Replays;
            add_attempts(a);
            add_pc_attempts(a);
            a.find_best();
        }),
        ("replays-practice", |a, mode| {
            a.page = Page::Replays;
            a.settings.play_pc = mode == RoomMode::Pc;
            add_practice(a);
            open_splits(a, mode == RoomMode::Pc);
        }),
        ("replays-finished", |a, mode| {
            a.page = Page::Replays;
            a.settings.play_pc = mode == RoomMode::Pc;
            add_attempts(a);
            finish_any_percent(a);
            open_splits(a, mode == RoomMode::Pc);
        }),
        ("replays-video", |a, _| {
            a.page = Page::Replays;
            a.confirm_video = Some(a.replays.as_ref().unwrap()[0].path.clone().into());
        }),
        ("replays-video-chapter", |a, _| {
            a.page = Page::Replays;
            finish_any_percent(a);
            let runs = a.replays.as_ref().unwrap();
            let split = runs.iter().find(|replay| replay.run().is_some_and(|run| run.segments().len() > 1));
            a.confirm_video = Some(split.unwrap_or(&runs[0]).path.clone().into());
            a.video_part = crate::VideoPart::Chapter(1);
        }),
        ("replays-video-times", |a, _| {
            a.page = Page::Replays;
            a.confirm_video = Some(a.replays.as_ref().unwrap()[0].path.clone().into());
            a.video_part = crate::VideoPart::Times("12:30".into(), "13:10".into());
        }),
        ("replays-video-tight", |a, mode| {
            a.page = Page::Replays;
            a.settings.play_pc = mode == RoomMode::Pc;
            let first = match mode {
                RoomMode::Pc => a.pc_replays.as_ref().unwrap()[0].path.clone(),
                RoomMode::GameCube => a.replays.as_ref().unwrap()[0].path.clone(),
            };
            a.confirm_video = Some(first.clone().into());
            let save = Box::new(|_: &mut App| ());
            a.video_tight = Some(crate::TightVideo { key: first.into(), free: 3_300_000_000, needs: 9_000_000_000, save });
        }),
        ("replays-video-saving", |a, _| {
            a.page = Page::Replays;
            let runs = a.replays.as_ref().unwrap();
            a.video = Some(crate::Filming {
                key: runs[0].path.clone().into(),
                wish: crate::video::Wish { out: "/videos/run.mp4".into(), width: 1440, height: 1080 },
                rate: 60.0,
                seconds: 3600.0,
                began: std::time::Instant::now(),
                frames: 0,
                parts: 1,
                range: None,
                plan: Some(crate::FilmPlan::Gc(game::ReplayPlan {
                    path: runs[0].path.clone(),
                    seat_names: Default::default(),
                    dual_core: false,
                    fast_loads: false,
                    mods: None,
                    attempt: None,
                    from_frame: 0,
                    hold: false,
                    live: false,
                    keep: false,
                    recorded_with: None,
                    part: None,
                })),
                recorded: None,
                chapters: Vec::new(),
                made: None,
            });
            a.video_saved = Some(crate::SavedVideo {
                key: runs[1].path.clone().into(),
                out: "/videos/any-percent.mp4".into(),
                seconds: 2980.0,
                took: 385.0,
                chapters: Some("0:00 Start".into()),
                copied: false,
            });
        }),
        ("replays-trust", |a, _| {
            a.page = Page::Replays;
            let runs = a.pc_replays.as_mut().unwrap();
            runs[0].own = false;
            a.confirm_states = Some(runs[0].path.clone().into());
        }),
        ("empty", |a, _| {
            a.page = Page::Replays;
            a.settings.save_replays = false;
            a.replays = Some(Vec::new());
            a.pc_replays = Some(Vec::new());
        }),
        ("playing", |a, _| {
            a.page = Page::Replays;
            let run = &a.pc_replays.as_ref().unwrap()[0];
            a.pc_playback = Some(crate::PcPlayback {
                path: run.path.clone(),
                title: "the PC run with Partner".into(),
                status: "playing".into(),
                ..Default::default()
            });
        }),
        ("settings", |a, _| a.page = Page::Settings),
        ("settings-offline", |a, _| {
            a.page = Page::Settings;
            a.settings_tab = SettingsTab::Podrace;
            a.update = Some(update::Status::CheckFailed("http status: 504".into()));
        }),
        ("settings-online", |a, _| {
            a.page = Page::Settings;
            a.settings_tab = SettingsTab::Online;
        }),
        ("news", |a, _| {
            a.page = Page::News;
            a.news.since = "0.0.1".into();
            add_news(a);
        }),
        ("advanced", |a, _| {
            a.page = Page::Settings;
            a.settings_tab = SettingsTab::Advanced;
            a.settings.news_read = "0.0.1".into();
            a.settings.host_port += 1;
            a.settings.turn = "relay.example.org:3478".into();
            a.settings.emulator = Some("/games/Podrace Dolphin/emulator".into());
        }),
        ("controls", |a, _| a.page = Page::Controls),
        ("controls-pads", |a, _| {
            a.page = Page::Controls;
            a.adapter = Some(adapter::Status::Windows(adapter::Windows {
                adapters: vec![adapter::WindowsAdapter {
                    driver: Some("WinUSB".into()),
                    started: true,
                    ..Default::default()
                }],
                ..Default::default()
            }));
        }),
        ("room-host", |a, mode| enter_room(a, mode, 0, true)),
        ("room-guest", |a, mode| {
            enter_room(a, mode, 1, true);
            // Only Player 1's controls set up, though a guest plays with Player 2's.
            a.settings.pc_players[0].controller = Some(1);
            let settings = &mut a.lobby.as_mut().unwrap().room_settings;
            settings.fast_loads = true;
            let (id, name) = match mode {
                RoomMode::GameCube => ("room-retry", "Room retry"),
                RoomMode::Pc => ("baby-menu", "Baby menu"),
            };
            settings.mods = vec![podrace_proto::RoomMod {
                id: id.into(),
                name: name.into(),
                version: "1.1".into(),
                hash: "ffff".into(),
                ..Default::default()
            }];
            settings.code_names = vec!["Nocuts Noships 4.1".into()];
        }),
        ("room-ready", |a, mode| {
            enter_room(a, mode, 0, true);
            let lobby = a.lobby.as_mut().unwrap();
            lobby.ready = true;
            lobby.code = Some("WWWW".into());
            lobby.peer.as_mut().unwrap().player.name = "A really long name here!".into();
            a.settings.delay = 6;
            a.settings.pc_resolution = Some((1920, 1080));
        }),
        ("room-start", |a, mode| {
            enter_room(a, mode, 0, true);
            a.lobby.as_mut().unwrap().ready = true;
        }),
        ("room-options", |a, mode| {
            enter_room(a, mode, 0, true);
            a.room_options = true;
        }),
        ("room-blocked", |a, mode| {
            enter_room(a, mode, 0, true);
            let them = &mut a.lobby.as_mut().unwrap().peer.as_mut().unwrap().player;
            (them.version, them.link) = ("0.8.4".into(), 1);
        }),
        ("room-finished", |a, mode| {
            enter_room(a, mode, 0, true);
            finish_any_percent(a);
            end_run(a, mode, 0, 0, "stopped");
        }),
        ("room-over", |a, mode| {
            enter_room(a, mode, 1, true);
            end_run(a, mode, 2, 0, "Partner stopped the run");
        }),
        ("room-crashed", |a, mode| {
            enter_room(a, mode, 0, true);
            end_run(a, mode, 0, if mode == RoomMode::Pc { pc::CRASH_CODE } else { 3 }, "");
        }),
        ("room-nolink", |a, mode| {
            enter_room(a, mode, 0, true);
            end_run(a, mode, 9, 0, "couldn't connect. Your partner's game is running, but nothing from it arrives here. A firewall or VPN on either side may be in the way.");
        }),
        ("play-crashed", |a, mode| {
            a.settings.emulator = std::env::current_exe().ok();
            end_run(a, mode, 0, if mode == RoomMode::Pc { pc::CRASH_CODE } else { 3 }, "");
        }),
        ("room-playing", |a, mode| {
            enter_room(a, mode, 0, true);
            let lobby = a.lobby.as_mut().unwrap();
            lobby.offline = true;
            a.run = Some(crate::Run {
                status: "connecting".into(),
                repairs: vec!["frame 1200".into()],
                ..running(mode)
            });
        }),
        ("room-alone", |a, mode| {
            enter_room(a, mode, 0, false);
            a.log.clear();
        }),
    ];
    let mut jobs = Vec::new();
    for &(name, setup) in shots {
        if only.as_ref().is_some_and(|only| !only.split(',').any(|page| page == name)) {
            continue;
        }
        for (game, mode) in [("gc", RoomMode::GameCube), ("pc", RoomMode::Pc)] {
            if match game {
                "pc" => name.starts_with("codes") || name.starts_with("replays-video"),
                _ => name == "playing",
            } {
                continue;
            }
            // The tall one shows what the window scrolls to.
            let tall = 1500;
            for (w, h, size) in SIZES
                .map(|(w, h)| (w, h, format!("{w}x{h}")))
                .into_iter()
                .chain([(1000, tall, "tall".to_string()), (1700, 1370, "wide".to_string())])
            {
                jobs.push((name, game, mode, setup, w, h, size));
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((name, game, mode, setup, w, h, size)) = jobs.get(i) else {
                    break;
                };
                let mut app = app(&dir.join(i.to_string()), !name.starts_with("first-run"));
                app.settings.play_pc = *mode == RoomMode::Pc;
                setup(&mut app, *mode);
                let img = rasterize_egui(*w, *h, |ui| {
                    app.draw(ui);
                });
                img.save(out.join(format!("page_{name}_{game}_{size}.png"))).unwrap();
            });
        }
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// Menus and drop-down lists, open and with a hint.
#[test]
#[ignore]
fn render_menu_previews() {
    use Point::{Click, Rest};
    let out = std::env::var("PODRACE_UI_SNAPSHOT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("podrace-ui-preview"));
    std::fs::create_dir_all(&out).unwrap();
    let dir = std::env::temp_dir().join(format!("podrace-ui-menus-{}", std::process::id()));
    let (gc, pc) = (RoomMode::GameCube, RoomMode::Pc);
    let shots: &[(&str, RoomMode, fn(&mut App), &[Point])] = &[
        ("run", gc, |a| a.page = Page::Replays, &[Click("…"), Rest("Export…")]),
        ("run_attempt", pc, |a| {
            a.page = Page::Replays;
            add_pc_attempts(a);
        }, &[Click("…"), Rest("Watch the whole recording")]),
        ("run_card", gc, |a| {
            a.page = Page::Replays;
            a.settings.copy_from_cards = false;
            add_card(a, false);
        }, &[Click("…"), Rest("Copy to this computer")]),
        ("replays", gc, |a| a.page = Page::Replays, &[Click("More"), Rest("Copy runs from a Wii")]),
        ("replays_none", pc, |a| {
            a.page = Page::Replays;
            a.pc_replays = Some(Vec::new());
        }, &[Click("More"), Rest("Combine…")]),
        ("play", pc, |_| {}, &[Click("More…"), Rest("Host on this computer")]),
        ("play_solo", gc, |a| a.host_here = true, &[Click("More…"), Rest("Dual core")]),
        ("play_start", pc, |_| {}, &[Click("My saves")]),
        ("play_delay", gc, |_| {}, &[Click("No delay"), Rest("1 minute behind")]),
        ("mods", gc, |a| a.page = Page::Mods, &[Click("Add"), Rest("Full mod from a file…")]),
        ("controls", gc, |a| a.page = Page::Controls, &[Click("South"), Rest("None")]),
    ];
    for (name, mode, setup, points) in shots {
        let mut app = app(&dir.join(name), true);
        app.settings.play_pc = *mode == RoomMode::Pc;
        app.settings.emulator = std::env::current_exe().ok();
        setup(&mut app);
        let img = rasterize_pointed(1000, 680, points, |ui| app.draw(ui));
        img.save(out.join(format!("menu_{name}.png"))).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sidebar in a room, with a badge, an update button and the game switch off.
#[test]
#[ignore]
fn render_sidebar_previews() {
    let out = std::env::var("PODRACE_UI_SNAPSHOT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("podrace-ui-preview"));
    std::fs::create_dir_all(&out).unwrap();
    let dir = std::env::temp_dir().join(format!("podrace-ui-sidebar-{}", std::process::id()));

    let [w, h] = ALREADY_OPEN_SIZE.map(|side| side as u32);
    let img = rasterize_egui(w, h, |ui| _ = already_open(ui));
    img.save(out.join("already_open.png")).unwrap();
    for (w, h) in SIZES {
        let mut r = app(&dir.join(format!("room-{w}")), true);
        r.codes.add(vec![
            Code {
                name: "Nocuts Noships".into(),
                lines: "04123456 00000063".into(),
                enabled: true,
                ..Code::default()
            },
            Code {
                name: "Baby Menu".into(),
                lines: "04123458 00000063".into(),
                enabled: true,
                ..Code::default()
            },
        ]);
        r.update = Some(update::Status::Ready(update::Ready {
            version: "0.8.1".into(),
            staged: std::path::PathBuf::from("/tmp/stage"),
            in_place: true,
            silent: false,
        }));
        enter_room(&mut r, RoomMode::GameCube, 0, true);
        let img = rasterize_egui(w, h, |ui| r.draw(ui));
        img.save(out.join(format!("page_sidebar_room_{w}x{h}.png"))).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}
