//! G17, changes of the app as he decides them (`actions.py`: the `_dev` methods and the rest of the class that no
//! other slice names; `coordinator.py`). Needs G12, `dev::loop` (G23) and `dev::merge` (G24).

use std::collections::{HashMap, HashSet};

use velody_serve::{Task, Turnstile};

/// Of `Actions`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    pub watch: Option<Task>,
    /// Told, or waiting for the phone to be back.
    pub announced: HashSet<(String, String)>,
    /// He hears of these right now.
    pub telling: HashSet<String>,
    /// What he has agreed to, and the changes that are closed with it.
    pub applying: HashMap<String, Vec<String>>,
    /// One new wish at a time is sorted into the list of changes.
    pub order: Turnstile,
    /// The undecided ones that have been compared with each other.
    pub twinned: HashSet<String>,
}
