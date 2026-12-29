//! What a job in its box may ask for, from `backend/agent_box.py`: which tools its broker lets through, and what of a request goes on to
//! the language model.

use crate::private_read::TOOLS;
use crate::py::{num, value};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::fmt;

const READS: [&str; 11] =
    ["search_web", "open_page", "find_files", "bring", "computer", "git_log", "rex_tabs", "rex_tab", "rex_screen", "mac_look", "mac_bring"];
/// What of a request goes on to the model; nothing in it makes the proxy or the provider fetch anything. The rest is left out.
const PLAIN: [&str; 8] =
    ["stream", "temperature", "top_p", "max_tokens", "max_completion_tokens", "reasoning_effort", "parallel_tool_calls", "tool_choice"];
const OF_A_MESSAGE: [&str; 5] = ["role", "name", "tool_call_id", "reasoning_content", "reasoning"];
/// What a job that has read his mail or calendar may propose (`agent_acts.PRIVATE_ACTS`),
pub const PRIVATE_ACTS: [&str; 5] = ["cal_add", "cal_change", "cal_delete", "mail", "mail_move"];
/// and what of that needs what it has read (`agent_acts.SEEN_ACTS`).
pub const SEEN_ACTS: [&str; 3] = ["cal_change", "cal_delete", "mail_move"];

/// What a job is, as far as its reach goes.
pub enum Job<'a> {
    /// It reads his mail and calendar, as far as he has let it.
    Private {
        means: &'a [String],
    },
    /// A small errand of her own.
    Chore,
    Open,
}

/// What this job may ask its broker for.
pub fn reach(job: &Job) -> BTreeSet<&'static str> {
    match job {
        Job::Private { means } => {
            let may = |consents: &[&str]| consents.iter().any(|consent| means.iter().any(|mean| mean == consent));
            let mut read: BTreeSet<_> = TOOLS.iter().filter(|(_, consents)| may(consents)).map(|(name, _)| *name).collect();
            if !read.is_empty() {
                // what it proposes is only about his mail and calendar, and he presses for it
                read.insert("propose");
            }
            read
        }
        Job::Chore => BTreeSet::from(["search_web", "open_page"]),
        Job::Open => READS.into_iter().chain(["phone", "progress", "propose"]).collect(),
    }
}

/// Why a request does not go on to the model.
#[derive(Debug)]
pub enum Refused {
    /// Something else is asked for, in these words.
    NotOurs(&'static str),
    /// It has not the shape of a request: what Python says when it trips over it.
    Misshapen(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOurs(why) => f.write_str(why),
            Self::Misshapen(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Refused {}

/// The name Python gives the class of a value of JSON.
#[must_use]
pub fn kind_of(of: &Value) -> &'static str {
    match of {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn no_attribute(of: &Value, name: &str) -> Refused {
    Refused::Misshapen(format!("'{}' object has no attribute '{name}'", kind_of(of)))
}

/// `of.keys()`
fn object(of: &Value) -> Result<&Map<String, Value>, Refused> {
    of.as_object().ok_or_else(|| no_attribute(of, "keys"))
}

/// `of.get(..)`
fn asked_for(of: &Value) -> Result<&Map<String, Value>, Refused> {
    of.as_object().ok_or_else(|| no_attribute(of, "get"))
}

/// `of[key]`
fn part_of<'a>(of: &'a Value, key: &str) -> Result<&'a Value, Refused> {
    match of {
        Value::Object(map) => map.get(key).ok_or_else(|| Refused::Misshapen(format!("'{key}'"))),
        Value::String(_) => Err(Refused::Misshapen("string indices must be integers, not 'str'".to_owned())),
        Value::Array(_) => Err(Refused::Misshapen("list indices must be integers or slices, not str".to_owned())),
        other => Err(Refused::Misshapen(format!("'{}' object is not subscriptable", kind_of(other)))),
    }
}

/// `[each(item) for item in of]`: a dict gives its keys and a text its characters, which are texts.
fn listed(of: &Value, each: fn(&Value) -> Result<Value, Refused>) -> Result<Value, Refused> {
    let items: Result<Vec<Value>, Refused> = match of {
        Value::Array(items) => items.iter().map(each).collect(),
        Value::Object(map) => map.keys().map(|key| each(&Value::String(key.clone()))).collect(),
        Value::String(said) => said.chars().map(|c| each(&Value::String(c.to_string()))).collect(),
        other => Err(Refused::Misshapen(format!("'{}' object is not iterable", kind_of(other)))),
    };
    items.map(Value::Array)
}

pub fn plain(given: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    let kept = |(key, value): &(&String, &Value)| keys.contains(&key.as_str()) && !value.is_object() && !value.is_array();
    given.iter().filter(kept).map(|(key, value)| (key.clone(), value.clone())).collect()
}

pub fn message(given: &Value) -> Result<Value, Refused> {
    let message = object(given)?;
    let mut kept = plain(message, &OF_A_MESSAGE);
    let content = match message.get("content") {
        Some(parts @ Value::Array(_)) => listed(parts, part)?,
        Some(text @ Value::String(_)) => text.clone(),
        None | Some(Value::Null) => Value::Null,
        Some(_) => return Err(Refused::NotOurs("content is text or a list")),
    };
    if let Some(calls) = message.get("tool_calls").filter(|calls| value::truthy(calls)) {
        kept.insert("tool_calls".to_owned(), listed(calls, tool_call)?);
    }
    kept.insert("content".to_owned(), content);
    Ok(Value::Object(kept))
}

fn tool_call(call: &Value) -> Result<Value, Refused> {
    let mut kept = plain(object(call)?, &["id", "index"]);
    kept.insert("type".to_owned(), json!("function"));
    kept.insert("function".to_owned(), plain(object(part_of(call, "function")?)?, &["name", "arguments"]).into());
    Ok(Value::Object(kept))
}

pub fn part(given: &Value) -> Result<Value, Refused> {
    match asked_for(given)?.get("type").and_then(Value::as_str) {
        Some("text") => return Ok(json!({"type": "text", "text": value::str(part_of(given, "text")?)})),
        Some("image_url") => {
            let image = part_of(given, "image_url")?;
            if part_of(image, "url")?.as_str().is_some_and(|url| url.starts_with("data:")) {
                return Ok(json!({"type": "image_url", "image_url": plain(object(image)?, &["url", "detail"])}));
            }
        }
        _ => {}
    }
    Err(Refused::NotOurs("only text and pictures that are in the request"))
}

pub fn tool(given: &Value) -> Result<Value, Refused> {
    if asked_for(given)?.get("type").and_then(Value::as_str) != Some("function") {
        return Err(Refused::NotOurs("only tools of the agent itself"));
    }
    let about = part_of(given, "function")?;
    let about = object(about)?;
    let mut function = plain(about, &["name", "description", "strict"]);
    let parameters = about.get("parameters").filter(|given| value::truthy(given)).cloned();
    function.insert("parameters".to_owned(), parameters.unwrap_or_else(|| json!({"type": "object", "properties": {}})));
    Ok(json!({"type": "function", "function": function}))
}

/// A request for the language model with nothing else in it.
pub fn model_request(asked: &Map<String, Value>, models: &[String]) -> Result<Vec<u8>, Refused> {
    let model = asked.get("model").and_then(Value::as_str).filter(|model| models.iter().any(|ours| ours == model));
    let mut kept = Map::from_iter([("model".to_owned(), json!(model.ok_or(Refused::NotOurs("not a model of this job"))?))]);
    kept.extend(plain(asked, &PLAIN));
    let messages = asked.get("messages").ok_or_else(|| Refused::Misshapen("'messages'".to_owned()))?;
    kept.insert("messages".to_owned(), listed(messages, message)?);
    if let Some(Value::Object(options)) = asked.get("stream_options") {
        kept.insert("stream_options".to_owned(), json!({"include_usage": options.get("include_usage") == Some(&Value::Bool(true))}));
    }
    if let Some(tools) = asked.get("tools").filter(|tools| value::truthy(tools)) {
        kept.insert("tools".to_owned(), listed(tools, tool)?);
    }
    Ok(num::json_dumps(&Value::Object(kept), false, false, false).into_bytes())
}
