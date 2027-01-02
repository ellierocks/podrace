//! Updates and what's new: looking for them, and putting one in place when Podrace closes.

use crate::*;

pub(crate) fn update_downloads(dirs: &Dirs) -> std::path::PathBuf {
    dirs.data.join("Updates")
}

/// The waits between the tries of the check at startup. They end soon, so that a download never
/// starts in the middle of a run.
pub(crate) const UPDATE_RETRIES: &[std::time::Duration] =
    &[std::time::Duration::from_secs(5), std::time::Duration::from_secs(20)];

/// Asks GitHub for a newer release on a thread of its own, and downloads it if this install can
/// take it. Reports each step as an Event::Update.
pub(crate) fn check_for_update(
    install: &update::Install,
    dirs: &Dirs,
    beta: bool,
    waits: &'static [std::time::Duration],
    events: Sender<Event>,
    ctx: egui::Context,
) {
    let install = install.clone();
    let downloads = update_downloads(dirs);
    std::thread::spawn(move || {
        let send = |status| {
            let _ = events.send(Event::Update(status));
            ctx.request_repaint();
        };
        // PODRACE_UPDATE_TEST_FROM=0.1.0: check as that version, to test an update.
        let current = std::env::var("PODRACE_UPDATE_TEST_FROM").unwrap_or_else(|_| VERSION.into());
        let release = match update::retry(waits, std::thread::sleep, || update::check(&install, &current, beta)) {
            Ok(Some(release)) => release,
            Ok(None) => {
                // Part of a version that came in some other way.
                let _ = std::fs::remove_dir_all(&downloads);
                return send(update::Status::UpToDate);
            }
            Err(e) => {
                eprintln!("Podrace: {e}");
                return send(update::Status::CheckFailed(e));
            }
        };
        if let update::Install::Manual(why) = &install {
            eprintln!(
                "Podrace {} is out; this copy can't update itself: {why}",
                release.version
            );
            send(update::Status::Manual(release));
            return;
        }
        match update::download(&install, &release, &downloads, || {
            send(update::Status::Downloading(release.version.clone()));
        }) {
            Ok(ready) => send(update::Status::Ready(ready)),
            Err(e) => {
                eprintln!("Podrace: {e}");
                send(update::Status::Manual(release));
            }
        }
    });
}

impl App {
    /// Whether asking GitHub again makes sense: no check, download or finished download would be lost.
    pub(crate) fn can_check_for_update(&self) -> bool {
        use update::Status::{Checking, Downloading, Ready};
        !matches!(self.update, Some(Checking | Downloading(_) | Ready(_)))
    }

    /// Looks for a newer release, trying again after each of `waits` while GitHub doesn't answer.
    pub(crate) fn check_for_update(&mut self, ctx: &egui::Context, waits: &'static [std::time::Duration]) {
        self.update = Some(update::Status::Checking);
        let (beta, events) = (self.settings.beta_updates, self.events_tx.clone());
        check_for_update(&self.install, &self.dirs, beta, waits, events, ctx.clone());
    }

    /// What is known of the Wine of this kind.
    fn wine_of(&mut self, kind: pc::own_wine::Kind) -> &mut Option<pc::own_wine::Status> {
        if kind == pc::own_wine::Kind::usual() { &mut self.own_wine } else { &mut self.wayland_wine }
    }

    /// Looks for a newer version of the Wine that Podrace keeps, and downloads it. Without one of its own yet, or
    /// with `asked`, also when updates are off.
    pub(crate) fn update_own_wine(&mut self, asked: bool) {
        use pc::own_wine::{self, Kind, Status};
        if !asked && !self.settings.check_updates && own_wine::kept() && self.own_wine.is_none() {
            let have = own_wine::current(&self.dirs.data, Kind::usual()).map(|(version, _)| version);
            self.own_wine = Some(have.map_or_else(|| Status::Failed("updates are off".into()), Status::Current));
            return;
        }
        self.get_wine(Kind::usual());
    }

    /// Gets the Wine for a game on Wayland, once that is on. `again` is after it failed.
    pub(crate) fn get_wayland_wine(&mut self, again: bool) {
        if self.settings.pc_wayland && pc::wayland::offered() && (again || self.wayland_wine.is_none()) {
            self.get_wine(pc::own_wine::Kind::Wayland);
        }
    }

    fn get_wine(&mut self, kind: pc::own_wine::Kind) {
        use pc::own_wine::{self, Status};
        if !own_wine::kept() || self.wine_of(kind).as_ref().is_some_and(|s| s.doing().is_some()) {
            return;
        }
        *self.wine_of(kind) = Some(Status::Checking);
        let (data, events, wake) = (self.dirs.data.clone(), self.events_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let send = |status| {
                let _ = events.send(Event::OwnWine(kind, status));
                wake();
            };
            send(own_wine::look(&data, kind, UPDATE_RETRIES, send).unwrap_or_else(Status::Failed));
        });
    }

    pub(crate) fn own_wine_status(&mut self, kind: pc::own_wine::Kind, status: pc::own_wine::Status) {
        use pc::own_wine::{Kind, Status};
        if let Status::Failed(why) = &status {
            eprintln!("Podrace: {why}");
            self.log.push(format!("Podrace's own Wine: {why}"));
        }
        let was = self.wine_of(kind).replace(status);
        if kind == Kind::usual() && matches!((was, &self.own_wine), (Some(Status::SettingUp(_)), Some(Status::Current(_)))) {
            // They ran in the one before, and what the system lacks may not matter now.
            (self.pc_pads, self.pc_linux) = (None, None);
        }
    }

    /// Keeps Wine running in the prefix of the next PC game, while one may be started soon and the player chose it.
    pub(crate) fn hold_wine(&mut self, ctx: &egui::Context) {
        if !pc::WINE {
            return;
        }
        let now = std::time::Instant::now();
        // In a room the other player may be the one to start.
        if ctx.input(|i| !i.events.is_empty()) || self.in_game() || self.lobby.is_some() {
            self.player_seen = now;
        }
        // While the window closes, an update may be replacing the runner.
        let (in_front, closing) = ctx.input(|i| (i.focused, i.viewport().close_requested()));
        let left = pc::held::time_left(self.player_seen, now, in_front).filter(|_| !closing);
        let Some(prefix) = left.and_then(|_| self.prefix_to_hold()) else {
            self.held_wine = None;
            return;
        };
        let fits = self.held_wine.as_mut().is_some_and(|held| held.is_in(&prefix) && !held.stale_by(now));
        // Another program that is in there keeps Wine up as it is.
        let others = self.in_game() || self.video.is_some() || self.pc_pads.is_some() || self.pc_preparer.busy();
        if !fits && !others {
            self.held_wine = None;
            self.held_wine = Some(pc::held::Held::start(&prefix));
        }
        if let Some(left) = left {
            ctx.request_repaint_after(left);
        }
    }

    /// The prefix that the PC game would start in, if it can and nothing is being done to its Wine.
    fn prefix_to_hold(&mut self) -> Option<std::path::PathBuf> {
        if !self.settings.pc_hold_wine || !self.settings.play_pc || !matches!(self.pc_install(), Some(Ok(_))) {
            return None;
        }
        // None before the first look.
        let settled = self.own_wine.as_ref().is_some_and(|s| s.doing().is_none())
            && self.wayland_wine.as_ref().is_none_or(|s| s.doing().is_none())
            && self.wine_sharing.as_ref().is_none_or(|s| !s.working());
        let prefix = pc::game_prefix(&self.dirs.data, &self.settings.pc_display());
        (settled && pc::held::can_hold(&prefix)).then_some(prefix)
    }

    /// What the PC game that starts now in this prefix has of the Wine there. After a reset (`again`) it goes on with
    /// the controllers as they were.
    pub(crate) fn wine_for_game(&mut self, prefix: &std::path::Path, again: bool) -> pc::held::ForGame {
        // Those that play replays unseen would keep an older one up.
        self.pc_preparer.pause();
        let stale = self.held_wine.take_if(|held| !again && (held.stale() || !held.up())).is_some();
        // What films the game or draws on it can keep DXVK from working, and wasn't there for the check.
        let display = self.settings.pc_display();
        let alone = !display.obs_capture && !display.mangosplit;
        let dxvk_passed = alone && self.held_wine.as_ref().is_some_and(|held| held.dxvk_passed(prefix));
        pc::held::ForGame { stale, dxvk_passed }
    }

    /// After a PC game that ended with this code: one that failed may have lost the graphics driver.
    pub(crate) fn check_dxvk_again(&mut self, code: Option<i32>) {
        if matches!(code, None | Some(pc::START_FAILED | pc::CRASH_CODE)) {
            self.held_wine = None;
        }
    }

    /// Sets up what was downloaded. Not while a game is open: that takes a few busy seconds.
    pub(crate) fn set_up_own_wine(&mut self) {
        use pc::own_wine::{self, Kind, Status};
        if self.busy_for_update() {
            return;
        }
        for kind in [Kind::Proton, Kind::Wayland] {
            let Some(Status::Downloaded(build)) = self.wine_of(kind).clone() else { continue };
            *self.wine_of(kind) = Some(Status::SettingUp(build.version.clone()));
            let (data, events, wake) = (self.dirs.data.clone(), self.events_tx.clone(), self.wake.clone());
            std::thread::spawn(move || {
                let log = data.join("pc-wineboot.log");
                let status = own_wine::set_up(&data, kind, &build, &log).unwrap_or_else(Status::Failed);
                let _ = events.send(Event::OwnWine(kind, status));
                wake();
            });
        }
    }

    /// Reads the release notes from GitHub, on a thread of its own.
    pub(crate) fn load_news(&mut self) {
        if std::mem::replace(&mut self.news.loading, true) {
            return;
        }
        self.news.tried_at = Some(std::time::Instant::now());
        let (events, wake, first) = (self.events_tx.clone(), self.wake.clone(), self.news.found.is_none());
        std::thread::spawn(move || {
            if let Some(kept) = first.then(update::kept_recent).flatten() {
                let _ = events.send(Event::KeptNews(kept));
                wake();
            }
            let _ = events.send(Event::News(update::recent()));
            wake();
        });
    }

    /// Something that an update's restart would end.
    pub(crate) fn busy_for_update(&self) -> bool {
        self.run.is_some()
            || self.solo.is_some()
            || self.playback.is_some()
            || self.pc_playback.is_some()
            || self.dolphin.is_some()
            || self.pc_starting
            || self.pc_game.is_some()
            || self.video.is_some()
    }

    /// Installs the downloaded update and starts the new version. The window closes after.
    pub(crate) fn restart_to_update(&mut self, ctx: &egui::Context) {
        let Some(update::Status::Ready(ready)) = self.update.clone() else {
            return;
        };
        if self.busy_for_update() {
            self.error = Some("Close the game first, then restart to update.".into());
            return;
        }
        let Some(exe) = self.exe.clone() else {
            return;
        };
        // They run programs that the update replaces.
        self.pc_pads = None;
        self.held_wine = None;
        self.gc_sticks = None;
        self.shader_prep = None;
        match update::apply(&self.install, &ready, &exe, true) {
            Ok(()) => {
                self.update = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => {
                self.error = Some(format!("Update failed: {e}."));
                self.update = Some(update::Status::Failed(e));
            }
        }
    }

    /// On closing: installs an update that's ready, for the next start.
    pub(crate) fn update_on_exit(&mut self) {
        self.pc_pads = None;
        self.held_wine = None;
        self.gc_sticks = None;
        self.finish_pc_games();
        for (_, worker) in self.pc_replay_finalizers.drain() {
            let _ = worker.join();
        }
        self.leave_on_exit();
        if let Some(copy) = self.console_copy.take() {
            let _ = copy.join();
        }
        let (Some(update::Status::Ready(ready)), Some(exe)) = (self.update.take(), &self.exe)
        else {
            return;
        };
        // Files that couldn't be put back are reported at the next start, which tries again.
        if let Err(e) = update::apply(&self.install, &ready, exe, false) {
            eprintln!("Podrace: {e}");
        }
    }

    /// Tells the room server that the run is over, or it holds our seat for a while and the room is
    /// full if we come back.
    pub(crate) fn leave_on_exit(&mut self) {
        let in_run = self.run.as_ref().is_some_and(|run| !run.peer_ended);
        let Some(lobby) = self.lobby.take().filter(|l| in_run && !l.offline) else {
            return;
        };
        lobby.room.send(ClientMsg::Ended {
            reason: "closed Podrace".into(),
        });
        // The connection sends what's queued, then closes.
        drop(lobby);
        let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while let Ok(event) = self
            .events_rx
            .recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
        {
            if matches!(event, Event::Disconnected(g, _) if g == self.room_generation) {
                break;
            }
        }
    }

    /// Shows what they were at the last start, until GitHub answers.
    pub(crate) fn kept_news_read(&mut self, json: &serde_json::Value) {
        let beta = self.settings.beta_updates;
        self.news.found.get_or_insert_with(|| Ok(news::releases(json, VERSION, beta)));
    }

    pub(crate) fn news_read(&mut self, answer: Result<serde_json::Value, String>) {
        self.news.loading = false;
        let beta = self.settings.beta_updates;
        match answer {
            Ok(json) => {
                self.news.read_at = Some(std::time::Instant::now());
                self.news.found = Some(Ok(news::releases(&json, VERSION, beta)));
            }
            // What was read before is still true.
            Err(e) if !matches!(self.news.found, Some(Ok(_))) => self.news.found = Some(Err(e)),
            Err(_) => {}
        }
    }
}
