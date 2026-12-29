//! Names of the gateway loggers and the failures the nightly check counts.

use std::fmt;
use std::panic::Location;

/// `logging.getLogger("velody.gateway")`
pub const GATEWAY: &str = "velody.gateway";
/// The logger of the server library, which says what becomes of an opening.
pub const SERVER: &str = "websockets.server";

/// `spared`: goes on without `what` when it fails, but never in silence; the night's look at her own mistakes finds
/// it. `often`: that it fails is nothing unusual, like a picture somewhere in the web.
#[track_caller]
pub fn spared<T, E: fmt::Display>(what: &str, often: bool, done: Result<T, E>) -> Option<T> {
    match done {
        Ok(value) => Some(value),
        Err(why) => {
            if often {
                tracing::info!(target: "velody.spared", "went on without {what}: {why}");
            } else {
                let file = Location::caller().file();
                tracing::warn!(target: "velody.spared", "went on without {what}: {why}\n  at {file}");
            }
            None
        }
    }
}

/// The report of a task that failed or panicked, for `spawn::Tasks`.
pub(crate) fn task_failed(said: fmt::Arguments<'_>) {
    tracing::error!(name: "task failure", target: GATEWAY, "{said}");
}
