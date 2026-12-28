use crate::args::{Answer, Args, Asked, NotAsked, base64, got, value};
use serde::Deserialize;
use serde_json::{Map, Value};
use velody_logic::eyes::{self, Frame, Seen, Thing, Track, Tracks};
use velody_logic::py::num::NumError;

#[derive(Deserialize)]
struct Moving {
    kind: String,
    count: i64,
    vz: f64,
}
fn failed(e: NumError) -> NotAsked {
    NotAsked(format!("no place: {e:?}"))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    args.json_keys()?;
    let frame = |place, name| args.read::<Frame>(place, name, None);
    match name {
        "place" => {
            let (mut seen, mut after): (Seen, Value) = (args.read(0, "seen", None)?, args.read(0, "seen", None)?);
            let focal = Some(args.number(1, "focal")?).filter(|n| *n > 0.0).ok_or_else(|| NotAsked("no focal length".to_owned()))?;
            let around = eyes::place(&mut seen, focal).map_err(failed)?;
            let objects = after.get_mut("objects").and_then(Value::as_array_mut).into_iter().flatten();
            for (given, _) in objects.zip(seen.objects.iter().flatten()).filter(|(_, o)| o.rider) {
                given.as_object_mut().into_iter().for_each(|given| drop(given.insert("rider".to_owned(), Value::Bool(true))));
            }
            Ok(Answer::After(value(around)?, Map::from_iter([("0".to_owned(), after)])))
        }
        "_own" => got(eyes::own(frame(0, "box")?, args.number(1, "width")?, args.number(2, "height")?)),
        "_covers" => got(eyes::covers(frame(0, "a")?, frame(1, "b")?)),
        "Tracks._oncoming" => {
            let track: Moving = args.read(0, "track", None)?;
            got(Track::is_oncoming(&track.kind, track.count, track.vz, args.number(1, "speed")?))
        }
        "Tracks.update" => {
            let mut tracks: Tracks = args.read(0, "self", None)?;
            let known = |thing: &Map<String, Value>| thing.keys().all(|key| ["kind", "x", "z", "light", "rider"].contains(&key.as_str()));
            if !args.read::<Vec<Map<String, Value>>>(1, "things", None)?.iter().all(known) {
                return Err(NotAsked("a thing with something of no thing".to_owned()));
            }
            let things: Vec<Thing> = args.read(1, "things", None)?;
            let shown = tracks.update(&things, args.number(2, "now")?, args.number(3, "speed")?).map_err(failed)?;
            Ok(Answer::After(value(shown)?, Map::from_iter([("0".to_owned(), value(tracks)?)])))
        }
        "_frame" => got(eyes::frame(&args.bytes(0, "raw")?).map(|(jpeg, focal, turn)| (base64(jpeg), focal, turn))),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
