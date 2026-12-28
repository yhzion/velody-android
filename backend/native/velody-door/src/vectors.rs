use crate::args::{Args, Asked, NotAsked, got};
use velody_logic::vectors;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "named" => got(vectors::named(&args.read::<String>(0, "parts", None)?)),
        "drawing_key" => {
            let parts = match args.arg(1, "parts", None) {
                Some(_) => args.read::<Vec<String>>(1, "parts", None)?,
                None => Vec::new(),
            };
            got(vectors::drawing_key(&args.read::<String>(0, "key", None)?, &parts))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
