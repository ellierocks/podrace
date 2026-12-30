//! The mods each game has, and which of them a run or a room uses.

use crate::*;

impl App {
    pub(crate) fn mods(&self, game: RoomMode) -> &ModList {
        match game {
            RoomMode::GameCube => &self.gc_mods,
            RoomMode::Pc => &self.pc_mods,
        }
    }

    pub(crate) fn mods_mut(&mut self, game: RoomMode) -> &mut ModList {
        match game {
            RoomMode::GameCube => &mut self.gc_mods,
            RoomMode::Pc => &mut self.pc_mods,
        }
    }

    /// Reads this game's mods again: someone writing one rebuilds them while Podrace is open.
    pub(crate) fn load_mods(&mut self, game: RoomMode) {
        let (found, broken) = match game {
            RoomMode::GameCube => {
                let (all, broken) = gc_mods::list(&self.settings, &self.dirs.data);
                (Ok(all), broken)
            }
            RoomMode::Pc => {
                let (added, broken) = mod_files::list(game, &self.dirs.data);
                (mods::all(added), broken)
            }
        };
        let list = self.mods_mut(game);
        (list.found, list.broken) = (Some(found), broken);
    }

    pub(crate) fn mod_list(&self, game: RoomMode) -> &[mods::Mod] {
        match &self.mods(game).found {
            Some(Ok(mods)) => mods,
            _ => &[],
        }
    }

    /// This mod with its options as this player set them.
    pub(crate) fn with_options(&self, game: RoomMode, module: &mods::Mod) -> mods::Mod {
        let set = self.settings.mod_options(game).get(&module.id);
        mods::Mod { set: set.map(|set| module.options.changed(set)).unwrap_or_default(), ..module.clone() }
    }

    /// The mods this player turned on. With none on, it doesn't matter whether the list can be read.
    pub(crate) fn picked_mods(&self, game: RoomMode) -> Result<Vec<mods::Mod>, String> {
        let on = self.settings.mods(game);
        match &self.mods(game).found {
            Some(Err(why)) if !on.is_empty() => Err(why.clone()),
            _ => {
                let mods: Vec<_> = mods::pick(self.mod_list(game), on)?
                    .iter()
                    .map(|m| self.with_options(game, m))
                    .collect();
                mods::options_fit(game, &mods)?;
                Ok(mods)
            }
        }
    }

    /// The mods a room runs in both games and those only this player sees, or why it can't start.
    pub(crate) fn room_mods(
        &self,
        peer: &PlayerInfo,
    ) -> Result<(Vec<mods::Mod>, Vec<mods::Mod>), String> {
        let Some(lobby) = &self.lobby else { return Ok(Default::default()) };
        let game = lobby.mode;
        // None of what a GameCube guest has on runs here, so it doesn't matter if they have it.
        let picked = match game {
            RoomMode::GameCube if lobby.seat != 0 => Vec::new(),
            _ => self.picked_mods(game)?,
        };
        let (mine, looks): (Vec<_>, Vec<_>) = picked.into_iter().partition(|m| m.shared(game));
        if !lobby.room_settings_sync {
            return match mine.first().filter(|_| lobby.seat == 0) {
                Some(m) => Err(format!(
                    "This room server is too old for mods. Turn off {} to play here.",
                    m.name
                )),
                None => Ok((Vec::new(), looks)),
            };
        }
        if lobby.seat == 0 && !lobby.mod_options_supported {
            if let Some(m) = mine.iter().find(|m| !m.set.is_empty()) {
                return Err(format!(
                    "This room server is too old to pass on a mod's options. Reset those of {} to their defaults to play here.",
                    m.name
                ));
            }
        }
        let shared = mods::for_room(game, self.mod_list(game), &lobby.room_settings, peer)?;
        Ok((shared, looks))
    }

    /// Tells the partner which mods change only what we see and which others we have, once they are
    /// here and whenever it changes. Both ready up after that, so both replays have the same list.
    pub(crate) fn tell_mods(&mut self) {
        let Some(game) = self.lobby.as_ref().map(|l| l.mode) else { return };
        let looks: Vec<_> = self
            .picked_mods(game)
            .unwrap_or_default()
            .into_iter()
            .filter(|m| !m.shared(game))
            .collect();
        let message = mods::to_message(game, &looks, self.mod_list(game));
        let Some(lobby) = &mut self.lobby else { return };
        // An older Podrace would hand the message to its game.
        let knows = lobby.peer.as_ref().is_some_and(|p| p.player.mods.is_some());
        let told = lobby.told_mods.as_ref() == Some(&message);
        if self.run.is_some() || !knows || told {
            return;
        }
        if lobby.ready {
            lobby.ready = false;
            lobby.room.send(ClientMsg::Ready { ready: false, swapped: lobby.swapped });
        }
        lobby.room.send(ClientMsg::Signal { data: message.clone() });
        lobby.told_mods = Some(message);
    }
}
