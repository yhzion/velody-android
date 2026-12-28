//! S12, the table of cards (`cards.py`).
#![allow(dead_code, reason = "what the camera and an answer read of the table; whoever collects them takes this line away")]

use serde_json::{Map, Value};

/// What lies above the screen of one phone (`Table`): it outlives every screen under it.
#[derive(Default)]
pub(crate) struct Table {
    /// The way he is on: its route and where he was last. The camera reads it.
    pub way: Option<Map<String, Value>>,
}

/// The answer to what he said while a song is on the stage (`Popup`).
pub(crate) struct Popup {
    /// The form the page has.
    pub laid: Option<Value>,
}

/// `cards.store()` and `cards.his_archive()`.
#[derive(Default)]
pub(crate) struct Process {}
