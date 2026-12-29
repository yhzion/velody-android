//! The programs and timers of Velody beside its two servers: one binary, a subcommand for each Python file, named after it.

#![forbid(unsafe_code)]

mod agent_box;
mod agent_inside;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use velody_logic::sys;
use velody_work::dance;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let program = args.next();
    let rest: Vec<OsString> = args.collect();
    match program.as_deref().and_then(|program| program.to_str()) {
        Some("agent-box") => agent_box::main(&rest),
        Some("agent-inside") => agent_inside::main(&rest),
        Some("dance-sync") => dance::sync::main(rest.into_iter().next().map(PathBuf::from)),
        Some(_) | None => {
            sys::report(format_args!("velody-work <program> [arguments]; programs: agent-box, agent-inside, dance-sync"));
            ExitCode::from(2)
        }
    }
}
