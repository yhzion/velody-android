use crate::args::{Args, Asked, NotAsked, got};
use velody_logic::solids;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "node" => got(solids::node(&args.read::<String>(0, "kind", None)?, args.named.clone().into())),
        "cutting" => got(solids::cutting(&args.read::<String>(0, "picture", None)?, &args.read::<String>(1, "name", None)?)),
        "shaping" => got(solids::shaping(&args.read::<String>(0, "picture", None)?, &args.read::<String>(1, "name", None)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
