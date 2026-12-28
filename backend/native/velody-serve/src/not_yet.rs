//! A part of a server that is declared and not yet ported: the one body of every such function.

use velody_logic::sys;

/// The exit code that says a part which is not ported was reached (`EX_SOFTWARE`).
pub const NOT_YET_CODE: i32 = 70;

/// Says which slice of the port and which function is missing, and ends the process. It never returns: what is not
/// there never answers, never drops a message and never pretends. `guards/rust.py` counts the calls, and keeps a crate
/// that has one from being started by a unit, by `tools/native/run.sh` or in a release.
#[expect(
    clippy::exit,
    clippy::disallowed_methods,
    reason = "a panic would end one task and leave the server running without the part; nothing of a part that is not there needs a clean-up"
)]
pub fn not_yet(slice: &str, function: &str) -> ! {
    sys::report(format_args!("not yet ported: {slice} {function}"));
    std::process::exit(NOT_YET_CODE)
}
