//! G18, conversation support (`support.py`). Needs `haru` (G2), B3 and O3, and calls `unheard` (G4).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use velody_serve::{Stop, not_yet};

use crate::gateway::Core;
use crate::phone::PhoneRef;
use crate::stage_link::StageLink;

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

impl Support {
    /// Conversation support for one phone, as it was left.
    #[must_use]
    pub fn new(_core: &Rc<Core>, _stage: &Rc<StageLink>, _phone: &PhoneRef) -> Rc<Self> {
        not_yet("G18", "Support.__init__")
    }
}

// What follows is the support of `phone` (`Phone::support`), which is there: a phone that has none has said nothing yet.

/// # Errors
/// What telling the phone raises.
pub async fn switch(_phone: &PhoneRef, _on: bool, _hint: &str) -> Result<(), Stop> {
    not_yet("G18", "switch")
}

/// What he does with it on the screen.
///
/// # Errors
/// What that raises.
pub async fn touched(_phone: &PhoneRef, _do: &str, _value: &str) -> Result<(), Stop> {
    not_yet("G18", "touched")
}

/// The phone has gone.
pub fn close(_phone: &PhoneRef) {
    not_yet("G18", "close")
}

/// Tells the screen how it stands.
pub fn tell_stage(_phone: &PhoneRef) {
    not_yet("G18", "tell_stage")
}

/// One frame of the microphone. `held`: he holds the screen of a muted phone.
pub fn listen(_phone: &PhoneRef, _frame: &[f32], _held: bool) {
    not_yet("G18", "listen")
}

/// Nothing more comes for now: what he was saying is complete.
pub fn flush(_phone: &PhoneRef, _held: bool) {
    not_yet("G18", "flush")
}

/// Words were said near him at `at`.
///
/// # Errors
/// What writing them down raises.
pub async fn heard(_phone: &PhoneRef, _text: &str, _at: f64, _held: bool) -> Result<(), Stop> {
    not_yet("G18", "heard")
}

/// What she would have said aloud.
///
/// # Errors
/// What showing it raises.
pub async fn tell(_phone: &PhoneRef, _text: &str) -> Result<(), Stop> {
    not_yet("G18", "tell")
}
