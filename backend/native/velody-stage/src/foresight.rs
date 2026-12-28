//! S11, what is ready before he asks (`foresight.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::between::{Answering, Rooms};
use crate::state::Stage;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_logic::foresight::World;
use velody_logic::streams::Next;
use velody_serve::{Cancel, Stop, not_yet};

/// So long the sky is taken as it was looked at.
pub(crate) const SKY_INTERVAL: f64 = 7.0 * 60.0;

/// `director.store()`: the one `foresight.Store`.
#[derive(Default)]
pub(crate) struct Process {}

/// Held while something is done for him; background work stands still until it is dropped.
pub(crate) struct Busy {}

/// Wraps everything that is done for him (`answering`): the prepared answer that means the same as `ask`, if any.
pub(crate) async fn answering(stage: &Rc<RefCell<Stage>>, ask: String, hello: Object, cancel: &Cancel) -> Result<Answering, Stop> {
    not_yet("S11", "answering")
}

/// What he asked and got, from which the next requests grow.
pub(crate) fn answered(stage: &Rc<RefCell<Stage>>, ask: &str, data: &Object, nexts: &[Next]) {
    not_yet("S11", "answered")
}

/// Answers whose facts are old, or were true somewhere else, go.
pub(crate) fn tidy(stage: &Rc<RefCell<Stage>>, location: Option<&Value>) {
    not_yet("S11", "tidy")
}

/// Somebody has just begun to look (`seen.set`).
pub(crate) fn seen(stage: &Rc<RefCell<Stage>>) {
    not_yet("S11", "seen")
}

pub(crate) fn world(stage: &Rc<RefCell<Stage>>, hello: &Object, area: &str) -> Option<World> {
    not_yet("S11", "world")
}

pub(crate) async fn forecast(stage: &Rc<RefCell<Stage>>, location: Value, cancel: &Cancel) -> Result<Object, Stop> {
    not_yet("S11", "forecast")
}

/// Her quiet life: what is prepared and what rests on the screens (`live`). Never returns but cancelled.
pub(crate) async fn live(stage: &Rc<RefCell<Stage>>, rooms: Rc<dyn Rooms>, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S11", "live")
}
