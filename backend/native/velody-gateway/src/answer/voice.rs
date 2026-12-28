//! `answer.py` `Voice` and `Lines` (G7): speaks one answer while it is being written. Needs `mind` (G6) and `speak` (G3).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use velody_serve::{Cancel, Stop, not_yet};

use crate::actions::ActionsRef;
use crate::passed::VoiceHow;
use crate::phone::PhoneRef;

/// Here is what the actions read of it; the rest of the Python's fields come with G7.
#[derive(Debug, Default)]
pub struct Voice {
    /// Characters taken on.
    pub said: Cell<usize>,
    /// The last sentence taken on.
    pub last: RefCell<String>,
    /// With `waits`: nobody else speaks and the first sound is there,
    pub at_hand: Cancel,
    /// and it may begin.
    pub go: Cancel,
}

impl Voice {
    #[must_use]
    pub fn new(_actions: &ActionsRef, _phone: &PhoneRef, _how: VoiceHow) -> Rc<Self> {
        not_yet("G7", "Voice.__init__")
    }

    /// One more sentence to say.
    pub fn add(&self, _sentence: &str) {
        not_yet("G7", "Voice.add")
    }

    /// Nothing more will be written.
    pub fn close(&self) {
        not_yet("G7", "Voice.close")
    }

    /// Nothing of it is to be said (`Voice.drop`).
    pub fn discard(&self) {
        not_yet("G7", "Voice.drop")
    }

    /// False when the phone went away before the end; the rest is told when it is back.
    ///
    /// # Errors
    /// What speaking raises.
    pub async fn done(&self) -> Result<bool, Stop> {
        not_yet("G7", "Voice.done")
    }

    /// He needs to hear no more of it.
    pub fn hush(&self) {
        not_yet("G7", "Voice.hush")
    }

    /// Whether anything of it has been said.
    #[must_use]
    pub fn begun(&self) -> bool {
        not_yet("G7", "Voice.begun")
    }

    /// Whether he has heard it, but for its last word at most.
    #[must_use]
    pub fn whole(&self) -> bool {
        not_yet("G7", "Voice.whole")
    }
}
