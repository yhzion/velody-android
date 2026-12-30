//! Picture keys for the stage, and the numeric drawing operations from `tools/stage/vectors`.

pub mod axis;
pub mod curves;
pub mod cv;
pub mod disc;
mod hands;
pub mod layers;
pub mod moments;
pub mod path;
pub mod quantize;
pub mod regions;
pub mod tracer;

use crate::py::text;
use sha1::{Digest, Sha1};
use std::fmt::Write;

/// The parts a cue names, at most twelve.
pub fn named(parts: &str) -> Vec<String> {
    parts.split(',').map(text::strip).filter(|part| !part.is_empty()).take(12).map(text::lower).collect()
}

/// The key of the drawing of a picture, with its parts.
pub fn drawing_key(key: &str, parts: &[String]) -> String {
    let mut hash = Sha1::new();
    hash.update(key.as_bytes());
    for part in parts {
        hash.update(b"|");
        hash.update(part.as_bytes());
    }
    let mut out = "vec-".to_owned();
    for byte in hash.finalize().iter().take(6) {
        // Writing to a `String` cannot fail.
        let _written = write!(out, "{byte:02x}");
    }
    out.push_str(".svg");
    out
}
