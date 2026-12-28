//! S14, pictures painted and drawings: `painter.py` and `vectors.py`.
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::state::Stage;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::watch;
use velody_serve::not_yet;

/// A picture, drawing or thing in 3D that is being made (`painter.painting` and its like): `None` until it is over, then
/// why it was not made. It leaves the loop: the files' side waits on it.
pub(crate) type Painting = watch::Receiver<Option<Result<(), Arc<str>>>>;
/// The jobs by the name of the file each one makes.
pub(crate) type Jobs = Rc<RefCell<HashMap<String, Painting>>>;

/// `vectors.drawing`, `painter.surveying` and the queues of the makers.
#[derive(Clone, Default)]
pub(crate) struct Process {}

/// Why a picture, drawing or thing was not made.
#[derive(Debug)]
pub(crate) enum Fault {
    /// The painter, the maker or the drawing service did not answer, or not as it should.
    Service(String),
    /// A file could not be read or written.
    File(io::Error),
    /// What reads and changes pixels refused.
    Picture(String),
    /// It took too long.
    Late(&'static str),
    /// A real person is in the picture (`solids.Person`).
    Person,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Service(why) | Self::Picture(why) => f.write_str(why),
            Self::File(why) => write!(f, "{why}"),
            Self::Late(who) => f.write_str(who),
            Self::Person => f.write_str("a real person is in the picture"),
        }
    }
}

impl std::error::Error for Fault {}

/// The shapes a picture is asked for in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Tall,
    Wide,
    Square,
}

/// The painter as the slices order from it. A clone is the same.
#[derive(Clone)]
pub(crate) struct Studio {
    pub jobs: Jobs,
    pub process: Process,
}

pub(crate) fn studio(stage: &Rc<RefCell<Stage>>) -> Studio {
    not_yet("S14", "studio")
}

impl Studio {
    /// Gets the painter ready before anybody asks.
    pub(crate) fn warm(&self) {
        not_yet("S14", "warm")
    }

    /// Orders a picture of these words and returns the file to come.
    pub(crate) fn picture(&self, words: &str, shape: Shape, world: Option<&str>, cut: bool, artwork: &[String]) -> String {
        not_yet("S14", "picture")
    }

    /// Orders a photo changed as `instruction` says.
    pub(crate) fn edit(&self, key: &str, instruction: &str) -> String {
        not_yet("S14", "edit")
    }

    /// Orders a tile that repeats without a seam.
    pub(crate) fn endless(&self, prompt: &str, side: u32) -> String {
        not_yet("S14", "endless")
    }

    /// The thing of a photo without its background.
    pub(crate) async fn cut(&self, photo: &str, patience_s: f64) -> Result<String, Fault> {
        not_yet("S14", "cut")
    }

    /// The cue with the pictures it names ordered (`painter.order_pictures`).
    pub(crate) fn order_pictures(&self, cue: &str, paint: bool, change: bool) -> Result<String, Fault> {
        not_yet("S14", "order_pictures")
    }

    /// The cue with the drawings it names ordered (`vectors.order_drawings`).
    pub(crate) fn order_drawings(&self, cue: &str) -> Result<String, Fault> {
        not_yet("S14", "order_drawings")
    }

    pub(crate) async fn trace(&self, key: &str, parts: &[String]) -> Result<Option<String>, Fault> {
        not_yet("S14", "trace")
    }

    /// The work that will produce this file, or none when nothing is under way for it. A depth map is begun when it is
    /// first asked for.
    pub(crate) fn job(&self, file: &Path) -> Option<Painting> {
        not_yet("S14", "job")
    }

    /// Waits for a picture that is being made.
    pub(crate) async fn painted(&self, name: &str, limit_s: f64) -> Result<(), Fault> {
        not_yet("S14", "painted")
    }
}
