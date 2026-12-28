//! What on Hugging Face fits this machine, from `backend/model_scout.py`: one model with all that decides about it.

use crate::py::{
    date::DateTime,
    num,
    raised::{Raised, Result},
    text, value,
};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const FREE: [&str; 11] = [
    "apache-2.0",
    "mit",
    "bsd-3-clause",
    "bsd-2-clause",
    "cc-by-4.0",
    "cc0-1.0",
    "openrail",
    "openrail++",
    "bigscience-openrail-m",
    "unlicense",
    "isc",
];
/// To be read before it is used.
const HIS_OWN: [&str; 8] = ["cc-by-nc-4.0", "cc-by-nc-sa-4.0", "gemma", "llama3", "llama3.1", "llama3.2", "llama3.3", "llama4"];
const WEIGHTS: [&str; 4] = [".safetensors", ".onnx", ".onnx_data", ".gguf"];
/// Pickles and the like: opening one runs code.
const OPENS_CODE: [&str; 7] = [".bin", ".pt", ".pth", ".ckpt", ".pkl", ".pickle", ".h5"];
/// Bytes of the disk that stay free.
const KEEP_FREE: f64 = 60e9;

#[derive(Debug, Serialize)]
pub struct Judged {
    pub id: Value,
    pub at: Value,
    pub task: Value,
    pub licence: String,
    pub changed: String,
    pub downloads: Value,
    pub likes: Value,
    pub gigabytes: f64,
    pub against: Vec<String>,
    pub worth: f64,
}

fn ends(name: &str, endings: &[&str]) -> bool {
    // `$` of a pattern also stands before a last new line
    let name = name.strip_suffix('\n').unwrap_or(name);
    endings.iter().any(|ending| name.ends_with(ending))
}

/// `int(value or 0)`
fn size(said: Option<&Value>) -> Result<i128> {
    let Some(said) = said.filter(|said| value::truthy(said)) else { return Ok(0) };
    let wrong = |_unfit| Raised::Python("ValueError");
    match said {
        Value::String(written) => num::int_of(written).map_err(wrong),
        Value::Bool(_) | Value::Number(_) => {
            value::int(said).map_or_else(|| num::trunc(value::number(said).unwrap_or_default()).map_err(wrong), Ok)
        }
        _ => Err(Raised::Python("TypeError")),
    }
}

/// `math.log10(more + (said or 0))`
fn magnitude(more: f64, said: Option<&Value>) -> Result<f64> {
    let said = match said.filter(|said| value::truthy(said)) {
        None => 0.0,
        Some(said) => value::number(said).ok_or(Raised::Python("TypeError"))?,
    };
    let of = more + said;
    if of <= 0.0 { Err(Raised::Python("ValueError")) } else { Ok(of.log10()) }
}

/// One model with all that decides about it. `model`: as the hub describes it, with the sizes of its files. `disk`, `card`: the bytes
/// this machine has left.
pub fn judged(model: &Map<String, Value>, disk: f64, card: f64, now: DateTime) -> Result<Judged> {
    let entries = |key: &str| match model.get(key).filter(|v| value::truthy(v)) {
        None => Ok(&[][..]),
        Some(Value::Array(entries)) => Ok(entries.as_slice()),
        Some(_) => Err(Raised::Python("TypeError")),
    };
    let mut files: BTreeMap<String, i128> = BTreeMap::new();
    for file in entries("siblings")? {
        let name = file.as_object().ok_or(Raised::Python("TypeError"))?.get("rfilename").ok_or(Raised::Python("KeyError"))?;
        files.insert(value::str(name), size(file.get("size"))?);
    }
    let weights = files.iter().filter(|(name, _)| ends(name, &WEIGHTS)).fold(0_i128, |sum, (_, size)| sum.saturating_add(*size));
    let weights = weights as f64;
    let mut licence = match model.get("cardData").filter(|v| value::truthy(v)) {
        None => None,
        Some(Value::Object(card)) => card.get("license").filter(|v| value::truthy(v)).map(value::str),
        Some(_) => return Err(Raised::Python("AttributeError")),
    };
    if licence.is_none() {
        // what is no list is walked too: the letters of a text, the keys of an object
        let tags: Box<dyn Iterator<Item = Option<&str>>> = match model.get("tags").filter(|v| value::truthy(v)) {
            None | Some(Value::String(_)) => Box::new(std::iter::empty()),
            Some(Value::Array(tags)) => Box::new(tags.iter().map(Value::as_str)),
            Some(Value::Object(tags)) => Box::new(tags.keys().map(|key| Some(key.as_str()))),
            Some(_) => return Err(Raised::Python("TypeError")),
        };
        for tag in tags {
            let tag = tag.ok_or(Raised::Python("AttributeError"))?;
            if tag.starts_with("license:") {
                licence = Some(text::slice_chars(tag, Some(8), None));
                break;
            }
        }
    }
    let licence = text::lower(&licence.unwrap_or_default());
    let modified = model.get("lastModified").filter(|v| value::truthy(v)).map(value::str);
    let changed = DateTime::fromisoformat(&modified.as_deref().unwrap_or("2000-01-01T00:00:00Z").replace('Z', "+00:00"))?;
    if changed.offset().is_some() != now.offset().is_some() {
        return Err(Raised::Python("TypeError"));
    }
    let apart = ((now.timestamp()? - changed.timestamp()?) * 1e6).round_ties_even();
    let years = ((apart / 86_400e6).floor() / 365.0).max(0.0);

    let mut against = Vec::new();
    if weights == 0.0 {
        let code = files.keys().any(|name| ends(name, &OPENS_CODE) || ends(name, &[".msgpack"]));
        against.push(if code { "no weights that can be opened safely" } else { "no weights" }.to_owned());
    }
    if model.get("gated").is_some_and(value::truthy) {
        against.push("gated: he has to agree to its terms himself".to_owned());
    }
    if !FREE.contains(&licence.as_str()) {
        against.push(if licence.is_empty() || licence == "other" || HIS_OWN.contains(&licence.as_str()) {
            format!("licence {}: read it first", if licence.is_empty() { "unknown" } else { &licence })
        } else {
            format!("licence {licence}")
        });
    }
    if files.keys().any(|name| name.ends_with(".py")) {
        against.push("brings code of its own: use it only through a library that knows it".to_owned());
    }
    if weights * 1.3 > card {
        against.push(format!("{} GB do not fit on a card now", num::fixed(weights / 1e9, 1)));
    }
    if weights + KEEP_FREE > disk {
        against.push("the disk is too full".to_owned());
    }
    let worth = magnitude(10.0, model.get("downloads"))? + 1.5 * magnitude(1.0, model.get("likes"))?
        - 1.2 * years
        - 1.5 * against.len() as f64
        - if weights == 0.0 { 4.0 } else { 0.0 };
    let given = |key: &str| model.get(key).cloned().unwrap_or_default();
    let rounded = |of, digits| num::round_to(of, digits).map_err(|_unfit| Raised::Python("OverflowError"));
    Ok(Judged {
        id: model.get("id").cloned().ok_or(Raised::Python("KeyError"))?,
        at: given("sha"),
        task: given("pipeline_tag"),
        licence,
        changed: changed.strftime("%Y-%m")?,
        downloads: given("downloads"),
        likes: given("likes"),
        gigabytes: rounded(weights / 1e9, 1)?,
        against,
        worth: rounded(worth, 2)?,
    })
}
