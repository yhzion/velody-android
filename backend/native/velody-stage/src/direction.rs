//! S10, direction by models: `song_space.py`, `choreo.py`, `taste.py`, `sing_along.py`, `song_stock.py`, `song_styles.py`,
//! `song_acting.py` and `postcard.py`. What only reckons is in `velody-logic`.
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::between::{Described, Scenes};
use crate::state::Stage;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Parts, Stop, Task, not_yet};

/// `song_styles._had`.
#[derive(Default)]
pub(crate) struct Process {}

/// The dances for a kind of music (`choreo.by_rule`).
pub(crate) fn by_rule(stage: &Rc<RefCell<Stage>>, track: &Object, sheet: Option<&BTreeMap<String, String>>) -> Object {
    not_yet("S10", "by_rule")
}

/// The signature move of a song for which nobody has written one (`choreo.made`).
pub(crate) fn made(stage: &Rc<RefCell<Stage>>, track: &Object, plan: &Object) -> Object {
    not_yet("S10", "made")
}

/// The choice of a model, or that of the rules (`choreo.plan`).
pub(crate) async fn plan(
    stage: &Rc<RefCell<Stage>>,
    track: Object,
    sections: Vec<Value>,
    text: BTreeMap<i64, String>,
    sheet: BTreeMap<String, String>,
    beats: Option<Value>,
    cancel: &Cancel,
) -> Result<Object, Stop> {
    not_yet("S10", "plan")
}

/// `postcard.BRIEF`.
pub(crate) fn brief() -> &'static str {
    not_yet("S10", "brief")
}

/// The landscape of a description, and its cues (`postcard.compose`).
pub(crate) fn compose(stage: &Rc<RefCell<Stage>>, description: &str, night: bool) -> (String, Vec<String>) {
    not_yet("S10", "compose")
}

/// Where she wants him to sing along (`sing_along.choose`).
pub(crate) async fn choose_moment(
    stage: &Rc<RefCell<Stage>>,
    track: Object,
    lines: Vec<Value>,
    beats: Value,
    sheet: BTreeMap<String, String>,
    cancel: &Cancel,
) -> Result<Option<Value>, Stop> {
    not_yet("S10", "choose_moment")
}

/// `song_acting.feelings`, for the system prompt.
pub(crate) fn feelings(stage: &Rc<RefCell<Stage>>) -> String {
    not_yet("S10", "feelings")
}

/// The journey of a song with its scenes, and then again (`song_space.described`).
pub(crate) fn described(stage: &Rc<RefCell<Stage>>, asked: Described, cancel: &Cancel) -> Parts<Scenes> {
    not_yet("S10", "described")
}

/// The taste of a track: soon from a part of it, then from the whole (`taste.of`).
pub(crate) fn taste_of(
    stage: &Rc<RefCell<Stage>>,
    track: Object,
    beats: Pin<Box<dyn Future<Output = Object>>>,
    singing: Option<Task>,
    cancel: &Cancel,
) -> Parts<Object> {
    not_yet("S10", "taste_of")
}

/// The style of a play (`song_styles.choose`).
pub(crate) fn choose_style(stage: &Rc<RefCell<Stage>>, genre: &str, song: &str, looks: &[String]) -> String {
    not_yet("S10", "choose_style")
}

/// The genres and what is meant by them, as the prompt of a sheet names them (`GENRES`, `MEANT`).
pub(crate) fn genres_asked() -> String {
    not_yet("S10", "genres_asked")
}
