//! S7, songs heard and sung here (`songs.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::state::Stage;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Parts, Stop, not_yet};

/// `songs.ear`: the listener that is loaded once.
#[derive(Default)]
pub(crate) struct Process {}

/// Makes the listener ready (`ear.wake`).
pub(crate) async fn wake(stage: &Rc<RefCell<Stage>>, cancel: &Cancel) -> Result<(), Stop> {
    not_yet("S7", "wake")
}

/// `{"beats"}` and then `{"lines"}` of a track (`hear`).
pub(crate) fn hear(stage: &Rc<RefCell<Stage>>, track: Object, cancel: &Cancel) -> Parts<Object> {
    not_yet("S7", "hear")
}

/// The track of a song that is about to be sung.
pub(crate) fn new_track(stage: &Rc<RefCell<Stage>>, song: &Object) -> Result<Object, Stop> {
    not_yet("S7", "new_track")
}

/// Sings a song and hears it at the same time: its measurements, first of the beginning.
pub(crate) fn sing(stage: &Rc<RefCell<Stage>>, song: Object, track: Object, cancel: &Cancel) -> Parts<Object> {
    not_yet("S7", "sing")
}

/// What is known of a recording without listening.
pub(crate) fn unheard(stage: &Rc<RefCell<Stage>>, track: &Object, known: &[Value]) -> Object {
    not_yet("S7", "unheard")
}

pub(crate) async fn write_song(stage: &Rc<RefCell<Stage>>, wish: String, model: String, cancel: &Cancel) -> Result<Object, Stop> {
    not_yet("S7", "write_song")
}
