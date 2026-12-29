//! Watching a run live, at `/live?code=CODE` of a room server. The player's launcher opens a code, and the
//! watchers' join it and get ready before the run starts. Then the run goes through in binary messages, a
//! `Piece` each. The server doesn't read or keep them. The player's launcher has all of the run, and sends a part
//! again when a watcher asks for it (`From`).
//!
//! The code is the launcher's own, for a room's run too, and longer than a room's so that they never meet: with
//! the room's, a watcher could take the partner's place.

use serde::{Deserialize, Serialize};

use crate::CODE_ALPHABET;

/// Bumped for changes that older launchers or servers can't follow.
pub const PROTOCOL: u32 = 1;
/// The length of the codes that launchers make.
pub const CODE_LEN: usize = 5;
pub const MAX_CODE_LEN: usize = 6;
/// The most of a run in one message.
pub const MAX_PIECE: usize = 32 * 1024;
pub const PIECE_HEAD: usize = 12;
/// The longest text message.
pub const MAX_TEXT: usize = 8 * 1024;
pub const MAX_WATCHERS: usize = 100;
/// A code is given up this long after its player was last there.
pub const KEEP_SECS: u64 = 30 * 60;

/// What the run is, for watchers. A server passes it on unread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    /// The players' names.
    pub players: Vec<String>,
    /// As in `PlayerInfo`. A watcher needs the same.
    pub game: String,
    pub revision: Option<u8>,
    pub link: u32,
    pub version: String,
    /// The mods that change the game, by `RoomMod::key`, and what to call them.
    pub mods: Vec<(String, String)>,
    /// How far behind watchers are kept, in seconds.
    pub delay: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToServer {
    /// A player shares a run. With the token `Opened` gave, one whose connection dropped is back.
    Open {
        protocol: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        about: About,
    },
    /// Nobody can join from here on, and watchers who aren't ready are out.
    Start,
    /// The run is over. Watchers can still ask for parts of it.
    End,
    /// The player no longer shares it.
    Close,
    /// The player takes a watcher out.
    Remove { id: u32 },
    /// Someone wants to watch. With the token `Watching` gave, they're back after a dropped connection.
    Watch {
        protocol: u32,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    Ready { ready: bool },
    /// A watcher needs the run again from this place on.
    From { at: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watcher {
    pub id: u32,
    pub name: String,
    pub ready: bool,
    /// False while their connection is down.
    pub here: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromServer {
    Opened { token: String },
    /// For the player: everyone who watches, whenever that changes.
    Watchers { list: Vec<Watcher> },
    /// For the player: this watcher needs the run from here on.
    From { id: u32, at: u64 },
    Watching {
        id: u32,
        token: String,
        about: About,
        ready: bool,
        started: bool,
        ended: bool,
        /// The player's connection is up.
        player: bool,
    },
    Started,
    Ended,
    /// The player's connection dropped, or is back.
    Player { here: bool },
    /// It's over for this connection, which the server closes.
    Error { message: String },
}

/// A part of the run, as the binary messages have it: `u32` who it's for (0: everyone), `u64` where it begins,
/// both little endian, then the run's own bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece<'a> {
    pub to: u32,
    pub at: u64,
    pub bytes: &'a [u8],
}

impl<'a> Piece<'a> {
    pub fn encode(&self) -> Vec<u8> {
        [&self.to.to_le_bytes()[..], &self.at.to_le_bytes(), self.bytes].concat()
    }

    pub fn decode(message: &'a [u8]) -> Option<Self> {
        let (to, rest) = message.split_first_chunk()?;
        let (at, bytes) = rest.split_first_chunk()?;
        let fits = !bytes.is_empty() && bytes.len() <= MAX_PIECE;
        fits.then(|| Self { to: u32::from_le_bytes(*to), at: u64::from_le_bytes(*at), bytes })
    }
}

/// A code as typed, for a run in a room or without one.
pub fn normalize_code(text: &str) -> Option<String> {
    let kept = text.chars().filter(|c| !c.is_whitespace() && *c != '-');
    let code: String = kept.map(|c| c.to_ascii_uppercase()).collect();
    let fits = (crate::CODE_LEN..=MAX_CODE_LEN).contains(&code.len());
    (fits && code.bytes().all(|b| CODE_ALPHABET.contains(&b))).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_and_codes() {
        let piece = Piece { to: 7, at: 1 << 40, bytes: b"run" };
        let message = piece.encode();
        assert_eq!(message.len(), PIECE_HEAD + 3);
        assert_eq!(Piece::decode(&message), Some(piece));
        assert_eq!(Piece::decode(&message[..PIECE_HEAD]), None);
        assert_eq!(Piece::decode(&vec![0; PIECE_HEAD + MAX_PIECE + 1]), None);
        assert_eq!(normalize_code(" kd-rt").as_deref(), Some("KDRT"));
        assert_eq!(normalize_code("KDRTS").as_deref(), Some("KDRTS"));
        assert_eq!(normalize_code("KDR"), None);
        assert_eq!(normalize_code("KDRTSAB"), None);
        assert_eq!(normalize_code("KD0T"), None);
    }
}
