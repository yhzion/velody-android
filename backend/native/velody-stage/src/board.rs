//! S1, the board of a screen and its pages: `director.py` `_chosen`, `screen_model`, `cards_model`, `song_model`, `store`,
//! `present`, and of `Session` `send`, the watchers, `air`, the question, `tell`, `arrive`, `world`, `outside`, the sky,
//! `record`, `settle`, `leave`, `clear` and `rest`. (`session` and `Session.__init__` stand in `state.rs`.)
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::answer::Answer;
use crate::state::{LINE_S, Page, Session, Stage};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_logic::foresight::World;
use velody_logic::py::num;
use velody_serve::socket::Utf8Bytes;
use velody_serve::{Cancel, Queue, Stop, not_yet};

/// What the board alone keeps of a screen: `seqs`, `line`, `rest_region`, `rec` and `t0`.
#[derive(Default)]
pub(crate) struct PerScreen {}

pub(crate) fn screen_model(stage: &Rc<RefCell<Stage>>) -> String {
    not_yet("S1", "screen_model")
}

pub(crate) fn cards_model(stage: &Rc<RefCell<Stage>>) -> String {
    not_yet("S1", "cards_model")
}

pub(crate) fn song_model(stage: &Rc<RefCell<Stage>>) -> String {
    not_yet("S1", "song_model")
}

/// The devices, the one that was used last first (`present`).
pub(crate) fn present(stage: &Rc<RefCell<Stage>>) -> Vec<Rc<RefCell<Session>>> {
    not_yet("S1", "present")
}

/// Puts a message on the screen and returns the number of the present one. `of`: the one the message belongs to; when\nthat is over, nothing of it comes any more.
pub(crate) async fn send(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    message: Object,
    of: Option<i64>,
    cancel: &Cancel,
) -> Result<i64, Stop> {
    not_yet("S1", "send")
}

/// What happens on the phone, for the big screens: only as long as he sends it there.
pub(crate) fn show_watchers(session: &Rc<RefCell<Session>>, messages: &[Value]) {
    if session.borrow().rules.on_air {
        not_yet("S1", "show_watchers")
    }
}

/// He sends this screen to the big screens, or stops. True when that is news.
pub(crate) fn air(session: &Rc<RefCell<Session>>, on: bool) -> bool {
    not_yet("S1", "air")
}

/// A big screen comes, and gets what stands on the phone, or goes (`Session.watch`).
pub(crate) async fn watch(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    news: &Queue<Utf8Bytes>,
    on: bool,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let nothing = {
        let session = session.borrow();
        !session.rules.on_air && session.rules.hello.is_empty()
    };
    // Until a page has said how large it is there is nothing to show, and nothing to tell.
    if nothing {
        return Ok(());
    }
    not_yet("S1", "watch")
}

/// Whether the slides receive the phone's screen now (`Session.receiving`): its page is told that somebody looks.
pub(crate) async fn receiving(session: &Rc<RefCell<Session>>, there: bool) {
    let (page, on) = {
        let mut session = session.borrow_mut();
        session.rules.cast_there = there;
        let on = session.rules().looked_at();
        (session.pages.last().cloned(), on)
    };
    if let Some(page) = page {
        let said = json!({"type": "watched", "on": on});
        page.link.pass_on(LINE_S, num::json_dumps(&said, false, false, false).into()).await;
    }
}

/// A question with buttons from the gateway.
pub(crate) fn question(session: &Rc<RefCell<Session>>, request: &Object) -> Result<(), Stop> {
    not_yet("S1", "question")
}

/// To the gateway (`Session.tell`).
pub(crate) async fn tell(stage: &Rc<RefCell<Stage>>, message: Object, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S1", "tell")
}

/// A page says how large it is. If it is new or was away, it gets what it has missed.
pub(crate) async fn arrive(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    page: &Rc<Page>,
    hello: Object,
    cancel: &Cancel,
) -> Result<(), Stop> {
    not_yet("S1", "arrive")
}

/// The phone says where it is.
pub(crate) fn outside(session: &Rc<RefCell<Session>>, place: Option<Value>) {
    not_yet("S1", "outside")
}

pub(crate) fn refresh_sky(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
    not_yet("S1", "refresh_sky")
}

/// Begins a recording of what the screen is sent.
pub(crate) fn record(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, name: &str, model: &str) {
    not_yet("S1", "record")
}

/// The hands of every answer but `but` stop.
pub(crate) fn settle(session: &Rc<RefCell<Session>>, but: Option<&Rc<RefCell<Answer>>>) {
    not_yet("S1", "settle")
}

/// The hands of everything that was asked before stop.
pub(crate) fn leave(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, but: Option<&Rc<RefCell<Answer>>>) {
    not_yet("S1", "leave")
}

/// Nothing of before is left. `song`: one is playing, and its stage is set up anew where it is.
pub(crate) async fn clear(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, song: bool, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S1", "clear")
}

/// Her resting world for this screen, if one is ready (`Session.world`).
pub(crate) fn world(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) -> Option<World> {
    not_yet("S1", "world")
}

pub(crate) async fn rest(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, world: World, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S1", "rest")
}
