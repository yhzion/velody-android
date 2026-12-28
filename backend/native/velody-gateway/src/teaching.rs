//! G28, a lesson he is given (`teaching.py`). Needs `speak` (G3), `stage_link` (G19), O11 and the actions, which call
//! into it.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::actions::ActionsRef;
use crate::phone::PhoneRef;

/// One lesson on one phone. Here is what the actions read of it; the rest comes with G28.
pub struct Teaching {
    pub session: PhoneRef,
    pub moment: String,
    pub ask: String,
    /// When it is ready, its title and the key it is kept by.
    pub title: String,
    pub key: String,
    pub preparing: bool,
}

impl Teaching {
    #[must_use]
    pub fn new(_actions: &ActionsRef, _phone: &PhoneRef) -> Rc<RefCell<Self>> {
        not_yet("G28", "Teaching.__init__")
    }
}

/// Has the lesson made, or fetched when it is `kept`: "" when it is ready, what she says instead when there is none,
/// `None` when nobody could make it.
///
/// # Errors
/// When the wait cannot go on.
pub async fn prepare(_lesson: &Rc<RefCell<Teaching>>, _ask: &str, _wait: &str, _kept: &str, _before: &str) -> Result<Option<String>, Stop> {
    not_yet("G28", "prepare")
}

/// Prepares it beside the talk.
///
/// # Errors
/// What preparing raises.
pub async fn run(_lesson: &Rc<RefCell<Teaching>>, _ask: &str, _wait: &str, _before: &str) -> Result<(), Stop> {
    not_yet("G28", "run")
}

/// Gives it, from where it is.
///
/// # Errors
/// What giving it raises.
pub async fn begin(_lesson: &Rc<RefCell<Teaching>>) -> Result<(), Stop> {
    not_yet("G28", "begin")
}

/// What the stage sends about this lesson.
pub fn hears(_lesson: &Rc<RefCell<Teaching>>, _message: &Map<String, Value>) {
    not_yet("G28", "hears")
}
