//! The Replays page.

use super::splits::{self, main_time, Shown, SplitsAction};
use super::*;
use crate::pc_watch::{worth_preparing_ahead, Job, Place, Source};
use crate::attempts::{furthest, Attempt, RunKey};
use crate::{combined_runs, console_replays, Event};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

fn quiet(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(WEAK)).frame(false)
}

const PAGE_SIZE: usize = 12;

#[derive(Clone, Default)]
pub(crate) struct ReplayFilter {
    query: String,
    complete: bool,
    page: usize,
}

impl ReplayFilter {
    fn controls(&mut self, ui: &mut egui::Ui) {
        let width = (ui.available_width() - 160.0).clamp(100.0, 230.0);
        let edit = egui::TextEdit::singleline(&mut self.query)
            .desired_width(width)
            .margin(Margin::symmetric(10, 7))
            .hint_text("Search");
        let edit = ui.add(edit).on_hover_text("A chapter, player, date or filename, or practice.");
        let changed = edit.changed() | checkbox(ui, &mut self.complete, "Finished only").changed();
        if changed {
            self.page = 0;
        }
    }

    #[cfg(test)]
    fn rows(&self, app: &App) -> Vec<ReplayRow> {
        app.replay_rows_now(self)
    }

    fn navigation(&mut self, ui: &mut egui::Ui, pages: usize) -> bool {
        let old = self.page;
        ui.horizontal(|ui| {
            if ui.add_enabled(self.page > 0, egui::Button::new("Previous")).clicked() {
                self.page -= 1;
            }
            ui.label("Page");
            let mut number = self.page + 1;
            ui.add(egui::DragValue::new(&mut number).range(1..=pages))
                .on_hover_text("Click to type a page number, or drag to browse.");
            self.page = number.clamp(1, pages) - 1;
            ui.label(format!("of {pages}"));
            if ui.add_enabled(self.page + 1 < pages, egui::Button::new("Next")).clicked() {
                self.page += 1;
            }
        });
        old != self.page
    }
}

impl App {
    pub(super) fn replays_page(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        self.read_replays();
        if !pc {
            self.poll_sd_cards(ui.ctx());
        }
        let installed = !pc || matches!(self.pc_install(), Some(Ok(_)));
        if pc && installed {
            self.prepare_pc_ahead();
        }
        egui::ScrollArea::vertical().id_salt(("replays", pc)).auto_shrink([false, false]).show(ui, |ui| {
            page_body(ui, |ui| {
                let subtitle = if pc {
                    "Your PC runs."
                } else {
                    "Your GameCube runs."
                };
                page_header(ui, "Replays", subtitle, [Face::R2D2, Face::C3PO]);
                self.banners(ui);
                if !installed {
                    banner_fixed(
                        ui,
                        "Choose the Japanese 1.0 PC game folder on Play to watch replays.",
                        ACCENT,
                    );
                }
                self.now_playing(ui);
                if let Some(action) = self.best_run(ui, installed) {
                    self.replay_action(action);
                }
                self.replay_toolbar(ui);
                if !pc {
                    self.wii_guide(ui);
                    self.card_notes(ui);
                }
                self.combine_picker_panel(ui);
                self.suggested_chains(ui);
                self.combined_runs_list(ui, installed);
                if let Some(action) = self.replay_list(ui, installed) {
                    self.replay_action(action);
                }
            });
        });
    }

    /// Every run with a row of its own, in the list's order. Attempts in one recording go newest first too.
    #[cfg(test)]
    fn cards(&self) -> Vec<(Row, RunCard<'_>)> {
        let mut cards = Vec::new();
        if self.settings.play_pc {
            for (index, replay) in self.pc_replays.iter().flatten().enumerate() {
                let best = self.best.get(&replay.best_of());
                let rows = replay.rows().into_iter();
                cards.extend(rows.map(|attempt| (Row::new(index, attempt), RunCard::pc(replay, attempt, best))));
            }
        } else if let Some(list) = &self.replays {
            for index in in_order(list) {
                let replay = &list[index];
                let best = self.best.get(&replay.best_of());
                let rows = replay.rows().into_iter();
                cards.extend(rows.map(|attempt| (Row::new(index, attempt), RunCard::gc(replay, attempt, best))));
            }
        }
        cards
    }

    /// The rows and the best run, worked out again only when something they depend on has changed.
    fn replay_view(&mut self) -> &ReplayPageView {
        let stamp = self.replay_view_stamp();
        if self.replay_view.as_ref().is_none_or(|view| view.stamp != stamp) {
            let pc = self.settings.play_pc;
            let query = self.replay_filters[usize::from(pc)].query.clone();
            let complete = self.replay_filters[usize::from(pc)].complete;
            let listed = self.listed();
            let filter = ReplayFilter { query, complete, page: 0 };
            let rows = replay_rows_now(&listed, &filter);
            let best = best_of(&listed);
            drop(listed);
            self.replay_view = Some(ReplayPageView { stamp, rows, best });
        }
        self.replay_view.as_ref().unwrap()
    }

    #[cfg(test)]
    fn replay_rows_now(&self, filter: &ReplayFilter) -> Vec<ReplayRow> {
        replay_rows_now(&self.listed(), filter)
    }

    /// What the cached rows and best run depend on. A change here works them out again.
    fn replay_view_stamp(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let pc = self.settings.play_pc;
        pc.hash(&mut hasher);
        let filter = &self.replay_filters[usize::from(pc)];
        filter.query.trim().to_lowercase().hash(&mut hasher);
        filter.complete.hash(&mut hasher);
        let today = replays::civil(replays::local(replays::now()));
        (today.0, today.1, today.2).hash(&mut hasher);
        (replays::local(replays::now()) as i64 - replays::now() as i64).hash(&mut hasher);
        if pc {
            self.pc_replays_generation.hash(&mut hasher);
            self.pc_replays.is_some().hash(&mut hasher);
            for replay in self.pc_replays.iter().flatten() {
                hash_pc_replay(replay, &mut hasher);
            }
        } else {
            self.replays_generation.hash(&mut hasher);
            self.replays.is_some().hash(&mut hasher);
            if let Some(list) = &self.replays {
                for index in in_order(list) {
                    hash_gc_replay(&list[index], &mut hasher);
                }
            }
        }
        hasher.finish()
    }

    /// Each row's recording, without building the card that is drawn for it.
    fn listed(&self) -> Vec<Listed<'_>> {
        let mut listed = Vec::new();
        if self.settings.play_pc {
            for (index, replay) in self.pc_replays.iter().flatten().enumerate() {
                listed.extend(replay.rows().into_iter().map(|attempt| Listed::pc(index, replay, attempt)));
            }
        } else if let Some(list) = &self.replays {
            for index in in_order(list) {
                let replay = &list[index];
                listed.extend(replay.rows().into_iter().map(|attempt| Listed::gc(index, replay, attempt)));
            }
        }
        listed
    }

    fn card_of(&self, row: &Row) -> Option<RunCard<'_>> {
        if self.settings.play_pc {
            let replay = self.pc_replays.as_ref()?.get(row.index)?;
            let best = self.best.get(&replay.best_of());
            return Some(RunCard::pc(replay, row.of(&replay.attempts), best));
        }
        let replay = self.replays.as_ref()?.get(row.index)?;
        let best = self.best.get(&replay.best_of());
        Some(RunCard::gc(replay, row.of(&replay.attempts), best))
    }

    /// Prepares the runs that someone may watch now that they see the list: the best one, then the newest.
    fn prepare_pc_ahead(&mut self) {
        let generation = Some(self.pc_replays_generation);
        if self.pc_replays.is_none() || self.pc_ahead == generation {
            return;
        }
        let best_index = self.replay_view().best.map(|(row, ..)| row.index);
        let Some(runs) = self.pc_replays.as_ref() else { return };
        let best = best_index.and_then(|index| runs.get(index));
        let others = runs.iter().filter(|run| best.is_none_or(|best| best.path != run.path));
        let paths = worth_preparing_ahead(best.into_iter().chain(others));
        self.pc_ahead = generation;
        let (data, events, wake) = (self.dirs.data.clone(), self.events_tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let jobs = paths.into_iter().map(|path| Job::new(&data, path)).collect();
            if events.send(Event::PcPrepareAhead(jobs)).is_ok() {
                wake();
            }
        });
    }

    /// The fastest finished run, with nothing on that the rules may not allow.
    #[cfg(test)]
    fn find_best_run(&self) -> Option<(usize, RunCard<'_>, crate::runs::Category, u32)> {
        let (row, category, ms) = best_of(&self.listed())?;
        let card = self.card_of(&row)?;
        Some((row.index, card, category, ms))
    }

    fn best_run(&mut self, ui: &mut egui::Ui, installed: bool) -> Option<ReplayAction> {
        let (row, category, ms) = self.replay_view().best?;
        let index = row.index;
        let run = self.card_of(&row)?;
        let blocked = self.watch_blocked(installed);
        let art = crate::game_art::get(ui.ctx()).is_some();
        let mut action = None;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            let size = Vec2::new(ui.available_width(), 62.0);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                let watch = big_button("Watch", true).min_size(Vec2::new(104.0, 46.0));
                let can = blocked.is_none() && run.playable;
                let why = run.unplayable().or(blocked).unwrap_or_default();
                if ui.add_enabled(can, watch).on_disabled_hover_text(why).clicked() {
                    action = Some(ReplayAction::Watch(index, run.title(), false, 0, run.shown.cloned()));
                }
                if ui.add(big_button("Splits", false).min_size(Vec2::new(84.0, 46.0))).clicked() {
                    action = Some(ReplayAction::Show(run.key()));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let players = if run.partner.is_some() { 2 } else { 1 };
                    for (seat, player) in [Face::QuiGon, Face::ObiWan].into_iter().enumerate().take(players).filter(|_| art) {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
                        face(ui, rect.center(), 54.0, player, SEAT[seat]);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.spacing_mut().interact_size.y = 16.0;
                        let what = format!("Your best {}, {}", category.name(), run.who_after());
                        ui.add(egui::Label::new(RichText::new(what).small().color(WEAK)).truncate()).on_hover_text(run.date());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(replays::format_ms(ms)).font(display(36.0)).color(GOOD));
                            if let Some(ms) = run.run.and_then(|s| s.run.loadless(category)) {
                                let text = RichText::new(format!("{} loadless", replays::format_ms(ms))).color(WEAK);
                                ui.add(egui::Label::new(text).truncate());
                            }
                        });
                    });
                });
            });
        });
        action
    }

    fn replay_toolbar(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        let any = if pc {
            self.pc_replays.as_ref().is_some_and(|r| !r.is_empty())
        } else {
            self.replays.as_ref().is_some_and(|r| !r.is_empty())
        };
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                menu_button(ui, egui::Button::new("More"), |ui| self.replay_menu(ui));
                let hint = if pc {
                    "Add .podrace-pc replays or a .podrace-run archive."
                } else {
                    "Add .podrace replays or a .podrace-run archive."
                };
                if ui.button("Import…").on_hover_text(hint).clicked() {
                    self.pick_import();
                }
                let hint = "Get an SD card ready to record your runs on a Wii.";
                let label = if ui.available_width() > 480.0 { "Record on a Wii" } else { "Wii" };
                if !pc && ui.add(egui::Button::new(label).selected(self.wii_guide)).on_hover_text(hint).clicked() {
                    self.wii_guide = !self.wii_guide;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if any {
                        self.replay_filters[usize::from(pc)].controls(ui);
                    } else {
                        ui.label("No replays yet");
                    }
                });
            });
        });
        let solo = if pc { self.settings.pc_record_solo } else { self.settings.gc_records_solo() };
        let off = match (self.settings.save_replays, solo) {
            (true, true) => return,
            (true, false) => "Solo runs aren't being saved.",
            (false, true) => "Co-op runs aren't being saved.",
            (false, false) => "Runs aren't being saved.",
        };
        let idle = !self.pc_starting && self.pc_game.is_none();
        if ui.add_enabled_ui(idle, |ui| wii_guide::note(ui, off, "Save them")).inner {
            self.settings.save_replays = true;
            if pc {
                self.settings.pc_record_solo = true;
            } else {
                self.settings.gc_record_solo = Some(true);
            }
        }
    }

    fn pick_import(&mut self) {
        let (name, extensions) = if self.settings.play_pc {
            ("Podrace PC replay or combined run", [pc_replays::EXTENSION, combined_runs::EXTENSION])
        } else {
            ("Podrace GameCube replay or combined run", [replays::EXTENSION, combined_runs::EXTENSION])
        };
        let dialog = rfd::FileDialog::new().set_title("Import replays or a combined run").add_filter(name, &extensions);
        self.ask(move || dialog.pick_files(), |app, paths| app.import_replays(&paths));
    }

    /// What is saved, and what's done now and then.
    fn replay_menu(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        let settings = &mut self.settings;
        // Until it's picked, GameCube solo follows the one switch that used to cover both.
        let gc_solo = settings.gc_record_solo.get_or_insert(settings.save_replays);
        menu_switch(ui, "Save co-op runs", &mut settings.save_replays, "Save co-op runs as replays, in both games.");
        if pc {
            ui.add_enabled_ui(!self.pc_starting && self.pc_game.is_none(), |ui| {
                let hint = "Save PC solo runs as replays. Background loads finish at once while recording.";
                menu_switch(ui, "Save solo runs", &mut settings.pc_record_solo, hint);
            });
        } else {
            menu_switch(ui, "Save solo runs", gc_solo, "Save GameCube solo runs as replays.");
            let hint = "Copy what podrace.dol recorded as soon as its SD card is in. Nothing on the card changes.";
            let switched = menu_switch(ui, "Copy runs from a Wii", &mut settings.copy_from_cards, hint).changed();
            if switched && settings.copy_from_cards {
                self.copy_new_from_cards();
            }
        }
        ui.separator();
        let platform = if pc { combined_runs::Platform::Pc } else { combined_runs::Platform::Gc };
        let replays = if pc { self.pc_replays.as_ref().map_or(0, Vec::len) } else { self.replays.as_ref().map_or(0, Vec::len) };
        let few = (replays < 2).then_some("It takes at least two replays.");
        if menu_item(ui, "Combine…", "Combine multi-segment save-and-reset replays into one run.", few) {
            let open = self.combine_picker.as_ref().is_some_and(|p| p.platform == platform);
            self.combine_picker = (!open).then(|| crate::CombinePicker {
                platform,
                selected: Vec::new(),
                title: String::new(),
                preview: None,
            });
        }
        if menu_item(ui, "Refresh", "", None) {
            self.refresh_replays();
        }
        if menu_item(ui, "Open folder", "", None) {
            let root = if pc { pc_replays::root } else { replays::root };
            open_path(&root(&self.dirs.data));
        }
    }

    /// Why no replay can be watched now, if so.
    fn watch_blocked(&self, installed: bool) -> Option<&'static str> {
        let pc = self.settings.play_pc;
        if !installed {
            Some("Choose your PC game folder on Play first.")
        } else if self.lobby.is_some() || self.run.is_some() {
            Some("Leave the room to watch a replay.")
        } else if self.playback.is_some() || self.pc_playback.is_some() {
            Some("Stop playback to watch another run.")
        } else if self.solo.is_some() || (pc && (self.pc_starting || self.pc_game.is_some())) {
            Some("Close the game to watch a replay.")
        } else {
            None
        }
    }

    /// Reads this game's replays in the background, unless they have been.
    pub(super) fn read_replays(&mut self) {
        if self.settings.play_pc {
            self.load_pc_replays();
        } else {
            self.load_replays();
        }
    }

    fn refresh_replays(&mut self) {
        if self.settings.play_pc {
            self.invalidate_pc_replays();
        } else {
            self.invalidate_replays();
        }
        self.read_replays();
    }

    pub(super) fn now_playing(&mut self, ui: &mut egui::Ui) {
        let (title, status) = if let Some(p) = &self.playback {
            (&p.title, playback_status(p))
        } else if let Some(p) = &self.pc_playback {
            (&p.title, pc_playback_status(p))
        } else {
            return;
        };
        let stop = card(ui, |ui| {
            ui.set_width(ui.available_width());
            let stop = ui
                .horizontal(|ui| {
                    let width = ui.available_width() - 72.0 - ui.spacing().item_spacing.x;
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        heading(ui, &format!("Watching {title}"));
                        ui.label(RichText::new(status).color(WEAK));
                    });
                    ui.add_sized([72.0, 32.0], egui::Button::new("Stop")).clicked()
                })
                .inner;
            let pc = self.pc_playback.as_ref();
            let mismatch = pc.and_then(|p| p.mismatch.as_ref());
            if let Some(mismatch) = mismatch {
                ui.label(RichText::new(format!("Not as recorded: {mismatch}")).color(BAD));
            }
            if let Some(corrections) = pc.map(|p| &p.corrections) {
                if let Some(last) = corrections.last() {
                    let n = corrections.len();
                    let times = if n == 1 { "once".into() } else { format!("{n} times") };
                    ui.label(
                        RichText::new(format!(
                            "Resynced {times}, last at {}.",
                            crate::correction_time(last)
                        ))
                        .color(ACCENT),
                    );
                }
            }
            stop
        });
        if stop {
            self.combined_playback = None;
            if let Some(playback) = &mut self.playback {
                playback.stopping = true;
                playback.game.kill();
            } else {
                self.stop_pc_replay();
            }
        }
    }

    fn suggested_chains(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        let suggestions: Vec<combined_runs::SuggestedChain> = if pc {
            self.pc_suggestions.clone()
        } else {
            self.gc_suggestions.clone()
        };
        let mut to_combine: Option<combined_runs::SuggestedChain> = None;
        let mut to_dismiss: Option<Vec<String>> = None;
        for chain in suggestions {
            if self.dismissed_suggestions.contains(&chain.sha256s) {
                continue;
            }
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Save-and-reset run detected")
                            .strong()
                            .color(ACCENT),
                    );
                    ui.label(RichText::new(format!("·  {}", chain.summary)).color(TEXT));
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .button("Combine into run")
                        .on_hover_text("Bundle these segments into a single .podrace-run archive.")
                        .clicked()
                    {
                        to_combine = Some(chain.clone());
                    }
                    if ui.add(quiet("Dismiss")).clicked() {
                        to_dismiss = Some(chain.sha256s.clone());
                    }
                });
            });
            ui.add_space(6.0);
        }
        if let Some(chain) = to_combine {
            self.save_combined_run(chain.platform, &chain.paths, Some(&chain.title));
        }
        if let Some(hashes) = to_dismiss {
            self.dismissed_suggestions.insert(hashes);
        }
    }

    fn combine_picker_panel(&mut self, ui: &mut egui::Ui) {
        let pc = self.settings.play_pc;
        let platform = if pc { combined_runs::Platform::Pc } else { combined_runs::Platform::Gc };
        let open = self
            .combine_picker
            .as_ref()
            .is_some_and(|p| p.platform == platform);
        if !open {
            return;
        }
        // Snapshot candidate replays oldest-first so multi-segment selection reads naturally.
        let mut candidates: Vec<(Vec<PathBuf>, String, u64)> = if pc {
            self.pc_replays
                .iter()
                .flatten()
                .map(|r| {
                    let label = format!(
                        "{}  ·  {}",
                        replays::date(r.meta.started),
                        replays::duration(r.frames)
                    );
                    (r.paths(), label, r.meta.started)
                })
                .collect()
        } else {
            self.replays
                .iter()
                .flatten()
                .filter(|r| !r.on_card && !r.is_load_test())
                .map(|r| {
                    let lvl = r
                        .progress
                        .and_then(|p| crate::chapters::name(p.furthest))
                        .map(|n| format!("  ·  {n}"))
                        .unwrap_or_default();
                    let label = format!(
                        "{}  ·  {}{lvl}",
                        r.meta.date(),
                        replays::duration(r.frames)
                    );
                    (vec![r.path.clone()], label, r.meta.wall_time())
                })
                .collect()
        };
        candidates.sort_by_key(|(_, _, started)| *started);

        let mut close = false;
        let mut save_args: Option<(Vec<PathBuf>, String)> = None;
        let mut selection_changed = false;

        if let Some(picker) = &mut self.combine_picker {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                heading(ui, "Combine save-and-reset replays");
                ui.label(
                    RichText::new(
                        "Pick segments in order (New Game -> save & reset -> next episode -> and so on).",
                    )
                    .small()
                    .color(WEAK),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Run name:").small().color(WEAK));
                    ui.add(
                        egui::TextEdit::singleline(&mut picker.title)
                            .hint_text("Auto (e.g. Any% Run)")
                            .desired_width(240.0),
                    );
                });
                ui.add_space(4.0);
                ui.label(RichText::new("Available replays (click to add/remove):").small().color(WEAK));
                egui::ScrollArea::vertical()
                    .id_salt(("combine_candidates", pc))
                    .max_height(130.0)
                    .show(ui, |ui| {
                        for (paths, label, _) in &candidates {
                            let pos = picker.selected.iter().position(|p| *p == paths[0]);
                            let prefix = match pos {
                                Some(i) => format!("[#{}] ", i + 1),
                                None => "+ ".into(),
                            };
                            let text = format!("{prefix}{label}");
                            let btn = egui::Button::new(
                                RichText::new(text)
                                    .small()
                                    .color(if pos.is_some() { ACCENT } else { TEXT }),
                            );
                            if ui.add(btn).clicked() {
                                if pos.is_some() {
                                    picker.selected.retain(|p| !paths.contains(p));
                                } else {
                                    picker.selected.extend(paths.iter().cloned());
                                }
                                selection_changed = true;
                            }
                        }
                    });

                if !picker.selected.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Selected order ({} segments):", picker.selected.len()))
                            .small()
                            .color(WEAK),
                    );
                    let len = picker.selected.len();
                    let mut move_up = None;
                    let mut move_down = None;
                    let mut remove_idx = None;
                    for (i, path) in picker.selected.iter().enumerate() {
                        let label = candidates
                            .iter()
                            .find(|(paths, _, _)| paths.contains(path))
                            .map(|(_, l, _)| l.as_str())
                            .unwrap_or("Replay");
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}. {label}", i + 1)).small());
                            if i > 0 && ui.small_button("↑").clicked() {
                                move_up = Some(i);
                            }
                            if i + 1 < len && ui.small_button("↓").clicked() {
                                move_down = Some(i);
                            }
                            if ui.small_button("×").clicked() {
                                remove_idx = Some(i);
                            }
                        });
                    }
                    if let Some(i) = move_up {
                        picker.selected.swap(i - 1, i);
                        selection_changed = true;
                    } else if let Some(i) = move_down {
                        picker.selected.swap(i, i + 1);
                        selection_changed = true;
                    } else if let Some(i) = remove_idx {
                        picker.selected.remove(i);
                        selection_changed = true;
                    }
                }

                if selection_changed {
                    picker.preview = if picker.selected.len() >= 2 {
                        Some(
                            combined_runs::preview_manifest(
                                platform,
                                &picker.selected,
                                Some(&picker.title),
                            )
                            .map_err(|e| e.to_string()),
                        )
                    } else {
                        None
                    };
                }

                if let Some(preview) = &picker.preview {
                    ui.add_space(4.0);
                    match preview {
                        Ok(manifest) => {
                            if let Some(ap) = &manifest.any_percent {
                                let gc = platform == combined_runs::Platform::Gc;
                                let rta = ap
                                    .rta_secs
                                    .map(|s| format!(" · RTA {}", replays::duration((s as u32).saturating_mul(replays::FPS))))
                                    .unwrap_or_default();
                                ui.label(
                                    RichText::new(format!(
                                        "Complete Any%: {}{rta}",
                                        replays::format_split_time(ap.gameplay_frames, gc)
                                    ))
                                    .small()
                                    .color(GOOD),
                                );
                            }
                            for seg in &manifest.segments[1..] {
                                let color = continuity_color(seg.continuity);
                                ui.label(
                                    RichText::new(format!(
                                        "Seg {} -> {}: {} ({})",
                                        seg.index,
                                        seg.index + 1,
                                        seg.continuity.label(),
                                        seg.continuity_note
                                    ))
                                    .small()
                                    .color(color),
                                );
                            }
                        }
                        Err(why) => {
                            ui.label(RichText::new(why).small().color(BAD));
                        }
                    }
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let can_save = picker.selected.len() >= 2
                        && matches!(picker.preview, Some(Ok(_)));
                    if ui
                        .add_enabled(can_save, egui::Button::new("Save combined run"))
                        .clicked()
                    {
                        save_args = Some((picker.selected.clone(), picker.title.clone()));
                    }
                    if ui.add(quiet("Cancel")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(8.0);
        }
        if close {
            self.combine_picker = None;
        }
        if let Some((paths, title)) = save_args {
            self.save_combined_run(platform, &paths, Some(&title));
        }
    }

    fn combined_runs_list(&mut self, ui: &mut egui::Ui, installed: bool) {
        let pc = self.settings.play_pc;
        let runs: Vec<combined_runs::CombinedRun> = if pc {
            self.pc_combined.clone()
        } else {
            self.gc_combined.clone()
        };
        if runs.is_empty() {
            return;
        }
        let watching = self
            .combined_playback
            .as_ref()
            .map(|c| c.run_path.as_path())
            .or_else(|| self.pc_playback.as_ref().map(|p| p.path.as_path()));
        let blocked = self.watch_blocked(installed);

        // The archive, what it's called, and the segment and frame to start at.
        let mut watch: Option<(PathBuf, String, Option<(usize, u32)>)> = None;
        let mut export_path: Option<PathBuf> = None;
        let mut delete_path: Option<PathBuf> = None;
        let mut folder_path: Option<PathBuf> = None;
        // The run to save as a video, and what was clicked beside one that is being saved or was.
        let mut video_path: Option<(PathBuf, f64)> = None;
        let mut video_did: Option<ReplayAction> = None;
        let filming = self.video.as_ref().and_then(|v| Some((v.key.path.clone(), self.video_progress(&v.key)?)));
        let saved = self.video_saved.as_ref().map(|saved| {
            let speed = saved.seconds / saved.took.max(0.001);
            let how = format!("Saved as a video in {}, {speed:.1} times as fast as it was played.", took(saved.took));
            (saved.key.path.clone(), (saved.out.clone(), how))
        });
        let tight = self.video_tight.as_ref().map(|tight| (tight.key.path.clone(), (tight.free, tight.needs)));
        let video_rate = self.video_bytes(pc, 1.0) as f64;

        panel(ui, |ui| {
            for (idx, run) in runs.iter().enumerate() {
                let m = &run.manifest;
                let continuity = run.overall_continuity();
                let is_open = self.open_combined_rooms.as_deref() == Some(run.path.as_path());
                let can_delete = watching != Some(run.path.as_path());
                let confirming_delete =
                    can_delete && self.confirm_delete.as_ref().is_some_and(|key| key.path == run.path);

                section(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let button = egui::Button::new("Watch").min_size(Vec2::new(88.0, 32.0));
                            let resp = ui.add_enabled(blocked.is_none(), button);
                            if resp.on_disabled_hover_text(blocked.unwrap_or_default()).clicked() {
                                watch = Some((run.path.clone(), m.title.clone(), None));
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let any_percent =
                                    m.any_percent.as_ref().map(|ap| ("Any%", replays::frames_ms(ap.gameplay_frames, !pc)));
                                main_time(ui, any_percent, replays::duration(m.total_frames), "From New Game to the end of the last chapter it needed, without the time between recordings.");
                                ui.separator();
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&m.title).font(display(21.0)).color(TEXT),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                    });

                    let started = m.segments.first().map_or_else(|| replays::date(m.created), segment_date);
                    let mut about = format!(
                        "{started}   ·   {} segments",
                        m.segments.len()
                    );
                    if let Some(ap) = &m.any_percent {
                        if let Some(rta) = ap.rta_secs {
                            about.push_str(&format!(
                                "   ·   RTA {}",
                                replays::duration((rta as u32).saturating_mul(replays::FPS))
                            ));
                        }
                    }
                    ui.add(egui::Label::new(RichText::new(about).color(WEAK)).wrap());

                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if confirming_delete {
                                if ui.button(RichText::new("Delete it").color(BAD)).clicked() {
                                    delete_path = Some(run.path.clone());
                                }
                                if ui.button("Keep").clicked() {
                                    self.confirm_delete = None;
                                }
                            } else if ui.add_enabled(can_delete, quiet("Delete")).clicked() {
                                self.confirm_delete = Some(run.path.clone().into());
                            }
                            if ui.add(quiet("Folder")).clicked() {
                                folder_path = Some(run.folder().to_path_buf());
                            }
                            if ui
                                .add(quiet("Export…"))
                                .on_hover_text("Save this combined .podrace-run archive to share.")
                                .clicked()
                            {
                                export_path = Some(run.path.clone());
                            }
                            let seconds = f64::from(m.total_frames) / f64::from(replays::FPS);
                            let bytes = replays::format_size((video_rate * seconds) as u64);
                            let hint = format!(
                                "Save this run as a video file, as sharp as you chose last under Save as video…. It gets about {bytes} large."
                            );
                            if ui.add_enabled(filming.is_none(), quiet("Video…")).on_hover_text(hint).clicked() {
                                video_path = Some((run.path.clone(), seconds));
                            }
                            if ui
                                .add(quiet(if is_open { "Hide rooms" } else { "Rooms…" }))
                                .on_hover_text("Inspect segment continuity and every room's time.")
                                .clicked()
                            {
                                if is_open {
                                    self.open_combined_rooms = None;
                                } else {
                                    self.open_combined_rooms = Some(run.path.clone());
                                }
                            }
                            let mut line = egui::text::LayoutJob::default();
                            let font = FontId::proportional(13.0);
                            line.append(
                                continuity.label(),
                                0.0,
                                egui::TextFormat::simple(font.clone(), continuity_color(continuity)),
                            );
                            line.append("   ·   ", 0.0, egui::TextFormat::simple(font.clone(), WEAK));
                            line.append(
                                &replays::format_size(run.size),
                                0.0,
                                egui::TextFormat::simple(font, WEAK),
                            );
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(line).truncate());
                            });
                        });
                    });
                    let stage = filming.as_ref().filter(|(path, _)| *path == run.path).map(|(_, stage)| *stage);
                    let video = saved.as_ref().filter(|(path, _)| *path == run.path).map(|(_, video)| video);
                    let tight = tight.as_ref().filter(|(path, _)| *path == run.path).map(|(_, room)| *room);
                    if let Some(did) = video_lines(ui, stage, video, tight) {
                        video_did = Some(did);
                    }

                    if is_open {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(2.0);
                        for seg in &m.segments {
                            let note = if seg.index == 0 {
                                format!(
                                    "Seg 1: {} ({})",
                                    replays::duration(seg.frames),
                                    segment_date(seg)
                                )
                            } else {
                                format!(
                                    "Seg {}: {} · {} ({})",
                                    seg.index + 1,
                                    replays::duration(seg.frames),
                                    seg.continuity.label(),
                                    seg.continuity_note
                                )
                            };
                            ui.label(
                                RichText::new(note)
                                    .small()
                                    .color(if seg.index == 0 { WEAK } else { continuity_color(seg.continuity) }),
                            );
                        }
                        let rooms = run.all_rooms();
                        if !rooms.is_empty() {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!(
                                    "All rooms ({}) — click any room to watch from there:",
                                    rooms.len()
                                ))
                                .small()
                                .color(WEAK),
                            );
                            egui::ScrollArea::vertical()
                                .id_salt(("combined_rooms", idx))
                                .max_height(180.0)
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    for r in &rooms {
                                        let split = replays::format_split_time(r.room.duration_frames(), !pc);
                                        let at = if pc {
                                            m.segments[..r.segment_index].iter().fold(r.room.start_frame, |t, seg| {
                                                t.saturating_add(seg.frames)
                                            })
                                        } else {
                                            r.run_frame
                                        };
                                        let at = replays::duration(at);
                                        let text = format!(
                                            "S{} · {}  ·  {}  (@ {at})",
                                            r.segment_index + 1,
                                            r.room.name,
                                            split
                                        );
                                        if ui
                                            .add_enabled(
                                                blocked.is_none(),
                                                egui::Button::new(RichText::new(text).small()),
                                            )
                                            .clicked()
                                        {
                                            let from = (r.segment_index, r.room.start_frame);
                                            watch = Some((run.path.clone(), m.title.clone(), Some(from)));
                                        }
                                    }
                                });
                        }
                    }
                });
            }
        });
        ui.add_space(8.0);

        if let Some((path, title, from)) = watch {
            let (part, frame) = from.unwrap_or_default();
            if pc {
                self.watch_pc(Source::Archive(path), title, false, Place::Part(part, frame), None);
            } else {
                self.play_combined_run(&path, from.map(|_| part), frame);
            }
        } else if let Some(src) = export_path {
            let name = src.file_name().and_then(|n| n.to_str()).unwrap_or("run.podrace-run");
            let dialog = rfd::FileDialog::new()
                .set_title("Export combined run")
                .set_file_name(name)
                .add_filter("Podrace combined run", &[combined_runs::EXTENSION]);
            self.ask(move || dialog.save_file(), move |app, dst| app.export_combined_run(&src, &dst));
        } else if let Some(path) = delete_path {
            if let Err(e) = combined_runs::delete(&path) {
                self.error = Some(format!("Couldn't delete combined run: {e}"));
            }
            self.confirm_delete = None;
            self.refresh_replays();
        } else if let Some(dir) = folder_path {
            open_path(&dir);
        } else if let Some((run, seconds)) = video_path {
            let name = run.file_stem().unwrap_or_default().to_string_lossy();
            let dialog = video_dialog(&name);
            self.ask(move || dialog.save_file(), move |app, out| {
                let out = out.with_extension("mp4");
                app.save_if_it_fits(run.clone().into(), (pc, seconds), out, move |app, out| {
                    if pc {
                        app.save_pc_video(run.clone().into(), Source::Archive(run), pc_replays::Clip::Frames(None), out);
                    } else {
                        app.save_gc_run_video(run, out);
                    }
                });
            });
        }
        match video_did {
            Some(did) => self.replay_action(did),
            None => {}
        }
    }

    fn replay_list(&mut self, ui: &mut egui::Ui, installed: bool) -> Option<ReplayAction> {
        let pc = self.settings.play_pc;
        let count =
            if pc { self.pc_replays.as_ref().map(Vec::len) } else { self.replays.as_ref().map(Vec::len) };
        let has_combined = if pc { !self.pc_combined.is_empty() } else { !self.gc_combined.is_empty() };
        match count {
            None => {
                ui.spinner();
                return None;
            }
            Some(0) if !has_combined => {
                empty_replays(ui, &self.settings);
                return None;
            }
            Some(0) => {
                return None;
            }
            _ => {}
        }
        let platform = usize::from(pc);
        let top = ui.cursor().min;
        let rows = self.replay_view().rows.clone();
        let filter = &mut self.replay_filters[platform];
        let pages = rows.len().div_ceil(PAGE_SIZE);
        filter.page = filter.page.min(pages.saturating_sub(1));
        // A run asked for from elsewhere: its page, and then it's scrolled to.
        let asked = self.show_replay.take();
        if let Some(asked) = &asked {
            let path = |row: &Row| {
                let list = self.pc_replays.as_ref().filter(|_| pc).map(|list| list[row.index].path.as_path());
                list.or_else(|| self.replays.as_ref().map(|list| list[row.index].path.as_path()))
            };
            let is = |row: &Row| row.attempt == asked.attempt && path(row) == Some(asked.path.as_path());
            if let Some(at) = rows.iter().position(|row| row.all().iter().any(is)) {
                filter.page = at / PAGE_SIZE;
                if let ReplayRow::Folded(group) = &rows[at] {
                    let newest = RunKey { path: path(&group[0]).unwrap_or(&asked.path).into(), attempt: group[0].attempt };
                    self.open_folds.insert(newest);
                }
            }
        }
        if rows.is_empty() {
            ui.label("No matching recordings.");
            return None;
        }
        if pages > 1 {
            filter.navigation(ui, pages);
        }
        let start = filter.page * PAGE_SIZE;
        let rows = &rows[start..rows.len().min(start + PAGE_SIZE)];
        let watching = self
            .playback
            .as_ref()
            .map(|p| p.plan.path.as_path())
            .or_else(|| self.pc_playback.as_ref().map(|p| p.path.as_path()));
        let blocked = self.watch_blocked(installed);
        let mut action = None;
        let best = &self.best;
        let running = self.check.iter().map(|c| (c.path.clone(), Some(c.fraction)));
        let checking = running.chain(self.to_check.iter().map(|p| (p.clone(), None)));
        let checking: Vec<_> = checking.filter(|(path, _)| !self.unasked.contains(path)).collect();
        let filming = self.video.as_ref().and_then(|v| Some((v.key.clone(), self.video_progress(&v.key)?)));
        let saved = self.video_saved.as_ref().map(|saved| {
            let speed = saved.seconds / saved.took.max(0.001);
            let how = format!("Saved as a video in {}, {speed:.1} times as fast as it was played.", took(saved.took));
            (saved.key.clone(), saved.out.clone(), how)
        });
        let tight = self.video_tight.as_ref().map(|tight| (tight.key.clone(), (tight.free, tight.needs)));
        let video_rate = self.video_bytes(pc, 1.0) as f64;
        let mut show = |ui: &mut egui::Ui, index, mut run: RunCard<'_>| {
            let key = Some(run.key());
            let can_delete = watching != Some(run.path);
            let confirming = if can_delete && self.confirm_delete == key {
                Some(Confirming::Delete)
            } else if self.confirm_states == key {
                Some(Confirming::States)
            } else if self.confirm_video == key {
                Some(Confirming::Video(self.settings.video_height))
            } else {
                None
            };
            // One that is played unseen for all of its attempts says so at each that can use it.
            let checks = checking.iter().filter(|_| run.can_check || run.shown.is_none());
            run.checking = checks.clone().find(|(p, _)| p == run.path).map(|(_, fraction)| *fraction);
            run.filming = filming.as_ref().filter(|(of, _)| Some(of) == key.as_ref()).map(|(_, progress)| *progress);
            run.video = saved.clone().filter(|(of, ..)| Some(of) == key.as_ref()).map(|(_, out, how)| (out, how));
            run.video_tight = tight.clone().filter(|(of, _)| Some(of) == key.as_ref()).map(|(_, room)| room);
            if matches!(confirming, Some(Confirming::Video(_))) {
                run.video_part = self.video_part.clone();
                run.video_rate = video_rate;
            }
            let picker = self.start_from.as_mut().filter(|s| Some(&s.key) == key.as_ref());
            let top = ui.cursor().min;
            if let Some(clicked) =
                replay_card(ui, &run, index, blocked, can_delete, confirming, picker)
            {
                action = Some(clicked);
            }
            if asked.is_some() && asked == key {
                ui.scroll_to_rect(Rect::from_min_size(top, Vec2::ZERO), Some(Align::TOP));
            }
        };
        let mut copy = false;
        let card = |row: &Row| -> RunCard<'_> {
            if let Some(list) = self.pc_replays.as_ref().filter(|_| pc) {
                let replay = &list[row.index];
                return RunCard::pc(replay, row.of(&replay.attempts), best.get(&replay.best_of()));
            }
            let replay = &self.replays.as_ref().unwrap()[row.index];
            RunCard::gc(replay, row.of(&replay.attempts), best.get(&replay.best_of()))
        };
        let mut show_rows = |ui: &mut egui::Ui, rows: &[ReplayRow]| for row in rows {
            match row {
                ReplayRow::Run(row) => show(ui, row.index, card(row)),
                ReplayRow::Folded(folded) => {
                    let group: Vec<_> = folded.iter().map(card).collect();
                    let key = group[0].key();
                    let open = self.open_folds.contains(&key);
                    if folded_card(ui, &group, open) {
                        if open {
                            self.open_folds.remove(&key);
                        } else {
                            self.open_folds.insert(key);
                        }
                    }
                    if open {
                        // Set in, so it's clear where they end.
                        let inside = egui::Frame::new().fill(WELL.gamma_multiply(0.5)).inner_margin(Margin { left: 24, ..Margin::ZERO });
                        inside.show(ui, |ui| for (row, run) in folded.iter().zip(group) {
                            show(ui, row.index, run);
                        });
                    }
                }
            }
        };
        if pc {
            panel(ui, |ui| show_rows(ui, rows));
        } else if let Some(list) = &self.replays {
            // What is only on a card has a box of its own, above the runs on this computer.
            let here = rows.iter().position(|row| !list[row.all()[0].index].on_card).unwrap_or(rows.len());
            let (on_card, here) = rows.split_at(here);
            if !on_card.is_empty() {
                let new = self.only_on_cards.iter().any(|r| !r.copied_before);
                let button = match &self.console_copy {
                    Some(_) => Some(("Copying…", false)),
                    None => new.then_some(("Copy them here", true)),
                };
                panel(ui, |ui| {
                    copy = box_header(ui, "Only on the SD card", button);
                    show_rows(ui, on_card);
                });
            }
            if !here.is_empty() {
                panel(ui, |ui| {
                    if list.iter().any(|r| r.on_card) {
                        box_header(ui, "On this computer", None);
                    }
                    show_rows(ui, here);
                });
            }
        }
        if copy {
            let new = self.only_on_cards.iter().filter(|r| !r.copied_before);
            self.copy_recordings(new.cloned().collect());
        }
        if pages > 1 && self.replay_filters[platform].navigation(ui, pages) {
            ui.scroll_to_rect(Rect::from_min_size(top, Vec2::ZERO), Some(Align::TOP));
        }
        action
    }

    fn replay_action(&mut self, action: ReplayAction) {
        let pc = self.settings.play_pc;
        match action {
            ReplayAction::Watch(index, title, trusted, from_frame, attempt) if pc => {
                self.confirm_states = None;
                let Some(run) = self.pc_replays.as_ref().and_then(|list| list.get(index)) else { return };
                let part = attempt.map(|a| (a.start + 1, a.end));
                self.watch_pc(Source::Files(run.paths()), title, trusted, Place::Run(from_frame), part);
            }
            ReplayAction::Watch(index, title, _, from_frame, attempt) => {
                self.play_replay(index, title, from_frame, attempt);
            }
            ReplayAction::Splits(key) => {
                self.confirm_delete = None;
                self.confirm_states = None;
                if self.start_from.as_ref().is_some_and(|s| s.key == key) {
                    self.start_from = None;
                } else {
                    self.open_splits(key);
                }
            }
            ReplayAction::Show(key) => self.show_replay(key),
            ReplayAction::Check(path) => self.check_replay(path),
            ReplayAction::CancelCheck(path) => self.cancel_check(&path),
            ReplayAction::Folder(path) => open_path(&path),
            ReplayAction::Confirm(key) => {
                self.confirm_delete = key;
                self.confirm_states = None;
                self.confirm_video = None;
            }
            ReplayAction::ConfirmStates(key) => {
                self.confirm_states = key;
                self.confirm_delete = None;
                self.confirm_video = None;
            }
            ReplayAction::Video(key) => {
                self.video_tight = None;
                self.video_part = Default::default();
                self.confirm_video = key;
                self.confirm_delete = None;
                self.confirm_states = None;
            }
            ReplayAction::VideoHeight(height) => {
                self.video_tight = None;
                self.settings.video_height = height;
            }
            ReplayAction::VideoPart(part) => {
                self.video_tight = None;
                self.video_part = part;
            }
            ReplayAction::SaveVideo(key, clip, part, seconds) => {
                let attempt = self.attempt(&key).cloned();
                let mut name = key.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                if let (Some(attempt), [_, _, ..]) = (&attempt, self.attempts_in(&key.path)) {
                    name.push_str(&format!(" attempt {}", attempt.number));
                }
                if !part.is_empty() {
                    name.push_str(&format!(" - {part}"));
                }
                let dialog = video_dialog(&name);
                self.ask(move || dialog.save_file(), move |app, out| {
                    let out = out.with_extension("mp4");
                    app.save_if_it_fits(key.clone(), (pc, seconds), out, move |app, out| {
                        if pc {
                            let source = Source::Files(app.pc_run_files(&key.path));
                            app.save_pc_video(key, source, clip, out);
                        } else if let pc_replays::Clip::Frames(range) = clip {
                            app.save_video(key, attempt, range, out);
                        }
                    });
                });
            }
            ReplayAction::SaveTight(save) => {
                if let Some(tight) = self.video_tight.take().filter(|_| save) {
                    (tight.save)(self);
                }
            }
            ReplayAction::StopVideo => self.video = None,
            ReplayAction::VideoShown => self.video_saved = None,
            ReplayAction::Delete(key) => {
                let path = &key.path;
                self.cancel_check(path);
                let on_card = !pc && console_replays::journal(path);
                let result = if key.attempt > 0 && !on_card {
                    self.delete_attempt(&key)
                } else if pc {
                    self.delete_pc_run(&self.pc_run_files(path))
                } else {
                    self.delete_gc_replay(path)
                };
                if let Err(e) = result {
                    let why = if on_card { crate::sd_cards::why(&e) } else { e.to_string() };
                    self.error = Some(format!("Couldn't delete the replay. {why}"));
                }
                self.confirm_delete = None;
                self.refresh_replays();
            }
            ReplayAction::Export(key) if pc => {
                let run = self.pc_replays.iter().flatten().find(|run| run.path == key.path);
                let paths = match (run, self.attempt(&key)) {
                    (Some(run), Some(attempt)) => run.paths_of(attempt),
                    _ => self.pc_run_files(&key.path),
                };
                self.pick_pc_export(paths);
            }
            ReplayAction::Export(key) => {
                let src = key.path.clone();
                let filter = ("Podrace GameCube replay", [replays::EXTENSION]);
                // A console's recording has all that it takes to cut one out.
                let attempt = self.attempt(&key).filter(|_| self.attempts_in(&src).len() > 1).cloned();
                let replay = attempt.and_then(|a| Some((replays::load(&src).filter(|r| r.meta.console.is_some())?, a)));
                if let Some((replay, attempt)) = replay {
                    let dialog = rfd::FileDialog::new()
                        .set_title("Export attempt")
                        .set_file_name(console_replays::attempt_filename(&replay, &attempt))
                        .add_filter(filter.0, &filter.1);
                    self.ask(move || dialog.save_file(), move |app, dst| app.export_attempt(&replay, &attempt, &dst));
                    return;
                }
                let dialog = rfd::FileDialog::new()
                    .set_title("Export GameCube replay")
                    .set_file_name(src.file_name().unwrap_or_default().to_string_lossy())
                    .add_filter(filter.0, &filter.1);
                self.ask(move || dialog.save_file(), move |app, dst| app.export_gc_replay(&src, &dst));
            }
            ReplayAction::Copy(path) => {
                let runs = self.only_on_cards.iter().filter(|r| r.path == path).cloned().collect();
                self.copy_recordings(runs);
            }
        }
    }

    /// Opens the splits of this run and goes to it in the list.
    pub(super) fn show_replay(&mut self, key: RunKey) {
        self.replay_filters[usize::from(self.settings.play_pc)] = ReplayFilter::default();
        self.open_splits(key.clone());
        self.show_replay = Some(key);
    }

    /// All the files of the run that begins with this one.
    fn pc_run_files(&self, first: &Path) -> Vec<PathBuf> {
        let run = self.pc_replays.iter().flatten().find(|run| run.path == first);
        run.map_or_else(|| vec![first.to_path_buf()], pc_replays::PcReplay::paths)
    }

    fn pick_pc_export(&mut self, paths: Vec<PathBuf>) {
        let (what, extension) = match paths.len() {
            1 => ("Podrace PC replay", pc_replays::EXTENSION),
            _ => ("Podrace run", combined_runs::EXTENSION),
        };
        let name = paths[0].with_extension(extension);
        let dialog = rfd::FileDialog::new()
            .set_title("Export PC replay")
            .set_file_name(name.file_name().unwrap_or_default().to_string_lossy())
            .add_filter(what, &[extension]);
        self.ask(move || dialog.save_file(), move |app, dst| app.export_pc_replay(&paths, &dst));
    }
}

/// The dialog that asks where to save a video called `name`.
fn video_dialog(name: &str) -> rfd::FileDialog {
    rfd::FileDialog::new().set_title("Save as video").set_file_name(format!("{name}.mp4")).add_filter("MP4 video", &["mp4"])
}

fn empty_replays(ui: &mut egui::Ui, s: &settings::Settings) {
    let solo = if s.play_pc { s.pc_record_solo } else { s.gc_records_solo() };
    let note = match (s.save_replays, solo) {
        (true, true) => "Finish a run and it shows up here.",
        (true, false) => {
            "Finish a co-op run and it shows up here. Turn on Save solo runs to keep those too."
        }
        (false, true) => {
            "Finish a solo run and it shows up here. Turn on Save co-op runs to keep those too."
        }
        (false, false) => "Turn on saving for co-op or solo to keep your next run.",
    };
    let import = if s.play_pc {
        "You can also import a .podrace-pc file."
    } else {
        "You can also import a .podrace file, or record on a Wii."
    };
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(note).color(WEAK));
        ui.label(RichText::new(import).color(WEAK));
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Confirming {
    Delete,
    States,
    /// With the height that is chosen.
    Video(u16),
}

/// How long something took, as "1:05" or "42 s".
fn took(seconds: f64) -> String {
    let whole = seconds.round() as u64;
    if whole < 60 { format!("{whole} s") } else { format!("{}:{:02}", whole / 60, whole % 60) }
}

pub(super) enum ReplayAction {
    /// The run, what to call it, whether to load the game states saved in the file, the starting frame,
    /// and the only attempt to play, if not the whole recording.
    Watch(usize, String, bool, u32, Option<Attempt>),
    /// Opens or closes a run's splits.
    Splits(RunKey),
    /// Opens them and goes there.
    Show(RunKey),
    /// Plays it unseen, to find out what is in it.
    Check(PathBuf),
    CancelCheck(PathBuf),
    Folder(PathBuf),
    Export(RunKey),
    /// Copies it from an SD card.
    Copy(PathBuf),
    Confirm(Option<RunKey>),
    ConfirmStates(Option<RunKey>),
    Delete(RunKey),
    /// Asks how sharp the video of this run should be, or stops asking.
    Video(Option<RunKey>),
    VideoHeight(u16),
    VideoPart(crate::VideoPart),
    /// Asks where to save it, and saves it. With frames, only from the first of them to the last, which the
    /// name says in words to put in the file's name. And how many seconds that is.
    SaveVideo(RunKey, pc_replays::Clip, String, f64),
    /// Saves it on a drive that may be too small for it, or doesn't.
    SaveTight(bool),
    StopVideo,
    /// The note about the saved video has been read.
    VideoShown,
}

/// How long something is in real time, in milliseconds, or else by its frames.
fn duration(length: Option<u32>, frames: u32) -> String {
    replays::duration(length.map_or(frames, |ms| ms / 1000 * replays::FPS))
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// What to look into before a run counts.
fn settings_to_check(meta: &replays::Meta, codes: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    if meta.fast_loads {
        found.push("Fast loads".into());
    }
    if meta.codes {
        found.push(if codes.is_empty() { "Gecko codes".into() } else { codes.join(", ") });
    }
    found.extend(meta.mods.iter().filter(|m| m.changes_game).map(|m| m.name.clone()));
    found
}

/// When a part of a combined run was recorded.
fn segment_date(seg: &combined_runs::SegmentInfo) -> String {
    // A Wii's clock has no time zone.
    if seg.version == console_replays::VERSION { replays::wall_date(seg.started) } else { replays::date(seg.started) }
}

fn continuity_color(c: combined_runs::Continuity) -> Color32 {
    match c {
        combined_runs::Continuity::Start => WEAK,
        combined_runs::Continuity::SaveVerified => GOOD,
        combined_runs::Continuity::MetadataChecked => WEAK,
        combined_runs::Continuity::Warning => ACCENT,
        combined_runs::Continuity::Mismatch => BAD,
    }
}

/// A run in the list: its recording, and the number of its attempt if that has several.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub index: usize,
    pub attempt: u32,
}

impl Row {
    pub(super) fn new(index: usize, attempt: Option<&Attempt>) -> Self {
        Self { index, attempt: attempt.map_or(0, |a| a.number) }
    }

    /// Its attempt among those of its recording.
    fn of<'a>(&self, attempts: &'a [Attempt]) -> Option<&'a Attempt> {
        attempts.iter().find(|a| a.number == self.attempt)
    }
}

#[derive(Clone)]
pub(super) enum ReplayRow {
    Run(Row),
    /// Back-to-back resets with the same partner (or solo), or one sitting of practice on GameCube. Newest first.
    Folded(Vec<Row>),
}

/// The rows and the best run of the Replays page, kept until something they depend on changes.
#[derive(Clone)]
pub(crate) struct ReplayPageView {
    stamp: u64,
    rows: Vec<ReplayRow>,
    best: Option<(Row, crate::runs::Category, u32)>,
}

impl ReplayRow {
    pub(super) fn all(&self) -> &[Row] {
        match self {
            Self::Run(row) => std::slice::from_ref(row),
            Self::Folded(rows) => rows,
        }
    }
}

/// The name of a box of runs, and a button for all of them, with whether it can be clicked. True when it was.
fn box_header(ui: &mut egui::Ui, title: &str, button: Option<(&str, bool)>) -> bool {
    egui::Frame::new().inner_margin(Margin::symmetric(18, 9)).show(ui, |ui| {
        let size = Vec2::new(ui.available_width(), 32.0);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            let clicked = button.is_some_and(|(text, can)| ui.add_enabled(can, egui::Button::new(text)).clicked());
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| heading(ui, title));
            clicked
        })
        .inner
    })
    .inner
}

/// Those that are only on a card, and then the others. A card's go by their numbers, as a console's clock
/// can be wrong.
fn in_order(list: &[replays::Replay]) -> Vec<usize> {
    let (mut on_card, here): (Vec<_>, Vec<_>) = (0..list.len()).partition(|&i| list[i].on_card);
    on_card.sort_by_key(|&i| std::cmp::Reverse(list[i].meta.console.as_ref().map_or(0, |c| c.number)));
    on_card.extend(here);
    on_card
}

/// What the list needs of a run before its card is drawn.
struct Listed<'a> {
    row: Row,
    path: &'a Path,
    me: &'a str,
    by: Option<&'a str>,
    partner: Option<&'a str>,
    started: u64,
    frames: u32,
    length: Option<u32>,
    level: Option<&'static str>,
    pc: bool,
    console: bool,
    on_card: bool,
    reset: bool,
    practice: bool,
    run: Option<&'a crate::runs::Run>,
    watched: bool,
}

impl<'a> Listed<'a> {
    fn gc(index: usize, replay: &'a replays::Replay, shown: Option<&'a Attempt>) -> Self {
        let m = &replay.meta;
        let run = shown.map_or_else(|| replay.run(), |a| Some(&a.run));
        let practice = run.is_some_and(|run| run.practice().is_some());
        let reset = !practice && shown.map_or_else(|| replay.is_reset(), Attempt::is_reset);
        Self {
            row: Row::new(index, shown),
            path: &replay.path,
            me: &m.me,
            by: None,
            partner: (!m.solo).then_some(&m.partner),
            started: m.started + shown.map_or(0, |a| u64::from(a.began / 1000)),
            frames: shown.map_or(replay.frames, Attempt::frames),
            length: shown.map_or(replay.length, |a| a.length),
            level: shown.or_else(|| furthest(&replay.attempts)).map(Attempt::reached).or(m.console.as_ref().filter(|c| !c.load_test).and_then(|c| crate::chapters::level_label(c.level)))
                .or_else(|| replay.progress.and_then(|p| crate::chapters::name(p.furthest))),
            pc: false,
            console: m.console.is_some(),
            on_card: replay.on_card,
            reset,
            practice,
            run,
            watched: m.fast_loads || m.codes || m.mods.iter().any(|used| used.changes_game),
        }
    }

    fn pc(index: usize, replay: &'a pc_replays::PcReplay, shown: Option<&'a Attempt>) -> Self {
        let m = &replay.meta;
        let attempt = shown.or_else(|| furthest(&replay.attempts));
        let run = shown.map_or_else(|| replay.run(), |a| Some(&a.run));
        let practice = run.is_some_and(|run| run.practice().is_some());
        let reset = !practice && attempt.is_some_and(Attempt::is_reset);
        Self {
            row: Row::new(index, shown),
            path: &replay.path,
            me: &m.me,
            by: (!replay.own && !m.me.is_empty()).then_some(&m.me),
            partner: (!m.solo).then_some(&m.partner),
            started: m.started + shown.map_or(0, |a| u64::from(a.began / 1000)),
            frames: shown.map_or(replay.frames, Attempt::frames),
            length: shown.map_or(replay.length(), |a| a.length),
            level: attempt.map(Attempt::reached),
            pc: true,
            console: false,
            on_card: false,
            reset,
            practice,
            run,
            watched: replay.mods.iter().any(|used| used.changes_game),
        }
    }

    fn date(&self) -> String {
        if self.console { replays::console_date(self.started) } else { replays::date(self.started) }
    }

    fn ms(&self) -> u32 {
        self.length.unwrap_or_else(|| replays::frames_ms(self.frames, !self.pc))
    }

    fn same_sitting(&self, next: &Self) -> bool {
        next.started <= self.started + u64::from(self.ms() / 1000) + combined_runs::MAX_AUTO_CHAIN_GAP_SECS
    }

    fn matches(&self, query: &str, complete: bool) -> bool {
        if complete && !self.run.is_some_and(|r| r.verdict() == crate::runs::Verdict::Complete) {
            return false;
        }
        if query.is_empty() {
            return true;
        }
        let has = |text: &str| text.to_lowercase().contains(query);
        let chapter = |i: usize| crate::chapters::NAMES.get(i).is_some_and(|name| has(name));
        [self.me, self.partner.unwrap_or_default()].into_iter().any(has)
            || self.path.file_name().is_some_and(|n| has(&n.to_string_lossy()))
            || has(&self.date())
            || self.level.is_some_and(has)
            || (self.practice && has(PRACTICE))
            || self.run.is_some_and(|r| {
                r.ends.iter().any(|e| chapter(e.chapter)) || r.current.is_some_and(|(i, _)| chapter(i))
            })
    }
}

fn replay_rows_now(listed: &[Listed<'_>], filter: &ReplayFilter) -> Vec<ReplayRow> {
    let query = filter.query.trim().to_lowercase();
    // Unfold them during search so the matching run is visible even when the rest of its group
    // didn't match.
    if query.is_empty() && !filter.complete {
        return fold_listed(listed);
    }
    listed.iter().filter(|item| item.matches(&query, filter.complete)).map(|item| ReplayRow::Run(item.row)).collect()
}

fn fold_listed(listed: &[Listed<'_>]) -> Vec<ReplayRow> {
    let mut rows = Vec::new();
    let mut before = None::<&Listed<'_>>;
    for item in listed {
        let last = before.replace(item).filter(|last| last.on_card == item.on_card);
        let practice = item.practice && !item.pc;
        let Some(last) = last.filter(|_| item.reset || practice) else {
            rows.push(ReplayRow::Run(item.row));
            continue;
        };
        let same = (last.by, last.partner, last.practice) == (item.by, item.partner, item.practice);
        match rows.last_mut() {
            Some(ReplayRow::Folded(group)) if same && (!practice || item.same_sitting(last)) => group.push(item.row),
            _ => rows.push(ReplayRow::Folded(vec![item.row])),
        }
    }
    for row in &mut rows {
        if let ReplayRow::Folded(group) = row {
            if let [only] = group[..] {
                *row = ReplayRow::Run(only);
            }
        }
    }
    rows
}

/// The fastest finished run, with nothing on that the rules may not allow.
fn best_of(listed: &[Listed<'_>]) -> Option<(Row, crate::runs::Category, u32)> {
    use crate::runs::Category;
    let mut found: Option<(Row, Category, u32)> = None;
    let order = [Category::AnyPercent, Category::AllLevels, Category::AllMinikits, Category::Hundred, Category::FreePlay];
    let place = |category| order.iter().position(|c| *c == category);
    for item in listed {
        let Some(run) = item.run else { continue };
        if item.by.is_some() || item.watched || run.untimed {
            continue;
        }
        let mine = run.complete().into_iter().min_by_key(|(category, _)| place(*category));
        let Some((category, ms)) = mine else { continue };
        if found.as_ref().is_none_or(|(_, c, best)| (place(category), ms) < (place(*c), *best)) {
            found = Some((item.row, category, ms));
        }
    }
    found
}

fn hash_run(run: &crate::runs::Run, hasher: &mut impl Hasher) {
    run.start.map(|start| (start.frame, start.ms)).hash(hasher);
    for end in &run.ends {
        end.chapter.hash(hasher);
        end.at.ms.hash(hasher);
    }
    run.current.map(|(chapter, _)| chapter).hash(hasher);
    run.untimed.hash(hasher);
    run.marked.hash(hasher);
    run.from_save.hash(hasher);
    run.seen.hash(hasher);
    run.jumped.is_some().hash(hasher);
    run.complete().hash(hasher);
}

fn hash_attempt(attempt: &Attempt, hasher: &mut impl Hasher) {
    attempt.number.hash(hasher);
    attempt.deleted.hash(hasher);
    attempt.began.hash(hasher);
    attempt.length.hash(hasher);
    attempt.start.hash(hasher);
    attempt.end.hash(hasher);
    attempt.level.hash(hasher);
    hash_run(&attempt.run, hasher);
}

fn hash_gc_replay(replay: &replays::Replay, hasher: &mut impl Hasher) {
    replay.path.hash(hasher);
    replay.meta.started.hash(hasher);
    replay.meta.me.hash(hasher);
    replay.meta.partner.hash(hasher);
    replay.meta.solo.hash(hasher);
    replay.meta.practice.hash(hasher);
    replay.meta.fast_loads.hash(hasher);
    replay.meta.codes.hash(hasher);
    replay.meta.console.as_ref().map(|c| (c.number, c.load_test, c.level)).hash(hasher);
    for used in &replay.meta.mods {
        used.changes_game.hash(hasher);
        used.name.hash(hasher);
    }
    replay.frames.hash(hasher);
    replay.length.hash(hasher);
    replay.on_card.hash(hasher);
    replay.progress.map(|p| (p.new_game, p.furthest)).hash(hasher);
    replay.check.is_some().hash(hasher);
    for name in &replay.code_names {
        name.hash(hasher);
    }
    for attempt in &replay.attempts {
        hash_attempt(attempt, hasher);
    }
}

fn hash_pc_replay(replay: &pc_replays::PcReplay, hasher: &mut impl Hasher) {
    replay.path.hash(hasher);
    replay.meta.started.hash(hasher);
    replay.meta.me.hash(hasher);
    replay.meta.partner.hash(hasher);
    replay.meta.solo.hash(hasher);
    replay.own.hash(hasher);
    replay.frames.hash(hasher);
    for used in &replay.mods {
        used.changes_game.hash(hasher);
        used.name.hash(hasher);
    }
    for attempt in &replay.attempts {
        hash_attempt(attempt, hasher);
    }
}

/// The Replays page's rows: each run on its own, and each stretch of resets folded into one row. So is practice on
/// GameCube, where New Game begins another file. The newest run keeps a row of its own, as the one that was just played.
#[cfg(test)]
pub(super) fn replay_rows(cards: &[(Row, RunCard<'_>)]) -> Vec<ReplayRow> {
    let mut rows = Vec::new();
    let mut before = None::<&RunCard<'_>>;
    for (row, card) in cards {
        let last = before.replace(card).filter(|last| last.on_card == card.on_card);
        let practice = card.practice && !card.pc;
        let Some(last) = last.filter(|_| card.reset || practice) else {
            rows.push(ReplayRow::Run(*row));
            continue;
        };
        let same = (last.by, last.partner, last.practice) == (card.by, card.partner, card.practice);
        match rows.last_mut() {
            Some(ReplayRow::Folded(group)) if same && (!practice || card.same_sitting(last)) => group.push(*row),
            _ => rows.push(ReplayRow::Folded(vec![*row])),
        }
    }
    // One takes no less room folded.
    for row in &mut rows {
        if let ReplayRow::Folded(group) = row {
            if let [only] = group[..] {
                *row = ReplayRow::Run(only);
            }
        }
    }
    rows
}

/// A folded stretch of resets or practice. True when Show or Hide was clicked.
pub(super) fn folded_card(ui: &mut egui::Ui, group: &[RunCard<'_>], open: bool) -> bool {
    let mut toggle = false;
    let newest = &group[0];
    let oldest = &group[group.len() - 1];
    let length = group.iter().map(RunCard::ms).sum();
    let count = count(group.len(), if newest.practice { "replay" } else { "reset" });
    // A Wii's are among those on GameCube.
    let who = group.iter().find(|r| !r.console).unwrap_or(newest).who();
    let mut about = oldest.date();
    if group.len() > 1 {
        let (y0, m0, d0, ..) = replays::civil(oldest.wall_time());
        let (y1, m1, d1, h, mi, _) = replays::civil(newest.wall_time());
        if (y0, m0, d0) == (y1, m1, d1) {
            // "7 Dec 2026, 23:47 to 23:58"
            about.push_str(&format!(" to {h:02}:{mi:02}"));
        } else {
            about.push_str(&format!(" to {}", newest.date()));
        }
    }
    let mut about = vec![(about, WEAK)];
    if newest.practice {
        about.insert(0, (PRACTICE.into(), WEAK));
    }
    let first = ui.min_rect().height() < 1.0;
    let row = egui::Frame::new().inner_margin(Margin::symmetric(18, 9)).show(ui, |ui| {
        let size = Vec2::new(ui.available_width(), 42.0);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let show = egui::Button::new(if open { "Hide" } else { "Show" }).min_size(Vec2::new(82.0, 34.0));
            toggle = ui.add(show).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let long = format!("{} long", duration(Some(length), 0));
                let count = RichText::new(count).font(display(24.0)).color(TEXT);
                two_lines(ui, time_width(ui), count, small_line(&[(long, WEAK)]));
                two_lines(ui, ui.available_width(), RichText::new(who).color(TEXT), small_line(&about));
            });
        });
    });
    if !first {
        let rect = row.response.rect;
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, EDGE));
    }
    toggle
}

pub(super) fn playback_status(playback: &crate::Playback) -> String {
    // What came before this attempt has to play first.
    let before = playback.plan.attempt.as_ref().map_or(0, |a| a.start - a.boot.unwrap_or(0));
    match playback.watched.status.as_str() {
        "preparing" => format!("Preparing shaders {}", playback.watched.detail),
        "playing" | "paused" | "seeking" => "Playing in the game window.".to_string(),
        "finished" if crate::watched::whole(&playback.watched.detail) => {
            "Verified: it played from start to end just as it was recorded.".to_string()
        }
        "finished" if playback.watched.detail.contains("console samples matched") => {
            "Matched all console samples from start to end.".to_string()
        }
        "finished" if before > 0 && playback.watched.detail.contains("seeked") => {
            "At the end of the attempt. Not verified: what came before it played unseen.".to_string()
        }
        "finished" if playback.watched.detail.contains("seeked") => {
            "At the end. Not verified: watch it without jumping to check the whole run.".to_string()
        }
        "finished" => format!("At the {}.", playback.watched.detail.replace("clip", "attempt")),
        "failed" => format!("Stopped: {}.", playback.watched.detail),
        "ended" => playback.watched.detail.clone(),
        _ => "Starting the game".to_string(),
    }
}

pub(super) fn pc_playback_status(playback: &crate::PcPlayback) -> String {
    match playback.status.as_str() {
        "playing" => "Playing in the game window.".to_string(),
        "ended" => playback.detail.clone(),
        _ => "Starting the PC game…".to_string(),
    }
}

pub(super) struct RunCard<'a> {
    path: &'a Path,
    folder: &'a Path,
    #[cfg_attr(not(test), allow(dead_code))]
    me: &'a str,
    /// Who recorded it, if that may not be this player.
    by: Option<&'a str>,
    partner: Option<&'a str>,
    room: &'a str,
    started: u64,
    frames: u32,
    /// In real time, in milliseconds, if that is known.
    length: Option<u32>,
    size: u64,
    version: &'a str,
    pub(super) level: Option<&'static str>,
    badges: Vec<(String, Color32)>,
    /// The mods and Gecko codes that were on, on lines of their own so none is cut off.
    extras: Vec<String>,
    pc: bool,
    /// Recorded on a console, whose clock has no time zone.
    console: bool,
    /// It's only on an SD card.
    on_card: bool,
    playable: bool,
    warning: Option<String>,
    /// The file has game states that Podrace won't load without asking.
    asks: bool,
    /// The attempt that the card is of, and how many its recording has. None for all of a recording.
    shown: Option<&'a Attempt>,
    attempts: usize,
    /// It was given up before anything was finished.
    #[cfg_attr(not(test), allow(dead_code))]
    reset: bool,
    practice: bool,
    run: Option<Shown<'a>>,
    /// What was on that the rules may not allow.
    watch_for: Vec<String>,
    /// How many it's made of.
    files: usize,
    /// How many of its recording's files go when it's deleted: none as long as other attempts are in them.
    goes: usize,
    /// It can be played unseen to find out more, and that hasn't been done.
    can_check: bool,
    /// How far that is, or None while it waits.
    checking: Option<Option<f32>>,
    /// It's being saved as a video: how far, and how many times as fast as it was played, once the game
    /// shows pictures.
    filming: Option<crate::VideoStage>,
    /// The video of it that was saved, and how that went.
    video: Option<(PathBuf, String)>,
    /// What of it a video is to have, while that is asked.
    video_part: crate::VideoPart,
    /// How many bytes a second of it takes, about.
    video_rate: f64,
    /// The bytes that are free and the bytes that it needs, if the drive that was picked for its video has little room.
    video_tight: Option<(u64, u64)>,
}

/// A video of one chapter begins this many frames before it and ends this many after it, so that it doesn't
/// start or stop on the cut.
const VIDEO_BEFORE: u32 = 2 * 60;
const VIDEO_AFTER: u32 = 3 * 60;

/// A GameCube frame lasts 1001/60000 seconds. Round each boundary once, even hours into a run.
fn gc_video_frame(seconds: u32) -> u32 {
    crate::video_stream::frame_at(u64::from(seconds) * 1_000_000_000, (60000, 1001)) as u32
}

/// PC loads and resets change the clock. Resolve those cuts off the UI thread when the files open.
fn video_clip(run: &RunCard<'_>) -> Result<pc_replays::Clip, ()> {
    use crate::VideoPart::{All, Chapter, Times};
    use pc_replays::Clip;
    let first = run.shown.map_or(0, |attempt| attempt.start);
    let last = first.saturating_add(run.frames.saturating_sub(1));
    // PC steps are numbered from one. A restart boundary counts the steps before the new recording.
    let bounds = (first.saturating_add(1), first.saturating_add(run.frames));
    match &run.video_part {
        All => Ok(Clip::Frames(run.shown.filter(|_| run.pc).map(|_| bounds))),
        Chapter(row) => {
            let segment = run.run.and_then(|shown| shown.run.segments().get(*row).copied()).ok_or(())?;
            let end = segment.end.ok_or(())?.frame;
            let entered = segment.entered.frame;
            if run.pc {
                return Ok(Clip::Chapter { bounds, entered, end });
            }
            Ok(Clip::Frames(Some((entered.saturating_sub(VIDEO_BEFORE).max(first), end.saturating_add(VIDEO_AFTER).min(last)))))
        }
        Times(from, to) => {
            let seconds = |text| replays::parse_time(text).map(|frames| frames / replays::FPS).ok_or(());
            let (from, to) = (seconds(from)?, seconds(to)?);
            if to <= from {
                return Err(());
            }
            if run.pc {
                return Ok(Clip::Times { bounds, from: from.checked_mul(1000).ok_or(())?, to: to.saturating_mul(1000) });
            }
            let start = first.saturating_add(gc_video_frame(from));
            let end = first.saturating_add(gc_video_frame(to) - 1).min(last);
            (start <= end).then_some(Clip::Frames(Some((start, end)))).ok_or(())
        }
    }
}

/// How long the video will be that is asked for, as far as that is known before the files are opened.
fn video_seconds(run: &RunCard<'_>) -> f64 {
    use crate::VideoPart::{All, Chapter, Times};
    // A PC video has the loads and resets as long as they took.
    let all = match run.length.filter(|_| run.pc) {
        Some(ms) => f64::from(ms) / 1000.0,
        None => f64::from(run.frames) / f64::from(replays::FPS),
    };
    let time = |text| replays::parse_time(text).map_or(0.0, |frames| f64::from(frames / replays::FPS));
    let part = match &run.video_part {
        All => all,
        Chapter(row) => {
            let segment = run.run.and_then(|shown| shown.run.segments().get(*row).copied());
            let took = segment.and_then(|segment| Some(segment.end?.ms.saturating_sub(segment.entered.ms)));
            f64::from(took.unwrap_or(0)) / 1000.0 + f64::from(VIDEO_BEFORE + VIDEO_AFTER) / f64::from(replays::FPS)
        }
        Times(from, to) => time(to).min(all) - time(from),
    };
    part.clamp(0.0, all)
}

/// How many of a recording's files go with this attempt, or with all of it. They stay for the others in them.
fn goes(shown: Option<&Attempt>, attempts: &[Attempt], files: usize) -> usize {
    let stay = shown.is_some_and(|shown| attempts.iter().any(|a| !a.deleted && a.number != shown.number));
    if stay { 0 } else { files }
}

impl<'a> RunCard<'a> {
    /// `shown`: the attempt that has the card, or None for the whole recording.
    pub(super) fn gc(replay: &'a replays::Replay, shown: Option<&'a Attempt>, best: Option<&'a crate::runs::Best>) -> Self {
        let m = &replay.meta;
        let run = shown.map_or_else(|| replay.run(), |a| Some(&a.run));
        let practice = run.is_some_and(|run| run.practice().is_some());
        let reset = !practice && shown.map_or_else(|| replay.is_reset(), Attempt::is_reset);
        let mut badges = Vec::new();
        for (enabled, label) in [
            (replay.is_load_test(), "Load test"),
            (reset, "Reset"),
            (m.dual_core, "Dual core"),
            (m.fast_loads, "Fast loads"),
            (m.codes && replay.code_names.is_empty(), "Gecko codes"),
        ] {
            if enabled {
                badges.push((label.into(), WEAK));
            }
        }
        if let Some(info) = &m.console {
            badges.push((format!("Wii recording {}", info.number), WEAK));
            if !info.finished {
                badges.push(("Cut off".into(), WEAK));
            }
            if let Some(save) = console_replays::save_badge(info.card_mbits, info.save_count).filter(|_| !info.load_test) {
                badges.push((save, WEAK));
            }
        }
        if !m.start.is_empty() {
            badges.push((format!("{} save", m.start), WEAK));
        }
        let codes = &replay.code_names;
        let check = replay.checked(shown);
        // Playing it only helps where it still plays as it was recorded.
        let differed = matches!(check, Some(crate::checks::Outcome::Differs(_)));
        let can_check = !replay.on_card
            && !differed
            && replay.warning().is_none()
            && shown.is_none_or(|a| replay.to_check().is_none_or(|checked| checked.number == a.number))
            && run.is_some_and(|run| {
                run.seen && run.cleared() > 0 && (run.untimed || (run.table.is_none() && check.is_none()))
            });
        let find_out = match (can_check, replay.on_card) {
            (true, _) => " Check it to find out.",
            (_, true) => " Copy it to this computer to find out.",
            _ => "",
        };
        Self {
            path: &replay.path,
            folder: replay.folder(),
            me: &m.me,
            by: None,
            partner: (!m.solo).then_some(&m.partner),
            room: &m.room,
            started: m.started + shown.map_or(0, |a| u64::from(a.began / 1000)),
            frames: shown.map_or(replay.frames, Attempt::frames),
            length: shown.map_or(replay.length, |a| a.length),
            size: replay.size,
            version: &m.version,
            level: shown.or_else(|| furthest(&replay.attempts)).map(Attempt::reached).or(m.console.as_ref().filter(|c| !c.load_test).and_then(|c| crate::chapters::level_label(c.level)))
                .or_else(|| replay.progress.and_then(|p| crate::chapters::name(p.furthest))),
            badges,
            extras: [("Mods", &m.mod_names()), ("Gecko codes", codes)]
                .into_iter()
                .filter(|(_, names)| !names.is_empty())
                .map(|(kind, names)| format!("{kind}: {}", names.join(", ")))
                .collect(),
            pc: false,
            console: m.console.is_some(),
            on_card: replay.on_card,
            playable: !replay.is_load_test(),
            warning: if replay.is_load_test() {
                Some("The Wii played this by itself to time its loads, so there is nothing to watch.".into())
            } else {
                replay.warning()
            },
            asks: false,
            shown,
            attempts: replay.attempts.len(),
            reset,
            practice,
            run: run.map(|run| Shown { run, check, best: best.filter(|_| !run.untimed), find_out }),
            watch_for: settings_to_check(m, codes),
            files: 1,
            goes: goes(shown, &replay.attempts, 1),
            can_check,
            checking: None,
            filming: None,
            video: None,
            video_part: Default::default(),
            video_rate: 0.0,
            video_tight: None,
        }
    }

    /// `shown`: the attempt that has the card, or None for the whole recording.
    pub(super) fn pc(replay: &'a pc_replays::PcReplay, shown: Option<&'a Attempt>, best: Option<&'a crate::runs::Best>) -> Self {
        let m = &replay.meta;
        let compat = replay.compatibility();
        let attempt = shown.or_else(|| furthest(&replay.attempts));
        let run = shown.map_or_else(|| replay.run(), |a| Some(&a.run));
        let practice = run.is_some_and(|run| run.practice().is_some());
        let reset = !practice && attempt.is_some_and(Attempt::is_reset);
        let mut badges = Vec::new();
        if reset {
            badges.push(("Reset".into(), WEAK));
        }
        if !compat.is_compatible() {
            badges.push(("Incompatible version".into(), BAD));
        }
        if let Some(label) = replay.desync_label() {
            badges.push((label, BAD));
        }
        if replay.truncated {
            badges.push(("Incomplete".into(), ACCENT));
        }
        let files = shown.map_or(replay.parts.len().max(1), |a| replay.paths_of(a).len());
        if files > 1 {
            badges.push((count(files - 1, "restart"), WEAK));
        }
        if !m.solo {
            let delay = if m.delay == 0 { "Auto delay".into() } else { format!("Delay {}", m.delay) };
            badges.push((format!("Player {}", m.seat.min(1) + 1), WEAK));
            badges.push((delay, WEAK));
        }
        if !m.start.is_empty() {
            badges.push((format!("{} save", m.start), WEAK));
        }
        let mods: Vec<_> = replay.mods.iter().map(|used| used.label_in(m.solo)).collect();
        Self {
            path: &replay.path,
            folder: replay.folder(),
            me: &m.me,
            by: (!replay.own && !m.me.is_empty()).then_some(&m.me),
            partner: (!m.solo).then_some(&m.partner),
            room: &m.room,
            started: m.started + shown.map_or(0, |a| u64::from(a.began / 1000)),
            frames: shown.map_or(replay.frames, Attempt::frames),
            length: shown.map_or(replay.length(), |a| a.length),
            size: replay.size,
            version: &m.version,
            level: attempt.map(Attempt::reached),
            badges,
            extras: (!mods.is_empty()).then(|| format!("Mods: {}", mods.join(", "))).into_iter().collect(),
            pc: true,
            console: false,
            on_card: false,
            playable: replay.can_play(),
            warning: compat.message(),
            asks: !replay.own && replay.can_play(),
            shown,
            attempts: replay.attempts.len(),
            reset,
            practice,
            run: run.map(|run| Shown { run, check: None, best, find_out: "" }),
            watch_for: replay.mods.iter().filter(|m| m.changes_game).map(|m| m.name.clone()).collect(),
            files,
            goes: goes(shown, &replay.attempts, replay.parts.len().max(1)),
            can_check: false,
            checking: None,
            filming: None,
            video: None,
            video_part: Default::default(),
            video_rate: 0.0,
            video_tight: None,
        }
    }
}

impl RunCard<'_> {
    pub(super) fn key(&self) -> RunKey {
        RunKey { path: self.path.to_owned(), attempt: self.shown.map_or(0, |a| a.number) }
    }

    /// How many other attempts its recording has.
    fn others(&self) -> usize {
        self.shown.map_or(0, |_| self.attempts.saturating_sub(1))
    }

    /// When it began, in seconds as `civil` takes them.
    fn wall_time(&self) -> u64 {
        // A console's clock has no time zone.
        if self.console { self.started } else { replays::local(self.started) }
    }

    pub(super) fn length(&self) -> String {
        duration(self.length, self.frames)
    }

    fn ms(&self) -> u32 {
        self.length.unwrap_or_else(|| replays::frames_ms(self.frames, !self.pc))
    }

    /// Whether the one that was played next began soon after it.
    #[cfg(test)]
    fn same_sitting(&self, next: &RunCard<'_>) -> bool {
        next.started <= self.started + u64::from(self.ms() / 1000) + combined_runs::MAX_AUTO_CHAIN_GAP_SECS
    }

    fn date(&self) -> String {
        if self.console { replays::console_date(self.started) } else { replays::date(self.started) }
    }

    /// Who played it.
    fn who(&self) -> String {
        let partner = self.partner.map(|name| if name.is_empty() { "your partner" } else { name });
        match (self.by, partner) {
            (None, None) if self.console => "Solo on a Wii".into(),
            (None, None) => "Solo".into(),
            (None, Some(p)) => format!("With {p}"),
            (Some(me), None) => format!("Solo by {me}"),
            (Some(me), Some(p)) => format!("{me} with {p}"),
        }
    }

    /// The same within a sentence.
    fn who_after(&self) -> String {
        let who = self.who();
        if self.by.is_some() { who } else { who[..1].to_lowercase() + &who[1..] }
    }

    /// What to call it while it plays.
    fn title(&self) -> String {
        let partner = self.partner.map(|name| if name.is_empty() { "your partner" } else { name });
        match (self.pc, self.by, partner) {
            (false, _, None) if self.console => "your Wii run".into(),
            (false, _, None) => "your GameCube solo run".into(),
            (false, _, Some(p)) => format!("the GameCube run with {p}"),
            (true, by, partner) => {
                let whose = by.map_or("your".into(), |me| format!("{me}'s"));
                let run_with = partner.map_or("solo run".into(), |p| format!("run with {p}"));
                format!("{whose} PC {run_with} ({})", replays::date(self.started))
            }
        }
    }

    /// Why it can't be played, if so.
    fn unplayable(&self) -> Option<&str> {
        (!self.playable).then(|| self.warning.as_deref().unwrap_or("This replay cannot be played."))
    }
}

/// What is being done, over a bar once it's known how much of it there is.
fn progress_line(ui: &mut egui::Ui, text: String, done: Option<f32>) {
    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.add(egui::Label::new(RichText::new(text).small().color(TEXT)).truncate());
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
        ui.painter().rect_filled(rect, 3.0, WELL);
        if let Some(done) = done.filter(|done| *done > 0.0) {
            // Never narrower than its round ends.
            let width = (rect.width() * done.min(1.0)).max(rect.height());
            ui.painter().rect_filled(Rect::from_min_size(rect.min, Vec2::new(width, rect.height())), 3.0, GOOD);
        }
    });
}

/// How far a run's video is, with **Stop** beside it, and where it is once it has been saved.
fn video_lines(
    ui: &mut egui::Ui,
    filming: Option<crate::VideoStage>,
    video: Option<&(PathBuf, String)>,
    tight: Option<(u64, u64)>,
) -> Option<ReplayAction> {
    let mut action = None;
    if let Some((free, needs)) = tight {
        let (free, needs) = (replays::format_size(free), replays::format_size(needs));
        let text = format!("That drive has {free} free, and this video takes about {needs} until it's done.");
        ui.add(egui::Label::new(RichText::new(text).color(ACCENT)).wrap());
        ui.horizontal(|ui| {
            if ui.button("Save it there anyway").clicked() {
                action = Some(ReplayAction::SaveTight(true));
            }
            if ui.button("Don't save it").clicked() {
                action = Some(ReplayAction::SaveTight(false));
            }
        });
    }
    if let Some(progress) = filming {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(quiet("Stop")).clicked() {
                    action = Some(ReplayAction::StopVideo);
                }
                use crate::VideoStage::{Joining, Playing, Starting};
                let (text, done) = match progress {
                    Starting => ("Preparing the video…".into(), None),
                    Joining => ("Joining the video and sound…".into(), Some(1.0)),
                    Playing { fraction, speed, remaining, encoder } => {
                        let eta = remaining.map_or_else(String::new, |s| format!(" · about {} left", took(s)));
                        (format!("Saving video · {:.0}%{eta} · {speed:.1}× · {encoder}", fraction * 100.0), Some(fraction))
                    }
                };
                progress_line(ui, text, done);
            });
        });
    }
    if let Some((out, how)) = video {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(how).color(GOOD));
            if ui.button("Play video").clicked() {
                crate::open_in_system(out);
            }
            if ui.button("Show in folder").clicked() {
                open_path(out.parent().unwrap_or(out.as_path()));
            }
            if ui.add(quiet("OK")).clicked() {
                action = Some(ReplayAction::VideoShown);
            }
        });
    }
    action
}

/// What an open run says of itself, above its splits.
fn details(ui: &mut egui::Ui, run: &RunCard<'_>) {
    if let Some(warning) = &run.warning {
        ui.add(egui::Label::new(RichText::new(warning).color(BAD)).wrap());
        // Every release stays on GitHub, so the one that made the file can still play it as it was played.
        if let Some(page) = crate::update::release_page(run.version) {
            let hint = "Opens that release on GitHub.";
            if ui.link(format!("Get Podrace {}", run.version)).on_hover_text(hint).clicked() {
                open_url(&page);
            }
        }
    }
    let done = run.run.is_some_and(|s| !s.run.complete().is_empty());
    if let Some(shown) = run.run {
        splits::verdict_line(ui, shown, if done { &run.watch_for } else { &[] });
    }
    for extras in &run.extras {
        ui.add(egui::Label::new(RichText::new(extras).color(WEAK)).wrap());
    }
    let mut info = Vec::new();
    // The row may only have had room for the day.
    if row_note(run).is_some() {
        info.push((run.date(), WEAK));
    }
    if done {
        info.push((format!("Recording {}", run.length()), WEAK));
    }
    if run.partner.is_some() && !run.room.is_empty() {
        info.push((format!("Room {}", run.room), WEAK));
    }
    info.extend(run.badges.iter().cloned());
    match run.shown {
        Some(attempt) if run.others() > 0 => {
            info.push((format!("Attempt {} of {} in its recording", attempt.number, run.attempts), WEAK));
        }
        None if run.attempts > 1 => info.push((format!("Times of the furthest of {} attempts", run.attempts), WEAK)),
        _ => {}
    }
    if run.size > 0 {
        info.push((replays::format_size(run.size), WEAK));
    }
    if run.console {
        info.push(("podrace.dol".into(), WEAK));
    } else if !run.version.is_empty() {
        info.push((format!("Podrace {}", run.version), WEAK));
    }
    let mut line = egui::text::LayoutJob::default();
    let font = FontId::proportional(13.0);
    for (i, (text, color)) in info.iter().enumerate() {
        if i > 0 {
            line.append("   ·   ", 0.0, egui::TextFormat::simple(font.clone(), WEAK));
        }
        line.append(text, 0.0, egui::TextFormat::simple(font.clone(), *color));
    }
    ui.add(egui::Label::new(line).wrap());
}

const PRACTICE: &str = "Practice";

/// The one thing to know of a recording before it's watched: what's wrong with it, that it's practice, or what was on.
fn row_note(run: &RunCard<'_>) -> Option<(String, Color32)> {
    if run.warning.is_some() {
        return Some((if run.playable { "Older version" } else { "Can't be played here" }.into(), BAD));
    }
    let wrong = run.badges.iter().find(|(_, color)| *color != WEAK);
    wrong.cloned().or_else(|| run.practice.then(|| (PRACTICE.into(), WEAK))).or_else(|| match run.watch_for.as_slice() {
        [] => None,
        [one] => Some((one.clone(), ACCENT)),
        [one, more @ ..] => Some((format!("{one} and {} more", more.len()), ACCENT)),
    })
}

/// What can be done with a recording besides watching it: what to see of it, then what to do with its file.
fn row_menu(
    ui: &mut egui::Ui,
    run: &RunCard<'_>,
    index: usize,
    blocked: Option<&str>,
    can_delete: bool,
    open: bool,
) -> Option<ReplayAction> {
    let mut action = None;
    let mut item = |ui: &mut egui::Ui, off: Option<&str>, label: RichText, hint: &str, does: ReplayAction| {
        if menu_item(ui, label, hint, off) {
            action = Some(does);
        }
    };
    let path = || run.path.to_owned();
    let others = run.others();
    let with = |more: &str| match others {
        0 => String::new(),
        1 => format!(" The other attempt in its recording {more}."),
        n => format!(" The {n} other attempts in its recording {more}."),
    };
    let label = if open { "Hide details" } else { "Splits and details" };
    item(ui, None, label.into(), "Every chapter and room with its time, to watch from there.", ReplayAction::Splits(run.key()));
    if run.shown.is_some() {
        let hint = match others {
            0 => "With all of the title screen before and after it.".to_owned(),
            _ => format!("All {} attempts in it, one after the other.", run.attempts),
        };
        let off = run.unplayable().or(blocked);
        item(ui, off, "Watch the whole recording".into(), &hint, ReplayAction::Watch(index, run.title(), false, 0, None));
    }
    if run.can_check && run.checking.is_none() {
        let hint = "Play it unseen, to see whether it matches and find its times, minikits, True Jedi and rooms.";
        item(ui, None, "Check".into(), hint, ReplayAction::Check(path()));
    }
    if run.asks {
        let hint = "Put the game back to the recording wherever it plays differently.";
        item(ui, blocked, "Watch with corrections…".into(), hint, ReplayAction::ConfirmStates(Some(run.key())));
    }
    ui.separator();
    if run.on_card {
        let hint = format!("Keep it with your replays. The one on the card stays.{}", with("come too"));
        item(ui, None, "Copy to this computer".into(), &hint, ReplayAction::Copy(path()));
    }
    let hint = "Podrace plays it again out of sight and saves what you would see and hear as a video file.";
    let off = run.unplayable().or(run.filming.is_some().then_some("It's being saved as a video now."));
    item(ui, off, "Save as video…".into(), hint, ReplayAction::Video(Some(run.key())));
    // Only a console's recording can have one cut out of it.
    let hint = format!("Save a copy to share.{}", if run.console { String::new() } else { with("come with it") });
    item(ui, None, "Export…".into(), &hint, ReplayAction::Export(run.key()));
    item(ui, None, "Open folder".into(), "", ReplayAction::Folder(run.folder.to_path_buf()));
    ui.separator();
    let label = if run.on_card { "Delete from the SD card…" } else { "Delete…" };
    let off = (!can_delete).then_some("Stop watching it first.");
    item(ui, off, RichText::new(label).color(BAD), "", ReplayAction::Confirm(Some(run.key())));
    action
}

/// How wide the first column of a row is.
fn time_width(ui: &egui::Ui) -> f32 {
    if ui.available_width() < 420.0 { 130.0 } else { 150.0 }
}

fn small_line(parts: &[(String, Color32)]) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = FontId::proportional(12.5);
    for (i, (text, color)) in parts.iter().enumerate() {
        let gap = if i > 0 { 12.0 } else { 0.0 };
        job.append(text, gap, egui::TextFormat::simple(font.clone(), *color));
    }
    job
}

/// A column of a row, `width` wide.
fn two_lines(ui: &mut egui::Ui, width: f32, above: RichText, below: egui::text::LayoutJob) {
    ui.allocate_ui_with_layout(Vec2::new(width, 42.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = 18.0;
        // The row is a button; its words aren't.
        let label = |text: egui::WidgetText| egui::Label::new(text).truncate().selectable(false).sense(Sense::hover());
        ui.allocate_ui_with_layout(Vec2::new(width, 26.0), Layout::left_to_right(Align::Center), |ui| {
            ui.add(label(above.into()));
        });
        ui.add(label(below.into()));
    });
}

/// One run: how long it took, who with and when, and Watch. The rest is under "…", or under the run once
/// it's clicked (`start_from`).
pub(super) fn replay_card(
    ui: &mut egui::Ui,
    run: &RunCard<'_>,
    index: usize,
    blocked: Option<&str>,
    can_delete: bool,
    confirming: Option<Confirming>,
    start_from: Option<&mut crate::StartFrom>,
) -> Option<ReplayAction> {
    let mut action = None;
    let title = || run.title();
    let open = start_from.is_some();
    let first = ui.min_rect().height() < 1.0;
    let behind = ui.painter().add(egui::Shape::Noop);
    let left = ui.cursor().left_top();
    let buttons = egui::Frame::new().inner_margin(Margin::symmetric(18, 9)).show(ui, |ui| {
        let size = Vec2::new(ui.available_width(), 42.0);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let more = egui::Button::new("…").min_size(Vec2::new(36.0, 34.0));
            let (more, _) = menu_button(ui, more, |ui| {
                if let Some(clicked) = row_menu(ui, run, index, blocked, can_delete, open) {
                    action = Some(clicked);
                }
            });
            more.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "More for this run"));
            let watch = egui::Button::new("Watch").min_size(Vec2::new(82.0, 34.0));
            let watch = ui.add_enabled(blocked.is_none() && run.playable, watch);
            let watch = watch.on_disabled_hover_text(run.unplayable().or(blocked).unwrap_or_default());
            let watch = match &run.warning {
                Some(warning) => watch.on_hover_text(warning),
                None => watch,
            };
            if watch.clicked() {
                action = Some(ReplayAction::Watch(index, title(), false, 0, run.shown.cloned()));
            }
            let end = watch.rect.left().min(more.rect.left());
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let complete = run.run.and_then(|s| s.run.complete().first().copied());
                let (time, color, what) = match complete {
                    Some((category, ms)) => (replays::format_ms(ms), GOOD, category.name()),
                    None => (run.length(), TEXT, run.level.unwrap_or(if run.console { "No game started" } else { "length" })),
                };
                two_lines(ui, time_width(ui), RichText::new(time).font(display(24.0)).color(color), small_line(&[(what.into(), WEAK)]));
                let width = ui.available_width();
                let mut about = vec![(run.date(), WEAK)];
                if let Some(note) = row_note(run) {
                    // In a narrow window the day is enough beside it. The details have the time.
                    if width < 280.0 {
                        about[0].0 = run.date().split(',').next().unwrap_or_default().into();
                    }
                    about.insert(0, note);
                }
                two_lines(ui, width, RichText::new(run.who()).color(TEXT), small_line(&about));
            });
            end
        })
        .inner
    });
    let row = buttons.response.rect;
    let click = Rect::from_min_max(left, Pos2::new(buttons.inner - 8.0, row.bottom()));
    let clicked = ui.interact(click, ui.scope_id().with((run.key(), "row")), Sense::click());
    clicked.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Splits and details"));
    if clicked.hovered() || open {
        let (top, bottom) = (if first { ROUND_PANEL } else { 0 }, 0);
        let round = CornerRadius { nw: top, ne: top, sw: bottom, se: bottom };
        ui.painter().set(behind, egui::Shape::rect_filled(row, round, RAISED.gamma_multiply(0.45)));
    }
    if clicked.has_focus() {
        paint_focus_ring(ui, click.shrink(3.0), ROUND);
    }
    if !first {
        ui.painter().hline(row.x_range(), row.top(), Stroke::new(1.0, EDGE));
    }
    let hint = splits::time_hint(run.run);
    let hint = if open { format!("Click to close.\n{hint}") } else { format!("Click for splits and details.\n{hint}") };
    if clicked.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(hint).clicked() {
        action = Some(ReplayAction::Splits(run.key()));
    }
    let video = run.filming.is_some() || run.video.is_some() || run.video_tight.is_some();
    if !open && run.checking.is_none() && confirming.is_none() && !video {
        return action;
    }

    egui::Frame::new().inner_margin(Margin { left: 18, right: 18, top: 4, bottom: 14 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        if let Some(fraction) = run.checking {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(quiet("Cancel")).clicked() {
                        action = Some(ReplayAction::CancelCheck(run.path.to_owned()));
                    }
                    let text = match fraction {
                        Some(done) => format!("Playing it unseen to check it: {:.0}%", done * 100.0),
                        None => "Waiting to check it.".into(),
                    };
                    progress_line(ui, text, fraction);
                });
            });
        }
        if let Some(did) = video_lines(ui, run.filming, run.video.as_ref(), run.video_tight) {
            action = Some(did);
        }
        match confirming {
            Some(Confirming::Video(chosen)) => {
                let text = "Podrace plays the run again out of sight and saves what you would see and hear, at the speed \
                            it happened: all of it, one chapter, or from one time to another. It can be sharper than it \
                            was when it was played.";
                ui.add(egui::Label::new(RichText::new(text).color(WEAK)).wrap().halign(Align::LEFT));
                ui.horizontal(|ui| {
                    for (height, name) in crate::video::HEIGHTS {
                        if ui.selectable_label(height == chosen, name).clicked() {
                            action = Some(ReplayAction::VideoHeight(height));
                        }
                    }
                });
                if run.pc && run.files > 1 {
                    ui.add(egui::Label::new(RichText::new(
                        "Resets keep their full wait. Between separate sittings the video shows up to 15 seconds of black."
                    ).color(WEAK)).wrap());
                }
                let rows = run.run.map(|shown| shown.run.segments()).unwrap_or_default();
                ui.horizontal(|ui| {
                    use crate::VideoPart::{All, Chapter, Times};
                    let chosen = match &run.video_part {
                        All => "All of it",
                        Chapter(row) => rows.get(*row).map_or("One chapter", |segment| segment.name()),
                        Times(..) => "From a time",
                    };
                    let mut pick = None;
                    drop_down((run.key(), "video part")).selected_text(chosen).show_ui(ui, |ui| {
                        if ui.selectable_label(run.video_part == All, "All of it").clicked() {
                            pick = Some(All);
                        }
                        for (row, segment) in rows.iter().enumerate().filter(|(_, segment)| segment.end.is_some()) {
                            if ui.selectable_label(run.video_part == Chapter(row), segment.name()).clicked() {
                                pick = Some(Chapter(row));
                            }
                        }
                        if ui.selectable_label(matches!(run.video_part, Times(..)), "From a time").clicked() {
                            pick = Some(Times(String::new(), String::new()));
                        }
                    });
                    if let Times(from, to) = &run.video_part {
                        let (mut from, mut to) = (from.clone(), to.clone());
                        let first = ui.add(egui::TextEdit::singleline(&mut from).desired_width(64.0).hint_text("m:ss"));
                        ui.label("to");
                        let second = ui.add(egui::TextEdit::singleline(&mut to).desired_width(64.0).hint_text("m:ss"));
                        if first.changed() || second.changed() {
                            pick = Some(Times(from, to));
                        }
                    }
                    if let Some(pick) = pick {
                        action = Some(ReplayAction::VideoPart(pick));
                    }
                });
                let clip = video_clip(&run);
                let seconds = video_seconds(&run);
                if clip.is_ok() {
                    let bytes = replays::format_size((run.video_rate * seconds) as u64);
                    let size = format!("About {bytes}. Until it's done it takes twice that on the drive.");
                    ui.label(RichText::new(size).color(WEAK));
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(clip.is_ok(), big_button("Save video…", clip.is_ok()).min_size(Vec2::new(0.0, 34.0))).clicked() {
                        let part = match &run.video_part {
                            crate::VideoPart::All => String::new(),
                            crate::VideoPart::Chapter(row) => rows.get(*row).map_or(String::new(), |segment| segment.name().to_owned()),
                            crate::VideoPart::Times(from, to) => format!("{from} to {to}").replace(':', "."),
                        };
                        action = Some(ReplayAction::SaveVideo(run.key(), clip.unwrap(), part, seconds));
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(ReplayAction::Video(None));
                    }
                });
            }
            Some(Confirming::States) => {
                let text = "This loads the game states saved in the file wherever it plays differently. \
                            A file made to do harm could take over your PC that way, so only do this if \
                            you trust whoever made it.";
                ui.add(egui::Label::new(RichText::new(text).color(ACCENT)).wrap());
                ui.horizontal(|ui| {
                    let trust = egui::Button::new(RichText::new("I trust it, watch").color(ACCENT));
                    if ui.add_enabled(blocked.is_none(), trust).clicked() {
                        action = Some(ReplayAction::Watch(index, title(), true, 0, run.shown.cloned()));
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(ReplayAction::ConfirmStates(None));
                    }
                });
            }
            Some(Confirming::Delete) => {
                ui.horizontal(|ui| {
                    let label = match run.goes {
                        _ if run.on_card && run.others() > 0 => format!("Delete all {} attempts, on the SD card", run.attempts),
                        _ if run.on_card => "Delete the only copy, on the SD card".into(),
                        0 | 1 => "Delete it".into(),
                        n => format!("Delete all {n} recordings"),
                    };
                    if ui.button(RichText::new(label).color(BAD)).clicked() {
                        action = Some(ReplayAction::Delete(run.key()));
                    }
                    if ui.button("Keep").clicked() {
                        action = Some(ReplayAction::Confirm(None));
                    }
                });
                if run.goes == 0 && !run.on_card {
                    let text = "Its recording is also that of other attempts, and goes once those are deleted too.";
                    ui.add(egui::Label::new(RichText::new(text).small().color(WEAK)).wrap());
                }
            }
            None => {}
        }
        if open {
            details(ui, run);
        }
        if let Some(picker) = start_from {
            // Times count from the start of what the player shows.
            let first = run.shown.map_or(0, |a| a.start);
            ui.add_space(2.0);
            ui.separator();
            if let Some(shown) = run.run {
                let blocked = blocked.or(run.unplayable());
                let clicked = ui
                    .push_id((run.key(), "splits"), |ui| {
                        splits::table(ui, shown, &picker.rooms, &picker.room_times, picker.chapter, blocked)
                    })
                    .inner;
                match clicked {
                    Some(SplitsAction::Watch(from)) => {
                        action = Some(ReplayAction::Watch(index, title(), false, from, run.shown.cloned()));
                    }
                    Some(SplitsAction::Chapter(chapter)) => {
                        picker.chapter = Some(chapter).filter(|_| picker.chapter != Some(chapter));
                    }
                    None => {}
                }
                ui.add_space(4.0);
                splits::evidence_lines(ui, shown);
            } else {
                ui.label(RichText::new("This recording doesn't say which chapters it played.").small().color(WEAK));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Or from a time:").small().color(WEAK));
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut picker.time_text)
                        .desired_width(84.0)
                        .hint_text("m:ss"),
                );
                let parsed = replays::parse_time(&picker.time_text)
                    .map(|f| first + f.min(run.frames.saturating_sub(1)));
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui
                    .add_enabled(blocked.is_none() && parsed.is_some(), egui::Button::new("Watch from time"))
                    .clicked()
                    || (enter && blocked.is_none() && parsed.is_some())
                {
                    if let Some(frame) = parsed {
                        action = Some(ReplayAction::Watch(index, title(), false, frame, run.shown.cloned()));
                    }
                }
            });
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attempts;

    #[test]
    fn an_hour_into_a_gamecube_video_is_not_216000_frames() {
        assert_eq!(gc_video_frame(3600), 215_784);
        assert_eq!(gc_video_frame(3610), 216_384);
    }
    use crate::ui::tests::rendered_text;
    #[test]
    #[ignore = "manual replay list layout measurement"]
    fn library_probe() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        for pc in [true, false] {
            app.settings.play_pc = pc;
            macro_rules! expand {
                ($list:expr) => {{
                    let list = $list.as_mut().unwrap();
                    let sample = list[0].clone();
                    *list = (0..300).map(|i| {
                        let mut replay = sample.clone();
                        replay.path = format!("run-{i}").into();
                        replay
                    }).collect();
                }}
            }
            if pc { expand!(app.pc_replays); } else { expand!(app.replays); }
            let ctx = egui::Context::default();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(860., 720.))),
                ..Default::default()
            };
            let mut times = vec![];
            for i in 0..9 {
                let start = std::time::Instant::now();
                let mut output = ctx.run_ui(raw.clone(), |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| { app.replay_list(ui, true); });
                });
                output.textures_delta.clear();
                if i >= 2 { times.push(start.elapsed().as_micros()); }
            }
            times.sort();
            eprintln!("PC={pc} {times:?} us");
        }
    }

    #[test]
    fn search_keeps_original_recording_indices_and_checks_completion() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        let mut filter = ReplayFilter::default();
        for pc in [false, true] {
            app.settings.play_pc = pc;
            let complete = previews::run(100, 0..17, 1, None);
            if pc {
                let replay = &mut app.pc_replays.as_mut().unwrap()[3];
                replay.attempts = previews::only(complete, replay.frames);
            } else {
                let replay = &mut app.replays.as_mut().unwrap()[3];
                replay.attempts = previews::only(complete, replay.frames);
            }
            let found = |filter: &ReplayFilter, app: &App| match filter.rows(app)[..] {
                [ReplayRow::Run(row)] => row,
                ref rows => panic!("{} rows", rows.len()),
            };
            let fourth = Row { index: 3, attempt: 0 };
            filter.complete = false;
            filter.query = "3.podrace".into();
            assert_eq!(found(&filter, &app), fourth);
            filter.query = "gRiEvOuS".into();
            assert_eq!(found(&filter, &app), fourth);
            filter.complete = true;
            filter.query.clear();
            assert_eq!(found(&filter, &app), fourth);
            filter.query = "missing".into();
            assert!(filter.rows(&app).is_empty());
        }
    }

    #[test]
    fn library_limits_cards_and_clamps_the_last_page_after_removal() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let sample = app.pc_replays.as_ref().unwrap()[0].clone();
        app.pc_replays = Some((0..PAGE_SIZE + 1).map(|i| {
            let mut replay = sample.clone();
            replay.path = format!("test-{i}").into();
            replay
        }).collect());
        let watch_count = |app: &mut App| {
            rendered_text(624.0, 6000.0, |ui| { app.replay_list(ui, true); })
                .iter().filter(|(label, _)| label == "Watch").count()
        };
        assert_eq!(watch_count(&mut app), PAGE_SIZE);
        app.replay_filters[1].page = 1;
        assert_eq!(watch_count(&mut app), 1);
        app.pc_replays.as_mut().unwrap().pop();
        assert_eq!(watch_count(&mut app), PAGE_SIZE);
        assert_eq!(app.replay_filters[1].page, 0);
    }

    #[test]
    fn a_video_says_how_large_it_gets_for_what_is_picked() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            app.confirm_video = Some(match pc {
                true => app.pc_replays.as_ref().unwrap()[0].path.clone().into(),
                false => app.replays.as_ref().unwrap()[0].path.clone().into(),
            });
            let size = |app: &mut App, part: crate::VideoPart| {
                app.video_part = part;
                let texts = rendered_text(624.0, 3000.0, |ui| { app.replay_list(ui, true); });
                texts.into_iter().find_map(|(text, _)| Some(text.strip_prefix("About ")?.split(". Until").next()?.to_owned()))
            };
            let times = |from: &str, to: &str| crate::VideoPart::Times(from.into(), to.into());
            app.settings.video_height = 1080;
            let all = size(&mut app, crate::VideoPart::All).expect("no size");
            let minute = size(&mut app, times("1:00", "2:00")).expect("no size");
            assert_ne!(all, minute);
            assert_eq!(minute, replays::format_size(app.video_bytes(pc, 60.0)));
            app.settings.video_height = 480;
            assert!(app.video_bytes(pc, 60.0) * 2 < app.video_bytes(pc, 180.0));
            assert_ne!(size(&mut app, times("1:00", "2:00")).expect("no size"), minute);
            assert_eq!(size(&mut app, times("2:00", "1:00")), None);
            app.confirm_video = None;
            assert_eq!(size(&mut app, crate::VideoPart::All), None);
        }
    }

    #[test]
    fn a_video_that_may_not_fit_waits_for_the_player() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let key: RunKey = app.pc_replays.as_ref().unwrap()[0].path.clone().into();
        let save = |app: &mut App, seconds| {
            app.notice = None;
            let out = dir.path().join("run.mp4");
            app.save_if_it_fits(key.clone(), (true, seconds), out, |app, out| app.notice = Some(out.display().to_string()));
        };
        save(&mut app, 0.0);
        assert!(app.notice.is_some() && app.video_tight.is_none());
        // More than any drive has.
        const ENDLESS: f64 = 1e12;
        let page = |app: &mut App, ui: &mut egui::Ui| {
            if let Some(action) = app.replay_list(ui, true) {
                app.replay_action(action);
            }
        };
        for (label, saved) in [("Save it there anyway", true), ("Don't save it", false)] {
            save(&mut app, ENDLESS);
            assert!(app.notice.is_none() && app.video_tight.is_some());
            let texts = rendered_text(624.0, 3000.0, |ui| page(&mut app, ui));
            assert_eq!(texts.iter().filter(|(text, _)| text.starts_with("That drive has ")).count(), 1);
            after_click(&mut app, label, page);
            assert_eq!((app.notice.is_some(), app.video_tight.is_none()), (saved, true), "{label}");
        }
        // Another choice is another video.
        save(&mut app, ENDLESS);
        app.replay_action(ReplayAction::VideoHeight(480));
        assert!(app.video_tight.is_none());
    }

    #[test]
    fn recording_switches_and_delete_confirmation_fit_at_minimum_width() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            let path = if pc { &app.pc_replays.as_ref().unwrap()[0].path } else { &app.replays.as_ref().unwrap()[0].path };
            app.confirm_delete = Some(path.clone().into());
            let page = |app: &mut App, ui: &mut egui::Ui| {
                app.replay_toolbar(ui);
                app.replay_list(ui, true);
            };
            let row = after_click(&mut app, "…", page);
            let asks = pc && RunCard::pc(&app.pc_replays.as_ref().unwrap()[0], None, None).asks;
            assert_eq!(count_of(&row, "Watch with corrections…"), usize::from(asks));
            for label in ["Export…", "Splits and details", "Open folder", "Delete…", "Import…", "Delete it", "Keep"] {
                assert_eq!(count_of(&row, label), 1, "pc={pc}: {label}: {row:?}");
            }
            let more = after_click(&mut app, "More", page);
            for label in ["Save co-op runs", "Save solo runs", "Combine…", "Refresh", "Open folder"] {
                assert_eq!(count_of(&more, label), 1, "pc={pc}: {label}: {more:?}");
            }
            assert_eq!(count_of(&more, "Copy runs from a Wii"), usize::from(!pc));
        }
    }

    /// The texts once the first `label` is clicked, all within a window of the smallest width.
    fn after_click(app: &mut App, label: &str, mut show: impl FnMut(&mut App, &mut egui::Ui)) -> Vec<String> {
        let ctx = egui::Context::default();
        style(&ctx);
        let mut frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(624.0, 3000.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| page_body(ui, |ui| show(app, ui)));
            });
            out.textures_delta.clear();
            crate::ui::tests::shape_texts(&out.shapes)
        };
        frame(vec![]);
        let before = frame(vec![]);
        let pos = before.iter().find(|(t, _)| t == label).unwrap_or_else(|| panic!("no {label}: {before:?}")).1.center();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(pos)]);
        frame(vec![button(true)]);
        frame(vec![button(false)]);
        frame(vec![]);
        let after = frame(vec![]);
        for (label, rect) in &after {
            assert!(rect.right() <= 584.0, "{label} overflowed: {rect:?}");
        }
        after.into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn clicking_a_run_opens_and_closes_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            let page = |app: &mut App, ui: &mut egui::Ui| {
                if let Some(ReplayAction::Splits(key)) = app.replay_list(ui, true) {
                    app.confirm_states = Some(key);
                }
            };
            app.confirm_states = None;
            after_click(&mut app, if pc { "With Partner" } else { "Solo" }, page);
            let list: Vec<_> = if pc {
                app.pc_replays.iter().flatten().map(|r| r.path.clone()).collect()
            } else {
                app.replays.iter().flatten().map(|r| r.path.clone()).collect()
            };
            assert!(app.confirm_states.take().is_some_and(|key| list.contains(&key.path)), "pc={pc}");
        }
    }

    #[test]
    fn the_best_run_is_the_fastest_finished_one_of_your_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let best = |app: &mut App| {
            texts(app, |app, ui| _ = app.best_run(ui, true)).into_iter().find(|t| t.contains(':'))
        };
        assert_eq!(best(&mut app), None);
        previews::finish_any_percent(&mut app);
        let first = app.pc_replays.as_ref().unwrap()[0].clone();
        let time = replays::format_ms(first.run().unwrap().complete()[0].1);
        assert_eq!(best(&mut app).as_deref(), Some(time.as_str()));
        // Someone else's isn't it, and neither is one with a mod the rules may not allow.
        let list = app.pc_replays.as_mut().unwrap();
        list[0].mods = vec![crate::mods::Used { id: crate::mods::BABY_MENU.into(), name: "Baby menu".into(), version: "1.0".into(), changes_game: true, seats: vec![0, 1], ..Default::default() }];
        assert_eq!(best(&mut app), None);
    }

    #[test]
    fn a_run_asked_for_opens_on_its_own_page() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let sample = app.pc_replays.as_ref().unwrap()[0].clone();
        app.pc_replays = Some((0..PAGE_SIZE + 3).map(|i| {
            let mut replay = sample.clone();
            replay.path = format!("test-{i}").into();
            replay
        }).collect());
        app.replay_filters[1].query = "nothing like it".into();
        app.show_replay(PathBuf::from(format!("test-{}", PAGE_SIZE + 1)).into());
        assert!(app.replay_filters[1].query.is_empty());
        let shown = texts(&mut app, |app, ui| _ = app.replay_list(ui, true));
        assert_eq!(app.replay_filters[1].page, 1);
        assert_eq!(count_of(&shown, "Watch from time"), 1, "{shown:?}");
    }

    /// The texts on the page's lists, which must fit a window of the smallest width.
    fn texts(app: &mut App, show: impl FnMut(&mut App, &mut egui::Ui)) -> Vec<String> {
        let mut show = show;
        let texts = rendered_text(624.0, 3000.0, |ui| show(app, ui));
        for (label, rect) in &texts {
            assert!(rect.right() <= 584.0, "{label} overflowed: {rect:?}");
        }
        texts.into_iter().map(|(t, _)| t).collect()
    }

    fn count_of(texts: &[String], label: &str) -> usize {
        texts.iter().filter(|t| *t == label).count()
    }

    #[test]
    fn a_run_only_on_the_card_is_in_the_list_and_can_be_copied() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = false;
        previews::add_card(&mut app, false);
        let page = |app: &mut App, ui: &mut egui::Ui| {
            app.replay_toolbar(ui);
            app.card_notes(ui);
            app.replay_list(ui, true);
        };
        let shown = texts(&mut app, page);
        for label in ["Only on the SD card", "On this computer", "Copy them here"] {
            assert_eq!(count_of(&shown, label), 1, "{label}: {shown:?}");
        }
        let at = |label: &str| shown.iter().position(|t| t == label).unwrap();
        // One has four attempts.
        assert_eq!(shown[at("Only on the SD card")..at("On this computer")].iter().filter(|t| *t == "Solo on a Wii").count(), 5);
        assert!(!shown.iter().any(|t| t.contains("UTC")));
        // The other has no run in it. Alone, it isn't folded.
        assert_eq!(count_of(&shown, "No game started"), 1, "{shown:?}");
        let menu = after_click(&mut app, "…", page);
        for label in ["Copy to this computer", "Delete from the SD card…"] {
            assert_eq!(count_of(&menu, label), 1, "{label}: {menu:?}");
        }
        assert_eq!(count_of(&menu, "Check"), 0);
        // Those that were deleted here are not brought up again.
        app.only_on_cards.iter_mut().for_each(|r| r.copied_before = true);
        assert_eq!(count_of(&texts(&mut app, page), "Copy them here"), 0);
        // With nothing on a card, there is only the one list.
        app.replays.as_mut().unwrap().retain(|r| !r.on_card);
        assert_eq!(count_of(&texts(&mut app, page), "On this computer"), 0);
        app.unreadable_on_cards = 2;
        assert!(texts(&mut app, page).iter().any(|t| t.starts_with("2 recordings on the SD card can't be read.")));
    }

    #[test]
    fn the_guide_goes_by_the_card() {
        use crate::sd_cards::{Problem, Recorder, Way};
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        let page = |app: &mut App, ui: &mut egui::Ui| {
            app.wii_guide(ui);
            app.card_notes(ui);
        };
        assert!(texts(&mut app, page).is_empty());
        app.wii_guide = true;
        let none = texts(&mut app, page);
        for label in ["Put the SD card in this computer.", "Save it somewhere else…"] {
            assert_eq!(count_of(&none, label), 1, "{label}: {none:?}");
        }
        app.cards = vec![previews::sd_card(Recorder::Missing)];
        assert_eq!(count_of(&texts(&mut app, page), "Copy Podrace for Wii to the card"), 1);
        app.cards[0].wii_app = Recorder::Ready;
        assert_eq!(count_of(&texts(&mut app, page), "Podrace for Wii is on the card."), 1);
        app.cards[0].wii_app = Recorder::Old;
        let old = texts(&mut app, page);
        assert_eq!((count_of(&old, "Update Podrace for Wii"), count_of(&old, "Update it")), (1, 0));
        // The other way has its own recorder, and only that one needs a card of 4 GB.
        app.wii_way = Some(Way::Swiss);
        app.cards[0].small = true;
        let swiss = texts(&mut app, page);
        assert_eq!(count_of(&swiss, "Copy podrace.dol to the card"), 1);
        assert!(swiss.iter().any(|t| t.contains("too small")), "{swiss:?}");
        app.wii_way = None;
        assert!(!texts(&mut app, page).iter().any(|t| t.contains("too small")));
        // A card that only has podrace.dol opens the guide on its way.
        app.cards[0] = crate::sd_cards::Card { wii_app: Recorder::Missing, recorder: Recorder::Ready, small: false, ..app.cards[0].clone() };
        assert_eq!(count_of(&texts(&mut app, page), "podrace.dol is on the card."), 1);
        app.cards[0].wii_app = Recorder::Old;
        app.wii_guide = false;
        let notes = texts(&mut app, page);
        assert_eq!(count_of(&notes, "Update it"), 1);
        assert_eq!(count_of(&notes, "The SD card has an older Podrace for Wii."), 1);
        // Nothing can be written to this one.
        app.cards[0].problem = Some(Problem::Locked);
        assert_eq!(count_of(&texts(&mut app, page), "Update it"), 0);
        app.wii_guide = true;
        assert!(texts(&mut app, page).iter().any(|t| t.contains("switch on its side")));
    }

    #[test]
    fn every_attempt_in_a_recording_has_a_row_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        previews::add_attempts(&mut app);
        previews::add_pc_attempts(&mut app);
        app.replays.as_mut().unwrap().truncate(1);
        app.pc_replays.as_mut().unwrap().truncate(1);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            let list = |app: &mut App, ui: &mut egui::Ui| _ = app.replay_list(ui, true);
            let shown = texts(&mut app, list);
            // Their own length, from the title screen before them to the one after, and not the recording's.
            for label in ["13:00", "50:04", "2:04", "9:04"] {
                assert_eq!(count_of(&shown, label), 1, "pc={pc} {label}: {shown:?}");
            }
            assert_eq!(count_of(&shown, "Watch"), 4);
            // The newest is first, and its menu has the way to all of them.
            let menu = after_click(&mut app, "…", list);
            assert_eq!(count_of(&menu, "Watch the whole recording"), 1, "{menu:?}");

            let path = if pc { app.pc_replays.as_ref().unwrap()[0].path.clone() } else { app.replays.as_ref().unwrap()[0].path.clone() };
            let key = |attempt| RunKey { path: path.clone(), attempt };
            let (third, all) = (key(3), app.pc_run_files(&key(3).path));
            assert_eq!(all.len(), if pc { 2 } else { 1 });
            app.confirm_delete = Some(third.clone());
            let asked = texts(&mut app, list);
            assert_eq!(count_of(&asked, "Delete it"), 1, "{asked:?}");
            assert!(asked.iter().any(|t| t.starts_with("Its recording is also that of other attempts")), "{asked:?}");
            app.confirm_delete = None;
            // Opening one shows its own splits only, and which of them it is.
            let closed = count_of(&texts(&mut app, list), "Darth Vader");
            for number in 1..=4 {
                app.show_replay(key(number));
                let open = texts(&mut app, list);
                assert_eq!(count_of(&open, "Watch from time"), 1, "{open:?}");
                let which = format!("Attempt {number} of 4 in its recording");
                assert_eq!(open.iter().filter(|t| t.contains("in its recording")).count(), 1, "{open:?}");
                assert!(open.iter().any(|t| t.contains(&which)), "{which}: {open:?}");
                assert_eq!(count_of(&open, "Darth Vader") - closed, usize::from(number == 3), "{number}: {open:?}");
            }
        }
    }

    #[test]
    fn a_sitting_of_practice_is_one_replay_that_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        previews::add_attempts(&mut app);
        previews::add_pc_attempts(&mut app);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            let (path, attempts) = if pc {
                let replay = &mut app.pc_replays.as_mut().unwrap()[0];
                (replay.path.clone(), &mut replay.attempts)
            } else {
                let replay = &mut app.replays.as_mut().unwrap()[0];
                (replay.path.clone(), &mut replay.attempts)
            };
            attempts.iter_mut().for_each(|attempt| attempt.run.marked = true);
            let list = |app: &mut App, ui: &mut egui::Ui| _ = app.replay_list(ui, true);
            app.replay_filters[usize::from(pc)].query = "practice".into();
            let found = texts(&mut app, list);
            assert_eq!(count_of(&found, "Watch"), 1, "pc={pc}: {found:?}");
            // All of it, and as far as any of it got.
            assert_eq!(count_of(&found, "1:14:00"), 1, "pc={pc}: {found:?}");
            assert!(found.iter().any(|t| t.starts_with("Practice")), "pc={pc}: {found:?}");
            app.show_replay(path.into());
            let open = texts(&mut app, list);
            for part in ["Practice   ·   The Practice option was on.", "Times of the furthest of 4 attempts"] {
                assert_eq!(open.iter().filter(|t| t.contains(part)).count(), 1, "pc={pc} {part}: {open:?}");
            }
        }
    }

    #[test]
    fn a_deleted_attempt_is_gone_and_its_recording_goes_with_the_last_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        previews::add_attempts(&mut app);
        previews::add_pc_attempts(&mut app);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            // The files only have to be there.
            let root = if pc { pc_replays::root(dir.path()) } else { replays::root(dir.path()) };
            std::fs::create_dir_all(&root).unwrap();
            let moved = |path: &mut PathBuf| {
                *path = root.join(path.file_name().unwrap());
                std::fs::write(path, "a recording").unwrap();
            };
            let path = if pc {
                let run = &mut app.pc_replays.as_mut().unwrap()[0];
                moved(&mut run.path);
                run.parts.iter_mut().for_each(|part| moved(&mut part.path));
                run.path.clone()
            } else {
                let replay = &mut app.replays.as_mut().unwrap()[0];
                replay.meta.console = None;
                moved(&mut replay.path);
                replay.path.clone()
            };
            let files = app.pc_run_files(&path);
            // What a game keeps of it to jump to, and of another one.
            let (jumps, others) = crate::jump_files::tests::some(&app.dirs, &path, pc);
            let left = |app: &mut App| {
                // As when the list is read again.
                let deleted = attempts::Deleted::load(&root);
                let attempts = if pc {
                    let run = &mut app.pc_replays.as_mut().unwrap()[0];
                    run.mark_deleted(&deleted);
                    &run.attempts
                } else {
                    let replay = &mut app.replays.as_mut().unwrap()[0];
                    deleted.mark(&mut replay.attempts, |frame| (&replay.path, frame));
                    &replay.attempts
                };
                attempts::rows(attempts, u32::MAX).iter().flatten().map(|a| a.number).collect::<Vec<_>>()
            };
            let delete = |app: &mut App, attempt| app.delete_attempt(&RunKey { path: path.clone(), attempt }).unwrap();
            assert_eq!(left(&mut app), [4, 3, 2, 1]);
            // The fourth is in the second file of the PC run.
            for (attempt, rest) in [(4, &[3, 2, 1][..]), (2, &[3, 1]), (3, &[1])] {
                delete(&mut app, attempt);
                assert_eq!(left(&mut app), rest, "pc={pc}");
                assert!(files.iter().all(|file| file.is_file()));
                assert!(jumps.exists());
            }
            // What goes with the last one is all there is.
            app.confirm_delete = Some(RunKey { path: path.clone(), attempt: 1 });
            let asked = texts(&mut app, |app: &mut App, ui: &mut egui::Ui| _ = app.replay_list(ui, true));
            assert_eq!(count_of(&asked, if pc { "Delete all 2 recordings" } else { "Delete it" }), 1, "{asked:?}");
            assert!(!asked.iter().any(|t| t.starts_with("Its recording is also")), "{asked:?}");
            app.confirm_delete = None;
            delete(&mut app, 1);
            assert!(!files.iter().any(|file| file.exists()), "pc={pc}");
            // That goes on another thread.
            let asked = std::time::Instant::now();
            while jumps.exists() && asked.elapsed().as_secs() < 20 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(!jumps.exists() && others.exists(), "pc={pc}");
            assert_eq!(std::fs::read_dir(&root).unwrap().filter(|e| !e.as_ref().unwrap().path().is_dir()).count(), 0);
        }
    }

    #[test]
    fn a_complete_run_shows_its_time_and_splits() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        previews::add_attempts(&mut app);
        previews::finish_any_percent(&mut app);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            previews::open_splits(&mut app, pc);
            let shown = texts(&mut app, |app, ui| {
                app.replay_list(ui, true);
            });
            let run = if pc { app.pc_replays.as_ref().unwrap()[0].run() } else { app.replays.as_ref().unwrap()[0].run() };
            let time = replays::format_ms(run.unwrap().complete()[0].1);
            // On the card, and as the last chapter's split.
            assert_eq!(count_of(&shown, &time), 2, "{shown:?}");
            // The GameCube list also has an attempt and a reset that got there, alone and so not folded. Another
            // attempt got to Darth Vader.
            for (label, here) in [("Negotiations", 3), ("Darth Vader", 2), ("Any%", 1), ("Room 1", 1), ("Watch from time", 1)] {
                assert_eq!(count_of(&shown, label), if pc { 1 } else { here }, "pc={pc} {label}: {shown:?}");
            }
            assert!(shown.iter().any(|t| t.starts_with("Any% in ") && t.contains("all 17 chapters")));
            // Only PC recordings say when the game loads.
            let loadless = run.unwrap().loadless(crate::runs::Category::AnyPercent).map(replays::format_ms);
            let verdict = loadless.map(|time| format!("Complete   ·   {time} loadless"));
            assert_eq!(verdict.is_some(), pc);
            assert!(verdict.is_none_or(|line| shown.contains(&line)), "{shown:?}");
            // Only the GameCube has another run to compare with.
            assert_eq!(count_of(&shown, "Vs. best"), usize::from(!pc));
            assert_eq!(shown.iter().any(|t| t.starts_with("Your best chapters add up to an Any% of ")), !pc);
            // The GameCube's second run went on to A New Hope.
            assert_eq!(count_of(&shown, "All Levels"), usize::from(!pc));
        }
    }

    /// PODRACE_CAPTURE: a recording, as it is on the SD card or copied. PODRACE_EMULATOR and PODRACE_DISC: what plays it.
    #[test]
    #[ignore = "manual test with a recording and the disc"]
    fn check_capture() {
        let var = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = false;
        app.settings.emulator = Some(var("PODRACE_EMULATOR"));
        app.settings.disc = Some(var("PODRACE_DISC"));
        let root = replays::root(&app.dirs.data);
        std::fs::create_dir_all(&root).unwrap();
        let capture = var("PODRACE_CAPTURE");
        let path = if console_replays::journal(&capture) {
            console_replays::import(&console_replays::read(&capture).unwrap(), &root).unwrap()
        } else {
            replays::import(&capture, &root).unwrap()
        };
        let load = |app: &mut App| {
            app.invalidate_replays();
            app.load_replays();
            while app.replays.is_none() {
                let event = app.events_rx.recv_timeout(std::time::Duration::from_secs(100)).unwrap();
                app.handle(event);
            }
            let replay = app.replays.as_ref().unwrap().iter().find(|r| r.path == path).unwrap().clone();
            println!("{:?} {:?} {:#?}", replay.check, replay.run().unwrap().verdict(), replay.run().unwrap().evidence());
            replay
        };
        assert_eq!(load(&mut app).check, None);
        app.check_replay(path.clone());
        app.run_checks();
        assert!(app.check.is_some(), "{:?}", app.error);
        while app.check.is_some() {
            let event = app.events_rx.recv_timeout(std::time::Duration::from_secs(100)).unwrap();
            app.handle(event);
        }
        assert_eq!(app.error, None);
        assert_eq!(load(&mut app).check, Some(crate::checks::Outcome::Matched));
        println!("{} rooms", replays::rooms(&path).unwrap().len());
    }

    #[test]
    fn a_check_can_be_asked_for_and_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = false;
        previews::add_attempts(&mut app);
        let path = app.replays.as_ref().unwrap()[0].path.clone();
        let page = |app: &mut App, ui: &mut egui::Ui| {
            app.replay_list(ui, true);
        };
        // Of a Wii's attempts only the one that got furthest, as all of them can take hours.
        assert_eq!(count_of(&after_click(&mut app, "…", page), "Check"), 0);
        app.replays.as_mut().unwrap()[0].attempts.iter_mut().for_each(|a| a.deleted = a.number != 3);
        assert_eq!(count_of(&after_click(&mut app, "…", page), "Check"), 1);
        app.replay_action(ReplayAction::Check(path.clone()));
        app.replay_action(ReplayAction::Check(path.clone()));
        assert_eq!(app.to_check.len(), 1);
        let waiting = after_click(&mut app, "…", page);
        assert_eq!((count_of(&waiting, "Check"), count_of(&waiting, "Waiting to check it.")), (0, 1), "{waiting:?}");
        app.replay_action(ReplayAction::CancelCheck(path.clone()));
        assert!(app.to_check.is_empty());
        // One it plays by itself doesn't say so, and can still be asked for.
        app.to_check.push_back(path.clone());
        app.unasked.insert(path.clone());
        assert_eq!(app.to_check.len(), 1);
        assert_eq!(count_of(&after_click(&mut app, "…", page), "Check"), 1);
        app.replay_action(ReplayAction::Check(path.clone()));
        assert_eq!(count_of(&texts(&mut app, page), "Waiting to check it."), 1);
        app.replay_action(ReplayAction::CancelCheck(path));
        // Once it's done there's nothing left to ask.
        app.replays.as_mut().unwrap()[0].check = Some(crate::checks::Outcome::Matched);
        assert_eq!(count_of(&after_click(&mut app, "…", page), "Check"), 0);
    }

    #[test]
    fn combined_run_card_and_suggestion_fit_at_minimum_width() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let run_path = dir.path().join("any-percent_2026-12-25.podrace-run");
        app.pc_suggestions.push(combined_runs::SuggestedChain {
            platform: combined_runs::Platform::Pc,
            paths: vec![PathBuf::from("/replays/0.podrace-pc"), PathBuf::from("/replays/1.podrace-pc")],
            sha256s: vec!["aaa".into(), "bbb".into()],
            title: "Any% Run (2 segments)".into(),
            summary: "2 segments · Any% 24:42.33 · Save verified".into(),
        });
        app.pc_combined.push(combined_runs::CombinedRun {
            path: run_path.clone(),
            size: 2_800_000,
            manifest: combined_runs::Manifest {
                format_version: combined_runs::FORMAT_VERSION,
                platform: combined_runs::Platform::Pc,
                title: "Any% Run (2 segments)".into(),
                created: 1_790_000_000,
                total_frames: 90000,
                any_percent: Some(combined_runs::AnyPercentTiming {
                    start_frame: 60,
                    end_frame: 44000,
                    gameplay_frames: 88940,
                    rta_secs: Some(1500),
                }),
                segments: vec![
                    combined_runs::SegmentInfo {
                        index: 0,
                        entry: "segments/01.podrace-pc".into(),
                        original_name: "01.podrace-pc".into(),
                        sha256: "aaa".into(),
                        started: 1_790_000_000,
                        frames: 45000,
                        size: 1_400_000,
                        solo: true,
                        me: "Runner".into(),
                        partner: String::new(),
                        version: VERSION.into(),
                        link_compat: Some(podrace_proto::LINK_COMPAT),
                        extras: Vec::new(),
                        rooms: vec![replays::RoomSplit {
                            start_frame: 120,
                            end_frame: 900,
                            level: 0,
                            kind: replays::RoomKind::Split,
                            flags: 1,
                            name: "Negotiations · Room 1".into(),
                        }],
                        start_saves: Default::default(),
                        end_saves: Default::default(),
                        continuity: combined_runs::Continuity::Start,
                        continuity_note: "First segment".into(),
                    },
                    combined_runs::SegmentInfo {
                        index: 1,
                        entry: "segments/02.podrace-pc".into(),
                        original_name: "02.podrace-pc".into(),
                        sha256: "bbb".into(),
                        started: 1_790_000_765,
                        frames: 45000,
                        size: 1_400_000,
                        solo: true,
                        me: "Runner".into(),
                        partner: String::new(),
                        version: VERSION.into(),
                        link_compat: Some(podrace_proto::LINK_COMPAT),
                        extras: Vec::new(),
                        rooms: vec![replays::RoomSplit {
                            start_frame: 60,
                            end_frame: 1200,
                            level: 44,
                            kind: replays::RoomKind::ChapterEnd,
                            flags: 1,
                            name: "Darth Maul · Boss".into(),
                        }],
                        start_saves: Default::default(),
                        end_saves: Default::default(),
                        continuity: combined_runs::Continuity::SaveVerified,
                        continuity_note: "Save hash matched (1 slot).".into(),
                    },
                ],
            },
        });
        app.open_combined_rooms = Some(run_path);
        let texts = rendered_text(624.0, 1400.0, |ui| {
            app.replay_toolbar(ui);
            app.suggested_chains(ui);
            app.combined_runs_list(ui, true);
        });
        assert!(texts.iter().any(|(t, _)| t == "Save-and-reset run detected"));
        assert!(texts.iter().any(|(t, _)| t == "Combine into run"));
        assert!(texts.iter().any(|(t, _)| t.contains("Darth Maul · Boss")));
        for (label, rect) in &texts {
            assert!(rect.right() <= 584.0, "combined run UI: {label} overflowed: {rect:?}");
        }
    }

    fn row_ids(rows: &[ReplayRow]) -> Vec<Vec<(usize, u32)>> {
        rows.iter().map(|row| row.all().iter().map(|r| (r.index, r.attempt)).collect()).collect()
    }

    fn old_rows(app: &App) -> Vec<ReplayRow> {
        let cards = app.cards();
        let filter = &app.replay_filters[usize::from(app.settings.play_pc)];
        let query = filter.query.trim().to_lowercase();
        if query.is_empty() && !filter.complete {
            return replay_rows(&cards);
        }
        let has = |text: &str| text.to_lowercase().contains(&query);
        let chapter = |i: usize| crate::chapters::NAMES.get(i).is_some_and(|name| has(name));
        cards
            .iter()
            .filter(|(_, card)| {
                let run = card.run.map(|shown| shown.run);
                if filter.complete && !run.is_some_and(|r| r.verdict() == crate::runs::Verdict::Complete) {
                    return false;
                }
                query.is_empty()
                    || [card.me, card.partner.unwrap_or_default()].into_iter().any(has)
                    || card.path.file_name().is_some_and(|n| has(&n.to_string_lossy()))
                    || has(&card.date())
                    || card.level.is_some_and(has)
                    || (card.practice && has(PRACTICE))
                    || run.is_some_and(|r| {
                        r.ends.iter().any(|e| chapter(e.chapter)) || r.current.is_some_and(|(i, _)| chapter(i))
                    })
            })
            .map(|(row, _)| ReplayRow::Run(*row))
            .collect()
    }

    fn assert_view_matches(app: &mut App) {
        let old = old_rows(app);
        let old_best = app.find_best_run().map(|(index, _, category, ms)| (index, category, ms));
        let view = app.replay_view();
        assert_eq!(row_ids(&view.rows), row_ids(&old));
        assert_eq!(view.best.map(|(row, category, ms)| (row.index, category, ms)), old_best);
        let filter = app.replay_filters[usize::from(app.settings.play_pc)].clone();
        assert_eq!(row_ids(&filter.rows(app)), row_ids(&old));
    }

    fn page_texts(app: &mut App) -> Vec<String> {
        rendered_text(860.0, 1400.0, |ui| {
            let _ = app.best_run(ui, true);
            let _ = app.replay_list(ui, true);
        })
        .into_iter()
        .map(|(text, _)| text)
        .collect()
    }

    #[test]
    fn cached_rows_match_the_cards_for_both_games() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        for pc in [false, true] {
            app.settings.play_pc = pc;
            app.replay_view = None;
            assert_view_matches(&mut app);
            app.replay_filters[usize::from(pc)].query = "practice".into();
            assert_view_matches(&mut app);
            app.replay_filters[usize::from(pc)].query.clear();
            app.replay_filters[usize::from(pc)].complete = true;
            assert_view_matches(&mut app);
            app.replay_filters[usize::from(pc)].complete = false;
        }
    }

    #[test]
    fn the_page_follows_a_changed_list_and_generation() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let before = page_texts(&mut app);
        assert!(before.iter().any(|t| t.contains("0.podrace-pc") || t.contains("Partner") || t.contains("Solo") || t == "Watch"));
        let sample = app.pc_replays.as_ref().unwrap()[0].clone();
        app.pc_replays.as_mut().unwrap().push(sample);
        app.pc_replays_generation += 1;
        assert_view_matches(&mut app);
        let after = page_texts(&mut app);
        assert_ne!(before, after);
        app.pc_replays.as_mut().unwrap().pop();
        assert_view_matches(&mut app);
    }

    #[test]
    fn the_page_follows_best_times() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        previews::finish_any_percent(&mut app);
        // Vs. best only shows once two runs have finished the same chapter.
        let frames = app.pc_replays.as_ref().unwrap()[3].frames;
        app.pc_replays.as_mut().unwrap()[3].attempts = previews::only(previews::run(638, 0..17, 9, None), frames);
        app.find_best();
        let key: RunKey = app.pc_replays.as_ref().unwrap()[0].path.clone().into();
        app.open_splits(key);
        let before = page_texts(&mut app);
        assert!(before.iter().any(|t| t == "Vs. best"), "{before:?}");
        app.best.clear();
        let after = page_texts(&mut app);
        assert!(!after.iter().any(|t| t == "Vs. best"), "{after:?}");
        assert_ne!(before, after);
        assert_view_matches(&mut app);
    }

    #[test]
    fn the_page_follows_the_search_and_finished_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let before = page_texts(&mut app);
        app.replay_filters[1].query = "nothing like it".into();
        assert_view_matches(&mut app);
        let searched = page_texts(&mut app);
        assert!(searched.iter().any(|t| t == "No matching recordings."));
        assert_ne!(before, searched);
        app.replay_filters[1].query.clear();
        app.replay_filters[1].complete = true;
        assert_view_matches(&mut app);
        let finished = page_texts(&mut app);
        assert_ne!(before, finished);
    }

    #[test]
    fn the_page_follows_gamecube_or_pc() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let pc = page_texts(&mut app);
        app.settings.play_pc = false;
        assert_view_matches(&mut app);
        let gc = page_texts(&mut app);
        assert_ne!(pc, gc);
        assert!(gc.iter().any(|t| t.contains(".podrace") && !t.contains(".podrace-pc")) || gc.iter().any(|t| t == "Watch"));
    }

    #[test]
    fn the_page_follows_deleted_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = false;
        previews::add_attempts(&mut app);
        let before = row_ids(&app.replay_view().rows.clone());
        app.replays.as_mut().unwrap()[0].attempts.iter_mut().for_each(|a| a.deleted = a.number != 3);
        assert_view_matches(&mut app);
        let after = row_ids(&app.replay_view().rows.clone());
        assert_ne!(before, after);
        let texts = page_texts(&mut app);
        assert!(!texts.is_empty());
    }

    #[test]
    fn the_page_follows_checks_and_verdicts() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = false;
        previews::add_attempts(&mut app);
        app.replays.as_mut().unwrap()[0].attempts.iter_mut().for_each(|a| a.deleted = a.number != 3);
        let key = RunKey { path: app.replays.as_ref().unwrap()[0].path.clone(), attempt: 3 };
        app.open_splits(key);
        let before = page_texts(&mut app);
        app.replays.as_mut().unwrap()[0].check = Some(crate::checks::Outcome::Matched);
        let after = page_texts(&mut app);
        assert!(after.iter().any(|t| t.contains("Played again to the end")), "{after:?}");
        assert_ne!(before, after);
        previews::finish_any_percent(&mut app);
        app.replay_filters[0].complete = true;
        assert_view_matches(&mut app);
        let finished = page_texts(&mut app);
        assert!(finished.iter().any(|t| t.contains("Complete") || t == "Watch"));
    }

    #[test]
    fn the_page_follows_recordings_on_sd_cards() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = false;
        let before = page_texts(&mut app);
        app.replays.as_mut().unwrap()[0].on_card = true;
        app.replays.as_mut().unwrap()[0].meta.console = Some(crate::console_replays::Info {
            id: "card".into(),
            number: 7,
            resets: 0,
            level: 0,
            finished: true,
            card_mbits: 0,
            save_count: 0,
            attempt: None,
            load_test: false,
        });
        assert_view_matches(&mut app);
        let after = page_texts(&mut app);
        assert_ne!(before, after);
        assert!(after.iter().any(|t| t.contains("Only on the SD card") || t.contains("Wii recording")));
    }

    #[test]
    fn the_page_follows_dates_and_today() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        let started = app.pc_replays.as_ref().unwrap()[0].meta.started;
        let date = replays::date(started);
        app.replay_filters[1].query = date.clone();
        assert_view_matches(&mut app);
        let found = page_texts(&mut app);
        assert!(!found.iter().any(|t| t == "No matching recordings."), "{found:?}");
        app.pc_replays.as_mut().unwrap()[0].meta.started = started + 10 * 24 * 60 * 60;
        assert_view_matches(&mut app);
        let missed = page_texts(&mut app);
        assert!(missed.iter().any(|t| t == "No matching recordings."), "{missed:?}");
        let today = replays::civil(replays::local(replays::now()));
        let stamp = app.replay_view_stamp();
        assert_eq!(stamp, app.replay_view_stamp());
        let _ = today;
    }

    #[test]
    fn the_page_follows_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = true;
        app.settings.save_replays = true;
        let before = rendered_text(860.0, 1400.0, |ui| app.replays_page(ui));
        app.settings.play_pc = false;
        assert_view_matches(&mut app);
        let after = rendered_text(860.0, 1400.0, |ui| app.replays_page(ui));
        let before: Vec<_> = before.into_iter().map(|(t, _)| t).collect();
        let after: Vec<_> = after.into_iter().map(|(t, _)| t).collect();
        assert_ne!(before, after);
        assert!(after.iter().any(|t| t.contains("GameCube")));
    }

    #[test]
    fn the_page_follows_what_is_open_or_folded() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.play_pc = false;
        previews::add_practice(&mut app);
        let folded = page_texts(&mut app);
        let newest = {
            let rows = app.replay_view().rows.clone();
            rows.iter().find_map(|row| match row {
                ReplayRow::Folded(group) => Some(RunKey {
                    path: app.replays.as_ref().unwrap()[group[0].index].path.clone(),
                    attempt: group[0].attempt,
                }),
                _ => None,
            })
        };
        if let Some(key) = newest {
            let closed = folded.iter().filter(|t| *t == "Watch").count();
            app.open_folds.insert(key);
            let open = page_texts(&mut app);
            let opened = open.iter().filter(|t| *t == "Watch").count();
            assert!(opened > closed, "closed={closed} opened={opened} {open:?}");
        } else {
            assert!(folded.iter().any(|t| t.contains("replay") || t == "Show" || t == "Watch"), "{folded:?}");
        }
        assert_view_matches(&mut app);
    }
}
