//! What the next run starts from (start_saves.rs, gc_saves.rs).

use crate::start_saves::{Kept, RunStart};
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

    /// The memory card for a run of this player's, and where what the game saves on it goes.
    pub(crate) fn my_card(&self) -> Result<(gc_saves::Card, Option<Kept>), String> {
        // Even if it isn't this run's, so that a run Podrace didn't see the end of is kept first.
        let mine = gc_saves::mine(&self.dirs.data);
        match self.settings.gc_start {
            RunStart::Own => mine
                .map(|(card, kept)| (card, Some(kept)))
                .map_err(|e| format!("Couldn't read your memory card: {e}")),
            RunStart::Blank => Ok((gc_saves::Card::default(), None)),
            RunStart::FreePlay => Ok((start_saves::free_play_card(), Some(Kept::Run))),
        }
    }

    /// My saves goes on from the last run that started from the Free Play save.
    pub(crate) fn goes_on(&self, game: RoomMode) -> bool {
        if game == RoomMode::Pc { pc_saves::has_run(&self.dirs.data) } else { gc_saves::has_run(&self.dirs.data) }
    }

    /// My saves is the player's own again.
    pub(crate) fn leave_free_play(&mut self, game: RoomMode) {
        let data = &self.dirs.data;
        let left = if game == RoomMode::Pc { pc_saves::leave_run(data) } else { gc_saves::leave_run(data) };
        if let Err(e) = left {
            self.error = Some(format!("Couldn't put your Free Play run's saves aside: {e}"));
        }
    }

    /// After a GameCube run that this player's saves were in.
    pub(crate) fn keep_card(&mut self) {
        if let Err(e) = gc_saves::keep(&self.dirs.data) {
            self.notice = Some(format!("Couldn't keep what the game saved: {e}."));
        }
    }
}
