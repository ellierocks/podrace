//! Starting, following and ending runs of the PC version.

use crate::*;

impl App {
    // on_exit already requested Stop for linked games and replays. Keep
    // their pipes and the host's room lock alive until the game is done,
    // then keep the host's saves and finish the replay. A solo game plays
    // on without Podrace, unless it has just ended.
    pub(crate) fn finish_pc_games(&mut self) {
        if let Some(mut game) = self.pc_game.take_if(|game| game.over()) {
            let code = game.try_wait().ok().flatten().and_then(|status| status.code());
            let dir = game.dir.take();
            if let Some(path) = game.replay.take() {
                self.finish_pc_replay(path, matches!(code, Some(0 | pc::RESET_CODE)), dir.clone());
            }
            self.keep_solo_saves(dir);
        }
        if let Some(RunningGame::Pc(game)) = self.run.as_ref().and_then(|r| r.game.as_ref()) {
            if !game.wait_for_exit() {
                return; // Leave the host recovery marker for the next room.
            }
            if self.lobby.as_ref().is_some_and(|l| l.seat == 0) {
                self.keep_host_saves();
            }
            if let Some(path) = self.run.as_mut().and_then(|r| r.replay.take()) {
                self.finish_pc_replay(path, false, Some(pc_saves::run_dir(&self.dirs.data)));
            }
        }
        self.pc_preparer.close(&self.dirs.data);
        if self.watching.take().is_some_and(|watching| watching.playing() && watching.wait_for_exit()) {
            pc_saves::cleanup(&pc_saves::playback_dir(&self.dirs.data));
        }
        if let Some(game) = self.pc_playback.as_ref().and_then(|p| p.game.as_ref()) {
            if game.wait_for_exit() {
                pc_saves::cleanup(&pc_saves::playback_dir(&self.dirs.data));
            }
        }
    }

    /// The PC install as checked at the chosen path, checking it again when the path changed.
    pub(crate) fn pc_install(&mut self) -> Option<&Result<pc::Install, pc::InstallError>> {
        let path = self.settings.pc_game.clone()?;
        if self.pc_check.as_ref().is_none_or(|(at, _)| *at != path) {
            let checked = pc::check(&path);
            self.pc_check = Some((path, checked));
        }
        self.pc_check.as_ref().map(|(_, checked)| checked)
    }

    /// Forgets a failed check, so a folder that has been fixed or plugged back in is looked at again.
    pub(crate) fn recheck_pc_install(&mut self) {
        if matches!(self.pc_check, Some((_, Err(_)))) {
            self.pc_check = None;
        }
    }

    /// Whether the PC game is still running.
    pub(crate) fn pc_running(&mut self, ctx: &egui::Context) -> bool {
        if pc::WINE || self.pc_game.is_none() {
            return self.pc_game.is_some();
        }
        let running = self.poll_pc_game();
        if running {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        } else if self.pc_starting || self.error.is_some() {
            ctx.request_repaint();
        }
        running
    }

    pub(crate) fn poll_pc_game(&mut self) -> bool {
        let Some(game) = self.pc_game.as_mut() else {
            return false;
        };
        match game.try_wait() {
            Ok(None) => return true,
            Ok(Some(status)) => {
                let log = game.log.clone();
                let code = status.code();
                let replay = game.replay.take();
                let recording = replay.clone();
                let dir = game.dir.take();
                let ended = game.ended().filter(|_| code != Some(pc::CRASH_CODE));
                self.pc_game = None;
                if let Some(path) = replay {
                    self.finish_pc_replay(path, matches!(code, Some(0 | pc::RESET_CODE)), dir.clone());
                }
                self.keep_solo_saves(dir);
                // The game's fast reset (Ctrl+Shift+R) closes it with code 4.
                if code == Some(pc::RESET_CODE) {
                    self.start_pc(true, pc::dxvk_passed(&log));
                    return false;
                }
                self.check_dxvk_again(code);
                self.share_over();
                self.ended = Some(Ending::of_solo(code, ended.as_deref(), false, recording, log, true));
            }
            Err(_) => {
                let replay = game.replay.take();
                let dir = game.dir.take();
                self.ended = Some(Ending::of_solo(None, None, false, replay.clone(), game.log.clone(), true));
                self.pc_game = None;
                self.share_over();
                if let Some(path) = replay {
                    self.finish_pc_replay(path, false, dir.clone());
                }
                self.keep_solo_saves(dir);
            }
        }
        false
    }

    /// After a solo run from the Free Play save, or one that continued it: its saves are kept, and what the player
    /// set in the game's own options goes back to the install, where it can.
    fn keep_solo_saves(&mut self, dir: Option<std::path::PathBuf>) {
        let Some(dir) = dir else { return };
        if let Err(e) = pc_saves::keep_run(&dir, &self.dirs.data) {
            self.notice = Some(format!("Couldn't keep what the game saved: {e}."));
        }
        if let Some(Ok(install)) = self.pc_install().cloned() {
            let _ = pc_saves::keep(&dir, &self.dirs.data, &install.root);
        }
    }

    /// Starts the PC game solo, off the UI thread: Wine's first run sets up its prefix. `again`: it was just
    /// reset, so this goes on with the same run.
    pub(crate) fn start_pc(&mut self, again: bool, dxvk_passed: bool) {
        (self.error, self.ended) = (None, None);
        if self.lobby.is_some() || self.run.is_some() {
            self.error = Some("Leave the room first.".into());
            return;
        }
        if self.solo.is_some() {
            self.error = Some("Close your solo run first.".into());
            return;
        }
        if self.playback.is_some() || self.pc_playback.is_some() {
            self.error = Some("Close the replay first.".into());
            return;
        }
        if self.watching.is_some() {
            self.error = Some("Stop watching first.".into());
            return;
        }
        let Some(Ok(install)) = self.pc_install().cloned() else {
            return;
        };
        let prefix = pc::game_prefix(&self.dirs.data, &self.settings.pc_display());
        if let Some(why) = pc::launch_blocker(&prefix, &install, &self.dirs.data.join("pc-game.log")) {
            self.error = Some(why);
            return;
        }
        let wine = self.wine_for_game(&prefix, again);
        let dxvk_passed = dxvk_passed || wine.dxvk_passed;
        self.load_mods(RoomMode::Pc);
        let mods = match self.picked_mods(RoomMode::Pc) {
            Ok(mods) => mods,
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        let start = self.my_start(RoomMode::Pc);
        let slots = match self.my_slots() {
            Ok(slots) => slots,
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        self.start_used();
        let used: Vec<_> = mods.iter().map(|m| mods::Used::new(RoomMode::Pc, m, &[0])).collect();
        self.pc_starting = true;
        self.save_settings();
        let display = self.settings.pc_display();
        let controls = self.settings.pc_controls(self.settings.pc_players);
        let started = replays::now();
        if !again {
            self.pc_session = started;
        }
        let record = (self.settings.pc_record_solo || self.shares(RoomMode::Pc)).then(|| {
            let meta = pc_replays::PcMeta {
                game: podrace_proto::PC_JP_1_0.to_string(),
                version: VERSION.to_string(),
                link_compat: Some(podrace_proto::PC_LINK_COMPAT),
                started,
                session: self.pc_session,
                room: String::new(),
                seat: 0,
                me: self.settings.name.trim().to_string(),
                partner: String::new(),
                solo: true,
                all_effects: true,
                delay: 0,
                exe_sha256: pc::JP_SHA256.to_string(),
                commit: pc_replays::commit(),
                start: start.save().into(),
                practice: self.practice,
            };
            (self.dirs.data.clone(), meta)
        });
        let log = self.dirs.data.join("pc-game.log");
        let solo_dir = pc_saves::solo_dir(&self.dirs.data);
        let tx = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(log.parent().unwrap_or(&log));
            let start = || {
                let saves = pc_saves::solo(&install.root);
                let (dir, saves) = match slots {
                    Some(slots) => {
                        let saves = saves.map_err(|e| format!("Couldn't read the game's options: {e}"))?;
                        let saves = pc_saves::with_slots(saves, slots);
                        (Some((solo_dir, saves.clone())), Ok(saves))
                    }
                    None => (None, saves),
                };
                // Asked to record, so it doesn't start a run that wouldn't be.
                let replay = match record {
                    Some((data, meta)) => Some(
                        saves
                            .and_then(|saves| pc_replays::begin(&data, &meta, &used, &saves))
                            .map_err(|e| format!("Couldn't start recording: {e}. To play without a replay, turn off Save a replay on Play."))?,
                    ),
                    None => None,
                };
                if wine.stale {
                    pc::held::wait_until_over(&prefix);
                }
                pc::launch(
                    &install, dir, &prefix, &log, display, &controls, &mods, replay.clone(), dxvk_passed,
                )
                .inspect_err(|_| {
                    if let Some(path) = &replay {
                        let _ = pc_replays::delete(path);
                    }
                })
            };
            let _ = tx.send(Event::PcStarted(start()));
            wake();
        });
    }

    /// After the host's PC run, its saves go back where its next run starts from.
    pub(crate) fn keep_host_saves(&mut self) {
        let Some(Ok(install)) = self.pc_install().cloned() else { return };
        let run_dir = pc_saves::run_dir(&self.dirs.data);
        if let Err(e) = pc_saves::keep(&run_dir, &self.dirs.data, &install.root) {
            self.log.push(format!("Couldn't keep your co-op saves: {e}"));
        }
    }

    pub(crate) fn start_pc_run(&mut self, delay: u8, run: String) {
        // The game needs the adapter, and a minimised window doesn't draw the page that frees it.
        self.pc_pads = None;
        self.pc_binding = None;
        self.pc_rolling = None;
        let install = match self.pc_install().cloned() {
            Some(Ok(install)) => install,
            Some(Err(why)) => {
                if let Some(lobby) = &self.lobby {
                    lobby.room.send(ClientMsg::Ended {
                        reason: "PC game install isn't ready".into(),
                    });
                }
                self.error = Some(why.to_string());
                return;
            }
            None => {
                if let Some(lobby) = &self.lobby {
                    lobby.room.send(ClientMsg::Ended {
                        reason: "PC game folder isn't chosen".into(),
                    });
                }
                self.error = Some("Choose your PC game folder first.".into());
                return;
            }
        };
        let prefix = pc::game_prefix(&self.dirs.data, &self.settings.pc_display());
        if let Some(why) = pc::launch_blocker(&prefix, &install, &self.dirs.data.join("pc-run.log")) {
            if let Some(lobby) = &self.lobby {
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't start the PC game".into(),
                });
            }
            self.error = Some(why);
            return;
        }
        let saves = self.lobby.as_mut().and_then(|l| l.host_saves.take());
        let Some(saves) = saves else {
            if let Some(lobby) = &self.lobby {
                lobby.room.send(ClientMsg::Ended {
                    reason: "the host's saves didn't arrive".into(),
                });
            }
            self.error = Some("The host's saves didn't arrive. Try starting again.".into());
            return;
        };
        let Some(lobby) = &mut self.lobby else { return };
        let started = replays::now();
        let again = std::mem::take(&mut lobby.same_session);
        if !again {
            self.share_over();
        }
        let Some(lobby) = &mut self.lobby else { return };
        let session = if again { lobby.session } else { started };
        lobby.session = session;
        let wine = self.wine_for_game(&prefix, again);
        let dxvk_passed = wine.dxvk_passed || again && pc::dxvk_passed(&self.dirs.data.join("pc-run.log"));
        let start = self.next_start(RoomMode::Pc);
        let Some(lobby) = &self.lobby else { return };
        let Some(peer) = &lobby.peer else { return };
        let (mods, used) = match self.room_mods(&peer.player) {
            Ok((shared, looks)) => (
                shared.iter().chain(&looks).cloned().collect(),
                mods::used_in_room(RoomMode::Pc, &shared, &looks, lobby.seat, &peer.looks),
            ),
            Err(why) => {
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't turn on the mods".into(),
                });
                self.error = Some(why);
                return;
            }
        };
        let record = if self.settings.save_replays || self.shares(RoomMode::Pc) {
            let meta = pc_replays::PcMeta {
                game: podrace_proto::PC_JP_1_0.to_string(),
                version: VERSION.to_string(),
                link_compat: Some(podrace_proto::PC_LINK_COMPAT),
                started,
                session,
                room: lobby.code.clone().unwrap_or_default(),
                seat: lobby.seat,
                me: self.settings.name.trim().to_string(),
                partner: peer.player.name.clone(),
                solo: false,
                all_effects: true,
                delay,
                exe_sha256: pc::JP_SHA256.to_string(),
                commit: pc_replays::commit(),
                start: start.save().into(),
                practice: self.practice,
            };
            match pc_replays::begin(&self.dirs.data, &meta, &used, &saves) {
                Ok(path) => Some(path),
                Err(e) => {
                    self.log
                        .push(format!("Couldn't save a replay of this run: {e}"));
                    None
                }
            }
        } else {
            None
        };
        let plan = pc::LinkPlan {
            seat: lobby.seat,
            run,
            me: lobby.id.clone(),
            peer: peer.id.clone(),
            delay,
            names: game::seat_names(lobby.seat, &self.settings.name, &peer.player.name),
            mods,
            record: record.clone(),
            kept: match start {
                start_saves::RunStart::FreePlay | start_saves::RunStart::LastRun => start_saves::Kept::Run,
                _ => start_saves::Kept::Own,
            },
            dxvk_passed,
        };
        self.start_used();
        self.save_settings();
        self.run_generation += 1;
        let generation = self.run_generation;
        self.log.push(if delay == 0 {
            "Run started with automatic input delay.".to_string()
        } else {
            format!("Run started with input delay {delay}.")
        });
        self.run = Some(Run {
            generation,
            mode: RoomMode::Pc,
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
            replay: record,
        });
        let recording = self.run.as_ref().and_then(|run| run.replay.clone());
        self.share_run(RoomMode::Pc, recording.as_deref(), again);
        let display = self.settings.pc_display();
        let controls = self.settings.pc_controls(self.settings.pc_link_players());
        let log = self.dirs.data.join("pc-run.log");
        let run_dir = pc_saves::run_dir(&self.dirs.data);
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            if wine.stale {
                pc::held::wait_until_over(&prefix);
            }
            let started = pc::launch_link(
                &install,
                &run_dir,
                &saves,
                &prefix,
                &log,
                display,
                &controls,
                &plan,
                generation,
                events.clone(),
                wake.clone(),
            );
            let _ = events.send(Event::PcLinkStarted(generation, started));
            wake();
        });
    }

    /// None without a game folder.
    pub(crate) fn pc_setup(&mut self) -> Option<Result<pc_watch::Setup, String>> {
        let install = match self.pc_install().cloned()? {
            Ok(install) => install,
            Err(why) => return Some(Err(why.to_string())),
        };
        let mods = match &self.pc_mods.found {
            Some(Err(why)) => Err(why.clone()),
            _ => Ok(self.mod_list(RoomMode::Pc).to_vec()),
        };
        let display = self.settings.pc_display();
        Some(Ok(pc_watch::Setup { data: self.dirs.data.clone(), install, display, mods }))
    }

    pub(crate) fn pc_started(&mut self, started: Result<pc::SoloGame, String>) {
        self.pc_starting = false;
        match started {
            Ok(child) => {
                // The page only looks while it's drawn: a minimised window isn't.
                child.notify_on_exit(self.events_tx.clone(), self.wake.clone());
                self.share_run(RoomMode::Pc, child.replay.as_deref(), true);
                self.pc_game = Some(child);
            }
            Err(why) => {
                self.share_over();
                self.error = Some(why);
            }
        }
    }

    pub(crate) fn pc_link_started(&mut self, generation: u64, started: Result<pc::LinkedGame, String>) {
        match started {
            Ok(game) => match &mut self.run {
                Some(run) if run.generation == generation => {
                    if run.stopping {
                        game.stop(run.stop_reason.as_deref().unwrap_or("stopped"));
                    } else {
                        for data in self.pending_signals.drain(..) {
                            game.signal(&data);
                        }
                    }
                    run.game = Some(RunningGame::Pc(game));
                }
                _ => game.stop("stopped"),
            },
            Err(why) => {
                if self.run.as_ref().is_some_and(|r| r.generation == generation) {
                    if let Some(run) = self.run.take() {
                        if let Some(path) = run.replay {
                            let _ = pc_replays::delete(&path);
                            self.invalidate_pc_replays();
                        }
                        self.share_over();
                        if !run.peer_ended {
                            if let Some(lobby) = &mut self.lobby {
                                lobby.run_ended("couldn't start the PC game");
                            }
                        }
                    }
                    self.pending_signals.clear();
                    self.leave_gone_room();
                    self.error = Some(why);
                }
            }
        }
    }

    pub(crate) fn pc_replay_finalized(&mut self, path: std::path::PathBuf, closed: bool, result: std::io::Result<Option<pc_replays::Finalized>>) {
        self.pc_replay_finalizers.remove(&path);
        match result {
            Ok(Some(replay)) => {
                if let Some(error) = replay.saves_error {
                    self.log.push(format!("Couldn't note the saves after the PC game stopped: {error}"));
                }
                if let Some(error) = replay.pack_error {
                    self.log.push(format!("Couldn't make the PC replay smaller, so it stays as it was: {error}"));
                }
                if pc_watch::worth_preparing(replay.frames) {
                    self.pc_preparer.later(path);
                }
                if closed && replay.truncated {
                    self.notice = Some(format!(
                        "The replay of that run stops at {}, as Podrace couldn't write the rest. Check \
                         that the disk isn't full.",
                        replays::duration(replay.frames)
                    ));
                }
            }
            Ok(None) => {}
            Err(error) => self.log.push(format!("Couldn't finalize the PC replay: {error}")),
        }
    }
}
