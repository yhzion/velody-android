//! G28, the way he is on (`navigation.py`). Needs `speak` (G3), `stage_link` (G19), O11 and the actions, which call
//! into it.

use std::rc::Rc;

use serde_json::{Map, Value};
use velody_serve::not_yet;

use crate::actions::ActionsRef;
use crate::passed::NavError;
use crate::phone::PhoneRef;

/// The guide of the ways of all phones. Its fields and course come with G28.
#[derive(Debug)]
pub struct Navigator {}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The phone said in `hello` that it can follow a way.
    pub can_follow: bool,
}

impl Navigator {
    #[must_use]
    pub fn new() -> Rc<Self> {
        not_yet("G28", "Navigator.__init__")
    }
}

/// Guides him to `to` and returns what she says of it, "" when he has asked for another way meanwhile. `mode`:
/// "walk", "drive" or "" to tell it.
///
/// # Errors
/// What he is told instead.
pub async fn start(_actions: &ActionsRef, _phone: &PhoneRef, _to: &str, _nearest: bool, _mode: &str) -> Result<String, NavError> {
    not_yet("G28", "start")
}

/// He has said by the switch on the screen how he goes.
pub fn set_mode(_actions: &ActionsRef, _device: &str, _mode: &str) {
    not_yet("G28", "set_mode")
}

/// Ends the way of this device; false when there is none.
pub fn stop(_actions: &ActionsRef, _device: &str) -> bool {
    not_yet("G28", "stop")
}

/// Where the phone is now.
pub fn position(_actions: &ActionsRef, _phone: &PhoneRef, _data: &Map<String, Value>) {
    not_yet("G28", "position")
}

/// The way of this device in words, "" when there is none.
#[must_use]
pub fn about(_actions: &ActionsRef, _device: &str) -> String {
    not_yet("G28", "about")
}

/// A phone says hello: whether it can follow a way, and whether it still does.
pub fn phone_arrived(_actions: &ActionsRef, _phone: &PhoneRef, _hello: &Map<String, Value>) {
    not_yet("G28", "phone_arrived")
}

/// The stage has forgotten the ways.
pub fn stage_is_back(_actions: &ActionsRef) {
    not_yet("G28", "stage_is_back")
}
