//! The connections of live watching (podrace_proto::live), each on a thread of its own: `Share` passes on the run
//! of the player here, and `View` takes in someone else's. Neither ever waits for the other, or for the server.
//! A player's game isn't told that it's shared, so whatever goes wrong here can't reach it.

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use podrace_proto::live::{About, FromServer, Piece, ToServer, Watcher, CODE_LEN, MAX_PIECE, PROTOCOL};
use podrace_proto::CODE_ALPHABET;
use serde::Serialize;
use tungstenite::{Error, Message};

use crate::live::{Game, Sink, Source};
use crate::net::{self, Socket, PING_EVERY, SILENT_LIMIT};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Tests go faster.
const SECOND: u64 = if cfg!(test) { 40 } else { 1000 };
const fn seconds(count: u64) -> Duration {
    Duration::from_millis(count * SECOND)
}

/// How long a read waits, so how often a thread looks at the rest.
const TICK: Duration = Duration::from_millis(SECOND / 25);
/// How often the run is read and passed on. Hosted servers count each message.
const SEND_EVERY: Duration = seconds(1);
/// Between two parts of what watchers missed, so that many of them don't make too many messages.
const RESEND_EVERY: Duration = Duration::from_millis(SECOND / 12);
/// What is sent again after the player's own connection dropped: more than a minute of a run. The last of what it
/// sent may have got lost, and not every watcher should have to ask for it.
const AGAIN: usize = 16 << 10;
/// Watchers can get the end of a run for this long. Then they can get ready for the next one.
const LINGER: Duration = seconds(10);
/// A watcher asks again if nothing came by then.
const ASK_EVERY: Duration = seconds(5);
/// Nothing more comes after the run has ended and it has been this quiet.
const QUIET: Duration = seconds(4);

/// A watcher waits this long for the player's next run.
const FOLLOW: Duration = seconds(3600);

/// Seconds between tries to connect.
const RETRY: [u64; 5] = [1, 2, 4, 8, 15];

fn wait(tries: usize) -> Duration {
    seconds(RETRY[tries.min(RETRY.len() - 1)])
}

fn new_code() -> String {
    (0..CODE_LEN).map(|_| CODE_ALPHABET[fastrand::usize(..CODE_ALPHABET.len())] as char).collect()
}

struct Line {
    ws: Socket,
    heard: Instant,
    pinged: Instant,
}

enum Heard {
    Said(FromServer),
    Run(Vec<u8>),
    Nothing,
}

impl Line {
    fn open(server: &[String], code: &str, hello: &ToServer) -> Result<Self, String> {
        let urls: Vec<_> = server.iter().map(|url| format!("{url}/live?code={code}")).collect();
        // A server that takes the connection and then says nothing would hold this up forever.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(net::open(&urls)));
        let ws = rx.recv_timeout(SILENT_LIMIT).map_err(|_| "The room server doesn't answer.")??;
        if let Some(stream) = net::stream(&ws) {
            let _ = stream.set_read_timeout(Some(TICK));
            let _ = stream.set_write_timeout(Some(SILENT_LIMIT));
            let _ = stream.set_nodelay(true);
        }
        let now = Instant::now();
        let mut line = Self { ws, heard: now, pinged: now };
        line.say(hello)?;
        Ok(line)
    }

    fn send(&mut self, message: Message) -> Result<(), String> {
        self.ws.send(message).map_err(|e| format!("Lost the room server: {e}"))
    }

    fn say(&mut self, msg: &impl Serialize) -> Result<(), String> {
        self.send(Message::text(serde_json::to_string(msg).unwrap()))
    }

    /// Waits a moment for the server to say something.
    fn hear(&mut self) -> Result<Heard, String> {
        if self.heard.elapsed() >= SILENT_LIMIT {
            return Err("The room server stopped answering.".into());
        }
        if self.pinged.elapsed() >= PING_EVERY {
            self.pinged = Instant::now();
            self.send(Message::Ping(Vec::new().into()))?;
        }
        let read = self.ws.read();
        if read.is_ok() {
            self.heard = Instant::now();
        }
        match read {
            Ok(Message::Text(text)) => Ok(serde_json::from_str(&text).map_or(Heard::Nothing, Heard::Said)),
            Ok(Message::Binary(bytes)) => Ok(Heard::Run(bytes.to_vec())),
            Ok(_) => Ok(Heard::Nothing),
            Err(Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                let _ = self.ws.flush();
                Ok(Heard::Nothing)
            }
            Err(Error::ConnectionClosed | Error::AlreadyClosed) => Err("The room server closed the connection.".into()),
            Err(e) => Err(format!("Lost the room server: {e}")),
        }
    }

    fn close(mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }
}

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

// --- The player's end -----------------------------------------------------------------------------

/// What the window shows of a shared run.
#[derive(Clone, Debug, Default)]
pub struct Shared {
    /// What watchers type. Empty until the server has it.
    pub code: String,
    /// Connected.
    pub open: bool,
    pub watchers: Vec<Watcher>,
    /// Why it isn't shared any more.
    pub error: Option<String>,
}

enum Tell {
    About(About),
    Began(Game, PathBuf),
    GoesOn(PathBuf),
    Over,
    Remove(u32),
}

/// Lets others watch. It ends when this is dropped.
pub struct Share {
    tx: Sender<Tell>,
    state: Arc<Mutex<Shared>>,
}

impl Share {
    pub fn new(server: Vec<String>, about: About, wake: Wake) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let state = Arc::<Mutex<Shared>>::default();
        let thread = ShareThread { server, about, code: new_code(), rx, state: state.clone(), wake, run: Sharing::default() };
        std::thread::spawn(move || thread.run());
        Self { tx, state }
    }

    #[cfg(test)]
    pub fn shown(state: Shared) -> Self {
        Self { tx: std::sync::mpsc::channel().0, state: Arc::new(Mutex::new(state)) }
    }

    pub fn state(&self) -> Shared {
        lock(&self.state).clone()
    }

    /// What watchers are told, from the next run on.
    pub fn about(&self, about: About) {
        let _ = self.tx.send(Tell::About(about));
    }

    /// A run starts, and its game writes this file. Nobody can join until it's over.
    pub fn began(&self, game: Game, recording: PathBuf) {
        let _ = self.tx.send(Tell::Began(game, recording));
    }

    /// It goes on in another file: after a PC reset, or a New Game on GameCube.
    pub fn goes_on(&self, recording: PathBuf) {
        let _ = self.tx.send(Tell::GoesOn(recording));
    }

    /// Its game has closed.
    pub fn over(&self) {
        let _ = self.tx.send(Tell::Over);
    }

    pub fn remove(&self, watcher: u32) {
        let _ = self.tx.send(Tell::Remove(watcher));
    }
}

/// One run, from when watchers can join it until they have all of it.
#[derive(Default)]
struct Sharing {
    /// The server's, to come back with.
    token: Option<String>,
    source: Option<Source>,
    /// How much of it everyone was sent.
    sent: usize,
    /// Who missed what: a watcher, and where they are.
    missed: VecDeque<(u32, usize)>,
    started: bool,
    /// Its game has closed, and then when the last of it was sent.
    over: bool,
    ended: Option<Instant>,
}

struct ShareThread {
    server: Vec<String>,
    about: About,
    code: String,
    rx: Receiver<Tell>,
    state: Arc<Mutex<Shared>>,
    wake: Wake,
    run: Sharing,
}

impl ShareThread {
    fn show(&self, change: impl FnOnce(&mut Shared)) {
        change(&mut lock(&self.state));
        (self.wake)();
    }

    fn run(mut self) {
        let mut line: Option<Line> = None;
        let (mut tries, mut retry, mut next_read) = (0, Instant::now(), Instant::now());
        let mut next_resend = next_read;
        loop {
            match self.told() {
                Ok(again) => {
                    if again {
                        // The next run has a new list of watchers, under the same code.
                        if let Some(mut old) = line.take() {
                            let _ = old.say(&ToServer::Close);
                            old.close();
                        }
                        (tries, retry) = (0, Instant::now());
                    }
                }
                Err(()) => {
                    if let Some(mut line) = line {
                        let _ = line.say(&ToServer::Close);
                        line.close();
                    }
                    return;
                }
            }
            let now = Instant::now();
            if now >= next_read {
                next_read = now + SEND_EVERY;
                self.read(now);
            }
            let Some(open) = &mut line else {
                if now < retry {
                    std::thread::sleep(TICK);
                    continue;
                }
                let hello =
                    ToServer::Open { protocol: PROTOCOL, token: self.run.token.clone(), about: self.about.clone() };
                line = Line::open(&self.server, &self.code, &hello).ok();
                retry = Instant::now() + wait(tries);
                tries += 1;
                continue;
            };
            let resend = now >= next_resend;
            if resend {
                next_resend = now + RESEND_EVERY;
            }
            let went = self.send(open, now, resend).and_then(|()| Ok(open.hear()?)).and_then(|heard| self.hears(heard));
            match went {
                Ok(Some(true)) => tries = 0,
                Ok(_) => {}
                Err(Lost::Line) => {
                    line = None;
                    retry = Instant::now() + wait(tries);
                    tries += 1;
                    self.show(|s| s.open = false);
                }
                Err(Lost::Over(why)) => {
                    self.show(|s| (s.open, s.error) = (false, Some(why)));
                    return;
                }
            }
        }
    }

    /// Does what the window asked for. True if the run before is done with, and an error if all of it is.
    fn told(&mut self) -> Result<bool, ()> {
        let lingered = self.run.ended.is_some_and(|at| at.elapsed() >= LINGER);
        let mut again = false;
        if lingered {
            (self.run, again) = (Sharing::default(), true);
        }
        loop {
            match self.rx.try_recv() {
                Ok(Tell::Began(game, path)) => {
                    if self.run.source.is_some() {
                        (self.run, again) = (Sharing::default(), true);
                    }
                    let delay = Duration::from_secs(self.about.delay.into());
                    self.run.source = Source::new(game, path, delay).ok();
                }
                Ok(Tell::About(about)) => self.about = about,
                Ok(Tell::GoesOn(path)) => {
                    if let Some(source) = &mut self.run.source {
                        source.goes_on(path);
                    }
                }
                Ok(Tell::Over) => self.run.over = true,
                Ok(Tell::Remove(id)) => self.run.missed.push_back((id, REMOVE)),
                Err(TryRecvError::Empty) => return Ok(again),
                Err(TryRecvError::Disconnected) => return Err(()),
            }
        }
    }

    /// Takes in what the game wrote.
    fn read(&mut self, now: Instant) {
        let over = self.run.over;
        let Some(source) = &mut self.run.source else { return };
        // The file stops making sense, or can't be read: watchers get what came before.
        if (if over { source.end(now) } else { source.poll(now) }).is_err() {
            source.give_up();
            self.run.over = true;
        }
    }

    fn send(&mut self, line: &mut Line, now: Instant, resend: bool) -> Result<(), Lost> {
        let run = &mut self.run;
        if run.token.is_none() {
            return Ok(());
        }
        if let Some(at) = run.missed.iter().position(|(_, at)| *at == REMOVE) {
            let (id, _) = run.missed.remove(at).unwrap();
            line.say(&ToServer::Remove { id })?;
        }
        let Some(source) = &run.source else { return Ok(()) };
        if !run.started {
            line.say(&ToServer::Start)?;
            run.started = true;
        }
        let piece = |to: u32, from: usize, until: usize| {
            let bytes = source.since(from, now);
            let bytes = &bytes[..bytes.len().min(until - from).min(MAX_PIECE)];
            (from + bytes.len(), Message::binary(Piece { to, at: from as u64, bytes }.encode()))
        };
        let ready = source.ready(now);
        while run.sent < ready {
            let (to, message) = piece(0, run.sent, ready);
            line.send(message)?;
            run.sent = to;
        }
        if let Some((id, at)) = run.missed.pop_front_if(|_| resend) {
            if at < run.sent {
                let (to, message) = piece(id, at, run.sent);
                line.send(message)?;
                run.missed.push_back((id, to));
            }
        }
        if run.ended.is_none() && source.done(now) {
            line.say(&ToServer::End)?;
            run.ended = Some(now);
        }
        Ok(())
    }

    /// Some(true) once the server has let us in.
    fn hears(&mut self, heard: Heard) -> Result<Option<bool>, Lost> {
        let Heard::Said(msg) = heard else { return Ok(None) };
        match msg {
            FromServer::Opened { token } => {
                self.run.token = Some(token);
                self.run.sent = self.run.sent.saturating_sub(AGAIN);
                // A server that was started again knows nothing of the run.
                self.run.started = false;
                let code = self.code.clone();
                self.show(|s| (s.code, s.open) = (code, true));
                return Ok(Some(true));
            }
            FromServer::Watchers { list } => self.show(|s| s.watchers = list),
            FromServer::From { id, at } => {
                let missed = &mut self.run.missed;
                missed.retain(|(other, at)| *other != id || *at == REMOVE);
                missed.push_back((id, usize::try_from(at).unwrap_or(0).min(REMOVE - 1)));
            }
            // Another run has it. Ours keeps the code that watchers were given if it had it already.
            FromServer::Error { message } if message.contains("taken") => {
                if lock(&self.state).code.is_empty() {
                    self.code = new_code();
                }
                return Err(Lost::Line);
            }
            FromServer::Error { message } => return Err(Lost::Over(message)),
            _ => {}
        }
        Ok(None)
    }
}

/// In place of where a watcher is: they're to be taken out.
const REMOVE: usize = usize::MAX;

enum Lost {
    /// Try again.
    Line,
    Over(String),
}

impl From<String> for Lost {
    fn from(_: String) -> Self {
        Self::Line
    }
}

// --- A watcher's end ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Not in yet.
    #[default]
    Joining,
    /// Waiting for the run to start.
    Waiting,
    Started,
    /// All of it that there will be is here.
    Over,
}

/// What the window shows of someone else's run.
#[derive(Clone, Debug, Default)]
pub struct Viewed {
    pub phase: Phase,
    pub about: Option<About>,
    pub ready: bool,
    /// The connections to the server, this one and the player's.
    pub online: bool,
    pub player: bool,
    /// The recordings that have something to play.
    pub parts: Vec<PathBuf>,
    /// Another one has begun, or none will: the last of `parts` has all that it gets.
    pub complete: bool,
    /// Why it can't be watched.
    pub error: Option<String>,
}

enum Ask {
    Ready(bool),
    Next,
}

pub struct View {
    tx: Sender<Ask>,
    state: Arc<Mutex<Viewed>>,
    pub code: String,
}

impl View {
    /// `folder` is for this alone.
    pub fn new(server: Vec<String>, code: String, name: String, folder: PathBuf, wake: Wake) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let state = Arc::<Mutex<Viewed>>::default();
        let thread =
            ViewThread { server, code: code.clone(), name, folder, rx, state: state.clone(), wake, run: Viewing::default() };
        std::thread::spawn(move || thread.run());
        Self { tx, state, code }
    }

    #[cfg(test)]
    pub fn shown(state: Viewed) -> Self {
        Self { tx: std::sync::mpsc::channel().0, state: Arc::new(Mutex::new(state)), code: "KDRTW".into() }
    }

    pub fn state(&self) -> Viewed {
        lock(&self.state).clone()
    }

    pub fn ready(&self, ready: bool) {
        let _ = self.tx.send(Ask::Ready(ready));
    }

    /// Joins the player's next run, once there is one to get ready for.
    pub fn next(&self) {
        let _ = self.tx.send(Ask::Next);
    }
}

#[derive(Default)]
struct Viewing {
    token: Option<String>,
    /// It has been in a run of this player's, so it waits for the next one. Since when.
    follows: Option<Instant>,
    count: u32,
    sink: Option<Sink>,
    /// When something of it last came, and when it was last asked for.
    came: Option<Instant>,
    asked: Option<Instant>,
    ended: bool,
}

struct ViewThread {
    server: Vec<String>,
    code: String,
    name: String,
    folder: PathBuf,
    rx: Receiver<Ask>,
    state: Arc<Mutex<Viewed>>,
    wake: Wake,
    run: Viewing,
}

impl ViewThread {
    fn show(&self, change: impl FnOnce(&mut Viewed)) {
        change(&mut lock(&self.state));
        (self.wake)();
    }

    fn phase(&self) -> Phase {
        lock(&self.state).phase
    }

    fn run(mut self) {
        let mut line: Option<Line> = None;
        let (mut tries, mut retry) = (0, Instant::now());
        loop {
            loop {
                match self.rx.try_recv() {
                    Ok(Ask::Ready(ready)) => {
                        self.show(|s| s.ready = ready);
                        if let Some(line) = &mut line {
                            let _ = line.say(&ToServer::Ready { ready });
                        }
                    }
                    Ok(Ask::Next) => {
                        self.run = Viewing { follows: Some(Instant::now()), count: self.run.count, ..Default::default() };
                        self.show(|s| *s = Viewed { about: s.about.take(), ..Default::default() });
                        if let Some(line) = line.take() {
                            line.close();
                        }
                        (tries, retry) = (0, Instant::now());
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if let Some(line) = line {
                            line.close();
                        }
                        return;
                    }
                }
            }
            if self.phase() == Phase::Over {
                // Until the window asks for the next one.
                if let Some(line) = line.take() {
                    line.close();
                }
                std::thread::sleep(TICK);
                continue;
            }
            let Some(open) = &mut line else {
                if Instant::now() < retry {
                    std::thread::sleep(TICK);
                    continue;
                }
                if self.run.token.is_none() && self.run.follows.is_some_and(|since| since.elapsed() >= FOLLOW) {
                    return self.fail("There was no other run for an hour.".into());
                }
                let hello = ToServer::Watch { protocol: PROTOCOL, name: self.name.clone(), token: self.run.token.clone() };
                match Line::open(&self.server, &self.code, &hello) {
                    Ok(open) => line = Some(open),
                    // Someone who was never in should hear why.
                    Err(why) if self.run.token.is_none() && self.run.follows.is_none() => return self.fail(why),
                    Err(_) => {}
                }
                retry = Instant::now() + wait(tries);
                tries += 1;
                continue;
            };
            match open.hear().map_err(Lost::from).and_then(|heard| self.hears(open, heard)) {
                Ok(true) => tries = 0,
                Ok(false) => {}
                Err(Lost::Line) => {
                    line = None;
                    retry = Instant::now() + wait(tries);
                    tries += 1;
                    self.show(|s| s.online = false);
                }
                Err(Lost::Over(why)) => return self.fail(why),
            }
        }
    }

    fn fail(&self, why: String) {
        self.show(|s| (s.online, s.error) = (false, Some(why)));
    }

    /// The run ends here, whatever is missing.
    fn over(&mut self) {
        self.show(|s| (s.phase, s.complete, s.online) = (Phase::Over, true, false));
    }

    /// True once the server has let us in.
    fn hears(&mut self, line: &mut Line, heard: Heard) -> Result<bool, Lost> {
        match heard {
            Heard::Nothing => {}
            Heard::Run(bytes) => {
                if let (Some(piece), Some(sink)) = (Piece::decode(&bytes), &mut self.run.sink) {
                    let before = sink.at();
                    let from = usize::try_from(piece.at).unwrap_or(usize::MAX);
                    match sink.take(from, piece.bytes) {
                        // A part before it got lost.
                        Ok(false) => self.ask(line)?,
                        Ok(true) if sink.at() > before => {
                            self.run.came = Some(Instant::now());
                            let playable = sink.parts[..sink.playable].to_vec();
                            let complete = sink.parts.len() > sink.playable;
                            let known = lock(&self.state);
                            if (known.parts.len(), known.complete) != (playable.len(), complete) {
                                drop(known);
                                self.show(|s| (s.parts, s.complete) = (playable, complete));
                            }
                        }
                        Ok(true) => {}
                        Err(e) => {
                            let started = sink.playable > 0;
                            eprintln!("The run to watch: {e}");
                            if !started {
                                return Err(Lost::Over(format!("Couldn't read the run: {e}.")));
                            }
                            self.over();
                        }
                    }
                }
            }
            Heard::Said(msg) => return self.told(line, msg),
        }
        let quiet = |at: Option<Instant>| at.is_none_or(|at| at.elapsed() >= QUIET);
        if self.run.ended && quiet(self.run.came) && quiet(self.run.asked) {
            self.over();
        }
        Ok(false)
    }

    /// Asks for the run from where it is here.
    fn ask(&mut self, line: &mut Line) -> Result<(), Lost> {
        let Some(sink) = &self.run.sink else { return Ok(()) };
        if self.run.asked.is_none_or(|at| at.elapsed() >= ASK_EVERY) {
            self.run.asked = Some(Instant::now());
            line.say(&ToServer::From { at: sink.at() as u64 })?;
        }
        Ok(())
    }

    fn told(&mut self, line: &mut Line, msg: FromServer) -> Result<bool, Lost> {
        match msg {
            FromServer::Watching { token, about, ready, started, ended, player, .. } => {
                let back = self.run.token.is_some();
                (self.run.token, self.run.ended) = (Some(token), ended);
                let wants = lock(&self.state).ready;
                self.show(|s| {
                    (s.about, s.online, s.player) = (Some(about), true, player);
                    if s.phase == Phase::Joining {
                        s.phase = Phase::Waiting;
                    }
                });
                if started {
                    self.start()?;
                    if back {
                        self.run.asked = None;
                        self.ask(line)?;
                    }
                } else if wants != ready {
                    line.say(&ToServer::Ready { ready: wants })?;
                }
                return Ok(true);
            }
            FromServer::Started => self.start()?,
            FromServer::Ended => (self.run.ended, self.run.came) = (true, Some(Instant::now())),
            FromServer::Player { here } => self.show(|s| s.player = here),
            FromServer::Error { message } => {
                match self.phase() {
                    _ if message.contains("removed") => return Err(Lost::Over(message)),
                    // What came of it can still be watched.
                    Phase::Started => self.over(),
                    // The code comes back with the next run.
                    _ if self.run.follows.is_some() && !message.contains("version") => {
                        self.run.token = None;
                        self.show(|s| (s.phase, s.ready) = (Phase::Joining, false));
                        return Err(Lost::Line);
                    }
                    // Before the start they lose their place with the connection, and get another one.
                    _ if self.run.token.is_some() && message.contains("no longer in") => {
                        self.run.token = None;
                        return Err(Lost::Line);
                    }
                    _ => return Err(Lost::Over(message)),
                }
            }
            _ => {}
        }
        Ok(false)
    }

    fn start(&mut self) -> Result<(), Lost> {
        if self.run.sink.is_none() {
            let game = lock(&self.state).about.as_ref().map_or("", |about| &about.game) == podrace_proto::PC_JP_1_0;
            let game = if game { Game::Pc } else { Game::GameCube };
            self.run.count += 1;
            let folder = self.folder.join(self.run.count.to_string());
            let sink = fs::create_dir_all(&folder).and_then(|()| Sink::new(game, &folder));
            self.run.sink = Some(sink.map_err(|e| Lost::Over(format!("Couldn't save the run: {e}.")))?);
        }
        self.show(|s| s.phase = Phase::Started);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::path::Path;

    use super::*;
    use crate::live::tests::{chunks, pc_recording};

    fn quiet() -> Wake {
        Arc::new(|| {})
    }

    fn about() -> About {
        About { players: vec!["Ada".into()], game: podrace_proto::PC_JP_1_0.into(), ..Default::default() }
    }

    fn until<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = found() {
                return found;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn code(share: &Share) -> String {
        until("a code", || Some(share.state().code).filter(|code| !code.is_empty()))
    }

    fn view(server: &str, code: &str, folder: &Path) -> View {
        View::new(vec![server.into()], code.into(), "Bo".into(), folder.into(), quiet())
    }

    fn join(share: &Share, view: &View) {
        until("in", || (view.state().phase == Phase::Waiting).then_some(()));
        view.ready(true);
        until("ready", || share.state().watchers.iter().any(|w| w.ready).then_some(()));
    }

    /// A room server, and a way to it that can be cut.
    struct Net {
        runtime: Option<tokio::runtime::Runtime>,
        url: String,
        open: Arc<Mutex<Vec<TcpStream>>>,
    }

    impl Net {
        fn new() -> Self {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
            let server = listener.local_addr().unwrap();
            runtime.spawn(podrace_server::serve(listener));
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let open = Arc::<Mutex<Vec<TcpStream>>>::default();
            let streams = open.clone();
            std::thread::spawn(move || {
                for from in listener.incoming().map_while(Result::ok) {
                    let to = TcpStream::connect(server).unwrap();
                    streams.lock().unwrap().extend([from.try_clone().unwrap(), to.try_clone().unwrap()]);
                    for (mut from, mut to) in [(from.try_clone().unwrap(), to.try_clone().unwrap()), (to, from)] {
                        std::thread::spawn(move || {
                            let mut bytes = [0; 4096];
                            while let Ok(got @ 1..) = from.read(&mut bytes) {
                                if to.write_all(&bytes[..got]).is_err() {
                                    break;
                                }
                            }
                            let _ = to.shutdown(Shutdown::Both);
                        });
                    }
                }
            });
            Self { runtime: Some(runtime), url, open }
        }

        fn cut(&self) {
            for stream in self.open.lock().unwrap().drain(..) {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }

    impl Drop for Net {
        fn drop(&mut self) {
            self.runtime.take().unwrap().shutdown_background();
        }
    }

    /// Writes `from` as a game does, and calls `each` now and then.
    fn play(from: &Path, to: &Path, mut each: impl FnMut(usize)) {
        let mut file = fs::File::create(to).unwrap();
        for (i, piece) in fs::read(from).unwrap().chunks(400_000).enumerate() {
            file.write_all(piece).unwrap();
            each(i);
            std::thread::sleep(seconds(1));
        }
    }

    fn same(whole: &Path, part: &Path) {
        let whole: Vec<_> = chunks(whole, 4).into_iter().filter(|(tag, _)| *tag != 6).collect();
        assert_eq!(chunks(part, 4)[1..], whole[1..], "{part:?}");
    }

    #[test]
    fn watchers_get_the_whole_run_through_drops_and_resets_and_then_the_next_one() {
        let net = Net::new();
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let whole = [pc_recording(folder, "a", 90), pc_recording(folder, "b", 30), pc_recording(folder, "c", 9)];
        let files = ["1", "2", "3"].map(|name| folder.join(name));
        let share = Share::new(vec![net.url.clone()], about(), quiet());
        let code = code(&share);
        let ada = view(&net.url, &code, &folder.join("ada"));
        join(&share, &ada);
        let lazy = view(&net.url, &code, &folder.join("lazy"));
        until("two", || (share.state().watchers.len() == 2).then_some(()));

        share.began(Game::Pc, files[0].clone());
        until("started", || (ada.state().phase == Phase::Started).then_some(()));
        play(&whole[0], &files[0], |i| {
            if i % 3 == 1 {
                net.cut();
            }
        });
        until("out", || lazy.state().error.filter(|why| why.contains("before you were ready")));
        let late = view(&net.url, &code, &folder.join("late"));
        until("too late", || late.state().error.filter(|why| why.contains("too late")));
        // The game has something to play long before the run is over.
        until("a first part", || (ada.state().parts.len() == 1).then_some(()));
        assert!(!ada.state().complete);

        share.goes_on(files[1].clone());
        play(&whole[1], &files[1], |_| {});
        share.over();
        until("over", || (ada.state().phase == Phase::Over).then_some(()));
        let seen = ada.state();
        assert!(seen.complete);
        assert_eq!(seen.parts.len(), 2);
        same(&whole[0], &seen.parts[0]);
        same(&whole[1], &seen.parts[1]);

        ada.next();
        join(&share, &ada);
        share.began(Game::Pc, files[2].clone());
        play(&whole[2], &files[2], |_| {});
        share.over();
        until("over again", || (ada.state().phase == Phase::Over).then_some(()));
        same(&whole[2], &ada.state().parts[0]);
        assert_eq!(share.state().error, None);
    }

    #[test]
    fn a_player_can_take_a_watcher_out_and_stop_sharing() {
        let net = Net::new();
        let temp = tempfile::tempdir().unwrap();
        let share = Share::new(vec![net.url.clone()], about(), quiet());
        let code = code(&share);
        let views = ["a", "b"].map(|name| view(&net.url, &code, &temp.path().join(name)));
        views.iter().for_each(|view| join(&share, view));
        until("both", || (share.state().watchers.len() == 2).then_some(()));
        share.remove(share.state().watchers[0].id);
        until("one", || (share.state().watchers.len() == 1).then_some(()));
        until("told", || views.iter().find_map(|view| view.state().error).filter(|why| why.contains("removed you")));
        drop(share);
        until("both told", || views.iter().all(|view| view.state().error.is_some()).then_some(()));
    }

    /// Whatever the server does, the game's file is left alone and nobody waits.
    #[test]
    fn a_dead_or_silent_server_holds_nothing_up() {
        let temp = tempfile::tempdir().unwrap();
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        for server in [silent.local_addr().unwrap(), dead] {
            let whole = pc_recording(temp.path(), "whole", 300);
            let file = temp.path().join("run");
            let share = Share::new(vec![format!("ws://{server}")], about(), quiet());
            let mut slowest = Duration::ZERO;
            let mut timed = |what: &mut dyn FnMut()| {
                let start = Instant::now();
                what();
                slowest = slowest.max(start.elapsed());
            };
            timed(&mut || share.began(Game::Pc, file.clone()));
            let mut game = fs::File::create(&file).unwrap();
            for piece in fs::read(&whole).unwrap().chunks(100_000) {
                timed(&mut || {
                    game.write_all(piece).unwrap();
                    share.state();
                });
                std::thread::sleep(Duration::from_millis(5));
            }
            timed(&mut || share.goes_on(temp.path().join("next")));
            timed(&mut || share.over());
            drop(game);
            assert_eq!(fs::read(&file).unwrap(), fs::read(&whole).unwrap());
            // Its file can go, as it's only being looked at.
            timed(&mut || fs::remove_file(&file).unwrap());
            let mut share = Some(share);
            timed(&mut || drop(share.take()));
            assert!(slowest < Duration::from_millis(100), "{slowest:?}");
        }
    }
}
