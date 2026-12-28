//! S14, surfaces (`surfaces.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::painter::{Fault, Studio};
use std::path::Path;
use std::sync::Arc;
use velody_logic::song_space::Plan;
use velody_serve::not_yet;

/// Where a new surface is made known (`tile_index`).
pub(crate) trait Index: Send + Sync {
    fn remember(&self, name: &str, tile: &Path);
}

/// Gives every part of a scene its surface (`surfaces.dress`).
pub(crate) fn dress(studio: &Studio, index: &Arc<dyn Index>, scene: &mut Plan) -> Result<(), Fault> {
    not_yet("S14", "dress")
}
