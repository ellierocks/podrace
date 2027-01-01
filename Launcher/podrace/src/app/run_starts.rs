//! What the next run starts from (start_saves.rs, gc_saves.rs).

use crate::start_saves::{Kept, RunStart};
use crate::*;

impl App {
    /// As this player set it. In a room the host's counts (`next_start`).
    pub(crate) fn my_start(&self, game: RoomMode) -> RunStart {
        let start = if game == RoomMode::Pc { self.settings.pc_start } else { self.settings.gc_start };
        if start == RunStart::FreePlay && self.continues && self.has_last_run(game) { RunStart::LastRun } else { start }
    }

    /// What the next run here starts from, whoever picked it.
    pub(crate) fn next_start(&self, game: RoomMode) -> RunStart {
        match &self.lobby {
            Some(lobby) if lobby.seat != 0 => lobby.host_start,
            _ => self.my_start(game),
        }
    }

    /// A run has started. The one after a continued run starts from the Free Play save again. Both players note that
    /// by themselves, so that it isn't a change the guest has to ready up for when a reset starts the next run.
    pub(crate) fn start_used(&mut self) {
        self.continues = false;
        if let Some(lobby) = self.lobby.as_mut().filter(|l| l.host_start == RunStart::LastRun) {
            lobby.host_start = RunStart::FreePlay;
        }
    }

    /// The memory card for a run of this player's, and where what the game saves on it goes.
    pub(crate) fn my_card(&self) -> Result<(gc_saves::Card, Option<Kept>), String> {
        let data = &self.dirs.data;
        // First what's left from a run that Podrace didn't see the end of.
        gc_saves::keep(data).map_err(|e| format!("Couldn't keep what the last run saved: {e}"))?;
        let read = |kept| gc_saves::read(data, kept).map_err(|e| format!("Couldn't read your memory card: {e}"));
        match self.my_start(RoomMode::GameCube) {
            RunStart::Own => Ok((read(Kept::Own)?, Some(Kept::Own))),
            RunStart::Blank => Ok((gc_saves::Card::default(), None)),
            RunStart::FreePlay => Ok((start_saves::free_play_card(), Some(Kept::Run))),
            RunStart::LastRun => Ok((read(Kept::Run)?, Some(Kept::Run))),
        }
    }

    /// PC: the story slots for a run of this player's. None for their own.
    pub(crate) fn my_slots(&self) -> Result<Option<pc_saves::Saves>, String> {
        let start = self.my_start(RoomMode::Pc);
        if matches!(start, RunStart::Own | RunStart::Blank) {
            return Ok(None);
        }
        // Even if this run starts afresh: it first keeps what's left from one that Podrace didn't see the end of.
        let last = pc_saves::last_run(&self.dirs.data)
            .map_err(|e| format!("Couldn't read the saves of your last Free Play run: {e}"))?;
        if start == RunStart::FreePlay {
            return Ok(Some(start_saves::free_play_slots()));
        }
        last.map(Some).ok_or_else(|| "Your last Free Play run has no saves to continue from.".into())
    }

    /// The game saved in a run from the Free Play save, so there is one to continue.
    pub(crate) fn has_last_run(&self, game: RoomMode) -> bool {
        if game == RoomMode::Pc { pc_saves::has_last_run(&self.dirs.data) } else { gc_saves::has_last_run(&self.dirs.data) }
    }

    /// After a GameCube run that this player's saves were in.
    pub(crate) fn keep_card(&mut self) {
        if let Err(e) = gc_saves::keep(&self.dirs.data) {
            self.notice = Some(format!("Couldn't keep what the game saved: {e}."));
        }
    }
}
