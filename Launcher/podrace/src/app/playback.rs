//! Playing replays back in the games.

use crate::*;

impl App {
    /// Plays a saved full-run replay from the beginning (or `from_frame`), or one attempt in it.
    pub(crate) fn play_replay(
        &mut self,
        index: usize,
        title: String,
        from_frame: u32,
        attempt: Option<attempts::Attempt>,
    ) {
        let Some(path) = self
            .replays
            .as_ref()
            .and_then(|replays| replays.get(index))
            .map(|r| r.path.clone())
        else {
            return;
        };
        self.combined_playback = None;
        self.play_gc_file(replays::load(&path), None, title, from_frame, true, attempt);
    }

    pub(crate) fn play_gc_file(
        &mut self,
        replay: Option<replays::Replay>,
        part: Option<Arc<Vec<u8>>>,
        title: String,
        from_frame: u32,
        hold: bool,
        attempt: Option<attempts::Attempt>,
    ) -> bool {
        self.error = None;
        self.notice = None;
        if self.run.is_some() || self.lobby.is_some() {
            self.error = Some("Leave the room to watch a replay.".into());
            return false;
        }
        if self.solo.is_some() {
            self.error = Some("Close your solo run to watch a replay.".into());
            return false;
        }
        if self.playback.is_some() || self.pc_playback.is_some() {
            return false;
        }
        let Some(replay) = replay else {
            self.error = Some("Couldn't open that GameCube replay file.".into());
            return false;
        };
        match self.replay_plan(&replay, attempt, from_frame, hold) {
            Ok((plan, note)) => {
                self.notice = note;
                self.start_playback(game::ReplayPlan { part, ..plan }, title);
                self.playback.is_some()
            }
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }

    /// How to play a GameCube replay, and what to tell the player about its mods.
    pub(crate) fn replay_plan(
        &mut self,
        replay: &replays::Replay,
        attempt: Option<attempts::Attempt>,
        from_frame: u32,
        hold: bool,
    ) -> Result<(game::ReplayPlan, Option<String>), String> {
        let game = RoomMode::GameCube;
        self.load_mods(game);
        let all = gc_mods::with_older(&self.settings, self.mod_list(game));
        let (mods, note) = mods::for_playback(game, Ok(&all), &replay.meta.mods, replay.meta.seat)
            .and_then(|(mods, note)| Ok((gc_mods::stage(&self.dirs.data, &mods)?, note)))?;
        let plan = game::ReplayPlan {
            path: replay.path.clone(),
            mods,
            seat_names: game::seat_names(replay.meta.seat, &replay.meta.me, &replay.meta.partner),
            dual_core: replay.meta.dual_core,
            fast_loads: replay.meta.fast_loads,
            attempt,
            from_frame: from_frame.min(replay.frames.saturating_sub(1)),
            hold,
            live: false,
            keep: replay.path.parent() == Some(&replays::root(&self.dirs.data)) && !console_replays::journal(&replay.path),
            recorded_with: self.recorded_states.as_ref().filter(|(path, _)| *path == replay.path).map(|(_, states)| states.clone()),
            part: None,
        };
        Ok((plan, note))
    }

    pub(crate) fn start_playback(&mut self, plan: game::ReplayPlan, title: String) {
        let Some(emulator) = game::find_emulator(&self.settings) else {
            self.error = Some("The emulator isn't beside Podrace.".into());
            return;
        };
        // It writes to the same cache.
        self.shader_prep = None;
        shaders::merge(&self.dirs.data, &self.dirs.user);
        match Game::start(
            &emulator,
            &self.settings,
            &self.dirs.user,
            game::Launch::Replay(&plan),
            &plan.seat_names,
            self.events_tx.clone(),
            self.wake.clone(),
        ) {
            Ok(game) => {
                self.playback = Some(Playback {
                    game,
                    plan,
                    stopping: false,
                    title,
                    watched: Watched { status: "starting".into(), ..Default::default() },
                })
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub(crate) fn pc_replay_exited(&mut self, code: Option<i32>) {
        let Some(mut playback) = self.pc_playback.take().filter(|p| !p.stopping) else { return };
        let Some(mut run) = playback.run.take() else { return };
        let log = playback.game.take().map_or_else(|| self.dirs.data.join("pc-replay.log"), |game| game.log);
        let jumps = playback.status == "jump" && code == Some(0) && run.jump(&playback.detail).is_some();
        let result = playback_result(&playback, code);
        if !jumps {
            if playback.status != "ended" && code != Some(0) && playback.mismatch.is_none() {
                self.error = Some(pc_failure(code, &log));
                return;
            }
            run.exact &= result == PlaybackResult::Verified;
        }
        // The next part goes on in the same game, unless that couldn't take it.
        let goes_on = matches!(result, PlaybackResult::Verified | PlaybackResult::Unclear(_));
        if jumps || (goes_on && run.next()) {
            if let Some(Ok(setup)) = self.pc_setup() {
                playback.status = "starting".into();
                self.pc_playback = Some(playback);
                self.start_watching(setup, move |_| Ok(run));
            }
            return;
        }
        let title = &playback.title;
        let seeked = matches!(&result, PlaybackResult::Unclear(why) if why.starts_with("Played (seeked"));
        // Wherever this one went, another may have played all of it.
        let exact = (run.exact && result == PlaybackResult::Verified)
            || (seeked && self.pc_preparer.exact(&run) == Some(true) && playback.mismatch.is_none());
        match result {
            PlaybackResult::Closed => {}
            PlaybackResult::Failed(why) => self.error = Some(format!("{why} Log: {}", log.display())),
            _ if exact && run.mismatch => {
                self.error = Some(format!(
                    "Every recording of {title} played back exactly, but the saves of one don't fit those before it."
                ));
            }
            _ if exact => self.notice = Some(format!("Verified: {title} played back exactly as it was recorded.")),
            PlaybackResult::Unclear(why) if !seeked => self.error = Some(format!("Watched {title}. {why}")),
            _ => {}
        }
    }

    /// Plays a GameCube `.podrace-run` archive from segment 0 (playing each segment back-to-back) or jumps
    /// straight into a chosen segment & frame (e.g. clicking a room in the unified Rooms table).
    pub(crate) fn play_combined_run(
        &mut self,
        run_path: &std::path::Path,
        segment_index: Option<usize>,
        from_frame: u32,
    ) {
        self.error = None;
        self.notice = None;
        let (manifest, segments) = match combined_runs::recordings(run_path) {
            Ok(extracted) => extracted,
            Err(e) => {
                self.error = Some(format!("Couldn't open combined run: {e}"));
                return;
            }
        };
        let start_seg = segment_index.unwrap_or(0);
        let Some(segment) = segments.get(start_seg).cloned() else {
            self.error = Some("That segment wasn't found in the combined run.".into());
            return;
        };
        let total_segs = segments.len();
        let single_segment = segment_index.is_some();
        let continuity_mismatch =
            combined_runs::overall_continuity(&manifest.segments) == combined_runs::Continuity::Mismatch;
        let seg_title = format!("{} (Segment {}/{})", manifest.title, start_seg + 1, total_segs);
        let hold = single_segment || start_seg + 1 == total_segs;
        if self.play_gc_file(segment.replay(), Some(segment.bytes), seg_title, from_frame, hold, None) {
            self.combined_playback = Some(CombinedPlayback {
                run_path: run_path.to_path_buf(),
                title: manifest.title,
                segments,
                current: start_seg,
                single_segment,
                all_verified: segment_index.is_none() && from_frame == 0,
                continuity_mismatch,
            });
        }
    }

    pub(crate) fn advance_combined_gc_playback(
        &mut self,
        reason: &str,
        damaged: bool,
        log_path: &std::path::Path,
    ) -> bool {
        let Some(mut cp) = self.combined_playback.take() else {
            return false;
        };
        if cp.single_segment {
            return false;
        }
        if damaged {
            self.error = Some(format!(
                "{} (Segment {}/{}) stopped: {reason}. Log: {}",
                cp.title,
                cp.current + 1,
                cp.segments.len(),
                log_path.display()
            ));
            return true;
        }
        if !reason.starts_with("end of the") {
            return true;
        }
        cp.all_verified &= reason == "end of the replay";
        let next = cp.current + 1;
        if next < cp.segments.len() {
            let segment = cp.segments[next].clone();
            let seg_title = format!("{} (Segment {}/{})", cp.title, next + 1, cp.segments.len());
            cp.current = next;
            let hold = next + 1 == cp.segments.len();
            if self.play_gc_file(segment.replay(), Some(segment.bytes), seg_title, 0, hold, None) {
                self.combined_playback = Some(cp);
            }
            return true;
        }
        let n = cp.segments.len();
        if cp.continuity_mismatch {
            self.error = Some(format!(
                "Watched {} ({n} segments). Continuity check flagged a mismatch between segments.",
                cp.title
            ));
        } else if cp.all_verified {
            self.notice = Some(format!(
                "Verified: each of the {n} parts of {} played from start to end just as it was recorded.",
                cp.title
            ));
        } else {
            self.notice = Some(format!("Finished watching {} ({n} segments).", cp.title));
        }
        true
    }

    pub(crate) fn stop_pc_replay(&mut self) {
        if let Some(playback) = &mut self.pc_playback {
            playback.stopping = true;
            if let Some(game) = &playback.game {
                game.stop("stopped");
            }
        }
    }

    pub(crate) fn pc_replay_started(&mut self, started: Result<(Box<pc_watch::Run>, pc::ReplayGame), String>) {
        match started {
            Ok((run, game)) => {
                if let Some(playback) = &mut self.pc_playback {
                    if playback.stopping {
                        game.stop("stopped");
                    } else {
                        self.pc_preparer.now(run.jobs());
                    }
                    self.notice = self.notice.take().or_else(|| run.note.clone());
                    playback.trusted = run.trusted();
                    playback.run = Some(run);
                    playback.game = Some(game);
                } else {
                    game.stop("stopped");
                }
            }
            Err(why) => {
                self.pc_playback = None;
                self.error = Some(why);
            }
        }
    }

    pub(crate) fn pc_replay_status(&mut self, status: String, detail: String) {
        if let Some(playback) = &mut self.pc_playback {
            let run = playback.run.as_mut();
            match status.as_str() {
                "transport" => _ = run.map(|run| run.set_speed(detail.parse().ok())),
                "controls" => _ = run.map(|run| run.set_hidden(detail == "hidden")),
                "part" => _ = run.map(|run| run.entered(detail.parse().unwrap_or(0))),
                "mismatch" => _ = playback.mismatch.get_or_insert(detail),
                "corrected" => playback.corrections.push(detail),
                _ => (playback.status, playback.detail) = (status, detail),
            }
        }
    }

    pub(crate) fn pc_prepare_status(&mut self, id: u64, status: String, detail: String) {
        if let Some(path) = self.pc_preparer.status(id, &status, detail.clone()) {
            let watched = |p: &&mut PcPlayback| p.run.as_ref().is_some_and(|run| run.has(&path));
            if let Some(playback) = self.pc_playback.as_mut().filter(watched) {
                playback.mismatch.get_or_insert(detail);
            }
        }
    }

    pub(crate) fn replay_exited(&mut self, code: Option<i32>) {
        if let Some(playback) = self.playback.take() {
            // One that had no states yet was filled in while it was open, or was closed before that was done.
            if playback.plan.keep {
                self.prepare_replay(playback.plan.path.clone());
            }
            let finished = playback.watched.verified && playback.watched.status != "ended";
            if playback.stopping {
                self.combined_playback = None;
                if finished {
                    self.notice = Some(verified_replay(&playback.title));
                }
                return;
            }
            let reason = playback.watched.reason(code);
            let damaged = !ended_well(&reason);
            if self.advance_combined_gc_playback(&reason, damaged, &playback.game.log) {
                return;
            }
            if damaged {
                self.error = Some(format!(
                    "The replay stopped: {reason}. Log: {}",
                    playback.game.log.display()
                ));
            } else if playback.watched.verified {
                self.notice = Some(verified_replay(&playback.title));
            }
        }
    }
}
