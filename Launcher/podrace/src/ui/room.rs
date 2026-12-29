//! The room both players sit in before a run.

use super::*;

/// How wide the chat is, beside what the room is at.
fn chat_width(total: f32) -> f32 {
    (total * 0.36).clamp(180.0, 260.0)
}

impl App {
    pub(super) fn lobby_view(&mut self, ui: &mut egui::Ui) {
        let is_pc = self.lobby.as_ref().is_some_and(|l| l.mode == RoomMode::Pc);
        let options_before = self.lobby.as_ref().map(|lobby| lobby.spectator);
        let dolphin_open = !is_pc && self.dolphin_open(ui.ctx());
        let in_run = self.run.is_some();
        self.read_ended_replay();
        let view = ui.available_height();
        let mut leave = false;
        let mut does = None;

        egui::ScrollArea::vertical().id_salt("room").auto_shrink([false, false]).show(ui, |ui| {
            let page = ui.cursor().top();
            page_body(ui, |ui| {
                self.room_band(ui, in_run, &mut leave);
                self.banners(ui);
                let total = ui.available_width();
                let side = chat_width(total);
                ui.horizontal_top(|ui| {
                    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, PANEL_GAP);
                    let top = ui.cursor().top();
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.set_width(total - side - PANEL_GAP);
                        does = self.room_lead(dolphin_open).show(ui);
                        self.seats(ui, is_pc);
                        if let Some(run) = self.run.as_ref().filter(|r| r.status != "ended" && r.desync.is_none()) {
                            if !run.repairs.is_empty() {
                                ui.add(egui::Label::new(RichText::new(crate::repair_notice(&run.repairs)).color(ACCENT)).wrap());
                            }
                        }
                        if !in_run {
                            self.this_run(ui, is_pc);
                        }
                        if self.lobby.as_ref().is_some_and(|l| l.seat == 0) {
                            card(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 8.0;
                                heading(ui, "Watch live");
                                self.sharing_controls(ui, true);
                            });
                        }
                        if is_pc {
                            play::restart_tip(ui);
                        }
                    });
                    // Down to the bottom of the window, so the field to type in is always there.
                    let height = (view - (top - page) - 24.0).max(220.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.set_width(side);
                        self.chat(ui, height);
                    });
                });
            });
        });

        if let Some(does) = does {
            self.act(ui.ctx(), does);
        }
        if leave {
            self.leave();
        }
        if self.lobby.as_ref().map(|lobby| lobby.spectator) != options_before {
            self.sync_host_room_settings();
        }
    }

    /// The room's code and the way out.
    fn room_band(&mut self, ui: &mut egui::Ui, in_run: bool, leave: &mut bool) {
        let height = if ui.available_width() < 680.0 { 46.0 } else { 58.0 };
        let code = self.lobby.as_ref().and_then(|l| l.code.clone());
        band(ui, height, |ui| {
            match code {
                Some(code) => {
                    game_text(ui, &code, height, 6.0, ACCENT);
                    if ui.button("Copy code").on_hover_text("Copy the code to send it to your partner.").clicked() {
                        self.act(ui.ctx(), lead::Do::CopyCode);
                    }
                }
                None => _ = game_text(ui, "Room", height, 0.0, ACCENT),
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                *leave = ui
                    .add_enabled(!in_run, egui::Button::new("Leave room"))
                    .on_disabled_hover_text("Stop the game first.")
                    .clicked();
            });
        });
    }

    /// Both players in controller port order, with what each is at.
    fn seats(&mut self, ui: &mut egui::Ui, is_pc: bool) {
        let synced = self.uses_synced_room_settings();
        let my_codes = self.codes.hash();
        let Some(lobby) = &self.lobby else { return };
        let run = self.run.as_ref();
        let spectate = !is_pc && run.map_or(synced && lobby.room_settings.spectator, |run| run.spectate);
        let swapped = !is_pc && !spectate && run.map_or(lobby.swapped, |run| run.swapped);
        let no_link = run.is_some_and(|r| r.playing && matches!(r.status.as_str(), "connecting" | "linking"));
        // Without shared settings, each runs their own codes.
        let own_codes = |codes: &Option<String>| {
            (!is_pc && !synced).then(|| {
                let codes = codes.as_ref().and_then(|c| c.split(':').next()?.parse().ok());
                count(codes.unwrap_or(0), "Gecko code")
            })
        };
        let mut seats: [Option<Seat>; 2] = [None, None];
        let mut take = |seat: u8, name: &str, ready: bool, codes: &Option<String>, you: bool| {
            let i = usize::from(seat.min(1) ^ u8::from(swapped));
            let watching = spectate && i == 1;
            let status = match run {
                Some(run) if watching && run.watcher_left => ("Stopped watching", WEAK),
                Some(_) if no_link && !you => ("No link", BAD),
                Some(_) if watching => ("Watching", GOOD),
                Some(_) => ("Playing", GOOD),
                None if ready => ("Ready", GOOD),
                None => ("Not ready", WEAK),
            };
            let role = match (spectate, i) {
                (true, 0) => "Players 1 and 2",
                (true, _) => "Watching",
                (_, 0) => "Player 1",
                _ => "Player 2",
            };
            let mut about = format!("{role}, {}", if seat == 0 { "host" } else { "guest" });
            if you {
                about.push_str(", you");
            }
            if let Some(codes) = own_codes(codes) {
                about.push_str(&format!("  ·  {codes}"));
            }
            seats[i] = Some(Seat { name: name.to_owned(), about, status });
        };
        take(lobby.seat, self.settings.name.trim(), lobby.ready, &my_codes, true);
        if let Some(peer) = &lobby.peer {
            take(peer.seat, &peer.player.name, peer.ready, &peer.player.codes, false);
        }
        let mut swap = None;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            for (i, seat) in seats.iter().enumerate() {
                let ports = match (spectate, i) {
                    (true, 0) => Ports::Both,
                    (true, _) => Ports::Watching,
                    (false, i) => Ports::One(i as u8),
                };
                seat_row(ui, ports, seat.as_ref());
            }
            if swap_available(lobby, run.is_some(), spectate) {
                swap = swap_ports(ui, lobby);
            }
        });
        if let Some(msg) = swap {
            lobby.room.send(msg);
        }
    }

    /// What the next run has on, in a line or two, and under Change what can be changed.
    fn this_run(&mut self, ui: &mut egui::Ui, is_pc: bool) {
        let Some(lobby) = &self.lobby else { return };
        let host = lobby.seat == 0;
        let synced = self.uses_synced_room_settings();
        let on = self.mods_on();
        let mods = if on.is_empty() { "No mods".to_string() } else { on.join(", ") };
        let mut shared = Vec::new();
        let mut watched = false;
        if !is_pc {
            let room = &lobby.room_settings;
            watched = synced && if host { lobby.spectator } else { room.spectator };
            if watched {
                shared.push("spectator mode");
            }
        }
        let delay = match self.settings.delay {
            0 => "auto input delay".into(),
            n => format!("{} of input delay", count(usize::from(n), "frame")),
        };
        if host && !watched {
            shared.push(&delay);
        }
        let mode = lobby.mode;
        shared.push(if self.settings.save_replays || self.shares(mode) { "saving a replay" } else { "no replay" });
        let port = self.my_pc_controls();
        let mine = is_pc.then(|| {
            let device = setup::device_name(self.settings.pc_players[port].controller);
            format!("You: {device}, {}", if self.settings.pc_windowed { "windowed" } else { "fullscreen" })
        });
        let open = self.room_options;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                heading(ui, "This run");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.link(if open { "Done" } else { "Change" }).clicked() {
                        self.room_options = !open;
                    }
                });
            });
            if !open {
                for line in [mods, facts(&shared)].into_iter().chain(mine) {
                    ui.add(egui::Label::new(RichText::new(line).color(WEAK)).wrap());
                }
                return;
            }
            self.run_options(ui);
            checkbox(ui, &mut self.settings.save_replays, "Save a replay");
            if host && !watched {
                self.delay_slider(ui, is_pc);
            }
            if is_pc {
                self.room_display(ui, port);
            }
        });
    }

    fn delay_slider(&mut self, ui: &mut egui::Ui, is_pc: bool) {
        ui.horizontal(|ui| {
            ui.label("Input delay");
            ui.spacing_mut().slider_width = (ui.available_width() - 84.0).clamp(60.0, 160.0);
            let slider = egui::Slider::new(&mut self.settings.delay, 0..=6).custom_formatter(|n, _| match n as u8 {
                0 => "Auto".into(),
                1 => "1 frame".into(),
                n => format!("{n} frames"),
            });
            ui.add(slider).on_hover_text(if is_pc {
                "Frames between a press and the game seeing it. Auto is 1 frame, whatever the link. A higher number feels less sharp but corrects less on a long link. It counts for both of you."
            } else {
                "Frames between a press and the game seeing it. Lower feels sharper but rolls back more on a long link. Auto starts at 2 and each game adjusts it to the link as you play, up to 6. Pick a number to hold it there for both of you."
            });
        });
    }

    /// A guest plays Player 2's controls, or Player 1's if only those were ever set up.
    fn my_pc_controls(&self) -> usize {
        let host = self.lobby.as_ref().is_some_and(|l| l.seat == 0);
        usize::from(!host && !self.settings.guest_plays_player_1())
    }

    fn room_display(&mut self, ui: &mut egui::Ui, port: usize) {
        let host = self.lobby.as_ref().is_some_and(|l| l.seat == 0);
        let s = &mut self.settings;
        checkbox(ui, &mut s.pc_show_ping, "Show ping").on_hover_text(
            "Show the round trip to your partner in place of the frame counter at the bottom right of your game.",
        );
        let size = match s.pc_resolution {
            Some((w, h)) => format!("{w} × {h}"),
            None if host => "game default".into(),
            None => "host's default".into(),
        };
        let mode = if s.pc_windowed { "windowed" } else { "fullscreen" };
        let device = setup::device_name(s.pc_players[port].controller);
        let row = |ui: &mut egui::Ui, text: String, link: &str, tip: &str| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let clicked = ui.link(link).clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(WEAK)).truncate()).on_hover_text(tip);
                    });
                    clicked
                })
                .inner
            })
            .inner
        };
        let tip = "Your partner picks their own. If you leave resolution on the game default, the guest starts with the host's saved resolution.";
        if row(ui, format!("Display: {size}, {mode}"), "Settings", tip) {
            self.open_settings(SettingsTab::Game);
        }
        let tip = format!("You play with your Player {} controls.", port + 1);
        if row(ui, format!("Controls: {device}"), "Controls", &tip) {
            self.page = Page::Controls;
            self.controls_port = port as u8 + 1;
        }
    }

    /// Chat and what happened, as tall as it may be.
    fn chat(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(lobby) = &mut self.lobby else { return };
        let mut sent = None;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(height - PANEL_PAD.sum().y);
            ui.spacing_mut().item_spacing.y = 8.0;
            heading(ui, "Chat");
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut lobby.chat)
                        .hint_text("Say something")
                        .margin(Margin::symmetric(10, 7))
                        .min_size(Vec2::new(0.0, 34.0))
                        .align(Align2::LEFT_CENTER)
                        .desired_width(ui.available_width()),
                ).on_hover_text("Press Enter to send it.");
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    if !lobby.chat.trim().is_empty() {
                        sent = Some(std::mem::take(&mut lobby.chat));
                    }
                    edit.request_focus();
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    egui::ScrollArea::vertical()
                        .id_salt("chat")
                        .max_height(ui.available_height())
                        .stick_to_bottom(true)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if self.log.is_empty() {
                                ui.label(RichText::new("Nothing yet.").color(FAINT));
                            }
                            for line in &self.log {
                                ui.add(egui::Label::new(line).wrap());
                            }
                        });
                });
            });
        });
        if let Some(text) = sent {
            self.log.push(format!("{}: {text}", self.settings.name.trim()));
            lobby.room.send(ClientMsg::Chat { text });
        }
    }
}

/// "auto input delay", "saving a replay" as "Auto input delay, saving a replay".
fn facts(parts: &[&str]) -> String {
    let text = parts.join(", ");
    text.get(..1).map_or(String::new(), |first| first.to_uppercase() + &text[1..])
}

fn swap_available(lobby: &crate::Lobby, in_run: bool, spectate: bool) -> bool {
    !in_run && lobby.mode == RoomMode::GameCube && lobby.player_ports && lobby.seat == 0 && !spectate
}

fn swap_ports(ui: &mut egui::Ui, lobby: &crate::Lobby) -> Option<ClientMsg> {
    let peer_supports_ports = lobby.peer.as_ref().is_some_and(|p| p.player.player_ports);
    ui.add_enabled(peer_supports_ports, egui::Button::new(RichText::new("Swap ports").size(13.0)).min_size(Vec2::new(0.0, 28.0)))
        .on_hover_text("Swap Player 1 and Player 2. Both players will need to ready up again.")
        .on_disabled_hover_text(if lobby.peer.is_none() {
            "Available once your partner joins."
        } else {
            "Your partner needs a newer version of Podrace."
        })
        .clicked()
        .then_some(ClientMsg::SetPlayerPorts { swapped: !lobby.swapped })
}

struct Seat {
    name: String,
    /// Their ports, and whether they host.
    about: String,
    status: (&'static str, Color32),
}

/// "no mods", "1 mod" or "2 mods".
fn count(n: usize, what: &str) -> String {
    match n {
        0 => format!("no {what}s"),
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}

/// The controller ports a room card's player plays.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ports {
    /// One port, from 0.
    One(u8),
    /// Spectator mode's host: ports 1 and 2.
    Both,
    /// Spectator mode's guest: none.
    Watching,
}

/// Who the first level gives each player.
const PLAYERS: [Face; 2] = [Face::QuiGon, Face::ObiWan];

/// How big a player's portrait or number is.
const BADGE: f32 = 46.0;

fn seat_badge(ui: &mut egui::Ui, ports: Ports, taken: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(BADGE), Sense::hover());
    let p = ui.painter();
    let center = rect.center();
    let fill = |color: Color32| if taken { color.gamma_multiply(0.16) } else { Color32::TRANSPARENT };
    let ring = |color: Color32| if taken { color } else { EDGE_HOVER };
    let digit = |color: Color32| if taken { color } else { FAINT };
    match ports {
        Ports::One(port) => {
            let seat = usize::from(port.min(1));
            let color = SEAT[seat];
            if taken && face(ui, center, BADGE, PLAYERS[seat], color) {
                return;
            }
            p.circle_filled(center, BADGE / 2.0 - 1.0, fill(color));
            p.circle_stroke(center, BADGE / 2.0 - 2.0, Stroke::new(2.0, ring(color)));
            let galley = art::menu_layout(p, &(port + 1).to_string(), 32.0, 0.0);
            art::paint_menu(p, center - galley.size() / 2.0, galley, digit(color));
        }
        Ports::Both => {
            // Each half of the ring in its port's colour, a digit in each.
            let at = [center - Vec2::new(9.0, 6.0), center + Vec2::new(9.0, 6.0)];
            if taken && (0..2).all(|i| face(ui, at[i], 30.0, PLAYERS[i], SEAT[i])) {
                return;
            }
            let (left, right) = (SEAT[0], SEAT[1]);
            p.circle_filled(center, BADGE / 2.0 - 1.0, fill(left));
            let half = |from: f32, color: Color32| {
                let points: Vec<Pos2> = (0..=24)
                    .map(|i| {
                        let a = from + std::f32::consts::PI * i as f32 / 24.0;
                        center + Vec2::new(a.cos(), a.sin()) * (BADGE / 2.0 - 2.0)
                    })
                    .collect();
                p.add(egui::Shape::line(points, Stroke::new(2.0, ring(color))));
            };
            half(std::f32::consts::FRAC_PI_2, left);
            half(-std::f32::consts::FRAC_PI_2, right);
            for (text, color, dx) in [("1", left, -8.0), ("2", right, 8.0)] {
                let galley = art::menu_layout(p, text, 24.0, 0.0);
                let at = center + Vec2::new(dx, 0.0) - galley.size() / 2.0;
                art::paint_menu(p, at, galley, digit(color));
            }
        }
        Ports::Watching => {
            p.circle_stroke(center, BADGE / 2.0 - 2.0, Stroke::new(2.0, if taken { WEAK } else { EDGE_HOVER }));
            // An eye: two arcs and a pupil.
            let color = if taken { WEAK } else { FAINT };
            let arc = |sign: f32| {
                let points: Vec<Pos2> = (0..=20)
                    .map(|i| {
                        let t = i as f32 / 20.0;
                        let x = -11.0 + 22.0 * t;
                        let y = sign * 7.0 * (std::f32::consts::PI * t).sin();
                        center + Vec2::new(x, y)
                    })
                    .collect();
                p.add(egui::Shape::line(points, Stroke::new(2.0, color)));
            };
            arc(1.0);
            arc(-1.0);
            p.circle_filled(center, 3.0, color);
        }
    }
}

/// One player, or the seat that is open.
fn seat_row(ui: &mut egui::Ui, ports: Ports, seat: Option<&Seat>) {
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), BADGE), Layout::left_to_right(Align::Center), |ui| {
        seat_badge(ui, ports, seat.is_some());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match seat {
                Some(Seat { status: (text, color), .. }) => {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new(*text).color(*color));
                    dot(ui, *color);
                }
                None => _ = ui.add(egui::Spinner::new().size(16.0).color(WEAK)),
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.spacing_mut().interact_size.y = 18.0;
                    let (name, about, color) = match seat {
                        Some(seat) => (seat.name.as_str(), seat.about.as_str(), TEXT),
                        None => ("Open seat", "Waiting for your partner", WEAK),
                    };
                    ui.add_space(1.0);
                    ui.add(egui::Label::new(RichText::new(name).font(display(23.0)).color(color)).truncate())
                        .on_hover_text(name);
                    ui.add(egui::Label::new(RichText::new(about).small().color(WEAK)).truncate()).on_hover_text(about);
                });
            });
        });
    });
}
