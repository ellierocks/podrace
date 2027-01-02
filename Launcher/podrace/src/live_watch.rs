//! Live watching in the window's hands: when the run played here is shared, and which game plays someone else's.

use podrace_proto::live::About;

use crate::live::Game;
use crate::live_net::{Phase, Share, View, Viewed};
use crate::{game, net, pc, pc_saves, pc_watch, replays, shaders, App, RoomMode, VERSION};

/// The run played here, for others to watch.
pub(crate) struct Sharing {
    pub share: Share,
    pub mode: RoomMode,
    /// Seconds that watchers are kept behind.
    pub delay: u32,
    /// A run is going on. A reset doesn't end it.
    pub running: bool,
    /// What the partner was told of it.
    told: Option<Told>,
}

#[derive(Clone, Copy, PartialEq)]
enum Told {
    /// That people can watch.
    On,
    /// And who does, in this run.
    Who,
}

/// The game that plays someone else's run.
pub enum Player {
    Pc(pc::ReplayGame),
    GameCube(game::Game),
}

impl Player {
    fn stop(&self) {
        match self {
            Self::Pc(game) => game.stop("closed"),
            Self::GameCube(game) => game.kill(),
        }
    }

    fn log(&self) -> &std::path::Path {
        match self {
            Self::Pc(game) => &game.log,
            Self::GameCube(game) => &game.log,
        }
    }
}

/// The game that a run is of.
pub(crate) fn mode_of(about: &About) -> RoomMode {
    if about.game == podrace_proto::PC_JP_1_0 { RoomMode::Pc } else { RoomMode::GameCube }
}

/// Someone else's run.
pub(crate) struct Watching {
    pub view: View,
    /// Its recordings. They go with it.
    _folder: tempfile::TempDir,
    /// The one of them that is played, or comes next.
    part: usize,
    game: Option<Player>,
    starting: bool,
    /// The game was told that nothing more comes.
    told_over: bool,
    /// The viewer closed the game, or it failed.
    pub closed: bool,
    /// Where it first ran differently from theirs.
    pub mismatch: Option<String>,
    ended: Option<String>,
}

#[cfg(test)]
impl Sharing {
    pub fn shown(state: crate::live_net::Shared) -> Self {
        Self { share: Share::shown(state), mode: RoomMode::Pc, delay: 60, running: false, told: None }
    }
}

#[cfg(test)]
impl Watching {
    pub fn shown(state: Viewed) -> Self {
        Self::new(View::shown(state), tempfile::tempdir().unwrap())
    }
}

impl Watching {
    fn new(view: View, folder: tempfile::TempDir) -> Self {
        Self {
            view,
            _folder: folder,
            part: 0,
            game: None,
            starting: false,
            told_over: false,
            closed: false,
            mismatch: None,
            ended: None,
        }
    }

    pub fn playing(&self) -> bool {
        self.starting || self.game.is_some()
    }

    pub fn stop(&self) {
        if let Some(game) = &self.game {
            game.stop();
        }
    }

    pub fn wait_for_exit(&self) -> bool {
        match &self.game {
            Some(Player::Pc(game)) => game.wait_for_exit(),
            _ => true,
        }
    }
}

/// What the window does about it now.
#[derive(Debug, PartialEq)]
enum Next {
    Nothing,
    Play,
    /// The game has all of its recording.
    TellOver,
    /// Get in line for the player's next run.
    NextRun,
}

fn next(state: &Viewed, part: usize, playing: bool, told_over: bool, closed: bool) -> Next {
    if playing {
        let whole = state.parts.len() > part + 1 || (state.parts.len() == part + 1 && state.complete);
        return if whole && !told_over { Next::TellOver } else { Next::Nothing };
    }
    if part < state.parts.len() {
        return if closed { Next::Nothing } else { Next::Play };
    }
    if state.phase == Phase::Over { Next::NextRun } else { Next::Nothing }
}

impl App {
    // --- The run here -----------------------------------------------------------------------------

    fn about(&self, mode: RoomMode, delay: u32) -> About {
        let me = self.player_for(mode);
        let partner = self.lobby.as_ref().and_then(|l| l.peer.as_ref()).map(|p| p.player.name.clone());
        let mods = self.picked_mods(mode).unwrap_or_default();
        let shared = mods.iter().filter(|m| m.shared(mode)).map(|m| (m.room_mod().key(), m.name.clone())).collect();
        About {
            players: std::iter::once(me.name).chain(partner).collect(),
            game: me.game.unwrap_or_default(),
            revision: me.revision,
            link: mode.link_compat(),
            version: VERSION.into(),
            mods: shared,
            delay,
        }
    }

    /// Lets people watch the runs played here from now on. Only a room's host can.
    pub fn start_sharing(&mut self, delay: u32) {
        if self.lobby.as_ref().is_some_and(|l| l.seat != 0) {
            return;
        }
        let mode = self.lobby.as_ref().map_or(self.shown_game(), |l| l.mode);
        self.load_mods(mode);
        let server = net::server_urls(self.settings.server());
        let share = Share::new(server, self.about(mode, delay), self.wake.clone());
        self.sharing = Some(Sharing { share, mode, delay, running: false, told: None });
    }

    /// Whether runs of this game are for others to watch, so they have to be recorded.
    pub fn shares(&self, mode: RoomMode) -> bool {
        self.sharing.as_ref().is_some_and(|s| s.mode == mode && s.share.state().error.is_none())
    }

    /// A game has started that writes this. `again`: it was reset, so the same run goes on.
    pub fn share_run(&mut self, mode: RoomMode, recording: Option<&std::path::Path>, again: bool) {
        if self.lobby.as_ref().is_some_and(|l| l.seat != 0) {
            return;
        }
        let Some(delay) = self.sharing.as_ref().filter(|s| s.mode == mode).map(|s| s.delay) else { return };
        let about = self.about(mode, delay);
        let Some(sharing) = &mut self.sharing else { return };
        let Some(recording) = recording else { return self.share_over() };
        if again && sharing.running {
            sharing.share.goes_on(recording.into());
            return;
        }
        sharing.running = true;
        sharing.share.about(about);
        sharing.share.began(if mode == RoomMode::Pc { Game::Pc } else { Game::GameCube }, recording.into());
    }

    pub fn share_over(&mut self) {
        if let Some(sharing) = self.sharing.as_mut().filter(|s| s.running) {
            sharing.running = false;
            sharing.share.over();
        }
    }

    /// The partner hears in the chat that people can watch, whatever version they have, before they get ready.
    fn tell_partner(&mut self) {
        let host = self.lobby.as_ref().filter(|l| l.seat == 0 && l.peer.is_some());
        let Some(lobby) = host else {
            if let Some(sharing) = &mut self.sharing {
                sharing.told = None;
            }
            return;
        };
        let Some(sharing) = self.sharing.as_mut().filter(|s| s.mode == lobby.mode) else { return };
        let state = sharing.share.state();
        if state.code.is_empty() || state.error.is_some() {
            return;
        }
        let names: Vec<_> = state.watchers.iter().filter(|w| w.ready).map(|w| w.name.as_str()).collect();
        let text = match sharing.told {
            None => "I'm letting people watch our runs live.".to_string(),
            Some(Told::On) if sharing.running && !names.is_empty() => format!("Watching this run live: {}.", names.join(", ")),
            Some(Told::Who) if !sharing.running => {
                sharing.told = Some(Told::On);
                return;
            }
            Some(_) => return,
        };
        sharing.told = Some(if sharing.told.is_none() { Told::On } else { Told::Who });
        self.log.push_chat(self.settings.name.trim(), &text);
        lobby.room.send(podrace_proto::ClientMsg::Chat { text });
    }

    pub fn stop_sharing(&mut self) {
        let told = self.sharing.take().is_some_and(|s| s.told.is_some());
        if let Some(lobby) = self.lobby.as_ref().filter(|l| told && l.peer.is_some()) {
            let text = "Nobody can watch our runs any more.".to_string();
            self.log.push_chat(self.settings.name.trim(), &text);
            lobby.room.send(podrace_proto::ClientMsg::Chat { text });
        }
    }

    // --- Someone else's run -----------------------------------------------------------------------

    pub fn watch(&mut self, code: String) {
        (self.error, self.notice, self.ended) = (None, None, None);
        if self.busy() || self.watching.is_some() {
            self.error = Some("Close the game or the replay first.".into());
            return;
        }
        let folder = std::fs::create_dir_all(&self.dirs.data)
            .and_then(|()| tempfile::Builder::new().prefix("watching-").tempdir_in(&self.dirs.data));
        let folder = match folder {
            Ok(folder) => folder,
            Err(e) => {
                self.error = Some(format!("Couldn't make a folder for the run: {e}"));
                return;
            }
        };
        let (server, name) = (net::server_urls(self.settings.server()), self.settings.name.trim().to_string());
        let view = View::new(server, code, name, folder.path().into(), self.wake.clone());
        self.watching = Some(Watching::new(view, folder));
    }

    /// Why this player can't watch that run.
    pub fn watch_blocker(&mut self, about: &About) -> Option<String> {
        let mode = mode_of(about);
        if about.link != mode.link_compat() {
            return Some(format!(
                "They have Podrace {} and you have {VERSION}. Both need the same version.",
                about.version
            ));
        }
        if self.mods(mode).found.is_none() {
            self.load_mods(mode);
        }
        if mode == RoomMode::GameCube {
            let mine = self.player_for(mode);
            if mine.game.is_none() {
                return Some("They play the GameCube version. Choose your game disc on Play first.".into());
            }
            if mine.game.as_ref() != Some(&about.game) || mine.revision != about.revision {
                return Some("They play from another version of the disc than yours.".into());
            }
        } else {
            match self.pc_install() {
                None => return Some("They play the PC version. Choose your PC game folder on Play first.".into()),
                Some(Err(why)) => return Some(why.to_string()),
                Some(Ok(_)) => {}
            }
        }
        let have = crate::mods::game_keys(mode, self.mod_list(mode));
        let missing: Vec<_> = about.mods.iter().filter(|(key, _)| !have.contains(key)).map(|(_, name)| &name[..]).collect();
        (!missing.is_empty()).then(|| {
            format!("They play with a mod that you don't have: {}. Ask for its file and add it on the Mods page.", missing.join(", "))
        })
    }

    /// Plays the run as it comes in, one game after the other.
    pub fn drive_live(&mut self) {
        self.tell_partner();
        let Some(watching) = &mut self.watching else { return };
        let state = watching.view.state();
        match next(&state, watching.part, watching.playing(), watching.told_over, watching.closed) {
            Next::Nothing => {}
            Next::TellOver => {
                // On GameCube the recording itself says so.
                if let Some(Player::Pc(game)) = &watching.game {
                    game.over();
                }
                watching.told_over = true;
            }
            Next::NextRun => {
                watching.view.next();
                (watching.part, watching.closed, watching.mismatch) = (0, false, None);
            }
            Next::Play => {
                (watching.starting, watching.told_over, watching.ended) = (true, false, None);
                let path = state.parts[watching.part].clone();
                if state.about.as_ref().is_some_and(|about| mode_of(about) == RoomMode::GameCube) {
                    let started = self.play_gamecube(&path);
                    self.live_started(started.map(Player::GameCube));
                    return;
                }
                let setup = self.pc_setup();
                let (events, wake) = (self.events_tx.clone(), self.wake.clone());
                std::thread::spawn(move || {
                    let started = match setup {
                        Some(Ok(setup)) => pc_watch::play_live(&setup, &path, events.clone(), wake.clone()).map(Player::Pc),
                        Some(Err(why)) => Err(why),
                        None => Err("Choose your PC game folder on Play first.".into()),
                    };
                    let _ = events.send(crate::Event::LiveStarted(started));
                    wake();
                });
            }
        }
    }

    fn play_gamecube(&mut self, path: &std::path::Path) -> Result<game::Game, String> {
        let replay = replays::load(path).ok_or("The run couldn't be read.")?;
        let (plan, _) = self.replay_plan(&replay, None, 0, false)?;
        let plan = game::ReplayPlan { live: true, ..plan };
        let emulator = game::find_emulator(&self.settings).ok_or("The emulator isn't beside Podrace.")?;
        // It writes to the same cache.
        self.shader_prep = None;
        shaders::merge(&self.dirs.data, &self.dirs.user);
        game::Game::start(
            &emulator,
            &self.settings,
            &self.dirs.user,
            game::Launch::Replay(&plan),
            &plan.seat_names,
            self.events_tx.clone(),
            self.wake.clone(),
        )
    }

    pub fn live_started(&mut self, started: Result<Player, String>) {
        match (&mut self.watching, started) {
            (Some(watching), Ok(game)) => (watching.starting, watching.game) = (false, Some(game)),
            // They left meanwhile.
            (None, Ok(game)) => game.stop(),
            (Some(watching), Err(why)) => {
                (watching.starting, watching.closed) = (false, true);
                self.error = Some(why);
            }
            (None, Err(_)) => {}
        }
    }

    pub fn live_status(&mut self, status: String, detail: String) {
        let Some(watching) = &mut self.watching else { return };
        match status.as_str() {
            "mismatch" | "failed" => _ = watching.mismatch.get_or_insert(detail),
            "ended" => watching.ended = Some(detail),
            _ => {}
        }
    }

    pub fn live_exited(&mut self, code: Option<i32>) {
        pc_saves::cleanup(&pc_saves::playback_dir(&self.dirs.data));
        let Some(watching) = &mut self.watching else { return };
        let Some(game) = watching.game.take() else { return };
        let gamecube = matches!(game, Player::GameCube(_));
        match watching.ended.as_deref() {
            Some("stopped") => watching.closed = true,
            Some(why) if gamecube && !why.starts_with("end of the replay") => {
                watching.closed = true;
                self.error = Some(format!("Your game stopped: {why}. Log: {}", game.log().display()));
            }
            Some(_) => watching.part += 1,
            // Its window was closed, which says nothing on GameCube.
            None if gamecube && code == Some(0) => watching.closed = true,
            None if gamecube => {
                watching.closed = true;
                self.error = Some(format!("Your game stopped unexpectedly. Log: {}", game.log().display()));
            }
            None => {
                watching.closed = true;
                self.error = Some(crate::pc_failure(code, game.log()));
            }
        }
    }

    pub fn stop_watching(&mut self) {
        if let Some(watching) = self.watching.take() {
            watching.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watchers_game_follows_the_run_through_resets() {
        let state = |parts: usize, complete: bool, phase: Phase| Viewed {
            phase,
            parts: vec!["part".into(); parts],
            complete,
            ..Default::default()
        };
        use Phase::*;
        assert_eq!(next(&state(0, false, Waiting), 0, false, false, false), Next::Nothing);
        assert_eq!(next(&state(0, true, Started), 0, false, false, false), Next::Nothing);
        assert_eq!(next(&state(1, false, Started), 0, false, false, false), Next::Play);
        assert_eq!(next(&state(1, false, Started), 0, true, false, false), Next::Nothing);
        // The player reset, and the new game has begun or shown something.
        assert_eq!(next(&state(1, true, Started), 0, true, false, false), Next::TellOver);
        assert_eq!(next(&state(2, false, Started), 0, true, false, false), Next::TellOver);
        assert_eq!(next(&state(2, false, Started), 0, true, true, false), Next::Nothing);
        assert_eq!(next(&state(1, true, Started), 1, false, true, false), Next::Nothing);
        assert_eq!(next(&state(2, false, Started), 1, false, true, false), Next::Play);
        // Closed by the viewer: it stays so until they open it again.
        assert_eq!(next(&state(2, false, Started), 1, false, true, true), Next::Nothing);
        assert_eq!(next(&state(2, true, Over), 1, false, true, true), Next::Nothing);
        assert_eq!(next(&state(2, true, Over), 1, true, false, false), Next::TellOver);
        assert_eq!(next(&state(2, true, Over), 2, false, true, false), Next::NextRun);
    }

    #[test]
    fn watching_needs_the_number_of_the_game_that_is_played() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::ui::previews::app(dir.path(), true);
        for mode in [RoomMode::GameCube, RoomMode::Pc] {
            // What a launcher with this co-op sends, whether or not it has a number for each game.
            let mut about = app.about(mode, 0);
            assert_eq!(about.link, mode.link_compat());
            about.version = "1.2.3".into();
            let why = app.watch_blocker(&about);
            assert!(!why.as_ref().is_some_and(|why| why.contains("same version")), "{why:?}");
            for link in [mode.link_compat() - 1, mode.link_compat() + 1] {
                let why = app.watch_blocker(&About { link, ..about.clone() }).unwrap();
                assert!(why.contains("1.2.3") && why.contains("same version"), "{why}");
            }
        }
    }

    #[test]
    fn a_partner_who_leaves_after_a_reset_ends_the_run() {
        use crate::ui::previews;
        let dir = tempfile::tempdir().unwrap();
        for left_first in [true, false] {
            let mut app = previews::app(dir.path(), true);
            previews::enter_room(&mut app, RoomMode::Pc, 0, true);
            let mut sharing = Sharing::shown(Default::default());
            sharing.running = true;
            app.sharing = Some(sharing);
            let lobby = app.lobby.as_mut().unwrap();
            (lobby.restart, lobby.same_session) = (true, true);
            // They can leave before or after the host's game has closed.
            if left_first {
                app.run = Some(previews::running(RoomMode::Pc));
            }
            app.on_server(podrace_proto::ServerMsg::PeerLeft);
            if left_first {
                app.run = None;
                app.ready_to_restart();
            }
            let lobby = app.lobby.as_ref().unwrap();
            assert!(!lobby.restart && !lobby.same_session && !lobby.ready);
            assert!(!app.sharing.as_ref().unwrap().running);
        }
    }

    fn app(dir: &std::path::Path, name: &str, server: &str) -> App {
        let dirs = crate::settings::Dirs { config: dir.join("config"), data: dir.join("data"), user: dir.join("data/User") };
        let var = |name| std::env::var_os(name).map(std::path::PathBuf::from);
        let settings = crate::settings::Settings {
            name: name.into(),
            server: server.into(),
            disc: var("PODRACE_DISC"),
            // The player's game writes its saves there.
            pc_game: var("PODRACE_PC_GAMES").map(|games| games.join(name)),
            fullscreen: false,
            pc_windowed: true,
            gc_mods: Vec::new(),
            ..Default::default()
        };
        let disc = settings.disc.as_deref().and_then(crate::disc::read_id);
        let install = crate::update::Install::Zip("/nowhere".into());
        let codes = crate::codes::Codes::load(&dirs);
        App::assemble(dirs, settings, codes, disc, install, std::sync::mpsc::channel(), Default::default())
    }

    /// One app plays and shares its runs, and another watches them in its own game, with the real games. The
    /// player's has to play by itself, so $PODRACE_EMU (with $PODRACE_DISC), or $PODRACE_WINE and
    /// $PODRACE_PC_RUNNER (with $PODRACE_PC_GAMES, a folder with a copy of the game for "player" and one for
    /// "watcher"), are scripts that make it. $PODRACE_LIVE_PARTS is how many games the player's run takes, and
    /// the apps' folders are in $PODRACE_LIVE_DIR.
    #[test]
    #[ignore = "manual test with the games"]
    fn a_run_is_watched_from_one_app_in_another() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let server = format!("ws://{}", listener.local_addr().unwrap());
        runtime.spawn(podrace_server::serve(listener));
        let dir = std::path::PathBuf::from(std::env::var_os("PODRACE_LIVE_DIR").unwrap());
        let parts: usize = std::env::var("PODRACE_LIVE_PARTS").unwrap().parse().unwrap();
        let mode = if std::env::var_os("PODRACE_PC_GAMES").is_some() { RoomMode::Pc } else { RoomMode::GameCube };
        let mut player = app(&dir.join("player"), "player", &server);
        let mut watcher = app(&dir.join("watcher"), "watcher", &server);
        (player.settings.play_pc, player.solo_fast_loads) = (mode == RoomMode::Pc, true);

        let began = std::time::Instant::now();
        let mut said = String::new();
        // How many of the run's games it has watched to the end.
        let mut turn = |player: &mut App, watcher: &mut App| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(began.elapsed().as_secs() < 400, "took too long: {said}");
            for app in [&mut *player, &mut *watcher] {
                while let Ok(event) = app.events_rx.try_recv() {
                    app.handle(event);
                }
                app.poll_pc_game();
                assert_eq!(app.error, None);
            }
            let watched = watcher.watching.as_ref().map_or(0, |w| w.part);
            player.drive_live();
            watcher.drive_live();
            let sharing = player.sharing.as_ref().unwrap();
            let shared = sharing.share.state();
            let watching = watcher.watching.as_ref();
            let viewed = watching.map(|w| (w.view.state(), w.part, w.playing(), w.ended.clone(), w.mismatch.clone()));
            let now = format!(
                "playing {} watched by {:?}, watching {:?}",
                sharing.running,
                shared.watchers.iter().map(|w| (&w.name, w.ready)).collect::<Vec<_>>(),
                viewed.as_ref().map(|(v, part, playing, ended, _)| (v.phase, v.ready, v.parts.len(), v.complete, *part, *playing, ended)),
            );
            if now != said {
                println!("{:6.1} {now}", began.elapsed().as_secs_f32());
                said = now;
            }
            assert_eq!(shared.error, None);
            if let Some((state, _, _, _, mismatch)) = &viewed {
                assert_eq!((&state.error, mismatch), (&None, &None));
            }
            watched
        };

        player.start_sharing(0);
        while player.sharing.as_ref().unwrap().share.state().code.is_empty() {
            turn(&mut player, &mut watcher);
        }
        let code = player.sharing.as_ref().unwrap().share.state().code;
        watcher.watch(code);
        while watcher.watching.as_ref().unwrap().view.state().about.is_none() {
            turn(&mut player, &mut watcher);
        }
        let about = watcher.watching.as_ref().unwrap().view.state().about.unwrap();
        assert_eq!(watcher.watch_blocker(&about), None);
        watcher.watching.as_ref().unwrap().view.ready(true);
        while !player.sharing.as_ref().unwrap().share.state().watchers.iter().any(|w| w.ready) {
            turn(&mut player, &mut watcher);
        }
        match mode {
            RoomMode::Pc => player.start_pc(false, false),
            RoomMode::GameCube => player.start_solo(),
        }
        let mut watched = 0;
        // Until it is in line for the next run.
        while watched < parts || watcher.watching.as_ref().unwrap().part > 0 {
            watched = watched.max(turn(&mut player, &mut watcher));
            assert!(!watcher.watching.as_ref().unwrap().closed);
        }
        assert_eq!(watched, parts);
        assert!(!player.sharing.as_ref().unwrap().running);
    }

    /// Two apps play in a room, and a third watches from its own game, through a reset by each player. The games
    /// play by themselves as in the test above, so the scripts have to start each reset and end the last game.
    /// $PODRACE_LIVE_REPAIRS is how many desyncs they cause, and $PODRACE_LIVE_SWAP swaps the GameCube ports.
    #[test]
    #[ignore = "manual test with the games"]
    fn a_rooms_runs_are_watched_through_resets() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let server = format!("ws://{}", listener.local_addr().unwrap());
        runtime.spawn(podrace_server::serve(listener));
        let dir = std::path::PathBuf::from(std::env::var_os("PODRACE_LIVE_DIR").unwrap());
        let parts: usize = std::env::var("PODRACE_LIVE_PARTS").unwrap().parse().unwrap();
        let mode = if std::env::var_os("PODRACE_PC_GAMES").is_some() { RoomMode::Pc } else { RoomMode::GameCube };
        let repairs = std::env::var("PODRACE_LIVE_REPAIRS").map_or(0, |n| n.parse().unwrap());
        let mut apps = ["host", "guest", "watcher"].map(|name| app(&dir.join(name), name, &server));

        let began = std::time::Instant::now();
        let (mut said, mut logged, mut repaired) = (String::new(), [0; 3], [0; 3]);
        // How many of the run's games were watched to the end.
        let mut watched = 0;
        let mut turn = |apps: &mut [App; 3], repaired: &mut [usize; 3]| -> usize {
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(began.elapsed().as_secs() < 600, "took too long: {said}");
            for ((app, logged), repaired) in apps.iter_mut().zip(&mut logged).zip(&mut *repaired) {
                while let Ok(event) = app.events_rx.try_recv() {
                    app.handle(event);
                }
                watched = app.watching.as_ref().map_or(0, |w| w.part).max(watched);
                app.drive_live();
                for line in &app.log[*logged..] {
                    println!("{:6.1} {}: {line}", began.elapsed().as_secs_f32(), app.settings.name);
                }
                *logged = app.log.len();
                assert_eq!(app.error, None, "{}", app.settings.name);
                if let Some(run) = &app.run {
                    assert_eq!(run.desync, None);
                    *repaired = run.repairs.len().max(*repaired);
                }
            }
            let shared = apps[0].sharing.as_ref().unwrap().share.state();
            assert_eq!(shared.error, None);
            let Some(w) = &apps[2].watching else { return watched };
            let state = w.view.state();
            assert_eq!((&state.error, &w.mismatch, w.closed), (&None, &None, false));
            let now = format!(
                "running {}, watching part {} of {}, playing {}, ended {:?}",
                apps[0].sharing.as_ref().unwrap().running,
                w.part,
                state.parts.len(),
                w.playing(),
                w.ended
            );
            if now != said {
                println!("{:6.1} {now}", began.elapsed().as_secs_f32());
                said = now;
            }
            watched
        };

        apps[0].settings.play_pc = mode == RoomMode::Pc;
        apps[0].start_sharing(0);
        apps[0].connect(mode, None);
        while apps[0].lobby.as_ref().unwrap().code.is_none() {
            turn(&mut apps, &mut repaired);
        }
        let room = apps[0].lobby.as_ref().unwrap().code.clone();
        apps[1].connect(mode, room);
        assert_eq!(apps[1].error, None);
        while apps[..2].iter().any(|app| app.lobby.as_ref().unwrap().peer.is_none())
            || !apps[1].log.iter().any(|l| l.contains("letting people watch"))
        {
            turn(&mut apps, &mut repaired);
        }
        let code = apps[0].sharing.as_ref().unwrap().share.state().code;
        apps[2].watch(code);
        while apps[2].watching.as_ref().unwrap().view.state().about.is_none() {
            turn(&mut apps, &mut repaired);
        }
        let about = apps[2].watching.as_ref().unwrap().view.state().about.unwrap();
        assert_eq!(apps[2].watch_blocker(&about), None);
        apps[2].watching.as_ref().unwrap().view.ready(true);
        while !apps[0].sharing.as_ref().unwrap().share.state().watchers.iter().any(|w| w.ready) {
            turn(&mut apps, &mut repaired);
        }
        let swapped = std::env::var_os("PODRACE_LIVE_SWAP").is_some();
        if swapped {
            apps[0].lobby.as_ref().unwrap().room.send(podrace_proto::ClientMsg::SetPlayerPorts { swapped });
            while apps[..2].iter().any(|app| !app.lobby.as_ref().unwrap().swapped) {
                turn(&mut apps, &mut repaired);
            }
        }
        for app in &mut apps[..2] {
            let lobby = app.lobby.as_mut().unwrap();
            lobby.ready = true;
            lobby.room.send(podrace_proto::ClientMsg::Ready { ready: true, swapped });
        }
        while !apps[0].lobby.as_ref().unwrap().peer.as_ref().unwrap().ready {
            turn(&mut apps, &mut repaired);
        }
        apps[0].start_room_run();
        // Until it is in line for the next run.
        while turn(&mut apps, &mut repaired) < parts || apps[2].watching.as_ref().unwrap().part > 0 {}
        assert_eq!((turn(&mut apps, &mut repaired), repaired), (parts, [repairs, repairs, 0]));
        assert!(!apps[0].sharing.as_ref().unwrap().running);
        assert!(apps[1].log.iter().any(|l| l == "host: Watching this run live: watcher."), "{:?}", &apps[1].log[..]);
    }
}
