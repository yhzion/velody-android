//! S12, the table of cards (`cards.py`).
#![allow(dead_code, reason = "what the camera and an answer read of the table; whoever collects them takes this line away")]

use crate::state::{LINE_S, Session};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::py::num;
use velody_serve::until;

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
