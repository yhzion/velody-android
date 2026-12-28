//! `answer.py` `Voice` and `Lines` (G7): speaks one answer while it is being written. Needs `mind` (G6) and `speak` (G3).

use std::cell::Cell;

use velody_serve::Cancel;

/// Here is what the actions read of it; the rest of the Python's fields come with G7.
#[derive(Debug, Default)]
pub struct Voice {
    /// Characters taken on.
    pub said: Cell<usize>,
    /// With `waits`: nobody else speaks and the first sound is there,
    pub at_hand: Cancel,
    /// and it may begin.
    pub go: Cancel,
}
