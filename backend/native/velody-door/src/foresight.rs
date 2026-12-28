use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use velody_logic::foresight::{self as f, Fault, Object, Prepared, Store, Wish, World};
use velody_logic::py::{date::DateTime, num};

/// The drawing of an answer is the service's: what the case has in its place.
type Ready = Prepared<Value>;

fn answer<T: serde::Serialize>(result: f::Result<T>) -> Asked {
    match result {
        Ok(found) => got(found),
        Err(Fault(name)) => Ok(Answer::Raises(name)),
    }
}

fn numeric(x: f64) -> Value {
    serde_json::Number::from_f64(x).map_or_else(|| json!({"$float": num::float_str(x)}), Value::Number)
}

fn read<T: DeserializeOwned>(of: Option<&Value>, name: &str) -> Result<T, NotAsked> {
    let of = of.ok_or_else(|| NotAsked(format!("missing {name}")))?;
    T::deserialize(of).map_err(|wrong| NotAsked(format!("{name}: {wrong}")))
}

fn moment(of: &str) -> Result<DateTime, NotAsked> {
    DateTime::fromisoformat(of).map_err(|wrong| NotAsked(format!("no date: {}", wrong.py_exception())))
}

fn store(of: &Map<String, Value>) -> Result<Store<Value>, NotAsked> {
    let list = |name: &str| of.get(name).cloned().unwrap_or_else(|| Value::Array(Vec::new()));
    let wishes = of.get("wishes").and_then(Value::as_object).into_iter().flatten();
    Ok(Store {
        worlds: read::<Vec<World>>(Some(&list("worlds")), "worlds")?,
        wishes: wishes.map(|(k, w)| Ok((k.clone(), read::<Wish>(Some(w), "wish")?))).collect::<Result<_, NotAsked>>()?,
        ready: read::<Vec<Ready>>(Some(&list("ready")), "ready")?,
        asked: read(Some(&list("asked")), "asked")?,
        just: of.get("just").filter(|v| !v.is_null()).cloned(),
    })
}

/// The fields a rule may change, as they are afterwards.
fn after(s: &Store<Value>, extra: Option<(&str, Value)>) -> Asked {
    let wishes = s.wishes.iter().map(|(k, w)| Ok((k.clone(), value(w)?))).collect::<Result<Map<_, _>, NotAsked>>()?;
    let mut fields = Map::from_iter([
        ("wishes".to_owned(), Value::Object(wishes)),
        ("ready".to_owned(), value(&s.ready)?),
        ("asked".to_owned(), value(&s.asked)?),
        ("just".to_owned(), value(&s.just)?),
    ]);
    if let Some((name, of)) = extra {
        fields.insert(name.to_owned(), of);
    }
    Ok(Answer::After(Value::Null, Map::from_iter([("0".to_owned(), Value::Object(fields))])))
}

fn method(name: &str, args: &Args, now: f64) -> Asked {
    let of = args.arg(0, "self", None).and_then(Value::as_object).ok_or_else(|| NotAsked("no store".to_owned()))?;
    let mut s = store(of)?;
    match name {
        "world" => {
            let hello: Object = read(args.arg(1, "hello", None), "hello")?;
            answer(s.world(&hello, &args.read::<String>(2, "area", Some(String::new()))?))
        }
        "worth" => answer(s.worth(&args.read::<String>(1, "wish", None)?, args.number(2, "chance")?)),
        "answered" => {
            let data: Option<Object> = read(args.arg(2, "data", None), "data")?;
            let nexts: Vec<Object> = read(args.arg(3, "nexts", None), "nexts")?;
            match s.answered(&args.read::<String>(1, "ask", None)?, data.as_ref(), &nexts, now) {
                // those who wait for something new are told
                Ok(()) => after(&s, Some(("changed", json!({"$event": true})))),
                Err(Fault(name)) => Ok(Answer::Raises(name)),
            }
        }
        "_end" => {
            let p: Ready = read(args.arg(1, "p", None), "p")?;
            let at = s.ready.iter().position(|had| *had == p).unwrap_or(s.ready.len());
            match s.end(at, args.read(2, "used", None)?, now) {
                Ok(()) => after(&s, None),
                Err(Fault(name)) => Ok(Answer::Raises(name)),
            }
        }
        "tidy" => {
            let location: Option<Object> = read(args.arg(1, "location", None), "location")?;
            match s.tidy(location.as_ref(), now) {
                Ok(()) => after(&s, None),
                Err(Fault(name)) => Ok(Answer::Raises(name)),
            }
        }
        _ => Err(NotAsked(format!("not ported: Store.{name}"))),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let args = args.json_keys()?;
    let now = || moment(&args.now)?.timestamp().map_err(|wrong| NotAsked(wrong.py_exception().to_owned()));
    if let Some(name) = name.strip_prefix("Store.") {
        return method(name, args, now()?);
    }
    let object = |place, name| read::<Object>(args.arg(place, name, None), name);
    let location = || read::<Option<Object>>(args.arg(0, "location", None), "location");
    match name {
        "sky" => {
            let at =
                moment(&args.read::<String>(0, "at", None)?)?.timestamp().map_err(|wrong| NotAsked(wrong.py_exception().to_owned()))?;
            answer(f::sky(at, args.number(1, "lat")?, args.number(2, "lon")?))
        }
        "describe" => answer(f::describe(
            moment(&args.read::<String>(0, "at", None)?)?,
            args.number(1, "lat")?,
            args.number(2, "lon")?,
            &args.read::<String>(3, "place", None)?,
            &object(4, "weather")?,
            &args.read::<Vec<(String, String)>>(5, "days", None)?,
        )),
        "effect" => answer(f::effect(&object(0, "weather")?)),
        // what `float` reads of a text may be a number that JSON cannot hold
        "_here" => answer(f::here(location()?.as_ref()).map(|(lat, lon)| [lat, lon].map(numeric))),
        "region" => answer(f::region(location()?.as_ref())),
        "shape" => answer(f::shape(&object(0, "hello")?)),
        "_said" => answer(f::said(args.number(0, "ts")?, &args.read::<String>(1, "text", None)?)),
        "Prepared.fits" => answer(read::<Ready>(args.arg(0, "self", None), "self")?.fits(&object(1, "hello")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
