//! G18, conversation support (`support.py`). Needs `haru` (G2), B3 and O3, and calls `unheard` (G4).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

/// So long after the last line somebody talks here.
const TALKING_S: f64 = 90.0;

/// Conversation support for one phone. Here is what others read of it; the rest comes with G18.
#[derive(Debug, Default)]
pub struct Support {
    pub on: Cell<bool>,
    /// The newest last: when, what kind, what was said.
    pub lines: RefCell<VecDeque<(f64, String, String)>>,
}

impl Support {
    /// Whether somebody talks here: a new version can wait. `now` is `time.time()`.
    #[must_use]
    pub fn busy(&self, now: f64) -> bool {
        self.on.get() && self.lines.borrow().back().is_some_and(|(at, _, _)| now - at < TALKING_S)
    }
}
