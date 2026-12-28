//! S16, places, weather, prices and sums (`lookup.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::state::Stage;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Stop, not_yet};

/// Live values and what is calculated with them (`money_and_sums`).
pub(crate) async fn money_and_sums(
    stage: &Rc<RefCell<Stage>>,
    wanted: Vec<Value>,
    sums: Vec<Value>,
    elsewhere: Box<dyn FnMut(String)>,
    told: String,
    held: Vec<Value>,
    cancel: &Cancel,
) -> Result<Object, Stop> {
    not_yet("S16", "money_and_sums")
}

/// The amounts that a text names.
pub(crate) fn amounts_in(text: &str) -> Vec<f64> {
    not_yet("S16", "amounts_in")
}
