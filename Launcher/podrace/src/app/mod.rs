//! What the launcher does, by subject: `App` itself is in `state`, and what it does about each event in `events`.

mod events;
mod filming;
mod gc_runs;
mod mod_picks;
mod pc_runs;
mod playback;
mod replay_files;
mod rooms;
mod run_starts;
mod state;
mod update;
mod watching;

pub(crate) use filming::*;
pub(crate) use state::*;
pub(crate) use update::*;
