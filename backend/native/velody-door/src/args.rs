use serde_json::{Map, Value};

/// Why a call cannot be asked through the door: an argument no typed
/// Rust caller could pass.
pub struct NotAsked(pub String);

pub enum Answer {
    Got(Value),
    Raises(&'static str),
    NotAsked(String),
}

impl Answer {
    pub fn into_json(self) -> Value {
        match self {
            Answer::Got(value) => serde_json::json!({"got": value}),
            Answer::Raises(name) => serde_json::json!({"raises": name}),
            Answer::NotAsked(why) => serde_json::json!({"not_asked": why}),
        }
    }
}

/// The `args` and `kwargs` of one case line, with the defaults of the
/// Python signature applied by the caller through `arg`.
pub struct Args {
    pub positional: Vec<Value>,
    pub named: Map<String, Value>,
}

impl Args {
    pub fn from_line(line: &Value) -> Args {
        let args = line.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
        let named = line.get("kwargs").and_then(Value::as_object).cloned().unwrap_or_default();
        Args { positional: args, named }
    }

    /// The argument by its place or its name; `default` when the case
    /// omits it. `None` when the case passes nothing at all.
    pub fn arg<'a>(&'a self, place: usize, name: &str, default: Option<&'a Value>) -> Option<&'a Value> {
        if let Some(value) = self.named.get(name) {
            return Some(value);
        }
        if let Some(value) = self.positional.get(place) {
            return Some(value);
        }
        default
    }

    /// Unwrap the tagged case format (`{"$float": "0.5"}`, `{"$tuple": [...]}`)
    /// into the plain value it stands for.
    pub fn plain(value: &Value) -> &Value {
        if let Value::Object(map) = value
            && map.len() == 1
        {
            if let Some(inner) = map.get("$list").or_else(|| map.get("$tuple")).or_else(|| map.get("$set")) {
                return inner;
            }
            if let Some(inner) = map.get("$str").or_else(|| map.get("$int")).or_else(|| map.get("$bool")) {
                return inner;
            }
        }
        value
    }

    pub fn text(&self, place: usize, name: &str) -> Result<String, NotAsked> {
        let value = self.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?;
        match Args::plain(value) {
            Value::String(text) => Ok(text.clone()),
            other => Err(NotAsked(format!("{name} is not a string: {other}"))),
        }
    }
    pub fn integer(&self, place: usize, name: &str, default: Option<i64>) -> Result<i64, NotAsked> {
        if self.named.contains_key(name) || place < self.positional.len() {
            let Some(value) = self.arg(place, name, None) else {
                return Err(NotAsked(format!("missing argument {name}")));
            };
            return match Args::plain(value) {
                Value::Number(number) => number
                    .as_i64()
                    .or_else(|| number.as_u64().and_then(|v| i64::try_from(v).ok()))
                    .ok_or_else(|| NotAsked(format!("{name} is not an integer: {value}"))),
                other => Err(NotAsked(format!("{name} is not an integer: {other}"))),
            };
        }
        default.ok_or_else(|| NotAsked(format!("missing argument {name}")))
    }

    pub fn number(&self, place: usize, name: &str) -> Result<f64, NotAsked> {
        let value = self.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?;
        match Args::plain(value) {
            Value::Number(number) => number.as_f64().ok_or_else(|| NotAsked(format!("{name} is not a number: {value}"))),
            Value::Object(map) if map.len() == 1 => match map.get("$float") {
                Some(Value::String(text)) => text.parse::<f64>().map_err(|_| NotAsked(format!("{name} is not a number: {value}"))),
                _ => Err(NotAsked(format!("{name} is not a number: {value}"))),
            },
            other => Err(NotAsked(format!("{name} is not a number: {other}"))),
        }
    }

    pub fn flag(&self, place: usize, name: &str, default: bool) -> Result<bool, NotAsked> {
        let fallback = Value::Bool(default);
        let Some(value) = self.arg(place, name, Some(&fallback)) else {
            return Err(NotAsked(format!("missing argument {name}")));
        };
        match Args::plain(value) {
            Value::Bool(flag) => Ok(*flag),
            other => Err(NotAsked(format!("{name} is not a boolean: {other}"))),
        }
    }

    pub fn texts(&self, place: usize, name: &str) -> Result<Vec<String>, NotAsked> {
        let value = self.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?;
        match Args::plain(value) {
            Value::Array(items) => items
                .iter()
                .map(|item| match Args::plain(item) {
                    Value::String(text) => Ok(text.clone()),
                    other => Err(NotAsked(format!("{name} holds a non-string: {other}"))),
                })
                .collect(),
            other => Err(NotAsked(format!("{name} is not a sequence of strings: {other}"))),
        }
    }
}
