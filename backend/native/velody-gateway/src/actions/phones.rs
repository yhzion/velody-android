//! G8, one gateway for all phones (`actions.py`): `load_state`, `save_state`, `_sync_state_file`, `install`,
//! `Actions.__init__`, `spawn`, `think`, `think_json`, `location`, `outside`, `show`, `phone_arrived`, `_catch_up`,
//! `_drain`, `_queue_command`, `_invalidate`, `deliver`, `phone`, `hand`, `send`, `on_control`, `answer_models`,
//! `answer_connectors`, `polish`, `floor`, `tell`, `missed`, `present`. `install` fills `Deps` (`on_user_text`,
//! `on_control`, `polish`, `on_start`, `to_stage`) and builds `Actions`. Needs B1; calls almost every other part.

use std::collections::HashMap;
use std::rc::Rc;

use velody_serve::{Stop, Turnstile};

use crate::deps::Later;
use crate::phone::PhoneRef;

/// Tells a late result to a phone.
pub type Tell = Rc<dyn Fn(PhoneRef) -> Later<Result<(), Stop>>>;
/// A command for a phone; `false` when the line took it no more and it is to be tried again.
pub type Command = Rc<dyn Fn(PhoneRef) -> Later<Result<bool, Stop>>>;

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
