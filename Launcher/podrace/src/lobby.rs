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
    pub(crate) swapped: bool,
    pub(crate) room_settings: RoomSettings,
    pub(crate) fast_loads: bool,
    pub(crate) chat: String,
    /// The room server went away mid-run: the run carries on over its own link.
    pub(crate) offline: bool,
    /// The room server's addresses, to come back to.
    pub(crate) urls: Vec<String>,
    /// The server's token for this seat (`Hello::resume`), once it has let us in.
    pub(crate) resume: Option<String>,
    /// Offline mid-run: when to try the room server again, and until when it holds the seat.
    pub(crate) reconnect: Option<Reconnect>,
    /// The game's signals while offline, sent once back (the link may need them to rebuild).
    pub(crate) held_signals: Vec<serde_json::Value>,
    /// Why our run ended while offline, for the partner once we're back.
    pub(crate) held_end: Option<String>,
    /// The host's seat was given up mid-run: leave the room once the run ends.
    pub(crate) host_gone: bool,
    /// PC: both seats use the exact snapshot sent just before Start.
    pub(crate) host_saves: Option<pc_saves::Saves>,
    /// GameCube: the memory card that both games start with, as the host sent it just before Start.
    pub(crate) host_card: Option<gc_saves::Card>,
    /// Where what the game saves goes, if this player hosts and it's kept.
    pub(crate) card_kept: Option<start_saves::Kept>,
    /// The guest's: what the host's runs start from, as the host last said.
    pub(crate) host_start: start_saves::RunStart,
    /// Protect pc-link from another launcher until we leave the room.
    pub(crate) _pc_lock: Option<std::fs::File>,
    /// The partner lost the room server, which holds their seat.
    pub(crate) peer_away: bool,
    /// Back in the room: when the partner counts as gone if the server hasn't said that they're here. Servers up
    /// to 1.0.1 don't say that they left.
    pub(crate) peer_by: Option<std::time::Instant>,
    /// PC: a player reset the run (Ctrl+Shift+R), so both launchers ready up again once their
    /// game has closed and the host starts the next run.
    pub(crate) restart: bool,
    /// When a restart that waits for the partner is given up.
    pub(crate) restart_until: Option<std::time::Instant>,
    /// PC: when the last run began, and whether the next one goes on from its reset.
    pub(crate) session: u64,
    pub(crate) same_session: bool,
    /// When the last run with the partner who is here closed. A reset only counts for a run that is
    /// open or has just closed: a room that isn't playing never starts because the other launcher said so.
    pub(crate) run_over: Option<std::time::Instant>,
    /// The server's id of the partner in the run that is open or was the last, until they leave. Only the two
    /// who were in a run go on from its reset: someone who takes the seat while the game closes doesn't.
    pub(crate) run_with: Option<String>,
    /// The host has asked the server to start and it hasn't answered yet.
    pub(crate) starting: bool,
    /// PC: what the partner was last told about our mods (`tell_mods`).
    pub(crate) told_mods: Option<serde_json::Value>,
}

impl Lobby {
    /// The partner here is the one from the run that is open or was the last.
    pub(crate) fn has_run_partner(&self) -> bool {
        self.peer.as_ref().is_some_and(|peer| self.run_with.as_deref() == Some(peer.id.as_str()))
    }

    /// The partner of the last run is gone, and with them what a reset of it had set going.
    pub(crate) fn run_partner_left(&mut self) {
        self.stop_restart();
        (self.run_over, self.run_with) = (None, None);
        (self.peer_away, self.peer_by) = (false, None);
    }

    /// The next run doesn't start by itself any more, and is a new one.
    pub(crate) fn stop_restart(&mut self) {
        (self.restart, self.same_session, self.restart_until) = (false, false, None);
    }

    /// Our run is over: tells the partner, or keeps it until the room server is back.
    pub(crate) fn run_ended(&mut self, reason: &str) {
        if self.offline {
            self.held_signals.clear();
            self.held_end = Some(reason.into());
        } else {
            self.room.send(ClientMsg::Ended { reason: reason.into() });
        }
    }
}

/// How long after a run's game closed the other player's reset still starts the next one: their message
/// and the game closing can arrive in either order.
pub(crate) const RESET_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a restart waits for the partner. Their game can take 30 seconds to notice that ours is gone, and
/// their launcher some more to get back to the room server.
pub(crate) const RESTART_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// How long the room server gets to say that the partner is there.
pub(crate) const PEER_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Signals kept for a game that hasn't started yet. The room server holds at most 64 for a player who is away.
pub(crate) const MAX_PENDING_SIGNALS: usize = 256;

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

pub(crate) fn compatible_players(mine: &PlayerInfo, peer: &PlayerInfo) -> Result<(), String> {
    // Each game has its own number, so between two games it says nothing.
    if peer.is_pc() == mine.is_pc() && !peer.same_co_op(mine) {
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
    Ok(())
}
