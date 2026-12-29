use crate::args::{Args, Asked, NotAsked};
use crate::helpers::{answer, timestamp};
use velody_logic::connectors;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_title" => answer(connectors::title(&args.text(0, "name")?)),
        "_moment" => answer(connectors::moment(args.number(0, "at")?, timestamp(args)?)),
        "_ago" => answer(connectors::ago(args.number(0, "at")?, timestamp(args)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
