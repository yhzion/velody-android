use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::answer;
use velody_logic::catalog;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_key" => got(catalog::key(&args.read::<String>(0, "text", None)?)),
        "members" => answer(catalog::members(&args.read::<String>(0, "artist", None)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
