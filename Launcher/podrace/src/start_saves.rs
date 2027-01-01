// SPDX-License-Identifier: GPL-2.0-or-later
//! What a run starts from: the player's own saves, a new memory card, or the save that Free Play and Minikit Rush
//! runs start from. Those come with Podrace, one for each version of the game, as speedrun.com has them
//! (https://www.speedrun.com/lsw/resources). Every run starts from them as they are.
//!
//! What the game saves in such a run is kept apart from the player's own saves, which are never written over. If the
//! game closes, they can continue the last one. That counts for one run, and the next starts from the save again.

use serde::{Deserialize, Serialize};

use crate::gc_saves::Card;
use crate::pc_saves::Saves;
use crate::RoomMode;

const FREE_PLAY: &str = "Free Play and Minikit Rush";
const FREE_PLAY_GC: &[u8] = include_bytes!("../assets/saves/free-play.gci");
/// The game shows it in this slot.
const FREE_PLAY_PC: [(&str, &[u8]); 2] = [
    ("lsw_5/LSW.BIN", include_bytes!("../assets/saves/lsw_5/LSW.BIN")),
    ("lsw_5/CODE.BIN", include_bytes!("../assets/saves/lsw_5/CODE.BIN")),
];

/// Where what the game saves in a run is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Own,
    /// With the last run from the Free Play save.
    Run,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStart {
    #[default]
    Own,
    /// GameCube: a new memory card.
    Blank,
    FreePlay,
    /// From what the game saved in the last run that started from the Free Play save. Never in the settings: it's for
    /// one run (`App::continues`).
    LastRun,
}

impl RunStart {
    /// Those to pick from.
    pub fn all(game: RoomMode) -> &'static [Self] {
        if game == RoomMode::Pc { &[Self::Own, Self::FreePlay] } else { &[Self::Own, Self::Blank, Self::FreePlay] }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Own => "My saves",
            Self::Blank => "New memory card",
            Self::FreePlay => FREE_PLAY,
            Self::LastRun => "the last Free Play run",
        }
    }

    /// What a replay names the save. Empty for the player's own and a new card.
    pub fn save(self) -> &'static str {
        match self {
            Self::FreePlay => FREE_PLAY,
            Self::LastRun => "Continued Free Play",
            Self::Own | Self::Blank => "",
        }
    }
}

pub fn free_play_card() -> Card {
    Card::new(FREE_PLAY_GC.to_vec()).expect("a whole save")
}

pub fn free_play_slots() -> Saves {
    FREE_PLAY_PC.map(|(name, bytes)| (name.to_string(), bytes.to_vec())).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saves_that_come_with_podrace_are_whole() {
        assert!(!free_play_card().is_blank());
        let slots = free_play_slots();
        assert!(crate::pc_saves::valid(&slots));
        // The game refuses one whose last word isn't the sum of the others.
        let words: Vec<u32> =
            slots["lsw_5/LSW.BIN"].chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
        let (sum, words) = words.split_last().unwrap();
        assert_eq!(words.iter().fold(0, |a: u32, b| a.wrapping_add(*b)), *sum);
    }
}
