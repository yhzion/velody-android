use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::{answer, plain, raw};
use serde_json::{Map, Value};
use std::sync::LazyLock;
use velody_logic::coordinator::{self, Task};
use velody_logic::phrases::Patterns;

static PHRASES: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

/// A task of a case: a stub with the fields of a `DevTask`.
fn task(of: &Value) -> Result<Task, NotAsked> {
    let fields = of.get("$stub").and_then(Value::as_object).ok_or_else(|| NotAsked("a task is a stub".to_owned()))?;
    let fields: Map<String, Value> = fields.iter().map(|(key, value)| (key.clone(), plain(value))).collect();
    serde_json::from_value(Value::Object(fields)).map_err(|wrong| NotAsked(wrong.to_string()))
}

/// The tasks of a case, and each as it stands there.
fn tasks(args: &Args, place: usize) -> Result<(Vec<Task>, &[Value]), NotAsked> {
    let written = raw(args, place, "tasks")?.as_array().ok_or_else(|| NotAsked("tasks are a list".to_owned()))?;
    Ok((written.iter().map(task).collect::<Result<_, _>>()?, written))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let one = || task(raw(args, 0, "task")?);
    match name {
        "_listed" => got(coordinator::listed(&tasks(args, 0)?.0)),
        "line" => answer(coordinator::line(PHRASES.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?, &one()?)),
        "proposal" => {
            let task = one()?;
            got((task.repo, task.pr_number, task.branch, task.round, task.approval_head, task.said))
        }
        "twins_of" => {
            let (tasks, written) = tasks(args, 1)?;
            got(coordinator::twins_of(&one()?, &tasks).into_iter().filter_map(|at| written.get(at)).collect::<Vec<_>>())
        }
        "what_is_left" => got(coordinator::what_is_left(&one()?)),
        "card_text" => got(coordinator::card_text(&one()?, &tasks(args, 1)?.0, &args.text(2, "why")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
