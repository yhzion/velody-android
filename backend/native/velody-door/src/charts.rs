use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::{Map, Value};
use velody_logic::charts::{self as c, ChartError};

fn answer(result: Result<impl serde::Serialize, ChartError>) -> Asked {
    match result {
        Ok(v) => got(v),
        Err(e) => Ok(Answer::Raises(e.name())),
    }
}

// Chart facts can contain arbitrary dictionary keys even though lookups use text keys.
const KEY: &str = "\0chart-key:";

fn chart_input(node: &Value) -> Value {
    match node {
        Value::Object(map) if map.len() == 1 && map.contains_key("$dict") => {
            let Some(pairs) = node.get("$dict").and_then(Value::as_array) else { return node.clone() };
            let mut out = Map::new();
            for pair in pairs {
                let Some((key, value)) = pair.as_array().and_then(|p| match p.as_slice() {
                    [k, v] => Some((k, v)),
                    _ => None,
                }) else {
                    continue;
                };
                let key = if let Some(key) = key.get("$str").and_then(Value::as_str).filter(|key| !key.starts_with(KEY)) {
                    key.to_owned()
                } else {
                    let plain = Args::from_line(&serde_json::json!({"args":[key]}));
                    format!("{KEY}{}", plain.positional.first().unwrap_or(&Value::Null))
                };
                out.insert(key, chart_input(value));
            }
            Value::Object(out)
        }
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), chart_input(v))).collect()),
        Value::Array(items) => Value::Array(items.iter().map(chart_input).collect()),
        other => other.clone(),
    }
}

fn chart_output(node: Value) -> Value {
    match node {
        Value::Object(map) if map.keys().any(|key| key.starts_with(KEY)) => Value::Array(
            map.into_iter()
                .map(|(k, v)| {
                    let key = k.strip_prefix(KEY).and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::String(k));
                    Value::Array(vec![key, chart_output(v)])
                })
                .collect(),
        ),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, chart_output(v))).collect()),
        Value::Array(items) => Value::Array(items.into_iter().map(chart_output).collect()),
        other => other,
    }
}

pub(crate) fn call_line(name: &str, line: &Value) -> Asked {
    let original = Args::tagged(line);
    let input = serde_json::json!({"args": original.positional.iter().map(chart_input).collect::<Vec<_>>(),
        "kwargs": original.named.iter().map(|(k,v)| (k.clone(),chart_input(v))).collect::<Map<_,_>>()});
    match call(name, &Args::from_line(&input))? {
        Answer::Got(value) if name == "_skies" => Ok(Answer::Got(chart_output(value))),
        answer => Ok(answer),
    }
}

pub(crate) fn call(name: &str, a: &Args) -> Asked {
    let s = |i, k| a.read::<String>(i, k, None);
    let n = |i, k| a.number(i, k);
    let obj = |i, k| a.read::<Map<String, Value>>(i, k, None);
    match name {
        "said" => got(c::said(n(0, "v")?)),
        "_wide" => got(c::_wide(&s(0, "text")?)),
        "_text" => got(c::_text(
            n(0, "x")?,
            n(1, "y")?,
            &s(2, "text")?,
            n(3, "size")?,
            &a.read(4, "anchor", Some("start".to_owned()))?,
            a.read(5, "strength", Some(1.0))?,
            a.read(6, "weight", Some(500))?,
        )),
        "_rule" => got(c::_rule(n(0, "x")?, n(1, "y")?, n(2, "x2")?, n(3, "y2")?, &a.read(4, "strength", None)?)),
        "at_foot" => answer(c::at_foot(&a.read::<Vec<f64>>(0, "steps", None)?, n(1, "low")?)),
        "ticks" => answer(c::ticks(n(0, "low")?, n(1, "high")?, a.read(2, "most", Some(5))?)),
        "of" => answer(c::of(&s(0, "ask")?, &obj(1, "data")?)),
        "_skies" => got(c::_skies(&obj(0, "data")?)),
        "_row" => answer(c::_row(&s(0, "ask")?)),
        "_day" => got(c::_day(&a.read(0, "stamp", None)?)),
        "_moment" => answer(c::_moment(&s(0, "stamp")?, a.read(1, "first", None)?)),
        "_hours" => answer(c::_hours(&obj(0, "sky")?, &a.read::<Vec<String>>(1, "keys", None)?)),
        "_weather" => answer(c::_weather(&s(0, "ask")?, &obj(1, "data")?)),
        "_week" => answer(c::_week(&obj(0, "sky")?, &s(1, "place")?, &s(2, "name")?, &a.read::<Vec<String>>(3, "keys", None)?)),
        "_won" => got(c::_won(&s(0, "unit")?)),
        "_called" => got(c::_called(&obj(0, "quote")?)),
        "_money" => answer(c::_money(&obj(0, "data")?)),
        "_sources" => got(c::_sources(&a.read::<Vec<Map<String, Value>>>(0, "rows", None)?)),
        "_compared" => answer(c::_compared(&obj(0, "data")?)),
        "_bars" => answer(c::_bars(&s(0, "title")?, &a.read::<Vec<(String, String, String)>>(1, "rows", None)?)),
        "words" => answer(c::words(&s(0, "ask")?, &obj(1, "data")?)),
        "_open_end" => got(c::_open_end(&s(0, "word")?)),
        "_is" => got(c::_is(&s(0, "sky")?)),
        "_degrees" => got(c::_degrees(n(0, "v")?)),
        "_clock" => got(c::_clock(a.read(0, "t", None)?)),
        "_sky_words" => answer(c::_sky_words(&s(0, "ask")?, &obj(1, "sky")?)),
        "_price_words" => answer(c::_price_words(&obj(0, "quote")?)),
        "cue" => answer(c::cue(&a.read(0, "chart", None)?, &s(1, "name")?, &s(2, "place")?, a.read(3, "size", None)?)),
        "_panel" => answer(c::_panel(&a.read(0, "p", None)?, n(1, "w")?, n(2, "h")?, n(3, "letter")?)),
        "_bar_rows" => answer(c::_bar_rows(&a.read(0, "p", None)?, n(1, "w")?, n(2, "top")?, n(3, "h")?, n(4, "letter")?)),
        "_line" | "_columns" => Err(NotAsked("axis mapping is a Rust closure, not JSON".into())),
        "asks_for_one" => answer(c::asks_for_one(&s(0, "brief")?)),
        "_attrs" => answer(c::_attrs(&s(0, "text")?)),
        "_nodes" => answer(c::_nodes(&s(0, "kind")?, &a.read(1, "a", None)?)),
        "fake" => answer(c::fake(&s(0, "cue")?)),
        "_unfilled" => answer(c::_unfilled(&s(0, "cue")?, a.read(1, "at", None)?)),
        "typeset" => answer(c::typeset(&a.read(0, "cue", None)?, &s(1, "place")?, a.read(2, "size", None)?, &a.read(3, "fonts", None)?)),
        "_bold" => answer(c::_bold(&s(0, "line")?, &s(1, "color")?)),
        _ => Err(NotAsked(format!("not ported: charts.{name}"))),
    }
}
