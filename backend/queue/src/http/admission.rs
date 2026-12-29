use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::{self, Submission};

use super::{AppState, BAD_JSON, Failure, Reply, json, mutate};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    kind: String,
    request: Parameters,
    gpu: i64,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "device")]
    _device: String,
    match_key: String,
    #[serde(default, rename = "replaces")]
    _replaces: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parameters {
    since: String,
    until: String,
    #[serde(default)]
    about: String,
    #[serde(default, rename = "label")]
    _label: String,
    #[serde(default, rename = "asked")]
    _asked: u64,
}

fn check_key(headers: &HeaderMap) -> Reply<&str> {
    let mut keys = headers.get_all("idempotency-key").iter();
    let key = keys.next().and_then(|v| v.to_str().ok());
    key.filter(|k| {
        keys.next().is_none()
            && (1..=128).contains(&k.len())
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
    .ok_or_else(|| Failure::invalid("key"))
}

fn day(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 10 || b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
        return false;
    }
    let number = |part: &[u8]| -> Option<u32> {
        let mut value = 0u32;
        for &c in part {
            if !c.is_ascii_digit() {
                return None;
            }
            value = value
                .checked_mul(10)?
                .checked_add(u32::from(c.checked_sub(b'0')?))?;
        }
        Some(value)
    };
    let (Some(year), Some(month), Some(day)) = (
        b.get(..4).and_then(number),
        b.get(5..7).and_then(number),
        b.get(8..).and_then(number),
    ) else {
        return false;
    };
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let last = match month {
        2 => 28u32.saturating_add(u32::from(leap)),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    year != 0 && (1..=last).contains(&day)
}

/// Only known names can leave in a refusal, even if a member name holds private text.
fn bad_field(value: &Value) -> &'static str {
    let Some(map) = value.as_object() else {
        return "body";
    };
    if map.contains_key("found") {
        return "found";
    }
    for name in ["kind", "title", "device", "match_key"] {
        if map.get(name).is_some_and(|v| !v.is_string())
            || matches!(name, "kind" | "match_key") && !map.contains_key(name)
        {
            return name;
        }
    }
    if !map.get("gpu").is_some_and(Value::is_i64) {
        return "gpu";
    }
    if map
        .get("replaces")
        .is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
    {
        return "replaces";
    }
    let Some(request) = map.get("request") else {
        return "request";
    };
    let Some(req) = request.as_object() else {
        return "request";
    };
    if req
        .keys()
        .any(|k| !matches!(k.as_str(), "since" | "until" | "about" | "label" | "asked"))
    {
        return "request";
    }
    if !req.get("since").is_some_and(Value::is_string)
        || !req.get("until").is_some_and(Value::is_string)
    {
        return "period";
    }
    if req.get("asked").is_some_and(|v| !v.is_u64()) {
        return "asked";
    }
    for name in ["about", "label"] {
        if req.get(name).is_some_and(|v| !v.is_string()) {
            return name;
        }
    }
    "body"
}

fn check_order(body: &[u8], value: &Value) -> Reply<()> {
    if !value.is_object() || !value.get("request").is_some_and(Value::is_object) {
        return Err(Failure::invalid(bad_field(value)));
    }
    let order: Order = serde_json::from_slice(body).map_err(|error| {
        tracing::debug!("order does not read: {error}");
        Failure::invalid(bad_field(value))
    })?;
    let req = &order.request;
    let invalid = if order.kind != "podcast" {
        "kind"
    } else if order.gpu != 0 {
        "gpu"
    } else if !day(&req.since) || !day(&req.until) || req.since > req.until {
        "period"
    } else if req.about.chars().count() > 80 {
        "about_long"
    } else if order.title.chars().count() > 16 {
        "title_long"
    } else if order.match_key.is_empty() {
        "match_key"
    } else if secret_in(value) {
        "secret"
    } else {
        return Ok(());
    };
    Err(Failure::invalid(invalid))
}

/// memory.py's secret patterns, on decoded text so a JSON escape cannot hide a match.
fn secret_in(value: &Value) -> bool {
    match value {
        Value::String(text) => secret(text),
        Value::Array(list) => list.iter().any(secret_in),
        Value::Object(map) => map.iter().any(|(k, v)| secret(k) || secret_in(v)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn secret(text: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let lower = text.to_ascii_lowercase();
    let tail_has = |prefix, n, class: fn(u8) -> bool| {
        text.match_indices(prefix).any(|(i, p): (usize, &str)| {
            text.get(i.saturating_add(p.len())..)
                .unwrap_or("")
                .bytes()
                .take_while(|b| class(*b))
                .take(n)
                .count()
                == n
        })
    };
    if tail_has("sk-", 4, |b| {
        b.is_ascii_alphanumeric() || b"_-".contains(&b)
    }) || tail_has("ghp_", 4, |b| b.is_ascii_alphanumeric())
        || text.match_indices("비밀").any(|(i, p)| {
            text.get(i.saturating_add(p.len())..)
                .unwrap_or("")
                .trim_start()
                .starts_with("번호")
        })
    {
        return true;
    }
    let mut start = true;
    for (i, c) in text.char_indices() {
        if start && word(c) {
            let (raw, folded) = (text.get(i..).unwrap_or(""), lower.get(i..).unwrap_or(""));
            let has = |s: Option<&str>, n, class: fn(u8) -> bool| {
                s.is_some_and(|s| s.bytes().take(n).filter(|b| class(*b)).count() == n)
            };
            if has(raw.strip_prefix("AKIA"), 8, |b| {
                b.is_ascii_uppercase() || b.is_ascii_digit()
            }) || has(folded.strip_prefix("xox"), 2, |b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
            }) {
                return true;
            }
            let assigned = ["password", "passwd", "api", "secret", "access"]
                .into_iter()
                .any(|prefix| {
                    let Some(tail) = folded.strip_prefix(prefix) else {
                        return false;
                    };
                    let tail = match prefix {
                        "api" | "secret" => tail
                            .strip_prefix(['_', '-'])
                            .unwrap_or(tail)
                            .strip_prefix("key"),
                        "access" => tail
                            .strip_prefix(['_', '-'])
                            .unwrap_or(tail)
                            .strip_prefix("token"),
                        _ => Some(tail),
                    };
                    tail.is_some_and(|s| s.trim_start().starts_with([':', '=']))
                });
            let hex = raw.split(|c| !word(c)).next().unwrap_or_default();
            if assigned || (hex.len() >= 40 && hex.bytes().all(|b| b.is_ascii_hexdigit())) {
                return true;
            }
        }
        start = !word(c);
    }
    false
}

#[derive(Serialize)]
struct Accepted {
    id: String,
    merged: bool,
    replaced: Vec<String>,
}

pub(super) fn post(app: &AppState, headers: &HeaderMap, body: &[u8]) -> Reply {
    let value: Value =
        serde_json::from_slice(if body.is_empty() { b"{}" } else { body }).map_err(|error| {
            tracing::debug!("order body is not JSON: {error}");
            BAD_JSON
        })?;
    let key = check_key(headers)?;
    check_order(body, &value)?;
    let submission = Submission::read(&value);
    let answer = mutate(app, None, |conn| store::admit(conn, key, submission))?;
    if answer.changed {
        app.wake();
        // A merge closed a revision of its job; a replacement ended others.
        let merged = answer.merged.then_some(&answer.id);
        for job in merged.into_iter().chain(&answer.replaced) {
            app.runner.sweep_soon(job);
        }
    }
    Ok(json(
        if answer.merged || answer.again {
            200
        } else {
            201
        },
        Accepted {
            id: answer.id,
            merged: answer.merged,
            replaced: answer.replaced,
        },
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// `asked` may be left out; anything else than a second is refused by its name.
    #[test]
    fn asked_is_an_optional_unsigned_number() {
        let check = |asked: Option<Value>| {
            let mut body = json!({"kind": "podcast", "gpu": 0, "match_key": "m",
                "request": {"since": "2026-12-21", "until": "2026-12-27"}});
            if let Some(asked) = asked {
                body["request"]["asked"] = asked;
            }
            check_order(body.to_string().as_bytes(), &body)
                .map_err(|refused| serde_json::to_value(refused).unwrap()["message"].clone())
        };
        assert_eq!(check(None), Ok(()));
        assert_eq!(check(Some(json!(1_798_340_400_u64))), Ok(()));
        for wrong in [json!(-1), json!(1.5), json!("1798340400"), Value::Null] {
            assert_eq!(
                check(Some(wrong.clone())),
                Err(json!("asked")),
                "asked {wrong}"
            );
        }
    }
}
