//! S6, a performance and what he wishes of it (`performance.py`, `wishes.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::state::{Session, Stage};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Stop, Task, not_yet};

/// One track, prepared or on a stage (`Performance`). Its fields are this slice's alone: others call its functions.
pub(crate) struct Performance {
    pub rules: velody_logic::performance::Performance,
    /// The screen it is on; `None` while it is only prepared.
    pub session: Option<Rc<RefCell<Session>>>,
    pub model: String,
    pub task: Option<Task>,
}

/// `performance._known`, by track and in the order they came, and `performance.PAST`.
#[derive(Default)]
pub(crate) struct Process {
    pub known: Vec<(String, Rc<RefCell<Performance>>)>,
    pub past: VecDeque<String>,
}

/// Where the page is in the song: `{"id", "t", "playing"}`. It raises on a message without them.
pub(crate) fn clock(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, message: &Object) -> Result<(), Stop> {
    not_yet("S6", "clock")
}

pub(crate) fn forget_prepared(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
    not_yet("S6", "forget_prepared")
}

/// The words of a song that was sent without them.
pub(crate) fn late_lyrics(stage: &Rc<RefCell<Stage>>, track: &Object) {
    not_yet("S6", "late_lyrics")
}

/// Performs a track on a screen until it ends or is cancelled.
pub(crate) async fn perform(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    track: Object,
    model: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S6", "perform")
}

pub(crate) fn performs(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, track_id: &str) -> bool {
    not_yet("S6", "performs")
}

/// Gets a song ready to be performed at once.
pub(crate) async fn prepare(stage: &Rc<RefCell<Stage>>, hello: Object, track: Object, model: String, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S6", "prepare")
}

/// Writes, sings and performs a new song. It copies `Session.making` to `Session.play` when the song begins.
pub(crate) async fn sing(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    wish: String,
    model: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S6", "sing")
}

/// He has the screen cleared: nothing he has wished for the looks is left either.
pub(crate) fn start_anew(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
    not_yet("S6", "start_anew")
}

/// What he asks of the songs. Returns what cannot be done, for her to say.
pub(crate) fn wish(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, wanted: &Object) -> Result<Vec<String>, Stop> {
    not_yet("S6", "wish")
}
