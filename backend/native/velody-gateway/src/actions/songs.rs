//! G15, songs made ready (`actions.py`): `stop_music`, `silence`, `curate`, `album`, `_which_album`, `_recordings`,
//! `_search`, `_likely`, `_fetch_early`, `_read_picks`, `_uploads`, `_found`, `_fill`, `_all_found`,
//! `_forget_unfound`, `sound`, `ready`, `_prepare`, `_look_for_words`, `_with_recording`, `_at_hand`, `_perform`,
//! `_stage_ahead`, `_forget_unplayed`, `with_words`, `get_ready`. Needs G8, O9 and O10.

use std::collections::HashMap;

use velody_serve::Task;

use crate::actions::SongReady;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// What is being fetched, by track.
    pub sounds: HashMap<String, SongReady>,
    /// The lyrics that are still looked for, by track.
    pub words: HashMap<String, Task>,
    /// Searches for the songs that follow a named one.
    pub filling: Vec<Task>,
}
