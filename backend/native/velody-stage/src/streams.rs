//! S4, one stream and the course of an answer: `streams.py` `system_text`, `fonts`, `Stream`, and of `Answer` `__init__`,
//! `run`, `_know`, `_plan`, `_open`, `_set`, `_say_exactly`, `_chart_up`, `_charted`, `_great_parts`, `_main`, `_settle` and
//! `_words_at`; `cues.py` and `prompts.py`. The types: `answer.rs`. The rules of cues, prompts and answers: `velody-logic`.
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::answer::{Answer, Stream};
use crate::between::{NewAnswer, NewStream};
use crate::state::Stage;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use velody_serve::{Cancel, Queue, Stop, not_yet};

pub(crate) fn new_stream(stage: &Rc<RefCell<Stage>>, new: NewStream) -> Rc<RefCell<Stream>> {
    not_yet("S4", "new_stream")
}

pub(crate) fn new_answer(stage: &Rc<RefCell<Stage>>, new: NewAnswer) -> Rc<RefCell<Answer>> {
    not_yet("S4", "new_answer")
}

/// Every cue from the first (`replay`) or from now, and `None` at the end (`subscribe`).
pub(crate) fn subscribe(answer: &Rc<RefCell<Answer>>, replay: bool) -> Queue<Option<Rc<str>>> {
    not_yet("S4", "subscribe")
}

pub(crate) fn subscribe_stream(stream: &Rc<RefCell<Stream>>, replay: bool) -> Queue<Option<Rc<str>>> {
    not_yet("S4", "subscribe_stream")
}

/// One cue of an answer goes to whoever follows it; `None`: the end (`_emit`).
pub(crate) fn emit(answer: &Rc<RefCell<Answer>>, cue: Option<&str>) {
    not_yet("S4", "emit")
}

/// The cues that a rule of `velody_logic::streams::Answer` has added since the last one go to whoever follows.
pub(crate) fn publish(answer: &Rc<RefCell<Answer>>) {
    not_yet("S4", "publish")
}

/// Draws what there is to draw; run again, it goes on with what has been asked of it since (`Answer.run`).
pub(crate) async fn run(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S4", "run")
}

/// One model call to its end (`Stream.run`).
pub(crate) async fn run_stream(stage: &Rc<RefCell<Stage>>, stream: &Rc<RefCell<Stream>>, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S4", "run_stream")
}

/// The typefaces that are there, and of which kind they are.
pub(crate) fn fonts(stage: &Rc<RefCell<Stage>>) -> Rc<BTreeMap<String, String>> {
    not_yet("S4", "fonts")
}

/// The hands of the great picture and of Velody begin as soon as both have a name (`_great_parts`).
pub(crate) async fn great_parts(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S4", "great_parts")
}
