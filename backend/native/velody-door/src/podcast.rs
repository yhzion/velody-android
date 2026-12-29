use crate::args::{Args, Asked, NotAsked, got};
use velody_logic::podcast;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_material" => got(podcast::material(&args.text(0, "label")?, &args.read(1, "found", None)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
