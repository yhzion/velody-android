//! The programs and timers of Velody beside its two servers: one binary, a subcommand for each Python file, named after it.

#![forbid(unsafe_code)]

mod agent_box;
mod agent_inside;
mod dev_review;
mod model_scout;
mod podcast;
mod premium_build;

use std::ffi::OsString;
use std::fmt;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use velody_logic::sys;
use velody_work::dance;

fn say(line: fmt::Arguments<'_>) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}

fn run(job: impl Future<Output = ExitCode>) -> ExitCode {
    match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime.block_on(job),
        Err(wrong) => {
            sys::report(format_args!("velody-work: {wrong}"));
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let program = args.next();
    let rest: Vec<OsString> = args.collect();
    match program.as_deref().and_then(|program| program.to_str()) {
        Some("agent-box") => agent_box::main(&rest),
        Some("agent-inside") => agent_inside::main(&rest),
        Some("dance-sync") => dance::sync::main(rest.into_iter().next().map(PathBuf::from)),
        Some("dev-review") => run(dev_review::main(&rest)),
        Some("model-scout") => run(model_scout::main(&rest)),
        Some("podcast") => run(podcast::main(&rest)),
        Some("premium-build") => run(premium_build::main(&rest)),
        Some("tidy") if rest.is_empty() => velody_work::tidy::main(),
        Some(_) | None => {
            sys::report(format_args!(
                "velody-work <program> [arguments]; programs: agent-box, agent-inside, dance-sync, dev-review, model-scout, podcast, premium-build, tidy"
            ));
            ExitCode::from(2)
        }
    }
}
