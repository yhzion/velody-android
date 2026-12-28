//! `glyphs` among the stores. The typefaces lie where `VELODY_JUDGE_FONTS` says.

use crate::store::Said;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use velody_logic::sys;
use velody_store::Result;
use velody_store::glyphs::{Failed, Glyphs, SPARE};

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub(crate) enum Call {
    Letters { family: String, weight: i64, text: String },
    WeightOf { family: String, wanted: i64 },
    Shapes { family: String, weight: i64, chars: String },
    Ready { cue: String },
    Outlines { cue: String },
}

pub(crate) fn make(path: &Path) -> Result<Glyphs> {
    let fonts = PathBuf::from(sys::env_var("VELODY_JUDGE_FONTS").unwrap_or_default());
    velody_store::db::make_parent(path)?;
    Ok(Glyphs::new(fonts, PathBuf::from(SPARE), path.to_owned()))
}

fn said<T: serde::Serialize>(done: std::result::Result<T, Failed>) -> Said {
    match done {
        Ok(got) => Said::Got(crate::args::value(got)),
        Err(error) => {
            let (class, words) = error.as_python();
            Said::Refused(class, words)
        }
    }
}

pub(crate) fn call(glyphs: &mut Glyphs, call: Call) -> Said {
    match call {
        Call::Letters { family, weight, text } => said(glyphs.letters(&family, weight, &text)),
        Call::WeightOf { family, wanted } => said(glyphs.weight_of(&family, wanted)),
        Call::Shapes { family, weight, chars } => {
            let shapes = chars.chars().map(|c| {
                Ok(match glyphs.draw(&family, weight, c) {
                    Ok(shape) => json!(shape),
                    Err(error) => json!(error.as_python().0),
                })
            });
            said(shapes.collect::<std::result::Result<Vec<Value>, Failed>>())
        }
        Call::Ready { cue } => said(glyphs.ready(&cue)),
        Call::Outlines { cue } => said(glyphs.outlines(cue)),
    }
}
