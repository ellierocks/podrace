//! Starting and ending GameCube runs, with a partner or alone.

use crate::*;

impl App {
    /// Whether Podrace Dolphin's window is still open. It shares the runs' emulator data, so the
    /// lobby holds back I'm ready until it closes.
    pub(crate) fn dolphin_open(&mut self, ctx: &egui::Context) -> bool {
        let open = self
            .dolphin
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)));
        if open {
            // Notice it closing without waiting for input.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        } else {
            self.dolphin = None;
        }
        open
    }

    pub(crate) fn open_dolphin(&mut self) {
        let Some(emulator) = game::find_emulator(&self.settings) else {
            self.error = Some("The emulator isn't beside Podrace.".into());
            return;
        };
        let Some(dolphin) = game::find_dolphin(&emulator) else {
            self.error = Some("Podrace Dolphin isn't beside the emulator.".into());
            return;
        };
        let room = self.gamecube_room();
        let dual_core = room.map_or(self.settings.dual_core, |lobby| lobby.room_settings.dual_core);
        let fast_loads = room.map_or(self.solo_fast_loads, |lobby| lobby.room_settings.fast_loads);
        // The graphics settings may change there, which changes what a game compiles.
        self.shader_prep = None;
        self.shaders_built = None;
        match game::open_dolphin(&dolphin, &self.settings, &self.dirs.user, dual_core, fast_loads) {
            Ok(child) => self.dolphin = Some(child),
            Err(e) => self.error = Some(format!("Couldn't open Podrace Dolphin: {e}")),
        }
    }

    pub(crate) fn open_splits(&mut self, key: attempts::RunKey) {
        let took = |r: &replays::RoomSplit| replays::frames_ms(r.duration_frames(), false);
        let part = self.attempt(&key).map_or(0..u32::MAX, |a| a.start..a.end);
        let path = &key.path;
        let (rooms, room_times) = if self.settings.play_pc {
            let run = self.pc_replays.iter().flatten().find(|r| r.path == *path);
            let paths = run.map_or_else(|| vec![path.clone()], pc_replays::PcReplay::paths);
            let mut rooms = pc_replays::rooms(&paths).unwrap_or_default();
            // They number the steps from one.
            rooms.retain(|r| part.contains(&r.start_frame.saturating_sub(1)));
            let times = rooms.iter().map(took).collect();
            (rooms, times)
        } else {
            let (mut rooms, clock) = replays::timed_rooms(path).unwrap_or_default();
            rooms.retain(|r| part.contains(&r.start_frame));
            let times = rooms.iter().map(|r| clock.between(r.start_frame, r.end_frame)).collect();
            (rooms, times)
        };
        self.start_from = Some(StartFrom { key, chapter: None, rooms, room_times, time_text: String::new() });
    }

    /// The attempts in a recording.
    pub(crate) fn attempts_in(&self, path: &std::path::Path) -> &[attempts::Attempt] {
        if self.settings.play_pc {
            self.pc_replays.iter().flatten().find(|r| r.path == path).map_or(&[], |r| &r.attempts)
        } else {
            self.replays.iter().flatten().find(|r| r.path == path).map_or(&[], |r| &r.attempts)
        }
    }

    /// The attempt that a row is of, if it isn't of a whole recording.
    pub(crate) fn attempt(&self, key: &attempts::RunKey) -> Option<&attempts::Attempt> {
        self.attempts_in(&key.path).iter().find(|a| a.number == key.attempt)
    }

    pub(crate) fn find_best(&mut self) {
        self.best.clear();
        let mut add = |of: BestOf, runs: &mut dyn Iterator<Item = &runs::Run>| {
            let best = self.best.entry(of).or_default();
            runs.for_each(|run| best.add(run));
        };
        let there = |a: &&attempts::Attempt| !a.deleted;
        for replay in self.replays.iter().flatten() {
            add(replay.best_of(), &mut replay.attempts.iter().filter(there).map(|a| &a.run));
        }
        for replay in self.pc_replays.iter().flatten() {
            add(replay.best_of(), &mut replay.attempts.iter().filter(there).map(|a| &a.run));
        }
    }

    /// Builds the GameCube game's shaders before a start would wait for them, while no game runs.
    pub(crate) fn prepare_shaders(&mut self, ctx: &egui::Context) {
        if self.settings.play_pc || self.in_game() {
            self.shader_prep = None;
            return;
        }
        // The window first.
        let settle = std::time::Duration::from_millis(500);
        if let Some(left) = settle.checked_sub(self.opened.elapsed()).filter(|left| !left.is_zero()) {
            ctx.request_repaint_after(left);
            return;
        }
        let emulator = game::find_emulator(&self.settings);
        let Some(key) = emulator.and_then(|emulator| shader_prep::Key::new(emulator, &self.settings)) else { return };
        if self.shaders_built.as_ref() == Some(&key) || self.shader_prep.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        // The old one goes first, as both write to the same cache.
        self.shader_prep = None;
        let (events, wake, of) = (self.events_tx.clone(), self.wake.clone(), key.clone());
        self.shader_prep = Some(shader_prep::Prep::start(key, &self.dirs.data, &self.dirs.user, move || {
            let _ = events.send(Event::ShadersBuilt(of));
            wake();
        }));
    }

    /// Reads the adapter's state in the background when it's a few seconds old.
    pub(crate) fn read_adapter(&mut self) {
        let fresh = self
            .adapter_read_at
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(3));
        if self.adapter_reading || self.adapter_applying || fresh {
            return;
        }
        self.adapter_reading = true;
        let tx = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            if tx.send(Event::Adapter(adapter::status())).is_ok() {
                wake();
            }
        });
    }

    /// Changes the adapter's rate or hidusbf, through Windows' permission prompt.
    pub(crate) fn apply_adapter(&mut self, change: adapter::Change) {
        if self.adapter_applying {
            return;
        }
        self.adapter_applying = true;
        // The controllers' watcher holds the adapter open.
        self.pc_pads = None;
        self.gc_sticks = None;
        self.pc_binding = None;
        self.pc_rolling = None;
        let tx = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let result = adapter::apply(change);
            if tx.send(Event::AdapterApplied(change, result)).is_ok() {
                wake();
            }
        });
    }

    pub(crate) fn start_run(&mut self, delay: u8, run: String, swapped: bool, fast_loads: bool) {
        let Some((mode, peer_player)) = self
            .lobby
            .as_ref()
            .and_then(|l| l.peer.as_ref().map(|p| (l.mode, p.player.clone())))
        else {
            return;
        };
        if self.run.is_some() {
            return;
        }
        (self.error, self.ended) = (None, None);
        self.load_mods(mode);
        if let Err(why) = self.compatible(&peer_player) {
            if let Some(lobby) = &self.lobby {
                lobby.room.send(ClientMsg::Ended {
                    reason: "incompatible game".into(),
                });
            }
            self.error = Some(why);
            return;
        }
        if mode == RoomMode::Pc {
            self.start_pc_run(delay, run);
            return;
        }
        let start = self.next_start(mode);
        let Some(lobby) = &mut self.lobby else { return };
        let Some(card) = lobby.host_card.take() else {
            lobby.room.send(ClientMsg::Ended { reason: "the host's saves didn't arrive".into() });
            self.error = Some("The host's saves didn't arrive. Try starting again.".into());
            return;
        };
        let kept = lobby.card_kept.filter(|_| lobby.seat == 0);
        let Some(lobby) = &self.lobby else { return };
        let Some(peer) = &lobby.peer else { return };
        let card_files = match gc_saves::stage(&self.dirs.data, &card, kept) {
            Ok(files) => files,
            Err(e) => {
                lobby.room.send(ClientMsg::Ended { reason: "couldn't prepare the saves".into() });
                self.error = Some(format!("Couldn't prepare the saves: {e}"));
                return;
            }
        };
        let port = lobby.seat ^ u8::from(swapped);
        let Some(emulator) = game::find_emulator(&self.settings) else {
            lobby.room.send(ClientMsg::Ended {
                reason: "couldn't find the emulator".into(),
            });
            self.error = Some("The emulator isn't beside Podrace.".into());
            return;
        };
        let staged = self.room_mods(&peer_player).and_then(|(mods, _)| {
            let used = mods::used_in_room(RoomMode::GameCube, &mods, &[], lobby.seat, &[]);
            Ok((gc_mods::stage(&self.dirs.data, &mods)?, used))
        });
        let (mods, used_mods) = match staged {
            Ok(staged) => staged,
            Err(why) => {
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't turn on the mods".into(),
                });
                self.error = Some(why);
                return;
            }
        };
        let pause_rollback_on_dropout = lobby.room_settings.pause_rollback_on_dropout;
        let dual_core = lobby.room_settings.dual_core;
        let codes_result = if lobby.seat != 0 {
            match lobby.room_settings.codes_ini.as_deref() {
                Some(ini) => Codes::write_sanitized_ini(ini, &self.dirs.user),
                None => Ok(None),
            }
        } else {
            self.codes.write_run_file(&self.dirs.user)
        };
        let codes = match codes_result {
            Ok(codes) => codes,
            Err(e) => {
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't write the Gecko codes".into(),
                });
                self.error = Some(format!("Couldn't write the Gecko codes: {e}"));
                return;
            }
        };
        let record = if self.settings.save_replays || self.shares(RoomMode::GameCube) {
            let meta = replays::Meta {
                version: VERSION.to_string(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: replays::now(),
                room: lobby.code.clone().unwrap_or_default(),
                seat: port,
                me: self.settings.name.trim().to_string(),
                partner: peer.player.name.clone(),
                revision: self.disc_id.as_ref().map(|d| d.revision),
                codes: codes.is_some(),
                solo: false,
                console: None,
                dual_core,
                fast_loads,
                mods: used_mods,
                start: start.save().into(),
                practice: self.practice,
            };
            match replays::create(&replays::root(&self.dirs.data), &meta, codes.as_deref(), &card) {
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
        let plan = LinkPlan {
            // run_generation moves to this once the emulator starts.
            generation: self.run_generation + 1,
            seat: port,
            me: lobby.id.clone(),
            peer: peer.id.clone(),
            run,
            delay,
            pause_rollback_on_dropout,
            dual_core,
            fast_loads,
            codes,
            mods,
            record: record.clone(),
            card: card_files,
        };
        let names = game::seat_names(port, &self.settings.name, &peer.player.name);
        let _ = controls::ensure_defaults(&self.dirs.user);
        // The game needs the adapter, and a minimised window doesn't draw the page that frees it.
        self.gc_sticks = None;
        // It writes to the same cache.
        self.shader_prep = None;
        shaders::merge(&self.dirs.data, &self.dirs.user);
        match Game::start(
            &emulator,
            &self.settings,
            &self.dirs.user,
            game::Launch::Link(&plan),
            &names,
            self.events_tx.clone(),
            self.wake.clone(),
        ) {
            Ok(game) => {
                for data in self.pending_signals.drain(..) {
                    game.signal(&data);
                }
                self.log.push(match delay {
                    0 => "Run started with adaptive input delay.".to_string(),
                    _ => format!("Run started with input delay {delay}."),
                });
                self.run_generation += 1;
                self.share_run(RoomMode::GameCube, record.as_deref(), false);
                self.start_used();
                self.run = Some(Run {
                    generation: self.run_generation,
                    mode: RoomMode::GameCube,
                    game: Some(RunningGame::Emulator(game)),
                    swapped,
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
            }
            Err(e) => {
                if let Some(path) = &record {
                    let _ = replays::delete(path);
                }
                lobby.room.send(ClientMsg::Ended {
                    reason: "couldn't start the emulator".into(),
                });
                self.error = Some(e);
            }
        }
        self.pending_signals.clear();
    }

    /// The host, starting a run: the guest's game boots from the host's saves (pc_saves, gc_saves), so
    /// they go just before Start, over the relay that keeps them in order.
    pub(crate) fn start_room_run(&mut self) {
        let Some(lobby) = &self.lobby else { return };
        if lobby.starting {
            return;
        }
        if lobby.mode == RoomMode::Pc {
            let Some(Ok(install)) = self.pc_install().cloned() else {
                self.error = Some("Choose your PC game folder first.".into());
                return;
            };
            let saves = match pc_saves::host(&self.dirs.data, &install.root) {
                Ok(saves) => saves,
                Err(e) => {
                    self.error = Some(format!("Couldn't prepare your co-op saves: {e}"));
                    return;
                }
            };
            let saves = match self.my_slots() {
                Ok(Some(slots)) => pc_saves::with_slots(saves, slots),
                Ok(None) => saves,
                Err(why) => {
                    self.error = Some(why);
                    return;
                }
            };
            let Some(lobby) = &mut self.lobby else { return };
            lobby.room.send(ClientMsg::Signal {
                data: pc_saves::to_message(&saves),
            });
            lobby.host_saves = Some(saves);
        } else {
            let card = self.my_card().and_then(|(card, kept)| {
                let message = card.to_message().map_err(|e| format!("Couldn't send your saves: {e}"))?;
                Ok((card, kept, message))
            });
            let (card, kept, message) = match card {
                Ok(card) => card,
                Err(why) => {
                    self.error = Some(why);
                    return;
                }
            };
            let Some(lobby) = &mut self.lobby else { return };
            lobby.room.send(ClientMsg::Signal { data: message });
            (lobby.host_card, lobby.card_kept) = (Some(card), kept);
        }
        let Some(lobby) = &mut self.lobby else { return };
        lobby.starting = true;
        lobby.room.send(ClientMsg::Start {
            delay: self.settings.delay,
            swapped: if lobby.mode == RoomMode::Pc { false } else { lobby.swapped },
        });
    }

    /// Starts the game for one player on their own, with their settings, controls and Gecko codes.
    /// After a run's or a solo run's game closes: share its shaders, or ask the first time.
    pub(crate) fn after_run(&mut self) {
        match self.settings.share_shaders {
            Some(true) => self.share_shaders_now(),
            Some(false) => {}
            None => self.ask_share_shaders = shaders::has_cache(&self.dirs.user),
        }
    }

    /// Sends this player's new shaders, off the UI thread.
    pub(crate) fn share_shaders_now(&self) {
        let data = self.dirs.data.clone();
        let user = self.dirs.user.clone();
        let sys = game::find_emulator(&self.settings).and_then(|e| shaders::sys_dir(&e));
        std::thread::spawn(move || shaders::share(&data, &user, sys.as_deref()));
    }

    pub(crate) fn start_solo(&mut self) {
        (self.error, self.ended) = (None, None);
        if self.solo.is_some() || self.lobby.is_some() {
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
        if self
            .dolphin
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
        {
            self.error =
                Some("Close Podrace Dolphin first: the run uses the same emulator data.".into());
            return;
        }
        if let Err(e) = self.ready_to_play() {
            self.error = Some(e);
            return;
        }
        let Some(emulator) = game::find_emulator(&self.settings) else {
            return;
        };
        self.save_settings();
        let card = self.my_card().and_then(|(card, kept)| {
            let files = gc_saves::stage(&self.dirs.data, &card, kept).map_err(|e| format!("Couldn't prepare the saves: {e}"))?;
            Ok((card, files))
        });
        let (card, card_files) = match card {
            Ok(card) => card,
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        let codes = match self.codes.write_run_file(&self.dirs.user) {
            Ok(codes) => codes,
            Err(e) => {
                self.error = Some(format!("Couldn't write the Gecko codes: {e}"));
                return;
            }
        };
        self.load_mods(RoomMode::GameCube);
        let staged = self.picked_mods(RoomMode::GameCube).and_then(|mods| {
            let used = mods.iter().map(|m| mods::Used::new(RoomMode::GameCube, m, &[0])).collect();
            Ok((gc_mods::stage(&self.dirs.data, &mods)?, used))
        });
        let (mods, used_mods): (_, Vec<_>) = match staged {
            Ok(staged) => staged,
            Err(why) => {
                self.error = Some(why);
                return;
            }
        };
        let record = if self.settings.gc_records_solo() || self.shares(RoomMode::GameCube) {
            let meta = replays::Meta {
                version: VERSION.to_string(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: replays::now(),
                me: self.settings.name.trim().to_string(),
                solo: true,
                revision: self.disc_id.as_ref().map(|d| d.revision),
                codes: codes.is_some(),
                dual_core: self.settings.dual_core,
                fast_loads: self.solo_fast_loads,
                mods: used_mods,
                start: self.my_start(RoomMode::GameCube).save().into(),
                practice: self.practice,
                ..Default::default()
            };
            match replays::create(&replays::root(&self.dirs.data), &meta, codes.as_deref(), &card) {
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
        let _ = controls::ensure_defaults(&self.dirs.user);
        // The game needs the adapter, and a minimised window doesn't draw the page that frees it.
        self.gc_sticks = None;
        // It writes to the same cache.
        self.shader_prep = None;
        shaders::merge(&self.dirs.data, &self.dirs.user);
        match Game::start(
            &emulator,
            &self.settings,
            &self.dirs.user,
            game::Launch::Solo {
                codes: codes.as_deref(),
                mods: mods.as_deref(),
                record: record.as_deref(),
                fast_loads: self.solo_fast_loads,
                card: &card_files,
            },
            &game::seat_names(0, &self.settings.name, ""),
            self.events_tx.clone(),
            self.wake.clone(),
        ) {
            Ok(game) => {
                self.share_run(RoomMode::GameCube, record.as_deref(), false);
                self.start_used();
                self.solo = Some(Solo {
                    game,
                    status: "starting".into(),
                    detail: String::new(),
                    stopping: false,
                    replay: record,
                })
            }
            Err(e) => {
                if let Some(path) = &record {
                    let _ = replays::delete(path);
                }
                self.error = Some(e)
            }
        }
    }

    /// Closes the solo run's game.
    pub(crate) fn stop_solo(&mut self) {
        if let Some(solo) = &mut self.solo {
            solo.stopping = true;
            solo.game.kill();
        }
    }

    /// The emulator records to this file from here on.
    pub(crate) fn game_replay(&mut self, kind: game::Kind, path: std::path::PathBuf) {
        if !matches!(kind, game::Kind::Replay | game::Kind::Live) {
            self.share_run(RoomMode::GameCube, Some(&path), true);
        }
        match kind {
            game::Kind::Link(_) => {
                if let Some(run) = &mut self.run {
                    run.replay = Some(path);
                }
            }
            game::Kind::Solo => {
                if let Some(solo) = &mut self.solo {
                    solo.replay = Some(path);
                }
            }
            game::Kind::Replay | game::Kind::Live => {}
        }
        self.invalidate_replays();
    }

    pub(crate) fn solo_exited(&mut self, code: Option<i32>) {
        self.share_over();
        if self.solo.is_some() {
            self.after_run();
        }
        if let Some(solo) = self.solo.take() {
            self.keep_card();
            self.ended = Some(Ending::of_solo(
                code,
                Some(&solo.detail),
                solo.stopping,
                solo.replay.clone(),
                solo.game.log.clone(),
                false,
            ));
            if let Some(path) = solo.replay {
                self.recorded_states = solo.game.states.clone().map(|states| (path.clone(), states));
                self.finish_replay(path);
            }
        }
    }
}
