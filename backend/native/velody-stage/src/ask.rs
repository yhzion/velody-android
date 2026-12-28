//! S3, a request on the screen: `director.py` `ask`, `teach`, `_look`, `_tell_facts`, `_instead`, `_perform`, `_show`,
//! `_draw`, `_relay`, `_put_up`, `_share`, `_placed`, `more` and `_learn`.
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::answer::Answer;
use crate::state::{Session, Stage};
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Stop, not_yet};

/// What this course alone keeps of a screen: `sending` and `ready`.
#[derive(Default)]
pub(crate) struct PerScreen {}

/// What this course alone keeps of an answer: `guests`, `sure` and `looking`.
#[derive(Default)]
pub(crate) struct Asked {}

/// Puts one request on the screen; returns when all of it is drawn. Its caller spawns it on the screen's tasks.
pub(crate) async fn ask(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, request: Object, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S3", "ask")
}

/// More true facts for something that is on the screen.
pub(crate) async fn more(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, request: Object, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S3", "more")
}

/// Draws an answer onto the screen (`_perform`).
pub(crate) async fn perform(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S3", "perform")
}
