//! G26, tabs observed: reading the logs (`rex_observer.py`). Needs O3.

use std::rc::Rc;

use velody_serve::{Stop, not_yet};

use crate::gateway::Core;
use crate::observer::RexObserver;

impl RexObserver {
    /// Begins to observe, every `every_s` seconds, in a thread of its own.
    ///
    /// # Errors
    /// When its store cannot be opened.
    pub fn start(_core: &Rc<Core>, _every_s: f64) -> Result<Rc<Self>, Stop> {
        not_yet("G26", "RexObserver.__init__")
    }
}
