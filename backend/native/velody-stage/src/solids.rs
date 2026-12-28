//! S15, things in 3D from one photo (`solids.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::painter::{Fault, Painting, Studio};
use serde_json::Value;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use velody_serve::not_yet;

/// `solids.making`.
#[derive(Clone, Default)]
pub(crate) struct Process {}

pub(crate) type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + 'a>>;

/// What the maker asks of the finder (S18 and S19).
pub(crate) trait Finder {
    fn ask<'a>(&'a self, question: &'a str, jpeg: &'a [u8]) -> Answer<'a, Value>;
    fn lighten(&self, raw: PathBuf) -> Answer<'_, Vec<u8>>;
}

impl Process {
    /// Starts making the thing in the picture `source` and returns the key of the 3D file to come; none: it is not made.
    pub(crate) async fn order(&self, studio: &Studio, finder: &Rc<dyn Finder>, source: &str) -> Result<Option<String>, Fault> {
        not_yet("S15", "order")
    }

    /// The work that will produce this file (a thing or its flat picture), if it is under way.
    pub(crate) fn job(&self, file: &Path) -> Option<Painting> {
        not_yet("S15", "job")
    }
}

/// Brings what the maker needs to a new machine.
pub(crate) async fn fetch(house: &Path) -> Result<(), Fault> {
    not_yet("S15", "fetch")
}

/// The tree of a `.glb` file and what follows it.
pub(crate) fn split_glb(data: &[u8]) -> Result<(Value, &[u8]), Fault> {
    not_yet("S15", "split_glb")
}

pub(crate) fn join_glb(tree: &Value, rest: &[u8]) -> Vec<u8> {
    not_yet("S15", "join_glb")
}
