//! G9, a turn of his and its facts (`actions.py`): `on_user_text`, `_handle`, `corrects`, `_changes_nothing`,
//! `take_back`, `begin`, `aside`, `on_hand`, `jobs_in_view`, `place`, `speaks`, `speak_to`, `alone`, `find`,
//! `find_weather`, `reads_diary`, `find_schedule`, `sky`, `announce`. Needs G8 and `answer` (G7), which need it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::actions::{ActionsRef, Sky};
use crate::answer::{Turn, TurnRef};
use crate::phone::PhoneRef;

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

/// The words of his that are for her, done as his request; returns when it is done with.
///
/// # Errors
/// What the request raises.
pub async fn on_user_text(_actions: &ActionsRef, _phone: &PhoneRef, _text: &str) -> Result<(), Stop> {
    not_yet("G9", "on_user_text")
}

/// The mind has chosen the template: whether the turn ends here, and why it is refused, if it is.
///
/// # Errors
/// What getting ready for it raises.
pub async fn begin(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef) -> Result<(bool, String), Stop> {
    not_yet("G9", "begin")
}

/// What is known without looking anything up: name and value, in the order the mind reads them.
///
/// # Errors
/// When it cannot be gathered.
pub async fn on_hand(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef) -> Result<Vec<(String, String)>, Stop> {
    not_yet("G9", "on_hand")
}

/// The mind has written who is there. Returns when she speaks to them.
///
/// # Errors
/// What beginning to speak raises.
pub async fn speak_to(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef) -> Result<(), Stop> {
    not_yet("G9", "speak_to")
}

/// Returns when nobody but the boss hears her.
///
/// # Errors
/// When the wait cannot go on.
pub async fn alone(_actions: &ActionsRef, _phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G9", "alone")
}

/// One of the facts the mind asked for; what goes wrong is a fact too.
///
/// # Errors
/// When he goes on with his sentence.
pub async fn find(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _fact: &Map<String, Value>,
) -> Result<Map<String, Value>, Stop> {
    not_yet("G9", "find")
}

/// Whether there is a company calendar of his that she reads herself.
#[must_use]
pub fn reads_diary(_actions: &ActionsRef) -> bool {
    not_yet("G9", "reads_diary")
}

/// Says once that she prepares an explanation, and how long that takes.
pub fn announce(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _sentence: &str) {
    not_yet("G9", "announce")
}
