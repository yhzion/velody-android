//! W7 and W8, what of `point_dance.py` runs inside the stage: looking for a dance, and the point of a song for a play.
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::state::Stage;
use serde_json::Value;
use std::cell::RefCell;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use tokio::sync::mpsc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Stop, not_yet};

/// `_asked` and `_ahead`.
#[derive(Default)]
pub(crate) struct Process {}

/// What has to be known of the recording (`Song`).
pub(crate) struct Song {
    pub audio: PathBuf,
    pub beats: Object,
    pub lines: Vec<Value>,
}

/// Why there is no dance of a song.
pub(crate) enum NoDance {
    /// `Unlearned`; `again_s`: until it is worth another try.
    Unlearned {
        why: String,
        again_s: f64,
    },
    Stop(Stop),
}

/// Waits for the measurements.
pub(crate) type Heard = Pin<Box<dyn Future<Output = Result<Song, NoDance>>>>;

/// The file of a song, by its recording, by its name or by another name of it.
pub(crate) async fn known(stage: &Rc<RefCell<Stage>>, track: &Object) -> Option<PathBuf> {
    not_yet("W7", "known")
}

/// The cheap part of learning, begun beside whatever else happens.
pub(crate) fn scout(stage: &Rc<RefCell<Stage>>, track: &Object, learning: bool) {
    not_yet("W7", "scout")
}

/// A dance song has a point choreography, a ballad none; one whose dance he has asked to see is danced.
pub(crate) fn is_danced(stage: &Rc<RefCell<Stage>>, track: &Object, sheet: Option<&Object>) -> Result<bool, Stop> {
    not_yet("W7", "is_danced")
}

/// He wants to see the dance of this song: what there is of it now, "known", "new" or "failed".
pub(crate) async fn asked_for(stage: &Rc<RefCell<Stage>>, track: Object, cancel: &Cancel) -> Result<String, Stop> {
    not_yet("W7", "asked_for")
}

/// The point of a song, for the page (`of`): at once when it was learned before, else as soon as it is known.
pub(crate) fn of(
    stage: &Rc<RefCell<Stage>>,
    track: Object,
    heard: Heard,
    playing: Box<dyn Fn() -> bool>,
    cancel: &Cancel,
) -> mpsc::Receiver<Result<Object, NoDance>> {
    not_yet("W8", "of")
}
