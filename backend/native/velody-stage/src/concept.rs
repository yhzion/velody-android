//! S9, what is known of a song (`song_concept.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::between::Course;
use crate::state::{Sleeve, Stage};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Stop, Task, not_yet};

/// What `song_concept.py` keeps for the whole process, `_sleeves` apart, which is in `state.rs`.
#[derive(Default)]
pub(crate) struct Process {}

/// What a sheet was read from (`Evidence`): a performance only hands it on.
pub(crate) struct Evidence {}

/// The sheet of a song for one play (`Concept`). It grows while the song may be playing already.
pub(crate) struct Concept {
    pub sheet: BTreeMap<String, String>,
    pub sleeve: Object,
    /// What it was read from.
    pub found: Option<Rc<Evidence>>,
    pub covered: Cancel,
    /// The sheet is as good as it gets (`known`).
    pub known: Cancel,
    /// Its colours and its light are settled, or it will have none (`seen`).
    pub seen: Cancel,
    pub task: Option<Task>,
}

/// The hand of one play, and with it the concept of the song (`Look`).
pub(crate) struct Look {
    pub concept: Rc<RefCell<Concept>>,
}

pub(crate) fn new_look(stage: &Rc<RefCell<Stage>>, track: Object, model: String, looks: Vec<String>) -> Rc<RefCell<Look>> {
    not_yet("S9", "new_look")
}

/// What is written about the song goes before what the ear hears in it (`Look.genre`).
pub(crate) fn genre(look: &Rc<RefCell<Look>>) -> String {
    not_yet("S9", "genre")
}

/// What the hands read (`Look.sheet`).
pub(crate) fn sheet(look: &Rc<RefCell<Look>>) -> BTreeMap<String, String> {
    not_yet("S9", "sheet")
}

/// He wants it otherwise. Whether that changes the hand.
pub(crate) fn restyle(look: &Rc<RefCell<Look>>, looks: Vec<String>) -> bool {
    not_yet("S9", "restyle")
}

/// The file with the cover of a song that waits in the playlist (`coming_sleeve`).
pub(crate) fn coming_sleeve(stage: &Rc<RefCell<Stage>>, title: &str, artist: &str) -> Sleeve {
    not_yet("S9", "coming_sleeve")
}

/// What the video of a song does in each scene, or none when there is no official one.
pub(crate) async fn course(stage: &Rc<RefCell<Stage>>, asked: Course, cancel: &Cancel) -> Result<Option<Object>, Stop> {
    not_yet("S9", "course")
}
