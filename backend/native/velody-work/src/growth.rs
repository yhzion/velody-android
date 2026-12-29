//! Read each service's journal in order. Only a recurring fault's kind and location enter a proposal.

use std::process::ExitCode;
use velody_logic::growth::SERVICES;
use velody_logic::py::value;
use velody_logic::sys;
use velody_store::growth::{Repairs, look};

fn nightly() -> Result<(), Box<dyn std::error::Error>> {
    velody_serve::journal::init(false)?;
    let repairs = Repairs::new(sys::home_dir().join(".local/state/velody/growth.json"));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let read = |service: &str| runtime.block_on(velody_out::journal::lines(service, "yesterday")).map_err(|why| why.to_string());
    let made = look(&repairs, &SERVICES, read, sys::wall_secs)?;
    let summary = if made.is_empty() { "nothing".to_owned() } else { value::repr(&serde_json::Value::from(made)) };
    tracing::info!(target: "velody.growth", "laid ready: {summary}");
    Ok(())
}

pub(super) fn main() -> ExitCode {
    match nightly() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            sys::report(format_args!("velody-growth: {why}"));
            ExitCode::FAILURE
        }
    }
}
