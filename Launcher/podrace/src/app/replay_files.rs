//! The Replays page's lists: loading, checking, importing, exporting and deleting.

use crate::jump_files::Jumps;
use crate::*;

impl App {
    pub(crate) fn load_pc_replays(&mut self) {
        if self.pc_replays.is_some() || self.pc_replays_loading || !self.pc_replay_finalizers.is_empty() {
            return;
        }
        self.pc_replays_loading = true;
        let generation = self.pc_replays_generation;
        let data = self.dirs.data.clone();
        let restamp = std::mem::take(&mut self.pc_pack.restamp);
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            pc_replays::restamp_indexes(&data, &restamp);
            let recordings = pc_replays::recordings(&data);
            let root = pc_replays::root(&data);
            let combined = combined_runs::list(&root, combined_runs::Platform::Pc);
            let mut suggestions = combined_runs::detect_chains_from_pc(&root, &recordings, &combined);
            let mut list = pc_replays::together(recordings);
            let deleted = attempts::Deleted::load(&root);
            list.iter_mut().for_each(|run| run.mark_deleted(&deleted));
            // Those that are one run already need nothing.
            suggestions.retain(|chain| {
                let whole = |run: &pc_replays::PcReplay| {
                    let paths = run.paths();
                    chain.paths.iter().all(|path| paths.contains(path))
                };
                !list.iter().any(whole)
            });
            if events
                .send(Event::PcReplaysListed(generation, list, combined, suggestions))
                .is_ok()
            {
                wake();
            }
        });
    }

    pub(crate) fn invalidate_pc_replays(&mut self) {
        self.pc_replays = None;
        self.pc_replays_generation += 1;
    }

    /// `closed`: the game ended by itself, so its replay should be whole.
    pub(crate) fn finish_pc_replay(&mut self, path: std::path::PathBuf, closed: bool, dir: Option<std::path::PathBuf>) {
        // A crashed recording may need these for reset continuity. Read them before
        // another game can change them, while the worker validates the recording itself.
        let saves = match dir {
            Some(dir) => Some(pc_saves::read(&dir)),
            None => self.pc_install().and_then(|install| install.as_ref().ok())
                .map(|install| pc_saves::solo(&install.root)),
        };
        self.finalize_pc_replay(path, closed, saves);
    }

    /// As Podrace opens: an earlier one may have closed before a game did that it was recording.
    pub(crate) fn finish_left_pc_replays(&self) {
        for path in pc_replays::left(&self.dirs.data) {
            let (events, wake) = (self.events_tx.clone(), self.wake.clone());
            std::thread::spawn(move || {
                pc_replays::wait_until_over(&path);
                if events.send(Event::PcReplayLeft(path)).is_ok() {
                    wake();
                }
            });
        }
    }

    pub(crate) fn finalize_pc_replay(
        &mut self,
        path: std::path::PathBuf,
        closed: bool,
        saves: Option<std::io::Result<pc_saves::Saves>>,
    ) {
        if self.pc_replay_finalizers.contains_key(&path) {
            return;
        }
        self.invalidate_pc_replays();
        let (data, events, wake) = (self.dirs.data.clone(), self.events_tx.clone(), self.wake.clone());
        let recording = path.clone();
        let worker = std::thread::spawn(move || {
            let result = pc_replays::finalize(&data, &recording, saves);
            if events.send(Event::PcReplayFinalized(recording, closed, result)).is_ok() {
                wake();
            }
        });
        self.pc_replay_finalizers.insert(path, worker);
    }

    pub(crate) fn load_replays(&mut self) {
        if self.replays.is_some() || self.replays_loading {
            return;
        }
        self.replays_loading = true;
        let generation = self.replays_generation;
        let root = replays::root(&self.dirs.data);
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            // First, so a card that changes while it's read is read again.
            let signature = console_replays::sd_signature();
            let mounts = sd_cards::mounts();
            let mut replays = replays::list(&root);
            let deleted = attempts::Deleted::load(&root);
            replays.iter_mut().for_each(|replay| replay.mark_deleted(&deleted));
            let roots: Vec<_> = mounts.iter().map(|m| m.root.clone()).collect();
            let (mut only_on_cards, unreadable) = console_replays::list_with_unreadable(&roots, &root, &replays);
            only_on_cards.retain(|run| !run.copied);
            let combined = combined_runs::list(&root, combined_runs::Platform::Gc);
            let suggestions = combined_runs::detect_chains_from_gc(&root, &replays, &combined);
            replays.extend(only_on_cards.iter().map(console_replays::Run::replay));
            replays::sort(&mut replays);
            let cards = sd_cards::cards(&mounts);
            let list = ReplayList { replays, cards, only_on_cards, unreadable, combined, suggestions, signature };
            if events.send(Event::ReplaysListed(generation, list)).is_ok() {
                wake();
            }
        });
    }

    /// Finds the best chapters, after a list was read.
    pub(crate) fn replays_changed(&mut self) {
        self.find_best();
        let gone = |s: &StartFrom| !s.key.path.is_file();
        if self.start_from.as_ref().is_some_and(gone) {
            self.start_from = None;
        }
    }

    /// Starts the next check when nothing else runs, and stops one when something does. It goes on from
    /// there later.
    pub(crate) fn run_checks(&mut self) {
        if self.busy() {
            if let Some(check) = self.check.take() {
                self.to_check.push_front(check.path);
            }
            return;
        }
        if self.check.is_some() || self.to_check.is_empty() || self.settings.disc.is_none() {
            return;
        }
        let path = self.to_check.pop_front().unwrap();
        let Some(mut replay) = replays::load(&path) else { return };
        replay.mark_deleted(&attempts::Deleted::load(path.parent().unwrap_or(&path)));
        let attempt = replay.to_check().cloned();
        let started = self.replay_plan(&replay, attempt, 0, false).and_then(|(plan, _)| {
            let (events, wake, of) = (self.events_tx.clone(), self.wake.clone(), path.clone());
            let progress = move |fraction| {
                let _ = events.send(Event::CheckProgress(of.clone(), fraction));
                wake();
            };
            let (events, wake, of) = (self.events_tx.clone(), self.wake.clone(), path.clone());
            let done = move |result| {
                let _ = events.send(Event::Checked(of, result));
                wake();
            };
            game::Checker::start(&self.settings, &self.dirs.user, &plan, progress, done)
        });
        match started {
            Ok(checker) => self.check = Some(RunningCheck { path, fraction: 0.0, _checker: checker }),
            Err(why) if self.unasked.remove(&path) => self.log.push(format!("Couldn't prepare that replay: {why}")),
            Err(why) => self.error = Some(format!("Couldn't check that replay: {why}")),
        }
    }

    pub(crate) fn check_replay(&mut self, path: std::path::PathBuf) {
        self.unasked.remove(&path);
        let checking = self.check.as_ref().is_some_and(|c| c.path == path);
        if !checking && !self.to_check.contains(&path) {
            self.to_check.push_back(path);
        }
    }

    /// Stores the moments of a new recording to jump to, once nothing else runs.
    pub(crate) fn prepare_replay(&mut self, path: std::path::PathBuf) {
        if replays::load(&path).is_some_and(|r| r.frames > 600 && !r.is_load_test()) {
            self.queue_prepare(path);
        }
    }

    pub(crate) fn queue_prepare(&mut self, path: std::path::PathBuf) {
        if !self.to_check.contains(&path) {
            self.unasked.insert(path.clone());
            self.to_check.push_back(path);
        }
    }

    pub(crate) fn cancel_check(&mut self, path: &std::path::Path) {
        self.unasked.remove(path);
        self.to_check.retain(|p| p != path);
        if self.check.as_ref().is_some_and(|c| c.path == path) {
            self.check = None;
        }
    }

    /// Whether the open page lists the replays on SD cards.
    pub(crate) fn shows_sd_replays(&self) -> bool {
        self.page == Page::Replays && !self.settings.play_pc
    }

    /// Looks for a changed SD card in the background, at most every two seconds, while the GameCube
    /// Replays page is open and its list has been read.
    pub(crate) fn poll_sd_cards(&mut self, ctx: &egui::Context) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(2);
        if !self.shows_sd_replays() || self.last_sd_signature.is_none() {
            return;
        }
        // Wakes an idle window for the next look.
        ctx.request_repaint_after(EVERY);
        let fresh = self.sd_checked_at.is_some_and(|at| at.elapsed() < EVERY);
        if self.sd_checking || self.replays_loading || fresh {
            return;
        }
        self.sd_checking = true;
        let generation = self.replays_generation;
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let signature = console_replays::sd_signature();
            if events.send(Event::SdSignature(generation, signature)).is_ok() {
                wake();
            }
        });
    }

    pub(crate) fn invalidate_replays(&mut self) {
        self.replays = None;
        self.replays_generation += 1;
    }

    pub(crate) fn finish_replay(&mut self, path: std::path::PathBuf) {
        if let Err(error) = replays::finish(&path) {
            self.log
                .push(format!("Couldn't finalize the replay: {error}"));
        }
        self.invalidate_replays();
        self.prepare_replay(path);
    }

    /// Plays recordings unseen while nothing else runs, or alongside the one being watched.
    pub(crate) fn prepare_pc_replays(&mut self) {
        if self.pc_playback.is_none() && self.busy() {
            self.pc_preparer.pause();
            return;
        }
        if !self.pc_preparer.has_room() {
            return;
        }
        if self.pc_mods.found.is_none() {
            self.load_mods(RoomMode::Pc);
        }
        if let Some(Ok(setup)) = self.pc_setup() {
            self.pc_preparer.start(&setup, &self.events_tx, &self.wake);
        }
    }

    /// Packs older uncompressed PC recordings one at a time while nothing else runs, and pauses when
    /// anything starts. Never reloads the Replays list.
    pub(crate) fn pack_old_pc_replays(&mut self) {
        const RESTAMP_BATCH: usize = 64;
        let busy = self.busy()
            || !self.pc_replay_finalizers.is_empty()
            || self.pc_replays_loading
            || self.pc_preparer.busy()
            || self.check.is_some()
            || self.shader_prep.is_some()
            || self.sharing.is_some()
            || self.console_copy.is_some();
        if busy {
            self.pc_pack.pause();
            return;
        }
        if self.pc_pack.scanning || self.pc_pack.running.is_some() || self.pc_pack.restamping {
            return;
        }
        if self.pc_pack.pending_scan {
            self.pc_pack.pending_scan = false;
            self.pc_pack.scanning = true;
            let (data, events, wake) = (self.dirs.data.clone(), self.events_tx.clone(), self.wake.clone());
            std::thread::spawn(move || {
                let (paths, combined) = pc_replays::scan_old_to_pack(&data);
                if events.send(Event::OldPcReplaysScanned(paths, combined)).is_ok() {
                    wake();
                }
            });
            return;
        }
        if !self.pc_pack.restamp.is_empty()
            && (self.pc_pack.stopped || self.pc_pack.queue.is_empty() || self.pc_pack.restamp.len() >= RESTAMP_BATCH)
        {
            self.pc_pack.restamping = true;
            let changes = std::mem::take(&mut self.pc_pack.restamp);
            let (data, events, wake) = (self.dirs.data.clone(), self.events_tx.clone(), self.wake.clone());
            std::thread::spawn(move || {
                pc_replays::restamp_indexes(&data, &changes);
                if events.send(Event::OldPcReplaysRestamped).is_ok() {
                    wake();
                }
            });
            return;
        }
        if self.pc_pack.stopped {
            return;
        }
        let Some(path) = self.pc_pack.queue.pop_front() else {
            return;
        };
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (data, combined, events, wake) = (
            self.dirs.data.clone(),
            self.pc_pack.combined.clone(),
            self.events_tx.clone(),
            self.wake.clone(),
        );
        let (worker_path, worker_cancel) = (path.clone(), cancel.clone());
        let handle = std::thread::spawn(move || {
            let outcome = pc_replays::pack_old_one(&data, &worker_path, &combined, &worker_cancel);
            if events.send(Event::OldPcReplayPacked(worker_path, outcome)).is_ok() {
                wake();
            }
        });
        self.pc_pack.running = Some(PackingFile { path, cancel, handle });
    }

    pub(crate) fn old_pc_replays_scanned(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        combined: std::collections::HashSet<String>,
    ) {
        self.pc_pack.scanning = false;
        self.pc_pack.queue = paths.into();
        self.pc_pack.combined = combined;
    }

    pub(crate) fn old_pc_replay_packed(&mut self, path: std::path::PathBuf, outcome: pc_replays::OldPackOutcome) {
        let ours = self.pc_pack.running.take_if(|r| r.path == path).is_some();
        match outcome {
            pc_replays::OldPackOutcome::Packed { size, sha256 } if ours => {
                self.pc_pack.restamp.insert(path, (size, sha256));
            }
            pc_replays::OldPackOutcome::Cancelled if ours && !self.pc_pack.stopped => {
                self.pc_pack.queue.push_front(path);
            }
            pc_replays::OldPackOutcome::Stop => {
                self.pc_pack.stopped = true;
                self.pc_pack.queue.clear();
            }
            _ => {}
        }
    }

    /// Deletes an attempt of a recording that has others, which its files stay for. They go with the last of them.
    pub(crate) fn delete_attempt(&mut self, key: &attempts::RunKey) -> std::io::Result<()> {
        let folder = key.path.parent().unwrap_or(&key.path).to_owned();
        let mut deleted = attempts::Deleted::load(&folder);
        let pc = self.settings.play_pc;
        let (attempts, files) = if pc {
            let Some(run) = self.pc_replays.iter().flatten().find(|run| run.path == key.path) else { return Ok(()) };
            (&run.attempts, run.paths())
        } else {
            let Some(replay) = self.replays.iter().flatten().find(|replay| replay.path == key.path) else { return Ok(()) };
            (&replay.attempts, vec![replay.path.clone()])
        };
        let Some(attempt) = attempts.iter().find(|a| a.number == key.attempt) else { return Ok(()) };
        if attempts.iter().all(|a| a.deleted || a.number == key.attempt) {
            if pc {
                self.delete_pc_run(&files)?;
            } else {
                files.iter().try_for_each(|path| self.delete_gc_replay(path))?;
            }
        } else {
            let run = self.pc_replays.iter().flatten().find(|run| pc && run.path == key.path);
            let (file, chosen) = run.map_or((&*key.path, attempt.chosen), |run| run.place(attempt.chosen));
            deleted.add(file, chosen);
        }
        deleted.save(&folder)
    }

    /// A GameCube recording, its check and the file for jumps.
    pub(crate) fn delete_gc_replay(&self, path: &std::path::Path) -> std::io::Result<()> {
        let jumps = Jumps::gc(&self.dirs.user, path);
        replays::delete(path)?;
        drop(jumps.map(Jumps::delete));
        Ok(())
    }

    /// Everything that there is of a recorded run.
    /// One file that can't be removed doesn't keep the others: half a run is worse than none of it.
    pub(crate) fn delete_pc_run(&mut self, paths: &[std::path::PathBuf]) -> std::io::Result<()> {
        let mut result = Ok(());
        for path in paths {
            self.pc_preparer.forget(path);
            self.pc_pack.forget(path);
            let jumps = Jumps::pc(&self.dirs.data, path);
            match pc_replays::delete(path) {
                Ok(()) => drop(jumps.map(Jumps::delete)),
                Err(e) if e.kind() != std::io::ErrorKind::NotFound && result.is_ok() => result = Err(e),
                _ => {}
            }
        }
        result
    }

    pub(crate) fn save_combined_run(
        &mut self,
        platform: combined_runs::Platform,
        paths: &[std::path::PathBuf],
        title: Option<&str>,
    ) {
        self.error = None;
        let root = match platform {
            combined_runs::Platform::Gc => replays::root(&self.dirs.data),
            combined_runs::Platform::Pc => {
                paths.iter().for_each(|path| self.pc_pack.forget(path));
                pc_replays::root(&self.dirs.data)
            }
        };
        match combined_runs::create(&root, platform, paths, title) {
            Ok(run) => {
                let extra = run
                    .manifest
                    .any_percent
                    .as_ref()
                    .map(|ap| format!(" · Any% {}", replays::format_split_time(ap.gameplay_frames, platform == combined_runs::Platform::Gc)))
                    .unwrap_or_default();
                self.notice = Some(format!(
                    "Saved combined run \"{}\" ({} segments{extra}).",
                    run.manifest.title,
                    run.manifest.segments.len()
                ));
                self.combine_picker = None;
                let hashes = run.segment_hashes();
                self.open_combined_rooms = Some(run.path);
                match platform {
                    combined_runs::Platform::Gc => {
                        self.invalidate_replays();
                        self.load_replays();
                    }
                    combined_runs::Platform::Pc => {
                        self.pc_pack.combined.extend(hashes);
                        self.invalidate_pc_replays();
                        self.load_pc_replays();
                    }
                }
            }
            Err(e) => self.error = Some(format!("Couldn't combine replays: {e}")),
        }
    }

    /// Adds the picked files, and says what didn't work of them.
    pub(crate) fn import_replays(&mut self, files: &[std::path::PathBuf]) {
        let (journals, others): (Vec<_>, Vec<_>) = files.iter().partition(|file| console_replays::journal(file));
        let mut failed = Vec::new();
        let name = |file: &std::path::Path| file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        for file in others {
            self.import_any_replay(file);
            failed.extend(self.error.take().map(|why| (name(file), why)));
        }
        let mut runs = Vec::new();
        for file in journals {
            match console_replays::read(file) {
                Ok(run) => runs.push(run),
                Err(e) => failed.push((name(file), format!("Couldn't read that recording: {e}"))),
            }
        }
        self.copy_recordings(runs);
        self.error = match failed.as_slice() {
            [] => self.error.take(),
            [(_, why)] if files.len() == 1 => Some(why.clone()),
            [(file, why)] => Some(format!("{file}: {why}")),
            [(file, why), more @ ..] => Some(format!("{} files weren't added. {file}: {why}", more.len() + 1)),
        };
        if files.len() > failed.len() + 1 && self.notice.is_some() {
            self.notice = Some(format!("Added {} files.", files.len() - failed.len()));
        }
    }

    pub(crate) fn import_any_replay(&mut self, src: &std::path::Path) {
        self.error = None;
        if src.extension().and_then(|e| e.to_str()) == Some(combined_runs::EXTENSION) {
            match combined_runs::import(
                src,
                &replays::root(&self.dirs.data),
                &pc_replays::root(&self.dirs.data),
            ) {
                Ok((run, temp, paths)) => {
                    self.notice = Some(format!(
                        "Imported combined run \"{}\" ({} segments).",
                        run.manifest.title,
                        run.manifest.segments.len()
                    ));
                    match run.manifest.platform {
                        combined_runs::Platform::Gc => {
                            self.invalidate_replays();
                            self.load_replays();
                        }
                        combined_runs::Platform::Pc => {
                            self.pc_pack.combined.extend(run.segment_hashes());
                            self.pc_preparer.imported_run(&self.dirs.data, temp, paths);
                            self.invalidate_pc_replays();
                            self.load_pc_replays();
                        }
                    }
                }
                Err(e) => self.error = Some(format!("Couldn't import combined run: {e}")),
            }
            return;
        }
        if console_replays::journal(src) {
            match console_replays::read(src) {
                Ok(run) => self.copy_recordings(vec![run]),
                Err(e) => self.error = Some(format!("Couldn't read that recording: {e}")),
            }
            return;
        }
        if replays::is_replay(src) {
            match replays::import(src, &replays::root(&self.dirs.data)) {
                Ok(path) => {
                    self.prepare_replay(path);
                    self.notice = Some("Added the replay to GameCube Replays.".into());
                    self.invalidate_replays();
                    self.load_replays();
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    self.error = Some("There's already a replay with that name in GameCube Replays.".into())
                }
                Err(e) => self.error = Some(format!("Couldn't import the replay: {e}")),
            }
            return;
        }
        self.import_pc_replay(src);
    }

    /// Copies console recordings to this computer in the background.
    pub(crate) fn copy_recordings(&mut self, mut runs: Vec<console_replays::Run>) {
        if runs.is_empty() {
            return;
        }
        if self.console_copy.is_some() {
            self.error = Some("Podrace is still copying recordings. Try again when it's done.".into());
            return;
        }
        // Oldest first, as the list goes by when they were copied if the Wii's clock was wrong.
        runs.sort_by_key(|run| (run.started, run.number));
        let root = replays::root(&self.dirs.data);
        let events = self.events_tx.clone();
        let wake = self.wake.clone();
        self.console_copy = Some(std::thread::spawn(move || {
            let mut copied = Copied::default();
            let mut batch = console_replays::Importer::new(&root);
            for run in &runs {
                match batch.import(run) {
                    Ok(path) => copied.paths.push((path, run.frames > 600 && !run.load_test)),
                    // The card may be gone, which goes for all of them.
                    Err(e) => copied.error = Some(format!("Couldn't copy recording {}: {e}", run.number)),
                }
            }
            batch.finish();
            if events.send(Event::ConsoleCopied(copied)).is_ok() {
                wake();
            }
        }));
    }

    /// Copies what is new on a card. A copy that was deleted stays deleted, and one that failed isn't
    /// tried again and again.
    pub(crate) fn copy_new_from_cards(&mut self) {
        if self.console_copy.is_some() {
            return;
        }
        let new = |run: &&console_replays::Run| !run.copied_before && !self.copy_tried.contains(&run.id);
        let runs: Vec<_> = self.only_on_cards.iter().filter(new).cloned().collect();
        self.copy_tried.extend(runs.iter().map(|run| run.id.clone()));
        self.copy_recordings(runs);
    }

    /// Puts a recorder on this card in the background.
    pub(crate) fn install_recorder(&mut self, card: std::path::PathBuf, way: sd_cards::Way) {
        let Some(src) = sd_cards::bundled(way) else {
            self.save_recorder(way);
            return;
        };
        if std::mem::replace(&mut self.installing_recorder, true) {
            return;
        }
        self.error = None;
        let (events, wake) = (self.events_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let result = sd_cards::install(way, &src, &card)
                .map_err(|e| format!("Couldn't copy {}. {}", way.name(), sd_cards::why(&e)));
            if events.send(Event::RecorderInstalled(result)).is_ok() {
                wake();
            }
        });
    }

    /// Saves a GameCube replay as a file to share.
    pub(crate) fn export_gc_replay(&mut self, src: &std::path::Path, dst: &std::path::Path) {
        self.error = None;
        let result = if console_replays::journal(src) {
            console_replays::read(src).and_then(|run| console_replays::save(&run, dst))
        } else {
            replays::export(src, dst)
        };
        match result {
            Ok(()) => self.notice = Some(format!("Exported the replay to {}.", dst.display())),
            Err(e) => self.error = Some(format!("Couldn't export the replay: {e}")),
        }
    }

    /// Saves one attempt of a console recording as a file to share.
    pub(crate) fn export_attempt(
        &mut self,
        replay: &replays::Replay,
        attempt: &attempts::Attempt,
        dst: &std::path::Path,
    ) {
        self.error = None;
        match console_replays::save_attempt(replay, attempt, dst) {
            Ok(()) => {
                self.notice = Some(format!("Exported attempt {} to {}.", attempt.number, dst.display()));
                // It may have been saved among them.
                self.invalidate_replays();
                self.load_replays();
            }
            Err(e) => self.error = Some(format!("Couldn't export attempt {}: {e}", attempt.number)),
        }
    }

    pub(crate) fn import_pc_replay(&mut self, src: &std::path::Path) {
        self.error = None;
        match pc_replays::import(src, &pc_replays::root(&self.dirs.data)) {
            Ok(dst) => {
                let name = dst
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("the replay");
                self.notice = Some(format!("Imported {name}."));
                self.pc_preparer.imported(&self.dirs.data, dst);
                self.invalidate_pc_replays();
                self.load_pc_replays();
            }
            Err(why) => self.error = Some(format!("Couldn't import replay: {why}")),
        }
    }

    /// One recording is a file of its own, and several make an archive.
    pub(crate) fn export_pc_replay(&mut self, paths: &[std::path::PathBuf], dst: &std::path::Path) {
        self.error = None;
        let result = match paths {
            [one] => pc_replays::export(one, dst),
            _ => combined_runs::export_paths(combined_runs::Platform::Pc, paths, dst),
        };
        match result {
            Ok(()) => self.notice = Some(format!("Exported replay to {}.", dst.display())),
            Err(e) => self.error = Some(format!("Couldn't export replay: {e}")),
        }
    }

    /// Saves a console recorder where the player picks, or opens its download page if this copy of
    /// Podrace came without it.
    pub(crate) fn save_recorder(&mut self, way: sd_cards::Way) {
        match way {
            sd_cards::Way::Wii => self.save_wii_app(),
            sd_cards::Way::Swiss => self.save_console_dol(),
        }
    }

    /// Podrace for Wii goes in a folder of its own, so the player picks the card.
    fn save_wii_app(&mut self) {
        self.error = None;
        let way = sd_cards::Way::Wii;
        let Some(src) = sd_cards::bundled(way) else {
            open_url(sd_cards::WII_RELEASES);
            self.notice = Some("Get podrace-wii.zip from the page that opened, and unzip it onto the SD card.".into());
            return;
        };
        let dialog = rfd::FileDialog::new().set_title("Choose your SD card");
        self.ask(move || dialog.pick_folder(), move |app, card| match sd_cards::install(way, &src, &card) {
            Ok(()) => {
                let at = card.join(sd_cards::WII_APP);
                app.notice =
                    Some(format!("Saved Podrace for Wii to {}. Eject the card before you take it out.", at.display()))
            }
            Err(e) => app.error = Some(format!("Couldn't save Podrace for Wii. {}", sd_cards::why(&e))),
        });
    }

    fn save_console_dol(&mut self) {
        self.error = None;
        let Some(src) = sd_cards::bundled(sd_cards::Way::Swiss) else {
            open_url(&format!("https://github.com/{}/releases", update::REPO));
            self.notice = Some("Get podrace.dol from the releases page that opened.".into());
            return;
        };
        let dialog = rfd::FileDialog::new()
            .set_title("Save podrace.dol to your SD card")
            .set_file_name("podrace.dol")
            .add_filter("GameCube DOL", &["dol"]);
        self.ask(move || dialog.save_file(), move |app, dst| match copy_to_card(&src, &dst) {
            Ok(()) => {
                app.notice = Some(format!(
                    "Saved podrace.dol to {}. Eject the card before you take it out.",
                    dst.display()
                ))
            }
            Err(e) => app.error = Some(format!("Couldn't save podrace.dol: {e}")),
        });
    }

    pub(crate) fn export_combined_run(&mut self, src: &std::path::Path, dst: &std::path::Path) {
        self.error = None;
        match combined_runs::export(src, dst) {
            Ok(()) => {
                self.notice = Some(format!("Exported combined run to {}.", dst.display()));
            }
            Err(e) => self.error = Some(format!("Couldn't export combined run: {e}")),
        }
    }

    pub(crate) fn replays_listed(&mut self, generation: u64, list: ReplayList) {
        self.replays_loading = false;
        if generation == self.replays_generation {
            self.replays = Some(list.replays);
            self.only_on_cards = list.only_on_cards;
            self.unreadable_on_cards = list.unreadable;
            self.cards = list.cards;
            self.gc_combined = list.combined;
            self.gc_suggestions = list.suggestions;
            self.last_sd_signature = Some(list.signature);
            self.sd_checked_at = Some(std::time::Instant::now());
            self.replays_changed();
            if self.settings.copy_from_cards {
                self.copy_new_from_cards();
            }
        }
    }

    pub(crate) fn replay_checked(&mut self, path: std::path::PathBuf, result: Result<checks::Check, String>) {
        let ours = self.check.as_ref().is_some_and(|c| c.path == path);
        if ours {
            self.check = None;
        }
        let asked = !self.unasked.remove(&path);
        // Not for a recording on a card, or part of a combined run.
        if path.parent() != Some(&replays::root(&self.dirs.data)) || !path.is_file() {
            return;
        }
        match result.and_then(|check| check.save(&path).map_err(|e| e.to_string())) {
            Ok(()) => {
                self.invalidate_replays();
                if self.shows_sd_replays() {
                    self.load_replays();
                }
            }
            Err(why) if ours && asked => self.error = Some(format!("Couldn't check that replay: {why}")),
            Err(_) => {}
        }
    }

    pub(crate) fn console_copied(&mut self, result: Copied) {
        self.console_copy = None;
        let Copied { paths, error } = result;
        if !paths.is_empty() {
            let what = if paths.len() == 1 { "a recording".into() } else { format!("{} recordings", paths.len()) };
            self.notice = Some(format!("Copied {what} from the Wii."));
            self.invalidate_replays();
            self.load_replays();
        }
        for (path, prepare) in paths {
            if prepare {
                self.queue_prepare(path);
            }
        }
        if error.is_some() {
            self.error = error;
        }
    }

    pub(crate) fn sd_signature_read(&mut self, generation: u64, signature: u64) {
        self.sd_checking = false;
        self.sd_checked_at = Some(std::time::Instant::now());
        // An answer from before the list was last read says nothing about it.
        if generation == self.replays_generation
            && !self.replays_loading
            && self.shows_sd_replays()
            && self.last_sd_signature.is_some_and(|last| last != signature)
        {
            self.invalidate_replays();
            self.load_replays();
        }
    }
}
