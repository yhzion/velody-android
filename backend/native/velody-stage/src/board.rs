//! S1, the board of a screen and its pages: `director.py` `_chosen`, `screen_model`, `cards_model`, `song_model`, `store`,
//! `present`, and of `Session` `send`, the watchers, the question, `tell`, `arrive`, `world`, `outside`, the sky, `record`,
//! `settle`, `leave`, `clear` and `rest`. (`session` and `Session.__init__` stand in `state.rs`.)

/// What the board alone keeps of a screen: `seqs`, `line`, `rest_region`, `rec` and `t0`.
#[derive(Default)]
pub(crate) struct PerScreen {}
