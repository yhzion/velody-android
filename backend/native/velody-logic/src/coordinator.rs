//! What he is shown of the tasks of the development loop, from `backend/coordinator.py`. Which task new words belong to is a model's answer
//! and stays in Python.

use crate::phrases::Patterns;
use crate::py::{
    raised::{Result, re},
    text,
};
use serde::Deserialize;
use serde_json::Value;

/// The fields of a `DevTask` that are shown.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Task {
    pub id: String,
    pub stage: String,
    pub request: String,
    pub waiting: Vec<String>,
    pub summary: Option<String>,
    pub after: String,
    pub left: Vec<String>,
    pub unaccounted: bool,
    pub unsure: bool,
    pub unchecked: bool,
    pub error: String,
    pub twins: Vec<String>,
    pub said: Vec<Value>,
    pub repo: Value,
    pub pr_number: Value,
    pub branch: Value,
    pub round: Value,
    pub approval_head: Value,
}

fn first(said: &str, most: i64) -> String {
    text::slice_chars(said, None, Some(most))
}

fn state(stage: &str) -> &str {
    match stage {
        "queued" => "waiting for another task",
        "implementing" => "being built now",
        "reviewing" => "built, being reviewed",
        "awaiting_approval" => "built, waits for the boss's decision",
        "failed" => "gave up, its pull request is still open",
        other => other,
    }
}

/// The tasks as the model that sorts his words reads them.
pub fn listed(tasks: &[Task]) -> String {
    let one = |(n, task): (usize, &Task)| {
        let added: String = task.waiting.iter().map(|words| format!(" / added: {}", first(words, 120))).collect();
        let done = task.summary.as_deref().filter(|done| !done.is_empty());
        let done = done.map(|done| format!(" / done: {}", first(done, 200))).unwrap_or_default();
        format!("{}. [{}] {}{added}{done}", n.saturating_add(1), state(&task.stage), first(&task.request, 200))
    };
    tasks.iter().enumerate().map(one).collect::<Vec<_>>().join("\n")
}

/// What is to be decided, in one line: what the change does as its implementer has put it (the first sentence, without the version),
/// else his own words.
pub fn line(patterns: &Patterns, task: &Task) -> Result<String> {
    let told = match &task.summary {
        Some(summary) if task.stage != "asked" => re!(r"\s*\(\d+(?:\.\d+)+\)").sub("", summary)?,
        _ => String::new(),
    };
    let said = patterns.sentences(text::strip(&told)).into_iter().next().filter(|said| !said.is_empty());
    let said = said.unwrap_or_else(|| task.request.clone());
    Ok(if text::len_chars(&said) <= 90 { said } else { text::rstrip(&first(&said, 89)).to_owned() + "…" })
}

/// Those that are closed when it is applied, by their place. One that may have been merged is not among them.
pub fn twins_of(task: &Task, tasks: &[Task]) -> Vec<usize> {
    let closes =
        |other: &Task| task.twins.contains(&other.id) && matches!(other.stage.as_str(), "awaiting_approval" | "failed") && !other.unsure;
    tasks.iter().enumerate().filter(|(_, other)| closes(other)).map(|(at, _)| at).collect()
}

/// What he has to know of the review before he decides; nothing when all that it has found is mended.
pub fn what_is_left(task: &Task) -> String {
    let mut said = String::new();
    if !task.left.is_empty() {
        said = format!("검토에서 나온 지적 {}개는 고치지 않았어요. ", task.left.len());
    }
    if task.unaccounted {
        said.push_str("검토에서 지적이 나왔는데, 고쳤는지는 확인하지 못했어요. ");
    }
    said
}

/// What he reads of the first decision that waits.
pub fn card_text(task: &Task, tasks: &[Task], why: &str) -> String {
    let asked = first(&task.request, 80);
    if task.stage == "asked" {
        let other = tasks.iter().find(|other| other.id == task.after).map_or("", |other| other.request.as_str());
        return format!("'{asked}'\n'{}' 작업에 더할까요, 따로 할까요?", first(other, 60));
    }
    let mut lines = vec![format!("'{asked}'")];
    lines.extend(task.summary.iter().filter(|summary| !summary.is_empty()).cloned());
    if task.unsure {
        lines.push(task.error.clone());
    } else if !why.is_empty() || task.stage == "failed" && !task.error.is_empty() {
        lines.push(format!("아직 적용하지 못했어요: {}", if why.is_empty() { &task.error } else { why }));
    }
    if task.unchecked {
        lines.push("검토하지 못한 변경이에요.".to_owned());
    }
    let told = what_is_left(task);
    let told = text::strip(&told);
    if !told.is_empty() {
        lines.push(told.to_owned());
        lines.extend(task.left.iter().map(|one| format!("· {one}")));
    }
    let quoted =
        |words: &mut dyn Iterator<Item = &str>, most| words.map(|words| format!("'{}'", first(words, most))).collect::<Vec<_>>().join(", ");
    if !task.waiting.is_empty() {
        lines.push(format!("아직 담기지 않은 말: {}", quoted(&mut task.waiting.iter().map(String::as_str), 60)));
    }
    if !task.unsure {
        let same = twins_of(task, tasks);
        if !same.is_empty() {
            let mut requests = same.iter().filter_map(|at| tasks.get(*at)).map(|other| other.request.as_str());
            lines.push(format!("같은 일: {} (이것을 적용하면 닫아요)", quoted(&mut requests, 40)));
        }
    }
    lines.join("\n")
}
