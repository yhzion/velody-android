use crate::args::{Args, Asked, NotAsked};
use crate::song_space::{after, answer};
use velody_logic::atmosphere;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "read" => answer(atmosphere::read(&args.read::<String>(0, "value", None)?)),
        "theme" => {
            answer(atmosphere::theme(&args.read::<String>(0, "words", None)?, args.read(1, "seed", None)?, args.number(2, "energy")?))
        }
        "light" => {
            let mut plan = args.read(0, "plan", None)?;
            let result =
                atmosphere::light(&mut plan, args.read(1, "day", None)?, args.read(2, "indoor", None)?, args.read(3, "seed", None)?);
            after(result, plan)
        }
        _ => Err(NotAsked(format!("unknown atmosphere function: {name}"))),
    }
}
