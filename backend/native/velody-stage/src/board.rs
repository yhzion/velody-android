//! S1, the board of a screen and its pages: `director.py` `_chosen`, `screen_model`, `cards_model`, `song_model`, `store`,
//! `present`, and of `Session` `send`, the watchers, the question, `tell`, `arrive`, `world`, `outside`, the sky, `record`,
//! `settle`, `leave`, `clear` and `rest`. (`session` and `Session.__init__` stand in `state.rs`.)

use crate::state::{LINE_S, Session};
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::py::num;

/// What the board alone keeps of a screen: `seqs`, `line`, `rest_region`, `rec` and `t0`.
#[derive(Default)]
pub(crate) struct PerScreen {}

/// Whether the slides receive the phone's screen now (`Session.receiving`): its page is told that somebody looks.
pub(crate) async fn receiving(session: &Rc<RefCell<Session>>, there: bool) {
    let (page, on) = {
        let mut session = session.borrow_mut();
        session.rules.cast_there = there;
        let on = session.rules().looked_at();
        (session.pages.last().cloned(), on)
    };
    if let Some(page) = page {
        let said = serde_json::json!({"type": "watched", "on": on});
        page.link.pass_on(LINE_S, num::json_dumps(&said, false, false, false).into()).await;
    }
}
