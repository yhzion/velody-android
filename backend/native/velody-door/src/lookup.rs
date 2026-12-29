use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use velody_logic::lookup::{self as l, Amounts, Coordinates, Error, Object, Quantity};
use velody_logic::py::{
    date::{Date, DateTime},
    num, value as py_value,
};

const NOON: &str = "2026-10-03T14:05:06.500000";

fn answer<T: Serialize>(result: l::Result<T>) -> Asked {
    match result {
        Ok(v) => got(v),
        Err(e) => failure(e),
    }
}
fn failure(e: Error) -> Asked {
    if matches!(e, Error::Zone) { Ok(Answer::Says(e.name(), "No time zone found".to_owned())) } else { Ok(Answer::Raises(e.name())) }
}
pub(crate) fn numeric(n: f64) -> Value {
    serde_json::Number::from_f64(n).map_or_else(|| json!({"$float": num::float_str(n)}), Value::Number)
}
fn amounts(v: &Value) -> Result<Amounts, NotAsked> {
    let pairs = if v.is_object() {
        Vec::new()
    } else {
        v.as_array()
            .ok_or_else(|| NotAsked("said is not a mapping".to_owned()))?
            .iter()
            .filter_map(|p| {
                let number = py_value::number(p.get(0)?)?;
                let set = p.get(1)?.as_array().map(|s| s.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_default();
                Some(json!([number, set]))
            })
            .collect()
    };
    serde_json::from_value(Value::Array(pairs)).map_err(|e| NotAsked(format!("amounts: {e}")))
}
fn text_fields(v: &Value) -> Result<Object, NotAsked> {
    if let Some(o) = v.as_object() {
        return Ok(o.clone());
    }
    let entries = v.as_array().ok_or_else(|| NotAsked("expected a mapping".to_owned()))?;
    Ok(entries.iter().filter_map(|pair| Some((pair.get(0)?.as_str()?.to_owned(), pair.get(1)?.clone()))).collect())
}
const KEY_TAG: &str = "\0lookup-key:";
fn encode_keys(v: &Value) -> Value {
    match v {
        Value::Object(o) if o.len() == 1 && o.contains_key("$dict") => {
            let pairs = o
                .get("$dict")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| {
                    let key = p.get(0)?;
                    let k = if key.get("$str").is_some() {
                        key.clone()
                    } else {
                        let arg = Args::from_line(&json!({"args":[key]}));
                        json!({"$str":format!("{KEY_TAG}{}",arg.positional.first()?)})
                    };
                    Some(json!([k, encode_keys(p.get(1)?)]))
                })
                .collect::<Vec<_>>();
            json!({"$dict":pairs})
        }
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), encode_keys(v))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(encode_keys).collect()),
        other => other.clone(),
    }
}
fn restore(v: Value) -> Value {
    match v {
        Value::Object(o) if o.keys().any(|k| k.starts_with(KEY_TAG)) => Value::Array(
            o.into_iter()
                .map(|(k, v)| {
                    let key = k.strip_prefix(KEY_TAG).and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::String(k));
                    json!([key, restore(v)])
                })
                .collect(),
        ),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, restore(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(restore).collect()),
        other => other,
    }
}
fn quantity(raw: &Value, v: &Value) -> Quantity {
    if let Some(s) = raw.get("$date").and_then(Value::as_str) {
        return Date::fromisoformat(s).map(Quantity::Day).unwrap_or(Quantity::Other);
    }
    if let Some(s) = raw.get("$datetime").and_then(Value::as_str) {
        return DateTime::fromisoformat(s).map(Quantity::Moment).unwrap_or(Quantity::Other);
    }
    if let Some(v) = v.as_bool() {
        return Quantity::Flag(v);
    }
    if let Some(n) = py_value::int(v) {
        return Quantity::Int(n);
    }
    if let Some(n) = py_value::number(v) {
        return Quantity::Float(n);
    }
    Quantity::Other
}
fn names(raw: Option<&Value>, unpacked: &Object) -> BTreeMap<String, Quantity> {
    let mut tagged = BTreeMap::new();
    if let Some(raw) = raw {
        if let Some(items) = raw.get("$dict").and_then(Value::as_array) {
            for item in items {
                if let (Some(k), Some(v)) = (item.get(0).and_then(|k| k.get("$str")).and_then(Value::as_str), item.get(1)) {
                    tagged.insert(k, v);
                }
            }
        } else if let Some(o) = raw.as_object() {
            tagged.extend(o.iter().map(|(k, v)| (k.as_str(), v)));
        }
    }
    unpacked.iter().map(|(k, v)| (k.clone(), quantity(tagged.get(k.as_str()).copied().unwrap_or(v), v))).collect()
}

pub(crate) fn call_line(name: &str, line: &Value) -> Asked {
    let a = &if matches!(name, "_discreet" | "_gist" | "_shaped" | "_still_meant" | "_videos_in" | "_full") {
        Args::from_line(&encode_keys(line))
    } else {
        Args::from_line(line)
    };
    let raw = &Args::tagged(line);
    let s = |i, k| a.text(i, k);
    let n = |i, k| a.number(i, k);
    let i = |p, k, d| a.integer(p, k, d);
    let arg = |i, k| a.arg(i, k, None).ok_or_else(|| NotAsked(format!("missing argument {k}")));
    let object = |i, k| a.read::<Object>(i, k, None);
    let clock = || DateTime::fromisoformat(if a.now.is_empty() { NOON } else { &a.now }).map_err(|e| NotAsked(format!("now: {e}")));
    let today = || clock().map(DateTime::date);
    let optional_year = |p| -> Result<Option<i64>, NotAsked> {
        let Some(y) = a.arg(p, "year", None).filter(|v| py_value::truthy(v)) else {
            return Ok(None);
        };
        serde_json::from_value(y.clone()).map(Some).map_err(|e| NotAsked(format!("year: {e}")))
    };
    match name {
        "_passages" => answer(l::passages(&s(0, "text")?, &s(1, "about")?, i(2, "budget", None)?)),
        "_plain" => answer(l::plain(&s(0, "page")?)),
        "_figures" => answer(l::figures(&s(0, "text")?)),
        "_speaks_of" => answer(l::speaks_of(&s(0, "text")?, &s(1, "value")?)),
        "_kakao_grid" => answer(l::kakao_grid(Coordinates { lat: n(0, "lat")?, lon: n(1, "lon")? })),
        "_km" => got(numeric(l::km(a.read(0, "a", None)?, a.read(1, "b", None)?))),
        "whereabouts" => match l::whereabouts(a.read::<Option<Object>>(0, "location", None)?.as_ref(), i(1, "digits", Some(3))?, || {
            Err(Error::MissingState)
        }) {
            Ok((lat, lon)) => got([numeric(lat), numeric(lon)]),
            Err(e) => failure(e),
        },
        "_full" => got(l::full(a.named.clone())),
        "_number" => match l::number(&py_value::str(arg(0, "text")?)) {
            Ok(n) if n.is_finite() && n.fract() == 0.0 => got(num::int_value(num::round_half_even(n))),
            Ok(n) => got(numeric(n)),
            Err(e) => failure(e),
        },
        "_kst" => answer(l::kst(&s(0, "stamp")?)),
        "_age" => got(l::age(a.read(0, "born", None)?, today()?)),
        "_ahead" => {
            let zone = s(0, "zone")?;
            match l::ahead(&zone, clock()?) {
                Err(Error::Zone) => Ok(Answer::Says(
                    "ZoneInfoNotFoundError",
                    velody_logic::py::text::repr_str(&format!("No time zone found with key {zone}")),
                )),
                result => answer(result),
            }
        }
        "_year_named" => answer(l::year_named(&s(0, "words")?, today()?)),
        "lunar" => answer(l::lunar(i(0, "month", None)?, i(1, "day", None)?, optional_year(2)?, today()?)),
        "_coin" => answer(l::coin(&s(0, "unit")?)),
        "_amounts" => answer(l::amounts(&s(0, "text")?)),
        "_count" => {
            let input = arg(2, "said")?;
            let pairs: Vec<Value> = if let Some(o) = input.as_object() {
                o.iter().map(|(k, v)| json!([k, v])).collect()
            } else {
                input.as_array().cloned().ok_or_else(|| NotAsked("said is not a mapping".to_owned()))?
            };
            let mut said = Amounts::default();
            match l::count(&s(0, "words")?, &s(1, "coin")?, &mut said) {
                Ok(()) => {
                    let after = value(said)?;
                    if a.positional.get(2).is_none() {
                        got(Value::Null)
                    } else {
                        let mut result = pairs;
                        for update in after.as_array().into_iter().flatten() {
                            let key = update.get(0).and_then(py_value::number);
                            if let Some(pair) =
                                result.iter_mut().find(|pair| key.is_some() && pair.get(0).and_then(py_value::number) == key)
                            {
                                let Some(values) = update.get(1).and_then(Value::as_array) else {
                                    continue;
                                };
                                if values.is_empty() {
                                    continue;
                                }
                                let Some(set) = pair.get_mut(1).and_then(Value::as_array_mut) else {
                                    return failure(Error::Attribute);
                                };
                                for v in values {
                                    if !set.contains(v) {
                                        set.push(v.clone());
                                    }
                                }
                            } else {
                                result.push(update.clone());
                            }
                        }
                        Ok(Answer::After(Value::Null, Map::from_iter([("2".to_owned(), Value::Array(result))])))
                    }
                }
                Err(e) => failure(e),
            }
        }
        "_rate" => {
            let q = object(0, "quote")?;
            let Some(u) = q.get("unit") else {
                return failure(Error::Key);
            };
            let Some(unit) = u.as_str() else {
                return failure(Error::Attribute);
            };
            answer(l::rate(unit, q.get("currency").and_then(Value::as_str)))
        }
        "_adds_up" => {
            let rates = arg(4, "rates")?;
            let rates = if rates.as_object().is_some_and(Map::is_empty) { Vec::new() } else { a.read(4, "rates", None)? };
            answer(l::adds_up(&s(0, "expr")?, &s(1, "unit")?, &a.read(2, "coins", None)?, &amounts(arg(3, "said")?)?, &rates))
        }
        "_grounded" => answer(l::grounded(&s(0, "expr")?, &amounts(arg(1, "said")?)?, a.read(2, "today", None)?)),
        "calculate" => answer(l::calculate(
            &s(0, "expr")?,
            &names(raw.arg(1, "names", None), &text_fields(arg(1, "names")?)?),
            &a.read::<String>(2, "unit", Some(String::new()))?,
            optional_year(3)?,
            clock()?,
        )),
        "_videos_in" => got(l::videos_in(arg(0, "node")?).into_iter().cloned().map(restore).collect::<Vec<_>>()),
        "_site" => answer(l::site(&s(0, "url")?)),
        "_credit" => answer(l::credit(&s(0, "by")?, &s(1, "terms")?, &s(2, "source")?)),
        "_gist" => got(restore(l::gist(arg(0, "value")?, i(1, "room", Some(240))?))),
        "_shaped" => got(restore(Value::Object(l::shaped(object(0, "plan")?)))),
        "_discreet" => match l::discreet(object(0, "plan")?, &s(1, "ask")?, &object(2, "have")?) {
            Ok(o) => got(restore(Value::Object(o))),
            Err(e) => failure(e),
        },
        "_still_meant" => {
            match l::still_meant(&a.read::<Vec<Object>>(0, "materials", None)?, &object(1, "see")?, a.flag(2, "in_3d", false)?) {
                Ok(v) => got(restore(value(v)?)),
                Err(e) => failure(e),
            }
        }
        "_pages" => {
            if let Err(e) = l::page_queries(&s(0, "query")?) {
                return failure(e);
            }
            got(l::pages([], Err(Error::NoSource), []))
        }
        "sources" => {
            answer(l::sources(&a.texts(0, "queries")?, &a.texts(1, "names")?, i(2, "room", Some(1100))?, i(3, "most", Some(9))?, |q| {
                l::page_queries(q)?;
                Ok(l::pages([], Err(Error::NoSource), []))
            }))
        }
        "named" => answer(l::named(&s(0, "query")?, object(1, "wiki")?, &s(2, "ask")?, today()?, |_, _, _| None, |_| Vec::new())),
        "solid" => {
            s(0, "ko")?;
            s(1, "en")?;
            answer(l::solid(None))
        }
        "made_of" => answer(l::made_of(&object(0, "picture")?, &s(1, "name")?, |_| Ok(None))),
        "_said" => {
            s(1, "system")?;
            s(2, "user")?;
            i(3, "max_tokens", None)?;
            answer(l::said(&a.texts(0, "names")?, [], |_| false))
        }
        "_plan" => answer(l::plan(
            &s(0, "ask")?,
            ["fast", &s(1, "model")?],
            &object(2, "have")?,
            &s(3, "said")?,
            &s(4, "here")?,
            clock()?,
            |names, _, _, _| l::said(&names.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(), [], |_| false),
        )),
        _ => Err(NotAsked(format!("unknown lookup function {name}"))),
    }
}
