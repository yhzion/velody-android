use crate::args::{Args, Asked, NotAsked};
use crate::helpers::{answer, map, now, raw};
use serde_json::Value;
use velody_logic::company_read::seoul;
use velody_logic::private_read;
use velody_logic::py::value;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let today = || -> Result<_, NotAsked> {
        let zone = seoul().map_err(|wrong| NotAsked(format!("{wrong:?}")))?;
        Ok(now(args)?.astimezone(&zone).map_err(|wrong| NotAsked(wrong.to_string()))?.date())
    };
    match name {
        "search" => answer(private_read::search(&map(args, 0, "given")?, now(args)?)),
        "span" => answer(private_read::span(&map(args, 0, "given")?, now(args)?)),
        "_day" => answer(private_read::day(&args.text(0, "said")?, &args.text(1, "key")?, today()?)),
        "_midnight" => {
            let said = match raw(args, 0, "said")? {
                Value::Array(_) | Value::Object(_) => return Err(NotAsked("what was said is a text".to_owned())),
                said => value::str(said),
            };
            answer(private_read::midnight(&said, &args.text(1, "key")?, today()?))
        }
        "_number" => answer(private_read::number(&map(args, 0, "given")?, &args.text(1, "key")?, args.integer(2, "most", None)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
