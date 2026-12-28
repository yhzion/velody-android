//! G8, one gateway for all phones (`actions.py`): `load_state`, `save_state`, `_sync_state_file`, `install`,
//! `Actions.__init__`, `spawn`, `think`, `think_json`, `location`, `outside`, `show`, `phone_arrived`, `_catch_up`,
//! `_drain`, `_queue_command`, `_invalidate`, `deliver`, `phone`, `hand`, `send`, `on_control`, `answer_models`,
//! `answer_connectors`, `polish`, `floor`, `tell`, `missed`, `present`. `install` fills `Deps` (`on_user_text`,
//! `on_control`, `polish`, `on_start`, `to_stage`) and builds `Actions`. Needs B1; calls almost every other part.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value};
use velody_serve::{Stop, Turnstile, not_yet};

use crate::actions::{ActionsRef, Command, Tell};
use crate::answer::TurnRef;
use crate::deps::Deps;
use crate::passed::ShowWhat;
use crate::phone::PhoneRef;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// Late results by device, until when each is worth telling.
    pub late: HashMap<String, Vec<(f64, Tell)>>,
    /// Commands that wait for a phone, by device and then by their key, in the order given.
    pub commands: HashMap<String, indexmap::IndexMap<String, (f64, Command)>>,
    /// One `_drain` for each device at a time.
    pub drains: HashMap<String, Turnstile>,
}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The location last written to the state.
    pub location: Option<serde_json::Map<String, serde_json::Value>>,
    /// The phone has said that there is none.
    pub location_off: bool,
    /// One answer speaks at a time.
    pub floor: Turnstile,
}

/// Builds the actions and fills `Deps` with what they do (`install`).
pub fn install(_deps: &mut Deps) {
    not_yet("G8", "install")
}

/// # Errors
/// When the file cannot be written.
pub fn save_state(_state: &Map<String, Value>) -> std::io::Result<()> {
    not_yet("G8", "save_state")
}

/// Whether what is at `path` is what is on the disk, once it has been made to be (`_sync_state_file`).
///
/// # Errors
/// When it cannot be asked.
pub async fn sync_state_file(_path: &Path) -> std::io::Result<bool> {
    not_yet("G8", "_sync_state_file")
}

/// A short answer of a model to `prompt`.
///
/// # Errors
/// When no model gives one.
pub async fn think(_actions: &ActionsRef, _prompt: &str, _max_tokens: u32) -> Result<String, Stop> {
    not_yet("G8", "think")
}

/// # Errors
/// When no model gives an object.
pub async fn think_json(_actions: &ActionsRef, _prompt: &str, _max_tokens: u32) -> Result<Map<String, Value>, Stop> {
    not_yet("G8", "think_json")
}

/// Where he is, `None` when the phone has said that nobody may know.
#[must_use]
pub fn location(_actions: &ActionsRef, _phone: &PhoneRef) -> Option<Map<String, Value>> {
    not_yet("G8", "location")
}

/// Puts the answer to `ask` on the phone's screen; returns its id.
pub fn show(_actions: &ActionsRef, _phone: &PhoneRef, _ask: &str, _what: ShowWhat) -> String {
    not_yet("G8", "show")
}

/// What was asked of a device is out of date (`_invalidate`).
pub fn invalidate(_actions: &ActionsRef, _device: &str, _conversation: bool) {
    not_yet("G8", "_invalidate")
}

/// Tells the device now, or keeps it for `keep` seconds until it is there.
///
/// # Errors
/// What telling it raises.
pub async fn deliver(_actions: &ActionsRef, _device: &str, _tell: Tell, _keep: f64) -> Result<(), Stop> {
    not_yet("G8", "deliver")
}

/// The newest line of this phone (`Actions.phone`).
#[must_use]
pub fn phone(_actions: &ActionsRef, _phone: &PhoneRef) -> PhoneRef {
    not_yet("G8", "phone")
}

/// Does `act` on the phone, or keeps it under `key` until it can.
///
/// # Errors
/// What doing it raises.
pub async fn hand(_actions: &ActionsRef, _phone: &PhoneRef, _act: Command, _keep: f64, _key: &str) -> Result<(), Stop> {
    not_yet("G8", "hand")
}

/// `hand` of one message.
///
/// # Errors
/// What sending it raises.
pub async fn send(_actions: &ActionsRef, _phone: &PhoneRef, _payload: String, _keep: f64) -> Result<(), Stop> {
    not_yet("G8", "send")
}

/// One answer speaks to this device at a time.
#[must_use]
pub fn floor(_phone: &PhoneRef) -> Turnstile {
    not_yet("G8", "floor")
}

/// Says `text`; false when the phone went away before all of it was said.
///
/// # Errors
/// What speaking raises.
pub async fn tell(_actions: &ActionsRef, _phone: &PhoneRef, _text: &str, _passing: bool) -> Result<bool, Stop> {
    not_yet("G8", "tell")
}

/// What the phone did not hear is kept for when it is back.
///
/// # Errors
/// What telling it raises.
pub async fn missed(_actions: &ActionsRef, _phone: &PhoneRef, _words: &str, _passing: bool) -> Result<(), Stop> {
    not_yet("G8", "missed")
}

/// The answer of `turn` on the screen.
pub fn present(_actions: &ActionsRef, _phone: &PhoneRef, _turn: &TurnRef, _screen: &Value, _said: &str) {
    not_yet("G8", "present")
}
