//! Live watching: passes a run from the launcher playing it to those watching it, as the Worker does
//! (Launcher/cloudflare/src/live.ts). What is said is in podrace_proto::live.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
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

use super::{guesses, random_string, Shared, HELLO_TIMEOUT, PING_EVERY};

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

/// Who a connection is, or why it can't be. `from` is what the client's address is counted under
/// (guesses.rs), or None for one that is never limited.
fn enter(
    state: &Shared,
    code: &str,
    hello: ToServer,
    tx: Sender<Message>,
    from: Option<IpAddr>,
    now: Instant,
) -> Result<(u32, u64), String> {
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
            let id = if let Some(token) = token {
                let gone = || "You're no longer in this run.".to_string();
                let run = s.live.get_mut(code).ok_or_else(gone)?;
                let known = run.seats.iter().find(|(&id, seat)| id != 0 && seat.token == token);
                *known.ok_or_else(gone)?.0
            } else {
                // Guessing codes is slowed down: guesses.rs says what counts.
                if from.is_some_and(|from| s.live_guesses.refused(from, now)) {
                    return Err(guesses::TOO_MANY_WATCH.into());
                }
                let Some(run) = s.live.get_mut(code) else {
                    if let Some(from) = from {
                        s.live_guesses.wrong(from, code, now);
                    }
                    return Err("Nobody is sharing a run with that code.".into());
                };
                if run.started {
                    return Err("It's too late to join: this run has started. You can watch the next one.".into());
                } else if run.seats.len() > MAX_WATCHERS {
                    return Err("Too many people are watching this run.".into());
                } else {
                    let id = (1..).find(|id| !run.seats.contains_key(id)).unwrap();
                    let name = name.trim().chars().take(24).collect();
                    let token = random_string(b"0123456789abcdef", 32);
                    run.seats.insert(id, Seat { tx: None, conn, token, name, ready: false });
                    id
                }
            };
            let run = s.live.get_mut(code).unwrap();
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
    let from = guesses::key(addr.ip());
    let (id, conn) = match enter(state, &code, hello, tx, from, Instant::now()) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use podrace_proto::CODE_ALPHABET;
    use tokio::net::TcpListener;

    fn from(address: &str) -> Option<IpAddr> {
        guesses::key(address.parse().unwrap())
    }

    fn wrong_codes(n: usize) -> Vec<String> {
        let letters = || CODE_ALPHABET.iter().map(|&b| b as char);
        letters().flat_map(|a| letters().map(move |b| format!("ZZZ{a}{b}"))).take(n).collect()
    }

    fn open_run(state: &Shared, code: &str, from: Option<IpAddr>, token: Option<String>, now: Instant) -> (Result<(u32, u64), String>, Receiver<Message>) {
        let (tx, rx) = channel(QUEUE);
        let hello = ToServer::Open { protocol: PROTOCOL, token, about: About::default() };
        (enter(state, code, hello, tx, from, now), rx)
    }

    fn try_watch(state: &Shared, code: &str, token: Option<String>, from: Option<IpAddr>, now: Instant) -> (Result<(u32, u64), String>, Receiver<Message>) {
        let (tx, rx) = channel(QUEUE);
        let hello = ToServer::Watch { protocol: PROTOCOL, name: "Ada".into(), token };
        (enter(state, code, hello, tx, from, now), rx)
    }

    fn opened_token(rx: &mut Receiver<Message>) -> String {
        let Message::Text(text) = rx.try_recv().unwrap() else { panic!("expected text") };
        let FromServer::Opened { token } = serde_json::from_str(&text).unwrap() else { panic!("{text}") };
        token
    }

    fn watching_token(rx: &mut Receiver<Message>) -> String {
        let Message::Text(text) = rx.try_recv().unwrap() else { panic!("expected text") };
        let FromServer::Watching { token, .. } = serde_json::from_str(&text).unwrap() else { panic!("{text}") };
        token
    }

    #[test]
    fn too_many_wrong_watch_codes_are_refused_for_a_while() {
        let state = Shared::default();
        let (home, other) = (from("203.0.113.5"), from("203.0.113.6"));
        let start = Instant::now();
        let secs = |n: u64| start + Duration::from_secs(n);
        let wrong = wrong_codes(guesses::MAX_WRONG_CODES + 1);
        let no_run = || Err("Nobody is sharing a run with that code.".to_string());
        let too_many = || Err(guesses::TOO_MANY_WATCH.to_string());
        let gone = || Err("You're no longer in this run.".to_string());

        let (res, mut player_rx) = open_run(&state, "KDRTW", home, None, secs(0));
        assert!(res.is_ok());
        let player_token = opened_token(&mut player_rx);

        // Mistyping a few times still lets a watcher in.
        for code in &wrong[..3] {
            assert_eq!(try_watch(&state, code, None, home, secs(1)).0, no_run());
        }
        let (res, mut watcher_rx) = try_watch(&state, "KDRTW", None, home, secs(2));
        let (wid, wconn) = res.unwrap();
        let watcher_token = watching_token(&mut watcher_rx);

        // The tenth different wrong code is answered; afterwards joins by code are refused.
        for code in &wrong[3..guesses::MAX_WRONG_CODES] {
            assert_eq!(try_watch(&state, code, None, home, secs(3)).0, no_run());
        }
        for code in ["KDRTW", wrong[10].as_str(), wrong[0].as_str()] {
            assert_eq!(try_watch(&state, code, None, home, secs(4)).0, too_many());
        }
        assert_eq!(try_watch(&state, "KDRTW", None, home, secs(62)).0, too_many());

        // Player's own launcher and reconnecting watchers are never locked out.
        assert!(open_run(&state, "KDRTW", home, Some(player_token), secs(5)).0.is_ok());
        assert!(open_run(&state, "MNPQR", home, None, secs(5)).0.is_ok());
        assert!(try_watch(&state, "KDRTW", Some(watcher_token), home, secs(5)).0.is_ok());
        // A wrong token answers the same whether the run exists or not.
        assert_eq!(try_watch(&state, "KDRTW", Some("0".repeat(32)), home, secs(5)).0, gone());
        assert_eq!(try_watch(&state, &wrong[0], Some("0".repeat(32)), home, secs(5)).0, gone());
        // Everyone else gets in.
        assert!(try_watch(&state, "KDRTW", None, other, secs(5)).0.is_ok());

        // A minute after the tenth wrong code, the block is over.
        left(&state, "KDRTW", wid, wconn);
        assert!(try_watch(&state, "KDRTW", None, home, secs(63)).0.is_ok());
        assert_eq!(try_watch(&state, &wrong[0], None, home, secs(64)).0, no_run());
    }

    #[test]
    fn only_different_wrong_watch_codes_count() {
        let state = Shared::default();
        let (home, other) = (from("2001:db8:1:2::5"), from("2001:db8:1:3::5"));
        let now = Instant::now();
        let wrong = wrong_codes(guesses::MAX_WRONG_CODES);
        let no_run = || Err("Nobody is sharing a run with that code.".to_string());
        let too_many = || Err(guesses::TOO_MANY_WATCH.to_string());

        assert!(open_run(&state, "START", other, None, now).0.is_ok());
        state.lock().unwrap().live.get_mut("START").unwrap().started = true;
        assert!(open_run(&state, "OPENS", other, None, now).0.is_ok());

        for code in &wrong[..guesses::MAX_WRONG_CODES - 1] {
            assert_eq!(try_watch(&state, code, None, home, now).0, no_run());
        }
        // Repeats, a started run, and getting in don't count; getting in doesn't clear the count.
        for _ in 0..guesses::MAX_WRONG_CODES {
            assert_eq!(try_watch(&state, &wrong[0], None, home, now).0, no_run());
            assert_eq!(
                try_watch(&state, "START", None, home, now).0,
                Err("It's too late to join: this run has started. You can watch the next one.".into())
            );
        }
        let (wid, wconn) = try_watch(&state, "OPENS", None, home, now).0.unwrap();
        left(&state, "OPENS", wid, wconn);

        let last = &wrong[guesses::MAX_WRONG_CODES - 1];
        assert_eq!(try_watch(&state, last, None, home, now).0, no_run());
        assert_eq!(try_watch(&state, "OPENS", None, home, now).0, too_many());
        // Same IPv6 /64 is refused; next /64 is not.
        assert_eq!(try_watch(&state, "OPENS", None, from("2001:db8:1:2:9::1"), now).0, too_many());
        assert!(try_watch(&state, "OPENS", None, from("2001:db8:1:3:9::1"), now).0.is_ok());
        // Loopback is never limited.
        for code in wrong_codes(guesses::MAX_WRONG_CODES * 2) {
            assert_eq!(try_watch(&state, &code, None, None, now).0, no_run());
        }
    }

    async fn connect_live(
        listener: &TcpListener,
        state: &Shared,
        code: &str,
        from: &str,
        hello: serde_json::Value,
    ) -> WebSocketStream<TcpStream> {
        let address = listener.local_addr().unwrap();
        let tcp = TcpStream::connect(address).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let (state, from) = (state.clone(), SocketAddr::new(from.parse().unwrap(), 4000));
        tokio::spawn(async move { super::super::connection(stream, from, &state).await });
        let (mut ws, _) = tokio_tungstenite::client_async(format!("ws://{address}/live?code={code}"), tcp)
            .await
            .unwrap();
        ws.send(Message::text(hello.to_string())).await.unwrap();
        ws
    }

    async fn next_json(ws: &mut WebSocketStream<TcpStream>) -> serde_json::Value {
        let Message::Text(text) =
            tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap()
        else {
            panic!("expected text");
        };
        serde_json::from_str(&text).unwrap()
    }

    #[tokio::test]
    async fn live_connections_are_limited_by_their_address() {
        use serde_json::json;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let state = Shared::default();

        let mut host =
            connect_live(&listener, &state, "KDRTW", "203.0.113.5", json!({ "t": "open", "protocol": PROTOCOL, "about": {} }))
                .await;
        assert_eq!(next_json(&mut host).await["t"], "opened");
        let wrong = wrong_codes(guesses::MAX_WRONG_CODES);
        for (i, code) in wrong.iter().enumerate() {
            for from in [format!("2001:db8:1:2::{i:x}"), "203.0.113.5".into(), "127.0.0.1".into(), "::1".into()] {
                let mut ws =
                    connect_live(&listener, &state, code, &from, json!({ "t": "watch", "protocol": PROTOCOL, "name": "G" })).await;
                assert_eq!(next_json(&mut ws).await["message"], "Nobody is sharing a run with that code.");
            }
        }
        for from in ["2001:db8:1:2:ffff::1", "203.0.113.5", "::ffff:203.0.113.5"] {
            let mut ws =
                connect_live(&listener, &state, "KDRTW", from, json!({ "t": "watch", "protocol": PROTOCOL, "name": "G" })).await;
            assert_eq!(next_json(&mut ws).await["message"], guesses::TOO_MANY_WATCH);
        }
        // Other addresses still get in.
        for from in ["2001:db8:1:3::1", "127.0.0.1"] {
            let mut ws =
                connect_live(&listener, &state, "KDRTW", from, json!({ "t": "watch", "protocol": PROTOCOL, "name": "Bo" })).await;
            assert_eq!(next_json(&mut ws).await["t"], "watching");
        }
    }
}
