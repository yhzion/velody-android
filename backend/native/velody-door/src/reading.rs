use crate::args::{Args, Asked, NotAsked, got};
use velody_logic::reading;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "lane_lines" => got(reading::lane_lines(args.read(0, "width", None)?, &args.read::<Vec<_>>(1, "mask", None)?)),
        "light_colour" => got(reading::light_colour(&args.read::<Vec<_>>(0, "picture", None)?)),
        _ => Err(NotAsked(name.to_owned())),
    }
}
