//! A room that this player is in, and whether the two players can run together.

use crate::*;

pub(crate) struct Peer {
    pub(crate) seat: u8,
    pub(crate) id: String,
    pub(crate) player: PlayerInfo,
    pub(crate) ready: bool,
    /// PC: the mods that change only what this player sees. A GameCube room has none.
    pub(crate) looks: Vec<mods::Used>,
}

pub(crate) struct Lobby {
    pub(crate) mode: RoomMode,
    pub(crate) room: net::Room,
    pub(crate) code: Option<String>,
    pub(crate) seat: u8,
    pub(crate) id: String,
    pub(crate) peer: Option<Peer>,
    pub(crate) ready: bool,
    pub(crate) player_ports: bool,
    pub(crate) swapped: bool,
    pub(crate) room_settings_sync: bool,
    pub(crate) fast_loads_supported: bool,
    /// The server passes on what the host set in its mods' options.
    pub(crate) mod_options_supported: bool,
    pub(crate) room_settings: RoomSettings,
    pub(crate) fast_loads: bool,
    pub(crate) chat: String,
    /// The room server went away mid-run: the run carries on over its own link.
    pub(crate) offline: bool,
    /// The room server's addresses, to come back to.
    pub(crate) urls: Vec<String>,
    /// The server's token for this seat (`Hello::resume`); None from servers before 0.7.
    pub(crate) resume: Option<String>,
    /// Offline mid-run: when to try the room server again, and until when it holds the seat.
    pub(crate) reconnect: Option<Reconnect>,
    /// The game's signals while offline, sent once back (the link may need them to rebuild).
    pub(crate) held_signals: Vec<serde_json::Value>,
    /// The host's seat was given up mid-run: leave the room once the run ends.
    pub(crate) host_gone: bool,
    /// PC: both seats use the exact snapshot sent just before Start.
    pub(crate) host_saves: Option<pc_saves::Saves>,
    /// Protect pc-link from another launcher until we leave the room.
    pub(crate) _pc_lock: Option<std::fs::File>,
    /// PC: a player reset the run (Ctrl+Shift+R), so both launchers ready up again once their
    /// game has closed and the host starts the next run.
    pub(crate) restart: bool,
    /// PC: when the last run began, and whether the next one goes on from its reset.
    pub(crate) session: u64,
    pub(crate) same_session: bool,
    /// The host has asked the server to start and it hasn't answered yet.
    pub(crate) starting: bool,
    /// PC: what the partner was last told about our mods (`tell_mods`).
    pub(crate) told_mods: Option<serde_json::Value>,
}

pub(crate) struct Reconnect {
    pub(crate) attempt: u32,
    pub(crate) at: std::time::Instant,
    pub(crate) until: std::time::Instant,
}

/// Signals kept while offline; the link offers again on its own after that.
pub(crate) const MAX_HELD_SIGNALS: usize = 64;

impl Reconnect {
    pub(crate) fn first() -> Self {
        let now = std::time::Instant::now();
        Self {
            attempt: 0,
            at: now + std::time::Duration::from_secs(1),
            until: now + std::time::Duration::from_secs(podrace_proto::SEAT_HOLD_SECS),
        }
    }

    /// The next try after a failed one: 2 seconds on, then 4, then every 5 while the seat is held.
    pub(crate) fn next(&self) -> Option<Self> {
        let attempt = self.attempt + 1;
        let wait = std::time::Duration::from_secs(match attempt {
            1 => 2,
            2 => 4,
            _ => 5,
        });
        let at = std::time::Instant::now() + wait;
        (at < self.until).then_some(Self {
            attempt,
            at,
            until: self.until,
        })
    }
}

pub(crate) fn compatible_players(
    mine: &PlayerInfo,
    peer: &PlayerInfo,
    room_settings_sync: bool,
) -> Result<(), String> {
    if !peer.same_co_op(mine) {
        return Err(format!(
            "{} runs Podrace {}, you run {}: the two can't run together. Update to the newest release.",
            peer.name, peer.version, mine.version
        ));
    }
    if mine.is_pc() {
        if peer.game.as_deref() != Some(podrace_proto::PC_JP_1_0) {
            return Err(if peer.is_pc() {
                format!(
                    "{} is running a different PC build ({}) than yours ({}).",
                    peer.name,
                    peer.game.as_deref().unwrap_or("unknown"),
                    podrace_proto::PC_JP_1_0
                )
            } else {
                format!(
                    "{} is playing the GameCube version, not the PC version. Both players must use the same version.",
                    peer.name
                )
            });
        }
        return Ok(());
    }
    if peer.is_pc() {
        return Err(format!(
            "{} is playing the PC version, not the GameCube version. Both players must use the same version.",
            peer.name
        ));
    }
    if peer.game.as_deref() != Some(disc::LSW1) {
        return Err(format!("{}'s disc isn't LEGO Star Wars (USA).", peer.name));
    }
    if peer.revision != mine.revision {
        return Err(format!(
            "{} has disc revision {}, you have {}.",
            peer.name,
            peer.revision.unwrap_or(0),
            mine.revision.unwrap_or(0)
        ));
    }
    // When the room server and both launchers support host-authoritative room settings, the
    // host's Gecko codes apply automatically for the guest.
    if !(room_settings_sync && peer.room_settings) && peer.codes != mine.codes {
        let count = |c: &Option<String>| match c {
            None => "no codes".to_string(),
            Some(c) => match c.split(':').next() {
                Some("1") => "1 code".to_string(),
                Some(n) => format!("{n} codes"),
                None => "codes".to_string(),
            },
        };
        return Err(format!(
            "Your Gecko codes differ: {} has {} on, you have {}. Turn on the same codes \
             on the Mods page, or the games would play differently.",
            peer.name,
            count(&peer.codes),
            count(&mine.codes)
        ));
    }
    Ok(())
}
