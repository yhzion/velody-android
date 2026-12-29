//! Which task of the development loop new words of the boss belong to, and what he is shown of all tasks, from
//! `backend/coordinator.py`. A model reads the list of tasks, and what it says is taken only when it names one of them.

use crate::phrases::Patterns;
use crate::py::{
    raised::{Result, re},
    text, value,
};
use serde::Deserialize;
use serde_json::{Map, Value};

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

/// Where his new words go.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// A task of their own, built after the task `after`, or at once for "".
    New {
        after: String,
    },
    Join(String),
    /// He is asked whether they join it.
    Ask(String),
}

/// What the model is asked when there are tasks that are not over.
pub fn route_prompt(order: &str, tasks: &[Task]) -> String {
    format!(
        "Work on the 벨로디 app is split into tasks. Decide where the boss's new request belongs.\nTasks:\n{}\n\nNew request (Korean): {order}\n\nAnswer {{\"do\": \"join\"|\"ask\"|\"new\", \"task\": number or null}}.\njoin: it changes, corrects or extends the very thing that task is about (same screen part or same feature).\nask: it may well belong to that task, but the boss could also mean a separate piece of work.\nnew: it is about something else. Set \"task\" only if the new work edits the same part as that task and must be built after it.",
        listed(tasks)
    )
}

/// The task with the number the model has written; `true` is the first, as in Python.
fn numbered<'a>(tasks: &'a [Task], number: &Value) -> Option<&'a Task> {
    let at = usize::try_from(value::int(number)?).ok()?.checked_sub(1)?;
    tasks.get(at)
}

pub fn routed(found: &Map<String, Value>, tasks: &[Task]) -> Route {
    let Some(task) = found.get("task").and_then(|number| numbered(tasks, number)) else { return Route::New { after: String::new() } };
    let id = task.id.clone();
    match found.get("do").and_then(Value::as_str) {
        Some("join") => Route::Join(id),
        Some("ask") => Route::Ask(id),
        _ => Route::New { after: id },
    }
}

/// What the model is asked to find those that want the very same thing.
pub fn twins_prompt(tasks: &[Task]) -> String {
    format!(
        "These tasks each made their own pull request. List the groups that ask for the same change, so that only one of a group should be applied. Tasks that merely touch the same screen are no group.\n{}\n\nAnswer {{\"groups\": [[numbers], ...]}}; an empty list when there are none.",
        listed(tasks)
    )
}

/// For each task the others of its group, so that applying one closes the rest; a task named again takes the later group.
/// `None` for an answer whose groups cannot be gone through (Python's `TypeError`).
pub fn twins(found: &Map<String, Value>, tasks: &[Task]) -> Option<Vec<(String, Vec<String>)>> {
    let groups = match found.get("groups").filter(|groups| value::truthy(groups)) {
        Some(Value::Array(groups)) => groups.as_slice(),
        Some(Value::Number(_) | Value::Bool(_)) => return None,
        _ => &[],
    };
    let mut result = Vec::new();
    for group in groups.iter().filter_map(Value::as_array) {
        let ids: Vec<&str> = group.iter().filter_map(|number| numbered(tasks, number)).map(|task| task.id.as_str()).collect();
        for one in &ids {
            let others = ids.iter().filter(|other| *other != one).map(|&other| other.to_owned()).collect();
            result.push(((*one).to_owned(), others));
        }
    }
    Some(result)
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tasks() -> Vec<Task> {
        ["a", "b"].map(|id| Task { id: id.to_owned(), request: format!("request {id}"), ..Task::default() }).into()
    }

    /// A number that names no task changes none: the wish becomes one of its own.
    #[test]
    fn only_a_task_that_is_there_takes_the_words() {
        let to = |found: Value| routed(found.as_object().expect("a map"), &tasks());
        assert_eq!(to(json!({"do": "join", "task": 2})), Route::Join("b".to_owned()));
        assert_eq!(to(json!({"do": "ask", "task": 1})), Route::Ask("a".to_owned()));
        assert_eq!(to(json!({"do": "other", "task": 1})), Route::New { after: "a".to_owned() });
        for none in [json!({"do": "join", "task": 3}), json!({"do": "join", "task": 0}), json!({"do": "join", "task": "1"})] {
            assert_eq!(to(none), Route::New { after: String::new() });
        }
    }

    #[test]
    fn a_group_closes_each_other() {
        let found = json!({"groups": [[1, 2, 7], "x"]});
        let found = found.as_object().expect("a map");
        let expected = [("a", "b"), ("b", "a")].map(|(one, other)| (one.to_owned(), vec![other.to_owned()]));
        assert_eq!(twins(found, &tasks()).as_deref(), Some(expected.as_slice()));
        assert_eq!(twins(json!({"groups": 2}).as_object().expect("a map"), &tasks()), None);
    }
}
