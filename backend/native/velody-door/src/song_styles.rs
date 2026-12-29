use crate::args::{Args, Asked, NotAsked, got};
use velody_logic::song_styles;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "wished" => got(song_styles::wished(&args.texts(0, "looks")?)?),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
