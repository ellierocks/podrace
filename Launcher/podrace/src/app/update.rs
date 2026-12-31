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
            Ok(None) => return send(update::Status::UpToDate),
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

    /// Reads the release notes from GitHub, on a thread of its own.
    pub(crate) fn load_news(&mut self) {
        if std::mem::replace(&mut self.news.loading, true) {
            return;
        }
        let (events, wake) = (self.events_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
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
