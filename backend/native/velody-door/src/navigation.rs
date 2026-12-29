use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use velody_logic::navigation::{self as n, Error, Guide, Navigator, Phone, Point, Stop, Trip};
use velody_logic::py::{num, value::truthy};

fn result(v: Result<impl Serialize, Error>) -> Asked {
    match v {
        Ok(v) => got(v),
        Err(e) => Ok(Answer::Raises(e.name())),
    }
}
fn after(v: impl Serialize, place: &str, object: impl Serialize) -> Asked {
    Ok(Answer::After(value(v)?, Map::from_iter([(place.to_owned(), value(object)?)])))
}
// Keep fields not owned by this transition as they were supplied at the boundary.
fn state(a: &Args, before: Value, after_state: impl Serialize, got: impl Serialize) -> Asked {
    let mut object: Map<String, Value> = a.read(0, "self", None)?;
    if let Value::Object(fields) = value(after_state)? {
        for (key, entry) in fields {
            if before.get(&key) != Some(&entry) {
                object.insert(key, entry);
            }
        }
    }
    after(got, "0", object)
}
fn distance(v: Result<(f64, f64, isize), Error>) -> Asked {
    match v {
        Ok((along, off, segment)) if !off.is_finite() => got(json!([along, {"$float": num::float_str(off)}, segment])),
        other => result(other),
    }
}
#[derive(serde::Deserialize)]
struct Location {
    lat: f64,
    lon: f64,
}
impl From<Location> for Point {
    fn from(v: Location) -> Self {
        (v.lat, v.lon)
    }
}
fn maybe_number(a: &Args, i: usize, key: &str) -> Result<Option<f64>, NotAsked> {
    match a.arg(i, key, None) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(if *b { 1. } else { 0. })),
        Some(_) => a.number(i, key).map(Some),
    }
}

pub(crate) fn call(name: &str, a: &Args) -> Asked {
    let guide = || a.read::<Guide>(0, "self", None);
    let navigator = || a.read::<Navigator>(0, "self", None);
    let phone = || a.read::<Phone>(1, "session", None);
    let segment = || a.read::<isize>(1, "segment", None);
    let num = |i, key| a.number(i, key);
    match name {
        "between" => got(n::between(a.read(0, "a", None)?, a.read(1, "b", None)?)),
        "_turn" => {
            let exit = a.read::<Option<i64>>(2, "exit", None)?.filter(|n| *n != 0).map(|n| n.to_string());
            got(n::turn(&a.text(0, "kind")?, &a.text(1, "modifier")?, exit.as_deref()))
        }
        "parse_route" => match n::parse_route(&a.read(0, "data", None)?) {
            // Python passes such a value on unread or falls over it only later, and a dict with keys that are no words comes here
            // as a list: what it does with them is judged where an answer arrives, `kit/world/slices/places.py`.
            Err(Error::Type | Error::Number(num::NumError::Value)) => Err(NotAsked("another type than a route has".to_owned())),
            other => result(other),
        },
        "spoken_distance" => result(n::spoken_distance(num(0, "metres")?)),
        "spoken_duration" => result(n::spoken_duration(num(0, "seconds")?)),
        "_by" => got(n::by(&a.text(0, "word")?)),
        "_order" => got(n::order(&a.read(0, "step", None)?)),
        "Guide.__init__" => after((), "0", Guide::new(a.read(1, "route", None)?, a.read(2, "walk", None)?)),
        "Guide.update" => {
            let mut guide = guide()?;
            let before = value(&guide)?;
            let scalar = |i, key| match a.arg(i, key, None).and_then(num::Scalar::of) {
                Some(n) => Ok(n),
                None => num(i, key).map(num::Scalar::Float),
            };
            let optional = |i, key| match a.arg(i, key, None) {
                None | Some(Value::Null) => Ok(None),
                Some(_) => scalar(i, key).map(Some),
            };
            let here = (scalar(1, "lat")?, scalar(2, "lon")?);
            match guide.update(here, maybe_number(a, 3, "accuracy")?, optional(4, "speed")?, optional(5, "heading")?) {
                Ok(fix) => state(a, before, guide, fix),
                Err(e) => Ok(Answer::Raises(e.name())),
            }
        }
        "Guide._snap" => distance(guide()?.snap(a.read(1, "here", None)?, num(2, "stray")?)),
        "Guide._window" => got(guide()?.window(num(1, "first")?, num(2, "last")?)),
        "Guide._closest" => distance(guide()?.closest(a.read(1, "here", None)?, a.read::<Vec<isize>>(2, "segments", None)?)),
        "Guide._point" => result(guide()?.point(segment()?, num(2, "along")?)),
        "Guide._bearing" => result(guide()?.bearing(segment()?)),
        "Trip.other_way" => {
            let mut trip: Trip = a.read(0, "self", None)?;
            let before = value(&trip)?;
            let speed = maybe_number(a, 1, "speed")?;
            let changed = trip.other_way(speed, a.read(2, "car", None)?);
            state(a, before, trip, changed)
        }
        "Navigator.in_car" | "Navigator._in_car" => got(navigator()?.in_car(&phone()?)),
        "Navigator._drives" => got(navigator()?.drives(
            &phone()?,
            a.read::<Location>(2, "here", None)?.into(),
            a.read::<Location>(3, "goal", None)?.into(),
            5000.,
        )),
        "Navigator.about" => result(navigator()?.about(&a.text(1, "device")?)),
        "Navigator.stop" => {
            let mut navigator = navigator()?;
            let mut original: Map<String, Value> = a.read(0, "self", None)?;
            let mut pending: BTreeMap<String, Value> = a
                .arg(0, "self", None)
                .and_then(|v| v.get("_asked"))
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| NotAsked(e.to_string()))?
                .unwrap_or_default();
            let device = a.text(1, "device")?;
            match navigator.stop(&mut pending, &device) {
                Stop::None => got(false),
                Stop::Pending | Stop::Trip(_) => {
                    original.insert("_asked".into(), value(pending)?);
                    if let Some(Value::Object(trips)) = original.get_mut("trips") {
                        trips.remove(&device);
                    }
                    after(true, "0", original)
                }
            }
        }
        "Navigator.phone_arrived" => {
            let navigator = navigator()?;
            let hello: Map<String, Value> = a.read(2, "hello", None)?;
            let arrival = navigator.phone_arrived(
                &phone()?,
                hello.get("navigation") == Some(&Value::Bool(true)),
                hello.get("navigating").is_some_and(truthy),
            );
            let mut original: Map<String, Value> = a.read(1, "session", None)?;
            match original.get_mut("context") {
                Some(Value::Object(ctx)) => {
                    ctx.insert("can_follow".into(), Value::Bool(arrival.can_follow));
                }
                _ => return Err(NotAsked("session needs a context".into())),
            }
            after((), "1", original)
        }
        _ => Err(NotAsked(format!("unknown navigation function: {name}"))),
    }
}
