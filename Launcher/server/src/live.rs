//! Live watching: passes a run from the launcher playing it to those watching it, as the Worker does
//! (Launcher/cloudflare/src/live.ts). What is said is in podrace_proto::live.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use podrace_proto::live::{
    normalize_code, About, FromServer, Piece, ToServer, Watcher, KEEP_SECS, MAX_TEXT, MAX_WATCHERS, PROTOCOL,
};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{channel, error::TrySendError, Receiver, Sender};
use tokio_tungstenite::tungstenite::http::Uri;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use super::{random_string, Shared, HELLO_TIMEOUT, PING_EVERY};

/// Messages waiting for one connection. One that falls this far behind is dropped, comes back and asks for the
/// rest, so a slow watcher holds up nobody and takes no memory.
const QUEUE: usize = 256;
/// As the Worker: messages one connection may send in 10 seconds.
const PLAYER_RATE: u32 = 200;
const WATCHER_RATE: u32 = 20;

struct Seat {
    /// None while the connection is down.
    tx: Option<Sender<Message>>,
    conn: u64,
    token: String,
    name: String,
    ready: bool,
}

pub struct Run {
    /// Watcher 0 is the player.
    seats: BTreeMap<u32, Seat>,
    about: About,
    started: bool,
    ended: bool,
}

/// The code in `/live?code=CODE`. Something that isn't one is no run's.
pub fn code(uri: &Uri) -> Option<String> {
    let query = (uri.path() == "/live").then(|| uri.query().unwrap_or_default())?;
    let code = query.split('&').find_map(|pair| pair.strip_prefix("code=")).unwrap_or_default();
    Some(normalize_code(code).unwrap_or_default())
}

fn text(msg: &FromServer) -> Message {
    Message::text(serde_json::to_string(msg).unwrap())
}

fn error(message: &str) -> Message {
    text(&FromServer::Error { message: message.into() })
}

impl Run {
    fn send(&mut self, id: u32, message: Message) {
        let Some(seat) = self.seats.get_mut(&id) else { return };
        if let Some(tx) = &seat.tx {
            if let Err(TrySendError::Full(_)) = tx.try_send(message) {
                seat.tx = None; // Ends the connection.
            }
        }
    }

    fn to_watchers(&mut self, message: &Message) {
        let watchers: Vec<_> = self.seats.keys().copied().filter(|&id| id != 0).collect();
        watchers.into_iter().for_each(|id| self.send(id, message.clone()));
    }

    fn tell_player(&mut self) {
        let watcher = |(&id, seat): (&u32, &Seat)| Watcher {
            id,
            name: seat.name.clone(),
            ready: seat.ready,
            here: seat.tx.is_some(),
        };
        let list = self.seats.iter().filter(|(&id, _)| id != 0).map(watcher).collect();
        self.send(0, text(&FromServer::Watchers { list }));
    }

    fn remove(&mut self, id: u32, why: &str) {
        self.send(id, error(why));
        self.seats.remove(&id);
    }
}

/// Who a connection is, or why it can't be.
fn enter(state: &Shared, code: &str, hello: ToServer, tx: Sender<Message>) -> Result<(u32, u64), String> {
    let mut s = state.lock().unwrap();
    s.next_conn += 1;
    let conn = s.next_conn;
    let old = "The room server has another version of live watching. Update Podrace.";
    match hello {
        ToServer::Open { protocol, .. } | ToServer::Watch { protocol, .. } if protocol != PROTOCOL => Err(old.into()),
        ToServer::Open { token, about, .. } => {
            let run = match s.live.get_mut(code) {
                Some(run) if token.is_some_and(|token| token == run.seats[&0].token) => run,
                Some(_) => return Err("That code is taken.".into()),
                None => {
                    let token = random_string(b"0123456789abcdef", 32);
                    let player = Seat { tx: None, conn, token, name: String::new(), ready: true };
                    let run = Run { seats: [(0, player)].into(), about, started: false, ended: false };
                    s.live.entry(code.into()).or_insert(run)
                }
            };
            let player = run.seats.get_mut(&0).unwrap();
            (player.tx, player.conn) = (Some(tx), conn);
            let token = player.token.clone();
            run.send(0, text(&FromServer::Opened { token }));
            run.tell_player();
            run.to_watchers(&text(&FromServer::Player { here: true }));
            Ok((0, conn))
        }
        ToServer::Watch { name, token, .. } => {
            let run = s.live.get_mut(code).ok_or("Nobody is sharing a run with that code.")?;
            let id = if let Some(token) = token {
                let known = run.seats.iter().find(|(&id, seat)| id != 0 && seat.token == token);
                *known.ok_or("You're no longer in this run.")?.0
            } else if run.started {
                return Err("It's too late to join: this run has started. You can watch the next one.".into());
            } else if run.seats.len() > MAX_WATCHERS {
                return Err("Too many people are watching this run.".into());
            } else {
                let id = (1..).find(|id| !run.seats.contains_key(id)).unwrap();
                let name = name.trim().chars().take(24).collect();
                let token = random_string(b"0123456789abcdef", 32);
                run.seats.insert(id, Seat { tx: None, conn, token, name, ready: false });
                id
            };
            let player = run.seats[&0].tx.is_some();
            let seat = run.seats.get_mut(&id).unwrap();
            (seat.tx, seat.conn) = (Some(tx), conn);
            let watching = FromServer::Watching {
                id,
                token: seat.token.clone(),
                about: run.about.clone(),
                ready: seat.ready,
                started: run.started,
                ended: run.ended,
                player,
            };
            run.send(id, text(&watching));
            run.tell_player();
            Ok((id, conn))
        }
        _ => Err(String::new()),
    }
}

/// False if the connection has no business saying that.
fn said(state: &Shared, code: &str, id: u32, conn: u64, message: Message) -> bool {
    let mut s = state.lock().unwrap();
    let Some(run) = s.live.get_mut(code) else { return false };
    if run.seats.get(&id).is_none_or(|seat| seat.conn != conn) {
        return false;
    }
    let msg = match &message {
        Message::Binary(bytes) if id == 0 => {
            let Some(piece) = Piece::decode(bytes) else { return false };
            match piece.to {
                0 => run.to_watchers(&message),
                to => run.send(to, message),
            }
            return true;
        }
        Message::Text(text) if text.len() <= MAX_TEXT => serde_json::from_str::<ToServer>(text),
        Message::Ping(_) | Message::Pong(_) => return true,
        _ => return false,
    };
    let Ok(msg) = msg else { return false };
    match (id, msg) {
        (0, ToServer::Start) if !run.started => {
            run.started = true;
            let late: Vec<_> = run.seats.iter().filter(|(_, seat)| !seat.ready).map(|(&id, _)| id).collect();
            late.into_iter().for_each(|id| run.remove(id, "The run started before you were ready."));
            run.to_watchers(&text(&FromServer::Started));
            run.tell_player();
        }
        (0, ToServer::End) if !run.ended => {
            run.ended = true;
            run.to_watchers(&text(&FromServer::Ended));
        }
        (0, ToServer::Close) => {
            run.to_watchers(&error("The player stopped sharing."));
            s.live.remove(code);
        }
        (0, ToServer::Remove { id }) if id != 0 => {
            run.remove(id, "The player removed you.");
            run.tell_player();
        }
        (0, _) => {}
        (id, ToServer::Ready { ready }) if !run.started => {
            let seat = run.seats.get_mut(&id).unwrap();
            if std::mem::replace(&mut seat.ready, ready) != ready {
                run.tell_player();
            }
        }
        (id, ToServer::From { at }) => run.send(0, text(&FromServer::From { id, at })),
        _ => {}
    }
    true
}

fn left(state: &Shared, code: &str, id: u32, conn: u64) {
    let mut s = state.lock().unwrap();
    let Some(run) = s.live.get_mut(code) else { return };
    let Some(seat) = run.seats.get_mut(&id).filter(|seat| seat.conn == conn) else { return };
    seat.tx = None;
    if id == 0 {
        run.to_watchers(&text(&FromServer::Player { here: false }));
        let (state, code) = (state.clone(), code.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(KEEP_SECS)).await;
            let mut s = state.lock().unwrap();
            if s.live.get(&code).is_some_and(|run| run.seats[&0].conn == conn) {
                let mut run = s.live.remove(&code).unwrap();
                run.to_watchers(&error("The player has gone."));
            }
        });
        return;
    }
    // Once it runs they can come back to where they were. Before that they just join again.
    if !run.started {
        run.seats.remove(&id);
    }
    run.tell_player();
}

pub async fn connection(ws: WebSocketStream<TcpStream>, addr: SocketAddr, state: &Shared, code: String) {
    let (mut sink, mut stream) = ws.split();
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, stream.next()).await {
        Ok(Some(Ok(Message::Text(text)))) if text.len() <= MAX_TEXT => serde_json::from_str::<ToServer>(&text).ok(),
        _ => None,
    };
    let Some(hello) = hello.filter(|_| !code.is_empty()) else { return };
    let (tx, mut rx): (_, Receiver<Message>) = channel(QUEUE);
    let (id, conn) = match enter(state, &code, hello, tx) {
        Ok(entered) => entered,
        Err(why) => {
            if !why.is_empty() {
                let _ = sink.send(error(&why)).await;
            }
            let _ = sink.close().await;
            return;
        }
    };
    eprintln!("{addr}: {} run {code}", if id == 0 { "shares" } else { "watches" });
    let most = if id == 0 { PLAYER_RATE } else { WATCHER_RATE };
    let (mut since, mut count) = (Instant::now(), 0);
    let mut ping = tokio::time::interval(PING_EVERY);
    loop {
        tokio::select! {
            out = rx.recv() => {
                let Some(out) = out else { break };
                if sink.send(out).await.is_err() {
                    break;
                }
            }
            incoming = stream.next() => {
                let Some(Ok(message)) = incoming else { break };
                if since.elapsed() >= Duration::from_secs(10) {
                    (since, count) = (Instant::now(), 0);
                }
                count += 1;
                if count > most || !said(state, &code, id, conn, message) {
                    break;
                }
            }
            _ = ping.tick() => {
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }
    // What it was told last, such as why it's out.
    while let Ok(out) = rx.try_recv() {
        let _ = sink.send(out).await;
    }
    let _ = sink.close().await;
    left(state, &code, id, conn);
}
