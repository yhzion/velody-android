//! S15, maps (`maps.py`).
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::painter::{Fault, Studio};
use serde_json::Value;
use std::io;
use std::path::Path;
use velody_serve::not_yet;

pub(crate) const CREDIT: &str = "© OpenStreetMap contributors";

/// Makes the picture of a map and returns its file.
pub(crate) async fn paint(studio: &Studio, lat: &Value, lon: &Value, zoom: u32) -> Result<String, Fault> {
    not_yet("S15", "paint")
}

/// Keeps a file for good: whole or not at all.
pub(crate) fn store(folder: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    not_yet("S15", "store")
}
