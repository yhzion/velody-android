//! G10, look-ups, archive, podcasts and songs found (`actions.py`): `teach`, `keep_lesson`, `offer_lesson`,
//! `on_lesson`, `find_out`, `find_tabs`, `find_memories`, `look_in_archive`, `find_archive`, `find_songs`,
//! `look_up_chart`, `check`, `check_archive`, `_making_podcast`, `_set_asked`, `_keep_state`, `_save_later`,
//! `_hand_in`, `air`. Needs G8, O1 and O9.

/// Of `Actions`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// `state.json` could not be written and is still to be.
    pub unsaved: bool,
}
