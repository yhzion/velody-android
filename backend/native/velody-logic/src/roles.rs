//! The pure parts of `backend/roles.py`: which model answers for a role, and the object in what it wrote.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// One model of a pool in `model_roles.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub thinks_with: Option<String>,
    pub finished_thought: Option<String>,
    pub timeout: Option<f64>,
}

/// No model of a pool gave an answer: what is said, and why each of them did not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoleError {
    #[serde(skip_serializing, default)]
    pub message: String,
    pub attempts: Vec<String>,
}

/// The first JSON object in a text. Half an emoji (`"\ud83d"`) and `NaN` make it no object here; Python takes both.
pub fn extract_json_object(text: &str) -> Option<Value> {
    text.match_indices('{').find_map(|(at, _)| {
        let mut read = serde_json::Deserializer::from_str(text.get(at..)?);
        Value::deserialize(&mut read).ok().filter(Value::is_object)
    })
}

pub fn skips_thought(entry: &Entry, thinks: bool, refused: &BTreeSet<String>) -> bool {
    entry.finished_thought.as_deref() == Some(&entry.model) && !thinks && !refused.contains(&entry.model)
}

pub fn effort(entry: &Entry, thinks: bool) -> Option<&str> {
    let with = entry.thinks_with.as_deref().filter(|with| thinks && !with.is_empty());
    with.or(entry.reasoning_effort.as_deref())
}
