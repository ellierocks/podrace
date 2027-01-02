//! What a Podrace launcher and the room server say to each other: one JSON object per WebSocket
//! text message, tagged by `t`.
//!
//! A room holds two players. The first in takes seat 0 and hosts; the second takes seat 1.
//! Either can play on either port.
//! The server only pairs players and passes messages between them: it never sees inputs, which go
//! straight between the two games over their own link.

pub mod live;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Bumped for incompatible protocol changes. A server refuses launchers of another protocol.
pub const PROTOCOL: u32 = 1;

/// What the two games run in co-op, a number for each version of the game: the emulator, its game data
/// (Data/Sys) and what the launcher tells it (podrace/src/game.rs) for the GameCube, and the code that goes
/// into the PC game (pc). Two launchers that send the same `PlayerInfo::link` can run together whatever their
/// versions. Tools/podrace/publish-beta.sh raises one just before a release whose games don't stay the same in
/// a room with the last release's, so leave them alone in other changes.
///
/// Releases up to 1.2.3 had one number for both and send it for either game. Both go on from there and never
/// go down, so no number means something else to one of those.
pub const GC_LINK_COMPAT: u32 = 183;
pub const PC_LINK_COMPAT: u32 = 183;

/// How long a room server holds the seat of a player whose connection dropped mid-run.
pub const SEAT_HOLD_SECS: u64 = 120;

/// Largest message either side accepts, in bytes.
pub const MAX_MESSAGE: usize = 64 * 1024;

/// Maximum serialized Gecko codes INI size accepted in `RoomSettings`.
pub const MAX_CODES_INI: usize = 48 * 1024;
pub const MAX_CODE_NAMES: usize = 64;
pub const MAX_CODE_NAME_CHARS: usize = 80;

/// Most mods a player or a room lists, and the longest text in one's entry.
pub const MAX_MODS: usize = 64;
pub const MAX_MOD_CHARS: usize = 80;
/// Longest `RoomMod::key`, as the room servers pass it on.
pub const MAX_MOD_KEY: usize = 64;

/// Most options a mod has, and the longest id and value of one, in characters.
pub const MAX_MOD_OPTIONS: usize = 32;
pub const MAX_OPTION_ID: usize = 40;
pub const MAX_OPTION_CHARS: usize = 80;

/// Room codes: four letters from an alphabet without look-alikes.
pub const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
pub const CODE_LEN: usize = 4;

/// `PlayerInfo.game` for the Japanese 1.0 PC release of LEGO Star Wars.
pub const PC_JP_1_0: &str = "pc-jp-1.0";

/// Default port of a room server.
pub const DEFAULT_PORT: u16 = 47_800;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerInfo {
    pub name: String,
    /// The launcher's version, shown to the other player.
    pub version: String,
    /// The game this player runs: a GameCube disc ID ("GL5E4F") when read, or `"pc-jp-1.0"` from
    /// the PC page. None from a GameCube launcher that has no disc.
    pub game: Option<String>,
    pub revision: Option<u8>,
    /// GC_LINK_COMPAT or PC_LINK_COMPAT, whichever game this player runs: both must send the same.
    #[serde(default)]
    pub link: u32,
    /// The players can swap ports. False in a PC room. Room servers up to 1.0.0 only pass a swap on if
    /// both players send true.
    #[serde(default)]
    pub player_ports: bool,
    /// Every mod this player's Podrace has that both players of a room run (`RoomMod::key`), on or
    /// not, so a room can say which one is missing. None through a room server that drops it.
    #[serde(default)]
    pub mods: Option<Vec<String>>,
}

/// What a mod's option is set to: a switch, a number, or text, which is also how a choice, a colour and
/// buttons are written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Switch(bool),
    Number(i32),
    Text(String),
}

/// A mod's options that aren't at their defaults, by id.
pub type OptionValues = BTreeMap<String, OptionValue>;

/// The options that a room server passes on. The launchers check them against the mod itself.
pub fn cut_options(options: OptionValues) -> OptionValues {
    let valid = |id: &str| {
        (1..=MAX_OPTION_ID).contains(&id.len())
            && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let fits = |value: &OptionValue| match value {
        OptionValue::Text(text) => text.chars().count() <= MAX_OPTION_CHARS,
        _ => true,
    };
    options.into_iter().filter(|(id, value)| valid(id) && fits(value)).take(MAX_MOD_OPTIONS).collect()
}

/// A mod the host picked for the room.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomMod {
    pub id: String,
    pub name: String,
    pub version: String,
    /// Of its source or file: two builds that say the same version can still differ.
    pub hash: String,
    /// What the host set, for both games. Servers from before `mod_options` in `Joined` drop it.
    #[serde(skip_serializing_if = "OptionValues::is_empty")]
    pub options: OptionValues,
}

impl RoomMod {
    /// Names this build of the mod in `PlayerInfo::mods`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.id, self.hash)
    }
}

/// A `RoomMod::key` a room server passes on.
pub fn valid_mod_key(key: &str) -> bool {
    (1..=MAX_MOD_KEY).contains(&key.len())
        && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-:".contains(&b))
}

/// Host-controlled settings shared by both players in a room.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomSettings {
    /// Pause rollback snapshots/stalls while one LSW1 player is dropped out (ORCA_LINK_PARK).
    pub pause_rollback_on_dropout: bool,
    /// Run next-gen deterministic dual core (YG_DUAL_CORE=1).
    pub dual_core: bool,
    /// Skip disc timing for this room (off by default).
    pub fast_loads: bool,
    /// Host's active Gecko codes in Dolphin INI format (`[Gecko]...[Gecko_Enabled]...`), or None.
    pub codes_ini: Option<String>,
    /// Names of the host's active Gecko codes (shown in the room UI).
    pub code_names: Vec<String>,
    /// The mods that both games run, as the host picked them: every one in a GameCube room, and those
    /// that change the game in a PC room.
    pub mods: Vec<RoomMod>,
}

impl Default for RoomSettings {
    fn default() -> Self {
        Self {
            pause_rollback_on_dropout: true,
            dual_core: false,
            fast_loads: false,
            codes_ini: None,
            code_names: Vec::new(),
            mods: Vec::new(),
        }
    }
}

impl PlayerInfo {
    /// The two launchers run the same co-op: the same number for their game.
    pub fn same_co_op(&self, other: &PlayerInfo) -> bool {
        self.link == other.link
    }

    /// True when this player is in a PC room rather than a GameCube room.
    pub fn is_pc(&self) -> bool {
        self.game.as_deref().is_some_and(|g| g.starts_with("pc-"))
    }

    /// The two players run the same game. One that sends no `game` is a GameCube player without a
    /// disc, who matches another GameCube player, never a PC player.
    pub fn same_game(&self, other: &PlayerInfo) -> bool {
        match (self.game.as_deref(), other.game.as_deref()) {
            (Some(a), Some(b)) => a == b,
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => !self.is_pc() && !other.is_pc(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Opens a new room (`room: None`) or joins one by code.
    Hello {
        protocol: u32,
        room: Option<String>,
        player: PlayerInfo,
        /// Back after a dropped connection: the token `Joined` gave, to take the same seat and id
        /// again while the server holds them (SEAT_HOLD_SECS).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume: Option<String>,
    },
    /// Ready to start with the port assignment shown in the lobby.
    Ready {
        ready: bool,
        #[serde(default)]
        swapped: bool,
    },
    SetPlayerPorts {
        swapped: bool,
    },
    /// The host updates the room's shared co-op settings (dropout pause, dual core, Gecko codes).
    SetRoomSettings {
        settings: RoomSettings,
    },
    /// The host starts the run (both players must be ready). Delay 0 lets each game adapt its delay to
    /// the link; 1-6 holds it there.
    Start {
        delay: u8,
        #[serde(default)]
        swapped: bool,
    },
    /// The run ended on this side (the game closed).
    Ended {
        reason: String,
    },
    /// For the other player's game: its link's signalling.
    Signal {
        data: serde_json::Value,
    },
    /// Small talk in the lobby.
    Chat {
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    /// You are in `room` at `seat`; `id` names you to the other game's link.
    Joined {
        room: String,
        seat: u8,
        id: String,
        #[serde(default)]
        player_ports: bool,
        #[serde(default)]
        room_settings: bool,
        #[serde(default)]
        fast_loads_supported: bool,
        /// The server passes on `RoomMod::options`.
        #[serde(default)]
        mod_options: bool,
        /// Kept by the launcher to take this seat back after a dropped connection (`Hello::resume`).
        /// None from servers before Podrace 0.7.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume: Option<String>,
    },
    /// The other player is here (also sent on joining a room with someone in it).
    Peer {
        seat: u8,
        id: String,
        player: PlayerInfo,
    },
    /// The other player left.
    PeerLeft,
    /// The other player's connection dropped mid-run; the server holds their seat for
    /// SEAT_HOLD_SECS, then sends `PeerLeft` unless they're back (`PeerBack`).
    PeerAway,
    PeerBack,
    /// A new port assignment; both players must ready up again.
    PlayerPorts {
        swapped: bool,
    },
    /// The host's shared room settings; both players must ready up again when they change.
    RoomSettings {
        settings: RoomSettings,
    },
    PeerReady {
        ready: bool,
    },
    /// Both games start now, with this input delay (0: adaptive) and a fresh run id (bound into the
    /// link keys).
    Start {
        delay: u8,
        run: String,
        #[serde(default)]
        swapped: bool,
        #[serde(default)]
        fast_loads: bool,
    },
    PeerEnded {
        reason: String,
    },
    Signal {
        data: serde_json::Value,
    },
    Chat {
        text: String,
    },
    Error {
        message: String,
    },
}

/// A room code as typed: upper case, spaces and dashes dropped; None unless it is a valid code.
pub fn normalize_code(text: &str) -> Option<String> {
    let code: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == CODE_LEN && code.bytes().all(|b| CODE_ALPHABET.contains(&b))).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(normalize_code(" ab-cd ").as_deref(), Some("ABCD"));
        assert_eq!(normalize_code("ABC"), None);
        assert_eq!(normalize_code("AB0D"), None);
        assert_eq!(normalize_code("ABID"), None);
    }

    #[test]
    fn co_op() {
        // As 1.0.0 sends it, with the fields that are gone since.
        let player = |version: &str, link: u32| -> PlayerInfo {
            serde_json::from_value(serde_json::json!({
                "name": "x", "version": version, "game": "GL5E4F", "revision": 0, "codes": "1:0f", "link": link,
                "player_ports": true, "room_settings": true, "mods": ["nametags:00"],
            }))
            .unwrap()
        };
        // Releases with one number play together; another number doesn't.
        assert!(player("1.0.0", 167).same_co_op(&player("1.0.1", 167)));
        assert!(!player("1.0.0", 167).same_co_op(&player("1.1.0", 168)));
        assert!(player("1.0.0", 167).player_ports);
        let settings = r#"{"dual_core":true,"spectator":false,"nametags":true,"baby_menu":false,"mods":[]}"#;
        let settings: RoomSettings = serde_json::from_str(settings).unwrap();
        assert_eq!(settings, RoomSettings { dual_core: true, ..Default::default() });
    }

    #[test]
    fn room_mods() {
        let module = RoomMod { id: "baby-menu".into(), hash: "0011223344556677".into(), ..Default::default() };
        assert_eq!(module.key(), "baby-menu:0011223344556677");
        assert!(valid_mod_key(&module.key()));
        for bad in ["", "Baby", "caf\u{e9}:00", &"a".repeat(MAX_MOD_KEY + 1)] {
            assert!(!valid_mod_key(bad), "{bad}");
        }
        // Without options it reads as it did before there were any.
        assert!(!serde_json::to_string(&module).unwrap().contains("options"));
        let text = r##"{"id":"a","options":{"on":true,"size":-5,"tint":"#ffd200"}}"##;
        let set: RoomMod = serde_json::from_str(text).unwrap();
        assert_eq!(set.options["on"], OptionValue::Switch(true));
        assert_eq!(set.options["size"], OptionValue::Number(-5));
        assert_eq!(cut_options(set.options.clone()), set.options);
        let text = |n| OptionValue::Text("é".repeat(n));
        let odd = [("Bad id".to_string(), text(1)), ("long".into(), text(MAX_OPTION_CHARS + 1)), ("ok".into(), text(MAX_OPTION_CHARS))];
        assert_eq!(cut_options(odd.into()).into_keys().collect::<Vec<_>>(), ["ok"]);
        let many = (0..99).map(|i| (format!("o{i}"), OptionValue::Switch(true))).collect();
        assert_eq!(cut_options(many).len(), MAX_MOD_OPTIONS);
    }

    #[test]
    fn games() {
        let player = |game: Option<&str>| PlayerInfo {
            name: "x".into(),
            version: "0.7.0".into(),
            game: game.map(str::to_string),
            revision: None,
            link: if game.is_some_and(|g| g.starts_with("pc-")) { PC_LINK_COMPAT } else { GC_LINK_COMPAT },
            player_ports: false,
            mods: None,
        };
        let gc = player(Some("GL5E4F"));
        let gc_pal = player(Some("GL5P4F"));
        let pc = player(Some(PC_JP_1_0));
        let no_disc = player(None);

        assert!(!gc.is_pc());
        assert!(!no_disc.is_pc());
        assert!(pc.is_pc());

        assert!(gc.same_game(&gc));
        assert!(pc.same_game(&pc));
        assert!(!gc.same_game(&pc));
        assert!(!pc.same_game(&gc));
        assert!(!gc.same_game(&gc_pal));
        // Without a disc it's a GameCube player: compatible with GC, never PC.
        assert!(gc.same_game(&no_disc));
        assert!(no_disc.same_game(&gc));
        assert!(no_disc.same_game(&no_disc));
        assert!(!pc.same_game(&no_disc));
        assert!(!no_disc.same_game(&pc));
    }

    #[test]
    fn tags() {
        let old_ready = r#"{"t":"ready","ready":true}"#;
        let msg = ClientMsg::Ready {
            ready: true,
            swapped: false,
        };
        assert_eq!(serde_json::from_str::<ClientMsg>(old_ready).unwrap(), msg);
        assert_eq!(
            serde_json::to_string(&msg).unwrap(),
            r#"{"t":"ready","ready":true,"swapped":false}"#
        );
        let back: ServerMsg = serde_json::from_str(r#"{"t":"peer_left"}"#).unwrap();
        assert_eq!(back, ServerMsg::PeerLeft);
        // A hello without a token reads as before, and doesn't send one.
        let hello = r#"{"t":"hello","protocol":1,"room":null,"player":{"name":"x","version":"0.7.0","game":null,"revision":null}}"#;
        let ClientMsg::Hello { resume, .. } = serde_json::from_str::<ClientMsg>(hello).unwrap()
        else {
            panic!("not a hello");
        };
        assert_eq!(resume, None);
        let joined: ServerMsg = serde_json::from_str(
            r#"{"t":"joined","room":"ABCD","seat":1,"id":"0","resume":"tok"}"#,
        )
        .unwrap();
        assert!(matches!(joined, ServerMsg::Joined { resume: Some(t), .. } if t == "tok"));
        assert_eq!(
            serde_json::from_str::<ServerMsg>(r#"{"t":"peer_away"}"#).unwrap(),
            ServerMsg::PeerAway
        );
    }
}
