//! What the next run starts from (start_saves.rs, gc_saves.rs).

use crate::start_saves::RunStart;
use crate::*;

impl App {
    /// As this player set it. In a room the host's counts (`next_start`).
    pub(crate) fn my_start(&self, game: RoomMode) -> RunStart {
        if game == RoomMode::Pc { self.settings.pc_start } else { self.settings.gc_start }
    }

    /// What the next run here starts from, whoever picked it.
    pub(crate) fn next_start(&self, game: RoomMode) -> RunStart {
        match &self.lobby {
            Some(lobby) if lobby.seat != 0 => lobby.host_start,
            _ => self.my_start(game),
        }
    }

    /// The memory card for a run of this player's, and whether what the game saves is kept on it.
    pub(crate) fn my_card(&self) -> Result<(gc_saves::Card, bool), String> {
        match self.settings.gc_start {
            RunStart::Own => gc_saves::own(&self.dirs.data)
                .map(|card| (card, true))
                .map_err(|e| format!("Couldn't read your memory card: {e}")),
            RunStart::Blank => Ok((gc_saves::Card::default(), false)),
            RunStart::FreePlay => Ok((start_saves::free_play_card(), false)),
        }
    }

    /// After a GameCube run that this player's memory card was in.
    pub(crate) fn keep_card(&mut self) {
        if let Err(e) = gc_saves::keep(&self.dirs.data) {
            self.notice = Some(format!("Couldn't keep what the game saved: {e}."));
        }
    }
}
