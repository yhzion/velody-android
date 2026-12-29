//! What Python does with a value of JSON, whatever it is: for the dicts that come from a model, a page or the web and that are
//! read loosely. What has a shape of its own gets a struct instead.

use super::num::{self, NumError};
use super::text;
use serde_json::Value;

/// `if value:`
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(is) => *is,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `a == b`: numbers by their worth (`True` is 1), and dicts whatever their order.
pub fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b)),
        (Value::Object(a), Value::Object(b)) => equal_object(a, b),
        _ => match (number(a), number(b)) {
            (Some(a), Some(b)) => a == b,
            _ => a == b,
        },
    }
}

/// [`equal`] of two dicts.
pub fn equal_object(a: &serde_json::Map<String, Value>, b: &serde_json::Map<String, Value>) -> bool {
    a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| equal(a, b)))
}

/// `map.get(key) or None`
pub fn some<'v>(value: &'v Value, key: &str) -> Option<&'v Value> {
    value.get(key).filter(|value| truthy(value))
}

/// `str(value)`
pub fn str(value: &Value) -> String {
    if let Value::String(text) = value { text.clone() } else { repr(value) }
}

/// `items[from:to]`: a negative bound counts from the end, and what lies outside is cut off.
pub fn slice<T>(items: &[T], from: i128, to: i128) -> &[T] {
    let len = i128::try_from(items.len()).unwrap_or(i128::MAX);
    let bound = |at: i128| usize::try_from(if at < 0 { at.saturating_add(len) } else { at }.clamp(0, len)).unwrap_or(0);
    items.get(bound(from)..bound(to)).unwrap_or_default()
}

/// `str(value or fallback)`: what is missing or false reads `fallback`.
pub fn str_or(value: Option<&Value>, fallback: &str) -> String {
    value.filter(|value| truthy(value)).map_or_else(|| fallback.to_owned(), self::str)
}

/// `repr(value)`
pub fn repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(n) if n.is_f64() => n.as_f64().map(num::float_str).unwrap_or_default(),
        Value::Number(n) => n.to_string(),
        Value::String(text) => text::repr_str(text),
        Value::Array(items) => format!("[{}]", items.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => {
            format!(
                "{{{}}}",
                map.iter().map(|(key, value)| format!("{}: {}", text::repr_str(key), repr(value))).collect::<Vec<_>>().join(", ")
            )
        }
    }
}

/// The number that Python reckons with: `True` is 1. A text is none.
pub fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(is) => Some(f64::from(*is)),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// A whole number, as `isinstance(value, int)` has it: `True` is one, 2.0 is none.
pub fn int(value: &Value) -> Option<i128> {
    match value {
        Value::Bool(is) => Some(i128::from(*is)),
        Value::Number(n) => n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from)),
        _ => None,
    }
}

/// `round(value)`; nothing for what is no number.
pub fn round(value: &Value) -> Option<Result<i128, NumError>> {
    int(value).map(Ok).or_else(|| number(value).map(num::round))
}

/// `str(map.get(key) or "")`
pub fn said(map: &serde_json::Map<String, Value>, key: &str) -> String {
    map.get(key).filter(|value| truthy(value)).map(str).unwrap_or_default()
}
