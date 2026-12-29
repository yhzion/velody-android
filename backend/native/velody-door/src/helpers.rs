use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde::Serialize;
use serde_json::{Map, Value, json};
use velody_logic::py::date::DateTime;
use velody_logic::py::raised::Raised;

/// What a rule answered, or what it raised as Python does.
pub(crate) fn answer<T: Serialize>(result: Result<T, Raised>) -> Asked {
    match result {
        Ok(value) => got(value),
        Err(Raised::Python(name)) => Ok(Answer::Raises(name)),
        Err(Raised::Ours(name, words)) => Ok(Answer::Says(name, words)),
        Err(Raised::Pattern(wrong)) => Err(wrong.into()),
    }
}

/// A value of a case file that stands inside a stub, as plain JSON.
pub(crate) fn plain(value: &Value) -> Value {
    Args::from_line(&json!({"args": [value]})).positional.into_iter().next().unwrap_or_default()
}

/// What a stub of a case answers or holds under `name`.
pub(crate) fn stubbed(value: &Value, name: &str) -> Result<Value, NotAsked> {
    value.get("$stub").and_then(|stub| stub.get(name)).map(plain).ok_or_else(|| NotAsked(format!("no stub with {name}")))
}

pub(crate) fn now(args: &Args) -> Result<DateTime, NotAsked> {
    DateTime::fromisoformat(&args.now).map_err(|wrong| NotAsked(format!("now: {wrong}")))
}

pub(crate) fn timestamp(args: &Args) -> Result<f64, NotAsked> {
    now(args)?.timestamp().map_err(|wrong| NotAsked(format!("now: {wrong}")))
}

pub(crate) fn map(args: &Args, place: usize, name: &str) -> Result<Map<String, Value>, NotAsked> {
    args.json_keys()?.read(place, name, None)
}

pub(crate) fn raw<'a>(args: &'a Args, place: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

/// `str(value or "")`
pub(crate) fn said(args: &Args, place: usize, name: &str) -> Result<String, NotAsked> {
    let value = raw(args, place, name)?;
    Ok(if velody_logic::py::value::truthy(value) { velody_logic::py::value::str(value) } else { String::new() })
}
