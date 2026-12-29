use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use velody_logic::py::re::ReError;

/// Why a call cannot be asked through the door: an argument no typed
/// Rust caller could pass.
pub(crate) struct NotAsked(pub String);

/// What a part answers: `?` turns an argument that does not fit, or a pattern that failed, into `not_asked`.
pub(crate) type Asked = Result<Answer, NotAsked>;

impl From<ReError> for NotAsked {
    fn from(wrong: ReError) -> Self {
        NotAsked(format!("pattern failed: {wrong}"))
    }
}

pub(crate) fn value(of: impl Serialize) -> Result<Value, NotAsked> {
    serde_json::to_value(of).map_err(|wrong| NotAsked(wrong.to_string()))
}

pub(crate) fn got(of: impl Serialize) -> Asked {
    value(of).map(Answer::Got)
}

/// How bytes stand in a case.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk.first().copied().unwrap_or(0);
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        result.push(char::from(DIGITS[usize::from(a >> 2)]));
        result.push(char::from(DIGITS[usize::from(((a & 3) << 4) | (b >> 4))]));
        result.push(if chunk.len() > 1 { char::from(DIGITS[usize::from(((b & 15) << 2) | (c >> 6))]) } else { '=' });
        result.push(if chunk.len() > 2 { char::from(DIGITS[usize::from(c & 63)]) } else { '=' });
    }
    result
}

pub(crate) enum Answer {
    Got(Value),
    /// What came back, and the arguments that a caller sees changed afterwards: by their place, an object
    /// with all its fields (`{"0": {...}}` is the object a method was called on).
    After(Value, Map<String, Value>),
    Raises(&'static str),
    /// An exception class of our own, with its words.
    Says(&'static str, String),
    /// `raises` in the language of the cases: `["Wrong", "the words"]`.
    RaisesTagged(Value),
    NotAsked(String),
}

impl Answer {
    pub(crate) fn into_json(self) -> Value {
        match self {
            Answer::Got(value) => json!({"got": value}),
            Answer::After(value, after) => json!({"got": value, "after": after}),
            Answer::Raises(name) => json!({"raises": name}),
            Answer::Says(name, text) => json!({"raises": name, "text": text}),
            Answer::RaisesTagged(value) => json!({"raises": value}),
            Answer::NotAsked(why) => json!({"not_asked": why}),
        }
    }
}

/// The `args` and `kwargs` of one case line, with the defaults of the
/// Python signature applied by the caller through `arg`.
pub(crate) struct Args {
    pub positional: Vec<Value>,
    pub named: Map<String, Value>,
    /// What the clock shows, in the time of this computer: `2026-10-03T14:05:06.500000`. Python was asked with the same.
    pub now: String,
    /// One of the dicts has a key that is no text: it stands here as a list of pairs.
    odd_keys: bool,
}

/// Whether a dict of the case has a key that is no text.
pub(crate) fn odd_keys(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(odd_keys),
        Value::Object(fields) => {
            let pairs = fields.get("$dict").and_then(Value::as_array);
            let odd = |pair: &Value| pair.get(0).is_some_and(|key| key.is_object() && key.get("$str").is_none());
            pairs.is_some_and(|pairs| pairs.iter().any(odd)) || fields.values().any(odd_keys)
        }
        _ => false,
    }
}

impl Args {
    pub(crate) fn from_line(line: &Value) -> Args {
        let args = line.get("args").and_then(Value::as_array).into_iter().flatten().map(plain).collect();
        let named = line.get("kwargs").and_then(Value::as_object).into_iter().flatten().map(|(k, v)| (k.clone(), plain(v))).collect();
        Args { positional: args, named, now: now(line), odd_keys: odd_keys(line) }
    }

    pub(crate) fn from_song_line(line: &Value) -> Args {
        let mut args = Self::tagged(line);
        for arg in args.positional.iter_mut().chain(args.named.values_mut()) {
            *arg = song_value(arg);
        }
        args
    }

    /// The arguments as they stand in the line, for a part that tells an `$int` from a `$float`.
    pub(crate) fn tagged(line: &Value) -> Args {
        let args = line.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
        let named = line.get("kwargs").and_then(Value::as_object).cloned().unwrap_or_default();
        Args { positional: args, named, now: now(line), odd_keys: odd_keys(line) }
    }

    /// For what a model or the web has written as JSON, where every key is a text.
    pub(crate) fn json_keys(&self) -> Result<&Self, NotAsked> {
        if self.odd_keys { Err(NotAsked("a key that is no text".to_owned())) } else { Ok(self) }
    }

    /// The argument as the Rust type it has; `default` when the case omits it.
    pub(crate) fn read<T: DeserializeOwned>(&self, place: usize, name: &str, default: Option<T>) -> Result<T, NotAsked> {
        match self.arg(place, name, None) {
            Some(value) => serde_json::from_value(value.clone()).map_err(|wrong| NotAsked(format!("{name}: {wrong}"))),
            None => default.ok_or_else(|| NotAsked(format!("missing argument {name}"))),
        }
    }

    /// The argument by its place or its name; `default` when the case
    /// omits it. `None` when the case passes nothing at all.
    pub(crate) fn arg<'a>(&'a self, place: usize, name: &str, default: Option<&'a Value>) -> Option<&'a Value> {
        if let Some(value) = self.named.get(name) {
            return Some(value);
        }
        if let Some(value) = self.positional.get(place) {
            return Some(value);
        }
        default
    }

    pub(crate) fn text(&self, place: usize, name: &str) -> Result<String, NotAsked> {
        let value = self.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?;
        match value {
            Value::String(text) => Ok(text.clone()),
            other => Err(NotAsked(format!("{name} is not a string: {other}"))),
        }
    }
    pub(crate) fn integer(&self, place: usize, name: &str, default: Option<i64>) -> Result<i64, NotAsked> {
        if self.named.contains_key(name) || place < self.positional.len() {
            let Some(value) = self.arg(place, name, None) else {
                return Err(NotAsked(format!("missing argument {name}")));
            };
            return match value {
                Value::Number(number) => number
                    .as_i64()
                    .or_else(|| number.as_u64().and_then(|v| i64::try_from(v).ok()))
                    .ok_or_else(|| NotAsked(format!("{name} is not an integer: {value}"))),
                other => Err(NotAsked(format!("{name} is not an integer: {other}"))),
            };
        }
        default.ok_or_else(|| NotAsked(format!("missing argument {name}")))
    }

    pub(crate) fn number(&self, place: usize, name: &str) -> Result<f64, NotAsked> {
        let value = self.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?;
        match value {
            Value::Number(number) => number.as_f64().ok_or_else(|| NotAsked(format!("{name} is not a number: {value}"))),
            Value::Object(map) if map.len() == 1 => match map.get("$float") {
                Some(Value::String(text)) => text.parse::<f64>().map_err(|_error| NotAsked(format!("{name} is not a number: {value}"))),
                _ => Err(NotAsked(format!("{name} is not a number: {value}"))),
            },
            other => Err(NotAsked(format!("{name} is not a number: {other}"))),
        }
    }

    pub(crate) fn flag(&self, place: usize, name: &str, default: bool) -> Result<bool, NotAsked> {
        let fallback = Value::Bool(default);
        let Some(value) = self.arg(place, name, Some(&fallback)) else {
            return Err(NotAsked(format!("missing argument {name}")));
        };
        match value {
            Value::Bool(flag) => Ok(*flag),
            other => Err(NotAsked(format!("{name} is not a boolean: {other}"))),
        }
    }

    pub(crate) fn texts(&self, place: usize, name: &str) -> Result<Vec<String>, NotAsked> {
        let value = self.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?;
        match value {
            Value::Array(items) => items
                .iter()
                .map(|item| match item {
                    Value::String(text) => Ok(text.clone()),
                    other => Err(NotAsked(format!("{name} holds a non-string: {other}"))),
                })
                .collect(),
            other => Err(NotAsked(format!("{name} is not a sequence of strings: {other}"))),
        }
    }

    pub(crate) fn bytes(&self, place: usize, name: &str) -> Result<Vec<u8>, NotAsked> {
        unbase64(&self.text(place, name)?).ok_or_else(|| NotAsked(format!("{name}: not base64")))
    }
}

/// Standard base64 with its padding, as the cases hold bytes.
pub(crate) fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (chunks, remainder) = text.as_bytes().as_chunks::<4>();
    if !remainder.is_empty() {
        return None;
    }
    let mut chunks = chunks.iter();
    let digit = |byte| match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    while let Some(chunk) = chunks.next() {
        let [a, b, c, d] = *chunk;
        let (a, b) = (digit(a)?, digit(b)?);
        out.push((a << 2) | (b >> 4));
        if c == b'=' && d == b'=' && chunks.len() == 0 {
            break;
        }
        let c = digit(c)?;
        out.push((b << 4) | (c >> 2));
        if d == b'=' && chunks.len() == 0 {
            break;
        }
        out.push((c << 6) | digit(d)?);
    }
    Some(out)
}

/// A value of a case file as plain JSON: a tuple, a list or a set is an array, an object of a class the object
/// of its fields, a dict an object (an array of pairs if a key is no text), a date its ISO text, a member of
/// an enum its name. Only a number that JSON cannot hold stays tagged: `{"$float": "nan"}`.
pub(crate) fn plain(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().map(plain).collect(),
        Value::Object(map) => match (map.get("fields"), map.iter().next()) {
            (Some(Value::Object(fields)), _) if map.contains_key("$object") || map.contains_key("$shape") => {
                fields.iter().map(|(k, v)| (k.clone(), plain(v))).collect()
            }
            (None, Some((tag, inner))) if map.len() == 1 => tagged(tag, inner).unwrap_or_else(|| value.clone()),
            _ => map.iter().map(|(k, v)| (k.clone(), plain(v))).collect(),
        },
        other => other.clone(),
    }
}

// Song records use only text keys. Do not turn a mixed-key dictionary into
// a list: the Python rules distinguish the two, even if they ignore extra keys.
fn song_value(value: &Value) -> Value {
    if let Some(map) = value.as_object() {
        if let Some(pairs) = map.get("$dict").and_then(Value::as_array).filter(|_| map.len() == 1) {
            return Value::Object(
                pairs
                    .iter()
                    .filter_map(|pair| {
                        let key = pair.get(0)?.get("$str")?.as_str()?;
                        Some((key.to_owned(), song_value(pair.get(1)?)))
                    })
                    .collect(),
            );
        }
        if let Some(list) = map.get("$list").and_then(Value::as_array).filter(|_| map.len() == 1) {
            return Value::Array(list.iter().map(song_value).collect());
        }
        if map.len() != 1 || map.keys().all(|k| !k.starts_with('$')) {
            return Value::Object(map.iter().map(|(k, v)| (k.clone(), song_value(v))).collect());
        }
        if map.contains_key("$tuple") || map.contains_key("$set") || map.contains_key("$frozenset") {
            return value.clone();
        }
    }
    if let Value::Array(list) = value {
        return Value::Array(list.iter().map(song_value).collect());
    }
    plain(value)
}

fn tagged(tag: &str, inner: &Value) -> Option<Value> {
    match tag {
        "$none" => Some(Value::Null),
        "$bool" | "$int" | "$str" | "$date" | "$datetime" | "$path" | "$bytes" | "$decimal" => Some(inner.clone()),
        "$list" | "$tuple" | "$set" | "$frozenset" => Some(plain(inner)),
        "$float" | "$timedelta" => inner.as_str()?.parse().ok().and_then(serde_json::Number::from_f64).map(Value::Number),
        "$enum" => inner.get(1).cloned(),
        "$dict" => {
            let pairs: Vec<(Value, Value)> = inner.as_array()?.iter().filter_map(|p| Some((plain(p.get(0)?), plain(p.get(1)?)))).collect();
            if pairs.iter().all(|(k, _)| k.is_string()) {
                Some(pairs.into_iter().filter_map(|(k, v)| Some((k.as_str()?.to_owned(), v))).collect())
            } else {
                Some(pairs.into_iter().map(|(k, v)| json!([k, v])).collect())
            }
        }
        _ if tag.starts_with('$') => None,
        _ => Some(json!({ tag: plain(inner) })),
    }
}

fn now(line: &Value) -> String {
    // Same default as kit/v2/port.py::NOON, used only when the case omits the clock.
    match line.get("now") {
        None => "2026-10-03T14:05:06.500000",
        Some(value) => value.as_str().unwrap_or_default(),
    }
    .to_owned()
}
