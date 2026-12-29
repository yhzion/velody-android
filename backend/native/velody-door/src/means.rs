use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::answer;
use velody_logic::means;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "switched" => got(means::switched(&args.text(0, "name")?)),
        "private" => answer(means::private(&args.text(0, "order")?)),
        "for_mind" => got(means::for_mind()),
        "missing" => got(means::missing()),
        "for_agent" => got(means::for_agent()),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
