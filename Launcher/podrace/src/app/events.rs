//! What the window does about each event.

use crate::*;

impl App {
    pub(crate) fn handle(&mut self, event: Event) {
        // A game from an earlier run (stopped while a newer one started) can still report its
        // status or exit; that must not end or relabel the current run.
        if link_generation(&event).is_some_and(|generation| generation != self.run_generation) {
            return;
        }
        match event {
            Event::Server(generation, msg) if generation == self.room_generation => {
                self.on_server(msg);
            }
            Event::Disconnected(generation, reason)
                if generation == self.room_generation && self.lobby.is_some() => self.room_lost(reason),
            Event::Server(..) | Event::Disconnected(..) => {}
            Event::Update(status) => self.update = Some(status),
            Event::OwnWine(kind, status) => self.own_wine_status(kind, status),
            Event::News(answer) => self.news_read(answer),
            Event::KeptNews(json) => self.kept_news_read(&json),
            Event::PcStarted(started) => self.pc_started(started),
            Event::PcSoloExited => {
                self.poll_pc_game();
            }
            Event::PcLinkStarted(generation, started) => self.pc_link_started(generation, started),
            Event::PcReplayStarted(started) => self.pc_replay_started(started),
            Event::PcReplayStatus(status, detail) => self.pc_replay_status(status, detail),
            Event::PcReplayExited(code) => {
                pc_saves::cleanup(&pc_saves::playback_dir(&self.dirs.data));
                self.pc_replay_exited(code);
            }
            Event::LiveStarted(started) => self.live_started(started),
            Event::LiveStatus(status, detail) => self.live_status(status, detail),
            Event::LiveExited(code) => self.live_exited(code),
            Event::PcPrepareStarted(id, started) => {
                if let Err(why) = &started {
                    self.log.push(format!("Couldn't prepare a PC replay for jumps: {why}"));
                }
                self.pc_preparer.started(id, started);
            }
            Event::PcPrepareStatus(id, status, detail) => self.pc_prepare_status(id, status, detail),
            Event::PcPrepareExited(id) => self.pc_preparer.exited(id, &self.dirs.data),
            Event::PcPrepareAhead(jobs) => self.pc_preparer.ahead(jobs),
            // Other runs may have changed the saves since.
            Event::PcReplayLeft(path) => self.finalize_pc_replay(path, false, None),
            Event::PcReplayFinalized(path, closed, result) => self.pc_replay_finalized(path, closed, result),
            Event::OldPcReplaysScanned(paths, combined) => self.old_pc_replays_scanned(paths, combined),
            Event::OldPcReplayPacked(path, outcome) => self.old_pc_replay_packed(path, outcome),
            Event::OldPcReplaysRestamped => self.pc_pack.restamping = false,
            Event::PcReplaysListed(generation, list, combined, suggestions) => {
                self.pc_replays_loading = false;
                if generation == self.pc_replays_generation {
                    self.pc_replays = Some(list);
                    self.pc_combined = combined;
                    self.pc_suggestions = suggestions;
                    self.replays_changed();
                }
            }
            Event::Adapter(status) => {
                self.adapter_reading = false;
                self.adapter_read_at = Some(std::time::Instant::now());
                self.adapter = Some(status);
            }
            Event::AdapterApplied(change, result) => self.adapter_applied(change, result),
            Event::ReplaysListed(generation, list) => self.replays_listed(generation, list),
            Event::CheckProgress(path, fraction) => {
                if let Some(check) = self.check.as_mut().filter(|c| c.path == path) {
                    check.fraction = fraction;
                }
            }
            Event::Checked(path, result) => self.replay_checked(path, result),
            Event::ShadersFetched => {
                self.shaders_built = None;
                self.shader_prep = None;
            }
            Event::VideoReady(number, found) => {
                if number != self.video_number || self.video.is_none() {
                    return;
                }
                match found {
                    Ok((encoder, at_once, ffmpeg, run)) => self.film(encoder, at_once, ffmpeg, run),
                    Err(why) => self.video_failed(&why),
                }
            }
            Event::PcVideoStarted(number, part, started) => self.pc_video_started(number, part, started),
            Event::PcVideoStatus(number, part, status, detail) => self.pc_video_status(number, part, status, detail),
            Event::PcVideoExited(number, part, code) => self.pc_video_exited(number, part, code),
            Event::GcVideoGone(number, part) => self.gc_video_gone(number, part),
            Event::ShadersBuilt(key) => {
                // One that was replaced meanwhile says nothing about the settings now.
                if self.shader_prep.as_ref().is_some_and(|prep| prep.key == key) {
                    self.shader_prep = None;
                    self.shaders_built = Some(key);
                }
            }
            Event::ConsoleCopied(result) => self.console_copied(result),
            Event::RecorderInstalled(result) => {
                self.installing_recorder = false;
                match result {
                    Ok(()) => {
                        self.invalidate_replays();
                        self.load_replays();
                    }
                    Err(why) => self.error = Some(why),
                }
            }
            Event::SdSignature(generation, signature) => self.sd_signature_read(generation, signature),
            Event::GameSignal(_, data) => {
                if let Some(lobby) = &mut self.lobby {
                    if !lobby.offline {
                        lobby.room.send(ClientMsg::Signal { data });
                    } else if lobby.held_signals.len() < MAX_HELD_SIGNALS {
                        lobby.held_signals.push(data);
                    }
                }
            }
            Event::GameReplay(kind, path) => self.game_replay(kind, path),
            Event::GameStatus(game::Kind::Solo, status, detail) => {
                if let Some(solo) = &mut self.solo {
                    // A solo game says nothing after its last shader, so that one ends the wait.
                    (solo.status, solo.detail) =
                        if shaders_done(&status, &detail) { ("starting".into(), String::new()) } else { (status, detail) };
                }
            }
            Event::GameExited(game::Kind::Solo, code) => self.solo_exited(code),
            Event::GameStatus(game::Kind::Live, status, detail) => self.live_status(status, detail),
            Event::GameExited(game::Kind::Live, code) => self.live_exited(code),
            Event::GameStatus(game::Kind::Replay, status, detail) => {
                if let Some(playback) = &mut self.playback {
                    playback.watched.note(status, detail);
                }
            }
            Event::GameExited(game::Kind::Replay, code) => self.replay_exited(code),
            Event::GameStatus(game::Kind::Link(_), status, detail) => self.link_status(status, detail),
            Event::GameExited(game::Kind::Link(_), code) => self.link_exited(code),
        }
    }

    pub(crate) fn adapter_applied(&mut self, change: adapter::Change, result: Result<adapter::Applied, String>) {
        self.adapter_applying = false;
        self.adapter_choice = None;
        self.adapter_read_at = None;
        match (change, result) {
            (adapter::Change::Rate(hz), Ok(applied)) => {
                let done = if hz == adapter::STOCK_HZ {
                    "The adapter is back to its own 125 Hz.".to_string()
                } else {
                    format!("The adapter now polls at {hz} Hz.")
                };
                self.notice = Some(match applied {
                    adapter::Applied::Done => done,
                    adapter::Applied::NeedsRestart => {
                        format!("{done} Restart Windows to finish.")
                    }
                });
            }
            (adapter::Change::UpdateDriver, Ok(applied)) => {
                self.notice = Some(match applied {
                    adapter::Applied::Done => {
                        format!("hidusbf is updated to {}.", adapter::BUNDLED_VERSION)
                    }
                    adapter::Applied::NeedsRestart => format!(
                        "hidusbf {} is copied in. Restart Windows to finish.",
                        adapter::BUNDLED_VERSION
                    ),
                });
            }
            (adapter::Change::InstallWinUsb, Ok(applied)) => {
                self.notice = Some(match applied {
                    adapter::Applied::Done => "WinUSB setup finished.".into(),
                    adapter::Applied::NeedsRestart => {
                        "Restart Windows to finish installing WinUSB.".into()
                    }
                });
            }
            (_, Err(e)) => self.error = Some(e),
        }
    }
}
