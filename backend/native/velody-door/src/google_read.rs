use crate::args::{Args, Asked, NotAsked};
use crate::helpers::{answer, map};
use velody_logic::google_read;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "gmail" => answer(google_read::gmail(&args.read(0, "asked", None)?)),
        "_who" => answer(google_read::who(&map(args, 0, "message")?)),
        "_at" => answer(google_read::at(&map(args, 0, "message")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
