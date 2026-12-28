use crate::args::{Args, Asked, NotAsked};
use crate::helpers::answer;
use velody_logic::agent_secrets;
use velody_logic::py::raised::Raised;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_read_out" => answer(agent_secrets::read_out(&args.text(0, "part")?).map_err(Raised::from)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
