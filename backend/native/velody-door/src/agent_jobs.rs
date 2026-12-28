use crate::args::{Args, Asked, NotAsked, got};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use velody_logic::agent_jobs;
use velody_logic::py::value;

#[derive(Deserialize)]
struct Job {
    #[serde(default)]
    places: BTreeMap<String, String>,
    #[serde(default)]
    files: Value,
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "placement_problem" => {
            let job: Job = args.json_keys()?.read(0, "job", None)?;
            got(agent_jobs::placement_problem(job.places.values(), value::truthy(&job.files)))
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
