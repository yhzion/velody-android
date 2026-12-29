//! `velody-work premium-night prepare|propose|discover`: one bounded JSON request, one JSON answer.

use std::io::{self, Read, Write};
use std::process::ExitCode;
use velody_logic::sys;
use velody_work::{premium_night, premium_scout};

fn serve(kind: &str) -> io::Result<()> {
    // The builder inherits these limits. A large or corrupt archive must not exhaust the scheduler's memory.
    use rustix::process::{Resource, getrlimit, setrlimit};
    for (resource, cap) in [(Resource::Core, 0), (Resource::As, 8_u64 << 30)] {
        let mut limit = getrlimit(resource);
        limit.current = Some(limit.current.map_or(cap, |current| current.min(cap)));
        setrlimit(resource, limit)?;
    }
    let mut raw = Vec::new();
    io::stdin().take(premium_night::MAX_INPUT.saturating_add(1)).read_to_end(&mut raw)?;
    let build = premium_night::BuildProgram(std::env::current_exe()?);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let reply = runtime.block_on(premium_night::answer(kind, &raw, &build, &premium_scout::Services));
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, &reply)?;
    writeln!(stdout)?;
    stdout.flush()
}

pub(super) fn main(args: &[std::ffi::OsString]) -> ExitCode {
    let kind = match args {
        [kind] => kind.to_str().unwrap_or_default(),
        _ => "",
    };
    match serve(kind) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            sys::report(format_args!("premium-night: {e}"));
            ExitCode::FAILURE
        }
    }
}
