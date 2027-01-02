//! Tests of the window's runs, rooms and replays.

/// Saves a real run as a video the way the Replays page does, with the real game. It needs that game, so
/// it is for a person or an agent to run: the recordings in PODRACE_TEST_VIDEO, the file to write in
/// PODRACE_TEST_VIDEO_OUT, and the disc in PODRACE_TEST_DISC or the PC game's folder in
/// PODRACE_TEST_PC_GAME. PODRACE_TEST_VIDEO_HEIGHT is how sharp, if not 1080, and PODRACE_TEST_VIDEO_4_3 makes a PC
/// video 4:3, as for a player whose game is. PODRACE_TEST_VIDEO_DATA is a
/// folder to keep the game's prefix in for the next time.
/// To see what a player reads on a drive that runs full, write it to one that is too small. This needs no root:
/// `unshare --user --map-current-user --mount --keep-caps sh -c 'mount -t tmpfs -o size=12M tmpfs DIR && ...'`
#[test]
#[ignore]
fn saves_a_real_run_as_a_video() {
    let Some(recordings) = std::env::var_os("PODRACE_TEST_VIDEO") else { return };
    let paths: Vec<std::path::PathBuf> = std::env::split_paths(&recordings).collect();
    let out = std::path::PathBuf::from(std::env::var_os("PODRACE_TEST_VIDEO_OUT").expect("where to save it"));
    let dir = tempfile::tempdir().unwrap();
    let data = std::env::var_os("PODRACE_TEST_VIDEO_DATA").map_or_else(|| dir.path().to_owned(), Into::into);
    let mut app = crate::ui::previews::app(&data, true);
    if let Some(height) = std::env::var("PODRACE_TEST_VIDEO_HEIGHT").ok().and_then(|h| h.parse().ok()) {
        app.settings.video_height = height;
    }
    if std::env::var_os("PODRACE_TEST_VIDEO_4_3").is_some() {
        app.settings.pc_resolution = Some((640, 480));
    }
    // "first-last": only those frames of the run.
    let range = std::env::var("PODRACE_TEST_VIDEO_RANGE").ok().and_then(|range| {
        let (first, last) = range.split_once('-')?;
        Some((first.parse().ok()?, last.parse().ok()?))
    });
    // A combined run, or several recordings to make one of: GameCube ones always, PC ones when asked,
    // as those are a run by themselves too.
    use super::combined_runs::Platform;
    let is = |path: &std::path::Path, ending: &str| path.extension().is_some_and(|has| has == ending);
    let platform = if is(&paths[0], super::replays::EXTENSION) { Platform::Gc } else { Platform::Pc };
    let combine = platform == Platform::Gc || std::env::var_os("PODRACE_TEST_VIDEO_COMBINE").is_some();
    let combined = match paths.as_slice() {
        [run] if is(run, super::combined_runs::EXTENSION) => Some(super::combined_runs::load(run).expect("a combined run")),
        [_, _, ..] if combine => Some(super::combined_runs::create(dir.path(), platform, &paths, Some("test")).unwrap()),
        _ => None,
    };
    let pc = match &combined {
        Some(run) => run.manifest.platform == super::combined_runs::Platform::Pc,
        None => paths[0].extension().is_some_and(|ending| ending == super::pc_replays::EXTENSION),
    };
    // The attempt with this number alone, as its row on the Replays page saves it.
    let wanted: u32 = std::env::var("PODRACE_TEST_VIDEO_ATTEMPT").map_or(0, |n| n.parse().expect("an attempt's number"));
    let key = super::attempts::RunKey { path: paths[0].clone(), attempt: wanted };
    let attempts = match pc {
        true => super::pc_replays::load(&key.path).map(|run| run.attempts),
        false => super::replays::load(&key.path).map(|replay| replay.attempts),
    };
    let attempt = attempts.unwrap_or_default().into_iter().find(|a| a.number == wanted);
    assert_eq!(attempt.is_some(), wanted > 0, "it has no attempt {wanted}");
    if pc {
        app.settings.pc_game = std::env::var_os("PODRACE_TEST_PC_GAME").map(Into::into);
        app.pc_check = None;
        let source = match combined {
            Some(run) => super::pc_watch::Source::Archive(run.path),
            None => super::pc_watch::Source::Files(paths),
        };
        let range = range.or(attempt.map(|a| (a.start + 1, a.end)));
        app.save_pc_video(key, source, super::pc_replays::Clip::Frames(range), out);
    } else {
        app.settings.disc = std::env::var_os("PODRACE_TEST_DISC").map(Into::into);
        match combined {
            Some(run) => app.save_gc_run_video(run.path, out),
            None => app.save_video(key, attempt, range, out),
        }
    }
    assert_eq!(app.error, None);
    let ctx = super::egui::Context::default();
    let began = std::time::Instant::now();
    let mut told = began;
    while app.video.is_some() {
        while let Ok(event) = app.events_rx.try_recv() {
            app.handle(event);
        }
        app.follow_video(&ctx);
        if told.elapsed().as_secs() >= 5 {
            told = std::time::Instant::now();
            let stage = app.video.as_ref().and_then(|video| app.video_progress(&video.key));
            println!("{:.0} s: {stage:?}", began.elapsed().as_secs_f64());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(began.elapsed().as_secs() < 3600, "it never finished");
    }
    println!("{}", app.log.join("\n"));
    assert_eq!(app.error, None);
    let saved = app.video_saved.expect("no video was saved");
    println!("saved {} in {:.1} s: {:.1} s of video", saved.out.display(), saved.took, saved.seconds);
    println!("{}", saved.chapters.as_deref().unwrap_or("It has too few chapters for YouTube."));
    assert!(saved.out.is_file());
}

use std::time::{Duration, Instant};

#[test]
fn a_replay_watched_to_the_end_ends_there_whatever_came_after() {
    let watch = |reports: &[(&str, &str)]| {
        let mut watched = super::Watched::default();
        for (status, detail) in reports {
            watched.note(status.to_string(), detail.to_string());
        }
        watched
    };
    let jumped = "end of the replay (seeked, not verified)";
    let whole = "end of the replay";
    for (reports, reason, verified) in [
        (&[("playing", "")][..], "closed", false),
        (&[("finished", jumped)], jumped, false),
        (&[("finished", jumped), ("paused", "")], jumped, false),
        (&[("finished", whole), ("seeking", "0/1/2"), ("finished", jumped)], whole, true),
        (&[("ended", whole)], whole, true),
        // One attempt, from the first frame on.
        (&[("finished", "end of the clip")], whole, true),
        (&[("finished", "end of the clip (seeked, not verified)")], "end of the clip (seeked, not verified)", false),
        (&[("failed", "it no longer matches"), ("paused", "")], "it no longer matches", false),
    ] {
        let watched = watch(reports);
        assert_eq!(watched.reason(Some(0)), reason);
        assert_eq!(watched.verified, verified);
    }
    assert_eq!(watch(&[("finished", whole)]).reason(None), "the emulator crashed");
}

#[test]
fn pc_failures_distinguish_kills_from_startup_and_crashes() {
    use super::{pc, pc_failure};
    let log = std::path::Path::new("/data/pc-game.log");
    for (code, reason) in [
        (Some(pc::START_FAILED), "couldn't start"),
        (Some(pc::CRASH_CODE), "crashed"),
        (Some(1), "stopped unexpectedly"),
        (None, "stopped unexpectedly"),
    ] {
        let message = pc_failure(code, log);
        assert!(message.contains(reason) && message.ends_with("/data/pc-game.log"));
    }
}

#[test]
fn only_an_exact_whole_clean_playback_reads_as_verified() {
    use super::PlaybackResult::*;
    let play = |status: &str, detail: &str, corrections: &[&str], code, states| {
        let playback = super::PcPlayback {
            title: "a run".into(),
            status: status.into(),
            detail: detail.into(),
            corrections: corrections.iter().map(|c| c.to_string()).collect(),
            trusted: states,
            ..Default::default()
        };
        super::playback_result(&playback, code)
    };
    let result = |status: &str, detail: &str, corrections: &[&str], code| {
        play(status, detail, corrections, code, true)
    };
    assert_eq!(result("ended", "Verified", &[], Some(0)), Verified);
    assert!(matches!(result("ended", "Played (seeked, not verified)", &[], Some(6)), Unclear(_)));
    assert_eq!(
        play("ended", "Could not play: This replay needs a newer Podrace", &[], Some(2), false),
        Failed("This replay needs a newer Podrace.".into())
    );
    assert_eq!(
        result("ended", "Verified; the recording stops early", &[], Some(0)),
        Unclear("It played exactly as recorded. Also: the recording stops early.".into())
    );
    let damage = "the file is damaged, so nothing after 0:27 could be checked";
    assert_eq!(
        result("ended", &format!("Verified; {damage}"), &[], Some(0)),
        Unclear(format!("It played exactly as recorded. Also: {damage}."))
    );
    let corrected = result(
        "ended",
        "Played with 1 correction",
        &["Put right at frame 3600"],
        Some(6),
    );
    assert_eq!(
        corrected,
        Unclear(
            "Played with 1 correction, at 1:00. The game was put back to the recording there, \
             so this isn't verified."
                .into()
        )
    );
    let failed = result("ended", "Failed: different from frame 60 on (hash)", &[], Some(5));
    assert!(matches!(failed, Failed(why) if why.contains("different from frame 60")
        && !why.contains("Watch with corrections")));
    let untrusted = play("ended", "Failed: different from frame 60 on (hash)", &[], Some(5), false);
    assert!(matches!(untrusted, Failed(why) if why.contains("Watch with corrections")));
    assert_eq!(
        result("ended", "Played, but the file has nothing to check it with", &[], Some(6)),
        Unclear("Played, but the file has nothing to check it with.".into())
    );
    assert_eq!(result("playing", "60/6000", &[], Some(0)), Closed);
    assert!(matches!(result("playing", "60/6000", &[], None), Failed(_)));
}

#[test]
fn the_last_shader_ends_the_wait() {
    assert!(super::shaders_done("preparing", "599/599"));
    assert!(!super::shaders_done("preparing", "437/599"));
    assert!(!super::shaders_done("connecting", ""));
}

#[test]
fn link_events_carry_their_run_generation() {
    use super::{game::Kind, link_generation, Event};
    assert_eq!(link_generation(&Event::GameExited(Kind::Link(4), Some(0))), Some(4));
    assert_eq!(
        link_generation(&Event::GameStatus(Kind::Link(5), "ended".into(), String::new())),
        Some(5)
    );
    assert_eq!(link_generation(&Event::GameSignal(6, serde_json::Value::Null)), Some(6));
    assert_eq!(link_generation(&Event::GameExited(Kind::Solo, Some(0))), None);
    assert_eq!(link_generation(&Event::GameExited(Kind::Replay, None)), None);
}

#[test]
fn closing_only_saves_what_changed_here() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    (app.saved, app.codes_saved) = (app.settings.clone(), app.codes.clone());
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (settings, codes) = (config.join("settings.json"), config.join("codes.json"));
    // Another Podrace window saved these after this one had read its own.
    let theirs = (r#"{"name":"The other window"}"#, r#"{"list":[],"offered":["theirs"]}"#);
    std::fs::write(&settings, theirs.0).unwrap();
    std::fs::write(&codes, theirs.1).unwrap();
    eframe::App::on_exit(&mut app, None);
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), theirs.0);
    assert_eq!(std::fs::read_to_string(&codes).unwrap(), theirs.1);
    // What was changed here and not saved yet still is.
    app.settings.name = "Changed here".into();
    app.codes.offered.push("mine".into());
    eframe::App::on_exit(&mut app, None);
    assert!(std::fs::read_to_string(&settings).unwrap().contains("Changed here"));
    assert!(std::fs::read_to_string(&codes).unwrap().contains("mine"));

    // Nor does starting a game or opening a room from a window where nothing changed.
    std::fs::write(&settings, theirs.0).unwrap();
    app.save_settings();
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), theirs.0);
    // A save that couldn't be written is tried again the next time, also with nothing new to save.
    std::fs::remove_file(&settings).unwrap();
    std::fs::create_dir(&settings).unwrap();
    app.settings.name = "Kept for later".into();
    app.save_settings();
    assert!(app.unsaved[0]);
    std::fs::remove_dir(&settings).unwrap();
    eframe::App::on_exit(&mut app, None);
    assert!(!app.unsaved[0] && std::fs::read_to_string(&settings).unwrap().contains("Kept for later"));
}

#[test]
fn deleting_a_pc_run_removes_every_file_it_can() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    let part = |name: &str| dir.path().join(name);
    let (stuck, second, third) = (part("1.podrace-pc"), part("2.podrace-pc"), part("3.podrace-pc"));
    // A folder can't be removed as a file, which stands in for one that is open elsewhere.
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(&second, b"x").unwrap();
    std::fs::write(&third, b"x").unwrap();
    assert!(app.delete_pc_run(&[stuck.clone(), second.clone(), third.clone()]).is_err());
    assert!(stuck.exists() && !second.exists() && !third.exists());
    // One that is already gone isn't a failure.
    std::fs::write(&third, b"x").unwrap();
    assert!(app.delete_pc_run(&[second, third.clone()]).is_ok());
    assert!(!third.exists());
}

#[test]
fn a_room_only_keeps_so_many_signals_for_a_game_that_is_not_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    super::ui::previews::enter_room(&mut app, super::RoomMode::Pc, 1, true);
    for n in 0..super::MAX_PENDING_SIGNALS + 50 {
        app.on_server(podrace_proto::ServerMsg::Signal { data: serde_json::json!({ "n": n }) });
    }
    assert_eq!(app.pending_signals.len(), super::MAX_PENDING_SIGNALS);
    assert_eq!(app.pending_signals[0]["n"], 0);
    // The same offer again and again takes one place, so a new address still fits after many rounds.
    app.pending_signals.truncate(1);
    for _ in 0..super::MAX_PENDING_SIGNALS {
        app.on_server(podrace_proto::ServerMsg::Signal { data: serde_json::json!({ "n": 0 }) });
    }
    app.on_server(podrace_proto::ServerMsg::Signal { data: serde_json::json!({ "n": "new" }) });
    assert_eq!(app.pending_signals.len(), 2);
}

#[test]
fn a_room_that_is_not_playing_does_not_start_from_a_reset() {
    use podrace_proto::ServerMsg;

    use super::ui::previews;

    let dir = tempfile::tempdir().unwrap();
    let reset = || ServerMsg::PeerEnded { reason: "reset".into() };
    // Whoever has the other seat says a run was reset when there was none: nothing readies up or starts.
    for seat in [0, 1] {
        let mut app = previews::app(dir.path(), true);
        previews::enter_room(&mut app, super::RoomMode::Pc, seat, true);
        app.on_server(reset());
        let lobby = app.lobby.as_ref().unwrap();
        assert!(!lobby.restart && !lobby.same_session && !lobby.ready && !lobby.starting, "seat {seat}");
        assert!(lobby.host_saves.is_none() && app.run.is_none(), "seat {seat}");
    }
    // Nor for a run that closed a while ago, or one played with somebody who has left since.
    let mut app = previews::app(dir.path(), true);
    previews::enter_room(&mut app, super::RoomMode::Pc, 1, true);
    let long_ago = Instant::now().checked_sub(super::RESET_WINDOW + Duration::from_secs(1));
    let lobby = app.lobby.as_mut().unwrap();
    (lobby.run_over, lobby.run_with) = (Some(long_ago.unwrap()), Some("them".into()));
    app.on_server(reset());
    assert!(!app.lobby.as_ref().unwrap().restart && !app.lobby.as_ref().unwrap().ready);
    let lobby = app.lobby.as_mut().unwrap();
    (lobby.run_over, lobby.run_with) = (Some(Instant::now()), Some("them".into()));
    app.on_server(ServerMsg::Peer { seat: 0, id: "someone else".into(), player: previews::player("Stranger") });
    app.on_server(reset());
    assert!(!app.lobby.as_ref().unwrap().restart && !app.lobby.as_ref().unwrap().ready);
    // The reset of a run whose game has just closed here still readies up for the next one.
    let lobby = app.lobby.as_mut().unwrap();
    (lobby.run_over, lobby.run_with) = (Some(Instant::now()), Some("someone else".into()));
    app.on_server(reset());
    let lobby = app.lobby.as_ref().unwrap();
    assert!(lobby.restart && lobby.same_session && lobby.ready);
}

#[test]
fn someone_who_takes_the_seat_while_the_game_closes_does_not_restart_the_run() {
    use podrace_proto::ServerMsg;

    use super::ui::previews;

    let dir = tempfile::tempdir().unwrap();
    let reset = || ServerMsg::PeerEnded { reason: "reset".into() };
    let start = || ServerMsg::Start { delay: 0, run: "run".into(), swapped: false, fast_loads: false };
    let stranger = || ServerMsg::Peer { seat: 1, id: "someone else".into(), player: previews::player("Stranger") };
    let untouched = |app: &super::App, when: &str| {
        let lobby = app.lobby.as_ref().unwrap();
        assert!(!lobby.restart && !lobby.same_session && !lobby.ready && !lobby.starting, "{when}");
    };
    // `reset_first`: the partner reset the run before leaving, so the host was about to go on with them.
    for reset_first in [false, true] {
        let mut app = previews::app(dir.path(), true);
        previews::enter_room(&mut app, super::RoomMode::Pc, 0, true);
        // No game starts without an install, and the room still knows who the run is with.
        app.settings.pc_game = None;
        app.on_server(start());
        assert_eq!(app.lobby.as_ref().unwrap().run_with.as_deref(), Some("them"));
        app.run = Some(previews::running(super::RoomMode::Pc));
        if reset_first {
            app.on_server(reset());
            assert!(app.lobby.as_ref().unwrap().restart);
        }
        // The partner leaves while the host's game is still open, and someone else takes the seat.
        app.on_server(ServerMsg::PeerLeft);
        untouched(&app, "after the partner left");
        app.on_server(stranger());
        app.on_server(reset());
        untouched(&app, "a reset while the game closes");
        // The game has closed. Neither their reset nor the host's own goes on with them.
        app.run = None;
        app.lobby.as_mut().unwrap().run_over = Some(Instant::now());
        app.on_server(reset());
        untouched(&app, "a reset after the game closed");
        (app.lobby.as_mut().unwrap().restart, app.lobby.as_mut().unwrap().same_session) = (true, true);
        app.ready_to_restart();
        untouched(&app, "the host's own reset");
        app.on_server(ServerMsg::PeerReady { ready: true });
        assert!(app.run.is_none() && !app.lobby.as_ref().unwrap().starting);
    }
}

/// In a PC room with a run on, and what is sent to the room server.
fn playing(dir: &std::path::Path, seat: u8) -> (super::App, std::sync::mpsc::Receiver<super::ClientMsg>) {
    use super::ui::previews;
    let mut app = previews::app(dir, true);
    previews::enter_room(&mut app, super::RoomMode::Pc, seat, true);
    let (tx, sent) = std::sync::mpsc::channel();
    let lobby = app.lobby.as_mut().unwrap();
    lobby.room = super::net::Room { tx };
    lobby.resume = Some("token".into());
    lobby.run_with = Some("them".into());
    lobby.peer.as_mut().unwrap().ready = false;
    app.tell_mods();
    app.run = Some(previews::running(super::RoomMode::Pc));
    sent.try_iter().for_each(drop);
    (app, sent)
}

fn ready(ready: bool) -> super::ClientMsg {
    super::ClientMsg::Ready { ready, swapped: false }
}

fn ended(reason: &str) -> super::ClientMsg {
    super::ClientMsg::Ended { reason: reason.into() }
}

/// What the server says to someone who takes their seat back.
fn back() -> podrace_proto::ServerMsg {
    podrace_proto::ServerMsg::Joined {
        room: "KDRT".into(),
        seat: 0,
        id: "me".into(),
        player_ports: true,
        room_settings: true,
        fast_loads_supported: true,
        mod_options: true,
        resume: Some("token".into()),
    }
}

#[test]
fn a_restart_does_not_wait_for_the_partner_forever() {
    use podrace_proto::ServerMsg;

    let dir = tempfile::tempdir().unwrap();
    let ctx = eframe::egui::Context::default();
    for how in ["time", "cancelled here", "cancelled there"] {
        let (mut app, sent) = playing(dir.path(), 0);
        app.link_status("ended".into(), "reset".into());
        app.link_exited(Some(3));
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), [ended("reset"), ready(true)]);
        app.time_partner(&ctx);
        assert!(app.lobby.as_ref().unwrap().restart, "{how}");
        match how {
            "time" => {
                app.lobby.as_mut().unwrap().restart_until = Some(Instant::now());
                app.time_partner(&ctx);
                assert!(app.notice.take().unwrap().contains("didn't get ready in time"));
            }
            "cancelled here" => app.cancel_restart("No.".into()),
            _ => app.on_server(ServerMsg::PeerReady { ready: false }),
        }
        let lobby = app.lobby.as_ref().unwrap();
        assert!(!lobby.restart && !lobby.same_session && !lobby.ready && lobby.restart_until.is_none(), "{how}");
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), [ready(false)], "{how}");
        // Too late: they can be ready, and it's up to the players again.
        app.on_server(ServerMsg::PeerReady { ready: true });
        assert!(sent.try_iter().next().is_none() && !app.lobby.as_ref().unwrap().starting, "{how}");
    }
}

#[test]
fn a_reset_as_the_partners_game_crashes_still_restarts_the_run() {
    use podrace_proto::ServerMsg;

    let dir = tempfile::tempdir().unwrap();
    for (theirs, restarts) in [
        ("the game crashed", true),
        ("the game stopped (code 3)", true),
        ("the other player stopped answering", true),
        // They wanted it to end.
        ("stopped", false),
        ("Game closed", false),
    ] {
        let (mut app, sent) = playing(dir.path(), 1);
        app.on_server(ServerMsg::PeerEnded { reason: theirs.into() });
        app.link_status("ended".into(), "reset".into());
        app.link_exited(Some(3));
        let expected = if restarts { vec![ended("reset"), ready(true)] } else { Vec::new() };
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), expected, "{theirs}");
        assert_eq!(app.lobby.as_ref().unwrap().restart, restarts, "{theirs}");
    }
}

#[test]
fn a_reset_without_the_room_server_waits_for_it() {
    use podrace_proto::ServerMsg;

    let dir = tempfile::tempdir().unwrap();
    // Reset here while offline: the partner hears of it once we're back.
    let (mut app, sent) = playing(dir.path(), 1);
    app.room_lost(Some("Lost it".into()));
    app.link_status("ended".into(), "reset".into());
    app.link_exited(Some(3));
    // The next try fails as well, and the room is still there.
    app.room_lost(Some("Lost it".into()));
    assert!(sent.try_iter().next().is_none());
    assert!(app.lobby.as_ref().unwrap().offline);
    app.on_server(back());
    assert_eq!(sent.try_iter().collect::<Vec<_>>(), [ended("reset"), ready(true)]);

    // Reset there while we were offline, before and after our own game noticed.
    for closed in [false, true] {
        let (mut app, sent) = playing(dir.path(), 1);
        app.room_lost(None);
        let over = |app: &mut super::App| {
            app.link_status("ended".into(), "the other player stopped answering".into());
            app.link_exited(Some(3));
        };
        if closed {
            over(&mut app);
        }
        app.on_server(back());
        app.on_server(ServerMsg::PeerEnded { reason: "reset".into() });
        app.on_server(ServerMsg::PeerReady { ready: true });
        if !closed {
            over(&mut app);
        }
        assert_eq!(sent.try_iter().last(), Some(ready(true)), "{closed}");
        assert!(app.lobby.as_ref().unwrap().restart, "{closed}");
    }

    // The connection was already dead when we reset, and nobody had noticed.
    let (mut app, sent) = playing(dir.path(), 0);
    app.link_status("ended".into(), "reset".into());
    app.link_exited(Some(3));
    app.room_lost(Some("The room server stopped answering.".into()));
    sent.try_iter().for_each(drop);
    app.on_server(back());
    assert_eq!(sent.try_iter().collect::<Vec<_>>(), [ended("reset"), ready(true)]);

    // The seat is no longer held: that is the end of the room.
    let (mut app, _sent) = playing(dir.path(), 1);
    app.room_lost(None);
    app.link_status("ended".into(), "reset".into());
    app.link_exited(Some(3));
    app.room_lost(Some("The room server no longer holds your seat.".into()));
    assert!(app.lobby.is_none() && app.error.is_some());
}

#[test]
fn a_cancelled_restart_stays_cancelled_for_a_partner_who_is_away() {
    use podrace_proto::ServerMsg;

    let dir = tempfile::tempdir().unwrap();
    let (mut app, sent) = playing(dir.path(), 0);
    app.on_server(ServerMsg::PeerAway);
    app.link_status("ended".into(), "reset".into());
    app.link_exited(Some(3));
    sent.try_iter().for_each(drop);
    app.cancel_restart("No.".into());
    assert_eq!(sent.try_iter().collect::<Vec<_>>(), [ready(false), ended("stopped")]);
    // They reset as well while they were away.
    app.on_server(ServerMsg::PeerBack);
    app.on_server(ServerMsg::PeerEnded { reason: "reset".into() });
    app.on_server(ServerMsg::PeerReady { ready: true });
    let lobby = app.lobby.as_ref().unwrap();
    assert!(!lobby.restart && !lobby.ready && !lobby.starting);
    assert!(sent.try_iter().next().is_none());
}

#[test]
fn back_in_the_room_a_partner_who_has_gone_is_gone() {
    use podrace_proto::ServerMsg;

    let dir = tempfile::tempdir().unwrap();
    let ctx = eframe::egui::Context::default();
    // Servers up to 1.0.1 only say who is there.
    for here in [true, false] {
        let (mut app, _sent) = playing(dir.path(), 0);
        app.room_lost(None);
        app.link_status("ended".into(), "stopped".into());
        app.link_exited(Some(3));
        app.on_server(back());
        if here {
            let player = super::ui::previews::player("Partner");
            app.on_server(ServerMsg::Peer { seat: 1, id: "them".into(), player });
        }
        app.time_partner(&ctx);
        assert!(app.lobby.as_ref().unwrap().peer.is_some());
        if let Some(by) = &mut app.lobby.as_mut().unwrap().peer_by {
            *by = Instant::now();
        }
        app.time_partner(&ctx);
        assert_eq!(app.lobby.as_ref().unwrap().peer.is_some(), here);
    }
}

#[test]
fn mods_picked_without_the_room_server_reach_the_room() {
    use super::{ClientMsg, RoomMode::Pc};

    let dir = tempfile::tempdir().unwrap();
    let (mut app, sent) = playing(dir.path(), 0);
    app.lobby.as_mut().unwrap().room_settings = app.local_room_settings(Pc);
    app.room_lost(None);
    app.link_status("ended".into(), "reset".into());
    app.link_exited(Some(3));
    let shared = app.mod_list(Pc).iter().find(|m| m.shared(Pc)).expect("a mod for both players").id.clone();
    app.settings.pc_mods.push(shared.clone());
    app.sync_host_room_settings();
    assert!(sent.try_iter().next().is_none());
    app.on_server(back());
    let sent: Vec<_> = sent.try_iter().collect();
    assert_eq!(sent[0], ended("reset"));
    assert!(matches!(&sent[1], ClientMsg::SetRoomSettings { settings } if settings.mods[0].id == shared));
    // It isn't the same run any more, so it doesn't start by itself.
    assert!(!app.lobby.as_ref().unwrap().restart && !sent.contains(&ready(true)));
}

// The fake emulator is a shell script.
#[cfg(unix)]
#[test]
fn a_new_run_does_not_get_the_last_runs_signals() {
    use std::os::unix::fs::PermissionsExt;

    use podrace_proto::ServerMsg;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    let (emulator, heard) = (dir.path().join("emu.sh"), dir.path().join("heard"));
    std::fs::write(&emulator, format!("#!/bin/sh\nexec cat > '{}'\n", heard.display())).unwrap();
    std::fs::set_permissions(&emulator, std::fs::Permissions::from_mode(0o755)).unwrap();
    app.settings.emulator = Some(emulator);
    super::ui::previews::enter_room(&mut app, super::RoomMode::GameCube, 1, true);

    app.on_server(ServerMsg::Signal { data: json!({"k": "old offer"}) });
    assert_eq!(app.pending_signals.len(), 1);
    app.lobby.as_mut().unwrap().host_card = Some(Default::default());
    app.on_server(ServerMsg::Start { delay: 0, run: "run".into(), swapped: false, fast_loads: false });
    assert!(app.run.is_some(), "{:?}", app.error);
    app.on_server(ServerMsg::Signal { data: json!({"k": "new offer"}) });

    let until = Instant::now() + Duration::from_secs(5);
    let mut text = String::new();
    while !text.contains("new offer") && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
        text = std::fs::read_to_string(&heard).unwrap_or_default();
    }
    app.run.as_ref().unwrap().game.as_ref().unwrap().stop("stopped");
    assert!(text.contains("new offer") && !text.contains("old offer"), "{text}");
}

#[test]
fn reconnecting_backs_off_until_the_seat_is_given_up() {
    let waits = |r: &super::Reconnect| r.at.saturating_duration_since(Instant::now());
    let first = super::Reconnect::first();
    assert!(waits(&first) <= Duration::from_secs(1));
    let second = first.next().unwrap();
    assert!(waits(&second) > Duration::from_secs(1));
    let third = second.next().unwrap();
    assert!(waits(&third) > Duration::from_secs(3));
    let fourth = third.next().unwrap();
    assert!(waits(&fourth) > Duration::from_secs(4));
    assert_eq!(fourth.until, first.until);
    let late = super::Reconnect {
        attempt: 9,
        at: Instant::now(),
        until: Instant::now() + Duration::from_secs(3),
    };
    assert!(late.next().is_none());
}

#[test]
fn lobby_compatibility_refuses_gamecube_vs_pc_and_ignores_gc_settings_on_pc() {
    use podrace_proto::{PlayerInfo, LINK_COMPAT, PC_JP_1_0};

    let gc = |name: &str, rev: Option<u8>| PlayerInfo {
        name: name.into(),
        version: "0.7.0".into(),
        game: Some(crate::disc::LSW1.into()),
        revision: rev,
        link: LINK_COMPAT,
        player_ports: true,
        mods: None,
    };
    let pc = |name: &str| PlayerInfo {
        name: name.into(),
        version: "0.7.0".into(),
        game: Some(PC_JP_1_0.into()),
        revision: None,
        link: LINK_COMPAT,
        player_ports: false,
        mods: None,
    };
    let no_disc = PlayerInfo {
        name: "No disc".into(),
        version: "0.7.0".into(),
        game: None,
        revision: None,
        link: LINK_COMPAT,
        player_ports: false,
        mods: None,
    };

    assert!(super::compatible_players(&pc("Host"), &pc("Guest")).is_ok());
    assert!(super::compatible_players(&gc("Host", Some(0)), &gc("Guest", Some(0))).is_ok());

    let gc_sees_pc =
        super::compatible_players(&gc("Host", Some(0)), &pc("Guest")).unwrap_err();
    assert!(gc_sees_pc.contains("PC version"), "got: {gc_sees_pc}");

    let pc_sees_gc =
        super::compatible_players(&pc("Host"), &gc("Guest", Some(0)))
            .unwrap_err();
    assert!(pc_sees_gc.contains("GameCube version"), "got: {pc_sees_gc}");

    let pc_sees_no_disc = super::compatible_players(&pc("Host"), &no_disc).unwrap_err();
    assert!(pc_sees_no_disc.contains("GameCube version"), "got: {pc_sees_no_disc}");

    let mut old_pc = pc("OldPC");
    old_pc.link = LINK_COMPAT - 1;
    assert!(super::compatible_players(&pc("Host"), &old_pc).is_err());
}

pub(crate) fn pc_run() -> super::Run {
    super::Run {
        generation: 1,
        mode: super::RoomMode::Pc,
        game: None,
        swapped: false,
        status: "starting".into(),
        detail: String::new(),
        stopping: false,
        stop_reason: None,
        playing: false,
        desync: None,
        repairs: Vec::new(),
        peer_ended: false,
        peer_failed: false,
        path: String::new(),
        replay: None,
    }
}

#[test]
fn each_player_reads_their_own_reason_for_no_link() {
    let mut run = pc_run();
    run.on_status("connecting".into(), "Starting PC link".into());
    assert_eq!(run.never_linked(), None);
    run.on_status("connecting".into(), "No link yet. Your network blocks it".into());
    let why = run.never_linked().unwrap();
    assert_eq!(why, "couldn't connect. Your network blocks it");
    assert_eq!(super::reason_for_partner(&why), "couldn't connect");
    assert_eq!(super::reason_for_partner("stopped"), "stopped");
    let why = format!("{}The mod moon is damaged", super::game::MODS_FAILED);
    assert_eq!(super::reason_for_partner(&why), "the emulator couldn't start the mods");

    // The runner doesn't repeat why Podrace stopped it.
    assert_eq!(run.ended_detail("Game closed".into()), "Game closed");
    run.stop(&why);
    assert_eq!(run.ended_detail("Game closed".into()), why);
    assert_eq!(run.ended_detail("PC game failed. See pc-run.log".into()), "PC game failed. See pc-run.log");

    run.on_status("playing".into(), String::new());
    assert_eq!(run.never_linked(), None);
}

#[test]
fn desync_keeps_run_playing_persists_across_link_updates_and_preserves_end() {
    let mut run = pc_run();

    assert!(!run.on_status("playing".into(), "1 frame delay, 32 ms RTT".into()));
    assert!(run.playing);
    assert_eq!(run.status, "playing");

    // First desync sets the notice without clobbering playing status/detail.
    assert!(run.on_status("desync".into(), "frame 1200".into()));
    assert!(run.playing);
    assert_eq!(run.status, "playing");
    assert_eq!(run.detail, "1 frame delay, 32 ms RTT");
    assert_eq!(run.desync.as_deref(), Some("frame 1200"));

    // Duplicate desync does not re-notify.
    assert!(!run.on_status("desync".into(), "frame 1205".into()));
    assert_eq!(run.desync.as_deref(), Some("frame 1200"));

    // Subsequent linked / reconnect / playing lines keep the desync notice alive.
    assert!(!run.on_status("linked".into(), "direct host/srflx 30 ms".into()));
    assert_eq!(run.status, "playing");
    assert_eq!(run.path, "direct host/srflx 30 ms");
    assert_eq!(run.desync.as_deref(), Some("frame 1200"));

    assert!(!run.on_status("connecting".into(), "Reconnecting to peer".into()));
    assert!(run.playing);
    assert_eq!(run.status, "connecting");
    assert_eq!(run.desync.as_deref(), Some("frame 1200"));

    assert!(!run.on_status("playing".into(), "Reconnected (28 ms RTT)".into()));
    assert_eq!(run.status, "playing");
    assert_eq!(run.detail, "Reconnected (28 ms RTT)");
    assert_eq!(run.desync.as_deref(), Some("frame 1200"));

    // A repair is kept for the whole run and doesn't end it.
    assert!(!run.on_status("repaired".into(), "frame 900".into()));
    assert!(!run.on_status("repaired".into(), "frame 1100".into()));
    assert_eq!(run.status, "playing");
    let notice = super::repair_notice(&run.repairs);
    assert!(notice.contains("2 times (frame 900, frame 1100)") && notice.contains("still counts"));

    // "ended" still transitions cleanly so GameExited sees run.status == "ended".
    assert!(!run.on_status("ended".into(), "reset".into()));
    assert_eq!(run.status, "ended");
    assert_eq!(run.detail, "reset");

    // Late desync after ended does not overwrite "ended".
    assert!(!run.on_status("desync".into(), "late".into()));
    assert_eq!(run.status, "ended");

    assert!(super::desync_notice("frame 1200").contains("Ctrl+Shift+R"));
    assert!(super::desync_notice("frame 1200").contains("no longer match"));
    assert!(super::desync_notice("").contains("Ctrl+Shift+R"));
}

/// Podrace with a GameCube mod from a file, called moon.
fn with_gc_mod(dir: &std::path::Path) -> super::App {
    use super::{mod_files, RoomMode};
    let mut app = super::ui::previews::app(dir, true);
    let folder = mod_files::root(RoomMode::GameCube, &app.dirs.data);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("moon.zip"), mod_files::tests::gc_mod("moon", false)).unwrap();
    // A file that can't run, so no test finds and starts a real emulator.
    let emulator = dir.join("emulator");
    std::fs::write(&emulator, b"").unwrap();
    app.settings.emulator = Some(emulator);
    app.load_mods(RoomMode::GameCube);
    app
}

#[test]
fn a_gamecube_room_runs_what_the_host_has_on() {
    use super::RoomMode::GameCube;
    let enter = super::ui::previews::enter_room;
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_gc_mod(dir.path());
    app.settings.gc_mods = vec!["moon".into()];
    enter(&mut app, GameCube, 0, true);
    let picked = app.local_room_settings(GameCube);
    assert_eq!(picked.mods.len(), 1, "though it only changes how the game looks");
    let mut peer = app.lobby.as_ref().unwrap().peer.as_ref().unwrap().player.clone();
    assert_eq!(app.player_for(GameCube).mods, peer.mods);

    let run = |app: &super::App, peer: &super::PlayerInfo| {
        app.room_mods(peer).map(|(shared, looks)| (shared.len(), looks.len()))
    };
    app.lobby.as_mut().unwrap().room_settings = picked.clone();
    assert_eq!(run(&app, &peer), Ok((1, 0)));
    let key = peer.mods.replace(Vec::new()).unwrap().remove(0);
    assert!(run(&app, &peer).unwrap_err().contains("Partner doesn't have the mod"));
    peer.mods = Some(vec!["moon:ffff".into()]);
    assert!(run(&app, &peer).unwrap_err().contains("Partner has another build"));

    // The guest runs the host's mods, whatever their own page says.
    peer.mods = Some(vec![key]);
    enter(&mut app, GameCube, 1, true);
    app.settings.gc_mods = vec!["gone".into()];
    assert_eq!(run(&app, &peer), Ok((0, 0)));
    app.lobby.as_mut().unwrap().room_settings = picked;
    assert_eq!(run(&app, &peer), Ok((1, 0)));
    app.lobby.as_mut().unwrap().room_settings.mods[0].hash = "ffff".into();
    assert!(run(&app, &peer).unwrap_err().contains("You have another build"));
    app.gc_mods.found = Some(Ok(Vec::new()));
    assert!(run(&app, &peer).unwrap_err().contains("which you don't have"));
}

#[test]
fn a_changed_sd_card_reads_the_list_again_only_on_its_page() {
    use super::{Event, Page};
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    app.page = Page::Replays;
    app.settings.play_pc = false;
    app.last_sd_signature = Some(1);
    let generation = app.replays_generation;
    let ctx = super::egui::Context::default();

    // The same card, an answer from before the list was read, and one after leaving the page.
    app.handle(Event::SdSignature(generation, 1));
    app.handle(Event::SdSignature(generation + 1, 2));
    app.settings.play_pc = true;
    app.handle(Event::SdSignature(generation, 2));
    assert!(app.replays.is_some() && !app.replays_loading);
    app.sd_checked_at = None;
    app.poll_sd_cards(&ctx);
    assert!(!app.sd_checking);

    // Just checked, then due.
    app.settings.play_pc = false;
    app.sd_checked_at = Some(std::time::Instant::now());
    app.poll_sd_cards(&ctx);
    assert!(!app.sd_checking);
    app.sd_checked_at = None;
    app.poll_sd_cards(&ctx);
    assert!(app.sd_checking);

    app.handle(Event::SdSignature(generation, 2));
    assert!(!app.sd_checking && app.replays.is_none() && app.replays_loading);
    app.handle(Event::ReplaysListed(generation + 1, super::ReplayList { signature: 2, ..Default::default() }));
    assert_eq!(app.last_sd_signature, Some(2));
}

#[test]
fn saving_the_recorder_replaces_an_old_one_but_never_empties_itself() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("podrace.dol"), dir.path().join("card.dol"));
    std::fs::write(&src, b"new").unwrap();
    std::fs::write(&dst, b"an older one").unwrap();
    super::copy_to_card(&src, &dst).unwrap();
    assert_eq!(std::fs::read(&dst).unwrap(), b"new");
    assert!(super::copy_to_card(&src, &src).is_err());
    assert_eq!(std::fs::read(&src).unwrap(), b"new");
}

#[test]
fn a_gamecube_run_does_not_start_when_the_players_mods_differ() {
    use super::{mod_files, App, ClientMsg, RoomMode::GameCube};
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let mut apps = dirs.each_ref().map(|dir| with_gc_mod(dir.path()));
    apps[0].settings.gc_mods = vec!["moon".into()];
    // Both seats learn what the room server passes on, then the server starts the run.
    let start = |apps: &mut [App; 2]| {
        let picked = {
            super::ui::previews::enter_room(&mut apps[0], GameCube, 0, true);
            apps[0].local_room_settings(GameCube)
        };
        let players = apps.each_ref().map(|app| app.player_for(GameCube));
        [0, 1].map(|seat| {
            let app = &mut apps[seat];
            let staged = mod_files::root(GameCube, &app.dirs.data).join("run-mods.txt");
            let _ = std::fs::remove_file(&staged);
            super::ui::previews::enter_room(app, GameCube, seat as u8, true);
            let (tx, sent) = std::sync::mpsc::channel();
            let lobby = app.lobby.as_mut().unwrap();
            lobby.room = super::net::Room { tx };
            lobby.room_settings = picked.clone();
            lobby.peer.as_mut().unwrap().player = players[1 - seat].clone();
            lobby.host_card = Some(Default::default());
            let ready = app.compatible(&players[1 - seat]);
            app.start_run(2, "run".into(), false, false);
            assert!(app.run.is_none(), "the test's emulator can't run");
            let refused = sent.try_iter().any(
                |m| matches!(m, ClientMsg::Ended { reason } if reason == "incompatible game"),
            );
            assert_eq!(staged.exists(), !refused && !picked.mods.is_empty());
            assert_eq!(refused, ready.is_err());
            let why = app.error.take();
            refused.then(|| {
                assert_eq!(ready.err(), why);
                why.unwrap()
            })
        })
    };
    let add = |app: &mut App, id: &str, zip: &[u8]| {
        let folder = mod_files::root(GameCube, &app.dirs.data);
        let _ = std::fs::remove_file(folder.join("moon.zip"));
        std::fs::write(folder.join(format!("{id}.zip")), zip).unwrap();
        app.load_mods(GameCube);
        assert_eq!(app.mod_list(GameCube).len(), 1, "{:?}", app.gc_mods.broken);
    };
    assert_eq!(start(&mut apps), [None, None], "the same file");

    // The same id, version and text, with one other byte in its mod.gcm.
    let mut gcm = super::gc_mods::tests::gcm();
    gcm[0x44] ^= 1;
    add(&mut apps[1], "moon", &mod_files::tests::gc_mod_with("moon", false, &gcm));
    let [host, guest] = start(&mut apps).map(Option::unwrap);
    assert!(host.contains("has another build of the mod"), "{host}");
    assert!(guest.contains("You have another build of the mod"), "{guest}");

    // Another id.
    add(&mut apps[1], "sun", &mod_files::tests::gc_mod("sun", false));
    let [host, guest] = start(&mut apps).map(Option::unwrap);
    assert!(host.contains("doesn't have the mod"), "{host}");
    assert!(guest.contains("which you don't have"), "{guest}");

    // What only the guest has on doesn't run, so it isn't in the way.
    apps[0].settings.gc_mods.clear();
    apps[1].settings.gc_mods = vec!["sun".into()];
    assert_eq!(start(&mut apps), [None, None]);
}

#[test]
fn a_gamecube_room_starts_from_the_hosts_saves() {
    use podrace_proto::ServerMsg;

    use super::{gc_saves, start_saves::{Kept, RunStart}, ClientMsg, RoomMode::GameCube};
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let [mut host, mut guest] = dirs.each_ref().map(|dir| super::ui::previews::app(dir.path(), true));
    let join = |app: &mut super::App, seat| {
        super::ui::previews::enter_room(app, GameCube, seat, true);
        let (tx, sent) = std::sync::mpsc::channel();
        app.lobby.as_mut().unwrap().room = super::net::Room { tx };
        sent
    };
    // The guest's own pick and saves don't count.
    guest.settings.gc_start = RunStart::FreePlay;
    let own = gc_saves::Card::new(gc_saves::tests::save()).unwrap();
    let card_file = host.dirs.data.join("gc-saves/card.gci");
    std::fs::create_dir_all(card_file.parent().unwrap()).unwrap();
    std::fs::write(&card_file, own.gci()).unwrap();
    let last = gc_saves::Card::new(super::start_saves::free_play_card().gci().to_vec()).unwrap();
    std::fs::write(card_file.with_file_name("run.gci"), last.gci()).unwrap();
    for (start, card, kept) in [
        (RunStart::Own, own, Some(Kept::Own)),
        (RunStart::Blank, gc_saves::Card::default(), None),
        (RunStart::FreePlay, super::start_saves::free_play_card(), Some(Kept::Run)),
        (RunStart::LastRun, last, Some(Kept::Run)),
    ] {
        host.continues = start == RunStart::LastRun;
        host.settings.gc_start = if host.continues { RunStart::FreePlay } else { start };
        let sent = join(&mut host, 0);
        let _guests = join(&mut guest, 1);
        guest.lobby.as_mut().unwrap().ready = start != RunStart::Own;
        host.tell_mods();
        host.start_room_run();
        let messages: Vec<_> = sent.try_iter().collect();
        let card_at = messages.iter().position(|m| matches!(m, ClientMsg::Signal { data } if data.get("gc_saves").is_some()));
        assert!(card_at < messages.iter().position(|m| matches!(m, ClientMsg::Start { .. })), "{start:?}");
        for message in messages {
            if let ClientMsg::Signal { data } = message {
                guest.on_server(ServerMsg::Signal { data });
            }
        }
        assert_eq!(guest.next_start(GameCube), start);
        for (app, kept) in [(&host, kept), (&guest, None)] {
            let lobby = app.lobby.as_ref().unwrap();
            assert_eq!((lobby.host_card.as_ref(), lobby.card_kept), (Some(&card), kept), "{start:?}");
        }
        assert!(!guest.lobby.as_ref().unwrap().ready, "they readied up for another start");
    }

    // After a continued run both are back at the save, so the guest can ready up before hearing it from the host.
    let sent = join(&mut host, 0);
    host.start_used();
    guest.start_used();
    guest.lobby.as_mut().unwrap().ready = true;
    host.tell_mods();
    for message in sent.try_iter() {
        if let ClientMsg::Signal { data } = message {
            guest.on_server(ServerMsg::Signal { data });
        }
    }
    assert_eq!(guest.next_start(GameCube), RunStart::FreePlay);
    assert!(guest.lobby.as_ref().unwrap().ready);
}

#[test]
fn a_replay_says_when_its_run_continued_another() {
    use super::start_saves::{free_play_card, RunStart};
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    // This program stands in for the emulator, and stops at options that it doesn't know.
    app.settings.emulator = std::env::current_exe().ok();
    app.settings.gc_mods.clear();
    app.settings.gc_start = RunStart::FreePlay;
    let saved = app.dirs.data.join("gc-saves/run.gci");
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(saved, free_play_card().gci()).unwrap();
    app.continues = true;
    // Only the first continues it.
    for start in ["Continued Free Play", "Free Play and Minikit Rush"] {
        app.start_solo();
        let solo = app.solo.take().unwrap_or_else(|| panic!("{:?}", app.error));
        let (replay, named) = (std::fs::read(solo.replay.unwrap()).unwrap(), format!(r#""start":"{start}""#));
        assert!(replay.windows(named.len()).any(|at| at == named.as_bytes()), "it doesn't say {start}");
    }
}

#[test]
fn a_replay_of_practice_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    app.settings.emulator = std::env::current_exe().ok();
    app.settings.gc_mods.clear();
    for practice in [true, false] {
        app.practice = practice;
        app.start_solo();
        let solo = app.solo.take().unwrap_or_else(|| panic!("{:?}", app.error));
        let replay = std::fs::read(solo.replay.unwrap()).unwrap();
        assert_eq!(replay.windows(15).any(|at| at == br#""practice":true"#), practice);
    }
}

#[test]
fn both_players_run_a_mod_with_the_options_that_the_host_set() {
    use super::mod_options::Value;
    use super::RoomMode::GameCube;
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    super::ui::previews::add_options(&mut app, GameCube);
    app.settings.gc_mods = vec!["room-timer".into()];
    // One that an update took away stays saved, and nothing gets to see it.
    app.settings.gc_mod_options.get_mut("room-timer").unwrap().insert("gone".into(), Value::Number(3));
    super::ui::previews::enter_room(&mut app, GameCube, 0, true);
    let picked = app.local_room_settings(GameCube);
    let set = picked.mods[0].options.clone();
    assert_eq!(set, [("size".to_string(), Value::Number(120)), ("previous".into(), Value::Switch(false))].into());
    app.lobby.as_mut().unwrap().room_settings = picked.clone();
    let peer = app.lobby.as_ref().unwrap().peer.as_ref().unwrap().player.clone();
    assert_eq!(app.room_mods(&peer).unwrap().0[0].set, set);

    // A guest gets the host's, whatever their own are.
    super::ui::previews::enter_room(&mut app, GameCube, 1, true);
    app.settings.gc_mod_options.get_mut("room-timer").unwrap().insert("size".into(), Value::Number(60));
    app.lobby.as_mut().unwrap().room_settings = picked;
    assert_eq!(app.room_mods(&peer).unwrap().0[0].set, set);
    for (id, value) in [("size", Value::Number(121)), ("size", Value::Text("120".into())), ("other", Value::Switch(true))] {
        app.lobby.as_mut().unwrap().room_settings.mods[0].options = [(id.to_string(), value)].into();
        assert!(app.room_mods(&peer).unwrap_err().contains("something it doesn't have"));
    }
}

#[test]
fn rooms_for_the_two_games_keep_their_mods_apart() {
    use super::RoomMode::{GameCube, Pc};
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_gc_mod(dir.path());
    app.settings.gc_mods = vec!["moon".into()];
    app.settings.pc_mods = vec!["baby-menu".into()];
    for (game, id) in [(GameCube, "moon"), (Pc, "baby-menu"), (GameCube, "moon")] {
        super::ui::previews::enter_room(&mut app, game, 0, true);
        let settings = app.local_room_settings(game);
        assert_eq!(settings.mods.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), [id]);
        assert!(app.player_for(game).mods.unwrap()[0].starts_with(&format!("{id}:")));
        app.tell_mods();
        let told = app.lobby.as_ref().unwrap().told_mods.as_ref().unwrap();
        let told = super::mods::from_message(told).unwrap();
        assert!(told.have.unwrap()[0].starts_with(id));
    }
}

#[test]
fn a_replay_needs_the_gamecube_mods_it_was_recorded_with() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = with_gc_mod(dir.path());
    let used = |app: &super::App, hash: Option<&str>| {
        let mut used = super::mods::Used::new(super::RoomMode::GameCube, &app.mod_list(super::RoomMode::GameCube)[0], &[0]);
        if let Some(hash) = hash {
            (used.id, used.hash) = ("gone".into(), hash.into());
        }
        used
    };
    let play = |app: &mut super::App, used| {
        let meta = super::replays::Meta { solo: true, mods: vec![used], ..Default::default() };
        let path = super::replays::create(dir.path(), &meta, None, &Default::default()).unwrap();
        // Its frames: a chunk (3) of 8 bytes, from frame 0, with 60 of them.
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut file, &[3, 8, 0, 0, 0, 0, 0, 0, 0, 60, 0, 1, 0]).unwrap();
        assert_eq!(super::replays::load(&path).unwrap().meta.mods, meta.mods);
        app.play_gc_file(crate::replays::load(&path), None, "a run".into(), 0, true, None);
        app.error.take().unwrap()
    };
    let gone = used(&app, Some("ffff"));
    let why = play(&mut app, gone);
    assert!(why.contains("Café mod") && why.contains("ffff"), "{why}");
    // With the mod, it gets as far as the emulator.
    let here = used(&app, None);
    let why = play(&mut app, here);
    assert!(!why.contains("Café mod"), "{why}");
    let list = super::mod_files::root(super::RoomMode::GameCube, &app.dirs.data).join("run-mods.txt");
    assert!(std::fs::read_to_string(list).unwrap().starts_with("moon "));
}

#[test]
fn what_is_new_on_a_card_is_copied_once() {
    let (dir, card) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut app = super::ui::previews::app(dir.path(), true);
    let folder = card.path().join("podrace/replays/2026-12");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("20261227_140058_000003.podrace");
    super::console_replays::tests::fixture(&file);
    let root = super::replays::root(&app.dirs.data);
    let list = |app: &mut super::App| {
        let replays = super::replays::list(&root);
        let mut found = super::console_replays::list(&[card.path().into()], &root, &replays);
        found.retain(|run| !run.copied);
        let count = found.len();
        app.replays_generation += 1;
        app.console_copy = None;
        let list = super::ReplayList { replays, only_on_cards: found, ..Default::default() };
        app.handle(super::Event::ReplaysListed(app.replays_generation, list));
        count
    };
    app.settings.copy_from_cards = false;
    assert_eq!(list(&mut app), 1);
    assert!(app.console_copy.is_none());

    app.settings.copy_from_cards = true;
    list(&mut app);
    app.console_copy.take().unwrap().join().unwrap();
    let copy = super::replays::list(&root).pop().unwrap();
    assert!(!copy.on_card);
    assert_eq!(list(&mut app), 0);
    // Deleting the copy leaves the one on the card, and doesn't bring it back.
    super::replays::delete(&copy.path).unwrap();
    app.copy_tried.clear();
    assert_eq!(list(&mut app), 1);
    assert!(app.console_copy.is_none());
    assert!(file.is_file());
    // But it can still be asked for.
    app.copy_recordings(app.only_on_cards.clone());
    app.console_copy.take().unwrap().join().unwrap();
    assert_eq!(super::replays::list(&root).len(), 1);
}

#[test]
fn a_copy_that_fails_says_so_and_is_not_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    app.only_on_cards = super::ui::previews::console_runs();
    app.copy_new_from_cards();
    app.console_copy.take().unwrap().join().unwrap();
    let event = app.events_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
    app.handle(event);
    assert!(app.error.take().is_some_and(|why| why.starts_with("Couldn't copy recording ")));
    app.copy_new_from_cards();
    assert!(app.console_copy.is_none());
}

#[test]
fn an_imported_pc_replay_is_one_file() {
    let (dir, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut app = super::ui::previews::app(dir.path(), true);
    let meta = super::pc_replays::PcMeta { game: podrace_proto::PC_JP_1_0.into(), ..Default::default() };
    let path = super::pc_replays::create(from.path(), &meta, &[], &Default::default()).unwrap();
    super::pc_replays::tests::append_frames_chunk(&path, 1, &[(0, 0); 601], &[]);
    let files = |folder: &std::path::Path| {
        let mut left = vec![folder.to_owned()];
        let mut files = std::collections::BTreeSet::new();
        while let Some(folder) = left.pop() {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                match entry.path() {
                    path if path.is_dir() => left.push(path),
                    path => _ = files.insert(path),
                }
            }
        }
        files
    };
    let before = files(dir.path());
    app.import_any_replay(&path);
    assert!(app.error.is_none());
    app.prepare_pc_replays();
    assert!(!app.pc_preparer.has_room());
    let new: Vec<_> = files(dir.path()).difference(&before).cloned().collect();
    assert_eq!(new, [super::pc_replays::root(&app.dirs.data).join(path.file_name().unwrap())]);
}

#[test]
fn pc_replays_are_listed_after_finalization_with_saves_from_game_exit() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    let path = super::pc_replays::create(
        &super::pc_replays::root(&app.dirs.data),
        &super::pc_replays::PcMeta::default(),
        &[],
        &Default::default(),
    )
    .unwrap();
    super::pc_replays::tests::append_frames_chunk(&path, 1, &[(0, 0); 601], &[]);
    let slot = super::pc_saves::run_dir(&app.dirs.data).join("lsw_0");
    std::fs::create_dir_all(&slot).unwrap();
    let save = slot.join("LSW.BIN");
    let exit_saves = [1u8; 532];
    std::fs::write(&save, exit_saves).unwrap();

    app.finish_pc_replay(path.clone(), true, Some(super::pc_saves::run_dir(&app.dirs.data)));
    std::fs::write(&save, [2u8; 532]).unwrap();
    app.load_pc_replays();
    assert!(!app.pc_replays_loading);
    let timeout = std::time::Duration::from_secs(2);
    let event = app.events_rx.recv_timeout(timeout).unwrap();
    assert!(matches!(event, super::Event::PcReplayFinalized(..)));
    app.handle(event);
    assert!(app.pc_replay_finalizers.is_empty());
    assert!(app.notice.as_deref().unwrap().contains("stops at"));

    app.load_pc_replays();
    let event = app.events_rx.recv_timeout(timeout).unwrap();
    app.handle(event);
    let list = app.pc_replays.as_ref().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].own && list[0].truncated);
    use sha2::{Digest, Sha256};
    let sum = format!("{:x}", Sha256::digest(exit_saves));
    let seen = serde_json::to_value(&list[0].seen).unwrap();
    assert_eq!(seen["end_saves"]["lsw_0/LSW.BIN"].as_str(), Some(sum.as_str()));
}

#[test]
fn a_pc_game_that_played_on_after_podrace_closed_has_its_replay_finished() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    let begin = |me: &str| {
        let meta = super::pc_replays::PcMeta { me: me.into(), ..Default::default() };
        let path = super::pc_replays::begin(&app.dirs.data, &meta, &[], &Default::default()).unwrap();
        super::pc_replays::tests::append_frames_chunk(&path, 1, &[(0, 0); 601], &[]);
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().append(true).open(&path).unwrap().set_modified(long_ago).unwrap();
        path
    };
    // The game has this one open, as it does while it's paused.
    let playing = begin("playing");
    #[cfg(unix)]
    let mut game = {
        let open = std::fs::File::open(&playing).unwrap();
        std::process::Command::new("sleep").arg("60").stdin(open).spawn().unwrap()
    };
    #[cfg(windows)]
    let game = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        std::fs::File::options().read(true).write(true).share_mode(FILE_SHARE_READ).open(&playing).unwrap()
    };
    // The game of this one stopped without writing its end.
    let over = begin("over");

    app.finish_left_pc_replays();
    let timeout = std::time::Duration::from_secs(20);
    let mut finish = |path: &std::path::Path| {
        let event = app.events_rx.recv_timeout(timeout).unwrap();
        assert!(matches!(&event, super::Event::PcReplayLeft(left) if left == path));
        app.handle(event);
        let event = app.events_rx.recv_timeout(timeout).unwrap();
        assert!(matches!(event, super::Event::PcReplayFinalized(..)));
        app.handle(event);
        assert!(super::pc_replays::recorded_here(&app.dirs.data, path));
        assert!(app.events_rx.recv_timeout(std::time::Duration::from_millis(1500)).is_err());
    };
    finish(&over);
    #[cfg(unix)]
    {
        game.kill().unwrap();
        game.wait().unwrap();
    }
    #[cfg(windows)]
    drop(game);
    finish(&playing);
    assert!(app.notice.is_none());
}

#[test]
fn closing_podrace_finishes_pc_coop_saves_replay_and_playback_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    let install_dir = dir.path().join("install");
    std::fs::create_dir_all(&install_dir).unwrap();
    app.settings.pc_game = Some(install_dir.clone());
    app.pc_check = Some((
        install_dir.clone(),
        Ok(super::pc::Install {
            root: install_dir.clone(),
            exe: install_dir.join(super::pc::EXE_NAME),
        }),
    ));

    // Seed host co-op saves in run_dir as a running PC co-op session leaves them.
    let run_dir = super::pc_saves::run_dir(&app.dirs.data);
    let slot_bytes = vec![0x5a; 532];
    let code_bytes = vec![0x3c; 4];
    let opts_bytes = vec![0xa5; 512];
    std::fs::create_dir_all(run_dir.join("lsw_0")).unwrap();
    std::fs::write(run_dir.join("lsw_0/LSW.BIN"), &slot_bytes).unwrap();
    std::fs::write(run_dir.join("lsw_0/CODE.BIN"), &code_bytes).unwrap();
    std::fs::write(run_dir.join(super::pc_saves::OPTIONS), &opts_bytes).unwrap();
    super::pc_saves::mark(&run_dir, super::start_saves::Kept::Own).unwrap();

    // Create an in-progress PC replay file with recorded frames but no footer yet.
    let replay_root = super::pc_replays::root(&app.dirs.data);
    let meta = super::pc_replays::PcMeta {
        game: podrace_proto::PC_JP_1_0.into(),
        version: super::VERSION.into(),
        link_compat: Some(podrace_proto::LINK_COMPAT),
        started: 1_796_481_845,
        room: "ABCD".into(),
        seat: 0,
        me: "Alice".into(),
        partner: "Bob".into(),
        solo: false,
        exe_sha256: super::pc::JP_SHA256.into(),
        ..Default::default()
    };
    let replay_path = super::pc_replays::create(
        &replay_root,
        &meta,
        &[],
        &super::pc_saves::Saves::new(),
    )
    .unwrap();
    super::pc_replays::tests::append_frames_chunk(
        &replay_path,
        1,
        &[(0, 0); 60],
        &[(1, 0x1234)],
    );

    let fake_runner = || {
        #[cfg(unix)]
        {
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", "read -r _"]);
            cmd
        }
        #[cfg(windows)]
        {
            let mut cmd = std::process::Command::new("cmd");
            cmd.args(["/C", "set /p _="]);
            cmd
        }
    };

    super::ui::previews::enter_room(&mut app, super::RoomMode::Pc, 0, true);
    let game = super::pc::spawn_link(
        fake_runner(),
        &app.dirs.data.join("pc-run.log"),
        1,
        app.events_tx.clone(),
        app.wake.clone(),
    )
    .unwrap();
    let mut run = pc_run();
    run.game = Some(super::RunningGame::Pc(game));
    run.replay = Some(replay_path.clone());
    app.run = Some(run);

    // Mirror eframe::App::on_exit: request stop, then finish and clean up.
    app.run.as_mut().unwrap().stop("the other player closed Podrace");
    app.update_on_exit();

    assert!(app.run.as_ref().unwrap().replay.is_none());
    assert_eq!(
        std::fs::read(super::pc_saves::host_dir(&app.dirs.data).join("lsw_0/LSW.BIN"))
            .unwrap(),
        slot_bytes
    );
    assert_eq!(
        std::fs::read(install_dir.join(super::pc_saves::OPTIONS)).unwrap(),
        opts_bytes
    );
    assert!(super::pc_replays::recorded_here(&app.dirs.data, &replay_path));
    assert!(super::pc_replays::recordings(&app.dirs.data)[0].own);

    // Closing during PC replay playback waits for exit and cleans up playback_dir.
    app.run = None;
    let playback_dir = super::pc_saves::playback_dir(&app.dirs.data);
    std::fs::create_dir_all(&playback_dir).unwrap();
    std::fs::write(playback_dir.join("marker.tmp"), b"temp").unwrap();
    let replay_game = super::pc::spawn_replay(
        fake_runner(),
        &app.dirs.data.join("pc-replay.log"),
        app.events_tx.clone(),
        app.wake.clone(),
    )
    .unwrap();
    replay_game.stop("closed");
    app.pc_playback = Some(super::PcPlayback {
        game: Some(replay_game),
        path: replay_path,
        stopping: true,
        ..Default::default()
    });
    app.update_on_exit();
    assert!(!playback_dir.join("marker.tmp").exists());
}

#[cfg(unix)]
#[test]
fn closing_podrace_right_after_a_solo_pc_run_keeps_its_saves_replay_and_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    let root = dir.path().join("install");
    std::fs::create_dir_all(&root).unwrap();
    app.settings.pc_game = Some(root.clone());
    app.pc_check =
        Some((root.clone(), Ok(super::pc::Install { root: root.clone(), exe: root.join(super::pc::EXE_NAME) })));

    let run = super::pc_saves::solo_dir(&app.dirs.data);
    let saves = super::pc_saves::Saves::from([
        ("lsw_5/LSW.BIN".into(), vec![0x5a; 532]),
        (super::pc_saves::OPTIONS.into(), vec![0xa5; 512]),
    ]);
    super::pc_saves::write(&run, &saves).unwrap();
    super::pc_saves::mark(&run, super::start_saves::Kept::Run).unwrap();
    let meta = super::pc_replays::PcMeta {
        started: 1_796_481_846,
        solo: true,
        exe_sha256: super::pc::JP_SHA256.into(),
        ..Default::default()
    };
    let replay =
        super::pc_replays::create(&super::pc_replays::root(&app.dirs.data), &meta, &[], &Default::default()).unwrap();
    super::pc_replays::tests::append_frames_chunk(&replay, 1, &[(0, 0); 60], &[(1, 0x1234)]);

    // The game is over, and the window hasn't heard of it yet.
    let log = app.dirs.data.join("pc-game.log");
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "exit 0"]);
    let mut game = super::pc::spawn_solo(command, &log).unwrap();
    (game.replay, game.dir) = (Some(replay.clone()), Some(run));
    while !game.over() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.pc_game = Some(game);
    app.update_on_exit();

    assert!(app.pc_game.is_none());
    assert!(std::fs::read_to_string(&log).unwrap().contains("[Podrace] process exited with code 0"));
    assert!(super::pc_replays::recorded_here(&app.dirs.data, &replay));
    assert_eq!(std::fs::read(root.join(super::pc_saves::OPTIONS)).unwrap(), vec![0xa5; 512]);
    let kept = super::pc_saves::last_run(&app.dirs.data).unwrap().unwrap();
    assert_eq!(kept["lsw_5/LSW.BIN"], vec![0x5a; 532]);
}

#[test]
fn old_pc_recordings_are_packed_once_nothing_else_runs() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::ui::previews::app(dir.path(), true);
    let path = super::pc_replays::tests::with_states(&super::pc_replays::root(&app.dirs.data), true);
    let size = || std::fs::metadata(&path).unwrap().len();
    let before = size();
    app.old_pc_replays = Some(super::pc_replays::OldOnes::pack(&app.dirs.data));
    app.pc_starting = true;
    for _ in 0..20 {
        app.pack_old_pc_replays();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(size(), before);
    app.pc_starting = false;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while size() == before && std::time::Instant::now() < until {
        app.pack_old_pc_replays();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(size() * 2 < before);
}

/// Watches recordings as the Replays page does, with the real game, for `Tools/podrace/check-replay-files.py`, which looks at
/// every file that this leaves. PODRACE_TEST_LEFT: the recordings, which are imported first. PODRACE_TEST_LEFT_DATA: where
/// Podrace keeps everything. The game is in PODRACE_TEST_DISC or PODRACE_TEST_PC_GAME. With PODRACE_TEST_LEFT_CRASH it
/// stays in the middle of a viewing, to be killed there.
#[test]
#[ignore = "starts the real game"]
fn watches_recordings_for_what_is_left() {
    use crate::{combined_runs, pc_replays, pc_watch, replays, App};
    let var = |name: &str| std::env::var_os(name).map(std::path::PathBuf::from);
    let Some(recordings) = std::env::var_os("PODRACE_TEST_LEFT") else { return };
    let data = var("PODRACE_TEST_LEFT_DATA").expect("where to keep everything");
    let crash = var("PODRACE_TEST_LEFT_CRASH").is_some();
    let mut app = crate::ui::previews::app(&data, true);
    // As the window does when it opens.
    crate::game::clean_up_folders();
    crate::jump_files::clean_up(&app.dirs).join().unwrap();
    // These are examples there.
    (app.replays, app.pc_replays) = (None, None);
    // A number of this check's own, which stays the same as its settings do.
    app.settings.recordings_key = "left".into();
    app.settings.disc = var("PODRACE_TEST_DISC");
    app.settings.pc_game = var("PODRACE_TEST_PC_GAME");
    app.pc_runner = crate::pc::find_runner;
    app.pc_check = None;
    fn until(app: &mut App, what: &str, mut done: impl FnMut(&mut App) -> bool) {
        let began = Instant::now();
        while !done(app) {
            while let Ok(event) = app.events_rx.try_recv() {
                app.handle(event);
            }
            app.run_checks();
            app.prepare_pc_replays();
            assert_eq!(app.error, None, "{what}");
            assert!(began.elapsed() < Duration::from_secs(400), "{what} took too long");
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("{what}: {:.1} s", began.elapsed().as_secs_f32());
    }
    let (gc, pc) = (replays::root(&app.dirs.data), pc_replays::root(&app.dirs.data));
    for file in std::env::split_paths(&recordings) {
        let platform = if replays::is_replay(&file) { combined_runs::Platform::Gc } else { combined_runs::Platform::Pc };
        let is_gc = platform == combined_runs::Platform::Gc;
        app.settings.play_pc = !is_gc;
        let here = match is_gc {
            true => replays::import(&file, &gc).unwrap(),
            false => pc_replays::import(&file, &pc).map_err(|_| "it couldn't be imported").unwrap(),
        };
        let frames = match is_gc {
            true => replays::load(&here).unwrap().frames,
            false => pc_replays::load(&here).unwrap().frames,
        };
        let watch = |app: &mut App, from: u32| {
            if is_gc {
                app.combined_playback = None;
                app.play_gc_file(replays::load(&here), None, "a run".into(), from, true, None);
            } else {
                let source = pc_watch::Source::Files(vec![here.clone()]);
                app.watch_pc(source, "a run".into(), false, pc_watch::Place::Run(from), None);
            }
            until(app, "the picture", |app| match is_gc {
                true => app.playback.as_ref().is_some_and(|p| ["playing", "paused", "finished"].contains(&p.watched.status.as_str())),
                false => app.pc_playback.as_ref().is_some_and(|p| ["playing", "paused", "finished"].contains(&p.status.as_str())),
            });
            std::thread::sleep(Duration::from_secs(2));
        };
        let close = |app: &mut App| {
            match &mut app.playback {
                Some(playback) => {
                    playback.stopping = true;
                    playback.game.kill();
                }
                None => app.stop_pc_replay(),
            }
            until(app, "closing", |app| app.playback.is_none() && app.pc_playback.is_none());
        };
        // From the start, and closed before much of it was seen. Then it is checked on its own, which GameCube's are once.
        watch(&mut app, 0);
        close(&mut app);
        until(&mut app, "checking", |app| app.check.is_none() && app.to_check.is_empty());
        // A jump.
        watch(&mut app, frames / 2);
        if crash {
            println!("ready to be killed");
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        close(&mut app);
        until(&mut app, "checking again", |app| app.check.is_none() && app.to_check.is_empty());
        let copy = data.join(format!("exported-{}", file.file_name().unwrap().to_string_lossy()));
        match is_gc {
            true => replays::export(&here, &copy).unwrap(),
            false => pc_replays::export(&here, &copy).unwrap(),
        }
        // A combined run is played from its own file.
        let run = combined_runs::create(if is_gc { &gc } else { &pc }, platform, &[here.clone(), copy.clone()], Some("left"));
        if let (Ok(run), true) = (run, is_gc) {
            app.play_combined_run(&run.path, None, 0);
            until(&mut app, "the combined run", |app| app.playback.as_ref().is_some_and(|p| p.watched.status == "playing"));
            close(&mut app);
        }
    }
    println!("done");
}
