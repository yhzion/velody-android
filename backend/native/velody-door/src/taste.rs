use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::{Map, Value};
use velody_logic::sing_along::Sample;
use velody_logic::taste::{self, Fault};

fn told<T: serde::Serialize>(result: Result<T, Fault>) -> Asked {
    match result {
        Ok(of) => got(of),
        Err(Fault::Key(_)) => Ok(Answer::Raises("KeyError")),
        Err(Fault::Index) => Ok(Answer::Raises("IndexError")),
        Err(Fault::Zero) => Ok(Answer::Raises("ZeroDivisionError")),
        Err(why) => Err(NotAsked(format!("a value no typed caller could give: {why}"))),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let dict = |place, name| args.read::<Map<String, Value>>(place, name, None);
    match name {
        "tongue" => told(taste::tongue(&dict(0, "track")?)),
        "genres" => told(taste::genres(&dict(0, "heard")?, args.read::<Option<String>>(1, "tongue", None)?.as_deref())),
        "_mean" => told(taste::mean(&args.read::<Vec<Sample>>(0, "values", None)?)),
        "_voice" => told(taste::voice(&args.read(0, "steps", None)?)),
        "record" => {
            let beats = match args.arg(2, "beats", None) {
                Some(Value::Null) | None => None,
                Some(_) => Some(dict(2, "beats")?),
            };
            told(taste::record(&dict(0, "heard")?, &dict(1, "track")?, beats.as_ref()))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
