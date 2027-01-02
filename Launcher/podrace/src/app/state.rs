//! `App`: everything the window shows and does, and how it starts.

use crate::attempts::RunKey;
use crate::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Play,
    Mods,
    Replays,
    Settings,
    Controls,
    /// The release notes. Not in the menu: the version in the sidebar opens it.
    News,
}

/// The replay whose splits are open.
pub(crate) struct StartFrom {
    pub(crate) key: RunKey,
    /// The chapter whose rooms are open.
    pub(crate) chapter: Option<usize>,
    pub(crate) rooms: Vec<replays::RoomSplit>,
    /// How long each room took, in milliseconds.
    pub(crate) room_times: Vec<u32>,
    pub(crate) time_text: String,
}

/// A replay being played unseen (checks.rs).
pub(crate) struct RunningCheck {
    pub(crate) path: std::path::PathBuf,
    pub(crate) fraction: f32,
    /// Stops when it's dropped.
    pub(crate) _checker: game::Checker,
}

pub(crate) struct CombinePicker {
    pub(crate) platform: combined_runs::Platform,
    pub(crate) selected: Vec<std::path::PathBuf>,
    pub(crate) title: String,
    pub(crate) preview: Option<Result<combined_runs::Manifest, String>>,
}

/// The mods for one version of the game, and what the player is doing with them on the Mods page.
#[derive(Default)]
pub(crate) struct ModList {
    /// Those in this Podrace and those the player added. None until something needs them (`load_mods`).
    pub(crate) found: Option<Result<Vec<mods::Mod>, String>>,
    /// Files among them that can't be used.
    pub(crate) broken: Vec<mod_files::Broken>,
    /// A mod's file that the player picked, until they say whether to add it.
    pub(crate) adding: Option<mod_files::Package>,
    /// The added mod whose Remove button was clicked, until they say whether to.
    pub(crate) removing: Option<std::path::PathBuf>,
    /// The ids of those whose options are open.
    pub(crate) open: std::collections::BTreeSet<String>,
}

pub(crate) struct App {
    pub(crate) dirs: Dirs,
    pub(crate) settings: Settings,
    /// The settings as last saved, to save again when they change.
    pub(crate) saved: Settings,
    pub(crate) codes: Codes,
    /// The codes as they were last saved, as `saved` is for the settings.
    pub(crate) codes_saved: Codes,
    /// The last save of the settings, and of the codes, couldn't be written: the next one tries again.
    pub(crate) unsaved: [bool; 2],
    pub(crate) page: Page,
    /// The guided setup of the GameCube version and the PC version.
    pub(crate) setup: [ui::Setup; 2],
    pub(crate) gc_mods: ModList,
    pub(crate) pc_mods: ModList,
    /// The code open in the editor.
    pub(crate) code_open: Option<usize>,
    /// Codes being pasted in, while that box is open.
    pub(crate) paste: Option<String>,
    pub(crate) events_tx: Sender<Event>,
    pub(crate) events_rx: Receiver<Event>,
    pub(crate) wake: Arc<dyn Fn() + Send + Sync>,
    /// The file dialog that's open, on Linux.
    pub(crate) asked: Option<ui::Asked>,
    pub(crate) disc_id: Option<DiscId>,
    pub(crate) join_code: String,
    pub(crate) host_here: bool,
    pub(crate) hosted: Option<tokio::runtime::Runtime>,
    pub(crate) lobby: Option<Lobby>,
    pub(crate) room_generation: u64,
    pub(crate) run_generation: u64,
    pub(crate) run: Option<Run>,
    pub(crate) pending_signals: Vec<serde_json::Value>,
    pub(crate) log: room_log::Log,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
    /// How the last run ended, until the next one starts.
    pub(crate) ended: Option<Ending>,
    /// The options of a room's run are open.
    pub(crate) room_options: bool,
    /// Podrace Dolphin, while its window is open.
    pub(crate) dolphin: Option<std::process::Child>,
    /// The saved replays, newest first, once the Replays page has read them.
    pub(crate) replays: Option<Vec<replays::Replay>>,
    /// The recordings that are only on an SD card. They're in `replays` too.
    pub(crate) only_on_cards: Vec<console_replays::Run>,
    /// How many recordings on the cards couldn't be read.
    pub(crate) unreadable_on_cards: usize,
    pub(crate) cards: Vec<sd_cards::Card>,
    /// The guide to recording on a Wii is open, and the card and the way of recording picked in it.
    pub(crate) wii_guide: bool,
    pub(crate) card_picked: Option<std::path::PathBuf>,
    pub(crate) wii_way: Option<sd_cards::Way>,
    /// The recordings that Podrace has tried to copy by itself since it opened, by id.
    pub(crate) copy_tried: std::collections::HashSet<String>,
    pub(crate) installing_recorder: bool,
    pub(crate) gc_combined: Vec<combined_runs::CombinedRun>,
    pub(crate) gc_suggestions: Vec<combined_runs::SuggestedChain>,
    pub(crate) replays_loading: bool,
    pub(crate) replays_generation: u64,
    /// The SD cards as `cards` was read from them, to notice a card put in or taken out.
    pub(crate) last_sd_signature: Option<u64>,
    pub(crate) sd_checked_at: Option<std::time::Instant>,
    pub(crate) sd_checking: bool,
    pub(crate) console_copy: Option<std::thread::JoinHandle<()>>,
    pub(crate) playback: Option<Playback>,
    /// Saved PC replays, newest first, once the PC Replays tab has read them.
    pub(crate) pc_replays: Option<Vec<pc_replays::PcReplay>>,
    pub(crate) pc_combined: Vec<combined_runs::CombinedRun>,
    pub(crate) pc_suggestions: Vec<combined_runs::SuggestedChain>,
    pub(crate) pc_replays_loading: bool,
    pub(crate) pc_replays_generation: u64,
    /// Stopped games whose recordings are still being validated and registered.
    pub(crate) pc_replay_finalizers: std::collections::HashMap<std::path::PathBuf, std::thread::JoinHandle<()>>,
    pub(crate) old_pc_replays: Option<pc_replays::OldOnes>,
    pub(crate) pc_playback: Option<PcPlayback>,
    /// Active multi-segment `.podrace-run` playback sequence.
    pub(crate) combined_playback: Option<CombinedPlayback>,
    /// Plays PC recordings unseen, for jumps.
    pub(crate) pc_preparer: pc_watch::Preparer,
    /// The generation of the list that it has looked at for what someone may open next.
    pub(crate) pc_ahead: Option<u64>,
    /// When the solo PC run being played was started, across its resets.
    pub(crate) pc_session: u64,
    /// The next run continues the last one from the Free Play save (run_starts.rs).
    pub(crate) continues: bool,
    /// The next replays are practice. Not saved, so that it isn't still on for a run another day.
    pub(crate) practice: bool,
    /// Auto-detected save-and-reset chains dismissed by the player this session.
    pub(crate) dismissed_suggestions: std::collections::HashSet<Vec<String>>,
    /// Inline combiner panel for manually assembling a `.podrace-run`.
    pub(crate) combine_picker: Option<CombinePicker>,
    /// Combined run whose unified Rooms list is expanded.
    pub(crate) open_combined_rooms: Option<std::path::PathBuf>,
    /// The runs played here are for others to watch live.
    pub(crate) sharing: Option<live_watch::Sharing>,
    /// Someone else's run, being watched live.
    pub(crate) watching: Option<live_watch::Watching>,
    /// The code typed to watch one, and how many seconds behind others are kept here.
    pub(crate) watch_code: String,
    pub(crate) watch_delay: u32,
    pub(crate) solo: Option<Solo>,
    /// Skip disc timing for solo runs (off by default, not saved).
    pub(crate) solo_fast_loads: bool,
    /// The replay waiting on a second click of Delete.
    pub(crate) confirm_delete: Option<RunKey>,
    /// The PC replay whose own game states the player is asked to trust.
    pub(crate) confirm_states: Option<RunKey>,
    pub(crate) start_from: Option<StartFrom>,
    /// The run to go to on the Replays page.
    pub(crate) show_replay: Option<RunKey>,
    /// The best time of each chapter in the saved replays.
    pub(crate) best: std::collections::HashMap<BestOf, runs::Best>,
    pub(crate) check: Option<RunningCheck>,
    /// The replays to check once nothing else runs, next one first.
    pub(crate) to_check: std::collections::VecDeque<std::path::PathBuf>,
    /// The ones among them nobody asked for: they play unseen so that jumps are quick from the start.
    pub(crate) unasked: std::collections::HashSet<std::path::PathBuf>,
    /// The last solo run that was recorded, and the states it was recorded with, until the recording has its own.
    pub(crate) recorded_states: Option<(std::path::PathBuf, std::sync::Arc<crate::memory_file::MemoryFile>)>,
    /// The run whose card asks how sharp its video should be.
    pub(crate) confirm_video: Option<RunKey>,
    /// What of that run the video is to have.
    pub(crate) video_part: VideoPart,
    pub(crate) video: Option<Filming>,
    /// The one that waits for the player, as its drive has little room.
    pub(crate) video_tight: Option<TightVideo>,
    /// Counts the videos, so that an answer for one that was stopped isn't taken for the next.
    pub(crate) video_number: u64,
    pub(crate) video_saved: Option<SavedVideo>,
    pub(crate) replay_filters: [ui::ReplayFilter; 2],
    pub(crate) replays_shown: Option<ui::ReplaysShown>,
    /// Folded resets and practice that the player opened, by their newest one.
    pub(crate) open_folds: std::collections::HashSet<RunKey>,
    /// How this copy was installed, so how it updates.
    pub(crate) install: update::Install,
    /// This program, as it was started (an update moves the running file aside).
    pub(crate) exe: Option<std::path::PathBuf>,
    /// A newer release: downloading, ready, or to download by hand.
    pub(crate) update: Option<update::Status>,
    pub(crate) news: ui::News,
    pub(crate) settings_tab: ui::SettingsTab,
    /// The GameCube adapter, as last read (the Controls page reads it every few seconds).
    pub(crate) adapter: Option<adapter::Status>,
    pub(crate) adapter_read_at: Option<std::time::Instant>,
    pub(crate) adapter_reading: bool,
    /// A rate change is waiting on Windows.
    pub(crate) adapter_applying: bool,
    /// The rate picked on the Controls page, until it's applied.
    pub(crate) adapter_choice: Option<u32>,
    /// Ask whether to share shaders: set after a run while the setting has never been chosen.
    pub(crate) ask_share_shaders: bool,
    /// Where Podrace can put shortcuts to itself: only for a release on Linux.
    pub(crate) shortcuts: Option<crate::shortcuts::Shortcuts>,
    /// The offer to add them also puts one on the desktop.
    pub(crate) desktop_too: bool,
    /// The GameCube input waiting for a key press on the Controls page (its GCPadNew.ini key).
    pub(crate) binding: Option<&'static str>,
    /// The port the Controls page shows.
    pub(crate) controls_port: u8,
    /// The PC install as last checked, and the path it was checked at.
    pub(crate) pc_check: Option<(std::path::PathBuf, Result<pc::Install, pc::InstallError>)>,
    /// Finds what runs the PC game. Previews have one that isn't there.
    pub(crate) pc_runner: fn() -> Result<std::path::PathBuf, String>,
    /// Setting up Wine and starting the PC game.
    pub(crate) pc_starting: bool,
    /// The PC game, while it runs.
    pub(crate) pc_game: Option<pc::SoloGame>,
    /// Reads the controllers while the PC page shows its controls.
    pub(crate) pc_pads: Option<pc_pads::Watcher>,
    /// What the games say each player holds, and the window that shows it.
    pub(crate) inputs: Option<input_window::Inputs>,
    /// The Controls page's drawings of it, made when first shown, and how they move.
    pub(crate) input_preview: Option<(pad_art::Art, input_window::Moving)>,
    /// The PC action waiting for a key or button.
    pub(crate) pc_binding: Option<ui::PcBinding>,
    /// The stick calibration under way.
    pub(crate) pc_rolling: Option<pc_stick::Rolling>,
    /// Reads the sticks while the GameCube game's Controls page is shown.
    pub(crate) gc_sticks: Option<pc_pads::Watcher<gc_sticks::Seen>>,
    pub(crate) gc_rolling: Option<pc_stick::Rolling>,
    /// The GameCube game's sticks were drawn this frame.
    pub(crate) gc_sticks_shown: bool,
    /// The PC controls were drawn this frame.
    pub(crate) pc_controls_shown: bool,
    /// Linux setup checks and common-prefix game folder discovery for the PC tab.
    pub(crate) pc_linux: Option<pc_linux::Monitor>,
    /// The Wine that Podrace keeps for the PC game. None until the PC page is first shown.
    pub(crate) own_wine: Option<pc::own_wine::Status>,
    /// The other one, for a game on Wayland. None until the player turns that on.
    pub(crate) wayland_wine: Option<pc::own_wine::Status>,
    /// Keeps Wine running for the next PC game (pc/held.rs).
    pub(crate) held_wine: Option<pc::held::Held>,
    /// When the player last did something here, for that.
    pub(crate) player_seen: std::time::Instant,
    /// While the ones from before share their files with their prefixes.
    pub(crate) wine_sharing: Option<pc::own_wine::Sharing>,
    /// Builds the GameCube game's shaders ahead of the first run.
    pub(crate) shader_prep: Option<shader_prep::Prep>,
    /// What they were last built for since Podrace opened.
    pub(crate) shaders_built: Option<shader_prep::Key>,
    /// Whether this run of Podrace has already fetched the shared GameCube shader lists.
    pub(crate) shaders_fetched: bool,
    pub(crate) opened: std::time::Instant,
}

impl App {
    /// Saves the settings if they changed here since they were last saved. A Podrace from before profile.rs, or
    /// one where files can't be locked, may have saved since, and writing everything again would undo that.
    pub(crate) fn save_settings(&mut self) {
        if self.settings != self.saved || self.unsaved[0] {
            self.unsaved[0] = !self.settings.save(&self.dirs);
            self.saved = self.settings.clone();
        }
    }

    /// As `save_settings`, for the Gecko codes.
    pub(crate) fn save_codes(&mut self) {
        if self.codes != self.codes_saved || self.unsaved[1] {
            self.unsaved[1] = !self.codes.save(&self.dirs);
            self.codes_saved = self.codes.clone();
        }
    }

    pub(crate) fn new(cc: &eframe::CreationContext<'_>, dirs: Dirs) -> Self {
        ui::style(&cc.egui_ctx);
        let mut settings = Settings::load(&dirs);
        if settings.recordings_key.is_empty() {
            settings.recordings_key = crate::kept::new_key();
            settings.save(&dirs);
        }
        let codes = Codes::load(&dirs);
        let _ = controls::ensure_defaults(&dirs.user);
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let disc_id = settings.disc.as_deref().and_then(disc::read_id);
        // First: `install` looks for files that an update which was cut off may have moved aside.
        let recovered = update::recover_cut_off();
        let install = update::install();
        // It deletes old files, which the next try may still need.
        if recovered.is_ok() {
            update::clean_up(&install, &update_downloads(&dirs));
        }
        let mut app =
            Self::assemble(dirs, settings, codes, disc_id, install, (events_tx, events_rx), ctx);
        app.maybe_fetch_shaders();
        if !matches!(app.install, update::Install::Manual(_)) {
            app.shortcuts = app.exe.as_deref().and_then(crate::shortcuts::Shortcuts::find);
        }
        if let Some(shortcuts) = &app.shortcuts {
            shortcuts.follow();
        }
        pc::own_wine::clean_up(&app.dirs.data, app.settings.pc_wayland);
        app.wine_sharing = pc::own_wine::share(&app.dirs.data);
        app.finish_left_pc_replays();
        app.old_pc_replays = Some(pc_replays::OldOnes::pack(&app.dirs.data));
        jump_files::clean_up(&app.dirs);
        let (data, key) = (app.dirs.data.clone(), crate::kept::key(&app.settings.recordings_key));
        std::thread::spawn(move || {
            checks::take_in_old(&replays::root(&data), &key);
            game::clean_up_folders();
            video::clean_up(&data);
            video_ring::clean_up();
        });
        match recovered {
            Ok(true) => app.notice = Some("The last update was interrupted, so Podrace went back to the version before it.".into()),
            Ok(false) => {}
            Err(why) => app.error = Some(format!("The last update was interrupted. {why}.")),
        }
        update::keep_answers(app.dirs.data.join("github"));
        if app.settings.check_updates {
            app.check_for_update(&cc.egui_ctx, UPDATE_RETRIES);
            app.load_news();
        }
        app
    }

    /// The app at rest on the Play page, with nothing started: `new` and the page previews.
    pub(crate) fn assemble(
        dirs: Dirs,
        settings: Settings,
        codes: Codes,
        disc_id: Option<DiscId>,
        install: update::Install,
        (events_tx, events_rx): (Sender<Event>, Receiver<Event>),
        ctx: egui::Context,
    ) -> Self {
        Self {
            dirs,
            saved: settings.clone(),
            settings,
            codes_saved: codes.clone(),
            unsaved: [false; 2],
            codes,
            page: Page::Play,
            setup: Default::default(),
            gc_mods: ModList::default(),
            pc_mods: ModList::default(),
            code_open: None,
            paste: None,
            events_tx,
            events_rx,
            wake: Arc::new(move || ctx.request_repaint()),
            asked: None,
            disc_id,
            join_code: String::new(),
            host_here: false,
            hosted: None,
            lobby: None,
            room_generation: 0,
            run_generation: 0,
            run: None,
            pending_signals: Vec::new(),
            log: Default::default(),
            error: None,
            notice: None,
            ended: None,
            room_options: false,
            dolphin: None,
            replays: None,
            only_on_cards: Vec::new(),
            unreadable_on_cards: 0,
            cards: Vec::new(),
            wii_guide: false,
            card_picked: None,
            wii_way: None,
            copy_tried: Default::default(),
            installing_recorder: false,
            gc_combined: Vec::new(),
            gc_suggestions: Vec::new(),
            replays_loading: false,
            replays_generation: 0,
            last_sd_signature: None,
            sd_checked_at: None,
            sd_checking: false,
            console_copy: None,
            playback: None,
            pc_replays: None,
            pc_combined: Vec::new(),
            pc_suggestions: Vec::new(),
            pc_replays_loading: false,
            pc_replays_generation: 0,
            pc_replay_finalizers: Default::default(),
            old_pc_replays: None,
            pc_playback: None,
            combined_playback: None,
            pc_preparer: Default::default(),
            pc_ahead: None,
            pc_session: 0,
            continues: false,
            practice: false,
            dismissed_suggestions: Default::default(),
            combine_picker: None,
            open_combined_rooms: None,
            sharing: None,
            watching: None,
            watch_code: String::new(),
            watch_delay: 0,
            solo: None,
            solo_fast_loads: false,
            confirm_delete: None,
            confirm_states: None,
            start_from: None,
            show_replay: None,
            best: Default::default(),
            check: None,
            to_check: Default::default(),
            unasked: Default::default(),
            recorded_states: None,
            confirm_video: None,
            video_part: VideoPart::All,
            video: None,
            video_tight: None,
            video_number: 0,
            video_saved: None,
            replay_filters: Default::default(),
            replays_shown: None,
            open_folds: Default::default(),
            install,
            exe: std::env::current_exe().ok(),
            update: None,
            news: Default::default(),
            settings_tab: Default::default(),
            adapter: None,
            adapter_read_at: None,
            adapter_reading: false,
            adapter_applying: false,
            adapter_choice: None,
            ask_share_shaders: false,
            shortcuts: None,
            desktop_too: true,
            binding: None,
            controls_port: 1,
            pc_check: None,
            pc_runner: pc::find_runner,
            pc_starting: false,
            pc_game: None,
            pc_pads: None,
            inputs: input_window::Inputs::listen(),
            input_preview: Default::default(),
            pc_binding: None,
            pc_rolling: None,
            gc_sticks: None,
            gc_rolling: None,
            gc_sticks_shown: false,
            pc_controls_shown: false,
            pc_linux: None,
            own_wine: None,
            wayland_wine: None,
            held_wine: None,
            player_seen: std::time::Instant::now(),
            wine_sharing: None,
            shader_prep: None,
            shaders_built: None,
            shaders_fetched: false,
            opened: std::time::Instant::now(),
        }
    }

    /// Fetches shared GameCube shader lists once per run, only when GameCube is picked with a valid disc.
    pub(crate) fn maybe_fetch_shaders(&mut self) {
        self.maybe_fetch_shaders_with(spawn_shader_fetch);
    }

    pub(crate) fn maybe_fetch_shaders_with(
        &mut self,
        fetch: impl FnOnce(&std::path::Path, Sender<Event>, Arc<dyn Fn() + Send + Sync>),
    ) {
        if self.shaders_fetched
            || self.settings.play_pc
            || self.settings.disc.is_none()
            || !self.disc_id.as_ref().is_some_and(|id| id.game == disc::LSW1)
        {
            return;
        }
        self.shaders_fetched = true;
        fetch(&self.dirs.data, self.events_tx.clone(), self.wake.clone());
    }

    /// Whether anything runs that a check would slow down.
    pub(crate) fn busy(&mut self) -> bool {
        self.lobby.is_some() || self.video.is_some() || self.in_game()
    }

    pub(crate) fn in_game(&mut self) -> bool {
        let dolphin = self.dolphin.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)));
        dolphin
            || self.run.is_some()
            || self.solo.is_some()
            || self.playback.is_some()
            || self.pc_playback.is_some()
            || self.watching.is_some()
            || self.pc_game.is_some()
            || self.pc_starting
    }
}

fn spawn_shader_fetch(
    data: &std::path::Path,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let data = data.to_path_buf();
    std::thread::spawn(move || {
        if shaders::fetch(&data) {
            let _ = events.send(Event::ShadersFetched);
            wake();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(dir: &std::path::Path, play_pc: bool, disc: Option<(&str, &str)>) -> App {
        let dirs = Dirs {
            config: dir.join("config"),
            data: dir.join("data"),
            user: dir.join("data/User"),
        };
        let mut settings = Settings { play_pc, ..Settings::default() };
        let disc_id = disc.map(|(path, game)| {
            settings.disc = Some(path.into());
            DiscId { game: game.into(), revision: 1 }
        });
        App::assemble(
            dirs,
            settings,
            Codes::default(),
            disc_id,
            update::Install::Zip(dir.join("podrace")),
            std::sync::mpsc::channel(),
            egui::Context::default(),
        )
    }

    #[test]
    fn shader_lists_fetch_only_for_gamecube_with_a_disc_and_once_per_run() {
        let dir = tempfile::tempdir().unwrap();

        // PC only (even with a GameCube disc configured): never fetches until switched to GameCube.
        let mut app = test_app(dir.path(), true, Some(("/games/lsw.rvz", disc::LSW1)));
        let mut fetches = 0;
        app.maybe_fetch_shaders_with(|_, _, _| fetches += 1);
        assert_eq!(fetches, 0);

        // Switching to GameCube fetches once, and switching back and forth never fetches again.
        app.settings.play_pc = false;
        app.maybe_fetch_shaders_with(|_, _, _| fetches += 1);
        assert_eq!(fetches, 1);
        app.settings.play_pc = true;
        app.maybe_fetch_shaders_with(|_, _, _| fetches += 1);
        app.settings.play_pc = false;
        app.maybe_fetch_shaders_with(|_, _, _| fetches += 1);
        assert_eq!(fetches, 1);

        // GameCube picked without a disc, or with the wrong disc: waits until a valid disc is set up.
        let mut app = test_app(dir.path(), false, None);
        let mut fetches = 0;
        app.maybe_fetch_shaders_with(|_, _, _| fetches += 1);
        assert_eq!(fetches, 0);
        app.settings.disc = Some("/games/other.iso".into());
        app.disc_id = Some(DiscId { game: "GALE01".into(), revision: 0 });
        app.maybe_fetch_shaders_with(|_, _, _| fetches += 1);
        assert_eq!(fetches, 0);
        app.settings.disc = Some("/games/lsw.rvz".into());
        app.disc_id = Some(DiscId { game: disc::LSW1.into(), revision: 1 });
        app.maybe_fetch_shaders_with(|_, _, _| fetches += 1);
        assert_eq!(fetches, 1);
        app.maybe_fetch_shaders_with(|_, _, _| fetches += 1);
        assert_eq!(fetches, 1);
    }
}
