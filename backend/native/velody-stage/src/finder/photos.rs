//! S18, true photographs: `finder.py` from `_outside` to `memes`.
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::solids::Finder;
use crate::state::Stage;
use serde_json::Value;
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Stop, not_yet};

/// A small picture, opened (`PIL.Image`).
pub(crate) struct Picture {}

impl Picture {
    /// A picture of one's own, as the finder's functions take it.
    pub(crate) fn of(picture: velody_pil::Picture) -> Self {
        not_yet("S18", "Picture::of")
    }

    /// `picture.convert("RGB")`.
    pub(crate) fn rgb(&self) -> Result<velody_pil::Picture, Stop> {
        not_yet("S18", "Picture::rgb")
    }
}

/// A small picture on its way (`helpers.submit(small, url)`).
pub(crate) type Coming = Pin<Box<dyn Future<Output = Option<Picture>>>>;

/// The small pictures that are here in time.
pub(crate) async fn arrived(coming: Vec<Coming>, patience_s: f64) -> Vec<Option<Picture>> {
    not_yet("S18", "arrived")
}

/// One question to the fast model, about a picture or not.
pub(crate) async fn ask(
    stage: &Rc<RefCell<Stage>>,
    question: String,
    picture: Option<Vec<u8>>,
    patience_s: f64,
    cancel: &Cancel,
) -> Result<Object, Stop> {
    not_yet("S18", "ask")
}

/// The whole of a file from the public internet, or an error.
pub(crate) async fn fetch(
    stage: &Rc<RefCell<Stage>>,
    url: String,
    patience_s: f64,
    limit: usize,
    cancel: &Cancel,
) -> Result<Vec<u8>, Stop> {
    not_yet("S18", "fetch")
}

/// Brings the full picture; none if it does not come or is too small.
pub(crate) async fn keep_photo(stage: &Rc<RefCell<Stage>>, photo: Object, cancel: &Cancel) -> Result<Option<String>, Stop> {
    not_yet("S18", "keep_photo")
}

pub(crate) async fn naver(stage: &Rc<RefCell<Stage>>, query: String, cancel: &Cancel) -> Result<Vec<Value>, Stop> {
    not_yet("S18", "naver")
}

/// A picture from a stranger.
pub(crate) fn opened(data: &[u8]) -> Result<Picture, Stop> {
    not_yet("S18", "opened")
}

/// True pictures of exactly this thing, the best first.
pub(crate) async fn photos(
    stage: &Rc<RefCell<Stage>>,
    name_en: String,
    name_ko: String,
    n: usize,
    free: bool,
    cancel: &Cancel,
) -> Result<Vec<Value>, Stop> {
    not_yet("S18", "photos")
}

pub(crate) fn sheet(pictures: &[Picture], columns: u32, cell: u32) -> Result<Vec<u8>, Stop> {
    not_yet("S18", "sheet")
}

pub(crate) async fn small(stage: &Rc<RefCell<Stage>>, url: String, cancel: &Cancel) -> Option<Picture> {
    not_yet("S18", "small")
}

/// Whether two pictures are the same one.
pub(crate) fn twins(one: &Picture, other: &Picture) -> bool {
    not_yet("S18", "twins")
}

pub(crate) async fn web(stage: &Rc<RefCell<Stage>>, name: String, query: String, cancel: &Cancel) -> Result<Vec<Value>, Stop> {
    not_yet("S18", "web")
}

pub(crate) fn words_of(text: &str) -> Vec<String> {
    not_yet("S18", "words_of")
}

/// What the maker of 3D things asks of the finder.
pub(crate) fn for_solids(stage: &Rc<RefCell<Stage>>) -> Rc<dyn Finder> {
    not_yet("S18", "for_solids")
}
