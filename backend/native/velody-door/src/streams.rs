use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use velody_logic::charts;
use velody_logic::cues::{self, Box};
use velody_logic::prompts::Material;
use velody_logic::streams::{self, Great, Ordered, Room, Start, Stream, Wrong};

static PATTERNS: LazyLock<Result<cues::Patterns, String>> = LazyLock::new(cues::Patterns::load);

/// What the clock that only goes on shows while Python is asked.
const NOW: f64 = 5000.0;

fn read<T: DeserializeOwned>(raw: &Value, name: &str) -> Result<T, NotAsked> {
    let field = raw.get(name).ok_or_else(|| NotAsked(format!("the case gives it no {name}")))?;
    T::deserialize(field).map_err(|wrong| NotAsked(format!("{name}: {wrong}")))
}

fn event(raw: &Value, name: &str) -> Result<bool, NotAsked> {
    let set = raw.get(name).and_then(|event| event.get("$event")).and_then(Value::as_bool);
    set.ok_or_else(|| NotAsked(format!("{name} is no event")))
}

/// A dict in its order; one with a key that is no text stands as pairs.
fn ordered<V: DeserializeOwned>(raw: &Value, name: &str) -> Result<Ordered<String, V>, NotAsked> {
    let dict: Map<String, Value> = read(raw, name)?;
    let entry = |(key, one): (String, Value)| Ok((key, serde_json::from_value(one).map_err(|wrong| NotAsked(format!("{name}: {wrong}")))?));
    Ok(Ordered(dict.into_iter().map(entry).collect::<Result<_, NotAsked>>()?))
}

fn on_screen(raw: &Value) -> Result<Ordered<Option<String>, String>, NotAsked> {
    Ok(match raw.get("now") {
        Some(Value::Array(_)) => Ordered(read(raw, "now")?),
        _ => Ordered(ordered::<String>(raw, "now")?.0.into_iter().map(|(id, cue)| (Some(id), cue)).collect()),
    })
}

fn stream(raw: &Value) -> Result<Stream, NotAsked> {
    Stream::deserialize(raw).map_err(|wrong| NotAsked(wrong.to_string()))
}

fn answer(raw: &Value) -> Result<streams::Answer, NotAsked> {
    let object = |name| {
        let one: Value = read(raw, name)?;
        if one.is_object() { Ok(one) } else { Err(NotAsked(format!("{name} is no object"))) }
    };
    Ok(streams::Answer {
        stream: stream(raw)?,
        id: read(raw, "id")?,
        ask: read(raw, "ask")?,
        data: object("data")?,
        hello: object("hello")?,
        in_3d: read(raw, "in_3d")?,
        choices: read(raw, "choices")?,
        optional: read(raw, "optional")?,
        room: Room(read(raw, "room")?),
        kid: read(raw, "kid")?,
        scene: read(raw, "scene")?,
        lit: event(raw, "lit")?,
        worded: event(raw, "worded")?,
        told: event(raw, "told")?,
        idea: read(raw, "idea")?,
        named: ordered(raw, "named")?,
        great: read::<Great>(raw, "great")?,
        thing: read(raw, "thing")?,
        up: read(raw, "up")?,
        ground: read(raw, "ground")?,
        opened: read(raw, "opened")?,
        running: read(raw, "running")?,
        now: on_screen(raw)?,
        hands: ordered(raw, "hands")?,
        taken: ordered(raw, "taken")?,
        refined: read(raw, "refined")?,
        enough: read(raw, "enough")?,
        changes: read(raw, "changes")?,
        chart: read(raw, "chart")?,
        exact: read(raw, "exact")?,
        nexts: read(raw, "nexts")?,
        asked: read(raw, "asked")?,
    })
}

fn map<'a, V: serde::Serialize + 'a>(entries: impl Iterator<Item = &'a (String, V)>) -> Result<Value, NotAsked> {
    let entry = |(key, one): &(String, V)| Ok((key.clone(), value(one)?));
    Ok(Value::Object(entries.map(entry).collect::<Result<_, NotAsked>>()?))
}

/// The object of the case with all that the rules may have changed in it.
fn after(raw: &Value, a: &streams::Answer, out: Value) -> Asked {
    let mut new = raw.clone();
    let material = |one: &Option<Material>| value(one);
    let now = if a.now.0.iter().any(|(id, _)| id.is_none()) {
        value(&a.now.0)?
    } else {
        Value::Object(a.now.0.iter().filter_map(|(id, cue)| Some((id.clone()?, json!(cue)))).collect())
    };
    let fields = [
        ("data", a.data.clone()),
        ("scene", json!(a.scene)),
        ("lit", json!({"$event": a.lit})),
        ("told", json!({"$event": a.told})),
        ("great", value(a.great)?),
        ("thing", material(&a.thing)?),
        ("up", value(&a.up)?),
        ("ground", material(&a.ground)?),
        ("idea", json!(a.idea)),
        ("now", now),
        ("hands", map(a.hands.0.iter())?),
        ("taken", map(a.taken.0.iter())?),
        ("refined", json!(a.refined)),
        ("exact", json!(a.exact)),
        ("cues", json!(a.stream.cues)),
        ("first_cue", json!(a.stream.first_cue)),
        ("rank", json!(a.stream.rank)),
        ("asked", json!(a.asked)),
        ("changes", json!(a.changes)),
        ("enough", json!(a.enough)),
    ];
    for (name, one) in fields {
        new[name] = one;
    }
    // a function is compared by what it was made of
    if let Some(may) = raw.pointer("/may/$fn") {
        new["may"] = may.clone();
    }
    Ok(Answer::After(out, Map::from_iter([("0".to_owned(), new)])))
}

fn raised(wrong: Wrong) -> Asked {
    match wrong.py_exception() {
        Some(name) => Ok(Answer::Raises(name)),
        None => Err(NotAsked(format!("{wrong:?}"))),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let p = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    let raw = args.arg(0, "self", None).ok_or_else(|| NotAsked("missing self".to_owned()))?;
    let text = |place, name| args.read::<String>(place, name, None);
    if let Some(method) = name.strip_prefix("Stream.") {
        let mut one = stream(raw)?;
        return match method {
            "prompt" => got(one.prompt()),
            "_emit" => {
                if let Some(cue) = args.read::<Option<String>>(1, "cue", None)? {
                    one.emit(cue, NOW);
                }
                let mut new = raw.clone();
                new["cues"] = json!(one.cues);
                new["first_cue"] = json!(one.first_cue);
                Ok(Answer::After(Value::Null, Map::from_iter([("0".to_owned(), new)])))
            }
            _ => Err(NotAsked(format!("not ported: {name}"))),
        };
    }
    let Some(method) = name.strip_prefix("Answer.") else {
        return Err(NotAsked(format!("not ported: {name}")));
    };
    let mut a = answer(raw)?;
    let mut richer = false;
    // what the method answers, or what it raises
    let done: Result<Value, Wrong> = match method {
        "_charted" => a.charted().map(Value::from),
        "_main" => a.main().map(|great| json!(great.as_str())),
        "_choose" => a.choose().map(|()| Value::Null),
        "_words_at" => match a.words_at(p) {
            Ok(place) => Ok(value(place)?),
            Err(wrong) => Err(wrong),
        },
        "_space" => a.space(),
        "_places" => return got(a.places(&text(1, "but")?).map(|(name, spot)| (name.to_owned(), json!(spot))).collect::<Map<_, _>>()),
        "_light_here" => {
            let host = raw.get("host").and_then(|host| host.get("scene")).and_then(Value::as_str);
            return got(a.light_here(host));
        }
        "_compose" => a.compose(p, args.read::<Box>(1, "lead", None)?, NOW).map(|()| Value::Null),
        "_say_exactly" => {
            let facts = a.data.as_object().ok_or_else(|| NotAsked("no facts".to_owned()))?;
            match charts::words(&a.ask, facts) {
                Ok(said) if said.as_ref().is_some_and(|said| !said.is_empty()) => {
                    return Err(NotAsked("needs the font catalog".to_owned()));
                }
                Ok(_) => a.say_exactly(p, &BTreeMap::new(), NOW).map(Value::from),
                Err(wrong) => Err(wrong.into()),
            }
        }
        "_chart_up" => a.chart_up(p, NOW).map(|()| Value::Null),
        "_lay_ground" => a.lay_ground(p, NOW).map(|()| Value::Null),
        "_put_up" => a.put_up(p, NOW).map(|()| Value::Null),
        "_make_richer" => a.make_richer(&text(1, "name")?).map(|start| (richer = start, Value::Null).1),
        "_name" => a.name(&text(1, "name")?, &text(2, "place")?, &text(3, "brief")?, NOW).map(|start| {
            richer = start == Start::Richer;
            Value::Null
        }),
        "_show" => a.show(p, text(1, "cue")?, NOW).map(|()| Value::Null),
        "see" => {
            let materials: Vec<Map<String, Value>> = args.read(1, "materials", None)?;
            a.see(p, value(materials)?, NOW).map(|start| (richer = start, Value::Null).1)
        }
        "add" => {
            a.add();
            Ok(Value::Null)
        }
        "wanted" => {
            a.wanted(NOW);
            let mut new = raw.clone();
            for child in new["children"].as_array_mut().into_iter().flatten() {
                child["rank"] = json!(streams::HANDS);
            }
            return after(&new, &a, Value::Null);
        }
        "change" => {
            let mut new = raw.clone();
            if a.change(&text(1, "why")?) {
                for task in new["refining"].as_array_mut().into_iter().flatten() {
                    if task.pointer("/$task/done") == Some(&Value::Bool(false)) {
                        task["$task"]["cancelling"] = json!(true);
                    }
                }
            }
            return after(&new, &a, Value::Null);
        }
        "_set" => return Err(NotAsked("needs the font catalog".to_owned())),
        _ => return Err(NotAsked(format!("not ported: {name}"))),
    };
    match done {
        Ok(out) => {
            let mut new = raw.clone();
            // the task that draws it richer is kept, as the stand-in of a case makes it
            if richer && let Some(tasks) = new["refining"].as_array_mut() {
                tasks.push(json!({"$stub": {"add_done_callback()": null}}));
            }
            after(&new, &a, out)
        }
        Err(wrong) => raised(wrong),
    }
}
