use crate::args::{Args, Asked, NotAsked};
use crate::helpers::{answer, map};
use velody_logic::model_scout;
use velody_logic::py::value;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "judged" => {
            let left = map(args, 1, "left")?;
            let room = |key: &str| left.get(key).and_then(value::number).ok_or_else(|| NotAsked(format!("no {key}")));
            answer(model_scout::judged(&map(args, 0, "model")?, room("disk")?, room("card")?, args.read(2, "now", None)?))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
