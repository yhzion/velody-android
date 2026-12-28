//! S5, composing the screen and the hands: the rest of `streams.py` `Answer`. What only reckons is a method of
//! `velody_logic::streams::Answer`; here is what starts, ends or follows a task around it.
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::answer::{Answer, Stream};
use crate::state::Stage;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::cues;
use velody_serve::{Cancel, Parts, Stop, not_yet};

/// A stream that draws for this answer (`_child`); `rank`: another than the answer's.
pub(crate) fn child(
    stage: &Rc<RefCell<Stage>>,
    answer: &Rc<RefCell<Answer>>,
    name: &str,
    user: String,
    rank: Option<i64>,
) -> Rc<RefCell<Stream>> {
    not_yet("S5", "child")
}

/// Runs a stream and yields its cues (`_read`).
pub(crate) fn read(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, child: Rc<RefCell<Stream>>, cancel: &Cancel) -> Parts<String> {
    not_yet("S5", "read")
}

/// The place of the answer is known, and with it the room for everything else: the hands begin (`_compose`).
pub(crate) fn compose(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, lead: cues::Box) {
    not_yet("S5", "compose")
}

pub(crate) fn name(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, part: &str, place: &str, brief: &str) {
    not_yet("S5", "name")
}

pub(crate) fn make_richer(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, part: &str) {
    not_yet("S5", "make_richer")
}

pub(crate) fn lay_ground(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) {
    not_yet("S5", "lay_ground")
}

pub(crate) fn put_up(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) {
    not_yet("S5", "put_up")
}

/// Says again what must change (`_revise`); `only`: the one part that may.
pub(crate) async fn revise(
    stage: &Rc<RefCell<Stage>>,
    answer: &Rc<RefCell<Answer>>,
    why: String,
    only: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S5", "revise")
}

/// Its facts or its room are not what they were.
pub(crate) fn change(answer: &Rc<RefCell<Answer>>, why: &str) {
    not_yet("S5", "change")
}

/// What he asked about can be shown now, or better than before.
pub(crate) fn see(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, materials: Value) {
    not_yet("S5", "see")
}

/// A prepared answer has been asked for.
pub(crate) fn wanted(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) {
    not_yet("S5", "wanted")
}

/// The rest of the facts came after it had begun.
pub(crate) fn add(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) {
    not_yet("S5", "add")
}
