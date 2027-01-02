//! Watching someone else's run live.

use crate::*;

impl App {
    /// Plays PC recordings from their saves in a folder of their own. `trusted`: the player lets the files' own
    /// game states in, though this PC may not have made them. `view`: the first and the last of the run's frames to
    /// show, for one attempt of several.
    pub(crate) fn watch_pc(
        &mut self,
        source: pc_watch::Source,
        title: String,
        trusted: bool,
        from: pc_watch::Place,
        view: Option<(u32, u32)>,
    ) {
        self.error = None;
        self.notice = None;
        if self.run.is_some() || self.lobby.is_some() {
            self.error = Some("Leave the room to watch a replay.".into());
            return;
        }
        if self.solo.is_some() || self.pc_starting || self.pc_game.is_some() {
            self.error = Some("Close the game first to watch a replay.".into());
            return;
        }
        if self.playback.is_some() || self.pc_playback.is_some() {
            return;
        }
        if self.watching.is_some() {
            self.error = Some("Stop watching the live run first.".into());
            return;
        }
        self.load_mods(RoomMode::Pc);
        let setup = match self.pc_setup() {
            Some(Ok(setup)) => setup,
            Some(Err(why)) => {
                self.error = Some(why);
                return;
            }
            None => {
                self.error = Some("Choose your PC game folder on Play first.".into());
                return;
            }
        };
        let log = self.dirs.data.join("pc-replay.log");
        if let Some(why) = pc::launch_blocker(&pc::prefix(&self.dirs.data), &setup.install, &log) {
            self.error = Some(why);
            return;
        }
        let path = match &source {
            pc_watch::Source::Files(paths) => paths.first().cloned().unwrap_or_default(),
            pc_watch::Source::Archive(path) => path.clone(),
        };
        self.pc_pack.pause();
        self.pc_playback = Some(PcPlayback { path, title, trusted, status: "starting".into(), ..Default::default() });
        self.start_watching(setup, move |setup| pc_watch::Run::open(setup, &source, trusted, from, view).map(Box::new));
    }

    pub(crate) fn start_watching(
        &self,
        setup: pc_watch::Setup,
        open: impl FnOnce(&pc_watch::Setup) -> Result<Box<pc_watch::Run>, String> + Send + 'static,
    ) {
        let (events, wake) = (self.events_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let started = open(&setup)
                .and_then(|run| run.start(&setup, events.clone(), wake.clone()).map(|game| (run, game)));
            let _ = events.send(Event::PcReplayStarted(started));
            wake();
        });
    }
}
