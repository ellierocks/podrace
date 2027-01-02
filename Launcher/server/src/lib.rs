//! The Podrace room server: pairs two launchers by room code and passes their messages along.
//! It holds no state beyond open connections and never sees game inputs.

mod guesses;
mod live;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use podrace_proto::{
    normalize_code, valid_mod_key, ClientMsg, PlayerInfo, RoomMod, RoomSettings, ServerMsg,
    CODE_ALPHABET, CODE_LEN, MAX_CODES_INI, MAX_CODE_NAMES, MAX_CODE_NAME_CHARS, MAX_MESSAGE,
    MAX_MODS, MAX_MOD_CHARS, PROTOCOL, SEAT_HOLD_SECS,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

/// For the WebSocket handshake, and then for the hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// A connection that takes nothing for this long is gone.
const SEND_TIMEOUT: Duration = Duration::from_secs(20);
const PING_EVERY: Duration = Duration::from_secs(20);
const MAX_CONNECTIONS: usize = 2_000;
const MAX_CHAT: usize = 300;
/// Signals kept for a player whose connection dropped, to pass on when they're back.
const MAX_HELD_SIGNALS: usize = 64;

/// Messages waiting for one player: the held signals and a few more, many times over. One that falls this far
/// behind is dropped, so nobody takes more memory than that. The launcher comes back if it's mid-run.
const QUEUE: usize = 256;
/// Messages one connection may send to a room in a minute, as in the Worker (Launcher/cloudflare/src/limits.ts).
const ROOM_RATE: u32 = 300;
const RATE_WINDOW: Duration = Duration::from_secs(60);
const TOO_MUCH: &str = "Your Podrace sent too much at once. Wait a minute, then join again.";

/// What a player is still to be sent.
#[derive(Clone)]
struct Outbox {
    tx: mpsc::Sender<ServerMsg>,
    /// Ends the connection once `tx` is full.
    full: Arc<Notify>,
}

fn outbox() -> (Outbox, mpsc::Receiver<ServerMsg>) {
    let (tx, rx) = mpsc::channel(QUEUE);
    (Outbox { tx, full: Arc::default() }, rx)
}

impl Outbox {
    fn send(&self, msg: ServerMsg) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.tx.try_send(msg) {
            self.full.notify_one();
        }
    }
}

struct Member {
    id: String,
    player: PlayerInfo,
    tx: Outbox,
    /// Takes the seat back after a dropped connection (`Hello::resume`).
    token: String,
    /// The connection holding the seat, so an old one that closes late leaves the new one be.
    conn: u64,
}

/// A seat whose connection dropped mid-run, held for SEAT_HOLD_SECS.
struct Away {
    id: String,
    player: PlayerInfo,
    token: String,
    signals: Vec<serde_json::Value>,
}

#[derive(Default)]
struct Room {
    seats: [Option<Member>; 2],
    away: [Option<Away>; 2],
    ready: [bool; 2],
    swapped: bool,
    settings: Option<RoomSettings>,
    running: bool,
    /// Why each seat's last game ended, until the next start: for the other player, if they were away then.
    ended: [Option<String>; 2],
}

fn sanitize_room_settings(settings: RoomSettings) -> RoomSettings {
    let codes_ini = settings.codes_ini.and_then(|ini| {
        if ini.trim().is_empty() {
            None
        } else {
            Some(ini.chars().take(MAX_CODES_INI).collect())
        }
    });
    let code_names = if codes_ini.is_some() {
        settings
            .code_names
            .into_iter()
            .take(MAX_CODE_NAMES)
            .map(|n| n.trim().chars().take(MAX_CODE_NAME_CHARS).collect::<String>())
            .filter(|n| !n.is_empty())
            .collect()
    } else {
        Vec::new()
    };
    RoomSettings {
        pause_rollback_on_dropout: settings.pause_rollback_on_dropout,
        dual_core: settings.dual_core,
        fast_loads: settings.fast_loads,
        codes_ini,
        code_names,
        mods: settings
            .mods
            .into_iter()
            .take(MAX_MODS)
            .map(|m| {
                let cut = |text: String| text.chars().take(MAX_MOD_CHARS).collect();
                RoomMod {
                    id: cut(m.id),
                    name: cut(m.name),
                    version: cut(m.version),
                    hash: cut(m.hash),
                    options: podrace_proto::cut_options(m.options),
                }
            })
            .collect(),
    }
}

#[derive(Default)]
struct State {
    rooms: HashMap<String, Room>,
    connections: usize,
    /// Numbers each connection, so a closing socket only frees a seat it still holds.
    next_conn: u64,
    /// Runs being watched, by code.
    live: HashMap<String, live::Run>,
    /// Wrong room codes by address.
    guesses: guesses::Guesses,
    /// Wrong live-watch codes by address.
    live_guesses: guesses::Guesses,
}

type Shared = Arc<Mutex<State>>;

fn random_string(alphabet: &[u8], len: usize) -> String {
    (0..len)
        .map(|_| alphabet[fastrand::usize(..alphabet.len())] as char)
        .collect()
}

/// Serves rooms on `listener` until the task is dropped.
pub async fn serve(listener: TcpListener) {
    let state: Shared = Arc::default();
    loop {
        let Ok((stream, addr)) = listener.accept().await else {
            continue;
        };
        {
            let mut s = state.lock().unwrap();
            if s.connections >= MAX_CONNECTIONS {
                continue;
            }
            s.connections += 1;
        }
        let state = state.clone();
        tokio::spawn(async move {
            connection(stream, addr, &state).await;
            state.lock().unwrap().connections -= 1;
        });
    }
}

/// Binds `addr` and serves rooms there.
pub async fn run(addr: SocketAddr) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr).await?;
    serve(listener).await;
    Ok(())
}

async fn connection(stream: TcpStream, addr: SocketAddr, state: &Shared) {
    let _ = stream.set_nodelay(true);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    // `/live?code=CODE` is for watching a run (live.rs). Rooms are at any other path.
    let mut code = None;
    let read_path = |request: &Request, response: Response| {
        code = live::code(request.uri());
        Ok(response)
    };
    let handshake = tokio_tungstenite::accept_hdr_async_with_config(stream, read_path, Some(config));
    let Ok(Ok(ws)) = tokio::time::timeout(HELLO_TIMEOUT, handshake).await else {
        return;
    };
    if let Some(code) = code {
        return live::connection(ws, addr, state, code).await;
    }
    let (mut sink, mut stream) = ws.split();

    // The first message must be a hello.
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, stream.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str::<ClientMsg>(&text).ok(),
        _ => None,
    };
    let Some(ClientMsg::Hello {
        protocol,
        room,
        player,
        resume,
    }) = hello
    else {
        return;
    };
    if protocol != PROTOCOL {
        refuse(
            &mut sink,
            format!(
            "This room server speaks protocol {PROTOCOL}, your launcher {protocol}: update Podrace."
        ),
        )
        .await;
        return;
    }
    let player = PlayerInfo {
        name: player.name.chars().take(24).collect(),
        mods: player
            .mods
            .map(|mods| mods.into_iter().filter(|m| valid_mod_key(m)).take(MAX_MODS).collect()),
        ..player
    };

    let (tx, mut rx) = outbox();
    let full = tx.full.clone();
    let joined = {
        let mut s = state.lock().unwrap();
        s.next_conn += 1;
        let conn = s.next_conn;
        match (room, resume) {
            (Some(room), Some(token)) => rejoin(&mut s, &room, &token, player, tx, conn),
            (room, _) => {
                let from = guesses::key(addr.ip());
                join(&mut s, room, player, tx, conn, from, Instant::now())
            }
        }
        .map(|(code, seat, id)| (code, seat, id, conn))
    };
    let (code, seat, id, conn) = match joined {
        Ok(joined) => joined,
        Err(message) => {
            refuse(&mut sink, message).await;
            return;
        }
    };
    eprintln!("{addr}: {id} in room {code} seat {seat}");

    let (mut since, mut count) = (Instant::now(), 0);
    let mut ping = tokio::time::interval(PING_EVERY);
    loop {
        tokio::select! {
            _ = full.notified() => break,
            out = rx.recv() => {
                let Some(out) = out else { break };
                let text = serde_json::to_string(&out).unwrap();
                if !matches!(tokio::time::timeout(SEND_TIMEOUT, sink.send(Message::text(text))).await, Ok(Ok(()))) {
                    break;
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(msg) = serde_json::from_str::<ClientMsg>(&text) else { break };
                        if since.elapsed() >= RATE_WINDOW {
                            (since, count) = (Instant::now(), 0);
                        }
                        count += 1;
                        if count > ROOM_RATE {
                            let _ = tokio::time::timeout(SEND_TIMEOUT, refuse(&mut sink, TOO_MUCH.into())).await;
                            break;
                        }
                        let mut s = state.lock().unwrap();
                        on_message(&mut s, &code, seat, msg);
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                    _ => break,
                }
            }
            _ = ping.tick() => {
                let sent = tokio::time::timeout(SEND_TIMEOUT, sink.send(Message::Ping(Vec::new().into()))).await;
                if !matches!(sent, Ok(Ok(()))) {
                    break;
                }
            }
        }
    }

    let held = {
        let mut s = state.lock().unwrap();
        leave(&mut s, &code, seat, conn)
    };
    match held {
        Some(token) => {
            eprintln!("{addr}: {id} dropped from room {code}; holding the seat");
            let state = state.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(SEAT_HOLD_SECS)).await;
                let mut s = state.lock().unwrap();
                give_up_held(&mut s, &code, seat, &token);
            });
        }
        None => eprintln!("{addr}: {id} left room {code}"),
    }
}

async fn refuse<S: SinkExt<Message> + Unpin>(sink: &mut S, message: String) {
    let text = serde_json::to_string(&ServerMsg::Error { message }).unwrap();
    let _ = sink.send(Message::text(text)).await;
    let _ = sink.close().await;
}

/// Opens a room, or joins the one named. `from` is what the client's address is counted under
/// (guesses.rs), or None for one that is never limited.
fn join(
    s: &mut State,
    room: Option<String>,
    player: PlayerInfo,
    tx: Outbox,
    conn: u64,
    from: Option<IpAddr>,
    now: Instant,
) -> Result<(String, u8, String), String> {
    let id = random_string(b"0123456789abcdef", 16);
    let token = random_string(b"0123456789abcdef", 32);
    let code = match room {
        None => loop {
            let code = random_string(CODE_ALPHABET, CODE_LEN);
            if !s.rooms.contains_key(&code) {
                s.rooms.insert(code.clone(), Room::default());
                break code;
            }
        },
        Some(text) => {
            // Guessing codes is slowed down: guesses.rs says what counts.
            if from.is_some_and(|from| s.guesses.refused(from, now)) {
                return Err(guesses::TOO_MANY.into());
            }
            let code = normalize_code(&text).ok_or("That isn't a room code.")?;
            if !s.rooms.contains_key(&code) {
                if let Some(from) = from {
                    s.guesses.wrong(from, &code, now);
                }
                return Err(format!(
                    "There is no room {code}. Check the code with the host."
                ));
            }
            code
        }
    };
    let room = s.rooms.get_mut(&code).unwrap();
    let seat = (0..2)
        .find(|&i| room.seats[i].is_none() && room.away[i].is_none())
        .ok_or_else(|| format!("Room {code} is full."))?;
    tx.send(ServerMsg::Joined {
        room: code.clone(),
        seat: seat as u8,
        id: id.clone(),
        player_ports: true,
        room_settings: true,
        fast_loads_supported: true,
        mod_options: true,
        resume: Some(token.clone()),
    });
    if let Some(other) = &room.seats[1 - seat] {
        tx.send(ServerMsg::Peer {
            seat: (1 - seat) as u8,
            id: other.id.clone(),
            player: other.player.clone(),
        });
        if let Some(settings) = &room.settings {
            tx.send(ServerMsg::RoomSettings {
                settings: settings.clone(),
            });
        }
        if room.ready[1 - seat] {
            tx.send(ServerMsg::PeerReady { ready: true });
        }
        other.tx.send(ServerMsg::Peer {
            seat: seat as u8,
            id: id.clone(),
            player: player.clone(),
        });
    }
    room.seats[seat] = Some(Member {
        id: id.clone(),
        player,
        tx,
        token,
        conn,
    });
    room.ready[seat] = false;
    Ok((code, seat as u8, id))
}

/// Takes a seat back with the token `join` gave: one held after a dropped connection, or one whose
/// old connection hasn't closed yet (it's replaced). The other player hears `PeerBack`.
fn rejoin(
    s: &mut State,
    room: &str,
    token: &str,
    player: PlayerInfo,
    tx: Outbox,
    conn: u64,
) -> Result<(String, u8, String), String> {
    let gone = || "The room server no longer holds your seat.".to_string();
    let code = normalize_code(room).ok_or_else(gone)?;
    let room = s.rooms.get_mut(&code).ok_or_else(gone)?;
    let seat = (0..2)
        .find(|&i| {
            room.away[i].as_ref().is_some_and(|a| a.token == token)
                || room.seats[i].as_ref().is_some_and(|m| m.token == token)
        })
        .ok_or_else(gone)?;
    let (id, signals) = match room.away[seat].take() {
        Some(away) => (away.id, away.signals),
        None => (room.seats[seat].as_ref().unwrap().id.clone(), Vec::new()),
    };
    tx.send(ServerMsg::Joined {
        room: code.clone(),
        seat: seat as u8,
        id: id.clone(),
        player_ports: true,
        room_settings: true,
        fast_loads_supported: true,
        mod_options: true,
        resume: Some(token.to_string()),
    });
    let other = 1 - seat;
    if let Some((id, player)) = room.seats[other]
        .as_ref()
        .map(|m| (&m.id, &m.player))
        .or(room.away[other].as_ref().map(|a| (&a.id, &a.player)))
    {
        tx.send(ServerMsg::Peer {
            seat: other as u8,
            id: id.clone(),
            player: player.clone(),
        });
    }
    for data in signals {
        tx.send(ServerMsg::Signal { data });
    }
    // They may have missed any of this: a dead connection can take a while to close.
    room.ready[seat] = false;
    if room.seats[other].is_none() && room.away[other].is_none() {
        tx.send(ServerMsg::PeerLeft);
    }
    if let Some(reason) = room.ended[other].clone() {
        tx.send(ServerMsg::PeerEnded { reason });
    }
    if room.ready[other] {
        tx.send(ServerMsg::PeerReady { ready: true });
    }
    if let Some(other) = &room.seats[other] {
        other.tx.send(ServerMsg::PeerBack);
    }
    // Replacing a member drops its sender, which ends its old connection.
    room.seats[seat] = Some(Member {
        id: id.clone(),
        player,
        tx,
        token: token.to_string(),
        conn,
    });
    Ok((code, seat as u8, id))
}

fn on_message(s: &mut State, code: &str, seat: u8, msg: ClientMsg) {
    let Some(room) = s.rooms.get_mut(code) else {
        return;
    };
    let me = seat as usize;
    let other = 1 - me;
    let to_other = |room: &Room, msg: ServerMsg| {
        if let Some(member) = &room.seats[other] {
            member.tx.send(msg);
        }
    };
    match msg {
        ClientMsg::Hello { .. } => {}
        ClientMsg::SetPlayerPorts { swapped } => {
            if me == 0
                && !room.running
                && swapped != room.swapped
                && room.seats.iter().all(|seat| {
                    seat.as_ref()
                        .is_some_and(|member| member.player.player_ports)
                })
            {
                room.swapped = swapped;
                room.ready = [false, false];
                for member in room.seats.iter().flatten() {
                    member.tx.send(ServerMsg::PlayerPorts { swapped });
                }
            }
        }
        ClientMsg::SetRoomSettings { settings } => {
            if me != 0 || room.running {
                return;
            }
            let settings = sanitize_room_settings(settings);
            let changed = room.settings.as_ref() != Some(&settings);
            room.settings = Some(settings.clone());
            if changed {
                room.ready = [false, false];
                for member in room.seats.iter().flatten() {
                    member.tx.send(ServerMsg::RoomSettings {
                        settings: settings.clone(),
                    });
                }
            }
        }
        ClientMsg::Ready { ready, swapped } => {
            if room.running || swapped != room.swapped {
                return;
            }
            room.ready[me] = ready;
            to_other(room, ServerMsg::PeerReady { ready });
        }
        ClientMsg::Start { delay, swapped } => {
            let everyone = room.seats.iter().all(Option::is_some);
            if me != 0
                || !everyone
                || room.running
                || swapped != room.swapped
                || !room.ready.iter().all(|r| *r)
            {
                if let Some(member) = &room.seats[me] {
                    member.tx.send(ServerMsg::Error {
                        message: "Both players must be in the room and ready.".into(),
                    });
                }
                return;
            }
            let (Some(host), Some(guest)) = (&room.seats[0], &room.seats[1]) else {
                return;
            };
            if !host.player.same_game(&guest.player) {
                let message = if host.player.is_pc() != guest.player.is_pc() {
                    "Both players must run the same game (GameCube vs PC).".into()
                } else {
                    "Both players must run the same game.".into()
                };
                host.tx.send(ServerMsg::Error { message });
                return;
            }
            let start = ServerMsg::Start {
                // 0 is adaptive.
                delay: delay.min(6),
                run: random_string(b"0123456789abcdef", 16),
                swapped,
                fast_loads: room.settings.as_ref().is_some_and(|settings| settings.fast_loads),
            };
            room.ready = [false, false];
            room.running = true;
            room.ended = [None, None];
            for member in room.seats.iter().flatten() {
                member.tx.send(start.clone());
            }
        }
        ClientMsg::Ended { reason } => {
            let reason: String = reason.chars().take(200).collect();
            room.running = false;
            room.ended[me] = Some(reason.clone());
            to_other(room, ServerMsg::PeerEnded { reason });
        }
        ClientMsg::Signal { data } => {
            // A dropped player gets the signals they missed when they're back.
            if let Some(away) = &mut room.away[other] {
                if away.signals.len() < MAX_HELD_SIGNALS {
                    away.signals.push(data);
                }
            } else {
                to_other(room, ServerMsg::Signal { data });
            }
        }
        ClientMsg::Chat { text } => {
            let text: String = text.chars().take(MAX_CHAT).collect();
            if !text.trim().is_empty() {
                to_other(room, ServerMsg::Chat { text });
            }
        }
    }
}

/// A connection closed. Mid-run its seat is held (returns the token to give up on later): the
/// game's own link carries the run, and the launcher comes back with `Hello::resume`.
fn leave(s: &mut State, code: &str, seat: u8, conn: u64) -> Option<String> {
    let room = s.rooms.get_mut(code)?;
    let me = seat as usize;
    if room.seats[me].as_ref().is_none_or(|m| m.conn != conn) {
        // Replaced by a resumed connection.
        return None;
    }
    let member = room.seats[me].take().unwrap();
    if room.running {
        if let Some(other) = &room.seats[1 - me] {
            other.tx.send(ServerMsg::PeerAway);
        }
        room.away[me] = Some(Away {
            id: member.id,
            player: member.player,
            token: member.token.clone(),
            signals: Vec::new(),
        });
        return Some(member.token);
    }
    free_seat(s, code, seat);
    None
}

/// The held seat's player didn't come back in time.
fn give_up_held(s: &mut State, code: &str, seat: u8, token: &str) {
    let Some(room) = s.rooms.get_mut(code) else {
        return;
    };
    if room.away[seat as usize]
        .as_ref()
        .is_none_or(|a| a.token != token)
    {
        return;
    }
    room.away[seat as usize] = None;
    free_seat(s, code, seat);
}

/// The seat is empty: the other player hears `PeerLeft`, and an empty room goes.
fn free_seat(s: &mut State, code: &str, seat: u8) {
    let Some(room) = s.rooms.get_mut(code) else {
        return;
    };
    room.ready = [false, false];
    room.swapped = false;
    room.running = false;
    room.ended = [None, None];
    if seat == 0 {
        room.settings = None;
    }
    let other = 1 - seat as usize;
    if let Some(member) = &room.seats[other] {
        member.tx.send(ServerMsg::PeerLeft);
    } else if room.away[other].is_none() {
        s.rooms.remove(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(name: &str, game: Option<&str>) -> PlayerInfo {
        PlayerInfo {
            name: name.into(),
            version: "0.7.0".into(),
            game: game.map(str::to_string),
            revision: None,
            link: podrace_proto::GC_LINK_COMPAT,
            player_ports: false,
            mods: None,
        }
    }

    fn setup_ready_room(
        host_game: Option<&str>,
        guest_game: Option<&str>,
    ) -> (
        State,
        String,
        mpsc::Receiver<ServerMsg>,
        mpsc::Receiver<ServerMsg>,
    ) {
        let mut s = State::default();
        let (htx, mut hrx) = outbox();
        let (gtx, mut grx) = outbox();
        let now = Instant::now();
        let (code, _, _) = join(&mut s, None, player("Host", host_game), htx, 1, None, now).unwrap();
        let _ = join(
            &mut s,
            Some(code.clone()),
            player("Guest", guest_game),
            gtx,
            2,
            None,
            now,
        )
        .unwrap();
        on_message(
            &mut s,
            &code,
            0,
            ClientMsg::Ready {
                ready: true,
                swapped: false,
            },
        );
        on_message(
            &mut s,
            &code,
            1,
            ClientMsg::Ready {
                ready: true,
                swapped: false,
            },
        );
        while hrx.try_recv().is_ok() {}
        while grx.try_recv().is_ok() {}
        (s, code, hrx, grx)
    }

    #[test]
    fn refuses_start_when_games_differ() {
        for (host, guest, expected) in [
            (
                Some("GL5E4F"),
                Some(podrace_proto::PC_JP_1_0),
                "GameCube vs PC",
            ),
            (
                Some(podrace_proto::PC_JP_1_0),
                Some("GL5E4F"),
                "GameCube vs PC",
            ),
            (Some(podrace_proto::PC_JP_1_0), None, "GameCube vs PC"),
            (None, Some(podrace_proto::PC_JP_1_0), "GameCube vs PC"),
            (Some("GL5E4F"), Some("GL5P4F"), "same game"),
        ] {
            let (mut s, code, mut hrx, mut grx) = setup_ready_room(host, guest);
            on_message(
                &mut s,
                &code,
                0,
                ClientMsg::Start {
                    delay: 2,
                    swapped: false,
                },
            );
            match hrx.try_recv().unwrap() {
                ServerMsg::Error { message } => {
                    assert!(message.contains(expected), "got: {message}");
                }
                other => panic!("expected Error, got {other:?}"),
            }
            assert!(grx.try_recv().is_err(), "guest must not receive Start");
            assert!(!s.rooms[&code].running);
        }
    }

    #[test]
    fn allows_start_for_matching_pc_and_gamecube_without_a_disc() {
        for (host, guest) in [
            (
                Some(podrace_proto::PC_JP_1_0),
                Some(podrace_proto::PC_JP_1_0),
            ),
            (Some("GL5E4F"), Some("GL5E4F")),
            (Some("GL5E4F"), None),
            (None, Some("GL5E4F")),
        ] {
            let (mut s, code, mut hrx, mut grx) = setup_ready_room(host, guest);
            on_message(
                &mut s,
                &code,
                0,
                ClientMsg::Start {
                    delay: 3,
                    swapped: false,
                },
            );
            assert!(matches!(
                hrx.try_recv().unwrap(),
                ServerMsg::Start { delay: 3, .. }
            ));
            assert!(matches!(
                grx.try_recv().unwrap(),
                ServerMsg::Start { delay: 3, .. }
            ));
            assert!(s.rooms[&code].running);
        }
    }

    fn from(address: &str) -> Option<IpAddr> {
        guesses::key(address.parse().unwrap())
    }

    /// A join without anyone to hear the answer: the room and seat, or why not.
    fn try_join(s: &mut State, room: Option<&str>, from: Option<IpAddr>, now: Instant) -> Result<(String, u8), String> {
        let (tx, _) = outbox();
        s.next_conn += 1;
        let conn = s.next_conn;
        join(s, room.map(str::to_string), player("Ada", None), tx, conn, from, now).map(|(code, seat, _)| (code, seat))
    }

    /// Codes that are no room's: no room is opened while they are in use.
    fn wrong_codes(s: &State, n: usize) -> Vec<String> {
        let letters = || CODE_ALPHABET.iter().map(|&b| b as char);
        let all = letters().flat_map(|a| letters().map(move |b| format!("ZZ{a}{b}")));
        all.filter(|code| !s.rooms.contains_key(code)).take(n).collect()
    }

    fn no_room(code: &str) -> Result<(String, u8), String> {
        Err(format!("There is no room {code}. Check the code with the host."))
    }

    fn too_many() -> Result<(String, u8), String> {
        Err(guesses::TOO_MANY.to_string())
    }

    /// As "too many wrong room codes are refused for a while" in the Worker's test/protocol.mjs.
    #[test]
    fn too_many_wrong_room_codes_are_refused_for_a_while() {
        let mut s = State::default();
        let (home, other) = (from("203.0.113.5"), from("203.0.113.6"));
        let start = Instant::now();
        let secs = |n: u64| start + Duration::from_secs(n);

        // Two players behind one address: one opens a room, the other mistypes and then gets in.
        let (room, _) = try_join(&mut s, None, home, secs(0)).unwrap();
        let wrong = wrong_codes(&s, guesses::MAX_WRONG_CODES + 1);
        for code in &wrong[..3] {
            assert_eq!(try_join(&mut s, Some(code), home, secs(1)), no_room(code));
        }
        assert_eq!(try_join(&mut s, Some(&room), home, secs(2)), Ok((room.clone(), 1)));
        let guest = s.next_conn;
        leave(&mut s, &room, 1, guest);

        // The tenth different wrong code is still answered. After it every join by code is refused,
        // whatever it names.
        for code in &wrong[3..guesses::MAX_WRONG_CODES] {
            assert_eq!(try_join(&mut s, Some(code), home, secs(3)), no_room(code));
        }
        for code in [room.as_str(), wrong[10].as_str(), wrong[0].as_str(), "AB1D"] {
            assert_eq!(try_join(&mut s, Some(code), home, secs(4)), too_many());
        }
        assert_eq!(try_join(&mut s, Some(&room), home, secs(62)), too_many());
        // Opening a room still works, and so does everyone else.
        let (second, _) = try_join(&mut s, None, home, secs(5)).unwrap();
        assert_ne!(second, room);
        assert_eq!(try_join(&mut s, Some(&room), other, secs(5)), Ok((room.clone(), 1)));
        let guest = s.next_conn;
        leave(&mut s, &room, 1, guest);

        // A minute after the tenth, it is over.
        assert_eq!(try_join(&mut s, Some(&room), home, secs(63)), Ok((room.clone(), 1)));
        assert_eq!(try_join(&mut s, Some(&wrong[0]), home, secs(64)), no_room(&wrong[0]));
    }

    /// As "only different wrong codes count" in the Worker's test/protocol.mjs.
    #[test]
    fn only_different_wrong_codes_count() {
        let mut s = State::default();
        let (home, other) = (from("2001:db8:1:2::5"), from("2001:db8:1:3::5"));
        let now = Instant::now();
        let (full, _) = try_join(&mut s, None, other, now).unwrap();
        try_join(&mut s, Some(&full), other, now).unwrap();
        let (open, _) = try_join(&mut s, None, other, now).unwrap();
        let wrong = wrong_codes(&s, guesses::MAX_WRONG_CODES);

        for code in &wrong[..guesses::MAX_WRONG_CODES - 1] {
            assert_eq!(try_join(&mut s, Some(code), home, now), no_room(code));
        }
        // None of these is another wrong code: the same one again, a full room, text that can't be
        // a code, and getting in. Getting in doesn't clear the count either.
        for _ in 0..guesses::MAX_WRONG_CODES {
            assert_eq!(try_join(&mut s, Some(&wrong[0]), home, now), no_room(&wrong[0]));
            assert_eq!(try_join(&mut s, Some(&full), home, now), Err(format!("Room {full} is full.")));
            assert_eq!(try_join(&mut s, Some("AB1D"), home, now), Err("That isn't a room code.".into()));
        }
        assert_eq!(try_join(&mut s, Some(&open), home, now), Ok((open.clone(), 1)));
        let guest = s.next_conn;
        leave(&mut s, &open, 1, guest);
        let last = &wrong[guesses::MAX_WRONG_CODES - 1];
        assert_eq!(try_join(&mut s, Some(last), home, now), no_room(last));
        assert_eq!(try_join(&mut s, Some(&open), home, now), too_many());
        // The rest of its /64 is the same address, and the next /64 isn't.
        assert_eq!(try_join(&mut s, Some(&open), from("2001:db8:1:2:9::1"), now), too_many());
        assert_eq!(try_join(&mut s, Some(&open), from("2001:db8:1:3:9::1"), now), Ok((open.clone(), 1)));
    }

    /// As "wrong room codes from this machine are never limited" in the Worker's test/protocol.mjs.
    #[test]
    fn this_machine_is_never_limited() {
        let mut s = State::default();
        let now = Instant::now();
        assert_eq!(from("127.0.0.1"), None);
        for code in wrong_codes(&s, guesses::MAX_WRONG_CODES * 3) {
            assert_eq!(try_join(&mut s, Some(&code), None, now), no_room(&code));
        }
    }

    /// Nobody takes what is sent to the guest, so it doesn't pile up: their connection ends.
    #[tokio::test]
    async fn a_player_who_falls_behind_is_dropped() {
        let (mut s, code, _hrx, mut grx) = setup_ready_room(None, None);
        let full = s.rooms[&code].seats[1].as_ref().unwrap().tx.full.clone();
        let chat = || ClientMsg::Chat { text: "hi".into() };
        for _ in 0..QUEUE {
            on_message(&mut s, &code, 0, chat());
        }
        let ends = |full: Arc<Notify>| async move { tokio::time::timeout(Duration::from_millis(20), full.notified()).await.is_ok() };
        assert!(!ends(full.clone()).await);
        on_message(&mut s, &code, 0, chat());
        assert!(ends(full).await);
        assert_eq!(std::iter::from_fn(|| grx.try_recv().ok()).count(), QUEUE);
    }

    /// A connection that never says what it wants doesn't stay.
    #[tokio::test(start_paused = true)]
    async fn a_handshake_that_never_ends_is_given_up() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _silent = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (stream, from) = listener.accept().await.unwrap();
        let start = tokio::time::Instant::now();
        let ended = tokio::time::timeout(Duration::from_secs(60), connection(stream, from, &Shared::default())).await;
        assert!(ended.is_ok() && start.elapsed() >= HELLO_TIMEOUT);
    }

    type Client = tokio_tungstenite::WebSocketStream<TcpStream>;

    /// Connects as if from `from` and says `hello`.
    async fn client(listener: &TcpListener, state: &Shared, from: &str, hello: serde_json::Value) -> Client {
        let address = listener.local_addr().unwrap();
        let tcp = TcpStream::connect(address).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let (state, from) = (state.clone(), SocketAddr::new(from.parse().unwrap(), 4000));
        tokio::spawn(async move { connection(stream, from, &state).await });
        let (mut ws, _) = tokio_tungstenite::client_async(format!("ws://{address}"), tcp).await.unwrap();
        let mut hello = hello;
        hello["t"] = "hello".into();
        hello["protocol"] = PROTOCOL.into();
        hello["player"] = serde_json::json!({ "name": "Ada", "version": "test" });
        ws.send(Message::text(hello.to_string())).await.unwrap();
        ws
    }

    async fn next(ws: &mut Client) -> serde_json::Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
                Ok(Some(Ok(Message::Text(text)))) => return serde_json::from_str(&text).unwrap(),
                Ok(Some(Ok(Message::Ping(_)))) => {}
                other => panic!("no message: {other:?}"),
            }
        }
    }

    /// The first answer to a hello from `from`: the room joined, or the error.
    async fn answer(listener: &TcpListener, state: &Shared, from: &str, hello: serde_json::Value) -> String {
        let reply = next(&mut client(listener, state, from, hello).await).await;
        reply["message"].as_str().or(reply["room"].as_str()).unwrap().to_string()
    }

    /// The limit goes by the connection's address, and taking a seat back is never limited.
    #[tokio::test]
    async fn connections_are_limited_by_their_address() {
        use serde_json::json;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let state = Shared::default();
        let mut host = client(&listener, &state, "203.0.113.5", json!({ "room": null })).await;
        let joined = next(&mut host).await;
        let (room, token) = (joined["room"].as_str().unwrap(), joined["resume"].as_str().unwrap());
        let wrong = wrong_codes(&state.lock().unwrap(), guesses::MAX_WRONG_CODES);

        // Ten addresses of one IPv6 /64 are one address, and this machine's own is none.
        for (i, code) in wrong.iter().enumerate() {
            for from in [format!("2001:db8:1:2::{i:x}"), "203.0.113.5".into(), "127.0.0.1".into(), "::1".into()] {
                let reply = answer(&listener, &state, &from, json!({ "room": code })).await;
                assert_eq!(reply, format!("There is no room {code}. Check the code with the host."));
            }
        }
        for from in ["2001:db8:1:2:ffff::1", "203.0.113.5", "::ffff:203.0.113.5"] {
            assert_eq!(answer(&listener, &state, from, json!({ "room": room })).await, guesses::TOO_MANY);
        }
        // A seat is taken back with its token all the same, a wrong token gets its usual answer,
        // and a room can be opened.
        let gone = answer(&listener, &state, "203.0.113.5", json!({ "room": room, "resume": "0".repeat(32) })).await;
        assert_eq!(gone, "The room server no longer holds your seat.");
        let mut back = client(&listener, &state, "203.0.113.5", json!({ "room": room, "resume": token })).await;
        assert_eq!(next(&mut back).await["seat"], 0);
        assert_eq!(next(&mut back).await["t"], "peer_left");
        assert_eq!(answer(&listener, &state, "203.0.113.5", json!({ "room": null })).await.len(), CODE_LEN);
        // Everyone else gets in.
        for from in ["2001:db8:1:3::1", "127.0.0.1"] {
            let mut guest = client(&listener, &state, from, json!({ "room": room })).await;
            assert_eq!(next(&mut guest).await["seat"], 1, "{from}");
            guest.close(None).await.unwrap();
            assert_eq!(next(&mut back).await["t"], "peer");
            assert_eq!(next(&mut back).await["t"], "peer_left");
        }
    }
}
