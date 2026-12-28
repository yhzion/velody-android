use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use crate::figures::{decode, decode_f64, decode_i64, decode_list, decode_part, decode_str, decode_when, enc_figure, enc_value};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{cell::RefCell, collections::BTreeMap};
use velody_logic::{
    figures::{
        figure::Figure,
        shapes::{Fault, Value as FigureValue},
    },
    lesson::{self as l, Error, Kept, Script, Worked},
    py::date::DateTime,
};

thread_local! {
    static KEPT: RefCell<BTreeMap<String, Kept>> = const { RefCell::new(BTreeMap::new()) };
}
fn fault(error: Error) -> Answer {
    match error {
        Error::Value => Answer::Raises("ValueError"),
        Error::Key => Answer::Raises("KeyError"),
        Error::Type => Answer::Raises("TypeError"),
        Error::Division => Answer::Raises("ZeroDivisionError"),
        Error::Fault(Fault::Wrong(words)) => Answer::Says("Wrong", words),
        Error::Fault(Fault::Other(name, _)) => Answer::Raises(name),
    }
}
fn answer<T: Serialize>(v: Result<T, Error>) -> Asked {
    match v {
        Ok(v) => got(v),
        Err(err) => Ok(fault(err)),
    }
}
fn get<'a>(v: &'a Value, key: &str) -> Result<&'a Value, NotAsked> {
    v.get(key).ok_or_else(|| NotAsked(format!("missing {key}")))
}
fn parse<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, NotAsked> {
    serde_json::from_value(v.clone()).map_err(|err| NotAsked(err.to_string()))
}
fn pairs(node: &Value, tag: &str) -> Result<Vec<(Value, Value)>, NotAsked> {
    parse(get(node, tag)?)
}
fn tuple(node: &Value) -> Result<(Value, Value), NotAsked> {
    parse(get(node, "$tuple")?)
}
fn figure(node: &Value) -> Result<Figure, NotAsked> {
    let fields = get(node, "$figure")?;
    let f = |key| get(fields, key);
    let names =
        pairs(f("names")?, "$dict")?.into_iter().map(|(k, v)| Ok((decode_str(&k)?, decode(&v)?))).collect::<Result<_, NotAsked>>()?;
    let parts = decode_list(f("parts")?)?
        .into_iter()
        .map(|mut p| {
            for key in ["moves", "runs"] {
                if let Some(items) = p
                    .get_mut("fields")
                    .and_then(|fields| fields.get_mut(key))
                    .and_then(|v| v.get_mut("$list"))
                    .and_then(Value::as_array_mut)
                {
                    for item in items {
                        if let Some(pair) = item.get_mut("$tuple") {
                            *item = pair.take();
                        }
                    }
                }
            }
            decode_part(&p)
        })
        .collect::<Result<_, _>>()?;
    let faults = decode_list(f("faults")?)?
        .iter()
        .map(|pair| {
            let (k, v) = tuple(pair)?;
            Ok((decode_i64(&k)?, decode_str(&v)?))
        })
        .collect::<Result<_, NotAsked>>()?;
    let made = decode_list(f("made")?)?
        .iter()
        .map(|pair| {
            let (k, v) = tuple(pair)?;
            Ok((decode_str(&k)?, decode_i64(&v)?))
        })
        .collect::<Result<_, NotAsked>>()?;
    let scenes =
        pairs(f("scenes")?, "$dict")?.into_iter().map(|(k, v)| Ok((decode_i64(&k)?, decode_when(&v)?))).collect::<Result<_, NotAsked>>()?;
    let riding = pairs(f("riding")?, "$dict")?
        .into_iter()
        .map(|(k, v)| {
            let (s, v) = tuple(&v)?;
            let FigureValue::Shape(s) = decode(&s)? else {
                return Err(NotAsked("riding requires a shape".into()));
            };
            Ok((decode_str(&k)?, (s, decode(&v)?)))
        })
        .collect::<Result<_, _>>()?;
    let moved =
        pairs(f("moved")?, "$dict")?.into_iter().map(|(k, v)| Ok((decode_str(&k)?, decode_f64(&v)?))).collect::<Result<_, NotAsked>>()?;
    Ok(Figure { names, parts, faults, made, scene: decode_i64(f("scene")?)?, scenes, now: decode_when(f("now")?)?, riding, moved })
}
fn plain(v: &Value) -> Value {
    if let Some(coordinates) = v.get("$complex").and_then(Value::as_array) {
        return Value::Array(coordinates.iter().filter_map(|v| v.as_str()?.parse::<f64>().ok()).map(float).collect());
    }
    if v.get("$shape").is_some()
        && let Some(fields) = v.get("fields").and_then(Value::as_object)
    {
        return Value::Object(fields.iter().map(|(key, v)| (key.clone(), plain(v))).collect());
    }
    for tag in ["$list", "$tuple"] {
        if let Some(items) = v.get(tag).and_then(Value::as_array) {
            return Value::Array(items.iter().map(plain).collect());
        }
    }
    Args::from_line(&json!({"args":[v]})).positional.into_iter().next().unwrap_or_default()
}
fn normalize(v: &Value) -> Value {
    if let Some(pairs) = v.get("$dict").and_then(Value::as_array)
        && pairs.iter().any(|pair| pair.get(0).is_some_and(|k| k.get("$str").is_none()))
    {
        return Value::Object(
            pairs
                .iter()
                .filter_map(|p| {
                    let [k, v] = p.as_array()?.as_slice() else {
                        return None;
                    };
                    let key = k.get("$str").and_then(Value::as_str).map_or_else(|| format!("\0{k}"), str::to_owned);
                    Some((key, normalize(v)))
                })
                .collect(),
        );
    }
    match v {
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), normalize(v))).collect()),
        Value::Array(items) => Value::Array(items.iter().map(normalize).collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => v.clone(),
    }
}
fn restore(v: Value) -> Value {
    match v {
        Value::Object(map) if map.keys().any(|k| k.starts_with('\0')) => Value::Array(
            map.into_iter()
                .map(|(k, v)| {
                    let key =
                        k.strip_prefix('\0').and_then(|s| serde_json::from_str(s).ok()).map_or_else(|| Value::String(k), |v| plain(&v));
                    json!([key, restore(v)])
                })
                .collect(),
        ),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, restore(v))).collect()),
        Value::Array(items) => Value::Array(items.into_iter().map(restore).collect()),
        v @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => v,
    }
}
fn figure_value(v: &FigureValue) -> Value {
    match v {
        FigureValue::Complex(p) => json!([p.x, p.y]),
        FigureValue::List(list) | FigureValue::Tuple(list) => Value::Array(list.iter().map(figure_value).collect()),
        FigureValue::None
        | FigureValue::Int(_)
        | FigureValue::Float(_)
        | FigureValue::Str(_)
        | FigureValue::Bool(_)
        | FigureValue::Shape(_) => plain(&enc_value(v)),
    }
}
fn worked(v: &Worked) -> Value {
    match v {
        Worked::Value(v) => figure_value(v),
        Worked::Wrong(why) => json!(format!("Wrong({})", velody_logic::py::text::repr_str(why))),
    }
}
fn script_out(s: &Script) -> Result<Map<String, Value>, NotAsked> {
    let mut out = Map::new();
    out.insert("raw".into(), restore(value(&s.raw)?));
    out.insert("facts".into(), value(&s.facts)?);
    out.insert("size".into(), value(s.size)?);
    out.insert("steps".into(), restore(value(&s.steps)?));
    out.insert("figure".into(), enc_figure(&s.figure));
    out.insert("lines".into(), value(s.lines.iter().collect::<Vec<_>>())?);
    out.insert("faults".into(), value(&s.faults)?);
    out.insert("known".into(), value(&s.known)?);
    out.insert("truths".into(), value(s.truths.iter().collect::<Vec<_>>())?);
    out.insert(
        "worked".into(),
        value(s.worked.iter().map(|(k, rows)| (k, rows.iter().map(|(s, v)| (s, worked(v))).collect::<Vec<_>>())).collect::<Vec<_>>())?,
    );
    out.insert("svg".into(), value(&s.svg)?);
    out.insert("acts".into(), value(s.acts.iter().map(|(k, v)| (k, v.iter().map(figure_value).collect::<Vec<_>>())).collect::<Vec<_>>())?);
    Ok(out)
}
fn numeric_map<T: serde::de::DeserializeOwned>(v: &Value) -> Result<BTreeMap<i64, T>, NotAsked> {
    pairs(v, "$dict")?
        .into_iter()
        .map(|(k, v)| {
            let k = k.as_i64().map_or_else(|| decode_i64(&k), Ok)?;
            Ok((k, parse(&plain(&v))?))
        })
        .collect()
}
fn script_in(node: &Value) -> Result<Script, NotAsked> {
    let fields = get(node, "fields")?;
    let f = |k| get(fields, k);
    let mut worked = BTreeMap::new();
    for (k, rows) in pairs(f("worked")?, "$dict")? {
        let mut out = Vec::new();
        for row in decode_list(&rows)? {
            let (s, v) = tuple(&row)?;
            let v = if let Some(repr) = v.get("$repr").and_then(Value::as_str) {
                let why =
                    repr.strip_prefix("Wrong(").and_then(|s| s.strip_suffix(')')).map(|s| s.trim_matches(['\'', '"'])).unwrap_or(repr);
                Worked::Wrong(why.into())
            } else {
                Worked::Value(decode(&v)?)
            };
            out.push((decode_str(&s)?, v));
        }
        worked.insert(decode_i64(&k)?, out);
    }
    Ok(Script {
        raw: parse(&plain(f("raw")?))?,
        facts: decode_str(f("facts")?)?,
        size: parse(&plain(f("size")?))?,
        steps: parse(&plain(f("steps")?))?,
        figure: figure(f("figure")?)?,
        lines: numeric_map(f("lines")?)?,
        faults: parse(&plain(f("faults")?))?,
        known: parse(&plain(f("known")?))?,
        truths: numeric_map(f("truths")?)?,
        worked,
        svg: fields.get("svg").map(decode_str).transpose()?.unwrap_or_default(),
        acts: BTreeMap::new(),
    })
}
fn after(fields: Map<String, Value>) -> Answer {
    Answer::After(Value::Null, Map::from_iter([("0".into(), Value::Object(fields))]))
}
fn float(v: f64) -> Value {
    if v.is_finite() { json!(v) } else { json!({"$float":velody_logic::py::num::float_str(v)}) }
}
fn numbers(v: Result<Vec<(f64, f64)>, Error>) -> Asked {
    answer(v.map(|v| v.into_iter().map(|(n, s)| [float(n), float(s)]).collect::<Vec<_>>()))
}

pub(crate) fn call(name: &str, case: &Value) -> Asked {
    let a = Args::from_line(&normalize(case));
    let tagged = Args::tagged(case);
    let raw = |i, k| tagged.arg(i, k, None).ok_or_else(|| NotAsked(format!("missing {k}")));
    let script = |i, k| script_in(raw(i, k)?);
    let screen = |i| a.read::<l::Screen>(i, "hello", None);
    let s = |i, k| a.text(i, k);
    match name {
        "line" => got(l::line(a.integer(0, "n", None)?, &s(1, "written")?)),
        "numbers" => numbers(l::numbers(&s(0, "text")?)),
        "sums_wrong" => answer(l::sums_wrong(&s(0, "text")?)),
        "_worth" => answer(l::worth(&s(0, "expression")?).map(|v| v.map(float))),
        "sides" => answer(l::sides(&s(0, "text")?).map(|v| v.into_iter().map(|v| v.map(float)).collect::<Vec<_>>())),
        "Script.agrees" => answer(l::agrees(&s(0, "text")?, a.number(1, "value")?)),
        "Script.branches" => answer(l::branches(&a.read(0, "step", None)?)),
        "Script.mistakes" => answer(l::mistakes(&a.read(0, "ask", None)?)),
        "Script.__init__" => match l::Script::new(a.read(1, "raw", None)?, s(2, "facts")?, a.read(3, "size", None)?) {
            Ok(script) => Ok(after(script_out(&script)?)),
            Err(err) => Ok(fault(err)),
        },
        "Script._work_out" => {
            let mut script = script(0, "self")?;
            match l::work_out(&mut script.figure, &s(1, "expression")?) {
                Ok(v) => {
                    let original = get(get(raw(0, "self")?, "fields")?, "figure")?;
                    let changed = enc_figure(&script.figure);
                    if &changed == original {
                        got(worked(&v))
                    } else {
                        Ok(Answer::After(worked(&v), Map::from_iter([("0".into(), json!({"figure":changed}))])))
                    }
                }
                Err(err) => Ok(fault(err)),
            }
        }
        "Script._check" => {
            let mut script = script(0, "self")?;
            match script.check(a.integer(1, "k", None)?, &a.read(2, "step", None)?) {
                Ok(faults) if faults.is_empty() => got(()),
                Ok(faults) => {
                    script.faults.extend(faults);
                    Ok(after(Map::from_iter([("faults".into(), value(&script.faults)?)])))
                }
                Err(err) => Ok(fault(err)),
            }
        }
        "Script.told" => answer(script(0, "self")?.told()),
        "Script.without" => {
            let f = get(raw(0, "self")?, "fields")?;
            let steps: Vec<l::Object> = parse(&plain(&normalize(get(f, "steps")?)))?;
            let faults: Vec<(i64, String)> = parse(&plain(get(f, "faults")?))?;
            answer(
                l::without(&parse(&plain(&normalize(get(f, "raw")?)))?, &steps, &faults, &a.read(1, "bad", None)?)
                    .map(|r| restore(Value::Object(r))),
            )
        }
        "place_of" => got(l::place_of(screen(0)?)),
        "board_size" => answer(l::board_size(screen(0)?)),
        "opening" => got(l::opening(screen(0)?, &s(1, "words")?)),
        "_words" => got(l::words(&s(0, "text")?)),
        "cues" => {
            let f = get(raw(0, "script")?, "fields")?;
            let svg = get(f, "svg")?;
            let svg = svg.as_str().map_or_else(|| decode_str(svg), |s| Ok(s.to_owned()))?;
            got(l::cues(&parse(&plain(get(f, "raw")?))?, &numeric_map(get(f, "lines")?)?, &svg, screen(1)?))
        }
        "beside" => answer(l::beside(&s(1, "about")?, a.number(2, "his")?, a.number(3, "truth")?, screen(4)?)),
        "Lecture.__init__" => Ok(after(parse(&value(l::Lecture::new(a.read::<Value>(1, "session", None)?, s(2, "sid")?, s(3, "req")?))?)?)),
        "Lecture._question" => answer(l::question(&a.read(0, "step", None)?).map(|v| v.map_or_else(|| json!({}), |v| json!({"ask":v})))),
        "author" => {
            // Supply the default role configuration at the boundary, not in the lesson rules.
            let pool = a.read(
                0,
                "pool",
                Some(vec![parse(&json!({"model":"anthropic/claude-opus-5-6","reasoning_effort":"low","timeout":150}))?]),
            )?;
            answer(l::author(&pool))
        }
        "keep" => {
            let now = if a.now.is_empty() { "2026-10-03T14:05:06.500000" } else { &a.now };
            let now = DateTime::fromisoformat(now).map_err(|err| NotAsked(format!("clock: {err}")))?;
            match l::keep(s(0, "ask")?, &script(1, "script")?, s(2, "model")?, now) {
                Ok((key, put)) => {
                    KEPT.with_borrow_mut(|kept| kept.insert(key.clone(), put));
                    got(key)
                }
                Err(err) => Ok(fault(err)),
            }
        }
        "kept" => {
            let key = l::kept_key(&s(0, "key")?);
            let size = a.read(1, "size", None)?;
            KEPT.with_borrow(|kept| match l::kept(kept.get(&key), size) {
                Ok(Some(script)) => got(script_out(&script)?),
                Ok(None) => got(()),
                Err(err) => Ok(fault(err)),
            })
        }
        _ => Err(NotAsked(format!("unknown lesson function: {name}"))),
    }
}
