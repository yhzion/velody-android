//! What the writer of a podcast is given of the archive, from `backend/podcast.py`.

use crate::py::text;
use serde::Deserialize;

/// Of the archive the writer gets the newest so much.
const GIVEN_CHARS: usize = 14_000;

#[derive(Deserialize)]
pub struct Task {
    pub at: String,
    pub order: String,
    pub state: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub result: Option<String>,
}

#[derive(Deserialize)]
pub struct Talk {
    pub at: String,
    pub boss: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub velody: Option<String>,
}

#[derive(Deserialize)]
pub struct Archive {
    pub tasks: Vec<Task>,
    pub talks: Vec<Talk>,
}

/// The newest of the archive that fits, in the order in which it happened.
pub fn material(label: &str, found: &Archive) -> String {
    let after = |mark: &str, said: &Option<String>, most| match said.as_deref() {
        Some(said) if !said.is_empty() => format!("{mark}{}", text::slice_chars(said, None, Some(most))),
        _ => String::new(),
    };
    let tasks = found.tasks.iter().map(|t| format!("[{}] 맡긴 일: {} ({}){}", t.at, t.order, t.state, after(" 결과: ", &t.result, 800)));
    let talks = found.talks.iter().map(|t| format!("[{}] 보스: {}{}", t.at, t.boss, after(" / 벨로디: ", &t.velody, 400)));
    let mut left = GIVEN_CHARS;
    let mut newest = |rows: Vec<String>| {
        let mut kept = 0;
        for row in rows.iter().rev() {
            let chars = text::len_chars(row);
            if chars > left {
                break;
            }
            left = left.saturating_sub(chars);
            kept = usize::saturating_add(kept, 1);
        }
        rows.get(rows.len().saturating_sub(kept)..).unwrap_or_default().join("\n")
    };
    let (tasks, talks) = (newest(tasks.collect()), newest(talks.collect())); // work first: it is what he asked for
    format!("기간: {label}\n\n맡긴 일:\n{tasks}\n\n나눈 말:\n{talks}")
}
