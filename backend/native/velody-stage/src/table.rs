//! S12, the table of cards (`cards.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::answer::Answer;
use crate::state::{LINE_S, Page, Session, Stage};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_logic::py::num;
use velody_serve::{Cancel, Stop, not_yet, until};

/// The card of an answer to what he said while a song was on the stage.
pub(crate) const REPLY: &str = "reply";

/// What lies above the screen of one phone (`Table`): it outlives every screen under it.
#[derive(Default)]
pub(crate) struct Table {
    /// The sub-tasks that wait or run, as the page was last told.
    pub jobs: Option<Value>,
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

/// Everything for a page that has just opened, or says that it is there again.
pub(crate) async fn arrive(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    page: &Rc<Page>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S12", "arrive")
}

/// What he does with a card, the mode, the records or his archive.
pub(crate) async fn touched(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    page: Rc<Page>,
    message: Object,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S12", "touched")
}

pub(crate) async fn put(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    card: Value,
    model: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S12", "put")
}

/// Takes a card off (`id`), all of one `kind`, or all.
pub(crate) async fn away(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    id: Option<String>,
    kind: &str,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S12", "away")
}

pub(crate) fn support(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, state: Value) {
    not_yet("S12", "support")
}

pub(crate) fn queue(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, jobs: Value) {
    not_yet("S12", "queue")
}

pub(crate) fn navigation(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, message: &Object) {
    not_yet("S12", "navigation")
}

/// Lays what can be read of an answer above a song so far (`Popup.put`).
pub(crate) async fn put_popup(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S12", "put_popup")
}

/// What the camera sees on the way (`Table.scene`). It is of the moment alone: nothing of it is kept for a page that comes back.
pub(crate) fn scene(session: &Rc<RefCell<Session>>, seen: Value) {
    let screen = session.borrow();
    if screen.table.way.is_none() {
        return;
    }
    let shared = Rc::clone(session);
    screen.tasks.spawn(screen.device.to_string(), |cancel| async move {
        // the page that counts when the message leaves
        let page = shared.borrow().pages.last().cloned();
        if let Some(page) = page {
            let said = json!({"type": "navigation", "scene": seen});
            until(&cancel, page.link.pass_on(LINE_S, num::json_dumps(&said, false, false, false).into())).await?;
        }
        Ok(())
    });
}
