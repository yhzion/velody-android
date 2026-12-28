//! G10, look-ups, archive, podcasts and songs found (`actions.py`): `teach`, `keep_lesson`, `offer_lesson`,
//! `on_lesson`, `find_out`, `find_tabs`, `find_memories`, `look_in_archive`, `find_archive`, `find_songs`,
//! `look_up_chart`, `check`, `check_archive`, `_making_podcast`, `_set_asked`, `_keep_state`, `_save_later`,
//! `_hand_in`, `air`. Needs G8, O1 and O9.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::actions::ActionsRef;
use crate::answer::{Checked, Refused, TurnRef};
use crate::device::Track;
use crate::phone::PhoneRef;
use crate::teaching::Teaching;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// `state.json` could not be written and is still to be.
    pub unsaved: bool,
}

/// An explanation in steps, on the board; false when there is no stage to do it on.
///
/// # Errors
/// What preparing it raises.
pub async fn teach(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _order: &str, _wait: &str) -> Result<bool, Stop> {
    not_yet("G10", "teach")
}

/// Remembers a lesson he may ask for again.
pub fn keep_lesson(_actions: &ActionsRef, _lesson: &Rc<RefCell<Teaching>>) {
    not_yet("G10", "keep_lesson")
}

/// He has gone on to something else meanwhile: the lesson waits for his word or a touch.
///
/// # Errors
/// What asking raises.
pub async fn offer_lesson(_actions: &ActionsRef, _lesson: &Rc<RefCell<Teaching>>, _text: &str) -> Result<(), Stop> {
    not_yet("G10", "offer_lesson")
}

/// What the stage says of a lesson.
pub fn on_lesson(_actions: &ActionsRef, _message: &Map<String, Value>) {
    not_yet("G10", "on_lesson")
}

/// The tool `look_up`: the facts, as the voice speaks from them.
///
/// # Errors
/// What looking raises.
pub async fn find_out(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _args: &Map<String, Value>,
) -> Result<Map<String, Value>, Stop> {
    not_yet("G10", "find_out")
}

/// The tool `tabs`.
///
/// # Errors
/// What looking raises.
pub async fn find_tabs(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _args: &Map<String, Value>,
) -> Result<Map<String, Value>, Stop> {
    not_yet("G10", "find_tabs")
}

/// The tool `memory`.
///
/// # Errors
/// What looking raises.
pub async fn find_memories(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _args: &Map<String, Value>,
) -> Result<Map<String, Value>, Stop> {
    not_yet("G10", "find_memories")
}

/// The tool `archive`.
///
/// # Errors
/// What looking raises.
pub async fn find_archive(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _args: &Map<String, Value>,
) -> Result<Map<String, Value>, Stop> {
    not_yet("G10", "find_archive")
}

/// The tool `songs`: songs that exist and can be played.
///
/// # Errors
/// What looking raises.
pub async fn find_songs(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _turn: &TurnRef,
    _args: &Map<String, Value>,
) -> Result<Map<String, Value>, Stop> {
    not_yet("G10", "find_songs")
}

/// The action of the mind as it may be done, or as he has to settle it first.
///
/// # Errors
/// Why it is refused.
pub async fn check(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _raw: &Value) -> Result<Checked, Refused> {
    not_yet("G10", "check")
}

/// Whether the episode he asked for on this device may still begin by itself (`_set_asked`).
pub fn set_asked(_actions: &ActionsRef, _device: &str, _may_begin: bool) {
    not_yet("G10", "_set_asked")
}

/// Plays an episode of his podcast; false when the phone could not.
///
/// # Errors
/// What sending it raises.
pub async fn air(_actions: &ActionsRef, _phone: &PhoneRef, _track: Track) -> Result<bool, Stop> {
    not_yet("G10", "air")
}
