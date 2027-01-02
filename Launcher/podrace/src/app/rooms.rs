//! Rooms: joining and leaving one, its settings, and what its server says.

use crate::*;

impl App {
    pub(crate) fn player_for(&self, mode: RoomMode) -> PlayerInfo {
        match mode {
            RoomMode::GameCube => PlayerInfo {
                name: self.settings.name.trim().to_string(),
                version: VERSION.to_string(),
                game: self.disc_id.as_ref().map(|d| d.game.clone()),
                revision: self.disc_id.as_ref().map(|d| d.revision),
                link: podrace_proto::LINK_COMPAT,
                player_ports: true,
                mods: Some(mods::game_keys(mode, self.mod_list(mode))),
            },
            RoomMode::Pc => PlayerInfo {
                name: self.settings.name.trim().to_string(),
                version: VERSION.to_string(),
                game: Some(podrace_proto::PC_JP_1_0.to_string()),
                revision: None,
                link: podrace_proto::LINK_COMPAT,
                player_ports: false,
                mods: Some(mods::game_keys(mode, self.mod_list(mode))),
            },
        }
    }

    pub(crate) fn local_room_settings(&self, game: RoomMode) -> RoomSettings {
        // A mod this Podrace doesn't have stops the run before it starts (room_mods).
        let mut mods: Vec<_> = self
            .mod_list(game)
            .iter()
            .filter(|m| m.shared(game) && self.settings.mods(game).contains(&m.id))
            .map(|m| self.with_options(game, m))
            .collect();
        if mods::options_fit(game, &mods).is_err() {
            // More than a message to the server holds, which stops the run too.
            mods.iter_mut().for_each(|m| m.set.clear());
        }
        let mods: Vec<_> = mods.iter().map(mods::Mod::room_mod).collect();
        if game == RoomMode::Pc {
            // A PC room only carries the PC game's own options.
            return RoomSettings { mods, ..RoomSettings::default() };
        }
        RoomSettings {
            pause_rollback_on_dropout: self.settings.pause_rollback_on_dropout,
            dual_core: self.settings.dual_core,
            fast_loads: self.lobby.as_ref().is_some_and(|lobby| lobby.seat == 0 && lobby.fast_loads),
            codes_ini: self.codes.active_ini(),
            code_names: self.codes.active_names(),
            mods,
            ..RoomSettings::default()
        }
    }

    pub(crate) fn sync_host_room_settings(&mut self) {
        let Some(game) = self.lobby.as_ref().map(|l| l.mode) else { return };
        if self.run.is_some() {
            return;
        }
        let next = self.local_room_settings(game);
        if let Some(lobby) = &mut self.lobby {
            if lobby.seat == 0 && !lobby.offline && lobby.room_settings != next {
                lobby.ready = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = false;
                }
                lobby.room_settings = next.clone();
                lobby.room.send(ClientMsg::SetRoomSettings { settings: next });
                if lobby.restart {
                    // Both ready up by hand for a run that isn't as the last one was.
                    lobby.stop_restart();
                    self.share_over();
                }
            }
        }
    }

    /// In a room of the GameCube version, where the host's settings are the ones that count.
    pub(crate) fn gamecube_room(&self) -> Option<&Lobby> {
        self.lobby.as_ref().filter(|l| l.mode == RoomMode::GameCube)
    }

    pub(crate) fn ready_to_connect(&mut self, mode: RoomMode) -> Result<(), String> {
        if self.settings.name.trim().is_empty() {
            return Err("Enter your name.".into());
        }
        match mode {
            RoomMode::GameCube => self.ready_to_play(),
            RoomMode::Pc => {
                let install = match self.pc_install().cloned() {
                    Some(Ok(install)) => install,
                    Some(Err(why)) => return Err(why.to_string()),
                    None => return Err("Choose your PC game folder first.".into()),
                };
                if !pc::WINE {
                    pc::find_runner()?;
                }
                let prefix = pc::prefix(&self.dirs.data);
                if let Some(why) = pc::launch_blocker(&prefix, &install, &self.dirs.data.join("pc-run.log")) {
                    return Err(why);
                }
                Ok(())
            }
        }
    }

    /// The disc and the emulator are there to start the game.
    pub(crate) fn ready_to_play(&self) -> Result<(), String> {
        match &self.disc_id {
            None => return Err("Choose your LEGO Star Wars disc image.".into()),
            Some(id) if id.game != disc::LSW1 => {
                return Err(format!(
                    "That disc is {}, not LEGO Star Wars: The Video Game (USA, {}).",
                    id.game,
                    disc::LSW1
                ))
            }
            _ => {}
        }
        if game::find_emulator(&self.settings).is_none() {
            return Err(
                "The emulator (podrace-emu) isn't beside Podrace. Set it in Settings.".into(),
            );
        }
        Ok(())
    }

    pub(crate) fn connect(&mut self, mode: RoomMode, room: Option<String>) {
        (self.error, self.ended) = (None, None);
        if self.lobby.is_some() {
            self.error = Some("Leave your current room first.".into());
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
        if self.solo.is_some() {
            self.error = Some("Close your solo run first.".into());
            return;
        }
        if self.pc_starting || self.pc_game.is_some() {
            self.error = Some("Close the PC game first.".into());
            return;
        }
        if let Err(e) = self.ready_to_connect(mode) {
            self.error = Some(e);
            return;
        }
        let pc_lock = if mode == RoomMode::Pc {
            match pc_saves::open_room(&self.dirs.data) {
                Ok(lock) => Some(lock),
                Err(e) => {
                    self.error = Some(format!("Couldn't open the PC co-op folder: {e}"));
                    return;
                }
            }
        } else {
            None
        };
        if room.is_some() || self.sharing.as_ref().is_some_and(|s| s.mode != mode) {
            self.sharing = None; // Only a room's host can.
        }
        self.load_mods(mode);
        self.save_settings();
        let url = if self.host_here && room.is_none() {
            if let Err(e) = self.start_hosting() {
                self.error = Some(e);
                return;
            }
            vec![format!("ws://127.0.0.1:{}", self.settings.host_port)]
        } else {
            net::server_urls(self.settings.server())
        };
        let wake = self.wake.clone();
        self.room_generation += 1;
        let room_conn = net::connect(
            url.clone(),
            room,
            self.player_for(mode),
            None,
            self.room_generation,
            self.events_tx.clone(),
            move || wake(),
        );
        self.log.clear();
        let initial_settings = self.local_room_settings(mode);
        self.lobby = Some(Lobby {
            mode,
            room: room_conn,
            code: None,
            seat: 0,
            id: String::new(),
            peer: None,
            ready: false,
            swapped: false,
            room_settings: initial_settings,
            fast_loads: false,
            chat: String::new(),
            offline: false,
            urls: url,
            resume: None,
            reconnect: None,
            held_signals: Vec::new(),
            held_end: None,
            host_gone: false,
            host_saves: None,
            host_card: None,
            card_kept: None,
            host_start: Default::default(),
            _pc_lock: pc_lock,
            peer_away: false,
            peer_by: None,
            restart: false,
            restart_until: None,
            session: 0,
            same_session: false,
            run_over: None,
            run_with: None,
            starting: false,
            told_mods: None,
        });
    }

    /// Offline mid-run with a seat the server holds: try to take it back when it's time.
    pub(crate) fn reconnect_room(&mut self, ctx: &egui::Context) {
        let mode = self.lobby.as_ref().map_or(RoomMode::GameCube, |l| l.mode);
        let player = self.player_for(mode);
        let Some(lobby) = &mut self.lobby else { return };
        let Some(reconnect) = &lobby.reconnect else {
            return;
        };
        let now = std::time::Instant::now();
        if now < reconnect.at {
            ctx.request_repaint_after(reconnect.at - now);
            return;
        }
        let (Some(code), Some(token)) = (lobby.code.clone(), lobby.resume.clone()) else {
            lobby.reconnect = None;
            return;
        };
        // Due again only once this attempt fails (Event::Disconnected).
        lobby.reconnect.as_mut().unwrap().at = reconnect.until;
        let wake = self.wake.clone();
        self.room_generation += 1;
        lobby.room = net::connect(
            lobby.urls.clone(),
            Some(code),
            player,
            Some(token),
            self.room_generation,
            self.events_tx.clone(),
            move || wake(),
        );
    }

    pub(crate) fn start_hosting(&mut self) -> Result<(), String> {
        if self.hosted.is_some() {
            return Ok(());
        }
        let addr = SocketAddr::from(([0, 0, 0, 0], self.settings.host_port));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind(addr))
            .map_err(|e| format!("Couldn't open port {}: {e}", self.settings.host_port))?;
        runtime.spawn(podrace_server::serve(listener));
        self.hosted = Some(runtime);
        Ok(())
    }

    pub(crate) fn leave(&mut self) {
        if let Some(run) = &mut self.run {
            run.stop("the other player left the room");
        }
        self.lobby = None;
        self.share_over();
        self.pending_signals.clear();
        if let Some(runtime) = self.hosted.take() {
            runtime.shutdown_background();
        }
    }

    /// Leaves a room that went away during the run. True if it had. While the seat is held, the launcher
    /// still gets back to it.
    pub(crate) fn leave_gone_room(&mut self) -> bool {
        let Some(lobby) = &self.lobby else { return false };
        if lobby.offline && lobby.reconnect.is_none() {
            self.leave();
            self.error = Some("Lost the room server.".into());
        } else if lobby.host_gone {
            self.leave();
            self.notice = Some("The host closed the room.".into());
        } else {
            return false;
        }
        true
    }

    pub(crate) fn compatible(&self, peer: &PlayerInfo) -> Result<(), String> {
        let mode = self.lobby.as_ref().map_or(RoomMode::GameCube, |l| l.mode);
        let mine = self.player_for(mode);
        compatible_players(&mine, peer)?;
        self.room_mods(peer).map(|_| ())
    }

    pub(crate) fn on_server(&mut self, msg: ServerMsg) {
        let Some(game) = self.lobby.as_ref().map(|l| l.mode) else { return };
        let local_settings = self.local_room_settings(game);
        let Some(lobby) = &mut self.lobby else { return };
        match msg {
            ServerMsg::Joined {
                room,
                seat,
                id,
                player_ports,
                room_settings,
                fast_loads_supported,
                mod_options,
                resume,
            } => {
                if lobby.offline && lobby.code.as_deref() == Some(room.as_str()) {
                    // Back in the room, mid-run or after it. Any end that the partner's run had meanwhile, and
                    // whether they're ready, come next.
                    lobby.offline = false;
                    lobby.reconnect = None;
                    for data in lobby.held_signals.drain(..) {
                        lobby.room.send(ClientMsg::Signal { data });
                    }
                    if let Some(reason) = lobby.held_end.take() {
                        lobby.room.send(ClientMsg::Ended { reason });
                    }
                    if let Some(peer) = &mut lobby.peer {
                        peer.ready = false;
                        lobby.peer_by = Some(std::time::Instant::now() + PEER_WAIT);
                    }
                    self.log.push("Back in the room.".into());
                    if self.run.is_none() {
                        self.sync_host_room_settings();
                        self.after_room_run(game);
                    }
                    return;
                }
                if !(player_ports && room_settings && fast_loads_supported && mod_options && resume.is_some()) {
                    self.leave();
                    self.error = Some(
                        "This room server is too old for this Podrace. Whoever runs it has to update it.".into(),
                    );
                    return;
                }
                lobby.resume = resume;
                // Whoever reads the report could join with the code.
                if seat == 0 {
                    self.log.push_private(
                        format!("Room {room} is open. Send your partner the code."),
                        "The room is open.".into(),
                    );
                } else {
                    self.log.push_private(format!("Joined room {room}."), "Joined the room.".into());
                }
                lobby.code = Some(room);
                lobby.seat = seat;
                lobby.id = id;
                if seat == 0 {
                    lobby.room_settings = local_settings.clone();
                    lobby.room.send(ClientMsg::SetRoomSettings {
                        settings: local_settings,
                    });
                }
            }
            ServerMsg::Peer { seat, id, player } => {
                // Coming back into the room repeats who's there.
                if lobby.peer.as_ref().is_some_and(|p| p.id == id) {
                    lobby.peer_by = None;
                    return;
                }
                self.log.push(format!("{} is here.", player.name));
                // Someone new: a reset of the last run isn't theirs to go on from.
                lobby.run_partner_left();
                lobby.peer = Some(Peer {
                    seat,
                    id,
                    player,
                    ready: false,
                    looks: Vec::new(),
                });
                lobby.told_mods = None;
                if lobby.seat == 0 {
                    lobby.room_settings = local_settings.clone();
                    lobby.room.send(ClientMsg::SetRoomSettings {
                        settings: local_settings,
                    });
                }
                self.tell_mods();
            }
            ServerMsg::PeerAway => {
                lobby.peer_away = true;
                if let Some(peer) = &lobby.peer {
                    self.log.push(format!(
                        "{} lost the room server; the run carries on over the link.",
                        peer.player.name
                    ));
                }
            }
            ServerMsg::PeerBack => {
                lobby.peer_away = false;
                if let Some(peer) = &lobby.peer {
                    self.log
                        .push(format!("{} is back in the room.", peer.player.name));
                }
            }
            ServerMsg::PeerLeft if self.run.is_some() => {
                // Mid-run the game's own link decides: it ends the run if the other game is gone.
                let name = lobby
                    .peer
                    .as_ref()
                    .map(|p| p.player.name.clone())
                    .unwrap_or_default();
                self.log.push(format!(
                    "{name} left the room; the run carries on over the link."
                ));
                if lobby.seat != 0 {
                    lobby.host_gone = true;
                } else {
                    // The seat is free for the next to join once the run ends.
                    lobby.peer = None;
                    lobby.run_partner_left();
                    lobby.ready = false;
                    lobby.swapped = false;
                }
            }
            ServerMsg::PeerLeft => {
                lobby.starting = false;
                if lobby.seat != 0 {
                    self.leave();
                    self.notice = Some("The host closed the room.".into());
                    return;
                }
                if let Some(peer) = lobby.peer.take() {
                    self.log.push(format!("{} left.", peer.player.name));
                }
                lobby.ready = false;
                lobby.swapped = false;
                // They left after a reset, so the next run is a new one, with whoever comes next.
                lobby.run_partner_left();
                self.share_over();
            }
            ServerMsg::PeerReady { ready } => {
                lobby.starting = false;
                let Some(peer) = &mut lobby.peer else { return };
                peer.ready = ready;
                if !ready && lobby.restart {
                    let why = format!("{} isn't restarting the run.", peer.player.name);
                    return self.cancel_restart(why);
                }
                self.restart_if_ready();
            }
            ServerMsg::PlayerPorts { swapped } => {
                if lobby.mode != RoomMode::GameCube {
                    return;
                }
                lobby.swapped = swapped;
                lobby.starting = false;
                lobby.ready = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = false;
                }
            }
            ServerMsg::RoomSettings { settings } => {
                lobby.room_settings = settings;
                lobby.stop_restart();
                lobby.starting = false;
                lobby.ready = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = false;
                }
            }
            ServerMsg::Start {
                delay,
                run,
                swapped,
                fast_loads,
            } => {
                // Any here are left from the last run: the server sends Start before this run's. An old
                // offer would keep the new link from opening for 10 seconds or more.
                self.pending_signals.clear();
                lobby.ready = false;
                (lobby.restart, lobby.restart_until) = (false, None);
                lobby.starting = false;
                if let Some(peer) = &mut lobby.peer {
                    peer.ready = false;
                }
                lobby.run_with = lobby.peer.as_ref().map(|peer| peer.id.clone());
                self.log.note_run(replays::now(), run.clone());
                self.start_run(delay, run, swapped, fast_loads);
            }
            ServerMsg::PeerEnded { reason } => {
                let name = lobby
                    .peer
                    .as_ref()
                    .map(|p| p.player.name.clone())
                    .unwrap_or_default();
                let was_reset = reason == "reset" && lobby.mode == RoomMode::Pc;
                // Readying up and starting again by itself is for a run both were in. Without one, whoever
                // has the other seat could start the host's game and be sent its saves.
                let reset = was_reset
                    && lobby.has_run_partner()
                    && (self.run.is_some() || lobby.run_over.is_some_and(|at| at.elapsed() < RESET_WINDOW));
                if reset {
                    lobby.restart = true;
                    lobby.same_session = true;
                }
                let why = if was_reset {
                    format!("{name} reset the run")
                } else if reason == "stopped" {
                    format!("{name} stopped the run")
                } else {
                    format!("{name}'s game ended: {reason}")
                };
                match &mut self.run {
                    // Ours ends too, saying why: the games can't go on apart.
                    Some(run) if run.status != "ended" && !run.stopping => {
                        run.peer_ended = true;
                        run.peer_failed = ending::failed(&reason);
                        let why = run.never_linked().unwrap_or(why);
                        run.stop(&why);
                    }
                    Some(_) => {}
                    None => {
                        self.log.push(format!("{why}."));
                        if reset {
                            self.ready_to_restart();
                        }
                    }
                }
            }
            ServerMsg::Signal { data } => {
                if let Some(told) = mods::from_message(&data) {
                    if let Some(start) = told.start.filter(|start| lobby.seat != 0 && *start != lobby.host_start) {
                        lobby.host_start = start;
                        if std::mem::take(&mut lobby.ready) {
                            lobby.room.send(ClientMsg::Ready { ready: false, swapped: lobby.swapped });
                        }
                    }
                    if let Some(peer) = &mut lobby.peer {
                        peer.looks = told.looks;
                        // They can add one while in the room.
                        peer.player.mods = told.have.or(peer.player.mods.take());
                    }
                    return;
                }
                if let Some(saves) = pc_saves::from_message(&data) {
                    if lobby.seat != 0 {
                        // Without them the games would start apart; the run refuses to start.
                        lobby.host_saves = saves.inspect_err(|why| self.log.push(why.clone())).ok();
                    }
                    return;
                }
                if let Some(card) = gc_saves::Card::from_message(&data) {
                    if lobby.seat != 0 {
                        lobby.host_card = card.inspect_err(|why| self.log.push(why.clone())).ok();
                    }
                    return;
                }
                match self.run.as_ref().and_then(|r| r.game.as_ref()) {
                    Some(game) => game.signal(&data),
                    // The PC game offers its addresses again every few seconds, and once is enough here.
                    None if self.pending_signals.contains(&data) => {}
                    // A link's setup is a few dozen signals. More than that before a game is up isn't one.
                    None if self.pending_signals.len() < MAX_PENDING_SIGNALS => self.pending_signals.push(data),
                    None => {}
                }
            }
            ServerMsg::Chat { text } => {
                let name = lobby
                    .peer
                    .as_ref()
                    .map(|p| p.player.name.clone())
                    .unwrap_or_default();
                self.log.push_chat(&name, &text);
            }
            ServerMsg::Error { message } => {
                lobby.starting = false;
                self.error = Some(message);
            }
        }
    }

    /// A reset's game has closed: ready up again, and the host starts once both are.
    pub(crate) fn ready_to_restart(&mut self) {
        let Some(lobby) = &mut self.lobby else { return };
        if !lobby.has_run_partner() {
            lobby.stop_restart();
            return self.share_over();
        }
        if lobby.offline {
            return; // Once back in the room.
        }
        lobby.ready = true;
        lobby.restart_until = Some(std::time::Instant::now() + RESTART_WAIT);
        lobby.room.send(ClientMsg::Ready {
            ready: true,
            swapped: false,
        });
        self.restart_if_ready();
    }

    pub(crate) fn restart_if_ready(&mut self) {
        let Some(lobby) = &mut self.lobby else { return };
        let both = lobby.ready && lobby.peer.as_ref().is_some_and(|p| p.ready);
        if lobby.restart && lobby.has_run_partner() && lobby.seat == 0 && both && self.run.is_none() {
            (lobby.restart, lobby.restart_until) = (false, None);
            self.start_room_run();
        }
    }

    /// The run doesn't start again by itself. The room goes on as before a run.
    pub(crate) fn cancel_restart(&mut self, why: String) {
        let Some(lobby) = &mut self.lobby else { return };
        lobby.stop_restart();
        if std::mem::take(&mut lobby.ready) {
            lobby.room.send(ClientMsg::Ready { ready: false, swapped: false });
        }
        // A reset that the partner sent before they heard this is of the same run.
        lobby.run_over = None;
        if lobby.peer_away {
            // The server only tells them how our run ended last.
            lobby.room.send(ClientMsg::Ended { reason: "stopped".into() });
        }
        self.log.push(why);
        if self.run.is_none() {
            self.share_over();
        }
    }

    /// Gives up a restart that the partner doesn't get ready for, and a partner who isn't in the room any more.
    pub(crate) fn time_partner(&mut self, ctx: &egui::Context) {
        if let Some(by) = self.lobby.as_ref().filter(|l| !l.offline).and_then(|l| l.peer_by) {
            let left = by.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                self.on_server(ServerMsg::PeerLeft);
            } else {
                ctx.request_repaint_after(left);
            }
        }
        let Some(lobby) = &self.lobby else { return };
        let Some(until) = lobby.restart_until else { return };
        let left = until.saturating_duration_since(std::time::Instant::now());
        if !left.is_zero() {
            return ctx.request_repaint_after(left);
        }
        let name = lobby.peer.as_ref().map_or("Your partner", |p| p.player.name.as_str());
        let why = format!("{name} didn't get ready in time, so the run didn't restart.");
        self.notice = Some(why.clone());
        self.cancel_restart(why);
    }

    /// The connection to the room server is gone. A run carries on without it, and neither one that ends
    /// meanwhile nor a restart ends the tries to get back.
    pub(crate) fn room_lost(&mut self, reason: Option<String>) {
        let in_run = self.run.is_some();
        if let Some(lobby) = self.lobby.as_mut().filter(|l| in_run || l.offline || l.restart) {
            let first = !lobby.offline;
            lobby.offline = true;
            if first && !in_run {
                // It takes a while to notice, so the server may not have heard of the reset.
                lobby.held_end = Some("reset".into());
                (lobby.ready, lobby.restart_until) = (false, None);
            }
            // A refusal (the seat is no longer held) ends the tries.
            let refused = reason
                .as_deref()
                .is_some_and(|r| r.contains("no longer holds"));
            lobby.reconnect = match &lobby.reconnect {
                _ if refused => None,
                None => Some(Reconnect::first()),
                Some(r) => r.next(),
            };
            if first {
                self.log.push(if !in_run {
                    "Lost the room server; reconnecting.".into()
                } else if lobby.reconnect.is_some() {
                    "Lost the room server; reconnecting. The run carries on over its own link."
                        .into()
                } else {
                    "Lost the room server. The run carries on; you'll leave the room when it ends."
                        .into()
                });
            } else if lobby.reconnect.is_none() && in_run {
                self.log.push(
                    "Couldn't get back into the room. The run carries on; you'll leave the room when it ends."
                        .into(),
                );
            }
            if !in_run {
                self.leave_gone_room();
            }
            return;
        }
        if let Some(reason) = reason {
            self.error = Some(reason);
        }
        self.leave();
    }

    /// What the game of a run in a room says.
    pub(crate) fn link_status(&mut self, status: String, detail: String) {
        let detail = match &self.run {
            Some(run) if status == "ended" => run.ended_detail(detail),
            _ => detail,
        };
        if status == "ended" {
            // If the partner's game crashed in the moment before our reset, they still have to hear of it.
            let reset = detail == "reset"
                && self.run.as_ref().is_some_and(|r| r.mode == RoomMode::Pc && (!r.peer_ended || r.peer_failed));
            let peer_ended = self.run.as_ref().is_some_and(|r| r.peer_ended);
            if reset || !peer_ended {
                if let Some(lobby) = &mut self.lobby {
                    lobby.run_ended(reason_for_partner(&detail));
                }
            }
            if reset {
                if let Some(lobby) = &mut self.lobby {
                    lobby.restart = true;
                    lobby.same_session = true;
                }
            }
            self.log.push(if reset {
                "You reset the run.".to_string()
            } else if detail == "stopped" {
                "You stopped the run.".to_string()
            } else {
                format!("Run over: {}.", ending::for_chat(&detail))
            });
        }
        if let Some(run) = &mut self.run {
            let repairs = run.repairs.len();
            if run.on_status(status, detail) {
                self.log
                    .push(desync_notice(run.desync.as_deref().unwrap_or("")));
            } else if run.repairs.len() > repairs {
                self.log.push(repair_notice(&run.repairs));
            }
        }
    }

    /// The game of a run in a room has closed.
    pub(crate) fn link_exited(&mut self, code: Option<i32>) {
        if self
            .run
            .as_ref()
            .is_some_and(|run| run.mode == RoomMode::GameCube)
        {
            self.after_run();
            if self.lobby.as_ref().is_some_and(|l| l.card_kept.is_some()) {
                self.keep_card();
            }
        }
        let pc_run = self.run.as_ref().is_some_and(|run| run.mode == RoomMode::Pc);
        if pc_run && self.lobby.as_ref().is_some_and(|l| l.seat == 0) {
            self.keep_host_saves();
        }
        if let Some(run) = self.run.take() {
            if let Some(lobby) = &mut self.lobby {
                lobby.run_over = Some(std::time::Instant::now());
            }
            let log = run.game.as_ref().map(|game| game.log().to_path_buf());
            if pc_run {
                self.check_dxvk_again(code);
            }
            let ending = Ending::of_room(&run, code, log.unwrap_or_else(|| {
                self.dirs.data.join(if pc_run { "pc-run.log" } else { "podrace-run.log" })
            }));
            // After a reset it goes on by itself.
            let restarting = pc_run && self.lobby.as_ref().is_some_and(|l| l.restart);
            if !restarting {
                self.share_over();
            }
            if ending.bad() || !restarting {
                self.ended = Some(ending);
            }
            if let Some(path) = run.replay {
                match run.mode {
                    RoomMode::GameCube => self.finish_replay(path),
                    RoomMode::Pc => self.finish_pc_replay(path, code == Some(0), Some(pc_saves::run_dir(&self.dirs.data))),
                }
            }
            if run.status != "ended" {
                let what = match run.mode {
                    RoomMode::GameCube => "the emulator",
                    RoomMode::Pc => "the game",
                };
                let reason = match code {
                    _ if run.stopping => "stopped".to_string(),
                    Some(0) => "the game was closed".to_string(),
                    Some(code) => format!("{what} stopped (code {code})"),
                    None => format!("{what} crashed"),
                };
                if !run.peer_ended {
                    if let Some(lobby) = &mut self.lobby {
                        lobby.run_ended(&reason);
                    }
                }
                self.log.push(format!("Run over: {reason}."));
            }
        }
        if !self.leave_gone_room() {
            self.after_room_run(if pc_run { RoomMode::Pc } else { RoomMode::GameCube });
        }
    }

    /// The game has closed and the room is there: what had to wait for that. If the room server is gone,
    /// it waits for that too.
    fn after_room_run(&mut self, game: RoomMode) {
        // Player names can change on the Settings page during a GameCube run. The server
        // takes it only now, after Ended.
        if game == RoomMode::GameCube {
            self.sync_host_room_settings();
        }
        // Someone who joined while the game was closing hasn't heard it.
        self.tell_mods();
        if game == RoomMode::Pc && self.lobby.as_ref().is_some_and(|l| l.restart) {
            self.ready_to_restart();
        }
    }
}
