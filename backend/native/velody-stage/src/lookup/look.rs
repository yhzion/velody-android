//! S17, what is to be looked up, and gathering it (`lookup.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::between::LookUp;
use crate::state::Stage;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Parts, Stop, not_yet};

/// The true data behind an answer (`look_up`).
pub(crate) async fn look_up(stage: &Rc<RefCell<Stage>>, asked: LookUp, cancel: &Cancel) -> Result<Object, Stop> {
    not_yet("S17", "look_up")
}

/// `look_up` as it grows: every item is all that is known so far.
pub(crate) fn look_up_stream(stage: &Rc<RefCell<Stage>>, asked: LookUp, cancel: &Cancel) -> Parts<Object> {
    not_yet("S17", "look_up_stream")
}

/// The facts about one thing of which it is known how to search for it (`named`).
pub(crate) async fn named(stage: &Rc<RefCell<Stage>>, query: String, wiki: Value, ask: String, cancel: &Cancel) -> Result<Object, Stop> {
    not_yet("S17", "named")
}
