//! G9, a turn of his and its facts (`actions.py`): `on_user_text`, `_handle`, `corrects`, `_changes_nothing`,
//! `take_back`, `begin`, `aside`, `on_hand`, `jobs_in_view`, `place`, `speaks`, `speak_to`, `alone`, `find`,
//! `find_weather`, `reads_diary`, `find_schedule`, `sky`, `announce`. Needs G8 and `answer` (G7), which need it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::actions::Sky;
use crate::answer::Turn;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// The weather asked for, by place and name, and when.
    pub skies: HashMap<(String, String, String), (f64, Sky)>,
}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Default)]
pub struct Context {
    /// The requests answered lately, to be done again when he corrects a word of one.
    pub answered: Vec<Rc<RefCell<Turn>>>,
    /// The place last named: the fix it was asked for, and its name.
    pub place: Option<(String, String)>,
}
