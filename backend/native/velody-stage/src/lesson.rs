//! S13, lessons (`lesson.py`, `lesson_prompts.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::state::{Session, Stage};
use serde_json::Value;
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Stop, not_yet};

/// One lesson on one device (`Lecture`).
pub(crate) struct Lecture {
    /// The id of its request.
    pub req: Value,
    /// It has the screen for its board.
    pub begun: bool,
    /// Nothing more of it is said.
    pub over: bool,
}

/// The facts of the lesson's question, looked up beside its writing.
pub(crate) type Facts = Pin<Box<dyn Future<Output = Result<Object, Stop>>>>;

pub(crate) fn new(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, sid: String, req: Value) -> Rc<RefCell<Lecture>> {
    not_yet("S13", "new")
}

/// Gets it ready beside whatever else happens, and tells the voice.
pub(crate) async fn prepare(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    lecture: &Rc<RefCell<Lecture>>,
    request: Object,
    facts: Facts,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S13", "prepare")
}

/// The board goes up; from here on it follows her voice.
pub(crate) async fn begin(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    lecture: &Rc<RefCell<Lecture>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S13", "begin")
}

/// She says a piece of a line now.
pub(crate) async fn saying(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    lecture: &Rc<RefCell<Lecture>>,
    message: Object,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S13", "saying")
}

/// What she says to his answer.
pub(crate) async fn answered(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    lecture: &Rc<RefCell<Lecture>>,
    n: i64,
    words: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S13", "answered")
}
